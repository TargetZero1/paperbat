//! Text-selection highlights: per-line marker fills, standard `/Highlight` markup annotation
//! with `/QuadPoints` and quoted text, rotation-safe quad ordering, multiply blending, and
//! removing highlights again through their tagged fills.

use image::ImageFormat;
use lopdf::{Document, Object, Stream, dictionary};
use pdf_core::{
    NormalizedRect, RgbColor, TextMarkupKind, add_highlight_rect, add_text_highlight,
    add_text_markup, delete_annotation, list_annotations, render_page_png,
};
use std::path::{Path, PathBuf};

const AMBER: RgbColor = RgbColor {
    r: 1.0,
    g: 0.9,
    b: 0.2,
};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paperbat_texthl_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// One-page 300x200 PDF with a single text line and an optional `/Rotate` value.
fn text_page_pdf(path: &Path, rotate: i64, text: &str) {
    let mut doc = Document::with_version("1.7");
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let content = format!("BT /F1 12 Tf 20 100 Td ({text}) Tj ET");
    let content = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let pages = doc.new_object_id();
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.0.into(), 300.into(), 200.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
    };
    if rotate != 0 {
        page.set("Rotate", rotate);
    }
    let page = doc.add_object(page);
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

fn rect(x: f32, y: f32, width: f32, height: f32) -> NormalizedRect {
    NormalizedRect {
        x,
        y,
        width,
        height,
    }
}

fn render(path: &Path, page: u32) -> image::RgbaImage {
    let png = render_page_png(path, page, 1.0).unwrap().png_bytes;
    image::load_from_memory_with_format(&png, ImageFormat::Png)
        .unwrap()
        .to_rgba8()
}

fn pixel_at(img: &image::RgbaImage, nx: f32, ny: f32) -> [u8; 4] {
    let x = (nx * (img.width() - 1) as f32).round() as u32;
    let y = (ny * (img.height() - 1) as f32).round() as u32;
    img.get_pixel(x, y).0
}

/// A translucent amber marker over white paper keeps red near 255 and pulls blue down.
fn is_marker_tint(p: [u8; 4]) -> bool {
    p[0] > 230 && p[2] < 215 && p[2] > 120
}

fn is_white(p: [u8; 4]) -> bool {
    p[0] > 245 && p[1] > 245 && p[2] > 245
}

