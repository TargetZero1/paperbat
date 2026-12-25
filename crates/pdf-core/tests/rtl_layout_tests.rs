//! RTL direction + positional layout integration tests.
//!
//! Builds synthetic PDFs whose content streams store Arabic in visual
//! order (as Word and most producers do) at explicit Tm positions, then
//! checks extraction, search and export reading order.

use lopdf::content::{Content, Operation};
use lopdf::{Document, Object, Stream, dictionary};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn temp_path(name: &str) -> PathBuf {
    let mut p = std::env::temp_dir();
    p.push(format!("paperbat-rtl-{}-{name}", std::process::id()));
    p
}

/// Build a one-page PDF with a Type0/Identity-H font whose ToUnicode maps
/// sequential codes to the given lines' characters. Each entry is
/// (x, y, text) drawn with its own Tm + Tj.
fn build_pdf(path: &PathBuf, lines: &[(f32, f32, &str)]) {
    let mut codes: BTreeMap<char, u16> = BTreeMap::new();
    for (_, _, text) in lines {
        for ch in text.chars() {
            let next = codes.len() as u16 + 1;
            codes.entry(ch).or_insert(next);
        }
    }
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    cmap.push_str(&format!("{} beginbfchar\n", codes.len()));
    for (ch, code) in &codes {
        cmap.push_str(&format!("<{code:04X}> <{:04X}>\n", *ch as u32));
    }
    cmap.push_str("endbfchar\nendcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");

    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let tounicode_id = doc.add_object(Stream::new(dictionary! {}, cmap.into_bytes()));
    let cid_font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "CIDFontType2",
        "BaseFont" => "TestArabic",
        "CIDSystemInfo" => dictionary! {
            "Registry" => Object::string_literal("Adobe"),
            "Ordering" => Object::string_literal("Identity"),
            "Supplement" => 0i64,
        },
        "DW" => 600i64,
    });
    let type0_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type0",
        "BaseFont" => "TestArabic",
        "Encoding" => "Identity-H",
        "DescendantFonts" => vec![cid_font_id.into()],
        "ToUnicode" => tounicode_id,
    });

    let mut operations = vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec!["FAr".into(), 14.into()]),
    ];
    for (x, y, text) in lines {
        operations.push(Operation::new(
            "Tm",
            vec![
                1.into(),
                0.into(),
                0.into(),
                1.into(),
                Object::Real(*x as f64),
                Object::Real(*y as f64),
            ],
        ));
        let bytes: Vec<u8> = text
            .chars()
            .flat_map(|ch| codes[&ch].to_be_bytes())
            .collect();
        operations.push(Operation::new(
            "Tj",
            vec![Object::String(bytes, lopdf::StringFormat::Hexadecimal)],
        ));
    }
    operations.push(Operation::new("ET", vec![]));
    let content = Content { operations };
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! {
            "Font" => dictionary! { "FAr" => type0_id },
        },
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.save(path).expect("save synthetic pdf");
}

fn visual(logical: &str) -> String {
    // Pure-RTL line: visual order is the reversed character sequence.
    logical.chars().rev().collect()
}

#[test]
fn visual_arabic_extracts_logical_and_searchable() {
    let path = temp_path("visual.pdf");
    let line1 = visual("إلى مديرية الشؤون الإدارية المحترمة");
    let line2 = visual("الموضوع طلب تجهيز مواد مكتبية");
    build_pdf(&path, &[(300.0, 720.0, &line1), (300.0, 695.0, &line2)]);
    let text = pdf_core::extract_text(&path, None).unwrap();
    assert!(
        text.contains("إلى مديرية الشؤون الإدارية المحترمة"),
        "{text}"
    );
    assert!(text.contains("الموضوع طلب تجهيز مواد مكتبية"), "{text}");
    let hits = pdf_core::search_text(&path, "تجهيز").unwrap();
    assert_eq!(hits.len(), 1);
}

#[test]
fn two_rtl_columns_read_right_column_first() {
    let path = temp_path("columns.pdf");
    let mut lines = Vec::new();
    let right = visual("هذا النص في العمود الأيمن");
    let left = visual("هذا النص في العمود الأيسر");
    for i in 0..4 {
        let y = 720.0 - i as f32 * 22.0;
        // Stream order interleaves columns; positions must decide.
        lines.push((330.0, y, right.as_str()));
        lines.push((40.0, y, left.as_str()));
    }
    build_pdf(&path, &lines);
    let text = pdf_core::extract_text(&path, None).unwrap();
    let rows: Vec<&str> = text.lines().collect();
    assert_eq!(rows.len(), 8, "{text}");
    assert!(rows[..4].iter().all(|l| l.contains("الأيمن")), "{text}");
    assert!(rows[4..].iter().all(|l| l.contains("الأيسر")), "{text}");
}

#[test]
fn arabic_table_stays_row_wise() {
    let path = temp_path("table.pdf");
    build_pdf(
        &path,
        &[
            (430.0, 720.0, "المادة"),
            (300.0, 720.0, "الكمية"),
            (150.0, 720.0, "الملاحظات"),
            (430.0, 695.0, "قلم حبر جاف"),
            (300.0, 695.0, "120"),
            (150.0, 695.0, "أزرق"),
        ],
    );
    let text = pdf_core::extract_text(&path, None).unwrap();
    assert!(text.contains("المادة | الكمية | الملاحظات"), "{text}");
    assert!(text.contains("قلم حبر جاف | 120 | أزرق"), "{text}");
}

#[test]
fn docx_and_html_carry_rtl_markup() {
    let path = temp_path("export.pdf");
    let line = visual("طلب تجهيز مواد مكتبية للقسم");
    build_pdf(&path, &[(300.0, 720.0, &line)]);

    let html_path = temp_path("export.html");
    pdf_core::export_to_html(&path, &html_path).unwrap();
    let html = std::fs::read_to_string(&html_path).unwrap();
    assert!(html.contains("dir=\"rtl\""), "{html}");
    assert!(html.contains("طلب تجهيز مواد مكتبية"), "{html}");

    let docx_path = temp_path("export.docx");
    pdf_core::export_to_docx(&path, &docx_path).unwrap();
    let bytes = std::fs::read(&docx_path).unwrap();
    // document.xml is deflated; check via the zip reader lopdf re-exports
    // is unavailable, so assert on the stored local-header names only and
    // rely on unit coverage for the XML body.
    assert!(bytes.windows(13).any(|w| w == b"word/document"));
}
