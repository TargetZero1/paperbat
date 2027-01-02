use crate::page::standalone_page;
use crate::{PdfError, Result};
use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static INSERT_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempCleanup(Vec<PathBuf>);

impl Drop for TempCleanup {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageTransform {
    /// 1-based page number from the source document
    pub source_page: u32,
    /// Additional rotation delta in degrees (multiple of 90: 0, 90, 180, 270)
    pub rotate_delta: i32,
}

/// Parse human page specifications like "1-3, 5, 8-10" into an ordered list of 1-based pages.
pub fn parse_page_ranges(spec: &str, total_pages: u32) -> Result<Vec<u32>> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(PdfError::InvalidInput("Page range cannot be empty".into()));
    }

    let mut result = Vec::new();
    for part in trimmed.split(',') {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        if let Some((start_s, end_s)) = token.split_once('-') {
            let start: u32 = start_s
                .trim()
                .parse()
                .map_err(|_| PdfError::InvalidInput(format!("Invalid page number: {start_s}")))?;
            let end: u32 = end_s
                .trim()
                .parse()
                .map_err(|_| PdfError::InvalidInput(format!("Invalid page number: {end_s}")))?;
            if start == 0 || end == 0 || start > total_pages || end > total_pages {
                return Err(PdfError::PageOutOfRange {
                    page: start.max(end),
                    total: total_pages,
                });
            }
            if start <= end {
                result.extend(start..=end);
            } else {
                result.extend((end..=start).rev());
            }
        } else {
            let page: u32 = token
                .parse()
                .map_err(|_| PdfError::InvalidInput(format!("Invalid page number: {token}")))?;
            if page == 0 || page > total_pages {
                return Err(PdfError::PageOutOfRange {
                    page,
                    total: total_pages,
                });
            }
            result.push(page);
        }
    }

    if result.is_empty() {
        return Err(PdfError::InvalidInput("No valid pages specified".into()));
    }
    Ok(result)
}

/// Merge multiple PDF files into a single PDF while renumbering all objects safely.
///
/// Document structure survives the merge, not just the pages:
///
/// - Outline trees from every input are spliced under one `/Outlines` root in
///   input order. Destination page references keep working because object ids
///   are renumbered per input before copying; integer (0-based) page
///   destinations in outline items, link annotations and named destinations
///   are shifted by the number of pages before their file.
/// - Named destinations (`/Dests` and the `/Names` -> `/Dests` name tree) are
///   merged into one catalog `/Dests` dictionary. A name already taken by an
///   earlier file is renamed with a `-2`, `-3`, ... suffix and references to
///   it from that file's outlines and link annotations are rewritten.
/// - `/AcroForm` dictionaries are merged: fields are concatenated,
///   `/NeedAppearances` is OR-ed, `/SigFlags` bits are OR-ed, `/DA` and `/Q`
///   come from the first file that sets them, and `/DR` resources are merged
///   per category (a colliding font resource backed by a different font is
///   renamed and the `/DA` strings of that file's fields follow). A field
///   whose fully-qualified name duplicates an earlier file's field is renamed
///   with a ` (2)`, ` (3)`, ... suffix so both fields stay independent.
///   `/XFA` is dropped when several forms merge, since it would describe
///   only one of them; a single form is carried over verbatim.
/// - The `/Info` dictionary, XMP `/Metadata` stream, `/PageMode` and `/Lang`
///   come from the first input. Without a first-file `/PageMode`, merged
///   outlines select `UseOutlines`.
pub fn merge_pdfs(inputs: &[PathBuf], output: &Path) -> Result<u32> {
    if inputs.is_empty() {
        return Err(PdfError::InvalidInput(
            "Provide at least one PDF file to merge".into(),
        ));
    }

    let mut documents_pages: Vec<(ObjectId, Object)> = Vec::new();
    let mut documents_objects: BTreeMap<ObjectId, Object> = BTreeMap::new();
    let mut merged = Document::with_version("1.5");
    // Reserved first so that no object of the inputs can take these ids.
    let pages_id = merged.new_object_id();
    let catalog_id = merged.new_object_id();
    let outlines_id = merged.new_object_id();
    let acroform_id = merged.new_object_id();
    let mut max_id = merged.max_id + 1;

    let mut structure = MergeStructure::default();
    let mut page_offset: i64 = 0;
    for (index, path) in inputs.iter().enumerate() {
        let mut doc = crate::load::document(path)?;
        doc.renumber_objects_with(max_id);
        max_id = doc.max_id + 1;

        let page_ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
        structure.absorb(&mut doc, index == 0, page_offset);
        page_offset += page_ids.len() as i64;

        for page_id in page_ids {
            let page = standalone_page(&doc, page_id)?;
            documents_pages.push((page_id, Object::Dictionary(page)));
        }
        documents_objects.extend(doc.objects);
    }

    // Insert all non-root objects first, skipping old Catalog / Pages nodes
    let mut kids = Vec::with_capacity(documents_pages.len());
    for (object_id, object) in documents_objects {
        match object.type_name().unwrap_or(b"") {
            b"Catalog" | b"Pages" => {}
            b"Page" => {}
            _ => {
                merged.objects.insert(object_id, object);
            }
        }
    }

    for (page_id, mut page_obj) in documents_pages {
        if let Ok(dict) = page_obj.as_dict_mut() {
            dict.set("Parent", pages_id);
        }
        merged.objects.insert(page_id, page_obj);
        kids.push(Object::Reference(page_id));
    }

    let page_count = kids.len() as u32;
    let pages_dict = dictionary! {
        "Type" => "Pages",
        "Count" => page_count as i64,
        "Kids" => kids,
    };
    merged
        .objects
        .insert(pages_id, Object::Dictionary(pages_dict));

    let mut catalog_dict = dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    };
    let has_outlines = structure.splice_outlines(&mut merged.objects, outlines_id);
    if let Some(outlines_root) = has_outlines {
        merged.objects.insert(outlines_id, outlines_root);
        catalog_dict.set("Outlines", outlines_id);
    }
    if let Some(acroform) = structure.acroform_dict() {
        merged
            .objects
            .insert(acroform_id, Object::Dictionary(acroform));
        catalog_dict.set("AcroForm", acroform_id);
    }
    if !structure.named_dests.is_empty() {
        let mut dests = Dictionary::new();
        for (name, value) in &structure.named_dests {
            dests.set(name.clone(), value.clone());
        }
        catalog_dict.set("Dests", Object::Dictionary(dests));
    }
    if let Some(metadata) = &structure.metadata {
        catalog_dict.set("Metadata", metadata.clone());
    }
    match &structure.page_mode {
        Some(page_mode) => catalog_dict.set("PageMode", page_mode.clone()),
        None if catalog_dict.has(b"Outlines") => {
            catalog_dict.set("PageMode", Object::Name(b"UseOutlines".to_vec()));
        }
        None => {}
    }
    if let Some(lang) = &structure.lang {
        catalog_dict.set("Lang", lang.clone());
    }
    merged
        .objects
        .insert(catalog_id, Object::Dictionary(catalog_dict));
    merged.trailer.set("Root", catalog_id);
    if let Some(info) = &structure.info {
        merged.trailer.set("Info", info.clone());
    }

    merged.max_id = merged.objects.keys().map(|(id, _)| *id).max().unwrap_or(1);
    merged.prune_objects();
    merged.renumber_objects();
    merged.compress();

    crate::save_doc_atomic(&mut merged, output)?;
    Ok(page_count)
}

/// One input's top-level outline chain, ready to splice under a shared root.
struct OutlineChain {
    top_ids: Vec<ObjectId>,
    /// Items a viewer shows with the tree as stored (collapsed subtrees
    /// count as their root item only); summed into the merged root `/Count`.
    visible_count: i64,
}

