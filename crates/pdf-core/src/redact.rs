//! Permanent redaction.
//!
//! Drawing a black box is the easy part; what matters is that nothing underneath survives in the
//! saved file. This module rewrites the page content stream (and any Form XObject it draws),
//! drops whatever intersects the region, and removes the orphaned objects. When something cannot
//! be analysed it is removed or an error is returned: a box is never drawn over intact content.
//!
//! Known limits: a vector path is only removed when it lies fully inside the region, and content
//! painted through a tiling pattern is covered but not rewritten. Text and images are removed
//! per drawing operator, so a partially covered text run or image disappears entirely.

use crate::edit_in_place::{
    FontMetrics, mat_mul, mat_point, measure_and_decode_text_op, norm_rect_to_pdf, num_from_obj,
    page_resources, page_rotation, page_visible_box, resolve_obj,
};
use crate::{NormalizedRect, PdfError, Result};
use lopdf::{
    Dictionary, Document, Object, ObjectId, Stream,
    content::{Content, Operation},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

const IDENTITY: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
const MAX_FORM_DEPTH: usize = 16;
/// Dictionary keys that carry a textual copy of the content they describe.
const TEXT_COPY_KEYS: [&[u8]; 3] = [b"ActualText", b"Alt", b"E"];

/// Axis-aligned rectangle `[x0, y0, x1, y1]` in PDF user space.
type Rect = [f32; 4];

fn overlaps(a: Rect, b: Rect) -> bool {
    a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1]
}

fn contains(outer: Rect, inner: Rect) -> bool {
    inner[0] >= outer[0] && inner[1] >= outer[1] && inner[2] <= outer[2] && inner[3] <= outer[3]
}

/// Bounding box of `rect` after transforming its four corners (correct for rotation and skew).
fn transformed_bbox(m: [f32; 6], rect: Rect) -> Rect {
    let mut out = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for (x, y) in [
        (rect[0], rect[1]),
        (rect[2], rect[1]),
        (rect[2], rect[3]),
        (rect[0], rect[3]),
    ] {
        grow(&mut out, mat_point(m, x, y));
    }
    out
}

fn grow(bbox: &mut Rect, (x, y): (f32, f32)) {
    bbox[0] = bbox[0].min(x);
    bbox[1] = bbox[1].min(y);
    bbox[2] = bbox[2].max(x);
    bbox[3] = bbox[3].max(y);
}

fn numbers(doc: &Document, operands: &[Object]) -> Vec<f32> {
    operands
        .iter()
        .filter_map(|o| resolve_obj(doc, o).and_then(num_from_obj))
        .collect()
}

fn rect_entry(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<Rect> {
    let arr = resolve_obj(doc, dict.get(key).ok()?)?.as_array().ok()?;
    let n = numbers(doc, arr);
    (arr.len() == 4 && n.len() == 4).then(|| {
        [
            n[0].min(n[2]),
            n[1].min(n[3]),
            n[0].max(n[2]),
            n[1].max(n[3]),
        ]
    })
}

fn matrix_entry(doc: &Document, dict: &Dictionary) -> [f32; 6] {
    dict.get(b"Matrix")
        .ok()
        .and_then(|o| resolve_obj(doc, o))
        .and_then(|o| o.as_array().ok())
        .map(|a| numbers(doc, a))
        .and_then(|n| <[f32; 6]>::try_from(n).ok())
        .unwrap_or(IDENTITY)
}

fn sub_dict(doc: &Document, dict: &Dictionary, key: &[u8]) -> Dictionary {
    dict.get(key)
        .ok()
        .and_then(|o| resolve_obj(doc, o))
        .and_then(|o| o.as_dict().ok())
        .cloned()
        .unwrap_or_default()
}

/// Decoded stream bytes. Unlike `Document::get_page_content`, an undecodable stream is an error
/// instead of being silently passed through as raw bytes.
fn decoded_stream(stream: &Stream) -> Result<Vec<u8>> {
    if stream.dict.has(b"Filter") {
        stream
            .decompressed_content_with_limit(crate::load::MAX_DECOMPRESSED_STREAM_BYTES)
            .map_err(|e| PdfError::InvalidInput(format!("Stream could not be decoded: {e}")))
    } else {
        Ok(stream.content.clone())
    }
}

fn page_operations(doc: &Document, page_id: ObjectId) -> Result<Vec<Operation>> {
    let mut bytes = Vec::new();
    for id in doc.get_page_contents(page_id) {
        if let Ok(stream) = doc.get_object(id).and_then(Object::as_stream) {
            bytes.extend(decoded_stream(stream)?);
            bytes.push(b'\n');
        }
    }
    Ok(Content::decode(&bytes)?.operations)
}

fn is_form(dict: &Dictionary) -> bool {
    matches!(dict.get(b"Subtype").and_then(Object::as_name), Ok(b"Form"))
}

#[derive(Clone)]
struct State {
    ctm: [f32; 6],
    tc: f32,
    tw: f32,
    tz: f32,
    ts: f32,
    leading: f32,
    font: Vec<u8>,
    size: f32,
}

impl State {
    fn new() -> Self {
        Self {
            ctm: IDENTITY,
            tc: 0.0,
            tw: 0.0,
            tz: 1.0,
            ts: 0.0,
            leading: 0.0,
            font: Vec::new(),
            size: 12.0,
        }
    }
}

fn contains_any(regions: &[Rect], inner: Rect) -> bool {
    regions.iter().any(|&r| contains(r, inner))
}

fn overlaps_any(regions: &[Rect], target: Rect) -> bool {
    regions.iter().any(|&r| overlaps(r, target))
}

struct Scrubber<'a> {
    doc: &'a Document,
    regions: Vec<Rect>,
    next_id: u32,
    new_objects: Vec<(ObjectId, Object)>,
    /// XObjects at least one of whose drawings was dropped or rewritten.
    replaced: HashSet<ObjectId>,
}

