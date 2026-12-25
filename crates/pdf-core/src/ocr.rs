//! Offline OCR: recognizes text on scanned pages and adds it to the PDF as an invisible,
//! searchable and selectable text layer. The page image itself is never changed.
//!
//! The recognition models are loaded from disk. Nothing here ever touches the network.

use crate::edit_in_place::ensure_edit_standard_font;
use crate::page::{begin_overlay, displayed_size, winansi};
use crate::render::{parse_pdf, render_page_rgba};
use crate::{PdfError, Result};
use lopdf::{Document, Object, ObjectId, Stream, content::Operation, dictionary};
use ocrs::{ImageSource, TextItem, TextLine};
use serde::Serialize;
use std::path::Path;

/// File name of the text detection model inside the model directory.
pub const DETECTION_MODEL_FILE: &str = "text-detection.onnx";
/// File name of the text recognition model inside the model directory.
pub const RECOGNITION_MODEL_FILE: &str = "text-recognition.onnx";

/// Resolution pages are rendered at before recognition.
const OCR_DPI: f32 = 300.0;
/// Upper bound on the rendered size, so that poster-sized pages cannot exhaust memory.
const MAX_PIXELS: f32 = 24_000_000.0;

/// Courier metrics in em. Every glyph has the same advance, so a word can be stretched to the
/// exact width of its image without a width table.
const COURIER_ADVANCE: f32 = 0.6;
const COURIER_ASCENT: f32 = 0.629;
const COURIER_DESCENT: f32 = 0.157;

/// Text recognizer with its models loaded, reusable across documents.
pub struct OcrEngine {
    engine: ocrs::OcrEngine,
}

impl OcrEngine {
    /// Load [`DETECTION_MODEL_FILE`] and [`RECOGNITION_MODEL_FILE`] from `model_dir`.
    pub fn load(model_dir: &Path) -> Result<Self> {
        let load = |name: &str| {
            let path = model_dir.join(name);
            if !path.is_file() {
                return Err(PdfError::InvalidInput(format!(
                    "OCR model not found: {}",
                    path.display()
                )));
            }
            rten::Model::load_file(&path).map_err(|e| {
                PdfError::InvalidInput(format!("Could not load OCR model {}: {e}", path.display()))
            })
        };
        let params = ocrs::OcrEngineParams {
            detection_model: Some(load(DETECTION_MODEL_FILE)?),
            recognition_model: Some(load(RECOGNITION_MODEL_FILE)?),
            ..Default::default()
        };
        let engine = ocrs::OcrEngine::new(params).map_err(ocr_error)?;
        Ok(Self { engine })
    }

    fn recognize(&self, image: &image::RgbImage) -> Result<Vec<TextLine>> {
        let source = ImageSource::from_bytes(image.as_raw(), image.dimensions())
            .map_err(|e| PdfError::Ocr(e.to_string()))?;
        let input = self.engine.prepare_input(source).map_err(ocr_error)?;
        let words = self.engine.detect_words(&input).map_err(ocr_error)?;
        let lines = self.engine.find_text_lines(&input, &words);
        let recognized = self
            .engine
            .recognize_text(&input, &lines)
            .map_err(ocr_error)?;
        Ok(recognized.into_iter().flatten().collect())
    }
}

fn ocr_error(err: ocrs::OcrError) -> PdfError {
    PdfError::Ocr(err.to_string())
}

#[derive(Debug, Clone, Default)]
pub struct OcrOptions {
    /// Pages to process (1-based). `None` processes the whole document.
    pub pages: Option<Vec<u32>>,
    /// Also process pages that already contain text.
    pub force: bool,
}

/// What happened to one page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum OcrOutcome {
    /// A text layer with this many words was added.
    Recognized { words: usize },
    /// The page already contained text.
    AlreadyHasText,
    /// No text was found in the page image.
    NoTextFound,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OcrPage {
    pub page_number: u32,
    #[serde(flatten)]
    pub outcome: OcrOutcome,
}