/// Document structure collected across the inputs of a merge, in input order.
#[derive(Default)]
struct MergeStructure {
    outline_chains: Vec<OutlineChain>,
    /// Merged named destinations under their final (collision-free) names.
    named_dests: Vec<(Vec<u8>, Object)>,
    dest_names: HashSet<String>,
    acroform_count: usize,
    first_acroform: Option<Dictionary>,
    fields: Vec<Object>,
    need_appearances: bool,
    sig_flags: i64,
    default_appearance: Option<Object>,
    quadding: Option<Object>,
    resources: Dictionary,
    /// `/BaseFont` behind each merged `/DR` `/Font` entry, so a later file
    /// reusing a resource name for the same font needs no rename.
    resource_font_bases: HashMap<Vec<u8>, Option<Vec<u8>>>,
    calculation_order: Vec<Object>,
    /// Fully-qualified field names already present from earlier inputs.
    field_names: HashSet<String>,
    info: Option<Object>,
    metadata: Option<Object>,
    page_mode: Option<Object>,
    lang: Option<Object>,
}

impl MergeStructure {
    /// Collect one renumbered input's structure, rewriting its destinations
    /// and duplicate names in place before its objects are copied over.
    /// `page_offset` is the number of pages earlier inputs contribute.
    fn absorb(&mut self, doc: &mut Document, is_first: bool, page_offset: i64) {
        let catalog = catalog_dict(doc).unwrap_or_default();
        if is_first {
            self.info = doc.trailer.get(b"Info").ok().cloned();
            self.metadata = catalog.get(b"Metadata").ok().cloned();
            self.page_mode = catalog.get(b"PageMode").ok().cloned();
            self.lang = catalog.get(b"Lang").ok().cloned();
        }

        // Named destinations first: the rename map they produce is needed to
        // rewrite references from this file's outlines and link annotations.
        // One visited set guards every indirect destination/action object of
        // this file against being shifted twice through shared references.
        let mut visited_dests: HashSet<ObjectId> = HashSet::new();
        let mut dest_renames: HashMap<String, String> = HashMap::new();
        for (name, mut value) in collect_named_dests(doc, &catalog) {
            let final_name = if self.dest_names.contains(&name) {
                let renamed = unique_name(&name, "-", &self.dest_names);
                dest_renames.insert(name, renamed.clone());
                renamed
            } else {
                name
            };
            adjust_dest(
                &mut value,
                &mut doc.objects,
                page_offset,
                &HashMap::new(),
                &mut visited_dests,
            );
            self.dest_names.insert(final_name.clone());
            self.named_dests.push((final_name.into_bytes(), value));
        }

        if let Some(chain) = outline_chain(doc, &catalog) {
            // One walk from the first top-level item reaches the whole tree
            // through /Next and /First links; starting again at later items
            // would shift their integer destinations more than once.
            if let Some(first_top) = chain.top_ids.first() {
                adjust_outline_subtree(
                    doc,
                    *first_top,
                    page_offset,
                    &dest_renames,
                    &mut visited_dests,
                );
            }
            self.outline_chains.push(chain);
        }
        adjust_link_annotations(doc, page_offset, &dest_renames, &mut visited_dests);

        if let Some(acroform) = catalog
            .get(b"AcroForm")
            .ok()
            .and_then(|obj| dict_of(doc, obj))
        {
            self.absorb_acroform(doc, acroform);
        }
    }

    fn absorb_acroform(&mut self, doc: &mut Document, acroform: Dictionary) {
        self.acroform_count += 1;
        if self.first_acroform.is_none() {
            self.first_acroform = Some(acroform.clone());
        }
        self.need_appearances |= acroform
            .get(b"NeedAppearances")
            .ok()
            .and_then(|o| o.as_bool().ok())
            .unwrap_or(false);
        self.sig_flags |= acroform
            .get(b"SigFlags")
            .ok()
            .and_then(|o| o.as_i64().ok())
            .unwrap_or(0);
        if self.quadding.is_none() {
            self.quadding = acroform.get(b"Q").ok().cloned();
        }
        if let Some(order) = acroform.get(b"CO").ok().and_then(|obj| array_of(doc, obj)) {
            self.calculation_order.extend(order);
        }

        let font_renames = self.merge_form_resources(doc, &acroform);
        if self.default_appearance.is_none()
            && let Some(mut da) = acroform.get(b"DA").ok().cloned()
        {
            rewrite_da_object(&mut da, &mut doc.objects, &font_renames);
            self.default_appearance = Some(da);
        }

        let mut fields = acroform
            .get(b"Fields")
            .ok()
            .and_then(|obj| array_of(doc, obj))
            .unwrap_or_default();
        let mut ctx = FieldRename {
            earlier_names: &self.field_names,
            own_names: collect_field_names(doc, &fields),
            renamed: HashMap::new(),
            font_renames: &font_renames,
            visited: HashSet::new(),
        };
        for field in &mut fields {
            ctx.process(field, &mut doc.objects, "", "");
        }
        self.field_names.extend(ctx.renamed.into_values());
        self.fields.extend(fields);
    }

    /// Merge one `/AcroForm` `/DR` into the shared resources, returning the
    /// font resource renames this file's `/DA` strings must follow.
    fn merge_form_resources(
        &mut self,
        doc: &Document,
        acroform: &Dictionary,
    ) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut font_renames = Vec::new();
        let Some(resources) = acroform.get(b"DR").ok().and_then(|obj| dict_of(doc, obj)) else {
            return font_renames;
        };
        for (category, value) in resources.iter() {
            if category == b"ProcSet" {
                self.merge_proc_set(doc, value);
                continue;
            }
            let Some(entries) = dict_of(doc, value) else {
                if !self.resources.has(category) {
                    self.resources.set(category.clone(), value.clone());
                }
                continue;
            };
            let mut merged_entries = self
                .resources
                .get(category)
                .ok()
                .and_then(|obj| obj.as_dict().ok())
                .cloned()
                .unwrap_or_default();
            for (name, entry) in entries.iter() {
                if !merged_entries.has(name) {
                    merged_entries.set(name.clone(), entry.clone());
                    if category == b"Font" {
                        self.resource_font_bases
                            .insert(name.clone(), base_font_of(doc, entry));
                    }
                } else if category == b"Font"
                    && self.resource_font_bases.get(name) != Some(&base_font_of(doc, entry))
                {
                    // Same resource name, different font: keep both, renamed,
                    // instead of silently restyling this file's fields.
                    let taken: HashSet<String> = merged_entries
                        .iter()
                        .map(|(key, _)| String::from_utf8_lossy(key).into_owned())
                        .collect();
                    let renamed =
                        unique_name(&String::from_utf8_lossy(name), "-", &taken).into_bytes();
                    merged_entries.set(renamed.clone(), entry.clone());
                    self.resource_font_bases
                        .insert(renamed.clone(), base_font_of(doc, entry));
                    font_renames.push((name.clone(), renamed));
                }
                // Any other collision keeps the earlier file's entry.
            }
            self.resources
                .set(category.clone(), Object::Dictionary(merged_entries));
        }
        font_renames
    }

    fn merge_proc_set(&mut self, doc: &Document, value: &Object) {
        let Some(names) = array_of(doc, value) else {
            return;
        };
        let mut merged = self
            .resources
            .get(b"ProcSet")
            .ok()
            .and_then(|obj| obj.as_array().ok())
            .cloned()
            .unwrap_or_default();
        for name in names {
            if !merged.contains(&name) {
                merged.push(name);
            }
        }
        self.resources.set("ProcSet", Object::Array(merged));
    }

    /// Link every collected outline chain under one root and return that
    /// root object, or `None` when no input had outlines.
    fn splice_outlines(
        &self,
        objects: &mut BTreeMap<ObjectId, Object>,
        root_id: ObjectId,
    ) -> Option<Object> {
        let first = self.outline_chains.first()?.top_ids.first().copied()?;
        let last = self.outline_chains.last()?.top_ids.last().copied()?;
        let visible_count: i64 = self
            .outline_chains
            .iter()
            .map(|chain| chain.visible_count)
            .sum();
        for (index, chain) in self.outline_chains.iter().enumerate() {
            for (position, top_id) in chain.top_ids.iter().enumerate() {
                let Some(dict) = objects
                    .get_mut(top_id)
                    .and_then(|obj| obj.as_dict_mut().ok())
                else {
                    continue;
                };
                dict.set("Parent", root_id);
                if position == 0 {
                    match index
                        .checked_sub(1)
                        .and_then(|prev| self.outline_chains[prev].top_ids.last())
                    {
                        Some(prev_last) => dict.set("Prev", *prev_last),
                        None => {
                            dict.remove(b"Prev");
                        }
                    }
                }
                if position + 1 == chain.top_ids.len() {
                    match self
                        .outline_chains
                        .get(index + 1)
                        .and_then(|next| next.top_ids.first())
                    {
                        Some(next_first) => dict.set("Next", *next_first),
                        None => {
                            dict.remove(b"Next");
                        }
                    }
                }
            }
        }
        Some(Object::Dictionary(dictionary! {
            "Type" => "Outlines",
            "First" => first,
            "Last" => last,
            "Count" => visible_count,
        }))
    }

    /// The merged `/AcroForm` dictionary, or `None` when no input had one.
    /// A single form is carried over verbatim (keeping e.g. `/XFA`); several
    /// forms combine as documented on [`merge_pdfs`].
    fn acroform_dict(&self) -> Option<Dictionary> {
        match self.acroform_count {
            0 => None,
            1 => self.first_acroform.clone(),
            _ => {
                let mut acroform = Dictionary::new();
                acroform.set("Fields", Object::Array(self.fields.clone()));
                if self.need_appearances {
                    acroform.set("NeedAppearances", true);
                }
                if self.sig_flags != 0 {
                    acroform.set("SigFlags", self.sig_flags);
                }
                if let Some(da) = &self.default_appearance {
                    acroform.set("DA", da.clone());
                }
                if let Some(q) = &self.quadding {
                    acroform.set("Q", q.clone());
                }
                if self.resources.iter().next().is_some() {
                    acroform.set("DR", Object::Dictionary(self.resources.clone()));
                }
                if !self.calculation_order.is_empty() {
                    acroform.set("CO", Object::Array(self.calculation_order.clone()));
                }
                Some(acroform)
            }
        }
    }
}

