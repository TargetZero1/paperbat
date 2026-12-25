//! End-to-end OCR tests. They need the recognition models, so they are ignored by default:
//!
//! ```sh
//! PAPERBAT_OCR_MODELS=/path/to/ocr-models \
//!   cargo test --release -p pdf-core --features ocr --test ocr_tests -- --ignored
//! ```
#![cfg(feature = "ocr")]

use pdf_core::{
    OcrEngine, OcrOptions, OcrOutcome, TemplateKind, create_sample_pdf, create_template_pdf,
    extract_text, images_to_pdf, inspect_page_elements, merge_pdfs, ocr_pdf, render_page_png,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

fn temp_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paperbat-ocr-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir.join(name)
}

fn engine() -> OcrEngine {
    let dir = std::env::var_os("PAPERBAT_OCR_MODELS").expect("set PAPERBAT_OCR_MODELS");
    OcrEngine::load(Path::new(&dir)).expect("load models")
}

/// Image-only copy of page 1 of `source`, turned clockwise by `degrees` like a crooked scan.
fn scan_of(source: &Path, degrees: f32, name: &str) -> PathBuf {
    let png = render_page_png(source, 1, 200.0 / 72.0)
        .expect("render")
        .png_bytes;
    let page = image::load_from_memory(&png).expect("decode").into_rgb8();
    let (w, h) = page.dimensions();
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let turned = image::RgbImage::from_fn(w, h, |x, y| {
        let (dx, dy) = (x as f32 - cx, y as f32 - cy);
        let (sx, sy) = (cx + dx * cos + dy * sin, cy - dx * sin + dy * cos);
        if sx < 0.0 || sy < 0.0 || sx >= w as f32 || sy >= h as f32 {
            return image::Rgb([255; 3]);
        }
        *page.get_pixel(sx as u32, sy as u32)
    });
    let image_path = temp_path(&format!("{name}.png"));
    turned.save(&image_path).expect("save scan");
    let pdf = temp_path(&format!("{name}.pdf"));
    images_to_pdf(&[image_path], &pdf).expect("scan pdf");
    pdf
}

fn words(path: &Path) -> HashSet<String> {
    extract_text(path, None)
        .expect("extract")
        .split_whitespace()
        .map(alphanumeric)
        .filter(|w| !w.is_empty())
        .collect()
}

/// Letters and digits only: tiny marks such as a lone dash are easily missed.
fn alphanumeric(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Share of the words of `source` that were found in `recognized`.
fn recall(source: &Path, recognized: &Path) -> f32 {
    let (expected, found) = (words(source), words(recognized));
    expected.intersection(&found).count() as f32 / expected.len() as f32
}

#[test]
#[ignore = "needs OCR models"]
fn scanned_pages_become_searchable_in_place() {
    let engine = engine();
    let source = temp_path("source.pdf");
    create_template_pdf(TemplateKind::CoverLetter, &source).expect("letter");

    for (degrees, name) in [(0.0, "straight"), (1.5, "crooked"), (-1.5, "crooked-left")] {
        let scan = scan_of(&source, degrees, name);
        assert!(words(&scan).is_empty(), "a scan has no text");
        let output = temp_path(&format!("{name}-ocr.pdf"));
        let report = ocr_pdf(&scan, &engine, &OcrOptions::default(), &output, |_| {}).expect("ocr");
        assert!(matches!(report[0].outcome, OcrOutcome::Recognized { words } if words > 50));

        let recall = recall(&source, &output);
        println!("{name}: {:.0}% of words found", recall * 100.0);
        assert!(
            recall >= 0.8,
            "{name}: {}",
            extract_text(&output, None).unwrap()
        );

        let before = render_page_png(&scan, 1, 1.0).unwrap().png_bytes;
        let after = render_page_png(&output, 1, 1.0).unwrap().png_bytes;
        assert_eq!(before, after, "the page must look the same");
    }

    // On the straight scan, every line must sit where it is in the original.
    let original = inspect_page_elements(&source, 1).expect("source blocks");
    let layer = inspect_page_elements(&temp_path("straight-ocr.pdf"), 1).expect("ocr blocks");
    let mut compared = 0;
    for block in &original.text_blocks {
        let Some(ocr) = layer
            .text_blocks
            .iter()
            .filter(|b| alphanumeric(&b.text) == alphanumeric(&block.text))
            .min_by(|a, b| (a.y - block.y).abs().total_cmp(&(b.y - block.y).abs()))
        else {
            continue;
        };
        println!(
            "{:?}: x {:.3}/{:.3} y {:.3}/{:.3} w {:.3}/{:.3}",
            block.text, block.x, ocr.x, block.y, ocr.y, block.width, ocr.width
        );
        assert!((block.x - ocr.x).abs() < 0.02, "x of {:?}", block.text);
        assert!((block.y - ocr.y).abs() < 0.02, "y of {:?}", block.text);
        let end = |b: &pdf_core::EditableTextBlock| b.x + b.width;
        assert!(
            (end(block) - end(ocr)).abs() < 0.03,
            "end of {:?}",
            block.text
        );
        compared += 1;
    }
    assert!(compared >= 5, "only {compared} lines could be compared");
}

#[test]
#[ignore = "needs OCR models"]
fn pages_with_text_and_blank_pages_are_reported() {
    let engine = engine();
    let source = temp_path("mixed-source.pdf");
    create_sample_pdf(&source, 1).expect("sample");
    let scan = scan_of(&source, 0.0, "mixed-scan");
    let blank_image = temp_path("blank.png");
    image::RgbImage::from_pixel(600, 800, image::Rgb([255; 3]))
        .save(&blank_image)
        .expect("save blank");
    let blank = temp_path("blank.pdf");
    images_to_pdf(&[blank_image], &blank).expect("blank pdf");
    let mixed = temp_path("mixed.pdf");
    merge_pdfs(&[source, scan, blank], &mixed).expect("merge");

    let output = temp_path("mixed-ocr.pdf");
    let mut seen = Vec::new();
    let report = ocr_pdf(&mixed, &engine, &OcrOptions::default(), &output, |p| {
        seen.push(p.page_number);
    })
    .expect("ocr");
    assert_eq!(seen, [1, 2, 3]);
    assert_eq!(report[0].outcome, OcrOutcome::AlreadyHasText);
    assert!(matches!(report[1].outcome, OcrOutcome::Recognized { .. }));
    assert_eq!(report[2].outcome, OcrOutcome::NoTextFound);

    // A second run finds nothing left to do.
    let again = temp_path("mixed-ocr-again.pdf");
    let report = ocr_pdf(&output, &engine, &OcrOptions::default(), &again, |_| {}).expect("again");
    assert_eq!(report[1].outcome, OcrOutcome::AlreadyHasText);

    let bad = OcrOptions {
        pages: Some(vec![9]),
        force: false,
    };
    assert!(ocr_pdf(&mixed, &engine, &bad, &again, |_| {}).is_err());
}
