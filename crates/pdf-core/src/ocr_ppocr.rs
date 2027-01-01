//! PP-OCRv5 Arabic-script OCR runner inside `pdf-core` behind the `ocr` feature.
//! Models stay optional outside the binary and are discovered from the local models folder only.

#[cfg(feature = "ocr")]
use crate::ocr::OcrWord;
#[cfg(feature = "ocr")]
use crate::{PdfError, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

/// File name of the shared text detection model inside the models folder.
pub const PPOCR_DET_MODEL_FILE: &str = "PP-OCRv5_mobile_det.onnx";
/// File name of the Arabic-script recognition model inside the models folder.
pub const PPOCR_ARABIC_REC_MODEL_FILE: &str = "arabic_PP-OCRv5_mobile_rec.onnx";
/// File name of the text-line orientation classifier inside the models folder.
pub const PPOCR_ORI_MODEL_FILE: &str = "PP-LCNet_x0_25_textline_ori.onnx";
/// Base URL for the verified Apache-2.0 `ocr-models-v1` release assets.
pub const PPOCR_MODELS_URL: &str =
    "https://github.com/TargetZero1/paperbat/releases/download/ocr-models-v1";
/// Verified `(filename, SHA-256)` entries for the `ocr-models-v1` release pack.
pub const PPOCR_PACK_SHA256: &[(&str, &str)] = &[
    (
        PPOCR_DET_MODEL_FILE,
        "a431985659dc921974177a95adcfbb90fd9e51989a5e04d70d0b75f597b6e61d",
    ),
    (
        PPOCR_ARABIC_REC_MODEL_FILE,
        "799113ebf267fbe742deb99eb36e8d42c9ddc5291ceacf92add41b4d52a59110",
    ),
    (
        PPOCR_ORI_MODEL_FILE,
        "94a6a0a0425f2b5f08b5df72086f2d72abe40f1d22f6d12d2cd83674f11f2ff3",
    ),
];
/// Verified `(filename, size in bytes)` entries for the `ocr-models-v1` release pack,
/// in the same order as [`PPOCR_PACK_SHA256`].
pub const PPOCR_PACK_SIZES: &[(&str, u64)] = &[
    (PPOCR_DET_MODEL_FILE, 4_826_518),
    (PPOCR_ARABIC_REC_MODEL_FILE, 7_998_947),
    (PPOCR_ORI_MODEL_FILE, 1_019_454),
];
/// Total size in bytes of the full `ocr-models-v1` pack (about 13.2 MiB).
pub const PPOCR_PACK_TOTAL_BYTES: u64 = 13_844_919;

// Detector parameters tuned on Arabic pages (BENCHMARK 2026-12-27).
#[cfg(feature = "ocr")]
const DET_LIMIT_SIDE_LEN: f32 = 1600.0;
#[cfg(feature = "ocr")]
const DET_THRESH: f32 = 0.3;
#[cfg(feature = "ocr")]
const DET_BOX_THRESH: f32 = 0.6;
#[cfg(feature = "ocr")]
const DET_UNCLIP_RATIO: f32 = 1.8;
#[cfg(feature = "ocr")]
const REC_HEIGHT: u32 = 48;

/// Official Arabic recognition dictionary: 747 entries matching `inference.yml`.
#[cfg(any(feature = "ocr", test))]
const ARABIC_DICT: [&str; 747] = [
    "!", "\"", "#", "$", "%", "&", "'", "(", ")", "*", "+", ",", "-", ".", "/", "0", "1", "2", "3",
    "4", "5", "6", "7", "8", "9", ":", ";", "<", "=", ">", "?", "A", "B", "C", "D", "E", "F", "G",
    "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
    "[", "]", "_", "`", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o",
    "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z", "©", "‥", "{", "}", "\\", "|", "@", "^",
    "~", "÷", "∕", "∙", "⋅", "·", "±", "∓", "∩", "∪", "□", "←", "↔", "⇒", "⇐", "⇔", "∀", "∃", "∄",
    "∴", "∵", "∝", "∞", "⊥", "∟", "∠", "∡", "∢", "′", "″", "∥", "⊾", "⊿", "∂", "∫", "∬", "∭", "∮",
    "∯", "∰", "∑", "∏", "√", "∛", "∜", "∱", "∲", "∳", "∶", "∷", "∼", "®", "℉", "Ω", "℧", "Å", "⌀",
    "ℏ", "⅀", "⍺", "⍵", "¢", "€", "£", "¥", "₿", "Ⅰ", "Ⅱ", "Ⅲ", "Ⅳ", "Ⅴ", "Ⅵ", "Ⅶ", "Ⅷ", "Ⅸ", "Ⅹ",
    "Ⅺ", "Ⅻ", "ⅰ", "ⅱ", "ⅲ", "ⅳ", "ⅴ", "ⅵ", "ⅶ", "ⅷ", "ⅸ", "ⅹ", "ⅺ", "ⅻ", "➀", "➁", "➂", "➃", "➄",
    "➅", "➆", "➇", "➈", "➉", "➊", "➋", "➌", "➍", "➎", "➏", "➐", "➑", "➒", "➓", "❶", "❷", "❸", "❹",
    "❺", "❻", "❼", "❽", "❾", "❿", "①", "②", "③", "④", "⑤", "⑥", "⑦", "⑧", "⑨", "⑩", "●", "▶", "𝑢",
    "︽", "–", "﹥", "𝜓", "•", "∋", "ƒ", "०", "⬆", "Ạ", "◀", "", "▫", "︾", "À", "Á", "Â", "Ã",
    "Ä", "Å", "Æ", "Ç", "È", "É", "Ê", "Ë", "Ì", "Í", "Î", "Ï", "Ð", "Ñ", "Ò", "Ó", "Ô", "Õ", "Ö",
    "Ø", "Ù", "Ú", "Û", "Ü", "Ý", "Þ", "à", "á", "â", "ã", "ä", "å", "æ", "ç", "è", "é", "ê", "ë",
    "ì", "í", "î", "ï", "ð", "ñ", "ò", "ó", "ô", "õ", "ö", "ø", "ù", "ú", "û", "ü", "ý", "þ", "ÿ",
    "¡", "¤", "¦", "§", "¨", "ª", "«", "¬", "¯", "°", "²", "³", "´", "µ", "¶", "¸", "¹", "º", "»",
    "¼", "½", "¾", "¿", "×", "‐", "‑", "‒", "—", "―", "‖", "‗", "‘", "’", "‚", "‛", "“", "”", "„",
    "‟", "†", "‡", "‣", "․", "…", "‧", "‰", "‴", "‵", "‶", "‷", "‸", "‹", "›", "※", "‼", "‽", "‾",
    "₤", "₡", "₹", "−", "∖", "∗", "≈", "≠", "≡", "≤", "≥", "⊂", "⊃", "↑", "→", "↓", "↕", "™", "Ω",
    "℮", "∆", "✓", "✗", "✘", "▪", "◼", "✔", "✕", "☑", "☒", "№", "₽", "₴", "Α", "α", "Β", "β", "Γ",
    "γ", "Δ", "δ", "Ε", "ε", "Ζ", "ζ", "Η", "η", "Θ", "θ", "Ι", "ι", "Κ", "κ", "Λ", "λ", "Μ", "μ",
    "Ν", "ν", "Ξ", "ξ", "Ο", "ο", "Π", "π", "Ρ", "ρ", "Σ", "σ", "ς", "Τ", "τ", "Υ", "υ", "Φ", "φ",
    "Χ", "χ", "Ψ", "ψ", "ω", "ـ", "،", "؍", "؎", "؏", "ؐ", "ؑ", "ؒ", "ؓ", "ؔ", "ؕ", "ؖ", "ؗ", "ؘ", "ؙ", "ؚ",
    "؛", "؞", "؟", "ء", "آ", "أ", "ؤ", "إ", "ئ", "ا", "ب", "ة", "ت", "ث", "ج", "ح", "خ", "د", "ذ",
    "ر", "ز", "س", "ش", "ص", "ض", "ط", "ظ", "ع", "غ", "ف", "ق", "ك", "ل", "م", "ن", "ه", "و", "ى",
    "ي", "ً", "ٌ", "ٍ", "َ", "ُ", "ِ", "ّ", "ْ", "ٓ", "ٔ", "ٕ", "ٖ", "ٗ", "ٚ", "ٛ", "ٜ", "ٝ", "ٞ", "ٟ", "ٰ", "ٱ", "ٲ",
    "ٳ", "ٴ", "ٵ", "ٶ", "ٷ", "ٸ", "ٹ", "ٺ", "ٻ", "ټ", "ٽ", "پ", "ٿ", "ڀ", "ځ", "ڂ", "ڃ", "ڄ", "څ",
    "چ", "ڇ", "ڈ", "ډ", "ڊ", "ڋ", "ڌ", "ڍ", "ڎ", "ڏ", "ڐ", "ڑ", "ڒ", "ړ", "ڔ", "ڕ", "ږ", "ڗ", "ژ",
    "ڙ", "ښ", "ڛ", "ڜ", "ڝ", "ڞ", "ڟ", "ڠ", "ڡ", "ڢ", "ڣ", "ڤ", "ڥ", "ڦ", "ڧ", "ڨ", "ک", "ڪ", "ګ",
    "ڬ", "ڭ", "ڮ", "گ", "ڰ", "ڱ", "ڲ", "ڳ", "ڴ", "ڵ", "ڶ", "ڷ", "ڸ", "ڹ", "ں", "ڻ", "ڼ", "ڽ", "ھ",
    "ڿ", "ۀ", "ہ", "ۂ", "ۃ", "ۄ", "ۅ", "ۆ", "ۇ", "ۈ", "ۉ", "ۊ", "ۋ", "ی", "ۍ", "ێ", "ۏ", "ې", "ۑ",
    "ے", "ۓ", "۔", "ە", "ۖ", "ۗ", "ۘ", "ۙ", "ۚ", "ۛ", "ۜ", "۞", "ۡ", "ۢ", "ۣ", "ۤ", "ۥ", "ۦ", "ۧ", "ۨ", "۩", "ۭ",
    "ۮ", "ۯ", "ݐ", "ݑ", "ݒ", "ݓ", "ݔ", "ݕ", "ݖ", "ݗ", "ݘ", "ݙ", "ݚ", "ݛ", "ݜ", "ݝ", "ݞ", "ݟ", "ݠ",
    "ݡ", "ݢ", "ݣ", "ݤ", "ݥ", "ݦ", "ݧ", "ݨ", "ݩ", "ݪ", "ݫ", "ݬ", "ݭ", "ݮ", "ݯ", "ݰ", "ݱ", "ݲ", "ݳ",
    "ݴ", "ݵ", "ݶ", "ݷ", "ݸ", "ݹ", "ݺ", "ݻ", "ݼ", "ݽ", "ݾ", "ݿ", "٠", "١", "٢", "٣", "٤", "٥", "٦",
    "٧", "٨", "٩", "٪", "٫", "٬", "۰", "۱", "۲", "۳", "۴", "۵", "۶", "۷", "۸", "۹", "ﭙ", "ﭚ", "ﭪ",
    "ﭭ", "ﭺ", "ﭽ", "ﷲ", "﷼", "٠", "١", "٢", "٣", "٤", "٥", "٦", "٧", "٨", "٩", "٪", "٫", "٬", "۰",
    "۱", "۲", "۳", "۴", "۵", "۶", "۷", "۸", "۹", "ﭙ", "ﭚ", "ﭪ", "ﭭ", "ﭺ", "ﭽ", "ﷲ", "﷼",
];

/// Returns true when the optional text-line orientation model exists in `dir`.
pub fn has_ppocr_orientation_pack(dir: &Path) -> bool {
    dir.join(PPOCR_ORI_MODEL_FILE).is_file()
}

/// Returns true when both required Arabic PP-OCR model files exist in `dir`.
pub fn has_ppocr_arabic_pack(dir: &Path) -> bool {
    dir.join(PPOCR_DET_MODEL_FILE).is_file() && dir.join(PPOCR_ARABIC_REC_MODEL_FILE).is_file()
}

/// Per-user folder the desktop app downloads the PP-OCR pack into:
/// `%LOCALAPPDATA%\Paperbat\ocr-models` on Windows,
/// `~/Library/Application Support/Paperbat/ocr-models` on macOS, and
/// `$XDG_DATA_HOME/paperbat/ocr-models` (or `~/.local/share/paperbat/ocr-models`)
/// on Linux. `None` when the platform base folder cannot be determined.
pub fn ppocr_user_models_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        user_models_dir_for(
            "windows",
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
            None,
            None,
        )
    }
    #[cfg(target_os = "macos")]
    {
        user_models_dir_for(
            "macos",
            None,
            std::env::var_os("HOME").map(PathBuf::from),
            None,
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        user_models_dir_for(
            "linux",
            None,
            std::env::var_os("HOME").map(PathBuf::from),
            std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        )
    }
}

