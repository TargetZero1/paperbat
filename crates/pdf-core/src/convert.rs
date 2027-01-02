use crate::page::winansi;
use crate::{PdfError, Result};
use image::{ColorType, codecs::jpeg::JpegEncoder};
use lopdf::{
    Document, Object, Stream,
    content::{Content, Operation},
    dictionary,
};
use std::path::{Path, PathBuf};

const MAX_TIFF_FRAMES: usize = 500;
const MAX_TIFF_FILE_BYTES: u64 = 256 * 1024 * 1024;

fn read_tiff_u16(bytes: &[u8], off: usize, little_endian: bool) -> Option<u16> {
    let slice: [u8; 2] = bytes.get(off..off + 2)?.try_into().ok()?;
    Some(if little_endian {
        u16::from_le_bytes(slice)
    } else {
        u16::from_be_bytes(slice)
    })
}

fn read_tiff_u32(bytes: &[u8], off: usize, little_endian: bool) -> Option<u32> {
    let slice: [u8; 4] = bytes.get(off..off + 4)?.try_into().ok()?;
    Some(if little_endian {
        u32::from_le_bytes(slice)
    } else {
        u32::from_be_bytes(slice)
    })
}

fn write_tiff_u32(bytes: &mut [u8], off: usize, val: u32, little_endian: bool) {
    let encoded = if little_endian {
        val.to_le_bytes()
    } else {
        val.to_be_bytes()
    };
    if let Some(dst) = bytes.get_mut(off..off + 4) {
        dst.copy_from_slice(&encoded);
    }
}

/// Walk a classic TIFF IFD chain, returning `(ifd_offset, next_ifd_field_offset)` for each frame.
/// Returns `None` for non-classic-TIFF headers (including BigTIFF) or malformed offsets.
fn collect_tiff_ifds(bytes: &[u8]) -> Option<(bool, Vec<(u32, usize)>)> {
    let header = bytes.get(..8)?;
    let little_endian = match &header[..4] {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let mut cur = read_tiff_u32(bytes, 4, little_endian)?;
    let mut visited = std::collections::HashSet::new();
    let mut frames = Vec::new();
    while cur != 0 && frames.len() < MAX_TIFF_FRAMES {
        if !visited.insert(cur) {
            break;
        }
        let off = cur as usize;
        let entry_count = read_tiff_u16(bytes, off, little_endian)? as usize;
        let next_pos = off
            .checked_add(2)?
            .checked_add(entry_count.checked_mul(12)?)?;
        let next = read_tiff_u32(bytes, next_pos, little_endian)?;
        frames.push((cur, next_pos));
        cur = next;
    }
    (!frames.is_empty()).then_some((little_endian, frames))
}

fn decode_image_frames(img_path: &Path) -> Result<Vec<image::DynamicImage>> {
    let mut head = [0u8; 4];
    let is_classic_tiff = std::fs::File::open(img_path).ok().is_some_and(|mut f| {
        use std::io::Read;
        f.read_exact(&mut head).is_ok() && matches!(&head, b"II*\0" | b"MM\0*")
    });

    if is_classic_tiff {
        let len = std::fs::metadata(img_path)?.len();
        if len <= MAX_TIFF_FILE_BYTES {
            let mut bytes = std::fs::read(img_path)?;
            if let Some((little_endian, frames)) = collect_tiff_ifds(&bytes)
                && frames.len() > 1
            {
                // Detach each IFD from the chain so decoding one frame stays isolated.
                for &(_, next_pos) in &frames {
                    write_tiff_u32(&mut bytes, next_pos, 0, little_endian);
                }
                let mut decoded = Vec::with_capacity(frames.len());
                for (ifd_off, _) in frames {
                    write_tiff_u32(&mut bytes, 4, ifd_off, little_endian);
                    let img = image::ImageReader::with_format(
                        std::io::Cursor::new(&bytes),
                        image::ImageFormat::Tiff,
                    )
                    .decode()?;
                    decoded.push(img);
                }
                return Ok(decoded);
            }
        }
    }

    let dyn_img = image::ImageReader::open(img_path)?
        .with_guessed_format()?
        .decode()?;
    Ok(vec![dyn_img])
}

/// Convert one or more images (PNG, JPEG, WebP, BMP, single- or multi-page TIFF) into a multi-page PDF.
pub fn images_to_pdf(images: &[PathBuf], output: &Path) -> Result<u32> {
    if images.is_empty() {
        return Err(PdfError::InvalidInput(
            "Provide at least one image to convert".into(),
        ));
    }

    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mut kids = Vec::with_capacity(images.len());

    for img_path in images {
        for dyn_img in decode_image_frames(img_path)? {
            let rgb = dyn_img.to_rgb8();
            let (w_px, h_px) = (rgb.width(), rgb.height());

            // Encode cleanly as high-quality JPEG inside the PDF
            let mut jpeg_bytes = Vec::new();
            let mut enc = JpegEncoder::new_with_quality(&mut jpeg_bytes, 88);
            enc.encode(&rgb, w_px, h_px, ColorType::Rgb8.into())?;

            // Fit proportionally onto an A4-ish 595pt width canvas while preserving aspect ratio
            let page_w = 595.0f32;
            let page_h = (page_w * (h_px as f32 / w_px.max(1) as f32)).clamp(100.0, 2400.0);

            let img_dict = dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => w_px as i64,
                "Height" => h_px as i64,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8,
                "Filter" => "DCTDecode",
            };
            let img_id = doc.add_object(Stream::new(img_dict, jpeg_bytes));
            let img_name = format!("Im{}", img_id.0);

            let content = Content {
                operations: vec![
                    Operation::new("q", vec![]),
                    Operation::new(
                        "cm",
                        vec![
                            page_w.into(),
                            0.into(),
                            0.into(),
                            page_h.into(),
                            0.into(),
                            0.into(),
                        ],
                    ),
                    Operation::new("Do", vec![Object::Name(img_name.clone().into_bytes())]),
                    Operation::new("Q", vec![]),
                ],
            };
            let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode()?));

            let resources = dictionary! {
                "XObject" => dictionary! {
                    img_name => img_id,
                },
            };
            let page_id = doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), page_w.into(), page_h.into()],
                "Resources" => resources,
                "Contents" => content_id,
            });
            kids.push(Object::Reference(page_id));
        }
    }

    let count = kids.len() as u32;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Count" => count as i64,
            "Kids" => kids,
        }),
    );

    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.compress();

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(count)
}

/// Generate a valid multi-page test/demo PDF purely in Rust (zero external fixtures needed).
pub fn create_sample_pdf(output: &Path, num_pages: u32) -> Result<()> {
    let count = num_pages.max(1);
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
    });
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! {
            "F1" => font_id,
        },
    });

    let mut kids = Vec::with_capacity(count as usize);
    for page_idx in 1..=count {
        let content = Content {
            operations: vec![
                // Accent header bar
                Operation::new("rg", vec![0.12.into(), 0.32.into(), 0.78.into()]),
                Operation::new("re", vec![48.into(), 740.into(), 499.into(), 54.into()]),
                Operation::new("f", vec![]),
                // White title text
                Operation::new("BT", vec![]),
                Operation::new("rg", vec![1.0.into(), 1.0.into(), 1.0.into()]),
                Operation::new("Tf", vec!["F1".into(), 20.into()]),
                Operation::new("Td", vec![64.into(), 760.into()]),
                Operation::new(
                    "Tj",
                    vec![winansi(format!(
                        "Paperbat Sample - Page {page_idx} of {count}"
                    ))],
                ),
                Operation::new("ET", vec![]),
                // Body text
                Operation::new("BT", vec![]),
                Operation::new("rg", vec![0.15.into(), 0.15.into(), 0.18.into()]),
                Operation::new("Tf", vec!["F1".into(), 13.into()]),
                Operation::new("Td", vec![64.into(), 690.into()]),
                Operation::new(
                    "Tj",
                    vec![winansi(
                        "100% Pure-Rust Offline PDF Engine (hayro + lopdf).",
                    )],
                ),
                Operation::new("ET", vec![]),
            ],
        };
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode()?));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => resources_id,
            "Contents" => content_id,
        });
        kids.push(Object::Reference(page_id));
    }

    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Count" => count as i64,
            "Kids" => kids,
        }),
    );

    let info_id = doc.add_object(dictionary! {
        "Title" => Object::string_literal("Paperbat Sample Document"),
        "Author" => Object::string_literal("Paperbat"),
        "Creator" => Object::string_literal("paperbat"),
    });
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.trailer.set("Info", info_id);

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Word (.docx) -> PDF
//
// Pure-Rust reader for the parts of OOXML a typical document uses:
// paragraphs (heading levels, alignment, RTL direction, run bold/italic/
// size/colour), bullet and numbered lists (numbering.xml), simple tables
// with borders and cell shading, and embedded images (word/media via
// document.xml.rels). Everything is read in memory with size caps; no
// external library and no disk extraction. Non-WinAnsi text (Arabic,
// Persian, Kurdish, ...) is shaped and embedded through the existing
// system-font Type0 Identity-H path in fonts.rs.
// ---------------------------------------------------------------------------

const MAX_DOCX_XML_BYTES: u64 = 16 * 1024 * 1024;
const MAX_DOCX_MEDIA_BYTES: u64 = 32 * 1024 * 1024;
const MAX_DOCX_TOTAL_MEDIA_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DOCX_BLOCKS: usize = 20_000;

fn unescape_xml_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some(semi_rel) = input[i..].find(';')
            && semi_rel <= 12
        {
            let entity = &input[i + 1..i + semi_rel];
            match entity {
                "amp" => {
                    out.push('&');
                    i += semi_rel + 1;
                    continue;
                }
                "lt" => {
                    out.push('<');
                    i += semi_rel + 1;
                    continue;
                }
                "gt" => {
                    out.push('>');
                    i += semi_rel + 1;
                    continue;
                }
                "quot" => {
                    out.push('"');
                    i += semi_rel + 1;
                    continue;
                }
                "apos" => {
                    out.push('\'');
                    i += semi_rel + 1;
                    continue;
                }
                num if num.starts_with('#') => {
                    let parsed = if let Some(hex) =
                        num.strip_prefix("#x").or_else(|| num.strip_prefix("#X"))
                    {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        num[1..].parse::<u32>().ok()
                    };
                    if let Some(ch) = parsed.and_then(char::from_u32) {
                        out.push(ch);
                        i += semi_rel + 1;
                        continue;
                    }
                }
                _ => {}
            }
        }
        let ch = input[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Value of `name="..."` (or `name='...'`) inside a single XML tag.
fn xml_attr(tag: &str, name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let needle = format!("{name}={quote}");
        let mut from = 0;
        while let Some(rel) = tag[from..].find(&needle) {
            let at = from + rel;
            // Attribute name must start at a word boundary.
            if at == 0 || tag.as_bytes()[at - 1].is_ascii_whitespace() {
                let start = at + needle.len();
                if let Some(end) = tag[start..].find(quote) {
                    return Some(unescape_xml_entities(&tag[start..start + end]));
                }
            }
            from = at + needle.len();
        }
    }
    None
}

/// First `<name ...>` tag (the whole tag text) inside `xml`.
fn xml_tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("<{name}");
    let mut from = 0;
    while let Some(rel) = xml[from..].find(&needle) {
        let at = from + rel;
        let after = &xml[at + needle.len()..];
        match after.chars().next() {
            Some('>') | Some('/') => {
                let end = xml[at..].find('>')?;
                return Some(&xml[at..at + end + 1]);
            }
            Some(c) if c.is_ascii_whitespace() => {
                let end = xml[at..].find('>')?;
                return Some(&xml[at..at + end + 1]);
            }
            _ => from = at + needle.len(),
        }
    }
    None
}

/// `w:val` of the first `<name .../>` element, e.g. `<w:jc w:val="center"/>`.
fn xml_val(xml: &str, name: &str) -> Option<String> {
    xml_tag(xml, name).and_then(|tag| xml_attr(tag, "w:val"))
}

/// True when `<name/>` or `<name w:val="true|1|on"/>` is present and on.
/// `<w:b w:val="false"/>` counts as off.
fn xml_flag(xml: &str, name: &str) -> bool {
    match xml_tag(xml, name) {
        None => false,
        Some(tag) => match xml_attr(tag, "w:val") {
            None => true,
            Some(v) => !matches!(v.as_str(), "false" | "0" | "off" | "none"),
        },
    }
}

/// Inner XML of the first `<name>...</name>` (non-nested elements only).
fn xml_inner<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}");
    let close = format!("</{name}>");
    let mut from = 0;
    while let Some(rel) = xml[from..].find(&open) {
        let at = from + rel;
        let after = &xml[at + open.len()..];
        match after.chars().next() {
            Some('>') => {
                let start = at + open.len() + 1;
                let end = xml[start..].find(&close)?;
                return Some(&xml[start..start + end]);
            }
            Some(c) if c.is_ascii_whitespace() => {
                let gt = xml[at..].find('>')?;
                if xml[at..at + gt].ends_with('/') {
                    return Some("");
                }
                let start = at + gt + 1;
                let end = xml[start..].find(&close)?;
                return Some(&xml[start..start + end]);
            }
            _ => from = at + open.len(),
        }
    }
    None
}

