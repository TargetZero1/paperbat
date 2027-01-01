use crate::edit_in_place::mat_point;
use crate::page::{begin_overlay, displayed_size, winansi};
use crate::pro_tools::encode_pdf_text_string;
use crate::{NormalizedRect, PdfError, Result};
use lopdf::{Document, Object, ObjectId, content::Operation, dictionary};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RgbColor {
    /// Red channel 0.0..=1.0
    pub r: f32,
    /// Green channel 0.0..=1.0
    pub g: f32,
    /// Blue channel 0.0..=1.0
    pub b: f32,
}

impl Default for RgbColor {
    fn default() -> Self {
        Self {
            r: 0.08,
            g: 0.08,
            b: 0.10,
        }
    }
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

#[allow(dead_code)]
fn ensure_helvetica_font(doc: &mut Document, page_id: ObjectId, bold: bool) -> Result<String> {
    let base_font = if bold { "Helvetica-Bold" } else { "Helvetica" };
    let font_key = if bold { "PBHelvB" } else { "PBHelv" };

    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => base_font, "Encoding" => "WinAnsiEncoding",
    });

    ensure_resource_entry(doc, page_id, b"Font", font_key.as_bytes(), font_id)?;
    Ok(font_key.to_string())
}

fn ensure_alpha_extgstate(doc: &mut Document, page_id: ObjectId, alpha: f32) -> Result<String> {
    ensure_extgstate(doc, page_id, alpha, false)
}

/// ExtGState for translucent marker fills. `/BM /Multiply` tints the paper like a highlighter
/// while dark text underneath keeps its colour (multiplying by black leaves black), instead of
/// a normal-blend overlay washing the glyphs out to a pale tint.
fn ensure_marker_extgstate(doc: &mut Document, page_id: ObjectId, alpha: f32) -> Result<String> {
    ensure_extgstate(doc, page_id, alpha, true)
}

