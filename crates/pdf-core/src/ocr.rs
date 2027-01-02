use crate::edit_in_place::page_resources;
use crate::page::{displayed_size, displayed_to_user};
use crate::render::{encode_rgb_png, parse_pdf, render_page_rgb_from_pdf};
use crate::{PdfError, Result, save_doc_atomic};
use flate2::{Compression, write::ZlibEncoder};
use hayro::RenderCache;
use lopdf::{
    Document, Object, ObjectId, Stream, StringFormat,
    content::{Content, Operation},
    dictionary,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
#[cfg(target_os = "windows")]
use std::sync::atomic::{AtomicU64, Ordering};

/// File name of the `ocrs` text detection model inside the model directory.
pub const DETECTION_MODEL_FILE: &str = "text-detection.onnx";
/// File name of the `ocrs` text recognition model inside the model directory.
pub const RECOGNITION_MODEL_FILE: &str = "text-recognition.onnx";
/// Where the authors of the `ocrs` engine publish its models (CC-BY-SA 4.0).
pub const OCRS_MODELS_URL: &str = "https://github.com/robertknight/ocrs-models";

const OCR_FONT_KEY: &str = "PBOcrU";
const OCR_LAYER_MARKER: &[u8] = b"PBOcrLayer";
const OCR_ISO_MARKER: &[u8] = b"PBOcrIso";
const OCR_MIN_DPI: u32 = 150;
const OCR_MAX_DPI: u32 = 400;
const OCR_MAX_SCALE: f32 = 5.6;

#[derive(Debug, Clone, Default)]
pub struct OcrRunOptions<'a> {
    /// Pages to process (1-based). `None` processes the whole document.
    pub pages: Option<&'a [u32]>,
    pub lang: &'a str,
    pub dpi: u32,
    /// `"auto"`, `"ocrs"`, `"ppocr"`, `"tesseract"`, or `"windows"`.
    pub engine: &'a str,
    /// Also process pages that already contain extractable text.
    pub force: bool,
    /// Optional folder containing `text-detection.onnx` and `text-recognition.onnx` for `ocrs`.
    pub models_dir: Option<&'a Path>,
    /// Correct upside-down lines with the optional PP-OCR orientation model
    /// (`ppocr` engine only; off by default).
    pub detect_orientation: bool,
}

/// Find the `ocrs` model directory from an explicit path, `$PAPERBAT_OCR_MODELS`, or `ocr-models`
/// next to the running executable.
pub fn resolve_ocrs_models_dir(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return Some(p.to_path_buf());
    }
    if let Some(env_dir) = std::env::var_os("PAPERBAT_OCR_MODELS") {
        let p = PathBuf::from(env_dir);
        if p.join(DETECTION_MODEL_FILE).is_file() && p.join(RECOGNITION_MODEL_FILE).is_file() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let p = dir.join("ocr-models");
        if p.join(DETECTION_MODEL_FILE).is_file() && p.join(RECOGNITION_MODEL_FILE).is_file() {
            return Some(p);
        }
    }
    None
}

fn has_ocrs_models(dir: &Path) -> bool {
    dir.join(DETECTION_MODEL_FILE).is_file() && dir.join(RECOGNITION_MODEL_FILE).is_file()
}

/// Pure-Rust `ocrs` text recognizer with models loaded from disk (never touches the network).
#[cfg(feature = "ocr")]
pub struct OcrsEngine {
    engine: ocrs::OcrEngine,
}