/// Pure path builder behind [`ppocr_user_models_dir`], split out for tests.
fn user_models_dir_for(
    platform: &str,
    local_app_data: Option<PathBuf>,
    home: Option<PathBuf>,
    xdg_data_home: Option<PathBuf>,
) -> Option<PathBuf> {
    match platform {
        "windows" => local_app_data.map(|base| base.join("Paperbat").join("ocr-models")),
        "macos" => home.map(|base| {
            base.join("Library")
                .join("Application Support")
                .join("Paperbat")
                .join("ocr-models")
        }),
        _ => {
            let base = match xdg_data_home {
                Some(dir) if dir.is_absolute() || dir.to_str().is_some_and(|s| s.starts_with('/')) => {
                    Some(dir)
                }
                _ => home.map(|h| h.join(".local").join("share")),
            };
            base.map(|base| base.join("paperbat").join("ocr-models"))
        }
    }
}

/// Locate the PP-OCR models directory: explicit path, then `PAPERBAT_OCR_MODELS`,
/// then the per-user download folder ([`ppocr_user_models_dir`]), then
/// `ocr-models` next to the executable.
pub fn resolve_ppocr_models_dir(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return has_ppocr_arabic_pack(p).then(|| p.to_path_buf());
    }
    if let Some(env_dir) = std::env::var_os("PAPERBAT_OCR_MODELS") {
        let p = PathBuf::from(env_dir);
        if has_ppocr_arabic_pack(&p) {
            return Some(p);
        }
    }
    if let Some(p) = ppocr_user_models_dir()
        && has_ppocr_arabic_pack(&p)
    {
        return Some(p);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let p = dir.join("ocr-models");
        if has_ppocr_arabic_pack(&p) {
            return Some(p);
        }
    }
    None
}

/// SHA-256 of a file as lowercase hex, streamed so large models stay out of memory.
/// `None` when the file cannot be read.
pub fn sha256_file_hex(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// True only when `path` exists and its SHA-256 equals `expected_sha256`
/// (compared case-insensitively). A missing, unreadable, or corrupt file is `false`.
pub fn verify_ppocr_file(path: &Path, expected_sha256: &str) -> bool {
    sha256_file_hex(path).is_some_and(|actual| actual.eq_ignore_ascii_case(expected_sha256))
}

/// One pack file as found on disk inside a models folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PpocrPackFileStatus {
    pub name: String,
    pub present: bool,
    /// Present with the exact expected size and a matching SHA-256.
    pub verified: bool,
    /// Actual size on disk in bytes; `0` when absent.
    pub size: u64,
}

/// Install state of the optional PP-OCR Arabic-script model pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PpocrPackStatus {
    /// Both required models (detection + Arabic recognition) are present.
    pub installed: bool,
    /// The optional text-line orientation model is present.
    pub orientation_installed: bool,
    /// Every pack file is present and matches its embedded SHA-256.
    pub verified: bool,
    /// Folder the status was read from (the download target when nothing is installed).
    pub models_dir: Option<String>,
    /// Expected size of the full pack in bytes ([`PPOCR_PACK_TOTAL_BYTES`]).
    pub total_bytes: u64,
    pub files: Vec<PpocrPackFileStatus>,
}

impl Default for PpocrPackStatus {
    fn default() -> Self {
        Self {
            installed: false,
            orientation_installed: false,
            verified: false,
            models_dir: None,
            total_bytes: PPOCR_PACK_TOTAL_BYTES,
            files: PPOCR_PACK_SIZES
                .iter()
                .map(|(name, _)| PpocrPackFileStatus {
                    name: (*name).to_string(),
                    present: false,
                    verified: false,
                    size: 0,
                })
                .collect(),
        }
    }
}

/// Report the pack state for the folder [`resolve_ppocr_models_dir`] picks, or —
/// when no complete pack exists anywhere — for the explicit folder if one was
/// given, else the per-user download folder, so partial downloads still show.
/// Present files are hashed, so this reads up to the full pack size.
pub fn ppocr_pack_status(explicit: Option<&Path>) -> PpocrPackStatus {
    let dir = resolve_ppocr_models_dir(explicit)
        .or_else(|| explicit.map(Path::to_path_buf))
        .or_else(ppocr_user_models_dir)
        .or_else(|| std::env::var_os("PAPERBAT_OCR_MODELS").map(PathBuf::from));
    match dir {
        Some(dir) => ppocr_pack_status_in(&dir, PPOCR_PACK_SHA256, PPOCR_PACK_SIZES),
        None => PpocrPackStatus::default(),
    }
}

