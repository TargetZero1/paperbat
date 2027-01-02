#![forbid(unsafe_code)]

#[cfg(target_os = "android")]
mod android_file_import;
#[cfg(not(target_os = "android"))]
mod clipboard;
#[cfg(target_os = "macos")]
mod default_app;
#[cfg(target_os = "macos")]
mod macos;
mod ocr_models;
mod printing;
mod scanner;
mod updater;
mod word_engine;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use pdf_core::{
    AddTextOptions, AppearanceLabels, BookmarkItem, CertSignOptions, CompressOptions,
    CompressPreset, CompressionReport, CropMargins, DocumentAnnotation, DocumentDiffReport,
    FormFieldInfo,
    HeaderFooterConfig, ImageExportFormat, IndexSearchHit, IndexUpdateReport, InkStroke,
    InkStrokeRef, InsertDestination, InsertFileInfo, InsertSource, MeasurementCalibration,
    MeasurementKind, MeasurementResult, MeasurementUnit, NewFormField, NewIdentity, NormPoint,
    NormalizedRect, OcrResult, OcrRunOptions, OcrStatus, PageEditableContent, PageSizePreset,
    PageTransform,
    PdfAConversionReport, PdfALevel, PdfAReport, PdfCitation, PdfError, PdfMetadata, PdfRenderCache,
    PdfSummary, PreflightProfile, PreflightReport, ProtectPermissions, QuoteCitation,
    RedactPreset, RgbColor, SanitizeReport, SearchHit, SignatureExtractOptions, SignatureInfo,
    SigningIdentity,
    SigningIdentityInfo, SigningTime, StoredInkStroke, SystemFontFamily, TemplateKind,
    TextEditStyle, TextMarkupKind, add_form_fields, add_header_footer_bates, add_highlight_rect,
    add_redact_rect, add_stamp, add_sticky_note, add_text_annotation_rich, add_text_highlight,
    add_text_markup, add_watermark, annotate_measurement, build_or_update_search_index, burst_pdf,
    compare_pdfs, compare_pdfs_all_pages,
    compress_pdf, convert_to_pdfa_with_fonts, create_identity_pkcs12, create_sample_pdf, create_template_pdf_localized,
    crop_page_to_rect, crop_pages, delete_annotation, delete_pdf_image, docx_to_pdf, edit_ink,
    edit_text_block_styled, export_bibtex_library, export_pages_to_images, export_tables_to_csv,
    export_tables_to_xlsx, export_to_docx, export_to_html, export_to_markdown, extract_citation,
    extract_signature_image, extract_text,
    fill_form_fields, find_and_replace_text, find_supporting_quotes, flatten_pdf, images_to_pdf,
    insert_blank_page, insert_image_on_page, insert_pages_from_files, inspect_page_elements,
    inspect_pdf, inspect_pdf_unlocked, inspect_signatures, list_annotations, list_bookmarks,
    list_form_fields, list_ink_strokes, list_system_fonts, merge_pdfs, ocr_pdf_with_progress,
    ocr_status, parse_page_ranges, preflight_audit_with_profile, probe_insert_file, protect_pdf,
    protect_pdf_with_permissions,
    read_image_preview_png, redact_text_patterns, reorder_and_transform, replace_pdf_image,
    resize_pages, rotate_pdf_image, sanitize_metadata, sanitize_pdf_deep, search_local_index,
    search_text, set_bookmarks,
    sign_pdf_with_certificate, split_pdf, split_pdf_by_bookmarks, stamp_signature_png_pages,
    summarize_pdf, unlock_pdf, update_annotation, update_metadata, validate_pdfa,
    write_identity_file,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tauri::{Emitter, Manager, WindowEvent};
#[cfg(not(target_os = "android"))]
use tauri::{
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);
static FRONTEND_READY: AtomicBool = AtomicBool::new(false);
#[cfg(not(target_os = "android"))]
static TRAY_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Whether closing the main window hides it to the system tray (Windows)
/// instead of quitting. Persisted in `settings.json`; defaults to the
/// previous always-hide behaviour.
#[cfg(not(target_os = "android"))]
static CLOSE_TO_TRAY: AtomicBool = AtomicBool::new(true);
#[cfg(not(target_os = "android"))]
static SHOW_TRAY_ICON: AtomicBool = AtomicBool::new(true);
static HAS_UNSAVED_TABS: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSettings {
    #[serde(default = "default_close_to_tray", alias = "close_to_tray")]
    pub close_to_tray: bool,
    #[serde(default = "default_show_tray_icon", alias = "show_tray_icon")]
    pub show_tray_icon: bool,
    /// Opt-in: use installed LibreOffice/Word for Word to PDF (issue #84).
    #[serde(default, alias = "word_external_engine")]
    pub word_external_engine: bool,
}

fn default_close_to_tray() -> bool {
    true
}

fn default_show_tray_icon() -> bool {
    true
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            close_to_tray: default_close_to_tray(),
            show_tray_icon: default_show_tray_icon(),
            word_external_engine: false,
        }
    }
}

fn normalize_desktop_settings(mut settings: DesktopSettings) -> DesktopSettings {
    // Never allow hiding the window to a tray that is turned off.
    if !settings.show_tray_icon {
        settings.close_to_tray = false;
    }
    settings
}

#[cfg(any(test, not(target_os = "android")))]
fn parse_desktop_settings(contents: &str) -> DesktopSettings {
    normalize_desktop_settings(serde_json::from_str(contents).unwrap_or_default())
}

#[cfg(not(target_os = "android"))]
struct TrayHandleState(Mutex<Option<(tauri::tray::TrayIcon, CheckMenuItem<tauri::Wry>)>>);

#[cfg(not(target_os = "android"))]
fn settings_path(app: &tauri::AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("settings.json"))
}

#[cfg(not(target_os = "android"))]
fn load_desktop_settings(app: &tauri::AppHandle) -> DesktopSettings {
    settings_path(app)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|contents| parse_desktop_settings(&contents))
        .unwrap_or_default()
}

#[cfg(not(target_os = "android"))]
fn save_desktop_settings(app: &tauri::AppHandle, settings: &DesktopSettings) {
    let Some(path) = settings_path(app) else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(contents) = serde_json::to_string_pretty(settings) {
        let _ = std::fs::write(path, contents);
    }
}

#[tauri::command]
fn cmd_get_desktop_settings(app: tauri::AppHandle) -> DesktopSettings {
    #[cfg(not(target_os = "android"))]
    {
        load_desktop_settings(&app)
    }
    #[cfg(target_os = "android")]
    {
        let _ = app;
        DesktopSettings::default()
    }
}

#[tauri::command]
fn cmd_save_desktop_settings(
    app: tauri::AppHandle,
    settings: DesktopSettings,
) -> Result<DesktopSettings, String> {
    let normalized = normalize_desktop_settings(settings);
    #[cfg(not(target_os = "android"))]
    {
        CLOSE_TO_TRAY.store(normalized.close_to_tray, Ordering::SeqCst);
        SHOW_TRAY_ICON.store(normalized.show_tray_icon, Ordering::SeqCst);
        if let Some(state) = app.try_state::<TrayHandleState>()
            && let Ok(guard) = state.0.lock()
            && let Some((tray, close_item)) = guard.as_ref()
        {
            let _ = close_item.set_checked(normalized.close_to_tray);
            let _ = close_item.set_enabled(normalized.show_tray_icon);
            let _ = tray.set_visible(normalized.show_tray_icon);
        }
        save_desktop_settings(&app, &normalized);
        let _ = app.emit("desktop-settings-changed", normalized.clone());
    }
    #[cfg(target_os = "android")]
    {
        let _ = app;
    }
    Ok(normalized)
}

