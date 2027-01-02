use crate::{PdfError, Result};
use hayro::{
    RenderCache, RenderSettings,
    hayro_interpret::{InterpreterSettings, TransformExt},
    hayro_syntax::{Pdf, page::Page},
    kurbo::Affine,
    render_into,
    vello_cpu::{
        Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit,
        color::palette::css::WHITE,
    },
};
use image::{
    DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat, RgbImage,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageExportFormat {
    Png,
    Jpeg,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderedPage {
    pub page_number: u32,
    pub width: u32,
    pub height: u32,
    pub png_bytes: Vec<u8>,
}

const MAX_RENDER_DIM: f32 = 8192.0;
const MAX_RENDER_PIXELS: f64 = 36_000_000.0;

/// Clamp render scale so page pixel dimensions always fit safely within `1..=8192`
/// per side and `<= 24M` total pixels, avoiding `u16` truncation and OOM aborts in `hayro`.
pub(crate) fn safe_render_scale(
    page_w: f32,
    page_h: f32,
    requested_scale: f32,
    min_scale: f32,
    max_scale: f32,
) -> f32 {
    let w = if page_w.is_finite() {
        page_w.abs().max(1.0)
    } else {
        595.0
    };
    let h = if page_h.is_finite() {
        page_h.abs().max(1.0)
    } else {
        842.0
    };
    let req = if requested_scale.is_finite() {
        requested_scale
    } else {
        1.0
    };
    let mut s = req.clamp(min_scale, max_scale);
    let max_dim = w.max(h);
    let min_dim = w.min(h);
    let cap_dim = MAX_RENDER_DIM / max_dim;
    let cap_px = (MAX_RENDER_PIXELS / (w as f64 * h as f64)).sqrt() as f32;
    let cap = cap_dim.min(cap_px).min(u16::MAX as f32 / max_dim);
    s = s.min(cap);
    if min_dim * s < 1.0 {
        let bumped = (1.0 / min_dim).min(cap_dim);
        if max_dim * bumped <= MAX_RENDER_DIM
            && (w as f64 * bumped as f64) * (h as f64 * bumped as f64) <= MAX_RENDER_PIXELS
        {
            s = bumped;
        }
    }
    s
}

/// Round target pixel dimensions instead of truncating (`as u16`) so the rendered
/// bitmap matches physical display pixels without 1-2 px resampling drift.
pub(crate) fn rounded_render_dimensions(page_w: f32, page_h: f32, eff_scale: f32) -> (u16, u16) {
    let w = if page_w.is_finite() {
        page_w.abs().max(1.0)
    } else {
        595.0
    };
    let h = if page_h.is_finite() {
        page_h.abs().max(1.0)
    } else {
        842.0
    };
    let s = if eff_scale.is_finite() {
        eff_scale.max(0.0)
    } else {
        1.0
    };
    let target_w = (w * s).round().clamp(1.0, MAX_RENDER_DIM) as u16;
    let target_h = (h * s).round().clamp(1.0, MAX_RENDER_DIM) as u16;
    (target_w, target_h)
}

fn render_page_pixmap<'a>(page: &'a Page<'a>, cache: &RenderCache<'a>, eff_scale: f32) -> Pixmap {
    let (pw, ph) = page.render_dimensions();
    let (target_w, target_h) = rounded_render_dimensions(pw, ph, eff_scale);
    let mut ctx = RenderContext::new(target_w, target_h);
    let transform = Affine::scale_non_uniform(
        f64::from(target_w) / f64::from(pw.max(1e-3)),
        f64::from(target_h) / f64::from(ph.max(1e-3)),
    ) * page.initial_transform(true).to_kurbo();
    render_into(
        page,
        cache,
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &mut ctx,
        transform,
    );
    ctx.flush();

    let mut pixmap = Pixmap::new(target_w, target_h);
    ctx.render_with(
        &mut pixmap,
        &mut Resources::default(),
        RasterizerSettings {
            target_init: TargetInit::Clear(WHITE),
            ..Default::default()
        },
    );
    pixmap
}

fn pixmap_to_rgb_image(pixmap: &hayro::vello_cpu::Pixmap) -> Result<RgbImage> {
    let width = pixmap.width() as u32;
    let height = pixmap.height() as u32;
    let raw = pixmap.data_as_u8_slice();

    // Rendered against opaque white paper, so pixels are already composited RGB.
    let pixel_count = (width as usize).saturating_mul(height as usize);
    let mut out = Vec::with_capacity(pixel_count.saturating_mul(3));
    for px in raw.as_chunks::<4>().0 {
        out.extend_from_slice(&[px[0], px[1], px[2]]);
    }

    RgbImage::from_raw(width, height, out)
        .ok_or_else(|| PdfError::Render("Failed to construct RGB buffer from pixmap".into()))
}

fn encode_fast_rgb_png(rgb: &RgbImage) -> Result<Vec<u8>> {
    let mut png_bytes =
        Vec::with_capacity((rgb.width() as usize * rgb.height() as usize) / 4 + 256);
    let encoder = PngEncoder::new_with_quality(
        Cursor::new(&mut png_bytes),
        CompressionType::Fast,
        FilterType::Sub,
    );
    encoder.write_image(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
        ExtendedColorType::Rgb8,
    )?;
    Ok(png_bytes)
}

pub(crate) fn encode_rgb_png(rgb: &RgbImage) -> Result<Vec<u8>> {
    encode_fast_rgb_png(rgb)
}

const MAX_XOBJECT_IMAGE_DIM: i64 = 65_535;
const MAX_XOBJECT_IMAGE_PIXELS: i64 = 256_000_000;

fn validate_image_dimensions(pdf_bytes: &[u8]) -> Result<()> {
    let Ok(doc) = lopdf::Document::load_mem(pdf_bytes) else {
        return Ok(());
    };
    for obj in doc.objects.values() {
        let dict = match obj {
            lopdf::Object::Stream(s) => &s.dict,
            lopdf::Object::Dictionary(d) => d,
            _ => continue,
        };
        let is_image = dict
            .get(b"Subtype")
            .ok()
            .and_then(|o| o.as_name().ok())
            .is_some_and(|n| n == b"Image");
        if !is_image {
            continue;
        }
        let w = dict
            .get(b"Width")
            .ok()
            .and_then(|o| o.as_i64().ok())
            .or_else(|| dict.get(b"W").ok().and_then(|o| o.as_i64().ok()));
        let h = dict
            .get(b"Height")
            .ok()
            .and_then(|o| o.as_i64().ok())
            .or_else(|| dict.get(b"H").ok().and_then(|o| o.as_i64().ok()));
        if let (Some(w), Some(h)) = (w, h)
            && (w < 0
                || h < 0
                || w > MAX_XOBJECT_IMAGE_DIM
                || h > MAX_XOBJECT_IMAGE_DIM
                || w.saturating_mul(h) > MAX_XOBJECT_IMAGE_PIXELS)
        {
            return Err(PdfError::InvalidInput(format!(
                "Image dimensions ({w}x{h}) exceed safe rendering limits"
            )));
        }
    }
    Ok(())
}

pub(crate) fn parse_pdf(mut pdf_bytes: Vec<u8>) -> Result<Pdf> {
    crate::load::normalize_xref(&mut pdf_bytes);
    validate_image_dimensions(&pdf_bytes)?;
    Pdf::new(Arc::new(pdf_bytes))
        .map_err(|e| PdfError::Render(format!("Could not parse PDF for rendering: {e:?}")))
}

/// Render one page directly to RGB onto white paper reusing a parsed `Pdf` and `RenderCache`.
/// `scale` is relative to 72 DPI and clamped safely to `0.15..=max_scale` and pixel budgets.
pub(crate) fn render_page_rgb_from_pdf<'a>(
    pdf: &'a Pdf,
    cache: &RenderCache<'a>,
    page_1based: u32,
    scale: f32,
    max_scale: f32,
) -> Result<RgbImage> {
    let pages = pdf.pages();
    let total = pages.len() as u32;
    if page_1based == 0 || page_1based > total {
        return Err(PdfError::PageOutOfRange {
            page: page_1based,
            total,
        });
    }

    let page = &pages[(page_1based - 1) as usize];
    let (pw, ph) = page.render_dimensions();
    let eff_scale = safe_render_scale(pw, ph, scale, 0.15, max_scale);
    let pixmap = render_page_pixmap(page, cache, eff_scale);
    pixmap_to_rgb_image(&pixmap)
}

