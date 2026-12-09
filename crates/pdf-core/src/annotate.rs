use crate::{NormalizedRect, PdfError, Result};
use lopdf::{Document, Object, ObjectId, content::Operation, dictionary};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RgbColor {
    /// Red channel 0.0..=1.0
    pub r: f32,
    /// Green channel 0.0..=1.0
    pub g: f32,
    /// Blue channel 0.0..=1.0
    pub b: f32,
}

impl RgbColor {
    pub fn clamp(self) -> Self {
        Self {
            r: self.r.clamp(0.0, 1.0),
            g: self.g.clamp(0.0, 1.0),
            b: self.b.clamp(0.0, 1.0),
        }
    }
}

fn page_dimensions_pt(doc: &Document, page_id: ObjectId) -> (f32, f32) {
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
                    return ((nums[2] - nums[0]).abs(), (nums[3] - nums[1]).abs());
                }
            }
        }
        current = dict.get(b"Parent").ok().and_then(|p| p.as_reference().ok());
    }
    (595.0, 842.0)
}

fn ensure_helvetica_font(doc: &mut Document, page_id: ObjectId, bold: bool) -> Result<String> {
    let base_font = if bold { "Helvetica-Bold" } else { "Helvetica" };
    let font_key = if bold { "PBHelvB" } else { "PBHelv" };

    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => base_font,
    });

    ensure_resource_entry(doc, page_id, b"Font", font_key.as_bytes(), font_id)?;
    Ok(font_key.to_string())
}

fn ensure_alpha_extgstate(doc: &mut Document, page_id: ObjectId, alpha: f32) -> Result<String> {
    let gs_id = doc.add_object(dictionary! {
        "Type" => "ExtGState",
        "ca" => alpha.clamp(0.05, 1.0),
        "CA" => alpha.clamp(0.05, 1.0),
    });
    let gs_key = format!("PBGS{}", gs_id.0);
    ensure_resource_entry(doc, page_id, b"ExtGState", gs_key.as_bytes(), gs_id)?;
    Ok(gs_key)
}

fn ensure_resource_entry(
    doc: &mut Document,
    page_id: ObjectId,
    category: &[u8],
    name: &[u8],
    target_id: ObjectId,
) -> Result<()> {
    // Resolve or create page's own /Resources dictionary (clone if inherited/indirect so we don't mutate shared dicts unexpectedly)
    let res_obj = {
        let page_dict = doc.get_object(page_id)?.as_dict()?;
        match page_dict.get(b"Resources").ok() {
            Some(Object::Reference(r)) => doc
                .get_object(*r)
                .ok()
                .and_then(|o| o.as_dict().ok())
                .cloned(),
            Some(Object::Dictionary(d)) => Some(d.clone()),
            _ => None,
        }
    };

    let mut resources = res_obj.unwrap_or_default();
    let mut subdict = match resources.get(category).ok() {
        Some(Object::Reference(r)) => doc
            .get_object(*r)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .cloned()
            .unwrap_or_default(),
        Some(Object::Dictionary(d)) => d.clone(),
        _ => lopdf::Dictionary::new(),
    };

    subdict.set(name, Object::Reference(target_id));
    resources.set(category, Object::Dictionary(subdict));

    if let Ok(page_dict) = doc.get_object_mut(page_id).and_then(|o| o.as_dict_mut()) {
        page_dict.set("Resources", Object::Dictionary(resources));
    }
    Ok(())
}

/// Add free-form text directly onto a PDF page at normalized top-left coordinates (0.0..=1.0).
#[allow(clippy::too_many_arguments)]
pub fn add_text_annotation(
    input: &Path,
    page_1based: u32,
    text: &str,
    x_norm: f32,
    y_norm: f32,
    font_size: f32,
    color: RgbColor,
    output: &Path,
) -> Result<()> {
    if text.trim().is_empty() {
        return Err(PdfError::InvalidInput("Text cannot be empty".into()));
    }
    let mut doc = Document::load(input)?;
    let pages = doc.get_pages();
    let total = pages.len() as u32;
    let Some(&page_id) = pages.get(&page_1based) else {
        return Err(PdfError::PageOutOfRange {
            page: page_1based,
            total,
        });
    };

    let font_name = ensure_helvetica_font(&mut doc, page_id, false)?;
    let (page_w, page_h) = page_dimensions_pt(&doc, page_id);
    let size = font_size.clamp(6.0, 96.0);
    let x_pt = x_norm.clamp(0.0, 0.98) * page_w;
    let mut y_pt = (page_h - (y_norm.clamp(0.0, 0.98) * page_h) - size).max(8.0);
    let c = color.clamp();

    let mut content = doc.get_and_decode_page_content(page_id)?;
    content.operations.push(Operation::new("q", vec![]));
    for line in text.lines() {
        content.operations.push(Operation::new("BT", vec![]));
        content.operations.push(Operation::new(
            "rg",
            vec![c.r.into(), c.g.into(), c.b.into()],
        ));
        content.operations.push(Operation::new(
            "Tf",
            vec![Object::Name(font_name.as_bytes().to_vec()), size.into()],
        ));
        content
            .operations
            .push(Operation::new("Td", vec![x_pt.into(), y_pt.into()]));
        content
            .operations
            .push(Operation::new("Tj", vec![Object::string_literal(line)]));
        content.operations.push(Operation::new("ET", vec![]));
        y_pt -= size * 1.28;
    }
    content.operations.push(Operation::new("Q", vec![]));

    doc.change_page_content(page_id, content.encode()?)?;
    let mut file = std::fs::File::create(output)?;
    doc.save_to(&mut file)?;
    Ok(())
}

