//! Сервіс, сумісний з OpenAI Chat Completions (LM Studio, vLLM, Groq, OpenRouter тощо).
//! Вмикається лише явно; ключ береться зі змінної середовища, у файли не пишеться.

use crate::llm::TextModel;
use ot_core::{Error, Result};
use serde_json::{json, Value};
use std::time::Duration;

pub struct OpenAiCompatible {
    pub base_url: String,
    pub model: String,
    /// Назва змінної середовища з ключем (може бути порожньою для локальних серверів).
    pub api_key_env: Option<String>,
    pub timeout: Duration,
}

impl TextModel for OpenAiCompatible {
    fn name(&self) -> String {
        format!("{} ({})", self.model, self.base_url)
    }
    fn complete(&self, system: &str, prompt: &str) -> Result<String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(self.timeout))
            .http_status_as_error(false)
            .build()
            .into();
        let mut req = agent.post(format!(
            "{}/chat/completions",
            self.base_url.trim_end_matches('/')
        ));
        if let Some(env) = &self.api_key_env {
            let key = std::env::var(env)
                .map_err(|_| Error::Unavailable(format!("змінна {env} з ключем не задана")))?;
            req = req.header("Authorization", &format!("Bearer {key}"));
        }
        let body = json!({"model": self.model, "temperature": 0.2, "messages": [{"role": "system", "content": system}, {"role": "user", "content": prompt}]});
        let mut resp = req
            .send_json(&body)
            .map_err(|e| Error::Unavailable(format!("{}: {e}", self.base_url)))?;
        let status = resp.status();
        let v: Value = resp
            .body_mut()
            .read_json()
            .map_err(|e| Error::Unavailable(format!("погана відповідь: {e}")))?;
        if !status.is_success() {
            return Err(Error::Unavailable(format!(
                "{}: HTTP {status}",
                self.base_url
            )));
        }
        v["choices"][0]["message"]["content"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| Error::Unavailable("порожня відповідь".into()))
    }
}
