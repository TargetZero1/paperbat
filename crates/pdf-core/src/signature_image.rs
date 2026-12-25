//! Turns a photo or scan of a handwritten signature into a tightly cropped transparent PNG.
//!
//! The paper is estimated locally, tile by tile, so shadows and uneven phone-camera lighting do
//! not end up in the result.

use crate::{NormalizedRect, PdfError, Result, RgbColor};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage, imageops::FilterType};
use serde::Deserialize;
use std::io::Cursor;

/// Longest side kept: plenty for print at signature size, small enough to stay interactive.
const MAX_SIDE: u32 = 1600;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SignatureExtractOptions {
    /// 0.0 keeps only the darkest strokes, 1.0 also keeps very faint ones.
    pub sensitivity: Option<f32>,
    /// Repaint the strokes in this color; `None` keeps the original ink.
    pub ink: Option<RgbColor>,
    /// Region of the (upright) image to look at.
    pub crop: Option<NormalizedRect>,
    /// Keep the background and only crop.
    pub keep_background: bool,
}

#[derive(Debug, Clone)]
pub struct ExtractedSignature {
    pub png_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

fn no_signature() -> PdfError {
    PdfError::InvalidInput(
        "No signature found in this image. Crop closer to it or raise the sensitivity.".into(),
    )
}

fn decode_upright(bytes: &[u8]) -> Result<DynamicImage> {
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    Ok(img)
}

fn crop_to(img: DynamicImage, r: NormalizedRect) -> DynamicImage {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let x = (r.x.clamp(0.0, 1.0) * w) as u32;
    let y = (r.y.clamp(0.0, 1.0) * h) as u32;
    let cw = (r.width.clamp(0.0, 1.0) * w).round() as u32;
    let ch = (r.height.clamp(0.0, 1.0) * h).round() as u32;
    let x = x.min(img.width() - 1);
    let y = y.min(img.height() - 1);
    img.crop_imm(
        x,
        y,
        cw.clamp(1, img.width() - x),
        ch.clamp(1, img.height() - y),
    )
}

/// Paper color for every pixel, interpolated from a coarse grid of bright percentiles.
struct Paper {
    cols: usize,
    rows: usize,
    tile: f32,
    grid: Vec<[f32; 3]>,
}

impl Paper {
    fn estimate(img: &RgbaImage) -> Self {
        let (w, h) = img.dimensions();
        let tile = (w.max(h) / 24).max(12);
        let cols = w.div_ceil(tile) as usize;
        let rows = h.div_ceil(tile) as usize;
        let mut raw = Vec::with_capacity(cols * rows);
        for row in 0..rows as u32 {
            for col in 0..cols as u32 {
                let mut hist = [[0u32; 256]; 3];
                let mut count = 0u32;
                for y in row * tile..((row + 1) * tile).min(h) {
                    for x in col * tile..((col + 1) * tile).min(w) {
                        let px = img.get_pixel(x, y);
                        for c in 0..3 {
                            hist[c][px[c] as usize] += 1;
                        }
                        count += 1;
                    }
                }
                raw.push(hist.map(|channel| {
                    let mut left = count * 15 / 100;
                    let mut level = 255usize;
                    while level > 0 && channel[level] <= left {
                        left -= channel[level];
                        level -= 1;
                    }
                    level as f32
                }));
            }
        }

        // Median over neighbors drops tiles filled by a thick stroke or a stamp.
        let neighbors = |src: &[[f32; 3]], col: usize, row: usize, c: usize| -> Vec<f32> {
            (row.saturating_sub(1)..=(row + 1).min(rows - 1))
                .flat_map(|r| {
                    (col.saturating_sub(1)..=(col + 1).min(cols - 1)).map(move |k| r * cols + k)
                })
                .map(|i| src[i][c])
                .collect()
        };
        let filter = |src: &[[f32; 3]], f: &dyn Fn(Vec<f32>) -> f32| -> Vec<[f32; 3]> {
            (0..rows * cols)
                .map(|i| [0, 1, 2].map(|c| f(neighbors(src, i % cols, i / cols, c))))
                .collect()
        };
        let median = filter(&raw, &|mut v| {
            v.sort_by(f32::total_cmp);
            v[v.len() / 2]
        });
        let grid = filter(&median, &|v| v.iter().sum::<f32>() / v.len() as f32);
        Self {
            cols,
            rows,
            tile: tile as f32,
            grid,
        }
    }

