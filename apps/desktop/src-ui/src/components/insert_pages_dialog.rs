//! Insert-pages dialog: several source files, a page selection per file,
//! and one destination in the open document.
//!
//! Files are probed through the backend when added, so the table shows the
//! real name, size, and page count before anything is written. The page
//! selection uses the same syntax the backend parses (`"1,5-9,12"`,
//! reversed ranges keep their written order, duplicates are kept); it is
//! validated here for immediate feedback and again in the backend, which
//! stays the authority.

use crate::i18n::use_i18n;
use crate::icons::*;
use crate::tauri_api::{self, InsertDestination, InsertSource, format_bytes};
use leptos::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DestKind {
    Before,
    After,
    Start,
    End,
}

#[derive(Debug, Clone)]
struct InsertRow {
    id: u64,
    path: String,
    name: String,
    size_bytes: Option<u64>,
    page_count: Option<u32>,
    spec: String,
    loading: bool,
    error: Option<String>,
}

/// Why a page selection was rejected, in terms the dialog can localize.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SpecError {
    Empty,
    BadToken(String),
    OutOfRange(u32),
}

/// Mirror of the backend page-range parser: comma-separated pages and
/// ranges, whitespace tolerated, reversed ranges kept in written order.
/// Shared with the organize grid's select-by-range field.
pub(crate) fn parse_spec(spec: &str, total_pages: u32) -> Result<Vec<u32>, SpecError> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(SpecError::Empty);
    }
    let mut result = Vec::new();
    for part in trimmed.split(',') {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        if let Some((start_s, end_s)) = token.split_once('-') {
            let start: u32 = start_s
                .trim()
                .parse()
                .map_err(|_| SpecError::BadToken(token.to_string()))?;
            let end: u32 = end_s
                .trim()
                .parse()
                .map_err(|_| SpecError::BadToken(token.to_string()))?;
            for page in [start, end] {
                if page == 0 || page > total_pages {
                    return Err(SpecError::OutOfRange(page));
                }
            }
            if start <= end {
                result.extend(start..=end);
            } else {
                result.extend((end..=start).rev());
            }
        } else {
            let page: u32 = token
                .parse()
                .map_err(|_| SpecError::BadToken(token.to_string()))?;
            if page == 0 || page > total_pages {
                return Err(SpecError::OutOfRange(page));
            }
            result.push(page);
        }
    }
    if result.is_empty() {
        return Err(SpecError::Empty);
    }
    Ok(result)
}

fn default_spec(page_count: u32) -> String {
    if page_count <= 1 {
        "1".to_string()
    } else {
        format!("1-{page_count}")
    }
}

fn file_name_of(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_string()
}