/// Add a translucent highlight rectangle over a PDF region (preserves text visibility underneath).
pub fn add_highlight_rect(
    input: &Path,
    page_1based: u32,
    rect: NormalizedRect,
    color: RgbColor,
    output: &Path,
) -> Result<()> {
    let mut doc = Document::load(input)?;
    let pages = doc.get_pages();
    let total = pages.len() as u32;
    let Some(&page_id) = pages.get(&page_1based) else {
        return Err(PdfError::PageOutOfRange {
            page: page_1based,
            total,
        });
    };

    let gs_name = ensure_alpha_extgstate(&mut doc, page_id, 0.35)?;
    let (page_w, page_h) = page_dimensions_pt(&doc, page_id);
    let w_pt = rect.width.clamp(0.01, 1.0) * page_w;
    let h_pt = rect.height.clamp(0.01, 1.0) * page_h;
    let x_pt = rect.x.clamp(0.0, 1.0) * page_w;
    let y_pt = (page_h - (rect.y.clamp(0.0, 1.0) * page_h) - h_pt).max(0.0);
    let c = color.clamp();

    let mut content = doc.get_and_decode_page_content(page_id)?;
    content.operations.push(Operation::new("q", vec![]));
    content.operations.push(Operation::new(
        "gs",
        vec![Object::Name(gs_name.into_bytes())],
    ));
    content.operations.push(Operation::new(
        "rg",
        vec![c.r.into(), c.g.into(), c.b.into()],
    ));
    content.operations.push(Operation::new(
        "re",
        vec![x_pt.into(), y_pt.into(), w_pt.into(), h_pt.into()],
    ));
    content.operations.push(Operation::new("f", vec![]));
    content.operations.push(Operation::new("Q", vec![]));

    doc.change_page_content(page_id, content.encode()?)?;
    let mut file = std::fs::File::create(output)?;
    doc.save_to(&mut file)?;
    Ok(())
}

/// Permanently burn a solid opaque black redaction box onto a PDF page.
pub fn add_redact_rect(
    input: &Path,
    page_1based: u32,
    rect: NormalizedRect,
    output: &Path,
) -> Result<()> {
    let mut doc = Document::load(input)?;
    let pages = doc.get_pages();
    let total = pages.len() as u32;
    let Some(&page_id) = pages.get(&page_1based) else {
        return Err(PdfError::PageOutOfRange {
            page: page_1based,
            total,
        });
    };

    let (page_w, page_h) = page_dimensions_pt(&doc, page_id);
    let w_pt = rect.width.clamp(0.01, 1.0) * page_w;
    let h_pt = rect.height.clamp(0.01, 1.0) * page_h;
    let x_pt = rect.x.clamp(0.0, 1.0) * page_w;
    let y_pt = (page_h - (rect.y.clamp(0.0, 1.0) * page_h) - h_pt).max(0.0);

    let mut content = doc.get_and_decode_page_content(page_id)?;
    content.operations.push(Operation::new("q", vec![]));
    content.operations.push(Operation::new(
        "rg",
        vec![0.0.into(), 0.0.into(), 0.0.into()],
    ));
    content.operations.push(Operation::new(
        "re",
        vec![x_pt.into(), y_pt.into(), w_pt.into(), h_pt.into()],
    ));
    content.operations.push(Operation::new("f", vec![]));
    content.operations.push(Operation::new("Q", vec![]));

    doc.change_page_content(page_id, content.encode()?)?;
    let mut file = std::fs::File::create(output)?;
    doc.save_to(&mut file)?;
    Ok(())
}

