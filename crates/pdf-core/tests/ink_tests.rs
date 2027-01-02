//! Handwriting as standard `/Ink` annotations: placement, pressure, erasing and foreign ink.

use image::ImageFormat;
use lopdf::{Dictionary, Document, Object, Stream, dictionary};
use pdf_core::{
    InkPoint, InkStroke, InkStrokeRef, RgbColor, edit_ink, ink_width, list_annotations,
    list_ink_strokes, render_page_png, resize_pages,
};
use std::path::{Path, PathBuf};

const RED: RgbColor = RgbColor {
    r: 1.0,
    g: 0.0,
    b: 0.0,
};
const BLUE: RgbColor = RgbColor {
    r: 0.0,
    g: 0.0,
    b: 1.0,
};

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pb_ink_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Blank 300 x 200 pages that share their attributes through the parent node.
fn blank_pdf(path: &Path, page_count: usize, extra: Dictionary) {
    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    let kids: Vec<Object> = (0..page_count)
        .map(|_| {
            let content = doc.add_object(Stream::new(dictionary! {}, Vec::new()));
            doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages, "Contents" => content,
            })
            .into()
        })
        .collect();
    let mut node = dictionary! {
        "Type" => "Pages", "Count" => page_count as i64, "Kids" => kids,
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
    };
    node.extend(&extra);
    doc.objects.insert(pages, node.into());
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

fn line(page: u32, y: f32, width: f32, color: RgbColor, pressure: f32) -> InkStroke {
    InkStroke {
        page,
        points: [0.2, 0.25, 0.3, 0.35, 0.4]
            .map(|x| InkPoint { x, y, pressure })
            .to_vec(),
        width,
        color,
    }
}

fn render(path: &Path, page: u32) -> image::RgbaImage {
    let png = render_page_png(path, page, 2.0).unwrap().png_bytes;
    image::load_from_memory_with_format(&png, ImageFormat::Png)
        .unwrap()
        .to_rgba8()
}

fn is_color(img: &image::RgbaImage, x: f32, y: f32, color: RgbColor) -> bool {
    let p = img
        .get_pixel(
            (x * (img.width() - 1) as f32) as u32,
            (y * (img.height() - 1) as f32) as u32,
        )
        .0;
    [color.r, color.g, color.b]
        .iter()
        .zip(p)
        .all(|(want, got)| if *want > 0.5 { got > 200 } else { got < 80 })
}

/// Height of the colored band at 30 % of the page width, in pixels.
fn thickness(img: &image::RgbaImage) -> usize {
    let x = (0.3 * img.width() as f32) as u32;
    (0..img.height())
        .filter(|y| img.get_pixel(x, *y).0[1] < 128)
        .count()
}

#[test]
fn ink_lands_where_it_was_drawn_on_rotated_and_cropped_pages() {
    for rotate in [0, 90, 180, 270] {
        let d = dir(&format!("rot{rotate}"));
        let (input, out) = (d.join("in.pdf"), d.join("out.pdf"));
        let crop = vec![100.into(), 60.into(), 280.into(), 180.into()];
        blank_pdf(
            &input,
            1,
            dictionary! { "Rotate" => rotate, "CropBox" => crop },
        );
        edit_ink(&input, &[], &[line(1, 0.25, 6.0, RED, 0.5)], &out).unwrap();
        let img = render(&out, 1);
        assert!(is_color(&img, 0.3, 0.25, RED), "rotation {rotate}");
        for (x, y) in [(0.7, 0.25), (0.3, 0.75), (0.7, 0.75)] {
            assert!(!is_color(&img, x, y, RED), "rotation {rotate}");
        }
        let stored = list_ink_strokes(&out).unwrap();
        assert_eq!(stored.len(), 1);
        for (got, want) in stored[0]
            .stroke
            .points
            .iter()
            .zip(line(1, 0.25, 6.0, RED, 0.5).points)
        {
            assert!((got.x - want.x).abs() < 1e-3, "rotation {rotate}");
            assert!((got.y - want.y).abs() < 1e-3, "rotation {rotate}");
        }
    }
}