fn ensure_extgstate(
    doc: &mut Document,
    page_id: ObjectId,
    alpha: f32,
    multiply: bool,
) -> Result<String> {
    let mut gs_dict = dictionary! {
        "Type" => "ExtGState",
        "ca" => alpha.clamp(0.05, 1.0),
        "CA" => alpha.clamp(0.05, 1.0),
    };
    if multiply {
        gs_dict.set("BM", Object::Name(b"Multiply".to_vec()));
    }
    let gs_id = doc.add_object(gs_dict);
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
    // Own copy, including inherited entries, so shared dictionaries are never mutated
    let mut resources = crate::edit_in_place::page_resources(doc, page_id);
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AddTextOptions {
    pub align: Option<String>,
    pub highlight_color: Option<RgbColor>,
    pub script: Option<String>,
    pub letter_spacing: f32,
    pub line_height: f32,
}

/// Add free-form styled text onto a PDF page with full Word-grade options (system TTF fonts,
/// alignment, highlight background, sub/superscript, letter spacing, line height).
#[allow(clippy::too_many_arguments)]
pub fn add_text_annotation_rich(
    input: &Path,
    page_1based: u32,
    text: &str,
    x_norm: f32,
    y_norm: f32,
    font_size: f32,
    font_family: &str,
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    color: RgbColor,
    options: &AddTextOptions,
    output: &Path,
) -> Result<()> {
    if text.trim().is_empty() {
        return Err(PdfError::InvalidInput("Text cannot be empty".into()));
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

    let needs_unicode = crate::edit_in_place::encode_winansi_lines_strict(text).is_none()
        || crate::rtl::has_rtl_chars(text);
    let mut embedded_widths: Option<[u16; 256]> = None;
    let mut unicode_fallback: Option<crate::fonts::UnicodeFontFallback> = None;
    let (font_name, fam) = if needs_unicode {
        let raw_lines: Vec<&str> = text.split('\n').map(|s| s.trim_end_matches('\r')).collect();
        let pref = (!font_family.is_empty()
            && !matches!(font_family, "sans" | "serif" | "mono" | "original"))
        .then_some(font_family);
        let fb = crate::fonts::embed_unicode_fallback_text(
            &mut doc, page_id, &raw_lines, pref, bold, italic,
        )?;
        let fk = fb.font_key.clone();
        let ff = fb.font_family.clone();
        unicode_fallback = Some(fb);
        (fk, ff)
    } else if matches!(font_family, "sans" | "serif" | "mono") || font_family.is_empty() {
        let f = match font_family {
            "serif" => "serif",
            "mono" => "mono",
            _ => "sans",
        };
        let fk =
            crate::edit_in_place::ensure_edit_standard_font(&mut doc, page_id, f, bold, italic)?;
        (fk, f.to_string())
    } else if let Some(emb) =
        crate::fonts::ensure_system_ttf_font(&mut doc, page_id, font_family, bold, italic)?
    {
        embedded_widths = Some(emb.widths_1000);
        (
            emb.font_key,
            crate::fonts::classify_fallback_family(font_family).to_string(),
        )
    } else {
        let fallback_fam = crate::fonts::classify_fallback_family(font_family);
        let fk = crate::edit_in_place::ensure_edit_standard_font(
            &mut doc,
            page_id,
            fallback_fam,
            bold,
            italic,
        )?;
        (fk, fallback_fam.to_string())
    };

    let (page_w, page_h) = displayed_size(&doc, page_id);
    let size = font_size.clamp(4.0, 144.0);
    let eff_size = if matches!(options.script.as_deref(), Some("sub" | "sup")) {
        size * 0.62
    } else {
        size
    };
    let x_pt = x_norm.clamp(0.0, 0.98) * page_w;
    let y_pt = (page_h - (y_norm.clamp(0.0, 0.98) * page_h) - eff_size * 0.90).max(8.0);
    let align = options.align.as_deref().unwrap_or_else(|| {
        if crate::rtl::is_rtl_dominant(text) {
            "right"
        } else {
            "left"
        }
    });
    let (px, anchor_x1) = match align {
        "center" => (x_pt, x_pt),
        "right" => (0.0, x_pt.max(page_w * 0.08)),
        "justify" => (x_pt, (page_w - 24.0).max(x_pt + 120.0)),
        _ => (x_pt, page_w),
    };

    let mut content = begin_overlay(&doc, page_id)?;
    let render_params = crate::edit_in_place::ReplacementRenderParams {
        font_key: &font_name,
        font_family: &fam,
        bold,
        embedded_widths: embedded_widths.as_ref(),
        size,
        px,
        py: y_pt,
        anchor_x1,
        page_bounds_x: (0.0, page_w),
        align,
        angle_deg: 0.0,
        color: color.clamp(),
        highlight_color: options.highlight_color,
        underline,
        strikethrough,
        script: options.script.as_deref().unwrap_or("normal"),
        letter_spacing: options.letter_spacing,
        line_height: if options.line_height > 0.05 {
            options.line_height
        } else {
            1.28
        },
        new_text: text,
    };
    if let Some(fb) = unicode_fallback.as_ref() {
        crate::edit_in_place::append_unicode_fallback_ops(
            &mut content.operations,
            &render_params,
            fb,
        );
    } else {
        crate::edit_in_place::append_replacement_text_ops(&mut content.operations, &render_params);
    }
    content.operations.push(Operation::new("Q", vec![]));

    doc.change_page_content(page_id, content.encode()?)?;
    crate::save_doc_atomic(&mut doc, output)?;
    Ok(())
}

/// Add free-form styled text onto a PDF page at normalized top-left coordinates (0.0..=1.0).
#[allow(clippy::too_many_arguments)]
pub fn add_text_annotation_styled(
    input: &Path,
    page_1based: u32,
    text: &str,
    x_norm: f32,
    y_norm: f32,
    font_size: f32,
    font_family: &str,
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    color: RgbColor,
    output: &Path,
) -> Result<()> {
    add_text_annotation_rich(
        input,
        page_1based,
        text,
        x_norm,
        y_norm,
        font_size,
        font_family,
        bold,
        italic,
        underline,
        strikethrough,
        color,
        &AddTextOptions::default(),
        output,
    )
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
    add_text_annotation_styled(
        input,
        page_1based,
        text,
        x_norm,
        y_norm,
        font_size,
        "sans",
        false,
        false,
        false,
        false,
        color,
        output,
    )
}

/// Add a translucent highlight rectangle over a PDF region (preserves text visibility underneath).
pub fn add_highlight_rect(
    input: &Path,
    page_1based: u32,
    rect: NormalizedRect,
    color: RgbColor,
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

    let gs_name = ensure_marker_extgstate(&mut doc, page_id, 0.35)?;
    let (page_w, page_h) = displayed_size(&doc, page_id);
    let w_pt = rect.width.clamp(0.005, 1.0) * page_w;
    let h_pt = rect.height.clamp(0.005, 1.0) * page_h;
    let x_pt = rect.x.clamp(0.0, 1.0) * page_w;
    let y_pt = (page_h - (rect.y.clamp(0.0, 1.0) * page_h) - h_pt).max(0.0);
    let c = color.clamp();

    // Register a lightweight /Highlight annotation entry so the document Comments list can
    // focus it, and remove the fill again later through its `/PBHlId` tag.
    let to_user = crate::page::displayed_to_user(&doc, page_id);
    let (ux0, uy0) = mat_point(to_user, x_pt, y_pt);
    let (ux1, uy1) = mat_point(to_user, x_pt + w_pt, y_pt + h_pt);
    let annot_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Highlight",
        "Rect" => vec![ux0.min(ux1).into(), uy0.min(uy1).into(), ux0.max(ux1).into(), uy0.max(uy1).into()],
        "C" => vec![c.r.into(), c.g.into(), c.b.into()],
        "F" => 4i64,
    });
    let marker_tag = attach_highlight_marker(&mut doc, annot_id);

    let mut content = begin_overlay(&doc, page_id)?;
    let ops = &mut content.operations;
    begin_highlight_marker(ops, &marker_tag);
    ops.push(Operation::new(
        "gs",
        vec![Object::Name(gs_name.into_bytes())],
    ));
    ops.push(Operation::new(
        "rg",
        vec![c.r.into(), c.g.into(), c.b.into()],
    ));
    ops.push(Operation::new(
        "re",
        vec![x_pt.into(), y_pt.into(), w_pt.into(), h_pt.into()],
    ));
    ops.push(Operation::new("f", vec![]));
    ops.push(Operation::new("EMC", vec![]));
    ops.push(Operation::new("Q", vec![]));

    doc.change_page_content(page_id, content.encode()?)?;
    push_page_annotation(&mut doc, page_id, annot_id);

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(())
}

