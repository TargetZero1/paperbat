//! Regression tests for page pruning, invisible OCR redaction, stream limits,
//! non-finite matrix bounds, and image dimension guards.

use lopdf::{Document, Object, Stream, dictionary};
use pdf_core::{
    NormalizedRect, PageTransform, PdfError, RedactPreset, add_redact_rect, inspect_page_elements,
    list_bookmarks, redact_text_patterns, render_page_png, reorder_and_transform, split_pdf,
};
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paperbat_harden2_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn extracted_pdf_drops_removed_page_streams_even_with_bookmarks() {
    let dir = temp_dir("extract_prune");
    let src = dir.join("two_pages.pdf");
    let out = dir.join("page1_only.pdf");

    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let c1 = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf 40 700 Td (KeepPageOne) Tj ET".to_vec(),
    ));
    let c2 = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf 40 700 Td (TopSecretPageTwo) Tj ET".to_vec(),
    ));
    let p1 = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => c1,
    });
    let p2 = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => c2,
    });
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Count" => 2, "Kids" => vec![p1.into(), p2.into()] }
            .into(),
    );
    let outline_id = doc.new_object_id();
    let bm1 = doc.add_object(dictionary! {
        "Title" => Object::string_literal("Chapter 1"),
        "Parent" => outline_id,
        "Dest" => vec![p1.into(), Object::Name(b"Fit".to_vec())],
    });
    let bm2 = doc.add_object(dictionary! {
        "Title" => Object::string_literal("Chapter 2"),
        "Parent" => outline_id,
        "Prev" => bm1,
        "Dest" => vec![p2.into(), Object::Name(b"Fit".to_vec())],
    });
    if let Ok(Object::Dictionary(d)) = doc.get_object_mut(bm1) {
        d.set("Next", bm2);
    }
    doc.objects.insert(
        outline_id,
        dictionary! { "Type" => "Outlines", "First" => bm1, "Last" => bm2, "Count" => 2 }.into(),
    );
    let cat = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "Outlines" => outline_id,
    });
    doc.trailer.set("Root", cat);
    doc.save(&src).unwrap();

    split_pdf(&src, "1", &out).unwrap();
    let loaded = Document::load(&out).unwrap();
    for obj in loaded.objects.values() {
        if let Object::Stream(stream) = obj {
            let data = stream
                .decompressed_content()
                .unwrap_or_else(|_| stream.content.clone());
            let text = String::from_utf8_lossy(&data);
            assert!(
                !text.contains("TopSecretPageTwo"),
                "removed page content leaked into extracted PDF"
            );
        }
    }
    // Bookmark targeting kept page 1 must still resolve after page ID remapping.
    let bms = list_bookmarks(&out).unwrap();
    assert_eq!(bms[0].page_number, Some(1));
    assert_eq!(bms[1].page_number, None);

    // Also confirm rotated PDF keeps only the rotated page object.
    let rotated = dir.join("rotated.pdf");
    reorder_and_transform(
        &src,
        &[PageTransform {
            source_page: 1,
            rotate_delta: 90,
        }],
        &rotated,
    )
    .unwrap();
    let rot_doc = Document::load(&rotated).unwrap();
    let page_dicts = rot_doc
        .objects
        .values()
        .filter(|o| {
            o.as_dict()
                .ok()
                .and_then(|d| d.get(b"Type").ok())
                .and_then(|t| t.as_name().ok())
                == Some(b"Page")
        })
        .count();
    assert_eq!(page_dicts, 1);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn pattern_redaction_removes_invisible_ocr_text_layer() {
    let dir = temp_dir("invisible_ocr");
    let src = dir.join("ocr_layer.pdf");
    let out = dir.join("redacted.pdf");

    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf 3 Tr 72 700 Td (secret@example.com) Tj ET".to_vec(),
    ));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page_id.into()] }.into(),
    );
    let cat = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", cat);
    doc.save(&src).unwrap();

    let report =
        redact_text_patterns(&src, &[RedactPreset::Email], &[], false, None, &out).unwrap();
    assert_eq!(report.matches_redacted, 1);
    let extracted = pdf_core::extract_text(&out, None).unwrap();
    assert!(!extracted.contains("secret@example.com"));

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn inspect_page_handles_huge_matrix_and_oversized_image_rejected() {
    let dir = temp_dir("matrix_and_img");
    let src = dir.join("huge_matrix.pdf");

    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"q 1e38 0 0 1e38 1e38 1e38 cm BT /F1 12 Tf 1e38 1e38 Td (Boom) Tj ET Q".to_vec(),
    ));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page_id.into()] }.into(),
    );
    let cat = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", cat);
    doc.save(&src).unwrap();

    // Must not panic when matrix overflow yields inf/NaN coordinates.
    let _ = inspect_page_elements(&src, 1).unwrap();

    // Oversized declared image dimensions must be rejected cleanly before rendering.
    let bad_img = dir.join("bad_img.pdf");
    let mut img_doc = Document::with_version("1.4");
    let p_id = img_doc.new_object_id();
    let im = img_doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => 4_294_967_295i64,
            "Height" => 4_294_967_295i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
        },
        vec![0, 0, 0],
    ));
    let pg = img_doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => p_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => im } },
    });
    img_doc.objects.insert(
        p_id,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![pg.into()] }.into(),
    );
    let root = img_doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => p_id });
    img_doc.trailer.set("Root", root);
    img_doc.save(&bad_img).unwrap();

    let err = render_page_png(&bad_img, 1, 1.0).unwrap_err();
    assert!(matches!(err, PdfError::InvalidInput(_)));

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn oversized_decompressed_content_stream_is_rejected() {
    let dir = temp_dir("stream_bomb");
    let src = dir.join("bomb.pdf");

    // 66 MiB of zeroes compresses cleanly into a tiny FlateDecode stream.
    let big = vec![0u8; 66 * 1024 * 1024];
    let mut stream = Stream::new(dictionary! {}, big);
    stream.compress().unwrap();

    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let content_id = doc.add_object(stream);
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page_id.into()] }.into(),
    );
    let cat = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", cat);
    doc.save(&src).unwrap();

    let err = inspect_page_elements(&src, 1).unwrap_err();
    assert!(matches!(err, PdfError::InvalidInput(_)));

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn oversized_decompressed_redact_stream_is_rejected() {
    let dir = temp_dir("redact_stream_bomb");
    let src = dir.join("bomb.pdf");
    let out = dir.join("out.pdf");

    let big = vec![0u8; 66 * 1024 * 1024];
    let mut stream = Stream::new(dictionary! {}, big);
    stream.compress().unwrap();

    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let content_id = doc.add_object(stream);
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page_id.into()] }.into(),
    );
    let cat = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", cat);
    doc.save(&src).unwrap();

    let err = add_redact_rect(
        &src,
        1,
        NormalizedRect {
            x: 0.1,
            y: 0.1,
            width: 0.2,
            height: 0.2,
        },
        &out,
    )
    .unwrap_err();
    assert!(matches!(err, PdfError::InvalidInput(_)));

    let _ = std::fs::remove_dir_all(dir);
}
