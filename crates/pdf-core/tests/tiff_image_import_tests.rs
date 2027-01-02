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
    let pixels = [240, 20, 20, 20, 20, 240, 20, 220, 20, 240, 220, 20];
    let file = std::fs::File::create(path).unwrap();
    TiffEncoder::new(file)
        .write_image(&pixels, 2, 2, ColorType::Rgb8.into())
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

/// Build a valid uncompressed multi-page classic RGB TIFF (little-endian) with
/// distinct page dimensions so tests can confirm every frame lands on its own PDF page.
fn write_multipage_tiff(path: &std::path::Path, sizes: &[(u32, u32, [u8; 3])]) {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"II*\0");
    let first_ifd_pos = buf.len();
    buf.extend_from_slice(&0u32.to_le_bytes());

    let mut prev_next_pos = first_ifd_pos;
    for &(w, h, color) in sizes {
        let strip_off = buf.len() as u32;
        for _ in 0..(w * h) {
            buf.extend_from_slice(&color);
        }
        let strip_bytes = w * h * 3;
        let bps_off = buf.len() as u32;
        for _ in 0..3 {
            buf.extend_from_slice(&8u16.to_le_bytes());
        }
        let ifd_off = buf.len() as u32;
        buf[prev_next_pos..prev_next_pos + 4].copy_from_slice(&ifd_off.to_le_bytes());

        // 8 sorted TIFF tags: ImageWidth, ImageLength, BitsPerSample, Compression,
        // PhotometricInterpretation, StripOffsets, SamplesPerPixel, StripByteCounts.
        buf.extend_from_slice(&8u16.to_le_bytes());
        let push_entry = |b: &mut Vec<u8>, tag: u16, ty: u16, count: u32, val: u32| {
            b.extend_from_slice(&tag.to_le_bytes());
            b.extend_from_slice(&ty.to_le_bytes());
            b.extend_from_slice(&count.to_le_bytes());
            b.extend_from_slice(&val.to_le_bytes());
        };
        push_entry(&mut buf, 256, 4, 1, w);
        push_entry(&mut buf, 257, 4, 1, h);
        push_entry(&mut buf, 258, 3, 3, bps_off);
        push_entry(&mut buf, 259, 3, 1, 1); // None
        push_entry(&mut buf, 262, 3, 1, 2); // RGB
        push_entry(&mut buf, 273, 4, 1, strip_off);
        push_entry(&mut buf, 277, 3, 1, 3);
        push_entry(&mut buf, 279, 4, 1, strip_bytes);

        prev_next_pos = buf.len();
        buf.extend_from_slice(&0u32.to_le_bytes());
    }

    std::fs::write(path, buf).unwrap();
}

#[test]
fn images_to_pdf_splits_multipage_tiff_into_separate_pages() {
    let dir = std::env::temp_dir().join(format!("paperbat_multipage_tiff_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let multi = dir.join("scan.tiff");
    let output = dir.join("scan.pdf");
    write_multipage_tiff(
        &multi,
        &[
            (4, 2, [220, 30, 30]),
            (4, 4, [30, 200, 30]),
            (2, 4, [30, 30, 220]),
        ],
    );

    let pages = images_to_pdf(&[multi], &output).unwrap();
    assert_eq!(pages, 3);

    let meta = pdf_core::inspect_pdf(&output).unwrap();
    assert_eq!(meta.page_count, 3);
    assert!(meta.pages[0].height_pt < meta.pages[1].height_pt);
    assert!(meta.pages[1].height_pt < meta.pages[2].height_pt);

    let _ = std::fs::remove_dir_all(dir);
}