#[tauri::command]
fn cmd_set_unsaved_state(has_unsaved: bool) {
    HAS_UNSAVED_TABS.store(has_unsaved, Ordering::SeqCst);
}

/// Switch the native macOS menu bar and window title to the UI language.
#[tauri::command]
fn cmd_apply_locale(app: tauri::AppHandle, code: String) {
    #[cfg(target_os = "macos")]
    macos::apply_locale(&app, &code);
    #[cfg(not(target_os = "macos"))]
    let _ = (app, code);
}

struct StartupFiles(Mutex<Vec<String>>);

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn extract_pdf_args(args: &[String], base_dir: Option<&std::path::Path>) -> Vec<String> {
    let cwd = base_dir
        .map(std::path::Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok());

    args.iter()
        .skip(1)
        .filter_map(|raw| {
            let trimmed = raw.trim().trim_matches('"');
            if trimmed.is_empty() || trimmed.starts_with('-') {
                return None;
            }
            let normalized = if cfg!(windows) {
                if let Some(rest) = trimmed.strip_prefix("file:///") {
                    percent_decode(rest).replace('/', std::path::MAIN_SEPARATOR_STR)
                } else {
                    trimmed.to_string()
                }
            } else if let Some(rest) = trimmed.strip_prefix("file://") {
                percent_decode(rest)
            } else {
                trimmed.to_string()
            };
            let lo = normalized.to_ascii_lowercase();
            if !(lo.ends_with(".pdf") || lo.ends_with(".docx")) {
                return None;
            }
            let path = PathBuf::from(&normalized);
            let resolved = if path.is_relative() {
                cwd.as_ref().map(|d| d.join(&path)).unwrap_or(path)
            } else {
                path
            };
            resolved
                .exists()
                .then(|| resolved.to_string_lossy().into_owned())
        })
        .collect()
}

#[cfg(target_os = "android")]
fn show_main_window(_app: &tauri::AppHandle) {}

#[cfg(not(target_os = "android"))]
fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Quit, asking first when documents have unsaved edits.
fn request_quit(app: &tauri::AppHandle) {
    if FRONTEND_READY.load(Ordering::SeqCst) && HAS_UNSAVED_TABS.load(Ordering::SeqCst) {
        show_main_window(app);
        let _ = app.emit("confirm-quit-unsaved", ());
    } else {
        cleanup_session_temp();
        app.exit(0);
    }
}

#[tauri::command]
fn cmd_get_startup_files(state: tauri::State<'_, StartupFiles>) -> Vec<String> {
    FRONTEND_READY.store(true, Ordering::SeqCst);
    state
        .0
        .lock()
        .map(|mut guard| std::mem::take(&mut *guard))
        .unwrap_or_default()
}

pub(crate) fn session_temp_dir() -> PathBuf {
    std::env::temp_dir().join(format!("paperbat-session-{}", std::process::id()))
}

pub(crate) fn next_temp_seq() -> u64 {
    TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
}