/// Pack status of one concrete folder against an expected `(name, sha256)` /
/// `(name, size)` table; split out so tests can use a synthetic pack.
fn ppocr_pack_status_in(
    dir: &Path,
    pack_sha256: &[(&str, &str)],
    pack_sizes: &[(&str, u64)],
) -> PpocrPackStatus {
    let files: Vec<PpocrPackFileStatus> = pack_sha256
        .iter()
        .map(|(name, sha)| {
            let path = dir.join(name);
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            let present = path.is_file();
            let expected_size = pack_sizes.iter().find(|(n, _)| n == name).map(|(_, s)| *s);
            // A size mismatch already proves the hash differs; skip hashing then.
            let verified = present && expected_size == Some(size) && verify_ppocr_file(&path, sha);
            PpocrPackFileStatus {
                name: (*name).to_string(),
                present,
                verified,
                size: if present { size } else { 0 },
            }
        })
        .collect();
    let present_of = |name: &str| files.iter().any(|f| f.name == name && f.present);
    PpocrPackStatus {
        installed: present_of(PPOCR_DET_MODEL_FILE) && present_of(PPOCR_ARABIC_REC_MODEL_FILE),
        orientation_installed: present_of(PPOCR_ORI_MODEL_FILE),
        verified: !files.is_empty() && files.iter().all(|f| f.verified),
        models_dir: Some(dir.to_string_lossy().into_owned()),
        total_bytes: pack_sizes.iter().map(|(_, s)| *s).sum(),
        files,
    }
}

/// Returns true when `lang` targets an Arabic-script language handled by this pack.
pub fn ppocr_supports_lang(lang: &str) -> bool {
    lang.split('+').all(|part| {
        let base = part.trim().to_ascii_lowercase();
        let base = base.split('-').next().unwrap_or("");
        matches!(
            base,
            "ar" | "ara" | "fa" | "fas" | "per" | "ur" | "urd" | "ckb" | "eng" | "en" | "auto" | ""
        )
    }) && lang.split('+').any(|part| {
        let base = part.trim().to_ascii_lowercase();
        let base = base.split('-').next().unwrap_or("");
        matches!(
            base,
            "ar" | "ara" | "fa" | "fas" | "per" | "ur" | "urd" | "ckb"
        )
    })
}

/// PP-OCRv5 engine: shared DB detector plus Arabic-script recognizer running on `rten`.
#[cfg(feature = "ocr")]
use rten_tensor::{AsView, Layout};

#[cfg(feature = "ocr")]
type RecognizedSegment = (String, u32, u32, Option<f32>);

#[cfg(feature = "ocr")]
pub struct PpOcrEngine {
    det: rten::Model,
    rec: rten::Model,
    ori: Option<rten::Model>,
    detect_orientation: bool,
}

#[cfg(feature = "ocr")]
impl PpOcrEngine {
    /// Load the detection and Arabic recognition models from the local models directory.
    pub fn load(model_dir: &Path) -> Result<Self> {
        let load = |name: &str| {
            let path = model_dir.join(name);
            if !path.is_file() {
                return Err(PdfError::InvalidInput(format!(
                    "Arabic OCR model pack not found: {}. Place {PPOCR_DET_MODEL_FILE} and {PPOCR_ARABIC_REC_MODEL_FILE} in the OCR models folder.",
                    path.display()
                )));
            }
            rten::Model::load_file(&path).map_err(|e| {
                PdfError::InvalidInput(format!("Could not load OCR model {}: {e}", path.display()))
            })
        };
        Ok(Self {
            det: load(PPOCR_DET_MODEL_FILE)?,
            rec: load(PPOCR_ARABIC_REC_MODEL_FILE)?,
            ori: None,
            detect_orientation: false,
        })
    }

    /// Enable per-line 180-degree orientation correction using the optional
    /// `PP-LCNet_x0_25_textline_ori` model from the same models folder.
    /// Off by default; enabling it without the model file is a clear error.
    pub fn with_orientation_detection(mut self, model_dir: &Path, enabled: bool) -> Result<Self> {
        self.detect_orientation = enabled;
        if enabled {
            let path = model_dir.join(PPOCR_ORI_MODEL_FILE);
            if !path.is_file() {
                return Err(PdfError::InvalidInput(format!(
                    "Orientation detection was requested but {PPOCR_ORI_MODEL_FILE} is not in the OCR models folder. Download it from {PPOCR_MODELS_URL}/{PPOCR_ORI_MODEL_FILE} or disable orientation detection."
                )));
            }
            self.ori = Some(rten::Model::load_file(&path).map_err(|e| {
                PdfError::InvalidInput(format!("Could not load OCR model {}: {e}", path.display()))
            })?);
        }
        Ok(self)
    }

    /// Classify a line crop as upright (`false`) or rotated 180 degrees (`true`).
    fn line_is_rotated_180(&self, crop: &image::RgbImage) -> Result<bool> {
        let Some(ori) = &self.ori else {
            return Ok(false);
        };
        // Official preprocessing: resize to 160x80, ImageNet normalization, RGB.
        let resized = resize_bilinear(crop, 160, 80);
        let mean = [0.485f32, 0.456, 0.406];
        let std = [0.229f32, 0.224, 0.225];
        let mut data = vec![0.0f32; 3 * 160 * 80];
        for (i, px) in resized.pixels().enumerate() {
            for c in 0..3 {
                data[c * 160 * 80 + i] = (px[c] as f32 / 255.0 - mean[c]) / std[c];
            }
        }
        let input = rten_tensor::NdTensor::from_data([1, 3, 80, 160], data);
        let out: rten_tensor::Tensor<f32> = ori
            .run_one(input.into(), None)
            .map_err(|e| PdfError::InvalidInput(format!("Arabic OCR orientation failed: {e}")))?
            .try_into()
            .map_err(|_| {
                PdfError::InvalidInput("Arabic OCR orientation output is not f32".into())
            })?;
        let vals = out.to_vec();
        if vals.len() < 2 {
            return Err(PdfError::InvalidInput(
                "Arabic OCR orientation output shape mismatch".into(),
            ));
        }
        Ok(vals[1] > vals[0])
    }

    /// Recognize a full page: detect lines, quad-crop, and recognize word segments RTL.
    pub fn recognize_rgb(&self, image: &image::RgbImage) -> Result<(String, Vec<OcrWord>)> {
        let quads = self.detect_lines(image)?;
        let (img_w, img_h) = (image.width().max(1) as f32, image.height().max(1) as f32);
        let mut lines: Vec<(String, Vec<OcrWord>)> = Vec::new();
        let (mut rotated_lines, mut total_lines) = (0usize, 0usize);
        for quad in &quads {
            let Some(crop) = quad_crop(image, quad) else {
                continue;
            };
            let rotated = self.detect_orientation && self.line_is_rotated_180(&crop)?;
            total_lines += 1;
            if rotated {
                rotated_lines += 1;
            }
            let crop = if rotated { rotate_180(&crop) } else { crop };
            let (line_text, segs) = self.recognize_line_segmented(&crop)?;
            if line_text.trim().is_empty() {
                continue;
            }
            // Bounding box of the line quad for distributing segmented word boxes.
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, 0.0f32, 0.0f32);
            for p in quad {
                x0 = x0.min(p.0);
                y0 = y0.min(p.1);
                x1 = x1.max(p.0);
                y1 = y1.max(p.1);
            }
            let crop_w = crop.width().max(1) as f32;
            let mut line_words = Vec::new();
            for (word, sx0, sx1, confidence) in segs {
                let wx = x0 + (x1 - x0) * (sx0 as f32 / crop_w);
                let ww = (x1 - x0) * ((sx1 - sx0) as f32 / crop_w);
                line_words.push(OcrWord {
                    text: word,
                    x: (wx / img_w).clamp(0.0, 1.0),
                    y: (y0 / img_h).clamp(0.0, 1.0),
                    width: (ww.max(1.0) / img_w).clamp(0.0, 1.0),
                    height: ((y1 - y0).max(1.0) / img_h).clamp(0.0, 1.0),
                    confidence,
                });
            }
            lines.push((line_text, line_words));
        }
        // An upside-down page reads bottom-to-top once its lines are flipped.
        if total_lines > 0 && rotated_lines * 2 > total_lines {
            lines.reverse();
        }
        let text = lines
            .iter()
            .map(|(t, _)| t.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let words = lines.into_iter().flat_map(|(_, w)| w).collect();
        Ok((text, words))
    }

