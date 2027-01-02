//! Handwriting stored as standard `/Ink` annotations.
//!
//! Strokes drawn together with the same color and width share one annotation. Its appearance
//! stream follows the pen pressure, so every PDF viewer shows the handwriting, and nothing is
//! burned into the page content: strokes can be erased again in a later session.

use crate::edit_in_place::mat_point;
use crate::page::{displayed_size, displayed_to_user};
use crate::{PdfError, Result, RgbColor};
use lopdf::{
    Dictionary, Document, Object, ObjectId, Stream, StringFormat,
    content::{Content, Operation},
    dictionary,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Pen pressure, one string per stroke with one byte per point, parallel to `/InkList`. Only
/// Paperbat writes it.
const PRESSURE_KEY: &[u8] = b"PBInkPressure";

/// Pressure of devices without a pressure sensor. It draws exactly the chosen width.
pub const NEUTRAL_PRESSURE: f32 = 0.5;

fn neutral_pressure() -> f32 {
    NEUTRAL_PRESSURE
}

/// One sample of a stroke: position normalized to the displayed page (origin top-left).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct InkPoint {
    pub x: f32,
    pub y: f32,
    #[serde(default = "neutral_pressure")]
    pub pressure: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InkStroke {
    pub page: u32,
    pub points: Vec<InkPoint>,
    /// Line width in points at neutral pressure.
    pub width: f32,
    pub color: RgbColor,
}

/// Address of one stored stroke. Valid for the file it was listed from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct InkStrokeRef {
    pub page: u32,
    pub annot_index: usize,
    pub stroke_index: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredInkStroke {
    pub at: InkStrokeRef,
    pub stroke: InkStroke,
}

/// Line width in points for a pressure between 0 and 1. The desktop preview uses the same curve.
#[must_use]
pub fn ink_width(base: f32, pressure: f32) -> f32 {
    let pressure = if pressure.is_finite() {
        pressure.clamp(0.0, 1.0)
    } else {
        NEUTRAL_PRESSURE
    };
    base * (0.4 + 1.2 * pressure)
}

fn round2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

/// A stroke in PDF user space.
struct UserStroke {
    points: Vec<(f32, f32)>,
    pressures: Vec<f32>,
}

/// Path operators for one stroke: a curve through the midpoints between samples, which smooths
/// the handwriting. A new path starts only where the rounded line width changes.
fn stroke_ops(stroke: &UserStroke, base_width: f32, ops: &mut Vec<Operation>) {
    let pts = &stroke.points;
    let width_at = |i: usize| {
        let p = stroke.pressures.get(i).copied().unwrap_or(NEUTRAL_PRESSURE);
        (ink_width(base_width, p) * 10.0).round().max(1.0) / 10.0
    };
    let mid = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
    let point = |p: (f32, f32)| -> Vec<Object> { vec![round2(p.0).into(), round2(p.1).into()] };
    match pts.len() {
        0 => {}
        1 => {
            // A tap, such as the dot on an i: a minimal line with round caps.
            ops.push(Operation::new("w", vec![width_at(0).into()]));
            ops.push(Operation::new("m", point(pts[0])));
            ops.push(Operation::new("l", point((pts[0].0 + 0.01, pts[0].1))));
            ops.push(Operation::new("S", vec![]));
        }
        n => {
            let mut current = None::<f32>;
            for i in 0..n {
                let start = if i == 0 {
                    pts[0]
                } else {
                    mid(pts[i - 1], pts[i])
                };
                let width = width_at(i);
                if current != Some(width) {
                    if current.is_some() {
                        ops.push(Operation::new("S", vec![]));
                    }
                    ops.push(Operation::new("w", vec![width.into()]));
                    ops.push(Operation::new("m", point(start)));
                    current = Some(width);
                }
                if i == 0 {
                    ops.push(Operation::new("l", point(mid(pts[0], pts[1]))));
                } else if i == n - 1 {
                    ops.push(Operation::new("l", point(pts[i])));
                } else {
                    let (c, end) = (pts[i], mid(pts[i], pts[i + 1]));
                    let toward = |p: (f32, f32)| {
                        (p.0 + (c.0 - p.0) * 2.0 / 3.0, p.1 + (c.1 - p.1) * 2.0 / 3.0)
                    };
                    let mut curve = point(toward(start));
                    curve.extend(point(toward(end)));
                    curve.extend(point(end));
                    ops.push(Operation::new("c", curve));
                }
            }
            ops.push(Operation::new("S", vec![]));
        }
    }
}

/// Build the `/Ink` annotation dictionary with its appearance stream.
fn build_annotation(
    doc: &mut Document,
    page_id: ObjectId,
    strokes: &[UserStroke],
    width: f32,
    color: RgbColor,
) -> Result<Dictionary> {
    let color = color.clamp();
    let rgb = || -> Vec<Object> { vec![color.r.into(), color.g.into(), color.b.into()] };
    let mut ops = vec![
        Operation::new("q", vec![]),
        Operation::new("RG", rgb()),
        Operation::new("J", vec![1.into()]),
        Operation::new("j", vec![1.into()]),
    ];
    let pad = ink_width(width, 1.0) * 0.5 + 1.0;
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let mut ink_list = Vec::with_capacity(strokes.len());
    let mut pressure_list = Vec::with_capacity(strokes.len());
    for stroke in strokes {
        stroke_ops(stroke, width, &mut ops);
        let mut coords: Vec<Object> = Vec::with_capacity(stroke.points.len() * 2);
        for &(x, y) in &stroke.points {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            coords.push(round2(x).into());
            coords.push(round2(y).into());
        }
        ink_list.push(Object::Array(coords));
        let pressures = stroke.pressures.iter().map(|p| (p * 255.0).round() as u8);
        pressure_list.push(Object::String(
            pressures.collect(),
            StringFormat::Hexadecimal,
        ));
    }
    ops.push(Operation::new("Q", vec![]));
    let rect = || -> Vec<Object> {
        [x0 - pad, y0 - pad, x1 + pad, y1 + pad]
            .map(|v| round2(v).into())
            .to_vec()
    };
    let mut appearance = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "FormType" => 1i64,
            "BBox" => rect(),
            "Resources" => Dictionary::new(),
        },
        Content { operations: ops }.encode()?,
    );
    // An uncompressed stream is still valid, so a failure here does not matter.
    let _ = appearance.compress();
    let appearance_id = doc.add_object(appearance);
    let mut dict = dictionary! {
        "Type" => "Annot",
        "Subtype" => "Ink",
        "Rect" => rect(),
        "P" => Object::Reference(page_id),
        "C" => rgb(),
        "F" => 4i64,
        "BS" => dictionary! { "Type" => "Border", "W" => width, "S" => "S" },
        "InkList" => ink_list,
        "AP" => dictionary! { "N" => Object::Reference(appearance_id) },
    };
    dict.set(PRESSURE_KEY, pressure_list);
    Ok(dict)
}

