use crate::i18n::{CUSTOM_CODE, use_i18n};
use crate::icons::*;
use crate::tauri_api::{self, DesktopSettings};
use crate::tool_registry::HomePrefs;
use leptos::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Appearance,
    Viewer,
    Reviewing,
    Measuring,
    PrintConvert,
    OcrSearch,
    UpdatesPrivacy,
}

fn read_storage_u32(key: &str, default: u32, min: u32, max: u32) -> u32 {
    tauri_api::storage_get(key)
        .and_then(|s| s.parse::<u32>().ok())
        .map(|v| v.clamp(min, max))
        .unwrap_or(default)
}

fn read_storage_bool(key: &str) -> bool {
    matches!(tauri_api::storage_get(key).as_deref(), Some("1" | "true"))
}

fn read_storage_str(key: &str, default: &str) -> String {
    tauri_api::storage_get(key)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default.to_string())
}

#[component]
pub fn SettingsModal(
    desktop_settings: ReadSignal<DesktopSettings>,
    home_prefs: ReadSignal<HomePrefs>,
    theme_mode: ReadSignal<String>,
    auto_check_updates: ReadSignal<bool>,
    is_default_pdf_app: ReadSignal<bool>,
    on_save_desktop_settings: Callback<DesktopSettings>,
    on_update_home_prefs: Callback<HomePrefs>,
    on_set_theme_mode: Callback<String>,
    on_set_auto_update: Callback<bool>,
    on_check_updates: Callback<()>,
    on_set_default_app: Callback<()>,
    on_open_browser_guide: Callback<()>,
    on_load_lang_file: Callback<()>,
    on_reset_home: Callback<()>,
    on_reset_all_prefs: Callback<()>,
    on_clear_recent: Callback<()>,
    on_close: Callback<()>,
) -> impl IntoView {
    let i18n = use_i18n();
    let (active_tab, set_active_tab) = signal(SettingsTab::General);

    // Local reactive mirrors for studio overrides stored directly in localStorage.
    let (edit_dock, set_edit_dock) = signal(read_storage_str("paperbat.studio.edit_dock", "top"));
    let (custom_hl_hex, set_custom_hl_hex) = signal(read_storage_str(
        "paperbat.studio.custom_highlight_hex",
        "#a855f7",
    ));
    let (note_icon_style, set_note_icon_style) =
        signal(read_storage_str("paperbat.comments.icon_style", "badge"));
    let (note_font_size, set_note_font_size) =
        signal(read_storage_u32("paperbat.comments.font_size", 12, 10, 24));
    let (note_box_size, set_note_box_size) =
        signal(read_storage_u32("paperbat.comments.box_size", 22, 14, 48));
    let (note_blink, set_note_blink) = signal(read_storage_bool("paperbat.comments.blink"));
    let (pen_palm_guard, set_pen_palm_guard) =
        signal(read_storage_bool("paperbat.studio.pen_used"));

    view! {
        <div class="modal-backdrop" on:click=move |_| on_close.run(())>
            <div
                class="modal settings-modal"
                role="dialog"
                aria-modal="true"
                aria-label=move || i18n.t("settings.title", "Preferences")
                on:click=move |ev: leptos::ev::MouseEvent| ev.stop_propagation()
            >
                <div class="modal-header">
                    <div style="display:flex;align-items:center;gap:8px">
                        {svg_icon(IC_SETTINGS, 17, "var(--crimson-text)")}
                        <h3 style="margin:0">{move || i18n.t("settings.title", "Preferences")}</h3>
                    </div>
                    <button
                        type="button"
                        class="mini-btn"
                        aria-label=move || i18n.t("common.close", "Close")
                        on:click=move |_| on_close.run(())
                    >
                        {svg_icon(IC_X, 16, "currentColor")}
                    </button>
                </div>

                <div class="settings-layout">
                    <nav class="settings-tabs" role="tablist">
                        {[
                            (SettingsTab::General, IC_SETTINGS, "settings.tab.general", "General"),
                            (SettingsTab::Appearance, IC_SUN, "settings.tab.appearance", "Appearance & Home"),
                            (SettingsTab::Viewer, IC_MAXIMIZE, "settings.tab.viewer", "Viewer & Layout"),
                            (SettingsTab::Reviewing, IC_COMMENT, "settings.tab.reviewing", "Reviewing & Notes"),
                            (SettingsTab::Measuring, IC_CROP, "settings.tab.measuring", "Measuring (2D)"),
                            (SettingsTab::PrintConvert, IC_PRINT, "settings.tab.print_convert", "Print & Convert"),
                            (SettingsTab::OcrSearch, IC_SEARCH, "settings.tab.ocr_search", "OCR & Citations"),
                            (SettingsTab::UpdatesPrivacy, IC_SHIELD, "settings.tab.privacy", "Updates & Privacy"),
                        ]
                        .into_iter()
                        .map(|(tab, icon, key, fallback)| {
                            view! {
                                <button
                                    type="button"
                                    role="tab"
                                    aria-selected=move || if active_tab.get() == tab { "true" } else { "false" }
                                    class=move || if active_tab.get() == tab { "settings-tab active" } else { "settings-tab" }
                                    on:click=move |_| set_active_tab.set(tab)
                                >
                                    {svg_icon(icon, 14, "currentColor")}
                                    <span>{move || i18n.t(key, fallback)}</span>
                                </button>
                            }
                        })
                        .collect_view()}
                    </nav>

                    <div class="settings-body">
                        {move || match active_tab.get() {
                            SettingsTab::General => view! {
                                <div class="settings-section">
                                    <h4 class="settings-group-title">{move || i18n.t("settings.group.startup", "Startup & Window")}</h4>
                                    <label class="settings-check-row">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || desktop_settings.get().show_tray_icon
                                            on:change=move |ev| {
                                                let checked = event_target_checked(&ev);
                                                let mut next = desktop_settings.get_untracked();
                                                next.show_tray_icon = checked;
                                                if !checked {
                                                    next.close_to_tray = false;
                                                }
                                                on_save_desktop_settings.run(next);
                                            }
                                        />
                                        <div>
                                            <strong>{move || if crate::i18n::is_mac() {
                                                i18n.t("settings.show_menu_bar", "Show icon in the menu bar")
                                            } else {
                                                i18n.t("settings.show_tray", "Show system tray icon")
                                            }}</strong>
                                            <span class="settings-hint">
                                                {move || if crate::i18n::is_mac() {
                                                    i18n.t("settings.show_menu_bar_hint", "Keep quick actions at the top of the screen.")
                                                } else {
                                                    i18n.t("settings.show_tray_hint", "Keep quick actions in the notification area. Turning this off also disables close-to-tray.")
                                                }}
                                            </span>
                                        </div>
                                    </label>

                                    <label class="settings-check-row settings-tray-only">
                                        <input
                                            type="checkbox"
                                            disabled=move || !desktop_settings.get().show_tray_icon
                                            prop:checked=move || desktop_settings.get().close_to_tray
                                            on:change=move |ev| {
                                                let mut next = desktop_settings.get_untracked();
                                                next.close_to_tray = event_target_checked(&ev);
                                                on_save_desktop_settings.run(next);
                                            }
                                        />
                                        <div>
                                            <strong>{move || i18n.t("settings.close_to_tray", "Close to system tray")}</strong>
                                            <span class="settings-hint">
                                                {move || i18n.t("settings.close_to_tray_hint", "Hide the window to the tray when clicking X on Windows instead of quitting Paperbat.")}
                                            </span>
                                        </div>
                                    </label>

                                    <label class="settings-check-row">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || home_prefs.get().restore_session
                                            on:change=move |ev| {
                                                let mut next = home_prefs.get_untracked();
                                                next.restore_session = event_target_checked(&ev);
                                                on_update_home_prefs.run(next);
                                            }
                                        />
                                        <div>
                                            <strong>{move || i18n.t("settings.restore_session", "Offer to restore previous session")}</strong>
                                            <span class="settings-hint">
                                                {move || i18n.t("settings.restore_session_hint", "Show the recovery banner on startup if documents were left open.")}
                                            </span>
                                        </div>
                                    </label>

                                    <label class="settings-check-row">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || home_prefs.get().remember_last_page
                                            on:change=move |ev| {
                                                let mut next = home_prefs.get_untracked();
                                                next.remember_last_page = event_target_checked(&ev);
                                                on_update_home_prefs.run(next);
                                            }
                                        />
                                        <div>
                                            <strong>{move || i18n.t("settings.remember_last_page", "Remember last viewed page per document")}</strong>
                                            <span class="settings-hint">
                                                {move || i18n.t("settings.remember_last_page_hint", "Reopen PDFs at the exact page you were reading last time.")}
                                            </span>
                                        </div>
                                    </label>

                                    <div class="settings-card">
                                        <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap">
                                            <strong>{move || i18n.t("home.default_app.title", "Default PDF App")}</strong>
                                            <Show when=move || is_default_pdf_app.get()>
                                                <span class="sig-badge ok">{move || i18n.t("home.default_app.active", "Active")}</span>
                                            </Show>
                                        </div>
                                        <div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:8px">
                                            <button type="button" class="btn btn-sm btn-primary" on:click=move |_| on_set_default_app.run(())>
                                                {move || i18n.t("home.default_app.btn", "Set as Default PDF App")}
                                            </button>
                                            <button type="button" class="btn btn-sm" on:click=move |_| on_open_browser_guide.run(())>
                                                {move || i18n.t("home.browser_pdfs.btn", "Setup guide")}
                                            </button>
                                        </div>
                                    </div>
                                </div>
                            }.into_any(),
                            SettingsTab::Appearance => view! {
                                <div class="settings-section">
                                    <h4 class="settings-group-title">{move || i18n.t("settings.group.appearance", "Theme & Language")}</h4>
                                    <div class="settings-row">
                                        <label for="settings-theme-select">
                                            {move || i18n.t("settings.theme", "Theme")}
                                        </label>
                                        <select
                                            id="settings-theme-select"
                                            class="select"
                                            prop:value=move || theme_mode.get()
                                            on:change=move |ev| on_set_theme_mode.run(event_target_value(&ev))
                                        >
                                            <option value="system">{move || i18n.t("settings.theme_system", "System default")}</option>
                                            <option value="dark">{move || i18n.t("settings.theme_dark", "Dark")}</option>
                                            <option value="light">{move || i18n.t("settings.theme_light", "Light")}</option>
                                        </select>
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-lang-select">
                                            {move || i18n.t("lang.label", "Language")}
                                        </label>
                                        <div style="display:flex;gap:6px;flex-wrap:wrap">
                                            <select
                                                id="settings-lang-select"
                                                class="select"
                                                style="flex:1;min-width:150px"
                                                on:change=move |ev| {
                                                    let val = event_target_value(&ev);
                                                    if val == "__load__" {
                                                        on_load_lang_file.run(());
                                                    } else {
                                                        i18n.set_locale(val);
                                                    }
                                                }
                                            >
                                                {move || {
                                                    let cur = i18n.code.get();
                                                    let list = i18n.locales.get();
                                                    list.into_iter().map(|m| {
                                                        let code = m.code.clone();
                                                        let display = if m.code == CUSTOM_CODE {
                                                            format!("* {}", m.native)
                                                        } else {
                                                            format!("{} · {}", m.code.to_ascii_uppercase(), m.native)
                                                        };
                                                        let is_sel = cur == code;
                                                        view! { <option value=code selected=is_sel>{display}</option> }
                                                    }).collect_view()
                                                }}
                                            </select>
                                            <button type="button" class="btn btn-sm" on:click=move |_| on_load_lang_file.run(())>
                                                {move || i18n.t("lang.load_file", "Load language file (.json)…")}
                                            </button>
                                        </div>
                                    </div>

                                    <div class="settings-card">
                                        <strong style="display:block;margin-bottom:8px">
                                            {move || i18n.t("settings.home_sections", "Home screen sections")}
                                        </strong>
                                        <div class="settings-checks-grid">
                                            <label class="settings-inline-check">
                                                <input
                                                    type="checkbox"
                                                    prop:checked=move || home_prefs.get().show_hero
                                                    on:change=move |ev| {
                                                        let mut p = home_prefs.get_untracked();
                                                        p.show_hero = event_target_checked(&ev);
                                                        on_update_home_prefs.run(p);
                                                    }
                                                />
                                                <span>{move || i18n.t("settings.home_hero", "Welcome banner")}</span>
                                            </label>
                                            <label class="settings-inline-check">
                                                <input
                                                    type="checkbox"
                                                    prop:checked=move || home_prefs.get().show_tools
                                                    on:change=move |ev| {
                                                        let mut p = home_prefs.get_untracked();
                                                        p.show_tools = event_target_checked(&ev);
                                                        on_update_home_prefs.run(p);
                                                    }
                                                />
                                                <span>{move || i18n.t("settings.home_tools", "Pinned / Suggested tools")}</span>
                                            </label>
                                            <label class="settings-inline-check">
                                                <input
                                                    type="checkbox"
                                                    prop:checked=move || home_prefs.get().show_templates
                                                    on:change=move |ev| {
                                                        let mut p = home_prefs.get_untracked();
                                                        p.show_templates = event_target_checked(&ev);
                                                        on_update_home_prefs.run(p);
                                                    }
                                                />
                                                <span>{move || i18n.t("settings.home_templates", "Templates")}</span>
                                            </label>
                                            <label class="settings-inline-check">
                                                <input
                                                    type="checkbox"
                                                    prop:checked=move || home_prefs.get().show_for_you
                                                    on:change=move |ev| {
                                                        let mut p = home_prefs.get_untracked();
                                                        p.show_for_you = event_target_checked(&ev);
                                                        on_update_home_prefs.run(p);
                                                    }
                                                />
                                                <span>{move || i18n.t("settings.home_for_you", "For you")}</span>
                                            </label>
                                        </div>
                                        <div class="settings-row" style="margin-top:10px">
                                            <label for="settings-recent-view">
                                                {move || i18n.t("settings.recent_layout", "Recent files layout")}
                                            </label>
                                            <select
                                                id="settings-recent-view"
                                                class="select"
                                                prop:value=move || home_prefs.get().recent_view
                                                on:change=move |ev| {
                                                    let mut p = home_prefs.get_untracked();
                                                    p.recent_view = event_target_value(&ev);
                                                    on_update_home_prefs.run(p);
                                                }
                                            >
                                                <option value="list">{move || i18n.t("home.list_view", "List view")}</option>
                                                <option value="grid">{move || i18n.t("home.grid_view", "Grid view")}</option>
                                            </select>
                                        </div>
                                        <div class="settings-row" style="margin-top:8px">
                                            <label for="settings-max-recents">
                                                {move || i18n.t("settings.max_recents", "Maximum recent files")}
                                            </label>
                                            <select
                                                id="settings-max-recents"
                                                class="select"
                                                prop:value=move || home_prefs.get().max_recent_files.to_string()
                                                on:change=move |ev| {
                                                    if let Ok(v) = event_target_value(&ev).parse::<usize>() {
                                                        let mut p = home_prefs.get_untracked();
                                                        p.max_recent_files = v;
                                                        on_update_home_prefs.run(p);
                                                    }
                                                }
                                            >
                                                <option value="10">"10"</option>
                                                <option value="20">"20"</option>
                                                <option value="30">"30"</option>
                                                <option value="50">"50"</option>
                                            </select>
                                        </div>
                                        <div style="margin-top:10px">
                                            <button type="button" class="btn btn-sm" on:click=move |_| on_reset_home.run(())>
                                                {move || i18n.t("settings.reset_home", "Reset Home & pinned tools")}
                                            </button>
                                        </div>
                                    </div>
                                </div>
                            }.into_any(),
                            SettingsTab::Viewer => view! {
                                <div class="settings-section">
                                    <h4 class="settings-group-title">{move || i18n.t("settings.group.display", "Page Display & Zoom")}</h4>
                                    <div class="settings-row">
                                        <label for="settings-zoom-select">
                                            {move || i18n.t("settings.default_zoom", "Default zoom")}
                                        </label>
                                        <select
                                            id="settings-zoom-select"
                                            class="select"
                                            prop:value=move || home_prefs.get().default_zoom_mode
                                            on:change=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.default_zoom_mode = event_target_value(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        >
                                            <option value="fit_width">{move || i18n.t("settings.zoom_fit_width", "Fit width")}</option>
                                            <option value="fit_page">{move || i18n.t("settings.zoom_fit_page", "Fit page")}</option>
                                            <option value="actual">{move || i18n.t("settings.zoom_actual", "100% actual size")}</option>
                                        </select>
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-zoom-step">
                                            {move || i18n.t("settings.zoom_step", "Zoom step (Ctrl + scroll / +/-)")}
                                        </label>
                                        <select
                                            id="settings-zoom-step"
                                            class="select"
                                            prop:value=move || home_prefs.get().zoom_step_pct.to_string()
                                            on:change=move |ev| {
                                                if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                                    let mut p = home_prefs.get_untracked();
                                                    p.zoom_step_pct = v;
                                                    on_update_home_prefs.run(p);
                                                }
                                            }
                                        >
                                            <option value="5">"5%"</option>
                                            <option value="10">"10%"</option>
                                            <option value="15">"15%"</option>
                                            <option value="25">"25%"</option>
                                        </select>
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-edit-dock">
                                            {move || i18n.t("settings.edit_dock", "Edit Mode toolbar position")}
                                        </label>
                                        <select
                                            id="settings-edit-dock"
                                            class="select"
                                            prop:value=move || edit_dock.get()
                                            on:change=move |ev| {
                                                let v = event_target_value(&ev);
                                                tauri_api::storage_set("paperbat.studio.edit_dock", &v);
                                                set_edit_dock.set(v);
                                            }
                                        >
                                            <option value="top">{move || i18n.t("settings.dock_top", "Top")}</option>
                                            <option value="left">{move || i18n.t("settings.dock_left", "Left")}</option>
                                            <option value="right">{move || i18n.t("settings.dock_right", "Right")}</option>
                                        </select>
                                    </div>

                                    <label class="settings-check-row">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || home_prefs.get().show_bottom_bar
                                            on:change=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.show_bottom_bar = event_target_checked(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        />
                                        <div>
                                            <strong>{move || i18n.t("settings.show_bottom_bar", "Show bottom quick bar")}</strong>
                                            <span class="settings-hint">
                                                {move || i18n.t("settings.show_bottom_bar_hint", "Quick-action bar at the bottom of the document view (Quick summary, Edit PDF, Add stamp, Organize, Compare). Its actions stay available from the toolbar and side panels when hidden.")}
                                            </span>
                                        </div>
                                    </label>

                                    <div class="settings-card">
                                        <div style="display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap">
                                            <div>
                                                <strong>{move || i18n.t("settings.reset_sidebars", "Reset panel widths")}</strong>
                                                <span class="settings-hint">{move || i18n.t("settings.reset_sidebars_hint", "Restore left and right sidebar widths to defaults on next tab load.")}</span>
                                            </div>
                                            <button
                                                type="button"
                                                class="btn btn-sm"
                                                on:click=move |_| {
                                                    tauri_api::storage_set("paperbat.studio.left_w", "252");
                                                    tauri_api::storage_set("paperbat.studio.right_w", "288");
                                                    tauri_api::storage_set("paperbat.home.sidebar_w", "232");
                                                }
                                            >
                                                {move || i18n.t("settings.reset_btn", "Reset")}
                                            </button>
                                        </div>
                                    </div>
                                </div>
                            }.into_any(),
                            SettingsTab::Reviewing => view! {
                                <div class="settings-section">
                                    <h4 class="settings-group-title">{move || i18n.t("settings.group.reviewing", "Comments, Highlights & Stylus")}</h4>
                                    <div class="settings-row">
                                        <label for="settings-author-input">
                                            {move || i18n.t("settings.annotation_author", "Default comment author")}
                                        </label>
                                        <input
                                            id="settings-author-input"
                                            type="text"
                                            class="input"
                                            style="max-width:220px"
                                            placeholder="Paperbat User"
                                            prop:value=move || home_prefs.get().annotation_author
                                            on:input=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.annotation_author = event_target_value(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        />
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-hl-color">
                                            {move || i18n.t("settings.custom_highlight", "Custom highlight color")}
                                        </label>
                                        <div class="settings-color-row">
                                            <input
                                                id="settings-hl-color"
                                                type="color"
                                                class="settings-color-input"
                                                prop:value=move || custom_hl_hex.get()
                                                on:input=move |ev| {
                                                    let v = event_target_value(&ev);
                                                    tauri_api::storage_set("paperbat.studio.custom_highlight_hex", &v);
                                                    set_custom_hl_hex.set(v);
                                                }
                                            />
                                            <code class="settings-hex-chip">{move || custom_hl_hex.get()}</code>
                                        </div>
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-note-icon">
                                            {move || i18n.t("settings.note_icon_style", "Sticky note icon style")}
                                        </label>
                                        <select
                                            id="settings-note-icon"
                                            class="select"
                                            prop:value=move || note_icon_style.get()
                                            on:change=move |ev| {
                                                let v = event_target_value(&ev);
                                                tauri_api::storage_set("paperbat.comments.icon_style", &v);
                                                set_note_icon_style.set(v);
                                            }
                                        >
                                            <option value="badge">"Badge"</option>
                                            <option value="note">"Note"</option>
                                            <option value="pin">"Pin"</option>
                                            <option value="flag">"Flag"</option>
                                            <option value="star">"Star"</option>
                                            <option value="dot">"Dot"</option>
                                        </select>
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-note-font">
                                            {move || i18n.t("settings.note_font_size", "Note text size (10 to 24 px)")}
                                        </label>
                                        <input
                                            id="settings-note-font"
                                            type="number"
                                            min="10"
                                            max="24"
                                            class="input"
                                            style="width:90px"
                                            prop:value=move || note_font_size.get().to_string()
                                            on:change=move |ev| {
                                                if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                                    let clamped = v.clamp(10, 24);
                                                    tauri_api::storage_set("paperbat.comments.font_size", &clamped.to_string());
                                                    set_note_font_size.set(clamped);
                                                }
                                            }
                                        />
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-note-box">
                                            {move || i18n.t("settings.note_box_size", "Note marker size (14 to 48 px)")}
                                        </label>
                                        <input
                                            id="settings-note-box"
                                            type="number"
                                            min="14"
                                            max="48"
                                            class="input"
                                            style="width:90px"
                                            prop:value=move || note_box_size.get().to_string()
                                            on:change=move |ev| {
                                                if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                                    let clamped = v.clamp(14, 48);
                                                    tauri_api::storage_set("paperbat.comments.box_size", &clamped.to_string());
                                                    set_note_box_size.set(clamped);
                                                }
                                            }
                                        />
                                    </div>

                                    <label class="settings-check-row">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || note_blink.get()
                                            on:change=move |ev| {
                                                let checked = event_target_checked(&ev);
                                                tauri_api::storage_set("paperbat.comments.blink", if checked { "1" } else { "0" });
                                                set_note_blink.set(checked);
                                            }
                                        />
                                        <div>
                                            <strong>{move || i18n.t("settings.note_blink", "Pulse active note markers")}</strong>
                                            <span class="settings-hint">{move || i18n.t("settings.note_blink_hint", "Highlight the selected comment marker on the page.")}</span>
                                        </div>
                                    </label>

                                    <label class="settings-check-row">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || pen_palm_guard.get()
                                            on:change=move |ev| {
                                                let checked = event_target_checked(&ev);
                                                tauri_api::storage_set("paperbat.studio.pen_used", if checked { "1" } else { "0" });
                                                set_pen_palm_guard.set(checked);
                                            }
                                        />
                                        <div>
                                            <strong>{move || i18n.t("settings.pen_palm_guard", "Stylus palm guard in Draw mode")}</strong>
                                            <span class="settings-hint">{move || i18n.t("settings.pen_palm_guard_hint", "Keep one-finger touch for scrolling when drawing with a Surface Pen or stylus.")}</span>
                                        </div>
                                    </label>
                                </div>
                            }.into_any(),
                            SettingsTab::Measuring => view! {
                                <div class="settings-section">
                                    <h4 class="settings-group-title">{move || i18n.t("settings.group.measuring", "2D Measuring Defaults")}</h4>
                                    <div class="settings-row">
                                        <label for="settings-measure-unit">
                                            {move || i18n.t("settings.measure_unit", "Default display unit")}
                                        </label>
                                        <select
                                            id="settings-measure-unit"
                                            class="select"
                                            prop:value=move || home_prefs.get().measure_unit
                                            on:change=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.measure_unit = event_target_value(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        >
                                            <option value="mm">"Millimeters (mm)"</option>
                                            <option value="cm">"Centimeters (cm)"</option>
                                            <option value="m">"Meters (m)"</option>
                                            <option value="in">"Inches (in)"</option>
                                            <option value="ft">"Feet (ft)"</option>
                                            <option value="pt">"Points (pt)"</option>
                                        </select>
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-measure-prec">
                                            {move || i18n.t("settings.measure_precision", "Decimal digits")}
                                        </label>
                                        <select
                                            id="settings-measure-prec"
                                            class="select"
                                            prop:value=move || home_prefs.get().measure_precision.to_string()
                                            on:change=move |ev| {
                                                if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                                    let mut p = home_prefs.get_untracked();
                                                    p.measure_precision = v.min(4);
                                                    on_update_home_prefs.run(p);
                                                }
                                            }
                                        >
                                            <option value="0">"0"</option>
                                            <option value="1">"1"</option>
                                            <option value="2">"2"</option>
                                            <option value="3">"3"</option>
                                            <option value="4">"4"</option>
                                        </select>
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-measure-scale">
                                            {move || i18n.t("settings.measure_scale", "Default drawing scale")}
                                        </label>
                                        <select
                                            id="settings-measure-scale"
                                            class="select"
                                            prop:value=move || home_prefs.get().measure_scale_ratio
                                            on:change=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.measure_scale_ratio = event_target_value(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        >
                                            <option value="1:1">"1:1"</option>
                                            <option value="1:10">"1:10"</option>
                                            <option value="1:25">"1:25"</option>
                                            <option value="1:50">"1:50"</option>
                                            <option value="1:100">"1:100"</option>
                                            <option value="1:200">"1:200"</option>
                                        </select>
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-measure-color">
                                            {move || i18n.t("settings.measure_color", "Measurement line color")}
                                        </label>
                                        <div class="settings-color-row">
                                            <input
                                                id="settings-measure-color"
                                                type="color"
                                                class="settings-color-input"
                                                prop:value=move || home_prefs.get().measure_color
                                                on:input=move |ev| {
                                                    let mut p = home_prefs.get_untracked();
                                                    p.measure_color = event_target_value(&ev);
                                                    on_update_home_prefs.run(p);
                                                }
                                            />
                                            <code class="settings-hex-chip">{move || home_prefs.get().measure_color}</code>
                                        </div>
                                    </div>

                                    <div class="settings-card">
                                        <span class="settings-hint" style="margin-bottom:6px">
                                            {move || i18n.t("settings.measure_preview_hint", "Live preview of your 2D measurement style (also used by CLI/MCP workflows).")}
                                        </span>
                                        <div class="settings-measure-preview">
                                            <div
                                                class="settings-measure-line"
                                                style=move || format!("background:{}", home_prefs.get().measure_color)
                                            />
                                            <span
                                                class="settings-measure-badge"
                                                style=move || format!("border-color:{};color:{}", home_prefs.get().measure_color, home_prefs.get().measure_color)
                                            >
                                                {move || {
                                                    let p = home_prefs.get();
                                                    let prec = p.measure_precision as usize;
                                                    format!("{:.prec$} {} ({})", 12.3456_f64, p.measure_unit, p.measure_scale_ratio)
                                                }}
                                            </span>
                                        </div>
                                    </div>
                                </div>
                            }.into_any(),
                            SettingsTab::PrintConvert => view! {
                                <div class="settings-section">
                                    <h4 class="settings-group-title">{move || i18n.t("settings.group.print", "Printing Defaults")}</h4>
                                    <div class="settings-row">
                                        <label for="settings-print-dpi">
                                            {move || i18n.t("settings.print_dpi", "Default print quality")}
                                        </label>
                                        <select
                                            id="settings-print-dpi"
                                            class="select"
                                            prop:value=move || home_prefs.get().default_print_dpi.to_string()
                                            on:change=move |ev| {
                                                if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                                    let mut p = home_prefs.get_untracked();
                                                    p.default_print_dpi = v;
                                                    on_update_home_prefs.run(p);
                                                }
                                            }
                                        >
                                            <option value="200">{move || i18n.t("print.quality_standard", "Standard (200 DPI)")}</option>
                                            <option value="300">{move || i18n.t("print.quality_high", "High (300 DPI)")}</option>
                                            <option value="400">{move || i18n.t("print.quality_ultra", "Ultra (400 DPI)")}</option>
                                            <option value="600">{move || i18n.t("print.quality_maximum", "Maximum (600 DPI)")}</option>
                                        </select>
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-print-margin">
                                            {move || i18n.t("settings.print_margins", "Default print margins")}
                                        </label>
                                        <select
                                            id="settings-print-margin"
                                            class="select"
                                            prop:value=move || home_prefs.get().default_print_margin_mm.to_string()
                                            on:change=move |ev| {
                                                if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                                    let mut p = home_prefs.get_untracked();
                                                    p.default_print_margin_mm = v;
                                                    on_update_home_prefs.run(p);
                                                }
                                            }
                                        >
                                            <option value="0">{move || i18n.t("print.margin_none", "None (0 mm)")}</option>
                                            <option value="6">{move || i18n.t("print.margin_narrow", "Narrow (6 mm)")}</option>
                                            <option value="12">{move || i18n.t("print.margin_default", "Default (12 mm)")}</option>
                                        </select>
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-print-duplex">
                                            {move || i18n.t("settings.print_duplex", "Default two-sided printing")}
                                        </label>
                                        <select
                                            id="settings-print-duplex"
                                            class="select"
                                            prop:value=move || home_prefs.get().default_print_duplex
                                            on:change=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.default_print_duplex = event_target_value(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        >
                                            <option value="simplex">{move || i18n.t("print.sides_one", "One-sided")}</option>
                                            <option value="long_edge">{move || i18n.t("print.sides_two_long", "Two-sided (long edge)")}</option>
                                            <option value="short_edge">{move || i18n.t("print.sides_two_short", "Two-sided (short edge)")}</option>
                                        </select>
                                    </div>

                                    <label class="settings-check-row">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || home_prefs.get().default_print_grayscale
                                            on:change=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.default_print_grayscale = event_target_checked(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        />
                                        <div>
                                            <strong>{move || i18n.t("settings.print_grayscale", "Print in grayscale by default")}</strong>
                                        </div>
                                    </label>

                                    <h4 class="settings-group-title" style="margin-top:6px">{move || i18n.t("settings.group.convert", "Convert, Compress & Stamps")}</h4>

                                    <div class="settings-row">
                                        <label for="settings-compress-preset">
                                            {move || i18n.t("settings.compress_preset", "Default compression preset")}
                                        </label>
                                        <select
                                            id="settings-compress-preset"
                                            class="select"
                                            prop:value=move || home_prefs.get().default_compress_preset
                                            on:change=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.default_compress_preset = event_target_value(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        >
                                            <option value="light">"Light"</option>
                                            <option value="balanced">"Balanced"</option>
                                            <option value="extreme">"Extreme"</option>
                                        </select>
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-export-fmt">
                                            {move || i18n.t("settings.export_format", "Default export format")}
                                        </label>
                                        <select
                                            id="settings-export-fmt"
                                            class="select"
                                            prop:value=move || home_prefs.get().default_export_format
                                            on:change=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.default_export_format = event_target_value(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        >
                                            <option value="docx">"Word (.docx)"</option>
                                            <option value="md">"Markdown (.md)"</option>
                                            <option value="html">"HTML (.html)"</option>
                                        </select>
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-watermark">
                                            {move || i18n.t("settings.watermark_text", "Default watermark text")}
                                        </label>
                                        <input
                                            id="settings-watermark"
                                            type="text"
                                            class="input"
                                            style="max-width:200px"
                                            prop:value=move || home_prefs.get().default_watermark_text
                                            on:input=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.default_watermark_text = event_target_value(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        />
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-bates">
                                            {move || i18n.t("settings.bates_prefix", "Default Bates prefix")}
                                        </label>
                                        <input
                                            id="settings-bates"
                                            type="text"
                                            class="input"
                                            style="max-width:140px"
                                            prop:value=move || home_prefs.get().default_bates_prefix
                                            on:input=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.default_bates_prefix = event_target_value(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        />
                                    </div>

                                    <label class="settings-check-row">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || desktop_settings.get().word_external_engine
                                            on:change=move |ev| {
                                                let mut next = desktop_settings.get_untracked();
                                                next.word_external_engine = event_target_checked(&ev);
                                                on_save_desktop_settings.run(next);
                                            }
                                        />
                                        <div>
                                            <strong>{move || i18n.t("settings.word_external_engine", "Use installed LibreOffice / Word for exact Word to PDF layout")}</strong>
                                            <span class="settings-hint">
                                                {move || i18n.t("settings.word_external_engine_hint", "Off by default. When on, the Word to PDF tool uses your installed LibreOffice or Microsoft Word if found, and tells you which engine ran. Otherwise the built-in converter is used.")}
                                            </span>
                                        </div>
                                    </label>
                                </div>
                            }.into_any(),
                            SettingsTab::OcrSearch => view! {
                                <div class="settings-section">
                                    <h4 class="settings-group-title">{move || i18n.t("settings.group.ocr", "OCR Defaults")}</h4>
                                    <div class="settings-row">
                                        <label for="settings-ocr-engine">
                                            {move || i18n.t("settings.ocr_engine", "Default OCR engine")}
                                        </label>
                                        <select
                                            id="settings-ocr-engine"
                                            class="select"
                                            prop:value=move || home_prefs.get().default_ocr_engine
                                            on:change=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.default_ocr_engine = event_target_value(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        >
                                            <option value="auto">"Auto"</option>
                                            <option value="ocrs">"Built-in ocrs"</option>
                                            <option value="ppocr">"PP-OCRv5 (Arabic / Script)"</option>
                                            <option value="tesseract">"Tesseract"</option>
                                            <option value="windows">"Windows OCR"</option>
                                        </select>
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-ocr-lang">
                                            {move || i18n.t("settings.ocr_lang", "Default OCR language")}
                                        </label>
                                        <select
                                            id="settings-ocr-lang"
                                            class="select"
                                            prop:value=move || home_prefs.get().default_ocr_lang
                                            on:change=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.default_ocr_lang = event_target_value(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        >
                                            <option value="auto">"Auto"</option>
                                            <option value="eng">"English (eng)"</option>
                                            <option value="ara">"Arabic (ara)"</option>
                                            <option value="fas">"Persian (fas)"</option>
                                            <option value="fra">"French (fra)"</option>
                                            <option value="deu">"German (deu)"</option>
                                            <option value="spa">"Spanish (spa)"</option>
                                            <option value="ind">"Indonesian (ind)"</option>
                                            <option value="rus">"Russian (rus)"</option>
                                            <option value="hin">"Hindi (hin)"</option>
                                            <option value="jpn">"Japanese (jpn)"</option>
                                            <option value="kor">"Korean (kor)"</option>
                                            <option value="chi_sim">"Chinese (chi_sim)"</option>
                                        </select>
                                    </div>

                                    <div class="settings-row">
                                        <label for="settings-ocr-dpi">
                                            {move || i18n.t("settings.ocr_dpi", "Default OCR resolution")}
                                        </label>
                                        <select
                                            id="settings-ocr-dpi"
                                            class="select"
                                            prop:value=move || home_prefs.get().default_ocr_dpi.to_string()
                                            on:change=move |ev| {
                                                if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                                    let mut p = home_prefs.get_untracked();
                                                    p.default_ocr_dpi = v;
                                                    on_update_home_prefs.run(p);
                                                }
                                            }
                                        >
                                            <option value="150">"150 DPI (fast)"</option>
                                            <option value="200">"200 DPI"</option>
                                            <option value="220">"220 DPI (balanced)"</option>
                                            <option value="300">"300 DPI (sharp)"</option>
                                        </select>
                                    </div>

                                    <label class="settings-check-row">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || home_prefs.get().default_ocr_force
                                            on:change=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.default_ocr_force = event_target_checked(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        />
                                        <div>
                                            <strong>{move || i18n.t("settings.ocr_force", "Force re-OCR on pages with existing text")}</strong>
                                        </div>
                                    </label>

                                    <h4 class="settings-group-title" style="margin-top:6px">{move || i18n.t("settings.group.citations", "PDF Spaces & Citations")}</h4>
                                    <div class="settings-row">
                                        <label for="settings-cite-style">
                                            {move || i18n.t("settings.citation_style", "Default single-file citation style")}
                                        </label>
                                        <select
                                            id="settings-cite-style"
                                            class="select"
                                            prop:value=move || home_prefs.get().default_citation_style
                                            on:change=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.default_citation_style = event_target_value(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        >
                                            <option value="bibtex">"BibTeX"</option>
                                            <option value="apa">"APA"</option>
                                            <option value="ieee">"IEEE"</option>
                                            <option value="markdown">"Markdown"</option>
                                        </select>
                                    </div>
                                </div>
                            }.into_any(),
                            SettingsTab::UpdatesPrivacy => view! {
                                <div class="settings-section">
                                    <h4 class="settings-group-title">{move || i18n.t("settings.group.updates", "Updates & Privacy")}</h4>
                                    <label class="settings-check-row">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || auto_check_updates.get()
                                            on:change=move |ev| on_set_auto_update.run(event_target_checked(&ev))
                                        />
                                        <div>
                                            <strong>{move || i18n.t("updates.auto_opt_in", "Automatically check for updates when online")}</strong>
                                            <span class="settings-hint">
                                                {move || i18n.t("settings.offline_note", "Paperbat works completely offline with no accounts, analytics, or background telemetry. Update checks only contact github.com/TargetZero1/paperbat when enabled.")}
                                            </span>
                                        </div>
                                    </label>

                                    <label class="settings-check-row">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || home_prefs.get().show_update_notes_preview
                                            on:change=move |ev| {
                                                let mut p = home_prefs.get_untracked();
                                                p.show_update_notes_preview = event_target_checked(&ev);
                                                on_update_home_prefs.run(p);
                                            }
                                        />
                                        <div>
                                            <strong>{move || i18n.t("settings.update_notes_preview", "Show release highlights in update popup")}</strong>
                                        </div>
                                    </label>

                                    <div class="settings-card">
                                        <div style="display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap">
                                            <div>
                                                <strong>{move || i18n.tf("updates.current", "Installed version: v{version}", &[("version", env!("CARGO_PKG_VERSION"))])}</strong>
                                                <span class="settings-hint">{move || i18n.t("updates.toast_trust", "Verified with SHA-256 before restarting.")}</span>
                                            </div>
                                            <button type="button" class="btn btn-sm btn-primary" on:click=move |_| {
                                                on_close.run(());
                                                on_check_updates.run(());
                                            }>
                                                {move || i18n.t("updates.recheck", "Check Again")}
                                            </button>
                                        </div>
                                    </div>

                                    <div style="display:flex;gap:8px;flex-wrap:wrap">
                                        <button type="button" class="btn btn-sm" on:click=move |_| on_clear_recent.run(())>
                                            {svg_icon(IC_TRASH, 13, "currentColor")}
                                            <span>{move || i18n.t("home.clear_recent", "Clear recent")}</span>
                                        </button>
                                        <button type="button" class="btn btn-sm btn-danger" on:click=move |_| on_reset_all_prefs.run(())>
                                            {move || i18n.t("settings.reset_all", "Reset all preferences")}
                                        </button>
                                    </div>
                                </div>
                            }.into_any(),
                        }}
                    </div>
                </div>

                <div class="modal-actions">
                    <button type="button" class="btn btn-primary" on:click=move |_| on_close.run(())>
                        {move || i18n.t("common.close", "Close")}
                    </button>
                </div>
            </div>
        </div>
    }
}