/// Decode a PDF text string written by `pdf_core` (UTF-16BE with BOM or raw bytes).
fn decode_pdf_string(obj: &Object) -> String {
    let Object::String(bytes, _) = obj else {
        panic!("expected a PDF string, got {obj:?}");
    };
    if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len() >= 2 {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// The last annotation dictionary on page 1 of `path`, resolved through `/Annots`.
fn last_annotation(path: &Path) -> lopdf::Dictionary {
    let doc = Document::load(path).unwrap();
    let page_id = *doc.get_pages().get(&1).unwrap();
    let page = doc.get_object(page_id).unwrap().as_dict().unwrap();
    let annots = match page.get(b"Annots").unwrap() {
        Object::Array(arr) => arr.clone(),
        Object::Reference(r) => doc.get_object(*r).unwrap().as_array().unwrap().clone(),
        other => panic!("unexpected /Annots entry {other:?}"),
    };
    let last = annots.last().unwrap();
    match last {
        Object::Reference(r) => doc.get_object(*r).unwrap().as_dict().unwrap().clone(),
        Object::Dictionary(d) => d.clone(),
        other => panic!("unexpected annotation object {other:?}"),
    }
}

fn as_f32_list(obj: &Object) -> Vec<f32> {
    obj.as_array()
        .unwrap()
        .iter()
        .map(|o| o.as_float().unwrap())
        .collect()
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn text_highlight_fills_merged_line_runs_and_registers_markup_annotation() {
    let dir = temp_dir("lines");
    let input = dir.join("in.pdf");
    let output = dir.join("out.pdf");
    text_page_pdf(&input, 0, "Most of the collocations in this book");
    let before = render(&input, 1);

    // Two fragments on one line that touch (merged), a distant fragment on the same line
    // (kept separate) and a second line. Empty/invalid rectangles are ignored.
    let rects = [
        rect(0.10, 0.20, 0.20, 0.05),
        rect(0.31, 0.20, 0.15, 0.05),
        rect(0.80, 0.20, 0.10, 0.05),
        rect(0.10, 0.30, 0.40, 0.05),
        rect(0.50, 0.50, 0.0, 0.05),
        rect(f32::NAN, 0.10, 0.10, 0.05),
    ];
    add_text_highlight(
        &input,
        1,
        &rects,
        AMBER,
        "Most of the collocations\nin this book",
        &output,
    )
    .expect("highlight selected text");

    // Content stream: one fill for three merged line runs.
    let doc = Document::load(&output).unwrap();
    let page_id = *doc.get_pages().get(&1).unwrap();
    let content = doc.get_and_decode_page_content(page_id).unwrap();
    let rect_ops: Vec<_> = content
        .operations
        .iter()
        .filter(|o| o.operator == "re")
        .collect();
    assert_eq!(
        rect_ops.len(),
        3,
        "expected 3 merged line runs, got {rect_ops:?}"
    );
    assert_eq!(
        content
            .operations
            .iter()
            .filter(|o| o.operator == "f")
            .count(),
        1
    );
    // The merged run spans both touching fragments: x from 0.10 to 0.46 of 300pt.
    let x0 = rect_ops[0].operands[0].as_float().unwrap();
    let w0 = rect_ops[0].operands[2].as_float().unwrap();
    assert!(
        close(x0, 30.0) && close(w0, 108.0),
        "merged run = ({x0}, width {w0})"
    );

    // Standard text-markup annotation.
    let annot = last_annotation(&output);
    assert_eq!(
        annot.get(b"Subtype").unwrap().as_name().unwrap(),
        b"Highlight"
    );
    assert_eq!(annot.get(b"Type").unwrap().as_name().unwrap(), b"Annot");
    assert!(annot.get(b"PBTextMarkup").unwrap().as_bool().unwrap());
    assert_eq!(
        decode_pdf_string(annot.get(b"Contents").unwrap()),
        "Most of the collocations\nin this book"
    );
    let color = as_f32_list(annot.get(b"C").unwrap());
    assert!(close(color[0], 1.0) && close(color[1], 0.9) && close(color[2], 0.2));
    assert!(close(annot.get(b"CA").unwrap().as_float().unwrap(), 0.38));
    // Page rect in user space: x 30..270, y 130..160 (top-left normalized origin flipped).
    let bounds = as_f32_list(annot.get(b"Rect").unwrap());
    assert!(
        close(bounds[0], 30.0)
            && close(bounds[1], 130.0)
            && close(bounds[2], 270.0)
            && close(bounds[3], 160.0),
        "unexpected /Rect {bounds:?}"
    );
    let quad = as_f32_list(annot.get(b"QuadPoints").unwrap());
    assert_eq!(quad.len(), 24, "three quads of eight numbers");
    // First quad: the merged first-line run, ordered UL, UR, LL, LR (y up).
    assert!(close(quad[0], 30.0) && close(quad[1], 160.0), "{quad:?}");
    assert!(close(quad[2], 138.0) && close(quad[3], 160.0), "{quad:?}");
    assert!(close(quad[4], 30.0) && close(quad[5], 150.0), "{quad:?}");
    assert!(close(quad[6], 138.0) && close(quad[7], 150.0), "{quad:?}");
    for q in quad.as_chunks::<8>().0 {
        assert!(
            q[1] >= q[5] && q[3] >= q[7],
            "upper edge must come first: {q:?}"
        );
        assert!(q[0] <= q[2] && q[4] <= q[6], "left before right: {q:?}");
    }

    // The marker is burned into the page so Paperbat's own renderer shows it, while the rest
    // of the page stays untouched.
    let after = render(&output, 1);
    assert!(
        is_marker_tint(pixel_at(&after, 0.30, 0.325)),
        "second line should be tinted"
    );
    assert!(
        is_marker_tint(pixel_at(&after, 0.40, 0.225)),
        "merged first-line run should be tinted"
    );
    assert!(
        is_marker_tint(pixel_at(&after, 0.85, 0.225)),
        "distant run should be tinted"
    );
    assert!(
        is_white(pixel_at(&after, 0.60, 0.225)),
        "gap on the first line must stay clear"
    );
    assert!(
        is_white(pixel_at(&after, 0.05, 0.90)),
        "unselected area must stay white"
    );
    // Everything outside the selection is identical to the original page.
    assert!(is_white(pixel_at(&before, 0.30, 0.325)));

    // The quoted words in /Contents must not turn the marker into a comment thread.
    let listed = list_annotations(&output).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].kind, "drawing");
    assert_eq!(listed[0].subtype, "Highlight");
    assert_eq!(listed[0].contents, "Most of the collocations\nin this book");
}

#[test]
fn text_highlight_quads_stay_upright_on_rotated_pages() {
    let dir = temp_dir("rotated");
    let input = dir.join("in.pdf");
    let output = dir.join("out.pdf");
    text_page_pdf(&input, 90, "Rotated page");
    // Displayed page is 200x300 after the 90-degree rotation.
    let rects = [rect(0.10, 0.20, 0.50, 0.10)];
    add_text_highlight(&input, 1, &rects, AMBER, "Rotated page", &output).expect("highlight");

    let annot = last_annotation(&output);
    let quad = as_f32_list(annot.get(b"QuadPoints").unwrap());
    // Displayed (20, 210, 100, 30) maps to user space x 60..90, y 20..120 via the /Rotate 90
    // matrix; the quad must still read UL, UR, LL, LR in default user space.
    let expected = [60.0, 120.0, 90.0, 120.0, 60.0, 20.0, 90.0, 20.0];
    for (got, want) in quad.iter().zip(expected) {
        assert!(close(*got, want), "quad {quad:?} != {expected:?}");
    }
    let bounds = as_f32_list(annot.get(b"Rect").unwrap());
    assert!(
        close(bounds[0], 60.0)
            && close(bounds[1], 20.0)
            && close(bounds[2], 90.0)
            && close(bounds[3], 120.0),
        "unexpected /Rect {bounds:?}"
    );

    // The fill lands at the displayed selection position, showing upright.
    let after = render(&output, 1);
    assert_eq!((after.width(), after.height()), (200, 300));
    assert!(
        is_marker_tint(pixel_at(&after, 0.35, 0.25)),
        "expected tint at displayed rect"
    );
    assert!(
        is_white(pixel_at(&after, 0.80, 0.80)),
        "outside the rect stays white"
    );
}

#[test]
fn text_highlight_multiplies_so_dark_text_stays_black() {
    let dir = temp_dir("multiply");
    let input = dir.join("in.pdf");
    let output = dir.join("out.pdf");
    text_page_pdf(&input, 0, "Black words under the marker stay black");
    let before = render(&input, 1);
    let (w, h) = (before.width(), before.height());

    // Tight rectangle around the rendered text line (plus a small margin).
    let (mut tx0, mut ty0, mut tx1, mut ty1) = (w, h, 0, 0);
    for (x, y, p) in before.enumerate_pixels() {
        if p.0[0] < 90 && p.0[1] < 90 && p.0[2] < 90 {
            tx0 = tx0.min(x);
            ty0 = ty0.min(y);
            tx1 = tx1.max(x);
            ty1 = ty1.max(y);
        }
    }
    assert!(tx0 < tx1 && ty0 < ty1, "test page must contain dark text");
    let rects = [NormalizedRect {
        x: (tx0 as f32 - 4.0) / w as f32,
        y: (ty0 as f32 - 4.0) / h as f32,
        width: (tx1 - tx0 + 8) as f32 / w as f32,
        height: (ty1 - ty0 + 8) as f32 / h as f32,
    }];
    add_text_highlight(
        &input,
        1,
        &rects,
        AMBER,
        "Black words under the marker stay black",
        &output,
    )
    .expect("highlight");
    let after = render(&output, 1);

    // The marker fill uses a Multiply blend so it tints the paper without lightening glyphs.
    let doc = Document::load(&output).unwrap();
    let page_id = *doc.get_pages().get(&1).unwrap();
    let page = doc.get_object(page_id).unwrap().as_dict().unwrap();
    let resources = match page.get(b"Resources").unwrap() {
        Object::Reference(r) => doc.get_object(*r).unwrap().as_dict().unwrap(),
        Object::Dictionary(d) => d,
        other => panic!("unexpected resources {other:?}"),
    };
    let ext = match resources.get(b"ExtGState").unwrap() {
        Object::Reference(r) => doc.get_object(*r).unwrap().as_dict().unwrap(),
        Object::Dictionary(d) => d,
        other => panic!("unexpected ExtGState {other:?}"),
    };
    let gs = ext
        .iter()
        .find_map(|(_, v)| match v {
            Object::Reference(r) => doc.get_object(*r).ok().and_then(|o| o.as_dict().ok()),
            Object::Dictionary(d) => Some(d),
            _ => None,
        })
        .expect("marker ExtGState");
    assert_eq!(gs.get(b"BM").unwrap().as_name().unwrap(), b"Multiply");
    assert!(close(gs.get(b"ca").unwrap().as_float().unwrap(), 0.38));

    let mut text_pixels = 0;
    let mut paper_pixels = 0;
    for y in 0..h {
        for x in 0..w {
            let b = before.get_pixel(x, y).0;
            let a = after.get_pixel(x, y).0;
            // Well inside the highlighted rectangle (its edges are anti-aliased).
            let inside = x + 2 >= tx0 && x <= tx1 + 2 && y + 2 >= ty0 && y <= ty1 + 2;
            if b[0] < 60 && b[1] < 60 && b[2] < 60 {
                text_pixels += 1;
                // Multiply never lightens: the glyph stays as dark as it was (black stays black).
                assert!(
                    a[0] <= b[0] + 2 && a[1] <= b[1] + 2 && a[2] <= b[2] + 2,
                    "text pixel at ({x},{y}) was washed out: {b:?} -> {a:?}"
                );
            } else if inside && is_white(b) {
                paper_pixels += 1;
                assert!(
                    is_marker_tint(a),
                    "paper under the marker should be tinted at ({x},{y}): {a:?}"
                );
            }
        }
    }
    assert!(
        text_pixels > 50,
        "expected dark glyph pixels, found {text_pixels}"
    );
    assert!(
        paper_pixels > 50,
        "expected paper pixels inside the marker, found {paper_pixels}"
    );
}

#[test]
fn text_and_region_highlights_can_be_removed_again() {
    let dir = temp_dir("remove");
    let input = dir.join("in.pdf");
    text_page_pdf(&input, 0, "Highlights come and go");
    let original = render(&input, 1);

    // Two text highlights and one region highlight, each saved to its own revision.
    let one = dir.join("one.pdf");
    let two = dir.join("two.pdf");
    let three = dir.join("three.pdf");
    add_text_highlight(
        &input,
        1,
        &[rect(0.10, 0.20, 0.30, 0.05)],
        AMBER,
        "first",
        &one,
    )
    .unwrap();
    add_text_highlight(
        &one,
        1,
        &[rect(0.10, 0.30, 0.30, 0.05)],
        AMBER,
        "second",
        &two,
    )
    .unwrap();
    add_highlight_rect(&two, 1, rect(0.55, 0.20, 0.25, 0.10), AMBER, &three).unwrap();

    // Each highlight carries a unique /PBHlId tag shared with its marked-content fill block.
    let listed = list_annotations(&three).unwrap();
    assert_eq!(
        listed.len(),
        3,
        "two text highlights + one region highlight"
    );
    assert!(
        listed
            .iter()
            .all(|a| a.kind == "drawing" && a.subtype == "Highlight")
    );
    let tags = |path: &Path| -> Vec<String> {
        let doc = Document::load(path).unwrap();
        let page_id = *doc.get_pages().get(&1).unwrap();
        let content = doc.get_and_decode_page_content(page_id).unwrap();
        content
            .operations
            .iter()
            .filter(|o| {
                o.operator == "BDC"
                    && o.operands
                        .first()
                        .and_then(|n| n.as_name().ok())
                        .is_some_and(|n| n == b"PBHl")
            })
            .filter_map(|o| {
                o.operands
                    .get(1)
                    .and_then(|p| p.as_dict().ok())
                    .and_then(|d| d.get(b"Id").ok())
                    .map(decode_pdf_string)
            })
            .collect()
    };
    let before_tags = tags(&three);
    assert_eq!(
        before_tags.len(),
        3,
        "three tagged fill blocks: {before_tags:?}"
    );
    let mut unique_tags = before_tags.clone();
    unique_tags.sort();
    unique_tags.dedup();
    assert_eq!(unique_tags.len(), 3, "tags must be unique: {before_tags:?}");

    // Remove the first text highlight: only its fill disappears; the others stay highlighted.
    let first_idx = listed
        .iter()
        .find(|a| a.contents == "first")
        .unwrap()
        .annot_index;
    let after_first = dir.join("after_first.pdf");
    delete_annotation(&three, 1, first_idx, &after_first).unwrap();
    let img = render(&after_first, 1);
    assert!(
        is_white(pixel_at(&img, 0.25, 0.225)),
        "removed highlight fill should be gone"
    );
    assert!(
        is_marker_tint(pixel_at(&img, 0.25, 0.325)),
        "second text highlight stays"
    );
    assert!(
        is_marker_tint(pixel_at(&img, 0.65, 0.25)),
        "region highlight stays"
    );
    let left = list_annotations(&after_first).unwrap();
    assert_eq!(left.len(), 2);
    assert!(left.iter().all(|a| a.contents != "first"));
    let after_tags = tags(&after_first);
    assert_eq!(after_tags.len(), 2);
    assert!(!after_tags.iter().any(|t| t == &before_tags[0]));

    // Remove the remaining two annotations one by one (indices read fresh each time).
    let mut current = after_first;
    for (step, name) in ["after_second.pdf", "after_third.pdf"].iter().enumerate() {
        let list = list_annotations(&current).unwrap();
        assert_eq!(list.len(), 2 - step);
        let out = dir.join(name);
        delete_annotation(&current, 1, list[0].annot_index, &out).unwrap();
        current = out;
    }
    assert!(list_annotations(&current).unwrap().is_empty());
    assert!(tags(&current).is_empty(), "all tagged fill blocks removed");

    // With every highlight removed the page renders exactly like the untouched original.
    let restored = render(&current, 1);
    assert_eq!(restored.dimensions(), original.dimensions());
    assert!(
        restored
            .pixels()
            .zip(original.pixels())
            .all(|(a, b)| a == b),
        "page pixels should match the original after removing every highlight"
    );
}

#[test]
fn text_highlight_rejects_empty_selection_and_out_of_range_pages() {
    let dir = temp_dir("errors");
    let input = dir.join("in.pdf");
    let output = dir.join("out.pdf");
    text_page_pdf(&input, 0, "Hello");

    let err = add_text_highlight(&input, 1, &[], AMBER, "Hello", &output).unwrap_err();
    assert!(matches!(err, pdf_core::PdfError::InvalidInput(_)), "{err}");
    let empty = [rect(0.2, 0.2, 0.0, 0.0), rect(0.2, 0.2, 0.1, f32::NAN)];
    let err = add_text_highlight(&input, 1, &empty, AMBER, "Hello", &output).unwrap_err();
    assert!(matches!(err, pdf_core::PdfError::InvalidInput(_)), "{err}");
    let err = add_text_highlight(
        &input,
        9,
        &[rect(0.2, 0.2, 0.1, 0.05)],
        AMBER,
        "Hello",
        &output,
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            pdf_core::PdfError::PageOutOfRange { page: 9, total: 1 }
        ),
        "{err}"
    );
    assert!(
        !output.exists(),
        "failed highlights must not write an output file"
    );
}