fn cleanup_session_temp() {
    let dir = session_temp_dir();
    if dir.exists() {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[tauri::command]
fn cmd_toggle_fullscreen(app: tauri::AppHandle) -> Result<bool, String> {
    #[cfg(not(target_os = "android"))]
    {
        if let Some(window) = app.get_webview_window("main") {
            let cur = window.is_fullscreen().unwrap_or(false);
            window.set_fullscreen(!cur).map_err(|e| e.to_string())?;
            return Ok(!cur);
        }
    }
    let _ = app;
    Ok(false)
}

#[tauri::command]
async fn cmd_import_android_file(app: tauri::AppHandle, uri: String) -> Result<String, String> {
    if !uri.starts_with("content://") {
        return Ok(uri);
    }
    #[cfg(target_os = "android")]
    {
        return app
            .state::<android_file_import::AndroidFileImport<tauri::Wry>>()
            .import_file(&uri);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(uri)
    }
}

#[tauri::command]
async fn cmd_update_metadata(
    input: String,
    title: Option<String>,
    author: Option<String>,
    subject: Option<String>,
    keywords: Option<String>,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        update_metadata(
            &PathBuf::from(input),
            title.as_deref(),
            author.as_deref(),
            subject.as_deref(),
            keywords.as_deref(),
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn cmd_quit_app(app: tauri::AppHandle) {
    cleanup_session_temp();
    app.exit(0);
}

#[derive(Serialize)]
struct RenderedPageDto {
    page_number: u32,
    width: u32,
    height: u32,
    data_url: String,
}

#[derive(Serialize)]
struct CompareReportDto {
    page_number: u32,
    pages_a: u32,
    pages_b: u32,
    diff_pixel_percent: f32,
    diff_data_url: String,
    added_lines: Vec<String>,
    removed_lines: Vec<String>,
}

#[tauri::command]
fn cmd_create_temp_output(prefix: String) -> Result<String, String> {
    let dir = session_temp_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let safe_prefix: String = prefix
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(24)
        .collect();
    let name = format!(
        "{}_{}_{}.pdf",
        if safe_prefix.is_empty() {
            "edit"
        } else {
            &safe_prefix
        },
        std::process::id(),
        seq
    );
    Ok(dir.join(name).to_string_lossy().to_string())
}

#[tauri::command]
async fn cmd_copy_file(from: String, to: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let src = PathBuf::from(&from);
        let dst = PathBuf::from(&to);
        if src == dst {
            return Ok(());
        }
        let is_pdf = |p: &std::path::Path| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        };
        if !is_pdf(&src) || !is_pdf(&dst) {
            return Err("Only .pdf files may be saved through cmd_copy_file".to_string());
        }
        let parent = dst
            .parent()
            .ok_or_else(|| "Destination path has no parent directory".to_string())?;
        let tmp = parent.join(format!(
            ".paperbat-save-{}-{}.tmp",
            std::process::id(),
            TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::copy(&src, &tmp).map_err(|e| e.to_string())?;
        if let Err(err) = std::fs::rename(&tmp, &dst) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.to_string());
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn cmd_inspect_pdf(path: String) -> Result<PdfMetadata, String> {
    tauri::async_runtime::spawn_blocking(move || inspect_pdf_unlocked(&PathBuf::from(path)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| match e {
            PdfError::PasswordRequired => "PASSWORD_REQUIRED".to_string(),
            other => other.to_string(),
        })
}

#[tauri::command]
async fn cmd_render_cropped_page(
    path: String,
    page: u32,
    rect: NormalizedRect,
    extra_rotation: i32,
    scale: f32,
) -> Result<RenderedPageDto, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = std::env::temp_dir().join(format!(
            "paperbat-crop-preview-{}-{seq}.pdf",
            std::process::id()
        ));
        let res = (|| -> Result<RenderedPageDto, pdf_core::PdfError> {
            crop_page_to_rect(&PathBuf::from(&path), page, rect, extra_rotation, &tmp)?;
            let rendered = pdf_core::render_page_png(&tmp, 1, scale)?;
            let data_url = format!(
                "data:image/png;base64,{}",
                STANDARD.encode(&rendered.png_bytes)
            );
            Ok(RenderedPageDto {
                page_number: page,
                width: rendered.width,
                height: rendered.height,
                data_url,
            })
        })();
        let _ = std::fs::remove_file(&tmp);
        res
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_render_page(
    cache: tauri::State<'_, PdfRenderCache>,
    path: String,
    page: u32,
    scale: f32,
) -> Result<RenderedPageDto, String> {
    let cache = cache.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let rendered = cache.render_page_png(&PathBuf::from(path), page, scale)?;
        let data_url = format!(
            "data:image/png;base64,{}",
            STANDARD.encode(&rendered.png_bytes)
        );
        Ok::<_, pdf_core::PdfError>(RenderedPageDto {
            page_number: rendered.page_number,
            width: rendered.width,
            height: rendered.height,
            data_url,
        })
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_extract_text(path: String, pages: Option<String>) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let pb = PathBuf::from(&path);
        let selected = match pages {
            Some(spec) if !spec.trim().is_empty() => {
                let meta = inspect_pdf(&pb)?;
                Some(parse_page_ranges(&spec, meta.page_count)?)
            }
            _ => None,
        };
        extract_text(&pb, selected.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_search_text(path: String, query: String) -> Result<Vec<SearchHit>, String> {
    tauri::async_runtime::spawn_blocking(move || search_text(&PathBuf::from(path), &query))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_merge_pdfs(inputs: Vec<String>, output: String) -> Result<u32, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let paths: Vec<PathBuf> = inputs.into_iter().map(PathBuf::from).collect();
        merge_pdfs(&paths, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_split_pdf(input: String, pages: String, output: String) -> Result<u32, String> {
    tauri::async_runtime::spawn_blocking(move || {
        split_pdf(&PathBuf::from(input), &pages, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_save_organized(
    input: String,
    transforms: Vec<PageTransform>,
    output: String,
) -> Result<u32, String> {
    tauri::async_runtime::spawn_blocking(move || {
        reorder_and_transform(&PathBuf::from(input), &transforms, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_compress_pdf(
    input: String,
    preset: CompressPreset,
    output: String,
) -> Result<CompressionReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        compress_pdf(
            &PathBuf::from(input),
            CompressOptions::from_preset(preset),
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

/// Decode an image passed by the UI as a data URL or plain base64.
fn decode_data_url(data: &str) -> Result<Vec<u8>, PdfError> {
    let raw = data.split_once(',').map_or(data, |(_, b)| b);
    STANDARD
        .decode(raw)
        .map_err(|e| PdfError::InvalidInput(format!("Invalid image data: {e}")))
}

#[tauri::command]
async fn cmd_stamp_signature(
    input: String,
    page: u32,
    pages: Option<Vec<u32>>,
    signature_png_base64: String,
    rect: NormalizedRect,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let png_bytes = decode_data_url(&signature_png_base64)?;
        let target_pages = pages
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| vec![page]);
        stamp_signature_png_pages(
            &PathBuf::from(input),
            &target_pages,
            &png_bytes,
            rect,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_inspect_signatures(path: String) -> Result<Vec<SignatureInfo>, String> {
    tauri::async_runtime::spawn_blocking(move || inspect_signatures(&PathBuf::from(path)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// Lift a signature off a photo or scan; returns a trimmed transparent PNG.
#[tauri::command]
async fn cmd_extract_signature_image(
    image_base64: String,
    options: SignatureExtractOptions,
) -> Result<ImagePreviewDto, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let cut = extract_signature_image(&decode_data_url(&image_base64)?, &options)?;
        Ok::<_, PdfError>(ImagePreviewDto {
            data_url: format!("data:image/png;base64,{}", STANDARD.encode(cut.png_bytes)),
            width: cut.width,
            height: cut.height,
        })
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_inspect_digital_id(
    path: String,
    password: String,
) -> Result<SigningIdentityInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        SigningIdentity::from_pkcs12_file(&PathBuf::from(path), &password)?.info()
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

/// Create a self-signed digital ID at the location picked in the save dialog.
#[tauri::command]
async fn cmd_create_digital_id(
    details: NewIdentity,
    password: String,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let id = create_identity_pkcs12(&details, &password)?;
        write_identity_file(&PathBuf::from(output), &id)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CertSignRequest {
    page: u32,
    rect: Option<NormalizedRect>,
    field_name: Option<String>,
    reason: Option<String>,
    location: Option<String>,
    contact: Option<String>,
    image_base64: Option<String>,
    show_details: bool,
    labels: AppearanceLabels,
    lock_document: bool,
    utc_offset_minutes: i32,
}

/// The picture on the clipboard as an image file, or `None` when there is none.
#[tauri::command]
async fn cmd_clipboard_image() -> Result<Option<String>, String> {
    #[cfg(not(target_os = "android"))]
    {
        tauri::async_runtime::spawn_blocking(|| {
            clipboard::image_file().map(|path| path.map(|p| p.to_string_lossy().into_owned()))
        })
        .await
        .map_err(|e| e.to_string())?
    }
    #[cfg(target_os = "android")]
    Ok(None)
}

#[tauri::command]
async fn cmd_sign_with_certificate(
    input: String,
    id_path: String,
    password: String,
    request: CertSignRequest,
    output: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let identity = SigningIdentity::from_pkcs12_file(&PathBuf::from(id_path), &password)?;
        let options = CertSignOptions {
            page: request.page,
            rect: request.rect,
            field_name: request.field_name,
            reason: request.reason,
            location: request.location,
            contact: request.contact,
            image_png: request
                .image_base64
                .as_deref()
                .map(decode_data_url)
                .transpose()?,
            show_details: request.show_details,
            labels: request.labels,
            lock_document: request.lock_document,
            time: Some(SigningTime::now(request.utc_offset_minutes)),
        };
        sign_pdf_with_certificate(
            &PathBuf::from(input),
            &identity,
            &options,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn cmd_add_text(
    input: String,
    page: u32,
    text: String,
    x: f32,
    y: f32,
    font_size: f32,
    font_family: Option<String>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strikethrough: Option<bool>,
    color: RgbColor,
    align: Option<String>,
    highlight_color: Option<RgbColor>,
    script: Option<String>,
    letter_spacing: Option<f32>,
    line_height: Option<f32>,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        add_text_annotation_rich(
            &PathBuf::from(input),
            page,
            &text,
            x,
            y,
            font_size,
            font_family.as_deref().unwrap_or("sans"),
            bold.unwrap_or(false),
            italic.unwrap_or(false),
            underline.unwrap_or(false),
            strikethrough.unwrap_or(false),
            color,
            &AddTextOptions {
                align,
                highlight_color,
                script,
                letter_spacing: letter_spacing.unwrap_or(0.0),
                line_height: line_height.unwrap_or(1.28),
            },
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_add_highlight(
    input: String,
    page: u32,
    rect: NormalizedRect,
    color: RgbColor,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        add_highlight_rect(
            &PathBuf::from(input),
            page,
            rect,
            color,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_add_text_highlight(
    input: String,
    page: u32,
    rects: Vec<NormalizedRect>,
    color: RgbColor,
    text: String,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        add_text_highlight(
            &PathBuf::from(input),
            page,
            &rects,
            color,
            &text,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_add_text_markup(
    input: String,
    page: u32,
    rects: Vec<NormalizedRect>,
    color: RgbColor,
    kind: String,
    text: String,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let markup_kind = TextMarkupKind::from_name(&kind)
            .ok_or_else(|| PdfError::InvalidInput(format!("Unknown text markup kind '{kind}'")))?;
        add_text_markup(
            &PathBuf::from(input),
            page,
            &rects,
            color,
            markup_kind,
            &text,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_add_redact(
    input: String,
    page: u32,
    rect: NormalizedRect,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        add_redact_rect(&PathBuf::from(input), page, rect, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_add_stamp(
    input: String,
    page: u32,
    label: String,
    rect: NormalizedRect,
    color: RgbColor,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        add_stamp(
            &PathBuf::from(input),
            page,
            &label,
            rect,
            color,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_add_watermark(
    input: String,
    text: String,
    opacity: f32,
    font_size: f32,
    output: String,
) -> Result<u32, String> {
    tauri::async_runtime::spawn_blocking(move || {
        add_watermark(
            &PathBuf::from(input),
            &text,
            opacity,
            font_size,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn cmd_add_sticky_note(
    input: String,
    page: u32,
    author: String,
    comment: String,
    x: f32,
    y: f32,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        add_sticky_note(
            &PathBuf::from(input),
            page,
            &author,
            &comment,
            x,
            y,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_ocr_status() -> Result<OcrStatus, String> {
    tauri::async_runtime::spawn_blocking(ocr_status)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn cmd_ocr_pdf(
    app: tauri::AppHandle,
    input: String,
    output: Option<String>,
    pages: Option<Vec<u32>>,
    lang: String,
    dpi: u32,
    engine: String,
    force: Option<bool>,
    models_dir: Option<String>,
) -> Result<OcrResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let out_pb = output.map(PathBuf::from);
        let models_pb = models_dir
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from);
        let opts = OcrRunOptions {
            pages: pages.as_deref(),
            lang: &lang,
            dpi,
            engine: &engine,
            force: force.unwrap_or(false),
            models_dir: models_pb.as_deref(),
            detect_orientation: false,
        };
        ocr_pdf_with_progress(
            &PathBuf::from(input),
            out_pb.as_deref(),
            &opts,
            |done, total, eng| {
                let _ = app.emit(
                    "ocr-progress",
                    serde_json::json!({
                        "page": done,
                        "total": total,
                        "engine": eng,
                    }),
                );
            },
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_list_annotations(path: String) -> Result<Vec<DocumentAnnotation>, String> {
    tauri::async_runtime::spawn_blocking(move || list_annotations(&PathBuf::from(path)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_update_annotation(
    input: String,
    page: u32,
    annot_index: usize,
    contents: Option<String>,
    done: Option<bool>,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        update_annotation(
            &PathBuf::from(input),
            page,
            annot_index,
            contents.as_deref(),
            done,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_delete_annotation(
    input: String,
    page: u32,
    annot_index: usize,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        delete_annotation(
            &PathBuf::from(input),
            page,
            annot_index,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_list_ink_strokes(path: String) -> Result<Vec<StoredInkStroke>, String> {
    tauri::async_runtime::spawn_blocking(move || list_ink_strokes(&PathBuf::from(path)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_edit_ink(
    input: String,
    erase: Vec<InkStrokeRef>,
    add: Vec<InkStroke>,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        edit_ink(&PathBuf::from(input), &erase, &add, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_crop_pages(
    input: String,
    margins: CropMargins,
    output: String,
) -> Result<u32, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crop_pages(&PathBuf::from(input), margins, None, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_add_header_footer_bates(
    input: String,
    config: HeaderFooterConfig,
    output: String,
) -> Result<u32, String> {
    tauri::async_runtime::spawn_blocking(move || {
        add_header_footer_bates(&PathBuf::from(input), &config, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_sanitize_metadata(input: String, output: String) -> Result<u32, String> {
    tauri::async_runtime::spawn_blocking(move || {
        sanitize_metadata(&PathBuf::from(input), &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_compare_pdfs(
    path_a: String,
    path_b: String,
    page: u32,
) -> Result<CompareReportDto, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let rep = compare_pdfs(&PathBuf::from(path_a), &PathBuf::from(path_b), page)?;
        Ok::<_, pdf_core::PdfError>(CompareReportDto {
            page_number: rep.page_number,
            pages_a: rep.pages_a,
            pages_b: rep.pages_b,
            diff_pixel_percent: rep.diff_pixel_percent,
            diff_data_url: format!(
                "data:image/png;base64,{}",
                STANDARD.encode(&rep.diff_png_bytes)
            ),
            added_lines: rep.added_lines,
            removed_lines: rep.removed_lines,
        })
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_sanitize_pdf_deep(input: String, output: String) -> Result<SanitizeReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        sanitize_pdf_deep(&PathBuf::from(input), &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_compare_pdfs_all_pages(
    path_a: String,
    path_b: String,
) -> Result<DocumentDiffReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        compare_pdfs_all_pages(&PathBuf::from(path_a), &PathBuf::from(path_b))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_resize_pages(
    input: String,
    preset: String,
    scale_content: bool,
    output: String,
) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let size = PageSizePreset::from_name(&preset)
            .ok_or_else(|| PdfError::InvalidInput(format!("Unknown page size preset: {preset}")))?;
        let (w, h) = size.points();
        resize_pages(
            &PathBuf::from(input),
            None,
            w,
            h,
            scale_content,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_summarize_pdf(path: String, max_points: usize) -> Result<PdfSummary, String> {
    tauri::async_runtime::spawn_blocking(move || summarize_pdf(&PathBuf::from(path), max_points))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_extract_citation(path: String) -> Result<PdfCitation, String> {
    tauri::async_runtime::spawn_blocking(move || extract_citation(&PathBuf::from(path)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_find_supporting_quotes(
    paths: Vec<String>,
    claim: String,
    max_results: usize,
) -> Result<Vec<QuoteCitation>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let pbs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        find_supporting_quotes(&pbs, &claim, max_results)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_export_bibtex_library(paths: Vec<String>) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let pbs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        export_bibtex_library(&pbs)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_build_or_update_search_index(
    dir: String,
    index_path: String,
    recursive: bool,
) -> Result<IndexUpdateReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        build_or_update_search_index(&PathBuf::from(dir), &PathBuf::from(index_path), recursive)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_search_local_index(
    index_path: String,
    query: String,
    max_results: usize,
) -> Result<Vec<IndexSearchHit>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        search_local_index(&PathBuf::from(index_path), &query, max_results)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_annotate_measurement(
    input: String,
    page: u32,
    kind: String,
    points: Vec<NormPoint>,
    unit: String,
    scale_ratio: Option<String>,
    output: String,
) -> Result<MeasurementResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mkind = MeasurementKind::from_name(&kind).ok_or_else(|| {
            PdfError::InvalidInput(format!("Unknown measurement kind '{kind}'"))
        })?;
        let munit = MeasurementUnit::from_name(&unit).ok_or_else(|| {
            PdfError::InvalidInput(format!("Unknown measurement unit '{unit}'"))
        })?;
        let cal = scale_ratio
            .as_deref()
            .and_then(|s| s.split_once(':'))
            .and_then(|(a, b)| {
                let num: f64 = a.trim().parse().ok()?;
                let den: f64 = b.trim().parse().ok()?;
                if num > 0.0 && den > 0.0 {
                    Some(MeasurementCalibration {
                        units_per_pt: munit.units_per_pt() * (den / num),
                        unit: munit,
                        reference_pt: 1.0,
                        known_value: munit.units_per_pt() * (den / num),
                    })
                } else {
                    None
                }
            });
        annotate_measurement(
            &PathBuf::from(input),
            page,
            mkind,
            &points,
            munit,
            cal.as_ref(),
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_create_template_pdf(
    kind: TemplateKind,
    locale: Option<String>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let slug = match kind {
            TemplateKind::Invoice => "invoice",
            TemplateKind::Resume => "resume",
            TemplateKind::MeetingNotes => "meeting-notes",
            TemplateKind::Flyer => "flyer",
            TemplateKind::CoverLetter => "cover-letter",
            TemplateKind::Proposal => "proposal",
            TemplateKind::Contract => "contract",
            TemplateKind::Certificate => "certificate",
        };
        let out = std::env::temp_dir().join(format!("paperbat-template-{slug}.pdf"));
        create_template_pdf_localized(kind, &out, locale.as_deref().unwrap_or("en"))?;
        Ok::<_, pdf_core::PdfError>(out.to_string_lossy().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_protect_pdf(
    input: String,
    password: String,
    owner_password: Option<String>,
    permissions: Option<ProtectPermissions>,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let owner = owner_password
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(perms) = permissions {
            protect_pdf_with_permissions(
                &PathBuf::from(input),
                &password,
                owner,
                &PathBuf::from(output),
                perms,
            )
        } else {
            protect_pdf(
                &PathBuf::from(input),
                &password,
                owner,
                &PathBuf::from(output),
            )
        }
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_unlock_pdf(input: String, password: String, output: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        unlock_pdf(&PathBuf::from(input), &password, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_images_to_pdf(images: Vec<String>, output: String) -> Result<u32, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let paths: Vec<PathBuf> = images.into_iter().map(PathBuf::from).collect();
        images_to_pdf(&paths, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_export_images(
    input: String,
    output_dir: String,
    format: ImageExportFormat,
    dpi: f32,
    pages: Option<String>,
) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let pb = PathBuf::from(&input);
        let selected = match pages {
            Some(spec) if !spec.trim().is_empty() => {
                let meta = inspect_pdf(&pb)?;
                Some(parse_page_ranges(&spec, meta.page_count)?)
            }
            _ => None,
        };
        let written = export_pages_to_images(
            &pb,
            &PathBuf::from(output_dir),
            format,
            dpi,
            selected.as_deref(),
        )?;
        Ok::<_, pdf_core::PdfError>(
            written
                .into_iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_export_docx(input: String, output: String) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        export_to_docx(&PathBuf::from(input), &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_export_markdown(input: String, output: String) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        export_to_markdown(&PathBuf::from(input), &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_export_html(input: String, output: String) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        export_to_html(&PathBuf::from(input), &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_export_tables_csv(input: String, output: String) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        export_tables_to_csv(&PathBuf::from(input), None, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_export_tables_xlsx(input: String, output: String) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        export_tables_to_xlsx(&PathBuf::from(input), None, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_list_bookmarks(path: String) -> Result<Vec<BookmarkItem>, String> {
    tauri::async_runtime::spawn_blocking(move || list_bookmarks(&PathBuf::from(path)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_set_bookmarks(
    input: String,
    items: Vec<BookmarkItem>,
    output: String,
) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        set_bookmarks(&PathBuf::from(input), &items, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_redact_patterns(
    input: String,
    presets: Vec<String>,
    custom_terms: Vec<String>,
    case_sensitive: bool,
    pages: Option<Vec<u32>>,
    output: String,
) -> Result<pdf_core::PatternRedactReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut parsed = Vec::with_capacity(presets.len());
        for raw in presets {
            let p = RedactPreset::from_name(&raw).ok_or_else(|| {
                pdf_core::PdfError::InvalidInput(format!("Unknown redaction preset '{raw}'"))
            })?;
            parsed.push(p);
        }
        redact_text_patterns(
            &PathBuf::from(input),
            &parsed,
            &custom_terms,
            case_sensitive,
            pages.as_deref(),
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_list_form_fields(path: String) -> Result<Vec<FormFieldInfo>, String> {
    tauri::async_runtime::spawn_blocking(move || list_form_fields(&PathBuf::from(path)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_fill_form_fields(
    input: String,
    values: HashMap<String, String>,
    output: String,
) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        fill_form_fields(&PathBuf::from(input), &values, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_add_form_fields(
    input: String,
    fields: Vec<NewFormField>,
    output: String,
) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        add_form_fields(&PathBuf::from(input), &fields, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_flatten_pdf(input: String, output: String) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        flatten_pdf(&PathBuf::from(input), &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_preflight_audit(
    path: String,
    profile: Option<String>,
) -> Result<PreflightReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let prof = match profile.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(name) => PreflightProfile::from_name(name).ok_or_else(|| {
                PdfError::InvalidInput(format!("Unknown preflight profile: {name}"))
            })?,
            None => PreflightProfile::Standard,
        };
        preflight_audit_with_profile(&PathBuf::from(path), prof)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_validate_pdfa(path: String, level: String) -> Result<PdfAReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let lvl = PdfALevel::from_name(&level)
            .ok_or_else(|| PdfError::InvalidInput(format!("Unknown PDF/A level: {level}")))?;
        validate_pdfa(&PathBuf::from(path), lvl)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_convert_to_pdfa(
    input: String,
    level: String,
    embed_fonts: bool,
    output: String,
) -> Result<PdfAConversionReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let lvl = PdfALevel::from_name(&level)
            .ok_or_else(|| PdfError::InvalidInput(format!("Unknown PDF/A level: {level}")))?;
        convert_to_pdfa_with_fonts(
            &PathBuf::from(input),
            lvl,
            None,
            None,
            embed_fonts,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_insert_blank_page(
    input: String,
    after_page: u32,
    output: String,
) -> Result<u32, String> {
    tauri::async_runtime::spawn_blocking(move || {
        insert_blank_page(&PathBuf::from(input), after_page, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_probe_insert_file(path: String) -> Result<InsertFileInfo, String> {
    tauri::async_runtime::spawn_blocking(move || probe_insert_file(&PathBuf::from(path)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_insert_pages_from_files(
    input: String,
    sources: Vec<InsertSource>,
    destination: InsertDestination,
    output: String,
) -> Result<u32, String> {
    tauri::async_runtime::spawn_blocking(move || {
        insert_pages_from_files(
            &PathBuf::from(input),
            &sources,
            destination,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_burst_pdf(
    input: String,
    pages_per_chunk: u32,
    output_dir: String,
) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let files = burst_pdf(
            &PathBuf::from(input),
            pages_per_chunk,
            &PathBuf::from(output_dir),
        )?;
        Ok::<_, pdf_core::PdfError>(
            files
                .into_iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[derive(serde::Serialize)]
struct BookmarkSplitFileDto {
    title: String,
    start_page: u32,
    end_page: u32,
    path: String,
}

#[tauri::command]
async fn cmd_split_pdf_by_bookmarks(
    input: String,
    max_depth: u32,
    output_dir: String,
) -> Result<Vec<BookmarkSplitFileDto>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let files =
            split_pdf_by_bookmarks(&PathBuf::from(input), max_depth, &PathBuf::from(output_dir))?;
        Ok::<_, pdf_core::PdfError>(
            files
                .into_iter()
                .map(|f| BookmarkSplitFileDto {
                    title: f.title,
                    start_page: f.start_page,
                    end_page: f.end_page,
                    path: f.path.to_string_lossy().to_string(),
                })
                .collect(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_insert_image_on_page(
    input: String,
    page: u32,
    image_path: String,
    rect: NormalizedRect,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        insert_image_on_page(
            &PathBuf::from(input),
            page,
            &PathBuf::from(image_path),
            rect,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_inspect_page_elements(path: String, page: u32) -> Result<PageEditableContent, String> {
    tauri::async_runtime::spawn_blocking(move || inspect_page_elements(&PathBuf::from(path), page))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn cmd_edit_text_block(
    input: String,
    page: u32,
    op_index: usize,
    new_text: String,
    new_font_size: Option<f32>,
    font_family: Option<String>,
    new_x_norm: Option<f32>,
    new_y_norm: Option<f32>,
    new_color: Option<RgbColor>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strikethrough: Option<bool>,
    align: Option<String>,
    highlight_color: Option<RgbColor>,
    script: Option<String>,
    letter_spacing: Option<f32>,
    line_height: Option<f32>,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        edit_text_block_styled(
            &PathBuf::from(input),
            page,
            op_index,
            &new_text,
            &TextEditStyle {
                font_size: new_font_size,
                font_family,
                color: new_color,
                bold,
                italic,
                underline: underline.unwrap_or(false),
                strikethrough: strikethrough.unwrap_or(false),
                new_x_norm,
                new_y_norm,
                align,
                highlight_color,
                script,
                letter_spacing: letter_spacing.unwrap_or(0.0),
                line_height: line_height.unwrap_or(1.2),
            },
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_list_system_fonts() -> Result<Vec<SystemFontFamily>, String> {
    tauri::async_runtime::spawn_blocking(list_system_fonts)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_check_default_pdf_app() -> bool {
    tauri::async_runtime::spawn_blocking(|| {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let out = std::process::Command::new("reg.exe")
                .args([
                    "query",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.pdf\UserChoice",
                    "/v",
                    "ProgId",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
            if let Ok(o) = out
                && o.status.success()
            {
                let stdout = String::from_utf8_lossy(&o.stdout).to_ascii_lowercase();
                return stdout.contains("paperbat.pdf");
            }
            false
        }
        #[cfg(target_os = "linux")]
        {
            let out = std::process::Command::new("xdg-mime")
                .args(["query", "default", "application/pdf"])
                .output();
            if let Ok(o) = out
                && o.status.success()
            {
                let stdout = String::from_utf8_lossy(&o.stdout).to_ascii_lowercase();
                return stdout.contains("paperbat");
            }
            false
        }
        #[cfg(target_os = "macos")]
        {
            default_app::is_default()
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
        {
            false
        }
    })
    .await
    .unwrap_or(false)
}

#[tauri::command]
async fn cmd_set_default_pdf_app() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(|| {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let exe_s = exe.to_string_lossy().to_string();
            let exe_name = exe
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "paperbat-desktop.exe".to_string());
            let open_cmd = format!("\"{exe_s}\" \"%1\"");
            let icon_val = format!("{exe_s},0");
            let app_key = format!(r"HKCU\Software\Classes\Applications\{exe_name}");

            let app_types_key = format!(r"{app_key}\SupportedTypes");
            let app_cmd_key = format!(r"{app_key}\shell\open\command");

            let entries: Vec<(&str, Option<&str>, &str)> = vec![
                (
                    r"HKCU\Software\Classes\Paperbat.PDF",
                    None,
                    "Paperbat PDF Document",
                ),
                (
                    r"HKCU\Software\Classes\Paperbat.PDF",
                    Some("FriendlyTypeName"),
                    "Paperbat PDF Document",
                ),
                (
                    r"HKCU\Software\Classes\Paperbat.PDF\DefaultIcon",
                    None,
                    &icon_val,
                ),
                (
                    r"HKCU\Software\Classes\Paperbat.PDF\shell\open\command",
                    None,
                    &open_cmd,
                ),
                (
                    r"HKCU\Software\Classes\.pdf\OpenWithProgids",
                    Some("Paperbat.PDF"),
                    "",
                ),
                (&app_types_key, Some(".pdf"), ""),
                (&app_cmd_key, None, &open_cmd),
                (
                    r"HKCU\Software\Paperbat\Capabilities",
                    Some("ApplicationName"),
                    "Paperbat",
                ),
                (
                    r"HKCU\Software\Paperbat\Capabilities",
                    Some("ApplicationDescription"),
                    "Free offline PDF viewer and editor",
                ),
                (
                    r"HKCU\Software\Paperbat\Capabilities\FileAssociations",
                    Some(".pdf"),
                    "Paperbat.PDF",
                ),
                (
                    r"HKCU\Software\RegisteredApplications",
                    Some("Paperbat"),
                    r"Software\Paperbat\Capabilities",
                ),
            ];
            for (key, value_name, data) in entries {
                let mut cmd = std::process::Command::new("reg.exe");
                cmd.arg("add").arg(key);
                if let Some(vn) = value_name {
                    cmd.arg("/v").arg(vn);
                } else {
                    cmd.arg("/ve");
                }
                cmd.args(["/t", "REG_SZ", "/d", data, "/f"])
                    .creation_flags(CREATE_NO_WINDOW);
                let _ = cmd.output();
            }
            // explorer.exe treats an ms-settings: URI as a folder path and
            // opens Documents; `start` resolves the protocol handler.
            let _ = std::process::Command::new("cmd.exe")
                .args([
                    "/C",
                    "start",
                    "",
                    "ms-settings:defaultapps?registeredAppUser=Paperbat",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
            Ok("opened_windows_settings".to_string())
        }
        #[cfg(target_os = "linux")]
        {
            let status = std::process::Command::new("xdg-mime")
                .args(["default", "dev.paperbat.pdf.desktop", "application/pdf"])
                .status()
                .map_err(|e| e.to_string())?;
            if status.success() {
                Ok("set_linux_default".to_string())
            } else {
                Err("xdg-mime failed to register default PDF viewer".to_string())
            }
        }
        #[cfg(target_os = "macos")]
        {
            if default_app::set_default() {
                Ok("set_macos_default".to_string())
            } else {
                Ok("macos_finder_guide".to_string())
            }
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
        {
            Ok("mobile_default_guide".to_string())
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn cmd_find_replace_text(
    input: String,
    find: String,
    replace: String,
    page: Option<u32>,
    output: String,
) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        find_and_replace_text(
            &PathBuf::from(input),
            &find,
            &replace,
            page,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[derive(Serialize)]
struct ImagePreviewDto {
    data_url: String,
    width: u32,
    height: u32,
}

#[tauri::command]
async fn cmd_read_image_preview(path: String) -> Result<ImagePreviewDto, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (png_bytes, width, height) = read_image_preview_png(&PathBuf::from(path), 640)?;
        let data_url = format!("data:image/png;base64,{}", STANDARD.encode(png_bytes));
        Ok::<_, PdfError>(ImagePreviewDto {
            data_url,
            width,
            height,
        })
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_replace_pdf_image(
    input: String,
    page: u32,
    xobject_name: String,
    new_image_path: String,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        replace_pdf_image(
            &PathBuf::from(input),
            page,
            &xobject_name,
            &PathBuf::from(new_image_path),
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_reposition_pdf_image(
    input: String,
    page: u32,
    op_index: usize,
    rect: NormalizedRect,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        pdf_core::reposition_pdf_image(
            &PathBuf::from(input),
            page,
            op_index,
            rect,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_transform_pdf_object(
    input: String,
    page: u32,
    kind: pdf_core::EditableObjectKind,
    op_index: usize,
    rect: NormalizedRect,
    duplicate: bool,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        pdf_core::transform_pdf_object(
            &PathBuf::from(input),
            page,
            kind,
            op_index,
            rect,
            duplicate,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_delete_pdf_image(
    input: String,
    page: u32,
    op_index: usize,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        delete_pdf_image(
            &PathBuf::from(input),
            page,
            op_index,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_rotate_pdf_image(
    input: String,
    page: u32,
    op_index: usize,
    degrees: i32,
    output: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        rotate_pdf_image(
            &PathBuf::from(input),
            page,
            op_index,
            degrees,
            &PathBuf::from(output),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cmd_docx_to_pdf(
    input: String,
    output: String,
    prefer_external: bool,
) -> Result<word_engine::WordConvertResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let engines = if prefer_external {
            word_engine::detect()
        } else {
            Vec::new()
        };
        word_engine::convert_with_fallback(
            &PathBuf::from(&input),
            &PathBuf::from(&output),
            prefer_external,
            &engines,
            std::time::Duration::from_secs(180),
            |i, o| docx_to_pdf(i, o).map_err(|e| e.to_string()),
            |o| inspect_pdf(o).map(|m| m.page_count).unwrap_or(0),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn cmd_create_sample_pdf() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let out = std::env::temp_dir().join("paperbat-sample-document.pdf");
        create_sample_pdf(&out, 4)?;
        Ok::<_, pdf_core::PdfError>(out.to_string_lossy().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    updater::cleanup_old_portable_binary();
    let initial_args: Vec<String> = std::env::args().collect();
    let mut initial_pdfs = extract_pdf_args(&initial_args, None);
    initial_pdfs.extend(updater::take_reopen_files());

    let builder = tauri::Builder::default()
        .manage(StartupFiles(Mutex::new(initial_pdfs)))
        .manage(PdfRenderCache::new())
        .plugin(tauri_plugin_dialog::init());

    #[cfg(not(target_os = "android"))]
    let builder = builder.manage(TrayHandleState(Mutex::new(None)));

    #[cfg(target_os = "android")]
    let builder = builder.plugin(android_file_import::plugin());

    #[cfg(not(target_os = "android"))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
        show_main_window(app);
        let files = extract_pdf_args(&argv, Some(std::path::Path::new(&cwd)));
        if FRONTEND_READY.load(Ordering::SeqCst) {
            for pdf in files {
                let _ = app.emit("open-file", pdf);
            }
        } else if let Ok(mut guard) = app.state::<StartupFiles>().0.lock() {
            guard.extend(files);
        }
    }));

    builder
        .setup(|app| {
            #[cfg(target_os = "macos")]
            macos::install_menu(app.handle())?;
            #[cfg(not(target_os = "android"))]
            {
                let show_item =
                    MenuItem::with_id(app, "show", "Open Paperbat", true, None::<&str>)?;
                let open_item =
                    MenuItem::with_id(app, "open_pdf", "Open PDF…", true, None::<&str>)?;
                let combine_item =
                    MenuItem::with_id(app, "combine_pdfs", "Combine PDFs…", true, None::<&str>)?;
                let images_item =
                    MenuItem::with_id(app, "images_to_pdf", "Images → PDF…", true, None::<&str>)?;
                let scan_item = MenuItem::with_id(
                    app,
                    "scan_to_pdf",
                    "Create from Scan...",
                    true,
                    None::<&str>,
                )?;
                let sep = PredefinedMenuItem::separator(app)?;
                let settings = load_desktop_settings(app.handle());
                CLOSE_TO_TRAY.store(settings.close_to_tray, Ordering::SeqCst);
                SHOW_TRAY_ICON.store(settings.show_tray_icon, Ordering::SeqCst);
                let settings_item =
                    MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
                let close_to_tray_item = CheckMenuItem::with_id(
                    app,
                    "close_to_tray",
                    "Close to system tray",
                    settings.show_tray_icon,
                    settings.close_to_tray,
                    None::<&str>,
                )?;
                let quit_item =
                    MenuItem::with_id(app, "quit", "Quit Paperbat", true, None::<&str>)?;
                let tray_menu = Menu::with_items(
                    app,
                    &[
                        &show_item,
                        &sep,
                        &open_item,
                        &combine_item,
                        &images_item,
                        &scan_item,
                        &sep,
                        &settings_item,
                        &close_to_tray_item,
                        &quit_item,
                    ],
                )?;
                let close_to_tray_toggle = close_to_tray_item.clone();

                let mut tray_builder = TrayIconBuilder::new()
                    .tooltip("Paperbat - Free Offline PDF Studio (Click to open)")
                    .menu(&tray_menu)
                    .show_menu_on_left_click(false)
                    .on_menu_event(move |app, event| match event.id().as_ref() {
                        "show" => show_main_window(app),
                        "open_pdf" => {
                            show_main_window(app);
                            let _ = app.emit("tray-action", "open_pdf");
                        }
                        "combine_pdfs" => {
                            show_main_window(app);
                            let _ = app.emit("tray-action", "combine_pdfs");
                        }
                        "images_to_pdf" => {
                            show_main_window(app);
                            let _ = app.emit("tray-action", "images_to_pdf");
                        }
                        "scan_to_pdf" => {
                            show_main_window(app);
                            let _ = app.emit("tray-action", "scan_to_pdf");
                        }
                        "settings" => {
                            show_main_window(app);
                            let _ = app.emit("tray-action", "settings");
                        }
                        "close_to_tray" => {
                            let enabled = !CLOSE_TO_TRAY.load(Ordering::SeqCst);
                            let mut current = load_desktop_settings(app);
                            current.close_to_tray = enabled;
                            current.show_tray_icon = SHOW_TRAY_ICON.load(Ordering::SeqCst);
                            let updated = normalize_desktop_settings(current);
                            CLOSE_TO_TRAY.store(updated.close_to_tray, Ordering::SeqCst);
                            let _ = close_to_tray_toggle.set_checked(updated.close_to_tray);
                            save_desktop_settings(app, &updated);
                            let _ = app.emit("desktop-settings-changed", updated);
                        }
                        "quit" => request_quit(app),
                        _ => {}
                    })
                    .on_tray_icon_event(|tray, event| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                        {
                            show_main_window(tray.app_handle());
                        }
                    });

                if let Ok(app_icon) =
                    tauri::image::Image::from_bytes(include_bytes!("../icons/icon.png"))
                {
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.set_icon(app_icon.clone());
                    }
                    tray_builder = tray_builder.icon(app_icon);
                } else if let Some(icon) = app.default_window_icon() {
                    tray_builder = tray_builder.icon(icon.clone());
                }
                if let Ok(tray) = tray_builder.build(app) {
                    if !settings.show_tray_icon {
                        let _ = tray.set_visible(false);
                    }
                    TRAY_ACTIVE.store(true, Ordering::SeqCst);
                    if let Ok(mut guard) = app.state::<TrayHandleState>().0.lock() {
                        *guard = Some((tray, close_to_tray_item));
                    }
                }
            }
            let _ = app;
            Ok(())
        })
        .on_window_event(|window, event| {
            #[cfg(target_os = "macos")]
            if let WindowEvent::Resized(_) = event {
                let _ = window.emit("window-fullscreen", window.is_fullscreen().unwrap_or(false));
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                #[cfg(not(target_os = "android"))]
                if cfg!(target_os = "windows")
                    && TRAY_ACTIVE.load(Ordering::SeqCst)
                    && SHOW_TRAY_ICON.load(Ordering::SeqCst)
                    && CLOSE_TO_TRAY.load(Ordering::SeqCst)
                {
                    api.prevent_close();
                    let _ = window.hide();
                    return;
                }
                // Mac apps stay open without windows; the Dock icon brings the window back with
                // its documents. A hidden full-screen window would leave an empty space behind.
                #[cfg(target_os = "macos")]
                {
                    api.prevent_close();
                    if window.is_fullscreen().unwrap_or(false) {
                        let _ = window.set_fullscreen(false);
                    } else {
                        let _ = window.hide();
                    }
                }
                #[cfg(not(target_os = "macos"))]
                {
                    if FRONTEND_READY.load(Ordering::SeqCst)
                        && HAS_UNSAVED_TABS.load(Ordering::SeqCst)
                    {
                        api.prevent_close();
                        let _ = window.show();
                        #[cfg(not(target_os = "android"))]
                        let _ = window.unminimize();
                        let _ = window.set_focus();
                        let _ = window.app_handle().emit("confirm-quit-unsaved", ());
                        return;
                    }
                    cleanup_session_temp();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            cmd_get_startup_files,
            cmd_toggle_fullscreen,
            cmd_import_android_file,
            cmd_update_metadata,
            cmd_quit_app,
            cmd_create_temp_output,
            cmd_copy_file,
            cmd_get_desktop_settings,
            cmd_save_desktop_settings,
            cmd_set_unsaved_state,
            cmd_apply_locale,
            cmd_inspect_pdf,
            cmd_render_page,
            cmd_render_cropped_page,
            cmd_extract_text,
            cmd_search_text,
            cmd_merge_pdfs,
            cmd_split_pdf,
            cmd_save_organized,
            cmd_compress_pdf,
            cmd_stamp_signature,
            cmd_inspect_signatures,
            cmd_extract_signature_image,
            cmd_inspect_digital_id,
            cmd_create_digital_id,
            cmd_sign_with_certificate,
            cmd_add_text,
            cmd_add_highlight,
            cmd_add_text_highlight,
            cmd_add_text_markup,
            cmd_add_redact,
            cmd_redact_patterns,
            cmd_add_stamp,
            cmd_add_watermark,
            cmd_add_sticky_note,
            cmd_ocr_status,
            cmd_ocr_pdf,
            ocr_models::cmd_download_ppocr_pack,
            ocr_models::cmd_cancel_ppocr_download,
            cmd_list_annotations,
            cmd_update_annotation,
            cmd_delete_annotation,
            cmd_list_ink_strokes,
            cmd_edit_ink,
            cmd_crop_pages,
            cmd_add_header_footer_bates,
            cmd_sanitize_metadata,
            cmd_compare_pdfs,
            cmd_sanitize_pdf_deep,
            cmd_compare_pdfs_all_pages,
            cmd_resize_pages,
            cmd_summarize_pdf,
            cmd_extract_citation,
            cmd_find_supporting_quotes,
            cmd_export_bibtex_library,
            cmd_build_or_update_search_index,
            cmd_search_local_index,
            cmd_annotate_measurement,
            cmd_create_template_pdf,
            cmd_protect_pdf,
            cmd_unlock_pdf,
            cmd_images_to_pdf,
            cmd_export_images,
            cmd_export_docx,
            cmd_export_markdown,
            cmd_export_html,
            cmd_export_tables_csv,
            cmd_export_tables_xlsx,
            cmd_list_bookmarks,
            cmd_set_bookmarks,
            cmd_list_form_fields,
            cmd_fill_form_fields,
            cmd_add_form_fields,
            cmd_flatten_pdf,
            cmd_preflight_audit,
            cmd_validate_pdfa,
            cmd_convert_to_pdfa,
            cmd_insert_blank_page,
            cmd_probe_insert_file,
            cmd_insert_pages_from_files,
            scanner::cmd_scan_to_pdf,
            scanner::cmd_scan_insert_page,
            cmd_burst_pdf,
            cmd_split_pdf_by_bookmarks,
            cmd_insert_image_on_page,
            cmd_clipboard_image,
            cmd_read_image_preview,
            cmd_inspect_page_elements,
            cmd_edit_text_block,
            cmd_list_system_fonts,
            cmd_check_default_pdf_app,
            cmd_set_default_pdf_app,
            cmd_find_replace_text,
            cmd_replace_pdf_image,
            cmd_delete_pdf_image,
            cmd_rotate_pdf_image,
            cmd_reposition_pdf_image,
            cmd_transform_pdf_object,
            cmd_docx_to_pdf,
            cmd_create_sample_pdf,
            updater::cmd_check_for_updates,
            updater::cmd_download_and_install_update,
            updater::cmd_open_external_url,
            printing::cmd_list_printers,
            printing::cmd_print_pdf,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Paperbat desktop application")
        .run(|app, event| match event {
            tauri::RunEvent::Exit => cleanup_session_temp(),
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen {
                has_visible_windows: false,
                ..
            } => show_main_window(app),
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            tauri::RunEvent::Opened { urls } => {
                let files: Vec<String> = urls
                    .into_iter()
                    .filter_map(|u| {
                        let s = u.as_str();
                        s.strip_prefix("file://").map(percent_decode)
                    })
                    .filter(|p| {
                        let lo = p.to_ascii_lowercase();
                        lo.ends_with(".pdf") || lo.ends_with(".docx")
                    })
                    .collect();
                if !files.is_empty() {
                    show_main_window(app);
                    if FRONTEND_READY.load(Ordering::SeqCst) {
                        for f in files {
                            let _ = app.emit("open-file", f);
                        }
                    } else if let Ok(mut guard) = app.state::<StartupFiles>().0.lock() {
                        guard.extend(files);
                    }
                }
            }
            _ => {
                let _ = app;
            }
        });
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::parse_desktop_settings;
    use std::collections::BTreeSet;
    use std::path::Path;

    fn extract_placeholders(s: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'{'
                && let Some(end) = s[i + 1..].find('}')
            {
                let name = &s[i + 1..i + 1 + end];
                if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    out.insert(name.to_string());
                }
                i += end + 2;
                continue;
            }
            i += 1;
        }
        out
    }

    #[test]
    fn desktop_settings_defaults_and_compatibility() {
        let d = parse_desktop_settings("{}");
        assert!(d.close_to_tray);
        assert!(d.show_tray_icon);
        let bad = parse_desktop_settings("not json");
        assert!(bad.close_to_tray);
        assert!(bad.show_tray_icon);
        assert!(!parse_desktop_settings(r#"{"close_to_tray": false}"#).close_to_tray);
        assert!(parse_desktop_settings(r#"{"close_to_tray": true}"#).close_to_tray);
        let camel = parse_desktop_settings(r#"{"closeToTray": true, "showTrayIcon": false}"#);
        assert!(!camel.show_tray_icon);
        assert!(!camel.close_to_tray);
    }

    #[test]
    fn all_locales_match_english_keys_and_placeholders() {
        let loc_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../src-ui/locales");
        let manifest_raw =
            std::fs::read_to_string(loc_dir.join("manifest.json")).expect("read manifest.json");
        let manifest: Vec<serde_json::Value> =
            serde_json::from_str(&manifest_raw).expect("parse manifest.json");
        let en_raw = std::fs::read_to_string(loc_dir.join("en.json")).expect("read en.json");
        let en: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&en_raw).expect("parse en.json");
        let en_keys: BTreeSet<&String> = en.keys().collect();

        for entry in manifest {
            let code = entry["code"].as_str().expect("locale code");
            if code == "en" {
                continue;
            }
            let file_path = loc_dir.join(format!("{code}.json"));
            let raw = std::fs::read_to_string(&file_path)
                .unwrap_or_else(|e| panic!("failed to read {code}.json: {e}"));
            let map: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&raw)
                .unwrap_or_else(|e| panic!("invalid JSON in {code}.json: {e}"));
            let keys: BTreeSet<&String> = map.keys().collect();
            let missing: Vec<_> = en_keys.difference(&keys).collect();
            let extra: Vec<_> = keys.difference(&en_keys).collect();
            assert!(
                missing.is_empty() && extra.is_empty(),
                "{code}.json key mismatch: missing={missing:?}, extra={extra:?}"
            );
            for (k, en_v) in &en {
                let en_s = en_v.as_str().unwrap_or("");
                let loc_s = map[k].as_str().unwrap_or("");
                assert!(
                    !loc_s.trim().is_empty(),
                    "{code}.json has empty value for {k}"
                );
                assert_eq!(
                    extract_placeholders(en_s),
                    extract_placeholders(loc_s),
                    "{code}.json placeholder mismatch for {k}"
                );
            }
        }
    }
}
