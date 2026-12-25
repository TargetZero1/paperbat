//! Arabic / RTL text repair for extracted PDF text.
//!
//! lopdf returns glyphs in visual (display) order, so Arabic comes out
//! reversed character by character, often as presentation forms
//! (U+FB50..U+FEFF). This module normalises presentation forms to standard
//! letters (NFKC) and reverses each maximal Arabic run back to logical
//! order, leaving Latin/digits runs untouched. Lines without Arabic are
//! returned unchanged.

use unicode_normalization::UnicodeNormalization;

fn is_arabic(c: char) -> bool {
    matches!(c, '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}' | '\u{08A0}'..='\u{08FF}' | '\u{FB50}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}')
}

/// Characters allowed inside an Arabic run between Arabic letters.
fn is_run_char(c: char) -> bool {
    is_arabic(c)
        || c.is_ascii_digit()
        || matches!(c, ' ' | '.' | ',' | ':' | ';' | '?' | '!' | '-' | '(' | ')' | '%' | '؟' | '،' | '؛')
}

pub fn contains_arabic(s: &str) -> bool {
    s.chars().any(is_arabic)
}

/// Repair one extracted page/document text.
pub fn fix_rtl_text(input: &str) -> String {
    if !contains_arabic(input) {
        return input.to_string();
    }
    let normalized: String = input.nfkc().collect();
    normalized
        .split('\n')
        .map(fix_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn fix_line(line: &str) -> String {
    if !contains_arabic(line) {
        return line.to_string();
    }
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        if is_arabic(chars[i]) {
            // Maximal run of run-chars starting at an Arabic letter; trim
            // trailing spaces/punctuation that belong to the next segment.
            let start = i;
            while i < chars.len() && is_run_char(chars[i]) {
                i += 1;
            }
            let mut end = i;
            while end > start && !is_arabic(chars[end - 1]) {
                end -= 1;
            }
            out.extend(chars[start..end].iter().rev());
            out.extend(&chars[end..i]);
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverses_arabic_runs() {
        assert_eq!(fix_rtl_text("ثحبلا لاؤس"), "سؤال البحث");
    }

    #[test]
    fn leaves_english_untouched() {
        assert_eq!(fix_rtl_text("The Research Question"), "The Research Question");
    }

    #[test]
    fn mixed_line() {
        assert_eq!(fix_rtl_text("مادختسا PICO و"), "استخدام PICO و");
    }
}