/// Marked-content tag name wrapping each burned-in highlight fill. The annotation's `/PBHlId`
/// carries the same unique tag, so `delete_annotation` can find and strip the fill's operators
/// even in a later session after the file has been saved and reopened.
pub(crate) const HIGHLIGHT_MARKER_TAG: &[u8] = b"PBHl";

/// Stamp a fresh `/PBHlId` (derived from the annotation's object number, unique per document)
/// onto `annot_id` and return it as the marked-content tag for the highlight fill.
fn attach_highlight_marker(doc: &mut Document, annot_id: ObjectId) -> String {
    let tag = format!("PBHl-{}x{}", annot_id.0, annot_id.1);
    if let Ok(dict) = doc.get_object_mut(annot_id).and_then(Object::as_dict_mut) {
        dict.set("PBHlId", lopdf::text_string(&tag));
    }
    tag
}

/// Open the marked-content block that wraps a highlight's fill operators.
fn begin_highlight_marker(ops: &mut Vec<Operation>, tag: &str) {
    ops.push(Operation::new(
        "BDC",
        vec![
            Object::Name(HIGHLIGHT_MARKER_TAG.to_vec()),
            Object::Dictionary(dictionary! {
                "Id" => lopdf::text_string(tag),
            }),
        ],
    ));
}

/// Append a reference to a newly created annotation object to the page's `/Annots` array,
/// whether it is stored inline or behind an indirect reference.
fn push_page_annotation(doc: &mut Document, page_id: ObjectId, annot_id: ObjectId) {
    let (mut annots, annots_ref) = match doc
        .get_object(page_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| d.get(b"Annots").ok())
    {
        Some(Object::Array(arr)) => (arr.clone(), None),
        Some(Object::Reference(r)) => (
            doc.get_object(*r)
                .ok()
                .and_then(|o| o.as_array().ok())
                .cloned()
                .unwrap_or_default(),
            Some(*r),
        ),
        _ => (Vec::new(), None),
    };
    annots.push(Object::Reference(annot_id));
    if let Some(r) = annots_ref {
        doc.objects.insert(r, Object::Array(annots));
    } else if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
        pd.set("Annots", Object::Array(annots));
    }
}

/// Opacity of the marker fill applied by [`add_text_highlight`], shared with the annotation.
const TEXT_HIGHLIGHT_ALPHA: f32 = 0.38;

/// Merge selection rectangles that belong to the same text line into single line runs.
///
/// A wrapped text selection arrives as one rectangle per line fragment. Fragments that share a
/// line (vertical overlap over half their height and similar height) and sit next to each other
/// (horizontal gap at most 1% of the page width) are joined, so each line is filled once and
/// stored as one annotation quad. Rectangles are clamped to the page and empty ones dropped.
fn merge_line_rects(rects: &[NormalizedRect]) -> Vec<NormalizedRect> {
    let mut clean: Vec<NormalizedRect> = rects
        .iter()
        .filter_map(|r| {
            if !(r.x.is_finite() && r.y.is_finite() && r.width.is_finite() && r.height.is_finite())
            {
                return None;
            }
            let x0 = r.x.clamp(0.0, 1.0);
            let y0 = r.y.clamp(0.0, 1.0);
            let x1 = (r.x + r.width).clamp(0.0, 1.0);
            let y1 = (r.y + r.height).clamp(0.0, 1.0);
            (x1 - x0 > 1e-4 && y1 - y0 > 1e-4).then_some(NormalizedRect {
                x: x0,
                y: y0,
                width: x1 - x0,
                height: y1 - y0,
            })
        })
        .collect();
    clean.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
    let mut merged: Vec<NormalizedRect> = Vec::with_capacity(clean.len());
    for r in clean {
        let same_line = merged.iter_mut().find(|m| {
            let overlap = (m.y + m.height).min(r.y + r.height) - m.y.max(r.y);
            let similar_height = (m.height - r.height).abs() <= 0.5 * m.height.max(r.height);
            let gap = (r.x - (m.x + m.width)).max(m.x - (r.x + r.width));
            overlap > 0.5 * m.height.min(r.height) && similar_height && gap <= 0.01
        });
        if let Some(m) = same_line {
            let right = (m.x + m.width).max(r.x + r.width);
            let bottom = (m.y + m.height).max(r.y + r.height);
            m.x = m.x.min(r.x);
            m.y = m.y.min(r.y);
            m.width = right - m.x;
            m.height = bottom - m.y;
        } else {
            merged.push(r);
        }
    }
    merged
}

