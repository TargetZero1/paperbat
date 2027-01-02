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

use crate::edit_in_place::FontMetrics;
use crate::rtl::{fix_rtl_line, is_rtl_dominant, visual_to_logical};
use crate::text_encoding::TextEncoding;
use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId};
use std::collections::{BTreeMap, HashMap, HashSet};
use unicode_bidi::BidiClass;

#[derive(Debug, Clone, PartialEq)]
pub struct TextFragment {
    pub text: String,
    /// Origin in page space (points, PDF bottom-left origin).
    pub x: f32,
    pub y: f32,
    /// Estimated advance width in points.
    pub width: f32,
    pub font_size: f32,
    /// Explicit whitespace fragment retained for accurate RTL/LTR spacing.
    pub is_space: bool,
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

/// Per-CID advance widths (in em units, i.e. `/W` divided by 1000) for a Type0 font.
#[derive(Debug, Clone)]
struct CidFontWidths {
    widths: HashMap<u16, f32>,
    default_w: f32,
}

impl CidFontWidths {
    fn width_em(&self, cid: u16) -> f32 {
        self.widths.get(&cid).copied().unwrap_or(self.default_w)
    }
}

fn resolve_array_ref<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a [Object]> {
    match obj {
        Object::Array(arr) => Some(arr.as_slice()),
        Object::Reference(id) => doc
            .get_object(*id)
            .ok()
            .and_then(|o| o.as_array().ok())
            .map(Vec::as_slice),
        _ => None,
    }
}

fn parse_cid_font_widths(doc: &Document, font_dict: &Dictionary) -> Option<CidFontWidths> {
    if font_dict
        .get(b"Subtype")
        .ok()
        .and_then(|o| o.as_name().ok())
        != Some(b"Type0")
    {
        return None;
    }
    let desc_entry = font_dict.get(b"DescendantFonts").ok()?;
    let desc_arr = resolve_array_ref(doc, desc_entry)?;
    let cid_dict = resolve_dict_ref(doc, desc_arr.first()?)?;
    let default_w = cid_dict
        .get(b"DW")
        .ok()
        .map(|o| num(Some(o)))
        .filter(|&w| w.is_finite() && w > 0.0)
        .unwrap_or(1000.0)
        / 1000.0;

    let mut widths = HashMap::new();
    if let Ok(w_entry) = cid_dict.get(b"W")
        && let Some(arr) = resolve_array_ref(doc, w_entry)
    {
        let mut i = 0;
        while i + 1 < arr.len() {
            let c_first = num(arr.get(i)).max(0.0) as u16;
            if let Some(ws) = resolve_array_ref(doc, &arr[i + 1]) {
                for (off, w) in ws.iter().enumerate() {
                    if let Some(cid) = c_first.checked_add(off as u16) {
                        widths.insert(cid, num(Some(w)) / 1000.0);
                    }
                }
                i += 2;
            } else if i + 2 < arr.len() {
                let c_last =
                    (num(arr.get(i + 1)).max(0.0) as u16).min(c_first.saturating_add(4096));
                let w = num(arr.get(i + 2)) / 1000.0;
                for cid in c_first..=c_last {
                    widths.insert(cid, w);
                }
                i += 3;
            } else {
                break;
            }
        }
    }

    Some(CidFontWidths { widths, default_w })
}

/// Decode a show-text operand list including numerical advances, which may appear
/// without strings (for instance after a direct text-object duplicate).
struct DecodedShow {
    text: String,
    adjust_em: f32,
    exact_em: Option<f32>,
    simple_chars: usize,
    simple_spaces: usize,
}

fn decode_operands(
    encoding: &TextEncoding<'_>,
    cid_widths: Option<&CidFontWidths>,
    simple_metrics: Option<&FontMetrics>,
    operands: &[Object],
    show: &mut DecodedShow,
) {
    for operand in operands {
        match operand {
            Object::String(bytes, _) => {
                let _ = encoding.write_to_string(bytes, &mut show.text);
                let width = if let Some(cw) = cid_widths
                    && bytes.len().is_multiple_of(2)
                {
                    Some(
                        bytes
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .map(|c| cw.width_em(u16::from_be_bytes(*c)))
                            .sum::<f32>(),
                    )
                } else {
                    simple_metrics.and_then(|m| m.exact_simple_width_em(bytes))
                };
                show.exact_em = show.exact_em.zip(width).map(|(prev, w)| prev + w);
                show.simple_chars += bytes.len();
                show.simple_spaces += bytes.iter().filter(|&&b| b == b' ').count();
            }
            Object::Array(arr) => decode_operands(encoding, cid_widths, simple_metrics, arr, show),
            Object::Integer(i) => show.adjust_em += -(*i as f32) / 1000.0,
            Object::Real(r) => show.adjust_em += -(*r as f32) / 1000.0,
            _ => {}
        }
    }
}

fn resolve_dict_ref<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a Dictionary> {
    match obj {
        Object::Dictionary(d) => Some(d),
        Object::Reference(id) => doc.get_object(*id).ok().and_then(|o| o.as_dict().ok()),
        _ => None,
    }
}

fn merge_font_dicts(
    doc: &Document,
    resources: &Dictionary,
    parent_fonts: &BTreeMap<Vec<u8>, Dictionary>,
) -> BTreeMap<Vec<u8>, Dictionary> {
    let mut fonts = parent_fonts.clone();
    if let Ok(font_obj) = resources.get(b"Font")
        && let Some(font_dict) = resolve_dict_ref(doc, font_obj)
    {
        for (name, val) in font_dict.iter() {
            if let Some(fd) = resolve_dict_ref(doc, val) {
                fonts.insert(name.clone(), fd.clone());
            }
        }
    }
    fonts
}

fn is_combining_or_format(ch: char) -> bool {
    unicode_bidi::bidi_class(ch) == BidiClass::NSM || matches!(ch, '\u{200c}' | '\u{200d}')
}

fn is_single_grapheme(text: &str) -> bool {
    text.chars().filter(|&c| !is_combining_or_format(c)).count() <= 1
}

/// True for a single base glyph or a 2-codepoint Arabic Lam-Alef ligature glyph.
fn is_single_rtl_glyph(text: &str) -> bool {
    if is_single_grapheme(text) {
        return true;
    }
    let mut it = text.chars().filter(|&c| !is_combining_or_format(c));
    matches!(
        (it.next(), it.next(), it.next()),
        (
            Some('\u{0644}'),
            Some('\u{0627}' | '\u{0623}' | '\u{0625}' | '\u{0622}'),
            None
        )
    )
}

#[allow(clippy::too_many_arguments)]
fn extract_stream_fragments(
    doc: &Document,
    content_bytes: &[u8],
    resources: &Dictionary,
    initial_ctm: Matrix,
    parent_fonts: &BTreeMap<Vec<u8>, Dictionary>,
    visited_forms: &mut HashSet<ObjectId>,
    depth: u8,
    fragments: &mut Vec<TextFragment>,
) {
    if depth > 8 {
        return;
    }
    let Ok(content) = Content::decode(content_bytes) else {
        return;
    };
    let merged_fonts = merge_font_dicts(doc, resources, parent_fonts);
    let encodings: BTreeMap<Vec<u8>, TextEncoding<'_>> = merged_fonts
        .iter()
        .filter_map(|(name, fd)| {
            crate::text_encoding::font_text_encoding(doc, fd).map(|e| (name.clone(), e))
        })
        .collect();
    let cid_widths_map: BTreeMap<Vec<u8>, CidFontWidths> = merged_fonts
        .iter()
        .filter_map(|(name, fd)| parse_cid_font_widths(doc, fd).map(|w| (name.clone(), w)))
        .collect();
    let simple_widths_map: BTreeMap<Vec<u8>, FontMetrics> = merged_fonts
        .iter()
        .filter(|(name, _)| !cid_widths_map.contains_key(*name))
        .map(|(name, fd)| {
            (
                name.clone(),
                FontMetrics::from_dict(doc, fd, &String::from_utf8_lossy(name)),
            )
        })
        .collect();
    let mut ctm_stack: Vec<Matrix> = Vec::new();
    let mut ctm = initial_ctm;
    let mut tm = IDENTITY;
    let mut tlm = IDENTITY;
    let mut leading = 0.0f32;
    let mut font_size = 12.0f32;
    let mut char_spacing = 0.0f32;
    let mut word_spacing = 0.0f32;
    let mut h_scale = 100.0f32;
    let mut encoding: Option<&TextEncoding<'_>> = None;
    let mut active_widths: Option<&CidFontWidths> = None;
    let mut active_simple_metrics: Option<&FontMetrics> = None;

    macro_rules! show {
        ($operands:expr) => {{
            if let Some(enc) = encoding {
                let mut decoded = DecodedShow {
                    text: String::new(),
                    adjust_em: 0.0,
                    exact_em: Some(0.0),
                    simple_chars: 0,
                    simple_spaces: 0,
                };
                decode_operands(
                    enc,
                    active_widths,
                    active_simple_metrics,
                    $operands,
                    &mut decoded,
                );
                let simple_exact = active_widths.is_none() && decoded.exact_em.is_some();
                let (chars, spaces) = if simple_exact {
                    (decoded.simple_chars as f32, decoded.simple_spaces as f32)
                } else {
                    (
                        decoded.text.chars().count() as f32,
                        decoded.text.matches(' ').count() as f32,
                    )
                };
                let base_em = decoded.exact_em.unwrap_or(chars * 0.52);
                let advance = (base_em * font_size
                    + decoded.adjust_em * font_size
                    + char_spacing * chars
                    + word_spacing * spaces)
                    * (h_scale / 100.0);
                if !decoded.text.is_empty() {
                    let origin = multiply(tm, ctm);
                    let scale_x = (origin[0] * origin[0] + origin[1] * origin[1])
                        .sqrt()
                        .max(0.01);
                    let is_space = decoded.text.trim().is_empty();
                    fragments.push(TextFragment {
                        text: decoded.text,
                        x: origin[4],
                        y: origin[5],
                        width: advance.abs() * scale_x,
                        font_size: font_size * scale_x,
                        is_space,
                    });
                }
                // A numerical-only TJ moves the text matrix even without a text fragment.
                if advance.is_finite() {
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
            "Do" => {
                if let Some(name) = ops.first().and_then(|o| o.as_name().ok())
                    && let Ok(xobj_entry) = resources.get(b"XObject")
                    && let Some(xobjs) = resolve_dict_ref(doc, xobj_entry)
                    && let Ok(ref_obj) = xobjs.get(name)
                    && let Ok(obj_id) = ref_obj.as_reference()
                    && visited_forms.insert(obj_id)
                {
                    if let Ok(Object::Stream(stream)) = doc.get_object(obj_id) {
                        let is_form = stream
                            .dict
                            .get(b"Subtype")
                            .ok()
                            .and_then(|o| o.as_name().ok())
                            == Some(b"Form");
                        if is_form {
                            let form_mat = stream
                                .dict
                                .get(b"Matrix")
                                .ok()
                                .and_then(|m| match m {
                                    Object::Array(arr) => Some(arr),
                                    Object::Reference(id) => {
                                        doc.get_object(*id).ok().and_then(|o| o.as_array().ok())
                                    }
                                    _ => None,
                                })
                                .filter(|arr| arr.len() >= 6)
                                .map(|arr| {
                                    [
                                        num(arr.first()),
                                        num(arr.get(1)),
                                        num(arr.get(2)),
                                        num(arr.get(3)),
                                        num(arr.get(4)),
                                        num(arr.get(5)),
                                    ]
                                })
                                .unwrap_or(IDENTITY);
                            let form_res = stream
                                .dict
                                .get(b"Resources")
                                .ok()
                                .and_then(|r| resolve_dict_ref(doc, r))
                                .cloned()
                                .unwrap_or_else(|| resources.clone());
                            if let Ok(decoded) = stream.decompressed_content_with_limit(
                                crate::load::MAX_DECOMPRESSED_STREAM_BYTES,
                            ) {
                                extract_stream_fragments(
                                    doc,
                                    &decoded,
                                    &form_res,
                                    multiply(form_mat, ctm),
                                    &merged_fonts,
                                    visited_forms,
                                    depth + 1,
                                    fragments,
                                );
                            }
                        }
                    }
                    visited_forms.remove(&obj_id);
                }
            }
            "BT" => {
                tm = IDENTITY;
                tlm = IDENTITY;
            }
            "Tf" => {
                if let Some(name) = ops.first().and_then(|o| o.as_name().ok()) {
                    encoding = encodings.get(name);
                    active_widths = cid_widths_map.get(name);
                    active_simple_metrics = simple_widths_map.get(name);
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
}

/// Extract positioned text fragments from one page, in stream order.
pub fn extract_page_fragments(doc: &Document, page_id: ObjectId) -> Vec<TextFragment> {
    let resources = crate::edit_in_place::page_resources(doc, page_id);
    let content_data = crate::load::page_content(doc, page_id).unwrap_or_default();
    let base_fonts = BTreeMap::new();
    let mut visited_forms = HashSet::new();
    let mut fragments = Vec::new();
    extract_stream_fragments(
        doc,
        &content_data,
        &resources,
        IDENTITY,
        &base_fonts,
        &mut visited_forms,
        0,
        &mut fragments,
    );
    fragments
}

fn push_visual_rtl_frag(out: &mut String, text: &str) {
    if text.chars().count() > 1
        && (crate::rtl::has_rtl_chars(text)
            || text.contains('\u{200c}')
            || text.contains('\u{200d}'))
    {
        // Multi-codepoint /ToUnicode sequences on a single glyph (such as ZWNJ attached
        // to the preceding Persian letter or a Lam-Alef ligature) are already in logical
        // order; reverse them before visual_to_logical reverses the line back to logical.
        out.extend(text.chars().rev());
    } else {
        out.push_str(text);
    }
}

#[derive(Clone, Copy)]
struct LineAssembly {
    gap_separator: char,
    dedup_overprint: bool,
}

const EXTRACT_ASSEMBLY: LineAssembly = LineAssembly {
    gap_separator: '|',
    dedup_overprint: false,
};

fn assemble_line(mut frags: Vec<&TextFragment>, assembly: LineAssembly) -> String {
    if assembly.dedup_overprint {
        // The editable text layer coalesces identical near-overlapping draws
        // used by PDF producers for faux bold. Search should count the same
        // visible text once, rather than synthesizing two unselectable hits.
        frags.sort_by(|a, b| a.x.total_cmp(&b.x));
        frags.dedup_by(|current, previous| {
            current.text == previous.text
                && (current.x - previous.x).abs() <= previous.font_size * 0.18
                && (current.y - previous.y).abs() <= previous.font_size * 0.18
        });
    }
    let non_space: Vec<&TextFragment> = frags.iter().copied().filter(|f| !f.is_space).collect();
    if non_space.is_empty() {
        return String::new();
    }
    let joined: String = non_space.iter().map(|f| f.text.as_str()).collect();
    let has_rtl = crate::rtl::has_rtl_chars(&joined);
    let rtl = is_rtl_dominant(&joined);
    let non_space_len = non_space.len();
    let single_glyph = non_space_len > 1 && non_space.iter().all(|f| is_single_rtl_glyph(&f.text));

    // Glyph-level RTL fragments sorted in visual left-to-right order can be
    // converted directly from visual to logical order without heuristic flips.
    if rtl && single_glyph {
        frags.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
        let has_explicit_space = frags.iter().any(|f| f.is_space);
        let mut line = String::new();
        let mut prev: Option<&TextFragment> = None;
        for frag in frags {
            if frag.is_space {
                if !line.is_empty() && !line.ends_with(' ') {
                    line.push(' ');
                }
                continue;
            }
            if let Some(p) = prev {
                let gap = frag.x - (p.x + p.width);
                let size = frag.font_size.max(1.0);
                if gap > size * 2.5 {
                    if !line.ends_with(' ') {
                        line.push(' ');
                    }
                    line.push(assembly.gap_separator);
                    line.push(' ');
                } else if !line.ends_with(' ') && !frag.text.starts_with(' ') {
                    let boundary_space = !has_explicit_space
                        && line.chars().last().is_some_and(|a| {
                            frag.text.chars().next().is_some_and(|b| {
                                (a.is_alphabetic() && b.is_ascii_digit())
                                    || (a.is_ascii_digit() && b.is_alphabetic())
                            })
                        });
                    let space_thresh = if has_explicit_space { 0.85 } else { 0.35 };
                    if gap > size * space_thresh || boundary_space {
                        line.push(' ');
                    }
                }
            }
            push_visual_rtl_frag(&mut line, &frag.text);
            prev = Some(frag);
        }
        return visual_to_logical(line.trim());
    }

    // LTR-dominant line containing embedded single-glyph RTL fragments (e.g. "Invoice: فاتورة ٢٠٢٦"):
    // keep LTR order globally, and convert each contiguous visual RTL+digit cluster back to logical.
    if !rtl && has_rtl && non_space_len > 1 {
        frags.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
        let is_rtl_or_num_frag = |f: &TextFragment| {
            let t = f.text.trim();
            !t.is_empty()
                && (crate::rtl::has_rtl_chars(t)
                    || t.chars().all(|c| {
                        ('\u{0660}'..='\u{0669}').contains(&c)
                            || ('\u{06f0}'..='\u{06f9}').contains(&c)
                    }))
        };
        let mut line = String::new();
        let mut i = 0;
        let mut prev_vis: Option<&TextFragment> = None;
        while i < frags.len() {
            if frags[i].is_space {
                if !line.is_empty() && !line.ends_with(' ') {
                    line.push(' ');
                }
                i += 1;
                continue;
            }
            if is_rtl_or_num_frag(frags[i]) && is_single_grapheme(&frags[i].text) {
                let start = i;
                let mut end = i;
                let mut saw_rtl = crate::rtl::has_rtl_chars(&frags[i].text);
                let mut j = i + 1;
                while j < frags.len() {
                    if frags[j].is_space {
                        // Bridge spaces strictly inside the RTL+digit run.
                        let next_in_run = frags[j + 1..]
                            .iter()
                            .find(|f| !f.is_space)
                            .is_some_and(|f| is_rtl_or_num_frag(f) && is_single_grapheme(&f.text));
                        if next_in_run {
                            j += 1;
                            continue;
                        }
                        break;
                    }
                    if is_rtl_or_num_frag(frags[j]) && is_single_grapheme(&frags[j].text) {
                        if crate::rtl::has_rtl_chars(&frags[j].text) {
                            saw_rtl = true;
                        }
                        j += 1;
                        end = j;
                    } else {
                        break;
                    }
                }
                if saw_rtl && end > start {
                    if let Some(p) = prev_vis {
                        let gap = frags[start].x - (p.x + p.width);
                        let size = frags[start].font_size.max(1.0);
                        if !line.is_empty() && !line.ends_with(' ') && gap > size * 0.18 {
                            line.push(' ');
                        }
                    }
                    let run_has_space = frags[start..end].iter().any(|rf| rf.is_space);
                    let run_space_thresh = if run_has_space { 0.85 } else { 0.35 };
                    let mut run_buf = String::new();
                    let mut run_prev: Option<&TextFragment> = None;
                    for rf in &frags[start..end] {
                        if rf.is_space {
                            if !run_buf.is_empty() && !run_buf.ends_with(' ') {
                                run_buf.push(' ');
                            }
                            continue;
                        }
                        if let Some(rp) = run_prev {
                            let gap = rf.x - (rp.x + rp.width);
                            let size = rf.font_size.max(1.0);
                            if !run_buf.ends_with(' ') && gap > size * run_space_thresh {
                                run_buf.push(' ');
                            }
                        }
                        push_visual_rtl_frag(&mut run_buf, &rf.text);
                        run_prev = Some(rf);
                    }
                    line.push_str(&visual_to_logical(run_buf.trim()));
                    prev_vis = run_prev;
                    i = end;
                    continue;
                }
            }
            let frag = frags[i];
            if let Some(p) = prev_vis {
                let gap = frag.x - (p.x + p.width);
                let size = frag.font_size.max(1.0);
                if gap > size * 2.5 {
                    if !line.ends_with(' ') {
                        line.push(' ');
                    }
                    line.push(assembly.gap_separator);
                    line.push(' ');
                } else if !line.ends_with(' ') && !frag.text.starts_with(' ') && gap > size * 0.4 {
                    line.push(' ');
                }
            }
            line.push_str(&fix_rtl_line(frag.text.trim()));
            prev_vis = Some(frag);
            i += 1;
        }
        return line.trim().to_string();
    }

    // Producers that draw each glyph with its own show operator (calibre) and Bengali
    // font fallback emit explicit space glyphs whose advances can be narrower than the
    // geometric gap threshold. Keep those drawn space fragments in reading order.
    let preserve_spaces = rtl || crate::fonts::contains_bengali(&joined);
    let has_explicit_space = frags.iter().any(|f| f.is_space);
    let mut ordered = if preserve_spaces || has_explicit_space {
        frags
    } else {
        non_space
    };
    ordered.sort_by(|a, b| {
        if rtl {
            b.x.partial_cmp(&a.x).unwrap_or(std::cmp::Ordering::Equal)
        } else {
            a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal)
        }
    });
    if rtl && non_space_len > 1 {
        let ltr_frag = |f: &TextFragment| {
            !f.is_space
                && !f.text.trim().is_empty()
                && f.text.chars().all(|c| {
                    c.is_ascii_alphanumeric()
                        || ('\u{0660}'..='\u{0669}').contains(&c)
                        || ('\u{06f0}'..='\u{06f9}').contains(&c)
                        || ".,:/- ".contains(c)
                })
        };
        let mut i = 0;
        while i < ordered.len() {
            if ltr_frag(ordered[i]) {
                let start = i;
                while i < ordered.len() && ltr_frag(ordered[i]) {
                    i += 1;
                }
                ordered[start..i].reverse();
            } else {
                i += 1;
            }
        }
    }

    let mut line = String::new();
    let mut prev: Option<&TextFragment> = None;
    for frag in ordered {
        if frag.is_space {
            if !line.is_empty() && !line.ends_with(' ') {
                line.push(' ');
            }
            continue;
        }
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
                line.push(assembly.gap_separator);
                line.push(' ');
            } else if !line.ends_with(' ') && !frag.text.starts_with(' ') {
                let boundary_space = !has_explicit_space
                    && line.chars().last().is_some_and(|a| {
                        frag.text.chars().next().is_some_and(|b| {
                            (a.is_alphabetic() && b.is_ascii_digit())
                                || (a.is_ascii_digit() && b.is_alphabetic())
                        })
                    });
                let space_thresh = if has_explicit_space { 0.85 } else { 0.4 };
                if gap > size * space_thresh || boundary_space {
                    line.push(' ');
                }
            }
        }
        if non_space_len > 1 {
            let trimmed = frag.text.trim();
            if rtl && is_single_rtl_glyph(trimmed) {
                line.push_str(trimmed);
            } else {
                line.push_str(&fix_rtl_line(trimmed));
            }
        } else {
            line.push_str(&frag.text);
        }
        prev = Some(frag);
    }
    if non_space_len > 1 {
        line.trim().to_string()
    } else {
        fix_rtl_line(line.trim())
    }
}

fn fragments_to_lines(fragments: &[TextFragment], assembly: LineAssembly) -> Vec<String> {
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
        .map(|(_, group)| assemble_line(group, assembly))
        .filter(|l| !l.is_empty())
        .collect()
}

/// Find a vertical gutter that separates two text columns: a clear x-band
/// no fragment crosses, with long lines on both sides. Table cells are
/// short and deliberately do not qualify.
fn column_split(fragments: &[TextFragment]) -> Option<f32> {
    let visible: Vec<&TextFragment> = fragments.iter().filter(|f| !f.is_space).collect();
    let mut intervals: Vec<(f32, f32)> = visible.iter().map(|f| (f.x, f.x + f.width)).collect();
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
    let (left, right): (Vec<_>, Vec<_>) = visible
        .into_iter()
        .partition(|f| f.x + f.width / 2.0 < split_x);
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

fn ordered_lines(
    fragments: &[TextFragment],
    page_rtl: bool,
    assembly: LineAssembly,
) -> Vec<String> {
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
        let mut lines = ordered_lines(&first, page_rtl, assembly);
        lines.extend(ordered_lines(&second, page_rtl, assembly));
        lines
    } else {
        fragments_to_lines(fragments, assembly)
    }
}

/// Order already merged text blocks using the same column split and baseline
/// grouping as positional text extraction. This lets search verify a mapping
/// from the extracted reading-order text to the selectable text layer.
pub(crate) fn reading_order_indices(fragments: &[TextFragment]) -> Vec<usize> {
    fn walk(fragments: &[TextFragment], ids: &[usize], page_rtl: bool, out: &mut Vec<usize>) {
        let local: Vec<TextFragment> = ids.iter().map(|&i| fragments[i].clone()).collect();
        if let Some(split) = column_split(&local) {
            let (left, right): (Vec<_>, Vec<_>) = ids
                .iter()
                .copied()
                .partition(|&i| fragments[i].x + fragments[i].width / 2.0 < split);
            if !left.is_empty() && !right.is_empty() {
                let (first, second) = if page_rtl {
                    (right, left)
                } else {
                    (left, right)
                };
                walk(fragments, &first, page_rtl, out);
                walk(fragments, &second, page_rtl, out);
                return;
            }
        }
        let mut ids = ids.to_vec();
        ids.sort_by(|&a, &b| fragments[b].y.total_cmp(&fragments[a].y));
        let mut rows: Vec<(f32, Vec<usize>)> = Vec::new();
        for i in ids {
            let f = &fragments[i];
            let tol = (f.font_size * 0.4).max(2.0);
            if let Some((_, row)) = rows.iter_mut().find(|(y, _)| (*y - f.y).abs() <= tol) {
                row.push(i);
            } else {
                rows.push((f.y, vec![i]));
            }
        }
        rows.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, mut row) in rows {
            let all: String = row.iter().map(|&i| fragments[i].text.as_str()).collect();
            let rtl = is_rtl_dominant(&all);
            row.sort_by(|&a, &b| {
                let x = fragments[a].x.total_cmp(&fragments[b].x);
                if rtl { x.reverse() } else { x }
            });
            out.extend(row);
        }
    }
    let all: String = fragments.iter().map(|f| f.text.as_str()).collect();
    let mut out = Vec::with_capacity(fragments.len());
    walk(
        fragments,
        &(0..fragments.len()).collect::<Vec<_>>(),
        is_rtl_dominant(&all),
        &mut out,
    );
    out
}

/// Assemble positioned fragments into reading-order text.
pub fn fragments_to_text(fragments: &[TextFragment]) -> String {
    fragments_to_text_in_page(fragments, None, EXTRACT_ASSEMBLY)
}

fn fragments_to_text_in_page(
    fragments: &[TextFragment],
    page_width: Option<f32>,
    assembly: LineAssembly,
) -> String {
    if fragments.is_empty() {
        return String::new();
    }
    let all: String = fragments.iter().map(|f| f.text.as_str()).collect();
    // Fragments far outside the page box mean positions cannot be trusted
    // for column detection; fall back to plain line grouping.
    let positions_sane =
        page_width.is_none_or(|w| fragments.iter().all(|f| f.x >= -50.0 && f.x <= w + 50.0));
    if positions_sane {
        ordered_lines(fragments, is_rtl_dominant(&all), assembly).join("\n")
    } else {
        fragments_to_lines(fragments, assembly).join("\n")
    }
}

/// Reading-order text for one page; empty when nothing could be positioned.
pub fn extract_page_text(doc: &Document, page_id: ObjectId) -> String {
    let (page_width, _) = crate::page::displayed_size(doc, page_id);
    fragments_to_text_in_page(
        &extract_page_fragments(doc, page_id),
        (page_width > 0.0).then_some(page_width),
        EXTRACT_ASSEMBLY,
    )
}

/// The ordinary extractor displays geometric gaps as pipes. Search needs to
/// distinguish those synthetic separators from actual pipe glyphs, including
/// after bidi reordering. Use a neutral marker that occurs in neither the
/// extracted fragments nor the query. Only search consumes it; snippets
/// restore the usual pipe display, and public text extraction is unchanged.
pub(crate) fn extract_page_search_text(
    doc: &Document,
    page_id: ObjectId,
    query: &str,
) -> (String, Option<char>) {
    let (page_width, _) = crate::page::displayed_size(doc, page_id);
    let fragments = extract_page_fragments(doc, page_id);
    let used: HashSet<char> = fragments
        .iter()
        .flat_map(|f| f.text.chars())
        .chain(query.chars())
        .collect();
    let separator = std::iter::once('\u{fffc}')
        .chain((0x1f300..=0x1f5ff).filter_map(char::from_u32))
        .find(|c| unicode_bidi::bidi_class(*c) == BidiClass::ON && !used.contains(c));
    let text = fragments_to_text_in_page(
        &fragments,
        (page_width > 0.0).then_some(page_width),
        LineAssembly {
            gap_separator: separator.unwrap_or('|'),
            dedup_overprint: true,
        },
    );
    (text, separator)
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
            is_space: text.trim().is_empty(),
        }
    }

    #[test]
    fn lines_sort_top_to_bottom() {
        let frags = vec![frag("second", 72.0, 700.0), frag("first", 72.0, 720.0)];
        assert_eq!(fragments_to_text(&frags), "first\nsecond");
    }

    #[test]
    fn drawn_space_glyphs_survive_narrow_word_gaps() {
        // Glyph-by-glyph producers (calibre) draw every glyph, the space included, as its own
        // show operator. "gr a": the drawn space sits at x=21 and its 5pt advance is narrower
        // than the 0.4em (4.8pt) geometric gap threshold, yet the space must be kept.
        let frags = vec![
            frag("g", 10.0, 700.0),
            frag("r", 16.0, 700.0),
            frag(" ", 21.0, 700.0),
            frag("a", 24.0, 700.0),
        ];
        assert_eq!(fragments_to_text(&frags), "gr a");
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

    #[test]
    fn single_glyph_rtl_presentation_forms_do_not_double_flip() {
        // Visual order left-to-right for "کتاب": ب(FE8F) ا(FE8E) ت(FE98) ک(FEDB)
        let frags = vec![
            frag("\u{fedb}", 218.0, 720.0),
            frag("\u{fe98}", 212.0, 720.0),
            frag("\u{fe8e}", 206.0, 720.0),
            frag("\u{fe8f}", 200.0, 720.0),
        ];
        assert_eq!(fragments_to_text(&frags), "كتاب");
    }

    #[test]
    fn single_glyph_persian_with_explicit_spaces_and_digits() {
        // Logical: "سلام دنیا ۱۴۰۵"
        // Visual left-to-right: ۱ ۴ ۰ ۵ [space] ا ی ن د [space] م ل ا س
        let mut x = 100.0;
        let mut frags = Vec::new();
        for ch in [
            "۱", "۴", "۰", "۵", " ", "ا", "ی", "ن", "د", " ", "م", "ا", "ل", "س",
        ] {
            frags.push(frag(ch, x, 720.0));
            x += 6.0;
        }
        assert_eq!(fragments_to_text(&frags), "سلام دنیا ۱۴۰۵");
    }

    #[test]
    fn mixed_rtl_line_keeps_spaces_and_lam_alef_ligatures() {
        // Simulated invoice total line: "المبلغ المستحق | $4,700.00"
        let mut x = 500.0;
        let mut frags = Vec::new();
        for ch in [
            "ا", "ل", "م", "ب", "ل", "غ", " ", "ا", "ل", "م", "س", "ت", "ح", "ق",
        ] {
            frags.push(frag(ch, x, 720.0));
            x -= 6.0;
        }
        frags.push(frag("$4,700.00", 80.0, 720.0));
        assert_eq!(fragments_to_text(&frags), "المبلغ المستحق | $4,700.00");

        // Simulated line containing a 2-codepoint Lam-Alef ligature ("لإ") and a multi-char LTR cell.
        let mut x = 500.0;
        let mut frags = Vec::new();
        for ch in ["ت", "ا", "ر", "ي", "خ", " ", "ا", "لإ", "ص", "د", "ا", "ر"] {
            frags.push(frag(ch, x, 720.0));
            x -= 6.0;
        }
        frags.push(frag("INV-2026-001", 80.0, 720.0));
        assert_eq!(fragments_to_text(&frags), "تاريخ الإصدار | INV-2026-001");
    }

    #[test]
    fn parses_type0_cid_font_widths_both_forms() {
        use lopdf::dictionary;
        let mut doc = Document::with_version("1.5");
        let w_arr = Object::Array(vec![
            1i64.into(),
            Object::Array(vec![500i64.into(), 1000i64.into()]),
            10i64.into(),
            12i64.into(),
            750i64.into(),
        ]);
        let cid_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "CIDFontType2",
            "DW" => 600i64,
            "W" => w_arr,
        });
        let type0 = dictionary! {
            "Type" => "Font",
            "Subtype" => "Type0",
            "DescendantFonts" => vec![Object::Reference(cid_id)],
        };
        let cw = parse_cid_font_widths(&doc, &type0).expect("should parse Type0 widths");
        assert!((cw.width_em(1) - 0.5).abs() < 1e-6);
        assert!((cw.width_em(2) - 1.0).abs() < 1e-6);
        assert!((cw.width_em(10) - 0.75).abs() < 1e-6);
        assert!((cw.width_em(12) - 0.75).abs() < 1e-6);
        assert!((cw.width_em(99) - 0.6).abs() < 1e-6);
    }
}
