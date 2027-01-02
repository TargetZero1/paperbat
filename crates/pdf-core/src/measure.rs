//! Calibrated engineering measurements (distance, perimeter, area) for PDF drawings.
//!
//! Coordinates use top-left normalized page fractions (`NormPoint` in `[0.0..=1.0]`),
//! mapped into the page's visible displayed dimensions (crop and rotation aware).

use crate::page::{begin_overlay, displayed_size, winansi};
use crate::pro_tools::NormPoint;
use crate::{PdfError, Result};
use lopdf::{Dictionary, Document, Object, ObjectId, content::Operation, dictionary};
use serde::{Deserialize, Serialize};
use std::path::Path;

const POINTS_PER_INCH: f64 = 72.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MeasurementUnit {
    Pt,
    In,
    Mm,
    Cm,
    M,
    Ft,
}

impl MeasurementUnit {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "pt" | "point" | "points" => Some(Self::Pt),
            "in" | "inch" | "inches" => Some(Self::In),
            "mm" | "millimeter" | "millimeters" => Some(Self::Mm),
            "cm" | "centimeter" | "centimeters" => Some(Self::Cm),
            "m" | "meter" | "meters" => Some(Self::M),
            "ft" | "foot" | "feet" => Some(Self::Ft),
            _ => None,
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Self::Pt => "pt",
            Self::In => "in",
            Self::Mm => "mm",
            Self::Cm => "cm",
            Self::M => "m",
            Self::Ft => "ft",
        }
    }

    pub fn area_suffix(self) -> &'static str {
        match self {
            Self::Pt => "pt^2",
            Self::In => "in^2",
            Self::Mm => "mm^2",
            Self::Cm => "cm^2",
            Self::M => "m^2",
            Self::Ft => "ft^2",
        }
    }

    /// Number of units per 1 PDF point (`1 pt = 1/72 in`).
    pub fn units_per_pt(self) -> f64 {
        match self {
            Self::Pt => 1.0,
            Self::In => 1.0 / POINTS_PER_INCH,
            Self::Mm => 25.4 / POINTS_PER_INCH,
            Self::Cm => 2.54 / POINTS_PER_INCH,
            Self::M => 0.0254 / POINTS_PER_INCH,
            Self::Ft => 1.0 / (POINTS_PER_INCH * 12.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MeasurementKind {
    Distance,
    Perimeter,
    Area,
}

impl MeasurementKind {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "distance" | "dist" | "length" | "line" => Some(Self::Distance),
            "perimeter" | "perim" | "polyline" => Some(Self::Perimeter),
            "area" | "polygon" => Some(Self::Area),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct MeasurementCalibration {
    pub units_per_pt: f64,
    pub unit: MeasurementUnit,
    pub reference_pt: f64,
    pub known_value: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeasurementResult {
    pub page_number: u32,
    pub kind: MeasurementKind,
    pub unit: MeasurementUnit,
    pub value: f64,
    pub formatted: String,
    pub raw_value_pt: f64,
    pub scale_units_per_pt: f64,
    pub points_pt: Vec<[f32; 2]>,
}

fn validate_point(p: NormPoint) -> Result<()> {
    if !p.x.is_finite() || !p.y.is_finite() {
        return Err(PdfError::InvalidInput(
            "Measurement coordinates must be finite numbers".into(),
        ));
    }
    Ok(())
}

fn norm_to_displayed_pt(page_w: f32, page_h: f32, p: NormPoint) -> [f32; 2] {
    [
        p.x.clamp(0.0, 1.0) * page_w,
        page_h - p.y.clamp(0.0, 1.0) * page_h,
    ]
}

fn seg_len(a: [f32; 2], b: [f32; 2]) -> f64 {
    let dx = f64::from(b[0]) - f64::from(a[0]);
    let dy = f64::from(b[1]) - f64::from(a[1]);
    (dx * dx + dy * dy).sqrt()
}

/// Derive a drawing scale calibration from a known reference segment `(p1, p2)`.
pub fn calibrate_scale(
    page_w: f32,
    page_h: f32,
    p1: NormPoint,
    p2: NormPoint,
    known_value: f64,
    unit: MeasurementUnit,
) -> Result<MeasurementCalibration> {
    validate_point(p1)?;
    validate_point(p2)?;
    if !known_value.is_finite() || known_value <= 0.0 {
        return Err(PdfError::InvalidInput(
            "Calibration known_value must be a positive finite number".into(),
        ));
    }
    let a = norm_to_displayed_pt(page_w, page_h, p1);
    let b = norm_to_displayed_pt(page_w, page_h, p2);
    let ref_pt = seg_len(a, b);
    if ref_pt < 0.1 {
        return Err(PdfError::InvalidInput(
            "Calibration reference points are too close together".into(),
        ));
    }
    Ok(MeasurementCalibration {
        units_per_pt: known_value / ref_pt,
        unit,
        reference_pt: ref_pt,
        known_value,
    })
}

/// Compute a distance, perimeter, or polygon area in displayed page space.
pub fn measure_points(
    page_number: u32,
    page_w: f32,
    page_h: f32,
    kind: MeasurementKind,
    points: &[NormPoint],
    unit: MeasurementUnit,
    calibration: Option<&MeasurementCalibration>,
) -> Result<MeasurementResult> {
    let min_pts = match kind {
        MeasurementKind::Distance | MeasurementKind::Perimeter => 2,
        MeasurementKind::Area => 3,
    };
    if points.len() < min_pts {
        return Err(PdfError::InvalidInput(format!(
            "{kind:?} measurement requires at least {min_pts} points"
        )));
    }
    for &p in points {
        validate_point(p)?;
    }

    let pts_pt: Vec<[f32; 2]> = points
        .iter()
        .map(|&p| norm_to_displayed_pt(page_w, page_h, p))
        .collect();

    let (eff_unit, scale) = match calibration {
        Some(cal) if cal.units_per_pt.is_finite() && cal.units_per_pt > 0.0 => {
            (cal.unit, cal.units_per_pt)
        }
        _ => (unit, unit.units_per_pt()),
    };

    let (raw_pt, value, formatted) = match kind {
        MeasurementKind::Distance => {
            let mut sum = 0.0;
            for w in pts_pt.windows(2) {
                sum += seg_len(w[0], w[1]);
            }
            let val = sum * scale;
            (sum, val, format!("{val:.2} {}", eff_unit.suffix()))
        }
        MeasurementKind::Perimeter => {
            let mut sum = 0.0;
            for w in pts_pt.windows(2) {
                sum += seg_len(w[0], w[1]);
            }
            if pts_pt.len() >= 3 {
                sum += seg_len(pts_pt[pts_pt.len() - 1], pts_pt[0]);
            }
            let val = sum * scale;
            (sum, val, format!("{val:.2} {}", eff_unit.suffix()))
        }
        MeasurementKind::Area => {
            let mut twice_area = 0.0;
            for i in 0..pts_pt.len() {
                let a = pts_pt[i];
                let b = pts_pt[(i + 1) % pts_pt.len()];
                twice_area += f64::from(a[0]) * f64::from(b[1]) - f64::from(b[0]) * f64::from(a[1]);
            }
            let area_pt = twice_area.abs() * 0.5;
            let val = area_pt * scale * scale;
            (area_pt, val, format!("{val:.2} {}", eff_unit.area_suffix()))
        }
    };

    Ok(MeasurementResult {
        page_number,
        kind,
        unit: eff_unit,
        value,
        formatted,
        raw_value_pt: raw_pt,
        scale_units_per_pt: scale,
        points_pt: pts_pt,
    })
}

fn page_id_and_size(doc: &Document, page_number: u32) -> Result<(ObjectId, f32, f32)> {
    let pages = doc.get_pages();
    let total = pages.len() as u32;
    let Some(&page_id) = pages.get(&page_number) else {
        return Err(PdfError::PageOutOfRange {
            page: page_number,
            total,
        });
    };
    let (w, h) = displayed_size(doc, page_id);
    Ok((page_id, w, h))
}

/// Measure distance, perimeter, or area on a specific page without modifying the PDF.
pub fn measure_on_page(
    input: &Path,
    page_number: u32,
    kind: MeasurementKind,
    points: &[NormPoint],
    unit: MeasurementUnit,
    calibration: Option<&MeasurementCalibration>,
) -> Result<MeasurementResult> {
    let doc = crate::load::document(input)?;
    let (_page_id, w, h) = page_id_and_size(&doc, page_number)?;
    measure_points(page_number, w, h, kind, points, unit, calibration)
}

fn ensure_meas_font(doc: &mut Document, page_id: ObjectId) -> &'static str {
    const FONT_KEY: &str = "PBMeasF";
    let has_font = doc
        .get_object(page_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|pd| pd.get(b"Resources").ok())
        .and_then(|r| match r {
            Object::Reference(id) => doc.get_object(*id).ok().and_then(|o| o.as_dict().ok()),
            Object::Dictionary(d) => Some(d),
            _ => None,
        })
        .and_then(|rd| rd.get(b"Font").ok())
        .and_then(|f| match f {
            Object::Reference(id) => doc.get_object(*id).ok().and_then(|o| o.as_dict().ok()),
            Object::Dictionary(d) => Some(d),
            _ => None,
        })
        .is_some_and(|fd| fd.has(FONT_KEY.as_bytes()));
    if has_font {
        return FONT_KEY;
    }

    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });

    let res_obj = doc
        .get_object(page_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|pd| pd.get(b"Resources").ok())
        .cloned();
    let mut resources = match res_obj {
        Some(Object::Reference(id)) => doc
            .get_object(id)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .cloned()
            .unwrap_or_default(),
        Some(Object::Dictionary(d)) => d,
        _ => Dictionary::new(),
    };
    let fonts_obj = resources.get(b"Font").ok().cloned();
    let mut fonts = match fonts_obj {
        Some(Object::Reference(id)) => doc
            .get_object(id)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .cloned()
            .unwrap_or_default(),
        Some(Object::Dictionary(d)) => d,
        _ => Dictionary::new(),
    };
    fonts.set(FONT_KEY, Object::Reference(font_id));
    resources.set("Font", Object::Dictionary(fonts));
    if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
        pd.set("Resources", Object::Dictionary(resources));
    }
    FONT_KEY
}

/// Measure on `page_number` and bake a crisp vector overlay + value label onto `output`.
pub fn annotate_measurement(
    input: &Path,
    page_number: u32,
    kind: MeasurementKind,
    points: &[NormPoint],
    unit: MeasurementUnit,
    calibration: Option<&MeasurementCalibration>,
    output: &Path,
) -> Result<MeasurementResult> {
    let mut doc = crate::load::document(input)?;
    let (page_id, page_w, page_h) = page_id_and_size(&doc, page_number)?;
    let result = measure_points(page_number, page_w, page_h, kind, points, unit, calibration)?;
    let font_key = ensure_meas_font(&mut doc, page_id);

    let mut content = begin_overlay(&doc, page_id)?;
    let ops = &mut content.operations;

    // Teal engineering linework (#0F766E)
    ops.push(Operation::new(
        "RG",
        vec![0.06.into(), 0.46.into(), 0.43.into()],
    ));
    ops.push(Operation::new(
        "rg",
        vec![0.06.into(), 0.46.into(), 0.43.into()],
    ));
    ops.push(Operation::new("w", vec![1.5.into()]));

    let pts = &result.points_pt;
    ops.push(Operation::new(
        "m",
        vec![pts[0][0].into(), pts[0][1].into()],
    ));
    for p in &pts[1..] {
        ops.push(Operation::new("l", vec![p[0].into(), p[1].into()]));
    }
    if matches!(kind, MeasurementKind::Perimeter | MeasurementKind::Area) && pts.len() >= 3 {
        ops.push(Operation::new("h", vec![]));
    }
    ops.push(Operation::new("S", vec![]));

    // Draw perpendicular end ticks for simple 2-point distance measurements
    if kind == MeasurementKind::Distance && pts.len() == 2 {
        let dx = pts[1][0] - pts[0][0];
        let dy = pts[1][1] - pts[0][1];
        let len = dx.hypot(dy).max(0.001);
        let nx = -dy / len * 5.0;
        let ny = dx / len * 5.0;
        for p in pts {
            ops.push(Operation::new(
                "m",
                vec![(p[0] - nx).into(), (p[1] - ny).into()],
            ));
            ops.push(Operation::new(
                "l",
                vec![(p[0] + nx).into(), (p[1] + ny).into()],
            ));
            ops.push(Operation::new("S", vec![]));
        }
    }

    // Label position: midpoint for distance, centroid for perimeter/area
    let (sum_x, sum_y) = pts
        .iter()
        .fold((0.0f32, 0.0f32), |(sx, sy), p| (sx + p[0], sy + p[1]));
    let n = pts.len() as f32;
    let cx = sum_x / n;
    let cy = sum_y / n;

    let font_size = 9.0f32;
    let pad_x = 4.0f32;
    let label_w = (result.formatted.len() as f32 * font_size * 0.54 + pad_x * 2.0).max(28.0);
    let label_h = font_size + 5.0;
    let bx = (cx - label_w * 0.5).clamp(2.0, (page_w - label_w - 2.0).max(2.0));
    let by = (cy + 4.0).clamp(2.0, (page_h - label_h - 2.0).max(2.0));

    // White pill box with subtle teal border
    ops.push(Operation::new("w", vec![0.8.into()]));
    ops.push(Operation::new(
        "rg",
        vec![1.0.into(), 1.0.into(), 1.0.into()],
    ));
    ops.push(Operation::new(
        "RG",
        vec![0.06.into(), 0.46.into(), 0.43.into()],
    ));
    ops.push(Operation::new(
        "re",
        vec![bx.into(), by.into(), label_w.into(), label_h.into()],
    ));
    ops.push(Operation::new("B", vec![]));

    ops.push(Operation::new("BT", vec![]));
    ops.push(Operation::new(
        "rg",
        vec![0.04.into(), 0.30.into(), 0.28.into()],
    ));
    ops.push(Operation::new(
        "Tf",
        vec![Object::Name(font_key.as_bytes().to_vec()), font_size.into()],
    ));
    ops.push(Operation::new(
        "Td",
        vec![(bx + pad_x).into(), (by + 3.5).into()],
    ));
    ops.push(Operation::new("Tj", vec![winansi(&result.formatted)]));
    ops.push(Operation::new("ET", vec![]));
    ops.push(Operation::new("Q", vec![]));

    doc.change_page_content(page_id, content.encode()?)?;
    crate::save_doc_atomic(&mut doc, output)?;
    Ok(result)
}
