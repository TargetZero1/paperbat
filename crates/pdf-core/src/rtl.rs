//! Right-to-left (Arabic/Hebrew) text-order repair for extracted PDF text.
//!
//! Most PDF producers store RTL glyphs in *visual* order (left-to-right as
//! drawn), so a plain content-stream extraction yields reversed Arabic:
//! "كتاب رسمي" comes out as "يمسر باتك". Some producers (including
//! Paperbat's own writer) store a logical `/ToUnicode` mapping instead, so
//! their extraction is already in reading order and must not be flipped.
//!
//! [`fix_rtl_line`] distinguishes the two: Arabic presentation forms only
//! occur in visual-order text, and for standard codepoints a small
//! plausibility score (common words, definite-article prefixes, impossible
//! word-initial letters) decides which direction reads as Arabic. Ties keep
//! the original order, so already-logical text is left untouched.
//!
//! The conversion itself is the inverse of UAX #9 rule L2: assign embedding
//! levels with an RTL paragraph base, then reverse every maximal run at or
//! above each level from the highest down to 1. Reordering is its own
//! inverse given the same per-character levels, which keeps embedded
//! numbers, dates and Latin words intact instead of reversing them.

use unicode_bidi::{BidiClass, BidiInfo, Level};
use unicode_normalization::UnicodeNormalization;

/// True for characters whose strong direction is right-to-left.
fn is_strong_rtl(ch: char) -> bool {
    matches!(
        unicode_bidi::bidi_class(ch),
        BidiClass::R | BidiClass::AL | BidiClass::RLE | BidiClass::RLI
    )
}

fn is_strong_ltr(ch: char) -> bool {
    matches!(
        unicode_bidi::bidi_class(ch),
        BidiClass::L | BidiClass::LRE | BidiClass::LRI
    )
}

/// Arabic presentation forms (U+FB50–U+FDFF, U+FE70–U+FEFF) are shaped
/// glyphs; they only appear when a producer stored visual order.
pub fn has_presentation_forms(text: &str) -> bool {
    text.chars()
        .any(|c| ('\u{fb50}'..='\u{fdff}').contains(&c) || ('\u{fe70}'..='\u{feff}').contains(&c))
}

/// True when RTL strong characters are at least as numerous as LTR ones.
pub fn is_rtl_dominant(text: &str) -> bool {
    let rtl = text.chars().filter(|&c| is_strong_rtl(c)).count();
    if rtl == 0 {
        return false;
    }
    let ltr = text.chars().filter(|&c| is_strong_ltr(c)).count();
    rtl >= ltr
}

const COMMON_WORDS: &[&str] = &[
    "في", "من", "إلى", "الى", "على", "عن", "أن", "إن", "ان", "ما", "لا", "لم", "لن", "هو", "هي",
    "كان", "هذا", "هذه", "التي", "الذي", "مع", "بعد", "قبل", "عند", "لدى", "بين", "غير", "كل",
    "أي", "ذو", "ذات", "نحو", "لدى", "لدى", "يوم", "عام", "سنة", "شهر", "رقم", "تاريخ",
];

/// Rough Arabic plausibility score: higher reads more like logical Arabic.
fn arabic_score(text: &str) -> i32 {
    let mut score = 0i32;
    for raw in text.split(|c: char| c.is_whitespace() || ".,;:!?،؛؟«»\"'()[]{}<>|/\\-–-".contains(c)) {
        let word: String = raw
            .chars()
            .filter(|c| !('\u{064b}'..='\u{065f}').contains(c) && *c != '\u{0670}')
            .collect();
        if word.is_empty() || !word.chars().any(is_strong_rtl) {
            continue;
        }
        if COMMON_WORDS.contains(&word.as_str()) {
            score += 3;
        }
        // Frequent Arabic letter bigrams; reversed text breaks most of them.
        const BIGRAMS: &[&str] = &[
            "ال", "لا", "ما", "في", "من", "لي", "يا", "ها", "ات", "ين", "ون", "ية", "مو", "اد",
            "عل", "لم", "لن", "هو", "هي", "كل", "بع", "عن", "ذا", "هذ", "كم", "نا", "هم", "تي",
            "ري", "دي", "سي", "بي", "قي", "عي", "شي", "حي", "تا", "اب", "مي", "فا", "تو", "ور",
            "رة", "مر", "حب", "سل", "ام", "يك", "جه", "يز", "طل", "قر", "كت", "مد", "شؤ", "مح",
            "تر", "مة", "سم", "رو", "وت", "با", "تك",
        ];
        let letters: Vec<char> = word.chars().collect();
        for pair in letters.windows(2) {
            let bigram: String = pair.iter().collect();
            if BIGRAMS.contains(&bigram.as_str()) {
                score += 1;
            }
        }
        if word.starts_with("ال") && word.chars().count() > 3 {
            score += 2;
        }
        // ة and ى never begin a logical Arabic word; reversed text is full of them.
        if word.starts_with(['ة', 'ى']) {
            score -= 3;
        }
        if word.ends_with(['ة', 'ى']) {
            score += 1;
        }
        for suffix in ["ات", "ين", "ون", "ها", "هم", "كم", "نا", "ية"] {
            if word.ends_with(suffix) && word.chars().count() > suffix.chars().count() + 1 {
                score += 1;
                break;
            }
        }
        // Words rarely end in أ/إ logically; reversed words often do
        // (أبيض -> ضيبأ).
        if word.ends_with(['أ', 'إ']) {
            score -= 2;
        }
        // Word-final لا/لإ is the reversed definite article.
        if word.ends_with("لا") && word.chars().count() > 3 {
            score -= 2;
        }
    }
    score
}