#[cfg(feature = "ocr")]
impl OcrsEngine {
    /// Load [`DETECTION_MODEL_FILE`] and [`RECOGNITION_MODEL_FILE`] from `model_dir`.
    pub fn load(model_dir: &Path) -> Result<Self> {
        let load = |name: &str| {
            let path = model_dir.join(name);
            if !path.is_file() {
                return Err(PdfError::InvalidInput(format!(
                    "OCR model not found: {}. Download {DETECTION_MODEL_FILE} and {RECOGNITION_MODEL_FILE} from {OCRS_MODELS_URL}",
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
        let engine = ocrs::OcrEngine::new(params).map_err(|e| {
            PdfError::InvalidInput(format!("Failed to initialize ocrs engine: {e}"))
        })?;
        Ok(Self { engine })
    }

    fn recognize_rgb(&self, image: &image::RgbImage) -> Result<(String, Vec<OcrWord>)> {
        use ocrs::TextItem;
        let source = ocrs::ImageSource::from_bytes(image.as_raw(), image.dimensions())
            .map_err(|e| PdfError::InvalidInput(format!("Invalid OCR image input: {e}")))?;
        let input = self
            .engine
            .prepare_input(source)
            .map_err(|e| PdfError::InvalidInput(format!("Failed to prepare OCR input: {e}")))?;
        let detected = self
            .engine
            .detect_words(&input)
            .map_err(|e| PdfError::InvalidInput(format!("OCR word detection failed: {e}")))?;
        let lines = self.engine.find_text_lines(&input, &detected);
        let recognized = self
            .engine
            .recognize_text(&input, &lines)
            .map_err(|e| PdfError::InvalidInput(format!("OCR text recognition failed: {e}")))?;

        let (img_w, img_h) = (image.width().max(1) as f32, image.height().max(1) as f32);
        let mut text_lines = Vec::new();
        let mut words = Vec::new();
        for line in recognized.into_iter().flatten() {
            let line_str = line.to_string();
            let trimmed = line_str.trim();
            if !trimmed.is_empty() {
                text_lines.push(trimmed.to_string());
            }
            for w in line.words() {
                let wtext = w.to_string();
                let wtext_t = wtext.trim();
                if wtext_t.is_empty() {
                    continue;
                }
                let chars = w.chars();
                let (Some(first), Some(last)) = (chars.first(), chars.last()) else {
                    continue;
                };
                let left = chars
                    .iter()
                    .map(|c| c.rect.left())
                    .min()
                    .unwrap_or(first.rect.left()) as f32;
                let right = chars
                    .iter()
                    .map(|c| c.rect.right())
                    .max()
                    .unwrap_or(last.rect.right()) as f32;
                let top = chars
                    .iter()
                    .map(|c| c.rect.top())
                    .min()
                    .unwrap_or(first.rect.top()) as f32;
                let bottom = chars
                    .iter()
                    .map(|c| c.rect.bottom())
                    .max()
                    .unwrap_or(last.rect.bottom()) as f32;
                let width = (right - left).max(1.0);
                let height = (bottom - top).max(1.0);
                words.push(OcrWord {
                    text: wtext_t.to_string(),
                    x: (left / img_w).clamp(0.0, 1.0),
                    y: (top / img_h).clamp(0.0, 1.0),
                    width: (width / img_w).clamp(0.0, 1.0),
                    height: (height / img_h).clamp(0.0, 1.0),
                    confidence: None,
                });
            }
        }
        Ok((text_lines.join("\n"), words))
    }
}

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(target_os = "windows")]
static OCR_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[cfg(target_os = "windows")]
struct TempDirGuard(PathBuf);

#[cfg(target_os = "windows")]
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Languages actually installed for one OCR engine, as reported by that engine
/// (Tesseract `--list-langs`, Windows `AvailableRecognizerLanguages`, or `eng` for `ocrs`).
/// Codes keep each engine's own spelling: `ara` for Tesseract, `ar-SA` for Windows OCR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrEngineLanguages {
    pub engine: String,
    pub languages: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrStatus {
    pub available: bool,
    pub engines: Vec<String>,
    pub default_engine: String,
    pub languages: Vec<String>,
    /// Installed languages grouped by engine, in the same order as `engines`.
    #[serde(default)]
    pub engine_languages: Vec<OcrEngineLanguages>,
    /// Install state of the optional PP-OCR Arabic-script model pack.
    #[serde(default)]
    pub ppocr_pack: crate::ocr_ppocr::PpocrPackStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrWord {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub confidence: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrPageResult {
    pub page: u32,
    pub word_count: usize,
    pub text: String,
    #[serde(default)]
    pub words: Vec<OcrWord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrSuspect {
    pub page: u32,
    pub word_index: usize,
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub confidence_pct: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrConfidenceSummary {
    pub threshold_pct: f32,
    pub scored_words: usize,
    pub unscored_words: usize,
    pub suspect_count: usize,
    pub average_confidence_pct: Option<f32>,
    pub lowest_confidence_pct: Option<f32>,
}

/// Normalize OCR word confidence to `0.0..=100.0` percentage across engines.
///
/// PP-OCRv5 reports mean CTC probability in `0.0..=1.0`, while Tesseract reports `0.0..=100.0`.
pub fn normalize_confidence_pct(raw: f32) -> f32 {
    if !raw.is_finite() {
        return 0.0;
    }
    let scaled = if raw <= 1.0 { raw * 100.0 } else { raw };
    scaled.clamp(0.0, 100.0)
}

/// Collect every scored OCR word whose normalized confidence falls below `min_confidence_pct`,
/// sorted lowest-confidence first so reviewers can inspect the riskiest words immediately.
pub fn extract_ocr_suspects(result: &OcrResult, min_confidence_pct: f32) -> Vec<OcrSuspect> {
    let threshold = if min_confidence_pct.is_finite() {
        min_confidence_pct.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let mut suspects = Vec::new();
    for page in &result.pages {
        for (word_index, word) in page.words.iter().enumerate() {
            let Some(raw) = word.confidence else {
                continue;
            };
            let pct = normalize_confidence_pct(raw);
            if pct < threshold {
                suspects.push(OcrSuspect {
                    page: page.page,
                    word_index,
                    text: word.text.clone(),
                    x: word.x,
                    y: word.y,
                    width: word.width,
                    height: word.height,
                    confidence_pct: pct,
                });
            }
        }
    }
    suspects.sort_by(|a, b| {
        a.confidence_pct
            .total_cmp(&b.confidence_pct)
            .then_with(|| a.page.cmp(&b.page))
            .then_with(|| a.word_index.cmp(&b.word_index))
    });
    suspects
}

/// Compute aggregate confidence metrics and suspect counts for an [`OcrResult`].
pub fn ocr_confidence_summary(result: &OcrResult, min_confidence_pct: f32) -> OcrConfidenceSummary {
    let threshold_pct = if min_confidence_pct.is_finite() {
        min_confidence_pct.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let mut scored_words = 0usize;
    let mut unscored_words = 0usize;
    let mut suspect_count = 0usize;
    let mut sum = 0.0f64;
    let mut lowest: Option<f32> = None;

    for page in &result.pages {
        for word in &page.words {
            match word.confidence {
                Some(raw) => {
                    let pct = normalize_confidence_pct(raw);
                    scored_words += 1;
                    sum += f64::from(pct);
                    if pct < threshold_pct {
                        suspect_count += 1;
                    }
                    lowest = Some(match lowest {
                        Some(prev) => prev.min(pct),
                        None => pct,
                    });
                }
                None => unscored_words += 1,
            }
        }
    }

    let average_confidence_pct = if scored_words > 0 {
        Some((sum / scored_words as f64) as f32)
    } else {
        None
    };

    OcrConfidenceSummary {
        threshold_pct,
        scored_words,
        unscored_words,
        suspect_count,
        average_confidence_pct,
        lowest_confidence_pct: lowest,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrResult {
    pub engine_used: String,
    pub language: String,
    pub pages_processed: usize,
    pub total_words: usize,
    pub text: String,
    pub pages: Vec<OcrPageResult>,
}

fn find_tesseract_bin() -> Option<PathBuf> {
    let candidates: &[&str] = if cfg!(target_os = "windows") {
        &[
            "tesseract",
            r"C:\Program Files\Tesseract-OCR\tesseract.exe",
            r"C:\Program Files (x86)\Tesseract-OCR\tesseract.exe",
        ]
    } else if cfg!(target_os = "macos") {
        // Apps opened from Finder or the Dock do not inherit the shell PATH, so
        // Homebrew's folders (Apple Silicon, then Intel) are checked explicitly.
        &[
            "tesseract",
            "/opt/homebrew/bin/tesseract",
            "/usr/local/bin/tesseract",
        ]
    } else {
        &["tesseract"]
    };

    for cand in candidates {
        let mut cmd = Command::new(cand);
        cmd.arg("--version");
        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);
        if let Ok(out) = cmd.output()
            && out.status.success()
        {
            return Some(PathBuf::from(cand));
        }
    }
    None
}

/// Parse `tesseract --list-langs` output into installed language codes,
/// skipping the header line and duplicates while keeping the reported order.
/// `osd` (orientation/script detection data) is kept when installed, matching
/// what Tesseract itself reports.
pub fn parse_tesseract_langs(output: &str) -> Vec<String> {
    let mut langs: Vec<String> = Vec::new();
    for line in output.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("List of available languages") {
            continue;
        }
        if !langs.iter().any(|l| l == t) {
            langs.push(t.to_string());
        }
    }
    langs
}

fn list_tesseract_langs(bin: &Path) -> Vec<String> {
    let mut cmd = Command::new(bin);
    cmd.arg("--list-langs");
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    parse_tesseract_langs(&String::from_utf8_lossy(&out.stdout))
}

/// Parse Windows OCR `AvailableRecognizerLanguages` tags (one BCP-47 tag per
/// line), skipping blank lines and duplicates while keeping the reported order.
pub fn parse_windows_ocr_langs(output: &str) -> Vec<String> {
    let mut langs: Vec<String> = Vec::new();
    for line in output.lines() {
        let t = line.trim();
        if !t.is_empty() && !langs.iter().any(|l| l == t) {
            langs.push(t.to_string());
        }
    }
    langs
}

#[cfg(target_os = "windows")]
fn list_windows_ocr_langs() -> Vec<String> {
    let script = r#"
Add-Type -AssemblyName System.Runtime.WindowsRuntime | Out-Null
[void][Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType=WindowsRuntime]
$langs = [Windows.Media.Ocr.OcrEngine]::AvailableRecognizerLanguages
$langs | ForEach-Object { $_.LanguageTag }
"#;
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        script,
    ]);
    cmd.creation_flags(CREATE_NO_WINDOW);
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_windows_ocr_langs(&String::from_utf8_lossy(&out.stdout))
}

/// Probe the installed engines and their languages. Only the engines named by
/// `probe_tesseract` / `probe_windows` are queried for languages, so an OCR run
/// does not pay for probing engines it will not use.
fn collect_engine_languages(
    ocrs_available: bool,
    ppocr_available: bool,
    tesseract_bin: Option<&Path>,
    probe_tesseract: bool,
    probe_windows: bool,
) -> Vec<OcrEngineLanguages> {
    let mut groups = Vec::new();
    if ocrs_available {
        groups.push(OcrEngineLanguages {
            engine: "ocrs".to_string(),
            languages: vec!["eng".to_string()],
        });
    }
    if ppocr_available {
        groups.push(OcrEngineLanguages {
            engine: "ppocr".to_string(),
            languages: vec![
                "ara".to_string(),
                "fas".to_string(),
                "urd".to_string(),
                "ckb".to_string(),
            ],
        });
    }
    if probe_tesseract && let Some(bin) = tesseract_bin {
        groups.push(OcrEngineLanguages {
            engine: "tesseract".to_string(),
            languages: list_tesseract_langs(bin),
        });
    }
    #[cfg(target_os = "windows")]
    if probe_windows {
        let win_langs = list_windows_ocr_langs();
        if !win_langs.is_empty() {
            groups.push(OcrEngineLanguages {
                engine: "windows".to_string(),
                languages: win_langs,
            });
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = probe_windows;
    groups
}

pub fn ocr_status() -> OcrStatus {
    ocr_status_with_models_dir(None)
}

/// Like [`ocr_status`], but an explicit `ocrs` models folder is honoured, so
/// `paperbat ocr --status --models <dir>` reports the built-in backend too.
pub fn ocr_status_with_models_dir(models_dir: Option<&Path>) -> OcrStatus {
    let ocrs_available = cfg!(feature = "ocr")
        && resolve_ocrs_models_dir(models_dir)
            .as_deref()
            .is_some_and(has_ocrs_models);
    let ppocr_available =
        cfg!(feature = "ocr") && crate::ocr_ppocr::resolve_ppocr_models_dir(models_dir).is_some();
    let tesseract_bin = find_tesseract_bin();
    let engine_languages = collect_engine_languages(
        ocrs_available,
        ppocr_available,
        tesseract_bin.as_deref(),
        true,
        true,
    );
    let engines: Vec<String> = engine_languages.iter().map(|g| g.engine.clone()).collect();
    let mut languages: Vec<String> = Vec::new();
    for group in &engine_languages {
        for l in &group.languages {
            if !languages.contains(l) {
                languages.push(l.clone());
            }
        }
    }
    let default_engine = engines.first().cloned().unwrap_or_default();
    OcrStatus {
        available: !engines.is_empty(),
        engines,
        default_engine,
        languages,
        engine_languages,
        ppocr_pack: crate::ocr_ppocr::ppocr_pack_status(models_dir),
    }
}

/// Parse Tesseract TSV output into line-grouped text and normalized (0..=1) word boxes.
pub fn parse_tesseract_tsv(tsv: &str, img_w: u32, img_h: u32) -> (String, Vec<OcrWord>) {
    let w_f = img_w.max(1) as f32;
    let h_f = img_h.max(1) as f32;
    let mut words = Vec::new();
    let mut lines: BTreeMap<(u32, u32, u32), Vec<String>> = BTreeMap::new();

    for (idx, raw_line) in tsv.lines().enumerate() {
        if idx == 0 && raw_line.starts_with("level\t") {
            continue;
        }
        let cols: Vec<&str> = raw_line.split('\t').collect();
        if cols.len() < 12 {
            continue;
        }
        if cols[0] != "5" {
            continue;
        }
        let word_text = cols[11].trim();
        if word_text.is_empty() {
            continue;
        }
        let block_num = cols[2].parse::<u32>().unwrap_or(0);
        let par_num = cols[3].parse::<u32>().unwrap_or(0);
        let line_num = cols[4].parse::<u32>().unwrap_or(0);
        let left = cols[6].parse::<f32>().unwrap_or(0.0);
        let top = cols[7].parse::<f32>().unwrap_or(0.0);
        let width = cols[8].parse::<f32>().unwrap_or(0.0);
        let height = cols[9].parse::<f32>().unwrap_or(0.0);
        let conf = cols[10].parse::<f32>().ok().filter(|c| *c >= 0.0);

        let nx = (left / w_f).clamp(0.0, 1.0);
        let ny = (top / h_f).clamp(0.0, 1.0);
        let nw = (width / w_f).clamp(0.0, 1.0 - nx);
        let nh = (height / h_f).clamp(0.0, 1.0 - ny);

        words.push(OcrWord {
            text: word_text.to_string(),
            x: nx,
            y: ny,
            width: nw,
            height: nh,
            confidence: conf,
        });
        lines
            .entry((block_num, par_num, line_num))
            .or_default()
            .push(word_text.to_string());
    }

    let joined = lines
        .into_values()
        .map(|ws| ws.join(" "))
        .collect::<Vec<_>>()
        .join("\n");
    (joined, words)
}

#[derive(Deserialize)]
struct WinOcrPayload {
    #[serde(default)]
    lines: Vec<WinOcrLine>,
}

#[derive(Deserialize)]
struct WinOcrLine {
    #[serde(default)]
    text: String,
    #[serde(default)]
    words: Vec<WinOcrWord>,
}

#[derive(Deserialize)]
struct WinOcrWord {
    text: String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

#[cfg(target_os = "windows")]
#[derive(Deserialize)]
struct WinOcrBatchEntry {
    page: u32,
    #[serde(default)]
    lines: Vec<WinOcrLine>,
}

/// Parse JSON output from the Windows offline OCR script into text and normalized word boxes.
pub fn parse_windows_ocr_json(json_str: &str, img_w: u32, img_h: u32) -> (String, Vec<OcrWord>) {
    let trimmed = json_str.trim();
    if trimmed.is_empty() {
        return (String::new(), Vec::new());
    }
    let Ok(payload) = serde_json::from_str::<WinOcrPayload>(trimmed) else {
        return (String::new(), Vec::new());
    };
    win_ocr_lines_to_words(payload.lines, img_w, img_h)
}

fn win_ocr_lines_to_words(
    lines: Vec<WinOcrLine>,
    img_w: u32,
    img_h: u32,
) -> (String, Vec<OcrWord>) {
    let w_f = img_w.max(1) as f32;
    let h_f = img_h.max(1) as f32;
    let mut text_lines = Vec::new();
    let mut words = Vec::new();

    for line in lines {
        let lt = line.text.trim();
        if !lt.is_empty() {
            text_lines.push(lt.to_string());
        }
        for w in line.words {
            let wt = w.text.trim();
            if wt.is_empty() {
                continue;
            }
            let nx = (w.x / w_f).clamp(0.0, 1.0);
            let ny = (w.y / h_f).clamp(0.0, 1.0);
            let nw = (w.w / w_f).clamp(0.0, 1.0 - nx);
            let nh = (w.h / h_f).clamp(0.0, 1.0 - ny);
            words.push(OcrWord {
                text: wt.to_string(),
                x: nx,
                y: ny,
                width: nw,
                height: nh,
                confidence: None,
            });
        }
    }

    (text_lines.join("\n"), words)
}

/// Normalize BCP-47 tags, ISO codes, and compounds (`ar+en`, `ar-EG`, `fa`, `ckb`, `zh-Hans`)
/// into Tesseract traineddata names.
pub(crate) fn map_lang_to_tesseract(lang: &str) -> String {
    let tokens: Vec<String> = lang
        .split(['+', ',', ' '])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|raw| {
            let lo = raw.to_ascii_lowercase();
            let mapped = match lo.as_str() {
                "auto" | "en" | "eng" => "eng",
                "id" | "ind" => "ind",
                "fr" | "fre" | "fra" => "fra",
                "de" | "ger" | "deu" => "deu",
                "es" | "spa" => "spa",
                "it" | "ita" => "ita",
                "pt" | "por" => "por",
                "nl" | "dut" | "nld" => "nld",
                "pl" | "pol" => "pol",
                "tr" | "tur" => "tur",
                "uk" | "ukr" => "ukr",
                "ru" | "rus" => "rus",
                "ar" | "ara" => "ara",
                "fa" | "per" | "fas" => "fas",
                "ckb" | "kur_ara" => "kur_ara",
                "kmr" | "ku" | "kur" => "kur",
                "ur" | "urd" => "urd",
                "he" | "heb" => "heb",
                "el" | "gre" | "ell" => "ell",
                "th" | "tha" => "tha",
                "ja" | "jpn" => "jpn",
                "ko" | "kor" => "kor",
                "zh" | "zh-cn" | "zh-hans" | "chi_sim" => "chi_sim",
                "zh-tw" | "zh-hant" | "chi_tra" => "chi_tra",
                "vi" | "vie" => "vie",
                "hi" | "hin" => "hin",
                "cs" | "cze" | "ces" => "ces",
                "ro" | "rum" | "ron" => "ron",
                "hu" | "hun" => "hun",
                "sv" | "swe" => "swe",
                "da" | "dan" => "dan",
                "fi" | "fin" => "fin",
                "no" | "nb" | "nn" | "nor" => "nor",
                other => {
                    if let Some((primary, _region)) = other.split_once('-') {
                        return match primary {
                            "en" => "eng",
                            "fr" => "fra",
                            "de" => "deu",
                            "es" => "spa",
                            "it" => "ita",
                            "pt" => "por",
                            "nl" => "nld",
                            "pl" => "pol",
                            "tr" => "tur",
                            "uk" => "ukr",
                            "ru" => "rus",
                            "ar" => "ara",
                            "fa" => "fas",
                            "ckb" => "kur_ara",
                            "kmr" | "ku" => "kur",
                            "ur" => "urd",
                            "he" => "heb",
                            "el" => "ell",
                            "th" => "tha",
                            "ja" => "jpn",
                            "ko" => "kor",
                            "zh" => "chi_sim",
                            "vi" => "vie",
                            "hi" => "hin",
                            "id" => "ind",
                            "cs" => "ces",
                            "ro" => "ron",
                            "hu" => "hun",
                            "sv" => "swe",
                            "da" => "dan",
                            "fi" => "fin",
                            "no" | "nb" | "nn" => "nor",
                            _ => raw,
                        }
                        .to_string();
                    }
                    raw
                }
            };
            mapped.to_string()
        })
        .collect();

    if tokens.is_empty() {
        "eng".to_string()
    } else {
        tokens.join("+")
    }
}

fn map_lang_to_bcp47(lang: &str) -> Option<String> {
    let lo = lang.trim().to_ascii_lowercase();
    let primary = lo.split(['+', ',', ' ']).next().unwrap_or("");
    let mapped = match primary {
        "" | "auto" => return None,
        "eng" | "en" => "en",
        "ind" | "id" => "id",
        "fra" | "fre" | "fr" => "fr",
        "deu" | "ger" | "de" => "de",
        "spa" | "es" => "es",
        "ita" | "it" => "it",
        "por" | "pt" => "pt",
        "nld" | "dut" | "nl" => "nl",
        "pol" | "pl" => "pl",
        "tur" | "tr" => "tr",
        "ukr" | "uk" => "uk",
        "rus" | "ru" => "ru",
        "ara" | "ar" => "ar",
        "fas" | "per" | "fa" => "fa",
        "ckb" | "kur_ara" => "ckb",
        "kmr" | "kur" | "ku" => "ku",
        "urd" | "ur" => "ur",
        "heb" | "he" => "he",
        "ell" | "gre" | "el" => "el",
        "tha" | "th" => "th",
        "ces" | "cze" | "cs" => "cs",
        "ron" | "rum" | "ro" => "ro",
        "hun" | "hu" => "hu",
        "swe" | "sv" => "sv",
        "nor" | "nb" | "nn" | "no" => "nb",
        "dan" | "da" => "da",
        "fin" | "fi" => "fi",
        "jpn" | "ja" => "ja",
        "kor" | "ko" => "ko",
        "chi_sim" | "zh-cn" | "zh-hans" | "zh" => "zh-Hans",
        "chi_tra" | "zh-tw" | "zh-hant" => "zh-Hant",
        "vie" | "vi" => "vi",
        "hin" | "hi" => "hi",
        other
            if other.contains('-')
                && other.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') =>
        {
            return Some(
                lang.trim()
                    .split(['+', ',', ' '])
                    .next()
                    .unwrap_or(other)
                    .to_string(),
            );
        }
        _ => return None,
    };
    Some(mapped.to_string())
}

/// Pipe PNG bytes to Tesseract via stdin (zero sensitive temp PNGs written to disk)
/// and pass the exact render DPI for accurate line-height heuristics.
fn run_tesseract_on_png(
    bin: &Path,
    png_bytes: &[u8],
    img_w: u32,
    img_h: u32,
    lang: &str,
    dpi: u32,
) -> Result<(String, Vec<OcrWord>)> {
    let lang_arg = map_lang_to_tesseract(lang);
    let dpi_arg = dpi.to_string();

    let mut cmd = Command::new(bin);
    cmd.args([
        "stdin", "stdout", "--oem", "1", "--psm", "3", "--dpi", &dpi_arg, "-l", &lang_arg, "tsv",
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd
        .spawn()
        .map_err(|e| PdfError::InvalidInput(format!("Failed to start tesseract: {e}")))?;

    if let Some(mut stdin) = child.stdin.take()
        && let Err(e) = stdin.write_all(png_bytes)
        && e.kind() != std::io::ErrorKind::BrokenPipe
    {
        return Err(PdfError::InvalidInput(format!(
            "Failed to send image to tesseract stdin: {e}"
        )));
    }

    let output = child
        .wait_with_output()
        .map_err(|e| PdfError::InvalidInput(format!("Failed to wait for tesseract: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PdfError::InvalidInput(format!(
            "Tesseract OCR failed (lang='{lang_arg}'): {}",
            stderr.trim()
        )));
    }
    let tsv = String::from_utf8_lossy(&output.stdout);
    Ok(parse_tesseract_tsv(&tsv, img_w, img_h))
}

#[cfg(target_os = "windows")]
fn run_windows_ocr_batch(
    pages: &[(u32, Vec<u8>, u32, u32)],
    lang: &str,
) -> Result<HashMap<u32, (String, Vec<OcrWord>)>> {
    if pages.is_empty() {
        return Ok(HashMap::new());
    }

    let seq = OCR_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let session_dir =
        std::env::temp_dir().join(format!("paperbat-ocr-win-{}-{seq}", std::process::id()));
    std::fs::create_dir_all(&session_dir)?;
    let _guard = TempDirGuard(session_dir.clone());

    let mut manifest = Vec::with_capacity(pages.len());
    let mut dims_by_page = HashMap::with_capacity(pages.len());
    for (page_num, png_bytes, w, h) in pages {
        let img_path = session_dir.join(format!("p{page_num}.png"));
        std::fs::write(&img_path, png_bytes)?;
        manifest.push(serde_json::json!({
            "page": page_num,
            "path": img_path.to_string_lossy(),
        }));
        dims_by_page.insert(*page_num, (*w, *h));
    }
    let manifest_path = session_dir.join("manifest.json");
    let manifest_bytes = serde_json::to_vec(&manifest)
        .map_err(|e| PdfError::InvalidInput(format!("Failed to serialize OCR manifest: {e}")))?;
    std::fs::write(&manifest_path, manifest_bytes)?;

    let raw_lang = lang.trim();
    let explicit_lang = !raw_lang.is_empty() && !raw_lang.eq_ignore_ascii_case("auto");
    let bcp_prefix = map_lang_to_bcp47(lang).unwrap_or_default();

    let script = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Runtime.WindowsRuntime | Out-Null
[void][Windows.Storage.StorageFile, Windows.Storage, ContentType=WindowsRuntime]
[void][Windows.Storage.FileAccessMode, Windows.Storage, ContentType=WindowsRuntime]
[void][Windows.Storage.Streams.IRandomAccessStream, Windows.Storage.Streams, ContentType=WindowsRuntime]
[void][Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics.Imaging, ContentType=WindowsRuntime]
[void][Windows.Graphics.Imaging.SoftwareBitmap, Windows.Graphics.Imaging, ContentType=WindowsRuntime]
[void][Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType=WindowsRuntime]
[void][Windows.Media.Ocr.OcrResult, Windows.Foundation, ContentType=WindowsRuntime]

$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
})[0]

function Await($WinRtTask, $ResultType) {
    $asTask = $asTaskGeneric.MakeGenericMethod($ResultType)
    $netTask = $asTask.Invoke($null, @($WinRtTask))
    $netTask.Wait(-1) | Out-Null
    $netTask.Result
}

$manifestPath = $env:PAPERBAT_OCR_MANIFEST
$langPref = $env:PAPERBAT_OCR_LANG
$langStrict = $env:PAPERBAT_OCR_LANG_STRICT -eq '1'

$avail = [Windows.Media.Ocr.OcrEngine]::AvailableRecognizerLanguages
$engine = $null
if ($langPref -and $langPref.Length -gt 0) {
    $prefLower = $langPref.ToLower()
    $match = $avail | Where-Object { $_.LanguageTag.ToLower() -eq $prefLower } | Select-Object -First 1
    if (-not $match) {
        $match = $avail | Where-Object { $_.LanguageTag.ToLower().StartsWith($prefLower) } | Select-Object -First 1
    }
    if ($match) {
        $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($match)
    } elseif ($langStrict) {
        $installed = ($avail | ForEach-Object { $_.LanguageTag }) -join ', '
        [Console]::Error.WriteLine("Windows OCR language pack '$langPref' is not installed. Installed packs: $installed")
        exit 2
    }
} elseif ($langStrict) {
    $installed = ($avail | ForEach-Object { $_.LanguageTag }) -join ', '
    [Console]::Error.WriteLine("Requested OCR language is not supported by Windows OCR. Installed packs: $installed")
    exit 2
}

if (-not $engine) {
    $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
}
if (-not $engine -and $avail.Count -gt 0) {
    $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($avail[0])
}
if (-not $engine) {
    [Console]::Error.WriteLine("No Windows OCR language pack is installed.")
    exit 3
}

$items = Get-Content -LiteralPath $manifestPath -Raw -Encoding UTF8 | ConvertFrom-Json
if ($items -isnot [System.Array]) { $items = @($items) }

$results = @()
foreach ($item in $items) {
    $file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($item.path)) ([Windows.Storage.StorageFile])
    $stream = Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
    $decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
    $bitmap = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
    $res = Await ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
    $stream.Dispose()

    $linesOut = @()
    foreach ($line in $res.Lines) {
        $wordsOut = @()
        foreach ($w in $line.Words) {
            $r = $w.BoundingRect
            $wordsOut += [ordered]@{
                text = $w.Text
                x = [math]::Round($r.X, 2)
                y = [math]::Round($r.Y, 2)
                w = [math]::Round($r.Width, 2)
                h = [math]::Round($r.Height, 2)
            }
        }
        $linesOut += [ordered]@{
            text = $line.Text
            words = $wordsOut
        }
    }
    $results += [ordered]@{
        page = [int]$item.page
        lines = $linesOut
    }
}
ConvertTo-Json -InputObject $results -Depth 6 -Compress
"#;

    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        script,
    ]);
    cmd.env("PAPERBAT_OCR_MANIFEST", &manifest_path);
    cmd.env("PAPERBAT_OCR_LANG", &bcp_prefix);
    cmd.env(
        "PAPERBAT_OCR_LANG_STRICT",
        if explicit_lang { "1" } else { "0" },
    );
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd
        .output()
        .map_err(|e| PdfError::InvalidInput(format!("Failed to invoke Windows OCR: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PdfError::InvalidInput(format!(
            "Windows offline OCR failed: {}",
            stderr.trim()
        )));
    }
    let json_str = String::from_utf8_lossy(&output.stdout);
    let entries: Vec<WinOcrBatchEntry> = serde_json::from_str(json_str.trim())
        .map_err(|e| PdfError::InvalidInput(format!("Failed to parse Windows OCR output: {e}")))?;

    let mut map = HashMap::with_capacity(entries.len());
    for entry in entries {
        let (w, h) = dims_by_page.get(&entry.page).copied().unwrap_or((1, 1));
        map.insert(entry.page, win_ocr_lines_to_words(entry.lines, w, h));
    }
    Ok(map)
}

#[cfg(not(target_os = "windows"))]
fn run_windows_ocr_batch(
    _pages: &[(u32, Vec<u8>, u32, u32)],
    _lang: &str,
) -> Result<HashMap<u32, (String, Vec<OcrWord>)>> {
    Err(PdfError::InvalidInput(
        "Windows OCR engine is only available on Windows. Install tesseract-ocr instead.".into(),
    ))
}

// ---------------------------------------------------------------------------
// Document-shared minimal Glyphless Type0 Identity-H /ToUnicode OCR font
// ---------------------------------------------------------------------------

fn pad4(buf: &mut Vec<u8>) {
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}

fn ttf_checksum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    let mut i = 0;
    while i < data.len() {
        let mut b = [0u8; 4];
        for (j, slot) in b.iter_mut().enumerate() {
            if i + j < data.len() {
                *slot = data[i + j];
            }
        }
        sum = sum.wrapping_add(u32::from_be_bytes(b));
        i += 4;
    }
    sum
}

/// Build a minimal valid ~560-byte OpenType/TrueType glyphless font (2 blank glyphs,
/// `unitsPerEm = 1000`, `advanceWidth = 500`, `ascent = 880`, `descent = -120`).
/// Used once per PDF for invisible (`3 Tr`) OCR layers so every Unicode script extracts
/// and searches cleanly with zero OS font dependency and zero per-page TTF bloat.
pub(crate) fn build_glyphless_ttf_bytes() -> Vec<u8> {
    let mut os2 = vec![0u8; 86];
    os2[0..2].copy_from_slice(&2u16.to_be_bytes()); // version 2
    os2[2..4].copy_from_slice(&500i16.to_be_bytes()); // xAvgCharWidth
    os2[4..6].copy_from_slice(&400u16.to_be_bytes()); // usWeightClass
    os2[6..8].copy_from_slice(&5u16.to_be_bytes()); // usWidthClass
    // fsType = 0 (installable embedding)
    os2[62..64].copy_from_slice(&0x0040u16.to_be_bytes()); // fsSelection = REGULAR
    os2[64..66].copy_from_slice(&0x0020u16.to_be_bytes()); // usFirstCharIndex
    os2[66..68].copy_from_slice(&0x0020u16.to_be_bytes()); // usLastCharIndex
    os2[68..70].copy_from_slice(&880i16.to_be_bytes()); // sTypoAscender
    os2[70..72].copy_from_slice(&(-120i16).to_be_bytes()); // sTypoDescender
    os2[74..76].copy_from_slice(&880u16.to_be_bytes()); // usWinAscent
    os2[76..78].copy_from_slice(&120u16.to_be_bytes()); // usWinDescent
    os2[82..84].copy_from_slice(&500i16.to_be_bytes()); // sxHeight
    os2[84..86].copy_from_slice(&700i16.to_be_bytes()); // sCapHeight

    // cmap format 4 mapping U+0020 -> GID 1 (+ sentinel 0xFFFF -> 0)
    let mut cmap = Vec::with_capacity(44);
    cmap.extend_from_slice(&0u16.to_be_bytes()); // version
    cmap.extend_from_slice(&1u16.to_be_bytes()); // numTables
    cmap.extend_from_slice(&3u16.to_be_bytes()); // platformID (Windows)
    cmap.extend_from_slice(&1u16.to_be_bytes()); // encodingID (Unicode BMP)
    cmap.extend_from_slice(&12u32.to_be_bytes()); // offset
    cmap.extend_from_slice(&4u16.to_be_bytes()); // format 4
    cmap.extend_from_slice(&32u16.to_be_bytes()); // length
    cmap.extend_from_slice(&0u16.to_be_bytes()); // language
    cmap.extend_from_slice(&4u16.to_be_bytes()); // segCountX2 (2 segments)
    cmap.extend_from_slice(&4u16.to_be_bytes()); // searchRange
    cmap.extend_from_slice(&1u16.to_be_bytes()); // entrySelector
    cmap.extend_from_slice(&0u16.to_be_bytes()); // rangeShift
    cmap.extend_from_slice(&0x0020u16.to_be_bytes()); // endCode[0]
    cmap.extend_from_slice(&0xFFFFu16.to_be_bytes()); // endCode[1]
    cmap.extend_from_slice(&0u16.to_be_bytes()); // reservedPad
    cmap.extend_from_slice(&0x0020u16.to_be_bytes()); // startCode[0]
    cmap.extend_from_slice(&0xFFFFu16.to_be_bytes()); // startCode[1]
    cmap.extend_from_slice(&(-31i16).to_be_bytes()); // idDelta[0]: 0x20 + (-31) = 1
    cmap.extend_from_slice(&1i16.to_be_bytes()); // idDelta[1]: 0xFFFF + 1 = 0
    cmap.extend_from_slice(&0u16.to_be_bytes()); // idRangeOffset[0]
    cmap.extend_from_slice(&0u16.to_be_bytes()); // idRangeOffset[1]

    let glyf = vec![0u8; 4];

    let mut head = vec![0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes()); // major/minor 1.0
    head[4..8].copy_from_slice(&0x0001_0000u32.to_be_bytes()); // fontRevision 1.0
    // checkSumAdjustment at [8..12] filled below
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes()); // magicNumber
    head[16..18].copy_from_slice(&0x000Bu16.to_be_bytes()); // flags
    head[18..20].copy_from_slice(&1000u16.to_be_bytes()); // unitsPerEm
    head[36..38].copy_from_slice(&0i16.to_be_bytes()); // xMin
    head[38..40].copy_from_slice(&(-120i16).to_be_bytes()); // yMin
    head[40..42].copy_from_slice(&500i16.to_be_bytes()); // xMax
    head[42..44].copy_from_slice(&880i16.to_be_bytes()); // yMax
    head[46..48].copy_from_slice(&8u16.to_be_bytes()); // lowestRecPPEM
    head[48..50].copy_from_slice(&2i16.to_be_bytes()); // fontDirectionHint
    head[50..52].copy_from_slice(&0i16.to_be_bytes()); // indexToLocFormat = short

    let mut hhea = vec![0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[4..6].copy_from_slice(&880i16.to_be_bytes()); // ascender
    hhea[6..8].copy_from_slice(&(-120i16).to_be_bytes()); // descender
    hhea[10..12].copy_from_slice(&500u16.to_be_bytes()); // advanceWidthMax
    hhea[34..36].copy_from_slice(&2u16.to_be_bytes()); // numberOfHMetrics

    let mut hmtx = Vec::with_capacity(8);
    hmtx.extend_from_slice(&500u16.to_be_bytes()); // GID 0 advance
    hmtx.extend_from_slice(&0i16.to_be_bytes()); // GID 0 lsb
    hmtx.extend_from_slice(&500u16.to_be_bytes()); // GID 1 advance
    hmtx.extend_from_slice(&0i16.to_be_bytes()); // GID 1 lsb

    let loca = vec![0u8; 6]; // short format, 2 empty glyphs

    let mut maxp = vec![0u8; 32];
    maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    maxp[4..6].copy_from_slice(&2u16.to_be_bytes()); // numGlyphs
    maxp[16..18].copy_from_slice(&1u16.to_be_bytes()); // maxZones

    let ps_name: Vec<u8> = "PaperbatGlyphless"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let mut name = Vec::with_capacity(18 + ps_name.len());
    name.extend_from_slice(&0u16.to_be_bytes()); // format 0
    name.extend_from_slice(&1u16.to_be_bytes()); // count
    name.extend_from_slice(&18u16.to_be_bytes()); // stringOffset
    name.extend_from_slice(&3u16.to_be_bytes()); // platformID (Windows)
    name.extend_from_slice(&1u16.to_be_bytes()); // encodingID (Unicode BMP)
    name.extend_from_slice(&0x0409u16.to_be_bytes()); // languageID (en-US)
    name.extend_from_slice(&6u16.to_be_bytes()); // nameID (PostScript name)
    name.extend_from_slice(&(ps_name.len() as u16).to_be_bytes());
    name.extend_from_slice(&0u16.to_be_bytes()); // offset
    name.extend_from_slice(&ps_name);

    let mut post = vec![0u8; 32];
    post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes()); // format 3.0
    post[8..10].copy_from_slice(&(-100i16).to_be_bytes()); // underlinePosition
    post[10..12].copy_from_slice(&50i16.to_be_bytes()); // underlineThickness

    // Tables MUST be sorted strictly by ASCII tag.
    let tables: [([u8; 4], Vec<u8>); 10] = [
        (*b"OS/2", os2),
        (*b"cmap", cmap),
        (*b"glyf", glyf),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"maxp", maxp),
        (*b"name", name),
        (*b"post", post),
    ];

    let num_tables = tables.len() as u16;
    let header_len = 12 + tables.len() * 16;
    let mut font = Vec::with_capacity(header_len + 400);
    font.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // sfntVersion
    font.extend_from_slice(&num_tables.to_be_bytes());
    font.extend_from_slice(&128u16.to_be_bytes()); // searchRange
    font.extend_from_slice(&3u16.to_be_bytes()); // entrySelector
    font.extend_from_slice(&((num_tables * 16) - 128).to_be_bytes()); // rangeShift
    font.resize(header_len, 0);

    let mut head_offset = 0usize;
    for (idx, (tag, data)) in tables.iter().enumerate() {
        let offset = font.len();
        if tag == b"head" {
            head_offset = offset;
        }
        let length = data.len();
        let checksum = ttf_checksum(data);
        font.extend_from_slice(data);
        pad4(&mut font);

        let rec = 12 + idx * 16;
        font[rec..rec + 4].copy_from_slice(tag);
        font[rec + 4..rec + 8].copy_from_slice(&checksum.to_be_bytes());
        font[rec + 8..rec + 12].copy_from_slice(&(offset as u32).to_be_bytes());
        font[rec + 12..rec + 16].copy_from_slice(&(length as u32).to_be_bytes());
    }

    let total_sum = ttf_checksum(&font);
    let adj = 0xB1B0_AFBAu32.wrapping_sub(total_sum);
    font[head_offset + 8..head_offset + 12].copy_from_slice(&adj.to_be_bytes());
    font
}

fn build_glyphless_tounicode_cmap(cid_to_char: &[(u16, char)]) -> Vec<u8> {
    let mut out = String::from(
        "/CIDInit /ProcSet findresource begin\n\
         12 dict begin\n\
         begincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /PaperbatGlyphless-UCS def\n\
         /CMapType 2 def\n\
         1 begincodespacerange\n\
         <0000> <FFFF>\n\
         endcodespacerange\n",
    );
    for chunk in cid_to_char.chunks(100) {
        out.push_str(&format!("{} beginbfchar\n", chunk.len()));
        for &(cid, ch) in chunk {
            let mut hex = String::with_capacity(8);
            let mut units = [0u16; 2];
            for u in ch.encode_utf16(&mut units) {
                hex.push_str(&format!("{u:04X}"));
            }
            out.push_str(&format!("<{cid:04X}> <{hex}>\n"));
        }
        out.push_str("endbfchar\n");
    }
    out.push_str(
        "endcmap\n\
         CMapName currentdict /CMap defineresource pop\n\
         end\n\
         end\n",
    );
    out.into_bytes()
}

fn zlib_stream(raw: &[u8], extra: lopdf::Dictionary) -> Result<Stream> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(raw)?;
    let compressed = enc.finish()?;
    let mut dict = extra;
    dict.set("Filter", Object::Name(b"FlateDecode".to_vec()));
    dict.set("Length", compressed.len() as i64);
    Ok(Stream::new(dict, compressed))
}

struct GlyphlessFontCollector {
    font_id: ObjectId,
    char_to_cid: HashMap<char, u16>,
    cid_to_char: Vec<(u16, char)>,
    next_cid: u16,
}

impl GlyphlessFontCollector {
    fn new(font_id: ObjectId) -> Self {
        let mut char_to_cid = HashMap::new();
        // Reserve CID 1 for ASCII space so trailing word-separators are always stable.
        char_to_cid.insert(' ', 1);
        Self {
            font_id,
            char_to_cid,
            cid_to_char: vec![(1, ' ')],
            next_cid: 2,
        }
    }

