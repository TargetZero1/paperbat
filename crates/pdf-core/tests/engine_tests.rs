use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use lopdf::dictionary;
use pdf_core::{
    CompressOptions, CompressPreset, CropMargins, HeaderFooterConfig, ImageExportFormat, NormPoint,
    NormalizedRect, RgbColor, TemplateKind, add_freehand_ink, add_header_footer_bates,
    add_highlight_rect, add_redact_rect, add_stamp, add_sticky_note, add_text_annotation,
    add_watermark, burst_pdf, compare_pdfs, compress_pdf, create_sample_pdf, create_template_pdf,
    crop_pages, delete_pdf_image, docx_to_pdf, edit_text_block_in_place, export_pages_to_images,
    export_to_docx, export_to_html, export_to_markdown, extract_text, fill_form_fields,
    find_and_replace_text, images_to_pdf, insert_blank_page, insert_image_on_page,
    inspect_page_elements, inspect_pdf, list_bookmarks, list_form_fields, merge_pdfs,
    preflight_audit, protect_pdf, render_page_png, replace_pdf_image, rotate_pages,
    sanitize_metadata, search_text, split_pdf, stamp_signature_png, summarize_pdf, unlock_pdf,
    update_metadata,
};
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paperbat_test_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn end_to_end_pdf_pipeline() {
    let dir = temp_dir("e2e");
    let a = dir.join("a.pdf");
    let b = dir.join("b.pdf");
    create_sample_pdf(&a, 2).unwrap();
    create_sample_pdf(&b, 3).unwrap();

    // 1. Inspect
    let meta = inspect_pdf(&a).unwrap();
    assert_eq!(meta.page_count, 2);
    assert_eq!(meta.title.as_deref(), Some("Paperbat Sample Document"));

    // 2. Text extraction
    let text = extract_text(&a, Some(&[1])).unwrap();
    assert!(text.contains("Paperbat Sample"), "extracted text: {text}");

    // 3. Render via pure-Rust hayro
    let rendered = render_page_png(&a, 1, 1.0).unwrap();
    assert!(rendered.png_bytes.starts_with(b"\x89PNG"));
    assert!(rendered.width > 400 && rendered.height > 600);

    // 4. Merge
    let merged = dir.join("merged.pdf");
    let count = merge_pdfs(&[a.clone(), b.clone()], &merged).unwrap();
    assert_eq!(count, 5);
    assert_eq!(inspect_pdf(&merged).unwrap().page_count, 5);
    assert!(render_page_png(&merged, 5, 0.5).is_ok());

    // 5. Split
    let split = dir.join("split.pdf");
    let split_count = split_pdf(&merged, "5, 1-2", &split).unwrap();
    assert_eq!(split_count, 3);
    assert_eq!(inspect_pdf(&split).unwrap().page_count, 3);

    // 6. Rotate
    let rotated = dir.join("rotated.pdf");
    rotate_pages(&split, Some(&[1]), 90, &rotated).unwrap();
    let rot_meta = inspect_pdf(&rotated).unwrap();
    assert_eq!(rot_meta.pages[0].rotation, 90);
    assert!(rot_meta.pages[0].width_pt > rot_meta.pages[0].height_pt);

    // 7. Stamp transparent RGBA signature with /SMask
    let mut sig = RgbaImage::from_pixel(200, 80, Rgba([0, 0, 0, 0]));
    for x in 20..180 {
        sig.put_pixel(x, 40, Rgba([15, 35, 140, 255]));
        sig.put_pixel(x, 41, Rgba([15, 35, 140, 255]));
    }
    let mut sig_png = Vec::new();
    DynamicImage::ImageRgba8(sig)
        .write_to(&mut Cursor::new(&mut sig_png), ImageFormat::Png)
        .unwrap();

    let signed = dir.join("signed.pdf");
    stamp_signature_png(
        &a,
        1,
        &sig_png,
        NormalizedRect {
            x: 0.55,
            y: 0.72,
            width: 0.30,
            height: 0.10,
        },
        &signed,
    )
    .unwrap();
    let signed_render = render_page_png(&signed, 1, 1.0).unwrap();
    assert!(signed_render.png_bytes.starts_with(b"\x89PNG"));

    // 8. Images -> PDF + Compress + Export pages to images
    let photo_path = dir.join("photo.png");
    let mut photo = RgbaImage::new(800, 600);
    for (x, y, px) in photo.enumerate_pixels_mut() {
        *px = Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255]);
    }
    photo.save(&photo_path).unwrap();

    let img_pdf = dir.join("from_images.pdf");
    assert_eq!(images_to_pdf(&[photo_path], &img_pdf).unwrap(), 1);

    let compressed = dir.join("compressed.pdf");
    let report = compress_pdf(
        &img_pdf,
        CompressOptions::from_preset(CompressPreset::Extreme),
        &compressed,
    )
    .unwrap();
    assert!(report.compressed_bytes > 0);
    assert!(inspect_pdf(&compressed).unwrap().page_count == 1);

    let export_dir = dir.join("exported_imgs");
    let exported =
        export_pages_to_images(&a, &export_dir, ImageExportFormat::Png, 96.0, Some(&[1])).unwrap();
    assert_eq!(exported.len(), 1);
    assert!(exported[0].exists());

    // 9. Search text
    let hits = search_text(&a, "Paperbat").unwrap();
    assert_eq!(hits.len(), 2);

    // 10. Annotate: text, highlight, redact, stamp, watermark
    let edited = dir.join("edited.pdf");
    add_text_annotation(
        &a,
        1,
        "Reviewed & Approved",
        0.1,
        0.2,
        14.0,
        RgbColor {
            r: 0.1,
            g: 0.2,
            b: 0.8,
        },
        &edited,
    )
    .unwrap();
    let highlighted = dir.join("highlighted.pdf");
    add_highlight_rect(
        &edited,
        1,
        NormalizedRect {
            x: 0.1,
            y: 0.18,
            width: 0.4,
            height: 0.04,
        },
        RgbColor {
            r: 1.0,
            g: 0.92,
            b: 0.2,
        },
        &highlighted,
    )
    .unwrap();
    let redacted = dir.join("redacted.pdf");
    add_redact_rect(
        &highlighted,
        1,
        NormalizedRect {
            x: 0.1,
            y: 0.3,
            width: 0.3,
            height: 0.05,
        },
        &redacted,
    )
    .unwrap();
    let stamped = dir.join("stamped.pdf");
    add_stamp(
        &redacted,
        1,
        "APPROVED",
        NormalizedRect {
            x: 0.6,
            y: 0.1,
            width: 0.28,
            height: 0.07,
        },
        RgbColor {
            r: 0.1,
            g: 0.6,
            b: 0.25,
        },
        &stamped,
    )
    .unwrap();
    let watermarked = dir.join("watermarked.pdf");
    assert_eq!(
        add_watermark(&stamped, "CONFIDENTIAL", 0.2, 54.0, &watermarked).unwrap(),
        2
    );
    assert!(
        render_page_png(&watermarked, 1, 0.8)
            .unwrap()
            .png_bytes
            .starts_with(b"\x89PNG")
    );

    // 11. AES-256 Protect & Unlock roundtrip
    let locked = dir.join("locked.pdf");
    protect_pdf(&a, "secret123", None, &locked).unwrap();
    assert!(inspect_pdf(&locked).unwrap().encrypted);
    let unlocked = dir.join("unlocked.pdf");
    unlock_pdf(&locked, "secret123", &unlocked).unwrap();
    assert!(!inspect_pdf(&unlocked).unwrap().encrypted);
    assert_eq!(inspect_pdf(&unlocked).unwrap().page_count, 2);

    // 12. Pro tools: sticky note, freehand ink, crop, header/footer/Bates, sanitize, compare, summary, templates
    let noted = dir.join("noted.pdf");
    add_sticky_note(
        &a,
        1,
        "Reviewer",
        "Please verify section 2",
        0.25,
        0.30,
        &noted,
    )
    .unwrap();
    let inked = dir.join("inked.pdf");
    add_freehand_ink(
        &noted,
        1,
        &[vec![
            NormPoint { x: 0.1, y: 0.5 },
            NormPoint { x: 0.3, y: 0.55 },
            NormPoint { x: 0.5, y: 0.48 },
        ]],
        2.5,
        RgbColor {
            r: 0.9,
            g: 0.1,
            b: 0.2,
        },
        &inked,
    )
    .unwrap();
    let cropped = dir.join("cropped.pdf");
    assert_eq!(
        crop_pages(
            &inked,
            CropMargins {
                top: 0.05,
                bottom: 0.05,
                left: 0.05,
                right: 0.05
            },
            None,
            &cropped,
        )
        .unwrap(),
        2
    );
    let bates = dir.join("bates.pdf");
    add_header_footer_bates(
        &cropped,
        &HeaderFooterConfig {
            header_text: Some("PAPERBAT CONFIDENTIAL".into()),
            footer_text: Some("Internal Review".into()),
            include_page_numbers: true,
            bates_prefix: Some("PB-".into()),
            bates_start: 1,
            font_size: 9.0,
        },
        &bates,
    )
    .unwrap();
    let sanitized = dir.join("sanitized.pdf");
    assert!(sanitize_metadata(&bates, &sanitized).unwrap() >= 1);
    assert!(inspect_pdf(&sanitized).unwrap().author.is_none());

    let diff = compare_pdfs(&a, &bates, 1).unwrap();
    assert!(diff.diff_png_bytes.starts_with(b"\x89PNG"));
    assert!(diff.diff_pixel_percent > 0.0);

    let summary = summarize_pdf(&a, 3).unwrap();
    assert!(summary.word_count > 5);
    assert!(!summary.key_points.is_empty());

    let invoice = dir.join("invoice_template.pdf");
    create_template_pdf(TemplateKind::Invoice, &invoice).unwrap();
    assert_eq!(inspect_pdf(&invoice).unwrap().page_count, 1);

    // 13. True IN-PLACE editing: inspect existing text/images, edit text in place, find/replace, replace/delete image
    let editable = inspect_page_elements(&invoice, 1).unwrap();
    assert!(
        editable.text_blocks.len() >= 5,
        "expected parsed text blocks"
    );
    let first_block = editable
        .text_blocks
        .iter()
        .find(|b| b.text.trim() == "INVOICE")
        .expect("expected INVOICE heading block");

    let edited_in_place = dir.join("invoice_edited_in_place.pdf");
    edit_text_block_in_place(
        &invoice,
        1,
        first_block.op_index,
        "INVOICE #INV-2026-999 PAID",
        Some(18.0),
        Some(0.12),
        Some(0.08),
        Some(RgbColor {
            r: 0.85,
            g: 0.1,
            b: 0.15,
        }),
        true,
        &edited_in_place,
    )
    .unwrap();
    let edited_text = extract_text(&edited_in_place, Some(&[1])).unwrap();
    assert!(
        edited_text.contains("INV-2026-999 PAID"),
        "got: {edited_text}"
    );
    assert!(
        edited_text.contains("INV-2026-001"),
        "metadata row should remain intact, got: {edited_text}"
    );
    assert!(
        render_page_png(&edited_in_place, 1, 1.0)
            .unwrap()
            .png_bytes
            .starts_with(b"\x89PNG")
    );
    let edited_elements = inspect_page_elements(&edited_in_place, 1).unwrap();
    let moved_block = edited_elements
        .text_blocks
        .iter()
        .find(|b| b.text.contains("INV-2026-999 PAID"))
        .expect("edited bold colored block must be present");
    assert!(
        (moved_block.x - 0.12).abs() < 0.03,
        "expected moved x ~0.12, got {}",
        moved_block.x
    );

    let fnr_out = dir.join("invoice_fnr.pdf");
    let count_fnr = find_and_replace_text(
        &edited_in_place,
        "$4,700.00",
        "$1,999.00",
        Some(1),
        &fnr_out,
    )
    .unwrap();
    assert_eq!(count_fnr, 1);
    assert!(
        extract_text(&fnr_out, Some(&[1]))
            .unwrap()
            .contains("$1,999.00")
    );

    // Inspect & replace/delete existing embedded image inside img_pdf
    let img_editable = inspect_page_elements(&img_pdf, 1).unwrap();
    assert_eq!(img_editable.image_blocks.len(), 1);
    let img_replaced = dir.join("img_replaced.pdf");
    replace_pdf_image(
        &img_pdf,
        1,
        &img_editable.image_blocks[0].xobject_name,
        &dir.join("photo.png"),
        &img_replaced,
    )
    .unwrap();
    assert!(
        render_page_png(&img_replaced, 1, 0.5)
            .unwrap()
            .png_bytes
            .starts_with(b"\x89PNG")
    );
    let img_deleted = dir.join("img_deleted.pdf");
    delete_pdf_image(
        &img_replaced,
        1,
        img_editable.image_blocks[0].op_index,
        &img_deleted,
    )
    .unwrap();
    assert_eq!(
        inspect_page_elements(&img_deleted, 1)
            .unwrap()
            .image_blocks
            .len(),
        0
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v1_exporters_and_pro_tools() {
    let dir = temp_dir("v1_tools");
    let sample = dir.join("sample5.pdf");
    create_sample_pdf(&sample, 5).unwrap();

    // 1. Export to Markdown
    let md_path = dir.join("sample5.md");
    let md_pages = export_to_markdown(&sample, &md_path).unwrap();
    assert_eq!(md_pages, 5);
    let md_content = std::fs::read_to_string(&md_path).unwrap();
    assert!(md_content.starts_with("# Paperbat Sample Document"));
    assert!(md_content.contains("## Page 1"));
    assert!(md_content.contains("## Page 5"));
    assert!(md_content.contains("Paperbat Sample"));

    // 2. Export to HTML
    let html_path = dir.join("sample5.html");
    let html_pages = export_to_html(&sample, &html_path).unwrap();
    assert_eq!(html_pages, 5);
    let html_content = std::fs::read_to_string(&html_path).unwrap();
    assert!(html_content.contains("<!DOCTYPE html>"));
    assert!(html_content.contains("<title>Paperbat Sample Document</title>"));
    assert!(html_content.contains("data-page=\"1\""));
    assert!(html_content.contains("data-page=\"5\""));

    // 3. Export to valid Office Open XML .docx ZIP
    let docx_path = dir.join("sample5.docx");
    let docx_pages = export_to_docx(&sample, &docx_path).unwrap();
    assert_eq!(docx_pages, 5);
    {
        let file = std::fs::File::open(&docx_path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        assert!(archive.by_name("[Content_Types].xml").is_ok());
        assert!(archive.by_name("_rels/.rels").is_ok());
        assert!(archive.by_name("word/_rels/document.xml.rels").is_ok());
        let mut doc_xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut doc_xml)
            .unwrap();
        assert!(doc_xml.contains("<w:document"));
        assert!(doc_xml.contains("Paperbat Sample Document"));
        assert!(doc_xml.contains("Page 1"));
        assert!(doc_xml.contains("<w:br w:type=\"page\"/>"));
    }

    // 4. Preflight audit
    let report = preflight_audit(&sample).unwrap();
    assert_eq!(report.page_count, 5);
    assert!(report.file_size_bytes > 0);
    assert!(!report.encrypted);
    assert!(report.has_metadata);
    assert!(report.font_count >= 1);
    assert!(
        report
            .unembedded_fonts
            .iter()
            .any(|f| f.contains("Helvetica"))
    );
    assert!(report.score > 0 && report.score <= 100);

    let sanitized = dir.join("sanitized_preflight.pdf");
    sanitize_metadata(&sample, &sanitized).unwrap();
    let san_report = preflight_audit(&sanitized).unwrap();
    assert!(!san_report.has_metadata);
    assert!(san_report.score < report.score);

    // 5. Insert blank page at start (0) and in middle (after page 2)
    let with_front_blank = dir.join("blank_front.pdf");
    assert_eq!(insert_blank_page(&sample, 0, &with_front_blank).unwrap(), 6);
    assert_eq!(inspect_pdf(&with_front_blank).unwrap().page_count, 6);
    let page1_text = extract_text(&with_front_blank, Some(&[1])).unwrap();
    assert!(
        page1_text.trim().is_empty(),
        "inserted front page should be blank, got: {page1_text}"
    );
    assert!(
        render_page_png(&with_front_blank, 1, 0.5)
            .unwrap()
            .png_bytes
            .starts_with(b"\x89PNG")
    );

    let with_mid_blank = dir.join("blank_mid.pdf");
    assert_eq!(
        insert_blank_page(&with_front_blank, 2, &with_mid_blank).unwrap(),
        7
    );
    assert_eq!(inspect_pdf(&with_mid_blank).unwrap().page_count, 7);

    // 6. Burst PDF (5 pages in chunks of 2 -> 3 files: 2, 2, 1 pages)
    let burst_dir = dir.join("burst_out");
    let chunks = burst_pdf(&sample, 2, &burst_dir).unwrap();
    assert_eq!(chunks.len(), 3);
    assert_eq!(inspect_pdf(&chunks[0]).unwrap().page_count, 2);
    assert_eq!(inspect_pdf(&chunks[1]).unwrap().page_count, 2);
    assert_eq!(inspect_pdf(&chunks[2]).unwrap().page_count, 1);

    // 7. Insert image on page (both opaque and transparent RGBA with /SMask)
    let opaque_png = dir.join("opaque.png");
    let opaque_img = RgbaImage::from_pixel(120, 80, Rgba([40, 120, 210, 255]));
    opaque_img.save(&opaque_png).unwrap();

    let with_opaque = dir.join("with_opaque.pdf");
    insert_image_on_page(
        &sample,
        1,
        &opaque_png,
        NormalizedRect {
            x: 0.1,
            y: 0.6,
            width: 0.25,
            height: 0.15,
        },
        &with_opaque,
    )
    .unwrap();
    assert_eq!(
        inspect_page_elements(&with_opaque, 1)
            .unwrap()
            .image_blocks
            .len(),
        1
    );
    assert!(
        render_page_png(&with_opaque, 1, 0.7)
            .unwrap()
            .png_bytes
            .starts_with(b"\x89PNG")
    );

    let alpha_png = dir.join("alpha.png");
    let mut alpha_img = RgbaImage::from_pixel(100, 100, Rgba([0, 0, 0, 0]));
    for y in 20..80 {
        for x in 20..80 {
            alpha_img.put_pixel(x, y, Rgba([220, 40, 60, 200]));
        }
    }
    alpha_img.save(&alpha_png).unwrap();

    let with_alpha = dir.join("with_alpha.pdf");
    insert_image_on_page(
        &with_opaque,
        1,
        &alpha_png,
        NormalizedRect {
            x: 0.5,
            y: 0.6,
            width: 0.2,
            height: 0.2,
        },
        &with_alpha,
    )
    .unwrap();
    assert_eq!(
        inspect_page_elements(&with_alpha, 1)
            .unwrap()
            .image_blocks
            .len(),
        2
    );
    assert!(
        render_page_png(&with_alpha, 1, 0.7)
            .unwrap()
            .png_bytes
            .starts_with(b"\x89PNG")
    );

    // Preflight on image PDF detects images
    let img_preflight = preflight_audit(&with_alpha).unwrap();
    assert_eq!(img_preflight.image_count, 2);
    assert!(!img_preflight.low_res_images.is_empty());

    // 8. Bookmarks: empty on sample, and nested /Outlines with cycle safety
    assert!(list_bookmarks(&sample).unwrap().is_empty());
    let bm_pdf = dir.join("with_bookmarks.pdf");
    {
        let mut doc = lopdf::Document::load(&sample).unwrap();
        let pages = doc.get_pages();
        let p1 = pages[&1];
        let p2 = pages[&2];
        let p3 = pages[&3];

        let child_id = doc.add_object(lopdf::dictionary! {
            "Title" => lopdf::Object::string_literal("Section 1.1"),
            "Dest" => vec![lopdf::Object::Reference(p2), lopdf::Object::Name(b"Fit".to_vec())],
        });
        let item2_id = doc.add_object(lopdf::dictionary! {
            "Title" => lopdf::Object::string_literal("Chapter 2"),
            "A" => lopdf::dictionary! {
                "S" => "GoTo",
                "D" => vec![lopdf::Object::Reference(p3), lopdf::Object::Name(b"Fit".to_vec())],
            },
        });
        let item1_id = doc.add_object(lopdf::dictionary! {
            "Title" => lopdf::Object::string_literal("Chapter 1"),
            "Dest" => vec![lopdf::Object::Reference(p1), lopdf::Object::Name(b"Fit".to_vec())],
            "First" => child_id,
            "Last" => child_id,
            "Next" => item2_id,
        });
        let outlines_id = doc.add_object(lopdf::dictionary! {
            "Type" => "Outlines",
            "First" => item1_id,
            "Last" => item2_id,
            "Count" => 3,
        });
        let root_id = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        doc.get_object_mut(root_id)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Outlines", outlines_id);
        let mut f = std::fs::File::create(&bm_pdf).unwrap();
        doc.save_to(&mut f).unwrap();
    }
    let bookmarks = list_bookmarks(&bm_pdf).unwrap();
    assert_eq!(bookmarks.len(), 3);
    assert_eq!(bookmarks[0].title, "Chapter 1");
    assert_eq!(bookmarks[0].page_number, Some(1));
    assert_eq!(bookmarks[0].depth, 0);
    assert_eq!(bookmarks[1].title, "Section 1.1");
    assert_eq!(bookmarks[1].page_number, Some(2));
    assert_eq!(bookmarks[1].depth, 1);
    assert_eq!(bookmarks[2].title, "Chapter 2");
    assert_eq!(bookmarks[2].page_number, Some(3));
    assert_eq!(bookmarks[2].depth, 0);

    // 9. Form fields: empty on sample, then list + fill on AcroForm PDF
    assert!(list_form_fields(&sample).unwrap().is_empty());
    let form_pdf = dir.join("with_forms.pdf");
    {
        let mut doc = lopdf::Document::load(&sample).unwrap();
        let f_name = doc.add_object(lopdf::dictionary! {
            "FT" => "Tx",
            "T" => lopdf::Object::string_literal("full_name"),
            "V" => lopdf::Object::string_literal(""),
        });
        let f_agree = doc.add_object(lopdf::dictionary! {
            "FT" => "Btn",
            "T" => lopdf::Object::string_literal("agree_terms"),
            "V" => "Off",
        });
        let f_locked = doc.add_object(lopdf::dictionary! {
            "FT" => "Tx",
            "T" => lopdf::Object::string_literal("doc_id"),
            "V" => lopdf::Object::string_literal("LOCKED-001"),
            "Ff" => 1,
        });
        let acro_id = doc.add_object(lopdf::dictionary! {
            "Fields" => vec![
                lopdf::Object::Reference(f_name),
                lopdf::Object::Reference(f_agree),
                lopdf::Object::Reference(f_locked),
            ],
        });
        let root_id = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        doc.get_object_mut(root_id)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("AcroForm", acro_id);
        let mut f = std::fs::File::create(&form_pdf).unwrap();
        doc.save_to(&mut f).unwrap();
    }

    let fields = list_form_fields(&form_pdf).unwrap();
    assert_eq!(fields.len(), 3);
    assert_eq!(fields[0].name, "full_name");
    assert_eq!(fields[0].field_type, "text");
    assert!(!fields[0].read_only);
    assert_eq!(fields[1].name, "agree_terms");
    assert_eq!(fields[1].field_type, "button");
    assert_eq!(fields[2].name, "doc_id");
    assert!(fields[2].read_only);

    let mut values = HashMap::new();
    values.insert("full_name".to_string(), "Ada Lovelace".to_string());
    values.insert("agree_terms".to_string(), "yes".to_string());
    values.insert("doc_id".to_string(), "HACKED".to_string());

    let filled_pdf = dir.join("filled_forms.pdf");
    let updated = fill_form_fields(&form_pdf, &values, &filled_pdf).unwrap();
    assert_eq!(updated, 2, "read-only field should not be overwritten");

    let after_fields = list_form_fields(&filled_pdf).unwrap();
    assert_eq!(after_fields[0].value, "Ada Lovelace");
    assert_eq!(after_fields[1].value, "Yes");
    assert_eq!(after_fields[2].value, "LOCKED-001");

    // Verify /NeedAppearances true is set on /AcroForm
    let filled_doc = lopdf::Document::load(&filled_pdf).unwrap();
    let root_id = filled_doc
        .trailer
        .get(b"Root")
        .unwrap()
        .as_reference()
        .unwrap();
    let acro_ref = filled_doc
        .get_object(root_id)
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"AcroForm")
        .unwrap()
        .as_reference()
        .unwrap();
    let need_app = filled_doc
        .get_object(acro_ref)
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"NeedAppearances")
        .unwrap()
        .as_bool()
        .unwrap();
    assert!(need_app);

    // Verify editable document properties roundtrip (Ctrl+D)
    let meta_pdf = dir.join("meta_updated.pdf");
    update_metadata(
        &filled_pdf,
        Some("Q4 Executive Deck"),
        Some("Paperbat QA"),
        Some("Board Review"),
        Some("quarterly,slides,offline"),
        &meta_pdf,
    )
    .unwrap();
    let meta_info = inspect_pdf(&meta_pdf).unwrap();
    assert_eq!(meta_info.title.as_deref(), Some("Q4 Executive Deck"));
    assert_eq!(meta_info.author.as_deref(), Some("Paperbat QA"));
    assert_eq!(meta_info.subject.as_deref(), Some("Board Review"));

    // Verify TRUE content-stream redaction permanently strips underlying sensitive text
    let secret_pdf = dir.join("secret_src.pdf");
    create_sample_pdf(&secret_pdf, 1).unwrap();
    let with_secret = dir.join("with_secret.pdf");
    add_text_annotation(
        &secret_pdf,
        1,
        "CONFIDENTIAL_SSN_999_88_7777",
        0.10,
        0.45,
        14.0,
        RgbColor {
            r: 0.0,
            g: 0.0,
            b: 0.0,
        },
        &with_secret,
    )
    .unwrap();
    assert!(
        extract_text(&with_secret, Some(&[1]))
            .unwrap()
            .contains("CONFIDENTIAL_SSN_999_88_7777")
    );
    let truly_redacted = dir.join("truly_redacted.pdf");
    add_redact_rect(
        &with_secret,
        1,
        NormalizedRect {
            x: 0.05,
            y: 0.40,
            width: 0.85,
            height: 0.12,
        },
        &truly_redacted,
    )
    .unwrap();
    let after_redact_text = extract_text(&truly_redacted, Some(&[1])).unwrap();
    assert!(
        !after_redact_text.contains("CONFIDENTIAL_SSN_999_88_7777"),
        "Redacted text leaked in PDF content stream: {after_redact_text}"
    );
    // Unrelated text on page 1 outside the redacted band remains intact
    assert!(after_redact_text.contains("Paperbat"));

    // Verify pure-Rust Word (.docx) -> selectable PDF roundtrip
    let word_docx = dir.join("roundtrip.docx");
    export_to_docx(&secret_pdf, &word_docx).unwrap();
    let word_as_pdf = dir.join("word_opened.pdf");
    let word_pages = docx_to_pdf(&word_docx, &word_as_pdf).unwrap();
    assert!(word_pages >= 1);
    let word_text = extract_text(&word_as_pdf, None).unwrap();
    assert!(
        word_text.contains("Paperbat Sample"),
        "Word->PDF text missing: {word_text}"
    );
    let word_elems = inspect_page_elements(&word_as_pdf, 1).unwrap();
    assert!(
        !word_elems.text_blocks.is_empty(),
        "Converted Word PDF must expose selectable text blocks"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn kerning_line_merge_exact_widths_and_unified_edit_replace() {
    use lopdf::{
        Document, Object, Stream,
        content::{Content, Operation},
    };

    let dir = temp_dir("kerning_merge");
    let src_pdf = dir.join("kerning_toc.pdf");

    // Build a realistic Word-style PDF page with:
    // 1. Consecutive `Tj` ops without `Td` (`BAB II KAJIAN PUST` + `AKA`)
    // 2. Kerning-split `Tm` runs on one TOC line (`2.1.3 `, `A`, `sesmen `, `A`, `utentik dan `, `A`, `sesmen`)
    //    plus a far-right page number `7` at x=515
    // 3. Faux-bold duplicate draw (`DAFTAR ISI` drawn twice 0.35 pt apart)
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_times_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Times-Roman",
        "Encoding" => "WinAnsiEncoding",
    });
    let font_times_bold_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Times-Bold",
        "Encoding" => "WinAnsiEncoding",
    });
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! {
            "F1" => font_times_id,
            "F2" => font_times_bold_id,
        },
    });

    let ops = vec![
        Operation::new("BT", vec![]),
        // Line 1: Faux-bold duplicate draw of title
        Operation::new("Tf", vec!["F2".into(), 14.into()]),
        Operation::new(
            "Tm",
            vec![
                1.into(),
                0.into(),
                0.into(),
                1.into(),
                240.into(),
                760.into(),
            ],
        ),
        Operation::new("Tj", vec![Object::string_literal("DAFTAR ISI")]),
        Operation::new(
            "Tm",
            vec![
                1.into(),
                0.into(),
                0.into(),
                1.into(),
                240.35.into(),
                760.into(),
            ],
        ),
        Operation::new("Tj", vec![Object::string_literal("DAFTAR ISI")]),
        // Line 2: Two consecutive Tj ops with NO Td/Tm between them (must advance tm and merge!)
        Operation::new("Tf", vec!["F1".into(), 12.into()]),
        Operation::new(
            "Tm",
            vec![
                1.into(),
                0.into(),
                0.into(),
                1.into(),
                100.into(),
                700.into(),
            ],
        ),
        Operation::new("Tj", vec![Object::string_literal("BAB II KAJIAN PUST")]),
        Operation::new("Tj", vec![Object::string_literal("AKA")]),
        // Line 3: Word-style kerning splits + distant right-aligned TOC page number `7`
        Operation::new(
            "Tm",
            vec![
                1.into(),
                0.into(),
                0.into(),
                1.into(),
                115.into(),
                675.into(),
            ],
        ),
        Operation::new("Tj", vec![Object::string_literal("2.1.3")]),
        Operation::new(
            "Tm",
            vec![
                1.into(),
                0.into(),
                0.into(),
                1.into(),
                145.into(),
                675.into(),
            ],
        ),
        Operation::new("Tj", vec![Object::string_literal("A")]),
        Operation::new(
            "Tm",
            vec![
                1.into(),
                0.into(),
                0.into(),
                1.into(),
                153.5.into(),
                675.into(),
            ],
        ),
        Operation::new("Tj", vec![Object::string_literal("sesmen ")]),
        Operation::new(
            "Tm",
            vec![
                1.into(),
                0.into(),
                0.into(),
                1.into(),
                192.into(),
                675.into(),
            ],
        ),
        Operation::new("Tj", vec![Object::string_literal("A")]),
        Operation::new(
            "Tm",
            vec![
                1.into(),
                0.into(),
                0.into(),
                1.into(),
                200.5.into(),
                675.into(),
            ],
        ),
        Operation::new("Tj", vec![Object::string_literal("utentik dan ")]),
        Operation::new(
            "Tm",
            vec![
                1.into(),
                0.into(),
                0.into(),
                1.into(),
                258.into(),
                675.into(),
            ],
        ),
        Operation::new("Tj", vec![Object::string_literal("A")]),
        Operation::new(
            "Tm",
            vec![
                1.into(),
                0.into(),
                0.into(),
                1.into(),
                266.5.into(),
                675.into(),
            ],
        ),
        Operation::new("Tj", vec![Object::string_literal("sesmen Berbasis Proses")]),
        // Distant right column page number `7`
        Operation::new(
            "Tm",
            vec![
                1.into(),
                0.into(),
                0.into(),
                1.into(),
                515.into(),
                675.into(),
            ],
        ),
        Operation::new("Tj", vec![Object::string_literal("7")]),
        Operation::new("ET", vec![]),
    ];

    let content_bytes = Content { operations: ops }.encode().unwrap();
    let content_id = doc.add_object(Stream::new(dictionary! {}, content_bytes));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => resources_id,
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.save(&src_pdf).unwrap();

    // 1. Inspect: must merge cleanly into 4 non-overlapping blocks (NO double boxes!)
    let inspected = inspect_page_elements(&src_pdf, 1).unwrap();
    let texts: Vec<&str> = inspected
        .text_blocks
        .iter()
        .map(|b| b.text.as_str())
        .collect();
    assert_eq!(
        texts,
        vec![
            "DAFTAR ISI",
            "BAB II KAJIAN PUSTAKA",
            "2.1.3 Asesmen Autentik dan Asesmen Berbasis Proses",
            "7",
        ],
        "unexpected merged blocks: {texts:?}"
    );
    assert!(inspected.text_blocks[0].is_bold);
    assert_eq!(inspected.text_blocks[0].font_family, "serif");
    assert_eq!(inspected.text_blocks[0].op_indices.len(), 2);
    assert_eq!(inspected.text_blocks[1].op_indices.len(), 2);
    assert_eq!(inspected.text_blocks[2].op_indices.len(), 7);
    // Page number `7` must have a tight box (not an oversized 1.2em fallback)
    assert!(
        inspected.text_blocks[3].width * inspected.page_width_pt < 10.0,
        "digit box too wide: {} pt",
        inspected.text_blocks[3].width * inspected.page_width_pt
    );
    // Zero horizontal overlap between TOC title and page number `7`
    assert!(
        inspected.text_blocks[2].x + inspected.text_blocks[2].width < inspected.text_blocks[3].x
    );

    // 2. Edit the merged 7-op TOC line in-place: ALL 7 fragments must be cleanly replaced
    let edited_pdf = dir.join("kerning_edited.pdf");
    edit_text_block_in_place(
        &src_pdf,
        1,
        inspected.text_blocks[2].op_index,
        "2.1.3 Evaluasi Proses Pemrograman",
        None,
        None,
        None,
        None,
        false,
        &edited_pdf,
    )
    .unwrap();
    let after_edit = inspect_page_elements(&edited_pdf, 1).unwrap();
    let edited_texts: Vec<&str> = after_edit
        .text_blocks
        .iter()
        .map(|b| b.text.as_str())
        .collect();
    assert_eq!(
        edited_texts,
        vec![
            "DAFTAR ISI",
            "BAB II KAJIAN PUSTAKA",
            "2.1.3 Evaluasi Proses Pemrograman",
            "7",
        ],
        "leftover fragments after editing merged line: {edited_texts:?}"
    );

    // 3. Find & Replace across kerning-split word ("Asesmen" split as "A" + "sesmen")
    let fnr_pdf = dir.join("kerning_fnr.pdf");
    let replaced_count =
        find_and_replace_text(&src_pdf, "Asesmen", "Evaluasi", Some(1), &fnr_pdf).unwrap();
    assert_eq!(replaced_count, 2);
    let after_fnr = inspect_page_elements(&fnr_pdf, 1).unwrap();
    let fnr_line = after_fnr
        .text_blocks
        .iter()
        .find(|b| b.text.starts_with("2.1.3"))
        .expect("updated TOC line missing");
    assert_eq!(
        fnr_line.text,
        "2.1.3 Evaluasi Autentik dan Evaluasi Berbasis Proses"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Build a small PDF carrying every piece of document structure a merge must
/// preserve: a nested outline (reference, named and integer destinations),
/// AcroForm fields (one widget as a kid, one merged into the field), a named
/// destination, `/Info` metadata and an XMP `/Metadata` stream.
///
/// `variant` 1 uses the legacy catalog `/Dests` dictionary and points its
/// named destination at page 2; variant 2 uses a `/Names` -> `/Dests` name
/// tree with the same destination name pointing at page 3, so merging the two
/// exercises the name-collision path. Both carry a field called `name` and a
/// `/DR` font resource called `/Helv` backed by different font objects.
fn build_structured_pdf(path: &std::path::Path, variant: u32, page_count: u32) {
    use lopdf::{Document, Object, Stream, dictionary};

    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let base_font = if variant == 1 { "Helvetica" } else { "Courier" };
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => base_font,
    });
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "Helv" => font_id },
    });

    let mut page_ids = Vec::new();
    let mut kids = Vec::new();
    for _ in 0..page_count {
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => resources_id,
        });
        page_ids.push(page_id);
        kids.push(Object::Reference(page_id));
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Count" => page_count as i64, "Kids" => kids,
        }),
    );

    // --- AcroForm: duplicate `name` field plus one unique field per variant.
    let name_field_id = doc.new_object_id();
    if variant == 1 {
        let widget_id = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "Parent" => name_field_id,
            "Rect" => vec![50.into(), 700.into(), 250.into(), 720.into()],
            "DA" => Object::string_literal("/Helv 12 Tf 0 g"),
        });
        doc.objects.insert(
            name_field_id,
            Object::Dictionary(dictionary! {
                "FT" => "Tx",
                "T" => Object::string_literal("name"),
                "V" => Object::string_literal("Alice"),
                "Kids" => vec![Object::Reference(widget_id)],
            }),
        );
        doc.get_object_mut(page_ids[0])
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Annots", vec![Object::Reference(widget_id)]);
    } else {
        doc.objects.insert(
            name_field_id,
            Object::Dictionary(dictionary! {
                "Type" => "Annot", "Subtype" => "Widget",
                "FT" => "Tx",
                "T" => Object::string_literal("name"),
                "V" => Object::string_literal("Bob"),
                "Rect" => vec![50.into(), 700.into(), 250.into(), 720.into()],
                "DA" => Object::string_literal("/Helv 12 Tf 0 g"),
            }),
        );
        doc.get_object_mut(page_ids[0])
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Annots", vec![Object::Reference(name_field_id)]);
    }
    let unique_field_id = doc.add_object(dictionary! {
        "FT" => "Tx",
        "T" => Object::string_literal(format!("unique_{variant}")),
        "V" => Object::string_literal(format!("value-{variant}")),
    });
    let acro_id = doc.add_object(dictionary! {
        "Fields" => vec![
            Object::Reference(name_field_id),
            Object::Reference(unique_field_id),
        ],
        "NeedAppearances" => variant == 2,
        "SigFlags" => variant as i64,
        "DA" => Object::string_literal("/Helv 0 Tf 0 g"),
        "DR" => dictionary! { "Font" => dictionary! { "Helv" => font_id } },
    });

    // --- Outlines.
    let outlines_id = doc.new_object_id();
    let (first_id, last_id, outline_count) = if variant == 1 {
        let child_id = doc.new_object_id();
        let item2_id = doc.new_object_id();
        let item1_id = doc.add_object(dictionary! {
            "Title" => Object::string_literal("A1"),
            "Parent" => outlines_id,
            "Dest" => vec![Object::Reference(page_ids[0]), Object::Name(b"Fit".to_vec())],
            "First" => child_id, "Last" => child_id, "Count" => 1,
            "Next" => item2_id,
        });
        doc.objects.insert(
            child_id,
            Object::Dictionary(dictionary! {
                "Title" => Object::string_literal("A1.1"),
                "Parent" => item1_id,
                "Dest" => Object::string_literal("chap"),
            }),
        );
        doc.objects.insert(
            item2_id,
            Object::Dictionary(dictionary! {
                "Title" => Object::string_literal("A2"),
                "Parent" => outlines_id,
                "Prev" => item1_id,
                // GoTo action with an integer (0-based) page destination.
                "A" => dictionary! {
                    "S" => "GoTo",
                    "D" => vec![Object::Integer(1), Object::Name(b"Fit".to_vec())],
                },
            }),
        );
        (item1_id, item2_id, 3)
    } else {
        let item2_id = doc.new_object_id();
        let item3_id = doc.new_object_id();
        let item1_id = doc.add_object(dictionary! {
            "Title" => Object::string_literal("B1"),
            "Parent" => outlines_id,
            "Dest" => vec![Object::Reference(page_ids[1]), Object::Name(b"Fit".to_vec())],
            "Next" => item2_id,
        });
        doc.objects.insert(
            item2_id,
            Object::Dictionary(dictionary! {
                "Title" => Object::string_literal("B2"),
                "Parent" => outlines_id,
                "Prev" => item1_id,
                "Dest" => Object::string_literal("chap"),
                "Next" => item3_id,
            }),
        );
        doc.objects.insert(
            item3_id,
            Object::Dictionary(dictionary! {
                "Title" => Object::string_literal("B3"),
                "Parent" => outlines_id,
                "Prev" => item2_id,
                // Integer (0-based) page destination: first page of this file.
                "Dest" => vec![Object::Integer(0), Object::Name(b"Fit".to_vec())],
            }),
        );
        (item1_id, item3_id, 3)
    };
    doc.objects.insert(
        outlines_id,
        Object::Dictionary(dictionary! {
            "Type" => "Outlines",
            "First" => first_id, "Last" => last_id, "Count" => outline_count,
        }),
    );

    // --- Named destination "chap" (legacy /Dests vs /Names name tree).
    let dest_target = if variant == 1 {
        page_ids[1]
    } else {
        page_ids[2]
    };
    let dest_value = Object::Array(vec![
        Object::Reference(dest_target),
        Object::Name(b"Fit".to_vec()),
    ]);

    // --- Metadata: /Info plus XMP stream.
    let title = if variant == 1 {
        "First Doc"
    } else {
        "Second Doc"
    };
    let info_id = doc.add_object(dictionary! {
        "Title" => Object::string_literal(title),
        "Author" => Object::string_literal(format!("Author {variant}")),
    });
    let xmp = format!("<x:xmpmeta><rdf:Description dc:title=\"{title} XMP\"/></x:xmpmeta>");
    let metadata_id = doc.add_object(Stream::new(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        xmp.into_bytes(),
    ));

    let mut catalog = dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "Outlines" => outlines_id,
        "AcroForm" => acro_id,
        "Metadata" => metadata_id,
        "PageMode" => "UseOutlines",
        "Lang" => Object::string_literal("en"),
    };
    if variant == 1 {
        let mut dests = lopdf::Dictionary::new();
        dests.set("chap", dest_value);
        catalog.set("Dests", Object::Dictionary(dests));
    } else {
        catalog.set(
            "Names",
            dictionary! {
                "Dests" => dictionary! {
                    "Names" => vec![Object::string_literal("chap"), dest_value],
                },
            },
        );
    }
    let catalog_id = doc.add_object(catalog);
    doc.trailer.set("Root", catalog_id);
    doc.trailer.set("Info", info_id);

    let mut file = std::fs::File::create(path).unwrap();
    doc.save_to(&mut file).unwrap();
}

