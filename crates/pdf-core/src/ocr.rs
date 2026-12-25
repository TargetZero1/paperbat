use crate::edit_in_place::{encode_winansi_bytes, mat_point, page_resources};
use crate::fonts::embed_unicode_fallback_text;
use crate::page::{begin_overlay, displayed_size, displayed_to_user};
#[cfg(feature = "ocr")]
use crate::render::{parse_pdf, render_page_rgba};
use crate::render::render_page_png;
use crate::{PdfError, Result, save_doc_atomic};
use lopdf::{Document, Object, ObjectId, StringFormat, content::Operation, dictionary};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

/// File name of the `ocrs` text detection model inside the model directory.
pub const DETECTION_MODEL_FILE: &str = "text-detection.onnx";
/// File name of the `ocrs` text recognition model inside the model directory.
pub const RECOGNITION_MODEL_FILE: &str = "text-recognition.onnx";
/// Where the authors of the `ocrs` engine publish its models (CC-BY-SA 4.0).
pub const OCRS_MODELS_URL: &str = "https://github.com/robertknight/ocrs-models";

#[cfg(feature = "ocr")]
const MAX_OCRS_PIXELS: f32 = 24_000_000.0;

#[derive(Debug, Clone, Default)]
pub struct OcrRunOptions<'a> {
    /// Pages to process (1-based). `None` processes the whole document.
    pub pages: Option<&'a [u32]>,
    pub lang: &'a str,
    pub dpi: u32,
    /// `"auto"`, `"ocrs"`, `"tesseract"`, or `"windows"`.
    pub engine: &'a str,
    /// Also process pages that already contain extractable text.
    pub force: bool,
    /// Optional folder containing `text-detection.onnx` and `text-recognition.onnx` for `ocrs`.
    pub models_dir: Option<&'a Path>,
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
        let engine = ocrs::OcrEngine::new(params)
            .map_err(|e| PdfError::InvalidInput(format!("Failed to initialize ocrs engine: {e}")))?;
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
                let (Some(first), Some(last)) = (w.chars().first(), w.chars().last()) else {
                    continue;
                };
                let left = first.rect.left() as f32;
                let right = last.rect.right() as f32;
                let top = w
                    .chars()
                    .iter()
                    .map(|c| c.rect.top())
                    .min()
                    .unwrap_or(first.rect.top()) as f32;
                let bottom = w
                    .chars()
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