    fn cid_for(&mut self, ch: char) -> Option<u16> {
        if ch.is_control() {
            return None;
        }
        if let Some(&cid) = self.char_to_cid.get(&ch) {
            return Some(cid);
        }
        let cid = self.next_cid;
        if cid == u16::MAX {
            return None;
        }
        self.next_cid = self.next_cid.saturating_add(1);
        self.char_to_cid.insert(ch, cid);
        self.cid_to_char.push((cid, ch));
        Some(cid)
    }

    fn encode_text(&mut self, s: &str) -> (Vec<u8>, usize) {
        let mut bytes = Vec::with_capacity(s.len() * 2);
        let mut count = 0usize;
        for ch in s.chars() {
            let mapped = if ch == '\t' || ch == '\r' || ch == '\n' {
                ' '
            } else {
                ch
            };
            if let Some(cid) = self.cid_for(mapped) {
                bytes.extend_from_slice(&cid.to_be_bytes());
                count += 1;
            }
        }
        (bytes, count)
    }

    fn finalize(self, doc: &mut Document) -> Result<()> {
        let ttf = build_glyphless_ttf_bytes();
        let mut ff_dict = dictionary! {
            "Length1" => ttf.len() as i64,
        };
        ff_dict.set("Subtype", "TrueType");
        let font_file_id = doc.add_object(zlib_stream(&ttf, ff_dict)?);

        let desc_id = doc.add_object(dictionary! {
            "Type" => "FontDescriptor",
            "FontName" => "PaperbatGlyphless",
            "Flags" => 4i64,
            "FontBBox" => vec![0i64.into(), (-120i64).into(), 500i64.into(), 880i64.into()],
            "ItalicAngle" => 0i64,
            "Ascent" => 880i64,
            "Descent" => (-120i64),
            "CapHeight" => 700i64,
            "StemV" => 0i64,
            "FontFile2" => Object::Reference(font_file_id),
        });

        let max_cid = self.cid_to_char.last().map(|&(c, _)| c).unwrap_or(1);
        let mut cid_map = Vec::with_capacity((max_cid as usize + 1) * 2);
        cid_map.extend_from_slice(&0u16.to_be_bytes()); // CID 0 -> GID 0
        for _ in 1..=max_cid {
            cid_map.extend_from_slice(&1u16.to_be_bytes()); // CID 1..=max -> GID 1 (blank 500-em glyph)
        }
        let cid_map_id = doc.add_object(zlib_stream(&cid_map, dictionary! {})?);

        let tounicode = build_glyphless_tounicode_cmap(&self.cid_to_char);
        let tounicode_id = doc.add_object(zlib_stream(&tounicode, dictionary! {})?);

        let cid_font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "CIDFontType2",
            "BaseFont" => "PaperbatGlyphless",
            "CIDSystemInfo" => dictionary! {
                "Registry" => Object::string_literal("Adobe"),
                "Ordering" => Object::string_literal("Identity"),
                "Supplement" => 0i64,
            },
            "FontDescriptor" => Object::Reference(desc_id),
            "CIDToGIDMap" => Object::Reference(cid_map_id),
            "DW" => 500i64,
        });

