//! Automated PDF/A preparation/conversion tests.

use lopdf::{Document, Object, Stream, dictionary};
use pdf_core::{PdfALevel, convert_to_pdfa, create_sample_pdf, validate_pdfa};
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("paperbat_pdfa_conv_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn convert_to_pdfa_1b_strips_js_aa_embedded_files_and_writes_xmp() {
    let dir = temp_dir("strip");
    let src = dir.join("dirty.pdf");
    let out = dir.join("clean_pdfa.pdf");

    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_stream = doc.add_object(Stream::new(dictionary! {}, b"fake-ttf".to_vec()));
    let font_desc = doc.add_object(dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => "EmbeddedSans",
        "FontFile2" => font_stream,
    });
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "TrueType",
        "BaseFont" => "EmbeddedSans",
        "FontDescriptor" => font_desc,
    });
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf 40 700 Td (Archive Me) Tj ET".to_vec(),
    ));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => content_id,
        "AA" => dictionary! { "O" => dictionary! { "S" => "JavaScript", "JS" => Object::string_literal("app.alert(1);") } },
    });
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page_id.into()] }.into(),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "OpenAction" => dictionary! { "S" => "JavaScript", "JS" => Object::string_literal("x") },
        "Names" => dictionary! {
            "EmbeddedFiles" => dictionary! { "Names" => vec![] },
            "JavaScript" => dictionary! { "Names" => vec![] },
        },
    });
    doc.trailer.set("Root", catalog_id);
    doc.save(&src).unwrap();

    let fake_icc = b"test-icc-profile-bytes";
    let report = convert_to_pdfa(&src, PdfALevel::PdfA1b, Some(fake_icc), None, &out).unwrap();
    assert_eq!(report.pdf_version, "1.4");
    assert!(
        report.compliant,
        "expected compliant after conversion, remaining: {:?}",
        report.remaining_errors
    );
    assert!(validate_pdfa(&out, PdfALevel::PdfA1b).unwrap().compliant);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn convert_to_pdfa_reports_remaining_unembedded_fonts_honestly() {
    let dir = temp_dir("honest");
    let src = dir.join("sample.pdf");
    let out = dir.join("out.pdf");
    create_sample_pdf(&src, 1).unwrap();

    let report = convert_to_pdfa(&src, PdfALevel::PdfA2b, None, None, &out).unwrap();
    assert_eq!(report.pdf_version, "1.7");
    assert!(!report.compliant);
    let codes: Vec<&str> = report
        .remaining_errors
        .iter()
        .map(|e| e.code.as_str())
        .collect();
    assert!(codes.contains(&"PDFA-FONT-001"), "got {codes:?}");
    assert!(
        !codes.contains(&"PDFA-XMP-001"),
        "XMP should now be present"
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn convert_to_pdfa_with_fonts_embeds_standard14_when_installed() {
    let dir = temp_dir("embed_std14");
    let src = dir.join("sample.pdf");
    let out = dir.join("embedded.pdf");
    create_sample_pdf(&src, 1).unwrap();

    let report =
        pdf_core::convert_to_pdfa_with_fonts(&src, PdfALevel::PdfA2b, None, None, true, &out)
            .unwrap();
    let embedded_any = report
        .actions_taken
        .iter()
        .any(|a| a.starts_with("Embedded replacement TrueType font"));
    let font_errors = report
        .remaining_errors
        .iter()
        .filter(|e| e.code == "PDFA-FONT-001")
        .count();
    if embedded_any {
        assert_eq!(font_errors, 0, "remaining: {:?}", report.remaining_errors);
    } else {
        assert!(font_errors > 0);
    }

    let _ = std::fs::remove_dir_all(dir);
}
