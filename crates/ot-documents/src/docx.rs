//! Мінімальний генератор DOCX (Office Open XML) без шаблонів. Відкривається у Word і LibreOffice.

use crate::model::{Block, Document};
use std::io::Write;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn run(text: &str, bold: bool, size_half_pt: u32, color: Option<&str>) -> String {
    let mut rpr = String::from("<w:rPr><w:rFonts w:ascii=\"Times New Roman\" w:hAnsi=\"Times New Roman\" w:cs=\"Times New Roman\"/>");
    if bold {
        rpr.push_str("<w:b/>");
    }
    if let Some(c) = color {
        rpr.push_str(&format!("<w:color w:val=\"{c}\"/>"));
    }
    rpr.push_str(&format!("<w:sz w:val=\"{size_half_pt}\"/></w:rPr>"));
    format!(
        "<w:r>{rpr}<w:t xml:space=\"preserve\">{}</w:t></w:r>",
        esc(text)
    )
}

fn para(inner: &str, center: bool) -> String {
    let ppr = if center {
        "<w:pPr><w:jc w:val=\"center\"/></w:pPr>"
    } else {
        ""
    };
    format!("<w:p>{ppr}{inner}</w:p>")
}

/// Простий розбір **жирного** в рядку.
fn rich(text: &str, size: u32) -> String {
    let mut out = String::new();
    for (i, part) in text.split("**").enumerate() {
        if !part.is_empty() {
            out.push_str(&run(part, i % 2 == 1, size, None));
        }
    }
    out
}

pub fn document_xml(doc: &Document) -> String {
    let mut body = String::new();
    for b in &doc.blocks {
        match b {
            Block::Heading(l, t) => body.push_str(&para(
                &run(t, true, if *l <= 1 { 32 } else { 28 }, None),
                *l <= 1,
            )),
            Block::Para(t) => body.push_str(&para(&rich(t, 24), false)),
            Block::Warning(t) => body.push_str(&para(&run(t, true, 24, Some("C00000")), false)),
            Block::Bullets(v) => {
                for i in v {
                    body.push_str(&para(&rich(&format!("• {i}"), 24), false));
                }
            }
            Block::Table { header, rows } => {
                let border = "<w:tblBorders><w:top w:val=\"single\" w:sz=\"4\"/><w:left w:val=\"single\" w:sz=\"4\"/><w:bottom w:val=\"single\" w:sz=\"4\"/><w:right w:val=\"single\" w:sz=\"4\"/><w:insideH w:val=\"single\" w:sz=\"4\"/><w:insideV w:val=\"single\" w:sz=\"4\"/></w:tblBorders>";
                body.push_str(&format!(
                    "<w:tbl><w:tblPr><w:tblW w:w=\"5000\" w:type=\"pct\"/>{border}</w:tblPr>"
                ));
                let mut row = |cells: &[String], bold: bool| {
                    body.push_str("<w:tr>");
                    for c in cells {
                        body.push_str(&format!(
                            "<w:tc><w:tcPr><w:tcW w:w=\"0\" w:type=\"auto\"/></w:tcPr>{}</w:tc>",
                            para(&run(c, bold, 22, None), false)
                        ));
                    }
                    body.push_str("</w:tr>");
                };
                row(header, true);
                for r in rows {
                    row(r, false);
                }
                body.push_str("</w:tbl>");
                body.push_str(&para("", false));
            }
            Block::Signature(who) => {
                body.push_str(&para("", false));
                body.push_str(&para(
                    &run(&format!("______________________ ({who})"), false, 24, None),
                    false,
                ));
            }
        }
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{body}\
<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1134\" w:right=\"850\" w:bottom=\"1134\" w:left=\"1701\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/></w:sectPr>\
</w:body></w:document>"
    )
}

pub fn to_docx(doc: &Document) -> ot_core::Result<Vec<u8>> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let opt = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let files: [(&str, String); 4] = [
            ("[Content_Types].xml", "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/><Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/></Types>".into()),
            ("_rels/.rels", "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/></Relationships>".into()),
            ("docProps/core.xml", format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{}</dc:title><dc:creator>oversize-transport (чернетка)</dc:creator></cp:coreProperties>", esc(&doc.title))),
            ("word/document.xml", document_xml(doc)),
        ];
        for (name, content) in files {
            z.start_file(name, opt)
                .map_err(|e| ot_core::Error::invalid(format!("zip: {e}")))?;
            z.write_all(content.as_bytes())?;
        }
        z.finish()
            .map_err(|e| ot_core::Error::invalid(format!("zip: {e}")))?;
    }
    Ok(buf.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ot_core::Lang;

    #[test]
    fn docx_is_zip_with_document() {
        let d = Document {
            id: "t".into(),
            title: "Тест <&>".into(),
            lang: Lang::Uk,
            blocks: vec![
                Block::Heading(1, "Заява".into()),
                Block::Para("**Жирний** і звичайний".into()),
                Block::Table {
                    header: vec!["А".into()],
                    rows: vec![vec!["1".into()]],
                },
            ],
        };
        let bytes = to_docx(&d).unwrap();
        assert_eq!(&bytes[..2], b"PK");
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut s = String::new();
        std::io::Read::read_to_string(&mut z.by_name("word/document.xml").unwrap(), &mut s)
            .unwrap();
        assert!(s.contains("Заява") && s.contains("<w:tbl>") && s.contains("<w:b/>"));
    }
}