fn resolve<'a>(doc: &'a Document, obj: &'a Object) -> &'a Object {
    match obj {
        Object::Reference(id) => doc.get_object(*id).unwrap_or(obj),
        _ => obj,
    }
}

fn numbers(doc: &Document, obj: &Object) -> Vec<f32> {
    resolve(doc, obj)
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|v| resolve(doc, v).as_float().ok())
                .collect()
        })
        .unwrap_or_default()
}

fn is_ink(dict: &Dictionary) -> bool {
    dict.get(b"Subtype")
        .and_then(Object::as_name)
        .is_ok_and(|name| name == b"Ink")
}

/// Strokes, width and color of an `/Ink` annotation, in user space.
fn read_annotation(doc: &Document, dict: &Dictionary) -> (Vec<UserStroke>, f32, RgbColor) {
    let pressure_of = |i: usize| -> Vec<f32> {
        dict.get(PRESSURE_KEY)
            .ok()
            .and_then(|o| resolve(doc, o).as_array().ok())
            .and_then(|list| list.get(i))
            .and_then(|o| resolve(doc, o).as_str().ok())
            .map(|bytes| bytes.iter().map(|b| f32::from(*b) / 255.0).collect())
            .unwrap_or_default()
    };
    let ink_list = dict
        .get(b"InkList")
        .ok()
        .and_then(|o| resolve(doc, o).as_array().ok());
    let strokes = ink_list
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, list)| {
            let coords = numbers(doc, list);
            let points: Vec<(f32, f32)> = coords
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| (c[0], c[1]))
                .collect();
            let mut pressures = pressure_of(i);
            pressures.resize(points.len(), NEUTRAL_PRESSURE);
            UserStroke { points, pressures }
        })
        .collect();
    let width = dict
        .get(b"BS")
        .ok()
        .and_then(|o| resolve(doc, o).as_dict().ok())
        .and_then(|bs| bs.get(b"W").ok())
        .and_then(|w| resolve(doc, w).as_float().ok())
        .unwrap_or(1.0);
    let color = match dict.get(b"C").map(|c| numbers(doc, c)).as_deref() {
        Ok([r, g, b]) => RgbColor {
            r: *r,
            g: *g,
            b: *b,
        },
        Ok([gray]) => RgbColor {
            r: *gray,
            g: *gray,
            b: *gray,
        },
        _ => RgbColor {
            r: 0.0,
            g: 0.0,
            b: 0.0,
        },
    };
    (strokes, width, color)
}