#[test]
fn all_pages_are_written_in_one_save() {
    let d = dir("pages");
    let (input, out) = (d.join("in.pdf"), d.join("out.pdf"));
    blank_pdf(&input, 3, Dictionary::new());
    let strokes = [
        line(1, 0.25, 4.0, RED, 0.5),
        line(3, 0.5, 4.0, BLUE, 0.5),
        line(1, 0.75, 4.0, RED, 0.5),
    ];
    edit_ink(&input, &[], &strokes, &out).unwrap();
    assert!(is_color(&render(&out, 1), 0.3, 0.25, RED));
    assert!(is_color(&render(&out, 1), 0.3, 0.75, RED));
    assert!(!is_color(&render(&out, 2), 0.3, 0.25, RED));
    assert!(is_color(&render(&out, 3), 0.3, 0.5, BLUE));
    // Strokes of one pen share an annotation, so the comments list stays readable.
    assert_eq!(list_annotations(&out).unwrap().len(), 2);
    assert_eq!(list_ink_strokes(&out).unwrap().len(), 3);
}

#[test]
fn pressure_changes_the_line_width() {
    assert!((ink_width(2.0, 0.5) - 2.0).abs() < 1e-6);
    assert!(ink_width(2.0, 0.0) > 0.0);
    assert!((ink_width(2.0, f32::NAN) - 2.0).abs() < 1e-6);
    let d = dir("pressure");
    let input = d.join("in.pdf");
    blank_pdf(&input, 1, Dictionary::new());
    let drawn = |pressure: f32| {
        let out = d.join(format!("p{pressure}.pdf"));
        edit_ink(&input, &[], &[line(1, 0.5, 8.0, RED, pressure)], &out).unwrap();
        let stored = list_ink_strokes(&out).unwrap();
        assert!((stored[0].stroke.points[2].pressure - pressure).abs() < 0.01);
        thickness(&render(&out, 1))
    };
    let (light, normal, firm) = (drawn(0.1), drawn(0.5), drawn(1.0));
    assert!(light < normal && normal < firm, "{light} {normal} {firm}");
    assert!((15..=17).contains(&normal), "8 pt at 2x, got {normal} px");
}

#[test]
fn a_tap_leaves_a_dot() {
    let d = dir("dot");
    let (input, out) = (d.join("in.pdf"), d.join("out.pdf"));
    blank_pdf(&input, 1, Dictionary::new());
    let dot = InkStroke {
        points: vec![InkPoint {
            x: 0.5,
            y: 0.5,
            pressure: 0.5,
        }],
        ..line(1, 0.5, 5.0, RED, 0.5)
    };
    edit_ink(&input, &[], &[dot], &out).unwrap();
    assert!(is_color(&render(&out, 1), 0.5, 0.5, RED));
}

#[test]
fn erasing_removes_only_the_chosen_strokes() {
    let d = dir("erase");
    let input = d.join("in.pdf");
    blank_pdf(&input, 1, Dictionary::new());
    let inked = d.join("inked.pdf");
    let strokes = [
        line(1, 0.25, 4.0, RED, 0.5),
        line(1, 0.5, 4.0, RED, 0.8),
        line(1, 0.75, 4.0, BLUE, 0.5),
    ];
    edit_ink(&input, &[], &strokes, &inked).unwrap();
    let stored = list_ink_strokes(&inked).unwrap();
    let gone = stored
        .iter()
        .find(|s| (s.stroke.points[0].y - 0.25).abs() < 0.01)
        .unwrap();

    // Erase one stroke and add another in the same step.
    let edited = d.join("edited.pdf");
    edit_ink(&inked, &[gone.at], &[line(1, 0.9, 4.0, BLUE, 0.5)], &edited).unwrap();
    let img = render(&edited, 1);
    assert!(!is_color(&img, 0.3, 0.25, RED));
    assert!(is_color(&img, 0.3, 0.5, RED));
    assert!(is_color(&img, 0.3, 0.75, BLUE));
    assert!(is_color(&img, 0.3, 0.9, BLUE));
    let left = list_ink_strokes(&edited).unwrap();
    assert_eq!(left.len(), 3);
    assert!(
        left.iter()
            .any(|s| (s.stroke.points[0].pressure - 0.8).abs() < 0.01)
    );

    // Erasing everything leaves no annotation and no orphaned appearance behind.
    let all: Vec<InkStrokeRef> = left.iter().map(|s| s.at).collect();
    let clean = d.join("clean.pdf");
    edit_ink(&edited, &all, &[], &clean).unwrap();
    assert!(list_annotations(&clean).unwrap().is_empty());
    assert_eq!(thickness(&render(&clean, 1)), 0);
    let doc = Document::load(&clean).unwrap();
    assert!(
        !doc.objects
            .values()
            .any(|o| o.as_stream().is_ok_and(|s| s.dict.has(b"BBox")))
    );
}