    /// Run the DB text detector and return line quads sorted top to bottom.
    fn detect_lines(&self, image: &image::RgbImage) -> Result<Vec<[(f32, f32); 4]>> {
        if image.width() == 0 || image.height() == 0 {
            return Ok(Vec::new());
        }
        let (w, h) = (image.width() as f32, image.height() as f32);
        let scale = DET_LIMIT_SIDE_LEN / w.max(h);
        let nw = ((w * scale / 32.0).round() as u32 * 32).max(32);
        let nh = ((h * scale / 32.0).round() as u32 * 32).max(32);
        let resized = resize_bilinear(image, nw, nh);
        // ImageNet normalization in BGR channel order matching the official model export.
        let mean = [0.485f32, 0.456, 0.406];
        let std = [0.229f32, 0.224, 0.225];
        let mut data = vec![0.0f32; 3 * (nw * nh) as usize];
        for (i, px) in resized.pixels().enumerate() {
            for c in 0..3 {
                data[c * (nw * nh) as usize + i] = (px[2 - c] as f32 / 255.0 - mean[c]) / std[c];
            }
        }
        let input = rten_tensor::NdTensor::from_data([1, 3, nh as usize, nw as usize], data);
        let out: rten_tensor::Tensor<f32> = self
            .det
            .run_one(input.into(), None)
            .map_err(|e| PdfError::InvalidInput(format!("Arabic OCR detection failed: {e}")))?
            .try_into()
            .map_err(|_| PdfError::InvalidInput("Arabic OCR detector output is not f32".into()))?;
        let prob = out.to_vec();
        let expected = (nw as usize).saturating_mul(nh as usize);
        if prob.len() < expected {
            return Err(PdfError::InvalidInput(
                "Arabic OCR detector output shape mismatch".into(),
            ));
        }
        let (sx, sy) = (w / nw as f32, h / nh as f32);
        let mut quads = db_post_process(&prob, nw as usize, nh as usize);
        for quad in &mut quads {
            for p in quad.iter_mut() {
                p.0 *= sx;
                p.1 *= sy;
            }
        }
        Ok(order_line_quads(quads, w))
    }

    /// Recognize a line as right-to-left word segments and restore logical order per segment.
    fn recognize_line_segmented(
        &self,
        crop: &image::RgbImage,
    ) -> Result<(String, Vec<RecognizedSegment>)> {
        let segs = word_segments(crop);
        if segs.is_empty() {
            let (text, confidence) = self.recognize_crop(crop)?;
            return Ok((text.clone(), vec![(text, 0, crop.width(), confidence)]));
        }
        let mut words = Vec::new();
        for &(x0, x1) in segs.iter().rev() {
            let pad = 3u32;
            let sx0 = x0.saturating_sub(pad);
            let sx1 = (x1 + pad).min(crop.width());
            let sub = crop_columns(crop, sx0, sx1);
            if sub.width() == 0 || sub.height() == 0 {
                continue;
            }
            let sub = trim_vertical_whitespace(&sub);
            let (word, confidence) = self.recognize_crop(&sub)?;
            let word = word.trim().to_string();
            if !word.is_empty() {
                words.push((word, x0, x1, confidence));
            }
        }
        let text = words
            .iter()
            .map(|w| w.0.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        Ok((text, words))
    }

    /// Recognize one crop with the Arabic model, run CTC decoding, and convert visual to logical order.
    fn recognize_crop(&self, crop: &image::RgbImage) -> Result<(String, Option<f32>)> {
        if crop.width() == 0 || crop.height() == 0 {
            return Ok((String::new(), None));
        }
        let nw = ((crop.width() as f32 * REC_HEIGHT as f32 / crop.height() as f32).round() as u32)
            .clamp(16, 4096);
        let resized = resize_bilinear(crop, nw, REC_HEIGHT);
        let mut data = vec![0.0f32; 3 * (nw * REC_HEIGHT) as usize];
        for (i, px) in resized.pixels().enumerate() {
            for c in 0..3 {
                data[c * (nw * REC_HEIGHT) as usize + i] = (px[2 - c] as f32 / 255.0 - 0.5) / 0.5;
            }
        }
        let input =
            rten_tensor::NdTensor::from_data([1, 3, REC_HEIGHT as usize, nw as usize], data);
        let out: rten_tensor::Tensor<f32> = self
            .rec
            .run_one(input.into(), None)
            .map_err(|e| PdfError::InvalidInput(format!("Arabic OCR recognition failed: {e}")))?
            .try_into()
            .map_err(|_| {
                PdfError::InvalidInput("Arabic OCR recognizer output is not f32".into())
            })?;
        let shape = out.shape().to_vec();
        let vals = out.to_vec();
        if shape.len() != 3
            || shape[1]
                .checked_mul(shape[2])
                .is_none_or(|n| n > vals.len())
        {
            return Err(PdfError::InvalidInput(
                "Arabic OCR recognizer output shape mismatch".into(),
            ));
        }
        let (seq, classes) = (shape[1], shape[2]);
        let (decoded, confidence) = ctc_decode_with_confidence(&vals, seq, classes);
        Ok((visual_to_logical(&decoded), confidence))
    }
}

/// Rotate an image by 180 degrees (orientation correction for upside-down lines).
#[cfg(any(feature = "ocr", test))]
fn rotate_180(image: &image::RgbImage) -> image::RgbImage {
    let (w, h) = (image.width(), image.height());
    let mut out = image::RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            out.put_pixel(w - 1 - x, h - 1 - y, *image.get_pixel(x, y));
        }
    }
    out
}

/// Horizontal extent `(min_x, max_x)` of a quad.
#[cfg(any(feature = "ocr", test))]
fn quad_x_range(quad: &[(f32, f32); 4]) -> (f32, f32) {
    quad.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
        (lo.min(p.0), hi.max(p.0))
    })
}

/// Order line quads in reading order: right column first (RTL), then top to
/// bottom. A vertical gutter no line crosses splits columns recursively;
/// full-width lines act as separators between column blocks.
#[cfg(any(feature = "ocr", test))]
fn order_line_quads(quads: Vec<[(f32, f32); 4]>, page_width: f32) -> Vec<[(f32, f32); 4]> {
    if quads.len() < 2 {
        return quads;
    }
    // Full-width lines (titles, rules) separate the page into horizontal bands.
    let wide: Vec<usize> = quads
        .iter()
        .enumerate()
        .filter(|(_, q)| {
            let (lo, hi) = quad_x_range(q);
            hi - lo > page_width * 0.7
        })
        .map(|(i, _)| i)
        .collect();
    if !wide.is_empty() && wide.len() < quads.len() {
        let mut sorted = quads.clone();
        sorted.sort_by(|a, b| center_y(a).total_cmp(&center_y(b)));
        let mut out = Vec::with_capacity(sorted.len());
        let mut band: Vec<[(f32, f32); 4]> = Vec::new();
        for quad in sorted {
            let (lo, hi) = quad_x_range(&quad);
            if hi - lo > page_width * 0.7 {
                out.extend(order_line_quads(std::mem::take(&mut band), page_width));
                out.push(quad);
            } else {
                band.push(quad);
            }
        }
        out.extend(order_line_quads(band, page_width));
        return out;
    }
    // Find the widest vertical gutter that no line crosses.
    let mut edges: Vec<f32> = quads
        .iter()
        .flat_map(|q| {
            let (lo, hi) = quad_x_range(q);
            [lo, hi]
        })
        .collect();
    edges.sort_by(|a, b| a.total_cmp(b));
    edges.dedup();
    let mut best: Option<(f32, f32)> = None; // (gutter width, split x)
    for pair in edges.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let mid = (a + b) / 2.0;
        let crossed = quads.iter().any(|q| {
            let (lo, hi) = quad_x_range(q);
            lo < mid && hi > mid
        });
        if !crossed && b - a > page_width * 0.02 {
            let left = quads.iter().filter(|q| quad_x_range(q).1 <= mid).count();
            if left > 0 && left < quads.len() && best.is_none_or(|(w, _)| b - a > w) {
                best = Some((b - a, mid));
            }
        }
    }
    if let Some((_, mid)) = best {
        let (right, left): (Vec<_>, Vec<_>) =
            quads.into_iter().partition(|q| quad_x_range(q).0 >= mid);
        if !right.is_empty() && !left.is_empty() {
            // Arabic-script pages read the right column first.
            let mut out = order_line_quads(right, page_width);
            out.extend(order_line_quads(left, page_width));
            return out;
        }
        let mut sorted: Vec<_> = right.into_iter().chain(left).collect();
        sorted.sort_by(|a, b| {
            center_y(a)
                .total_cmp(&center_y(b))
                .then(quad_x_range(b).1.total_cmp(&quad_x_range(a).1))
        });
        return sorted;
    }
    let mut sorted = quads;
    sorted.sort_by(|a, b| {
        center_y(a)
            .total_cmp(&center_y(b))
            .then(quad_x_range(b).1.total_cmp(&quad_x_range(a).1))
    });
    sorted
}

