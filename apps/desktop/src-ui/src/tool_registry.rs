use crate::icons::*;
use crate::tauri_api;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy)]
pub struct ToolDef {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub color: &'static str,
    pub keywords: &'static [&'static str],
    pub icon: &'static str,
}

#[derive(Clone, Copy)]
pub struct ToolCategory {
    pub id: &'static str,
    pub title: &'static str,
    pub tools: &'static [ToolDef],
}

pub const PINNED_TOOLS_KEY: &str = "paperbat.home.pinned_tools.v1";
pub const HOME_PREFS_KEY: &str = "paperbat.home.prefs.v1";

pub const DEFAULT_PINNED_TOOLS: &[&str] = &[
    "combine",
    "compress",
    "export_docx",
    "sign",
    "organize",
    "protect",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomePrefs {
    #[serde(default = "default_true")]
    pub show_hero: bool,
    #[serde(default = "default_true")]
    pub show_tools: bool,
    #[serde(default = "default_true")]
    pub show_templates: bool,
    #[serde(default = "default_true")]
    pub show_for_you: bool,
    #[serde(default = "default_recent_view")]
    pub recent_view: String,
    #[serde(default = "default_true")]
    pub restore_session: bool,
    #[serde(default = "default_zoom_mode")]
    pub default_zoom_mode: String,
    #[serde(default = "default_print_dpi")]
    pub default_print_dpi: u32,
    #[serde(default)]
    pub default_print_margin_mm: u32,
    /// Show the floating quick-action pill at the bottom of the document view.
    #[serde(default = "default_true")]
    pub show_bottom_bar: bool,
    #[serde(default = "default_true")]
    pub remember_last_page: bool,
    #[serde(default = "default_max_recent_files")]
    pub max_recent_files: usize,
    #[serde(default = "default_zoom_step_pct")]
    pub zoom_step_pct: u32,
    #[serde(default)]
    pub annotation_author: String,
    #[serde(default = "default_measure_unit")]
    pub measure_unit: String,
    #[serde(default = "default_measure_precision")]
    pub measure_precision: u32,
    #[serde(default = "default_measure_color")]
    pub measure_color: String,
    #[serde(default = "default_measure_scale_ratio")]
    pub measure_scale_ratio: String,
    #[serde(default = "default_print_duplex")]
    pub default_print_duplex: String,
    #[serde(default)]
    pub default_print_grayscale: bool,
    #[serde(default = "default_compress_preset")]
    pub default_compress_preset: String,
    #[serde(default = "default_export_format")]
    pub default_export_format: String,
    #[serde(default = "default_watermark_text")]
    pub default_watermark_text: String,
    #[serde(default = "default_bates_prefix")]
    pub default_bates_prefix: String,
    #[serde(default = "default_auto_str")]
    pub default_ocr_engine: String,
    #[serde(default = "default_auto_str")]
    pub default_ocr_lang: String,
    #[serde(default = "default_ocr_dpi")]
    pub default_ocr_dpi: u32,
    #[serde(default)]
    pub default_ocr_force: bool,
    #[serde(default = "default_citation_style")]
    pub default_citation_style: String,
    #[serde(default = "default_true")]
    pub show_update_notes_preview: bool,
}

fn default_true() -> bool {
    true
}

fn default_recent_view() -> String {
    "list".to_string()
}

fn default_zoom_mode() -> String {
    "fit_width".to_string()
}

fn default_print_dpi() -> u32 {
    200
}

fn default_max_recent_files() -> usize {
    30
}

fn default_zoom_step_pct() -> u32 {
    10
}

fn default_measure_unit() -> String {
    "mm".to_string()
}

fn default_measure_precision() -> u32 {
    2
}

fn default_measure_color() -> String {
    "#ef4444".to_string()
}

fn default_measure_scale_ratio() -> String {
    "1:1".to_string()
}

fn default_print_duplex() -> String {
    "simplex".to_string()
}

fn default_compress_preset() -> String {
    "balanced".to_string()
}

fn default_export_format() -> String {
    "docx".to_string()
}

fn default_watermark_text() -> String {
    "CONFIDENTIAL".to_string()
}

fn default_bates_prefix() -> String {
    "DOC-".to_string()
}

fn default_auto_str() -> String {
    "auto".to_string()
}

fn default_ocr_dpi() -> u32 {
    220
}

fn default_citation_style() -> String {
    "bibtex".to_string()
}

fn is_valid_hex_color(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(u8::is_ascii_hexdigit)
}

impl Default for HomePrefs {
    fn default() -> Self {
        Self {
            show_hero: true,
            show_tools: true,
            show_templates: true,
            show_for_you: true,
            recent_view: default_recent_view(),
            restore_session: true,
            default_zoom_mode: default_zoom_mode(),
            default_print_dpi: default_print_dpi(),
            default_print_margin_mm: 0,
            show_bottom_bar: true,
            remember_last_page: true,
            max_recent_files: default_max_recent_files(),
            zoom_step_pct: default_zoom_step_pct(),
            annotation_author: String::new(),
            measure_unit: default_measure_unit(),
            measure_precision: default_measure_precision(),
            measure_color: default_measure_color(),
            measure_scale_ratio: default_measure_scale_ratio(),
            default_print_duplex: default_print_duplex(),
            default_print_grayscale: false,
            default_compress_preset: default_compress_preset(),
            default_export_format: default_export_format(),
            default_watermark_text: default_watermark_text(),
            default_bates_prefix: default_bates_prefix(),
            default_ocr_engine: default_auto_str(),
            default_ocr_lang: default_auto_str(),
            default_ocr_dpi: default_ocr_dpi(),
            default_ocr_force: false,
            default_citation_style: default_citation_style(),
            show_update_notes_preview: true,
        }
    }
}

pub fn load_home_prefs() -> HomePrefs {
    tauri_api::storage_get(HOME_PREFS_KEY)
        .and_then(|raw| serde_json::from_str::<HomePrefs>(&raw).ok())
        .map(|mut p| {
            if p.recent_view != "grid" {
                p.recent_view = "list".to_string();
            }
            if !matches!(
                p.default_zoom_mode.as_str(),
                "fit_width" | "fit_page" | "actual"
            ) {
                p.default_zoom_mode = "fit_width".to_string();
            }
            if !matches!(p.default_print_dpi, 200 | 300 | 400 | 600) {
                p.default_print_dpi = 200;
            }
            if !matches!(p.default_print_margin_mm, 0 | 6 | 12) {
                p.default_print_margin_mm = 0;
            }
            if !matches!(p.max_recent_files, 10 | 20 | 30 | 50) {
                p.max_recent_files = default_max_recent_files();
            }
            if !matches!(p.zoom_step_pct, 5 | 10 | 15 | 25) {
                p.zoom_step_pct = default_zoom_step_pct();
            }
            if !matches!(
                p.measure_unit.as_str(),
                "mm" | "cm" | "m" | "in" | "ft" | "pt"
            ) {
                p.measure_unit = default_measure_unit();
            }
            p.measure_precision = p.measure_precision.min(4);
            if !is_valid_hex_color(&p.measure_color) {
                p.measure_color = default_measure_color();
            }
            if !matches!(
                p.measure_scale_ratio.as_str(),
                "1:1" | "1:10" | "1:25" | "1:50" | "1:100" | "1:200"
            ) {
                p.measure_scale_ratio = default_measure_scale_ratio();
            }
            if !matches!(
                p.default_print_duplex.as_str(),
                "simplex" | "long_edge" | "short_edge"
            ) {
                p.default_print_duplex = default_print_duplex();
            }
            if !matches!(
                p.default_compress_preset.as_str(),
                "light" | "balanced" | "extreme"
            ) {
                p.default_compress_preset = default_compress_preset();
            }
            if !matches!(p.default_export_format.as_str(), "docx" | "md" | "html") {
                p.default_export_format = default_export_format();
            }
            if !matches!(
                p.default_ocr_engine.as_str(),
                "auto" | "ocrs" | "ppocr" | "tesseract" | "windows"
            ) {
                p.default_ocr_engine = default_auto_str();
            }
            if p.default_ocr_lang.trim().is_empty() {
                p.default_ocr_lang = default_auto_str();
            }
            if !matches!(p.default_ocr_dpi, 150 | 200 | 220 | 300) {
                p.default_ocr_dpi = default_ocr_dpi();
            }
            if !matches!(
                p.default_citation_style.as_str(),
                "bibtex" | "apa" | "ieee" | "markdown"
            ) {
                p.default_citation_style = default_citation_style();
            }
            p
        })
        .unwrap_or_default()
}

pub fn save_home_prefs(prefs: &HomePrefs) {
    if let Ok(json) = serde_json::to_string(prefs) {
        tauri_api::storage_set(HOME_PREFS_KEY, &json);
    }
}

pub fn default_pinned_vec() -> Vec<String> {
    DEFAULT_PINNED_TOOLS
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

pub fn load_pinned_tools() -> Vec<String> {
    let Some(raw) = tauri_api::storage_get(PINNED_TOOLS_KEY) else {
        return default_pinned_vec();
    };
    let Ok(parsed) = serde_json::from_str::<Vec<String>>(&raw) else {
        return default_pinned_vec();
    };
    let mut clean = Vec::new();
    for id in parsed {
        if find_tool(&id).is_some() && !clean.iter().any(|existing| existing == &id) {
            clean.push(id);
        }
    }
    clean
}

pub fn save_pinned_tools(ids: &[String]) {
    if let Ok(json) = serde_json::to_string(ids) {
        tauri_api::storage_set(PINNED_TOOLS_KEY, &json);
    }
}

pub fn is_default_pinned(ids: &[String]) -> bool {
    ids.len() == DEFAULT_PINNED_TOOLS.len()
        && ids
            .iter()
            .zip(DEFAULT_PINNED_TOOLS.iter())
            .all(|(a, b)| a == b)
}

pub fn find_tool(id: &str) -> Option<ToolDef> {
    all_tools_flat().find(|t| t.id == id)
}

/// Total number of tools in the registry, so counts shown in the UI cannot drift.
pub fn tool_count() -> usize {
    all_tools_flat().count()
}

pub fn all_tools_flat() -> impl Iterator<Item = ToolDef> {
    ALL_TOOLS_CATEGORIES
        .iter()
        .flat_map(|cat| cat.tools.iter().copied())
}

pub const ALL_TOOLS_CATEGORIES: &[ToolCategory] = &[
    ToolCategory {
        id: "create",
        title: "Create",
        tools: &[
            ToolDef {
                id: "word_to_pdf",
                label: "Word to PDF (.docx)",
                description: "Convert a Word document into a PDF with headings, lists, tables, and images.",
                color: "#2563eb",
                keywords: &["word", "docx", "convert", "create", "document"],
                icon: IC_FILE,
            },
            ToolDef {
                id: "images_to_pdf",
                label: "Images to PDF",
                description: "Bundle multiple PNG or JPEG photos into a single clean PDF.",
                color: "#8b5cf6",
                keywords: &["create", "images", "photos", "scan", "convert"],
                icon: IC_UPLOAD,
            },
            ToolDef {
                id: "scan_to_pdf",
                label: "Create PDF from Scan",
                description: "Acquire pages from a local Windows WIA or Linux SANE scanner directly into a new PDF.",
                color: "#06b6d4",
                keywords: &[
                    "scan", "scanner", "wia", "sane", "capture", "create", "paper",
                ],
                icon: IC_SCANNER,
            },
            ToolDef {
                id: "create_template",
                label: "Create from Template",
                description: "Generate Invoice, Resume, Meeting Notes, Event Flyer, Cover Letter, Proposal, Mutual NDA, or Certificate PDFs.",
                color: "#ec4899",
                keywords: &[
                    "template",
                    "invoice",
                    "resume",
                    "flyer",
                    "meeting",
                    "proposal",
                    "cover letter",
                    "nda",
                    "contract",
                    "certificate",
                ],
                icon: IC_GRID,
            },
            ToolDef {
                id: "ocr",
                label: "Recognize Text (Offline OCR)",
                description: "Turn scanned PDFs into searchable, selectable documents using Tesseract or native Windows OCR.",
                color: "#0ea5e9",
                keywords: &[
                    "ocr",
                    "scan",
                    "recognize",
                    "searchable",
                    "tesseract",
                    "text",
                    "offline",
                ],
                icon: IC_SEARCH,
            },
        ],
    },
    ToolCategory {
        id: "export",
        title: "Export",
        tools: &[
            ToolDef {
                id: "export_docx",
                label: "Export to Word (.docx)",
                description: "Convert PDF content into an editable Microsoft Word document.",
                color: "#2563eb",
                keywords: &["word", "docx", "convert", "export", "document"],
                icon: IC_FILE,
            },
            ToolDef {
                id: "export_md",
                label: "Export to Markdown (.md)",
                description: "Extract structured Markdown text ready for docs and notes.",
                color: "#10b981",
                keywords: &["markdown", "md", "notes", "obsidian", "export"],
                icon: IC_EXPORT,
            },
            ToolDef {
                id: "export_html",
                label: "Export to HTML",
                description: "Export clean web-ready HTML with preserved document structure.",
                color: "#f97316",
                keywords: &["html", "web", "browser", "export"],
                icon: IC_GLOBE,
            },
            ToolDef {
                id: "text",
                label: "Extract All Text",
                description: "Pull clean plain text from every page for copying or analysis.",
                color: "#60a5fa",
                keywords: &["extract", "text", "plain", "copy", "ocr"],
                icon: IC_LIST,
            },
            ToolDef {
                id: "export_images",
                label: "Export to PNG / JPEG",
                description: "Render every PDF page as crisp high-DPI PNG or JPEG images.",
                color: "#f43f5e",
                keywords: &["png", "jpeg", "jpg", "image", "render", "raster"],
                icon: IC_IMAGE,
            },
        ],
    },
    ToolCategory {
        id: "edit",
        title: "Edit & Annotate",
        tools: &[
            ToolDef {
                id: "edit",
                label: "Edit PDF",
                description: "Edit existing text and images in-place directly on the page.",
                color: "#38bdf8",
                keywords: &["edit", "text", "image", "in-place", "replace", "modify"],
                icon: IC_EDIT,
            },
            ToolDef {
                id: "add_text",
                label: "Add Text Box",
                description: "Insert crisp custom text blocks anywhere on any page.",
                color: "#60a5fa",
                keywords: &["type", "text", "box", "label", "write"],
                icon: IC_TYPE,
            },
            ToolDef {
                id: "insert_image",
                label: "Insert Image",
                description: "Embed PNG or JPEG graphics and logos onto any PDF page.",
                color: "#a78bfa",
                keywords: &["image", "photo", "logo", "picture", "png", "jpeg"],
                icon: IC_IMAGE,
            },
            ToolDef {
                id: "forms",
                label: "Fill PDF Forms",
                description: "Inspect and fill interactive AcroForm fields and checkboxes.",
                color: "#3b82f6",
                keywords: &["form", "acroform", "fields", "fill", "checkbox"],
                icon: IC_CLIPBOARD,
            },
            ToolDef {
                id: "comment",
                label: "Sticky Note Comment",
                description: "Pin review comments and feedback notes to exact coordinates.",
                color: "#f59e0b",
                keywords: &["note", "sticky", "comment", "review", "annotation"],
                icon: IC_COMMENT,
            },
            ToolDef {
                id: "highlight",
                label: "Highlight",
                description: "Draw translucent marker highlights over important passages.",
                color: "#eab308",
                keywords: &["highlight", "marker", "yellow", "annotate"],
                icon: IC_HIGHLIGHT,
            },
            ToolDef {
                id: "draw",
                label: "Freehand Ink Draw",
                description: "Sketch smooth vector ink annotations with custom colors.",
                color: "#fb7185",
                keywords: &["draw", "ink", "pen", "freehand", "sketch"],
                icon: IC_PEN,
            },
            ToolDef {
                id: "stamp",
                label: "Add Stamp",
                description: "Place APPROVED, CONFIDENTIAL, DRAFT, or PAID visual stamps.",
                color: "#ef4444",
                keywords: &["stamp", "approved", "confidential", "draft", "paid"],
                icon: IC_STAMP,
            },
            ToolDef {
                id: "watermark",
                label: "Add Watermark",
                description: "Apply tiled or centered diagonal text watermarks across pages.",
                color: "#22d3ee",
                keywords: &["watermark", "branding", "diagonal", "opacity"],
                icon: IC_DROPLET,
            },
        ],
    },
    ToolCategory {
        id: "organize",
        title: "Organize Pages",
        tools: &[
            ToolDef {
                id: "organize",
                label: "Organize Pages Grid",
                description: "Visually reorder, rotate, duplicate, or delete pages in a grid.",
                color: "#38bdf8",
                keywords: &["organize", "reorder", "rotate", "delete", "grid", "pages"],
                icon: IC_GRID,
            },
            ToolDef {
                id: "combine",
                label: "Combine Files (Merge)",
                description: "Merge two or more PDFs into one unified document.",
                color: "#fb7185",
                keywords: &["merge", "combine", "join", "bind", "append"],
                icon: IC_LAYERS,
            },
            ToolDef {
                id: "insert_blank",
                label: "Insert Blank Page",
                description: "Add a fresh blank sheet after any page in your document.",
                color: "#6366f1",
                keywords: &["blank", "insert", "add page", "new page"],
                icon: IC_PLUS,
            },
            ToolDef {
                id: "insert_from_file",
                label: "Insert Pages from File",
                description: "Insert pages from another PDF, Word (.docx), or image after the current page.",
                color: "#818cf8",
                keywords: &[
                    "insert",
                    "append",
                    "file",
                    "pdf",
                    "docx",
                    "image",
                    "add pages",
                ],
                icon: IC_FILE_PLUS,
            },
            ToolDef {
                id: "split",
                label: "Split / Extract Pages",
                description: "Pull specific page ranges out into a new standalone PDF.",
                color: "#0ea5e9",
                keywords: &["split", "extract", "range", "separate"],
                icon: IC_SCISSORS,
            },
            ToolDef {
                id: "burst",
                label: "Burst Into Chunks",
                description: "Automatically split a large PDF into equal multi-page chunks.",
                color: "#14b8a6",
                keywords: &["burst", "chunk", "batch", "divide"],
                icon: IC_COPY,
            },
            ToolDef {
                id: "crop",
                label: "Crop Pages",
                description: "Trim excess whitespace and adjust page margins cleanly.",
                color: "#84cc16",
                keywords: &["crop", "trim", "margin", "resize"],
                icon: IC_CROP,
            },
            ToolDef {
                id: "compress",
                label: "Compress PDF",
                description: "Reduce file size with fast, lossless, or balanced compression.",
                color: "#f97316",
                keywords: &["compress", "shrink", "optimize", "size", "reduce"],
                icon: IC_COMPRESS,
            },
            ToolDef {
                id: "bates",
                label: "Headers / Footers & Bates",
                description: "Stamp page numbers, custom headers, footers, or legal Bates IDs.",
                color: "#a855f7",
                keywords: &["header", "footer", "bates", "numbering", "legal"],
                icon: IC_HASH,
            },
        ],
    },
    ToolCategory {
        id: "sign_secure",
        title: "Sign & Secure",
        tools: &[
            ToolDef {
                id: "sign",
                label: "Fill & Sign",
                description: "Draw it, type it, or lift it from an image, then place it anywhere.",
                color: "#a78bfa",
                keywords: &[
                    "sign",
                    "signature",
                    "draw",
                    "type",
                    "autograph",
                    "photo",
                    "image",
                ],
                icon: IC_PEN,
            },
            ToolDef {
                id: "cert_sign",
                label: "Sign with Certificate",
                description: "Add a digital signature with a .p12 / .pfx ID that shows any later change.",
                color: "#22c55e",
                keywords: &[
                    "certificate",
                    "digital",
                    "signature",
                    "pfx",
                    "p12",
                    "sign",
                    "pki",
                ],
                icon: IC_SHIELD,
            },
            ToolDef {
                id: "protect",
                label: "Protect PDF (AES-256)",
                description: "Encrypt your PDF with AES-256 password protection.",
                color: "#22c55e",
                keywords: &["protect", "encrypt", "password", "aes", "lock", "security"],
                icon: IC_LOCK,
            },
            ToolDef {
                id: "unlock",
                label: "Unlock PDF",
                description: "Remove password protection from a PDF you have access to.",
                color: "#eab308",
                keywords: &["unlock", "decrypt", "remove password"],
                icon: IC_UNLOCK,
            },
            ToolDef {
                id: "redact",
                label: "Redact PDF",
                description: "Permanently black out sensitive regions before sharing.",
                color: "#ef4444",
                keywords: &["redact", "blackout", "privacy", "censor", "sensitive"],
                icon: IC_EYE_OFF,
            },
            ToolDef {
                id: "sanitize",
                label: "Sanitize Hidden Metadata",
                description: "Strip author names, tool history, and hidden metadata tags.",
                color: "#14b8a6",
                keywords: &["sanitize", "metadata", "clean", "privacy", "strip"],
                icon: IC_SHIELD,
            },
        ],
    },
    ToolCategory {
        id: "review",
        title: "Review",
        tools: &[
            ToolDef {
                id: "compare",
                label: "Compare Files (Visual Diff)",
                description: "Compare two PDF revisions side by side to spot every change.",
                color: "#f43f5e",
                keywords: &["compare", "diff", "changes", "revisions", "visual"],
                icon: IC_COMPARE,
            },
            ToolDef {
                id: "preflight",
                label: "Preflight Print Audit",
                description: "Inspect fonts, page sizes, color spaces, and print readiness.",
                color: "#f59e0b",
                keywords: &["preflight", "print", "audit", "fonts", "inspect"],
                icon: IC_PRINT,
            },
            ToolDef {
                id: "bookmarks",
                label: "Bookmarks & Outline",
                description: "Browse and jump through the document table of contents.",
                color: "#06b6d4",
                keywords: &["bookmarks", "outline", "toc", "chapters", "navigation"],
                icon: IC_BOOKMARK,
            },
        ],
    },
    ToolCategory {
        id: "ai_spaces",
        title: "AI & Spaces",
        tools: &[
            ToolDef {
                id: "summary",
                label: "Document Summary",
                description: "Extract key sentences, word counts, and reading time.",
                color: "#a855f7",
                keywords: &["summary", "ai", "offline", "key points", "tldr", "insights"],
                icon: IC_SPARKLES,
            },
            ToolDef {
                id: "spaces",
                label: "PDF Spaces",
                description: "Group multiple PDFs to cross-search, summarize, and combine locally.",
                color: "#ec4899",
                keywords: &[
                    "spaces",
                    "multi-file",
                    "collection",
                    "cross-search",
                    "workspace",
                ],
                icon: IC_LAYERS,
            },
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn category(id: &str) -> &'static ToolCategory {
        ALL_TOOLS_CATEGORIES
            .iter()
            .find(|cat| cat.id == id)
            .expect("category exists")
    }

    fn tool_ids(id: &str) -> Vec<&'static str> {
        category(id).tools.iter().map(|tool| tool.id).collect()
    }

    #[test]
    fn categories_follow_the_approved_direction_order() {
        let ids: Vec<&str> = ALL_TOOLS_CATEGORIES.iter().map(|cat| cat.id).collect();
        assert_eq!(
            ids,
            [
                "create",
                "export",
                "edit",
                "organize",
                "sign_secure",
                "review",
                "ai_spaces"
            ]
        );
        let titles: Vec<&str> = ALL_TOOLS_CATEGORIES.iter().map(|cat| cat.title).collect();
        assert_eq!(
            titles,
            [
                "Create",
                "Export",
                "Edit & Annotate",
                "Organize Pages",
                "Sign & Secure",
                "Review",
                "AI & Spaces"
            ]
        );
    }

    #[test]
    fn every_tool_appears_exactly_once_and_stays_findable() {
        let mut seen = HashSet::new();
        for tool in all_tools_flat() {
            assert!(seen.insert(tool.id), "duplicate tool id {}", tool.id);
            assert_eq!(find_tool(tool.id).map(|found| found.id), Some(tool.id));
        }
        assert_eq!(seen.len(), 39);
        assert_eq!(tool_count(), 39);
        for pinned in DEFAULT_PINNED_TOOLS {
            assert!(find_tool(pinned).is_some(), "pinned tool {pinned} missing");
        }
    }

    #[test]
    fn moved_tools_live_in_their_new_categories() {
        assert!(tool_ids("export").contains(&"text"));
        assert!(!tool_ids("review").contains(&"text"));
        assert!(tool_ids("edit").contains(&"forms"));
        assert!(!tool_ids("sign_secure").contains(&"forms"));
        assert!(tool_ids("create").contains(&"ocr"));
        assert!(tool_ids("edit").contains(&"insert_image"));
        assert!(tool_ids("organize").contains(&"insert_blank"));
        assert!(tool_ids("organize").contains(&"insert_from_file"));
        assert_eq!(tool_ids("ai_spaces"), ["summary", "spaces"]);
    }

    #[test]
    fn stored_prefs_without_bottom_bar_field_keep_the_bar_visible() {
        let legacy = r#"{"showHero":false,"recentView":"grid","restoreSession":false}"#;
        let prefs: HomePrefs = serde_json::from_str(legacy).expect("legacy prefs parse");
        assert!(!prefs.show_hero);
        assert!(prefs.show_bottom_bar);
        assert!(HomePrefs::default().show_bottom_bar);

        let hidden = HomePrefs {
            show_bottom_bar: false,
            ..HomePrefs::default()
        };
        let json = serde_json::to_string(&hidden).expect("serialize prefs");
        assert!(json.contains(r#""showBottomBar":false"#));
        let back: HomePrefs = serde_json::from_str(&json).expect("roundtrip prefs");
        assert!(!back.show_bottom_bar);
    }

    #[test]
    fn expanded_preferences_keep_defaults_on_legacy_json_and_roundtrip() {
        let legacy = r#"{"showHero":true}"#;
        let prefs: HomePrefs = serde_json::from_str(legacy).expect("legacy parse");
        assert!(prefs.remember_last_page);
        assert_eq!(prefs.max_recent_files, 30);
        assert_eq!(prefs.zoom_step_pct, 10);
        assert_eq!(prefs.measure_unit, "mm");
        assert_eq!(prefs.measure_precision, 2);
        assert_eq!(prefs.measure_color, "#ef4444");
        assert_eq!(prefs.measure_scale_ratio, "1:1");
        assert_eq!(prefs.default_print_duplex, "simplex");
        assert!(!prefs.default_print_grayscale);
        assert_eq!(prefs.default_compress_preset, "balanced");
        assert_eq!(prefs.default_export_format, "docx");
        assert_eq!(prefs.default_watermark_text, "CONFIDENTIAL");
        assert_eq!(prefs.default_bates_prefix, "DOC-");
        assert_eq!(prefs.default_ocr_engine, "auto");
        assert_eq!(prefs.default_ocr_lang, "auto");
        assert_eq!(prefs.default_ocr_dpi, 220);
        assert!(!prefs.default_ocr_force);
        assert_eq!(prefs.default_citation_style, "bibtex");
        assert!(prefs.show_update_notes_preview);

        let custom = HomePrefs {
            remember_last_page: false,
            max_recent_files: 50,
            zoom_step_pct: 15,
            annotation_author: "Ada".to_string(),
            measure_unit: "in".to_string(),
            measure_precision: 3,
            measure_color: "#22c55e".to_string(),
            measure_scale_ratio: "1:50".to_string(),
            default_print_duplex: "long_edge".to_string(),
            default_print_grayscale: true,
            default_compress_preset: "extreme".to_string(),
            default_export_format: "md".to_string(),
            default_watermark_text: "DRAFT".to_string(),
            default_bates_prefix: "EX-".to_string(),
            default_ocr_engine: "tesseract".to_string(),
            default_ocr_lang: "eng".to_string(),
            default_ocr_dpi: 300,
            default_ocr_force: true,
            default_citation_style: "apa".to_string(),
            show_update_notes_preview: false,
            ..HomePrefs::default()
        };
        let json = serde_json::to_string(&custom).expect("serialize custom");
        let back: HomePrefs = serde_json::from_str(&json).expect("roundtrip custom");
        assert_eq!(back, custom);
    }
}