/// Stamp a crisp bordered vector rubber-stamp (e.g. APPROVED, CONFIDENTIAL, DRAFT, PAID).
pub fn add_stamp(
    input: &Path,
    page_1based: u32,
    label: &str,
    rect: NormalizedRect,
    color: RgbColor,
    output: &Path,
) -> Result<()> {
    let clean = label.trim().to_uppercase();
    if clean.is_empty() {
        return Err(PdfError::InvalidInput("Stamp label cannot be empty".into()));
    }
    let mut doc = Document::load(input)?;
    let pages = doc.get_pages();
    let total = pages.len() as u32;
    let Some(&page_id) = pages.get(&page_1based) else {
        return Err(PdfError::PageOutOfRange {
            page: page_1based,
            total,
        });
    };

    let font_name = ensure_helvetica_font(&mut doc, page_id, true)?;
    let gs_name = ensure_alpha_extgstate(&mut doc, page_id, 0.85)?;
    let (page_w, page_h) = page_dimensions_pt(&doc, page_id);
    let w_pt = rect.width.clamp(0.08, 0.8) * page_w;
    let h_pt = rect.height.clamp(0.03, 0.3) * page_h;
    let x_pt = rect.x.clamp(0.0, 1.0) * page_w;
    let y_pt = (page_h - (rect.y.clamp(0.0, 1.0) * page_h) - h_pt).max(0.0);
    let c = color.clamp();

    let font_size = (h_pt * 0.48).clamp(10.0, 28.0);
    let est_text_w = clean.len() as f32 * font_size * 0.62;
    let text_x = x_pt + ((w_pt - est_text_w).max(6.0) / 2.0);
    let text_y = y_pt + (h_pt - font_size) / 2.0 + font_size * 0.16;

    let mut content = doc.get_and_decode_page_content(page_id)?;
    content.operations.push(Operation::new("q", vec![]));
    content.operations.push(Operation::new(
        "gs",
        vec![Object::Name(gs_name.into_bytes())],
    ));
    // Outer border
    content.operations.push(Operation::new(
        "RG",
        vec![c.r.into(), c.g.into(), c.b.into()],
    ));
    content
        .operations
        .push(Operation::new("w", vec![2.2.into()]));
    content.operations.push(Operation::new(
        "re",
        vec![x_pt.into(), y_pt.into(), w_pt.into(), h_pt.into()],
    ));
    content.operations.push(Operation::new("S", vec![]));
    // Label text
    content.operations.push(Operation::new("BT", vec![]));
    content.operations.push(Operation::new(
        "rg",
        vec![c.r.into(), c.g.into(), c.b.into()],
    ));
    content.operations.push(Operation::new(
        "Tf",
        vec![
            Object::Name(font_name.as_bytes().to_vec()),
            font_size.into(),
        ],
    ));
    content
        .operations
        .push(Operation::new("Td", vec![text_x.into(), text_y.into()]));
    content
        .operations
        .push(Operation::new("Tj", vec![Object::string_literal(clean)]));
    content.operations.push(Operation::new("ET", vec![]));
    content.operations.push(Operation::new("Q", vec![]));

    doc.change_page_content(page_id, content.encode()?)?;
    let mut file = std::fs::File::create(output)?;
    doc.save_to(&mut file)?;
    Ok(())
}

/// Stamp a centered diagonal watermark across every page of a PDF.
pub fn add_watermark(
    input: &Path,
    text: &str,
    opacity: f32,
    font_size: f32,
    output: &Path,
) -> Result<u32> {
    let clean = text.trim();
    if clean.is_empty() {
        return Err(PdfError::InvalidInput(
            "Watermark text cannot be empty".into(),
        ));
    }
    let mut doc = Document::load(input)?;
    let page_ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let count = page_ids.len() as u32;
    let size = font_size.clamp(18.0, 120.0);
    let alpha = opacity.clamp(0.05, 0.8);

    // 45-degree rotation matrix components
    let cos45 = std::f32::consts::FRAC_1_SQRT_2;
    let sin45 = std::f32::consts::FRAC_1_SQRT_2;

    for page_id in page_ids {
        let font_name = ensure_helvetica_font(&mut doc, page_id, true)?;
        let gs_name = ensure_alpha_extgstate(&mut doc, page_id, alpha)?;
        let (page_w, page_h) = page_dimensions_pt(&doc, page_id);

        let approx_w = clean.len() as f32 * size * 0.55;
        let cx = page_w * 0.5 - (approx_w * cos45) * 0.5;
        let cy = page_h * 0.5 - (approx_w * sin45) * 0.5;

        let mut content = doc.get_and_decode_page_content(page_id)?;
        content.operations.push(Operation::new("q", vec![]));
        content.operations.push(Operation::new(
            "gs",
            vec![Object::Name(gs_name.into_bytes())],
        ));
        content.operations.push(Operation::new("BT", vec![]));
        content.operations.push(Operation::new(
            "rg",
            vec![0.45.into(), 0.45.into(), 0.5.into()],
        ));
        content.operations.push(Operation::new(
            "Tf",
            vec![Object::Name(font_name.as_bytes().to_vec()), size.into()],
        ));
        content.operations.push(Operation::new(
            "Tm",
            vec![
                cos45.into(),
                sin45.into(),
                (-sin45).into(),
                cos45.into(),
                cx.into(),
                cy.into(),
            ],
        ));
        content
            .operations
            .push(Operation::new("Tj", vec![Object::string_literal(clean)]));
        content.operations.push(Operation::new("ET", vec![]));
        content.operations.push(Operation::new("Q", vec![]));

        doc.change_page_content(page_id, content.encode()?)?;
    }

    let mut file = std::fs::File::create(output)?;
    doc.save_to(&mut file)?;
    Ok(count)
}
