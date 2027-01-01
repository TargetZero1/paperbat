//! Tolerant font text decoding.
//!
//! Paperbat decodes PDF text through lopdf's font encodings. lopdf's ToUnicode CMap parser is
//! strict about CMap syntax, and some producers (calibre, for one) write the CMap name without
//! the leading slash: `/CMapName TimesNewRomanPSMT-cmap def` instead of `/CMapName /... def`.
//! lopdf then rejects the whole CMap and silently falls back to StandardEncoding, so text in a
//! Type0 Identity-H font decodes to its raw glyph codes (`JUDPPDU` for `grammar`): search finds
//! nothing, copy and selection yield gibberish and the editable text layer is unreadable.
//!
//! This module parses such ToUnicode CMaps with a tolerant scanner and decodes two-byte
//! Identity-H/V codes through them, so those files behave like any other PDF.

use self::Token::{Close, Hex, Open, Word};
use lopdf::{Dictionary, Document, Object};
use std::collections::HashMap;

/// Largest number of code-to-Unicode entries accepted from one ToUnicode CMap. A two-byte
/// Identity code space has 65 536 codes, so this bounds memory for hostile CMaps.
const MAX_CMAP_ENTRIES: usize = 1 << 16;
/// Longest destination string (in UTF-16 code units) kept per code.
const MAX_TARGET_UNITS: usize = 8;
/// Longest byte sequence kept for one hex string token (enough for 8 UTF-16 code units).
const MAX_HEX_BYTES: usize = 16;

/// Tolerant ToUnicode CMap for a composite Identity-H/V font: two-byte codes to UTF-16 code
/// units, plus the reverse lookup used when re-encoding text with the same font.
#[derive(Debug, Default)]
pub(crate) struct ToUnicodeMap {
    codes: HashMap<u16, Vec<u16>>,
    /// Reverse lookup: the first (lowest) code that maps to a UTF-16 sequence.
    reverse: HashMap<Vec<u16>, u16>,
}

impl ToUnicodeMap {
    pub(crate) fn is_empty(&self) -> bool {
        self.codes.is_empty()
    }

    /// Read every `bfchar` and `bfrange` section of a ToUnicode CMap stream. Anything outside
    /// those sections (prolog, `/CMapName`, codespace ranges) is ignored, and malformed entries
    /// are skipped instead of failing the whole map.
    pub(crate) fn parse(content: &[u8]) -> Self {
        let tokens = tokenize(content);
        let mut map = Self::default();
        let mut i = 0;
        while i < tokens.len() {
            match &tokens[i] {
                Word(b"beginbfchar") => i = map.parse_bfchar(&tokens, i + 1),
                Word(b"beginbfrange") => i = map.parse_bfrange(&tokens, i + 1),
                _ => i += 1,
            }
            if map.codes.len() >= MAX_CMAP_ENTRIES {
                break;
            }
        }
        map
    }

