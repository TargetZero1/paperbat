use crate::components::all_tools_view::AllToolsView;
use crate::components::document_studio::DocumentStudio;
use crate::components::home_view::HomeView;
use crate::components::page_drag::{DragAxis, PageDrag, apply_slot_move};
use crate::components::pdf_spaces_view::PdfSpacesView;
use crate::components::settings_modal::SettingsModal;
use crate::i18n::{CUSTOM_CODE, I18n};
use crate::icons::*;
use crate::ink::{self, InkSession};
use crate::tauri_api::{
    self, DesktopSettings, format_bytes, listen_tauri_event, now_hhmm, set_document_theme,
    storage_get, storage_remove, storage_set,
};
use crate::tool_registry::{
    ALL_TOOLS_CATEGORIES, HomePrefs, default_pinned_vec, load_home_prefs, load_pinned_tools,
    save_home_prefs, save_pinned_tools, tool_count,
};
use crate::types::{
    AppliedEdit, AppliedSignature, OpenTab, RecentFileEntry, SavedSessionTab, StatusKind, StatusMsg,
};
use leptos::prelude::*;
use std::collections::HashMap;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

const RECENT_STORAGE_KEY: &str = "paperbat.recent.v1";
const THEME_STORAGE_KEY: &str = "paperbat.theme.v1";
const AUTO_UPDATE_KEY: &str = "paperbat.autocheck_updates.v1";

fn load_auto_update() -> bool {
    !matches!(storage_get(AUTO_UPDATE_KEY).as_deref(), Some("false"))
}

fn extract_release_highlights(notes: &str, max_lines: usize) -> Vec<String> {
    let mut out = Vec::new();
    for raw in notes.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("---")
            || trimmed.starts_with("***")
            || trimmed.starts_with("```")
        {
            continue;
        }
        let cleaned = if let Some(rest) = trimmed.strip_prefix("- ") {
            rest
        } else if let Some(rest) = trimmed.strip_prefix("* ") {
            rest
        } else if let Some(rest) = trimmed.strip_prefix("• ") {
            rest
        } else if trimmed.starts_with('#') {
            continue;
        } else {
            trimmed
        };
        let normalized = cleaned
            .replace("**", "")
            .replace('`', "")
            .trim()
            .to_string();
        if normalized.len() < 4 {
            continue;
        }
        let capped = if normalized.chars().count() > 110 {
            let cut = normalized
                .char_indices()
                .nth(107)
                .map(|(i, _)| i)
                .unwrap_or(normalized.len());
            format!("{}...", normalized[..cut].trim_end())
        } else {
            normalized
        };
        out.push(capped);
        if out.len() >= max_lines {
            break;
        }
    }
    out
}
pub(crate) fn normalize_path_key(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':' {
        trimmed.replace('/', "\\").to_ascii_lowercase()
    } else {
        trimmed.to_string()
    }
}

/// Sentinel status text meaning "no transient message": the status bar
/// then derives what it shows from the currently active document (or
/// "Ready" when no document is active) instead of keeping the last
/// event's message on screen after its context is gone.
const STATUS_READY: &str = "__READY__";

/// How long a transient status message stays before the bar falls back
/// to the current-document view. In-progress (Idle) messages such as
/// "Opening PDF…" have no expiry; the operation that set them replaces
/// them when it finishes.
fn transient_status_ttl_ms(kind: &StatusKind) -> Option<i32> {
    match kind {
        StatusKind::Ok => Some(5_000),
        StatusKind::Err => Some(12_000),
        StatusKind::Idle => None,
    }
}

/// The document the status bar should describe right now: the active
/// tab when it is a document, otherwise None (home / tools / spaces,
/// or no document open at all).
fn current_doc_status<'a>(tabs: &'a [OpenTab], active_tab_id: &str) -> Option<(&'a str, u32, u64)> {
    tabs.iter().find(|t| t.id == active_tab_id).map(|t| {
        (
            t.meta.file_name.as_str(),
            t.meta.page_count,
            t.meta.file_size_bytes,
        )
    })
}

/// True when a transient message names a document that just closed, so
/// it must not outlive that document even if another tab stays active.
fn status_mentions_closed_doc(text: &str, file_name: &str, paths: &[&str]) -> bool {
    (!file_name.is_empty() && text.contains(file_name))
        || paths.iter().any(|p| !p.is_empty() && text.contains(p))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveView {
    Home,
    AllTools,
    Spaces,
    Doc,
}

const SESSION_STORAGE_KEY: &str = "paperbat.session.v1";

fn load_recents() -> Vec<RecentFileEntry> {
    storage_get(RECENT_STORAGE_KEY)
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn system_prefers_dark() -> bool {
    let Some(win) = web_sys::window() else {
        return true;
    };
    let Ok(match_media) = js_sys::Reflect::get(&win, &JsValue::from_str("matchMedia")) else {
        return true;
    };
    let Ok(func) = match_media.dyn_into::<js_sys::Function>() else {
        return true;
    };
    let Ok(mql) = func.call1(&win, &JsValue::from_str("(prefers-color-scheme: dark)")) else {
        return true;
    };
    js_sys::Reflect::get(&mql, &JsValue::from_str("matches"))
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

fn resolve_effective_theme(mode: &str) -> &'static str {
    match mode {
        "light" => "light",
        "dark" => "dark",
        _ => {
            if system_prefers_dark() {
                "dark"
            } else {
                "light"
            }
        }
    }
}

fn load_theme() -> String {
    match storage_get(THEME_STORAGE_KEY).as_deref() {
        Some("light") => "light".to_string(),
        Some("dark") => "dark".to_string(),
        Some("system") => "system".to_string(),
        _ => "system".to_string(),
    }
}

fn load_saved_session() -> Vec<SavedSessionTab> {
    storage_get(SESSION_STORAGE_KEY)
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_session_tabs(tabs: &[OpenTab]) {
    if tabs.is_empty() {
        storage_remove(SESSION_STORAGE_KEY);
        return;
    }
    let snapshot: Vec<SavedSessionTab> = tabs
        .iter()
        .map(|t| SavedSessionTab {
            original_path: t.original_path.clone(),
            working_path: t.meta.file_path.clone(),
            file_name: t.meta.file_name.clone(),
            dirty: t.dirty,
            custom_title: t.custom_title.clone(),
        })
        .collect();
    if let Ok(json) = serde_json::to_string(&snapshot) {
        storage_set(SESSION_STORAGE_KEY, &json);
    }
}

/// What a typed tab name means: blank, or the file's own name, goes back to following the file.
fn custom_tab_title(typed: &str, file_name: &str) -> Option<String> {
    let typed = typed.trim();
    (!typed.is_empty() && typed != file_name).then(|| typed.to_string())
}

fn is_session_temp_path(path: &str) -> bool {
    path.contains("paperbat-session-")
}

fn tab_has_unsaved(tab: &OpenTab) -> bool {
    tab.dirty || is_session_temp_path(&tab.original_path) || tab.pending_page_transforms.is_some()
}

fn tab_is_dirty_for_path(tab: &OpenTab, path: &str) -> bool {
    if is_session_temp_path(&tab.original_path) {
        return true;
    }
    match &tab.last_saved_path {
        Some(saved) => saved != path,
        None => path != tab.original_path,
    }
}

fn rewrite_path_in_stacks(
    undo: &mut [String],
    redo: &mut [String],
    old_path: &str,
    backup_path: &str,
) {
    let old_key = normalize_path_key(old_path);
    for p in undo.iter_mut().chain(redo.iter_mut()) {
        if normalize_path_key(p) == old_key {
            *p = backup_path.to_string();
        }
    }
}

fn path_file_name(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("document.pdf")
        .to_string()
}

enum SaveOutcome {
    Saved { name: String },
    Canceled,
}

async fn save_tab_to_disk(
    tab_id: &str,
    tabs: ReadSignal<Vec<OpenTab>>,
    set_tabs: WriteSignal<Vec<OpenTab>>,
) -> Result<SaveOutcome, String> {
    let snapshot = tabs.with_untracked(|list| {
        list.iter().find(|t| t.id == tab_id).map(|t| {
            (
                t.meta.file_path.clone(),
                t.original_path.clone(),
                t.meta.file_name.clone(),
                t.pending_page_transforms.clone(),
            )
        })
    });
    let Some((mut working, orig, name, pending_transforms)) = snapshot else {
        return Ok(SaveOutcome::Canceled);
    };

    // Apply any pending Organize/thumbnail page changes before writing to disk (#138).
    if let Some(transforms) = pending_transforms {
        let org_out = tauri_api::create_temp_output("organized").await?;
        tauri_api::save_organized(&working, &transforms, &org_out).await?;
        let new_meta = tauri_api::inspect_pdf(&org_out).await?;
        let prev_working = working.clone();
        working = org_out;
        set_tabs.update(|list| {
            if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                t.undo_stack.push(prev_working);
                t.redo_stack.clear();
                t.meta = new_meta;
                t.pending_page_transforms = None;
                t.dirty = true;
            }
        });
    }

    // Never silently save into the ephemeral session temp folder (#137).
    let dest = if is_session_temp_path(&orig) {
        let suggested = if name.to_ascii_lowercase().ends_with(".pdf") {
            name.clone()
        } else {
            format!("{name}.pdf")
        };
        match tauri_api::pick_save_pdf(&suggested).await {
            Some(chosen) => chosen,
            None => return Ok(SaveOutcome::Canceled),
        }
    } else {
        orig
    };

    // Snapshot the pre-save file if undo/redo still points at it (#143).
    // Re-read the stacks after pending page transforms so any newly pushed
    // working path is covered too.
    if !is_session_temp_path(&dest) {
        let dest_key = normalize_path_key(&dest);
        let needs_backup = tabs.with_untracked(|list| {
            list.iter().find(|t| t.id == tab_id).is_some_and(|t| {
                t.undo_stack
                    .iter()
                    .chain(t.redo_stack.iter())
                    .any(|p| normalize_path_key(p) == dest_key)
            })
        });
        if needs_backup {
            let backup = tauri_api::create_temp_output("undo_orig").await?;
            tauri_api::copy_file(&dest, &backup).await?;
            set_tabs.update(|list| {
                if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                    rewrite_path_in_stacks(&mut t.undo_stack, &mut t.redo_stack, &dest, &backup);
                }
            });
        }
    }

    tauri_api::copy_file(&working, &dest).await?;
    let dest_name = path_file_name(&dest);
    set_tabs.update(|list| {
        if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
            t.original_path = dest.clone();
            t.meta.file_name = dest_name.clone();
            t.last_saved_path = Some(working);
            t.dirty = false;
        }
    });
    Ok(SaveOutcome::Saved { name: dest_name })
}

/// Add a newly opened tab. One that belongs to the session being restored gets its saved
/// name and position back; the documents of a session finish loading in any order.
fn insert_tab(list: &mut Vec<OpenTab>, mut tab: OpenTab, session: &[SavedSessionTab]) {
    let saved_index = |t: &OpenTab| {
        let key = normalize_path_key(&t.meta.file_path);
        session
            .iter()
            .position(|s| normalize_path_key(&s.working_path) == key)
    };
    let mut at = list.len();
    if let Some(index) = saved_index(&tab) {
        tab.custom_title = session[index].custom_title.clone();
        if !session[index].original_path.is_empty()
            && !is_session_temp_path(&session[index].original_path)
        {
            tab.original_path = session[index].original_path.clone();
            tab.dirty = session[index].dirty;
        }
        if let Some(later) = list
            .iter()
            .position(|t| saved_index(t).is_some_and(|i| i > index))
        {
            at = later;
        }
    }
    list.insert(at, tab);
}

/// An update closes the app and clears its temporary files, so a document with unsaved
/// edits, or one that only exists as a temporary file, has to be saved first.
fn blocks_update(tab: &OpenTab) -> bool {
    tab_has_unsaved(tab)
}

/// Status line after an applied edit, with a warning when it breaks a digital signature.
async fn edit_status(i18n: I18n, path: &str, label: &str) -> StatusMsg {
    let breaks_signature = tauri_api::inspect_signatures(path).await.is_ok_and(|list| {
        list.iter()
            .any(|s| s.signed && s.integrity_status == "modified_after_signing")
    });
    if breaks_signature {
        StatusMsg {
            kind: StatusKind::Err,
            text: i18n.tf(
                "status.signature_broken",
                "{label} - this change invalidates the digital signature in this file. Ctrl+Z to undo.",
                &[("label", label)],
            ),
        }
    } else {
        StatusMsg {
            kind: StatusKind::Ok,
            text: i18n.tf(
                "status.edit_hint",
                "{label} - Ctrl+Z to Undo · Ctrl+S to Save",
                &[("label", label)],
            ),
        }
    }
}

/// Tools read the working file when their button is clicked, and their result is dropped if that
/// file has changed since. So a click on a button outside the page first writes the waiting ink
/// and goes through afterwards.
fn hold_clicks_while_ink_waits<F>(ink: InkSession, flush_ink: impl Fn() -> F + 'static)
where
    F: Future<Output = bool> + 'static,
{
    let holding = StoredValue::new(false);
    let replaying = StoredValue::new(false);
    let button_of = |el: web_sys::Element| {
        el.closest("button")
            .ok()
            .flatten()
            .and_then(|b| b.dyn_into::<web_sys::HtmlElement>().ok())
    };
    let on_click = wasm_bindgen::closure::Closure::<dyn Fn(web_sys::MouseEvent)>::new(
        move |ev: web_sys::MouseEvent| {
            if replaying.get_value() || !ink.is_unsaved_untracked() || ink.is_edit_running() {
                return;
            }
            let Some(button) = ev
                .target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                .and_then(button_of)
                .filter(|b| matches!(b.closest(".viewer-scroll, [data-keeps-ink]"), Ok(None)))
            else {
                return;
            };
            ev.stop_immediate_propagation();
            ev.prevent_default();
            if holding.get_value() {
                return;
            }
            holding.set_value(true);
            let (x, y) = (ev.client_x() as f32, ev.client_y() as f32);
            let written = flush_ink();
            wasm_bindgen_futures::spawn_local(async move {
                written.await;
                holding.set_value(false);
                // A list that was rendered again has a new button in the same place.
                let button = if button.is_connected() {
                    Some(button)
                } else {
                    web_sys::window()
                        .and_then(|w| w.document())
                        .and_then(|d| d.element_from_point(x, y))
                        .and_then(button_of)
                };
                if let Some(button) = button {
                    replaying.set_value(true);
                    button.click();
                    replaying.set_value(false);
                }
            });
        },
    );
    if let Some(win) = web_sys::window() {
        let _ = win.add_event_listener_with_callback_and_bool(
            "click",
            on_click.as_ref().unchecked_ref(),
            true,
        );
    }
    // The app lives as long as its window.
    on_click.forget();
}

/// Send Cmd+`key` to whatever has the focus, as if it had been typed.
fn replay_shortcut(key: &str, shift: bool) {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let init = web_sys::KeyboardEventInit::new();
    init.set_key(key);
    init.set_meta_key(true);
    init.set_shift_key(shift);
    init.set_bubbles(true);
    init.set_cancelable(true);
    let Ok(event) = web_sys::KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &init)
    else {
        return;
    };
    let target = doc
        .active_element()
        .or_else(|| doc.body().map(|b| b.into()));
    let unhandled = target.is_some_and(|t| t.dispatch_event(&event) == Ok(true));
    // Text fields undo their own typing, which a scripted key press does not trigger.
    if unhandled
        && key == "z"
        && let Some(html) = doc.dyn_ref::<web_sys::HtmlDocument>()
    {
        let _ = html.exec_command(if shift { "redo" } else { "undo" });
    }
}

struct PaletteItem {
    id: &'static str,
    title_key: &'static str,
    title: &'static str,
    sub_key: &'static str,
    subtitle: &'static str,
    badge_key: &'static str,
    badge: &'static str,
}

/// App-level commands in the Ctrl+K palette. Every tool from the tool registry
/// is added on top of these (see `palette_entries`), so the palette always
/// covers the full tool set without a second hand-maintained list.
const PALETTE_COMMANDS: &[PaletteItem] = &[
    PaletteItem {
        id: "open",
        title_key: "palette.open.title",
        title: "Open PDF File...",
        sub_key: "palette.open.sub",
        subtitle: "Browse local disk (Ctrl+O)",
        badge_key: "palette.badge.file",
        badge: "File",
    },
    PaletteItem {
        id: "sample",
        title_key: "palette.sample.title",
        title: "New Sample PDF",
        sub_key: "palette.sample.sub",
        subtitle: "Generate a clean multi-page test document",
        badge_key: "palette.badge.create",
        badge: "Create",
    },
    PaletteItem {
        id: "all_tools",
        title_key: "palette.all_tools.title",
        title: "All Tools Directory ({count} Tools)",
        sub_key: "palette.all_tools.sub",
        subtitle: "Browse all {count} PDF tools",
        badge_key: "palette.badge.view",
        badge: "View",
    },
    PaletteItem {
        id: "home",
        title_key: "palette.home.title",
        title: "Go to Home Dashboard",
        sub_key: "palette.home.sub",
        subtitle: "Recent files, templates & quick actions",
        badge_key: "palette.badge.view",
        badge: "View",
    },
    PaletteItem {
        id: "load_lang",
        title_key: "palette.load_lang.title",
        title: "Load Language File (.json)...",
        sub_key: "palette.load_lang.sub",
        subtitle: "Import a custom translation pack offline",
        badge_key: "palette.badge.ui",
        badge: "UI",
    },
    PaletteItem {
        id: "theme",
        title_key: "palette.theme.title",
        title: "Toggle Dark / Light Theme",
        sub_key: "palette.theme.sub",
        subtitle: "Switch between Dark Studio & Light Paper",
        badge_key: "palette.badge.ui",
        badge: "UI",
    },
    PaletteItem {
        id: "shortcuts",
        title_key: "palette.shortcuts.title",
        title: "Keyboard Shortcuts Cheat Sheet",
        sub_key: "palette.shortcuts.sub",
        subtitle: "View all keyboard shortcuts (?)",
        badge_key: "palette.badge.help",
        badge: "Help",
    },
    PaletteItem {
        id: "check_updates",
        title_key: "palette.updates.title",
        title: "Check for Updates (GitHub Releases)",
        sub_key: "palette.updates.sub",
        subtitle: "Verify latest release checksum and install",
        badge_key: "palette.badge.help",
        badge: "Help",
    },
    PaletteItem {
        id: "default_app",
        title_key: "palette.default_app.title",
        title: "Set Paperbat as Default PDF App",
        sub_key: "palette.default_app.sub",
        subtitle: "Register Paperbat to open local and downloaded PDFs",
        badge_key: "palette.badge.ui",
        badge: "UI",
    },
    PaletteItem {
        id: "settings",
        title_key: "palette.settings.title",
        title: "Open Settings (Ctrl+,)",
        sub_key: "palette.settings.sub",
        subtitle: "System tray, theme, Home screen, viewer, and privacy",
        badge_key: "palette.badge.ui",
        badge: "UI",
    },
];

