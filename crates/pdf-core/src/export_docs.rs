use crate::rtl::is_rtl_dominant;
use crate::{Result, inspect_pdf};
use lopdf::Document;
use std::fmt::Write as FmtWrite;
use std::io::Write as IoWrite;
use std::path::Path;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

fn document_title(path: &Path) -> String {
    if let Ok(meta) = inspect_pdf(path)
        && let Some(title) = meta.title
    {
        let trimmed = title.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    path.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Untitled Document".to_string())
}

fn page_paragraphs(doc: &Document, page_num: u32) -> Vec<String> {
    let positioned = doc
        .get_pages()
        .get(&page_num)
        .map(|id| crate::layout::extract_page_text(doc, *id))
        .unwrap_or_default();
    if positioned.trim().is_empty() {
        let raw = doc.extract_text(&[page_num]).unwrap_or_default();
        extract_page_paragraphs(&crate::rtl::fix_rtl_text(&raw))
    } else {
        extract_page_paragraphs(&positioned)
    }
}

fn extract_page_paragraphs(raw: &str) -> Vec<String> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut paragraphs = Vec::new();
    for line in normalized.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            paragraphs.push(trimmed.to_string());
        }
    }
    paragraphs
}

fn escape_xml_and_strip_ctrl(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for ch in input.chars() {
        // Strip characters forbidden in XML 1.0 (control chars other than tab, LF, CR)
        let code = ch as u32;
        let valid_xml_char = ch == '\t'
            || ch == '\n'
            || ch == '\r'
            || (0x20..=0xD7FF).contains(&code)
            || (0xE000..=0xFFFD).contains(&code)
            || (0x10000..=0x10FFFF).contains(&code);
        if !valid_xml_char {
            continue;
        }
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Export a PDF to clean Markdown with `# Document Title`, `## Page N` headers, and paragraph spacing.
/// Returns the number of pages exported.
pub fn export_to_markdown(input: &Path, output: &Path) -> Result<usize> {
    let doc = Document::load(input)?;
    let total = doc.get_pages().len() as u32;
    let title = document_title(input);

    let mut md = String::new();
    let _ = writeln!(md, "# {title}");

    for page_num in 1..=total {
        let _ = writeln!(md, "\n## Page {page_num}\n");
        let paragraphs = page_paragraphs(&doc, page_num);
        if paragraphs.is_empty() {
            let _ = writeln!(md, "_(No extractable text on this page)_");
        } else {
            for (idx, para) in paragraphs.iter().enumerate() {
                if idx > 0 {
                    md.push('\n');
                }
                let _ = writeln!(md, "{para}");
            }
        }
    }

    std::fs::write(output, md)?;
    Ok(total as usize)
}

/// Export a PDF to a standalone responsive HTML5 document with escaped text and page sections.
/// Returns the number of pages exported.
pub fn export_to_html(input: &Path, output: &Path) -> Result<usize> {
    let doc = Document::load(input)?;
    let total = doc.get_pages().len() as u32;
    let title = document_title(input);
    let escaped_title = escape_html(&title);

    let mut html = String::with_capacity(2048);
    let _ = write!(
        html,
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<title>{escaped_title}</title>
<style>
  :root {{ color-scheme: light dark; }}
  body {{
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif;
    line-height: 1.65;
    margin: 0;
    padding: 2rem 1rem;
    background: #f5f6f8;
    color: #181a1f;
  }}
  @media (prefers-color-scheme: dark) {{
    body {{ background: #121418; color: #e8eaed; }}
    .page {{ background: #1c1f26; border-color: #2c313c; }}
    .page h2 {{ color: #9aa4b2; border-bottom-color: #2c313c; }}
  }}
  main {{ max-width: 820px; margin: 0 auto; }}
  header h1 {{ margin: 0 0 1.5rem 0; font-size: 1.85rem; }}
  .page {{
    background: #ffffff;
    border: 1px solid #e2e5ea;
    border-radius: 10px;
    padding: 1.75rem 2rem;
    margin-bottom: 1.5rem;
    box-shadow: 0 2px 8px rgba(0, 0, 0, 0.04);
  }}
  .page h2 {{
    margin: 0 0 1rem 0;
    padding-bottom: 0.5rem;
    font-size: 0.95rem;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: #5f6978;
    border-bottom: 1px solid #eceef2;
  }}
  .page p {{ margin: 0 0 0.85rem 0; white-space: pre-wrap; }}
  .page p:last-child {{ margin-bottom: 0; }}
  .empty {{ color: #8892a0; font-style: italic; }}
</style>
</head>
<body>
<main>
<header><h1>{escaped_title}</h1></header>
"#
    );

    for page_num in 1..=total {
        let _ = writeln!(html, r#"<section class="page" data-page="{page_num}">"#);
        let _ = writeln!(html, "  <h2>Page {page_num}</h2>");
        let paragraphs = page_paragraphs(&doc, page_num);
        if paragraphs.is_empty() {
            let _ = writeln!(
                html,
                r#"  <p class="empty">(No extractable text on this page)</p>"#
            );
        } else {
            for para in paragraphs {
                if is_rtl_dominant(&para) {
                    let _ = writeln!(html, "  <p dir=\"rtl\">{}</p>", escape_html(&para));
                } else {
                    let _ = writeln!(html, "  <p>{}</p>", escape_html(&para));
                }
            }
        }
        let _ = writeln!(html, "</section>");
    }

    html.push_str("</main>\n</body>\n</html>\n");
    std::fs::write(output, html)?;
    Ok(total as usize)
}

const CONTENT_TYPES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>
"#;

const ROOT_RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>
"#;

const DOCUMENT_RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>
"#;

/// Export a PDF to a valid Office Open XML `.docx` archive with properly escaped paragraphs
/// and page breaks - 100% pure Rust with zero external dependencies.
/// Returns the number of pages exported.
pub fn export_to_docx(input: &Path, output: &Path) -> Result<usize> {
    let doc = Document::load(input)?;
    let total = doc.get_pages().len() as u32;
    let title = document_title(input);

    let mut body = String::with_capacity(4096);
    body.push_str(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <w:body>
"#,
    );

    // Document title paragraph
    let escaped_title = escape_xml_and_strip_ctrl(&title);
    let _ = writeln!(
        body,
        r#"    <w:p><w:pPr><w:spacing w:after="240"/></w:pPr><w:r><w:rPr><w:b/><w:sz w:val="32"/></w:rPr><w:t xml:space="preserve">{escaped_title}</w:t></w:r></w:p>"#
    );

    for page_num in 1..=total {
        if page_num > 1 {
            body.push_str("    <w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>\n");
        }

        let _ = writeln!(
            body,
            r#"    <w:p><w:pPr><w:spacing w:before="120" w:after="140"/></w:pPr><w:r><w:rPr><w:b/><w:color w:val="556070"/><w:sz w:val="22"/></w:rPr><w:t xml:space="preserve">Page {page_num}</w:t></w:r></w:p>"#
        );

        let paragraphs = page_paragraphs(&doc, page_num);
        if paragraphs.is_empty() {
            body.push_str(
                "    <w:p><w:r><w:rPr><w:i/><w:color w:val=\"888888\"/></w:rPr><w:t xml:space=\"preserve\">(No extractable text on this page)</w:t></w:r></w:p>\n",
            );
        } else {
            for para in paragraphs {
                let escaped = escape_xml_and_strip_ctrl(&para);
                if is_rtl_dominant(&para) {
                    let _ = writeln!(
                        body,
                        r#"    <w:p><w:pPr><w:bidi/><w:jc w:val="right"/><w:spacing w:after="120"/></w:pPr><w:r><w:rPr><w:rtl/><w:rFonts w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr><w:t xml:space="preserve">{escaped}</w:t></w:r></w:p>"#
                    );
                } else {
                    let _ = writeln!(
                        body,
                        r#"    <w:p><w:pPr><w:spacing w:after="120"/></w:pPr><w:r><w:rPr><w:sz w:val="22"/></w:rPr><w:t xml:space="preserve">{escaped}</w:t></w:r></w:p>"#
                    );
                }
            }
        }
    }

    body.push_str(
        r#"    <w:sectPr>
      <w:pgSz w:w="11906" w:h="16838"/>
      <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
    </w:sectPr>
  </w:body>
</w:document>
"#,
    );

    let file = std::fs::File::create(output)?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    zip.start_file("[Content_Types].xml", options)?;
    zip.write_all(CONTENT_TYPES_XML.as_bytes())?;

    zip.start_file("_rels/.rels", options)?;
    zip.write_all(ROOT_RELS_XML.as_bytes())?;

    zip.start_file("word/_rels/document.xml.rels", options)?;
    zip.write_all(DOCUMENT_RELS_XML.as_bytes())?;

    zip.start_file("word/document.xml", options)?;
    zip.write_all(body.as_bytes())?;

    zip.finish()?;
    Ok(total as usize)
}
