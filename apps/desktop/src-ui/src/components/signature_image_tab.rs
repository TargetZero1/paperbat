//! "Image" tab of the signature dialog: pick a photo or scan of a signature and lift it off the paper.

use crate::i18n::use_i18n;
use crate::icons::*;
use crate::tauri_api::{self, NormalizedRect, SignatureExtractOptions, hex_to_rgb};
use leptos::prelude::*;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

/// Longest side sent to the engine: sharp enough for print, small enough to stay interactive.
const MAX_SIDE: f64 = 1600.0;

/// A finished signature: PNG data URL, width and height in pixels.
pub type SignatureImage = (String, u32, u32);

/// Read an image into a PNG data URL no larger than `MAX_SIDE`. The browser applies the photo's
/// orientation tag and decodes whatever formats the system knows, including HEIC on macOS.
async fn load_image_file(file: &web_sys::File) -> Option<String> {
    let reader = web_sys::FileReader::new().ok()?;
    let loaded = js_sys::Promise::new(&mut |resolve, reject| {
        reader.set_onload(Some(&resolve));
        reader.set_onerror(Some(&reject));
        let _ = reader.read_as_data_url(file);
    });
    JsFuture::from(loaded).await.ok()?;
    let img = web_sys::HtmlImageElement::new().ok()?;
    img.set_src(&reader.result().ok()?.as_string()?);
    JsFuture::from(img.decode()).await.ok()?;
    let (w, h) = (
        f64::from(img.natural_width()),
        f64::from(img.natural_height()),
    );
    let scale = (MAX_SIDE / w.max(h)).min(1.0);
    let (w, h) = ((w * scale).round(), (h * scale).round());
    if w < 1.0 || h < 1.0 {
        return None;
    }
    let canvas: web_sys::HtmlCanvasElement =
        document().create_element("canvas").ok()?.dyn_into().ok()?;
    canvas.set_width(w as u32);
    canvas.set_height(h as u32);
    let ctx: web_sys::CanvasRenderingContext2d = canvas.get_context("2d").ok()??.dyn_into().ok()?;
    ctx.draw_image_with_html_image_element_and_dw_and_dh(&img, 0.0, 0.0, w, h)
        .ok()?;
    canvas.to_data_url_with_type("image/png").ok()
}