/// Order the four corners of one highlight rectangle as a PDF `/QuadPoints` quad:
/// upper-left, upper-right, lower-left, lower-right in default user space (y up), which is
/// independent of the page's `/Rotate` value. Returns `(ux0, uy0, ux1, uy1, [8 points])`.
#[allow(clippy::type_complexity)]
fn highlight_quad(
    to_user: [f32; 6],
    x_pt: f32,
    y_pt: f32,
    w_pt: f32,
    h_pt: f32,
) -> (f32, f32, f32, f32, [(f32, f32); 4]) {
    let mut pts = [
        mat_point(to_user, x_pt, y_pt + h_pt),
        mat_point(to_user, x_pt + w_pt, y_pt + h_pt),
        mat_point(to_user, x_pt, y_pt),
        mat_point(to_user, x_pt + w_pt, y_pt),
    ];
    // Top edge first (descending y), left before right on exact ties.
    pts.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.total_cmp(&b.0)));
    let (ul, ur) = if pts[0].0 <= pts[1].0 {
        (pts[0], pts[1])
    } else {
        (pts[1], pts[0])
    };
    let (ll, lr) = if pts[2].0 <= pts[3].0 {
        (pts[2], pts[3])
    } else {
        (pts[3], pts[2])
    };
    let min_x = ul.0.min(ur.0).min(ll.0).min(lr.0);
    let max_x = ul.0.max(ur.0).max(ll.0).max(lr.0);
    let min_y = ul.1.min(ur.1).min(ll.1).min(lr.1);
    let max_y = ul.1.max(ur.1).max(ll.1).max(lr.1);
    (min_x, min_y, max_x, max_y, [ul, ur, ll, lr])
}

/// Kind of text-selection markup annotation written onto a PDF page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TextMarkupKind {
    Highlight,
    Underline,
    StrikeOut,
}

impl TextMarkupKind {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "highlight" => Some(Self::Highlight),
            "underline" => Some(Self::Underline),
            "strikeout" | "strikethrough" | "strike" => Some(Self::StrikeOut),
            _ => None,
        }
    }

    pub fn pdf_subtype(self) -> &'static str {
        match self {
            Self::Highlight => "Highlight",
            Self::Underline => "Underline",
            Self::StrikeOut => "StrikeOut",
        }
    }
}

/// Highlight selected text with a translucent marker fill that follows the selected lines.
///
/// `rects` are normalized top-left rectangles (one per selected line or line fragment, as
/// produced by the text selection layer), so the marker follows the words of a passage instead
/// of boxing a rectangular region over neighbouring lines. The fill is written into the page
/// content (so every viewer, including Paperbat's own renderer, shows it) and a standard
/// `/Highlight` text-markup annotation with `/QuadPoints` and the selected `text` as `/Contents`
/// is registered for other PDF tools and for the Comments list.
pub fn add_text_highlight(
    input: &Path,
    page_1based: u32,
    rects: &[NormalizedRect],
    color: RgbColor,
    text: &str,
    output: &Path,
) -> Result<()> {
    add_text_markup(
        input,
        page_1based,
        rects,
        color,
        TextMarkupKind::Highlight,
        text,
        output,
    )
}