/// The catalog dictionary of a document, cloned.
fn catalog_dict(doc: &Document) -> Option<Dictionary> {
    let root_id = doc.trailer.get(b"Root").ok()?.as_reference().ok()?;
    doc.get_object(root_id).ok()?.as_dict().ok().cloned()
}

/// Resolve an object that may be an indirect reference to a cloned dictionary.
fn dict_of(doc: &Document, obj: &Object) -> Option<Dictionary> {
    match obj {
        Object::Reference(id) => doc.get_object(*id).ok()?.as_dict().ok().cloned(),
        Object::Dictionary(dict) => Some(dict.clone()),
        Object::Stream(stream) => Some(stream.dict.clone()),
        _ => None,
    }
}

/// Resolve an object that may be an indirect reference to a cloned array.
fn array_of(doc: &Document, obj: &Object) -> Option<Vec<Object>> {
    match obj {
        Object::Reference(id) => doc.get_object(*id).ok()?.as_array().ok().cloned(),
        Object::Array(array) => Some(array.clone()),
        _ => None,
    }
}

/// Decode a PDF text string (UTF-16 with BOM, otherwise bytes as-is).
fn decode_pdf_string(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// Re-encode `text` the way `original` was encoded (UTF-16 BOM or plain).
fn encode_like(original: &[u8], text: &str) -> Vec<u8> {
    if original.starts_with(&[0xFE, 0xFF]) {
        let mut bytes = vec![0xFE, 0xFF];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_be_bytes());
        }
        bytes
    } else if original.starts_with(&[0xFF, 0xFE]) {
        let mut bytes = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    } else {
        text.as_bytes().to_vec()
    }
}