impl Scrubber<'_> {
    /// Filter a content stream. Returns the operations to keep and whether anything was removed.
    fn scrub(
        &mut self,
        ops: Vec<Operation>,
        resources: &mut Dictionary,
        initial: State,
        depth: usize,
    ) -> Result<(Vec<Operation>, bool)> {
        let doc = self.doc;
        let mut fonts: BTreeMap<Vec<u8>, FontMetrics> = BTreeMap::new();
        let mut encodings = BTreeMap::new();
        let font_dict = sub_dict(doc, resources, b"Font");
        for (name, value) in font_dict.iter() {
            if let Some(Ok(dict)) = resolve_obj(doc, value).map(Object::as_dict) {
                let key = String::from_utf8_lossy(name);
                fonts.insert(name.clone(), FontMetrics::from_dict(doc, dict, &key));
                if let Some(enc) = crate::text_encoding::font_text_encoding(doc, dict) {
                    encodings.insert(name.clone(), enc);
                }
            }
        }
        let default_font = FontMetrics::default();
        let graphics_states = sub_dict(doc, resources, b"ExtGState");
        let mut xobjects = sub_dict(doc, resources, b"XObject");
        let mut dropped_names: HashSet<Vec<u8>> = HashSet::new();

        let mut out: Vec<Operation> = Vec::with_capacity(ops.len() + 8);
        let mut changed = false;
        let mut st = initial;
        let mut stack: Vec<State> = Vec::new();
        let mut tm = IDENTITY;
        let mut tlm = IDENTITY;
        let mut in_text = false;
        // Current path: index of its first operator in `out`, bounding box, used as a clip.
        let mut path: Option<(usize, Rect)> = None;
        let mut clip = false;

        for mut op in ops {
            let n = numbers(doc, &op.operands);
            match op.operator.as_str() {
                "q" => stack.push(st.clone()),
                "Q" => match stack.pop() {
                    Some(prev) => st = prev,
                    // Unbalanced: would pop the state saved around the original content.
                    None => continue,
                },
                "cm" => {
                    if let Ok(m) = <[f32; 6]>::try_from(n) {
                        st.ctm = mat_mul(st.ctm, m);
                    }
                }
                "BT" => {
                    in_text = true;
                    tm = IDENTITY;
                    tlm = IDENTITY;
                }
                "ET" => in_text = false,
                "Tf" => {
                    if let Some(Ok(name)) = op.operands.first().map(Object::as_name) {
                        st.font = name.to_vec();
                    }
                    if let Some(size) = n.last() {
                        st.size = *size;
                    }
                }
                // An ExtGState may select the font by reference, bypassing /Font names.
                "gs" => {
                    let state = op.operands.first().and_then(|o| o.as_name().ok());
                    if let Some(name) = state
                        && let Some(Ok(font)) = sub_dict(doc, &graphics_states, name)
                            .get(b"Font")
                            .ok()
                            .and_then(|o| resolve_obj(doc, o))
                            .map(Object::as_array)
                        && let [font, size] = font.as_slice()
                        && let Some(Ok(dict)) = resolve_obj(doc, font).map(Object::as_dict)
                    {
                        st.font = [b"\0gs ", name].concat();
                        st.size = num_from_obj(size).unwrap_or(st.size);
                        fonts.insert(st.font.clone(), FontMetrics::from_dict(doc, dict, "gs"));
                    }
                }
                "Tc" => st.tc = n.first().copied().unwrap_or(st.tc),
                "Tw" => st.tw = n.first().copied().unwrap_or(st.tw),
                "Tz" => st.tz = n.first().map_or(st.tz, |v| v / 100.0),
                "Ts" => st.ts = n.first().copied().unwrap_or(st.ts),
                "TL" => st.leading = n.first().copied().unwrap_or(st.leading),
                "Tm" => {
                    if let Ok(m) = <[f32; 6]>::try_from(n) {
                        tm = m;
                        tlm = m;
                    }
                }
                "Td" | "TD" if n.len() == 2 => {
                    if op.operator == "TD" {
                        st.leading = -n[1];
                    }
                    tlm = mat_mul(tlm, [1.0, 0.0, 0.0, 1.0, n[0], n[1]]);
                    tm = tlm;
                }
                "T*" => {
                    tlm = mat_mul(tlm, [1.0, 0.0, 0.0, 1.0, 0.0, -st.leading]);
                    tm = tlm;
                }
                "Tj" | "TJ" | "'" | "\"" => {
                    if op.operator == "\"" && n.len() >= 2 {
                        st.tw = n[0];
                        st.tc = n[1];
                    }
                    if op.operator == "'" || op.operator == "\"" {
                        tlm = mat_mul(tlm, [1.0, 0.0, 0.0, 1.0, 0.0, -st.leading]);
                        tm = tlm;
                    }
                    let metrics = fonts.get(&st.font).unwrap_or(&default_font);
                    let (bbox, advance) = text_extent(&op, encodings.get(&st.font), metrics, &st);
                    let hit =
                        overlaps_any(&self.regions, transformed_bbox(mat_mul(st.ctm, tm), bbox));
                    tm = mat_mul(tm, [1.0, 0.0, 0.0, 1.0, advance, 0.0]);
                    if hit {
                        changed = true;
                        push_blank_text(&mut out, &op, advance, &st);
                        continue;
                    }
                }
                "BI" => {
                    let bbox = transformed_bbox(st.ctm, [0.0, 0.0, 1.0, 1.0]);
                    if overlaps_any(&self.regions, bbox) {
                        changed = true;
                        continue;
                    }
                }
                "Do" => {
                    let name = op
                        .operands
                        .first()
                        .and_then(|o| o.as_name().ok())
                        .unwrap_or_default()
                        .to_vec();
                    if let Ok(id) = xobjects.get(&name).and_then(Object::as_reference)
                        && let Ok(stream) = doc.get_object(id).and_then(Object::as_stream)
                    {
                        if is_form(&stream.dict) {
                            match self.scrub_form(stream, resources, &st, depth) {
                                FormResult::Untouched => {}
                                FormResult::Drop => {
                                    changed = true;
                                    self.replaced.insert(id);
                                    dropped_names.insert(name);
                                    continue;
                                }
                                FormResult::Rewritten(new_id) => {
                                    changed = true;
                                    self.replaced.insert(id);
                                    dropped_names.insert(name);
                                    let new_name = format!("PBRedact{}", new_id.0).into_bytes();
                                    xobjects.set(new_name.clone(), Object::Reference(new_id));
                                    op.operands = vec![Object::Name(new_name)];
                                }
                            }
                        } else if overlaps_any(
                            &self.regions,
                            transformed_bbox(st.ctm, [0.0, 0.0, 1.0, 1.0]),
                        ) {
                            changed = true;
                            self.replaced.insert(id);
                            dropped_names.insert(name);
                            continue;
                        }
                    }
                }
                "BDC" | "DP" => {
                    if let Some(Object::Dictionary(props)) = op.operands.get_mut(1) {
                        for key in TEXT_COPY_KEYS {
                            changed |= props.remove(key).is_some();
                        }
                    }
                }
                "m" | "l" | "c" | "v" | "y" | "re" => {
                    let (_, bbox) =
                        path.get_or_insert((out.len(), [f32::MAX, f32::MAX, f32::MIN, f32::MIN]));
                    if op.operator == "re" && n.len() == 4 {
                        for (x, y) in [
                            (n[0], n[1]),
                            (n[0] + n[2], n[1]),
                            (n[0], n[1] + n[3]),
                            (n[0] + n[2], n[1] + n[3]),
                        ] {
                            grow(bbox, mat_point(st.ctm, x, y));
                        }
                    } else {
                        for p in n.as_chunks::<2>().0 {
                            grow(bbox, mat_point(st.ctm, p[0], p[1]));
                        }
                    }
                }
                "W" | "W*" => clip = true,
                "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" | "n" => {
                    let current = path.take();
                    let clips = std::mem::take(&mut clip);
                    if let Some((start, bbox)) = current
                        && !clips
                        && op.operator != "n"
                        && contains_any(&self.regions, bbox)
                    {
                        changed = true;
                        out.truncate(start);
                        continue;
                    }
                }
                _ => {}
            }
            out.push(op);
        }

        if in_text {
            out.push(Operation::new("ET", vec![]));
        }
        out.extend(stack.iter().map(|_| Operation::new("Q", vec![])));

        if !dropped_names.is_empty() {
            for op in out.iter().filter(|op| op.operator == "Do") {
                if let Some(Ok(name)) = op.operands.first().map(Object::as_name) {
                    dropped_names.remove(name);
                }
            }
            for name in &dropped_names {
                xobjects.remove(name);
            }
            resources.set("XObject", Object::Dictionary(xobjects));
        }
        Ok((out, changed))
    }

    fn scrub_form(
        &mut self,
        stream: &Stream,
        parent_resources: &Dictionary,
        st: &State,
        depth: usize,
    ) -> FormResult {
        let mut inner = st.clone();
        inner.ctm = mat_mul(st.ctm, matrix_entry(self.doc, &stream.dict));
        if let Some(bbox) = rect_entry(self.doc, &stream.dict, b"BBox")
            && !overlaps_any(&self.regions, transformed_bbox(inner.ctm, bbox))
        {
            return FormResult::Untouched;
        }
        // Too deep (or self-referencing), or not decodable: it cannot be proven clean.
        if depth >= MAX_FORM_DEPTH {
            return FormResult::Drop;
        }
        let Ok(ops) = decoded_stream(stream).and_then(|b| Ok(Content::decode(&b)?.operations))
        else {
            return FormResult::Drop;
        };
        let mut resources = if stream.dict.has(b"Resources") {
            sub_dict(self.doc, &stream.dict, b"Resources")
        } else {
            parent_resources.clone()
        };
        let Ok((ops, changed)) = self.scrub(ops, &mut resources, inner, depth + 1) else {
            return FormResult::Drop;
        };
        if !changed {
            return FormResult::Untouched;
        }
        let Ok(bytes) = (Content { operations: ops }).encode() else {
            return FormResult::Drop;
        };
        let mut dict = stream.dict.clone();
        for key in [
            b"Filter".as_slice(),
            b"DecodeParms",
            b"Length",
            b"PieceInfo",
            b"Metadata",
        ] {
            dict.remove(key);
        }
        dict.set("Resources", Object::Dictionary(resources));
        let mut rewritten = Stream::new(dict, bytes);
        let _ = rewritten.compress();
        let id = (self.next_id, 0);
        self.next_id += 1;
        self.new_objects.push((id, Object::Stream(rewritten)));
        FormResult::Rewritten(id)
    }
}