/// One rendered palette row: an app command or a registry tool, already
/// translated, with a lowercase haystack for filtering.
#[derive(Clone)]
struct PaletteEntry {
    id: &'static str,
    title: String,
    subtitle: String,
    badge: String,
    search: String,
}

fn palette_entries(i18n: I18n) -> Vec<PaletteEntry> {
    let count = tool_count().to_string();
    let command_entry = |item: &PaletteItem| {
        // Locales may carry a literal count instead of the {count} placeholder;
        // tf leaves those untouched.
        let title = i18n.tf(item.title_key, item.title, &[("count", &count)]);
        let subtitle = i18n.tf(item.sub_key, item.subtitle, &[("count", &count)]);
        let badge = i18n.t(item.badge_key, item.badge);
        let search = format!(
            "{title} {subtitle} {badge} {} {}",
            item.title, item.subtitle
        )
        .to_ascii_lowercase();
        PaletteEntry {
            id: item.id,
            title,
            subtitle,
            badge,
            search,
        }
    };
    let tool_entries = ALL_TOOLS_CATEGORIES.iter().flat_map(|cat| {
        let badge = i18n.t(&format!("tools.cat.{}", cat.id), cat.title);
        cat.tools.iter().map(move |tool| {
            let title = i18n.t(&format!("tools.{}.label", tool.id), tool.label);
            let subtitle = i18n.t(&format!("tools.{}.desc", tool.id), tool.description);
            let search = format!(
                "{title} {subtitle} {badge} {} {} {}",
                tool.label,
                tool.description,
                tool.keywords.join(" ")
            )
            .to_ascii_lowercase();
            PaletteEntry {
                id: tool.id,
                title,
                subtitle,
                badge: badge.clone(),
                search,
            }
        })
    });
    // File/home commands first, then every tool, then the remaining commands.
    PALETTE_COMMANDS[..4]
        .iter()
        .map(command_entry)
        .chain(tool_entries)
        .chain(PALETTE_COMMANDS[4..].iter().map(command_entry))
        .collect()
}

/// Move the palette highlight by `delta`, wrapping around both ends.
/// An empty list keeps the highlight at 0.
fn palette_move(current: usize, len: usize, delta: i32) -> usize {
    if len == 0 {
        return 0;
    }
    let len = len as i32;
    (current as i32 + delta).rem_euclid(len) as usize
}

/// Keep the highlight inside a list that may have shrunk under it.
fn palette_clamp(current: usize, len: usize) -> usize {
    current.min(len.saturating_sub(1))
}

/// Scroll the highlighted palette row into the visible part of the list.
fn scroll_palette_item(list_ref: NodeRef<leptos::html::Div>, index: usize) {
    let (Some(list), Some(item)) = (
        list_ref.get_untracked(),
        web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id(&format!("palette-item-{index}"))),
    ) else {
        return;
    };
    let list_rect = list.get_bounding_client_rect();
    let item_rect = item.get_bounding_client_rect();
    if item_rect.top() < list_rect.top() {
        list.set_scroll_top(list.scroll_top() - (list_rect.top() - item_rect.top()) as i32);
    } else if item_rect.bottom() > list_rect.bottom() {
        list.set_scroll_top(list.scroll_top() + (item_rect.bottom() - list_rect.bottom()) as i32);
    }
}

fn copy_str_clipboard(text: &str) {
    if let Some(win) = web_sys::window() {
        let nav = win.navigator();
        if let Ok(clip) = js_sys::Reflect::get(&nav, &JsValue::from_str("clipboard"))
            && !clip.is_undefined()
            && !clip.is_null()
            && let Ok(write_fn) = js_sys::Reflect::get(&clip, &JsValue::from_str("writeText"))
            && let Ok(func) = write_fn.dyn_into::<js_sys::Function>()
        {
            let _ = func.call1(&clip, &JsValue::from_str(text));
        }
    }
}

