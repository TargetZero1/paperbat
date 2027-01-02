use crate::edit_in_place::page_rotation;
use crate::page::displayed_size;
use crate::{PdfError, Result};
use lopdf::{Document, Object};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageInfo {
    pub page_number: u32,
    pub width_pt: f32,
    pub height_pt: f32,
    pub rotation: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfMetadata {
    pub file_name: String,
    pub file_path: String,
    pub file_size_bytes: u64,
    pub pdf_version: String,
    pub page_count: u32,
    pub encrypted: bool,
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub creator: Option<String>,
    pub pages: Vec<PageInfo>,
}

pub(crate) fn read_info_string(
    doc: &Document,
    info_dict: &lopdf::Dictionary,
    key: &[u8],
) -> Option<String> {
    let obj = info_dict.get(key).ok()?;
    let resolved = match obj {
        Object::Reference(id) => doc.get_object(*id).ok()?,
        other => other,
    };
    match resolved {
        Object::String(bytes, _) => {
            if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
                let u16s: Vec<u16> = bytes[2..]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                Some(String::from_utf16_lossy(&u16s).trim().to_string())
            } else {
                let s = String::from_utf8_lossy(bytes).trim().to_string();
                if s.is_empty() { None } else { Some(s) }
            }
        }
        _ => None,
    }
}

pub fn requires_password(path: &Path) -> Result<bool> {
    let doc = match crate::load::document_raw(path) {
        Ok(d) => d,
        Err(lopdf::Error::InvalidPassword | lopdf::Error::Decryption(_)) => return Ok(true),
        Err(e) => return Err(PdfError::Lopdf(e)),
    };
    if !doc.is_encrypted() {
        return Ok(false);
    }
    let mut probe = doc;
    Ok(probe.decrypt("").is_err())
}

fn inspect_loaded_doc(path: &Path, meta: &std::fs::Metadata, doc: &Document) -> PdfMetadata {
    let encrypted = doc.is_encrypted();
    let (title, author, subject, creator) = doc
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|o| o.as_reference().ok())
        .and_then(|id| doc.get_object(id).ok())
        .and_then(|o| o.as_dict().ok())
        .map(|dict| {
            (
                read_info_string(doc, dict, b"Title"),
                read_info_string(doc, dict, b"Author"),
                read_info_string(doc, dict, b"Subject"),
                read_info_string(doc, dict, b"Creator"),
            )
        })
        .unwrap_or((None, None, None, None));

    let page_map = doc.get_pages();
    let mut pages = Vec::with_capacity(page_map.len());
    for (page_num, page_id) in page_map {
        let (eff_w, eff_h) = displayed_size(doc, page_id);
        let rot = i64::from(page_rotation(doc, page_id));
        pages.push(PageInfo {
            page_number: page_num,
            width_pt: eff_w,
            height_pt: eff_h,
            rotation: rot,
        });
    }

    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "document.pdf".to_string());

    PdfMetadata {
        file_name,
        file_path: path.to_string_lossy().to_string(),
        file_size_bytes: meta.len(),
        pdf_version: doc.version.clone(),
        page_count: pages.len() as u32,
        encrypted,
        title,
        author,
        subject,
        creator,
        pages,
    }
}

pub fn inspect_pdf(path: &Path) -> Result<PdfMetadata> {
    let meta = std::fs::metadata(path)?;
    let doc = match crate::load::document_raw(path) {
        Ok(d) => d,
        Err(lopdf::Error::InvalidPassword | lopdf::Error::Decryption(_)) => {
            return Err(PdfError::PasswordRequired);
        }
        Err(e) => return Err(PdfError::Lopdf(e)),
    };
    Ok(inspect_loaded_doc(path, &meta, &doc))
}

pub fn inspect_pdf_unlocked(path: &Path) -> Result<PdfMetadata> {
    let meta = std::fs::metadata(path)?;
    let doc = crate::load::document(path)?;
    Ok(inspect_loaded_doc(path, &meta, &doc))
}

pub fn extract_text(path: &Path, pages: Option<&[u32]>) -> Result<String> {
    let doc = crate::load::document(path)?;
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
        _ => (1..=total).collect(),
    };
    let mut pages_text = Vec::new();
    for p in &selected {
        let positioned = page_map
            .get(p)
            .map(|id| crate::layout::extract_page_text(&doc, *id))
            .unwrap_or_default();
        if positioned.trim().is_empty() {
            // Fall back to stream-order extraction (e.g. text inside form
            // XObjects) with RTL repair applied per line.
            let raw = doc.extract_text(&[*p]).unwrap_or_default();
            pages_text.push(crate::rtl::fix_rtl_text(&raw));
        } else {
            pages_text.push(positioned);
        }
    }
    Ok(pages_text.join("\n"))
}

