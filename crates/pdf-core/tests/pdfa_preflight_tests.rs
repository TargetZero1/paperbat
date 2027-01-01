//! Pure-Rust PDF/A-1b/2b/3b validation and configurable print preflight profile tests.

use lopdf::{Document, Object, Stream, dictionary};
use pdf_core::{
    PdfALevel, PreflightProfile, create_sample_pdf, preflight_audit_with_profile, validate_pdfa,
};
use std::path::{Path, PathBuf};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paperbat_pdfa_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn synthetic_pdfa_doc(part: u8, with_smask: bool, with_embedded_file: bool) -> Document {
    let mut doc = Document::with_version("1.4");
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

    let mut xobjects = lopdf::Dictionary::new();
    let mut ops = b"BT /F1 12 Tf 40 700 Td (PDF/A Test) Tj ET".to_vec();
    if with_smask {
        let smask = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => 2,
                "Height" => 2,
                "ColorSpace" => "DeviceGray",
                "BitsPerComponent" => 8,
            },
            vec![255, 128, 128, 255],
        ));
        let img = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => 2,
                "Height" => 2,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8,
                "SMask" => smask,
            },
            vec![0; 12],
        ));
        xobjects.set("Im1", img);
        ops.extend_from_slice(b" q 20 0 0 20 40 640 cm /Im1 Do Q");
    }

    let content_id = doc.add_object(Stream::new(dictionary! {}, ops));
    let mut res = dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    };
    if !xobjects.is_empty() {
        res.set("XObject", xobjects);
    }

    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => res,
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Count" => 1,
            "Kids" => vec![page_id.into()],
        }
        .into(),
    );

    let xmp = format!(
        r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/">
      <pdfaid:part>{part}</pdfaid:part>
      <pdfaid:conformance>B</pdfaid:conformance>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>"#
    );
    let meta_id = doc.add_object(Stream::new(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        xmp.into_bytes(),
    ));

    let icc_id = doc.add_object(Stream::new(dictionary! { "N" => 3 }, b"icc".to_vec()));
    let oi = dictionary! {
        "Type" => "OutputIntent",
        "S" => "GTS_PDFA1",
        "OutputConditionIdentifier" => Object::string_literal("sRGB IEC61966-2.1"),
        "DestOutputProfile" => icc_id,
    };

    let mut catalog = dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "Metadata" => meta_id,
        "OutputIntents" => vec![Object::Dictionary(oi)],
    };
    if with_embedded_file {
        let ef_stream = doc.add_object(Stream::new(dictionary! {}, b"data".to_vec()));
        let ef_dict = dictionary! {
            "Type" => "Filespec",
            "F" => Object::string_literal("data.txt"),
            "EF" => dictionary! { "F" => ef_stream },
        };
        catalog.set(
            "Names",
            dictionary! {
                "EmbeddedFiles" => dictionary! {
                    "Names" => vec![Object::string_literal("data.txt"), Object::Dictionary(ef_dict)],
                },
            },
        );
    }

    let catalog_id = doc.add_object(catalog);
    doc.trailer.set("Root", catalog_id);
    doc
}

fn image_dpi_pdf(path: &Path) {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    // 180x180 px drawn across 72x72 pt => 180 DPI (passes Screen 72 & Standard 150, fails Print300)
    let img = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => 180,
            "Height" => 180,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
        },
        vec![128; 180 * 180 * 3],
    ));
    let content = doc.add_object(Stream::new(
        dictionary! {},
        b"q 72 0 0 72 50 500 cm /Im1 Do Q".to_vec(),
    ));
    let page = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! { "XObject" => dictionary! { "Im1" => img } },
        "Contents" => content,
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
fn plain_sample_pdf_fails_pdfa_1b() {
    let dir = temp_dir("plain");
    let pdf = dir.join("sample.pdf");
    create_sample_pdf(&pdf, 1).unwrap();

    let report = validate_pdfa(&pdf, PdfALevel::PdfA1b).unwrap();
    assert!(!report.compliant);
    let codes: Vec<&str> = report.errors.iter().map(|e| e.code.as_str()).collect();
    assert!(codes.contains(&"PDFA-FONT-001"), "got {codes:?}");
    assert!(codes.contains(&"PDFA-XMP-001"), "got {codes:?}");

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn synthetic_compliant_pdfa_1b_passes() {
    let dir = temp_dir("compliant");
    let pdf = dir.join("pdfa1b.pdf");
    synthetic_pdfa_doc(1, false, false).save(&pdf).unwrap();

    let report = validate_pdfa(&pdf, PdfALevel::PdfA1b).unwrap();
    assert!(
        report.compliant,
        "expected compliant, got errors: {:?}",
        report.errors
    );
    assert!(report.has_xmp_metadata);
    assert!(report.has_output_intent);
    assert_eq!(report.declared_part.as_deref(), Some("1"));
    assert_eq!(report.declared_conformance.as_deref(), Some("B"));

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn transparency_and_embedded_files_fail_1b_but_pass_3b() {
    let dir = temp_dir("trans_emb");
    let pdf1 = dir.join("one.pdf");
    let pdf3 = dir.join("three.pdf");
    synthetic_pdfa_doc(1, true, true).save(&pdf1).unwrap();
    synthetic_pdfa_doc(3, true, true).save(&pdf3).unwrap();

    let r1 = validate_pdfa(&pdf1, PdfALevel::PdfA1b).unwrap();
    let codes: Vec<&str> = r1.errors.iter().map(|e| e.code.as_str()).collect();
    assert!(codes.contains(&"PDFA-TRANS-001"), "got {codes:?}");
    assert!(codes.contains(&"PDFA-EMB-001"), "got {codes:?}");

    let r3 = validate_pdfa(&pdf3, PdfALevel::PdfA3b).unwrap();
    assert!(
        r3.compliant,
        "expected PDF/A-3b compliant, got errors: {:?}",
        r3.errors
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn preflight_profiles_apply_distinct_dpi_thresholds() {
    let dir = temp_dir("dpi");
    let pdf = dir.join("img180.pdf");
    image_dpi_pdf(&pdf);

    let screen = preflight_audit_with_profile(&pdf, PreflightProfile::Screen).unwrap();
    let standard = preflight_audit_with_profile(&pdf, PreflightProfile::Standard).unwrap();
    let print300 = preflight_audit_with_profile(&pdf, PreflightProfile::Print300Dpi).unwrap();

    assert!(screen.low_res_images.is_empty());
    assert!(standard.low_res_images.is_empty());
    assert_eq!(print300.low_res_images.len(), 1);
    assert!(print300.issues.iter().any(|i| i.contains("300 DPI")));

    let _ = std::fs::remove_dir_all(dir);
}
