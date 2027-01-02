use crate::{PdfError, Result};
use flate2::{Compression, write::ZlibEncoder};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

mod bengali;
pub(crate) use bengali::contains_bengali;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SystemFontFamily {
    pub family: String,
    pub has_bold: bool,
    pub has_italic: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct EmbeddedFontInfo {
    pub font_key: String,
    pub widths_1000: [u16; 256],
}

#[derive(Debug, Clone)]
struct FontFileEntry {
    family: String,
    norm_family: String,
    bold: bool,
    italic: bool,
    path: PathBuf,
}

#[derive(Debug, Clone, Copy)]
struct TableRecord {
    offset: usize,
    length: usize,
}

#[derive(Debug, Clone)]
struct ParsedTtfMetrics {
    ps_name: String,
    units_per_em: u16,
    bbox: [i16; 4],
    ascent: i16,
    descent: i16,
    cap_height: i16,
    italic_angle: f32,
    is_fixed_pitch: bool,
    widths_1000: [u16; 256],
}

const PINNED_FAMILIES: &[&str] = &[
    "Times New Roman",
    "Calibri",
    "Arial",
    "Cambria",
    "Georgia",
    "Segoe UI",
    "Verdana",
    "Tahoma",
    "Garamond",
    "Consolas",
    "Courier New",
    "Trebuchet MS",
    "Palatino Linotype",
];

static SYSTEM_FONT_CACHE: OnceLock<Vec<FontFileEntry>> = OnceLock::new();

fn read_u16_be(data: &[u8], off: usize) -> Option<u16> {
    let bytes = data.get(off..off.checked_add(2)?)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn read_i16_be(data: &[u8], off: usize) -> Option<i16> {
    read_u16_be(data, off).map(|v| v as i16)
}

fn read_u32_be(data: &[u8], off: usize) -> Option<u32> {
    let bytes = data.get(off..off.checked_add(4)?)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn parse_tables(data: &[u8]) -> Option<HashMap<[u8; 4], TableRecord>> {
    if data.len() < 12 {
        return None;
    }
    let sfnt = &data[0..4];
    if sfnt != [0x00, 0x01, 0x00, 0x00] && sfnt != b"true" {
        return None;
    }
    let num_tables = read_u16_be(data, 4)? as usize;
    if num_tables == 0 || num_tables > 256 {
        return None;
    }
    let mut map = HashMap::with_capacity(num_tables);
    for i in 0..num_tables {
        let base = 12 + i * 16;
        let tag_bytes = data.get(base..base + 4)?;
        let tag = [tag_bytes[0], tag_bytes[1], tag_bytes[2], tag_bytes[3]];
        let offset = read_u32_be(data, base + 8)? as usize;
        let length = read_u32_be(data, base + 12)? as usize;
        if offset.checked_add(length)? <= data.len() {
            map.insert(tag, TableRecord { offset, length });
        }
    }
    Some(map)
}

fn decode_name_bytes(platform_id: u16, encoding_id: u16, bytes: &[u8]) -> Option<String> {
    if platform_id == 3 && (encoding_id == 1 || encoding_id == 10 || encoding_id == 0) {
        if !bytes.len().is_multiple_of(2) {
            return None;
        }
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        let s = String::from_utf16_lossy(&units).trim().to_string();
        if !s.is_empty() {
            return Some(s);
        }
    } else if platform_id == 1 && encoding_id == 0 {
        let s: String = bytes
            .iter()
            .filter(|&&b| (0x20..=0x7E).contains(&b))
            .map(|&b| b as char)
            .collect();
        let trimmed = s.trim().to_string();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    None
}

fn read_name_table(data: &[u8], table: TableRecord) -> BTreeMap<u16, String> {
    let mut best: BTreeMap<u16, (u8, String)> = BTreeMap::new();
    let Some(base) = data.get(table.offset..table.offset + table.length) else {
        return BTreeMap::new();
    };
    let Some(count) = read_u16_be(base, 2).map(|v| v as usize) else {
        return BTreeMap::new();
    };
    let Some(str_off) = read_u16_be(base, 4).map(|v| v as usize) else {
        return BTreeMap::new();
    };
    let Some(storage) = base.get(str_off..) else {
        return BTreeMap::new();
    };

    for i in 0..count {
        let rec = 6 + i * 12;
        let (Some(plat), Some(enc), Some(lang), Some(name_id), Some(len), Some(off)) = (
            read_u16_be(base, rec),
            read_u16_be(base, rec + 2),
            read_u16_be(base, rec + 4),
            read_u16_be(base, rec + 6),
            read_u16_be(base, rec + 8).map(|v| v as usize),
            read_u16_be(base, rec + 10).map(|v| v as usize),
        ) else {
            break;
        };
        if !matches!(name_id, 1 | 2 | 4 | 6 | 16 | 17) {
            continue;
        }
        let Some(slice) = storage.get(off..off.saturating_add(len)) else {
            continue;
        };
        let Some(decoded) = decode_name_bytes(plat, enc, slice) else {
            continue;
        };
        // Higher rank is preferred: English Win UTF-16 > other Win UTF-16 > MacRoman
        let rank = if plat == 3 && enc == 1 && lang == 0x0409 {
            3
        } else if plat == 3 && (enc == 1 || enc == 10) {
            2
        } else if plat == 1 && enc == 0 {
            1
        } else {
            0
        };
        if rank == 0 {
            continue;
        }
        let replace = best.get(&name_id).is_none_or(|(prev, _)| rank > *prev);
        if replace {
            best.insert(name_id, (rank, decoded));
        }
    }

    best.into_iter().map(|(k, (_, v))| (k, v)).collect()
}

fn normalize_family_key(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn parse_os2_style(
    data: &[u8],
    tables: &HashMap<[u8; 4], TableRecord>,
) -> (bool, bool, Option<i16>) {
    let Some(t) = tables.get(b"OS/2") else {
        return (false, false, None);
    };
    let Some(os2) = data.get(t.offset..t.offset + t.length) else {
        return (false, false, None);
    };
    let version = read_u16_be(os2, 0).unwrap_or(0);
    let weight = read_u16_be(os2, 4).unwrap_or(400);
    let fs_selection = read_u16_be(os2, 62).unwrap_or(0);
    let bold = weight >= 600 || (fs_selection & (1 << 5)) != 0;
    let italic = (fs_selection & 1) != 0;
    let cap_height = if version >= 2 {
        read_i16_be(os2, 88)
    } else {
        None
    };
    (bold, italic, cap_height)
}

fn os2_allows_embedding(data: &[u8], tables: &HashMap<[u8; 4], TableRecord>) -> bool {
    let Some(t) = tables.get(b"OS/2") else {
        return true;
    };
    let Some(os2) = data.get(t.offset..t.offset + t.length) else {
        return true;
    };
    let Some(fs_type) = read_u16_be(os2, 8) else {
        return true;
    };
    // Lower nibble 0x0002 indicates Restricted License embedding.
    (fs_type & 0x000F) != 0x0002
}

fn parse_ttf_header_names(path: &Path) -> Option<FontFileEntry> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() < 1024 || meta.len() > 28 * 1024 * 1024 {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    let tables = parse_tables(&data)?;
    let name_rec = tables.get(b"name")?;
    let names = read_name_table(&data, *name_rec);
    // Prefer standard family (1) over typographic (16) only when 16 is missing,
    // wait: ID 16 groups e.g. "Segoe UI Light" under "Segoe UI", which keeps bold/italic clean.
    // For Windows core fonts ID 1 matches office names best, so prefer ID 16 if present and non-empty.
    let family = names
        .get(&16)
        .filter(|s| !s.is_empty())
        .or_else(|| names.get(&1))?
        .trim()
        .to_string();
    if family.is_empty()
        || family.starts_with('.')
        || family.starts_with('@')
        || family.eq_ignore_ascii_case("symbol")
        || family.eq_ignore_ascii_case("wingdings")
        || family.eq_ignore_ascii_case("webdings")
        || family.eq_ignore_ascii_case("marlett")
    {
        return None;
    }
    let subfamily = names
        .get(&17)
        .or_else(|| names.get(&2))
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    // Skip thin/light/black/condensed static faces when scanning so Regular/Bold/Italic stay clean
    if (subfamily.contains("light")
        || subfamily.contains("thin")
        || subfamily.contains("hairline")
        || subfamily.contains("extralight")
        || subfamily.contains("semilight")
        || subfamily.contains("black")
        || subfamily.contains("heavy")
        || subfamily.contains("condensed")
        || subfamily.contains("narrow"))
        && names.contains_key(&16)
    {
        return None;
    }

    let (os2_bold, os2_italic, _) = parse_os2_style(&data, &tables);
    let sub_bold = subfamily.contains("bold") || subfamily.contains("demi");
    let sub_italic = subfamily.contains("italic") || subfamily.contains("oblique");
    let bold = os2_bold || sub_bold;
    let italic = os2_italic || sub_italic;

    Some(FontFileEntry {
        norm_family: normalize_family_key(&family),
        family,
        bold,
        italic,
        path: path.to_path_buf(),
    })
}

fn collect_font_files(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    if depth == 0 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_font_files(&p, depth - 1, out);
        } else if p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ttf"))
        {
            out.push(p);
        }
    }
}

fn os_font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "windows")]
    {
        dirs.push(PathBuf::from(r"C:\Windows\Fonts"));
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            dirs.push(
                PathBuf::from(local)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Fonts"),
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/System/Library/Fonts"));
        dirs.push(PathBuf::from("/Library/Fonts"));
        if let Ok(home) = std::env::var("HOME") {
            dirs.push(PathBuf::from(home).join("Library").join("Fonts"));
        }
    }
    #[cfg(target_os = "android")]
    {
        dirs.push(PathBuf::from("/system/fonts"));
        dirs.push(PathBuf::from("/product/fonts"));
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    {
        dirs.push(PathBuf::from("/usr/share/fonts"));
        dirs.push(PathBuf::from("/usr/local/share/fonts"));
        if let Ok(home) = std::env::var("HOME") {
            dirs.push(
                PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("fonts"),
            );
        }
    }
    dirs
}

fn scanned_fonts() -> &'static [FontFileEntry] {
    SYSTEM_FONT_CACHE.get_or_init(|| {
        let mut paths = Vec::new();
        for dir in os_font_dirs() {
            collect_font_files(&dir, 3, &mut paths);
        }
        let mut entries = Vec::new();
        let mut seen: HashMap<(String, bool, bool), usize> = HashMap::new();
        for p in paths {
            let Some(entry) = parse_ttf_header_names(&p) else {
                continue;
            };
            let key = (entry.norm_family.clone(), entry.bold, entry.italic);
            if seen.contains_key(&key) {
                continue;
            }
            seen.insert(key, entries.len());
            entries.push(entry);
        }
        entries
    })
}

/// Return deduplicated TrueType font families installed on the current system.
pub fn list_system_fonts() -> Vec<SystemFontFamily> {
    let mut by_family: BTreeMap<String, SystemFontFamily> = BTreeMap::new();
    for entry in scanned_fonts() {
        let item = by_family
            .entry(entry.norm_family.clone())
            .or_insert_with(|| SystemFontFamily {
                family: entry.family.clone(),
                has_bold: false,
                has_italic: false,
            });
        if entry.bold {
            item.has_bold = true;
        }
        if entry.italic {
            item.has_italic = true;
        }
    }

    let mut list: Vec<SystemFontFamily> = by_family.into_values().collect();
    let pinned_rank = |name: &str| -> Option<usize> {
        PINNED_FAMILIES
            .iter()
            .position(|p| p.eq_ignore_ascii_case(name))
    };
    list.sort_by(
        |a, b| match (pinned_rank(&a.family), pinned_rank(&b.family)) {
            (Some(ra), Some(rb)) => ra.cmp(&rb),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a
                .family
                .to_ascii_lowercase()
                .cmp(&b.family.to_ascii_lowercase()),
        },
    );
    list
}

/// Map a PDF font name (including subset prefixes like `ABCDEF+TimesNewRomanPS-BoldMT`)
/// to an installed OS font family when one matches cleanly.
pub(crate) fn match_pdf_font_name_to_system(pdf_font_name: &str) -> Option<String> {
    let raw = pdf_font_name.trim();
    if raw.is_empty() {
        return None;
    }
    let stripped = if let Some(stripped) = raw.strip_prefix("PBUNI+") {
        stripped
            .strip_suffix("_B")
            .or_else(|| stripped.strip_suffix("_R"))
            .unwrap_or(stripped)
    } else if raw.len() > 7
        && raw.as_bytes()[6] == b'+'
        && raw.as_bytes()[..6].iter().all(|b| b.is_ascii_uppercase())
    {
        &raw[7..]
    } else {
        raw
    };

    let mut base = stripped.to_string();
    if let Some((left, _)) = base.split_once(',') {
        base = left.to_string();
    }
    if let Some((left, _)) = base.split_once('-') {
        base = left.to_string();
    }
    for suffix in [
        "BoldItalicMT",
        "BoldObliqueMT",
        "BoldMT",
        "ItalicMT",
        "ObliqueMT",
        "RegularMT",
        "BoldItalic",
        "BoldOblique",
        "Bold",
        "Italic",
        "Oblique",
        "Regular",
        "PSMT",
        "PS",
        "MT",
        "Std",
    ] {
        if base.len() > suffix.len() && base.ends_with(suffix) {
            base.truncate(base.len() - suffix.len());
            break;
        }
    }

    let norm = normalize_family_key(&base);
    if norm.is_empty() {
        return None;
    }

    let alias = match norm.as_str() {
        "times" | "timesnewroman" | "timesroman" => "timesnewroman",
        "helvetica" | "arial" => "arial",
        "courier" | "couriernew" => "couriernew",
        "calibri" => "calibri",
        "cambria" => "cambria",
        "georgia" => "georgia",
        "segoeui" => "segoeui",
        "verdana" => "verdana",
        "tahoma" => "tahoma",
        "trebuchetms" | "trebuchet" => "trebuchetms",
        "garamond" => "garamond",
        "palatino" | "palatinolinotype" => "palatinolinotype",
        "consolas" => "consolas",
        other => other,
    };

    let entries = scanned_fonts();
    entries
        .iter()
        .find(|e| e.norm_family == alias || e.norm_family == norm)
        .map(|e| e.family.clone())
}

pub(crate) fn winansi_byte_to_unicode(b: u8) -> u16 {
    match b {
        0x80 => 0x20AC, // €
        0x82 => 0x201A, // ‚
        0x83 => 0x0192, // ƒ
        0x84 => 0x201E, // „
        0x85 => 0x2026, // …
        0x86 => 0x2020, // †
        0x87 => 0x2021, // ‡
        0x88 => 0x02C6, // ˆ
        0x89 => 0x2030, // ‰
        0x8A => 0x0160, // Š
        0x8B => 0x2039, // ‹
        0x8C => 0x0152, // Œ
        0x8E => 0x017D, // Ž
        0x91 => 0x2018, // ‘
        0x92 => 0x2019, // ’
        0x93 => 0x201C, // “
        0x94 => 0x201D, // ”
        0x95 => 0x2022, // •
        0x96 => 0x2013, // –
        0x97 => 0x2014, // —
        0x98 => 0x02DC, // ˜
        0x99 => 0x2122, // ™
        0x9A => 0x0161, // š
        0x9B => 0x203A, // ›
        0x9C => 0x0153, // œ
        0x9E => 0x017E, // ž
        0x9F => 0x0178, // Ÿ
        other => other as u16,
    }
}

fn find_cmap_format4(data: &[u8], table: TableRecord) -> Option<&[u8]> {
    let cmap = data.get(table.offset..table.offset + table.length)?;
    let num_sub = read_u16_be(cmap, 2)? as usize;
    let mut best_offset: Option<(u8, usize)> = None;
    for i in 0..num_sub {
        let rec = 4 + i * 8;
        let plat = read_u16_be(cmap, rec)?;
        let enc = read_u16_be(cmap, rec + 2)?;
        let off = read_u32_be(cmap, rec + 4)? as usize;
        let rank = match (plat, enc) {
            (3, 1) => 3,
            (0, 3) => 2,
            (0, 4) | (3, 10) => 1,
            _ => 0,
        };
        if rank == 0 {
            continue;
        }
        let sub = cmap.get(off..)?;
        if read_u16_be(sub, 0)? == 4 && best_offset.is_none_or(|(p, _)| rank > p) {
            best_offset = Some((rank, off));
        }
    }
    let (_, off) = best_offset?;
    cmap.get(off..)
}

fn find_cmap_format12(data: &[u8], table: TableRecord) -> Option<&[u8]> {
    let cmap = data.get(table.offset..table.offset + table.length)?;
    let num_sub = read_u16_be(cmap, 2)? as usize;
    let mut best_offset: Option<(u8, usize)> = None;
    for i in 0..num_sub {
        let rec = 4 + i * 8;
        let plat = read_u16_be(cmap, rec)?;
        let enc = read_u16_be(cmap, rec + 2)?;
        let off = read_u32_be(cmap, rec + 4)? as usize;
        let rank = match (plat, enc) {
            (3, 10) => 3,
            (0, 4) => 2,
            (0, 6) => 1,
            _ => 0,
        };
        if rank == 0 {
            continue;
        }
        let sub = cmap.get(off..)?;
        if read_u16_be(sub, 0)? == 12 && best_offset.is_none_or(|(p, _)| rank > p) {
            best_offset = Some((rank, off));
        }
    }
    let (_, off) = best_offset?;
    cmap.get(off..)
}

fn cmap_format12_lookup(sub: &[u8], ch: u32) -> u16 {
    let Some(num_groups) = read_u32_be(sub, 12).map(|v| v as usize) else {
        return 0;
    };
    let mut lo = 0usize;
    let mut hi = num_groups;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let off = 16 + mid * 12;
        let (Some(start), Some(end), Some(start_gid)) = (
            read_u32_be(sub, off),
            read_u32_be(sub, off + 4),
            read_u32_be(sub, off + 8),
        ) else {
            return 0;
        };
        if ch < start {
            hi = mid;
        } else if ch > end {
            lo = mid + 1;
        } else {
            let gid = start_gid.saturating_add(ch - start);
            return u16::try_from(gid).unwrap_or(0);
        }
    }
    0
}