/// A range in the exact UTF-8 text of one inspected editable block.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHighlight {
    pub op_index: usize,
    pub start_byte: usize,
    pub end_byte: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchMatch {
    pub before: String,
    pub matched: String,
    pub after: String,
    #[serde(default)]
    pub highlights: Vec<SearchHighlight>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub page_number: u32,
    pub snippet: String,
    pub match_count: usize,
    #[serde(default)]
    pub matches: Vec<SearchMatch>,
}

/// Match across line wraps without discarding the original byte offsets
/// needed for snippets and exact highlight ranges.
fn normalize_search(text: &str) -> (String, Vec<usize>) {
    let (folded, folded_map) = crate::rtl::normalize_for_rtl_search(text);
    let mut normalized = String::new();
    let mut offsets = Vec::new();
    let mut whitespace = false;
    for (i, ch) in folded.char_indices() {
        if ch.is_whitespace() {
            if !whitespace {
                normalized.push(' ');
                offsets.push(folded_map[i]);
            }
            whitespace = true;
        } else {
            whitespace = false;
            normalized.push(ch);
            offsets.extend_from_slice(&folded_map[i..i + ch.len_utf8()]);
        }
    }
    offsets.push(text.len());
    (normalized, offsets)
}

/// Translate a normalized non-empty range into original UTF-8 boundaries.
fn original_range(text: &str, map: &[usize], start: usize, end: usize) -> (usize, usize) {
    if start >= end || end >= map.len() {
        return (0, 0);
    }
    let first = map[start].min(text.len());
    let last = map[end - 1].min(text.len());
    let last_end = last + text[last..].chars().next().map_or(0, char::len_utf8);
    (first, map[end].min(text.len()).max(last_end))
}

/// Compact reading-order text while retaining a mapping to the normalized
/// byte offsets. Whitespace can differ between positional extraction and
/// editable block extraction. Ignore only the explicitly marked geometric
/// separators, never a pipe actually present in PDF text.
fn compact_text(text: &str, separator: Option<char>) -> (String, Vec<usize>) {
    let mut compact = String::new();
    let mut offsets = Vec::new();
    for (i, ch) in text.char_indices() {
        if !ch.is_whitespace() && Some(ch) != separator {
            compact.push(ch);
            offsets.extend(i..i + ch.len_utf8());
        }
    }
    (compact, offsets)
}

struct BlockMap<'a> {
    block: &'a crate::EditableTextBlock,
    original_offsets: Vec<usize>,
    compact_offsets: Vec<usize>,
    start: usize,
    end: usize,
}

