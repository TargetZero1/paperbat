//! Tests for the pure-Rust `ocrs` offline OCR backend and options.
//!
//! End-to-end recognition tests require the external model files (`text-detection.onnx` and
//! `text-recognition.onnx`) and are ignored by default:
//!
//! ```sh
//! PAPERBAT_OCR_MODELS=/path/to/ocr-models \
//!   cargo test --release -p pdf-core --features ocr --test ocr_tests -- --ignored
//! ```
#![cfg(feature = "ocr")]

use pdf_core::{
    DETECTION_MODEL_FILE, OcrRunOptions, OcrsEngine, create_sample_pdf, extract_text,
    ocr_pdf_with_options, protect_pdf,
};
use std::path::{Path, PathBuf};

fn temp_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paperbat-ocr-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir.join(name)
}

#[test]
fn missing_ocrs_models_report_model_filename() {
    let empty = temp_path("empty-models");
    std::fs::create_dir_all(&empty).expect("create empty models dir");
    let err = OcrsEngine::load(&empty).err().expect("missing models error");
    assert!(
        err.to_string().contains(DETECTION_MODEL_FILE),
        "unexpected error: {err}"
    );
}

#[test]
fn encrypted_pdf_is_rejected_before_ocr() {
    let plain = temp_path("plain.pdf");
    let enc = temp_path("encrypted.pdf");
    let out = temp_path("encrypted-out.pdf");
    create_sample_pdf(&plain, 1).expect("sample");
    protect_pdf(&plain, "secret123", None, &enc).expect("protect");

    let err = ocr_pdf_with_options(
        &enc,
        Some(&out),
        &OcrRunOptions {
            pages: None,
            lang: "eng",
            dpi: 150,
            engine: "auto",
            force: true,
            models_dir: None,
        },
    )
    .expect_err("encrypted pdf should fail");
    let msg = err.to_string().to_lowercase();
    assert!(
        msg.contains("password") || msg.contains("encrypted"),
        "unexpected error: {err}"
    );
}

#[test]
fn skips_existing_text_page_when_force_is_false() {
    let sample = temp_path("already-text.pdf");
    let out = temp_path("already-text-out.pdf");
    create_sample_pdf(&sample, 1).expect("sample");
    assert!(!extract_text(&sample, None).unwrap_or_default().trim().is_empty());

    let res = ocr_pdf_with_options(
        &sample,
        Some(&out),
        &OcrRunOptions {
            pages: None,
            lang: "eng",
            dpi: 150,
            engine: "auto",
            force: false,
            models_dir: None,
        },
    )
    .expect("skip should succeed");
    assert_eq!(res.pages_processed, 1);
    assert_eq!(res.total_words, 0);
    assert!(out.is_file());
}

#[test]
#[ignore = "needs PAPERBAT_OCR_MODELS pointing to text-detection.onnx and text-recognition.onnx"]
fn ocrs_recognizes_scanned_sample_page() {
    let model_dir = std::env::var_os("PAPERBAT_OCR_MODELS").expect("set PAPERBAT_OCR_MODELS");
    let sample = temp_path("ocrs-source.pdf");
    let scan_png = temp_path("ocrs-scan.png");
    let scan_pdf = temp_path("ocrs-scan.pdf");
    let out_pdf = temp_path("ocrs-out.pdf");
    create_sample_pdf(&sample, 1).expect("sample");
    let rendered = pdf_core::render_page_png(&sample, 1, 200.0 / 72.0).expect("render");
    std::fs::write(&scan_png, &rendered.png_bytes).expect("write png");
    pdf_core::images_to_pdf(&[scan_png], &scan_pdf).expect("image pdf");

    let res = ocr_pdf_with_options(
        &scan_pdf,
        Some(&out_pdf),
        &OcrRunOptions {
            pages: None,
            lang: "eng",
            dpi: 200,
            engine: "ocrs",
            force: true,
            models_dir: Some(Path::new(&model_dir)),
        },
    )
    .expect("ocrs run");
    assert_eq!(res.engine_used, "ocrs");
    assert!(res.total_words > 0);
}
