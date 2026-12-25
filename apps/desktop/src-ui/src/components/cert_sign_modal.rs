//! Certificate signing dialog: choose or create a digital ID, review the signature block, sign.

use crate::i18n::use_i18n;
use crate::icons::*;
use crate::tauri_api::{
    self, AppearanceLabels, NewIdentity, SigningIdentityInfo, storage_get, storage_set,
};
use leptos::prelude::*;

/// Only the location of the digital ID is remembered, never its password.
const LAST_ID_KEY: &str = "paperbat.sign.last_id";
const APPEARANCE_KEY: &str = "paperbat.sign.appearance";

/// What the signature shows on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    /// Handwritten signature (or name) next to who signed and when.
    Full,
    /// The handwritten signature alone.
    ImageOnly,
    /// Nothing on the page.
    Invisible,
}

/// Everything the dialog decides; the page and the box come from the document view.
#[derive(Debug, Clone)]
pub struct CertSignChoice {
    pub id_path: String,
    pub password: String,
    pub reason: Option<String>,
    pub location: Option<String>,
    pub contact: Option<String>,
    pub labels: AppearanceLabels,
    pub lock_document: bool,
    pub appearance: Appearance,
}

fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

fn non_empty(text: String) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

#[component]
pub fn CertSignModal(
    /// Handwritten signature shown in the block, as a data URL.
    #[prop(into)]
    image: Signal<Option<String>>,
    on_pick_image: Callback<()>,
    on_clear_image: Callback<()>,
    /// Opened from the "invisible signature" button.
    #[prop(into)]
    start_invisible: Signal<bool>,
    /// Signing into a prepared field, which always shows on the page.
    #[prop(into)]
    field_selected: Signal<bool>,
    /// Another dialog is open on top of this one and owns the Escape key.
    #[prop(into)]
    covered: Signal<bool>,
    /// Locking is only possible for the first signature in a document.
    #[prop(into)]
    can_lock: Signal<bool>,
    #[prop(into)] busy: Signal<bool>,
    /// Why the last attempt to sign failed.
    #[prop(into)]
    sign_error: Signal<Option<String>>,
    on_sign: Callback<CertSignChoice>,
    on_close: Callback<()>,
) -> impl IntoView {
    let i18n = use_i18n();
    let id_path = RwSignal::new(storage_get(LAST_ID_KEY).filter(|p| !p.is_empty()));
    let password = RwSignal::new(String::new());
    let identity = RwSignal::new(None::<SigningIdentityInfo>);
    let checking = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

    let reason = RwSignal::new(String::new());
    let location = RwSignal::new(String::new());
    let contact = RwSignal::new(String::new());
    let lock = RwSignal::new(false);
    let appearance = RwSignal::new(
        if start_invisible.get_untracked() && !field_selected.get_untracked() {
            Appearance::Invisible
        } else if storage_get(APPEARANCE_KEY).as_deref() == Some("image") {
            Appearance::ImageOnly
        } else {
            Appearance::Full
        },
    );
    let choose_appearance = move |next: Appearance| {
        appearance.set(next);
        match next {
            Appearance::Full => storage_set(APPEARANCE_KEY, "full"),
            Appearance::ImageOnly => {
                storage_set(APPEARANCE_KEY, "image");
                if image.with_untracked(Option::is_none) {
                    on_pick_image.run(());
                }
            }
            Appearance::Invisible => {}
        }
    };
    let image_missing = Signal::derive(move || {
        appearance.get() == Appearance::ImageOnly && image.with(Option::is_none)
    });

    let creating = RwSignal::new(false);
    let new_name = RwSignal::new(String::new());
    let new_org = RwSignal::new(String::new());
    let new_email = RwSignal::new(String::new());
    let new_country = RwSignal::new(String::new());
    let new_password = RwSignal::new(String::new());
    let new_password2 = RwSignal::new(String::new());

    let key_handle = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() == "Escape" && !covered.get_untracked() && !busy.get_untracked() {
            ev.prevent_default();
            on_close.run(());
        }
    });
    on_cleanup(move || key_handle.remove());

    let localized = move |err: String| {
        if err.starts_with("Wrong password") {
            i18n.t(
                "certsign.wrong_password",
                "Wrong password for this digital ID.",
            )
        } else {
            err
        }
    };

    let open_identity = move || {
        let Some(path) = id_path.get_untracked() else {
            return;
        };
        if checking.get_untracked() {
            return;
        }
        checking.set(true);
        error.set(None);
        let pw = password.get_untracked();
        wasm_bindgen_futures::spawn_local(async move {
            let res = tauri_api::inspect_digital_id(&path, &pw).await;
            if checking.try_set(false).is_some() {
                return;
            }
            match res {
                Ok(info) => {
                    storage_set(LAST_ID_KEY, &path);
                    identity.set(Some(info));
                }
                Err(err) => error.set(Some(localized(err))),
            }
        });
    };

    let choose_file = move |_| {
        wasm_bindgen_futures::spawn_local(async move {
            if let Some(path) = tauri_api::pick_digital_id().await
                && id_path.try_set(Some(path)).is_none()
            {
                identity.set(None);
                password.set(String::new());
                error.set(None);
            }
        });
    };

    let can_create = Signal::derive(move || {
        !new_name.with(|n| n.trim().is_empty())
            && new_password.with(|p| p.chars().count() >= 6)
            && new_password.get() == new_password2.get()
            && !checking.get()
    });
    let create_id = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if !can_create.get_untracked() {
            return;
        }
        let details = NewIdentity {
            common_name: new_name.get_untracked().trim().to_string(),
            organization: non_empty(new_org.get_untracked()),
            email: non_empty(new_email.get_untracked()),
            country: non_empty(new_country.get_untracked()).map(|c| c.to_uppercase()),
            years: 5,
            key_type: None,
        };
        let pw = new_password.get_untracked();
        checking.set(true);
        error.set(None);
        wasm_bindgen_futures::spawn_local(async move {
            let suggested = format!("{}.p12", details.common_name.replace(['/', '\\', ':'], "_"));
            let Some(dest) =
                tauri_api::pick_save_with_ext(&suggested, "Digital ID (PKCS#12)", "p12").await
            else {
                checking.try_set(false);
                return;
            };
            let res = tauri_api::create_digital_id(&details, &pw, &dest).await;
            if checking.try_set(false).is_some() {
                return;
            }
            match res {
                Ok(()) => {
                    id_path.set(Some(dest));
                    password.set(pw);
                    new_password.set(String::new());
                    new_password2.set(String::new());
                    creating.set(false);
                    open_identity();
                }
                Err(err) => error.set(Some(err)),
            }
        });
    };

    let labels = move || AppearanceLabels {
        signed_by: i18n.t("certsign.ap.signed_by", "Digitally signed by"),
        date: i18n.t("certsign.ap.date", "Date"),
        reason: i18n.t("certsign.ap.reason", "Reason"),
        location: i18n.t("certsign.ap.location", "Location"),
    };
    let usable = Signal::derive(move || {
        identity.with(|i| i.as_ref().is_some_and(|i| i.validity == "valid"))
    });
    let sign = move |_| {
        let Some(path) = id_path.get_untracked() else {
            return;
        };
        if !usable.get_untracked() || busy.get_untracked() || image_missing.get_untracked() {
            return;
        }
        on_sign.run(CertSignChoice {
            id_path: path,
            password: password.get_untracked(),
            reason: non_empty(reason.get_untracked()),
            location: non_empty(location.get_untracked()),
            contact: non_empty(contact.get_untracked()),
            labels: labels(),
            lock_document: lock.get_untracked() && can_lock.get_untracked(),
            appearance: appearance.get_untracked(),
        });
    };

    let text_field = move |key: &'static str,
                           label: &'static str,
                           value: RwSignal<String>,
                           kind: &'static str| {
        view! {
            <label class="cs-field">
                <span>{move || i18n.t(key, label)}</span>
                <input
                    type=kind
                    class="input"
                    autocomplete="off"
                    prop:value=move || value.get()
                    on:input=move |ev| value.set(event_target_value(&ev))
                />
            </label>
        }
    };

    view! {
        <div class="modal-backdrop">
            <div
                class="modal cs-modal"
                role="dialog"
                aria-modal="true"
                aria-label=move || i18n.t("certsign.title", "Sign with a certificate")
            >
                <div class="modal-header">
                    <h3>{move || if creating.get() {
                        i18n.t("certsign.new_title", "Create a digital ID")
                    } else {
                        i18n.t("certsign.title", "Sign with a certificate")
                    }}</h3>
                    <button
                        type="button"
                        class="mini-btn"
                        on:click=move |_| on_close.run(())
                        aria-label=move || i18n.t("common.close", "Close")
                    >
                        {svg_icon(IC_X, 16, "currentColor")}
                    </button>
                </div>

                <Show
                    when=move || creating.get()
                    fallback=move || view! {
                        <div class="cs-row">
                            {svg_icon(IC_SHIELD, 16, "currentColor")}
                            <span class="cs-file" title=move || id_path.get().unwrap_or_default()>
                                {move || id_path.get().map(|p| file_name(&p)).unwrap_or_else(|| {
                                    i18n.t("certsign.no_id", "No digital ID chosen (.p12 or .pfx)")
                                })}
                            </span>
                            <button type="button" class="btn btn-sm" on:click=choose_file>
                                {move || i18n.t("certsign.choose", "Choose file…")}
                            </button>
                            <button
                                type="button"
                                class="btn btn-sm"
                                on:click=move |_| {
                                    error.set(None);
                                    creating.set(true);
                                }
                            >
                                {move || i18n.t("certsign.create", "Create new…")}
                            </button>
                        </div>

                        <Show when=move || id_path.with(Option::is_some) && identity.with(Option::is_none)>
                            <form
                                class="cs-row"
                                on:submit=move |ev: leptos::ev::SubmitEvent| {
                                    ev.prevent_default();
                                    open_identity();
                                }
                            >
                                <input
                                    type="password"
                                    class="input"
                                    autocomplete="off"
                                    autofocus=true
                                    aria-label=move || i18n.t("certsign.password", "Digital ID password")
                                    placeholder=move || i18n.t("certsign.password", "Digital ID password")
                                    prop:value=move || password.get()
                                    on:input=move |ev| {
                                        password.set(event_target_value(&ev));
                                        error.set(None);
                                    }
                                />
                                <button type="submit" class="btn btn-primary" disabled=move || checking.get()>
                                    {move || i18n.t("certsign.open", "Open")}
                                </button>
                            </form>
                        </Show>

                        {move || identity.get().map(|info| {
                            let cert = info.certificate;
                            let warning = match info.validity.as_str() {
                                "expired" => Some(i18n.t("certsign.expired", "This certificate has expired and cannot be used.")),
                                "not_yet_valid" => Some(i18n.t("certsign.not_yet_valid", "This certificate is not valid yet.")),
                                _ => None,
                            };
                            let issuer = if cert.self_signed {
                                i18n.t("certsign.self_signed", "Self-signed: other people have to choose to trust it")
                            } else {
                                i18n.tf("certsign.issued_by", "Issued by {issuer}", &[("issuer", &cert.issuer)])
                            };
                            view! {
                                <div class="cs-identity">
                                    <strong>{info.common_name}</strong>
                                    <span>{issuer}</span>
                                    <span>{i18n.tf(
                                        "certsign.valid_until",
                                        "Valid until {date} · {key}",
                                        &[("date", &cert.not_after), ("key", &info.key_type)],
                                    )}</span>
                                    {warning.map(|w| view! { <span class="form-error" role="alert">{w}</span> })}
                                </div>
                            }
                        })}

                        <Show when=move || usable.get()>
                            <div class="sig-tabs" role="radiogroup" aria-label=move || i18n.t("certsign.show_as", "On the page")>
                                <button
                                    type="button"
                                    role="radio"
                                    class=move || if appearance.get() == Appearance::Full { "sig-tab active" } else { "sig-tab" }
                                    aria-checked=move || (appearance.get() == Appearance::Full).to_string()
                                    on:click=move |_| choose_appearance(Appearance::Full)
                                >
                                    {move || i18n.t("certsign.show_full", "Signature and details")}
                                </button>
                                <button
                                    type="button"
                                    role="radio"
                                    class=move || if appearance.get() == Appearance::ImageOnly { "sig-tab active" } else { "sig-tab" }
                                    aria-checked=move || (appearance.get() == Appearance::ImageOnly).to_string()
                                    on:click=move |_| choose_appearance(Appearance::ImageOnly)
                                >
                                    {move || i18n.t("certsign.show_image", "Signature only")}
                                </button>
                                <Show when=move || !field_selected.get()>
                                    <button
                                        type="button"
                                        role="radio"
                                        class=move || if appearance.get() == Appearance::Invisible { "sig-tab active" } else { "sig-tab" }
                                        aria-checked=move || (appearance.get() == Appearance::Invisible).to_string()
                                        on:click=move |_| choose_appearance(Appearance::Invisible)
                                    >
                                        {move || i18n.t("certsign.show_none", "Invisible")}
                                    </button>
                                </Show>
                            </div>
                            <Show
                                when=move || appearance.get() != Appearance::Invisible
                                fallback=move || view! {
                                    <p class="sig-hint" style="margin:0;line-height:1.45">
                                        {move || i18n.t(
                                            "certsign.invisible_hint",
                                            "Nothing appears on the page. The signature is listed in the Signatures panel.",
                                        )}
                                    </p>
                                }
                            >
                            <div
                                class=move || if appearance.get() == Appearance::ImageOnly { "cs-preview image-only" } else { "cs-preview" }
                                aria-label=move || i18n.t("certsign.preview", "Preview")
                            >
                                {move || match image.get() {
                                    Some(src) => view! { <img src=src alt="" /> }.into_any(),
                                    None => view! {
                                        <span class="cs-preview-name">
                                            {move || identity.get().map(|i| i.common_name).unwrap_or_default()}
                                        </span>
                                    }.into_any(),
                                }}
                                <Show when=move || appearance.get() == Appearance::Full>
                                    <div>
                                        {move || {
                                            let l = labels();
                                            let name = identity.get().map(|i| i.common_name).unwrap_or_default();
                                            let mut lines = vec![
                                                format!("{}: {name}", l.signed_by),
                                                format!("{}: {}", l.date, i18n.t("certsign.date_now", "time of signing")),
                                            ];
                                            for (label, value) in [(l.reason, reason.get()), (l.location, location.get())] {
                                                if let Some(v) = non_empty(value) {
                                                    lines.push(format!("{label}: {v}"));
                                                }
                                            }
                                            lines.into_iter().map(|line| view! { <div>{line}</div> }).collect_view()
                                        }}
                                    </div>
                                </Show>
                            </div>
                            <div class="cs-row">
                                <button type="button" class="btn btn-sm" on:click=move |_| on_pick_image.run(())>
                                    {svg_icon(IC_PEN, 13, "currentColor")}
                                    <span>{move || if image.with(Option::is_some) {
                                        i18n.t("certsign.change_image", "Change handwritten signature…")
                                    } else {
                                        i18n.t("certsign.add_image", "Add handwritten signature…")
                                    }}</span>
                                </button>
                                <Show when=move || image.with(Option::is_some) && appearance.get() == Appearance::Full>
                                    <button type="button" class="btn btn-sm" on:click=move |_| on_clear_image.run(())>
                                        {move || i18n.t("certsign.name_only", "Use name only")}
                                    </button>
                                </Show>
                            </div>

                            <Show when=move || image_missing.get()>
                                <p class="sig-hint" style="margin:0">
                                    {move || i18n.t("certsign.need_image", "Add a handwritten signature to sign this way.")}
                                </p>
                            </Show>
                            </Show>

                            <div class="cs-grid">
                                {text_field("certsign.reason", "Reason (optional)", reason, "text")}
                                {text_field("certsign.location", "Location (optional)", location, "text")}
                                {text_field("certsign.contact", "Contact (optional)", contact, "text")}
                            </div>
                            <Show when=move || can_lock.get()>
                                <label class="sig-check">
                                    <input
                                        type="checkbox"
                                        prop:checked=move || lock.get()
                                        on:change=move |ev| lock.set(event_target_checked(&ev))
                                    />
                                    <span>{move || i18n.t("certsign.lock", "Lock the document after signing (nobody else can sign it)")}</span>
                                </label>
                            </Show>
                        </Show>
                    }
                >
                    <form id="cs-new-id" on:submit=create_id style="display:grid;gap:12px">
                        <p class="sig-hint" style="margin:0;line-height:1.45">
                            {move || i18n.t(
                                "certsign.new_hint",
                                "A self-signed ID proves the document was not changed. For legal weight, use an ID issued by a certificate authority.",
                            )}
                        </p>
                        <div class="cs-grid">
                            {text_field("certsign.name", "Full name", new_name, "text")}
                            {text_field("certsign.org", "Organization (optional)", new_org, "text")}
                            {text_field("certsign.email", "Email (optional)", new_email, "email")}
                            {text_field("certsign.country", "Country code, e.g. VN (optional)", new_country, "text")}
                            {text_field("certsign.new_password", "Password (at least 6 characters)", new_password, "password")}
                            {text_field("certsign.new_password2", "Repeat password", new_password2, "password")}
                        </div>
                        <Show when=move || new_password2.with(|p| !p.is_empty()) && new_password.get() != new_password2.get()>
                            <p class="form-error">{move || i18n.t("certsign.mismatch", "The passwords do not match.")}</p>
                        </Show>
                        <p class="sig-hint" style="margin:0;line-height:1.45">
                            {move || i18n.t(
                                "certsign.keep_safe",
                                "Keep the file and its password safe. A lost password cannot be recovered.",
                            )}
                        </p>
                    </form>
                </Show>

                {move || error.get().or(sign_error.get().map(localized)).map(|e| view! {
                    <p class="form-error" role="alert">{e}</p>
                })}

                <div class="modal-actions">
                    <Show
                        when=move || creating.get()
                        fallback=move || view! {
                            <button type="button" class="btn" disabled=move || busy.get() on:click=move |_| on_close.run(())>
                                {move || i18n.t("common.cancel", "Cancel")}
                            </button>
                            <button
                                type="button"
                                class="btn btn-primary"
                                disabled=move || !usable.get() || busy.get() || image_missing.get()
                                on:click=sign
                            >
                                {move || i18n.t("certsign.sign", "Sign and save…")}
                            </button>
                        }
                    >
                        <button
                            type="button"
                            class="btn"
                            on:click=move |_| {
                                error.set(None);
                                creating.set(false);
                            }
                        >
                            {move || i18n.t("certsign.back", "Back")}
                        </button>
                        <button
                            type="submit"
                            form="cs-new-id"
                            class="btn btn-primary"
                            disabled=move || !can_create.get()
                        >
                            {move || i18n.t("certsign.create_save", "Create and save…")}
                        </button>
                    </Show>
                </div>
            </div>
        </div>
    }
}