enum FormResult {
    Untouched,
    Drop,
    Rewritten(ObjectId),
}

/// Conservative text-space bounding box of a text operator, plus its horizontal advance.
fn text_extent(
    op: &Operation,
    encoding: Option<&crate::text_encoding::TextEncoding<'_>>,
    metrics: &FontMetrics,
    st: &State,
) -> (Rect, f32) {
    let operand = if op.operator == "\"" { 2 } else { 0 };
    let single;
    let items = match op.operands.get(operand) {
        Some(Object::Array(items)) => items.as_slice(),
        Some(other) => {
            single = [other.clone()];
            &single
        }
        None => &[],
    };
    let (mut cursor, mut min_x, mut max_x) = (0.0_f32, 0.0_f32, 0.0_f32);
    let mut bytes = 0usize;
    for item in items {
        if let Object::String(s, _) = item {
            bytes += s.len();
            let part = Operation::new("Tj", vec![item.clone()]);
            cursor +=
                measure_and_decode_text_op(&part, encoding, metrics, st.size, st.tc, st.tw, st.tz)
                    .total_adv;
        } else if let Some(k) = num_from_obj(item) {
            cursor -= k / 1000.0 * st.size * st.tz;
        }
        min_x = min_x.min(cursor);
        max_x = max_x.max(cursor);
    }
    // Widths may be estimated and glyphs may overhang their advance box.
    let pad = st.size.abs() * 0.1;
    let (y0, y1) = if metrics.is_vertical {
        min_x -= st.size.abs();
        max_x = max_x.max(st.size.abs());
        (-(bytes as f32) * st.size.abs(), st.size.abs())
    } else {
        let below = -metrics.descent_em * st.size;
        let above = metrics.ascent_em * st.size;
        (below.min(above), below.max(above))
    };
    ([min_x - pad, st.ts + y0, max_x + pad, st.ts + y1], cursor)
}

