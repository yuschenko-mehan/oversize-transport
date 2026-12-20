//! Паралельний Писар: кілька питань і кілька джерел одночасно.
//!
//! * **Кілька питань одночасно** ([`Mode::First`]): кожен документ чи ділянка маршруту — окрема
//!   задача з власним контекстом; кожна йде ланцюжком джерел до першої відповіді, як [`PisarChain::ask`].
//! * **Усі джерела водночас** ([`Mode::All`]): те саме питання до кожного дозволеного джерела,
//!   відповіді поруч, а [`QuestionResult::disagreement`] показує, де «так» і «ні» розходяться.
//!
//! Одночасність обмежує залізо, а не код: кожне джерело приймає не більше
//! [`SecondOpinion::max_parallel`] запитів водночас (Ollama на одній відеокарті — 1, міст DANTE —
//! кілька вкладок Chrome, «вихідні» — без обмежень), решта чекає в черзі. Загальну кількість
//! потоків задає `max_workers`. Правила `allow_remote` і `redact_remote` діють як у послідовному
//! Писарі.

use crate::pisar::{Answer, PisarChain, Question, SecondOpinion, SKIPPED_REMOTE};
use serde::Serialize;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};

/// Скільки потоків за замовчуванням.
pub const DEFAULT_WORKERS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Mode {
    /// Перше джерело, що відповіло (для кожного питання окремо).
    First,
    /// Усі дозволені джерела, відповіді поруч.
    All,
}

#[derive(Clone, Debug, Serialize)]
pub enum Outcome {
    Answered(Answer),
    Failed(String),
    Skipped(String),
}

#[derive(Clone, Debug, Serialize)]
pub struct SourceReply {
    pub source: String,
    pub outcome: Outcome,
}

/// Позиція відповіді: проста ознака, щоб помітити, де джерела кажуть протилежне.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Stance {
    Yes,
    No,
    Unclear,
}