        doc.objects.insert(
            self.font_id,
            Object::Dictionary(dictionary! {
                "Type" => "Font",
                "Subtype" => "Type0",
                "BaseFont" => "PaperbatGlyphless",
                "Encoding" => "Identity-H",
                "DescendantFonts" => vec![Object::Reference(cid_font_id)],
                "ToUnicode" => Object::Reference(tounicode_id),
            }),
        );
        Ok(())
    }
}

fn attach_shared_ocr_font(doc: &mut Document, page_id: ObjectId, font_id: ObjectId) {
    let mut resources = page_resources(doc, page_id);
    let mut fonts = match resources.get(b"Font").ok() {
        Some(Object::Reference(r)) => doc
            .get_object(*r)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .cloned()
            .unwrap_or_default(),
        Some(Object::Dictionary(d)) => d.clone(),
        _ => lopdf::Dictionary::new(),
    };
    fonts.set(OCR_FONT_KEY.as_bytes(), Object::Reference(font_id));
    resources.set("Font", Object::Dictionary(fonts));
    if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
        pd.set("Resources", Object::Dictionary(resources));
    }
}

fn is_rtl_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{0590}'..='\u{08FF}' | '\u{FB50}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}'
    )
}

fn has_rtl_chars(s: &str) -> bool {
    s.chars().any(is_rtl_char)
}

