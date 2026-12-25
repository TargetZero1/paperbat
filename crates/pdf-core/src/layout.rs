//! Positional text extraction: track text matrices through the content
//! stream, group fragments into lines by coordinates, and order lines and
//! columns by reading direction.
//!
//! `lopdf::Document::extract_text` returns fragments in content-stream
//! order with no positions, so multi-column pages and tables interleave
//! incorrectly and RTL lines arrive reversed (see [`crate::rtl`]). This
//! module parses the same operations with position tracking:
//! `q`/`Q`/`cm` for the CTM, `BT`/`ET`, `Tm`/`Td`/`TD`/`T*`/`TL` for the
//! text matrix, `Tf`/`Tc`/`Tw`/`Tz` for advance estimation, and
//! `Tj`/`TJ`/`'`/`"` for showing text.
//!
//! Reading order: a vertical-gutter (XY-cut) split separates genuine
//! multi-column layouts - long lines on both sides of a clear gutter -
//! and orders columns right-first on RTL pages. Short fragments (table
//! cells) do not trigger a column split; they stay row-wise and large
//! in-line gaps become ` | ` cell separators. Within a line, fragments
//! sort by x in the line's reading direction, then [`crate::rtl`] repairs
//! visual-order RTL.
//!
//! Limits: form XObjects (`Do`) are not recursed into, glyph widths are
//! estimated (no per-font width tables), and rotated text is grouped by
//! its origin only.

use crate::rtl::{fix_rtl_line, is_rtl_dominant};
use lopdf::content::Content;
use lopdf::{Document, Object, ObjectId};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct TextFragment {
    pub text: String,
    /// Origin in page space (points, PDF bottom-left origin).
    pub x: f32,
    pub y: f32,
    /// Estimated advance width in points.
    pub width: f32,
    pub font_size: f32,
}

type Matrix = [f32; 6]; // a b c d e f

const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn multiply(m: Matrix, n: Matrix) -> Matrix {
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}

fn translate(tx: f32, ty: f32) -> Matrix {
    [1.0, 0.0, 0.0, 1.0, tx, ty]
}

fn num(obj: Option<&Object>) -> f32 {
    match obj {
        Some(Object::Integer(i)) => *i as f32,
        Some(Object::Real(r)) => *r as f32,
        _ => 0.0,
    }
}

/// Decode a show-text operand list into (text, TJ adjustment in em).
fn decode_operands(
    encoding: &lopdf::Encoding,
    operands: &[Object],
    text: &mut String,
    adjust_em: &mut f32,
) {
    for operand in operands {
        match operand {
            Object::String(bytes, _) => {
                let _ = encoding.write_to_string(bytes, text);
            }
            Object::Array(arr) => decode_operands(encoding, arr, text, adjust_em),
            Object::Integer(i) => *adjust_em += -(*i as f32) / 1000.0,
            Object::Real(r) => *adjust_em += -(*r as f32) / 1000.0,
            _ => {}
        }
    }
}