#[test]
fn text_underline_and_strikeout_draw_and_delete_cleanly() {
    let dir = temp_dir("markup_kinds");
    let input = dir.join("in.pdf");
    text_page_pdf(&input, 0, "Review line");
    let original = render(&input, 1);
    let sel = [rect(0.10, 0.30, 0.50, 0.08)];
    let red = RgbColor {
        r: 0.9,
        g: 0.1,
        b: 0.1,
    };

    for (kind, expected_subtype, out_name) in [
        (TextMarkupKind::Underline, b"Underline".as_slice(), "ul.pdf"),
        (TextMarkupKind::StrikeOut, b"StrikeOut".as_slice(), "st.pdf"),
    ] {
        let out = dir.join(out_name);
        add_text_markup(&input, 1, &sel, red, kind, "Review line", &out).unwrap();
        let annot = last_annotation(&out);
        assert_eq!(
            annot.get(b"Subtype").unwrap().as_name().unwrap(),
            expected_subtype
        );
        assert!(annot.get(b"PBTextMarkup").unwrap().as_bool().unwrap());
        assert_eq!(as_f32_list(annot.get(b"QuadPoints").unwrap()).len(), 8);
        assert_eq!(
            decode_pdf_string(annot.get(b"Contents").unwrap()),
            "Review line"
        );

        let after = render(&out, 1);
        let changed_pixels = after
            .pixels()
            .zip(original.pixels())
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            changed_pixels > 20,
            "{out_name} should visibly draw onto the rendered page"
        );

        let listed = list_annotations(&out).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].kind, "drawing");
        let deleted = dir.join(format!("del_{out_name}"));
        delete_annotation(&out, 1, listed[0].annot_index, &deleted).unwrap();
        assert!(list_annotations(&deleted).unwrap().is_empty());
        let restored = render(&deleted, 1);
        assert!(
            restored
                .pixels()
                .zip(original.pixels())
                .all(|(a, b)| a == b),
            "removing {out_name} must restore original pixels exactly"
        );
    }
}
