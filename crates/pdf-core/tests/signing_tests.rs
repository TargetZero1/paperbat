use image::{GenericImageView, Rgb, RgbImage, Rgba, RgbaImage};
use lopdf::{Document, Object, dictionary};
use pdf_core::{
    CertSignOptions, NewIdentity, NormalizedRect, PdfError, RgbColor, SignatureExtractOptions,
    SigningIdentity, SigningTime, create_identity_pkcs12, create_sample_pdf,
    extract_signature_image, inspect_signatures, render_page_png, rotate_pages,
    sign_pdf_with_certificate,
};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const PASSWORD: &str = "test-password";

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paperbat_sign_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn identity(name: &str, key_type: &str) -> SigningIdentity {
    let details = NewIdentity {
        common_name: name.into(),
        organization: Some("Công ty ABC".into()),
        country: Some("vn".into()),
        years: 2,
        key_type: Some(key_type.into()),
        ..Default::default()
    };
    let p12 = create_identity_pkcs12(&details, PASSWORD).unwrap();
    SigningIdentity::from_pkcs12(&p12, PASSWORD).unwrap()
}

fn visible(page: u32) -> CertSignOptions {
    CertSignOptions {
        page,
        rect: Some(NormalizedRect {
            x: 0.1,
            y: 0.6,
            width: 0.5,
            height: 0.12,
        }),
        reason: Some("Phê duyệt".into()),
        show_details: true,
        time: Some(SigningTime::now(420)),
        ..Default::default()
    }
}

fn statuses(pdf: &Path) -> Vec<String> {
    inspect_signatures(pdf)
        .unwrap()
        .into_iter()
        .map(|s| s.integrity_status)
        .collect()
}

/// Share of clearly non-white pixels inside a normalized box of the rendered page.
fn ink_in_box(pdf: &Path, page: u32, r: &NormalizedRect) -> f32 {
    let png = render_page_png(pdf, page, 1.0).unwrap();
    let img = image::load_from_memory(&png.png_bytes).unwrap().to_rgb8();
    let (w, h) = (img.width() as f32, img.height() as f32);
    let view = img.view(
        (r.x * w) as u32,
        (r.y * h) as u32,
        (r.width * w) as u32,
        (r.height * h) as u32,
    );
    let dark = view.pixels().filter(|(_, _, p)| p[1] < 160).count();
    dark as f32 / (view.width() * view.height()) as f32
}

#[test]
fn signs_with_rsa_and_ecdsa_and_draws_the_box() {
    let dir = temp_dir("basic");
    let input = dir.join("in.pdf");
    create_sample_pdf(&input, 2).unwrap();
    for key_type in ["rsa2048", "p256"] {
        let out = dir.join(format!("{key_type}.pdf"));
        let options = visible(2);
        let field = sign_pdf_with_certificate(
            &input,
            &identity("Nguyễn Văn Ánh", key_type),
            &options,
            &out,
        )
        .unwrap();
        // The signed bytes are the untouched original plus an update.
        let (before, after) = (std::fs::read(&input).unwrap(), std::fs::read(&out).unwrap());
        assert!(after.starts_with(&before));

        let found = inspect_signatures(&out).unwrap();
        assert_eq!(found.len(), 1);
        let sig = &found[0];
        assert_eq!(sig.field_name, field);
        assert_eq!(
            sig.integrity_status, "valid_digest",
            "{}",
            sig.integrity_detail
        );
        assert_eq!(sig.signature_verified, Some(true));
        assert!(sig.covers_whole_document);
        assert_eq!(sig.page, Some(2));
        assert_eq!(sig.reason.as_deref(), Some("Phê duyệt"));
        assert!(
            sig.certificate
                .as_ref()
                .unwrap()
                .subject
                .contains("Nguyễn Văn Ánh"),
            "{:?}",
            sig.certificate
        );
        assert!(ink_in_box(&out, 2, options.rect.as_ref().unwrap()) > 0.01);
        assert!(ink_in_box(&input, 2, options.rect.as_ref().unwrap()) < 0.001);
    }
}

#[test]
fn a_second_signature_keeps_the_first_one_intact() {
    let dir = temp_dir("second");
    let (a, b, c) = (dir.join("a.pdf"), dir.join("b.pdf"), dir.join("c.pdf"));
    create_sample_pdf(&a, 1).unwrap();
    sign_pdf_with_certificate(&a, &identity("First", "p256"), &visible(1), &b).unwrap();
    let invisible = CertSignOptions {
        rect: None,
        ..visible(1)
    };
    sign_pdf_with_certificate(&b, &identity("Second", "p256"), &invisible, &c).unwrap();
    assert_eq!(statuses(&c), ["valid_revision", "valid_digest"]);
    assert!(
        inspect_signatures(&c)
            .unwrap()
            .iter()
            .all(|s| s.signature_verified == Some(true))
    );
}