/// First free `name`, `name{separator}2`, `name{separator}3`, ... variant.
fn unique_name(name: &str, separator: &str, taken: &HashSet<String>) -> String {
    let mut suffix = 2;
    loop {
        let candidate = format!("{name}{separator}{suffix}");
        if !taken.contains(&candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

/// Every named destination of a document: the legacy catalog `/Dests`
/// dictionary plus the `/Names` -> `/Dests` name tree (which wins on a
/// duplicate name, matching how readers resolve them).
fn collect_named_dests(doc: &Document, catalog: &Dictionary) -> Vec<(String, Object)> {
    let mut entries: Vec<(String, Object)> = Vec::new();
    let mut upsert = |name: String, value: Object| match entries
        .iter_mut()
        .find(|(existing, _)| *existing == name)
    {
        Some(slot) => slot.1 = value,
        None => entries.push((name, value)),
    };
    if let Some(dests) = catalog.get(b"Dests").ok().and_then(|obj| dict_of(doc, obj)) {
        for (name, value) in dests.iter() {
            upsert(String::from_utf8_lossy(name).into_owned(), value.clone());
        }
    }
    if let Some(names) = catalog.get(b"Names").ok().and_then(|obj| dict_of(doc, obj))
        && let Ok(tree) = names.get(b"Dests")
    {
        let mut visited = HashSet::new();
        walk_dest_name_tree(doc, tree, &mut visited, 0, &mut upsert);
    }
    entries
}

fn walk_dest_name_tree(
    doc: &Document,
    node: &Object,
    visited: &mut HashSet<ObjectId>,
    depth: u32,
    upsert: &mut impl FnMut(String, Object),
) {
    if depth > 32 {
        return;
    }
    if let Object::Reference(id) = node
        && !visited.insert(*id)
    {
        return;
    }
    let Some(dict) = dict_of(doc, node) else {
        return;
    };
    if let Some(pairs) = dict.get(b"Names").ok().and_then(|obj| array_of(doc, obj)) {
        for pair in pairs.as_chunks::<2>().0 {
            let name = match &pair[0] {
                Object::String(bytes, _) => decode_pdf_string(bytes),
                Object::Name(name) => String::from_utf8_lossy(name).into_owned(),
                _ => continue,
            };
            upsert(name, pair[1].clone());
        }
    }
    if let Some(kids) = dict.get(b"Kids").ok().and_then(|obj| array_of(doc, obj)) {
        for kid in &kids {
            walk_dest_name_tree(doc, kid, visited, depth + 1, upsert);
        }
    }
}

/// A document's top-level outline chain, following `/Next` links with cycle
/// protection. `None` when the document has no (readable) outlines.
fn outline_chain(doc: &Document, catalog: &Dictionary) -> Option<OutlineChain> {
    let outlines = catalog
        .get(b"Outlines")
        .ok()
        .and_then(|obj| dict_of(doc, obj))?;
    let mut current = outlines.get(b"First").ok()?.as_reference().ok()?;
    let mut top_ids = Vec::new();
    let mut visible_count: i64 = 0;
    let mut visited = HashSet::new();
    loop {
        if !visited.insert(current) {
            break;
        }
        let dict = doc.get_object(current).ok()?.as_dict().ok()?;
        // A positive /Count adds that many visible descendants; a negative
        // one means the subtree is collapsed to this item alone.
        let descendants = dict
            .get(b"Count")
            .ok()
            .and_then(|o| o.as_i64().ok())
            .unwrap_or(0)
            .max(0);
        visible_count += 1 + descendants;
        top_ids.push(current);
        match dict.get(b"Next").ok().and_then(|o| o.as_reference().ok()) {
            Some(next) => current = next,
            None => break,
        }
    }
    if top_ids.is_empty() {
        None
    } else {
        Some(OutlineChain {
            top_ids,
            visible_count,
        })
    }
}

/// Shift/rename the destinations of an outline item and its whole subtree.
fn adjust_outline_subtree(
    doc: &mut Document,
    first_id: ObjectId,
    page_offset: i64,
    dest_renames: &HashMap<String, String>,
    visited_dests: &mut HashSet<ObjectId>,
) {
    let mut item_ids = Vec::new();
    collect_outline_ids(doc, first_id, 0, &mut HashSet::new(), &mut item_ids);
    for item_id in item_ids {
        adjust_dict_object(doc, item_id, page_offset, dest_renames, visited_dests);
    }
}

fn collect_outline_ids(
    doc: &Document,
    first_id: ObjectId,
    depth: u32,
    visited: &mut HashSet<ObjectId>,
    out: &mut Vec<ObjectId>,
) {
    if depth > 64 {
        return;
    }
    let mut current = Some(first_id);
    while let Some(item_id) = current {
        if !visited.insert(item_id) {
            break;
        }
        let Some(dict) = doc
            .get_object(item_id)
            .ok()
            .and_then(|obj| obj.as_dict().ok())
        else {
            break;
        };
        out.push(item_id);
        if let Ok(child_id) = dict.get(b"First").and_then(Object::as_reference) {
            collect_outline_ids(doc, child_id, depth + 1, visited, out);
        }
        current = dict.get(b"Next").ok().and_then(|o| o.as_reference().ok());
    }
}

/// Shift/rename destinations of every link annotation in a document.
fn adjust_link_annotations(
    doc: &mut Document,
    page_offset: i64,
    dest_renames: &HashMap<String, String>,
    visited_dests: &mut HashSet<ObjectId>,
) {
    if page_offset == 0 && dest_renames.is_empty() {
        return;
    }
    let link_ids: Vec<ObjectId> = doc
        .objects
        .iter()
        .filter(|(_, obj)| {
            obj.as_dict().is_ok_and(|dict| {
                dict.get(b"Subtype")
                    .ok()
                    .and_then(|o| o.as_name().ok())
                    .is_some_and(|name| name == b"Link")
            })
        })
        .map(|(id, _)| *id)
        .collect();
    for link_id in link_ids {
        adjust_dict_object(doc, link_id, page_offset, dest_renames, visited_dests);
    }
}

/// Apply [`adjust_link_dict`] to one indirect dictionary object, taking it
/// out of the map first so indirect destinations can be edited through it.
fn adjust_dict_object(
    doc: &mut Document,
    object_id: ObjectId,
    page_offset: i64,
    dest_renames: &HashMap<String, String>,
    visited_dests: &mut HashSet<ObjectId>,
) {
    if page_offset == 0 && dest_renames.is_empty() {
        return;
    }
    if let Some(mut object) = doc.objects.remove(&object_id) {
        if let Ok(dict) = object.as_dict_mut() {
            adjust_link_dict(
                dict,
                &mut doc.objects,
                page_offset,
                dest_renames,
                visited_dests,
            );
        }
        doc.objects.insert(object_id, object);
    }
}

/// Shift/rename the `/Dest` and `/GoTo` action destination of a dictionary
/// (an outline item or a link annotation). Remote (`/GoToR`) and other
/// actions point outside this document and are left alone.
fn adjust_link_dict(
    dict: &mut Dictionary,
    objects: &mut BTreeMap<ObjectId, Object>,
    page_offset: i64,
    dest_renames: &HashMap<String, String>,
    visited_dests: &mut HashSet<ObjectId>,
) {
    if let Ok(dest) = dict.get_mut(b"Dest") {
        adjust_dest(dest, objects, page_offset, dest_renames, visited_dests);
    }
    if let Ok(action) = dict.get_mut(b"A") {
        adjust_action(action, objects, page_offset, dest_renames, visited_dests);
    }
}

fn adjust_action(
    action: &mut Object,
    objects: &mut BTreeMap<ObjectId, Object>,
    page_offset: i64,
    dest_renames: &HashMap<String, String>,
    visited_dests: &mut HashSet<ObjectId>,
) {
    match action {
        Object::Dictionary(dict) => {
            let is_goto = match dict.get(b"S").ok().and_then(|o| o.as_name().ok()) {
                Some(name) => name == b"GoTo",
                None => true,
            };
            if is_goto && let Ok(dest) = dict.get_mut(b"D") {
                adjust_dest(dest, objects, page_offset, dest_renames, visited_dests);
            }
            if let Ok(next) = dict.get_mut(b"Next") {
                adjust_action(next, objects, page_offset, dest_renames, visited_dests);
            }
        }
        Object::Array(actions) => {
            for action in actions {
                adjust_action(action, objects, page_offset, dest_renames, visited_dests);
            }
        }
        Object::Reference(id) => {
            let id = *id;
            if visited_dests.insert(id)
                && let Some(mut target) = objects.remove(&id)
            {
                adjust_action(
                    &mut target,
                    objects,
                    page_offset,
                    dest_renames,
                    visited_dests,
                );
                objects.insert(id, target);
            }
        }
        _ => {}
    }
}

/// Shift an integer page destination by `page_offset` and rewrite a named
/// destination through `dest_renames`. Page-reference destinations need no
/// change: renumbering already pointed them at the copied pages.
fn adjust_dest(
    dest: &mut Object,
    objects: &mut BTreeMap<ObjectId, Object>,
    page_offset: i64,
    dest_renames: &HashMap<String, String>,
    visited_dests: &mut HashSet<ObjectId>,
) {
    match dest {
        Object::Array(array) => {
            if let Some(Object::Integer(page)) = array.first_mut() {
                *page += page_offset;
            }
        }
        Object::Dictionary(dict) => {
            if let Ok(inner) = dict.get_mut(b"D") {
                adjust_dest(inner, objects, page_offset, dest_renames, visited_dests);
            }
        }
        Object::String(bytes, _) => {
            if let Some(renamed) = dest_renames.get(&decode_pdf_string(bytes)) {
                *bytes = encode_like(bytes, renamed);
            }
        }
        Object::Name(name) => {
            if let Some(renamed) = dest_renames.get(&String::from_utf8_lossy(name).into_owned()) {
                *name = renamed.clone().into_bytes();
            }
        }
        Object::Reference(id) => {
            let id = *id;
            if visited_dests.insert(id)
                && let Some(mut target) = objects.remove(&id)
            {
                adjust_dest(
                    &mut target,
                    objects,
                    page_offset,
                    dest_renames,
                    visited_dests,
                );
                objects.insert(id, target);
            }
        }
        _ => {}
    }
}

/// The `/BaseFont` name behind a `/DR` font entry, when it has one.
fn base_font_of(doc: &Document, entry: &Object) -> Option<Vec<u8>> {
    dict_of(doc, entry)?
        .get(b"BaseFont")
        .ok()?
        .as_name()
        .ok()
        .map(<[u8]>::to_vec)
}

/// Fully-qualified names of every named field in a field tree.
fn collect_field_names(doc: &Document, fields: &[Object]) -> HashSet<String> {
    fn walk(
        doc: &Document,
        field: &Object,
        parent: &str,
        visited: &mut HashSet<ObjectId>,
        out: &mut HashSet<String>,
    ) {
        if let Object::Reference(id) = field
            && !visited.insert(*id)
        {
            return;
        }
        let Some(dict) = dict_of(doc, field) else {
            return;
        };
        let partial = field_partial_name(&dict);
        let full = join_field_name(parent, &partial);
        if !partial.is_empty() {
            out.insert(full.clone());
        }
        if let Some(kids) = dict.get(b"Kids").ok().and_then(|obj| array_of(doc, obj)) {
            for kid in &kids {
                walk(doc, kid, &full, visited, out);
            }
        }
    }

    let mut names = HashSet::new();
    let mut visited = HashSet::new();
    for field in fields {
        walk(doc, field, "", &mut visited, &mut names);
    }
    names
}

fn field_partial_name(dict: &Dictionary) -> String {
    dict.get(b"T")
        .ok()
        .and_then(|obj| obj.as_str().ok())
        .map(decode_pdf_string)
        .unwrap_or_default()
}

fn join_field_name(parent: &str, partial: &str) -> String {
    if parent.is_empty() {
        partial.to_string()
    } else if partial.is_empty() {
        parent.to_string()
    } else {
        format!("{parent}.{partial}")
    }
}

/// Renames one input's fields whose fully-qualified name an earlier input
/// already used, and follows `/DR` font renames in `/DA` strings. Duplicate
/// names within the same input are one field with several widgets in PDF
/// semantics, so they are renamed together, never split.
struct FieldRename<'a> {
    earlier_names: &'a HashSet<String>,
    own_names: HashSet<String>,
    /// Original fully-qualified name -> final fully-qualified name.
    renamed: HashMap<String, String>,
    font_renames: &'a [(Vec<u8>, Vec<u8>)],
    visited: HashSet<ObjectId>,
}

impl FieldRename<'_> {
    fn process(
        &mut self,
        field: &mut Object,
        objects: &mut BTreeMap<ObjectId, Object>,
        parent_original: &str,
        parent_final: &str,
    ) {
        match field {
            Object::Reference(id) => {
                let id = *id;
                if self.visited.insert(id)
                    && let Some(mut target) = objects.remove(&id)
                {
                    self.process(&mut target, objects, parent_original, parent_final);
                    objects.insert(id, target);
                }
            }
            Object::Dictionary(dict) => {
                self.process_dict(dict, objects, parent_original, parent_final);
            }
            _ => {}
        }
    }

    fn process_dict(
        &mut self,
        dict: &mut Dictionary,
        objects: &mut BTreeMap<ObjectId, Object>,
        parent_original: &str,
        parent_final: &str,
    ) {
        if let Ok(da) = dict.get_mut(b"DA") {
            rewrite_da_object(da, objects, self.font_renames);
        }

        let partial = field_partial_name(dict);
        let (original_full, final_full) = if partial.is_empty() {
            (parent_original.to_string(), parent_final.to_string())
        } else {
            let original_full = join_field_name(parent_original, &partial);
            let final_full = match self.renamed.get(&original_full) {
                Some(final_full) => final_full.clone(),
                None => {
                    let candidate = join_field_name(parent_final, &partial);
                    let final_full = if self.earlier_names.contains(&candidate) {
                        let mut suffix = 2;
                        loop {
                            let renamed_partial = format!("{partial} ({suffix})");
                            let renamed_full = join_field_name(parent_final, &renamed_partial);
                            if !self.earlier_names.contains(&renamed_full)
                                && !self.own_names.contains(&renamed_full)
                                && !self.renamed.values().any(|v| v == &renamed_full)
                            {
                                break renamed_full;
                            }
                            suffix += 1;
                        }
                    } else {
                        candidate
                    };
                    self.renamed
                        .insert(original_full.clone(), final_full.clone());
                    final_full
                }
            };
            // Write the final partial name back (a no-op unless renamed,
            // including repeat widgets of an already-renamed field).
            let final_partial = final_full
                .strip_prefix(parent_final)
                .map(|rest| rest.strip_prefix('.').unwrap_or(rest))
                .unwrap_or(&final_full);
            if final_partial != partial
                && let Ok(Object::String(bytes, _)) = dict.get_mut(b"T")
            {
                *bytes = encode_like(bytes, final_partial);
            }
            (original_full, final_full)
        };

        match dict.get_mut(b"Kids") {
            Ok(Object::Array(kids)) => {
                for kid in kids {
                    self.process(kid, objects, &original_full, &final_full);
                }
            }
            Ok(Object::Reference(id)) => {
                let id = *id;
                if self.visited.insert(id)
                    && let Some(mut target) = objects.remove(&id)
                {
                    if let Ok(kids) = target.as_array_mut() {
                        for kid in kids {
                            self.process(kid, objects, &original_full, &final_full);
                        }
                    }
                    objects.insert(id, target);
                }
            }
            _ => {}
        }
    }
}

/// Point a `/DA` appearance string at renamed `/DR` font resources.
fn rewrite_da_object(
    da: &mut Object,
    objects: &mut BTreeMap<ObjectId, Object>,
    font_renames: &[(Vec<u8>, Vec<u8>)],
) {
    if font_renames.is_empty() {
        return;
    }
    match da {
        Object::String(bytes, _) => {
            let mut text = String::from_utf8_lossy(bytes).into_owned();
            for (old, new) in font_renames {
                text = replace_font_token(
                    &text,
                    &String::from_utf8_lossy(old),
                    &String::from_utf8_lossy(new),
                );
            }
            *bytes = text.into_bytes();
        }
        Object::Reference(id) => {
            let id = *id;
            if let Some(mut target) = objects.remove(&id) {
                rewrite_da_object(&mut target, objects, font_renames);
                objects.insert(id, target);
            }
        }
        _ => {}
    }
}

/// Replace `/old` font tokens in a `/DA` string, leaving longer resource
/// names that merely start with `old` untouched.
fn replace_font_token(text: &str, old: &str, new: &str) -> String {
    let token = format!("/{old}");
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(&token) {
        let after = &rest[pos + token.len()..];
        let boundary = after
            .chars()
            .next()
            .is_none_or(|c| c.is_whitespace() || "/<>[]()%".contains(c));
        out.push_str(&rest[..pos]);
        if boundary {
            out.push('/');
            out.push_str(new);
        } else {
            out.push_str(&token);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Extract specific pages (preserving requested order) into a new PDF.
pub fn split_pdf(input: &Path, page_spec: &str, output: &Path) -> Result<u32> {
    let doc = crate::load::document(input)?;
    let total = doc.get_pages().len() as u32;
    let pages = parse_page_ranges(page_spec, total)?;
    let transforms: Vec<PageTransform> = pages
        .into_iter()
        .map(|p| PageTransform {
            source_page: p,
            rotate_delta: 0,
        })
        .collect();
    reorder_and_transform(input, &transforms, output)
}

/// Reorder, delete, duplicate, and rotate pages atomically in one save pass.
pub fn reorder_and_transform(
    input: &Path,
    transforms: &[PageTransform],
    output: &Path,
) -> Result<u32> {
    if transforms.is_empty() {
        return Err(PdfError::InvalidInput(
            "Output document must keep at least one page".into(),
        ));
    }

    let mut doc = crate::load::document(input)?;
    let source_pages = doc.get_pages();
    let total = source_pages.len() as u32;

    for t in transforms {
        if t.source_page == 0 || t.source_page > total {
            return Err(PdfError::PageOutOfRange {
                page: t.source_page,
                total,
            });
        }
        if t.rotate_delta % 90 != 0 {
            return Err(PdfError::InvalidInput(format!(
                "Rotation must be a multiple of 90 degrees, got {}",
                t.rotate_delta
            )));
        }
    }

    // Clone page dictionaries into fresh IDs so duplicates and different rotations work cleanly
    let catalog_id = doc.trailer.get(b"Root")?.as_reference()?;
    let old_pages_root = doc
        .get_dictionary(catalog_id)
        .ok()
        .and_then(|d| d.get(b"Pages").ok())
        .and_then(|o| o.as_reference().ok());
    let old_page_ids: HashSet<ObjectId> = source_pages.values().copied().collect();
    let mut page_remap: HashMap<ObjectId, ObjectId> = HashMap::new();

    let pages_root_id = doc.new_object_id();
    let mut new_kids = Vec::with_capacity(transforms.len());
    let mut used_content_ids: HashSet<ObjectId> = HashSet::new();

    for t in transforms {
        let orig_id = source_pages[&t.source_page];
        let mut dict = standalone_page(&doc, orig_id)?;

        // Give duplicated pages their own /Contents stream object(s) so editing
        // one copy in place never mutates the original page.
        match dict.get(b"Contents").ok().cloned() {
            Some(Object::Reference(cid)) => {
                if !used_content_ids.insert(cid)
                    && let Ok(cloned) = doc.get_object(cid).cloned()
                {
                    let new_cid = doc.add_object(cloned);
                    dict.set("Contents", Object::Reference(new_cid));
                }
            }
            Some(Object::Array(items)) => {
                let mut changed = false;
                let mut new_items = Vec::with_capacity(items.len());
                for item in items {
                    if let Object::Reference(cid) = item
                        && !used_content_ids.insert(cid)
                        && let Ok(cloned) = doc.get_object(cid).cloned()
                    {
                        new_items.push(Object::Reference(doc.add_object(cloned)));
                        changed = true;
                    } else {
                        new_items.push(item);
                    }
                }
                if changed {
                    dict.set("Contents", Object::Array(new_items));
                }
            }
            _ => {}
        }

        let current_rot = dict
            .get(b"Rotate")
            .ok()
            .and_then(|o| o.as_i64().ok())
            .unwrap_or(0);
        let new_rot = (current_rot + t.rotate_delta as i64).rem_euclid(360);
        if new_rot != 0 {
            dict.set("Rotate", Object::Integer(new_rot));
        } else {
            dict.remove(b"Rotate");
        }

        dict.set("Parent", pages_root_id);
        let new_page_id = doc.add_object(Object::Dictionary(dict));
        page_remap.entry(orig_id).or_insert(new_page_id);
        new_kids.push(Object::Reference(new_page_id));
    }

    let count = new_kids.len() as u32;
    let new_pages_dict = dictionary! {
        "Type" => "Pages",
        "Count" => count as i64,
        "Kids" => new_kids,
    };
    doc.objects
        .insert(pages_root_id, Object::Dictionary(new_pages_dict));

    if let Ok(catalog_dict) = doc.get_object_mut(catalog_id).and_then(|o| o.as_dict_mut()) {
        catalog_dict.set("Pages", pages_root_id);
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
    Ok(count)
}

/// Where inserted pages land in the base document.
///
/// Page numbers are 1-based and refer to the base document as it exists
/// before the insertion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InsertDestination {
    /// Immediately before the given 1-based page.
    BeforePage { page: u32 },
    /// Immediately after the given 1-based page.
    AfterPage { page: u32 },
    /// Before the first page.
    Start,
    /// After the last page.
    End,
}

impl InsertDestination {
    /// Number of base pages that stay in front of the inserted pages
    /// (`0..=total_pages`), or an error when the named page does not exist.
    pub fn insert_after_count(&self, total_pages: u32) -> Result<u32> {
        match *self {
            Self::Start => Ok(0),
            Self::End => Ok(total_pages),
            Self::BeforePage { page } | Self::AfterPage { page } => {
                if page == 0 || page > total_pages {
                    return Err(PdfError::PageOutOfRange {
                        page,
                        total: total_pages,
                    });
                }
                Ok(match self {
                    Self::BeforePage { .. } => page - 1,
                    _ => page,
                })
            }
        }
    }
}

/// One file whose pages are inserted, with an optional page selection.
///
/// `pages` uses the [`parse_page_ranges`] syntax (`"1,5-9,12"`; reversed
/// ranges such as `"9-5"` keep their written order and duplicates are
/// kept). `None` or a blank string selects every page in natural order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InsertSource {
    pub path: PathBuf,
    #[serde(default)]
    pub pages: Option<String>,
}

impl InsertSource {
    pub fn all_pages(path: PathBuf) -> Self {
        Self { path, pages: None }
    }
}

/// Name, size, and page count of a file that can be inserted from, so a
/// caller can present it before committing to the insertion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InsertFileInfo {
    pub path: PathBuf,
    pub name: String,
    pub size_bytes: u64,
    pub page_count: u32,
}

fn next_insert_tmp(label: &str) -> PathBuf {
    let seq = INSERT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("paperbat-{label}-{}-{seq}.pdf", std::process::id()))
}

/// Turn an insertable file (PDF, Word `.docx`, or image) into a PDF on disk.
/// PDFs are used in place; converted files land in a temp file registered
/// in `cleanup` for removal when the caller is done.
fn materialize_insert_source(insert_path: &Path, cleanup: &mut TempCleanup) -> Result<PathBuf> {
    let ext = insert_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "pdf" => Ok(insert_path.to_path_buf()),
        "docx" => {
            let tmp = next_insert_tmp("insert-docx");
            cleanup.0.push(tmp.clone());
            crate::convert::docx_to_pdf(insert_path, &tmp)?;
            Ok(tmp)
        }
        "png" | "jpg" | "jpeg" | "webp" | "bmp" => {
            let tmp = next_insert_tmp("insert-img");
            cleanup.0.push(tmp.clone());
            crate::convert::images_to_pdf(&[insert_path.to_path_buf()], &tmp)?;
            Ok(tmp)
        }
        _ => Err(PdfError::InvalidInput(
            "Unsupported file type. Choose a PDF, Word (.docx), or image (PNG, JPG, WebP, BMP)."
                .into(),
        )),
    }
}