/// Add an invisible text layer to the scanned pages of `input`. `on_page` is called after each
/// page so that callers can show progress.
pub fn ocr_pdf(
    input: &Path,
    engine: &OcrEngine,
    options: &OcrOptions,
    output: &Path,
    mut on_page: impl FnMut(&OcrPage),
) -> Result<Vec<OcrPage>> {
    let bytes = std::fs::read(input)?;
    let mut doc = match Document::load_mem(&bytes) {
        Ok(doc) => doc,
        Err(lopdf::Error::InvalidPassword | lopdf::Error::Decryption(_)) => {
            return Err(PdfError::PasswordRequired);
        }
        Err(e) => return Err(e.into()),
    };
    if doc.is_encrypted() {
        return Err(PdfError::InvalidInput(
            "Document is password-protected; unlock it before running OCR".into(),
        ));
    }

    let pages = doc.get_pages();
    let mut selected = match &options.pages {
        Some(list) => list.clone(),
        None => pages.keys().copied().collect(),
    };
    selected.sort_unstable();
    selected.dedup();
    if let Some(&page) = selected.iter().find(|p| !pages.contains_key(p)) {
        let total = pages.len() as u32;
        return Err(PdfError::PageOutOfRange { page, total });
    }

    let pdf = parse_pdf(bytes)?;
    let mut report = Vec::with_capacity(selected.len());
    for page_number in selected {
        let page_id = pages[&page_number];
        let outcome = if !options.force && has_text(&doc, page_number) {
            OcrOutcome::AlreadyHasText
        } else {
            let (width, height) = displayed_size(&doc, page_id);
            let scale = (OCR_DPI / 72.0).min((MAX_PIXELS / (width * height)).sqrt());
            let image = render_page_rgba(&pdf, page_number, scale)?;
            let image = image::DynamicImage::ImageRgba8(image).into_rgb8();
            let to_points = [width / image.width() as f32, height / image.height() as f32];
            let lines: Vec<Vec<Word>> = engine
                .recognize(&image)?
                .iter()
                .map(|line| place_words(line, to_points, height))
                .filter(|words| !words.is_empty())
                .collect();
            if lines.is_empty() {
                OcrOutcome::NoTextFound
            } else {
                add_text_layer(&mut doc, page_id, &lines)?;
                let words = lines.iter().map(Vec::len).sum();
                OcrOutcome::Recognized { words }
            }
        };
        let page = OcrPage {
            page_number,
            outcome,
        };
        on_page(&page);
        report.push(page);
    }

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(report)
}

fn has_text(doc: &Document, page_number: u32) -> bool {
    doc.extract_text(&[page_number])
        .is_ok_and(|text| !text.trim().is_empty())
}

/// A recognized word in displayed page space: points, origin at the bottom-left, y up.
#[derive(Debug, Clone, PartialEq)]
struct Word {
    text: String,
    /// Left end of the baseline.
    origin: [f32; 2],
    /// Unit vector along the baseline.
    direction: [f32; 2],
    width: f32,
    font_size: f32,
}

/// Convert a recognized line from image pixels (y down) to words in displayed page space.
fn place_words(line: &TextLine, to_points: [f32; 2], page_height: f32) -> Vec<Word> {
    // Slightly skewed scans: every word follows the slope of its whole line.
    let rect = line.rotated_rect();
    let up = [rect.up_axis().x, rect.up_axis().y];
    let right = [-up[1], up[0]];
    let dot = |a: [f32; 2], b: [f32; 2]| a[0] * b[0] + a[1] * b[1];

    let font_px = rect.height() / (COURIER_ASCENT + COURIER_DESCENT);
    let center = [rect.center().x, rect.center().y];
    let baseline = dot(center, up) - rect.height() / 2.0 + COURIER_DESCENT * font_px;

    line.words()
        .filter_map(|word| {
            let edge = |c: &ocrs::TextChar, side: f32| {
                let x = (c.rect.left() + c.rect.right()) as f32 / 2.0;
                let y = (c.rect.top() + c.rect.bottom()) as f32 / 2.0;
                dot([x, y], right) + side * c.rect.width() as f32 / 2.0
            };
            let start = edge(word.chars().first()?, -1.0);
            let end = edge(word.chars().last()?, 1.0);
            let width = (end - start) * to_points[0];
            let font_size = font_px * to_points[1];
            if width <= 0.0 || font_size <= 0.0 {
                return None;
            }
            let x = start * right[0] + baseline * up[0];
            let y = start * right[1] + baseline * up[1];
            Some(Word {
                text: word.to_string(),
                origin: [x * to_points[0], page_height - y * to_points[1]],
                direction: [right[0], -right[1]],
                width,
                font_size,
            })
        })
        .collect()
}