#[test]
fn tampering_is_detected() {
    let dir = temp_dir("tamper");
    let (a, b) = (dir.join("a.pdf"), dir.join("b.pdf"));
    create_sample_pdf(&a, 1).unwrap();
    sign_pdf_with_certificate(&a, &identity("Signer", "p256"), &visible(1), &b).unwrap();
    let mut bytes = std::fs::read(&b).unwrap();
    let at = bytes.windows(9).position(|w| w == b"/MediaBox").unwrap();
    let digit = at + bytes[at..].iter().position(u8::is_ascii_digit).unwrap();
    bytes[digit] = if bytes[digit] == b'1' { b'2' } else { b'1' };
    std::fs::write(&b, &bytes).unwrap();
    assert_eq!(statuses(&b), ["modified_after_signing"]);

    // Bytes appended without a new signature are not covered by the old one.
    let c = dir.join("c.pdf");
    sign_pdf_with_certificate(&a, &identity("Signer", "p256"), &visible(1), &c).unwrap();
    let mut bytes = std::fs::read(&c).unwrap();
    bytes.extend_from_slice(b"\n% appended\n");
    std::fs::write(&c, &bytes).unwrap();
    let sig = &inspect_signatures(&c).unwrap()[0];
    assert!(!sig.covers_whole_document);
    assert!(!sig.integrity_status.starts_with("valid"), "{sig:?}");
}

#[test]
fn a_locked_document_refuses_more_signatures() {
    let dir = temp_dir("lock");
    let (a, b, c) = (dir.join("a.pdf"), dir.join("b.pdf"), dir.join("c.pdf"));
    create_sample_pdf(&a, 1).unwrap();
    let id = identity("Signer", "p256");
    let lock = CertSignOptions {
        lock_document: true,
        ..visible(1)
    };
    sign_pdf_with_certificate(&a, &id, &lock, &b).unwrap();
    assert_eq!(statuses(&b), ["valid_digest"]);
    assert!(sign_pdf_with_certificate(&b, &id, &visible(1), &c).is_err());
    assert!(!c.exists());

    sign_pdf_with_certificate(&a, &id, &visible(1), &c).unwrap();
    assert!(sign_pdf_with_certificate(&c, &id, &lock, &dir.join("d.pdf")).is_err());
}

#[test]
fn fills_an_existing_empty_signature_field() {
    let dir = temp_dir("field");
    let (a, b) = (dir.join("a.pdf"), dir.join("b.pdf"));
    create_sample_pdf(&a, 1).unwrap();
    let mut doc = Document::load(&a).unwrap();
    let page = doc.get_pages()[&1];
    let widget = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig", "F" => 4,
        "T" => Object::string_literal("Approval"), "P" => page,
        "Rect" => vec![60.into(), 200.into(), 300.into(), 280.into()],
    });
    doc.get_object_mut(page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Annots", vec![widget.into()]);
    // AcroForm stored directly in the catalog, as many producers do.
    doc.catalog_mut()
        .unwrap()
        .set("AcroForm", dictionary! { "Fields" => vec![widget.into()] });
    doc.save(&a).unwrap();

    let options = CertSignOptions {
        field_name: Some("Approval".into()),
        ..visible(1)
    };
    let id = identity("Signer", "p256");
    assert_eq!(
        sign_pdf_with_certificate(&a, &id, &options, &b).unwrap(),
        "Approval"
    );
    let found = inspect_signatures(&b).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].integrity_status, "valid_digest");
    let again = sign_pdf_with_certificate(&b, &id, &options, &dir.join("c.pdf"));
    assert!(again.unwrap_err().to_string().contains("already signed"));
}

#[test]
fn signs_rotated_pages_and_compressed_object_streams() {
    let dir = temp_dir("variants");
    let id = identity("Signer", "p256");
    let sample = dir.join("a.pdf");
    create_sample_pdf(&sample, 1).unwrap();
    for degrees in [90, 180, 270] {
        let (rotated, out) = (
            dir.join(format!("r{degrees}.pdf")),
            dir.join(format!("s{degrees}.pdf")),
        );
        rotate_pages(&sample, Some(&[1]), degrees, &rotated).unwrap();
        let options = visible(1);
        sign_pdf_with_certificate(&rotated, &id, &options, &out).unwrap();
        assert_eq!(statuses(&out), ["valid_digest"]);
        let rect = options.rect.as_ref().unwrap();
        assert!(
            ink_in_box(&out, 1, rect) - ink_in_box(&rotated, 1, rect) > 0.01,
            "{degrees}"
        );
    }

    let (modern, out) = (dir.join("modern.pdf"), dir.join("modern_signed.pdf"));
    let mut doc = Document::load(&sample).unwrap();
    let mut bytes = Vec::new();
    doc.save_modern(&mut bytes).unwrap();
    std::fs::write(&modern, &bytes).unwrap();
    sign_pdf_with_certificate(&modern, &id, &visible(1), &out).unwrap();
    assert_eq!(statuses(&out), ["valid_digest"]);
}

