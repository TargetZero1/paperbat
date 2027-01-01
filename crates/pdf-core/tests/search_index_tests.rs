//! Persistent local full-text search index tests.

use lopdf::{Document, Stream, dictionary};
use pdf_core::{build_or_update_search_index, search_local_index};
use std::path::{Path, PathBuf};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "paperbat_search_index_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_text_pdf(path: &Path, text: &str) {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let content = format!("BT /F1 12 Tf 40 720 Td ({text}) Tj ET");
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page_id.into()] }.into(),
    );
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    doc.save(path).unwrap();
}

#[test]
fn index_builds_incrementally_prunes_and_ranks_queries() {
    let dir = temp_dir("roundtrip");
    let docs = dir.join("pdfs");
    let nested = docs.join("sub");
    std::fs::create_dir_all(&nested).unwrap();
    let index_path = dir.join("index.json");

    let alpha = docs.join("alpha.pdf");
    let beta = nested.join("beta.pdf");
    write_text_pdf(&alpha, "Annual financial report covering solar growth");
    write_text_pdf(&beta, "Solar inverter manual and financial maintenance");

    let non_rec = build_or_update_search_index(&docs, &index_path, false).unwrap();
    assert_eq!(non_rec.total_documents, 1);
    assert_eq!(non_rec.indexed_documents, 1);

    let rec = build_or_update_search_index(&docs, &index_path, true).unwrap();
    assert_eq!(rec.total_documents, 2);
    assert_eq!(rec.indexed_documents, 1);
    assert_eq!(rec.skipped_unchanged, 1);
    assert!(rec.failed_files.is_empty());

    // Second pass reuses both unchanged files
    let second = build_or_update_search_index(&docs, &index_path, true).unwrap();
    assert_eq!(second.total_documents, 2);
    assert_eq!(second.indexed_documents, 0);
    assert_eq!(second.skipped_unchanged, 2);

    // Multi-token AND query ranks exact phrase higher than split words
    let hits = search_local_index(&index_path, "financial report", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].path.ends_with("alpha.pdf"));
    assert!(hits[0].score > 10.0, "expected phrase bonus");
    assert!(hits[0].snippet.contains("financial report"));

    let both = search_local_index(&index_path, "solar financial", 10).unwrap();
    assert_eq!(both.len(), 2);

    // Modify one file (change byte length) and delete the other
    write_text_pdf(
        &alpha,
        "Updated annual report covering wind turbine efficiency",
    );
    std::fs::remove_file(&beta).unwrap();

    let updated = build_or_update_search_index(&docs, &index_path, true).unwrap();
    assert_eq!(updated.total_documents, 1);
    assert_eq!(updated.indexed_documents, 1);
    assert_eq!(updated.pruned_documents, 1);

    let after = search_local_index(&index_path, "wind turbine", 10).unwrap();
    assert_eq!(after.len(), 1);
    assert!(
        search_local_index(&index_path, "inverter", 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        search_local_index(&index_path, "   ", 10)
            .unwrap()
            .is_empty()
    );

    let _ = std::fs::remove_dir_all(dir);
}
