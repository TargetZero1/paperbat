use lopdf::{Document, Object, Stream, dictionary};
use pdf_core::{
    BookmarkItem, RedactPreset, add_bookmark, create_sample_pdf, delete_bookmark, extract_text,
    list_bookmarks, redact_text_patterns, search_text, set_bookmarks, split_pdf_by_bookmarks,
};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn make_lines_pdf(path: &Path, lines: &[&str]) {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let mut stream_src = String::new();
    let mut y = 760i32;
    for line in lines {
        let escaped = line
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        stream_src.push_str(&format!(
            "BT /F1 12 Tf 1 0 0 1 50 {y} Tm ({escaped}) Tj ET\n"
        ));
        y -= 28;
    }
    let content_id = doc.add_object(Stream::new(dictionary! {}, stream_src.into_bytes()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(page_id)],
            "Count" => 1,
        }
        .into(),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => Object::Reference(pages_id),
    });
    doc.trailer.set("Root", Object::Reference(catalog_id));
    doc.save(path).unwrap();
}

#[test]
fn bookmarks_add_nest_unicode_delete_clear_and_split() {
    let dir = TempDir::new("paperbat-bookmarks");
    let src = dir.path().join("src.pdf");
    let nested = dir.path().join("nested.pdf");
    let appended = dir.path().join("appended.pdf");
    let deleted = dir.path().join("deleted.pdf");
    let cleared = dir.path().join("cleared.pdf");
    let split_dir = dir.path().join("split");
    std::fs::create_dir_all(&split_dir).unwrap();

    create_sample_pdf(&src, 4).unwrap();

    // Invalid out-of-range page must error.
    assert!(
        set_bookmarks(
            &src,
            &[BookmarkItem {
                title: "Bad".into(),
                page_number: Some(99),
                depth: 0,
            }],
            &nested
        )
        .is_err()
    );

    // Nested ASCII + Unicode/RTL titles round-trip cleanly.
    let items = vec![
        BookmarkItem {
            title: "Chapter 1".into(),
            page_number: Some(1),
            depth: 0,
        },
        BookmarkItem {
            title: "فصل فرعي".into(),
            page_number: Some(2),
            depth: 1,
        },
        BookmarkItem {
            title: "Chapter 2".into(),
            page_number: Some(3),
            depth: 0,
        },
    ];
    let n = set_bookmarks(&src, &items, &nested).unwrap();
    assert_eq!(n, 3);
    let read_back = list_bookmarks(&nested).unwrap();
    assert_eq!(read_back.len(), 3);
    assert_eq!(read_back[0].title, "Chapter 1");
    assert_eq!(read_back[0].page_number, Some(1));
    assert_eq!(read_back[0].depth, 0);
    assert_eq!(read_back[1].title, "فصل فرعي");
    assert_eq!(read_back[1].page_number, Some(2));
    assert_eq!(read_back[1].depth, 1);
    assert_eq!(read_back[2].title, "Chapter 2");
    assert_eq!(read_back[2].page_number, Some(3));
    assert_eq!(read_back[2].depth, 0);

    // Generated outlines work with split_pdf_by_bookmarks.
    let splits = split_pdf_by_bookmarks(&nested, 0, &split_dir).unwrap();
    assert_eq!(splits.len(), 2);

    // Append and delete.
    let n2 = add_bookmark(&nested, "Appendix", 4, 0, &appended).unwrap();
    assert_eq!(n2, 4);
    assert_eq!(list_bookmarks(&appended).unwrap()[3].title, "Appendix");

    let n3 = delete_bookmark(&appended, 1, &deleted).unwrap();
    assert_eq!(n3, 3);
    let after_del = list_bookmarks(&deleted).unwrap();
    assert!(after_del.iter().all(|b| b.title != "فصل فرعي"));

    // Empty list clears /Outlines.
    assert_eq!(set_bookmarks(&deleted, &[], &cleared).unwrap(), 0);
    assert!(list_bookmarks(&cleared).unwrap().is_empty());
}

#[test]
fn redact_patterns_scrubs_pii_and_preserves_safe_text() {
    let dir = TempDir::new("paperbat-redact-patterns");
    let src = dir.path().join("pii.pdf");
    let out = dir.path().join("redacted.pdf");

    make_lines_pdf(
        &src,
        &[
            "Public Report 2027",
            "alice@example.com",
            "4111-1111-1111-1111",
            "1111-1111-1111-1111",
            "123-45-6789",
            "192.168.10.42",
            "Project-Falcon",
        ],
    );

    let report = redact_text_patterns(
        &src,
        &[
            RedactPreset::Email,
            RedactPreset::CreditCard,
            RedactPreset::Ssn,
            RedactPreset::Ipv4,
        ],
        &["project-falcon".to_string()],
        false,
        None,
        &out,
    )
    .unwrap();

    assert!(
        report.matches_redacted >= 5,
        "expected >= 5 matches, got {:?}",
        report
    );
    assert_eq!(report.pages_affected, 1);
    // Samples must not echo raw PII verbatim.
    for s in &report.matched_samples {
        assert!(!s.contains("alice@example.com"), "raw email leaked: {s}");
        assert!(!s.contains("123-45-6789"), "raw SSN leaked: {s}");
        assert!(!s.contains("4111-1111-1111-1111"), "raw card leaked: {s}");
    }

    let text = extract_text(&out, Some(&[1])).unwrap();
    for secret in [
        "alice@example.com",
        "4111-1111-1111-1111",
        "123-45-6789",
        "192.168.10.42",
        "Project-Falcon",
    ] {
        assert!(
            !text.contains(secret),
            "secret '{secret}' survived in extracted text:\n{text}"
        );
        assert!(
            search_text(&out, secret).unwrap().is_empty(),
            "secret '{secret}' still searchable after redaction"
        );
    }

    // Safe text and Luhn-invalid number remain intact.
    assert!(
        text.contains("Public Report 2027"),
        "safe text was unexpectedly removed:\n{text}"
    );
    assert!(
        text.contains("1111-1111-1111-1111"),
        "Luhn-invalid number should not be redacted:\n{text}"
    );
}

#[test]
fn redact_patterns_rejects_empty_rules_and_false_positives() {
    let dir = TempDir::new("paperbat-redact-edge");
    let src = dir.path().join("edge.pdf");
    let out = dir.path().join("edge_out.pdf");

    make_lines_pdf(
        &src,
        &[
            "Invalid SSN 000-12-3456",
            "Invalid IP 999.1.2.3",
            "Order 123456789",
        ],
    );

    assert!(redact_text_patterns(&src, &[], &[], false, None, &out).is_err());

    let report = redact_text_patterns(
        &src,
        &[
            RedactPreset::Email,
            RedactPreset::CreditCard,
            RedactPreset::Ssn,
            RedactPreset::Ipv4,
            RedactPreset::Phone,
        ],
        &[],
        false,
        None,
        &out,
    )
    .unwrap();
    assert_eq!(report.matches_redacted, 0, "unexpected hit: {report:?}");
    assert_eq!(report.pages_affected, 0);
    assert!(out.is_file());
}
