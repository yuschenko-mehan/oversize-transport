//! Писар: друга думка від інших ШІ. Питання формулюється однаково для будь-якого джерела.

use crate::llm::TextModel;
use ot_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Question {
    #[serde(default)]
    pub topic: String,
    #[serde(default)]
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

/// Джерело другої думки. `Send + Sync`, бо паралельний Писар ([`crate::pisar_parallel`])
/// питає одне джерело з кількох потоків.
pub trait SecondOpinion: Send + Sync {
    fn name(&self) -> String;
    /// Чи передає дані за межі цього комп'ютера.
    fn leaves_device(&self) -> bool;
    /// Скільки запитів це джерело реально приймає одночасно (решта чекає своєї черги).
    fn max_parallel(&self) -> usize {
        1
    }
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
    /// Одночасних запитів. Локальна Ollama на одній відеокарті фактично відповідає по черзі: 1.
    pub max_parallel: usize,
}

impl<M: TextModel + Send + Sync> SecondOpinion for ModelPisar<M> {
    fn name(&self) -> String {
        self.model.name()
    }
    fn leaves_device(&self) -> bool {
        self.remote
    }
    fn max_parallel(&self) -> usize {
        self.max_parallel.max(1)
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
    /// Кожен одночасний запит — окрема вкладка Chrome, тож кілька, а не десятки (типово 3).
    pub max_parallel: usize,
}

impl SecondOpinion for DanteBridge {
    fn name(&self) -> String {
        format!("Писар DANTE ({})", self.url)
    }
    fn leaves_device(&self) -> bool {
        true
    }
    fn max_parallel(&self) -> usize {
        self.max_parallel.max(1)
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
    /// Файли пишуться паралельно без обмежень: номер займається атомарно ([`claim_outbox_file`]).
    fn max_parallel(&self) -> usize {
        usize::MAX
    }
    fn ask(&self, q: &Question) -> Result<Answer> {
        use std::io::Write;
        let (path, mut file) = claim_outbox_file(&self.dir)?;
        file.write_all(
            format!(
                "# Питання для другої думки\n\n_Системна роль:_ {PISAR_SYSTEM}\n\n{}\n",
                render(q)
            )
            .as_bytes(),
        )?;
        Ok(Answer {
            source: self.name(),
            text: format!("питання збережено у {}", path.display()),
            pending: true,
        })
    }
}

/// Займає наступний вільний файл `pisar-NNN.md` у теці. Номер береться після найбільшого
/// наявного, а файл створюється з `create_new`, тож одночасні записи (з кількох потоків чи
/// навіть кількох запущених програм) ніколи не перезапишуть одне одного.
pub fn claim_outbox_file(dir: &Path) -> Result<(PathBuf, std::fs::File)> {
    std::fs::create_dir_all(dir)?;
    let mut n = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            name.strip_prefix("pisar-")?
                .strip_suffix(".md")?
                .parse::<u32>()
                .ok()
        })
        .max()
        .unwrap_or(0)
        + 1;
    loop {
        let path = dir.join(format!("pisar-{n:03}.md"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(f) => return Ok((path, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e.into()),
        }
    }
}

pub const SKIPPED_REMOTE: &str = "пропущено (передача даних назовні вимкнена)";

/// Ланцюжок джерел: перше, що відповіло. Джерела, що передають дані назовні, пропускаються,
/// якщо `allow_remote = false`; якщо `redact_remote = true`, вони отримують контекст і питання
/// із загрубленими координатами ([`redact_coordinates`]), а локальні джерела — повні.
///
/// Кілька питань чи кілька джерел одночасно: [`crate::pisar_parallel`].
pub struct PisarChain {
    pub sources: Vec<Box<dyn SecondOpinion>>,
    pub allow_remote: bool,
    pub redact_remote: bool,
}

impl PisarChain {
    /// Чи можна питати це джерело за поточними налаштуваннями.
    pub fn allowed(&self, s: &dyn SecondOpinion) -> bool {
        self.allow_remote || !s.leaves_device()
    }

    /// Питання саме для цього джерела: для зовнішніх — із загрубленими координатами.
    pub fn prepare<'q>(&self, s: &dyn SecondOpinion, q: &'q Question) -> Cow<'q, Question> {
        if self.redact_remote && s.leaves_device() {
            Cow::Owned(Question {
                topic: redact_coordinates(&q.topic),
                context: redact_coordinates(&q.context),
                ask: redact_coordinates(&q.ask),
            })
        } else {
            Cow::Borrowed(q)
        }
    }

    /// Послідовно: перше джерело, що відповіло.
    pub fn ask(&self, q: &Question) -> Result<(Answer, Vec<String>)> {
        let mut log = Vec::new();
        for s in &self.sources {
            if !self.allowed(s.as_ref()) {
                log.push(format!("{}: {SKIPPED_REMOTE}", s.name()));
                continue;
            }
            match s.ask(&self.prepare(s.as_ref(), q)) {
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
                    max_parallel: 1,
                }),
                Box::new(ModelPisar {
                    model: Down,
                    remote: false,
                    max_parallel: 1,
                }),
                Box::new(ModelPisar {
                    model: Echo,
                    remote: false,
                    max_parallel: 1,
                }),
            ],
            allow_remote: false,
            redact_remote: true,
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
    fn outbox_numbers_never_collide_when_written_at_once() {
        let dir = std::env::temp_dir().join(format!("ot-pisar-par-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pisar-007.md"), "старе").unwrap();
        std::fs::write(dir.join("notatka.txt"), "не питання").unwrap();
        let outbox = OutboxPisar { dir: dir.clone() };
        std::thread::scope(|sc| {
            for _ in 0..16 {
                sc.spawn(|| outbox.ask(&q()).unwrap());
            }
        });
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with("pisar-"))
            .collect();
        names.sort();
        assert_eq!(names.len(), 17);
        assert_eq!(names[1], "pisar-008.md");
        assert_eq!(names[16], "pisar-023.md");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn remote_sources_get_redacted_question_local_get_full() {
        let chain = PisarChain {
            sources: vec![],
            allow_remote: true,
            redact_remote: true,
        };
        let qq = Question {
            topic: "ЛЕП".into(),
            context: "опора 50.4501, 30.5234".into(),
            ask: "що робити?".into(),
        };
        let remote = ModelPisar {
            model: Echo,
            remote: true,
            max_parallel: 1,
        };
        let local = ModelPisar {
            model: Echo,
            remote: false,
            max_parallel: 1,
        };
        assert_eq!(chain.prepare(&remote, &qq).context, "опора 50.4x, 30.5x");
        assert_eq!(chain.prepare(&local, &qq).context, "опора 50.4501, 30.5234");
    }

    #[test]
    fn redacts() {
        assert_eq!(
            redact_coordinates("точка 50.4501, 30.5234; висота 4.5 м"),
            "точка 50.4x, 30.5x; висота 4.5 м"
        );
    }
}