/// Replace a text operator by an empty one that moves the text cursor by the same amount, so the
/// text that follows on the line stays where it was.
fn push_blank_text(out: &mut Vec<Operation>, op: &Operation, advance: f32, st: &State) {
    if op.operator == "\"" {
        out.push(Operation::new("Tw", vec![st.tw.into()]));
        out.push(Operation::new("Tc", vec![st.tc.into()]));
    }
    if op.operator == "'" || op.operator == "\"" {
        out.push(Operation::new("T*", vec![]));
    }
    let unit = st.size * st.tz;
    if unit.abs() > 1e-6 {
        let shift = Object::from(-advance * 1000.0 / unit);
        out.push(Operation::new("TJ", vec![Object::Array(vec![shift])]));
    }
}

/// XObjects drawn by any page or Form, not counting Forms in `replaced` that nothing draws.
fn drawn_xobjects(doc: &Document, replaced: &HashSet<ObjectId>) -> Result<HashSet<ObjectId>> {
    let mut drawn = HashSet::new();
    let mut queue: Vec<(Vec<Operation>, Dictionary)> = Vec::new();
    for page_id in doc.page_iter() {
        queue.push((page_operations(doc, page_id)?, page_resources(doc, page_id)));
    }
    for (id, object) in &doc.objects {
        if let Object::Stream(s) = object
            && !replaced.contains(id)
            && (is_form(&s.dict) || s.dict.has(b"PatternType"))
        {
            let ops = Content::decode(&decoded_stream(s)?)?.operations;
            queue.push((ops, sub_dict(doc, &s.dict, b"Resources")));
        }
    }
    while let Some((ops, resources)) = queue.pop() {
        let xobjects = sub_dict(doc, &resources, b"XObject");
        for op in ops.iter().filter(|op| op.operator == "Do") {
            let Some(Ok(name)) = op.operands.first().map(Object::as_name) else {
                continue;
            };
            let Ok(id) = xobjects.get(name).and_then(Object::as_reference) else {
                continue;
            };
            if drawn.insert(id)
                && replaced.contains(&id)
                && let Ok(s) = doc.get_object(id).and_then(Object::as_stream)
                && is_form(&s.dict)
            {
                let inner = if s.dict.has(b"Resources") {
                    sub_dict(doc, &s.dict, b"Resources")
                } else {
                    resources.clone()
                };
                queue.push((Content::decode(&decoded_stream(s)?)?.operations, inner));
            }
        }
    }
    Ok(drawn)
}

/// Delete the given XObjects unless something in the document still draws them. Resource
/// dictionaries are often shared between pages, so pruning alone would keep them alive.
pub(crate) fn delete_undrawn_xobjects(
    doc: &mut Document,
    candidates: &HashSet<ObjectId>,
) -> Result<()> {
    if candidates.is_empty() {
        return Ok(());
    }
    doc.prune_objects();
    let drawn = drawn_xobjects(doc, candidates)?;
    for id in candidates.difference(&drawn) {
        doc.delete_object(*id);
    }
    Ok(())
}

/// Remove the annotations touching the region together with their pop-ups, replies and, for form
/// widgets, the field value (which is stored separately from what is drawn on the page).
fn remove_annotations(doc: &mut Document, page_id: ObjectId, regions: &[Rect]) -> Result<()> {
    let annots: Vec<Object> = doc
        .get_object(page_id)?
        .as_dict()?
        .get(b"Annots")
        .ok()
        .and_then(|o| resolve_obj(doc, o))
        .and_then(|o| o.as_array().ok())
        .cloned()
        .unwrap_or_default();
    if annots.is_empty() {
        return Ok(());
    }

    let mut removed: HashSet<ObjectId> = HashSet::new();
    let mut keep = vec![true; annots.len()];
    loop {
        let before = keep.iter().filter(|k| **k).count();
        for (i, annot) in annots.iter().enumerate() {
            let Some(Ok(dict)) = resolve_obj(doc, annot).map(Object::as_dict) else {
                continue;
            };
            let linked = [b"Parent".as_slice(), b"IRT"].iter().any(|key| {
                dict.get(key)
                    .and_then(Object::as_reference)
                    .is_ok_and(|id| removed.contains(&id))
            });
            // An unreadable /Rect counts as a hit.
            let hit = rect_entry(doc, dict, b"Rect").is_none_or(|r| overlaps_any(regions, r));
            if keep[i] && (hit || linked) {
                keep[i] = false;
                removed.extend(annot.as_reference().ok());
                removed.extend(dict.get(b"Popup").and_then(Object::as_reference).ok());
            }
        }
        if keep.iter().filter(|k| **k).count() == before {
            break;
        }
    }
    if keep.iter().all(|k| *k) {
        return Ok(());
    }

    let mut fields: HashSet<ObjectId> = HashSet::new();
    let mut had_widget = false;
    for (annot, _) in annots.iter().zip(&keep).filter(|(_, keep)| !**keep) {
        let mut current = resolve_obj(doc, annot).and_then(|o| o.as_dict().ok());
        if !current
            .is_some_and(|d| matches!(d.get(b"Subtype").and_then(Object::as_name), Ok(b"Widget")))
        {
            continue;
        }
        had_widget = true;
        while let Some(parent) = current
            .and_then(|d| d.get(b"Parent").ok())
            .and_then(|o| o.as_reference().ok())
        {
            if !fields.insert(parent) {
                break;
            }
            current = doc.get_dictionary(parent).ok();
        }
    }
    for id in fields {
        if let Ok(dict) = doc.get_object_mut(id).and_then(Object::as_dict_mut) {
            for key in [b"V".as_slice(), b"DV", b"RV"] {
                dict.remove(key);
            }
        }
    }
    if had_widget {
        remove_xfa(doc);
    }

    let kept: Vec<Object> = annots
        .into_iter()
        .zip(keep)
        .filter_map(|(annot, keep)| keep.then_some(annot))
        .collect();
    doc.get_object_mut(page_id)?
        .as_dict_mut()?
        .set("Annots", Object::Array(kept));
    for id in removed {
        doc.delete_object(id);
    }
    Ok(())
}

