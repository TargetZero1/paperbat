use crate::app::normalize_path_key;
use crate::components::cert_sign_modal::{Appearance, CertSignChoice, CertSignModal};
use crate::components::insert_pages_dialog::InsertPagesDialog;
use crate::components::organize_grid_view::OrganizeGridView;
use crate::components::page_context_menu::{PageContextMenu, PageMenuItem, PageMenuState};
use crate::components::page_drag::{DragAxis, PageDrag, apply_slot_move};
use crate::components::signature_modal::SignatureModal;
use crate::i18n::use_i18n;
use crate::icons::*;
use crate::ink::{self, INK_WIDTHS, InkSession, PageSlot};
use crate::tauri_api::{
    self, BookmarkItem, CompareReport, CropMargins, DocumentAnnotation, DocumentDiffReport,
    EditableImageBlock, EditableObjectKind, EditableTextBlock, FormFieldInfo, HeaderFooterConfig,
    InkPoint, NormPoint, NormalizedRect, PageEditableContent, PageInfo, PageTransform,
    PatternRedactReport, PdfAConversionReport, PdfAReport, PdfSummary, PreflightReport,
    ProtectPermissions, RenderedPage, RgbColor, SearchHit, SignatureInfo, SystemFontFamily,
    format_bytes, hex_to_rgb, rgb_to_hex,
};
use crate::tool_registry::HomePrefs;
use crate::types::{AppliedEdit, AppliedSignature, OpenTab, OrganizeGridItem, StatusKind};
use leptos::prelude::*;
use std::collections::HashMap;
use wasm_bindgen::{JsCast, JsValue};

/// Validate a 7-character `#rrggbb` hex color string for custom highlight/markup pickers.
fn normalize_custom_hex_color(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() == 7
        && trimmed.starts_with('#')
        && trimmed.bytes().skip(1).all(|b| b.is_ascii_hexdigit())
    {
        trimmed.to_ascii_lowercase()
    } else {
        "#a855f7".to_string()
    }
}

/// Normalize a persisted sticky note icon style identifier to a supported value.
fn normalize_comment_icon_style(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "note" => "note",
        "pin" => "pin",
        "flag" => "flag",
        "star" => "star",
        "dot" => "dot",
        _ => "badge",
    }
}

/// Keep outline depth transitions valid: the first item sits at depth 0 and no item may
/// jump more than one level deeper than its immediate predecessor.
fn normalize_bookmark_depths(items: &mut [BookmarkItem]) {
    if let Some(first) = items.first_mut() {
        first.depth = 0;
    }
    for i in 1..items.len() {
        let max_depth = items[i - 1].depth + 1;
        if items[i].depth > max_depth {
            items[i].depth = max_depth;
        }
    }
}

fn bookmark_move_up(items: &mut [BookmarkItem], idx: usize) {
    if idx > 0 && idx < items.len() {
        items.swap(idx, idx - 1);
        normalize_bookmark_depths(items);
    }
}

fn bookmark_move_down(items: &mut [BookmarkItem], idx: usize) {
    if idx + 1 < items.len() {
        items.swap(idx, idx + 1);
        normalize_bookmark_depths(items);
    }
}

fn bookmark_indent(items: &mut [BookmarkItem], idx: usize) {
    if idx > 0 && idx < items.len() {
        let max_depth = items[idx - 1].depth + 1;
        items[idx].depth = (items[idx].depth + 1).min(max_depth);
    }
}

fn bookmark_outdent(items: &mut [BookmarkItem], idx: usize) {
    if idx < items.len() {
        items[idx].depth = items[idx].depth.saturating_sub(1);
        normalize_bookmark_depths(items);
    }
}

fn bookmark_remove(items: &mut Vec<BookmarkItem>, idx: usize) {
    if idx < items.len() {
        items.remove(idx);
        normalize_bookmark_depths(items);
    }
}

/// Split comma- or newline-separated custom redaction terms, trimming whitespace, dropping
/// empty entries, and deduplicating exact strings while preserving order.
fn parse_custom_redact_terms(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw.split([',', '\n', '\r']) {
        let trimmed = part.trim();
        if !trimmed.is_empty() && !out.iter().any(|s: &String| s == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// True when an OCR language value (possibly compound, e.g. `ara+eng`) targets
/// an Arabic-script language served by the PP-OCR model pack.
fn ocr_lang_needs_ppocr(lang: &str) -> bool {
    lang.split('+').any(|part| {
        let base = part.trim().to_ascii_lowercase();
        let base = base.split('-').next().unwrap_or("");
        matches!(
            base,
            "ara" | "fas" | "per" | "urd" | "ckb" | "ar" | "fa" | "ur"
        )
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StudioToolId {
    Summary,
    Export,
    Edit,
    AddText,
    InsertImage,
    Combine,
    Organize,
    Burst,
    Comment,
    Highlight,
    Draw,
    Sign,
    CertSign,
    Forms,
    Compress,
    Crop,
    InsertBlank,
    InsertFromFile,
    ScanPage,
    Ocr,
    Bates,
    Watermark,
    Stamp,
    Compare,
    Preflight,
    Bookmarks,
    Protect,
    Unlock,
    Redact,
    Sanitize,
    Text,
}

impl StudioToolId {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "summary" => Some(Self::Summary),
            "export" | "export_docx" | "export_md" | "export_html" | "export_images" => {
                Some(Self::Export)
            }
            "edit" => Some(Self::Edit),
            "add_text" => Some(Self::AddText),
            "insert_image" => Some(Self::InsertImage),
            "combine" => Some(Self::Combine),
            "organize" => Some(Self::Organize),
            "burst" | "split" => Some(Self::Burst),
            "comment" => Some(Self::Comment),
            "highlight" => Some(Self::Highlight),
            "draw" => Some(Self::Draw),
            "sign" => Some(Self::Sign),
            "cert_sign" => Some(Self::CertSign),
            "forms" => Some(Self::Forms),
            "compress" => Some(Self::Compress),
            "crop" => Some(Self::Crop),
            "insert_blank" => Some(Self::InsertBlank),
            "insert_from_file" => Some(Self::InsertFromFile),
            "scan_page" => Some(Self::ScanPage),
            "ocr" => Some(Self::Ocr),
            "bates" => Some(Self::Bates),
            "watermark" => Some(Self::Watermark),
            "stamp" => Some(Self::Stamp),
            "compare" => Some(Self::Compare),
            "preflight" => Some(Self::Preflight),
            "bookmarks" => Some(Self::Bookmarks),
            "protect" => Some(Self::Protect),
            "unlock" => Some(Self::Unlock),
            "redact" => Some(Self::Redact),
            "sanitize" => Some(Self::Sanitize),
            "text" => Some(Self::Text),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuickMode {
    Select,
    Hand,
    EditContent,
    Comment,
    Highlight,
    Draw,
    Text,
    InsertImage,
    Sign,
    CertSign,
    Stamp,
    Redact,
}

impl QuickMode {
    fn label(self) -> &'static str {
        match self {
            Self::Select => "select",
            Self::Hand => "hand",
            Self::EditContent => "edit_content",
            Self::Comment => "comment",
            Self::Highlight => "highlight",
            Self::Draw => "draw",
            Self::Text => "text",
            Self::InsertImage => "insert_image",
            Self::Sign => "sign",
            Self::CertSign => "cert_sign",
            Self::Stamp => "stamp",
            Self::Redact => "redact",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RightDrawerTab {
    Thumbnails,
    Bookmarks,
    Forms,
    Signatures,
    Preflight,
    Measure,
    Metadata,
    Summary,
    Text,
    Search,
    TextEdit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditDock {
    Float,
    Left,
    Right,
}

// Shared marker palette for every highlight tool (text-selection palette, Highlight Region
// quick tool, and Word Ribbon highlight row). These are Tailwind 400 shades, two steps
// deeper than the earlier 200-level pastels so highlights read clearly on the page.
const HIGHLIGHT_SWATCHES: &[&str] = &["#facc15", "#4ade80", "#38bdf8", "#f472b6", "#fb923c"];

/// Locale key and English fallback for the color name of each swatch in `HIGHLIGHT_SWATCHES`.
const HIGHLIGHT_SWATCH_NAMES: &[(&str, &str)] = &[
    ("color.yellow", "Yellow"),
    ("color.green", "Green"),
    ("color.blue", "Blue"),
    ("color.pink", "Pink"),
    ("color.orange", "Orange"),
];

const WORD_FONT_SIZES: &[f32] = &[
    6.0, 7.0, 8.0, 9.0, 10.0, 10.5, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0, 28.0,
    36.0, 48.0, 72.0, 96.0, 120.0, 144.0,
];

#[allow(clippy::too_many_arguments)]
fn fit_aspect_rect(
    page_w: f32,
    page_h: f32,
    img_aspect: f32,
    pref_w_pt: f32,
    max_w_frac: f32,
    max_h_pt: f32,
    max_h_frac: f32,
    min_w_frac: f32,
    min_h_frac: f32,
    center: (f32, f32),
) -> NormalizedRect {
    let aspect = img_aspect.max(1e-4);
    let max_w_pt = (page_w * max_w_frac).max(1.0);
    let max_h_pt_eff = max_h_pt.min(page_h * max_h_frac).max(1.0);
    let mut w_pt = pref_w_pt.min(max_w_pt);
    let mut h_pt = w_pt / aspect;
    if h_pt > max_h_pt_eff {
        h_pt = max_h_pt_eff;
        w_pt = h_pt * aspect;
    }
    if w_pt > max_w_pt {
        w_pt = max_w_pt;
        h_pt = w_pt / aspect;
    }
    let min_w_pt = page_w * min_w_frac;
    let min_h_pt = page_h * min_h_frac;
    let scale_up = (min_w_pt / w_pt).max(min_h_pt / h_pt).max(1.0);
    let max_scale = (max_w_pt / w_pt).min(max_h_pt_eff / h_pt).max(1.0);
    let factor = scale_up.min(max_scale);
    w_pt *= factor;
    h_pt *= factor;
    let wn = (w_pt / page_w).clamp(0.005, 1.0);
    let hn = (h_pt / page_h).clamp(0.005, 1.0);
    NormalizedRect {
        x: (center.0 - wn * 0.5).clamp(0.0, (1.0 - wn).max(0.0)),
        y: (center.1 - hn * 0.5).clamp(0.0, (1.0 - hn).max(0.0)),
        width: wn,
        height: hn,
    }
}

fn step_font_size(cur: f32, up: bool) -> f32 {
    if up {
        WORD_FONT_SIZES
            .iter()
            .copied()
            .find(|&s| s > cur + 0.05)
            .unwrap_or((cur + 4.0).min(144.0))
    } else {
        WORD_FONT_SIZES
            .iter()
            .rev()
            .copied()
            .find(|&s| s < cur - 0.05)
            .unwrap_or((cur - 1.0).max(3.0))
    }
}

fn transform_case(text: &str, mode: &str) -> String {
    match mode {
        "upper" => text.to_uppercase(),
        "lower" => text.to_lowercase(),
        "title" => {
            let mut out = String::with_capacity(text.len());
            let mut cap = true;
            for ch in text.chars() {
                if ch.is_alphanumeric() {
                    if cap {
                        for uc in ch.to_uppercase() {
                            out.push(uc);
                        }
                        cap = false;
                    } else {
                        for lc in ch.to_lowercase() {
                            out.push(lc);
                        }
                    }
                } else {
                    out.push(ch);
                    cap = true;
                }
            }
            out
        }
        "sentence" => {
            let mut out = String::with_capacity(text.len());
            let mut cap = true;
            for ch in text.chars() {
                if ch.is_alphabetic() {
                    if cap {
                        for uc in ch.to_uppercase() {
                            out.push(uc);
                        }
                        cap = false;
                    } else {
                        for lc in ch.to_lowercase() {
                            out.push(lc);
                        }
                    }
                } else {
                    out.push(ch);
                    if matches!(ch, '.' | '!' | '?' | '\n') {
                        cap = true;
                    }
                }
            }
            out
        }
        "toggle" => text
            .chars()
            .flat_map(|c| {
                if c.is_uppercase() {
                    c.to_lowercase().collect::<Vec<_>>()
                } else {
                    c.to_uppercase().collect::<Vec<_>>()
                }
            })
            .collect(),
        _ => text.to_string(),
    }
}

fn toggle_bullet_lines(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let all_bulleted = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .all(|l| l.trim_start().starts_with("• "));
    lines
        .into_iter()
        .map(|l| {
            if l.trim().is_empty() {
                String::new()
            } else if all_bulleted {
                l.trim_start().strip_prefix("• ").unwrap_or(l).to_string()
            } else {
                format!("• {}", l.trim_start().trim_start_matches("• "))
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn toggle_numbered_lines(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    fn strip_num(s: &str) -> Option<&str> {
        let t = s.trim_start();
        let dot = t.find(". ")?;
        if dot > 0 && t[..dot].chars().all(|c| c.is_ascii_digit()) {
            Some(&t[dot + 2..])
        } else {
            None
        }
    }
    let all_num = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .all(|l| strip_num(l).is_some());
    let mut n = 1usize;
    lines
        .into_iter()
        .map(|l| {
            if l.trim().is_empty() {
                String::new()
            } else if all_num {
                strip_num(l).unwrap_or(l).to_string()
            } else {
                let body = strip_num(l).unwrap_or(l.trim_start());
                let out = format!("{n}. {body}");
                n += 1;
                out
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn active_stage_el(idx: usize) -> Option<web_sys::Element> {
    web_sys::window()?
        .document()?
        .get_element_by_id(&format!("pdf-page-stage-{idx}"))
}

/// What a pointer does on the page while Freehand Draw is active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DrawPointer {
    Draw,
    Erase,
    Pan,
    Ignore,
}

/// Pens and the left mouse button draw. Fingers draw until a pen has been used on this device;
/// from then on they scroll, and a palm resting next to the pen does nothing. A pen erases with
/// its other end or while its side button is held.
fn classify_draw_pointer(
    pointer_type: &str,
    button: i16,
    buttons: u16,
    eraser_selected: bool,
    pen_used_before: bool,
    pen_active: bool,
) -> DrawPointer {
    const SIDE_BUTTON: u16 = 2;
    const ERASER_END: u16 = 32;
    let tool = if eraser_selected {
        DrawPointer::Erase
    } else {
        DrawPointer::Draw
    };
    match pointer_type {
        "touch" if pen_active => DrawPointer::Ignore,
        "touch" if pen_used_before => DrawPointer::Pan,
        "touch" => tool,
        "pen" if buttons & (SIDE_BUTTON | ERASER_END) != 0 || button == 2 || button == 5 => {
            DrawPointer::Erase
        }
        "pen" => tool,
        _ if button == 0 => tool,
        _ => DrawPointer::Ignore,
    }
}

/// A palm often touches the screen just before or after the pen tip.
const PALM_GUARD_MS: f64 = 500.0;
const PEN_USED_STORAGE_KEY: &str = "paperbat.studio.pen_used";

/// Radius of the eraser on screen, in CSS pixels.
const ERASER_RADIUS_PX: f64 = 9.0;
const ERASER_CURSOR: &str = "url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='22' height='22'%3E%3Ccircle cx='11' cy='11' r='9' fill='white' fill-opacity='.6' stroke='%23333' stroke-width='1.5'/%3E%3C/svg%3E\") 11 11, crosshair";

/// One-finger scroll while Freehand Draw keeps the browser from panning.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FingerPan {
    pointer_id: i32,
    x: f64,
    y: f64,
    time: f64,
    /// Speed in CSS pixels per millisecond, so that the page glides on after the finger lifts.
    vx: f64,
    vy: f64,
}

impl FingerPan {
    /// Move the finger and return how far to scroll.
    fn move_to(&mut self, x: f64, y: f64, time: f64) -> (f64, f64) {
        let (dx, dy) = (self.x - x, self.y - y);
        let dt = (time - self.time).max(1.0);
        self.vx = self.vx * 0.6 + dx / dt * 0.4;
        self.vy = self.vy * 0.6 + dy / dt * 0.4;
        (self.x, self.y, self.time) = (x, y, time);
        (dx, dy)
    }
}

/// Keep scrolling with falling speed until it stops or `glide` changes.
fn glide_on(
    viewer: web_sys::HtmlElement,
    glide: StoredValue<u32>,
    run: u32,
    speed: (f64, f64),
    last: f64,
) {
    request_animation_frame(move || {
        if glide.try_get_value() != Some(run) || speed.0.hypot(speed.1) < 0.03 {
            return;
        }
        let now = js_sys::Date::now();
        let dt = (now - last).clamp(1.0, 50.0);
        viewer.scroll_by_with_x_and_y(speed.0 * dt, speed.1 * dt);
        let slower = (-dt / 325.0).exp();
        glide_on(
            viewer,
            glide,
            run,
            (speed.0 * slower, speed.1 * slower),
            now,
        );
    });
}

/// `clientX` or `clientY` with the fractions that the typed getters drop.
fn event_number(ev: &wasm_bindgen::JsValue, name: &str) -> Option<f64> {
    js_sys::Reflect::get(ev, &wasm_bindgen::JsValue::from_str(name))
        .ok()?
        .as_f64()
}

/// All samples since the last event. Browsers merge fast pen input into one event per frame.
fn coalesced_events(ev: &web_sys::PointerEvent) -> Vec<wasm_bindgen::JsValue> {
    let events = js_sys::Reflect::get(ev, &wasm_bindgen::JsValue::from_str("getCoalescedEvents"))
        .ok()
        .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
        .and_then(|f| f.call0(ev).ok())
        .map(|list| js_sys::Array::from(&list).to_vec())
        .unwrap_or_default();
    if events.is_empty() {
        vec![ev.clone().into()]
    } else {
        events
    }
}

/// Pen position and pressure on a page stage.
fn ink_points(
    ev: &web_sys::PointerEvent,
    events: &[wasm_bindgen::JsValue],
    stage: &web_sys::Element,
) -> Vec<InkPoint> {
    let rect = stage.get_bounding_client_rect();
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Vec::new();
    }
    let is_pen = ev.pointer_type() == "pen";
    events
        .iter()
        .filter_map(|e| {
            let x = (event_number(e, "clientX")? - rect.left()) / rect.width();
            let y = (event_number(e, "clientY")? - rect.top()) / rect.height();
            // Only pens measure pressure.
            let pressure = if is_pen {
                event_number(e, "pressure").unwrap_or(0.5) as f32
            } else {
                ink::NEUTRAL_PRESSURE
            };
            Some(InkPoint {
                x: x.clamp(0.0, 1.0) as f32,
                y: y.clamp(0.0, 1.0) as f32,
                pressure,
            })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
struct ZoomAnchor {
    tab_id: String,
    page_idx: usize,
    frac_x: f64,
    frac_y: f64,
    extra_dx: f64,
    extra_dy: f64,
    anchor_client_x: f64,
    anchor_client_y: f64,
}

fn resolve_zoom_anchor_client(
    vp_left: f64,
    vp_top: f64,
    vp_width: f64,
    vp_height: f64,
    pointer: Option<(f64, f64)>,
) -> (f64, f64) {
    if let Some((px, py)) = pointer
        && px >= vp_left
        && px <= vp_left + vp_width
        && py >= vp_top
        && py <= vp_top + vp_height
    {
        return (px, py);
    }
    (vp_left + vp_width * 0.5, vp_top + vp_height * 0.5)
}

fn find_anchor_page<F>(page_count: usize, anchor_client_y: f64, mut rect_y: F) -> Option<usize>
where
    F: FnMut(usize) -> Option<(f64, f64)>,
{
    if page_count == 0 {
        return None;
    }

    // Binary search keeps capture fast on long PDFs; fall back if a stage node is missing.
    let mut lo = 0usize;
    let mut hi = page_count;
    let mut missing = false;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let Some((_, bottom)) = rect_y(mid) else {
            missing = true;
            break;
        };
        if bottom < anchor_client_y {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }

    if missing {
        let mut best: Option<(usize, f64)> = None;
        for i in 0..page_count {
            let Some((top, bottom)) = rect_y(i) else {
                continue;
            };
            if top <= anchor_client_y && anchor_client_y <= bottom {
                return Some(i);
            }
            let dist = if anchor_client_y < top {
                top - anchor_client_y
            } else {
                anchor_client_y - bottom
            };
            if best.is_none_or(|(_, best_dist)| dist < best_dist) {
                best = Some((i, dist));
            }
        }
        return best.map(|(idx, _)| idx);
    }

    if lo == page_count {
        return Some(page_count - 1);
    }
    if lo == 0 {
        return Some(0);
    }
    let Some((cur_top, _)) = rect_y(lo) else {
        return Some(lo);
    };
    if cur_top <= anchor_client_y {
        return Some(lo);
    }
    let Some((_, prev_bottom)) = rect_y(lo - 1) else {
        return Some(lo);
    };
    if anchor_client_y - prev_bottom <= cur_top - anchor_client_y {
        Some(lo - 1)
    } else {
        Some(lo)
    }
}

fn capture_axis_anchor(anchor_pos: f64, rect_start: f64, rect_size: f64) -> (f64, f64) {
    if rect_size <= 0.0 || anchor_pos < rect_start {
        (0.0, anchor_pos - rect_start)
    } else if anchor_pos > rect_start + rect_size {
        (1.0, anchor_pos - (rect_start + rect_size))
    } else {
        ((anchor_pos - rect_start) / rect_size, 0.0)
    }
}

fn compute_anchored_scroll_target(
    current_scroll: f64,
    new_rect_start: f64,
    new_rect_size: f64,
    frac: f64,
    extra: f64,
    anchor_client: f64,
) -> i32 {
    let new_point = new_rect_start + frac * new_rect_size + extra;
    let delta = new_point - anchor_client;
    (current_scroll + delta).round().max(0.0) as i32
}

fn format_font_size(v: f32) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{}", v.round() as i32)
    } else {
        format!("{v:.1}")
    }
}

#[derive(Debug, Clone, Copy)]
struct StampPreset {
    key: &'static str,
    label: &'static str,
    color: RgbColor,
    css: &'static str,
}

const STAMP_PRESETS: &[StampPreset] = &[
    StampPreset {
        key: "stamp.approved",
        label: "APPROVED",
        color: RgbColor {
            r: 0.08,
            g: 0.58,
            b: 0.25,
        },
        css: "#15803d",
    },
    StampPreset {
        key: "stamp.confidential",
        label: "CONFIDENTIAL",
        color: RgbColor {
            r: 0.82,
            g: 0.12,
            b: 0.18,
        },
        css: "#dc2626",
    },
    StampPreset {
        key: "stamp.draft",
        label: "DRAFT",
        color: RgbColor {
            r: 0.15,
            g: 0.38,
            b: 0.85,
        },
        css: "#2563eb",
    },
    StampPreset {
        key: "stamp.paid",
        label: "PAID",
        color: RgbColor {
            r: 0.48,
            g: 0.22,
            b: 0.78,
        },
        css: "#7c3aed",
    },
];

#[derive(Debug, Clone, Copy, PartialEq)]
struct ColorSwatch {
    css: &'static str,
    rgb: RgbColor,
}

const TEXT_COLORS: &[ColorSwatch] = &[
    ColorSwatch {
        css: "#111111",
        rgb: RgbColor {
            r: 0.07,
            g: 0.07,
            b: 0.08,
        },
    },
    ColorSwatch {
        css: "#1d4ed8",
        rgb: RgbColor {
            r: 0.11,
            g: 0.31,
            b: 0.85,
        },
    },
    ColorSwatch {
        css: "#dc2626",
        rgb: RgbColor {
            r: 0.86,
            g: 0.15,
            b: 0.15,
        },
    },
    ColorSwatch {
        css: "#15803d",
        rgb: RgbColor {
            r: 0.08,
            g: 0.50,
            b: 0.24,
        },
    },
    ColorSwatch {
        css: "#6b7280",
        rgb: RgbColor {
            r: 0.42,
            g: 0.45,
            b: 0.50,
        },
    },
    ColorSwatch {
        css: "#7c3aed",
        rgb: RgbColor {
            r: 0.49,
            g: 0.23,
            b: 0.93,
        },
    },
    ColorSwatch {
        css: "#ea580c",
        rgb: RgbColor {
            r: 0.92,
            g: 0.35,
            b: 0.05,
        },
    },
    ColorSwatch {
        css: "#ffffff",
        rgb: RgbColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
        },
    },
];

fn parse_sig_pages(
    scope: &str,
    range_spec: &str,
    current_page: u32,
    total_pages: u32,
) -> Result<Vec<u32>, String> {
    match scope {
        "all" => Ok((1..=total_pages.max(1)).collect()),
        "range" => {
            let trimmed = range_spec.trim();
            if trimmed.eq_ignore_ascii_case("all") {
                return Ok((1..=total_pages.max(1)).collect());
            }
            let mut out = Vec::new();
            for part in trimmed.split(',') {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                if let Some((a_s, b_s)) = p.split_once('-') {
                    let a = a_s
                        .trim()
                        .parse::<u32>()
                        .map_err(|_| format!("Invalid page '{a_s}'"))?;
                    let b = b_s
                        .trim()
                        .parse::<u32>()
                        .map_err(|_| format!("Invalid page '{b_s}'"))?;
                    let lo = a.min(b).max(1);
                    let hi = a.max(b).min(total_pages.max(1));
                    for n in lo..=hi {
                        if !out.contains(&n) {
                            out.push(n);
                        }
                    }
                } else {
                    let n = p
                        .parse::<u32>()
                        .map_err(|_| format!("Invalid page '{p}'"))?;
                    if n == 0 || n > total_pages.max(1) {
                        return Err(format!("Page {n} out of range (1-{total_pages})"));
                    }
                    if !out.contains(&n) {
                        out.push(n);
                    }
                }
            }
            if out.is_empty() {
                Err("Enter at least one page (e.g. 1,3-5)".to_string())
            } else {
                Ok(out)
            }
        }
        _ => Ok(vec![current_page]),
    }
}

fn family_to_css(family: &str, original_name: &str) -> String {
    match family {
        "serif" => "Georgia, 'Times New Roman', serif".to_string(),
        "mono" => "'Courier New', Consolas, monospace".to_string(),
        "sans" => "Helvetica, Arial, sans-serif".to_string(),
        "original" | "" => {
            let l = original_name.to_ascii_lowercase();
            if l.contains("times") || l.contains("serif") || l.contains("georgia") {
                "Georgia, 'Times New Roman', serif".to_string()
            } else if l.contains("courier") || l.contains("mono") || l.contains("consolas") {
                "'Courier New', Consolas, monospace".to_string()
            } else {
                "Helvetica, Arial, sans-serif".to_string()
            }
        }
        custom => {
            let esc = custom.replace('\'', "");
            format!("'{esc}', Helvetica, Arial, sans-serif")
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum DragKind {
    Move,
    ResizeNW,
    ResizeNE,
    ResizeSW,
    ResizeSE,
}

#[derive(Debug, Clone, Copy)]
struct DragInteraction {
    kind: DragKind,
    start_x: f32,
    start_y: f32,
    orig: NormalizedRect,
}

#[derive(Debug, Clone, Copy)]
struct ObjectSelection {
    kind: EditableObjectKind,
    op_index: usize,
    rect: NormalizedRect,
}

#[derive(Debug, Clone, Copy)]
struct ExistingObjectDrag {
    page: u32,
    kind: EditableObjectKind,
    op_index: usize,
    pointer_id: i32,
    start: NormPoint,
    original: NormalizedRect,
    rect: NormalizedRect,
    resize: bool,
}

impl ExistingObjectDrag {
    fn update(&mut self, point: NormPoint) {
        let dx = point.x - self.start.x;
        let dy = point.y - self.start.y;
        let o = self.original;
        self.rect = if self.resize {
            let max_w = (1.0 - o.x).max(0.0);
            let max_h = (1.0 - o.y).max(0.0);
            NormalizedRect {
                width: (o.width + dx).clamp(0.005_f32.min(max_w), max_w),
                height: (o.height + dy).clamp(0.005_f32.min(max_h), max_h),
                ..o
            }
        } else {
            NormalizedRect {
                x: (o.x + dx).clamp(0.0, (1.0 - o.width).max(0.0)),
                y: (o.y + dy).clamp(0.0, (1.0 - o.height).max(0.0)),
                ..o
            }
        };
    }
}

fn duplicate_object_rect(mut rect: NormalizedRect) -> NormalizedRect {
    let offset = |pos: f32, size: f32| {
        if pos + size + 0.025 <= 1.0 {
            pos + 0.025
        } else {
            (pos - 0.025).max(0.0)
        }
    };
    rect.x = offset(rect.x, rect.width);
    rect.y = offset(rect.y, rect.height);
    rect
}

#[cfg(test)]
mod object_drag_tests {
    use super::*;

    #[test]
    fn object_drag_clamps_move_and_resize_to_page() {
        let original = NormalizedRect {
            x: 0.2,
            y: 0.2,
            width: 0.3,
            height: 0.3,
        };
        let mut drag = ExistingObjectDrag {
            page: 1,
            kind: EditableObjectKind::Image,
            op_index: 0,
            pointer_id: 1,
            start: NormPoint { x: 0.2, y: 0.2 },
            original,
            rect: original,
            resize: false,
        };
        drag.update(NormPoint { x: 1.0, y: 1.0 });
        assert!((drag.rect.x - 0.7).abs() < 1e-6);
        assert!((drag.rect.y - 0.7).abs() < 1e-6);
        assert_eq!(drag.rect.width, original.width);
        drag.resize = true;
        drag.update(NormPoint { x: 1.0, y: 1.0 });
        assert_eq!(drag.rect.x, original.x);
        assert!((drag.rect.width - 0.8).abs() < 1e-6);
        drag.update(NormPoint { x: 0.0, y: 0.0 });
        assert!(drag.rect.width > 0.0);
    }
    #[test]
    fn duplicate_offset_preserves_size_and_stays_on_page() {
        let original = NormalizedRect {
            x: 0.8,
            y: 0.8,
            width: 0.2,
            height: 0.2,
        };
        let copy = duplicate_object_rect(original);
        assert!(copy.x < original.x && copy.y < original.y);
        assert_eq!(copy.width, original.width);
        assert_eq!(copy.height, original.height);
        assert!(copy.x + copy.width <= 1.0 && copy.y + copy.height <= 1.0);
        let full_page = NormalizedRect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        };
        assert_eq!(duplicate_object_rect(full_page), full_page);
    }
}

/// Radius of the active render window around the current page.
const RENDER_WINDOW_RADIUS: usize = 5;
/// Radius of retained page images around the current page (eviction hysteresis).
const RENDER_KEEP_RADIUS: usize = 10;
/// Pixel budget across retained page bitmaps (~192 MB decoded RGBA) so HiDPI
/// zoomed pages cannot exceed the memory bound while normal 2x reading keeps
/// the full sliding window.
const MAX_RETAINED_RENDER_PIXELS: u64 = 48_000_000;

// Half-open window [start, end) around anchor_pos within the unique page list.
fn render_window_bounds(len: usize, anchor_pos: usize, radius: usize) -> (usize, usize) {
    if len == 0 {
        return (0, 0);
    }
    let anchor = anchor_pos.min(len - 1);
    (
        anchor.saturating_sub(radius),
        (anchor + radius + 1).min(len),
    )
}

// Center-out render order so the visible page renders first.
fn render_window_order(unique_pages: &[u32], anchor_pos: usize, radius: usize) -> Vec<u32> {
    let (start, end) = render_window_bounds(unique_pages.len(), anchor_pos, radius);
    if start >= end {
        return Vec::new();
    }
    let anchor = anchor_pos.min(unique_pages.len() - 1);
    let mut order = Vec::with_capacity(end - start);
    order.push(unique_pages[anchor]);
    let mut offset = 1usize;
    while order.len() < end - start {
        if anchor + offset < end {
            order.push(unique_pages[anchor + offset]);
        }
        if anchor >= offset && anchor - offset >= start {
            order.push(unique_pages[anchor - offset]);
        }
        offset += 1;
    }
    order
}

// Keep a rendered page image when it falls within keep_radius of the anchor.
fn keep_rendered_page(
    unique_pages: &[u32],
    anchor_pos: usize,
    keep_radius: usize,
    page: u32,
) -> bool {
    let (start, end) = render_window_bounds(unique_pages.len(), anchor_pos, keep_radius);
    unique_pages[start..end].contains(&page)
}

fn build_page_items(tab: &OpenTab) -> Vec<OrganizeGridItem> {
    let stamp = js_sys::Date::now() as u64;
    tab.meta
        .pages
        .iter()
        .map(|p| OrganizeGridItem {
            id: format!("pg-{}-{stamp}", p.page_number),
            source_page: p.page_number,
            rotate_delta: 0,
        })
        .collect()
}

fn strip_pdf_ext(name: &str) -> String {
    if name.len() >= 4 && name[name.len() - 4..].eq_ignore_ascii_case(".pdf") {
        name[..name.len() - 4].to_string()
    } else {
        name.to_string()
    }
}

fn highlighted_text_parts(text: &str, ranges: &[(usize, usize)]) -> Vec<(String, bool)> {
    // All ranges come from the inspected block, not from an arbitrary snippet.
    // Defensively ignore invalid/old ranges rather than panicking in the UI.
    let mut ranges: Vec<_> = ranges
        .iter()
        .copied()
        .filter(|&(start, end)| {
            start < end
                && end <= text.len()
                && text.is_char_boundary(start)
                && text.is_char_boundary(end)
        })
        .collect();
    ranges.sort_unstable();
    let mut parts = Vec::new();
    let mut pos = 0;
    for (start, end) in ranges {
        if end <= pos {
            continue;
        }
        if start > pos {
            parts.push((text[pos..start].to_string(), false));
        }
        parts.push((text[start.max(pos)..end].to_string(), true));
        pos = end;
    }
    if pos < text.len() {
        parts.push((text[pos..].to_string(), false));
    }
    parts
}

#[cfg(test)]
mod search_highlight_tests {
    use super::highlighted_text_parts;

    #[test]
    fn marks_all_ranges_and_preserves_original_text() {
        let text = "İstanbul — İstanbul & <here>";
        let ranges: Vec<_> = text
            .match_indices("İstanbul")
            .map(|(i, s)| (i, i + s.len()))
            .collect();
        let parts = highlighted_text_parts(text, &ranges);
        assert_eq!(parts.iter().filter(|(_, marked)| *marked).count(), 2);
        assert_eq!(
            parts
                .iter()
                .map(|(part, _)| part.as_str())
                .collect::<String>(),
            text
        );
    }

    #[test]
    fn maps_only_the_requested_occurrence_and_ignores_invalid_utf8_ranges() {
        let text = "İstanbul İstanbul";
        let last = text.rfind("İstanbul").unwrap();
        let parts = highlighted_text_parts(text, &[(1, 3), (last, text.len()), (0, 999)]);
        assert_eq!(
            parts,
            vec![
                ("İstanbul ".to_string(), false),
                ("İstanbul".to_string(), true)
            ]
        );
    }
}

fn css_font_family(family: &str) -> &'static str {
    match family {
        "serif" => "'Times New Roman', Times, Georgia, serif",
        "mono" => "'Courier New', Courier, monospace",
        _ => "Helvetica, Arial, sans-serif",
    }
}

/// Clamp device pixel ratio to 3.0 so HiDPI / Retina displays render crisp PDF
/// glyphs (especially fine Persian/Arabic strokes and dots) while keeping memory bounded.
fn viewer_dpr() -> f32 {
    web_sys::window()
        .map(|w| w.device_pixel_ratio() as f32)
        .filter(|d| d.is_finite() && *d > 0.0)
        .unwrap_or(1.0)
        .clamp(1.0, 3.0)
}

/// Size of a page on screen in points.
fn page_display_size(meta: &[PageInfo], item: &OrganizeGridItem) -> (f32, f32) {
    let (w, h) = meta
        .iter()
        .find(|mp| mp.page_number == item.source_page)
        .map(|mp| (mp.width_pt.max(120.0), mp.height_pt.max(120.0)))
        .unwrap_or((595.28, 841.89));
    // inspect_pdf already returns displayed (rotated) dimensions; only swap for unsaved UI rotation.
    if (item.rotate_delta % 180).abs() == 90 {
        (h, w)
    } else {
        (w, h)
    }
}

/// Snap stage CSS dimensions to exact physical pixels at the active DPR.
fn snap_stage_css_size(base_w: f32, base_h: f32, vis_zoom: f32, dpr: f32) -> (f32, f32) {
    let d = if dpr.is_finite() {
        dpr.clamp(1.0, 3.0)
    } else {
        1.0
    };
    (
        (base_w * vis_zoom * d).round().max(1.0) / d,
        (base_h * vis_zoom * d).round().max(1.0) / d,
    )
}

/// Lock the stage to the exact 1:1 physical pixel size of the rendered bitmap
/// when zoom has settled and page rotation is axis-aligned (0 or 180 deg).
fn resolved_stage_css_size(
    base_w: f32,
    base_h: f32,
    vis_zoom: f32,
    settled_zoom: f32,
    dpr: f32,
    rot_delta: i32,
    rendered_px: Option<(u32, u32)>,
) -> (f32, f32) {
    let d = if dpr.is_finite() {
        dpr.clamp(1.0, 3.0)
    } else {
        1.0
    };
    let (snap_w, snap_h) = snap_stage_css_size(base_w, base_h, vis_zoom, d);
    if (vis_zoom - settled_zoom).abs() < 1e-4
        && rot_delta % 180 == 0
        && let Some((pw, ph)) = rendered_px
        && pw > 0
        && ph > 0
        && (pw as f32 - snap_w * d).abs() <= 4.0
        && (ph as f32 - snap_h * d).abs() <= 4.0
    {
        return (pw as f32 / d, ph as f32 / d);
    }
    (snap_w, snap_h)
}

fn retained_pixels_total(map: &HashMap<u32, tauri_api::RenderedPage>) -> u64 {
    map.values()
        .map(|img| u64::from(img.width) * u64::from(img.height))
        .sum()
}

/// Evict retained pages farthest from `anchor_pos` until total retained pixels
/// fit within `max_pixels`, always keeping at least the active `anchor_src` page.
fn evict_excess_retained_pages(
    map: &mut HashMap<u32, tauri_api::RenderedPage>,
    unique_pages: &[u32],
    anchor_pos: usize,
    anchor_src: u32,
    max_pixels: u64,
) {
    let mut total = retained_pixels_total(map);
    while total > max_pixels && map.len() > 1 {
        let Some((&farthest_page, _)) = map
            .iter()
            .filter(|&(&page, _)| page != anchor_src)
            .max_by_key(|&(&page, _)| {
                unique_pages
                    .iter()
                    .position(|&p| p == page)
                    .map(|pos| pos.abs_diff(anchor_pos))
                    .unwrap_or(usize::MAX)
            })
        else {
            break;
        };
        if let Some(removed) = map.remove(&farthest_page) {
            total = total.saturating_sub(u64::from(removed.width) * u64::from(removed.height));
        } else {
            break;
        }
    }
}

fn has_rtl_dominant(s: &str) -> bool {
    let mut rtl = 0usize;
    let mut ltr = 0usize;
    for ch in s.chars() {
        if matches!(
            ch,
            '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}'
        ) {
            rtl += 1;
        } else if ch.is_alphabetic() {
            ltr += 1;
        }
    }
    rtl > 0 && rtl >= ltr
}

/// Measure the browser's natural width (in px at 100px font size) for a PDF text span using
/// a cached offscreen 2D canvas so `.pdf-text-span` can apply an exact `scaleX(...)` transform
/// that locks selection highlights 1:1 onto the rendered PDF glyphs at any zoom or DPI.
fn measure_text_width_at_100px(
    text: &str,
    family: &str,
    is_bold: bool,
    is_italic: bool,
) -> Option<f32> {
    thread_local! {
        static MEASURE_CTX: std::cell::RefCell<Option<web_sys::CanvasRenderingContext2d>> =
            const { std::cell::RefCell::new(None) };
    }
    MEASURE_CTX.with(|cell| {
        let mut guard = cell.borrow_mut();
        if guard.is_none()
            && let Some(doc) = web_sys::window().and_then(|w| w.document())
            && let Ok(el) = doc.create_element("canvas")
            && let Ok(canvas) = el.dyn_into::<web_sys::HtmlCanvasElement>()
            && let Ok(Some(ctx_obj)) = canvas.get_context("2d")
            && let Ok(ctx) = ctx_obj.dyn_into::<web_sys::CanvasRenderingContext2d>()
        {
            *guard = Some(ctx);
        }
        let ctx = guard.as_ref()?;
        let style = if is_italic { "italic " } else { "" };
        let weight = if is_bold { "700 " } else { "400 " };
        let font_spec = format!("{style}{weight}100px {}", css_font_family(family));
        ctx.set_font(&font_spec);
        ctx.measure_text(text).ok().map(|m| m.width() as f32)
    })
}

/// Suggested location for the signed copy: next to the original, never the original itself.
fn signed_copy_path(original: &str) -> String {
    let stem = original
        .strip_suffix(".pdf")
        .or_else(|| original.strip_suffix(".PDF"))
        .unwrap_or(original);
    if stem.ends_with("_signed") {
        format!("{stem}_2.pdf")
    } else {
        format!("{stem}_signed.pdf")
    }
}

/// Middle of the visible part of the page, as fractions of the page.
fn visible_page_center() -> (f32, f32) {
    let rect = |selector: &str| {
        web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.query_selector(selector).ok().flatten())
            .map(|el| el.get_bounding_client_rect())
    };
    let (Some(page), Some(view)) = (rect(".page-stage"), rect(".viewer-scroll")) else {
        return (0.5, 0.5);
    };
    let middle = |start: f64, size: f64, view_start: f64, view_end: f64| {
        let visible = (start.max(view_start) + (start + size).min(view_end)) / 2.0;
        ((visible - start) / size.max(1.0)).clamp(0.0, 1.0) as f32
    };
    (
        middle(page.left(), page.width(), view.left(), view.right()),
        middle(page.top(), page.height(), view.top(), view.bottom()),
    )
}

fn copy_to_clipboard(text: &str) -> bool {
    let Some(win) = web_sys::window() else {
        return false;
    };
    let nav = win.navigator();
    if let Ok(clip) = js_sys::Reflect::get(&nav, &JsValue::from_str("clipboard"))
        && !clip.is_undefined()
        && !clip.is_null()
        && let Ok(write_fn) = js_sys::Reflect::get(&clip, &JsValue::from_str("writeText"))
        && let Ok(func) = write_fn.dyn_into::<js_sys::Function>()
    {
        let _ = func.call1(&clip, &JsValue::from_str(text));
        return true;
    }
    false
}

/// A pending text-selection highlight shown in the floating marker palette (Select mode).
#[derive(Debug, Clone, PartialEq)]
struct TextSelectionPopover {
    /// One rectangle per selected line (or line fragment), in normalized page coordinates.
    rects: Vec<NormalizedRect>,
    /// Selected words, one line per text-layer span; stored as the annotation's quoted text.
    text: String,
    /// Normalized anchor for the palette: top-center of the selection, or its bottom (`below`).
    anchor_x: f32,
    anchor_y: f32,
    /// True when the selection starts too close to the page top to fit the palette above it.
    below: bool,
}

/// Convert viewport-space selection rectangles (`left, top, width, height` as returned by
/// `Range::getClientRects`) into normalized page rectangles for the page stage with bounding
/// box `stage = (left, top, width, height)`. Rectangles are clamped to the page; slivers under
/// one CSS pixel and rectangles entirely outside the page are dropped.
fn normalize_selection_rects(
    rects: &[(f64, f64, f64, f64)],
    stage: (f64, f64, f64, f64),
) -> Vec<NormalizedRect> {
    let (stage_left, stage_top, stage_w, stage_h) = stage;
    if stage_w <= 0.0 || stage_h <= 0.0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for &(left, top, width, height) in rects {
        if !(left.is_finite() && top.is_finite() && width.is_finite() && height.is_finite()) {
            continue;
        }
        let x0 = ((left - stage_left) / stage_w).clamp(0.0, 1.0);
        let y0 = ((top - stage_top) / stage_h).clamp(0.0, 1.0);
        let x1 = ((left + width - stage_left) / stage_w).clamp(0.0, 1.0);
        let y1 = ((top + height - stage_top) / stage_h).clamp(0.0, 1.0);
        if (x1 - x0) * stage_w >= 1.0 && (y1 - y0) * stage_h >= 1.0 {
            out.push(NormalizedRect {
                x: x0 as f32,
                y: y0 as f32,
                width: (x1 - x0) as f32,
                height: (y1 - y0) as f32,
            });
        }
    }
    out
}

/// Pick the palette anchor for a selection: centered on the topmost selected line, or under
/// the selection when it starts within the top 8% of the page (where a palette placed above
/// would be clipped by the top of the page). Returns `(anchor_x, anchor_y, below)`.
fn selection_popover_anchor(rects: &[NormalizedRect]) -> (f32, f32, bool) {
    let mut top_rect: Option<&NormalizedRect> = None;
    let mut max_bottom = 0.0_f32;
    for r in rects {
        max_bottom = max_bottom.max(r.y + r.height);
        if top_rect.is_none_or(|t| r.y < t.y) {
            top_rect = Some(r);
        }
    }
    let Some(t) = top_rect else {
        return (0.5, 0.5, false);
    };
    let anchor_x = (t.x + t.width * 0.5).clamp(0.10, 0.90);
    if t.y < 0.08 {
        (anchor_x, max_bottom.min(1.0), true)
    } else {
        (anchor_x, t.y, false)
    }
}

/// Call `toString()` on a DOM object (Range, Selection, etc.): `to_string` is not bound in
/// web-sys for these types, and for a Range it returns the selected text.
fn js_to_display_string(obj: &JsValue) -> String {
    js_sys::Reflect::get(obj, &JsValue::from_str("toString"))
        .ok()
        .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
        .and_then(|f| f.call0(obj).ok())
        .and_then(|v| v.as_string())
        .unwrap_or_default()
}

/// Selected words of each text-layer span (`<div class="pdf-text-span">` holds one text line),
/// newline-joined so wrapped selections keep their line breaks. Falls back to the raw range
/// text when the spans cannot be intersected.
fn selected_quote_lines(
    doc: &web_sys::Document,
    layer: &web_sys::Element,
    range: &web_sys::Range,
) -> String {
    // `Range::compareBoundaryPoints(how, other)` compares, in the browser's (confusing)
    // numbering: 0 = this.start vs other.start, 2 = this.end vs other.end,
    // 3 (END_TO_START) = this.start vs other.end. Negative means "this comes first".
    const START_TO_START: u16 = 0;
    const END_TO_END: u16 = 2;
    const START_VS_OTHER_END: u16 = 3;
    let mut lines: Vec<String> = Vec::new();
    if let Ok(spans) = layer.query_selector_all(".pdf-text-span") {
        for i in 0..spans.length() {
            let Some(span) = spans.item(i) else { continue };
            let Ok(span_range) = doc.create_range() else {
                continue;
            };
            if span_range.select_node_contents(&span).is_err() {
                continue;
            }
            // Skip spans that start at/after the selection end, or end at/before its start.
            if span_range
                .compare_boundary_points(START_VS_OTHER_END, range)
                .unwrap_or(0)
                >= 0
                || range
                    .compare_boundary_points(START_VS_OTHER_END, &span_range)
                    .unwrap_or(0)
                    >= 0
            {
                continue;
            }
            let Ok(inter) = doc.create_range() else {
                continue;
            };
            let start = if range
                .compare_boundary_points(START_TO_START, &span_range)
                .unwrap_or(1)
                >= 0
            {
                range.start_container().ok().zip(range.start_offset().ok())
            } else {
                span_range
                    .start_container()
                    .ok()
                    .zip(span_range.start_offset().ok())
            };
            let end = if range
                .compare_boundary_points(END_TO_END, &span_range)
                .unwrap_or(-1)
                <= 0
            {
                range.end_container().ok().zip(range.end_offset().ok())
            } else {
                span_range
                    .end_container()
                    .ok()
                    .zip(span_range.end_offset().ok())
            };
            let (Some((start_node, start_offset)), Some((end_node, end_offset))) = (start, end)
            else {
                continue;
            };
            if inter.set_start(&start_node, start_offset).is_err()
                || inter.set_end(&end_node, end_offset).is_err()
            {
                continue;
            }
            let piece = js_to_display_string(&JsValue::from(inter));
            if !piece.is_empty() {
                lines.push(piece);
            }
        }
    }
    if lines.is_empty() {
        return js_to_display_string(&JsValue::from(range.clone()));
    }
    lines.join("\n")
}

/// Turn the live browser text selection into a pending highlight when it lies inside the
/// active page's text layer; `None` when the selection is collapsed or lives elsewhere.
fn read_text_selection_popover(
    layer: &web_sys::Element,
    stage: &web_sys::Element,
) -> Option<TextSelectionPopover> {
    let win = web_sys::window()?;
    let doc = win.document()?;
    let sel = win.get_selection().ok().flatten()?;
    if sel.is_collapsed() || sel.range_count() == 0 {
        return None;
    }
    let range = sel.get_range_at(0).ok()?;
    let start_in_layer = range
        .start_container()
        .ok()
        .is_some_and(|n| layer.contains(Some(&n)));
    let end_in_layer = range
        .end_container()
        .ok()
        .is_some_and(|n| layer.contains(Some(&n)));
    if !(start_in_layer && end_in_layer) {
        return None;
    }
    let stage_rect = stage.get_bounding_client_rect();
    let stage_box = (
        stage_rect.left(),
        stage_rect.top(),
        stage_rect.width(),
        stage_rect.height(),
    );
    if stage_box.2 <= 0.0 || stage_box.3 <= 0.0 {
        return None;
    }
    let mut raw: Vec<(f64, f64, f64, f64)> = Vec::new();
    if let Some(list) = range.get_client_rects() {
        for i in 0..list.length() {
            if let Some(r) = list.item(i) {
                raw.push((r.left(), r.top(), r.width(), r.height()));
            }
        }
    }
    let mut rects = normalize_selection_rects(&raw, stage_box);
    if rects.is_empty() {
        return None;
    }
    // Rect order follows the DOM, not the page; read top-to-bottom, then left-to-right.
    rects.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
    let (anchor_x, anchor_y, below) = selection_popover_anchor(&rects);
    let text = selected_quote_lines(&doc, layer, &range);
    Some(TextSelectionPopover {
        rects,
        text,
        anchor_x,
        anchor_y,
        below,
    })
}

/// localStorage key for the per-document last-viewed page map (normalized path -> page index).
const LAST_PAGE_STORAGE_KEY: &str = "paperbat.studio.last_page.v1";

/// Remembered 0-based page index for `original_path` in the persisted JSON map.
fn saved_page_index(raw: Option<&str>, original_path: &str) -> Option<usize> {
    let map: HashMap<String, usize> = serde_json::from_str(raw?).ok()?;
    map.get(&normalize_path_key(original_path)).copied()
}

/// Updated JSON map with `original_path` pointing at `index`, or `None` when the map already
/// says so (nothing to write).
fn with_saved_page_index(raw: Option<&str>, original_path: &str, index: usize) -> Option<String> {
    if original_path.trim().is_empty() {
        return None;
    }
    let mut map: HashMap<String, usize> = raw
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let key = normalize_path_key(original_path);
    if map.get(&key) == Some(&index) {
        return None;
    }
    map.insert(key, index);
    serde_json::to_string(&map).ok()
}

/// Page index to open `original_path` on: the remembered index clamped to `page_count`, or 0
/// when nothing is remembered (or the stored map is unreadable).
fn restored_page_index(raw: Option<&str>, original_path: &str, page_count: usize) -> usize {
    if page_count == 0 {
        return 0;
    }
    saved_page_index(raw, original_path)
        .map(|i| i.min(page_count - 1))
        .unwrap_or(0)
}

/// Persist the page `original_path` was last viewed on.
fn remember_page_index(original_path: &str, index: usize) {
    let raw = tauri_api::storage_get(LAST_PAGE_STORAGE_KEY);
    if let Some(json) = with_saved_page_index(raw.as_deref(), original_path, index) {
        tauri_api::storage_set(LAST_PAGE_STORAGE_KEY, &json);
    }
}

#[component]
pub fn DocumentStudio(
    tab: Signal<OpenTab>,
    ink: InkSession,
    /// Write the ink that is still waiting to the working file.
    on_commit_ink: Callback<()>,
    home_prefs: ReadSignal<HomePrefs>,
    on_apply_edit: Callback<AppliedEdit>,
    /// A signed revision (working file) and where the user saved it, if they did.
    on_signed: Callback<AppliedSignature>,
    on_pending_order: Callback<(String, Option<Vec<PageTransform>>)>,
    on_undo: Callback<()>,
    on_redo: Callback<()>,
    on_save: Callback<()>,
    on_save_as: Callback<()>,
    on_open_path: Callback<String>,
    on_status: Callback<(StatusKind, String)>,
) -> impl IntoView {
    let i18n = use_i18n();
    let initial_tab = tab.get_untracked();
    let (initial_pages, initial_dirty_order) =
        if let Some(pending) = &initial_tab.pending_page_transforms {
            let rebuilt = pending
                .iter()
                .enumerate()
                .map(|(i, p)| OrganizeGridItem {
                    id: format!("{}-pending-{i}", initial_tab.id),
                    source_page: p.source_page,
                    rotate_delta: p.rotate_delta,
                })
                .collect();
            (rebuilt, true)
        } else {
            (build_page_items(&initial_tab), false)
        };
    let initial_split = format!("1-{}", initial_tab.meta.page_count.clamp(1, 2));
    let init_home_prefs = crate::tool_registry::load_home_prefs();
    // Reopen the document on the page it was last viewed on when enabled.
    let initial_page_index = if init_home_prefs.remember_last_page {
        restored_page_index(
            tauri_api::storage_get(LAST_PAGE_STORAGE_KEY).as_deref(),
            &initial_tab.original_path,
            initial_pages.len(),
        )
    } else {
        0
    };

    // Layout & active mode signals
    let (left_open, set_left_open) = signal(true);
    let (active_tool, set_active_tool) = signal::<Option<StudioToolId>>(None);
    let (quick_mode, set_quick_mode) = signal(QuickMode::Select);
    let (right_tab, set_right_tab) = signal::<Option<RightDrawerTab>>(None);
    let (invert_page_dark, set_invert_page_dark) = signal(false);
    let (organize_grid_open, set_organize_grid_open) = signal(false);
    // Insert-pages dialog: opened from the toolbar tool and the organize
    // grid, remembering the page it was opened from as the default
    // destination.
    let (insert_dialog_open, set_insert_dialog_open) = signal(false);
    let (insert_initial_after, set_insert_initial_after) = signal::<u32>(1);
    let insert_dialog_busy = RwSignal::new(false);
    // Pointer drag state for the thumbnail drawer, plus the organize
    // grid's drag mirror so Escape can cancel a drag before closing.
    let thumb_drag = PageDrag::new("thumb", DragAxis::Vertical, ".thumb-list");
    let grid_drag_active = RwSignal::new(false);
    let grid_drag_cancel = RwSignal::new(0u32);
    // Right-click menu on thumbnail cards, plus the organize grid's menu
    // mirror so Escape closes an open menu before anything else.
    let thumb_menu = RwSignal::new(None::<PageMenuState>);
    let grid_menu_open = RwSignal::new(false);
    let grid_menu_cancel = RwSignal::new(0u32);
    let (presentation_mode, set_presentation_mode) = signal(false);

    // Resizable left & right drawer widths (persisted in localStorage, double-click handle to reset)
    let init_left_w = tauri_api::storage_get("paperbat.studio.left_w")
        .and_then(|s| s.parse::<f32>().ok())
        .map(|v| v.clamp(180.0, 480.0))
        .unwrap_or(252.0);
    let init_right_w = tauri_api::storage_get("paperbat.studio.right_w")
        .and_then(|s| s.parse::<f32>().ok())
        .map(|v| v.clamp(220.0, 680.0))
        .unwrap_or(288.0);
    let (left_drawer_w, set_left_drawer_w) = signal::<f32>(init_left_w);
    let (right_drawer_w, set_right_drawer_w) = signal::<f32>(init_right_w);
    let (resizing_left, set_resizing_left) = signal(false);
    let (resizing_right, set_resizing_right) = signal(false);
    let resize_anchor = StoredValue::new_local(None::<(f32, f32)>);

    // Editable Document Properties (Ctrl+D)
    let (meta_title, set_meta_title) = signal(initial_tab.meta.title.clone().unwrap_or_default());
    let (meta_author, set_meta_author) =
        signal(initial_tab.meta.author.clone().unwrap_or_default());
    let (meta_subject, set_meta_subject) =
        signal(initial_tab.meta.subject.clone().unwrap_or_default());
    let (meta_keywords, set_meta_keywords) = signal(String::new());

    // Pages & render state
    let (pages, set_pages) = signal::<Vec<OrganizeGridItem>>(initial_pages);
    let (dirty_order, set_dirty_order) = signal(initial_dirty_order);
    let (active_index, set_active_index) = signal::<usize>(initial_page_index);
    let init_zoom = match init_home_prefs.default_zoom_mode.as_str() {
        "actual" => 1.0_f32,
        "fit_page" => 0.95_f32,
        _ => 1.2_f32,
    };
    let (zoom, set_zoom) = signal::<f32>(init_zoom);
    let (visual_zoom, set_visual_zoom) = signal::<f32>(init_zoom);
    let (dpr, set_dpr) = signal::<f32>(viewer_dpr());
    let zoom_debounce_id = StoredValue::new_local(None::<i32>);
    let pending_zoom_anchor = StoredValue::new_local(None::<ZoomAnchor>);
    let zoom_anchor_raf_id = StoredValue::new_local(None::<i32>);
    let pinch_start_dist = StoredValue::new_local(None::<f64>);
    let pinch_start_zoom = StoredValue::new_local(init_zoom);
    let (rendered_pages, set_rendered_pages) = signal::<HashMap<u32, RenderedPage>>(HashMap::new());
    let (loading_page, set_loading_page) = signal(false);
    let (thumbnails, set_thumbnails) = signal::<HashMap<u32, String>>(HashMap::new());
    let (system_fonts, set_system_fonts) = signal::<Vec<SystemFontFamily>>(Vec::new());
    let (busy, set_busy) = signal(false);

    // Tool configuration parameters
    let (split_spec, set_split_spec) = signal(initial_split);
    let (burst_size, set_burst_size) = signal::<u32>(1);
    let (bookmark_split_depth, set_bookmark_split_depth) = signal::<u32>(0);
    let (compress_preset, set_compress_preset) =
        signal(init_home_prefs.default_compress_preset.clone());
    let (export_format, set_export_format) = signal(init_home_prefs.default_export_format.clone());
    let (password_input, set_password_input) = signal(String::new());
    let (owner_password_input, set_owner_password_input) = signal(String::new());
    let (perm_print, set_perm_print) = signal(true);
    let (perm_hq_print, set_perm_hq_print) = signal(true);
    let (perm_copy, set_perm_copy) = signal(true);
    let (perm_modify, set_perm_modify) = signal(true);
    let (perm_annotate, set_perm_annotate) = signal(true);
    let (perm_forms, set_perm_forms) = signal(true);
    let (perm_assemble, set_perm_assemble) = signal(true);
    let (watermark_text, set_watermark_text) =
        signal(init_home_prefs.default_watermark_text.clone());
    let (watermark_opacity, set_watermark_opacity) = signal::<f32>(0.2);
    let (crop_margin_pct, set_crop_margin_pct) = signal::<u32>(5);
    let (header_text, set_header_text) = signal(String::new());
    let (footer_text, set_footer_text) = signal(String::new());
    let (include_page_nums, set_include_page_nums) = signal(true);
    let (bates_prefix, set_bates_prefix) = signal(init_home_prefs.default_bates_prefix.clone());

    // Interactive overlays
    let (sig_modal_open, set_sig_modal_open) = signal(false);
    let (pending_sig, set_pending_sig) = signal::<Option<String>>(None);
    let (pending_sig_aspect, set_pending_sig_aspect) = signal::<Option<f32>>(None);
    // Certificate signing
    let cert_modal_open = RwSignal::new(false);
    let cert_start_invisible = RwSignal::new(false);
    let cert_error = RwSignal::new(None::<String>);
    let cert_image = RwSignal::new(None::<String>);
    // The signature dialog was opened from the certificate dialog.
    let picking_cert_image = RwSignal::new(false);
    // Existing empty signature field to fill; `None` signs in the box drawn on the page.
    let cert_field = RwSignal::new(None::<String>);
    let (pending_insert_image, set_pending_insert_image) = signal::<Option<String>>(None);
    let image_return_mode = StoredValue::new(QuickMode::Select);
    let (pending_insert_image_preview, set_pending_insert_image_preview) =
        signal::<Option<String>>(None);
    let (pending_insert_image_aspect, set_pending_insert_image_aspect) =
        signal::<Option<f32>>(None);
    let (overlay_rect, set_overlay_rect) = signal(NormalizedRect {
        x: 0.54,
        y: 0.72,
        width: 0.22,
        height: 0.06,
    });
    let (text_draft, set_text_draft) = signal("Reviewed by Paperbat".to_string());
    let (text_size, set_text_size) = signal::<f32>(11.0);
    let text_drag = StoredValue::new(None::<(i32, i32, f32, f32)>);
    let note_drag = StoredValue::new(None::<(i32, i32, f32, f32)>);

    // Text-selection highlight: floating marker palette state and last-used marker colors
    // (text selection highlight + region highlight tool share the same swatch palette).
    let (selection_popover, set_selection_popover) = signal::<Option<TextSelectionPopover>>(None);
    let (marker_hex, set_marker_hex) = signal(HIGHLIGHT_SWATCHES[0].to_string());
    let (region_highlight_hex, set_region_highlight_hex) =
        signal(HIGHLIGHT_SWATCHES[0].to_string());
    let init_custom_hl = tauri_api::storage_get("paperbat.studio.custom_highlight_hex")
        .map(|s| normalize_custom_hex_color(&s))
        .unwrap_or_else(|| "#a855f7".to_string());
    let (custom_highlight_hex, set_custom_highlight_hex) = signal(init_custom_hl);

    // Native print dialog state
    let (print_modal_open, set_print_modal_open) = signal(false);
    let (printers_info, set_printers_info) = signal::<Option<tauri_api::PrinterListInfo>>(None);
    let (printers_error, set_printers_error) = signal::<Option<String>>(None);
    let (print_selected_printer, set_print_selected_printer) = signal(String::new());
    let (print_page_scope, set_print_page_scope) = signal("all".to_string());
    let (print_page_range, set_print_page_range) = signal("1".to_string());
    let (print_copies, set_print_copies) = signal::<u32>(1);
    let (print_orientation, set_print_orientation) = signal("auto".to_string());
    let (print_scale_mode, set_print_scale_mode) = signal("fit".to_string());
    let (print_scale_percent, set_print_scale_percent) = signal::<u32>(100);
    let (print_margin_mm, set_print_margin_mm) =
        signal::<u32>(init_home_prefs.default_print_margin_mm);
    let (print_grayscale, set_print_grayscale) = signal(init_home_prefs.default_print_grayscale);
    let (print_duplex, set_print_duplex) = signal(init_home_prefs.default_print_duplex.clone());
    let (print_page_subset, set_print_page_subset) = signal("all".to_string());
    let (print_reverse_order, set_print_reverse_order) = signal(false);
    let (print_preview_idx, set_print_preview_idx) = signal::<usize>(0);
    let (print_preview_url, set_print_preview_url) = signal::<Option<String>>(None);
    let (print_dpi, set_print_dpi) = signal::<u32>(init_home_prefs.default_print_dpi);
    let (print_current_view_rect, set_print_current_view_rect) = signal(NormalizedRect {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    });
    let (print_current_view_page, set_print_current_view_page) = signal::<u32>(1);
    let (print_current_view_rot, set_print_current_view_rot) = signal::<i32>(0);
    let (printing_busy, set_printing_busy) = signal(false);
    let (print_sheet_pages, set_print_sheet_pages) = signal::<Vec<String>>(Vec::new());
    let (text_family, set_text_family) = signal("sans".to_string());
    let (text_bold, set_text_bold) = signal(false);
    let (text_italic, set_text_italic) = signal(false);
    let (text_underline, set_text_underline) = signal(false);
    let (text_strikethrough, set_text_strikethrough) = signal(false);
    let (text_color_hex, set_text_color_hex) = signal("#111111".to_string());
    let (text_align, set_text_align) = signal("left".to_string());
    let (text_highlight, set_text_highlight) = signal::<Option<String>>(None);
    let (text_script, set_text_script) = signal("normal".to_string());
    let (text_pos, set_text_pos) = signal(NormPoint { x: 0.12, y: 0.15 });
    let (sig_scope, set_sig_scope) = signal("current".to_string());
    let (sig_range_input, set_sig_range_input) = signal("1".to_string());
    let (note_comment, set_note_comment) = signal("Please double-check this section.".to_string());
    let (note_pos, set_note_pos) = signal(NormPoint { x: 0.20, y: 0.22 });
    let (stamp_index, set_stamp_index) = signal::<usize>(0);

    // Freehand ink drawing
    // Pointer that is drawing or erasing right now.
    let drawing_ink = StoredValue::new(None::<i32>);
    let finger_pan = StoredValue::new(None::<FingerPan>);
    // Changes whenever a glide after a finger scroll has to stop.
    let glide = StoredValue::new(0_u32);
    let pen_used =
        StoredValue::new(tauri_api::storage_get(PEN_USED_STORAGE_KEY).as_deref() == Some("1"));
    let last_pen_event = StoredValue::new(f64::MIN);

    // Search, Summary, Compare, Bookmarks, Forms, Preflight & Extracted Text
    let (search_query, set_search_query) = signal(String::new());
    let (search_hits, set_search_hits) = signal::<Vec<SearchHit>>(Vec::new());
    // Search highlights belong to the Search panel: once the panel closes (its close button,
    // another drawer taking its place, or anything else that leaves the Search tab) the hits
    // and the find-box query are dropped together, so the on-page marks disappear and nothing
    // still suggests a search whose results are no longer shown.
    let search_panel_open = StoredValue::new(false);
    Effect::new(move |_| {
        let open = right_tab.get() == Some(RightDrawerTab::Search);
        if search_panel_open.get_value() && !open {
            set_search_hits.set(Vec::new());
            set_search_query.set(String::new());
        }
        search_panel_open.set_value(open);
    });
    let (extracted_text, set_extracted_text) = signal::<Option<String>>(None);
    let (summary, set_summary) = signal::<Option<PdfSummary>>(None);
    let (compare_report, set_compare_report) = signal::<Option<CompareReport>>(None);
    let (compare_other_path, set_compare_other_path) = signal::<Option<String>>(None);
    let (compare_all_report, set_compare_all_report) = signal::<Option<DocumentDiffReport>>(None);
    let (resize_preset, set_resize_preset) = signal("a4".to_string());
    let (resize_scale_content, set_resize_scale_content) = signal(true);
    let (bookmarks, set_bookmarks) = signal::<Option<Vec<BookmarkItem>>>(None);
    let (bookmark_editing, set_bookmark_editing) = signal(false);
    let (bookmark_draft, set_bookmark_draft) = signal::<Vec<BookmarkItem>>(Vec::new());
    let (new_bookmark_title, set_new_bookmark_title) = signal(String::new());
    let (new_bookmark_page, set_new_bookmark_page) = signal(String::new());
    let (redact_preset_email, set_redact_preset_email) = signal(true);
    let (redact_preset_phone, set_redact_preset_phone) = signal(true);
    let (redact_preset_card, set_redact_preset_card) = signal(true);
    let (redact_preset_ssn, set_redact_preset_ssn) = signal(true);
    let (redact_preset_ipv4, set_redact_preset_ipv4) = signal(false);
    let (redact_custom_terms, set_redact_custom_terms) = signal(String::new());
    let (redact_case_sensitive, set_redact_case_sensitive) = signal(false);
    let (redact_current_page_only, set_redact_current_page_only) = signal(false);
    let (redact_pattern_report, set_redact_pattern_report) =
        signal::<Option<PatternRedactReport>>(None);
    let (form_fields, set_form_fields) = signal::<Option<Vec<FormFieldInfo>>>(None);
    let (form_draft, set_form_draft) = signal::<HashMap<String, String>>(HashMap::new());
    let (new_field_name, set_new_field_name) = signal(String::new());
    let (new_field_kind, set_new_field_kind) = signal("text".to_string());
    let (new_field_default, set_new_field_default) = signal(String::new());
    let (new_field_options, set_new_field_options) = signal(String::new());
    let (new_field_x, set_new_field_x) = signal::<f32>(12.0);
    let (new_field_y, set_new_field_y) = signal::<f32>(20.0);
    let (new_field_w, set_new_field_w) = signal::<f32>(36.0);
    let (new_field_h, set_new_field_h) = signal::<f32>(5.0);
    let (new_field_multiline, set_new_field_multiline) = signal(false);
    let (new_field_readonly, set_new_field_readonly) = signal(false);
    let (signatures_info, set_signatures_info) = signal::<Option<Vec<SignatureInfo>>>(None);
    let (preflight, set_preflight) = signal::<Option<PreflightReport>>(None);
    let (preflight_profile, set_preflight_profile) = signal("standard".to_string());
    let (pdfa_level, set_pdfa_level) = signal("pdfa-2b".to_string());
    let (pdfa_embed_fonts, set_pdfa_embed_fonts) = signal(true);
    let (pdfa_report, set_pdfa_report) = signal::<Option<PdfAReport>>(None);
    let (pdfa_conversion, set_pdfa_conversion) = signal::<Option<PdfAConversionReport>>(None);
    let (pdfa_busy, set_pdfa_busy) = signal(false);

    // In-place Edit Mode state
    let (editable_content, set_editable_content) = signal::<Option<PageEditableContent>>(None);
    let (selected_text_block, set_selected_text_block) = signal::<Option<EditableTextBlock>>(None);
    let (selected_image_block, set_selected_image_block) =
        signal::<Option<EditableImageBlock>>(None);
    let (selected_object, set_selected_object) = signal::<Option<ObjectSelection>>(None);
    let (arrange_objects, set_arrange_objects) = signal(false);
    let (object_drag, set_object_drag) = signal::<Option<ExistingObjectDrag>>(None);
    let (edit_block_value, set_edit_block_value) = signal(String::new());
    let (edit_block_font_size, set_edit_block_font_size) = signal::<f32>(12.0);
    let (edit_block_font_family, set_edit_block_font_family) = signal("original".to_string());
    let (edit_block_bold, set_edit_block_bold) = signal(false);
    let (edit_block_italic, set_edit_block_italic) = signal(false);
    let (edit_block_underline, set_edit_block_underline) = signal(false);
    let (edit_block_strikethrough, set_edit_block_strikethrough) = signal(false);
    let (edit_block_color_hex, set_edit_block_color_hex) = signal("#141418".to_string());
    let (edit_block_align, set_edit_block_align) = signal("left".to_string());
    let (edit_block_align_explicit, set_edit_block_align_explicit) = signal(false);
    let (edit_block_highlight, set_edit_block_highlight) = signal::<Option<String>>(None);
    let (edit_block_script, set_edit_block_script) = signal("normal".to_string());
    let (edit_block_letter_spacing, set_edit_block_letter_spacing) = signal::<f32>(0.0);
    let (edit_block_line_height, set_edit_block_line_height) = signal::<f32>(1.2);
    let init_dock = match tauri_api::storage_get("paperbat.studio.edit_dock").as_deref() {
        Some("left") => EditDock::Left,
        Some("right") => EditDock::Right,
        _ => EditDock::Float,
    };
    let (edit_dock, set_edit_dock) = signal(init_dock);
    let (edit_block_pos_override, set_edit_block_pos_override) = signal::<Option<(f32, f32)>>(None);
    let (popover_offset, set_popover_offset) = signal::<(f32, f32)>((0.0, 0.0));
    let popover_drag = StoredValue::new(None::<(i32, i32, f32, f32)>);
    let bbox_drag = StoredValue::new(None::<(i32, i32, f32, f32)>);
    let (find_text_val, set_find_text_val) = signal(String::new());
    let (replace_text_val, set_replace_text_val) = signal(String::new());

    // DOM refs & non-reactive tracking values
    let search_input_ref = NodeRef::<leptos::html::Input>::new();
    let page_jump_ref = NodeRef::<leptos::html::Input>::new();
    let viewer_ref = NodeRef::<leptos::html::Div>::new();
    let drag_interaction = StoredValue::new(None::<DragInteraction>);
    let hand_pan_origin = StoredValue::new(None::<(i32, i32, i32, i32)>);
    let (hand_panning, set_hand_panning) = signal(false);
    let last_wheel_flip_ms = StoredValue::new(0.0_f64);
    let programmatic_scroll_until = StoredValue::new(0.0_f64);

    // Document-wide Comments & Drawings review panel (Issue #20)
    let init_comment_font = tauri_api::storage_get("paperbat.comments.font_size")
        .and_then(|s| s.parse::<u32>().ok())
        .map(|v| v.clamp(10, 24))
        .unwrap_or(12);
    let init_comment_box = tauri_api::storage_get("paperbat.comments.box_size")
        .and_then(|s| s.parse::<u32>().ok())
        .map(|v| v.clamp(14, 48))
        .unwrap_or(22);
    let init_comment_blink = tauri_api::storage_get("paperbat.comments.blink")
        .map(|s| s == "1" || s == "true")
        .unwrap_or(false);
    let init_comment_icon_style = tauri_api::storage_get("paperbat.comments.icon_style")
        .map(|s| normalize_comment_icon_style(&s).to_string())
        .unwrap_or_else(|| "badge".to_string());
    let (annotations, set_annotations) = signal::<Vec<DocumentAnnotation>>(Vec::new());
    let (comments_panel_open, set_comments_panel_open) = signal(false);
    let (focused_annot_id, set_focused_annot_id) = signal::<Option<String>>(None);
    let (comment_drafts, set_comment_drafts) = signal::<HashMap<String, String>>(HashMap::new());
    let (comment_font_size, set_comment_font_size) = signal::<u32>(init_comment_font);
    let (comment_box_size, set_comment_box_size) = signal::<u32>(init_comment_box);
    let (comment_blink, set_comment_blink) = signal::<bool>(init_comment_blink);
    let (comment_icon_style, set_comment_icon_style) = signal::<String>(init_comment_icon_style);

    // Offline OCR state (built-in ocrs, Tesseract, and native Windows OCR)
    let (ocr_status_info, set_ocr_status_info) = signal::<Option<tauri_api::OcrStatus>>(None);
    let (ocr_lang, set_ocr_lang) = signal(init_home_prefs.default_ocr_lang.clone());
    let (ocr_engine, set_ocr_engine) = signal(init_home_prefs.default_ocr_engine.clone());
    let (ocr_scope, set_ocr_scope) = signal("current".to_string());
    let (ocr_range, set_ocr_range) = signal("1".to_string());
    let (ocr_dpi, set_ocr_dpi) = signal::<u32>(init_home_prefs.default_ocr_dpi);
    let (ocr_force, set_ocr_force) = signal(init_home_prefs.default_ocr_force);
    let (ocr_progress, set_ocr_progress) = signal::<Option<(u32, u32, String)>>(None);
    let (ocr_last_pages, set_ocr_last_pages) = signal::<Vec<tauri_api::OcrPageResult>>(Vec::new());
    let (ocr_min_conf, set_ocr_min_conf) = signal::<f32>(75.0);
    let (show_ocr_suspects, set_show_ocr_suspects) = signal(true);
    let (meas_kind, set_meas_kind) = signal("distance".to_string());
    let (meas_unit, set_meas_unit) = signal(init_home_prefs.measure_unit.clone());
    let (meas_scale, set_meas_scale) = signal(init_home_prefs.measure_scale_ratio.clone());
    let (meas_points, set_meas_points) =
        signal::<Vec<(f32, f32)>>(vec![(20.0, 30.0), (60.0, 30.0)]);
    // PP-OCR Arabic-script model pack download state.
    let (ppocr_downloading, set_ppocr_downloading) = signal(false);
    let (ppocr_dl_progress, set_ppocr_dl_progress) =
        signal::<Option<tauri_api::OcrModelsProgress>>(None);
    let (ppocr_dl_error, set_ppocr_dl_error) = signal::<Option<String>>(None);

    Effect::new(move |_| {
        if active_tool.get() == Some(StudioToolId::Ocr)
            && ocr_status_info.with_untracked(Option::is_none)
        {
            wasm_bindgen_futures::spawn_local(async move {
                if let Ok(st) = tauri_api::ocr_status().await {
                    set_ocr_status_info.try_set(Some(st));
                }
            });
        }
    });

    Effect::new(move |_| {
        tauri_api::listen_tauri_event("ocr-progress", move |payload| {
            let page = payload.get("page").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let total = payload.get("total").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let eng = payload
                .get("engine")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if total > 0 {
                let _ = set_ocr_progress.try_set(Some((page, total, eng)));
            }
        });
    });

    Effect::new(move |_| {
        tauri_api::listen_ocr_models_progress(move |progress| {
            let _ = set_ppocr_dl_progress.try_set(Some(progress));
        });
    });

    let handle_download_ppocr = move |_| {
        if ppocr_downloading.get_untracked() {
            return;
        }
        set_ppocr_downloading.set(true);
        set_ppocr_dl_error.set(None);
        set_ppocr_dl_progress.set(None);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::download_ppocr_pack().await {
                Ok(_) => {
                    // Refresh the full OCR status so the engine list, the
                    // language presets, and the pack state all reflect the pack.
                    if let Ok(st) = tauri_api::ocr_status().await {
                        set_ocr_status_info.try_set(Some(st));
                    }
                }
                Err(err) if err == "cancelled" => {
                    set_ppocr_dl_error.try_set(Some(i18n.t(
                        "studio.ocr.pack_cancelled",
                        "Model pack download cancelled.",
                    )));
                }
                Err(err) => {
                    set_ppocr_dl_error.try_set(Some(i18n.tf(
                        "studio.ocr.pack_error",
                        "Model pack download failed: {error}",
                        &[("error", &err)],
                    )));
                }
            }
            let _ = set_ppocr_dl_progress.try_set(None);
            let _ = set_ppocr_downloading.try_set(false);
        });
    };

    let handle_cancel_ppocr = move |_| {
        wasm_bindgen_futures::spawn_local(async move {
            let _ = tauri_api::cancel_ppocr_download().await;
        });
    };

    let handle_run_ocr = move |_| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let total = pages.with_untracked(Vec::len).max(1) as u32;
        let cur = pages
            .with_untracked(|list| {
                list.get(active_index.get_untracked())
                    .map(|p| p.source_page)
            })
            .unwrap_or(1)
            .clamp(1, total);
        let scope = ocr_scope.get_untracked();
        let range = ocr_range.get_untracked();
        let target_pages: Option<Vec<u32>> = match scope.as_str() {
            "all" => None,
            "range" => match parse_sig_pages("range", &range, cur, total) {
                Ok(list) => Some(list),
                Err(err) => {
                    on_status.run((StatusKind::Err, err));
                    return;
                }
            },
            _ => Some(vec![cur]),
        };
        let lang = ocr_lang.get_untracked();
        let engine = ocr_engine.get_untracked();
        let dpi = ocr_dpi.get_untracked();
        let force = ocr_force.get_untracked();
        set_busy.set(true);
        set_ocr_progress.set(None);
        on_status.run((
            StatusKind::Idle,
            i18n.t("studio.ocr.running", "Running offline OCR..."),
        ));
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("ocr").await {
                Ok(out) => match tauri_api::ocr_pdf(
                    &path,
                    Some(&out),
                    target_pages.as_deref(),
                    &lang,
                    dpi,
                    &engine,
                    force,
                    None,
                )
                .await
                {
                    Ok(res) => {
                        let engine = res.engine_used.clone();
                        let words = res.total_words;
                        let pages_n = res.pages_processed;
                        set_ocr_last_pages.try_set(res.pages);
                        set_extracted_text.try_set(Some(res.text));
                        set_right_tab.try_set(Some(RightDrawerTab::Text));
                        on_apply_edit.run(AppliedEdit {
                            tab_id: src_tab_id,
                            source_path: path,
                            new_path: out,
                            label: format!(
                                "OCR ({engine}): {words} word(s) across {pages_n} page(s)"
                            ),
                        });
                    }
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            let _ = set_ocr_progress.try_set(None);
            let _ = set_busy.try_set(false);
        });
    };

    Effect::new(move |_| {
        let path = tab.with(|t| t.meta.file_path.clone());
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::list_annotations(&path).await {
                Ok(list) => {
                    if tab.try_with_untracked(|t| t.meta.file_path == path) == Some(true) {
                        let mut drafts = HashMap::with_capacity(list.len());
                        for a in &list {
                            if a.kind == "comment" {
                                drafts.insert(a.id.clone(), a.contents.clone());
                            }
                        }
                        set_comment_drafts.try_set(drafts);
                        set_annotations.try_set(list);
                    }
                }
                Err(_) => {
                    if tab.try_with_untracked(|t| t.meta.file_path == path) == Some(true) {
                        set_annotations.try_set(Vec::new());
                    }
                }
            }
        });
    });

    let focus_annotation = move |annot: DocumentAnnotation, from_page: bool| {
        let id = annot.id.clone();
        set_focused_annot_id.set(Some(id.clone()));
        if from_page {
            set_left_open.set(true);
            set_comments_panel_open.set(true);
            let card_id = format!("comment-card-{id}");
            let input_id = format!("comment-input-{id}");
            let is_comment = annot.kind == "comment";
            wasm_bindgen_futures::spawn_local(async move {
                // Allow Leptos to flush DOM when opening the panel before scrolling/focusing.
                let promise = js_sys::Promise::resolve(&JsValue::UNDEFINED);
                let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
                if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
                    if let Some(card) = doc.get_element_by_id(&card_id) {
                        card.scroll_into_view();
                    }
                    if is_comment
                        && let Some(input) = doc
                            .get_element_by_id(&input_id)
                            .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
                    {
                        let _ = input.focus();
                    }
                }
            });
        } else {
            let target_page = annot.page;
            let found_idx =
                pages.with_untracked(|list| list.iter().position(|p| p.source_page == target_page));
            if let Some(idx) = found_idx {
                programmatic_scroll_until.set_value(js_sys::Date::now() + 450.0);
                set_active_index.set(idx);
            }
            let marker_id = format!("pdf-annot-{id}");
            let fallback_idx = found_idx;
            wasm_bindgen_futures::spawn_local(async move {
                let promise = js_sys::Promise::resolve(&JsValue::UNDEFINED);
                let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
                if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
                    if let Some(marker) = doc.get_element_by_id(&marker_id) {
                        marker.scroll_into_view();
                    } else if let Some(idx) = fallback_idx
                        && let Some(stage) = active_stage_el(idx)
                    {
                        stage.scroll_into_view();
                    }
                }
            });
        }
    };

    let save_comment_text = move |annot: DocumentAnnotation, next_text: String| {
        if next_text == annot.contents {
            return;
        }
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let page = annot.page;
        let annot_index = annot.annot_index;
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("annot_edit").await {
                Ok(out) => match tauri_api::update_annotation(
                    &path,
                    page,
                    annot_index,
                    Some(&next_text),
                    None,
                    &out,
                )
                .await
                {
                    Ok(()) => on_apply_edit.run(AppliedEdit {
                        tab_id: src_tab_id,
                        source_path: path,
                        new_path: out,
                        label: i18n.t("studio.comments.updated", "Updated comment"),
                    }),
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let toggle_comment_done = move |annot: DocumentAnnotation| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let page = annot.page;
        let annot_index = annot.annot_index;
        let next_done = !annot.done;
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("annot_done").await {
                Ok(out) => match tauri_api::update_annotation(
                    &path,
                    page,
                    annot_index,
                    None,
                    Some(next_done),
                    &out,
                )
                .await
                {
                    Ok(()) => on_apply_edit.run(AppliedEdit {
                        tab_id: src_tab_id,
                        source_path: path,
                        new_path: out,
                        label: if next_done {
                            i18n.t("studio.comments.marked_done", "Marked comment done")
                        } else {
                            i18n.t("studio.comments.reopened", "Reopened comment")
                        },
                    }),
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let delete_annot_item = move |annot: DocumentAnnotation| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let page = annot.page;
        let annot_index = annot.annot_index;
        let id = annot.id.clone();
        // Highlights delete their tagged fill from the page content too, not just a comment.
        let deleted_msg = if annot.subtype == "Highlight" {
            i18n.t("studio.comments.highlight_removed", "Removed highlight")
        } else {
            i18n.t("studio.comments.deleted", "Deleted comment")
        };
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("annot_del").await {
                Ok(out) => {
                    match tauri_api::delete_annotation(&path, page, annot_index, &out).await {
                        Ok(()) => {
                            if focused_annot_id.get_untracked().as_deref() == Some(id.as_str()) {
                                set_focused_annot_id.try_set(None);
                            }
                            on_apply_edit.run(AppliedEdit {
                                tab_id: src_tab_id,
                                source_path: path,
                                new_path: out,
                                label: deleted_msg,
                            });
                        }
                        Err(err) => on_status.run((StatusKind::Err, err)),
                    }
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let set_dock_mode = move |next: EditDock| {
        set_edit_dock.set(next);
        let key = match next {
            EditDock::Left => {
                set_left_open.set(true);
                if right_tab.get_untracked() == Some(RightDrawerTab::TextEdit) {
                    set_right_tab.set(None);
                }
                "left"
            }
            EditDock::Right => {
                set_right_tab.set(Some(RightDrawerTab::TextEdit));
                "right"
            }
            EditDock::Float => {
                if right_tab.get_untracked() == Some(RightDrawerTab::TextEdit) {
                    set_right_tab.set(None);
                }
                set_popover_offset.set((0.0, 0.0));
                "float"
            }
        };
        tauri_api::storage_set("paperbat.studio.edit_dock", key);
    };

    let scroll_to_page = move |idx: usize| {
        set_active_index.set(idx);
        if !presentation_mode.get_untracked() {
            programmatic_scroll_until.set_value(js_sys::Date::now() + 250.0);
            if let Some(el) = active_stage_el(idx) {
                el.scroll_into_view();
            }
        } else if let Some(el) = viewer_ref.get_untracked() {
            el.set_scroll_top(0);
        }
    };

    // Scroll to `idx` once the page stages rebuilt for a newly activated tab are laid out
    // (next animation frame), keeping the scroll-spy quiet during the programmatic jump.
    let scroll_to_page_after_layout = move |idx: usize| {
        programmatic_scroll_until.set_value(js_sys::Date::now() + 450.0);
        let cb = wasm_bindgen::closure::Closure::once_into_js(move || {
            // Another tab switch or unmount may have happened before this frame; only scroll
            // if the component is still alive and sitting on the page we restored.
            if active_index.try_get_untracked() != Some(idx) {
                return;
            }
            programmatic_scroll_until.try_set_value(js_sys::Date::now() + 300.0);
            if presentation_mode.try_get_untracked().unwrap_or(false) || idx == 0 {
                if let Some(v) = viewer_ref.try_get_untracked().flatten() {
                    v.set_scroll_top(0);
                }
            } else if let Some(el) = active_stage_el(idx) {
                el.scroll_into_view();
            }
        });
        if let Some(win) = web_sys::window() {
            let _ = win.request_animation_frame(cb.as_ref().unchecked_ref());
        }
    };

    // Load installed OS font families once for the Word-ribbon font dropdown
    Effect::new(move |_| {
        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(list) = tauri_api::list_system_fonts().await {
                set_system_fonts.try_set(list);
            }
        });
    });

    let last_tab_id = StoredValue::new(initial_tab.id.clone());
    let last_file_path = StoredValue::new(initial_tab.meta.file_path.clone());
    let last_initial_tool = StoredValue::new((String::new(), None::<String>, 0u64));
    let render_gen = StoredValue::new(0u64);
    // Track (file_path, zoom bits) to detect stale content or scale.
    let last_render_context = StoredValue::new((String::new(), 0u32));
    let inspect_gen = StoredValue::new(0u64);
    let thumb_gen = StoredValue::new(0u64);

    // Derived active page item & source page
    let current_source_page = Signal::derive(move || {
        let idx = active_index.get();
        pages
            .with(|list| list.get(idx).map(|p| p.source_page))
            .unwrap_or(1)
    });

    let current_rotate_delta = Signal::derive(move || {
        let idx = active_index.get();
        pages
            .with(|list| list.get(idx).map(|p| p.rotate_delta))
            .unwrap_or(0)
    });

    let active_page_dims_pt = move || -> (f32, f32) {
        let src_page = current_source_page.get_untracked();
        let rot_delta = current_rotate_delta.get_untracked();
        let (raw_w, raw_h) = tab.with_untracked(|t| {
            t.meta
                .pages
                .iter()
                .find(|mp| mp.page_number == src_page)
                .map(|mp| (mp.width_pt.max(120.0), mp.height_pt.max(120.0)))
                .unwrap_or((595.28, 841.89))
        });
        if (rot_delta % 180).abs() == 90 {
            (raw_h, raw_w)
        } else {
            (raw_w, raw_h)
        }
    };

    let refresh_printers = move || {
        set_printers_error.set(None);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::list_printers().await {
                Ok(info) => {
                    let chosen = info
                        .default_printer
                        .clone()
                        .or_else(|| info.printers.first().cloned())
                        .unwrap_or_default();
                    set_print_selected_printer.try_update(|cur| {
                        if cur.is_empty() || !info.printers.contains(cur) {
                            *cur = chosen;
                        }
                    });
                    set_printers_info.try_set(Some(info));
                }
                Err(err) => {
                    set_printers_info.try_set(Some(tauri_api::PrinterListInfo {
                        default_printer: None,
                        printers: Vec::new(),
                    }));
                    set_printers_error.try_set(Some(err));
                }
            }
        });
    };

    let print_target_pages = Memo::new(move |_| {
        let total = tab.with(|t| t.meta.page_count).max(1);
        let cur = current_source_page.get().clamp(1, total);
        let scope = print_page_scope.get();
        if scope == "current_view" {
            return vec![print_current_view_page.get().clamp(1, total)];
        }
        let range = print_page_range.get();
        let subset = print_page_subset.get();
        let reverse = print_reverse_order.get();
        let mut list = match scope.as_str() {
            "current" => vec![cur],
            "range" => parse_sig_pages("range", &range, cur, total).unwrap_or_else(|_| vec![cur]),
            _ => (1..=total).collect(),
        };
        match subset.as_str() {
            "odd" => list.retain(|p| p % 2 == 1),
            "even" => list.retain(|p| p % 2 == 0),
            _ => {}
        }
        if reverse {
            list.reverse();
        }
        list
    });

    Effect::new(move |_| {
        if !print_modal_open.get() {
            return;
        }
        let scope = print_page_scope.get();
        let targets = print_target_pages.get();
        if targets.is_empty() {
            set_print_preview_url.set(None);
            return;
        }
        let idx = print_preview_idx.get().min(targets.len() - 1);
        if idx != print_preview_idx.get_untracked() {
            set_print_preview_idx.set(idx);
        }
        let target_page = targets[idx];
        let path = tab.with_untracked(|t| t.meta.file_path.clone());
        if scope == "current_view" {
            let rect = print_current_view_rect.get();
            let rot = print_current_view_rot.get();
            set_print_preview_url.set(None);
            wasm_bindgen_futures::spawn_local(async move {
                if let Ok(r) =
                    tauri_api::render_cropped_page(&path, target_page, &rect, rot, 1.5).await
                {
                    let still_wanted = print_modal_open.get_untracked()
                        && print_page_scope.get_untracked() == "current_view"
                        && print_current_view_page.get_untracked() == target_page;
                    if still_wanted {
                        set_print_preview_url.try_set(Some(r.data_url));
                    }
                }
            });
            return;
        }
        if let Some(cached) =
            rendered_pages.with_untracked(|m| m.get(&target_page).map(|r| r.data_url.clone()))
        {
            set_print_preview_url.set(Some(cached));
            return;
        }
        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(r) = tauri_api::render_page(&path, target_page, 1.25).await {
                let still_wanted = print_modal_open.get_untracked()
                    && print_page_scope.get_untracked() != "current_view"
                    && print_target_pages.with_untracked(|ts| {
                        let ci = print_preview_idx.get_untracked();
                        ts.get(ci.min(ts.len().saturating_sub(1))).copied() == Some(target_page)
                    });
                if still_wanted {
                    set_print_preview_url.try_set(Some(r.data_url));
                }
            }
        });
    });

    // `preset_pages` opens the dialog on a custom range of source pages
    // (print this page / the selected pages from a context menu).
    let open_print_modal_preset = move |preset_pages: Option<Vec<u32>>| {
        let total = pages.with_untracked(Vec::len).max(1);
        let view_rect = viewer_ref
            .get_untracked()
            .zip(active_stage_el(active_index.get_untracked()))
            .and_then(|(viewer, stage)| {
                let vr = viewer.get_bounding_client_rect();
                let sr = stage.get_bounding_client_rect();
                if sr.width() <= 1.0 || sr.height() <= 1.0 {
                    return None;
                }
                let ix0 = vr.left().max(sr.left());
                let iy0 = vr.top().max(sr.top());
                let ix1 = vr.right().min(sr.right());
                let iy1 = vr.bottom().min(sr.bottom());
                if ix1 <= ix0 + 2.0 || iy1 <= iy0 + 2.0 {
                    return None;
                }
                let x = ((ix0 - sr.left()) / sr.width()).clamp(0.0, 0.99) as f32;
                let y = ((iy0 - sr.top()) / sr.height()).clamp(0.0, 0.99) as f32;
                let w =
                    ((ix1 - ix0) / sr.width()).clamp(0.01, (1.0 - f64::from(x)).max(0.01)) as f32;
                let h =
                    ((iy1 - iy0) / sr.height()).clamp(0.01, (1.0 - f64::from(y)).max(0.01)) as f32;
                Some(NormalizedRect {
                    x,
                    y,
                    width: w,
                    height: h,
                })
            })
            .unwrap_or(NormalizedRect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            });
        let latest_prefs = crate::tool_registry::load_home_prefs();
        set_print_dpi.set(latest_prefs.default_print_dpi);
        set_print_margin_mm.set(latest_prefs.default_print_margin_mm);
        set_print_duplex.set(latest_prefs.default_print_duplex);
        set_print_grayscale.set(latest_prefs.default_print_grayscale);
        set_print_current_view_rect.set(view_rect);
        set_print_current_view_page.set(current_source_page.get_untracked());
        set_print_current_view_rot.set(current_rotate_delta.get_untracked());
        match preset_pages.filter(|list| !list.is_empty()) {
            Some(list) => {
                set_print_page_scope.set("range".to_string());
                set_print_page_range.set(
                    list.iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(","),
                );
            }
            None => {
                set_print_page_range.set(if total == 1 {
                    "1".to_string()
                } else {
                    format!("1-{total}")
                });
            }
        }
        set_print_preview_idx.set(0);
        set_print_preview_url.set(None);
        set_print_sheet_pages.set(Vec::new());
        set_print_modal_open.set(true);
        refresh_printers();
    };

    let open_print_modal = move || open_print_modal_preset(None);

    let load_signatures = move || {
        let path = tab.with_untracked(|t| t.meta.file_path.clone());
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::inspect_signatures(&path).await {
                Ok(list) => {
                    // Ignore the answer if the document changed meanwhile.
                    if tab.try_with_untracked(|t| t.meta.file_path == path) == Some(true) {
                        set_signatures_info.try_set(Some(list));
                    }
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
        });
    };

    let start_cert_sign = move || {
        cert_field.set(None);
        cert_error.set(None);
        set_overlay_rect.set(NormalizedRect {
            x: 0.54,
            y: 0.76,
            width: 0.38,
            height: 0.09,
        });
        load_signatures();
    };

    // Helper: activate interactive quick mode
    let activate_mode = move |mode: QuickMode| {
        set_quick_mode.set(mode);
        set_selected_text_block.set(None);
        set_selected_image_block.set(None);
        set_selection_popover.set(None);
        set_selected_object.set(None);
        set_object_drag.set(None);
        match mode {
            QuickMode::Comment => {
                set_left_open.set(true);
                set_comments_panel_open.set(true);
            }
            QuickMode::Sign => set_sig_modal_open.set(true),
            QuickMode::CertSign => start_cert_sign(),
            QuickMode::Highlight => set_overlay_rect.set(NormalizedRect {
                x: 0.14,
                y: 0.25,
                width: 0.42,
                height: 0.045,
            }),
            QuickMode::Redact => set_overlay_rect.set(NormalizedRect {
                x: 0.14,
                y: 0.30,
                width: 0.34,
                height: 0.05,
            }),
            QuickMode::Stamp => set_overlay_rect.set(NormalizedRect {
                x: 0.56,
                y: 0.12,
                width: 0.28,
                height: 0.075,
            }),
            _ => {}
        }
    };

    // Re-read the browser text selection after the mouse is released in Select mode so the
    // floating marker palette offers to highlight exactly the selected words.
    let refresh_text_selection = move || {
        let next = if quick_mode.get_untracked() == QuickMode::Select
            && current_rotate_delta.get_untracked() == 0
            && editable_content.with_untracked(Option::is_some)
        {
            let layer = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.query_selector(".pdf-text-layer").ok().flatten());
            let stage = active_stage_el(active_index.get_untracked());
            match (layer, stage) {
                (Some(layer), Some(stage)) => read_text_selection_popover(&layer, &stage),
                _ => None,
            }
        } else {
            None
        };
        // Skip unchanged updates so stray mouseups do not rebuild the palette DOM (which
        // would replace a swatch button between its mousedown and click).
        if selection_popover.with_untracked(|cur| *cur == next) {
            return;
        }
        set_selection_popover.set(next);
    };

    // Drop the native blue selection (if any) and close the palette.
    let dismiss_text_selection = move || {
        set_selection_popover.set(None);
        if let Some(sel) = web_sys::window().and_then(|w| w.get_selection().ok().flatten()) {
            let _ = sel.remove_all_ranges();
        }
    };

    // Apply a text-selection markup (highlight, underline, or strikeout) to the pending selection.
    let apply_text_markup = move |hex: String, kind: &'static str| {
        let Some(pop) = selection_popover.get_untracked() else {
            return;
        };
        if busy.get_untracked() {
            return;
        }
        let Some(color) = hex_to_rgb(&hex) else {
            return;
        };
        set_marker_hex.set(hex);
        dismiss_text_selection();
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let page = current_source_page.get_untracked();
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            let res = async {
                let out = tauri_api::create_temp_output("text_markup").await?;
                tauri_api::add_text_markup(&path, page, &pop.rects, color, kind, &pop.text, &out)
                    .await?;
                Ok::<String, String>(out)
            }
            .await;
            match res {
                Ok(out) => {
                    let msg = match kind {
                        "underline" => {
                            i18n.t("studio.text_markup.underlined", "Underlined selected text")
                        }
                        "strikeout" => {
                            i18n.t("studio.text_markup.struck", "Struck out selected text")
                        }
                        _ => i18n.t("studio.text_highlight.applied", "Highlighted selected text"),
                    };
                    on_apply_edit.run(AppliedEdit {
                        tab_id: src_tab_id,
                        source_path: path,
                        new_path: out,
                        label: msg,
                    });
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let apply_text_highlight = move |hex: String| {
        apply_text_markup(hex, "highlight");
    };

    // Helper: rotate a page in the local page list
    let rotate_page = move |idx: usize| {
        set_pages.update(|list| {
            if let Some(p) = list.get_mut(idx) {
                p.rotate_delta = (p.rotate_delta + 90) % 360;
            }
        });
        set_dirty_order.set(true);
    };

    let move_page = move |idx: usize, dir: isize| {
        let len = pages.with_untracked(Vec::len);
        let target = idx as isize + dir;
        if target < 0 || target as usize >= len {
            return;
        }
        let target = target as usize;
        set_pages.update(|list| {
            list.swap(idx, target);
        });
        set_active_index.set(target);
        set_dirty_order.set(true);
    };

    // Drop a thumbnail card into a slot between pages (drag reorder).
    let drop_thumb_card = move |source: usize, slot: usize| {
        let mut moved_to = None;
        set_pages.update(|list| {
            moved_to = apply_slot_move(list, source, slot);
        });
        if let Some(target) = moved_to {
            set_active_index.set(target);
            set_dirty_order.set(true);
        }
    };

    let delete_page = move |idx: usize| {
        let len = pages.with_untracked(Vec::len);
        if len <= 1 {
            return;
        }
        set_pages.update(|list| {
            if idx < list.len() {
                list.remove(idx);
            }
        });
        set_active_index.update(|c| {
            let max_idx = len.saturating_sub(2);
            if *c > max_idx {
                *c = max_idx;
            }
        });
        set_dirty_order.set(true);
    };

    // Local page operations for the thumbnail context menu; like the
    // drawer buttons they edit the page list and mark the order dirty.
    let rotate_page_by = move |idx: usize, delta: i32| {
        set_pages.update(|list| {
            if let Some(p) = list.get_mut(idx) {
                p.rotate_delta = (p.rotate_delta + delta).rem_euclid(360);
            }
        });
        set_dirty_order.set(true);
    };

    let duplicate_page = move |idx: usize| {
        let stamp = js_sys::Date::now() as u64;
        let rand_part = (js_sys::Math::random() * 1_000_000.0) as u32;
        set_pages.update(|list| {
            if let Some(item) = list.get(idx).cloned() {
                let copy = OrganizeGridItem {
                    id: format!("{}-dup-{stamp}-{rand_part}", item.id),
                    source_page: item.source_page,
                    rotate_delta: item.rotate_delta,
                };
                list.insert(idx + 1, copy);
            }
        });
        set_dirty_order.set(true);
    };

    let move_page_to = move |idx: usize, target: usize| {
        let len = pages.with_untracked(Vec::len);
        if idx >= len || target >= len || idx == target {
            return;
        }
        set_pages.update(|list| {
            let item = list.remove(idx);
            list.insert(target, item);
        });
        set_active_index.set(target);
        set_dirty_order.set(true);
    };

    Effect::new(move |_| {
        let current = tab.get();
        let tab_changed = current.id != last_tab_id.get_value();
        let path = current.meta.file_path.clone();
        if tab_changed || path != last_file_path.get_value() {
            last_tab_id.set_value(current.id.clone());
            last_file_path.set_value(path);
            let (new_pages, has_pending) = if let Some(pending) = &current.pending_page_transforms {
                let rebuilt = pending
                    .iter()
                    .enumerate()
                    .map(|(i, p)| OrganizeGridItem {
                        id: format!("{}-pending-{i}", current.id),
                        source_page: p.source_page,
                        rotate_delta: p.rotate_delta,
                    })
                    .collect();
                (rebuilt, true)
            } else {
                (build_page_items(&current), false)
            };
            let new_page_len = new_pages.len();
            let page_count = current.meta.page_count;
            set_pages.set(new_pages);
            set_dirty_order.set(has_pending);
            set_search_hits.set(Vec::new());
            if tab_changed {
                pending_zoom_anchor.set_value(None);
                if let Some(raf_id) = zoom_anchor_raf_id.get_value() {
                    zoom_anchor_raf_id.set_value(None);
                    if let Some(w) = web_sys::window() {
                        let _ = w.cancel_animation_frame(raf_id);
                    }
                }
                // Reopen the document on the page it was last viewed on (clamped).
                let restored_index = if home_prefs.get_untracked().remember_last_page {
                    restored_page_index(
                        tauri_api::storage_get(LAST_PAGE_STORAGE_KEY).as_deref(),
                        &current.original_path,
                        new_page_len,
                    )
                } else {
                    0
                };
                set_active_index.set(restored_index);
                scroll_to_page_after_layout(restored_index);
                set_rendered_pages.set(HashMap::new());
                set_compare_report.set(None);
                set_compare_other_path.set(None);
                set_compare_all_report.set(None);
                set_meta_title.set(current.meta.title.clone().unwrap_or_default());
                set_meta_author.set(current.meta.author.clone().unwrap_or_default());
                set_meta_subject.set(current.meta.subject.clone().unwrap_or_default());
                set_meta_keywords.set(String::new());
                set_pending_sig.set(None);
                set_pending_sig_aspect.set(None);
                set_pending_insert_image.set(None);
                set_pending_insert_image_preview.set(None);
                set_pending_insert_image_aspect.set(None);
                set_organize_grid_open.set(false);
                set_ocr_last_pages.set(Vec::new());
            } else {
                set_active_index.update(|cur| {
                    let max_idx = (page_count as usize).saturating_sub(1);
                    if *cur > max_idx {
                        *cur = max_idx;
                    }
                });
            }
            set_thumbnails.set(HashMap::new());
            set_extracted_text.set(None);
            set_summary.set(None);
            set_bookmarks.set(None);
            set_bookmark_editing.set(false);
            set_bookmark_draft.set(Vec::new());
            set_new_bookmark_title.set(String::new());
            set_new_bookmark_page.set(String::new());
            set_redact_pattern_report.set(None);
            set_form_fields.set(None);
            set_form_draft.set(HashMap::new());
            set_signatures_info.set(None);
            set_preflight.set(None);
            set_pdfa_report.set(None);
            set_pdfa_conversion.set(None);
            ink.path_changed(&current.id, &current.meta.file_path);
            if tab_changed {
                // Strokes belong to the document they were drawn on.
                on_commit_ink.run(());
            }
            set_editable_content.set(None);
            set_selected_text_block.set(None);
            set_selected_image_block.set(None);
            set_selection_popover.set(None);
            set_selected_object.set(None);
            set_object_drag.set(None);
            set_edit_block_pos_override.set(None);
            set_popover_offset.set((0.0, 0.0));
            set_split_spec.set(format!("1-{}", page_count.clamp(1, 2)));
        }

        // React to initial_tool routed from Home / AllToolsView / Command Palette
        let tool_key = (
            current.id.clone(),
            current.initial_tool.clone(),
            current.initial_tool_seq,
        );
        if tool_key != last_initial_tool.get_value() {
            last_initial_tool.set_value(tool_key);
            if let Some(tool_name) = current.initial_tool.as_deref()
                && let Some(tool) = StudioToolId::from_name(tool_name)
            {
                set_active_tool.set(Some(tool));
                set_left_open.set(true);
                match tool {
                    StudioToolId::Organize => set_organize_grid_open.set(true),
                    StudioToolId::Sign => {
                        set_quick_mode.set(QuickMode::Sign);
                        set_sig_modal_open.set(true);
                    }
                    StudioToolId::CertSign => {
                        set_quick_mode.set(QuickMode::CertSign);
                        start_cert_sign();
                    }
                    StudioToolId::Edit => set_quick_mode.set(QuickMode::EditContent),
                    StudioToolId::AddText => set_quick_mode.set(QuickMode::Text),
                    StudioToolId::Comment => set_quick_mode.set(QuickMode::Comment),
                    StudioToolId::Draw => set_quick_mode.set(QuickMode::Draw),
                    StudioToolId::Redact => {
                        set_quick_mode.set(QuickMode::Redact);
                        set_overlay_rect.set(NormalizedRect {
                            x: 0.14,
                            y: 0.30,
                            width: 0.34,
                            height: 0.05,
                        });
                    }
                    StudioToolId::Stamp => {
                        set_quick_mode.set(QuickMode::Stamp);
                        set_overlay_rect.set(NormalizedRect {
                            x: 0.56,
                            y: 0.12,
                            width: 0.28,
                            height: 0.075,
                        });
                    }
                    StudioToolId::Export => match tool_name {
                        "export_md" => set_export_format.set("md".to_string()),
                        "export_html" => set_export_format.set("html".to_string()),
                        "export_images" => set_export_format.set("png".to_string()),
                        _ => set_export_format.set("docx".to_string()),
                    },
                    StudioToolId::Highlight => {
                        set_quick_mode.set(QuickMode::Highlight);
                        set_overlay_rect.set(NormalizedRect {
                            x: 0.14,
                            y: 0.30,
                            width: 0.34,
                            height: 0.05,
                        });
                    }
                    StudioToolId::InsertBlank => {
                        let src_tab_id = current.id.clone();
                        let path = current.meta.file_path.clone();
                        let after = current_source_page.get_untracked();
                        set_busy.set(true);
                        wasm_bindgen_futures::spawn_local(async move {
                            match tauri_api::create_temp_output("blank").await {
                                Ok(out) => {
                                    match tauri_api::insert_blank_page(&path, after, &out).await {
                                        Ok(_) => on_apply_edit.run(AppliedEdit {
                                            tab_id: src_tab_id,
                                            source_path: path,
                                            new_path: out,
                                            label: i18n.tf(
                                                "studio.status.blank_inserted",
                                                "Inserted blank A4 page after page {page}",
                                                &[("page", &after.to_string())],
                                            ),
                                        }),
                                        Err(err) => on_status.run((StatusKind::Err, err)),
                                    }
                                }
                                Err(err) => on_status.run((StatusKind::Err, err)),
                            }
                            set_busy.try_set(false);
                        });
                    }
                    StudioToolId::InsertFromFile => {
                        set_insert_initial_after.set(current_source_page.get_untracked());
                        set_insert_dialog_open.set(true);
                    }
                    StudioToolId::ScanPage => {
                        let src_tab_id = current.id.clone();
                        let path = current.meta.file_path.clone();
                        let after = current_source_page.get_untracked();
                        set_busy.set(true);
                        on_status.run((
                            StatusKind::Idle,
                            i18n.t("scan.scanning", "Opening scanner..."),
                        ));
                        wasm_bindgen_futures::spawn_local(async move {
                            match tauri_api::create_temp_output("scan_insert").await {
                                Ok(out) => {
                                    match tauri_api::scan_insert_page(&path, after, &out).await {
                                        Ok(count) => on_apply_edit.run(AppliedEdit {
                                            tab_id: src_tab_id,
                                            source_path: path,
                                            new_path: out,
                                            label: i18n.tf(
                                                "studio.status.scan_inserted",
                                                "Scanned and inserted {count} page(s) after page {page}",
                                                &[
                                                    ("count", &count.to_string()),
                                                    ("page", &after.to_string()),
                                                ],
                                            ),
                                        }),
                                        Err(err) => {
                                            on_status.run(tauri_api::format_scan_error(&i18n, &err))
                                        }
                                    }
                                }
                                Err(err) => on_status.run((StatusKind::Err, err)),
                            }
                            set_busy.try_set(false);
                        });
                    }
                    StudioToolId::InsertImage => {
                        let (page_w, page_h) = active_page_dims_pt();
                        wasm_bindgen_futures::spawn_local(async move {
                            let Some(img_path) = tauri_api::pick_single_image().await else {
                                return;
                            };
                            let (preview_url, rect, aspect) =
                                match tauri_api::read_image_preview(&img_path).await {
                                    Ok(dto) => {
                                        let aspect =
                                            dto.width.max(1) as f32 / dto.height.max(1) as f32;
                                        let rect = fit_aspect_rect(
                                            page_w,
                                            page_h,
                                            aspect,
                                            (page_w * 0.36).clamp(80.0, 260.0),
                                            0.72,
                                            (page_h * 0.30).clamp(60.0, 240.0),
                                            0.72,
                                            0.04,
                                            0.03,
                                            (0.5, 0.5),
                                        );
                                        (Some(dto.data_url), rect, Some(aspect))
                                    }
                                    Err(_) => (
                                        None,
                                        NormalizedRect {
                                            x: 0.25,
                                            y: 0.25,
                                            width: 0.35,
                                            height: 0.25,
                                        },
                                        None,
                                    ),
                                };
                            set_pending_insert_image.try_set(Some(img_path));
                            set_pending_insert_image_preview.try_set(preview_url);
                            set_pending_insert_image_aspect.try_set(aspect);
                            set_overlay_rect.try_set(rect);
                            set_quick_mode.try_set(QuickMode::InsertImage);
                        });
                    }
                    StudioToolId::Compare => {
                        let path = current.meta.file_path.clone();
                        let page = current_source_page.get_untracked();
                        wasm_bindgen_futures::spawn_local(async move {
                            let Some(other) = tauri_api::pick_open_pdf().await else {
                                return;
                            };
                            set_busy.try_set(true);
                            set_compare_other_path.try_set(Some(other.clone()));
                            let all_diff =
                                tauri_api::compare_pdfs_all_pages(&path, &other).await.ok();
                            match tauri_api::compare_pdfs(&path, &other, page).await {
                                Ok(rep) => {
                                    let msg = i18n.tf(
                                        "studio.status.compared",
                                        "Compared page {page}: {pct}% visual change.",
                                        &[
                                            ("page", &rep.page_number.to_string()),
                                            ("pct", &format!("{:.2}", rep.diff_pixel_percent)),
                                        ],
                                    );
                                    set_compare_all_report.try_set(all_diff);
                                    set_compare_report.try_set(Some(rep));
                                    on_status.run((StatusKind::Ok, msg));
                                }
                                Err(err) => on_status.run((StatusKind::Err, err)),
                            }
                            set_busy.try_set(false);
                        });
                    }
                    StudioToolId::Sanitize => {
                        let src_tab_id = current.id.clone();
                        let path = current.meta.file_path.clone();
                        set_busy.set(true);
                        wasm_bindgen_futures::spawn_local(async move {
                            match tauri_api::create_temp_output("sanitize").await {
                                Ok(out) => match tauri_api::sanitize_pdf_deep(&path, &out).await {
                                    Ok(rep) => on_apply_edit.run(AppliedEdit {
                                        tab_id: src_tab_id,
                                        source_path: path,
                                        new_path: out,
                                        label: i18n.tf(
                                            "studio.status.sanitized_deep",
                                            "Deep sanitized PDF ({count} hidden item(s) removed)",
                                            &[("count", &rep.total_removed.to_string())],
                                        ),
                                    }),
                                    Err(err) => on_status.run((StatusKind::Err, err)),
                                },
                                Err(err) => on_status.run((StatusKind::Err, err)),
                            }
                            set_busy.try_set(false);
                        });
                    }
                    StudioToolId::Text => {
                        let path = current.meta.file_path.clone();
                        set_busy.set(true);
                        wasm_bindgen_futures::spawn_local(async move {
                            match tauri_api::extract_text(&path, None).await {
                                Ok(text) => {
                                    let len = text.len();
                                    set_extracted_text.try_set(Some(text));
                                    set_right_tab.try_set(Some(RightDrawerTab::Text));
                                    on_status.run((
                                        StatusKind::Ok,
                                        i18n.tf(
                                            "studio.status.extracted_chars",
                                            "Extracted {count} characters.",
                                            &[("count", &len.to_string())],
                                        ),
                                    ));
                                }
                                Err(err) => on_status.run((StatusKind::Err, err)),
                            }
                            set_busy.try_set(false);
                        });
                    }
                    StudioToolId::Forms => set_right_tab.set(Some(RightDrawerTab::Forms)),
                    StudioToolId::Bookmarks => set_right_tab.set(Some(RightDrawerTab::Bookmarks)),
                    StudioToolId::Preflight => set_right_tab.set(Some(RightDrawerTab::Preflight)),
                    StudioToolId::Summary => set_right_tab.set(Some(RightDrawerTab::Summary)),
                    _ => {}
                }
            }
        }
    });

    // The first tab mounts with its remembered page index already in `active_index`; scroll it
    // into view once the page stages exist in the DOM.
    Effect::new(move |_| {
        if initial_page_index > 0 {
            scroll_to_page_after_layout(initial_page_index);
        }
    });

    // Remember the page each document was last viewed on, keyed by its original file path.
    // The first run after the active tab or its working file changes is skipped, so a tab
    // switch can never store the previous tab's page under the new tab before its restored
    // index lands (the stored value is already correct in that case).
    let remembered_page_ctx = StoredValue::new(String::new());
    Effect::new(move |_| {
        let index = active_index.get();
        let page_len = pages.with(Vec::len);
        let (tab_id, working_path) = tab.with(|t| (t.id.clone(), t.meta.file_path.clone()));
        let ctx = format!("{tab_id}\u{1f}{working_path}");
        if !remembered_page_ctx.with_value(|last| *last == ctx) {
            remembered_page_ctx.set_value(ctx);
            return;
        }
        if page_len > 0 && index < page_len && home_prefs.get_untracked().remember_last_page {
            remember_page_index(&tab.with_untracked(|t| t.original_path.clone()), index);
        }
    });

    Effect::new(move |_| ink.set_edit_running(busy.get()));
    on_cleanup(move || ink.set_edit_running(false));

    // Ink preview: repaint after the page elements have their new size.
    let ink_repaint_queued = StoredValue::new(false);
    Effect::new(move |_| {
        ink.track();
        pages.track();
        rendered_pages.track();
        zoom.track();
        dpr.track();
        tab.track();
        presentation_mode.track();
        if ink_repaint_queued.get_value() {
            return;
        }
        ink_repaint_queued.set_value(true);
        request_animation_frame(move || {
            if ink_repaint_queued.try_set_value(false).is_some() {
                return;
            }
            let slots: Vec<PageSlot> = tab.with_untracked(|t| {
                pages.with_untracked(|list| {
                    list.iter()
                        .enumerate()
                        .map(|(idx, item)| {
                            let size = page_display_size(&t.meta.pages, item);
                            (idx, item.source_page, size)
                        })
                        .collect()
                })
            });
            ink.repaint(&tab.with_untracked(|t| t.id.clone()), &slots);
        });
    });

    // Leaving Freehand Draw, for whatever reason, writes the strokes instead of dropping them.
    Effect::new(move |was_drawing: Option<bool>| {
        let drawing = quick_mode.get() == QuickMode::Draw;
        if was_drawing == Some(true) && !drawing {
            on_commit_ink.run(());
        }
        drawing
    });
    on_cleanup(move || on_commit_ink.run(()));
    Effect::new(move |_| {
        if print_modal_open.get() || organize_grid_open.get() {
            on_commit_ink.run(());
        }
    });
    // Other tools work on the file, so write the strokes as soon as the user turns to them.
    let ink_pointer_handle =
        window_event_listener(leptos::ev::pointerdown, move |e: web_sys::PointerEvent| {
            let stays = e
                .target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                .and_then(|el| {
                    el.closest(".viewer-scroll, [data-keeps-ink]")
                        .ok()
                        .flatten()
                })
                .is_some();
            if quick_mode.get_untracked() == QuickMode::Draw && !stays {
                on_commit_ink.run(());
            }
        });
    on_cleanup(move || ink_pointer_handle.remove());

    // The eraser needs the strokes that are stored in the PDF.
    Effect::new(move |_| {
        let path = tab.with(|t| t.meta.file_path.clone());
        if quick_mode.get() != QuickMode::Draw {
            return;
        }
        wasm_bindgen_futures::spawn_local(async move {
            let list = tauri_api::list_ink_strokes(&path).await.unwrap_or_default();
            if tab.try_with_untracked(|t| t.meta.file_path == path) == Some(true) {
                ink.set_stored(path, list);
            }
        });
    });

    // Render only a window of pages around the active page, center-out, and
    // evict images that fall outside the keep radius. Re-runs when the file,
    // page list, zoom, or active page changes, so scrolling reprioritizes
    // immediately instead of queueing behind every page of a large file
    // (issue #53: blank pages and unbounded WebView memory on big PDFs).
    Effect::new(move |_| {
        let (tab_id, path) = tab.with(|t| (t.id.clone(), t.meta.file_path.clone()));
        let page_nums: Vec<u32> = pages.with(|list| list.iter().map(|p| p.source_page).collect());
        let scale = (zoom.get() * dpr.get()).clamp(0.15, 6.0);
        // Tracked on purpose: scrolling to another page must reprioritize.
        let anchor_idx = active_index.get();
        let my_gen = render_gen.get_value().wrapping_add(1);
        render_gen.set_value(my_gen);

        let mut unique_pages: Vec<u32> = Vec::with_capacity(page_nums.len());
        for p in &page_nums {
            if !unique_pages.contains(p) {
                unique_pages.push(*p);
            }
        }
        if unique_pages.is_empty() {
            set_loading_page.set(false);
            return;
        }
        let anchor_src = page_nums
            .get(anchor_idx)
            .copied()
            .unwrap_or(unique_pages[0]);
        let anchor_pos = unique_pages
            .iter()
            .position(|&p| p == anchor_src)
            .unwrap_or(0);

        // A path or zoom change makes every retained image stale (wrong
        // content or wrong scale): force the window to re-render and drop
        // everything outside it instead of keeping stale pages around.
        let context = (path.clone(), scale.to_bits());
        let context_changed = last_render_context.get_value() != context;
        last_render_context.set_value(context);
        let keep_radius = if context_changed {
            RENDER_WINDOW_RADIUS
        } else {
            RENDER_KEEP_RADIUS
        };
        set_rendered_pages.update(|map| {
            map.retain(|&page, _| keep_rendered_page(&unique_pages, anchor_pos, keep_radius, page));
            evict_excess_retained_pages(
                map,
                &unique_pages,
                anchor_pos,
                anchor_src,
                MAX_RETAINED_RENDER_PIXELS,
            );
        });

        let order: Vec<u32> = render_window_order(&unique_pages, anchor_pos, RENDER_WINDOW_RADIUS)
            .into_iter()
            .filter(|pnum| {
                context_changed || rendered_pages.with_untracked(|m| !m.contains_key(pnum))
            })
            .collect();
        set_loading_page.set(order.first() == Some(&anchor_src));

        wasm_bindgen_futures::spawn_local(async move {
            let mut last_page_pixels: u64 = 0;
            for pnum in order {
                if render_gen.try_get_value() != Some(my_gen) {
                    return;
                }
                // At high HiDPI zoom, stop preloading farther pages once another
                // page would exceed the retained pixel budget (center-out order
                // guarantees closer pages are already cached).
                if pnum != anchor_src && last_page_pixels > 0 {
                    let cur_pixels = rendered_pages
                        .try_with_untracked(retained_pixels_total)
                        .unwrap_or(0);
                    if cur_pixels.saturating_add(last_page_pixels) > MAX_RETAINED_RENDER_PIXELS {
                        break;
                    }
                }
                match tauri_api::render_page(&path, pnum, scale).await {
                    Ok(res) => {
                        if render_gen.try_get_value() != Some(my_gen) {
                            return;
                        }
                        last_page_pixels = u64::from(res.width) * u64::from(res.height);
                        let (settled_tab, settled_path) = (tab_id.clone(), path.clone());
                        // By then the browser has decoded the new image, so ink does not flicker.
                        set_timeout(
                            move || ink.page_rendered(&settled_tab, &settled_path, pnum),
                            std::time::Duration::from_millis(150),
                        );
                        set_rendered_pages.try_update(|map| {
                            map.insert(pnum, res);
                            evict_excess_retained_pages(
                                map,
                                &unique_pages,
                                anchor_pos,
                                anchor_src,
                                MAX_RETAINED_RENDER_PIXELS,
                            );
                        });
                        if pnum == anchor_src {
                            set_loading_page.try_set(false);
                        }
                    }
                    Err(err) => {
                        if pnum == anchor_src && render_gen.try_get_value() == Some(my_gen) {
                            set_loading_page.try_set(false);
                            on_status.run((
                                StatusKind::Err,
                                i18n.tf(
                                    "studio.status.render_failed",
                                    "Render failed: {err}",
                                    &[("err", &err)],
                                ),
                            ));
                        }
                    }
                }
            }
            if render_gen.try_get_value() == Some(my_gen) {
                set_loading_page.try_set(false);
            }
        });
    });

    // Always inspect page text & image objects on load so text is immediately mouse-selectable
    // in Select mode AND ready for instant click-to-edit in Edit PDF Content mode.
    Effect::new(move |_| {
        let mode = quick_mode.get();
        let path = tab.with(|t| t.meta.file_path.clone());
        let page_num = current_source_page.get();
        let my_gen = inspect_gen.get_value().wrapping_add(1);
        inspect_gen.set_value(my_gen);
        set_selected_text_block.set(None);
        set_selected_image_block.set(None);
        set_selection_popover.set(None);
        set_selected_object.set(None);
        set_object_drag.set(None);

        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::inspect_page_elements(&path, page_num).await {
                Ok(res) => {
                    if inspect_gen.try_get_value() != Some(my_gen) {
                        return;
                    }
                    set_editable_content.try_set(Some(res));
                }
                Err(err) => {
                    if inspect_gen.try_get_value() == Some(my_gen) && mode == QuickMode::EditContent
                    {
                        on_status.run((
                            StatusKind::Err,
                            i18n.tf(
                                "studio.status.inspect_failed",
                                "Could not inspect page content: {err}",
                                &[("err", &err)],
                            ),
                        ));
                    }
                }
            }
        });
    });

    // Lazy-load thumbnails when Thumbnail drawer or Organize Grid opens
    Effect::new(move |_| {
        let rtab = right_tab.get();
        let grid_open = organize_grid_open.get();
        let (path, page_count) = tab.with(|t| (t.meta.file_path.clone(), t.meta.page_count));
        if rtab != Some(RightDrawerTab::Thumbnails) && !grid_open {
            return;
        }
        let my_gen = thumb_gen.get_value().wrapping_add(1);
        thumb_gen.set_value(my_gen);
        let cap = page_count.min(40);

        wasm_bindgen_futures::spawn_local(async move {
            for p in 1..=cap {
                if thumb_gen.try_get_value() != Some(my_gen) {
                    return;
                }
                if thumbnails
                    .try_with_untracked(|m| m.contains_key(&p))
                    .unwrap_or(true)
                {
                    continue;
                }
                if let Ok(t) =
                    tauri_api::render_page(&path, p, (0.34 * viewer_dpr()).clamp(0.34, 1.0)).await
                {
                    if thumb_gen.try_get_value() != Some(my_gen) {
                        return;
                    }
                    set_thumbnails.try_update(|m| {
                        m.insert(p, t.data_url);
                    });
                }
            }
        });
    });

    // Auto-load right drawer inspector data (Bookmarks, Forms, Preflight, Summary)
    Effect::new(move |_| {
        let rtab = right_tab.get();
        let path = tab.with(|t| t.meta.file_path.clone());
        match rtab {
            Some(RightDrawerTab::Bookmarks) if bookmarks.with_untracked(Option::is_none) => {
                wasm_bindgen_futures::spawn_local(async move {
                    match tauri_api::list_bookmarks(&path).await {
                        Ok(list) => {
                            set_bookmarks.try_set(Some(list));
                        }
                        Err(err) => on_status.run((StatusKind::Err, err)),
                    }
                });
            }
            Some(RightDrawerTab::Forms) if form_fields.with_untracked(Option::is_none) => {
                wasm_bindgen_futures::spawn_local(async move {
                    match tauri_api::list_form_fields(&path).await {
                        Ok(fields) => {
                            let mut init = HashMap::new();
                            for f in &fields {
                                init.insert(f.name.clone(), f.value.clone());
                            }
                            set_form_draft.try_set(init);
                            set_form_fields.try_set(Some(fields));
                        }
                        Err(err) => on_status.run((StatusKind::Err, err)),
                    }
                });
            }
            Some(RightDrawerTab::Signatures) if signatures_info.with_untracked(Option::is_none) => {
                load_signatures();
            }
            Some(RightDrawerTab::Preflight) if preflight.with_untracked(Option::is_none) => {
                let profile = preflight_profile.get_untracked();
                wasm_bindgen_futures::spawn_local(async move {
                    match tauri_api::preflight_audit_with_profile(&path, &profile).await {
                        Ok(rep) => {
                            set_preflight.try_set(Some(rep));
                        }
                        Err(err) => on_status.run((StatusKind::Err, err)),
                    }
                });
            }
            Some(RightDrawerTab::Summary) if summary.with_untracked(Option::is_none) => {
                wasm_bindgen_futures::spawn_local(async move {
                    match tauri_api::summarize_pdf(&path, 5).await {
                        Ok(sum) => {
                            set_summary.try_set(Some(sum));
                        }
                        Err(err) => on_status.run((StatusKind::Err, err)),
                    }
                });
            }
            _ => {}
        }
    });

    // Show `img_path` as a box on the page that can be moved and resized before applying.
    let place_image = move |img_path: String, center: (f32, f32)| {
        let (page_w, page_h) = active_page_dims_pt();
        wasm_bindgen_futures::spawn_local(async move {
            let (preview_url, rect, aspect) = match tauri_api::read_image_preview(&img_path).await {
                Ok(dto) => {
                    let aspect = dto.width.max(1) as f32 / dto.height.max(1) as f32;
                    let rect = fit_aspect_rect(
                        page_w,
                        page_h,
                        aspect,
                        (page_w * 0.36).clamp(80.0, 260.0),
                        0.72,
                        (page_h * 0.30).clamp(60.0, 240.0),
                        0.72,
                        0.04,
                        0.03,
                        center,
                    );
                    (Some(dto.data_url), rect, Some(aspect))
                }
                Err(_) => (
                    None,
                    NormalizedRect {
                        x: 0.25,
                        y: 0.25,
                        width: 0.35,
                        height: 0.25,
                    },
                    None,
                ),
            };
            set_pending_insert_image.try_set(Some(img_path));
            set_pending_insert_image_preview.try_set(preview_url);
            set_pending_insert_image_aspect.try_set(aspect);
            set_overlay_rect.try_set(rect);
            set_quick_mode.try_set(QuickMode::InsertImage);
        });
    };

    let handle_start_insert_image = move |_| {
        wasm_bindgen_futures::spawn_local(async move {
            if let Some(img_path) = tauri_api::pick_single_image().await {
                image_return_mode.set_value(QuickMode::Select);
                place_image(img_path, (0.5, 0.5));
            }
        });
    };

    let paste_image = move || {
        let covered = cert_modal_open.get_untracked()
            || sig_modal_open.get_untracked()
            || print_modal_open.get_untracked()
            || organize_grid_open.get_untracked();
        if covered || busy.get_untracked() {
            return;
        }
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::clipboard_image().await {
                Ok(Some(img_path)) => {
                    let mode = quick_mode.get_untracked();
                    if mode != QuickMode::InsertImage {
                        image_return_mode.set_value(if mode == QuickMode::EditContent {
                            QuickMode::EditContent
                        } else {
                            QuickMode::Select
                        });
                    }
                    set_selected_text_block.set(None);
                    set_selected_image_block.set(None);
                    set_selected_object.set(None);
                    set_object_drag.set(None);
                    place_image(img_path, visible_page_center());
                }
                Ok(None) => on_status.run((
                    StatusKind::Idle,
                    i18n.t(
                        "studio.status.no_clipboard_image",
                        "The clipboard has no image.",
                    ),
                )),
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
        });
    };

    let capture_zoom_anchor_at = move |pointer: Option<(f64, f64)>| -> Option<ZoomAnchor> {
        if organize_grid_open.get_untracked() {
            return None;
        }
        let v = viewer_ref.get_untracked()?;
        let vr = v.get_bounding_client_rect();
        if vr.width() <= 0.0 || vr.height() <= 0.0 {
            return None;
        }
        let (ax, ay) =
            resolve_zoom_anchor_client(vr.left(), vr.top(), vr.width(), vr.height(), pointer);
        let page_idx = if presentation_mode.get_untracked() {
            active_index.get_untracked()
        } else {
            find_anchor_page(pages.with_untracked(Vec::len), ay, |i| {
                active_stage_el(i).map(|el| {
                    let r = el.get_bounding_client_rect();
                    (r.top(), r.bottom())
                })
            })?
        };
        let r = active_stage_el(page_idx)?.get_bounding_client_rect();
        let (frac_x, extra_dx) = capture_axis_anchor(ax, r.left(), r.width());
        let (frac_y, extra_dy) = capture_axis_anchor(ay, r.top(), r.height());
        Some(ZoomAnchor {
            tab_id: tab.with_untracked(|t| t.id.clone()),
            page_idx,
            frac_x,
            frac_y,
            extra_dx,
            extra_dy,
            anchor_client_x: ax,
            anchor_client_y: ay,
        })
    };

    let schedule_zoom_anchor_restore = move || {
        if zoom_anchor_raf_id.get_value().is_some() {
            return;
        }
        let Some(win) = web_sys::window() else {
            return;
        };
        // Wait one rAF so Leptos flushes reactive page-stage dimensions before reading rects.
        let cb = wasm_bindgen::closure::Closure::once_into_js(move || {
            let _ = zoom_anchor_raf_id.try_set_value(None);
            let mut taken = None;
            let _ = pending_zoom_anchor.try_update_value(|slot| {
                taken = slot.take();
            });
            let Some(anchor) = taken else {
                return;
            };
            if tab.try_with_untracked(|t| t.id == anchor.tab_id) != Some(true) {
                return;
            }
            let Some(v) = viewer_ref.try_get_untracked().flatten() else {
                return;
            };
            let Some(stage) = active_stage_el(anchor.page_idx) else {
                return;
            };
            let nr = stage.get_bounding_client_rect();
            let _ = programmatic_scroll_until.try_set_value(js_sys::Date::now() + 250.0);
            let next_top = compute_anchored_scroll_target(
                v.scroll_top() as f64,
                nr.top(),
                nr.height(),
                anchor.frac_y,
                anchor.extra_dy,
                anchor.anchor_client_y,
            );
            let next_left = compute_anchored_scroll_target(
                v.scroll_left() as f64,
                nr.left(),
                nr.width(),
                anchor.frac_x,
                anchor.extra_dx,
                anchor.anchor_client_x,
            );
            v.set_scroll_top(next_top);
            v.set_scroll_left(next_left);
        });
        if let Ok(id) = win.request_animation_frame(cb.as_ref().unchecked_ref()) {
            zoom_anchor_raf_id.set_value(Some(id));
        }
    };

    let apply_anchored_zoom = move |target: f32, anchor: Option<(f64, f64)>, debounced: bool| {
        let clamped = target.clamp(0.3, 4.0);
        let prev_vis = visual_zoom.get_untracked();
        if (clamped - prev_vis).abs() < 1e-4 {
            if !debounced && (clamped - zoom.get_untracked()).abs() >= 1e-4 {
                if let Some(old_id) = zoom_debounce_id.get_value() {
                    zoom_debounce_id.set_value(None);
                    if let Some(win) = web_sys::window() {
                        win.clear_timeout_with_handle(old_id);
                    }
                }
                set_zoom.set(clamped);
            }
            return;
        }
        // Keep the first un-restored anchor across same-frame ticks so intermediate layouts are not sampled.
        if pending_zoom_anchor.get_value().is_none() {
            pending_zoom_anchor.set_value(capture_zoom_anchor_at(anchor));
        }
        // Suppress shrink-induced scroll events before mutating visual_zoom so active_index does not drift.
        programmatic_scroll_until.set_value(js_sys::Date::now() + 250.0);
        set_visual_zoom.set(clamped);
        if debounced {
            if let Some(win) = web_sys::window() {
                if let Some(old_id) = zoom_debounce_id.get_value() {
                    win.clear_timeout_with_handle(old_id);
                }
                let cb = wasm_bindgen::closure::Closure::once_into_js(move || {
                    let _ = zoom_debounce_id.try_set_value(None);
                    set_zoom.try_set(clamped);
                });
                if let Ok(id) = win.set_timeout_with_callback_and_timeout_and_arguments_0(
                    cb.as_ref().unchecked_ref(),
                    130,
                ) {
                    zoom_debounce_id.set_value(Some(id));
                }
            }
        } else {
            if let Some(old_id) = zoom_debounce_id.get_value() {
                zoom_debounce_id.set_value(None);
                if let Some(win) = web_sys::window() {
                    win.clear_timeout_with_handle(old_id);
                }
            }
            set_zoom.set(clamped);
        }
        if pending_zoom_anchor.get_value().is_some() {
            schedule_zoom_anchor_restore();
        }
    };

    // Keyboard shortcuts scoped to DocumentStudio (cleaned up cleanly on unmount)
    let key_handle =
        window_event_listener(leptos::ev::keydown, move |e: web_sys::KeyboardEvent| {
            let tag = e
                .target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                .map(|el| el.tag_name())
                .unwrap_or_default();
            let typing = tag == "INPUT" || tag == "TEXTAREA" || tag == "SELECT";
            let ctrl = e.ctrl_key() || e.meta_key();
            let key = e.key();

            // Text fields paste their own text.
            if ctrl && !e.shift_key() && key.eq_ignore_ascii_case("v") && !typing {
                e.prevent_default();
                paste_image();
                return;
            }

            if ctrl && key.eq_ignore_ascii_case("f") {
                e.prevent_default();
                if let Some(el) = search_input_ref.get_untracked() {
                    let _ = el.focus();
                }
                return;
            }
            if ctrl && e.shift_key() && (key == "=" || key == "+") {
                e.prevent_default();
                rotate_page(active_index.get_untracked());
                return;
            }
            if ctrl && e.shift_key() && (key == "-" || key == "_") {
                e.prevent_default();
                let idx = active_index.get_untracked();
                set_pages.update(|list| {
                    if let Some(p) = list.get_mut(idx) {
                        p.rotate_delta = (p.rotate_delta + 270) % 360;
                    }
                });
                set_dirty_order.set(true);
                return;
            }
            if ctrl && (key == "=" || key == "+") {
                e.prevent_default();
                let step = (home_prefs.get_untracked().zoom_step_pct.clamp(5, 25) as f32) / 100.0;
                let snapped = (visual_zoom.get_untracked() / step).round() * step;
                apply_anchored_zoom(snapped + step, None, false);
                return;
            }
            if ctrl && key == "-" {
                e.prevent_default();
                let step = (home_prefs.get_untracked().zoom_step_pct.clamp(5, 25) as f32) / 100.0;
                let snapped = (visual_zoom.get_untracked() / step).round() * step;
                apply_anchored_zoom(snapped - step, None, false);
                return;
            }
            if key == "F11" || (ctrl && key.eq_ignore_ascii_case("l")) {
                e.prevent_default();
                let next_pres = !presentation_mode.get_untracked();
                set_presentation_mode.set(next_pres);
                if next_pres {
                    set_left_open.set(false);
                    set_right_tab.set(None);
                } else {
                    set_left_open.set(true);
                }
                wasm_bindgen_futures::spawn_local(async {
                    let _ = tauri_api::toggle_fullscreen().await;
                });
                return;
            }
            if ctrl && key.eq_ignore_ascii_case("p") {
                e.prevent_default();
                open_print_modal();
                return;
            }
            if ctrl && key.eq_ignore_ascii_case("d") {
                e.prevent_default();
                set_right_tab.update(|t| {
                    *t = if *t == Some(RightDrawerTab::Metadata) {
                        None
                    } else {
                        Some(RightDrawerTab::Metadata)
                    };
                });
                return;
            }
            if ctrl && e.shift_key() && key.eq_ignore_ascii_case("n") {
                e.prevent_default();
                if let Some(el) = page_jump_ref.get_untracked() {
                    let _ = el.focus();
                    el.select();
                }
                return;
            }
            if ctrl && e.shift_key() && key.eq_ignore_ascii_case("r") {
                e.prevent_default();
                rotate_page(active_index.get_untracked());
                return;
            }
            if key == "F4" {
                e.prevent_default();
                set_left_open.update(|o| *o = !*o);
                return;
            }
            if key == "F8" {
                e.prevent_default();
                set_right_tab.update(|t| {
                    *t = if t.is_some() {
                        None
                    } else {
                        Some(RightDrawerTab::Thumbnails)
                    };
                });
                return;
            }
            if ctrl && key == "1" {
                e.prevent_default();
                apply_anchored_zoom(1.0, None, false);
                return;
            }
            if ctrl && key == "2" {
                e.prevent_default();
                // Dynamic Fit Width using CSS stage dimensions (1:1 PDF points at zoom 1.0)
                let fit_w = viewer_ref
                    .get_untracked()
                    .map(|el| {
                        let vw = (el.client_width() as f32 - 56.0).max(240.0);
                        let (pw, _) = active_page_dims_pt();
                        (vw / pw).clamp(0.4, 3.0)
                    })
                    .unwrap_or(1.35);
                apply_anchored_zoom(fit_w, None, false);
                return;
            }
            if ctrl && key == "0" {
                e.prevent_default();
                // Dynamic Fit Page using displayed (rotation-aware) PDF point dimensions
                let fit_p = viewer_ref
                    .get_untracked()
                    .map(|el| {
                        let vw = (el.client_width() as f32 - 56.0).max(240.0);
                        let vh = (el.client_height() as f32 - 48.0).max(240.0);
                        let (pw, ph) = active_page_dims_pt();
                        (vw / pw).min(vh / ph).clamp(0.4, 3.0)
                    })
                    .unwrap_or(1.15);
                apply_anchored_zoom(fit_p, None, false);
                return;
            }
            if key == "Escape" {
                // An open page context menu closes before anything else.
                if thumb_menu.get_untracked().is_some() {
                    thumb_menu.set(None);
                    return;
                }
                if grid_menu_open.get_untracked() {
                    grid_menu_cancel.update(|n| *n = n.wrapping_add(1));
                    return;
                }
                // A moving page drag is cancelled before anything closes.
                if thumb_drag.is_active() {
                    thumb_drag.cancel();
                    return;
                }
                if grid_drag_active.get_untracked() {
                    grid_drag_cancel.update(|n| *n = n.wrapping_add(1));
                    return;
                }
                if insert_dialog_open.get_untracked() {
                    if !insert_dialog_busy.get_untracked() {
                        set_insert_dialog_open.set(false);
                    }
                    return;
                }
                // The certificate dialog closes itself and keeps the placed box.
                if cert_modal_open.get_untracked() {
                    return;
                }
                if presentation_mode.get_untracked() {
                    set_presentation_mode.set(false);
                    set_left_open.set(true);
                    wasm_bindgen_futures::spawn_local(async {
                        let _ = tauri_api::toggle_fullscreen().await;
                    });
                    return;
                }
                if print_modal_open.get_untracked() {
                    set_print_modal_open.set(false);
                    return;
                }
                // Esc first closes the text-selection highlight palette and drops the selection.
                if selection_popover.get_untracked().is_some() {
                    dismiss_text_selection();
                    return;
                }
                set_quick_mode.set(QuickMode::Select);
                set_selected_text_block.set(None);
                set_selected_image_block.set(None);
                set_selected_object.set(None);
                set_object_drag.set(None);
                set_pending_sig.set(None);
                set_pending_sig_aspect.set(None);
                set_pending_insert_image.set(None);
                set_pending_insert_image_preview.set(None);
                set_pending_insert_image_aspect.set(None);
                set_compare_report.set(None);
                set_compare_other_path.set(None);
                set_compare_all_report.set(None);
                set_organize_grid_open.set(false);
                return;
            }
            if typing || ctrl {
                return;
            }

            let page_len = pages.with_untracked(Vec::len);
            let go_next_page = || {
                let cur = active_index.get_untracked();
                if cur + 1 < page_len {
                    scroll_to_page(cur + 1);
                }
            };
            let go_prev_page = || {
                let cur = active_index.get_untracked();
                if cur > 0 {
                    scroll_to_page(cur - 1);
                }
            };

            match key.as_str() {
                "Home" => {
                    e.prevent_default();
                    scroll_to_page(0);
                }
                "End" => {
                    e.prevent_default();
                    scroll_to_page(page_len.saturating_sub(1));
                }
                "PageDown" | "ArrowRight" | "n" | "N" | "j" | "J" => {
                    e.prevent_default();
                    go_next_page();
                }
                "PageUp" | "ArrowLeft" | "p" | "P" | "k" | "K" => {
                    e.prevent_default();
                    go_prev_page();
                }
                "ArrowDown" | "Enter" => {
                    e.prevent_default();
                    if let Some(el) = viewer_ref.get_untracked() {
                        let remaining = el.scroll_height() - (el.scroll_top() + el.client_height());
                        if remaining > 6 {
                            el.set_scroll_top(el.scroll_top() + 90);
                        } else {
                            go_next_page();
                        }
                    } else {
                        go_next_page();
                    }
                }
                "ArrowUp" => {
                    e.prevent_default();
                    if let Some(el) = viewer_ref.get_untracked() {
                        if el.scroll_top() > 6 {
                            el.set_scroll_top((el.scroll_top() - 90).max(0));
                        } else {
                            go_prev_page();
                        }
                    } else {
                        go_prev_page();
                    }
                }
                " " => {
                    e.prevent_default();
                    if e.shift_key() {
                        if let Some(el) = viewer_ref.get_untracked() {
                            if el.scroll_top() > 6 {
                                let step = (el.client_height() as f32 * 0.8) as i32;
                                el.set_scroll_top((el.scroll_top() - step).max(0));
                            } else {
                                go_prev_page();
                            }
                        } else {
                            go_prev_page();
                        }
                    } else if let Some(el) = viewer_ref.get_untracked() {
                        let remaining = el.scroll_height() - (el.scroll_top() + el.client_height());
                        if remaining > 6 {
                            let step = (el.client_height() as f32 * 0.8) as i32;
                            el.set_scroll_top(el.scroll_top() + step);
                        } else {
                            go_next_page();
                        }
                    } else {
                        go_next_page();
                    }
                }
                "v" | "V" => set_quick_mode.set(QuickMode::Select),
                "h" | "H" => set_quick_mode.set(QuickMode::Hand),
                "e" | "E" => activate_mode(QuickMode::EditContent),
                "s" | "S" => activate_mode(QuickMode::Comment),
                // U highlights the selected words when there is a text selection; otherwise
                // it arms the region highlight box.
                "u" | "U" => {
                    if quick_mode.get_untracked() == QuickMode::Select
                        && selection_popover.with_untracked(Option::is_some)
                    {
                        apply_text_highlight(marker_hex.get_untracked());
                    } else {
                        activate_mode(QuickMode::Highlight);
                    }
                }
                "d" | "D" => activate_mode(QuickMode::Draw),
                "t" | "T" => activate_mode(QuickMode::Text),
                _ => {}
            }
        });
    on_cleanup(move || key_handle.remove());

    // Release of any mouse button re-reads the text selection so the floating marker palette
    // appears after selecting text and disappears once the selection is gone.
    let selection_mouseup_handle =
        window_event_listener(leptos::ev::mouseup, move |e: web_sys::MouseEvent| {
            // Releases on the palette itself (pressing a swatch) leave the selection alone.
            let on_palette = e
                .target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                .and_then(|el| el.closest(".text-highlight-popover").ok().flatten())
                .is_some();
            if !on_palette {
                refresh_text_selection();
            }
        });
    on_cleanup(move || selection_mouseup_handle.remove());

    let dpr_handle = window_event_listener(leptos::ev::resize, move |_| {
        let next = viewer_dpr();
        if (dpr.get_untracked() - next).abs() > 1e-3 {
            set_dpr.set(next);
        }
    });
    on_cleanup(move || dpr_handle.remove());

    // Keep visual_zoom synced whenever crisp zoom is changed externally (e.g. tab/prefs restore).
    Effect::new(move |_| {
        set_visual_zoom.set(zoom.get());
    });

    // Windows Precision Touchpad / macOS Trackpad pinch-to-zoom + exact ±10% Ctrl+MouseWheel
    // AND smooth slide-deck wheel navigation when scrolling past the edge of a page (PowerPoint PDFs).
    if let Some(win) = web_sys::window() {
        let wheel_cb = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::WheelEvent)>::new(
            move |e: web_sys::WheelEvent| {
                let dy = e.delta_y() as f32;
                if e.ctrl_key() || e.meta_key() {
                    e.prevent_default();
                    let cur = visual_zoom.get_untracked();
                    // Discrete mouse wheel notches (deltaMode != 0 or |deltaY| >= 48) step by exact ±10%.
                    // Fine continuous deltas from precision touchpad pinch zoom smoothly.
                    let is_discrete_wheel = e.delta_mode() != 0 || dy.abs() >= 48.0;
                    let next = if is_discrete_wheel {
                        let step =
                            (home_prefs.get_untracked().zoom_step_pct.clamp(5, 25) as f32) / 100.0;
                        let snapped = (cur / step).round() * step;
                        if dy < 0.0 {
                            snapped + step
                        } else if dy > 0.0 {
                            snapped - step
                        } else {
                            cur
                        }
                    } else {
                        let factor = (-dy * 0.0045).exp();
                        cur * factor
                    };
                    apply_anchored_zoom(
                        next,
                        Some((e.client_x() as f64, e.client_y() as f64)),
                        true,
                    );
                    return;
                }
                // Non-Ctrl scroll: only flip slides at page edges in Presentation Mode;
                // normal reading uses continuous vertical scrolling across all pages.
                if !presentation_mode.get_untracked()
                    || dy.abs() < 12.0
                    || organize_grid_open.get_untracked()
                {
                    return;
                }
                if let Some(el) = viewer_ref.get_untracked() {
                    let at_top = el.scroll_top() <= 2;
                    let at_bottom = el.scroll_top() + el.client_height() >= el.scroll_height() - 2;
                    let now = js_sys::Date::now();
                    if now - last_wheel_flip_ms.get_value() < 240.0 {
                        return;
                    }
                    let page_len = pages.with_untracked(Vec::len);
                    let cur = active_index.get_untracked();
                    if dy > 0.0 && at_bottom && cur + 1 < page_len {
                        last_wheel_flip_ms.set_value(now);
                        set_active_index.set(cur + 1);
                        el.set_scroll_top(0);
                    } else if dy < 0.0 && at_top && cur > 0 {
                        last_wheel_flip_ms.set_value(now);
                        set_active_index.set(cur - 1);
                        el.set_scroll_top(0);
                    }
                }
            },
        );
        let opts = web_sys::AddEventListenerOptions::new();
        opts.set_passive(false);
        // WebKit on macOS reports trackpad pinches as gesture events, not as Ctrl+wheel.
        let gesture_scale = |e: &web_sys::Event| {
            js_sys::Reflect::get(e, &JsValue::from_str("scale"))
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(1.0) as f32
        };
        let gesture_base = StoredValue::new(1.0_f32);
        let gesture_start = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::Event)>::new(
            move |e: web_sys::Event| {
                e.prevent_default();
                gesture_base.try_set_value(visual_zoom.try_get_untracked().unwrap_or(1.0));
            },
        );
        let gesture_change = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::Event)>::new(
            move |e: web_sys::Event| {
                e.prevent_default();
                if let Some(base) = gesture_base.try_get_value() {
                    apply_anchored_zoom(base * gesture_scale(&e), None, true);
                }
            },
        );
        for (name, cb) in [
            ("gesturestart", &gesture_start),
            ("gesturechange", &gesture_change),
        ] {
            let _ = win.add_event_listener_with_callback(name, cb.as_ref().unchecked_ref());
        }
        let gesture_win = win.clone();
        let gesture_handles = StoredValue::new_local((gesture_start, gesture_change));
        on_cleanup(move || {
            gesture_handles.with_value(|(start, change)| {
                let _ = gesture_win.remove_event_listener_with_callback(
                    "gesturestart",
                    start.as_ref().unchecked_ref(),
                );
                let _ = gesture_win.remove_event_listener_with_callback(
                    "gesturechange",
                    change.as_ref().unchecked_ref(),
                );
            });
        });
        let _ = win.add_event_listener_with_callback_and_add_event_listener_options(
            "wheel",
            wheel_cb.as_ref().unchecked_ref(),
            &opts,
        );
        let wheel_cb_holder = StoredValue::new_local(Some(wheel_cb));
        on_cleanup(move || {
            let mut taken = None;
            wheel_cb_holder.update_value(|slot| {
                taken = slot.take();
            });
            if let Some(cb) = taken
                && let Some(w) = web_sys::window()
            {
                let _ = w.remove_event_listener_with_callback("wheel", cb.as_ref().unchecked_ref());
            }
            if let Some(old_id) = zoom_debounce_id.get_value()
                && let Some(w) = web_sys::window()
            {
                w.clear_timeout_with_handle(old_id);
            }
            if let Some(raf_id) = zoom_anchor_raf_id.get_value()
                && let Some(w) = web_sys::window()
            {
                let _ = w.cancel_animation_frame(raf_id);
            }
            pending_zoom_anchor.set_value(None);
        });
    }

    // Coordinate conversion helpers: for one page stage, and for the active one
    let norm_point_in = |stage: &web_sys::Element, client_x: i32, client_y: i32| {
        let rect = stage.get_bounding_client_rect();
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return None;
        }
        let x = ((client_x as f64 - rect.left()) / rect.width()).clamp(0.0, 1.0) as f32;
        let y = ((client_y as f64 - rect.top()) / rect.height()).clamp(0.0, 1.0) as f32;
        Some(NormPoint { x, y })
    };
    let get_norm_point = move |client_x: i32, client_y: i32| -> Option<NormPoint> {
        let stage = active_stage_el(active_index.get_untracked())?;
        norm_point_in(&stage, client_x, client_y)
    };

    // Existing-object edits use an outline preview and commit once on pointer-up.
    let start_existing_object_drag = move |ev: leptos::ev::PointerEvent,
                                           selection: ObjectSelection,
                                           image: Option<EditableImageBlock>,
                                           resize: bool| {
        ev.stop_propagation();
        if ev.button() != 0 || busy.get_untracked() || current_rotate_delta.get_untracked() != 0 {
            return;
        }
        let Some(start) = get_norm_point(ev.client_x(), ev.client_y()) else {
            return;
        };
        let Some(el) = ev
            .current_target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        else {
            return;
        };
        if el.set_pointer_capture(ev.pointer_id()).is_err() {
            return;
        }
        ev.prevent_default();
        set_selected_text_block.set(None);
        set_selected_image_block.set(image);
        set_selected_object.set(Some(selection));
        set_object_drag.set(Some(ExistingObjectDrag {
            page: current_source_page.get_untracked(),
            kind: selection.kind,
            op_index: selection.op_index,
            pointer_id: ev.pointer_id(),
            start,
            original: selection.rect,
            rect: selection.rect,
            resize,
        }));
    };
    let move_existing_object_drag = move |ev: leptos::ev::PointerEvent| {
        let Some(mut drag) = object_drag.get_untracked() else {
            return;
        };
        if drag.pointer_id != ev.pointer_id() {
            return;
        }
        ev.stop_propagation();
        if let Some(point) = get_norm_point(ev.client_x(), ev.client_y()) {
            drag.update(point);
            set_object_drag.set(Some(drag));
        }
    };
    let apply_object_transform = move |page, selection: ObjectSelection, rect, duplicate| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("edit-object").await {
                Ok(out) => match tauri_api::transform_pdf_object(
                    &path,
                    page,
                    selection.kind,
                    selection.op_index,
                    rect,
                    duplicate,
                    &out,
                )
                .await
                {
                    Ok(()) => on_apply_edit.run(AppliedEdit {
                        tab_id: src_tab_id,
                        source_path: path,
                        new_path: out,
                        label: if duplicate {
                            i18n.t(
                                "studio.status.duplicated_object",
                                "Duplicated editable object",
                            )
                        } else {
                            i18n.t(
                                "studio.status.repositioned_object",
                                "Repositioned editable object",
                            )
                        },
                    }),
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };
    let finish_existing_object_drag = move |ev: leptos::ev::PointerEvent| {
        let Some(mut drag) = object_drag.get_untracked() else {
            return;
        };
        if drag.pointer_id != ev.pointer_id() {
            return;
        }
        ev.stop_propagation();
        set_object_drag.set(None);
        if let Some(point) = get_norm_point(ev.client_x(), ev.client_y()) {
            drag.update(point);
        }
        if drag.page != current_source_page.get_untracked()
            || busy.get_untracked()
            || current_rotate_delta.get_untracked() != 0
            || drag.rect == drag.original
        {
            return;
        }
        apply_object_transform(
            drag.page,
            ObjectSelection {
                kind: drag.kind,
                op_index: drag.op_index,
                rect: drag.original,
            },
            drag.rect,
            false,
        );
    };
    let cancel_existing_object_drag = move |ev: leptos::ev::PointerEvent| {
        if object_drag.with_untracked(|d| d.is_some_and(|d| d.pointer_id == ev.pointer_id())) {
            ev.stop_propagation();
            set_object_drag.set(None);
        }
    };
    let handle_duplicate_object = move |_| {
        let Some(selection) = selected_object.get_untracked() else {
            return;
        };
        if busy.get_untracked() || current_rotate_delta.get_untracked() != 0 {
            return;
        }
        apply_object_transform(
            current_source_page.get_untracked(),
            selection,
            duplicate_object_rect(selection.rect),
            true,
        );
    };

    // Draggable & Corner-Resizable Overlay Pointer Handlers
    let start_overlay_drag = move |ev: leptos::ev::PointerEvent, kind: DragKind| {
        ev.stop_propagation();
        if let Some(el) = ev
            .current_target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        {
            let _ = el.set_pointer_capture(ev.pointer_id());
        }
        drag_interaction.set_value(Some(DragInteraction {
            kind,
            start_x: ev.client_x() as f32,
            start_y: ev.client_y() as f32,
            orig: overlay_rect.get_untracked(),
        }));
    };

    let move_overlay_drag = move |ev: leptos::ev::PointerEvent| {
        let Some(active) = drag_interaction.get_value() else {
            return;
        };
        let Some(stage) = active_stage_el(active_index.get_untracked()) else {
            return;
        };
        let b = stage.get_bounding_client_rect();
        if b.width() <= 0.0 || b.height() <= 0.0 {
            return;
        }
        let dx = (ev.client_x() as f32 - active.start_x) / b.width() as f32;
        let dy = (ev.client_y() as f32 - active.start_y) / b.height() as f32;
        let min_w = 0.015_f32;
        let min_h = 0.010_f32;
        let o = active.orig;
        match active.kind {
            DragKind::Move => {
                set_overlay_rect.set(NormalizedRect {
                    x: (o.x + dx).clamp(0.0, (1.0 - o.width).max(0.0)),
                    y: (o.y + dy).clamp(0.0, (1.0 - o.height).max(0.0)),
                    width: o.width,
                    height: o.height,
                });
            }
            corner => {
                let locked_norm_aspect = match quick_mode.get_untracked() {
                    QuickMode::Sign => pending_sig_aspect.get_untracked(),
                    QuickMode::InsertImage => pending_insert_image_aspect.get_untracked(),
                    _ => None,
                }
                .map(|img_aspect| {
                    let (pw, ph) = active_page_dims_pt();
                    (img_aspect * (ph / pw)).max(1e-4)
                });

                let (mut x, mut y, mut w, mut h) = match corner {
                    DragKind::ResizeSE => {
                        let nw = (o.width + dx).clamp(min_w, (1.0 - o.x).max(min_w));
                        let nh = (o.height + dy).clamp(min_h, (1.0 - o.y).max(min_h));
                        (o.x, o.y, nw, nh)
                    }
                    DragKind::ResizeNW => {
                        let anchor_x = o.x + o.width;
                        let anchor_y = o.y + o.height;
                        let nw = (o.width - dx).clamp(min_w, anchor_x.max(min_w));
                        let nh = (o.height - dy).clamp(min_h, anchor_y.max(min_h));
                        (anchor_x - nw, anchor_y - nh, nw, nh)
                    }
                    DragKind::ResizeNE => {
                        let anchor_y = o.y + o.height;
                        let nw = (o.width + dx).clamp(min_w, (1.0 - o.x).max(min_w));
                        let nh = (o.height - dy).clamp(min_h, anchor_y.max(min_h));
                        (o.x, anchor_y - nh, nw, nh)
                    }
                    DragKind::ResizeSW => {
                        let anchor_x = o.x + o.width;
                        let nw = (o.width - dx).clamp(min_w, anchor_x.max(min_w));
                        let nh = (o.height + dy).clamp(min_h, (1.0 - o.y).max(min_h));
                        (anchor_x - nw, o.y, nw, nh)
                    }
                    DragKind::Move => (o.x, o.y, o.width, o.height),
                };

                if let Some(na) = locked_norm_aspect {
                    let (max_w, max_h) = match corner {
                        DragKind::ResizeSE => ((1.0 - o.x).max(min_w), (1.0 - o.y).max(min_h)),
                        DragKind::ResizeNW => {
                            ((o.x + o.width).max(min_w), (o.y + o.height).max(min_h))
                        }
                        DragKind::ResizeNE => ((1.0 - o.x).max(min_w), (o.y + o.height).max(min_h)),
                        DragKind::ResizeSW => ((o.x + o.width).max(min_w), (1.0 - o.y).max(min_h)),
                        DragKind::Move => (1.0, 1.0),
                    };
                    let cand_w_from_h = h * na;
                    let target_w = if (w - o.width).abs() >= (cand_w_from_h - o.width).abs() {
                        w
                    } else {
                        cand_w_from_h
                    };
                    let max_fit_w = max_w.min(max_h * na);
                    let min_fit_w = min_w.max(min_h * na).min(max_fit_w);
                    let fit_w = target_w.clamp(min_fit_w, max_fit_w);
                    let fit_h = fit_w / na;
                    w = fit_w;
                    h = fit_h;
                    match corner {
                        DragKind::ResizeSE => {
                            x = o.x;
                            y = o.y;
                        }
                        DragKind::ResizeNW => {
                            x = o.x + o.width - w;
                            y = o.y + o.height - h;
                        }
                        DragKind::ResizeNE => {
                            x = o.x;
                            y = o.y + o.height - h;
                        }
                        DragKind::ResizeSW => {
                            x = o.x + o.width - w;
                            y = o.y;
                        }
                        DragKind::Move => {}
                    }
                }

                set_overlay_rect.set(NormalizedRect {
                    x: x.clamp(0.0, (1.0 - w).max(0.0)),
                    y: y.clamp(0.0, (1.0 - h).max(0.0)),
                    width: w,
                    height: h,
                });
            }
        }
    };

    let end_overlay_drag = move |_: leptos::ev::PointerEvent| {
        drag_interaction.set_value(None);
    };

    // Point where a new certificate box was started, and the box it replaces.
    let drawing_box = StoredValue::new(None::<(NormPoint, NormalizedRect)>);

    // A hovering pen already counts, so the first palm contact is recognized too.
    let note_pen = move |ev: &leptos::ev::PointerEvent| {
        if ev.pointer_type() == "pen" {
            last_pen_event.set_value(js_sys::Date::now());
            if !pen_used.get_value() {
                pen_used.set_value(true);
                tauri_api::storage_set(PEN_USED_STORAGE_KEY, "1");
            }
        }
    };

    // Erasing ink that is stored in the PDF changes the file at once.
    let finish_erasing = move || {
        if ink.finish_erase() {
            on_commit_ink.run(());
        }
    };
    let ink_target = move || tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
    let eraser_radius_pt = |stage: &web_sys::Element, page_width: f32| {
        let css_width = stage.get_bounding_client_rect().width().max(1.0);
        (ERASER_RADIUS_PX / css_width) as f32 * page_width
    };

    let start_draw_pointer = move |ev: &leptos::ev::PointerEvent, slot: PageSlot| {
        note_pen(ev);
        glide.update_value(|n| *n = n.wrapping_add(1));
        if current_rotate_delta.get_untracked() != 0 {
            return;
        }
        let Some(stage) = ev
            .current_target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        else {
            return;
        };
        let pen_active = js_sys::Date::now() - last_pen_event.get_value() < PALM_GUARD_MS;
        let action = classify_draw_pointer(
            &ev.pointer_type(),
            ev.button(),
            ev.buttons(),
            ink.eraser.get_untracked(),
            pen_used.get_value(),
            pen_active,
        );
        match action {
            DrawPointer::Draw | DrawPointer::Erase if drawing_ink.get_value().is_none() => {
                let Some(first) = ink_points(ev, &[ev.clone().into()], &stage).pop() else {
                    return;
                };
                let _ = stage.set_pointer_capture(ev.pointer_id());
                drawing_ink.set_value(Some(ev.pointer_id()));
                let (tab_id, path) = ink_target();
                if action == DrawPointer::Erase {
                    let radius = eraser_radius_pt(&stage, slot.2.0);
                    ink.start_erase(tab_id, &path, slot, first, radius);
                } else {
                    ink.start_stroke(tab_id, slot, first, &stage);
                }
            }
            DrawPointer::Pan if finger_pan.get_value().is_none() => {
                let _ = stage.set_pointer_capture(ev.pointer_id());
                finger_pan.set_value(Some(FingerPan {
                    pointer_id: ev.pointer_id(),
                    x: f64::from(ev.client_x()),
                    y: f64::from(ev.client_y()),
                    time: js_sys::Date::now(),
                    vx: 0.0,
                    vy: 0.0,
                }));
            }
            // A second finger zooms, so it ends the one-finger scroll or the line it began.
            DrawPointer::Pan => finger_pan.set_value(None),
            DrawPointer::Draw | DrawPointer::Erase if ev.pointer_type() == "touch" => {
                drawing_ink.set_value(None);
                ink.cancel_stroke();
                finish_erasing();
            }
            DrawPointer::Draw | DrawPointer::Erase | DrawPointer::Ignore => {}
        }
    };

    let on_stage_pointer_down = move |ev: leptos::ev::PointerEvent, slot: PageSlot| {
        if quick_mode.get_untracked() == QuickMode::Draw {
            start_draw_pointer(&ev, slot);
            return;
        }
        let Some(pt) = get_norm_point(ev.client_x(), ev.client_y()) else {
            return;
        };
        match quick_mode.get_untracked() {
            QuickMode::Text => set_text_pos.set(pt),
            QuickMode::Comment => set_note_pos.set(pt),
            QuickMode::EditContent => {
                set_selected_text_block.set(None);
                set_selected_image_block.set(None);
                set_selected_object.set(None);
                set_object_drag.set(None);
            }
            QuickMode::Highlight
            | QuickMode::Redact
            | QuickMode::Stamp
            | QuickMode::Sign
            | QuickMode::InsertImage => {
                set_overlay_rect.update(|r| {
                    r.x = (pt.x - r.width * 0.5).clamp(0.0, (1.0 - r.width).max(0.0));
                    r.y = (pt.y - r.height * 0.5).clamp(0.0, (1.0 - r.height).max(0.0));
                });
            }
            // Drag out a new box from the pressed point.
            QuickMode::CertSign if cert_field.with_untracked(Option::is_none) => {
                if let Some(el) = ev
                    .current_target()
                    .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                {
                    let _ = el.set_pointer_capture(ev.pointer_id());
                }
                drawing_box.set_value(Some((pt, overlay_rect.get_untracked())));
            }
            // Pressing on the page starts a new selection (or clears it): hide the palette
            // until the button is released and the fresh selection has been read.
            QuickMode::Select => set_selection_popover.set(None),
            QuickMode::CertSign | QuickMode::Draw | QuickMode::Hand => {}
        }
    };

    let on_stage_pointer_move = move |ev: leptos::ev::PointerEvent| {
        if let Some((from, _)) = drawing_box.get_value() {
            if let Some(pt) = get_norm_point(ev.client_x(), ev.client_y()) {
                set_overlay_rect.set(NormalizedRect {
                    x: from.x.min(pt.x),
                    y: from.y.min(pt.y),
                    width: (from.x - pt.x).abs(),
                    height: (from.y - pt.y).abs(),
                });
            }
            return;
        }
        if quick_mode.get_untracked() != QuickMode::Draw {
            return;
        }
        note_pen(&ev);
        if let Some(mut pan) = finger_pan.get_value()
            && pan.pointer_id == ev.pointer_id()
        {
            let (x, y) = (f64::from(ev.client_x()), f64::from(ev.client_y()));
            let (dx, dy) = pan.move_to(x, y, js_sys::Date::now());
            finger_pan.set_value(Some(pan));
            if let Some(viewer) = viewer_ref.get_untracked() {
                viewer.scroll_by_with_x_and_y(dx, dy);
            }
            return;
        }
        if drawing_ink.get_value() != Some(ev.pointer_id()) {
            return;
        }
        let Some(stage) = ev
            .current_target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        else {
            return;
        };
        let samples = ink_points(&ev, &coalesced_events(&ev), &stage);
        ink.extend_stroke(&samples, &stage);
        if let Some(page_width) = ink.erasing_page_width() {
            let radius = eraser_radius_pt(&stage, page_width);
            ink.extend_erase(&ink_target().1, &samples, radius);
        }
    };

    // Also runs on pointercancel: without it a hovering pen would keep extending the stroke.
    let on_stage_pointer_up = move |ev: leptos::ev::PointerEvent| {
        if let Some((_, previous)) = drawing_box.get_value() {
            drawing_box.set_value(None);
            // A click without a real drag keeps the box that was there.
            let r = overlay_rect.get_untracked();
            if r.width < 0.05 || r.height < 0.02 {
                set_overlay_rect.set(previous);
            }
        }
        if drawing_ink.get_value() == Some(ev.pointer_id()) {
            drawing_ink.set_value(None);
            if let Some(stage) = ev
                .current_target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            {
                ink.finish_stroke(&stage);
            }
            finish_erasing();
        }
        if let Some(pan) = finger_pan.get_value()
            && pan.pointer_id == ev.pointer_id()
        {
            finger_pan.set_value(None);
            let now = js_sys::Date::now();
            // A finger that rests before it lifts stops the page where it is.
            if now - pan.time < 80.0
                && let Some(viewer) = viewer_ref.get_untracked()
            {
                let run = glide.get_value();
                glide_on(viewer.into(), glide, run, (pan.vx, pan.vy), now);
            }
        }
    };

    // -----------------------------------------------------------------------
    // All Tool Actions
    // -----------------------------------------------------------------------

    let handle_run_search = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let query = search_query.get_untracked();
        if query.trim().is_empty() {
            return;
        }
        let path = tab.with_untracked(|t| t.meta.file_path.clone());
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::search_text(&path, &query).await {
                Ok(hits) => {
                    if tab.try_with_untracked(|t| t.meta.file_path != path) != Some(false) {
                        set_busy.try_set(false);
                        return;
                    }
                    let count = hits.len();
                    if let Some(first) = hits.first() {
                        // Search uses the aligned text layer. Enter Select so
                        // a search started in Hand/Edit/etc. can show its hits.
                        if quick_mode.try_get_untracked() != Some(QuickMode::Select) {
                            activate_mode(QuickMode::Select);
                        }
                        let first_page = first.page_number;
                        let found_idx = pages
                            .try_with_untracked(|list| {
                                list.iter().position(|p| p.source_page == first_page)
                            })
                            .flatten();
                        if let Some(idx) = found_idx {
                            scroll_to_page(idx);
                        }
                        on_status.run((
                            StatusKind::Ok,
                            i18n.tf(
                                "studio.status.matches",
                                "Found matches on {count} page(s).",
                                &[("count", &count.to_string())],
                            ),
                        ));
                    } else {
                        on_status.run((
                            StatusKind::Idle,
                            i18n.tf(
                                "studio.status.no_matches",
                                "No matches for \"{query}\".",
                                &[("query", &query)],
                            ),
                        ));
                    }
                    set_search_hits.try_set(hits);
                    set_right_tab.try_set(Some(RightDrawerTab::Search));
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_extract_text = move |_| {
        let path = tab.with_untracked(|t| t.meta.file_path.clone());
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::extract_text(&path, None).await {
                Ok(text) => {
                    let len = text.len();
                    set_extracted_text.try_set(Some(text));
                    set_right_tab.try_set(Some(RightDrawerTab::Text));
                    on_status.run((
                        StatusKind::Ok,
                        i18n.tf(
                            "studio.status.extracted_chars",
                            "Extracted {count} characters.",
                            &[("count", &len.to_string())],
                        ),
                    ));
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_compare = move |_| {
        let path = tab.with_untracked(|t| t.meta.file_path.clone());
        let page = current_source_page.get_untracked();
        wasm_bindgen_futures::spawn_local(async move {
            let Some(other) = tauri_api::pick_open_pdf().await else {
                return;
            };
            set_busy.try_set(true);
            set_compare_other_path.try_set(Some(other.clone()));
            let all_diff = tauri_api::compare_pdfs_all_pages(&path, &other).await.ok();
            match tauri_api::compare_pdfs(&path, &other, page).await {
                Ok(rep) => {
                    let msg = i18n.tf(
                        "studio.status.compared",
                        "Compared page {page}: {pct}% visual change.",
                        &[
                            ("page", &rep.page_number.to_string()),
                            ("pct", &format!("{:.2}", rep.diff_pixel_percent)),
                        ],
                    );
                    set_compare_all_report.try_set(all_diff);
                    set_compare_report.try_set(Some(rep));
                    on_status.run((StatusKind::Ok, msg));
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_export = move |_| {
        let (path, file_name) =
            tab.with_untracked(|t| (t.meta.file_path.clone(), t.meta.file_name.clone()));
        let fmt = export_format.get_untracked();
        let stem = strip_pdf_ext(&file_name);
        wasm_bindgen_futures::spawn_local(async move {
            set_busy.try_set(true);
            let result: Result<Option<String>, String> = match fmt.as_str() {
                "docx" => {
                    if let Some(out) = tauri_api::pick_save_with_ext(
                        &format!("{stem}.docx"),
                        "Word Document",
                        "docx",
                    )
                    .await
                    {
                        tauri_api::export_docx(&path, &out).await.map(|n| {
                            Some(i18n.tf(
                                "studio.status.exported_docx",
                                "Exported {count} page(s) to editable Word (.docx) -> {out}",
                                &[("count", &n.to_string()), ("out", &out)],
                            ))
                        })
                    } else {
                        Ok(None)
                    }
                }
                "md" => {
                    if let Some(out) =
                        tauri_api::pick_save_with_ext(&format!("{stem}.md"), "Markdown", "md").await
                    {
                        tauri_api::export_markdown(&path, &out).await.map(|n| {
                            Some(i18n.tf(
                                "studio.status.exported_md",
                                "Exported {count} page(s) to Markdown -> {out}",
                                &[("count", &n.to_string()), ("out", &out)],
                            ))
                        })
                    } else {
                        Ok(None)
                    }
                }
                "html" => {
                    if let Some(out) = tauri_api::pick_save_with_ext(
                        &format!("{stem}.html"),
                        "HTML Document",
                        "html",
                    )
                    .await
                    {
                        tauri_api::export_html(&path, &out).await.map(|n| {
                            Some(i18n.tf(
                                "studio.status.exported_html",
                                "Exported {count} page(s) to HTML -> {out}",
                                &[("count", &n.to_string()), ("out", &out)],
                            ))
                        })
                    } else {
                        Ok(None)
                    }
                }
                "csv" => {
                    if let Some(out) =
                        tauri_api::pick_save_with_ext(&format!("{stem}.csv"), "CSV Tables", "csv")
                            .await
                    {
                        tauri_api::export_tables_csv(&path, &out).await.map(|n| {
                            Some(i18n.tf(
                                "studio.status.exported_csv",
                                "Exported {count} table(s) to CSV -> {out}",
                                &[("count", &n.to_string()), ("out", &out)],
                            ))
                        })
                    } else {
                        Ok(None)
                    }
                }
                "xlsx" => {
                    if let Some(out) = tauri_api::pick_save_with_ext(
                        &format!("{stem}.xlsx"),
                        "Excel Workbook",
                        "xlsx",
                    )
                    .await
                    {
                        tauri_api::export_tables_xlsx(&path, &out).await.map(|n| {
                            Some(i18n.tf(
                                "studio.status.exported_xlsx",
                                "Exported {count} table(s) to Excel (.xlsx) -> {out}",
                                &[("count", &n.to_string()), ("out", &out)],
                            ))
                        })
                    } else {
                        Ok(None)
                    }
                }
                img_fmt => {
                    if let Some(dir) = tauri_api::pick_output_dir().await {
                        tauri_api::export_images(&path, &dir, img_fmt, 150.0, None)
                            .await
                            .map(|files| {
                                Some(i18n.tf(
                                    "studio.status.exported_imgs",
                                    "Exported {count} {fmt} images to {dir}",
                                    &[
                                        ("count", &files.len().to_string()),
                                        ("fmt", &img_fmt.to_ascii_uppercase()),
                                        ("dir", &dir),
                                    ],
                                ))
                            })
                    } else {
                        Ok(None)
                    }
                }
            };
            match result {
                Ok(Some(msg)) => on_status.run((StatusKind::Ok, msg)),
                Ok(None) => {}
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_burst = move |_| {
        let path = tab.with_untracked(|t| t.meta.file_path.clone());
        let chunk = burst_size.get_untracked().max(1);
        wasm_bindgen_futures::spawn_local(async move {
            let Some(dir) = tauri_api::pick_output_dir().await else {
                return;
            };
            set_busy.try_set(true);
            match tauri_api::burst_pdf(&path, chunk, &dir).await {
                Ok(files) => on_status.run((
                    StatusKind::Ok,
                    i18n.tf(
                        "studio.status.burst",
                        "Split into {files} PDF files ({pages} page(s) each) in {dir}",
                        &[
                            ("files", &files.len().to_string()),
                            ("pages", &chunk.to_string()),
                            ("dir", &dir),
                        ],
                    ),
                )),
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_split_bookmarks = move |_| {
        let path = tab.with_untracked(|t| t.meta.file_path.clone());
        let max_depth = bookmark_split_depth.get_untracked();
        wasm_bindgen_futures::spawn_local(async move {
            let Some(dir) = tauri_api::pick_output_dir().await else {
                return;
            };
            set_busy.try_set(true);
            match tauri_api::split_pdf_by_bookmarks(&path, max_depth, &dir).await {
                Ok(files) => on_status.run((
                    StatusKind::Ok,
                    i18n.tf(
                        "studio.status.split_bookmarks",
                        "Split into {files} bookmark section(s) in {dir}",
                        &[("files", &files.len().to_string()), ("dir", &dir)],
                    ),
                )),
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    // Keep the owning tab's pending page transforms synced without reading `tab.get()`.
    Effect::new(move |_| {
        let is_dirty = dirty_order.get();
        let list = pages.get();
        let cur_id = last_tab_id.get_value();
        let next = is_dirty.then(|| {
            list.into_iter()
                .map(|p| PageTransform {
                    source_page: p.source_page,
                    rotate_delta: p.rotate_delta,
                })
                .collect()
        });
        on_pending_order.run((cur_id, next));
    });

    let handle_save_organized_live = move || {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let transforms: Vec<PageTransform> = pages.with_untracked(|list| {
            list.iter()
                .map(|p| PageTransform {
                    source_page: p.source_page,
                    rotate_delta: p.rotate_delta,
                })
                .collect()
        });
        let total = transforms.len();
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("organize").await {
                Ok(out) => match tauri_api::save_organized(&path, &transforms, &out).await {
                    Ok(_) => {
                        if last_tab_id.get_value() == src_tab_id {
                            set_dirty_order.try_set(false);
                        }
                        on_apply_edit.run(AppliedEdit {
                            tab_id: src_tab_id,
                            source_path: path,
                            new_path: out,
                            label: i18n.tf(
                                "studio.status.organized",
                                "Applied page organization ({count} pages)",
                                &[("count", &total.to_string())],
                            ),
                        });
                        set_organize_grid_open.try_set(false);
                    }
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    // A rotation that is not applied yet is only previewed, so strokes would end up elsewhere on
    // the page. Freehand Draw applies it first.
    Effect::new(move |_| {
        let rotated = pages.with(|list| list.iter().any(|p| p.rotate_delta != 0));
        if rotated && quick_mode.get() == QuickMode::Draw && !busy.get_untracked() {
            handle_save_organized_live();
        }
    });

    let handle_insert_blank_page = move |after_page_1_based: u32| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("blank").await {
                Ok(out) => {
                    match tauri_api::insert_blank_page(&path, after_page_1_based, &out).await {
                        Ok(_) => on_apply_edit.run(AppliedEdit {
                            tab_id: src_tab_id,
                            source_path: path,
                            new_path: out,
                            label: i18n.tf(
                                "studio.status.blank_inserted",
                                "Inserted blank A4 page after page {page}",
                                &[("page", &after_page_1_based.to_string())],
                            ),
                        }),
                        Err(err) => on_status.run((StatusKind::Err, err)),
                    }
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_insert_from_file = move |after_page_1_based: u32| {
        set_insert_initial_after.set(after_page_1_based);
        set_insert_dialog_open.set(true);
    };

    let handle_scan_insert_page = move |after_page_1_based: u32| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        set_busy.set(true);
        on_status.run((
            StatusKind::Idle,
            i18n.t("scan.scanning", "Opening scanner..."),
        ));
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("scan_insert").await {
                Ok(out) => {
                    match tauri_api::scan_insert_page(&path, after_page_1_based, &out).await {
                        Ok(count) => on_apply_edit.run(AppliedEdit {
                            tab_id: src_tab_id,
                            source_path: path,
                            new_path: out,
                            label: i18n.tf(
                                "studio.status.scan_inserted",
                                "Scanned and inserted {count} page(s) after page {page}",
                                &[
                                    ("count", &count.to_string()),
                                    ("page", &after_page_1_based.to_string()),
                                ],
                            ),
                        }),
                        Err(err) => on_status.run(tauri_api::format_scan_error(&i18n, &err)),
                    }
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_extract_selected = move |page_numbers: Vec<u32>| {
        if page_numbers.is_empty() {
            return;
        }
        let (path, file_name) =
            tab.with_untracked(|t| (t.meta.file_path.clone(), t.meta.file_name.clone()));
        let spec = page_numbers
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        wasm_bindgen_futures::spawn_local(async move {
            let Some(out) = tauri_api::pick_save_pdf(&format!("extracted-{file_name}")).await
            else {
                return;
            };
            set_busy.try_set(true);
            match tauri_api::split_pdf(&path, &spec, &out).await {
                Ok(count) => on_status.run((
                    StatusKind::Ok,
                    i18n.tf(
                        "studio.status.extracted_pages",
                        "Extracted {count} page(s) -> {out}",
                        &[("count", &count.to_string()), ("out", &out)],
                    ),
                )),
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    // Right-click menu for one thumbnail card. Insert, extract, and print
    // act on the saved file through the existing handlers; delete,
    // duplicate, rotate, and move edit the local page list like the
    // drawer buttons do.
    let open_thumb_menu = move |idx: usize, x: f64, y: f64| {
        let list = pages.get_untracked();
        let Some(item) = list.get(idx) else {
            return;
        };
        let total = list.len();
        let source_page = item.source_page;
        let is_busy = busy.get_untracked();
        let after = idx as u32;
        set_active_index.set(idx);

        let items = vec![
            PageMenuItem::new(
                i18n.t("org.menu_insert_blank_before", "Insert blank page before"),
                Callback::new(move |_| handle_insert_blank_page(after)),
            )
            .icon(IC_PLUS)
            .disabled(is_busy),
            PageMenuItem::new(
                i18n.t("org.menu_insert_blank_after", "Insert blank page after"),
                Callback::new(move |_| handle_insert_blank_page(after + 1)),
            )
            .icon(IC_PLUS)
            .disabled(is_busy),
            PageMenuItem::new(
                i18n.t(
                    "org.menu_insert_file_before",
                    "Insert pages from file before...",
                ),
                Callback::new(move |_| handle_insert_from_file(after)),
            )
            .icon(IC_FILE_PLUS)
            .disabled(is_busy),
            PageMenuItem::new(
                i18n.t(
                    "org.menu_insert_file_after",
                    "Insert pages from file after...",
                ),
                Callback::new(move |_| handle_insert_from_file(after + 1)),
            )
            .icon(IC_FILE_PLUS)
            .disabled(is_busy),
            PageMenuItem::new(
                i18n.t("org.menu_scan_before", "Scan page before"),
                Callback::new(move |_| handle_scan_insert_page(after)),
            )
            .icon(IC_SCANNER)
            .disabled(is_busy),
            PageMenuItem::new(
                i18n.t("org.menu_scan_after", "Scan page after"),
                Callback::new(move |_| handle_scan_insert_page(after + 1)),
            )
            .icon(IC_SCANNER)
            .disabled(is_busy),
            PageMenuItem::new(
                i18n.t("org.del_page", "Delete page"),
                Callback::new(move |_| delete_page(idx)),
            )
            .icon(IC_TRASH)
            .danger()
            .separator_before()
            .disabled(is_busy || total <= 1),
            PageMenuItem::new(
                i18n.t("org.menu_extract_page", "Extract page..."),
                Callback::new(move |_| handle_extract_selected(vec![source_page])),
            )
            .icon(IC_EXPORT)
            .disabled(is_busy),
            PageMenuItem::new(
                i18n.t("org.dup_page", "Duplicate page"),
                Callback::new(move |_| duplicate_page(idx)),
            )
            .icon(IC_COPY)
            .disabled(is_busy),
            PageMenuItem::new(
                i18n.t("org.rotate_left", "Rotate Left"),
                Callback::new(move |_| rotate_page_by(idx, -90)),
            )
            .icon(IC_ROTATE_CCW)
            .disabled(is_busy),
            PageMenuItem::new(
                i18n.t("org.rotate_right", "Rotate Right"),
                Callback::new(move |_| rotate_page_by(idx, 90)),
            )
            .icon(IC_ROTATE_CW)
            .disabled(is_busy),
            PageMenuItem::new(
                i18n.t("org.menu_move_to_start", "Move to start"),
                Callback::new(move |_| move_page_to(idx, 0)),
            )
            .icon(IC_CHEVRON_UP)
            .disabled(is_busy || idx == 0),
            PageMenuItem::new(
                i18n.t("org.menu_move_to_end", "Move to end"),
                Callback::new(move |_| move_page_to(idx, total - 1)),
            )
            .icon(IC_CHEVRON_DOWN)
            .disabled(is_busy || idx + 1 >= total),
            PageMenuItem::new(
                i18n.t("org.menu_print_page", "Print page..."),
                Callback::new(move |_| open_print_modal_preset(Some(vec![source_page]))),
            )
            .icon(IC_PRINT)
            .separator_before(),
            PageMenuItem::new(
                i18n.t("org.menu_properties", "Document properties..."),
                Callback::new(move |_| set_right_tab.set(Some(RightDrawerTab::Metadata))),
            )
            .icon(IC_INFO),
        ];
        thumb_menu.set(Some(PageMenuState { x, y, items }));
    };

    let handle_merge = move |_| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        wasm_bindgen_futures::spawn_local(async move {
            let picked = tauri_api::pick_multiple_pdfs().await;
            if picked.is_empty() {
                return;
            }
            set_busy.try_set(true);
            let mut inputs = vec![path.clone()];
            inputs.extend(picked);
            let total = inputs.len();
            match tauri_api::create_temp_output("merge").await {
                Ok(out) => match tauri_api::merge_pdfs(&inputs, &out).await {
                    Ok(_) => on_apply_edit.run(AppliedEdit {
                        tab_id: src_tab_id,
                        source_path: path,
                        new_path: out,
                        label: i18n.tf(
                            "studio.status.combined",
                            "Combined {count} PDFs",
                            &[("count", &total.to_string())],
                        ),
                    }),
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_split = move |_| {
        let (path, file_name) =
            tab.with_untracked(|t| (t.meta.file_path.clone(), t.meta.file_name.clone()));
        let spec = split_spec.get_untracked();
        wasm_bindgen_futures::spawn_local(async move {
            let Some(out) = tauri_api::pick_save_pdf(&format!("split-{file_name}")).await else {
                return;
            };
            set_busy.try_set(true);
            match tauri_api::split_pdf(&path, &spec, &out).await {
                Ok(count) => on_status.run((
                    StatusKind::Ok,
                    i18n.tf(
                        "studio.status.extracted_pages",
                        "Extracted {count} page(s) -> {out}",
                        &[("count", &count.to_string()), ("out", &out)],
                    ),
                )),
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_compress = move |_| {
        let (path, file_name) =
            tab.with_untracked(|t| (t.meta.file_path.clone(), t.meta.file_name.clone()));
        let preset = compress_preset.get_untracked();
        wasm_bindgen_futures::spawn_local(async move {
            let Some(out) = tauri_api::pick_save_pdf(&format!("compressed-{file_name}")).await
            else {
                return;
            };
            set_busy.try_set(true);
            match tauri_api::compress_pdf(&path, &preset, &out).await {
                Ok(r) => on_status.run((
                    StatusKind::Ok,
                    i18n.tf(
                        "studio.status.compressed",
                        "Compressed {orig} -> {next} ({pct}% saved, {images} images)",
                        &[
                            ("orig", &format_bytes(r.original_bytes)),
                            ("next", &format_bytes(r.compressed_bytes)),
                            ("pct", &format!("{:.1}", r.reduction_percent)),
                            ("images", &r.images_recompressed.to_string()),
                        ],
                    ),
                )),
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_images_to_pdf = move |_| {
        wasm_bindgen_futures::spawn_local(async move {
            let imgs = tauri_api::pick_images().await;
            if imgs.is_empty() {
                return;
            }
            let Some(out) = tauri_api::pick_save_pdf("images-combined.pdf").await else {
                return;
            };
            set_busy.try_set(true);
            match tauri_api::images_to_pdf(&imgs, &out).await {
                Ok(count) => {
                    on_status.run((
                        StatusKind::Ok,
                        i18n.tf(
                            "studio.status.created_pdf",
                            "Created {pages}-page PDF -> {out}",
                            &[("pages", &count.to_string()), ("out", &out)],
                        ),
                    ));
                    on_open_path.run(out);
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_save_bookmarks = move |_| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let max_page = tab.with_untracked(|t| t.meta.page_count.max(1));
        let mut cleaned: Vec<BookmarkItem> = bookmark_draft
            .get_untracked()
            .into_iter()
            .filter_map(|mut bm| {
                let title = bm.title.trim().to_string();
                if title.is_empty() {
                    return None;
                }
                bm.title = title;
                bm.page_number = bm.page_number.map(|p| p.clamp(1, max_page));
                Some(bm)
            })
            .collect();
        normalize_bookmark_depths(&mut cleaned);
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("bookmarks").await {
                Ok(out) => match tauri_api::set_bookmarks(&path, &cleaned, &out).await {
                    Ok(count) => {
                        set_bookmark_editing.try_set(false);
                        set_bookmarks.try_set(Some(cleaned));
                        on_apply_edit.run(AppliedEdit {
                            tab_id: src_tab_id,
                            source_path: path,
                            new_path: out,
                            label: i18n.tf(
                                "studio.status.saved_bookmarks",
                                "Saved {count} bookmark(s)",
                                &[("count", &count.to_string())],
                            ),
                        });
                    }
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_redact_patterns = move |_| {
        let mut presets = Vec::new();
        if redact_preset_email.get_untracked() {
            presets.push("email".to_string());
        }
        if redact_preset_phone.get_untracked() {
            presets.push("phone".to_string());
        }
        if redact_preset_card.get_untracked() {
            presets.push("credit-card".to_string());
        }
        if redact_preset_ssn.get_untracked() {
            presets.push("ssn".to_string());
        }
        if redact_preset_ipv4.get_untracked() {
            presets.push("ipv4".to_string());
        }
        let custom_terms = parse_custom_redact_terms(&redact_custom_terms.get_untracked());
        if presets.is_empty() && custom_terms.is_empty() {
            return;
        }
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let case_sensitive = redact_case_sensitive.get_untracked();
        let pages_opt = if redact_current_page_only.get_untracked() {
            Some(vec![current_source_page.get_untracked()])
        } else {
            None
        };
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("redact-patterns").await {
                Ok(out) => {
                    match tauri_api::redact_patterns(
                        &path,
                        &presets,
                        &custom_terms,
                        case_sensitive,
                        pages_opt.as_deref(),
                        &out,
                    )
                    .await
                    {
                        Ok(report) => {
                            let count = report.matches_redacted;
                            let pages_affected = report.pages_affected;
                            set_redact_pattern_report.try_set(Some(report));
                            if count == 0 {
                                on_status.run((
                                    StatusKind::Ok,
                                    i18n.t(
                                        "studio.redact.no_matches",
                                        "No matching patterns found",
                                    ),
                                ));
                            } else {
                                on_apply_edit.run(AppliedEdit {
                                    tab_id: src_tab_id,
                                    source_path: path,
                                    new_path: out,
                                    label: i18n.tf(
                                        "studio.status.redacted_patterns",
                                        "Redacted {count} match(es) across {pages} page(s)",
                                        &[
                                            ("count", &count.to_string()),
                                            ("pages", &pages_affected.to_string()),
                                        ],
                                    ),
                                });
                            }
                        }
                        Err(err) => on_status.run((StatusKind::Err, err)),
                    }
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_save_forms = move |_| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let values = form_draft.get_untracked();
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("forms").await {
                Ok(out) => match tauri_api::fill_form_fields(&path, &values, &out).await {
                    Ok(_) => on_apply_edit.run(AppliedEdit {
                        tab_id: src_tab_id,
                        source_path: path,
                        new_path: out,
                        label: i18n.t("studio.status.filled_forms", "Filled PDF form fields"),
                    }),
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_add_form_field = move |_| {
        let page = current_source_page.get_untracked();
        let field = match build_designer_form_field(
            page,
            &new_field_name.get_untracked(),
            &new_field_kind.get_untracked(),
            &new_field_default.get_untracked(),
            &new_field_options.get_untracked(),
            new_field_x.get_untracked(),
            new_field_y.get_untracked(),
            new_field_w.get_untracked(),
            new_field_h.get_untracked(),
            new_field_multiline.get_untracked(),
            new_field_readonly.get_untracked(),
        ) {
            Ok(f) => f,
            Err(err) => {
                on_status.run((StatusKind::Err, err));
                return;
            }
        };
        let fname = field.name.clone();
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("add_form_field").await {
                Ok(out) => match tauri_api::add_form_fields(&path, &[field], &out).await {
                    Ok(_) => {
                        set_new_field_name.try_set(String::new());
                        set_new_field_default.try_set(String::new());
                        on_apply_edit.run(AppliedEdit {
                            tab_id: src_tab_id,
                            source_path: path,
                            new_path: out,
                            label: i18n.tf(
                                "studio.status.added_form_field",
                                "Added form field \"{name}\" on page {page}",
                                &[("name", &fname), ("page", &page.to_string())],
                            ),
                        });
                    }
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_bake_measurement = move |_| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let page = current_source_page.get_untracked();
        let kind = meas_kind.get_untracked();
        let unit = meas_unit.get_untracked();
        let scale = meas_scale.get_untracked();
        let pts: Vec<NormPoint> = meas_points
            .get_untracked()
            .into_iter()
            .map(|(x, y)| NormPoint {
                x: (x / 100.0).clamp(0.0, 1.0),
                y: (y / 100.0).clamp(0.0, 1.0),
            })
            .collect();
        let needed = if kind == "distance" { 2 } else { 3 };
        if pts.len() < needed {
            on_status.run((
                StatusKind::Err,
                i18n.tf(
                    "studio.measure.err_points",
                    "Add at least {count} point(s) for this measurement.",
                    &[("count", &needed.to_string())],
                ),
            ));
            return;
        }
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("measured").await {
                Ok(out) => match tauri_api::annotate_measurement(
                    &path,
                    page,
                    &kind,
                    &pts,
                    &unit,
                    Some(&scale),
                    &out,
                )
                .await
                {
                    Ok(res) => on_apply_edit.run(AppliedEdit {
                        tab_id: src_tab_id,
                        source_path: path,
                        new_path: out,
                        label: i18n.tf(
                            "studio.status.measured",
                            "Added measurement: {value}",
                            &[("value", &res.formatted)],
                        ),
                    }),
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_flatten_forms = move |_| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("flattened").await {
                Ok(out) => match tauri_api::flatten_pdf(&path, &out).await {
                    Ok(count) => on_apply_edit.run(AppliedEdit {
                        tab_id: src_tab_id,
                        source_path: path,
                        new_path: out,
                        label: i18n.tf(
                            "studio.status.flattened_pdf",
                            "Flattened {count} form/markup item(s)",
                            &[("count", &count.to_string())],
                        ),
                    }),
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_save_text_block = move |delete_block: bool| {
        let Some(block) = selected_text_block.get_untracked() else {
            return;
        };
        let pos_override = edit_block_pos_override.get_untracked();
        set_selected_text_block.set(None);
        set_edit_block_pos_override.set(None);
        set_popover_offset.set((0.0, 0.0));
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let page = current_source_page.get_untracked();
        let new_text = if delete_block {
            String::new()
        } else {
            edit_block_value.get_untracked()
        };
        let size_val = edit_block_font_size.get_untracked();
        let new_size = if delete_block || (size_val - block.font_size).abs() < 0.05 {
            None
        } else {
            Some(size_val)
        };
        let fam_val = edit_block_font_family.get_untracked();
        let font_family = if delete_block || fam_val == "original" {
            None
        } else {
            Some(fam_val)
        };
        let orig_hex = rgb_to_hex(block.color);
        let cur_hex = edit_block_color_hex.get_untracked();
        let new_color = if delete_block || cur_hex.eq_ignore_ascii_case(&orig_hex) {
            None
        } else {
            hex_to_rgb(&cur_hex)
        };
        let bold_val = edit_block_bold.get_untracked();
        let italic_val = edit_block_italic.get_untracked();
        let underline_val = !delete_block && edit_block_underline.get_untracked();
        let strike_val = !delete_block && edit_block_strikethrough.get_untracked();
        let align_val = if delete_block || !edit_block_align_explicit.get_untracked() {
            None
        } else {
            Some(edit_block_align.get_untracked())
        };
        let hl_rgb = if delete_block {
            None
        } else {
            edit_block_highlight
                .get_untracked()
                .and_then(|h| hex_to_rgb(&h))
        };
        let script_val = if delete_block {
            None
        } else {
            Some(edit_block_script.get_untracked())
        };
        let letter_sp = edit_block_letter_spacing.get_untracked();
        let line_ht = edit_block_line_height.get_untracked();
        if right_tab.get_untracked() == Some(RightDrawerTab::TextEdit) {
            set_right_tab.set(None);
        }
        let (new_x, new_y) = if delete_block {
            (None, None)
        } else if let Some((nx, ny)) = pos_override {
            (Some(nx), Some(ny))
        } else {
            (None, None)
        };
        let label = if delete_block {
            i18n.t("studio.status.deleted_text", "Deleted text from PDF")
        } else {
            i18n.t(
                "studio.status.edited_text",
                "Edited text directly inside PDF",
            )
        };
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("edit-text").await {
                Ok(out) => match tauri_api::edit_text_block(
                    &path,
                    page,
                    block.op_index,
                    &new_text,
                    new_size,
                    font_family.as_deref(),
                    new_x,
                    new_y,
                    new_color,
                    Some(bold_val),
                    Some(italic_val),
                    underline_val,
                    strike_val,
                    align_val.as_deref(),
                    hl_rgb,
                    script_val.as_deref(),
                    letter_sp,
                    line_ht,
                    &out,
                )
                .await
                {
                    Ok(()) => on_apply_edit.run(AppliedEdit {
                        tab_id: src_tab_id,
                        source_path: path,
                        new_path: out,
                        label: label.clone(),
                    }),
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_find_replace = move |_| {
        let find = find_text_val.get_untracked();
        if find.trim().is_empty() {
            return;
        }
        let replace = replace_text_val.get_untracked();
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("fnr").await {
                Ok(out) => {
                    match tauri_api::find_replace_text(&path, &find, &replace, None, &out).await {
                        Ok(count) => on_apply_edit.run(AppliedEdit {
                            tab_id: src_tab_id,
                            source_path: path,
                            new_path: out,
                            label: i18n.tf(
                                "studio.status.replaced",
                                "Replaced {count} occurrence(s) in place",
                                &[("count", &count.to_string())],
                            ),
                        }),
                        Err(err) => on_status.run((StatusKind::Err, err)),
                    }
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_replace_image = move |_| {
        let Some(target) = selected_image_block.get_untracked() else {
            return;
        };
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let page = current_source_page.get_untracked();
        wasm_bindgen_futures::spawn_local(async move {
            let Some(img_path) = tauri_api::pick_single_image().await else {
                return;
            };
            set_selected_image_block.try_set(None);
            set_selected_object.try_set(None);
            set_busy.try_set(true);
            match tauri_api::create_temp_output("replace-img").await {
                Ok(out) => match tauri_api::replace_pdf_image(
                    &path,
                    page,
                    &target.xobject_name,
                    &img_path,
                    &out,
                )
                .await
                {
                    Ok(()) => on_apply_edit.run(AppliedEdit {
                        tab_id: src_tab_id,
                        source_path: path,
                        new_path: out,
                        label: i18n.tf(
                            "studio.status.replaced_image",
                            "Replaced embedded image ({name})",
                            &[("name", &target.xobject_name)],
                        ),
                    }),
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_rotate_image = move |degrees: i32| {
        let Some(target) = selected_image_block.get_untracked() else {
            return;
        };
        set_selected_image_block.set(None);
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let page = current_source_page.get_untracked();
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("rotate-img").await {
                Ok(out) => {
                    match tauri_api::rotate_pdf_image(&path, page, target.op_index, degrees, &out)
                        .await
                    {
                        Ok(()) => on_apply_edit.run(AppliedEdit {
                            tab_id: src_tab_id,
                            source_path: path,
                            new_path: out,
                            label: i18n.tf(
                                "studio.status.rotated_image",
                                "Rotated embedded image ({name})",
                                &[("name", &target.xobject_name)],
                            ),
                        }),
                        Err(err) => on_status.run((StatusKind::Err, err)),
                    }
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_delete_image = move |_| {
        let Some(target) = selected_image_block.get_untracked() else {
            return;
        };
        set_selected_image_block.set(None);
        set_selected_object.set(None);
        set_object_drag.set(None);
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let page = current_source_page.get_untracked();
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("delete-img").await {
                Ok(out) => {
                    match tauri_api::delete_pdf_image(&path, page, target.op_index, &out).await {
                        Ok(()) => on_apply_edit.run(AppliedEdit {
                            tab_id: src_tab_id,
                            source_path: path,
                            new_path: out,
                            label: i18n.tf(
                                "studio.status.deleted_image",
                                "Deleted embedded image ({name})",
                                &[("name", &target.xobject_name)],
                            ),
                        }),
                        Err(err) => on_status.run((StatusKind::Err, err)),
                    }
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_apply_interactive = move |_| {
        let mode = quick_mode.get_untracked();
        if mode == QuickMode::Draw {
            // Drawing goes on; the strokes are written meanwhile.
            on_commit_ink.run(());
            return;
        }
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let page = current_source_page.get_untracked();
        let rect = overlay_rect.get_untracked();
        let sig = pending_sig.get_untracked();
        let ins_img = pending_insert_image.get_untracked();
        let txt = text_draft.get_untracked();
        let tpos = text_pos.get_untracked();
        let tsize = text_size.get_untracked();
        let tfam = text_family.get_untracked();
        let tbold = text_bold.get_untracked();
        let titalic = text_italic.get_untracked();
        let tunder = text_underline.get_untracked();
        let tstrike = text_strikethrough.get_untracked();
        let tcolor = hex_to_rgb(&text_color_hex.get_untracked()).unwrap_or_default();
        let talign = text_align.get_untracked();
        let thl = text_highlight.get_untracked().and_then(|h| hex_to_rgb(&h));
        let tscript = text_script.get_untracked();
        let s_scope = sig_scope.get_untracked();
        let s_range = sig_range_input.get_untracked();
        let total_pages = tab.with_untracked(|t| t.meta.page_count);
        let comment = note_comment.get_untracked();
        let npos = note_pos.get_untracked();
        let preset = STAMP_PRESETS[stamp_index.get_untracked().min(STAMP_PRESETS.len() - 1)];
        let region_hl = hex_to_rgb(&region_highlight_hex.get_untracked()).unwrap_or(RgbColor {
            r: 1.0,
            g: 0.88,
            b: 0.15,
        });

        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output(mode.label()).await {
                Ok(out) => {
                    let res: Result<(), String> = match mode {
                        QuickMode::Sign => {
                            if let Some(png) = sig {
                                match parse_sig_pages(&s_scope, &s_range, page, total_pages) {
                                    Ok(target_pages) => {
                                        tauri_api::stamp_signature_pages(
                                            &path,
                                            page,
                                            Some(target_pages),
                                            &png,
                                            rect,
                                            &out,
                                        )
                                        .await
                                    }
                                    Err(err) => Err(err),
                                }
                            } else {
                                Err(i18n.t("studio.status.no_sig", "No signature created yet."))
                            }
                        }
                        QuickMode::InsertImage => {
                            if let Some(img_path) = ins_img {
                                tauri_api::insert_image_on_page(&path, page, &img_path, rect, &out)
                                    .await
                            } else {
                                Err(i18n.t("studio.status.no_img", "No image selected."))
                            }
                        }
                        QuickMode::Text => {
                            tauri_api::add_text(
                                &path,
                                page,
                                &txt,
                                tpos.x,
                                tpos.y,
                                tsize,
                                &tfam,
                                tbold,
                                titalic,
                                tunder,
                                tstrike,
                                tcolor,
                                Some(talign.as_str()),
                                thl,
                                Some(tscript.as_str()),
                                0.0,
                                1.28,
                                &out,
                            )
                            .await
                        }
                        QuickMode::Comment => {
                            let author_pref = home_prefs.get_untracked().annotation_author;
                            let author = if author_pref.trim().is_empty() {
                                "Paperbat User"
                            } else {
                                author_pref.trim()
                            };
                            tauri_api::add_sticky_note(
                                &path, page, author, &comment, npos.x, npos.y, &out,
                            )
                            .await
                        }
                        QuickMode::Highlight => {
                            tauri_api::add_highlight(&path, page, rect, region_hl, &out).await
                        }
                        QuickMode::Redact => tauri_api::add_redact(&path, page, rect, &out).await,
                        QuickMode::Stamp => {
                            tauri_api::add_stamp(
                                &path,
                                page,
                                preset.label,
                                rect,
                                preset.color,
                                &out,
                            )
                            .await
                        }
                        QuickMode::Select
                        | QuickMode::Hand
                        | QuickMode::EditContent
                        | QuickMode::Draw
                        | QuickMode::CertSign => Ok(()),
                    };
                    match res {
                        Ok(()) => {
                            on_apply_edit.run(AppliedEdit {
                                tab_id: src_tab_id,
                                source_path: path,
                                new_path: out,
                                label: i18n.tf(
                                    "studio.status.applied",
                                    "Applied {mode}",
                                    &[("mode", mode.label())],
                                ),
                            });
                            set_pending_sig.try_set(None);
                            set_pending_sig_aspect.try_set(None);
                            set_pending_insert_image.try_set(None);
                            set_pending_insert_image_preview.try_set(None);
                            set_pending_insert_image_aspect.try_set(None);
                            // Pasting while editing stays in the editor.
                            let next = if mode == QuickMode::InsertImage {
                                image_return_mode
                                    .try_get_value()
                                    .unwrap_or(QuickMode::Select)
                            } else {
                                QuickMode::Select
                            };
                            set_quick_mode.try_set(next);
                        }
                        Err(err) => on_status.run((StatusKind::Err, err)),
                    }
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_cert_sign = move |choice: CertSignChoice| {
        let (src_tab_id, path, original) = tab.with_untracked(|t| {
            (
                t.id.clone(),
                t.meta.file_path.clone(),
                t.original_path.clone(),
            )
        });
        let field_name = cert_field.get_untracked();
        let request = tauri_api::CertSignRequest {
            page: current_source_page.get_untracked(),
            rect: (field_name.is_none() && choice.appearance != Appearance::Invisible)
                .then(|| overlay_rect.get_untracked()),
            field_name,
            reason: choice.reason,
            location: choice.location,
            contact: choice.contact,
            image_base64: (choice.appearance != Appearance::Invisible)
                .then(|| cert_image.get_untracked())
                .flatten(),
            show_details: choice.appearance == Appearance::Full,
            labels: choice.labels,
            lock_document: choice.lock_document,
            // JavaScript counts minutes behind UTC, PDF counts minutes ahead of it.
            utc_offset_minutes: -(js_sys::Date::new_0().get_timezone_offset() as i32),
        };
        set_busy.set(true);
        cert_error.set(None);
        wasm_bindgen_futures::spawn_local(async move {
            let signed = match tauri_api::create_temp_output("signed").await {
                Ok(out) => tauri_api::sign_with_certificate(
                    &path,
                    &choice.id_path,
                    &choice.password,
                    &request,
                    &out,
                )
                .await
                .map(|_| out),
                Err(err) => Err(err),
            };
            set_busy.try_set(false);
            match signed {
                Ok(out) => {
                    cert_modal_open.try_set(false);
                    set_quick_mode.try_set(QuickMode::Select);
                    let dest = tauri_api::pick_save_pdf(&signed_copy_path(&original)).await;
                    on_signed.run(AppliedSignature {
                        tab_id: src_tab_id,
                        source_path: path,
                        new_path: out,
                        dest,
                    });
                    set_right_tab.try_set(Some(RightDrawerTab::Signatures));
                }
                Err(err) => {
                    cert_error.try_set(Some(err));
                }
            }
        });
    };

    let handle_sanitize = move |_| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("sanitize").await {
                Ok(out) => match tauri_api::sanitize_pdf_deep(&path, &out).await {
                    Ok(rep) => on_apply_edit.run(AppliedEdit {
                        tab_id: src_tab_id,
                        source_path: path,
                        new_path: out,
                        label: i18n.tf(
                            "studio.status.sanitized_deep",
                            "Deep sanitized PDF ({count} hidden item(s) removed)",
                            &[("count", &rep.total_removed.to_string())],
                        ),
                    }),
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_crop = move |_| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let pct = crop_margin_pct.get_untracked();
        let frac = pct as f32 / 100.0;
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("crop").await {
                Ok(out) => match tauri_api::crop_pages(
                    &path,
                    CropMargins {
                        top: frac,
                        bottom: frac,
                        left: frac,
                        right: frac,
                    },
                    &out,
                )
                .await
                {
                    Ok(_) => on_apply_edit.run(AppliedEdit {
                        tab_id: src_tab_id,
                        source_path: path,
                        new_path: out,
                        label: i18n.tf(
                            "studio.status.cropped",
                            "Cropped margins by {pct}%",
                            &[("pct", &pct.to_string())],
                        ),
                    }),
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_resize_pages = move |_| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let preset = resize_preset.get_untracked();
        let scale = resize_scale_content.get_untracked();
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("resize").await {
                Ok(out) => match tauri_api::resize_pages(&path, &preset, scale, &out).await {
                    Ok(count) => {
                        let preset_label = preset.to_ascii_uppercase();
                        on_apply_edit.run(AppliedEdit {
                            tab_id: src_tab_id,
                            source_path: path,
                            new_path: out,
                            label: i18n.tf(
                                "studio.status.resized_pages",
                                "Resized {count} page(s) to {preset}",
                                &[("count", &count.to_string()), ("preset", &preset_label)],
                            ),
                        });
                    }
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_bates = move |_| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let hdr = header_text.get_untracked();
        let ftr = footer_text.get_untracked();
        let bates = bates_prefix.get_untracked();
        let cfg = HeaderFooterConfig {
            header_text: (!hdr.trim().is_empty()).then(|| hdr.trim().to_string()),
            footer_text: (!ftr.trim().is_empty()).then(|| ftr.trim().to_string()),
            include_page_numbers: include_page_nums.get_untracked(),
            bates_prefix: (!bates.trim().is_empty()).then(|| bates.trim().to_string()),
            bates_start: 1,
            font_size: 9.5,
        };
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("bates").await {
                Ok(out) => match tauri_api::add_header_footer_bates(&path, &cfg, &out).await {
                    Ok(_) => on_apply_edit.run(AppliedEdit {
                        tab_id: src_tab_id,
                        source_path: path,
                        new_path: out,
                        label: i18n.t(
                            "studio.status.bates",
                            "Applied headers, footers & Bates numbering",
                        ),
                    }),
                    Err(err) => on_status.run((StatusKind::Err, err)),
                },
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_watermark = move |_| {
        let (src_tab_id, path) = tab.with_untracked(|t| (t.id.clone(), t.meta.file_path.clone()));
        let text = watermark_text.get_untracked();
        let opacity = watermark_opacity.get_untracked();
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_temp_output("watermark").await {
                Ok(out) => {
                    match tauri_api::add_watermark(&path, &text, opacity, 56.0, &out).await {
                        Ok(_) => on_apply_edit.run(AppliedEdit {
                            tab_id: src_tab_id,
                            source_path: path,
                            new_path: out,
                            label: i18n
                                .t("studio.status.watermarked", "Added watermark to all pages"),
                        }),
                        Err(err) => on_status.run((StatusKind::Err, err)),
                    }
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.try_set(false);
        });
    };

    let handle_protect_or_unlock = move |_| {
        let pw = password_input.get_untracked();
        if pw.is_empty() {
            return;
        }
        let is_protect = active_tool.get_untracked() == Some(StudioToolId::Protect);
        let (src_tab_id, path, file_name) = tab.with_untracked(|t| {
            (
                t.id.clone(),
                t.meta.file_path.clone(),
                t.meta.file_name.clone(),
            )
        });
        let default_name = if is_protect {
            format!("protected-{file_name}")
        } else {
            format!("unlocked-{file_name}")
        };
        wasm_bindgen_futures::spawn_local(async move {
            let Some(out) = tauri_api::pick_save_pdf(&default_name).await else {
                return;
            };
            set_busy.try_set(true);
            if is_protect {
                let owner_pw = owner_password_input.get_untracked();
                let owner_opt = (!owner_pw.trim().is_empty()).then_some(owner_pw);
                let perms = ProtectPermissions {
                    allow_printing: perm_print.get_untracked(),
                    allow_high_quality_printing: perm_print.get_untracked()
                        && perm_hq_print.get_untracked(),
                    allow_copying: perm_copy.get_untracked(),
                    allow_modifying: perm_modify.get_untracked(),
                    allow_annotations: perm_annotate.get_untracked(),
                    allow_form_filling: perm_forms.get_untracked(),
                    allow_document_assembly: perm_assemble.get_untracked(),
                };
                match tauri_api::protect_pdf(&path, &pw, owner_opt.as_deref(), &perms, &out).await {
                    Ok(()) => {
                        on_status.run((
                            StatusKind::Ok,
                            i18n.tf(
                                "studio.status.encrypted",
                                "Encrypted with PDF 2.0 AES-256 -> {out}",
                                &[("out", &out)],
                            ),
                        ));
                        set_password_input.try_set(String::new());
                        set_owner_password_input.try_set(String::new());
                    }
                    Err(err) => on_status.run((StatusKind::Err, err)),
                }
            } else {
                match tauri_api::unlock_pdf(&path, &pw, &out).await {
                    Ok(()) => {
                        on_apply_edit.run(AppliedEdit {
                            tab_id: src_tab_id,
                            source_path: path,
                            new_path: out.clone(),
                            label: i18n.tf(
                                "studio.status.unlocked",
                                "Removed password -> {out}",
                                &[("out", &out)],
                            ),
                        });
                        set_password_input.try_set(String::new());
                    }
                    Err(err) => on_status.run((StatusKind::Err, err)),
                }
            }
            set_busy.try_set(false);
        });
    };

    let render_word_editor = move |tb: EditableTextBlock, is_floating: bool| {
        let left_pct = (tb.x * 100.0).clamp(2.0, 48.0);
        let top_pct = ((tb.y + tb.height) * 100.0 + 2.0).clamp(2.0, 62.0);
        let tb_reset = tb.clone();
        let orig_font_label = format!(
            "{} ({})",
            i18n.t("editor.font_original", "Original"),
            tb.font_name
        );
        let root_class = if is_floating {
            "inline-edit-popover word-editor-floating"
        } else {
            "inline-edit-popover word-editor-docked"
        };
        let root_style = move || {
            if is_floating {
                let (ox, oy) = popover_offset.get();
                format!("left:{left_pct}%;top:{top_pct}%;transform:translate({ox:.0}px,{oy:.0}px)")
            } else {
                String::new()
            }
        };
        view! {
            <div
                class=root_class
                style=root_style
                on:click=move |ev: leptos::ev::MouseEvent| ev.stop_propagation()
                on:pointerdown=move |ev: leptos::ev::PointerEvent| ev.stop_propagation()
            >
                <div
                    class="inline-edit-popover-header"
                    on:pointerdown=move |ev: leptos::ev::PointerEvent| {
                        if !is_floating {
                            return;
                        }
                        ev.stop_propagation();
                        if let Some(el) = ev.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
                            let _ = el.set_pointer_capture(ev.pointer_id());
                        }
                        let (ox, oy) = popover_offset.get_untracked();
                        popover_drag.set_value(Some((ev.client_x(), ev.client_y(), ox, oy)));
                    }
                    on:pointermove=move |ev: leptos::ev::PointerEvent| {
                        if !is_floating {
                            return;
                        }
                        if let Some((sx, sy, ox, oy)) = popover_drag.get_value() {
                            set_popover_offset.set((
                                ox + (ev.client_x() - sx) as f32,
                                oy + (ev.client_y() - sy) as f32,
                            ));
                        }
                    }
                    on:pointerup=move |ev: leptos::ev::PointerEvent| {
                        if !is_floating {
                            return;
                        }
                        if popover_drag.get_value().is_some() {
                            popover_drag.set_value(None);
                            if let Some(v) = viewer_ref.get_untracked() {
                                let vr = v.get_bounding_client_rect();
                                let cx = ev.client_x() as f64;
                                if cx <= vr.left() + 52.0 {
                                    set_dock_mode(EditDock::Left);
                                } else if cx >= vr.right() - 52.0 {
                                    set_dock_mode(EditDock::Right);
                                }
                            }
                        }
                    }
                    on:pointercancel=move |_| popover_drag.set_value(None)
                >
                    <span class="word-editor-title">{move || i18n.t("editor.title", "Edit PDF Text In-Place")}</span>
                    <div class="word-dock-btns" on:pointerdown=move |ev: leptos::ev::PointerEvent| ev.stop_propagation()>
                        <button
                            type="button"
                            class=move || if edit_dock.get() == EditDock::Left { "dock-btn active" } else { "dock-btn" }
                            title=move || i18n.t("editor.dock_left", "Dock left")
                            on:click=move |_| set_dock_mode(EditDock::Left)
                        >"◧"</button>
                        <button
                            type="button"
                            class=move || if edit_dock.get() == EditDock::Float { "dock-btn active" } else { "dock-btn" }
                            title=move || i18n.t("editor.dock_float", "Float panel")
                            on:click=move |_| set_dock_mode(EditDock::Float)
                        >"▣"</button>
                        <button
                            type="button"
                            class=move || if edit_dock.get() == EditDock::Right { "dock-btn active" } else { "dock-btn" }
                            title=move || i18n.t("editor.dock_right", "Dock right")
                            on:click=move |_| set_dock_mode(EditDock::Right)
                        >"◨"</button>
                        <button
                            type="button"
                            class="mini-btn"
                            on:click=move |_| {
                                set_selected_text_block.set(None);
                                if right_tab.get_untracked() == Some(RightDrawerTab::TextEdit) {
                                    set_right_tab.set(None);
                                }
                            }
                        >
                            {svg_icon(IC_X, 13, "currentColor")}
                        </button>
                    </div>
                </div>

                <div class="inline-edit-popover-body">
                    <textarea
                        class="inline-edit-textarea"
                        dir="auto"
                        rows="2"
                        autofocus=true
                        prop:value=move || edit_block_value.get()
                        on:input=move |ev| set_edit_block_value.set(event_target_value(&ev))
                    />

                    // Word Ribbon Row 1: Font family + Size + A^ / Av + Case (Aa) + Clear Formatting
                    <div class="word-ribbon-row">
                        <select
                            class="select word-font-select"
                            prop:value=move || edit_block_font_family.get()
                            on:change=move |ev| set_edit_block_font_family.set(event_target_value(&ev))
                        >
                            <option value="original">{orig_font_label}</option>
                            <option value="sans">{move || i18n.t("editor.font_sans", "Sans (Helvetica)")}</option>
                            <option value="serif">{move || i18n.t("editor.font_serif", "Serif (Times)")}</option>
                            <option value="mono">{move || i18n.t("editor.font_mono", "Mono (Courier)")}</option>
                            {move || {
                                let fonts = system_fonts.get();
                                if fonts.is_empty() {
                                    ().into_any()
                                } else {
                                    let grp_label = i18n.t("editor.sys_fonts", "System Fonts");
                                    view! {
                                        <optgroup label=grp_label>
                                            {fonts.into_iter().map(|f| {
                                                let val = f.family.clone();
                                                let label = f.family;
                                                view! { <option value=val>{label}</option> }
                                            }).collect_view()}
                                        </optgroup>
                                    }.into_any()
                                }
                            }}
                        </select>
                        <input
                            type="number"
                            class="input word-size-input"
                            min="3"
                            max="144"
                            step="0.5"
                            prop:value=move || format_font_size(edit_block_font_size.get())
                            on:input=move |ev| {
                                if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                    set_edit_block_font_size.set(v.clamp(3.0, 144.0));
                                }
                            }
                            title=move || i18n.t("editor.font_size", "Font size (pt)")
                        />
                        <button
                            type="button"
                            class="wb-btn"
                            title=move || i18n.t("editor.size_inc", "Increase font size")
                            on:click=move |_| set_edit_block_font_size.update(|s| *s = step_font_size(*s, true))
                        >"A^"</button>
                        <button
                            type="button"
                            class="wb-btn"
                            title=move || i18n.t("editor.size_dec", "Decrease font size")
                            on:click=move |_| set_edit_block_font_size.update(|s| *s = step_font_size(*s, false))
                        >"Av"</button>
                        <select
                            class="select word-case-select"
                            title=move || i18n.t("editor.case_label", "Change case")
                            prop:value=""
                            on:change=move |ev| {
                                let mode = event_target_value(&ev);
                                if !mode.is_empty() {
                                    set_edit_block_value.update(|v| *v = transform_case(v, &mode));
                                }
                            }
                        >
                            <option value="">"Aa"</option>
                            <option value="sentence">{move || i18n.t("editor.case_sentence", "Sentence case")}</option>
                            <option value="lower">{move || i18n.t("editor.case_lower", "lowercase")}</option>
                            <option value="upper">{move || i18n.t("editor.case_upper", "UPPERCASE")}</option>
                            <option value="title">{move || i18n.t("editor.case_title", "Capitalize Each Word")}</option>
                            <option value="toggle">{move || i18n.t("editor.case_toggle", "tOGGLE cASE")}</option>
                        </select>
                        <button
                            type="button"
                            class="wb-btn"
                            title=move || i18n.t("editor.clear_fmt", "Clear formatting")
                            on:click=move |_| {
                                set_edit_block_bold.set(false);
                                set_edit_block_italic.set(false);
                                set_edit_block_underline.set(false);
                                set_edit_block_strikethrough.set(false);
                                set_edit_block_script.set("normal".to_string());
                                set_edit_block_highlight.set(None);
                                set_edit_block_letter_spacing.set(0.0);
                                set_edit_block_line_height.set(1.2);
                                set_edit_block_color_hex.set("#111111".to_string());
                            }
                        >"A✕"</button>
                    </div>

                    // Word Ribbon Row 2: B I U S x2 x^2 + Text Color
                    <div class="word-ribbon-row">
                        <button
                            type="button"
                            class=move || if edit_block_bold.get() { "wb-btn active" } else { "wb-btn" }
                            style="font-weight:800"
                            title=move || i18n.t("editor.bold", "Bold")
                            on:click=move |_| set_edit_block_bold.update(|b| *b = !*b)
                        >"B"</button>
                        <button
                            type="button"
                            class=move || if edit_block_italic.get() { "wb-btn active" } else { "wb-btn" }
                            style="font-style:italic;font-family:Georgia,serif"
                            title=move || i18n.t("editor.italic", "Italic")
                            on:click=move |_| set_edit_block_italic.update(|b| *b = !*b)
                        >"I"</button>
                        <button
                            type="button"
                            class=move || if edit_block_underline.get() { "wb-btn active" } else { "wb-btn" }
                            style="text-decoration:underline"
                            title=move || i18n.t("editor.underline", "Underline")
                            on:click=move |_| set_edit_block_underline.update(|b| *b = !*b)
                        >"U"</button>
                        <button
                            type="button"
                            class=move || if edit_block_strikethrough.get() { "wb-btn active" } else { "wb-btn" }
                            style="text-decoration:line-through"
                            title=move || i18n.t("editor.strikethrough", "Strikethrough")
                            on:click=move |_| set_edit_block_strikethrough.update(|b| *b = !*b)
                        >"S"</button>
                        <button
                            type="button"
                            class=move || if edit_block_script.get() == "sub" { "wb-btn active" } else { "wb-btn" }
                            title=move || i18n.t("editor.sub", "Subscript")
                            on:click=move |_| set_edit_block_script.update(|s| *s = if s == "sub" { "normal".to_string() } else { "sub".to_string() })
                        >"x₂"</button>
                        <button
                            type="button"
                            class=move || if edit_block_script.get() == "sup" { "wb-btn active" } else { "wb-btn" }
                            title=move || i18n.t("editor.sup", "Superscript")
                            on:click=move |_| set_edit_block_script.update(|s| *s = if s == "sup" { "normal".to_string() } else { "sup".to_string() })
                        >"x²"</button>
                        <span class="wb-sep" />
                        <input
                            type="color"
                            class="color-picker-input"
                            title=move || i18n.t("editor.color_picker", "Text color")
                            prop:value=move || edit_block_color_hex.get()
                            on:input=move |ev| set_edit_block_color_hex.set(event_target_value(&ev))
                        />
                        {TEXT_COLORS.iter().copied().take(6).map(|c| {
                            let hex = c.css.to_string();
                            let hex_cmp = hex.clone();
                            view! {
                                <button
                                    type="button"
                                    class="wb-swatch"
                                    on:click=move |_| set_edit_block_color_hex.set(hex.clone())
                                    style=move || format!(
                                        "background:{};border-color:{}",
                                        c.css,
                                        if edit_block_color_hex.get().eq_ignore_ascii_case(&hex_cmp) { "var(--blue)" } else { "var(--border-strong)" }
                                    )
                                />
                            }
                        }).collect_view()}
                    </div>

                    // Word Ribbon Row 3: Highlight color + Clear highlight
                    <div class="word-ribbon-row">
                        <span class="wb-mini-label">{move || i18n.t("editor.highlight", "Highlight")}</span>
                        {HIGHLIGHT_SWATCHES.iter().copied().map(|hc| {
                            let h = hc.to_string();
                            let h_cmp = h.clone();
                            view! {
                                <button
                                    type="button"
                                    class="wb-swatch"
                                    style=move || format!(
                                        "background:{hc};border-color:{}",
                                        if edit_block_highlight.get().as_deref() == Some(h_cmp.as_str()) { "var(--blue)" } else { "var(--border-strong)" }
                                    )
                                    on:click=move |_| set_edit_block_highlight.set(Some(h.clone()))
                                />
                            }
                        }).collect_view()}
                        <input
                            type="color"
                            class="color-picker-input"
                            style="width:20px;height:20px"
                            title=move || i18n.t("editor.highlight_custom", "Custom highlight color")
                            prop:value=move || edit_block_highlight.get().unwrap_or_else(|| HIGHLIGHT_SWATCHES[0].to_string())
                            on:input=move |ev| set_edit_block_highlight.set(Some(event_target_value(&ev)))
                        />
                        <button
                            type="button"
                            class="wb-btn"
                            title=move || i18n.t("editor.highlight_none", "No highlight")
                            on:click=move |_| set_edit_block_highlight.set(None)
                        >"⊘"</button>
                    </div>

                    // Word Ribbon Row 4: Alignment + Lists + Indent + Spacing
                    <div class="word-ribbon-row">
                        <button
                            type="button"
                            class=move || if edit_block_align.get() == "left" { "wb-btn active" } else { "wb-btn" }
                            title=move || i18n.t("editor.align_left", "Align left")
                            on:click=move |_| {
                                set_edit_block_align.set("left".to_string());
                                set_edit_block_align_explicit.set(true);
                                set_edit_block_pos_override.set(None);
                            }
                        >"⫷"</button>
                        <button
                            type="button"
                            class=move || if edit_block_align.get() == "center" { "wb-btn active" } else { "wb-btn" }
                            title=move || i18n.t("editor.align_center", "Center")
                            on:click=move |_| {
                                set_edit_block_align.set("center".to_string());
                                set_edit_block_align_explicit.set(true);
                                set_edit_block_pos_override.set(None);
                            }
                        >"≡"</button>
                        <button
                            type="button"
                            class=move || if edit_block_align.get() == "right" { "wb-btn active" } else { "wb-btn" }
                            title=move || i18n.t("editor.align_right", "Align right")
                            on:click=move |_| {
                                set_edit_block_align.set("right".to_string());
                                set_edit_block_align_explicit.set(true);
                                set_edit_block_pos_override.set(None);
                            }
                        >"⫸"</button>
                        <button
                            type="button"
                            class=move || if edit_block_align.get() == "justify" { "wb-btn active" } else { "wb-btn" }
                            title=move || i18n.t("editor.align_justify", "Justify")
                            on:click=move |_| {
                                set_edit_block_align.set("justify".to_string());
                                set_edit_block_align_explicit.set(true);
                                set_edit_block_pos_override.set(None);
                            }
                        >"☰"</button>
                        <span class="wb-sep" />
                        <button
                            type="button"
                            class="wb-btn"
                            title=move || i18n.t("editor.bullets", "Bullet list")
                            on:click=move |_| set_edit_block_value.update(|v| *v = toggle_bullet_lines(v))
                        >"•"</button>
                        <button
                            type="button"
                            class="wb-btn"
                            title=move || i18n.t("editor.numbering", "Numbered list")
                            on:click=move |_| set_edit_block_value.update(|v| *v = toggle_numbered_lines(v))
                        >"1."</button>
                        <button
                            type="button"
                            class="wb-btn"
                            title=move || i18n.t("editor.indent_dec", "Decrease indent")
                            on:click=move |_| {
                                let (ox, oy) = edit_block_pos_override.get_untracked().unwrap_or((tb_reset.x, tb_reset.y));
                                set_edit_block_pos_override.set(Some(((ox - 0.025).clamp(0.0, 0.92), oy)));
                            }
                        >"⇤"</button>
                        <button
                            type="button"
                            class="wb-btn"
                            title=move || i18n.t("editor.indent_inc", "Increase indent")
                            on:click=move |_| {
                                let (ox, oy) = edit_block_pos_override.get_untracked().unwrap_or((tb_reset.x, tb_reset.y));
                                set_edit_block_pos_override.set(Some(((ox + 0.025).clamp(0.0, 0.92), oy)));
                            }
                        >"⇥"</button>
                    </div>

                    <div class="word-ribbon-row">
                        <span class="wb-mini-label">{move || i18n.t("editor.line_spacing", "Line")}</span>
                        <select
                            class="select"
                            style="width:66px;padding:3px 6px;font-size:11.5px"
                            prop:value=move || format!("{:.2}", edit_block_line_height.get())
                            on:change=move |ev| {
                                if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                    set_edit_block_line_height.set(v.clamp(0.8, 3.0));
                                }
                            }
                        >
                            <option value="1.00">"1.0"</option>
                            <option value="1.15">"1.15"</option>
                            <option value="1.20">"1.2"</option>
                            <option value="1.50">"1.5"</option>
                            <option value="2.00">"2.0"</option>
                        </select>
                        <span class="wb-mini-label" style="margin-left:4px">{move || i18n.t("editor.letter_spacing", "Spacing")}</span>
                        <input
                            type="number"
                            class="input"
                            style="width:58px;padding:3px 6px;font-size:11.5px"
                            min="-2"
                            max="12"
                            step="0.2"
                            prop:value=move || format!("{:.1}", edit_block_letter_spacing.get())
                            on:input=move |ev| {
                                if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                    set_edit_block_letter_spacing.set(v.clamp(-2.0, 12.0));
                                }
                            }
                        />
                        <button
                            type="button"
                            class="btn btn-sm"
                            style="margin-left:auto"
                            on:click=move |_| {
                                set_edit_block_font_size.set(tb_reset.font_size);
                                set_edit_block_font_family.set("original".to_string());
                                set_edit_block_bold.set(tb_reset.is_bold);
                                set_edit_block_italic.set(tb_reset.is_italic);
                                set_edit_block_underline.set(false);
                                set_edit_block_strikethrough.set(false);
                                set_edit_block_color_hex.set(rgb_to_hex(tb_reset.color));
                                set_edit_block_align.set(if tb_reset.detected_align.is_empty() { "left".to_string() } else { tb_reset.detected_align.clone() });
                                set_edit_block_align_explicit.set(false);
                                set_edit_block_highlight.set(None);
                                set_edit_block_script.set("normal".to_string());
                                set_edit_block_letter_spacing.set(0.0);
                                set_edit_block_line_height.set(1.2);
                                set_edit_block_pos_override.set(None);
                            }
                        >
                            {move || i18n.t("editor.reset", "Reset")}
                        </button>
                    </div>
                </div>

                <div class="inline-edit-popover-footer">
                    <button
                        type="button"
                        class="btn btn-danger"
                        disabled=move || busy.get()
                        on:click=move |_| handle_save_text_block(true)
                    >
                        {svg_icon(IC_TRASH, 12, "currentColor")}
                        " " {move || i18n.t("editor.delete", "Delete")}
                    </button>
                    <button
                        type="button"
                        class="btn btn-primary"
                        disabled=move || busy.get()
                        on:click=move |_| handle_save_text_block(false)
                    >
                        {svg_icon(IC_CHECK, 12, "currentColor")}
                        " " {move || i18n.t("studio.apply_live", "Apply Live")}
                    </button>
                </div>
            </div>
        }
    };

    view! {
        <>
            // 1. Secondary Sub-Nav Bar (Document Studio Top Bar + Undo/Redo/Save/Print)
            <div class="studio-subbar">
                <div class="subbar-tabs">
                    <button
                        type="button"
                        class=move || if left_open.get() && active_tool.get().is_none() { "subbar-tab active" } else { "subbar-tab" }
                        on:click=move |_| {
                            set_left_open.set(true);
                            set_active_tool.set(None);
                        }
                    >
                        {move || i18n.t("nav.all_tools", "All tools")}
                    </button>
                    <button
                        type="button"
                        class=move || {
                            let m = quick_mode.get();
                            if m == QuickMode::EditContent || m == QuickMode::Text || active_tool.get() == Some(StudioToolId::Edit) {
                                "subbar-tab active"
                            } else {
                                "subbar-tab"
                            }
                        }
                        on:click=move |_| {
                            set_left_open.set(true);
                            set_active_tool.set(Some(StudioToolId::Edit));
                            activate_mode(QuickMode::EditContent);
                        }
                    >
                        {move || i18n.t("studio.tab_edit", "Edit")}
                    </button>
                    <button
                        type="button"
                        class=move || if active_tool.get() == Some(StudioToolId::Export) { "subbar-tab active" } else { "subbar-tab" }
                        on:click=move |_| {
                            set_left_open.set(true);
                            set_active_tool.set(Some(StudioToolId::Export));
                        }
                    >
                        {move || i18n.t("studio.tab_convert", "Convert")}
                    </button>
                    <button
                        type="button"
                        class=move || {
                            if quick_mode.get() == QuickMode::Sign || active_tool.get() == Some(StudioToolId::Sign) {
                                "subbar-tab active"
                            } else {
                                "subbar-tab"
                            }
                        }
                        on:click=move |_| {
                            set_left_open.set(true);
                            set_active_tool.set(Some(StudioToolId::Sign));
                            activate_mode(QuickMode::Sign);
                        }
                    >
                        {move || i18n.t("studio.tab_esign", "E-Sign")}
                    </button>
                    <button
                        type="button"
                        class=move || if organize_grid_open.get() { "subbar-tab active" } else { "subbar-tab" }
                        on:click=move |_| set_organize_grid_open.set(true)
                    >
                        {move || i18n.t("studio.tab_organize", "Organize")}
                    </button>
                </div>

                <div class="subbar-right">
                    <form class="find-inline" on:submit=handle_run_search>
                        {svg_icon(IC_SEARCH, 13, "var(--text-muted)")}
                        <input
                            node_ref=search_input_ref
                            dir="auto"
                            prop:value=move || search_query.get()
                            on:input=move |ev| {
                                let query = event_target_value(&ev);
                                let emptied = query.trim().is_empty();
                                set_search_query.set(query);
                                if emptied {
                                    // Emptying the find box ends the search and closes its panel.
                                    set_search_hits.set(Vec::new());
                                    set_right_tab.update(|t| {
                                        if *t == Some(RightDrawerTab::Search) {
                                            *t = None;
                                        }
                                    });
                                }
                            }
                            on:keydown=move |ev: leptos::ev::KeyboardEvent| {
                                if ev.key() == "Escape" {
                                    ev.prevent_default();
                                    ev.stop_propagation();
                                    set_search_query.set(String::new());
                                    set_search_hits.set(Vec::new());
                                    set_right_tab.update(|t| {
                                        if *t == Some(RightDrawerTab::Search) {
                                            *t = None;
                                        }
                                    });
                                    if let Some(el) = search_input_ref.get_untracked() {
                                        let _ = el.blur();
                                    }
                                }
                            }
                            placeholder=move || i18n.t("studio.find_placeholder", "Find text (Ctrl+F)")
                        />
                    </form>

                    <button
                        type="button"
                        class="rail-btn"
                        data-keeps-ink="true"
                        disabled=move || (tab.with(|t| t.undo_stack.is_empty()) && !ink.can_undo()) || busy.get()
                        title=move || i18n.t("studio.undo_title", "Undo (Ctrl+Z)")
                        on:click=move |_| on_undo.run(())
                    >
                        {svg_icon(IC_UNDO, 15, "currentColor")}
                    </button>
                    <button
                        type="button"
                        class="rail-btn"
                        data-keeps-ink="true"
                        disabled=move || (tab.with(|t| t.redo_stack.is_empty()) && !ink.can_redo()) || busy.get()
                        title=move || i18n.t("studio.redo_title", "Redo (Ctrl+Y)")
                        on:click=move |_| on_redo.run(())
                    >
                        {svg_icon(IC_REDO, 15, "currentColor")}
                    </button>

                    <Show when=move || dirty_order.get()>
                        <button
                            type="button"
                            class="btn btn-primary"
                            disabled=move || busy.get()
                            on:click=move |_| handle_save_organized_live()
                        >
                            {svg_icon(IC_CHECK, 13, "currentColor")}
                            " " {move || i18n.t("studio.apply_order", "Apply Page Order")}
                        </button>
                    </Show>

                    <button
                        type="button"
                        class=move || {
                            if dirty_order.get()
                                || ink.is_unsaved()
                                || tab.with(|t| {
                                    t.dirty || t.original_path.contains("paperbat-session-")
                                })
                            {
                                "btn btn-primary"
                            } else {
                                "btn"
                            }
                        }
                        disabled=move || busy.get()
                        on:click=move |_| on_save.run(())
                        title=move || i18n.t("studio.save_title", "Save to file (Ctrl+S)")
                    >
                        {svg_icon(IC_SAVE, 13, "currentColor")}
                        " " {move || {
                            if dirty_order.get()
                                || ink.is_unsaved()
                                || tab.with(|t| {
                                    t.dirty || t.original_path.contains("paperbat-session-")
                                })
                            {
                                i18n.t("studio.save_dirty", "Save*")
                            } else {
                                i18n.t("studio.save", "Save")
                            }
                        }}
                    </button>
                    <button
                        type="button"
                        class="rail-btn"
                        disabled=move || busy.get()
                        on:click=move |_| on_save_as.run(())
                        title=move || i18n.t("studio.save_as_title", "Save As… (Ctrl+Shift+S)")
                    >
                        {svg_icon(IC_DOWNLOAD, 15, "currentColor")}
                    </button>
                    <button
                        type="button"
                        class="rail-btn"
                        title=move || i18n.t("studio.print_title", "Print (Ctrl+P)")
                        on:click=move |_| open_print_modal()
                    >
                        {svg_icon(IC_PRINT, 15, "currentColor")}
                    </button>
                    <button
                        type="button"
                        class="summary-pill-btn"
                        disabled=move || busy.get()
                        on:click=move |_| set_right_tab.set(Some(RightDrawerTab::Summary))
                    >
                        {svg_icon(IC_SPARKLES, 13, "currentColor")}
                        " " {move || i18n.t("studio.quick_summary", "Quick Summary")}
                    </button>
                </div>
            </div>

            // Main 4-Zone Document Studio
            <div class="studio-body">
                // 2. Left All Tools Drawer (resizable)
                <Show when=move || left_open.get()>
                    <aside
                        class=move || {
                            if comments_panel_open.get() {
                                "all-tools-drawer comments-mode"
                            } else {
                                "all-tools-drawer"
                            }
                        }
                        style=move || format!("width:{}px", left_drawer_w.get().round() as i32)
                    >
                        <div class="drawer-header">
                            <span>{move || i18n.t("nav.all_tools", "All tools")}</span>
                            <div style="display:flex;align-items:center;gap:6px">
                                <button
                                    type="button"
                                    class=move || if comments_panel_open.get() { "btn btn-sm btn-primary" } else { "btn btn-sm" }
                                    style="font-size:11px;padding:2px 7px;height:22px"
                                    title=move || i18n.t("studio.comments.toggle_title", "Toggle document comments & drawings list")
                                    on:click=move |_| set_comments_panel_open.update(|v| *v = !*v)
                                >
                                    {move || format!(
                                        "{} ({})",
                                        i18n.t("studio.comments.title", "Comments"),
                                        annotations.with(Vec::len)
                                    )}
                                </button>
                                <button
                                    type="button"
                                    class="mini-btn"
                                    on:click=move |_| set_left_open.set(false)
                                >
                                    {svg_icon(IC_X, 15, "currentColor")}
                                </button>
                            </div>
                        </div>

                        <div class="drawer-tools-pane">
                        <div class="drawer-scroll">
                            {move || {
                                if edit_dock.get() == EditDock::Left {
                                    selected_text_block.get().map(|tb| render_word_editor(tb, false)).into_any()
                                } else {
                                    ().into_any()
                                }
                            }}
                            // Group A: Summary, Export, Edit, Images, Combine, Organize, Blank, Split
                            <>
                                <button
                                    type="button"
                                    class="tool-row"
                                    on:click=move |_| set_right_tab.set(Some(RightDrawerTab::Summary))
                                >
                                    {svg_icon(IC_SPARKLES, 16, "#c084fc")}
                                    " " {move || i18n.t("tools.summary.label", "Document Summary")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if active_tool.get() == Some(StudioToolId::Export) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| set_active_tool.set(Some(StudioToolId::Export))
                                >
                                    {svg_icon(IC_EXPORT, 16, "#f43f5e")}
                                    " " {move || i18n.t("studio.tool_export", "Export (Word / MD / PNG)")}
                                </button>
                                <button
                                    type="button"
                                    class=move || {
                                        if active_tool.get() == Some(StudioToolId::Edit) || quick_mode.get() == QuickMode::EditContent {
                                            "tool-row active"
                                        } else {
                                            "tool-row"
                                        }
                                    }
                                    on:click=move |_| {
                                        set_active_tool.set(Some(StudioToolId::Edit));
                                        activate_mode(QuickMode::EditContent);
                                    }
                                >
                                    {svg_icon(IC_EDIT, 16, "#38bdf8")}
                                    " " {move || i18n.t("studio.tool_edit", "Edit PDF (Text & Images)")}
                                </button>
                                <button
                                    type="button"
                                    class="tool-row"
                                    on:click=handle_start_insert_image
                                >
                                    {svg_icon(IC_IMAGE, 16, "#34d399")}
                                    " " {move || i18n.t("studio.tool_insert_image", "Insert Image onto Page")}
                                </button>
                                <button type="button" class="tool-row" on:click=move |_| paste_image()>
                                    {svg_icon(IC_IMAGE, 16, "#34d399")}
                                    " " {move || i18n.t("studio.tool_paste_image", "Paste Image (Ctrl+V)")}
                                </button>
                                <button
                                    type="button"
                                    class="tool-row"
                                    on:click=handle_images_to_pdf
                                >
                                    {svg_icon(IC_PLUS, 16, "#fb7185")}
                                    " " {move || i18n.t("studio.tool_images_to_pdf", "Create PDF from Images")}
                                </button>
                                <button
                                    type="button"
                                    class="tool-row"
                                    on:click=handle_merge
                                >
                                    {svg_icon(IC_LAYERS, 16, "#f97316")}
                                    " " {move || i18n.t("tools.combine.label", "Combine files (Merge)")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if active_tool.get() == Some(StudioToolId::Organize) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| {
                                        set_active_tool.set(Some(StudioToolId::Organize));
                                        set_organize_grid_open.set(true);
                                    }
                                >
                                    {svg_icon(IC_GRID, 16, "#60a5fa")}
                                    " " {move || i18n.t("tools.organize.label", "Organize Pages Grid")}
                                </button>
                                <button
                                    type="button"
                                    class="tool-row"
                                    on:click=move |_| handle_insert_blank_page(current_source_page.get_untracked())
                                >
                                    {svg_icon(IC_FILE, 16, "#38bdf8")}
                                    " " {move || i18n.t("tools.insert_blank.label", "Insert Blank Page")}
                                </button>
                                <button
                                    type="button"
                                    class="tool-row"
                                    on:click=move |_| handle_insert_from_file(current_source_page.get_untracked())
                                >
                                    {svg_icon(IC_FILE_PLUS, 16, "#818cf8")}
                                    " " {move || i18n.t("studio.tool_insert_from_file", "Insert Pages from File")}
                                </button>
                                <button
                                    type="button"
                                    class="tool-row"
                                    on:click=move |_| handle_scan_insert_page(current_source_page.get_untracked())
                                >
                                    {svg_icon(IC_SCANNER, 16, "#06b6d4")}
                                    " " {move || i18n.t("studio.tool_scan_page", "Scan Page into PDF")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if active_tool.get() == Some(StudioToolId::Ocr) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| set_active_tool.set(Some(StudioToolId::Ocr))
                                >
                                    {svg_icon(IC_SEARCH, 16, "#0ea5e9")}
                                    " " {move || i18n.t("studio.tool_ocr", "Recognize Text (Offline OCR)")}
                                </button>
                            </>

                            // Group B: Split/Burst, Comment, Draw, Sign, Forms, Compress, Crop, Bates
                            <>
                                <button
                                    type="button"
                                    class=move || if active_tool.get() == Some(StudioToolId::Burst) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| set_active_tool.set(Some(StudioToolId::Burst))
                                >
                                    {svg_icon(IC_SCISSORS, 16, "#fb923c")}
                                    " " {move || i18n.t("studio.tool_split", "Split / Burst Chunks")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if quick_mode.get() == QuickMode::Comment { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| activate_mode(QuickMode::Comment)
                                >
                                    {svg_icon(IC_COMMENT, 16, "#facc15")}
                                    " " {move || i18n.t("studio.tool_comment", "Add Comment (Sticky Note)")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if quick_mode.get() == QuickMode::Draw { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| activate_mode(QuickMode::Draw)
                                >
                                    {svg_icon(IC_PEN, 16, "#fb7185")}
                                    " " {move || i18n.t("studio.tool_draw", "Freehand Draw (Ink)")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if active_tool.get() == Some(StudioToolId::Sign) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| {
                                        set_active_tool.set(Some(StudioToolId::Sign));
                                        activate_mode(QuickMode::Sign);
                                    }
                                >
                                    {svg_icon(IC_PEN, 16, "#a78bfa")}
                                    " " {move || i18n.t("tools.sign.label", "Fill & Sign")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if quick_mode.get() == QuickMode::CertSign { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| {
                                        set_active_tool.set(Some(StudioToolId::CertSign));
                                        activate_mode(QuickMode::CertSign);
                                    }
                                >
                                    {svg_icon(IC_SHIELD, 16, "#22c55e")}
                                    " " {move || i18n.t("tools.cert_sign.label", "Sign with Certificate")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if right_tab.get() == Some(RightDrawerTab::Signatures) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| {
                                        set_signatures_info.set(None);
                                        set_right_tab.set(Some(RightDrawerTab::Signatures));
                                    }
                                >
                                    {svg_icon(IC_SHIELD, 16, "#34d399")}
                                    " " {move || i18n.t("studio.tool_sig_inspect", "Signature Properties")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if right_tab.get() == Some(RightDrawerTab::Forms) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| set_right_tab.set(Some(RightDrawerTab::Forms))
                                >
                                    {svg_icon(IC_CLIPBOARD, 16, "#22d3ee")}
                                    " " {move || i18n.t("tools.forms.label", "Fill PDF Forms")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if active_tool.get() == Some(StudioToolId::Compress) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| set_active_tool.set(Some(StudioToolId::Compress))
                                >
                                    {svg_icon(IC_COMPRESS, 16, "#fb923c")}
                                    " " {move || i18n.t("home.tile_compress", "Compress a PDF")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if active_tool.get() == Some(StudioToolId::Crop) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| set_active_tool.set(Some(StudioToolId::Crop))
                                >
                                    {svg_icon(IC_CROP, 16, "#34d399")}
                                    " " {move || i18n.t("tools.crop.label", "Crop pages")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if active_tool.get() == Some(StudioToolId::Bates) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| set_active_tool.set(Some(StudioToolId::Bates))
                                >
                                    {svg_icon(IC_HASH, 16, "#818cf8")}
                                    " " {move || i18n.t("studio.tool_bates", "Headers, Footers & Bates")}
                                </button>
                            </>

                            // Group C: Stamp, Watermark, Compare, Preflight, Protect, Unlock, Redact, Sanitize, Extract
                            <>
                                <button
                                    type="button"
                                    class=move || if active_tool.get() == Some(StudioToolId::Stamp) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| {
                                        set_active_tool.set(Some(StudioToolId::Stamp));
                                        activate_mode(QuickMode::Stamp);
                                    }
                                >
                                    {svg_icon(IC_STAMP, 16, "#4ade80")}
                                    " " {move || i18n.t("tools.stamp.label", "Add a Stamp")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if active_tool.get() == Some(StudioToolId::Watermark) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| set_active_tool.set(Some(StudioToolId::Watermark))
                                >
                                    {svg_icon(IC_DROPLET, 16, "#2dd4bf")}
                                    " " {move || i18n.t("tools.watermark.label", "Add Watermark")}
                                </button>
                                <button
                                    type="button"
                                    class="tool-row"
                                    on:click=handle_compare
                                >
                                    {svg_icon(IC_COMPARE, 16, "#f472b6")}
                                    " " {move || i18n.t("tools.compare.label", "Compare files (Visual Diff)")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if right_tab.get() == Some(RightDrawerTab::Preflight) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| set_right_tab.set(Some(RightDrawerTab::Preflight))
                                >
                                    {svg_icon(IC_SHIELD, 16, "#4ade80")}
                                    " " {move || i18n.t("tools.preflight.label", "Preflight Print Audit")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if active_tool.get() == Some(StudioToolId::Protect) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| set_active_tool.set(Some(StudioToolId::Protect))
                                >
                                    {svg_icon(IC_LOCK, 16, "#facc15")}
                                    " " {move || i18n.t("tools.protect.label", "Protect a PDF (AES-256)")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if active_tool.get() == Some(StudioToolId::Unlock) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| set_active_tool.set(Some(StudioToolId::Unlock))
                                >
                                    {svg_icon(IC_UNLOCK, 16, "#94a3b8")}
                                    " " {move || i18n.t("tools.unlock.label", "Unlock a PDF")}
                                </button>
                                <button
                                    type="button"
                                    class=move || if active_tool.get() == Some(StudioToolId::Redact) { "tool-row active" } else { "tool-row" }
                                    on:click=move |_| {
                                        set_active_tool.set(Some(StudioToolId::Redact));
                                        activate_mode(QuickMode::Redact);
                                    }
                                >
                                    {svg_icon(IC_EYE_OFF, 16, "#ef4444")}
                                    " " {move || i18n.t("studio.tool_redact", "Redact permanently")}
                                </button>
                                <button
                                    type="button"
                                    class="tool-row"
                                    on:click=handle_sanitize
                                >
                                    {svg_icon(IC_SHIELD, 16, "#f87171")}
                                    " " {move || i18n.t("tools.sanitize.label", "Sanitize Hidden Metadata")}
                                </button>
                                <button
                                    type="button"
                                    class="tool-row"
                                    on:click=handle_extract_text
                                >
                                    {svg_icon(IC_FILE, 16, "#c084fc")}
                                    " " {move || i18n.t("tools.text.label", "Extract All Text")}
                                </button>
                            </>
                        </div>

                        // Contextual inline tool configuration box
                        {move || match active_tool.get() {
                            Some(StudioToolId::Edit) => view! {
                                <div class="tool-config-box">
                                    <div style="font-size:12px;color:var(--blue);font-weight:600">
                                        {move || i18n.t("studio.edit.title", "In-Place PDF Editor")}
                                    </div>
                                    <p style="font-size:11.5px;color:var(--text-muted);line-height:1.4">
                                        {move || i18n.t("studio.edit.hint", "Click any blue text box or violet image box on the page to edit or delete directly.")}
                                    </p>
                                    <button
                                        type="button"
                                        class="btn btn-square"
                                        on:click=move |_| activate_mode(QuickMode::Text)
                                    >
                                        {svg_icon(IC_TYPE, 13, "currentColor")}
                                        " " {move || i18n.t("studio.edit.add_text", "Add New Text Box")}
                                    </button>
                                    <div style="border-top:1px solid var(--border);padding-top:8px">
                                        <label>{move || i18n.t("studio.edit.find_replace", "Find & Replace Across PDF")}</label>
                                        <input
                                            class="input"
                                            dir="auto"
                                            prop:value=move || find_text_val.get()
                                            on:input=move |ev| set_find_text_val.set(event_target_value(&ev))
                                            placeholder=move || i18n.t("studio.edit.find_placeholder", "Find existing text…")
                                            style="margin-bottom:6px"
                                        />
                                        <input
                                            class="input"
                                            dir="auto"
                                            prop:value=move || replace_text_val.get()
                                            on:input=move |ev| set_replace_text_val.set(event_target_value(&ev))
                                            placeholder=move || i18n.t("studio.edit.replace_placeholder", "Replace with…")
                                        />
                                    </div>
                                    <button
                                        type="button"
                                        class="btn btn-primary"
                                        disabled=move || busy.get() || find_text_val.get().trim().is_empty()
                                        on:click=handle_find_replace
                                    >
                                        {move || i18n.t("studio.edit.replace_all", "Replace All Live")}
                                    </button>
                                </div>
                            }.into_any(),

                            Some(StudioToolId::Export) => view! {
                                <div class="tool-config-box">
                                    <div>
                                        <label>{move || i18n.t("studio.export.format", "Export Format")}</label>
                                        <select
                                            class="select"
                                            prop:value=move || export_format.get()
                                            on:change=move |ev| set_export_format.set(event_target_value(&ev))
                                        >
                                            <option value="docx">{move || i18n.t("studio.export.docx", "Microsoft Word (.docx)")}</option>
                                            <option value="md">{move || i18n.t("studio.export.md", "Markdown (.md)")}</option>
                                            <option value="html">{move || i18n.t("studio.export.html", "Standalone Web Page (.html)")}</option>
                                            <option value="csv">{move || i18n.t("studio.export.csv", "Tables as CSV (.csv)")}</option>
                                            <option value="xlsx">{move || i18n.t("studio.export.xlsx", "Tables as Excel (.xlsx)")}</option>
                                            <option value="png">{move || i18n.t("studio.export.png", "PNG Images (150 DPI)")}</option>
                                            <option value="jpeg">{move || i18n.t("studio.export.jpeg", "JPEG Images (150 DPI)")}</option>
                                        </select>
                                    </div>
                                    <button
                                        type="button"
                                        class="btn btn-primary"
                                        disabled=move || busy.get()
                                        on:click=handle_export
                                    >
                                        {move || i18n.t("studio.export.action", "Export Now…")}
                                    </button>
                                </div>
                            }.into_any(),

                            Some(StudioToolId::Compress) => view! {
                                <div class="tool-config-box">
                                    <div>
                                        <label>{move || i18n.t("studio.compress.level", "Compression Level")}</label>
                                        <select
                                            class="select"
                                            prop:value=move || compress_preset.get()
                                            on:change=move |ev| set_compress_preset.set(event_target_value(&ev))
                                        >
                                            <option value="light">{move || i18n.t("studio.compress.light", "Light (85% JPEG, 2400px)")}</option>
                                            <option value="balanced">{move || i18n.t("studio.compress.balanced", "Balanced (68% JPEG, 1600px)")}</option>
                                            <option value="extreme">{move || i18n.t("studio.compress.extreme", "Extreme (45% JPEG, 1100px)")}</option>
                                        </select>
                                    </div>
                                    <button
                                        type="button"
                                        class="btn btn-primary"
                                        disabled=move || busy.get()
                                        on:click=handle_compress
                                    >
                                        {move || i18n.t("studio.compress.action", "Compress & Save…")}
                                    </button>
                                </div>
                            }.into_any(),

                            Some(StudioToolId::Organize) | Some(StudioToolId::Burst) => view! {
                                <div class="tool-config-box">
                                    <div>
                                        <label>{move || i18n.t("studio.split.ranges", "Extract Page Ranges")}</label>
                                        <input
                                            class="input"
                                            prop:value=move || split_spec.get()
                                            on:input=move |ev| set_split_spec.set(event_target_value(&ev))
                                            placeholder="1-3, 5"
                                        />
                                    </div>
                                    <button
                                        type="button"
                                        class="btn btn-primary"
                                        disabled=move || busy.get()
                                        on:click=handle_split
                                    >
                                        {svg_icon(IC_SCISSORS, 13, "currentColor")}
                                        " " {move || i18n.t("studio.split.extract_btn", "Extract Range…")}
                                    </button>
                                    <div style="border-top:1px solid var(--border);padding-top:8px">
                                        <label>{move || i18n.t("studio.split.burst_label", "Burst Into Chunks (Pages per file)")}</label>
                                        <input
                                            type="number"
                                            class="input"
                                            min="1"
                                            max=move || tab.with(|t| t.meta.page_count.to_string())
                                            prop:value=move || burst_size.get().to_string()
                                            on:input=move |ev| {
                                                if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                                    set_burst_size.set(v.max(1));
                                                }
                                            }
                                        />
                                    </div>
                                    <button
                                        type="button"
                                        class="btn"
                                        disabled=move || busy.get()
                                        on:click=handle_burst
                                    >
                                        {move || i18n.t("studio.split.burst_btn", "Burst to Folder…")}
                                    </button>
                                    <div style="border-top:1px solid var(--border);padding-top:8px">
                                        <label>{move || i18n.t("studio.split.bookmarks_label", "Split by Bookmarks (Chapters)")}</label>
                                        <select
                                            class="select"
                                            prop:value=move || bookmark_split_depth.get().to_string()
                                            on:change=move |ev| {
                                                if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                                    set_bookmark_split_depth.set(v);
                                                }
                                            }
                                        >
                                            <option value="0">{move || i18n.t("studio.split.bookmarks_top", "Top-level chapters (Depth 0)")}</option>
                                            <option value="1">{move || i18n.t("studio.split.bookmarks_depth1", "Chapters and sections (Depth 0-1)")}</option>
                                            <option value="2">{move || i18n.t("studio.split.bookmarks_depth2", "Up to Depth 2")}</option>
                                            <option value="99">{move || i18n.t("studio.split.bookmarks_all", "All bookmark levels")}</option>
                                        </select>
                                    </div>
                                    <button
                                        type="button"
                                        class="btn"
                                        disabled=move || busy.get()
                                        on:click=handle_split_bookmarks
                                    >
                                        {move || i18n.t("studio.split.bookmarks_btn", "Split by Bookmarks…")}
                                    </button>
                                </div>
                            }.into_any(),

                            Some(StudioToolId::Crop) => view! {
                                <div class="tool-config-box">
                                    <div>
                                        <label>{move || i18n.tf("studio.crop.label", "Trim All Margins ({pct}%)", &[("pct", &crop_margin_pct.get().to_string())])}</label>
                                        <input
                                            type="range"
                                            min="1"
                                            max="25"
                                            prop:value=move || crop_margin_pct.get().to_string()
                                            on:input=move |ev| {
                                                if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                                    set_crop_margin_pct.set(v.clamp(1, 25));
                                                }
                                            }
                                            style="width:100%"
                                        />
                                    </div>
                                    <button
                                        type="button"
                                        class="btn btn-primary"
                                        disabled=move || busy.get()
                                        on:click=handle_crop
                                    >
                                        {move || i18n.t("studio.crop.action", "Apply Crop Live")}
                                    </button>
                                    <div style="border-top:1px solid var(--border);margin-top:8px;padding-top:8px;display:flex;flex-direction:column;gap:6px">
                                        <strong style="font-size:12px">{move || i18n.t("studio.resize.title", "Resize Pages")}</strong>
                                        <label style="font-size:11px;color:var(--text-muted);display:flex;flex-direction:column;gap:3px">
                                            {move || i18n.t("studio.resize.preset", "Target page size")}
                                            <select
                                                class="select"
                                                style="width:100%"
                                                prop:value=move || resize_preset.get()
                                                on:change=move |ev| set_resize_preset.set(event_target_value(&ev))
                                            >
                                                <option value="a4">"A4 (210 x 297 mm)"</option>
                                                <option value="letter">"US Letter (8.5 x 11 in)"</option>
                                                <option value="legal">"US Legal (8.5 x 14 in)"</option>
                                                <option value="a3">"A3 (297 x 420 mm)"</option>
                                                <option value="a5">"A5 (148 x 210 mm)"</option>
                                                <option value="tabloid">"Tabloid (11 x 17 in)"</option>
                                            </select>
                                        </label>
                                        <label style="display:flex;align-items:center;gap:6px;font-size:11.5px;color:var(--text-muted);cursor:pointer">
                                            <input
                                                type="checkbox"
                                                prop:checked=move || resize_scale_content.get()
                                                on:change=move |ev| set_resize_scale_content.set(event_target_checked(&ev))
                                            />
                                            <span>{move || i18n.t("studio.resize.scale_content", "Scale content & annotations to fit")}</span>
                                        </label>
                                        <button
                                            type="button"
                                            class="btn"
                                            disabled=move || busy.get()
                                            on:click=handle_resize_pages
                                        >
                                            {move || i18n.t("studio.resize.action", "Resize Pages Live")}
                                        </button>
                                    </div>
                                </div>
                            }.into_any(),

                            Some(StudioToolId::Bates) => view! {
                                <div class="tool-config-box">
                                    <div>
                                        <label>{move || i18n.t("studio.bates.header", "Header Text")}</label>
                                        <input
                                            class="input"
                                            dir="auto"
                                            prop:value=move || header_text.get()
                                            on:input=move |ev| set_header_text.set(event_target_value(&ev))
                                            placeholder=move || i18n.t("studio.bates.header_ph", "Company / Case Title")
                                        />
                                    </div>
                                    <div>
                                        <label>{move || i18n.t("studio.bates.footer", "Footer Text")}</label>
                                        <input
                                            class="input"
                                            dir="auto"
                                            prop:value=move || footer_text.get()
                                            on:input=move |ev| set_footer_text.set(event_target_value(&ev))
                                            placeholder=move || i18n.t("studio.bates.footer_ph", "Confidential")
                                        />
                                    </div>
                                    <div>
                                        <label>{move || i18n.t("studio.bates.prefix", "Bates Prefix")}</label>
                                        <input
                                            class="input"
                                            prop:value=move || bates_prefix.get()
                                            on:input=move |ev| set_bates_prefix.set(event_target_value(&ev))
                                            placeholder="EXH-"
                                        />
                                    </div>
                                    <label style="display:flex;align-items:center;gap:6px;cursor:pointer">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || include_page_nums.get()
                                            on:change=move |ev| set_include_page_nums.set(event_target_checked(&ev))
                                        />
                                        {move || i18n.t("studio.bates.page_nums", "Include \"Page N of M\"")}
                                    </label>
                                    <button
                                        type="button"
                                        class="btn btn-primary"
                                        disabled=move || busy.get()
                                        on:click=handle_bates
                                    >
                                        {move || i18n.t("studio.apply_live", "Apply Live")}
                                    </button>
                                </div>
                            }.into_any(),

                            Some(StudioToolId::Watermark) => view! {
                                <div class="tool-config-box">
                                    <div>
                                        <label>{move || i18n.t("studio.watermark.text", "Watermark Text")}</label>
                                        <input
                                            class="input"
                                            dir="auto"
                                            prop:value=move || watermark_text.get()
                                            on:input=move |ev| set_watermark_text.set(event_target_value(&ev))
                                        />
                                    </div>
                                    <div>
                                        <label>{move || i18n.tf("studio.watermark.opacity", "Opacity ({pct}%)", &[("pct", &((watermark_opacity.get() * 100.0).round() as u32).to_string())])}</label>
                                        <input
                                            type="range"
                                            min="0.08"
                                            max="0.6"
                                            step="0.04"
                                            prop:value=move || format!("{:.2}", watermark_opacity.get())
                                            on:input=move |ev| {
                                                if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                    set_watermark_opacity.set(v.clamp(0.08, 0.6));
                                                }
                                            }
                                            style="width:100%"
                                        />
                                    </div>
                                    <button
                                        type="button"
                                        class="btn btn-primary"
                                        disabled=move || busy.get()
                                        on:click=handle_watermark
                                    >
                                        {move || i18n.t("studio.watermark.action", "Apply Watermark Live")}
                                    </button>
                                </div>
                            }.into_any(),

                            Some(StudioToolId::Ocr) => view! {
                                <div class="tool-config-box">
                                    <div style="font-size:12px;color:var(--blue);font-weight:600">
                                        {move || i18n.t("studio.ocr.title", "Offline OCR (Searchable PDF)")}
                                    </div>
                                    <div style="font-size:11.5px;color:var(--text-muted);line-height:1.35">
                                        {move || match ocr_status_info.get() {
                                            Some(st) if st.available => format!(
                                                "Engine: {} ({})",
                                                st.default_engine,
                                                st.engines.join(", ")
                                            ),
                                            Some(_) => i18n.t("studio.ocr.unavailable", "No offline OCR engine detected. Install Tesseract OCR or provide ocrs models."),
                                            None => i18n.t("studio.ocr.detecting", "Detecting offline OCR engines..."),
                                        }}
                                    </div>
                                    <div>
                                        <label>{move || i18n.t("studio.ocr.engine", "OCR Engine")}</label>
                                        <select
                                            class="select"
                                            prop:value=move || ocr_engine.get()
                                            on:change=move |ev| set_ocr_engine.set(event_target_value(&ev))
                                        >
                                            <option value="auto">{move || i18n.t("studio.ocr.engine_auto", "Auto (recommended)")}</option>
                                            <option value="ocrs">{move || i18n.t("studio.ocr.engine_ocrs", "Built-in (ocrs, Western Latin)")}</option>
                                            <option value="ppocr">{move || i18n.t("studio.ocr.engine_ppocr", "Built-in (PP-OCR, Arabic script)")}</option>
                                            <option value="tesseract">{move || i18n.t("studio.ocr.engine_tesseract", "Tesseract OCR")}</option>
                                            <option value="windows">{move || i18n.t("studio.ocr.engine_windows", "Windows OCR")}</option>
                                        </select>
                                    </div>
                                    <div>
                                        <label>{move || i18n.t("studio.ocr.lang", "Language (auto, eng, ara, fra, ind, vie...)")}</label>
                                        <input
                                            class="input"
                                            list="paperbat-ocr-lang-presets"
                                            prop:value=move || ocr_lang.get()
                                            on:input=move |ev| set_ocr_lang.set(event_target_value(&ev))
                                            placeholder="auto"
                                        />
                                        <datalist id="paperbat-ocr-lang-presets">
                                            {move || {
                                                // Installed languages only, in each
                                                // engine's own spelling; free text
                                                // stays possible for compounds.
                                                let mut values = vec!["auto".to_string()];
                                                if let Some(st) = ocr_status_info.get() {
                                                    for group in &st.engine_languages {
                                                        for lang in &group.languages {
                                                            if !values.contains(lang) {
                                                                values.push(lang.clone());
                                                            }
                                                        }
                                                    }
                                                    for lang in &st.languages {
                                                        if !values.contains(lang) {
                                                            values.push(lang.clone());
                                                        }
                                                    }
                                                }
                                                values.into_iter().map(|val| {
                                                    view! { <option value=val></option> }
                                                }).collect_view()
                                            }}
                                        </datalist>
                                    </div>
                                    <Show when=move || {
                                        ocr_engine.get() == "ppocr"
                                            || (ocr_engine.get() == "auto"
                                                && ocr_lang_needs_ppocr(&ocr_lang.get()))
                                    }>
                                        <div style="border:1px solid var(--border);border-radius:8px;padding:8px;display:flex;flex-direction:column;gap:6px">
                                            {move || {
                                                let pack = ocr_status_info
                                                    .get()
                                                    .map(|st| st.ppocr_pack);
                                                let downloading = ppocr_downloading.get();
                                                let size_label = pack
                                                    .as_ref()
                                                    .map(|p| p.total_bytes)
                                                    .filter(|b| *b > 0)
                                                    .map(|b| {
                                                        format!("{:.1} MB", b as f64 / 1_048_576.0)
                                                    })
                                                    .unwrap_or_else(|| "13.2 MB".to_string());
                                                if downloading {
                                                    let (file, pct) = ppocr_dl_progress
                                                        .get()
                                                        .map(|p| {
                                                            let pct = if p.total > 0 {
                                                                (p.downloaded as f64
                                                                    / p.total as f64
                                                                    * 100.0)
                                                                    .round()
                                                                    as u32
                                                            } else {
                                                                0
                                                            };
                                                            (p.file, pct.min(100))
                                                        })
                                                        .unwrap_or_default();
                                                    view! {
                                                        <div style="font-size:11.5px;color:var(--blue)">
                                                            {i18n.tf(
                                                                "studio.ocr.pack_downloading",
                                                                "Downloading model pack: {file} ({pct}%)...",
                                                                &[
                                                                    ("file", &file),
                                                                    ("pct", &pct.to_string()),
                                                                ],
                                                            )}
                                                        </div>
                                                        <div style="height:6px;border-radius:3px;background:var(--border);overflow:hidden">
                                                            <div style=format!(
                                                                "height:100%;width:{pct}%;background:var(--blue)"
                                                            )></div>
                                                        </div>
                                                        <button
                                                            type="button"
                                                            class="btn btn-sm"
                                                            on:click=handle_cancel_ppocr
                                                        >
                                                            {i18n.t("studio.ocr.pack_cancel", "Cancel download")}
                                                        </button>
                                                    }
                                                    .into_any()
                                                } else if pack.as_ref().is_some_and(|p| p.verified) {
                                                    view! {
                                                        <div style="font-size:11.5px;color:var(--text-muted);line-height:1.35">
                                                            {i18n.t(
                                                                "studio.ocr.pack_installed_verified",
                                                                "Arabic-script model pack is installed and verified.",
                                                            )}
                                                        </div>
                                                        <button
                                                            type="button"
                                                            class="btn btn-sm"
                                                            on:click=handle_download_ppocr
                                                        >
                                                            {i18n.t(
                                                                "studio.ocr.pack_redownload",
                                                                "Re-download / update model pack",
                                                            )}
                                                        </button>
                                                    }
                                                    .into_any()
                                                } else {
                                                    let installed = pack
                                                        .as_ref()
                                                        .is_some_and(|p| p.installed);
                                                    view! {
                                                        <div style="font-size:11.5px;color:var(--text-muted);line-height:1.35">
                                                            {if installed {
                                                                i18n.t(
                                                                    "studio.ocr.pack_installed_unverified",
                                                                    "The Arabic-script model pack is present but incomplete or not verified. Download it again to repair it.",
                                                                )
                                                            } else {
                                                                i18n.t(
                                                                    "studio.ocr.pack_missing",
                                                                    "Arabic, Persian, Urdu, and Kurdish Sorani OCR use a downloadable model pack. It is stored on this device and works offline afterwards.",
                                                                )
                                                            }}
                                                        </div>
                                                        <button
                                                            type="button"
                                                            class="btn btn-primary"
                                                            on:click=handle_download_ppocr
                                                        >
                                                            {i18n.tf(
                                                                "studio.ocr.pack_download",
                                                                "Download model pack (~{size})",
                                                                &[("size", &size_label)],
                                                            )}
                                                        </button>
                                                    }
                                                    .into_any()
                                                }
                                            }}
                                            <Show when=move || ppocr_dl_error.get().is_some()>
                                                <div style="font-size:11.5px;color:var(--danger);line-height:1.35">
                                                    {move || ppocr_dl_error.get().unwrap_or_default()}
                                                </div>
                                            </Show>
                                            {move || {
                                                ocr_status_info
                                                    .get()
                                                    .and_then(|st| st.ppocr_pack.models_dir)
                                                    .map(|dir| {
                                                        view! {
                                                            <div style="font-size:10.5px;color:var(--text-muted);word-break:break-all">
                                                                {i18n.tf(
                                                                    "studio.ocr.pack_dir",
                                                                    "Models folder: {dir}",
                                                                    &[("dir", &dir)],
                                                                )}
                                                            </div>
                                                        }
                                                    })
                                            }}
                                        </div>
                                    </Show>
                                    <div>
                                        <label>{move || i18n.t("studio.ocr.scope", "Pages")}</label>
                                        <select
                                            class="select"
                                            prop:value=move || ocr_scope.get()
                                            on:change=move |ev| set_ocr_scope.set(event_target_value(&ev))
                                        >
                                            <option value="current">{move || i18n.t("studio.ocr.scope_current", "Current page")}</option>
                                            <option value="all">{move || i18n.t("studio.ocr.scope_all", "All pages")}</option>
                                            <option value="range">{move || i18n.t("studio.ocr.scope_range", "Page range")}</option>
                                        </select>
                                    </div>
                                    <Show when=move || ocr_scope.get() == "range">
                                        <input
                                            class="input"
                                            prop:value=move || ocr_range.get()
                                            on:input=move |ev| set_ocr_range.set(event_target_value(&ev))
                                            placeholder="1-3, 5"
                                        />
                                    </Show>
                                    <div>
                                        <label>{move || i18n.t("studio.ocr.dpi", "Render DPI")}</label>
                                        <select
                                            class="select"
                                            prop:value=move || ocr_dpi.get().to_string()
                                            on:change=move |ev| {
                                                if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                                    set_ocr_dpi.set(v);
                                                }
                                            }
                                        >
                                            <option value="200">"200 DPI (Fast)"</option>
                                            <option value="220">"220 DPI (Balanced)"</option>
                                            <option value="300">"300 DPI (Sharp)"</option>
                                            <option value="400">"400 DPI (Ultra / Arabic & CJK)"</option>
                                        </select>
                                    </div>
                                    <label class="settings-inline-check" style="margin-top:2px">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || ocr_force.get()
                                            on:change=move |ev| set_ocr_force.set(event_target_checked(&ev))
                                        />
                                        <span>{move || i18n.t("studio.ocr.force", "Re-OCR pages that already have text")}</span>
                                    </label>
                                    <Show when=move || ocr_progress.get().is_some()>
                                        <div style="font-size:11.5px;color:var(--blue)">
                                            {move || ocr_progress.get().map(|(done, total, eng)| {
                                                i18n.tf(
                                                    "studio.ocr.progress",
                                                    "Processing page {done} of {total} ({engine})...",
                                                    &[
                                                        ("done", &done.to_string()),
                                                        ("total", &total.to_string()),
                                                        ("engine", &eng),
                                                    ],
                                                )
                                            }).unwrap_or_default()}
                                        </div>
                                    </Show>
                                    <button
                                        type="button"
                                        class="btn btn-primary"
                                        disabled=move || {
                                            busy.get()
                                                || ocr_status_info.get().is_some_and(|s| !s.available)
                                                || (ocr_engine.get() == "ppocr"
                                                    && ocr_status_info
                                                        .get()
                                                        .is_some_and(|s| !s.ppocr_pack.installed))
                                        }
                                        on:click=handle_run_ocr
                                    >
                                        {svg_icon(IC_SEARCH, 13, "currentColor")}
                                        " " {move || i18n.t("studio.ocr.action", "Make Searchable PDF (OCR)")}
                                    </button>

                                    <Show when=move || !ocr_last_pages.get().is_empty()>
                                        <div style="border-top:1px solid var(--border-subtle);padding-top:10px;margin-top:6px;display:flex;flex-direction:column;gap:8px">
                                            <div style="display:flex;justify-content:space-between;align-items:center;gap:6px">
                                                <strong style="font-size:11.5px;color:var(--text)">
                                                    {move || i18n.t("studio.ocr.suspects_title", "Low-Confidence Suspects")}
                                                </strong>
                                                <button
                                                    type="button"
                                                    class="mini-btn"
                                                    title=move || i18n.t("studio.ocr.suspects_clear", "Clear")
                                                    on:click=move |_| set_ocr_last_pages.set(Vec::new())
                                                >
                                                    {svg_icon(IC_X, 12, "currentColor")}
                                                </button>
                                            </div>
                                            <div style="display:flex;justify-content:space-between;align-items:center;gap:6px;font-size:11.5px">
                                                <label style="display:inline-flex;align-items:center;gap:5px;color:var(--text-muted);cursor:pointer">
                                                    <input
                                                        type="checkbox"
                                                        prop:checked=move || show_ocr_suspects.get()
                                                        on:change=move |ev| set_show_ocr_suspects.set(event_target_checked(&ev))
                                                    />
                                                    <span>{move || i18n.t("studio.ocr.suspects_highlight", "Highlight on page")}</span>
                                                </label>
                                                <select
                                                    class="select"
                                                    style="font-size:11px;padding:2px 6px"
                                                    prop:value=move || format!("{:.0}", ocr_min_conf.get())
                                                    on:change=move |ev| {
                                                        if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                            set_ocr_min_conf.set(v.clamp(0.0, 100.0));
                                                        }
                                                    }
                                                >
                                                    <option value="60">"< 60%"</option>
                                                    <option value="75">"< 75%"</option>
                                                    <option value="85">"< 85%"</option>
                                                    <option value="90">"< 90%"</option>
                                                </select>
                                            </div>
                                            {move || {
                                                let last = ocr_last_pages.get();
                                                let thr = ocr_min_conf.get();
                                                let (scored, avg_opt, suspects) = collect_ocr_suspects(&last, thr);
                                                let avg_s = avg_opt
                                                    .map(|v| format!("{v:.1}%"))
                                                    .unwrap_or_else(|| "n/a".to_string());
                                                let suspect_count = suspects.len();
                                                view! {
                                                    <div style="font-size:11px;color:var(--text-muted)">
                                                        {i18n.tf(
                                                            "studio.ocr.suspects_summary",
                                                            "Avg: {avg} · Scored: {scored} · Suspects: {count}",
                                                            &[
                                                                ("avg", &avg_s),
                                                                ("scored", &scored.to_string()),
                                                                ("count", &suspect_count.to_string()),
                                                            ],
                                                        )}
                                                    </div>
                                                    {if suspects.is_empty() {
                                                        view! {
                                                            <div style="font-size:11px;color:var(--green-text)">
                                                                {i18n.t("studio.ocr.suspects_none", "No low-confidence words at this threshold.")}
                                                            </div>
                                                        }.into_any()
                                                    } else {
                                                        view! {
                                                            <div style="max-height:170px;overflow-y:auto;display:flex;flex-direction:column;gap:4px">
                                                                {suspects.into_iter().take(40).map(|s| {
                                                                    let pnum = s.page;
                                                                    let label = format!("p.{} [{:.0}%] {}", s.page, s.confidence_pct, s.text);
                                                                    let title_attr = label.clone();
                                                                    view! {
                                                                        <button
                                                                            type="button"
                                                                            class="btn btn-sm"
                                                                            style="justify-content:flex-start;text-align:start;font-size:11px;padding:4px 7px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap"
                                                                            title=title_attr
                                                                            on:click=move |_| {
                                                                                let found = pages.with_untracked(|list| {
                                                                                    list.iter().position(|it| it.source_page == pnum)
                                                                                });
                                                                                if let Some(idx) = found {
                                                                                    set_active_index.set(idx);
                                                                                    scroll_to_page_after_layout(idx);
                                                                                }
                                                                            }
                                                                        >
                                                                            {label}
                                                                        </button>
                                                                    }
                                                                }).collect_view()}
                                                            </div>
                                                        }.into_any()
                                                    }}
                                                }
                                            }}
                                        </div>
                                    </Show>
                                </div>
                            }.into_any(),

                            Some(StudioToolId::Protect) | Some(StudioToolId::Unlock) => view! {
                                <div class="tool-config-box">
                                    <div>
                                        <label>
                                            {move || if active_tool.get() == Some(StudioToolId::Protect) {
                                                i18n.t("studio.protect.label", "New AES-256 Password")
                                            } else {
                                                i18n.t("studio.unlock.label", "Current PDF Password")
                                            }}
                                        </label>
                                        <input
                                            type="password"
                                            class="input"
                                            prop:value=move || password_input.get()
                                            on:input=move |ev| set_password_input.set(event_target_value(&ev))
                                            placeholder=move || i18n.t("studio.password_ph", "Enter password…")
                                        />
                                    </div>
                                    <Show when=move || active_tool.get() == Some(StudioToolId::Protect)>
                                        <div style="display:flex;flex-direction:column;gap:6px;margin-top:4px">
                                            <div>
                                                <label>{move || i18n.t("studio.protect.owner_label", "Owner Password (optional)")}</label>
                                                <input
                                                    type="password"
                                                    class="input"
                                                    prop:value=move || owner_password_input.get()
                                                    on:input=move |ev| set_owner_password_input.set(event_target_value(&ev))
                                                    placeholder=move || i18n.t("studio.protect.owner_ph", "Leave blank to match open password")
                                                />
                                            </div>
                                            <div style="font-size:11px;font-weight:600;color:var(--text-muted);margin-top:2px">
                                                {move || i18n.t("studio.protect.permissions_title", "Viewer Permissions (PDF 2.0)")}
                                            </div>
                                            <label style="display:flex;align-items:center;gap:6px;font-size:11.5px;cursor:pointer">
                                                <input type="checkbox" prop:checked=move || perm_print.get() on:change=move |ev| set_perm_print.set(event_target_checked(&ev)) />
                                                <span>{move || i18n.t("studio.protect.perm_print", "Allow printing")}</span>
                                            </label>
                                            <label style="display:flex;align-items:center;gap:6px;font-size:11.5px;padding-left:16px;cursor:pointer">
                                                <input type="checkbox" disabled=move || !perm_print.get() prop:checked=move || perm_print.get() && perm_hq_print.get() on:change=move |ev| set_perm_hq_print.set(event_target_checked(&ev)) />
                                                <span>{move || i18n.t("studio.protect.perm_hq_print", "Allow high-quality printing")}</span>
                                            </label>
                                            <label style="display:flex;align-items:center;gap:6px;font-size:11.5px;cursor:pointer">
                                                <input type="checkbox" prop:checked=move || perm_copy.get() on:change=move |ev| set_perm_copy.set(event_target_checked(&ev)) />
                                                <span>{move || i18n.t("studio.protect.perm_copy", "Allow copying text & images")}</span>
                                            </label>
                                            <label style="display:flex;align-items:center;gap:6px;font-size:11.5px;cursor:pointer">
                                                <input type="checkbox" prop:checked=move || perm_modify.get() on:change=move |ev| set_perm_modify.set(event_target_checked(&ev)) />
                                                <span>{move || i18n.t("studio.protect.perm_modify", "Allow modifying content")}</span>
                                            </label>
                                            <label style="display:flex;align-items:center;gap:6px;font-size:11.5px;cursor:pointer">
                                                <input type="checkbox" prop:checked=move || perm_annotate.get() on:change=move |ev| set_perm_annotate.set(event_target_checked(&ev)) />
                                                <span>{move || i18n.t("studio.protect.perm_annotate", "Allow adding comments & markups")}</span>
                                            </label>
                                            <label style="display:flex;align-items:center;gap:6px;font-size:11.5px;cursor:pointer">
                                                <input type="checkbox" prop:checked=move || perm_forms.get() on:change=move |ev| set_perm_forms.set(event_target_checked(&ev)) />
                                                <span>{move || i18n.t("studio.protect.perm_forms", "Allow filling form fields")}</span>
                                            </label>
                                            <label style="display:flex;align-items:center;gap:6px;font-size:11.5px;cursor:pointer">
                                                <input type="checkbox" prop:checked=move || perm_assemble.get() on:change=move |ev| set_perm_assemble.set(event_target_checked(&ev)) />
                                                <span>{move || i18n.t("studio.protect.perm_assemble", "Allow assembling pages (insert/rotate/delete)")}</span>
                                            </label>
                                        </div>
                                    </Show>
                                    <button
                                        type="button"
                                        class="btn btn-primary"
                                        disabled=move || busy.get() || password_input.get().is_empty()
                                        on:click=handle_protect_or_unlock
                                    >
                                        {move || if active_tool.get() == Some(StudioToolId::Protect) {
                                            i18n.t("studio.protect.action", "Encrypt & Save…")
                                        } else {
                                            i18n.t("studio.unlock.action", "Unlock & Save…")
                                        }}
                                    </button>
                                </div>
                            }.into_any(),

                            Some(StudioToolId::Redact) => view! {
                                <div class="tool-config-box">
                                    <div style="font-size:12px;color:var(--danger);font-weight:600">
                                        {move || i18n.t("studio.redact.panel_title", "Offline Auto-Redact")}
                                    </div>
                                    <p style="font-size:11.5px;color:var(--text-muted);line-height:1.4">
                                        {move || i18n.t("studio.redact.panel_hint", "Strips matching text directly from the PDF content stream on your device.")}
                                    </p>
                                    <div>
                                        <label>{move || i18n.t("studio.redact.presets_label", "Presets")}</label>
                                        <div style="display:flex;flex-wrap:wrap;gap:6px 12px;font-size:12px;margin-top:4px">
                                            <label style="display:flex;align-items:center;gap:5px;margin:0;font-weight:400">
                                                <input type="checkbox" prop:checked=move || redact_preset_email.get() on:change=move |ev| set_redact_preset_email.set(event_target_checked(&ev)) />
                                                {move || i18n.t("studio.redact.preset_email", "Emails")}
                                            </label>
                                            <label style="display:flex;align-items:center;gap:5px;margin:0;font-weight:400">
                                                <input type="checkbox" prop:checked=move || redact_preset_phone.get() on:change=move |ev| set_redact_preset_phone.set(event_target_checked(&ev)) />
                                                {move || i18n.t("studio.redact.preset_phone", "Phones")}
                                            </label>
                                            <label style="display:flex;align-items:center;gap:5px;margin:0;font-weight:400">
                                                <input type="checkbox" prop:checked=move || redact_preset_card.get() on:change=move |ev| set_redact_preset_card.set(event_target_checked(&ev)) />
                                                {move || i18n.t("studio.redact.preset_card", "Credit Cards")}
                                            </label>
                                            <label style="display:flex;align-items:center;gap:5px;margin:0;font-weight:400">
                                                <input type="checkbox" prop:checked=move || redact_preset_ssn.get() on:change=move |ev| set_redact_preset_ssn.set(event_target_checked(&ev)) />
                                                {move || i18n.t("studio.redact.preset_ssn", "SSN")}
                                            </label>
                                            <label style="display:flex;align-items:center;gap:5px;margin:0;font-weight:400">
                                                <input type="checkbox" prop:checked=move || redact_preset_ipv4.get() on:change=move |ev| set_redact_preset_ipv4.set(event_target_checked(&ev)) />
                                                {move || i18n.t("studio.redact.preset_ipv4", "IPv4")}
                                            </label>
                                        </div>
                                    </div>
                                    <div>
                                        <label>{move || i18n.t("studio.redact.custom_label", "Custom terms (comma or newline separated)")}</label>
                                        <textarea
                                            class="input"
                                            rows="2"
                                            dir="auto"
                                            style="resize:vertical;font-size:12px"
                                            placeholder=move || i18n.t("studio.redact.custom_ph", "e.g. Acme Corp, Account 1234")
                                            prop:value=move || redact_custom_terms.get()
                                            on:input=move |ev| set_redact_custom_terms.set(event_target_value(&ev))
                                        />
                                    </div>
                                    <div style="display:flex;flex-wrap:wrap;gap:6px 12px;font-size:11.5px">
                                        <label style="display:flex;align-items:center;gap:5px;margin:0;font-weight:400">
                                            <input type="checkbox" prop:checked=move || redact_case_sensitive.get() on:change=move |ev| set_redact_case_sensitive.set(event_target_checked(&ev)) />
                                            {move || i18n.t("studio.redact.case_sensitive", "Case-sensitive")}
                                        </label>
                                        <label style="display:flex;align-items:center;gap:5px;margin:0;font-weight:400">
                                            <input type="checkbox" prop:checked=move || redact_current_page_only.get() on:change=move |ev| set_redact_current_page_only.set(event_target_checked(&ev)) />
                                            {move || i18n.t("studio.redact.current_page_only", "Current page only")}
                                        </label>
                                    </div>
                                    <button
                                        type="button"
                                        class="btn btn-primary"
                                        disabled=move || {
                                            let any_preset = redact_preset_email.get()
                                                || redact_preset_phone.get()
                                                || redact_preset_card.get()
                                                || redact_preset_ssn.get()
                                                || redact_preset_ipv4.get();
                                            let has_custom = !parse_custom_redact_terms(&redact_custom_terms.get()).is_empty();
                                            busy.get() || (!any_preset && !has_custom)
                                        }
                                        on:click=handle_redact_patterns
                                    >
                                        {move || i18n.t("studio.redact.run_btn", "Auto-Redact Live")}
                                    </button>
                                    {move || redact_pattern_report.get().map(|rep| view! {
                                        <div style="border-top:1px solid var(--border);padding-top:8px;font-size:11.5px;display:flex;flex-direction:column;gap:4px">
                                            <div style="color:var(--text);font-weight:600">
                                                {if rep.matches_redacted == 0 {
                                                    i18n.t("studio.redact.no_matches", "No matching patterns found")
                                                } else {
                                                    i18n.tf(
                                                        "studio.status.redacted_patterns",
                                                        "Redacted {count} match(es) across {pages} page(s)",
                                                        &[
                                                            ("count", &rep.matches_redacted.to_string()),
                                                            ("pages", &rep.pages_affected.to_string()),
                                                        ],
                                                    )
                                                }}
                                            </div>
                                            {(!rep.matched_samples.is_empty()).then(|| view! {
                                                <div style="display:flex;flex-wrap:wrap;gap:4px;max-height:84px;overflow-y:auto">
                                                    {rep.matched_samples.into_iter().map(|s| view! {
                                                        <span style="padding:2px 6px;border-radius:4px;background:var(--surface-2,rgba(128,128,128,0.14));color:var(--text-muted);font-family:monospace;font-size:11px">{s}</span>
                                                    }).collect_view()}
                                                </div>
                                            })}
                                        </div>
                                    })}
                                </div>
                            }.into_any(),

                            _ => ().into_any(),
                        }}
                        </div>

                        <Show when=move || comments_panel_open.get()>
                            <div class="comments-pane">
                                <div class="comments-controls">
                                    <div class="comments-stepper" title=move || i18n.t("studio.comments.font_size", "Comment text size")>
                                        <span style="min-width:auto;padding:0 2px">"A"</span>
                                        <button
                                            type="button"
                                            on:click=move |_| {
                                                set_comment_font_size.update(|s| *s = (*s).saturating_sub(1).max(10));
                                                tauri_api::storage_set("paperbat.comments.font_size", &comment_font_size.get_untracked().to_string());
                                            }
                                        >"-"</button>
                                        <span>{move || format!("{}px", comment_font_size.get())}</span>
                                        <button
                                            type="button"
                                            on:click=move |_| {
                                                set_comment_font_size.update(|s| *s = (*s + 1).min(24));
                                                tauri_api::storage_set("paperbat.comments.font_size", &comment_font_size.get_untracked().to_string());
                                            }
                                        >"+"</button>
                                    </div>
                                    <div class="comments-stepper" title=move || i18n.t("studio.comments.box_size", "Comment marker size on page")>
                                        <span style="min-width:auto;padding:0 2px">"[]"</span>
                                        <button
                                            type="button"
                                            on:click=move |_| {
                                                set_comment_box_size.update(|s| *s = (*s).saturating_sub(2).max(14));
                                                tauri_api::storage_set("paperbat.comments.box_size", &comment_box_size.get_untracked().to_string());
                                            }
                                        >"-"</button>
                                        <span>{move || format!("{}px", comment_box_size.get())}</span>
                                        <button
                                            type="button"
                                            on:click=move |_| {
                                                set_comment_box_size.update(|s| *s = (*s + 2).min(48));
                                                tauri_api::storage_set("paperbat.comments.box_size", &comment_box_size.get_untracked().to_string());
                                            }
                                        >"+"</button>
                                    </div>
                                    <button
                                        type="button"
                                        class=move || if comment_blink.get() { "btn btn-sm btn-primary" } else { "btn btn-sm" }
                                        style="font-size:11px;padding:2px 7px;height:22px"
                                        title=move || i18n.t("studio.comments.blink_title", "Blink comment markers on the page for visibility")
                                        on:click=move |_| {
                                            set_comment_blink.update(|b| *b = !*b);
                                            tauri_api::storage_set("paperbat.comments.blink", if comment_blink.get_untracked() { "1" } else { "0" });
                                        }
                                    >
                                        {move || i18n.t("studio.comments.blink", "Blink")}
                                    </button>
                                    <select
                                        class="select"
                                        style="width:auto;height:22px;font-size:11px;padding:0 4px"
                                        title=move || i18n.t("studio.comments.icon_style", "Sticky note icon style")
                                        aria-label=move || i18n.t("studio.comments.icon_style", "Sticky note icon style")
                                        prop:value=move || comment_icon_style.get()
                                        on:change=move |ev| {
                                            let norm = normalize_comment_icon_style(&event_target_value(&ev)).to_string();
                                            tauri_api::storage_set("paperbat.comments.icon_style", &norm);
                                            set_comment_icon_style.set(norm);
                                        }
                                    >
                                        <option value="badge">{move || i18n.t("studio.comments.icon_badge", "Badge (!)")}</option>
                                        <option value="note">{move || i18n.t("studio.comments.icon_note", "Note")}</option>
                                        <option value="pin">{move || i18n.t("studio.comments.icon_pin", "Pin")}</option>
                                        <option value="flag">{move || i18n.t("studio.comments.icon_flag", "Flag")}</option>
                                        <option value="star">{move || i18n.t("studio.comments.icon_star", "Star")}</option>
                                        <option value="dot">{move || i18n.t("studio.comments.icon_dot", "Dot")}</option>
                                    </select>
                                </div>

                                <div class="comments-list-scroll">
                                    {move || {
                                        let list = annotations.get();
                                        if list.is_empty() {
                                            return view! {
                                                <div style="font-size:12px;color:var(--text-muted);padding:12px 6px;text-align:center">
                                                    {move || i18n.t("studio.comments.empty", "No comments or drawings in this document yet.")}
                                                </div>
                                            }.into_any();
                                        }
                                        list.into_iter().map(|annot| {
                                            let id = annot.id.clone();
                                            let id_cls = id.clone();
                                            let id_card = format!("comment-card-{id}");
                                            let page_num = annot.page;
                                            let is_comment = annot.kind == "comment";
                                            if is_comment {
                                                let is_done = annot.done;
                                                let author = if annot.author.trim().is_empty() {
                                                    i18n.t("studio.comments.default_author", "Comment")
                                                } else {
                                                    annot.author.clone()
                                                };
                                                let id_input = format!("comment-input-{id}");
                                                let id_val = id.clone();
                                                let id_in = id.clone();
                                                let id_copy = id.clone();
                                                let id_copy_dom = id_input.clone();
                                                let fallback_contents = annot.contents.clone();
                                                let annot_focus = annot.clone();
                                                let annot_blur = annot.clone();
                                                let annot_done = annot.clone();
                                                let annot_del = annot.clone();
                                                view! {
                                                    <div
                                                        id=id_card
                                                        class=move || {
                                                            let mut c = String::from("comment-card");
                                                            if focused_annot_id.get().as_deref() == Some(id_cls.as_str()) {
                                                                c.push_str(" focused");
                                                            }
                                                            if is_done {
                                                                c.push_str(" done");
                                                            }
                                                            c
                                                        }
                                                        on:click=move |_| focus_annotation(annot_focus.clone(), false)
                                                    >
                                                        <div class="comment-card-meta">
                                                            <span style="font-weight:600;color:var(--text)">{author}</span>
                                                            <span>{format!("p.{page_num}")}</span>
                                                        </div>
                                                        <div class="comment-card-body">
                                                            <textarea
                                                                id=id_input
                                                                class="comment-card-input"
                                                                dir="auto"
                                                                style=move || format!("font-size:{}px", comment_font_size.get())
                                                                prop:value=move || {
                                                                    comment_drafts
                                                                        .with(|m| m.get(&id_val).cloned())
                                                                        .unwrap_or_default()
                                                                }
                                                                on:input=move |ev| {
                                                                    let val = event_target_value(&ev);
                                                                    set_comment_drafts.update(|m| {
                                                                        m.insert(id_in.clone(), val);
                                                                    });
                                                                }
                                                                on:blur=move |ev| {
                                                                    let val = event_target_value(&ev);
                                                                    save_comment_text(annot_blur.clone(), val);
                                                                }
                                                            />
                                                            <div class="comment-card-actions">
                                                                <button
                                                                    type="button"
                                                                    class=if is_done { "comment-icon-btn active" } else { "comment-icon-btn" }
                                                                    title=move || if is_done {
                                                                        i18n.t("studio.comments.reopen", "Reopen comment")
                                                                    } else {
                                                                        i18n.t("studio.comments.mark_done", "Mark done")
                                                                    }
                                                                    disabled=move || busy.get()
                                                                    on:click=move |ev: leptos::ev::MouseEvent| {
                                                                        ev.stop_propagation();
                                                                        toggle_comment_done(annot_done.clone());
                                                                    }
                                                                >
                                                                    {svg_icon(IC_CHECK, 12, "currentColor")}
                                                                </button>
                                                                <button
                                                                    type="button"
                                                                    class="comment-icon-btn"
                                                                    title=move || i18n.t("studio.comments.copy", "Copy selected text (or full comment)")
                                                                    on:click=move |ev: leptos::ev::MouseEvent| {
                                                                        ev.stop_propagation();
                                                                        let ta = web_sys::window()
                                                                            .and_then(|w| w.document())
                                                                            .and_then(|d| d.get_element_by_id(&id_copy_dom))
                                                                            .and_then(|e| e.dyn_into::<web_sys::HtmlTextAreaElement>().ok());
                                                                        let copied_text = if let Some(ta) = ta {
                                                                            let val = ta.value();
                                                                            let start = ta.selection_start().ok().flatten().unwrap_or(0) as usize;
                                                                            let end = ta.selection_end().ok().flatten().unwrap_or(0) as usize;
                                                                            if start < end {
                                                                                let units: Vec<u16> = val.encode_utf16().collect();
                                                                                let s = start.min(units.len());
                                                                                let e = end.min(units.len());
                                                                                if s < e {
                                                                                    String::from_utf16_lossy(&units[s..e])
                                                                                } else {
                                                                                    val
                                                                                }
                                                                            } else {
                                                                                val
                                                                            }
                                                                        } else {
                                                                            comment_drafts
                                                                                .with_untracked(|m| m.get(&id_copy).cloned())
                                                                                .unwrap_or_else(|| fallback_contents.clone())
                                                                        };
                                                                        if copy_to_clipboard(&copied_text) {
                                                                            on_status.run((StatusKind::Ok, i18n.t("studio.comments.copied", "Copied comment text.")));
                                                                        } else {
                                                                            on_status.run((StatusKind::Idle, i18n.t("studio.status.clipboard_unavail", "Clipboard API unavailable in this view.")));
                                                                        }
                                                                    }
                                                                >
                                                                    {svg_icon(IC_COPY, 12, "currentColor")}
                                                                </button>
                                                                <button
                                                                    type="button"
                                                                    class="comment-icon-btn danger"
                                                                    title=move || i18n.t("studio.comments.delete", "Delete comment")
                                                                    disabled=move || busy.get()
                                                                    on:click=move |ev: leptos::ev::MouseEvent| {
                                                                        ev.stop_propagation();
                                                                        delete_annot_item(annot_del.clone());
                                                                    }
                                                                >
                                                                    {svg_icon(IC_TRASH, 12, "currentColor")}
                                                                </button>
                                                            </div>
                                                        </div>
                                                    </div>
                                                }.into_any()
                                            } else {
                                                let subtype = if annot.subtype.is_empty() {
                                                    "Drawing".to_string()
                                                } else {
                                                    annot.subtype.clone()
                                                };
                                                let hex = rgb_to_hex(annot.color);
                                                let annot_focus = annot.clone();
                                                // Highlights can be removed again: delete_annotation
                                                // also strips the tagged fill from the page content.
                                                let can_remove = matches!(
                                                    annot.subtype.as_str(),
                                                    "Highlight" | "Underline" | "StrikeOut"
                                                );
                                                let annot_del = annot.clone();
                                                view! {
                                                    <div
                                                        id=id_card
                                                        class=move || {
                                                            if focused_annot_id.get().as_deref() == Some(id_cls.as_str()) {
                                                                "drawing-card focused"
                                                            } else {
                                                                "drawing-card"
                                                            }
                                                        }
                                                        on:click=move |_| focus_annotation(annot_focus.clone(), false)
                                                    >
                                                        <div style="display:flex;align-items:center;gap:7px;min-width:0">
                                                            <span class="drawing-swatch" style=format!("background:{hex}") />
                                                            <span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">{subtype}</span>
                                                        </div>
                                                        <span style="font-size:11px;color:var(--text-muted);flex-shrink:0">{format!("p.{page_num}")}</span>
                                                        {can_remove.then(|| {
                                                            let annot_del = annot_del.clone();
                                                            view! {
                                                                <button
                                                                    type="button"
                                                                    class="comment-icon-btn danger"
                                                                    title=move || i18n.t("studio.comments.remove_highlight", "Remove highlight")
                                                                    aria-label=move || i18n.t("studio.comments.remove_highlight", "Remove highlight")
                                                                    disabled=move || busy.get()
                                                                    on:click=move |ev: leptos::ev::MouseEvent| {
                                                                        ev.stop_propagation();
                                                                        delete_annot_item(annot_del.clone());
                                                                    }
                                                                >
                                                                    {svg_icon(IC_TRASH, 12, "currentColor")}
                                                                </button>
                                                            }
                                                        })}
                                                    </div>
                                                }.into_any()
                                            }
                                        }).collect_view().into_any()
                                    }}
                                </div>
                            </div>
                        </Show>
                    </aside>
                    <div
                        class=move || if resizing_left.get() { "sidebar-resizer dragging" } else { "sidebar-resizer" }
                        title=move || i18n.t("ui.resize_sidebar", "Drag to resize sidebar · Double-click to reset")
                        on:dblclick=move |_| {
                            set_left_drawer_w.set(252.0);
                            tauri_api::storage_set("paperbat.studio.left_w", "252");
                        }
                        on:pointerdown=move |ev: leptos::ev::PointerEvent| {
                            ev.prevent_default();
                            if let Some(el) = ev.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
                                let _ = el.set_pointer_capture(ev.pointer_id());
                            }
                            set_resizing_left.set(true);
                            resize_anchor.set_value(Some((ev.client_x() as f32, left_drawer_w.get_untracked())));
                        }
                        on:pointermove=move |ev: leptos::ev::PointerEvent| {
                            if !resizing_left.get_untracked() {
                                return;
                            }
                            if let Some((start_x, start_w)) = resize_anchor.get_value() {
                                let next = (start_w + (ev.client_x() as f32 - start_x)).clamp(180.0, 480.0);
                                set_left_drawer_w.set(next);
                            }
                        }
                        on:pointerup=move |_| {
                            if resizing_left.get_untracked() {
                                set_resizing_left.set(false);
                                resize_anchor.set_value(None);
                                tauri_api::storage_set("paperbat.studio.left_w", &(left_drawer_w.get_untracked().round() as i32).to_string());
                            }
                        }
                        on:pointercancel=move |_| {
                            set_resizing_left.set(false);
                            resize_anchor.set_value(None);
                        }
                    />
                </Show>

                // 3 & 4. Center Document Canvas + Floating Quick Action Rail
                <section class="canvas-area">
                    <div class="floating-quick-bar">
                        <button
                            type="button"
                            class=move || if quick_mode.get() == QuickMode::Select { "quick-tool-btn active" } else { "quick-tool-btn" }
                            data-tooltip=move || i18n.t("studio.quick.select", "Select / View (V or Esc)")
                            aria-label=move || i18n.t("studio.quick.select", "Select / View (V or Esc)")
                            on:click=move |_| set_quick_mode.set(QuickMode::Select)
                        >
                            {svg_icon(IC_POINTER, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if quick_mode.get() == QuickMode::Hand { "quick-tool-btn active" } else { "quick-tool-btn" }
                            data-tooltip=move || i18n.t("studio.quick.hand", "Hand Pan Tool (H) — Drag to scroll")
                            aria-label=move || i18n.t("studio.quick.hand", "Hand Pan Tool (H) — Drag to scroll")
                            on:click=move |_| set_quick_mode.set(QuickMode::Hand)
                        >
                            {svg_icon(IC_HAND, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if quick_mode.get() == QuickMode::EditContent { "quick-tool-btn active" } else { "quick-tool-btn" }
                            data-tooltip=move || i18n.t("studio.quick.edit", "Edit Existing Text & Images (E)")
                            aria-label=move || i18n.t("studio.quick.edit", "Edit Existing Text & Images (E)")
                            on:click=move |_| activate_mode(QuickMode::EditContent)
                        >
                            {svg_icon(IC_EDIT, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if quick_mode.get() == QuickMode::Comment { "quick-tool-btn active" } else { "quick-tool-btn" }
                            data-tooltip=move || i18n.t("studio.quick.comment", "Sticky Note Comment (S)")
                            aria-label=move || i18n.t("studio.quick.comment", "Sticky Note Comment (S)")
                            on:click=move |_| activate_mode(QuickMode::Comment)
                        >
                            {svg_icon(IC_COMMENT, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if quick_mode.get() == QuickMode::Highlight { "quick-tool-btn active" } else { "quick-tool-btn" }
                            data-tooltip=move || i18n.t("studio.quick.highlight", "Highlight Region (U)")
                            aria-label=move || i18n.t("studio.quick.highlight", "Highlight Region (U)")
                            on:click=move |_| activate_mode(QuickMode::Highlight)
                        >
                            {svg_icon(IC_HIGHLIGHT, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if quick_mode.get() == QuickMode::Draw { "quick-tool-btn active" } else { "quick-tool-btn" }
                            data-tooltip=move || i18n.t("studio.quick.draw", "Freehand Ink Draw (D)")
                            aria-label=move || i18n.t("studio.quick.draw", "Freehand Ink Draw (D)")
                            on:click=move |_| activate_mode(QuickMode::Draw)
                        >
                            {svg_icon(IC_PEN, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if quick_mode.get() == QuickMode::Text { "quick-tool-btn active" } else { "quick-tool-btn" }
                            data-tooltip=move || i18n.t("studio.quick.text", "Add New Text (T)")
                            aria-label=move || i18n.t("studio.quick.text", "Add New Text (T)")
                            on:click=move |_| activate_mode(QuickMode::Text)
                        >
                            {svg_icon(IC_TYPE, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if quick_mode.get() == QuickMode::Sign { "quick-tool-btn active" } else { "quick-tool-btn" }
                            data-tooltip=move || i18n.t("tools.sign.label", "Fill & Sign")
                            aria-label=move || i18n.t("tools.sign.label", "Fill & Sign")
                            on:click=move |_| activate_mode(QuickMode::Sign)
                        >
                            {svg_icon(IC_PEN, 16, "#a78bfa")}
                        </button>
                        <button
                            type="button"
                            class=move || if quick_mode.get() == QuickMode::CertSign { "quick-tool-btn active" } else { "quick-tool-btn" }
                            data-tooltip=move || i18n.t("tools.cert_sign.label", "Sign with Certificate")
                            aria-label=move || i18n.t("tools.cert_sign.label", "Sign with Certificate")
                            on:click=move |_| activate_mode(QuickMode::CertSign)
                        >
                            {svg_icon(IC_SHIELD, 16, "#22c55e")}
                        </button>
                        <button
                            type="button"
                            class=move || if quick_mode.get() == QuickMode::Stamp { "quick-tool-btn active" } else { "quick-tool-btn" }
                            data-tooltip=move || i18n.t("tools.stamp.label", "Add Stamp")
                            aria-label=move || i18n.t("tools.stamp.label", "Add Stamp")
                            on:click=move |_| activate_mode(QuickMode::Stamp)
                        >
                            {svg_icon(IC_STAMP, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if quick_mode.get() == QuickMode::Redact { "quick-tool-btn active" } else { "quick-tool-btn" }
                            data-tooltip=move || i18n.t("studio.quick.redact", "Permanent Black Redact")
                            aria-label=move || i18n.t("studio.quick.redact", "Permanent Black Redact")
                            on:click=move |_| activate_mode(QuickMode::Redact)
                        >
                            {svg_icon(IC_EYE_OFF, 16, "currentColor")}
                        </button>
                    </div>

                    // Interactive Tool Action Banner
                    <Show when=move || quick_mode.get() != QuickMode::Select>
                        <div class="active-mode-banner" data-keeps-ink="true">
                            {move || match quick_mode.get() {
                                QuickMode::EditContent => {
                                    view! {
                                        <button
                                            type="button"
                                            class=move || if arrange_objects.get() { "btn btn-primary" } else { "btn" }
                                            aria-pressed=move || arrange_objects.get().to_string()
                                            disabled=move || busy.get() || selected_text_block.with(Option::is_some)
                                            title=move || i18n.t("studio.arrange_hint", "Save or close a text edit before arranging objects")
                                            on:click=move |_| {
                                                set_arrange_objects.update(|v| *v = !*v);
                                                set_selected_object.set(None);
                                                set_selected_image_block.set(None);
                                                set_object_drag.set(None);
                                            }
                                        >{move || if arrange_objects.get() {
                                            i18n.t("studio.arrange_on", "Arrange objects: on")
                                        } else {
                                            i18n.t("studio.arrange_off", "Arrange objects")
                                        }}</button>
                                        <Show when=move || selected_object.with(Option::is_some)>
                                            <button type="button" class="btn"
                                                disabled=move || busy.get() || current_rotate_delta.get() != 0
                                                on:click=handle_duplicate_object
                                            >{move || i18n.t("org.duplicate", "Duplicate")}</button>
                                        </Show>
                                        {move || if let Some(img) = selected_image_block.get() {
                                            let xname = img.xobject_name.clone();
                                            view! {
                                                <>
                                                    <span style="color:#c084fc;font-weight:600">
                                                        {move || i18n.tf("studio.selected_image", "Selected Image ({name}):", &[("name", &xname)])}
                                                    </span>
                                                    <button type="button" class="btn btn-primary" disabled=move || busy.get() on:click=handle_replace_image>
                                                        {move || i18n.t("studio.replace_image", "Replace Image…")}
                                                    </button>
                                                    <button
                                                        type="button"
                                                        class="btn"
                                                        disabled=move || busy.get()
                                                        title=move || i18n.t("studio.rotate_image_left", "Rotate Left 90°")
                                                        aria-label=move || i18n.t("studio.rotate_image_left", "Rotate Left 90°")
                                                        on:click=move |_| handle_rotate_image(-90)
                                                    >
                                                        {svg_icon(IC_ROTATE_CCW, 13, "currentColor")}
                                                    </button>
                                                    <button
                                                        type="button"
                                                        class="btn"
                                                        disabled=move || busy.get()
                                                        title=move || i18n.t("studio.rotate_image_right", "Rotate Right 90°")
                                                        aria-label=move || i18n.t("studio.rotate_image_right", "Rotate Right 90°")
                                                        on:click=move |_| handle_rotate_image(90)
                                                    >
                                                        {svg_icon(IC_ROTATE_CW, 13, "currentColor")}
                                                    </button>
                                                    <button type="button" class="btn btn-danger" disabled=move || busy.get() on:click=handle_delete_image>
                                                        {svg_icon(IC_TRASH, 13, "currentColor")}
                                                        " " {move || i18n.t("studio.delete_image", "Delete Image")}
                                                    </button>
                                                </>
                                            }.into_any()
                                        } else if arrange_objects.get() {
                                            view! { <span>{move || i18n.t("studio.arrange_body", "Drag supported text, image or shape boxes to move; select and drag a corner to resize.")}</span> }.into_any()
                                        } else {
                                            view! {
                                                <span>
                                                    <strong>{move || i18n.t("studio.inplace_mode_title", "In-Place Edit Mode:")}</strong>
                                                    " " {move || i18n.t("studio.inplace_mode_body", "Click any blue text box or violet image box on the page to edit live (edits are instant & undoable with")}
                                                    " " <kbd>{crate::i18n::shortcut("Ctrl+Z")}</kbd> ")."
                                                </span>
                                            }.into_any()
                                        }}
                                    }.into_any()
                                }
                                QuickMode::Text => view! {
                                    <>
                                        <span>{move || i18n.t("studio.add_text_hint", "Click page to place text:")}</span>
                                        <input
                                            class="input"
                                            dir="auto"
                                            style="width:155px"
                                            prop:value=move || text_draft.get()
                                            on:input=move |ev| set_text_draft.set(event_target_value(&ev))
                                        />
                                        <select
                                            class="select"
                                            style="width:132px"
                                            prop:value=move || text_family.get()
                                            on:change=move |ev| set_text_family.set(event_target_value(&ev))
                                        >
                                            <option value="sans">{move || i18n.t("editor.font_sans", "Sans (Helvetica)")}</option>
                                            <option value="serif">{move || i18n.t("editor.font_serif", "Serif (Times)")}</option>
                                            <option value="mono">{move || i18n.t("editor.font_mono", "Mono (Courier)")}</option>
                                            {move || {
                                                let fonts = system_fonts.get();
                                                if fonts.is_empty() {
                                                    ().into_any()
                                                } else {
                                                    let grp_label = i18n.t("editor.sys_fonts", "System Fonts");
                                                    view! {
                                                        <optgroup label=grp_label>
                                                            {fonts.into_iter().map(|f| {
                                                                let v = f.family.clone();
                                                                view! { <option value=v>{f.family}</option> }
                                                            }).collect_view()}
                                                        </optgroup>
                                                    }.into_any()
                                                }
                                            }}
                                        </select>
                                        <input
                                            type="number"
                                            class="input"
                                            style="width:56px"
                                            min="4"
                                            max="144"
                                            step="0.5"
                                            prop:value=move || format_font_size(text_size.get())
                                            on:input=move |ev| {
                                                if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                    set_text_size.set(v.clamp(4.0, 144.0));
                                                }
                                            }
                                        />
                                        <button type="button" class="wb-btn" on:click=move |_| set_text_size.update(|s| *s = step_font_size(*s, true))>"A^"</button>
                                        <button type="button" class="wb-btn" on:click=move |_| set_text_size.update(|s| *s = step_font_size(*s, false))>"Av"</button>
                                        <button
                                            type="button"
                                            class=move || if text_bold.get() { "wb-btn active" } else { "wb-btn" }
                                            style="font-weight:800"
                                            on:click=move |_| set_text_bold.update(|b| *b = !*b)
                                        >"B"</button>
                                        <button
                                            type="button"
                                            class=move || if text_italic.get() { "wb-btn active" } else { "wb-btn" }
                                            style="font-style:italic;font-family:Georgia,serif"
                                            on:click=move |_| set_text_italic.update(|b| *b = !*b)
                                        >"I"</button>
                                        <button
                                            type="button"
                                            class=move || if text_underline.get() { "wb-btn active" } else { "wb-btn" }
                                            style="text-decoration:underline"
                                            on:click=move |_| set_text_underline.update(|b| *b = !*b)
                                        >"U"</button>
                                        <button
                                            type="button"
                                            class=move || if text_strikethrough.get() { "wb-btn active" } else { "wb-btn" }
                                            style="text-decoration:line-through"
                                            on:click=move |_| set_text_strikethrough.update(|b| *b = !*b)
                                        >"S"</button>
                                        <button
                                            type="button"
                                            class=move || if text_script.get() == "sub" { "wb-btn active" } else { "wb-btn" }
                                            on:click=move |_| set_text_script.update(|s| *s = if s == "sub" { "normal".to_string() } else { "sub".to_string() })
                                        >"x₂"</button>
                                        <button
                                            type="button"
                                            class=move || if text_script.get() == "sup" { "wb-btn active" } else { "wb-btn" }
                                            on:click=move |_| set_text_script.update(|s| *s = if s == "sup" { "normal".to_string() } else { "sup".to_string() })
                                        >"x²"</button>
                                        <button
                                            type="button"
                                            class=move || if text_align.get() == "left" { "wb-btn active" } else { "wb-btn" }
                                            on:click=move |_| set_text_align.set("left".to_string())
                                        >"⫷"</button>
                                        <button
                                            type="button"
                                            class=move || if text_align.get() == "center" { "wb-btn active" } else { "wb-btn" }
                                            on:click=move |_| set_text_align.set("center".to_string())
                                        >"≡"</button>
                                        <button
                                            type="button"
                                            class=move || if text_align.get() == "right" { "wb-btn active" } else { "wb-btn" }
                                            on:click=move |_| set_text_align.set("right".to_string())
                                        >"⫸"</button>
                                        <input
                                            type="color"
                                            class="color-picker-input"
                                            title=move || i18n.t("editor.color_picker", "Text color")
                                            prop:value=move || text_color_hex.get()
                                            on:input=move |ev| set_text_color_hex.set(event_target_value(&ev))
                                        />
                                        <button
                                            type="button"
                                            class=move || if text_highlight.with(Option::is_some) { "wb-btn active" } else { "wb-btn" }
                                            title=move || i18n.t("editor.highlight", "Highlight")
                                            on:click=move |_| set_text_highlight.update(|h| *h = if h.is_some() { None } else { Some(HIGHLIGHT_SWATCHES[0].to_string()) })
                                        >"▟"</button>
                                    </>
                                }.into_any(),
                                QuickMode::Comment => view! {
                                    <>
                                        <span>{move || i18n.t("studio.comment_hint", "Click page to drop sticky note:")}</span>
                                        <input
                                            class="input"
                                            dir="auto"
                                            style="width:240px"
                                            prop:value=move || note_comment.get()
                                            on:input=move |ev| set_note_comment.set(event_target_value(&ev))
                                        />
                                    </>
                                }.into_any(),
                                QuickMode::Draw => view! {
                                    <>
                                        <span>{move || i18n.tf("studio.draw_hint", "Draw directly on page ({count} strokes):", &[("count", &ink.pending_count(&tab.with(|t| t.id.clone())).to_string())])}</span>
                                        {TEXT_COLORS.iter().copied().map(|c| {
                                            view! {
                                                <button
                                                    type="button"
                                                    class=move || if !ink.eraser.get() && ink.color.get() == c.rgb { "ink-swatch active" } else { "ink-swatch" }
                                                    style=format!("background:{}", c.css)
                                                    on:click=move |_| ink.pick_color(c.rgb)
                                                />
                                            }
                                        }).collect_view()}
                                        <span class="ink-separator"></span>
                                        {INK_WIDTHS.iter().copied().map(|w| {
                                            view! {
                                                <button
                                                    type="button"
                                                    class=move || if !ink.eraser.get() && ink.width.get() == w { "ink-width active" } else { "ink-width" }
                                                    title=move || format!("{}: {w} pt", i18n.t("studio.ink_width", "Line width"))
                                                    on:click=move |_| ink.pick_width(w)
                                                >
                                                    <span style=format!("width:{0}px;height:{0}px", (w * 2.4).max(3.0))></span>
                                                </button>
                                            }
                                        }).collect_view()}
                                        <button
                                            type="button"
                                            class=move || if ink.eraser.get() { "btn btn-primary" } else { "btn" }
                                            title=move || i18n.t("studio.eraser_hint", "Erase whole strokes. A pen also erases with its other end or while you hold its side button.")
                                            on:click=move |_| ink.eraser.update(|on| *on = !*on)
                                        >
                                            {svg_icon(IC_ERASER, 13, "currentColor")}
                                            " " {move || i18n.t("studio.eraser", "Eraser")}
                                        </button>
                                        <button
                                            type="button"
                                            class="btn"
                                            on:click=move |_| ink.clear_pending(&ink_target().0)
                                        >
                                            {move || i18n.t("studio.clear_ink", "Clear Ink")}
                                        </button>
                                    </>
                                }.into_any(),
                                QuickMode::Highlight => view! {
                                    <>
                                        <span>{move || i18n.t("studio.highlight_hint", "Click, drag or resize the yellow highlight box, then click Apply.")}</span>
                                        {HIGHLIGHT_SWATCHES.iter().copied().zip(HIGHLIGHT_SWATCH_NAMES.iter().copied()).map(|(hex, (key, fallback))| {
                                            let hex_pick = hex.to_string();
                                            let hex_active = hex.to_string();
                                            let hex_css = hex.to_string();
                                            view! {
                                                <button
                                                    type="button"
                                                    class="wb-swatch"
                                                    style=move || format!(
                                                        "background:{hex_css};outline:{}",
                                                        if region_highlight_hex.get().eq_ignore_ascii_case(&hex_active) { "2px solid var(--blue)" } else { "none" }
                                                    )
                                                    title=move || i18n.t(key, fallback)
                                                    aria-label=move || i18n.t(key, fallback)
                                                    on:click=move |_| set_region_highlight_hex.set(hex_pick.clone())
                                                />
                                            }
                                        }).collect_view()}
                                        <input
                                            type="color"
                                            class="wb-swatch"
                                            style="padding:0;border:1px solid var(--border-strong);cursor:pointer;background:transparent"
                                            title=move || i18n.t("editor.custom_color", "Custom highlight color")
                                            aria-label=move || i18n.t("editor.custom_color", "Custom highlight color")
                                            prop:value=move || custom_highlight_hex.get()
                                            on:input=move |ev| {
                                                let hex = normalize_custom_hex_color(&event_target_value(&ev));
                                                tauri_api::storage_set("paperbat.studio.custom_highlight_hex", &hex);
                                                set_custom_highlight_hex.set(hex.clone());
                                                set_region_highlight_hex.set(hex);
                                            }
                                        />
                                    </>
                                }.into_any(),
                                QuickMode::Redact => view! {
                                    <span style="color:var(--danger)">
                                        {move || i18n.t("studio.redact_hint", "Click, drag or resize the black redaction box over sensitive info, then click Apply.")}
                                    </span>
                                }.into_any(),
                                QuickMode::InsertImage => view! {
                                    <span>{move || i18n.t("studio.image_hint", "Drag or resize the image box, then click Apply to embed into the PDF.")}</span>
                                }.into_any(),
                                QuickMode::Stamp => view! {
                                    <>
                                        <span>{move || i18n.t("studio.stamp_label", "Stamp:")}</span>
                                        <select
                                            class="select"
                                            style="width:150px"
                                            prop:value=move || stamp_index.get().to_string()
                                            on:change=move |ev| {
                                                if let Ok(idx) = event_target_value(&ev).parse::<usize>() {
                                                    set_stamp_index.set(idx.min(STAMP_PRESETS.len() - 1));
                                                }
                                            }
                                        >
                                            {STAMP_PRESETS.iter().enumerate().map(|(i, s)| {
                                                let skey = s.key;
                                                let slabel = s.label;
                                                view! { <option value=i.to_string()>{move || i18n.t(skey, slabel)}</option> }
                                            }).collect_view()}
                                        </select>
                                    </>
                                }.into_any(),
                                QuickMode::Sign => view! {
                                    <>
                                        <span>
                                            {move || if pending_sig.with(Option::is_some) {
                                                i18n.t("sig.drag_hint", "Drag or resize signature, choose pages, then Apply.")
                                            } else {
                                                i18n.t("sig.create_first", "Create your signature first.")
                                            }}
                                        </span>
                                        <Show when=move || pending_sig.with(Option::is_some)>
                                            <select
                                                class="select"
                                                style="width:130px"
                                                prop:value=move || sig_scope.get()
                                                on:change=move |ev| set_sig_scope.set(event_target_value(&ev))
                                            >
                                                <option value="current">{move || i18n.t("sig.scope_current", "Current page")}</option>
                                                <option value="all">{move || i18n.t("sig.scope_all", "All pages")}</option>
                                                <option value="range">{move || i18n.t("sig.scope_range", "Page range...")}</option>
                                            </select>
                                            <Show when=move || sig_scope.get() == "range">
                                                <input
                                                    class="input"
                                                    style="width:92px"
                                                    placeholder="1,3-5"
                                                    prop:value=move || sig_range_input.get()
                                                    on:input=move |ev| set_sig_range_input.set(event_target_value(&ev))
                                                />
                                            </Show>
                                        </Show>
                                    </>
                                }.into_any(),
                                QuickMode::CertSign => {
                                    let empty_fields: Vec<String> = signatures_info
                                        .get()
                                        .unwrap_or_default()
                                        .into_iter()
                                        .filter(|s| !s.signed)
                                        .map(|s| s.field_name)
                                        .collect();
                                    view! {
                                        <>
                                            <span>{move || if cert_field.with(Option::is_some) {
                                                i18n.t("certsign.field_hint", "The signature goes into the field prepared in this document.")
                                            } else {
                                                i18n.t("certsign.box_hint", "Drag a box where the signature should appear, then continue.")
                                            }}</span>
                                            {(!empty_fields.is_empty()).then(|| view! {
                                                <select
                                                    class="select"
                                                    style="width:170px"
                                                    aria-label=move || i18n.t("certsign.where", "Where to sign")
                                                    prop:value=move || cert_field.get().unwrap_or_default()
                                                    on:change=move |ev| {
                                                        cert_field.set(Some(event_target_value(&ev)).filter(|v| !v.is_empty()));
                                                    }
                                                >
                                                    <option value="">{move || i18n.t("certsign.new_box", "Box on this page")}</option>
                                                    {empty_fields.into_iter().map(|name| view! {
                                                        <option value=name.clone()>{name.clone()}</option>
                                                    }).collect_view()}
                                                </select>
                                            })}
                                            <button
                                                type="button"
                                                class="btn btn-primary"
                                                disabled=move || busy.get()
                                                on:click=move |_| {
                                                    if dirty_order.get_untracked() {
                                                        on_status.run((
                                                            StatusKind::Err,
                                                            i18n.t("certsign.apply_pages", "Apply or undo the page changes before signing."),
                                                        ));
                                                        return;
                                                    }
                                                    cert_error.set(None);
                                                    cert_start_invisible.set(false);
                                                    cert_modal_open.set(true);
                                                }
                                            >
                                                {svg_icon(IC_SHIELD, 13, "currentColor")}
                                                " " {move || i18n.t("certsign.continue", "Continue…")}
                                            </button>
                                            <Show when=move || cert_field.with(Option::is_none)>
                                                <button
                                                    type="button"
                                                    class="btn"
                                                    disabled=move || busy.get()
                                                    on:click=move |_| {
                                                        if dirty_order.get_untracked() {
                                                            on_status.run((
                                                                StatusKind::Err,
                                                                i18n.t("certsign.apply_pages", "Apply or undo the page changes before signing."),
                                                            ));
                                                            return;
                                                        }
                                                        cert_error.set(None);
                                                        cert_start_invisible.set(true);
                                                        cert_modal_open.set(true);
                                                    }
                                                >
                                                    {svg_icon(IC_SHIELD, 13, "currentColor")}
                                                    " " {move || i18n.t("certsign.sign_invisible", "Invisible signature…")}
                                                </button>
                                            </Show>
                                        </>
                                    }.into_any()
                                }
                                QuickMode::Hand => view! {
                                    <span>
                                        <strong>{move || i18n.t("studio.hand_title", "Hand Pan Tool (H):")}</strong>
                                        " " {move || i18n.t("studio.hand_body", "Click and drag anywhere on the page to scroll smoothly. Press V or Esc to return to Select.")}
                                    </span>
                                }.into_any(),
                                QuickMode::Select => ().into_any(),
                            }}

                            <Show when=move || {
                                let m = quick_mode.get();
                                m != QuickMode::EditContent
                                    && m != QuickMode::Hand
                                    && m != QuickMode::CertSign
                                    && (m != QuickMode::Sign || pending_sig.with(Option::is_some))
                                    && (m != QuickMode::Draw || ink.pending_count(&tab.with(|t| t.id.clone())) > 0)
                            }>
                                <button
                                    type="button"
                                    class="btn btn-primary"
                                    disabled=move || busy.get()
                                    on:click=handle_apply_interactive
                                >
                                    {svg_icon(IC_CHECK, 13, "currentColor")}
                                    " " {move || i18n.t("studio.apply_live", "Apply Live")}
                                </button>
                            </Show>

                            <button
                                type="button"
                                class="btn"
                                on:click=move |_| {
                                    set_quick_mode.set(QuickMode::Select);
                                    set_selected_text_block.set(None);
                                    set_selected_image_block.set(None);
                                    set_selected_object.set(None);
                                    set_object_drag.set(None);
                                    set_pending_sig.set(None);
                                    set_pending_sig_aspect.set(None);
                                    set_pending_insert_image.set(None);
                                    set_pending_insert_image_preview.set(None);
                                    set_pending_insert_image_aspect.set(None);
                                }
                            >
                                {move || i18n.t("common.done", "Done")}
                            </button>
                        </div>
                    </Show>

                    // Scrollable PDF Page Viewport (continuous multi-page scroll + eager preloading + Presentation Mode)
                    <div
                        node_ref=viewer_ref
                        class=move || {
                            let mut c = String::from("viewer-scroll");
                            match quick_mode.get() {
                                QuickMode::Hand => c.push_str(" hand-mode"),
                                QuickMode::Draw => c.push_str(" draw-mode"),
                                _ => {}
                            }
                            if hand_panning.get() {
                                c.push_str(" hand-panning");
                            }
                            c
                        }
                        on:scroll=move |_| {
                            if presentation_mode.get_untracked()
                                || js_sys::Date::now() < programmatic_scroll_until.get_value()
                            {
                                return;
                            }
                            let Some(v) = viewer_ref.get_untracked() else {
                                return;
                            };
                            let vr = v.get_bounding_client_rect();
                            let mid_y = vr.top() + vr.height() * 0.42;
                            let count = pages.with_untracked(Vec::len);
                            let mut best_idx = active_index.get_untracked();
                            let mut best_dist = f64::MAX;
                            for i in 0..count {
                                if let Some(el) = active_stage_el(i) {
                                    let r = el.get_bounding_client_rect();
                                    if r.top() <= mid_y && r.bottom() >= mid_y {
                                        best_idx = i;
                                        break;
                                    }
                                    let center = (r.top() + r.bottom()) * 0.5;
                                    let d = (center - mid_y).abs();
                                    if d < best_dist {
                                        best_dist = d;
                                        best_idx = i;
                                    }
                                }
                            }
                            if best_idx != active_index.get_untracked() {
                                set_active_index.set(best_idx);
                            }
                        }
                        on:pointerdown=move |ev: web_sys::PointerEvent| {
                            if quick_mode.get_untracked() == QuickMode::Hand
                                && ev.button() == 0
                                && let Some(el) = viewer_ref.get_untracked()
                            {
                                ev.prevent_default();
                                let _ = el.set_pointer_capture(ev.pointer_id());
                                hand_pan_origin.set_value(Some((
                                    ev.client_x(),
                                    ev.client_y(),
                                    el.scroll_left(),
                                    el.scroll_top(),
                                )));
                                set_hand_panning.set(true);
                            }
                        }
                        on:pointermove=move |ev: web_sys::PointerEvent| {
                            if quick_mode.get_untracked() == QuickMode::Hand
                                && let Some((sx, sy, sl, st)) = hand_pan_origin.get_value()
                                && let Some(el) = viewer_ref.get_untracked()
                            {
                                ev.prevent_default();
                                el.set_scroll_left(sl - (ev.client_x() - sx));
                                el.set_scroll_top(st - (ev.client_y() - sy));
                            }
                        }
                        on:pointerup=move |_: web_sys::PointerEvent| {
                            hand_pan_origin.set_value(None);
                            set_hand_panning.set(false);
                        }
                        on:pointercancel=move |_: web_sys::PointerEvent| {
                            hand_pan_origin.set_value(None);
                            set_hand_panning.set(false);
                        }
                        on:lostpointercapture=move |_: web_sys::PointerEvent| {
                            hand_pan_origin.set_value(None);
                            set_hand_panning.set(false);
                        }
                        on:touchstart=move |ev: web_sys::TouchEvent| {
                            let touches = ev.touches();
                            if touches.length() == 2
                                && let (Some(t0), Some(t1)) = (touches.item(0), touches.item(1))
                            {
                                let dx = (t1.client_x() - t0.client_x()) as f64;
                                let dy = (t1.client_y() - t0.client_y()) as f64;
                                pinch_start_dist.set_value(Some((dx * dx + dy * dy).sqrt().max(1.0)));
                                pinch_start_zoom.set_value(visual_zoom.get_untracked());
                            }
                        }
                        on:touchmove=move |ev: web_sys::TouchEvent| {
                            let touches = ev.touches();
                            if touches.length() == 2
                                && let Some(start_dist) = pinch_start_dist.get_value()
                                && let (Some(t0), Some(t1)) = (touches.item(0), touches.item(1))
                            {
                                ev.prevent_default();
                                let dx = (t1.client_x() - t0.client_x()) as f64;
                                let dy = (t1.client_y() - t0.client_y()) as f64;
                                let mid_x = (t0.client_x() + t1.client_x()) as f64 * 0.5;
                                let mid_y = (t0.client_y() + t1.client_y()) as f64 * 0.5;
                                let dist = (dx * dx + dy * dy).sqrt().max(1.0);
                                let ratio = (dist / start_dist) as f32;
                                apply_anchored_zoom(
                                    pinch_start_zoom.get_value() * ratio,
                                    Some((mid_x, mid_y)),
                                    true,
                                );
                            }
                        }
                        on:touchend=move |ev: web_sys::TouchEvent| {
                            if ev.touches().length() < 2 {
                                pinch_start_dist.set_value(None);
                            }
                        }
                    >
                        {move || {
                            let all_pages = pages.get();
                            let pres = presentation_mode.get();
                            let cur_idx = active_index.get();
                            let meta_pages = tab.with(|t| t.meta.pages.clone());
                            let render_list: Vec<(usize, OrganizeGridItem)> = if pres {
                                all_pages
                                    .into_iter()
                                    .enumerate()
                                    .filter(|(i, _)| *i == cur_idx)
                                    .collect()
                            } else {
                                all_pages.into_iter().enumerate().collect()
                            };
                            let _ = loading_page.get();

                            view! {
                                <div class="pages-column">
                                    {render_list.into_iter().map(|(idx, pitem)| {
                                        let src_page = pitem.source_page;
                                        let rot_delta = pitem.rotate_delta;
                                        let (base_w, base_h) = page_display_size(&meta_pages, &pitem);
                                        let is_active_page = move || active_index.get() == idx;
                                        let stage_id = format!("pdf-page-stage-{idx}");

                                        view! {
                                            <div
                                                id=stage_id
                                                class=move || if is_active_page() { "page-stage active-page" } else { "page-stage" }
                                                style=move || {
                                                    let vis = visual_zoom.get();
                                                    let rendered_px = rendered_pages.with(|m| {
                                                        m.get(&src_page).map(|p| (p.width, p.height))
                                                    });
                                                    let (w, h) = resolved_stage_css_size(
                                                        base_w,
                                                        base_h,
                                                        vis,
                                                        zoom.get(),
                                                        dpr.get(),
                                                        rot_delta,
                                                        rendered_px,
                                                    );
                                                    let cursor = match quick_mode.get() {
                                                        QuickMode::Draw if ink.eraser.get() => ERASER_CURSOR,
                                                        QuickMode::Hand => "grab",
                                                        QuickMode::Text | QuickMode::Comment | QuickMode::Draw => "crosshair",
                                                        _ => "default",
                                                    };
                                                    format!("width:{w:.4}px;height:{h:.4}px;cursor:{cursor};")
                                                }
                                                on:pointerdown=move |ev: web_sys::PointerEvent| {
                                                    if !is_active_page() {
                                                        set_active_index.set(idx);
                                                    }
                                                    on_stage_pointer_down(ev, (idx, src_page, (base_w, base_h)));
                                                }
                                                on:pointermove=on_stage_pointer_move
                                                on:pointerup=on_stage_pointer_up
                                                on:pointercancel=on_stage_pointer_up
                                                on:contextmenu=move |ev: leptos::ev::MouseEvent| {
                                                    // The side button of a pen erases and must not open a menu.
                                                    if quick_mode.get_untracked() == QuickMode::Draw {
                                                        ev.prevent_default();
                                                    }
                                                }
                                            >
                                                {move || {
                                                    if let Some(pimg) = rendered_pages.with(|m| m.get(&src_page).cloned()) {
                                                        let alt = format!("Page {src_page}");
                                                        let rot = rot_delta;
                                                        let inv = invert_page_dark.get();
                                                        let mut st = String::from("width:100%;height:100%;display:block;");
                                                        if rot != 0 {
                                                            st.push_str(&format!("transform:rotate({rot}deg);"));
                                                        }
                                                        if inv {
                                                            st.push_str("filter:invert(0.92) hue-rotate(180deg);");
                                                        }
                                                        view! {
                                                            <img
                                                                class="page-img"
                                                                src=pimg.data_url
                                                                alt=alt
                                                                draggable="false"
                                                                style=st
                                                            />
                                                        }.into_any()
                                                    } else {
                                                        view! {
                                                            <div class="page-placeholder">
                                                                {i18n.tf("common.page_n", "Page {page}", &[("page", &src_page.to_string())])}
                                                            </div>
                                                        }.into_any()
                                                    }
                                                }}

                                                // Ink that is not part of the page image yet, see `InkSession::repaint`.
                                                <canvas
                                                    class="pdf-ink-canvas"
                                                    width="1"
                                                    height="1"
                                                    style=move || if invert_page_dark.get() {
                                                        "filter:invert(0.92) hue-rotate(180deg);"
                                                    } else {
                                                        ""
                                                    }
                                                ></canvas>

                                                // Active-page interactive overlays (text selection, edit boxes, draw, sign, etc.)
                                                <Show when=is_active_page>
                                                    // Transparent 1:1 Aligned Selectable Text Layer
                                                    <Show when=move || quick_mode.get() == QuickMode::Select && current_rotate_delta.get() == 0 && editable_content.with(Option::is_some)>
                                                        {move || {
                                                            let Some(content) = editable_content.get() else {
                                                                return ().into_any();
                                                            };
                                                            if content.page_number != src_page {
                                                                return ().into_any();
                                                            }
                                                            let page_w_pt = content.page_width_pt.max(1.0);
                                                            let page_h_pt = content.page_height_pt.max(1.0);
                                                            let highlights: Vec<tauri_api::SearchHighlight> = search_hits.with(|hits| hits.iter()
                                                                .filter(|hit| hit.page_number == src_page)
                                                                .flat_map(|hit| hit.matches.iter().flat_map(|m| m.highlights.iter().cloned()))
                                                                .collect());
                                                            let spans = content.text_blocks.into_iter().map(|tb| {
                                                                let fs_cqh = ((tb.font_size / page_h_pt) * 100.0).clamp(0.4, 25.0);
                                                                let target_w_pt = tb.width * page_w_pt;
                                                                let natural_w_pt = measure_text_width_at_100px(
                                                                    &tb.text,
                                                                    &tb.font_family,
                                                                    tb.is_bold,
                                                                    tb.is_italic,
                                                                )
                                                                .map(|w100| w100 * (tb.font_size / 100.0))
                                                                .unwrap_or(target_w_pt);
                                                                let scale_x = if natural_w_pt > 0.5 {
                                                                    (target_w_pt / natural_w_pt).clamp(0.45, 2.25)
                                                                } else {
                                                                    1.0
                                                                };
                                                                let css_family = css_font_family(&tb.font_family);
                                                                let weight = if tb.is_bold { "700" } else { "400" };
                                                                let font_style = if tb.is_italic { "italic" } else { "normal" };
                                                                let style_str = format!(
                                                                    "left:{:.4}%;top:{:.4}%;height:{:.4}%;font-size:{:.4}cqh;font-family:{css_family};font-weight:{weight};font-style:{font_style};transform:scaleX({:.4});",
                                                                    tb.x * 100.0,
                                                                    tb.y * 100.0,
                                                                    tb.height * 100.0,
                                                                    fs_cqh,
                                                                    scale_x,
                                                                );
                                                                let text_dir = if has_rtl_dominant(&tb.text) { "rtl" } else { "ltr" };
                                                                let ranges: Vec<_> = highlights.iter().filter(|h| h.op_index == tb.op_index)
                                                                    .map(|h| (h.start_byte, h.end_byte)).collect();
                                                                view! {
                                                                    <div class="pdf-text-span" dir=text_dir style=style_str>{highlighted_text_parts(&tb.text, &ranges).into_iter().map(|(text, matched)| {
                                                                        if matched {
                                                                            view! { <mark class="pdf-search-highlight">{text}</mark> }.into_any()
                                                                        } else {
                                                                            text.into_any()
                                                                        }
                                                                    }).collect_view()}</div>
                                                                }
                                                            }).collect_view();
                                                            view! {
                                                                <div class="pdf-text-layer">{spans}</div>
                                                            }.into_any()
                                                        }}
                                                    </Show>

                                                    // Clickable Bounding Boxes wrapped in container-type:size `.pdf-edit-layer` (fixes zoom-out scaling!)
                                                    <Show when=move || quick_mode.get() == QuickMode::EditContent && editable_content.with(Option::is_some)>
                                                        {move || {
                                                            let Some(content) = editable_content.get() else {
                                                                return ().into_any();
                                                            };
                                                            if content.page_number != src_page {
                                                                return ().into_any();
                                                            }
                                                            let shape_boxes = content.shape_blocks.into_iter().map(|shape| {
                                                                let selection = ObjectSelection {
                                                                    kind: EditableObjectKind::Shape,
                                                                    op_index: shape.op_index,
                                                                    rect: NormalizedRect { x: shape.x, y: shape.y, width: shape.width, height: shape.height },
                                                                };
                                                                let selected = move || selected_object.with(|s| s.is_some_and(|s| s.kind == selection.kind && s.op_index == selection.op_index));
                                                                view! {
                                                                    <div
                                                                        class=move || if selected() { "edit-bbox edit-bbox-shape selected" } else { "edit-bbox edit-bbox-shape" }
                                                                        style=move || {
                                                                            let r = object_drag.with(|d| d.filter(|d| d.kind == selection.kind && d.op_index == selection.op_index && d.page == src_page).map(|d| d.rect)).unwrap_or(selection.rect);
                                                                            format!("left:{}%;top:{}%;width:{}%;height:{}%;display:{}", r.x*100.0,r.y*100.0,r.width*100.0,r.height*100.0, if arrange_objects.get() { "block" } else { "none" })
                                                                        }
                                                                        title=move || i18n.t("studio.bbox_shape_arrange", "Drag shape to move; select then drag corner to resize")
                                                                        on:pointerdown=move |ev| start_existing_object_drag(ev, selection, None, false)
                                                                        on:pointermove=move_existing_object_drag
                                                                        on:pointerup=finish_existing_object_drag
                                                                        on:pointercancel=cancel_existing_object_drag
                                                                        on:lostpointercapture=cancel_existing_object_drag
                                                                        on:click=move |ev: leptos::ev::MouseEvent| ev.stop_propagation()
                                                                    >
                                                                        <div class="existing-object-resize-handle"
                                                                            style:display=move || if selected() && !busy.get() { "block" } else { "none" }
                                                                            on:pointerdown=move |ev| start_existing_object_drag(ev, selection, None, true)
                                                                        />
                                                                    </div>
                                                                }
                                                            }).collect_view();
                                                            let img_boxes = content.image_blocks.into_iter().map(|img| {
                                                                let op_idx = img.op_index;
                                                                let can_transform = img.can_transform;
                                                                let img_for_drag = img.clone();
                                                                let img_for_resize = img.clone();
                                                                let original = NormalizedRect { x: img.x, y: img.y, width: img.width, height: img.height };
                                                                let selection = ObjectSelection { kind: EditableObjectKind::Image, op_index: op_idx, rect: original };
                                                                let selected = move || selected_image_block.with(|s| s.as_ref().map(|b| b.op_index) == Some(op_idx));
                                                                let xobj_name = img.xobject_name.clone();
                                                                view! {
                                                                    <div
                                                                        class=move || if !can_transform { "edit-bbox edit-bbox-image object-unsupported" } else if selected() { "edit-bbox edit-bbox-image selected" } else { "edit-bbox edit-bbox-image" }
                                                                        style=move || {
                                                                            let r = object_drag.with(|d| d.filter(|d| d.kind == EditableObjectKind::Image && d.op_index == op_idx && d.page == src_page).map(|d| d.rect)).unwrap_or(original);
                                                                            format!("left:{}%;top:{}%;width:{}%;height:{}%", r.x*100.0,r.y*100.0,r.width*100.0,r.height*100.0)
                                                                        }
                                                                        title=move || if can_transform {
                                                                            i18n.tf("studio.bbox_img_move_title", "Drag to move, use the corner to resize ({name})", &[("name", &xobj_name)])
                                                                        } else {
                                                                            i18n.t("studio.bbox_img_unsupported", "Clipped or unsupported image placement; click to select for replacement or deletion")
                                                                        }
                                                                        on:pointerdown=move |ev: leptos::ev::PointerEvent| {
                                                                            if can_transform {
                                                                                start_existing_object_drag(ev, selection, Some(img_for_drag.clone()), false);
                                                                            } else {
                                                                                ev.stop_propagation();
                                                                                if ev.button() == 0 && !busy.get_untracked() {
                                                                                    set_selected_text_block.set(None);
                                                                                    set_selected_image_block.set(Some(img_for_drag.clone()));
                                                                                    set_selected_object.set(None);
                                                                                    set_object_drag.set(None);
                                                                                }
                                                                            }
                                                                        }
                                                                        on:pointermove=move_existing_object_drag
                                                                        on:pointerup=finish_existing_object_drag
                                                                        on:pointercancel=cancel_existing_object_drag
                                                                        on:lostpointercapture=cancel_existing_object_drag
                                                                        on:click=move |ev: leptos::ev::MouseEvent| ev.stop_propagation()
                                                                    >
                                                                        <div
                                                                            class="existing-object-resize-handle"
                                                                            style:display=move || if selected() && can_transform && !busy.get() { "block" } else { "none" }
                                                                            on:pointerdown=move |ev| start_existing_object_drag(ev, selection, Some(img_for_resize.clone()), true)
                                                                        />
                                                                    </div>
                                                                }
                                                            }).collect_view();

                                                            let page_h_pt = content.page_height_pt.max(1.0);
                                                            let mut col_l: Option<f32> = None;
                                                            let mut col_r: Option<f32> = None;
                                                            for b in &content.text_blocks {
                                                                if b.angle_deg.abs() > 0.5 {
                                                                    continue;
                                                                }
                                                                if b.x >= 0.03 && b.x <= 0.28 {
                                                                    col_l = Some(col_l.map_or(b.x, |c| c.min(b.x)));
                                                                }
                                                                let br = b.x + b.width;
                                                                if (0.72..=0.97).contains(&br) {
                                                                    col_r = Some(col_r.map_or(br, |c| c.max(br)));
                                                                }
                                                            }
                                                            let (col_nx0, col_nx1) = match (col_l, col_r) {
                                                                (Some(l), Some(r)) if r - l >= 0.45 => (l, r),
                                                                (Some(l), _) => (l, (1.0 - l).max(l + 0.45).min(0.96)),
                                                                (_, Some(r)) => ((1.0 - r).min(r - 0.45).max(0.04), r),
                                                                _ => (0.09, 0.91),
                                                            };
                                                            let txt_boxes = content.text_blocks.into_iter().map(|tb| {
                                                                let op_idx = tb.op_index;
                                                                let tb_for_click = tb.clone();
                                                                let tb_orig_x = tb.x;
                                                                let tb_orig_y = tb.y;
                                                                let tb_w = tb.width;
                                                                let tb_h = tb.height;
                                                                let tb_font_name = tb.font_name.clone();
                                                                let can_transform = tb.can_transform;
                                                                let selection = ObjectSelection {
                                                                    kind: EditableObjectKind::Text, op_index: op_idx,
                                                                    rect: NormalizedRect { x: tb_orig_x, y: tb_orig_y, width: tb_w, height: tb_h },
                                                                };
                                                                let arranged = move || selected_object.with(|s| s.is_some_and(|s| s.kind == EditableObjectKind::Text && s.op_index == op_idx));
                                                                let is_sel = move || {
                                                                    selected_text_block.with(|s| s.as_ref().map(|b| b.op_index) == Some(op_idx))
                                                                };
                                                                let box_style = move || {
                                                                    if arrange_objects.get() {
                                                                        let r = object_drag.with(|d| d.filter(|d| d.kind == EditableObjectKind::Text && d.op_index == op_idx && d.page == src_page).map(|d| d.rect)).unwrap_or(selection.rect);
                                                                        return format!("left:{}%;top:{}%;width:{}%;height:{}%", r.x*100.0,r.y*100.0,r.width*100.0,r.height*100.0);
                                                                    }
                                                                    if is_sel() {
                                                                        let pos_ov = edit_block_pos_override.get();
                                                                        let (bx, by) = pos_ov.unwrap_or((tb_orig_x, tb_orig_y));
                                                                        let n_lines = edit_block_value.get().split('\n').count().max(1) as f32;
                                                                        let eff_h = (tb_h * n_lines).min(0.85);
                                                                        let (fx, fw) = if edit_block_align_explicit.get() {
                                                                            (col_nx0, (col_nx1 - col_nx0).max(tb_w))
                                                                        } else if pos_ov.is_none() {
                                                                            match edit_block_align.get().as_str() {
                                                                                "center" => {
                                                                                    let cx = tb_orig_x + tb_w * 0.5;
                                                                                    let half = (cx - 0.04).min(0.96 - cx).max(tb_w * 0.5);
                                                                                    (cx - half, half * 2.0)
                                                                                }
                                                                                "right" => {
                                                                                    let right = (tb_orig_x + tb_w).min(0.96);
                                                                                    let lx = col_nx0.min(tb_orig_x);
                                                                                    (lx, (right - lx).max(tb_w))
                                                                                }
                                                                                _ => (
                                                                                    tb_orig_x,
                                                                                    (col_nx1 - tb_orig_x).max(tb_w).min(0.96 - tb_orig_x),
                                                                                ),
                                                                            }
                                                                        } else {
                                                                            (bx, (0.96 - bx).max(tb_w))
                                                                        };
                                                                        format!(
                                                                            "left:{}%;top:{}%;width:{}%;height:{}%",
                                                                            fx * 100.0,
                                                                            by * 100.0,
                                                                            fw * 100.0,
                                                                            eff_h * 100.0
                                                                        )
                                                                    } else {
                                                                        format!(
                                                                            "left:{}%;top:{}%;width:{}%;height:{}%",
                                                                            tb_orig_x * 100.0,
                                                                            tb_orig_y * 100.0,
                                                                            tb_w * 100.0,
                                                                            tb_h * 100.0
                                                                        )
                                                                    }
                                                                };
                                                                let orig_text_for_title = tb.text.clone();
                                                                let orig_fn_sv = StoredValue::new(tb_font_name.clone());
                                                                view! {
                                                                    <div
                                                                        class=move || {
                                                                            if arrange_objects.get() {
                                                                                if arranged() { "edit-bbox edit-bbox-text object-arrange selected" }
                                                                                else if can_transform { "edit-bbox edit-bbox-text object-arrange" }
                                                                                else { "edit-bbox edit-bbox-text object-unsupported" }
                                                                            } else if is_sel() {
                                                                                "edit-bbox edit-bbox-text selected"
                                                                            } else {
                                                                                "edit-bbox edit-bbox-text"
                                                                            }
                                                                        }
                                                                        style=box_style
                                                                        title=move || if arrange_objects.get() {
                                                                            if can_transform { i18n.t("studio.bbox_text_arrange", "Drag text to move; select then drag corner to resize") }
                                                                            else { i18n.t("studio.bbox_text_unsupported", "This text block cannot be moved without altering other content") }
                                                                        } else { i18n.tf("studio.bbox_txt_title", "Click to edit in-place: \"{text}\"", &[("text", &orig_text_for_title)]) }
                                                                        on:pointerdown=move |ev| {
                                                                            if arrange_objects.get_untracked() && can_transform {
                                                                                start_existing_object_drag(ev, selection, None, false);
                                                                            }
                                                                        }
                                                                        on:pointermove=move_existing_object_drag
                                                                        on:pointerup=finish_existing_object_drag
                                                                        on:pointercancel=cancel_existing_object_drag
                                                                        on:lostpointercapture=cancel_existing_object_drag
                                                                        on:click=move |ev: leptos::ev::MouseEvent| {
                                                                            ev.stop_propagation();
                                                                            if arrange_objects.get_untracked() { return; }
                                                                            if !is_sel() {
                                                                                set_selected_image_block.set(None);
                                                                                set_selected_object.set(None);
                                                                                set_object_drag.set(None);
                                                                                set_edit_block_value.set(tb_for_click.text.clone());
                                                                                set_edit_block_font_size.set(tb_for_click.font_size);
                                                                                set_edit_block_font_family.set("original".to_string());
                                                                                set_edit_block_bold.set(
                                                                                    tb_for_click.is_bold
                                                                                        || tb_for_click.font_name.to_ascii_lowercase().contains("bold")
                                                                                );
                                                                                set_edit_block_italic.set(
                                                                                    tb_for_click.is_italic
                                                                                        || tb_for_click.font_name.to_ascii_lowercase().contains("italic")
                                                                                        || tb_for_click.font_name.to_ascii_lowercase().contains("oblique")
                                                                                );
                                                                                set_edit_block_underline.set(false);
                                                                                set_edit_block_strikethrough.set(false);
                                                                                set_edit_block_color_hex.set(rgb_to_hex(tb_for_click.color));
                                                                                set_edit_block_align.set(if tb_for_click.detected_align.is_empty() {
                                                                                    "left".to_string()
                                                                                } else {
                                                                                    tb_for_click.detected_align.clone()
                                                                                });
                                                                                set_edit_block_align_explicit.set(false);
                                                                                set_edit_block_highlight.set(None);
                                                                                set_edit_block_script.set("normal".to_string());
                                                                                set_edit_block_letter_spacing.set(0.0);
                                                                                set_edit_block_line_height.set(1.2);
                                                                                set_edit_block_pos_override.set(None);
                                                                                set_popover_offset.set((0.0, 0.0));
                                                                                set_selected_text_block.set(Some(tb_for_click.clone()));
                                                                                match edit_dock.get_untracked() {
                                                                                    EditDock::Left => set_left_open.set(true),
                                                                                    EditDock::Right => set_right_tab.set(Some(RightDrawerTab::TextEdit)),
                                                                                    EditDock::Float => {}
                                                                                }
                                                                            }
                                                                        }
                                                                    >
                                                                        <div class="existing-object-resize-handle"
                                                                            style:display=move || if arrange_objects.get() && arranged() && !busy.get() { "block" } else { "none" }
                                                                            on:pointerdown=move |ev| start_existing_object_drag(ev, selection, None, true)
                                                                        />
                                                                        <Show when=is_sel>
                                                                            <div
                                                                                class="inline-bbox-drag-handle"
                                                                                on:pointerdown=move |ev: leptos::ev::PointerEvent| {
                                                                                    ev.stop_propagation();
                                                                                    if let Some(el) = ev.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
                                                                                        let _ = el.set_pointer_capture(ev.pointer_id());
                                                                                    }
                                                                                    let (ox, oy) = edit_block_pos_override.get_untracked().unwrap_or((tb_orig_x, tb_orig_y));
                                                                                    set_edit_block_align_explicit.set(false);
                                                                                    bbox_drag.set_value(Some((ev.client_x(), ev.client_y(), ox, oy)));
                                                                                }
                                                                                on:pointermove=move |ev: leptos::ev::PointerEvent| {
                                                                                    if let Some((sx, sy, ox, oy)) = bbox_drag.get_value()
                                                                                        && let Some(stage) = active_stage_el(active_index.get_untracked())
                                                                                    {
                                                                                        let b = stage.get_bounding_client_rect();
                                                                                        if b.width() > 0.0 && b.height() > 0.0 {
                                                                                            let nx = (ox + (ev.client_x() - sx) as f32 / b.width() as f32).clamp(0.0, 0.96);
                                                                                            let ny = (oy + (ev.client_y() - sy) as f32 / b.height() as f32).clamp(0.0, 0.96);
                                                                                            set_edit_block_pos_override.set(Some((nx, ny)));
                                                                                        }
                                                                                    }
                                                                                }
                                                                                on:pointerup=move |_| bbox_drag.set_value(None)
                                                                                on:pointercancel=move |_| bbox_drag.set_value(None)
                                                                            >
                                                                                {move || i18n.t("editor.drag_box", "Move")}
                                                                            </div>
                                                                            <textarea
                                                                                class="inline-bbox-editor"
                                                                                dir="auto"
                                                                                style=move || {
                                                                                    let script_scale = if matches!(edit_block_script.get().as_str(), "sub" | "sup") {
                                                                                        0.62
                                                                                    } else {
                                                                                        1.0
                                                                                    };
                                                                                    let fs_cqh = ((edit_block_font_size.get() * script_scale / page_h_pt) * 100.0).clamp(0.45, 22.0);
                                                                                    let fam = orig_fn_sv.with_value(|name| family_to_css(&edit_block_font_family.get(), name));
                                                                                    let fw = if edit_block_bold.get() { "700" } else { "400" };
                                                                                    let fst = if edit_block_italic.get() { "italic" } else { "normal" };
                                                                                    let dec = match (edit_block_underline.get(), edit_block_strikethrough.get()) {
                                                                                        (true, true) => "underline line-through",
                                                                                        (true, false) => "underline",
                                                                                        (false, true) => "line-through",
                                                                                        (false, false) => "none",
                                                                                    };
                                                                                    let col = edit_block_color_hex.get();
                                                                                    let bg = edit_block_highlight.get().unwrap_or_else(|| "rgba(255,255,255,0.94)".to_string());
                                                                                    let align = edit_block_align.get();
                                                                                    let ls = edit_block_letter_spacing.get();
                                                                                    let lh = edit_block_line_height.get();
                                                                                    format!(
                                                                                        "font-family:{fam};font-size:{fs_cqh:.3}cqh;font-weight:{fw};font-style:{fst};text-decoration:{dec};color:{col};background:{bg};text-align:{align};letter-spacing:{ls:.2}px;line-height:{lh:.2}"
                                                                                    )
                                                                                }
                                                                                prop:value=move || edit_block_value.get()
                                                                                on:input=move |ev| set_edit_block_value.set(event_target_value(&ev))
                                                                                on:click=move |ev: leptos::ev::MouseEvent| ev.stop_propagation()
                                                                                on:pointerdown=move |ev: leptos::ev::PointerEvent| ev.stop_propagation()
                                                                            />
                                                                        </Show>
                                                                    </div>
                                                                }
                                                            }).collect_view();

                                                            view! {
                                                                <div class="pdf-edit-layer">
                                                                    {shape_boxes}{img_boxes}
                                                                    {txt_boxes}
                                                                </div>
                                                            }.into_any()
                                                        }}

                                                        {move || {
                                                            if edit_dock.get() == EditDock::Float {
                                                                selected_text_block.get().map(|tb| render_word_editor(tb, true)).into_any()
                                                            } else {
                                                                ().into_any()
                                                            }
                                                        }}
                                                    </Show>

                                                    // Live Add Text preview (draggable + 1:1 anchor parity with annotate.rs)
                                                    <Show when=move || quick_mode.get() == QuickMode::Text>
                                                        <div
                                                            style=move || {
                                                                let p = text_pos.get();
                                                                let col = text_color_hex.get();
                                                                let sc = if matches!(text_script.get().as_str(), "sub" | "sup") { 0.62 } else { 1.0 };
                                                                let sz = text_size.get() * sc * visual_zoom.get();
                                                                let fam = family_to_css(&text_family.get(), "");
                                                                let fw = if text_bold.get() { "700" } else { "400" };
                                                                let fst = if text_italic.get() { "italic" } else { "normal" };
                                                                let dec = match (text_underline.get(), text_strikethrough.get()) {
                                                                    (true, true) => "underline line-through",
                                                                    (true, false) => "underline",
                                                                    (false, true) => "line-through",
                                                                    (false, false) => "none",
                                                                };
                                                                let bg = text_highlight.get().unwrap_or_else(|| "rgba(255,255,255,0.72)".to_string());
                                                                let al = text_align.get();
                                                                let tx = match al.as_str() {
                                                                    "center" => "transform:translateX(-50%);",
                                                                    "right" => "transform:translateX(-100%);",
                                                                    _ => "",
                                                                };
                                                                format!(
                                                                    "position:absolute;left:{}%;top:{}%;{tx}color:{col};font-family:{fam};font-size:{sz:.2}px;font-weight:{fw};font-style:{fst};text-decoration:{dec};text-align:{al};border:1px dashed var(--blue);padding:0;background:{bg};cursor:move;pointer-events:auto;line-height:1.28;white-space:pre;user-select:none",
                                                                    p.x * 100.0,
                                                                    p.y * 100.0,
                                                                )
                                                            }
                                                            on:pointerdown=move |ev: leptos::ev::PointerEvent| {
                                                                ev.stop_propagation();
                                                                if let Some(el) = ev.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
                                                                    let _ = el.set_pointer_capture(ev.pointer_id());
                                                                }
                                                                let cur = text_pos.get_untracked();
                                                                text_drag.set_value(Some((ev.client_x(), ev.client_y(), cur.x, cur.y)));
                                                            }
                                                            on:pointermove=move |ev: leptos::ev::PointerEvent| {
                                                                if let Some((sx, sy, ox, oy)) = text_drag.get_value()
                                                                    && let Some(stage) = active_stage_el(active_index.get_untracked())
                                                                {
                                                                    let b = stage.get_bounding_client_rect();
                                                                    if b.width() > 0.0 && b.height() > 0.0 {
                                                                        let nx = (ox + (ev.client_x() - sx) as f32 / b.width() as f32).clamp(0.0, 0.98);
                                                                        let ny = (oy + (ev.client_y() - sy) as f32 / b.height() as f32).clamp(0.0, 0.98);
                                                                        set_text_pos.set(NormPoint { x: nx, y: ny });
                                                                    }
                                                                }
                                                            }
                                                            on:pointerup=move |_| text_drag.set_value(None)
                                                            on:pointercancel=move |_| text_drag.set_value(None)
                                                        >
                                                            {move || text_draft.get()}
                                                        </div>
                                                    </Show>

                                                    // Live Sticky Note pin preview (scaled to PDF 18pt marker and draggable)
                                                    <Show when=move || quick_mode.get() == QuickMode::Comment>
                                                        <div
                                                            style=move || {
                                                                let p = note_pos.get();
                                                                let vis = visual_zoom.get();
                                                                let side = (18.0 * vis).max(10.0);
                                                                let fpx = (11.0 * vis).max(7.0);
                                                                format!(
                                                                    "position:absolute;left:{}%;top:{}%;width:{side:.1}px;height:{side:.1}px;font-size:{fpx:.1}px;border-radius:3px;background:#facc15;border:1.5px solid #a16207;color:#422006;display:grid;place-items:center;font-weight:900;cursor:move;pointer-events:auto;user-select:none",
                                                                    p.x * 100.0,
                                                                    p.y * 100.0
                                                                )
                                                            }
                                                            on:pointerdown=move |ev: leptos::ev::PointerEvent| {
                                                                ev.stop_propagation();
                                                                if let Some(el) = ev.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
                                                                    let _ = el.set_pointer_capture(ev.pointer_id());
                                                                }
                                                                let cur = note_pos.get_untracked();
                                                                note_drag.set_value(Some((ev.client_x(), ev.client_y(), cur.x, cur.y)));
                                                            }
                                                            on:pointermove=move |ev: leptos::ev::PointerEvent| {
                                                                if let Some((sx, sy, ox, oy)) = note_drag.get_value()
                                                                    && let Some(stage) = active_stage_el(active_index.get_untracked())
                                                                {
                                                                    let b = stage.get_bounding_client_rect();
                                                                    if b.width() > 0.0 && b.height() > 0.0 {
                                                                        let nx = (ox + (ev.client_x() - sx) as f32 / b.width() as f32).clamp(0.0, 0.98);
                                                                        let ny = (oy + (ev.client_y() - sy) as f32 / b.height() as f32).clamp(0.0, 0.98);
                                                                        set_note_pos.set(NormPoint { x: nx, y: ny });
                                                                    }
                                                                }
                                                            }
                                                            on:pointerup=move |_| note_drag.set_value(None)
                                                            on:pointercancel=move |_| note_drag.set_value(None)
                                                        >
                                                            "!"
                                                        </div>
                                                    </Show>

                                                    // Draggable + Corner-Resizable Overlays (Signature, Insert Image, Highlight, Redact, Stamp)
                                                    <Show when=move || {
                                                        let m = quick_mode.get();
                                                        (m == QuickMode::Sign && pending_sig.with(Option::is_some))
                                                            || (m == QuickMode::CertSign && cert_field.with(Option::is_none))
                                                            || m == QuickMode::Highlight
                                                            || m == QuickMode::Redact
                                                            || m == QuickMode::Stamp
                                                            || (m == QuickMode::InsertImage && pending_insert_image.with(Option::is_some))
                                                    }>
                                                        <div
                                                            class=move || match quick_mode.get() {
                                                                QuickMode::Sign | QuickMode::InsertImage => "overlay-box selected overlay-sig",
                                                                QuickMode::CertSign => "overlay-box selected overlay-sig overlay-cert",
                                                                QuickMode::Highlight => "overlay-box selected overlay-highlight",
                                                                QuickMode::Redact => "overlay-box selected overlay-redact",
                                                                _ => "overlay-box selected overlay-stamp",
                                                            }
                                                            style=move || {
                                                                let r = overlay_rect.get();
                                                                let mut s = format!(
                                                                    "left:{}%;top:{}%;width:{}%;height:{}%;",
                                                                    r.x * 100.0,
                                                                    r.y * 100.0,
                                                                    r.width * 100.0,
                                                                    r.height * 100.0
                                                                );
                                                                if quick_mode.get() == QuickMode::Stamp {
                                                                    let preset = STAMP_PRESETS[stamp_index.get().min(STAMP_PRESETS.len() - 1)];
                                                                    s.push_str(&format!("color:{};border-color:{};", preset.css, preset.css));
                                                                }
                                                                s
                                                            }
                                                            on:pointerdown=move |ev| start_overlay_drag(ev, DragKind::Move)
                                                            on:pointermove=move_overlay_drag
                                                            on:pointerup=end_overlay_drag
                                                        >
                                                            {move || match quick_mode.get() {
                                                                QuickMode::Sign => pending_sig.get().map(|src| {
                                                                    view! { <img src=src alt="Signature" /> }
                                                                }).into_any(),
                                                                QuickMode::CertSign => view! {
                                                                    <span>{move || i18n.t("certsign.box", "Digital signature")}</span>
                                                                }.into_any(),
                                                                QuickMode::Stamp => {
                                                                    let preset = STAMP_PRESETS[stamp_index.get().min(STAMP_PRESETS.len() - 1)];
                                                                    let r = overlay_rect.get();
                                                                    let fpx = (r.height * base_h * visual_zoom.get() * 0.34).clamp(6.5, 34.0);
                                                                    view! { <span style=format!("font-size:{fpx:.1}px;line-height:1;white-space:nowrap;overflow:hidden")>{i18n.t(preset.key, preset.label)}</span> }.into_any()
                                                                }
                                                                QuickMode::InsertImage => {
                                                                    if let Some(src) = pending_insert_image_preview.get() {
                                                                        view! { <img src=src alt="Image preview" /> }.into_any()
                                                                    } else {
                                                                        view! {
                                                                            <div style="display:grid;place-items:center;height:100%;font-size:12px;font-weight:600;color:var(--blue)">
                                                                                {move || i18n.t("studio.image_box", "Image Placement Box")}
                                                                            </div>
                                                                        }.into_any()
                                                                    }
                                                                }
                                                                _ => ().into_any(),
                                                            }}
                                                            <div
                                                                class="resize-handle resize-handle-nw"
                                                                on:pointerdown=move |ev| start_overlay_drag(ev, DragKind::ResizeNW)
                                                                on:pointermove=move_overlay_drag
                                                                on:pointerup=end_overlay_drag
                                                                title=move || i18n.t("ui.drag_resize", "Drag to resize")
                                                            />
                                                            <div
                                                                class="resize-handle resize-handle-ne"
                                                                on:pointerdown=move |ev| start_overlay_drag(ev, DragKind::ResizeNE)
                                                                on:pointermove=move_overlay_drag
                                                                on:pointerup=end_overlay_drag
                                                                title=move || i18n.t("ui.drag_resize", "Drag to resize")
                                                            />
                                                            <div
                                                                class="resize-handle resize-handle-sw"
                                                                on:pointerdown=move |ev| start_overlay_drag(ev, DragKind::ResizeSW)
                                                                on:pointermove=move_overlay_drag
                                                                on:pointerup=end_overlay_drag
                                                                title=move || i18n.t("ui.drag_resize", "Drag to resize")
                                                            />
                                                            <div
                                                                class="resize-handle resize-handle-se"
                                                                on:pointerdown=move |ev| start_overlay_drag(ev, DragKind::ResizeSE)
                                                                on:pointermove=move_overlay_drag
                                                                on:pointerup=end_overlay_drag
                                                                title=move || i18n.t("ui.drag_resize", "Drag to resize")
                                                            />
                                                        </div>
                                                    </Show>
                                                </Show>

                                                // Floating marker palette for the current text selection (Select mode)
                                                <Show when=move || {
                                                    is_active_page()
                                                        && quick_mode.get() == QuickMode::Select
                                                        && selection_popover.with(Option::is_some)
                                                }>
                                                    {move || {
                                                        selection_popover.get().map(|pop| {
                                                            let style = if pop.below {
                                                                format!(
                                                                    "left:{:.3}%;top:{:.3}%;transform:translate(-50%,10px);",
                                                                    pop.anchor_x * 100.0,
                                                                    pop.anchor_y * 100.0
                                                                )
                                                            } else {
                                                                format!(
                                                                    "left:{:.3}%;top:{:.3}%;transform:translate(-50%,calc(-100% - 8px));",
                                                                    pop.anchor_x * 100.0,
                                                                    pop.anchor_y * 100.0
                                                                )
                                                            };
                                                            view! {
                                                                <div
                                                                    class="text-highlight-popover"
                                                                    style=style
                                                                    role="toolbar"
                                                                    aria-label=move || i18n.t("editor.highlight", "Highlight")
                                                                    // Keep the browser selection alive while a swatch is pressed.
                                                                    on:mousedown=move |ev: leptos::ev::MouseEvent| ev.prevent_default()
                                                                    on:pointerdown=move |ev: leptos::ev::PointerEvent| ev.stop_propagation()
                                                                >
                                                                    <span class="text-highlight-popover-title">
                                                                        {move || i18n.t("editor.highlight", "Highlight")}
                                                                    </span>
                                                                    {HIGHLIGHT_SWATCHES.iter().copied().zip(HIGHLIGHT_SWATCH_NAMES.iter().copied()).map(|(hex, (key, fallback))| {
                                                                        let hex_owned = hex.to_string();
                                                                        let hex_css = hex.to_string();
                                                                        view! {
                                                                            <button
                                                                                type="button"
                                                                                class="wb-swatch"
                                                                                style=format!("background:{hex_css}")
                                                                                title=move || i18n.t(key, fallback)
                                                                                aria-label=move || i18n.t(key, fallback)
                                                                                on:click=move |ev: leptos::ev::MouseEvent| {
                                                                                    ev.stop_propagation();
                                                                                    apply_text_highlight(hex_owned.clone());
                                                                                }
                                                                            />
                                                                        }
                                                                    }).collect_view()}
                                                                    <input
                                                                        type="color"
                                                                        class="wb-swatch"
                                                                        style="padding:0;border:1px solid var(--border-strong);cursor:pointer;background:transparent"
                                                                        title=move || i18n.t("editor.custom_color", "Custom highlight color")
                                                                        aria-label=move || i18n.t("editor.custom_color", "Custom highlight color")
                                                                        prop:value=move || custom_highlight_hex.get()
                                                                        on:input=move |ev| {
                                                                            let hex = normalize_custom_hex_color(&event_target_value(&ev));
                                                                            tauri_api::storage_set("paperbat.studio.custom_highlight_hex", &hex);
                                                                            set_custom_highlight_hex.set(hex.clone());
                                                                            set_marker_hex.set(hex);
                                                                        }
                                                                    />
                                                                    <span style="width:1px;height:16px;background:var(--border-strong);margin:0 2px" />
                                                                    <button
                                                                        type="button"
                                                                        class="btn btn-sm"
                                                                        style="min-width:22px;height:22px;padding:0 5px;font-weight:700;text-decoration:underline"
                                                                        title=move || i18n.t("editor.underline", "Underline")
                                                                        aria-label=move || i18n.t("editor.underline", "Underline")
                                                                        on:click=move |ev: leptos::ev::MouseEvent| {
                                                                            ev.stop_propagation();
                                                                            apply_text_markup(marker_hex.get_untracked(), "underline");
                                                                        }
                                                                    >"U"</button>
                                                                    <button
                                                                        type="button"
                                                                        class="btn btn-sm"
                                                                        style="min-width:22px;height:22px;padding:0 5px;font-weight:700;text-decoration:line-through"
                                                                        title=move || i18n.t("editor.strikethrough", "Strikethrough")
                                                                        aria-label=move || i18n.t("editor.strikethrough", "Strikethrough")
                                                                        on:click=move |ev: leptos::ev::MouseEvent| {
                                                                            ev.stop_propagation();
                                                                            apply_text_markup(marker_hex.get_untracked(), "strikeout");
                                                                        }
                                                                    >"S"</button>
                                                                </div>
                                                            }
                                                        })
                                                    }}
                                                </Show>

                                                // Live 2D measurement preview overlay
                                                <Show when=move || right_tab.get() == Some(RightDrawerTab::Measure) && src_page == current_source_page.get()>
                                                    {move || {
                                                        let pts = meas_points.get();
                                                        if pts.len() < 2 {
                                                            return ().into_any();
                                                        }
                                                        let kind = meas_kind.get();
                                                        let color = home_prefs.get().measure_color;
                                                        let pts_attr = pts
                                                            .iter()
                                                            .map(|(x, y)| format!("{x:.2},{y:.2}"))
                                                            .collect::<Vec<_>>()
                                                            .join(" ");
                                                        let close = matches!(kind.as_str(), "perimeter" | "area") && pts.len() >= 3;
                                                        let (cx, cy) = pts.iter().fold((0.0_f32, 0.0_f32), |(sx, sy), (x, y)| (sx + x, sy + y));
                                                        let n = pts.len() as f32;
                                                        let mx = cx / n;
                                                        let my = cy / n;
                                                        let page_info = tab.with(|t| {
                                                            t.meta.pages.iter().find(|p| p.page_number == src_page).map(|p| (p.width_pt, p.height_pt))
                                                        }).unwrap_or((612.0, 792.0));
                                                        let label = compute_live_measurement(
                                                            page_info.0,
                                                            page_info.1,
                                                            &kind,
                                                            &pts,
                                                            &meas_unit.get(),
                                                            &meas_scale.get(),
                                                            home_prefs.get().measure_precision,
                                                        )
                                                        .map(|(_, s)| s)
                                                        .unwrap_or_default();
                                                        let poly_style = format!("stroke:{color};stroke-width:0.5;fill:{};", if kind == "area" { "rgba(15,118,110,0.14)" } else { "none" });
                                                        let badge_style = format!("position:absolute;left:{mx:.2}%;top:{my:.2}%;transform:translate(-50%,-120%);background:var(--bg-card-elevated);border:1.5px solid {color};color:{color};font-size:11px;font-weight:700;padding:2px 6px;border-radius:999px;white-space:nowrap;");
                                                        view! {
                                                            <div style="position:absolute;inset:0;pointer-events:none;z-index:7">
                                                                <svg viewBox="0 0 100 100" preserveAspectRatio="none" style="width:100%;height:100%">
                                                                    {if close {
                                                                        view! { <polygon points=pts_attr style=poly_style /> }.into_any()
                                                                    } else {
                                                                        view! { <polyline points=pts_attr style=poly_style /> }.into_any()
                                                                    }}
                                                                </svg>
                                                                {(!label.is_empty()).then(|| view! {
                                                                    <span style=badge_style>{label}</span>
                                                                })}
                                                            </div>
                                                        }.into_any()
                                                    }}
                                                </Show>

                                                // Passive low-confidence OCR suspect highlights
                                                <Show when=move || show_ocr_suspects.get() && !ocr_last_pages.get().is_empty()>
                                                    {move || {
                                                        let last = ocr_last_pages.get();
                                                        let thr = ocr_min_conf.get();
                                                        let (_, _, suspects) = collect_ocr_suspects(&last, thr);
                                                        suspects
                                                            .into_iter()
                                                            .filter(|s| s.page == src_page)
                                                            .map(|s| {
                                                                let style_str = format!(
                                                                    "position:absolute;pointer-events:none;left:{:.3}%;top:{:.3}%;width:{:.3}%;height:{:.3}%;background:rgba(245,158,11,0.28);border:1.5px solid rgba(217,119,6,0.85);border-radius:2px;z-index:6;",
                                                                    s.x.clamp(0.0, 1.0) * 100.0,
                                                                    s.y.clamp(0.0, 1.0) * 100.0,
                                                                    s.width.clamp(0.005, 1.0) * 100.0,
                                                                    s.height.clamp(0.008, 1.0) * 100.0,
                                                                );
                                                                let tip = format!("{} ({:.0}%)", s.text, s.confidence_pct);
                                                                view! { <div style=style_str title=tip /> }
                                                            })
                                                            .collect_view()
                                                    }}
                                                </Show>

                                                // Document-wide comment & drawing markers with bidirectional focus
                                                <div class="pdf-annot-layer">
                                                    {move || {
                                                        let page_annots: Vec<DocumentAnnotation> = annotations
                                                            .get()
                                                            .into_iter()
                                                            .filter(|a| a.page == src_page)
                                                            .collect();
                                                        let box_sz = comment_box_size.get();
                                                        let blink = comment_blink.get();
                                                        page_annots.into_iter().map(|annot| {
                                                            let id = annot.id.clone();
                                                            let id_cls = id.clone();
                                                            let marker_id = format!("pdf-annot-{id}");
                                                            let annot_click = annot.clone();
                                                            if annot.kind == "comment" {
                                                                let is_done = annot.done;
                                                                let title_txt = if annot.contents.trim().is_empty() {
                                                                    "Comment".to_string()
                                                                } else {
                                                                    annot.contents.clone()
                                                                };
                                                                let font_px = ((box_sz as f32) * 0.55).round().max(10.0) as u32;
                                                                let style_str = format!(
                                                                    "left:{:.3}%;top:{:.3}%;width:{box_sz}px;height:{box_sz}px;font-size:{font_px}px;",
                                                                    annot.rect.x * 100.0,
                                                                    annot.rect.y * 100.0,
                                                                );
                                                                view! {
                                                                    <button
                                                                        type="button"
                                                                        id=marker_id
                                                                        class=move || {
                                                                            let mut c = String::from("pdf-annot-marker");
                                                                            if is_done {
                                                                                c.push_str(" done");
                                                                            }
                                                                            if focused_annot_id.get().as_deref() == Some(id_cls.as_str()) {
                                                                                c.push_str(" pdf-annot-focused");
                                                                            }
                                                                            if blink {
                                                                                c.push_str(" pdf-annot-blink");
                                                                            }
                                                                            c
                                                                        }
                                                                        style=style_str
                                                                        title=title_txt
                                                                        on:click=move |ev: leptos::ev::MouseEvent| {
                                                                            ev.stop_propagation();
                                                                            focus_annotation(annot_click.clone(), true);
                                                                        }
                                                                    >
                                                                        {move || if is_done {
                                                                            "v".into_any()
                                                                        } else {
                                                                            let icon_sz = ((box_sz as f32) * 0.56).round().max(10.0) as u16;
                                                                            match comment_icon_style.get().as_str() {
                                                                                "note" => svg_icon(IC_COMMENT, icon_sz, "currentColor").into_any(),
                                                                                "pin" => svg_icon(IC_PIN, icon_sz, "currentColor").into_any(),
                                                                                "flag" => svg_icon(IC_BOOKMARK, icon_sz, "currentColor").into_any(),
                                                                                "star" => svg_icon(IC_STAR, icon_sz, "currentColor").into_any(),
                                                                                "dot" => "•".into_any(),
                                                                                _ => "!".into_any(),
                                                                            }
                                                                        }}
                                                                    </button>
                                                                }.into_any()
                                                            } else {
                                                                let title_txt = if annot.subtype.is_empty() {
                                                                    "Drawing".to_string()
                                                                } else {
                                                                    annot.subtype.clone()
                                                                };
                                                                // Highlights/underlines/strikeouts are painted into the page content, and
                                                                // handwriting can span the page: their marker box must not swallow
                                                                // text-selection drags.
                                                                let passive = matches!(
                                                                    annot.subtype.as_str(),
                                                                    "Highlight" | "Underline" | "StrikeOut" | "Ink"
                                                                );
                                                                let style_str = format!(
                                                                    "left:{:.3}%;top:{:.3}%;width:{:.3}%;height:{:.3}%;",
                                                                    annot.rect.x * 100.0,
                                                                    annot.rect.y * 100.0,
                                                                    annot.rect.width * 100.0,
                                                                    annot.rect.height * 100.0,
                                                                );
                                                                view! {
                                                                    <div
                                                                        id=marker_id
                                                                        class=move || {
                                                                            let is_focused = focused_annot_id.get().as_deref() == Some(id_cls.as_str());
                                                                            let mut c = String::from("pdf-annot-drawing");
                                                                            if passive {
                                                                                c.push_str(" pdf-annot-passive");
                                                                            }
                                                                            if is_focused {
                                                                                c.push_str(" pdf-annot-focused");
                                                                                if blink {
                                                                                    c.push_str(" pdf-annot-blink");
                                                                                }
                                                                            }
                                                                            c
                                                                        }
                                                                        style=style_str
                                                                        title=title_txt
                                                                        on:click=move |ev: leptos::ev::MouseEvent| {
                                                                            ev.stop_propagation();
                                                                            focus_annotation(annot_click.clone(), true);
                                                                        }
                                                                    />
                                                                }.into_any()
                                                            }
                                                        }).collect_view()
                                                    }}
                                                </div>
                                            </div>
                                        }
                                    }).collect_view()}
                                </div>
                            }
                        }}
                    </div>

                    // Bottom Floating Quick Pill (Settings -> Viewer & Print -> Show bottom quick bar)
                    <Show when=move || home_prefs.get().show_bottom_bar>
                        <div class="bottom-pill">
                            <button
                                type="button"
                                class="chrome-btn"
                                on:click=move |_| set_right_tab.set(Some(RightDrawerTab::Summary))
                            >
                                {svg_icon(IC_SPARKLES, 14, "#c084fc")}
                                " " {move || i18n.t("studio.quick_summary", "Quick summary")}
                            </button>
                            <button
                                type="button"
                                class="chrome-btn"
                                on:click=move |_| {
                                    set_left_open.set(true);
                                    set_active_tool.set(Some(StudioToolId::Edit));
                                    activate_mode(QuickMode::EditContent);
                                }
                            >
                                {svg_icon(IC_EDIT, 14, "#38bdf8")}
                                " " {move || i18n.t("tools.edit.label", "Edit PDF")}
                            </button>
                            <button
                                type="button"
                                class="chrome-btn"
                                on:click=move |_| {
                                    set_left_open.set(true);
                                    set_active_tool.set(Some(StudioToolId::Stamp));
                                    activate_mode(QuickMode::Stamp);
                                }
                            >
                                {svg_icon(IC_STAMP, 14, "#4ade80")}
                                " " {move || i18n.t("tools.stamp.label", "Add stamp")}
                            </button>
                            <button
                                type="button"
                                class="chrome-btn"
                                on:click=move |_| set_organize_grid_open.set(true)
                            >
                                {svg_icon(IC_GRID, 14, "#60a5fa")}
                                " " {move || i18n.t("studio.tab_organize", "Organize")}
                            </button>
                            <button
                                type="button"
                                class="chrome-btn"
                                on:click=handle_compare
                            >
                                {svg_icon(IC_COMPARE, 14, "#f472b6")}
                                " " {move || i18n.t("studio.compare_btn", "Compare")}
                            </button>
                        </div>
                    </Show>
                </section>

                // 5. Right Expandable Inspector Drawer (resizable)
                <Show when=move || right_tab.with(Option::is_some)>
                    <div
                        class=move || if resizing_right.get() { "sidebar-resizer dragging" } else { "sidebar-resizer" }
                        title=move || i18n.t("ui.resize_panel", "Drag to resize panel · Double-click to reset")
                        on:dblclick=move |_| {
                            set_right_drawer_w.set(288.0);
                            tauri_api::storage_set("paperbat.studio.right_w", "288");
                        }
                        on:pointerdown=move |ev: leptos::ev::PointerEvent| {
                            ev.prevent_default();
                            if let Some(el) = ev.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
                                let _ = el.set_pointer_capture(ev.pointer_id());
                            }
                            set_resizing_right.set(true);
                            resize_anchor.set_value(Some((ev.client_x() as f32, right_drawer_w.get_untracked())));
                        }
                        on:pointermove=move |ev: leptos::ev::PointerEvent| {
                            if !resizing_right.get_untracked() {
                                return;
                            }
                            if let Some((start_x, start_w)) = resize_anchor.get_value() {
                                let next = (start_w + (start_x - ev.client_x() as f32)).clamp(220.0, 680.0);
                                set_right_drawer_w.set(next);
                            }
                        }
                        on:pointerup=move |_| {
                            if resizing_right.get_untracked() {
                                set_resizing_right.set(false);
                                resize_anchor.set_value(None);
                                tauri_api::storage_set("paperbat.studio.right_w", &(right_drawer_w.get_untracked().round() as i32).to_string());
                            }
                        }
                        on:pointercancel=move |_| {
                            set_resizing_right.set(false);
                            resize_anchor.set_value(None);
                        }
                    />
                    <aside
                        class="right-drawer"
                        style=move || format!("width:{}px", right_drawer_w.get().round() as i32)
                    >
                        <div class="drawer-header">
                            <span>
                                {move || match right_tab.get() {
                                    Some(RightDrawerTab::Thumbnails) => i18n.tf("studio.drawer.pages", "Pages ({count})", &[("count", &pages.with(Vec::len).to_string())]),
                                    Some(RightDrawerTab::Bookmarks) => i18n.t("studio.drawer.bookmarks", "Bookmarks"),
                                    Some(RightDrawerTab::Forms) => i18n.t("studio.drawer.forms", "PDF Form Fields"),
                                    Some(RightDrawerTab::Signatures) => i18n.t("studio.drawer.signatures", "Signatures"),
                                    Some(RightDrawerTab::Preflight) => i18n.t("studio.drawer.preflight", "Preflight Audit"),
                                    Some(RightDrawerTab::Measure) => i18n.t("studio.drawer.measure", "Measure (2D)"),
                                    Some(RightDrawerTab::Metadata) => i18n.t("studio.drawer.metadata", "Document Info"),
                                    Some(RightDrawerTab::Summary) => i18n.t("studio.drawer.summary", "Summary"),
                                    Some(RightDrawerTab::Text) => i18n.t("studio.drawer.text", "Extracted Text"),
                                    Some(RightDrawerTab::Search) => i18n.tf("studio.drawer.search", "Search ({count})", &[("count", &search_hits.with(Vec::len).to_string())]),
                                    Some(RightDrawerTab::TextEdit) => i18n.t("editor.title", "Edit PDF Text In-Place"),
                                    None => String::new(),
                                }}
                            </span>
                            <button
                                type="button"
                                class="mini-btn"
                                on:click=move |_| set_right_tab.set(None)
                            >
                                {svg_icon(IC_X, 14, "currentColor")}
                            </button>
                        </div>

                        {move || match right_tab.get() {
                            Some(RightDrawerTab::Thumbnails) => view! {
                                <div class="thumb-list">
                                    {move || {
                                        let list = pages.get();
                                        let total = list.len();
                                        list.into_iter().enumerate().map(|(idx, p)| {
                                            let src_page = p.source_page;
                                            let rot = p.rotate_delta;
                                            view! {
                                                <div
                                                    class=move || {
                                                        let mut cls = String::from("thumb-card");
                                                        if active_index.get() == idx {
                                                            cls.push_str(" active");
                                                        }
                                                        if thumb_drag.source() == Some(idx) {
                                                            cls.push_str(" dragging");
                                                        }
                                                        if thumb_drag.drop_before(idx) {
                                                            cls.push_str(" drop-before");
                                                        }
                                                        if thumb_drag.drop_after_last(idx, total) {
                                                            cls.push_str(" drop-after");
                                                        }
                                                        cls
                                                    }
                                                    style=move || {
                                                        if thumb_drag.source() == Some(idx) {
                                                            let (dx, dy) = thumb_drag.offset();
                                                            format!("transform:translate({dx}px,{dy}px)")
                                                        } else {
                                                            String::new()
                                                        }
                                                    }
                                                    data-page-drag=format!("thumb:{idx}")
                                                    on:pointerdown=move |ev: leptos::ev::PointerEvent| {
                                                        thumb_drag.pointer_down(&ev, idx, !busy.get_untracked());
                                                    }
                                                    on:pointermove=move |ev: leptos::ev::PointerEvent| {
                                                        thumb_drag.pointer_move(&ev);
                                                    }
                                                    on:pointerup=move |ev: leptos::ev::PointerEvent| {
                                                        if let Some((source, slot)) = thumb_drag.pointer_up(&ev) {
                                                            drop_thumb_card(source, slot);
                                                        }
                                                    }
                                                    on:pointercancel=move |ev: leptos::ev::PointerEvent| {
                                                        thumb_drag.pointer_cancel(&ev);
                                                    }
                                                    on:click=move |_| {
                                                        if thumb_drag.take_suppress_click() {
                                                            return;
                                                        }
                                                        scroll_to_page(idx);
                                                    }
                                                    on:contextmenu=move |ev: leptos::ev::MouseEvent| {
                                                        ev.prevent_default();
                                                        ev.stop_propagation();
                                                        open_thumb_menu(
                                                            idx,
                                                            ev.client_x() as f64,
                                                            ev.client_y() as f64,
                                                        );
                                                    }
                                                >
                                                    <div class="thumb-preview">
                                                        {move || {
                                                            if let Some(url) = thumbnails.with(|m| m.get(&src_page).cloned()) {
                                                                view! {
                                                                    <img
                                                                        draggable="false"
                                                                        src=url
                                                                        alt=format!("Page {src_page}")
                                                                        style=format!("transform:rotate({rot}deg)")
                                                                    />
                                                                }.into_any()
                                                            } else {
                                                                view! {
                                                                    <span style="color:#777;font-size:11px">
                                                                        {format!("Page {src_page}")}
                                                                    </span>
                                                                }.into_any()
                                                            }
                                                        }}
                                                    </div>
                                                    <div class="thumb-footer">
                                                        <span>{format!("#{}", idx + 1)}</span>
                                                        <div
                                                            class="thumb-controls"
                                                            on:click=move |ev: leptos::ev::MouseEvent| ev.stop_propagation()
                                                        >
                                                            <button
                                                                type="button"
                                                                class="mini-btn"
                                                                disabled={idx == 0}
                                                                on:click=move |_| move_page(idx, -1)
                                                            >
                                                                {svg_icon(IC_CHEVRON_UP, 12, "currentColor")}
                                                            </button>
                                                            <button
                                                                type="button"
                                                                class="mini-btn"
                                                                disabled={idx + 1 >= total}
                                                                on:click=move |_| move_page(idx, 1)
                                                            >
                                                                {svg_icon(IC_CHEVRON_DOWN, 12, "currentColor")}
                                                            </button>
                                                            <button
                                                                type="button"
                                                                class="mini-btn"
                                                                on:click=move |_| rotate_page(idx)
                                                            >
                                                                {svg_icon(IC_ROTATE_CW, 12, "currentColor")}
                                                            </button>
                                                            <button
                                                                type="button"
                                                                class="mini-btn"
                                                                disabled={total <= 1}
                                                                on:click=move |_| delete_page(idx)
                                                            >
                                                                {svg_icon(IC_TRASH, 12, "currentColor")}
                                                            </button>
                                                        </div>
                                                    </div>
                                                </div>
                                            }
                                        }).collect_view()
                                    }}
                                </div>
                            }.into_any(),

                            Some(RightDrawerTab::Bookmarks) => view! {
                                <div style="padding:10px;overflow-y:auto;display:flex;flex-direction:column;gap:6px">
                                    <div style="display:flex;align-items:center;gap:6px;padding-bottom:4px;border-bottom:1px solid var(--border)">
                                        {move || if bookmark_editing.get() {
                                            view! {
                                                <button
                                                    type="button"
                                                    class="btn btn-sm btn-primary"
                                                    disabled=move || busy.get()
                                                    on:click=handle_save_bookmarks
                                                >
                                                    {move || i18n.t("studio.bookmarks.save", "Save")}
                                                </button>
                                                <button
                                                    type="button"
                                                    class="btn btn-sm"
                                                    disabled=move || busy.get()
                                                    on:click=move |_| set_bookmark_editing.set(false)
                                                >
                                                    {move || i18n.t("studio.bookmarks.cancel", "Cancel")}
                                                </button>
                                            }.into_any()
                                        } else {
                                            view! {
                                                <button
                                                    type="button"
                                                    class="btn btn-sm"
                                                    on:click=move |_| {
                                                        let current = bookmarks.get_untracked().unwrap_or_default();
                                                        set_bookmark_draft.set(current);
                                                        set_new_bookmark_title.set(String::new());
                                                        set_new_bookmark_page.set(current_source_page.get_untracked().to_string());
                                                        set_bookmark_editing.set(true);
                                                    }
                                                >
                                                    {svg_icon(IC_EDIT, 12, "currentColor")}
                                                    " "
                                                    {move || i18n.t("studio.bookmarks.edit", "Edit")}
                                                </button>
                                            }.into_any()
                                        }}
                                    </div>
                                    {move || if bookmark_editing.get() {
                                        view! {
                                            <div style="display:flex;flex-direction:column;gap:8px">
                                                <div style="display:flex;gap:4px;align-items:center">
                                                    <input
                                                        class="input"
                                                        dir="auto"
                                                        style="flex:1;min-width:0;font-size:12px"
                                                        placeholder=move || i18n.t("studio.bookmarks.title_ph", "Bookmark title…")
                                                        prop:value=move || new_bookmark_title.get()
                                                        on:input=move |ev| set_new_bookmark_title.set(event_target_value(&ev))
                                                    />
                                                    <input
                                                        type="number"
                                                        min="1"
                                                        class="input"
                                                        style="width:58px;font-size:12px"
                                                        title=move || i18n.t("studio.bookmarks.page_label", "Page")
                                                        aria-label=move || i18n.t("studio.bookmarks.page_label", "Page")
                                                        prop:value=move || new_bookmark_page.get()
                                                        on:input=move |ev| set_new_bookmark_page.set(event_target_value(&ev))
                                                    />
                                                    <button
                                                        type="button"
                                                        class="btn btn-sm"
                                                        disabled=move || new_bookmark_title.get().trim().is_empty()
                                                        on:click=move |_| {
                                                            let title = new_bookmark_title.get_untracked().trim().to_string();
                                                            if title.is_empty() {
                                                                return;
                                                            }
                                                            let max_page = tab.with_untracked(|t| t.meta.page_count.max(1));
                                                            let pnum = new_bookmark_page
                                                                .get_untracked()
                                                                .trim()
                                                                .parse::<u32>()
                                                                .ok()
                                                                .unwrap_or_else(|| current_source_page.get_untracked())
                                                                .clamp(1, max_page);
                                                            set_bookmark_draft.update(|items| {
                                                                items.push(BookmarkItem {
                                                                    title,
                                                                    page_number: Some(pnum),
                                                                    depth: 0,
                                                                });
                                                                normalize_bookmark_depths(items);
                                                            });
                                                            set_new_bookmark_title.set(String::new());
                                                            set_new_bookmark_page.set(current_source_page.get_untracked().to_string());
                                                        }
                                                    >
                                                        {svg_icon(IC_PLUS, 12, "currentColor")}
                                                        " "
                                                        {move || i18n.t("studio.bookmarks.add_btn", "Add")}
                                                    </button>
                                                </div>
                                                <div style="display:flex;flex-direction:column;gap:5px">
                                                    {move || {
                                                        let items = bookmark_draft.get();
                                                        let len = items.len();
                                                        if items.is_empty() {
                                                            return view! {
                                                                <p style="color:var(--text-muted);font-size:12px">
                                                                    {move || i18n.t("studio.bookmarks.empty", "This PDF has no embedded outline bookmarks.")}
                                                                </p>
                                                            }.into_any();
                                                        }
                                                        items.into_iter().enumerate().map(|(idx, bm)| {
                                                            let pad_left = bm.depth * 14;
                                                            let page_str = bm.page_number.map(|p| p.to_string()).unwrap_or_default();
                                                            let is_first = idx == 0;
                                                            let is_last = idx + 1 >= len;
                                                            let is_root = bm.depth == 0;
                                                            view! {
                                                                <div style=format!("display:flex;flex-direction:column;gap:3px;padding-left:{pad_left}px;padding-bottom:5px;border-bottom:1px solid var(--border)")>
                                                                    <div style="display:flex;gap:4px;align-items:center">
                                                                        <input
                                                                            class="input"
                                                                            dir="auto"
                                                                            style="flex:1;min-width:0;font-size:12px;padding:3px 6px"
                                                                            prop:value=bm.title
                                                                            on:input=move |ev| {
                                                                                let val = event_target_value(&ev);
                                                                                set_bookmark_draft.update(|list| {
                                                                                    if let Some(item) = list.get_mut(idx) {
                                                                                        item.title = val;
                                                                                    }
                                                                                });
                                                                            }
                                                                        />
                                                                        <input
                                                                            type="number"
                                                                            min="1"
                                                                            class="input"
                                                                            style="width:54px;font-size:12px;padding:3px 4px"
                                                                            title=move || i18n.t("studio.bookmarks.page_label", "Page")
                                                                            aria-label=move || i18n.t("studio.bookmarks.page_label", "Page")
                                                                            prop:value=page_str
                                                                            on:input=move |ev| {
                                                                                let parsed = event_target_value(&ev).trim().parse::<u32>().ok().filter(|&p| p >= 1);
                                                                                set_bookmark_draft.update(|list| {
                                                                                    if let Some(item) = list.get_mut(idx) {
                                                                                        item.page_number = parsed;
                                                                                    }
                                                                                });
                                                                            }
                                                                        />
                                                                    </div>
                                                                    <div style="display:flex;gap:3px;align-items:center">
                                                                        <button
                                                                            type="button"
                                                                            class="btn btn-sm"
                                                                            style="padding:2px 4px;height:22px"
                                                                            disabled=is_first
                                                                            title=move || i18n.t("studio.bookmarks.move_up", "Move up")
                                                                            aria-label=move || i18n.t("studio.bookmarks.move_up", "Move up")
                                                                            on:click=move |_| set_bookmark_draft.update(|list| bookmark_move_up(list, idx))
                                                                        >
                                                                            {svg_icon(IC_CHEVRON_UP, 11, "currentColor")}
                                                                        </button>
                                                                        <button
                                                                            type="button"
                                                                            class="btn btn-sm"
                                                                            style="padding:2px 4px;height:22px"
                                                                            disabled=is_last
                                                                            title=move || i18n.t("studio.bookmarks.move_down", "Move down")
                                                                            aria-label=move || i18n.t("studio.bookmarks.move_down", "Move down")
                                                                            on:click=move |_| set_bookmark_draft.update(|list| bookmark_move_down(list, idx))
                                                                        >
                                                                            {svg_icon(IC_CHEVRON_DOWN, 11, "currentColor")}
                                                                        </button>
                                                                        <button
                                                                            type="button"
                                                                            class="btn btn-sm"
                                                                            style="padding:2px 4px;height:22px"
                                                                            disabled=is_root
                                                                            title=move || i18n.t("studio.bookmarks.outdent", "Outdent")
                                                                            aria-label=move || i18n.t("studio.bookmarks.outdent", "Outdent")
                                                                            on:click=move |_| set_bookmark_draft.update(|list| bookmark_outdent(list, idx))
                                                                        >
                                                                            {svg_icon(IC_ARROW_LEFT, 11, "currentColor")}
                                                                        </button>
                                                                        <button
                                                                            type="button"
                                                                            class="btn btn-sm"
                                                                            style="padding:2px 4px;height:22px"
                                                                            disabled=is_first
                                                                            title=move || i18n.t("studio.bookmarks.indent", "Indent")
                                                                            aria-label=move || i18n.t("studio.bookmarks.indent", "Indent")
                                                                            on:click=move |_| set_bookmark_draft.update(|list| bookmark_indent(list, idx))
                                                                        >
                                                                            {svg_icon(IC_ARROW_RIGHT, 11, "currentColor")}
                                                                        </button>
                                                                        <button
                                                                            type="button"
                                                                            class="btn btn-sm"
                                                                            style="padding:2px 4px;height:22px;margin-inline-start:auto;color:var(--danger)"
                                                                            title=move || i18n.t("studio.bookmarks.delete", "Delete bookmark")
                                                                            aria-label=move || i18n.t("studio.bookmarks.delete", "Delete bookmark")
                                                                            on:click=move |_| set_bookmark_draft.update(|list| bookmark_remove(list, idx))
                                                                        >
                                                                            {svg_icon(IC_TRASH, 11, "currentColor")}
                                                                        </button>
                                                                    </div>
                                                                </div>
                                                            }
                                                        }).collect_view().into_any()
                                                    }}
                                                </div>
                                            </div>
                                        }.into_any()
                                    } else {
                                        match bookmarks.get() {
                                            None => view! {
                                                <p style="color:var(--text-muted);font-size:12px">{move || i18n.t("studio.bookmarks.loading", "Loading bookmarks…")}</p>
                                            }.into_any(),
                                            Some(list) if list.is_empty() => view! {
                                                <p style="color:var(--text-muted);font-size:12px">
                                                    {move || i18n.t("studio.bookmarks.empty", "This PDF has no embedded outline bookmarks.")}
                                                </p>
                                            }.into_any(),
                                            Some(list) => list.into_iter().map(|bm| {
                                                let pad_left = 10 + bm.depth * 14;
                                                let page_opt = bm.page_number;
                                                let title = bm.title;
                                                view! {
                                                    <button
                                                        type="button"
                                                        class="tool-row"
                                                        style=format!("padding-left:{pad_left}px;font-size:12px")
                                                        on:click=move |_| {
                                                            if let Some(pnum) = page_opt
                                                                && let Some(idx) = pages.with_untracked(|pl| pl.iter().position(|x| x.source_page == pnum))
                                                            {
                                                                scroll_to_page(idx);
                                                            }
                                                        }
                                                    >
                                                        {svg_icon(IC_BOOKMARK, 12, "var(--blue)")}
                                                        <span style="flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">
                                                            {title}
                                                        </span>
                                                        {page_opt.map(|pn| view! {
                                                            <span style="color:var(--text-muted);font-size:11px">{format!("p.{pn}")}</span>
                                                        })}
                                                    </button>
                                                }
                                            }).collect_view().into_any(),
                                        }
                                    }}
                                </div>
                            }.into_any(),

                            Some(RightDrawerTab::Forms) => view! {
                                <div style="padding:12px;overflow-y:auto;display:flex;flex-direction:column;gap:12px">
                                    {move || match form_fields.get() {
                                        None => view! {
                                            <p style="color:var(--text-muted);font-size:12px">{move || i18n.t("studio.forms.scanning", "Scanning AcroForm fields…")}</p>
                                        }.into_any(),
                                        Some(fields) if fields.is_empty() => view! {
                                            <p style="color:var(--text-muted);font-size:12px;line-height:1.45">
                                                {move || i18n.t("studio.forms.empty_before", "No interactive AcroForm fields detected in this PDF. Use")}
                                                " " <strong>{move || i18n.t("studio.forms.add_text_short", "Add Text")}</strong> " "
                                                {move || i18n.t("studio.forms.empty_or", "or")}
                                                " " <strong>{move || i18n.t("home.tile_sign", "Fill & Sign")}</strong> " "
                                                {move || i18n.t("studio.forms.empty_after", "for flat forms.")}
                                            </p>
                                        }.into_any(),
                                        Some(fields) => view! {
                                            <>
                                                {fields.into_iter().map(|f| {
                                                    let fname = f.name.clone();
                                                    let fname_val = f.name.clone();
                                                    let fname_in = f.name.clone();
                                                    let label = format!("{} ({})", f.name, f.field_type);
                                                    let read_only = f.read_only;
                                                    view! {
                                                        <div>
                                                            <label style="font-size:11.5px;color:var(--text-muted);display:block;margin-bottom:4px">
                                                                {label}
                                                            </label>
                                                            <input
                                                                class="input"
                                                                dir="auto"
                                                                disabled=read_only
                                                                aria-label=fname
                                                                prop:value=move || form_draft.with(|m| m.get(&fname_val).cloned().unwrap_or_default())
                                                                on:input=move |ev| {
                                                                    let val = event_target_value(&ev);
                                                                    let key = fname_in.clone();
                                                                    set_form_draft.update(|m| {
                                                                        m.insert(key, val);
                                                                    });
                                                                }
                                                            />
                                                        </div>
                                                    }
                                                }).collect_view()}
                                                <button
                                                    type="button"
                                                    class="btn btn-primary"
                                                    disabled=move || busy.get()
                                                    on:click=handle_save_forms
                                                >
                                                    {svg_icon(IC_CHECK, 13, "currentColor")}
                                                    " " {move || i18n.t("studio.forms.apply", "Fill Form Live")}
                                                </button>
                                            </>
                                        }.into_any(),
                                    }}

                                    <button
                                        type="button"
                                        class="btn btn-sm"
                                        disabled=move || busy.get()
                                        on:click=handle_flatten_forms
                                    >
                                        {svg_icon(IC_LAYERS, 13, "currentColor")}
                                        " " {move || i18n.t("studio.forms.flatten_btn", "Flatten Forms & Markups")}
                                    </button>

                                    <div style="border-top:1px solid var(--border-subtle);padding-top:12px;display:flex;flex-direction:column;gap:8px">
                                        <div style="display:flex;justify-content:space-between;align-items:center;gap:6px">
                                            <strong style="font-size:12px">{move || i18n.t("studio.forms.designer_title", "Add Form Field")}</strong>
                                            <span class="all-tools-category-count">
                                                {move || i18n.tf("common.page_n_colon", "Page {page}:", &[("page", &current_source_page.get().to_string())])}
                                            </span>
                                        </div>

                                        <div>
                                            <label style="font-size:11px;color:var(--text-muted);display:block;margin-bottom:3px">
                                                {move || i18n.t("studio.forms.field_name", "Field name")}
                                            </label>
                                            <input
                                                type="text"
                                                class="input"
                                                placeholder="full_name"
                                                prop:value=move || new_field_name.get()
                                                on:input=move |ev| set_new_field_name.set(event_target_value(&ev))
                                            />
                                        </div>

                                        <div>
                                            <label style="font-size:11px;color:var(--text-muted);display:block;margin-bottom:3px">
                                                {move || i18n.t("studio.forms.field_type", "Field type")}
                                            </label>
                                            <select
                                                class="select"
                                                style="width:100%"
                                                prop:value=move || new_field_kind.get()
                                                on:change=move |ev| {
                                                    let v = event_target_value(&ev);
                                                    if v == "checkbox" || v == "radio" {
                                                        set_new_field_w.set(4.0);
                                                        set_new_field_h.set(3.0);
                                                    } else {
                                                        set_new_field_w.set(36.0);
                                                        set_new_field_h.set(5.0);
                                                    }
                                                    set_new_field_kind.set(v);
                                                }
                                            >
                                                <option value="text">{move || i18n.t("studio.forms.kind_text", "Text box")}</option>
                                                <option value="checkbox">{move || i18n.t("studio.forms.kind_checkbox", "Checkbox")}</option>
                                                <option value="radio">{move || i18n.t("studio.forms.kind_radio", "Radio button")}</option>
                                                <option value="dropdown">{move || i18n.t("studio.forms.kind_dropdown", "Dropdown")}</option>
                                            </select>
                                        </div>

                                        <div>
                                            <label style="font-size:11px;color:var(--text-muted);display:block;margin-bottom:3px">
                                                {move || i18n.t("studio.forms.default_value", "Default value")}
                                            </label>
                                            <input
                                                type="text"
                                                class="input"
                                                prop:value=move || new_field_default.get()
                                                on:input=move |ev| set_new_field_default.set(event_target_value(&ev))
                                            />
                                        </div>

                                        <Show when=move || matches!(new_field_kind.get().as_str(), "dropdown" | "radio")>
                                            <div>
                                                <label style="font-size:11px;color:var(--text-muted);display:block;margin-bottom:3px">
                                                    {move || i18n.t("studio.forms.options_csv", "Options (comma-separated)")}
                                                </label>
                                                <input
                                                    type="text"
                                                    class="input"
                                                    placeholder="Option A, Option B, Option C"
                                                    prop:value=move || new_field_options.get()
                                                    on:input=move |ev| set_new_field_options.set(event_target_value(&ev))
                                                />
                                            </div>
                                        </Show>

                                        <div style="display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:6px">
                                            <label style="font-size:10.5px;color:var(--text-muted)">
                                                "X%"
                                                <input
                                                    type="number"
                                                    min="0"
                                                    max="95"
                                                    step="1"
                                                    class="input"
                                                    style="padding:4px 5px;font-size:11.5px"
                                                    prop:value=move || format!("{:.0}", new_field_x.get())
                                                    on:input=move |ev| {
                                                        if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                            set_new_field_x.set(v.clamp(0.0, 95.0));
                                                        }
                                                    }
                                                />
                                            </label>
                                            <label style="font-size:10.5px;color:var(--text-muted)">
                                                "Y%"
                                                <input
                                                    type="number"
                                                    min="0"
                                                    max="95"
                                                    step="1"
                                                    class="input"
                                                    style="padding:4px 5px;font-size:11.5px"
                                                    prop:value=move || format!("{:.0}", new_field_y.get())
                                                    on:input=move |ev| {
                                                        if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                            set_new_field_y.set(v.clamp(0.0, 95.0));
                                                        }
                                                    }
                                                />
                                            </label>
                                            <label style="font-size:10.5px;color:var(--text-muted)">
                                                "W%"
                                                <input
                                                    type="number"
                                                    min="2"
                                                    max="100"
                                                    step="1"
                                                    class="input"
                                                    style="padding:4px 5px;font-size:11.5px"
                                                    prop:value=move || format!("{:.0}", new_field_w.get())
                                                    on:input=move |ev| {
                                                        if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                            set_new_field_w.set(v.clamp(2.0, 100.0));
                                                        }
                                                    }
                                                />
                                            </label>
                                            <label style="font-size:10.5px;color:var(--text-muted)">
                                                "H%"
                                                <input
                                                    type="number"
                                                    min="2"
                                                    max="100"
                                                    step="1"
                                                    class="input"
                                                    style="padding:4px 5px;font-size:11.5px"
                                                    prop:value=move || format!("{:.0}", new_field_h.get())
                                                    on:input=move |ev| {
                                                        if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                            set_new_field_h.set(v.clamp(2.0, 100.0));
                                                        }
                                                    }
                                                />
                                            </label>
                                        </div>

                                        <div style="display:flex;gap:12px;flex-wrap:wrap;font-size:11.5px;color:var(--text-muted)">
                                            <Show when=move || new_field_kind.get() == "text">
                                                <label style="display:inline-flex;align-items:center;gap:5px;cursor:pointer">
                                                    <input
                                                        type="checkbox"
                                                        prop:checked=move || new_field_multiline.get()
                                                        on:change=move |ev| set_new_field_multiline.set(event_target_checked(&ev))
                                                    />
                                                    <span>{move || i18n.t("studio.forms.multiline", "Multiline")}</span>
                                                </label>
                                            </Show>
                                            <label style="display:inline-flex;align-items:center;gap:5px;cursor:pointer">
                                                <input
                                                    type="checkbox"
                                                    prop:checked=move || new_field_readonly.get()
                                                    on:change=move |ev| set_new_field_readonly.set(event_target_checked(&ev))
                                                />
                                                <span>{move || i18n.t("studio.forms.read_only", "Read-only")}</span>
                                            </label>
                                        </div>

                                        <button
                                            type="button"
                                            class="btn btn-primary"
                                            disabled=move || busy.get() || new_field_name.get().trim().is_empty()
                                            on:click=handle_add_form_field
                                        >
                                            {svg_icon(IC_PLUS, 13, "currentColor")}
                                            " " {move || i18n.t("studio.forms.add_field_btn", "Add Field")}
                                        </button>
                                    </div>
                                </div>
                            }.into_any(),

                            Some(RightDrawerTab::Signatures) => view! {
                                <div style="padding:12px;overflow-y:auto;display:flex;flex-direction:column;gap:10px">
                                    {move || match signatures_info.get() {
                                        None => view! {
                                            <p style="color:var(--text-muted);font-size:12px">{move || i18n.t("sig.scanning", "Checking signature fields...")}</p>
                                        }.into_any(),
                                        Some(list) if list.is_empty() => view! {
                                            <p style="color:var(--text-muted);font-size:12px;line-height:1.45">
                                                {move || i18n.t("sig.none_found", "No cryptographic digital signature fields found in this PDF. Hand-drawn or typed signatures placed with Fill & Sign are stored as embedded image layers.")}
                                            </p>
                                        }.into_any(),
                                        Some(list) => view! {
                                            <>
                                                {list.into_iter().map(|s| {
                                                    let badge_cls = match s.integrity_status.as_str() {
                                                        "valid_digest" | "valid_revision" => "sig-badge ok",
                                                        "modified_after_signing" | "signature_invalid" | "corrupt" => "sig-badge warn",
                                                        _ => "sig-badge muted",
                                                    };
                                                    let status_label = match s.integrity_status.as_str() {
                                                        "valid_digest" => i18n.t("sig.status_valid", "Digest Valid"),
                                                        "valid_revision" => i18n.t("sig.status_revision", "Intact, Signed Again Later"),
                                                        "signature_invalid" => i18n.t("sig.status_invalid", "Signature Does Not Match"),
                                                        "modified_after_signing" => i18n.t("sig.status_modified", "Modified After Signing"),
                                                        "corrupt" => i18n.t("sig.status_corrupt", "Invalid Structure"),
                                                        "unsigned" => i18n.t("sig.status_unsigned", "Unsigned"),
                                                        _ => i18n.t("sig.status_unverifiable", "Unverifiable Offline"),
                                                    };
                                                    let page_txt = s.page.map(|p| format!("p.{p}")).unwrap_or_else(|| "?".to_string());
                                                    view! {
                                                        <div class="sig-card">
                                                            <div style="display:flex;justify-content:space-between;align-items:center;gap:6px">
                                                                <strong>{s.field_name}</strong>
                                                                <span class=badge_cls>{status_label}</span>
                                                            </div>
                                                            <div style="font-size:11px;color:var(--text-muted)">
                                                                {format!("{page_txt} | {}", s.integrity_detail)}
                                                            </div>
                                                            {s.signer_name.map(|v| view! { <div><strong>{i18n.t("sig.signer", "Signer: ")}</strong>{v}</div> })}
                                                            {s.reason.map(|v| view! { <div><strong>{i18n.t("sig.reason", "Reason: ")}</strong>{v}</div> })}
                                                            {s.location.map(|v| view! { <div><strong>{i18n.t("sig.location", "Location: ")}</strong>{v}</div> })}
                                                            {s.signing_time.map(|v| view! { <div><strong>{i18n.t("sig.time", "Signed: ")}</strong>{v}</div> })}
                                                            {s.byte_range.map(|br| view! {
                                                                <div style="font-size:10.5px;color:var(--text-muted);font-family:monospace">
                                                                    {format!("ByteRange [{}, {}, {}, {}]", br[0], br[1], br[2], br[3])}
                                                                </div>
                                                            })}
                                                            {s.certificate.map(|cert| view! {
                                                                <details style="margin-top:4px">
                                                                    <summary style="cursor:pointer;font-weight:600;font-size:11.5px">
                                                                        {i18n.t("sig.cert_details", "Certificate Properties")}
                                                                    </summary>
                                                                    <div style="display:flex;flex-direction:column;gap:3px;font-size:11px;margin-top:5px;word-break:break-word">
                                                                        <div><strong>{move || i18n.t("sig.cert_subject", "Subject: ")}</strong>{cert.subject}</div>
                                                                        <div><strong>{move || i18n.t("sig.cert_issuer", "Issuer: ")}</strong>{cert.issuer}</div>
                                                                        <div><strong>{move || i18n.t("sig.cert_serial", "Serial: ")}</strong>{cert.serial_hex}</div>
                                                                        <div><strong>{move || i18n.t("sig.cert_valid", "Valid: ")}</strong>{format!("{} - {}", cert.not_before, cert.not_after)}</div>
                                                                        <div><strong>{move || i18n.t("sig.cert_digest", "Digest: ")}</strong>{format!("{} / {}", cert.digest_algorithm, cert.signature_algorithm)}</div>
                                                                        <div><strong>{move || i18n.t("sig.cert_self_signed", "Self-signed: ")}</strong>{move || if cert.self_signed { i18n.t("common.yes", "Yes") } else { i18n.t("common.no", "No") }}</div>
                                                                        <div style="font-family:monospace;font-size:10px"><strong>"SHA-256: "</strong>{cert.sha256_fingerprint}</div>
                                                                    </div>
                                                                </details>
                                                            })}
                                                        </div>
                                                    }
                                                }).collect_view()}
                                            </>
                                        }.into_any(),
                                    }}
                                </div>
                            }.into_any(),

                            Some(RightDrawerTab::Preflight) => view! {
                                <div style="padding:12px;overflow-y:auto;display:flex;flex-direction:column;gap:10px;font-size:12px">
                                    <label style="font-size:11px;color:var(--text-muted);display:flex;flex-direction:column;gap:4px">
                                        {move || i18n.t("studio.preflight.profile", "Preflight profile")}
                                        <select
                                            class="select"
                                            style="width:100%"
                                            prop:value=move || preflight_profile.get()
                                            on:change=move |ev| {
                                                let next = event_target_value(&ev);
                                                set_preflight_profile.set(next.clone());
                                                set_preflight.set(None);
                                                let path = tab.with_untracked(|t| t.meta.file_path.clone());
                                                wasm_bindgen_futures::spawn_local(async move {
                                                    match tauri_api::preflight_audit_with_profile(&path, &next).await {
                                                        Ok(rep) => {
                                                            set_preflight.try_set(Some(rep));
                                                        }
                                                        Err(err) => on_status.run((StatusKind::Err, err)),
                                                    }
                                                });
                                            }
                                        >
                                            <option value="standard">{move || i18n.t("studio.preflight.profile_standard", "Standard")}</option>
                                            <option value="screen">{move || i18n.t("studio.preflight.profile_screen", "Screen / Web")}</option>
                                            <option value="print-300dpi">{move || i18n.t("studio.preflight.profile_print", "Print (300 DPI)")}</option>
                                            <option value="pdfa-1b">"PDF/A-1b"</option>
                                            <option value="pdfa-2b">"PDF/A-2b"</option>
                                            <option value="pdfa-3b">"PDF/A-3b"</option>
                                        </select>
                                    </label>
                                    {move || match preflight.get() {
                                        None => view! {
                                            <p style="color:var(--text-muted)">{move || i18n.t("studio.preflight.auditing", "Auditing PDF structure…")}</p>
                                        }.into_any(),
                                        Some(rep) => {
                                            let score_color = if rep.score >= 80 {
                                                "#4ade80"
                                            } else if rep.score >= 50 {
                                                "#f59e0b"
                                            } else {
                                                "#ef4444"
                                            };
                                            let issues = rep.issues;
                                            let has_issues = !issues.is_empty();
                                            let font_count = rep.font_count.to_string();
                                            let unembedded_count = rep.unembedded_fonts.len().to_string();
                                            let img_count = rep.image_count.to_string();
                                            let low_res_count = rep.low_res_images.len().to_string();
                                            let has_meta = rep.has_metadata;
                                            let is_enc = rep.encrypted;
                                            view! {
                                                <>
                                                    <div style="padding:12px;border-radius:8px;background:var(--bg-input);border:1px solid var(--border);text-align:center">
                                                        <div style=format!("font-size:28px;font-weight:800;color:{score_color}")>
                                                            {format!("{}/100", rep.score)}
                                                        </div>
                                                        <div style="font-size:11px;color:var(--text-muted)">
                                                            {move || i18n.t("studio.preflight.readiness", "Print & Archival Readiness")}
                                                        </div>
                                                    </div>
                                                    <div><strong>{move || i18n.t("studio.preflight.fonts", "Fonts: ")}</strong>{move || i18n.tf("studio.preflight.fonts_val", "{count} ({unembedded} unembedded)", &[("count", &font_count), ("unembedded", &unembedded_count)])}</div>
                                                    <div><strong>{move || i18n.t("studio.preflight.images", "Images: ")}</strong>{move || i18n.tf("studio.preflight.images_val", "{count} ({low} low-res)", &[("count", &img_count), ("low", &low_res_count)])}</div>
                                                    <div><strong>{move || i18n.t("studio.preflight.metadata", "Metadata: ")}</strong>{move || if has_meta { i18n.t("studio.preflight.present", "Present") } else { i18n.t("studio.preflight.clean", "Stripped / Clean") }}</div>
                                                    <div><strong>{move || i18n.t("studio.preflight.encrypted", "Encrypted: ")}</strong>{move || if is_enc { i18n.t("common.yes", "Yes") } else { i18n.t("common.no", "No") }}</div>
                                                    {has_issues.then(|| view! {
                                                        <ul style="padding-left:16px;display:flex;flex-direction:column;gap:6px;color:#fbbf24">
                                                            {issues.into_iter().map(|issue| view! { <li>{issue}</li> }).collect_view()}
                                                        </ul>
                                                    })}
                                                </>
                                            }.into_any()
                                        }
                                    }}
                                    <div style="border-top:1px solid var(--border);padding-top:10px;display:flex;flex-direction:column;gap:8px">
                                        <strong>{move || i18n.t("studio.preflight.pdfa_title", "PDF/A Archival Validation & Conversion")}</strong>
                                        <label style="font-size:11px;color:var(--text-muted);display:flex;flex-direction:column;gap:4px">
                                            {move || i18n.t("studio.preflight.pdfa_level", "Target level")}
                                            <select
                                                class="select"
                                                style="width:100%"
                                                prop:value=move || pdfa_level.get()
                                                on:change=move |ev| set_pdfa_level.set(event_target_value(&ev))
                                            >
                                                <option value="pdfa-1b">"PDF/A-1b"</option>
                                                <option value="pdfa-2b">"PDF/A-2b"</option>
                                                <option value="pdfa-3b">"PDF/A-3b"</option>
                                            </select>
                                        </label>
                                        <label style="display:flex;align-items:center;gap:6px;font-size:11px;color:var(--text-muted);cursor:pointer">
                                            <input
                                                type="checkbox"
                                                prop:checked=move || pdfa_embed_fonts.get()
                                                on:change=move |ev| set_pdfa_embed_fonts.set(event_target_checked(&ev))
                                            />
                                            <span>{move || i18n.t("studio.preflight.pdfa_embed_fonts", "Embed Standard-14 replacement fonts")}</span>
                                        </label>
                                        <div style="display:grid;grid-template-columns:1fr 1fr;gap:6px">
                                            <button
                                                class="btn"
                                                disabled=move || pdfa_busy.get()
                                                on:click=move |_| {
                                                    let path = tab.with_untracked(|t| t.meta.file_path.clone());
                                                    let level = pdfa_level.get_untracked();
                                                    set_pdfa_busy.set(true);
                                                    wasm_bindgen_futures::spawn_local(async move {
                                                        match tauri_api::validate_pdfa(&path, &level).await {
                                                            Ok(rep) => {
                                                                set_pdfa_report.try_set(Some(rep));
                                                            }
                                                            Err(err) => on_status.run((StatusKind::Err, err)),
                                                        }
                                                        set_pdfa_busy.try_set(false);
                                                    });
                                                }
                                            >
                                                {move || i18n.t("studio.preflight.pdfa_validate", "Validate PDF/A")}
                                            </button>
                                            <button
                                                class="btn btn-primary"
                                                disabled=move || pdfa_busy.get()
                                                on:click=move |_| {
                                                    let (path, file_name) = tab.with_untracked(|t| {
                                                        (t.meta.file_path.clone(), t.meta.file_name.clone())
                                                    });
                                                    let level = pdfa_level.get_untracked();
                                                    let embed = pdfa_embed_fonts.get_untracked();
                                                    let default_name = format!("{}-pdfa.pdf", strip_pdf_ext(&file_name));
                                                    set_pdfa_busy.set(true);
                                                    wasm_bindgen_futures::spawn_local(async move {
                                                        if let Some(out) = tauri_api::pick_save_pdf(&default_name).await {
                                                            match tauri_api::convert_to_pdfa(&path, &level, embed, &out).await {
                                                                Ok(conv) => {
                                                                    let level_label = match level.as_str() {
                                                                        "pdfa-1b" => "PDF/A-1b",
                                                                        "pdfa-3b" => "PDF/A-3b",
                                                                        _ => "PDF/A-2b",
                                                                    };
                                                                    let msg = if conv.compliant {
                                                                        i18n.tf(
                                                                            "studio.status.pdfa_converted_ok",
                                                                            "Saved compliant {level} copy -> {out}",
                                                                            &[("level", level_label), ("out", &out)],
                                                                        )
                                                                    } else {
                                                                        let count = conv.remaining_errors.len().to_string();
                                                                        i18n.tf(
                                                                            "studio.status.pdfa_converted_partial",
                                                                            "Saved {level} copy with {count} remaining issue(s) -> {out}",
                                                                            &[("level", level_label), ("count", &count), ("out", &out)],
                                                                        )
                                                                    };
                                                                    on_status.run((StatusKind::Ok, msg));
                                                                    set_pdfa_conversion.try_set(Some(conv));
                                                                }
                                                                Err(err) => on_status.run((StatusKind::Err, err)),
                                                            }
                                                        }
                                                        set_pdfa_busy.try_set(false);
                                                    });
                                                }
                                            >
                                                {move || i18n.t("studio.preflight.pdfa_convert", "Convert to PDF/A…")}
                                            </button>
                                        </div>
                                        {move || pdfa_report.get().map(|rep| {
                                            let badge_color = if rep.compliant { "#4ade80" } else { "#f59e0b" };
                                            let is_ok = rep.compliant;
                                            let has_xmp = rep.has_xmp_metadata;
                                            let has_oi = rep.has_output_intent;
                                            let errors = rep.errors;
                                            let err_count = errors.len().to_string();
                                            let has_errors = !errors.is_empty();
                                            let warnings = rep.warnings;
                                            let warn_count = warnings.len().to_string();
                                            let has_warnings = !warnings.is_empty();
                                            view! {
                                                <div style="padding:8px;border-radius:6px;background:var(--bg-input);border:1px solid var(--border);display:flex;flex-direction:column;gap:5px">
                                                    <div style=format!("font-weight:700;color:{badge_color}")>
                                                        {move || if is_ok {
                                                            i18n.t("studio.preflight.pdfa_compliant", "Compliant")
                                                        } else {
                                                            i18n.t("studio.preflight.pdfa_non_compliant", "Not yet compliant")
                                                        }}
                                                    </div>
                                                    <div><strong>{move || i18n.t("studio.preflight.pdfa_xmp", "XMP Metadata: ")}</strong>{move || if has_xmp { i18n.t("common.yes", "Yes") } else { i18n.t("common.no", "No") }}</div>
                                                    <div><strong>{move || i18n.t("studio.preflight.pdfa_output_intent", "OutputIntent: ")}</strong>{move || if has_oi { i18n.t("common.yes", "Yes") } else { i18n.t("common.no", "No") }}</div>
                                                    {has_errors.then(|| view! {
                                                        <div style="color:#f87171">
                                                            <strong>{move || i18n.tf("studio.preflight.pdfa_errors", "Errors ({count})", &[("count", &err_count)])}</strong>
                                                            <ul style="padding-left:16px;margin:4px 0 0;display:flex;flex-direction:column;gap:3px">
                                                                {errors.into_iter().map(|it| view! { <li>{format!("{}: {}", it.clause, it.message)}</li> }).collect_view()}
                                                            </ul>
                                                        </div>
                                                    })}
                                                    {has_warnings.then(|| view! {
                                                        <div style="color:#fbbf24">
                                                            <strong>{move || i18n.tf("studio.preflight.pdfa_warnings", "Warnings ({count})", &[("count", &warn_count)])}</strong>
                                                            <ul style="padding-left:16px;margin:4px 0 0;display:flex;flex-direction:column;gap:3px">
                                                                {warnings.into_iter().map(|it| view! { <li>{format!("{}: {}", it.clause, it.message)}</li> }).collect_view()}
                                                            </ul>
                                                        </div>
                                                    })}
                                                </div>
                                            }
                                        })}
                                        {move || pdfa_conversion.get().map(|conv| {
                                            let badge_color = if conv.compliant { "#4ade80" } else { "#f59e0b" };
                                            let is_ok = conv.compliant;
                                            let actions = conv.actions_taken;
                                            let act_count = actions.len().to_string();
                                            let has_actions = !actions.is_empty();
                                            let remaining = conv.remaining_errors;
                                            let rem_count = remaining.len().to_string();
                                            let has_rem = !remaining.is_empty();
                                            view! {
                                                <div style="padding:8px;border-radius:6px;background:var(--bg-input);border:1px solid var(--border);display:flex;flex-direction:column;gap:5px">
                                                    <div style=format!("font-weight:700;color:{badge_color}")>
                                                        {move || if is_ok {
                                                            i18n.t("studio.preflight.pdfa_compliant", "Compliant")
                                                        } else {
                                                            i18n.t("studio.preflight.pdfa_non_compliant", "Not yet compliant")
                                                        }}
                                                    </div>
                                                    {has_actions.then(|| view! {
                                                        <div>
                                                            <strong>{move || i18n.tf("studio.preflight.pdfa_actions", "Actions taken ({count})", &[("count", &act_count)])}</strong>
                                                            <ul style="padding-left:16px;margin:4px 0 0;display:flex;flex-direction:column;gap:3px">
                                                                {actions.into_iter().map(|a| view! { <li>{a}</li> }).collect_view()}
                                                            </ul>
                                                        </div>
                                                    })}
                                                    {has_rem.then(|| view! {
                                                        <div style="color:#f87171">
                                                            <strong>{move || i18n.tf("studio.preflight.pdfa_remaining", "Remaining issues ({count})", &[("count", &rem_count)])}</strong>
                                                            <ul style="padding-left:16px;margin:4px 0 0;display:flex;flex-direction:column;gap:3px">
                                                                {remaining.into_iter().map(|it| view! { <li>{format!("{}: {}", it.clause, it.message)}</li> }).collect_view()}
                                                            </ul>
                                                        </div>
                                                    })}
                                                </div>
                                            }
                                        })}
                                    </div>
                                </div>
                            }.into_any(),

                            Some(RightDrawerTab::Measure) => view! {
                                <div style="padding:12px;overflow-y:auto;display:flex;flex-direction:column;gap:10px;font-size:12px">
                                    <div style="display:flex;justify-content:space-between;align-items:center">
                                        <strong>{move || i18n.t("studio.measure.title", "2D Engineering Measure")}</strong>
                                        <span class="all-tools-category-count">
                                            {move || i18n.tf("common.page_n_colon", "Page {page}:", &[("page", &current_source_page.get().to_string())])}
                                        </span>
                                    </div>
                                    <div style="display:grid;grid-template-columns:1fr 1fr;gap:6px">
                                        <label style="font-size:11px;color:var(--text-muted)">
                                            {move || i18n.t("studio.measure.kind", "Type")}
                                            <select class="select" style="width:100%" prop:value=move || meas_kind.get() on:change=move |ev| set_meas_kind.set(event_target_value(&ev))>
                                                <option value="distance">{move || i18n.t("studio.measure.distance", "Distance")}</option>
                                                <option value="perimeter">{move || i18n.t("studio.measure.perimeter", "Perimeter")}</option>
                                                <option value="area">{move || i18n.t("studio.measure.area", "Area")}</option>
                                            </select>
                                        </label>
                                        <label style="font-size:11px;color:var(--text-muted)">
                                            {move || i18n.t("settings.measure_unit", "Default display unit")}
                                            <select class="select" style="width:100%" prop:value=move || meas_unit.get() on:change=move |ev| set_meas_unit.set(event_target_value(&ev))>
                                                <option value="mm">"mm"</option>
                                                <option value="cm">"cm"</option>
                                                <option value="m">"m"</option>
                                                <option value="in">"in"</option>
                                                <option value="ft">"ft"</option>
                                                <option value="pt">"pt"</option>
                                            </select>
                                        </label>
                                    </div>
                                    <label style="font-size:11px;color:var(--text-muted)">
                                        {move || i18n.t("settings.measure_scale", "Default drawing scale")}
                                        <select class="select" style="width:100%" prop:value=move || meas_scale.get() on:change=move |ev| set_meas_scale.set(event_target_value(&ev))>
                                            <option value="1:1">"1:1"</option>
                                            <option value="1:10">"1:10"</option>
                                            <option value="1:25">"1:25"</option>
                                            <option value="1:50">"1:50"</option>
                                            <option value="1:100">"1:100"</option>
                                            <option value="1:200">"1:200"</option>
                                        </select>
                                    </label>
                                    <div style="display:flex;flex-direction:column;gap:5px">
                                        {move || {
                                            let pts = meas_points.get();
                                            pts.into_iter().enumerate().map(|(idx, (px, py))| {
                                                view! {
                                                    <div style="display:grid;grid-template-columns:28px 1fr 1fr auto;gap:5px;align-items:center">
                                                        <span style="font-size:11px;color:var(--text-muted)">{format!("P{}", idx + 1)}</span>
                                                        <input type="number" min="0" max="100" step="1" class="input" style="padding:3px 5px;font-size:11px"
                                                            prop:value=format!("{px:.0}")
                                                            on:input=move |ev| {
                                                                if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                                    set_meas_points.update(|list| {
                                                                        if let Some(p) = list.get_mut(idx) { p.0 = v.clamp(0.0, 100.0); }
                                                                    });
                                                                }
                                                            }
                                                        />
                                                        <input type="number" min="0" max="100" step="1" class="input" style="padding:3px 5px;font-size:11px"
                                                            prop:value=format!("{py:.0}")
                                                            on:input=move |ev| {
                                                                if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                                    set_meas_points.update(|list| {
                                                                        if let Some(p) = list.get_mut(idx) { p.1 = v.clamp(0.0, 100.0); }
                                                                    });
                                                                }
                                                            }
                                                        />
                                                        <button type="button" class="mini-btn danger" on:click=move |_| {
                                                            set_meas_points.update(|list| {
                                                                if list.len() > 2 { list.remove(idx); }
                                                            });
                                                        }>
                                                            {svg_icon(IC_X, 12, "currentColor")}
                                                        </button>
                                                    </div>
                                                }
                                            }).collect_view()
                                        }}
                                        <div style="display:flex;gap:6px">
                                            <button type="button" class="btn btn-sm" on:click=move |_| {
                                                set_meas_points.update(|list| {
                                                    if list.len() < 12 { list.push((60.0, 60.0)); }
                                                });
                                            }>
                                                {svg_icon(IC_PLUS, 12, "currentColor")}
                                                " " {move || i18n.t("studio.measure.add_point", "Add Point")}
                                            </button>
                                            <button type="button" class="btn btn-sm" on:click=move |_| {
                                                set_meas_points.set(vec![(20.0, 30.0), (60.0, 30.0)]);
                                            }>
                                                {move || i18n.t("settings.reset_btn", "Reset")}
                                            </button>
                                        </div>
                                    </div>
                                    <div style="padding:10px;border:1px solid var(--border-subtle);border-radius:8px;background:var(--bg-card);text-align:center">
                                        <div style="font-size:11px;color:var(--text-muted)">{move || i18n.t("studio.measure.result", "Live Measurement")}</div>
                                        <div style=move || format!("font-size:18px;font-weight:750;margin-top:2px;color:{}", home_prefs.get().measure_color)>
                                            {move || {
                                                let pg = current_source_page.get();
                                                let (pw, ph) = tab.with(|t| {
                                                    t.meta.pages.iter().find(|p| p.page_number == pg).map(|p| (p.width_pt, p.height_pt))
                                                }).unwrap_or((612.0, 792.0));
                                                compute_live_measurement(
                                                    pw, ph, &meas_kind.get(), &meas_points.get(), &meas_unit.get(), &meas_scale.get(), home_prefs.get().measure_precision,
                                                )
                                                .map(|(_, s)| s)
                                                .unwrap_or_else(|| "-".to_string())
                                            }}
                                        </div>
                                    </div>
                                    <button type="button" class="btn btn-primary" disabled=move || busy.get() on:click=handle_bake_measurement>
                                        {svg_icon(IC_CHECK, 13, "currentColor")}
                                        " " {move || i18n.t("studio.measure.bake", "Bake Measurement onto PDF")}
                                    </button>
                                </div>
                            }.into_any(),

                            Some(RightDrawerTab::Summary) => view! {
                                <div style="padding:12px;display:flex;flex-direction:column;gap:10px;overflow-y:auto">
                                    {move || match summary.get() {
                                        None => view! {
                                            <p style="color:var(--text-muted);font-size:12px">{move || i18n.t("studio.summary.generating", "Generating summary…")}</p>
                                        }.into_any(),
                                        Some(s) => {
                                            let words_s = s.word_count.to_string();
                                            let mins_s = s.estimated_read_minutes.to_string();
                                            let pages_s = s.page_count.to_string();
                                            view! {
                                            <>
                                                <div style="font-size:12px;color:#4ade80;font-weight:600">
                                                    {move || i18n.tf(
                                                        "studio.summary.meta",
                                                        "{words} words · ~{mins} min read · {pages} pages",
                                                        &[("words", &words_s), ("mins", &mins_s), ("pages", &pages_s)],
                                                    )}
                                                </div>
                                                <ul style="padding-left:16px;display:flex;flex-direction:column;gap:8px;font-size:12.5px;line-height:1.45">
                                                    {s.key_points.into_iter().map(|pt| view! { <li>{pt}</li> }).collect_view()}
                                                </ul>
                                            </>
                                        }.into_any()
                                        }
                                    }}
                                </div>
                            }.into_any(),

                            Some(RightDrawerTab::Metadata) => view! {
                                <div style="padding:12px;display:flex;flex-direction:column;gap:8px;font-size:12px;overflow-y:auto">
                                    {move || {
                                        let m = tab.get().meta;
                                        view! {
                                            <>
                                                <div><strong>{move || i18n.t("studio.meta.file", "File: ")}</strong>{m.file_name}</div>
                                                <div><strong>{move || i18n.t("studio.meta.size", "Size: ")}</strong>{format_bytes(m.file_size_bytes)}</div>
                                                <div><strong>{move || i18n.t("studio.meta.pages", "Pages: ")}</strong>{m.page_count}</div>
                                                <div><strong>{move || i18n.t("studio.meta.version", "PDF Version: ")}</strong>{m.pdf_version}</div>
                                                <div><strong>{move || i18n.t("studio.preflight.encrypted", "Encrypted: ")}</strong>{move || if m.encrypted { i18n.t("common.yes", "Yes") } else { i18n.t("common.no", "No") }}</div>
                                                {m.creator.map(|v| view! { <div><strong>{move || i18n.t("studio.meta.creator", "Creator: ")}</strong>{v}</div> })}
                                            </>
                                        }
                                    }}
                                    <div style="height:1px;background:var(--border);margin:6px 0" />
                                    <div style="font-weight:600;font-size:12px">{move || i18n.t("studio.meta.edit_title", "Edit Document Properties")}</div>
                                    <label style="font-size:11px;color:var(--text-muted)">{move || i18n.t("studio.meta.title", "Title")}</label>
                                    <input
                                        class="input"
                                        dir="auto"
                                        placeholder=move || i18n.t("studio.meta.title_ph", "Document title")
                                        prop:value=move || meta_title.get()
                                        on:input=move |ev| set_meta_title.set(event_target_value(&ev))
                                    />
                                    <label style="font-size:11px;color:var(--text-muted)">{move || i18n.t("studio.meta.author", "Author")}</label>
                                    <input
                                        class="input"
                                        dir="auto"
                                        placeholder=move || i18n.t("studio.meta.author_ph", "Author name")
                                        prop:value=move || meta_author.get()
                                        on:input=move |ev| set_meta_author.set(event_target_value(&ev))
                                    />
                                    <label style="font-size:11px;color:var(--text-muted)">{move || i18n.t("studio.meta.subject", "Subject")}</label>
                                    <input
                                        class="input"
                                        dir="auto"
                                        placeholder=move || i18n.t("studio.meta.subject_ph", "Subject / topic")
                                        prop:value=move || meta_subject.get()
                                        on:input=move |ev| set_meta_subject.set(event_target_value(&ev))
                                    />
                                    <label style="font-size:11px;color:var(--text-muted)">{move || i18n.t("studio.meta.keywords", "Keywords")}</label>
                                    <input
                                        class="input"
                                        dir="auto"
                                        placeholder=move || i18n.t("studio.meta.keywords_ph", "comma, separated, tags")
                                        prop:value=move || meta_keywords.get()
                                        on:input=move |ev| set_meta_keywords.set(event_target_value(&ev))
                                    />
                                    <button
                                        type="button"
                                        class="btn btn-primary"
                                        disabled=move || busy.get()
                                        on:click=move |_| {
                                            let (src_tab_id, path) = tab.with_untracked(|t| {
                                                (t.id.clone(), t.meta.file_path.clone())
                                            });
                                            let t_val = meta_title.get_untracked();
                                            let a_val = meta_author.get_untracked();
                                            let s_val = meta_subject.get_untracked();
                                            let k_val = meta_keywords.get_untracked();
                                            set_busy.set(true);
                                            wasm_bindgen_futures::spawn_local(async move {
                                                match tauri_api::create_temp_output("meta").await {
                                                    Ok(out) => {
                                                        match tauri_api::update_metadata(
                                                            &path,
                                                            Some(&t_val),
                                                            Some(&a_val),
                                                            Some(&s_val),
                                                            Some(&k_val),
                                                            &out,
                                                        )
                                                        .await
                                                        {
                                                            Ok(()) => on_apply_edit.run(AppliedEdit {
                                                                tab_id: src_tab_id,
                                                                source_path: path,
                                                                new_path: out,
                                                                label: i18n.t("studio.status.props_updated", "Updated Document Properties"),
                                                            }),
                                                            Err(err) => on_status.run((StatusKind::Err, err)),
                                                        }
                                                    }
                                                    Err(err) => on_status.run((StatusKind::Err, err)),
                                                }
                                                set_busy.try_set(false);
                                            });
                                        }
                                    >
                                        {svg_icon(IC_CHECK, 13, "currentColor")}
                                        " " {move || i18n.t("studio.meta.save", "Save Properties Live")}
                                    </button>
                                </div>
                            }.into_any(),

                            Some(RightDrawerTab::Text) => view! {
                                <div style="padding:10px;display:flex;flex-direction:column;gap:8px;flex:1;min-height:0">
                                    <button
                                        type="button"
                                        class="btn btn-square"
                                        on:click=move |_| {
                                            if let Some(txt) = extracted_text.get_untracked() {
                                                if copy_to_clipboard(&txt) {
                                                    on_status.run((StatusKind::Ok, i18n.t("studio.status.copied_text", "Copied extracted text to clipboard.")));
                                                } else {
                                                    on_status.run((StatusKind::Idle, i18n.t("studio.status.clipboard_unavail", "Clipboard API unavailable in this view.")));
                                                }
                                            }
                                        }
                                    >
                                        {svg_icon(IC_COPY, 13, "currentColor")}
                                        " " {move || i18n.t("studio.text.copy_all", "Copy All Text")}
                                    </button>
                                    <pre class="text-preview" dir="auto">
                                        {move || extracted_text.get().unwrap_or_else(|| i18n.t("studio.text.empty", "Click Extract All Text to inspect selectable text."))}
                                    </pre>
                                </div>
                            }.into_any(),

                            Some(RightDrawerTab::Search) => view! {
                                <div style="padding:10px;display:flex;flex-direction:column;gap:8px;overflow-y:auto">
                                    {move || {
                                        let hits = search_hits.get();
                                        if hits.is_empty() {
                                            view! {
                                                <p style="color:var(--text-muted);font-size:12px">{move || i18n.t("studio.search.empty", "No search results yet.")}</p>
                                            }.into_any()
                                        } else {
                                            hits.into_iter().flat_map(|h| {
                                                let pnum = h.page_number;
                                                let match_count = h.match_count;
                                                // Older backends may only return a single legacy snippet.
                                                let matches = if h.matches.is_empty() {
                                                    vec![tauri_api::SearchMatch { before: h.snippet, matched: String::new(), after: String::new(), highlights: Vec::new() }]
                                                } else { h.matches };
                                                matches.into_iter().map(move |m| {
                                                    view! {
                                                        <button type="button" class="suggested-tile" style="align-items:flex-start;text-align:left"
                                                            on:click=move |_| {
                                                                if quick_mode.get_untracked() != QuickMode::Select {
                                                                    activate_mode(QuickMode::Select);
                                                                }
                                                                if let Some(idx) = pages.with_untracked(|pl| pl.iter().position(|p| p.source_page == pnum)) {
                                                                    scroll_to_page(idx);
                                                                }
                                                            }>
                                                            <strong>{move || i18n.tf("common.page_n_hits", "Page {page} ({count})", &[("page", &pnum.to_string()), ("count", &match_count.to_string())])}</strong>
                                                            <span dir="auto" style="font-size:11px;color:var(--text-muted);unicode-bidi:plaintext">"…" {m.before} <mark class="search-result-match">{m.matched}</mark> {m.after} "…"</span>
                                                        </button>
                                                    }
                                                })
                                            }).collect_view().into_any()
                                        }
                                    }}
                                </div>
                            }.into_any(),

                            Some(RightDrawerTab::TextEdit) => view! {
                                <div style="padding:10px;overflow-y:auto;flex:1;min-height:0">
                                    {move || match selected_text_block.get() {
                                        Some(tb) => render_word_editor(tb, false).into_any(),
                                        None => view! {
                                            <p style="color:var(--text-muted);font-size:12px">
                                                {move || i18n.t("studio.edit.hint", "Click any blue text box or violet image box on the page to edit or delete directly.")}
                                            </p>
                                        }.into_any(),
                                    }}
                                </div>
                            }.into_any(),

                            None => ().into_any(),
                        }}
                    </aside>
                </Show>

                // Right Narrow Utility Rail
                <aside class="right-rail">
                    <div class="rail-group">
                        <button
                            type="button"
                            class=move || if right_tab.get() == Some(RightDrawerTab::Thumbnails) { "rail-btn active" } else { "rail-btn" }
                            title=move || i18n.t("studio.rail.thumbnails", "Page Thumbnails")
                            on:click=move |_| set_right_tab.update(|t| *t = if *t == Some(RightDrawerTab::Thumbnails) { None } else { Some(RightDrawerTab::Thumbnails) })
                        >
                            {svg_icon(IC_LAYERS, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if right_tab.get() == Some(RightDrawerTab::Bookmarks) { "rail-btn active" } else { "rail-btn" }
                            title=move || i18n.t("studio.rail.bookmarks", "Bookmarks / Outline")
                            on:click=move |_| set_right_tab.update(|t| *t = if *t == Some(RightDrawerTab::Bookmarks) { None } else { Some(RightDrawerTab::Bookmarks) })
                        >
                            {svg_icon(IC_BOOKMARK, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if right_tab.get() == Some(RightDrawerTab::Forms) { "rail-btn active" } else { "rail-btn" }
                            title=move || i18n.t("studio.rail.forms", "PDF Form Fields")
                            on:click=move |_| set_right_tab.update(|t| *t = if *t == Some(RightDrawerTab::Forms) { None } else { Some(RightDrawerTab::Forms) })
                        >
                            {svg_icon(IC_CLIPBOARD, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if right_tab.get() == Some(RightDrawerTab::Signatures) { "rail-btn active" } else { "rail-btn" }
                            title=move || i18n.t("studio.drawer.signatures", "Signatures")
                            on:click=move |_| set_right_tab.update(|t| {
                                if *t == Some(RightDrawerTab::Signatures) {
                                    *t = None;
                                } else {
                                    set_signatures_info.set(None);
                                    *t = Some(RightDrawerTab::Signatures);
                                }
                            })
                        >
                            {svg_icon(IC_PEN, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if right_tab.get() == Some(RightDrawerTab::Preflight) { "rail-btn active" } else { "rail-btn" }
                            title=move || i18n.t("studio.rail.preflight", "Preflight Print Audit")
                            on:click=move |_| set_right_tab.update(|t| *t = if *t == Some(RightDrawerTab::Preflight) { None } else { Some(RightDrawerTab::Preflight) })
                        >
                            {svg_icon(IC_SHIELD, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if right_tab.get() == Some(RightDrawerTab::Measure) { "rail-btn active" } else { "rail-btn" }
                            title=move || i18n.t("studio.drawer.measure", "Measure (2D)")
                            on:click=move |_| set_right_tab.update(|t| *t = if *t == Some(RightDrawerTab::Measure) { None } else { Some(RightDrawerTab::Measure) })
                        >
                            {svg_icon(IC_CROP, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if right_tab.get() == Some(RightDrawerTab::Metadata) { "rail-btn active" } else { "rail-btn" }
                            title=move || i18n.t("studio.rail.properties", "Document Properties")
                            on:click=move |_| set_right_tab.update(|t| *t = if *t == Some(RightDrawerTab::Metadata) { None } else { Some(RightDrawerTab::Metadata) })
                        >
                            {svg_icon(IC_INFO, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if invert_page_dark.get() { "rail-btn active" } else { "rail-btn" }
                            title=move || i18n.t("studio.rail.dark_mode", "Document Dark Mode (Invert Paper Colors)")
                            on:click=move |_| set_invert_page_dark.update(|v| *v = !*v)
                        >
                            {svg_icon(IC_MOON, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class=move || if presentation_mode.get() { "rail-btn active" } else { "rail-btn" }
                            title=move || i18n.t("studio.rail.fullscreen", "Fullscreen Presentation Mode (F11 / Ctrl+L)")
                            on:click=move |_| {
                                let next = !presentation_mode.get_untracked();
                                set_presentation_mode.set(next);
                                if next {
                                    set_left_open.set(false);
                                    set_right_tab.set(None);
                                } else {
                                    set_left_open.set(true);
                                }
                                wasm_bindgen_futures::spawn_local(async {
                                    let _ = tauri_api::toggle_fullscreen().await;
                                });
                            }
                        >
                            {svg_icon(IC_MAXIMIZE, 15, "currentColor")}
                        </button>
                    </div>

                    <div class="rail-group">
                        <input
                            node_ref=page_jump_ref
                            class="page-pill-input"
                            prop:value=move || (active_index.get() + 1).to_string()
                            on:input=move |ev| {
                                if let Ok(n) = event_target_value(&ev).parse::<usize>() {
                                    let len = pages.with_untracked(Vec::len);
                                    if n >= 1 && n <= len {
                                        scroll_to_page(n - 1);
                                    }
                                }
                            }
                            aria-label=move || i18n.t("studio.rail.current_page", "Current page")
                        />
                        <span style="font-size:11px;color:var(--text-muted)">
                            {move || pages.with(Vec::len)}
                        </span>

                        <button
                            type="button"
                            class="rail-btn"
                            disabled=move || active_index.get() == 0
                            on:click=move |_| {
                                let prev = active_index.get_untracked().saturating_sub(1);
                                scroll_to_page(prev);
                            }
                            title=move || i18n.t("studio.rail.prev_page", "Previous page (PageUp)")
                        >
                            {svg_icon(IC_CHEVRON_UP, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class="rail-btn"
                            disabled=move || { active_index.get() + 1 >= pages.with(Vec::len) }
                            on:click=move |_| {
                                let len = pages.with_untracked(Vec::len);
                                let next = (active_index.get_untracked() + 1).min(len.saturating_sub(1));
                                scroll_to_page(next);
                            }
                            title=move || i18n.t("studio.rail.next_page", "Next page (PageDown)")
                        >
                            {svg_icon(IC_CHEVRON_DOWN, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class="rail-btn"
                            on:click=move |_| rotate_page(active_index.get_untracked())
                            title=move || i18n.t("studio.rail.rotate_page", "Rotate page 90°")
                        >
                            {svg_icon(IC_ROTATE_CW, 15, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class="rail-btn"
                            on:click=move |_| {
                                let step = (home_prefs.get_untracked().zoom_step_pct.clamp(5, 25)
                                    as f32)
                                    / 100.0;
                                let snapped = (visual_zoom.get_untracked() / step).round() * step;
                                apply_anchored_zoom(snapped + step, None, false);
                            }
                            title=move || i18n.t("studio.rail.zoom_in", "Zoom in +10% (Ctrl+= or Ctrl+Scroll Up)")
                        >
                            {svg_icon(IC_ZOOM_IN, 16, "currentColor")}
                        </button>
                        <button
                            type="button"
                            class="rail-btn"
                            style="font-size:10px;font-weight:600;padding:2px 0"
                            on:click=move |_| apply_anchored_zoom(1.0, None, false)
                            title=move || i18n.t("studio.rail.zoom_reset", "Reset zoom to 100% (Ctrl+1)")
                        >
                            {move || format!("{}%", (visual_zoom.get() * 100.0).round() as i32)}
                        </button>
                        <button
                            type="button"
                            class="rail-btn"
                            on:click=move |_| {
                                let step = (home_prefs.get_untracked().zoom_step_pct.clamp(5, 25)
                                    as f32)
                                    / 100.0;
                                let snapped = (visual_zoom.get_untracked() / step).round() * step;
                                apply_anchored_zoom(snapped - step, None, false);
                            }
                            title=move || i18n.t("studio.rail.zoom_out", "Zoom out -10% (Ctrl+- or Ctrl+Scroll Down)")
                        >
                            {svg_icon(IC_ZOOM_OUT, 16, "currentColor")}
                        </button>
                    </div>
                </aside>
            </div>

            // Full-Screen Drag-and-Drop Organize Pages Grid
            <Show when=move || organize_grid_open.get()>
                <OrganizeGridView
                    pages=pages
                    thumbnails=thumbnails
                    busy=busy
                    on_change_pages=Callback::new(move |next: Vec<OrganizeGridItem>| {
                        set_pages.set(next);
                        set_dirty_order.set(true);
                    })
                    on_insert_blank_after=Callback::new(move |after_page: u32| {
                        handle_insert_blank_page(after_page);
                    })
                    on_insert_from_file_after=Callback::new(move |after_page: u32| {
                        handle_insert_from_file(after_page);
                    })
                    on_scan_page_after=Callback::new(move |after_page: u32| {
                        handle_scan_insert_page(after_page);
                    })
                    on_extract_selected=Callback::new(move |nums: Vec<u32>| {
                        handle_extract_selected(nums);
                    })
                    on_print_pages=Callback::new(move |nums: Vec<u32>| {
                        open_print_modal_preset(Some(nums));
                    })
                    on_open_properties=Callback::new(move |_| {
                        set_organize_grid_open.set(false);
                        set_right_tab.set(Some(RightDrawerTab::Metadata));
                    })
                    on_save=Callback::new(move |_| handle_save_organized_live())
                    on_close=Callback::new(move |_| set_organize_grid_open.set(false))
                    drag_active=grid_drag_active
                    drag_cancel=grid_drag_cancel
                    menu_open=grid_menu_open
                    menu_cancel=grid_menu_cancel
                />
            </Show>

            <PageContextMenu state=thumb_menu />

            // Insert Pages from Files dialog (above the organize grid)
            <Show when=move || insert_dialog_open.get()>
                <InsertPagesDialog
                    base_tab_id=Signal::derive(move || tab.with(|t| t.id.clone()))
                    base_path=Signal::derive(move || tab.with(|t| t.meta.file_path.clone()))
                    total_pages=Signal::derive(move || tab.with(|t| t.meta.page_count))
                    initial_after_page=insert_initial_after.get_untracked()
                    busy_mirror=insert_dialog_busy
                    on_done=Callback::new(
                        move |(src_tab_id, src_path, out, count): (String, String, String, u32)| {
                            set_insert_dialog_open.set(false);
                            on_apply_edit.run(AppliedEdit {
                                tab_id: src_tab_id,
                                source_path: src_path,
                                new_path: out,
                                label: i18n.tf(
                                    "org.insert_status_done",
                                    "Inserted {count} page(s)",
                                    &[("count", &count.to_string())],
                                ),
                            });
                        },
                    )
                    on_close=Callback::new(move |_| set_insert_dialog_open.set(false))
                />
            </Show>

            // Signature Modal (Draw or Type trimmed transparent PNG)
            <Show when=move || cert_modal_open.get()>
                <CertSignModal
                    image=cert_image
                    start_invisible=cert_start_invisible
                    field_selected=Signal::derive(move || cert_field.with(Option::is_some))
                    on_pick_image=Callback::new(move |_| {
                        picking_cert_image.set(true);
                        set_sig_modal_open.set(true);
                    })
                    on_clear_image=Callback::new(move |_| cert_image.set(None))
                    covered=sig_modal_open
                    can_lock=Signal::derive(move || {
                        !signatures_info.with(|l| l.as_ref().is_some_and(|l| l.iter().any(|s| s.signed)))
                    })
                    busy=busy
                    sign_error=cert_error
                    on_sign=Callback::new(handle_cert_sign)
                    on_close=Callback::new(move |_| cert_modal_open.set(false))
                />
            </Show>
            <Show when=move || sig_modal_open.get()>
                <SignatureModal
                    confirm_label=Signal::derive(move || if picking_cert_image.get() {
                        i18n.t("sig.use", "Use This Signature")
                    } else {
                        i18n.t("sig.place", "Place on Page")
                    })
                    on_apply=Callback::new(move |(png, px_w, px_h): (String, u32, u32)| {
                        if picking_cert_image.get_untracked() {
                            cert_image.set(Some(png));
                            return;
                        }
                        let aspect = px_w.max(1) as f32 / px_h.max(1) as f32;
                        let (page_w, page_h) = active_page_dims_pt();
                        let mut rect = fit_aspect_rect(
                            page_w,
                            page_h,
                            aspect,
                            (page_w * 0.22).clamp(90.0, 148.0),
                            0.55,
                            (page_h * 0.095).clamp(40.0, 66.0),
                            0.25,
                            0.02,
                            0.012,
                            (0.5, 0.5),
                        );
                        rect.x = 0.58_f32.clamp(0.0, (1.0 - rect.width).max(0.0));
                        rect.y = 0.72_f32.clamp(0.0, (1.0 - rect.height).max(0.0));
                        set_pending_sig.set(Some(png));
                        set_pending_sig_aspect.set(Some(aspect));
                        set_overlay_rect.set(rect);
                        set_quick_mode.set(QuickMode::Sign);
                        set_sig_modal_open.set(false);
                    })
                    on_close=Callback::new(move |_| {
                        set_sig_modal_open.set(false);
                        picking_cert_image.set(false);
                    })
                />
            </Show>

            // Print Preview Studio Modal (live sheet preview, layout controls, native spooler + clean fallback)
            <Show when=move || print_modal_open.get()>
                <div class="modal-backdrop" on:click=move |_| set_print_modal_open.set(false)>
                    <div
                        class="modal print-modal"
                        role="dialog"
                        aria-modal="true"
                        aria-label=move || i18n.t("print.title", "Print Document")
                        on:click=move |ev: leptos::ev::MouseEvent| ev.stop_propagation()
                    >
                        <div class="modal-header">
                            <h3>{move || i18n.t("print.title", "Print Document")}</h3>
                            <button
                                type="button"
                                class="mini-btn"
                                on:click=move |_| set_print_modal_open.set(false)
                                aria-label=move || i18n.t("common.close", "Close")
                            >
                                {svg_icon(IC_X, 16, "currentColor")}
                            </button>
                        </div>

                        <div class="print-studio-grid">
                            // Left: live paper sheet preview
                            <div class="print-preview-pane">
                                <div class="print-preview-stage">
                                    <div
                                        class="print-preview-sheet"
                                        style=move || {
                                            let orient = print_orientation.get();
                                            let targets = print_target_pages.get();
                                            let idx = print_preview_idx.get().min(targets.len().saturating_sub(1));
                                            let target_page = targets.get(idx).copied().unwrap_or(1);
                                            let (pw, ph) = tab.with(|t| {
                                                t.meta
                                                    .pages
                                                    .iter()
                                                    .find(|p| p.page_number == target_page)
                                                    .map(|p| (p.width_pt.max(1.0), p.height_pt.max(1.0)))
                                                    .unwrap_or((595.0, 842.0))
                                            });
                                            let (eff_w, eff_h) = if print_page_scope.get() == "current_view" {
                                                let rect = print_current_view_rect.get();
                                                let rot = print_current_view_rot.get();
                                                let (rw, rh) = if (rot % 180).abs() == 90 { (ph, pw) } else { (pw, ph) };
                                                ((rw * rect.width).max(1.0), (rh * rect.height).max(1.0))
                                            } else {
                                                (pw, ph)
                                            };
                                            let (ar_w, ar_h) = match orient.as_str() {
                                                "portrait" => (210.0_f32, 297.0_f32),
                                                "landscape" => (297.0_f32, 210.0_f32),
                                                _ => (eff_w, eff_h),
                                            };
                                            let is_land = ar_w > ar_h;
                                            let pad_px = match print_margin_mm.get() {
                                                0 => 0,
                                                1..=8 => 9,
                                                _ => 18,
                                            };
                                            let filter = if print_grayscale.get() { "grayscale(100%)" } else { "none" };
                                            let size_css = if is_land {
                                                "width:100%;max-width:340px;"
                                            } else {
                                                "height:336px;width:auto;"
                                            };
                                            format!("{size_css}aspect-ratio:{ar_w:.1}/{ar_h:.1};padding:{pad_px}px;filter:{filter};")
                                        }
                                    >
                                        {move || {
                                            if print_target_pages.with(Vec::is_empty) {
                                                view! {
                                                    <span style="font-size:12px;color:#666;padding:12px;text-align:center">
                                                        {move || i18n.t("print.no_matching_pages", "No pages match this filter")}
                                                    </span>
                                                }.into_any()
                                            } else if let Some(url) = print_preview_url.get() {
                                                let mode = print_scale_mode.get();
                                                let pct = print_scale_percent.get().clamp(25, 200) as f32 / 100.0;
                                                let img_style = match mode.as_str() {
                                                    "custom" => format!("max-width:100%;max-height:100%;object-fit:contain;transform:scale({pct:.2});"),
                                                    "actual" => "max-width:100%;max-height:100%;object-fit:contain;".to_string(),
                                                    _ => "width:100%;height:100%;object-fit:contain;".to_string(),
                                                };
                                                view! { <img src=url alt="" style=img_style /> }.into_any()
                                            } else {
                                                view! {
                                                    <span style="font-size:12px;color:#666">
                                                        {move || i18n.t("print.preview_loading", "Rendering preview...")}
                                                    </span>
                                                }.into_any()
                                            }
                                        }}
                                    </div>
                                </div>

                                <div class="print-preview-bar">
                                    <button
                                        type="button"
                                        class="btn btn-sm"
                                        disabled=move || print_preview_idx.get() == 0
                                        on:click=move |_| set_print_preview_idx.update(|i| *i = i.saturating_sub(1))
                                    >
                                        {move || i18n.t("print.prev_page", "Prev")}
                                    </button>
                                    <span>
                                        {move || {
                                            let targets = print_target_pages.get();
                                            if targets.is_empty() {
                                                i18n.t("print.no_matching_pages", "No pages match this filter")
                                            } else {
                                                let idx = print_preview_idx.get().min(targets.len() - 1);
                                                let doc_page = targets[idx];
                                                i18n.tf(
                                                    "print.preview_counter",
                                                    "Sheet {pos} of {total} (Page {page})",
                                                    &[
                                                        ("pos", &(idx + 1).to_string()),
                                                        ("total", &targets.len().to_string()),
                                                        ("page", &doc_page.to_string()),
                                                    ],
                                                )
                                            }
                                        }}
                                    </span>
                                    <button
                                        type="button"
                                        class="btn btn-sm"
                                        disabled=move || {
                                            let len = print_target_pages.with(Vec::len);
                                            len == 0 || print_preview_idx.get() + 1 >= len
                                        }
                                        on:click=move |_| {
                                            let len = print_target_pages.with_untracked(Vec::len);
                                            if len > 0 {
                                                set_print_preview_idx.update(|i| *i = (*i + 1).min(len - 1));
                                            }
                                        }
                                    >
                                        {move || i18n.t("print.next_page", "Next")}
                                    </button>
                                </div>
                                <Show when=move || print_page_scope.get() == "current_view">
                                    <div style="text-align:center;font-size:11px;color:var(--text-muted);margin-top:4px">
                                        {move || {
                                            let target_page = print_current_view_page.get();
                                            let rect = print_current_view_rect.get();
                                            let rot = print_current_view_rot.get();
                                            let (pw, ph) = tab.with(|t| {
                                                t.meta
                                                    .pages
                                                    .iter()
                                                    .find(|p| p.page_number == target_page)
                                                    .map(|p| (p.width_pt.max(1.0), p.height_pt.max(1.0)))
                                                    .unwrap_or((595.0, 842.0))
                                            });
                                            let (rw, rh) = if (rot % 180).abs() == 90 { (ph, pw) } else { (pw, ph) };
                                            let w_in = (rw * rect.width) / 72.0;
                                            let h_in = (rh * rect.height) / 72.0;
                                            i18n.tf(
                                                "print.current_view_size",
                                                "Current view area: {w} x {h} in",
                                                &[("w", &format!("{w_in:.1}")), ("h", &format!("{h_in:.1}"))],
                                            )
                                        }}
                                    </div>
                                </Show>
                            </div>

                            // Right: print layout and queue controls
                            <div class="print-form-grid">
                                <label class="print-form-label" for="print-printer-select">
                                    {move || i18n.t("print.printer", "Printer")}
                                </label>
                                <div style="display:flex;gap:6px;align-items:center">
                                    <select
                                        id="print-printer-select"
                                        class="select"
                                        style="flex:1;min-width:0"
                                        prop:value=move || print_selected_printer.get()
                                        on:change=move |ev| set_print_selected_printer.set(event_target_value(&ev))
                                    >
                                        {move || match printers_info.get() {
                                            None => view! {
                                                <option value="">{move || i18n.t("print.loading", "Loading printers...")}</option>
                                            }.into_any(),
                                            Some(info) if info.printers.is_empty() => view! {
                                                <option value="">{move || i18n.t("print.no_printers", "No printers detected")}</option>
                                            }.into_any(),
                                            Some(info) => info.printers.into_iter().map(|p| {
                                                let pv = p.clone();
                                                view! { <option value=pv>{p}</option> }
                                            }).collect_view().into_any(),
                                        }}
                                    </select>
                                    <button
                                        type="button"
                                        class="btn btn-sm"
                                        title=move || i18n.t("print.refresh", "Refresh printers")
                                        on:click=move |_| refresh_printers()
                                    >
                                        {svg_icon(IC_ROTATE_CW, 13, "currentColor")}
                                    </button>
                                </div>

                                <label class="print-form-label" for="print-pages-scope">
                                    {move || i18n.t("print.pages", "Pages")}
                                </label>
                                <div style="display:flex;gap:6px;align-items:center">
                                    <select
                                        id="print-pages-scope"
                                        class="select"
                                        style="flex:1"
                                        prop:value=move || print_page_scope.get()
                                        on:change=move |ev| {
                                            set_print_page_scope.set(event_target_value(&ev));
                                            set_print_preview_idx.set(0);
                                        }
                                    >
                                        <option value="all">{move || i18n.t("print.pages_all", "All pages")}</option>
                                        <option value="current">{move || i18n.t("print.pages_current", "Current page")}</option>
                                        <option value="current_view">{move || i18n.t("print.pages_current_view", "Current view")}</option>
                                        <option value="range">{move || i18n.t("print.pages_range", "Custom range")}</option>
                                    </select>
                                    <Show when=move || print_page_scope.get() == "range">
                                        <input
                                            class="input"
                                            style="width:94px"
                                            placeholder="1-3, 5"
                                            prop:value=move || print_page_range.get()
                                            on:input=move |ev| {
                                                set_print_page_range.set(event_target_value(&ev));
                                                set_print_preview_idx.set(0);
                                            }
                                        />
                                    </Show>
                                </div>

                                <label class="print-form-label" for="print-subset-select">
                                    {move || i18n.t("print.subset", "Subset")}
                                </label>
                                <div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap">
                                    <select
                                        id="print-subset-select"
                                        class="select"
                                        style="flex:1;min-width:110px"
                                        disabled=move || print_page_scope.get() == "current_view"
                                        prop:value=move || print_page_subset.get()
                                        on:change=move |ev| {
                                            set_print_page_subset.set(event_target_value(&ev));
                                            set_print_preview_idx.set(0);
                                        }
                                    >
                                        <option value="all">{move || i18n.t("print.subset_all", "All")}</option>
                                        <option value="odd">{move || i18n.t("print.subset_odd", "Odd pages")}</option>
                                        <option value="even">{move || i18n.t("print.subset_even", "Even pages")}</option>
                                    </select>
                                    <label style="display:flex;align-items:center;gap:5px;cursor:pointer;font-size:12px;white-space:nowrap">
                                        <input
                                            type="checkbox"
                                            disabled=move || print_page_scope.get() == "current_view"
                                            prop:checked=move || print_reverse_order.get()
                                            on:change=move |ev| {
                                                set_print_reverse_order.set(event_target_checked(&ev));
                                                set_print_preview_idx.set(0);
                                            }
                                        />
                                        <span>{move || i18n.t("print.reverse_order", "Reverse")}</span>
                                    </label>
                                </div>

                                <label class="print-form-label" for="print-copies-input">
                                    {move || i18n.t("print.copies", "Copies")}
                                </label>
                                <input
                                    id="print-copies-input"
                                    type="number"
                                    class="input"
                                    style="width:86px"
                                    min="1"
                                    max="99"
                                    prop:value=move || print_copies.get().to_string()
                                    on:input=move |ev| {
                                        if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                            set_print_copies.set(v.clamp(1, 99));
                                        }
                                    }
                                />

                                <label class="print-form-label" for="print-orientation-select">
                                    {move || i18n.t("print.orientation", "Orientation")}
                                </label>
                                <select
                                    id="print-orientation-select"
                                    class="select"
                                    prop:value=move || print_orientation.get()
                                    on:change=move |ev| set_print_orientation.set(event_target_value(&ev))
                                >
                                    <option value="auto">{move || i18n.t("print.orient_auto", "Auto")}</option>
                                    <option value="portrait">{move || i18n.t("print.orient_portrait", "Portrait")}</option>
                                    <option value="landscape">{move || i18n.t("print.orient_landscape", "Landscape")}</option>
                                </select>

                                <label class="print-form-label" for="print-scale-select">
                                    {move || i18n.t("print.scaling", "Scaling")}
                                </label>
                                <div style="display:flex;gap:6px;align-items:center">
                                    <select
                                        id="print-scale-select"
                                        class="select"
                                        style="flex:1"
                                        prop:value=move || print_scale_mode.get()
                                        on:change=move |ev| set_print_scale_mode.set(event_target_value(&ev))
                                    >
                                        <option value="fit">{move || i18n.t("print.fit_to_page", "Fit to page")}</option>
                                        <option value="actual">{move || i18n.t("print.scale_actual", "Actual size (100%)")}</option>
                                        <option value="custom">{move || i18n.t("print.scale_custom", "Custom %")}</option>
                                    </select>
                                    <Show when=move || print_scale_mode.get() == "custom">
                                        <input
                                            type="number"
                                            class="input"
                                            style="width:72px"
                                            min="25"
                                            max="200"
                                            prop:value=move || print_scale_percent.get().to_string()
                                            on:input=move |ev| {
                                                if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                                    set_print_scale_percent.set(v.clamp(25, 200));
                                                }
                                            }
                                        />
                                    </Show>
                                </div>

                                <label class="print-form-label" for="print-margin-select">
                                    {move || i18n.t("print.margins", "Margins")}
                                </label>
                                <select
                                    id="print-margin-select"
                                    class="select"
                                    prop:value=move || print_margin_mm.get().to_string()
                                    on:change=move |ev| {
                                        if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                            set_print_margin_mm.set(v);
                                        }
                                    }
                                >
                                    <option value="0">{move || i18n.t("print.margin_none", "None (0 mm)")}</option>
                                    <option value="6">{move || i18n.t("print.margin_narrow", "Narrow (6 mm)")}</option>
                                    <option value="12">{move || i18n.t("print.margin_default", "Default (12 mm)")}</option>
                                </select>

                                <label class="print-form-label" for="print-color-select">
                                    {move || i18n.t("print.color_mode", "Color")}
                                </label>
                                <select
                                    id="print-color-select"
                                    class="select"
                                    prop:value=move || if print_grayscale.get() { "gray" } else { "color" }
                                    on:change=move |ev| set_print_grayscale.set(event_target_value(&ev) == "gray")
                                >
                                    <option value="color">{move || i18n.t("print.color_full", "Color")}</option>
                                    <option value="gray">{move || i18n.t("print.color_gray", "Grayscale")}</option>
                                </select>

                                <label class="print-form-label" for="print-sides-select">
                                    {move || i18n.t("print.sides", "Sides")}
                                </label>
                                <select
                                    id="print-sides-select"
                                    class="select"
                                    prop:value=move || print_duplex.get()
                                    on:change=move |ev| set_print_duplex.set(event_target_value(&ev))
                                >
                                    <option value="simplex">{move || i18n.t("print.sides_one", "One-sided")}</option>
                                    <option value="long">{move || i18n.t("print.sides_two_long", "Two-sided (long edge)")}</option>
                                    <option value="short">{move || i18n.t("print.sides_two_short", "Two-sided (short edge)")}</option>
                                </select>

                                <label class="print-form-label" for="print-dpi-select">
                                    {move || i18n.t("print.quality", "Quality")}
                                </label>
                                <select
                                    id="print-dpi-select"
                                    class="select"
                                    prop:value=move || print_dpi.get().to_string()
                                    on:change=move |ev| {
                                        if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                            set_print_dpi.set(v);
                                        }
                                    }
                                >
                                    <option value="200">{move || i18n.t("print.quality_standard", "Standard (200 DPI)")}</option>
                                    <option value="300">{move || i18n.t("print.quality_high", "High (300 DPI)")}</option>
                                    <option value="400">{move || i18n.t("print.quality_ultra", "Ultra (400 DPI)")}</option>
                                    <option value="600">{move || i18n.t("print.quality_maximum", "Maximum (600 DPI)")}</option>
                                </select>
                            </div>
                        </div>

                        {move || printers_error.get().map(|err| view! {
                            <p style="font-size:11.5px;color:var(--danger)">{err}</p>
                        })}

                        <Show when=move || printers_info.with(|i| i.as_ref().is_some_and(|v| v.printers.is_empty()))>
                            <p style="font-size:11.5px;color:var(--text-muted)">
                                {move || i18n.t("print.no_printers_hint", "No OS printer queue was found. You can still use the system print dialog below.")}
                            </p>
                        </Show>

                        <div class="modal-actions" style="justify-content:space-between;flex-wrap:wrap">
                            <button
                                type="button"
                                class="btn"
                                disabled=move || printing_busy.get() || print_target_pages.with(Vec::is_empty)
                                on:click=move |_| {
                                    let path = tab.with_untracked(|t| t.meta.file_path.clone());
                                    let scope = print_page_scope.get_untracked();
                                    let target_pages = print_target_pages.get_untracked();
                                    let view_rect = print_current_view_rect.get_untracked();
                                    let view_rot = print_current_view_rot.get_untracked();
                                    set_printing_busy.set(true);
                                    wasm_bindgen_futures::spawn_local(async move {
                                        let mut urls = Vec::with_capacity(target_pages.len());
                                        if scope == "current_view" {
                                            if let Some(&p) = target_pages.first()
                                                && let Ok(r) = tauri_api::render_cropped_page(
                                                    &path,
                                                    p,
                                                    &view_rect,
                                                    view_rot,
                                                    2.0,
                                                )
                                                .await
                                            {
                                                urls.push(r.data_url);
                                            }
                                        } else {
                                            for p in target_pages {
                                                if let Ok(r) = tauri_api::render_page(&path, p, 2.0).await {
                                                    urls.push(r.data_url);
                                                }
                                            }
                                        }
                                        set_print_sheet_pages.try_set(urls);
                                        set_print_modal_open.try_set(false);
                                        set_printing_busy.try_set(false);
                                        if let Some(w) = web_sys::window() {
                                            let once_opts = web_sys::AddEventListenerOptions::new();
                                            once_opts.set_once(true);
                                            let cleanup_cb = wasm_bindgen::closure::Closure::once_into_js(move || {
                                                set_print_sheet_pages.try_set(Vec::new());
                                            });
                                            let _ = w.add_event_listener_with_callback_and_add_event_listener_options(
                                                "afterprint",
                                                cleanup_cb.as_ref().unchecked_ref(),
                                                &once_opts,
                                            );
                                            let fire_cb = wasm_bindgen::closure::Closure::once_into_js(move || {
                                                if let Some(win) = web_sys::window() {
                                                    let _ = win.print();
                                                }
                                            });
                                            let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(
                                                fire_cb.as_ref().unchecked_ref(),
                                                80,
                                            );
                                        }
                                    });
                                }
                            >
                                {move || i18n.t("print.system_dialog", "System Print Dialog...")}
                            </button>

                            <div style="display:flex;gap:8px">
                                <button
                                    type="button"
                                    class="btn"
                                    on:click=move |_| set_print_modal_open.set(false)
                                >
                                    {move || i18n.t("common.cancel", "Cancel")}
                                </button>
                                <button
                                    type="button"
                                    class="btn btn-primary"
                                    disabled=move || {
                                        printing_busy.get()
                                            || print_target_pages.with(Vec::is_empty)
                                            || printers_info.with(|i| i.as_ref().is_none_or(|v| v.printers.is_empty()))
                                    }
                                    on:click=move |_| {
                                        let path = tab.with_untracked(|t| t.meta.file_path.clone());
                                        let scope = print_page_scope.get_untracked();
                                        let is_view = scope == "current_view";
                                        let pages_spec = match scope.as_str() {
                                            "current" => Some(current_source_page.get_untracked().to_string()),
                                            "current_view" => Some(print_current_view_page.get_untracked().to_string()),
                                            "range" => {
                                                let s = print_page_range.get_untracked().trim().to_string();
                                                if s.is_empty() { None } else { Some(s) }
                                            }
                                            _ => None,
                                        };
                                        let printer_val = print_selected_printer.get_untracked();
                                        let scale_mode = print_scale_mode.get_untracked();
                                        let opts = tauri_api::PrintJobOptions {
                                            path,
                                            printer: (!printer_val.trim().is_empty()).then_some(printer_val),
                                            pages: pages_spec,
                                            copies: print_copies.get_untracked(),
                                            orientation: print_orientation.get_untracked(),
                                            fit_to_page: scale_mode == "fit",
                                            dpi: Some(print_dpi.get_untracked()),
                                            scale_mode,
                                            scale_percent: Some(print_scale_percent.get_untracked()),
                                            margin_mm: Some(print_margin_mm.get_untracked() as f32),
                                            grayscale: print_grayscale.get_untracked(),
                                            duplex: print_duplex.get_untracked(),
                                            page_subset: Some(if is_view {
                                                "all".to_string()
                                            } else {
                                                print_page_subset.get_untracked()
                                            }),
                                            reverse_order: !is_view && print_reverse_order.get_untracked(),
                                            crop_rect: is_view.then(|| print_current_view_rect.get_untracked()),
                                            extra_rotation: if is_view {
                                                print_current_view_rot.get_untracked()
                                            } else {
                                                0
                                            },
                                        };
                                        set_printing_busy.set(true);
                                        wasm_bindgen_futures::spawn_local(async move {
                                            match tauri_api::print_pdf(&opts).await {
                                                Ok(count) => {
                                                    set_print_modal_open.try_set(false);
                                                    on_status.run((
                                                        StatusKind::Ok,
                                                        i18n.tf(
                                                            "print.sent",
                                                            "Sent {count} page(s) to printer.",
                                                            &[("count", &count.to_string())],
                                                        ),
                                                    ));
                                                }
                                                Err(err) => {
                                                    on_status.run((
                                                        StatusKind::Err,
                                                        i18n.tf(
                                                            "print.failed",
                                                            "Print failed: {err}",
                                                            &[("err", &err)],
                                                        ),
                                                    ));
                                                }
                                            }
                                            set_printing_busy.try_set(false);
                                        });
                                    }
                                >
                                    {svg_icon(IC_PRINT, 13, "currentColor")}
                                    " "
                                    {move || if printing_busy.get() {
                                        i18n.t("print.sending", "Printing...")
                                    } else {
                                        i18n.t("print.submit", "Print")
                                    }}
                                </button>
                            </div>
                        </div>
                    </div>
                </div>
            </Show>

            // Hidden clean multi-page sheet used only by System Print Dialog fallback
            <div
                id="paperbat-print-sheet"
                class="print-sheet"
                style=move || {
                    let m = print_margin_mm.get();
                    let f = if print_grayscale.get() { "grayscale(100%)" } else { "none" };
                    format!("--print-margin:{m}mm;--print-filter:{f};")
                }
            >
                {move || print_sheet_pages.get().into_iter().map(|url| view! {
                    <img class="print-sheet-page" src=url alt="" />
                }).collect_view()}
            </div>

            // Visual Compare Diff Modal
            {move || compare_report.get().map(|rep| {
                let heading = i18n.tf(
                    "studio.compare.heading",
                    "Visual Compare - Page {page} ({pct}% pixel diff)",
                    &[
                        ("page", &rep.page_number.to_string()),
                        ("pct", &format!("{:.2}", rep.diff_pixel_percent)),
                    ],
                );
                let sub = i18n.tf(
                    "studio.compare.sub",
                    "Magenta pixels highlight visual differences between Document A ({a}p) and Document B ({b}p).",
                    &[("a", &rep.pages_a.to_string()), ("b", &rep.pages_b.to_string())],
                );
                let added_title = i18n.tf("studio.compare.added", "Added Lines ({count})", &[("count", &rep.added_lines.len().to_string())]);
                let added_body = if rep.added_lines.is_empty() {
                    i18n.t("studio.compare.none", "(None)")
                } else {
                    rep.added_lines.join("\n")
                };
                let removed_title = i18n.tf("studio.compare.removed", "Removed Lines ({count})", &[("count", &rep.removed_lines.len().to_string())]);
                let removed_body = if rep.removed_lines.is_empty() {
                    i18n.t("studio.compare.none", "(None)")
                } else {
                    rep.removed_lines.join("\n")
                };
                let active_page_num = rep.page_number;
                let close_compare = move || {
                    set_compare_report.set(None);
                    set_compare_all_report.set(None);
                    set_compare_other_path.set(None);
                };
                view! {
                    <div class="modal-backdrop" on:click=move |_| close_compare()>
                        <div
                            class="modal"
                            style="width:780px;max-height:88vh"
                            on:click=move |ev: leptos::ev::MouseEvent| ev.stop_propagation()
                        >
                            <div class="modal-header">
                                <h3>{heading}</h3>
                                <button
                                    type="button"
                                    class="mini-btn"
                                    on:click=move |_| close_compare()
                                >
                                    {svg_icon(IC_X, 16, "currentColor")}
                                </button>
                            </div>
                            <p style="font-size:12px;color:var(--text-muted)">{sub}</p>
                            {move || compare_all_report.get().map(|doc_diff| {
                                let total_pages = doc_diff.pages.len().to_string();
                                let changed_count = doc_diff.pages_changed.to_string();
                                let added_total = doc_diff.total_added_lines.to_string();
                                let removed_total = doc_diff.total_removed_lines.to_string();
                                let summary_txt = i18n.tf(
                                    "studio.compare.all_pages_summary",
                                    "All pages: {changed} of {total} changed (+{added} / -{removed} lines)",
                                    &[
                                        ("changed", &changed_count),
                                        ("total", &total_pages),
                                        ("added", &added_total),
                                        ("removed", &removed_total),
                                    ],
                                );
                                view! {
                                    <div style="display:flex;flex-direction:column;gap:6px;padding:8px;border-radius:6px;background:var(--bg-input);border:1px solid var(--border)">
                                        <div style="font-size:11.5px;font-weight:600">{summary_txt}</div>
                                        <div style="display:flex;gap:5px;overflow-x:auto;padding-bottom:2px">
                                            {doc_diff.pages.into_iter().map(|p| {
                                                let page_num = p.page_number;
                                                let is_changed = p.status != "unchanged";
                                                let is_active = page_num == active_page_num;
                                                let border_color = if is_active {
                                                    "var(--accent)"
                                                } else if is_changed {
                                                    "#f59e0b"
                                                } else {
                                                    "var(--border)"
                                                };
                                                let text_color = if is_changed { "#fbbf24" } else { "var(--text-muted)" };
                                                let status_hint = if is_changed {
                                                    i18n.t("studio.compare.page_changed", "Changed")
                                                } else {
                                                    i18n.t("studio.compare.page_same", "Same")
                                                };
                                                let pill_style = format!(
                                                    "padding:3px 8px;font-size:11px;border-radius:999px;border:1px solid {border_color};color:{text_color};background:{};cursor:pointer;white-space:nowrap",
                                                    if is_active { "var(--bg-hover)" } else { "transparent" }
                                                );
                                                view! {
                                                    <button
                                                        type="button"
                                                        style=pill_style
                                                        title=status_hint
                                                        disabled=move || busy.get()
                                                        on:click=move |_| {
                                                            let Some(other) = compare_other_path.get_untracked() else {
                                                                return;
                                                            };
                                                            let path = tab.with_untracked(|t| t.meta.file_path.clone());
                                                            set_busy.try_set(true);
                                                            wasm_bindgen_futures::spawn_local(async move {
                                                                match tauri_api::compare_pdfs(&path, &other, page_num).await {
                                                                    Ok(next_rep) => {
                                                                        set_compare_report.try_set(Some(next_rep));
                                                                    }
                                                                    Err(err) => on_status.run((StatusKind::Err, err)),
                                                                }
                                                                set_busy.try_set(false);
                                                            });
                                                        }
                                                    >
                                                        {format!("P{page_num}")}
                                                    </button>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </div>
                                }
                            })}
                            <div style="display:grid;grid-template-columns:1.3fr 1fr;gap:12px;overflow:auto">
                                <div style="background:#fff;border-radius:6px;overflow:hidden">
                                    <img
                                        src=rep.diff_data_url
                                        alt="Visual diff"
                                        style="width:100%;display:block"
                                    />
                                </div>
                                <div style="display:flex;flex-direction:column;gap:8px;font-size:12px">
                                    <strong style="color:#4ade80">{added_title}</strong>
                                    <pre class="text-preview" dir="auto" style="max-height:160px">{added_body}</pre>
                                    <strong style="color:#f87171">{removed_title}</strong>
                                    <pre class="text-preview" dir="auto" style="max-height:160px">{removed_body}</pre>
                                </div>
                            </div>
                            <div class="modal-actions">
                                <button
                                    type="button"
                                    class="btn btn-primary"
                                    on:click=move |_| close_compare()
                                >
                                    {move || i18n.t("common.close", "Close")}
                                </button>
                            </div>
                        </div>
                    </div>
                }
            })}
        </>
    }
}

#[cfg(test)]
mod last_page_tests {
    use super::{restored_page_index, saved_page_index, with_saved_page_index};

    #[test]
    fn remembered_page_round_trips_and_normalizes_windows_paths() {
        let raw = with_saved_page_index(None, r"C:\Docs\Book.pdf", 7).expect("first write");
        assert_eq!(saved_page_index(Some(&raw), r"C:\Docs\Book.pdf"), Some(7));
        // The same file typed with forward slashes or different case hits the same entry.
        assert_eq!(saved_page_index(Some(&raw), "c:/docs/BOOK.PDF"), Some(7));
        assert_eq!(saved_page_index(Some(&raw), r"C:\Docs\Other.pdf"), None);
    }

    #[test]
    fn unchanged_page_is_not_rewritten() {
        let raw = with_saved_page_index(None, r"C:\Docs\Book.pdf", 7).unwrap();
        assert_eq!(
            with_saved_page_index(Some(&raw), r"C:\Docs\Book.pdf", 7),
            None
        );
        let next = with_saved_page_index(Some(&raw), r"C:\Docs\Book.pdf", 8).unwrap();
        assert_eq!(saved_page_index(Some(&next), r"C:\Docs\Book.pdf"), Some(8));
    }

    #[test]
    fn multiple_documents_keep_separate_pages() {
        let a = with_saved_page_index(None, r"C:\Docs\A.pdf", 2).unwrap();
        let b = with_saved_page_index(Some(&a), r"C:\Docs\B.pdf", 9).unwrap();
        assert_eq!(saved_page_index(Some(&b), r"C:\Docs\A.pdf"), Some(2));
        assert_eq!(saved_page_index(Some(&b), r"C:\Docs\B.pdf"), Some(9));
    }

    #[test]
    fn restored_page_is_clamped_and_handles_missing_or_bad_data() {
        let raw = with_saved_page_index(None, r"C:\Docs\Book.pdf", 50).unwrap();
        assert_eq!(restored_page_index(Some(&raw), r"C:\Docs\Book.pdf", 10), 9);
        assert_eq!(restored_page_index(Some(&raw), r"C:\Docs\Book.pdf", 0), 0);
        assert_eq!(restored_page_index(None, r"C:\Docs\Book.pdf", 10), 0);
        assert_eq!(
            restored_page_index(Some("not json"), r"C:\Docs\Book.pdf", 10),
            0
        );
        assert_eq!(restored_page_index(Some(&raw), r"C:\Docs\New.pdf", 10), 0);
        assert_eq!(with_saved_page_index(None, "   ", 3), None);
    }
}

#[cfg(test)]
mod text_highlight_selection_tests {
    use super::{normalize_selection_rects, selection_popover_anchor};
    use crate::tauri_api::NormalizedRect;

    fn nr(x: f32, y: f32, width: f32, height: f32) -> NormalizedRect {
        NormalizedRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn selection_rects_are_normalized_to_the_page_stage() {
        // Stage at (100, 50) sized 400x800; selection from (300, 250) sized 100x20.
        let out =
            normalize_selection_rects(&[(300.0, 250.0, 100.0, 20.0)], (100.0, 50.0, 400.0, 800.0));
        assert_eq!(out.len(), 1);
        assert!((out[0].x - 0.5).abs() < 1e-6);
        assert!((out[0].y - 0.25).abs() < 1e-6);
        assert!((out[0].width - 0.25).abs() < 1e-6);
        assert!((out[0].height - 0.025).abs() < 1e-6);
    }

    #[test]
    fn selection_rects_are_clamped_and_slivers_dropped() {
        let stage = (0.0, 0.0, 400.0, 800.0);
        // A rect sticking out of the right/bottom edges is clamped to the page.
        let out = normalize_selection_rects(&[(350.0, 780.0, 100.0, 40.0)], stage);
        assert_eq!(out.len(), 1);
        assert!((out[0].x + out[0].width - 1.0).abs() < 1e-6);
        assert!((out[0].y + out[0].height - 1.0).abs() < 1e-6);
        // Entirely outside the page, zero-sized, sub-pixel slivers and NaN vanish.
        let dropped = normalize_selection_rects(
            &[
                (500.0, 10.0, 40.0, 20.0),
                (10.0, 10.0, 0.0, 20.0),
                (10.0, 10.0, 0.4, 20.0),
                (f64::NAN, 0.0, 10.0, 10.0),
            ],
            stage,
        );
        assert!(
            dropped.is_empty(),
            "expected noise to be dropped, got {dropped:?}"
        );
        // A zero-size stage yields nothing instead of dividing by zero.
        assert!(
            normalize_selection_rects(&[(0.0, 0.0, 10.0, 10.0)], (0.0, 0.0, 0.0, 0.0)).is_empty()
        );
    }

    #[test]
    fn popover_anchor_sits_above_the_top_line_unless_it_would_clip() {
        let lines = [nr(0.2, 0.30, 0.5, 0.03), nr(0.15, 0.36, 0.6, 0.03)];
        let (ax, ay, below) = selection_popover_anchor(&lines);
        assert!((ax - 0.45).abs() < 1e-6, "centered on the top line");
        assert!((ay - 0.30).abs() < 1e-6, "anchored to the top line");
        assert!(!below, "room above the selection keeps the palette on top");

        // Near the top edge the palette flips below the last selected line and stays
        // away from the page edge horizontally.
        let top_lines = [nr(0.0, 0.02, 0.1, 0.03), nr(0.02, 0.07, 0.6, 0.03)];
        let (ax, ay, below) = selection_popover_anchor(&top_lines);
        assert!(below);
        assert!(
            (ay - 0.10).abs() < 1e-6,
            "anchored to the bottom of the last line"
        );
        assert!(
            (ax - 0.10).abs() < 1e-6,
            "anchor x clamps away from the edge"
        );

        assert_eq!(selection_popover_anchor(&[]), (0.5, 0.5, false));
    }
}

#[cfg(test)]
mod render_window_tests {
    use super::{keep_rendered_page, render_window_bounds, render_window_order};

    fn pages(n: u32) -> Vec<u32> {
        (1..=n).collect()
    }

    #[test]
    fn window_is_center_out_and_capped() {
        // Middle of a large document: only 11 pages, visible page first.
        let order = render_window_order(&pages(500), 250, 5);
        assert_eq!(order.len(), 11);
        assert_eq!(order[0], 251);
        assert_eq!(order[1], 252);
        assert_eq!(order[2], 250);
        assert!(order.iter().all(|&p| (246..=256).contains(&p)));
    }

    #[test]
    fn window_clamps_at_edges_and_small_docs_render_fully() {
        assert_eq!(render_window_bounds(500, 0, 5), (0, 6));
        assert_eq!(render_window_bounds(500, 499, 5), (494, 500));
        assert_eq!(render_window_bounds(0, 0, 5), (0, 0));
        // Small document: every page stays inside the window as before.
        let order = render_window_order(&pages(8), 3, 5);
        assert_eq!(order.len(), 8);
        assert_eq!(order[0], 4);
    }

    #[test]
    fn keep_radius_evicts_far_pages_only() {
        let unique = pages(500);
        // Retained range around anchor 251: pages 241 through 261 (max 21 pages).
        assert!(keep_rendered_page(&unique, 250, 10, 241));
        assert!(keep_rendered_page(&unique, 250, 10, 261));
        assert!(!keep_rendered_page(&unique, 250, 10, 240));
        assert!(!keep_rendered_page(&unique, 250, 10, 262));
        assert!(!keep_rendered_page(&unique, 250, 10, 1));
        let kept = unique
            .iter()
            .filter(|&&p| keep_rendered_page(&unique, 250, 10, p))
            .count();
        assert_eq!(kept, 21);
    }
}

#[cfg(test)]
mod zoom_anchor_tests {
    use super::{
        capture_axis_anchor, compute_anchored_scroll_target, find_anchor_page,
        resolve_zoom_anchor_client, resolved_stage_css_size, snap_stage_css_size,
    };

    const TOP_PAD: f64 = 24.0;
    const GAP: f64 = 20.0;
    const VP_TOP: f64 = 100.0;
    const VP_HEIGHT: f64 = 700.0;

    fn page_rect_y(page_heights: &[f64], zoom: f64, scroll_top: f64, idx: usize) -> (f64, f64) {
        let mut y = TOP_PAD;
        for &h in &page_heights[..idx] {
            y += h * zoom + GAP;
        }
        let top = VP_TOP + y - scroll_top;
        (top, top + page_heights[idx] * zoom)
    }

    fn initial_scroll_for_page(
        page_heights: &[f64],
        zoom: f64,
        idx: usize,
        frac: f64,
        anchor_y: f64,
    ) -> f64 {
        let mut y = TOP_PAD;
        for &h in &page_heights[..idx] {
            y += h * zoom + GAP;
        }
        y + frac * page_heights[idx] * zoom - (anchor_y - VP_TOP)
    }

    #[test]
    fn zoom_in_from_page_35_pins_page_position() {
        let heights = vec![841.89; 150];
        let anchor_y = VP_TOP + VP_HEIGHT * 0.5;
        let target_idx = 34; // 1-indexed page 35
        let target_frac = 0.35;
        let mut zoom = 1.5;
        let mut scroll_top =
            initial_scroll_for_page(&heights, zoom, target_idx, target_frac, anchor_y);

        for next_zoom in [1.6, 1.7, 1.8, 1.9, 2.0] {
            let page_idx = find_anchor_page(heights.len(), anchor_y, |i| {
                Some(page_rect_y(&heights, zoom, scroll_top, i))
            })
            .unwrap();
            assert_eq!(page_idx, target_idx);
            let (old_top, old_bottom) = page_rect_y(&heights, zoom, scroll_top, page_idx);
            let (frac_y, extra_dy) = capture_axis_anchor(anchor_y, old_top, old_bottom - old_top);

            zoom = next_zoom;
            let (new_top, new_bottom) = page_rect_y(&heights, zoom, scroll_top, page_idx);
            scroll_top = compute_anchored_scroll_target(
                scroll_top,
                new_top,
                new_bottom - new_top,
                frac_y,
                extra_dy,
                anchor_y,
            ) as f64;

            let (pinned_top, pinned_bottom) = page_rect_y(&heights, zoom, scroll_top, target_idx);
            let pinned_y = pinned_top + target_frac * (pinned_bottom - pinned_top);
            assert!(
                (pinned_y - anchor_y).abs() <= 1.0,
                "zoom {zoom}: pinned_y={pinned_y} drifted from anchor_y={anchor_y}"
            );
        }
    }

    #[test]
    fn zoom_out_from_page_90_pins_page_position() {
        let heights = vec![841.89; 150];
        let anchor_y = VP_TOP + VP_HEIGHT * 0.5;
        let target_idx = 89; // 1-indexed page 90
        let target_frac = 0.25;
        let mut zoom = 0.7;
        let mut scroll_top =
            initial_scroll_for_page(&heights, zoom, target_idx, target_frac, anchor_y);

        for next_zoom in [0.6, 0.5, 0.4] {
            let page_idx = find_anchor_page(heights.len(), anchor_y, |i| {
                Some(page_rect_y(&heights, zoom, scroll_top, i))
            })
            .unwrap();
            assert_eq!(page_idx, target_idx);
            let (old_top, old_bottom) = page_rect_y(&heights, zoom, scroll_top, page_idx);
            let (frac_y, extra_dy) = capture_axis_anchor(anchor_y, old_top, old_bottom - old_top);

            zoom = next_zoom;
            let (new_top, new_bottom) = page_rect_y(&heights, zoom, scroll_top, page_idx);
            scroll_top = compute_anchored_scroll_target(
                scroll_top,
                new_top,
                new_bottom - new_top,
                frac_y,
                extra_dy,
                anchor_y,
            ) as f64;

            let (pinned_top, pinned_bottom) = page_rect_y(&heights, zoom, scroll_top, target_idx);
            let pinned_y = pinned_top + target_frac * (pinned_bottom - pinned_top);
            assert!(
                (pinned_y - anchor_y).abs() <= 1.0,
                "zoom {zoom}: pinned_y={pinned_y} drifted from anchor_y={anchor_y}"
            );
        }
    }

    #[test]
    fn mixed_page_heights_and_horizontal_anchor_clamp_cleanly() {
        let heights = vec![841.89, 595.28, 1200.0, 612.0, 841.89];
        let anchor_y = VP_TOP + 220.0;
        let zoom = 1.0;
        let scroll_top = initial_scroll_for_page(&heights, zoom, 2, 0.6, anchor_y);
        let (old_top, old_bottom) = page_rect_y(&heights, zoom, scroll_top, 2);
        let (frac_y, extra_dy) = capture_axis_anchor(anchor_y, old_top, old_bottom - old_top);

        let next_zoom = 1.4;
        let (new_top, new_bottom) = page_rect_y(&heights, next_zoom, scroll_top, 2);
        let next_scroll_top = compute_anchored_scroll_target(
            scroll_top,
            new_top,
            new_bottom - new_top,
            frac_y,
            extra_dy,
            anchor_y,
        ) as f64;
        let (pinned_top, pinned_bottom) = page_rect_y(&heights, next_zoom, next_scroll_top, 2);
        let pinned_y = pinned_top + 0.6 * (pinned_bottom - pinned_top);
        assert!((pinned_y - anchor_y).abs() <= 1.0);

        // Horizontal zoom-in preserves cursor X; zooming out past left edge clamps at 0.
        let (frac_x, extra_dx) = capture_axis_anchor(500.0, 100.0, 800.0);
        assert_eq!((frac_x, extra_dx), (0.5, 0.0));
        assert_eq!(
            compute_anchored_scroll_target(200.0, 100.0, 1000.0, frac_x, extra_dx, 500.0),
            300
        );
        assert_eq!(
            compute_anchored_scroll_target(40.0, 100.0, 400.0, frac_x, extra_dx, 500.0),
            0
        );
    }

    #[test]
    fn find_anchor_page_handles_gaps_edges_missing_and_empty() {
        let rects = [(100.0, 300.0), (320.0, 520.0), (540.0, 740.0)];
        assert_eq!(find_anchor_page(0, 200.0, |_| None), None);
        assert_eq!(find_anchor_page(3, 50.0, |i| Some(rects[i])), Some(0));
        assert_eq!(find_anchor_page(3, 250.0, |i| Some(rects[i])), Some(0));
        assert_eq!(find_anchor_page(3, 309.0, |i| Some(rects[i])), Some(0));
        assert_eq!(find_anchor_page(3, 311.0, |i| Some(rects[i])), Some(1));
        assert_eq!(find_anchor_page(3, 900.0, |i| Some(rects[i])), Some(2));
        // Missing middle element falls back to linear scan cleanly.
        assert_eq!(
            find_anchor_page(3, 600.0, |i| if i == 1 { None } else { Some(rects[i]) }),
            Some(2)
        );
    }

    #[test]
    fn resolve_zoom_anchor_client_falls_back_to_viewport_center() {
        assert_eq!(
            resolve_zoom_anchor_client(100.0, 50.0, 800.0, 600.0, Some((250.0, 300.0))),
            (250.0, 300.0)
        );
        assert_eq!(
            resolve_zoom_anchor_client(100.0, 50.0, 800.0, 600.0, Some((950.0, 300.0))),
            (500.0, 350.0)
        );
        assert_eq!(
            resolve_zoom_anchor_client(100.0, 50.0, 800.0, 600.0, None),
            (500.0, 350.0)
        );
    }

    #[test]
    fn snap_stage_css_size_aligns_to_exact_physical_pixels() {
        for dpr in [1.0_f32, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
            for zoom in [0.75_f32, 1.0, 1.15, 1.3748] {
                let (w, h) = snap_stage_css_size(595.28, 841.89, zoom, dpr);
                let pw = w * dpr;
                let ph = h * dpr;
                assert!(
                    (pw - pw.round()).abs() < 1e-3,
                    "dpr={dpr} zoom={zoom}: w*dpr={pw} not integral"
                );
                assert!(
                    (ph - ph.round()).abs() < 1e-3,
                    "dpr={dpr} zoom={zoom}: h*dpr={ph} not integral"
                );
            }
        }
    }

    #[test]
    fn resolved_stage_css_size_locks_to_bitmap_only_when_settled_and_unrotated() {
        // Settled, unrotated, within 4 px: locks 1:1 to rendered bitmap.
        let (w, h) = resolved_stage_css_size(595.28, 841.89, 1.0, 1.0, 1.25, 0, Some((743, 1052)));
        assert!((w - 594.4).abs() < 1e-4);
        assert!((h - 841.6).abs() < 1e-4);

        // Active zoom transition: falls back to snapped dimensions.
        let snap_zoom = snap_stage_css_size(595.28, 841.89, 1.1, 1.25);
        assert_eq!(
            resolved_stage_css_size(595.28, 841.89, 1.1, 1.0, 1.25, 0, Some((743, 1052))),
            snap_zoom
        );

        // Stale bitmap (>4 px away): falls back to snapped dimensions.
        let snap_one = snap_stage_css_size(595.28, 841.89, 1.0, 1.25);
        assert_eq!(
            resolved_stage_css_size(595.28, 841.89, 1.0, 1.0, 1.25, 0, Some((730, 1040))),
            snap_one
        );

        // Rotated 90 deg: falls back to snapped dimensions.
        assert_eq!(
            resolved_stage_css_size(595.28, 841.89, 1.0, 1.0, 1.25, 90, Some((743, 1052))),
            snap_one
        );
    }
}

#[cfg(test)]
mod bookmark_and_redact_ui_tests {
    use super::{
        BookmarkItem, bookmark_indent, bookmark_move_down, bookmark_move_up, bookmark_outdent,
        bookmark_remove, normalize_bookmark_depths, parse_custom_redact_terms,
    };

    fn bm(title: &str, page: u32, depth: u32) -> BookmarkItem {
        BookmarkItem {
            title: title.to_string(),
            page_number: Some(page),
            depth,
        }
    }

    #[test]
    fn bookmark_depth_normalization_clamps_invalid_jumps() {
        let mut items = vec![bm("A", 1, 2), bm("B", 2, 4), bm("C", 3, 2)];
        normalize_bookmark_depths(&mut items);
        assert_eq!(items[0].depth, 0);
        assert_eq!(items[1].depth, 1);
        assert_eq!(items[2].depth, 2);
    }

    #[test]
    fn bookmark_indent_outdent_move_and_remove_preserve_valid_hierarchy() {
        let mut items = vec![bm("Ch1", 1, 0), bm("Sec1", 2, 0), bm("Sub1", 3, 0)];
        bookmark_indent(&mut items, 0);
        assert_eq!(items[0].depth, 0);
        bookmark_indent(&mut items, 1);
        assert_eq!(items[1].depth, 1);
        bookmark_indent(&mut items, 1);
        assert_eq!(items[1].depth, 1);
        bookmark_indent(&mut items, 2);
        assert_eq!(items[2].depth, 1);
        bookmark_indent(&mut items, 2);
        assert_eq!(items[2].depth, 2);

        bookmark_move_up(&mut items, 1);
        assert_eq!(items[0].title, "Sec1");
        assert_eq!(items[0].depth, 0);
        assert_eq!(items[2].depth, 1);

        bookmark_move_down(&mut items, 0);
        assert_eq!(items[0].title, "Ch1");
        assert_eq!(items[0].depth, 0);

        bookmark_outdent(&mut items, 1);
        assert_eq!(items[1].depth, 0);
        assert_eq!(items[2].depth, 1);

        bookmark_remove(&mut items, 0);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].depth, 0);
        assert_eq!(items[1].depth, 1);
    }

    #[test]
    fn parse_custom_redact_terms_trims_splits_and_dedupes() {
        let parsed = parse_custom_redact_terms(" Acme Corp,  \nsecret-1\r\nAcme Corp,  secret-2  ");
        assert_eq!(parsed, vec!["Acme Corp", "secret-1", "secret-2"]);
        assert!(parse_custom_redact_terms(" , \n ").is_empty());
    }

    #[test]
    fn custom_hex_and_comment_icon_style_normalize_safely() {
        assert_eq!(super::normalize_custom_hex_color(" #FF00AA "), "#ff00aa");
        assert_eq!(super::normalize_custom_hex_color("bad"), "#a855f7");
        assert_eq!(super::normalize_custom_hex_color("#12345z"), "#a855f7");
        assert_eq!(super::normalize_comment_icon_style("PIN"), "pin");
        assert_eq!(super::normalize_comment_icon_style("star"), "star");
        assert_eq!(super::normalize_comment_icon_style("unknown"), "badge");
    }
}

#[cfg(test)]
mod freehand_draw_tests {
    use super::*;

    #[test]
    fn pen_draws_and_fingers_scroll_once_a_pen_was_used() {
        let classify = |kind, used, active| classify_draw_pointer(kind, 0, 1, false, used, active);
        assert_eq!(classify("pen", false, false), DrawPointer::Draw);
        assert_eq!(classify("pen", true, true), DrawPointer::Draw);
        assert_eq!(classify("touch", false, false), DrawPointer::Draw);
        assert_eq!(classify("touch", true, false), DrawPointer::Pan);
        assert_eq!(classify("touch", true, true), DrawPointer::Ignore);
    }

    #[test]
    fn only_the_left_mouse_button_draws() {
        let classify =
            |button, buttons| classify_draw_pointer("mouse", button, buttons, false, true, true);
        assert_eq!(classify(0, 1), DrawPointer::Draw);
        assert_eq!(classify(2, 2), DrawPointer::Ignore);
    }

    #[test]
    fn a_pen_erases_with_its_other_end_and_its_side_button() {
        let classify =
            |button, buttons| classify_draw_pointer("pen", button, buttons, false, true, true);
        assert_eq!(classify(5, 32), DrawPointer::Erase);
        assert_eq!(classify(2, 2), DrawPointer::Erase);
        // Side button pressed first, tip down afterwards.
        assert_eq!(classify(0, 3), DrawPointer::Erase);
    }

    #[test]
    fn the_selected_eraser_applies_to_every_drawing_device() {
        let classify = |kind, used| classify_draw_pointer(kind, 0, 1, true, used, false);
        assert_eq!(classify("pen", true), DrawPointer::Erase);
        assert_eq!(classify("mouse", true), DrawPointer::Erase);
        assert_eq!(classify("touch", false), DrawPointer::Erase);
        assert_eq!(classify("touch", true), DrawPointer::Pan);
    }

    #[test]
    fn a_finger_scrolls_by_its_way_and_keeps_its_speed() {
        let mut pan = FingerPan {
            pointer_id: 1,
            x: 100.0,
            y: 500.0,
            time: 0.0,
            vx: 0.0,
            vy: 0.0,
        };
        for i in 1..=20 {
            let (dx, dy) = pan.move_to(100.0, 500.0 - 8.0 * f64::from(i), 8.0 * f64::from(i));
            assert!(dx.abs() < 1e-9 && (dy - 8.0).abs() < 1e-9);
        }
        assert!((pan.vy - 1.0).abs() < 0.01);
    }
}

#[allow(clippy::too_many_arguments)]
fn build_designer_form_field(
    page_number: u32,
    name: &str,
    kind_str: &str,
    default_val: &str,
    options_csv: &str,
    x_pct: f32,
    y_pct: f32,
    w_pct: f32,
    h_pct: f32,
    multiline: bool,
    read_only: bool,
) -> Result<tauri_api::NewFormField, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Form field name cannot be empty.".to_string());
    }
    let kind = match kind_str.trim().to_ascii_lowercase().as_str() {
        "checkbox" => tauri_api::FormFieldKind::Checkbox,
        "radio" => tauri_api::FormFieldKind::Radio,
        "dropdown" => tauri_api::FormFieldKind::Dropdown,
        _ => tauri_api::FormFieldKind::Text,
    };
    let x = (x_pct / 100.0).clamp(0.0, 0.95);
    let y = (y_pct / 100.0).clamp(0.0, 0.95);
    let width = (w_pct / 100.0).clamp(0.02, 1.0 - x);
    let height = (h_pct / 100.0).clamp(0.02, 1.0 - y);
    let mut options = Vec::new();
    if matches!(
        kind,
        tauri_api::FormFieldKind::Dropdown | tauri_api::FormFieldKind::Radio
    ) {
        for raw in options_csv.split(',') {
            let opt = raw.trim();
            if !opt.is_empty() && !options.iter().any(|e| e == opt) {
                options.push(opt.to_string());
            }
        }
    }
    let default_trimmed = default_val.trim();
    Ok(tauri_api::NewFormField {
        page_number: page_number.max(1),
        name: trimmed.to_string(),
        kind,
        rect: NormalizedRect {
            x,
            y,
            width,
            height,
        },
        default_value: (!default_trimmed.is_empty()).then(|| default_trimmed.to_string()),
        options,
        multiline: kind == tauri_api::FormFieldKind::Text && multiline,
        read_only,
        font_size: None,
    })
}

#[cfg(test)]
mod form_designer_tests {
    use super::build_designer_form_field;
    use crate::tauri_api::FormFieldKind;

    #[test]
    fn builds_text_and_dropdown_fields_with_clamping_and_dedupe() {
        let txt = build_designer_form_field(
            2,
            " full_name ",
            "text",
            "Alice",
            "",
            90.0,
            92.0,
            40.0,
            20.0,
            true,
            false,
        )
        .unwrap();
        assert_eq!(txt.page_number, 2);
        assert_eq!(txt.name, "full_name");
        assert_eq!(txt.kind, FormFieldKind::Text);
        assert!(txt.multiline);
        assert_eq!(txt.default_value.as_deref(), Some("Alice"));
        assert!((txt.rect.x + txt.rect.width - 1.0).abs() < 1e-5);
        assert!((txt.rect.y + txt.rect.height - 1.0).abs() < 1e-5);

        let dd = build_designer_form_field(
            1,
            "role",
            "dropdown",
            "Admin",
            "Admin, User, Admin, , Guest",
            10.0,
            20.0,
            30.0,
            5.0,
            true,
            true,
        )
        .unwrap();
        assert_eq!(dd.kind, FormFieldKind::Dropdown);
        assert!(!dd.multiline);
        assert!(dd.read_only);
        assert_eq!(dd.options, vec!["Admin", "User", "Guest"]);

        assert!(
            build_designer_form_field(
                1, "   ", "text", "", "", 10.0, 10.0, 20.0, 5.0, false, false
            )
            .is_err()
        );
    }
}

#[derive(Debug, Clone, PartialEq)]
struct OcrSuspectBox {
    page: u32,
    text: String,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    confidence_pct: f32,
}

fn normalize_ocr_conf_pct(raw: f32) -> f32 {
    if !raw.is_finite() {
        return 0.0;
    }
    let scaled = if raw <= 1.0 { raw * 100.0 } else { raw };
    scaled.clamp(0.0, 100.0)
}

fn collect_ocr_suspects(
    pages: &[tauri_api::OcrPageResult],
    min_conf_pct: f32,
) -> (usize, Option<f32>, Vec<OcrSuspectBox>) {
    let threshold = if min_conf_pct.is_finite() {
        min_conf_pct.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let mut scored = 0usize;
    let mut sum = 0.0_f64;
    let mut suspects = Vec::new();
    for page in pages {
        for word in &page.words {
            let Some(raw) = word.confidence else {
                continue;
            };
            let pct = normalize_ocr_conf_pct(raw);
            scored += 1;
            sum += f64::from(pct);
            if pct < threshold {
                suspects.push(OcrSuspectBox {
                    page: page.page,
                    text: word.text.clone(),
                    x: word.x,
                    y: word.y,
                    width: word.width,
                    height: word.height,
                    confidence_pct: pct,
                });
            }
        }
    }
    suspects.sort_by(|a, b| {
        a.confidence_pct
            .total_cmp(&b.confidence_pct)
            .then_with(|| a.page.cmp(&b.page))
    });
    let avg = (scored > 0).then(|| (sum / scored as f64) as f32);
    (scored, avg, suspects)
}

#[cfg(test)]
mod ocr_suspect_ui_tests {
    use super::collect_ocr_suspects;
    use crate::tauri_api::{OcrPageResult, OcrWord};

    #[test]
    fn normalizes_ppocr_and_tesseract_confidence_and_sorts_lowest_first() {
        let pages = vec![OcrPageResult {
            page: 2,
            word_count: 3,
            text: "alpha beta gamma".to_string(),
            words: vec![
                OcrWord {
                    text: "alpha".to_string(),
                    x: 0.1,
                    y: 0.1,
                    width: 0.1,
                    height: 0.03,
                    confidence: Some(0.95),
                },
                OcrWord {
                    text: "beta".to_string(),
                    x: 0.2,
                    y: 0.1,
                    width: 0.1,
                    height: 0.03,
                    confidence: Some(62.0),
                },
                OcrWord {
                    text: "gamma".to_string(),
                    x: 0.3,
                    y: 0.1,
                    width: 0.1,
                    height: 0.03,
                    confidence: Some(0.45),
                },
                OcrWord {
                    text: "unscored".to_string(),
                    x: 0.4,
                    y: 0.1,
                    width: 0.1,
                    height: 0.03,
                    confidence: None,
                },
            ],
        }];
        let (scored, avg, suspects) = collect_ocr_suspects(&pages, 75.0);
        assert_eq!(scored, 3);
        assert!((avg.unwrap() - ((95.0 + 62.0 + 45.0) / 3.0)).abs() < 0.1);
        assert_eq!(suspects.len(), 2);
        assert_eq!(suspects[0].text, "gamma");
        assert_eq!(suspects[1].text, "beta");
    }
}

fn measure_units_per_pt(unit: &str) -> f64 {
    match unit {
        "pt" => 1.0,
        "in" => 1.0 / 72.0,
        "cm" => 2.54 / 72.0,
        "m" => 0.0254 / 72.0,
        "ft" => 1.0 / (72.0 * 12.0),
        _ => 25.4 / 72.0,
    }
}

fn parse_scale_factor(ratio: &str) -> f64 {
    ratio
        .split_once(':')
        .and_then(|(a, b)| {
            let num: f64 = a.trim().parse().ok()?;
            let den: f64 = b.trim().parse().ok()?;
            (num > 0.0 && den > 0.0).then_some(den / num)
        })
        .unwrap_or(1.0)
}

fn compute_live_measurement(
    page_w_pt: f32,
    page_h_pt: f32,
    kind: &str,
    points_pct: &[(f32, f32)],
    unit: &str,
    scale_ratio: &str,
    precision: u32,
) -> Option<(f64, String)> {
    let min_pts = if kind == "distance" { 2 } else { 3 };
    if points_pct.len() < min_pts {
        return None;
    }
    let pts: Vec<(f64, f64)> = points_pct
        .iter()
        .map(|(x, y)| {
            (
                f64::from(*x / 100.0) * f64::from(page_w_pt),
                f64::from(*y / 100.0) * f64::from(page_h_pt),
            )
        })
        .collect();
    let scale = measure_units_per_pt(unit) * parse_scale_factor(scale_ratio);
    let prec = precision.min(4) as usize;
    let seg = |a: (f64, f64), b: (f64, f64)| (b.0 - a.0).hypot(b.1 - a.1);
    match kind {
        "perimeter" => {
            let mut sum: f64 = pts.windows(2).map(|w| seg(w[0], w[1])).sum();
            sum += seg(pts[pts.len() - 1], pts[0]);
            let val = sum * scale;
            Some((val, format!("{val:.prec$} {unit}")))
        }
        "area" => {
            let mut twice = 0.0;
            for i in 0..pts.len() {
                let a = pts[i];
                let b = pts[(i + 1) % pts.len()];
                twice += a.0 * b.1 - b.0 * a.1;
            }
            let val = twice.abs() * 0.5 * scale * scale;
            Some((val, format!("{val:.prec$} {unit}^2")))
        }
        _ => {
            let val = seg(pts[0], pts[1]) * scale;
            Some((val, format!("{val:.prec$} {unit}")))
        }
    }
}

#[cfg(test)]
mod measure_ui_tests {
    use super::compute_live_measurement;

    #[test]
    fn computes_distance_perimeter_area_and_scale() {
        let (_, d) = compute_live_measurement(
            72.0,
            72.0,
            "distance",
            &[(0.0, 0.0), (100.0, 0.0)],
            "in",
            "1:1",
            2,
        )
        .unwrap();
        assert_eq!(d, "1.00 in");

        let (v, s) = compute_live_measurement(
            72.0,
            72.0,
            "distance",
            &[(0.0, 0.0), (100.0, 0.0)],
            "in",
            "1:50",
            1,
        )
        .unwrap();
        assert!((v - 50.0).abs() < 1e-6);
        assert_eq!(s, "50.0 in");

        let (area, a_s) = compute_live_measurement(
            72.0,
            72.0,
            "area",
            &[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)],
            "in",
            "1:1",
            2,
        )
        .unwrap();
        assert!((area - 1.0).abs() < 1e-6);
        assert_eq!(a_s, "1.00 in^2");
    }
}
