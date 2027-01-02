//! Regression tests for core sanitization, parser bounds, recursion guards, and signature checks.

use lopdf::{Document, Object, Stream, dictionary};
use pdf_core::{
    CertSignOptions, SigningTime, create_identity_pkcs12, create_sample_pdf, docx_to_pdf,
    inspect_signatures, list_bookmarks, sanitize_pdf_deep, sign_pdf_with_certificate,
};
use std::io::Write;
use std::path::PathBuf;
use zip::write::SimpleFileOptions;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paperbat_harden_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn sanitize_strips_inline_catalog_names_entries() {
    let dir = temp_dir("inline_names");
    let src = dir.join("inline.pdf");
    let out = dir.join("sanitized.pdf");

    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let content_id = doc.add_object(Stream::new(dictionary! {}, b"BT ET".to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page_id.into()] }.into(),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "Names" => dictionary! {
            "EmbeddedFiles" => dictionary! { "Names" => vec![] },
            "JavaScript" => dictionary! { "Names" => vec![] },
        },
    });
    doc.trailer.set("Root", catalog_id);
    doc.save(&src).unwrap();

    let report = sanitize_pdf_deep(&src, &out).unwrap();
    assert!(report.embedded_files_removed >= 1);
    assert!(report.javascript_removed >= 1);

    let clean = Document::load(&out).unwrap();
    let root = clean
        .get_dictionary(clean.trailer.get(b"Root").unwrap().as_reference().unwrap())
        .unwrap();
    if let Ok(Object::Dictionary(names)) = root.get(b"Names") {
        assert!(!names.has(b"EmbeddedFiles"));
        assert!(!names.has(b"JavaScript"));
    }

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn docx_parser_handles_crafted_levels_color_and_break_without_panicking() {
    let dir = temp_dir("docx_crafted");
    let docx_path = dir.join("crafted.docx");
    let out = dir.join("out.pdf");

    let file = std::fs::File::create(&docx_path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default();

    zip.start_file("[Content_Types].xml", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
</Types>"#,
    )
    .unwrap();

    zip.start_file("_rels/.rels", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
    )
    .unwrap();

    zip.start_file("word/styles.xml", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="paragraph" w:styleId="CraftedHeading">
    <w:name w:val="Crafted"/>
    <w:pPr><w:outlineLvl w:val="255"/></w:pPr>
  </w:style>
</w:styles>"#,
    )
    .unwrap();

    zip.start_file("word/numbering.xml", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="1">
    <w:lvl w:ilvl="255"><w:numFmt w:val="decimal"/><w:lvlText w:val="%256."/></w:lvl>
  </w:abstractNum>
  <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
</w:numbering>"#,
    )
    .unwrap();

    zip.start_file("word/document.xml", opts).unwrap();
    let doc_xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
  <w:body>\
    <w:p>\
      <w:pPr><w:pStyle w:val=\"CraftedHeading\"/><w:numPr><w:ilvl w:val=\"255\"/><w:numId w:val=\"1\"/></w:numPr></w:pPr>\
      <w:r><w:rPr><w:color w:val=\"ééé\"/></w:rPr><w:t>Hello</w:t><w:br/>\u{00E9}<w:t>World</w:t></w:r>\
    </w:p>\
  </w:body>\
</w:document>";
    zip.write_all(doc_xml.as_bytes()).unwrap();
    zip.finish().unwrap();

    let pages = docx_to_pdf(&docx_path, &out).unwrap();
    assert!(pages >= 1);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cyclic_named_destinations_terminate_cleanly() {
    let dir = temp_dir("cyclic_dest");
    let src = dir.join("cyclic.pdf");

    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
    });
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page_id.into()] }.into(),
    );
    let outline_id = doc.new_object_id();
    let item_id = doc.add_object(dictionary! {
        "Title" => Object::string_literal("Loop"),
        "Parent" => outline_id,
        "Dest" => Object::string_literal("loop_a"),
    });
    doc.objects.insert(
        outline_id,
        dictionary! { "Type" => "Outlines", "First" => item_id, "Last" => item_id, "Count" => 1 }
            .into(),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "Outlines" => outline_id,
        "Names" => dictionary! {
            "Dests" => dictionary! {
                "Names" => vec![
                    Object::string_literal("loop_a"),
                    dictionary! { "D" => Object::string_literal("loop_b") }.into(),
                    Object::string_literal("loop_b"),
                    dictionary! { "D" => Object::string_literal("loop_a") }.into(),
                ]
            }
        },
    });
    doc.trailer.set("Root", catalog_id);
    doc.save(&src).unwrap();

    let items = list_bookmarks(&src).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].page_number, None);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn inspect_signatures_rejects_unsigned_bytes_inside_byterange_gap() {
    let dir = temp_dir("gap_inject");
    let src = dir.join("src.pdf");
    let signed = dir.join("signed.pdf");
    let tampered = dir.join("tampered.pdf");

    create_sample_pdf(&src, 1).unwrap();
    let pfx = create_identity_pkcs12(
        &pdf_core::NewIdentity {
            common_name: "Gap Test".into(),
            years: 1,
            key_type: Some("rsa2048".into()),
            ..Default::default()
        },
        "test-password",
    )
    .unwrap();
    let identity = pdf_core::SigningIdentity::from_pkcs12(&pfx, "test-password").unwrap();
    sign_pdf_with_certificate(
        &src,
        &identity,
        &CertSignOptions {
            page: 1,
            time: Some(SigningTime::now(0)),
            ..Default::default()
        },
        &signed,
    )
    .unwrap();

    // Verify clean signed file passes.
    let ok = inspect_signatures(&signed).unwrap();
    assert_eq!(ok[0].integrity_status, "valid_digest");
    let br = ok[0].byte_range.unwrap();
    let gap_end = br[2] as usize;

    // Insert unsigned bytes right inside the /ByteRange gap and adjust only br[2],
    // keeping the signed byte ranges (and therefore the SHA-256 digest) identical.
    let original = std::fs::read(&signed).unwrap();
    let inject = b" %x\n";
    let mut modified = Vec::with_capacity(original.len() + inject.len());
    modified.extend_from_slice(&original[..gap_end]);
    modified.extend_from_slice(inject);
    modified.extend_from_slice(&original[gap_end..]);

    let br_key = b"/ByteRange";
    let br_pos = modified
        .windows(br_key.len())
        .rposition(|w| w == br_key)
        .expect("could not locate /ByteRange in signed PDF")
        + br_key.len();
    let open = modified[br_pos..]
        .iter()
        .position(|&b| b == b'[')
        .expect("opening [")
        + br_pos;
    let close = modified[open..]
        .iter()
        .position(|&b| b == b']')
        .expect("closing ]")
        + open;
    let slot_len = close + 1 - open;
    let new_br_val = br[2] + inject.len() as u64;
    let replacement = format!("[{} {} {} {}]", br[0], br[1], new_br_val, br[3]);
    assert!(
        replacement.len() <= slot_len,
        "replacement {replacement} longer than slot {slot_len}"
    );
    let mut buf = vec![b' '; slot_len];
    buf[..replacement.len()].copy_from_slice(replacement.as_bytes());
    modified[open..close + 1].copy_from_slice(&buf);

    std::fs::write(&tampered, &modified).unwrap();
    let res = inspect_signatures(&tampered).unwrap();
    assert_eq!(res.len(), 1);
    assert_eq!(
        res[0].integrity_status, "modified_after_signing",
        "detail: {}",
        res[0].integrity_detail
    );
    assert!(
        res[0].integrity_detail.contains("excluded by /ByteRange"),
        "expected gap check error, got: {}",
        res[0].integrity_detail
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn deeply_nested_ber_contents_does_not_stack_overflow() {
    let dir = temp_dir("deep_ber");
    let path = dir.join("deep.pdf");

    // 200 nested indefinite-length SEQUENCEs (exceeds MAX_DER_DEPTH = 64).
    let mut blob = Vec::new();
    for _ in 0..200 {
        blob.extend_from_slice(&[0x30, 0x80]);
    }
    for _ in 0..200 {
        blob.extend_from_slice(&[0x00, 0x00]);
    }
    let hex_blob: String = blob.iter().map(|b| format!("{b:02X}")).collect();
    let pdf = format!(
        "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Annots [4 0 R] >> endobj\n\
         4 0 obj << /Type /Annot /Subtype /Widget /FT /Sig /T (S1) /P 3 0 R /V 5 0 R /Rect [0 0 100 40] >> endobj\n\
         5 0 obj << /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /ByteRange [0 10 20 10] /Contents <{hex_blob}> >> endobj\n\
         trailer << /Root 1 0 R >>\n%%EOF\n"
    );
    std::fs::write(&path, pdf).unwrap();

    let res = inspect_signatures(&path).unwrap();
    assert_eq!(res.len(), 1);
    assert_ne!(res[0].integrity_status, "valid_digest");

    let _ = std::fs::remove_dir_all(dir);
}
