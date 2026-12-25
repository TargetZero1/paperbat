//! Native macOS menu bar.
//!
//! Items that act on a document are forwarded to the UI as the keyboard shortcut they stand for,
//! so the menu, the keyboard and the buttons all run the same code.

use serde::Serialize;
use tauri::menu::{AboutMetadata, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Emitter, Manager};

struct Shortcut {
    id: &'static str,
    label: &'static str,
    accelerator: &'static str,
    key: &'static str,
    shift: bool,
}

const fn item(
    id: &'static str,
    label: &'static str,
    accelerator: &'static str,
    key: &'static str,
    shift: bool,
) -> Shortcut {
    Shortcut {
        id,
        label,
        accelerator,
        key,
        shift,
    }
}

const OPEN: Shortcut = item("menu-open", "Open…", "Cmd+O", "o", false);
const CLOSE: Shortcut = item("menu-close", "Close Tab", "Cmd+W", "w", false);
const SAVE: Shortcut = item("menu-save", "Save", "Cmd+S", "s", false);
const SAVE_AS: Shortcut = item("menu-save-as", "Save As…", "Cmd+Shift+S", "s", true);
const PRINT: Shortcut = item("menu-print", "Print…", "Cmd+P", "p", false);
const UNDO: Shortcut = item("menu-undo", "Undo", "Cmd+Z", "z", false);
const REDO: Shortcut = item("menu-redo", "Redo", "Cmd+Shift+Z", "z", true);
const FIND: Shortcut = item("menu-find", "Find…", "Cmd+F", "f", false);
const PALETTE: Shortcut = item("menu-palette", "Command Palette…", "Cmd+K", "k", false);
const SHORTCUTS: [&Shortcut; 9] = [
    &OPEN, &CLOSE, &SAVE, &SAVE_AS, &PRINT, &UNDO, &REDO, &FIND, &PALETTE,
];

#[derive(Clone, Serialize)]
struct MenuShortcut {
    key: &'static str,
    shift: bool,
}

pub fn install_menu(app: &AppHandle) -> tauri::Result<()> {
    let entry = |s: &Shortcut| MenuItem::with_id(app, s.id, s.label, true, Some(s.accelerator));
    let separator = || PredefinedMenuItem::separator(app);
    let about = AboutMetadata {
        name: Some("Paperbat".into()),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        ..Default::default()
    };

    let app_menu = Submenu::with_items(
        app,
        "Paperbat",
        true,
        &[
            &PredefinedMenuItem::about(app, None, Some(about))?,
            &separator()?,
            &PredefinedMenuItem::services(app, None)?,
            &separator()?,
            &PredefinedMenuItem::hide(app, None)?,
            &PredefinedMenuItem::hide_others(app, None)?,
            &PredefinedMenuItem::show_all(app, None)?,
            &separator()?,
            &PredefinedMenuItem::quit(app, None)?,
        ],
    )?;
    let file_menu = Submenu::with_items(
        app,
        "File",
        true,
        &[
            &entry(&OPEN)?,
            &separator()?,
            &entry(&CLOSE)?,
            &entry(&SAVE)?,
            &entry(&SAVE_AS)?,
            &separator()?,
            &entry(&PRINT)?,
        ],
    )?;
    let edit_menu = Submenu::with_items(
        app,
        "Edit",
        true,
        &[
            &entry(&UNDO)?,
            &entry(&REDO)?,
            &separator()?,
            &PredefinedMenuItem::cut(app, None)?,
            &PredefinedMenuItem::copy(app, None)?,
            &PredefinedMenuItem::paste(app, None)?,
            &PredefinedMenuItem::select_all(app, None)?,
            &separator()?,
            &entry(&FIND)?,
        ],
    )?;
    let view_menu = Submenu::with_items(
        app,
        "View",
        true,
        &[
            &entry(&PALETTE)?,
            &separator()?,
            &PredefinedMenuItem::fullscreen(app, None)?,
        ],
    )?;
    let window_menu = Submenu::with_items(
        app,
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(app, None)?,
            &PredefinedMenuItem::maximize(app, None)?,
        ],
    )?;
    app.set_menu(Menu::with_items(
        app,
        &[&app_menu, &file_menu, &edit_menu, &view_menu, &window_menu],
    )?)?;

    app.on_menu_event(|app, event| {
        let Some(shortcut) = SHORTCUTS.iter().find(|s| event.id() == s.id) else {
            return;
        };
        let hidden = app
            .get_webview_window("main")
            .is_some_and(|w| !w.is_visible().unwrap_or(true));
        if hidden {
            crate::show_main_window(app);
        }
        let _ = app.emit(
            "menu-shortcut",
            MenuShortcut {
                key: shortcut.key,
                shift: shortcut.shift,
            },
        );
    });
    Ok(())
}