static OCR_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrStatus {
    pub available: bool,
    pub engines: Vec<String>,
    pub default_engine: String,
    pub languages: Vec<String>,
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

fn list_tesseract_langs(bin: &Path) -> Vec<String> {
    let mut cmd = Command::new(bin);
    cmd.arg("--list-langs");
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut langs = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("List of available languages") {
            continue;
        }
        langs.push(t.to_string());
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
    cmd.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", script]);
    cmd.creation_flags(CREATE_NO_WINDOW);
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

#[cfg(not(target_os = "windows"))]
fn list_windows_ocr_langs() -> Vec<String> {
    Vec::new()
}

pub fn ocr_status() -> OcrStatus {
    let mut engines = Vec::new();
    let mut languages = Vec::new();

    if cfg!(feature = "ocr")
        && resolve_ocrs_models_dir(None)
            .as_deref()
            .is_some_and(has_ocrs_models)
    {
        engines.push("ocrs".to_string());
        languages.push("eng".to_string());
    }

    if let Some(bin) = find_tesseract_bin() {
        engines.push("tesseract".to_string());
        for l in list_tesseract_langs(&bin) {
            if !languages.contains(&l) {
                languages.push(l);
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        let win_langs = list_windows_ocr_langs();
        if !win_langs.is_empty() {
            engines.push("windows".to_string());
            for l in win_langs {
                if !languages.contains(&l) {
                    languages.push(l);
                }
            }
        }
    }

    let default_engine = engines.first().cloned().unwrap_or_default();
    OcrStatus {
        available: !engines.is_empty(),
        engines,
        default_engine,
        languages,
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

/// Parse JSON output from the Windows offline OCR script into text and normalized word boxes.
pub fn parse_windows_ocr_json(json_str: &str, img_w: u32, img_h: u32) -> (String, Vec<OcrWord>) {
    let trimmed = json_str.trim();
    if trimmed.is_empty() {
        return (String::new(), Vec::new());
    }
    let Ok(payload) = serde_json::from_str::<WinOcrPayload>(trimmed) else {
        return (String::new(), Vec::new());
    };
    let w_f = img_w.max(1) as f32;
    let h_f = img_h.max(1) as f32;
    let mut text_lines = Vec::new();
    let mut words = Vec::new();

    for line in payload.lines {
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

#[cfg(target_os = "windows")]
fn map_lang_to_bcp47(lang: &str) -> Option<&'static str> {
    let lo = lang.trim().to_ascii_lowercase();
    let primary = lo.split(['+', ',', ' ']).next().unwrap_or("");
    match primary {
        "" | "auto" => None,
        "eng" | "en" => Some("en"),
        "ind" | "id" => Some("id"),
        "fra" | "fre" | "fr" => Some("fr"),
        "deu" | "ger" | "de" => Some("de"),
        "spa" | "es" => Some("es"),
        "ita" | "it" => Some("it"),
        "por" | "pt" => Some("pt"),
        "nld" | "dut" | "nl" => Some("nl"),
        "pol" | "pl" => Some("pl"),
        "tur" | "tr" => Some("tr"),
        "ukr" | "uk" => Some("uk"),
        "rus" | "ru" => Some("ru"),
        "ara" | "ar" => Some("ar"),
        "jpn" | "ja" => Some("ja"),
        "kor" | "ko" => Some("ko"),
        "chi_sim" | "zh-cn" | "zh-hans" => Some("zh-Hans"),
        "chi_tra" | "zh-tw" | "zh-hant" => Some("zh-Hant"),
        "vie" | "vi" => Some("vi"),
        "hin" | "hi" => Some("hi"),
        _ => None,
    }
}

fn run_tesseract_on_png(
    bin: &Path,
    png_bytes: &[u8],
    img_w: u32,
    img_h: u32,
    lang: &str,
) -> Result<(String, Vec<OcrWord>)> {
    let seq = OCR_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_png = std::env::temp_dir().join(format!("paperbat-ocr-{}-{seq}.png", std::process::id()));
    std::fs::write(&tmp_png, png_bytes)?;

    let lang_arg = {
        let t = lang.trim();
        if t.is_empty() || t.eq_ignore_ascii_case("auto") {
            "eng"
        } else {
            t
        }
    };

    let mut cmd = Command::new(bin);
    cmd.arg(&tmp_png)
        .arg("stdout")
        .args(["--oem", "1", "--psm", "3", "-l", lang_arg, "tsv"]);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd.output();
    let _ = std::fs::remove_file(&tmp_png);

    let output = output.map_err(|e| PdfError::InvalidInput(format!("Failed to run tesseract: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PdfError::InvalidInput(format!(
            "Tesseract OCR failed: {}",
            stderr.trim()
        )));
    }
    let tsv = String::from_utf8_lossy(&output.stdout);
    Ok(parse_tesseract_tsv(&tsv, img_w, img_h))
}

#[cfg(target_os = "windows")]
fn run_windows_ocr_on_png(
    png_bytes: &[u8],
    img_w: u32,
    img_h: u32,
    lang: &str,
) -> Result<(String, Vec<OcrWord>)> {
    let seq = OCR_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_png = std::env::temp_dir().join(format!("paperbat-ocr-win-{}-{seq}.png", std::process::id()));
    std::fs::write(&tmp_png, png_bytes)?;

    let bcp_prefix = map_lang_to_bcp47(lang).unwrap_or("");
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

$imgPath = $env:PAPERBAT_OCR_IMAGE
$langPref = $env:PAPERBAT_OCR_LANG

$engine = $null
if ($langPref -and $langPref.Length -gt 0) {
    $avail = [Windows.Media.Ocr.OcrEngine]::AvailableRecognizerLanguages
    $match = $avail | Where-Object { $_.LanguageTag.ToLower().StartsWith($langPref.ToLower()) } | Select-Object -First 1
    if ($match) {
        $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($match)
    }
}
if (-not $engine) {
    $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
}
if (-not $engine) {
    $avail = [Windows.Media.Ocr.OcrEngine]::AvailableRecognizerLanguages
    if ($avail.Count -gt 0) {
        $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($avail[0])
    }
}
if (-not $engine) {
    throw "No Windows OCR language pack is installed."
}

$file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($imgPath)) ([Windows.Storage.StorageFile])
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
@{ lines = $linesOut } | ConvertTo-Json -Depth 5 -Compress
"#;

    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", script]);
    cmd.env("PAPERBAT_OCR_IMAGE", &tmp_png);
    cmd.env("PAPERBAT_OCR_LANG", bcp_prefix);
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd.output();
    let _ = std::fs::remove_file(&tmp_png);

    let output = output.map_err(|e| PdfError::InvalidInput(format!("Failed to invoke Windows OCR: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PdfError::InvalidInput(format!(
            "Windows offline OCR failed: {}",
            stderr.trim()
        )));
    }
    let json_str = String::from_utf8_lossy(&output.stdout);
    Ok(parse_windows_ocr_json(&json_str, img_w, img_h))
}

#[cfg(not(target_os = "windows"))]
fn run_windows_ocr_on_png(
    _png_bytes: &[u8],
    _img_w: u32,
    _img_h: u32,
    _lang: &str,
) -> Result<(String, Vec<OcrWord>)> {
    Err(PdfError::InvalidInput(
        "Windows OCR engine is only available on Windows. Install tesseract-ocr instead.".into(),
    ))
}

fn ensure_ocr_font(doc: &mut Document, page_id: ObjectId) -> String {
    let key = "PBOcr";
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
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
    fonts.set(key.as_bytes(), Object::Reference(font_id));
    resources.set("Font", Object::Dictionary(fonts));
    if let Ok(pd) = doc.get_object_mut(page_id).and_then(Object::as_dict_mut) {
        pd.set("Resources", Object::Dictionary(resources));
    }
    key.to_string()
}

fn is_winansi_representable(s: &str) -> bool {
    s.chars().all(|ch| {
        matches!(
            ch,
            '\u{0020}'..='\u{007E}'
                | '\u{00A0}'..='\u{00FF}'
                | '\u{20AC}'
                | '\u{2018}'
                | '\u{2019}'
                | '\u{201C}'
                | '\u{201D}'
                | '\u{2022}'
                | '\u{2013}'
                | '\u{2014}'
                | '\u{2122}'
                | '\t'
        )
    })
}

fn write_invisible_text_layer(
    doc: &mut Document,
    page_id: ObjectId,
    words: &[OcrWord],
) -> Result<()> {
    if words.is_empty() {
        return Ok(());
    }
    let (page_w, page_h) = displayed_size(doc, page_id);
    let to_user = displayed_to_user(doc, page_id);
    let ocr_font_key = ensure_ocr_font(doc, page_id);

    let unicode_words: Vec<&str> = words
        .iter()
        .map(|w| w.text.as_str())
        .filter(|t| !is_winansi_representable(t))
        .collect();
    let unicode_fb = if !unicode_words.is_empty() {
        embed_unicode_fallback_text(doc, page_id, &unicode_words, None, false, false).ok()
    } else {
        None
    };

    let mut content = begin_overlay(doc, page_id)?;
    content.operations.push(Operation::new("q", vec![]));
    content.operations.push(Operation::new("BT", vec![]));
    // Text rendering mode 3 = invisible (searchable and selectable, never obscures scanned pixels).
    content.operations.push(Operation::new("Tr", vec![3.into()]));

    let mut unicode_idx = 0usize;
    for w in words {
        let box_w_pt = (w.width * page_w).max(1.0);
        let box_h_pt = (w.height * page_h).max(4.0);
        let font_size = (box_h_pt * 0.88).clamp(3.0, 96.0);
        let dx = w.x * page_w;
        let dy = (1.0 - (w.y + w.height * 0.88)) * page_h;
        let (ux, uy) = mat_point(to_user, dx, dy);

        if !is_winansi_representable(&w.text)
            && let Some(ref fb) = unicode_fb
            && let Some(glyphs) = fb.lines.get(unicode_idx)
        {
            unicode_idx += 1;
            let raw_w1000 = fb.line_widths_1000.get(unicode_idx - 1).copied().unwrap_or(500.0);
            let natural_w = (raw_w1000 / 1000.0 * font_size).max(1.0);
            let tz = ((box_w_pt / natural_w) * 100.0).clamp(25.0, 400.0);
            content.operations.push(Operation::new(
                "Tf",
                vec![Object::Name(fb.font_key.as_bytes().to_vec()), font_size.into()],
            ));
            content.operations.push(Operation::new("Tz", vec![tz.into()]));
            content.operations.push(Operation::new(
                "Tm",
                vec![1.0.into(), 0.0.into(), 0.0.into(), 1.0.into(), ux.into(), uy.into()],
            ));
            let mut bytes = Vec::with_capacity(glyphs.len() * 2);
            for sg in glyphs {
                bytes.extend_from_slice(&sg.cid.to_be_bytes());
            }
            content.operations.push(Operation::new(
                "Tj",
                vec![Object::String(bytes, StringFormat::Hexadecimal)],
            ));
            continue;
        }

        let char_count = w.text.chars().count().max(1) as f32;
        let est_w = (char_count * font_size * 0.52).max(1.0);
        let tz = ((box_w_pt / est_w) * 100.0).clamp(25.0, 400.0);
        content.operations.push(Operation::new(
            "Tf",
            vec![Object::Name(ocr_font_key.as_bytes().to_vec()), font_size.into()],
        ));
        content.operations.push(Operation::new("Tz", vec![tz.into()]));
        content.operations.push(Operation::new(
            "Tm",
            vec![1.0.into(), 0.0.into(), 0.0.into(), 1.0.into(), ux.into(), uy.into()],
        ));
        content.operations.push(Operation::new(
            "Tj",
            vec![Object::String(
                encode_winansi_bytes(&w.text),
                StringFormat::Literal,
            )],
        ));
    }

    content.operations.push(Operation::new("ET", vec![]));
    content.operations.push(Operation::new("Q", vec![]));
    doc.change_page_content(page_id, content.encode()?)?;
    Ok(())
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
    let req_engine = opts.engine.trim().to_ascii_lowercase();
    let tesseract_bin = find_tesseract_bin();
    let resolved_models = resolve_ocrs_models_dir(opts.models_dir);
    let ocrs_available = cfg!(feature = "ocr")
        && resolved_models.as_deref().is_some_and(has_ocrs_models);

    let chosen_engine = match req_engine.as_str() {
        "" | "auto" => {
            if ocrs_available {
                "ocrs".to_string()
            } else if tesseract_bin.is_some() {
                "tesseract".to_string()
            } else if cfg!(target_os = "windows") {
                "windows".to_string()
            } else {
                return Err(PdfError::InvalidInput(
                    "No offline OCR engine found. Install tesseract-ocr (e.g. apt install tesseract-ocr / brew install tesseract) or provide ocrs models via --models / PAPERBAT_OCR_MODELS.".into(),
                ));
            }
        }
        "ocrs" => {
            if !cfg!(feature = "ocr") {
                return Err(PdfError::InvalidInput(
                    "The built-in ocrs engine is not enabled in this binary. Use the paperbat CLI or choose 'tesseract' / 'windows'.".into(),
                ));
            }
            "ocrs".to_string()
        }
        "tesseract" => {
            if tesseract_bin.is_none() {
                return Err(PdfError::InvalidInput(
                    "Tesseract CLI was not found on PATH or standard install directories.".into(),
                ));
            }
            "tesseract".to_string()
        }
        "windows" => {
            if !cfg!(target_os = "windows") {
                return Err(PdfError::InvalidInput(
                    "Windows offline OCR is only available on Windows.".into(),
                ));
            }
            "windows".to_string()
        }
        other => {
            return Err(PdfError::InvalidInput(format!(
                "Unsupported OCR engine '{other}'. Use 'auto', 'ocrs', 'tesseract', or 'windows'."
            )));
        }
    };

    let pdf_bytes = std::fs::read(input)?;
    let mut doc = match Document::load_mem(&pdf_bytes) {
        Ok(d) => d,
        Err(lopdf::Error::InvalidPassword | lopdf::Error::Decryption(_)) => {
            return Err(PdfError::PasswordRequired);
        }
        Err(e) => return Err(e.into()),
    };
    if doc.is_encrypted() {
        return Err(PdfError::InvalidInput(
            "Document is password-protected; unlock it before running OCR.".into(),
        ));
    }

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
    let parsed_pdf = if chosen_engine == "ocrs" {
        Some(parse_pdf(pdf_bytes)?)
    } else {
        None
    };

    let base_scale = (opts.dpi.clamp(150, 300) as f32) / 72.0;
    let mut page_results = Vec::with_capacity(target_pages.len());
    let mut all_text = Vec::with_capacity(target_pages.len());
    let mut total_words = 0usize;

    for page_num in target_pages {
        if output.is_some()
            && !opts.force
            && doc
                .extract_text(&[page_num])
                .is_ok_and(|t| !t.trim().is_empty())
        {
            page_results.push(OcrPageResult {
                page: page_num,
                word_count: 0,
                text: String::new(),
            });
            continue;
        }

        let (text, words) = if chosen_engine == "ocrs" {
            #[cfg(feature = "ocr")]
            {
                let page_id = page_map[&page_num];
                let (pw, ph) = displayed_size(&doc, page_id);
                let scale = base_scale.min((MAX_OCRS_PIXELS / (pw * ph).max(1.0)).sqrt());
                let rgba = render_page_rgba(parsed_pdf.as_ref().expect("parsed above"), page_num, scale)?;
                let rgb = image::DynamicImage::ImageRgba8(rgba).into_rgb8();
                ocrs_engine.as_ref().expect("loaded above").recognize_rgb(&rgb)?
            }
            #[cfg(not(feature = "ocr"))]
            {
                unreachable!("guarded above")
            }
        } else {
            let rendered = render_page_png(input, page_num, base_scale)?;
            if chosen_engine == "tesseract" {
                let bin = tesseract_bin.as_deref().expect("checked above");
                run_tesseract_on_png(bin, &rendered.png_bytes, rendered.width, rendered.height, opts.lang)?
            } else {
                run_windows_ocr_on_png(&rendered.png_bytes, rendered.width, rendered.height, opts.lang)?
            }
        };

        if output.is_some()
            && !words.is_empty()
            && let Some(&page_id) = page_map.get(&page_num)
        {
            write_invisible_text_layer(&mut doc, page_id, &words)?;
        }

        total_words += words.len();
        all_text.push(format!("--- Page {page_num} ---\n{text}"));
        page_results.push(OcrPageResult {
            page: page_num,
            word_count: words.len(),
            text,
        });
    }

    if let Some(out_path) = output {
        save_doc_atomic(&mut doc, out_path)?;
    }

    let used_lang = {
        let t = opts.lang.trim();
        if t.is_empty() {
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