/// Визначає позицію за першим словом відповіді («так» / «ні», також en і pl).
pub fn stance(text: &str) -> Stance {
    let first: String = text
        .trim_start_matches(|c: char| !c.is_alphabetic())
        .chars()
        .take_while(|c| c.is_alphabetic())
        .flat_map(char::to_lowercase)
        .collect();
    match first.as_str() {
        "так" | "yes" | "tak" => Stance::Yes,
        "ні" | "no" | "nie" => Stance::No,
        _ => Stance::Unclear,
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct QuestionResult {
    pub question: Question,
    /// Відповіді в порядку джерел ланцюжка.
    pub replies: Vec<SourceReply>,
}

impl QuestionResult {
    /// Отримані (не відкладені у «вихідні») відповіді.
    pub fn answers(&self) -> impl Iterator<Item = &Answer> {
        self.replies.iter().filter_map(|r| match &r.outcome {
            Outcome::Answered(a) if !a.pending => Some(a),
            _ => None,
        })
    }

    /// Перша відповідь у порядку джерел; якщо справжніх немає — запис у «вихідні».
    pub fn first_answer(&self) -> Option<&Answer> {
        self.answers().next().or_else(|| {
            self.replies.iter().find_map(|r| match &r.outcome {
                Outcome::Answered(a) => Some(a),
                _ => None,
            })
        })
    }

    /// Джерела розходяться: одні кажуть «так», інші «ні».
    pub fn disagreement(&self) -> bool {
        let st: Vec<Stance> = self.answers().map(|a| stance(&a.text)).collect();
        st.contains(&Stance::Yes) && st.contains(&Stance::No)
    }
}

/// Зведений звіт по всіх питаннях.
#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub mode: Mode,
    pub results: Vec<QuestionResult>,
}

impl Report {
    /// Номери питань (з 0), де джерела розходяться.
    pub fn disagreements(&self) -> Vec<usize> {
        (0..self.results.len())
            .filter(|&i| self.results[i].disagreement())
            .collect()
    }

    pub fn to_markdown(&self) -> String {
        let mut md = String::from("# Звіт Писаря\n\n");
        let answered = self
            .results
            .iter()
            .filter(|r| r.answers().next().is_some())
            .count();
        let mode = match self.mode {
            Mode::First => "перше джерело, що відповіло",
            Mode::All => "усі джерела водночас, відповіді поруч",
        };
        writeln!(
            md,
            "Питань: {}. Режим: {mode}. З відповіддю ШІ: {answered}.",
            self.results.len()
        )
        .ok();
        let dis = self.disagreements();
        if !dis.is_empty() {
            let nums: Vec<String> = dis.iter().map(|i| (i + 1).to_string()).collect();
            writeln!(md, "Джерела розходяться в питаннях: {}.", nums.join(", ")).ok();
        }
        for (i, r) in self.results.iter().enumerate() {
            let title = if r.question.topic.is_empty() {
                r.question.ask.as_str()
            } else {
                r.question.topic.as_str()
            };
            writeln!(
                md,
                "\n## {}. {title}\n\n**Питання:** {}\n",
                i + 1,
                r.question.ask
            )
            .ok();
            if r.disagreement() {
                let side = |want: Stance| {
                    r.answers()
                        .filter(|a| stance(&a.text) == want)
                        .map(|a| a.source.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                writeln!(
                    md,
                    "> Увага: джерела розходяться. «Так»: {}. «Ні»: {}.\n",
                    side(Stance::Yes),
                    side(Stance::No)
                )
                .ok();
            }
            for rep in &r.replies {
                let line = match &rep.outcome {
                    Outcome::Answered(a) if a.pending => format!("_відкладено:_ {}", a.text),
                    Outcome::Answered(a) => a.text.trim().replace('\n', "\n  "),
                    Outcome::Failed(e) => format!("_помилка:_ {e}"),
                    Outcome::Skipped(why) => format!("_{why}_"),
                };
                writeln!(md, "- **{}**: {line}", rep.source).ok();
            }
        }
        md
    }
}

/// Семафор: не більше `n` одночасних запитів до одного джерела.
struct Limit {
    free: Mutex<usize>,
    cv: Condvar,
}

struct Permit<'a>(&'a Limit);

impl Limit {
    fn new(n: usize) -> Self {
        Self {
            free: Mutex::new(n.max(1)),
            cv: Condvar::new(),
        }
    }
    fn acquire(&self) -> Permit<'_> {
        let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
        while *free == 0 {
            free = self.cv.wait(free).unwrap_or_else(|e| e.into_inner());
        }
        *free -= 1;
        Permit(self)
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *self.0.free.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.0.cv.notify_one();
    }
}

impl PisarChain {
    /// Одне джерело з урахуванням `allow_remote`, загрублення координат і ліміту одночасності.
    fn reply_from(&self, s: &dyn SecondOpinion, limit: &Limit, q: &Question) -> SourceReply {
        let source = s.name();
        if !self.allowed(s) {
            return SourceReply {
                source,
                outcome: Outcome::Skipped(SKIPPED_REMOTE.into()),
            };
        }
        let prepared = self.prepare(s, q);
        let result = {
            let _permit = limit.acquire();
            s.ask(&prepared)
        };
        SourceReply {
            source,
            outcome: match result {
                Ok(a) => Outcome::Answered(a),
                Err(e) => Outcome::Failed(e.to_string()),
            },
        }
    }

    /// Те саме питання до всіх дозволених джерел водночас.
    pub fn ask_all(&self, q: &Question) -> QuestionResult {
        self.ask_many(std::slice::from_ref(q), Mode::All, DEFAULT_WORKERS)
            .results
            .remove(0)
    }

    /// Кілька питань одночасно. Порядок результатів відповідає порядку питань.
    pub fn ask_many(&self, questions: &[Question], mode: Mode, max_workers: usize) -> Report {
        let limits: Vec<Limit> = self
            .sources
            .iter()
            .map(|s| Limit::new(s.max_parallel()))
            .collect();
        let ns = self.sources.len();
        // Задача — питання (First) або пара «питання × джерело» (All).
        let jobs = match mode {
            Mode::First => questions.len(),
            Mode::All => questions.len() * ns,
        };
        let slots: Mutex<Vec<Vec<Option<SourceReply>>>> = Mutex::new(
            (0..questions.len())
                .map(|_| (0..ns).map(|_| None).collect())
                .collect(),
        );
        let next = AtomicUsize::new(0);
        let run_job = |j: usize| match mode {
            Mode::First => {
                let mut got = Vec::new();
                for (si, s) in self.sources.iter().enumerate() {
                    let r = self.reply_from(s.as_ref(), &limits[si], &questions[j]);
                    let done = matches!(r.outcome, Outcome::Answered(_));
                    got.push((si, r));
                    if done {
                        break;
                    }
                }
                let mut sl = slots.lock().unwrap_or_else(|e| e.into_inner());
                for (si, r) in got {
                    sl[j][si] = Some(r);
                }
            }
            Mode::All => {
                let (qi, si) = (j / ns, j % ns);
                let r = self.reply_from(self.sources[si].as_ref(), &limits[si], &questions[qi]);
                slots.lock().unwrap_or_else(|e| e.into_inner())[qi][si] = Some(r);
            }
        };
        let workers = max_workers.max(1).min(jobs);
        std::thread::scope(|sc| {
            for _ in 0..workers {
                sc.spawn(|| loop {
                    let j = next.fetch_add(1, Ordering::Relaxed);
                    if j >= jobs {
                        break;
                    }
                    run_job(j);
                });
            }
        });
        let slots = slots.into_inner().unwrap_or_else(|e| e.into_inner());
        Report {
            mode,
            results: questions
                .iter()
                .cloned()
                .zip(slots)
                .map(|(question, row)| QuestionResult {
                    question,
                    replies: row.into_iter().flatten().collect(),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pisar::OutboxPisar;
    use ot_core::{Error, Result};
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    /// Джерело, що рахує, скільки запитів виконується водночас.
    struct Probe {
        name: &'static str,
        remote: bool,
        limit: usize,
        reply: &'static str,
        now: AtomicUsize,
        peak: AtomicUsize,
        calls: AtomicUsize,
        seen: Mutex<Vec<String>>,
    }

    impl Probe {
        fn new(name: &'static str, remote: bool, limit: usize, reply: &'static str) -> Self {
            Self {
                name,
                remote,
                limit,
                reply,
                now: AtomicUsize::new(0),
                peak: AtomicUsize::new(0),
                calls: AtomicUsize::new(0),
                seen: Mutex::new(Vec::new()),
            }
        }
    }

    impl SecondOpinion for &'static Probe {
        fn name(&self) -> String {
            self.name.into()
        }
        fn leaves_device(&self) -> bool {
            self.remote
        }
        fn max_parallel(&self) -> usize {
            self.limit
        }
        fn ask(&self, q: &Question) -> Result<Answer> {
            let n = self.now.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(n, Ordering::SeqCst);
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.seen.lock().unwrap().push(q.context.clone());
            std::thread::sleep(Duration::from_millis(40));
            self.now.fetch_sub(1, Ordering::SeqCst);
            if self.reply.is_empty() {
                return Err(Error::Unavailable("немає зв'язку".into()));
            }
            Ok(Answer {
                source: self.name.into(),
                text: format!("{} ({})", self.reply, q.topic),
                pending: false,
            })
        }
    }

    fn leak(p: Probe) -> &'static Probe {
        Box::leak(Box::new(p))
    }

    fn qs(n: usize) -> Vec<Question> {
        (0..n)
            .map(|i| Question {
                topic: format!("ділянка {i}"),
                context: format!("опора 50.4501, 30.5234; №{i}"),
                ask: "чи проїде?".into(),
            })
            .collect()
    }

    #[test]
    fn many_questions_run_at_once_and_keep_order() {
        let fast = leak(Probe::new("хмара", false, 4, "так"));
        let chain = PisarChain {
            sources: vec![Box::new(fast)],
            allow_remote: false,
            redact_remote: true,
        };
        let t = std::time::Instant::now();
        let rep = chain.ask_many(&qs(8), Mode::First, 8);
        // 8 питань по 40 мс при ліміті 4 — це дві хвилі, а не вісім.
        assert!(
            t.elapsed() < Duration::from_millis(250),
            "{:?}",
            t.elapsed()
        );
        assert_eq!(fast.peak.load(Ordering::SeqCst), 4);
        for (i, r) in rep.results.iter().enumerate() {
            assert_eq!(r.question.topic, format!("ділянка {i}"));
            assert!(r
                .first_answer()
                .unwrap()
                .text
                .ends_with(&format!("(ділянка {i})")));
        }
    }

    #[test]
    fn local_gpu_model_is_asked_one_at_a_time() {
        let ollama = leak(Probe::new("ollama", false, 1, "так"));
        let chain = PisarChain {
            sources: vec![Box::new(ollama)],
            allow_remote: false,
            redact_remote: true,
        };
        let rep = chain.ask_many(&qs(5), Mode::First, 8);
        assert_eq!(ollama.peak.load(Ordering::SeqCst), 1);
        assert_eq!(rep.results.len(), 5);
    }

    #[test]
    fn first_mode_falls_back_per_question() {
        let down = leak(Probe::new("лежить", false, 2, ""));
        let up = leak(Probe::new("працює", false, 2, "ні"));
        let chain = PisarChain {
            sources: vec![Box::new(down), Box::new(up)],
            allow_remote: false,
            redact_remote: true,
        };
        let rep = chain.ask_many(&qs(3), Mode::First, 4);
        for r in &rep.results {
            assert_eq!(r.replies.len(), 2);
            assert!(matches!(r.replies[0].outcome, Outcome::Failed(_)));
            assert_eq!(r.first_answer().unwrap().source, "працює");
        }
    }

    #[test]
    fn all_mode_shows_answers_side_by_side_and_flags_disagreement() {
        let a = leak(Probe::new("модель А", false, 1, "Так, проїде"));
        let b = leak(Probe::new("модель Б", true, 3, "Ні, замало місця"));
        let chain = PisarChain {
            sources: vec![Box::new(a), Box::new(b)],
            allow_remote: true,
            redact_remote: true,
        };
        let r = chain.ask_all(&qs(1)[0]);
        assert_eq!(r.replies.len(), 2);
        assert_eq!(r.replies[0].source, "модель А");
        assert!(r.disagreement());
        let rep = Report {
            mode: Mode::All,
            results: vec![r],
        };
        let md = rep.to_markdown();
        assert!(md.contains("Джерела розходяться в питаннях: 1."));
        assert!(md.contains("«Так»: модель А. «Ні»: модель Б."));
        // Зовнішнє джерело бачило загрублені координати, локальне — повні.
        assert!(b.seen.lock().unwrap()[0].contains("50.4x"));
        assert!(a.seen.lock().unwrap()[0].contains("50.4501"));
    }

    #[test]
    fn all_mode_respects_allow_remote() {
        let local = leak(Probe::new("локальна", false, 1, "так"));
        let remote = leak(Probe::new("хмара", true, 4, "ні"));
        let chain = PisarChain {
            sources: vec![Box::new(local), Box::new(remote)],
            allow_remote: false,
            redact_remote: true,
        };
        let rep = chain.ask_many(&qs(3), Mode::All, 8);
        assert_eq!(remote.calls.load(Ordering::SeqCst), 0);
        for r in &rep.results {
            assert!(matches!(r.replies[1].outcome, Outcome::Skipped(_)));
            assert!(!r.disagreement());
        }
    }

    #[test]
    fn outbox_in_parallel_gets_distinct_files() {
        let dir = std::env::temp_dir().join(format!("ot-pisar-many-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let chain = PisarChain {
            sources: vec![Box::new(OutboxPisar { dir: dir.clone() })],
            allow_remote: false,
            redact_remote: true,
        };
        let rep = chain.ask_many(&qs(12), Mode::First, 12);
        assert!(rep
            .results
            .iter()
            .all(|r| r.first_answer().unwrap().pending));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 12);
        assert!(rep.to_markdown().contains("З відповіддю ШІ: 0."));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn stance_reads_first_word() {
        assert_eq!(stance("Так, проїде"), Stance::Yes);
        assert_eq!(stance("**Ні.** Висота замала"), Stance::No);
        assert_eq!(stance("Nie, za nisko"), Stance::No);
        assert_eq!(stance("Залежить від прогину дротів"), Stance::Unclear);
    }

    #[test]
    fn empty_input_is_fine() {
        let chain = PisarChain {
            sources: vec![],
            allow_remote: false,
            redact_remote: true,
        };
        assert!(chain.ask_many(&[], Mode::All, 4).results.is_empty());
        assert!(chain.ask_many(&qs(2), Mode::All, 4).results[0]
            .replies
            .is_empty());
    }
}