    fn at(&self, x: u32, y: u32) -> [f32; 3] {
        let axis = |v: u32, n: usize| {
            let f = ((v as f32 + 0.5) / self.tile - 0.5).clamp(0.0, (n - 1) as f32);
            let i = f as usize;
            (i, (i + 1).min(n - 1), f - i as f32)
        };
        let (x0, x1, fx) = axis(x, self.cols);
        let (y0, y1, fy) = axis(y, self.rows);
        [0, 1, 2].map(|c| {
            let g = |col: usize, row: usize| self.grid[row * self.cols + col][c];
            let top = g(x0, y0) + (g(x1, y0) - g(x0, y0)) * fx;
            let bottom = g(x0, y1) + (g(x1, y1) - g(x0, y1)) * fx;
            (top + (bottom - top) * fy).max(1.0)
        })
    }
}

struct Component {
    pixels: Vec<usize>,
    /// Half the widest stroke in the group.
    depth: u32,
    /// Strongest alpha in the group.
    peak: f32,
    touches_edge: bool,
    /// Lies along the frame, like the table around a sheet.
    framing: bool,
}

/// Steps from each inked pixel to the nearest clear one, i.e. half the local stroke width.
fn stroke_depths(alpha: &[f32], w: usize, h: usize) -> Vec<u32> {
    let mut depth: Vec<u32> = alpha
        .iter()
        .map(|a| if *a > 0.0 { u32::MAX / 2 } else { 0 })
        .collect();
    for i in 0..depth.len() {
        if i % w > 0 {
            depth[i] = depth[i].min(depth[i - 1] + 1);
        }
        if i >= w {
            depth[i] = depth[i].min(depth[i - w] + 1);
        }
    }
    for i in (0..depth.len()).rev() {
        if i % w < w - 1 {
            depth[i] = depth[i].min(depth[i + 1] + 1);
        }
        if i / w < h - 1 {
            depth[i] = depth[i].min(depth[i + w] + 1);
        }
    }
    depth
}

/// 8-connected groups of pixels with a non-zero alpha.
fn components(alpha: &[f32], w: usize, h: usize) -> Vec<Component> {
    let depths = stroke_depths(alpha, w, h);
    let mut seen = vec![false; alpha.len()];
    let mut out = Vec::new();
    for start in 0..alpha.len() {
        if seen[start] || alpha[start] <= 0.0 {
            continue;
        }
        seen[start] = true;
        let mut pixels = vec![start];
        let mut next = 0;
        while next < pixels.len() {
            let (x, y) = (pixels[next] % w, pixels[next] / w);
            next += 1;
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let i = ny * w + nx;
                    if !seen[i] && alpha[i] > 0.0 {
                        seen[i] = true;
                        pixels.push(i);
                    }
                }
            }
        }
        let mut on_border = [0usize; 4];
        let mut peak = 0.0_f32;
        let mut depth = 0u32;
        for &i in &pixels {
            let (x, y) = (i % w, i / w);
            peak = peak.max(alpha[i]);
            depth = depth.max(depths[i]);
            for (n, hit) in on_border
                .iter_mut()
                .zip([x == 0, x == w - 1, y == 0, y == h - 1])
            {
                *n += usize::from(hit);
            }
        }
        let framing = on_border[..2].iter().any(|n| n * 10 >= h * 4)
            || on_border[2..].iter().any(|n| n * 10 >= w * 4);
        out.push(Component {
            pixels,
            depth,
            peak,
            touches_edge: on_border.iter().any(|n| *n > 0),
            framing,
        });
    }
    out
}

fn finish(mut img: RgbaImage, trim: bool) -> Result<ExtractedSignature> {
    if trim {
        let (w, h) = img.dimensions();
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for (x, y, px) in img.enumerate_pixels() {
            if px[3] > 24 {
                (x0, y0) = (x0.min(x), y0.min(y));
                (x1, y1) = (x1.max(x), y1.max(y));
            }
        }
        if x0 > x1 {
            return Err(no_signature());
        }
        let pad = (w.max(h) / 100).max(2);
        (x0, y0) = (x0.saturating_sub(pad), y0.saturating_sub(pad));
        (x1, y1) = ((x1 + pad).min(w - 1), (y1 + pad).min(h - 1));
        img = image::imageops::crop_imm(&img, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image();
    }
    let (width, height) = img.dimensions();
    let mut png_bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)?;
    Ok(ExtractedSignature {
        png_bytes,
        width,
        height,
    })
}