#[test]
fn external_bookmarks_do_not_start_local_chapters() {
    use lopdf::{Document, Object};

    let dir = temp_dir("external_bookmarks");
    let source = dir.join("book.pdf");
    create_sample_pdf(&source, 4).unwrap();
    let mut doc = Document::load(&source).unwrap();
    let pages = doc.get_pages();
    let outlines = doc.new_object_id();
    let remote = doc.new_object_id();
    let embedded = doc.new_object_id();
    let local = doc.new_object_id();

    // Both external destinations would also resolve in this document.
    let action = doc.add_object(dictionary! {
        "S" => "GoToR", "F" => Object::string_literal("other.pdf"),
        "D" => vec![Object::Integer(1), Object::Name(b"Fit".to_vec())],
    });
    doc.set_object(
        remote,
        dictionary! {
            "Title" => Object::string_literal("Remote"), "Parent" => outlines, "Next" => embedded,
            "A" => action,
        },
    );
    doc.set_object(embedded, dictionary! {
        "Title" => Object::string_literal("Embedded"), "Parent" => outlines, "Prev" => remote, "Next" => local,
        "A" => dictionary! {
            "S" => "GoToE", "T" => dictionary! { "R" => "C", "N" => Object::string_literal("extra.pdf") },
            "D" => "appendix",
        },
    });
    doc.set_object(local, dictionary! {
        "Title" => Object::string_literal("Chapter"), "Parent" => outlines, "Prev" => embedded,
        "A" => dictionary! { "S" => "GoTo", "D" => vec![Object::Reference(pages[&3]), Object::Name(b"Fit".to_vec())] },
    });
    doc.set_object(
        outlines,
        dictionary! {
            "Type" => "Outlines", "First" => remote, "Last" => local, "Count" => 3,
        },
    );
    let catalog = doc.catalog_mut().unwrap();
    catalog.set("Outlines", outlines);
    catalog.set(
        "Dests",
        dictionary! {
            "appendix" => vec![Object::Reference(pages[&4]), Object::Name(b"Fit".to_vec())],
        },
    );
    doc.save(&source).unwrap();

    let bookmarks = list_bookmarks(&source).unwrap();
    let destinations: Vec<_> = bookmarks
        .iter()
        .map(|b| (b.title.as_str(), b.page_number))
        .collect();
    let parts = pdf_core::split_pdf_by_bookmarks(&source, 0, &dir.join("parts")).unwrap();
    let ranges: Vec<_> = parts.iter().map(|p| (p.start_page, p.end_page)).collect();
    assert_eq!(
        destinations,
        [("Remote", None), ("Embedded", None), ("Chapter", Some(3))]
    );
    assert_eq!(ranges, [(1, 2), (3, 4)]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn merge_preserves_outlines_forms_and_metadata() {
    let dir = temp_dir("merge_structure");
    let a = dir.join("a.pdf");
    let b = dir.join("b.pdf");
    build_structured_pdf(&a, 1, 2);
    build_structured_pdf(&b, 2, 3);

    let merged = dir.join("merged.pdf");
    assert_eq!(merge_pdfs(&[a, b], &merged).unwrap(), 5);

    // Bookmarks from both files, in order, destinations shifted by the
    // 2 pages of the first file (reference, named and integer dests alike).
    let bookmarks = list_bookmarks(&merged).unwrap();
    let summary: Vec<(&str, Option<u32>, u32)> = bookmarks
        .iter()
        .map(|bm| (bm.title.as_str(), bm.page_number, bm.depth))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("A1", Some(1), 0),
            ("A1.1", Some(2), 1),
            ("A2", Some(2), 0),
            ("B1", Some(4), 0),
            ("B2", Some(5), 0),
            ("B3", Some(3), 0),
        ]
    );

    // Form fields from both files; the duplicate `name` is renamed, values kept.
    let fields = list_form_fields(&merged).unwrap();
    let summary: Vec<(&str, &str)> = fields
        .iter()
        .map(|f| (f.name.as_str(), f.value.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("name", "Alice"),
            ("unique_1", "value-1"),
            ("name (2)", "Bob"),
            ("unique_2", "value-2"),
        ]
    );

    // Metadata comes from the first document.
    let meta = inspect_pdf(&merged).unwrap();
    assert_eq!(meta.title.as_deref(), Some("First Doc"));
    assert_eq!(meta.author.as_deref(), Some("Author 1"));

    // Structural details a viewer relies on.
    let doc = lopdf::Document::load(&merged).unwrap();
    let root_id = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let catalog = doc.get_object(root_id).unwrap().as_dict().unwrap().clone();
    assert_eq!(
        catalog.get(b"PageMode").unwrap().as_name().unwrap(),
        b"UseOutlines"
    );

    // XMP stream carried over from the first document.
    let metadata_id = catalog.get(b"Metadata").unwrap().as_reference().unwrap();
    let xmp = doc
        .get_object(metadata_id)
        .unwrap()
        .as_stream()
        .unwrap()
        .decompressed_content()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&xmp).contains("First Doc XMP"),
        "xmp: {}",
        String::from_utf8_lossy(&xmp)
    );

    // Outline root: count covers both trees and the spliced top-level chain
    // is linked both ways with the new root as parent.
    let outlines_id = catalog.get(b"Outlines").unwrap().as_reference().unwrap();
    let outlines = doc.get_object(outlines_id).unwrap().as_dict().unwrap();
    assert_eq!(outlines.get(b"Count").unwrap().as_i64().unwrap(), 6);
    let mut chain = Vec::new();
    let mut current = outlines.get(b"First").unwrap().as_reference().ok();
    while let Some(id) = current {
        let item = doc.get_object(id).unwrap().as_dict().unwrap();
        assert_eq!(
            item.get(b"Parent").unwrap().as_reference().unwrap(),
            outlines_id
        );
        chain.push(id);
        current = item.get(b"Next").ok().and_then(|o| o.as_reference().ok());
    }
    assert_eq!(chain.len(), 5, "top-level outline items");
    assert_eq!(
        outlines.get(b"Last").unwrap().as_reference().unwrap(),
        *chain.last().unwrap()
    );
    for pair in chain.windows(2) {
        let next_item = doc.get_object(pair[1]).unwrap().as_dict().unwrap();
        assert_eq!(
            next_item.get(b"Prev").unwrap().as_reference().unwrap(),
            pair[0]
        );
    }

    // Named destinations: first file keeps `chap`, the colliding second one
    // is renamed and both point at the right merged pages.
    let pages = doc.get_pages();
    let page_number_of = |dest: &lopdf::Object| {
        let arr = dest.as_array().unwrap();
        let page_id = arr[0].as_reference().unwrap();
        pages
            .iter()
            .find(|(_, id)| **id == page_id)
            .map(|(num, _)| *num)
            .unwrap()
    };
    let dests = catalog.get(b"Dests").unwrap().as_dict().unwrap();
    assert_eq!(page_number_of(dests.get(b"chap").unwrap()), 2);
    assert_eq!(page_number_of(dests.get(b"chap-2").unwrap()), 5);

    // AcroForm: flags combined, both /DR fonts present (the second renamed),
    // and the renamed field's /DA points at its renamed font resource.
    let acro_id = catalog.get(b"AcroForm").unwrap().as_reference().unwrap();
    let acro = doc.get_object(acro_id).unwrap().as_dict().unwrap();
    assert!(acro.get(b"NeedAppearances").unwrap().as_bool().unwrap());
    assert_eq!(acro.get(b"SigFlags").unwrap().as_i64().unwrap(), 3);
    let dr_fonts = acro
        .get(b"DR")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Font")
        .unwrap()
        .as_dict()
        .unwrap();
    assert!(dr_fonts.has(b"Helv"));
    assert!(dr_fonts.has(b"Helv-2"));
    let field_refs = acro.get(b"Fields").unwrap().as_array().unwrap();
    let renamed = field_refs
        .iter()
        .filter_map(|f| f.as_reference().ok())
        .filter_map(|id| doc.get_object(id).ok().and_then(|o| o.as_dict().ok()))
        .find(|d| {
            d.get(b"T")
                .ok()
                .and_then(|t| t.as_str().ok())
                .is_some_and(|t| t == b"name (2)")
        })
        .expect("renamed duplicate field");
    let da = renamed.get(b"DA").unwrap().as_str().unwrap();
    assert!(
        String::from_utf8_lossy(da).contains("/Helv-2"),
        "DA: {}",
        String::from_utf8_lossy(da)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn merge_preserves_structure_from_later_and_single_inputs() {
    let dir = temp_dir("merge_structure_later");
    let plain = dir.join("plain.pdf");
    create_sample_pdf(&plain, 1).unwrap();
    let structured = dir.join("structured.pdf");
    build_structured_pdf(&structured, 2, 3);

    // Structure that only exists in the second input still survives, with
    // destinations shifted by the plain first file's single page. The first
    // file's metadata wins.
    let merged = dir.join("merged.pdf");
    assert_eq!(
        merge_pdfs(&[plain, structured.clone()], &merged).unwrap(),
        4
    );
    let bookmarks = list_bookmarks(&merged).unwrap();
    let summary: Vec<(&str, Option<u32>)> = bookmarks
        .iter()
        .map(|bm| (bm.title.as_str(), bm.page_number))
        .collect();
    assert_eq!(
        summary,
        vec![("B1", Some(3)), ("B2", Some(4)), ("B3", Some(2))]
    );
    let fields = list_form_fields(&merged).unwrap();
    let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, vec!["name", "unique_2"]);
    assert_eq!(
        inspect_pdf(&merged).unwrap().title.as_deref(),
        Some("Paperbat Sample Document")
    );

    // Merging a single structured file keeps everything as it was.
    let single = dir.join("single.pdf");
    assert_eq!(merge_pdfs(&[structured], &single).unwrap(), 3);
    assert_eq!(list_bookmarks(&single).unwrap().len(), 3);
    assert_eq!(list_form_fields(&single).unwrap().len(), 2);
    assert_eq!(
        inspect_pdf(&single).unwrap().title.as_deref(),
        Some("Second Doc")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ocr_language_validation_uses_installed_languages() {
    use pdf_core::{
        OcrStatus, ocr_engine_supports_language, parse_tesseract_langs, parse_windows_ocr_langs,
        resolve_tesseract_language,
    };

    // Engine listings parse into installed codes, header/duplicates dropped,
    // `osd` kept as Tesseract reports it.
    let tess = parse_tesseract_langs(
        "List of available languages in \"/usr/share/tesseract-ocr/5/tessdata/\":\nara\neng\nosd\neng\n",
    );
    assert_eq!(tess, vec!["ara", "eng", "osd"]);
    let win = parse_windows_ocr_langs("en-US\r\nar-SA\n\nen-US\n");
    assert_eq!(win, vec!["en-US", "ar-SA"]);

    // Early validation: installed codes (any spelling) pass, others fail
    // before an engine ever runs.
    assert!(ocr_engine_supports_language("tesseract", &tess, "ar-EG+en"));
    assert!(ocr_engine_supports_language("tesseract", &tess, "auto"));
    assert!(!ocr_engine_supports_language("tesseract", &tess, "fra"));
    assert!(ocr_engine_supports_language("windows", &win, "ara"));
    assert!(!ocr_engine_supports_language("windows", &win, "ara+eng"));
    assert!(ocr_engine_supports_language("ocrs", &["eng".into()], "fra"));
    assert!(!ocr_engine_supports_language("ocrs", &["eng".into()], "ara"));

    // Tesseract `auto` without `eng` resolves to the first installed
    // recognition language instead of failing on missing `eng` data.
    assert_eq!(
        resolve_tesseract_language(&["ara".into(), "osd".into()], "auto"),
        "ara"
    );

    // Status JSON from before `engine_languages` still deserializes.
    let old: OcrStatus = serde_json::from_str(
        r#"{"available":true,"engines":["tesseract"],"default_engine":"tesseract","languages":["eng"]}"#,
    )
    .unwrap();
    assert!(old.engine_languages.is_empty());
}

#[test]
fn bengali_conjunct_text_create_edit_and_render_roundtrip() {
    let fonts = pdf_core::list_system_fonts();
    let preferred = [
        "Noto Sans Bengali",
        "Noto Serif Bengali",
        "Nirmala UI",
        "Vrinda",
        "Shonar Bangla",
    ]
    .into_iter()
    .find(|name| fonts.iter().any(|f| f.family == *name));
    let Some(preferred) = preferred else {
        // Font shaping is tested independently with an OFL font fixture in fonts::bengali.
        // Public API uses real installed fonts; do not make platform CI install a font.
        eprintln!("Skipping installed-font integration test: no known Bengali font");
        return;
    };
    let dir = temp_dir("bengali_edit");
    let input = dir.join("input.pdf");
    let added = dir.join("added.pdf");
    let edited = dir.join("edited.pdf");
    let added_text = "ক্ষিত্র জ্ঞান শ্রদ্ধা কি কো চাঁদ ১২৩।";
    let replacement = "বাংলা যুক্তাক্ষর র্কি ক্\u{200c}ষ ক্\u{200d}ষ";
    create_sample_pdf(&input, 1).unwrap();
    pdf_core::add_text_annotation_styled(
        &input,
        1,
        added_text,
        0.1,
        0.7,
        24.0,
        preferred,
        false,
        false,
        false,
        false,
        RgbColor {
            r: 0.0,
            g: 0.0,
            b: 0.0,
        },
        &added,
    )
    .unwrap();
    let text = extract_text(&added, None).unwrap();
    assert!(text.contains(added_text), "added text: {text:?}");
    let mut inspected = inspect_page_elements(&added, 1).unwrap();
    let block = inspected
        .text_blocks
        .iter()
        .find(|b| b.text == added_text)
        .expect("full Bengali line should be editable");
    assert!(
        block.font_name.to_ascii_lowercase().contains("bengali")
            || preferred == "Nirmala UI"
            || preferred == "Vrinda"
            || preferred == "Shonar Bangla",
        "unexpected font: {}",
        block.font_name
    );
    pdf_core::edit_text_block_styled(
        &added,
        1,
        block.op_index,
        replacement,
        &pdf_core::TextEditStyle::default(),
        &edited,
    )
    .unwrap();
    let text = extract_text(&edited, None).unwrap();
    assert!(text.contains(replacement), "edited text: {text:?}");
    assert!(
        !text.contains(added_text),
        "original text remains after replacement"
    );
    inspected = inspect_page_elements(&edited, 1).unwrap();
    assert!(inspected.text_blocks.iter().any(|b| b.text == replacement));
    let rendered = render_page_png(&edited, 1, 1.5).unwrap();
    assert!(!rendered.png_bytes.is_empty());
}

#[test]
fn reposition_image_keeps_other_content_and_moves_only_selected_instance() {
    let dir = temp_dir("move_image");
    let original = dir.join("original.pdf");
    let png = dir.join("image.png");
    let first = dir.join("first.pdf");
    let second = dir.join("second.pdf");
    let output = dir.join("moved.pdf");
    create_sample_pdf(&original, 1).unwrap();
    RgbaImage::from_pixel(50, 30, Rgba([255, 0, 0, 255]))
        .save(&png)
        .unwrap();
    let a = NormalizedRect {
        x: 0.1,
        y: 0.25,
        width: 0.2,
        height: 0.15,
    };
    let b = NormalizedRect {
        x: 0.6,
        y: 0.6,
        width: 0.2,
        height: 0.15,
    };
    insert_image_on_page(&original, 1, &png, a, &first).unwrap();
    insert_image_on_page(&first, 1, &png, b, &second).unwrap();
    let before = inspect_page_elements(&second, 1).unwrap();
    assert_eq!(before.image_blocks.len(), 2);
    let selected = before
        .image_blocks
        .iter()
        .find(|img| (img.x - 0.1).abs() < 0.01)
        .unwrap();
    let other = before
        .image_blocks
        .iter()
        .find(|img| img.op_index != selected.op_index)
        .unwrap();
    let target = NormalizedRect {
        x: 0.3,
        y: 0.4,
        width: 0.25,
        height: 0.2,
    };
    pdf_core::reposition_pdf_image(&second, 1, selected.op_index, target, &output).unwrap();
    let after = inspect_page_elements(&output, 1).unwrap();
    assert_eq!(after.image_blocks.len(), 2);
    let moved = after
        .image_blocks
        .iter()
        .find(|img| (img.x - target.x).abs() < 0.01)
        .unwrap();
    assert!((moved.y - target.y).abs() < 0.01);
    assert!((moved.width - target.width).abs() < 0.01);
    assert!((moved.height - target.height).abs() < 0.01);
    assert!(
        after
            .image_blocks
            .iter()
            .any(|img| (img.x - other.x).abs() < 0.01
                && (img.y - other.y).abs() < 0.01
                && (img.width - other.width).abs() < 0.01
                && (img.height - other.height).abs() < 0.01)
    );
    assert_eq!(
        extract_text(&second, None).unwrap(),
        extract_text(&output, None).unwrap()
    );
    let rendered = render_page_png(&output, 1, 1.0).unwrap();
    let image = image::load_from_memory(&rendered.png_bytes)
        .unwrap()
        .to_rgb8();
    let moved_center = image.get_pixel(
        (rendered.width as f32 * 0.4) as u32,
        (rendered.height as f32 * 0.5) as u32,
    );
    assert!(moved_center[0] > 220 && moved_center[1] < 40 && moved_center[2] < 40);
    let old_center = image.get_pixel(
        (rendered.width as f32 * 0.2) as u32,
        (rendered.height as f32 * 0.32) as u32,
    );
    assert!(old_center[1] > 220 && old_center[2] > 220);
    let copied = dir.join("copied.pdf");
    let copy_rect = NormalizedRect {
        x: 0.05,
        y: 0.75,
        width: target.width,
        height: target.height,
    };
    pdf_core::transform_pdf_object(
        &output,
        1,
        pdf_core::EditableObjectKind::Image,
        moved.op_index,
        copy_rect,
        true,
        &copied,
    )
    .unwrap();
    let copy_info = inspect_page_elements(&copied, 1).unwrap();
    assert_eq!(copy_info.image_blocks.len(), 3);
    let copy_img = rgb_page(&copied, 1);
    for rect in [target, copy_rect, b] {
        let p = copy_img.get_pixel(
            ((rect.x + rect.width / 2.0) * copy_img.width() as f32) as u32,
            ((rect.y + rect.height / 2.0) * copy_img.height() as f32) as u32,
        );
        assert!(p[0] > 220 && p[1] < 40 && p[2] < 40);
    }
    let bad = NormalizedRect { x: 0.95, ..target };
    assert!(pdf_core::reposition_pdf_image(&second, 1, selected.op_index, bad, &output).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

fn object_fixture(path: &std::path::Path, contents: &[u8]) {
    create_sample_pdf(path, 2).unwrap();
    let mut doc = lopdf::Document::load(path).unwrap();
    let stream = doc.add_object(lopdf::Stream::new(
        lopdf::Dictionary::new(),
        contents.to_vec(),
    ));
    // Deliberately share the page contents across two pages.
    for id in doc.get_pages().values() {
        doc.get_dictionary_mut(*id).unwrap().set("Contents", stream);
    }
    doc.save(path).unwrap();
}

// Two pages share their original content stream and image resource. /Mask is a
// page-space transparency group rather than an image-local /SMask.
fn masked_image_fixture(path: &std::path::Path, contents: &[u8]) {
    object_fixture(path, contents);
    let mut doc = lopdf::Document::load(path).unwrap();
    let image_id = doc.add_object(lopdf::Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image",
            "Width" => 2, "Height" => 2,
            "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
        },
        [255, 0, 0].repeat(4),
    ));
    let mask_id = doc.add_object(lopdf::Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![100.into(), 100.into(), 500.into(), 700.into()],
            "Group" => dictionary! { "S" => "Transparency", "CS" => "DeviceRGB" },
            "Resources" => dictionary! {},
        },
        b"1 g 120 500 40 80 re f".to_vec(),
    ));
    for id in doc.get_pages().values() {
        let page = doc.get_dictionary_mut(*id).unwrap();
        page.set(
            "CropBox",
            vec![100.into(), 100.into(), 500.into(), 700.into()],
        );
        page.set(
            "Resources",
            dictionary! {
                "XObject" => dictionary! { "Im0" => image_id },
                "ExtGState" => dictionary! {
                    "Mask" => dictionary! {
                        "Type" => "ExtGState",
                        "SMask" => dictionary! { "S" => "Alpha", "G" => mask_id },
                    },
                },
            },
        );
    }
    doc.save(path).unwrap();
}