/// Vertical center of a quad used to sort lines from top to bottom.
#[cfg(any(feature = "ocr", test))]
fn center_y(quad: &[(f32, f32); 4]) -> f32 {
    quad.iter().map(|p| p.1).sum::<f32>() / 4.0
}

/// DB post-processing: connected components, minimum-area rectangle, and unclip expansion.
#[cfg(feature = "ocr")]
fn db_post_process(prob: &[f32], w: usize, h: usize) -> Vec<[(f32, f32); 4]> {
    let mut visited = vec![false; w * h];
    let mut quads = Vec::new();
    for start in 0..w * h {
        if visited[start] || prob[start] <= DET_THRESH {
            continue;
        }
        // Gather one connected component with flood fill.
        let mut stack = vec![start];
        visited[start] = true;
        let mut points: Vec<(f32, f32)> = Vec::new();
        let mut score_sum = 0.0f32;
        while let Some(idx) = stack.pop() {
            let (x, y) = (idx % w, idx / w);
            points.push((x as f32, y as f32));
            score_sum += prob[idx];
            for (nx, ny) in [
                (x.wrapping_sub(1), y),
                (x + 1, y),
                (x, y.wrapping_sub(1)),
                (x, y + 1),
            ] {
                if nx < w && ny < h {
                    let nidx = ny * w + nx;
                    if !visited[nidx] && prob[nidx] > DET_THRESH {
                        visited[nidx] = true;
                        stack.push(nidx);
                    }
                }
            }
        }
        if points.len() < 3 || score_sum / points.len() as f32 <= DET_BOX_THRESH {
            continue;
        }
        let Some(rect) = min_area_rect(&points) else {
            continue;
        };
        let (rw, rh) = rect_size(&rect);
        if rw.min(rh) < 3.0 {
            continue;
        }
        // Unclip expansion distance: area * ratio / perimeter on each side.
        let dist = (rw * rh * DET_UNCLIP_RATIO) / (2.0 * (rw + rh)).max(1e-6);
        let expanded = expand_rect(&rect, dist);
        let (ew, eh) = rect_size(&expanded);
        if ew.min(eh) < 5.0 {
            continue;
        }
        quads.push(order_quad(expanded));
        if quads.len() >= 1000 {
            break;
        }
    }
    quads
}