/// Move the stored points and width of an `/Ink` annotation along with scaled page content. Its
/// appearance follows `/Rect` on its own.
pub(crate) fn scale_ink(dict: &mut Dictionary, scale: f32, dx: f32, dy: f32) {
    if !is_ink(dict) {
        return;
    }
    if let Ok(lists) = dict.get_mut(b"InkList").and_then(Object::as_array_mut) {
        for list in lists.iter_mut().filter_map(|l| l.as_array_mut().ok()) {
            for (i, value) in list.iter_mut().enumerate() {
                if let Ok(v) = value.as_float() {
                    let shift = if i % 2 == 0 { dx } else { dy };
                    *value = round2(v * scale + shift).into();
                }
            }
        }
    }
    if let Ok(border) = dict.get_mut(b"BS").and_then(Object::as_dict_mut)
        && let Ok(width) = border.get(b"W").and_then(Object::as_float)
    {
        border.set("W", width * scale);
    }
}

/// All strokes of `/Ink` annotations, also those written by other apps.
pub fn list_ink_strokes(input: &Path) -> Result<Vec<StoredInkStroke>> {
    let doc = crate::load::document(input)?;
    let mut out = Vec::new();
    for (page, page_id) in doc.get_pages() {
        let (annots, _) = crate::pro_tools::get_page_annots(&doc, page_id);
        let (page_w, page_h) = displayed_size(&doc, page_id);
        let to_page = crate::pro_tools::invert_affine(displayed_to_user(&doc, page_id));
        for (annot_index, entry) in annots.iter().enumerate() {
            let Ok(dict) = resolve(&doc, entry).as_dict() else {
                continue;
            };
            if !is_ink(dict) {
                continue;
            }
            let (strokes, width, color) = read_annotation(&doc, dict);
            for (stroke_index, stroke) in strokes.into_iter().enumerate() {
                if stroke.points.is_empty() {
                    continue;
                }
                let points = stroke
                    .points
                    .iter()
                    .zip(&stroke.pressures)
                    .map(|(&(ux, uy), &pressure)| {
                        let (x, y) = mat_point(to_page, ux, uy);
                        InkPoint {
                            x: x / page_w,
                            y: 1.0 - y / page_h,
                            pressure,
                        }
                    })
                    .collect();
                out.push(StoredInkStroke {
                    at: InkStrokeRef {
                        page,
                        annot_index,
                        stroke_index,
                    },
                    stroke: InkStroke {
                        page,
                        points,
                        width,
                        color,
                    },
                });
            }
        }
    }
    Ok(out)
}