#[test]
fn editable_image_rejects_external_soft_mask_and_preserves_safe_instance() {
    use pdf_core::{EditableObjectKind, transform_pdf_object};
    let dir = temp_dir("object_masked_image");
    let original = dir.join("original.pdf");
    let output = dir.join("output.pdf");
    let rejected = dir.join("rejected.pdf");
    masked_image_fixture(
        &original,
        b"q /Mask gs 100 0 0 80 120 500 cm /Im0 Do Q\nq 100 0 0 80 320 360 cm /Im0 Do Q",
    );
    let before = inspect_page_elements(&original, 1).unwrap();
    assert_eq!(before.image_blocks.len(), 2);
    let masked = &before.image_blocks[0];
    let safe = &before.image_blocks[1];

    // Confirm the mask actually clips this drawing in the renderer; its two
    // image uses share the same pixels, but only the upper one is masked.
    let original_img = rgb_page(&original, 1);
    let pixel_at_pdf = |x: u32, y: u32| {
        *original_img.get_pixel(
            ((x - 100) * original_img.width()) / 400,
            ((700 - y) * original_img.height()) / 600,
        )
    };
    assert_eq!(pixel_at_pdf(140, 540).0, [255, 0, 0]);
    assert_eq!(pixel_at_pdf(200, 540).0, [255, 255, 255]);
    assert_eq!(pixel_at_pdf(370, 400).0, [255, 0, 0]);
    assert!(
        !masked.can_transform,
        "external soft mask is fixed to its original location"
    );
    assert!(safe.can_transform, "Q restored the unmasked graphics state");
    let target = NormalizedRect {
        x: 0.55,
        y: 0.75,
        width: safe.width,
        height: safe.height,
    };
    for duplicate in [false, true] {
        assert!(
            transform_pdf_object(
                &original,
                1,
                EditableObjectKind::Image,
                masked.op_index,
                target,
                duplicate,
                &rejected,
            )
            .is_err()
        );
        assert!(!rejected.exists());
    }
    transform_pdf_object(
        &original,
        1,
        EditableObjectKind::Image,
        safe.op_index,
        target,
        false,
        &output,
    )
    .unwrap();
    let after = inspect_page_elements(&output, 1).unwrap();
    assert!(!after.image_blocks[0].can_transform);
    assert!(after.image_blocks[1].can_transform);
    let moved_img = rgb_page(&output, 1);
    // Upper, masked drawing must remain pixel-identical.
    for y in 0..original_img.height() / 3 {
        for x in 0..original_img.width() {
            assert_eq!(original_img.get_pixel(x, y), moved_img.get_pixel(x, y));
        }
    }
    assert_eq!(rgb_page(&original, 2), rgb_page(&output, 2));
    let copied = dir.join("copied.pdf");
    let copy_target = NormalizedRect {
        x: 0.1,
        y: 0.55,
        ..target
    };
    transform_pdf_object(
        &output,
        1,
        EditableObjectKind::Image,
        after.image_blocks[1].op_index,
        copy_target,
        true,
        &copied,
    )
    .unwrap();
    let copied_img = rgb_page(&copied, 1);
    for rect in [target, copy_target] {
        let pixel = copied_img.get_pixel(
            ((rect.x + rect.width / 2.0) * copied_img.width() as f32) as u32,
            ((rect.y + rect.height / 2.0) * copied_img.height() as f32) as u32,
        );
        assert_eq!(pixel.0, [255, 0, 0]);
    }
    assert_eq!(rgb_page(&original, 2), rgb_page(&copied, 2));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn editable_image_rejects_crop_clipped_bounds_on_rotated_page() {
    use pdf_core::{EditableObjectKind, transform_pdf_object};
    let dir = temp_dir("object_crop_image");
    let original = dir.join("original.pdf");
    let rejected = dir.join("rejected.pdf");
    let output = dir.join("output.pdf");
    masked_image_fixture(
        &original,
        b"q 100 0 0 80 50 220 cm /Im0 Do Q\nq 100 0 0 80 320 360 cm /Im0 Do Q",
    );
    let mut doc = lopdf::Document::load(&original).unwrap();
    let page = doc.get_pages()[&1];
    doc.get_dictionary_mut(page).unwrap().set("Rotate", 90);
    doc.save(&original).unwrap();
    let before = inspect_page_elements(&original, 1).unwrap();
    assert_eq!(before.image_blocks.len(), 2);
    let partial = &before.image_blocks[0];
    let safe = &before.image_blocks[1];
    // Actual source width of 100 pt is cropped to 50 pt; exposing that
    // clamped overlay as a transform target would distort the source image.
    assert_rect_close(
        NormalizedRect {
            x: partial.x,
            y: partial.y,
            width: partial.width,
            height: partial.height,
        },
        NormalizedRect {
            x: 0.2,
            y: 0.0,
            width: 80.0 / 600.0,
            height: 50.0 / 400.0,
        },
        0.002,
    );
    let original_img = rgb_page(&original, 1);
    assert_eq!(
        original_img
            .get_pixel(
                (original_img.width() as f32 * 0.26) as u32,
                (original_img.height() as f32 * 0.06) as u32,
            )
            .0,
        [255, 0, 0]
    );
    assert!(
        !partial.can_transform,
        "a clamped overlay cannot preserve the image's full extent"
    );
    assert!(safe.can_transform);
    let target = NormalizedRect {
        x: 0.7,
        y: 0.2,
        width: safe.width,
        height: safe.height,
    };
    for duplicate in [false, true] {
        assert!(
            transform_pdf_object(
                &original,
                1,
                EditableObjectKind::Image,
                partial.op_index,
                target,
                duplicate,
                &rejected,
            )
            .is_err()
        );
        assert!(!rejected.exists());
    }
    transform_pdf_object(
        &original,
        1,
        EditableObjectKind::Image,
        safe.op_index,
        target,
        false,
        &output,
    )
    .unwrap();
    let moved_img = rgb_page(&output, 1);
    // Crop-bound image stays untouched. The other image moved as requested.
    for y in 0..original_img.height() / 7 {
        for x in 0..original_img.width() {
            assert_eq!(original_img.get_pixel(x, y), moved_img.get_pixel(x, y));
        }
    }
    let after = inspect_page_elements(&output, 1).unwrap();
    assert!(!after.image_blocks[0].can_transform);
    let moved = &after.image_blocks[1];
    assert!(moved.can_transform);
    assert_rect_close(
        NormalizedRect {
            x: moved.x,
            y: moved.y,
            width: moved.width,
            height: moved.height,
        },
        target,
        0.002,
    );
    assert_eq!(
        moved_img
            .get_pixel(
                ((target.x + target.width / 2.0) * moved_img.width() as f32) as u32,
                ((target.y + target.height / 2.0) * moved_img.height() as f32) as u32,
            )
            .0,
        [255, 0, 0]
    );
    assert_eq!(rgb_page(&original, 2), rgb_page(&output, 2));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn editable_image_uses_nearest_resources_not_shadowed_ancestor_xobjects() {
    use pdf_core::{EditableObjectKind, transform_pdf_object};
    let dir = temp_dir("object_inherited_image");
    let original = dir.join("original.pdf");
    let moved = dir.join("moved.pdf");
    masked_image_fixture(&original, b"q 100 0 0 80 120 500 cm /Im0 Do Q");
    let mut doc = lopdf::Document::load(&original).unwrap();
    let pages = doc.get_pages();
    let first = pages[&1];
    let second = pages[&2];
    let parent = doc
        .get_dictionary(first)
        .unwrap()
        .get(b"Parent")
        .unwrap()
        .as_reference()
        .unwrap();
    let inherited = doc
        .get_dictionary_mut(first)
        .unwrap()
        .remove(b"Resources")
        .unwrap();
    let inherited_id = doc.add_object(inherited);
    doc.get_dictionary_mut(parent)
        .unwrap()
        .set("Resources", inherited_id);
    // Page 2 legally overrides the complete inherited resource dictionary.
    // Its /Im0 references a Form, not the ancestor's Image. The shared content
    // stream therefore renders red on page 1 and green on page 2.
    let form = doc.add_object(lopdf::Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()],
            "Resources" => dictionary! {},
        },
        b"0 1 0 rg 0 0 1 1 re f".to_vec(),
    ));
    doc.get_dictionary_mut(second).unwrap().set(
        "Resources",
        dictionary! {
            "XObject" => dictionary! { "Im0" => form },
        },
    );
    doc.save(&original).unwrap();
    let red = rgb_page(&original, 1);
    let green = rgb_page(&original, 2);
    assert!(color_bounds(&red, 0).is_some());
    assert!(color_bounds(&green, 1).is_some());
    let inherited = inspect_page_elements(&original, 1).unwrap();
    assert_eq!(inherited.image_blocks.len(), 1);
    let selected = &inherited.image_blocks[0];
    assert!(selected.can_transform);
    assert!(
        inspect_page_elements(&original, 2)
            .unwrap()
            .image_blocks
            .is_empty()
    );
    let target = NormalizedRect {
        x: 0.6,
        y: 0.65,
        width: selected.width,
        height: selected.height,
    };
    assert!(
        transform_pdf_object(
            &original,
            2,
            EditableObjectKind::Image,
            selected.op_index,
            target,
            false,
            &moved,
        )
        .is_err()
    );
    assert!(!moved.exists());
    transform_pdf_object(
        &original,
        1,
        EditableObjectKind::Image,
        selected.op_index,
        target,
        false,
        &moved,
    )
    .unwrap();
    assert_rect_close(
        color_bounds(&rgb_page(&moved, 1), 0).unwrap(),
        target,
        0.004,
    );
    assert_eq!(rgb_page(&moved, 2), green);
    let _ = std::fs::remove_dir_all(&dir);
}