/// Convex hull of component points via Andrew's monotone chain.
#[cfg(feature = "ocr")]
fn convex_hull(points: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut pts: Vec<(f32, f32)> = points.to_vec();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    pts.dedup();
    if pts.len() <= 1 {
        return pts;
    }
    let cross = |o: (f32, f32), a: (f32, f32), b: (f32, f32)| {
        (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
    };
    let mut lower: Vec<(f32, f32)> = Vec::new();
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<(f32, f32)> = Vec::new();
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// Smallest rotated bounding rectangle by rotating onto each convex hull edge.
#[cfg(feature = "ocr")]
fn min_area_rect(points: &[(f32, f32)]) -> Option<[(f32, f32); 4]> {
    // Subsample dense components so large pages stay fast.
    let step = (points.len() / 4000).max(1);
    let sampled: Vec<(f32, f32)> = points.iter().step_by(step).copied().collect();
    let hull = convex_hull(&sampled);
    if hull.len() < 2 {
        return None;
    }
    let mut best: Option<(f32, [(f32, f32); 4])> = None;
    for i in 0..hull.len() {
        let a = hull[i];
        let b = hull[(i + 1) % hull.len()];
        let angle = (b.1 - a.1).atan2(b.0 - a.0);
        let (sin, cos) = angle.sin_cos();
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &p in &hull {
            let rx = p.0 * cos + p.1 * sin;
            let ry = -p.0 * sin + p.1 * cos;
            min_x = min_x.min(rx);
            min_y = min_y.min(ry);
            max_x = max_x.max(rx);
            max_y = max_y.max(ry);
        }
        let area = (max_x - min_x) * (max_y - min_y);
        if best.as_ref().is_none_or(|(ba, _)| area < *ba) {
            let corners = [
                (min_x, min_y),
                (max_x, min_y),
                (max_x, max_y),
                (min_x, max_y),
            ];
            let rect = corners.map(|(rx, ry)| (rx * cos - ry * sin, rx * sin + ry * cos));
            best = Some((area, rect));
        }
    }
    best.map(|(_, r)| r)
}

/// Side lengths `(width, height)` of a rotated rectangle.
#[cfg(feature = "ocr")]
fn rect_size(rect: &[(f32, f32); 4]) -> (f32, f32) {
    let d = |a: (f32, f32), b: (f32, f32)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    (d(rect[0], rect[1]), d(rect[1], rect[2]))
}

/// Expand a rotated rectangle outward by `dist` on every side around its center.
#[cfg(feature = "ocr")]
fn expand_rect(rect: &[(f32, f32); 4], dist: f32) -> [(f32, f32); 4] {
    let cx = rect.iter().map(|p| p.0).sum::<f32>() / 4.0;
    let cy = rect.iter().map(|p| p.1).sum::<f32>() / 4.0;
    let (rw, rh) = rect_size(rect);
    let (sx, sy) = (
        (rw + 2.0 * dist) / rw.max(1e-6),
        (rh + 2.0 * dist) / rh.max(1e-6),
    );
    // Local axes derived from the first two edges.
    let ux = (
        (rect[1].0 - rect[0].0) / rw.max(1e-6),
        (rect[1].1 - rect[0].1) / rw.max(1e-6),
    );
    let uy = (
        (rect[3].0 - rect[0].0) / rh.max(1e-6),
        (rect[3].1 - rect[0].1) / rh.max(1e-6),
    );
    rect.map(|p| {
        let dx = p.0 - cx;
        let dy = p.1 - cy;
        let lx = dx * ux.0 + dy * ux.1;
        let ly = dx * uy.0 + dy * uy.1;
        (
            cx + ux.0 * lx * sx + uy.0 * ly * sy,
            cy + ux.1 * lx * sx + uy.1 * ly * sy,
        )
    })
}

/// Order quad corners as `[top-left, top-right, bottom-right, bottom-left]`,
/// always returning four distinct corners even on 45-degree rotated squares.
#[cfg(any(feature = "ocr", test))]
fn order_quad(quad: [(f32, f32); 4]) -> [(f32, f32); 4] {
    let mut by_sum = quad;
    by_sum.sort_by(|a, b| (a.0 + a.1).total_cmp(&(b.0 + b.1)));
    let tl = by_sum[0];
    let br = by_sum[3];
    let (tr, bl) = if by_sum[1].0 - by_sum[1].1 >= by_sum[2].0 - by_sum[2].1 {
        (by_sum[1], by_sum[2])
    } else {
        (by_sum[2], by_sum[1])
    };
    [tl, tr, br, bl]
}

/// Crop a tilted quad into an upright image using bilinear interpolation.
#[cfg(any(feature = "ocr", test))]
fn quad_crop(image: &image::RgbImage, quad: &[(f32, f32); 4]) -> Option<image::RgbImage> {
    if image.width() == 0 || image.height() == 0 {
        return None;
    }
    if quad.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
        return None;
    }
    let d = |a: (f32, f32), b: (f32, f32)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    let max_side = image.width().max(image.height()).clamp(4, 8192);
    let w = (d(quad[0], quad[1]).max(d(quad[3], quad[2])).round() as u32).min(max_side);
    let h = (d(quad[0], quad[3]).max(d(quad[1], quad[2])).round() as u32).min(max_side);
    if w < 4 || h < 4 {
        return None;
    }
    let mut out = image::RgbImage::new(w, h);
    for y in 0..h {
        let v = y as f32 / (h - 1).max(1) as f32;
        for x in 0..w {
            let u = x as f32 / (w - 1).max(1) as f32;
            // Bilinear warp across the quad (accurate enough for small line tilt angles).
            let top = (
                quad[0].0 + (quad[1].0 - quad[0].0) * u,
                quad[0].1 + (quad[1].1 - quad[0].1) * u,
            );
            let bot = (
                quad[3].0 + (quad[2].0 - quad[3].0) * u,
                quad[3].1 + (quad[2].1 - quad[3].1) * u,
            );
            let px = top.0 + (bot.0 - top.0) * v;
            let py = top.1 + (bot.1 - top.1) * v;
            out.put_pixel(x, y, sample_bilinear(image, px, py));
        }
    }
    Some(out)
}

/// Sample a pixel with bilinear interpolation, clamping coordinates inside `image`.
#[cfg(any(feature = "ocr", test))]
fn sample_bilinear(image: &image::RgbImage, x: f32, y: f32) -> image::Rgb<u8> {
    if image.width() == 0 || image.height() == 0 {
        return image::Rgb([255, 255, 255]);
    }
    let max_x = (image.width() - 1) as f32;
    let max_y = (image.height() - 1) as f32;
    let x = x.clamp(0.0, max_x);
    let y = y.clamp(0.0, max_y);
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = (
        (x0 + 1).min(image.width() - 1),
        (y0 + 1).min(image.height() - 1),
    );
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let mut rgb = [0u8; 3];
    for (c, slot) in rgb.iter_mut().enumerate() {
        let v = image.get_pixel(x0, y0)[c] as f32 * (1.0 - fx) * (1.0 - fy)
            + image.get_pixel(x1, y0)[c] as f32 * fx * (1.0 - fy)
            + image.get_pixel(x0, y1)[c] as f32 * (1.0 - fx) * fy
            + image.get_pixel(x1, y1)[c] as f32 * fx * fy;
        *slot = v.round().clamp(0.0, 255.0) as u8;
    }
    image::Rgb(rgb)
}

/// Resize an RGB image with bilinear interpolation and no extra dependencies.
#[cfg(feature = "ocr")]
fn resize_bilinear(image: &image::RgbImage, nw: u32, nh: u32) -> image::RgbImage {
    if image.width() == nw && image.height() == nh {
        return image.clone();
    }
    let mut out = image::RgbImage::new(nw, nh);
    let sx = image.width() as f32 / nw as f32;
    let sy = image.height() as f32 / nh as f32;
    for y in 0..nh {
        for x in 0..nw {
            out.put_pixel(
                x,
                y,
                sample_bilinear(
                    image,
                    (x as f32 + 0.5) * sx - 0.5,
                    (y as f32 + 0.5) * sy - 0.5,
                ),
            );
        }
    }
    out
}

/// Compute an adaptive ink threshold from the 90th-percentile background luminance.
#[cfg(any(feature = "ocr", test))]
fn ink_threshold(crop: &image::RgbImage) -> u32 {
    if crop.width() == 0 || crop.height() == 0 {
        return 180;
    }
    let mut lums: Vec<u8> = crop
        .pixels()
        .map(|p| ((p[0] as u32 + p[1] as u32 + p[2] as u32) / 3) as u8)
        .collect();
    lums.sort_unstable();
    let idx = ((lums.len() - 1) * 9) / 10;
    let bg = lums[idx];
    ((bg as f32) * 0.78).round().clamp(80.0, 210.0) as u32
}

/// Split a line crop into word segments using vertical projection with adaptive thresholds.
#[cfg(any(feature = "ocr", test))]
fn word_segments(crop: &image::RgbImage) -> Vec<(u32, u32)> {
    let (w, h) = (crop.width(), crop.height());
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let thresh = ink_threshold(crop);
    let min_gap = ((h as f32 * 0.22).round() as u32).clamp(4, 24);
    let mut col_ink = vec![false; w as usize];
    for x in 0..w {
        col_ink[x as usize] = (0..h).any(|y| {
            let p = crop.get_pixel(x, y);
            (p[0] as u32 + p[1] as u32 + p[2] as u32) / 3 < thresh
        });
    }
    let mut segs: Vec<(u32, u32)> = Vec::new();
    let mut start: Option<u32> = None;
    let mut gap = 0u32;
    for (x, &ink) in col_ink.iter().enumerate() {
        let x = x as u32;
        if ink {
            if start.is_none() {
                start = Some(x);
            }
            gap = 0;
        } else if let Some(s) = start {
            gap += 1;
            if gap >= min_gap {
                segs.push((s, x - gap + 1));
                start = None;
                gap = 0;
            }
        }
    }
    if let Some(s) = start {
        segs.push((s, w - gap));
    }
    // Merge small fragments (dots and diacritics) into neighboring segments.
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for s in segs {
        if let Some(last) = merged.last_mut()
            && s.1 - s.0 < 6
            && s.0.saturating_sub(last.1) < 30
        {
            last.1 = s.1;
        } else {
            merged.push(s);
        }
    }
    merged
}

/// Crop a horizontal column slice `[x0, x1)` for a single word segment.
#[cfg(any(feature = "ocr", test))]
fn crop_columns(crop: &image::RgbImage, x0: u32, x1: u32) -> image::RgbImage {
    let x0 = x0.min(crop.width());
    let x1 = x1.min(crop.width());
    if x1 <= x0 || crop.height() == 0 {
        return image::RgbImage::new(0, 0);
    }
    let mut out = image::RgbImage::new(x1 - x0, crop.height());
    for y in 0..crop.height() {
        for x in x0..x1 {
            out.put_pixel(x - x0, y, *crop.get_pixel(x, y));
        }
    }
    out
}

/// Trim empty vertical rows around ink since the recognizer is sensitive to tight crops.
#[cfg(feature = "ocr")]
fn trim_vertical_whitespace(crop: &image::RgbImage) -> image::RgbImage {
    if crop.width() == 0 || crop.height() == 0 {
        return crop.clone();
    }
    let thresh = ink_threshold(crop);
    let rows: Vec<u32> = (0..crop.height())
        .filter(|&y| {
            (0..crop.width()).any(|x| {
                let p = crop.get_pixel(x, y);
                (p[0] as u32 + p[1] as u32 + p[2] as u32) / 3 < thresh
            })
        })
        .collect();
    let (Some(&first), Some(&last)) = (rows.first(), rows.last()) else {
        return crop.clone();
    };
    let y0 = first.saturating_sub(2);
    let y1 = (last + 3).min(crop.height());
    let mut out = image::RgbImage::new(crop.width(), (y1 - y0).max(1));
    for y in y0..y1 {
        for x in 0..crop.width() {
            out.put_pixel(x, y - y0, *crop.get_pixel(x, y));
        }
    }
    out
}

/// Greedy CTC decoder with mean per-character confidence of the kept classes.
#[cfg(any(feature = "ocr", test))]
fn ctc_decode_with_confidence(vals: &[f32], seq: usize, classes: usize) -> (String, Option<f32>) {
    if classes == 0 || seq.checked_mul(classes).is_none_or(|n| n > vals.len()) {
        return (String::new(), None);
    }
    let mut out = String::new();
    let mut prev: Option<usize> = None;
    let (mut conf_sum, mut conf_n) = (0.0f32, 0u32);
    for t in 0..seq {
        let row = &vals[t * classes..(t + 1) * classes];
        let (best, &best_val) = row
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap_or((0, &0.0));
        if Some(best) != prev && best != 0 {
            if best <= ARABIC_DICT.len() {
                out.push_str(ARABIC_DICT[best - 1]);
            } else {
                out.push(' ');
            }
            conf_sum += best_val.clamp(0.0, 1.0);
            conf_n += 1;
        }
        prev = Some(best);
    }
    let confidence = if conf_n > 0 {
        Some(conf_sum / conf_n as f32)
    } else {
        None
    };
    (out, confidence)
}

/// Greedy CTC decoder: drop blanks and collapse consecutive duplicate classes.
#[cfg(test)]
fn ctc_decode(vals: &[f32], seq: usize, classes: usize) -> String {
    ctc_decode_with_confidence(vals, seq, classes).0
}

fn is_ltr_core_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || ('\u{0660}'..='\u{0669}').contains(&c)
        || ('\u{06F0}'..='\u{06F9}').contains(&c)
}

fn is_ltr_edge_punct(c: char) -> bool {
    matches!(c, '.' | ',' | ':' | '/' | '_' | '٫' | '٬' | '-')
}

/// True for characters that belong inside a left-to-right run (digits, Latin, separators).
fn is_ltr_run_char(c: char) -> bool {
    is_ltr_core_char(c) || matches!(c, '@' | '.' | ',' | '_' | '%' | '+' | '-' | '/' | ':' | '٫' | '٬')
}