fn insert_source_label(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Read the name, size, and page count of an insertable file without
/// modifying anything. Word and image files are converted to a temporary
/// PDF to count their pages, exactly as an insertion would convert them.
pub fn probe_insert_file(path: &Path) -> Result<InsertFileInfo> {
    let size_bytes = std::fs::metadata(path)?.len();
    let mut cleanup = TempCleanup(Vec::new());
    let src_pdf = materialize_insert_source(path, &mut cleanup)?;
    let page_count = crate::load::document(&src_pdf)?.get_pages().len() as u32;
    if page_count == 0 {
        return Err(PdfError::InvalidInput(format!(
            "{} contains no pages to insert.",
            insert_source_label(path)
        )));
    }
    Ok(InsertFileInfo {
        path: path.to_path_buf(),
        name: insert_source_label(path),
        size_bytes,
        page_count,
    })
}

/// Insert selected pages from one or more files into `base_pdf` at
/// `destination`, writing the result to `output` and returning how many
/// pages were inserted.
///
/// Sources contribute their selected pages in the order given, so the
/// caller controls the final sequence by ordering `sources` and by the
/// page selection inside each one. Every selection and the destination
/// are validated before anything is written; a bad page selection names
/// the file it belongs to.
pub fn insert_pages_from_files(
    base_pdf: &Path,
    sources: &[InsertSource],
    destination: InsertDestination,
    output: &Path,
) -> Result<u32> {
    if sources.is_empty() {
        return Err(PdfError::InvalidInput(
            "Choose at least one file to insert pages from.".into(),
        ));
    }

    let base_pages = crate::load::document(base_pdf)?.get_pages().len() as u32;
    let insert_after = destination.insert_after_count(base_pages)?;

    // Materialize and validate every source before writing any output.
    let mut cleanup = TempCleanup(Vec::new());
    let mut prepared: Vec<(PathBuf, Vec<u32>, bool)> = Vec::with_capacity(sources.len());
    let mut inserted_total: u32 = 0;
    for source in sources {
        let label = insert_source_label(&source.path);
        let src_pdf = materialize_insert_source(&source.path, &mut cleanup)
            .map_err(|e| PdfError::InvalidInput(format!("{label}: {e}")))?;
        let src_total = crate::load::document(&src_pdf)?.get_pages().len() as u32;
        if src_total == 0 {
            return Err(PdfError::InvalidInput(format!(
                "{label} contains no pages to insert."
            )));
        }
        let spec = source
            .pages
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let (selected, natural_order) = match spec {
            None => ((1..=src_total).collect::<Vec<u32>>(), true),
            Some(spec) => {
                let selected = parse_page_ranges(spec, src_total).map_err(|e| {
                    PdfError::InvalidInput(format!(
                        "Invalid page selection \"{spec}\" for {label}: {e}"
                    ))
                })?;
                let natural = selected.len() as u32 == src_total
                    && selected.iter().copied().eq(1..=src_total);
                (selected, natural)
            }
        };
        inserted_total += selected.len() as u32;
        prepared.push((src_pdf, selected, natural_order));
    }

    // Appending whole files in natural order is a plain merge, which keeps
    // outlines, form fields, and destinations from every input intact.
    if insert_after == base_pages && prepared.iter().all(|(_, _, natural)| *natural) {
        let mut inputs = Vec::with_capacity(prepared.len() + 1);
        inputs.push(base_pdf.to_path_buf());
        inputs.extend(prepared.into_iter().map(|(pdf, _, _)| pdf));
        merge_pdfs(&inputs, output)?;
        return Ok(inserted_total);
    }

    let tmp_merged = next_insert_tmp("insert-merged");
    cleanup.0.push(tmp_merged.clone());
    let mut inputs = Vec::with_capacity(prepared.len() + 1);
    inputs.push(base_pdf.to_path_buf());
    inputs.extend(prepared.iter().map(|(pdf, _, _)| pdf.clone()));
    merge_pdfs(&inputs, &tmp_merged)?;

    let mut transforms = Vec::with_capacity((base_pages + inserted_total) as usize);
    let mut push_page = |source_page: u32| {
        transforms.push(PageTransform {
            source_page,
            rotate_delta: 0,
        });
    };
    for p in 1..=insert_after {
        push_page(p);
    }
    let mut offset = base_pages;
    for (src_pdf, selected, _) in &prepared {
        for p in selected {
            push_page(offset + p);
        }
        offset += crate::load::document(src_pdf)?.get_pages().len() as u32;
    }
    for p in (insert_after + 1)..=base_pages {
        push_page(p);
    }
    reorder_and_transform(&tmp_merged, &transforms, output)?;
    Ok(inserted_total)
}

/// Insert all pages from a PDF, Word (.docx), or image (PNG/JPG/WebP/BMP) after the given
/// 1-based page number (`0` prepends before page 1; values `>= total` append at the end).
pub fn insert_file_pages_after(
    base_pdf: &Path,
    insert_path: &Path,
    after_page_1based: u32,
    output: &Path,
) -> Result<u32> {
    let base_pages = crate::load::document(base_pdf)?.get_pages().len() as u32;
    let destination = if after_page_1based == 0 {
        InsertDestination::Start
    } else if after_page_1based >= base_pages {
        InsertDestination::End
    } else {
        InsertDestination::AfterPage {
            page: after_page_1based,
        }
    };
    insert_pages_from_files(
        base_pdf,
        &[InsertSource::all_pages(insert_path.to_path_buf())],
        destination,
        output,
    )
}

pub fn rotate_pages(
    input: &Path,
    pages: Option<&[u32]>,
    degrees: i32,
    output: &Path,
) -> Result<u32> {
    if degrees % 90 != 0 {
        return Err(PdfError::InvalidInput(
            "Rotation degrees must be a multiple of 90".into(),
        ));
    }
    let doc = crate::load::document(input)?;
    let total = doc.get_pages().len() as u32;
    let target_set: Option<std::collections::HashSet<u32>> = pages
        .filter(|p| !p.is_empty())
        .map(|p| p.iter().copied().collect());

    let transforms: Vec<PageTransform> = (1..=total)
        .map(|p| {
            let apply = target_set.as_ref().is_none_or(|s| s.contains(&p));
            PageTransform {
                source_page: p,
                rotate_delta: if apply { degrees } else { 0 },
            }
        })
        .collect();
    reorder_and_transform(input, &transforms, output)
}

/// Standard paper sizes in PDF points (1/72 inch).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PageSizePreset {
    A3,
    A4,
    A5,
    Letter,
    Legal,
    Tabloid,
}