fn rgb_page(path: &std::path::Path, page: u32) -> image::RgbImage {
    image::load_from_memory(&render_page_png(path, page, 1.0).unwrap().png_bytes)
        .unwrap()
        .to_rgb8()
}

fn color_bounds(img: &image::RgbImage, channel: usize) -> Option<NormalizedRect> {
    let (mut left, mut top, mut right, mut bottom) = (img.width(), img.height(), 0, 0);
    for (x, y, pixel) in img.enumerate_pixels() {
        if pixel[channel] > 170 && (0..3).filter(|i| *i != channel).all(|i| pixel[i] < 100) {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    (right > left && bottom > top).then(|| NormalizedRect {
        x: left as f32 / img.width() as f32,
        y: top as f32 / img.height() as f32,
        width: (right - left) as f32 / img.width() as f32,
        height: (bottom - top) as f32 / img.height() as f32,
    })
}

fn assert_rect_close(a: NormalizedRect, b: NormalizedRect, tolerance: f32) {
    for (left, right) in [
        (a.x, b.x),
        (a.y, b.y),
        (a.width, b.width),
        (a.height, b.height),
    ] {
        assert!(
            (left - right).abs() <= tolerance,
            "{a:?} differs from {b:?}"
        );
    }
}

#[test]
fn editable_text_object_transform_and_duplicate_preserve_original_glyphs_and_other_lines() {
    use pdf_core::{EditableObjectKind, transform_pdf_object};
    let dir = temp_dir("object_text");
    let original = dir.join("original.pdf");
    let moved = dir.join("moved.pdf");
    let duplicated = dir.join("duplicated.pdf");
    object_fixture(&original, b"BT /F1 20 Tf 30 TL 0 0 1 rg 60 730 Td (FIRST) Tj 1 0 0 rg 2 0 (MOVE) \" 0 0 1 rg [-10000 (NEAR)] TJ T* (KEEP) Tj ET\n0 1 0 rg 50 250 100 50 re f");
    let before = inspect_page_elements(&original, 1).unwrap();
    let block = before
        .text_blocks
        .iter()
        .find(|t| t.text == "MOVE")
        .unwrap();
    assert!(block.can_transform);
    let target = NormalizedRect {
        x: block.x + 0.3,
        y: block.y + 0.15,
        width: block.width * 1.5,
        height: block.height * 1.5,
    };
    transform_pdf_object(
        &original,
        1,
        EditableObjectKind::Text,
        block.op_index,
        target,
        false,
        &moved,
    )
    .unwrap();
    let before_img = rgb_page(&original, 1);
    let moved_img = rgb_page(&moved, 1);
    let before_red = color_bounds(&before_img, 0).unwrap();
    let moved_red = color_bounds(&moved_img, 0).unwrap();
    // Glyph bounds differ from typographic bounds, so check the affine mapping of actual pixels.
    let expected = NormalizedRect {
        x: target.x + (before_red.x - block.x) * 1.5,
        y: target.y + (before_red.y - block.y) * 1.5,
        width: before_red.width * 1.5,
        height: before_red.height * 1.5,
    };
    assert_rect_close(moved_red, expected, 0.008);
    let blue_mask = |img: &image::RgbImage| {
        img.pixels()
            .map(|p| p[2] > 170 && p[0] < 100 && p[1] < 100)
            .collect::<Vec<_>>()
    };
    assert_eq!(blue_mask(&before_img), blue_mask(&moved_img));
    assert_eq!(color_bounds(&before_img, 1), color_bounds(&moved_img, 1));
    assert_eq!(rgb_page(&original, 2), rgb_page(&moved, 2));
    let after = inspect_page_elements(&moved, 1).unwrap();
    let moved_block = after.text_blocks.iter().find(|t| t.text == "MOVE").unwrap();
    assert!(moved_block.can_transform);
    assert_rect_close(
        NormalizedRect {
            x: moved_block.x,
            y: moved_block.y,
            width: moved_block.width,
            height: moved_block.height,
        },
        target,
        0.01,
    );
    let duplicate_target = NormalizedRect {
        x: 0.1,
        y: 0.8,
        ..target
    };
    transform_pdf_object(
        &moved,
        1,
        EditableObjectKind::Text,
        moved_block.op_index,
        duplicate_target,
        true,
        &duplicated,
    )
    .unwrap();
    let copy_info = inspect_page_elements(&duplicated, 1).unwrap();
    assert_eq!(
        copy_info
            .text_blocks
            .iter()
            .filter(|t| t.text == "MOVE")
            .count(),
        2
    );
    assert_eq!(
        copy_info
            .text_blocks
            .iter()
            .filter(|t| t.text == "KEEP")
            .count(),
        1
    );
    assert_eq!(
        copy_info
            .text_blocks
            .iter()
            .filter(|t| t.text == "NEAR")
            .count(),
        1
    );
    let copied_img = rgb_page(&duplicated, 1);
    assert_eq!(blue_mask(&copied_img), blue_mask(&before_img));
    // Both original and relocated copy contain red glyph pixels.
    for rect in [target, duplicate_target] {
        assert!(copied_img.enumerate_pixels().any(|(x, y, p)| {
            let x = x as f32 / copied_img.width() as f32;
            let y = y as f32 / copied_img.height() as f32;
            x >= rect.x
                && x <= rect.x + rect.width
                && y >= rect.y
                && y <= rect.y + rect.height
                && p[0] > 170
                && p[1] < 100
                && p[2] < 100
        }));
    }
    assert_eq!(rgb_page(&original, 2), rgb_page(&duplicated, 2));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn editable_shape_object_transform_and_duplicate_reject_compound_and_clipped_paths() {
    use pdf_core::{EditableObjectKind, transform_pdf_object};
    let dir = temp_dir("object_shape");
    let original = dir.join("original.pdf");
    let moved = dir.join("moved.pdf");
    let duplicated = dir.join("duplicated.pdf");
    object_fixture(&original, b"q 2 0 0 2 20 30 cm 1 0 0 rg 20 260 40 30 re f Q\n0 0 1 rg 250 600 m 300 650 l 350 600 l h f\n0 1 0 rg 40 200 30 30 re 80 200 30 30 re f\nq 10 10 50 50 re W n 0 0 0 rg 15 15 10 10 re f Q");
    let before = inspect_page_elements(&original, 1).unwrap();
    assert_eq!(before.shape_blocks.len(), 2);
    let target = NormalizedRect {
        x: 0.4,
        y: 0.4,
        width: 0.2,
        height: 0.15,
    };
    transform_pdf_object(
        &original,
        1,
        EditableObjectKind::Shape,
        before.shape_blocks[0].op_index,
        target,
        false,
        &moved,
    )
    .unwrap();
    let original_img = rgb_page(&original, 1);
    let moved_img = rgb_page(&moved, 1);
    assert_rect_close(color_bounds(&moved_img, 0).unwrap(), target, 0.004);
    assert_eq!(color_bounds(&original_img, 1), color_bounds(&moved_img, 1));
    assert_eq!(color_bounds(&original_img, 2), color_bounds(&moved_img, 2));
    assert_eq!(rgb_page(&original, 2), rgb_page(&moved, 2));
    let after = inspect_page_elements(&moved, 1).unwrap();
    let selected = after
        .shape_blocks
        .iter()
        .find(|s| (s.x - target.x).abs() < 0.01)
        .unwrap();
    let duplicate_target = NormalizedRect {
        x: 0.7,
        y: 0.55,
        ..target
    };
    transform_pdf_object(
        &moved,
        1,
        EditableObjectKind::Shape,
        selected.op_index,
        duplicate_target,
        true,
        &duplicated,
    )
    .unwrap();
    let copy_info = inspect_page_elements(&duplicated, 1).unwrap();
    assert_eq!(copy_info.shape_blocks.len(), 3);
    let copy_img = rgb_page(&duplicated, 1);
    for rect in [target, duplicate_target] {
        let p = copy_img.get_pixel(
            ((rect.x + rect.width / 2.0) * copy_img.width() as f32) as u32,
            ((rect.y + rect.height / 2.0) * copy_img.height() as f32) as u32,
        );
        assert!(p[0] > 220 && p[1] < 40 && p[2] < 40);
    }
    let doc = lopdf::Document::load(&original).unwrap();
    let id = doc.get_pages()[&1];
    let compound_index = doc
        .get_and_decode_page_content(id)
        .unwrap()
        .operations
        .iter()
        .enumerate()
        .filter(|(_, op)| op.operator == "f")
        .nth(2)
        .unwrap()
        .0;
    let rejected = dir.join("rejected.pdf");
    assert!(
        transform_pdf_object(
            &original,
            1,
            EditableObjectKind::Shape,
            compound_index,
            target,
            false,
            &rejected
        )
        .is_err()
    );
    assert!(!rejected.exists());
    let clipped_index = doc
        .get_and_decode_page_content(id)
        .unwrap()
        .operations
        .iter()
        .enumerate()
        .filter(|(_, op)| op.operator == "f")
        .nth(3)
        .unwrap()
        .0;
    assert!(
        transform_pdf_object(
            &original,
            1,
            EditableObjectKind::Shape,
            clipped_index,
            target,
            true,
            &rejected
        )
        .is_err()
    );
    assert!(!rejected.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn editable_shape_transform_respects_rotated_crop_box_and_rejects_text_clipping() {
    use pdf_core::{EditableObjectKind, transform_pdf_object};
    let dir = temp_dir("object_rotated");
    let original = dir.join("original.pdf");
    let output = dir.join("output.pdf");
    object_fixture(
        &original,
        b"1 0 0 rg 80 300 120 90 re f\nq BT /F1 24 Tf 7 Tr 100 650 Td (CLIPPING) Tj ET Q",
    );
    let mut doc = lopdf::Document::load(&original).unwrap();
    let page_id = doc.get_pages()[&1];
    doc.get_dictionary_mut(page_id).unwrap().set(
        "CropBox",
        vec![20.into(), 50.into(), 550.into(), 780.into()],
    );
    doc.get_dictionary_mut(page_id).unwrap().set("Rotate", 90);
    doc.save(&original).unwrap();
    let before = inspect_page_elements(&original, 1).unwrap();
    let shape = &before.shape_blocks[0];
    let clipped_text = before
        .text_blocks
        .iter()
        .find(|t| t.text == "CLIPPING")
        .unwrap();
    assert!(!clipped_text.can_transform);
    let target = NormalizedRect {
        x: 0.6,
        y: 0.5,
        width: 0.2,
        height: 0.15,
    };
    assert!(
        transform_pdf_object(
            &original,
            1,
            EditableObjectKind::Text,
            clipped_text.op_index,
            target,
            false,
            &output
        )
        .is_err()
    );
    assert!(!output.exists());
    transform_pdf_object(
        &original,
        1,
        EditableObjectKind::Shape,
        shape.op_index,
        target,
        false,
        &output,
    )
    .unwrap();
    let after = inspect_page_elements(&output, 1).unwrap();
    let shape = &after.shape_blocks[0];
    assert_rect_close(
        NormalizedRect {
            x: shape.x,
            y: shape.y,
            width: shape.width,
            height: shape.height,
        },
        target,
        0.002,
    );
    assert_rect_close(
        color_bounds(&rgb_page(&output, 1), 0).unwrap(),
        target,
        0.004,
    );
    assert_eq!(rgb_page(&original, 2), rgb_page(&output, 2));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn editable_shape_transform_keeps_tagged_highlight_independently_removable() {
    use pdf_core::{
        EditableObjectKind, add_text_highlight, delete_annotation, list_annotations,
        transform_pdf_object,
    };
    let dir = temp_dir("object_highlight");
    let original = dir.join("original.pdf");
    let highlighted = dir.join("highlighted.pdf");
    let moved = dir.join("moved.pdf");
    let restored = dir.join("restored.pdf");
    let rejected = dir.join("rejected.pdf");
    object_fixture(&original, b"1 0 0 rg 60 300 120 90 re f");
    let highlight = NormalizedRect {
        x: 0.1,
        y: 0.15,
        width: 0.3,
        height: 0.06,
    };
    add_text_highlight(
        &original,
        1,
        &[highlight],
        RgbColor {
            r: 1.0,
            g: 0.9,
            b: 0.2,
        },
        "Highlight annotation",
        &highlighted,
    )
    .unwrap();
    let before = inspect_page_elements(&highlighted, 1).unwrap();
    assert_eq!(
        before.shape_blocks.len(),
        1,
        "tagged annotation fill is not an editable shape"
    );
    let shape = &before.shape_blocks[0];
    let target = NormalizedRect {
        x: 0.6,
        y: 0.7,
        width: shape.width,
        height: shape.height,
    };
    let doc = lopdf::Document::load(&highlighted).unwrap();
    let page = doc.get_pages()[&1];
    let content = doc.get_and_decode_page_content(page).unwrap();
    let highlight_fill = content
        .operations
        .iter()
        .rposition(|op| op.operator == "f")
        .unwrap();
    assert_ne!(highlight_fill, shape.op_index);
    assert!(
        transform_pdf_object(
            &highlighted,
            1,
            EditableObjectKind::Shape,
            highlight_fill,
            target,
            true,
            &rejected,
        )
        .is_err()
    );
    assert!(!rejected.exists());
    transform_pdf_object(
        &highlighted,
        1,
        EditableObjectKind::Shape,
        shape.op_index,
        target,
        false,
        &moved,
    )
    .unwrap();

    let original_img = rgb_page(&highlighted, 1);
    let moved_img = rgb_page(&moved, 1);
    for y in 0..original_img.height() / 3 {
        for x in 0..original_img.width() {
            assert_eq!(original_img.get_pixel(x, y), moved_img.get_pixel(x, y));
        }
    }
    assert_rect_close(color_bounds(&moved_img, 0).unwrap(), target, 0.004);
    let annotations = list_annotations(&moved).unwrap();
    assert_eq!(annotations.len(), 1);
    assert_eq!(annotations[0].contents, "Highlight annotation");
    assert_eq!(annotations[0].subtype, "Highlight");
    delete_annotation(&moved, 1, annotations[0].annot_index, &restored).unwrap();
    assert!(list_annotations(&restored).unwrap().is_empty());
    let restored_img = rgb_page(&restored, 1);
    assert_eq!(
        restored_img
            .get_pixel(
                ((highlight.x + highlight.width / 2.0) * restored_img.width() as f32) as u32,
                ((highlight.y + highlight.height / 2.0) * restored_img.height() as f32) as u32,
            )
            .0,
        [255, 255, 255]
    );
    assert_rect_close(color_bounds(&restored_img, 0).unwrap(), target, 0.004);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn editable_text_standard_font_duplicate_preserves_actual_horizontal_position() {
    use pdf_core::{EditableObjectKind, transform_pdf_object};
    let dir = temp_dir("object_standard_font");
    let original = dir.join("original.pdf");
    let moved = dir.join("moved.pdf");
    let duplicated = dir.join("duplicated.pdf");
    // Helvetica is Standard-14 without explicit /Widths. Its I advance is 278,
    // not the old approximate 222, so a preceding long run exposes cumulative error.
    object_fixture(&original, b"BT /F1 20 Tf 0 0 1 rg 60 730 Td (IIIIIIIIIIIIIIIIIIIIIIIII) Tj 1 0 0 rg [-3000 (MOVE)] TJ 0 1 0 rg [-3000 (KEEP)] TJ ET");
    let before = inspect_page_elements(&original, 1).unwrap();
    let selected = before
        .text_blocks
        .iter()
        .find(|t| t.text == "MOVE")
        .unwrap();
    assert!(selected.can_transform);
    let target = NormalizedRect {
        x: selected.x,
        y: 0.6,
        width: selected.width,
        height: selected.height,
    };
    transform_pdf_object(
        &original,
        1,
        EditableObjectKind::Text,
        selected.op_index,
        target,
        false,
        &moved,
    )
    .unwrap();
    transform_pdf_object(
        &original,
        1,
        EditableObjectKind::Text,
        selected.op_index,
        target,
        true,
        &duplicated,
    )
    .unwrap();
    // A pure move must not introduce tiny non-unit scales from the normalized
    // rectangle's f32 round-trip. The two inserted matrices are exact inverses.
    for path in [&moved, &duplicated] {
        let doc = lopdf::Document::load(path).unwrap();
        let content = doc
            .get_and_decode_page_content(doc.get_pages()[&1])
            .unwrap();
        let cms: Vec<_> = content
            .operations
            .iter()
            .filter(|op| op.operator == "cm")
            .collect();
        assert_eq!(cms.len(), 2);
        let matrix = |op: &lopdf::content::Operation| {
            op.operands
                .iter()
                .map(|operand| match operand {
                    lopdf::Object::Real(n) => *n,
                    lopdf::Object::Integer(n) => *n as f64,
                    _ => panic!("non-numeric transform"),
                })
                .collect::<Vec<_>>()
        };
        let forward = matrix(cms[0]);
        let inverse = matrix(cms[1]);
        assert_eq!(forward[..4], [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(inverse[..4], [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(forward[4] + inverse[4], 0.0);
        assert_eq!(forward[5] + inverse[5], 0.0);
    }
    let old = rgb_page(&original, 1);
    let moved_img = rgb_page(&moved, 1);
    let copied_img = rgb_page(&duplicated, 1);
    let old_red = color_bounds(&old, 0).unwrap();
    assert!(
        (selected.x - old_red.x).abs() <= 0.008,
        "overlay geometry must track actual glyphs"
    );
    let moved_red = color_bounds(&moved_img, 0).unwrap();
    let cropped_copy = image::imageops::crop_imm(
        &copied_img,
        0,
        copied_img.height() / 2,
        copied_img.width(),
        copied_img.height() - copied_img.height() / 2,
    )
    .to_image();
    let copy_red = color_bounds(&cropped_copy, 0).unwrap();
    assert!((old_red.x - moved_red.x).abs() <= 0.003);
    assert!(
        (old_red.x - copy_red.x).abs() <= 0.003,
        "duplicated glyphs do not match original x: original {old_red:?}, copy {copy_red:?}"
    );
    assert!((old_red.width - copy_red.width).abs() <= 0.003);
    let before_blue = color_bounds(&old, 2).unwrap();
    assert_eq!(color_bounds(&moved_img, 2).unwrap(), before_blue);
    assert_eq!(color_bounds(&copied_img, 2).unwrap(), before_blue);
    let before_green = color_bounds(&old, 1).unwrap();
    assert_eq!(color_bounds(&moved_img, 1).unwrap(), before_green);
    assert_eq!(color_bounds(&copied_img, 1).unwrap(), before_green);
    for y in 0..old.height() / 2 {
        for x in 0..old.width() {
            assert_eq!(old.get_pixel(x, y), copied_img.get_pixel(x, y));
        }
    }
    let copy_info = inspect_page_elements(&duplicated, 1).unwrap();
    assert_eq!(
        copy_info
            .text_blocks
            .iter()
            .filter(|t| t.text == "MOVE")
            .count(),
        2
    );
    assert_eq!(
        copy_info
            .text_blocks
            .iter()
            .filter(|t| t.text.starts_with("IIII"))
            .count(),
        1
    );
    let extracted = extract_text(&duplicated, Some(&[1])).unwrap();
    assert_eq!(extracted.matches("MOVE").count(), 2);
    assert_eq!(extracted.matches("KEEP").count(), 1);
    assert_eq!(extracted.matches("IIIIIIIIIIIIIIIIIIIIIIIII").count(), 1);
    let extract_fragments = |path: &std::path::Path| {
        let doc = lopdf::Document::load(path).unwrap();
        pdf_core::layout::extract_page_fragments(&doc, doc.get_pages()[&1])
    };
    let before_fragments = extract_fragments(&original);
    let copy_fragments = extract_fragments(&duplicated);
    let keep_before = before_fragments.iter().find(|f| f.text == "KEEP").unwrap();
    let keep_after = copy_fragments.iter().find(|f| f.text == "KEEP").unwrap();
    assert!((keep_before.x - keep_after.x).abs() < 0.01);
    assert!((keep_before.y - keep_after.y).abs() < 0.01);
    assert_eq!(rgb_page(&original, 2), rgb_page(&duplicated, 2));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn editable_text_rejects_unknown_advances_but_supports_explicit_position_reset() {
    use pdf_core::{EditableObjectKind, transform_pdf_object};
    let dir = temp_dir("object_unknown_advance");
    let original = dir.join("original.pdf");
    let output = dir.join("output.pdf");
    object_fixture(&original, b"BT /FX 20 Tf 60 730 Td (UNKNOWN) Tj /F1 20 Tf [-3000 (UNSAFE)] TJ 1 0 0 1 60 600 Tm (SAFE) Tj 800 Tz 1 0 0 1 60 500 Tm (WIDE) Tj /F1 180 Tf 100 Tz 1 0 0 1 60 280 Tm (X) Tj ET");
    let mut doc = lopdf::Document::load(&original).unwrap();
    let page = doc.get_pages()[&1];
    let res_id = doc
        .get_dictionary(page)
        .unwrap()
        .get(b"Resources")
        .unwrap()
        .as_reference()
        .unwrap();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1",
        "BaseFont" => "UnknownCustomFont", "Encoding" => "WinAnsiEncoding",
    });
    let resources = doc.get_dictionary_mut(res_id).unwrap();
    resources
        .get_mut(b"Font")
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("FX", font_id);
    doc.save(&original).unwrap();
    let before = inspect_page_elements(&original, 1).unwrap();
    let unsafe_text = before
        .text_blocks
        .iter()
        .find(|t| t.text == "UNSAFE")
        .unwrap();
    let wide_text = before
        .text_blocks
        .iter()
        .find(|t| t.text == "WIDE")
        .unwrap();
    let safe_text = before
        .text_blocks
        .iter()
        .find(|t| t.text == "SAFE")
        .unwrap();
    let large_text = before.text_blocks.iter().find(|t| t.text == "X").unwrap();
    assert!(
        !large_text.can_transform,
        "clamped effective font height is not a precise transform rectangle"
    );
    assert!(
        !unsafe_text.can_transform,
        "unknown preceding glyph widths make the position uncertain"
    );
    assert!(
        !wide_text.can_transform,
        "clamped horizontal scaling cannot be used for precise duplication"
    );
    assert!(
        safe_text.can_transform,
        "explicit Tm resets the unknown preceding advance"
    );
    let target = NormalizedRect {
        x: 0.6,
        y: 0.8,
        width: safe_text.width,
        height: safe_text.height,
    };
    for block in [unsafe_text, wide_text, large_text] {
        assert!(
            transform_pdf_object(
                &original,
                1,
                EditableObjectKind::Text,
                block.op_index,
                target,
                true,
                &output,
            )
            .is_err()
        );
        assert!(!output.exists());
    }
    transform_pdf_object(
        &original,
        1,
        EditableObjectKind::Text,
        safe_text.op_index,
        target,
        true,
        &output,
    )
    .unwrap();
    let text = extract_text(&output, Some(&[1])).unwrap();
    assert_eq!(text.matches("SAFE").count(), 3); // UNSAFE contains SAFE, plus original + duplicate.
    assert_eq!(text.matches("UNKNOWN").count(), 1);
    assert_eq!(text.matches("WIDE").count(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}