    fn parse_bfchar(&mut self, tokens: &[Token<'_>], mut i: usize) -> usize {
        while let Some(token) = tokens.get(i) {
            if self.codes.len() >= MAX_CMAP_ENTRIES {
                return i;
            }
            match token {
                Word(w) if w.eq_ignore_ascii_case(b"endbfchar") => return i + 1,
                Word(w) if is_section_start(w) => return i,
                Hex(_) => {
                    if let Some(Hex(dst)) = tokens.get(i + 1) {
                        if let Some(code) = hex_code(token) {
                            self.insert_units(code, target_units(dst));
                        }
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                _ => i += 1,
            }
        }
        i
    }

    fn parse_bfrange(&mut self, tokens: &[Token<'_>], mut i: usize) -> usize {
        while let Some(token) = tokens.get(i) {
            if self.codes.len() >= MAX_CMAP_ENTRIES {
                return i;
            }
            match token {
                Word(w) if w.eq_ignore_ascii_case(b"endbfrange") => return i + 1,
                Word(w) if is_section_start(w) => return i,
                Hex(lo_bytes) => {
                    let Some(Hex(hi_bytes)) = tokens.get(i + 1) else {
                        i += 1;
                        continue;
                    };
                    let (Some(lo), Some(hi)) = (bytes_code(lo_bytes), bytes_code(hi_bytes)) else {
                        i += 2;
                        continue;
                    };
                    match tokens.get(i + 2) {
                        Some(Hex(dst)) => {
                            self.insert_range(lo, hi, dst);
                            i += 3;
                        }
                        Some(Open) => {
                            let mut code = lo;
                            let mut k = i + 3;
                            while let Some(t) = tokens.get(k) {
                                match t {
                                    Hex(dst) => {
                                        if code <= hi {
                                            self.insert_units(code, target_units(dst));
                                        }
                                        code = code.saturating_add(1);
                                        k += 1;
                                    }
                                    Close => {
                                        k += 1;
                                        break;
                                    }
                                    _ => break,
                                }
                            }
                            i = k;
                        }
                        _ => i += 2,
                    }
                }
                _ => i += 1,
            }
        }
        i
    }

    /// A `bfrange` with a single destination: codes run consecutively, incrementing the last
    /// UTF-16 code unit of the destination.
    fn insert_range(&mut self, lo: u16, hi: u16, dst: &[u8]) {
        let units = target_units(dst);
        if hi < lo || units.is_empty() {
            return;
        }
        let mut code = lo;
        loop {
            if self.codes.len() >= MAX_CMAP_ENTRIES {
                break;
            }
            let offset = code - lo;
            let mut mapped = units.clone();
            if let Some(last) = mapped.last_mut() {
                *last = last.wrapping_add(offset);
            }
            self.insert_units(code, mapped);
            if code == hi {
                break;
            }
            code += 1;
        }
    }

    fn insert_units(&mut self, code: u16, mut units: Vec<u16>) {
        if units.is_empty() || units.len() > MAX_TARGET_UNITS {
            return;
        }
        if !self.codes.contains_key(&code) && self.codes.len() >= MAX_CMAP_ENTRIES {
            return;
        }
        self.reverse.entry(units.clone()).or_insert(code);
        units.shrink_to_fit();
        self.codes.insert(code, units);
    }

    /// Append the Unicode text of one two-byte Identity string; codes the CMap does not cover
    /// become U+FFFD, as lopdf's own Unicode decoding does.
    pub(crate) fn decode_into(&self, bytes: &[u8], out: &mut String) {
        for chunk in bytes.chunks(2) {
            match chunk {
                [hi, lo] => match self.codes.get(&u16::from_be_bytes([*hi, *lo])) {
                    Some(units) => out.extend(
                        char::decode_utf16(units.iter().copied())
                            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)),
                    ),
                    None => out.push(char::REPLACEMENT_CHARACTER),
                },
                _ => out.push(char::REPLACEMENT_CHARACTER),
            }
        }
    }

    /// Encode Unicode text into two-byte Identity codes, skipping characters the CMap has no
    /// code for (callers verify the result by decoding it again).
    pub(crate) fn encode_into(&self, text: &str, out: &mut Vec<u8>) {
        for ch in text.chars() {
            let mut buf = [0u16; 2];
            let units = ch.encode_utf16(&mut buf);
            if let Some(&code) = self.reverse.get(&units[..]) {
                out.extend_from_slice(&code.to_be_bytes());
            }
        }
    }
}

fn is_section_start(word: &[u8]) -> bool {
    word.eq_ignore_ascii_case(b"beginbfchar") || word.eq_ignore_ascii_case(b"beginbfrange")
}

/// Source code of a two-byte hex string token; other lengths are not Identity codes.
fn hex_code(token: &Token<'_>) -> Option<u16> {
    match token {
        Hex(bytes) => bytes_code(bytes),
        _ => None,
    }
}

fn bytes_code(bytes: &[u8]) -> Option<u16> {
    match bytes {
        [hi, lo] => Some(u16::from_be_bytes([*hi, *lo])),
        _ => None,
    }
}

/// UTF-16 code units of a destination hex string (big-endian, padded to whole units).
fn target_units(bytes: &[u8]) -> Vec<u16> {
    let mut units: Vec<u16> = bytes
        .chunks(2)
        .map(|c| match c {
            [hi, lo] => u16::from_be_bytes([*hi, *lo]),
            [hi] => u16::from(*hi) << 8,
            _ => 0,
        })
        .collect();
    units.truncate(MAX_TARGET_UNITS);
    units
}

enum Token<'a> {
    Hex(Vec<u8>),
    Open,
    Close,
    Word(&'a [u8]),
}

/// Split a CMap stream into the few tokens the mapping sections use: hex strings, `[`/`]` and
/// keywords. Names, literal strings and comments are skipped so their contents cannot be
/// mistaken for keywords.
fn tokenize(content: &[u8]) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < content.len() {
        match content[i] {
            b'<' if content.get(i + 1) == Some(&b'<') => i += 2,
            b'>' if content.get(i + 1) == Some(&b'>') => i += 2,
            b'<' => {
                let mut nibbles: Vec<u8> = Vec::new();
                i += 1;
                while i < content.len() && content[i] != b'>' {
                    if let Some(v) = hex_value(content[i])
                        && nibbles.len() < MAX_HEX_BYTES * 2
                    {
                        nibbles.push(v);
                    }
                    i += 1;
                }
                let bytes = nibbles
                    .chunks(2)
                    .map(|pair| (pair[0] << 4) | pair.get(1).copied().unwrap_or(0))
                    .collect();
                tokens.push(Hex(bytes));
                i += 1;
            }
            b'[' => {
                tokens.push(Open);
                i += 1;
            }
            b']' => {
                tokens.push(Close);
                i += 1;
            }
            b'(' => {
                // Literal string: skip to the matching close parenthesis.
                let mut depth = 0usize;
                while i < content.len() {
                    match content[i] {
                        b'\\' => i += 1,
                        b'(' => depth += 1,
                        b')' => {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                i += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
            }
            b'%' => {
                while i < content.len() && !matches!(content[i], b'\n' | b'\r') {
                    i += 1;
                }
            }
            b'/' => {
                // Name object: skip the name.
                i += 1;
                while i < content.len() && !is_whitespace(content[i]) && !is_delimiter(content[i]) {
                    i += 1;
                }
            }
            c if is_whitespace(c) || is_delimiter(c) => i += 1,
            _ => {
                let start = i;
                while i < content.len() && !is_whitespace(content[i]) && !is_delimiter(content[i]) {
                    i += 1;
                }
                tokens.push(Word(&content[start..i]));
            }
        }
    }
    tokens
}

fn hex_value(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn is_whitespace(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c | 0x00)
}

fn is_delimiter(c: u8) -> bool {
    matches!(
        c,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

/// How one PDF font's text strings decode to Unicode: lopdf's resolved encoding, or Paperbat's
/// tolerant ToUnicode CMap for a composite Identity font lopdf could not parse.
pub(crate) enum TextEncoding<'a> {
    Lopdf(lopdf::Encoding<'a>),
    ToUnicode(ToUnicodeMap),
}

impl TextEncoding<'_> {
    /// Append the Unicode text of one PDF text string. Mirrors `lopdf::Encoding::write_to_string`.
    pub(crate) fn write_to_string(&self, bytes: &[u8], out: &mut String) -> Result<(), ()> {
        match self {
            Self::Lopdf(enc) => enc.write_to_string(bytes, out).map_err(|_| ()),
            Self::ToUnicode(map) => {
                map.decode_into(bytes, out);
                Ok(())
            }
        }
    }

    /// Decode one PDF text string to Unicode. Mirrors `lopdf::Document::decode_text`.
    pub(crate) fn decode_to_string(&self, bytes: &[u8]) -> Result<String, ()> {
        match self {
            Self::Lopdf(enc) => enc.bytes_to_string(bytes).map_err(|_| ()),
            Self::ToUnicode(map) => {
                let mut out = String::new();
                map.decode_into(bytes, &mut out);
                Ok(out)
            }
        }
    }

    /// Encode Unicode text back into the font's character codes (best effort; callers verify
    /// the result by decoding it again).
    pub(crate) fn write_to_bytes(&self, text: &str, out: &mut Vec<u8>) {
        match self {
            Self::Lopdf(enc) => enc.write_to_bytes(text, out),
            Self::ToUnicode(map) => map.encode_into(text, out),
        }
    }

    /// Whether decoding goes through a Unicode CMap (used to write hex strings when re-encoding).
    pub(crate) fn is_unicode_map(&self) -> bool {
        matches!(
            self,
            Self::Lopdf(lopdf::Encoding::UnicodeMapEncoding(_)) | Self::ToUnicode(_)
        )
    }
}

/// Resolve how text drawn with `font_dict` decodes to Unicode. lopdf's encoding wins whenever it
/// resolved a ToUnicode CMap; when lopdf rejected the CMap (or the font has no usable encoding)
/// and the font is a Type0 `Identity-H`/`Identity-V` composite font, Paperbat's tolerant CMap
/// parse takes over instead of lopdf's StandardEncoding fallback.
pub(crate) fn font_text_encoding<'a>(
    doc: &'a Document,
    font_dict: &'a Dictionary,
) -> Option<TextEncoding<'a>> {
    let encoding = font_dict.get_font_encoding(doc).ok();
    if matches!(encoding, Some(lopdf::Encoding::UnicodeMapEncoding(_))) {
        return encoding.map(TextEncoding::Lopdf);
    }
    if is_identity_type0(font_dict)
        && let Some(map) = tolerant_tounicode_map(doc, font_dict)
    {
        return Some(TextEncoding::ToUnicode(map));
    }
    encoding.map(TextEncoding::Lopdf)
}

fn is_identity_type0(font_dict: &Dictionary) -> bool {
    font_dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type0".as_slice())
        && matches!(
            font_dict.get(b"Encoding").and_then(Object::as_name),
            Ok(b"Identity-H" | b"Identity-V")
        )
}

fn tolerant_tounicode_map(doc: &Document, font_dict: &Dictionary) -> Option<ToUnicodeMap> {
    let object = match font_dict.get(b"ToUnicode").ok()? {
        Object::Reference(id) => doc.get_object(*id).ok()?,
        other => other,
    };
    let content = object.as_stream().ok()?.get_plain_content().ok()?;
    let map = ToUnicodeMap::parse(&content);
    (!map.is_empty()).then_some(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    // Same shape as the calibre 3.x CMaps that lopdf refuses: the CMapName value has no slash.
    const CALIBRE_STYLE: &str = "/CIDInit /ProcSet findresource begin\n\
12 dict begin\n\
begincmap\n\
/CMapName TimesNewRomanPSMT-cmap def\n\
/CMapType 2 def\n\
/CIDSystemInfo <<\n\
/Registry (Adobe)\n\
/Ordering (UCS)\n\
/Supplement 0\n\
>> def\n\
1 begincodespacerange\n\
<0000> <FFFF>\n\
endcodespacerange\n\
4 beginbfchar\n\
<004a> <0067>\n\
<0055> <0072>\n\
<0044> <0061>\n\
<0050> <006d>\n\
endbfchar\n\
endcmap\n\
CMapName currentdict /CMap defineresource pop\n\
end\n\
end\n";

    fn decode_str(map: &ToUnicodeMap, bytes: &[u8]) -> String {
        let mut out = String::new();
        map.decode_into(bytes, &mut out);
        out
    }

    #[test]
    fn bfchar_section_decodes_calibre_glyph_codes() {
        let map = ToUnicodeMap::parse(CALIBRE_STYLE.as_bytes());
        // Glyph codes of "grammar" in the calibre ToUnicode CMap.
        let codes = [0x004au16, 0x0055, 0x0044, 0x0050, 0x0050, 0x0044, 0x0055];
        let bytes: Vec<u8> = codes.iter().flat_map(|c| c.to_be_bytes()).collect();
        assert_eq!(decode_str(&map, &bytes), "grammar");
    }

    #[test]
    fn lopdf_rejects_the_calibre_style_cmap_but_paperbat_accepts_it() {
        let mut doc = Document::with_version("1.4");
        let stream_id = doc.add_object(lopdf::Stream::new(
            dictionary! {},
            CALIBRE_STYLE.as_bytes().to_vec(),
        ));
        let font = dictionary! {
            "Type" => "Font",
            "Subtype" => "Type0",
            "Encoding" => "Identity-H",
            "ToUnicode" => Object::Reference(stream_id),
        };
        // The premise of this module: lopdf falls back instead of reading the CMap.
        assert!(!matches!(
            font.get_font_encoding(&doc),
            Ok(lopdf::Encoding::UnicodeMapEncoding(_))
        ));
        let encoding = font_text_encoding(&doc, &font).expect("tolerant encoding");
        let bytes = [0x00u8, 0x4a, 0x00, 0x55, 0x00, 0x44, 0x00, 0x50];
        assert_eq!(encoding.decode_to_string(&bytes), Ok("gram".to_string()));
    }

    #[test]
    fn bfrange_single_and_array_destinations() {
        let cmap = "/CIDInit /ProcSet findresource begin\n\
12 dict begin\n\
begincmap\n\
/CMapName Test def\n\
2 beginbfrange\n\
<0010> <0012> <0041>\n\
<0020> <0021> [<00660069> <0066006c>]\n\
endbfrange\n\
endcmap\n\
CMapName currentdict /CMap defineresource pop\n\
end\n\
end\n";
        let map = ToUnicodeMap::parse(cmap.as_bytes());
        // 0x0010 -> A, 0x0011 -> B, 0x0012 -> C; 0x0020 -> "fi", 0x0021 -> "fl".
        let bytes = [0x00u8, 0x10, 0x00, 0x11, 0x00, 0x12, 0x00, 0x20, 0x00, 0x21];
        assert_eq!(decode_str(&map, &bytes), "ABCfifl");
    }

    #[test]
    fn unmapped_codes_become_replacement_characters() {
        let map = ToUnicodeMap::parse(CALIBRE_STYLE.as_bytes());
        assert_eq!(decode_str(&map, &[0x00, 0x01, 0x00, 0x4a]), "\u{fffd}g");
    }

    #[test]
    fn encode_round_trips_through_the_same_map() {
        let map = ToUnicodeMap::parse(CALIBRE_STYLE.as_bytes());
        let mut bytes = Vec::new();
        map.encode_into("gram", &mut bytes);
        assert_eq!(bytes, [0x00, 0x4a, 0x00, 0x55, 0x00, 0x44, 0x00, 0x50]);
        // Characters the subset font has no glyph for are skipped.
        let mut partial = Vec::new();
        map.encode_into("gram!", &mut partial);
        assert_eq!(partial, bytes);
    }

    #[test]
    fn hostile_range_sizes_stay_bounded() {
        let cmap = "/CIDInit /ProcSet findresource begin\n\
12 dict begin\n\
begincmap\n\
/CMapName /Big def\n\
1 beginbfrange\n\
<0000> <FFFF> <0020>\n\
endbfrange\n\
endcmap\n\
CMapName currentdict /CMap defineresource pop\n\
end\n\
end\n";
        let map = ToUnicodeMap::parse(cmap.as_bytes());
        assert_eq!(map.codes.len(), MAX_CMAP_ENTRIES);
    }
}