#[component]
pub fn InsertPagesDialog(
    /// Tab id of the open document the pages are inserted into.
    base_tab_id: Signal<String>,
    /// Path of the open document the pages are inserted into.
    base_path: Signal<String>,
    /// Page count of the open document, for destination validation.
    total_pages: Signal<u32>,
    /// Page the dialog was opened from; the destination starts after it.
    initial_after_page: u32,
    /// Mirrors whether an insertion is running, so the parent does not
    /// close the dialog out from under it (Escape).
    busy_mirror: RwSignal<bool>,
    /// `(tab_id, source_path, output_path, inserted_count)` once the insertion succeeded.
    on_done: Callback<(String, String, String, u32)>,
    on_close: Callback<()>,
) -> impl IntoView {
    let i18n = use_i18n();
    let rows = RwSignal::new(Vec::<InsertRow>::new());
    let next_id = StoredValue::new(1u64);
    // Opened "before the first page" arrives as after-page 0; present it
    // as before page 1, which is the same destination in dialog terms.
    let dest_kind = RwSignal::new(if initial_after_page == 0 {
        DestKind::Before
    } else {
        DestKind::After
    });
    let dest_page = RwSignal::new(
        initial_after_page
            .clamp(1, total_pages.get_untracked().max(1))
            .to_string(),
    );
    let busy = RwSignal::new(false);
    Effect::new(move |_| {
        busy_mirror.set(busy.get());
    });
    let form_error = RwSignal::new(None::<String>);

    let spec_error_text = move |row: &InsertRow, err: &SpecError| -> String {
        match err {
            SpecError::Empty => i18n.tf(
                "org.insert_error_empty_range",
                "Enter the pages to insert for {file} (for example 1, 5-9, 12).",
                &[("file", &row.name)],
            ),
            SpecError::BadToken(token) => i18n.tf(
                "org.insert_error_bad_token",
                "\"{token}\" is not a valid page or range for {file}.",
                &[("token", token), ("file", &row.name)],
            ),
            SpecError::OutOfRange(page) => i18n.tf(
                "org.insert_error_out_of_range",
                "Page {page} is out of range for {file}, which has {total} page(s).",
                &[
                    ("page", &page.to_string()),
                    ("file", &row.name),
                    ("total", &row.page_count.unwrap_or(0).to_string()),
                ],
            ),
        }
    };

    // Live per-row validation, shown under the row it belongs to.
    let row_error = move |row: &InsertRow| -> Option<String> {
        if let Some(err) = &row.error {
            return Some(err.clone());
        }
        let total = row.page_count?;
        parse_spec(&row.spec, total)
            .err()
            .map(|err| spec_error_text(row, &err))
    };

    let selected_total = Signal::derive(move || {
        rows.with(|list| {
            list.iter()
                .filter_map(|row| {
                    row.page_count
                        .and_then(|total| parse_spec(&row.spec, total).ok())
                        .map(|pages| pages.len() as u32)
                })
                .sum::<u32>()
        })
    });

    let can_confirm = Signal::derive(move || {
        !busy.get()
            && rows.with(|list| {
                !list.is_empty()
                    && list.iter().all(|row| {
                        !row.loading
                            && row.error.is_none()
                            && row
                                .page_count
                                .is_some_and(|total| parse_spec(&row.spec, total).is_ok())
                    })
            })
    });

    let add_files = move |_| {
        if busy.get_untracked() {
            return;
        }
        wasm_bindgen_futures::spawn_local(async move {
            let picked = tauri_api::pick_insertable_files().await;
            for path in picked {
                let id = next_id.get_value();
                next_id.set_value(id + 1);
                rows.update(|list| {
                    list.push(InsertRow {
                        id,
                        name: file_name_of(&path),
                        path: path.clone(),
                        size_bytes: None,
                        page_count: None,
                        spec: String::new(),
                        loading: true,
                        error: None,
                    });
                });
                match tauri_api::probe_insert_file(&path).await {
                    Ok(info) => rows.update(|list| {
                        if let Some(row) = list.iter_mut().find(|r| r.id == id) {
                            row.name = info.name;
                            row.size_bytes = Some(info.size_bytes);
                            row.page_count = Some(info.page_count);
                            if row.spec.trim().is_empty() {
                                row.spec = default_spec(info.page_count);
                            }
                            row.loading = false;
                        }
                    }),
                    Err(err) => {
                        let name = file_name_of(&path);
                        let text = i18n.tf(
                            "org.insert_error_probe",
                            "Could not read {file}: {error}",
                            &[("file", &name), ("error", &err)],
                        );
                        rows.update(|list| {
                            if let Some(row) = list.iter_mut().find(|r| r.id == id) {
                                row.loading = false;
                                row.error = Some(text);
                            }
                        });
                    }
                }
            }
        });
    };

    let move_row = move |index: usize, delta: isize| {
        rows.update(|list| {
            let target = index as isize + delta;
            if target < 0 || target as usize >= list.len() {
                return;
            }
            list.swap(index, target as usize);
        });
    };

    let confirm = move |_| {
        if !can_confirm.get_untracked() {
            if rows.with_untracked(Vec::is_empty) {
                form_error.set(Some(
                    i18n.t("org.insert_error_no_files", "Add at least one file first."),
                ));
            }
            return;
        }
        let total = total_pages.get_untracked().max(1);
        let destination = match dest_kind.get_untracked() {
            DestKind::Start => InsertDestination::Start,
            DestKind::End => InsertDestination::End,
            kind @ (DestKind::Before | DestKind::After) => {
                let page = dest_page
                    .get_untracked()
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|p| (1..=total).contains(p));
                let Some(page) = page else {
                    form_error.set(Some(i18n.tf(
                        "org.insert_error_dest_page",
                        "Enter a page number between 1 and {total}.",
                        &[("total", &total.to_string())],
                    )));
                    return;
                };
                if kind == DestKind::Before {
                    InsertDestination::BeforePage { page }
                } else {
                    InsertDestination::AfterPage { page }
                }
            }
        };
        form_error.set(None);
        let sources: Vec<InsertSource> = rows.with_untracked(|list| {
            list.iter()
                .map(|row| InsertSource {
                    path: row.path.clone(),
                    pages: Some(row.spec.trim().to_string()),
                })
                .collect()
        });
        let src_tab_id = base_tab_id.get_untracked();
        let input = base_path.get_untracked();
        busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            let result = async {
                let out = tauri_api::create_temp_output("insert_pages").await?;
                let count =
                    tauri_api::insert_pages_from_files(&input, &sources, destination, &out).await?;
                Ok::<(String, String, String, u32), String>((src_tab_id, input, out, count))
            }
            .await;
            busy.set(false);
            match result {
                Ok(done) => on_done.run(done),
                Err(err) => form_error.set(Some(err)),
            }
        });
    };

    view! {
        <div
            class="modal-backdrop insert-backdrop"
            on:click=move |_| {
                if !busy.get_untracked() {
                    on_close.run(());
                }
            }
        >
            <div
                class="modal insert-modal"
                role="dialog"
                aria-modal="true"
                aria-label=move || i18n.t("org.insert_dialog_title", "Insert Pages from Files")
                on:click=move |ev: leptos::ev::MouseEvent| ev.stop_propagation()
            >
                <div class="modal-header">
                    <h3>{move || i18n.t("org.insert_dialog_title", "Insert Pages from Files")}</h3>
                    <button
                        type="button"
                        class="mini-btn"
                        disabled=move || busy.get()
                        on:click=move |_| on_close.run(())
                        aria-label=move || i18n.t("common.close", "Close")
                    >
                        {svg_icon(IC_X, 16, "currentColor")}
                    </button>
                </div>

                <div class="insert-toolbar">
                    <button
                        type="button"
                        class="btn btn-sm"
                        disabled=move || busy.get()
                        on:click=add_files
                    >
                        {svg_icon(IC_FILE_PLUS, 14, "currentColor")}
                        <span>{move || i18n.t("org.insert_add_files", "Add Files...")}</span>
                    </button>
                    <span class="insert-hint">
                        {move || i18n.t(
                            "org.insert_range_hint",
                            "Pages to insert use commas and ranges, e.g. 1, 5-9, 12",
                        )}
                    </span>
                </div>

                {move || {
                    if rows.with(Vec::is_empty) {
                        view! {
                            <p class="insert-empty">
                                {move || i18n.t(
                                    "org.insert_empty",
                                    "Add one or more PDF, Word (.docx), or image files to insert their pages.",
                                )}
                            </p>
                        }
                        .into_any()
                    } else {
                        view! {
                            <div class="insert-table-wrap">
                                <table class="insert-table">
                                    <thead>
                                        <tr>
                                            <th>{move || i18n.t("org.insert_col_file", "File")}</th>
                                            <th>{move || i18n.t("org.insert_col_size", "Size")}</th>
                                            <th>{move || i18n.t("org.insert_col_pages", "Pages")}</th>
                                            <th>{move || i18n.t("org.insert_col_selected", "Pages to insert")}</th>
                                            <th aria-hidden="true"></th>
                                        </tr>
                                    </thead>
                                    <tbody>
                                        {move || {
                                            let list = rows.get();
                                            let len = list.len();
                                            list.into_iter()
                                                .enumerate()
                                                .map(|(index, row)| {
                                                    let row_id = row.id;
                                                    let error = row_error(&row);
                                                    let name = row.name.clone();
                                                    let name_up = name.clone();
                                                    let name_down = name.clone();
                                                    let name_remove = name.clone();
                                                    let size_text = row
                                                        .size_bytes
                                                        .map(format_bytes)
                                                        .unwrap_or_else(|| "-".to_string());
                                                    let pages_text = if row.loading {
                                                        i18n.t("org.insert_loading", "Reading file...")
                                                    } else {
                                                        row.page_count
                                                            .map(|n| n.to_string())
                                                            .unwrap_or_else(|| "-".to_string())
                                                    };
                                                    view! {
                                                        <tr class=if error.is_some() { "insert-row invalid" } else { "insert-row" }>
                                                            <td class="insert-file-name" title=row.path.clone()>{name}</td>
                                                            <td>{size_text}</td>
                                                            <td>{pages_text}</td>
                                                            <td>
                                                                <input
                                                                    class="input insert-spec"
                                                                    type="text"
                                                                    dir="ltr"
                                                                    disabled=move || busy.get() || row.loading
                                                                    prop:value=row.spec.clone()
                                                                    aria-label=move || i18n.t("org.insert_col_selected", "Pages to insert")
                                                                    on:input=move |ev| {
                                                                        let value = event_target_value(&ev);
                                                                        rows.update(|list| {
                                                                            if let Some(r) = list.iter_mut().find(|r| r.id == row_id) {
                                                                                r.spec = value;
                                                                            }
                                                                        });
                                                                    }
                                                                />
                                                            </td>
                                                            <td>
                                                                <div class="insert-row-actions">
                                                                    <button
                                                                        type="button"
                                                                        class="mini-btn"
                                                                        disabled=move || busy.get() || index == 0
                                                                        on:click=move |_| move_row(index, -1)
                                                                        title=move || i18n.t("org.insert_move_up", "Move up")
                                                                        aria-label=move || i18n.tf("org.insert_move_up_aria", "Move {file} up", &[("file", &name_up)])
                                                                    >
                                                                        {svg_icon(IC_CHEVRON_UP, 14, "currentColor")}
                                                                    </button>
                                                                    <button
                                                                        type="button"
                                                                        class="mini-btn"
                                                                        disabled=move || { busy.get() || index + 1 >= len }
                                                                        on:click=move |_| move_row(index, 1)
                                                                        title=move || i18n.t("org.insert_move_down", "Move down")
                                                                        aria-label=move || i18n.tf("org.insert_move_down_aria", "Move {file} down", &[("file", &name_down)])
                                                                    >
                                                                        {svg_icon(IC_CHEVRON_DOWN, 14, "currentColor")}
                                                                    </button>
                                                                    <button
                                                                        type="button"
                                                                        class="mini-btn danger"
                                                                        disabled=move || busy.get()
                                                                        on:click=move |_| {
                                                                            rows.update(|list| list.retain(|r| r.id != row_id));
                                                                        }
                                                                        title=move || i18n.t("org.insert_remove_file", "Remove file")
                                                                        aria-label=move || i18n.tf("org.insert_remove_file_aria", "Remove {file}", &[("file", &name_remove)])
                                                                    >
                                                                        {svg_icon(IC_TRASH, 14, "currentColor")}
                                                                    </button>
                                                                </div>
                                                            </td>
                                                        </tr>
                                                        {error.map(|text| view! {
                                                            <tr class="insert-row-error">
                                                                <td colspan="5">{text}</td>
                                                            </tr>
                                                        })}
                                                    }
                                                })
                                                .collect_view()
                                        }}
                                    </tbody>
                                </table>
                            </div>
                        }
                        .into_any()
                    }
                }}

                <fieldset class="insert-dest">
                    <legend>{move || i18n.t("org.insert_dest_label", "Insert position")}</legend>
                    <label class="insert-dest-option">
                        <input
                            type="radio"
                            name="insert-dest"
                            prop:checked=move || dest_kind.get() == DestKind::Before
                            on:change=move |_| dest_kind.set(DestKind::Before)
                        />
                        <span>{move || i18n.t("org.insert_dest_before", "Before page")}</span>
                    </label>
                    <label class="insert-dest-option">
                        <input
                            type="radio"
                            name="insert-dest"
                            prop:checked=move || dest_kind.get() == DestKind::After
                            on:change=move |_| dest_kind.set(DestKind::After)
                        />
                        <span>{move || i18n.t("org.insert_dest_after", "After page")}</span>
                    </label>
                    <input
                        class="input insert-dest-page"
                        type="number"
                        min="1"
                        prop:max=move || total_pages.get().max(1).to_string()
                        disabled=move || {
                            busy.get()
                                || matches!(dest_kind.get(), DestKind::Start | DestKind::End)
                        }
                        prop:value=move || dest_page.get()
                        aria-label=move || i18n.t("org.insert_dest_page", "Page number")
                        on:input=move |ev| dest_page.set(event_target_value(&ev))
                    />
                    <label class="insert-dest-option">
                        <input
                            type="radio"
                            name="insert-dest"
                            prop:checked=move || dest_kind.get() == DestKind::Start
                            on:change=move |_| dest_kind.set(DestKind::Start)
                        />
                        <span>{move || i18n.t("org.insert_dest_start", "At the beginning")}</span>
                    </label>
                    <label class="insert-dest-option">
                        <input
                            type="radio"
                            name="insert-dest"
                            prop:checked=move || dest_kind.get() == DestKind::End
                            on:change=move |_| dest_kind.set(DestKind::End)
                        />
                        <span>{move || i18n.t("org.insert_dest_end", "At the end")}</span>
                    </label>
                </fieldset>

                {move || form_error.get().map(|text| view! {
                    <p class="insert-form-error" role="alert">{text}</p>
                })}

                <div class="modal-actions insert-actions">
                    <span class="insert-total">
                        {move || {
                            let count = selected_total.get();
                            if count > 0 {
                                i18n.tf(
                                    "org.insert_total",
                                    "{count} page(s) will be inserted",
                                    &[("count", &count.to_string())],
                                )
                            } else {
                                String::new()
                            }
                        }}
                    </span>
                    <button
                        type="button"
                        class="btn"
                        disabled=move || busy.get()
                        on:click=move |_| on_close.run(())
                    >
                        {move || i18n.t("common.cancel", "Cancel")}
                    </button>
                    <button
                        type="button"
                        class="btn btn-primary"
                        disabled=move || !can_confirm.get()
                        on:click=confirm
                    >
                        {svg_icon(IC_FILE_PLUS, 14, "currentColor")}
                        <span>{move || i18n.t("org.insert_confirm", "Insert Pages")}</span>
                    </button>
                </div>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_parser_matches_backend_syntax() {
        assert_eq!(parse_spec("1,5-9,12", 12), Ok(vec![1, 5, 6, 7, 8, 9, 12]));
        assert_eq!(parse_spec(" 3 - 1 , 2 ", 5), Ok(vec![3, 2, 1, 2]));
        assert_eq!(parse_spec("2,2", 5), Ok(vec![2, 2]));
        assert_eq!(parse_spec("", 5), Err(SpecError::Empty));
        assert_eq!(parse_spec(" , ", 5), Err(SpecError::Empty));
        assert_eq!(
            parse_spec("1,x", 5),
            Err(SpecError::BadToken("x".to_string()))
        );
        assert_eq!(parse_spec("0", 5), Err(SpecError::OutOfRange(0)));
        assert_eq!(parse_spec("4-9", 5), Err(SpecError::OutOfRange(9)));
    }

    #[test]
    fn default_spec_covers_every_page() {
        assert_eq!(default_spec(1), "1");
        assert_eq!(default_spec(7), "1-7");
    }
}