/// Find the earliest and latest possible monotonic placements of the same
/// ordered blocks. A block has a determined position only when these agree.
/// Extra extracted text (e.g. duplicated glyphs or synthetic table separators)
/// can be skipped without losing the identity of repeated later blocks.
fn ordered_block_positions(
    page: &str,
    joined: &str,
    maps: &[BlockMap<'_>],
) -> Option<Vec<Option<usize>>> {
    let mut starts = Vec::with_capacity(maps.len());
    let mut cursor = 0;
    for m in maps {
        let compact = &joined[m.start..m.end];
        let start = cursor + page[cursor..].find(compact)?;
        starts.push(Some(start));
        cursor = start + compact.len();
    }
    cursor = page.len();
    for (m, start) in maps.iter().zip(&mut starts).rev() {
        let compact = &joined[m.start..m.end];
        let latest = page[..cursor].rfind(compact)?;
        if *start != Some(latest) {
            *start = None;
        }
        cursor = latest;
    }
    Some(starts)
}

/// Match actual block identities/ranges rather than marking every copy of a
/// snippet's text in every block. Require unambiguous exact placements in the
/// extracted page so unrelated columns or blocks cannot be highlighted.
fn map_search_highlights(
    page_folded: &str,
    separator: Option<char>,
    ranges: &[(usize, usize)],
    blocks: &[crate::EditableTextBlock],
) -> Vec<Vec<SearchHighlight>> {
    let mut joined = String::new();
    let mut maps = Vec::new();
    for block in blocks {
        let (folded, original_offsets) = normalize_search(&block.text);
        let (compact, compact_offsets) = compact_text(&folded, None);
        if compact.is_empty() {
            continue;
        }
        let start = joined.len();
        joined.push_str(&compact);
        maps.push(BlockMap {
            block,
            original_offsets,
            compact_offsets,
            start,
            end: joined.len(),
        });
    }
    let (page_compact, page_offsets) = compact_text(page_folded, separator);
    if page_compact != joined {
        if let Some(positions) = ordered_block_positions(&page_compact, &joined, &maps) {
            maps = maps
                .into_iter()
                .zip(positions)
                .filter_map(|(mut m, position)| {
                    let start = position?;
                    m.end = start + (m.end - m.start);
                    m.start = start;
                    Some(m)
                })
                .collect();
        } else {
            // Some unusual PDFs have a different extraction order or missing
            // block text. Retain only unique, non-overlapping exact placements.
            let mut placements: Vec<_> = maps
                .into_iter()
                .filter_map(|mut m| {
                    let compact = &joined[m.start..m.end];
                    let start = page_compact.find(compact)?;
                    if page_compact.rfind(compact) != Some(start) {
                        return None;
                    }
                    m.start = start;
                    m.end = start + compact.len();
                    Some(m)
                })
                .collect();
            placements.sort_by_key(|m| m.start);
            let occupied: Vec<_> = placements.iter().map(|m| (m.start, m.end)).collect();
            let mut previous_end = 0;
            maps = placements
                .into_iter()
                .enumerate()
                .filter_map(|(i, m)| {
                    let overlaps_earlier = previous_end > m.start;
                    previous_end = previous_end.max(m.end);
                    let overlaps_later =
                        occupied.get(i + 1).is_some_and(|&(start, _)| start < m.end);
                    (!overlaps_earlier && !overlaps_later).then_some(m)
                })
                .collect();
        }
    }
    ranges
        .iter()
        .map(|&(start, end)| {
            let compact_start = page_offsets.partition_point(|&offset| offset < start);
            let compact_end = page_offsets.partition_point(|&offset| offset < end);
            let first = maps.partition_point(|m| m.end <= compact_start);
            let mut covered = compact_start;
            let mut highlights = Vec::new();
            for m in maps[first..].iter().take_while(|m| m.start < compact_end) {
                let start = compact_start.max(m.start);
                let end = compact_end.min(m.end);
                if start >= end {
                    continue;
                }
                if start != covered {
                    // Incomplete/ambiguous mapping: don't highlight half of
                    // a phrase or a block unrelated to the matched position.
                    return Vec::new();
                }
                let normalized_start = m.compact_offsets[start - m.start];
                let normalized_end = m.compact_offsets[end - m.start - 1] + 1;
                let (start_byte, end_byte) = original_range(
                    &m.block.text,
                    &m.original_offsets,
                    normalized_start,
                    normalized_end,
                );
                highlights.push(SearchHighlight {
                    op_index: m.block.op_index,
                    start_byte,
                    end_byte,
                });
                covered = end;
            }
            if covered == compact_end {
                highlights
            } else {
                Vec::new()
            }
        })
        .collect()
}

pub fn search_text(path: &Path, query: &str) -> Result<Vec<SearchHit>> {
    let (q, _) = normalize_search(query.trim());
    let q = q.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let doc = crate::load::document(path)?;
    let page_map = doc.get_pages();
    let total = page_map.len() as u32;
    let mut hits = Vec::new();
    for p in 1..=total {
        let (positioned, separator) = page_map
            .get(&p)
            .map(|id| crate::layout::extract_page_search_text(&doc, *id, q))
            .unwrap_or_default();
        let (page_text, separator) = if positioned.trim().is_empty() {
            match doc.extract_text(&[p]) {
                Ok(raw) => (crate::rtl::fix_rtl_text(&raw), None),
                Err(_) => continue,
            }
        } else {
            (positioned, separator)
        };
        let (lower, byte_map) = normalize_search(&page_text);
        let ranges: Vec<_> = lower
            .match_indices(q)
            .map(|(start, term)| (start, start + term.len()))
            .collect();
        if ranges.is_empty() {
            continue;
        }
        let blocks = page_map
            .get(&p)
            .and_then(|id| crate::edit_in_place::search_text_blocks(&doc, *id, p).ok())
            .unwrap_or_default();
        let highlights = map_search_highlights(&lower, separator, &ranges, &blocks);
        let matches: Vec<SearchMatch> = ranges
            .into_iter()
            .zip(highlights)
            .map(|((match_start, match_end), highlights)| {
                let (orig_match_start, orig_match_end) =
                    original_range(&page_text, &byte_map, match_start, match_end);
                let start = page_text.floor_char_boundary(orig_match_start.saturating_sub(45));
                let end = page_text.ceil_char_boundary((orig_match_end + 65).min(page_text.len()));
                let clean = |text: &str| {
                    let text = text.replace(['\r', '\n'], " ");
                    if let Some(marker) = separator {
                        text.replace(marker, "|")
                    } else {
                        text
                    }
                };
                SearchMatch {
                    before: clean(&page_text[start..orig_match_start]),
                    matched: clean(&page_text[orig_match_start..orig_match_end]),
                    after: clean(&page_text[orig_match_end..end]),
                    highlights,
                }
            })
            .collect();
        if let Some(first) = matches.first() {
            hits.push(SearchHit {
                page_number: p,
                snippet: format!("{}{}{}", first.before, first.matched, first.after),
                match_count: matches.len(),
                matches,
            });
        }
    }
    Ok(hits)
}

pub fn unlock_pdf(input: &Path, password: &str, output: &Path) -> Result<()> {
    let mut doc = Document::load_mem_with_options(
        &crate::load::read(input)?,
        lopdf::LoadOptions::with_password(password),
    )?;
    if doc.is_encrypted() {
        doc.decrypt(password)?;
    }
    doc.encryption_state = None;
    crate::save_doc_atomic(&mut doc, output)?;
    Ok(())
}
