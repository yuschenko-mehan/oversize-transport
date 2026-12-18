//! Переклад документів для закордонних перевезень.
//!
//! Машинний переклад завжди позначається, а оригінал зберігається поруч: юридичну силу має
//! лише документ мовою органу, перевірений людиною.

use crate::llm::TextModel;
use ot_core::{Lang, Result};
use serde::Serialize;

pub fn lang_name(l: Lang) -> &'static str {
    match l {
        Lang::Uk => "українська",
        Lang::En => "англійська",
        Lang::Pl => "польська",
    }
}

pub fn mt_banner(target: Lang) -> &'static str {
    match target {
        Lang::Uk => "МАШИННИЙ ПЕРЕКЛАД. Юридичну силу має оригінал. Перевірте перекладачем перед поданням.",
        Lang::En => "MACHINE TRANSLATION. The original is authoritative. Have it checked by a translator before submitting.",
        Lang::Pl => "TŁUMACZENIE MASZYNOWE. Moc prawną ma oryginał. Przed złożeniem sprawdź u tłumacza.",
    }
}

pub trait Translator {
    fn name(&self) -> String;
    fn translate(&self, text: &str, from: Lang, to: Lang) -> Result<String>;
}

#[derive(Clone, Debug, Serialize)]
pub struct Translation {
    pub from: Lang,
    pub to: Lang,
    pub translator: String,
    pub banner: String,
    pub text: String,
    /// Числа з оригіналу, яких немає в перекладі (ознака помилки).
    pub missing_numbers: Vec<String>,
}

/// Переклад мовною моделлю.
pub struct LlmTranslator<M: TextModel> {
    pub model: M,
}

impl<M: TextModel> Translator for LlmTranslator<M> {
    fn name(&self) -> String {
        format!("ШІ: {}", self.model.name())
    }
    fn translate(&self, text: &str, from: Lang, to: Lang) -> Result<String> {
        let system = format!(
            "Перекладай офіційні транспортні документи з мови «{}» на мову «{}». Зберігай без змін усі числа, одиниці, \
дати, номери, назви організацій і розмітку Markdown. Нічого не додавай і не пропускай. Поверни лише переклад.",
            lang_name(from),
            lang_name(to)
        );
        self.model.complete(&system, text)
    }
}

/// Запасний перекладач без ШІ: перекладає лише відомі службові фрази, решту лишає як є.
pub struct GlossaryTranslator;

const GLOSSARY: &[(&str, &str, &str)] = &[
    ("ЧЕРНЕТКА", "DRAFT", "PROJEKT"),
    ("Заява", "Application", "Wniosek"),
    ("Маршрут", "Route", "Trasa"),
    ("Вантаж", "Cargo", "Ładunek"),
    ("Транспортний засіб", "Vehicle", "Pojazd"),
    ("Перевізник", "Carrier", "Przewoźnik"),
    ("Довжина", "Length", "Długość"),
    ("Ширина", "Width", "Szerokość"),
    ("Висота", "Height", "Wysokość"),
    ("Фактична маса", "Gross mass", "Masa całkowita"),
    ("Навантаження на вісь", "Axle load", "Nacisk osi"),
    ("Кількість рейсів", "Number of trips", "Liczba przejazdów"),
    ("Строк перевезення", "Transport period", "Okres przewozu"),
    ("Підпис", "Signature", "Podpis"),
    ("Дата", "Date", "Data"),
];

impl Translator for GlossaryTranslator {
    fn name(&self) -> String {
        "словник службових фраз (без ШІ)".into()
    }
    fn translate(&self, text: &str, from: Lang, to: Lang) -> Result<String> {
        let col = |l: Lang, row: &(&'static str, &'static str, &'static str)| match l {
            Lang::Uk => row.0,
            Lang::En => row.1,
            Lang::Pl => row.2,
        };
        let mut out = text.to_string();
        for row in GLOSSARY {
            out = out.replace(col(from, row), col(to, row));
        }
        Ok(out)
    }
}

fn numbers(text: &str) -> Vec<String> {
    let mut v = Vec::new();
    let mut cur = String::new();
    for c in text.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() || (c == '.' && !cur.is_empty()) {
            cur.push(c);
        } else if !cur.is_empty() {
            v.push(cur.trim_end_matches('.').to_string());
            cur.clear();
        }
    }
    v
}

/// Перекладає з позначкою і перевіркою чисел. Якщо основний перекладач недоступний — словник.
pub fn translate_document(
    primary: Option<&dyn Translator>,
    text: &str,
    from: Lang,
    to: Lang,
) -> Translation {
    let (translator, out) = match primary.map(|t| (t.name(), t.translate(text, from, to))) {
        Some((n, Ok(t))) => (n, t),
        Some((n, Err(e))) => {
            let g = GlossaryTranslator;
            (
                format!("{} (основний «{n}» недоступний: {e})", g.name()),
                g.translate(text, from, to)
                    .unwrap_or_else(|_| text.to_string()),
            )
        }
        None => (
            GlossaryTranslator.name(),
            GlossaryTranslator
                .translate(text, from, to)
                .unwrap_or_else(|_| text.to_string()),
        ),
    };
    let have = numbers(&out);
    let mut missing: Vec<String> = numbers(text)
        .into_iter()
        .filter(|n| !have.contains(n))
        .collect();
    missing.dedup();
    Translation {
        from,
        to,
        translator,
        banner: mt_banner(to).into(),
        text: out,
        missing_numbers: missing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ot_core::Error;

    struct BadModel;
    impl TextModel for BadModel {
        fn name(&self) -> String {
            "погана".into()
        }
        fn complete(&self, _: &str, _: &str) -> Result<String> {
            Ok("Width 3.9 m".into())
        }
    }
    struct Offline;
    impl TextModel for Offline {
        fn name(&self) -> String {
            "offline".into()
        }
        fn complete(&self, _: &str, _: &str) -> Result<String> {
            Err(Error::Unavailable("немає".into()))
        }
    }

    #[test]
    fn checks_numbers_and_falls_back() {
        let src = "Ширина 3.9 м, Висота 4.3 м";
        let t = LlmTranslator { model: BadModel };
        let r = translate_document(Some(&t), src, Lang::Uk, Lang::En);
        assert_eq!(r.missing_numbers, vec!["4.3".to_string()]);
        assert!(r.banner.contains("MACHINE"));
        let off = LlmTranslator { model: Offline };
        let r = translate_document(Some(&off), src, Lang::Uk, Lang::Pl);
        assert!(r.text.contains("Szerokość 3.9"));
        assert!(r.translator.contains("недоступний"));
        assert!(r.missing_numbers.is_empty());
    }
}