/// Extract positioned text fragments from one page, in stream order.
pub fn extract_page_fragments(doc: &Document, page_id: ObjectId) -> Vec<TextFragment> {
    let Ok(fonts) = doc.get_page_fonts(page_id) else {
        return Vec::new();
    };
    let encodings: BTreeMap<Vec<u8>, lopdf::Encoding> = fonts
        .into_iter()
        .filter_map(|(name, font)| font.get_font_encoding(doc).ok().map(|e| (name, e)))
        .collect();
    let content_data = doc.get_page_content(page_id);
    let Ok(content) = Content::decode(&content_data) else {
        return Vec::new();
    };

    let mut fragments = Vec::new();
    let mut ctm_stack: Vec<Matrix> = Vec::new();
    let mut ctm = IDENTITY;
    let mut tm = IDENTITY;
    let mut tlm = IDENTITY;
    let mut leading = 0.0f32;
    let mut font_size = 12.0f32;
    let mut char_spacing = 0.0f32;
    let mut word_spacing = 0.0f32;
    let mut h_scale = 100.0f32;
    let mut encoding: Option<&lopdf::Encoding> = None;

    macro_rules! show {
        ($operands:expr) => {{
            if let Some(enc) = encoding {
                let mut text = String::new();
                let mut adjust_em = 0.0f32;
                decode_operands(enc, $operands, &mut text, &mut adjust_em);
                if !text.is_empty() {
                    let origin = multiply(tm, ctm);
                    let scale_x =
                        (origin[0] * origin[0] + origin[1] * origin[1]).sqrt().max(0.01);
                    let chars = text.chars().count() as f32;
                    let spaces = text.matches(' ').count() as f32;
                    let advance = (chars * 0.52 * font_size + adjust_em * font_size
                        + char_spacing * chars
                        + word_spacing * spaces)
                        * (h_scale / 100.0);
                    if !text.trim().is_empty() {
                        fragments.push(TextFragment {
                            text,
                            x: origin[4],
                            y: origin[5],
                            width: advance.abs() * scale_x,
                            font_size: font_size * scale_x,
                        });
                    }
                    tm = multiply(translate(advance, 0.0), tm);
                }
            }
        }};
    }

    for op in &content.operations {
        let ops = &op.operands;
        match op.operator.as_str() {
            "q" => ctm_stack.push(ctm),
            "Q" => {
                if let Some(prev) = ctm_stack.pop() {
                    ctm = prev;
                }
            }
            "cm" if ops.len() >= 6 => {
                let m = [
                    num(ops.first()),
                    num(ops.get(1)),
                    num(ops.get(2)),
                    num(ops.get(3)),
                    num(ops.get(4)),
                    num(ops.get(5)),
                ];
                ctm = multiply(m, ctm);
            }
            "BT" => {
                tm = IDENTITY;
                tlm = IDENTITY;
            }
            "Tf" => {
                if let Some(name) = ops.first().and_then(|o| o.as_name().ok()) {
                    encoding = encodings.get(name);
                }
                font_size = num(ops.get(1)).abs().max(1.0);
            }
            "TL" => leading = num(ops.first()),
            "Tc" => char_spacing = num(ops.first()),
            "Tw" => word_spacing = num(ops.first()),
            "Tz" => h_scale = num(ops.first()),
            "Tm" if ops.len() >= 6 => {
                tm = [
                    num(ops.first()),
                    num(ops.get(1)),
                    num(ops.get(2)),
                    num(ops.get(3)),
                    num(ops.get(4)),
                    num(ops.get(5)),
                ];
                tlm = tm;
            }
            "Td" | "TD" => {
                let (tx, ty) = (num(ops.first()), num(ops.get(1)));
                if op.operator == "TD" {
                    leading = -ty;
                }
                tlm = multiply(translate(tx, ty), tlm);
                tm = tlm;
            }
            "T*" => {
                tlm = multiply(translate(0.0, -leading), tlm);
                tm = tlm;
            }
            "Tj" | "TJ" => show!(ops),
            "'" => {
                tlm = multiply(translate(0.0, -leading), tlm);
                tm = tlm;
                show!(ops);
            }
            "\"" => {
                word_spacing = num(ops.first());
                char_spacing = num(ops.get(1));
                tlm = multiply(translate(0.0, -leading), tlm);
                tm = tlm;
                if let Some(s) = ops.get(2) {
                    show!(std::slice::from_ref(s));
                }
            }
            _ => {}
        }
    }
    fragments
}

