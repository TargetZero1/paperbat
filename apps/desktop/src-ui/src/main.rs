#![forbid(unsafe_code)]

mod app;
mod components;
mod i18n;
mod icons;
mod ink;
mod tauri_api;
mod tool_registry;
mod types;

fn main() {
    console_error_panic_hook::set_once();
    tauri_api::mark_platform();
    leptos::mount::mount_to_body(app::App);
}
