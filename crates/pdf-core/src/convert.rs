use crate::{PdfError, Result};
use image::{ColorType, codecs::jpeg::JpegEncoder};
use lopdf::{
    Document, Object, Stream,
    content::{Content, Operation},
    dictionary,
};
use std::path::{Path, PathBuf};

/// Convert one or more images (PNG, JPEG, WebP, BMP) into a multi-page PDF.
pub fn images_to_pdf(images: &[PathBuf], output: &Path) -> Result<u32> {
    if images.is_empty() {
        return Err(PdfError::InvalidInput(
            "Provide at least one image to convert".into(),
        ));
    }

    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mut kids = Vec::with_capacity(images.len());

    for img_path in images {
        let dyn_img = image::open(img_path)?;
        let rgb = dyn_img.to_rgb8();
        let (w_px, h_px) = (rgb.width(), rgb.height());

        // Encode cleanly as high-quality JPEG inside the PDF
        let mut jpeg_bytes = Vec::new();
        let mut enc = JpegEncoder::new_with_quality(&mut jpeg_bytes, 88);
        enc.encode(&rgb, w_px, h_px, ColorType::Rgb8.into())?;

        // Fit proportionally onto an A4-ish 595pt width canvas while preserving aspect ratio
        let page_w = 595.0f32;
        let page_h = (page_w * (h_px as f32 / w_px.max(1) as f32)).clamp(100.0, 2400.0);

        let img_dict = dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => w_px as i64,
            "Height" => h_px as i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
            "Filter" => "DCTDecode",
        };
        let img_id = doc.add_object(Stream::new(img_dict, jpeg_bytes));
        let img_name = format!("Im{}", img_id.0);

        let content = Content {
            operations: vec![
                Operation::new("q", vec![]),
                Operation::new(
                    "cm",
                    vec![
                        page_w.into(),
                        0.into(),
                        0.into(),
                        page_h.into(),
                        0.into(),
                        0.into(),
                    ],
                ),
                Operation::new("Do", vec![Object::Name(img_name.clone().into_bytes())]),
                Operation::new("Q", vec![]),
            ],
        };
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode()?));

        let resources = dictionary! {
            "XObject" => dictionary! {
                img_name => img_id,
            },
        };
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), page_w.into(), page_h.into()],
            "Resources" => resources,
            "Contents" => content_id,
        });
        kids.push(Object::Reference(page_id));
    }

    let count = kids.len() as u32;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Count" => count as i64,
            "Kids" => kids,
        }),
    );

    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.compress();

    let mut file = std::fs::File::create(output)?;
    doc.save_to(&mut file)?;
    Ok(count)
}

/// Generate a valid multi-page test/demo PDF purely in Rust (zero external fixtures needed).
pub fn create_sample_pdf(output: &Path, num_pages: u32) -> Result<()> {
    let count = num_pages.max(1);
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! {
            "F1" => font_id,
        },
    });

    let mut kids = Vec::with_capacity(count as usize);
    for page_idx in 1..=count {
        let content = Content {
            operations: vec![
                // Accent header bar
                Operation::new("rg", vec![0.12.into(), 0.32.into(), 0.78.into()]),
                Operation::new("re", vec![48.into(), 740.into(), 499.into(), 54.into()]),
                Operation::new("f", vec![]),
                // White title text
                Operation::new("BT", vec![]),
                Operation::new("rg", vec![1.0.into(), 1.0.into(), 1.0.into()]),
                Operation::new("Tf", vec!["F1".into(), 20.into()]),
                Operation::new("Td", vec![64.into(), 760.into()]),
                Operation::new(
                    "Tj",
                    vec![Object::string_literal(format!(
                        "Paperbat Sample - Page {page_idx} of {count}"
                    ))],
                ),
                Operation::new("ET", vec![]),
                // Body text
                Operation::new("BT", vec![]),
                Operation::new("rg", vec![0.15.into(), 0.15.into(), 0.18.into()]),
                Operation::new("Tf", vec!["F1".into(), 13.into()]),
                Operation::new("Td", vec![64.into(), 690.into()]),
                Operation::new(
                    "Tj",
                    vec![Object::string_literal(
                        "100% Pure-Rust Offline PDF Engine (hayro + lopdf).",
                    )],
                ),
                Operation::new("ET", vec![]),
            ],
        };
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode()?));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => resources_id,
            "Contents" => content_id,
        });
        kids.push(Object::Reference(page_id));
    }

    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Count" => count as i64,
            "Kids" => kids,
        }),
    );

    let info_id = doc.add_object(dictionary! {
        "Title" => Object::string_literal("Paperbat Sample Document"),
        "Author" => Object::string_literal("Paperbat"),
        "Creator" => Object::string_literal("paperbat"),
    });
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.trailer.set("Info", info_id);

    let mut file = std::fs::File::create(output)?;
    doc.save_to(&mut file)?;
    Ok(())
}