#[component]
pub fn App() -> impl IntoView {
    let i18n = I18n::new();
    provide_context(i18n);
    let locale_input_ref = NodeRef::<leptos::html::Input>::new();
    let (tabs, set_tabs) = signal::<Vec<OpenTab>>(Vec::new());
    let ink = InkSession::new();
    let (active_tab_id, set_active_tab_id) = signal::<String>("home".to_string());
    let (recent_files, set_recent_files) = signal::<Vec<RecentFileEntry>>(load_recents());
    let (theme, set_theme) = signal::<String>(load_theme());
    let (desktop_settings, set_desktop_settings) = signal(DesktopSettings::default());
    let (home_prefs, set_home_prefs) = signal(load_home_prefs());
    let (pinned_tools, set_pinned_tools) = signal(load_pinned_tools());
    let (settings_open, set_settings_open) = signal(false);
    let (quit_confirm_open, set_quit_confirm_open) = signal(false);
    let (menu_open, set_menu_open) = signal(false);
    let (shortcuts_open, set_shortcuts_open) = signal(false);
    let (palette_open, set_palette_open) = signal(false);
    let (palette_query, set_palette_query) = signal(String::new());
    let (palette_index, set_palette_index) = signal(0usize);
    let palette_list_ref = NodeRef::<leptos::html::Div>::new();
    let palette_filtered: Signal<Vec<PaletteEntry>> = Signal::derive(move || {
        let q = palette_query.get().trim().to_ascii_lowercase();
        palette_entries(i18n)
            .into_iter()
            .filter(|entry| q.is_empty() || entry.search.contains(&q))
            .collect()
    });
    let (drag_hover, set_drag_hover) = signal(false);
    let (pending_close_tab, set_pending_close_tab) = signal::<Option<String>>(None);
    let (pending_unlock, set_pending_unlock) = signal::<Option<(String, Option<String>)>>(None);
    let (unlock_password, set_unlock_password) = signal(String::new());
    let (unlock_error, set_unlock_error) = signal::<Option<String>>(None);
    let (unlock_busy, set_unlock_busy) = signal(false);
    let (update_modal_open, set_update_modal_open) = signal(false);
    let (auto_check_updates, set_auto_check_updates) = signal(load_auto_update());
    let (update_toast_dismissed, set_update_toast_dismissed) = signal(false);
    let update_checked_once = StoredValue::new(false);
    let (update_checking, set_update_checking) = signal(false);
    let (update_installing, set_update_installing) = signal(false);
    let (update_info, set_update_info) = signal::<Option<tauri_api::UpdateInfo>>(None);
    let (update_error, set_update_error) = signal::<Option<String>>(None);
    let (update_progress, set_update_progress) = signal::<Option<tauri_api::UpdateProgress>>(None);
    let (update_available_badge, set_update_available_badge) = signal::<Option<String>>(None);
    let (recent_thumbs, set_recent_thumbs) = signal::<HashMap<String, String>>(HashMap::new());
    let (is_default_pdf_app, set_is_default_pdf_app) = signal(false);
    let (browser_guide_open, set_browser_guide_open) = signal(false);
    let (recoverable_session, set_recoverable_session) =
        signal::<Vec<SavedSessionTab>>(load_saved_session());
    let (status, set_status) = signal(StatusMsg {
        kind: StatusKind::Idle,
        text: STATUS_READY.to_string(),
    });

    let set_status_msg = Callback::new(move |(kind, text): (StatusKind, String)| {
        set_status.set(StatusMsg { kind, text });
    });

    // Transient status messages expire back to the current-document
    // view; a newer message supersedes the pending expiry.
    let status_seq = StoredValue::new(0u64);
    Effect::new(move |_| {
        let msg = status.get();
        let seq = status_seq.get_value().wrapping_add(1);
        status_seq.set_value(seq);
        if msg.text == STATUS_READY {
            return;
        }
        let Some(ttl) = transient_status_ttl_ms(&msg.kind) else {
            return;
        };
        if let Some(win) = web_sys::window() {
            let cb = wasm_bindgen::closure::Closure::once_into_js(move || {
                if status_seq.get_value() == seq {
                    set_status.try_set(StatusMsg {
                        kind: StatusKind::Idle,
                        text: STATUS_READY.to_string(),
                    });
                }
            });
            let _ = win.set_timeout_with_callback_and_timeout_and_arguments_0(
                cb.as_ref().unchecked_ref(),
                ttl,
            );
        }
    });

    // Switching context (another tab, home, tools) ends the previous
    // context's transient message immediately; the bar then describes
    // whatever is active now.
    let last_active_tab = StoredValue::new(None::<String>);
    Effect::new(move |_| {
        let current = active_tab_id.get();
        let previous = last_active_tab.get_value();
        last_active_tab.set_value(Some(current.clone()));
        if previous.as_deref().is_some_and(|p| p != current) {
            set_status.try_set(StatusMsg {
                kind: StatusKind::Idle,
                text: STATUS_READY.to_string(),
            });
        }
    });

    // Apply theme mode (dark / light / system) to <html data-theme="...">
    Effect::new(move |_| {
        let mode = theme.get();
        let eff = resolve_effective_theme(&mode);
        set_document_theme(eff);
        storage_set(THEME_STORAGE_KEY, &mode);
    });

    // Sync unsaved state to native shell so window close warns instead of losing edits.
    Effect::new(move |_| {
        let dirty = tabs.with(|list| list.iter().any(tab_has_unsaved)) || ink.is_unsaved();
        wasm_bindgen_futures::spawn_local(async move {
            tauri_api::set_unsaved_state(dirty).await;
        });
    });

    // Persist Home preferences and pinned tools
    Effect::new(move |_| {
        save_home_prefs(&home_prefs.get());
    });
    Effect::new(move |_| {
        save_pinned_tools(&pinned_tools.get());
    });

    // Persist recents
    Effect::new(move |_| {
        let list = recent_files.get();
        let cap = home_prefs.get().max_recent_files.clamp(5, 100);
        let trimmed: Vec<_> = list.into_iter().take(cap).collect();
        if let Ok(json) = serde_json::to_string(&trimmed) {
            storage_set(RECENT_STORAGE_KEY, &json);
        }
    });

    let tab_drag = PageDrag::new("tab", DragAxis::Row, ".doc-tabs");
    // Id of the tab being renamed and the name it had when that started.
    let (renaming_tab, set_renaming_tab) = signal(None::<(String, String)>);
    let rename_input_ref = NodeRef::<leptos::html::Input>::new();
    Effect::new(move |_| {
        if let Some(input) = rename_input_ref.get() {
            let title = renaming_tab.with_untracked(|r| r.as_ref().map(|(_, title)| title.clone()));
            input.set_value(&title.unwrap_or_default());
            let _ = input.focus();
            input.select();
        }
    });
    // Tabs of the session being restored, see `insert_tab`.
    let restoring_session = StoredValue::new(Vec::<SavedSessionTab>::new());

    // Autosave active session snapshot for crash recovery
    Effect::new(move |_| {
        let current = tabs.get();
        if !current.is_empty() {
            save_session_tabs(&current);
        }
    });

    // Open a PDF path in a new or existing tab (optionally overriding the tab's display name).
    let open_path_with_options =
        move |path: String, initial_tool: Option<String>, display_name: Option<String>| {
            let target_key = normalize_path_key(&path);
            let existing_id = tabs.with_untracked(|list| {
                list.iter()
                    .find(|t| {
                        normalize_path_key(&t.original_path) == target_key
                            || normalize_path_key(&t.meta.file_path) == target_key
                    })
                    .map(|t| t.id.clone())
            });
            if let Some(id) = existing_id {
                if let Some(tool) = initial_tool {
                    set_tabs.update(|list| {
                        if let Some(t) = list.iter_mut().find(|t| t.id == id) {
                            t.initial_tool = Some(tool);
                            t.initial_tool_seq = t.initial_tool_seq.wrapping_add(1);
                        }
                    });
                }
                set_active_tab_id.set(id);
                return;
            }
            let is_docx = path.to_ascii_lowercase().ends_with(".docx");
            set_status.set(StatusMsg {
                kind: StatusKind::Idle,
                text: if is_docx {
                    i18n.t("status.converting_docx", "Converting Word document…")
                } else {
                    i18n.t("status.opening_pdf", "Opening PDF…")
                },
            });
            wasm_bindgen_futures::spawn_local(async move {
                let effective_path = if is_docx {
                    match tauri_api::create_temp_output("word_doc").await {
                        Ok(tmp_pdf) => match tauri_api::docx_to_pdf(&path, &tmp_pdf, false).await {
                            Ok(_) => tmp_pdf,
                            Err(err) => {
                                set_status.set(StatusMsg {
                                    kind: StatusKind::Err,
                                    text: i18n.tf(
                                        "status.err_open_docx",
                                        "Could not open Word document: {err}",
                                        &[("err", &err)],
                                    ),
                                });
                                return;
                            }
                        },
                        Err(err) => {
                            set_status.set(StatusMsg {
                                kind: StatusKind::Err,
                                text: err,
                            });
                            return;
                        }
                    }
                } else {
                    path.clone()
                };

                match tauri_api::inspect_pdf(&effective_path).await {
                    Ok(mut meta) => {
                        if let Some(override_name) = display_name {
                            meta.file_name = override_name;
                        } else if is_docx {
                            let nice_name = std::path::Path::new(&path)
                                .file_name()
                                .map(|s| s.to_string_lossy().to_string())
                                .unwrap_or_else(|| meta.file_name.clone());
                            meta.file_name = nice_name;
                        }
                        let tab_id = format!(
                            "tab-{}-{}",
                            js_sys::Date::now() as u64,
                            (js_sys::Math::random() * 10000.0) as u32
                        );
                        let entry = RecentFileEntry {
                            path: path.clone(),
                            name: meta.file_name.clone(),
                            pages: meta.page_count,
                            size_bytes: meta.file_size_bytes,
                            opened_at: now_hhmm(),
                            starred: recent_files
                                .with_untracked(|r| r.iter().any(|x| x.path == path && x.starred)),
                        };
                        let msg = i18n.tf(
                            "status.opened",
                            "Opened {name} ({pages} pages · {size})",
                            &[
                                ("name", &meta.file_name),
                                ("pages", &meta.page_count.to_string()),
                                ("size", &format_bytes(meta.file_size_bytes)),
                            ],
                        );
                        let new_tab = OpenTab {
                            id: tab_id.clone(),
                            custom_title: None,
                            original_path: if is_docx {
                                effective_path
                            } else {
                                path.clone()
                            },
                            last_saved_path: None,
                            pending_page_transforms: None,
                            meta,
                            undo_stack: Vec::new(),
                            redo_stack: Vec::new(),
                            dirty: false,
                            initial_tool,
                            initial_tool_seq: 1,
                        };
                        set_tabs.update(|list| {
                            restoring_session
                                .with_value(|session| insert_tab(list, new_tab, session));
                        });
                        set_active_tab_id.set(tab_id);
                        set_recent_files.update(|list| {
                            list.retain(|x| x.path != path);
                            list.insert(0, entry);
                        });
                        set_recoverable_session.set(Vec::new());
                        set_status.set(StatusMsg {
                            kind: StatusKind::Ok,
                            text: msg,
                        });
                    }
                    Err(err) => {
                        if err == "PASSWORD_REQUIRED" {
                            set_unlock_password.set(String::new());
                            set_unlock_error.set(None);
                            set_pending_unlock.set(Some((path, initial_tool)));
                            set_status.set(StatusMsg {
                                kind: StatusKind::Idle,
                                text: i18n
                                    .t("dialog.unlock.status", "Password required to open PDF"),
                            });
                        } else {
                            set_status.set(StatusMsg {
                                kind: StatusKind::Err,
                                text: err,
                            });
                        }
                    }
                }
            });
        };

    let open_path_with_tool = move |path: String, initial_tool: Option<String>| {
        open_path_with_options(path, initial_tool, None);
    };

    let open_path_cb = Callback::new(move |path: String| {
        open_path_with_tool(path, None);
    });

    let open_file_dialog = Callback::new(move |_: ()| {
        wasm_bindgen_futures::spawn_local(async move {
            if let Some(p) = tauri_api::pick_open_pdf().await {
                open_path_with_tool(p, None);
            }
        });
    });

    let create_sample_cb = Callback::new(move |_: ()| {
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_sample_pdf().await {
                Ok(path) => open_path_with_tool(path, None),
                Err(err) => set_status.set(StatusMsg {
                    kind: StatusKind::Err,
                    text: err,
                }),
            }
        });
    });

    let create_template_cb = Callback::new(move |kind: String| {
        let locale = i18n.code.get_untracked();
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::create_template_pdf(&kind, &locale).await {
                Ok(path) => open_path_with_tool(path, None),
                Err(err) => set_status.set(StatusMsg {
                    kind: StatusKind::Err,
                    text: err,
                }),
            }
        });
    });

    let combine_files_cb = Callback::new(move |_: ()| {
        wasm_bindgen_futures::spawn_local(async move {
            let files = tauri_api::pick_multiple_pdfs().await;
            if files.len() < 2 {
                return;
            }
            if let Some(out) = tauri_api::pick_save_pdf("combined.pdf").await {
                match tauri_api::merge_pdfs(&files, &out).await {
                    Ok(pages) => {
                        set_status.set(StatusMsg {
                            kind: StatusKind::Ok,
                            text: i18n.tf(
                                "status.combined",
                                "Combined {files} files ({pages} pages)",
                                &[
                                    ("files", &files.len().to_string()),
                                    ("pages", &pages.to_string()),
                                ],
                            ),
                        });
                        open_path_with_tool(out, None);
                    }
                    Err(err) => set_status.set(StatusMsg {
                        kind: StatusKind::Err,
                        text: err,
                    }),
                }
            }
        });
    });

    let images_to_pdf_cb = Callback::new(move |_: ()| {
        wasm_bindgen_futures::spawn_local(async move {
            let imgs = tauri_api::pick_images().await;
            if imgs.is_empty() {
                return;
            }
            if let Some(out) = tauri_api::pick_save_pdf("images.pdf").await {
                match tauri_api::images_to_pdf(&imgs, &out).await {
                    Ok(pages) => {
                        set_status.set(StatusMsg {
                            kind: StatusKind::Ok,
                            text: i18n.tf(
                                "status.created_images_pdf",
                                "Created {pages}-page PDF from images",
                                &[("pages", &pages.to_string())],
                            ),
                        });
                        open_path_with_tool(out, None);
                    }
                    Err(err) => set_status.set(StatusMsg {
                        kind: StatusKind::Err,
                        text: err,
                    }),
                }
            }
        });
    });

    let word_to_pdf_cb = Callback::new(move |_: ()| {
        wasm_bindgen_futures::spawn_local(async move {
            let Some(input) = tauri_api::pick_docx().await else {
                return;
            };
            let default_name = input
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or("document.docx")
                .trim_end_matches(".docx")
                .trim_end_matches(".DOCX")
                .to_string()
                + ".pdf";
            if let Some(out) = tauri_api::pick_save_pdf(&default_name).await {
                set_status.set(StatusMsg {
                    kind: StatusKind::Idle,
                    text: i18n.t("status.converting_docx", "Converting Word document…"),
                });
                let prefer_external = desktop_settings.get_untracked().word_external_engine;
                match tauri_api::docx_to_pdf(&input, &out, prefer_external).await {
                    Ok(result) => {
                        let text = if result.engine == "builtin" {
                            let mut t = i18n.tf(
                                "status.created_word_pdf",
                                "Created {pages}-page PDF from Word document",
                                &[("pages", &result.pages.to_string())],
                            );
                            if let Some(reason) = &result.fallback_reason {
                                t.push_str(&i18n.tf(
                                    "status.word_engine_fallback",
                                    " (built-in engine used: {reason})",
                                    &[("reason", reason)],
                                ));
                            }
                            t
                        } else {
                            i18n.tf(
                                "status.created_word_pdf_external",
                                "Created {pages}-page PDF from Word document using {engine}",
                                &[
                                    ("pages", &result.pages.to_string()),
                                    ("engine", &result.engine),
                                ],
                            )
                        };
                        set_status.set(StatusMsg {
                            kind: StatusKind::Ok,
                            text,
                        });
                        open_path_with_tool(out, None);
                    }
                    Err(err) => set_status.set(StatusMsg {
                        kind: StatusKind::Err,
                        text: i18n.tf(
                            "status.err_convert_docx",
                            "Could not convert Word document: {err}",
                            &[("err", &err)],
                        ),
                    }),
                }
            }
        });
    });

    let scan_to_pdf_cb = Callback::new(move |_: ()| {
        set_status.set(StatusMsg {
            kind: StatusKind::Idle,
            text: i18n.t("scan.scanning", "Opening scanner..."),
        });
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::scan_to_pdf().await {
                Ok(path) => open_path_with_tool(path, None),
                Err(err) => {
                    let (kind, text) = tauri_api::format_scan_error(&i18n, &err);
                    set_status.try_set(StatusMsg { kind, text });
                }
            }
        });
    });

    let quick_action_cb = Callback::new(move |tool: String| {
        wasm_bindgen_futures::spawn_local(async move {
            if let Some(path) = tauri_api::pick_open_pdf().await {
                open_path_with_tool(path, Some(tool));
            }
        });
    });

    let toggle_star_cb = Callback::new(move |path: String| {
        set_recent_files.update(|list| {
            if let Some(item) = list.iter_mut().find(|r| r.path == path) {
                item.starred = !item.starred;
            }
        });
    });

    let remove_recent_cb = Callback::new(move |path: String| {
        set_recent_files.update(|list| {
            list.retain(|r| r.path != path);
        });
        set_recent_thumbs.update(|m| {
            m.remove(&path);
        });
    });

    let clear_recents_cb = Callback::new(move |_: ()| {
        let mut kept_starred = false;
        let mut removed_paths = Vec::new();
        set_recent_files.update(|list| {
            let has_unstarred = list.iter().any(|r| !r.starred);
            if has_unstarred {
                for r in list.iter() {
                    if !r.starred {
                        removed_paths.push(r.path.clone());
                    }
                }
                list.retain(|r| r.starred);
                kept_starred = !list.is_empty();
            } else {
                for r in list.iter() {
                    removed_paths.push(r.path.clone());
                }
                list.clear();
            }
        });
        set_recent_thumbs.update(|m| {
            for p in &removed_paths {
                m.remove(p);
            }
        });
        if !removed_paths.is_empty() {
            set_status.set(StatusMsg {
                kind: StatusKind::Idle,
                text: if kept_starred {
                    "Cleared unstarred recent files (starred files kept).".to_string()
                } else {
                    "Cleared recent files.".to_string()
                },
            });
        }
    });

    // Write freehand ink that is still waiting to the working files. Everything that reads a
    // working file (save, undo, close) runs this first.
    let flush_ink = move || async move {
        match ink::flush(ink, tabs, set_tabs).await {
            Ok(None) => true,
            Ok(Some(new_path)) => {
                let label = i18n.t("studio.status.ink_applied", "Ink applied");
                set_status.set(edit_status(i18n, &new_path, &label).await);
                true
            }
            Err(err) => {
                set_status.set(StatusMsg {
                    kind: StatusKind::Err,
                    text: err,
                });
                false
            }
        }
    };
    let commit_ink_cb = Callback::new(move |_: ()| {
        wasm_bindgen_futures::spawn_local(async move {
            ink.edit_finished().await;
            flush_ink().await;
        });
    });
    hold_clicks_while_ink_waits(ink, flush_ink);

    // Apply live edit -> route to originating tab only if its working file is unchanged (#139)
    let apply_edit_cb = Callback::new(move |edit: AppliedEdit| {
        let AppliedEdit {
            tab_id,
            source_path,
            new_path,
            label,
        } = edit;
        let still_valid = tabs.with_untracked(|list| {
            list.iter()
                .find(|t| t.id == tab_id)
                .is_some_and(|t| t.meta.file_path == source_path)
        });
        if !still_valid {
            return;
        }
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::inspect_pdf(&new_path).await {
                Ok(new_meta) => {
                    let mut applied = false;
                    set_tabs.update(|list| {
                        if let Some(tab) = list.iter_mut().find(|t| t.id == tab_id)
                            && tab.meta.file_path == source_path
                        {
                            let prev_path = tab.meta.file_path.clone();
                            tab.undo_stack.push(prev_path);
                            tab.redo_stack.clear();
                            tab.meta = new_meta;
                            tab.dirty = true;
                            applied = true;
                        }
                    });
                    if !applied {
                        return;
                    }
                    set_status.set(edit_status(i18n, &new_path, &label).await);
                }
                Err(err) => set_status.set(StatusMsg {
                    kind: StatusKind::Err,
                    text: err,
                }),
            }
        });
    });

    // A certificate signature was added; `dest` is the copy the user saved, if any.
    let signed_cb = Callback::new(move |sig: AppliedSignature| {
        let AppliedSignature {
            tab_id,
            source_path,
            new_path,
            dest,
        } = sig;
        let snapshot = tabs.with_untracked(|list| {
            list.iter()
                .find(|t| t.id == tab_id && t.meta.file_path == source_path)
                .map(|t| (t.undo_stack.clone(), t.redo_stack.clone()))
        });
        let Some((undo_stack, redo_stack)) = snapshot else {
            return;
        };
        wasm_bindgen_futures::spawn_local(async move {
            let mut undo_backup: Option<(String, String)> = None;
            let saved = match &dest {
                Some(dest) => {
                    if !is_session_temp_path(dest) {
                        let dest_key = normalize_path_key(dest);
                        let needs_backup = undo_stack
                            .iter()
                            .chain(redo_stack.iter())
                            .any(|p| normalize_path_key(p) == dest_key);
                        if needs_backup
                            && let Ok(backup) = tauri_api::create_temp_output("undo_orig").await
                            && tauri_api::copy_file(dest, &backup).await.is_ok()
                        {
                            undo_backup = Some((dest.clone(), backup));
                        }
                    }
                    tauri_api::copy_file(&new_path, dest).await.map(|()| true)
                }
                None => Ok(false),
            };
            match tauri_api::inspect_pdf(&new_path).await {
                Ok(new_meta) => {
                    let mut applied = false;
                    set_tabs.update(|list| {
                        if let Some(tab) = list.iter_mut().find(|t| t.id == tab_id)
                            && tab.meta.file_path == source_path
                        {
                            if let Some((old_dest, backup)) = &undo_backup {
                                rewrite_path_in_stacks(
                                    &mut tab.undo_stack,
                                    &mut tab.redo_stack,
                                    old_dest,
                                    backup,
                                );
                            }
                            tab.undo_stack.push(tab.meta.file_path.clone());
                            tab.redo_stack.clear();
                            tab.meta = new_meta;
                            tab.dirty = saved != Ok(true);
                            if let (Ok(true), Some(dest)) = (&saved, &dest) {
                                tab.original_path = dest.clone();
                                tab.meta.file_name = path_file_name(dest);
                                tab.last_saved_path = Some(new_path.clone());
                            }
                            applied = true;
                        }
                    });
                    if !applied {
                        return;
                    }
                }
                Err(err) => {
                    set_status.set(StatusMsg {
                        kind: StatusKind::Err,
                        text: err,
                    });
                    return;
                }
            }
            set_status.set(match (saved, dest) {
                (Ok(true), Some(dest)) => StatusMsg {
                    kind: StatusKind::Ok,
                    text: i18n.tf(
                        "status.signed_saved",
                        "Signed and saved to {dest}",
                        &[("dest", &dest)],
                    ),
                },
                (Err(err), _) => StatusMsg {
                    kind: StatusKind::Err,
                    text: err,
                },
                _ => StatusMsg {
                    kind: StatusKind::Ok,
                    text: i18n.t(
                        "status.signed_unsaved",
                        "Signed, but not saved yet. Use Save As to keep the original file unchanged.",
                    ),
                },
            });
        });
    });

    let pending_order_cb = Callback::new(
        move |(tab_id, next): (String, Option<Vec<tauri_api::PageTransform>>)| {
            let changed = tabs.with_untracked(|list| {
                list.iter()
                    .find(|t| t.id == tab_id)
                    .is_some_and(|t| t.pending_page_transforms != next)
            });
            if changed {
                set_tabs.update(|list| {
                    if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                        t.pending_page_transforms = next;
                    }
                });
            }
        },
    );

    let undo_cb = Callback::new(move |_: ()| {
        // While drawing, undo takes back stroke by stroke.
        if ink.undo_step() {
            return;
        }
        let cur_id = active_tab_id.get_untracked();
        wasm_bindgen_futures::spawn_local(async move {
            flush_ink().await;
            let target = tabs.with_untracked(|list| {
                list.iter()
                    .find(|t| t.id == cur_id)
                    .and_then(|t| t.undo_stack.last().cloned())
            });
            let Some(prev_path) = target else {
                return;
            };
            if let Ok(meta) = tauri_api::inspect_pdf(&prev_path).await {
                set_tabs.update(|list| {
                    if let Some(tab) = list.iter_mut().find(|t| t.id == cur_id)
                        && let Some(popped) = tab.undo_stack.pop()
                    {
                        tab.redo_stack.push(tab.meta.file_path.clone());
                        tab.dirty = tab_is_dirty_for_path(tab, &popped);
                        tab.meta = meta;
                    }
                });
                set_status.set(StatusMsg {
                    kind: StatusKind::Ok,
                    text: i18n.t("status.undid", "Undid last edit"),
                });
            }
        });
    });

    let redo_cb = Callback::new(move |_: ()| {
        if ink.redo_step() {
            return;
        }
        let cur_id = active_tab_id.get_untracked();
        let target = tabs.with_untracked(|list| {
            list.iter()
                .find(|t| t.id == cur_id)
                .and_then(|t| t.redo_stack.last().cloned())
        });
        let Some(next_path) = target else {
            return;
        };
        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(meta) = tauri_api::inspect_pdf(&next_path).await {
                set_tabs.update(|list| {
                    if let Some(tab) = list.iter_mut().find(|t| t.id == cur_id)
                        && let Some(popped) = tab.redo_stack.pop()
                    {
                        tab.undo_stack.push(tab.meta.file_path.clone());
                        tab.dirty = tab_is_dirty_for_path(tab, &popped);
                        tab.meta = meta;
                    }
                });
                set_status.set(StatusMsg {
                    kind: StatusKind::Ok,
                    text: i18n.t("status.redid", "Redid edit"),
                });
            }
        });
    });

    let save_cb = Callback::new(move |_: ()| {
        let cur_id = active_tab_id.get_untracked();
        if !tabs.with_untracked(|list| list.iter().any(|t| t.id == cur_id)) {
            return;
        }
        wasm_bindgen_futures::spawn_local(async move {
            if !flush_ink().await {
                return;
            }
            match save_tab_to_disk(&cur_id, tabs, set_tabs).await {
                Ok(SaveOutcome::Saved { name, .. }) => {
                    set_status.set(StatusMsg {
                        kind: StatusKind::Ok,
                        text: i18n.tf("status.saved", "Saved {name}", &[("name", &name)]),
                    });
                }
                Ok(SaveOutcome::Canceled) => {}
                Err(err) => set_status.set(StatusMsg {
                    kind: StatusKind::Err,
                    text: err,
                }),
            }
        });
    });

    let save_as_cb = Callback::new(move |_: ()| {
        let cur_id = active_tab_id.get_untracked();
        wasm_bindgen_futures::spawn_local(async move {
            if !flush_ink().await {
                return;
            }
            let snapshot = tabs.with_untracked(|list| {
                list.iter().find(|t| t.id == cur_id).map(|t| {
                    (
                        t.meta.file_path.clone(),
                        t.meta.file_name.clone(),
                        t.pending_page_transforms.clone(),
                    )
                })
            });
            let Some((mut working, name, pending_transforms)) = snapshot else {
                return;
            };
            let suggested = if name.to_ascii_lowercase().ends_with(".pdf") {
                name
            } else {
                format!("{name}.pdf")
            };
            if let Some(dest) = tauri_api::pick_save_pdf(&suggested).await {
                // Apply any pending page changes before saving the copy (#138).
                if let Some(transforms) = pending_transforms {
                    let res = async {
                        let org_out = tauri_api::create_temp_output("organized").await?;
                        tauri_api::save_organized(&working, &transforms, &org_out).await?;
                        let new_meta = tauri_api::inspect_pdf(&org_out).await?;
                        Ok::<(String, tauri_api::PdfMetadata), String>((org_out, new_meta))
                    }
                    .await;
                    match res {
                        Ok((org_out, new_meta)) => {
                            let prev_working = working;
                            working = org_out;
                            set_tabs.update(|list| {
                                if let Some(t) = list.iter_mut().find(|t| t.id == cur_id) {
                                    t.undo_stack.push(prev_working);
                                    t.redo_stack.clear();
                                    t.meta = new_meta;
                                    t.pending_page_transforms = None;
                                    t.dirty = true;
                                }
                            });
                        }
                        Err(err) => {
                            set_status.set(StatusMsg {
                                kind: StatusKind::Err,
                                text: err,
                            });
                            return;
                        }
                    }
                }
                if !is_session_temp_path(&dest) {
                    let dest_key = normalize_path_key(&dest);
                    let needs_backup = tabs.with_untracked(|list| {
                        list.iter().find(|t| t.id == cur_id).is_some_and(|t| {
                            t.undo_stack
                                .iter()
                                .chain(t.redo_stack.iter())
                                .any(|p| normalize_path_key(p) == dest_key)
                        })
                    });
                    if needs_backup
                        && let Ok(backup) = tauri_api::create_temp_output("undo_orig").await
                        && tauri_api::copy_file(&dest, &backup).await.is_ok()
                    {
                        set_tabs.update(|list| {
                            if let Some(t) = list.iter_mut().find(|t| t.id == cur_id) {
                                rewrite_path_in_stacks(
                                    &mut t.undo_stack,
                                    &mut t.redo_stack,
                                    &dest,
                                    &backup,
                                );
                            }
                        });
                    }
                }
                match tauri_api::copy_file(&working, &dest).await {
                    Ok(()) => {
                        let dest_name = path_file_name(&dest);
                        set_tabs.update(|list| {
                            if let Some(t) = list.iter_mut().find(|t| t.id == cur_id) {
                                t.original_path = dest.clone();
                                t.meta.file_name = dest_name;
                                t.last_saved_path = Some(working);
                                t.dirty = false;
                            }
                        });
                        set_status.set(StatusMsg {
                            kind: StatusKind::Ok,
                            text: i18n.tf(
                                "status.saved_copy",
                                "Saved copy to {dest}",
                                &[("dest", &dest)],
                            ),
                        });
                    }
                    Err(err) => set_status.set(StatusMsg {
                        kind: StatusKind::Err,
                        text: err,
                    }),
                }
            }
        });
    });

    let force_close_tab = move |id: String| {
        ink.discard(&id);
        // A transient message naming this document must not outlive it.
        let closed = tabs.with_untracked(|list| {
            list.iter().find(|t| t.id == id).map(|t| {
                (
                    t.meta.file_name.clone(),
                    t.meta.file_path.clone(),
                    t.original_path.clone(),
                )
            })
        });
        if let Some((name, file_path, original_path)) = closed {
            let current = status.get_untracked();
            if current.text != STATUS_READY
                && status_mentions_closed_doc(
                    &current.text,
                    &name,
                    &[file_path.as_str(), original_path.as_str()],
                )
            {
                set_status.set(StatusMsg {
                    kind: StatusKind::Idle,
                    text: STATUS_READY.to_string(),
                });
            }
        }
        // Positions shift, so a drag in progress no longer points at the right tab.
        tab_drag.cancel();
        restoring_session.update_value(|session| {
            session.retain(|s| {
                tabs.with_untracked(|list| {
                    !list
                        .iter()
                        .any(|t| t.id == id && t.meta.file_path == s.working_path)
                })
            })
        });
        set_tabs.update(|list| list.retain(|t| t.id != id));
        if active_tab_id.get_untracked() == id {
            let fallback = tabs.with_untracked(|list| {
                list.last()
                    .map(|t| t.id.clone())
                    .unwrap_or_else(|| "home".to_string())
            });
            set_active_tab_id.set(fallback);
        }
        if tabs.with_untracked(|l| l.is_empty()) {
            storage_remove(SESSION_STORAGE_KEY);
        }
    };

    let close_tab = move |id: String| {
        let is_dirty = ink.is_unsaved_in(&id)
            || tabs.with_untracked(|list| list.iter().any(|t| t.id == id && tab_has_unsaved(t)));
        if is_dirty {
            set_pending_close_tab.set(Some(id));
        } else {
            force_close_tab(id);
        }
    };

    let save_and_close_tab = move |id: String| {
        if !tabs.with_untracked(|list| list.iter().any(|t| t.id == id)) {
            set_pending_close_tab.set(None);
            force_close_tab(id);
            return;
        }
        wasm_bindgen_futures::spawn_local(async move {
            if !flush_ink().await {
                set_pending_close_tab.set(None);
                return;
            }
            match save_tab_to_disk(&id, tabs, set_tabs).await {
                Ok(SaveOutcome::Saved { name, .. }) => {
                    set_pending_close_tab.set(None);
                    force_close_tab(id);
                    set_status.set(StatusMsg {
                        kind: StatusKind::Ok,
                        text: i18n.tf("status.saved", "Saved {name}", &[("name", &name)]),
                    });
                }
                Ok(SaveOutcome::Canceled) => {
                    set_pending_close_tab.set(None);
                }
                Err(err) => {
                    set_pending_close_tab.set(None);
                    set_status.set(StatusMsg {
                        kind: StatusKind::Err,
                        text: err,
                    });
                }
            }
        });
    };

    let submit_unlock = move || {
        let Some((orig_path, tool)) = pending_unlock.get_untracked() else {
            return;
        };
        let pw = unlock_password.get_untracked();
        if pw.is_empty() || unlock_busy.get_untracked() {
            return;
        }
        set_unlock_busy.set(true);
        set_unlock_error.set(None);
        wasm_bindgen_futures::spawn_local(async move {
            let res = match tauri_api::create_temp_output("unlocked").await {
                Ok(tmp) => tauri_api::unlock_pdf(&orig_path, &pw, &tmp)
                    .await
                    .map(|()| tmp),
                Err(e) => Err(e),
            };
            match res {
                Ok(tmp_path) => {
                    set_unlock_busy.set(false);
                    set_unlock_password.set(String::new());
                    set_pending_unlock.set(None);
                    open_path_with_options(tmp_path, tool, Some(path_file_name(&orig_path)));
                }
                Err(_) => {
                    set_unlock_busy.set(false);
                    set_unlock_error.set(Some(i18n.t(
                        "dialog.unlock.wrong",
                        "Incorrect password. Please try again.",
                    )));
                }
            }
        });
    };

    let toggle_pin_cb = Callback::new(move |id: String| {
        set_pinned_tools.update(|list| {
            if let Some(pos) = list.iter().position(|x| x == &id) {
                list.remove(pos);
            } else {
                list.push(id);
            }
        });
    });

    let save_desktop_settings_cb = Callback::new(move |next: DesktopSettings| {
        set_desktop_settings.set(next.clone());
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::save_desktop_settings(&next).await {
                Ok(saved) => {
                    let _ = set_desktop_settings.try_set(saved);
                }
                Err(err) => {
                    let _ = set_status.try_set(StatusMsg {
                        kind: StatusKind::Err,
                        text: err,
                    });
                }
            }
        });
    });

    let request_quit = move || {
        let has_unsaved = ink.is_unsaved_untracked()
            || tabs.with_untracked(|list| list.iter().any(tab_has_unsaved));
        if has_unsaved {
            set_quit_confirm_open.set(true);
        } else {
            wasm_bindgen_futures::spawn_local(async {
                let _ = tauri_api::quit_app().await;
            });
        }
    };

    let save_all_and_quit = move || {
        wasm_bindgen_futures::spawn_local(async move {
            if !flush_ink().await {
                set_quit_confirm_open.try_set(false);
                return;
            }
            let dirty_ids: Vec<String> = tabs.with_untracked(|list| {
                list.iter()
                    .filter(|t| tab_has_unsaved(t))
                    .map(|t| t.id.clone())
                    .collect()
            });
            for id in dirty_ids {
                match save_tab_to_disk(&id, tabs, set_tabs).await {
                    Ok(SaveOutcome::Saved { .. }) => {}
                    Ok(SaveOutcome::Canceled) => {
                        set_quit_confirm_open.try_set(false);
                        return;
                    }
                    Err(err) => {
                        set_quit_confirm_open.try_set(false);
                        set_status.try_set(StatusMsg {
                            kind: StatusKind::Err,
                            text: err,
                        });
                        return;
                    }
                }
            }
            let _ = tauri_api::quit_app().await;
        });
    };

    Effect::new(move |_| {
        wasm_bindgen_futures::spawn_local(async move {
            tauri_api::listen_tauri_event_ready("open-file", move |payload| {
                if let Some(path) = payload.as_str() {
                    open_path_with_tool(path.to_string(), None);
                }
            })
            .await;

            if let Ok(files) = tauri_api::get_startup_files().await {
                for f in files {
                    open_path_with_tool(f, None);
                }
            }
        });

        listen_tauri_event("tray-action", move |payload| match payload.as_str() {
            Some("open_pdf") => open_file_dialog.run(()),
            Some("combine_pdfs") => combine_files_cb.run(()),
            Some("images_to_pdf") => images_to_pdf_cb.run(()),
            Some("scan_to_pdf") => scan_to_pdf_cb.run(()),
            Some("settings") => {
                let _ = set_settings_open.try_set(true);
            }
            _ => {}
        });

        listen_tauri_event("desktop-settings-changed", move |payload| {
            if let Ok(s) = serde_json::from_value::<DesktopSettings>(payload) {
                set_desktop_settings.try_set(s);
            }
        });

        listen_tauri_event("confirm-quit-unsaved", move |_| {
            set_quit_confirm_open.try_set(true);
        });

        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(s) = tauri_api::get_desktop_settings().await {
                set_desktop_settings.try_set(s);
            }
        });

        // macOS menu bar: replay the shortcut so every existing handler sees it.
        listen_tauri_event("menu-shortcut", move |payload| {
            let key = payload.get("key").and_then(|v| v.as_str()).unwrap_or("");
            let shift = payload.get("shift").and_then(|v| v.as_bool()) == Some(true);
            replay_shortcut(key, shift);
        });
        listen_tauri_event("window-fullscreen", move |payload| {
            tauri_api::set_document_fullscreen(payload.as_bool() == Some(true));
        });

        listen_tauri_event("tauri://drag-enter", move |_| set_drag_hover.set(true));
        listen_tauri_event("update-progress", move |payload| {
            if let Ok(prog) = serde_json::from_value::<tauri_api::UpdateProgress>(payload) {
                set_update_progress.try_set(Some(prog));
            }
        });

        let check_online_once = move || {
            if !auto_check_updates.get_untracked() || update_checked_once.get_value() {
                return;
            }
            update_checked_once.set_value(true);
            wasm_bindgen_futures::spawn_local(async move {
                match tauri_api::check_for_updates().await {
                    Ok(info) => {
                        if info.update_available {
                            let ver = info.latest_version.clone();
                            set_update_available_badge.try_set(Some(ver.clone()));
                            set_update_info.try_set(Some(info));
                            set_update_toast_dismissed.try_set(false);
                            set_update_error.try_set(None);
                            set_status.try_set(StatusMsg {
                                kind: StatusKind::Ok,
                                text: i18n.tf(
                                    "status.update_available",
                                    "Paperbat v{version} is available on GitHub Releases.",
                                    &[("version", &ver)],
                                ),
                            });
                        }
                    }
                    Err(_) => {
                        // Offline or unreachable: stay silent and retry when browser fires "online".
                        update_checked_once.set_value(false);
                    }
                }
            });
        };

        if auto_check_updates.get_untracked() {
            let navigator_online = web_sys::window()
                .map(|w| w.navigator().on_line())
                .unwrap_or(true);
            if navigator_online {
                check_online_once();
            }
        }

        if let Some(win) = web_sys::window() {
            let online_cb = Closure::<dyn FnMut()>::new(move || {
                check_online_once();
            });
            let _ =
                win.add_event_listener_with_callback("online", online_cb.as_ref().unchecked_ref());
            online_cb.forget();
        }

        wasm_bindgen_futures::spawn_local(async move {
            let is_def = tauri_api::check_default_pdf_app().await;
            set_is_default_pdf_app.try_set(is_def);
        });

        // The default can also be changed in Finder while the app is open.
        if crate::i18n::is_mac() {
            listen_tauri_event("tauri://focus", move |_| {
                wasm_bindgen_futures::spawn_local(async move {
                    let is_def = tauri_api::check_default_pdf_app().await;
                    set_is_default_pdf_app.try_set(is_def);
                });
            });
        }

        listen_tauri_event("tauri://drag-leave", move |_| set_drag_hover.set(false));
        listen_tauri_event("tauri://drag-drop", move |payload| {
            set_drag_hover.set(false);
            if let Some(arr) = payload.get("paths").and_then(|v| v.as_array()) {
                let paths: Vec<String> = arr
                    .iter()
                    .filter_map(|v| v.as_str().map(ToString::to_string))
                    .collect();
                let docs: Vec<String> = paths
                    .iter()
                    .filter(|p| {
                        let lo = p.to_ascii_lowercase();
                        lo.ends_with(".pdf") || lo.ends_with(".docx")
                    })
                    .cloned()
                    .collect();
                let imgs: Vec<String> = paths
                    .iter()
                    .filter(|p| {
                        let lo = p.to_ascii_lowercase();
                        lo.ends_with(".png")
                            || lo.ends_with(".jpg")
                            || lo.ends_with(".jpeg")
                            || lo.ends_with(".webp")
                            || lo.ends_with(".bmp")
                            || lo.ends_with(".tif")
                            || lo.ends_with(".tiff")
                    })
                    .cloned()
                    .collect();
                for p in docs {
                    open_path_with_tool(p, None);
                }
                if !imgs.is_empty() {
                    wasm_bindgen_futures::spawn_local(async move {
                        if let Ok(tmp) = tauri_api::create_temp_output("dropped_images").await
                            && tauri_api::images_to_pdf(&imgs, &tmp).await.is_ok()
                        {
                            open_path_with_tool(tmp, None);
                        }
                    });
                }
            }
        });
    });

    // Global keyboard shortcuts (Ctrl+K Command Palette, Ctrl+O, Ctrl+S, Ctrl+Z, Ctrl+Y, Ctrl+W, ?)
    Effect::new(move |_| {
        if let Some(win) = web_sys::window() {
            let closure = Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(
                move |e: web_sys::KeyboardEvent| {
                    let ctrl = e.ctrl_key() || e.meta_key();
                    let key = e.key();
                    let tag = e
                        .target()
                        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                        .map(|el| el.tag_name())
                        .unwrap_or_default();
                    let in_input = tag == "INPUT" || tag == "TEXTAREA" || tag == "SELECT";

                    if ctrl && key.eq_ignore_ascii_case("k") {
                        e.prevent_default();
                        set_palette_open.update(|v| *v = !*v);
                        set_palette_query.set(String::new());
                        set_palette_index.set(0);
                        return;
                    }
                    if ctrl && key.eq_ignore_ascii_case("p") {
                        let cur_id = active_tab_id.get_untracked();
                        let is_doc =
                            tabs.with_untracked(|list| list.iter().any(|t| t.id == cur_id));
                        if !is_doc {
                            e.prevent_default();
                            return;
                        }
                    }
                    if ctrl && key == "," {
                        e.prevent_default();
                        set_settings_open.update(|v| *v = !*v);
                        return;
                    }
                    if key == "Escape" {
                        if untrack(|| tab_drag.is_active()) {
                            tab_drag.cancel();
                            return;
                        }
                        if quit_confirm_open.get_untracked() {
                            set_quit_confirm_open.set(false);
                            return;
                        }
                        if settings_open.get_untracked() {
                            set_settings_open.set(false);
                            return;
                        }
                        if browser_guide_open.get_untracked() {
                            set_browser_guide_open.set(false);
                            return;
                        }
                        if update_modal_open.get_untracked() {
                            set_update_modal_open.set(false);
                            return;
                        }
                        if palette_open.get_untracked() {
                            set_palette_open.set(false);
                            return;
                        }
                        if shortcuts_open.get_untracked() {
                            set_shortcuts_open.set(false);
                            return;
                        }
                        if menu_open.get_untracked() {
                            set_menu_open.set(false);
                            return;
                        }
                    }
                    if ctrl && key.eq_ignore_ascii_case("o") {
                        e.prevent_default();
                        open_file_dialog.run(());
                    } else if ctrl && key.eq_ignore_ascii_case("s") {
                        e.prevent_default();
                        if e.shift_key() {
                            save_as_cb.run(());
                        } else {
                            save_cb.run(());
                        }
                    } else if ctrl && !in_input && key.eq_ignore_ascii_case("z") {
                        e.prevent_default();
                        if e.shift_key() {
                            redo_cb.run(());
                        } else {
                            undo_cb.run(());
                        }
                    } else if ctrl && !in_input && key.eq_ignore_ascii_case("y") {
                        e.prevent_default();
                        redo_cb.run(());
                    } else if ctrl && key.eq_ignore_ascii_case("w") {
                        let cur = active_tab_id.get_untracked();
                        if cur != "home" && cur != "spaces" && cur != "all_tools" {
                            e.prevent_default();
                            close_tab(cur);
                        }
                    } else if ctrl && key.eq_ignore_ascii_case("q") {
                        e.prevent_default();
                        request_quit();
                    } else if !in_input && key == "?" {
                        e.prevent_default();
                        set_shortcuts_open.update(|v| *v = !*v);
                    }
                },
            );
            let _ =
                win.add_event_listener_with_callback("keydown", closure.as_ref().unchecked_ref());
            closure.forget();
        }
    });

    let active_tab_signal: Signal<Option<OpenTab>> = Signal::derive(move || {
        let id = active_tab_id.get();
        tabs.get().into_iter().find(|t| t.id == id)
    });

    let last_doc_tab = StoredValue::new(None::<OpenTab>);
    let active_view = Memo::new(move |_| match active_tab_id.get().as_str() {
        "home" => ActiveView::Home,
        "all_tools" => ActiveView::AllTools,
        "spaces" => ActiveView::Spaces,
        id => {
            if tabs.with(|list| list.iter().any(|t| t.id == id)) {
                ActiveView::Doc
            } else {
                ActiveView::Home
            }
        }
    });

    let active_doc_name: Signal<Option<String>> = Signal::derive(move || {
        active_tab_signal
            .get()
            .or_else(|| tabs.get().last().cloned())
            .map(|t| t.meta.file_name)
    });

    let start_in_app_update = Callback::new(move |(v, n, u): (String, String, String)| {
        if update_installing.get_untracked() || tabs.with_untracked(|l| l.iter().any(blocks_update))
        {
            return;
        }
        set_update_installing.set(true);
        set_update_error.set(None);
        let reopen: Vec<String> =
            tabs.with_untracked(|l| l.iter().map(|t| t.original_path.clone()).collect());
        wasm_bindgen_futures::spawn_local(async move {
            if let Err(err) = tauri_api::download_and_install_update(&v, &n, &u, &reopen).await {
                set_update_error.try_set(Some(err));
            }
            set_update_installing.try_set(false);
        });
    });

    let run_update_check = Callback::new(move |_: ()| {
        set_update_modal_open.set(true);
        set_update_toast_dismissed.set(false);
        set_update_checking.set(true);
        set_update_error.set(None);
        set_update_progress.set(None);
        update_checked_once.set_value(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::check_for_updates().await {
                Ok(info) => {
                    if info.update_available {
                        set_update_available_badge.try_set(Some(info.latest_version.clone()));
                    } else {
                        set_update_available_badge.try_set(None);
                    }
                    set_update_info.try_set(Some(info));
                }
                Err(err) => {
                    set_update_error.try_set(Some(err));
                }
            }
            set_update_checking.try_set(false);
        });
    });

    // Lazily render & cache first-page thumbnails for visible Recent Files on the Home screen
    Effect::new(move |_| {
        if active_view.get() != ActiveView::Home {
            return;
        }
        let paths: Vec<String> = recent_files
            .get()
            .into_iter()
            .take(16)
            .map(|r| r.path)
            .collect();
        wasm_bindgen_futures::spawn_local(async move {
            for p in paths {
                if recent_thumbs
                    .try_with_untracked(|m| m.contains_key(&p))
                    .unwrap_or(true)
                {
                    continue;
                }
                if let Ok(rendered) = tauri_api::render_page(&p, 1, 0.28).await {
                    set_recent_thumbs.try_update(|m| {
                        m.insert(p, rendered.data_url);
                    });
                }
            }
        });
    });

    let set_default_app_cb = Callback::new(move |_: ()| {
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::set_default_pdf_app().await {
                Ok(code) => {
                    let msg = match code.as_str() {
                        "opened_windows_settings" => i18n.t(
                            "status.default_win_opened",
                            "Opened Windows Default Apps. Select .pdf and choose Paperbat.",
                        ),
                        "set_linux_default" | "set_macos_default" => {
                            set_is_default_pdf_app.try_set(true);
                            i18n.t(
                                "status.default_linux_set",
                                "Set Paperbat as your default PDF app.",
                            )
                        }
                        _ => i18n.t(
                            "status.default_macos_guide",
                            "In Finder, right-click any PDF -> Get Info -> Open with Paperbat -> Change All.",
                        ),
                    };
                    set_status.try_set(StatusMsg {
                        kind: StatusKind::Ok,
                        text: msg,
                    });
                }
                Err(err) => {
                    set_status.try_set(StatusMsg {
                        kind: StatusKind::Err,
                        text: err,
                    });
                }
            }
        });
    });

    let open_browser_guide_cb = Callback::new(move |_: ()| {
        set_browser_guide_open.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            let is_def = tauri_api::check_default_pdf_app().await;
            set_is_default_pdf_app.try_set(is_def);
        });
    });

    let run_command = move |cmd: &str| {
        set_palette_open.set(false);
        match cmd {
            "open" => open_file_dialog.run(()),
            "sample" => create_sample_cb.run(()),
            "all_tools" => set_active_tab_id.set("all_tools".to_string()),
            "spaces" => set_active_tab_id.set("spaces".to_string()),
            "home" => set_active_tab_id.set("home".to_string()),
            "combine" => combine_files_cb.run(()),
            "images_to_pdf" => images_to_pdf_cb.run(()),
            "word_to_pdf" => word_to_pdf_cb.run(()),
            "scan_to_pdf" => scan_to_pdf_cb.run(()),
            "create_template" => set_active_tab_id.set("home".to_string()),
            "default_app" => set_default_app_cb.run(()),
            "load_lang" => {
                if let Some(el) = locale_input_ref.get_untracked() {
                    el.set_value("");
                    el.click();
                }
            }
            "check_updates" => run_update_check.run(()),
            "settings" => set_settings_open.set(true),
            "theme" => set_theme.update(|t| {
                let eff = resolve_effective_theme(t);
                *t = if eff == "dark" {
                    "light".to_string()
                } else {
                    "dark".to_string()
                }
            }),
            "shortcuts" => set_shortcuts_open.set(true),
            tool => {
                let target_tab = last_doc_tab
                    .get_value()
                    .filter(|lt| tabs.with_untracked(|l| l.iter().any(|t| t.id == lt.id)))
                    .or_else(|| tabs.with_untracked(|l| l.last().cloned()));
                if let Some(tab) = target_tab {
                    let id = tab.id.clone();
                    let tool_s = tool.to_string();
                    set_tabs.update(|list| {
                        if let Some(t) = list.iter_mut().find(|x| x.id == id) {
                            t.initial_tool = Some(tool_s);
                            t.initial_tool_seq = t.initial_tool_seq.wrapping_add(1);
                        }
                    });
                    set_active_tab_id.set(id);
                } else {
                    quick_action_cb.run(tool.to_string());
                }
            }
        }
    };

    // macOS menu bar entries without a keyboard shortcut in the UI.
    Effect::new(move |_| {
        listen_tauri_event("menu-command", move |payload| {
            if let Some(cmd) = payload.as_str() {
                run_command(cmd);
            }
        });
    });

    let select_tool_from_dir = Callback::new(move |tool_id: String| {
        run_command(&tool_id);
    });

    view! {
        <div class="app-shell">
            // Top Chrome Bar (Acrobat-style multi-tab navigation)
            <header
                class="chrome-bar"
                data-tauri-drag-region=crate::i18n::is_mac().then_some("deep")
            >
                <div class="chrome-left">
                    <div class="chrome-menu" style="position:relative">
                        <button
                            type="button"
                            class="chrome-btn"
                            on:click=move |_| set_menu_open.update(|v| *v = !*v)
                        >
                            {svg_icon(IC_MENU, 15, "currentColor")}
                            <span>{move || i18n.t("nav.menu", "Menu")}</span>
                        </button>
                        <Show when=move || menu_open.get()>
                            <div
                                class="dropdown-clickaway"
                                on:click=move |_| set_menu_open.set(false)
                            />
                            <div class="dropdown-menu">
                                <button type="button" on:click=move |_| { open_file_dialog.run(()); set_menu_open.set(false); }>
                                    {move || i18n.t("menu.open_pdf", "Open PDF… (Ctrl+O)")}
                                </button>
                                <button type="button" on:click=move |_| { create_sample_cb.run(()); set_menu_open.set(false); }>
                                    {move || i18n.t("menu.new_sample", "New Sample PDF")}
                                </button>
                                <button type="button" on:click=move |_| { scan_to_pdf_cb.run(()); set_menu_open.set(false); }>
                                    {move || i18n.t("menu.scan_to_pdf", "Create from Scan...")}
                                </button>
                                <button type="button" on:click=move |_| { combine_files_cb.run(()); set_menu_open.set(false); }>
                                    {move || i18n.t("menu.combine_pdfs", "Combine PDFs…")}
                                </button>
                                <button type="button" on:click=move |_| { set_palette_query.set(String::new()); set_palette_index.set(0); set_palette_open.set(true); set_menu_open.set(false); }>
                                    {move || i18n.t("menu.command_palette", "Command Palette (Ctrl+K)")}
                                </button>
                                <button type="button" on:click=move |_| { set_shortcuts_open.set(true); set_menu_open.set(false); }>
                                    {move || i18n.t("menu.shortcuts", "Keyboard Shortcuts (?)")}
                                </button>
                                <button type="button" on:click=move |_| {
                                    if let Some(el) = locale_input_ref.get_untracked() {
                                        el.set_value("");
                                        el.click();
                                    }
                                    set_menu_open.set(false);
                                }>
                                    {move || i18n.t("lang.load_file", "Load language file (.json)…")}
                                </button>
                                <button type="button" on:click=move |_| {
                                    run_update_check.run(());
                                    set_menu_open.set(false);
                                }>
                                    {move || i18n.t("menu.check_updates", "Check for Updates...")}
                                </button>
                                <button type="button" on:click=move |_| {
                                    set_default_app_cb.run(());
                                    set_menu_open.set(false);
                                }>
                                    {move || i18n.t("menu.default_app", "Set as Default PDF App")}
                                </button>
                                <button type="button" on:click=move |_| {
                                    set_settings_open.set(true);
                                    set_menu_open.set(false);
                                }>
                                    {move || i18n.t("menu.settings", "Settings… (Ctrl+,)")}
                                </button>
                                <div class="dropdown-divider" />
                                <button type="button" style="color:var(--danger)" on:click=move |_| {
                                    set_menu_open.set(false);
                                    request_quit();
                                }>
                                    {move || i18n.t("menu.quit", "Quit Paperbat")}
                                </button>
                            </div>
                        </Show>
                    </div>

                    <button
                        type="button"
                        class=move || if active_tab_id.get() == "home" { "chrome-btn active" } else { "chrome-btn" }
                        title=move || i18n.t("nav.home", "Home")
                        on:click=move |_| set_active_tab_id.set("home".to_string())
                    >
                        {svg_icon(IC_HOME, 15, "currentColor")}
                    </button>

                    <button
                        type="button"
                        class=move || if active_tab_id.get() == "all_tools" { "chrome-btn active" } else { "chrome-btn" }
                        title=move || i18n.t("nav.all_tools", "All tools")
                        on:click=move |_| set_active_tab_id.set("all_tools".to_string())
                    >
                        {svg_icon(IC_GRID, 15, "currentColor")}
                        <span>{move || i18n.t("nav.all_tools", "All tools")}</span>
                    </button>

                    <div class="doc-tabs">
                        <For
                            each=move || tabs.get()
                            key=|t| t.id.clone()
                            children=move |tab| {
                                let id = StoredValue::new(tab.id.clone());
                                let file_name = StoredValue::new(tab.meta.file_name.clone());
                                let original_path = tab.original_path.clone();
                                let dirty = Memo::new(move |_| {
                                    tabs.with(|list| {
                                        id.with_value(|id| {
                                            list.iter()
                                                .find(|t| &t.id == id)
                                                .is_some_and(tab_has_unsaved)
                                        })
                                    })
                                });
                                let index = Memo::new(move |_| {
                                    tabs.with(|list| id.with_value(|id| list.iter().position(|t| &t.id == id)))
                                        .unwrap_or_default()
                                });
                                let title = Memo::new(move |_| {
                                    tabs.with(|list| {
                                        id.with_value(|id| list.iter().find(|t| &t.id == id))
                                            .and_then(|t| t.custom_title.clone())
                                    })
                                    .unwrap_or_else(|| file_name.get_value())
                                });
                                let renaming = Memo::new(move |_| {
                                    renaming_tab.with(|r| id.with_value(|id| r.as_ref().is_some_and(|(r, _)| r == id)))
                                });
                                // Enter, Escape and the blur that follows either of them all end here once.
                                let finish_rename = move |typed: Option<String>| {
                                    if !renaming.get_untracked() {
                                        return;
                                    }
                                    set_renaming_tab.set(None);
                                    if let Some(typed) = typed {
                                        let custom = custom_tab_title(&typed, &file_name.get_value());
                                        set_tabs.update(|list| {
                                            if let Some(t) = list.iter_mut().find(|t| t.id == id.get_value()) {
                                                t.custom_title = custom;
                                            }
                                        });
                                    }
                                };
                                view! {
                                    <div
                                        class="doc-tab"
                                        class:active=move || active_tab_id.with(|a| id.with_value(|id| a == id))
                                        class:dragging=move || tab_drag.source() == Some(index.get())
                                        class:drop-before=move || tab_drag.drop_before(index.get())
                                        class:drop-after=move || tab_drag.drop_after_last(index.get(), tabs.with(Vec::len))
                                        style:transform=move || {
                                            (tab_drag.source() == Some(index.get()))
                                                .then(|| format!("translateX({}px)", tab_drag.offset().0))
                                        }
                                        title=move || format!(
                                            "{original_path}\n{}",
                                            i18n.t("tab.rename_hint", "Double-click to rename the tab")
                                        )
                                        data-page-drag=move || format!("tab:{}", index.get())
                                        data-tauri-drag-region="false"
                                        on:pointerdown=move |ev: leptos::ev::PointerEvent| {
                                            tab_drag.pointer_down(&ev, index.get_untracked(), !renaming.get_untracked());
                                        }
                                        on:pointermove=move |ev: leptos::ev::PointerEvent| tab_drag.pointer_move(&ev)
                                        on:pointerup=move |ev: leptos::ev::PointerEvent| {
                                            if let Some((source, slot)) = tab_drag.pointer_up(&ev) {
                                                set_tabs.update(|list| {
                                                    apply_slot_move(list, source, slot);
                                                });
                                            }
                                        }
                                        on:pointercancel=move |ev: leptos::ev::PointerEvent| tab_drag.pointer_cancel(&ev)
                                        on:click=move |_| {
                                            if !tab_drag.take_suppress_click() {
                                                set_active_tab_id.set(id.get_value());
                                            }
                                        }
                                        on:dblclick=move |_| set_renaming_tab.set(Some((id.get_value(), title.get_untracked())))
                                    >
                                        {svg_icon(IC_STAR, 12, "#f59e0b")}
                                        <Show
                                            when=move || renaming.get()
                                            fallback=move || view! { <span class="doc-tab-name">{move || title.get()}</span> }
                                        >
                                            <input
                                                type="text"
                                                class="doc-tab-rename"
                                                node_ref=rename_input_ref
                                                aria-label=move || i18n.t("tab.rename", "Tab name")
                                                on:dblclick=move |ev| ev.stop_propagation()
                                                on:keydown=move |ev: leptos::ev::KeyboardEvent| {
                                                    // Enter that confirms an input method candidate is still typing.
                                                    if ev.is_composing() {
                                                        return;
                                                    }
                                                    match ev.key().as_str() {
                                                        "Enter" => {
                                                            ev.stop_propagation();
                                                            finish_rename(Some(event_target_value(&ev)));
                                                        }
                                                        "Escape" => {
                                                            ev.stop_propagation();
                                                            finish_rename(None);
                                                        }
                                                        _ => {}
                                                    }
                                                }
                                                on:blur=move |ev| finish_rename(Some(event_target_value(&ev)))
                                            />
                                        </Show>
                                        <Show when=move || dirty.get()>
                                            <span title=move || i18n.t("tab.unsaved", "Unsaved edits") style="color:#f59e0b;font-weight:700">"●"</span>
                                        </Show>
                                        <button
                                            type="button"
                                            class="doc-tab-close"
                                            title=move || i18n.t("tab.close", "Close tab (Ctrl+W)")
                                            on:click=move |ev| {
                                                ev.stop_propagation();
                                                close_tab(id.get_value());
                                            }
                                            on:dblclick=move |ev| ev.stop_propagation()
                                        >
                                            {svg_icon(IC_X, 12, "currentColor")}
                                        </button>
                                    </div>
                                }
                            }
                        />
                    </div>

                    <button
                        type="button"
                        class=move || if active_tab_id.get() == "spaces" { "chrome-btn spaces-pill active" } else { "chrome-btn spaces-pill" }
                        title=move || i18n.t("nav.spaces", "Work across files")
                        on:click=move |_| set_active_tab_id.set("spaces".to_string())
                    >
                        {svg_icon(IC_LAYERS, 14, "#f472b6")}
                        <span>{move || i18n.t("nav.spaces", "Work across files")}</span>
                    </button>

                    <button
                        type="button"
                        class="chrome-btn chrome-btn-outline chrome-create"
                        title=move || if crate::i18n::is_mac() {
                            i18n.t("menu.open_pdf", "Open PDF… (Ctrl+O)")
                        } else {
                            i18n.t("nav.create", "Create")
                        }
                        on:click=move |_| if crate::i18n::is_mac() {
                            open_file_dialog.run(());
                        } else {
                            create_sample_cb.run(());
                        }
                    >
                        {svg_icon(IC_PLUS, 14, "currentColor")}
                        <span>{move || i18n.t("nav.create", "Create")}</span>
                    </button>
                </div>

                <div class="chrome-right">
                    <button
                        type="button"
                        class="chrome-btn chrome-btn-outline chrome-search"
                        title=move || i18n.t("menu.command_palette", "Command Palette (Ctrl+K)")
                        on:click=move |_| {
                            set_palette_query.set(String::new());
                            set_palette_index.set(0);
                            set_palette_open.set(true);
                        }
                    >
                        {svg_icon(IC_SEARCH, 13, "currentColor")}
                        <span style="font-size:11.5px;opacity:0.85">{move || i18n.t("nav.search", "Search")}</span>
                        <kbd>{crate::i18n::shortcut("Ctrl+K")}</kbd>
                    </button>

                    <input
                        type="file"
                        accept=".json,application/json"
                        node_ref=locale_input_ref
                        style="display:none"
                        on:change=move |ev| {
                            let input = event_target::<web_sys::HtmlInputElement>(&ev);
                            let Some(files) = input.files() else { return; };
                            let Some(file) = files.get(0) else { return; };
                            let Ok(reader) = web_sys::FileReader::new() else { return; };
                            let reader_clone = reader.clone();
                            let onload = Closure::once(move |_: JsValue| {
                                let text = reader_clone
                                    .result()
                                    .ok()
                                    .and_then(|v| v.as_string())
                                    .unwrap_or_default();
                                match i18n.import_custom_json(&text) {
                                    Ok(name) => set_status.set(StatusMsg {
                                        kind: StatusKind::Ok,
                                        text: i18n.tf("lang.loaded", "Loaded language pack: {name}", &[("name", &name)]),
                                    }),
                                    Err(err) => set_status.set(StatusMsg {
                                        kind: StatusKind::Err,
                                        text: err,
                                    }),
                                }
                            });
                            reader.set_onload(Some(onload.as_ref().unchecked_ref()));
                            onload.forget();
                            let _ = reader.read_as_text(&file);
                        }
                    />

                    <select
                        aria-label=move || i18n.t("lang.label", "Language")
                        title=move || i18n.current_label()
                        class="lang-select"
                        on:change=move |ev| {
                            let sel = event_target::<web_sys::HtmlSelectElement>(&ev);
                            let val = sel.value();
                            if val == "__load__" {
                                sel.set_value(&i18n.code.get_untracked());
                                if let Some(el) = locale_input_ref.get_untracked() {
                                    el.set_value("");
                                    el.click();
                                }
                            } else {
                                i18n.set_locale(val);
                            }
                        }
                    >
                        {move || {
                            let cur = i18n.code.get();
                            let list = i18n.locales.get();
                            let load_label = i18n.t("lang.load_file", "Load language file (.json)…");
                            view! {
                                <>
                                    {list.into_iter().map(|m| {
                                        let code = m.code.clone();
                                        let display = if m.code == CUSTOM_CODE {
                                            format!("★ {}", m.native)
                                        } else {
                                            format!("{} · {}", m.code.to_ascii_uppercase(), m.native)
                                        };
                                        let title = m.name.clone();
                                        let is_sel = cur == code;
                                        view! {
                                            <option value=code title=title selected=is_sel>
                                                {display}
                                            </option>
                                        }
                                    }).collect_view()}
                                    <option value="__load__">{load_label}</option>
                                </>
                            }
                        }}
                    </select>

                    <button
                        type="button"
                        class="rail-btn chrome-in-menu"
                        title=move || i18n.t("menu.shortcuts", "Keyboard Shortcuts (?)")
                        on:click=move |_| set_shortcuts_open.set(true)
                    >
                        {svg_icon(IC_KEYBOARD, 15, "currentColor")}
                    </button>

                    <button
                        type="button"
                        class="rail-btn"
                        title=move || i18n.t("menu.settings", "Settings… (Ctrl+,)")
                        aria-label=move || i18n.t("settings.title", "Settings")
                        on:click=move |_| set_settings_open.set(true)
                    >
                        {svg_icon(IC_SETTINGS, 15, "currentColor")}
                    </button>

                    <button
                        type="button"
                        class="rail-btn chrome-in-menu"
                        title=move || i18n.t("nav.toggle_theme", "Toggle Dark / Light theme")
                        on:click=move |_| set_theme.update(|t| {
                            let eff = resolve_effective_theme(t);
                            *t = if eff == "dark" { "light".to_string() } else { "dark".to_string() };
                        })
                    >
                        {move || if resolve_effective_theme(&theme.get()) == "dark" {
                            svg_icon(IC_SUN, 15, "currentColor")
                        } else {
                            svg_icon(IC_MOON, 15, "currentColor")
                        }}
                    </button>
                </div>
            </header>

            // Crash Recovery Banner (if a prior unsaved session exists and recovery is enabled)
            <Show when=move || home_prefs.get().restore_session && !recoverable_session.get().is_empty() && tabs.get().is_empty()>
                <div style="display:flex;align-items:center;justify-content:space-between;padding:8px 16px;background:rgba(59,130,246,0.14);border-bottom:1px solid rgba(59,130,246,0.35);font-size:13px">
                    <span>
                        {move || i18n.tf(
                            "recovery.message",
                            "Recovered previous session ({count} document tab(s)). Would you like to restore?",
                            &[("count", &recoverable_session.get().len().to_string())],
                        )}
                    </span>
                    <div style="display:flex;gap:8px">
                        <button
                            type="button"
                            class="btn btn-primary"
                            on:click=move |_| {
                                let saved = recoverable_session.get_untracked();
                                set_recoverable_session.set(Vec::new());
                                restoring_session.set_value(saved.clone());
                                for item in saved {
                                    open_path_with_tool(item.working_path, None);
                                }
                            }
                        >
                            {move || i18n.t("recovery.restore", "Restore Session")}
                        </button>
                        <button
                            type="button"
                            class="btn"
                            on:click=move |_| {
                                set_recoverable_session.set(Vec::new());
                                storage_remove(SESSION_STORAGE_KEY);
                            }
                        >
                            {move || i18n.t("recovery.dismiss", "Dismiss")}
                        </button>
                    </div>
                </div>
            </Show>

            // Main Active View (direct flex child matching styles.css)
            <div class="app-main-stage" style="flex:1;min-height:0;display:flex;flex-direction:column;overflow:hidden">
                {move || match active_view.get() {
                    ActiveView::Home => view! {
                        <HomeView
                            recent_files=recent_files
                            recent_thumbs=recent_thumbs
                            is_default_pdf_app=is_default_pdf_app
                            pinned_tools=pinned_tools
                            home_prefs=home_prefs
                            on_open_file=open_file_dialog
                            on_open_path=open_path_cb
                            on_open_spaces=Callback::new(move |_| set_active_tab_id.set("spaces".to_string()))
                            on_open_all_tools=Callback::new(move |_| set_active_tab_id.set("all_tools".to_string()))
                            on_open_settings=Callback::new(move |_| set_settings_open.set(true))
                            on_toggle_pin=toggle_pin_cb
                            on_set_pinned_tools=Callback::new(move |next: Vec<String>| set_pinned_tools.set(next))
                            on_update_home_prefs=Callback::new(move |next: HomePrefs| set_home_prefs.set(next))
                            on_select_tool=select_tool_from_dir
                            on_toggle_star=toggle_star_cb
                            on_remove_recent=remove_recent_cb
                            on_clear_recent=clear_recents_cb
                            on_combine_files=combine_files_cb
                            on_images_to_pdf=images_to_pdf_cb
                            on_word_to_pdf=word_to_pdf_cb
                            on_scan_to_pdf=scan_to_pdf_cb
                            on_create_sample=create_sample_cb
                            on_create_template=create_template_cb
                            on_quick_action=quick_action_cb
                            on_set_default_app=set_default_app_cb
                            on_open_browser_guide=open_browser_guide_cb
                        />
                    }.into_any(),
                    ActiveView::AllTools => view! {
                        <AllToolsView
                            active_doc_name=active_doc_name
                            pinned_tools=pinned_tools
                            on_toggle_pin=toggle_pin_cb
                            on_select_tool=select_tool_from_dir
                            on_back=Callback::new(move |_| set_active_tab_id.set("home".to_string()))
                        />
                    }.into_any(),
                    ActiveView::Spaces => view! {
                        <PdfSpacesView
                            home_prefs=home_prefs
                            on_open_pdf=open_path_cb
                            on_status=set_status_msg
                        />
                    }.into_any(),
                    ActiveView::Doc => {
                        let initial = active_tab_signal
                            .get_untracked()
                            .or_else(|| last_doc_tab.get_value())
                            .or_else(|| tabs.with_untracked(|l| l.last().cloned()));
                        let Some(seed) = initial else {
                            return view! { <div /> }.into_any();
                        };
                        last_doc_tab.set_value(Some(seed.clone()));
                        let tab_sig = Signal::derive(move || {
                            if let Some(t) = active_tab_signal.get() {
                                last_doc_tab.set_value(Some(t.clone()));
                                t
                            } else {
                                last_doc_tab.get_value().unwrap_or_else(|| seed.clone())
                            }
                        });
                        view! {
                            <DocumentStudio
                                tab=tab_sig
                                ink=ink
                                on_commit_ink=commit_ink_cb
                                home_prefs=home_prefs
                                on_apply_edit=apply_edit_cb
                                on_signed=signed_cb
                                on_pending_order=pending_order_cb
                                on_undo=undo_cb
                                on_redo=redo_cb
                                on_save=save_cb
                                on_save_as=save_as_cb
                                on_open_path=open_path_cb
                                on_status=set_status_msg
                            />
                        }.into_any()
                    }
                }}
            </div>

            // Bottom Status Bar
            <footer class="status-bar">
                <span class=move || match status.get().kind {
                    StatusKind::Ok => "status-ok",
                    StatusKind::Err => "status-err",
                    StatusKind::Idle => "",
                }>
                    {move || {
                        let s = status.get().text;
                        if s != STATUS_READY {
                            s
                        } else if let Some((name, pages, size)) =
                            tabs.with(|list| {
                                current_doc_status(list, &active_tab_id.get())
                                    .map(|(n, p, z)| (n.to_string(), p, z))
                            })
                        {
                            i18n.tf(
                                "status.current",
                                "{name} ({pages} pages \u{00b7} {size})",
                                &[
                                    ("name", name.as_str()),
                                    ("pages", &pages.to_string()),
                                    ("size", &format_bytes(size)),
                                ],
                            )
                        } else {
                            i18n.t("status.ready", "Ready")
                        }
                    }}
                </span>
                <span>
                    <button
                        type="button"
                        style="background:none;border:none;color:inherit;font:inherit;cursor:pointer;padding:0;text-decoration:underline;text-decoration-color:transparent"
                        on:click=move |_| run_update_check.run(())
                        title=move || i18n.t("menu.check_updates", "Check for Updates...")
                    >
                        {move || {
                            if let Some(ver) = update_available_badge.get() {
                                i18n.tf(
                                    "footer.version_update",
                                    "Paperbat {current} (v{latest} available)",
                                    &[("current", env!("CARGO_PKG_VERSION")), ("latest", &ver)],
                                )
                            } else {
                                format!("Paperbat {}", env!("CARGO_PKG_VERSION"))
                            }
                        }}
                    </button>
                </span>
            </footer>

            // Native OS Drag-and-Drop Overlay
            <Show when=move || drag_hover.get()>
                <div class="dropzone-overlay">
                    <div class="dropzone-card">
                        {svg_icon(IC_UPLOAD, 42, "#e5484d")}
                        <h3>{move || i18n.t("drop.title", "Drop PDFs, Word (.docx), or Images Anywhere")}</h3>
                        <p>{move || i18n.t("drop.subtitle", "PDF and Word documents open in a new tab · PNG, JPEG, and WebP convert to PDF")}</p>
                    </div>
                </div>
            </Show>

            // Ctrl+K Command Palette Modal
            <Show when=move || palette_open.get()>
                <div class="modal-backdrop" on:click=move |_| set_palette_open.set(false)>
                    <div class="modal" style="max-width:580px;width:92%" on:click=move |e| e.stop_propagation()>
                        <div style="display:flex;align-items:center;gap:10px;padding-bottom:12px;border-bottom:1px solid var(--border)">
                            {svg_icon(IC_SEARCH, 16, "#94a3b8")}
                            <input
                                type="text"
                                autofocus=true
                                placeholder=move || i18n.t("palette.placeholder", "Type a command or tool (e.g. export, preflight, organize, dark)...")
                                prop:value=move || palette_query.get()
                                on:input=move |ev| {
                                    set_palette_query.set(event_target_value(&ev));
                                    set_palette_index.set(0);
                                    if let Some(list) = palette_list_ref.get_untracked() {
                                        list.set_scroll_top(0);
                                    }
                                }
                                on:keydown=move |ev: web_sys::KeyboardEvent| {
                                    let len = palette_filtered.with_untracked(Vec::len);
                                    match ev.key().as_str() {
                                        "ArrowDown" | "ArrowUp" => {
                                            ev.prevent_default();
                                            ev.stop_propagation();
                                            let delta = if ev.key() == "ArrowDown" { 1 } else { -1 };
                                            let next = palette_move(
                                                palette_clamp(palette_index.get_untracked(), len),
                                                len,
                                                delta,
                                            );
                                            set_palette_index.set(next);
                                            scroll_palette_item(palette_list_ref, next);
                                        }
                                        "Enter" => {
                                            ev.prevent_default();
                                            ev.stop_propagation();
                                            let selected = palette_clamp(
                                                palette_index.get_untracked(),
                                                len,
                                            );
                                            if let Some(entry) =
                                                palette_filtered.with_untracked(|list| {
                                                    list.get(selected).map(|e| e.id)
                                                })
                                            {
                                                run_command(entry);
                                            }
                                        }
                                        "Escape" => {
                                            ev.prevent_default();
                                            ev.stop_propagation();
                                            set_palette_open.set(false);
                                        }
                                        _ => {}
                                    }
                                }
                                style="flex:1;background:transparent;border:none;outline:none;color:var(--text);font-size:15px"
                            />
                            <kbd>"Esc"</kbd>
                        </div>
                        <div
                            node_ref=palette_list_ref
                            role="listbox"
                            style="max-height:360px;overflow-y:auto;margin-top:8px;display:flex;flex-direction:column;gap:4px"
                        >
                            {move || {
                                let entries = palette_filtered.get();
                                if entries.is_empty() {
                                    let q = palette_query.get();
                                    return view! {
                                        <div style="padding:14px 12px;font-size:13px;color:var(--text-muted)">
                                            {i18n.tf(
                                                "tools.empty_title",
                                                "No tools match \u{201c}{query}\u{201d}",
                                                &[("query", q.trim())],
                                            )}
                                        </div>
                                    }
                                    .into_any();
                                }
                                let selected = palette_clamp(palette_index.get(), entries.len());
                                entries
                                    .into_iter()
                                    .enumerate()
                                    .map(|(idx, entry)| {
                                        let id = entry.id;
                                        view! {
                                            <button
                                                type="button"
                                                id=format!("palette-item-{idx}")
                                                role="option"
                                                aria-selected=if idx == selected { "true" } else { "false" }
                                                class=if idx == selected { "tool-row active" } else { "tool-row" }
                                                style="display:flex;justify-content:space-between;align-items:center;padding:10px 12px;border-radius:8px"
                                                on:mouseenter=move |_| set_palette_index.set(idx)
                                                on:click=move |_| run_command(id)
                                            >
                                                <div style="text-align:start">
                                                    <div style="font-weight:600;font-size:13px">{entry.title}</div>
                                                    <div style="font-size:11px;color:var(--text-muted)">{entry.subtitle}</div>
                                                </div>
                                                <span style="font-size:11px;padding:2px 8px;border-radius:999px;background:var(--bg-card);border:1px solid var(--border);color:var(--text-muted)">
                                                    {entry.badge}
                                                </span>
                                            </button>
                                        }
                                    })
                                    .collect_view()
                                    .into_any()
                            }}
                        </div>
                        <div style="display:flex;gap:14px;padding-top:10px;margin-top:8px;border-top:1px solid var(--border);font-size:11px;color:var(--text-muted)">
                            <span><kbd>"\u{2191}\u{2193}"</kbd></span>
                            <span><kbd>"Enter"</kbd></span>
                            <span><kbd>"Esc"</kbd></span>
                        </div>
                    </div>
                </div>
            </Show>

            // Keyboard Shortcuts Cheat Sheet Modal
            <Show when=move || shortcuts_open.get()>
                <div class="modal-backdrop" on:click=move |_| set_shortcuts_open.set(false)>
                    <div class="modal" style="max-width:540px;width:92%" on:click=move |e| e.stop_propagation()>
                        <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:14px">
                            <h3 style="margin:0">{move || i18n.t("shortcuts.title", "Keyboard Shortcuts")}</h3>
                            <button type="button" class="mini-btn" on:click=move |_| set_shortcuts_open.set(false)>
                                {svg_icon(IC_X, 15, "currentColor")}
                            </button>
                        </div>
                        <div style="display:grid;grid-template-columns:1fr 1fr;gap:8px 18px;font-size:13px">
                            <div><kbd>{crate::i18n::shortcut("Ctrl+K")}</kbd>" "{move || i18n.t("shortcuts.palette", "Command Palette")}</div>
                            <div><kbd>{crate::i18n::shortcut("Ctrl+O")}</kbd>" "{move || i18n.t("shortcuts.open", "Open PDF")}</div>
                            <div><kbd>{crate::i18n::shortcut("Ctrl+S")}</kbd>" / "<kbd>{crate::i18n::shortcut("Ctrl+Shift+S")}</kbd>" "{move || i18n.t("shortcuts.save", "Save / As")}</div>
                            <div><kbd>{crate::i18n::shortcut("Ctrl+Z")}</kbd>" / "<kbd>{crate::i18n::shortcut("Ctrl+Y")}</kbd>" "{move || i18n.t("shortcuts.undo_redo", "Undo / Redo")}</div>
                            <div><kbd>{crate::i18n::shortcut("Ctrl+F")}</kbd>" "{move || i18n.t("shortcuts.find", "Find in PDF")}</div>
                            <div><kbd>{crate::i18n::shortcut("Ctrl+D")}</kbd>" "{move || i18n.t("shortcuts.properties", "Edit Properties")}</div>
                            <div><kbd>{crate::i18n::shortcut("Ctrl+P")}</kbd>" "{move || i18n.t("shortcuts.print", "Print PDF")}</div>
                            <div><kbd>"F11"</kbd>" / "<kbd>{crate::i18n::shortcut("Ctrl+L")}</kbd>" "{move || i18n.t("shortcuts.present", "Presentation Mode")}</div>
                            <div><kbd>{crate::i18n::shortcut("Ctrl+0")}</kbd>" / "<kbd>"1"</kbd>" / "<kbd>"2"</kbd>" "{move || i18n.t("shortcuts.fit", "Fit / 100% / Width")}</div>
                            <div><kbd>"Pinch"</kbd>" / "<kbd>{crate::i18n::shortcut("Ctrl+Wheel")}</kbd>" "{move || i18n.t("shortcuts.zoom", "Smooth Zoom")}</div>
                            <div><kbd>"↑ ↓ ← →"</kbd>" / "<kbd>"Space"</kbd>" "{move || i18n.t("shortcuts.scroll", "Scroll & Slides")}</div>
                            <div><kbd>{crate::i18n::shortcut("Ctrl+Shift+±")}</kbd>" "{move || i18n.t("shortcuts.rotate", "Rotate CW / CCW")}</div>
                            <div><kbd>"V"</kbd>" / "<kbd>"H"</kbd>" / "<kbd>"E"</kbd>" "{move || i18n.t("shortcuts.modes", "Select / Hand / Edit")}</div>
                            <div><kbd>"T"</kbd>" / "<kbd>"U"</kbd>" / "<kbd>"S"</kbd>" / "<kbd>"D"</kbd>" "{move || i18n.t("shortcuts.annotate", "Annotate")}</div>
                            <div><kbd>"F4"</kbd>" / "<kbd>"F8"</kbd>" "{move || i18n.t("shortcuts.sidebars", "Toggle Sidebars")}</div>
                            <div><kbd>{crate::i18n::shortcut("Ctrl+W")}</kbd>" / "<kbd>"?"</kbd>" "{move || i18n.t("shortcuts.close_help", "Close Tab / Help")}</div>
                        </div>
                    </div>
                </div>
            </Show>

            // Settings Modal
            <Show when=move || settings_open.get()>
                <SettingsModal
                    desktop_settings=desktop_settings
                    home_prefs=home_prefs
                    theme_mode=theme
                    auto_check_updates=auto_check_updates
                    is_default_pdf_app=is_default_pdf_app
                    on_save_desktop_settings=save_desktop_settings_cb
                    on_update_home_prefs=Callback::new(move |next: HomePrefs| set_home_prefs.set(next))
                    on_set_theme_mode=Callback::new(move |mode: String| set_theme.set(mode))
                    on_set_auto_update=Callback::new(move |checked: bool| {
                        set_auto_check_updates.set(checked);
                        storage_set(AUTO_UPDATE_KEY, if checked { "true" } else { "false" });
                    })
                    on_check_updates=run_update_check
                    on_set_default_app=set_default_app_cb
                    on_open_browser_guide=open_browser_guide_cb
                    on_load_lang_file=Callback::new(move |_| {
                        if let Some(el) = locale_input_ref.get_untracked() {
                            el.set_value("");
                            el.click();
                        }
                    })
                    on_reset_home=Callback::new(move |_| {
                        set_home_prefs.set(HomePrefs::default());
                        set_pinned_tools.set(default_pinned_vec());
                    })
                    on_reset_all_prefs=Callback::new(move |_| {
                        set_home_prefs.set(HomePrefs::default());
                        set_pinned_tools.set(default_pinned_vec());
                        set_theme.set("system".to_string());
                        set_auto_check_updates.set(true);
                        storage_set(AUTO_UPDATE_KEY, "true");
                        for key in [
                            "paperbat.studio.left_w",
                            "paperbat.studio.right_w",
                            "paperbat.home.sidebar_w",
                            "paperbat.studio.edit_dock",
                            "paperbat.studio.custom_highlight_hex",
                            "paperbat.comments.font_size",
                            "paperbat.comments.box_size",
                            "paperbat.comments.blink",
                            "paperbat.comments.icon_style",
                            "paperbat.studio.pen_used",
                        ] {
                            tauri_api::storage_remove(key);
                        }
                        set_status_msg.run((
                            StatusKind::Ok,
                            i18n.t("settings.reset_all_done", "All preferences reset to defaults."),
                        ));
                    })
                    on_clear_recent=clear_recents_cb
                    on_close=Callback::new(move |_| set_settings_open.set(false))
                />
            </Show>

            // Custom Right-Side Floating Update Notification Card
            <Show when=move || {
                !update_modal_open.get()
                    && !update_toast_dismissed.get()
                    && update_info.with(|opt| opt.as_ref().is_some_and(|i| i.update_available))
            }>
                {move || {
                    let Some(info) = update_info.get() else {
                        return ().into_any();
                    };
                    if !info.update_available {
                        return ().into_any();
                    }
                    let cur_v = info.current_version.clone();
                    let new_v = info.latest_version.clone();
                    let release_url = info.release_url.clone();
                    let can_auto = info.can_auto_install;
                    let asset_n = info.asset_name.clone();
                    let asset_u = info.asset_url.clone();
                    let highlights = if home_prefs.get().show_update_notes_preview {
                        extract_release_highlights(&info.release_notes, 3)
                    } else {
                        Vec::new()
                    };
                    let has_highlights = !highlights.is_empty();
                    view! {
                        <aside class="update-toast" role="status" aria-live="polite">
                            <div class="update-toast-accent" />
                            <div class="update-toast-header">
                                <div class="update-toast-icon">
                                    {svg_icon(IC_DOWNLOAD, 16, "currentColor")}
                                </div>
                                <div class="update-toast-titles">
                                    <strong>{move || i18n.t("updates.toast_title", "New Paperbat Update Ready")}</strong>
                                    <span class="update-toast-version">
                                        {format!("v{cur_v} -> v{new_v}")}
                                    </span>
                                </div>
                                <button
                                    type="button"
                                    class="mini-btn"
                                    aria-label=move || i18n.t("common.close", "Close")
                                    disabled=move || update_installing.get()
                                    on:click=move |_| set_update_toast_dismissed.set(true)
                                >
                                    {svg_icon(IC_X, 14, "currentColor")}
                                </button>
                            </div>

                            <Show when=move || has_highlights>
                                <ul class="update-toast-notes">
                                    {highlights
                                        .clone()
                                        .into_iter()
                                        .map(|line| view! { <li>{line}</li> })
                                        .collect_view()}
                                </ul>
                            </Show>

                            <div class="update-toast-trust">
                                {svg_icon(IC_SHIELD, 12, "currentColor")}
                                <span>{move || i18n.t("updates.toast_trust", "Verified with SHA-256 before restarting.")}</span>
                            </div>

                            {move || update_progress.get().map(|p| {
                                let pct = p
                                    .total
                                    .filter(|&t| t > 0)
                                    .map(|t| ((p.downloaded as f64 / t as f64) * 100.0).min(100.0))
                                    .unwrap_or(0.0);
                                let label = match p.stage.as_str() {
                                    "verifying_manifest" => i18n.t("updates.verifying", "Fetching SHA256SUMS.txt..."),
                                    "verified" => i18n.t("updates.verified", "Checksum verified. Starting update..."),
                                    _ => format!(
                                        "{:.0}% · {} / {}",
                                        pct,
                                        format_bytes(p.downloaded),
                                        p.total.map(format_bytes).unwrap_or_else(|| "?".to_string()),
                                    ),
                                };
                                view! {
                                    <div class="update-toast-progress">
                                        <div class="update-toast-track">
                                            <div class="update-toast-fill" style=format!("width:{pct:.1}%") />
                                        </div>
                                        <span>{label}</span>
                                    </div>
                                }
                            })}

                            <Show when=move || can_auto && tabs.with(|l| l.iter().any(blocks_update))>
                                <div class="update-toast-warn">
                                    {move || i18n.t("updates.toast_unsaved", "Save open changes before restarting to update.")}
                                </div>
                            </Show>

                            {move || update_error.get().map(|err| view! {
                                <div class="update-toast-error">{err}</div>
                            })}

                            <div class="update-toast-actions">
                                {if can_auto && let (Some(an), Some(au)) = (asset_n, asset_u) {
                                    let v_go = new_v.clone();
                                    view! {
                                        <button
                                            type="button"
                                            class="btn btn-sm btn-primary"
                                            disabled=move || {
                                                update_installing.get()
                                                    || tabs.with(|l| l.iter().any(blocks_update))
                                            }
                                            on:click=move |_| {
                                                start_in_app_update.run((v_go.clone(), an.clone(), au.clone()));
                                            }
                                        >
                                            {svg_icon(IC_DOWNLOAD, 13, "currentColor")}
                                            <span>{move || {
                                                if update_installing.get() {
                                                    i18n.t("updates.installing", "Updating...")
                                                } else {
                                                    i18n.t("updates.install", "Update & Restart")
                                                }
                                            }}</span>
                                        </button>
                                    }.into_any()
                                } else {
                                    let u_open = release_url.clone();
                                    view! {
                                        <button
                                            type="button"
                                            class="btn btn-sm btn-primary"
                                            on:click=move |_| {
                                                let u = u_open.clone();
                                                wasm_bindgen_futures::spawn_local(async move {
                                                    let _ = tauri_api::open_external_url(&u).await;
                                                });
                                            }
                                        >
                                            {i18n.t("updates.download_release", "Download Release")}
                                        </button>
                                    }.into_any()
                                }}
                                <button
                                    type="button"
                                    class="btn btn-sm"
                                    on:click=move |_| set_update_modal_open.set(true)
                                >
                                    {i18n.t("updates.details", "Details")}
                                </button>
                                <button
                                    type="button"
                                    class="btn btn-sm"
                                    disabled=move || update_installing.get()
                                    on:click=move |_| set_update_toast_dismissed.set(true)
                                >
                                    {i18n.t("updates.later", "Later")}
                                </button>
                            </div>
                        </aside>
                    }.into_any()
                }}
            </Show>

            // Unsaved Changes on Window Close / Quit Modal
            <Show when=move || quit_confirm_open.get()>
                <div class="modal-backdrop" on:click=move |_| set_quit_confirm_open.set(false)>
                    <div class="modal" style="max-width:440px;width:92%" on:click=move |e| e.stop_propagation()>
                        <div class="modal-header">
                            <h3>{move || i18n.t("dialog.unsaved.title", "Unsaved Changes")}</h3>
                            <button type="button" class="mini-btn" on:click=move |_| set_quit_confirm_open.set(false)>
                                {svg_icon(IC_X, 15, "currentColor")}
                            </button>
                        </div>
                        <p style="font-size:13px;color:var(--text-muted);line-height:1.45">
                            {move || i18n.t("dialog.quit_unsaved.body", "You have unsaved edits in open documents. Save all before quitting?")}
                        </p>
                        <div class="modal-actions">
                            <button type="button" class="btn" on:click=move |_| set_quit_confirm_open.set(false)>
                                {move || i18n.t("common.cancel", "Cancel")}
                            </button>
                            <button
                                type="button"
                                class="btn btn-danger"
                                on:click=move |_| {
                                    set_quit_confirm_open.set(false);
                                    wasm_bindgen_futures::spawn_local(async {
                                        let _ = tauri_api::quit_app().await;
                                    });
                                }
                            >
                                {move || i18n.t("dialog.quit_unsaved.discard", "Discard & Quit")}
                            </button>
                            <button
                                type="button"
                                class="btn btn-primary"
                                on:click=move |_| save_all_and_quit()
                            >
                                {move || i18n.t("dialog.quit_unsaved.save_quit", "Save All & Quit")}
                            </button>
                        </div>
                    </div>
                </div>
            </Show>

            // Unsaved Tab Close Confirmation Modal
            <Show when=move || pending_close_tab.with(Option::is_some)>
                <div class="modal-backdrop" on:click=move |_| set_pending_close_tab.set(None)>
                    <div class="modal" style="max-width:440px;width:92%" on:click=move |e| e.stop_propagation()>
                        <div class="modal-header">
                            <h3>{move || i18n.t("dialog.unsaved.title", "Unsaved Changes")}</h3>
                            <button type="button" class="mini-btn" on:click=move |_| set_pending_close_tab.set(None)>
                                {svg_icon(IC_X, 15, "currentColor")}
                            </button>
                        </div>
                        <p style="font-size:13px;color:var(--text-muted);line-height:1.45">
                            {move || i18n.t("dialog.unsaved.body", "This document has unsaved edits. Save before closing?")}
                        </p>
                        <div class="modal-actions">
                            <button type="button" class="btn" on:click=move |_| set_pending_close_tab.set(None)>
                                {move || i18n.t("common.cancel", "Cancel")}
                            </button>
                            <button
                                type="button"
                                class="btn btn-danger"
                                on:click=move |_| {
                                    if let Some(id) = pending_close_tab.get_untracked() {
                                        set_pending_close_tab.set(None);
                                        force_close_tab(id);
                                    }
                                }
                            >
                                {move || i18n.t("dialog.unsaved.discard", "Discard Changes")}
                            </button>
                            <button
                                type="button"
                                class="btn btn-primary"
                                on:click=move |_| {
                                    if let Some(id) = pending_close_tab.get_untracked() {
                                        save_and_close_tab(id);
                                    }
                                }
                            >
                                {move || i18n.t("dialog.unsaved.save_close", "Save & Close")}
                            </button>
                        </div>
                    </div>
                </div>
            </Show>

            // Encrypted PDF Password Prompt Modal
            <Show when=move || pending_unlock.with(Option::is_some)>
                <div class="modal-backdrop" on:click=move |_| set_pending_unlock.set(None)>
                    <div class="modal" style="max-width:420px;width:92%" on:click=move |e| e.stop_propagation()>
                        <div class="modal-header">
                            <h3>{move || i18n.t("dialog.unlock.title", "Password Required")}</h3>
                            <button type="button" class="mini-btn" on:click=move |_| set_pending_unlock.set(None)>
                                {svg_icon(IC_X, 15, "currentColor")}
                            </button>
                        </div>
                        <p style="font-size:13px;color:var(--text-muted);line-height:1.45">
                            {move || i18n.t("dialog.unlock.body", "This PDF is encrypted. Enter its password to open it.")}
                        </p>
                        <form
                            on:submit=move |ev: leptos::ev::SubmitEvent| {
                                ev.prevent_default();
                                submit_unlock();
                            }
                            style="display:flex;flex-direction:column;gap:10px;margin-top:8px"
                        >
                            <input
                                type="password"
                                class="input"
                                autofocus=true
                                placeholder=move || i18n.t("studio.password_ph", "Enter password…")
                                prop:value=move || unlock_password.get()
                                on:input=move |ev| set_unlock_password.set(event_target_value(&ev))
                            />
                            {move || unlock_error.get().map(|err| view! {
                                <div style="font-size:12px;color:var(--danger)">{err}</div>
                            })}
                            <div class="modal-actions">
                                <button type="button" class="btn" on:click=move |_| set_pending_unlock.set(None)>
                                    {move || i18n.t("common.cancel", "Cancel")}
                                </button>
                                <button
                                    type="submit"
                                    class="btn btn-primary"
                                    disabled=move || unlock_busy.get() || unlock_password.get().is_empty()
                                >
                                    {move || i18n.t("dialog.unlock.open", "Unlock & Open")}
                                </button>
                            </div>
                        </form>
                    </div>
                </div>
            </Show>

            // Opt-in GitHub Releases Updater Modal
            <Show when=move || update_modal_open.get()>
                <div class="modal-backdrop" on:click=move |_| {
                    if !update_installing.get_untracked() {
                        set_update_modal_open.set(false);
                    }
                }>
                    <div class="modal" style="max-width:480px;width:92%" on:click=move |e| e.stop_propagation()>
                        <div class="modal-header">
                            <h3>{move || i18n.t("updates.title", "Check for Updates")}</h3>
                            <button
                                type="button"
                                class="mini-btn"
                                disabled=move || update_installing.get()
                                on:click=move |_| set_update_modal_open.set(false)
                            >
                                {svg_icon(IC_X, 15, "currentColor")}
                            </button>
                        </div>

                        <div style="display:flex;flex-direction:column;gap:10px;font-size:13px">
                            <div>
                                {move || i18n.tf(
                                    "updates.current",
                                    "Installed version: v{version}",
                                    &[("version", env!("CARGO_PKG_VERSION"))],
                                )}
                            </div>

                            {move || if update_checking.get() {
                                view! { <p style="color:var(--text-muted)">{i18n.t("updates.checking", "Checking GitHub Releases...")}</p> }.into_any()
                            } else if let Some(err) = update_error.get() {
                                view! { <p style="color:var(--danger)">{err}</p> }.into_any()
                            } else if let Some(info) = update_info.get() {
                                let url_open = info.release_url.clone();
                                let can_auto = info.can_auto_install;
                                let ver = info.latest_version.clone();
                                let asset_n = info.asset_name.clone();
                                let asset_u = info.asset_url.clone();
                                view! {
                                    <>
                                        {if info.update_available {
                                            view! {
                                                <div style="color:#4ade80;font-weight:600">
                                                    {i18n.tf("updates.available", "Update available: v{version}", &[("version", &info.latest_version)])}
                                                </div>
                                            }.into_any()
                                        } else {
                                            view! {
                                                <div style="color:var(--text-muted)">
                                                    {i18n.t("updates.up_to_date", "You are on the latest release.")}
                                                </div>
                                            }.into_any()
                                        }}

                                        {(!info.release_notes.trim().is_empty()).then(|| view! {
                                            <pre style="max-height:150px;overflow:auto;padding:8px;border-radius:6px;background:var(--bg-input);border:1px solid var(--border);font-size:11.5px;white-space:pre-wrap">
                                                {info.release_notes}
                                            </pre>
                                        })}

                                        {move || update_progress.get().map(|p| {
                                            let pct = p.total.filter(|&t| t > 0).map(|t| ((p.downloaded as f64 / t as f64) * 100.0).min(100.0)).unwrap_or(0.0);
                                            let label = match p.stage.as_str() {
                                                "verifying_manifest" => i18n.t("updates.verifying", "Fetching SHA256SUMS.txt..."),
                                                "verified" => i18n.t("updates.verified", "Checksum verified. Starting update..."),
                                                _ => format!("{} / {}", format_bytes(p.downloaded), p.total.map(format_bytes).unwrap_or_else(|| "?".to_string())),
                                            };
                                            view! {
                                                <div style="display:flex;flex-direction:column;gap:4px">
                                                    <div style="height:6px;border-radius:99px;background:var(--bg-input);overflow:hidden">
                                                        <div style=format!("height:100%;width:{pct:.1}%;background:var(--blue)") />
                                                    </div>
                                                    <span style="font-size:11px;color:var(--text-muted)">{label}</span>
                                                </div>
                                            }
                                        })}

                                        <Show when=move || can_auto && tabs.with(|l| l.iter().any(blocks_update))>
                                            <p style="color:#f59e0b;margin:0">
                                                {move || i18n.tf(
                                                    "updates.save_first",
                                                    "Save or close these documents before updating: {files}",
                                                    &[("files", &tabs.with(|l| {
                                                        l.iter()
                                                            .filter(|t| blocks_update(t))
                                                            .map(|t| t.meta.file_name.clone())
                                                            .collect::<Vec<_>>()
                                                            .join(", ")
                                                    }))],
                                                )}
                                            </p>
                                        </Show>

                                        <div class="modal-actions" style="flex-wrap:wrap">
                                            <button
                                                type="button"
                                                class="btn"
                                                on:click=move |_| {
                                                    let u = url_open.clone();
                                                    wasm_bindgen_futures::spawn_local(async move {
                                                        let _ = tauri_api::open_external_url(&u).await;
                                                    });
                                                }
                                            >
                                                {i18n.t("updates.open_github", "View on GitHub")}
                                            </button>
                                            <button
                                                type="button"
                                                class="btn"
                                                disabled=move || update_installing.get()
                                                on:click=move |_| run_update_check.run(())
                                            >
                                                {i18n.t("updates.recheck", "Check Again")}
                                            </button>
                                            {if can_auto && let (Some(an), Some(au)) = (asset_n, asset_u) {
                                                view! {
                                                    <button
                                                        type="button"
                                                        class="btn btn-primary"
                                                        disabled=move || {
                                                            update_installing.get()
                                                                || tabs.with(|l| l.iter().any(blocks_update))
                                                        }
                                                        on:click=move |_| {
                                                            start_in_app_update.run((ver.clone(), an.clone(), au.clone()));
                                                        }
                                                    >
                                                        {i18n.t("updates.install", "Update & Restart")}
                                                    </button>
                                                }.into_any()
                                            } else {
                                                ().into_any()
                                            }}
                                        </div>
                                    </>
                                }.into_any()
                            } else {
                                ().into_any()
                            }}

                            <label style="display:flex;align-items:center;gap:8px;font-size:12px;color:var(--text-muted);padding-top:6px;border-top:1px solid var(--border-subtle);cursor:pointer">
                                <input
                                    type="checkbox"
                                    prop:checked=move || auto_check_updates.get()
                                    on:change=move |ev| {
                                        let input = event_target::<web_sys::HtmlInputElement>(&ev);
                                        let checked = input.checked();
                                        set_auto_check_updates.set(checked);
                                        storage_set(AUTO_UPDATE_KEY, if checked { "true" } else { "false" });
                                    }
                                />
                                <span>{move || i18n.t("updates.auto_opt_in", "Automatically check for updates when online")}</span>
                            </label>
                        </div>
                    </div>
                </div>
            </Show>

            // Open PDFs from Chrome, Edge & Firefox Guide Modal
            <Show when=move || browser_guide_open.get()>
                <div class="modal-backdrop" on:click=move |_| set_browser_guide_open.set(false)>
                    <div class="modal" style="max-width:540px;width:92%" on:click=move |e| e.stop_propagation()>
                        <div class="modal-header">
                            <h3>{move || i18n.t("browser_guide.title", "Open Web PDFs in Paperbat")}</h3>
                            <button type="button" class="mini-btn" on:click=move |_| set_browser_guide_open.set(false)>
                                {svg_icon(IC_X, 15, "currentColor")}
                            </button>
                        </div>
                        <div style="display:flex;flex-direction:column;gap:12px;font-size:12.5px;line-height:1.5">
                            <div class="guide-step-card">
                                <div style="display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap">
                                    <strong>{move || i18n.t("browser_guide.step1", "1. Set Paperbat as your default PDF app")}</strong>
                                    <Show when=move || is_default_pdf_app.get()>
                                        <span class="sig-badge ok">{move || i18n.t("home.default_app.active", "Active")}</span>
                                    </Show>
                                </div>
                                <p style="color:var(--text-muted);margin:4px 0 8px">
                                    {move || i18n.t("browser_guide.step1_desc", "Windows 11/10 protects .pdf defaults in System Settings. Click below to jump directly to Paperbat.")}
                                </p>
                                <button type="button" class="btn btn-primary btn-sm" on:click=move |_| set_default_app_cb.run(())>
                                    {move || i18n.t("home.default_app.btn", "Set as Default PDF App")}
                                </button>
                            </div>

                            <div class="guide-step-card">
                                <strong>{move || i18n.t("browser_guide.step2", "2. Hand off PDFs from your browser (zero extension)")}</strong>
                                <div class="guide-browser-row">
                                    <div>
                                        <strong>"Chrome"</strong>
                                        <div style="font-size:11.5px;color:var(--text-muted)">
                                            {move || i18n.t("browser_guide.chrome", "Choose Download PDFs, then enable Always open files of this type.")}
                                        </div>
                                    </div>
                                    <button type="button" class="btn btn-sm" on:click=move |_| {
                                        copy_str_clipboard("chrome://settings/content/pdfDocuments");
                                        set_status.set(StatusMsg { kind: StatusKind::Ok, text: i18n.t("browser_guide.copied", "Copied settings URL") });
                                    }>{move || i18n.t("browser_guide.copy_url", "Copy URL")}</button>
                                </div>
                                <div class="guide-browser-row">
                                    <div>
                                        <strong>"Edge"</strong>
                                        <div style="font-size:11.5px;color:var(--text-muted)">
                                            {move || i18n.t("browser_guide.edge", "Toggle Always download PDF files to open in Paperbat.")}
                                        </div>
                                    </div>
                                    <button type="button" class="btn btn-sm" on:click=move |_| {
                                        copy_str_clipboard("edge://settings/content/pdfDocuments");
                                        set_status.set(StatusMsg { kind: StatusKind::Ok, text: i18n.t("browser_guide.copied", "Copied settings URL") });
                                    }>{move || i18n.t("browser_guide.copy_url", "Copy URL")}</button>
                                </div>
                                <div class="guide-browser-row">
                                    <div>
                                        <strong>"Firefox"</strong>
                                        <div style="font-size:11.5px;color:var(--text-muted)">
                                            {move || i18n.t("browser_guide.firefox", "Under Applications -> PDF, select Use Paperbat.")}
                                        </div>
                                    </div>
                                    <button type="button" class="btn btn-sm" on:click=move |_| {
                                        copy_str_clipboard("about:preferences#general");
                                        set_status.set(StatusMsg { kind: StatusKind::Ok, text: i18n.t("browser_guide.copied", "Copied settings URL") });
                                    }>{move || i18n.t("browser_guide.copy_url", "Copy URL")}</button>
                                </div>
                            </div>
                        </div>
                        <div class="modal-actions">
                            <button type="button" class="btn btn-primary" on:click=move |_| set_browser_guide_open.set(false)>
                                {move || i18n.t("common.close", "Close")}
                            </button>
                        </div>
                    </div>
                </div>
            </Show>
        </div>
    }
}

