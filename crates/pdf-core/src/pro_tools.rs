use crate::edit_in_place::{mat_point, norm_rect_to_pdf, page_rotation};
use crate::page::{begin_overlay, displayed_size, displayed_to_user, winansi};
use crate::{NormalizedRect, PdfError, Result, RgbColor, extract_text, render_page_png};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use lopdf::{
    Document, Object, ObjectId, Stream, StringFormat,
    content::{Content, Operation},
    dictionary,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static NOTE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentAnnotation {
    pub id: String,
    pub page: u32,
    pub annot_index: usize,
    pub subtype: String,
    pub kind: String,
    pub author: String,
    pub contents: String,
    pub done: bool,
    pub rect: NormalizedRect,
    pub color: RgbColor,
}

pub(crate) fn invert_affine(m: [f32; 6]) -> [f32; 6] {
    let [a, b, c, d, e, f] = m;
    let det = a * d - b * c;
    if det.abs() < 1e-6 {
        return [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    }
    let inv = 1.0 / det;
    let ia = d * inv;
    let ib = -b * inv;
    let ic = -c * inv;
    let id = a * inv;
    [ia, ib, ic, id, -(ia * e + ic * f), -(ib * e + id * f)]
}

pub(crate) fn encode_pdf_text_string(s: &str) -> Object {
    if s.is_ascii() {
        lopdf::text_string(s)
    } else {
        let mut bytes = Vec::with_capacity(2 + s.len() * 2);
        bytes.extend_from_slice(&[0xFE, 0xFF]);
        for u in s.encode_utf16() {
            bytes.extend_from_slice(&u.to_be_bytes());
        }
        Object::String(bytes, StringFormat::Hexadecimal)
    }
}

fn decode_pdf_text_string(obj: &Object) -> String {
    let Object::String(bytes, _) = obj else {
        return String::new();
    };
    if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len() >= 2 {
        let mut u16s = Vec::with_capacity((bytes.len() - 2) / 2);
        let mut i = 2;
        while i + 1 < bytes.len() {
            u16s.push(u16::from_be_bytes([bytes[i], bytes[i + 1]]));
            i += 2;
        }
        return String::from_utf16_lossy(&u16s);
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    bytes.iter().map(|&b| b as char).collect()
}

fn num_f32(obj: &Object) -> Option<f32> {
    match obj {
        Object::Real(f) => Some(*f as f32),
        Object::Integer(i) => Some(*i as f32),
        _ => None,
    }
}

pub(crate) fn get_page_annots(
    doc: &Document,
    page_id: ObjectId,
) -> (Vec<Object>, Option<ObjectId>) {
    let Ok(pd) = doc.get_object(page_id).and_then(Object::as_dict) else {
        return (Vec::new(), None);
    };
    match pd.get(b"Annots").ok() {
        Some(Object::Array(arr)) => (arr.clone(), None),
        Some(Object::Reference(r)) => {
            let arr = doc
                .get_object(*r)
                .ok()
                .and_then(|o| o.as_array().ok())
                .cloned()
                .unwrap_or_default();
            (arr, Some(*r))
        }
        _ => (Vec::new(), None),
    }
}

pub(crate) fn set_page_annots(
    doc: &mut Document,
    page_id: ObjectId,
    annots_ref: Option<ObjectId>,
    annots: Vec<Object>,
) {
    if let Some(ref_id) = annots_ref {
        doc.objects.insert(ref_id, Object::Array(annots));
    } else if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
        pd.set("Annots", Object::Array(annots));
    }
}

/// List all non-link, non-widget, non-popup annotations (comments and drawings) across the PDF.
pub fn list_annotations(input: &Path) -> Result<Vec<DocumentAnnotation>> {
    let doc = crate::load::document(input)?;
    let pages = doc.get_pages();
    let mut out = Vec::new();

    for (page_num, page_id) in pages {
        let (annots, _) = get_page_annots(&doc, page_id);
        let (page_w, page_h) = displayed_size(&doc, page_id);
        let user_to_disp = invert_affine(displayed_to_user(&doc, page_id));

        for (annot_index, entry) in annots.iter().enumerate() {
            let dict = match entry {
                Object::Reference(r) => doc.get_object(*r).ok().and_then(|o| o.as_dict().ok()),
                Object::Dictionary(d) => Some(d),
                _ => None,
            };
            let Some(dict) = dict else { continue };

            let subtype = dict
                .get(b"Subtype")
                .ok()
                .and_then(|o| o.as_name().ok())
                .map(|n| String::from_utf8_lossy(n).into_owned())
                .unwrap_or_default();
            if matches!(subtype.as_str(), "Link" | "Widget" | "Popup" | "") {
                continue;
            }

            let raw_rect = dict
                .get(b"Rect")
                .ok()
                .and_then(|o| match o {
                    Object::Reference(r) => doc.get_object(*r).ok(),
                    other => Some(other),
                })
                .and_then(|o| o.as_array().ok());
            let Some(rect_arr) = raw_rect else { continue };
            if rect_arr.len() != 4 {
                continue;
            }
            let (Some(ux0), Some(uy0), Some(ux1), Some(uy1)) = (
                num_f32(&rect_arr[0]),
                num_f32(&rect_arr[1]),
                num_f32(&rect_arr[2]),
                num_f32(&rect_arr[3]),
            ) else {
                continue;
            };
            let (dx0, dy0) = mat_point(user_to_disp, ux0, uy0);
            let (dx1, dy1) = mat_point(user_to_disp, ux1, uy1);
            let min_x = dx0.min(dx1);
            let max_x = dx0.max(dx1);
            let min_y = dy0.min(dy1);
            let max_y = dy0.max(dy1);
            let nx = (min_x / page_w).clamp(0.0, 0.985);
            let ny = ((page_h - max_y) / page_h).clamp(0.0, 0.985);
            let nw = ((max_x - min_x) / page_w).clamp(0.015, (1.0 - nx).max(0.015));
            let nh = ((max_y - min_y) / page_h).clamp(0.015, (1.0 - ny).max(0.015));

            let contents = dict
                .get(b"Contents")
                .ok()
                .and_then(|o| match o {
                    Object::Reference(r) => doc.get_object(*r).ok(),
                    other => Some(other),
                })
                .map(decode_pdf_text_string)
                .unwrap_or_default();
            let author = dict
                .get(b"T")
                .ok()
                .and_then(|o| match o {
                    Object::Reference(r) => doc.get_object(*r).ok(),
                    other => Some(other),
                })
                .map(decode_pdf_text_string)
                .unwrap_or_default();

            let color = dict
                .get(b"C")
                .ok()
                .and_then(|o| o.as_array().ok())
                .and_then(|arr| {
                    if arr.len() >= 3 {
                        Some(RgbColor {
                            r: num_f32(&arr[0])?.clamp(0.0, 1.0),
                            g: num_f32(&arr[1])?.clamp(0.0, 1.0),
                            b: num_f32(&arr[2])?.clamp(0.0, 1.0),
                        })
                    } else {
                        None
                    }
                })
                .unwrap_or(RgbColor {
                    r: 0.98,
                    g: 0.78,
                    b: 0.14,
                });

            let state_done = dict
                .get(b"State")
                .ok()
                .map(decode_pdf_text_string)
                .is_some_and(|s| s.eq_ignore_ascii_case("Completed"));
            let pb_done = dict
                .get(b"PBState")
                .ok()
                .map(decode_pdf_text_string)
                .is_some_and(|s| s.eq_ignore_ascii_case("Done"));

            // Paperbat's own text-selection highlights keep the highlighted words in /Contents
            // for other PDF tools; the private flag marks them as markers, not comment threads.
            let pb_text_markup = dict
                .get(b"PBTextMarkup")
                .ok()
                .and_then(|o| match o {
                    Object::Reference(r) => doc.get_object(*r).ok(),
                    other => Some(other),
                })
                .and_then(|o| o.as_bool().ok())
                .unwrap_or(false);
            let is_comment = matches!(subtype.as_str(), "Text" | "FreeText" | "Caret")
                || (!contents.trim().is_empty() && !pb_text_markup);
            let kind = if is_comment { "comment" } else { "drawing" }.to_string();

            out.push(DocumentAnnotation {
                id: format!("p{page_num}-a{annot_index}"),
                page: page_num,
                annot_index,
                subtype,
                kind,
                author,
                contents,
                done: state_done || pb_done,
                rect: NormalizedRect {
                    x: nx,
                    y: ny,
                    width: nw,
                    height: nh,
                },
                color,
            });
        }
    }
    Ok(out)
}

/// Update an annotation's text content and/or done status.
pub fn update_annotation(
    input: &Path,
    page_1based: u32,
    annot_index: usize,
    contents: Option<&str>,
    done: Option<bool>,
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
    let (mut annots, annots_ref) = get_page_annots(&doc, page_id);
    if annot_index >= annots.len() {
        return Err(PdfError::InvalidInput(format!(
            "Annotation index {annot_index} out of range on page {page_1based}"
        )));
    }
    let apply = |dict: &mut lopdf::Dictionary| {
        if let Some(txt) = contents {
            dict.set("Contents", encode_pdf_text_string(txt));
        }
        if let Some(is_done) = done {
            dict.set("StateModel", lopdf::text_string("Marked"));
            dict.set(
                "State",
                lopdf::text_string(if is_done { "Completed" } else { "None" }),
            );
            dict.set(
                "PBState",
                lopdf::text_string(if is_done { "Done" } else { "Open" }),
            );
        }
    };
    match annots[annot_index].clone() {
        Object::Reference(r) => {
            if let Ok(d) = doc.get_object_mut(r).and_then(Object::as_dict_mut) {
                apply(d);
            } else {
                return Err(PdfError::InvalidInput(
                    "Annotation object is not a dictionary".into(),
                ));
            }
        }
        Object::Dictionary(mut d) => {
            apply(&mut d);
            annots[annot_index] = Object::Dictionary(d);
            set_page_annots(&mut doc, page_id, annots_ref, annots);
        }
        _ => {
            return Err(PdfError::InvalidInput(
                "Unsupported annotation object".into(),
            ));
        }
    }
    crate::save_doc_atomic(&mut doc, output)?;
    Ok(())
}

/// Delete an annotation from `/Annots` and remove the marked-content drawing it painted onto
/// the page, if any: the `/PBNote` sticky-note badge or a `/PBHl` highlight fill whose tag
/// matches the annotation's `/PBHlId`.
pub fn delete_annotation(
    input: &Path,
    page_1based: u32,
    annot_index: usize,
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
    let (mut annots, annots_ref) = get_page_annots(&doc, page_id);
    if annot_index >= annots.len() {
        return Err(PdfError::InvalidInput(format!(
            "Annotation index {annot_index} out of range on page {page_1based}"
        )));
    }
    let removed = annots.remove(annot_index);
    let removed_dict = match &removed {
        Object::Reference(r) => doc.get_object(*r).ok().and_then(|o| o.as_dict().ok()),
        Object::Dictionary(d) => Some(d),
        _ => None,
    };
    // Marked-content blocks painted for this annotation: the sticky-note badge (/PBNote) and
    // the burned-in highlight fill (/PBHl), each tagged with the annotation's own id.
    let strip_tags: Vec<(&[u8], String)> = removed_dict
        .map(|d| {
            [
                (b"PBNote".as_slice(), b"PBNoteId".as_slice()),
                (crate::annotate::HIGHLIGHT_MARKER_TAG, b"PBHlId".as_slice()),
            ]
            .into_iter()
            .filter_map(|(tag_name, key)| {
                d.get(key)
                    .ok()
                    .map(decode_pdf_text_string)
                    .filter(|s| !s.is_empty())
                    .map(|tag| (tag_name, tag))
            })
            .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    set_page_annots(&mut doc, page_id, annots_ref, annots);

    if !strip_tags.is_empty()
        && let Ok(content) = doc.get_and_decode_page_content(page_id)
    {
        let mut filtered = Vec::with_capacity(content.operations.len());
        let mut skip_depth: usize = 0;
        for op in content.operations {
            if skip_depth > 0 {
                if op.operator == "BDC" || op.operator == "BMC" {
                    skip_depth += 1;
                } else if op.operator == "EMC" {
                    skip_depth -= 1;
                }
                continue;
            }
            let is_tagged_block = op.operator == "BDC"
                && op
                    .operands
                    .first()
                    .and_then(|o| o.as_name().ok())
                    .zip(
                        op.operands
                            .get(1)
                            .and_then(|o| o.as_dict().ok())
                            .and_then(|d| d.get(b"Id").ok())
                            .map(decode_pdf_text_string),
                    )
                    .is_some_and(|(n, id)| {
                        strip_tags
                            .iter()
                            .any(|(tag_name, tag)| *tag_name == n && *tag == id)
                    });
            if is_tagged_block {
                skip_depth = 1;
                continue;
            }
            filtered.push(op);
        }
        let next_content = Content {
            operations: filtered,
        };
        let _ = doc.change_page_content(page_id, next_content.encode()?);
    }

    doc.prune_objects();
    crate::save_doc_atomic(&mut doc, output)?;
    Ok(())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct NormPoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CropMargins {
    /// Fractions of page dimensions to trim (0.0..=0.4)
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeaderFooterConfig {
    pub header_text: Option<String>,
    pub footer_text: Option<String>,
    pub include_page_numbers: bool,
    pub bates_prefix: Option<String>,
    pub bates_start: u32,
    pub font_size: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizeReport {
    pub info_removed: u32,
    pub xmp_streams_removed: u32,
    pub embedded_files_removed: u32,
    pub javascript_removed: u32,
    pub actions_removed: u32,
    pub piece_info_removed: u32,
    pub total_removed: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageDiffSummary {
    pub page_number: u32,
    pub status: String,
    pub added_lines: Vec<String>,
    pub removed_lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentDiffReport {
    pub pages_a: u32,
    pub pages_b: u32,
    pub pages_changed: usize,
    pub total_added_lines: usize,
    pub total_removed_lines: usize,
    pub pages: Vec<PageDiffSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompareReport {
    pub page_number: u32,
    pub pages_a: u32,
    pub pages_b: u32,
    pub diff_pixel_percent: f32,
    pub diff_png_bytes: Vec<u8>,
    pub added_lines: Vec<String>,
    pub removed_lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfSummary {
    pub word_count: usize,
    pub estimated_read_minutes: u32,
    pub page_count: u32,
    pub key_points: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemplateKind {
    Invoice,
    Resume,
    MeetingNotes,
    Flyer,
    CoverLetter,
    Proposal,
    Contract,
    Certificate,
}

fn page_box(doc: &Document, page_id: ObjectId) -> [f32; 4] {
    let mut current = Some(page_id);
    for _ in 0..16 {
        let Some(id) = current else { break };
        let Ok(Object::Dictionary(dict)) = doc.get_object(id) else {
            break;
        };
        if let Ok(mb) = dict.get(b"MediaBox") {
            let resolved = match mb {
                Object::Reference(r) => doc.get_object(*r).ok(),
                other => Some(other),
            };
            if let Some(Object::Array(arr)) = resolved
                && arr.len() == 4
            {
                let nums: Vec<f32> = arr
                    .iter()
                    .filter_map(|o| match o {
                        Object::Real(f) => Some(*f as f32),
                        Object::Integer(i) => Some(*i as f32),
                        _ => None,
                    })
                    .collect();
                if nums.len() == 4 {
                    return [nums[0], nums[1], nums[2], nums[3]];
                }
            }
        }
        current = dict.get(b"Parent").ok().and_then(|p| p.as_reference().ok());
    }
    [0.0, 0.0, 595.0, 842.0]
}

fn ensure_font(doc: &mut Document, page_id: ObjectId, bold: bool) -> Result<String> {
    let base = if bold { "Helvetica-Bold" } else { "Helvetica" };
    let key = if bold { "PBProB" } else { "PBPro" };
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => base, "Encoding" => "WinAnsiEncoding",
    });

    let mut resources = crate::edit_in_place::page_resources(doc, page_id);
    let mut fonts = match resources.get(b"Font").ok() {
        Some(Object::Reference(r)) => doc
            .get_object(*r)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .cloned()
            .unwrap_or_default(),
        Some(Object::Dictionary(d)) => d.clone(),
        _ => lopdf::Dictionary::new(),
    };
    fonts.set(key.as_bytes(), Object::Reference(font_id));
    resources.set("Font", Object::Dictionary(fonts));
    if let Ok(page_dict) = doc.get_object_mut(page_id).and_then(|o| o.as_dict_mut()) {
        page_dict.set("Resources", Object::Dictionary(resources));
    }
    Ok(key.to_string())
}

/// Strip hidden document metadata (`/Info` dictionary and `/Metadata` XMP streams across objects),
/// embedded files (`/EmbeddedFiles`, `/AF`, `/Collection`), JavaScript, auto-actions (`/OpenAction`,
/// `/AA`), and private application data (`/PieceInfo`, `/SpiderInfo`).
pub fn sanitize_pdf_deep(input: &Path, output: &Path) -> Result<SanitizeReport> {
    let mut doc = crate::load::document(input)?;
    let mut report = SanitizeReport::default();
    let mut to_remove_objs: Vec<ObjectId> = Vec::new();

    if let Some(info_ref) = doc.trailer.remove(b"Info") {
        if let Ok(id) = info_ref.as_reference() {
            to_remove_objs.push(id);
        }
        report.info_removed += 1;
    }

    let root_id = doc.trailer.get(b"Root").and_then(Object::as_reference).ok();
    if let Some(cat_id) = root_id {
        let mut names_ref: Option<ObjectId> = None;
        if let Ok(cat) = doc.get_object_mut(cat_id).and_then(Object::as_dict_mut) {
            if let Some(meta_ref) = cat.remove(b"Metadata") {
                if let Ok(id) = meta_ref.as_reference() {
                    to_remove_objs.push(id);
                }
                report.xmp_streams_removed += 1;
            }
            for key in [b"AF".as_slice(), b"Collection".as_slice()] {
                if let Some(val) = cat.remove(key) {
                    if let Ok(id) = val.as_reference() {
                        to_remove_objs.push(id);
                    }
                    report.embedded_files_removed += 1;
                }
            }
            for key in [b"OpenAction".as_slice(), b"AA".as_slice()] {
                if let Some(val) = cat.remove(key) {
                    if let Ok(id) = val.as_reference() {
                        to_remove_objs.push(id);
                    }
                    report.actions_removed += 1;
                }
            }
            for key in [b"PieceInfo".as_slice(), b"SpiderInfo".as_slice()] {
                if let Some(val) = cat.remove(key) {
                    if let Ok(id) = val.as_reference() {
                        to_remove_objs.push(id);
                    }
                    report.piece_info_removed += 1;
                }
            }
            if let Ok(names_obj) = cat.get_mut(b"Names") {
                match names_obj {
                    Object::Reference(id) => names_ref = Some(*id),
                    Object::Dictionary(names_dict) => {
                        if let Some(ef) = names_dict.remove(b"EmbeddedFiles") {
                            if let Ok(id) = ef.as_reference() {
                                to_remove_objs.push(id);
                            }
                            report.embedded_files_removed += 1;
                        }
                        if let Some(js) = names_dict.remove(b"JavaScript") {
                            if let Ok(id) = js.as_reference() {
                                to_remove_objs.push(id);
                            }
                            report.javascript_removed += 1;
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(nid) = names_ref
            && let Ok(names_dict) = doc.get_object_mut(nid).and_then(Object::as_dict_mut)
        {
            if let Some(ef) = names_dict.remove(b"EmbeddedFiles") {
                if let Ok(id) = ef.as_reference() {
                    to_remove_objs.push(id);
                }
                report.embedded_files_removed += 1;
            }
            if let Some(js) = names_dict.remove(b"JavaScript") {
                if let Ok(id) = js.as_reference() {
                    to_remove_objs.push(id);
                }
                report.javascript_removed += 1;
            }
        }
    }

    // Sweep remaining objects (pages, images, forms) for embedded XMP /Metadata, /PieceInfo, /AA, /AF.
    let all_ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
    for oid in all_ids {
        let Some(obj) = doc.objects.get_mut(&oid) else {
            continue;
        };
        let dict = match obj {
            Object::Dictionary(d) => d,
            Object::Stream(s) => &mut s.dict,
            _ => continue,
        };
        if let Some(meta_ref) = dict.remove(b"Metadata") {
            if let Ok(id) = meta_ref.as_reference() {
                to_remove_objs.push(id);
            }
            report.xmp_streams_removed += 1;
        }
        if let Some(pi_ref) = dict.remove(b"PieceInfo") {
            if let Ok(id) = pi_ref.as_reference() {
                to_remove_objs.push(id);
            }
            report.piece_info_removed += 1;
        }
        if let Some(aa_ref) = dict.remove(b"AA") {
            if let Ok(id) = aa_ref.as_reference() {
                to_remove_objs.push(id);
            }
            report.actions_removed += 1;
        }
        if let Some(af_ref) = dict.remove(b"AF") {
            if let Ok(id) = af_ref.as_reference() {
                to_remove_objs.push(id);
            }
            report.embedded_files_removed += 1;
        }
    }

    for id in to_remove_objs {
        doc.objects.remove(&id);
    }
    doc.prune_objects();

    report.total_removed = report.info_removed
        + report.xmp_streams_removed
        + report.embedded_files_removed
        + report.javascript_removed
        + report.actions_removed
        + report.piece_info_removed;

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(report)
}

/// Strip hidden document metadata, XMP streams, embedded files, JavaScript, auto-actions,
/// and private app data for privacy/redaction hygiene.
pub fn sanitize_metadata(input: &Path, output: &Path) -> Result<u32> {
    Ok(sanitize_pdf_deep(input, output)?.total_removed)
}

/// Embed a native PDF Sticky Note annotation (/Subtype /Text) + visible comment marker badge.
#[allow(clippy::too_many_arguments)]
pub fn add_sticky_note(
    input: &Path,
    page_1based: u32,
    author: &str,
    comment: &str,
    x_norm: f32,
    y_norm: f32,
    output: &Path,
) -> Result<()> {
    if comment.trim().is_empty() {
        return Err(PdfError::InvalidInput(
            "Comment text cannot be empty".into(),
        ));
    }
    let mut doc = crate::load::document(input)?;
    let pages = doc.get_pages();
    let total = pages.len() as u32;
    let Some(&page_id) = pages.get(&page_1based) else {
        return Err(PdfError::PageOutOfRange {
            page: page_1based,
            total,
        });
    };

    let (page_w, page_h) = displayed_size(&doc, page_id);
    let x_pt = x_norm.clamp(0.02, 0.95) * page_w;
    let y_pt = (page_h - y_norm.clamp(0.02, 0.95) * page_h - 18.0).max(8.0);

    let to_user = displayed_to_user(&doc, page_id);
    let (ax, ay) = mat_point(to_user, x_pt, y_pt);
    let (bx, by) = mat_point(to_user, x_pt + 18.0, y_pt + 18.0);
    let note_tag = format!(
        "PBNote-{}-{}",
        std::process::id(),
        NOTE_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let annot_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Text",
        "Rect" => vec![ax.min(bx).into(), ay.min(by).into(), ax.max(bx).into(), ay.max(by).into()],
        "Contents" => encode_pdf_text_string(comment),
        "T" => encode_pdf_text_string(if author.trim().is_empty() { "Paperbat" } else { author }),
        "Name" => "Comment",
        "C" => vec![1.0.into(), 0.82.into(), 0.12.into()],
        "PBNoteId" => lopdf::text_string(&note_tag),
    });

    // Attach to page's /Annots array
    let (mut annots, annots_ref) = get_page_annots(&doc, page_id);
    annots.push(Object::Reference(annot_id));
    set_page_annots(&mut doc, page_id, annots_ref, annots);

    // Also render a clean visible amber sticky-note icon badge wrapped in a marked-content tag
    let font = ensure_font(&mut doc, page_id, true)?;
    let mut content = begin_overlay(&doc, page_id)?;
    content.operations.push(Operation::new(
        "BDC",
        vec![
            Object::Name(b"PBNote".to_vec()),
            Object::Dictionary(dictionary! {
                "Id" => lopdf::text_string(&note_tag),
            }),
        ],
    ));
    content.operations.push(Operation::new(
        "rg",
        vec![0.98.into(), 0.78.into(), 0.14.into()],
    ));
    content.operations.push(Operation::new(
        "re",
        vec![x_pt.into(), y_pt.into(), 18.0.into(), 18.0.into()],
    ));
    content.operations.push(Operation::new("f", vec![]));
    content.operations.push(Operation::new(
        "RG",
        vec![0.62.into(), 0.42.into(), 0.04.into()],
    ));
    content
        .operations
        .push(Operation::new("w", vec![1.0.into()]));
    content.operations.push(Operation::new(
        "re",
        vec![x_pt.into(), y_pt.into(), 18.0.into(), 18.0.into()],
    ));
    content.operations.push(Operation::new("S", vec![]));
    content.operations.push(Operation::new("BT", vec![]));
    content.operations.push(Operation::new(
        "rg",
        vec![0.2.into(), 0.14.into(), 0.02.into()],
    ));
    content.operations.push(Operation::new(
        "Tf",
        vec![Object::Name(font.into_bytes()), 11.0.into()],
    ));
    content.operations.push(Operation::new(
        "Td",
        vec![(x_pt + 5.5).into(), (y_pt + 5.0).into()],
    ));
    content
        .operations
        .push(Operation::new("Tj", vec![winansi("!")]));
    content.operations.push(Operation::new("ET", vec![]));
    content.operations.push(Operation::new("EMC", vec![]));
    content.operations.push(Operation::new("Q", vec![]));

    doc.change_page_content(page_id, content.encode()?)?;
    crate::save_doc_atomic(&mut doc, output)?;
    Ok(())
}

/// Draw crisp multi-stroke vector freehand ink directly onto a PDF page.
pub fn add_freehand_ink(
    input: &Path,
    page_1based: u32,
    strokes: &[Vec<NormPoint>],
    stroke_width: f32,
    color: RgbColor,
    output: &Path,
) -> Result<()> {
    if strokes.is_empty() {
        return Err(PdfError::InvalidInput("No ink strokes provided".into()));
    }
    let mut doc = crate::load::document(input)?;
    let pages = doc.get_pages();
    let total = pages.len() as u32;
    let Some(&page_id) = pages.get(&page_1based) else {
        return Err(PdfError::PageOutOfRange {
            page: page_1based,
            total,
        });
    };

    let (page_w, page_h) = displayed_size(&doc, page_id);
    let c = color.clamp();
    let width = stroke_width.clamp(0.5, 16.0);

    let mut content = begin_overlay(&doc, page_id)?;
    content.operations.push(Operation::new(
        "RG",
        vec![c.r.into(), c.g.into(), c.b.into()],
    ));
    content
        .operations
        .push(Operation::new("w", vec![width.into()]));
    content.operations.push(Operation::new("J", vec![1.into()])); // round cap
    content.operations.push(Operation::new("j", vec![1.into()])); // round join

    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;

    for stroke in strokes {
        if stroke.len() < 2 {
            continue;
        }
        let first = stroke[0];
        let fx = first.x.clamp(0.0, 1.0) * page_w;
        let fy = (1.0 - first.y.clamp(0.0, 1.0)) * page_h;
        min_x = min_x.min(fx);
        max_x = max_x.max(fx);
        min_y = min_y.min(fy);
        max_y = max_y.max(fy);
        content
            .operations
            .push(Operation::new("m", vec![fx.into(), fy.into()]));
        for pt in &stroke[1..] {
            let px = pt.x.clamp(0.0, 1.0) * page_w;
            let py = (1.0 - pt.y.clamp(0.0, 1.0)) * page_h;
            min_x = min_x.min(px);
            max_x = max_x.max(px);
            min_y = min_y.min(py);
            max_y = max_y.max(py);
            content
                .operations
                .push(Operation::new("l", vec![px.into(), py.into()]));
        }
        content.operations.push(Operation::new("S", vec![]));
    }
    content.operations.push(Operation::new("Q", vec![]));

    doc.change_page_content(page_id, content.encode()?)?;

    if min_x <= max_x && min_y <= max_y {
        let pad = (width * 0.5).max(3.0);
        let to_user = displayed_to_user(&doc, page_id);
        let (ux0, uy0) = mat_point(to_user, (min_x - pad).max(0.0), (min_y - pad).max(0.0));
        let (ux1, uy1) = mat_point(
            to_user,
            (max_x + pad).min(page_w),
            (max_y + pad).min(page_h),
        );
        let annot_id = doc.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Ink",
            "Rect" => vec![ux0.min(ux1).into(), uy0.min(uy1).into(), ux0.max(ux1).into(), uy0.max(uy1).into()],
            "C" => vec![c.r.into(), c.g.into(), c.b.into()],
            "F" => 4i64,
        });
        let (mut annots, annots_ref) = get_page_annots(&doc, page_id);
        annots.push(Object::Reference(annot_id));
        set_page_annots(&mut doc, page_id, annots_ref, annots);
    }

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(())
}

/// Crop page margins via PDF /CropBox across all or selected pages.
pub fn crop_pages(
    input: &Path,
    margins: CropMargins,
    pages: Option<&[u32]>,
    output: &Path,
) -> Result<u32> {
    let mut doc = crate::load::document(input)?;
    let page_map = doc.get_pages();
    let target_set: Option<HashSet<u32>> = pages
        .filter(|p| !p.is_empty())
        .map(|p| p.iter().copied().collect());

    let mut cropped = 0u32;
    for (pnum, page_id) in page_map {
        if target_set.as_ref().is_some_and(|s| !s.contains(&pnum)) {
            continue;
        }
        let mb = page_box(&doc, page_id);
        let (left, top) = (margins.left.clamp(0.0, 0.4), margins.top.clamp(0.0, 0.4));
        let [x0, y0, x1, y1] = norm_rect_to_pdf(
            left,
            top,
            1.0 - left - margins.right.clamp(0.0, 0.4),
            1.0 - top - margins.bottom.clamp(0.0, 0.4),
            mb,
            page_rotation(&doc, page_id),
        );
        if x1 <= x0 + 20.0 || y1 <= y0 + 20.0 {
            return Err(PdfError::InvalidInput("Crop margins are too large".into()));
        }
        if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
            pd.set(
                "CropBox",
                Object::Array(vec![x0.into(), y0.into(), x1.into(), y1.into()]),
            );
            cropped += 1;
        }
    }

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(cropped)
}

/// Extract a single page (with optional uncommitted rotation delta) and crop both
/// `/CropBox` and `/MediaBox` to `rect` (normalized 0..=1 in displayed top-left space).
pub fn crop_page_to_rect(
    input: &Path,
    page_1based: u32,
    rect: crate::NormalizedRect,
    extra_rotation: i32,
    output: &Path,
) -> Result<()> {
    let x = if rect.x.is_finite() {
        rect.x.clamp(0.0, 0.99)
    } else {
        0.0
    };
    let y = if rect.y.is_finite() {
        rect.y.clamp(0.0, 0.99)
    } else {
        0.0
    };
    let w = if rect.width.is_finite() {
        rect.width.clamp(0.01, (1.0 - x).max(0.01))
    } else {
        (1.0 - x).max(0.01)
    };
    let h = if rect.height.is_finite() {
        rect.height.clamp(0.01, (1.0 - y).max(0.01))
    } else {
        (1.0 - y).max(0.01)
    };

    crate::organize::reorder_and_transform(
        input,
        &[crate::PageTransform {
            source_page: page_1based,
            rotate_delta: extra_rotation,
        }],
        output,
    )?;

    let mut doc = crate::load::document(output)?;
    let page_id = *doc
        .get_pages()
        .get(&1)
        .ok_or(PdfError::PageOutOfRange { page: 1, total: 0 })?;

    let vb = crate::edit_in_place::page_visible_box(&doc, page_id);
    let rot = crate::edit_in_place::page_rotation(&doc, page_id);
    let [mut x0, mut y0, mut x1, mut y1] = norm_rect_to_pdf(x, y, w, h, vb, rot);
    if x0 > x1 {
        std::mem::swap(&mut x0, &mut x1);
    }
    if y0 > y1 {
        std::mem::swap(&mut y0, &mut y1);
    }
    if x1 - x0 < 1.0 {
        x1 = x0 + 1.0;
    }
    if y1 - y0 < 1.0 {
        y1 = y0 + 1.0;
    }

    let box_obj = Object::Array(vec![x0.into(), y0.into(), x1.into(), y1.into()]);
    if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
        pd.set("CropBox", box_obj.clone());
        pd.set("MediaBox", box_obj);
    }

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(())
}

/// Add running headers, footers, page numbers ("Page N of M"), and sequential Bates numbering.
pub fn add_header_footer_bates(
    input: &Path,
    cfg: &HeaderFooterConfig,
    output: &Path,
) -> Result<u32> {
    let mut doc = crate::load::document(input)?;
    let page_list: Vec<(u32, ObjectId)> = doc.get_pages().into_iter().collect();
    let total = page_list.len() as u32;
    let size = cfg.font_size.clamp(7.0, 20.0);

    for (idx, (page_num, page_id)) in page_list.into_iter().enumerate() {
        let font = ensure_font(&mut doc, page_id, false)?;
        let (w, h) = displayed_size(&doc, page_id);

        let mut content = begin_overlay(&doc, page_id)?;

        let draw_ascii = |ops: &mut Vec<Operation>, text: String, x: f32, y: f32| {
            ops.push(Operation::new("BT", vec![]));
            ops.push(Operation::new(
                "rg",
                vec![0.25.into(), 0.25.into(), 0.3.into()],
            ));
            ops.push(Operation::new(
                "Tf",
                vec![Object::Name(font.as_bytes().to_vec()), size.into()],
            ));
            ops.push(Operation::new("Td", vec![x.into(), y.into()]));
            ops.push(Operation::new("Tj", vec![winansi(text)]));
            ops.push(Operation::new("ET", vec![]));
        };

        let draw_smart = |doc: &mut Document,
                          ops: &mut Vec<Operation>,
                          text: &str,
                          left_x: f32,
                          y: f32|
         -> Result<()> {
            let needs_uni = crate::edit_in_place::encode_winansi_lines_strict(text).is_none()
                || crate::rtl::has_rtl_chars(text);
            if needs_uni {
                let fb = crate::fonts::embed_unicode_fallback_text(
                    doc,
                    page_id,
                    &[text],
                    None,
                    false,
                    false,
                )?;
                let drawn_w = fb.line_widths_1000.first().copied().unwrap_or(0.0) / 1000.0 * size;
                let start_x = if crate::rtl::is_rtl_dominant(text) {
                    (w - drawn_w - 36.0).max(18.0)
                } else {
                    left_x
                };
                ops.push(Operation::new("BT", vec![]));
                ops.push(Operation::new(
                    "rg",
                    vec![0.25.into(), 0.25.into(), 0.3.into()],
                ));
                ops.push(Operation::new(
                    "Tf",
                    vec![Object::Name(fb.font_key.as_bytes().to_vec()), size.into()],
                ));
                if let Some(glyphs) = fb.lines.first() {
                    for sg in glyphs {
                        let gx = start_x + sg.x_offset_1000 / 1000.0 * size;
                        ops.push(Operation::new(
                            "Tm",
                            vec![
                                1.0.into(),
                                0.0.into(),
                                0.0.into(),
                                1.0.into(),
                                gx.into(),
                                y.into(),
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
                ops.push(Operation::new("ET", vec![]));
            } else {
                draw_ascii(ops, text.to_string(), left_x, y);
            }
            Ok(())
        };

        if let Some(ref hdr) = cfg.header_text
            && !hdr.trim().is_empty()
        {
            draw_smart(
                &mut doc,
                &mut content.operations,
                hdr.trim(),
                36.0,
                h - 26.0,
            )?;
        }

        if let Some(ref ftr) = cfg.footer_text
            && !ftr.trim().is_empty()
        {
            draw_smart(&mut doc, &mut content.operations, ftr.trim(), 36.0, 18.0)?;
        }

        if cfg.include_page_numbers {
            let label = format!("Page {page_num} of {total}");
            let est_w = label.len() as f32 * size * 0.52;
            draw_ascii(&mut content.operations, label, (w - est_w) * 0.5, 18.0);
        }

        if let Some(ref prefix) = cfg.bates_prefix
            && !prefix.trim().is_empty()
        {
            let bates = format!("{}{:06}", prefix.trim(), cfg.bates_start + idx as u32);
            let est_w = bates.len() as f32 * size * 0.56;
            draw_smart(
                &mut doc,
                &mut content.operations,
                &bates,
                (w - est_w - 32.0).max(18.0),
                18.0,
            )?;
        }

        content.operations.push(Operation::new("Q", vec![]));
        doc.change_page_content(page_id, content.encode()?)?;
    }

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(total)
}

/// Update standard PDF `/Info` document properties (Title, Author, Subject, Keywords).
pub fn update_metadata(
    input: &Path,
    title: Option<&str>,
    author: Option<&str>,
    subject: Option<&str>,
    keywords: Option<&str>,
    output: &Path,
) -> Result<()> {
    let mut doc = crate::load::document(input)?;
    let info_id = if let Ok(Object::Reference(id)) = doc.trailer.get(b"Info") {
        *id
    } else {
        let id = doc.add_object(dictionary! {});
        doc.trailer.set("Info", Object::Reference(id));
        id
    };

    if let Ok(Object::Dictionary(dict)) = doc.get_object_mut(info_id) {
        let apply = |d: &mut lopdf::Dictionary, key: &[u8], val: Option<&str>| {
            if let Some(v) = val {
                let trimmed = v.trim();
                if trimmed.is_empty() {
                    d.remove(key);
                } else {
                    d.set(key, encode_pdf_text_string(trimmed));
                }
            }
        };
        apply(dict, b"Title", title);
        apply(dict, b"Author", author);
        apply(dict, b"Subject", subject);
        apply(dict, b"Keywords", keywords);
    }

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(())
}

/// Visually and textually compare two PDFs on a given 1-based page (highlights changed pixels in magenta).
pub fn compare_pdfs(path_a: &Path, path_b: &Path, page_1based: u32) -> Result<CompareReport> {
    let doc_a = crate::load::document(path_a)?;
    let doc_b = crate::load::document(path_b)?;
    let pages_a = doc_a.get_pages().len() as u32;
    let pages_b = doc_b.get_pages().len() as u32;
    let page = page_1based.clamp(1, pages_a.min(pages_b).max(1));

    let ren_a = render_page_png(path_a, page.min(pages_a), 1.0)?;
    let ren_b = render_page_png(path_b, page.min(pages_b), 1.0)?;

    let img_a = image::load_from_memory(&ren_a.png_bytes)?.to_rgba8();
    let img_b = image::load_from_memory(&ren_b.png_bytes)?.to_rgba8();

    let w = img_a.width().max(img_b.width());
    let h = img_a.height().max(img_b.height());
    let mut diff_img = RgbaImage::new(w, h);

    let mut changed_pixels = 0u64;
    let total_pixels = (w as u64) * (h as u64);

    for y in 0..h {
        for x in 0..w {
            let pa = if x < img_a.width() && y < img_a.height() {
                *img_a.get_pixel(x, y)
            } else {
                Rgba([255, 255, 255, 255])
            };
            let pb = if x < img_b.width() && y < img_b.height() {
                *img_b.get_pixel(x, y)
            } else {
                Rgba([255, 255, 255, 255])
            };

            let delta = (pa[0] as i16 - pb[0] as i16).abs()
                + (pa[1] as i16 - pb[1] as i16).abs()
                + (pa[2] as i16 - pb[2] as i16).abs();

            if delta > 24 {
                changed_pixels += 1;
                diff_img.put_pixel(x, y, Rgba([235, 35, 115, 255]));
            } else {
                // Soften unchanged background so differences pop out unmistakably
                let r = ((pb[0] as u16 + 255) / 2) as u8;
                let g = ((pb[1] as u16 + 255) / 2) as u8;
                let b = ((pb[2] as u16 + 255) / 2) as u8;
                diff_img.put_pixel(x, y, Rgba([r, g, b, 255]));
            }
        }
    }

    let mut diff_png_bytes = Vec::new();
    DynamicImage::ImageRgba8(diff_img)
        .write_to(&mut Cursor::new(&mut diff_png_bytes), ImageFormat::Png)?;

    let text_a = extract_text(path_a, Some(&[page.min(pages_a)])).unwrap_or_default();
    let text_b = extract_text(path_b, Some(&[page.min(pages_b)])).unwrap_or_default();

    let set_a: HashSet<String> = text_a
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    let set_b: HashSet<String> = text_b
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();

    let added_lines: Vec<String> = set_b.difference(&set_a).take(25).cloned().collect();
    let removed_lines: Vec<String> = set_a.difference(&set_b).take(25).cloned().collect();

    let diff_pixel_percent = if total_pixels > 0 {
        (changed_pixels as f32 / total_pixels as f32) * 100.0
    } else {
        0.0
    };

    Ok(CompareReport {
        page_number: page,
        pages_a,
        pages_b,
        diff_pixel_percent,
        diff_png_bytes,
        added_lines,
        removed_lines,
    })
}

/// Produce a structured cross-page text diff across every page of two PDFs.
pub fn compare_pdfs_all_pages(path_a: &Path, path_b: &Path) -> Result<DocumentDiffReport> {
    let doc_a = crate::load::document(path_a)?;
    let doc_b = crate::load::document(path_b)?;
    let pages_a = doc_a.get_pages().len() as u32;
    let pages_b = doc_b.get_pages().len() as u32;
    let max_pages = pages_a.max(pages_b);

    let mut pages = Vec::with_capacity(max_pages as usize);
    let mut pages_changed = 0usize;
    let mut total_added_lines = 0usize;
    let mut total_removed_lines = 0usize;

    for p in 1..=max_pages {
        let lines_a: Vec<String> = if p <= pages_a {
            extract_text(path_a, Some(&[p]))
                .unwrap_or_default()
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        } else {
            Vec::new()
        };
        let lines_b: Vec<String> = if p <= pages_b {
            extract_text(path_b, Some(&[p]))
                .unwrap_or_default()
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        } else {
            Vec::new()
        };

        let set_a: HashSet<&str> = lines_a.iter().map(String::as_str).collect();
        let set_b: HashSet<&str> = lines_b.iter().map(String::as_str).collect();
        let added_lines: Vec<String> = lines_b
            .iter()
            .filter(|l| !set_a.contains(l.as_str()))
            .cloned()
            .collect();
        let removed_lines: Vec<String> = lines_a
            .iter()
            .filter(|l| !set_b.contains(l.as_str()))
            .cloned()
            .collect();

        let status = if p > pages_a {
            "added"
        } else if p > pages_b {
            "removed"
        } else if added_lines.is_empty() && removed_lines.is_empty() {
            "unchanged"
        } else {
            "modified"
        }
        .to_string();

        if status != "unchanged" {
            pages_changed += 1;
        }
        total_added_lines += added_lines.len();
        total_removed_lines += removed_lines.len();

        pages.push(PageDiffSummary {
            page_number: p,
            status,
            added_lines,
            removed_lines,
        });
    }

    Ok(DocumentDiffReport {
        pages_a,
        pages_b,
        pages_changed,
        total_added_lines,
        total_removed_lines,
        pages,
    })
}

/// 100% offline, zero-API extractive document summarizer in pure Rust (TF-weighted key sentences).
pub fn summarize_pdf(path: &Path, max_points: usize) -> Result<PdfSummary> {
    let doc = crate::load::document(path)?;
    let page_count = doc.get_pages().len() as u32;
    let raw = extract_text(path, None).unwrap_or_default();
    let words: Vec<&str> = raw.split_whitespace().collect();
    let word_count = words.len();
    let estimated_read_minutes = ((word_count as f32) / 210.0).ceil().max(1.0) as u32;

    let stop: HashSet<&str> = [
        "the", "and", "for", "that", "with", "this", "from", "have", "are", "was", "were", "will",
        "your", "into", "about", "yang", "dan", "untuk", "dari", "dengan", "pada", "adalah", "ini",
        "itu", "atau", "dalam",
    ]
    .into_iter()
    .collect();

    let mut freq: HashMap<String, usize> = HashMap::new();
    for w in &words {
        let clean: String = w
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        if clean.len() >= 4 && !stop.contains(clean.as_str()) {
            *freq.entry(clean).or_insert(0) += 1;
        }
    }

    let sentences: Vec<String> = raw
        .replace('\r', "\n")
        .split(['\n', '.', '!', '?'])
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| s.len() >= 24 && s.len() <= 260)
        .collect();

    let mut scored: Vec<(usize, usize, String)> = sentences
        .into_iter()
        .enumerate()
        .map(|(idx, s)| {
            let score: usize = s
                .split_whitespace()
                .map(|w| {
                    let clean: String = w
                        .chars()
                        .filter(|c| c.is_alphanumeric())
                        .collect::<String>()
                        .to_lowercase();
                    freq.get(&clean).copied().unwrap_or(0)
                })
                .sum();
            (idx, score, s)
        })
        .collect();

    scored.sort_by_key(|b| std::cmp::Reverse(b.1));
    let mut top: Vec<(usize, String)> = scored
        .into_iter()
        .take(max_points.clamp(1, 10))
        .map(|(idx, _, s)| (idx, s))
        .collect();
    // Restore original reading order
    top.sort_by_key(|(idx, _)| *idx);

    let key_points: Vec<String> = if top.is_empty() {
        vec!["Document contains minimal extractable text (possibly scanned images).".into()]
    } else {
        top.into_iter().map(|(_, s)| s).collect()
    };

    Ok(PdfSummary {
        word_count,
        estimated_read_minutes,
        page_count,
        key_points,
    })
}

/// Horizontal anchor for a deferred Unicode template text run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TemplateTextAlign {
    Left,
    Right,
    Center,
}

/// One Unicode (e.g. Arabic-script) template text run, deferred until the
/// document exists so an installed OS font can be embedded for it.
struct TemplateUnicodeRun {
    bold: bool,
    size: f32,
    anchor_x: f32,
    y: f32,
    color: (f32, f32, f32),
    align: TemplateTextAlign,
    text: String,
}

/// Left edge of a Unicode run for its anchor and measured width.
fn unicode_anchor_x(align: TemplateTextAlign, anchor_x: f32, width: f32) -> f32 {
    match align {
        TemplateTextAlign::Left => anchor_x,
        TemplateTextAlign::Right => anchor_x - width,
        TemplateTextAlign::Center => anchor_x - width * 0.5,
    }
}

struct TemplateCanvas {
    ops: Vec<Operation>,
    unicode_runs: Vec<TemplateUnicodeRun>,
    /// True for a translated template (ar/fa/ckb/kmr): runs that WinAnsi
    /// cannot represent go through the embedded-OS-font Unicode path.
    localized: bool,
    /// True for a right-to-left template (ar/fa/ckb; Kurmanji is written
    /// in Latin script and stays LTR, matching the UI manifest): every
    /// primitive mirrors horizontally around the page width, so the whole
    /// page reads right-to-left, not only its text (Stage 3 of #56).
    rtl: bool,
    page_w: f32,
}

const FONT_HEL: &str = "F1";
const FONT_HEL_B: &str = "F2";
const FONT_HEL_I: &str = "F3";
const FONT_TIM: &str = "F4";
const FONT_TIM_B: &str = "F5";
const FONT_TIM_I: &str = "F6";
const FONT_COU: &str = "F7";
const FONT_COU_B: &str = "F8";
const FONT_UNI: &str = "F9";
const FONT_UNI_B: &str = "F10";

impl TemplateCanvas {
    fn new() -> Self {
        Self {
            ops: Vec::new(),
            unicode_runs: Vec::new(),
            localized: false,
            rtl: false,
            page_w: 595.28,
        }
    }

    /// Mirror a point x around the page centre in RTL templates.
    fn mx(&self, x: f32) -> f32 {
        if self.rtl { self.page_w - x } else { x }
    }

    /// Mirror a rectangle's left edge (width unchanged) in RTL templates.
    fn mrx(&self, x: f32, w: f32) -> f32 {
        if self.rtl { self.page_w - x - w } else { x }
    }

    fn font_family_of(key: &str) -> (&'static str, bool) {
        match key {
            FONT_HEL_B => ("sans", true),
            FONT_HEL_I => ("sans", false),
            FONT_TIM => ("serif", false),
            FONT_TIM_B => ("serif", true),
            FONT_TIM_I => ("serif", false),
            FONT_COU => ("mono", false),
            FONT_COU_B => ("mono", true),
            _ => ("sans", false),
        }
    }

    fn measure(&self, font: &str, size: f32, text: &str) -> f32 {
        if text.chars().any(|c| ('\u{0600}'..='\u{06ff}').contains(&c)) {
            // Arabic-script estimate for wrapping localized templates:
            // joining letters are narrower than the Latin fallback width.
            let em: f32 = text
                .chars()
                .map(|c| match c {
                    ' ' => 260.0,
                    '0'..='9' => 556.0,
                    '\u{064b}'..='\u{0652}' | '\u{200c}' => 0.0,
                    _ => 500.0,
                })
                .sum();
            return em / 1000.0 * size;
        }
        let (fam, bold) = Self::font_family_of(font);
        crate::edit_in_place::estimate_text_width(text, size, fam, bold)
    }

    /// True when this run must use the embedded-OS-font Unicode path:
    /// a localized template and text WinAnsi cannot represent (Arabic
    /// script, Kurmanji ş/ğ, ...). Pure Latin runs keep the Type1 fonts.
    fn needs_unicode(&self, text: &str) -> bool {
        self.localized && crate::edit_in_place::encode_winansi_lines_strict(text).is_none()
    }

    fn set_fill(&mut self, c: (f32, f32, f32)) {
        self.ops.push(Operation::new(
            "rg",
            vec![c.0.into(), c.1.into(), c.2.into()],
        ));
    }

    fn set_stroke(&mut self, c: (f32, f32, f32)) {
        self.ops.push(Operation::new(
            "RG",
            vec![c.0.into(), c.1.into(), c.2.into()],
        ));
    }

    fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: (f32, f32, f32)) {
        let x = self.mrx(x, w);
        self.ops.push(Operation::new("q", vec![]));
        self.set_fill(c);
        self.ops.push(Operation::new(
            "re",
            vec![x.into(), y.into(), w.into(), h.into()],
        ));
        self.ops.push(Operation::new("f", vec![]));
        self.ops.push(Operation::new("Q", vec![]));
    }

    fn stroke_rect(&mut self, x: f32, y: f32, w: f32, h: f32, lw: f32, c: (f32, f32, f32)) {
        let x = self.mrx(x, w);
        self.ops.push(Operation::new("q", vec![]));
        self.set_stroke(c);
        self.ops.push(Operation::new("w", vec![lw.into()]));
        self.ops.push(Operation::new(
            "re",
            vec![x.into(), y.into(), w.into(), h.into()],
        ));
        self.ops.push(Operation::new("S", vec![]));
        self.ops.push(Operation::new("Q", vec![]));
    }

    #[allow(clippy::too_many_arguments)]
    fn rounded_rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        fill: Option<(f32, f32, f32)>,
        stroke: Option<((f32, f32, f32), f32)>,
    ) {
        let x = self.mrx(x, w);
        let rr = r.min(w * 0.45).min(h * 0.45).max(0.5);
        let k = rr * 0.552_284_7;
        let (x0, y0, x1, y1) = (x, y, x + w, y + h);
        self.ops.push(Operation::new("q", vec![]));
        if let Some(fc) = fill {
            self.set_fill(fc);
        }
        if let Some((sc, lw)) = stroke {
            self.set_stroke(sc);
            self.ops.push(Operation::new("w", vec![lw.into()]));
        }
        self.ops
            .push(Operation::new("m", vec![(x0 + rr).into(), y0.into()]));
        self.ops
            .push(Operation::new("l", vec![(x1 - rr).into(), y0.into()]));
        self.ops.push(Operation::new(
            "c",
            vec![
                (x1 - rr + k).into(),
                y0.into(),
                x1.into(),
                (y0 + rr - k).into(),
                x1.into(),
                (y0 + rr).into(),
            ],
        ));
        self.ops
            .push(Operation::new("l", vec![x1.into(), (y1 - rr).into()]));
        self.ops.push(Operation::new(
            "c",
            vec![
                x1.into(),
                (y1 - rr + k).into(),
                (x1 - rr + k).into(),
                y1.into(),
                (x1 - rr).into(),
                y1.into(),
            ],
        ));
        self.ops
            .push(Operation::new("l", vec![(x0 + rr).into(), y1.into()]));
        self.ops.push(Operation::new(
            "c",
            vec![
                (x0 + rr - k).into(),
                y1.into(),
                x0.into(),
                (y1 - rr + k).into(),
                x0.into(),
                (y1 - rr).into(),
            ],
        ));
        self.ops
            .push(Operation::new("l", vec![x0.into(), (y0 + rr).into()]));
        self.ops.push(Operation::new(
            "c",
            vec![
                x0.into(),
                (y0 + rr - k).into(),
                (x0 + rr - k).into(),
                y0.into(),
                (x0 + rr).into(),
                y0.into(),
            ],
        ));
        let paint = match (fill.is_some(), stroke.is_some()) {
            (true, true) => "B",
            (true, false) => "f",
            (false, true) => "S",
            (false, false) => "n",
        };
        self.ops.push(Operation::new(paint, vec![]));
        self.ops.push(Operation::new("Q", vec![]));
    }

    fn polygon(&mut self, pts: &[(f32, f32)], fill: (f32, f32, f32)) {
        if pts.len() < 3 {
            return;
        }
        let mirrored: Vec<(f32, f32)>;
        let pts: &[(f32, f32)] = if self.rtl {
            mirrored = pts.iter().map(|&(px, py)| (self.page_w - px, py)).collect();
            &mirrored
        } else {
            pts
        };
        self.ops.push(Operation::new("q", vec![]));
        self.set_fill(fill);
        self.ops
            .push(Operation::new("m", vec![pts[0].0.into(), pts[0].1.into()]));
        for &(px, py) in &pts[1..] {
            self.ops
                .push(Operation::new("l", vec![px.into(), py.into()]));
        }
        self.ops.push(Operation::new("h", vec![]));
        self.ops.push(Operation::new("f", vec![]));
        self.ops.push(Operation::new("Q", vec![]));
    }

    fn hline(&mut self, x0: f32, x1: f32, y: f32, lw: f32, c: (f32, f32, f32)) {
        let (x0, x1) = (self.mx(x0), self.mx(x1));
        self.ops.push(Operation::new("q", vec![]));
        self.set_stroke(c);
        self.ops.push(Operation::new("w", vec![lw.into()]));
        self.ops
            .push(Operation::new("m", vec![x0.into(), y.into()]));
        self.ops
            .push(Operation::new("l", vec![x1.into(), y.into()]));
        self.ops.push(Operation::new("S", vec![]));
        self.ops.push(Operation::new("Q", vec![]));
    }

    fn vline(&mut self, x: f32, y0: f32, y1: f32, lw: f32, c: (f32, f32, f32)) {
        let x = self.mx(x);
        self.ops.push(Operation::new("q", vec![]));
        self.set_stroke(c);
        self.ops.push(Operation::new("w", vec![lw.into()]));
        self.ops
            .push(Operation::new("m", vec![x.into(), y0.into()]));
        self.ops
            .push(Operation::new("l", vec![x.into(), y1.into()]));
        self.ops.push(Operation::new("S", vec![]));
        self.ops.push(Operation::new("Q", vec![]));
    }

    fn circle(
        &mut self,
        cx: f32,
        cy: f32,
        r: f32,
        fill: Option<(f32, f32, f32)>,
        stroke: Option<((f32, f32, f32), f32)>,
    ) {
        let cx = self.mx(cx);
        let k = r * 0.552_284_7;
        self.ops.push(Operation::new("q", vec![]));
        if let Some(fc) = fill {
            self.set_fill(fc);
        }
        if let Some((sc, lw)) = stroke {
            self.set_stroke(sc);
            self.ops.push(Operation::new("w", vec![lw.into()]));
        }
        self.ops
            .push(Operation::new("m", vec![(cx + r).into(), cy.into()]));
        self.ops.push(Operation::new(
            "c",
            vec![
                (cx + r).into(),
                (cy + k).into(),
                (cx + k).into(),
                (cy + r).into(),
                cx.into(),
                (cy + r).into(),
            ],
        ));
        self.ops.push(Operation::new(
            "c",
            vec![
                (cx - k).into(),
                (cy + r).into(),
                (cx - r).into(),
                (cy + k).into(),
                (cx - r).into(),
                cy.into(),
            ],
        ));
        self.ops.push(Operation::new(
            "c",
            vec![
                (cx - r).into(),
                (cy - k).into(),
                (cx - k).into(),
                (cy - r).into(),
                cx.into(),
                (cy - r).into(),
            ],
        ));
        self.ops.push(Operation::new(
            "c",
            vec![
                (cx + k).into(),
                (cy - r).into(),
                (cx + r).into(),
                (cy - k).into(),
                (cx + r).into(),
                cy.into(),
            ],
        ));
        let paint = match (fill.is_some(), stroke.is_some()) {
            (true, true) => "B",
            (true, false) => "f",
            (false, true) => "S",
            (false, false) => "n",
        };
        self.ops.push(Operation::new(paint, vec![]));
        self.ops.push(Operation::new("Q", vec![]));
    }

    fn seal_rosette(
        &mut self,
        cx: f32,
        cy: f32,
        outer_r: f32,
        inner_r: f32,
        points: usize,
        c: (f32, f32, f32),
    ) {
        let mut verts = Vec::with_capacity(points * 2);
        for i in 0..(points * 2) {
            let ang = (i as f32) * std::f32::consts::PI / (points as f32);
            let r = if i % 2 == 0 { outer_r } else { inner_r };
            verts.push((cx + r * ang.cos(), cy + r * ang.sin()));
        }
        self.polygon(&verts, c);
    }

    fn checkbox(&mut self, x: f32, y: f32, size: f32, checked: bool, accent: (f32, f32, f32)) {
        // Mirror the box position; the tick keeps its normal shape.
        let x = self.mrx(x, size);
        let rtl = self.rtl;
        self.rtl = false;
        if checked {
            self.rounded_rect(x, y, size, size, 1.8, Some(accent), None);
            self.ops.push(Operation::new("q", vec![]));
            self.set_stroke((1.0, 1.0, 1.0));
            self.ops.push(Operation::new("w", vec![1.2_f32.into()]));
            self.ops.push(Operation::new("J", vec![1i64.into()]));
            self.ops.push(Operation::new("j", vec![1i64.into()]));
            self.ops.push(Operation::new(
                "m",
                vec![(x + size * 0.22).into(), (y + size * 0.50).into()],
            ));
            self.ops.push(Operation::new(
                "l",
                vec![(x + size * 0.43).into(), (y + size * 0.28).into()],
            ));
            self.ops.push(Operation::new(
                "l",
                vec![(x + size * 0.78).into(), (y + size * 0.72).into()],
            ));
            self.ops.push(Operation::new("S", vec![]));
            self.ops.push(Operation::new("Q", vec![]));
        } else {
            self.rounded_rect(
                x,
                y,
                size,
                size,
                1.8,
                Some((1.0, 1.0, 1.0)),
                Some(((0.62, 0.67, 0.74), 0.8)),
            );
        }
        self.rtl = rtl;
    }

    #[allow(clippy::too_many_arguments)]
    fn text_raw(
        &mut self,
        font: &str,
        size: f32,
        x: f32,
        y: f32,
        c: (f32, f32, f32),
        text: &str,
        tc: f32,
    ) {
        let bytes = crate::edit_in_place::encode_winansi_bytes(text);
        self.ops.push(Operation::new("BT", vec![]));
        self.set_fill(c);
        self.ops
            .push(Operation::new("Tf", vec![font.into(), size.into()]));
        if tc.abs() > 0.001 {
            self.ops.push(Operation::new("Tc", vec![tc.into()]));
        }
        self.ops
            .push(Operation::new("Td", vec![x.into(), y.into()]));
        self.ops.push(Operation::new(
            "Tj",
            vec![Object::String(bytes, lopdf::StringFormat::Literal)],
        ));
        if tc.abs() > 0.001 {
            self.ops.push(Operation::new("Tc", vec![0.0.into()]));
        }
        self.ops.push(Operation::new("ET", vec![]));
    }

    fn text_left(&mut self, font: &str, size: f32, x: f32, y: f32, c: (f32, f32, f32), text: &str) {
        if self.rtl {
            // Mirrored: the start edge becomes the right edge.
            let x = self.mx(x);
            if self.needs_unicode(text) {
                let bold = Self::font_family_of(font).1;
                self.text_unicode_right(bold, size, x, y, c, text);
                return;
            }
            let w = self.measure(font, size, text);
            self.text_raw(font, size, x - w, y, c, text, 0.0);
            return;
        }
        if self.needs_unicode(text) {
            let bold = Self::font_family_of(font).1;
            self.text_unicode_left(bold, size, x, y, c, text);
            return;
        }
        self.text_raw(font, size, x, y, c, text, 0.0);
    }

    fn text_right(
        &mut self,
        font: &str,
        size: f32,
        x_right: f32,
        y: f32,
        c: (f32, f32, f32),
        text: &str,
    ) {
        if self.rtl {
            let x = self.mx(x_right);
            if self.needs_unicode(text) {
                let bold = Self::font_family_of(font).1;
                self.text_unicode_left(bold, size, x, y, c, text);
                return;
            }
            self.text_raw(font, size, x, y, c, text, 0.0);
            return;
        }
        if self.needs_unicode(text) {
            let bold = Self::font_family_of(font).1;
            self.text_unicode_right(bold, size, x_right, y, c, text);
            return;
        }
        let w = self.measure(font, size, text);
        self.text_raw(font, size, x_right - w, y, c, text, 0.0);
    }

    fn text_center(
        &mut self,
        font: &str,
        size: f32,
        cx: f32,
        y: f32,
        c: (f32, f32, f32),
        text: &str,
    ) {
        let cx = self.mx(cx);
        if self.needs_unicode(text) {
            let bold = Self::font_family_of(font).1;
            self.text_unicode_center(bold, size, cx, y, c, text);
            return;
        }
        let w = self.measure(font, size, text);
        self.text_raw(font, size, cx - w * 0.5, y, c, text, 0.0);
    }

    #[allow(clippy::too_many_arguments)]
    fn text_center_tracked(
        &mut self,
        font: &str,
        size: f32,
        cx: f32,
        y: f32,
        c: (f32, f32, f32),
        text: &str,
        tc: f32,
    ) {
        let cx = self.mx(cx);
        if self.needs_unicode(text) {
            // Letter-tracking would break Arabic joining; centre plainly.
            let bold = Self::font_family_of(font).1;
            self.text_unicode_center(bold, size, cx, y, c, text);
            return;
        }
        let extra = if text.chars().count() > 1 {
            tc * (text.chars().count() - 1) as f32
        } else {
            0.0
        };
        let w = self.measure(font, size, text) + extra;
        self.text_raw(font, size, cx - w * 0.5, y, c, text, tc);
    }

    fn eyebrow(&mut self, font: &str, size: f32, x: f32, y: f32, c: (f32, f32, f32), text: &str) {
        if self.rtl {
            let x = self.mx(x);
            if self.needs_unicode(text) {
                let bold = Self::font_family_of(font).1;
                self.text_unicode_right(bold, size, x, y, c, text);
                return;
            }
            let w = self.measure(font, size, text);
            self.text_raw(font, size, x - w, y, c, text, 0.0);
            return;
        }
        if self.needs_unicode(text) {
            let bold = Self::font_family_of(font).1;
            self.text_unicode_left(bold, size, x, y, c, text);
            return;
        }
        self.text_raw(font, size, x, y, c, text, 1.15);
    }

    /// Record a Unicode text run anchored at its left edge (drawn later,
    /// once an installed OS font is embedded; see `finalize_unicode`).
    #[allow(clippy::too_many_arguments)]
    fn text_unicode_left(
        &mut self,
        bold: bool,
        size: f32,
        x: f32,
        y: f32,
        c: (f32, f32, f32),
        text: &str,
    ) {
        self.unicode_runs.push(TemplateUnicodeRun {
            bold,
            size,
            anchor_x: x,
            y,
            color: c,
            align: TemplateTextAlign::Left,
            text: text.to_string(),
        });
    }

    /// Record a Unicode text run anchored at its right edge, the natural
    /// anchor for right-to-left template text.
    #[allow(clippy::too_many_arguments)]
    fn text_unicode_right(
        &mut self,
        bold: bool,
        size: f32,
        x_right: f32,
        y: f32,
        c: (f32, f32, f32),
        text: &str,
    ) {
        self.unicode_runs.push(TemplateUnicodeRun {
            bold,
            size,
            anchor_x: x_right,
            y,
            color: c,
            align: TemplateTextAlign::Right,
            text: text.to_string(),
        });
    }

    /// Record a Unicode text run centred on `cx`.
    #[allow(clippy::too_many_arguments)]
    fn text_unicode_center(
        &mut self,
        bold: bool,
        size: f32,
        cx: f32,
        y: f32,
        c: (f32, f32, f32),
        text: &str,
    ) {
        self.unicode_runs.push(TemplateUnicodeRun {
            bold,
            size,
            anchor_x: cx,
            y,
            color: c,
            align: TemplateTextAlign::Center,
            text: text.to_string(),
        });
    }

    /// Embed an installed OS TrueType font (Type0 Identity-H, subsetted,
    /// via `fonts.rs`) for every recorded Unicode run and append its glyph
    /// operations, returning the `(resource key, font object)` pairs to add
    /// to the page resources. No font is bundled with Paperbat: when no
    /// installed embeddable font covers the text this returns a clear error
    /// and nothing is written. With no Unicode runs it is a no-op, so the
    /// existing English/LTR templates stay byte-identical.
    fn finalize_unicode(&mut self, doc: &mut Document) -> Result<Vec<(&'static str, ObjectId)>> {
        if self.unicode_runs.is_empty() {
            return Ok(Vec::new());
        }
        let runs = std::mem::take(&mut self.unicode_runs);
        let mut fonts = Vec::new();
        for bold in [false, true] {
            let group: Vec<&TemplateUnicodeRun> = runs.iter().filter(|r| r.bold == bold).collect();
            if group.is_empty() {
                continue;
            }
            let key = if bold { FONT_UNI_B } else { FONT_UNI };
            let lines: Vec<&str> = group.iter().map(|r| r.text.as_str()).collect();
            let (type0_id, fb) = crate::fonts::build_unicode_fallback_font_obj(
                doc,
                &lines,
                None,
                bold,
                false,
                key.to_string(),
            )?;
            for (run, (glyphs, width_1000)) in group
                .iter()
                .zip(fb.lines.iter().zip(fb.line_widths_1000.iter()))
            {
                let width = width_1000 / 1000.0 * run.size;
                let start_x = unicode_anchor_x(run.align, run.anchor_x, width);
                self.ops.push(Operation::new("BT", vec![]));
                self.set_fill(run.color);
                self.ops.push(Operation::new(
                    "Tf",
                    vec![Object::Name(key.as_bytes().to_vec()), run.size.into()],
                ));
                for sg in glyphs {
                    let gx = start_x + sg.x_offset_1000 / 1000.0 * run.size;
                    self.ops.push(Operation::new(
                        "Tm",
                        vec![
                            1.0.into(),
                            0.0.into(),
                            0.0.into(),
                            1.0.into(),
                            gx.into(),
                            run.y.into(),
                        ],
                    ));
                    self.ops.push(Operation::new(
                        "Tj",
                        vec![Object::String(
                            sg.cid.to_be_bytes().to_vec(),
                            lopdf::StringFormat::Hexadecimal,
                        )],
                    ));
                }
                self.ops.push(Operation::new("ET", vec![]));
            }
            fonts.push((key, type0_id));
        }
        Ok(fonts)
    }

    fn wrap_text(&self, font: &str, size: f32, text: &str, max_w: f32) -> Vec<String> {
        let mut lines = Vec::new();
        let mut cur = String::new();
        for word in text.split_whitespace() {
            let cand = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{cur} {word}")
            };
            if !cur.is_empty() && self.measure(font, size, &cand) > max_w {
                lines.push(cur);
                cur = word.to_string();
            } else {
                cur = cand;
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        lines
    }
}

/// Generate clean, print-grade pure-Rust PDF templates across 8 business, career, legal & event layouts.
pub fn create_template_pdf(kind: TemplateKind, output: &Path) -> Result<()> {
    create_template_pdf_localized(kind, output, "en")
}

/// Generate a built-in template in the UI language (Stage 2 of #56).
/// Arabic, Persian, Sorani, Kurmanji and Russian are fully translated and drawn
/// through the embedded-OS-font Unicode path from Stage 1; every other
/// locale falls back to the complete English template, byte-identical to
/// [`create_template_pdf`], never a half-translated mix. Right-to-left
/// locales (ar/fa/ckb) also mirror the whole page layout (Stage 3 of
/// #56): sidebar, columns, tables and anchors read right-to-left.
/// Kurmanji is Latin-script and keeps the LTR layout, as in the UI.
pub fn create_template_pdf_localized(
    kind: TemplateKind,
    output: &Path,
    locale: &str,
) -> Result<()> {
    create_template_pdf_inner(kind, output, locale)
}

fn create_template_pdf_inner(kind: TemplateKind, output: &Path, locale: &str) -> Result<()> {
    let s = crate::template_strings::TemplateStrings::for_locale(locale);
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();

    let mk_font = |doc: &mut Document, base: &str| {
        doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => base,
            "Encoding" => "WinAnsiEncoding",
        })
    };
    let f1 = mk_font(&mut doc, "Helvetica");
    let f2 = mk_font(&mut doc, "Helvetica-Bold");
    let f3 = mk_font(&mut doc, "Helvetica-Oblique");
    let f4 = mk_font(&mut doc, "Times-Roman");
    let f5 = mk_font(&mut doc, "Times-Bold");
    let f6 = mk_font(&mut doc, "Times-Italic");
    let f7 = mk_font(&mut doc, "Courier");
    let f8 = mk_font(&mut doc, "Courier-Bold");
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! {
            "F1" => f1, "F2" => f2, "F3" => f3, "F4" => f4,
            "F5" => f5, "F6" => f6, "F7" => f7, "F8" => f8,
        },
    });

    let ink = (0.094, 0.094, 0.110);
    let slate = (0.310, 0.345, 0.404);
    let muted = (0.455, 0.490, 0.545);
    let rule = (0.886, 0.902, 0.925);
    let surface = (0.973, 0.980, 0.988);
    let zebra = (0.984, 0.988, 0.992);

    let (page_w, page_h) = match kind {
        TemplateKind::Certificate => (841.89_f32, 595.28_f32),
        _ => (595.28_f32, 841.89_f32),
    };

    let mut cv = TemplateCanvas::new();
    cv.localized = s.is_localized();
    cv.rtl = s.is_rtl();
    cv.page_w = page_w;
    let title: &'static str;

    match kind {
        TemplateKind::Invoice => {
            title = s.t("Invoice INV-2026-001");
            let accent = (0.745, 0.071, 0.235);
            let accent_tint = (0.996, 0.949, 0.957);
            let mx = 48.0_f32;
            let cw = page_w - mx * 2.0;

            cv.fill_rect(0.0, page_h - 5.0, page_w, 5.0, accent);
            cv.rounded_rect(mx, 742.0, 34.0, 34.0, 7.0, Some(accent), None);
            cv.text_center(
                FONT_HEL_B,
                14.0,
                mx + 17.0,
                754.0,
                (1.0, 1.0, 1.0),
                s.t("NS"),
            );
            cv.text_left(
                FONT_HEL_B,
                15.0,
                mx + 44.0,
                761.0,
                ink,
                s.t("Northstar Studio LLC"),
            );
            cv.text_left(
                FONT_HEL,
                8.8,
                mx + 44.0,
                747.0,
                muted,
                s.t("Design & Software Engineering"),
            );

            cv.text_right(
                FONT_HEL_B,
                28.0,
                page_w - mx,
                754.0,
                (0.06, 0.09, 0.16),
                s.t("INVOICE"),
            );
            cv.rounded_rect(
                page_w - mx - 76.0,
                725.0,
                76.0,
                18.0,
                9.0,
                Some(accent_tint),
                Some((accent, 0.6)),
            );
            cv.text_center(
                FONT_HEL_B,
                7.5,
                page_w - mx - 38.0,
                731.0,
                accent,
                s.t("DUE IN 30 DAYS"),
            );

            cv.text_right(
                FONT_COU_B,
                9.0,
                page_w - mx,
                704.0,
                ink,
                s.t("INV-2026-001"),
            );
            cv.text_right(
                FONT_HEL,
                8.5,
                page_w - mx - 88.0,
                704.0,
                muted,
                s.t("Invoice #"),
            );
            cv.text_right(
                FONT_HEL,
                8.8,
                page_w - mx,
                690.0,
                ink,
                s.t("December 24, 2026"),
            );
            cv.text_right(
                FONT_HEL,
                8.5,
                page_w - mx - 88.0,
                690.0,
                muted,
                s.t("Issued"),
            );
            cv.text_right(
                FONT_HEL_B,
                8.8,
                page_w - mx,
                676.0,
                ink,
                s.t("January 23, 2027"),
            );
            cv.text_right(
                FONT_HEL,
                8.5,
                page_w - mx - 88.0,
                676.0,
                muted,
                s.t("Due Date"),
            );

            // Bill From / Bill To card
            cv.rounded_rect(mx, 586.0, cw, 74.0, 6.0, Some(surface), Some((rule, 0.6)));
            cv.vline(mx + cw * 0.5, 598.0, 648.0, 0.6, rule);
            cv.eyebrow(FONT_HEL_B, 7.2, mx + 16.0, 642.0, accent, s.t("BILL FROM"));
            cv.text_left(
                FONT_HEL_B,
                10.0,
                mx + 16.0,
                626.0,
                ink,
                s.t("Northstar Studio LLC"),
            );
            cv.text_left(
                FONT_HEL,
                8.8,
                mx + 16.0,
                613.0,
                slate,
                s.t("240 Market Street, Suite 400"),
            );
            cv.text_left(
                FONT_HEL,
                8.8,
                mx + 16.0,
                600.0,
                slate,
                s.t("billing@northstar.studio  •  Tax ID 45-910283"),
            );

            let rx = mx + cw * 0.5 + 16.0;
            cv.eyebrow(FONT_HEL_B, 7.2, rx, 642.0, accent, s.t("BILL TO"));
            cv.text_left(
                FONT_HEL_B,
                10.0,
                rx,
                626.0,
                ink,
                s.t("Meridian Product Group"),
            );
            cv.text_left(
                FONT_HEL,
                8.8,
                rx,
                613.0,
                slate,
                s.t("Attn: Accounts Payable"),
            );
            cv.text_left(
                FONT_HEL,
                8.8,
                rx,
                600.0,
                slate,
                s.t("ap@meridian.example  •  PO-8841"),
            );

            // Line items table
            let ty = 554.0_f32;
            let col_qty = mx + cw * 0.62;
            let col_rate = mx + cw * 0.80;
            let col_amt = page_w - mx - 12.0;
            cv.rounded_rect(mx, ty - 22.0, cw, 24.0, 4.0, Some((0.06, 0.09, 0.16)), None);
            cv.eyebrow(
                FONT_HEL_B,
                7.3,
                mx + 12.0,
                ty - 13.0,
                (1.0, 1.0, 1.0),
                s.t("DESCRIPTION"),
            );
            cv.text_right(
                FONT_HEL_B,
                7.3,
                col_qty,
                ty - 13.0,
                (1.0, 1.0, 1.0),
                s.t("QTY"),
            );
            cv.text_right(
                FONT_HEL_B,
                7.3,
                col_rate,
                ty - 13.0,
                (1.0, 1.0, 1.0),
                s.t("RATE"),
            );
            cv.text_right(
                FONT_HEL_B,
                7.3,
                col_amt,
                ty - 13.0,
                (1.0, 1.0, 1.0),
                s.t("AMOUNT"),
            );

            let rows = [
                (
                    s.t("Core Architecture & Systems Audit"),
                    s.t("Review, profiling, and roadmap deliverable"),
                    "1",
                    s.t("$1,800.00"),
                    s.t("$1,800.00"),
                ),
                (
                    s.t("Desktop UI Redesign & Component Kit"),
                    s.t("Responsive dark/light layouts and icons"),
                    "1",
                    s.t("$1,250.00"),
                    s.t("$1,250.00"),
                ),
                (
                    s.t("Performance Tuning & QA Sprint"),
                    s.t("Automated test coverage and release checks"),
                    s.t("8 hrs"),
                    s.t("$120.00"),
                    s.t("$960.00"),
                ),
                (
                    s.t("Documentation & Team Handoff"),
                    s.t("Runbooks, build guide, and Q&A session"),
                    "1",
                    s.t("$400.00"),
                    s.t("$400.00"),
                ),
            ];
            let mut ry = ty - 22.0;
            for (i, (item, sub, qty, rate, amt)) in rows.iter().enumerate() {
                let rh = 44.0;
                ry -= rh;
                if i % 2 == 1 {
                    cv.fill_rect(mx, ry, cw, rh, zebra);
                }
                cv.hline(mx, mx + cw, ry, 0.5, rule);
                cv.text_left(FONT_HEL_B, 9.6, mx + 12.0, ry + 24.0, ink, item);
                cv.text_left(FONT_HEL, 8.2, mx + 12.0, ry + 11.0, muted, sub);
                cv.text_right(FONT_HEL, 9.2, col_qty, ry + 19.0, slate, qty);
                cv.text_right(FONT_HEL, 9.2, col_rate, ry + 19.0, slate, rate);
                cv.text_right(FONT_HEL_B, 9.4, col_amt, ry + 19.0, ink, amt);
            }

            // Totals summary
            let sum_x = page_w - mx - 210.0;
            let mut sy = ry - 26.0;
            cv.text_left(FONT_HEL, 9.2, sum_x, sy, muted, s.t("Subtotal"));
            cv.text_right(FONT_HEL, 9.4, col_amt, sy, ink, s.t("$4,410.00"));
            sy -= 18.0;
            cv.text_left(FONT_HEL, 9.2, sum_x, sy, muted, s.t("Tax (10%)"));
            cv.text_right(FONT_HEL, 9.4, col_amt, sy, ink, s.t("$441.00"));
            sy -= 18.0;
            cv.text_left(FONT_HEL, 9.2, sum_x, sy, muted, s.t("Credits / Discount"));
            cv.text_right(
                FONT_HEL,
                9.4,
                col_amt,
                sy,
                (0.05, 0.58, 0.42),
                s.t("-$151.00"),
            );
            sy -= 34.0;
            cv.rounded_rect(
                sum_x - 10.0,
                sy,
                220.0,
                28.0,
                5.0,
                Some(accent_tint),
                Some((accent, 0.8)),
            );
            cv.text_left(FONT_HEL_B, 10.0, sum_x, sy + 10.0, accent, s.t("TOTAL DUE"));
            cv.text_right(
                FONT_HEL_B,
                12.5,
                col_amt,
                sy + 9.0,
                (0.06, 0.09, 0.16),
                s.t("$4,700.00"),
            );

            // Notes & footer
            cv.eyebrow(
                FONT_HEL_B,
                7.2,
                mx,
                ry - 24.0,
                muted,
                s.t("PAYMENT INSTRUCTIONS"),
            );
            cv.text_left(
                FONT_HEL,
                8.6,
                mx,
                ry - 39.0,
                slate,
                s.t("Bank Transfer: Meridian National Bank"),
            );
            cv.text_left(
                FONT_COU,
                8.2,
                mx,
                ry - 52.0,
                slate,
                s.t("ACCT 0042-8819-3320  |  SWIFT MNBAUS33"),
            );
            cv.text_left(
                FONT_HEL,
                8.6,
                mx,
                ry - 66.0,
                muted,
                s.t("Reference INV-2026-001 on your payment."),
            );

            cv.hline(mx, page_w - mx, 66.0, 0.6, rule);
            cv.text_left(
                FONT_HEL,
                8.0,
                mx,
                50.0,
                muted,
                s.t("Thank you for your business. Questions? Reply to billing@northstar.studio."),
            );
            cv.text_right(FONT_HEL, 8.0, page_w - mx, 50.0, muted, s.t("Page 1 of 1"));
        }

        TemplateKind::Resume => {
            title = s.t("Resume - Alex Rivera");
            let navy = (0.118, 0.227, 0.541);
            let tint = (0.937, 0.965, 1.0);
            let side_w = 192.0_f32;
            let main_x = side_w + 26.0;
            let main_r = page_w - 42.0;
            let main_w = main_r - main_x;

            // Left sidebar background
            cv.fill_rect(0.0, 0.0, side_w, page_h, surface);
            cv.fill_rect(0.0, page_h - 6.0, page_w, 6.0, navy);
            cv.vline(side_w, 0.0, page_h - 6.0, 0.7, rule);

            // Sidebar header monogram
            cv.circle(46.0, 774.0, 22.0, Some(navy), None);
            cv.text_center(FONT_HEL_B, 14.0, 46.0, 769.0, (1.0, 1.0, 1.0), s.t("AR"));
            cv.text_left(FONT_HEL_B, 11.5, 76.0, 778.0, ink, s.t("Alex Rivera"));
            cv.text_left(FONT_HEL, 8.2, 76.0, 764.0, navy, s.t("Staff Engineer"));

            // Sidebar sections
            let sx = 24.0;
            let sw = side_w - 48.0;
            let mut sy = 716.0;
            cv.eyebrow(FONT_HEL_B, 7.3, sx, sy, navy, s.t("CONTACT"));
            cv.hline(sx, sx + sw, sy - 6.0, 0.9, navy);
            for line in [
                s.t("alex.rivera@example.com"),
                s.t("+1 (415) 555-0194"),
                s.t("github.com/alexrivera"),
                s.t("San Francisco, CA"),
            ] {
                sy -= 16.0;
                cv.text_left(FONT_HEL, 8.3, sx, sy, slate, line);
            }

            sy -= 30.0;
            cv.eyebrow(FONT_HEL_B, 7.3, sx, sy, navy, s.t("CORE SKILLS"));
            cv.hline(sx, sx + sw, sy - 6.0, 0.9, navy);
            let skills = [
                (s.t("Rust & Systems"), 0.95_f32),
                (s.t("Distributed APIs"), 0.90),
                (s.t("TypeScript / Web"), 0.82),
                (s.t("SQL & Storage"), 0.85),
                (s.t("CI/CD & Linux"), 0.88),
            ];
            for (name, pct) in skills {
                sy -= 20.0;
                cv.text_left(FONT_HEL_B, 8.1, sx, sy, ink, name);
                sy -= 7.0;
                cv.rounded_rect(sx, sy, sw, 4.0, 2.0, Some((0.86, 0.90, 0.95)), None);
                cv.rounded_rect(sx, sy, sw * pct, 4.0, 2.0, Some(navy), None);
            }

            sy -= 30.0;
            cv.eyebrow(FONT_HEL_B, 7.3, sx, sy, navy, s.t("TOOLKIT"));
            cv.hline(sx, sx + sw, sy - 6.0, 0.9, navy);
            let pills = [
                "Tokio",
                "PostgreSQL",
                "Docker",
                "Tauri",
                "WASM",
                "gRPC",
                "Redis",
                "Git",
            ];
            let mut px = sx;
            let mut py = sy - 24.0;
            for p in pills {
                let pw = cv.measure(FONT_HEL, 7.4, p) + 12.0;
                if px + pw > sx + sw {
                    px = sx;
                    py -= 19.0;
                }
                cv.rounded_rect(
                    px,
                    py,
                    pw,
                    14.0,
                    3.0,
                    Some(tint),
                    Some(((0.76, 0.84, 0.97), 0.5)),
                );
                cv.text_center(FONT_HEL, 7.4, px + pw * 0.5, py + 4.3, navy, p);
                px += pw + 5.0;
            }

            sy = py - 28.0;
            cv.eyebrow(FONT_HEL_B, 7.3, sx, sy, navy, s.t("EDUCATION"));
            cv.hline(sx, sx + sw, sy - 6.0, 0.9, navy);
            cv.text_left(
                FONT_HEL_B,
                8.8,
                sx,
                sy - 22.0,
                ink,
                s.t("B.S. Computer Science"),
            );
            cv.text_left(
                FONT_HEL,
                8.0,
                sx,
                sy - 35.0,
                slate,
                s.t("University of California"),
            );
            cv.text_left(FONT_HEL_I, 7.8, sx, sy - 47.0, muted, "2016 - 2020");

            sy -= 78.0;
            cv.eyebrow(FONT_HEL_B, 7.3, sx, sy, navy, s.t("LANGUAGES"));
            cv.hline(sx, sx + sw, sy - 6.0, 0.9, navy);
            cv.text_left(
                FONT_HEL,
                8.2,
                sx,
                sy - 21.0,
                slate,
                s.t("English  •  Native"),
            );
            cv.text_left(
                FONT_HEL,
                8.2,
                sx,
                sy - 35.0,
                slate,
                s.t("Spanish  •  Professional"),
            );

            // Main right column
            cv.text_left(FONT_HEL_B, 24.0, main_x, 774.0, ink, s.t("ALEX RIVERA"));
            cv.text_left(
                FONT_HEL,
                11.2,
                main_x,
                756.0,
                navy,
                s.t("Senior Systems & Full-Stack Software Engineer"),
            );
            cv.hline(main_x, main_r, 742.0, 1.0, rule);

            let mut my = 716.0;
            cv.eyebrow(FONT_HEL_B, 7.5, main_x, my, navy, s.t("PROFILE"));
            my -= 16.0;
            for line in cv.wrap_text(
                FONT_HEL,
                9.2,
                s.t("Pragmatic engineer focused on fast, reliable, offline-capable software. Experienced leading small product teams from architecture through shipping cross-platform desktop and backend services."),
                main_w,
            ) {
                cv.text_left(FONT_HEL, 9.2, main_x, my, slate, &line);
                my -= 13.5;
            }

            my -= 18.0;
            cv.eyebrow(FONT_HEL_B, 7.5, main_x, my, navy, s.t("EXPERIENCE"));
            cv.hline(main_x, main_r, my - 6.0, 0.9, navy);
            my -= 24.0;

            let roles: &[(&str, &str, &str, &[&str])] = &[
                (
                    s.t("Senior Systems Engineer"),
                    s.t("Acme Cloud Systems  •  San Francisco"),
                    s.t("2023 - Present"),
                    &[
                        s.t("Architected low-latency Rust ingestion pipelines processing 55k requests/sec with zero downtime migrations."),
                        s.t("Cut median service memory usage by 64% and reduced CI release cycle times from 28 to 6 minutes."),
                        s.t("Mentored 5 engineers across backend API design, profiling, and security hardening reviews."),
                    ],
                ),
                (
                    s.t("Software Engineer II"),
                    s.t("Harbor Digital Tools  •  Remote"),
                    "2020 - 2023",
                    &[
                        s.t("Built a local-first document workspace adopted by 40k+ monthly active desktop users."),
                        s.t("Designed SQLite sync and conflict-resolution logic with full automated regression coverage."),
                        s.t("Partnered with design to ship accessible keyboard-first workflows and dark mode support."),
                    ],
                ),
            ];
            for (role, org, dates, bullets) in roles {
                cv.text_left(FONT_HEL_B, 10.6, main_x, my, ink, role);
                cv.text_right(FONT_HEL_I, 8.6, main_r, my, muted, dates);
                my -= 14.0;
                cv.text_left(FONT_HEL, 8.8, main_x, my, navy, org);
                my -= 15.0;
                for b in *bullets {
                    let wrapped = cv.wrap_text(FONT_HEL, 8.9, b, main_w - 14.0);
                    for (li, line) in wrapped.iter().enumerate() {
                        if li == 0 {
                            cv.text_left(FONT_HEL_B, 9.0, main_x + 2.0, my, navy, "•");
                        }
                        cv.text_left(FONT_HEL, 8.9, main_x + 12.0, my, slate, line);
                        my -= 12.8;
                    }
                    my -= 2.5;
                }
                my -= 12.0;
            }

            my -= 4.0;
            cv.eyebrow(FONT_HEL_B, 7.5, main_x, my, navy, s.t("SELECTED PROJECTS"));
            cv.hline(main_x, main_r, my - 6.0, 0.9, navy);
            my -= 22.0;
            cv.text_left(FONT_HEL_B, 9.6, main_x, my, ink, "OpenMetrics CLI");
            cv.text_right(
                FONT_COU,
                7.8,
                main_r,
                my,
                muted,
                s.t("github.com/alexrivera/openmetrics"),
            );
            my -= 13.0;
            cv.text_left(FONT_HEL, 8.8, main_x, my, slate, s.t("Single-binary telemetry inspector in Rust with zero external runtime dependencies."));
        }

        TemplateKind::MeetingNotes => {
            title = s.t("Meeting Notes");
            let teal = (0.059, 0.463, 0.431);
            let teal_tint = (0.941, 0.992, 0.980);
            let mx = 48.0_f32;
            let cw = page_w - mx * 2.0;

            cv.fill_rect(0.0, page_h - 4.0, page_w, 4.0, teal);
            cv.eyebrow(FONT_HEL_B, 7.5, mx, 780.0, teal, s.t("TEAM MEETING NOTES"));
            cv.text_left(
                FONT_HEL_B,
                21.0,
                mx,
                754.0,
                ink,
                s.t("Q1 Product & Release Sync"),
            );
            cv.rounded_rect(
                page_w - mx - 118.0,
                752.0,
                118.0,
                22.0,
                11.0,
                Some(teal_tint),
                Some((teal, 0.7)),
            );
            cv.text_center(
                FONT_HEL_B,
                8.2,
                page_w - mx - 59.0,
                759.5,
                teal,
                s.t("DEC 24, 2026  •  10:00"),
            );

            // 4-cell metadata strip
            let cell_w = (cw - 18.0) / 4.0;
            let meta = [
                (s.t("FACILITATOR"), s.t("Maya Chen")),
                (s.t("ATTENDEES"), s.t("Product, Eng, Design")),
                (s.t("LOCATION"), s.t("Room 4B / Remote")),
                (s.t("PROJECT"), "Paperbat v1.2"),
            ];
            for (i, (lbl, val)) in meta.iter().enumerate() {
                let cx = mx + (i as f32) * (cell_w + 6.0);
                cv.rounded_rect(
                    cx,
                    690.0,
                    cell_w,
                    42.0,
                    4.0,
                    Some(surface),
                    Some((rule, 0.6)),
                );
                cv.eyebrow(FONT_HEL_B, 6.7, cx + 10.0, 717.0, muted, lbl);
                cv.text_left(FONT_HEL_B, 8.7, cx + 10.0, 701.0, ink, val);
            }

            // Key Decisions callout
            cv.rounded_rect(
                mx,
                588.0,
                cw,
                82.0,
                5.0,
                Some(teal_tint),
                Some(((0.76, 0.91, 0.89), 0.7)),
            );
            cv.fill_rect(mx, 588.0, 3.5, 82.0, teal);
            cv.eyebrow(
                FONT_HEL_B,
                7.3,
                mx + 16.0,
                652.0,
                teal,
                s.t("KEY DECISIONS"),
            );
            cv.text_left(
                FONT_HEL,
                9.2,
                mx + 16.0,
                634.0,
                ink,
                s.t("•  Ship full offline Word-style text editing and system font embedding in v1.1.4."),
            );
            cv.text_left(FONT_HEL, 9.2, mx + 16.0, 617.0, ink, s.t("•  Keep Windows installer footprint near 5 MB by using pure-Rust helpers and SVG art."));
            cv.text_left(FONT_HEL, 9.2, mx + 16.0, 600.0, ink, s.t("•  Build releases locally and verify checksums before publishing to GitHub Releases."));

            // Agenda & Discussion
            let mut ay = 556.0;
            cv.eyebrow(FONT_HEL_B, 7.5, mx, ay, muted, s.t("AGENDA & DISCUSSION"));
            cv.hline(mx, page_w - mx, ay - 6.0, 0.8, rule);
            let topics = [
                (
                    "01",
                    s.t("Editor Alignment & Font Preservation"),
                    s.t("Reviewed centered thesis titles and confirmed alignment anchors should stay centered during in-place edits."),
                ),
                (
                    "02",
                    s.t("Continuous Multi-Page Scrolling"),
                    s.t("Agreed to preload page dimensions upfront and render pages in background priority order for instant jumps."),
                ),
                (
                    "03",
                    s.t("Default PDF App Integration"),
                    s.t("Verified Windows Default Apps registration via per-user HKCU Capabilities and browser external-open guide."),
                ),
            ];
            for (num, heading, body) in topics {
                ay -= 28.0;
                cv.rounded_rect(mx, ay - 3.0, 20.0, 16.0, 3.0, Some(teal), None);
                cv.text_center(FONT_COU_B, 8.0, mx + 10.0, ay + 2.0, (1.0, 1.0, 1.0), num);
                cv.text_left(FONT_HEL_B, 10.0, mx + 28.0, ay + 1.5, ink, heading);
                ay -= 15.0;
                for line in cv.wrap_text(FONT_HEL, 8.9, body, cw - 28.0) {
                    cv.text_left(FONT_HEL, 8.9, mx + 28.0, ay, slate, &line);
                    ay -= 12.5;
                }
                ay -= 6.0;
                cv.hline(mx + 28.0, page_w - mx, ay + 2.0, 0.4, rule);
            }

            // Action items table
            let mut ty = ay - 26.0;
            cv.eyebrow(FONT_HEL_B, 7.5, mx, ty, muted, s.t("ACTION ITEMS"));
            ty -= 22.0;
            cv.fill_rect(mx, ty, cw, 20.0, surface);
            cv.hline(mx, mx + cw, ty, 0.7, rule);
            cv.eyebrow(FONT_HEL_B, 7.0, mx + 28.0, ty + 7.0, slate, s.t("TASK"));
            cv.eyebrow(
                FONT_HEL_B,
                7.0,
                mx + cw - 150.0,
                ty + 7.0,
                slate,
                s.t("OWNER"),
            );
            cv.text_right(FONT_HEL_B, 7.0, mx + cw - 10.0, ty + 7.0, slate, s.t("DUE"));

            let actions = [
                (
                    true,
                    s.t("Update Windows installer hook for Default Apps"),
                    s.t("Platform"),
                    s.t("Dec 24"),
                ),
                (
                    false,
                    s.t("Verify 18-language translation coverage"),
                    s.t("Localization"),
                    s.t("Dec 26"),
                ),
                (
                    false,
                    s.t("Run full smoke test across Windows & Linux builds"),
                    s.t("QA Lead"),
                    s.t("Dec 28"),
                ),
                (
                    false,
                    s.t("Draft concise release notes for GitHub v1.1.4"),
                    s.t("Docs"),
                    s.t("Dec 29"),
                ),
            ];
            for (done, task, owner, due) in actions {
                ty -= 30.0;
                cv.checkbox(mx + 8.0, ty + 9.0, 10.0, done, teal);
                cv.text_left(
                    FONT_HEL,
                    9.0,
                    mx + 28.0,
                    ty + 11.0,
                    if done { muted } else { ink },
                    task,
                );
                cv.rounded_rect(
                    mx + cw - 156.0,
                    ty + 7.0,
                    68.0,
                    15.0,
                    7.5,
                    Some(teal_tint),
                    None,
                );
                cv.text_center(FONT_HEL_B, 7.2, mx + cw - 122.0, ty + 11.8, teal, owner);
                cv.text_right(FONT_COU, 8.2, mx + cw - 10.0, ty + 11.0, slate, due);
                cv.hline(mx, mx + cw, ty, 0.5, rule);
            }

            // Next meeting footer strip
            cv.rounded_rect(mx, 54.0, cw, 38.0, 5.0, Some(surface), Some((rule, 0.6)));
            cv.text_left(FONT_HEL_B, 8.8, mx + 14.0, 69.0, teal, s.t("NEXT MEETING:"));
            cv.text_left(
                FONT_HEL,
                8.8,
                mx + 92.0,
                69.0,
                ink,
                s.t("January 7, 2027 at 10:00 AM  •  v1.2 Kickoff & Feedback Review"),
            );
        }

        TemplateKind::Flyer => {
            title = s.t("Event Flyer - Tech Summit");
            let violet = (0.298, 0.114, 0.584);
            let violet_light = (0.424, 0.157, 0.851);
            let amber = (0.961, 0.620, 0.043);
            let mx = 48.0_f32;
            let cw = page_w - mx * 2.0;

            // Hero geometric banner
            cv.fill_rect(0.0, 548.0, page_w, 294.0, violet);
            cv.polygon(
                &[
                    (0.0, 548.0),
                    (page_w, 548.0),
                    (page_w, 646.0),
                    (240.0, 548.0),
                ],
                violet_light,
            );
            cv.polygon(
                &[(page_w - 170.0, 842.0), (page_w, 842.0), (page_w, 698.0)],
                (0.357, 0.129, 0.714),
            );
            cv.fill_rect(mx, 782.0, 148.0, 22.0, amber);
            cv.text_center(
                FONT_HEL_B,
                8.0,
                mx + 74.0,
                789.5,
                (0.12, 0.08, 0.02),
                s.t("ANNUAL COMMUNITY EVENT"),
            );

            cv.text_left(
                FONT_HEL_B,
                38.0,
                mx,
                720.0,
                (1.0, 1.0, 1.0),
                s.t("COMMUNITY"),
            );
            cv.text_left(
                FONT_HEL_B,
                38.0,
                mx,
                678.0,
                (1.0, 1.0, 1.0),
                s.t("TECH SUMMIT"),
            );
            cv.text_left(FONT_HEL_B, 38.0, mx + 294.0, 678.0, amber, "2026");
            cv.hline(mx, mx + 92.0, 658.0, 3.0, amber);
            cv.text_left(
                FONT_HEL,
                12.0,
                mx,
                628.0,
                (0.92, 0.89, 1.0),
                s.t("Open-Source Systems, Pure Rust & Local-First Software"),
            );
            cv.text_left(
                FONT_HEL,
                10.0,
                mx,
                608.0,
                (0.82, 0.76, 0.96),
                s.t("Workshops, live demos, lightning talks, and community networking."),
            );

            // 3-column info cards
            let cw3 = (cw - 24.0) / 3.0;
            let info = [
                (
                    s.t("DATE"),
                    s.t("Saturday, Dec 26"),
                    s.t("Doors open 9:30 AM"),
                ),
                (
                    s.t("TIME"),
                    s.t("10:00 AM - 5:00 PM"),
                    s.t("Includes lunch break"),
                ),
                (
                    s.t("VENUE"),
                    s.t("Main Auditorium"),
                    s.t("In-person & Livestream"),
                ),
            ];
            for (i, (lbl, big, sub)) in info.iter().enumerate() {
                let cx = mx + (i as f32) * (cw3 + 12.0);
                cv.rounded_rect(
                    cx,
                    456.0,
                    cw3,
                    66.0,
                    6.0,
                    Some(surface),
                    Some((violet, 0.8)),
                );
                cv.eyebrow(FONT_HEL_B, 7.2, cx + 14.0, 504.0, violet, lbl);
                cv.text_left(FONT_HEL_B, 11.2, cx + 14.0, 485.0, ink, big);
                cv.text_left(FONT_HEL, 8.2, cx + 14.0, 469.0, muted, sub);
            }

            // 2-column schedule & highlights
            let col_w = (cw - 28.0) * 0.5;
            let right_x = mx + col_w + 28.0;
            cv.eyebrow(FONT_HEL_B, 7.8, mx, 420.0, violet, s.t("SCHEDULE"));
            cv.hline(mx, mx + col_w, 412.0, 1.0, violet);
            let sched = [
                ("10:00", s.t("Opening Keynote: Fast Local-First Apps")),
                ("11:15", s.t("Workshop: Pure-Rust PDFs & WebAssembly")),
                ("13:00", s.t("Lunch & Open-Source Maintainer Booths")),
                ("14:30", s.t("Panel: Shipping Tiny Cross-Platform Tools")),
                ("16:00", s.t("Community Lightning Talks & Closing")),
            ];
            let mut sy = 388.0;
            for (tm, talk) in sched {
                cv.text_left(FONT_COU_B, 9.2, mx, sy, violet, tm);
                for (li, line) in cv
                    .wrap_text(FONT_HEL, 9.0, talk, col_w - 48.0)
                    .iter()
                    .enumerate()
                {
                    cv.text_left(FONT_HEL, 9.0, mx + 46.0, sy - (li as f32) * 12.0, ink, line);
                }
                sy -= 34.0;
                cv.hline(mx, mx + col_w, sy + 14.0, 0.4, rule);
            }

            cv.eyebrow(FONT_HEL_B, 7.8, right_x, 420.0, violet, s.t("WHY ATTEND"));
            cv.hline(right_x, right_x + col_w, 412.0, 1.0, violet);
            let perks = [
                (
                    s.t("Hands-On Labs"),
                    s.t("Bring your laptop and build working desktop tools from scratch."),
                ),
                (
                    s.t("Meet Maintainers"),
                    s.t("Talk directly with authors of open-source Rust and web projects."),
                ),
                (
                    s.t("Free Resources"),
                    s.t("Get sample code, slide decks, and workshop templates to keep."),
                ),
            ];
            let mut py = 386.0;
            for (h, d) in perks {
                cv.rounded_rect(
                    right_x,
                    py - 24.0,
                    col_w,
                    44.0,
                    5.0,
                    Some((0.97, 0.95, 1.0)),
                    Some(((0.85, 0.80, 0.98), 0.6)),
                );
                cv.text_left(FONT_HEL_B, 9.6, right_x + 12.0, py + 4.0, violet, h);
                for (li, line) in cv
                    .wrap_text(FONT_HEL, 8.2, d, col_w - 24.0)
                    .iter()
                    .enumerate()
                {
                    cv.text_left(
                        FONT_HEL,
                        8.2,
                        right_x + 12.0,
                        py - 9.0 - (li as f32) * 10.5,
                        slate,
                        line,
                    );
                }
                py -= 58.0;
            }

            // Bottom CTA band
            cv.rounded_rect(mx, 58.0, cw, 94.0, 8.0, Some(violet), None);
            cv.rounded_rect(mx + 22.0, 108.0, 110.0, 20.0, 10.0, Some(amber), None);
            cv.text_center(
                FONT_HEL_B,
                7.8,
                mx + 77.0,
                115.0,
                (0.12, 0.08, 0.02),
                s.t("FREE ADMISSION"),
            );
            cv.text_left(
                FONT_HEL_B,
                17.0,
                mx + 22.0,
                82.0,
                (1.0, 1.0, 1.0),
                s.t("Reserve your seat today"),
            );
            cv.text_right(
                FONT_COU_B,
                10.0,
                mx + cw - 22.0,
                102.0,
                amber,
                "summit.example.org/rsvp",
            );
            cv.text_right(
                FONT_HEL,
                8.8,
                mx + cw - 22.0,
                84.0,
                (0.90, 0.86, 1.0),
                s.t("Edit every detail directly in Paperbat"),
            );
        }

        TemplateKind::CoverLetter => {
            title = s.t("Cover Letter");
            let accent = (0.145, 0.388, 0.922);
            let mx = 66.0_f32;
            let cw = page_w - mx * 2.0;

            cv.text_left(FONT_HEL_B, 22.0, mx, 768.0, ink, s.t("ALEX RIVERA"));
            cv.text_left(
                FONT_HEL,
                10.0,
                mx,
                750.0,
                accent,
                s.t("Senior Systems & Software Engineer"),
            );
            cv.text_right(
                FONT_HEL,
                8.5,
                page_w - mx,
                768.0,
                slate,
                s.t("alex.rivera@example.com"),
            );
            cv.text_right(
                FONT_HEL,
                8.5,
                page_w - mx,
                755.0,
                slate,
                s.t("+1 (415) 555-0194  •  San Francisco, CA"),
            );
            cv.hline(mx, page_w - mx, 735.0, 1.8, accent);
            cv.hline(mx, page_w - mx, 731.0, 0.5, rule);

            cv.text_right(
                FONT_TIM,
                10.0,
                page_w - mx,
                696.0,
                muted,
                s.t("December 24, 2026"),
            );

            cv.text_left(FONT_HEL_B, 10.0, mx, 668.0, ink, s.t("Hiring Manager"));
            cv.text_left(
                FONT_TIM,
                10.2,
                mx,
                653.0,
                slate,
                s.t("Core Platform Engineering"),
            );
            cv.text_left(
                FONT_TIM,
                10.2,
                mx,
                639.0,
                slate,
                s.t("Meridian Software Inc."),
            );
            cv.text_left(
                FONT_TIM,
                10.2,
                mx,
                625.0,
                slate,
                s.t("100 Harbor Way, Suite 900, San Francisco, CA"),
            );

            cv.rounded_rect(mx, 584.0, cw, 24.0, 4.0, Some(surface), None);
            cv.fill_rect(mx, 584.0, 3.0, 24.0, accent);
            cv.text_left(
                FONT_HEL_B,
                9.2,
                mx + 12.0,
                593.0,
                ink,
                s.t("RE: Application for Senior Rust Engineer"),
            );

            let mut cy = 548.0;
            cv.text_left(FONT_TIM_B, 10.8, mx, cy, ink, s.t("Dear Hiring Manager,"));
            cy -= 24.0;

            let paras = [
                s.t("I am writing to express my strong interest in the Senior Rust Engineer position at Meridian Software. Over the past six years, I have designed fast, resilient systems and desktop tools with an emphasis on small binary footprints, predictable performance, and thoughtful user experience."),
                s.t("At Acme Cloud Systems, I led the migration of our core ingestion service to Rust, improving reliability while substantially lowering infrastructure cost. Beyond backend systems, I maintain local-first desktop software built in pure Rust and WebAssembly, giving me a full-stack view from low-level file formats up to polished interfaces."),
            ];
            for p in paras {
                for line in cv.wrap_text(FONT_TIM, 10.5, p, cw) {
                    cv.text_left(FONT_TIM, 10.5, mx, cy, ink, &line);
                    cy -= 15.8;
                }
                cy -= 10.0;
            }

            // Highlight callout box
            cv.rounded_rect(
                mx,
                cy - 68.0,
                cw,
                74.0,
                4.0,
                Some((0.949, 0.969, 1.0)),
                None,
            );
            cv.fill_rect(mx, cy - 68.0, 3.0, 74.0, accent);
            cv.text_left(
                FONT_HEL_B,
                8.2,
                mx + 14.0,
                cy - 10.0,
                accent,
                s.t("HIGHLIGHTS I WOULD BRING TO MERIDIAN"),
            );
            cv.text_left(
                FONT_TIM,
                9.8,
                mx + 14.0,
                cy - 28.0,
                ink,
                s.t("•  Reduced production memory footprint by 64% across core API services."),
            );
            cv.text_left(
                FONT_TIM,
                9.8,
                mx + 14.0,
                cy - 44.0,
                ink,
                s.t("•  Shipped cross-platform desktop releases with automated test coverage."),
            );
            cv.text_left(
                FONT_TIM,
                9.8,
                mx + 14.0,
                cy - 60.0,
                ink,
                s.t("•  Mentored engineers on profiling, security hygiene, and clear code review."),
            );
            cy -= 96.0;

            let closing_para = s.t("I would welcome the opportunity to discuss how my background aligns with Meridian's upcoming roadmap. Thank you for your time and consideration.");
            for line in cv.wrap_text(FONT_TIM, 10.5, closing_para, cw) {
                cv.text_left(FONT_TIM, 10.5, mx, cy, ink, &line);
                cy -= 15.8;
            }

            cy -= 26.0;
            cv.text_left(FONT_TIM, 10.5, mx, cy, ink, s.t("Sincerely,"));
            cy -= 46.0;
            cv.hline(mx, mx + 180.0, cy + 6.0, 0.6, muted);
            cv.text_left(FONT_HEL_B, 11.0, mx, cy - 10.0, ink, s.t("Alex Rivera"));
            cv.text_left(
                FONT_HEL,
                8.8,
                mx,
                cy - 24.0,
                muted,
                s.t("alex.rivera@example.com  •  github.com/alexrivera"),
            );
        }

        TemplateKind::Proposal => {
            title = s.t("Project Proposal");
            let indigo = (0.192, 0.180, 0.506);
            let cyan = (0.008, 0.518, 0.780);
            let mx = 46.0_f32;
            let cw = page_w - mx * 2.0;

            // Executive header card
            cv.rounded_rect(mx, 676.0, cw, 120.0, 8.0, Some(indigo), None);
            cv.fill_rect(mx, 676.0, cw, 5.0, cyan);
            cv.eyebrow(
                FONT_HEL_B,
                7.6,
                mx + 24.0,
                766.0,
                (0.56, 0.85, 0.98),
                s.t("PROJECT PROPOSAL"),
            );
            cv.text_left(
                FONT_HEL_B,
                22.0,
                mx + 24.0,
                738.0,
                (1.0, 1.0, 1.0),
                s.t("Offline Document Workflow Upgrade"),
            );
            cv.text_left(
                FONT_HEL,
                9.2,
                mx + 24.0,
                712.0,
                (0.82, 0.84, 0.96),
                s.t("Prepared for: Meridian Operations Team   •   Prepared by: Northstar Studio"),
            );
            cv.text_left(
                FONT_COU,
                8.2,
                mx + 24.0,
                694.0,
                (0.65, 0.87, 0.98),
                s.t("REF PROP-2026-14   |   VALID UNTIL JANUARY 31, 2027"),
            );

            // Executive Summary
            cv.rounded_rect(mx, 586.0, cw, 72.0, 5.0, Some(surface), Some((rule, 0.6)));
            cv.fill_rect(mx, 586.0, 3.5, 72.0, cyan);
            cv.eyebrow(
                FONT_HEL_B,
                7.2,
                mx + 16.0,
                641.0,
                indigo,
                s.t("EXECUTIVE SUMMARY"),
            );
            let mut sy = 623.0;
            for line in cv.wrap_text(
                FONT_HEL,
                9.2,
                s.t("This proposal outlines a 6-week engagement to modernize Meridian's internal PDF review, signing, and archival process using a fast local-first desktop toolset. Goals include removing cloud subscription dependencies, standardizing templates, and cutting document turnaround time."),
                cw - 32.0,
            ) {
                cv.text_left(FONT_HEL, 9.2, mx + 16.0, sy, slate, &line);
                sy -= 13.0;
            }

            // 2x2 Scope grid
            cv.eyebrow(
                FONT_HEL_B,
                7.4,
                mx,
                558.0,
                indigo,
                s.t("SCOPE & DELIVERABLES"),
            );
            let gw = (cw - 14.0) * 0.5;
            let gh = 68.0;
            let deliverables = [
                (
                    "01",
                    s.t("Workflow Discovery"),
                    s.t("Audit current PDF creation, editing, and sign-off steps across teams."),
                ),
                (
                    "02",
                    s.t("Template Library"),
                    s.t("Build 8 reusable vector templates aligned with company branding."),
                ),
                (
                    "03",
                    s.t("Editor & Signing Rollout"),
                    s.t("Deploy offline desktop app, default handler rules, and quick guides."),
                ),
                (
                    "04",
                    s.t("Training & Handoff"),
                    s.t("Run live onboarding session with admin runbooks and verification tests."),
                ),
            ];
            for (i, (num, heading, desc)) in deliverables.iter().enumerate() {
                let col = i % 2;
                let row = i / 2;
                let dx = mx + (col as f32) * (gw + 14.0);
                let dy = 478.0 - (row as f32) * (gh + 12.0);
                cv.rounded_rect(
                    dx,
                    dy,
                    gw,
                    gh,
                    5.0,
                    Some((1.0, 1.0, 1.0)),
                    Some((rule, 0.7)),
                );
                cv.circle(dx + 22.0, dy + gh - 22.0, 11.0, Some(cyan), None);
                cv.text_center(
                    FONT_COU_B,
                    8.0,
                    dx + 22.0,
                    dy + gh - 25.0,
                    (1.0, 1.0, 1.0),
                    num,
                );
                cv.text_left(FONT_HEL_B, 9.8, dx + 40.0, dy + gh - 25.0, ink, heading);
                for (li, line) in cv
                    .wrap_text(FONT_HEL, 8.2, desc, gw - 28.0)
                    .iter()
                    .enumerate()
                {
                    cv.text_left(
                        FONT_HEL,
                        8.2,
                        dx + 14.0,
                        dy + 24.0 - (li as f32) * 11.0,
                        slate,
                        line,
                    );
                }
            }

            // Visual Timeline
            cv.eyebrow(
                FONT_HEL_B,
                7.4,
                mx,
                370.0,
                indigo,
                s.t("TIMELINE (6 WEEKS)"),
            );
            let tl_y = 336.0;
            cv.hline(mx + 30.0, page_w - mx - 30.0, tl_y, 2.0, (0.80, 0.84, 0.90));
            let phases = [
                (s.t("Week 1"), s.t("Discovery")),
                (s.t("Weeks 2-3"), s.t("Build")),
                (s.t("Weeks 4-5"), s.t("Rollout")),
                (s.t("Week 6"), s.t("Training")),
            ];
            for (i, (wk, label)) in phases.iter().enumerate() {
                let px = mx + 52.0 + (i as f32) * ((cw - 104.0) / 3.0);
                cv.circle(
                    px,
                    tl_y,
                    7.0,
                    Some(if i % 2 == 0 { indigo } else { cyan }),
                    Some(((1.0, 1.0, 1.0), 1.5)),
                );
                cv.text_center(FONT_HEL_B, 8.0, px, tl_y + 14.0, indigo, wk);
                cv.text_center(FONT_HEL, 8.0, px, tl_y - 18.0, slate, label);
            }

            // Investment Table
            cv.eyebrow(
                FONT_HEL_B,
                7.4,
                mx,
                286.0,
                indigo,
                s.t("INVESTMENT SUMMARY"),
            );
            let mut iy = 258.0;
            cv.fill_rect(mx, iy, cw, 20.0, indigo);
            cv.eyebrow(
                FONT_HEL_B,
                7.0,
                mx + 12.0,
                iy + 7.0,
                (1.0, 1.0, 1.0),
                s.t("PHASE"),
            );
            cv.text_right(
                FONT_HEL_B,
                7.0,
                page_w - mx - 12.0,
                iy + 7.0,
                (1.0, 1.0, 1.0),
                s.t("ESTIMATE"),
            );
            for (phase, price) in [
                (s.t("01  Discovery & Process Mapping"), s.t("$1,200.00")),
                (s.t("02  Brand Templates & Desktop Setup"), s.t("$2,800.00")),
                (s.t("03  Training, QA & Handover Pack"), s.t("$950.00")),
            ] {
                iy -= 26.0;
                cv.text_left(FONT_HEL, 9.0, mx + 12.0, iy + 8.0, ink, phase);
                cv.text_right(FONT_HEL, 9.0, page_w - mx - 12.0, iy + 8.0, slate, price);
                cv.hline(mx, mx + cw, iy, 0.5, rule);
            }
            iy -= 30.0;
            cv.rounded_rect(
                mx,
                iy,
                cw,
                26.0,
                4.0,
                Some((0.937, 0.949, 0.996)),
                Some((indigo, 0.7)),
            );
            cv.text_left(
                FONT_HEL_B,
                9.6,
                mx + 12.0,
                iy + 9.0,
                indigo,
                s.t("TOTAL PROJECT INVESTMENT"),
            );
            cv.text_right(
                FONT_HEL_B,
                11.0,
                page_w - mx - 12.0,
                iy + 8.5,
                indigo,
                s.t("$4,950.00"),
            );

            // Dual sign-off
            let sig_w = (cw - 48.0) * 0.5;
            cv.eyebrow(
                FONT_HEL_B,
                7.0,
                mx,
                108.0,
                muted,
                s.t("ACCEPTED BY (CLIENT)"),
            );
            cv.hline(mx, mx + sig_w, 72.0, 0.6, slate);
            cv.text_left(FONT_HEL, 8.0, mx, 58.0, muted, s.t("Name, Title & Date"));

            let rx = mx + sig_w + 48.0;
            cv.eyebrow(
                FONT_HEL_B,
                7.0,
                rx,
                108.0,
                muted,
                s.t("APPROVED BY (PROVIDER)"),
            );
            cv.hline(rx, rx + sig_w, 72.0, 0.6, slate);
            cv.text_left(FONT_HEL, 8.0, rx, 58.0, muted, s.t("Name, Title & Date"));
        }

        TemplateKind::Contract => {
            title = s.t("Mutual Non-Disclosure Agreement");
            let mx = 68.0_f32;
            let cw = page_w - mx * 2.0;

            cv.hline(mx, page_w - mx, 782.0, 1.8, ink);
            cv.hline(mx, page_w - mx, 777.0, 0.5, slate);
            cv.text_center_tracked(
                FONT_TIM_B,
                14.5,
                page_w * 0.5,
                750.0,
                ink,
                s.t("MUTUAL NON-DISCLOSURE AGREEMENT"),
                1.1,
            );
            cv.text_center(
                FONT_TIM_I,
                9.6,
                page_w * 0.5,
                732.0,
                muted,
                s.t("Effective Date: December 24, 2026"),
            );
            cv.hline(mx, page_w - mx, 720.0, 0.5, slate);

            let mut ly = 694.0;
            let intro = s.t("This Mutual Non-Disclosure Agreement (the \"Agreement\") is entered into by and between the parties identified below for the purpose of evaluating a potential business or technical collaboration (the \"Purpose\").");
            for line in cv.wrap_text(FONT_TIM, 9.8, intro, cw) {
                cv.text_left(FONT_TIM, 9.8, mx, ly, ink, &line);
                ly -= 14.2;
            }

            // Parties box
            ly -= 10.0;
            let pw = (cw - 16.0) * 0.5;
            cv.rounded_rect(
                mx,
                ly - 52.0,
                pw,
                56.0,
                3.0,
                Some(surface),
                Some((rule, 0.7)),
            );
            cv.text_left(FONT_HEL_B, 7.2, mx + 12.0, ly - 10.0, slate, s.t("PARTY A"));
            cv.text_left(
                FONT_TIM_B,
                9.8,
                mx + 12.0,
                ly - 26.0,
                ink,
                s.t("[Company A Legal Name]"),
            );
            cv.text_left(
                FONT_TIM,
                8.8,
                mx + 12.0,
                ly - 40.0,
                muted,
                s.t("[Street Address, City, Country]"),
            );

            let pbx = mx + pw + 16.0;
            cv.rounded_rect(
                pbx,
                ly - 52.0,
                pw,
                56.0,
                3.0,
                Some(surface),
                Some((rule, 0.7)),
            );
            cv.text_left(
                FONT_HEL_B,
                7.2,
                pbx + 12.0,
                ly - 10.0,
                slate,
                s.t("PARTY B"),
            );
            cv.text_left(
                FONT_TIM_B,
                9.8,
                pbx + 12.0,
                ly - 26.0,
                ink,
                s.t("[Company B Legal Name]"),
            );
            cv.text_left(
                FONT_TIM,
                8.8,
                pbx + 12.0,
                ly - 40.0,
                muted,
                s.t("[Street Address, City, Country]"),
            );
            ly -= 76.0;

            type Clause<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)]);
            let clauses: &[Clause<'_>] = &[
                (
                    s.t("1. Confidential Information"),
                    s.t("\"Confidential Information\" means any non-public business, technical, financial, or customer information disclosed by one party (\"Disclosing Party\") to the other (\"Receiving Party\"), whether orally or in writing, that is marked confidential or would reasonably be understood to be confidential."),
                    &[],
                ),
                (
                    s.t("2. Obligations of Confidentiality"),
                    s.t("The Receiving Party agrees to:"),
                    &[
                        (
                            s.t("(a)"),
                            s.t("use Confidential Information solely to evaluate or carry out the Purpose;"),
                        ),
                        (
                            s.t("(b)"),
                            s.t("protect such information using at least reasonable care and limit access to personnel with a need to know who are bound by confidentiality duties."),
                        ),
                    ],
                ),
                (
                    s.t("3. Exclusions"),
                    s.t("Obligations under Section 2 do not apply to information that becomes publicly available without breach, was rightfully known prior to disclosure, is independently developed without use of Confidential Information, or is required to be disclosed by law."),
                    &[],
                ),
                (
                    s.t("4. Term & Return of Materials"),
                    s.t("This Agreement remains in effect for two (2) years from the Effective Date, and confidentiality obligations survive for three (3) years after termination. Upon written request, the Receiving Party shall promptly return or destroy all Confidential Information."),
                    &[],
                ),
                (
                    s.t("5. Governing Law"),
                    s.t("This Agreement shall be governed by and construed in accordance with the laws of [Jurisdiction], without regard to its conflict-of-laws principles."),
                    &[],
                ),
            ];
            for (heading, body, subs) in clauses {
                cv.text_left(FONT_TIM_B, 10.2, mx, ly, ink, heading);
                ly -= 14.5;
                for line in cv.wrap_text(FONT_TIM, 9.6, body, cw) {
                    cv.text_left(FONT_TIM, 9.6, mx, ly, ink, &line);
                    ly -= 13.6;
                }
                for (label, text) in *subs {
                    for (li, line) in cv
                        .wrap_text(FONT_TIM, 9.5, text, cw - 28.0)
                        .iter()
                        .enumerate()
                    {
                        if li == 0 {
                            cv.text_left(FONT_TIM_B, 9.5, mx + 8.0, ly, slate, label);
                        }
                        cv.text_left(FONT_TIM, 9.5, mx + 28.0, ly, ink, line);
                        ly -= 13.4;
                    }
                }
                ly -= 10.0;
            }

            // Formal dual signature block
            cv.hline(mx, page_w - mx, 198.0, 0.5, rule);
            cv.text_left(FONT_TIM_I, 9.2, mx, 182.0, slate, s.t("IN WITNESS WHEREOF, the parties have executed this Agreement as of the Effective Date."));

            for (col_idx, label) in [s.t("PARTY A"), s.t("PARTY B")].iter().enumerate() {
                let sx = mx + (col_idx as f32) * (pw + 16.0);
                cv.text_left(FONT_HEL_B, 7.3, sx, 160.0, slate, label);
                cv.hline(sx, sx + pw - 8.0, 128.0, 0.6, ink);
                cv.text_left(FONT_TIM, 8.2, sx, 117.0, muted, s.t("Signature"));
                cv.hline(sx, sx + pw - 8.0, 96.0, 0.5, slate);
                cv.text_left(FONT_TIM, 8.2, sx, 85.0, muted, s.t("Printed Name & Title"));
                cv.hline(sx, sx + pw - 8.0, 66.0, 0.5, slate);
                cv.text_left(FONT_TIM, 8.2, sx, 55.0, muted, s.t("Date"));
            }

            cv.hline(mx, page_w - mx, 38.0, 0.5, rule);
            cv.text_left(
                FONT_TIM,
                7.8,
                mx,
                26.0,
                muted,
                s.t("Confidential Template  •  Review with legal counsel before signing"),
            );
            cv.text_right(FONT_TIM, 7.8, page_w - mx, 26.0, muted, s.t("Page 1 of 1"));
        }

        TemplateKind::Certificate => {
            title = s.t("Certificate of Achievement");
            let navy = (0.059, 0.161, 0.259);
            let gold = (0.706, 0.533, 0.180);
            let gold_soft = (0.855, 0.745, 0.490);
            let ivory = (0.992, 0.984, 0.969);
            let cx = page_w * 0.5;

            cv.fill_rect(0.0, 0.0, page_w, page_h, ivory);
            // Outer navy border & inner gold border
            cv.stroke_rect(26.0, 26.0, page_w - 52.0, page_h - 52.0, 3.0, navy);
            cv.stroke_rect(35.0, 35.0, page_w - 70.0, page_h - 70.0, 0.9, gold);

            // Corner L-brackets
            let c_len = 26.0;
            for (bx, by, dx, dy) in [
                (44.0_f32, 44.0_f32, 1.0_f32, 1.0_f32),
                (page_w - 44.0, 44.0, -1.0, 1.0),
                (44.0, page_h - 44.0, 1.0, -1.0),
                (page_w - 44.0, page_h - 44.0, -1.0, -1.0),
            ] {
                cv.hline(bx, bx + dx * c_len, by, 1.8, navy);
                cv.vline(bx, by, by + dy * c_len, 1.8, navy);
            }

            cv.text_center_tracked(
                FONT_HEL_B,
                10.5,
                cx,
                496.0,
                gold,
                s.t("CERTIFICATE OF ACHIEVEMENT"),
                2.6,
            );
            cv.text_center(FONT_TIM_B, 34.0, cx, 444.0, navy, s.t("Honor & Excellence"));
            // Ornamental gold divider with diamond
            cv.hline(cx - 170.0, cx - 18.0, 424.0, 0.8, gold);
            cv.hline(cx + 18.0, cx + 170.0, 424.0, 0.8, gold);
            cv.polygon(
                &[
                    (cx, 431.0),
                    (cx + 7.0, 424.0),
                    (cx, 417.0),
                    (cx - 7.0, 424.0),
                ],
                gold,
            );

            cv.text_center_tracked(
                FONT_HEL,
                9.5,
                cx,
                384.0,
                slate,
                s.t("PROUDLY PRESENTED TO"),
                1.8,
            );
            cv.text_center(FONT_TIM_I, 36.0, cx, 330.0, ink, s.t("Alex Rivera"));
            cv.hline(cx - 210.0, cx + 210.0, 316.0, 0.9, gold);

            let citation = s.t("In recognition of outstanding dedication, technical craftsmanship, and meaningful contribution to the Open Systems Engineering Program completed with distinction in December 2026.");
            let mut cy = 278.0;
            for line in cv.wrap_text(FONT_TIM, 12.2, citation, 540.0) {
                cv.text_center(FONT_TIM, 12.2, cx, cy, slate, &line);
                cy -= 19.0;
            }

            // Bottom 3-column footer: left sig, center medallion, right date/id
            cv.hline(104.0, 294.0, 118.0, 0.8, navy);
            cv.text_center(FONT_TIM_B, 10.5, 199.0, 100.0, ink, s.t("Jordan Ellis"));
            cv.text_center(FONT_HEL, 8.0, 199.0, 86.0, muted, s.t("PROGRAM DIRECTOR"));

            cv.seal_rosette(cx, 126.0, 42.0, 35.0, 18, gold);
            cv.circle(cx, 126.0, 29.0, Some(navy), Some((gold_soft, 1.2)));
            cv.circle(cx, 126.0, 24.0, None, Some((gold, 0.6)));
            cv.text_center_tracked(FONT_HEL_B, 7.0, cx, 134.0, gold_soft, s.t("OFFICIAL"), 0.9);
            cv.text_center(FONT_TIM_B, 13.0, cx, 118.0, (1.0, 1.0, 1.0), "2026");

            cv.hline(page_w - 294.0, page_w - 104.0, 118.0, 0.8, navy);
            cv.text_center(
                FONT_TIM_B,
                10.5,
                page_w - 199.0,
                100.0,
                ink,
                s.t("December 24, 2026"),
            );
            cv.text_center(
                FONT_COU,
                7.8,
                page_w - 199.0,
                86.0,
                muted,
                s.t("ID: PB-2026-0042"),
            );
        }
    }

    let unicode_fonts = cv.finalize_unicode(&mut doc)?;
    if !unicode_fonts.is_empty() {
        let mut font_dict = dictionary! {
            "F1" => f1, "F2" => f2, "F3" => f3, "F4" => f4,
            "F5" => f5, "F6" => f6, "F7" => f7, "F8" => f8,
        };
        for (key, font_id) in unicode_fonts {
            font_dict.set(key.as_bytes(), Object::Reference(font_id));
        }
        doc.objects.insert(
            resources_id,
            Object::Dictionary(dictionary! { "Font" => font_dict }),
        );
    }

    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        Content { operations: cv.ops }.encode()?,
    ));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), page_w.into(), page_h.into()],
        "Resources" => resources_id,
        "Contents" => content_id,
    });

    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Count" => 1,
            "Kids" => vec![Object::Reference(page_id)],
        }),
    );
    let info_id = doc.add_object(dictionary! {
        "Title" => lopdf::text_string(title),
        "Creator" => Object::string_literal("Paperbat Template Studio"),
    });
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.trailer.set("Info", info_id);

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(())
}

