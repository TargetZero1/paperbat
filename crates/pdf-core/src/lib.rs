#![forbid(unsafe_code)]

pub mod annotate;
pub mod cert_sign;
pub mod citations;
pub mod compress;
pub mod convert;
pub mod edit_in_place;
pub mod export_docs;
pub mod fonts;
pub mod forms_bookmarks;
pub mod ink;
pub mod inspect;
pub mod layout;
mod load;
pub mod measure;
pub mod ocr;
pub mod ocr_ppocr;
pub mod organize;
mod page;
pub mod pro_tools;
pub mod protect;
pub mod redact;
pub mod render;
pub mod rtl;
pub mod search_index;
pub mod sign;
pub mod signature_image;
mod template_strings;
mod template_strings_ru;
mod text_encoding;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PdfError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("PDF structure error: {0}")]
    Lopdf(#[from] lopdf::Error),

    #[error("Image error: {0}")]
    Image(#[from] image::ImageError),

    #[error("Archive error: {0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("PDF render error: {0}")]
    Render(String),

    #[error("Invalid input: {0}")]
    InvalidInput(String),

    #[error("Page {page} out of range (document has {total} pages)")]
    PageOutOfRange { page: u32, total: u32 },

    #[error("Password required to open encrypted PDF")]
    PasswordRequired,

    #[error("Wrong password for this digital ID file")]
    WrongIdPassword,
}

pub type Result<T> = std::result::Result<T, PdfError>;

static ATOMIC_SAVE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Save a `lopdf::Document` atomically via a sibling temporary file + rename so an I/O error
/// or in-place overwrite (`input == output`) can never truncate or corrupt the target PDF.
pub(crate) fn save_doc_atomic(doc: &mut lopdf::Document, output: &std::path::Path) -> Result<()> {
    write_atomic(output, |file| Ok(doc.save_to(file)?))
}

/// Write a file through a sibling temporary file that replaces it only on success.
pub(crate) fn write_atomic(
    output: &std::path::Path,
    write: impl FnOnce(&mut std::fs::File) -> Result<()>,
) -> Result<()> {
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let seq = ATOMIC_SAVE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = parent.join(format!(".paperbat-write-{}-{seq}.tmp", std::process::id()));

    let write_res = (|| -> Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        write(&mut file)?;
        std::io::Write::flush(&mut file)?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }

    if let Err(err) = std::fs::rename(&tmp, output) {
        let _ = std::fs::remove_file(&tmp);
        return Err(PdfError::Io(err));
    }
    Ok(())
}

pub use annotate::{
    AddTextOptions, RgbColor, TextMarkupKind, add_highlight_rect, add_stamp, add_text_annotation,
    add_text_annotation_rich, add_text_annotation_styled, add_text_highlight, add_text_markup,
    add_watermark,
};
pub use cert_sign::{
    AppearanceLabels, CertSignOptions, NewIdentity, SigningIdentity, SigningIdentityInfo,
    SigningTime, create_identity_pkcs12, sign_pdf_with_certificate, write_identity_file,
};
pub use citations::{
    CitationStyle, PdfCitation, QuoteCitation, export_bibtex_library, extract_citation,
    find_supporting_quotes,
};
pub use compress::{CompressOptions, CompressPreset, CompressionReport, compress_pdf};
pub use convert::{create_sample_pdf, docx_to_pdf, images_to_pdf};
pub use edit_in_place::{
    EditableImageBlock, EditableObjectKind, EditableShapeBlock, EditableTextBlock,
    PageEditableContent, TextEditStyle, delete_pdf_image, edit_text_block_in_place,
    edit_text_block_styled, find_and_replace_text, inspect_page_elements, replace_pdf_image,
    reposition_pdf_image, rotate_pdf_image, transform_pdf_object,
};
pub use export_docs::{
    ExtractedTable, export_tables_to_csv, export_tables_to_xlsx, export_to_docx, export_to_html,
    export_to_markdown, extract_tables,
};
pub use fonts::{SystemFontFamily, list_system_fonts};
pub use forms_bookmarks::{
    BookmarkItem, BookmarkSplitFile, FormFieldInfo, FormFieldKind, NewFormField,
    PdfAConversionReport, PdfAIssue, PdfALevel, PdfAReport, PdfASeverity, PreflightProfile,
    PreflightReport, add_bookmark, add_form_field, add_form_fields, burst_pdf, convert_to_pdfa,
    delete_bookmark, fill_form_fields, flatten_pdf, insert_blank_page, insert_image_on_page,
    list_bookmarks, list_form_fields, preflight_audit, preflight_audit_with_profile,
    read_image_preview_png, set_bookmarks, split_pdf_by_bookmarks, validate_pdfa,
    convert_to_pdfa_with_fonts,
};
pub use ink::{
    InkPoint, InkStroke, InkStrokeRef, NEUTRAL_PRESSURE, StoredInkStroke, edit_ink, ink_width,
    list_ink_strokes,
};
pub use inspect::{
    PageInfo, PdfMetadata, SearchHighlight, SearchHit, SearchMatch, extract_text, inspect_pdf,
    inspect_pdf_unlocked, requires_password, search_text, unlock_pdf,
};
pub use measure::{
    MeasurementCalibration, MeasurementKind, MeasurementResult, MeasurementUnit,
    annotate_measurement, calibrate_scale, measure_on_page, measure_points,
};
#[cfg(feature = "ocr")]
pub use ocr::OcrsEngine;
pub use ocr::{
    DETECTION_MODEL_FILE, OCRS_MODELS_URL, OcrConfidenceSummary, OcrEngineLanguages, OcrPageResult,
    OcrResult, OcrRunOptions, OcrStatus, OcrSuspect, OcrWord, RECOGNITION_MODEL_FILE,
    extract_ocr_suspects, normalize_confidence_pct, ocr_confidence_summary,
    ocr_engine_supports_language, ocr_pdf, ocr_pdf_with_options, ocr_pdf_with_progress, ocr_status,
    ocr_status_with_models_dir, parse_tesseract_langs, parse_tesseract_tsv, parse_windows_ocr_json,
    parse_windows_ocr_langs, resolve_ocrs_models_dir, resolve_tesseract_language,
};
#[cfg(feature = "ocr")]
pub use ocr_ppocr::PpOcrEngine;
pub use ocr_ppocr::{
    PPOCR_ARABIC_REC_MODEL_FILE, PPOCR_DET_MODEL_FILE, PPOCR_MODELS_URL, PPOCR_ORI_MODEL_FILE,
    PPOCR_PACK_SHA256, PPOCR_PACK_SIZES, PPOCR_PACK_TOTAL_BYTES, PpocrPackFileStatus,
    PpocrPackStatus, has_ppocr_arabic_pack, has_ppocr_orientation_pack, ppocr_pack_status,
    ppocr_supports_lang, ppocr_user_models_dir, resolve_ppocr_models_dir, sha256_file_hex,
    verify_ppocr_file,
};
pub use organize::{
    InsertDestination, InsertFileInfo, InsertSource, PageSizePreset, PageTransform,
    insert_file_pages_after, insert_pages_from_files, merge_pdfs, parse_page_ranges,
    probe_insert_file, reorder_and_transform, resize_pages, rotate_pages, split_pdf,
};
pub use pro_tools::{
    CompareReport, CropMargins, DocumentAnnotation, DocumentDiffReport, HeaderFooterConfig,
    NormPoint, PageDiffSummary, PdfSummary, SanitizeReport, TemplateKind, add_freehand_ink,
    add_header_footer_bates, add_sticky_note, compare_pdfs, compare_pdfs_all_pages,
    create_template_pdf, create_template_pdf_localized, crop_page_to_rect, crop_pages,
    delete_annotation, list_annotations, sanitize_metadata, sanitize_pdf_deep, summarize_pdf,
    update_annotation, update_metadata,
};
pub use protect::{ProtectPermissions, protect_pdf, protect_pdf_with_permissions};
pub use redact::{PatternRedactReport, RedactPreset, add_redact_rect, redact_text_patterns};
pub use search_index::{
    IndexSearchHit, IndexUpdateReport, IndexedDocument, IndexedPage, SEARCH_INDEX_VERSION,
    SearchIndex, build_or_update_search_index, search_local_index,
};
pub use render::{
    ImageExportFormat, PdfRenderCache, RenderCacheStats, RenderedPage, export_pages_to_images,
    render_page_png, render_page_png_from_bytes,
};
pub use sign::{
    NormalizedRect, SignatureCertInfo, SignatureInfo, inspect_signatures, stamp_signature_png,
    stamp_signature_png_pages,
};
pub use signature_image::{ExtractedSignature, SignatureExtractOptions, extract_signature_image};
