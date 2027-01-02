//! Offline citation extraction, BibTeX/APA/IEEE/Markdown formatting, and
//! supporting quote finder across local PDF collections.
//!
//! Pure Rust, zero new dependencies, zero `unsafe`, zero network calls.

use crate::inspect::read_info_string;
use crate::{PdfError, Result};
use lopdf::{Document, Object};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

const MAX_TITLE_CHARS: usize = 200;
const MAX_QUOTE_CHARS: usize = 260;

const STOP_WORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "but", "by", "for", "from", "has", "have", "in",
    "into", "is", "it", "its", "of", "on", "or", "our", "s", "so", "such", "that", "the", "their",
    "them", "then", "there", "these", "they", "this", "to", "was", "we", "were", "what", "when",
    "where", "which", "while", "who", "will", "with", "would",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CitationStyle {
    BibTex,
    Apa,
    Ieee,
    Markdown,
}

impl CitationStyle {
    pub fn from_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bibtex" | "bib" => Some(Self::BibTex),
            "apa" => Some(Self::Apa),
            "ieee" => Some(Self::Ieee),
            "markdown" | "md" => Some(Self::Markdown),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfCitation {
    pub path: String,
    pub cite_key: String,
    pub title: String,
    pub authors: Vec<String>,
    pub year: Option<u16>,
    pub doi: Option<String>,
    pub arxiv_id: Option<String>,
    pub bibtex: String,
    pub apa: String,
    pub ieee: String,
    pub markdown: String,
}

impl PdfCitation {
    pub fn format_style(&self, style: CitationStyle) -> &str {
        match style {
            CitationStyle::BibTex => &self.bibtex,
            CitationStyle::Apa => &self.apa,
            CitationStyle::Ieee => &self.ieee,
            CitationStyle::Markdown => &self.markdown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuoteCitation {
    pub path: String,
    pub file_name: String,
    pub page_number: u32,
    pub score: f32,
    pub quote: String,
    pub cite_key: String,
    pub inline_citation: String,
    pub citation: PdfCitation,
}

fn info_dict(doc: &Document) -> Option<&lopdf::Dictionary> {
    let obj = doc.trailer.get(b"Info").ok()?;
    match obj {
        Object::Reference(id) => doc.get_object(*id).ok()?.as_dict().ok(),
        Object::Dictionary(d) => Some(d),
        _ => None,
    }
}

fn extract_page_text_with_fallback(
    doc: &Document,
    page_num: u32,
    page_id: lopdf::ObjectId,
) -> String {
    let positioned = crate::layout::extract_page_text(doc, page_id);
    if positioned.trim().is_empty() {
        let raw = doc.extract_text(&[page_num]).unwrap_or_default();
        crate::rtl::fix_rtl_text(&raw)
    } else {
        positioned
    }
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.char_indices();
    if let Some((idx, _)) = chars.nth(max_chars) {
        let cut = s[..idx]
            .rfind(char::is_whitespace)
            .filter(|&p| p > idx / 2)
            .unwrap_or(idx);
        s[..cut].trim().to_string()
    } else {
        s.to_string()
    }
}

fn clean_file_stem(path: &Path) -> String {
    let raw = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "document".to_string());
    let spaced = raw.replace(['_', '-'], " ");
    let collapsed = collapse_ws(&spaced);
    if collapsed.is_empty() {
        "document".to_string()
    } else {
        collapsed
    }
}

fn is_generic_title(title: &str) -> bool {
    let lo = title.trim().to_ascii_lowercase();
    lo.is_empty()
        || lo == "untitled"
        || lo == "document"
        || lo.starts_with("microsoft word")
        || lo.starts_with("powerpoint presentation")
        || lo.ends_with(".pdf")
        || lo.ends_with(".docx")
        || lo.ends_with(".tex")
}

fn parse_authors(raw: &str) -> Vec<String> {
    let cleaned = collapse_ws(raw);
    if cleaned.is_empty() {
        return Vec::new();
    }
    let parts: Vec<String> = if cleaned.contains(';') {
        cleaned.split(';').map(str::to_string).collect()
    } else if cleaned.contains(" and ") || cleaned.contains(" & ") {
        cleaned
            .replace(" & ", ";")
            .replace(", and ", ";")
            .replace(" and ", ";")
            .split(';')
            .map(str::to_string)
            .collect()
    } else if cleaned.matches(',').count() >= 2 {
        cleaned.split(',').map(str::to_string).collect()
    } else {
        vec![cleaned]
    };

    parts
        .into_iter()
        .map(|p| p.trim().trim_matches(',').trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

fn extract_year_from_pdf_date(raw: &str) -> Option<u16> {
    let s = raw.trim().strip_prefix("D:").unwrap_or(raw.trim());
    if s.len() >= 4 && s.as_bytes()[..4].iter().all(u8::is_ascii_digit) {
        let y: u16 = s[..4].parse().ok()?;
        if (1900..=2099).contains(&y) {
            return Some(y);
        }
    }
    None
}

fn extract_year_from_text(text: &str) -> Option<u16> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 4 <= bytes.len() {
        let prev_is_digit = i > 0 && bytes[i - 1].is_ascii_digit();
        let next_is_digit = i + 4 < bytes.len() && bytes[i + 4].is_ascii_digit();
        if !prev_is_digit
            && !next_is_digit
            && bytes[i..i + 4].iter().all(u8::is_ascii_digit)
            && let Ok(y) = text[i..i + 4].parse::<u16>()
            && (1900..=2099).contains(&y)
        {
            return Some(y);
        }
        i += 1;
    }
    None
}

fn is_valid_doi_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'/' | b';' | b'(' | b')' | b':')
}

fn extract_doi(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 8 < bytes.len() {
        if bytes[i] == b'1' && bytes[i + 1] == b'0' && bytes[i + 2] == b'.' {
            let prev_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'.');
            if prev_ok {
                let mut j = i + 3;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                let reg_len = j - (i + 3);
                if (4..=9).contains(&reg_len) && j < bytes.len() && bytes[j] == b'/' {
                    let mut k = j + 1;
                    while k < bytes.len() && is_valid_doi_char(bytes[k]) {
                        k += 1;
                    }
                    if k > j + 1 {
                        let candidate = text[i..k]
                            .trim_end_matches(['.', ',', ';', ':', ')', ']', '}', '"', '\'', '>']);
                        // Restore balanced closing ')' if the DOI itself had '(' (rare).
                        let trimmed = if candidate.contains('(') && text[i..k].ends_with(')') {
                            let open = candidate.matches('(').count();
                            let close = candidate.matches(')').count();
                            if close < open {
                                &text[i..candidate.len() + i + 1]
                            } else {
                                candidate
                            }
                        } else {
                            candidate
                        };
                        if let Some((_, suffix)) = trimmed.split_once('/')
                            && !suffix.is_empty()
                        {
                            return Some(trimmed.to_string());
                        }
                    }
                }
            }
        }
        i += 1;
    }
    None
}

fn extract_arxiv_id(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find("arxiv") {
        let pos = search_from + rel;
        let bytes = text.as_bytes();
        let mut i = pos + 5;
        if i < bytes.len() && bytes[i] == b':' {
            i += 1;
        } else {
            search_from = pos + 5;
            continue;
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i - start != 4 || i >= bytes.len() || bytes[i] != b'.' {
            search_from = pos + 5;
            continue;
        }
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let frac_len = i - frac_start;
        if !(4..=5).contains(&frac_len) {
            search_from = pos + 5;
            continue;
        }
        // Optional version suffix: v1, v2, ...
        if i < bytes.len() && (bytes[i] == b'v' || bytes[i] == b'V') {
            let v_pos = i;
            i += 1;
            let num_start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i == num_start {
                i = v_pos;
            }
        }
        return Some(text[start..i].to_string());
    }
    None
}

fn pick_title_from_page_text(page_text: &str) -> Option<String> {
    for raw_line in page_text.lines() {
        let line = collapse_ws(raw_line);
        if line.len() < 6 {
            continue;
        }
        let lo = line.to_ascii_lowercase();
        if lo.starts_with("arxiv:")
            || lo.starts_with("doi:")
            || lo.starts_with("http://")
            || lo.starts_with("https://")
            || lo.starts_with("page ")
            || line
                .chars()
                .all(|c| c.is_ascii_digit() || c == '/' || c == '-')
        {
            continue;
        }
        return Some(truncate_chars(&line, MAX_TITLE_CHARS));
    }
    None
}

fn ascii_word(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase()
}

fn author_last_name(author: &str) -> String {
    let trimmed = author.trim();
    if let Some((last, _)) = trimmed.split_once(',') {
        let l = last.trim();
        if !l.is_empty() {
            return l.to_string();
        }
    }
    trimmed
        .split_whitespace()
        .last()
        .unwrap_or(trimmed)
        .to_string()
}

fn make_cite_key(authors: &[String], year: Option<u16>, title: &str) -> String {
    let title_word = title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .find(|w| {
            let lo = w.to_ascii_lowercase();
            lo.len() >= 2 && !STOP_WORDS.contains(&lo.as_str())
        })
        .map(ascii_word)
        .filter(|w| !w.is_empty())
        .unwrap_or_else(|| "doc".to_string());

    let author_part = authors
        .first()
        .map(|a| ascii_word(&author_last_name(a)))
        .filter(|w| !w.is_empty())
        .unwrap_or_else(|| title_word.clone());

    let year_part = year
        .map(|y| y.to_string())
        .unwrap_or_else(|| "nd".to_string());
    let key = format!("{author_part}{year_part}{title_word}");
    let capped: String = key.chars().take(48).collect();
    if capped.is_empty() {
        "source".to_string()
    } else {
        capped
    }
}

fn escape_bibtex_value(s: &str) -> String {
    let collapsed = collapse_ws(s);
    let mut out = String::with_capacity(collapsed.len());
    for ch in collapsed.chars() {
        match ch {
            '\\' => out.push_str(r"\textbackslash{}"),
            '{' => out.push_str(r"\{"),
            '}' => out.push_str(r"\}"),
            _ => out.push(ch),
        }
    }
    out
}

fn format_bibtex(
    cite_key: &str,
    title: &str,
    authors: &[String],
    year: Option<u16>,
    doi: Option<&str>,
    arxiv_id: Option<&str>,
) -> String {
    let entry_type = if doi.is_some() || arxiv_id.is_some() {
        "article"
    } else {
        "misc"
    };
    let mut lines = vec![format!("@{entry_type}{{{cite_key},")];
    if !authors.is_empty() {
        let joined = authors
            .iter()
            .map(|a| escape_bibtex_value(a))
            .collect::<Vec<_>>()
            .join(" and ");
        lines.push(format!("  author = {{{joined}}},"));
    }
    lines.push(format!("  title = {{{}}},", escape_bibtex_value(title)));
    if let Some(y) = year {
        lines.push(format!("  year = {{{y}}},"));
    }
    if let Some(d) = doi {
        lines.push(format!("  doi = {{{}}},", escape_bibtex_value(d)));
    }
    if let Some(id) = arxiv_id {
        lines.push(format!("  eprint = {{{}}},", escape_bibtex_value(id)));
        lines.push("  archivePrefix = {arXiv},".to_string());
    }
    lines.push("}".to_string());
    lines.join("\n")
}

fn format_apa(
    title: &str,
    authors: &[String],
    year: Option<u16>,
    doi: Option<&str>,
    arxiv_id: Option<&str>,
) -> String {
    let year_s = year
        .map(|y| y.to_string())
        .unwrap_or_else(|| "n.d.".to_string());
    let head = if authors.is_empty() {
        format!("{title}. ({year_s}).")
    } else {
        let auth = authors.join(", ");
        format!("{auth} ({year_s}). {title}.")
    };
    if let Some(d) = doi {
        format!("{head} https://doi.org/{d}")
    } else if let Some(id) = arxiv_id {
        format!("{head} arXiv:{id}")
    } else {
        head
    }
}

fn format_ieee(
    title: &str,
    authors: &[String],
    year: Option<u16>,
    doi: Option<&str>,
    arxiv_id: Option<&str>,
) -> String {
    let mut parts = Vec::new();
    if !authors.is_empty() {
        parts.push(authors.join(", "));
    }
    parts.push(format!("\"{title}\""));
    if let Some(y) = year {
        parts.push(y.to_string());
    }
    if let Some(d) = doi {
        parts.push(format!("doi: {d}"));
    } else if let Some(id) = arxiv_id {
        parts.push(format!("arXiv:{id}"));
    }
    format!("{}.", parts.join(", "))
}

fn format_markdown(
    title: &str,
    authors: &[String],
    year: Option<u16>,
    doi: Option<&str>,
    arxiv_id: Option<&str>,
) -> String {
    let year_s = year
        .map(|y| y.to_string())
        .unwrap_or_else(|| "n.d.".to_string());
    let head = if authors.is_empty() {
        format!("*{title}* ({year_s}).")
    } else {
        format!("{} ({year_s}). *{title}*.", authors.join(", "))
    };
    if let Some(d) = doi {
        format!("{head} [DOI](https://doi.org/{d})")
    } else if let Some(id) = arxiv_id {
        format!("{head} [arXiv:{id}](https://arxiv.org/abs/{id})")
    } else {
        head
    }
}

fn build_citation_from_doc(path: &Path, doc: &Document, page1_text: &str) -> PdfCitation {
    let info = info_dict(doc);
    let meta_title = info.and_then(|d| read_info_string(doc, d, b"Title"));
    let meta_author = info.and_then(|d| read_info_string(doc, d, b"Author"));
    let meta_subject = info.and_then(|d| read_info_string(doc, d, b"Subject"));
    let meta_keywords = info.and_then(|d| read_info_string(doc, d, b"Keywords"));
    let meta_created = info.and_then(|d| read_info_string(doc, d, b"CreationDate"));

    let title = meta_title
        .as_deref()
        .map(collapse_ws)
        .filter(|t| !is_generic_title(t))
        .map(|t| truncate_chars(&t, MAX_TITLE_CHARS))
        .or_else(|| pick_title_from_page_text(page1_text))
        .unwrap_or_else(|| clean_file_stem(path));

    let authors = meta_author
        .as_deref()
        .map(parse_authors)
        .unwrap_or_default();

    let combined_meta = [
        meta_subject.as_deref().unwrap_or(""),
        meta_keywords.as_deref().unwrap_or(""),
        meta_title.as_deref().unwrap_or(""),
    ]
    .join(" ");

    let doi = extract_doi(&combined_meta).or_else(|| extract_doi(page1_text));
    let arxiv_id = extract_arxiv_id(&combined_meta).or_else(|| extract_arxiv_id(page1_text));
    let year = extract_year_from_text(page1_text)
        .or_else(|| meta_subject.as_deref().and_then(extract_year_from_text))
        .or_else(|| meta_created.as_deref().and_then(extract_year_from_pdf_date));

    let cite_key = make_cite_key(&authors, year, &title);
    let bibtex = format_bibtex(
        &cite_key,
        &title,
        &authors,
        year,
        doi.as_deref(),
        arxiv_id.as_deref(),
    );
    let apa = format_apa(&title, &authors, year, doi.as_deref(), arxiv_id.as_deref());
    let ieee = format_ieee(&title, &authors, year, doi.as_deref(), arxiv_id.as_deref());
    let markdown = format_markdown(&title, &authors, year, doi.as_deref(), arxiv_id.as_deref());

    PdfCitation {
        path: path.to_string_lossy().to_string(),
        cite_key,
        title,
        authors,
        year,
        doi,
        arxiv_id,
        bibtex,
        apa,
        ieee,
        markdown,
    }
}

/// Extract structured bibliographic metadata and formatted citations (BibTeX, APA, IEEE, Markdown)
/// from a local PDF using its `/Info` dictionary and first-page text.
pub fn extract_citation(path: &Path) -> Result<PdfCitation> {
    let doc = crate::load::document(path)?;
    let page1_text = doc
        .get_pages()
        .into_iter()
        .next()
        .map(|(num, id)| extract_page_text_with_fallback(&doc, num, id))
        .unwrap_or_default();
    Ok(build_citation_from_doc(path, &doc, &page1_text))
}

fn replace_bibtex_key(bibtex: &str, new_key: &str) -> String {
    if let (Some(open), Some(comma)) = (bibtex.find('{'), bibtex.find(','))
        && open < comma
    {
        return format!("{}{new_key}{}", &bibtex[..open + 1], &bibtex[comma..]);
    }
    bibtex.to_string()
}

fn key_suffix(index: usize) -> String {
    // 0 -> "a", 1 -> "b", ..., 25 -> "z", 26 -> "aa", ...
    let mut n = index;
    let mut chars = Vec::new();
    loop {
        chars.push((b'a' + (n % 26) as u8) as char);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    chars.reverse();
    chars.into_iter().collect()
}

/// Export a deduplicated BibTeX library (`.bib`) for one or more local PDFs.
/// Colliding `cite_key` values receive `a`, `b`, `c`, ... suffixes.
pub fn export_bibtex_library(paths: &[PathBuf]) -> Result<String> {
    if paths.is_empty() {
        return Err(PdfError::InvalidInput(
            "Provide at least one PDF path to export BibTeX.".to_string(),
        ));
    }
    let mut used: HashMap<String, usize> = HashMap::new();
    let mut entries = Vec::new();
    let mut last_err: Option<PdfError> = None;

    for path in paths {
        match extract_citation(path) {
            Ok(mut cit) => {
                let base = cit.cite_key.clone();
                let count = used.entry(base.clone()).or_insert(0);
                let final_key = if *count == 0 {
                    base
                } else {
                    format!("{base}{}", key_suffix(*count - 1))
                };
                *count += 1;
                if final_key != cit.cite_key {
                    cit.bibtex = replace_bibtex_key(&cit.bibtex, &final_key);
                }
                entries.push(cit.bibtex);
            }
            Err(err) => {
                last_err = Some(err);
            }
        }
    }

    if entries.is_empty() {
        return Err(last_err.unwrap_or_else(|| {
            PdfError::InvalidInput("No readable PDFs found for BibTeX export.".to_string())
        }));
    }

    Ok(entries.join("\n\n"))
}

fn tokenize_text(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect()
}

fn tokenize_claim(claim: &str) -> Vec<String> {
    let raw = tokenize_text(claim);
    let mut filtered = Vec::new();
    let mut seen = BTreeSet::new();
    for tok in &raw {
        if tok.chars().count() >= 2
            && !STOP_WORDS.contains(&tok.as_str())
            && seen.insert(tok.clone())
        {
            filtered.push(tok.clone());
        }
    }
    if !filtered.is_empty() {
        return filtered;
    }
    for tok in raw {
        if tok.chars().count() >= 2 && seen.insert(tok.clone()) {
            filtered.push(tok);
        }
    }
    if !filtered.is_empty() {
        return filtered;
    }
    claim
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect()
}

fn split_sentences(page_text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = page_text.chars().collect();
    for (i, &ch) in chars.iter().enumerate() {
        if ch == '\n' || ch == '\r' {
            let trimmed = collapse_ws(&cur);
            if !trimmed.is_empty() {
                out.push(trimmed);
            }
            cur.clear();
            continue;
        }
        cur.push(ch);
        let is_break = matches!(ch, '.' | '!' | '?' | ';');
        let next_is_ws = chars.get(i + 1).is_some_and(|c| c.is_whitespace());
        if is_break && next_is_ws && cur.len() >= 18 {
            let trimmed = collapse_ws(&cur);
            if !trimmed.is_empty() {
                out.push(trimmed);
            }
            cur.clear();
        }
    }
    let tail = collapse_ws(&cur);
    if !tail.is_empty() {
        out.push(tail);
    }
    out
}

fn trim_quote_around_match(sentence: &str, terms: &[String]) -> String {
    let total_chars = sentence.chars().count();
    if total_chars <= MAX_QUOTE_CHARS {
        return sentence.to_string();
    }
    let lower = sentence.to_lowercase();
    let match_char = terms
        .iter()
        .filter_map(|t| lower.find(t.as_str()))
        .min()
        .map(|byte_idx| sentence[..byte_idx].chars().count())
        .unwrap_or(0);

    let half = MAX_QUOTE_CHARS / 2;
    let start_char = match_char.saturating_sub(half);
    let end_char = (start_char + MAX_QUOTE_CHARS).min(total_chars);
    let start_char = end_char.saturating_sub(MAX_QUOTE_CHARS);

    let start_byte = sentence
        .char_indices()
        .nth(start_char)
        .map(|(i, _)| i)
        .unwrap_or(0);
    let end_byte = sentence
        .char_indices()
        .nth(end_char)
        .map(|(i, _)| i)
        .unwrap_or(sentence.len());

    let mut slice = sentence[start_byte..end_byte].trim().to_string();
    if start_char > 0 {
        slice = format!("...{slice}");
    }
    if end_char < total_chars {
        slice = format!("{slice}...");
    }
    slice
}

fn format_inline_citation(cit: &PdfCitation, page_number: u32, file_name: &str) -> String {
    let author_label = cit
        .authors
        .first()
        .map(|a| author_last_name(a))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| clean_file_stem(Path::new(file_name)));
    let year_label = cit
        .year
        .map(|y| y.to_string())
        .unwrap_or_else(|| "n.d.".to_string());
    format!("({author_label}, {year_label}, p. {page_number})")
}

/// Find ranked supporting quotes across one or more local PDFs for a natural-language claim.
/// Unreadable or locked PDFs are skipped cleanly. Returns at most one best quote per page.
pub fn find_supporting_quotes(
    paths: &[PathBuf],
    claim: &str,
    max_results: usize,
) -> Result<Vec<QuoteCitation>> {
    let claim_trimmed = collapse_ws(claim);
    if claim_trimmed.is_empty() {
        return Err(PdfError::InvalidInput("Claim cannot be empty".to_string()));
    }
    let claim_terms = tokenize_claim(&claim_trimmed);
    if claim_terms.is_empty() {
        return Err(PdfError::InvalidInput(
            "Claim must contain at least one searchable word".to_string(),
        ));
    }
    let claim_lower = claim_trimmed.to_lowercase();
    let cap = max_results.clamp(1, 100);
    let mut results = Vec::new();

    for path in paths {
        let Ok(doc) = crate::load::document(path) else {
            continue;
        };
        let page_map = doc.get_pages();
        if page_map.is_empty() {
            continue;
        }
        let mut page_texts = Vec::with_capacity(page_map.len());
        for (page_num, page_id) in page_map {
            page_texts.push((
                page_num,
                extract_page_text_with_fallback(&doc, page_num, page_id),
            ));
        }
        let citation = build_citation_from_doc(path, &doc, &page_texts[0].1);
        let file_name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "document.pdf".to_string());

        for (page_num, text) in page_texts {
            let mut best: Option<(f32, String)> = None;
            for sentence in split_sentences(&text) {
                let s_lower = sentence.to_lowercase();
                let s_tokens = tokenize_text(&sentence);
                if s_tokens.is_empty() {
                    continue;
                }
                let s_set: BTreeSet<&str> = s_tokens.iter().map(String::as_str).collect();
                let matched_terms = claim_terms
                    .iter()
                    .filter(|t| s_set.contains(t.as_str()))
                    .count();
                if matched_terms == 0 {
                    continue;
                }
                let coverage = matched_terms as f32 / claim_terms.len() as f32;
                let exact_bonus = if s_lower.contains(&claim_lower) {
                    0.25
                } else {
                    0.0
                };
                let occurrences = s_tokens
                    .iter()
                    .filter(|tok| claim_terms.contains(*tok))
                    .count();
                let density = (occurrences as f32 / (s_tokens.len() as f32).max(1.0)).min(0.15);
                let score = ((coverage * 0.70) + exact_bonus + density).min(1.0);
                if best.as_ref().is_none_or(|(prev, _)| score > *prev) {
                    best = Some((score, sentence));
                }
            }

            if let Some((score, sentence)) = best {
                let quote = trim_quote_around_match(&sentence, &claim_terms);
                let inline_citation = format_inline_citation(&citation, page_num, &file_name);
                results.push(QuoteCitation {
                    path: citation.path.clone(),
                    file_name: file_name.clone(),
                    page_number: page_num,
                    score,
                    quote,
                    cite_key: citation.cite_key.clone(),
                    inline_citation,
                    citation: citation.clone(),
                });
            }
        }
    }

    results.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.file_name.cmp(&b.file_name))
            .then_with(|| a.page_number.cmp(&b.page_number))
    });
    results.truncate(cap);
    Ok(results)
}
