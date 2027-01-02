//! Regression tests for password-locked PDF loading (#141) and duplicated page streams (#142).

use lopdf::{Document, Stream, dictionary};
use pdf_core::{
    CompressOptions, PageTransform, PdfError, add_text_annotation, compress_pdf, create_sample_pdf,
    extract_text, flatten_pdf, merge_pdfs, protect_pdf, reorder_and_transform, sanitize_pdf_deep,
};
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "paperbat_issue141_142_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn locked_pdf_returns_password_required_across_core_operations() {
    let dir = temp_dir("locked");
    let plain = dir.join("plain.pdf");
    let locked = dir.join("locked.pdf");
    let out = dir.join("out.pdf");

    create_sample_pdf(&plain, 1).unwrap();
    protect_pdf(&plain, "secret", None, &locked).unwrap();

    assert!(matches!(
        merge_pdfs(&[plain.clone(), locked.clone()], &out),
        Err(PdfError::PasswordRequired)
    ));
    assert!(matches!(
        compress_pdf(&locked, CompressOptions::default(), &out),
        Err(PdfError::PasswordRequired)
    ));
    assert!(matches!(
        sanitize_pdf_deep(&locked, &out),
        Err(PdfError::PasswordRequired)
    ));
    assert!(matches!(
        flatten_pdf(&locked, &out),
        Err(PdfError::PasswordRequired)
    ));

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn editing_duplicated_page_leaves_original_page_unchanged() {
    let dir = temp_dir("dup_stream");
    let src = dir.join("single.pdf");
    let dup = dir.join("dup.pdf");
    let edited = dir.join("edited.pdf");

    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf 40 700 Td (Original) Tj ET".to_vec(),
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
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.save(&src).unwrap();

    let count = reorder_and_transform(
        &src,
        &[
            PageTransform {
                source_page: 1,
                rotate_delta: 0,
            },
            PageTransform {
                source_page: 1,
                rotate_delta: 0,
            },
        ],
        &dup,
    )
    .unwrap();
    assert_eq!(count, 2);

    // Ensure the two duplicated pages no longer share a /Contents object id.
    let dup_doc = Document::load(&dup).unwrap();
    let pages = dup_doc.get_pages();
    let p1_contents = dup_doc
        .get_dictionary(pages[&1])
        .unwrap()
        .get(b"Contents")
        .unwrap()
        .as_reference()
        .unwrap();
    let p2_contents = dup_doc
        .get_dictionary(pages[&2])
        .unwrap()
        .get(b"Contents")
        .unwrap()
        .as_reference()
        .unwrap();
    assert_ne!(p1_contents, p2_contents);

    add_text_annotation(
        &dup,
        2,
        "CopyOnly",
        0.2,
        0.2,
        12.0,
        pdf_core::RgbColor {
            r: 0.0,
            g: 0.0,
            b: 0.0,
        },
        &edited,
    )
    .unwrap();
    let p1_text = extract_text(&edited, Some(&[1])).unwrap();
    let p2_text = extract_text(&edited, Some(&[2])).unwrap();
    assert!(p1_text.contains("Original"));
    assert!(!p1_text.contains("CopyOnly"));
    assert!(p2_text.contains("CopyOnly"));

    let _ = std::fs::remove_dir_all(dir);
}