fn cmap_lookup_char(fmt4: Option<&[u8]>, fmt12: Option<&[u8]>, ch: char) -> u16 {
    let cp = ch as u32;
    if let Some(sub12) = fmt12 {
        let gid = cmap_format12_lookup(sub12, cp);
        if gid != 0 {
            return gid;
        }
    }
    if cp <= 0xFFFF
        && let Some(sub4) = fmt4
    {
        return cmap_format4_lookup(sub4, cp as u16);
    }
    0
}

fn cmap_format4_lookup(sub: &[u8], ch: u16) -> u16 {
    let Some(seg_count_x2) = read_u16_be(sub, 6).map(|v| v as usize) else {
        return 0;
    };
    let seg_count = seg_count_x2 / 2;
    if seg_count == 0 {
        return 0;
    }
    let end_codes_off = 14;
    let start_codes_off = end_codes_off + seg_count_x2 + 2;
    let id_delta_off = start_codes_off + seg_count_x2;
    let id_range_off = id_delta_off + seg_count_x2;

    for i in 0..seg_count {
        let Some(end_c) = read_u16_be(sub, end_codes_off + i * 2) else {
            return 0;
        };
        if ch > end_c {
            continue;
        }
        let Some(start_c) = read_u16_be(sub, start_codes_off + i * 2) else {
            return 0;
        };
        if ch < start_c {
            return 0;
        }
        let Some(delta) = read_i16_be(sub, id_delta_off + i * 2) else {
            return 0;
        };
        let range_pos = id_range_off + i * 2;
        let Some(range_val) = read_u16_be(sub, range_pos) else {
            return 0;
        };
        if range_val == 0 {
            return (ch as i32 + delta as i32) as u16;
        }
        let glyph_off = range_pos + range_val as usize + ((ch - start_c) as usize) * 2;
        let Some(gid) = read_u16_be(sub, glyph_off) else {
            return 0;
        };
        if gid == 0 {
            return 0;
        }
        return (gid as i32 + delta as i32) as u16;
    }
    0
}

fn parse_ttf_full_metrics(data: &[u8], fallback_family: &str) -> Option<ParsedTtfMetrics> {
    let tables = parse_tables(data)?;
    let head = tables.get(b"head")?;
    let head_b = data.get(head.offset..head.offset + head.length)?;
    let units_per_em = read_u16_be(head_b, 18)?.max(1);
    let x_min = read_i16_be(head_b, 36).unwrap_or(-200);
    let y_min = read_i16_be(head_b, 38).unwrap_or(-250);
    let x_max = read_i16_be(head_b, 40).unwrap_or(1000);
    let y_max = read_i16_be(head_b, 42).unwrap_or(900);

    let hhea = tables.get(b"hhea")?;
    let hhea_b = data.get(hhea.offset..hhea.offset + hhea.length)?;
    let ascent = read_i16_be(hhea_b, 4).unwrap_or((units_per_em as f32 * 0.8) as i16);
    let descent = read_i16_be(hhea_b, 6).unwrap_or(-(units_per_em as f32 * 0.2) as i16);
    let num_hmetrics = read_u16_be(hhea_b, 34).unwrap_or(1) as usize;

    let maxp = tables.get(b"maxp")?;
    let maxp_b = data.get(maxp.offset..maxp.offset + maxp.length)?;
    let num_glyphs = read_u16_be(maxp_b, 4).unwrap_or(num_hmetrics as u16) as usize;

    let (_, os2_italic, os2_cap) = parse_os2_style(data, &tables);
    let scale =
        |v: i16| -> i16 { ((v as i32) * 1000 / (units_per_em as i32)).clamp(-3000, 3000) as i16 };
    let cap_height = os2_cap
        .filter(|&c| c > 0)
        .unwrap_or((ascent as f32 * 0.72) as i16);

    let is_fixed_pitch = tables
        .get(b"post")
        .and_then(|t| data.get(t.offset..t.offset + t.length))
        .and_then(|b| read_u32_be(b, 12))
        .is_some_and(|v| v != 0);
    let italic_angle = tables
        .get(b"post")
        .and_then(|t| data.get(t.offset..t.offset + t.length))
        .and_then(|b| read_u32_be(b, 4))
        .map(|raw| (raw as i32) as f32 / 65536.0)
        .unwrap_or(if os2_italic { -12.0 } else { 0.0 });

    let ps_name = tables
        .get(b"name")
        .map(|r| read_name_table(data, *r))
        .and_then(|m| m.get(&6).cloned())
        .map(|s| {
            s.chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            fallback_family
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect()
        });

    let mut widths_1000 = [500u16; 256];
    if let (Some(cmap_rec), Some(hmtx_rec)) = (tables.get(b"cmap"), tables.get(b"hmtx"))
        && let (Some(fmt4), Some(hmtx_b)) = (
            find_cmap_format4(data, *cmap_rec),
            data.get(hmtx_rec.offset..hmtx_rec.offset + hmtx_rec.length),
        )
    {
        let last_hm = num_hmetrics.saturating_sub(1);
        for (byte_idx, slot) in widths_1000.iter_mut().enumerate().skip(32) {
            let uni = winansi_byte_to_unicode(byte_idx as u8);
            let gid = cmap_format4_lookup(fmt4, uni) as usize;
            let hm_idx = if gid < num_hmetrics && gid < num_glyphs {
                gid
            } else {
                last_hm
            };
            if let Some(adv) = read_u16_be(hmtx_b, hm_idx * 4) {
                *slot = ((adv as u32) * 1000 / (units_per_em as u32)).min(4000) as u16;
            }
        }
    }

    Some(ParsedTtfMetrics {
        ps_name,
        units_per_em,
        bbox: [scale(x_min), scale(y_min), scale(x_max), scale(y_max)],
        ascent: scale(ascent),
        descent: scale(descent),
        cap_height: scale(cap_height),
        italic_angle,
        is_fixed_pitch,
        widths_1000,
    })
}

fn find_font_entry(family: &str, bold: bool, italic: bool) -> Option<&'static FontFileEntry> {
    let target = normalize_family_key(family);
    if target.is_empty() {
        return None;
    }
    let candidates: Vec<&FontFileEntry> = scanned_fonts()
        .iter()
        .filter(|e| e.norm_family == target)
        .collect();
    if candidates.is_empty() {
        return None;
    }
    candidates.iter().copied().min_by_key(|e| {
        let b_pen = if e.bold == bold { 0 } else { 2 };
        let i_pen = if e.italic == italic { 0 } else { 1 };
        b_pen + i_pen
    })
}

fn font_resource_key(entry: &FontFileEntry) -> String {
    let mut clean: String = entry.norm_family.chars().take(20).collect();
    if clean.is_empty() {
        clean.push_str("font");
    }
    let style = match (entry.bold, entry.italic) {
        (true, true) => "BI",
        (true, false) => "B",
        (false, true) => "I",
        (false, false) => "R",
    };
    format!("PBTtf_{clean}_{style}")
}

fn get_page_resources_mut_copy(doc: &Document, page_id: ObjectId) -> (Dictionary, Dictionary) {
    let resources = crate::edit_in_place::page_resources(doc, page_id);

    let fonts = resources
        .get(b"Font")
        .ok()
        .and_then(|f| match f {
            Object::Reference(id) => doc.get_object(*id).ok().and_then(|o| o.as_dict().ok()),
            Object::Dictionary(d) => Some(d),
            _ => None,
        })
        .cloned()
        .unwrap_or_default();

    (resources, fonts)
}