#[cfg(test)]
mod palette_tests {
    use super::{palette_clamp, palette_move};

    #[test]
    fn move_down_and_up() {
        assert_eq!(palette_move(0, 5, 1), 1);
        assert_eq!(palette_move(3, 5, 1), 4);
        assert_eq!(palette_move(3, 5, -1), 2);
    }

    #[test]
    fn move_wraps_at_both_ends() {
        assert_eq!(palette_move(4, 5, 1), 0);
        assert_eq!(palette_move(0, 5, -1), 4);
    }

    #[test]
    fn move_in_empty_or_single_list() {
        assert_eq!(palette_move(0, 0, 1), 0);
        assert_eq!(palette_move(0, 0, -1), 0);
        assert_eq!(palette_move(0, 1, 1), 0);
        assert_eq!(palette_move(0, 1, -1), 0);
    }

    // Regression guard for the top Menu closing without running the
    // chosen item: the full-screen click-away layer must stack below
    // the dropdown menu, or it swallows every item click.
    #[test]
    fn clickaway_stacks_below_dropdown_menu() {
        fn z_index(css: &str, selector: &str) -> i64 {
            let block = css
                .split(selector)
                .nth(1)
                .unwrap_or_else(|| panic!("missing {selector} rule"));
            let value = block
                .lines()
                .map(str::trim_start)
                .find_map(|line| line.strip_prefix("z-index:"))
                .unwrap_or_else(|| panic!("missing z-index in {selector} rule"));
            value
                .trim()
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .collect::<String>()
                .parse()
                .unwrap_or_else(|_| panic!("unparseable z-index in {selector} rule"))
        }
        let css = include_str!("../styles.css");
        assert!(
            z_index(css, ".dropdown-clickaway {") < z_index(css, ".dropdown-menu {"),
            "click-away layer must stay below the dropdown menu"
        );
    }

