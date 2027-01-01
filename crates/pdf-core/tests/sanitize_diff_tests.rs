//! Deep PDF sanitization and structured cross-page document diff tests.

use lopdf::{Document, Object, Stream, dictionary};
use pdf_core::{compare_pdfs_all_pages, render_page_png, sanitize_pdf_deep};
use std::path::{Path, PathBuf};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paperbat_sandiff_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn dirty_pdf(path: &Path) {
    let mut doc = Document::with_version("1.7");
    let info = doc.add_object(dictionary! {
        "Author" => Object::string_literal("Secret Author"),
        "Title" => Object::string_literal("Internal Draft"),
    });
    let cat_xmp = doc.add_object(Stream::new(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        b"<x:xmpmeta/>".to_vec(),
    ));
    let page_xmp = doc.add_object(Stream::new(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        b"<x:page-xmp/>".to_vec(),
    ));
    let embedded = doc.add_object(dictionary! {
        "Names" => vec![Object::string_literal("secret.txt"), dictionary! {}.into()],
    });
    let js = doc.add_object(dictionary! {
        "Names" => vec![Object::string_literal("init"), dictionary! { "S" => "JavaScript" }.into()],
    });
    let names = doc.add_object(dictionary! {
        "EmbeddedFiles" => embedded,
        "JavaScript" => js,
    });
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let content = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf 40 720 Td (Clean Visible Text) Tj ET".to_vec(),
    ));
    let pages = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        "Metadata" => page_xmp,
        "PieceInfo" => dictionary! { "App" => dictionary! {} },
    });
    doc.objects.insert(
        pages,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()] }.into(),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages,
        "Metadata" => cat_xmp,
        "Names" => names,
        "OpenAction" => dictionary! { "S" => "JavaScript", "JS" => Object::string_literal("app.alert(1)") },
        "PieceInfo" => dictionary! { "Vendor" => dictionary! {} },
    });
    doc.trailer.set("Root", catalog);
    doc.trailer.set("Info", info);
    doc.save(path).unwrap();
}

fn text_pages_pdf(path: &Path, lines_per_page: &[&str]) {
    let mut doc = Document::with_version("1.7");
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let pages_id = doc.new_object_id();
    let mut kids = Vec::new();
    for text in lines_per_page {
        let mut stream_bytes = Vec::new();
        stream_bytes.extend_from_slice(b"BT /F1 12 Tf 40 720 Td 16 TL ");
        for line in text.lines() {
            stream_bytes.extend_from_slice(b"(");
            stream_bytes.extend_from_slice(line.as_bytes());
            stream_bytes.extend_from_slice(b") Tj T* ");
        }
        stream_bytes.extend_from_slice(b"ET");
        let content = doc.add_object(Stream::new(dictionary! {}, stream_bytes));
        let pid = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => content,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        });
        kids.push(pid.into());
    }
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Count" => kids.len() as i64, "Kids" => kids }.into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

#[test]
fn sanitize_pdf_deep_strips_all_hidden_privacy_entries() {
    let dir = temp_dir("sanitize");
    let input = dir.join("dirty.pdf");
    let output = dir.join("clean.pdf");
    dirty_pdf(&input);

    let report = sanitize_pdf_deep(&input, &output).unwrap();
    assert_eq!(report.info_removed, 1);
    assert_eq!(report.xmp_streams_removed, 2);
    assert_eq!(report.embedded_files_removed, 1);
    assert_eq!(report.javascript_removed, 1);
    assert_eq!(report.actions_removed, 1);
    assert_eq!(report.piece_info_removed, 2);
    assert_eq!(report.total_removed, 8);

    let clean = Document::load(&output).unwrap();
    assert!(clean.trailer.get(b"Info").is_err());
    let root = clean
        .get_object(clean.trailer.get(b"Root").unwrap().as_reference().unwrap())
        .unwrap()
        .as_dict()
        .unwrap();
    assert!(!root.has(b"Metadata"));
    assert!(!root.has(b"OpenAction"));
    assert!(!root.has(b"PieceInfo"));

    let page_id = *clean.get_pages().get(&1).unwrap();
    let pd = clean.get_object(page_id).unwrap().as_dict().unwrap();
    assert!(!pd.has(b"Metadata"));
    assert!(!pd.has(b"PieceInfo"));

    assert!(
        !render_page_png(&output, 1, 1.0)
            .unwrap()
            .png_bytes
            .is_empty()
    );
}

#[test]
fn compare_pdfs_all_pages_reports_unchanged_modified_and_added_pages() {
    let dir = temp_dir("diffall");
    let a = dir.join("a.pdf");
    let b = dir.join("b.pdf");
    text_pages_pdf(&a, &["Alpha\nBeta", "Same Page"]);
    text_pages_pdf(&b, &["Alpha\nGamma", "Same Page", "Brand New Page"]);

    let report = compare_pdfs_all_pages(&a, &b).unwrap();
    assert_eq!(report.pages_a, 2);
    assert_eq!(report.pages_b, 3);
    assert_eq!(report.pages_changed, 2);
    assert_eq!(report.pages[0].status, "modified");
    assert_eq!(report.pages[0].added_lines, vec!["Gamma"]);
    assert_eq!(report.pages[0].removed_lines, vec!["Beta"]);
    assert_eq!(report.pages[1].status, "unchanged");
    assert_eq!(report.pages[2].status, "added");
    assert_eq!(report.pages[2].added_lines, vec!["Brand New Page"]);
}
