use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::HashMap;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "__TAURI_INTERNALS__"], catch)]
    async fn invoke(cmd: &str, args: JsValue) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = ["window", "__TAURI_INTERNALS__"])]
    fn transformCallback(callback: &Closure<dyn FnMut(JsValue)>, once: bool) -> u32;
}

pub async fn tauri_invoke<T: DeserializeOwned, A: Serialize>(
    cmd: &str,
    args: &A,
) -> Result<T, String> {
    let js_args = serde_wasm_bindgen::to_value(args).map_err(|e| e.to_string())?;
    let val = invoke(cmd, js_args)
        .await
        .map_err(|e| e.as_string().unwrap_or_else(|| format!("{e:?}")))?;
    serde_wasm_bindgen::from_value(val).map_err(|e| e.to_string())
}

pub async fn tauri_invoke_unit<A: Serialize>(cmd: &str, args: &A) -> Result<(), String> {
    let js_args = serde_wasm_bindgen::to_value(args).map_err(|e| e.to_string())?;
    invoke(cmd, js_args)
        .await
        .map(|_| ())
        .map_err(|e| e.as_string().unwrap_or_else(|| format!("{e:?}")))
}

/// Subscribe to a Tauri event (e.g. `"open-file"`, `"tray-action"`, `"tauri://drag-drop"`).
/// Leaks the closure for app lifetime so listeners stay active while Paperbat runs.
pub fn listen_tauri_event<F>(event: &'static str, handler: F)
where
    F: FnMut(serde_json::Value) + 'static,
{
    wasm_bindgen_futures::spawn_local(async move {
        listen_tauri_event_ready(event, handler).await;
    });
}

pub async fn listen_tauri_event_ready<F>(event: &'static str, mut handler: F)
where
    F: FnMut(serde_json::Value) + 'static,
{
    let cb = Closure::<dyn FnMut(JsValue)>::new(move |ev: JsValue| {
        if let Ok(val) = serde_wasm_bindgen::from_value::<serde_json::Value>(ev) {
            let payload = val.get("payload").cloned().unwrap_or(val);
            handler(payload);
        }
    });
    let cb_id = transformCallback(&cb, false);
    cb.forget();
    let args = serde_json::json!({
        "event": event,
        "target": { "kind": "Any" },
        "handler": cb_id,
    });
    let _ = tauri_invoke_unit("plugin:event|listen", &args).await;
}

// ---------------------------------------------------------------------------
// Shared Data Models (1:1 with crates/pdf-core & apps/desktop/src-tauri)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageInfo {
    pub page_number: u32,
    pub width_pt: f32,
    pub height_pt: f32,
    pub rotation: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfMetadata {
    pub file_name: String,
    pub file_path: String,
    pub file_size_bytes: u64,
    pub pdf_version: String,
    pub page_count: u32,
    pub encrypted: bool,
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub creator: Option<String>,
    pub pages: Vec<PageInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrinterListInfo {
    pub default_printer: Option<String>,
    pub printers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintJobOptions {
    pub path: String,
    pub printer: Option<String>,
    pub pages: Option<String>,
    pub copies: u32,
    pub orientation: String,
    pub fit_to_page: bool,
    pub dpi: Option<u32>,
    pub scale_mode: String,
    pub scale_percent: Option<u32>,
    pub margin_mm: Option<f32>,
    pub grayscale: bool,
    pub duplex: String,
    pub page_subset: Option<String>,
    pub reverse_order: bool,
    pub crop_rect: Option<NormalizedRect>,
    pub extra_rotation: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSettings {
    pub close_to_tray: bool,
    pub show_tray_icon: bool,
    #[serde(default)]
    pub word_external_engine: bool,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            show_tray_icon: true,
            word_external_engine: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderedPage {
    pub page_number: u32,
    pub width: u32,
    pub height: u32,
    pub data_url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageTransform {
    pub source_page: u32,
    pub rotate_delta: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompressionReport {
    pub original_bytes: u64,
    pub compressed_bytes: u64,
    pub saved_bytes: u64,
    pub reduction_percent: f32,
    pub images_recompressed: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormalizedRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RgbColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl Default for RgbColor {
    fn default() -> Self {
        Self {
            r: 0.08,
            g: 0.08,
            b: 0.10,
        }
    }
}

pub fn rgb_to_hex(c: RgbColor) -> String {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub fn hex_to_rgb(hex: &str) -> Option<RgbColor> {
    let s = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some(RgbColor {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignatureCertInfo {
    pub subject: String,
    pub issuer: String,
    pub serial_hex: String,
    pub not_before: String,
    pub not_after: String,
    pub sha256_fingerprint: String,
    pub digest_algorithm: String,
    pub signature_algorithm: String,
    pub self_signed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignatureInfo {
    pub field_name: String,
    pub page: Option<u32>,
    pub signed: bool,
    pub signer_name: Option<String>,
    pub reason: Option<String>,
    pub location: Option<String>,
    pub contact_info: Option<String>,
    pub signing_time: Option<String>,
    pub filter: Option<String>,
    pub sub_filter: Option<String>,
    pub byte_range: Option<[u64; 4]>,
    pub covers_whole_document: bool,
    pub integrity_status: String,
    pub integrity_detail: String,
    pub signature_verified: Option<bool>,
    pub certificate: Option<SignatureCertInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: String,
    pub release_notes: String,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub install_mode: String,
    pub can_auto_install: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateProgress {
    pub stage: String,
    pub downloaded: u64,
    pub total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHighlight {
    pub op_index: usize,
    pub start_byte: usize,
    pub end_byte: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchMatch {
    pub before: String,
    pub matched: String,
    pub after: String,
    #[serde(default)]
    pub highlights: Vec<SearchHighlight>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub page_number: u32,
    pub snippet: String,
    pub match_count: usize,
    #[serde(default)]
    pub matches: Vec<SearchMatch>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormPoint {
    pub x: f32,
    pub y: f32,
}

/// One pen sample: position normalized to the displayed page, and pressure from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct InkPoint {
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InkStroke {
    pub page: u32,
    pub points: Vec<InkPoint>,
    /// Line width in points at neutral pressure.
    pub width: f32,
    pub color: RgbColor,
}

/// Address of a stroke stored in the PDF, valid for the file it was listed from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InkStrokeRef {
    pub page: u32,
    pub annot_index: usize,
    pub stroke_index: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredInkStroke {
    pub at: InkStrokeRef,
    pub stroke: InkStroke,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CropMargins {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeaderFooterConfig {
    pub header_text: Option<String>,
    pub footer_text: Option<String>,
    pub include_page_numbers: bool,
    pub bates_prefix: Option<String>,
    pub bates_start: u32,
    pub font_size: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompareReport {
    pub page_number: u32,
    pub pages_a: u32,
    pub pages_b: u32,
    pub diff_pixel_percent: f32,
    pub diff_data_url: String,
    pub added_lines: Vec<String>,
    pub removed_lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizeReport {
    pub info_removed: u32,
    pub xmp_streams_removed: u32,
    pub embedded_files_removed: u32,
    pub javascript_removed: u32,
    pub actions_removed: u32,
    pub piece_info_removed: u32,
    pub total_removed: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageDiffSummary {
    pub page_number: u32,
    pub status: String,
    pub added_lines: Vec<String>,
    pub removed_lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentDiffReport {
    pub pages_a: u32,
    pub pages_b: u32,
    pub pages_changed: usize,
    pub total_added_lines: usize,
    pub total_removed_lines: usize,
    pub pages: Vec<PageDiffSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfSummary {
    pub word_count: usize,
    pub estimated_read_minutes: u32,
    pub page_count: u32,
    pub key_points: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditableTextBlock {
    pub op_index: usize,
    #[serde(default)]
    pub op_indices: Vec<usize>,
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub pdf_x: f32,
    pub pdf_y: f32,
    pub font_name: String,
    pub font_size: f32,
    #[serde(default)]
    pub font_family: String,
    #[serde(default)]
    pub is_bold: bool,
    #[serde(default)]
    pub is_italic: bool,
    #[serde(default)]
    pub color: RgbColor,
    #[serde(default)]
    pub font_key: String,
    #[serde(default)]
    pub can_reuse_font: bool,
    #[serde(default)]
    pub angle_deg: f32,
    #[serde(default)]
    pub detected_align: String,
    #[serde(default)]
    pub can_transform: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemFontFamily {
    pub family: String,
    pub has_bold: bool,
    pub has_italic: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditableImageBlock {
    pub op_index: usize,
    pub xobject_name: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub can_transform: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditableShapeBlock {
    pub op_index: usize,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditableObjectKind {
    Image,
    Text,
    Shape,
}

#[cfg(test)]
mod editable_object_wire_tests {
    use super::*;

    #[test]
    fn object_kind_matches_native_command_wire_values() {
        for (kind, expected) in [
            (EditableObjectKind::Text, "text"),
            (EditableObjectKind::Image, "image"),
            (EditableObjectKind::Shape, "shape"),
        ] {
            assert_eq!(serde_json::to_value(kind).unwrap(), expected);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageEditableContent {
    pub page_number: u32,
    #[serde(default)]
    pub page_width_pt: f32,
    #[serde(default)]
    pub page_height_pt: f32,
    pub text_blocks: Vec<EditableTextBlock>,
    pub image_blocks: Vec<EditableImageBlock>,
    #[serde(default)]
    pub shape_blocks: Vec<EditableShapeBlock>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookmarkItem {
    pub title: String,
    pub page_number: Option<u32>,
    pub depth: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentAnnotation {
    pub id: String,
    pub page: u32,
    pub annot_index: usize,
    pub subtype: String,
    pub kind: String,
    pub author: String,
    pub contents: String,
    pub done: bool,
    pub rect: NormalizedRect,
    pub color: RgbColor,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormFieldInfo {
    pub name: String,
    pub field_type: String,
    pub value: String,
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreflightReport {
    pub pdf_version: String,
    pub page_count: u32,
    pub file_size_bytes: u64,
    pub encrypted: bool,
    pub font_count: usize,
    pub unembedded_fonts: Vec<String>,
    pub image_count: usize,
    pub low_res_images: Vec<String>,
    pub has_metadata: bool,
    pub issues: Vec<String>,
    pub score: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PdfALevel {
    PdfA1b,
    PdfA2b,
    PdfA3b,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PdfASeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfAIssue {
    pub code: String,
    pub severity: PdfASeverity,
    pub clause: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfAReport {
    pub level: PdfALevel,
    pub compliant: bool,
    pub pdf_version: String,
    pub declared_part: Option<String>,
    pub declared_conformance: Option<String>,
    pub has_xmp_metadata: bool,
    pub has_output_intent: bool,
    pub embedded_fonts: Vec<String>,
    pub unembedded_fonts: Vec<String>,
    pub errors: Vec<PdfAIssue>,
    pub warnings: Vec<PdfAIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfAConversionReport {
    pub level: PdfALevel,
    pub pdf_version: String,
    pub actions_taken: Vec<String>,
    pub compliant: bool,
    pub remaining_errors: Vec<PdfAIssue>,
    pub warnings: Vec<PdfAIssue>,
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.2} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

// ---------------------------------------------------------------------------
// Native Tauri Dialog Helpers (`plugin:dialog|open` & `plugin:dialog|save`)
// ---------------------------------------------------------------------------

// Android's document picker returns SAF content:// URIs, not filesystem paths.
// Copy those streams into app-private cache before passing them to pdf-core.
async fn normalize_selected_path(path: String) -> Option<String> {
    if path.starts_with("content://") {
        tauri_invoke(
            "cmd_import_android_file",
            &serde_json::json!({ "uri": path }),
        )
        .await
        .ok()
    } else {
        Some(path)
    }
}

async fn normalize_selected_paths(paths: Vec<String>) -> Vec<String> {
    let mut normalized = Vec::with_capacity(paths.len());
    for path in paths {
        if let Some(path) = normalize_selected_path(path).await {
            normalized.push(path);
        }
    }
    normalized
}

pub async fn pick_open_pdf() -> Option<String> {
    let args = serde_json::json!({
        "options": {
            "multiple": false,
            "directory": false,
            "filters": [
                { "name": "Documents (PDF, Word)", "extensions": ["pdf", "docx"] },
                { "name": "PDF Documents", "extensions": ["pdf"] },
                { "name": "Word Documents (.docx)", "extensions": ["docx"] }
            ]
        }
    });
    let val: serde_json::Value = tauri_invoke("plugin:dialog|open", &args).await.ok()?;
    normalize_selected_path(val.as_str()?.to_string()).await
}

/// Pick one Word (.docx) document for the Word to PDF tool.
pub async fn pick_docx() -> Option<String> {
    let args = serde_json::json!({
        "options": {
            "multiple": false,
            "directory": false,
            "filters": [{ "name": "Word Documents (.docx)", "extensions": ["docx"] }]
        }
    });
    let val: serde_json::Value = tauri_invoke("plugin:dialog|open", &args).await.ok()?;
    normalize_selected_path(val.as_str()?.to_string()).await
}

pub async fn pick_multiple_pdfs() -> Vec<String> {
    let args = serde_json::json!({
        "options": {
            "multiple": true,
            "directory": false,
            "filters": [{ "name": "PDF Documents", "extensions": ["pdf"] }]
        }
    });
    let Ok(val) = tauri_invoke::<serde_json::Value, _>("plugin:dialog|open", &args).await else {
        return Vec::new();
    };
    let paths = if let Some(arr) = val.as_array() {
        arr.iter()
            .filter_map(|v| v.as_str().map(ToString::to_string))
            .collect()
    } else if let Some(s) = val.as_str() {
        vec![s.to_string()]
    } else {
        Vec::new()
    };
    normalize_selected_paths(paths).await
}

pub async fn pick_images() -> Vec<String> {
    let args = serde_json::json!({
        "options": {
            "multiple": true,
            "directory": false,
            "filters": [{ "name": "Images", "extensions": ["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"] }]
        }
    });
    let Ok(val) = tauri_invoke::<serde_json::Value, _>("plugin:dialog|open", &args).await else {
        return Vec::new();
    };
    let paths = if let Some(arr) = val.as_array() {
        arr.iter()
            .filter_map(|v| v.as_str().map(ToString::to_string))
            .collect()
    } else if let Some(s) = val.as_str() {
        vec![s.to_string()]
    } else {
        Vec::new()
    };
    normalize_selected_paths(paths).await
}

pub async fn pick_single_image() -> Option<String> {
    let args = serde_json::json!({
        "options": {
            "multiple": false,
            "directory": false,
            "filters": [{ "name": "Images", "extensions": ["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"] }]
        }
    });
    let val: serde_json::Value = tauri_invoke("plugin:dialog|open", &args).await.ok()?;
    normalize_selected_path(val.as_str()?.to_string()).await
}

/// Pick one or more files whose pages can be inserted (PDF, Word, image).
pub async fn pick_insertable_files() -> Vec<String> {
    let args = serde_json::json!({
        "options": {
            "multiple": true,
            "directory": false,
            "filters": [
                { "name": "PDF, Word & Images", "extensions": ["pdf", "docx", "png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"] },
                { "name": "PDF Documents", "extensions": ["pdf"] },
                { "name": "Word Documents (.docx)", "extensions": ["docx"] },
                { "name": "Images", "extensions": ["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"] }
            ]
        }
    });
    let Ok(val) = tauri_invoke::<serde_json::Value, _>("plugin:dialog|open", &args).await else {
        return Vec::new();
    };
    let paths = if let Some(arr) = val.as_array() {
        arr.iter()
            .filter_map(|v| v.as_str().map(ToString::to_string))
            .collect()
    } else if let Some(s) = val.as_str() {
        vec![s.to_string()]
    } else {
        Vec::new()
    };
    normalize_selected_paths(paths).await
}

pub async fn pick_output_dir() -> Option<String> {
    let args = serde_json::json!({
        "options": {
            "multiple": false,
            "directory": true
        }
    });
    let val: serde_json::Value = tauri_invoke("plugin:dialog|open", &args).await.ok()?;
    val.as_str().map(ToString::to_string)
}

pub async fn pick_save_pdf(default_name: &str) -> Option<String> {
    pick_save_with_ext(default_name, "PDF Document", "pdf").await
}

pub async fn pick_save_with_ext(
    default_name: &str,
    filter_name: &str,
    ext: &str,
) -> Option<String> {
    let args = serde_json::json!({
        "options": {
            "defaultPath": default_name,
            "filters": [{ "name": filter_name, "extensions": [ext] }]
        }
    });
    let val: serde_json::Value = tauri_invoke("plugin:dialog|save", &args).await.ok()?;
    val.as_str().map(ToString::to_string)
}

// ---------------------------------------------------------------------------
// Complete Paperbat Tauri Backend API (46 Commands)
// ---------------------------------------------------------------------------

pub async fn get_startup_files() -> Result<Vec<String>, String> {
    tauri_invoke("cmd_get_startup_files", &serde_json::json!({})).await
}

pub async fn quit_app() -> Result<(), String> {
    tauri_invoke_unit("cmd_quit_app", &serde_json::json!({})).await
}

pub async fn toggle_fullscreen() -> Result<bool, String> {
    tauri_invoke("cmd_toggle_fullscreen", &serde_json::json!({})).await
}

pub async fn update_metadata(
    input: &str,
    title: Option<&str>,
    author: Option<&str>,
    subject: Option<&str>,
    keywords: Option<&str>,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_update_metadata",
        &serde_json::json!({
            "input": input,
            "title": title,
            "author": author,
            "subject": subject,
            "keywords": keywords,
            "output": output
        }),
    )
    .await
}

pub async fn create_temp_output(prefix: &str) -> Result<String, String> {
    tauri_invoke(
        "cmd_create_temp_output",
        &serde_json::json!({ "prefix": prefix }),
    )
    .await
}

pub async fn copy_file(from: &str, to: &str) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_copy_file",
        &serde_json::json!({ "from": from, "to": to }),
    )
    .await
}

pub async fn inspect_pdf(path: &str) -> Result<PdfMetadata, String> {
    tauri_invoke("cmd_inspect_pdf", &serde_json::json!({ "path": path })).await
}

pub async fn render_page(path: &str, page: u32, scale: f32) -> Result<RenderedPage, String> {
    tauri_invoke(
        "cmd_render_page",
        &serde_json::json!({ "path": path, "page": page, "scale": scale }),
    )
    .await
}

pub async fn render_cropped_page(
    path: &str,
    page: u32,
    rect: &NormalizedRect,
    extra_rotation: i32,
    scale: f32,
) -> Result<RenderedPage, String> {
    tauri_invoke(
        "cmd_render_cropped_page",
        &serde_json::json!({
            "path": path,
            "page": page,
            "rect": rect,
            "extraRotation": extra_rotation,
            "scale": scale
        }),
    )
    .await
}

pub async fn get_desktop_settings() -> Result<DesktopSettings, String> {
    tauri_invoke("cmd_get_desktop_settings", &serde_json::json!({})).await
}

pub async fn save_desktop_settings(settings: &DesktopSettings) -> Result<DesktopSettings, String> {
    tauri_invoke(
        "cmd_save_desktop_settings",
        &serde_json::json!({ "settings": settings }),
    )
    .await
}

pub async fn set_unsaved_state(has_unsaved: bool) {
    let _ = tauri_invoke_unit(
        "cmd_set_unsaved_state",
        &serde_json::json!({ "hasUnsaved": has_unsaved }),
    )
    .await;
}

pub async fn extract_text(path: &str, pages: Option<&str>) -> Result<String, String> {
    tauri_invoke(
        "cmd_extract_text",
        &serde_json::json!({ "path": path, "pages": pages }),
    )
    .await
}

pub async fn search_text(path: &str, query: &str) -> Result<Vec<SearchHit>, String> {
    tauri_invoke(
        "cmd_search_text",
        &serde_json::json!({ "path": path, "query": query }),
    )
    .await
}

pub async fn merge_pdfs(inputs: &[String], output: &str) -> Result<u32, String> {
    tauri_invoke(
        "cmd_merge_pdfs",
        &serde_json::json!({ "inputs": inputs, "output": output }),
    )
    .await
}

pub async fn split_pdf(input: &str, pages: &str, output: &str) -> Result<u32, String> {
    tauri_invoke(
        "cmd_split_pdf",
        &serde_json::json!({ "input": input, "pages": pages, "output": output }),
    )
    .await
}

pub async fn save_organized(
    input: &str,
    transforms: &[PageTransform],
    output: &str,
) -> Result<u32, String> {
    tauri_invoke(
        "cmd_save_organized",
        &serde_json::json!({ "input": input, "transforms": transforms, "output": output }),
    )
    .await
}

pub async fn compress_pdf(
    input: &str,
    preset: &str,
    output: &str,
) -> Result<CompressionReport, String> {
    tauri_invoke(
        "cmd_compress_pdf",
        &serde_json::json!({ "input": input, "preset": preset, "output": output }),
    )
    .await
}

pub async fn stamp_signature_pages(
    input: &str,
    page: u32,
    pages: Option<Vec<u32>>,
    signature_png_base64: &str,
    rect: NormalizedRect,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_stamp_signature",
        &serde_json::json!({
            "input": input,
            "page": page,
            "pages": pages,
            "signaturePngBase64": signature_png_base64,
            "rect": rect,
            "output": output
        }),
    )
    .await
}

pub async fn inspect_signatures(path: &str) -> Result<Vec<SignatureInfo>, String> {
    tauri_invoke(
        "cmd_inspect_signatures",
        &serde_json::json!({ "path": path }),
    )
    .await
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SignatureExtractOptions {
    pub sensitivity: Option<f32>,
    pub ink: Option<RgbColor>,
    pub crop: Option<NormalizedRect>,
    pub keep_background: bool,
}

pub async fn extract_signature_image(
    image_data_url: &str,
    options: &SignatureExtractOptions,
) -> Result<ImagePreviewDto, String> {
    tauri_invoke(
        "cmd_extract_signature_image",
        &serde_json::json!({ "imageBase64": image_data_url, "options": options }),
    )
    .await
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SigningIdentityInfo {
    pub common_name: String,
    pub key_type: String,
    /// "valid" | "expired" | "not_yet_valid"
    pub validity: String,
    pub certificate: SignatureCertInfo,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct NewIdentity {
    pub common_name: String,
    pub organization: Option<String>,
    pub email: Option<String>,
    pub country: Option<String>,
    pub years: u32,
    pub key_type: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppearanceLabels {
    pub signed_by: String,
    pub date: String,
    pub reason: String,
    pub location: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CertSignRequest {
    pub page: u32,
    pub rect: Option<NormalizedRect>,
    pub field_name: Option<String>,
    pub reason: Option<String>,
    pub location: Option<String>,
    pub contact: Option<String>,
    pub image_base64: Option<String>,
    pub show_details: bool,
    pub labels: AppearanceLabels,
    pub lock_document: bool,
    pub utc_offset_minutes: i32,
}

pub async fn inspect_digital_id(path: &str, password: &str) -> Result<SigningIdentityInfo, String> {
    tauri_invoke(
        "cmd_inspect_digital_id",
        &serde_json::json!({ "path": path, "password": password }),
    )
    .await
}

pub async fn create_digital_id(
    details: &NewIdentity,
    password: &str,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_create_digital_id",
        &serde_json::json!({ "details": details, "password": password, "output": output }),
    )
    .await
}

/// Returns the name of the signature field that was filled.
pub async fn sign_with_certificate(
    input: &str,
    id_path: &str,
    password: &str,
    request: &CertSignRequest,
    output: &str,
) -> Result<String, String> {
    tauri_invoke(
        "cmd_sign_with_certificate",
        &serde_json::json!({
            "input": input,
            "idPath": id_path,
            "password": password,
            "request": request,
            "output": output
        }),
    )
    .await
}

pub async fn pick_digital_id() -> Option<String> {
    let args = serde_json::json!({
        "options": {
            "multiple": false,
            "directory": false,
            "filters": [{ "name": "Digital ID (PKCS#12)", "extensions": ["p12", "pfx"] }]
        }
    });
    let val: serde_json::Value = tauri_invoke("plugin:dialog|open", &args).await.ok()?;
    val.as_str().map(ToString::to_string)
}

#[allow(clippy::too_many_arguments)]
pub async fn add_text(
    input: &str,
    page: u32,
    text: &str,
    x: f32,
    y: f32,
    font_size: f32,
    font_family: &str,
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    color: RgbColor,
    align: Option<&str>,
    highlight_color: Option<RgbColor>,
    script: Option<&str>,
    letter_spacing: f32,
    line_height: f32,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_add_text",
        &serde_json::json!({
            "input": input,
            "page": page,
            "text": text,
            "x": x,
            "y": y,
            "fontSize": font_size,
            "fontFamily": font_family,
            "bold": bold,
            "italic": italic,
            "underline": underline,
            "strikethrough": strikethrough,
            "color": color,
            "align": align,
            "highlightColor": highlight_color,
            "script": script,
            "letterSpacing": letter_spacing,
            "lineHeight": line_height,
            "output": output
        }),
    )
    .await
}

pub async fn add_highlight(
    input: &str,
    page: u32,
    rect: NormalizedRect,
    color: RgbColor,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_add_highlight",
        &serde_json::json!({
            "input": input,
            "page": page,
            "rect": rect,
            "color": color,
            "output": output
        }),
    )
    .await
}

/// Apply a standard text-markup annotation (`highlight`, `underline`, or `strikeout`) to
/// selected text: `rects` are the per-line selection rectangles in normalized page coordinates
/// and `text` is the selected words stored in the annotation's `/Contents`.
pub async fn add_text_markup(
    input: &str,
    page: u32,
    rects: &[NormalizedRect],
    color: RgbColor,
    kind: &str,
    text: &str,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_add_text_markup",
        &serde_json::json!({
            "input": input,
            "page": page,
            "rects": rects,
            "color": color,
            "kind": kind,
            "text": text,
            "output": output
        }),
    )
    .await
}

pub async fn add_redact(
    input: &str,
    page: u32,
    rect: NormalizedRect,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_add_redact",
        &serde_json::json!({ "input": input, "page": page, "rect": rect, "output": output }),
    )
    .await
}

pub async fn add_stamp(
    input: &str,
    page: u32,
    label: &str,
    rect: NormalizedRect,
    color: RgbColor,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_add_stamp",
        &serde_json::json!({
            "input": input,
            "page": page,
            "label": label,
            "rect": rect,
            "color": color,
            "output": output
        }),
    )
    .await
}

pub async fn add_watermark(
    input: &str,
    text: &str,
    opacity: f32,
    font_size: f32,
    output: &str,
) -> Result<u32, String> {
    tauri_invoke(
        "cmd_add_watermark",
        &serde_json::json!({
            "input": input,
            "text": text,
            "opacity": opacity,
            "fontSize": font_size,
            "output": output
        }),
    )
    .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtectPermissions {
    pub allow_printing: bool,
    pub allow_high_quality_printing: bool,
    pub allow_copying: bool,
    pub allow_modifying: bool,
    pub allow_annotations: bool,
    pub allow_form_filling: bool,
    pub allow_document_assembly: bool,
}

impl Default for ProtectPermissions {
    fn default() -> Self {
        Self {
            allow_printing: true,
            allow_high_quality_printing: true,
            allow_copying: true,
            allow_modifying: true,
            allow_annotations: true,
            allow_form_filling: true,
            allow_document_assembly: true,
        }
    }
}

pub async fn protect_pdf(
    input: &str,
    password: &str,
    owner_password: Option<&str>,
    permissions: &ProtectPermissions,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_protect_pdf",
        &serde_json::json!({
            "input": input,
            "password": password,
            "ownerPassword": owner_password,
            "permissions": permissions,
            "output": output,
        }),
    )
    .await
}

pub async fn unlock_pdf(input: &str, password: &str, output: &str) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_unlock_pdf",
        &serde_json::json!({ "input": input, "password": password, "output": output }),
    )
    .await
}

pub async fn images_to_pdf(images: &[String], output: &str) -> Result<u32, String> {
    tauri_invoke(
        "cmd_images_to_pdf",
        &serde_json::json!({ "images": images, "output": output }),
    )
    .await
}

pub async fn export_images(
    input: &str,
    output_dir: &str,
    format: &str,
    dpi: f32,
    pages: Option<&str>,
) -> Result<Vec<String>, String> {
    tauri_invoke(
        "cmd_export_images",
        &serde_json::json!({
            "input": input,
            "outputDir": output_dir,
            "format": format,
            "dpi": dpi,
            "pages": pages
        }),
    )
    .await
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WordConvertResult {
    pub pages: u32,
    pub engine: String,
    pub fallback_reason: Option<String>,
}

pub async fn docx_to_pdf(
    input: &str,
    output: &str,
    prefer_external: bool,
) -> Result<WordConvertResult, String> {
    tauri_invoke(
        "cmd_docx_to_pdf",
        &serde_json::json!({ "input": input, "output": output, "preferExternal": prefer_external }),
    )
    .await
}

pub async fn create_sample_pdf() -> Result<String, String> {
    tauri_invoke("cmd_create_sample_pdf", &serde_json::json!({})).await
}

pub async fn add_sticky_note(
    input: &str,
    page: u32,
    author: &str,
    comment: &str,
    x: f32,
    y: f32,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_add_sticky_note",
        &serde_json::json!({
            "input": input,
            "page": page,
            "author": author,
            "comment": comment,
            "x": x,
            "y": y,
            "output": output
        }),
    )
    .await
}

pub async fn list_annotations(path: &str) -> Result<Vec<DocumentAnnotation>, String> {
    tauri_invoke("cmd_list_annotations", &serde_json::json!({ "path": path })).await
}

pub async fn update_annotation(
    input: &str,
    page: u32,
    annot_index: usize,
    contents: Option<&str>,
    done: Option<bool>,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_update_annotation",
        &serde_json::json!({
            "input": input,
            "page": page,
            "annotIndex": annot_index,
            "contents": contents,
            "done": done,
            "output": output
        }),
    )
    .await
}

pub async fn delete_annotation(
    input: &str,
    page: u32,
    annot_index: usize,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_delete_annotation",
        &serde_json::json!({
            "input": input,
            "page": page,
            "annotIndex": annot_index,
            "output": output
        }),
    )
    .await
}

pub async fn list_ink_strokes(path: &str) -> Result<Vec<StoredInkStroke>, String> {
    tauri_invoke("cmd_list_ink_strokes", &serde_json::json!({ "path": path })).await
}

/// Erase stored strokes and add new ones in one save.
pub async fn edit_ink(
    input: &str,
    erase: &[InkStrokeRef],
    add: &[InkStroke],
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_edit_ink",
        &serde_json::json!({ "input": input, "erase": erase, "add": add, "output": output }),
    )
    .await
}

pub async fn crop_pages(input: &str, margins: CropMargins, output: &str) -> Result<u32, String> {
    tauri_invoke(
        "cmd_crop_pages",
        &serde_json::json!({ "input": input, "margins": margins, "output": output }),
    )
    .await
}

pub async fn add_header_footer_bates(
    input: &str,
    config: &HeaderFooterConfig,
    output: &str,
) -> Result<u32, String> {
    tauri_invoke(
        "cmd_add_header_footer_bates",
        &serde_json::json!({ "input": input, "config": config, "output": output }),
    )
    .await
}

pub async fn sanitize_pdf_deep(input: &str, output: &str) -> Result<SanitizeReport, String> {
    tauri_invoke(
        "cmd_sanitize_pdf_deep",
        &serde_json::json!({ "input": input, "output": output }),
    )
    .await
}

pub async fn compare_pdfs(path_a: &str, path_b: &str, page: u32) -> Result<CompareReport, String> {
    tauri_invoke(
        "cmd_compare_pdfs",
        &serde_json::json!({ "pathA": path_a, "pathB": path_b, "page": page }),
    )
    .await
}

pub async fn compare_pdfs_all_pages(
    path_a: &str,
    path_b: &str,
) -> Result<DocumentDiffReport, String> {
    tauri_invoke(
        "cmd_compare_pdfs_all_pages",
        &serde_json::json!({ "pathA": path_a, "pathB": path_b }),
    )
    .await
}

pub async fn resize_pages(
    input: &str,
    preset: &str,
    scale_content: bool,
    output: &str,
) -> Result<usize, String> {
    tauri_invoke(
        "cmd_resize_pages",
        &serde_json::json!({
            "input": input,
            "preset": preset,
            "scaleContent": scale_content,
            "output": output,
        }),
    )
    .await
}

pub async fn summarize_pdf(path: &str, max_points: usize) -> Result<PdfSummary, String> {
    tauri_invoke(
        "cmd_summarize_pdf",
        &serde_json::json!({ "path": path, "maxPoints": max_points }),
    )
    .await
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfCitation {
    pub path: String,
    pub cite_key: String,
    pub title: String,
    pub authors: Vec<String>,
    pub year: Option<u16>,
    pub doi: Option<String>,
    pub arxiv_id: Option<String>,
    pub bibtex: String,
    pub apa: String,
    pub ieee: String,
    pub markdown: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuoteCitation {
    pub path: String,
    pub file_name: String,
    pub page_number: u32,
    pub score: f32,
    pub quote: String,
    pub cite_key: String,
    pub inline_citation: String,
    pub citation: PdfCitation,
}

pub async fn extract_citation(path: &str) -> Result<PdfCitation, String> {
    tauri_invoke("cmd_extract_citation", &serde_json::json!({ "path": path })).await
}

pub async fn find_supporting_quotes(
    paths: &[String],
    claim: &str,
    max_results: usize,
) -> Result<Vec<QuoteCitation>, String> {
    tauri_invoke(
        "cmd_find_supporting_quotes",
        &serde_json::json!({
            "paths": paths,
            "claim": claim,
            "maxResults": max_results,
        }),
    )
    .await
}

pub async fn export_bibtex_library(paths: &[String]) -> Result<String, String> {
    tauri_invoke(
        "cmd_export_bibtex_library",
        &serde_json::json!({ "paths": paths }),
    )
    .await
}

pub async fn create_template_pdf(kind: &str, locale: &str) -> Result<String, String> {
    tauri_invoke(
        "cmd_create_template_pdf",
        &serde_json::json!({ "kind": kind, "locale": locale }),
    )
    .await
}

pub async fn inspect_page_elements(path: &str, page: u32) -> Result<PageEditableContent, String> {
    tauri_invoke(
        "cmd_inspect_page_elements",
        &serde_json::json!({ "path": path, "page": page }),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn edit_text_block(
    input: &str,
    page: u32,
    op_index: usize,
    new_text: &str,
    new_font_size: Option<f32>,
    font_family: Option<&str>,
    new_x_norm: Option<f32>,
    new_y_norm: Option<f32>,
    new_color: Option<RgbColor>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: bool,
    strikethrough: bool,
    align: Option<&str>,
    highlight_color: Option<RgbColor>,
    script: Option<&str>,
    letter_spacing: f32,
    line_height: f32,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_edit_text_block",
        &serde_json::json!({
            "input": input,
            "page": page,
            "opIndex": op_index,
            "newText": new_text,
            "newFontSize": new_font_size,
            "fontFamily": font_family,
            "newXNorm": new_x_norm,
            "newYNorm": new_y_norm,
            "newColor": new_color,
            "bold": bold,
            "italic": italic,
            "underline": underline,
            "strikethrough": strikethrough,
            "align": align,
            "highlightColor": highlight_color,
            "script": script,
            "letterSpacing": letter_spacing,
            "lineHeight": line_height,
            "output": output
        }),
    )
    .await
}

pub async fn list_system_fonts() -> Result<Vec<SystemFontFamily>, String> {
    tauri_invoke("cmd_list_system_fonts", &serde_json::json!({})).await
}

pub async fn check_default_pdf_app() -> bool {
    tauri_invoke::<bool, _>("cmd_check_default_pdf_app", &serde_json::json!({}))
        .await
        .unwrap_or(false)
}

pub async fn set_default_pdf_app() -> Result<String, String> {
    tauri_invoke("cmd_set_default_pdf_app", &serde_json::json!({})).await
}

pub async fn check_for_updates() -> Result<UpdateInfo, String> {
    tauri_invoke("cmd_check_for_updates", &serde_json::json!({})).await
}

pub async fn download_and_install_update(
    version: &str,
    asset_name: &str,
    asset_url: &str,
    reopen: &[String],
) -> Result<String, String> {
    tauri_invoke(
        "cmd_download_and_install_update",
        &serde_json::json!({
            "version": version,
            "assetName": asset_name,
            "assetUrl": asset_url,
            "reopen": reopen
        }),
    )
    .await
}

pub async fn open_external_url(url: &str) -> Result<(), String> {
    tauri_invoke_unit("cmd_open_external_url", &serde_json::json!({ "url": url })).await
}

pub async fn list_printers() -> Result<PrinterListInfo, String> {
    tauri_invoke("cmd_list_printers", &serde_json::json!({})).await
}

pub async fn print_pdf(opts: &PrintJobOptions) -> Result<u32, String> {
    tauri_invoke("cmd_print_pdf", &serde_json::json!({ "opts": opts })).await
}

pub async fn export_docx(input: &str, output: &str) -> Result<u32, String> {
    tauri_invoke(
        "cmd_export_docx",
        &serde_json::json!({ "input": input, "output": output }),
    )
    .await
}

pub async fn export_markdown(input: &str, output: &str) -> Result<u32, String> {
    tauri_invoke(
        "cmd_export_markdown",
        &serde_json::json!({ "input": input, "output": output }),
    )
    .await
}

pub async fn export_html(input: &str, output: &str) -> Result<u32, String> {
    tauri_invoke(
        "cmd_export_html",
        &serde_json::json!({ "input": input, "output": output }),
    )
    .await
}

pub async fn export_tables_csv(input: &str, output: &str) -> Result<usize, String> {
    tauri_invoke(
        "cmd_export_tables_csv",
        &serde_json::json!({ "input": input, "output": output }),
    )
    .await
}

pub async fn export_tables_xlsx(input: &str, output: &str) -> Result<usize, String> {
    tauri_invoke(
        "cmd_export_tables_xlsx",
        &serde_json::json!({ "input": input, "output": output }),
    )
    .await
}

pub async fn list_bookmarks(path: &str) -> Result<Vec<BookmarkItem>, String> {
    tauri_invoke("cmd_list_bookmarks", &serde_json::json!({ "path": path })).await
}

pub async fn set_bookmarks(
    input: &str,
    items: &[BookmarkItem],
    output: &str,
) -> Result<usize, String> {
    tauri_invoke(
        "cmd_set_bookmarks",
        &serde_json::json!({ "input": input, "items": items, "output": output }),
    )
    .await
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatternRedactReport {
    pub matches_redacted: usize,
    pub pages_affected: usize,
    pub matched_samples: Vec<String>,
}

pub async fn redact_patterns(
    input: &str,
    presets: &[String],
    custom_terms: &[String],
    case_sensitive: bool,
    pages: Option<&[u32]>,
    output: &str,
) -> Result<PatternRedactReport, String> {
    tauri_invoke(
        "cmd_redact_patterns",
        &serde_json::json!({
            "input": input,
            "presets": presets,
            "customTerms": custom_terms,
            "caseSensitive": case_sensitive,
            "pages": pages,
            "output": output
        }),
    )
    .await
}

pub async fn list_form_fields(path: &str) -> Result<Vec<FormFieldInfo>, String> {
    tauri_invoke("cmd_list_form_fields", &serde_json::json!({ "path": path })).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FormFieldKind {
    Text,
    Checkbox,
    Radio,
    Dropdown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewFormField {
    pub page_number: u32,
    pub name: String,
    pub kind: FormFieldKind,
    pub rect: NormalizedRect,
    #[serde(default)]
    pub default_value: Option<String>,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub multiline: bool,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub font_size: Option<f32>,
}

pub async fn fill_form_fields(
    input: &str,
    values: &HashMap<String, String>,
    output: &str,
) -> Result<usize, String> {
    tauri_invoke(
        "cmd_fill_form_fields",
        &serde_json::json!({ "input": input, "values": values, "output": output }),
    )
    .await
}

pub async fn add_form_fields(
    input: &str,
    fields: &[NewFormField],
    output: &str,
) -> Result<usize, String> {
    tauri_invoke(
        "cmd_add_form_fields",
        &serde_json::json!({ "input": input, "fields": fields, "output": output }),
    )
    .await
}

pub async fn flatten_pdf(input: &str, output: &str) -> Result<usize, String> {
    tauri_invoke(
        "cmd_flatten_pdf",
        &serde_json::json!({ "input": input, "output": output }),
    )
    .await
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexUpdateReport {
    pub index_path: String,
    pub total_documents: usize,
    pub indexed_documents: usize,
    pub skipped_unchanged: usize,
    pub pruned_documents: usize,
    pub failed_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexSearchHit {
    pub path: String,
    pub page_number: u32,
    pub match_count: usize,
    pub score: f32,
    pub snippet: String,
}

pub async fn build_or_update_search_index(
    dir: &str,
    index_path: &str,
    recursive: bool,
) -> Result<IndexUpdateReport, String> {
    tauri_invoke(
        "cmd_build_or_update_search_index",
        &serde_json::json!({
            "dir": dir,
            "indexPath": index_path,
            "recursive": recursive,
        }),
    )
    .await
}

pub async fn search_local_index(
    index_path: &str,
    query: &str,
    max_results: usize,
) -> Result<Vec<IndexSearchHit>, String> {
    tauri_invoke(
        "cmd_search_local_index",
        &serde_json::json!({
            "indexPath": index_path,
            "query": query,
            "maxResults": max_results,
        }),
    )
    .await
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeasurementResult {
    pub page_number: u32,
    pub kind: String,
    pub unit: String,
    pub value: f64,
    pub formatted: String,
    pub raw_value_pt: f64,
    pub scale_units_per_pt: f64,
}

pub async fn annotate_measurement(
    input: &str,
    page: u32,
    kind: &str,
    points: &[NormPoint],
    unit: &str,
    scale_ratio: Option<&str>,
    output: &str,
) -> Result<MeasurementResult, String> {
    tauri_invoke(
        "cmd_annotate_measurement",
        &serde_json::json!({
            "input": input,
            "page": page,
            "kind": kind,
            "points": points,
            "unit": unit,
            "scaleRatio": scale_ratio,
            "output": output,
        }),
    )
    .await
}

pub async fn preflight_audit_with_profile(
    path: &str,
    profile: &str,
) -> Result<PreflightReport, String> {
    tauri_invoke(
        "cmd_preflight_audit",
        &serde_json::json!({ "path": path, "profile": profile }),
    )
    .await
}

pub async fn validate_pdfa(path: &str, level: &str) -> Result<PdfAReport, String> {
    tauri_invoke(
        "cmd_validate_pdfa",
        &serde_json::json!({ "path": path, "level": level }),
    )
    .await
}

pub async fn convert_to_pdfa(
    input: &str,
    level: &str,
    embed_fonts: bool,
    output: &str,
) -> Result<PdfAConversionReport, String> {
    tauri_invoke(
        "cmd_convert_to_pdfa",
        &serde_json::json!({
            "input": input,
            "level": level,
            "embedFonts": embed_fonts,
            "output": output,
        }),
    )
    .await
}

pub async fn insert_blank_page(input: &str, after_page: u32, output: &str) -> Result<u32, String> {
    tauri_invoke(
        "cmd_insert_blank_page",
        &serde_json::json!({ "input": input, "afterPage": after_page, "output": output }),
    )
    .await
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrEngineLanguages {
    pub engine: String,
    pub languages: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PpocrPackFileStatus {
    pub name: String,
    pub present: bool,
    pub verified: bool,
    /// Actual size on disk in bytes; `0` when absent.
    pub size: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PpocrPackStatus {
    pub installed: bool,
    pub orientation_installed: bool,
    pub verified: bool,
    pub models_dir: Option<String>,
    /// Expected size of the full pack in bytes.
    pub total_bytes: u64,
    pub files: Vec<PpocrPackFileStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrStatus {
    pub available: bool,
    pub engines: Vec<String>,
    pub default_engine: String,
    pub languages: Vec<String>,
    /// Installed languages grouped by engine (absent in older backends).
    #[serde(default)]
    pub engine_languages: Vec<OcrEngineLanguages>,
    /// PP-OCR Arabic-script model pack state (absent in older backends).
    #[serde(default)]
    pub ppocr_pack: PpocrPackStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrWord {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub confidence: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrPageResult {
    pub page: u32,
    pub word_count: usize,
    pub text: String,
    #[serde(default)]
    pub words: Vec<OcrWord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrResult {
    pub engine_used: String,
    pub language: String,
    pub pages_processed: usize,
    pub total_words: usize,
    pub text: String,
    pub pages: Vec<OcrPageResult>,
}

pub async fn ocr_status() -> Result<OcrStatus, String> {
    tauri_invoke("cmd_ocr_status", &serde_json::json!({})).await
}

/// Download (or repair) the PP-OCR Arabic-script model pack. Fails with the
/// exact error string `"cancelled"` when cancelled via [`cancel_ppocr_download`].
pub async fn download_ppocr_pack() -> Result<PpocrPackStatus, String> {
    tauri_invoke("cmd_download_ppocr_pack", &serde_json::json!({})).await
}

pub async fn cancel_ppocr_download() -> Result<(), String> {
    tauri_invoke_unit("cmd_cancel_ppocr_download", &serde_json::json!({})).await
}

/// Progress payload of the `ocr-models-progress` event; `downloaded` counts the
/// whole pack against `total`, across all three files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrModelsProgress {
    pub stage: String,
    pub file: String,
    pub downloaded: u64,
    pub total: u64,
}

/// Subscribe to model-pack download progress, on the same pattern as the
/// `ocr-progress` listener in the studio.
pub fn listen_ocr_models_progress<F>(mut handler: F)
where
    F: FnMut(OcrModelsProgress) + 'static,
{
    listen_tauri_event("ocr-models-progress", move |payload| {
        if let Ok(progress) = serde_json::from_value::<OcrModelsProgress>(payload) {
            handler(progress);
        }
    });
}

#[allow(clippy::too_many_arguments)]
pub async fn ocr_pdf(
    input: &str,
    output: Option<&str>,
    pages: Option<&[u32]>,
    lang: &str,
    dpi: u32,
    engine: &str,
    force: bool,
    models_dir: Option<&str>,
) -> Result<OcrResult, String> {
    tauri_invoke(
        "cmd_ocr_pdf",
        &serde_json::json!({
            "input": input,
            "output": output,
            "pages": pages,
            "lang": lang,
            "dpi": dpi,
            "engine": engine,
            "force": force,
            "models_dir": models_dir
        }),
    )
    .await
}

/// A file that can be inserted from, as reported by the backend probe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InsertFileInfo {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
    pub page_count: u32,
}

/// One source file plus its page selection (`"1,5-9,12"`; `None` = all).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InsertSource {
    pub path: String,
    pub pages: Option<String>,
}

/// Where inserted pages land. Page numbers are 1-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InsertDestination {
    BeforePage { page: u32 },
    AfterPage { page: u32 },
    Start,
    End,
}

pub async fn probe_insert_file(path: &str) -> Result<InsertFileInfo, String> {
    tauri_invoke(
        "cmd_probe_insert_file",
        &serde_json::json!({ "path": path }),
    )
    .await
}

pub async fn insert_pages_from_files(
    input: &str,
    sources: &[InsertSource],
    destination: InsertDestination,
    output: &str,
) -> Result<u32, String> {
    tauri_invoke(
        "cmd_insert_pages_from_files",
        &serde_json::json!({
            "input": input,
            "sources": sources,
            "destination": destination,
            "output": output
        }),
    )
    .await
}

pub async fn scan_to_pdf() -> Result<String, String> {
    tauri_invoke("cmd_scan_to_pdf", &serde_json::json!({})).await
}

pub async fn scan_insert_page(input: &str, after_page: u32, output: &str) -> Result<u32, String> {
    tauri_invoke(
        "cmd_scan_insert_page",
        &serde_json::json!({
            "input": input,
            "afterPage": after_page,
            "output": output
        }),
    )
    .await
}

pub fn format_scan_error(
    i18n: &crate::i18n::I18n,
    err: &str,
) -> (crate::types::StatusKind, String) {
    use crate::types::StatusKind;
    match err {
        "SCAN_CANCELED" => (StatusKind::Idle, i18n.t("scan.canceled", "Scan canceled.")),
        "NO_SCANNER" => (
            StatusKind::Err,
            i18n.t(
                "scan.no_scanner",
                "No scanner detected. Connect a WIA or SANE scanner and try again, or use Images to PDF.",
            ),
        ),
        "SCAN_NO_SANE" => (
            StatusKind::Err,
            i18n.t(
                "scan.no_sane",
                "Scanner utility scanimage (SANE) is not installed on this Linux system.",
            ),
        ),
        "SCAN_MACOS_GUIDE" => (
            StatusKind::Idle,
            i18n.t(
                "scan.macos_guide",
                "On macOS, scan using Apple Image Capture or Preview, then open or use Insert Pages from File.",
            ),
        ),
        "SCAN_UNSUPPORTED" => (
            StatusKind::Idle,
            i18n.t(
                "scan.unsupported",
                "Direct hardware scanning is available on Windows and Linux. Use Images to PDF or Insert Pages from File.",
            ),
        ),
        other => (StatusKind::Err, other.to_string()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookmarkSplitFile {
    pub title: String,
    pub start_page: u32,
    pub end_page: u32,
    pub path: String,
}

pub async fn burst_pdf(
    input: &str,
    pages_per_chunk: u32,
    output_dir: &str,
) -> Result<Vec<String>, String> {
    tauri_invoke(
        "cmd_burst_pdf",
        &serde_json::json!({
            "input": input,
            "pagesPerChunk": pages_per_chunk,
            "outputDir": output_dir
        }),
    )
    .await
}

pub async fn split_pdf_by_bookmarks(
    input: &str,
    max_depth: u32,
    output_dir: &str,
) -> Result<Vec<BookmarkSplitFile>, String> {
    tauri_invoke(
        "cmd_split_pdf_by_bookmarks",
        &serde_json::json!({
            "input": input,
            "maxDepth": max_depth,
            "outputDir": output_dir
        }),
    )
    .await
}

pub async fn insert_image_on_page(
    input: &str,
    page: u32,
    image_path: &str,
    rect: NormalizedRect,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_insert_image_on_page",
        &serde_json::json!({
            "input": input,
            "page": page,
            "imagePath": image_path,
            "rect": rect,
            "output": output
        }),
    )
    .await
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImagePreviewDto {
    pub data_url: String,
    pub width: u32,
    pub height: u32,
}

pub async fn read_image_preview(path: &str) -> Result<ImagePreviewDto, String> {
    tauri_invoke(
        "cmd_read_image_preview",
        &serde_json::json!({ "path": path }),
    )
    .await
}

pub async fn clipboard_image() -> Result<Option<String>, String> {
    tauri_invoke("cmd_clipboard_image", &serde_json::json!({})).await
}

pub async fn find_replace_text(
    input: &str,
    find: &str,
    replace: &str,
    page: Option<u32>,
    output: &str,
) -> Result<usize, String> {
    tauri_invoke(
        "cmd_find_replace_text",
        &serde_json::json!({
            "input": input,
            "find": find,
            "replace": replace,
            "page": page,
            "output": output
        }),
    )
    .await
}

pub async fn replace_pdf_image(
    input: &str,
    page: u32,
    xobject_name: &str,
    new_image_path: &str,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_replace_pdf_image",
        &serde_json::json!({
            "input": input,
            "page": page,
            "xobjectName": xobject_name,
            "newImagePath": new_image_path,
            "output": output
        }),
    )
    .await
}

pub async fn transform_pdf_object(
    input: &str,
    page: u32,
    kind: EditableObjectKind,
    op_index: usize,
    rect: NormalizedRect,
    duplicate: bool,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_transform_pdf_object",
        &serde_json::json!({
            "input": input, "page": page, "kind": kind, "opIndex": op_index,
            "rect": rect, "duplicate": duplicate, "output": output,
        }),
    )
    .await
}

pub async fn delete_pdf_image(
    input: &str,
    page: u32,
    op_index: usize,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_delete_pdf_image",
        &serde_json::json!({
            "input": input,
            "page": page,
            "opIndex": op_index,
            "output": output
        }),
    )
    .await
}

pub async fn rotate_pdf_image(
    input: &str,
    page: u32,
    op_index: usize,
    degrees: i32,
    output: &str,
) -> Result<(), String> {
    tauri_invoke_unit(
        "cmd_rotate_pdf_image",
        &serde_json::json!({
            "input": input,
            "page": page,
            "opIndex": op_index,
            "degrees": degrees,
            "output": output
        }),
    )
    .await
}

// ---------------------------------------------------------------------------
// Browser localStorage Helpers (Recent files, Themes, Spaces, Crash Recovery)
// ---------------------------------------------------------------------------

pub fn storage_get(key: &str) -> Option<String> {
    web_sys::window()?
        .local_storage()
        .ok()??
        .get_item(key)
        .ok()?
}

pub fn storage_set(key: &str, value: &str) {
    if let Some(Some(storage)) = web_sys::window().and_then(|w| w.local_storage().ok()) {
        let _ = storage.set_item(key, value);
    }
}

pub fn storage_remove(key: &str) {
    if let Some(Some(storage)) = web_sys::window().and_then(|w| w.local_storage().ok()) {
        let _ = storage.remove_item(key);
    }
}

fn set_root_attribute(name: &str, value: &str) {
    if let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
    {
        let _ = el.set_attribute(name, value);
    }
}

/// Let `macos.css` style the window natively on a Mac.
pub fn mark_platform() {
    if crate::i18n::is_mac() {
        set_root_attribute("data-platform", "macos");
    }
}

/// Full-screen windows have no traffic lights, so the toolbar can use that space.
pub fn set_document_fullscreen(fullscreen: bool) {
    set_root_attribute("data-fullscreen", if fullscreen { "true" } else { "false" });
}

pub fn set_document_theme(theme: &str) {
    set_root_attribute("data-theme", theme);
}

pub fn now_hhmm() -> String {
    let d = js_sys::Date::new_0();
    format!("{:02}:{:02}", d.get_hours(), d.get_minutes())
}

#[cfg(test)]
mod insert_wire_tests {
    use super::{
        BookmarkItem, DocumentDiffReport, FormFieldKind, InsertDestination, InsertSource,
        NewFormField, NormalizedRect, PatternRedactReport, PdfAConversionReport, PdfALevel,
        PdfAReport, PdfASeverity, ProtectPermissions, SanitizeReport,
    };

    #[test]
    fn insert_dtos_match_backend_wire_shape() {
        let dest = serde_json::to_string(&InsertDestination::BeforePage { page: 2 }).unwrap();
        assert_eq!(dest, r#"{"kind":"before_page","page":2}"#);
        let dest = serde_json::to_string(&InsertDestination::End).unwrap();
        assert_eq!(dest, r#"{"kind":"end"}"#);
        let source = serde_json::to_string(&InsertSource {
            path: "/tmp/a.pdf".to_string(),
            pages: Some("1,3".to_string()),
        })
        .unwrap();
        assert_eq!(source, r#"{"path":"/tmp/a.pdf","pages":"1,3"}"#);
    }

    #[test]
    fn bookmark_and_pattern_redact_dtos_match_backend_wire_shape() {
        let bm = BookmarkItem {
            title: "Chapter 1".to_string(),
            page_number: Some(3),
            depth: 1,
        };
        let bm_json = serde_json::to_string(&bm).unwrap();
        assert_eq!(
            bm_json,
            r#"{"title":"Chapter 1","page_number":3,"depth":1}"#
        );
        let report: PatternRedactReport = serde_json::from_str(
            r#"{"matches_redacted":4,"pages_affected":2,"matched_samples":["a***@b.com"]}"#,
        )
        .unwrap();
        assert_eq!(report.matches_redacted, 4);
        assert_eq!(report.pages_affected, 2);
        assert_eq!(report.matched_samples, vec!["a***@b.com"]);
    }

    #[test]
    fn new_form_field_dto_matches_backend_wire_shape() {
        let field = NewFormField {
            page_number: 2,
            name: "country".to_string(),
            kind: FormFieldKind::Dropdown,
            rect: NormalizedRect {
                x: 0.1,
                y: 0.2,
                width: 0.3,
                height: 0.05,
            },
            default_value: Some("ID".to_string()),
            options: vec!["ID".to_string(), "US".to_string()],
            multiline: false,
            read_only: false,
            font_size: None,
        };
        let json = serde_json::to_string(&field).unwrap();
        assert!(json.contains(r#""kind":"dropdown""#));
        assert!(json.contains(r#""page_number":2"#));
        assert!(json.contains(r#""options":["ID","US"]"#));
    }

    #[test]
    fn pdfa_report_dtos_deserialize_backend_wire_shape() {
        let report: PdfAReport = serde_json::from_str(
            r#"{
                "level": "pdfa2b",
                "compliant": false,
                "pdf_version": "1.7",
                "declared_part": "2",
                "declared_conformance": "B",
                "has_xmp_metadata": true,
                "has_output_intent": false,
                "embedded_fonts": ["DejaVuSans"],
                "unembedded_fonts": ["Helvetica"],
                "errors": [{"code":"FONT_NOT_EMBEDDED","severity":"error","clause":"6.2.11.4","message":"Helvetica is not embedded"}],
                "warnings": [{"code":"NO_OUTPUT_INTENT","severity":"warning","clause":"6.2.4","message":"Missing OutputIntent"}]
            }"#,
        )
        .unwrap();
        assert_eq!(report.level, PdfALevel::PdfA2b);
        assert!(!report.compliant);
        assert_eq!(report.errors[0].severity, PdfASeverity::Error);
        assert_eq!(report.warnings[0].severity, PdfASeverity::Warning);

        let conv: PdfAConversionReport = serde_json::from_str(
            r#"{
                "level": "pdfa1b",
                "pdf_version": "1.4",
                "actions_taken": ["Wrote pdfaid XMP metadata"],
                "compliant": true,
                "remaining_errors": [],
                "warnings": []
            }"#,
        )
        .unwrap();
        assert_eq!(conv.level, PdfALevel::PdfA1b);
        assert!(conv.compliant);
        assert_eq!(conv.actions_taken.len(), 1);
    }

    #[test]
    fn sanitize_and_document_diff_dtos_deserialize_backend_wire_shape() {
        let san: SanitizeReport = serde_json::from_str(
            r#"{
                "info_removed": 1,
                "xmp_streams_removed": 1,
                "embedded_files_removed": 2,
                "javascript_removed": 0,
                "actions_removed": 1,
                "piece_info_removed": 0,
                "total_removed": 5
            }"#,
        )
        .unwrap();
        assert_eq!(san.total_removed, 5);
        assert_eq!(san.embedded_files_removed, 2);

        let diff: DocumentDiffReport = serde_json::from_str(
            r#"{
                "pages_a": 2,
                "pages_b": 2,
                "pages_changed": 1,
                "total_added_lines": 3,
                "total_removed_lines": 1,
                "pages": [
                    {"page_number": 1, "status": "unchanged", "added_lines": [], "removed_lines": []},
                    {"page_number": 2, "status": "modified", "added_lines": ["new"], "removed_lines": ["old"]}
                ]
            }"#,
        )
        .unwrap();
        assert_eq!(diff.pages_changed, 1);
        assert_eq!(diff.pages[1].page_number, 2);
        assert_eq!(diff.pages[1].status, "modified");
    }

    #[test]
    fn protect_permissions_dto_matches_backend_wire_shape() {
        let perms = ProtectPermissions {
            allow_printing: true,
            allow_high_quality_printing: false,
            allow_copying: false,
            ..Default::default()
        };
        let json = serde_json::to_string(&perms).unwrap();
        assert!(json.contains(r#""allow_printing":true"#));
        assert!(json.contains(r#""allow_high_quality_printing":false"#));
        assert!(json.contains(r#""allow_copying":false"#));
        assert!(json.contains(r#""allow_document_assembly":true"#));
    }
}