/// Split `xml` into top-level `<name>...</name>` blocks, counting nesting
/// so a table inside a table cell stays inside its parent block.
fn xml_blocks<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let open = format!("<{name}");
    let close = format!("</{name}>");
    let mut blocks = Vec::new();
    let mut rest = xml;
    while let Some(rel) = rest.find(&open) {
        let at = rel;
        let after = &rest[at + open.len()..];
        match after.chars().next() {
            Some('>') | Some('/') => {}
            Some(c) if c.is_ascii_whitespace() => {}
            _ => {
                rest = &rest[at + open.len()..];
                continue;
            }
        }
        // Self-closing element: an empty block.
        if let Some(gt) = rest[at..].find('>')
            && rest[at..at + gt].ends_with('/')
        {
            blocks.push(&rest[at..at + gt + 1]);
            rest = &rest[at + gt + 1..];
            continue;
        }
        let mut depth = 0usize;
        let mut scan = at;
        let mut end = None;
        while scan < rest.len() {
            let next_open = rest[scan..].find(&open).map(|r| scan + r);
            let next_close = rest[scan..].find(&close).map(|r| scan + r);
            match (next_open, next_close) {
                (Some(o), Some(c)) if o < c => {
                    // Only count real element starts, not <w:pPr> for <w:p>.
                    let after_o = &rest[o + open.len()..];
                    let real = matches!(after_o.chars().next(), Some('>') | Some('/'))
                        || after_o
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_whitespace());
                    if real {
                        depth += 1;
                    }
                    scan = o + open.len();
                }
                (_, Some(c)) => {
                    depth = depth.saturating_sub(1);
                    scan = c + close.len();
                    if depth == 0 {
                        end = Some(scan);
                        break;
                    }
                }
                _ => break,
            }
        }
        match end {
            Some(e) => {
                blocks.push(&rest[at..e]);
                rest = &rest[e..];
            }
            None => break,
        }
        if blocks.len() >= MAX_DOCX_BLOCKS {
            break;
        }
    }
    blocks
}