impl PageSizePreset {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "a3" => Some(Self::A3),
            "a4" => Some(Self::A4),
            "a5" => Some(Self::A5),
            "letter" | "us-letter" => Some(Self::Letter),
            "legal" | "us-legal" => Some(Self::Legal),
            "tabloid" | "ledger" => Some(Self::Tabloid),
            _ => None,
        }
    }

    pub fn points(self) -> (f32, f32) {
        match self {
            Self::A3 => (841.89, 1190.55),
            Self::A4 => (595.28, 841.89),
            Self::A5 => (419.53, 595.28),
            Self::Letter => (612.0, 792.0),
            Self::Legal => (612.0, 1008.0),
            Self::Tabloid => (792.0, 1224.0),
        }
    }
}

fn page_box_or_inherited(doc: &Document, page_id: ObjectId, key: &[u8]) -> Option<[f32; 4]> {
    let mut cur = Some(page_id);
    let mut depth = 0;
    while let Some(id) = cur {
        if depth > 32 {
            break;
        }
        depth += 1;
        let dict = doc.get_object(id).ok()?.as_dict().ok()?;
        if let Ok(obj) = dict.get(key) {
            let resolved = match obj {
                Object::Reference(r) => doc.get_object(*r).ok(),
                other => Some(other),
            };
            if let Some(Object::Array(arr)) = resolved
                && arr.len() == 4
            {
                let vals: Vec<f32> = arr
                    .iter()
                    .filter_map(|o| match o {
                        Object::Real(f) => Some(*f as f32),
                        Object::Integer(i) => Some(*i as f32),
                        _ => None,
                    })
                    .collect();
                if vals.len() == 4 {
                    return Some([vals[0], vals[1], vals[2], vals[3]]);
                }
            }
        }
        cur = dict.get(b"Parent").ok().and_then(|o| o.as_reference().ok());
    }
    None
}