fn mirror_brackets(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '(' => ')',
            ')' => '(',
            '[' => ']',
            ']' => '[',
            '{' => '}',
            '}' => '{',
            '<' => '>',
            '>' => '<',
            '«' => '»',
            '»' => '«',
            other => other,
        })
        .collect()
}

/// Convert one visual-order RTL line to logical order (inverse UAX #9 L2).
pub fn visual_to_logical(line: &str) -> String {
    // Fold presentation forms back to standard letters (per character, so
    // NFKC does not decompose standard letters like إ into base + mark
    // that reversal would then separate).
    let normalized: String = line
        .chars()
        .flat_map(|c| {
            if ('\u{fb50}'..='\u{fdff}').contains(&c) || ('\u{fe70}'..='\u{feff}').contains(&c) {
                // A ligature glyph (لا) is one visual unit; expanding it in
                // visual order means emitting its letters reversed, so the
                // line reversal restores logical order.
                let mut expanded: Vec<char> = c.nfkc().collect();
                if expanded.len() > 1 {
                    expanded.reverse();
                }
                expanded
            } else {
                vec![c]
            }
        })
        .collect();
    let info = BidiInfo::new(&normalized, Some(Level::rtl()));
    let mut chars: Vec<char> = normalized.chars().collect();
    let mut levels: Vec<u8> = Vec::with_capacity(chars.len());
    for (byte_idx, _) in normalized.char_indices() {
        levels.push(info.levels.get(byte_idx).map(|l| l.number()).unwrap_or(1));
    }
    if let Some(max_level) = levels.iter().max().copied() {
        for threshold in (1..=max_level).rev() {
            let mut i = 0;
            while i < chars.len() {
                if levels[i] >= threshold {
                    let start = i;
                    while i < chars.len() && levels[i] >= threshold {
                        i += 1;
                    }
                    chars[start..i].reverse();
                } else {
                    i += 1;
                }
            }
        }
    }
    let logical: String = chars.into_iter().collect();
    // NFC recomposes letters NFKC decomposed (إ، أ، آ) and canonically
    // orders combining marks that reversal separated from their base.
    mirror_brackets(&logical).nfc().collect()
}

/// Repair one extracted line if it is visual-order RTL; otherwise return it
/// unchanged. LTR-dominant lines keep their order, but embedded RTL runs
/// (an Arabic phrase inside an English sentence) are repaired in place.
pub fn fix_rtl_line(line: &str) -> String {
    if !line.chars().any(is_strong_rtl) {
        return line.to_string();
    }
    // A line whose first strong character is LTR with a substantial Latin
    // share is an LTR sentence carrying an Arabic phrase, not an Arabic
    // line ending in a Latin word.
    let first_strong_ltr = line
        .chars()
        .find(|&c| is_strong_rtl(c) || is_strong_ltr(c))
        .is_some_and(is_strong_ltr);
    let rtl_chars = line.chars().filter(|&c| is_strong_rtl(c)).count();
    let ltr_chars = line.chars().filter(|&c| is_strong_ltr(c)).count();
    let ltr_sentence = first_strong_ltr && ltr_chars * 4 >= rtl_chars + ltr_chars;
    if is_rtl_dominant(line) && !ltr_sentence {
        if has_presentation_forms(line) {
            return visual_to_logical(line);
        }
        let converted = visual_to_logical(line);
        // Only flip when the result reads clearly more like Arabic; this
        // protects producers that already extract in logical order.
        if arabic_score(&converted) > arabic_score(line) {
            return converted;
        }
        return line.to_string();
    }
    fix_embedded_rtl_runs(line)
}