#[derive(Clone, Copy)]
struct LineLayout {
    align: DocxAlign,
    rtl: bool,
    justify: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DocxAlign {
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DocxField {
    Page,
    NumPages,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DocxFamily {
    #[default]
    Sans,
    Serif,
    Mono,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DocxLink {
    External(String),
    Internal(String),
}

#[derive(Clone, Debug)]
struct DocxWord {
    text: String,
    bold: bool,
    italic: bool,
    size: f32,
    color: Option<(f32, f32, f32)>,
    /// PAGE / NUMPAGES field, evaluated at render time.
    field: Option<DocxField>,
    family: DocxFamily,
    underline: bool,
    strike: bool,
    highlight: Option<(f32, f32, f32)>,
    link: Option<DocxLink>,
    line_break: bool,
    page_break: bool,
}

impl DocxWord {
    fn plain(text: String, size: f32) -> Self {
        DocxWord {
            text,
            bold: false,
            italic: false,
            size,
            color: None,
            field: None,
            family: DocxFamily::Sans,
            underline: false,
            strike: false,
            highlight: None,
            link: None,
            line_break: false,
            page_break: false,
        }
    }
}

#[derive(Clone, Debug)]
struct DocxImageRef {
    rel_id: String,
    /// Display size in points from wp:extent, when present.
    size_pt: Option<(f32, f32)>,
}

#[derive(Clone, Debug, Default)]
struct DocxParagraph {
    words: Vec<DocxWord>,
    images: Vec<DocxImageRef>,
    align: Option<DocxAlign>,
    rtl: bool,
    heading: Option<u8>,
    list: Option<(u32, u8)>, // (numId, level)
    indent_left: f32,
    indent_right: f32,
    first_line_indent: f32,
    space_before: f32,
    space_after: f32,
    line_spacing: f32, // multiplier, 1.0 = single
    page_break_before: bool,
    /// Footnote ids referenced from this paragraph, in order.
    footnotes: Vec<i64>,
    bookmarks: Vec<String>,
    section_break: Option<String>,
}

#[derive(Clone, Debug)]
struct DocxCell {
    paragraphs: Vec<DocxParagraph>,
    grid_span: usize,
    shade: Option<(f32, f32, f32)>,
}

#[derive(Clone, Debug)]
struct DocxTable {
    col_widths_pt: Vec<f32>,
    rows: Vec<Vec<DocxCell>>,
    rtl: bool,
}

#[derive(Clone, Debug)]
enum DocxBlock {
    Paragraph(DocxParagraph),
    Table(DocxTable),
}

#[derive(Clone, Default, Debug)]
struct DocxStyle {
    based_on: Option<String>,
    heading: Option<u8>,
    align: Option<DocxAlign>,
    rtl: bool,
    bold: bool,
    italic: bool,
    size: Option<f32>,
    list_num_id: Option<u32>,
    list_level: u8,
    color: Option<(f32, f32, f32)>,
    family: Option<DocxFamily>,
    underline: bool,
    highlight: Option<(f32, f32, f32)>,
    page_break_before: bool,
}

/// Parse context shared by every part of one document.
#[derive(Default)]
struct DocxParseCtx {
    styles: std::collections::HashMap<String, DocxStyle>,
    theme: std::collections::HashMap<String, (f32, f32, f32)>,
    rels: std::collections::HashMap<String, String>,
}

fn parse_hex_color(val: &str) -> Option<(f32, f32, f32)> {
    let v = val.trim().trim_start_matches('#');
    if v.len() != 6 || !v.is_ascii() || v.eq_ignore_ascii_case("auto") {
        return None;
    }
    let r = u8::from_str_radix(&v[0..2], 16).ok()?;
    let g = u8::from_str_radix(&v[2..4], 16).ok()?;
    let b = u8::from_str_radix(&v[4..6], 16).ok()?;
    Some((r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0))
}

fn highlight_color(name: &str) -> Option<(f32, f32, f32)> {
    Some(match name {
        "yellow" => (1.0, 1.0, 0.0),
        "green" => (0.0, 1.0, 0.0),
        "cyan" => (0.0, 1.0, 1.0),
        "magenta" => (1.0, 0.0, 1.0),
        "blue" => (0.0, 0.0, 1.0),
        "red" => (1.0, 0.0, 0.0),
        "darkBlue" => (0.0, 0.0, 0.55),
        "darkCyan" => (0.0, 0.55, 0.55),
        "darkGray" => (0.5, 0.5, 0.5),
        "darkGreen" => (0.0, 0.5, 0.0),
        "darkMagenta" => (0.55, 0.0, 0.55),
        "darkRed" => (0.55, 0.0, 0.0),
        "darkYellow" => (0.55, 0.55, 0.0),
        "lightGray" => (0.83, 0.83, 0.83),
        "black" => (0.0, 0.0, 0.0),
        "white" => (1.0, 1.0, 1.0),
        _ => return None,
    })
}

fn family_from_font_name(name: &str) -> DocxFamily {
    let lower = name.to_ascii_lowercase();
    if ["courier", "consolas", "mono", "menlo", "typewriter"]
        .iter()
        .any(|k| lower.contains(k))
    {
        DocxFamily::Mono
    } else if [
        "times",
        "georgia",
        "garamond",
        "cambria",
        "serif",
        "book antiqua",
        "palatino",
        "baskerville",
        "didot",
    ]
    .iter()
    .any(|k| lower.contains(k))
        && !lower.contains("sans")
    {
        DocxFamily::Serif
    } else {
        DocxFamily::Sans
    }
}

/// Colour from a run-properties block: direct hex, or theme colour with
/// tint/shade, in that order.
fn rpr_color(
    rpr: &str,
    theme: &std::collections::HashMap<String, (f32, f32, f32)>,
) -> Option<(f32, f32, f32)> {
    let tag = xml_tag(rpr, "w:color")?;
    if let Some(hex) = xml_attr(tag, "w:val")
        && let Some(c) = parse_hex_color(&hex)
    {
        return Some(c);
    }
    let name = xml_attr(tag, "w:themeColor")?;
    let (mut r, mut g, mut b) = *theme.get(&name)?;
    if let Some(tint) = xml_attr(tag, "w:themeTint").and_then(|v| u8::from_str_radix(&v, 16).ok()) {
        // ECMA-376 w:themeTint retains `tint/255` of the original channel
        // (FF = unchanged, 80 = 50% lighter, 00 = white).
        let t = tint as f32 / 255.0;
        r = r * t + (1.0 - t);
        g = g * t + (1.0 - t);
        b = b * t + (1.0 - t);
    }
    if let Some(shade) = xml_attr(tag, "w:themeShade").and_then(|v| u8::from_str_radix(&v, 16).ok())
    {
        let t = shade as f32 / 255.0;
        r *= t;
        g *= t;
        b *= t;
    }
    Some((r, g, b))
}

fn rpr_family(rpr: &str) -> Option<DocxFamily> {
    let tag = xml_tag(rpr, "w:rFonts")?;
    let name = xml_attr(tag, "w:ascii")
        .or_else(|| xml_attr(tag, "w:hAnsi"))
        .or_else(|| xml_attr(tag, "w:cs"))
        .or_else(|| xml_attr(tag, "w:eastAsia"))?;
    Some(family_from_font_name(&name))
}

fn rpr_highlight(rpr: &str) -> Option<(f32, f32, f32)> {
    xml_val(rpr, "w:highlight")
        .and_then(|v| highlight_color(&v))
        .or_else(|| {
            xml_tag(rpr, "w:shd")
                .and_then(|tag| xml_attr(tag, "w:fill"))
                .and_then(|v| parse_hex_color(&v))
        })
}

/// theme1.xml colour scheme: dk1/lt1/dk2/lt2/accent1..6/hlink/folHlink.
fn parse_docx_theme(xml: &str) -> std::collections::HashMap<String, (f32, f32, f32)> {
    let mut theme = std::collections::HashMap::new();
    let Some(scheme) = xml_inner(xml, "a:clrScheme") else {
        return theme;
    };
    for name in [
        "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5",
        "accent6", "hlink", "folHlink",
    ] {
        if let Some(inner) = xml_inner(scheme, &format!("a:{name}")) {
            let color = xml_tag(inner, "a:srgbClr")
                .and_then(|t| xml_attr(t, "val"))
                .and_then(|v| parse_hex_color(&v))
                .or_else(|| {
                    xml_tag(inner, "a:sysClr")
                        .and_then(|t| xml_attr(t, "lastClr"))
                        .and_then(|v| parse_hex_color(&v))
                });
            if let Some(c) = color {
                theme.insert(name.to_string(), c);
            }
        }
    }
    theme
}

/// Only web/mail links become PDF actions; anything else is plain text.
fn safe_link_url(url: &str) -> Option<String> {
    let url = url.trim();
    if url.is_empty() || url.len() > 2048 || url.chars().any(|c| c.is_control()) {
        return None;
    }
    let lower = url.to_ascii_lowercase();
    ["https://", "http://", "mailto:"]
        .iter()
        .any(|p| lower.starts_with(p))
        .then(|| url.to_string())
}

fn heading_level_from_name(name: &str) -> Option<u8> {
    let lower = name.to_ascii_lowercase().replace([' ', '-', '_'], "");
    if lower == "title" {
        return Some(1);
    }
    let rest = lower.strip_prefix("heading")?;
    rest.parse::<u8>().ok().filter(|n| (1..=6).contains(n))
}

fn parse_docx_styles(
    xml: &str,
    theme: &std::collections::HashMap<String, (f32, f32, f32)>,
) -> std::collections::HashMap<String, DocxStyle> {
    let mut styles = std::collections::HashMap::new();
    // docDefaults are the base of every style chain.
    if let Some(defaults) = xml_inner(xml, "w:docDefaults") {
        let rpr = xml_inner(defaults, "w:rPrDefault")
            .and_then(|d| xml_inner(d, "w:rPr"))
            .unwrap_or("");
        let ppr = xml_inner(defaults, "w:pPrDefault")
            .and_then(|d| xml_inner(d, "w:pPr"))
            .unwrap_or("");
        styles.insert(
            "__docDefaults".to_string(),
            DocxStyle {
                align: parse_jc(ppr),
                rtl: xml_flag(ppr, "w:bidi"),
                bold: xml_flag(rpr, "w:b"),
                italic: xml_flag(rpr, "w:i"),
                size: xml_val(rpr, "w:sz")
                    .and_then(|v| v.parse::<f32>().ok())
                    .map(|half| half / 2.0),
                color: rpr_color(rpr, theme),
                family: rpr_family(rpr),
                underline: xml_val(rpr, "w:u").is_some_and(|v| v != "none"),
                highlight: rpr_highlight(rpr),
                ..Default::default()
            },
        );
    }
    for block in xml_blocks(xml, "w:style") {
        let Some(open_tag) = xml_tag(block, "w:style") else {
            continue;
        };
        let Some(style_id) = xml_attr(open_tag, "w:styleId") else {
            continue;
        };
        let name = xml_val(block, "w:name").unwrap_or_default();
        let heading = heading_level_from_name(&name)
            .or_else(|| heading_level_from_name(&style_id))
            .or_else(|| {
                xml_inner(block, "w:pPr")
                    .and_then(|ppr| xml_val(ppr, "w:outlineLvl"))
                    .and_then(|v| v.parse::<u8>().ok())
                    .map(|lvl| lvl.saturating_add(1))
                    .filter(|n| (1..=6).contains(n))
            });
        let ppr = xml_inner(block, "w:pPr").unwrap_or("");
        let rpr = xml_inner(block, "w:rPr").unwrap_or("");
        let num_pr = xml_inner(ppr, "w:numPr").unwrap_or("");
        styles.insert(
            style_id,
            DocxStyle {
                based_on: xml_val(block, "w:basedOn"),
                heading,
                align: parse_jc(ppr),
                rtl: xml_flag(ppr, "w:bidi"),
                bold: xml_flag(rpr, "w:b"),
                italic: xml_flag(rpr, "w:i"),
                size: xml_val(rpr, "w:sz")
                    .and_then(|v| v.parse::<f32>().ok())
                    .map(|half| half / 2.0),
                list_num_id: xml_val(num_pr, "w:numId").and_then(|v| v.parse().ok()),
                list_level: xml_val(num_pr, "w:ilvl")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
                color: rpr_color(rpr, theme),
                family: rpr_family(rpr),
                underline: xml_val(rpr, "w:u").is_some_and(|v| v != "none"),
                highlight: rpr_highlight(rpr),
                page_break_before: xml_flag(ppr, "w:pageBreakBefore"),
            },
        );
    }
    styles
}

fn parse_jc(ppr: &str) -> Option<DocxAlign> {
    match xml_val(ppr, "w:jc")?.as_str() {
        "center" => Some(DocxAlign::Center),
        "right" | "end" => Some(DocxAlign::Right),
        "both" | "distribute" => Some(DocxAlign::Justify),
        "left" | "start" => Some(DocxAlign::Left),
        _ => None,
    }
}

/// numbering.xml: numId -> level -> (format, level text template).
type DocxNumbering =
    std::collections::HashMap<u32, std::collections::HashMap<u8, (String, String)>>;

fn parse_docx_numbering(xml: &str) -> DocxNumbering {
    let mut abstracts: std::collections::HashMap<
        u32,
        std::collections::HashMap<u8, (String, String)>,
    > = std::collections::HashMap::new();
    for block in xml_blocks(xml, "w:abstractNum") {
        let Some(tag) = xml_tag(block, "w:abstractNum") else {
            continue;
        };
        let Some(abs_id) = xml_attr(tag, "w:abstractNumId").and_then(|v| v.parse::<u32>().ok())
        else {
            continue;
        };
        let mut levels = std::collections::HashMap::new();
        for lvl in xml_blocks(block, "w:lvl") {
            let Some(lvl_tag) = xml_tag(lvl, "w:lvl") else {
                continue;
            };
            let level = xml_attr(lvl_tag, "w:ilvl")
                .and_then(|v| v.parse::<u8>().ok())
                .unwrap_or(0);
            let fmt = xml_val(lvl, "w:numFmt").unwrap_or_else(|| "bullet".into());
            let text = xml_val(lvl, "w:lvlText").unwrap_or_default();
            levels.insert(level, (fmt, text));
        }
        abstracts.insert(abs_id, levels);
    }
    let mut numbering = DocxNumbering::new();
    for block in xml_blocks(xml, "w:num") {
        // <w:num> blocks also match inside abstractNum level overrides only
        // when they carry w:numId; abstractNum itself has no such attribute.
        let Some(tag) = xml_tag(block, "w:num") else {
            continue;
        };
        let Some(num_id) = xml_attr(tag, "w:numId").and_then(|v| v.parse::<u32>().ok()) else {
            continue;
        };
        if let Some(abs_id) = xml_val(block, "w:abstractNumId").and_then(|v| v.parse::<u32>().ok())
            && let Some(levels) = abstracts.get(&abs_id)
        {
            numbering.insert(num_id, levels.clone());
        }
    }
    numbering
}

/// document.xml.rels: relationship id -> normalised zip path (word/media/...).
fn parse_docx_rels(xml: &str) -> std::collections::HashMap<String, String> {
    let mut rels = std::collections::HashMap::new();
    let mut rest = xml;
    while let Some(tag) = xml_tag(rest, "Relationship") {
        if let (Some(id), Some(target)) = (xml_attr(tag, "Id"), xml_attr(tag, "Target")) {
            let path = if target.contains("://") || target.starts_with("mailto:") {
                target.clone()
            } else if let Some(stripped) = target.strip_prefix('/') {
                stripped.to_string()
            } else if target.starts_with("word/") {
                target.clone()
            } else {
                format!("word/{target}")
            };
            rels.insert(id, path.replace('\\', "/"));
        }
        let Some(at) = rest.find(tag) else { break };
        rest = &rest[at + tag.len()..];
    }
    rels
}

fn heading_size(level: u8) -> f32 {
    match level {
        1 => 20.0,
        2 => 16.5,
        3 => 14.0,
        4 => 12.5,
        5 => 11.5,
        _ => 11.0,
    }
}

fn resolve_style<'a>(
    styles: &'a std::collections::HashMap<String, DocxStyle>,
    style_id: Option<&str>,
) -> Vec<&'a DocxStyle> {
    // Style chain from the paragraph style up through basedOn parents.
    let mut chain = Vec::new();
    let mut current = style_id;
    for _ in 0..8 {
        let Some(id) = current else { break };
        let Some(style) = styles.get(id) else { break };
        chain.push(style);
        current = style.based_on.as_deref();
    }
    if let Some(defaults) = styles.get("__docDefaults") {
        chain.push(defaults);
    }
    chain
}

fn parse_docx_paragraph(block: &str, ctx: &DocxParseCtx) -> DocxParagraph {
    let ppr = xml_inner(block, "w:pPr").unwrap_or("");
    let style_id = xml_val(ppr, "w:pStyle");
    let chain = resolve_style(&ctx.styles, style_id.as_deref());
    let heading = chain
        .iter()
        .find_map(|s| s.heading)
        .or_else(|| style_id.as_deref().and_then(heading_level_from_name));
    let style_bold = chain.iter().any(|s| s.bold);
    let style_italic = chain.iter().any(|s| s.italic);
    let style_size = chain.iter().find_map(|s| s.size);
    let num_pr = xml_inner(ppr, "w:numPr").unwrap_or("");
    let list = xml_val(num_pr, "w:numId")
        .and_then(|v| v.parse::<u32>().ok())
        .map(|num_id| {
            (
                num_id,
                xml_val(num_pr, "w:ilvl")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
            )
        })
        .or_else(|| {
            chain
                .iter()
                .find_map(|s| s.list_num_id.map(|n| (n, s.list_level)))
        })
        .filter(|(num_id, _)| *num_id != 0);
    let ind_tag = xml_tag(ppr, "w:ind");
    let twips = |name: &str| -> f32 {
        ind_tag
            .and_then(|tag| xml_attr(tag, name))
            .and_then(|v| v.parse::<f32>().ok())
            .map(|t| t / 20.0)
            .unwrap_or(0.0)
    };
    let spacing_tag = xml_tag(ppr, "w:spacing");
    let spacing = |name: &str| -> f32 {
        spacing_tag
            .and_then(|tag| xml_attr(tag, name))
            .and_then(|v| v.parse::<f32>().ok())
            .map(|t| t / 20.0)
            .unwrap_or(0.0)
    };
    let line_spacing = spacing_tag
        .and_then(|tag| xml_attr(tag, "w:line"))
        .and_then(|v| v.parse::<f32>().ok())
        .map(|line| (line / 240.0).clamp(0.8, 3.0))
        .unwrap_or(1.0);

    let default_size = heading.map(heading_size).unwrap_or(10.5);
    let mut words: Vec<DocxWord> = Vec::new();
    let mut images: Vec<DocxImageRef> = Vec::new();
    let mut footnotes: Vec<i64> = Vec::new();
    // Simple fields (<w:fldSimple w:instr=" PAGE ">) wrap cached runs;
    // record their spans so cached text is replaced by the live value.
    let mut simple_fields: Vec<(usize, usize, DocxField, bool)> = Vec::new();
    {
        let mut rest = block;
        let mut base = 0usize;
        while let Some(at) = find_element_start(rest, "w:fldSimple") {
            let Some(tag) = xml_tag(&rest[at..], "w:fldSimple") else {
                break;
            };
            let start = base + at;
            if !tag.ends_with("/>") {
                let end = block[start..]
                    .find("</w:fldSimple>")
                    .map(|e| start + e)
                    .unwrap_or(block.len());
                if let Some(instr) = xml_attr(tag, "w:instr")
                    && let Some(field) = parse_field_instr(&instr)
                {
                    simple_fields.push((start, end, field, false));
                }
            }
            let adv = at + tag.len();
            base += adv;
            rest = &rest[adv..];
        }
    }
    // Hyperlink spans: runs inside <w:hyperlink> carry the link target.
    let mut link_spans: Vec<(usize, usize, DocxLink)> = Vec::new();
    {
        let mut rest = block;
        let mut base = 0usize;
        while let Some(at) = find_element_start(rest, "w:hyperlink") {
            let Some(tag) = xml_tag(&rest[at..], "w:hyperlink") else {
                break;
            };
            let start = base + at;
            if !tag.ends_with("/>") {
                let end = block[start..]
                    .find("</w:hyperlink>")
                    .map(|e| start + e)
                    .unwrap_or(block.len());
                let link = xml_attr(tag, "r:id")
                    .and_then(|id| ctx.rels.get(&id).cloned())
                    .and_then(|url| safe_link_url(&url))
                    .map(DocxLink::External)
                    .or_else(|| {
                        xml_attr(tag, "w:anchor")
                            .filter(|a| !a.is_empty() && a.len() <= 255)
                            .map(DocxLink::Internal)
                    });
                if let Some(link) = link {
                    link_spans.push((start, end, link));
                }
            }
            let adv = at + tag.len();
            base += adv;
            rest = &rest[adv..];
        }
    }
    let mut bookmarks: Vec<String> = Vec::new();
    {
        let mut rest = block;
        while let Some(tag) = xml_tag(rest, "w:bookmarkStart") {
            if let Some(name) = xml_attr(tag, "w:name")
                && !name.starts_with('_')
            {
                bookmarks.push(name);
            }
            let Some(at) = rest.find(tag) else { break };
            rest = &rest[at + tag.len()..];
        }
    }
    // Complex-field state across runs (begin / instrText / separate / end).
    let mut complex_instr = String::new();
    let mut in_complex = false;
    let mut complex_separated = false;
    for run in xml_blocks(block, "w:r") {
        let rpr = xml_inner(run, "w:rPr").unwrap_or("");
        // Character style (w:rStyle) sits between paragraph style and
        // direct run formatting.
        let char_chain = resolve_style(&ctx.styles, xml_val(rpr, "w:rStyle").as_deref());
        let run_at_pos = run.as_ptr() as usize - block.as_ptr() as usize;
        let link = link_spans
            .iter()
            .find(|(start, end, _)| run_at_pos >= *start && run_at_pos < *end)
            .map(|(_, _, l)| l.clone());
        let bold = heading.is_some()
            || style_bold
            || char_chain.iter().any(|s| s.bold)
            || xml_flag(rpr, "w:b");
        let italic = style_italic || char_chain.iter().any(|s| s.italic) || xml_flag(rpr, "w:i");
        let size = xml_val(rpr, "w:sz")
            .and_then(|v| v.parse::<f32>().ok())
            .map(|half| half / 2.0)
            .or_else(|| char_chain.iter().find_map(|s| s.size))
            .or(style_size)
            .unwrap_or(default_size)
            .clamp(5.0, 72.0);
        let cs_size = xml_val(rpr, "w:szCs")
            .and_then(|v| v.parse::<f32>().ok())
            .map(|half| (half / 2.0).clamp(5.0, 72.0));
        let cs_bold = xml_flag(rpr, "w:bCs");
        let cs_italic = xml_flag(rpr, "w:iCs");
        let color = rpr_color(rpr, &ctx.theme)
            .or_else(|| char_chain.iter().find_map(|s| s.color))
            .or_else(|| chain.iter().find_map(|s| s.color))
            .or_else(|| {
                // Hyperlinks default to the theme link colour.
                link.as_ref()
                    .and_then(|_| ctx.theme.get("hlink").copied())
                    .or_else(|| link.as_ref().map(|_| (0.02, 0.33, 0.85)))
            });
        let family = rpr_family(rpr)
            .or_else(|| char_chain.iter().find_map(|s| s.family))
            .or_else(|| chain.iter().find_map(|s| s.family))
            .unwrap_or_default();
        let underline = xml_val(rpr, "w:u").is_some_and(|v| v != "none")
            || char_chain.iter().any(|s| s.underline)
            || chain.iter().any(|s| s.underline)
            || link.is_some();
        let strike = xml_flag(rpr, "w:strike") || xml_flag(rpr, "w:dstrike");
        let highlight = rpr_highlight(rpr)
            .or_else(|| char_chain.iter().find_map(|s| s.highlight))
            .or_else(|| chain.iter().find_map(|s| s.highlight));
        // Run inside a simple field: first run emits the live value,
        // cached-result runs are skipped.
        {
            let run_at = run.as_ptr() as usize - block.as_ptr() as usize;
            let mut handled = false;
            for (start, end, field, emitted) in simple_fields.iter_mut() {
                if run_at >= *start && run_at < *end {
                    if !*emitted {
                        words.push(DocxWord {
                            field: Some(*field),
                            ..DocxWord::plain(String::new(), size)
                        });
                        *emitted = true;
                    }
                    handled = true;
                    break;
                }
            }
            if handled {
                continue;
            }
        }
        // Embedded image(s) in this run.
        let mut run_rest = run;
        while let Some(blip) = xml_tag(run_rest, "a:blip") {
            if let Some(rel_id) = xml_attr(blip, "r:embed") {
                let size_pt = xml_tag(run, "wp:extent").and_then(|ext| {
                    let cx = xml_attr(ext, "cx")?.parse::<f32>().ok()?;
                    let cy = xml_attr(ext, "cy")?.parse::<f32>().ok()?;
                    // EMU -> points (12700 EMU per point).
                    Some((cx / 12700.0, cy / 12700.0))
                });
                images.push(DocxImageRef { rel_id, size_pt });
            }
            let Some(at) = run_rest.find(blip) else { break };
            run_rest = &run_rest[at + blip.len()..];
        }
        // Footnote references in this run.
        {
            let mut rest = run;
            while let Some(tag) = xml_tag(rest, "w:footnoteReference") {
                if let Some(id) = xml_attr(tag, "w:id").and_then(|v| v.parse::<i64>().ok()) {
                    footnotes.push(id);
                }
                let Some(at) = rest.find(tag) else { break };
                rest = &rest[at + tag.len()..];
            }
        }
        // Field runs: emit one evaluated word, skip cached result text.
        if let Some(tag) = xml_tag(run, "w:fldChar") {
            match xml_attr(tag, "w:fldCharType").as_deref() {
                Some("begin") => {
                    in_complex = true;
                    complex_separated = false;
                    complex_instr.clear();
                }
                Some("separate") => complex_separated = true,
                Some("end") => {
                    if in_complex && let Some(field) = parse_field_instr(&complex_instr) {
                        words.push(DocxWord {
                            field: Some(field),
                            ..DocxWord::plain(String::new(), size)
                        });
                    }
                    in_complex = false;
                    complex_separated = false;
                }
                _ => {}
            }
            continue;
        }
        if in_complex && !complex_separated {
            if let Some(instr) = xml_inner(run, "w:instrText") {
                complex_instr.push_str(&unescape_xml_entities(instr));
            }
            continue;
        }
        if in_complex && complex_separated {
            continue; // cached field result; live value emitted at end
        }
        // Text pieces in document order (w:t, tabs and breaks as spaces).
        let mut cursor = run;
        loop {
            let t_at = cursor.find("<w:t");
            let tab_at = cursor.find("<w:tab");
            let br_at = cursor.find("<w:br").or_else(|| cursor.find("<w:cr"));
            let next = [t_at, tab_at, br_at].into_iter().flatten().min();
            let Some(at) = next else { break };
            if Some(at) == t_at {
                let after = &cursor[at + 4..];
                match after.chars().next() {
                    Some(c) if c == '>' || c.is_ascii_whitespace() => {
                        let Some(gt) = cursor[at..].find('>') else {
                            break;
                        };
                        let start = at + gt + 1;
                        let Some(end_rel) = cursor[start..].find("</w:t>") else {
                            break;
                        };
                        let text = unescape_xml_entities(&cursor[start..start + end_rel]);
                        for word in text.split_whitespace() {
                            // Complex-script sizing applies to RTL words.
                            let rtl_word = crate::rtl::has_rtl_chars(word);
                            words.push(DocxWord {
                                text: word.to_string(),
                                bold: bold || (rtl_word && cs_bold),
                                italic: italic || (rtl_word && cs_italic),
                                size: if rtl_word {
                                    cs_size.unwrap_or(size)
                                } else {
                                    size
                                },
                                color,
                                field: None,
                                family,
                                underline,
                                strike,
                                highlight,
                                link: link.clone(),
                                line_break: false,
                                page_break: false,
                            });
                        }
                        cursor = &cursor[start + end_rel + 6..];
                    }
                    _ => cursor = &cursor[at + 4..],
                }
            } else if Some(at) == tab_at {
                let next = cursor[at..]
                    .find('>')
                    .map(|gt| at + gt + 1)
                    .unwrap_or(at + 6);
                cursor = &cursor[next..];
            } else {
                let tag_end = cursor[at..]
                    .find('>')
                    .map(|gt| at + gt + 1)
                    .unwrap_or(at + 5);
                let tag = &cursor[at..tag_end];
                let page = xml_attr(tag, "w:type").as_deref() == Some("page")
                    || tag.starts_with("<w:lastRenderedPageBreak");
                words.push(DocxWord {
                    line_break: !page,
                    page_break: page,
                    ..DocxWord::plain(String::new(), size)
                });
                cursor = &cursor[tag_end..];
            }
        }
    }

    let text_joined: String = words
        .iter()
        .map(|w| w.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let rtl = xml_flag(ppr, "w:bidi")
        || chain.iter().any(|s| s.rtl)
        || crate::rtl::is_rtl_dominant(&text_joined);
    DocxParagraph {
        words,
        images,
        align: parse_jc(ppr).or_else(|| chain.iter().find_map(|s| s.align)),
        rtl,
        heading,
        list,
        indent_left: twips("w:left").max(twips("w:start")),
        indent_right: twips("w:right").max(twips("w:end")),
        first_line_indent: twips("w:firstLine") - twips("w:hanging"),
        space_before: spacing("w:before"),
        space_after: spacing("w:after"),
        line_spacing,
        page_break_before: xml_flag(ppr, "w:pageBreakBefore")
            || chain.iter().any(|s| s.page_break_before),
        footnotes,
        bookmarks,
        section_break: xml_inner(ppr, "w:sectPr").and_then(|sect| xml_val(sect, "w:type")),
    }
}

/// Recognise PAGE / NUMPAGES field instructions; other fields keep
/// their cached result text.
fn parse_field_instr(instr: &str) -> Option<DocxField> {
    let name = instr
        .split_whitespace()
        .next()?
        .trim_matches(|c: char| !c.is_ascii_alphabetic())
        .to_ascii_uppercase();
    match name.as_str() {
        "PAGE" => Some(DocxField::Page),
        "NUMPAGES" => Some(DocxField::NumPages),
        _ => None,
    }
}

fn parse_docx_table(block: &str, ctx: &DocxParseCtx) -> DocxTable {
    let tbl_pr = xml_inner(block, "w:tblPr").unwrap_or("");
    let rtl = xml_flag(tbl_pr, "w:bidiVisual");
    let mut col_widths_pt: Vec<f32> = Vec::new();
    if let Some(grid) = xml_inner(block, "w:tblGrid") {
        let mut rest = grid;
        while let Some(tag) = xml_tag(rest, "w:gridCol") {
            if let Some(w) = xml_attr(tag, "w:w").and_then(|v| v.parse::<f32>().ok()) {
                col_widths_pt.push((w / 20.0).max(12.0));
            }
            let Some(at) = rest.find(tag) else { break };
            rest = &rest[at + tag.len()..];
        }
    }
    let mut rows: Vec<Vec<DocxCell>> = Vec::new();
    for row_block in xml_blocks(block, "w:tr") {
        let mut cells: Vec<DocxCell> = Vec::new();
        for cell_block in xml_blocks(row_block, "w:tc") {
            let tc_pr = xml_inner(cell_block, "w:tcPr").unwrap_or("");
            let grid_span = xml_val(tc_pr, "w:gridSpan")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, 32);
            let shade = xml_tag(tc_pr, "w:shd")
                .and_then(|tag| xml_attr(tag, "w:fill"))
                .and_then(|v| parse_hex_color(&v));
            let paragraphs = xml_blocks(cell_block, "w:p")
                .into_iter()
                .map(|p| parse_docx_paragraph(p, ctx))
                .collect();
            cells.push(DocxCell {
                paragraphs,
                grid_span,
                shade,
            });
        }
        if !cells.is_empty() {
            rows.push(cells);
        }
    }
    if col_widths_pt.is_empty() {
        let cols = rows
            .iter()
            .map(|r| r.iter().map(|c| c.grid_span).sum::<usize>())
            .max()
            .unwrap_or(1)
            .max(1);
        col_widths_pt = vec![483.0 / cols as f32; cols];
    }
    DocxTable {
        col_widths_pt,
        rows,
        rtl,
    }
}

/// Top-level blocks of the document body, in order.
fn parse_docx_blocks(xml: &str, ctx: &DocxParseCtx) -> Vec<DocxBlock> {
    // Walk the body once, taking whichever of <w:p> / <w:tbl> comes first.
    let mut blocks = Vec::new();
    let mut rest = xml;
    while blocks.len() < MAX_DOCX_BLOCKS {
        let p_at = find_element_start(rest, "w:p");
        let tbl_at = find_element_start(rest, "w:tbl");
        match (p_at, tbl_at) {
            (Some(p), Some(t)) if t < p => {
                let Some(block) = xml_blocks(&rest[t..], "w:tbl").into_iter().next() else {
                    break;
                };
                let len = block.len();
                blocks.push(DocxBlock::Table(parse_docx_table(block, ctx)));
                rest = &rest[t + len..];
            }
            (Some(p), _) => {
                let Some(block) = xml_blocks(&rest[p..], "w:p").into_iter().next() else {
                    break;
                };
                let len = block.len();
                blocks.push(DocxBlock::Paragraph(parse_docx_paragraph(block, ctx)));
                rest = &rest[p + len..];
            }
            (None, Some(t)) => {
                let Some(block) = xml_blocks(&rest[t..], "w:tbl").into_iter().next() else {
                    break;
                };
                let len = block.len();
                blocks.push(DocxBlock::Table(parse_docx_table(block, ctx)));
                rest = &rest[t + len..];
            }
            (None, None) => break,
        }
    }
    blocks
}

fn find_element_start(xml: &str, name: &str) -> Option<usize> {
    let needle = format!("<{name}");
    let mut from = 0;
    while let Some(rel) = xml[from..].find(&needle) {
        let at = from + rel;
        match xml[at + needle.len()..].chars().next() {
            Some('>') | Some('/') => return Some(at),
            Some(c) if c.is_ascii_whitespace() => return Some(at),
            _ => from = at + needle.len(),
        }
    }
    None
}

/// Section geometry plus header/footer references and page numbering.
#[derive(Default)]
struct DocxSection {
    page_w: f32,
    page_h: f32,
    margin_top: f32,
    margin_bottom: f32,
    margin_left: f32,
    margin_right: f32,
    header_margin: f32,
    footer_margin: f32,
    /// (kind, rel id) kinds: default / first / even.
    header_refs: Vec<(String, String)>,
    footer_refs: Vec<(String, String)>,
    title_page: bool,
    page_num_start: Option<u32>,
    page_num_fmt: String,
}

fn parse_docx_section(xml: &str) -> DocxSection {
    let mut sec = DocxSection {
        page_w: 595.0,
        page_h: 842.0,
        margin_top: 56.0,
        margin_bottom: 56.0,
        margin_left: 56.0,
        margin_right: 56.0,
        header_margin: 36.0,
        footer_margin: 36.0,
        page_num_fmt: "decimal".to_string(),
        ..Default::default()
    };
    // The body-level sectPr is the last one; earlier ones end sections.
    let sect = xml
        .rfind("<w:sectPr")
        .and_then(|at| xml_inner(&xml[at..], "w:sectPr"))
        .or_else(|| xml_inner(xml, "w:sectPr"));
    if let Some(sect) = sect {
        if let Some(tag) = xml_tag(sect, "w:pgSz") {
            if let Some(v) = xml_attr(tag, "w:w").and_then(|v| v.parse::<f32>().ok()) {
                sec.page_w = (v / 20.0).clamp(200.0, 2000.0);
            }
            if let Some(v) = xml_attr(tag, "w:h").and_then(|v| v.parse::<f32>().ok()) {
                sec.page_h = (v / 20.0).clamp(200.0, 2000.0);
            }
            if xml_attr(tag, "w:orient").as_deref() == Some("landscape") && sec.page_w < sec.page_h
            {
                std::mem::swap(&mut sec.page_w, &mut sec.page_h);
            }
        }
        if let Some(tag) = xml_tag(sect, "w:pgMar") {
            let get = |name: &str, cur: f32| {
                xml_attr(tag, name)
                    .and_then(|v| v.parse::<f32>().ok())
                    .map(|t| (t / 20.0).clamp(0.0, 200.0))
                    .unwrap_or(cur)
            };
            sec.margin_top = get("w:top", sec.margin_top).max(18.0);
            sec.margin_bottom = get("w:bottom", sec.margin_bottom).max(18.0);
            sec.margin_left = get("w:left", sec.margin_left).max(18.0);
            sec.margin_right = get("w:right", sec.margin_right).max(18.0);
            sec.header_margin = get("w:header", sec.header_margin);
            sec.footer_margin = get("w:footer", sec.footer_margin);
        }
        for (name, refs) in [
            ("w:headerReference", &mut sec.header_refs),
            ("w:footerReference", &mut sec.footer_refs),
        ] {
            let mut rest = sect;
            while let Some(tag) = xml_tag(rest, name) {
                if let Some(id) = xml_attr(tag, "r:id") {
                    let kind = xml_attr(tag, "w:type").unwrap_or_else(|| "default".into());
                    refs.push((kind, id));
                }
                let Some(at) = rest.find(tag) else { break };
                rest = &rest[at + tag.len()..];
            }
        }
        sec.title_page = xml_flag(sect, "w:titlePg");
        if let Some(tag) = xml_tag(sect, "w:pgNumType") {
            sec.page_num_start = xml_attr(tag, "w:start").and_then(|v| v.parse().ok());
            if let Some(fmt) = xml_attr(tag, "w:fmt") {
                sec.page_num_fmt = fmt;
            }
        }
    }
    sec
}

/// footnotes.xml: id -> paragraphs (separator entries skipped).
fn parse_docx_footnotes(
    xml: &str,
    ctx: &DocxParseCtx,
) -> std::collections::HashMap<i64, Vec<DocxParagraph>> {
    let mut notes = std::collections::HashMap::new();
    for block in xml_blocks(xml, "w:footnote") {
        let Some(tag) = xml_tag(block, "w:footnote") else {
            continue;
        };
        if xml_attr(tag, "w:type").is_some() {
            continue; // separator / continuationSeparator / continuationNotice
        }
        let Some(id) = xml_attr(tag, "w:id").and_then(|v| v.parse::<i64>().ok()) else {
            continue;
        };
        let paragraphs = xml_blocks(block, "w:p")
            .into_iter()
            .map(|p| parse_docx_paragraph(p, ctx))
            .filter(|p| !p.words.is_empty())
            .collect::<Vec<_>>();
        if !paragraphs.is_empty() {
            notes.insert(id, paragraphs);
        }
    }
    notes
}

fn format_list_number(fmt: &str, n: u32) -> String {
    match fmt {
        "lowerLetter" => {
            let mut s = String::new();
            let mut v = n.max(1);
            while v > 0 {
                v -= 1;
                s.insert(0, (b'a' + (v % 26) as u8) as char);
                v /= 26;
            }
            s
        }
        "upperLetter" => format_list_number("lowerLetter", n).to_ascii_uppercase(),
        "lowerRoman" | "upperRoman" => {
            let table = [
                (1000, "m"),
                (900, "cm"),
                (500, "d"),
                (400, "cd"),
                (100, "c"),
                (90, "xc"),
                (50, "l"),
                (40, "xl"),
                (10, "x"),
                (9, "ix"),
                (5, "v"),
                (4, "iv"),
                (1, "i"),
            ];
            let mut v = n.max(1);
            let mut s = String::new();
            for (value, numeral) in table {
                while v >= value {
                    s.push_str(numeral);
                    v -= value;
                }
            }
            if fmt == "upperRoman" {
                s.to_ascii_uppercase()
            } else {
                s
            }
        }
        _ => n.to_string(),
    }
}

/// Helvetica advance width estimate in points (AFM proportions, good
/// enough for wrapping and alignment of WinAnsi text).
fn helvetica_width(text: &str, size: f32, bold: bool) -> f32 {
    let mut units = 0.0f32;
    for ch in text.chars() {
        units += match ch {
            ' ' => 278.0,
            'i' | 'j' | 'l' | 'I' | '|' | '\'' | '.' | ',' | ':' | ';' | '!' => 278.0,
            'f' | 't' | 'r' | '(' | ')' | '[' | ']' | '{' | '}' | '-' => 333.0,
            'm' | 'w' => 833.0,
            'M' | 'W' => 944.0,
            '0'..='9' => 556.0,
            'A'..='Z' => 667.0,
            _ => 556.0,
        };
    }
    units / 1000.0 * size * if bold { 1.02 } else { 1.0 }
}

struct DocxLinkAnnot {
    rect: [f32; 4],
    link: DocxLink,
}

struct DocxPage {
    ops: Vec<Operation>,
    links: Vec<DocxLinkAnnot>,
    fonts: std::collections::BTreeMap<String, lopdf::ObjectId>,
    xobjects: std::collections::BTreeMap<String, lopdf::ObjectId>,
}

struct DocxRenderer {
    doc: Document,
    pages_id: lopdf::ObjectId,
    page_w: f32,
    page_h: f32,
    margin_top: f32,
    margin_bottom: f32,
    margin_left: f32,
    margin_right: f32,
    pages: Vec<DocxPage>,
    y: f32,
    base_fonts: std::collections::BTreeMap<String, lopdf::ObjectId>,
    unicode_cache: std::collections::HashMap<
        (String, bool, bool),
        (lopdf::ObjectId, crate::fonts::UnicodeFontFallback),
    >,
    image_cache: std::collections::HashMap<String, Option<(lopdf::ObjectId, u32, u32)>>,
    media: std::collections::HashMap<String, Vec<u8>>,
    rels: std::collections::HashMap<String, String>,
    numbering: DocxNumbering,
    counters: std::collections::HashMap<(u32, u8), u32>,
    // Headers/footers by kind (default/first/even), title-page and
    // even/odd selection, page-number start/format, footnote bodies.
    headers: std::collections::HashMap<String, Vec<DocxBlock>>,
    footers: std::collections::HashMap<String, Vec<DocxBlock>>,
    title_page: bool,
    even_odd: bool,
    header_margin: f32,
    footer_margin: f32,
    page_num_start: u32,
    page_num_fmt: String,
    footnotes: std::collections::HashMap<i64, Vec<DocxParagraph>>,
    /// Per page: (display number, footnote id, reserved height).
    page_footnotes: Vec<Vec<(u32, i64, f32)>>,
    footnote_counter: u32,
    /// Total pages from a first pass, for NUMPAGES evaluation.
    total_pages_hint: Option<u32>,
    /// Page currently being drawn into (header/footer/footnote pass).
    draw_page: Option<usize>,
    /// Bookmark name -> physical page index, for internal links.
    bookmarks: std::collections::HashMap<String, usize>,
}

impl DocxRenderer {
    fn content_width(&self) -> f32 {
        self.page_w - self.margin_left - self.margin_right
    }

    fn new_page(&mut self) {
        self.page_footnotes.push(Vec::new());
        self.pages.push(DocxPage {
            ops: Vec::new(),
            links: Vec::new(),
            fonts: self.base_fonts.clone(),
            xobjects: std::collections::BTreeMap::new(),
        });
        self.y = self.page_h - self.margin_top;
    }

    fn footnote_reserve(&self) -> f32 {
        self.page_footnotes
            .last()
            .map(|notes| notes.iter().map(|(_, _, h)| *h).sum::<f32>())
            .unwrap_or(0.0)
    }

    fn ensure_space(&mut self, height: f32) {
        if self.draw_page.is_some() {
            return; // furniture pass never paginates
        }
        let floor = self.margin_bottom + self.footnote_reserve();
        if self.y - height < floor && self.y < self.page_h - self.margin_top - 1.0 {
            self.new_page();
        }
    }

    /// Displayed page number for a physical page index.
    fn display_page(&self, index: usize) -> u32 {
        self.page_num_start.saturating_add(index as u32)
    }

    fn format_page_num(&self, n: u32) -> String {
        format_list_number(&self.page_num_fmt, n)
    }

    /// Substitute PAGE/NUMPAGES field words for a physical page index.
    fn eval_fields(&self, para: &DocxParagraph, index: usize) -> DocxParagraph {
        let mut out = para.clone();
        for word in &mut out.words {
            if let Some(field) = word.field {
                word.text = match field {
                    DocxField::Page => self.format_page_num(self.display_page(index)),
                    DocxField::NumPages => {
                        let total = self.total_pages_hint.unwrap_or(self.pages.len() as u32);
                        self.format_page_num(total)
                    }
                };
                word.field = None;
            }
        }
        out
    }

    fn page_mut(&mut self) -> &mut DocxPage {
        if self.pages.is_empty() {
            self.new_page();
        }
        match self.draw_page {
            Some(index) if index < self.pages.len() => &mut self.pages[index],
            _ => self.pages.last_mut().expect("page exists"),
        }
    }

    fn needs_unicode(word: &DocxWord) -> bool {
        crate::edit_in_place::encode_winansi_lines_strict(&word.text).is_none()
            || crate::rtl::has_rtl_chars(&word.text)
    }

    fn word_width(&mut self, word: &DocxWord) -> f32 {
        if Self::needs_unicode(word) {
            match self.unicode_word(word) {
                Ok(width) => width,
                Err(_) => word.text.chars().count() as f32 * word.size * 0.55,
            }
        } else {
            match word.family {
                DocxFamily::Mono => word.text.chars().count() as f32 * word.size * 0.6,
                DocxFamily::Serif => helvetica_width(&word.text, word.size, word.bold) * 0.95,
                DocxFamily::Sans => helvetica_width(&word.text, word.size, word.bold),
            }
        }
    }

    /// Build (or reuse) the embedded-font entry for one word; returns its
    /// exact drawn width in points.
    fn unicode_word(&mut self, word: &DocxWord) -> Result<f32> {
        let key = (word.text.clone(), word.bold, word.italic);
        if !self.unicode_cache.contains_key(&key) {
            let font_key = format!("PBDocxUni{}", self.unicode_cache.len());
            let (type0_id, fb) = crate::fonts::build_unicode_fallback_font_obj(
                &mut self.doc,
                &[word.text.as_str()],
                None,
                word.bold,
                word.italic,
                font_key,
            )?;
            self.unicode_cache.insert(key.clone(), (type0_id, fb));
        }
        let (_, fb) = &self.unicode_cache[&key];
        Ok(fb.line_widths_1000.first().copied().unwrap_or(0.0) / 1000.0 * word.size)
    }

    fn draw_word(&mut self, word: &DocxWord, x: f32, baseline: f32) {
        self.draw_phrase(&word.text, word, x, baseline, 0.0);
    }

    /// Draw a run of same-style words as one text object so the spaces
    /// between words are real glyphs and extraction keeps boundaries.
    /// `word_spacing` is extra points per space (justified lines).
    fn draw_phrase(
        &mut self,
        text: &str,
        style: &DocxWord,
        x: f32,
        baseline: f32,
        word_spacing: f32,
    ) {
        let owned;
        let word = if text == style.text {
            style
        } else {
            owned = DocxWord {
                text: text.to_string(),
                ..style.clone()
            };
            &owned
        };
        let (r, g, b) = word.color.unwrap_or((0.1, 0.1, 0.12));
        if Self::needs_unicode(word) {
            let key = (word.text.clone(), word.bold, word.italic);
            if self.unicode_word(word).is_err() {
                return;
            }
            let (type0_id, fb) = self.unicode_cache[&key].clone();
            let font_key = fb.font_key.clone();
            let glyphs: Vec<(u16, f32)> = fb
                .lines
                .first()
                .map(|line| line.iter().map(|sg| (sg.cid, sg.x_offset_1000)).collect())
                .unwrap_or_default();
            let page = self.page_mut();
            page.fonts.insert(font_key.clone(), type0_id);
            page.ops.push(Operation::new("BT", vec![]));
            page.ops
                .push(Operation::new("rg", vec![r.into(), g.into(), b.into()]));
            page.ops.push(Operation::new(
                "Tf",
                vec![Object::Name(font_key.into_bytes()), word.size.into()],
            ));
            for (cid, x_off) in glyphs {
                let gx = x + x_off / 1000.0 * word.size;
                page.ops.push(Operation::new(
                    "Tm",
                    vec![
                        1.0.into(),
                        0.0.into(),
                        0.0.into(),
                        1.0.into(),
                        gx.into(),
                        baseline.into(),
                    ],
                ));
                page.ops.push(Operation::new(
                    "Tj",
                    vec![Object::String(
                        cid.to_be_bytes().to_vec(),
                        lopdf::StringFormat::Hexadecimal,
                    )],
                ));
            }
            page.ops.push(Operation::new("ET", vec![]));
        } else {
            let font_key = match (word.family, word.bold, word.italic) {
                (DocxFamily::Serif, true, true) => "F8",
                (DocxFamily::Serif, true, false) => "F6",
                (DocxFamily::Serif, false, true) => "F7",
                (DocxFamily::Serif, false, false) => "F5",
                (DocxFamily::Mono, true, true) => "F12",
                (DocxFamily::Mono, true, false) => "F10",
                (DocxFamily::Mono, false, true) => "F11",
                (DocxFamily::Mono, false, false) => "F9",
                (DocxFamily::Sans, true, true) => "F4",
                (DocxFamily::Sans, true, false) => "F2",
                (DocxFamily::Sans, false, true) => "F3",
                (DocxFamily::Sans, false, false) => "F1",
            };
            let page = self.page_mut();
            page.ops.push(Operation::new("BT", vec![]));
            page.ops
                .push(Operation::new("rg", vec![r.into(), g.into(), b.into()]));
            page.ops.push(Operation::new(
                "Tf",
                vec![font_key.into(), word.size.into()],
            ));
            if word_spacing > 0.0 {
                page.ops
                    .push(Operation::new("Tw", vec![word_spacing.into()]));
            }
            page.ops.push(Operation::new(
                "Tm",
                vec![
                    1.0.into(),
                    0.0.into(),
                    0.0.into(),
                    1.0.into(),
                    x.into(),
                    baseline.into(),
                ],
            ));
            page.ops
                .push(Operation::new("Tj", vec![winansi(word.text.clone())]));
            page.ops.push(Operation::new("ET", vec![]));
        }
    }

    /// Wrap words into visual lines for `width`. RTL paragraphs reverse
    /// each line's word order so the first logical word sits at the right.
    fn wrap_words(
        &mut self,
        words: &[DocxWord],
        width: f32,
        rtl: bool,
        first_width: f32,
    ) -> Vec<Vec<(DocxWord, f32)>> {
        let mut lines: Vec<Vec<(DocxWord, f32)>> = Vec::new();
        let mut line: Vec<(DocxWord, f32)> = Vec::new();
        let mut line_w = 0.0f32;
        let mut avail = first_width.max(40.0);
        for word in words {
            if word.line_break || word.page_break {
                lines.push(std::mem::take(&mut line));
                line_w = 0.0;
                avail = width.max(40.0);
                continue;
            }
            let w = self.word_width(word);
            let space = if line.is_empty() {
                0.0
            } else {
                word.size * 0.28
            };
            if !line.is_empty() && line_w + space + w > avail {
                lines.push(std::mem::take(&mut line));
                line_w = 0.0;
                avail = width.max(40.0);
            }
            let space = if line.is_empty() {
                0.0
            } else {
                word.size * 0.28
            };
            line_w += space + w;
            line.push((word.clone(), w));
        }
        if !line.is_empty() || lines.is_empty() {
            lines.push(line);
        }
        if rtl {
            for line in &mut lines {
                line.reverse();
            }
        }
        lines
    }

    /// Draw one wrapped line inside [x, x+width] at `baseline`.
    fn draw_line(
        &mut self,
        line: &[(DocxWord, f32)],
        x: f32,
        width: f32,
        baseline: f32,
        layout: LineLayout,
    ) {
        if line.is_empty() {
            return;
        }
        let LineLayout {
            align,
            rtl,
            justify,
        } = layout;
        let spaces: f32 = line.iter().skip(1).map(|(w, _)| w.size * 0.28).sum();
        let total: f32 = line.iter().map(|(_, w)| *w).sum::<f32>() + spaces;
        let extra = (width - total).max(0.0);
        let gap_extra = if justify && align == DocxAlign::Justify && line.len() > 1 {
            extra / (line.len() - 1) as f32
        } else {
            0.0
        };
        let mut cx = match align {
            DocxAlign::Center => x + extra / 2.0,
            DocxAlign::Right => x + extra,
            DocxAlign::Left => x,
            DocxAlign::Justify => {
                if justify {
                    x
                } else if rtl {
                    x + extra
                } else {
                    x
                }
            }
        };
        // Group consecutive same-style words into one phrase per text
        // object; justified spacing rides on the Tw operator (WinAnsi)
        // or on the gap between phrases.
        let mut i = 0;
        while i < line.len() {
            let (first, _) = &line[i];
            let mut j = i + 1;
            while j < line.len() && !Self::needs_unicode(first) {
                // Unicode (RTL) words stay single: the line is already
                // in visual order, and shaping a joined phrase would
                // reverse it a second time.
                let (w, _) = &line[j];
                if w.bold == first.bold
                    && w.italic == first.italic
                    && (w.size - first.size).abs() < 0.01
                    && w.color == first.color
                    && w.family == first.family
                    && w.underline == first.underline
                    && w.strike == first.strike
                    && w.highlight == first.highlight
                    && w.link == first.link
                    && Self::needs_unicode(w) == Self::needs_unicode(first)
                {
                    j += 1;
                } else {
                    break;
                }
            }
            if i > 0 {
                cx += first.size * 0.28 + gap_extra;
            }
            let phrase: Vec<&str> = line[i..j].iter().map(|(w, _)| w.text.as_str()).collect();
            let phrase_text = phrase.join(" ");
            let seg_spaces = (j - i - 1) as f32;
            let tw = if gap_extra > 0.0 && !Self::needs_unicode(first) {
                gap_extra
            } else {
                0.0
            };
            let seg_w: f32 = line[i..j].iter().map(|(_, w)| *w).sum::<f32>()
                + seg_spaces * first.size * 0.28
                + if tw > 0.0 {
                    seg_spaces * gap_extra
                } else {
                    0.0
                };
            // Highlight/shading behind the text, then the text, then
            // underline/strike rules and the link annotation rect.
            if let Some((r, g, b)) = first.highlight {
                let page = self.page_mut();
                page.ops
                    .push(Operation::new("rg", vec![r.into(), g.into(), b.into()]));
                page.ops.push(Operation::new(
                    "re",
                    vec![
                        (cx - 1.0).into(),
                        (baseline - first.size * 0.22).into(),
                        (seg_w + 2.0).into(),
                        (first.size * 1.18).into(),
                    ],
                ));
                page.ops.push(Operation::new("f", vec![]));
            }
            self.draw_phrase(&phrase_text, first, cx, baseline, tw);
            for (on, dy) in [
                (first.underline, -first.size * 0.14),
                (first.strike, first.size * 0.32),
            ] {
                if on {
                    let (r, g, b) = first.color.unwrap_or((0.1, 0.1, 0.12));
                    let page = self.page_mut();
                    page.ops
                        .push(Operation::new("RG", vec![r.into(), g.into(), b.into()]));
                    page.ops.push(Operation::new(
                        "w",
                        vec![(first.size * 0.06).max(0.5).into()],
                    ));
                    page.ops
                        .push(Operation::new("m", vec![cx.into(), (baseline + dy).into()]));
                    page.ops.push(Operation::new(
                        "l",
                        vec![(cx + seg_w).into(), (baseline + dy).into()],
                    ));
                    page.ops.push(Operation::new("S", vec![]));
                }
            }
            if let Some(link) = &first.link {
                let rect = [
                    cx,
                    baseline - first.size * 0.25,
                    cx + seg_w,
                    baseline + first.size * 0.95,
                ];
                self.page_mut().links.push(DocxLinkAnnot {
                    rect,
                    link: link.clone(),
                });
            }
            cx += seg_w;
            i = j;
        }
    }

    fn list_marker(&mut self, num_id: u32, level: u8, size: f32) -> DocxWord {
        let (fmt, template) = self
            .numbering
            .get(&num_id)
            .and_then(|levels| levels.get(&level).or_else(|| levels.get(&0)))
            .cloned()
            .unwrap_or_else(|| ("bullet".into(), String::new()));
        let text = if fmt == "bullet" || fmt == "none" {
            if template.trim().is_empty() {
                "\u{2022}".to_string()
            } else {
                template.clone()
            }
        } else {
            let n = {
                let counter = self.counters.entry((num_id, level)).or_insert(0);
                *counter += 1;
                *counter
            };
            // Restart deeper levels under this one.
            self.counters
                .retain(|(id, lvl), _| !(*id == num_id && *lvl > level));
            if template.contains('%') {
                let mut out = template.clone();
                for lvl in 0..=level {
                    let value = if lvl == level {
                        n
                    } else {
                        *self.counters.get(&(num_id, lvl)).unwrap_or(&1)
                    };
                    out = out.replace(
                        &format!("%{}", u16::from(lvl) + 1),
                        &format_list_number(&fmt, value),
                    );
                }
                out
            } else {
                format!("{}.", format_list_number(&fmt, n))
            }
        };
        DocxWord::plain(text, size)
    }

    fn render_paragraph(&mut self, para: &DocxParagraph) {
        if para.page_break_before && self.y < self.page_h - self.margin_top - 1.0 {
            self.new_page();
        }
        if self.draw_page.is_none() {
            let index = self.pages.len().saturating_sub(1);
            for name in &para.bookmarks {
                self.bookmarks.entry(name.clone()).or_insert(index);
            }
            // Explicit page breaks split the paragraph across pages.
            if para.words.iter().any(|w| w.page_break) {
                let mut segment = para.clone();
                segment.bookmarks.clear();
                segment.section_break = None;
                let mut first = true;
                for chunk in para.words.split(|w| w.page_break) {
                    if !first {
                        self.new_page();
                    }
                    first = false;
                    segment.words = chunk.to_vec();
                    segment.page_break_before = false;
                    if !segment.words.is_empty() || !segment.images.is_empty() {
                        self.render_paragraph(&segment);
                    }
                }
                self.apply_section_break(para);
                return;
            }
        }
        // Footnotes referenced here: reserve their height at the foot of
        // this page (moving to a fresh page when they cannot fit) and
        // append superscript-style markers to the paragraph.
        let owned;
        let para = if para.footnotes.is_empty() && self.draw_page.is_none() {
            para
        } else {
            let index = self.draw_page.unwrap_or(self.pages.len().saturating_sub(1));
            let mut evaluated = self.eval_fields(para, index);
            if self.draw_page.is_none() && !para.footnotes.is_empty() {
                let mut heights: Vec<(i64, f32)> = Vec::new();
                for id in &para.footnotes {
                    if let Some(note) = self.footnotes.get(id) {
                        let chars: usize = note
                            .iter()
                            .flat_map(|p| &p.words)
                            .map(|w| w.text.chars().count() + 1)
                            .sum();
                        let lines = (chars as f32 * 4.6 / self.content_width().max(60.0))
                            .ceil()
                            .max(1.0);
                        heights.push((*id, lines * 12.0 + 4.0));
                    }
                }
                let needed: f32 = heights.iter().map(|(_, h)| *h).sum::<f32>()
                    + if self.footnote_reserve() == 0.0 && !heights.is_empty() {
                        16.0
                    } else {
                        0.0
                    };
                if needed > 0.0
                    && self.y - 20.0 < self.margin_bottom + self.footnote_reserve() + needed
                    && self.y < self.page_h - self.margin_top - 1.0
                {
                    self.new_page();
                }
                let size = evaluated.words.first().map(|w| w.size).unwrap_or(10.5);
                for (id, height) in heights {
                    self.footnote_counter += 1;
                    let number = self.footnote_counter;
                    if let Some(page_notes) = self.page_footnotes.last_mut() {
                        page_notes.push((number, id, height));
                    }
                    evaluated
                        .words
                        .push(DocxWord::plain(number.to_string(), (size * 0.72).max(7.0)));
                }
            }
            owned = evaluated;
            &owned
        };
        let size = para
            .words
            .first()
            .map(|w| w.size)
            .unwrap_or_else(|| para.heading.map(heading_size).unwrap_or(10.5));
        let leading = size * 1.42 * para.line_spacing;
        let space_before = if para.heading.is_some() && para.space_before == 0.0 {
            size * 0.7
        } else {
            para.space_before
        };
        let space_after = if para.space_after == 0.0 {
            size * 0.55
        } else {
            para.space_after
        };
        self.y -= space_before;

        if !para.words.is_empty() {
            let list_indent = para
                .list
                .map(|(_, level)| 18.0 + level as f32 * 18.0)
                .unwrap_or(0.0);
            let x0 = self.margin_left + para.indent_left + list_indent;
            let width = (self.content_width() - para.indent_left - para.indent_right - list_indent)
                .max(60.0);
            let first_width = (width - para.first_line_indent).max(60.0);
            let align = para.align.unwrap_or(if para.rtl {
                DocxAlign::Right
            } else {
                DocxAlign::Left
            });
            let lines = self.wrap_words(&para.words, width, para.rtl, first_width);
            let marker = para
                .list
                .map(|(num_id, level)| self.list_marker(num_id, level, size));
            let line_count = lines.len();
            for (i, line) in lines.into_iter().enumerate() {
                self.ensure_space(leading);
                let baseline = self.y - size;
                let line_x = if i == 0 {
                    x0 + para.first_line_indent.max(0.0)
                } else {
                    x0
                };
                let line_width = if i == 0 { first_width } else { width };
                if i == 0
                    && let Some(marker) = &marker
                {
                    let mw = self.word_width(marker);
                    let marker_x = if para.rtl {
                        x0 + width + 4.0
                    } else {
                        (x0 - mw - 6.0).max(self.margin_left)
                    };
                    self.draw_word(marker, marker_x, baseline);
                }
                self.draw_line(
                    &line,
                    line_x,
                    line_width,
                    baseline,
                    LineLayout {
                        align,
                        rtl: para.rtl,
                        justify: i + 1 < line_count,
                    },
                );
                self.y -= leading;
            }
        }

        for image in &para.images {
            self.render_image(image, para.align, para.rtl);
        }
        self.y -= space_after;
        self.apply_section_break(para);
    }

    /// Section end (sectPr inside pPr): nextPage/oddPage/evenPage start
    /// a fresh page; continuous and column breaks do not.
    fn apply_section_break(&mut self, para: &DocxParagraph) {
        if self.draw_page.is_some() {
            return;
        }
        let Some(kind) = para.section_break.as_deref() else {
            return;
        };
        let at_top = self.y >= self.page_h - self.margin_top - 1.0;
        match kind {
            "nextPage" if !at_top => self.new_page(),
            "oddPage" | "evenPage" => {
                if !at_top {
                    self.new_page();
                }
                let display = self.display_page(self.pages.len().saturating_sub(1));
                let want_odd = kind == "oddPage";
                if (display % 2 == 1) != want_odd {
                    self.new_page();
                }
            }
            _ => {}
        }
    }

    fn image_object(&mut self, rel_id: &str) -> Option<(lopdf::ObjectId, u32, u32)> {
        let path = self.rels.get(rel_id)?.clone();
        if let Some(cached) = self.image_cache.get(&path) {
            return *cached;
        }
        let result = (|| {
            let bytes = self.media.get(&path)?;
            let dyn_img = image::ImageReader::new(std::io::Cursor::new(bytes.clone()))
                .with_guessed_format()
                .ok()?
                .decode()
                .ok()?;
            let rgb = dyn_img.to_rgb8();
            let (w_px, h_px) = (rgb.width(), rgb.height());
            let mut jpeg_bytes = Vec::new();
            let mut enc = JpegEncoder::new_with_quality(&mut jpeg_bytes, 88);
            enc.encode(&rgb, w_px, h_px, ColorType::Rgb8.into()).ok()?;
            let img_dict = dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => w_px as i64,
                "Height" => h_px as i64,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8,
                "Filter" => "DCTDecode",
            };
            let img_id = self.doc.add_object(Stream::new(img_dict, jpeg_bytes));
            Some((img_id, w_px, h_px))
        })();
        self.image_cache.insert(path, result);
        result
    }

    fn render_image(&mut self, image: &DocxImageRef, align: Option<DocxAlign>, rtl: bool) {
        let Some((img_id, w_px, h_px)) = self.image_object(&image.rel_id) else {
            return;
        };
        let max_w = self.content_width();
        let (mut draw_w, mut draw_h) = image
            .size_pt
            .unwrap_or((w_px as f32 * 0.75, h_px as f32 * 0.75));
        if draw_w > max_w {
            draw_h *= max_w / draw_w;
            draw_w = max_w;
        }
        let max_h = self.page_h - self.margin_top - self.margin_bottom;
        if draw_h > max_h {
            draw_w *= max_h / draw_h;
            draw_h = max_h;
        }
        self.ensure_space(draw_h + 6.0);
        let x = match align {
            Some(DocxAlign::Center) => self.margin_left + (max_w - draw_w) / 2.0,
            Some(DocxAlign::Right) => self.margin_left + max_w - draw_w,
            _ if rtl => self.margin_left + max_w - draw_w,
            _ => self.margin_left,
        };
        let bottom = self.y - draw_h;
        let img_name = format!("Im{}", img_id.0);
        let page = self.page_mut();
        page.xobjects.insert(img_name.clone(), img_id);
        page.ops.push(Operation::new("q", vec![]));
        page.ops.push(Operation::new(
            "cm",
            vec![
                draw_w.into(),
                0.into(),
                0.into(),
                draw_h.into(),
                x.into(),
                bottom.into(),
            ],
        ));
        page.ops.push(Operation::new(
            "Do",
            vec![Object::Name(img_name.into_bytes())],
        ));
        page.ops.push(Operation::new("Q", vec![]));
        self.y = bottom - 6.0;
    }

    fn render_table(&mut self, table: &DocxTable) {
        if table.rows.is_empty() {
            return;
        }
        let total: f32 = table.col_widths_pt.iter().sum();
        let avail = self.content_width();
        let scale = if total > 0.0 { avail / total } else { 1.0 };
        let mut col_widths: Vec<f32> = table
            .col_widths_pt
            .iter()
            .map(|w| (w * scale).max(24.0))
            .collect();
        // Re-normalise after the minimum-width clamp.
        let sum: f32 = col_widths.iter().sum();
        if sum > avail {
            for w in &mut col_widths {
                *w *= avail / sum;
            }
        }
        let x_start = self.margin_left;
        self.y -= 4.0;

        for row in &table.rows {
            // Lay out every cell first so the row height is known.
            struct CellLine {
                words: Vec<(DocxWord, f32)>,
                layout: LineLayout,
                size: f32,
                leading: f32,
            }
            struct CellLayout {
                x: f32,
                width: f32,
                shade: Option<(f32, f32, f32)>,
                lines: Vec<CellLine>,
            }
            let mut layouts: Vec<CellLayout> = Vec::new();
            let mut col = 0usize;
            let mut row_height = 0.0f32;
            for cell in row {
                let span = cell
                    .grid_span
                    .min(col_widths.len().saturating_sub(col).max(1));
                let width: f32 = col_widths
                    .iter()
                    .skip(col)
                    .take(span)
                    .sum::<f32>()
                    .max(24.0);
                let offset: f32 = col_widths.iter().take(col).sum();
                // bidiVisual tables lay the first column at the right.
                let x = if table.rtl {
                    x_start + avail - offset - width
                } else {
                    x_start + offset
                };
                col += span;
                let inner = (width - 10.0).max(30.0);
                let mut lines = Vec::new();
                let mut cell_height = 8.0f32;
                for para in &cell.paragraphs {
                    if para.words.is_empty() {
                        continue;
                    }
                    let size = para.words.first().map(|w| w.size).unwrap_or(10.5);
                    let leading = size * 1.35 * para.line_spacing;
                    let align = para.align.unwrap_or(if para.rtl {
                        DocxAlign::Right
                    } else {
                        DocxAlign::Left
                    });
                    let wrapped = self.wrap_words(&para.words, inner, para.rtl, inner);
                    let count = wrapped.len();
                    for (i, line) in wrapped.into_iter().enumerate() {
                        cell_height += leading;
                        lines.push(CellLine {
                            words: line,
                            layout: LineLayout {
                                align,
                                rtl: para.rtl,
                                justify: i + 1 < count,
                            },
                            size,
                            leading,
                        });
                    }
                }
                row_height = row_height.max(cell_height.max(18.0));
                layouts.push(CellLayout {
                    x,
                    width,
                    shade: cell.shade,
                    lines,
                });
            }
            self.ensure_space(row_height);
            let row_top = self.y;
            let row_bottom = row_top - row_height;
            for layout in &layouts {
                if let Some((r, g, b)) = layout.shade {
                    let page = self.page_mut();
                    page.ops
                        .push(Operation::new("rg", vec![r.into(), g.into(), b.into()]));
                    page.ops.push(Operation::new(
                        "re",
                        vec![
                            layout.x.into(),
                            row_bottom.into(),
                            layout.width.into(),
                            row_height.into(),
                        ],
                    ));
                    page.ops.push(Operation::new("f", vec![]));
                }
                let page = self.page_mut();
                page.ops.push(Operation::new(
                    "RG",
                    vec![0.45.into(), 0.47.into(), 0.52.into()],
                ));
                page.ops.push(Operation::new("w", vec![0.6.into()]));
                page.ops.push(Operation::new(
                    "re",
                    vec![
                        layout.x.into(),
                        row_bottom.into(),
                        layout.width.into(),
                        row_height.into(),
                    ],
                ));
                page.ops.push(Operation::new("S", vec![]));
            }
            for layout in layouts {
                let mut cy = row_top - 4.0;
                for cell_line in &layout.lines {
                    let baseline = cy - cell_line.size;
                    self.draw_line(
                        &cell_line.words,
                        layout.x + 5.0,
                        (layout.width - 10.0).max(30.0),
                        baseline,
                        cell_line.layout,
                    );
                    cy -= cell_line.leading;
                }
            }
            self.y = row_bottom;
        }
        self.y -= 8.0;
    }

    fn pick_part(
        parts: &std::collections::HashMap<String, Vec<DocxBlock>>,
        index: usize,
        title_page: bool,
        even_odd: bool,
    ) -> Option<&Vec<DocxBlock>> {
        if index == 0 && title_page {
            // A missing first-page part falls back to the default one,
            // so page numbers still show when only the header differs.
            return parts.get("first").or_else(|| parts.get("default"));
        }
        if even_odd
            && index % 2 == 1
            && let Some(even) = parts.get("even")
        {
            return Some(even);
        }
        parts.get("default")
    }

    /// Draw headers, footers, and footnotes on every page once the
    /// total page count (NUMPAGES) is known.
    fn draw_page_furniture(&mut self) {
        let total = self.pages.len();
        if self.total_pages_hint.is_none() {
            self.total_pages_hint = Some(total as u32);
        }
        for index in 0..total {
            self.draw_page = Some(index);
            if let Some(blocks) =
                Self::pick_part(&self.headers, index, self.title_page, self.even_odd).cloned()
            {
                self.y = self.page_h - self.header_margin;
                for block in &blocks {
                    match block {
                        DocxBlock::Paragraph(para) => self.render_paragraph(para),
                        DocxBlock::Table(table) => self.render_table(table),
                    }
                }
            }
            if let Some(blocks) =
                Self::pick_part(&self.footers, index, self.title_page, self.even_odd).cloned()
            {
                // Estimate footer height so it sits above the footer margin.
                let lines: usize = blocks
                    .iter()
                    .map(|b| match b {
                        DocxBlock::Paragraph(p) => {
                            let chars: usize =
                                p.words.iter().map(|w| w.text.chars().count() + 1).sum();
                            ((chars as f32 * 5.2 / self.content_width().max(60.0)).ceil() as usize)
                                .max(1)
                        }
                        DocxBlock::Table(t) => t.rows.len(),
                    })
                    .sum();
                self.y = self.footer_margin + lines as f32 * 15.0 + 6.0;
                for block in &blocks {
                    match block {
                        DocxBlock::Paragraph(para) => self.render_paragraph(para),
                        DocxBlock::Table(table) => self.render_table(table),
                    }
                }
            }
            // Footnotes at the foot of their reference page.
            let notes = self.page_footnotes.get(index).cloned().unwrap_or_default();
            if !notes.is_empty() {
                let reserve: f32 = notes.iter().map(|(_, _, h)| *h).sum();
                let top = self.margin_bottom + reserve + 10.0;
                let margin_left = self.margin_left;
                let page = self.page_mut();
                page.ops.push(Operation::new(
                    "RG",
                    vec![0.45.into(), 0.47.into(), 0.52.into()],
                ));
                page.ops.push(Operation::new("w", vec![0.6.into()]));
                page.ops
                    .push(Operation::new("m", vec![margin_left.into(), top.into()]));
                page.ops.push(Operation::new(
                    "l",
                    vec![(margin_left + 110.0).into(), top.into()],
                ));
                page.ops.push(Operation::new("S", vec![]));
                self.y = top - 4.0;
                for (number, id, _) in &notes {
                    if let Some(paragraphs) = self.footnotes.get(id).cloned() {
                        for (i, para) in paragraphs.iter().enumerate() {
                            let mut note_para = para.clone();
                            for word in &mut note_para.words {
                                word.size = word.size.min(9.0);
                            }
                            if i == 0 {
                                note_para
                                    .words
                                    .insert(0, DocxWord::plain(format!("{number}."), 9.0));
                            }
                            note_para.space_before = 0.0;
                            note_para.space_after = 2.0;
                            self.render_paragraph(&note_para);
                        }
                    }
                }
            }
        }
        self.draw_page = None;
    }

    fn finish(mut self, input: &Path, output: &Path) -> Result<u32> {
        if self.pages.is_empty() {
            self.new_page();
        }
        self.draw_page_furniture();
        let page_count = self.pages.len() as u32;
        let page_ids: Vec<lopdf::ObjectId> = (0..self.pages.len())
            .map(|_| self.doc.new_object_id())
            .collect();
        let bookmarks = self.bookmarks.clone();
        let mut kids = Vec::with_capacity(self.pages.len());
        for (page_index, page) in self.pages.into_iter().enumerate() {
            let content = Content {
                operations: page.ops,
            };
            let content_id = self
                .doc
                .add_object(Stream::new(dictionary! {}, content.encode()?));
            let mut font_dict = lopdf::Dictionary::new();
            for (name, id) in page.fonts {
                font_dict.set(name.as_bytes(), Object::Reference(id));
            }
            let mut resources = dictionary! { "Font" => font_dict };
            if !page.xobjects.is_empty() {
                let mut xo = lopdf::Dictionary::new();
                for (name, id) in page.xobjects {
                    xo.set(name.as_bytes(), Object::Reference(id));
                }
                resources.set("XObject", xo);
            }
            let mut annot_ids = Vec::new();
            for annot in &page.links {
                let action = match &annot.link {
                    DocxLink::External(url) => dictionary! {
                        "S" => "URI",
                        "URI" => Object::string_literal(url.clone()),
                    },
                    DocxLink::Internal(name) => {
                        let Some(&target) = bookmarks.get(name) else {
                            continue;
                        };
                        let Some(&target_id) = page_ids.get(target) else {
                            continue;
                        };
                        dictionary! {
                            "S" => "GoTo",
                            "D" => vec![
                                Object::Reference(target_id),
                                Object::Name(b"Fit".to_vec()),
                            ],
                        }
                    }
                };
                let annot_id = self.doc.add_object(dictionary! {
                    "Type" => "Annot",
                    "Subtype" => "Link",
                    "Rect" => annot.rect.iter().map(|v| Object::from(*v)).collect::<Vec<_>>(),
                    "Border" => vec![0.into(), 0.into(), 0.into()],
                    "A" => action,
                });
                annot_ids.push(Object::Reference(annot_id));
            }
            let page_id = page_ids[page_index];
            let mut page_dict = dictionary! {
                "Type" => "Page",
                "Parent" => self.pages_id,
                "MediaBox" => vec![0.into(), 0.into(), self.page_w.into(), self.page_h.into()],
                "Resources" => resources,
                "Contents" => content_id,
            };
            if !annot_ids.is_empty() {
                page_dict.set("Annots", annot_ids);
            }
            self.doc
                .objects
                .insert(page_id, Object::Dictionary(page_dict));
            kids.push(Object::Reference(page_id));
        }
        self.doc.objects.insert(
            self.pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Count" => page_count as i64,
                "Kids" => kids,
            }),
        );
        let title = input
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "Word Document".to_string());
        let title_obj = if title.is_ascii() {
            lopdf::text_string(&title)
        } else {
            let mut bytes = Vec::with_capacity(2 + title.len() * 2);
            bytes.extend_from_slice(&[0xFE, 0xFF]);
            for u in title.encode_utf16() {
                bytes.extend_from_slice(&u.to_be_bytes());
            }
            Object::String(bytes, lopdf::StringFormat::Hexadecimal)
        };
        let info_id = self.doc.add_object(dictionary! {
            "Title" => title_obj,
            "Creator" => Object::string_literal("Paperbat"),
        });
        let catalog_id = self.doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => self.pages_id,
        });
        self.doc.trailer.set("Root", catalog_id);
        self.doc.trailer.set("Info", info_id);
        crate::save_doc_atomic(&mut self.doc, output)?;
        Ok(page_count)
    }
}