/// Embed an installed OS TrueType (`.ttf`) font into `page_id`'s `/Resources /Font` dictionary
/// (reusing it if already attached). Returns `Ok(None)` if the family is not installed locally.
pub(crate) fn ensure_system_ttf_font(
    doc: &mut Document,
    page_id: ObjectId,
    family: &str,
    bold: bool,
    italic: bool,
) -> Result<Option<EmbeddedFontInfo>> {
    let Some(entry) = find_font_entry(family, bold, italic) else {
        return Ok(None);
    };
    let key = font_resource_key(entry);
    let raw = std::fs::read(&entry.path).map_err(|e| {
        PdfError::InvalidInput(format!(
            "Could not read system font '{}': {e}",
            entry.family
        ))
    })?;
    let Some(metrics) = parse_ttf_full_metrics(&raw, &entry.family) else {
        return Ok(None);
    };
    let _ = metrics.units_per_em;

    let (mut resources, mut fonts) = get_page_resources_mut_copy(doc, page_id);
    if fonts.get(key.as_bytes()).is_ok() {
        return Ok(Some(EmbeddedFontInfo {
            font_key: key,
            widths_1000: metrics.widths_1000,
        }));
    }

    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&raw)?;
    let compressed = enc.finish()?;

    let font_stream = Stream::new(
        dictionary! {
            "Length1" => raw.len() as i64,
            "Filter" => "FlateDecode",
        },
        compressed,
    );
    let font_file_id = doc.add_object(font_stream);

    // Flags: bit 6 (Nonsymbolic = 32), bit 1 (FixedPitch = 1), bit 7 (Italic = 64)
    let mut flags: i64 = 32;
    if metrics.is_fixed_pitch {
        flags |= 1;
    }
    if entry.italic || metrics.italic_angle.abs() > 0.5 {
        flags |= 64;
    }
    let stem_v: i64 = if entry.bold { 120 } else { 80 };
    let base_font = format!(
        "PBTF+{}_{}",
        metrics.ps_name,
        if entry.bold { "B" } else { "R" }
    );

    let desc_id = doc.add_object(dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => Object::Name(base_font.as_bytes().to_vec()),
        "Flags" => flags,
        "FontBBox" => vec![
            (metrics.bbox[0] as i64).into(),
            (metrics.bbox[1] as i64).into(),
            (metrics.bbox[2] as i64).into(),
            (metrics.bbox[3] as i64).into(),
        ],
        "ItalicAngle" => metrics.italic_angle,
        "Ascent" => metrics.ascent as i64,
        "Descent" => metrics.descent as i64,
        "CapHeight" => metrics.cap_height as i64,
        "StemV" => stem_v,
        "FontFile2" => Object::Reference(font_file_id),
    });

    let widths_arr: Vec<Object> = metrics.widths_1000[32..=255]
        .iter()
        .map(|&w| (w as i64).into())
        .collect();

    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "TrueType",
        "BaseFont" => Object::Name(base_font.as_bytes().to_vec()),
        "FirstChar" => 32i64,
        "LastChar" => 255i64,
        "Widths" => widths_arr,
        "Encoding" => "WinAnsiEncoding",
        "FontDescriptor" => Object::Reference(desc_id),
    });

    fonts.set(key.as_bytes(), Object::Reference(font_id));
    resources.set("Font", Object::Dictionary(fonts));
    if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
        pd.set("Resources", Object::Dictionary(resources));
    }

    Ok(Some(EmbeddedFontInfo {
        font_key: key,
        widths_1000: metrics.widths_1000,
    }))
}

fn standard14_lookup(base_font: &str) -> Option<(&'static [&'static str], bool, bool)> {
    const SANS: &[&str] = &["Arial", "Liberation Sans", "DejaVu Sans", "Helvetica"];
    const SERIF: &[&str] = &[
        "Times New Roman",
        "Liberation Serif",
        "DejaVu Serif",
        "Times",
    ];
    const MONO: &[&str] = &[
        "Courier New",
        "Liberation Mono",
        "DejaVu Sans Mono",
        "Courier",
    ];
    let name = base_font.trim().trim_start_matches('/');
    match name {
        "Helvetica" => Some((SANS, false, false)),
        "Helvetica-Bold" => Some((SANS, true, false)),
        "Helvetica-Oblique" => Some((SANS, false, true)),
        "Helvetica-BoldOblique" => Some((SANS, true, true)),
        "Times-Roman" => Some((SERIF, false, false)),
        "Times-Bold" => Some((SERIF, true, false)),
        "Times-Italic" => Some((SERIF, false, true)),
        "Times-BoldItalic" => Some((SERIF, true, true)),
        "Courier" => Some((MONO, false, false)),
        "Courier-Bold" => Some((MONO, true, false)),
        "Courier-Oblique" => Some((MONO, false, true)),
        "Courier-BoldOblique" => Some((MONO, true, true)),
        _ => None,
    }
}

/// Build an embedded `TrueType` font dictionary replacing one of the 12 Latin Standard-14
/// fonts (`Helvetica*`, `Times*`, `Courier*`), caching `FontFile2` stream IDs by file path.
/// Returns `None` when the font is not a Latin Standard-14 font or no matching system font
/// is installed locally.
pub(crate) fn embed_standard14_replacement_dict(
    doc: &mut Document,
    base_font: &str,
    stream_cache: &mut std::collections::HashMap<std::path::PathBuf, (ObjectId, ObjectId)>,
) -> Option<Dictionary> {
    let (candidates, bold, italic) = standard14_lookup(base_font)?;
    let entry = candidates
        .iter()
        .find_map(|fam| find_font_entry(fam, bold, italic))?;
    let raw = std::fs::read(&entry.path).ok()?;
    let metrics = parse_ttf_full_metrics(&raw, &entry.family)?;

    let style_suffix = match (bold, italic) {
        (true, true) => "BI",
        (true, false) => "B",
        (false, true) => "I",
        (false, false) => "R",
    };
    let embedded_name = format!("PBPDFA+{}_{}", metrics.ps_name, style_suffix);

    let (_font_file_id, desc_id) = if let Some(&cached) = stream_cache.get(&entry.path) {
        cached
    } else {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&raw).ok()?;
        let compressed = enc.finish().ok()?;
        let font_file_id = doc.add_object(Stream::new(
            dictionary! {
                "Length1" => raw.len() as i64,
                "Filter" => "FlateDecode",
            },
            compressed,
        ));
        let mut flags: i64 = 32;
        if metrics.is_fixed_pitch {
            flags |= 1;
        }
        if italic || metrics.italic_angle.abs() > 0.5 {
            flags |= 64;
        }
        let stem_v: i64 = if bold { 120 } else { 80 };
        let desc_id = doc.add_object(dictionary! {
            "Type" => "FontDescriptor",
            "FontName" => Object::Name(embedded_name.as_bytes().to_vec()),
            "Flags" => flags,
            "FontBBox" => vec![
                (metrics.bbox[0] as i64).into(),
                (metrics.bbox[1] as i64).into(),
                (metrics.bbox[2] as i64).into(),
                (metrics.bbox[3] as i64).into(),
            ],
            "ItalicAngle" => metrics.italic_angle,
            "Ascent" => metrics.ascent as i64,
            "Descent" => metrics.descent as i64,
            "CapHeight" => metrics.cap_height as i64,
            "StemV" => stem_v,
            "FontFile2" => Object::Reference(font_file_id),
        });
        stream_cache.insert(entry.path.clone(), (font_file_id, desc_id));
        (font_file_id, desc_id)
    };

    let widths_arr: Vec<Object> = metrics.widths_1000[32..=255]
        .iter()
        .map(|&w| (w as i64).into())
        .collect();

    Some(dictionary! {
        "Type" => "Font",
        "Subtype" => "TrueType",
        "BaseFont" => Object::Name(embedded_name.as_bytes().to_vec()),
        "FirstChar" => 32i64,
        "LastChar" => 255i64,
        "Widths" => widths_arr,
        "Encoding" => "WinAnsiEncoding",
        "FontDescriptor" => Object::Reference(desc_id),
    })
}