pub fn render_page_png_from_bytes(
    pdf_bytes: Vec<u8>,
    page_1based: u32,
    scale: f32,
) -> Result<RenderedPage> {
    let pdf = parse_pdf(pdf_bytes)?;
    let pages = pdf.pages();
    let total = pages.len() as u32;
    if page_1based == 0 || page_1based > total {
        return Err(PdfError::PageOutOfRange {
            page: page_1based,
            total,
        });
    }
    let page = &pages[(page_1based - 1) as usize];
    let (pw, ph) = page.render_dimensions();
    let eff_scale = safe_render_scale(pw, ph, scale, 0.15, 6.0);
    let cache = RenderCache::new();
    let pixmap = render_page_pixmap(page, &cache, eff_scale);
    let rgb = pixmap_to_rgb_image(&pixmap)?;
    let width = rgb.width();
    let height = rgb.height();
    let png_bytes = encode_fast_rgb_png(&rgb)?;

    Ok(RenderedPage {
        page_number: page_1based,
        width,
        height,
        png_bytes,
    })
}

pub fn render_page_png(path: &Path, page_1based: u32, scale: f32) -> Result<RenderedPage> {
    let bytes = crate::load::read(path)?;
    render_page_png_from_bytes(bytes, page_1based, scale)
}

const MAX_CACHED_DOCS: usize = 4;
const MAX_CACHED_PAGES: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
struct DocKey {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
}