/// Draw `lines` on top of the page in text rendering mode 3 (neither filled nor stroked).
fn add_text_layer(doc: &mut Document, page_id: ObjectId, lines: &[Vec<Word>]) -> Result<()> {
    let font = ensure_edit_standard_font(doc, page_id, "mono", false, false)?;
    let mut content = begin_overlay(doc, page_id)?;
    let ops = &mut content.operations;
    for words in lines {
        // One text object per line, which is also what text extraction turns into a line.
        ops.push(Operation::new("BT", vec![]));
        ops.push(Operation::new("Tr", vec![3.into()]));
        for (i, word) in words.iter().enumerate() {
            let natural = word.text.chars().count() as f32 * COURIER_ADVANCE * word.font_size;
            let [cos, sin] = word.direction;
            let matrix = [cos, sin, -sin, cos, word.origin[0], word.origin[1]];
            ops.push(Operation::new(
                "Tf",
                vec![
                    Object::Name(font.clone().into_bytes()),
                    word.font_size.into(),
                ],
            ));
            ops.push(Operation::new(
                "Tz",
                vec![(100.0 * word.width / natural).into()],
            ));
            ops.push(Operation::new(
                "Tm",
                matrix.iter().map(|v| (*v).into()).collect(),
            ));
            ops.push(Operation::new("Tj", vec![winansi(&word.text)]));
            // Separate operator, so that redacting a word never takes its neighbour with it.
            if i + 1 < words.len() {
                ops.push(Operation::new("Tj", vec![winansi(" ")]));
            }
        }
        ops.push(Operation::new("ET", vec![]));
    }
    ops.push(Operation::new("Q", vec![]));

    // Always a new stream: the old one may be shared with other pages.
    let mut stream = Stream::new(dictionary! {}, content.encode()?);
    let _ = stream.compress();
    let content_id = doc.add_object(stream);
    doc.get_object_mut(page_id)?
        .as_dict_mut()?
        .set("Contents", content_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NormalizedRect, add_redact_rect, extract_text, images_to_pdf, search_text};
    use std::path::PathBuf;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("paperbat-ocr-unit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir.join(name)
    }

    fn word(text: &str, x: f32, y: f32) -> Word {
        Word {
            text: text.into(),
            origin: [x, y],
            direction: [1.0, 0.0],
            width: 60.0,
            font_size: 12.0,
        }
    }

    /// One-page "scan" with a hand-placed text layer, optionally on a rotated page.
    fn layered_pdf(name: &str, rotate: i64) -> (PathBuf, PathBuf) {
        let png = temp_path(&format!("{name}.png"));
        image::RgbImage::from_fn(300, 400, |x, y| image::Rgb([x as u8, y as u8, 200]))
            .save(&png)
            .expect("save png");
        let (scan, layered) = (
            temp_path(&format!("{name}-scan.pdf")),
            temp_path(&format!("{name}-layered.pdf")),
        );
        images_to_pdf(&[png], &scan).expect("image pdf");
        let mut doc = Document::load(&scan).expect("load");
        let page_id = doc.get_pages()[&1];
        let page = doc.get_object_mut(page_id).unwrap().as_dict_mut().unwrap();
        page.set("Rotate", rotate);
        doc.save(&scan).expect("save scan");

        assert!(!has_text(&doc, 1));
        let (_, height) = displayed_size(&doc, page_id);
        let lines = [
            vec![
                word("Invoice", 40.0, height - 50.0),
                word("4711", 110.0, height - 50.0),
            ],
            vec![word("Total", 40.0, height - 90.0)],
        ];
        add_text_layer(&mut doc, page_id, &lines).expect("text layer");
        assert!(has_text(&doc, 1));
        doc.save(&layered).expect("save layered");
        (scan, layered)
    }

    #[test]
    fn text_layer_is_searchable_and_invisible() {
        for rotate in [0, 90, 180, 270] {
            let (scan, layered) = layered_pdf(&format!("visible{rotate}"), rotate);
            let text = extract_text(&layered, None).expect("extract");
            assert_eq!(text.trim(), "Invoice 4711\nTotal");
            let hits = search_text(&layered, "invoice 4711").expect("search");
            assert_eq!(hits.len(), 1);

            let before = crate::render_page_png(&scan, 1, 1.0).expect("render scan");
            let after = crate::render_page_png(&layered, 1, 1.0).expect("render layered");
            assert_eq!(before.png_bytes, after.png_bytes, "rotate {rotate}");
        }
    }

    #[test]
    fn redaction_removes_only_the_covered_word() {
        for rotate in [0, 90, 180, 270] {
            let (_, layered) = layered_pdf(&format!("redact{rotate}"), rotate);
            let doc = Document::load(&layered).expect("load");
            let (w, h) = displayed_size(&doc, doc.get_pages()[&1]);
            let output = temp_path(&format!("redacted{rotate}.pdf"));
            let over_4711 = NormalizedRect {
                x: 115.0 / w,
                y: 42.0 / h,
                width: 40.0 / w,
                height: 8.0 / h,
            };
            add_redact_rect(&layered, 1, over_4711, &output).expect("redact");
            let text = extract_text(&output, None).expect("extract");
            assert!(!text.contains("4711"), "rotate {rotate}: {text:?}");
            assert!(text.contains("Invoice"), "rotate {rotate}: {text:?}");
            assert!(text.contains("Total"), "rotate {rotate}: {text:?}");
        }
    }

    #[test]
    fn missing_models_are_reported_by_path() {
        let err = OcrEngine::load(&temp_path("no-models"))
            .err()
            .expect("error");
        assert!(err.to_string().contains(DETECTION_MODEL_FILE), "{err}");
    }
}