/// Classify an arbitrary font family name into Standard-14 fallback family ("serif", "mono", "sans").
pub(crate) fn classify_fallback_family(name: &str) -> &'static str {
    let lo = name.to_ascii_lowercase();
    if lo.contains("mono")
        || lo.contains("courier")
        || lo.contains("consolas")
        || lo.contains("code")
        || lo.contains("menlo")
        || lo.contains("lucida console")
    {
        "mono"
    } else if lo.contains("times")
        || lo.contains("serif")
        || lo.contains("georgia")
        || lo.contains("cambria")
        || lo.contains("garamond")
        || lo.contains("palatino")
        || lo.contains("book")
        || lo.contains("constantia")
        || lo.contains("century")
    {
        "serif"
    } else {
        "sans"
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ShapedGlyph {
    /// Two-byte CID stored in the embedded Type0 Identity-H font.
    pub cid: u16,
    /// Horizontal offset from line start in 1000-unit em space (visual position).
    pub x_offset_1000: f32,
    /// Whether this glyph is a zero-width combining mark anchored to its preceding base glyph.
    pub is_mark: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct UnicodeFontFallback {
    pub font_key: String,
    pub font_family: String,
    pub lines: Vec<Vec<ShapedGlyph>>,
    pub line_widths_1000: Vec<f32>,
    /// Bengali clusters are compiled into logical-order glyphs with exact advances.
    pub bengali_lines: Vec<bool>,
}

#[derive(Clone, Copy)]
enum ArabicJoin {
    Non,
    Right,
    Dual,
}

#[derive(Clone, Copy)]
struct ArabicForms {
    join: ArabicJoin,
    isolated: char,
    final_form: char,
    initial: Option<char>,
    medial: Option<char>,
}

fn arabic_forms(ch: char) -> Option<ArabicForms> {
    use ArabicJoin::{Dual, Non, Right};
    let (join, isolated, final_form, initial, medial) = match ch {
        '\u{0621}' => (Non, '\u{FE80}', '\u{FE80}', None, None),
        '\u{0622}' => (Right, '\u{FE81}', '\u{FE82}', None, None),
        '\u{0623}' => (Right, '\u{FE83}', '\u{FE84}', None, None),
        '\u{0624}' => (Right, '\u{FE85}', '\u{FE86}', None, None),
        '\u{0625}' => (Right, '\u{FE87}', '\u{FE88}', None, None),
        '\u{0626}' => (
            Dual,
            '\u{FE89}',
            '\u{FE8A}',
            Some('\u{FE8B}'),
            Some('\u{FE8C}'),
        ),
        '\u{0627}' => (Right, '\u{FE8D}', '\u{FE8E}', None, None),
        '\u{0628}' => (
            Dual,
            '\u{FE8F}',
            '\u{FE90}',
            Some('\u{FE91}'),
            Some('\u{FE92}'),
        ),
        '\u{0629}' => (Right, '\u{FE93}', '\u{FE94}', None, None),
        '\u{062A}' => (
            Dual,
            '\u{FE95}',
            '\u{FE96}',
            Some('\u{FE97}'),
            Some('\u{FE98}'),
        ),
        '\u{062B}' => (
            Dual,
            '\u{FE99}',
            '\u{FE9A}',
            Some('\u{FE9B}'),
            Some('\u{FE9C}'),
        ),
        '\u{062C}' => (
            Dual,
            '\u{FE9D}',
            '\u{FE9E}',
            Some('\u{FE9F}'),
            Some('\u{FEA0}'),
        ),
        '\u{062D}' => (
            Dual,
            '\u{FEA1}',
            '\u{FEA2}',
            Some('\u{FEA3}'),
            Some('\u{FEA4}'),
        ),
        '\u{062E}' => (
            Dual,
            '\u{FEA5}',
            '\u{FEA6}',
            Some('\u{FEA7}'),
            Some('\u{FEA8}'),
        ),
        '\u{062F}' => (Right, '\u{FEA9}', '\u{FEAA}', None, None),
        '\u{0630}' => (Right, '\u{FEAB}', '\u{FEAC}', None, None),
        '\u{0631}' => (Right, '\u{FEAD}', '\u{FEAE}', None, None),
        '\u{0632}' => (Right, '\u{FEAF}', '\u{FEB0}', None, None),
        '\u{0633}' => (
            Dual,
            '\u{FEB1}',
            '\u{FEB2}',
            Some('\u{FEB3}'),
            Some('\u{FEB4}'),
        ),
        '\u{0634}' => (
            Dual,
            '\u{FEB5}',
            '\u{FEB6}',
            Some('\u{FEB7}'),
            Some('\u{FEB8}'),
        ),
        '\u{0635}' => (
            Dual,
            '\u{FEB9}',
            '\u{FEBA}',
            Some('\u{FEBB}'),
            Some('\u{FEBC}'),
        ),
        '\u{0636}' => (
            Dual,
            '\u{FEBD}',
            '\u{FEBE}',
            Some('\u{FEBF}'),
            Some('\u{FEC0}'),
        ),
        '\u{0637}' => (
            Dual,
            '\u{FEC1}',
            '\u{FEC2}',
            Some('\u{FEC3}'),
            Some('\u{FEC4}'),
        ),
        '\u{0638}' => (
            Dual,
            '\u{FEC5}',
            '\u{FEC6}',
            Some('\u{FEC7}'),
            Some('\u{FEC8}'),
        ),
        '\u{0639}' => (
            Dual,
            '\u{FEC9}',
            '\u{FECA}',
            Some('\u{FECB}'),
            Some('\u{FECC}'),
        ),
        '\u{063A}' => (
            Dual,
            '\u{FECD}',
            '\u{FECE}',
            Some('\u{FECF}'),
            Some('\u{FED0}'),
        ),
        '\u{0640}' => (
            Dual,
            '\u{0640}',
            '\u{0640}',
            Some('\u{0640}'),
            Some('\u{0640}'),
        ),
        '\u{0641}' => (
            Dual,
            '\u{FED1}',
            '\u{FED2}',
            Some('\u{FED3}'),
            Some('\u{FED4}'),
        ),
        '\u{0642}' => (
            Dual,
            '\u{FED5}',
            '\u{FED6}',
            Some('\u{FED7}'),
            Some('\u{FED8}'),
        ),
        '\u{0643}' => (
            Dual,
            '\u{FED9}',
            '\u{FEDA}',
            Some('\u{FEDB}'),
            Some('\u{FEDC}'),
        ),
        '\u{0644}' => (
            Dual,
            '\u{FEDD}',
            '\u{FEDE}',
            Some('\u{FEDF}'),
            Some('\u{FEE0}'),
        ),
        '\u{0645}' => (
            Dual,
            '\u{FEE1}',
            '\u{FEE2}',
            Some('\u{FEE3}'),
            Some('\u{FEE4}'),
        ),
        '\u{0646}' => (
            Dual,
            '\u{FEE5}',
            '\u{FEE6}',
            Some('\u{FEE7}'),
            Some('\u{FEE8}'),
        ),
        '\u{0647}' => (
            Dual,
            '\u{FEE9}',
            '\u{FEEA}',
            Some('\u{FEEB}'),
            Some('\u{FEEC}'),
        ),
        '\u{0648}' => (Right, '\u{FEED}', '\u{FEEE}', None, None),
        '\u{0649}' => (Right, '\u{FEEF}', '\u{FEF0}', None, None),
        '\u{064A}' => (
            Dual,
            '\u{FEF1}',
            '\u{FEF2}',
            Some('\u{FEF3}'),
            Some('\u{FEF4}'),
        ),
        // Persian / Urdu extensions
        '\u{067E}' => (
            Dual,
            '\u{FB56}',
            '\u{FB57}',
            Some('\u{FB58}'),
            Some('\u{FB59}'),
        ),
        '\u{0686}' => (
            Dual,
            '\u{FB7A}',
            '\u{FB7B}',
            Some('\u{FB7C}'),
            Some('\u{FB7D}'),
        ),
        '\u{0698}' => (Right, '\u{FB8A}', '\u{FB8B}', None, None),
        '\u{06A9}' => (
            Dual,
            '\u{FB8E}',
            '\u{FB8F}',
            Some('\u{FB90}'),
            Some('\u{FB91}'),
        ),
        '\u{06AF}' => (
            Dual,
            '\u{FB92}',
            '\u{FB93}',
            Some('\u{FB94}'),
            Some('\u{FB95}'),
        ),
        '\u{06C0}' => (Right, '\u{FBA4}', '\u{FBA5}', None, None),
        '\u{06C1}' => (
            Dual,
            '\u{FBA6}',
            '\u{FBA7}',
            Some('\u{FBA8}'),
            Some('\u{FBA9}'),
        ),
        '\u{06CC}' => (
            Dual,
            '\u{FBFC}',
            '\u{FBFD}',
            Some('\u{FBFE}'),
            Some('\u{FBFF}'),
        ),
        '\u{06D2}' => (Right, '\u{FBAE}', '\u{FBAF}', None, None),
        // Additional Persian / Kurdish / Urdu letters
        '\u{0671}' => (Right, '\u{FB50}', '\u{FB51}', None, None),
        '\u{0679}' => (
            Dual,
            '\u{FB66}',
            '\u{FB67}',
            Some('\u{FB68}'),
            Some('\u{FB69}'),
        ),
        '\u{06A4}' => (
            Dual,
            '\u{FB6A}',
            '\u{FB6B}',
            Some('\u{FB6C}'),
            Some('\u{FB6D}'),
        ),
        '\u{0688}' => (Right, '\u{FB88}', '\u{FB89}', None, None),
        '\u{0691}' => (Right, '\u{FB8C}', '\u{FB8D}', None, None),
        '\u{0695}' => (Right, '\u{0695}', '\u{0695}', None, None),
        '\u{06B5}' => (
            Dual,
            '\u{06B5}',
            '\u{06B5}',
            Some('\u{06B5}'),
            Some('\u{06B5}'),
        ),
        '\u{06BA}' => (Right, '\u{FB9E}', '\u{FB9F}', None, None),
        '\u{06BE}' => (
            Dual,
            '\u{FBAA}',
            '\u{FBAB}',
            Some('\u{FBAC}'),
            Some('\u{FBAD}'),
        ),
        '\u{06C6}' => (Right, '\u{FBD9}', '\u{FBDA}', None, None),
        '\u{06CB}' => (Right, '\u{FBDE}', '\u{FBDF}', None, None),
        '\u{06CE}' => (
            Dual,
            '\u{06CE}',
            '\u{06CE}',
            Some('\u{06CE}'),
            Some('\u{06CE}'),
        ),
        '\u{06D3}' => (Right, '\u{FBB0}', '\u{FBB1}', None, None),
        '\u{06D5}' => (Right, '\u{06D5}', '\u{06D5}', None, None),
        _ => return None,
    };
    Some(ArabicForms {
        join,
        isolated,
        final_form,
        initial,
        medial,
    })
}

fn is_arabic_combining_mark(ch: char) -> bool {
    matches!(
        ch,
        '\u{0610}'..='\u{061A}'
            | '\u{064B}'..='\u{065F}'
            | '\u{0670}'
            | '\u{06D6}'..='\u{06DC}'
            | '\u{06DF}'..='\u{06E4}'
            | '\u{06E7}'..='\u{06E8}'
            | '\u{06EA}'..='\u{06ED}'
    )
}

fn is_rtl_strong(ch: char) -> bool {
    matches!(
        ch,
        '\u{0590}'..='\u{05FF}'
            | '\u{0600}'..='\u{065F}'
            | '\u{066E}'..='\u{06EF}'
            | '\u{06FA}'..='\u{08FF}'
            | '\u{FB1D}'..='\u{FDFD}'
            | '\u{FE70}'..='\u{FEFC}'
    )
}

fn is_ltr_strong(ch: char) -> bool {
    ch.is_alphabetic() && !is_rtl_strong(ch)
}

fn mirror_rtl_bracket(ch: char) -> char {
    match ch {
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
    }
}

fn is_invisible_bidi_format(ch: char) -> bool {
    matches!(
        ch,
        '\u{200C}' | '\u{200D}' | '\u{200E}' | '\u{200F}' | '\u{2066}'..='\u{2069}'
    )
}

fn lam_alef_ligature(next: char, join_prev: bool) -> Option<char> {
    match (next, join_prev) {
        ('\u{0622}', false) => Some('\u{FEF5}'),
        ('\u{0622}', true) => Some('\u{FEF6}'),
        ('\u{0623}', false) => Some('\u{FEF7}'),
        ('\u{0623}', true) => Some('\u{FEF8}'),
        ('\u{0625}', false) => Some('\u{FEF9}'),
        ('\u{0625}', true) => Some('\u{FEFA}'),
        ('\u{0627}', false) => Some('\u{FEFB}'),
        ('\u{0627}', true) => Some('\u{FEFC}'),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ArabicPos {
    None,
    Isol,
    Init,
    Medi,
    Fina,
    LamAlefIsol,
    LamAlefFina,
}

#[derive(Clone)]
struct LogicalGlyph {
    shaped: char,
    fallback: char,
    logical: String,
    cluster: usize,
    bidi_level: u8,
    is_mark: bool,
    arabic_pos: ArabicPos,
    ligature_pair: Option<(char, char)>,
}

/// Pure-Rust OpenType `GSUB` lookup tables for Arabic/Persian/Kurdish/Urdu contextual
/// joining (`isol`, `init`, `medi`, `fina`) and mandatory ligatures (`rlig`, `liga`).
/// Enables modern OpenType Persian fonts (e.g., Vazirmatn, Noto Sans Arabic, IRANSans)
/// that omit legacy Presentation Forms from `cmap` to shape connected glyphs natively.
#[derive(Default, Debug)]
struct ArabicGsub {
    isol: HashMap<u16, u16>,
    init: HashMap<u16, u16>,
    medi: HashMap<u16, u16>,
    fina: HashMap<u16, u16>,
    ligs: HashMap<(u16, u16), u16>,
}

impl ArabicGsub {
    fn substitute_single(&self, pos: ArabicPos, base_gid: u16) -> Option<u16> {
        let map = match pos {
            ArabicPos::Isol => &self.isol,
            ArabicPos::Init => &self.init,
            ArabicPos::Medi => &self.medi,
            ArabicPos::Fina => &self.fina,
            ArabicPos::None | ArabicPos::LamAlefIsol | ArabicPos::LamAlefFina => return None,
        };
        map.get(&base_gid).copied().filter(|&g| g != 0)
    }

    fn substitute_ligature(&self, first_gid: u16, second_gid: u16) -> Option<u16> {
        self.ligs
            .get(&(first_gid, second_gid))
            .copied()
            .filter(|&g| g != 0)
    }
}

fn parse_gsub_coverage(subtable: &[u8], cov_off: usize) -> Vec<u16> {
    let Some(cov) = subtable.get(cov_off..) else {
        return Vec::new();
    };
    let Some(fmt) = read_u16_be(cov, 0) else {
        return Vec::new();
    };
    match fmt {
        1 => {
            let count = read_u16_be(cov, 2).unwrap_or(0) as usize;
            let mut out = Vec::with_capacity(count.min(4096));
            for i in 0..count {
                let Some(gid) = read_u16_be(cov, 4 + i * 2) else {
                    break;
                };
                out.push(gid);
            }
            out
        }
        2 => {
            let range_count = read_u16_be(cov, 2).unwrap_or(0) as usize;
            let mut entries: Vec<(u16, u16)> = Vec::new();
            for i in 0..range_count {
                let base = 4 + i * 6;
                let (Some(start_gid), Some(end_gid), Some(start_cov)) = (
                    read_u16_be(cov, base),
                    read_u16_be(cov, base + 2),
                    read_u16_be(cov, base + 4),
                ) else {
                    break;
                };
                if end_gid < start_gid {
                    continue;
                }
                let span = (end_gid - start_gid) as usize + 1;
                if span > 4096 || entries.len().saturating_add(span) > 16_384 {
                    break;
                }
                for offset in 0..span {
                    entries.push((
                        start_cov.saturating_add(offset as u16),
                        start_gid.saturating_add(offset as u16),
                    ));
                }
            }
            entries.sort_by_key(|&(idx, _)| idx);
            entries.into_iter().map(|(_, gid)| gid).collect()
        }
        _ => Vec::new(),
    }
}

fn apply_gsub_single_subtable(subtable: &[u8], target: &mut HashMap<u16, u16>) {
    let Some(fmt) = read_u16_be(subtable, 0) else {
        return;
    };
    let Some(cov_off) = read_u16_be(subtable, 2).map(|v| v as usize) else {
        return;
    };
    let covered = parse_gsub_coverage(subtable, cov_off);
    match fmt {
        1 => {
            let Some(delta) = read_i16_be(subtable, 4) else {
                return;
            };
            for gid in covered {
                let sub = (gid as i32 + delta as i32) as u16;
                if sub != 0 {
                    target.entry(gid).or_insert(sub);
                }
            }
        }
        2 => {
            let count = read_u16_be(subtable, 4).unwrap_or(0) as usize;
            for (idx, gid) in covered.into_iter().enumerate() {
                if idx >= count {
                    break;
                }
                if let Some(sub) = read_u16_be(subtable, 6 + idx * 2)
                    && sub != 0
                {
                    target.entry(gid).or_insert(sub);
                }
            }
        }
        _ => {}
    }
}

fn apply_gsub_ligature_subtable(subtable: &[u8], target: &mut HashMap<(u16, u16), u16>) {
    if read_u16_be(subtable, 0) != Some(1) {
        return;
    }
    let Some(cov_off) = read_u16_be(subtable, 2).map(|v| v as usize) else {
        return;
    };
    let set_count = read_u16_be(subtable, 4).unwrap_or(0) as usize;
    let covered = parse_gsub_coverage(subtable, cov_off);
    for (idx, first_gid) in covered.into_iter().enumerate() {
        if idx >= set_count {
            break;
        }
        let Some(set_off) = read_u16_be(subtable, 6 + idx * 2).map(|v| v as usize) else {
            continue;
        };
        let Some(lig_set) = subtable.get(set_off..) else {
            continue;
        };
        let lig_count = read_u16_be(lig_set, 0).unwrap_or(0) as usize;
        for m in 0..lig_count {
            let Some(lig_off) = read_u16_be(lig_set, 2 + m * 2).map(|v| v as usize) else {
                break;
            };
            let Some(lig) = lig_set.get(lig_off..) else {
                continue;
            };
            let (Some(lig_gid), Some(comp_count)) = (read_u16_be(lig, 0), read_u16_be(lig, 2))
            else {
                continue;
            };
            if comp_count == 2
                && lig_gid != 0
                && let Some(second_gid) = read_u16_be(lig, 4)
            {
                target.entry((first_gid, second_gid)).or_insert(lig_gid);
            }
        }
    }
}

fn apply_gsub_lookup(
    lookup_list: &[u8],
    lookup_idx: u16,
    single_target: Option<&mut HashMap<u16, u16>>,
    lig_target: Option<&mut HashMap<(u16, u16), u16>>,
) {
    let lookup_count = read_u16_be(lookup_list, 0).unwrap_or(0) as usize;
    let idx = lookup_idx as usize;
    if idx >= lookup_count {
        return;
    }
    let Some(lookup_off) = read_u16_be(lookup_list, 2 + idx * 2).map(|v| v as usize) else {
        return;
    };
    let Some(lookup) = lookup_list.get(lookup_off..) else {
        return;
    };
    let (Some(ltype), Some(sub_count)) = (
        read_u16_be(lookup, 0),
        read_u16_be(lookup, 4).map(|v| v as usize),
    ) else {
        return;
    };

    let mut single_target = single_target;
    let mut lig_target = lig_target;
    for s in 0..sub_count {
        let Some(sub_off) = read_u16_be(lookup, 6 + s * 2).map(|v| v as usize) else {
            break;
        };
        let Some(mut sub) = lookup.get(sub_off..) else {
            continue;
        };
        let mut eff_type = ltype;
        if eff_type == 7 {
            // ExtensionSubst Format 1
            if read_u16_be(sub, 0) != Some(1) {
                continue;
            }
            let (Some(ext_type), Some(ext_off)) =
                (read_u16_be(sub, 2), read_u32_be(sub, 4).map(|v| v as usize))
            else {
                continue;
            };
            let Some(ext_sub) = sub.get(ext_off..) else {
                continue;
            };
            eff_type = ext_type;
            sub = ext_sub;
        }
        match eff_type {
            1 => {
                if let Some(ref mut map) = single_target {
                    apply_gsub_single_subtable(sub, map);
                }
            }
            4 => {
                if let Some(ref mut map) = lig_target {
                    apply_gsub_ligature_subtable(sub, map);
                }
            }
            _ => {}
        }
    }
}

fn collect_langsys_features(lang_sys: &[u8], out: &mut Vec<u16>) {
    if let Some(req) = read_u16_be(lang_sys, 2)
        && req != 0xFFFF
        && !out.contains(&req)
    {
        out.push(req);
    }
    let count = read_u16_be(lang_sys, 4).unwrap_or(0) as usize;
    for i in 0..count {
        let Some(fi) = read_u16_be(lang_sys, 6 + i * 2) else {
            break;
        };
        if !out.contains(&fi) {
            out.push(fi);
        }
    }
}

fn parse_arabic_gsub(data: &[u8], tables: &HashMap<[u8; 4], TableRecord>) -> ArabicGsub {
    let mut out = ArabicGsub::default();
    let Some(rec) = tables.get(b"GSUB") else {
        return out;
    };
    let Some(gsub) = data.get(rec.offset..rec.offset + rec.length) else {
        return out;
    };
    if read_u16_be(gsub, 0) != Some(1) {
        return out;
    }
    let (Some(script_off), Some(feature_off), Some(lookup_off)) = (
        read_u16_be(gsub, 4).map(|v| v as usize),
        read_u16_be(gsub, 6).map(|v| v as usize),
        read_u16_be(gsub, 8).map(|v| v as usize),
    ) else {
        return out;
    };
    let (Some(script_list), Some(feature_list), Some(lookup_list)) = (
        gsub.get(script_off..),
        gsub.get(feature_off..),
        gsub.get(lookup_off..),
    ) else {
        return out;
    };

    // Prefer `arab` script, falling back to `DFLT`.
    let script_count = read_u16_be(script_list, 0).unwrap_or(0) as usize;
    let mut arab_script: Option<&[u8]> = None;
    let mut dflt_script: Option<&[u8]> = None;
    for i in 0..script_count {
        let base = 2 + i * 6;
        let Some(tag) = script_list.get(base..base + 4) else {
            break;
        };
        let Some(off) = read_u16_be(script_list, base + 4).map(|v| v as usize) else {
            break;
        };
        if tag == b"arab" {
            arab_script = script_list.get(off..);
            break;
        } else if tag == b"DFLT" {
            dflt_script = script_list.get(off..);
        }
    }
    let Some(script) = arab_script.or(dflt_script) else {
        return out;
    };

    let mut feature_indices: Vec<u16> = Vec::new();
    // Prefer Persian (`FAR `) LangSys overrides first if present, then DefaultLangSys.
    let lang_count = read_u16_be(script, 2).unwrap_or(0) as usize;
    for i in 0..lang_count {
        let base = 4 + i * 6;
        let Some(tag) = script.get(base..base + 4) else {
            break;
        };
        let Some(off) = read_u16_be(script, base + 4).map(|v| v as usize) else {
            break;
        };
        if tag == b"FAR "
            && let Some(ls) = script.get(off..)
        {
            collect_langsys_features(ls, &mut feature_indices);
        }
    }
    if let Some(def_off) = read_u16_be(script, 0).map(|v| v as usize)
        && def_off != 0
        && let Some(def_ls) = script.get(def_off..)
    {
        collect_langsys_features(def_ls, &mut feature_indices);
    }

    let feature_count = read_u16_be(feature_list, 0).unwrap_or(0) as usize;
    for fi in feature_indices {
        let idx = fi as usize;
        if idx >= feature_count {
            continue;
        }
        let base = 2 + idx * 6;
        let Some(tag) = feature_list.get(base..base + 4) else {
            continue;
        };
        let Some(off) = read_u16_be(feature_list, base + 4).map(|v| v as usize) else {
            continue;
        };
        let Some(feat) = feature_list.get(off..) else {
            continue;
        };
        let lcount = read_u16_be(feat, 2).unwrap_or(0) as usize;
        for k in 0..lcount {
            let Some(lidx) = read_u16_be(feat, 4 + k * 2) else {
                break;
            };
            match tag {
                b"isol" => apply_gsub_lookup(lookup_list, lidx, Some(&mut out.isol), None),
                b"init" => apply_gsub_lookup(lookup_list, lidx, Some(&mut out.init), None),
                b"medi" => apply_gsub_lookup(lookup_list, lidx, Some(&mut out.medi), None),
                b"fina" => apply_gsub_lookup(lookup_list, lidx, Some(&mut out.fina), None),
                b"rlig" | b"liga" => {
                    apply_gsub_lookup(lookup_list, lidx, None, Some(&mut out.ligs))
                }
                _ => {}
            }
        }
    }

    out
}

fn resolve_shaped_gid(
    fmt4: Option<&[u8]>,
    fmt12: Option<&[u8]>,
    gsub: &ArabicGsub,
    g: &LogicalGlyph,
) -> u16 {
    match g.arabic_pos {
        ArabicPos::Isol | ArabicPos::Init | ArabicPos::Medi | ArabicPos::Fina => {
            let base_gid = cmap_lookup_char(fmt4, fmt12, g.fallback);
            if base_gid != 0
                && let Some(sub_gid) = gsub.substitute_single(g.arabic_pos, base_gid)
            {
                return sub_gid;
            }
            let pf_gid = cmap_lookup_char(fmt4, fmt12, g.shaped);
            if pf_gid != 0 {
                return pf_gid;
            }
            base_gid
        }
        ArabicPos::LamAlefIsol | ArabicPos::LamAlefFina => {
            if let Some((lam_ch, alef_ch)) = g.ligature_pair {
                let lam_base = cmap_lookup_char(fmt4, fmt12, lam_ch);
                let alef_base = cmap_lookup_char(fmt4, fmt12, alef_ch);
                if lam_base != 0 && alef_base != 0 {
                    let lam_pos = if g.arabic_pos == ArabicPos::LamAlefFina {
                        ArabicPos::Medi
                    } else {
                        ArabicPos::Init
                    };
                    let lam_shaped = gsub
                        .substitute_single(lam_pos, lam_base)
                        .unwrap_or(lam_base);
                    let alef_shaped = gsub
                        .substitute_single(ArabicPos::Fina, alef_base)
                        .unwrap_or(alef_base);
                    if let Some(lig_gid) = gsub
                        .substitute_ligature(lam_shaped, alef_shaped)
                        .or_else(|| gsub.substitute_ligature(lam_base, alef_base))
                    {
                        return lig_gid;
                    }
                }
            }
            cmap_lookup_char(fmt4, fmt12, g.shaped)
        }
        ArabicPos::None => {
            let gid = cmap_lookup_char(fmt4, fmt12, g.shaped);
            if gid != 0 {
                gid
            } else {
                cmap_lookup_char(fmt4, fmt12, g.fallback)
            }
        }
    }
}

fn shape_unicode_line(line: &str) -> (Vec<LogicalGlyph>, bool) {
    let chars: Vec<char> = line.chars().collect();
    let base_rtl = chars
        .iter()
        .find_map(|&c| {
            if is_rtl_strong(c) {
                Some(true)
            } else if is_ltr_strong(c) {
                Some(false)
            } else {
                None
            }
        })
        .unwrap_or(false);

    let bidi_info = unicode_bidi::BidiInfo::new(
        line,
        Some(if base_rtl {
            unicode_bidi::Level::rtl()
        } else {
            unicode_bidi::Level::ltr()
        }),
    );
    let mut byte_offsets = Vec::with_capacity(chars.len());
    let mut byte_pos = 0usize;
    for &ch in &chars {
        byte_offsets.push(byte_pos);
        byte_pos += ch.len_utf8();
    }
    let level_at = |idx: usize| -> u8 {
        byte_offsets
            .get(idx)
            .and_then(|&b| bidi_info.levels.get(b))
            .map(|l| l.number())
            .unwrap_or(u8::from(base_rtl))
    };

    let prev_base_join_next = |idx: usize| -> bool {
        let mut j = idx;
        while j > 0 {
            j -= 1;
            let c = chars[j];
            if is_arabic_combining_mark(c) {
                continue;
            }
            if c == '\u{200D}' {
                return true;
            }
            if c == '\u{200C}' {
                return false;
            }
            return arabic_forms(c).is_some_and(|f| matches!(f.join, ArabicJoin::Dual));
        }
        false
    };
    let next_base_join_prev = |idx: usize| -> bool {
        let mut j = idx + 1;
        while j < chars.len() {
            let c = chars[j];
            if is_arabic_combining_mark(c) {
                j += 1;
                continue;
            }
            if c == '\u{200D}' {
                return true;
            }
            if c == '\u{200C}' {
                return false;
            }
            return arabic_forms(c)
                .is_some_and(|f| matches!(f.join, ArabicJoin::Right | ArabicJoin::Dual));
        }
        false
    };

    let mut out: Vec<LogicalGlyph> = Vec::with_capacity(chars.len());
    let mut i = 0usize;
    let mut cluster = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        let bidi_level = level_at(i);
        // Attach ZWNJ to the preceding glyph's /ToUnicode entry so no .notdef box is emitted
        // while copy/paste preserves exact Persian ZWNJ words (e.g. "می‌شود", "کتاب‌ها").
        if ch == '\u{200C}' {
            if let Some(prev) = out.last_mut() {
                prev.logical.push('\u{200C}');
            }
            i += 1;
            continue;
        }
        if is_invisible_bidi_format(ch) {
            i += 1;
            continue;
        }
        if is_arabic_combining_mark(ch) {
            out.push(LogicalGlyph {
                shaped: ch,
                fallback: ch,
                logical: ch.to_string(),
                cluster,
                bidi_level,
                is_mark: true,
                arabic_pos: ArabicPos::None,
                ligature_pair: None,
            });
            i += 1;
            cluster += 1;
            continue;
        }

        // Lam-Alef mandatory ligature (skipping transparent marks between Lam and Alef).
        if ch == '\u{0644}' {
            let mut look = i + 1;
            while look < chars.len() && is_arabic_combining_mark(chars[look]) {
                look += 1;
            }
            if look < chars.len() {
                let join_prev = prev_base_join_next(i);
                if let Some(lig) = lam_alef_ligature(chars[look], join_prev) {
                    let mut logical = String::new();
                    logical.push(ch);
                    for &mk in &chars[(i + 1)..look] {
                        logical.push(mk);
                    }
                    logical.push(chars[look]);
                    out.push(LogicalGlyph {
                        shaped: lig,
                        fallback: lig,
                        logical,
                        cluster,
                        bidi_level,
                        is_mark: false,
                        arabic_pos: if join_prev {
                            ArabicPos::LamAlefFina
                        } else {
                            ArabicPos::LamAlefIsol
                        },
                        ligature_pair: Some((ch, chars[look])),
                    });
                    i = look + 1;
                    cluster += 1;
                    continue;
                }
            }
        }

        let (shaped, arabic_pos) = if let Some(forms) = arabic_forms(ch) {
            let jp = prev_base_join_next(i);
            let jn = next_base_join_prev(i);
            match (jp, jn) {
                (true, true) => {
                    if let Some(m) = forms.medial {
                        (m, ArabicPos::Medi)
                    } else {
                        (forms.final_form, ArabicPos::Fina)
                    }
                }
                (true, false) => (forms.final_form, ArabicPos::Fina),
                (false, true) => {
                    if let Some(init) = forms.initial {
                        (init, ArabicPos::Init)
                    } else {
                        (forms.isolated, ArabicPos::Isol)
                    }
                }
                (false, false) => (forms.isolated, ArabicPos::Isol),
            }
        } else if bidi_level % 2 == 1 {
            (mirror_rtl_bracket(ch), ArabicPos::None)
        } else {
            (ch, ArabicPos::None)
        };

        out.push(LogicalGlyph {
            shaped,
            fallback: ch,
            logical: ch.to_string(),
            cluster,
            bidi_level,
            is_mark: false,
            arabic_pos,
            ligature_pair: None,
        });
        i += 1;
        cluster += 1;
    }

    (out, base_rtl)
}

const UNICODE_FALLBACK_ORDER: &[&str] = &[
    "Vazirmatn",
    "IRANSans",
    "B Nazanin",
    "B Mitra",
    "Tahoma",
    "Segoe UI",
    "Arial",
    "Geeza Pro",
    "Noto Naskh Arabic",
    "Noto Sans Arabic",
    "Amiri",
    "Times New Roman",
    "Calibri",
    "DejaVu Sans",
    "FreeSans",
];

const BENGALI_FALLBACK_ORDER: &[&str] = &[
    "Noto Sans Bengali",
    "Noto Serif Bengali",
    "Nirmala UI",
    "Vrinda",
    "Shonar Bangla",
    "FreeSans",
];

fn encode_utf16be_hex(s: &str) -> String {
    let mut hex = String::with_capacity(s.len() * 4);
    for unit in s.encode_utf16() {
        hex.push_str(&format!("{unit:04X}"));
    }
    hex
}

/// Zero the outlines of every glyph not in `used` (or referenced by a composite in it), which
/// makes the embedded file compress to a fraction of its size. Offsets stay as they are; on any
/// surprise in the font tables the data is returned unchanged.
fn blank_unused_glyphs(raw: &[u8], used: &[u16]) -> Vec<u8> {
    let blank = || -> Option<Vec<u8>> {
        let tables = parse_tables(raw)?;
        let (glyf, loca, head) = (
            tables.get(b"glyf")?,
            tables.get(b"loca")?,
            tables.get(b"head")?,
        );
        let long = read_u16_be(raw, head.offset + 50)? != 0;
        let count = loca.length / if long { 4 } else { 2 };
        let glyph_range = |gid: usize| -> Option<(usize, usize)> {
            let at = |i: usize| {
                if long {
                    read_u32_be(raw, loca.offset + i * 4).map(|v| v as usize)
                } else {
                    read_u16_be(raw, loca.offset + i * 2).map(|v| v as usize * 2)
                }
            };
            let (start, end) = (at(gid)?, at(gid + 1)?);
            (start <= end && end <= glyf.length).then_some((glyf.offset + start, glyf.offset + end))
        };

        let mut keep = std::collections::BTreeSet::new();
        let mut queue: Vec<u16> = used.to_vec();
        queue.push(0);
        while let Some(gid) = queue.pop() {
            if gid as usize + 1 >= count || !keep.insert(gid) {
                continue;
            }
            let (start, end) = glyph_range(gid as usize)?;
            if start == end || read_i16_be(raw, start)? >= 0 {
                continue;
            }
            // Composite glyph: follow its component records.
            let mut at = start + 10;
            loop {
                let flags = read_u16_be(raw, at)?;
                queue.push(read_u16_be(raw, at + 2)?);
                at += 4 + if flags & 0x0001 != 0 { 4 } else { 2 };
                at += match flags {
                    f if f & 0x0008 != 0 => 2,
                    f if f & 0x0040 != 0 => 4,
                    f if f & 0x0080 != 0 => 8,
                    _ => 0,
                };
                if flags & 0x0020 == 0 || at >= end {
                    break;
                }
            }
        }

        let mut out = raw.to_vec();
        out.get_mut(glyf.offset..glyf.offset + glyf.length)?.fill(0);
        for gid in keep {
            let (start, end) = glyph_range(gid as usize)?;
            out[start..end].copy_from_slice(raw.get(start..end)?);
        }
        Some(out)
    };
    blank().unwrap_or_else(|| raw.to_vec())
}

/// Build a subsetted Type0 `Identity-H` font object with `/CIDToGIDMap`, `/W` widths, and logical
/// `/ToUnicode` CMap and return its `ObjectId` alongside shaped visual glyph layouts.
pub(crate) fn build_unicode_fallback_font_obj(
    doc: &mut Document,
    lines: &[&str],
    preferred_family: Option<&str>,
    bold: bool,
    italic: bool,
    font_key: String,
) -> Result<(ObjectId, UnicodeFontFallback)> {
    build_unicode_fallback_font_with_fonts(
        doc,
        lines,
        preferred_family,
        bold,
        italic,
        font_key,
        scanned_fonts(),
    )
}

fn build_unicode_fallback_font_with_fonts(
    doc: &mut Document,
    lines: &[&str],
    preferred_family: Option<&str>,
    bold: bool,
    italic: bool,
    font_key: String,
    entries: &[FontFileEntry],
) -> Result<(ObjectId, UnicodeFontFallback)> {
    let shaped_lines: Vec<(Vec<LogicalGlyph>, bool)> =
        lines.iter().map(|l| shape_unicode_line(l)).collect();

    let bengali_lines: Vec<bool> = lines.iter().map(|line| contains_bengali(line)).collect();
    let has_bengali = bengali_lines.iter().any(|&v| v);
    if lines
        .iter()
        .zip(&bengali_lines)
        .any(|(line, &is_bengali)| is_bengali && crate::rtl::has_rtl_chars(line))
    {
        return Err(PdfError::InvalidInput("Mixed Bengali and right-to-left scripts on one line are not supported by this font fallback.".into()));
    }

    let required_fallbacks: Vec<char> = {
        let mut set = std::collections::BTreeSet::new();
        for ((gl, _), &is_bengali) in shaped_lines.iter().zip(&bengali_lines) {
            if is_bengali {
                continue;
            }
            for g in gl {
                if !g.is_mark
                    && g.fallback != '\r'
                    && g.fallback != '\n'
                    && !is_invisible_bidi_format(g.fallback)
                {
                    set.insert(g.fallback);
                }
            }
        }
        set.into_iter().collect()
    };

    let pref_norm = preferred_family
        .map(normalize_family_key)
        .filter(|s| !s.is_empty() && s != "original");

    let mut ranked: Vec<&FontFileEntry> = entries.iter().collect();
    let fallback_order = if has_bengali {
        BENGALI_FALLBACK_ORDER
    } else {
        UNICODE_FALLBACK_ORDER
    };
    ranked.sort_by_key(|e| {
        let pref_rank = if pref_norm.as_deref() == Some(e.norm_family.as_str()) {
            0usize
        } else if let Some(idx) = fallback_order
            .iter()
            .position(|name| normalize_family_key(name) == e.norm_family)
        {
            1 + idx
        } else {
            100
        };
        let b_pen = usize::from(e.bold != bold) * 2;
        let i_pen = usize::from(e.italic != italic);
        (pref_rank, b_pen + i_pen)
    });

    let mut chosen: Option<(&FontFileEntry, Vec<u8>, ParsedTtfMetrics, usize, ArabicGsub)> = None;
    let mut chosen_bengali = None;
    let mut fallback_unshaped: Option<(
        &FontFileEntry,
        Vec<u8>,
        ParsedTtfMetrics,
        usize,
        ArabicGsub,
    )> = None;
    for entry in ranked {
        let Ok(raw) = std::fs::read(&entry.path) else {
            continue;
        };
        let Some(tables) = parse_tables(&raw) else {
            continue;
        };
        if !os2_allows_embedding(&raw, &tables) {
            continue;
        }
        let Some(cmap_rec) = tables.get(b"cmap") else {
            continue;
        };
        let fmt4 = find_cmap_format4(&raw, *cmap_rec);
        let fmt12 = find_cmap_format12(&raw, *cmap_rec);
        if fmt4.is_none() && fmt12.is_none() {
            continue;
        }
        let gsub = parse_arabic_gsub(&raw, &tables);
        let all_covered = required_fallbacks.iter().all(|&ch| {
            cmap_lookup_char(fmt4, fmt12, ch) != 0
                || shaped_lines.iter().any(|(gl, _)| {
                    gl.iter()
                        .any(|g| g.fallback == ch && resolve_shaped_gid(fmt4, fmt12, &gsub, g) != 0)
                })
        });
        if !all_covered {
            continue;
        }
        // Check that every contextual Arabic/Persian glyph can actually be shaped
        // (via OpenType GSUB or Presentation Forms in cmap), avoiding disconnected fallback letters.
        let can_shape_all =
            shaped_lines
                .iter()
                .zip(&bengali_lines)
                .all(|((gl, _), &is_bengali)| {
                    is_bengali
                        || gl.iter().all(|g| match g.arabic_pos {
                            ArabicPos::Init | ArabicPos::Medi | ArabicPos::Fina => {
                                let base = cmap_lookup_char(fmt4, fmt12, g.fallback);
                                (base != 0 && gsub.substitute_single(g.arabic_pos, base).is_some())
                                    || cmap_lookup_char(fmt4, fmt12, g.shaped) != 0
                            }
                            ArabicPos::LamAlefIsol | ArabicPos::LamAlefFina => {
                                resolve_shaped_gid(fmt4, fmt12, &gsub, g) != 0
                            }
                            ArabicPos::None | ArabicPos::Isol => true,
                        })
                });
        let Some(metrics) = parse_ttf_full_metrics(&raw, &entry.family) else {
            continue;
        };
        let num_hmetrics = tables
            .get(b"hhea")
            .and_then(|t| raw.get(t.offset..t.offset + t.length))
            .and_then(|b| read_u16_be(b, 34))
            .unwrap_or(1) as usize;
        if has_bengali {
            // Do not settle for nominal Unicode coverage or unshaped fallback.
            // Verify the exact text through the selected font’s Bengali GSUB/GPOS.
            let clusters: Option<Vec<_>> = lines
                .iter()
                .zip(&bengali_lines)
                .map(|(line, &is_bengali)| {
                    if is_bengali {
                        bengali::shape_line(&raw, line).map(Some)
                    } else {
                        Some(None)
                    }
                })
                .collect();
            let Some(clusters) = clusters else {
                continue;
            };
            let Some((compiled, layouts)) = bengali::compile_clusters(&raw, clusters) else {
                continue;
            };
            let compiled_tables = parse_tables(&compiled);
            let compiled_hmetrics = compiled_tables
                .as_ref()
                .and_then(|t| t.get(b"hhea"))
                .and_then(|r| read_u16_be(&compiled, r.offset + 34))
                .unwrap_or(num_hmetrics as u16) as usize;
            let compiled_metrics =
                parse_ttf_full_metrics(&compiled, &entry.family).unwrap_or(metrics);
            if can_shape_all {
                chosen = Some((entry, compiled, compiled_metrics, compiled_hmetrics, gsub));
                chosen_bengali = Some(layouts);
                break;
            }
        } else if can_shape_all {
            chosen = Some((entry, raw, metrics, num_hmetrics, gsub));
            break;
        } else if fallback_unshaped.is_none() {
            fallback_unshaped = Some((entry, raw, metrics, num_hmetrics, gsub));
        }
    }

    let Some((entry, raw, metrics, num_hmetrics, gsub)) = chosen.or(fallback_unshaped) else {
        return Err(PdfError::InvalidInput(
            if has_bengali { "No installed embeddable TrueType font can shape all Bengali text in this edit. Install or select a Bengali-capable TrueType font (e.g. Noto Sans Bengali). For mixed scripts, use a font that covers both or separate the text into blocks." } else { "No installed embeddable TrueType font covers all characters in this edit." }.into(),
        ));
    };

    let tables = parse_tables(&raw).ok_or_else(|| {
        PdfError::InvalidInput("Selected system font has invalid table directory.".into())
    })?;
    let cmap_rec = *tables
        .get(b"cmap")
        .ok_or_else(|| PdfError::InvalidInput("Selected system font has no cmap table.".into()))?;
    let hmtx_rec = *tables
        .get(b"hmtx")
        .ok_or_else(|| PdfError::InvalidInput("Selected system font has no hmtx table.".into()))?;
    let fmt4 = find_cmap_format4(&raw, cmap_rec);
    let fmt12 = find_cmap_format12(&raw, cmap_rec);
    let hmtx_b = raw
        .get(hmtx_rec.offset..hmtx_rec.offset + hmtx_rec.length)
        .unwrap_or(&[]);
    let last_hm = num_hmetrics.saturating_sub(1);
    let upem = metrics.units_per_em.max(1) as u32;

    let gid_width_1000 = |gid: u16| -> u16 {
        let idx = (gid as usize).min(last_hm);
        read_u16_be(hmtx_b, idx * 4)
            .map(|adv| {
                ((adv as u32) * 1000 / upem).min(if has_bengali { u16::MAX as u32 } else { 4000 })
                    as u16
            })
            .unwrap_or(500)
    };

    let mut cid_by_pair: HashMap<(u16, String), u16> = HashMap::new();
    let mut cid_to_gid: Vec<u16> = vec![0];
    let mut cid_widths: Vec<u16> = vec![500];
    let mut cid_to_unicode: Vec<(u16, String)> = Vec::new();

    let mut assign_cid = |gid: u16, logical: &str, is_mark: bool| -> u16 {
        let key = (gid, logical.to_string());
        if let Some(&existing) = cid_by_pair.get(&key) {
            return existing;
        }
        let cid = cid_to_gid.len() as u16;
        let w = if is_mark { 0 } else { gid_width_1000(gid) };
        cid_by_pair.insert(key, cid);
        cid_to_gid.push(gid);
        cid_widths.push(w);
        cid_to_unicode.push((cid, logical.to_string()));
        cid
    };

    let mut out_lines: Vec<Vec<ShapedGlyph>> = Vec::with_capacity(shaped_lines.len());
    let mut line_widths_1000: Vec<f32> = Vec::with_capacity(shaped_lines.len());

    for (line_idx, (logical_glyphs, _)) in shaped_lines.iter().enumerate() {
        if let Some(clusters) = chosen_bengali
            .as_ref()
            .and_then(|layouts| layouts[line_idx].as_ref())
        {
            let mut x = 0.0_f32;
            let mut placed = Vec::with_capacity(clusters.len());
            for cluster in clusters {
                let cid = assign_cid(cluster.gid, &cluster.logical, cluster.advance == 0);
                placed.push(ShapedGlyph {
                    cid,
                    x_offset_1000: x,
                    is_mark: cluster.advance == 0,
                });
                x += f32::from(gid_width_1000(cluster.gid));
            }
            out_lines.push(placed);
            line_widths_1000.push(x);
            continue;
        }
        // Resolve font glyph IDs and CIDs in logical order first.
        let mut resolved: Vec<(LogicalGlyph, u16, f32)> = Vec::with_capacity(logical_glyphs.len());
        for g in logical_glyphs {
            let gid = resolve_shaped_gid(fmt4, fmt12, &gsub, g);
            if gid == 0
                && g.logical.chars().any(|c| c != '\u{200C}')
                && g.logical.len() > g.fallback.len_utf8()
            {
                let non_zwnj_count = g.logical.chars().filter(|&c| c != '\u{200C}').count();
                if non_zwnj_count > 1 {
                    // If font lacks Lam-Alef ligature glyph, emit individually shaped letters cleanly.
                    let mut seen_lam = false;
                    for sub_ch in g.logical.chars() {
                        if sub_ch == '\u{200C}' {
                            if let Some((prev_g, _, _)) = resolved.last_mut() {
                                prev_g.logical.push('\u{200C}');
                            }
                            continue;
                        }
                        let smark = is_arabic_combining_mark(sub_ch);
                        let sub_pos = if smark {
                            ArabicPos::None
                        } else if !seen_lam && sub_ch == '\u{0644}' {
                            seen_lam = true;
                            if g.arabic_pos == ArabicPos::LamAlefFina {
                                ArabicPos::Medi
                            } else {
                                ArabicPos::Init
                            }
                        } else {
                            ArabicPos::Fina
                        };
                        let sub_shaped = arabic_forms(sub_ch)
                            .map(|f| match sub_pos {
                                ArabicPos::Medi => f.medial.unwrap_or(f.final_form),
                                ArabicPos::Init => f.initial.unwrap_or(f.isolated),
                                ArabicPos::Fina => f.final_form,
                                _ => f.isolated,
                            })
                            .unwrap_or(sub_ch);
                        let sub_glyph = LogicalGlyph {
                            shaped: sub_shaped,
                            fallback: sub_ch,
                            logical: sub_ch.to_string(),
                            cluster: g.cluster,
                            bidi_level: g.bidi_level,
                            is_mark: smark,
                            arabic_pos: sub_pos,
                            ligature_pair: None,
                        };
                        let sgid = resolve_shaped_gid(fmt4, fmt12, &gsub, &sub_glyph);
                        let cid = assign_cid(sgid, &sub_ch.to_string(), smark);
                        let adv = if smark {
                            0.0
                        } else {
                            gid_width_1000(sgid) as f32
                        };
                        resolved.push((sub_glyph, cid, adv));
                    }
                    continue;
                }
            }
            let cid = assign_cid(gid, &g.logical, g.is_mark);
            let adv = if g.is_mark {
                0.0
            } else {
                gid_width_1000(gid) as f32
            };
            resolved.push((g.clone(), cid, adv));
        }

        // Group each base glyph with its trailing combining marks into one visual cluster
        // before applying UAX #9 L2 reordering so marks stay anchored to their base glyph.
        let mut units: Vec<(u8, Vec<usize>)> = Vec::new();
        for (idx, (g, _, _)) in resolved.iter().enumerate() {
            if g.is_mark
                && let Some((_, unit_idxs)) = units.last_mut()
            {
                unit_idxs.push(idx);
            } else {
                units.push((g.bidi_level, vec![idx]));
            }
        }
        if let Some(max_level) = units.iter().map(|(lvl, _)| *lvl).max() {
            for threshold in (1..=max_level).rev() {
                let mut i = 0;
                while i < units.len() {
                    if units[i].0 >= threshold {
                        let start = i;
                        while i < units.len() && units[i].0 >= threshold {
                            i += 1;
                        }
                        units[start..i].reverse();
                    } else {
                        i += 1;
                    }
                }
            }
        }

        let mut x_cursor = 0.0_f32;
        let mut placed: Vec<(usize, usize, ShapedGlyph)> = Vec::with_capacity(resolved.len());
        for (_, unit_idxs) in units {
            let base_x = x_cursor;
            for r_idx in unit_idxs {
                let (ref g, cid, adv) = resolved[r_idx];
                let x_off = if g.is_mark {
                    base_x
                } else {
                    let pos = x_cursor;
                    x_cursor += adv;
                    pos
                };
                placed.push((
                    g.cluster,
                    r_idx,
                    ShapedGlyph {
                        cid,
                        x_offset_1000: x_off,
                        is_mark: g.is_mark,
                    },
                ));
            }
        }

        // Emit back in logical order so text extraction preserves reading order.
        placed.sort_by_key(|(cluster, orig_idx, _)| (*cluster, *orig_idx));
        out_lines.push(placed.into_iter().map(|(_, _, sg)| sg).collect());
        line_widths_1000.push(x_cursor);
    }

    let mut font_enc = ZlibEncoder::new(Vec::new(), Compression::default());
    let mut subset = blank_unused_glyphs(&raw, &cid_to_gid);
    if has_bengali {
        subset = bengali::rechecksum(&subset).ok_or_else(|| {
            PdfError::InvalidInput("Unable to finalize shaped Bengali font.".into())
        })?;
    }
    font_enc.write_all(&subset)?;
    let font_file_id = doc.add_object(Stream::new(
        dictionary! {
            "Length1" => subset.len() as i64,
            "Filter" => "FlateDecode",
        },
        font_enc.finish()?,
    ));

    let mut map_bytes = Vec::with_capacity(cid_to_gid.len() * 2);
    for gid in &cid_to_gid {
        map_bytes.extend_from_slice(&gid.to_be_bytes());
    }
    let mut map_enc = ZlibEncoder::new(Vec::new(), Compression::default());
    map_enc.write_all(&map_bytes)?;
    let cid_map_id = doc.add_object(Stream::new(
        dictionary! {
            "Filter" => "FlateDecode",
        },
        map_enc.finish()?,
    ));

    let mut cmap_src = String::from(
        "/CIDInit /ProcSet findresource begin\n\
         12 dict begin\n\
         begincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n\
         /CMapType 2 def\n\
         1 begincodespacerange\n\
         <0000> <FFFF>\n\
         endcodespacerange\n",
    );
    for chunk in cid_to_unicode.chunks(100) {
        cmap_src.push_str(&format!("{} beginbfchar\n", chunk.len()));
        for (cid, logical) in chunk {
            cmap_src.push_str(&format!("<{cid:04X}> <{}>\n", encode_utf16be_hex(logical)));
        }
        cmap_src.push_str("endbfchar\n");
    }
    cmap_src.push_str(
        "endcmap\n\
         CMapName currentdict /CMap defineresource pop\n\
         end\n\
         end\n",
    );
    let tounicode_id = doc.add_object(Stream::new(dictionary! {}, cmap_src.into_bytes()));

    let mut flags: i64 = 32;
    if metrics.is_fixed_pitch {
        flags |= 1;
    }
    if italic || metrics.italic_angle.abs() > 0.5 {
        flags |= 64;
    }
    let stem_v: i64 = if bold { 120 } else { 80 };
    let base_font = format!("PBUNI+{}_{}", metrics.ps_name, if bold { "B" } else { "R" });

    let desc_id = doc.add_object(dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => Object::Name(base_font.as_bytes().to_vec()),
        "Flags" => flags,
        "FontBBox" => vec![
            (metrics.bbox[0] as i64).into(),
            (metrics.bbox[1] as i64).into(),
            (metrics.bbox[2] as i64).into(),
            (metrics.bbox[3] as i64).into(),
        ],
        "ItalicAngle" => metrics.italic_angle,
        "Ascent" => metrics.ascent as i64,
        "Descent" => metrics.descent as i64,
        "CapHeight" => metrics.cap_height as i64,
        "StemV" => stem_v,
        "FontFile2" => Object::Reference(font_file_id),
    });

    let widths_objs: Vec<Object> = cid_widths
        .iter()
        .skip(1)
        .map(|&w| (w as i64).into())
        .collect();
    let w_array: Vec<Object> = if widths_objs.is_empty() {
        Vec::new()
    } else {
        vec![1i64.into(), Object::Array(widths_objs)]
    };

    let cid_font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "CIDFontType2",
        "BaseFont" => Object::Name(base_font.as_bytes().to_vec()),
        "CIDSystemInfo" => dictionary! {
            "Registry" => Object::string_literal("Adobe"),
            "Ordering" => Object::string_literal("Identity"),
            "Supplement" => 0i64,
        },
        "FontDescriptor" => Object::Reference(desc_id),
        "CIDToGIDMap" => Object::Reference(cid_map_id),
        "W" => w_array,
        "DW" => 500i64,
    });

    let type0_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type0",
        "BaseFont" => Object::Name(base_font.as_bytes().to_vec()),
        "Encoding" => "Identity-H",
        "DescendantFonts" => vec![Object::Reference(cid_font_id)],
        "ToUnicode" => Object::Reference(tounicode_id),
    });

    Ok((
        type0_id,
        UnicodeFontFallback {
            font_key,
            font_family: classify_fallback_family(&entry.family).to_string(),
            lines: out_lines,
            line_widths_1000,
            bengali_lines,
        },
    ))
}