#[test]
fn digital_id_errors_are_specific() {
    let details = NewIdentity {
        common_name: "Signer".into(),
        years: 1,
        key_type: Some("p256".into()),
        ..Default::default()
    };
    assert!(create_identity_pkcs12(&details, "123").is_err());
    let p12 = create_identity_pkcs12(&details, PASSWORD).unwrap();
    assert!(matches!(
        SigningIdentity::from_pkcs12(&p12, "wrong"),
        Err(PdfError::WrongIdPassword)
    ));
    assert!(SigningIdentity::from_pkcs12(b"not a p12", PASSWORD).is_err());
    let info = SigningIdentity::from_pkcs12(&p12, PASSWORD)
        .unwrap()
        .info()
        .unwrap();
    assert_eq!(info.common_name, "Signer");
    assert_eq!(info.validity, "valid");
    assert!(info.certificate.self_signed);
}

fn encode(img: impl Into<image::DynamicImage>) -> Vec<u8> {
    let mut out = Vec::new();
    img.into()
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

/// Blue zigzag on unevenly lit, slightly noisy paper with a dark table along the left edge.
fn photo() -> RgbImage {
    let mut seed = 7u32;
    RgbImage::from_fn(900, 600, |x, y| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let noise = (seed >> 28) as f32 - 8.0;
        let light = 235.0 - 110.0 * x as f32 / 900.0;
        let wave = (x as i32 % 120 - 60).abs() + 270;
        let on_line = (200..700).contains(&x) && (y as i32 - wave).abs() < 5;
        let rgb = match (x < 60, on_line) {
            (true, _) => [50.0, 35.0, 25.0],
            (_, true) => [light * 0.12, light * 0.2, light * 0.6],
            _ => [light, light * 0.97, light * 0.9],
        };
        Rgb(rgb.map(|v| (v + noise).clamp(0.0, 255.0) as u8))
    })
}

#[test]
fn lifts_ink_off_unevenly_lit_paper() {
    let cut = extract_signature_image(&encode(photo()), &Default::default()).unwrap();
    let img = image::load_from_memory(&cut.png_bytes).unwrap().to_rgba8();
    assert_eq!((img.width(), img.height()), (cut.width, cut.height));
    // Trimmed to the 500 x 70 zigzag: the table and the shading are gone.
    assert!((490..540).contains(&cut.width), "{}", cut.width);
    assert!((60..100).contains(&cut.height), "{}", cut.height);
    let solid: Vec<_> = img.pixels().filter(|p| p[3] > 200).collect();
    let clear = img.pixels().filter(|p| p[3] == 0).count();
    assert!(solid.len() > 3000 && clear * 2 > (img.width() * img.height()) as usize);
    // Natural ink colour survives.
    assert!(solid.iter().filter(|p| p[2] > p[0] && p[2] > p[1]).count() * 10 > solid.len() * 9);

    let red = SignatureExtractOptions {
        ink: Some(RgbColor {
            r: 1.0,
            g: 0.0,
            b: 0.0,
        }),
        ..Default::default()
    };
    let cut = extract_signature_image(&encode(photo()), &red).unwrap();
    let img = image::load_from_memory(&cut.png_bytes).unwrap().to_rgba8();
    assert!(img.pixels().all(|p| p[3] == 0 || p.0[..3] == [255, 0, 0]));
}

#[test]
fn blank_paper_is_rejected_and_transparent_images_are_only_trimmed() {
    let blank = RgbImage::from_pixel(300, 200, Rgb([230, 228, 220]));
    assert!(extract_signature_image(&encode(blank.clone()), &Default::default()).is_err());
    let keep = SignatureExtractOptions {
        keep_background: true,
        ..Default::default()
    };
    let kept = extract_signature_image(&encode(blank), &keep).unwrap();
    assert_eq!((kept.width, kept.height), (300, 200));

    let mut clear = RgbaImage::new(400, 300);
    for x in 100..200 {
        for y in 140..150 {
            clear.put_pixel(x, y, Rgba([10, 20, 30, 255]));
        }
    }
    let cut = extract_signature_image(&encode(clear), &Default::default()).unwrap();
    assert_eq!((cut.width, cut.height), (108, 18));
}
