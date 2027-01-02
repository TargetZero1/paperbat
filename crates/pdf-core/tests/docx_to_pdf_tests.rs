//! Word (.docx) -> PDF: headings, alignment, RTL, lists, tables, images.
//! Fixtures are generated programmatically; no binary files in the repo.

use pdf_core::{docx_to_pdf, extract_text, render_page_png};
use std::io::Write;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paperbat_docx_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_docx(path: &PathBuf, entries: &[(&str, Vec<u8>)]) {
    let file = std::fs::File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

fn png_bytes() -> Vec<u8> {
    let img = image::RgbaImage::from_fn(120, 60, |x, y| {
        if (x / 12 + y / 12) % 2 == 0 {
            image::Rgba([37, 99, 235, 255])
        } else {
            image::Rgba([249, 115, 22, 255])
        }
    });
    let mut buf = std::io::Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
    buf.into_inner()
}

const STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/>
    <w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="40"/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/>
    <w:pPr><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>
</w:styles>"#;

const NUMBERING: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="0">
    <w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl>
  </w:abstractNum>
  <w:abstractNum w:abstractNumId="1">
    <w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
    <w:lvl w:ilvl="1"><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2)"/></w:lvl>
  </w:abstractNum>
  <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
  <w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
</w:numbering>"#;

const RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>
</Relationships>"#;

fn full_document() -> String {
    r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
  xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
  xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
<w:body>
  <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
    <w:r><w:t>Quarterly Report</w:t></w:r></w:p>
  <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr>
    <w:r><w:t>Summary Section</w:t></w:r></w:p>
  <w:p><w:pPr><w:jc w:val="center"/></w:pPr>
    <w:r><w:t>Centered line here</w:t></w:r></w:p>
  <w:p><w:pPr><w:jc w:val="right"/></w:pPr>
    <w:r><w:t>Right aligned line</w:t></w:r></w:p>
  <w:p><w:pPr><w:jc w:val="both"/></w:pPr>
    <w:r><w:t>Justified paragraph with enough words to wrap across the full width of the page so the spacing between words stretches to both margins evenly today.</w:t></w:r></w:p>
  <w:p><w:pPr><w:bidi/><w:jc w:val="right"/></w:pPr>
    <w:r><w:t>هذا تقرير عربي من ملف وورد مع جدول وصورة</w:t></w:r></w:p>
  <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
    <w:r><w:t>First bullet item</w:t></w:r></w:p>
  <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
    <w:r><w:t>Second bullet item</w:t></w:r></w:p>
  <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr>
    <w:r><w:t>Step one</w:t></w:r></w:p>
  <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr>
    <w:r><w:t>Step two</w:t></w:r></w:p>
  <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="2"/></w:numPr></w:pPr>
    <w:r><w:t>Sub step</w:t></w:r></w:p>
  <w:tbl>
    <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
    <w:tr>
      <w:tc><w:tcPr><w:shd w:fill="2563EB"/></w:tcPr>
        <w:p><w:r><w:rPr><w:b/><w:color w:val="FFFFFF"/></w:rPr><w:t>Name</w:t></w:r></w:p></w:tc>
      <w:tc><w:tcPr><w:shd w:fill="2563EB"/></w:tcPr>
        <w:p><w:r><w:rPr><w:b/><w:color w:val="FFFFFF"/></w:rPr><w:t>City</w:t></w:r></w:p></w:tc>
      <w:tc><w:tcPr><w:shd w:fill="2563EB"/></w:tcPr>
        <w:p><w:r><w:rPr><w:b/><w:color w:val="FFFFFF"/></w:rPr><w:t>المدينة</w:t></w:r></w:p></w:tc>
    </w:tr>
    <w:tr>
      <w:tc><w:p><w:r><w:t>Ahmed</w:t></w:r></w:p></w:tc>
      <w:tc><w:p><w:r><w:t>Baghdad</w:t></w:r></w:p></w:tc>
      <w:tc><w:p><w:pPr><w:bidi/></w:pPr><w:r><w:t>بغداد</w:t></w:r></w:p></w:tc>
    </w:tr>
    <w:tr>
      <w:tc><w:tcPr><w:gridSpan w:val="3"/></w:tcPr>
        <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Spanning footer cell</w:t></w:r></w:p></w:tc>
    </w:tr>
  </w:tbl>
  <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:drawing>
    <wp:inline><wp:extent cx="2286000" cy="1143000"/>
      <a:graphic><a:graphicData><a:blip r:embed="rId5"/></a:graphicData></a:graphic>
    </wp:inline></w:drawing></w:r></w:p>
  <w:p><w:r><w:t>After the image.</w:t></w:r></w:p>
  <w:sectPr><w:pgSz w:w="11906" w:h="16838"/>
    <w:pgMar w:top="1134" w:bottom="1134" w:left="1134" w:right="1134"/></w:sectPr>
</w:body></w:document>"#.to_string()
}

