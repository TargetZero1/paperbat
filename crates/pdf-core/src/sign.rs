use crate::{PdfError, Result};
use flate2::{Compression, write::ZlibEncoder};
use lopdf::{Document, Object, ObjectId, Stream, content::Operation, dictionary};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;

/// Placement box expressed in normalized top-left coordinates (0.0..=1.0).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct NormalizedRect {
    /// Distance from left edge of page (0.0 = left, 1.0 = right)
    pub x: f32,
    /// Distance from top edge of page (0.0 = top, 1.0 = bottom)
    pub y: f32,
    /// Relative width (0.0..=1.0)
    pub width: f32,
    /// Relative height (0.0..=1.0)
    pub height: f32,
}

fn zlib_compress(data: &[u8]) -> Result<Vec<u8>> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(data)?;
    Ok(enc.finish()?)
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

/// Stamp a transparent RGBA PNG (such as a hand-drawn signature or stamp) onto a PDF page
/// using a genuine PDF `/SMask` soft-mask alpha stream so transparent backgrounds stay transparent.
pub fn stamp_signature_png(
    input: &Path,
    page_1based: u32,
    png_bytes: &[u8],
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

    let rgba = image::load_from_memory(png_bytes)?.to_rgba8();
    let img_w = rgba.width();
    let img_h = rgba.height();
    if img_w == 0 || img_h == 0 {
        return Err(PdfError::InvalidInput("Signature image is empty".into()));
    }

    let mut rgb_raw = Vec::with_capacity((img_w * img_h * 3) as usize);
    let mut alpha_raw = Vec::with_capacity((img_w * img_h) as usize);
    for px in rgba.pixels() {
        rgb_raw.extend_from_slice(&[px[0], px[1], px[2]]);
        alpha_raw.push(px[3]);
    }

    let rgb_compressed = zlib_compress(&rgb_raw)?;
    let alpha_compressed = zlib_compress(&alpha_raw)?;

    // Soft-mask (Alpha channel) XObject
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

    // RGB Image XObject referencing the Soft-Mask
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
    let img_id = doc.add_object(Stream::new(img_dict, rgb_compressed));
    let img_name = format!("Sig{}", img_id.0);

    doc.add_xobject(page_id, img_name.as_bytes(), img_id)?;

    let (page_w, page_h) = page_dimensions_pt(&doc, page_id);
    let w_pt = (rect.width.clamp(0.02, 1.0)) * page_w;
    let h_pt = (rect.height.clamp(0.02, 1.0)) * page_h;
    let x_pt = (rect.x.clamp(0.0, 1.0)) * page_w;
    // PDF coordinate origin is bottom-left; convert from normalized top-left UI coordinates
    let y_pt = (page_h - (rect.y.clamp(0.0, 1.0) * page_h) - h_pt).max(0.0);

    let mut content = doc.get_and_decode_page_content(page_id)?;
    content.operations.push(Operation::new("q", vec![]));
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

    let mut file = std::fs::File::create(output)?;
    doc.save_to(&mut file)?;
    Ok(())
}