#[cfg(test)]
mod template_unicode_tests {
    use super::*;

    #[test]
    fn unicode_anchor_math() {
        assert_eq!(
            unicode_anchor_x(TemplateTextAlign::Left, 100.0, 40.0),
            100.0
        );
        assert_eq!(
            unicode_anchor_x(TemplateTextAlign::Right, 100.0, 40.0),
            60.0
        );
        assert_eq!(
            unicode_anchor_x(TemplateTextAlign::Center, 100.0, 40.0),
            80.0
        );
    }

    #[test]
    fn rtl_canvas_mirrors_points_rects_and_text_anchors() {
        let mut cv = TemplateCanvas::new();
        cv.rtl = true;
        cv.page_w = 600.0;
        assert_eq!(cv.mx(48.0), 552.0);
        assert_eq!(cv.mrx(48.0, 200.0), 352.0);
        // Start-anchored text becomes right-anchored at the mirrored edge.
        cv.localized = true;
        cv.text_left(
            FONT_HEL,
            10.0,
            48.0,
            700.0,
            (0.0, 0.0, 0.0),
            "\u{0641}\u{0627}\u{062a}\u{0648}\u{0631}\u{0629}",
        );
        let run = cv.unicode_runs.last().expect("unicode run");
        assert_eq!(run.anchor_x, 552.0);
        assert!(matches!(run.align, TemplateTextAlign::Right));
        // End-anchored text becomes left-anchored at the mirrored edge.
        cv.text_right(
            FONT_HEL,
            10.0,
            552.0,
            700.0,
            (0.0, 0.0, 0.0),
            "\u{0627}\u{0644}\u{0645}\u{062c}\u{0645}\u{0648}\u{0639}",
        );
        let run = cv.unicode_runs.last().expect("unicode run");
        assert_eq!(run.anchor_x, 48.0);
        assert!(matches!(run.align, TemplateTextAlign::Left));
        // LTR canvas never mirrors.
        let ltr = TemplateCanvas::new();
        assert_eq!(ltr.mx(48.0), 48.0);
        assert_eq!(ltr.mrx(48.0, 200.0), 48.0);
    }

