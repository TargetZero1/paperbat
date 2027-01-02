//! OCR confidence normalization, summary metrics, and suspect review tests.

use pdf_core::{
    OcrPageResult, OcrResult, OcrWord, extract_ocr_suspects, normalize_confidence_pct,
    ocr_confidence_summary,
};

fn word(text: &str, confidence: Option<f32>, x: f32) -> OcrWord {
    OcrWord {
        text: text.to_string(),
        x,
        y: 0.1,
        width: 0.1,
        height: 0.03,
        confidence,
    }
}

#[test]
fn normalizes_both_unit_and_percent_confidence_scales() {
    assert!((normalize_confidence_pct(0.82) - 82.0).abs() < 1e-4);
    assert!((normalize_confidence_pct(1.0) - 100.0).abs() < 1e-4);
    assert!((normalize_confidence_pct(64.5) - 64.5).abs() < 1e-4);
    assert_eq!(normalize_confidence_pct(f32::NAN), 0.0);
    assert_eq!(normalize_confidence_pct(-5.0), 0.0);
    assert_eq!(normalize_confidence_pct(150.0), 100.0);
}

#[test]
fn extracts_suspects_sorted_lowest_first_and_summarizes() {
    let result = OcrResult {
        engine_used: "mixed".into(),
        language: "eng".into(),
        pages_processed: 2,
        total_words: 5,
        text: String::new(),
        pages: vec![
            OcrPageResult {
                page: 1,
                word_count: 3,
                text: "Hello wrld test".into(),
                words: vec![
                    word("Hello", Some(96.0), 0.1),
                    word("wrld", Some(0.55), 0.25),
                    word("test", None, 0.4),
                ],
            },
            OcrPageResult {
                page: 2,
                word_count: 2,
                text: "blury ok".into(),
                words: vec![word("blury", Some(42.0), 0.1), word("ok", Some(0.90), 0.3)],
            },
        ],
    };

    let suspects = extract_ocr_suspects(&result, 75.0);
    assert_eq!(suspects.len(), 2);
    assert_eq!(suspects[0].text, "blury");
    assert_eq!(suspects[0].page, 2);
    assert!((suspects[0].confidence_pct - 42.0).abs() < 1e-3);
    assert_eq!(suspects[1].text, "wrld");
    assert_eq!(suspects[1].page, 1);
    assert!((suspects[1].confidence_pct - 55.0).abs() < 1e-3);

    let summary = ocr_confidence_summary(&result, 75.0);
    assert_eq!(summary.scored_words, 4);
    assert_eq!(summary.unscored_words, 1);
    assert_eq!(summary.suspect_count, 2);
    assert!((summary.lowest_confidence_pct.unwrap() - 42.0).abs() < 1e-3);
    let expected_avg = (96.0 + 55.0 + 42.0 + 90.0) / 4.0;
    assert!((summary.average_confidence_pct.unwrap() - expected_avg).abs() < 1e-3);
}

#[test]
fn ocr_page_result_deserializes_legacy_json_without_words() {
    let legacy = r#"{"page":1,"word_count":2,"text":"hi there"}"#;
    let parsed: OcrPageResult = serde_json::from_str(legacy).unwrap();
    assert_eq!(parsed.page, 1);
    assert!(parsed.words.is_empty());
}