fn encode_utf16be_bom(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + s.len() * 2);
    out.extend_from_slice(&[0xFE, 0xFF]);
    let mut buf = [0u16; 2];
    for ch in s.chars() {
        for u in ch.encode_utf16(&mut buf) {
            out.extend_from_slice(&u.to_be_bytes());
        }
    }
    out
}

/// Group normalized words into visual lines (top-to-bottom), sorting words RTL on RTL-dominant
/// lines and LTR otherwise.
fn group_words_into_lines(words: &[OcrWord]) -> Vec<Vec<&OcrWord>> {
    let mut sorted: Vec<&OcrWord> = words.iter().filter(|w| !w.text.trim().is_empty()).collect();
    sorted.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));

    let mut lines: Vec<(f32, f32, Vec<&OcrWord>)> = Vec::new(); // (top, bottom, words)
    for w in sorted {
        let w_top = w.y;
        let w_bot = w.y + w.height.max(0.002);
        let w_h = (w_bot - w_top).max(0.002);
        if let Some((l_top, l_bot, list)) = lines.iter_mut().find(|(lt, lb, _)| {
            let overlap = (*lb).min(w_bot) - (*lt).max(w_top);
            let min_h = (*lb - *lt).max(0.002).min(w_h);
            overlap > min_h * 0.45
        }) {
            *l_top = l_top.min(w_top);
            *l_bot = l_bot.max(w_bot);
            list.push(w);
        } else {
            lines.push((w_top, w_bot, vec![w]));
        }
    }

    lines
        .into_iter()
        .map(|(_, _, mut ws)| {
            let rtl_count = ws.iter().filter(|w| has_rtl_chars(&w.text)).count();
            if rtl_count * 2 >= ws.len() && rtl_count > 0 {
                ws.sort_by(|a, b| (b.x + b.width).total_cmp(&(a.x + a.width)));
            } else {
                ws.sort_by(|a, b| a.x.total_cmp(&b.x));
            }
            ws
        })
        .collect()
}

fn stream_has_marker(doc: &Document, id: ObjectId, marker: &[u8]) -> bool {
    doc.get_object(id)
        .ok()
        .and_then(|o| o.as_stream().ok())
        .and_then(|s| s.dict.get(marker).ok())
        .and_then(|v| v.as_bool().ok())
        .unwrap_or(false)
}

fn page_content_refs(doc: &mut Document, page_id: ObjectId) -> Result<Vec<ObjectId>> {
    let contents = doc
        .get_dictionary(page_id)
        .ok()
        .and_then(|d| d.get(b"Contents").ok())
        .cloned();
    match contents {
        None => Ok(Vec::new()),
        Some(Object::Reference(id)) => {
            if let Ok(Object::Array(arr)) = doc.get_object(id).cloned() {
                Ok(arr.iter().filter_map(|o| o.as_reference().ok()).collect())
            } else {
                Ok(vec![id])
            }
        }
        Some(Object::Array(arr)) => Ok(arr.iter().filter_map(|o| o.as_reference().ok()).collect()),
        Some(Object::Stream(s)) => Ok(vec![doc.add_object(Object::Stream(s))]),
        _ => Ok(Vec::new()),
    }
}

/// Graft a Flate-compressed invisible (`3 Tr`) OCR stream onto `page_id` without decoding or
/// recompressing any original page content stream, applying `displayed_to_user` once, replacing
/// any prior `/PBOcrLayer`, and tagging RTL words with `/ActualText` for clean viewer copy-paste.
fn graft_invisible_text_layer(
    doc: &mut Document,
    page_id: ObjectId,
    font_id: ObjectId,
    collector: &mut GlyphlessFontCollector,
    words: &[OcrWord],
) -> Result<()> {
    if words.is_empty() {
        return Ok(());
    }
    let (page_w, page_h) = displayed_size(doc, page_id);
    let to_user = displayed_to_user(doc, page_id);
    attach_shared_ocr_font(doc, page_id, font_id);

    let mut ops = Vec::with_capacity(words.len() * 6 + 12);
    ops.push(Operation::new("q", vec![]));
    ops.push(Operation::new(
        "cm",
        to_user.iter().map(|&v| v.into()).collect(),
    ));
    ops.push(Operation::new(
        "BDC",
        vec![Object::Name(b"PBOcr".to_vec()), dictionary! {}.into()],
    ));
    ops.push(Operation::new("BT", vec![]));
    // Text rendering mode 3 = invisible (searchable and selectable, never covers scan pixels).
    ops.push(Operation::new("Tr", vec![3.into()]));
    ops.push(Operation::new(
        "Tf",
        vec![Object::Name(OCR_FONT_KEY.as_bytes().to_vec()), 12.0.into()],
    ));

    let lines = group_words_into_lines(words);
    for line in lines {
        let line_len = line.len();
        for (idx, w) in line.into_iter().enumerate() {
            let (cids, char_count) = collector.encode_text(&w.text);
            if char_count == 0 {
                continue;
            }
            let box_w_pt = (w.width * page_w).max(1.0);
            let box_h_pt = (w.height * page_h).max(4.0);
            let font_size = (box_h_pt * 0.88).clamp(3.0, 96.0);
            // Match the glyphless font's 0.50 em advance while leaving slight breathing room
            // so layout gap heuristics keep inter-word spaces intact.
            let natural_w = (char_count as f32 * 0.50 * font_size).max(1.0);
            let tz = ((box_w_pt * 0.95 / natural_w) * 100.0).clamp(20.0, 500.0);
            let dx = w.x * page_w;
            let dy = (1.0 - (w.y + w.height * 0.88)) * page_h;

            let word_is_rtl = has_rtl_chars(&w.text);
            if word_is_rtl {
                let mut span_dict = dictionary! {};
                span_dict.set(
                    "ActualText",
                    Object::String(encode_utf16be_bom(&w.text), StringFormat::Hexadecimal),
                );
                ops.push(Operation::new(
                    "BDC",
                    vec![
                        Object::Name(b"Span".to_vec()),
                        Object::Dictionary(span_dict),
                    ],
                ));
            }

            ops.push(Operation::new(
                "Tf",
                vec![
                    Object::Name(OCR_FONT_KEY.as_bytes().to_vec()),
                    font_size.into(),
                ],
            ));
            ops.push(Operation::new("Tz", vec![tz.into()]));
            ops.push(Operation::new(
                "Tm",
                vec![
                    1.0.into(),
                    0.0.into(),
                    0.0.into(),
                    1.0.into(),
                    dx.into(),
                    dy.into(),
                ],
            ));
            ops.push(Operation::new(
                "Tj",
                vec![Object::String(cids, StringFormat::Hexadecimal)],
            ));

            if word_is_rtl {
                ops.push(Operation::new("EMC", vec![]));
            }

            if idx + 1 < line_len {
                // Emit a narrow trailing space CID so stream-order extractors (lopdf, PDFium,
                // PDF.js) always preserve word boundaries without inflating hitboxes.
                let space_x = dx + box_w_pt;
                ops.push(Operation::new("Tz", vec![20.0.into()]));
                ops.push(Operation::new(
                    "Tm",
                    vec![
                        1.0.into(),
                        0.0.into(),
                        0.0.into(),
                        1.0.into(),
                        space_x.into(),
                        dy.into(),
                    ],
                ));
                ops.push(Operation::new(
                    "Tj",
                    vec![Object::String(
                        1u16.to_be_bytes().to_vec(),
                        StringFormat::Hexadecimal,
                    )],
                ));
            }
        }
    }

    ops.push(Operation::new("ET", vec![]));
    ops.push(Operation::new("EMC", vec![]));
    ops.push(Operation::new("Q", vec![]));

    let raw_ocr = Content { operations: ops }.encode()?;
    let mut ocr_dict = dictionary! {};
    ocr_dict.set(OCR_LAYER_MARKER, Object::Boolean(true));
    let ocr_stream_id = doc.add_object(zlib_stream(&raw_ocr, ocr_dict)?);

    let existing = page_content_refs(doc, page_id)?;
    let mut kept: Vec<ObjectId> = existing
        .into_iter()
        .filter(|&id| !stream_has_marker(doc, id, OCR_LAYER_MARKER))
        .collect();

    if !kept.is_empty() {
        let already_isolated = stream_has_marker(doc, kept[0], OCR_ISO_MARKER)
            && kept
                .last()
                .is_some_and(|&id| stream_has_marker(doc, id, OCR_ISO_MARKER));
        if !already_isolated {
            // Compute net unclosed `q` depth read-only so malformed scanner PDFs with an unclosed
            // `q` still restore identity CTM and leave balanced `q`/`Q` depth 0 without modifying
            // the original streams.
            let mut combined_orig = Vec::new();
            for &sid in &kept {
                let remaining =
                    crate::load::MAX_DECOMPRESSED_STREAM_BYTES.saturating_sub(combined_orig.len());
                if remaining == 0 {
                    break;
                }
                if let Ok(stream) = doc.get_object(sid).and_then(Object::as_stream) {
                    let Ok(bytes) = stream.decompressed_content_with_limit(remaining) else {
                        continue;
                    };
                    combined_orig.extend_from_slice(&bytes);
                    combined_orig.push(b'\n');
                }
            }
            let extra_q = Content::decode(&combined_orig)
                .map(|c| {
                    let mut depth = 0usize;
                    for op in &c.operations {
                        match op.operator.as_str() {
                            "q" => depth += 1,
                            "Q" => depth = depth.saturating_sub(1),
                            _ => {}
                        }
                    }
                    depth
                })
                .unwrap_or(0);
            let mut close_ops = Vec::with_capacity(1 + (1 + extra_q) * 2);
            close_ops.push(b'\n');
            for _ in 0..=extra_q {
                close_ops.extend_from_slice(b"Q\n");
            }

            let mut q_dict = dictionary! {};
            q_dict.set(OCR_ISO_MARKER, Object::Boolean(true));
            let mut big_q_dict = dictionary! {};
            big_q_dict.set(OCR_ISO_MARKER, Object::Boolean(true));
            let q_id = doc.add_object(Stream::new(q_dict, b"q\n".to_vec()));
            let big_q_id = doc.add_object(Stream::new(big_q_dict, close_ops));
            kept.insert(0, q_id);
            kept.push(big_q_id);
        }
    }
    kept.push(ocr_stream_id);

    let refs_arr: Vec<Object> = kept.into_iter().map(Object::Reference).collect();
    if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
        pd.set("Contents", Object::Array(refs_arr));
    }
    Ok(())
}

/// Whether Robert Knight's default Latin `ocrs` recognition model covers `lang` reliably.
///
/// The published `ocrs` model covers core Western Latin scripts without non-Latin glyphs or
/// complex Latin diacritics (Vietnamese, Turkish, Polish, Czech, Hungarian, Romanian, etc.).
/// Unsupported codes route to Tesseract / Windows OCR or fail loudly instead of silently
/// dropping diacritics or returning garbled Latin look-alikes.
fn ocrs_supports_lang(lang: &str) -> bool {
    const SUPPORTED: &[&str] = &[
        "afr", "af", "cat", "ca", "dan", "da", "deu", "ger", "de", "eng", "en", "eus", "baq", "eu",
        "fin", "fi", "fra", "fre", "fr", "glg", "gl", "ind", "id", "ita", "it", "lat", "la", "msa",
        "may", "ms", "nld", "dut", "nl", "nor", "no", "nob", "nb", "nno", "nn", "por", "pt", "spa",
        "es", "swa", "sw", "swe", "sv", "tgl", "tl",
    ];
    lang.split(['+', ',', ' '])
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .all(|token| {
            if token == "auto" {
                return true;
            }
            let primary = token.split('-').next().unwrap_or("");
            SUPPORTED.contains(&token.as_str()) || SUPPORTED.contains(&primary)
        })
}