/// Resize selected pages (or all pages when `target_pages` is `None`) to exact dimensions in
/// PDF points, optionally scaling and centering page content uniformly to preserve aspect ratio.
pub fn resize_pages(
    input: &Path,
    target_pages: Option<&[u32]>,
    target_width_pt: f32,
    target_height_pt: f32,
    scale_content: bool,
    output: &Path,
) -> Result<usize> {
    if !target_width_pt.is_finite()
        || !target_height_pt.is_finite()
        || !(36.0..=14400.0).contains(&target_width_pt)
        || !(36.0..=14400.0).contains(&target_height_pt)
    {
        return Err(PdfError::InvalidInput(format!(
            "Page dimensions must be between 36 and 14400 points (got {target_width_pt}x{target_height_pt})"
        )));
    }

    let mut doc = crate::load::document(input)?;
    let pages = doc.get_pages();
    let total = pages.len() as u32;
    let selected: Vec<u32> = match target_pages {
        Some(list) if !list.is_empty() => {
            for &p in list {
                if p == 0 || p > total {
                    return Err(PdfError::PageOutOfRange { page: p, total });
                }
            }
            list.to_vec()
        }
        _ => pages.keys().copied().collect(),
    };

    let mut seen = HashSet::new();
    let mut resized = 0usize;
    for page_num in selected {
        if !seen.insert(page_num) {
            continue;
        }
        let Some(&page_id) = pages.get(&page_num) else {
            continue;
        };
        let old_box = page_box_or_inherited(&doc, page_id, b"CropBox")
            .or_else(|| page_box_or_inherited(&doc, page_id, b"MediaBox"))
            .unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let old_x0 = old_box[0].min(old_box[2]);
        let old_y0 = old_box[1].min(old_box[3]);
        let old_w = (old_box[2] - old_box[0]).abs().max(1.0);
        let old_h = (old_box[3] - old_box[1]).abs().max(1.0);

        if scale_content {
            let s = (target_width_pt / old_w).min(target_height_pt / old_h);
            let tx = (target_width_pt - old_w * s) * 0.5 - old_x0 * s;
            let ty = (target_height_pt - old_h * s) * 0.5 - old_y0 * s;

            let mut content = doc.get_and_decode_page_content(page_id)?;
            let mut ops = Vec::with_capacity(content.operations.len() + 3);
            ops.push(lopdf::content::Operation::new("q", vec![]));
            ops.push(lopdf::content::Operation::new(
                "cm",
                vec![
                    s.into(),
                    0.0f32.into(),
                    0.0f32.into(),
                    s.into(),
                    tx.into(),
                    ty.into(),
                ],
            ));
            ops.append(&mut content.operations);
            ops.push(lopdf::content::Operation::new("Q", vec![]));
            content.operations = ops;
            doc.change_page_content(page_id, content.encode()?)?;

            // Keep annotation rectangles aligned with the uniformly scaled page content.
            let annot_ids: Vec<ObjectId> = doc
                .get_object(page_id)
                .ok()
                .and_then(|o| o.as_dict().ok())
                .and_then(|pd| pd.get(b"Annots").ok())
                .and_then(|a| match a {
                    Object::Reference(r) => doc.get_object(*r).ok(),
                    other => Some(other),
                })
                .and_then(|o| o.as_array().ok())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| item.as_reference().ok())
                        .collect()
                })
                .unwrap_or_default();
            for aid in annot_ids {
                if let Ok(ad) = doc.get_object_mut(aid).and_then(Object::as_dict_mut)
                    && let Ok(Object::Array(rect)) = ad.get(b"Rect")
                    && rect.len() == 4
                {
                    let vals: Vec<f32> = rect
                        .iter()
                        .filter_map(|o| match o {
                            Object::Real(f) => Some(*f as f32),
                            Object::Integer(i) => Some(*i as f32),
                            _ => None,
                        })
                        .collect();
                    if vals.len() == 4 {
                        ad.set(
                            "Rect",
                            vec![
                                (vals[0] * s + tx).into(),
                                (vals[1] * s + ty).into(),
                                (vals[2] * s + tx).into(),
                                (vals[3] * s + ty).into(),
                            ],
                        );
                    }
                }
                if let Ok(ad) = doc.get_object_mut(aid).and_then(Object::as_dict_mut) {
                    crate::ink::scale_ink(ad, s, tx, ty);
                }
            }
        }

        let new_box = vec![
            0.0f32.into(),
            0.0f32.into(),
            target_width_pt.into(),
            target_height_pt.into(),
        ];
        if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
            pd.set("MediaBox", new_box);
            pd.remove(b"CropBox");
        }
        resized += 1;
    }

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(resized)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_pdf(name: &str, pages: u32) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("paperbat-organize-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join(name);
        crate::convert::create_sample_pdf(&path, pages).expect("create sample pdf");
        path
    }

    fn temp_out(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("paperbat-organize-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir.join(name)
    }

    /// "Page X of N" marker of every page, in document order.
    fn page_markers(path: &Path) -> Vec<String> {
        let total = crate::inspect::inspect_pdf(path)
            .expect("inspect")
            .page_count;
        (1..=total)
            .map(|p| {
                let text = crate::inspect::extract_text(path, Some(&[p])).expect("extract");
                text.lines()
                    .find(|l| l.contains("Page "))
                    .unwrap_or("")
                    .trim()
                    .trim_start_matches("Paperbat Sample - ")
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn destination_insert_after_count_covers_every_position() {
        assert_eq!(InsertDestination::Start.insert_after_count(5).unwrap(), 0);
        assert_eq!(InsertDestination::End.insert_after_count(5).unwrap(), 5);
        assert_eq!(
            InsertDestination::BeforePage { page: 1 }
                .insert_after_count(5)
                .unwrap(),
            0
        );
        assert_eq!(
            InsertDestination::BeforePage { page: 3 }
                .insert_after_count(5)
                .unwrap(),
            2
        );
        assert_eq!(
            InsertDestination::AfterPage { page: 3 }
                .insert_after_count(5)
                .unwrap(),
            3
        );
        assert_eq!(
            InsertDestination::AfterPage { page: 5 }
                .insert_after_count(5)
                .unwrap(),
            5
        );
        assert!(
            InsertDestination::BeforePage { page: 0 }
                .insert_after_count(5)
                .is_err()
        );
        assert!(
            InsertDestination::AfterPage { page: 6 }
                .insert_after_count(5)
                .is_err()
        );
    }

    #[test]
    fn insert_selected_pages_from_multiple_files_before_a_page() {
        let base = temp_pdf("multi_base.pdf", 3);
        let first = temp_pdf("multi_first.pdf", 4);
        let second = temp_pdf("multi_second.pdf", 2);
        let out = temp_out("multi_out.pdf");

        // Base pages 1, then first file pages 4 and 2 (written order kept),
        // then second file page 1, then base pages 2-3.
        let inserted = insert_pages_from_files(
            &base,
            &[
                InsertSource {
                    path: first,
                    pages: Some("4,2".into()),
                },
                InsertSource {
                    path: second,
                    pages: Some("1".into()),
                },
            ],
            InsertDestination::BeforePage { page: 2 },
            &out,
        )
        .expect("insert");
        assert_eq!(inserted, 3);
        assert_eq!(
            page_markers(&out),
            vec![
                "Page 1 of 3",
                "Page 4 of 4",
                "Page 2 of 4",
                "Page 1 of 2",
                "Page 2 of 3",
                "Page 3 of 3",
            ]
        );
    }

    #[test]
    fn insert_range_at_start_and_whole_file_at_end() {
        let base = temp_pdf("pos_base.pdf", 2);
        let extra = temp_pdf("pos_extra.pdf", 5);
        let out_start = temp_out("pos_out_start.pdf");
        let out_end = temp_out("pos_out_end.pdf");

        let n = insert_pages_from_files(
            &base,
            &[InsertSource {
                path: extra.clone(),
                pages: Some("2-3".into()),
            }],
            InsertDestination::Start,
            &out_start,
        )
        .expect("insert at start");
        assert_eq!(n, 2);
        assert_eq!(
            page_markers(&out_start),
            vec!["Page 2 of 5", "Page 3 of 5", "Page 1 of 2", "Page 2 of 2"]
        );

        let n = insert_pages_from_files(
            &base,
            &[InsertSource::all_pages(extra)],
            InsertDestination::End,
            &out_end,
        )
        .expect("insert at end");
        assert_eq!(n, 5);
        assert_eq!(
            page_markers(&out_end),
            vec![
                "Page 1 of 2",
                "Page 2 of 2",
                "Page 1 of 5",
                "Page 2 of 5",
                "Page 3 of 5",
                "Page 4 of 5",
                "Page 5 of 5",
            ]
        );
    }

    #[test]
    fn insert_rejects_bad_selection_and_destination_without_writing() {
        let base = temp_pdf("bad_base.pdf", 2);
        let extra = temp_pdf("bad_extra.pdf", 3);
        let out = temp_out("bad_out.pdf");
        let _ = std::fs::remove_file(&out);

        let err = insert_pages_from_files(
            &base,
            &[InsertSource {
                path: extra.clone(),
                pages: Some("2,9".into()),
            }],
            InsertDestination::End,
            &out,
        )
        .expect_err("page 9 of 3 must fail");
        let msg = err.to_string();
        assert!(msg.contains("bad_extra.pdf"), "error names the file: {msg}");
        assert!(msg.contains("2,9"), "error quotes the selection: {msg}");
        assert!(!out.exists(), "no output written on validation failure");

        let err = insert_pages_from_files(
            &base,
            &[InsertSource::all_pages(extra)],
            InsertDestination::AfterPage { page: 3 },
            &out,
        )
        .expect_err("after page 3 of 2 must fail");
        assert!(err.to_string().contains("out of range"), "{err}");
        assert!(!out.exists());

        assert!(insert_pages_from_files(&base, &[], InsertDestination::End, &out).is_err());
    }

    #[test]
    fn probe_insert_file_reports_name_size_and_pages() {
        let extra = temp_pdf("probe_extra.pdf", 4);
        let info = probe_insert_file(&extra).expect("probe pdf");
        assert_eq!(info.name, "probe_extra.pdf");
        assert_eq!(info.page_count, 4);
        assert!(info.size_bytes > 0);

        let bogus = temp_out("probe_notes.txt");
        std::fs::write(&bogus, b"hello").expect("write txt");
        assert!(probe_insert_file(&bogus).is_err());
    }

    #[test]
    fn insert_dtos_keep_their_wire_shape() {
        // The desktop UI mirrors these types; the JSON shape is the contract.
        let dest = serde_json::to_string(&InsertDestination::AfterPage { page: 3 }).unwrap();
        assert_eq!(dest, r#"{"kind":"after_page","page":3}"#);
        let dest = serde_json::to_string(&InsertDestination::Start).unwrap();
        assert_eq!(dest, r#"{"kind":"start"}"#);
        let source: InsertSource =
            serde_json::from_str(r#"{"path":"/tmp/a.pdf","pages":"1,3"}"#).unwrap();
        assert_eq!(source.pages.as_deref(), Some("1,3"));
        let source: InsertSource = serde_json::from_str(r#"{"path":"/tmp/a.pdf"}"#).unwrap();
        assert_eq!(source.pages, None);
    }

    #[test]
    fn legacy_insert_file_pages_after_keeps_clamping() {
        let base = temp_pdf("legacy_base.pdf", 2);
        let extra = temp_pdf("legacy_extra.pdf", 1);
        let out = temp_out("legacy_out.pdf");
        let n = insert_file_pages_after(&base, &extra, 99, &out).expect("clamped append");
        assert_eq!(n, 1);
        assert_eq!(
            page_markers(&out),
            vec!["Page 1 of 2", "Page 2 of 2", "Page 1 of 1"]
        );
    }
}