/// XFA packets hold their own copy of every field value.
fn remove_xfa(doc: &mut Document) {
    let form_ref = match doc.catalog_mut() {
        Ok(catalog) => match catalog.get_mut(b"AcroForm") {
            Ok(Object::Dictionary(form)) => {
                form.remove(b"XFA");
                return;
            }
            Ok(Object::Reference(id)) => *id,
            _ => return,
        },
        Err(_) => return,
    };
    if let Ok(form) = doc.get_object_mut(form_ref).and_then(Object::as_dict_mut) {
        form.remove(b"XFA");
    }
}

/// Strip textual copies of the page content kept for accessibility: structure elements of this
/// page (or of no particular page) and named marked-content property lists.
fn remove_text_copies(doc: &mut Document, page_id: ObjectId, resources: &mut Dictionary) {
    for object in doc.objects.values_mut() {
        let Object::Dictionary(dict) = object else {
            continue;
        };
        let is_struct_elem = dict.has(b"S") && dict.has(b"P") && !dict.has(b"Rect");
        let other_page = dict
            .get(b"Pg")
            .and_then(Object::as_reference)
            .is_ok_and(|pg| pg != page_id);
        if is_struct_elem && !other_page {
            for key in TEXT_COPY_KEYS {
                dict.remove(key);
            }
            dict.remove(b"T");
        }
    }

    let mut properties = sub_dict(doc, resources, b"Properties");
    for (_, value) in properties.iter_mut() {
        let dict = match value {
            Object::Reference(id) => doc.get_object_mut(*id).and_then(Object::as_dict_mut),
            other => other.as_dict_mut(),
        };
        if let Ok(dict) = dict {
            for key in TEXT_COPY_KEYS {
                dict.remove(key);
            }
        }
    }
    if !properties.is_empty() {
        resources.set("Properties", Object::Dictionary(properties));
    }
}

/// Scrub and paint opaque black boxes for one or more normalized regions on a single page.
/// Returns the IDs of any replaced XObjects so the caller can prune unreferenced ones once.
fn redact_regions_on_page(
    doc: &mut Document,
    page_id: ObjectId,
    rects: &[NormalizedRect],
) -> Result<HashSet<ObjectId>> {
    if rects.is_empty() {
        return Ok(HashSet::new());
    }
    for rect in rects {
        if ![rect.x, rect.y, rect.width, rect.height]
            .iter()
            .all(|v| v.is_finite())
        {
            return Err(PdfError::InvalidInput("Invalid redaction area".into()));
        }
    }
    let visible = page_visible_box(doc, page_id);
    let rotation = page_rotation(doc, page_id);
    let pad = 0.002 * (visible[2] - visible[0]).max(visible[3] - visible[1]);
    let mut black_boxes = Vec::with_capacity(rects.len());
    let mut regions = Vec::with_capacity(rects.len());
    for rect in rects {
        let nx = rect.x.clamp(0.0, 1.0);
        let ny = rect.y.clamp(0.0, 1.0);
        let nw = rect.width.clamp(0.005, 1.0).min(1.0 - nx);
        let nh = rect.height.clamp(0.005, 1.0).min(1.0 - ny);
        let black_box = norm_rect_to_pdf(nx, ny, nw, nh, visible, rotation);
        black_boxes.push(black_box);
        regions.push([
            black_box[0] - pad,
            black_box[1] - pad,
            black_box[2] + pad,
            black_box[3] + pad,
        ]);
    }

    let mut resources = page_resources(doc, page_id);
    let ops = page_operations(doc, page_id)?;
    let mut scrubber = Scrubber {
        doc,
        regions: regions.clone(),
        next_id: doc.max_id + 1,
        new_objects: Vec::new(),
        replaced: HashSet::new(),
    };
    let (kept, _) = scrubber.scrub(ops, &mut resources, State::new(), 0)?;
    let (replaced, new_objects) = (scrubber.replaced, scrubber.new_objects);
    for (id, object) in new_objects {
        doc.max_id = doc.max_id.max(id.0);
        doc.objects.insert(id, object);
    }

    remove_annotations(doc, page_id, &regions)?;
    remove_text_copies(doc, page_id, &mut resources);

    // The original content runs inside q/Q so that no leftover state can move or recolour the boxes.
    let mut operations = Vec::with_capacity(kept.len() + 4 + black_boxes.len() * 2);
    operations.push(Operation::new("q", vec![]));
    operations.extend(kept);
    operations.push(Operation::new("Q", vec![]));
    operations.push(Operation::new("q", vec![]));
    operations.push(Operation::new(
        "rg",
        vec![0.0.into(), 0.0.into(), 0.0.into()],
    ));
    for black_box in black_boxes {
        operations.push(Operation::new(
            "re",
            vec![
                black_box[0].into(),
                black_box[1].into(),
                (black_box[2] - black_box[0]).into(),
                (black_box[3] - black_box[1]).into(),
            ],
        ));
        operations.push(Operation::new("f", vec![]));
    }
    operations.push(Operation::new("Q", vec![]));

    // Always a new stream: `change_page_content` leaves the old ones in the file when the page
    // has several, and would alter other pages when a stream is shared.
    let mut stream = Stream::new(Dictionary::new(), Content { operations }.encode()?);
    let _ = stream.compress();
    let content_id = doc.add_object(stream);
    let page = doc.get_object_mut(page_id)?.as_dict_mut()?;
    page.set("Contents", Object::Reference(content_id));
    page.set("Resources", Object::Dictionary(resources));
    for key in [b"Thumb".as_slice(), b"PieceInfo", b"Metadata"] {
        page.remove(key);
    }
    Ok(replaced)
}