    #[test]
    fn clamp_keeps_highlight_inside_shrunk_list() {
        assert_eq!(palette_clamp(3, 5), 3);
        assert_eq!(palette_clamp(9, 5), 4);
        assert_eq!(palette_clamp(9, 0), 0);
    }
}

#[cfg(test)]
mod status_bar_tests {
    use super::{
        STATUS_READY, current_doc_status, status_mentions_closed_doc, transient_status_ttl_ms,
    };
    use crate::tauri_api::PdfMetadata;
    use crate::types::{OpenTab, StatusKind};

    fn tab(id: &str, name: &str, pages: u32, size: u64) -> OpenTab {
        OpenTab {
            id: id.to_string(),
            custom_title: None,
            original_path: format!("/docs/{name}"),
            last_saved_path: None,
            pending_page_transforms: None,
            meta: PdfMetadata {
                file_name: name.to_string(),
                file_path: format!("/docs/{name}"),
                file_size_bytes: size,
                pdf_version: "1.7".to_string(),
                page_count: pages,
                encrypted: false,
                title: None,
                author: None,
                subject: None,
                creator: None,
                pages: Vec::new(),
            },
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            dirty: false,
            initial_tool: None,
            initial_tool_seq: 1,
        }
    }

    // Open: the bar describes the newly active document.
    // Switch: it describes the tab switched to, not the previous one.
    // Home/tools: no document is active, so it falls back to Ready.
    #[test]
    fn current_doc_follows_active_tab() {
        let tabs = vec![tab("t1", "a.pdf", 3, 1024), tab("t2", "b.pdf", 11, 2048)];
        assert_eq!(current_doc_status(&tabs, "t1"), Some(("a.pdf", 3, 1024)));
        assert_eq!(current_doc_status(&tabs, "t2"), Some(("b.pdf", 11, 2048)));
        assert_eq!(current_doc_status(&tabs, "home"), None);
        assert_eq!(current_doc_status(&tabs, "all_tools"), None);
        assert_eq!(current_doc_status(&[], "home"), None);
    }