/// Whether `lang` can run on `engine` given its installed `languages`.
/// `"auto"` (or empty) is supported by any engine that has a language installed
/// (`ocrs` always reports `eng`). Tesseract accepts BCP-47/ISO spellings via
/// [`map_lang_to_tesseract`] and `+`-joined codes when every part is installed;
/// Windows OCR accepts one language (exact recognizer tag, primary subtag, or a
/// Tesseract code that maps to one) and rejects `+` compounds; `ocrs` follows
/// its Western-Latin model coverage regardless of the single `eng` it reports.
pub fn ocr_engine_supports_language(engine: &str, languages: &[String], lang: &str) -> bool {
    let requested = lang.trim();
    match engine {
        "ocrs" => ocrs_supports_lang(requested),
        "ppocr" => crate::ocr_ppocr::ppocr_supports_lang(requested),
        "windows" => {
            if requested.is_empty() || requested.eq_ignore_ascii_case("auto") {
                return !languages.is_empty();
            }
            if requested.contains(['+', ',', ' ']) {
                return false;
            }
            let Some(prefix) = map_lang_to_bcp47(requested) else {
                return false;
            };
            let prefix = prefix.to_ascii_lowercase();
            languages.iter().any(|tag| {
                let tag = tag.to_ascii_lowercase();
                tag == prefix || tag.starts_with(&format!("{prefix}-"))
            })
        }
        _ => {
            if requested.is_empty() || requested.eq_ignore_ascii_case("auto") {
                return languages.iter().any(|l| !l.eq_ignore_ascii_case("osd"));
            }
            map_lang_to_tesseract(requested)
                .split('+')
                .all(|part| languages.iter().any(|l| l.eq_ignore_ascii_case(part)))
        }
    }
}

/// Resolve the code passed to Tesseract: an explicit code mapped to traineddata
/// spelling, and for `"auto"` `eng` when installed, otherwise the first
/// installed recognition language (skipping `osd`), so a machine with only
/// `ara` data OCRs Arabic instead of failing on a missing `eng`.
pub fn resolve_tesseract_language(languages: &[String], lang: &str) -> String {
    let requested = lang.trim();
    if !requested.is_empty() && !requested.eq_ignore_ascii_case("auto") {
        return map_lang_to_tesseract(requested);
    }
    if languages.iter().any(|l| l.eq_ignore_ascii_case("eng")) {
        return "eng".to_string();
    }
    languages
        .iter()
        .find(|l| !l.eq_ignore_ascii_case("osd"))
        .cloned()
        .unwrap_or_else(|| "eng".to_string())
}

