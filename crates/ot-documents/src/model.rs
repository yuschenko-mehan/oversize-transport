//! Проста модель документа, з якої генеруються Markdown і DOCX.

use ot_core::Lang;

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(u8, String),
    Para(String),
    Warning(String),
    Bullets(Vec<String>),
    Table {
        header: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    /// Місце для підпису: підпис ставить людина.
    Signature(String),
}

#[derive(Clone, Debug)]
pub struct Document {
    /// Ім'я файлу без розширення.
    pub id: String,
    pub title: String,
    pub lang: Lang,
    pub blocks: Vec<Block>,
}

fn md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

impl Document {
    pub fn to_markdown(&self) -> String {
        let mut s = String::new();
        for b in &self.blocks {
            match b {
                Block::Heading(l, t) => s.push_str(&format!(
                    "{} {t}\n\n",
                    "#".repeat((*l).clamp(1, 6) as usize)
                )),
                Block::Para(t) => s.push_str(&format!("{t}\n\n")),
                Block::Warning(t) => s.push_str(&format!("> **{t}**\n\n")),
                Block::Bullets(v) => {
                    for i in v {
                        s.push_str(&format!("- {i}\n"));
                    }
                    s.push('\n');
                }
                Block::Table { header, rows } => {
                    s.push_str(&format!(
                        "| {} |\n",
                        header
                            .iter()
                            .map(|h| md_cell(h))
                            .collect::<Vec<_>>()
                            .join(" | ")
                    ));
                    s.push_str(&format!("|{}\n", "---|".repeat(header.len())));
                    for r in rows {
                        s.push_str(&format!(
                            "| {} |\n",
                            r.iter().map(|c| md_cell(c)).collect::<Vec<_>>().join(" | ")
                        ));
                    }
                    s.push('\n');
                }
                Block::Signature(who) => {
                    s.push_str(&format!("\n______________________ ({who})\n\n"))
                }
            }
        }
        s
    }

    /// Увесь текст документа (для пошуку й перекладу).
    pub fn plain_text(&self) -> String {
        self.to_markdown()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn md() {
        let d = Document {
            id: "x".into(),
            title: "t".into(),
            lang: Lang::Uk,
            blocks: vec![
                Block::Heading(1, "Заява".into()),
                Block::Warning("ЧЕРНЕТКА".into()),
                Block::Table {
                    header: vec!["a".into(), "b".into()],
                    rows: vec![vec!["1|2".into(), "3".into()]],
                },
                Block::Signature("підпис".into()),
            ],
        };
        let m = d.to_markdown();
        assert!(m.starts_with("# Заява"));
        assert!(m.contains("1\\|2"));
        assert!(m.contains("(підпис)"));
    }
}
