//! Flatten annotations/forms and uniform page resizing tests.

use lopdf::{Document, Object, Stream, dictionary};
use pdf_core::{
    NormalizedRect, PageSizePreset, RgbColor, add_text_highlight, fill_form_fields, flatten_pdf,
    list_annotations, render_page_png, resize_pages,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "paperbat_flat_resize_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn form_and_link_pdf(path: &Path) {
    let mut doc = Document::with_version("1.7");
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let content = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf 40 720 Td (Hello Letter Page) Tj ET".to_vec(),
    ));
    let pages = doc.new_object_id();
    let field_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::string_literal("full_name"),
        "Rect" => vec![40.into(), 660.into(), 260.into(), 686.into()],
        "V" => Object::string_literal(""),
    });
    let link_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![40.into(), 600.into(), 180.into(), 620.into()],
        "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("https://example.com") },
    });
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        "Annots" => vec![field_id.into(), link_id.into()],
    });
    doc.objects.insert(
        pages,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()] }.into(),
    );
    let acro = doc.add_object(dictionary! {
        "Fields" => vec![field_id.into()],
    });
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => pages, "AcroForm" => acro,
    });
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

#[test]
fn flatten_pdf_bakes_forms_removes_acroform_and_preserves_links() {
    let dir = temp_dir("flatten");
    let raw = dir.join("raw.pdf");
    let filled = dir.join("filled.pdf");
    let hl = dir.join("hl.pdf");
    let flat = dir.join("flat.pdf");
    form_and_link_pdf(&raw);

    let mut values = HashMap::new();
    values.insert("full_name".to_string(), "Vijay Brara".to_string());
    assert_eq!(fill_form_fields(&raw, &values, &filled).unwrap(), 1);

    let hl_rect = [NormalizedRect {
        x: 0.06,
        y: 0.07,
        width: 0.25,
        height: 0.03,
    }];
    let yellow = RgbColor {
        r: 1.0,
        g: 0.9,
        b: 0.2,
    };
    add_text_highlight(&filled, 1, &hl_rect, yellow, "Hello", &hl).unwrap();
    let count = flatten_pdf(&hl, &flat).unwrap();
    assert_eq!(count, 2, "expected 1 widget + 1 highlight flattened");

    let doc = Document::load(&flat).unwrap();
    let root = doc
        .get_object(doc.trailer.get(b"Root").unwrap().as_reference().unwrap())
        .unwrap()
        .as_dict()
        .unwrap();
    assert!(!root.has(b"AcroForm"), "AcroForm should be removed");

    let annots = list_annotations(&flat).unwrap();
    assert!(
        annots.iter().all(|a| a.subtype == "Link"),
        "only Link annotations should remain, got {annots:?}"
    );
    let png = render_page_png(&flat, 1, 1.0).unwrap().png_bytes;
    assert!(png.len() > 200);
}

#[test]
fn resize_pages_scales_content_and_updates_mediabox_and_links() {
    let dir = temp_dir("resize");
    let raw = dir.join("raw.pdf");
    let resized = dir.join("a4.pdf");
    let bad = dir.join("bad.pdf");
    form_and_link_pdf(&raw);

    let (aw, ah) = PageSizePreset::A4.points();
    let n = resize_pages(&raw, Some(&[1]), aw, ah, true, &resized).unwrap();
    assert_eq!(n, 1);

    let doc = Document::load(&resized).unwrap();
    let page_id = *doc.get_pages().get(&1).unwrap();
    let pd = doc.get_object(page_id).unwrap().as_dict().unwrap();
    let mb = pd.get(b"MediaBox").unwrap().as_array().unwrap();
    assert!((mb[2].as_float().unwrap() - aw).abs() < 0.05);
    assert!((mb[3].as_float().unwrap() - ah).abs() < 0.05);
    assert!(!pd.has(b"CropBox"));

    let content = doc.get_and_decode_page_content(page_id).unwrap();
    assert_eq!(content.operations.first().unwrap().operator, "q");
    assert_eq!(content.operations.get(1).unwrap().operator, "cm");
    assert_eq!(content.operations.last().unwrap().operator, "Q");

    assert!(resize_pages(&raw, None, 10.0, 500.0, true, &bad).is_err());
    assert!(resize_pages(&raw, Some(&[5]), aw, ah, true, &bad).is_err());
    assert!(!bad.exists());
}
