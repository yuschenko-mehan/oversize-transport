//! Клієнт локального Ollama (http://localhost:11434). Без запущеного Ollama повертає `Unavailable`.

use crate::llm::{TextModel, VisionModel};
use base64::Engine;
use ot_core::{Error, Result};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct OllamaClient {
    pub base_url: String,
    /// Моделі зору на слабкій відеокарті відповідають до 1–2 хвилин, тож таймаут не менший за 120 с.
    pub timeout: Duration,
}

impl Default for OllamaClient {
    fn default() -> Self {
        let base_url =
            std::env::var("OLLAMA_HOST").unwrap_or_else(|_| "http://127.0.0.1:11434".into());
        Self {
            base_url,
            timeout: Duration::from_secs(180),
        }
    }
}

impl OllamaClient {
    fn agent(&self, timeout: Duration) -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .build()
            .into()
    }

    /// Чи запущено Ollama (швидка перевірка, 2 с).
    pub fn is_running(&self) -> bool {
        self.agent(Duration::from_secs(2))
            .get(format!("{}/api/tags", self.base_url))
            .call()
            .map(|r| r.status().is_success())
            .unwrap_or(false)
    }

    pub fn generate(
        &self,
        model: &str,
        system: &str,
        prompt: &str,
        images_png: &[&[u8]],
        json_format: bool,
    ) -> Result<String> {
        let mut body = json!({"model": model, "prompt": prompt, "system": system, "stream": false, "options": {"temperature": 0.1}});
        if !images_png.is_empty() {
            let b64: Vec<String> = images_png
                .iter()
                .map(|i| base64::engine::general_purpose::STANDARD.encode(i))
                .collect();
            body["images"] = json!(b64);
        }
        if json_format {
            body["format"] = json!("json");
        }
        let mut resp = self
            .agent(self.timeout)
            .post(format!("{}/api/generate", self.base_url))
            .send_json(&body)
            .map_err(|e| {
                Error::Unavailable(format!(
                    "Ollama не відповідає за адресою {} ({e})",
                    self.base_url
                ))
            })?;
        let status = resp.status();
        let v: Value = resp
            .body_mut()
            .read_json()
            .map_err(|e| Error::Unavailable(format!("Ollama: погана відповідь: {e}")))?;
        if !status.is_success() {
            return Err(Error::Unavailable(format!(
                "Ollama {model}: {}",
                v.get("error").and_then(Value::as_str).unwrap_or("помилка")
            )));
        }
        v.get("response")
            .and_then(Value::as_str)
            .map(String::from)
            .ok_or_else(|| Error::Unavailable("Ollama: порожня відповідь".into()))
    }
}

/// Текстова модель Ollama.
pub struct OllamaText {
    pub client: OllamaClient,
    pub model: String,
}

impl TextModel for OllamaText {
    fn name(&self) -> String {
        format!("Ollama {}", self.model)
    }
    fn complete(&self, system: &str, prompt: &str) -> Result<String> {
        self.client
            .generate(&self.model, system, prompt, &[], false)
    }
}

/// Модель зору Ollama з запасними моделями (як у DANTE: qwen2.5vl:3b → gemma3:4b).
pub struct OllamaVision {
    pub client: OllamaClient,
    pub models: Vec<String>,
}

impl Default for OllamaVision {
    fn default() -> Self {
        Self {
            client: OllamaClient::default(),
            models: vec!["qwen2.5vl:3b".into(), "gemma3:4b".into()],
        }
    }
}

impl VisionModel for OllamaVision {
    fn name(&self) -> String {
        format!("Ollama {}", self.models.join(" → "))
    }
    fn describe(&self, png: &[u8], prompt: &str) -> Result<String> {
        let mut last = String::new();
        for m in &self.models {
            match self
                .client
                .generate(m, "Відповідай лише JSON.", prompt, &[png], true)
            {
                Ok(t) => return Ok(t),
                Err(Error::Unavailable(e)) => last = e,
                Err(e) => last = e.to_string(),
            }
        }
        Err(Error::Unavailable(format!(
            "моделі {} не відповіли; остання помилка: {last}",
            self.models.join(", ")
        )))
    }
}
