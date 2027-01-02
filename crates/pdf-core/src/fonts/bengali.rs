//! Bengali OpenType shaping and PDF cluster glyphs.
//!
//! A conjunct can contain several substituted/reordered glyphs with individual
//! x/y offsets. Representing that cluster as one TrueType composite preserves
//! the exact visual placement *and* lets the PDF map its single CID to the
//! original logical Unicode sequence (including join controls and split matras).
//! The regular PDF font/render/edit pipeline can then treat it as one glyph.

use super::{parse_tables, read_i16_be, read_u16_be, read_u32_be};
use rustybuzz::ttf_parser::{GlyphId, Tag};
use std::collections::{BTreeMap, HashMap};

pub(crate) fn contains_bengali(text: &str) -> bool {
    text.chars().any(|c| ('\u{0980}'..='\u{09ff}').contains(&c))
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Component {
    gid: u16,
    x: i32,
    y: i32,
}

#[derive(Clone, Debug)]
pub(super) struct Cluster {
    pub logical: String,
    components: Vec<Component>,
    advance: u16,
}

/// The chosen font must actually provide Bengali OpenType shaping, not merely
/// nominal cmap coverage. Both legacy and modern Indic GSUB script tags occur
/// in installed fonts. Never select a candidate emitting .notdef glyphs.
pub(super) fn shape_line(raw: &[u8], line: &str) -> Option<Vec<Cluster>> {
    let face = rustybuzz::Face::from_slice(raw, 0)?;
    let scripts = face.tables().gsub?.scripts;
    if scripts.find(Tag::from_bytes(b"bng2")).is_none()
        && scripts.find(Tag::from_bytes(b"beng")).is_none()
    {
        return None;
    }
    let mut buffer = rustybuzz::UnicodeBuffer::new();
    buffer.push_str(line);
    buffer.set_direction(rustybuzz::Direction::LeftToRight);
    buffer.set_script(rustybuzz::script::BENGALI);
    buffer.set_language("bn".parse().ok()?);
    let shaped = rustybuzz::shape(&face, &[], buffer);
    let infos = shaped.glyph_infos();
    let positions = shaped.glyph_positions();
    if infos.is_empty() || infos.iter().any(|g| g.glyph_id == 0) {
        return None;
    }
    let mut clusters = Vec::new();
    let mut i = 0;
    while i < infos.len() {
        let cluster = infos[i].cluster as usize;
        let end = (i + 1..infos.len())
            .find(|&j| infos[j].cluster != infos[i].cluster)
            .unwrap_or(infos.len());
        let text_start = if i == 0 { 0 } else { cluster };
        let text_end = infos.get(end).map_or(line.len(), |g| g.cluster as usize);
        let logical = line.get(text_start..text_end)?.to_string();
        if logical.is_empty() || logical.encode_utf16().count() > 256 {
            return None;
        }
        let mut pen_x = 0i32;
        let mut pen_y = 0i32;
        let mut components = Vec::new();
        for (info, pos) in infos[i..end].iter().zip(&positions[i..end]) {
            components.push(Component {
                gid: u16::try_from(info.glyph_id).ok()?,
                x: pen_x.checked_add(pos.x_offset)?,
                y: pen_y.checked_add(pos.y_offset)?,
            });
            pen_x = pen_x.checked_add(pos.x_advance)?;
            pen_y = pen_y.checked_add(pos.y_advance)?;
        }
        if pen_y != 0 {
            return None;
        }
        clusters.push(Cluster {
            logical,
            components,
            advance: u16::try_from(pen_x).ok()?,
        });
        i = end;
    }
    Some(clusters)
}

/// A layout glyph in original font units; its CID mapping will use `logical`.
#[derive(Debug)]
pub(super) struct ResolvedCluster {
    pub gid: u16,
    pub logical: String,
    pub advance: u16,
}

type ResolvedLines = Vec<Option<Vec<ResolvedCluster>>>;

/// Append composite outlines only when needed. A cluster with one unshifted
/// glyph and the same nominal advance reuses that glyph directly. The original
/// glyph IDs remain unchanged, so the existing subsetter can follow the new
/// composite's component references and retain the actual outlines.
///
/// Rebuild the static TrueType table directory, extending loca, glyf, hmtx,
/// hhea and maxp consistently. Layout/variation tables are not needed in a
/// PDF font whose glyph IDs already encode shaped text.
pub(super) fn compile_clusters(
    raw: &[u8],
    lines: Vec<Option<Vec<Cluster>>>,
) -> Option<(Vec<u8>, ResolvedLines)> {
    let face = rustybuzz::Face::from_slice(raw, 0)?;
    let directory = parse_tables(raw)?;
    let table = |tag: &[u8; 4]| {
        let r = directory.get(tag)?;
        raw.get(r.offset..r.offset + r.length)
    };
    let mut head = table(b"head")?.to_vec();
    let mut hhea = table(b"hhea")?.to_vec();
    let mut maxp = table(b"maxp")?.to_vec();
    let original_count = read_u16_be(&maxp, 4)?;
    let num_hmetrics = read_u16_be(&hhea, 34)? as usize;
    let original_hmtx = table(b"hmtx")?;
    let original_loca = table(b"loca")?;
    let mut glyf = table(b"glyf")?.to_vec();
    let long_loca = read_u16_be(&head, 50)? == 1;
    let mut loca = Vec::with_capacity((usize::from(original_count) + 1) * 4);
    for i in 0..=usize::from(original_count) {
        let offset = if long_loca {
            read_u32_be(original_loca, i * 4)?
        } else {
            u32::from(read_u16_be(original_loca, i * 2)?) * 2
        };
        if offset as usize > glyf.len() {
            return None;
        }
        loca.extend_from_slice(&offset.to_be_bytes());
    }
    // Discard any trailing table padding before appending the first outline.
    glyf.truncate(read_u32_be(&loca, loca.len().checked_sub(4)?)? as usize);
    let mut hmtx = Vec::with_capacity(usize::from(original_count) * 4);
    for gid in 0..usize::from(original_count) {
        let adv = read_u16_be(original_hmtx, gid.min(num_hmetrics.checked_sub(1)?) * 4)?;
        let lsb = if gid < num_hmetrics {
            read_i16_be(original_hmtx, gid * 4 + 2)?
        } else {
            read_i16_be(original_hmtx, num_hmetrics * 4 + (gid - num_hmetrics) * 2)?
        };
        hmtx.extend_from_slice(&adv.to_be_bytes());
        hmtx.extend_from_slice(&lsb.to_be_bytes());
    }
    let mut count = original_count;
    let mut max_components = read_u16_be(&maxp, 28)?;
    let mut max_advance = read_u16_be(&hhea, 10)?;
    let mut composited: HashMap<(Vec<Component>, u16), u16> = HashMap::new();
    let mut resolved = Vec::with_capacity(lines.len());
    for line in lines {
        let Some(line) = line else {
            resolved.push(None);
            continue;
        };
        let mut result = Vec::with_capacity(line.len());
        for cluster in line {
            let single = match cluster.components.as_slice() {
                [c] if c.x == 0
                    && c.y == 0
                    && face.glyph_hor_advance(GlyphId(c.gid)) == Some(cluster.advance) =>
                {
                    Some(c.gid)
                }
                _ => None,
            };
            let gid = if let Some(gid) = single {
                gid
            } else if let Some(&gid) =
                composited.get(&(cluster.components.clone(), cluster.advance))
            {
                gid
            } else {
                let mut records = Vec::new();
                let mut bbox: Option<[i16; 4]> = None;
                for c in &cluster.components {
                    // Space and join controls can have no outline. Their advance
                    // is still reflected in the cluster's metrics.
                    let Some(b) = face.glyph_bounding_box(GlyphId(c.gid)) else {
                        continue;
                    };
                    let x = i16::try_from(c.x).ok()?;
                    let y = i16::try_from(c.y).ok()?;
                    let bounds = [
                        b.x_min.checked_add(x)?,
                        b.y_min.checked_add(y)?,
                        b.x_max.checked_add(x)?,
                        b.y_max.checked_add(y)?,
                    ];
                    bbox = Some(match bbox {
                        Some(a) => [
                            a[0].min(bounds[0]),
                            a[1].min(bounds[1]),
                            a[2].max(bounds[2]),
                            a[3].max(bounds[3]),
                        ],
                        None => bounds,
                    });
                    records.push((c.gid, x, y));
                }
                let gid = count;
                count = count.checked_add(1)?;
                let bounds = bbox.unwrap_or([0; 4]);
                if !records.is_empty() {
                    // Composite header and 16-bit, unscaled XY component offsets.
                    glyf.extend_from_slice(&(-1i16).to_be_bytes());
                    for v in bounds {
                        glyf.extend_from_slice(&v.to_be_bytes());
                    }
                    for (i, (component_gid, x, y)) in records.iter().enumerate() {
                        let flags = 0x1003u16 | if i + 1 < records.len() { 0x0020 } else { 0 };
                        glyf.extend_from_slice(&flags.to_be_bytes());
                        glyf.extend_from_slice(&component_gid.to_be_bytes());
                        glyf.extend_from_slice(&x.to_be_bytes());
                        glyf.extend_from_slice(&y.to_be_bytes());
                    }
                    if !glyf.len().is_multiple_of(2) {
                        glyf.push(0);
                    }
                }
                loca.extend_from_slice(&u32::try_from(glyf.len()).ok()?.to_be_bytes());
                hmtx.extend_from_slice(&cluster.advance.to_be_bytes());
                hmtx.extend_from_slice(&bounds[0].to_be_bytes());
                max_components = max_components.max(u16::try_from(records.len()).ok()?);
                max_advance = max_advance.max(cluster.advance);
                let right_bearing =
                    i16::try_from(i32::from(cluster.advance) - i32::from(bounds[2])).ok()?;
                for (offset, candidate, is_min) in [
                    (12, bounds[0], true),
                    (14, right_bearing, true),
                    (16, bounds[2], false),
                ] {
                    let original = read_i16_be(&hhea, offset)?;
                    let value = if is_min {
                        original.min(candidate)
                    } else {
                        original.max(candidate)
                    };
                    hhea.get_mut(offset..offset + 2)?
                        .copy_from_slice(&value.to_be_bytes());
                }
                for (i, v) in bounds.into_iter().enumerate() {
                    let offset = 36 + i * 2;
                    let original = read_i16_be(&head, offset)?;
                    let bound = if i < 2 {
                        original.min(v)
                    } else {
                        original.max(v)
                    };
                    head.get_mut(offset..offset + 2)?
                        .copy_from_slice(&bound.to_be_bytes());
                }
                composited.insert((cluster.components, cluster.advance), gid);
                gid
            };
            result.push(ResolvedCluster {
                gid,
                logical: cluster.logical,
                advance: cluster.advance,
            });
        }
        resolved.push(Some(result));
    }
    if count == original_count {
        return Some((raw.to_vec(), resolved));
    }
    head.get_mut(50..52)?.copy_from_slice(&1i16.to_be_bytes()); // long loca
    hhea.get_mut(10..12)?
        .copy_from_slice(&max_advance.to_be_bytes());
    hhea.get_mut(34..36)?.copy_from_slice(&count.to_be_bytes());
    maxp.get_mut(4..6)?.copy_from_slice(&count.to_be_bytes());
    // The new composites may contain any original glyph types. Use conservative
    // upper bounds for the maxp point/contour fields and increment nesting depth.
    for (simple, composite) in [(6, 10), (8, 12)] {
        let max = read_u16_be(&maxp, simple)?.max(read_u16_be(&maxp, composite)?);
        maxp.get_mut(composite..composite + 2)?
            .copy_from_slice(&max.saturating_mul(max_components).to_be_bytes());
    }
    maxp.get_mut(28..30)?
        .copy_from_slice(&max_components.to_be_bytes());
    let depth = read_u16_be(&maxp, 30)?.checked_add(1)?;
    maxp.get_mut(30..32)?.copy_from_slice(&depth.to_be_bytes());
    let mut tables = BTreeMap::from([
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"maxp", maxp),
        (*b"glyf", glyf),
        (*b"loca", loca),
        (*b"hmtx", hmtx),
    ]);
    for tag in [
        b"cmap", b"name", b"OS/2", b"cvt ", b"fpgm", b"prep", b"gasp",
    ] {
        if let Some(data) = table(tag) {
            tables.insert(*tag, data.to_vec());
        }
    }
    if let Some(post) = table(b"post") {
        // Format 3 contains no glyph-name array that would need extending.
        let mut post = post.get(..32)?.to_vec();
        post[..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
        tables.insert(*b"post", post);
    }
    Some((build_sfnt(tables)?, resolved))
}

fn checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, chunk| {
        let mut word = [0; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

fn build_sfnt(mut tables: BTreeMap<[u8; 4], Vec<u8>>) -> Option<Vec<u8>> {
    tables.get_mut(b"head")?.get_mut(8..12)?.fill(0);
    let n = u16::try_from(tables.len()).ok()?;
    let exponent = n.ilog2() as u16;
    let search = (1u16 << exponent) * 16;
    let mut out = vec![0u8; 12 + tables.len() * 16];
    out[..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    out[4..6].copy_from_slice(&n.to_be_bytes());
    out[6..8].copy_from_slice(&search.to_be_bytes());
    out[8..10].copy_from_slice(&exponent.to_be_bytes());
    out[10..12].copy_from_slice(&(n * 16 - search).to_be_bytes());
    let mut head_offset = None;
    for (i, (tag, data)) in tables.iter().enumerate() {
        let off = u32::try_from(out.len()).ok()?;
        let len = u32::try_from(data.len()).ok()?;
        let record = 12 + i * 16;
        out[record..record + 4].copy_from_slice(tag);
        out[record + 4..record + 8].copy_from_slice(&checksum(data).to_be_bytes());
        out[record + 8..record + 12].copy_from_slice(&off.to_be_bytes());
        out[record + 12..record + 16].copy_from_slice(&len.to_be_bytes());
        if tag == b"head" {
            head_offset = Some(out.len());
        }
        out.extend_from_slice(data);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    }
    let adj = 0xB1B0_AFBAu32.wrapping_sub(checksum(&out));
    let offset = head_offset? + 8;
    out[offset..offset + 4].copy_from_slice(&adj.to_be_bytes());
    Some(out)
}

/// Recompute table checksums after the parent subsetter blanks unused outlines.
pub(super) fn rechecksum(raw: &[u8]) -> Option<Vec<u8>> {
    let directory = parse_tables(raw)?;
    let mut tables = BTreeMap::new();
    for (tag, r) in directory {
        if tag == *b"DSIG" {
            continue;
        } // the original signature no longer applies to a subset
        tables.insert(tag, raw.get(r.offset..r.offset + r.length)?.to_vec());
    }
    build_sfnt(tables)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BENGALI_FONT: &[u8] =
        include_bytes!("../../tests/fixtures/PaperbatBengaliTest-Regular.ttf");
    const SAMPLE: &str = "ক্ষিত্র জ্ঞান শ্রদ্ধা কি কো র্কি চাঁদ ক্\u{200c}ষ ক্\u{200d}ষ ১২৩। বাংলা";

    #[derive(Debug, PartialEq)]
    enum PathCommand {
        Move(f32, f32),
        Line(f32, f32),
        Quad(f32, f32, f32, f32),
        Curve(f32, f32, f32, f32, f32, f32),
        Close,
    }

    #[derive(Default)]
    struct Outline {
        commands: Vec<PathCommand>,
        offset: (f32, f32),
    }

    impl rustybuzz::ttf_parser::OutlineBuilder for Outline {
        fn move_to(&mut self, x: f32, y: f32) {
            self.commands
                .push(PathCommand::Move(x + self.offset.0, y + self.offset.1));
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.commands
                .push(PathCommand::Line(x + self.offset.0, y + self.offset.1));
        }
        fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
            self.commands.push(PathCommand::Quad(
                x1 + self.offset.0,
                y1 + self.offset.1,
                x + self.offset.0,
                y + self.offset.1,
            ));
        }
        fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
            self.commands.push(PathCommand::Curve(
                x1 + self.offset.0,
                y1 + self.offset.1,
                x2 + self.offset.0,
                y2 + self.offset.1,
                x + self.offset.0,
                y + self.offset.1,
            ));
        }
        fn close(&mut self) {
            self.commands.push(PathCommand::Close);
        }
    }

    #[test]
    fn shaping_preserves_logical_clusters_and_generates_positioned_outlines() {
        let face = rustybuzz::Face::from_slice(BENGALI_FONT, 0).unwrap();
        let shaped = shape_line(BENGALI_FONT, SAMPLE).unwrap();
        assert_eq!(
            shaped
                .iter()
                .map(|g| g.logical.as_str())
                .collect::<String>(),
            SAMPLE
        );
        assert!(
            shaped
                .iter()
                .any(|g| g.logical == "কি" && g.components.len() > 1),
            "pre-base i matra must be shaped together with its consonant"
        );
        assert!(shaped.iter().any(|g| g.logical.contains("ক্ষ") && g.components.len() < g.logical.chars().count()), "conjunct should use substituted glyphs rather than nominal letters/virama");
        let (compiled, output) =
            compile_clusters(BENGALI_FONT, vec![Some(shaped.clone())]).unwrap();
        let compiled_face = rustybuzz::ttf_parser::Face::parse(&compiled, 0).unwrap();
        assert_eq!(checksum(&compiled), 0xB1B0_AFBA);
        let output = output[0].as_ref().unwrap();
        assert!(output.iter().any(|g| g.gid >= face.number_of_glyphs()));
        for (src, dst) in shaped.iter().zip(output) {
            assert_eq!(src.logical, dst.logical);
            assert_eq!(
                compiled_face.glyph_hor_advance(GlyphId(dst.gid)),
                Some(src.advance)
            );
            // Every non-space cluster has actual drawable outlines in the compiled font.
            assert!(
                src.logical
                    .chars()
                    .all(|c| c.is_whitespace() || matches!(c, '\u{200c}' | '\u{200d}'))
                    || compiled_face.glyph_bounding_box(GlyphId(dst.gid)).is_some(),
                "missing outline for {:?}",
                src.logical
            );
        }
        // Every substantive glyph from the shape is still visible after the existing
        // PDF subsetter removes all unrelated outlines, including composite dependencies.
        let used: Vec<_> = output.iter().map(|g| g.gid).collect();
        let embedded = rechecksum(&super::super::blank_unused_glyphs(&compiled, &used)).unwrap();
        let embedded_face = rustybuzz::ttf_parser::Face::parse(&embedded, 0).unwrap();
        for (src, dst) in shaped.iter().zip(output) {
            let mut expected = Outline::default();
            for c in &src.components {
                expected.offset = (c.x as f32, c.y as f32);
                face.outline_glyph(GlyphId(c.gid), &mut expected);
            }
            let mut actual = Outline::default();
            embedded_face.outline_glyph(GlyphId(dst.gid), &mut actual);
            assert_eq!(
                actual.commands, expected.commands,
                "embedded outline differs from independently positioned shaped glyphs: {:?}",
                src.logical
            );
        }
    }
}