#[component]
pub fn SignatureImageTab(
    /// The signature ready to be placed, or `None` while there is nothing usable.
    result: RwSignal<Option<SignatureImage>>,
    /// Ink colors offered besides the original one: (i18n key, name, hex).
    inks: Vec<(&'static str, &'static str, &'static str)>,
) -> impl IntoView {
    let i18n = use_i18n();
    let inks = StoredValue::new(inks);
    let source = RwSignal::new(None::<String>);
    let error = RwSignal::new(None::<String>);
    let working = RwSignal::new(false);
    let sensitivity = RwSignal::new(50_u32);
    let remove_bg = RwSignal::new(true);
    let ink = RwSignal::new(None::<&'static str>);
    let crop = RwSignal::new(None::<NormalizedRect>);
    // While dragging: the rectangle being drawn and the point it started from.
    let draft = RwSignal::new(None::<NormalizedRect>);
    let drag_from = StoredValue::new(None::<(f32, f32)>);

    let file_ref = NodeRef::<leptos::html::Input>::new();
    let source_ref = NodeRef::<leptos::html::Div>::new();

    let use_source = move |data_url: Option<String>| {
        crop.set(None);
        draft.set(None);
        result.set(None);
        if data_url.is_none() {
            error.set(Some(i18n.t(
                "sig.image.unreadable",
                "This image could not be opened. Try a PNG or JPEG file.",
            )));
        } else {
            error.set(None);
        }
        source.set(data_url);
    };

    let on_file = move |_| {
        let Some(input) = file_ref.get_untracked() else {
            return;
        };
        let file = input.files().and_then(|f| f.get(0));
        // Lets the same file be picked again.
        input.set_value("");
        let Some(file) = file else {
            return;
        };
        working.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            let loaded = load_image_file(&file).await;
            if working.try_set(false).is_none() {
                use_source(loaded);
            }
        });
    };
    let pick_file = move |_| {
        if let Some(input) = file_ref.get_untracked() {
            input.click();
        }
    };

    // Re-run the extraction shortly after the last change.
    let request_seq = StoredValue::new(0_u64);
    Effect::new(move |_| {
        let seq = request_seq.get_value() + 1;
        request_seq.set_value(seq);
        let Some(src) = source.get() else {
            working.set(false);
            return;
        };
        let options = SignatureExtractOptions {
            sensitivity: Some(sensitivity.get() as f32 / 100.0),
            ink: ink.get().and_then(hex_to_rgb),
            crop: crop.get(),
            keep_background: !remove_bg.get(),
        };
        let is_current = move || request_seq.try_get_value() == Some(seq);
        set_timeout(
            move || {
                if !is_current() {
                    return;
                }
                working.set(true);
                wasm_bindgen_futures::spawn_local(async move {
                    let cut = tauri_api::extract_signature_image(&src, &options).await;
                    if !is_current() {
                        return;
                    }
                    working.set(false);
                    match cut {
                        Ok(img) => {
                            error.set(None);
                            result.set(Some((img.data_url, img.width, img.height)));
                        }
                        Err(_) => {
                            result.set(None);
                            error.set(Some(i18n.t(
                                "sig.image.not_found",
                                "No signature found here. Drag a box around it or raise the sensitivity.",
                            )));
                        }
                    }
                });
            },
            std::time::Duration::from_millis(160),
        );
    });

    let point = move |ev: &web_sys::PointerEvent| -> Option<(f32, f32)> {
        let r = source_ref.get_untracked()?.get_bounding_client_rect();
        (r.width() > 0.0 && r.height() > 0.0).then(|| {
            (
                ((f64::from(ev.client_x()) - r.left()) / r.width()).clamp(0.0, 1.0) as f32,
                ((f64::from(ev.client_y()) - r.top()) / r.height()).clamp(0.0, 1.0) as f32,
            )
        })
    };
    let on_down = move |ev: web_sys::PointerEvent| {
        ev.prevent_default();
        if let Some(el) = source_ref.get_untracked() {
            let _ = el.set_pointer_capture(ev.pointer_id());
        }
        drag_from.set_value(point(&ev));
    };
    let on_move = move |ev: web_sys::PointerEvent| {
        if let (Some((ax, ay)), Some((bx, by))) = (drag_from.get_value(), point(&ev)) {
            draft.set(Some(NormalizedRect {
                x: ax.min(bx),
                y: ay.min(by),
                width: (ax - bx).abs(),
                height: (ay - by).abs(),
            }));
        }
    };
    let on_up = move |_: web_sys::PointerEvent| {
        drag_from.set_value(None);
        // A plain click or a tiny slip is not a selection.
        if let Some(r) = draft.get_untracked()
            && r.width > 0.03
            && r.height > 0.03
        {
            crop.set(Some(r));
        }
        draft.set(None);
    };

    view! {
        <input
            node_ref=file_ref
            type="file"
            accept="image/*"
            style="display:none"
            on:change=on_file
        />

        <Show when=move || source.with(Option::is_none)>
            <div class="sig-image-empty">
                <p>{move || i18n.t("sig.image.intro", "Use a photo or scan of your signature on paper. The background is removed for you.")}</p>
                <button type="button" class="btn btn-primary" disabled=move || working.get() on:click=pick_file>
                    {svg_icon(IC_IMAGE, 14, "currentColor")}
                    <span>{move || i18n.t("sig.image.choose", "Choose image…")}</span>
                </button>
            </div>
        </Show>

        <Show when=move || source.with(Option::is_some)>
            <div class="sig-image-panes">
                <figure>
                    <div class="sig-image-box">
                        <div
                            node_ref=source_ref
                            class="sig-image-source"
                            on:pointerdown=on_down
                            on:pointermove=on_move
                            on:pointerup=on_up
                            on:pointercancel=on_up
                        >
                            <img src=move || source.get().unwrap_or_default() alt="" draggable="false" />
                            {move || draft.get().or(crop.get()).map(|r| view! {
                                <div
                                    class="sig-image-crop"
                                    style=format!(
                                        "left:{}%;top:{}%;width:{}%;height:{}%",
                                        r.x * 100.0, r.y * 100.0, r.width * 100.0, r.height * 100.0
                                    )
                                />
                            })}
                        </div>
                    </div>
                    <figcaption>{move || i18n.t("sig.image.source", "Drag a box around the signature")}</figcaption>
                </figure>
                <figure>
                    <div class="sig-image-box sig-checkerboard" aria-busy=move || if working.get() { "true" } else { "false" }>
                        {move || result.get().map(|(src, _, _)| view! {
                            <img
                                src=src
                                class="sig-image-result"
                                alt=i18n.t("sig.image.preview", "Extracted signature")
                            />
                        })}
                    </div>
                    <figcaption>{move || i18n.t("sig.image.preview", "Extracted signature")}</figcaption>
                </figure>
            </div>

            <div class="sig-controls-row">
                <label class="sig-check">
                    <input
                        type="checkbox"
                        prop:checked=move || remove_bg.get()
                        on:change=move |ev| remove_bg.set(event_target_checked(&ev))
                    />
                    <span>{move || i18n.t("sig.image.remove_bg", "Remove background")}</span>
                </label>
                <Show when=move || remove_bg.get()>
                    <label class="sig-thickness-group">
                        <span>{move || i18n.t("sig.image.sensitivity", "Faint strokes:")}</span>
                        <input
                            type="range"
                            class="sig-slider"
                            min="0"
                            max="100"
                            step="5"
                            prop:value=move || sensitivity.get().to_string()
                            on:input=move |ev| {
                                if let Ok(v) = event_target_value(&ev).parse() {
                                    sensitivity.set(v);
                                }
                            }
                        />
                    </label>
                </Show>
            </div>
            <div class="sig-controls-row">
                <Show when=move || remove_bg.get()>
                    <div class="sig-swatch-group">
                        <span class="sig-hint">{move || i18n.t("sig.ink", "Ink:")}</span>
                        <button
                            type="button"
                            class="btn btn-sm"
                            class:btn-primary=move || ink.get().is_none()
                            on:click=move |_| ink.set(None)
                        >
                            {move || i18n.t("sig.image.original_ink", "Original")}
                        </button>
                        {inks.get_value().into_iter().map(|(key, name, hex)| view! {
                            <button
                                type="button"
                                class=move || if ink.get() == Some(hex) { "sig-swatch active" } else { "sig-swatch" }
                                style=format!("background:{hex}")
                                title=move || i18n.t(key, name)
                                aria-label=move || i18n.tf("sig.ink_color", "Ink color {name}", &[("name", &i18n.t(key, name))])
                                on:click=move |_| ink.set(Some(hex))
                            />
                        }).collect_view()}
                    </div>
                </Show>
                <div style="display:flex;gap:6px;margin-inline-start:auto">
                    <Show when=move || crop.with(Option::is_some)>
                        <button type="button" class="btn btn-sm" on:click=move |_| crop.set(None)>
                            {move || i18n.t("sig.image.whole", "Whole image")}
                        </button>
                    </Show>
                    <button
                        type="button"
                        class="btn btn-sm"
                        on:click=move |_| {
                            source.set(None);
                            crop.set(None);
                            result.set(None);
                            error.set(None);
                        }
                    >
                        {move || i18n.t("sig.image.replace", "Replace")}
                    </button>
                </div>
            </div>
        </Show>

        {move || error.get().map(|e| view! { <p class="form-error" role="alert">{e}</p> })}
    }
}
