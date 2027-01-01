//! Lossless 90-degree rotation of embedded image drawing operations (`Do`) in place.

use image::{ImageFormat, Rgba, RgbaImage};
use lopdf::{Document, Stream, dictionary};
use pdf_core::{
    NormalizedRect, PdfError, insert_image_on_page, inspect_page_elements, render_page_png,
    rotate_pdf_image,
};
use std::path::{Path, PathBuf};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paperbat_rotimg_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn blank_pdf(path: &Path, w: f32, h: f32) {
    let mut doc = Document::with_version("1.7");
    let content = doc.add_object(Stream::new(dictionary! {}, Vec::new()));
    let pages = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), w.into(), h.into()],
        "Resources" => dictionary! {},
    });
    doc.objects.insert(
        pages,
        dictionary! {
            "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()],
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

/// 40x20 image with left half solid red and right half solid blue so rotation is unambiguous.
fn red_blue_png(path: &Path) {
    let mut img = RgbaImage::new(40, 20);
    for y in 0..20 {
        for x in 0..40 {
            let px = if x < 20 {
                Rgba([240, 20, 20, 255])
            } else {
                Rgba([20, 20, 240, 255])
            };
            img.put_pixel(x, y, px);
        }
    }
    img.save_with_format(path, ImageFormat::Png).unwrap();
}

fn render(path: &Path) -> RgbaImage {
    let png = render_page_png(path, 1, 1.0).unwrap().png_bytes;
    image::load_from_memory_with_format(&png, ImageFormat::Png)
        .unwrap()
        .to_rgba8()
}

fn avg_rgb_in_norm_box(img: &RgbaImage, x0: f32, y0: f32, x1: f32, y1: f32) -> (f32, f32, f32) {
    let w = img.width() as f32;
    let h = img.height() as f32;
    let (mut sr, mut sg, mut sb, mut n) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for py in (y0 * h) as u32..(y1 * h) as u32 {
        for px in (x0 * w) as u32..(x1 * w) as u32 {
            let p = img
                .get_pixel(px.min(img.width() - 1), py.min(img.height() - 1))
                .0;
            sr += p[0] as f32;
            sg += p[1] as f32;
            sb += p[2] as f32;
            n += 1.0;
        }
    }
    (sr / n.max(1.0), sg / n.max(1.0), sb / n.max(1.0))
}

#[test]
fn rotate_pdf_image_swaps_aspect_and_moves_pixels_losslessly() {
    let dir = temp_dir("cw90");
    let base = dir.join("base.pdf");
    let img_path = dir.join("rb.png");
    let placed = dir.join("placed.pdf");
    let rot90 = dir.join("rot90.pdf");
    let rot180 = dir.join("rot180.pdf");
    let rot360 = dir.join("rot360.pdf");

    blank_pdf(&base, 400.0, 400.0);
    red_blue_png(&img_path);
    let rect = NormalizedRect {
        x: 0.25,
        y: 0.375,
        width: 0.5,
        height: 0.25,
    };
    insert_image_on_page(&base, 1, &img_path, rect, &placed).unwrap();

    let before = inspect_page_elements(&placed, 1).unwrap();
    assert_eq!(before.image_blocks.len(), 1);
    let b0 = &before.image_blocks[0];
    assert!((b0.width - 0.5).abs() < 0.02);
    assert!((b0.height - 0.25).abs() < 0.02);

    // 90 deg clockwise turns left-red/right-blue into top-red/bottom-blue and swaps w/h.
    rotate_pdf_image(&placed, 1, b0.op_index, 90, &rot90).unwrap();
    let after90 = inspect_page_elements(&rot90, 1).unwrap();
    assert_eq!(after90.image_blocks.len(), 1);
    let b1 = &after90.image_blocks[0];
    assert!((b1.width - 0.25).abs() < 0.02, "width={}", b1.width);
    assert!((b1.height - 0.5).abs() < 0.02, "height={}", b1.height);
    let r90 = render(&rot90);
    let top = avg_rgb_in_norm_box(&r90, 0.45, 0.30, 0.55, 0.40);
    let bot = avg_rgb_in_norm_box(&r90, 0.45, 0.60, 0.55, 0.70);
    assert!(
        top.0 > 180.0 && top.2 < 60.0,
        "expected top red, got {top:?}"
    );
    assert!(
        bot.2 > 180.0 && bot.0 < 60.0,
        "expected bottom blue, got {bot:?}"
    );

    // Another +90 deg CW (180 total) puts red on the right and blue on the left.
    rotate_pdf_image(&rot90, 1, b1.op_index, 90, &rot180).unwrap();
    let after180 = inspect_page_elements(&rot180, 1).unwrap();
    let b2 = &after180.image_blocks[0];
    let r180 = render(&rot180);
    let left = avg_rgb_in_norm_box(&r180, 0.30, 0.45, 0.40, 0.55);
    let right = avg_rgb_in_norm_box(&r180, 0.60, 0.45, 0.70, 0.55);
    assert!(
        left.2 > 180.0 && left.0 < 60.0,
        "expected left blue, got {left:?}"
    );
    assert!(
        right.0 > 180.0 && right.2 < 60.0,
        "expected right red, got {right:?}"
    );

    // Rotating 180 deg back restores the original left-red / right-blue orientation.
    rotate_pdf_image(&rot180, 1, b2.op_index, 180, &rot360).unwrap();
    let r360 = render(&rot360);
    let left = avg_rgb_in_norm_box(&r360, 0.30, 0.45, 0.40, 0.55);
    let right = avg_rgb_in_norm_box(&r360, 0.60, 0.45, 0.70, 0.55);
    assert!(
        left.0 > 180.0 && left.2 < 60.0,
        "expected left red, got {left:?}"
    );
    assert!(
        right.2 > 180.0 && right.0 < 60.0,
        "expected right blue, got {right:?}"
    );
}

#[test]
fn rotate_pdf_image_validates_angle_page_and_operator() {
    let dir = temp_dir("errors");
    let base = dir.join("base.pdf");
    let out = dir.join("out.pdf");
    blank_pdf(&base, 200.0, 200.0);

    let err = rotate_pdf_image(&base, 1, 0, 45, &out).unwrap_err();
    assert!(matches!(err, PdfError::InvalidInput(_)), "{err}");
    let err = rotate_pdf_image(&base, 5, 0, 90, &out).unwrap_err();
    assert!(
        matches!(err, PdfError::PageOutOfRange { page: 5, total: 1 }),
        "{err}"
    );
    let err = rotate_pdf_image(&base, 1, 0, 90, &out).unwrap_err();
    assert!(matches!(err, PdfError::InvalidInput(_)), "{err}");
    assert!(!out.exists());
}