impl DocKey {
    fn from_path(path: &Path) -> Result<Self> {
        let meta = std::fs::metadata(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            len: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PageKey {
    doc: DocKey,
    page: u32,
    scale_milli: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RenderCacheStats {
    pub doc_hits: u64,
    pub doc_misses: u64,
    pub page_hits: u64,
    pub page_misses: u64,
}

struct CachedDoc {
    key: DocKey,
    pdf: Arc<Pdf>,
}

struct RenderCacheInner {
    docs: VecDeque<CachedDoc>,
    pages: VecDeque<(PageKey, Arc<RenderedPage>)>,
    stats: RenderCacheStats,
}

#[derive(Clone, Default)]
pub struct PdfRenderCache {
    inner: Arc<Mutex<RenderCacheInner>>,
}

impl Default for RenderCacheInner {
    fn default() -> Self {
        Self {
            docs: VecDeque::with_capacity(MAX_CACHED_DOCS),
            pages: VecDeque::with_capacity(MAX_CACHED_PAGES),
            stats: RenderCacheStats::default(),
        }
    }
}

impl PdfRenderCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stats(&self) -> RenderCacheStats {
        self.inner.lock().map(|g| g.stats).unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.docs.clear();
            guard.pages.clear();
        }
    }

    fn get_or_load_doc(&self, key: &DocKey) -> Result<Arc<Pdf>> {
        if let Ok(mut guard) = self.inner.lock()
            && let Some(pos) = guard.docs.iter().position(|d| &d.key == key)
        {
            let entry = guard.docs.remove(pos).expect("position valid");
            let pdf = Arc::clone(&entry.pdf);
            guard.docs.push_back(entry);
            guard.stats.doc_hits += 1;
            return Ok(pdf);
        }

        let pdf = Arc::new(parse_pdf(crate::load::read(&key.path)?)?);

        if let Ok(mut guard) = self.inner.lock() {
            guard.stats.doc_misses += 1;
            guard.docs.retain(|d| d.key.path != key.path);
            if guard.docs.len() >= MAX_CACHED_DOCS {
                guard.docs.pop_front();
            }
            guard.docs.push_back(CachedDoc {
                key: key.clone(),
                pdf: Arc::clone(&pdf),
            });
            guard
                .pages
                .retain(|(pk, _)| pk.doc.path != key.path || &pk.doc == key);
        }
        Ok(pdf)
    }

    pub fn render_page_png(
        &self,
        path: &Path,
        page_1based: u32,
        scale: f32,
    ) -> Result<Arc<RenderedPage>> {
        let clamped_scale = scale.clamp(0.15, 6.0);
        let scale_milli = (clamped_scale * 1000.0).round() as u32;
        let doc_key = DocKey::from_path(path)?;
        let page_key = PageKey {
            doc: doc_key.clone(),
            page: page_1based,
            scale_milli,
        };

        if let Ok(mut guard) = self.inner.lock()
            && let Some(pos) = guard.pages.iter().position(|(k, _)| k == &page_key)
        {
            let (k, v) = guard.pages.remove(pos).expect("position valid");
            let out = Arc::clone(&v);
            guard.pages.push_back((k, v));
            guard.stats.page_hits += 1;
            return Ok(out);
        }

        let pdf = self.get_or_load_doc(&doc_key)?;
        let pages = pdf.pages();
        let total = pages.len() as u32;
        if page_1based == 0 || page_1based > total {
            return Err(PdfError::PageOutOfRange {
                page: page_1based,
                total,
            });
        }

        let page = &pages[(page_1based - 1) as usize];
        let (pw, ph) = page.render_dimensions();
        let eff_scale = safe_render_scale(pw, ph, clamped_scale, 0.15, 6.0);
        let cache = RenderCache::new();
        let pixmap = render_page_pixmap(page, &cache, eff_scale);
        let rgb = pixmap_to_rgb_image(&pixmap)?;
        let width = rgb.width();
        let height = rgb.height();
        let png_bytes = encode_fast_rgb_png(&rgb)?;

        let rendered = Arc::new(RenderedPage {
            page_number: page_1based,
            width,
            height,
            png_bytes,
        });

        if let Ok(mut guard) = self.inner.lock() {
            guard.stats.page_misses += 1;
            guard.pages.retain(|(k, _)| k != &page_key);
            if guard.pages.len() >= MAX_CACHED_PAGES {
                guard.pages.pop_front();
            }
            guard.pages.push_back((page_key, Arc::clone(&rendered)));
        }

        Ok(rendered)
    }
}

pub fn export_pages_to_images(
    input: &Path,
    output_dir: &Path,
    format: ImageExportFormat,
    dpi: f32,
    pages: Option<&[u32]>,
) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(output_dir)?;
    let bytes = crate::load::read(input)?;
    let pdf = Pdf::new(Arc::new(bytes))
        .map_err(|e| PdfError::Render(format!("Could not parse PDF for export: {e:?}")))?;

    let all_pages = pdf.pages();
    let total = all_pages.len() as u32;
    let target_pages: Vec<u32> = match pages {
        Some(list) if !list.is_empty() => {
            for &p in list {
                if p == 0 || p > total {
                    return Err(PdfError::PageOutOfRange { page: p, total });
                }
            }
            list.to_vec()
        }
        _ => (1..=total).collect(),
    };

    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "page".into());