    // Close: after the last document closes there is nothing current
    // left to describe, and a message naming the closed file is
    // recognised so it can be cleared instead of lingering.
    #[test]
    fn close_leaves_no_stale_document() {
        let mut tabs = vec![tab("t1", "report.pdf", 11, 64_860_000)];
        let opened = "Opened report.pdf (11 pages · 61.86 MB)";
        assert!(status_mentions_closed_doc(
            opened,
            "report.pdf",
            &["/docs/report.pdf"]
        ));
        tabs.retain(|t| t.id != "t1");
        assert_eq!(current_doc_status(&tabs, "home"), None);
        // A message about a different, still-open document is kept.
        assert!(!status_mentions_closed_doc(
            "Saved other.pdf",
            "report.pdf",
            &["/docs/report.pdf"]
        ));
        assert!(!status_mentions_closed_doc(STATUS_READY, "report.pdf", &[]));
    }

    // Save / error: transient messages expire back to the
    // current-document view; in-progress messages do not expire
    // underneath the operation that set them.
    #[test]
    fn transient_messages_expire_but_progress_does_not() {
        assert_eq!(transient_status_ttl_ms(&StatusKind::Ok), Some(5_000));
        assert_eq!(transient_status_ttl_ms(&StatusKind::Err), Some(12_000));
        assert_eq!(transient_status_ttl_ms(&StatusKind::Idle), None);
    }
}