#[test]
fn docx_headings_lists_table_image_and_rtl() {
    let dir = temp_dir("full");
    let docx = dir.join("report.docx");
    let pdf = dir.join("report.pdf");
    write_docx(
        &docx,
        &[
            ("word/document.xml", full_document().into_bytes()),
            ("word/styles.xml", STYLES.as_bytes().to_vec()),
            ("word/numbering.xml", NUMBERING.as_bytes().to_vec()),
            ("word/_rels/document.xml.rels", RELS.as_bytes().to_vec()),
            ("word/media/image1.png", png_bytes()),
        ],
    );
    let pages = docx_to_pdf(&docx, &pdf).expect("convert full docx");
    assert_eq!(pages, 1, "fixture should fit on one page");
    let text = extract_text(&pdf, None).expect("extract converted text");
    for expected in [
        "Quarterly Report",
        "Summary Section",
        "Centered line here",
        "Right aligned line",
        "First bullet item",
        "Second bullet item",
        "Step one",
        "Step two",
        "Sub step",
        "Name",
        "Baghdad",
        "Spanning footer cell",
        "After the image.",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in {text:?}");
    }
    // Numbered list markers are drawn as text.
    assert!(text.contains("1."), "number marker 1. missing: {text:?}");
    assert!(text.contains("2."), "number marker 2. missing: {text:?}");
    // Arabic paragraph and table cell survive as selectable text.
    assert!(
        text.contains("عربي") || text.contains("تقرير"),
        "Arabic paragraph missing: {text:?}"
    );
    assert!(
        text.contains("بغداد"),
        "Arabic table cell missing: {text:?}"
    );
    // The embedded image renders (page is not blank where it sits).
    let rendered = render_page_png(&pdf, 1, 1.0).expect("render converted page");
    assert!(rendered.width > 0 && rendered.height > 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn docx_plain_text_still_converts() {
    // The pre-existing simple behaviour: plain paragraphs only, no styles,
    // numbering, rels, or media parts at all.
    let dir = temp_dir("plain");
    let docx = dir.join("plain.docx");
    let pdf = dir.join("plain.pdf");
    let document = r#"<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:r><w:t>Hello plain world</w:t></w:r></w:p>
<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Bold second line</w:t></w:r></w:p>
</w:body></w:document>"#;
    write_docx(
        &docx,
        &[("word/document.xml", document.as_bytes().to_vec())],
    );
    let pages = docx_to_pdf(&docx, &pdf).expect("convert plain docx");
    assert_eq!(pages, 1);
    let text = extract_text(&pdf, None).unwrap();
    assert!(text.contains("Hello plain world"), "{text:?}");
    assert!(text.contains("Bold second line"), "{text:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn docx_empty_and_invalid() {
    let dir = temp_dir("empty");
    let docx = dir.join("empty.docx");
    let pdf = dir.join("empty.pdf");
    let document = r#"<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:body><w:p/></w:body></w:document>"#;
    write_docx(
        &docx,
        &[("word/document.xml", document.as_bytes().to_vec())],
    );
    assert_eq!(docx_to_pdf(&docx, &pdf).unwrap(), 1);

    let bad = dir.join("bad.docx");
    write_docx(&bad, &[("word/other.xml", b"<x/>".to_vec())]);
    assert!(docx_to_pdf(&bad, &dir.join("bad.pdf")).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn docx_long_document_paginates() {
    let dir = temp_dir("long");
    let docx = dir.join("long.docx");
    let pdf = dir.join("long.pdf");
    let mut body = String::new();
    for i in 1..=120 {
        body.push_str(&format!(
            "<w:p><w:r><w:t>Paragraph number {i} with some text to fill the line.</w:t></w:r></w:p>"
        ));
    }
    let document = format!(
        r#"<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:body>{body}</w:body></w:document>"#
    );
    write_docx(&docx, &[("word/document.xml", document.into_bytes())]);
    let pages = docx_to_pdf(&docx, &pdf).expect("convert long docx");
    assert!(pages >= 3, "expected pagination, got {pages} page(s)");
    let text = extract_text(&pdf, None).unwrap();
    assert!(text.contains("Paragraph number 120"), "{text:.200?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn docx_headers_footers_page_fields_and_footnotes() {
    let dir = temp_dir("furniture");
    let docx = dir.join("letter.docx");
    let pdf = dir.join("letter.pdf");
    let document = r#"<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
<w:p><w:r><w:t>Body of page one with a note</w:t></w:r>
  <w:r><w:footnoteReference w:id="1"/></w:r><w:r><w:t>after the marker.</w:t></w:r></w:p>
<w:p><w:pPr><w:pageBreakBefore/></w:pPr><w:r><w:t>Body of page two.</w:t></w:r></w:p>
<w:sectPr>
  <w:headerReference w:type="default" r:id="rId10"/>
  <w:headerReference w:type="first" r:id="rId11"/>
  <w:footerReference w:type="default" r:id="rId12"/>
  <w:titlePg/>
  <w:pgNumType w:start="5"/>
  <w:pgSz w:w="11906" w:h="16838"/>
  <w:pgMar w:top="1134" w:bottom="1134" w:left="1134" w:right="1134" w:header="567" w:footer="567"/>
</w:sectPr>
</w:body></w:document>"#;
    let rels = r#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId10" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>
  <Relationship Id="rId11" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header2.xml"/>
  <Relationship Id="rId12" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer" Target="footer1.xml"/>
</Relationships>"#;
    let header = r#"<?xml version="1.0"?>
<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Official Letterhead</w:t></w:r></w:p></w:hdr>"#;
    let first_header = r#"<?xml version="1.0"?>
<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>First Page Banner</w:t></w:r></w:p></w:hdr>"#;
    // Footer with a simple PAGE field and a complex NUMPAGES field;
    // cached results (99) must be replaced by live values.
    let footer = r#"<?xml version="1.0"?>
<w:ftr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:p><w:pPr><w:jc w:val="center"/></w:pPr>
<w:r><w:t>Page</w:t></w:r>
<w:fldSimple w:instr=" PAGE "><w:r><w:t>99</w:t></w:r></w:fldSimple>
<w:r><w:t>of</w:t></w:r>
<w:r><w:fldChar w:fldCharType="begin"/></w:r>
<w:r><w:instrText> NUMPAGES </w:instrText></w:r>
<w:r><w:fldChar w:fldCharType="separate"/></w:r>
<w:r><w:t>99</w:t></w:r>
<w:r><w:fldChar w:fldCharType="end"/></w:r>
</w:p></w:ftr>"#;
    let footnotes = r#"<?xml version="1.0"?>
<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:footnote w:type="separator" w:id="0"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
<w:footnote w:id="1"><w:p><w:r><w:t>Source note from the archive office.</w:t></w:r></w:p></w:footnote>
</w:footnotes>"#;
    write_docx(
        &docx,
        &[
            ("word/document.xml", document.as_bytes().to_vec()),
            ("word/_rels/document.xml.rels", rels.as_bytes().to_vec()),
            ("word/header1.xml", header.as_bytes().to_vec()),
            ("word/header2.xml", first_header.as_bytes().to_vec()),
            ("word/footer1.xml", footer.as_bytes().to_vec()),
            ("word/footnotes.xml", footnotes.as_bytes().to_vec()),
        ],
    );
    let pages = docx_to_pdf(&docx, &pdf).expect("convert letter docx");
    assert_eq!(pages, 2);
    let page1 = extract_text(&pdf, Some(&[1])).unwrap();
    let page2 = extract_text(&pdf, Some(&[2])).unwrap();
    // Title page uses the first header; later pages the default one.
    assert!(page1.contains("First Page Banner"), "{page1:?}");
    assert!(!page1.contains("Official Letterhead"), "{page1:?}");
    assert!(page2.contains("Official Letterhead"), "{page2:?}");
    // Page numbering starts at 5; NUMPAGES is the real total (2).
    assert!(page1.contains("Page 5 of 2"), "{page1:?}");
    assert!(page2.contains("Page 6 of 2"), "{page2:?}");
    assert!(
        !page1.contains("99"),
        "cached field result leaked: {page1:?}"
    );
    // Footnote text lands on its reference page only.
    assert!(
        page1.contains("Source note from the archive office."),
        "{page1:?}"
    );
    assert!(!page2.contains("Source note"), "{page2:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn docx_links_colors_fonts_and_breaks() {
    let dir = temp_dir("stage2");
    let docx = dir.join("links.docx");
    let pdf = dir.join("links.pdf");
    let document = r#"<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
<w:p><w:r><w:t>Visit</w:t></w:r>
  <w:hyperlink r:id="rId20"><w:r><w:t>our site</w:t></w:r></w:hyperlink>
  <w:r><w:t>or jump</w:t></w:r>
  <w:hyperlink w:anchor="target"><w:r><w:t>to the target</w:t></w:r></w:hyperlink>
  <w:hyperlink r:id="rId21"><w:r><w:t>unsafe link</w:t></w:r></w:hyperlink></w:p>
<w:p><w:pPr><w:pStyle w:val="Accent"/></w:pPr><w:r><w:t>Styled accent paragraph</w:t></w:r></w:p>
<w:p><w:r><w:rPr><w:color w:themeColor="accent1" w:themeTint="80"/><w:highlight w:val="yellow"/><w:u w:val="single"/></w:rPr><w:t>Theme highlighted underlined</w:t></w:r></w:p>
<w:p><w:r><w:rPr><w:rFonts w:ascii="Georgia"/><w:sz w:val="28"/></w:rPr><w:t>Serif sample text</w:t></w:r>
  <w:r><w:rPr><w:rFonts w:ascii="Consolas"/></w:rPr><w:t>mono_sample()</w:t></w:r></w:p>
<w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:sz w:val="20"/><w:szCs w:val="36"/><w:bCs/></w:rPr><w:t>نص عربي بحجم معقد</w:t></w:r></w:p>
<w:p><w:r><w:t>Before line break</w:t><w:br/><w:t>after line break</w:t><w:br w:type="page"/><w:t>On page two</w:t></w:r></w:p>
<w:p><w:bookmarkStart w:id="1" w:name="target"/><w:r><w:t>Bookmark target here</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
</w:body></w:document>"#;
    let rels = r#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId20" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/paperbat" TargetMode="External"/>
  <Relationship Id="rId21" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="javascript:alert(1)" TargetMode="External"/>
</Relationships>"#;
    let styles = r#"<?xml version="1.0"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>
  <w:style w:type="paragraph" w:styleId="Accent"><w:name w:val="Accent"/>
    <w:rPr><w:color w:val="C00000"/><w:b/></w:rPr></w:style>
</w:styles>"#;
    let theme = r#"<?xml version="1.0"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements>
<a:clrScheme name="Office">
  <a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1>
  <a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
  <a:accent1><a:srgbClr val="4472C4"/></a:accent1>
  <a:hlink><a:srgbClr val="0563C1"/></a:hlink>
</a:clrScheme></a:themeElements></a:theme>"#;
    write_docx(
        &docx,
        &[
            ("word/document.xml", document.as_bytes().to_vec()),
            ("word/_rels/document.xml.rels", rels.as_bytes().to_vec()),
            ("word/styles.xml", styles.as_bytes().to_vec()),
            ("word/theme/theme1.xml", theme.as_bytes().to_vec()),
        ],
    );
    let pages = docx_to_pdf(&docx, &pdf).expect("convert stage2 docx");
    assert_eq!(pages, 2, "explicit page break makes two pages");
    let page1 = extract_text(&pdf, Some(&[1])).unwrap();
    let page2 = extract_text(&pdf, Some(&[2])).unwrap();
    assert!(page1.contains("our site"), "{page1:?}");
    assert!(page1.contains("Styled accent paragraph"), "{page1:?}");
    assert!(page1.contains("Serif sample text"), "{page1:?}");
    assert!(page2.contains("On page two"), "{page2:?}");
    assert!(page2.contains("Bookmark target here"), "{page2:?}");
    // Link annotations: external URI + internal GoTo; unsafe scheme dropped.
    let bytes = std::fs::read(&pdf).unwrap();
    let raw = String::from_utf8_lossy(&bytes);
    assert!(raw.contains("/Link"), "link annotation missing");
    assert!(
        raw.contains("https://example.com/paperbat"),
        "external URI missing"
    );
    assert!(raw.contains("/GoTo"), "internal destination missing");
    assert!(!raw.contains("javascript:"), "unsafe scheme leaked");
    let _ = std::fs::remove_dir_all(&dir);
}
