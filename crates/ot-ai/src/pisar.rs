//! Писар: друга думка від інших ШІ. Питання формулюється однаково для будь-якого джерела.

use crate::llm::TextModel;
use ot_core::{Error, Result};
use serde::Serialize;
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize)]
pub struct Question {
    pub topic: String,
    pub context: String,
    pub ask: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Answer {
    pub source: String,
    pub text: String,
    /// Відповідь ще не отримана (питання покладено у «вихідні»).
    pub pending: bool,
}

pub trait SecondOpinion {
    fn name(&self) -> String;
    /// Чи передає дані за межі цього комп'ютера.
    fn leaves_device(&self) -> bool;
    fn ask(&self, q: &Question) -> Result<Answer>;
}

pub const PISAR_SYSTEM: &str = "Ти досвідчений логіст великогабаритних перевезень. Відповідай коротко, українською. \
Якщо не впевнений — так і скажи. Не роби висновків про безпечність щодо мін: це вирішують лише офіційні служби.";

fn render(q: &Question) -> String {
    format!(
        "Тема: {}\n\nКонтекст:\n{}\n\nПитання: {}",
        q.topic, q.context, q.ask
    )
}

/// Будь-яка текстова модель (локальна Ollama чи сумісний з OpenAI сервіс).
pub struct ModelPisar<M: TextModel> {
    pub model: M,
    pub remote: bool,
}

impl<M: TextModel> SecondOpinion for ModelPisar<M> {
    fn name(&self) -> String {
        self.model.name()
    }
    fn leaves_device(&self) -> bool {
        self.remote
    }
    fn ask(&self, q: &Question) -> Result<Answer> {
        Ok(Answer {
            source: self.model.name(),
            text: self.model.complete(PISAR_SYSTEM, &render(q))?,
            pending: false,
        })
    }
}

/// Міст до Писаря DANTE: локальний HTTP-сервіс, який сам питає ШІ-чати в Chrome автора.
/// Очікується `POST {url}` з JSON `{"prompt": "..."}` і відповідь `{"text": "..."}`.
pub struct DanteBridge {
    pub url: String,
}

impl SecondOpinion for DanteBridge {
    fn name(&self) -> String {
        format!("Писар DANTE ({})", self.url)
    }
    fn leaves_device(&self) -> bool {
        true
    }
    fn ask(&self, q: &Question) -> Result<Answer> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(180)))
            .build()
            .into();
        let mut r = agent
            .post(&self.url)
            .send_json(serde_json::json!({"prompt": format!("{PISAR_SYSTEM}\n\n{}", render(q))}))
            .map_err(|e| Error::Unavailable(format!("міст DANTE недоступний: {e}")))?;
        let v: serde_json::Value = r
            .body_mut()
            .read_json()
            .map_err(|e| Error::Unavailable(e.to_string()))?;
        let text = v
            .get("text")
            .and_then(|t| t.as_str())
            .ok_or_else(|| Error::Unavailable("міст DANTE: немає поля text".into()))?;
        Ok(Answer {
            source: self.name(),
            text: text.to_string(),
            pending: false,
        })
    }
}

/// Запасний варіант: питання записується у файл, щоб людина вставила його в будь-який чат.
pub struct OutboxPisar {
    pub dir: PathBuf,
}

impl SecondOpinion for OutboxPisar {
    fn name(&self) -> String {
        format!("вихідні ({})", self.dir.display())
    }
    fn leaves_device(&self) -> bool {
        false
    }
    fn ask(&self, q: &Question) -> Result<Answer> {
        std::fs::create_dir_all(&self.dir)?;
        let n = std::fs::read_dir(&self.dir)?.count() + 1;
        let path = self.dir.join(format!("pisar-{n:03}.md"));
        std::fs::write(
            &path,
            format!(
                "# Питання для другої думки\n\n_Системна роль:_ {PISAR_SYSTEM}\n\n{}\n",
                render(q)
            ),
        )?;
        Ok(Answer {
            source: self.name(),
            text: format!("питання збережено у {}", path.display()),
            pending: true,
        })
    }
}

/// Ланцюжок джерел: перше, що відповіло. Джерела, що передають дані назовні, пропускаються,
/// якщо `allow_remote = false`.
pub struct PisarChain {
    pub sources: Vec<Box<dyn SecondOpinion>>,
    pub allow_remote: bool,
}

impl PisarChain {
    pub fn ask(&self, q: &Question) -> Result<(Answer, Vec<String>)> {
        let mut log = Vec::new();
        for s in &self.sources {
            if s.leaves_device() && !self.allow_remote {
                log.push(format!(
                    "{}: пропущено (передача даних назовні вимкнена)",
                    s.name()
                ));
                continue;
            }
            match s.ask(q) {
                Ok(a) => return Ok((a, log)),
                Err(e) => log.push(format!("{}: {e}", s.name())),
            }
        }
        Err(Error::Unavailable(format!(
            "жодне джерело не відповіло: {}",
            log.join("; ")
        )))
    }
}

/// Загрублення координат у тексті до 0.1° (~10 км), перш ніж відправляти назовні.
pub fn redact_coordinates(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let s = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i + 2 < chars.len() && chars[i] == '.' && chars[i + 1].is_ascii_digit() {
                let int_part: String = chars[s..i].iter().collect();
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_ascii_digit() {
                    j += 1;
                }
                let frac_len = j - i - 1;
                let iv: i64 = int_part.parse().unwrap_or(0);
                if frac_len >= 3 && (1..=180).contains(&iv) {
                    out.push_str(&format!("{}.{}x", int_part, chars[i + 1]));
                    i = j;
                    continue;
                }
            }
            out.extend(&chars[s..i]);
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo;
    impl TextModel for Echo {
        fn name(&self) -> String {
            "луна".into()
        }
        fn complete(&self, _s: &str, p: &str) -> Result<String> {
            Ok(format!("відповідь на: {}", p.lines().last().unwrap_or("")))
        }
    }
    struct Down;
    impl TextModel for Down {
        fn name(&self) -> String {
            "лежить".into()
        }
        fn complete(&self, _: &str, _: &str) -> Result<String> {
            Err(Error::Unavailable("немає зв'язку".into()))
        }
    }

    fn q() -> Question {
        Question {
            topic: "міст".into(),
            context: "висота 4.5 м".into(),
            ask: "чи проїде 4.3 м?".into(),
        }
    }

    #[test]
    fn chain_skips_remote_and_falls_back() {
        let chain = PisarChain {
            sources: vec![
                Box::new(ModelPisar {
                    model: Echo,
                    remote: true,
                }),
                Box::new(ModelPisar {
                    model: Down,
                    remote: false,
                }),
                Box::new(ModelPisar {
                    model: Echo,
                    remote: false,
                }),
            ],
            allow_remote: false,
        };
        let (a, log) = chain.ask(&q()).unwrap();
        assert!(a.text.contains("чи проїде"));
        assert_eq!(log.len(), 2);
        assert!(log[0].contains("пропущено"));
    }

    #[test]
    fn outbox_writes_file() {
        let dir = std::env::temp_dir().join(format!("ot-pisar-{}", std::process::id()));
        let a = OutboxPisar { dir: dir.clone() }.ask(&q()).unwrap();
        assert!(a.pending);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn redacts() {
        assert_eq!(
            redact_coordinates("точка 50.4501, 30.5234; висота 4.5 м"),
            "точка 50.4x, 30.5x; висота 4.5 м"
        );
    }
}
