//! Pure-Rust table extraction and CSV / XLSX export tests.

use lopdf::{Document, Stream, dictionary};
use pdf_core::{PdfError, export_tables_to_csv, export_tables_to_xlsx, extract_tables};
use std::io::Read;
use std::path::{Path, PathBuf};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paperbat_tables_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn pdf_with_table(path: &Path) {
    let mut doc = Document::with_version("1.7");
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    // Wide X gaps between columns so layout detects table cells cleanly; prose line has no gaps.
    let ops = [
        "BT /F1 12 Tf 40 760 Td (Quarterly Summary Report) Tj ET",
        "BT /F1 11 Tf 40 710 Td (Item) Tj 160 0 Td (Qty) Tj 120 0 Td (Price) Tj ET",
        "BT /F1 11 Tf 40 692 Td (Widget, \"A\") Tj 160 0 Td (2) Tj 120 0 Td (12.50) Tj ET",
        "BT /F1 11 Tf 40 674 Td (Cable) Tj 160 0 Td (007) Tj 120 0 Td (5.00) Tj ET",
        "BT /F1 12 Tf 40 620 Td (End of summary.) Tj ET",
    ]
    .join("\n");
    let content = doc.add_object(Stream::new(dictionary! {}, ops.into_bytes()));
    let pages_id = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
    });
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()] }.into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

fn pdf_without_table(path: &Path) {
    let mut doc = Document::with_version("1.7");
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let ops = "BT /F1 12 Tf 40 720 Td (Just plain prose with no table columns.) Tj ET";
    let content = doc.add_object(Stream::new(dictionary! {}, ops.as_bytes().to_vec()));
    let pages_id = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
    });
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()] }.into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

#[test]
fn extract_and_export_tables_to_csv_and_xlsx() {
    let dir = temp_dir("csv_xlsx");
    let src = dir.join("tbl.pdf");
    let csv_out = dir.join("out.csv");
    let xlsx_out = dir.join("out.xlsx");
    pdf_with_table(&src);

    let tables = extract_tables(&src, None).unwrap();
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].page_number, 1);
    assert_eq!(
        tables[0].rows,
        vec![
            vec!["Item", "Qty", "Price"],
            vec!["Widget, \"A\"", "2", "12.50"],
            vec!["Cable", "007", "5.00"],
        ]
    );

    assert_eq!(export_tables_to_csv(&src, None, &csv_out).unwrap(), 1);
    let csv = std::fs::read_to_string(&csv_out).unwrap();
    assert!(csv.contains("\"Widget, \"\"A\"\"\",2,12.50"), "csv={csv:?}");
    assert!(csv.contains("Cable,007,5.00"), "csv={csv:?}");

    assert_eq!(export_tables_to_xlsx(&src, None, &xlsx_out).unwrap(), 1);
    let file = std::fs::File::open(&xlsx_out).unwrap();
    let mut zip = zip::ZipArchive::new(file).unwrap();
    for required in [
        "[Content_Types].xml",
        "_rels/.rels",
        "xl/workbook.xml",
        "xl/_rels/workbook.xml.rels",
        "xl/styles.xml",
        "xl/worksheets/sheet1.xml",
    ] {
        assert!(zip.by_name(required).is_ok(), "missing {required}");
    }
    let mut sheet_xml = String::new();
    zip.by_name("xl/worksheets/sheet1.xml")
        .unwrap()
        .read_to_string(&mut sheet_xml)
        .unwrap();
    assert!(sheet_xml.contains("Widget, &quot;A&quot;"), "{sheet_xml}");
    assert!(
        sheet_xml.contains(r#"t="inlineStr"><is><t xml:space="preserve">007</t>"#),
        "leading-zero ID must stay string: {sheet_xml}"
    );
    assert!(sheet_xml.contains("<v>12.50</v>"), "{sheet_xml}");
    assert!(sheet_xml.contains("<v>2</v>"), "{sheet_xml}");
}

#[test]
fn export_tables_errors_cleanly_when_no_tables_exist() {
    let dir = temp_dir("empty");
    let src = dir.join("prose.pdf");
    let csv_out = dir.join("none.csv");
    let xlsx_out = dir.join("none.xlsx");
    pdf_without_table(&src);

    assert!(extract_tables(&src, None).unwrap().is_empty());
    assert!(matches!(
        export_tables_to_csv(&src, None, &csv_out).unwrap_err(),
        PdfError::InvalidInput(_)
    ));
    assert!(matches!(
        export_tables_to_xlsx(&src, None, &xlsx_out).unwrap_err(),
        PdfError::InvalidInput(_)
    ));
    assert!(!csv_out.exists());
    assert!(!xlsx_out.exists());
}
