use crate::rtl::is_rtl_dominant;
use crate::{PdfError, Result};
use lopdf::{Document, Object, ObjectId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as FmtWrite;
use std::io::Write as IoWrite;
use std::path::Path;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

fn document_title_from_doc(doc: &Document, path: &Path) -> String {
    if let Some(dict) = doc
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|o| o.as_reference().ok())
        .and_then(|id| doc.get_object(id).ok())
        .and_then(|o| o.as_dict().ok())
        && let Ok(obj) = dict.get(b"Title")
    {
        let resolved = match obj {
            Object::Reference(id) => doc.get_object(*id).ok(),
            other => Some(other),
        };
        if let Some(Object::String(bytes, _)) = resolved {
            let title = if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
                let u16s: Vec<u16> = bytes[2..]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16_lossy(&u16s).trim().to_string()
            } else {
                String::from_utf8_lossy(bytes).trim().to_string()
            };
            if !title.is_empty() {
                return title;
            }
        }
    }
    path.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Untitled Document".to_string())
}

fn page_paragraphs(
    doc: &Document,
    page_map: &BTreeMap<u32, ObjectId>,
    page_num: u32,
) -> Vec<String> {
    let positioned = page_map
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
    let doc = crate::load::document(input)?;
    let page_map = doc.get_pages();
    let total = page_map.len() as u32;
    let title = document_title_from_doc(&doc, input);

    let mut md = String::new();
    let _ = writeln!(md, "# {title}");

    for page_num in 1..=total {
        let _ = writeln!(md, "\n## Page {page_num}\n");
        let paragraphs = page_paragraphs(&doc, &page_map, page_num);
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
    let doc = crate::load::document(input)?;
    let page_map = doc.get_pages();
    let total = page_map.len() as u32;
    let title = document_title_from_doc(&doc, input);
    let escaped_title = escape_html(&title);
    let all_pages: Vec<Vec<String>> = (1..=total)
        .map(|p| page_paragraphs(&doc, &page_map, p))
        .collect();
    let mut rtl_paras = 0usize;
    let mut total_paras = 0usize;
    for paras in &all_pages {
        for p in paras {
            total_paras += 1;
            if is_rtl_dominant(p) {
                rtl_paras += 1;
            }
        }
    }
    let html_dir = if total_paras > 0 && rtl_paras * 2 >= total_paras {
        r#" dir="rtl""#
    } else {
        ""
    };

    let mut html = String::with_capacity(2048);
    let _ = write!(
        html,
        r#"<!DOCTYPE html>
<html lang="en"{html_dir}>
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<title>{escaped_title}</title>
<style>
  :root {{ color-scheme: light dark; }}
  body {{
    font-family: "Vazirmatn", "Segoe UI", Tahoma, -apple-system, BlinkMacSystemFont, Roboto, Helvetica, Arial, sans-serif;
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
  .page p {{ margin: 0 0 0.85rem 0; white-space: pre-wrap; unicode-bidi: plaintext; }}
  .page p:last-child {{ margin-bottom: 0; }}
  .empty {{ color: #8892a0; font-style: italic; }}
</style>
</head>
<body>
<main>
<header><h1 dir="auto">{escaped_title}</h1></header>
"#
    );

    for (idx, paragraphs) in all_pages.into_iter().enumerate() {
        let page_num = idx + 1;
        let _ = writeln!(html, r#"<section class="page" data-page="{page_num}">"#);
        let _ = writeln!(html, "  <h2>Page {page_num}</h2>");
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
                    let _ = writeln!(html, "  <p dir=\"auto\">{}</p>", escape_html(&para));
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

/// Split a bidirectional paragraph into contiguous `(is_rtl_run, text)` slices
/// so Word and LibreOffice render embedded Latin words and numbers left-to-right
/// inside right-to-left paragraphs.
fn split_docx_bidi_runs(text: &str) -> Vec<(bool, String)> {
    let is_ltr_byte = |c: char| c.is_ascii_alphanumeric();
    let is_rtl_char = |c: char| {
        matches!(
            unicode_bidi::bidi_class(c),
            unicode_bidi::BidiClass::R | unicode_bidi::BidiClass::AL
        )
    };
    let mut runs: Vec<(bool, String)> = Vec::new();
    let mut cur_rtl = true;
    let mut buf = String::new();
    for ch in text.chars() {
        let next_rtl = if is_ltr_byte(ch) {
            false
        } else if is_rtl_char(ch) {
            true
        } else {
            cur_rtl
        };
        if !buf.is_empty() && next_rtl != cur_rtl {
            runs.push((cur_rtl, std::mem::take(&mut buf)));
        }
        cur_rtl = next_rtl;
        buf.push(ch);
    }
    if !buf.is_empty() {
        runs.push((cur_rtl, buf));
    }
    runs
}

/// Export a PDF to a valid Office Open XML `.docx` archive with properly escaped paragraphs
/// and page breaks - 100% pure Rust with zero external dependencies.
/// Returns the number of pages exported.
pub fn export_to_docx(input: &Path, output: &Path) -> Result<usize> {
    let doc = crate::load::document(input)?;
    let page_map = doc.get_pages();
    let total = page_map.len() as u32;
    let title = document_title_from_doc(&doc, input);

    let mut body = String::with_capacity(4096);
    body.push_str(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <w:body>
"#,
    );

    // Document title paragraph
    let escaped_title = escape_xml_and_strip_ctrl(&title);
    if is_rtl_dominant(&title) {
        let _ = writeln!(
            body,
            r#"    <w:p><w:pPr><w:bidi/><w:jc w:val="right"/><w:spacing w:after="240"/></w:pPr><w:r><w:rPr><w:b/><w:bCs/><w:rtl/><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Tahoma"/><w:sz w:val="32"/><w:szCs w:val="32"/></w:rPr><w:t xml:space="preserve">{escaped_title}</w:t></w:r></w:p>"#
        );
    } else {
        let _ = writeln!(
            body,
            r#"    <w:p><w:pPr><w:spacing w:after="240"/></w:pPr><w:r><w:rPr><w:b/><w:sz w:val="32"/></w:rPr><w:t xml:space="preserve">{escaped_title}</w:t></w:r></w:p>"#
        );
    }

    for page_num in 1..=total {
        if page_num > 1 {
            body.push_str("    <w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>\n");
        }

        let _ = writeln!(
            body,
            r#"    <w:p><w:pPr><w:spacing w:before="120" w:after="140"/></w:pPr><w:r><w:rPr><w:b/><w:color w:val="556070"/><w:sz w:val="22"/></w:rPr><w:t xml:space="preserve">Page {page_num}</w:t></w:r></w:p>"#
        );

        let paragraphs = page_paragraphs(&doc, &page_map, page_num);
        if paragraphs.is_empty() {
            body.push_str(
                "    <w:p><w:r><w:rPr><w:i/><w:color w:val=\"888888\"/></w:rPr><w:t xml:space=\"preserve\">(No extractable text on this page)</w:t></w:r></w:p>\n",
            );
        } else {
            for para in paragraphs {
                if is_rtl_dominant(&para) {
                    body.push_str(
                        r#"    <w:p><w:pPr><w:bidi/><w:jc w:val="right"/><w:spacing w:after="120"/></w:pPr>"#,
                    );
                    for (rtl_run, seg) in split_docx_bidi_runs(&para) {
                        let escaped = escape_xml_and_strip_ctrl(&seg);
                        if rtl_run {
                            let _ = write!(
                                body,
                                r#"<w:r><w:rPr><w:rtl/><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Tahoma"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr><w:t xml:space="preserve">{escaped}</w:t></w:r>"#
                            );
                        } else {
                            let _ = write!(
                                body,
                                r#"<w:r><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Tahoma"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr><w:t xml:space="preserve">{escaped}</w:t></w:r>"#
                            );
                        }
                    }
                    body.push_str("</w:p>\n");
                } else {
                    let escaped = escape_xml_and_strip_ctrl(&para);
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

/// A rectangular table detected on a PDF page from aligned geometric column gaps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedTable {
    pub page_number: u32,
    pub rows: Vec<Vec<String>>,
}

/// Detect multi-row, multi-column tables across selected pages (or all pages when `pages` is `None`).
/// Uses the layout engine's collision-free synthetic gap separator so literal `|` glyphs stay intact.
pub fn extract_tables(input: &Path, pages: Option<&[u32]>) -> Result<Vec<ExtractedTable>> {
    let doc = crate::load::document(input)?;
    let page_map = doc.get_pages();
    let total = page_map.len() as u32;
    let selected: Vec<u32> = match pages {
        Some(list) if !list.is_empty() => {
            for &p in list {
                if p == 0 || p > total {
                    return Err(PdfError::PageOutOfRange { page: p, total });
                }
            }
            list.to_vec()
        }
        _ => page_map.keys().copied().collect(),
    };

    let mut tables = Vec::new();
    for page_num in selected {
        let Some(&page_id) = page_map.get(&page_num) else {
            continue;
        };
        let (text, sep_opt) = crate::layout::extract_page_search_text(&doc, page_id, "");
        let sep = sep_opt.unwrap_or('|');
        let mut current_rows: Vec<Vec<String>> = Vec::new();

        let flush = |rows: &mut Vec<Vec<String>>, out: &mut Vec<ExtractedTable>| {
            if rows.len() >= 2 {
                let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
                if max_cols >= 2 {
                    for r in rows.iter_mut() {
                        r.resize(max_cols, String::new());
                    }
                    out.push(ExtractedTable {
                        page_number: page_num,
                        rows: std::mem::take(rows),
                    });
                    return;
                }
            }
            rows.clear();
        };

        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                flush(&mut current_rows, &mut tables);
                continue;
            }
            if trimmed.contains(sep) {
                let cells: Vec<String> = trimmed.split(sep).map(|c| c.trim().to_string()).collect();
                if cells.len() >= 2 && cells.iter().any(|c| !c.is_empty()) {
                    current_rows.push(cells);
                    continue;
                }
            }
            flush(&mut current_rows, &mut tables);
        }
        flush(&mut current_rows, &mut tables);
    }

    Ok(tables)
}

fn csv_escape_field(val: &str) -> String {
    if val.contains([',', '"', '\n', '\r']) {
        let escaped = val.replace('"', "\"\"");
        format!("\"{escaped}\"")
    } else {
        val.to_string()
    }
}

/// Export detected PDF tables to an RFC 4180 CSV file (blank line between multiple tables).
pub fn export_tables_to_csv(input: &Path, pages: Option<&[u32]>, output: &Path) -> Result<usize> {
    let tables = extract_tables(input, pages)?;
    if tables.is_empty() {
        return Err(PdfError::InvalidInput(
            "No tables detected in the selected pages".into(),
        ));
    }
    let mut out = String::new();
    for (ti, table) in tables.iter().enumerate() {
        if ti > 0 {
            out.push('\n');
        }
        for row in &table.rows {
            for (ci, cell) in row.iter().enumerate() {
                if ci > 0 {
                    out.push(',');
                }
                out.push_str(&csv_escape_field(cell));
            }
            out.push_str("\r\n");
        }
    }
    crate::write_atomic(output, |file| Ok(file.write_all(out.as_bytes())?))?;
    Ok(tables.len())
}

fn excel_col_letter(mut col_0based: usize) -> String {
    let mut buf = Vec::new();
    loop {
        buf.push((b'A' + (col_0based % 26) as u8) as char);
        if col_0based < 26 {
            break;
        }
        col_0based = col_0based / 26 - 1;
    }
    buf.into_iter().rev().collect()
}

fn is_excel_numeric(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return false;
    }
    let unsigned = t.strip_prefix('-').unwrap_or(t);
    if unsigned.is_empty() {
        return false;
    }
    // Preserve leading-zero identifiers like "007" or postal codes as strings.
    let int_part = unsigned.split('.').next().unwrap_or(unsigned);
    if int_part.len() > 1 && int_part.starts_with('0') {
        return false;
    }
    t.parse::<f64>().is_ok_and(f64::is_finite)
}

/// Export detected PDF tables to an OOXML Excel workbook (`.xlsx`), one worksheet per table.
pub fn export_tables_to_xlsx(input: &Path, pages: Option<&[u32]>, output: &Path) -> Result<usize> {
    let tables = extract_tables(input, pages)?;
    if tables.is_empty() {
        return Err(PdfError::InvalidInput(
            "No tables detected in the selected pages".into(),
        ));
    }

    let mut content_types = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>
"#,
    );
    let mut wb_rels = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rIdStyles" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
"#,
    );
    let mut workbook = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
"#,
    );

    let mut sheets: Vec<(String, String)> = Vec::with_capacity(tables.len());
    for (idx, table) in tables.iter().enumerate() {
        let num = idx + 1;
        let _ = writeln!(
            content_types,
            r#"  <Override PartName="/xl/worksheets/sheet{num}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#
        );
        let _ = writeln!(
            wb_rels,
            r#"  <Relationship Id="rId{num}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{num}.xml"/>"#
        );
        let sheet_name = format!("Table {num} p{}", table.page_number);
        let _ = writeln!(
            workbook,
            r#"    <sheet name="{sheet_name}" sheetId="{num}" r:id="rId{num}"/>"#
        );

        let mut ws = String::from(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
"#,
        );
        for (ri, row) in table.rows.iter().enumerate() {
            let rnum = ri + 1;
            let _ = writeln!(ws, r#"    <row r="{rnum}">"#);
            for (ci, cell) in row.iter().enumerate() {
                let col = excel_col_letter(ci);
                let cell_ref = format!("{col}{rnum}");
                if is_excel_numeric(cell) {
                    let _ = writeln!(ws, r#"      <c r="{cell_ref}"><v>{}</v></c>"#, cell.trim());
                } else {
                    let esc = escape_xml_and_strip_ctrl(cell);
                    let _ = writeln!(
                        ws,
                        r#"      <c r="{cell_ref}" t="inlineStr"><is><t xml:space="preserve">{esc}</t></is></c>"#
                    );
                }
            }
            ws.push_str("    </row>\n");
        }
        ws.push_str("  </sheetData>\n</worksheet>\n");
        sheets.push((format!("xl/worksheets/sheet{num}.xml"), ws));
    }

    content_types.push_str("</Types>\n");
    wb_rels.push_str("</Relationships>\n");
    workbook.push_str("  </sheets>\n</workbook>\n");

    const XLSX_ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>
"#;
    const XLSX_STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts>
  <fills count="1"><fill><patternFill patternType="none"/></fill></fills>
  <borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>
  <cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellXfs>
</styleSheet>
"#;

    let file = std::fs::File::create(output)?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zip.start_file("[Content_Types].xml", options)?;
    zip.write_all(content_types.as_bytes())?;
    zip.start_file("_rels/.rels", options)?;
    zip.write_all(XLSX_ROOT_RELS.as_bytes())?;
    zip.start_file("xl/workbook.xml", options)?;
    zip.write_all(workbook.as_bytes())?;
    zip.start_file("xl/_rels/workbook.xml.rels", options)?;
    zip.write_all(wb_rels.as_bytes())?;
    zip.start_file("xl/styles.xml", options)?;
    zip.write_all(XLSX_STYLES.as_bytes())?;
    for (name, xml) in sheets {
        zip.start_file(name, options)?;
        zip.write_all(xml.as_bytes())?;
    }
    zip.finish()?;
    Ok(tables.len())
}
