//! Interactive AcroForm field creation tests (text, checkbox, radio, dropdown).

use lopdf::Document;
use pdf_core::{
    FormFieldKind, NewFormField, NormalizedRect, add_form_fields, create_sample_pdf,
    fill_form_fields, flatten_pdf, list_form_fields,
};
use std::collections::HashMap;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "paperbat_form_create_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn add_fill_and_flatten_all_four_form_field_kinds() {
    let dir = temp_dir("all_four");
    let base = dir.join("base.pdf");
    let with_fields = dir.join("with_fields.pdf");
    let filled = dir.join("filled.pdf");
    let flat = dir.join("flat.pdf");
    create_sample_pdf(&base, 1).unwrap();

    let specs = vec![
        NewFormField {
            page_number: 1,
            name: "full_name".into(),
            kind: FormFieldKind::Text,
            rect: NormalizedRect {
                x: 0.1,
                y: 0.15,
                width: 0.4,
                height: 0.05,
            },
            default_value: Some("Alice".into()),
            options: vec![],
            multiline: false,
            read_only: false,
            font_size: Some(11.0),
        },
        NewFormField {
            page_number: 1,
            name: "agree_terms".into(),
            kind: FormFieldKind::Checkbox,
            rect: NormalizedRect {
                x: 0.1,
                y: 0.25,
                width: 0.04,
                height: 0.03,
            },
            default_value: Some("off".into()),
            options: vec![],
            multiline: false,
            read_only: false,
            font_size: None,
        },
        NewFormField {
            page_number: 1,
            name: "plan_tier".into(),
            kind: FormFieldKind::Radio,
            rect: NormalizedRect {
                x: 0.1,
                y: 0.35,
                width: 0.25,
                height: 0.04,
            },
            default_value: Some("Free".into()),
            options: vec!["Free".into(), "Pro".into()],
            multiline: false,
            read_only: false,
            font_size: None,
        },
        NewFormField {
            page_number: 1,
            name: "country".into(),
            kind: FormFieldKind::Dropdown,
            rect: NormalizedRect {
                x: 0.1,
                y: 0.45,
                width: 0.3,
                height: 0.05,
            },
            default_value: Some("Indonesia".into()),
            options: vec!["Indonesia".into(), "India".into(), "Japan".into()],
            multiline: false,
            read_only: false,
            font_size: Some(10.0),
        },
    ];

    let added = add_form_fields(&base, &specs, &with_fields).unwrap();
    assert_eq!(added, 4);

    let listed = list_form_fields(&with_fields).unwrap();
    assert_eq!(listed.len(), 4);
    let by_name: HashMap<_, _> = listed.into_iter().map(|f| (f.name.clone(), f)).collect();
    assert_eq!(by_name["full_name"].field_type, "text");
    assert_eq!(by_name["full_name"].value, "Alice");
    assert_eq!(by_name["agree_terms"].field_type, "button");
    assert_eq!(by_name["agree_terms"].value, "Off");
    assert_eq!(by_name["plan_tier"].field_type, "button");
    assert_eq!(by_name["plan_tier"].value, "Free");
    assert_eq!(by_name["country"].field_type, "choice");
    assert_eq!(by_name["country"].value, "Indonesia");

    let mut updates = HashMap::new();
    updates.insert("full_name".into(), "Vijay Brara".into());
    updates.insert("agree_terms".into(), "yes".into());
    updates.insert("plan_tier".into(), "Pro".into());
    updates.insert("country".into(), "India".into());
    assert_eq!(
        fill_form_fields(&with_fields, &updates, &filled).unwrap(),
        4
    );

    let after_fill = list_form_fields(&filled).unwrap();
    let filled_map: HashMap<_, _> = after_fill
        .into_iter()
        .map(|f| (f.name.clone(), f))
        .collect();
    assert_eq!(filled_map["full_name"].value, "Vijay Brara");
    assert_eq!(filled_map["agree_terms"].value, "Yes");
    assert_eq!(filled_map["plan_tier"].value, "Pro");
    assert_eq!(filled_map["country"].value, "India");

    let flattened = flatten_pdf(&filled, &flat).unwrap();
    assert_eq!(flattened, 5, "3 single widgets + 2 radio kid widgets");

    let flat_doc = Document::load(&flat).unwrap();
    let root = flat_doc
        .get_object(
            flat_doc
                .trailer
                .get(b"Root")
                .unwrap()
                .as_reference()
                .unwrap(),
        )
        .unwrap()
        .as_dict()
        .unwrap();
    assert!(
        !root.has(b"AcroForm"),
        "AcroForm should be removed after flatten"
    );

    let _ = std::fs::remove_dir_all(dir);
}