fn assemble_line(mut frags: Vec<&TextFragment>) -> String {
    let joined: String = frags.iter().map(|f| f.text.as_str()).collect();
    let rtl = is_rtl_dominant(&joined);
    frags.sort_by(|a, b| {
        if rtl {
            b.x.partial_cmp(&a.x).unwrap_or(std::cmp::Ordering::Equal)
        } else {
            a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal)
        }
    });
    let frags_len = frags.len();
    // Glyph-level fragments (average <= 2 chars) carry no word boundaries:
    // the assembled line is one visual string and must be repaired whole.
    let glyph_level = frags_len > 1
        && frags.iter().map(|f| f.text.chars().count()).sum::<usize>() <= frags_len * 2;
    if rtl && glyph_level {
        // Digit and Latin glyphs are positioned left-to-right even inside
        // an RTL line; the descending sort reversed them, so flip those
        // runs back.
        let ltr_glyph = |f: &TextFragment| {
            !f.text.trim().is_empty()
                && f.text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || ('\u{0660}'..='\u{0669}').contains(&c)
                        || ('\u{06f0}'..='\u{06f9}').contains(&c) || ".,:/-".contains(c))
        };
        let mut i = 0;
        while i < frags.len() {
            if ltr_glyph(frags[i]) {
                let start = i;
                while i < frags.len() && ltr_glyph(frags[i]) {
                    i += 1;
                }
                frags[start..i].reverse();
            } else {
                i += 1;
            }
        }
    }
    let mut line = String::new();
    let mut prev: Option<&TextFragment> = None;
    for frag in frags {
        if let Some(p) = prev {
            let gap = if rtl {
                p.x - (frag.x + frag.width)
            } else {
                frag.x - (p.x + p.width)
            };
            let size = frag.font_size.max(1.0);
            if gap > size * 2.5 {
                if !line.ends_with(' ') {
                    line.push(' ');
                }
                line.push_str("| ");
            } else if !line.ends_with(' ') && !frag.text.starts_with(' ') {
                // Estimated widths can hide a real gap; a script change at
                // the boundary (Arabic <-> digit/Latin) implies a space.
                let boundary_space = line.chars().last().is_some_and(|a| {
                    frag.text.chars().next().is_some_and(|b| {
                        (a.is_alphabetic() && b.is_ascii_digit())
                            || (a.is_ascii_digit() && b.is_alphabetic())
                    })
                });
                if gap > size * if glyph_level { 0.18 } else { 0.4 } || boundary_space {
                    line.push(' ');
                }
            }
        }
        // Multi-fragment lines: fragments are already in reading order by
        // position, so repair each fragment on its own (visual word ->
        // logical word) without flipping the assembled line again.
        // Single-fragment lines carry the whole visual line and are
        // repaired as a unit, which also keeps embedded numbers intact.
        if frags_len > 1 && !glyph_level {
            line.push_str(&fix_rtl_line(frag.text.trim()));
        } else {
            line.push_str(&frag.text);
        }
        prev = Some(frag);
    }
    if frags_len > 1 && !glyph_level {
        line.trim().to_string()
    } else {
        fix_rtl_line(line.trim())
    }
}

fn fragments_to_lines(fragments: &[TextFragment]) -> Vec<String> {
    let mut sorted: Vec<&TextFragment> = fragments.iter().collect();
    sorted.sort_by(|a, b| b.y.partial_cmp(&a.y).unwrap_or(std::cmp::Ordering::Equal));
    let mut lines: Vec<(f32, Vec<&TextFragment>)> = Vec::new();
    for frag in sorted {
        let tol = (frag.font_size * 0.4).max(2.0);
        match lines.iter_mut().find(|(y, _)| (y - frag.y).abs() <= tol) {
            Some((_, group)) => group.push(frag),
            None => lines.push((frag.y, vec![frag])),
        }
    }
    lines.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    lines
        .into_iter()
        .map(|(_, group)| assemble_line(group))
        .filter(|l| !l.is_empty())
        .collect()
}

/// Find a vertical gutter that separates two text columns: a clear x-band
/// no fragment crosses, with long lines on both sides. Table cells are
/// short and deliberately do not qualify.
fn column_split(fragments: &[TextFragment]) -> Option<f32> {
    let mut intervals: Vec<(f32, f32)> =
        fragments.iter().map(|f| (f.x, f.x + f.width)).collect();
    intervals.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut merged: Vec<(f32, f32)> = Vec::new();
    for (x0, x1) in intervals {
        match merged.last_mut() {
            Some(last) if x0 <= last.1 => last.1 = last.1.max(x1),
            _ => merged.push((x0, x1)),
        }
    }
    let mut best: Option<(f32, f32)> = None; // (gutter width, split x)
    for pair in merged.windows(2) {
        let gutter = pair[1].0 - pair[0].1;
        if gutter >= 18.0 && best.is_none_or(|(w, _)| gutter > w) {
            best = Some((gutter, (pair[0].1 + pair[1].0) / 2.0));
        }
    }
    let (_, split_x) = best?;
    let (left, right): (Vec<_>, Vec<_>) =
        fragments.iter().partition(|f| f.x + f.width / 2.0 < split_x);
    let long_lines = |side: &[&TextFragment]| {
        side.iter()
            .filter(|f| f.width > 80.0 || f.text.chars().count() > 20)
            .count()
    };
    if left.len() >= 3 && right.len() >= 3 && long_lines(&left) >= 2 && long_lines(&right) >= 2 {
        Some(split_x)
    } else {
        None
    }
}

