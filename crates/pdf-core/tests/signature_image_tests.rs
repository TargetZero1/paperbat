use image::{Rgb, RgbImage, Rgba, RgbaImage};
use pdf_core::{RgbColor, SignatureExtractOptions, extract_signature_image};
use std::io::Cursor;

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