fn fix_embedded_rtl_runs(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        if is_strong_rtl(chars[i]) {
            // Extend over RTL chars, combining marks and spaces that sit
            // between two RTL words (a multi-word Arabic phrase).
            let start = i;
            let mut end = i;
            let mut j = i;
            while j < chars.len() {
                let c = chars[j];
                if is_strong_rtl(c) || unicode_bidi::bidi_class(c) == BidiClass::NSM {
                    j += 1;
                    end = j;
                } else if c == ' '
                    && chars[j + 1..]
                        .iter()
                        .take_while(|&&n| n == ' ')
                        .count()
                        < chars.len() - j
                    && chars[j + 1..]
                        .iter()
                        .find(|&&n| n != ' ')
                        .is_some_and(|&n| is_strong_rtl(n))
                {
                    j += 1;
                } else {
                    break;
                }
            }
            let run: String = chars[start..end].iter().collect();
            out.push_str(&fix_rtl_line(&run));
            i = end;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Repair every line of extracted text.
pub fn fix_rtl_text(text: &str) -> String {
    text.split('\n')
        .map(|line| fix_rtl_line(line.trim_end_matches('\r')))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_forms_convert_to_logical() {
        // "كتاب رسمي" as shaped visual glyphs.
        let visual = "\u{fef3}\u{fee2}\u{feb3}\u{fead} \u{fe8f}\u{fe8e}\u{fe98}\u{fedb}";
        assert!(has_presentation_forms(&visual));
        assert_eq!(fix_rtl_line(&visual), "كتاب رسمي");
    }

    #[test]
    fn visual_standard_arabic_converts() {
        assert_eq!(
            fix_rtl_line("ةمرتحملا ةيرادإلا نوؤشلا ةيريدم ىلإ"),
            "إلى مديرية الشؤون الإدارية المحترمة"
        );
    }

    #[test]
    fn already_logical_arabic_is_untouched() {
        let logical = "إلى مديرية الشؤون الإدارية المحترمة";
        assert_eq!(fix_rtl_line(logical), logical);
        assert_eq!(fix_rtl_line("مرحب ١٢٣"), "مرحب ١٢٣");
        assert_eq!(fix_rtl_line("فاتورة ٢٠٢٦"), "فاتورة ٢٠٢٦");
    }

    #[test]
    fn numbers_and_dates_survive() {
        // Logical: "المبلغ 1,250,000 دينار بتاريخ 2026-12-20"
        let visual = "2026-12-20 خيراتب رانيد 1,250,000 غلبملا";
        assert_eq!(
            fix_rtl_line(visual),
            "المبلغ 1,250,000 دينار بتاريخ 2026-12-20"
        );
    }

    #[test]
    fn mixed_latin_word_survives() {
        // Logical: "طلب تجهيز ورق A4 أبيض"
        let visual = "ضيبأ A4 قرو زيهجت بلط";
        assert_eq!(fix_rtl_line(visual), "طلب تجهيز ورق A4 أبيض");
    }

    #[test]
    fn brackets_mirror() {
        // Logical: "الموضوع (طلب تجهيز) عاجل"
        let visual = "لجاع (زيهجت بلط) عوضوملا";
        assert_eq!(fix_rtl_line(visual), "الموضوع (طلب تجهيز) عاجل");
    }

    #[test]
    fn diacritics_stay_attached() {
        // Logical: "تُسلَّم المواد خلال عشرة أيام"
        let visual = "مايأ ةرشع لالخ داوملا مَّلسُت";
        let fixed = fix_rtl_line(visual);
        assert_eq!(fixed, "تُسلَّم المواد خلال عشرة أيام".nfc().collect::<String>());
    }

    #[test]
    fn embedded_run_in_ltr_line() {
        let line = "Subject: ةيبتكم داوم زيهجت بلط (urgent)";
        assert_eq!(
            fix_rtl_line(line),
            "Subject: طلب تجهيز مواد مكتبية (urgent)"
        );
    }

    #[test]
    fn plain_ltr_untouched() {
        assert_eq!(fix_rtl_line("Hello world 2026"), "Hello world 2026");
    }
}