/// Erase stored strokes and add new ones in a single save.
///
/// An annotation written by Paperbat keeps its other strokes. Ink from other apps is removed as a
/// whole, because its appearance cannot be rebuilt faithfully.
pub fn edit_ink(
    input: &Path,
    erase: &[InkStrokeRef],
    add: &[InkStroke],
    output: &Path,
) -> Result<()> {
    let add: Vec<&InkStroke> = add.iter().filter(|s| !s.points.is_empty()).collect();
    if erase.is_empty() && add.is_empty() {
        return Err(PdfError::InvalidInput("No ink strokes provided".into()));
    }
    let mut doc = crate::load::document(input)?;
    let pages = doc.get_pages();
    let total = pages.len() as u32;
    let page_id_of = |page: u32| {
        pages
            .get(&page)
            .copied()
            .ok_or(PdfError::PageOutOfRange { page, total })
    };

    let mut erase_by_page: BTreeMap<u32, BTreeMap<usize, Vec<usize>>> = BTreeMap::new();
    for at in erase {
        erase_by_page
            .entry(at.page)
            .or_default()
            .entry(at.annot_index)
            .or_default()
            .push(at.stroke_index);
    }
    for (page, by_annot) in erase_by_page {
        let page_id = page_id_of(page)?;
        let (mut annots, annots_ref) = crate::pro_tools::get_page_annots(&doc, page_id);
        // Back to front, so the remaining indexes stay valid.
        for (annot_index, gone) in by_annot.into_iter().rev() {
            let Some(entry) = annots.get(annot_index).cloned() else {
                return Err(PdfError::InvalidInput(format!(
                    "Annotation index {annot_index} out of range on page {page}"
                )));
            };
            let Some(dict) = resolve(&doc, &entry)
                .as_dict()
                .ok()
                .filter(|d| is_ink(d))
                .cloned()
            else {
                return Err(PdfError::InvalidInput(format!(
                    "Annotation {annot_index} on page {page} is not ink"
                )));
            };
            let (strokes, width, color) = read_annotation(&doc, &dict);
            let kept: Vec<UserStroke> = strokes
                .into_iter()
                .enumerate()
                .filter(|(i, s)| !gone.contains(i) && !s.points.is_empty())
                .map(|(_, s)| s)
                .collect();
            if kept.is_empty() || !dict.has(PRESSURE_KEY) {
                annots.remove(annot_index);
                continue;
            }
            let mut next = dict.clone();
            for (key, value) in build_annotation(&mut doc, page_id, &kept, width, color)?.iter() {
                next.set(key.clone(), value.clone());
            }
            match entry {
                Object::Reference(id) => {
                    doc.objects.insert(id, Object::Dictionary(next));
                }
                _ => annots[annot_index] = Object::Dictionary(next),
            }
        }
        crate::pro_tools::set_page_annots(&mut doc, page_id, annots_ref, annots);
    }
    if !erase.is_empty() {
        doc.prune_objects();
    }

    // One annotation per page, width and color, in drawing order.
    let same_pen = |a: &InkStroke, b: &InkStroke| {
        a.page == b.page
            && a.width == b.width
            && (a.color.r, a.color.g, a.color.b) == (b.color.r, b.color.g, b.color.b)
    };
    let mut groups: Vec<Vec<&InkStroke>> = Vec::new();
    for stroke in add {
        match groups.iter_mut().find(|g| same_pen(g[0], stroke)) {
            Some(group) => group.push(stroke),
            None => groups.push(vec![stroke]),
        }
    }
    for group in groups {
        let page_id = page_id_of(group[0].page)?;
        let (page_w, page_h) = displayed_size(&doc, page_id);
        let to_user = displayed_to_user(&doc, page_id);
        let strokes: Vec<UserStroke> = group
            .iter()
            .map(|stroke| UserStroke {
                points: stroke
                    .points
                    .iter()
                    .map(|p| {
                        mat_point(
                            to_user,
                            p.x.clamp(0.0, 1.0) * page_w,
                            (1.0 - p.y.clamp(0.0, 1.0)) * page_h,
                        )
                    })
                    .collect(),
                pressures: stroke
                    .points
                    .iter()
                    .map(|p| p.pressure.clamp(0.0, 1.0))
                    .collect(),
            })
            .collect();
        let width = group[0].width.clamp(0.2, 16.0);
        let dict = build_annotation(&mut doc, page_id, &strokes, width, group[0].color)?;
        let annot_id = doc.add_object(dict);
        let (mut annots, annots_ref) = crate::pro_tools::get_page_annots(&doc, page_id);
        annots.push(Object::Reference(annot_id));
        crate::pro_tools::set_page_annots(&mut doc, page_id, annots_ref, annots);
    }

    crate::save_doc_atomic(&mut doc, output)
}