    let cache = RenderCache::new();

    let mut written = Vec::with_capacity(target_pages.len());
    for p in target_pages {
        let page = &all_pages[(p - 1) as usize];
        let (pw, ph) = page.render_dimensions();
        let eff_scale = safe_render_scale(pw, ph, dpi / 72.0, 0.5, 8.5);
        let pixmap = render_page_pixmap(page, &cache, eff_scale);
        let rgb = pixmap_to_rgb_image(&pixmap)?;
        let dyn_img = DynamicImage::ImageRgb8(rgb);

        let ext = match format {
            ImageExportFormat::Png => "png",
            ImageExportFormat::Jpeg => "jpg",
        };
        let out_path = output_dir.join(format!("{stem}_page_{p:03}.{ext}"));
        match format {
            ImageExportFormat::Png => dyn_img.save_with_format(&out_path, ImageFormat::Png)?,
            ImageExportFormat::Jpeg => dyn_img.save_with_format(&out_path, ImageFormat::Jpeg)?,
        }
        written.push(out_path);
    }

    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::{MAX_RENDER_DIM, MAX_RENDER_PIXELS, rounded_render_dimensions, safe_render_scale};

    #[test]
    fn rounded_render_dimensions_avoids_truncation_drift() {
        assert_eq!(rounded_render_dimensions(595.0, 842.0, 1.25), (744, 1053));
        assert_eq!(rounded_render_dimensions(595.28, 841.89, 1.0), (595, 842));
        assert_eq!(rounded_render_dimensions(595.28, 841.89, 1.25), (744, 1052));
        assert_eq!(rounded_render_dimensions(0.2, 0.2, 0.5), (1, 1));
    }

    #[test]
    fn safe_render_scale_keeps_dimensions_bounded() {
        // Normal A4 page stays at requested scale.
        let s_a4 = safe_render_scale(595.0, 842.0, 1.5, 0.15, 4.0);
        assert!((s_a4 - 1.5).abs() < 1e-4);

        // 381 km monster page clamps cleanly below MAX_RENDER_DIM and MAX_RENDER_PIXELS.
        let monster = 1_080_000_000.0_f32;
        let s_mon = safe_render_scale(monster, monster, 1.5, 0.15, 4.0);
        let mw = monster * s_mon;
        let mh = monster * s_mon;
        assert!(mw <= MAX_RENDER_DIM + 1.0 && mh <= MAX_RENDER_DIM + 1.0);
        assert!((mw as f64) * (mh as f64) <= MAX_RENDER_PIXELS * 1.01);

        // Extreme aspect ratio does not overflow u16.
        let s_ext = safe_render_scale(1_000_000.0, 10.0, 2.0, 0.15, 4.0);
        assert!(1_000_000.0 * s_ext <= MAX_RENDER_DIM + 1.0);

        // Sub-1pt tiny page bumps up safely so it never truncates to 0px.
        let s_tiny = safe_render_scale(0.2, 0.2, 1.0, 0.15, 4.0);
        assert!((1.0 * s_tiny) >= 1.0);
        assert!(s_tiny * 0.2 <= MAX_RENDER_DIM);

        // HiDPI zoom (e.g. 2.5x zoom on 2x Retina = 5.0x) stays crisp up to 6.0x on A4.
        let s_hidpi = safe_render_scale(595.0, 842.0, 5.0, 0.15, 6.0);
        assert!((s_hidpi - 5.0).abs() < 1e-4);
    }
}
