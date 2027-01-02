use crate::i18n::use_i18n;
use crate::icons::*;
use crate::tauri_api::{
    self, IndexSearchHit, IndexUpdateReport, PdfMetadata, PdfSummary, QuoteCitation, SearchHit,
    format_bytes, storage_get, storage_set,
};
use crate::tool_registry::HomePrefs;
use crate::types::StatusKind;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use wasm_bindgen::{JsCast, JsValue};

fn copy_text_to_clipboard(text: &str) -> bool {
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

const SPACES_STORAGE_KEY: &str = "paperbat.spaces.v1";
const INDEX_DIR_STORAGE_KEY: &str = "paperbat.spaces.index_dir.v1";
const INDEX_FILE_STORAGE_KEY: &str = "paperbat.spaces.index_path.v1";

fn default_index_path_for_dir(dir: &str) -> String {
    let trimmed = dir.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        String::new()
    } else if trimmed.contains('\\') {
        format!("{trimmed}\\.paperbat-search-index.json")
    } else {
        format!("{trimmed}/.paperbat-search-index.json")
    }
}

fn path_basename(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct SpaceFile {
    meta: PdfMetadata,
    summary: Option<PdfSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct PdfSpace {
    id: String,
    name: String,
    files: Vec<SpaceFile>,
}

#[derive(Debug, Clone, PartialEq)]
struct CrossFileHit {
    file: String,
    path: String,
    hits: Vec<SearchHit>,
}

fn default_space() -> PdfSpace {
    PdfSpace {
        id: "default-space".to_string(),
        name: "Default Space".to_string(),
        files: Vec::new(),
    }
}

fn load_spaces() -> Vec<PdfSpace> {
    let loaded: Vec<PdfSpace> = storage_get(SPACES_STORAGE_KEY)
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    if loaded.is_empty() {
        vec![default_space()]
    } else {
        loaded
    }
}

fn save_spaces(spaces: &[PdfSpace]) {
    if let Ok(json) = serde_json::to_string(spaces) {
        storage_set(SPACES_STORAGE_KEY, &json);
    }
}

#[component]
pub fn PdfSpacesView(
    home_prefs: ReadSignal<HomePrefs>,
    on_open_pdf: Callback<String>,
    on_status: Callback<(StatusKind, String)>,
) -> impl IntoView {
    let i18n = use_i18n();
    let initial = load_spaces();
    let initial_id = initial
        .first()
        .map(|s| s.id.clone())
        .unwrap_or_else(|| "default-space".to_string());

    let (spaces, set_spaces) = signal::<Vec<PdfSpace>>(initial);
    let (active_space_id, set_active_space_id) = signal::<String>(initial_id);
    let (new_space_name, set_new_space_name) = signal(String::new());
    let (query, set_query) = signal(String::new());
    let (cross_hits, set_cross_hits) = signal::<Vec<CrossFileHit>>(Vec::new());
    let (quote_hits, set_quote_hits) = signal::<Vec<QuoteCitation>>(Vec::new());
    let init_idx_dir = storage_get(INDEX_DIR_STORAGE_KEY).unwrap_or_default();
    let init_idx_file = storage_get(INDEX_FILE_STORAGE_KEY)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default_index_path_for_dir(&init_idx_dir));
    let (index_dir, set_index_dir) = signal(init_idx_dir);
    let (index_file, set_index_file) = signal(init_idx_file);
    let (index_recursive, set_index_recursive) = signal(true);
    let (index_query, set_index_query) = signal(String::new());
    let (index_report, set_index_report) = signal::<Option<IndexUpdateReport>>(None);
    let (index_hits, set_index_hits) = signal::<Vec<IndexSearchHit>>(Vec::new());
    let (busy, set_busy) = signal(false);

    // Persist spaces to localStorage whenever they change
    Effect::new(move |_| {
        let current = spaces.get();
        save_spaces(&current);
    });

    let active_space = Signal::derive(move || {
        let id = active_space_id.get();
        let all = spaces.get();
        all.iter()
            .find(|s| s.id == id)
            .cloned()
            .or_else(|| all.into_iter().next())
            .unwrap_or_else(default_space)
    });

    let active_files = Signal::derive(move || active_space.get().files);

    let stats = Signal::derive(move || {
        let files = active_files.get();
        let total_files = files.len();
        let mut total_pages: u32 = 0;
        let mut total_bytes: u64 = 0;
        let mut summarized_count: usize = 0;
        for f in &files {
            total_pages = total_pages.saturating_add(f.meta.page_count);
            total_bytes = total_bytes.saturating_add(f.meta.file_size_bytes);
            if f.summary.is_some() {
                summarized_count += 1;
            }
        }
        (total_files, total_pages, total_bytes, summarized_count)
    });

    let handle_create_space = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let trimmed = new_space_name.get_untracked().trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let id = format!(
            "space-{}-{}",
            js_sys::Date::now() as u64,
            (js_sys::Math::random() * 10_000.0) as u32
        );
        let name_for_status = trimmed.clone();
        let new_space = PdfSpace {
            id: id.clone(),
            name: trimmed,
            files: Vec::new(),
        };
        set_spaces.update(|list| list.push(new_space));
        set_active_space_id.set(id);
        set_new_space_name.set(String::new());
        set_cross_hits.set(Vec::new());
        set_quote_hits.set(Vec::new());
        on_status.run((
            StatusKind::Ok,
            i18n.tf(
                "spaces.status_created",
                "Created PDF Space \"{name}\".",
                &[("name", &name_for_status)],
            ),
        ));
    };

    let handle_delete_space = move |space_id: String| {
        let mut removed_name = None;
        set_spaces.update(|list| {
            if list.len() <= 1 {
                return;
            }
            if let Some(pos) = list.iter().position(|s| s.id == space_id) {
                removed_name = Some(list[pos].name.clone());
                list.remove(pos);
            }
        });
        if let Some(name) = removed_name {
            if active_space_id.get_untracked() == space_id {
                let fallback = spaces
                    .with_untracked(|list| list.first().map(|s| s.id.clone()))
                    .unwrap_or_else(|| "default-space".to_string());
                set_active_space_id.set(fallback);
            }
            set_cross_hits.set(Vec::new());
            set_quote_hits.set(Vec::new());
            on_status.run((
                StatusKind::Ok,
                i18n.tf(
                    "spaces.status_deleted",
                    "Deleted PDF Space \"{name}\".",
                    &[("name", &name)],
                ),
            ));
        }
    };

    let handle_add_files = move |_| {
        let target_space_id = active_space_id.get_untracked();
        let existing_paths: Vec<String> = active_files
            .get_untracked()
            .into_iter()
            .map(|f| f.meta.file_path)
            .collect();

        wasm_bindgen_futures::spawn_local(async move {
            let picked = tauri_api::pick_multiple_pdfs().await;
            if picked.is_empty() {
                return;
            }
            set_busy.set(true);
            let mut added: Vec<SpaceFile> = Vec::new();
            let mut first_err: Option<String> = None;

            for path in picked {
                if existing_paths.iter().any(|p| p == &path)
                    || added.iter().any(|f| f.meta.file_path == path)
                {
                    continue;
                }
                match tauri_api::inspect_pdf(&path).await {
                    Ok(meta) => added.push(SpaceFile {
                        meta,
                        summary: None,
                    }),
                    Err(err) => {
                        if first_err.is_none() {
                            first_err = Some(err);
                        }
                    }
                }
            }

            let added_len = added.len();
            if added_len > 0 {
                set_spaces.update(|list| {
                    if let Some(space) = list.iter_mut().find(|s| s.id == target_space_id) {
                        space.files.extend(added);
                    }
                });
                on_status.run((
                    StatusKind::Ok,
                    i18n.tf(
                        "spaces.status_added",
                        "Added {count} PDF(s) to your local PDF Space.",
                        &[("count", &added_len.to_string())],
                    ),
                ));
            } else if let Some(err) = first_err {
                on_status.run((StatusKind::Err, err));
            }
            set_busy.set(false);
        });
    };

    let handle_summarize_one = move |file_path: String, file_name: String| {
        let target_space_id = active_space_id.get_untracked();
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::summarize_pdf(&file_path, 3).await {
                Ok(summary) => {
                    set_spaces.update(|list| {
                        if let Some(space) = list.iter_mut().find(|s| s.id == target_space_id)
                            && let Some(entry) = space
                                .files
                                .iter_mut()
                                .find(|f| f.meta.file_path == file_path)
                        {
                            entry.summary = Some(summary);
                        }
                    });
                    on_status.run((
                        StatusKind::Ok,
                        i18n.tf(
                            "spaces.status_summary_one",
                            "Generated summary for {name}.",
                            &[("name", &file_name)],
                        ),
                    ));
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.set(false);
        });
    };

    let handle_summarize_all = move |_| {
        let target_space_id = active_space_id.get_untracked();
        let current_files = active_files.get_untracked();
        if current_files.is_empty() {
            return;
        }
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            let mut updated: Vec<(String, PdfSummary)> = Vec::new();
            let mut failed: Option<String> = None;

            for f in &current_files {
                match tauri_api::summarize_pdf(&f.meta.file_path, 3).await {
                    Ok(summary) => updated.push((f.meta.file_path.clone(), summary)),
                    Err(err) => {
                        if failed.is_none() {
                            failed = Some(err);
                        }
                    }
                }
            }

            let count = updated.len();
            if count > 0 {
                set_spaces.update(|list| {
                    if let Some(space) = list.iter_mut().find(|s| s.id == target_space_id) {
                        for (path, summary) in updated {
                            if let Some(entry) =
                                space.files.iter_mut().find(|f| f.meta.file_path == path)
                            {
                                entry.summary = Some(summary);
                            }
                        }
                    }
                });
                on_status.run((
                    StatusKind::Ok,
                    i18n.tf(
                        "spaces.status_summary_all",
                        "Generated summaries across {count} file(s).",
                        &[("count", &count.to_string())],
                    ),
                ));
            } else if let Some(err) = failed {
                on_status.run((StatusKind::Err, err));
            }
            set_busy.set(false);
        });
    };

    let handle_cross_search = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let q = query.get_untracked().trim().to_string();
        let current_files = active_files.get_untracked();
        if q.is_empty() || current_files.is_empty() {
            return;
        }
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            let mut results: Vec<CrossFileHit> = Vec::new();
            let mut first_err: Option<String> = None;
            let total = current_files.len();

            for f in current_files {
                match tauri_api::search_text(&f.meta.file_path, &q).await {
                    Ok(hits) => {
                        if !hits.is_empty() {
                            results.push(CrossFileHit {
                                file: f.meta.file_name,
                                path: f.meta.file_path,
                                hits,
                            });
                        }
                    }
                    Err(err) => {
                        if first_err.is_none() {
                            first_err = Some(err);
                        }
                    }
                }
            }

            let matched_docs = results.len();
            set_cross_hits.set(results);
            if let Some(err) = first_err
                && matched_docs == 0
            {
                on_status.run((StatusKind::Err, err));
            } else {
                on_status.run((
                    StatusKind::Ok,
                    i18n.tf(
                        "spaces.status_search_hits",
                        "Found matches across {matched} of {total} document(s).",
                        &[
                            ("matched", &matched_docs.to_string()),
                            ("total", &total.to_string()),
                        ],
                    ),
                ));
            }
            set_busy.set(false);
        });
    };

    let handle_combine_space = move |_| {
        let current_files = active_files.get_untracked();
        if current_files.len() < 2 {
            on_status.run((
                StatusKind::Err,
                i18n.t(
                    "spaces.err_need_two",
                    "Add at least 2 PDFs to combine this PDF Space.",
                ),
            ));
            return;
        }
        let inputs: Vec<String> = current_files
            .into_iter()
            .map(|f| f.meta.file_path)
            .collect();

        wasm_bindgen_futures::spawn_local(async move {
            let Some(out) = tauri_api::pick_save_pdf("paperbat-space-combined.pdf").await else {
                return;
            };
            set_busy.set(true);
            match tauri_api::merge_pdfs(&inputs, &out).await {
                Ok(count) => {
                    on_status.run((
                        StatusKind::Ok,
                        i18n.tf(
                            "spaces.status_combined",
                            "Combined PDF Space ({pages} pages) -> {out}",
                            &[("pages", &count.to_string()), ("out", &out)],
                        ),
                    ));
                    on_open_pdf.run(out);
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.set(false);
        });
    };

    let handle_copy_bibtex_all = move |_| {
        let paths: Vec<String> = active_files
            .get_untracked()
            .into_iter()
            .map(|f| f.meta.file_path)
            .collect();
        if paths.is_empty() {
            return;
        }
        let count = paths.len();
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::export_bibtex_library(&paths).await {
                Ok(bib) => {
                    if copy_text_to_clipboard(&bib) {
                        on_status.run((
                            StatusKind::Ok,
                            i18n.tf(
                                "spaces.status_bibtex_copied",
                                "Copied BibTeX for {count} file(s).",
                                &[("count", &count.to_string())],
                            ),
                        ));
                    } else {
                        on_status.run((
                            StatusKind::Idle,
                            i18n.t(
                                "studio.status.clipboard_unavail",
                                "Clipboard API unavailable in this view.",
                            ),
                        ));
                    }
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.set(false);
        });
    };

    let handle_cite_one = move |path: String, file_name: String| {
        let style = home_prefs.get_untracked().default_citation_style;
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::extract_citation(&path).await {
                Ok(cit) => {
                    let (formatted, style_label) = match style.as_str() {
                        "apa" => (cit.apa.as_str(), "APA"),
                        "ieee" => (cit.ieee.as_str(), "IEEE"),
                        "markdown" => (cit.markdown.as_str(), "Markdown"),
                        _ => (cit.bibtex.as_str(), "BibTeX"),
                    };
                    if copy_text_to_clipboard(formatted) {
                        on_status.run((
                            StatusKind::Ok,
                            i18n.tf(
                                "spaces.status_cite_style_copied",
                                "Copied {style} citation for {name}.",
                                &[("style", style_label), ("name", &file_name)],
                            ),
                        ));
                    } else {
                        on_status.run((
                            StatusKind::Idle,
                            i18n.t(
                                "studio.status.clipboard_unavail",
                                "Clipboard API unavailable in this view.",
                            ),
                        ));
                    }
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.set(false);
        });
    };

    let handle_find_quotes = move |_| {
        let claim = query.get_untracked().trim().to_string();
        let paths: Vec<String> = active_files
            .get_untracked()
            .into_iter()
            .map(|f| f.meta.file_path)
            .collect();
        if claim.is_empty() || paths.is_empty() {
            return;
        }
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::find_supporting_quotes(&paths, &claim, 12).await {
                Ok(quotes) => {
                    let count = quotes.len();
                    set_quote_hits.set(quotes);
                    if count == 0 {
                        on_status.run((
                            StatusKind::Idle,
                            i18n.t(
                                "spaces.status_no_quotes",
                                "No supporting quotes found for that claim.",
                            ),
                        ));
                    } else {
                        on_status.run((
                            StatusKind::Ok,
                            i18n.tf(
                                "spaces.status_quotes_found",
                                "Found {count} supporting quote(s).",
                                &[("count", &count.to_string())],
                            ),
                        ));
                    }
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.set(false);
        });
    };

    let handle_pick_index_dir = move |_| {
        wasm_bindgen_futures::spawn_local(async move {
            let Some(dir) = tauri_api::pick_output_dir().await else {
                return;
            };
            let idx_path = default_index_path_for_dir(&dir);
            storage_set(INDEX_DIR_STORAGE_KEY, &dir);
            storage_set(INDEX_FILE_STORAGE_KEY, &idx_path);
            set_index_dir.set(dir);
            set_index_file.set(idx_path);
            set_index_report.set(None);
            set_index_hits.set(Vec::new());
        });
    };

    let handle_build_index = move |_| {
        let dir = index_dir.get_untracked().trim().to_string();
        let idx = index_file.get_untracked().trim().to_string();
        if dir.is_empty() || idx.is_empty() {
            return;
        }
        let rec = index_recursive.get_untracked();
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::build_or_update_search_index(&dir, &idx, rec).await {
                Ok(rep) => {
                    let msg = i18n.tf(
                        "spaces.status_index_built",
                        "Indexed {total} PDF(s) ({updated} updated, {skipped} unchanged, {pruned} pruned).",
                        &[
                            ("total", &rep.total_documents.to_string()),
                            ("updated", &rep.indexed_documents.to_string()),
                            ("skipped", &rep.skipped_unchanged.to_string()),
                            ("pruned", &rep.pruned_documents.to_string()),
                        ],
                    );
                    set_index_report.set(Some(rep));
                    on_status.run((StatusKind::Ok, msg));
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.set(false);
        });
    };

    let handle_search_index = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let idx = index_file.get_untracked().trim().to_string();
        let q = index_query.get_untracked().trim().to_string();
        if idx.is_empty() || q.is_empty() {
            return;
        }
        set_busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match tauri_api::search_local_index(&idx, &q, 30).await {
                Ok(hits) => {
                    let count = hits.len();
                    set_index_hits.set(hits);
                    on_status.run((
                        if count > 0 {
                            StatusKind::Ok
                        } else {
                            StatusKind::Idle
                        },
                        i18n.tf(
                            "spaces.status_index_hits",
                            "Found {count} hit(s) in local index.",
                            &[("count", &count.to_string())],
                        ),
                    ));
                }
                Err(err) => on_status.run((StatusKind::Err, err)),
            }
            set_busy.set(false);
        });
    };

    view! {
        <div class="home-main" style="padding:20px 28px 36px">
            <div class="hero-banner" style="padding:24px 26px">
                <div style="display:flex;justify-content:space-between;align-items:center;flex-wrap:wrap;gap:14px">
                    <div>
                        <h1 style="font-size:22px;font-weight:750;color:#ffffff;letter-spacing:-0.02em">
                            {move || i18n.t("spaces.title", "PDF Spaces")}
                        </h1>
                        <p style="color:rgba(255,255,255,0.84);margin-top:5px;font-size:13px;max-width:620px;line-height:1.45">
                            {move || i18n.t("spaces.subtitle", "Group multiple PDFs to search across documents, extract key points, or combine into one file.")}
                        </p>
                    </div>
                    <div style="display:flex;gap:8px;flex-wrap:wrap">
                        <button
                            type="button"
                            class="btn btn-primary"
                            disabled=move || busy.get()
                            on:click=handle_add_files
                        >
                            {svg_icon(IC_FOLDER, 14, "currentColor")}
                            <span>{move || i18n.t("spaces.add_pdfs", "Add PDFs to Space")}</span>
                        </button>
                        <button
                            type="button"
                            class="btn"
                            disabled=move || busy.get() || active_files.get().is_empty()
                            on:click=handle_summarize_all
                            style="background:rgba(255,255,255,0.14);border-color:rgba(255,255,255,0.28);color:#ffffff"
                        >
                            {svg_icon(IC_SPARKLES, 14, "currentColor")}
                            <span>{move || i18n.t("spaces.summarize_all", "Summarize All")}</span>
                        </button>
                        <button
                            type="button"
                            class="btn"
                            disabled=move || busy.get() || active_files.get().is_empty()
                            on:click=handle_copy_bibtex_all
                            style="background:rgba(255,255,255,0.14);border-color:rgba(255,255,255,0.28);color:#ffffff"
                        >
                            {svg_icon(IC_COPY, 14, "currentColor")}
                            <span>{move || i18n.t("spaces.copy_bibtex", "Copy BibTeX")}</span>
                        </button>
                        <button
                            type="button"
                            class="btn"
                            disabled=move || { busy.get() || active_files.get().len() < 2 }
                            on:click=handle_combine_space
                            style="background:rgba(255,255,255,0.14);border-color:rgba(255,255,255,0.28);color:#ffffff"
                        >
                            {svg_icon(IC_LAYERS, 14, "currentColor")}
                            <span>{move || i18n.t("spaces.combine_all", "Combine All")}</span>
                        </button>
                    </div>
                </div>

                // Space switcher + create new Space
                <div style="display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap">
                    <div class="all-tools-pills" role="tablist" aria-label=move || i18n.t("spaces.title", "PDF Spaces")>
                        {move || {
                            let list = spaces.get();
                            let multi = list.len() > 1;
                            let current_id = active_space_id.get();
                            list.into_iter()
                                .map(|space| {
                                    let is_active = space.id == current_id;
                                    let sid_select = space.id.clone();
                                    let sid_delete = space.id.clone();
                                    let count = space.files.len();
                                    let display_name = if space.id == "default-space" && space.name == "Default Space" {
                                        i18n.t("spaces.default_name", "Default Space")
                                    } else {
                                        space.name.clone()
                                    };
                                    let del_aria = i18n.tf("spaces.delete_aria", "Delete space {name}", &[("name", &display_name)]);
                                    view! {
                                        <div style="display:inline-flex;align-items:center;gap:4px">
                                            <button
                                                type="button"
                                                role="tab"
                                                aria-selected=if is_active { "true" } else { "false" }
                                                class=if is_active { "all-tools-pill active" } else { "all-tools-pill" }
                                                on:click=move |_| {
                                                    set_active_space_id.set(sid_select.clone());
                                                    set_cross_hits.set(Vec::new());
                                                    set_quote_hits.set(Vec::new());
                                                }
                                            >
                                                {format!("{display_name} ({count})")}
                                            </button>
                                            {multi.then(|| view! {
                                                <button
                                                    type="button"
                                                    class="mini-btn danger"
                                                    title=move || i18n.t("spaces.delete_space", "Delete Space")
                                                    aria-label=del_aria
                                                    style="color:rgba(255,255,255,0.75)"
                                                    on:click=move |_| handle_delete_space(sid_delete.clone())
                                                >
                                                    {svg_icon(IC_X, 12, "currentColor")}
                                                </button>
                                            })}
                                        </div>
                                    }
                                })
                                .collect_view()
                        }}
                    </div>

                    <form
                        on:submit=handle_create_space
                        style="display:flex;align-items:center;gap:6px"
                    >
                        <input
                            type="text"
                            class="input"
                            prop:value=move || new_space_name.get()
                            on:input=move |ev| set_new_space_name.set(event_target_value(&ev))
                            placeholder=move || i18n.t("spaces.new_placeholder", "New space name…")
                            style="width:170px;background:rgba(16,12,18,0.65);border-color:rgba(255,255,255,0.24);color:#ffffff"
                        />
                        <button
                            type="submit"
                            class="btn btn-sm"
                            disabled=move || new_space_name.get().trim().is_empty()
                            style="background:rgba(255,255,255,0.14);border-color:rgba(255,255,255,0.28);color:#ffffff"
                        >
                            {svg_icon(IC_PLUS, 13, "currentColor")}
                            <span>{move || i18n.t("spaces.new_space", "New Space")}</span>
                        </button>
                    </form>
                </div>

                <form
                    on:submit=handle_cross_search
                    style="display:flex;gap:8px;align-items:center"
                >
                    <input
                        type="text"
                        class="input"
                        prop:value=move || query.get()
                        on:input=move |ev| set_query.set(event_target_value(&ev))
                        placeholder=move || i18n.t("spaces.search_placeholder", "Search a keyword across all PDFs in this Space…")
                        style="background:rgba(16,12,18,0.72);border-color:rgba(255,255,255,0.24);color:#ffffff"
                    />
                    <button
                        type="submit"
                        class="btn btn-primary"
                        disabled=move || busy.get() || active_files.get().is_empty() || query.get().trim().is_empty()
                    >
                        {svg_icon(IC_SEARCH, 14, "currentColor")}
                        <span>{move || i18n.t("spaces.search_btn", "Search Space")}</span>
                    </button>
                    <button
                        type="button"
                        class="btn"
                        disabled=move || busy.get() || active_files.get().is_empty() || query.get().trim().is_empty()
                        on:click=handle_find_quotes
                        style="background:rgba(255,255,255,0.14);border-color:rgba(255,255,255,0.28);color:#ffffff;white-space:nowrap"
                    >
                        {svg_icon(IC_BOOKMARK, 14, "currentColor")}
                        <span>{move || i18n.t("spaces.find_quotes", "Find Quotes")}</span>
                    </button>
                </form>
            </div>

            // Quick Stats Header
            <div class="spaces-stats-grid" aria-label=move || i18n.t("spaces.stats_aria", "PDF Space statistics")>
                <div class="spaces-stat-card">
                    <div
                        class="spaces-stat-icon"
                        style="background:var(--crimson-soft);color:var(--crimson-text)"
                    >
                        {svg_icon(IC_LAYERS, 18, "currentColor")}
                    </div>
                    <div>
                        <div class="spaces-stat-value">{move || stats.get().0}</div>
                        <div class="spaces-stat-label">{move || i18n.t("spaces.stat_files", "Total Files")}</div>
                    </div>
                </div>

                <div class="spaces-stat-card">
                    <div
                        class="spaces-stat-icon"
                        style="background:var(--blue-soft);color:var(--blue)"
                    >
                        {svg_icon(IC_FILE, 18, "currentColor")}
                    </div>
                    <div>
                        <div class="spaces-stat-value">{move || stats.get().1}</div>
                        <div class="spaces-stat-label">{move || i18n.t("spaces.stat_pages", "Total Pages")}</div>
                    </div>
                </div>

                <div class="spaces-stat-card">
                    <div
                        class="spaces-stat-icon"
                        style="background:var(--purple-soft);color:var(--purple)"
                    >
                        {svg_icon(IC_FOLDER, 18, "currentColor")}
                    </div>
                    <div>
                        <div class="spaces-stat-value">{move || format_bytes(stats.get().2)}</div>
                        <div class="spaces-stat-label">{move || i18n.t("spaces.stat_size", "Total Size")}</div>
                    </div>
                </div>

                <div class="spaces-stat-card">
                    <div
                        class="spaces-stat-icon"
                        style="background:var(--green-soft);color:var(--green-text)"
                    >
                        {svg_icon(IC_CHECK, 18, "currentColor")}
                    </div>
                    <div>
                        <div class="spaces-stat-value">
                            {move || {
                                let (total, _, _, summarized) = stats.get();
                                format!("{summarized} / {total}")
                            }}
                        </div>
                        <div class="spaces-stat-label">{move || i18n.t("spaces.stat_summarized", "Summarized")}</div>
                    </div>
                </div>
            </div>

            // Persistent Local Folder Search Index (Offline JSON)
            <section class="home-panel" style="margin-top:16px">
                <div class="home-panel-header">
                    <div>
                        <h2>{move || i18n.t("spaces.index_title", "Folder Search Index (Offline)")}</h2>
                        <p class="home-panel-sub">
                            {move || i18n.t("spaces.index_sub", "Build an incremental local index for a folder of PDFs to search instantly across large collections.")}
                        </p>
                    </div>
                    <div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">
                        <label style="display:inline-flex;align-items:center;gap:5px;font-size:12px;color:var(--text-muted);cursor:pointer">
                            <input
                                type="checkbox"
                                prop:checked=move || index_recursive.get()
                                on:change=move |ev| set_index_recursive.set(event_target_checked(&ev))
                            />
                            <span>{move || i18n.t("spaces.index_recursive", "Subfolders")}</span>
                        </label>
                        <button
                            type="button"
                            class="btn btn-sm"
                            disabled=move || busy.get()
                            on:click=handle_pick_index_dir
                        >
                            {svg_icon(IC_FOLDER, 13, "currentColor")}
                            <span>{move || i18n.t("spaces.index_pick_folder", "Pick Folder")}</span>
                        </button>
                        <button
                            type="button"
                            class="btn btn-sm btn-primary"
                            disabled=move || busy.get() || index_dir.get().trim().is_empty()
                            on:click=handle_build_index
                        >
                            {svg_icon(IC_LAYERS, 13, "currentColor")}
                            <span>{move || i18n.t("spaces.index_build", "Build / Update Index")}</span>
                        </button>
                    </div>
                </div>

                <Show when=move || !index_dir.get().trim().is_empty()>
                    <div style="font-size:11.5px;color:var(--text-muted);margin-bottom:8px;word-break:break-all">
                        {move || format!("{} -> {}", index_dir.get(), index_file.get())}
                    </div>
                </Show>

                {move || index_report.get().map(|rep| view! {
                    <div style="font-size:11.5px;color:var(--green-text);margin-bottom:8px">
                        {i18n.tf(
                            "spaces.status_index_built",
                            "Indexed {total} PDF(s) ({updated} updated, {skipped} unchanged, {pruned} pruned).",
                            &[
                                ("total", &rep.total_documents.to_string()),
                                ("updated", &rep.indexed_documents.to_string()),
                                ("skipped", &rep.skipped_unchanged.to_string()),
                                ("pruned", &rep.pruned_documents.to_string()),
                            ],
                        )}
                    </div>
                })}

                <form on:submit=handle_search_index style="display:flex;gap:8px;align-items:center">
                    <input
                        type="text"
                        class="input"
                        prop:value=move || index_query.get()
                        on:input=move |ev| set_index_query.set(event_target_value(&ev))
                        placeholder=move || i18n.t("spaces.index_query_placeholder", "Search terms in your indexed folder…")
                    />
                    <button
                        type="submit"
                        class="btn btn-sm btn-primary"
                        disabled=move || busy.get() || index_file.get().trim().is_empty() || index_query.get().trim().is_empty()
                        style="white-space:nowrap"
                    >
                        {svg_icon(IC_SEARCH, 13, "currentColor")}
                        <span>{move || i18n.t("spaces.index_search_btn", "Search Index")}</span>
                    </button>
                </form>

                <Show when=move || !index_hits.get().is_empty()>
                    <div style="margin-top:10px">
                        {move || {
                            index_hits
                                .get()
                                .into_iter()
                                .map(|h| {
                                    let open_path = h.path.clone();
                                    let fname = path_basename(&h.path);
                                    let page_s = h.page_number.to_string();
                                    let cnt = h.match_count.to_string();
                                    view! {
                                        <div class="space-hit-row">
                                            <div style="display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap">
                                                <div style="display:flex;align-items:center;gap:8px;min-width:0;flex-wrap:wrap">
                                                    {svg_icon(IC_FILE, 14, "var(--crimson-text)")}
                                                    <strong style="color:var(--text)">{fname}</strong>
                                                    <span class="all-tools-category-count">
                                                        {move || i18n.tf("common.page_n_colon", "Page {page}:", &[("page", &page_s)])}
                                                    </span>
                                                    <span class="all-tools-category-count">
                                                        {move || i18n.tf("spaces.hit_count", "{count} hit(s)", &[("count", &cnt)])}
                                                    </span>
                                                </div>
                                                <button
                                                    type="button"
                                                    class="btn btn-sm"
                                                    on:click=move |_| on_open_pdf.run(open_path.clone())
                                                >
                                                    {svg_icon(IC_ARROW_RIGHT, 12, "currentColor")}
                                                    <span>{move || i18n.t("common.open", "Open")}</span>
                                                </button>
                                            </div>
                                            <div class="space-hit-snippet">
                                                {format!("\u{2026}{}\u{2026}", h.snippet)}
                                            </div>
                                        </div>
                                    }
                                })
                                .collect_view()
                        }}
                    </div>
                </Show>
            </section>

            <Show when=move || !quote_hits.get().is_empty()>
                <section class="home-panel" style="margin-top:16px">
                    <div class="home-panel-header">
                        <div>
                            <h2>{move || i18n.t("spaces.quotes_title", "Supporting Quotes")}</h2>
                            <p class="home-panel-sub">
                                {move || {
                                    let count = quote_hits.get().len();
                                    let total = active_files.get().len();
                                    i18n.tf(
                                        "spaces.quotes_sub",
                                        "Ranked {count} quote(s) across {total} document(s)",
                                        &[("count", &count.to_string()), ("total", &total.to_string())],
                                    )
                                }}
                            </p>
                        </div>
                        <button
                            type="button"
                            class="btn btn-sm"
                            on:click=move |_| set_quote_hits.set(Vec::new())
                        >
                            {move || i18n.t("spaces.clear_results", "Clear results")}
                        </button>
                    </div>
                    <div>
                        {move || {
                            quote_hits
                                .get()
                                .into_iter()
                                .map(|q| {
                                    let open_path = q.path.clone();
                                    let quote_copy = format!("\"{}\" {}", q.quote, q.inline_citation);
                                    let bib_copy = q.citation.bibtex.clone();
                                    let file_name_copy = q.file_name.clone();
                                    let page_s = q.page_number.to_string();
                                    let score_pct = format!("{}%", (q.score * 100.0).round() as u32);
                                    view! {
                                        <div class="space-hit-row">
                                            <div style="display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap">
                                                <div style="display:flex;align-items:center;gap:8px;min-width:0;flex-wrap:wrap">
                                                    {svg_icon(IC_BOOKMARK, 14, "var(--crimson-text)")}
                                                    <strong style="color:var(--text)">{q.file_name}</strong>
                                                    <span class="all-tools-category-count">
                                                        {move || i18n.tf("common.page_n_colon", "Page {page}:", &[("page", &page_s)])}
                                                    </span>
                                                    <span class="all-tools-category-count">{q.inline_citation}</span>
                                                    <span class="all-tools-category-count">{score_pct}</span>
                                                </div>
                                                <div style="display:flex;gap:6px;flex-wrap:wrap">
                                                    <button
                                                        type="button"
                                                        class="btn btn-sm"
                                                        on:click=move |_| {
                                                            if copy_text_to_clipboard(&quote_copy) {
                                                                on_status.run((
                                                                    StatusKind::Ok,
                                                                    i18n.t("spaces.status_quote_copied", "Copied quote and citation."),
                                                                ));
                                                            } else {
                                                                on_status.run((
                                                                    StatusKind::Idle,
                                                                    i18n.t("studio.status.clipboard_unavail", "Clipboard API unavailable in this view."),
                                                                ));
                                                            }
                                                        }
                                                    >
                                                        {svg_icon(IC_COPY, 12, "currentColor")}
                                                        <span>{move || i18n.t("spaces.copy_quote_cite", "Copy Quote + Cite")}</span>
                                                    </button>
                                                    <button
                                                        type="button"
                                                        class="btn btn-sm"
                                                        on:click=move |_| {
                                                            if copy_text_to_clipboard(&bib_copy) {
                                                                on_status.run((
                                                                    StatusKind::Ok,
                                                                    i18n.tf(
                                                                        "spaces.status_cite_copied",
                                                                        "Copied BibTeX citation for {name}.",
                                                                        &[("name", &file_name_copy)],
                                                                    ),
                                                                ));
                                                            } else {
                                                                on_status.run((
                                                                    StatusKind::Idle,
                                                                    i18n.t("studio.status.clipboard_unavail", "Clipboard API unavailable in this view."),
                                                                ));
                                                            }
                                                        }
                                                    >
                                                        {svg_icon(IC_CLIPBOARD, 12, "currentColor")}
                                                        <span>{move || i18n.t("spaces.cite_one", "Cite")}</span>
                                                    </button>
                                                    <button
                                                        type="button"
                                                        class="btn btn-sm"
                                                        on:click=move |_| on_open_pdf.run(open_path.clone())
                                                    >
                                                        {svg_icon(IC_ARROW_RIGHT, 12, "currentColor")}
                                                        <span>{move || i18n.t("common.open", "Open")}</span>
                                                    </button>
                                                </div>
                                            </div>
                                            <div class="space-hit-snippet" style="margin-top:6px;line-height:1.5">
                                                {format!("\"{}\"", q.quote)}
                                            </div>
                                        </div>
                                    }
                                })
                                .collect_view()
                        }}
                    </div>
                </section>
            </Show>

            <Show when=move || !cross_hits.get().is_empty()>
                <section class="home-panel" style="margin-top:16px">
                    <div class="home-panel-header">
                        <div>
                            <h2>{move || i18n.t("spaces.results_title", "Cross-File Search Results")}</h2>
                            <p class="home-panel-sub">
                                {move || {
                                    let matched = cross_hits.get().len();
                                    let total = active_files.get().len();
                                    i18n.tf(
                                        "spaces.results_sub",
                                        "Matched in {matched} of {total} document(s)",
                                        &[("matched", &matched.to_string()), ("total", &total.to_string())],
                                    )
                                }}
                            </p>
                        </div>
                        <button
                            type="button"
                            class="btn btn-sm"
                            on:click=move |_| set_cross_hits.set(Vec::new())
                        >
                            {move || i18n.t("spaces.clear_results", "Clear results")}
                        </button>
                    </div>
                    <div>
                        {move || {
                            cross_hits
                                .get()
                                .into_iter()
                                .map(|res| {
                                    let open_path = res.path.clone();
                                    let hit_len = res.hits.len();
                                    view! {
                                        <div class="space-hit-row">
                                            <div style="display:flex;justify-content:space-between;align-items:center;gap:10px">
                                                <div style="display:flex;align-items:center;gap:8px;min-width:0">
                                                    {svg_icon(IC_FILE, 15, "var(--crimson-text)")}
                                                    <strong style="color:var(--text)">{res.file}</strong>
                                                    <span class="all-tools-category-count">
                                                        {move || i18n.tf("spaces.hit_count", "{count} hit(s)", &[("count", &hit_len.to_string())])}
                                                    </span>
                                                </div>
                                                <button
                                                    type="button"
                                                    class="btn btn-sm"
                                                    on:click=move |_| on_open_pdf.run(open_path.clone())
                                                >
                                                    {svg_icon(IC_ARROW_RIGHT, 12, "currentColor")}
                                                    <span>{move || i18n.t("common.open", "Open")}</span>
                                                </button>
                                            </div>
                                            {res.hits
                                                .into_iter()
                                                .take(4)
                                                .map(|h| {
                                                    view! {
                                                        <div class="space-hit-snippet">
                                                            <strong style="color:var(--text)">
                                                                {move || i18n.tf("common.page_n_colon", "Page {page}:", &[("page", &h.page_number.to_string())])}
                                                            </strong>
                                                            {format!(" \u{2026}{}\u{2026}", h.snippet)}
                                                        </div>
                                                    }
                                                })
                                                .collect_view()}
                                        </div>
                                    }
                                })
                                .collect_view()
                        }}
                    </div>
                </section>
            </Show>

            <section class="home-panel" style="margin-top:16px">
                <div class="home-panel-header">
                    <div>
                        <h2>
                            {move || {
                                let space = active_space.get();
                                let display_name = if space.id == "default-space" && space.name == "Default Space" {
                                    i18n.t("spaces.default_name", "Default Space")
                                } else {
                                    space.name
                                };
                                i18n.tf(
                                    "spaces.files_in",
                                    "Files in {name} ({count})",
                                    &[("name", &display_name), ("count", &space.files.len().to_string())],
                                )
                            }}
                        </h2>
                    </div>
                    <Show when=move || !active_files.get().is_empty()>
                        <button
                            type="button"
                            class="btn btn-sm btn-danger"
                            disabled=move || busy.get()
                            on:click=move |_| {
                                let sid = active_space_id.get_untracked();
                                set_spaces.update(|list| {
                                    if let Some(space) = list.iter_mut().find(|s| s.id == sid) {
                                        space.files.clear();
                                    }
                                });
                                set_cross_hits.set(Vec::new());
                                set_quote_hits.set(Vec::new());
                            }
                        >
                            {svg_icon(IC_TRASH, 13, "currentColor")}
                            <span>{move || i18n.t("spaces.clear_space", "Clear Space")}</span>
                        </button>
                    </Show>
                </div>

                {move || {
                    let files = active_files.get();
                    if files.is_empty() {
                        view! {
                            <div class="recent-empty-drop">
                                <div class="recent-empty-icon">
                                    {svg_icon(IC_FOLDER, 22, "currentColor")}
                                </div>
                                <strong style="font-size:14px;color:var(--text)">
                                    {move || i18n.t("spaces.empty_title", "Your PDF Space is empty")}
                                </strong>
                                <p style="font-size:12.5px;max-width:380px;line-height:1.5">
                                    {move || i18n.t("spaces.empty_desc", "Add two or more PDFs to search across documents, extract key points, or merge them into one file.")}
                                </p>
                                <button
                                    type="button"
                                    class="btn btn-primary"
                                    disabled=move || busy.get()
                                    on:click=handle_add_files
                                >
                                    {svg_icon(IC_FOLDER, 14, "currentColor")}
                                    <span>{move || i18n.t("spaces.add_pdfs", "Add PDFs to Space")}</span>
                                </button>
                            </div>
                        }
                        .into_any()
                    } else {
                        view! {
                            <div class="spaces-file-grid">
                                {files
                                    .into_iter()
                                    .map(|f| {
                                        let path_open = f.meta.file_path.clone();
                                        let path_sum = f.meta.file_path.clone();
                                        let path_cite = f.meta.file_path.clone();
                                        let path_rm = f.meta.file_path.clone();
                                        let name_sum = f.meta.file_name.clone();
                                        let name_cite = f.meta.file_name.clone();
                                        let name_title = f.meta.file_name.clone();
                                        let name_open_aria = i18n.tf("spaces.open_aria", "Open {name}", &[("name", &f.meta.file_name)]);
                                        let name_rm_aria = i18n.tf("spaces.remove_aria", "Remove {name}", &[("name", &f.meta.file_name)]);
                                        let page_count_s = f.meta.page_count.to_string();
                                        let size_s = format_bytes(f.meta.file_size_bytes);
                                        let summary = f.summary;

                                        view! {
                                            <div class="space-file-card">
                                                <div style="display:flex;justify-content:space-between;align-items:flex-start;gap:8px">
                                                    <div style="display:flex;align-items:center;gap:10px;min-width:0;flex:1">
                                                        <div class="pdf-file-badge">"PDF"</div>
                                                        <div style="min-width:0;flex:1">
                                                            <div class="recent-title" title=name_title>
                                                                {f.meta.file_name}
                                                            </div>
                                                            <div class="recent-sub">
                                                                {move || i18n.tf(
                                                                    "spaces.file_meta",
                                                                    "{pages} page(s) · {size}",
                                                                    &[("pages", &page_count_s), ("size", &size_s)],
                                                                )}
                                                            </div>
                                                        </div>
                                                    </div>
                                                    <div style="display:flex;gap:3px;flex-shrink:0">
                                                        <button
                                                            type="button"
                                                            class="mini-btn"
                                                            title=move || i18n.t("spaces.summarize_one", "Summarize")
                                                            disabled=move || busy.get()
                                                            on:click=move |_| {
                                                                handle_summarize_one(path_sum.clone(), name_sum.clone());
                                                            }
                                                        >
                                                            {svg_icon(IC_SPARKLES, 14, "#a78bfa")}
                                                        </button>
                                                        <button
                                                            type="button"
                                                            class="mini-btn"
                                                            title=move || i18n.t("spaces.cite_one", "Cite")
                                                            aria-label=move || i18n.t("spaces.cite_one", "Cite")
                                                            disabled=move || busy.get()
                                                            on:click=move |_| {
                                                                handle_cite_one(path_cite.clone(), name_cite.clone());
                                                            }
                                                        >
                                                            {svg_icon(IC_BOOKMARK, 14, "currentColor")}
                                                        </button>
                                                        <button
                                                            type="button"
                                                            class="mini-btn"
                                                            title=move || i18n.t("home.open_in_tab", "Open in tab")
                                                            aria-label=name_open_aria
                                                            on:click=move |_| on_open_pdf.run(path_open.clone())
                                                        >
                                                            {svg_icon(IC_ARROW_RIGHT, 14, "currentColor")}
                                                        </button>
                                                        <button
                                                            type="button"
                                                            class="mini-btn danger"
                                                            title=move || i18n.t("spaces.remove_from_space", "Remove from space")
                                                            aria-label=name_rm_aria
                                                            on:click=move |_| {
                                                                let sid = active_space_id.get_untracked();
                                                                let target = path_rm.clone();
                                                                set_spaces.update(|list| {
                                                                    if let Some(space) = list.iter_mut().find(|s| s.id == sid) {
                                                                        space.files.retain(|x| x.meta.file_path != target);
                                                                    }
                                                                });
                                                            }
                                                        >
                                                            {svg_icon(IC_TRASH, 14, "currentColor")}
                                                        </button>
                                                    </div>
                                                </div>

                                                {match summary {
                                                    Some(sum) => {
                                                        let words_s = sum.word_count.to_string();
                                                        let mins_s = sum.estimated_read_minutes.to_string();
                                                        view! {
                                                        <div class="space-summary-box">
                                                            <div class="space-summary-meta">
                                                                {move || i18n.tf(
                                                                    "spaces.read_meta",
                                                                    "{words} words · ~{mins} min read",
                                                                    &[("words", &words_s), ("mins", &mins_s)],
                                                                )}
                                                            </div>
                                                            <ul class="space-summary-list">
                                                                {sum.key_points
                                                                    .into_iter()
                                                                    .map(|pt| view! { <li>{pt}</li> })
                                                                    .collect_view()}
                                                            </ul>
                                                        </div>
                                                    }
                                                    .into_any()
                                                    },
                                                    None => view! {
                                                        <div style="font-size:11.5px;color:var(--text-faint);padding-top:4px;border-top:1px solid var(--border-subtle)">
                                                            {move || i18n.tf(
                                                                "spaces.empty_summary_hint",
                                                                "Click the sparkle icon or {action} above to extract key points.",
                                                                &[("action", &i18n.t("spaces.summarize_all", "Summarize All"))],
                                                            )}
                                                        </div>
                                                    }
                                                    .into_any(),
                                                }}
                                            </div>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        }
                        .into_any()
                    }
                }}
            </section>
        </div>
    }
}