fn ordered_lines(fragments: &[TextFragment], page_rtl: bool) -> Vec<String> {
    if let Some(split_x) = column_split(fragments) {
        let (left, right): (Vec<TextFragment>, Vec<TextFragment>) = fragments
            .iter()
            .cloned()
            .partition(|f| f.x + f.width / 2.0 < split_x);
        let (first, second) = if page_rtl {
            (right, left)
        } else {
            (left, right)
        };
        let mut lines = ordered_lines(&first, page_rtl);
        lines.extend(ordered_lines(&second, page_rtl));
        lines
    } else {
        fragments_to_lines(fragments)
    }
}

/// Assemble positioned fragments into reading-order text.
pub fn fragments_to_text(fragments: &[TextFragment]) -> String {
    fragments_to_text_in_page(fragments, None)
}

fn fragments_to_text_in_page(fragments: &[TextFragment], page_width: Option<f32>) -> String {
    if fragments.is_empty() {
        return String::new();
    }
    let all: String = fragments.iter().map(|f| f.text.as_str()).collect();
    // Fragments far outside the page box mean positions cannot be trusted
    // for column detection; fall back to plain line grouping.
    let positions_sane = page_width.is_none_or(|w| {
        fragments
            .iter()
            .all(|f| f.x >= -50.0 && f.x <= w + 50.0)
    });
    if positions_sane {
        ordered_lines(fragments, is_rtl_dominant(&all)).join("\n")
    } else {
        fragments_to_lines(fragments).join("\n")
    }
}

/// Reading-order text for one page; empty when nothing could be positioned.
pub fn extract_page_text(doc: &Document, page_id: ObjectId) -> String {
    let (page_width, _) = crate::page::displayed_size(doc, page_id);
    fragments_to_text_in_page(
        &extract_page_fragments(doc, page_id),
        (page_width > 0.0).then_some(page_width),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frag(text: &str, x: f32, y: f32) -> TextFragment {
        TextFragment {
            text: text.to_string(),
            x,
            y,
            width: text.chars().count() as f32 * 6.0,
            font_size: 12.0,
        }
    }

    #[test]
    fn lines_sort_top_to_bottom() {
        let frags = vec![frag("second", 72.0, 700.0), frag("first", 72.0, 720.0)];
        assert_eq!(fragments_to_text(&frags), "first\nsecond");
    }

    #[test]
    fn rtl_fragments_sort_right_to_left() {
        // Visual fragments of "طلب تجهيز مواد" as separate positioned words.
        let frags = vec![
            frag("داوم", 130.0, 720.0),
            frag("زيهجت", 170.0, 720.0),
            frag("بلط", 220.0, 720.0),
        ];
        assert_eq!(fragments_to_text(&frags), "طلب تجهيز مواد");
    }

    #[test]
    fn table_cells_stay_row_wise_with_separators() {
        let frags = vec![
            frag("المادة", 400.0, 720.0),
            frag("الكمية", 250.0, 720.0),
            frag("قلم حبر", 400.0, 700.0),
            frag("120", 250.0, 700.0),
        ];
        let text = fragments_to_text(&frags);
        assert_eq!(text, "المادة | الكمية\nقلم حبر | 120");
    }

    #[test]
    fn two_rtl_columns_read_right_first() {
        let mut frags = Vec::new();
        for i in 0..4 {
            let y = 720.0 - i as f32 * 20.0;
            frags.push(frag("نميألا دومعلا يف صنلا اذه", 320.0, y));
            frags.push(frag("رسيألا دومعلا يف صنلا اذه", 60.0, y));
        }
        let text = fragments_to_text(&frags);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 8);
        assert!(lines[..4].iter().all(|l| l.contains("الأيمن")), "{text}");
        assert!(lines[4..].iter().all(|l| l.contains("الأيسر")), "{text}");
    }
}