fn read_docx_entry(
    archive: &mut zip::ZipArchive<std::fs::File>,
    name: &str,
    cap: u64,
) -> Option<Vec<u8>> {
    use std::io::Read;
    let entry = archive.by_name(name).ok()?;
    let mut buf = Vec::new();
    entry
        .take(cap.saturating_add(1))
        .read_to_end(&mut buf)
        .ok()?;
    if (buf.len() as u64) > cap {
        return None;
    }
    Some(buf)
}

/// Convert a Microsoft Word `.docx` document into a multi-page selectable
/// PDF (100% pure Rust). Headings, lists, alignment, RTL paragraphs,
/// simple tables, embedded images, headers/footers with PAGE/NUMPAGES
/// fields, footnotes, hyperlinks, style/theme colours, highlight,
/// standard font families, and explicit page/section breaks are
/// carried over; everything is
/// read in memory with size caps (zero disk extraction).
pub fn docx_to_pdf(input: &Path, output: &Path) -> Result<u32> {
    let (pages, has_numpages) = docx_to_pdf_inner(input, output, None)?;
    if !has_numpages {
        return Ok(pages);
    }
    // Second pass with the known total so NUMPAGES is exact everywhere.
    docx_to_pdf_inner(input, output, Some(pages)).map(|(pages, _)| pages)
}

