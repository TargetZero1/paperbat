//! Helpers shared by every operation that copies pages or draws on top of them.

use crate::Result;
use crate::edit_in_place::{encode_winansi_bytes, page_rotation, page_visible_box, resolve_obj};
use lopdf::{
    Dictionary, Document, Object, ObjectId, StringFormat,
    content::{Content, Operation},
};
use std::collections::{HashMap, HashSet};

/// Attributes a page may inherit from its ancestors in the page tree.
const INHERITABLE: [&[u8]; 4] = [b"Resources", b"MediaBox", b"CropBox", b"Rotate"];

/// Copy of a page dictionary with its inherited attributes written into it, so that it can be
/// moved under a different parent.
pub(crate) fn standalone_page(doc: &Document, page_id: ObjectId) -> Result<Dictionary> {
    let mut page = doc.get_dictionary(page_id)?.clone();
    for key in INHERITABLE {
        let mut parent = page.get(b"Parent").and_then(Object::as_reference).ok();
        for _ in 0..64 {
            if page.has(key) {
                break;
            }
            let Some(Ok(node)) = parent.map(|id| doc.get_dictionary(id)) else {
                break;
            };
            if let Ok(value) = node.get(key) {
                page.set(key, value.clone());
            }
            parent = node.get(b"Parent").and_then(Object::as_reference).ok();
        }
    }
    Ok(page)
}

/// String operand for text shown with a `WinAnsiEncoding` font (accents included).
pub(crate) fn winansi(text: impl AsRef<str>) -> Object {
    Object::String(encode_winansi_bytes(text.as_ref()), StringFormat::Literal)
}

/// Size of the page as displayed: cropped and rotated.
pub(crate) fn displayed_size(doc: &Document, page_id: ObjectId) -> (f32, f32) {
    let b = page_visible_box(doc, page_id);
    let (w, h) = ((b[2] - b[0]).max(1.0), (b[3] - b[1]).max(1.0));
    match page_rotation(doc, page_id) {
        90 | 270 => (h, w),
        _ => (w, h),
    }
}

/// Matrix from displayed page space (origin at the visible bottom-left corner, y up) to PDF user
/// space.
pub(crate) fn displayed_to_user(doc: &Document, page_id: ObjectId) -> [f32; 6] {
    let b = page_visible_box(doc, page_id);
    match page_rotation(doc, page_id) {
        90 => [0.0, 1.0, -1.0, 0.0, b[2], b[1]],
        180 => [-1.0, 0.0, 0.0, -1.0, b[2], b[3]],
        270 => [0.0, -1.0, 1.0, 0.0, b[0], b[3]],
        _ => [1.0, 0.0, 0.0, 1.0, b[0], b[1]],
    }
}

/// Wrap existing page operations in a balanced `q ... Q` pair so appended user-space
/// drawing operations always start with an identity transformation matrix.
pub(crate) fn isolate_user_space(ops: Vec<Operation>) -> Vec<Operation> {
    let mut out = Vec::with_capacity(ops.len() + 4);
    out.push(Operation::new("q", vec![]));
    let mut depth = 0usize;
    for op in ops {
        match op.operator.as_str() {
            "q" => depth += 1,
            "Q" if depth == 0 => continue,
            "Q" => depth -= 1,
            _ => {}
        }
        out.push(op);
    }
    out.extend((0..=depth).map(|_| Operation::new("Q", vec![])));
    out
}

/// Page content ready to be drawn on: the original is isolated, a `q` is open and coordinates
/// are in displayed page space. The caller appends its operations and one closing `Q`.
pub(crate) fn begin_overlay(doc: &Document, page_id: ObjectId) -> Result<Content<Vec<Operation>>> {
    let original = doc.get_and_decode_page_content(page_id)?.operations;
    let mut operations = isolate_user_space(original);
    operations.reserve(4);
    operations.push(Operation::new("q", vec![]));
    let matrix = displayed_to_user(doc, page_id);
    operations.push(Operation::new(
        "cm",
        matrix.iter().map(|v| (*v).into()).collect(),
    ));
    Ok(Content { operations })
}

/// Names of the appearance states of a widget other than `Off`.
pub(crate) fn on_states(doc: &Document, widget: &Dictionary) -> Vec<Vec<u8>> {
    let dict = |d: &Dictionary, key: &[u8]| {
        d.get(key)
            .ok()
            .and_then(|o| resolve_obj(doc, o))
            .and_then(|o| o.as_dict().ok())
            .cloned()
    };
    dict(widget, b"AP")
        .and_then(|ap| dict(&ap, b"N"))
        .map(|normal| {
            normal
                .iter()
                .map(|(name, _)| name.clone())
                .filter(|name| name != b"Off")
                .collect()
        })
        .unwrap_or_default()
}

fn rewrite_object_refs(obj: &mut Object, remap: &HashMap<ObjectId, ObjectId>) {
    match obj {
        Object::Reference(id) => {
            if let Some(&new_id) = remap.get(id) {
                *id = new_id;
            }
        }
        Object::Array(items) => {
            for item in items {
                rewrite_object_refs(item, remap);
            }
        }
        Object::Dictionary(dict) => {
            for (_, val) in dict.iter_mut() {
                rewrite_object_refs(val, remap);
            }
        }
        Object::Stream(stream) => {
            for (_, val) in stream.dict.iter_mut() {
                rewrite_object_refs(val, remap);
            }
        }
        _ => {}
    }
}

/// Remap references pointing at replaced page objects (bookmarks, links, `/P`, `/Pg`, etc.)
/// to their new page IDs, then drop the old `/Pages` tree and old page objects so
/// `doc.prune_objects()` does not keep deleted pages or superseded content alive.
pub(crate) fn remap_and_drop_old_pages(
    doc: &mut Document,
    old_pages_root: Option<ObjectId>,
    new_pages_root: ObjectId,
    old_page_ids: &HashSet<ObjectId>,
    page_remap: &HashMap<ObjectId, ObjectId>,
) {
    let mut old_tree_ids = HashSet::new();
    if let Some(root) = old_pages_root {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if id == new_pages_root || !old_tree_ids.insert(id) {
                continue;
            }
            if let Ok(dict) = doc.get_dictionary(id)
                && let Ok(Object::Array(kids)) = dict.get(b"Kids")
            {
                for kid in kids {
                    if let Ok(kid_id) = kid.as_reference()
                        && kid_id != new_pages_root
                        && doc
                            .get_dictionary(kid_id)
                            .ok()
                            .and_then(|d| d.get(b"Type").ok())
                            .and_then(|t| t.as_name().ok())
                            == Some(b"Pages")
                    {
                        stack.push(kid_id);
                    }
                }
            }
        }
    }

    if !page_remap.is_empty() {
        let keys: Vec<ObjectId> = doc.objects.keys().copied().collect();
        for oid in keys {
            if old_page_ids.contains(&oid) || old_tree_ids.contains(&oid) {
                continue;
            }
            if let Some(obj) = doc.objects.get_mut(&oid) {
                rewrite_object_refs(obj, page_remap);
            }
        }
    }

    for id in old_page_ids {
        doc.objects.remove(id);
    }
    for id in old_tree_ids {
        doc.objects.remove(&id);
    }
}
