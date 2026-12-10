#![forbid(unsafe_code)]

pub mod annotate;
pub mod compress;
pub mod convert;
pub mod edit_in_place;
pub mod export_docs;
pub mod forms_bookmarks;
pub mod inspect;
pub mod organize;
pub mod pro_tools;
pub mod protect;
pub mod render;
pub mod sign;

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
}

pub type Result<T> = std::result::Result<T, PdfError>;

pub use annotate::{
    RgbColor, add_highlight_rect, add_redact_rect, add_stamp, add_text_annotation, add_watermark,
};
pub use compress::{CompressOptions, CompressPreset, CompressionReport, compress_pdf};
pub use convert::{create_sample_pdf, images_to_pdf};
pub use edit_in_place::{
    EditableImageBlock, EditableTextBlock, PageEditableContent, delete_pdf_image,
    edit_text_block_in_place, find_and_replace_text, inspect_page_elements, replace_pdf_image,
};
pub use export_docs::{export_to_docx, export_to_html, export_to_markdown};
pub use forms_bookmarks::{
    BookmarkItem, FormFieldInfo, PreflightReport, burst_pdf, fill_form_fields, insert_blank_page,
    insert_image_on_page, list_bookmarks, list_form_fields, preflight_audit,
};
pub use inspect::{
    PageInfo, PdfMetadata, SearchHit, extract_text, inspect_pdf, search_text, unlock_pdf,
};
pub use organize::{
    PageTransform, merge_pdfs, parse_page_ranges, reorder_and_transform, rotate_pages, split_pdf,
};
pub use pro_tools::{
    CompareReport, CropMargins, HeaderFooterConfig, NormPoint, PdfSummary, TemplateKind,
    add_freehand_ink, add_header_footer_bates, add_sticky_note, compare_pdfs, create_template_pdf,
    crop_pages, sanitize_metadata, summarize_pdf, update_metadata,
};
pub use protect::protect_pdf;
pub use render::{
    ImageExportFormat, RenderedPage, export_pages_to_images, render_page_png,
    render_page_png_from_bytes,
};
pub use sign::{NormalizedRect, stamp_signature_png};