fn installed_languages_summary(available: &[OcrEngineLanguages]) -> String {
    if available.is_empty() {
        return "(none)".to_string();
    }
    available
        .iter()
        .map(|g| {
            let langs = if g.languages.is_empty() {
                "(none)".to_string()
            } else {
                g.languages.join(", ")
            };
            format!("{}: {langs}", g.engine)
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Pick the OCR engine for a request from the engines and languages actually
/// installed, validating `lang` against them before any page is rendered.
/// `"auto"` takes the first engine that supports `lang` (never sending
/// non-Latin or unsupported-diacritic languages to the Western-Latin `ocrs`
/// model); a named engine must be installed and support it. Errors name the
/// installed codes so the user can pick one instead of guessing. Pure and
/// model-free so the routing is unit-testable without any engine installed.
fn choose_ocr_engine(
    available: &[OcrEngineLanguages],
    req_engine: &str,
    lang: &str,
    ocrs_feature_enabled: bool,
    windows_platform: bool,
    ppocr_available: bool,
) -> Result<String> {
    let summary = installed_languages_summary(available);
    let group = |name: &str| available.iter().find(|g| g.engine == name);
    match req_engine {
        "" | "auto" => {
            if ppocr_available && crate::ocr_ppocr::ppocr_supports_lang(lang) {
                return Ok("ppocr".to_string());
            }
            if let Some(g) = available
                .iter()
                .find(|g| ocr_engine_supports_language(&g.engine, &g.languages, lang))
            {
                return Ok(g.engine.clone());
            }
            if available.is_empty() {
                if !ocrs_supports_lang(lang) {
                    return Err(PdfError::InvalidInput(format!(
                        "No offline OCR engine here can read '{lang}': the built-in ocrs model supports Western Latin scripts only. Install tesseract-ocr with language data for '{lang}' (for example 'apt install tesseract-ocr-ara' on Debian/Ubuntu or 'brew install tesseract') or, on Windows, install the matching OCR language pack."
                    )));
                }
                return Err(PdfError::InvalidInput(
                    "No offline OCR engine found. Install tesseract-ocr (e.g. apt install tesseract-ocr / brew install tesseract) or provide ocrs models via --models / PAPERBAT_OCR_MODELS.".into(),
                ));
            }
            if available
                .iter()
                .all(|g| g.engine != "ocrs" && g.languages.is_empty())
                && group("ocrs").is_none()
            {
                return Err(PdfError::InvalidInput(format!(
                    "An OCR engine was found, but no OCR language is installed. Installed OCR languages: {summary}. Install Tesseract language data or a Windows OCR language pack."
                )));
            }
            Err(PdfError::InvalidInput(format!(
                "OCR language '{}' is not installed for any available engine. Installed OCR languages: {summary}. Install the matching Tesseract language data or Windows OCR language pack, or choose an installed code.",
                lang.trim()
            )))
        }
        "ocrs" => {
            if !ocrs_feature_enabled {
                return Err(PdfError::InvalidInput(
                    "The built-in ocrs engine is not enabled in this binary. Use the paperbat CLI or choose 'tesseract' / 'windows'.".into(),
                ));
            }
            if !ocrs_supports_lang(lang) {
                return Err(PdfError::InvalidInput(format!(
                    "The built-in ocrs engine cannot reliably read '{lang}': its recognition model covers Western Latin scripts only. Choose 'tesseract' (with '{lang}' language data installed) or 'windows' OCR instead."
                )));
            }
            Ok("ocrs".to_string())
        }
        "ppocr" => {
            if !ocrs_feature_enabled {
                return Err(PdfError::InvalidInput(
                    "The built-in PP-OCR engine is not enabled in this binary. Use the paperbat CLI or choose 'tesseract' / 'windows'.".into(),
                ));
            }
            if !crate::ocr_ppocr::ppocr_supports_lang(lang) {
                return Err(PdfError::InvalidInput(format!(
                    "The Arabic PP-OCR pack cannot read '{lang}': it covers Arabic-script languages (ar/fa/ur/ckb). Choose 'ocrs', 'tesseract', or 'windows' instead."
                )));
            }
            if !ppocr_available {
                return Err(PdfError::InvalidInput(format!(
                    "Arabic OCR model pack not found. Place {} and {} in the OCR models folder (--models / PAPERBAT_OCR_MODELS).",
                    crate::ocr_ppocr::PPOCR_DET_MODEL_FILE,
                    crate::ocr_ppocr::PPOCR_ARABIC_REC_MODEL_FILE
                )));
            }
            Ok("ppocr".to_string())
        }
        "tesseract" => {
            let Some(g) = group("tesseract") else {
                return Err(PdfError::InvalidInput(
                    "Tesseract CLI was not found on PATH or standard install directories.".into(),
                ));
            };
            if !ocr_engine_supports_language("tesseract", &g.languages, lang) {
                return Err(PdfError::InvalidInput(format!(
                    "OCR language '{}' is not installed for the 'tesseract' engine. Installed OCR languages: {summary}. Install the matching Tesseract language data, or choose an installed code.",
                    lang.trim()
                )));
            }
            Ok("tesseract".to_string())
        }
        "windows" => {
            if !windows_platform {
                return Err(PdfError::InvalidInput(
                    "Windows offline OCR is only available on Windows.".into(),
                ));
            }
            let Some(g) = group("windows") else {
                return Err(PdfError::InvalidInput(format!(
                    "No Windows OCR language pack is installed. Installed OCR languages: {summary}. Install a Windows OCR language pack, or choose another engine."
                )));
            };
            if !ocr_engine_supports_language("windows", &g.languages, lang) {
                return Err(PdfError::InvalidInput(format!(
                    "OCR language '{}' is not installed for the 'windows' engine. Installed OCR languages: {summary}. Install the matching Windows OCR language pack, or choose an installed code.",
                    lang.trim()
                )));
            }
            Ok("windows".to_string())
        }
        other => Err(PdfError::InvalidInput(format!(
            "Unsupported OCR engine '{other}'. Use 'auto', 'ocrs', 'ppocr', 'tesseract', or 'windows'."
        ))),
    }
}

/// Run offline OCR on the selected PDF pages (all pages when `pages` is `None`).
/// When `output` is `Some`, writes a new searchable PDF with an invisible `3 Tr` text layer.
pub fn ocr_pdf(
    input: &Path,
    output: Option<&Path>,
    pages: Option<&[u32]>,
    lang: &str,
    dpi: u32,
    engine: &str,
) -> Result<OcrResult> {
    ocr_pdf_with_options(
        input,
        output,
        &OcrRunOptions {
            pages,
            lang,
            dpi,
            engine,
            force: true,
            models_dir: None,
            detect_orientation: false,
        },
    )
}

/// Run offline OCR with full options (`ocrs` pure-Rust backend, Tesseract, or Windows OCR,
/// plus optional skip-pages-with-existing-text behavior).
pub fn ocr_pdf_with_options(
    input: &Path,
    output: Option<&Path>,
    opts: &OcrRunOptions<'_>,
) -> Result<OcrResult> {
    ocr_pdf_with_progress(input, output, opts, |_, _, _| {})
}

/// Run offline OCR with full options and per-page progress callbacks `(done, total, engine)`.
pub fn ocr_pdf_with_progress<F>(
    input: &Path,
    output: Option<&Path>,
    opts: &OcrRunOptions<'_>,
    mut on_progress: F,
) -> Result<OcrResult>
where
    F: FnMut(u32, u32, &str),
{
    // Encrypted/unreadable documents are rejected before any engine probing,
    // so a password error is never masked by a missing OCR engine.
    let pdf_bytes = crate::load::read(input)?;
    let mut doc = match Document::load_mem(&pdf_bytes) {
        Ok(d) => d,
        Err(lopdf::Error::InvalidPassword | lopdf::Error::Decryption(_)) => {
            return Err(PdfError::PasswordRequired);
        }
        Err(e) => return Err(e.into()),
    };
    if doc.is_encrypted() && doc.decrypt("").is_err() {
        return Err(PdfError::InvalidInput(
            "Document is password-protected; unlock it before running OCR.".into(),
        ));
    }

    let req_engine = opts.engine.trim().to_ascii_lowercase();
    let tesseract_bin = find_tesseract_bin();
    let resolved_models = resolve_ocrs_models_dir(opts.models_dir);
    let ocrs_available =
        cfg!(feature = "ocr") && resolved_models.as_deref().is_some_and(has_ocrs_models);

    let ppocr_models = crate::ocr_ppocr::resolve_ppocr_models_dir(opts.models_dir);
    let ppocr_available = cfg!(feature = "ocr") && ppocr_models.is_some();
    let available = collect_engine_languages(
        ocrs_available,
        ppocr_available,
        tesseract_bin.as_deref(),
        matches!(req_engine.as_str(), "" | "auto" | "tesseract"),
        matches!(req_engine.as_str(), "" | "auto" | "windows"),
    );
    let chosen_engine = choose_ocr_engine(
        &available,
        &req_engine,
        opts.lang,
        cfg!(feature = "ocr"),
        cfg!(target_os = "windows"),
        ppocr_available,
    )?;
    let chosen_languages: Vec<String> = available
        .iter()
        .find(|g| g.engine == chosen_engine)
        .map(|g| g.languages.clone())
        .unwrap_or_default();
    // Resolve Tesseract `auto` against the installed data (`eng`, else the
    // first installed recognition language) instead of assuming `eng` exists.
    let tesseract_lang = resolve_tesseract_language(&chosen_languages, opts.lang);

    let page_map = doc.get_pages();
    let total = page_map.len() as u32;
    let target_pages: Vec<u32> = match opts.pages {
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

    #[cfg(feature = "ocr")]
    let ocrs_engine = if chosen_engine == "ocrs" {
        let model_dir = resolved_models.as_deref().ok_or_else(|| {
            PdfError::InvalidInput(format!(
                "No ocrs model directory found. Pass --models <dir> or set PAPERBAT_OCR_MODELS to a folder containing {DETECTION_MODEL_FILE} and {RECOGNITION_MODEL_FILE} from {OCRS_MODELS_URL}."
            ))
        })?;
        Some(OcrsEngine::load(model_dir)?)
    } else {
        None
    };

    #[cfg(feature = "ocr")]
    let ppocr_engine = if chosen_engine == "ppocr" {
        let model_dir = ppocr_models.as_deref().ok_or_else(|| {
            PdfError::InvalidInput(format!(
                "Arabic OCR model pack not found. Place {} and {} in the OCR models folder (--models / PAPERBAT_OCR_MODELS).",
                crate::ocr_ppocr::PPOCR_DET_MODEL_FILE,
                crate::ocr_ppocr::PPOCR_ARABIC_REC_MODEL_FILE
            ))
        })?;
        Some(
            crate::ocr_ppocr::PpOcrEngine::load(model_dir)?
                .with_orientation_detection(model_dir, opts.detect_orientation)?,
        )
    } else {
        None
    };

    // Parse the PDF once with hayro and reuse one RenderCache across all pages.
    let parsed_pdf = parse_pdf(pdf_bytes)?;
    let render_cache = RenderCache::new();
    let eff_dpi = opts.dpi.clamp(OCR_MIN_DPI, OCR_MAX_DPI);
    let base_scale = (eff_dpi as f32) / 72.0;
    let total_targets = target_pages.len() as u32;

    let mut page_results = Vec::with_capacity(target_pages.len());
    let mut all_text = Vec::with_capacity(target_pages.len());
    let mut total_words = 0usize;
    let mut collector = output.map(|_| GlyphlessFontCollector::new(doc.new_object_id()));
    let mut wrote_any_layer = false;

    if chosen_engine == "windows" {
        // Batch all pages that need Windows OCR into a single PowerShell/WinRT invocation.
        let mut to_ocr: Vec<(u32, Vec<u8>, u32, u32)> = Vec::new();
        let mut skipped: HashMap<u32, bool> = HashMap::new();
        for &page_num in &target_pages {
            if !opts.force
                && page_map.get(&page_num).is_some_and(|&pid| {
                    !crate::layout::extract_page_text(&doc, pid)
                        .trim()
                        .is_empty()
                })
            {
                skipped.insert(page_num, true);
                continue;
            }
            let rgb = render_page_rgb_from_pdf(
                &parsed_pdf,
                &render_cache,
                page_num,
                base_scale,
                OCR_MAX_SCALE,
            )?;
            let png = encode_rgb_png(&rgb)?;
            to_ocr.push((page_num, png, rgb.width(), rgb.height()));
        }

        let mut win_results = if !to_ocr.is_empty() {
            run_windows_ocr_batch(&to_ocr, opts.lang)?
        } else {
            HashMap::new()
        };

        for (i, &page_num) in target_pages.iter().enumerate() {
            if skipped.contains_key(&page_num) {
                page_results.push(OcrPageResult {
                    page: page_num,
                    word_count: 0,
                    text: String::new(),
                    words: Vec::new(),
                });
                on_progress((i + 1) as u32, total_targets, &chosen_engine);
                continue;
            }
            let (text, words) = win_results.remove(&page_num).unwrap_or_default();
            if let Some(ref mut col) = collector
                && !words.is_empty()
                && let Some(&page_id) = page_map.get(&page_num)
            {
                graft_invisible_text_layer(&mut doc, page_id, col.font_id, col, &words)?;
                wrote_any_layer = true;
            }
            total_words += words.len();
            all_text.push(format!("--- Page {page_num} ---\n{text}"));
            page_results.push(OcrPageResult {
                page: page_num,
                word_count: words.len(),
                text,
                words,
            });
            on_progress((i + 1) as u32, total_targets, &chosen_engine);
        }
    } else {
        for (i, &page_num) in target_pages.iter().enumerate() {
            if !opts.force
                && page_map.get(&page_num).is_some_and(|&pid| {
                    !crate::layout::extract_page_text(&doc, pid)
                        .trim()
                        .is_empty()
                })
            {
                page_results.push(OcrPageResult {
                    page: page_num,
                    word_count: 0,
                    text: String::new(),
                    words: Vec::new(),
                });
                on_progress((i + 1) as u32, total_targets, &chosen_engine);
                continue;
            }

            let rgb = render_page_rgb_from_pdf(
                &parsed_pdf,
                &render_cache,
                page_num,
                base_scale,
                OCR_MAX_SCALE,
            )?;

            let (text, words) = if chosen_engine == "ppocr" {
                #[cfg(feature = "ocr")]
                {
                    ppocr_engine
                        .as_ref()
                        .ok_or_else(|| {
                            PdfError::InvalidInput("PP-OCR engine was not initialized.".into())
                        })?
                        .recognize_rgb(&rgb)?
                }
                #[cfg(not(feature = "ocr"))]
                {
                    unreachable!("guarded above")
                }
            } else if chosen_engine == "ocrs" {
                #[cfg(feature = "ocr")]
                {
                    ocrs_engine
                        .as_ref()
                        .ok_or_else(|| {
                            PdfError::InvalidInput("ocrs engine was not initialized.".into())
                        })?
                        .recognize_rgb(&rgb)?
                }
                #[cfg(not(feature = "ocr"))]
                {
                    unreachable!("guarded above")
                }
            } else {
                let png = encode_rgb_png(&rgb)?;
                let bin = tesseract_bin.as_deref().ok_or_else(|| {
                    PdfError::InvalidInput(
                        "Tesseract CLI was not found on PATH or standard install directories."
                            .into(),
                    )
                })?;
                run_tesseract_on_png(
                    bin,
                    &png,
                    rgb.width(),
                    rgb.height(),
                    &tesseract_lang,
                    eff_dpi,
                )?
            };

            if let Some(ref mut col) = collector
                && !words.is_empty()
                && let Some(&page_id) = page_map.get(&page_num)
            {
                graft_invisible_text_layer(&mut doc, page_id, col.font_id, col, &words)?;
                wrote_any_layer = true;
            }

            total_words += words.len();
            all_text.push(format!("--- Page {page_num} ---\n{text}"));
            page_results.push(OcrPageResult {
                page: page_num,
                word_count: words.len(),
                text,
                words,
            });
            on_progress((i + 1) as u32, total_targets, &chosen_engine);
        }
    }

    if let Some(col) = collector
        && wrote_any_layer
    {
        col.finalize(&mut doc)?;
    }

    if let Some(out_path) = output {
        save_doc_atomic(&mut doc, out_path)?;
    }

    let used_lang = {
        let t = opts.lang.trim();
        if chosen_engine == "tesseract" {
            tesseract_lang.clone()
        } else if t.is_empty() {
            if chosen_engine == "ocrs" {
                "eng".to_string()
            } else {
                "auto".to_string()
            }
        } else {
            t.to_string()
        }
    };

    Ok(OcrResult {
        engine_used: chosen_engine,
        language: used_lang,
        pages_processed: page_results.len(),
        total_words,
        text: all_text.join("\n\n"),
        pages: page_results,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::content::Content;

    fn make_blank_pdf(
        page_count: usize,
        media: [i64; 4],
        crop: Option<[i64; 4]>,
        rotate: i64,
    ) -> Document {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let mut kids = Vec::with_capacity(page_count);
        for _ in 0..page_count {
            let mut page = dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => media.iter().map(|&v| Object::Integer(v)).collect::<Vec<_>>(),
            };
            if let Some(cb) = crop {
                page.set(
                    "CropBox",
                    cb.iter().map(|&v| Object::Integer(v)).collect::<Vec<_>>(),
                );
            }
            if rotate != 0 {
                page.set("Rotate", Object::Integer(rotate));
            }
            let pid = doc.add_object(page);
            kids.push(Object::Reference(pid));
        }
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => kids,
                "Count" => page_count as i64,
            }),
        );
        let cat_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", cat_id);
        doc
    }

    #[test]
    fn ocrs_supports_western_latin_and_auto_languages() {
        for lang in [
            "", "auto", "eng", "en", "fra", "fr", "deu", "de", "spa", "ita", "por", "nld", "ind",
            "eng+fra",
        ] {
            assert!(ocrs_supports_lang(lang), "{lang} should be supported");
        }
    }

    #[test]
    fn ocrs_rejects_non_latin_and_complex_diacritic_languages() {
        for lang in [
            "ara", "ar", "ar-EG", "fas", "per", "fa", "ckb", "urd", "ur", "heb", "he", "rus", "ru",
            "ukr", "ell", "el", "chi_sim", "chi_tra", "zh-Hans", "jpn", "ja", "kor", "ko", "hin",
            "hi", "tha", "vie", "vi", "tur", "tr", "pol", "pl", "ces", "cs", "hun", "ron",
            "ara+eng", "fas+eng", "eng+ara",
        ] {
            assert!(!ocrs_supports_lang(lang), "{lang} should be unsupported");
        }
    }

    #[test]
    fn maps_bcp47_and_tesseract_codes_cleanly() {
        assert_eq!(map_lang_to_tesseract(""), "eng");
        assert_eq!(map_lang_to_tesseract("auto"), "eng");
        assert_eq!(map_lang_to_tesseract("ar"), "ara");
        assert_eq!(map_lang_to_tesseract("ar-EG+en"), "ara+eng");
        assert_eq!(map_lang_to_tesseract("fa"), "fas");
        assert_eq!(map_lang_to_tesseract("ckb"), "kur_ara");
        assert_eq!(map_lang_to_tesseract("kmr"), "kur");
        assert_eq!(map_lang_to_tesseract("zh-Hans"), "chi_sim");
        assert_eq!(map_lang_to_tesseract("ara+eng"), "ara+eng");

        assert_eq!(map_lang_to_bcp47("auto"), None);
        assert_eq!(map_lang_to_bcp47("fas").as_deref(), Some("fa"));
        assert_eq!(map_lang_to_bcp47("ckb").as_deref(), Some("ckb"));
        assert_eq!(map_lang_to_bcp47("kmr").as_deref(), Some("ku"));
        assert_eq!(map_lang_to_bcp47("ar-EG").as_deref(), Some("ar-EG"));
        assert_eq!(map_lang_to_bcp47("chi_sim").as_deref(), Some("zh-Hans"));
    }

    fn group(engine: &str, langs: &[&str]) -> OcrEngineLanguages {
        OcrEngineLanguages {
            engine: engine.to_string(),
            languages: langs.iter().map(|l| l.to_string()).collect(),
        }
    }

    #[test]
    fn auto_routes_arabic_script_to_ppocr_when_pack_present() {
        for lang in ["ara", "fas", "urd", "ckb", "ara+eng"] {
            let chosen = choose_ocr_engine(&[], "auto", lang, true, false, true).unwrap();
            assert_eq!(chosen, "ppocr", "{lang}");
        }
        let all = vec![group("ocrs", &["eng"])];
        let chosen = choose_ocr_engine(&all, "auto", "eng", true, false, true).unwrap();
        assert_eq!(chosen, "ocrs");
        let err = choose_ocr_engine(&[], "ppocr", "ara", true, false, false).unwrap_err();
        assert!(err.to_string().contains("model pack not found"), "{err}");
    }

    #[test]
    fn auto_skips_ocrs_for_arabic_and_falls_back() {
        let all = vec![
            group("ocrs", &["eng"]),
            group("tesseract", &["eng", "ara"]),
            group("windows", &["en-US", "ar-SA"]),
        ];
        assert_eq!(
            choose_ocr_engine(&all, "auto", "ara", true, true, false).unwrap(),
            "tesseract"
        );
        assert_eq!(
            choose_ocr_engine(&all[..1], "auto", "eng", true, false, false).unwrap(),
            "ocrs"
        );
        assert_eq!(
            choose_ocr_engine(&all, "auto", "auto", true, true, false).unwrap(),
            "ocrs"
        );
        // Vietnamese diacritics are outside the ocrs model; Tesseract has it.
        let vie = vec![group("ocrs", &["eng"]), group("tesseract", &["eng", "vie"])];
        assert_eq!(
            choose_ocr_engine(&vie, "auto", "vie", true, false, false).unwrap(),
            "tesseract"
        );
        // Arabic with only a Windows pack installed routes to Windows.
        let win = vec![group("ocrs", &["eng"]), group("windows", &["ar-SA"])];
        assert_eq!(
            choose_ocr_engine(&win, "auto", "ara", true, true, false).unwrap(),
            "windows"
        );
    }

    #[test]
    fn auto_arabic_without_fallback_errors_clearly() {
        let err = choose_ocr_engine(&[], "auto", "ara", true, false, false)
            .expect_err("arabic with no engine available must fail");
        let msg = err.to_string();
        assert!(msg.contains("Western Latin"), "unexpected error: {msg}");
        assert!(msg.contains("tesseract"), "unexpected error: {msg}");
    }

    #[test]
    fn explicit_ocrs_with_arabic_errors_clearly() {
        let err = choose_ocr_engine(&[], "ocrs", "ara", true, false, false)
            .expect_err("explicit ocrs + arabic must fail");
        let msg = err.to_string();
        assert!(msg.contains("Western Latin"), "unexpected error: {msg}");
        assert_eq!(
            choose_ocr_engine(&[], "ocrs", "fra", true, false, false).unwrap(),
            "ocrs"
        );
    }

    #[test]
    fn uninstalled_language_fails_early_naming_installed_codes() {
        let all = vec![group("tesseract", &["eng", "ara", "osd"])];
        let err = choose_ocr_engine(&all, "tesseract", "fra", true, false, false)
            .expect_err("fra is not installed");
        let msg = err.to_string();
        assert!(msg.contains("'fra'"), "unexpected error: {msg}");
        assert!(
            msg.contains("tesseract: eng, ara, osd"),
            "unexpected error: {msg}"
        );
        // BCP-47 spellings and compounds validate against traineddata names.
        assert_eq!(
            choose_ocr_engine(&all, "tesseract", "ar-EG+en", true, false, false).unwrap(),
            "tesseract"
        );
        assert!(choose_ocr_engine(&all, "auto", "deu", true, false, false).is_err());
        // An engine with no language data reports that, not a guessed code.
        let bare = vec![group("tesseract", &[])];
        let err = choose_ocr_engine(&bare, "auto", "eng", true, false, false).unwrap_err();
        assert!(
            err.to_string().contains("no OCR language is installed"),
            "{err}"
        );
    }

    #[test]
    fn windows_language_matching_and_compound_rejection() {
        let langs = vec!["en-US".to_string(), "ar-SA".to_string()];
        assert!(ocr_engine_supports_language("windows", &langs, "ara"));
        assert!(ocr_engine_supports_language("windows", &langs, "ar-SA"));
        assert!(ocr_engine_supports_language("windows", &langs, "auto"));
        assert!(!ocr_engine_supports_language("windows", &langs, "fra"));
        assert!(!ocr_engine_supports_language("windows", &langs, "ara+eng"));
    }

    #[test]
    fn tesseract_auto_resolves_to_first_installed_without_eng() {
        let ara_only = vec!["ara".to_string(), "osd".to_string()];
        assert_eq!(resolve_tesseract_language(&ara_only, "auto"), "ara");
        let with_eng = vec!["ara".to_string(), "eng".to_string()];
        assert_eq!(resolve_tesseract_language(&with_eng, "auto"), "eng");
        assert_eq!(resolve_tesseract_language(&with_eng, "ar"), "ara");
        assert_eq!(resolve_tesseract_language(&[], "auto"), "eng");
    }

    #[test]
    fn parses_engine_language_listings() {
        assert_eq!(
            parse_tesseract_langs(
                "List of available languages in \"/usr/share\":\neng\nara\neng\n"
            ),
            vec!["eng".to_string(), "ara".to_string()]
        );
        assert_eq!(
            parse_windows_ocr_langs("en-US\r\nar-SA\n\nen-US\n"),
            vec!["en-US".to_string(), "ar-SA".to_string()]
        );
    }

    #[test]
    fn glyphless_invisible_layer_roundtrips_multilingual_shared_and_compact() {
        let mut doc = make_blank_pdf(3, [0, 0, 595, 842], None, 0);
        let page_ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
        let font_id = doc.new_object_id();
        let mut col = GlyphlessFontCollector::new(font_id);

        let w = |text: &str, x: f32, y: f32, width: f32| OcrWord {
            text: text.to_string(),
            x,
            y,
            width,
            height: 0.025,
            confidence: Some(95.0),
        };
        let p1 = vec![
            w("مرحبا", 0.60, 0.10, 0.14),
            w("بالعالم", 0.38, 0.10, 0.16),
            w("سلام", 0.62, 0.18, 0.10),
            w("دنیا", 0.44, 0.18, 0.10),
            w("سڵاو", 0.66, 0.26, 0.10),
            w("کوردستان", 0.40, 0.26, 0.18),
            w("ڕۆژێک", 0.20, 0.26, 0.14),
        ];
        let p2 = vec![
            w("Привет", 0.10, 0.10, 0.16),
            w("мир", 0.30, 0.10, 0.10),
            w("你好世界", 0.10, 0.18, 0.18),
        ];
        let p3 = vec![
            w("Invoice", 0.10, 0.10, 0.15),
            w("2026", 0.28, 0.10, 0.10),
            w("فاتورة", 0.42, 0.10, 0.14),
            w("150$", 0.60, 0.10, 0.10),
        ];

        graft_invisible_text_layer(&mut doc, page_ids[0], font_id, &mut col, &p1).unwrap();
        graft_invisible_text_layer(&mut doc, page_ids[1], font_id, &mut col, &p2).unwrap();
        graft_invisible_text_layer(&mut doc, page_ids[2], font_id, &mut col, &p3).unwrap();
        col.finalize(&mut doc).unwrap();

        let mut raw = Vec::new();
        doc.save_to(&mut raw).unwrap();
        let reloaded = Document::load_mem(&raw).unwrap();

        // Only 1 shared PaperbatGlyphless Type0 font across all 3 pages.
        let glyphless_count = reloaded
            .objects
            .values()
            .filter(|obj| {
                obj.as_dict()
                    .ok()
                    .and_then(|d| d.get(b"Subtype").ok())
                    .and_then(|o| o.as_name().ok())
                    == Some(b"Type0")
                    && obj
                        .as_dict()
                        .ok()
                        .and_then(|d| d.get(b"BaseFont").ok())
                        .and_then(|o| o.as_name().ok())
                        == Some(b"PaperbatGlyphless")
            })
            .count();
        assert_eq!(glyphless_count, 1);

        // Entire 3-page PDF with 6 scripts stays tiny (< 4 KB).
        assert!(
            raw.len() < 4096,
            "PDF unexpectedly large: {} bytes",
            raw.len()
        );

        // Zero '?' replacements and spaces preserved across all scripts.
        let t1 = reloaded.extract_text(&[1]).unwrap();
        let t2 = reloaded.extract_text(&[2]).unwrap();
        let t3 = reloaded.extract_text(&[3]).unwrap();
        for (idx, txt) in [(1, &t1), (2, &t2), (3, &t3)] {
            assert!(!txt.contains('?'), "page {idx} corrupted with '?': {txt}");
        }
        assert!(t1.contains("مرحبا بالعالم"), "missing Arabic space: {t1}");
        assert!(t1.contains("سلام دنیا"), "missing Persian space: {t1}");
        assert!(t1.contains("ڕۆژێک"), "missing Kurdish Sorani glyph: {t1}");
        assert!(t2.contains("Привет мир"), "missing Cyrillic: {t2}");
        assert!(t2.contains("你好世界"), "missing CJK: {t2}");
        assert!(t3.contains("Invoice 2026"), "missing Latin digits: {t3}");
        assert!(t3.contains("فاتورة"), "missing mixed bidi Arabic: {t3}");

        // /ActualText present on page 1 OCR stream for RTL words.
        let p1_bytes = reloaded.get_page_content(page_ids[0]);
        let p1_content = Content::decode(&p1_bytes).unwrap();
        let has_actual_text = p1_content.operations.iter().any(|op| {
            op.operator == "BDC"
                && op
                    .operands
                    .get(1)
                    .and_then(|o| o.as_dict().ok())
                    .is_some_and(|d| d.has(b"ActualText"))
        });
        assert!(
            has_actual_text,
            "expected /ActualText span for RTL OCR words"
        );
    }

    #[test]
    fn invisible_layer_handles_rotation_cropbox_and_balanced_q() {
        for (rot, crop) in [
            (0, Some([50, 40, 550, 740])),
            (90, None),
            (180, None),
            (270, Some([20, 30, 580, 790])),
        ] {
            let mut doc = make_blank_pdf(1, [0, 0, 612, 792], crop, rot);
            let page_id = *doc.get_pages().values().next().unwrap();
            let orig_stream =
                doc.add_object(Stream::new(dictionary! {}, b"q 0 0 100 100 re f".to_vec()));
            doc.get_object_mut(page_id)
                .unwrap()
                .as_dict_mut()
                .unwrap()
                .set("Contents", Object::Reference(orig_stream));

            let font_id = doc.new_object_id();
            let mut col = GlyphlessFontCollector::new(font_id);
            let words = vec![OcrWord {
                text: "RotatedOK".into(),
                x: 0.1,
                y: 0.1,
                width: 0.2,
                height: 0.03,
                confidence: None,
            }];
            graft_invisible_text_layer(&mut doc, page_id, font_id, &mut col, &words).unwrap();
            col.finalize(&mut doc).unwrap();

            let bytes = doc.get_page_content(page_id);
            let content = Content::decode(&bytes).unwrap();
            let mut depth = 0i32;
            let mut cm_count = 0usize;
            for op in &content.operations {
                match op.operator.as_str() {
                    "q" => depth += 1,
                    "Q" => depth -= 1,
                    "cm" => cm_count += 1,
                    _ => {}
                }
                assert!(depth >= 0, "negative q/Q depth on rot={rot}");
            }
            assert_eq!(depth, 0, "unbalanced q/Q on rot={rot} crop={crop:?}");
            assert_eq!(cm_count, 1, "expected exactly 1 cm transform on rot={rot}");

            let txt = doc.extract_text(&[1]).unwrap();
            assert!(txt.contains("RotatedOK"), "rot={rot} txt={txt}");
        }
    }

    #[test]
    fn reocr_replaces_pbocr_layer_and_hides_from_edit_pdf() {
        let mut doc = make_blank_pdf(1, [0, 0, 595, 842], None, 0);
        let page_id = *doc.get_pages().values().next().unwrap();
        let font_id = doc.new_object_id();
        let mut col = GlyphlessFontCollector::new(font_id);

        let w1 = vec![OcrWord {
            text: "FirstPass".into(),
            x: 0.1,
            y: 0.1,
            width: 0.2,
            height: 0.03,
            confidence: None,
        }];
        let w2 = vec![OcrWord {
            text: "SecondPass".into(),
            x: 0.1,
            y: 0.1,
            width: 0.22,
            height: 0.03,
            confidence: None,
        }];
        graft_invisible_text_layer(&mut doc, page_id, font_id, &mut col, &w1).unwrap();
        graft_invisible_text_layer(&mut doc, page_id, font_id, &mut col, &w2).unwrap();
        col.finalize(&mut doc).unwrap();

        let refs = page_content_refs(&mut doc, page_id).unwrap();
        let ocr_streams = refs
            .iter()
            .filter(|&&id| stream_has_marker(&doc, id, OCR_LAYER_MARKER))
            .count();
        assert_eq!(ocr_streams, 1, "expected re-OCR to replace prior layer");

        let txt = doc.extract_text(&[1]).unwrap();
        assert!(
            txt.contains("SecondPass"),
            "missing replacement text: {txt}"
        );
        assert!(!txt.contains("FirstPass"), "old OCR layer survived: {txt}");

        let mut buf = Vec::new();
        doc.save_to(&mut buf).unwrap();
        let tmp =
            std::env::temp_dir().join(format!("paperbat-reocr-edit-{}.pdf", std::process::id()));
        std::fs::write(&tmp, &buf).unwrap();
        let editable = crate::edit_in_place::inspect_page_elements(&tmp, 1).unwrap();
        let _ = std::fs::remove_file(&tmp);
        assert!(
            editable.text_blocks.is_empty(),
            "invisible 3 Tr OCR text should not appear in Edit PDF: {:?}",
            editable.text_blocks
        );
    }

    #[test]
    fn ppocr_status_and_language_support_reporting() {
        assert!(ocr_engine_supports_language("ppocr", &[], "ara"));
        assert!(ocr_engine_supports_language("ppocr", &[], "fas"));
        assert!(ocr_engine_supports_language("ppocr", &[], "urd"));
        assert!(ocr_engine_supports_language("ppocr", &[], "ckb"));
        assert!(ocr_engine_supports_language("ppocr", &[], "ara+eng"));
        assert!(!ocr_engine_supports_language("ppocr", &[], "eng"));
        assert!(!ocr_engine_supports_language("ppocr", &[], "auto"));

        let groups = collect_engine_languages(true, true, None, false, false);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].engine, "ocrs");
        assert_eq!(groups[1].engine, "ppocr");
        assert_eq!(groups[1].languages, vec!["ara", "fas", "urd", "ckb"]);
    }
}