/// Permanently redact a region of a page: removes the text, images, contained vector paths and
/// annotations under it (also inside Form XObjects), then paints an opaque black box.
pub fn add_redact_rect(
    input: &Path,
    page_1based: u32,
    rect: NormalizedRect,
    output: &Path,
) -> Result<()> {
    let mut doc = crate::load::document_raw(input)?;
    if doc.is_encrypted() {
        return Err(PdfError::InvalidInput(
            "Document is password-protected; unlock it before redacting".into(),
        ));
    }
    let pages = doc.get_pages();
    let Some(&page_id) = pages.get(&page_1based) else {
        return Err(PdfError::PageOutOfRange {
            page: page_1based,
            total: pages.len() as u32,
        });
    };

    let replaced = redact_regions_on_page(&mut doc, page_id, &[rect])?;
    delete_undrawn_xobjects(&mut doc, &replaced)?;
    doc.prune_objects();
    crate::save_doc_atomic(&mut doc, output)
}

/// Built-in offline PII pattern presets for automated redaction.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum RedactPreset {
    Email,
    Phone,
    CreditCard,
    Ssn,
    Ipv4,
}

impl RedactPreset {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "email" => Some(Self::Email),
            "phone" => Some(Self::Phone),
            "credit-card" | "credit_card" | "card" => Some(Self::CreditCard),
            "ssn" => Some(Self::Ssn),
            "ipv4" | "ip" => Some(Self::Ipv4),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::Phone => "phone",
            Self::CreditCard => "credit-card",
            Self::Ssn => "ssn",
            Self::Ipv4 => "ipv4",
        }
    }
}

/// Summary returned by `redact_text_patterns`. Samples are masked so raw PII is not echoed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PatternRedactReport {
    pub matches_redacted: usize,
    pub pages_affected: usize,
    pub matched_samples: Vec<String>,
}

fn is_email_local(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-')
}

fn is_email_domain(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')
}

fn find_emails(s: &str) -> Vec<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            let mut start = i;
            while start > 0 && is_email_local(bytes[start - 1]) {
                start -= 1;
            }
            let mut end = i + 1;
            while end < bytes.len() && is_email_domain(bytes[end]) {
                end += 1;
            }
            while start < i && bytes[start] == b'.' {
                start += 1;
            }
            while end > i + 1 && (bytes[end - 1] == b'.' || bytes[end - 1] == b'-') {
                end -= 1;
            }
            let local = &bytes[start..i];
            let domain = &bytes[i + 1..end];
            if !local.is_empty()
                && let Some(dot) = domain.iter().rposition(|&b| b == b'.')
                && dot > 0
                && domain[dot + 1..].len() >= 2
                && domain[dot + 1..].iter().all(u8::is_ascii_alphabetic)
            {
                out.push((start, end));
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn luhn_valid(digits: &[u8]) -> bool {
    let mut sum = 0u32;
    let mut double = false;
    for &d in digits.iter().rev() {
        let mut v = u32::from(d);
        if double {
            v *= 2;
            if v > 9 {
                v -= 9;
            }
        }
        sum += v;
        double = !double;
    }
    sum.is_multiple_of(10)
}

fn find_credit_cards(s: &str) -> Vec<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() || (i > 0 && bytes[i - 1].is_ascii_alphanumeric()) {
            i += 1;
            continue;
        }
        let mut j = i;
        let mut digits = Vec::with_capacity(20);
        let mut prev_sep = false;
        while j < bytes.len() {
            let b = bytes[j];
            if b.is_ascii_digit() {
                digits.push(b - b'0');
                prev_sep = false;
                j += 1;
            } else if matches!(b, b' ' | b'-')
                && !prev_sep
                && j + 1 < bytes.len()
                && bytes[j + 1].is_ascii_digit()
            {
                prev_sep = true;
                j += 1;
            } else {
                break;
            }
        }
        let right_ok = j == bytes.len() || !bytes[j].is_ascii_alphanumeric();
        if right_ok && (13..=19).contains(&digits.len()) && luhn_valid(&digits) {
            out.push((i, j));
            i = j;
        } else {
            i = j.max(i + 1);
        }
    }
    out
}