/// Apply a standard PDF text-markup annotation (`Highlight`, `Underline`, or `StrikeOut`)
/// following the selected line rectangles.
pub fn add_text_markup(
    input: &Path,
    page_1based: u32,
    rects: &[NormalizedRect],
    color: RgbColor,
    kind: TextMarkupKind,
    text: &str,
    output: &Path,
) -> Result<()> {
    let merged = merge_line_rects(rects);
    if merged.is_empty() {
        return Err(PdfError::InvalidInput(
            "No text selection to highlight".into(),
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
    let c = color.clamp();

    // Displayed-space rectangles (points, y up) used for both the drawing and the annotation.
    let line_rects: Vec<(f32, f32, f32, f32)> = merged
        .iter()
        .map(|r| {
            let w_pt = r.width * page_w;
            let h_pt = r.height * page_h;
            let x_pt = (r.x * page_w).min((page_w - w_pt).max(0.0));
            let y_pt = (page_h - (r.y * page_h) - h_pt).max(0.0);
            (x_pt, y_pt, w_pt, h_pt)
        })
        .collect();

    let to_user = crate::page::displayed_to_user(&doc, page_id);
    let (mut min_x, mut min_y) = (f32::MAX, f32::MAX);
    let (mut max_x, mut max_y) = (f32::MIN, f32::MIN);
    let mut quad_points: Vec<Object> = Vec::with_capacity(line_rects.len() * 8);
    for &(x_pt, y_pt, w_pt, h_pt) in &line_rects {
        let (qx0, qy0, qx1, qy1, quad) = highlight_quad(to_user, x_pt, y_pt, w_pt, h_pt);
        min_x = min_x.min(qx0);
        min_y = min_y.min(qy0);
        max_x = max_x.max(qx1);
        max_y = max_y.max(qy1);
        for (px, py) in quad {
            quad_points.push(px.into());
            quad_points.push(py.into());
        }
    }

    let mut annot = dictionary! {
        "Type" => "Annot",
        "Subtype" => kind.pdf_subtype(),
        "Rect" => vec![min_x.into(), min_y.into(), max_x.into(), max_y.into()],
        "QuadPoints" => quad_points,
        "C" => vec![c.r.into(), c.g.into(), c.b.into()],
        "CA" => if kind == TextMarkupKind::Highlight { TEXT_HIGHLIGHT_ALPHA } else { 1.0 },
        "F" => 4i64,
        "T" => encode_pdf_text_string("Paperbat User"),
    };
    // A plain text markup carries the selected words in /Contents for other PDF tools;
    // this private flag tells Paperbat's own Comments list to treat it as a marker rather than
    // as a comment thread.
    annot.set("PBTextMarkup", Object::Boolean(true));
    let quote = text.trim();
    if !quote.is_empty() {
        annot.set("Contents", encode_pdf_text_string(quote));
    }
    let annot_id = doc.add_object(annot);
    let marker_tag = attach_highlight_marker(&mut doc, annot_id);

    let gs_name = if kind == TextMarkupKind::Highlight {
        Some(ensure_marker_extgstate(
            &mut doc,
            page_id,
            TEXT_HIGHLIGHT_ALPHA,
        )?)
    } else {
        None
    };

    let mut content = begin_overlay(&doc, page_id)?;
    let ops = &mut content.operations;
    // The drawing is wrapped in a tagged marked-content block (/PBHl with /PBHlId) so removing the
    // annotation later also strips exactly this markup from the page content.
    begin_highlight_marker(ops, &marker_tag);
    ops.push(Operation::new("q", vec![]));
    match kind {
        TextMarkupKind::Highlight => {
            if let Some(gs) = gs_name {
                ops.push(Operation::new("gs", vec![Object::Name(gs.into_bytes())]));
            }
            ops.push(Operation::new(
                "rg",
                vec![c.r.into(), c.g.into(), c.b.into()],
            ));
            for &(x_pt, y_pt, w_pt, h_pt) in &line_rects {
                ops.push(Operation::new(
                    "re",
                    vec![x_pt.into(), y_pt.into(), w_pt.into(), h_pt.into()],
                ));
            }
            ops.push(Operation::new("f", vec![]));
        }
        TextMarkupKind::Underline | TextMarkupKind::StrikeOut => {
            ops.push(Operation::new(
                "RG",
                vec![c.r.into(), c.g.into(), c.b.into()],
            ));
            ops.push(Operation::new("J", vec![1i64.into()]));
            for &(x_pt, y_pt, w_pt, h_pt) in &line_rects {
                let lw = (h_pt * 0.08).clamp(0.75, 2.5);
                let line_y = match kind {
                    TextMarkupKind::Underline => y_pt + h_pt * 0.08,
                    TextMarkupKind::StrikeOut => y_pt + h_pt * 0.48,
                    TextMarkupKind::Highlight => unreachable!(),
                };
                ops.push(Operation::new("w", vec![lw.into()]));
                ops.push(Operation::new("m", vec![x_pt.into(), line_y.into()]));
                ops.push(Operation::new(
                    "l",
                    vec![(x_pt + w_pt).into(), line_y.into()],
                ));
                ops.push(Operation::new("S", vec![]));
            }
        }
    }
    ops.push(Operation::new("Q", vec![]));
    ops.push(Operation::new("EMC", vec![]));
    ops.push(Operation::new("Q", vec![]));
    doc.change_page_content(page_id, content.encode()?)?;
    push_page_annotation(&mut doc, page_id, annot_id);

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(())
}

/// Append a rounded-rectangle vector path centered at `(0, 0)` with half-sizes `(hw, hh)` and corner radius `r`.
fn push_rounded_rect_ops(ops: &mut Vec<Operation>, hw: f32, hh: f32, radius: f32) {
    let r = radius.min(hw * 0.45).min(hh * 0.45).max(0.5);
    let k = r * 0.552_284_7; // Bezier circle approximation constant
    let (x0, x1) = (-hw, hw);
    let (y0, y1) = (-hh, hh);

    ops.push(Operation::new("m", vec![(x0 + r).into(), y0.into()]));
    ops.push(Operation::new("l", vec![(x1 - r).into(), y0.into()]));
    ops.push(Operation::new(
        "c",
        vec![
            (x1 - r + k).into(),
            y0.into(),
            x1.into(),
            (y0 + r - k).into(),
            x1.into(),
            (y0 + r).into(),
        ],
    ));
    ops.push(Operation::new("l", vec![x1.into(), (y1 - r).into()]));
    ops.push(Operation::new(
        "c",
        vec![
            x1.into(),
            (y1 - r + k).into(),
            (x1 - r + k).into(),
            y1.into(),
            (x1 - r).into(),
            y1.into(),
        ],
    ));
    ops.push(Operation::new("l", vec![(x0 + r).into(), y1.into()]));
    ops.push(Operation::new(
        "c",
        vec![
            (x0 + r - k).into(),
            y1.into(),
            x0.into(),
            (y1 - r + k).into(),
            x0.into(),
            (y1 - r).into(),
        ],
    ));
    ops.push(Operation::new("l", vec![x0.into(), (y0 + r).into()]));
    ops.push(Operation::new(
        "c",
        vec![
            x0.into(),
            (y0 + r - k).into(),
            (x0 + r - k).into(),
            y0.into(),
            (x0 + r).into(),
            y0.into(),
        ],
    ));
    ops.push(Operation::new("h", vec![]));
}

/// Append a filled 5-point vector star centered at `(cx, cy)` with outer radius `outer_r`.
fn push_star_ops(ops: &mut Vec<Operation>, cx: f32, cy: f32, outer_r: f32) {
    let inner_r = outer_r * 0.42;
    for i in 0..10 {
        let angle = std::f32::consts::FRAC_PI_2 + (i as f32) * (std::f32::consts::PI / 5.0);
        let r = if i % 2 == 0 { outer_r } else { inner_r };
        let px = cx + r * angle.cos();
        let py = cy + r * angle.sin();
        if i == 0 {
            ops.push(Operation::new("m", vec![px.into(), py.into()]));
        } else {
            ops.push(Operation::new("l", vec![px.into(), py.into()]));
        }
    }
    ops.push(Operation::new("h", vec![]));
    ops.push(Operation::new("f", vec![]));
}

/// Stamp a realistic, hand-tilted double-bordered rubber ink stamp with rounded corners,
/// flanking stars, dynamic footer band, translucent tint, and subtle distressed ink grain.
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
    let mut doc = crate::load::document(input)?;
    let pages = doc.get_pages();
    let total = pages.len() as u32;
    let Some(&page_id) = pages.get(&page_1based) else {
        return Err(PdfError::PageOutOfRange {
            page: page_1based,
            total,
        });
    };

    let font_bold = ensure_helvetica_font(&mut doc, page_id, true)?;
    let font_reg = ensure_helvetica_font(&mut doc, page_id, false)?;
    let gs_ink = ensure_alpha_extgstate(&mut doc, page_id, 0.86)?;
    let gs_wash = ensure_alpha_extgstate(&mut doc, page_id, 0.08)?;
    let gs_grain = ensure_alpha_extgstate(&mut doc, page_id, 0.42)?;

    let (page_w, page_h) = displayed_size(&doc, page_id);
    let w_pt = (rect.width.clamp(0.02, 0.95) * page_w).max(24.0);
    let h_pt = (rect.height.clamp(0.012, 0.5) * page_h).max(12.0);
    let x_pt = rect.x.clamp(0.0, 1.0) * page_w;
    let y_pt = (page_h - (rect.y.clamp(0.0, 1.0) * page_h) - h_pt).max(0.0);
    let cx = x_pt + w_pt * 0.5;
    let cy = y_pt + h_pt * 0.5;
    let hw = w_pt * 0.5;
    let hh = h_pt * 0.5;
    let c = color.clamp();

    // Realistic hand-stamped slight counter-clockwise tilt (-6.5 degrees)
    let angle = (-6.5_f32).to_radians();
    let cos_a = angle.cos();
    let sin_a = angle.sin();

    let show_band = h_pt >= 30.0;
    let outer_w = (h_pt * 0.055).clamp(0.9, 3.0);
    let inner_w = (h_pt * 0.018).clamp(0.45, 0.95);
    let outer_r = (h_pt * 0.14).clamp(1.8, 7.5);
    let inner_r = (outer_r * 0.6).clamp(1.0, 4.5);
    let inset = (h_pt * 0.10).clamp(1.8, 5.0);

    // Auto-fit main label inside the inner frame with generous horizontal breathing room
    let inner_hw = (hw - inset).max(6.0);
    let inner_hh = (hh - inset).max(4.0);
    let max_text_w = inner_hw * 1.58;
    let stamp_unicode = crate::edit_in_place::encode_winansi_lines_strict(&clean).is_none()
        || crate::rtl::has_rtl_chars(&clean);
    let stamp_fb = if stamp_unicode {
        Some(crate::fonts::embed_unicode_fallback_text(
            &mut doc,
            page_id,
            &[clean.as_str()],
            None,
            true,
            false,
        )?)
    } else {
        None
    };
    let (font_size, est_text_w) = if let Some(ref fb) = stamp_fb {
        let unit_w = (fb.line_widths_1000.first().copied().unwrap_or(500.0) / 1000.0).max(0.2);
        let max_font_by_w = max_text_w / unit_w;
        let fs = (h_pt * 0.44).min(max_font_by_w).clamp(5.0, 36.0);
        (fs, unit_w * fs)
    } else {
        let char_count = clean.chars().count().max(1) as f32;
        let max_font_by_w = max_text_w / (char_count * 0.68);
        let fs = (h_pt * 0.44).min(max_font_by_w).clamp(5.0, 36.0);
        (fs, char_count * fs * 0.64)
    };
    let text_x = -est_text_w * 0.5;
    let text_y = if show_band {
        -font_size * 0.14
    } else {
        -font_size * 0.34
    };

    let sub_text = "OFFICIAL STAMP  -  PAPERBAT";
    let sub_size = (h_pt * 0.145).clamp(5.5, 8.5);
    let est_sub_w = sub_text.len() as f32 * sub_size * 0.56;
    let sub_x = -est_sub_w * 0.5;
    let sub_y = -inner_hh + sub_size * 0.72;
    let rule_y = sub_y + sub_size * 1.15;
    let top_rule_y = inner_hh - sub_size * 0.95;

    let mut content = begin_overlay(&doc, page_id)?;
    let ops = &mut content.operations;

    // Transform into stamp local coordinates (origin at center, rotated -6.5 deg)
    ops.push(Operation::new(
        "cm",
        vec![
            cos_a.into(),
            sin_a.into(),
            (-sin_a).into(),
            cos_a.into(),
            cx.into(),
            cy.into(),
        ],
    ));

    // 1. Subtle tinted rubber-ink wash fill
    ops.push(Operation::new("q", vec![]));
    ops.push(Operation::new(
        "gs",
        vec![Object::Name(gs_wash.into_bytes())],
    ));
    ops.push(Operation::new(
        "rg",
        vec![c.r.into(), c.g.into(), c.b.into()],
    ));
    push_rounded_rect_ops(ops, hw, hh, outer_r);
    ops.push(Operation::new("f", vec![]));
    ops.push(Operation::new("Q", vec![]));

    // 2. Main translucent rubber ink layer
    ops.push(Operation::new(
        "gs",
        vec![Object::Name(gs_ink.into_bytes())],
    ));
    ops.push(Operation::new(
        "RG",
        vec![c.r.into(), c.g.into(), c.b.into()],
    ));
    ops.push(Operation::new(
        "rg",
        vec![c.r.into(), c.g.into(), c.b.into()],
    ));

    // Outer heavy rounded border (scaled with stamp height)
    ops.push(Operation::new("w", vec![outer_w.into()]));
    push_rounded_rect_ops(ops, hw, hh, outer_r);
    ops.push(Operation::new("S", vec![]));

    // Inner crisp pinstripe rounded border (scaled with stamp height)
    ops.push(Operation::new("w", vec![inner_w.into()]));
    push_rounded_rect_ops(ops, inner_hw, inner_hh, inner_r);
    ops.push(Operation::new("S", vec![]));

    if show_band {
        // Top & bottom thin divider rules inside the stamp
        ops.push(Operation::new("w", vec![0.65.into()]));
        let rule_hw = (inner_hw - 6.0).max(10.0);
        ops.push(Operation::new("m", vec![(-rule_hw).into(), rule_y.into()]));
        ops.push(Operation::new("l", vec![rule_hw.into(), rule_y.into()]));
        ops.push(Operation::new(
            "m",
            vec![(-rule_hw).into(), top_rule_y.into()],
        ));
        ops.push(Operation::new("l", vec![rule_hw.into(), top_rule_y.into()]));
        ops.push(Operation::new("S", vec![]));

        // Flanking 5-point stars on left & right if there is horizontal room
        let star_r = (font_size * 0.22).clamp(2.4, 4.8);
        let star_x = (est_text_w * 0.5 + star_r * 2.2).min(inner_hw - star_r * 2.0);
        if star_x > est_text_w * 0.5 + star_r * 1.2 {
            let star_y = text_y + font_size * 0.34;
            push_star_ops(ops, -star_x, star_y, star_r);
            push_star_ops(ops, star_x, star_y, star_r);
        }
    }

    // 3. Bold uppercase main stamp label
    ops.push(Operation::new("BT", vec![]));
    if let Some(ref fb) = stamp_fb {
        ops.push(Operation::new(
            "Tf",
            vec![
                Object::Name(fb.font_key.as_bytes().to_vec()),
                font_size.into(),
            ],
        ));
        if let Some(glyphs) = fb.lines.first() {
            for sg in glyphs {
                let gx = text_x + sg.x_offset_1000 / 1000.0 * font_size;
                ops.push(Operation::new(
                    "Tm",
                    vec![
                        1.0.into(),
                        0.0.into(),
                        0.0.into(),
                        1.0.into(),
                        gx.into(),
                        text_y.into(),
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
    } else {
        ops.push(Operation::new(
            "Tf",
            vec![
                Object::Name(font_bold.as_bytes().to_vec()),
                font_size.into(),
            ],
        ));
        ops.push(Operation::new("Tc", vec![0.5.into()]));
        ops.push(Operation::new("Td", vec![text_x.into(), text_y.into()]));
        ops.push(Operation::new("Tj", vec![winansi(clean)]));
    }
    ops.push(Operation::new("ET", vec![]));

    if show_band {
        // 4. Lower band subtitle
        ops.push(Operation::new("BT", vec![]));
        ops.push(Operation::new(
            "Tf",
            vec![Object::Name(font_reg.as_bytes().to_vec()), sub_size.into()],
        ));
        ops.push(Operation::new("Tc", vec![0.6.into()]));
        ops.push(Operation::new("Td", vec![sub_x.into(), sub_y.into()]));
        ops.push(Operation::new("Tj", vec![winansi(sub_text)]));
        ops.push(Operation::new("ET", vec![]));
    }

    // 5. Subtle organic rubber-ink distressed micro-flecks (deterministic LCG, zero external deps)
    ops.push(Operation::new("q", vec![]));
    ops.push(Operation::new(
        "gs",
        vec![Object::Name(gs_grain.into_bytes())],
    ));
    ops.push(Operation::new(
        "rg",
        vec![1.0.into(), 1.0.into(), 1.0.into()],
    ));
    let mut seed: u32 = 0x5A17_9C3D;
    for _ in 0..42 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let fx = ((seed >> 16) as f32 / 65535.0) * 2.0 - 1.0;
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let fy = ((seed >> 16) as f32 / 65535.0) * 2.0 - 1.0;
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let fw = 0.7 + ((seed >> 24) as f32 / 255.0) * 1.9;
        let fh = 0.5 + ((seed & 0xFF) as f32 / 255.0) * 1.1;
        ops.push(Operation::new(
            "re",
            vec![(fx * hw).into(), (fy * hh).into(), fw.into(), fh.into()],
        ));
    }
    ops.push(Operation::new("f", vec![]));
    ops.push(Operation::new("Q", vec![]));

    ops.push(Operation::new("Q", vec![]));

    doc.change_page_content(page_id, content.encode()?)?;
    crate::save_doc_atomic(&mut doc, output)?;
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
    let mut doc = crate::load::document(input)?;
    let page_ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let count = page_ids.len() as u32;
    let size = font_size.clamp(18.0, 120.0);
    let alpha = opacity.clamp(0.05, 0.8);

    // 45-degree rotation matrix components
    let cos45 = std::f32::consts::FRAC_1_SQRT_2;
    let sin45 = std::f32::consts::FRAC_1_SQRT_2;
    let needs_unicode = crate::edit_in_place::encode_winansi_lines_strict(clean).is_none()
        || crate::rtl::has_rtl_chars(clean);
    let shared_unicode = if needs_unicode {
        let key = "PBWmUni".to_string();
        let (type0_id, fb) = crate::fonts::build_unicode_fallback_font_obj(
            &mut doc,
            &[clean],
            None,
            true,
            false,
            key.clone(),
        )?;
        Some((key, type0_id, fb))
    } else {
        None
    };

    for page_id in page_ids {
        let gs_name = ensure_alpha_extgstate(&mut doc, page_id, alpha)?;
        let (page_w, page_h) = displayed_size(&doc, page_id);

        // Auto-fit long watermark text cleanly along the page diagonal without clipping.
        let diag = page_w.hypot(page_h).max(1.0);
        let mut content = begin_overlay(&doc, page_id)?;
        content.operations.push(Operation::new(
            "gs",
            vec![Object::Name(gs_name.into_bytes())],
        ));
        content.operations.push(Operation::new("BT", vec![]));
        content.operations.push(Operation::new(
            "rg",
            vec![0.45.into(), 0.45.into(), 0.5.into()],
        ));

        if let Some((ref key, type0_id, ref fb)) = shared_unicode {
            ensure_resource_entry(&mut doc, page_id, b"Font", key.as_bytes(), type0_id)?;
            let unit_w = (fb.line_widths_1000.first().copied().unwrap_or(500.0) / 1000.0).max(0.2);
            let max_fit_size = (diag * 0.72) / unit_w;
            let eff_size = size.min(max_fit_size).clamp(14.0, 120.0);
            let approx_w = unit_w * eff_size;
            let approx_cap_h = eff_size * 0.72;
            let cx = page_w * 0.5 - (approx_w * cos45 - approx_cap_h * sin45) * 0.5;
            let cy = page_h * 0.5 - (approx_w * sin45 + approx_cap_h * cos45) * 0.5;

            content.operations.push(Operation::new(
                "Tf",
                vec![Object::Name(key.as_bytes().to_vec()), eff_size.into()],
            ));
            if let Some(glyphs) = fb.lines.first() {
                for sg in glyphs {
                    let local_x = sg.x_offset_1000 / 1000.0 * eff_size;
                    let gx = cx + local_x * cos45;
                    let gy = cy + local_x * sin45;
                    content.operations.push(Operation::new(
                        "Tm",
                        vec![
                            cos45.into(),
                            sin45.into(),
                            (-sin45).into(),
                            cos45.into(),
                            gx.into(),
                            gy.into(),
                        ],
                    ));
                    content.operations.push(Operation::new(
                        "Tj",
                        vec![Object::String(
                            sg.cid.to_be_bytes().to_vec(),
                            lopdf::StringFormat::Hexadecimal,
                        )],
                    ));
                }
            }
        } else {
            let font_name = ensure_helvetica_font(&mut doc, page_id, true)?;
            let char_count = clean.chars().count().max(1) as f32;
            let max_fit_size = (diag * 0.72) / (char_count * 0.56);
            let eff_size = size.min(max_fit_size).clamp(14.0, 120.0);
            let approx_w = char_count * eff_size * 0.55;
            let approx_cap_h = eff_size * 0.72;
            let cx = page_w * 0.5 - (approx_w * cos45 - approx_cap_h * sin45) * 0.5;
            let cy = page_h * 0.5 - (approx_w * sin45 + approx_cap_h * cos45) * 0.5;
            content.operations.push(Operation::new(
                "Tf",
                vec![Object::Name(font_name.as_bytes().to_vec()), eff_size.into()],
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
                .push(Operation::new("Tj", vec![winansi(clean)]));
        }
        content.operations.push(Operation::new("ET", vec![]));
        content.operations.push(Operation::new("Q", vec![]));

        doc.change_page_content(page_id, content.encode()?)?;
    }

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(count)
}
