//! Спільні трейти для мовних моделей і моделей із зором.

use ot_core::Result;

pub trait TextModel {
    fn name(&self) -> String;
    fn complete(&self, system: &str, prompt: &str) -> Result<String>;
}

pub trait VisionModel {
    fn name(&self) -> String;
    /// `png` — зображення у форматі PNG.
    fn describe(&self, png: &[u8], prompt: &str) -> Result<String>;
}

/// Витягує перший JSON-об'єкт з відповіді моделі (моделі часто обгортають JSON текстом або ```).
pub fn extract_json(text: &str) -> Option<serde_json::Value> {
    let start = text.find('{')?;
    let bytes = text.as_bytes();
    let (mut depth, mut in_str, mut esc) = (0i32, false, false);
    for (i, &b) in bytes.iter().enumerate().skip(start) {
        if in_str {
            match (esc, b) {
                (true, _) => esc = false,
                (false, b'\\') => esc = true,
                (false, b'"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return serde_json::from_str(&text[start..=i]).ok();
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn json_in_text() {
        let v = extract_json("Ось відповідь:\n```json\n{\"a\": {\"b\": \"}\"}, \"c\": 1}\n```")
            .unwrap();
        assert_eq!(v["c"], 1);
        assert!(extract_json("без json").is_none());
    }
}
