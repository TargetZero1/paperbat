use crate::page::{begin_overlay, displayed_size, on_states, standalone_page, winansi};
use crate::{NormalizedRect, PdfError, Result, split_pdf};
use flate2::{Compression, write::ZlibEncoder};
use image::{ColorType, DynamicImage, ImageDecoder, ImageReader, codecs::jpeg::JpegEncoder};
use lopdf::{
    Dictionary, Document, Object, ObjectId, Stream,
    content::{Content, Operation},
    dictionary,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookmarkItem {
    pub title: String,
    pub page_number: Option<u32>,
    pub depth: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormFieldInfo {
    pub name: String,
    pub field_type: String,
    pub value: String,
    pub read_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PreflightProfile {
    Standard,
    Screen,
    Print300Dpi,
    PdfA1b,
    PdfA2b,
    PdfA3b,
}

impl PreflightProfile {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "standard" | "default" => Some(Self::Standard),
            "screen" | "web" => Some(Self::Screen),
            "print" | "print-300dpi" | "print300" | "300dpi" => Some(Self::Print300Dpi),
            "pdfa-1b" | "pdfa1b" | "1b" => Some(Self::PdfA1b),
            "pdfa-2b" | "pdfa2b" | "2b" => Some(Self::PdfA2b),
            "pdfa-3b" | "pdfa3b" | "3b" => Some(Self::PdfA3b),
            _ => None,
        }
    }

    pub fn min_image_dpi(self) -> f32 {
        match self {
            Self::Screen => 72.0,
            Self::Standard => 150.0,
            Self::Print300Dpi | Self::PdfA1b | Self::PdfA2b | Self::PdfA3b => 300.0,
        }
    }

    pub fn pdfa_level(self) -> Option<PdfALevel> {
        match self {
            Self::PdfA1b => Some(PdfALevel::PdfA1b),
            Self::PdfA2b => Some(PdfALevel::PdfA2b),
            Self::PdfA3b => Some(PdfALevel::PdfA3b),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PdfALevel {
    PdfA1b,
    PdfA2b,
    PdfA3b,
}

impl PdfALevel {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "pdfa-1b" | "pdfa1b" | "1b" | "1" => Some(Self::PdfA1b),
            "pdfa-2b" | "pdfa2b" | "2b" | "2" => Some(Self::PdfA2b),
            "pdfa-3b" | "pdfa3b" | "3b" | "3" => Some(Self::PdfA3b),
            _ => None,
        }
    }

    pub fn part_number(self) -> u8 {
        match self {
            Self::PdfA1b => 1,
            Self::PdfA2b => 2,
            Self::PdfA3b => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PdfASeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfAIssue {
    pub code: String,
    pub severity: PdfASeverity,
    pub clause: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfAReport {
    pub level: PdfALevel,
    pub compliant: bool,
    pub pdf_version: String,
    pub declared_part: Option<String>,
    pub declared_conformance: Option<String>,
    pub has_xmp_metadata: bool,
    pub has_output_intent: bool,
    pub embedded_fonts: Vec<String>,
    pub unembedded_fonts: Vec<String>,
    pub errors: Vec<PdfAIssue>,
    pub warnings: Vec<PdfAIssue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfAConversionReport {
    pub level: PdfALevel,
    pub pdf_version: String,
    pub actions_taken: Vec<String>,
    pub compliant: bool,
    pub remaining_errors: Vec<PdfAIssue>,
    pub warnings: Vec<PdfAIssue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightReport {
    pub pdf_version: String,
    pub page_count: u32,
    pub file_size_bytes: u64,
    pub encrypted: bool,
    pub font_count: usize,
    pub unembedded_fonts: Vec<String>,
    pub image_count: usize,
    pub low_res_images: Vec<String>,
    pub has_metadata: bool,
    pub issues: Vec<String>,
    pub score: u8,
}

fn decode_pdf_string(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s).trim().to_string();
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s).trim().to_string();
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.trim().to_string(),
        Err(_) => bytes
            .iter()
            .map(|&b| b as char)
            .collect::<String>()
            .trim()
            .to_string(),
    }
}

fn resolve_obj<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a Object> {
    match obj {
        Object::Reference(id) => doc.get_object(*id).ok(),
        other => Some(other),
    }
}

fn resolve_dict<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a Dictionary> {
    resolve_obj(doc, obj).and_then(|o| o.as_dict().ok())
}

fn resolve_array<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a Vec<Object>> {
    resolve_obj(doc, obj).and_then(|o| o.as_array().ok())
}

fn catalog_dict(doc: &Document) -> Option<&Dictionary> {
    let root_id = doc.trailer.get(b"Root").ok()?.as_reference().ok()?;
    doc.get_object(root_id).ok()?.as_dict().ok()
}

fn num_from_obj(o: &Object) -> Option<f32> {
    match o {
        Object::Real(f) => Some(*f as f32),
        Object::Integer(i) => Some(*i as f32),
        _ => None,
    }
}

fn page_box(doc: &Document, page_id: ObjectId) -> [f32; 4] {
    let mut current = Some(page_id);
    for _ in 0..16 {
        let Some(id) = current else { break };
        let Ok(Object::Dictionary(dict)) = doc.get_object(id) else {
            break;
        };
        if let Ok(mb) = dict.get(b"MediaBox")
            && let Some(arr) = resolve_array(doc, mb)
            && arr.len() == 4
        {
            let nums: Vec<f32> = arr.iter().filter_map(num_from_obj).collect();
            if nums.len() == 4 {
                return [nums[0], nums[1], nums[2], nums[3]];
            }
        }
        current = dict.get(b"Parent").ok().and_then(|p| p.as_reference().ok());
    }
    [0.0, 0.0, 595.0, 842.0]
}

fn collect_named_dests(doc: &Document) -> HashMap<String, Object> {
    let mut map = HashMap::new();
    let Some(cat) = catalog_dict(doc) else {
        return map;
    };

    // Legacy /Dests dictionary on Catalog
    if let Ok(dests_obj) = cat.get(b"Dests")
        && let Some(dests_dict) = resolve_dict(doc, dests_obj)
    {
        for (k, v) in dests_dict.iter() {
            map.insert(String::from_utf8_lossy(k).to_string(), v.clone());
        }
    }

    // PDF 1.2+ /Names -> /Dests name tree
    if let Ok(names_obj) = cat.get(b"Names")
        && let Some(names_dict) = resolve_dict(doc, names_obj)
        && let Ok(dests_tree_obj) = names_dict.get(b"Dests")
    {
        let mut visited = HashSet::new();
        walk_name_tree(doc, dests_tree_obj, &mut visited, &mut map, 0);
    }

    map
}

fn walk_name_tree(
    doc: &Document,
    node_obj: &Object,
    visited: &mut HashSet<ObjectId>,
    out: &mut HashMap<String, Object>,
    depth: u32,
) {
    if depth > 32 {
        return;
    }
    if let Object::Reference(id) = node_obj
        && !visited.insert(*id)
    {
        return;
    }
    let Some(dict) = resolve_dict(doc, node_obj) else {
        return;
    };
    if let Ok(names_obj) = dict.get(b"Names")
        && let Some(arr) = resolve_array(doc, names_obj)
    {
        for pair in arr.as_chunks::<2>().0 {
            let key = match &pair[0] {
                Object::String(b, _) => decode_pdf_string(b),
                Object::Name(n) => String::from_utf8_lossy(n).to_string(),
                _ => continue,
            };
            out.insert(key, pair[1].clone());
        }
    }
    if let Ok(kids_obj) = dict.get(b"Kids")
        && let Some(kids) = resolve_array(doc, kids_obj)
    {
        for kid in kids {
            walk_name_tree(doc, kid, visited, out, depth + 1);
        }
    }
}

const MAX_DEST_DEPTH: u32 = 32;

fn resolve_dest_page(
    doc: &Document,
    dest_obj: &Object,
    page_lookup: &HashMap<ObjectId, u32>,
    named_dests: &HashMap<String, Object>,
    total_pages: u32,
    depth: u32,
) -> Option<u32> {
    if depth >= MAX_DEST_DEPTH {
        return None;
    }
    let resolved = resolve_obj(doc, dest_obj)?;
    match resolved {
        Object::Array(arr) => {
            let first = arr.first()?;
            match first {
                Object::Reference(pid) => page_lookup.get(pid).copied(),
                Object::Integer(idx) if *idx >= 0 && (*idx as u32) < total_pages => {
                    Some((*idx as u32) + 1)
                }
                _ => None,
            }
        }
        Object::Dictionary(d) => {
            let inner = d.get(b"D").ok()?;
            resolve_dest_page(doc, inner, page_lookup, named_dests, total_pages, depth + 1)
        }
        Object::String(bytes, _) => {
            let key = decode_pdf_string(bytes);
            let target = named_dests.get(&key)?;
            resolve_dest_page(
                doc,
                target,
                page_lookup,
                named_dests,
                total_pages,
                depth + 1,
            )
        }
        Object::Name(name) => {
            let key = String::from_utf8_lossy(name).to_string();
            let target = named_dests.get(&key)?;
            resolve_dest_page(
                doc,
                target,
                page_lookup,
                named_dests,
                total_pages,
                depth + 1,
            )
        }
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_outline_node(
    doc: &Document,
    first_id: ObjectId,
    depth: u32,
    page_lookup: &HashMap<ObjectId, u32>,
    named_dests: &HashMap<String, Object>,
    total_pages: u32,
    visited: &mut HashSet<ObjectId>,
    items: &mut Vec<BookmarkItem>,
) {
    if depth > 32 || items.len() >= 10_000 {
        return;
    }
    let mut current = Some(first_id);
    while let Some(node_id) = current {
        if !visited.insert(node_id) || items.len() >= 10_000 {
            break;
        }
        let Ok(Object::Dictionary(dict)) = doc.get_object(node_id) else {
            break;
        };

        let title = dict
            .get(b"Title")
            .ok()
            .and_then(|o| resolve_obj(doc, o))
            .and_then(|o| match o {
                Object::String(bytes, _) => Some(decode_pdf_string(bytes)),
                _ => None,
            })
            .unwrap_or_else(|| "(Untitled)".to_string());

        let page_number = dict
            .get(b"Dest")
            .ok()
            .and_then(|d| resolve_dest_page(doc, d, page_lookup, named_dests, total_pages, 0))
            .or_else(|| {
                let action = dict.get(b"A").ok().and_then(|a| resolve_dict(doc, a))?;
                // Only GoTo targets this document. Keep accepting a missing /S as in merge.
                if let Ok(kind) = action.get(b"S")
                    && resolve_obj(doc, kind)?.as_name().ok()? != b"GoTo"
                {
                    return None;
                }
                let d_obj = action.get(b"D").ok()?;
                resolve_dest_page(doc, d_obj, page_lookup, named_dests, total_pages, 0)
            });

        items.push(BookmarkItem {
            title,
            page_number,
            depth,
        });

        if let Ok(child_ref) = dict.get(b"First").and_then(Object::as_reference) {
            walk_outline_node(
                doc,
                child_ref,
                depth + 1,
                page_lookup,
                named_dests,
                total_pages,
                visited,
                items,
            );
        }

        current = dict.get(b"Next").ok().and_then(|n| n.as_reference().ok());
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BookmarkSplitFile {
    pub title: String,
    pub start_page: u32,
    pub end_page: u32,
    pub path: PathBuf,
}

fn list_bookmarks_from_doc(
    doc: &Document,
    total_pages: u32,
    pages: &BTreeMap<u32, ObjectId>,
) -> Vec<BookmarkItem> {
    let page_lookup: HashMap<ObjectId, u32> = pages.iter().map(|(&num, &id)| (id, num)).collect();

    let Some(cat) = catalog_dict(doc) else {
        return Vec::new();
    };
    let Ok(outlines_obj) = cat.get(b"Outlines") else {
        return Vec::new();
    };
    let Some(outlines_dict) = resolve_dict(doc, outlines_obj) else {
        return Vec::new();
    };
    let Ok(first_id) = outlines_dict.get(b"First").and_then(Object::as_reference) else {
        return Vec::new();
    };

    let named_dests = collect_named_dests(doc);
    let mut visited = HashSet::new();
    let mut items = Vec::new();
    walk_outline_node(
        doc,
        first_id,
        0,
        &page_lookup,
        &named_dests,
        total_pages,
        &mut visited,
        &mut items,
    );
    items
}

/// List all bookmarks / outline items from a PDF's `/Outlines` tree with cycle protection.
pub fn list_bookmarks(path: &Path) -> Result<Vec<BookmarkItem>> {
    let doc = crate::load::document(path)?;
    let pages = doc.get_pages();
    let total_pages = pages.len() as u32;
    Ok(list_bookmarks_from_doc(&doc, total_pages, &pages))
}

/// Replace a PDF's `/Outlines` bookmark tree with the provided flat pre-order list of items.
/// Passing an empty slice removes `/Outlines` from the document catalog.
pub fn set_bookmarks(input: &Path, items: &[BookmarkItem], output: &Path) -> Result<usize> {
    let mut doc = crate::load::document(input)?;
    let pages = doc.get_pages();
    let total_pages = pages.len() as u32;

    for item in items {
        if item.title.trim().is_empty() {
            return Err(PdfError::InvalidInput(
                "Bookmark title cannot be empty".into(),
            ));
        }
        if let Some(p) = item.page_number
            && (p == 0 || p > total_pages)
        {
            return Err(PdfError::PageOutOfRange {
                page: p,
                total: total_pages,
            });
        }
    }

    if items.is_empty() {
        if let Ok(root_id) = doc.trailer.get(b"Root").and_then(Object::as_reference)
            && let Ok(cat) = doc.get_object_mut(root_id).and_then(Object::as_dict_mut)
        {
            cat.remove(b"Outlines");
        }
        doc.prune_objects();
        crate::save_doc_atomic(&mut doc, output)?;
        return Ok(0);
    }

    // Normalize hierarchy using a stack of (optional item index, depth). None = root /Outlines.
    let n = items.len();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n + 1]; // index n is root
    let mut parents: Vec<usize> = vec![n; n];
    let mut stack: Vec<(usize, Option<u32>)> = vec![(n, None)];

    for (idx, item) in items.iter().enumerate() {
        let clamped_depth = match stack.last().and_then(|&(_, d)| d) {
            None => 0,
            Some(prev_d) => item.depth.min(prev_d.saturating_add(1)),
        };
        while let Some(&(_, d_opt)) = stack.last() {
            match d_opt {
                Some(d) if d >= clamped_depth => {
                    stack.pop();
                }
                _ => break,
            }
        }
        let parent_slot = stack.last().map(|&(slot, _)| slot).unwrap_or(n);
        parents[idx] = parent_slot;
        children[parent_slot].push(idx);
        stack.push((idx, Some(clamped_depth)));
    }

    // Precompute total descendant counts for each slot.
    let mut desc_count = vec![0usize; n + 1];
    for slot in (0..n).rev() {
        desc_count[slot] = children[slot].iter().map(|&c| 1 + desc_count[c]).sum();
    }
    desc_count[n] = n;

    let outlines_id = doc.new_object_id();
    let item_ids: Vec<ObjectId> = (0..n).map(|_| doc.new_object_id()).collect();

    for slot in 0..=n {
        let kids = &children[slot];
        for (pos, &child_idx) in kids.iter().enumerate() {
            let item = &items[child_idx];
            let parent_id = if slot == n {
                outlines_id
            } else {
                item_ids[slot]
            };
            let mut dict = dictionary! {
                "Title" => encode_pdf_text_string(item.title.trim()),
                "Parent" => Object::Reference(parent_id),
            };
            if pos > 0 {
                dict.set("Prev", Object::Reference(item_ids[kids[pos - 1]]));
            }
            if pos + 1 < kids.len() {
                dict.set("Next", Object::Reference(item_ids[kids[pos + 1]]));
            }
            let own_kids = &children[child_idx];
            if !own_kids.is_empty() {
                dict.set("First", Object::Reference(item_ids[own_kids[0]]));
                dict.set(
                    "Last",
                    Object::Reference(item_ids[own_kids[own_kids.len() - 1]]),
                );
                dict.set("Count", Object::Integer(desc_count[child_idx] as i64));
            }
            if let Some(p) = item.page_number
                && let Some(&page_id) = pages.get(&p)
            {
                dict.set(
                    "Dest",
                    Object::Array(vec![
                        Object::Reference(page_id),
                        Object::Name(b"Fit".to_vec()),
                    ]),
                );
            }
            doc.objects.insert(item_ids[child_idx], dict.into());
        }
    }

    let root_kids = &children[n];
    let outlines_dict = dictionary! {
        "Type" => "Outlines",
        "First" => Object::Reference(item_ids[root_kids[0]]),
        "Last" => Object::Reference(item_ids[root_kids[root_kids.len() - 1]]),
        "Count" => Object::Integer(n as i64),
    };
    doc.objects.insert(outlines_id, outlines_dict.into());

    let root_id = doc.trailer.get(b"Root")?.as_reference()?;
    let cat = doc.get_object_mut(root_id)?.as_dict_mut()?;
    cat.set("Outlines", Object::Reference(outlines_id));

    doc.prune_objects();
    crate::save_doc_atomic(&mut doc, output)?;
    Ok(n)
}

/// Append a bookmark pointing at a 1-based page number to a PDF's outline tree.
pub fn add_bookmark(
    input: &Path,
    title: &str,
    page_1based: u32,
    depth: u32,
    output: &Path,
) -> Result<usize> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err(PdfError::InvalidInput(
            "Bookmark title cannot be empty".into(),
        ));
    }
    let mut items = list_bookmarks(input)?;
    items.push(BookmarkItem {
        title: trimmed.to_string(),
        page_number: Some(page_1based),
        depth,
    });
    set_bookmarks(input, &items, output)
}

/// Delete a bookmark by its 0-based index in `list_bookmarks` order.
pub fn delete_bookmark(input: &Path, index: usize, output: &Path) -> Result<usize> {
    let mut items = list_bookmarks(input)?;
    if index >= items.len() {
        return Err(PdfError::InvalidInput(format!(
            "Bookmark index {index} out of range (found {} bookmark(s))",
            items.len()
        )));
    }
    items.remove(index);
    set_bookmarks(input, &items, output)
}

#[derive(Debug, Clone)]
struct DiscoveredField {
    object_id: Option<ObjectId>,
    widget_kid_ids: Vec<ObjectId>,
    full_name: String,
    partial_name: String,
    raw_ft: String,
    ff: i64,
    field_type: String,
    value: String,
    read_only: bool,
}

fn field_type_label(raw_ft: &str) -> String {
    match raw_ft {
        "Tx" => "text".to_string(),
        "Btn" => "button".to_string(),
        "Ch" => "choice".to_string(),
        "Sig" => "signature".to_string(),
        "" => "unknown".to_string(),
        other => other.to_lowercase(),
    }
}

fn read_field_value(doc: &Document, dict: &Dictionary) -> String {
    let Ok(val_obj) = dict.get(b"V") else {
        return String::new();
    };
    let Some(resolved) = resolve_obj(doc, val_obj) else {
        return String::new();
    };
    match resolved {
        Object::String(bytes, _) => decode_pdf_string(bytes),
        Object::Name(name) => String::from_utf8_lossy(name).to_string(),
        Object::Array(arr) => arr
            .iter()
            .filter_map(|item| match resolve_obj(doc, item)? {
                Object::String(bytes, _) => Some(decode_pdf_string(bytes)),
                Object::Name(name) => Some(String::from_utf8_lossy(name).to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_form_field(
    doc: &Document,
    field_obj: &Object,
    parent_name: &str,
    inherited_ft: &str,
    inherited_ff: i64,
    depth: u32,
    visited: &mut HashSet<ObjectId>,
    out: &mut Vec<DiscoveredField>,
) {
    if depth > 32 || out.len() >= 10_000 {
        return;
    }
    let obj_id = field_obj.as_reference().ok();
    if let Some(id) = obj_id
        && !visited.insert(id)
    {
        return;
    }
    let Some(dict) = resolve_dict(doc, field_obj) else {
        return;
    };

    let partial = dict
        .get(b"T")
        .ok()
        .and_then(|o| resolve_obj(doc, o))
        .and_then(|o| match o {
            Object::String(bytes, _) => Some(decode_pdf_string(bytes)),
            _ => None,
        })
        .unwrap_or_default();

    let full_name = if parent_name.is_empty() {
        partial.clone()
    } else if partial.is_empty() {
        parent_name.to_string()
    } else {
        format!("{parent_name}.{partial}")
    };

    let raw_ft = dict
        .get(b"FT")
        .ok()
        .and_then(|o| resolve_obj(doc, o))
        .and_then(|o| o.as_name().ok())
        .map(|n| String::from_utf8_lossy(n).to_string())
        .unwrap_or_else(|| inherited_ft.to_string());

    let ff = dict
        .get(b"Ff")
        .ok()
        .and_then(|o| resolve_obj(doc, o))
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(inherited_ff);

    let kids = dict.get(b"Kids").ok().and_then(|k| resolve_array(doc, k));

    if let Some(kid_arr) = kids {
        let has_named_subfields = kid_arr
            .iter()
            .any(|k| resolve_dict(doc, k).is_some_and(|kd| kd.has(b"T") || kd.has(b"Kids")));
        if has_named_subfields {
            for kid in kid_arr {
                walk_form_field(doc, kid, &full_name, &raw_ft, ff, depth + 1, visited, out);
            }
            return;
        }
    }

    if full_name.is_empty() && raw_ft.is_empty() {
        return;
    }

    let widget_kid_ids: Vec<ObjectId> = kids
        .map(|arr| arr.iter().filter_map(|k| k.as_reference().ok()).collect())
        .unwrap_or_default();

    let value = read_field_value(doc, dict);
    let read_only = (ff & 1) != 0;

    out.push(DiscoveredField {
        object_id: obj_id,
        widget_kid_ids,
        full_name,
        partial_name: partial,
        field_type: field_type_label(&raw_ft),
        raw_ft,
        ff,
        value,
        read_only,
    });
}

fn discover_form_fields(doc: &Document) -> Vec<DiscoveredField> {
    let Some(cat) = catalog_dict(doc) else {
        return Vec::new();
    };
    let Ok(acro_obj) = cat.get(b"AcroForm") else {
        return Vec::new();
    };
    let Some(acro_dict) = resolve_dict(doc, acro_obj) else {
        return Vec::new();
    };
    let Ok(fields_obj) = acro_dict.get(b"Fields") else {
        return Vec::new();
    };
    let Some(fields_arr) = resolve_array(doc, fields_obj) else {
        return Vec::new();
    };

    let mut visited = HashSet::new();
    let mut out = Vec::new();
    for field_obj in fields_arr {
        walk_form_field(doc, field_obj, "", "", 0, 0, &mut visited, &mut out);
    }
    out
}

/// List all interactive `/AcroForm` fields in a PDF.
pub fn list_form_fields(path: &Path) -> Result<Vec<FormFieldInfo>> {
    let doc = crate::load::document(path)?;
    let discovered = discover_form_fields(&doc);
    Ok(discovered
        .into_iter()
        .map(|f| FormFieldInfo {
            name: f.full_name,
            field_type: f.field_type,
            value: f.value,
            read_only: f.read_only,
        })
        .collect())
}

fn parse_da_font_size(da: &str) -> Option<f32> {
    let tokens: Vec<&str> = da.split_whitespace().collect();
    for pair in tokens.windows(2) {
        if pair[1] == "Tf"
            && let Ok(sz) = pair[0].parse::<f32>()
        {
            return Some(sz);
        }
    }
    None
}

fn wrap_field_lines(text: &str, max_width: f32, font_size: f32) -> Vec<String> {
    let approx_char_w = (font_size * 0.52).max(1.0);
    let max_chars = (max_width / approx_char_w).floor().max(1.0) as usize;
    let mut out = Vec::new();
    for para in text.replace('\r', "").split('\n') {
        if para.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut current = String::new();
        for word in para.split_whitespace() {
            if current.is_empty() {
                current.push_str(word);
            } else if current.chars().count() + 1 + word.chars().count() <= max_chars {
                current.push(' ');
                current.push_str(word);
            } else {
                out.push(current);
                current = word.to_string();
            }
        }
        if !current.is_empty() {
            out.push(current);
        }
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn encode_pdf_text_string(s: &str) -> Object {
    if s.is_ascii() {
        lopdf::text_string(s)
    } else {
        let mut bytes = Vec::with_capacity(2 + s.len() * 2);
        bytes.extend_from_slice(&[0xFE, 0xFF]);
        for u in s.encode_utf16() {
            bytes.extend_from_slice(&u.to_be_bytes());
        }
        Object::String(bytes, lopdf::StringFormat::Hexadecimal)
    }
}

fn build_text_field_appearance(
    doc: &mut Document,
    widget_w: f32,
    widget_h: f32,
    value: &str,
    da_size: Option<f32>,
    multiline: bool,
) -> Result<ObjectId> {
    let font_size = match da_size {
        Some(sz) if sz > 0.5 => sz.clamp(5.0, 24.0),
        _ if multiline => (widget_h * 0.5).clamp(6.0, 10.0),
        _ => (widget_h * 0.62).clamp(7.0, 12.0),
    };
    let needs_unicode = crate::edit_in_place::encode_winansi_lines_strict(value).is_none()
        || crate::rtl::has_rtl_chars(value);

    let mut ops = vec![
        Operation::new("q", vec![]),
        Operation::new(
            "re",
            vec![0.into(), 0.into(), widget_w.into(), widget_h.into()],
        ),
        Operation::new("W", vec![]),
        Operation::new("n", vec![]),
        Operation::new("BT", vec![]),
        Operation::new("rg", vec![0.08.into(), 0.08.into(), 0.1.into()]),
    ];

    let resources = if needs_unicode {
        let lines: Vec<String> = if multiline {
            wrap_field_lines(value, (widget_w - 4.0).max(10.0), font_size)
        } else {
            vec![value.replace(['\r', '\n'], " ")]
        };
        let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let fk = "PBUniField".to_string();
        let (type0_id, fb) = crate::fonts::build_unicode_fallback_font_obj(
            doc,
            &line_refs,
            None,
            false,
            false,
            fk.clone(),
        )?;
        ops.push(Operation::new(
            "Tf",
            vec![Object::Name(fk.as_bytes().to_vec()), font_size.into()],
        ));
        let leading = font_size * 1.22;
        let start_y = if multiline {
            (widget_h - font_size - 2.0).max(2.0)
        } else {
            ((widget_h - font_size * 0.72) * 0.5).max(1.5)
        };
        for (idx, glyphs) in fb.lines.iter().enumerate() {
            let line_w = fb.line_widths_1000.get(idx).copied().unwrap_or(0.0) / 1000.0 * font_size;
            let line_x = if crate::rtl::is_rtl_dominant(lines[idx].as_str()) {
                (widget_w - line_w - 3.0).max(2.0)
            } else {
                2.0
            };
            let line_y = start_y - (idx as f32) * leading;
            for sg in glyphs {
                let gx = line_x + sg.x_offset_1000 / 1000.0 * font_size;
                ops.push(Operation::new(
                    "Tm",
                    vec![
                        1.0.into(),
                        0.0.into(),
                        0.0.into(),
                        1.0.into(),
                        gx.into(),
                        line_y.into(),
                    ],
                ));
                ops.push(Operation::new(
                    "Tj",
                    vec![Object::String(
                        sg.cid.to_be_bytes().to_vec(),
                        lopdf::StringFormat::Hexadecimal,
                    )],
                ));
            }
        }
        dictionary! {
            "Font" => dictionary! { fk => type0_id },
        }
    } else {
        let font_dict = dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
            "Encoding" => "WinAnsiEncoding",
        };
        let font_id = doc.add_object(font_dict);
        ops.push(Operation::new(
            "Tf",
            vec![Object::Name(b"Helv".to_vec()), font_size.into()],
        ));

        if multiline {
            let leading = font_size * 1.22;
            let lines = wrap_field_lines(value, (widget_w - 4.0).max(10.0), font_size);
            let start_y = (widget_h - font_size - 2.0).max(2.0);
            ops.push(Operation::new("TL", vec![leading.into()]));
            ops.push(Operation::new("Td", vec![2.0.into(), start_y.into()]));
            for (idx, line) in lines.iter().enumerate() {
                if idx > 0 {
                    ops.push(Operation::new("T*", vec![]));
                }
                ops.push(Operation::new("Tj", vec![winansi(line)]));
            }
        } else {
            let clean = value.replace(['\r', '\n'], " ");
            let y = ((widget_h - font_size * 0.72) * 0.5).max(1.5);
            ops.push(Operation::new("Td", vec![2.0.into(), y.into()]));
            ops.push(Operation::new("Tj", vec![winansi(clean)]));
        }
        dictionary! {
            "Font" => dictionary! { "Helv" => font_id },
        }
    };

    ops.push(Operation::new("ET", vec![]));
    ops.push(Operation::new("Q", vec![]));

    let encoded = Content { operations: ops }.encode()?;
    let stream_dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Form",
        "FormType" => 1,
        "BBox" => vec![0.into(), 0.into(), widget_w.into(), widget_h.into()],
        "Resources" => resources,
    };
    Ok(doc.add_object(Stream::new(stream_dict, encoded)))
}

fn widget_rect_dims(doc: &Document, id: ObjectId) -> Option<(f32, f32)> {
    let dict = doc.get_dictionary(id).ok()?;
    let arr = dict.get(b"Rect").ok().and_then(|o| resolve_array(doc, o))?;
    if arr.len() != 4 {
        return None;
    }
    let nums: Vec<f32> = arr
        .iter()
        .filter_map(|o| resolve_obj(doc, o).and_then(num_from_obj))
        .collect();
    if nums.len() != 4 {
        return None;
    }
    let w = (nums[2] - nums[0]).abs();
    let h = (nums[3] - nums[1]).abs();
    (w >= 2.0 && h >= 2.0).then_some((w, h))
}

/// Fill matching `/AcroForm` fields (text, choice, button) and set `/NeedAppearances true`
/// so PDF viewers render updated field values cleanly. Returns the count of updated fields.
pub fn fill_form_fields(
    input: &Path,
    values: &HashMap<String, String>,
    output: &Path,
) -> Result<usize> {
    let mut doc = crate::load::document(input)?;
    let discovered = discover_form_fields(&doc);
    let mut updated = 0usize;

    for field in &discovered {
        if field.read_only {
            continue;
        }
        let Some(new_val) = values
            .get(&field.full_name)
            .or_else(|| values.get(&field.partial_name))
        else {
            continue;
        };

        let Some(field_id) = field.object_id else {
            continue;
        };

        if field.raw_ft == "Btn" {
            let wanted = new_val.trim().trim_start_matches('/');
            // Every widget names its own "on" state (`Yes`, `On`, `1`, `Si`...).
            let widgets: Vec<(ObjectId, Vec<Vec<u8>>)> = std::iter::once(&field_id)
                .chain(&field.widget_kid_ids)
                .filter_map(|id| Some((*id, on_states(&doc, doc.get_dictionary(*id).ok()?))))
                .collect();
            let mut states = widgets.iter().flat_map(|(_, states)| states);
            let lower = wanted.to_lowercase();
            let named = states
                .clone()
                .find(|s| String::from_utf8_lossy(s).to_lowercase() == lower);
            let state_name = match (named, lower.as_str()) {
                (Some(state), _) => state.clone(),
                (None, "false" | "no" | "off" | "0" | "") => b"Off".to_vec(),
                (None, "true" | "yes" | "on" | "1" | "checked") => {
                    states.next().cloned().unwrap_or_else(|| b"Yes".to_vec())
                }
                (None, _) => wanted.as_bytes().to_vec(),
            };

            if let Ok(dict) = doc.get_object_mut(field_id).and_then(Object::as_dict_mut) {
                dict.set("V", Object::Name(state_name.clone()));
                updated += 1;
            }
            for (id, states) in widgets {
                if id == field_id && !field.widget_kid_ids.is_empty() {
                    continue;
                }
                let on = states.is_empty() || states.contains(&state_name);
                let shown = if on {
                    state_name.clone()
                } else {
                    b"Off".to_vec()
                };
                if let Ok(dict) = doc.get_object_mut(id).and_then(Object::as_dict_mut) {
                    dict.set("AS", Object::Name(shown));
                }
            }
        } else {
            let field_da = doc
                .get_dictionary(field_id)
                .ok()
                .and_then(|d| d.get(b"DA").ok())
                .and_then(|o| resolve_obj(&doc, o))
                .and_then(|o| match o {
                    Object::String(bytes, _) => Some(decode_pdf_string(bytes)),
                    _ => None,
                });
            let multiline = (field.ff & (1 << 12)) != 0;
            let synthesize_ap = matches!(field.raw_ft.as_str(), "Tx" | "Ch") && !new_val.is_empty();

            if let Ok(dict) = doc.get_object_mut(field_id).and_then(Object::as_dict_mut) {
                dict.set("V", encode_pdf_text_string(new_val));
                dict.remove(b"AP");
                updated += 1;
            }
            for &kid_id in &field.widget_kid_ids {
                if let Ok(kdict) = doc.get_object_mut(kid_id).and_then(Object::as_dict_mut) {
                    kdict.remove(b"AP");
                }
            }

            if synthesize_ap {
                let mut widget_ids: Vec<ObjectId> = Vec::new();
                if widget_rect_dims(&doc, field_id).is_some() {
                    widget_ids.push(field_id);
                }
                for &kid_id in &field.widget_kid_ids {
                    if !widget_ids.contains(&kid_id) && widget_rect_dims(&doc, kid_id).is_some() {
                        widget_ids.push(kid_id);
                    }
                }
                for wid in widget_ids {
                    let Some((w, h)) = widget_rect_dims(&doc, wid) else {
                        continue;
                    };
                    let da_size = doc
                        .get_dictionary(wid)
                        .ok()
                        .and_then(|d| d.get(b"DA").ok())
                        .and_then(|o| resolve_obj(&doc, o))
                        .and_then(|o| match o {
                            Object::String(bytes, _) => Some(decode_pdf_string(bytes)),
                            _ => None,
                        })
                        .or_else(|| field_da.clone())
                        .and_then(|da| parse_da_font_size(&da));
                    if let Ok(ap_id) =
                        build_text_field_appearance(&mut doc, w, h, new_val, da_size, multiline)
                        && let Ok(wdict) = doc.get_object_mut(wid).and_then(Object::as_dict_mut)
                    {
                        wdict.set("AP", Object::Dictionary(dictionary! { "N" => ap_id }));
                    }
                }
            }
        }
    }

    // Set /NeedAppearances true on /AcroForm so viewers refresh visual field appearances
    if let Ok(root_id) = doc.trailer.get(b"Root").and_then(Object::as_reference) {
        let acro_ref = doc
            .get_object(root_id)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .and_then(|cat| cat.get(b"AcroForm").ok())
            .and_then(|o| o.as_reference().ok());

        if let Some(acro_id) = acro_ref {
            if let Ok(acro_dict) = doc.get_object_mut(acro_id).and_then(Object::as_dict_mut) {
                acro_dict.set("NeedAppearances", Object::Boolean(true));
            }
        } else if let Ok(cat_dict) = doc.get_object_mut(root_id).and_then(Object::as_dict_mut)
            && let Ok(acro_dict) = cat_dict.get_mut(b"AcroForm").and_then(Object::as_dict_mut)
        {
            acro_dict.set("NeedAppearances", Object::Boolean(true));
        }
    }

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(updated)
}

fn resolve_appearance_stream(
    doc: &Document,
    annot: &Dictionary,
) -> Option<(Option<ObjectId>, Stream)> {
    let ap_obj = annot.get(b"AP").ok()?;
    let ap_dict = resolve_dict(doc, ap_obj)?;
    let n_obj = ap_dict.get(b"N").ok()?;
    match resolve_obj(doc, n_obj)? {
        Object::Stream(s) => {
            let oid = n_obj.as_reference().ok();
            Some((oid, s.clone()))
        }
        Object::Dictionary(states) => {
            let as_name = annot
                .get(b"AS")
                .ok()
                .and_then(|o| resolve_obj(doc, o))
                .and_then(|o| o.as_name().ok());
            let chosen = as_name
                .and_then(|k| states.get(k).ok())
                .or_else(|| states.get(b"On").ok())
                .or_else(|| states.get(b"Yes").ok())
                .or_else(|| states.iter().next().map(|(_, v)| v))?;
            match resolve_obj(doc, chosen)? {
                Object::Stream(s) => {
                    let oid = chosen.as_reference().ok();
                    Some((oid, s.clone()))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn parse_rect_f32(doc: &Document, obj: &Object) -> Option<[f32; 4]> {
    let arr = resolve_obj(doc, obj)?.as_array().ok()?;
    if arr.len() != 4 {
        return None;
    }
    let vals: Vec<f32> = arr.iter().filter_map(num_from_obj).collect();
    if vals.len() != 4 {
        return None;
    }
    Some([vals[0], vals[1], vals[2], vals[3]])
}

fn ensure_page_xobject_dict(doc: &mut Document, page_id: ObjectId, name: &str, obj_id: ObjectId) {
    let mut resources = doc
        .get_object(page_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|pd| pd.get(b"Resources").ok())
        .and_then(|r| resolve_dict(doc, r).cloned())
        .unwrap_or_default();
    let mut xobjs = resources
        .get(b"XObject")
        .ok()
        .and_then(|x| resolve_dict(doc, x).cloned())
        .unwrap_or_default();
    xobjs.set(name, Object::Reference(obj_id));
    resources.set("XObject", Object::Dictionary(xobjs));
    if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
        pd.set("Resources", Object::Dictionary(resources));
    }
}

/// Flatten interactive form fields (`/Widget`) and markup annotations into static page content,
/// preserving `/Link` annotations so hyperlinks stay clickable.
///
/// Paperbat's own annotations whose visuals are already baked into page content (`/PBNoteId` and
/// `/PBHlId`) are removed from `/Annots` without double-painting. Any other flattened annotation
/// with a normal appearance stream (`/AP /N`) is placed onto the page as a Form XObject.
/// Removes `/AcroForm` from the catalog when no widget annotations remain.
pub fn flatten_pdf(input: &Path, output: &Path) -> Result<usize> {
    let mut doc = crate::load::document(input)?;
    let pages: Vec<(u32, ObjectId)> = doc.get_pages().into_iter().collect();
    let mut flattened = 0usize;
    let mut any_widget_remaining = false;
    let mut xobj_seq = 0usize;

    for (_page_num, page_id) in pages {
        let annots_entry = doc
            .get_object(page_id)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .and_then(|pd| pd.get(b"Annots").ok())
            .cloned();
        let Some(annots_entry) = annots_entry else {
            continue;
        };
        let Some(annots_arr) = resolve_obj(&doc, &annots_entry)
            .and_then(|o| o.as_array().ok())
            .cloned()
        else {
            continue;
        };

        let mut kept: Vec<Object> = Vec::with_capacity(annots_arr.len());
        let mut draw_ops: Vec<Operation> = Vec::new();
        let mut page_changed = false;

        for item in annots_arr {
            let Some(dict) = resolve_dict(&doc, &item).cloned() else {
                kept.push(item);
                continue;
            };
            let subtype = dict
                .get(b"Subtype")
                .ok()
                .and_then(|o| o.as_name().ok())
                .map(|n| String::from_utf8_lossy(n).to_string())
                .unwrap_or_default();

            if subtype == "Link" {
                kept.push(item);
                continue;
            }
            if subtype == "Popup" {
                page_changed = true;
                continue;
            }

            let already_baked = dict.has(b"PBNoteId") || dict.has(b"PBHlId");
            if !already_baked
                && let Some(rect) = dict.get(b"Rect").ok().and_then(|r| parse_rect_f32(&doc, r))
                && let Some((existing_id, stream)) = resolve_appearance_stream(&doc, &dict)
            {
                let rx0 = rect[0].min(rect[2]);
                let ry0 = rect[1].min(rect[3]);
                let rw = (rect[2] - rect[0]).abs();
                let rh = (rect[3] - rect[1]).abs();
                let bbox = stream
                    .dict
                    .get(b"BBox")
                    .ok()
                    .and_then(|b| parse_rect_f32(&doc, b))
                    .unwrap_or([0.0, 0.0, rw.max(1.0), rh.max(1.0)]);
                let bx0 = bbox[0].min(bbox[2]);
                let by0 = bbox[1].min(bbox[3]);
                let bw = (bbox[2] - bbox[0]).abs();
                let bh = (bbox[3] - bbox[1]).abs();
                if rw > 0.01 && rh > 0.01 && bw > 0.001 && bh > 0.001 {
                    let obj_id = match existing_id {
                        Some(id) => id,
                        None => doc.add_object(Object::Stream(stream)),
                    };
                    let res_name = format!("PBFlat{xobj_seq}");
                    xobj_seq += 1;
                    ensure_page_xobject_dict(&mut doc, page_id, &res_name, obj_id);

                    let sx = rw / bw;
                    let sy = rh / bh;
                    let tx = rx0 - bx0 * sx;
                    let ty = ry0 - by0 * sy;
                    draw_ops.push(Operation::new("q", vec![]));
                    draw_ops.push(Operation::new(
                        "cm",
                        vec![
                            sx.into(),
                            0.0f32.into(),
                            0.0f32.into(),
                            sy.into(),
                            tx.into(),
                            ty.into(),
                        ],
                    ));
                    draw_ops.push(Operation::new(
                        "Do",
                        vec![Object::Name(res_name.into_bytes())],
                    ));
                    draw_ops.push(Operation::new("Q", vec![]));
                }
            }

            flattened += 1;
            page_changed = true;
        }

        for item in &kept {
            if let Some(d) = resolve_dict(&doc, item)
                && d.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) == Some(b"Widget")
            {
                any_widget_remaining = true;
            }
        }

        if page_changed {
            if !draw_ops.is_empty() {
                let mut content = begin_overlay(&doc, page_id)?;
                content.operations.extend(draw_ops);
                content.operations.push(Operation::new("Q", vec![]));
                doc.change_page_content(page_id, content.encode()?)?;
            }
            if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
                if kept.is_empty() {
                    pd.remove(b"Annots");
                } else {
                    pd.set("Annots", Object::Array(kept));
                }
            }
        }
    }

    if !any_widget_remaining
        && let Ok(root_id) = doc.trailer.get(b"Root").and_then(Object::as_reference)
        && let Ok(cat) = doc.get_object_mut(root_id).and_then(Object::as_dict_mut)
    {
        cat.remove(b"AcroForm");
    }

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(flattened)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FormFieldKind {
    Text,
    Checkbox,
    Radio,
    Dropdown,
}

impl FormFieldKind {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "text" | "tx" => Some(Self::Text),
            "checkbox" | "check" | "btn" => Some(Self::Checkbox),
            "radio" => Some(Self::Radio),
            "dropdown" | "combo" | "choice" | "select" | "ch" => Some(Self::Dropdown),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewFormField {
    pub page_number: u32,
    pub name: String,
    pub kind: FormFieldKind,
    pub rect: NormalizedRect,
    #[serde(default)]
    pub default_value: Option<String>,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub multiline: bool,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub font_size: Option<f32>,
}

fn safe_pdf_name(raw: &str, fallback_idx: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    for b in raw.trim().bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-') {
            out.push(b);
        } else if matches!(b, b' ' | b'.' | b'/') && !out.ends_with(b"_") && !out.is_empty() {
            out.push(b'_');
        }
    }
    while out.ends_with(b"_") {
        out.pop();
    }
    if out.is_empty() || out.eq_ignore_ascii_case(b"Off") {
        format!("Choice{}", fallback_idx + 1).into_bytes()
    } else {
        out
    }
}

fn normalized_to_pdf_rect(page_box: [f32; 4], rect: NormalizedRect) -> Result<[f32; 4]> {
    if !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.width.is_finite()
        || !rect.height.is_finite()
    {
        return Err(PdfError::InvalidInput(
            "Form field rect values must be finite numbers".into(),
        ));
    }
    let [x0, y0, x1, y1] = page_box;
    let pw = (x1 - x0).abs();
    let ph = (y1 - y0).abs();
    if pw < 1.0 || ph < 1.0 {
        return Err(PdfError::InvalidInput("Invalid page dimensions".into()));
    }
    let min_x = x0.min(x1);
    let max_y = y0.max(y1);
    let llx = min_x + rect.x.clamp(0.0, 1.0) * pw;
    let urx = min_x + (rect.x + rect.width).clamp(0.0, 1.0) * pw;
    let ury = max_y - rect.y.clamp(0.0, 1.0) * ph;
    let lly = max_y - (rect.y + rect.height).clamp(0.0, 1.0) * ph;
    if urx - llx < 2.0 || ury - lly < 2.0 {
        return Err(PdfError::InvalidInput(
            "Form field rect is too small (minimum 2x2 pt)".into(),
        ));
    }
    Ok([llx, lly, urx, ury])
}

fn build_checkbox_appearance(
    doc: &mut Document,
    w: f32,
    h: f32,
    checked: bool,
) -> Result<ObjectId> {
    let mut ops = vec![
        Operation::new("q", vec![]),
        Operation::new("w", vec![1.0.into()]),
        Operation::new("RG", vec![0.25.into(), 0.27.into(), 0.30.into()]),
        Operation::new("rg", vec![1.0.into(), 1.0.into(), 1.0.into()]),
        Operation::new(
            "re",
            vec![
                0.5.into(),
                0.5.into(),
                (w - 1.0).max(1.0).into(),
                (h - 1.0).max(1.0).into(),
            ],
        ),
        Operation::new("B", vec![]),
    ];
    if checked {
        let stroke = (w.min(h) * 0.14).clamp(1.0, 2.5);
        ops.push(Operation::new("w", vec![stroke.into()]));
        ops.push(Operation::new(
            "RG",
            vec![0.08.into(), 0.12.into(), 0.18.into()],
        ));
        ops.push(Operation::new(
            "m",
            vec![(w * 0.20).into(), (h * 0.52).into()],
        ));
        ops.push(Operation::new(
            "l",
            vec![(w * 0.42).into(), (h * 0.24).into()],
        ));
        ops.push(Operation::new(
            "l",
            vec![(w * 0.82).into(), (h * 0.78).into()],
        ));
        ops.push(Operation::new("S", vec![]));
    }
    ops.push(Operation::new("Q", vec![]));
    let encoded = Content { operations: ops }.encode()?;
    let stream_dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Form",
        "FormType" => 1,
        "BBox" => vec![0.into(), 0.into(), w.into(), h.into()],
    };
    Ok(doc.add_object(Stream::new(stream_dict, encoded)))
}

fn build_radio_appearance(doc: &mut Document, w: f32, h: f32, selected: bool) -> Result<ObjectId> {
    let cx = w * 0.5;
    let cy = h * 0.5;
    let r = (w.min(h) * 0.5 - 0.8).max(1.0);
    let k = 0.552_284_8 * r;
    let circle_ops = |cx: f32, cy: f32, r: f32, k: f32| -> Vec<Operation> {
        vec![
            Operation::new("m", vec![(cx + r).into(), cy.into()]),
            Operation::new(
                "c",
                vec![
                    (cx + r).into(),
                    (cy + k).into(),
                    (cx + k).into(),
                    (cy + r).into(),
                    cx.into(),
                    (cy + r).into(),
                ],
            ),
            Operation::new(
                "c",
                vec![
                    (cx - k).into(),
                    (cy + r).into(),
                    (cx - r).into(),
                    (cy + k).into(),
                    (cx - r).into(),
                    cy.into(),
                ],
            ),
            Operation::new(
                "c",
                vec![
                    (cx - r).into(),
                    (cy - k).into(),
                    (cx - k).into(),
                    (cy - r).into(),
                    cx.into(),
                    (cy - r).into(),
                ],
            ),
            Operation::new(
                "c",
                vec![
                    (cx + k).into(),
                    (cy - r).into(),
                    (cx + r).into(),
                    (cy - k).into(),
                    (cx + r).into(),
                    cy.into(),
                ],
            ),
        ]
    };

    let mut ops = vec![
        Operation::new("q", vec![]),
        Operation::new("w", vec![1.0.into()]),
        Operation::new("RG", vec![0.25.into(), 0.27.into(), 0.30.into()]),
        Operation::new("rg", vec![1.0.into(), 1.0.into(), 1.0.into()]),
    ];
    ops.extend(circle_ops(cx, cy, r, k));
    ops.push(Operation::new("B", vec![]));
    if selected {
        let ir = (r * 0.48).max(0.8);
        let ik = 0.552_284_8 * ir;
        ops.push(Operation::new(
            "rg",
            vec![0.08.into(), 0.12.into(), 0.18.into()],
        ));
        ops.extend(circle_ops(cx, cy, ir, ik));
        ops.push(Operation::new("f", vec![]));
    }
    ops.push(Operation::new("Q", vec![]));
    let encoded = Content { operations: ops }.encode()?;
    let stream_dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Form",
        "FormType" => 1,
        "BBox" => vec![0.into(), 0.into(), w.into(), h.into()],
    };
    Ok(doc.add_object(Stream::new(stream_dict, encoded)))
}

fn ensure_acroform(doc: &mut Document) -> Result<ObjectId> {
    let root_id = doc
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(|_| PdfError::InvalidInput("Missing catalog Root object".into()))?;

    let existing = doc
        .get_object(root_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|c| c.get(b"AcroForm").ok())
        .cloned();

    let acro_id = match existing {
        Some(Object::Reference(id)) => id,
        Some(Object::Dictionary(d)) => {
            let id = doc.add_object(Object::Dictionary(d));
            if let Ok(cat) = doc.get_object_mut(root_id).and_then(Object::as_dict_mut) {
                cat.set("AcroForm", Object::Reference(id));
            }
            id
        }
        _ => {
            let id = doc.add_object(Object::Dictionary(dictionary! {
                "Fields" => Object::Array(Vec::new()),
                "NeedAppearances" => true,
            }));
            if let Ok(cat) = doc.get_object_mut(root_id).and_then(Object::as_dict_mut) {
                cat.set("AcroForm", Object::Reference(id));
            }
            id
        }
    };

    let has_helv = doc
        .get_object(acro_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|ad| ad.get(b"DR").ok())
        .and_then(|dr| resolve_dict(doc, dr))
        .and_then(|drd| drd.get(b"Font").ok())
        .and_then(|f| resolve_dict(doc, f))
        .is_some_and(|fd| fd.has(b"Helv"));

    let helv_id = if has_helv {
        None
    } else {
        Some(doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
            "Encoding" => "WinAnsiEncoding",
        }))
    };

    let mut dr = doc
        .get_object(acro_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|ad| ad.get(b"DR").ok())
        .and_then(|o| resolve_dict(doc, o).cloned())
        .unwrap_or_default();
    if let Some(fid) = helv_id {
        let mut fonts = dr
            .get(b"Font")
            .ok()
            .and_then(|o| resolve_dict(doc, o).cloned())
            .unwrap_or_default();
        fonts.set("Helv", Object::Reference(fid));
        dr.set("Font", Object::Dictionary(fonts));
    }

    let fields_arr = doc
        .get_object(acro_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|ad| ad.get(b"Fields").ok())
        .and_then(|o| resolve_array(doc, o).cloned())
        .unwrap_or_default();

    if let Ok(ad) = doc.get_object_mut(acro_id).and_then(Object::as_dict_mut) {
        ad.set("Fields", Object::Array(fields_arr));
        ad.set("NeedAppearances", Object::Boolean(true));
        ad.set("DR", Object::Dictionary(dr));
    }
    Ok(acro_id)
}

fn append_page_annot(doc: &mut Document, page_id: ObjectId, annot_id: ObjectId) {
    let annots_obj = doc
        .get_object(page_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|pd| pd.get(b"Annots").ok())
        .cloned();
    let mut annots = match &annots_obj {
        Some(obj) => resolve_array(doc, obj).cloned().unwrap_or_default(),
        None => Vec::new(),
    };
    annots.push(Object::Reference(annot_id));
    if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
        pd.set("Annots", Object::Array(annots));
    }
}

fn is_truthy_check(s: &str) -> bool {
    matches!(
        s.trim()
            .trim_start_matches('/')
            .to_ascii_lowercase()
            .as_str(),
        "true" | "yes" | "on" | "1" | "checked"
    )
}

/// Add one or more interactive `/AcroForm` fields (text, checkbox, radio group, or dropdown)
/// and attach their `/Widget` annotations and default appearances to the target pages.
/// Returns the number of fields added.
pub fn add_form_fields(input: &Path, fields: &[NewFormField], output: &Path) -> Result<usize> {
    if fields.is_empty() {
        return Err(PdfError::InvalidInput(
            "Provide at least one form field to add".into(),
        ));
    }

    let mut doc = crate::load::document(input)?;
    let pages: BTreeMap<u32, ObjectId> = doc.get_pages();
    let total_pages = pages.len() as u32;
    let acro_id = ensure_acroform(&mut doc)?;

    let mut new_field_ids = Vec::with_capacity(fields.len());

    for field in fields {
        let name = field.name.trim();
        if name.is_empty() {
            return Err(PdfError::InvalidInput(
                "Form field name cannot be empty".into(),
            ));
        }
        let Some(&page_id) = pages.get(&field.page_number) else {
            return Err(PdfError::PageOutOfRange {
                page: field.page_number,
                total: total_pages,
            });
        };
        let pbox = page_box(&doc, page_id);
        let rect_pt = normalized_to_pdf_rect(pbox, field.rect)?;
        let w = rect_pt[2] - rect_pt[0];
        let h = rect_pt[3] - rect_pt[1];
        let font_sz = field.font_size.filter(|s| s.is_finite() && *s > 0.5);
        let da_str = match font_sz {
            Some(sz) => format!("/Helv {sz:.1} Tf 0 g"),
            None => "/Helv 0 Tf 0 g".to_string(),
        };
        let border_mk = dictionary! {
            "BC" => vec![0.35.into(), 0.38.into(), 0.44.into()],
            "BG" => vec![1.0.into(), 1.0.into(), 1.0.into()],
        };
        let ro_flag: i64 = if field.read_only { 1 } else { 0 };
        let default_val = field.default_value.as_deref().unwrap_or("");

        match field.kind {
            FormFieldKind::Text => {
                let mut ff = ro_flag;
                if field.multiline {
                    ff |= 1 << 12;
                }
                let mut widget = dictionary! {
                    "Type" => "Annot",
                    "Subtype" => "Widget",
                    "Rect" => vec![rect_pt[0].into(), rect_pt[1].into(), rect_pt[2].into(), rect_pt[3].into()],
                    "P" => page_id,
                    "F" => 4,
                    "FT" => "Tx",
                    "T" => encode_pdf_text_string(name),
                    "Ff" => ff,
                    "DA" => Object::string_literal(da_str),
                    "MK" => border_mk,
                };
                if !default_val.is_empty() {
                    widget.set("V", encode_pdf_text_string(default_val));
                    let ap_id = build_text_field_appearance(
                        &mut doc,
                        w,
                        h,
                        default_val,
                        font_sz,
                        field.multiline,
                    )?;
                    widget.set("AP", Object::Dictionary(dictionary! { "N" => ap_id }));
                } else {
                    widget.set("V", encode_pdf_text_string(""));
                }
                let wid = doc.add_object(Object::Dictionary(widget));
                append_page_annot(&mut doc, page_id, wid);
                new_field_ids.push(Object::Reference(wid));
            }
            FormFieldKind::Dropdown => {
                let ff = ro_flag | (1 << 17);
                let opts: Vec<Object> = field
                    .options
                    .iter()
                    .map(|o| encode_pdf_text_string(o.trim()))
                    .collect();
                let mut widget = dictionary! {
                    "Type" => "Annot",
                    "Subtype" => "Widget",
                    "Rect" => vec![rect_pt[0].into(), rect_pt[1].into(), rect_pt[2].into(), rect_pt[3].into()],
                    "P" => page_id,
                    "F" => 4,
                    "FT" => "Ch",
                    "T" => encode_pdf_text_string(name),
                    "Ff" => ff,
                    "DA" => Object::string_literal(da_str),
                    "MK" => border_mk,
                    "Opt" => opts,
                };
                if !default_val.is_empty() {
                    widget.set("V", encode_pdf_text_string(default_val));
                    let ap_id =
                        build_text_field_appearance(&mut doc, w, h, default_val, font_sz, false)?;
                    widget.set("AP", Object::Dictionary(dictionary! { "N" => ap_id }));
                } else {
                    widget.set("V", encode_pdf_text_string(""));
                }
                let wid = doc.add_object(Object::Dictionary(widget));
                append_page_annot(&mut doc, page_id, wid);
                new_field_ids.push(Object::Reference(wid));
            }
            FormFieldKind::Checkbox => {
                let checked = is_truthy_check(default_val);
                let state_name = if checked {
                    b"Yes".to_vec()
                } else {
                    b"Off".to_vec()
                };
                let yes_ap = build_checkbox_appearance(&mut doc, w, h, true)?;
                let off_ap = build_checkbox_appearance(&mut doc, w, h, false)?;
                let widget = dictionary! {
                    "Type" => "Annot",
                    "Subtype" => "Widget",
                    "Rect" => vec![rect_pt[0].into(), rect_pt[1].into(), rect_pt[2].into(), rect_pt[3].into()],
                    "P" => page_id,
                    "F" => 4,
                    "FT" => "Btn",
                    "T" => encode_pdf_text_string(name),
                    "Ff" => ro_flag,
                    "MK" => border_mk,
                    "V" => Object::Name(state_name.clone()),
                    "AS" => Object::Name(state_name),
                    "AP" => dictionary! {
                        "N" => dictionary! {
                            "Yes" => yes_ap,
                            "Off" => off_ap,
                        },
                    },
                };
                let wid = doc.add_object(Object::Dictionary(widget));
                append_page_annot(&mut doc, page_id, wid);
                new_field_ids.push(Object::Reference(wid));
            }
            FormFieldKind::Radio => {
                let ff = ro_flag | (1 << 15) | (1 << 14);
                let raw_opts: Vec<&str> = if field.options.is_empty() {
                    vec!["Choice1"]
                } else {
                    field.options.iter().map(String::as_str).collect()
                };
                let mut used_names: HashSet<Vec<u8>> = HashSet::new();
                let mut state_names: Vec<Vec<u8>> = Vec::with_capacity(raw_opts.len());
                for (i, opt) in raw_opts.iter().enumerate() {
                    let mut candidate = safe_pdf_name(opt, i);
                    if !used_names.insert(candidate.clone()) {
                        candidate = format!("{}_{}", String::from_utf8_lossy(&candidate), i + 1)
                            .into_bytes();
                        used_names.insert(candidate.clone());
                    }
                    state_names.push(candidate);
                }

                let selected_state: Vec<u8> = if default_val.trim().is_empty() {
                    b"Off".to_vec()
                } else {
                    let wanted_lower = default_val
                        .trim()
                        .trim_start_matches('/')
                        .to_ascii_lowercase();
                    raw_opts
                        .iter()
                        .zip(state_names.iter())
                        .find(|(raw, safe)| {
                            raw.trim().eq_ignore_ascii_case(&wanted_lower)
                                || String::from_utf8_lossy(safe).eq_ignore_ascii_case(&wanted_lower)
                        })
                        .map(|(_, safe)| safe.clone())
                        .unwrap_or_else(|| b"Off".to_vec())
                };

                if state_names.len() == 1 {
                    let st = &state_names[0];
                    let on_ap = build_radio_appearance(&mut doc, w, h, true)?;
                    let off_ap = build_radio_appearance(&mut doc, w, h, false)?;
                    let mut ap_n = Dictionary::new();
                    ap_n.set(st.clone(), Object::Reference(on_ap));
                    ap_n.set("Off", Object::Reference(off_ap));
                    let widget = dictionary! {
                        "Type" => "Annot",
                        "Subtype" => "Widget",
                        "Rect" => vec![rect_pt[0].into(), rect_pt[1].into(), rect_pt[2].into(), rect_pt[3].into()],
                        "P" => page_id,
                        "F" => 4,
                        "FT" => "Btn",
                        "T" => encode_pdf_text_string(name),
                        "Ff" => ff,
                        "MK" => border_mk,
                        "V" => Object::Name(selected_state.clone()),
                        "AS" => Object::Name(selected_state),
                        "AP" => dictionary! { "N" => Object::Dictionary(ap_n) },
                    };
                    let wid = doc.add_object(Object::Dictionary(widget));
                    append_page_annot(&mut doc, page_id, wid);
                    new_field_ids.push(Object::Reference(wid));
                } else {
                    let parent_id = doc.new_object_id();
                    let slot_w = w / state_names.len() as f32;
                    let side = h.min((slot_w * 0.85).max(2.0)).max(2.0);
                    let mut kid_refs = Vec::with_capacity(state_names.len());
                    for (i, st) in state_names.iter().enumerate() {
                        let kx0 = rect_pt[0] + i as f32 * slot_w;
                        let ky0 = rect_pt[1] + (h - side) * 0.5;
                        let kx1 = kx0 + side;
                        let ky1 = ky0 + side;
                        let on_ap = build_radio_appearance(&mut doc, side, side, true)?;
                        let off_ap = build_radio_appearance(&mut doc, side, side, false)?;
                        let mut ap_n = Dictionary::new();
                        ap_n.set(st.clone(), Object::Reference(on_ap));
                        ap_n.set("Off", Object::Reference(off_ap));
                        let as_val = if *st == selected_state {
                            st.clone()
                        } else {
                            b"Off".to_vec()
                        };
                        let kid = dictionary! {
                            "Type" => "Annot",
                            "Subtype" => "Widget",
                            "Parent" => parent_id,
                            "Rect" => vec![kx0.into(), ky0.into(), kx1.into(), ky1.into()],
                            "P" => page_id,
                            "F" => 4,
                            "MK" => border_mk.clone(),
                            "AS" => Object::Name(as_val),
                            "AP" => dictionary! { "N" => Object::Dictionary(ap_n) },
                        };
                        let kid_id = doc.add_object(Object::Dictionary(kid));
                        append_page_annot(&mut doc, page_id, kid_id);
                        kid_refs.push(Object::Reference(kid_id));
                    }
                    let parent_dict = dictionary! {
                        "FT" => "Btn",
                        "T" => encode_pdf_text_string(name),
                        "Ff" => ff,
                        "V" => Object::Name(selected_state),
                        "Kids" => kid_refs,
                    };
                    doc.objects
                        .insert(parent_id, Object::Dictionary(parent_dict));
                    new_field_ids.push(Object::Reference(parent_id));
                }
            }
        }
    }

    let added = new_field_ids.len();
    if let Ok(ad) = doc.get_object_mut(acro_id).and_then(Object::as_dict_mut)
        && let Ok(Object::Array(existing)) = ad.get_mut(b"Fields")
    {
        existing.extend(new_field_ids);
    }

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(added)
}

/// Add a single interactive `/AcroForm` field to a PDF.
pub fn add_form_field(input: &Path, field: &NewFormField, output: &Path) -> Result<usize> {
    add_form_fields(input, std::slice::from_ref(field), output)
}

fn font_descriptor_has_program(doc: &Document, desc_obj: &Object) -> bool {
    let Some(desc) = resolve_dict(doc, desc_obj) else {
        return false;
    };
    desc.has(b"FontFile") || desc.has(b"FontFile2") || desc.has(b"FontFile3")
}

fn is_font_embedded(doc: &Document, font_dict: &Dictionary) -> bool {
    let subtype = font_dict
        .get(b"Subtype")
        .ok()
        .and_then(|o| o.as_name().ok())
        .unwrap_or(b"");

    if subtype == b"Type3" {
        return true;
    }

    if let Ok(fd) = font_dict.get(b"FontDescriptor")
        && font_descriptor_has_program(doc, fd)
    {
        return true;
    }

    if subtype == b"Type0"
        && let Ok(desc_fonts) = font_dict.get(b"DescendantFonts")
        && let Some(arr) = resolve_array(doc, desc_fonts)
    {
        for df in arr {
            if let Some(df_dict) = resolve_dict(doc, df)
                && let Ok(fd) = df_dict.get(b"FontDescriptor")
                && font_descriptor_has_program(doc, fd)
            {
                return true;
            }
        }
    }

    false
}

fn mat_mul(m1: [f32; 6], m2: [f32; 6]) -> [f32; 6] {
    [
        m1[0] * m2[0] + m1[2] * m2[1],
        m1[1] * m2[0] + m1[3] * m2[1],
        m1[0] * m2[2] + m1[2] * m2[3],
        m1[1] * m2[2] + m1[3] * m2[3],
        m1[0] * m2[4] + m1[2] * m2[5] + m1[4],
        m1[1] * m2[4] + m1[3] * m2[5] + m1[5],
    ]
}

fn collect_image_draw_sizes_pt(doc: &Document, page_id: ObjectId) -> HashMap<String, (f32, f32)> {
    let mut drawn: HashMap<String, (f32, f32)> = HashMap::new();
    let content_bytes = crate::load::page_content(doc, page_id).unwrap_or_default();
    let Ok(content) = Content::decode(&content_bytes) else {
        return drawn;
    };

    let mut ctm: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut stack: Vec<[f32; 6]> = Vec::new();
    for op in &content.operations {
        match op.operator.as_str() {
            "q" => stack.push(ctm),
            "Q" => {
                if let Some(prev) = stack.pop() {
                    ctm = prev;
                }
            }
            "cm" => {
                if op.operands.len() == 6 {
                    let vals: Vec<f32> = op.operands.iter().filter_map(num_from_obj).collect();
                    if vals.len() == 6 {
                        ctm = mat_mul(ctm, [vals[0], vals[1], vals[2], vals[3], vals[4], vals[5]]);
                    }
                }
            }
            "Do" => {
                if let Some(Ok(name)) = op.operands.first().map(Object::as_name) {
                    let key = String::from_utf8_lossy(name).to_string();
                    let w_pt = ctm[0].hypot(ctm[1]).max(1.0);
                    let h_pt = ctm[2].hypot(ctm[3]).max(1.0);
                    drawn
                        .entry(key)
                        .and_modify(|(ew, eh)| {
                            *ew = ew.max(w_pt);
                            *eh = eh.max(h_pt);
                        })
                        .or_insert((w_pt, h_pt));
                }
            }
            _ => {}
        }
    }
    drawn
}

fn extract_xmp_value(xml: &str, key: &str) -> Option<String> {
    let open_tag = format!("<{key}>");
    let close_tag = format!("</{key}>");
    if let Some(start) = xml.find(&open_tag) {
        let rest = &xml[start + open_tag.len()..];
        if let Some(end) = rest.find(&close_tag) {
            let val = rest[..end].trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    for quote in ['"', '\''] {
        let attr = format!("{key}={quote}");
        if let Some(start) = xml.find(&attr) {
            let rest = &xml[start + attr.len()..];
            if let Some(end) = rest.find(quote) {
                let val = rest[..end].trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn has_valid_pdfa_output_intent(doc: &Document) -> bool {
    let Some(cat) = catalog_dict(doc) else {
        return false;
    };
    let Ok(oi_obj) = cat.get(b"OutputIntents") else {
        return false;
    };
    let Some(arr) = resolve_array(doc, oi_obj) else {
        return false;
    };
    arr.iter().any(|item| {
        let Some(d) = resolve_dict(doc, item) else {
            return false;
        };
        let is_pdfa = d
            .get(b"S")
            .ok()
            .and_then(|o| resolve_obj(doc, o))
            .and_then(|o| o.as_name().ok())
            .is_some_and(|n| n == b"GTS_PDFA1");
        let has_profile = d
            .get(b"DestOutputProfile")
            .ok()
            .and_then(|o| resolve_obj(doc, o))
            .is_some_and(|o| matches!(o, Object::Stream(_)));
        is_pdfa && has_profile
    })
}

fn is_device_colorspace(doc: &Document, obj: &Object) -> bool {
    let Some(resolved) = resolve_obj(doc, obj) else {
        return false;
    };
    match resolved {
        Object::Name(n) => matches!(n.as_slice(), b"DeviceRGB" | b"DeviceCMYK" | b"DeviceGray"),
        Object::Array(arr) => arr
            .first()
            .and_then(|f| resolve_obj(doc, f))
            .and_then(|o| o.as_name().ok())
            .is_some_and(|n| matches!(n, b"DeviceRGB" | b"DeviceCMYK" | b"DeviceGray")),
        _ => false,
    }
}

fn stream_uses_lzw(dict: &Dictionary) -> bool {
    match dict.get(b"Filter") {
        Ok(Object::Name(n)) => matches!(n.as_slice(), b"LZWDecode" | b"LZW"),
        Ok(Object::Array(arr)) => arr.iter().any(|item| {
            item.as_name()
                .is_ok_and(|n| matches!(n, b"LZWDecode" | b"LZW"))
        }),
        _ => false,
    }
}

fn validate_pdfa_doc(doc: &Document, level: PdfALevel) -> PdfAReport {
    let pdf_version = doc.version.clone();
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    if doc.is_encrypted() {
        errors.push(PdfAIssue {
            code: "PDFA-ENC-001".to_string(),
            severity: PdfASeverity::Error,
            clause: "ISO 19005-1 6.1.4".to_string(),
            message: "Encryption is forbidden in PDF/A documents.".to_string(),
        });
    }

    let mut embedded_set = BTreeSet::new();
    let mut unembedded_set = BTreeSet::new();
    let mut uses_device_color = false;
    let mut has_transparency = false;

    for (_page_num, page_id) in doc.get_pages() {
        if let Ok(fonts) = doc.get_page_fonts(page_id) {
            for (res_name, font_dict) in fonts {
                let base_font = font_dict
                    .get(b"BaseFont")
                    .ok()
                    .and_then(|o| o.as_name().ok())
                    .map(|n| String::from_utf8_lossy(n).to_string())
                    .unwrap_or_else(|| String::from_utf8_lossy(&res_name).to_string());
                if is_font_embedded(doc, font_dict) {
                    embedded_set.insert(base_font);
                } else {
                    unembedded_set.insert(base_font);
                }
            }
        }

        if let Ok(bytes) = crate::load::page_content(doc, page_id)
            && let Ok(content) = Content::decode(&bytes)
        {
            for op in &content.operations {
                if matches!(op.operator.as_str(), "rg" | "RG" | "k" | "K" | "g" | "G") {
                    uses_device_color = true;
                }
            }
        }

        if let Ok((res_opt, res_ids)) = doc.get_page_resources(page_id) {
            let mut res_dicts: Vec<&Dictionary> = Vec::new();
            if let Some(d) = res_opt {
                res_dicts.push(d);
            }
            for rid in res_ids {
                if let Ok(d) = doc.get_object(rid).and_then(Object::as_dict) {
                    res_dicts.push(d);
                }
            }
            for res_dict in res_dicts {
                if let Ok(cs_entry) = res_dict.get(b"ColorSpace")
                    && let Some(cs_dict) = resolve_dict(doc, cs_entry)
                    && cs_dict.iter().any(|(_, v)| is_device_colorspace(doc, v))
                {
                    uses_device_color = true;
                }
                if let Ok(xobj_entry) = res_dict.get(b"XObject")
                    && let Some(xdict) = resolve_dict(doc, xobj_entry)
                {
                    for (_, v) in xdict.iter() {
                        if let Some(stream) = resolve_obj(doc, v).and_then(|o| o.as_stream().ok()) {
                            if let Ok(cs) = stream.dict.get(b"ColorSpace")
                                && is_device_colorspace(doc, cs)
                            {
                                uses_device_color = true;
                            }
                            if let Ok(smask) = stream.dict.get(b"SMask")
                                && resolve_obj(doc, smask)
                                    .and_then(|o| o.as_name().ok())
                                    .is_none_or(|n| n != b"None")
                            {
                                has_transparency = true;
                            }
                        }
                    }
                }
                if let Ok(gs_entry) = res_dict.get(b"ExtGState")
                    && let Some(gs_dict) = resolve_dict(doc, gs_entry)
                {
                    for (_, v) in gs_dict.iter() {
                        if let Some(d) = resolve_dict(doc, v) {
                            if let Ok(smask) = d.get(b"SMask")
                                && resolve_obj(doc, smask)
                                    .and_then(|o| o.as_name().ok())
                                    .is_none_or(|n| n != b"None")
                            {
                                has_transparency = true;
                            }
                            for key in [b"ca".as_slice(), b"CA".as_slice()] {
                                if let Ok(val) = d.get(key)
                                    && let Some(alpha) = num_from_obj(val)
                                    && alpha < 0.999
                                {
                                    has_transparency = true;
                                }
                            }
                            if let Ok(bm) = d.get(b"BM")
                                && let Some(name) =
                                    resolve_obj(doc, bm).and_then(|o| o.as_name().ok())
                                && !matches!(name, b"Normal" | b"Compatible")
                            {
                                has_transparency = true;
                            }
                        }
                    }
                }
            }
        }
    }

    let embedded_fonts: Vec<String> = embedded_set.into_iter().collect();
    let unembedded_fonts: Vec<String> = unembedded_set.into_iter().collect();
    if !unembedded_fonts.is_empty() {
        errors.push(PdfAIssue {
            code: "PDFA-FONT-001".to_string(),
            severity: PdfASeverity::Error,
            clause: "ISO 19005-1 6.3.5".to_string(),
            message: format!(
                "{} unembedded font(s): {}",
                unembedded_fonts.len(),
                unembedded_fonts.join(", ")
            ),
        });
    }

    let mut has_xmp_metadata = false;
    let mut declared_part = None;
    let mut declared_conformance = None;
    if let Some(cat) = catalog_dict(doc)
        && let Ok(meta_obj) = cat.get(b"Metadata")
        && let Some(stream) = resolve_obj(doc, meta_obj).and_then(|o| o.as_stream().ok())
    {
        has_xmp_metadata = true;
        let bytes = stream
            .decompressed_content_with_limit(crate::load::MAX_DECOMPRESSED_STREAM_BYTES)
            .unwrap_or_default();
        let xml = String::from_utf8_lossy(&bytes);
        declared_part = extract_xmp_value(&xml, "pdfaid:part");
        declared_conformance = extract_xmp_value(&xml, "pdfaid:conformance");
    }

    if !has_xmp_metadata {
        errors.push(PdfAIssue {
            code: "PDFA-XMP-001".to_string(),
            severity: PdfASeverity::Error,
            clause: "ISO 19005-1 6.7.2".to_string(),
            message: "Missing XMP /Metadata stream on document catalog.".to_string(),
        });
    } else {
        let expected_part = level.part_number().to_string();
        let part_ok = declared_part.as_deref() == Some(expected_part.as_str());
        let conf_ok = declared_conformance
            .as_deref()
            .is_some_and(|c| matches!(c.to_ascii_uppercase().as_str(), "A" | "B" | "U"));
        if !part_ok || !conf_ok {
            errors.push(PdfAIssue {
                code: "PDFA-XMP-002".to_string(),
                severity: PdfASeverity::Error,
                clause: "ISO 19005-1 6.7.11".to_string(),
                message: format!(
                    "XMP metadata must declare pdfaid:part={expected_part} and valid pdfaid:conformance (found part={}, conformance={}).",
                    declared_part.as_deref().unwrap_or("none"),
                    declared_conformance.as_deref().unwrap_or("none")
                ),
            });
        }
    }

    let has_output_intent = has_valid_pdfa_output_intent(doc);
    if uses_device_color && !has_output_intent {
        errors.push(PdfAIssue {
            code: "PDFA-COLOR-001".to_string(),
            severity: PdfASeverity::Error,
            clause: "ISO 19005-1 6.2.3".to_string(),
            message: "Device-dependent color spaces used without a GTS_PDFA1 OutputIntent and ICC /DestOutputProfile.".to_string(),
        });
    }

    let mut has_js = false;
    let mut has_forbidden_action = false;
    let mut has_aa = false;
    let mut has_lzw = false;
    let mut has_embedded_files = false;

    for obj in doc.objects.values() {
        let dict = match obj {
            Object::Dictionary(d) => d,
            Object::Stream(s) => {
                if stream_uses_lzw(&s.dict) {
                    has_lzw = true;
                }
                &s.dict
            }
            _ => continue,
        };
        if dict.has(b"JavaScript")
            || dict.has(b"JS")
            || dict
                .get(b"Names")
                .ok()
                .and_then(|o| resolve_dict(doc, o))
                .is_some_and(|nd| nd.has(b"JavaScript"))
        {
            has_js = true;
        }
        if dict.has(b"AA") {
            has_aa = true;
        }
        if dict.has(b"EmbeddedFiles")
            || dict
                .get(b"Names")
                .ok()
                .and_then(|o| resolve_dict(doc, o))
                .is_some_and(|nd| nd.has(b"EmbeddedFiles"))
            || dict.has(b"EF")
        {
            has_embedded_files = true;
        }
        if let Ok(subtype) = dict.get(b"S").and_then(|o| o.as_name())
            && matches!(subtype, b"Launch" | b"Sound" | b"Movie" | b"RichMedia")
        {
            has_forbidden_action = true;
        }
        if let Ok(annot_sub) = dict.get(b"Subtype").and_then(|o| o.as_name())
            && matches!(annot_sub, b"Sound" | b"Movie" | b"RichMedia")
        {
            has_forbidden_action = true;
        }
    }

    if has_js {
        errors.push(PdfAIssue {
            code: "PDFA-ACT-001".to_string(),
            severity: PdfASeverity::Error,
            clause: "ISO 19005-1 6.6.1".to_string(),
            message: "JavaScript (/JavaScript or /JS) is forbidden in PDF/A.".to_string(),
        });
    }
    if has_forbidden_action {
        errors.push(PdfAIssue {
            code: "PDFA-ACT-002".to_string(),
            severity: PdfASeverity::Error,
            clause: "ISO 19005-1 6.6.1".to_string(),
            message: "Launch or multimedia actions/annotations (/Launch, /Sound, /Movie, /RichMedia) are forbidden in PDF/A.".to_string(),
        });
    }
    if has_aa {
        errors.push(PdfAIssue {
            code: "PDFA-ACT-003".to_string(),
            severity: PdfASeverity::Error,
            clause: "ISO 19005-1 6.6.2".to_string(),
            message: "Additional actions (/AA) are forbidden in PDF/A.".to_string(),
        });
    }
    if has_lzw {
        errors.push(PdfAIssue {
            code: "PDFA-FILT-001".to_string(),
            severity: PdfASeverity::Error,
            clause: "ISO 19005-1 6.1.10".to_string(),
            message: "LZWDecode compression filter is forbidden in PDF/A.".to_string(),
        });
    }
    if has_embedded_files {
        match level {
            PdfALevel::PdfA1b => errors.push(PdfAIssue {
                code: "PDFA-EMB-001".to_string(),
                severity: PdfASeverity::Error,
                clause: "ISO 19005-1 6.1.11".to_string(),
                message: "Embedded file attachments (/EmbeddedFiles) are forbidden in PDF/A-1b."
                    .to_string(),
            }),
            PdfALevel::PdfA2b => warnings.push(PdfAIssue {
                code: "PDFA-EMB-001".to_string(),
                severity: PdfASeverity::Warning,
                clause: "ISO 19005-2 6.8".to_string(),
                message: "Embedded files in PDF/A-2b must themselves be PDF/A compliant."
                    .to_string(),
            }),
            PdfALevel::PdfA3b => {}
        }
    }
    if has_transparency && level == PdfALevel::PdfA1b {
        errors.push(PdfAIssue {
            code: "PDFA-TRANS-001".to_string(),
            severity: PdfASeverity::Error,
            clause: "ISO 19005-1 6.4".to_string(),
            message: "Transparency (SMask, alpha < 1.0, or non-Normal blend mode) is forbidden in PDF/A-1b."
                .to_string(),
        });
    }

    let compliant = errors.is_empty();
    PdfAReport {
        level,
        compliant,
        pdf_version,
        declared_part,
        declared_conformance,
        has_xmp_metadata,
        has_output_intent,
        embedded_fonts,
        unembedded_fonts,
        errors,
        warnings,
    }
}

/// Validate a PDF document against core ISO 19005 PDF/A-1b, PDF/A-2b, or PDF/A-3b rules.
pub fn validate_pdfa(path: &Path, level: PdfALevel) -> Result<PdfAReport> {
    let doc = crate::load::document_raw(path)?;
    Ok(validate_pdfa_doc(&doc, level))
}

fn xml_escape_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Convert/prepare a PDF toward ISO 19005 PDF/A-1b, PDF/A-2b, or PDF/A-3b compliance.
///
/// Strips forbidden active/script/transfer entries (and `/EmbeddedFiles` for PDF/A-1b),
/// re-encodes LZW streams to FlateDecode, normalizes PDF version, writes `pdfaid` XMP metadata,
/// and optionally attaches a real caller-supplied ICC profile as a `GTS_PDFA1` OutputIntent.
/// Re-runs [`validate_pdfa`] rules on the result so any remaining blockers (such as unembedded
/// fonts or missing ICC profile) are reported honestly.
pub fn convert_to_pdfa(
    input: &Path,
    level: PdfALevel,
    icc_profile_bytes: Option<&[u8]>,
    output_condition: Option<&str>,
    output: &Path,
) -> Result<PdfAConversionReport> {
    convert_to_pdfa_with_fonts(
        input,
        level,
        icc_profile_bytes,
        output_condition,
        false,
        output,
    )
}

/// Same as [`convert_to_pdfa`], optionally replacing unembedded Latin Standard-14 fonts
/// (`Helvetica*`, `Times*`, `Courier*`) with embedded TrueType equivalents installed locally.
pub fn convert_to_pdfa_with_fonts(
    input: &Path,
    level: PdfALevel,
    icc_profile_bytes: Option<&[u8]>,
    output_condition: Option<&str>,
    embed_standard14_fonts: bool,
    output: &Path,
) -> Result<PdfAConversionReport> {
    let mut doc = crate::load::document_raw(input)?;
    if doc.is_encrypted() {
        return Err(PdfError::InvalidInput(
            "Cannot convert an encrypted PDF to PDF/A; unlock it first.".into(),
        ));
    }

    let mut actions = Vec::new();

    let target_version = match level {
        PdfALevel::PdfA1b => "1.4",
        PdfALevel::PdfA2b | PdfALevel::PdfA3b => "1.7",
    };
    if doc.version != target_version {
        actions.push(format!(
            "Updated PDF header version from {} to {target_version}",
            doc.version
        ));
        doc.version = target_version.to_string();
    }

    let info_title = doc
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|o| resolve_dict(&doc, o))
        .and_then(|d| d.get(b"Title").ok())
        .and_then(|o| match o {
            Object::String(b, _) => Some(decode_pdf_string(b)),
            _ => None,
        })
        .unwrap_or_default();

    let mut lzw_reencoded = 0usize;
    let mut stripped_js = 0usize;
    let mut stripped_aa = 0usize;
    let mut stripped_tr = 0usize;
    let mut stripped_emb = 0usize;

    let obj_ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
    for id in obj_ids {
        let should_reencode = doc
            .get_object(id)
            .ok()
            .and_then(|o| o.as_stream().ok())
            .is_some_and(|s| stream_uses_lzw(&s.dict));
        if should_reencode
            && let Ok(Object::Stream(stream)) = doc.get_object_mut(id)
            && let Ok(raw) =
                stream.decompressed_content_with_limit(crate::load::MAX_DECOMPRESSED_STREAM_BYTES)
        {
            let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
            if enc.write_all(&raw).is_ok()
                && let Ok(flated) = enc.finish()
            {
                stream.content = flated;
                stream
                    .dict
                    .set("Filter", Object::Name(b"FlateDecode".to_vec()));
                stream.dict.remove(b"DecodeParms");
                stream.dict.remove(b"DP");
                stream.dict.set("Length", stream.content.len() as i64);
                lzw_reencoded += 1;
            }
        }

        let dict = match doc.get_object_mut(id) {
            Ok(Object::Dictionary(d)) => d,
            Ok(Object::Stream(s)) => &mut s.dict,
            _ => continue,
        };
        if dict.remove(b"JavaScript").is_some() {
            stripped_js += 1;
        }
        if dict.remove(b"JS").is_some() {
            stripped_js += 1;
        }
        if dict.remove(b"AA").is_some() {
            stripped_aa += 1;
        }
        if dict.remove(b"TR").is_some() {
            stripped_tr += 1;
        }
        if dict.remove(b"TR2").is_some() {
            stripped_tr += 1;
        }
        if level == PdfALevel::PdfA1b {
            if dict.remove(b"EmbeddedFiles").is_some() {
                stripped_emb += 1;
            }
            if dict.remove(b"AF").is_some() {
                stripped_emb += 1;
            }
            if dict.remove(b"Collection").is_some() {
                stripped_emb += 1;
            }
            if dict.remove(b"EF").is_some() {
                stripped_emb += 1;
            }
        }
        if let Ok(Object::Dictionary(names)) = dict.get_mut(b"Names") {
            if names.remove(b"JavaScript").is_some() {
                stripped_js += 1;
            }
            if level == PdfALevel::PdfA1b && names.remove(b"EmbeddedFiles").is_some() {
                stripped_emb += 1;
            }
        }
        if let Ok(Object::Dictionary(oa)) = dict.get_mut(b"OpenAction")
            && oa
                .get(b"S")
                .ok()
                .and_then(|o| o.as_name().ok())
                .is_some_and(|n| {
                    matches!(
                        n,
                        b"JavaScript" | b"Launch" | b"Sound" | b"Movie" | b"RichMedia"
                    )
                })
        {
            dict.remove(b"OpenAction");
            stripped_js += 1;
        }
    }

    if lzw_reencoded > 0 {
        actions.push(format!(
            "Re-encoded {lzw_reencoded} LZW stream(s) to FlateDecode"
        ));
    }
    if stripped_js > 0 {
        actions.push(format!(
            "Removed {stripped_js} JavaScript/forbidden action entr(ies)"
        ));
    }
    if stripped_aa > 0 {
        actions.push(format!(
            "Removed {stripped_aa} additional-action (/AA) entr(ies)"
        ));
    }
    if stripped_tr > 0 {
        actions.push(format!(
            "Removed {stripped_tr} transfer function (/TR, /TR2) entr(ies)"
        ));
    }
    if stripped_emb > 0 {
        actions.push(format!(
            "Removed {stripped_emb} embedded file entr(ies) for PDF/A-1b"
        ));
    }

    if embed_standard14_fonts {
        let mut stream_cache = HashMap::new();
        let mut embedded_count = 0usize;
        let candidates: Vec<(ObjectId, String)> = doc
            .objects
            .iter()
            .filter_map(|(id, obj)| {
                let Object::Dictionary(d) = obj else {
                    return None;
                };
                if d.get(b"Type").ok().and_then(|o| o.as_name().ok()) != Some(b"Font") {
                    return None;
                }
                if d.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) != Some(b"Type1") {
                    return None;
                }
                if d.has(b"FontDescriptor") {
                    return None;
                }
                let base = d
                    .get(b"BaseFont")
                    .ok()
                    .and_then(|o| o.as_name().ok())
                    .map(|n| String::from_utf8_lossy(n).into_owned())?;
                Some((*id, base))
            })
            .collect();
        for (font_id, base_name) in candidates {
            if let Some(replacement) = crate::fonts::embed_standard14_replacement_dict(
                &mut doc,
                &base_name,
                &mut stream_cache,
            ) {
                doc.objects.insert(font_id, Object::Dictionary(replacement));
                actions.push(format!(
                    "Embedded replacement TrueType font for {base_name}"
                ));
                embedded_count += 1;
            }
        }
        if embedded_count == 0 {
            // Leave unembedded fonts untouched; re-validation below reports them honestly.
        }
    }

    let part = level.part_number();
    let title_xml = if info_title.trim().is_empty() {
        String::new()
    } else {
        format!(
            "\n      <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>",
            xml_escape_text(info_title.trim())
        )
    };
    let xmp = format!(
        r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description rdf:about="" xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/" xmlns:pdf="http://ns.adobe.com/pdf/1.3/" xmlns:dc="http://purl.org/dc/elements/1.1/">
      <pdfaid:part>{part}</pdfaid:part>
      <pdfaid:conformance>B</pdfaid:conformance>
      <pdf:Producer>Paperbat</pdf:Producer>{title_xml}
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#
    );
    let meta_id = doc.add_object(Stream::new(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        xmp.into_bytes(),
    ));
    let root_id = doc
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(|_| PdfError::InvalidInput("Missing catalog Root object".into()))?;
    if let Ok(cat) = doc.get_object_mut(root_id).and_then(Object::as_dict_mut) {
        cat.set("Metadata", Object::Reference(meta_id));
    }
    actions.push(format!("Wrote PDF/A-{part}B XMP metadata stream"));

    if let Some(icc) = icc_profile_bytes.filter(|b| !b.is_empty()) {
        let cond = output_condition
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("sRGB IEC61966-2.1");
        let icc_id = doc.add_object(Stream::new(dictionary! { "N" => 3 }, icc.to_vec()));
        let oi = dictionary! {
            "Type" => "OutputIntent",
            "S" => "GTS_PDFA1",
            "OutputConditionIdentifier" => Object::string_literal(cond),
            "DestOutputProfile" => icc_id,
        };
        if let Ok(cat) = doc.get_object_mut(root_id).and_then(Object::as_dict_mut) {
            cat.set("OutputIntents", Object::Array(vec![Object::Dictionary(oi)]));
        }
        actions.push(format!("Attached GTS_PDFA1 OutputIntent ({cond})"));
    }

    let report = validate_pdfa_doc(&doc, level);
    crate::save_doc_atomic(&mut doc, output)?;

    Ok(PdfAConversionReport {
        level,
        pdf_version: report.pdf_version,
        actions_taken: actions,
        compliant: report.compliant,
        remaining_errors: report.errors,
        warnings: report.warnings,
    })
}

/// Run an Acrobat-style print & archival preflight audit checking font embedding, image resolution,
/// document metadata, encryption, and page size consistency, returning a 0-100 quality score.
pub fn preflight_audit(path: &Path) -> Result<PreflightReport> {
    preflight_audit_with_profile(path, PreflightProfile::Standard)
}

/// Run a configurable print or PDF/A archival preflight audit using `profile`.
pub fn preflight_audit_with_profile(
    path: &Path,
    profile: PreflightProfile,
) -> Result<PreflightReport> {
    let file_size_bytes = std::fs::metadata(path)?.len();
    let doc = crate::load::document_raw(path)?;
    let pdf_version = doc.version.clone();
    let encrypted = doc.is_encrypted();
    let pages = doc.get_pages();
    let page_count = pages.len() as u32;
    let min_dpi = profile.min_image_dpi();

    let has_info = doc
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|o| resolve_dict(&doc, o))
        .is_some_and(|d| !d.is_empty());
    let has_xmp = catalog_dict(&doc).is_some_and(|cat| cat.has(b"Metadata"));
    let has_metadata = has_info || has_xmp;

    let mut seen_fonts: BTreeSet<String> = BTreeSet::new();
    let mut unembedded_set: BTreeSet<String> = BTreeSet::new();
    let mut image_count: usize = 0;
    let mut low_res_images: Vec<String> = Vec::new();
    let mut page_sizes: BTreeSet<(i32, i32)> = BTreeSet::new();

    for (page_num, page_id) in &pages {
        let mb = page_box(&doc, *page_id);
        let pw = (mb[2] - mb[0]).abs().round() as i32;
        let ph = (mb[3] - mb[1]).abs().round() as i32;
        page_sizes.insert((pw, ph));

        if let Ok(fonts) = doc.get_page_fonts(*page_id) {
            for (res_name, font_dict) in fonts {
                let base_font = font_dict
                    .get(b"BaseFont")
                    .ok()
                    .and_then(|o| o.as_name().ok())
                    .map(|n| String::from_utf8_lossy(n).to_string())
                    .unwrap_or_else(|| String::from_utf8_lossy(&res_name).to_string());
                seen_fonts.insert(base_font.clone());
                if !is_font_embedded(&doc, font_dict) {
                    unembedded_set.insert(base_font);
                }
            }
        }

        let drawn_sizes = collect_image_draw_sizes_pt(&doc, *page_id);
        if let Ok((res_opt, res_ids)) = doc.get_page_resources(*page_id) {
            let mut res_dicts: Vec<&Dictionary> = Vec::new();
            if let Some(d) = res_opt {
                res_dicts.push(d);
            }
            for rid in res_ids {
                if let Ok(d) = doc.get_object(rid).and_then(Object::as_dict) {
                    res_dicts.push(d);
                }
            }
            for res_dict in res_dicts {
                let Ok(xobj_entry) = res_dict.get(b"XObject") else {
                    continue;
                };
                let Some(xdict) = resolve_dict(&doc, xobj_entry) else {
                    continue;
                };
                for (k, v) in xdict.iter() {
                    let Some(stream) = resolve_obj(&doc, v).and_then(|o| o.as_stream().ok()) else {
                        continue;
                    };
                    let is_img = stream
                        .dict
                        .get(b"Subtype")
                        .ok()
                        .and_then(|o| o.as_name().ok())
                        .is_some_and(|n| n == b"Image");
                    if !is_img {
                        continue;
                    }
                    image_count += 1;
                    let xname = String::from_utf8_lossy(k).to_string();
                    let px_w = stream
                        .dict
                        .get(b"Width")
                        .ok()
                        .and_then(|o| o.as_i64().ok())
                        .unwrap_or(0);
                    let px_h = stream
                        .dict
                        .get(b"Height")
                        .ok()
                        .and_then(|o| o.as_i64().ok())
                        .unwrap_or(0);

                    if let Some(&(w_pt, h_pt)) = drawn_sizes.get(&xname) {
                        let dpi_x = (px_w as f32) / (w_pt / 72.0).max(0.01);
                        let dpi_y = (px_h as f32) / (h_pt / 72.0).max(0.01);
                        let eff_dpi = dpi_x.min(dpi_y);
                        if eff_dpi < min_dpi {
                            low_res_images.push(format!(
                                "Page {page_num}: {xname} ({px_w}x{px_h} px, ~{:.0} DPI)",
                                eff_dpi
                            ));
                        }
                    } else if px_w < 300 || px_h < 300 {
                        low_res_images.push(format!("Page {page_num}: {xname} ({px_w}x{px_h} px)"));
                    }
                }
            }
        }
    }

    let unembedded_fonts: Vec<String> = unembedded_set.into_iter().collect();
    let mut issues: Vec<String> = Vec::new();
    let mut score: i32 = 100;

    if page_count == 0 {
        issues.push("Document has 0 pages.".to_string());
        score -= 50;
    }
    if encrypted {
        issues.push(
            "Document is encrypted; archival or automated print pipelines may reject it."
                .to_string(),
        );
        score -= 10;
    }
    if !has_metadata {
        issues.push("Missing document metadata (/Info dictionary or XMP /Metadata).".to_string());
        score -= 10;
    }
    if !unembedded_fonts.is_empty() {
        issues.push(format!(
            "{} unembedded font(s): {}",
            unembedded_fonts.len(),
            unembedded_fonts.join(", ")
        ));
        let penalty = (unembedded_fonts.len() as i32 * 5).min(25);
        score -= penalty;
    }
    if !low_res_images.is_empty() {
        issues.push(format!(
            "{} low-resolution image(s) below {:.0} DPI print threshold.",
            low_res_images.len(),
            min_dpi
        ));
        let penalty = (low_res_images.len() as i32 * 5).min(20);
        score -= penalty;
    }
    if page_sizes.len() > 1 {
        issues.push(format!(
            "Inconsistent page sizes across document ({} distinct dimensions).",
            page_sizes.len()
        ));
        score -= 5;
    }
    if let Some(level) = profile.pdfa_level() {
        let pdfa = validate_pdfa_doc(&doc, level);
        for err in &pdfa.errors {
            issues.push(format!("[{}] {}", err.code, err.message));
        }
        let penalty = (pdfa.errors.len() as i32 * 10).min(40);
        score -= penalty;
    }

    Ok(PreflightReport {
        pdf_version,
        page_count,
        file_size_bytes,
        encrypted,
        font_count: seen_fonts.len(),
        unembedded_fonts,
        image_count,
        low_res_images,
        has_metadata,
        issues,
        score: score.clamp(0, 100) as u8,
    })
}

/// Insert a clean A4 blank page after `after_page_1based` (or at the very beginning when `0`).
/// Returns the new total page count.
pub fn insert_blank_page(input: &Path, after_page_1based: u32, output: &Path) -> Result<u32> {
    let mut doc = crate::load::document(input)?;
    let source_pages = doc.get_pages();
    let total = source_pages.len() as u32;

    if after_page_1based > total {
        return Err(PdfError::PageOutOfRange {
            page: after_page_1based,
            total,
        });
    }

    let catalog_id = doc.trailer.get(b"Root")?.as_reference()?;
    let old_pages_root = doc
        .get_dictionary(catalog_id)
        .ok()
        .and_then(|d| d.get(b"Pages").ok())
        .and_then(|o| o.as_reference().ok());
    let old_page_ids: HashSet<ObjectId> = source_pages.values().copied().collect();
    let mut page_remap: HashMap<ObjectId, ObjectId> = HashMap::new();

    let pages_root_id = doc.new_object_id();
    let mut new_kids: Vec<Object> = Vec::with_capacity((total + 1) as usize);

    let blank_content_id = doc.add_object(Stream::new(dictionary! {}, Vec::new()));
    let blank_resources_id = doc.add_object(dictionary! {});
    let blank_page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_root_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => blank_resources_id,
        "Contents" => blank_content_id,
    });

    if after_page_1based == 0 {
        new_kids.push(Object::Reference(blank_page_id));
    }

    for (page_num, orig_id) in source_pages {
        let mut dict = standalone_page(&doc, orig_id)?;
        dict.set("Parent", pages_root_id);
        let cloned_id = doc.add_object(Object::Dictionary(dict));
        page_remap.insert(orig_id, cloned_id);
        new_kids.push(Object::Reference(cloned_id));

        if page_num == after_page_1based {
            new_kids.push(Object::Reference(blank_page_id));
        }
    }

    let new_count = new_kids.len() as u32;
    doc.objects.insert(
        pages_root_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Count" => new_count as i64,
            "Kids" => new_kids,
        }),
    );

    if let Ok(cat) = doc.get_object_mut(catalog_id).and_then(Object::as_dict_mut) {
        cat.set("Pages", pages_root_id);
    }

    crate::page::remap_and_drop_old_pages(
        &mut doc,
        old_pages_root,
        pages_root_id,
        &old_page_ids,
        &page_remap,
    );
    doc.prune_objects();
    doc.renumber_objects();
    doc.compress();

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(new_count)
}

/// Split a PDF into consecutive chunk files of `pages_per_chunk` pages each inside `output_dir`.
/// Returns the paths of all generated PDF chunks in order.
pub fn burst_pdf(input: &Path, pages_per_chunk: u32, output_dir: &Path) -> Result<Vec<PathBuf>> {
    if pages_per_chunk == 0 {
        return Err(PdfError::InvalidInput(
            "pages_per_chunk must be at least 1".into(),
        ));
    }

    let doc = crate::load::document(input)?;
    let total = doc.get_pages().len() as u32;
    if total == 0 {
        return Err(PdfError::InvalidInput("Input PDF has no pages".into()));
    }

    std::fs::create_dir_all(output_dir)?;
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "document".to_string());

    let mut outputs = Vec::new();
    let mut start = 1u32;
    let mut chunk_idx = 1u32;
    while start <= total {
        let end = (start + pages_per_chunk - 1).min(total);
        let spec = if start == end {
            format!("{start}")
        } else {
            format!("{start}-{end}")
        };
        let filename = if start == end {
            format!("{stem}_part_{chunk_idx:03}_p{start}.pdf")
        } else {
            format!("{stem}_part_{chunk_idx:03}_p{start}-{end}.pdf")
        };
        let out_path = output_dir.join(filename);
        split_pdf(input, &spec, &out_path)?;
        outputs.push(out_path);
        start = end + 1;
        chunk_idx += 1;
    }

    Ok(outputs)
}

fn sanitize_bookmark_filename(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(60));
    let mut last_sep = false;
    for ch in raw.chars() {
        if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            if !last_sep && !out.is_empty() {
                out.push('_');
                last_sep = true;
            }
            continue;
        }
        if ch.is_whitespace() || ch == '_' {
            if !last_sep && !out.is_empty() {
                out.push('_');
                last_sep = true;
            }
            continue;
        }
        out.push(ch);
        last_sep = false;
    }
    let trimmed = out.trim_matches(|c: char| c == '_' || c == '.' || c.is_whitespace());
    let mut truncated: String = trimmed.chars().take(60).collect();
    truncated = truncated
        .trim_end_matches(|c: char| c == '_' || c == '.' || c.is_whitespace())
        .to_string();
    if truncated.is_empty() {
        return "section".to_string();
    }
    let upper = truncated.to_ascii_uppercase();
    let is_reserved = matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if is_reserved {
        format!("{truncated}_section")
    } else {
        truncated
    }
}

/// Split a PDF into chapter/section files using its `/Outlines` bookmarks up to `max_depth`
/// (0 = top-level chapters only). Pages before the first bookmark are saved as `00_Front_Matter.pdf`
/// so no pages are dropped, and duplicate bookmarks targeting the same start page are collapsed.
pub fn split_pdf_by_bookmarks(
    input: &Path,
    max_depth: u32,
    output_dir: &Path,
) -> Result<Vec<BookmarkSplitFile>> {
    let doc = crate::load::document(input)?;
    let pages = doc.get_pages();
    let total = pages.len() as u32;
    if total == 0 {
        return Err(PdfError::InvalidInput("Input PDF has no pages".into()));
    }

    let raw_bookmarks = list_bookmarks_from_doc(&doc, total, &pages);
    let mut starts: Vec<(u32, u32, usize, String)> = raw_bookmarks
        .into_iter()
        .enumerate()
        .filter_map(|(idx, bm)| {
            if bm.depth > max_depth {
                return None;
            }
            let p = bm.page_number?;
            if p == 0 || p > total {
                return None;
            }
            Some((p, bm.depth, idx, bm.title))
        })
        .collect();

    if starts.is_empty() {
        return Err(PdfError::InvalidInput(
            "This PDF has no bookmarks with page destinations at the selected depth.".into(),
        ));
    }

    starts.sort_by_key(|(page, depth, idx, _)| (*page, *depth, *idx));
    let mut deduped: Vec<(u32, String)> = Vec::new();
    for (page, _, _, title) in starts {
        if deduped.last().is_some_and(|(prev_p, _)| *prev_p == page) {
            continue;
        }
        deduped.push((page, title));
    }

    std::fs::create_dir_all(output_dir)?;

    let mut segments: Vec<(u32, u32, u32, String)> = Vec::new();
    if let Some((first_page, _)) = deduped.first()
        && *first_page > 1
    {
        segments.push((0, 1, first_page - 1, "Front Matter".to_string()));
    }
    for (idx, (start, title)) in deduped.iter().enumerate() {
        let end = deduped
            .get(idx + 1)
            .map(|(next_start, _)| next_start.saturating_sub(1))
            .unwrap_or(total);
        if *start <= end {
            segments.push(((idx + 1) as u32, *start, end, title.clone()));
        }
    }

    let pad_width = if segments.len() >= 100 { 3 } else { 2 };
    let mut outputs = Vec::with_capacity(segments.len());
    for (num, start_page, end_page, title) in segments {
        let spec = if start_page == end_page {
            format!("{start_page}")
        } else {
            format!("{start_page}-{end_page}")
        };
        let safe = sanitize_bookmark_filename(&title);
        let filename = format!("{num:0pad_width$}_{safe}.pdf");
        let out_path = output_dir.join(filename);
        split_pdf(input, &spec, &out_path)?;
        outputs.push(BookmarkSplitFile {
            title,
            start_page,
            end_page,
            path: out_path,
        });
    }

    Ok(outputs)
}

fn zlib_compress(data: &[u8]) -> Result<Vec<u8>> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(data)?;
    Ok(enc.finish()?)
}

fn open_image_upright(path: &Path) -> Result<DynamicImage> {
    let mut decoder = ImageReader::open(path)?
        .with_guessed_format()?
        .into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    Ok(img)
}

/// Insert any PNG, JPEG, or WebP image onto a PDF page at normalized top-left coordinates.
/// Automatically embeds an alpha `/SMask` soft-mask stream when the image contains transparent pixels.
pub fn insert_image_on_page(
    input: &Path,
    page_1based: u32,
    image_path: &Path,
    rect: NormalizedRect,
    output: &Path,
) -> Result<()> {
    let mut doc = crate::load::document(input)?;
    let pages = doc.get_pages();
    let total = pages.len() as u32;
    let Some(&page_id) = pages.get(&page_1based) else {
        return Err(PdfError::PageOutOfRange {
            page: page_1based,
            total,
        });
    };

    let dyn_img = open_image_upright(image_path)?;
    let rgba = dyn_img.to_rgba8();
    let img_w = rgba.width();
    let img_h = rgba.height();
    if img_w == 0 || img_h == 0 {
        return Err(PdfError::InvalidInput("Image has zero dimensions".into()));
    }

    let has_transparency = dyn_img.color().has_alpha() && rgba.pixels().any(|px| px[3] < 255);

    let img_id = if has_transparency {
        let mut rgb_raw = Vec::with_capacity((img_w * img_h * 3) as usize);
        let mut alpha_raw = Vec::with_capacity((img_w * img_h) as usize);
        for px in rgba.pixels() {
            rgb_raw.extend_from_slice(&[px[0], px[1], px[2]]);
            alpha_raw.push(px[3]);
        }
        let rgb_compressed = zlib_compress(&rgb_raw)?;
        let alpha_compressed = zlib_compress(&alpha_raw)?;

        let smask_dict = dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => img_w as i64,
            "Height" => img_h as i64,
            "ColorSpace" => "DeviceGray",
            "BitsPerComponent" => 8,
            "Filter" => "FlateDecode",
        };
        let smask_id = doc.add_object(Stream::new(smask_dict, alpha_compressed));

        let img_dict = dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => img_w as i64,
            "Height" => img_h as i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
            "Filter" => "FlateDecode",
            "SMask" => smask_id,
        };
        doc.add_object(Stream::new(img_dict, rgb_compressed))
    } else {
        let rgb = dyn_img.to_rgb8();
        let mut jpeg_bytes = Vec::new();
        let mut enc = JpegEncoder::new_with_quality(&mut jpeg_bytes, 90);
        enc.encode(&rgb, img_w, img_h, ColorType::Rgb8.into())?;

        let img_dict = dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => img_w as i64,
            "Height" => img_h as i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
            "Filter" => "DCTDecode",
        };
        doc.add_object(Stream::new(img_dict, jpeg_bytes))
    };

    let img_name = format!("PBImg{}", img_id.0);
    let mut resources = crate::edit_in_place::page_resources(&doc, page_id);
    let mut xobjects = match resources.get(b"XObject").ok() {
        Some(Object::Reference(r)) => doc
            .get_object(*r)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .cloned()
            .unwrap_or_default(),
        Some(Object::Dictionary(d)) => d.clone(),
        _ => Dictionary::new(),
    };
    xobjects.set(img_name.as_bytes(), Object::Reference(img_id));
    resources.set("XObject", Object::Dictionary(xobjects));
    if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
        pd.set("Resources", Object::Dictionary(resources));
    }

    let (page_w, page_h) = displayed_size(&doc, page_id);

    let box_w = rect.width.clamp(0.005, 1.0) * page_w;
    let box_h = rect.height.clamp(0.005, 1.0) * page_h;
    let box_x = rect.x.clamp(0.0, 1.0) * page_w;
    let box_y = (page_h - rect.y.clamp(0.0, 1.0) * page_h - box_h).max(0.0);
    let scale = (box_w / img_w as f32).min(box_h / img_h as f32);
    let w_pt = (img_w as f32 * scale).max(1.0);
    let h_pt = (img_h as f32 * scale).max(1.0);
    let x_pt = box_x + (box_w - w_pt) * 0.5;
    let y_pt = box_y + (box_h - h_pt) * 0.5;

    let mut content = begin_overlay(&doc, page_id)?;
    content.operations.push(Operation::new(
        "cm",
        vec![
            w_pt.into(),
            0.into(),
            0.into(),
            h_pt.into(),
            x_pt.into(),
            y_pt.into(),
        ],
    ));
    content.operations.push(Operation::new(
        "Do",
        vec![Object::Name(img_name.into_bytes())],
    ));
    content.operations.push(Operation::new("Q", vec![]));

    doc.change_page_content(page_id, content.encode()?)?;
    crate::save_doc_atomic(&mut doc, output)?;
    Ok(())
}

/// Decode an image file and encode a bounded PNG preview for live placement overlays.
pub fn read_image_preview_png(path: &Path, max_dim: u32) -> Result<(Vec<u8>, u32, u32)> {
    let img = open_image_upright(path)?;
    let (orig_w, orig_h) = (img.width(), img.height());
    if orig_w == 0 || orig_h == 0 {
        return Err(PdfError::InvalidInput("Image has zero dimensions".into()));
    }
    let cap = max_dim.max(32);
    let preview = if orig_w > cap || orig_h > cap {
        img.thumbnail(cap, cap)
    } else {
        img
    };
    let mut png_bytes = Vec::new();
    preview.write_to(
        &mut std::io::Cursor::new(&mut png_bytes),
        image::ImageFormat::Png,
    )?;
    Ok((png_bytes, orig_w, orig_h))
}
