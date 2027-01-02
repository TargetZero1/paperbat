//! Persistent local full-text search index for PDF folders and collections.
//!
//! Stores extracted per-page text in a versioned JSON file updated incrementally
//! by file size and modification timestamp. Zero network access and zero new dependencies.

use crate::{PdfError, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub const SEARCH_INDEX_VERSION: u32 = 1;
const MAX_SCAN_DEPTH: usize = 16;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexedPage {
    pub page_number: u32,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexedDocument {
    pub path: String,
    pub size_bytes: u64,
    pub modified_unix_secs: u64,
    pub page_count: u32,
    pub pages: Vec<IndexedPage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchIndex {
    pub version: u32,
    pub documents: BTreeMap<String, IndexedDocument>,
}

impl Default for SearchIndex {
    fn default() -> Self {
        Self {
            version: SEARCH_INDEX_VERSION,
            documents: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexUpdateReport {
    pub index_path: String,
    pub total_documents: usize,
    pub indexed_documents: usize,
    pub skipped_unchanged: usize,
    pub pruned_documents: usize,
    pub failed_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexSearchHit {
    pub path: String,
    pub page_number: u32,
    pub match_count: usize,
    pub score: f32,
    pub snippet: String,
}

fn file_mtime_secs(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn collect_pdfs(dir: &Path, recursive: bool, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if recursive {
                collect_pdfs(&path, true, depth + 1, out);
            }
        } else if meta.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            out.push(path);
        }
    }
}

const MAX_SEARCH_INDEX_BYTES: u64 = 128 * 1024 * 1024;

fn load_index(path: &Path) -> SearchIndex {
    let Ok(bytes) = crate::load::read_bounded(path, MAX_SEARCH_INDEX_BYTES) else {
        return SearchIndex::default();
    };
    match serde_json::from_slice::<SearchIndex>(&bytes) {
        Ok(idx) if idx.version == SEARCH_INDEX_VERSION => idx,
        _ => SearchIndex::default(),
    }
}

fn extract_document_pages(path: &Path) -> Result<Vec<IndexedPage>> {
    let doc = crate::load::document(path)?;
    let page_map = doc.get_pages();
    let mut pages = Vec::with_capacity(page_map.len());
    for (page_num, page_id) in page_map {
        let positioned = crate::layout::extract_page_text(&doc, page_id);
        let text = if positioned.trim().is_empty() {
            match doc.extract_text(&[page_num]) {
                Ok(raw) => crate::rtl::fix_rtl_text(&raw),
                Err(_) => String::new(),
            }
        } else {
            positioned
        };
        let cleaned = text.split_whitespace().collect::<Vec<_>>().join(" ");
        pages.push(IndexedPage {
            page_number: page_num,
            text: cleaned,
        });
    }
    Ok(pages)
}

/// Build or incrementally update a persistent JSON full-text search index for all PDFs
/// inside `root_dir`. Unchanged files (matching byte size and modification timestamp) are reused,
/// and deleted files are pruned. Writes the index atomically to `index_path`.
pub fn build_or_update_search_index(
    root_dir: &Path,
    index_path: &Path,
    recursive: bool,
) -> Result<IndexUpdateReport> {
    if !root_dir.is_dir() {
        return Err(PdfError::InvalidInput(format!(
            "Index source is not a directory: {}",
            root_dir.display()
        )));
    }
    if let Some(parent) = index_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    let mut index = load_index(index_path);
    let mut pdf_paths = Vec::new();
    collect_pdfs(root_dir, recursive, 0, &mut pdf_paths);

    let mut seen_keys = BTreeSet::new();
    let mut indexed_documents = 0usize;
    let mut skipped_unchanged = 0usize;
    let mut failed_files = Vec::new();

    for path in pdf_paths {
        let canon = std::fs::canonicalize(&path).unwrap_or(path);
        let key = canon.to_string_lossy().to_string();
        let meta = match std::fs::metadata(&canon) {
            Ok(m) => m,
            Err(e) => {
                failed_files.push(format!("{key}: {e}"));
                continue;
            }
        };
        let size_bytes = meta.len();
        let modified_unix_secs = file_mtime_secs(&meta);
        seen_keys.insert(key.clone());

        let unchanged = index.documents.get(&key).is_some_and(|d| {
            d.size_bytes == size_bytes && d.modified_unix_secs == modified_unix_secs
        });
        if unchanged {
            skipped_unchanged += 1;
            continue;
        }

        match extract_document_pages(&canon) {
            Ok(pages) => {
                let page_count = pages.len() as u32;
                index.documents.insert(
                    key.clone(),
                    IndexedDocument {
                        path: key,
                        size_bytes,
                        modified_unix_secs,
                        page_count,
                        pages,
                    },
                );
                indexed_documents += 1;
            }
            Err(e) => {
                failed_files.push(format!("{key}: {e}"));
            }
        }
    }

    let before_prune = index.documents.len();
    index.documents.retain(|k, _| seen_keys.contains(k));
    let pruned_documents = before_prune.saturating_sub(index.documents.len());

    let encoded = serde_json::to_vec(&index)
        .map_err(|e| PdfError::InvalidInput(format!("Failed to serialize search index: {e}")))?;
    crate::write_atomic(index_path, |file| {
        Ok(std::io::Write::write_all(file, &encoded)?)
    })?;

    Ok(IndexUpdateReport {
        index_path: index_path.to_string_lossy().to_string(),
        total_documents: index.documents.len(),
        indexed_documents,
        skipped_unchanged,
        pruned_documents,
        failed_files,
    })
}

fn build_snippet(text: &str, needle_lower: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let lower_text = text.to_lowercase();
    let char_pos = lower_text
        .find(needle_lower)
        .map(|byte_idx| lower_text[..byte_idx].chars().count().min(chars.len()))
        .unwrap_or(0);
    let start = char_pos.saturating_sub(36);
    let end = (char_pos + needle_lower.chars().count() + 60).min(chars.len());
    let slice: String = chars[start..end].iter().collect();
    slice.trim().to_string()
}

/// Query a persistent local search index produced by [`build_or_update_search_index`].
/// Every whitespace-separated token must appear on a matching page (case-insensitive AND).
/// Exact phrase matches receive a ranking bonus.
pub fn search_local_index(
    index_path: &Path,
    query: &str,
    max_results: usize,
) -> Result<Vec<IndexSearchHit>> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let bytes = crate::load::read_bounded(index_path, MAX_SEARCH_INDEX_BYTES)?;
    let index: SearchIndex = serde_json::from_slice(&bytes)
        .map_err(|e| PdfError::InvalidInput(format!("Invalid search index file: {e}")))?;
    if index.version != SEARCH_INDEX_VERSION {
        return Err(PdfError::InvalidInput(format!(
            "Unsupported search index version {} (expected {})",
            index.version, SEARCH_INDEX_VERSION
        )));
    }

    let phrase = trimmed.to_lowercase();
    let tokens: Vec<String> = phrase.split_whitespace().map(ToString::to_string).collect();
    if tokens.is_empty() {
        return Ok(Vec::new());
    }

    let mut hits = Vec::new();
    for doc in index.documents.values() {
        for page in &doc.pages {
            if page.text.is_empty() {
                continue;
            }
            let lower = page.text.to_lowercase();
            let mut all_present = true;
            let mut match_count = 0usize;
            for tok in &tokens {
                let cnt = lower.matches(tok.as_str()).count();
                if cnt == 0 {
                    all_present = false;
                    break;
                }
                match_count += cnt;
            }
            if !all_present {
                continue;
            }
            let phrase_bonus = if tokens.len() > 1 && lower.contains(&phrase) {
                10.0
            } else {
                0.0
            };
            let score = match_count as f32 + phrase_bonus;
            let anchor = if lower.contains(&phrase) {
                phrase.as_str()
            } else {
                tokens[0].as_str()
            };
            hits.push(IndexSearchHit {
                path: doc.path.clone(),
                page_number: page.page_number,
                match_count,
                score,
                snippet: build_snippet(&page.text, anchor),
            });
        }
    }

    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.page_number.cmp(&b.page_number))
    });
    hits.truncate(max_results.clamp(1, 500));
    Ok(hits)
}
