use crate::{PdfError, Result, RgbColor};
use image::{ColorType, codecs::jpeg::JpegEncoder};
use lopdf::{
    Document, Object, ObjectId, Stream,
    content::{Content, Operation},
    dictionary,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditableTextBlock {
    /// Operation index of the `Tj` / `TJ` / `'` / `"` inside the decoded page content stream
    pub op_index: usize,
    /// Decoded human-readable text currently in the PDF
    pub text: String,
    /// Normalized top-left coordinates (0.0..=1.0) for direct overlay on rendered page
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Raw PDF points (bottom-left origin) for exact in-place rewriting
    pub pdf_x: f32,
    pub pdf_y: f32,
    pub font_name: String,
    pub font_size: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditableImageBlock {
    /// Operation index of the `Do` operator in the page content stream
    pub op_index: usize,
    pub xobject_name: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageEditableContent {
    pub page_number: u32,
    pub page_width_pt: f32,
    pub page_height_pt: f32,
    pub text_blocks: Vec<EditableTextBlock>,
    pub image_blocks: Vec<EditableImageBlock>,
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
        if let Ok(mb) = dict.get(b"MediaBox") {
            let resolved = match mb {
                Object::Reference(r) => doc.get_object(*r).ok(),
                other => Some(other),
            };
            if let Some(Object::Array(arr)) = resolved
                && arr.len() == 4
            {
                let nums: Vec<f32> = arr.iter().filter_map(num_from_obj).collect();
                if nums.len() == 4 {
                    return [nums[0], nums[1], nums[2], nums[3]];
                }
            }
        }
        current = dict.get(b"Parent").ok().and_then(|p| p.as_reference().ok());
    }
    [0.0, 0.0, 595.0, 842.0]
}

/// 2D affine matrix `[a, b, c, d, e, f]` matching PDF CTM / Text Matrix conventions.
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

fn mat_point(m: [f32; 6], x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

fn decode_text_operand(op: &Operation, encoding: Option<&lopdf::Encoding<'_>>) -> String {
    let mut out = String::new();
    let decode_bytes = |dst: &mut String, bytes: &[u8]| {
        if let Some(enc) = encoding
            && let Ok(s) = Document::decode_text(enc, bytes)
        {
            dst.push_str(&s);
            return;
        }
        dst.push_str(&String::from_utf8_lossy(bytes));
    };

    match op.operator.as_str() {
        "Tj" | "'" => {
            if let Some(Object::String(bytes, _)) = op.operands.first() {
                decode_bytes(&mut out, bytes);
            }
        }
        "\"" => {
            if let Some(Object::String(bytes, _)) = op.operands.get(2) {
                decode_bytes(&mut out, bytes);
            }
        }
        "TJ" => {
            if let Some(Object::Array(arr)) = op.operands.first() {
                for item in arr {
                    match item {
                        Object::String(bytes, _) => decode_bytes(&mut out, bytes),
                        Object::Integer(n) if *n < -180 => out.push(' '),
                        Object::Real(n) if *n < -180.0 => out.push(' '),
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }
    out
}

/// Inspect a PDF page's actual content stream and extract every existing editable text block
/// and embedded image with normalized bounding boxes for interactive in-place editing.
pub fn inspect_page_elements(path: &Path, page_1based: u32) -> Result<PageEditableContent> {
    let doc = Document::load(path)?;
    let pages = doc.get_pages();
    let total = pages.len() as u32;
    let Some(&page_id) = pages.get(&page_1based) else {
        return Err(PdfError::PageOutOfRange {
            page: page_1based,
            total,
        });
    };

    let mb = page_box(&doc, page_id);
    let page_w = (mb[2] - mb[0]).abs().max(1.0);
    let page_h = (mb[3] - mb[1]).abs().max(1.0);

    // Collect page font encodings for accurate text decoding
    let fonts_map = doc.get_page_fonts(page_id).unwrap_or_default();
    let mut encodings: BTreeMap<Vec<u8>, lopdf::Encoding<'_>> = BTreeMap::new();
    for (name, font_dict) in &fonts_map {
        if let Ok(enc) = font_dict.get_font_encoding(&doc) {
            encodings.insert(name.clone(), enc);
        }
    }

    // Collect image XObject names on this page so we distinguish images from Form XObjects
    let mut image_xobjects = std::collections::HashSet::<String>::new();
    if let Ok((res_opt, res_ids)) = doc.get_page_resources(page_id) {
        let mut res_dicts: Vec<&lopdf::Dictionary> = Vec::new();
        if let Some(d) = res_opt {
            res_dicts.push(d);
        }
        for rid in res_ids {
            if let Ok(d) = doc.get_object(rid).and_then(Object::as_dict) {
                res_dicts.push(d);
            }
        }
        for res_dict in res_dicts {
            if let Ok(xobj_entry) = res_dict.get(b"XObject") {
                let resolved_xobj = match xobj_entry {
                    Object::Reference(r) => doc.get_object(*r).ok().and_then(|o| o.as_dict().ok()),
                    Object::Dictionary(d) => Some(d),
                    _ => None,
                };
                if let Some(xdict) = resolved_xobj {
                    for (k, v) in xdict.iter() {
                        let is_img = v
                            .as_reference()
                            .ok()
                            .and_then(|id| doc.get_object(id).ok())
                            .and_then(|o| o.as_stream().ok())
                            .and_then(|s| s.dict.get(b"Subtype").ok())
                            .and_then(|o| o.as_name().ok())
                            .is_some_and(|n| n == b"Image");
                        if is_img {
                            image_xobjects.insert(String::from_utf8_lossy(k).to_string());
                        }
                    }
                }
            }
        }
    }

    let content_bytes = doc.get_page_content(page_id);
    let content = Content::decode(&content_bytes)?;

    let mut ctm: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut ctm_stack: Vec<[f32; 6]> = Vec::new();
    let mut tm: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut tlm: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut leading: f32 = 14.0;
    let mut font_name = String::from("Helvetica");
    let mut font_key: Vec<u8> = Vec::new();
    let mut font_size: f32 = 12.0;

    let mut text_blocks = Vec::new();
    let mut image_blocks = Vec::new();

    for (idx, op) in content.operations.iter().enumerate() {
        match op.operator.as_str() {
            "q" => ctm_stack.push(ctm),
            "Q" => {
                if let Some(prev) = ctm_stack.pop() {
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
            "BT" => {
                tm = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
                tlm = tm;
            }
            "Tf" => {
                if let Some(Ok(name)) = op.operands.first().map(Object::as_name) {
                    font_key = name.to_vec();
                    font_name = String::from_utf8_lossy(name).to_string();
                }
                if let Some(sz) = op.operands.get(1).and_then(num_from_obj) {
                    font_size = sz.abs().max(4.0);
                }
            }
            "TL" => {
                if let Some(tl) = op.operands.first().and_then(num_from_obj) {
                    leading = tl;
                }
            }
            "Tm" => {
                if op.operands.len() == 6 {
                    let vals: Vec<f32> = op.operands.iter().filter_map(num_from_obj).collect();
                    if vals.len() == 6 {
                        tm = [vals[0], vals[1], vals[2], vals[3], vals[4], vals[5]];
                        tlm = tm;
                    }
                }
            }
            "Td" | "TD" => {
                if op.operands.len() == 2
                    && let (Some(tx), Some(ty)) = (
                        op.operands.first().and_then(num_from_obj),
                        op.operands.get(1).and_then(num_from_obj),
                    )
                {
                    if op.operator == "TD" {
                        leading = -ty;
                    }
                    let trans = [1.0, 0.0, 0.0, 1.0, tx, ty];
                    tlm = mat_mul(tlm, trans);
                    tm = tlm;
                }
            }
            "T*" => {
                let trans = [1.0, 0.0, 0.0, 1.0, 0.0, -leading];
                tlm = mat_mul(tlm, trans);
                tm = tlm;
            }
            "Tj" | "TJ" | "'" | "\"" => {
                if op.operator == "'" || op.operator == "\"" {
                    let trans = [1.0, 0.0, 0.0, 1.0, 0.0, -leading];
                    tlm = mat_mul(tlm, trans);
                    tm = tlm;
                }
                let decoded = decode_text_operand(op, encodings.get(&font_key));
                let trimmed = decoded.trim();
                if !trimmed.is_empty() {
                    let combined = mat_mul(ctm, tm);
                    let (px, py) = mat_point(combined, 0.0, 0.0);
                    let scale_y = (combined[1].hypot(combined[3])).max(0.1);
                    let eff_size = (font_size * scale_y).clamp(6.0, 96.0);
                    let est_w = (trimmed.chars().count() as f32 * eff_size * 0.54)
                        .clamp(eff_size * 1.2, page_w * 0.94);
                    let est_h = (eff_size * 1.25).clamp(10.0, page_h * 0.25);

                    let nx = ((px - mb[0]) / page_w).clamp(0.0, 0.96);
                    let ny = (1.0 - ((py - mb[1] + eff_size * 0.92) / page_h)).clamp(0.0, 0.96);
                    let nw = (est_w / page_w).clamp(0.03, 1.0 - nx);
                    let nh = (est_h / page_h).clamp(0.018, 1.0 - ny);

                    text_blocks.push(EditableTextBlock {
                        op_index: idx,
                        text: trimmed.to_string(),
                        x: nx,
                        y: ny,
                        width: nw,
                        height: nh,
                        pdf_x: px,
                        pdf_y: py,
                        font_name: font_name.clone(),
                        font_size: eff_size,
                    });
                }
            }
            "Do" => {
                if let Some(Ok(name_bytes)) = op.operands.first().map(Object::as_name) {
                    let xname = String::from_utf8_lossy(name_bytes).to_string();
                    if image_xobjects.contains(&xname) {
                        // In PDF, image XObjects draw into the unit square [0..1, 0..1] transformed by CTM
                        let (x0, y0) = mat_point(ctm, 0.0, 0.0);
                        let (x1, y1) = mat_point(ctm, 1.0, 1.0);
                        let min_x = x0.min(x1);
                        let max_x = x0.max(x1);
                        let min_y = y0.min(y1);
                        let max_y = y0.max(y1);

                        let nx = ((min_x - mb[0]) / page_w).clamp(0.0, 0.98);
                        let ny = (1.0 - ((max_y - mb[1]) / page_h)).clamp(0.0, 0.98);
                        let nw = ((max_x - min_x) / page_w).clamp(0.02, 1.0 - nx);
                        let nh = ((max_y - min_y) / page_h).clamp(0.02, 1.0 - ny);

                        image_blocks.push(EditableImageBlock {
                            op_index: idx,
                            xobject_name: xname,
                            x: nx,
                            y: ny,
                            width: nw,
                            height: nh,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    Ok(PageEditableContent {
        page_number: page_1based,
        page_width_pt: page_w,
        page_height_pt: page_h,
        text_blocks,
        image_blocks,
    })
}

fn ensure_edit_helvetica(doc: &mut Document, page_id: ObjectId, bold: bool) -> Result<String> {
    let key = if bold { "PBEditHelvB" } else { "PBEditHelv" };
    let base_font = if bold { "Helvetica-Bold" } else { "Helvetica" };
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => base_font,
    });

    let res_obj = {
        let pd = doc.get_object(page_id)?.as_dict()?;
        match pd.get(b"Resources").ok() {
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
    if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
        pd.set("Resources", Object::Dictionary(resources));
    }
    Ok(key.to_string())
}

/// Edit or delete an EXISTING text operation directly inside the PDF page content stream.
/// - If `new_text` is empty, the original text operator is cleanly removed from the PDF!
/// - Otherwise, the original text operator is replaced in-place with the new text, optionally
///   updating its font size and position, using a clean standard font so subsetted PDF fonts
///   never produce missing/garbled glyphs!
#[allow(clippy::too_many_arguments)]
pub fn edit_text_block_in_place(
    input: &Path,
    page_1based: u32,
    op_index: usize,
    new_text: &str,
    new_font_size: Option<f32>,
    new_x_norm: Option<f32>,
    new_y_norm: Option<f32>,
    new_color: Option<RgbColor>,
    bold: bool,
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

    let mb = page_box(&doc, page_id);
    let page_w = (mb[2] - mb[0]).abs().max(1.0);
    let page_h = (mb[3] - mb[1]).abs().max(1.0);

    // Find original text coordinates & font size by running our inspector
    let inspected = inspect_page_elements(input, page_1based)?;
    let target_block = inspected
        .text_blocks
        .iter()
        .find(|b| b.op_index == op_index)
        .cloned()
        .ok_or_else(|| {
            PdfError::InvalidInput(format!("Text block at operation {op_index} not found"))
        })?;

    let mut content = doc.get_and_decode_page_content(page_id)?;
    if op_index >= content.operations.len() {
        return Err(PdfError::InvalidInput(
            "Operation index out of bounds".into(),
        ));
    }

    let op_name = content.operations[op_index].operator.as_str();
    if !matches!(op_name, "Tj" | "TJ" | "'" | "\"") {
        return Err(PdfError::InvalidInput(format!(
            "Operation {op_index} is '{op_name}', not a text drawing operation"
        )));
    }

    // Blank out the original text drawing operation in-place so the old text is truly GONE
    // (never merely painted over with a white box!).
    content.operations[op_index] = Operation::new("Tj", vec![Object::string_literal("")]);

    if !new_text.trim().is_empty() {
        let font_key = ensure_edit_helvetica(&mut doc, page_id, bold)?;
        let size = new_font_size
            .unwrap_or(target_block.font_size)
            .clamp(6.0, 96.0);
        let px = match new_x_norm {
            Some(nx) => mb[0] + nx.clamp(0.0, 0.98) * page_w,
            None => target_block.pdf_x,
        };
        let py = match new_y_norm {
            Some(ny) => mb[1] + (page_h - ny.clamp(0.0, 0.98) * page_h - size * 0.92).max(6.0),
            None => target_block.pdf_y,
        };
        let color = new_color.map(RgbColor::clamp).unwrap_or(RgbColor {
            r: 0.10,
            g: 0.10,
            b: 0.12,
        });

        // Append clean replacement text at the exact original (or moved) coordinates
        content.operations.push(Operation::new("q", vec![]));
        content.operations.push(Operation::new("BT", vec![]));
        content.operations.push(Operation::new(
            "rg",
            vec![color.r.into(), color.g.into(), color.b.into()],
        ));
        content.operations.push(Operation::new(
            "Tf",
            vec![Object::Name(font_key.into_bytes()), size.into()],
        ));
        content
            .operations
            .push(Operation::new("Td", vec![px.into(), py.into()]));
        content
            .operations
            .push(Operation::new("Tj", vec![Object::string_literal(new_text)]));
        content.operations.push(Operation::new("ET", vec![]));
        content.operations.push(Operation::new("Q", vec![]));
    }

    doc.change_page_content(page_id, content.encode()?)?;
    let mut file = std::fs::File::create(output)?;
    doc.save_to(&mut file)?;
    Ok(())
}

/// Find and replace existing text directly inside a PDF across one or all pages.
pub fn find_and_replace_text(
    input: &Path,
    find: &str,
    replace: &str,
    page_1based: Option<u32>,
    output: &Path,
) -> Result<usize> {
    if find.is_empty() {
        return Err(PdfError::InvalidInput("Search text cannot be empty".into()));
    }
    let mut doc = Document::load(input)?;
    let total = doc.get_pages().len() as u32;
    let targets: Vec<u32> = match page_1based {
        Some(p) => {
            if p == 0 || p > total {
                return Err(PdfError::PageOutOfRange { page: p, total });
            }
            vec![p]
        }
        None => (1..=total).collect(),
    };

    let mut replaced = 0usize;
    for p in targets {
        if let Ok(n) = doc.replace_partial_text(p, find, replace, Some("?")) {
            replaced += n;
        }
    }

    if replaced == 0 {
        return Err(PdfError::InvalidInput(format!(
            "No directly replaceable occurrences of '{find}' found (font may be subsetted; click the text box directly in Edit mode to rewrite it)."
        )));
    }

    let mut file = std::fs::File::create(output)?;
    doc.save_to(&mut file)?;
    Ok(replaced)
}

/// Replace an existing embedded image XObject inside a PDF page with a new image file (PNG/JPG/WebP).
pub fn replace_pdf_image(
    input: &Path,
    page_1based: u32,
    xobject_name: &str,
    new_image_path: &Path,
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

    let img = image::open(new_image_path)?.to_rgb8();
    let (w, h) = (img.width(), img.height());
    let mut jpeg = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut jpeg, 88);
    enc.encode(&img, w, h, ColorType::Rgb8.into())?;

    let target_obj_id = {
        let (res_opt, _) = doc.get_page_resources(page_id)?;
        let res_dict =
            res_opt.ok_or_else(|| PdfError::InvalidInput("Page has no Resources".into()))?;
        let xobj_entry = res_dict
            .get(b"XObject")
            .map_err(|_| PdfError::InvalidInput("Page has no XObjects".into()))?;
        let xdict = match xobj_entry {
            Object::Reference(r) => doc.get_object(*r)?.as_dict()?,
            Object::Dictionary(d) => d,
            _ => return Err(PdfError::InvalidInput("Invalid XObject table".into())),
        };
        xdict
            .get(xobject_name.as_bytes())
            .and_then(Object::as_reference)
            .map_err(|_| PdfError::InvalidInput(format!("Image '{xobject_name}' not found")))?
    };

    let new_dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Image",
        "Width" => w as i64,
        "Height" => h as i64,
        "ColorSpace" => "DeviceRGB",
        "BitsPerComponent" => 8,
        "Filter" => "DCTDecode",
    };
    doc.objects
        .insert(target_obj_id, Object::Stream(Stream::new(new_dict, jpeg)));

    let mut file = std::fs::File::create(output)?;
    doc.save_to(&mut file)?;
    Ok(())
}

/// Delete an existing image drawing operation (`Do`) directly from a PDF page.
pub fn delete_pdf_image(
    input: &Path,
    page_1based: u32,
    op_index: usize,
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

    let mut content = doc.get_and_decode_page_content(page_id)?;
    if op_index >= content.operations.len() || content.operations[op_index].operator != "Do" {
        return Err(PdfError::InvalidInput(format!(
            "Operation {op_index} is not an image drawing operator"
        )));
    }
    content.operations.remove(op_index);
    doc.change_page_content(page_id, content.encode()?)?;
    doc.prune_objects();

    let mut file = std::fs::File::create(output)?;
    doc.save_to(&mut file)?;
    Ok(())
}