/// Reverse visual CTC output into logical order while restoring LTR runs (numbers, Latin, dates).
pub fn visual_to_logical(s: &str) -> String {
    let rev: Vec<char> = s.chars().rev().collect();
    let mut out: Vec<char> = Vec::with_capacity(rev.len());
    let mut i = 0;
    while i < rev.len() {
        if is_ltr_run_char(rev[i]) {
            let start = i;
            while i < rev.len() && is_ltr_run_char(rev[i]) {
                i += 1;
            }
            let slice = &rev[start..i];
            if !slice.iter().any(|&c| is_ltr_core_char(c)) {
                out.extend(slice.iter().copied());
            } else {
                let mut lead = 0;
                while lead < slice.len() && is_ltr_edge_punct(slice[lead]) {
                    lead += 1;
                }
                let mut trail = slice.len();
                while trail > lead && is_ltr_edge_punct(slice[trail - 1]) {
                    trail -= 1;
                }
                out.extend(slice[..lead].iter().copied());
                out.extend(slice[lead..trail].iter().rev().copied());
                out.extend(slice[trail..].iter().copied());
            }
        } else {
            out.push(rev[i]);
            i += 1;
        }
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionary_has_747_entries() {
        assert_eq!(ARABIC_DICT.len(), 747);
    }

    #[test]
    fn visual_to_logical_reverses_arabic_and_keeps_digits() {
        // Visual input: reversed Arabic word followed by LTR formatted amount.
        assert_eq!(visual_to_logical("باتك"), "كتاب");
        assert_eq!(visual_to_logical("1,500,000 غلبملا"), "المبلغ 1,500,000");
        assert_eq!(visual_to_logical("2026/01/15 خيراتلا"), "التاريخ 2026/01/15");
        assert_eq!(
            visual_to_logical("ahmdze@gmail.com ديربلا"),
            "البريد ahmdze@gmail.com"
        );
        // Arabic-Indic digits are written left-to-right and must not be reversed.
        assert_eq!(visual_to_logical("١٢٣٤ مقرلا"), "الرقم ١٢٣٤");
    }

    #[test]
    fn visual_to_logical_preserves_arabic_comma_and_edge_punctuation() {
        // Arabic comma U+060C must stay outside LTR runs so adjacent text does not flip.
        assert_eq!(visual_to_logical("100، مقرلا"), "الرقم ،100");
        assert_eq!(visual_to_logical("2026 ،مقرلا"), "الرقم، 2026");
        // Trailing/leading edge punctuation around LTR core stays in logical order.
        assert_eq!(visual_to_logical(".2026 مقرلا"), "الرقم 2026.");
        assert_eq!(visual_to_logical("2026- مقرلا"), "الرقم -2026");
        assert_eq!(visual_to_logical(".: مقرلا"), "الرقم :.");
    }

    #[test]
    fn order_quad_returns_four_distinct_corners_on_diamond() {
        // 45-degree rotated square where independent x+y / x-y loops could duplicate corners.
        let diamond = [(5.0, 0.0), (10.0, 5.0), (5.0, 10.0), (0.0, 5.0)];
        let ordered = order_quad(diamond);
        for i in 0..4 {
            for j in (i + 1)..4 {
                assert_ne!(ordered[i], ordered[j], "duplicate corner in {ordered:?}");
            }
        }
        assert_eq!(ordered[0], (5.0, 0.0));
        assert_eq!(ordered[2], (5.0, 10.0));
        assert_eq!(ordered[1], (10.0, 5.0));
        assert_eq!(ordered[3], (0.0, 5.0));
    }

    #[test]
    fn ppocr_lang_routing_covers_arabic_script_only() {
        for lang in [
            "ara", "ar", "ar-EG", "fas", "fa", "urd", "ur", "ckb", "ara+eng",
        ] {
            assert!(ppocr_supports_lang(lang), "{lang}");
        }
        for lang in ["eng", "auto", "", "fra", "rus", "kmr"] {
            assert!(!ppocr_supports_lang(lang), "{lang}");
        }
    }

    #[test]
    fn word_segments_split_on_wide_gaps() {
        let mut img = image::RgbImage::from_pixel(60, 10, image::Rgb([255, 255, 255]));
        for x in 2..12 {
            for y in 2..8 {
                img.put_pixel(x, y, image::Rgb([0, 0, 0]));
            }
        }
        for x in 40..55 {
            for y in 2..8 {
                img.put_pixel(x, y, image::Rgb([0, 0, 0]));
            }
        }
        assert_eq!(word_segments(&img), vec![(2, 12), (40, 55)]);
    }

    #[test]
    fn word_segments_splits_on_shaded_background() {
        // Light-gray scan background (~160) with dark ink (~40) should still split cleanly.
        let mut img = image::RgbImage::from_pixel(60, 16, image::Rgb([160, 160, 160]));
        for x in 4..14 {
            for y in 3..13 {
                img.put_pixel(x, y, image::Rgb([40, 40, 40]));
            }
        }
        for x in 36..52 {
            for y in 3..13 {
                img.put_pixel(x, y, image::Rgb([40, 40, 40]));
            }
        }
        assert_eq!(word_segments(&img), vec![(4, 14), (36, 52)]);
    }

    #[test]
    fn ctc_decode_drops_blank_and_repeats() {
        // Classes: blank, then two dictionary chars with a repeat and separating blank.
        let classes = 749;
        let mut vals = vec![0.0f32; 4 * classes];
        vals[1] = 1.0; // first dictionary character
        vals[classes + 1] = 1.0; // duplicate dropped
        vals[2 * classes] = 1.0; // blank
        vals[3 * classes + 1] = 1.0; // same character kept after blank
        let decoded = ctc_decode(&vals, 4, classes);
        assert_eq!(decoded.chars().count(), 2);
    }

    #[test]
    fn ctc_decode_handles_truncated_or_zero_shape() {
        assert_eq!(ctc_decode(&[1.0, 0.0], 2, 0), "");
        assert_eq!(ctc_decode(&[1.0, 0.0], 2, 4), "");
        assert_eq!(ctc_decode(&[], 0, 10), "");
    }

    #[test]
    fn quad_crop_and_sample_bilinear_guard_empty_image() {
        let empty = image::RgbImage::new(0, 0);
        let quad = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        assert!(quad_crop(&empty, &quad).is_none());
        assert_eq!(sample_bilinear(&empty, 0.0, 0.0), image::Rgb([255, 255, 255]));
        assert_eq!(word_segments(&empty), Vec::<(u32, u32)>::new());
        let valid = image::RgbImage::from_pixel(20, 20, image::Rgb([255, 255, 255]));
        let nan_quad = [(f32::NAN, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        assert!(quad_crop(&valid, &nan_quad).is_none());
        assert_eq!(crop_columns(&valid, 15, 10).width(), 0);
    }

    #[test]
    fn reading_order_right_column_first_and_title_band() {
        let quad = |x0: f32, y0: f32, x1: f32, y1: f32| [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
        // Two columns interleaved by y: right column must come first (RTL).
        let lines = vec![
            quad(60.0, 100.0, 460.0, 140.0),  // left 1
            quad(540.0, 110.0, 940.0, 150.0), // right 1
            quad(60.0, 200.0, 460.0, 240.0),  // left 2
            quad(540.0, 210.0, 940.0, 250.0), // right 2
        ];
        let ordered = order_line_quads(lines, 1000.0);
        let xs: Vec<f32> = ordered.iter().map(|q| q[0].0).collect();
        assert_eq!(xs, vec![540.0, 540.0, 60.0, 60.0]);
        // A full-width title stays first, columns below it still right-first.
        let lines = vec![
            quad(60.0, 300.0, 460.0, 340.0),
            quad(540.0, 310.0, 940.0, 350.0),
            quad(100.0, 50.0, 900.0, 100.0),
        ];
        let ordered = order_line_quads(lines, 1000.0);
        assert_eq!(ordered[0][0].1, 50.0);
        assert_eq!(ordered[1][0].0, 540.0);
        assert_eq!(ordered[2][0].0, 60.0);
        // Single column stays top to bottom.
        let lines = vec![
            quad(100.0, 300.0, 900.0, 340.0),
            quad(100.0, 100.0, 900.0, 140.0),
        ];
        let ordered = order_line_quads(lines, 1000.0);
        assert_eq!(ordered[0][0].1, 100.0);
    }

    #[test]
    fn ctc_confidence_is_mean_of_kept_classes() {
        let classes = 749;
        let mut vals = vec![0.0f32; 3 * classes];
        vals[1] = 0.8;
        vals[classes + 2] = 0.6;
        vals[2 * classes] = 0.99; // blank, not counted
        let (text, conf) = ctc_decode_with_confidence(&vals, 3, classes);
        assert_eq!(text.chars().count(), 2);
        assert!((conf.unwrap() - 0.7).abs() < 1e-6);
        assert_eq!(ctc_decode_with_confidence(&[], 0, 10).1, None);
    }

    #[test]
    fn rotate_180_flips_both_axes() {
        let mut img = image::RgbImage::from_pixel(2, 2, image::Rgb([255, 255, 255]));
        img.put_pixel(0, 0, image::Rgb([0, 0, 0]));
        let rotated = rotate_180(&img);
        assert_eq!(*rotated.get_pixel(1, 1), image::Rgb([0, 0, 0]));
        assert_eq!(*rotated.get_pixel(0, 0), image::Rgb([255, 255, 255]));
    }

    /// Smoke test on a generated page when the local Arabic PP-OCR pack is provided.
    #[cfg(feature = "ocr")]
    #[test]
    fn generated_page_recognition_when_pack_available() {
        let Some(dir) = std::env::var_os("PAPERBAT_PPOCR_MODELS").map(PathBuf::from) else {
            eprintln!("skipping: PAPERBAT_PPOCR_MODELS not set");
            return;
        };
        if !has_ppocr_arabic_pack(&dir) {
            eprintln!("skipping: Arabic PP-OCR pack not in {}", dir.display());
            return;
        }
        let Some(img_path) = std::env::var_os("PAPERBAT_PPOCR_TEST_IMAGE") else {
            eprintln!("skipping: PAPERBAT_PPOCR_TEST_IMAGE not set");
            return;
        };
        let img = image::open(&img_path).expect("open test image").to_rgb8();
        let engine = PpOcrEngine::load(&dir)
            .expect("load pack")
            .with_orientation_detection(
                &dir,
                std::env::var_os("PAPERBAT_PPOCR_ORIENTATION").is_some(),
            )
            .expect("orientation pack");
        let (text, words) = engine.recognize_rgb(&img).expect("recognize page");
        println!(
            "PPOCR_TEXT_BEGIN\n{text}\nPPOCR_TEXT_END words={}",
            words.len()
        );
        assert!(!text.trim().is_empty());
        assert!(!words.is_empty());
    }

    fn pack_test_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("paperbat-ppocr-pack-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create pack test dir");
        dir
    }

    // Synthetic pack: real file names, known contents, hashes, and sizes.
    const TEST_PACK_SHA256: &[(&str, &str)] = &[
        (
            PPOCR_DET_MODEL_FILE,
            "99c09b3f09a17b1f626545eb1b8f732bd3bf621a603b6a948fb271dba7784585",
        ),
        (
            PPOCR_ARABIC_REC_MODEL_FILE,
            "3958092ac074021bc1fb33aa9a01ca1e182d1712b0ffd5212f069402105623ef",
        ),
        (
            PPOCR_ORI_MODEL_FILE,
            "0425d1a87f5207a13daf1d3f86e03188753352f08b1c3ffcff265145ef1f1705",
        ),
    ];
    const TEST_PACK_SIZES: &[(&str, u64)] = &[
        (PPOCR_DET_MODEL_FILE, 9),
        (PPOCR_ARABIC_REC_MODEL_FILE, 9),
        (PPOCR_ORI_MODEL_FILE, 9),
    ];

    fn write_test_pack(dir: &Path, files: &[(&str, &[u8])]) {
        for (name, bytes) in files {
            std::fs::write(dir.join(name), bytes).expect("write pack file");
        }
    }

    #[test]
    fn pack_sizes_sum_to_total() {
        let sum: u64 = PPOCR_PACK_SIZES.iter().map(|(_, s)| *s).sum();
        assert_eq!(sum, PPOCR_PACK_TOTAL_BYTES);
        assert_eq!(PPOCR_PACK_SIZES.len(), PPOCR_PACK_SHA256.len());
        for ((sha_name, _), (size_name, _)) in PPOCR_PACK_SHA256.iter().zip(PPOCR_PACK_SIZES) {
            assert_eq!(sha_name, size_name);
        }
    }

    #[test]
    fn verify_ppocr_file_accepts_matching_hash_and_rejects_corrupt() {
        let dir = pack_test_dir("verify");
        let path = dir.join("model.onnx");
        std::fs::write(&path, b"abc").expect("write model");
        // SHA-256("abc"), the well-known test vector.
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify_ppocr_file(&path, expected));
        assert!(verify_ppocr_file(&path, &expected.to_ascii_uppercase()));
        std::fs::write(&path, b"abd").expect("corrupt model");
        assert!(!verify_ppocr_file(&path, expected));
        assert!(!verify_ppocr_file(&dir.join("missing.onnx"), expected));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_status_missing_partial_and_unverified() {
        let dir = pack_test_dir("partial");
        let empty = ppocr_pack_status_in(&dir, TEST_PACK_SHA256, TEST_PACK_SIZES);
        assert!(!empty.installed && !empty.orientation_installed && !empty.verified);
        assert_eq!(empty.total_bytes, 27);
        assert!(empty.files.iter().all(|f| !f.present && f.size == 0));

        // Detection only: present but the pack is not installed yet.
        write_test_pack(&dir, &[(PPOCR_DET_MODEL_FILE, b"det-model")]);
        let partial = ppocr_pack_status_in(&dir, TEST_PACK_SHA256, TEST_PACK_SIZES);
        assert!(!partial.installed && !partial.verified);
        assert!(partial.files[0].present && partial.files[0].verified);
        assert!(!partial.files[1].present);

        // Required pair present with wrong bytes: installed, never verified.
        write_test_pack(
            &dir,
            &[
                (PPOCR_DET_MODEL_FILE, b"det-modeX"),
                (PPOCR_ARABIC_REC_MODEL_FILE, b"rec-model"),
            ],
        );
        let unverified = ppocr_pack_status_in(&dir, TEST_PACK_SHA256, TEST_PACK_SIZES);
        assert!(unverified.installed && !unverified.orientation_installed);
        assert!(!unverified.verified);
        assert!(unverified.files[0].present && !unverified.files[0].verified);
        assert!(unverified.files[1].verified);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_status_full_pack_is_verified() {
        let dir = pack_test_dir("full");
        write_test_pack(
            &dir,
            &[
                (PPOCR_DET_MODEL_FILE, b"det-model"),
                (PPOCR_ARABIC_REC_MODEL_FILE, b"rec-model"),
                (PPOCR_ORI_MODEL_FILE, b"ori-model"),
            ],
        );
        let status = ppocr_pack_status_in(&dir, TEST_PACK_SHA256, TEST_PACK_SIZES);
        assert!(status.installed && status.orientation_installed && status.verified);
        assert!(
            status
                .files
                .iter()
                .all(|f| f.present && f.verified && f.size == 9)
        );
        assert_eq!(
            status.models_dir.as_deref(),
            Some(dir.to_string_lossy().as_ref())
        );
        // One corrupted byte in the orientation model breaks verification only.
        write_test_pack(&dir, &[(PPOCR_ORI_MODEL_FILE, b"ori-modeX")]);
        let status = ppocr_pack_status_in(&dir, TEST_PACK_SHA256, TEST_PACK_SIZES);
        assert!(status.installed && status.orientation_installed && !status.verified);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_models_dir_paths_per_platform() {
        // Built with joins so the assertion holds on any test host OS.
        assert_eq!(
            user_models_dir_for("windows", Some(PathBuf::from("LocalAppData")), None, None),
            Some(
                PathBuf::from("LocalAppData")
                    .join("Paperbat")
                    .join("ocr-models")
            )
        );
        assert_eq!(user_models_dir_for("windows", None, None, None), None);
        assert_eq!(
            user_models_dir_for("macos", None, Some(PathBuf::from("/Users/a")), None),
            Some(
                PathBuf::from("/Users/a")
                    .join("Library")
                    .join("Application Support")
                    .join("Paperbat")
                    .join("ocr-models")
            )
        );
        assert_eq!(
            user_models_dir_for(
                "linux",
                None,
                Some(PathBuf::from("/home/a")),
                Some(PathBuf::from("/data"))
            ),
            Some(PathBuf::from("/data").join("paperbat").join("ocr-models"))
        );
        // Relative XDG_DATA_HOME is ignored per the XDG spec.
        assert_eq!(
            user_models_dir_for(
                "linux",
                None,
                Some(PathBuf::from("/home/a")),
                Some(PathBuf::from("relative"))
            ),
            Some(
                PathBuf::from("/home/a")
                    .join(".local")
                    .join("share")
                    .join("paperbat")
                    .join("ocr-models")
            )
        );
        assert_eq!(user_models_dir_for("linux", None, None, None), None);
    }
}