    #[test]
    fn canvas_without_unicode_runs_finalizes_as_noop() {
        let mut doc = Document::with_version("1.5");
        let mut cv = TemplateCanvas::new();
        cv.text_left(FONT_HEL, 10.0, 48.0, 700.0, (0.0, 0.0, 0.0), "Invoice");
        let ops_before = cv.ops.len();
        let fonts = cv.finalize_unicode(&mut doc).expect("no-op finalize");
        assert!(fonts.is_empty());
        assert_eq!(cv.ops.len(), ops_before);
        assert!(doc.objects.is_empty(), "LTR path must add no objects");
    }

    #[test]
    fn arabic_invoice_embeds_os_font_and_extracts_logically() {
        let dir =
            std::env::temp_dir().join(format!("paperbat-template-unicode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let plain = dir.join("invoice-plain.pdf");
        let sample = dir.join("invoice-arabic-sample.pdf");
        create_template_pdf(TemplateKind::Invoice, &plain).expect("plain invoice");
        match create_template_pdf_localized(TemplateKind::Invoice, &sample, "ar") {
            Ok(()) => {}
            Err(e) => {
                // Clean fallback: no installed embeddable font covers Arabic
                // on this machine, so generation fails clearly and writes
                // nothing instead of emitting broken glyphs.
                assert!(!sample.exists(), "no partial output on font failure");
                eprintln!("skipping Arabic sample assertions: {e}");
                return;
            }
        }
        let plain_len = std::fs::metadata(&plain).expect("plain meta").len();
        let sample_len = std::fs::metadata(&sample).expect("sample meta").len();
        eprintln!("invoice plain={plain_len}B arabic={sample_len}B");
        assert!(sample_len > plain_len, "embedded subset font adds bytes");

        let bytes = std::fs::read(&sample).expect("read sample");
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            text.contains("Identity-H"),
            "Type0 Identity-H font embedded"
        );
        assert!(
            text.contains("ToUnicode"),
            "logical ToUnicode CMap embedded"
        );

        let extracted = extract_text(&sample, None).expect("extract sample text");
        assert!(
            extracted.contains("فاتورة"),
            "Arabic title extracts in logical order, got: {extracted:?}"
        );
        assert!(
            extracted.contains("2026"),
            "embedded Latin digits survive bidi, got: {extracted:?}"
        );
        assert!(
            extracted.contains("المبلغ") && extracted.contains("المستحق"),
            "localized totals extract, got: {extracted:?}"
        );
        assert!(
            extracted.contains("45-910283"),
            "hyphenated tax id keeps its order inside Arabic text, got: {extracted:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn untranslated_locale_falls_back_to_identical_english() {
        let dir =
            std::env::temp_dir().join(format!("paperbat-template-fallback-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        for kind in [
            TemplateKind::Invoice,
            TemplateKind::Resume,
            TemplateKind::MeetingNotes,
            TemplateKind::Flyer,
            TemplateKind::CoverLetter,
            TemplateKind::Proposal,
            TemplateKind::Contract,
            TemplateKind::Certificate,
        ] {
            let en = dir.join("en.pdf");
            let fr = dir.join("fr.pdf");
            create_template_pdf(kind, &en).expect("english template");
            create_template_pdf_localized(kind, &fr, "fr").expect("fallback template");
            assert_eq!(
                std::fs::read(&en).expect("read en"),
                std::fs::read(&fr).expect("read fr"),
                "untranslated locale must be byte-identical to English"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