#[test]
fn ink_of_other_apps_is_listed_and_erased_as_a_whole() {
    let d = dir("foreign");
    let input = d.join("in.pdf");
    blank_pdf(&input, 1, Dictionary::new());
    let mut doc = Document::load(&input).unwrap();
    let page = doc.get_pages()[&1];
    let list = |y: i64| -> Object { vec![60.into(), y.into(), 120.into(), y.into()].into() };
    let annot = dictionary! {
        "Type" => "Annot", "Subtype" => "Ink",
        "Rect" => vec![50.into(), 50.into(), 130.into(), 160.into()],
        "InkList" => vec![list(60), list(150)],
        "C" => vec![0.into(), 0.into(), 1.into()],
    };
    // Inline dictionary in an inline array, as some writers store it.
    doc.get_object_mut(page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Annots", vec![Object::Dictionary(annot)]);
    let foreign = d.join("foreign.pdf");
    doc.save(&foreign).unwrap();

    let stored = list_ink_strokes(&foreign).unwrap();
    assert_eq!(stored.len(), 2);
    assert!((stored[0].stroke.points[0].x - 0.2).abs() < 1e-3);
    assert!((stored[0].stroke.points[0].y - 0.7).abs() < 1e-3);
    let out = d.join("out.pdf");
    edit_ink(&foreign, &[stored[0].at], &[], &out).unwrap();
    assert!(list_ink_strokes(&out).unwrap().is_empty());
}

#[test]
fn invalid_requests_leave_no_output() {
    let d = dir("invalid");
    let (input, out) = (d.join("in.pdf"), d.join("out.pdf"));
    blank_pdf(&input, 1, Dictionary::new());
    assert!(edit_ink(&input, &[], &[], &out).is_err());
    assert!(edit_ink(&input, &[], &[line(2, 0.5, 2.0, RED, 0.5)], &out).is_err());
    let missing = InkStrokeRef {
        page: 1,
        annot_index: 0,
        stroke_index: 0,
    };
    assert!(edit_ink(&input, &[missing], &[], &out).is_err());
    assert!(!out.exists());
}

#[test]
fn ink_follows_a_resized_page() {
    let d = dir("resize");
    let input = d.join("in.pdf");
    blank_pdf(&input, 1, Dictionary::new());
    let (inked, out) = (d.join("inked.pdf"), d.join("out.pdf"));
    edit_ink(&input, &[], &[line(1, 0.25, 4.0, RED, 0.5)], &inked).unwrap();
    resize_pages(&inked, None, 600.0, 400.0, true, &out).unwrap();
    let stored = list_ink_strokes(&out).unwrap();
    assert!((stored[0].stroke.points[2].x - 0.3).abs() < 1e-3);
    assert!((stored[0].stroke.points[2].y - 0.25).abs() < 1e-3);
    assert!((stored[0].stroke.width - 8.0).abs() < 1e-3);
    assert!(is_color(&render(&out, 1), 0.3, 0.25, RED));
}