/// Lift the ink of a signature off its background.
pub fn extract_signature_image(
    bytes: &[u8],
    options: &SignatureExtractOptions,
) -> Result<ExtractedSignature> {
    let mut img = decode_upright(bytes)?;
    if img.width() == 0 || img.height() == 0 {
        return Err(no_signature());
    }
    if let Some(crop) = options.crop {
        img = crop_to(img, crop);
    }
    if img.width().max(img.height()) > MAX_SIDE {
        img = img.resize(MAX_SIDE, MAX_SIDE, FilterType::Triangle);
    }
    let mut rgba = img.to_rgba8();
    let ink = options.ink.map(|c| {
        let c = c.clamp();
        [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8)
    });
    if options.keep_background {
        return finish(rgba, false);
    }

    // Already cut out (e.g. a PNG exported earlier): only trim and recolor.
    let total = rgba.pixels().len();
    let clear = rgba.pixels().filter(|p| p[3] < 32).count();
    if clear * 20 > total {
        if let Some([r, g, b]) = ink {
            for px in rgba.pixels_mut() {
                (px[0], px[1], px[2]) = (r, g, b);
            }
        }
        return finish(rgba, true);
    }

    let (w, h) = rgba.dimensions();
    let paper = Paper::estimate(&rgba);
    // Pixel relative to the paper around it: 1.0 is bare paper, whatever the lighting.
    let relative = |x: u32, y: u32, px: &image::Rgba<u8>| {
        let bg = paper.at(x, y);
        [0, 1, 2].map(|c| (f32::from(px[c]) / bg[c]).min(1.0))
    };
    // The most absorbed channel sees blue, red and black ink equally well.
    let darkness: Vec<f32> = rgba
        .enumerate_pixels()
        .map(|(x, y, px)| {
            let rel = relative(x, y, px);
            1.0 - rel.into_iter().fold(1.0, f32::min)
        })
        .collect();

    // Paper grain and sensor noise set the floor; the ink level comes from what rises above it.
    let mut sorted = darkness.clone();
    sorted.sort_by(f32::total_cmp);
    let floor = (sorted[total / 2] * 3.0).clamp(0.07, 0.25);
    let first_ink = sorted.partition_point(|d| *d <= floor * 1.6);
    let ink_pixels = &sorted[first_ink..];
    if ink_pixels.len() < 12 {
        return Err(no_signature());
    }
    let ink_level = ink_pixels[ink_pixels.len() * 3 / 4];
    let s = options.sensitivity.unwrap_or(0.5).clamp(0.0, 1.0);
    let low = (ink_level * (0.55 - 0.43 * s)).max(floor);
    let high = low + ink_level * 0.35;
    let mut alpha: Vec<f32> = darkness
        .iter()
        .map(|d| ((d - low) / (high - low)).clamp(0.0, 1.0))
        .collect();

    let groups = components(&alpha, w as usize, h as usize);
    // The largest mark clear of the edges tells how wide the pen is.
    let pen = groups
        .iter()
        .filter(|g| !g.touches_edge)
        .max_by_key(|g| g.pixels.len())
        .map(|g| g.depth as usize);
    // Shadows and table corners run out of the picture and are wider than any stroke.
    let is_edge = |g: &Component| {
        g.framing || g.touches_edge && pen.is_some_and(|p| g.depth as usize > p * 3 / 2)
    };
    // A dot made by the pen covers at least its own width; anything smaller is dust.
    let speck = (total / 50_000).max(5).max(pen.map_or(0, |p| p * p));
    let is_noise = |g: &Component| g.pixels.len() < speck || g.peak < 0.7;
    let handwriting: usize = groups
        .iter()
        .filter(|g| !is_edge(g) && !is_noise(g))
        .map(|g| g.pixels.len())
        .sum();
    // A frame is only dropped when enough is left inside it to be the signature.
    let drop_edges = handwriting * 1000 >= total;
    for g in &groups {
        if is_noise(g) || (is_edge(g) && drop_edges) {
            for &i in &g.pixels {
                alpha[i] = 0.0;
            }
        }
    }

    let mut out = RgbaImage::new(w, h);
    for ((x, y, px), a) in rgba.enumerate_pixels().zip(alpha) {
        if a <= 0.0 {
            continue;
        }
        let [r, g, b] = ink.unwrap_or_else(|| {
            // Undo the mix with white paper so soft stroke edges carry no halo.
            relative(x, y, px)
                .map(|v| (((v - (1.0 - a)) / a).clamp(0.0, 1.0) * 255.0).round() as u8)
        });
        out.put_pixel(x, y, image::Rgba([r, g, b, (a * 255.0).round() as u8]));
    }
    finish(out, true)
}