/// Embed an installed OS TrueType font as a Type0 `Identity-H` font with an explicit `/CIDToGIDMap`,
/// `/W` widths table, and logical `/ToUnicode` CMap so Arabic/Persian/Unicode edits display
/// connected glyphs visually while extracting back in exact logical order.
pub(crate) fn embed_unicode_fallback_text(
    doc: &mut Document,
    page_id: ObjectId,
    lines: &[&str],
    preferred_family: Option<&str>,
    bold: bool,
    italic: bool,
) -> Result<UnicodeFontFallback> {
    let (mut resources, mut fonts) = get_page_resources_mut_copy(doc, page_id);
    let mut seq = 1u32;
    let key = loop {
        let candidate = format!("PBUniFallback{seq}");
        if fonts.get(candidate.as_bytes()).is_err() {
            break candidate;
        }
        seq += 1;
    };
    let (type0_id, fallback) =
        build_unicode_fallback_font_obj(doc, lines, preferred_family, bold, italic, key.clone())?;
    fonts.set(key.as_bytes(), Object::Reference(type0_id));
    resources.set("Font", Object::Dictionary(fonts));
    if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
        pd.set("Resources", Object::Dictionary(resources));
    }
    Ok(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bengali_missing_font_coverage_fails_without_emitting_boxes() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/PaperbatBengaliTest-Regular.ttf");
        let entry = parse_ttf_header_names(&fixture).unwrap();
        let mut doc = Document::with_version("1.5");
        let result = build_unicode_fallback_font_with_fonts(
            &mut doc,
            &["ABC বাংলা"],
            None,
            false,
            false,
            "Bengali".to_string(),
            &[entry],
        );
        assert!(
            matches!(result, Err(PdfError::InvalidInput(message)) if message.contains("No installed embeddable TrueType font can shape"))
        );
        assert!(
            doc.objects.is_empty(),
            "failed shaping must not create invalid PDF resources"
        );
    }

    #[test]
    fn bengali_fixture_embeds_extracts_and_renders_with_logical_cids() {
        use lopdf::content::Content;
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/PaperbatBengaliTest-Regular.ttf");
        let entry = parse_ttf_header_names(&fixture).unwrap();
        let sample = "ক্ষিত্র জ্ঞান শ্রদ্ধা কি কো র্কি চাঁদ ক্\u{200c}ষ ক্\u{200d}ষ ১২৩। বাংলা";
        let mut doc = Document::with_version("1.5");
        let (font_id, fallback) = build_unicode_fallback_font_with_fonts(
            &mut doc,
            &[sample],
            Some(&entry.family),
            false,
            false,
            "Bengali".to_string(),
            std::slice::from_ref(&entry),
        )
        .unwrap();
        let font = doc.get_dictionary(font_id).unwrap();
        let cid_font_id = font.get(b"DescendantFonts").unwrap().as_array().unwrap()[0]
            .as_reference()
            .unwrap();
        let cid_font = doc.get_dictionary(cid_font_id).unwrap();
        let cidmap = doc
            .get_object(
                cid_font
                    .get(b"CIDToGIDMap")
                    .unwrap()
                    .as_reference()
                    .unwrap(),
            )
            .unwrap()
            .as_stream()
            .unwrap()
            .decompressed_content()
            .unwrap();
        let glyphs = &fallback.lines[0];
        assert!(
            glyphs.len() < sample.chars().count(),
            "shaping should reduce the number of logical PDF glyphs"
        );
        for sg in glyphs {
            assert_ne!(
                read_u16_be(&cidmap, usize::from(sg.cid) * 2),
                Some(0),
                "no visible cluster may map to .notdef"
            );
        }
        let mut ops = Vec::new();
        crate::edit_in_place::append_unicode_fallback_ops(
            &mut ops,
            &crate::edit_in_place::ReplacementRenderParams {
                font_key: &fallback.font_key,
                font_family: &fallback.font_family,
                bold: false,
                embedded_widths: None,
                size: 24.0,
                px: 20.0,
                py: 70.0,
                anchor_x1: 580.0,
                page_bounds_x: (0.0, 620.0),
                align: "left",
                angle_deg: 0.0,
                color: crate::RgbColor {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                },
                highlight_color: None,
                underline: false,
                strikethrough: false,
                script: "",
                letter_spacing: 0.0,
                line_height: 1.2,
                new_text: sample,
            },
            &fallback,
        );
        assert_eq!(ops.iter().filter(|o| o.operator == "Tj").count(), 1);
        let pages_id = doc.new_object_id();
        let content_id = doc.add_object(Stream::new(
            dictionary! {},
            Content { operations: ops }.encode().unwrap(),
        ));
        let page_id = doc.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 620.into(), 120.into()], "Contents" => content_id, "Resources" => dictionary! { "Font" => dictionary! { "Bengali" => font_id } } });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page_id)], "Count" => 1 }));
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog);
        assert_eq!(crate::layout::extract_page_text(&doc, page_id), sample);
        let mut pdf = Vec::new();
        doc.save_to(&mut pdf).unwrap();
        let rendered = crate::render::render_page_png_from_bytes(pdf, 1, 2.0).unwrap();
        let rgb = image::load_from_memory(&rendered.png_bytes)
            .unwrap()
            .to_rgb8();
        assert!(
            rgb.pixels().filter(|p| p[0] < 128).count() > 200,
            "rendered shaped outlines should create visible ink"
        );
    }

    #[test]
    fn shape_persian_zwnj_breaks_joining_and_preserves_tounicode() {
        let (glyphs, base_rtl) = shape_unicode_line("می\u{200c}شود");
        assert!(base_rtl);
        // ZWNJ must not emit a separate glyph, and must be attached to 'ی'.
        assert_eq!(glyphs.len(), 5, "expected 5 glyphs for می‌ شود");
        assert_eq!(glyphs[1].logical, "ی\u{200c}");
        // 'ی' before ZWNJ takes final form (FBFD), not medial (FBFF).
        assert_eq!(glyphs[1].shaped, '\u{FBFD}');
        // 'ش' after ZWNJ takes initial form (FEB7), not medial (FEB8).
        assert_eq!(glyphs[2].shaped, '\u{FEB7}');
    }

    #[test]
    fn shape_persian_guillemets_and_mixed_bidi() {
        let (guil, base_rtl) = shape_unicode_line("«تهران»");
        assert!(base_rtl);
        assert_eq!(guil.first().map(|g| g.shaped), Some('»'));
        assert_eq!(guil.last().map(|g| g.shaped), Some('«'));

        let (mixed, base_rtl2) = shape_unicode_line("نسخه (2026) فارسی ۱۴۰۵");
        assert!(base_rtl2);
        assert!(
            mixed
                .iter()
                .any(|g| g.fallback == '2' && g.bidi_level % 2 == 0)
        );
        assert!(
            mixed
                .iter()
                .any(|g| g.fallback == 'ف' && g.bidi_level % 2 == 1)
        );
    }

    #[test]
    fn shape_kurdish_sorani_letters() {
        let (glyphs, base_rtl) = shape_unicode_line("کوردی ڤۆە");
        assert!(base_rtl);
        assert_eq!(
            glyphs.iter().find(|g| g.fallback == 'ڤ').map(|g| g.shaped),
            Some('\u{FB6C}')
        );
        assert_eq!(
            glyphs.iter().find(|g| g.fallback == 'ۆ').map(|g| g.shaped),
            Some('\u{FBDA}')
        );
        assert_eq!(
            glyphs.iter().find(|g| g.fallback == 'ە').map(|g| g.shaped),
            Some('\u{06D5}')
        );
    }

    #[test]
    fn gsub_shapes_persian_without_presentation_forms_in_cmap() {
        // Synthetic GSUB table (SingleSubst Format 2 for `init`/`medi`/`fina` +
        // LigatureSubst Format 1 for `rlig`) simulating a modern GSUB-only Persian font.
        let mut gsub = Vec::new();
        // Header: major=1, minor=0, scriptList=10, featureList=46, lookupList=110
        // Build sections dynamically to keep offsets exact.
        let mut script_list = Vec::new();
        script_list.extend_from_slice(&1u16.to_be_bytes()); // scriptCount = 1
        script_list.extend_from_slice(b"arab");
        script_list.extend_from_slice(&8u16.to_be_bytes()); // scriptOffset = 8
        // Script table at offset 8: defaultLangSys=4, langSysCount=0
        script_list.extend_from_slice(&4u16.to_be_bytes());
        script_list.extend_from_slice(&0u16.to_be_bytes());
        // DefaultLangSys at offset 12: lookupOrder=0, req=0xFFFF, featCount=4, [0,1,2,3]
        script_list.extend_from_slice(&0u16.to_be_bytes());
        script_list.extend_from_slice(&0xFFFFu16.to_be_bytes());
        script_list.extend_from_slice(&4u16.to_be_bytes());
        for fi in 0u16..4 {
            script_list.extend_from_slice(&fi.to_be_bytes());
        }

        // FeatureList: 4 features (init->0, medi->1, fina->2, rlig->3)
        let feat_header_len = 2 + 4 * 6;
        let mut feature_list = Vec::new();
        feature_list.extend_from_slice(&4u16.to_be_bytes());
        for (idx, tag) in [b"init", b"medi", b"fina", b"rlig"].iter().enumerate() {
            feature_list.extend_from_slice(*tag);
            feature_list.extend_from_slice(&((feat_header_len + idx * 6) as u16).to_be_bytes());
        }
        for li in 0u16..4 {
            feature_list.extend_from_slice(&0u16.to_be_bytes()); // featureParamsOffset
            feature_list.extend_from_slice(&1u16.to_be_bytes()); // lookupIndexCount = 1
            feature_list.extend_from_slice(&li.to_be_bytes());
        }

        // Helper: build SingleSubst Format 2 lookup (coverage fmt 1 -> subst gid)
        let make_single_lookup = |src_gid: u16, dst_gid: u16| -> Vec<u8> {
            let mut l = Vec::new();
            l.extend_from_slice(&1u16.to_be_bytes()); // LookupType 1
            l.extend_from_slice(&0u16.to_be_bytes()); // LookupFlag
            l.extend_from_slice(&1u16.to_be_bytes()); // subTableCount = 1
            l.extend_from_slice(&8u16.to_be_bytes()); // subtableOffset = 8
            // SingleSubst Format 2 at offset 8: fmt=2, covOff=8, glyphCount=1, subst=[dst_gid]
            l.extend_from_slice(&2u16.to_be_bytes());
            l.extend_from_slice(&8u16.to_be_bytes());
            l.extend_from_slice(&1u16.to_be_bytes());
            l.extend_from_slice(&dst_gid.to_be_bytes());
            // Coverage Format 1 at subtable+8: fmt=1, count=1, [src_gid]
            l.extend_from_slice(&1u16.to_be_bytes());
            l.extend_from_slice(&1u16.to_be_bytes());
            l.extend_from_slice(&src_gid.to_be_bytes());
            l
        };

        // Lookup 0 (init): gid 10 (پ) -> gid 110
        let l0 = make_single_lookup(10, 110);
        // Lookup 1 (medi): gid 20 (ر) -> gid 120
        let l1 = make_single_lookup(20, 120);
        // Lookup 2 (fina): gid 30 (ا) -> gid 130
        let l2 = make_single_lookup(30, 130);
        // Lookup 3 (rlig): (gid 110, gid 130) -> gid 250 (Lam-Alef ligature)
        let mut l3 = Vec::new();
        l3.extend_from_slice(&4u16.to_be_bytes()); // LookupType 4 (LigatureSubst)
        l3.extend_from_slice(&0u16.to_be_bytes());
        l3.extend_from_slice(&1u16.to_be_bytes());
        l3.extend_from_slice(&8u16.to_be_bytes()); // subtable at +8
        // LigatureSubst Format 1 at +8: fmt=1, covOff=8, ligSetCount=1, ligSetOff=14
        l3.extend_from_slice(&1u16.to_be_bytes());
        l3.extend_from_slice(&8u16.to_be_bytes());
        l3.extend_from_slice(&1u16.to_be_bytes());
        l3.extend_from_slice(&14u16.to_be_bytes());
        // Coverage Format 1 at sub+8 (6 bytes): fmt=1, count=1, [110]
        l3.extend_from_slice(&1u16.to_be_bytes());
        l3.extend_from_slice(&1u16.to_be_bytes());
        l3.extend_from_slice(&110u16.to_be_bytes());
        // LigatureSet at sub+14: ligCount=1, ligOff=4
        l3.extend_from_slice(&1u16.to_be_bytes());
        l3.extend_from_slice(&4u16.to_be_bytes());
        // Ligature at set+4: ligGlyph=250, compCount=2, comp=[130]
        l3.extend_from_slice(&250u16.to_be_bytes());
        l3.extend_from_slice(&2u16.to_be_bytes());
        l3.extend_from_slice(&130u16.to_be_bytes());

        let lookups = [&l0, &l1, &l2, &l3];
        let mut lookup_list = Vec::new();
        lookup_list.extend_from_slice(&(lookups.len() as u16).to_be_bytes());
        let mut off = 2 + lookups.len() * 2;
        for l in &lookups {
            lookup_list.extend_from_slice(&(off as u16).to_be_bytes());
            off += l.len();
        }
        for l in &lookups {
            lookup_list.extend_from_slice(l);
        }

        let script_off = 10u16;
        let feature_off = script_off + script_list.len() as u16;
        let lookup_off = feature_off + feature_list.len() as u16;
        gsub.extend_from_slice(&1u16.to_be_bytes());
        gsub.extend_from_slice(&0u16.to_be_bytes());
        gsub.extend_from_slice(&script_off.to_be_bytes());
        gsub.extend_from_slice(&feature_off.to_be_bytes());
        gsub.extend_from_slice(&lookup_off.to_be_bytes());
        gsub.extend_from_slice(&script_list);
        gsub.extend_from_slice(&feature_list);
        gsub.extend_from_slice(&lookup_list);

        let mut tables = HashMap::new();
        tables.insert(
            *b"GSUB",
            TableRecord {
                offset: 0,
                length: gsub.len(),
            },
        );
        let parsed = parse_arabic_gsub(&gsub, &tables);
        assert_eq!(parsed.substitute_single(ArabicPos::Init, 10), Some(110));
        assert_eq!(parsed.substitute_single(ArabicPos::Medi, 20), Some(120));
        assert_eq!(parsed.substitute_single(ArabicPos::Fina, 30), Some(130));
        assert_eq!(parsed.substitute_ligature(110, 130), Some(250));
    }

    #[test]
    fn gsub_parses_installed_arabic_persian_font_tables() {
        let Some(entry) = scanned_fonts().iter().find(|e| {
            let n = e.norm_family.as_str();
            n == "notonaskharabic" || n == "notosansarabic" || n == "vazirmatn" || n == "dejavusans"
        }) else {
            return;
        };
        let Ok(raw) = std::fs::read(&entry.path) else {
            return;
        };
        let Some(tables) = parse_tables(&raw) else {
            return;
        };
        let Some(cmap_rec) = tables.get(b"cmap") else {
            return;
        };
        let fmt4 = find_cmap_format4(&raw, *cmap_rec);
        let fmt12 = find_cmap_format12(&raw, *cmap_rec);
        let gsub = parse_arabic_gsub(&raw, &tables);

        // Persian letter 'پ' (U+067E) must have a distinct initial GSUB glyph.
        let pe_base = cmap_lookup_char(fmt4, fmt12, 'پ');
        if pe_base != 0 {
            let pe_init = gsub.substitute_single(ArabicPos::Init, pe_base);
            assert!(
                pe_init.is_some_and(|g| g != pe_base),
                "expected GSUB `init` substitution for Persian پ in {}",
                entry.family
            );
        }
        // Lam + Alef must produce a GSUB ligature when shaped.
        let lam_base = cmap_lookup_char(fmt4, fmt12, 'ل');
        let alef_base = cmap_lookup_char(fmt4, fmt12, 'ا');
        if lam_base != 0 && alef_base != 0 {
            let lam_init = gsub
                .substitute_single(ArabicPos::Init, lam_base)
                .unwrap_or(lam_base);
            let alef_fina = gsub
                .substitute_single(ArabicPos::Fina, alef_base)
                .unwrap_or(alef_base);
            let lig = gsub
                .substitute_ligature(lam_init, alef_fina)
                .or_else(|| gsub.substitute_ligature(lam_base, alef_base));
            assert!(
                lig.is_some(),
                "expected GSUB Lam-Alef ligature in {}",
                entry.family
            );
        }
    }
}
