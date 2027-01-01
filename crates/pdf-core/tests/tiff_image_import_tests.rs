//! TIFF input regression coverage for the Images to PDF conversion path.

use image::{ColorType, ImageEncoder, codecs::tiff::TiffEncoder};
use lopdf::Document;
use pdf_core::images_to_pdf;
use std::path::PathBuf;

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paperbat_tiff_import_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_tiff(path: &std::path::Path) {
    let pixels = [
        240, 20, 20, 20, 20, 240,
        20, 220, 20, 240, 220, 20,
    ];
    let file = std::fs::File::create(path).unwrap();
    TiffEncoder::new(file)
        .encode(&pixels, 2, 2, ColorType::Rgb8.into())
        .unwrap();
}

#[test]
fn images_to_pdf_accepts_tif_and_tiff_extensions() {
    let dir = temp_dir();
    let tif = dir.join("one.tif");
    let tiff = dir.join("two.tiff");
    let output = dir.join("images.pdf");
    write_tiff(&tif);
    write_tiff(&tiff);

    let pages = images_to_pdf(&[tif, tiff], &output).unwrap();
    assert_eq!(pages, 2);

    let pdf = Document::load(&output).unwrap();
    assert_eq!(pdf.get_pages().len(), 2);

    let _ = std::fs::remove_dir_all(dir);
}