fn docx_to_pdf_inner(
    input: &Path,
    output: &Path,
    total_pages_hint: Option<u32>,
) -> Result<(u32, bool)> {
    let file = std::fs::File::open(input)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let document_xml = read_docx_entry(&mut archive, "word/document.xml", MAX_DOCX_XML_BYTES)
        .ok_or_else(|| {
            PdfError::InvalidInput("Not a valid .docx archive (missing word/document.xml)".into())
        })?;
    let document_xml = String::from_utf8_lossy(&document_xml).into_owned();
    let theme = read_docx_entry(&mut archive, "word/theme/theme1.xml", MAX_DOCX_XML_BYTES)
        .map(|b| parse_docx_theme(&String::from_utf8_lossy(&b)))
        .unwrap_or_default();
    let styles = read_docx_entry(&mut archive, "word/styles.xml", MAX_DOCX_XML_BYTES)
        .map(|b| parse_docx_styles(&String::from_utf8_lossy(&b), &theme))
        .unwrap_or_default();
    let numbering = read_docx_entry(&mut archive, "word/numbering.xml", MAX_DOCX_XML_BYTES)
        .map(|b| parse_docx_numbering(&String::from_utf8_lossy(&b)))
        .unwrap_or_default();
    let rels = read_docx_entry(
        &mut archive,
        "word/_rels/document.xml.rels",
        MAX_DOCX_XML_BYTES,
    )
    .map(|b| parse_docx_rels(&String::from_utf8_lossy(&b)))
    .unwrap_or_default();
    let ctx = DocxParseCtx {
        styles,
        theme,
        rels: rels.clone(),
    };
    let mut media: std::collections::HashMap<String, Vec<u8>> = std::collections::HashMap::new();
    let media_names: Vec<String> = archive
        .file_names()
        .filter_map(|n| n.ok())
        .filter(|n| n.starts_with("word/media/") && !n.ends_with('/'))
        .map(|n| n.into_owned())
        .collect();
    let mut total_media_bytes: u64 = 0;
    for name in media_names.into_iter().take(256) {
        let remaining = MAX_DOCX_TOTAL_MEDIA_BYTES.saturating_sub(total_media_bytes);
        if remaining == 0 {
            break;
        }
        let cap = MAX_DOCX_MEDIA_BYTES.min(remaining);
        if let Some(bytes) = read_docx_entry(&mut archive, &name, cap) {
            total_media_bytes = total_media_bytes.saturating_add(bytes.len() as u64);
            media.insert(name, bytes);
        }
    }

    let section = parse_docx_section(&document_xml);
    let blocks = parse_docx_blocks(&document_xml, &ctx);
    let even_odd = read_docx_entry(&mut archive, "word/settings.xml", MAX_DOCX_XML_BYTES)
        .map(|b| xml_flag(&String::from_utf8_lossy(&b), "w:evenAndOddHeaders"))
        .unwrap_or(false);
    // Header/footer parts via section references + document rels.
    let load_parts = |archive: &mut zip::ZipArchive<std::fs::File>,
                      refs: &[(String, String)]|
     -> std::collections::HashMap<String, Vec<DocxBlock>> {
        let mut parts = std::collections::HashMap::new();
        for (kind, rel_id) in refs {
            if let Some(path) = rels.get(rel_id)
                && let Some(bytes) = read_docx_entry(archive, path, MAX_DOCX_XML_BYTES)
            {
                let xml = String::from_utf8_lossy(&bytes).into_owned();
                parts.insert(kind.clone(), parse_docx_blocks(&xml, &ctx));
            }
        }
        parts
    };
    let headers = load_parts(&mut archive, &section.header_refs);
    let footers = load_parts(&mut archive, &section.footer_refs);
    let footnotes = read_docx_entry(&mut archive, "word/footnotes.xml", MAX_DOCX_XML_BYTES)
        .map(|b| parse_docx_footnotes(&String::from_utf8_lossy(&b), &ctx))
        .unwrap_or_default();
    // NUMPAGES anywhere needs the total before rendering: two passes.
    let has_numpages = {
        fn blocks_have(blocks: &[DocxBlock]) -> bool {
            blocks.iter().any(|b| match b {
                DocxBlock::Paragraph(p) => {
                    p.words.iter().any(|w| w.field == Some(DocxField::NumPages))
                }
                DocxBlock::Table(t) => t.rows.iter().flatten().any(|c| {
                    c.paragraphs
                        .iter()
                        .any(|p| p.words.iter().any(|w| w.field == Some(DocxField::NumPages)))
                }),
            })
        }
        blocks_have(&blocks)
            || headers.values().any(|b| blocks_have(b))
            || footers.values().any(|b| blocks_have(b))
    };

    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let mut base_fonts = std::collections::BTreeMap::new();
    for (key, base) in [
        ("F1", "Helvetica"),
        ("F2", "Helvetica-Bold"),
        ("F3", "Helvetica-Oblique"),
        ("F4", "Helvetica-BoldOblique"),
        ("F5", "Times-Roman"),
        ("F6", "Times-Bold"),
        ("F7", "Times-Italic"),
        ("F8", "Times-BoldItalic"),
        ("F9", "Courier"),
        ("F10", "Courier-Bold"),
        ("F11", "Courier-Oblique"),
        ("F12", "Courier-BoldOblique"),
    ] {
        let id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => base, "Encoding" => "WinAnsiEncoding",
        });
        base_fonts.insert(key.to_string(), id);
    }

    let (page_w, page_h) = (section.page_w, section.page_h);
    let mut renderer = DocxRenderer {
        doc,
        pages_id,
        page_w,
        page_h,
        margin_top: section.margin_top,
        margin_bottom: section.margin_bottom,
        margin_left: section.margin_left,
        margin_right: section.margin_right,
        pages: Vec::new(),
        y: page_h - section.margin_top,
        base_fonts,
        unicode_cache: std::collections::HashMap::new(),
        image_cache: std::collections::HashMap::new(),
        media,
        rels,
        numbering,
        counters: std::collections::HashMap::new(),
        headers,
        footers,
        title_page: section.title_page,
        even_odd,
        header_margin: section.header_margin,
        footer_margin: section.footer_margin,
        page_num_start: section.page_num_start.unwrap_or(1),
        page_num_fmt: section.page_num_fmt.clone(),
        footnotes,
        page_footnotes: Vec::new(),
        footnote_counter: 0,
        total_pages_hint,
        draw_page: None,
        bookmarks: std::collections::HashMap::new(),
    };
    renderer.new_page();

    let has_content = blocks.iter().any(|b| match b {
        DocxBlock::Paragraph(p) => !p.words.is_empty() || !p.images.is_empty(),
        DocxBlock::Table(t) => !t.rows.is_empty(),
    });
    if !has_content {
        let empty = DocxParagraph {
            words: ["(Empty", "Word", "document)"]
                .into_iter()
                .map(|t| DocxWord::plain(t.to_string(), 11.0))
                .collect(),
            line_spacing: 1.0,
            ..Default::default()
        };
        renderer.render_paragraph(&empty);
    } else {
        for block in &blocks {
            match block {
                DocxBlock::Paragraph(para) => renderer.render_paragraph(para),
                DocxBlock::Table(table) => renderer.render_table(table),
            }
        }
    }
    let pages = renderer.finish(input, output)?;
    Ok((pages, has_numpages))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_tint_matches_ecma_376_and_safe_link_url_rejects_controls() {
        let mut theme = std::collections::HashMap::new();
        theme.insert("accent1".to_string(), (0.2, 0.4, 0.8));

        let unchanged = rpr_color(
            r#"<w:color w:themeColor="accent1" w:themeTint="FF"/>"#,
            &theme,
        )
        .unwrap();
        assert!((unchanged.0 - 0.2).abs() < 1e-4);
        assert!((unchanged.1 - 0.4).abs() < 1e-4);
        assert!((unchanged.2 - 0.8).abs() < 1e-4);

        let white = rpr_color(
            r#"<w:color w:themeColor="accent1" w:themeTint="00"/>"#,
            &theme,
        )
        .unwrap();
        assert!((white.0 - 1.0).abs() < 1e-4);
        assert!((white.1 - 1.0).abs() < 1e-4);
        assert!((white.2 - 1.0).abs() < 1e-4);

        assert_eq!(
            safe_link_url("https://example.com/ok"),
            Some("https://example.com/ok".to_string())
        );
        assert_eq!(safe_link_url("https://example.com/\r\nbad"), None);
        assert_eq!(safe_link_url("javascript:alert(1)"), None);
    }
}