fn find_ssns(s: &str) -> Vec<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    if bytes.len() < 11 {
        return out;
    }
    let mut i = 0;
    while i + 11 <= bytes.len() {
        let left_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        let right_ok = i + 11 == bytes.len() || !bytes[i + 11].is_ascii_alphanumeric();
        let shape_ok = bytes[i + 3] == b'-'
            && bytes[i + 6] == b'-'
            && bytes[i..i + 3].iter().all(u8::is_ascii_digit)
            && bytes[i + 4..i + 6].iter().all(u8::is_ascii_digit)
            && bytes[i + 7..i + 11].iter().all(u8::is_ascii_digit);
        if left_ok && right_ok && shape_ok {
            let area: u32 = std::str::from_utf8(&bytes[i..i + 3])
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let group = &bytes[i + 4..i + 6];
            let serial = &bytes[i + 7..i + 11];
            if area != 0 && area != 666 && area < 900 && group != b"00" && serial != b"0000" {
                out.push((i, i + 11));
                i += 11;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn find_ipv4s(s: &str) -> Vec<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let left_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'.');
        let mut j = i;
        let mut parts = 0usize;
        let mut valid = true;
        while parts < 4 {
            let start = j;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            let len = j - start;
            if len == 0 || len > 3 {
                valid = false;
                break;
            }
            let octet: u32 = std::str::from_utf8(&bytes[start..j])
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(999);
            if octet > 255 {
                valid = false;
                break;
            }
            parts += 1;
            if parts < 4 {
                if j < bytes.len() && bytes[j] == b'.' {
                    j += 1;
                } else {
                    valid = false;
                    break;
                }
            }
        }
        let right_ok = j == bytes.len() || !(bytes[j].is_ascii_alphanumeric() || bytes[j] == b'.');
        if left_ok && right_ok && valid && parts == 4 {
            out.push((i, j));
            i = j;
        } else {
            i = j.max(i + 1);
        }
    }
    out
}

fn ranges_overlap(a: (usize, usize), b: (usize, usize)) -> bool {
    a.0 < b.1 && b.0 < a.1
}

fn find_phones(s: &str, excluded: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let starts_phone = bytes[i].is_ascii_digit() || bytes[i] == b'+' || bytes[i] == b'(';
        if !starts_phone || (i > 0 && bytes[i - 1].is_ascii_alphanumeric()) {
            i += 1;
            continue;
        }
        let mut j = i;
        let mut digit_count = 0usize;
        let mut has_sep = false;
        while j < bytes.len() {
            let b = bytes[j];
            if b.is_ascii_digit() {
                digit_count += 1;
                j += 1;
            } else if matches!(b, b' ' | b'-' | b'.' | b'(' | b')' | b'+') {
                if j == i && !matches!(b, b'+' | b'(') {
                    break;
                }
                if matches!(b, b' ' | b'-' | b'.' | b'(' | b')') {
                    has_sep = true;
                }
                j += 1;
            } else {
                break;
            }
        }
        let mut end = j;
        while end > i && matches!(bytes[end - 1], b' ' | b'-' | b'.' | b'+') {
            end -= 1;
        }
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        let has_plus = bytes[i] == b'+';
        let range = (i, end);
        if right_ok
            && (10..=15).contains(&digit_count)
            && (has_sep || has_plus)
            && !excluded.iter().any(|&ex| ranges_overlap(ex, range))
            && !out
                .iter()
                .any(|&ex: &(usize, usize)| ranges_overlap(ex, range))
        {
            out.push(range);
            i = end.max(i + 1);
        } else {
            i += 1;
        }
    }
    out
}

fn find_custom_terms(s: &str, terms: &[String], case_sensitive: bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if case_sensitive {
        for term in terms {
            let needle = term.trim();
            if needle.is_empty() {
                continue;
            }
            let mut from = 0;
            while let Some(pos) = s[from..].find(needle) {
                let start = from + pos;
                let end = start + needle.len();
                out.push((start, end));
                from = end;
            }
        }
        return out;
    }

    // Build lowered string alongside byte offset mapping back into `s`.
    let mut lowered = String::with_capacity(s.len());
    let mut char_bounds: Vec<(usize, usize)> = Vec::new();
    for (orig_start, ch) in s.char_indices() {
        let orig_end = orig_start + ch.len_utf8();
        for lch in ch.to_lowercase() {
            let ls = lowered.len();
            lowered.push(lch);
            char_bounds.push((ls, orig_start));
            let _ = orig_end;
        }
    }
    let map_byte = |lpos: usize, is_end: bool| -> usize {
        if lpos == 0 {
            return 0;
        }
        if lpos >= lowered.len() {
            return s.len();
        }
        if is_end {
            for &(ls, orig_start) in &char_bounds {
                if ls == lpos {
                    return orig_start;
                }
                if ls > lpos {
                    return orig_start;
                }
            }
            s.len()
        } else {
            char_bounds
                .iter()
                .rev()
                .find(|&&(ls, _)| ls <= lpos)
                .map(|&(_, orig_start)| orig_start)
                .unwrap_or(0)
        }
    };
    for term in terms {
        let needle = term.trim().to_lowercase();
        if needle.is_empty() {
            continue;
        }
        let mut from = 0;
        while let Some(pos) = lowered[from..].find(&needle) {
            let ls = from + pos;
            let le = ls + needle.len();
            out.push((map_byte(ls, false), map_byte(le, true)));
            from = le;
        }
    }
    out
}

fn find_line_pattern_matches(
    text: &str,
    presets: &[RedactPreset],
    custom_terms: &[String],
    case_sensitive: bool,
) -> Vec<(usize, usize, String)> {
    let mut matches: Vec<(usize, usize, String)> = Vec::new();
    let mut reserved: Vec<(usize, usize)> = Vec::new();

    if presets.contains(&RedactPreset::Email) {
        for r in find_emails(text) {
            reserved.push(r);
            matches.push((r.0, r.1, "email".to_string()));
        }
    }
    if presets.contains(&RedactPreset::CreditCard) {
        for r in find_credit_cards(text) {
            reserved.push(r);
            matches.push((r.0, r.1, "credit-card".to_string()));
        }
    }
    if presets.contains(&RedactPreset::Ssn) {
        for r in find_ssns(text) {
            reserved.push(r);
            matches.push((r.0, r.1, "ssn".to_string()));
        }
    }
    if presets.contains(&RedactPreset::Ipv4) {
        for r in find_ipv4s(text) {
            reserved.push(r);
            matches.push((r.0, r.1, "ipv4".to_string()));
        }
    }
    if presets.contains(&RedactPreset::Phone) {
        for r in find_phones(text, &reserved) {
            matches.push((r.0, r.1, "phone".to_string()));
        }
    }
    if !custom_terms.is_empty() {
        for r in find_custom_terms(text, custom_terms, case_sensitive) {
            matches.push((r.0, r.1, "custom".to_string()));
        }
    }
    matches.sort_by_key(|m| (m.0, m.1));
    // Deduplicate identical/overlapping ranges keeping the first match label.
    let mut deduped: Vec<(usize, usize, String)> = Vec::new();
    for m in matches {
        if deduped
            .iter()
            .any(|d| ranges_overlap((d.0, d.1), (m.0, m.1)))
        {
            continue;
        }
        deduped.push(m);
    }
    deduped
}