#[cfg(test)]
mod tab_tests {
    use super::{custom_tab_title, insert_tab};
    use crate::tauri_api::PdfMetadata;
    use crate::types::{OpenTab, SavedSessionTab};

    fn tab(name: &str) -> OpenTab {
        OpenTab {
            id: name.to_string(),
            custom_title: None,
            original_path: format!("/docs/{name}"),
            last_saved_path: None,
            pending_page_transforms: None,
            meta: PdfMetadata {
                file_name: name.to_string(),
                file_path: format!("/docs/{name}"),
                file_size_bytes: 1,
                pdf_version: "1.7".to_string(),
                page_count: 1,
                encrypted: false,
                title: None,
                author: None,
                subject: None,
                creator: None,
                pages: Vec::new(),
            },
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            dirty: false,
            initial_tool: None,
            initial_tool_seq: 1,
        }
    }

    fn saved(name: &str, title: Option<&str>) -> SavedSessionTab {
        SavedSessionTab {
            original_path: format!("/docs/{name}"),
            working_path: format!("/docs/{name}"),
            file_name: name.to_string(),
            dirty: false,
            custom_title: title.map(str::to_string),
        }
    }

    #[test]
    fn blank_or_original_name_clears_the_custom_title() {
        assert_eq!(
            custom_tab_title("  Lease ", "a.pdf"),
            Some("Lease".to_string())
        );
        assert_eq!(custom_tab_title("   ", "a.pdf"), None);
        assert_eq!(custom_tab_title("a.pdf", "a.pdf"), None);
    }

