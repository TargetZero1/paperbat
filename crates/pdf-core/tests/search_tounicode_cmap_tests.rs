//! Search and text extraction on PDFs whose ToUnicode CMap is slightly malformed: calibre
//! writes `/CMapName Name def` without the leading slash on the name. lopdf rejects such a
//! CMap and falls back to StandardEncoding, which turned every glyph of a Type0 Identity-H
//! font into its raw glyph code ("JUDPPDU" for "grammar") and made search find nothing.
//! Paperbat's tolerant CMap reader must decode these fonts, and drawn space glyphs whose
//! advance is narrower than the geometric gap threshold must survive.

use lopdf::{Document, Object, Stream, dictionary};
use pdf_core::{extract_text, inspect_page_elements, search_text};
use std::path::{Path, PathBuf};

fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("paperbat_searchcmap_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Glyph codes of "grammar is fun." in a calibre-style ToUnicode CMap.
const GLYPHS: &[(u16, &str)] = &[
    (0x0001, "g"),
    (0x0002, "r"),
    (0x0003, "a"),
    (0x0004, "m"),
    (0x0005, " "),
    (0x0006, "i"),
    (0x0007, "s"),
    (0x0008, "f"),
    (0x0009, "u"),
    (0x000a, "n"),
    (0x000b, "."),
];

fn glyph_code(ch: char) -> u16 {
    GLYPHS
        .iter()
        .find(|(_, text)| *text == ch.to_string())
        .map(|(code, _)| *code)
        .unwrap_or_else(|| panic!("no glyph for {ch:?}"))
}

/// A calibre-style ToUnicode CMap: the CMapName value has no leading slash.
fn calibre_style_tounicode() -> Vec<u8> {
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin\n\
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
endcodespacerange\n",
    );
    cmap.push_str(&format!("{} beginbfchar\n", GLYPHS.len()));
    for (code, text) in GLYPHS {
        let unit = text.encode_utf16().next().unwrap();
        cmap.push_str(&format!("<{code:04x}> <{unit:04x}>\n"));
    }
    cmap.push_str(
        "endbfchar\n\
endcmap\n\
CMapName currentdict /CMap defineresource pop\n\
end\n\
end\n",
    );
    cmap.into_bytes()
}

/// One-page PDF drawing `text` glyph by glyph (as calibre does): every glyph, spaces
/// included, is its own `Tj` followed by an explicit `Td` advance.
fn calibre_style_pdf(path: &Path, text: &str) {
    let mut doc = Document::with_version("1.4");

    let tounicode = doc.add_object(Stream::new(dictionary! {}, calibre_style_tounicode()));
    let descriptor = doc.add_object(dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => "AAAAAA+TimesNewRomanPSMT",
        "Flags" => 32,
        "FontBBox" => vec![0.into(), (-200).into(), 1000.into(), 800.into()],
        "ItalicAngle" => 0,
        "Ascent" => 800,
        "Descent" => (-200),
        "CapHeight" => 700,
        "StemV" => 80,
    });
    let descendant = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "CIDFontType2",
        "BaseFont" => "AAAAAA+TimesNewRomanPSMT",
        "CIDSystemInfo" => dictionary! {
            "Registry" => Object::string_literal("Adobe"),
            "Ordering" => Object::string_literal("Identity"),
            "Supplement" => 0,
        },
        "FontDescriptor" => descriptor,
        "DW" => 500,
    });
    let font = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type0",
        "BaseFont" => "AAAAAA+TimesNewRomanPSMT",
        "Encoding" => "Identity-H",
        "DescendantFonts" => vec![Object::Reference(descendant)],
        "ToUnicode" => Object::Reference(tounicode),
    });

    let mut content = String::from("BT\n/F1 12 Tf\n72 700 Td\n");
    for ch in text.chars() {
        // Td is relative to the previous line-matrix position, exactly like calibre's output.
        content.push_str(&format!("<{:04x}> Tj 6.0 0 Td\n", glyph_code(ch)));
    }
    content.push_str("ET");

    let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let pages = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages,
        "Contents" => content_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
    });
    doc.objects.insert(
        pages,
        dictionary! {
            "Type" => "Pages",
            "Count" => 1,
            "Kids" => vec![page.into()],
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

#[test]
fn search_and_extract_read_calibre_style_tounicode_cmaps() {
    let dir = temp_dir("calibre");
    let pdf = dir.join("calibre.pdf");
    calibre_style_pdf(&pdf, "grammar is fun.");

    // Text extraction keeps the words apart.
    let text = extract_text(&pdf, Some(&[1])).unwrap();
    assert_eq!(text.trim(), "grammar is fun.");

    // A single word, a phrase across drawn spaces, and a case-insensitive query all match.
    let hits = search_text(&pdf, "grammar").unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].page_number, 1);
    assert_eq!(hits[0].match_count, 1);
    assert_eq!(hits[0].matches[0].matched, "grammar");
    assert!(
        hits[0].snippet.contains("grammar is fun"),
        "{}",
        hits[0].snippet
    );
    assert!(
        !hits[0].matches[0].highlights.is_empty(),
        "search hit must map onto the editable text layer for on-page highlighting"
    );

    let phrase = search_text(&pdf, "is fun").unwrap();
    assert_eq!(phrase.len(), 1, "{phrase:?}");
    assert_eq!(phrase[0].matches[0].matched, "is fun");

    let upper = search_text(&pdf, "GRAMMAR").unwrap();
    assert_eq!(upper.len(), 1);
    assert_eq!(upper[0].matches.len(), 1);

    // The editable text layer (selection, copy, in-place edit boxes) reads the same words.
    let content = inspect_page_elements(&pdf, 1).unwrap();
    let block_text: Vec<String> = content.text_blocks.iter().map(|b| b.text.clone()).collect();
    let joined = block_text.join(" ");
    assert!(joined.contains("grammar is fun"), "{joined:?}");

    let _ = std::fs::remove_dir_all(&dir);
}