/// Automatically detect and permanently redact sensitive text patterns (emails, phone numbers,
/// Luhn-validated credit cards, SSNs, IPv4 addresses, and custom strings) fully offline.
pub fn redact_text_patterns(
    input: &Path,
    presets: &[RedactPreset],
    custom_terms: &[String],
    case_sensitive: bool,
    pages: Option<&[u32]>,
    output: &Path,
) -> Result<PatternRedactReport> {
    let has_custom = custom_terms.iter().any(|t| !t.trim().is_empty());
    if presets.is_empty() && !has_custom {
        return Err(PdfError::InvalidInput(
            "Provide at least one redaction preset or custom search term".into(),
        ));
    }

    let mut doc = crate::load::document_raw(input)?;
    if doc.is_encrypted() {
        return Err(PdfError::InvalidInput(
            "Document is password-protected; unlock it before redacting".into(),
        ));
    }
    let page_map = doc.get_pages();
    let total = page_map.len() as u32;
    let target_pages: Vec<u32> = match pages {
        Some(list) => {
            for &p in list {
                if p == 0 || p > total {
                    return Err(PdfError::PageOutOfRange { page: p, total });
                }
            }
            list.to_vec()
        }
        None => (1..=total).collect(),
    };

    let mut pending_by_page: Vec<(u32, ObjectId, Vec<NormalizedRect>)> = Vec::new();
    let mut matches_redacted = 0usize;
    let mut matched_samples = Vec::new();

    for page_num in &target_pages {
        let Some(&page_id) = page_map.get(page_num) else {
            continue;
        };
        let content = crate::edit_in_place::inspect_page_elements_for_redaction(&doc, *page_num)?;
        let mut rects = Vec::new();
        for block in &content.text_blocks {
            let total_chars = block.text.chars().count().max(1) as f32;
            let angle = block.angle_deg.rem_euclid(360.0);
            let is_horizontal =
                !(15.0..=165.0).contains(&angle) && !(195.0..=345.0).contains(&angle);
            let is_vertical = (75.0..=105.0).contains(&angle) || (255.0..=285.0).contains(&angle);
            let found =
                find_line_pattern_matches(&block.text, presets, custom_terms, case_sensitive);
            for (start, end, label) in found {
                let start_frac = block.text[..start].chars().count() as f32 / total_chars;
                let end_frac = block.text[..end].chars().count() as f32 / total_chars;
                let pad = 0.003f32;
                let rect = if is_horizontal {
                    let raw_x = block.x + block.width * start_frac - pad;
                    let raw_right = block.x + block.width * end_frac + pad;
                    let x = raw_x.clamp(0.0, 1.0);
                    let width = (raw_right.clamp(0.0, 1.0) - x).max(0.005);
                    NormalizedRect {
                        x,
                        y: block.y.clamp(0.0, 1.0),
                        width,
                        height: block.height.clamp(0.005, 1.0),
                    }
                } else if is_vertical {
                    let raw_y = block.y + block.height * start_frac - pad;
                    let raw_bottom = block.y + block.height * end_frac + pad;
                    let y = raw_y.clamp(0.0, 1.0);
                    let height = (raw_bottom.clamp(0.0, 1.0) - y).max(0.005);
                    NormalizedRect {
                        x: block.x.clamp(0.0, 1.0),
                        y,
                        width: block.width.clamp(0.005, 1.0),
                        height,
                    }
                } else {
                    NormalizedRect {
                        x: block.x.clamp(0.0, 1.0),
                        y: block.y.clamp(0.0, 1.0),
                        width: block.width.clamp(0.005, 1.0),
                        height: block.height.clamp(0.005, 1.0),
                    }
                };
                rects.push(rect);
                matches_redacted += 1;
                if matched_samples.len() < 20 {
                    matched_samples.push(format!("{label} (page {page_num})"));
                }
            }
        }
        if !rects.is_empty() {
            pending_by_page.push((*page_num, page_id, rects));
        }
    }

    let pages_affected = pending_by_page.len();
    if pages_affected > 0 {
        let mut replaced = HashSet::new();
        let redacted_page_nums: Vec<u32> = pending_by_page.iter().map(|(n, _, _)| *n).collect();
        for (_, page_id, rects) in pending_by_page {
            replaced.extend(redact_regions_on_page(&mut doc, page_id, &rects)?);
        }
        delete_undrawn_xobjects(&mut doc, &replaced)?;
        doc.prune_objects();

        // Re-check redacted pages so the reported count only reflects matches actually removed.
        let mut remaining = 0usize;
        for page_num in redacted_page_nums {
            if let Ok(after) =
                crate::edit_in_place::inspect_page_elements_for_redaction(&doc, page_num)
            {
                for block in &after.text_blocks {
                    remaining += find_line_pattern_matches(
                        &block.text,
                        presets,
                        custom_terms,
                        case_sensitive,
                    )
                    .len();
                }
            }
        }
        matches_redacted = matches_redacted.saturating_sub(remaining);
    }

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(PatternRedactReport {
        matches_redacted,
        pages_affected,
        matched_samples,
    })
}