    #[test]
    fn restored_tabs_keep_order_and_title_whatever_loads_first() {
        let session = [
            saved("a.pdf", None),
            saved("b.pdf", Some("Lease")),
            saved("c.pdf", None),
        ];
        let mut list = Vec::new();
        for name in ["c.pdf", "a.pdf", "b.pdf", "new.pdf"] {
            insert_tab(&mut list, tab(name), &session);
        }
        let ids: Vec<&str> = list.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["a.pdf", "b.pdf", "c.pdf", "new.pdf"]);
        assert_eq!(list[1].custom_title.as_deref(), Some("Lease"));
        assert_eq!(list[3].custom_title, None);
    }

    #[test]
    fn sessions_saved_before_titles_existed_still_load() {
        let raw = r#"[{"original_path":"/a.pdf","working_path":"/a.pdf","file_name":"a.pdf","dirty":false}]"#;
        let list: Vec<SavedSessionTab> = serde_json::from_str(raw).unwrap();
        assert_eq!(list[0].custom_title, None);
    }

    #[test]
    fn tab_has_unsaved_tracks_dirty_temp_paths_and_pending_page_order() {
        let mut t = tab("a.pdf");
        assert!(!super::tab_has_unsaved(&t));

        t.dirty = true;
        assert!(super::tab_has_unsaved(&t));
        t.dirty = false;

        t.original_path = "/tmp/paperbat-session-123/unlocked.pdf".to_string();
        assert!(super::tab_has_unsaved(&t));
        t.original_path = "/docs/a.pdf".to_string();

        t.pending_page_transforms = Some(vec![crate::tauri_api::PageTransform {
            source_page: 1,
            rotate_delta: 90,
        }]);
        assert!(super::tab_has_unsaved(&t));
    }

    #[test]
    fn dirty_after_save_and_undo_stack_rewrite_work() {
        let mut t = tab("a.pdf");
        assert!(!super::tab_is_dirty_for_path(&t, "/docs/a.pdf"));
        assert!(super::tab_is_dirty_for_path(&t, "/tmp/edit1.pdf"));

        t.last_saved_path = Some("/tmp/edit1.pdf".to_string());
        assert!(!super::tab_is_dirty_for_path(&t, "/tmp/edit1.pdf"));
        assert!(super::tab_is_dirty_for_path(&t, "/tmp/undo_orig.pdf"));

        let mut undo = vec!["/docs/a.pdf".to_string()];
        let mut redo = vec!["/docs/a.pdf".to_string()];
        super::rewrite_path_in_stacks(&mut undo, &mut redo, "/docs/a.pdf", "/tmp/undo_orig.pdf");
        assert_eq!(undo, vec!["/tmp/undo_orig.pdf".to_string()]);
        assert_eq!(redo, vec!["/tmp/undo_orig.pdf".to_string()]);
    }

    #[test]
    fn session_restore_recovers_original_path_and_dirty_flag() {
        let mut recovered = tab("working.pdf");
        recovered.original_path = "/tmp/paperbat-session-1/working.pdf".to_string();
        recovered.meta.file_path = "/tmp/paperbat-session-1/working.pdf".to_string();
        let session = [SavedSessionTab {
            original_path: "/docs/real.pdf".to_string(),
            working_path: "/tmp/paperbat-session-1/working.pdf".to_string(),
            file_name: "real.pdf".to_string(),
            dirty: true,
            custom_title: None,
        }];
        let mut list = Vec::new();
        insert_tab(&mut list, recovered, &session);
        assert_eq!(list[0].original_path, "/docs/real.pdf");
        assert!(list[0].dirty);
    }

    #[test]
    fn extract_release_highlights_cleans_markdown_and_caps_lines() {
        let notes = "## What's New\n\n- **Faster** rendering pipeline\n* Added `cite` CLI command\n---\n- Third highlight item\n- Fourth highlight ignored\n";
        let lines = super::extract_release_highlights(notes, 3);
        assert_eq!(
            lines,
            vec![
                "Faster rendering pipeline",
                "Added cite CLI command",
                "Third highlight item",
            ]
        );
        let long = format!("- {}", "a".repeat(140));
        let capped = super::extract_release_highlights(&long, 1);
        assert!(capped[0].ends_with("..."));
        assert!(capped[0].chars().count() <= 110);
    }
}
