use base64::{Engine as _, engine::general_purpose::STANDARD};
use pdf_core::{
    CertSignOptions, CitationStyle, CompressOptions, CompressPreset, CropMargins, FormFieldKind,
    HeaderFooterConfig, ImageExportFormat, InkStroke, InkStrokeRef, MeasurementKind,
    MeasurementUnit, NewFormField, NormPoint, NormalizedRect, OcrRunOptions, PageSizePreset,
    PdfALevel, PreflightProfile, ProtectPermissions, RedactPreset, RgbColor,
    SignatureExtractOptions, SigningIdentity, SigningTime, add_bookmark, add_form_field,
    add_header_footer_bates, add_highlight_rect, add_redact_rect, add_stamp, add_sticky_note,
    add_text_annotation, add_watermark, annotate_measurement, build_or_update_search_index,
    burst_pdf, calibrate_scale, compare_pdfs, compare_pdfs_all_pages, compress_pdf,
    convert_to_pdfa_with_fonts, create_template_pdf_localized, crop_pages, delete_bookmark,
    docx_to_pdf, edit_ink, export_bibtex_library, export_pages_to_images, export_tables_to_csv,
    export_tables_to_xlsx, export_to_docx, export_to_html, export_to_markdown, extract_citation,
    extract_ocr_suspects, extract_signature_image, extract_tables, extract_text, fill_form_fields,
    find_supporting_quotes, flatten_pdf, images_to_pdf, insert_blank_page, insert_file_pages_after,
    insert_image_on_page, inspect_pdf, inspect_signatures, list_bookmarks, list_form_fields,
    list_ink_strokes, measure_on_page, merge_pdfs, ocr_confidence_summary, ocr_pdf_with_options,
    parse_page_ranges, preflight_audit_with_profile, protect_pdf_with_permissions,
    redact_text_patterns, render_page_png, resize_pages, rotate_pages, sanitize_pdf_deep,
    search_local_index, search_text, sign_pdf_with_certificate, split_pdf, split_pdf_by_bookmarks,
    stamp_signature_png_pages, summarize_pdf, unlock_pdf, validate_pdfa,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};
use std::path::{Component, Path, PathBuf};

/// Maximum JSON-RPC request size (4 MiB) to defend against memory exhaustion over stdio.
const MAX_JSONRPC_LINE_BYTES: usize = 4 * 1024 * 1024;

/// Maximum auxiliary input file size (64 MiB) for signatures, images, and ICC profiles.
const MAX_AUX_FILE_BYTES: u64 = 64 * 1024 * 1024;

fn read_file_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    if size > max_bytes {
        return Err(format!(
            "File is too large ({size} bytes); maximum allowed size is {max_bytes} bytes"
        ));
    }
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > max_bytes {
        return Err(format!(
            "File exceeds the maximum allowed size of {max_bytes} bytes"
        ));
    }
    Ok(bytes)
}

/// Tools that never modify files on disk and remain permitted under `--read-only`.
const READ_ONLY_TOOLS: &[&str] = &[
    "pdf_inspect",
    "pdf_extract_text",
    "pdf_render_page",
    "pdf_bookmarks",
    "pdf_list_forms",
    "pdf_preflight",
    "pdf_validate_pdfa",
    "pdf_list_ink_strokes",
    "pdf_compare",
    "pdf_compare_all",
    "pdf_extract_tables",
    "pdf_summary",
    "pdf_signatures",
    "pdf_search",
    "pdf_index_search",
    "pdf_measure",
    "pdf_extract_citation",
    "pdf_find_quotes",
    "pdf_export_bibtex",
];

/// Access-control policy for the opt-in stdio MCP server.
#[derive(Debug, Clone)]
pub struct McpSecurityPolicy {
    read_roots: Vec<PathBuf>,
    write_roots: Vec<PathBuf>,
    read_only: bool,
    max_file_bytes: u64,
}

impl McpSecurityPolicy {
    pub fn new(
        read_roots: Vec<PathBuf>,
        write_roots: Vec<PathBuf>,
        read_only: bool,
        max_file_mb: u64,
    ) -> Result<Self, String> {
        let canon_read = canonicalize_roots(read_roots, "--read-root")?;
        let canon_write = canonicalize_roots(write_roots, "--write-root")?;
        let max_file_bytes = max_file_mb.max(1).saturating_mul(1024 * 1024);
        Ok(Self {
            read_roots: canon_read,
            write_roots: canon_write,
            read_only,
            max_file_bytes,
        })
    }

    pub fn is_tool_allowed(&self, name: &str) -> bool {
        !self.read_only || READ_ONLY_TOOLS.contains(&name)
    }

    /// Validate and canonicalize an existing input file path against `--read-root` and `--max-file-mb`.
    pub fn check_read_path(&self, raw: &str) -> Result<PathBuf, String> {
        let p = Path::new(raw);
        let canon = std::fs::canonicalize(p)
            .map_err(|e| format!("Cannot access input '{}': {e}", p.display()))?;
        if !canon.is_file() {
            return Err(format!("Input path is not a regular file: {}", p.display()));
        }
        if !self.read_roots.is_empty() && !self.read_roots.iter().any(|r| canon.starts_with(r)) {
            return Err(format!(
                "Access denied: '{}' is outside allowed --read-root directories",
                p.display()
            ));
        }
        let meta = std::fs::metadata(&canon)
            .map_err(|e| format!("Failed to inspect '{}': {e}", canon.display()))?;
        if meta.len() > self.max_file_bytes {
            return Err(format!(
                "File '{}' ({} bytes) exceeds --max-file-mb limit ({} bytes)",
                p.display(),
                meta.len(),
                self.max_file_bytes
            ));
        }
        Ok(canon)
    }

    /// Validate and canonicalize an existing input directory path against `--read-root`.
    pub fn check_read_dir(&self, raw: &str) -> Result<PathBuf, String> {
        let p = Path::new(raw);
        let canon = std::fs::canonicalize(p)
            .map_err(|e| format!("Cannot access directory '{}': {e}", p.display()))?;
        if !canon.is_dir() {
            return Err(format!("Input path is not a directory: {}", p.display()));
        }
        if !self.read_roots.is_empty() && !self.read_roots.iter().any(|r| canon.starts_with(r)) {
            return Err(format!(
                "Access denied: '{}' is outside allowed --read-root directories",
                p.display()
            ));
        }
        Ok(canon)
    }

    /// Validate an output file path against `--write-root` (blocking `..` and symlink escapes).
    pub fn check_write_file(&self, raw: &str) -> Result<PathBuf, String> {
        if self.read_only {
            return Err("Access denied: server is running in --read-only mode".to_string());
        }
        let p = PathBuf::from(raw);
        if p.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(format!(
                "Access denied: parent traversal ('..') is forbidden in output path '{}'",
                p.display()
            ));
        }
        if self.write_roots.is_empty() {
            return Ok(p);
        }
        let parent = p
            .parent()
            .filter(|par| !par.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let file_name = p
            .file_name()
            .ok_or_else(|| format!("Invalid output file path '{}'", p.display()))?;
        let canon_parent = std::fs::canonicalize(parent).map_err(|e| {
            format!(
                "Output directory '{}' must exist when --write-root is active: {e}",
                parent.display()
            )
        })?;
        let resolved = canon_parent.join(file_name);
        if let Ok(meta) = std::fs::symlink_metadata(&resolved)
            && meta.file_type().is_symlink()
        {
            return Err(format!(
                "Access denied: refusing to overwrite symlink '{}'",
                p.display()
            ));
        }
        if !self.write_roots.iter().any(|r| resolved.starts_with(r)) {
            return Err(format!(
                "Access denied: '{}' is outside allowed --write-root directories",
                p.display()
            ));
        }
        Ok(resolved)
    }

    /// Validate an output directory path (used by `pdf_burst`) against `--write-root`.
    pub fn check_write_dir(&self, raw: &str) -> Result<PathBuf, String> {
        if self.read_only {
            return Err("Access denied: server is running in --read-only mode".to_string());
        }
        let p = PathBuf::from(raw);
        if p.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(format!(
                "Access denied: parent traversal ('..') is forbidden in output directory '{}'",
                p.display()
            ));
        }
        if self.write_roots.is_empty() {
            return Ok(p);
        }
        let resolved = if p.exists() {
            std::fs::canonicalize(&p)
                .map_err(|e| format!("Cannot access output directory '{}': {e}", p.display()))?
        } else {
            let parent = p
                .parent()
                .filter(|par| !par.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let leaf = p
                .file_name()
                .ok_or_else(|| format!("Invalid output directory '{}'", p.display()))?;
            let canon_parent = std::fs::canonicalize(parent).map_err(|e| {
                format!(
                    "Parent of output directory '{}' must exist when --write-root is active: {e}",
                    p.display()
                )
            })?;
            canon_parent.join(leaf)
        };
        if !self.write_roots.iter().any(|r| resolved.starts_with(r)) {
            return Err(format!(
                "Access denied: '{}' is outside allowed --write-root directories",
                p.display()
            ));
        }
        Ok(resolved)
    }
}

fn canonicalize_roots(roots: Vec<PathBuf>, flag: &str) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::with_capacity(roots.len());
    for root in roots {
        let canon = std::fs::canonicalize(&root)
            .map_err(|e| format!("Invalid {flag} '{}': {e}", root.display()))?;
        if !canon.is_dir() {
            return Err(format!("{flag} '{}' is not a directory", root.display()));
        }
        out.push(canon);
    }
    Ok(out)
}

/// Read a single newline-delimited frame without ever buffering more than `max_bytes + 1` bytes in RAM.
/// Returns `Ok(None)` on EOF, `Ok(Some(true))` for a valid frame stored in `buf`, or `Ok(Some(false))`
/// when an oversized line was cleanly drained and discarded.
fn read_bounded_line(
    reader: &mut impl BufRead,
    max_bytes: usize,
    buf: &mut Vec<u8>,
) -> io::Result<Option<bool>> {
    buf.clear();
    let limit = (max_bytes + 1) as u64;
    let n = reader.take(limit).read_until(b'\n', buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes {
        let ends_with_nl = buf.ends_with(b"\n");
        buf.clear();
        if !ends_with_nl {
            // Drain remaining bytes until '\n' or EOF in fixed-size chunks
            let mut discard = Vec::with_capacity(8192);
            loop {
                discard.clear();
                let drained = reader.take(8192).read_until(b'\n', &mut discard)?;
                if drained == 0 || discard.ends_with(b"\n") {
                    break;
                }
            }
        }
        return Ok(Some(false));
    }
    Ok(Some(true))
}

/// Lightweight, zero-overhead JSON-RPC 2.0 Model Context Protocol (MCP) server over stdio.
/// Lets AI coding agents (Claude, Codex, Cursor, Antigravity) inspect, read, render, merge,
/// split, burst, compress, export, compare, audit, and transform local PDFs natively offline.
pub fn serve_stdio(policy: &McpSecurityPolicy) -> io::Result<()> {
    // Keep 1.1.x clients backward-compatible, but never silently expose unrestricted paths.
    // Stdout is reserved for JSON-RPC responses; diagnostics belong on stderr.
    if policy.read_roots.is_empty() {
        eprintln!(
            "Warning: MCP filesystem reads are unrestricted. Set --read-root <DIR> to limit read access."
        );
    }
    if !policy.read_only && policy.write_roots.is_empty() {
        eprintln!(
            "Warning: MCP filesystem writes are unrestricted. Set --write-root <DIR> or use --read-only."
        );
    }
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut out = io::BufWriter::new(stdout.lock());
    let mut raw_buf = Vec::with_capacity(4096);

    while let Some(within_limit) =
        read_bounded_line(&mut reader, MAX_JSONRPC_LINE_BYTES, &mut raw_buf)?
    {
        if !within_limit {
            continue;
        }
        let Ok(line) = std::str::from_utf8(&raw_buf) else {
            continue;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");

        // JSON-RPC notifications have no "id" and must not receive a response
        let Some(req_id) = id else {
            continue;
        };

        let response = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "paperbat",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            }),
            "ping" => json!({ "jsonrpc": "2.0", "id": req_id, "result": {} }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": { "tools": filtered_tool_definitions(policy) }
            }),
            "tools/call" => {
                let params = req.get("params").cloned().unwrap_or(Value::Null);
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match dispatch_tool(name, &args, policy) {
                    Ok(content) => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": { "content": content }
                    }),
                    Err(err) => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "isError": true,
                            "content": [{ "type": "text", "text": err }]
                        }
                    }),
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32601, "message": format!("Method not found: {method}") }
            }),
        };

        serde_json::to_writer(&mut out, &response)?;
        out.write_all(b"\n")?;
        out.flush()?;
    }

    Ok(())
}

fn filtered_tool_definitions(policy: &McpSecurityPolicy) -> Value {
    let defs = tool_definitions();
    if !policy.read_only {
        return defs;
    }
    let filtered: Vec<Value> = defs
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|tool| {
            tool.get("name")
                .and_then(Value::as_str)
                .is_some_and(|n| policy.is_tool_allowed(n))
        })
        .collect();
    Value::Array(filtered)
}

fn tool_definitions() -> Value {
    let mut tools = tool_definitions_part1()
        .as_array()
        .cloned()
        .unwrap_or_default();
    if let Some(more) = tool_definitions_part2().as_array() {
        tools.extend(more.iter().cloned());
    }
    if let Some(more) = tool_definitions_part3().as_array() {
        tools.extend(more.iter().cloned());
    }
    Value::Array(tools)
}

fn tool_definitions_part1() -> Value {
    json!([
            {
                "name": "pdf_inspect",
                "description": "Inspect metadata, page count, dimensions, and encryption status of a local PDF.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "path": { "type": "string" } },
                    "required": ["path"]
                }
            },
            {
                "name": "pdf_extract_text",
                "description": "Extract text from all or specific pages (e.g. '1-3, 5') of a local PDF.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "pages": { "type": "string", "description": "Optional page range like '1-3, 5'" }
                    },
                    "required": ["path"]
                }
            },
            {
                "name": "pdf_render_page",
                "description": "Render a specific 1-based PDF page to a base64 PNG image for visual inspection.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "page": { "type": "integer", "minimum": 1 },
                        "scale": { "type": "number", "default": 1.25 }
                    },
                    "required": ["path", "page"]
                }
            },
            {
                "name": "pdf_merge",
                "description": "Merge multiple PDF files into one output PDF.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "inputs": { "type": "array", "items": { "type": "string" } },
                        "output": { "type": "string" }
                    },
                    "required": ["inputs", "output"]
                }
            },
            {
                "name": "pdf_split",
                "description": "Extract selected pages (e.g. '1-3, 5') from a PDF into a new PDF.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "pages": { "type": "string" },
                        "output": { "type": "string" }
                    },
                    "required": ["input", "pages", "output"]
                }
            },
            {
                "name": "pdf_burst",
                "description": "Split a PDF into consecutive chunk PDFs of N pages each.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "pages_per_chunk": { "type": "integer", "minimum": 1, "default": 1 },
                        "output_dir": { "type": "string" }
                    },
                    "required": ["input", "output_dir"]
                }
            },
            {
                "name": "pdf_split_bookmarks",
                "description": "Split a PDF into chapter/section PDFs based on its bookmarks (outlines).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "max_depth": { "type": "integer", "minimum": 0, "default": 0 },
                        "output_dir": { "type": "string" }
                    },
                    "required": ["input", "output_dir"]
                }
            },
            {
                "name": "pdf_compress",
                "description": "Compress a PDF using light, balanced, or extreme image/stream compression.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "output": { "type": "string" },
                        "preset": { "type": "string", "enum": ["light", "balanced", "extreme"], "default": "balanced" }
                    },
                    "required": ["input", "output"]
                }
            },
            {
                "name": "pdf_from_images",
                "description": "Combine PNG/JPEG/WebP images into a single multi-page PDF.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "images": { "type": "array", "items": { "type": "string" } },
                        "output": { "type": "string" }
                    },
                    "required": ["images", "output"]
                }
            },
            {
                "name": "pdf_export_docx",
                "description": "Export a PDF to a valid Office Open XML (.docx) Word document offline.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "output": { "type": "string" }
                    },
                    "required": ["input", "output"]
                }
            },
            {
                "name": "pdf_export_md",
                "description": "Export a PDF to clean Markdown (.md) with page headings.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "output": { "type": "string" }
                    },
                    "required": ["input", "output"]
                }
            },
            {
                "name": "pdf_export_html",
                "description": "Export a PDF to a standalone responsive HTML5 document.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "output": { "type": "string" }
                    },
                    "required": ["input", "output"]
                }
            },
            {
                "name": "pdf_extract_tables",
                "description": "Detect multi-column tables in a PDF and return structured JSON rows per page.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "pages": { "type": "string" }
                    },
                    "required": ["input"]
                }
            },
            {
                "name": "pdf_export_tables",
                "description": "Detect tables in a PDF and export them to CSV or Excel (.xlsx).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "format": { "type": "string", "enum": ["csv", "xlsx"], "default": "csv" },
                        "pages": { "type": "string" },
                        "output": { "type": "string" }
                    },
                    "required": ["input", "output"]
                }
            },
            {
                "name": "pdf_preflight",
                "description": "Run a configurable print & archival preflight audit checking fonts, image resolution, metadata, encryption, and page size consistency.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "profile": {
                            "type": "string",
                            "enum": ["standard", "screen", "print-300dpi", "pdfa-1b", "pdfa-2b", "pdfa-3b"],
                            "default": "standard"
                        }
                    },
                    "required": ["path"]
                }
            },
            {
                "name": "pdf_validate_pdfa",
                "description": "Validate a PDF against core ISO 19005 PDF/A-1b, PDF/A-2b, or PDF/A-3b archival compliance rules.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "level": { "type": "string", "enum": ["1b", "2b", "3b"], "default": "1b" }
                    },
                    "required": ["path"]
                }
            },
            {
                "name": "pdf_bookmarks",
                "description": "List document bookmarks / outlines with page numbers and hierarchy depth.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "path": { "type": "string" } },
                    "required": ["path"]
                }
            },
            {
                "name": "pdf_list_forms",
                "description": "List interactive AcroForm fields, their types, values, and read-only status.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "path": { "type": "string" } },
                    "required": ["path"]
                }
            },
            {
                "name": "pdf_fill_forms",
                "description": "Fill AcroForm fields by name/value map and set /NeedAppearances true.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "values": { "type": "object", "additionalProperties": { "type": "string" } },
                        "output": { "type": "string" }
                    },
                    "required": ["input", "values", "output"]
                }
            },
            {
                "name": "pdf_crop",
                "description": "Crop page margins (0.0..=0.4 fractions) via PDF /CropBox.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "top": { "type": "number", "default": 0.05 },
                        "bottom": { "type": "number", "default": 0.05 },
                        "left": { "type": "number", "default": 0.05 },
                        "right": { "type": "number", "default": 0.05 },
                        "pages": { "type": "string" },
                        "output": { "type": "string" }
                    },
                    "required": ["input", "output"]
                }
            },
            {
                "name": "pdf_bates",
                "description": "Add headers, footers, page numbers, and sequential Bates numbering.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "header": { "type": "string" },
                        "footer": { "type": "string" },
                        "page_numbers": { "type": "boolean", "default": true },
                        "prefix": { "type": "string" },
                        "start": { "type": "integer", "default": 1 },
                        "font_size": { "type": "number", "default": 9.0 },
                        "output": { "type": "string" }
                    },
                    "required": ["input", "output"]
                }
            },
            {
                "name": "pdf_sanitize",
                "description": "Deeply strip hidden /Info, XMP /Metadata streams, embedded files, JavaScript, auto-actions, and private app data for privacy hygiene.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "output": { "type": "string" }
                    },
                    "required": ["input", "output"]
                }
            },
            {
                "name": "pdf_compare_all",
                "description": "Structured cross-page text diff across every page of two PDFs (unchanged, modified, added, removed).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "a": { "type": "string" },
                        "b": { "type": "string" }
                    },
                    "required": ["a", "b"]
                }
            },
            {
                "name": "pdf_compare",
                "description": "Visually and textually compare two PDFs on a 1-based page, returning metrics and a diff image.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "a": { "type": "string" },
                        "b": { "type": "string" },
                        "page": { "type": "integer", "minimum": 1, "default": 1 }
                    },
                    "required": ["a", "b"]
                }
            },
            {
                "name": "pdf_summary",
                "description": "Generate an offline extractive summary with word count, reading time, and key points.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "max_points": { "type": "integer", "default": 5 }
                    },
                    "required": ["path"]
                }
            },
            {
                "name": "pdf_insert_blank",
                "description": "Insert a blank A4 page after the given 1-based page number (0 inserts at start).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "after": { "type": "integer", "minimum": 0, "default": 0 },
                        "output": { "type": "string" }
                    },
                    "required": ["input", "output"]
                }
            },
            {
                "name": "pdf_insert_image",
                "description": "Insert a PNG/JPEG/WebP image onto a PDF page at normalized coordinates (0..1).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "page": { "type": "integer", "minimum": 1, "default": 1 },
                        "image": { "type": "string" },
                        "x": { "type": "number", "default": 0.1 },
                        "y": { "type": "number", "default": 0.1 },
                        "width": { "type": "number", "default": 0.35 },
                        "height": { "type": "number", "default": 0.25 },
                        "output": { "type": "string" }
                    },
                    "required": ["input", "image", "output"]
                }
            },
            {
                "name": "pdf_ocr",
                "description": "Run offline OCR (built-in ocrs, Tesseract, or native Windows OCR) on PDF pages and optionally save a searchable PDF with an invisible text layer.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "input": { "type": "string" },
                        "output": { "type": "string", "description": "Optional output path for searchable PDF (blocked in --read-only mode)" },
                        "pages": { "type": "string", "description": "Optional 1-based page range, e.g. '1-3, 5'" },
                        "lang": { "type": "string", "default": "auto" },
                        "dpi": { "type": "integer", "minimum": 150, "maximum": 400, "default": 220 },
                        "engine": { "type": "string", "enum": ["auto", "ocrs", "ppocr", "tesseract", "windows"], "default": "auto" },
                        "force": { "type": "boolean", "default": false, "description": "Re-OCR pages that already contain extractable text" },
                        "models_dir": { "type": "string", "description": "Optional directory with ocrs or ppocr ONNX model files" },
                        "detect_orientation": { "type": "boolean", "default": false, "description": "Correct upside-down lines with the optional PP-OCR orientation model (ppocr engine only)" },
                        "min_confidence": { "type": "number", "minimum": 0, "maximum": 100, "description": "Optional confidence threshold (0..100) to include confidence_summary and suspects alongside OCR output" }
                    },
                    "required": ["input"]
                }
            }
    ])
}

fn tool_definitions_part2() -> Value {
    json!([
        {
            "name": "pdf_word_to_pdf",
            "description": "Convert a Word (.docx) document to PDF with the built-in converter.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_template",
            "description": "Create a PDF from a built-in template; ar/fa/ckb/kmr/ru are fully localized, other languages fall back to English.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "kind": {
                                    "type": "string",
                                    "enum": [
                                            "invoice",
                                            "resume",
                                            "meeting-notes",
                                            "flyer",
                                            "cover-letter",
                                            "proposal",
                                            "contract",
                                            "certificate"
                                    ]
                            },
                            "lang": {
                                    "type": "string",
                                    "default": "en"
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "kind",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_add_bookmark",
            "description": "Append a bookmark (outline entry) pointing at a 1-based page number.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": { "type": "string" },
                            "title": { "type": "string" },
                            "page": { "type": "integer", "minimum": 1, "default": 1 },
                            "depth": { "type": "integer", "minimum": 0, "default": 0 },
                            "output": { "type": "string" }
                    },
                    "required": ["input", "title", "output"]
            }
    },
    {
            "name": "pdf_delete_bookmark",
            "description": "Delete a bookmark by its 0-based index from pdf_bookmarks.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": { "type": "string" },
                            "index": { "type": "integer", "minimum": 0 },
                            "output": { "type": "string" }
                    },
                    "required": ["input", "index", "output"]
            }
    },
    {
            "name": "pdf_redact_pattern",
            "description": "Automatically detect and permanently redact sensitive text patterns offline (presets: email, phone, credit-card, ssn, ipv4; and/or custom terms).",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": { "type": "string" },
                            "presets": { "type": "array", "items": { "type": "string" } },
                            "terms": { "type": "array", "items": { "type": "string" } },
                            "case_sensitive": { "type": "boolean", "default": false },
                            "pages": { "type": "string" },
                            "output": { "type": "string" }
                    },
                    "required": ["input", "output"]
            }
    },
    {
            "name": "pdf_add_form_field",
            "description": "Add an interactive AcroForm field (text, checkbox, radio, or dropdown) to a PDF page using normalized x/y/width/height coordinates.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": { "type": "string" },
                            "page": { "type": "integer", "minimum": 1, "default": 1 },
                            "name": { "type": "string" },
                            "kind": { "type": "string", "enum": ["text", "checkbox", "radio", "dropdown"], "default": "text" },
                            "x": { "type": "number", "default": 0.1 },
                            "y": { "type": "number", "default": 0.1 },
                            "width": { "type": "number", "default": 0.3 },
                            "height": { "type": "number", "default": 0.045 },
                            "value": { "type": "string" },
                            "options": { "type": "array", "items": { "type": "string" } },
                            "multiline": { "type": "boolean", "default": false },
                            "read_only": { "type": "boolean", "default": false },
                            "font_size": { "type": "number" },
                            "output": { "type": "string" }
                    },
                    "required": ["input", "name", "output"]
            }
    },
    {
            "name": "pdf_flatten",
            "description": "Flatten interactive form fields and markup annotations into static page content while keeping links clickable.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": { "type": "string" },
                            "output": { "type": "string" }
                    },
                    "required": ["input", "output"]
            }
    },
    {
            "name": "pdf_resize_pages",
            "description": "Resize selected pages (or all pages) to a preset (a3, a4, a5, letter, legal, tabloid) or custom WxH points, optionally scaling content uniformly.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": { "type": "string" },
                            "size": { "type": "string", "default": "a4" },
                            "pages": { "type": "string" },
                            "scale_content": { "type": "boolean", "default": true },
                            "output": { "type": "string" }
                    },
                    "required": ["input", "output"]
            }
    },
    {
            "name": "pdf_redact",
            "description": "Permanently redact a page region (normalized x/y/width/height fractions): removes text, images, and annotations under it, then paints an opaque box.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "page": {
                                    "type": "integer",
                                    "minimum": 1,
                                    "default": 1
                            },
                            "x": {
                                    "type": "number",
                                    "default": 0.1
                            },
                            "y": {
                                    "type": "number",
                                    "default": 0.1
                            },
                            "width": {
                                    "type": "number",
                                    "default": 0.3
                            },
                            "height": {
                                    "type": "number",
                                    "default": 0.1
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_stamp",
            "description": "Add a rubber-ink stamp (e.g. APPROVED) to a page.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "label": {
                                    "type": "string"
                            },
                            "page": {
                                    "type": "integer",
                                    "minimum": 1,
                                    "default": 1
                            },
                            "x": {
                                    "type": "number",
                                    "default": 0.62
                            },
                            "y": {
                                    "type": "number",
                                    "default": 0.06
                            },
                            "width": {
                                    "type": "number",
                                    "default": 0.32
                            },
                            "height": {
                                    "type": "number",
                                    "default": 0.1
                            },
                            "color": {
                                    "type": "string",
                                    "default": "b91c1c",
                                    "description": "Ink color as RRGGBB"
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "label",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_reverse_pages",
            "description": "Reverse the page order (all pages, or only the selected range in place).",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "pages": {
                                    "type": "string",
                                    "description": "Optional page range like '2-5' to reverse in place"
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_move_pages",
            "description": "Move selected pages so they land before the given 1-based page (total+1 moves to the end).",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "pages": {
                                    "type": "string"
                            },
                            "to": {
                                    "type": "integer",
                                    "minimum": 1
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "pages",
                            "to",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_comment",
            "description": "Add a sticky-note comment to a page.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "text": {
                                    "type": "string"
                            },
                            "page": {
                                    "type": "integer",
                                    "minimum": 1,
                                    "default": 1
                            },
                            "author": {
                                    "type": "string",
                                    "default": "Paperbat"
                            },
                            "x": {
                                    "type": "number",
                                    "default": 0.08
                            },
                            "y": {
                                    "type": "number",
                                    "default": 0.08
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "text",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_highlight",
            "description": "Highlight a page region (normalized fractions).",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "page": {
                                    "type": "integer",
                                    "minimum": 1,
                                    "default": 1
                            },
                            "x": {
                                    "type": "number",
                                    "default": 0.1
                            },
                            "y": {
                                    "type": "number",
                                    "default": 0.1
                            },
                            "width": {
                                    "type": "number",
                                    "default": 0.3
                            },
                            "height": {
                                    "type": "number",
                                    "default": 0.1
                            },
                            "color": {
                                    "type": "string",
                                    "default": "fde047"
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_add_text",
            "description": "Add free-form text onto a page at normalized coordinates.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "text": {
                                    "type": "string"
                            },
                            "page": {
                                    "type": "integer",
                                    "minimum": 1,
                                    "default": 1
                            },
                            "x": {
                                    "type": "number",
                                    "default": 0.1
                            },
                            "y": {
                                    "type": "number",
                                    "default": 0.1
                            },
                            "size": {
                                    "type": "number",
                                    "default": 14
                            },
                            "color": {
                                    "type": "string",
                                    "default": "111827"
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "text",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_rotate",
            "description": "Rotate all or selected pages by 90, 180, or 270 degrees.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "degrees": {
                                    "type": "integer"
                            },
                            "pages": {
                                    "type": "string"
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "degrees",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_insert_file",
            "description": "Insert all pages from a PDF, Word (.docx), or image after the given 1-based page (0 inserts at start).",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "file": {
                                    "type": "string"
                            },
                            "after": {
                                    "type": "integer",
                                    "minimum": 0,
                                    "default": 0
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "file",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_sign",
            "description": "Stamp a transparent PNG signature onto one or more pages.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "signature": {
                                    "type": "string"
                            },
                            "page": {
                                    "type": "integer",
                                    "minimum": 1,
                                    "default": 1
                            },
                            "pages": {
                                    "type": "string",
                                    "description": "Optional page list/range or 'all'"
                            },
                            "x": {
                                    "type": "number",
                                    "default": 0.6
                            },
                            "y": {
                                    "type": "number",
                                    "default": 0.8
                            },
                            "width": {
                                    "type": "number",
                                    "default": 0.25
                            },
                            "height": {
                                    "type": "number",
                                    "default": 0.08
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "signature",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_cut_signature",
            "description": "Cut a handwritten signature out of a photo or scan into a transparent PNG.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "image": {
                                    "type": "string"
                            },
                            "sensitivity": {
                                    "type": "number",
                                    "default": 0.5
                            },
                            "ink": {
                                    "type": "string",
                                    "description": "Optional RRGGBB repaint color"
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "image",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_sign_cert",
            "description": "Sign a PDF with a certificate from a .p12/.pfx digital ID. The ID password is passed as an argument; prefer a dedicated ID for agent use.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "id": {
                                    "type": "string"
                            },
                            "password": {
                                    "type": "string"
                            },
                            "page": {
                                    "type": "integer",
                                    "minimum": 1,
                                    "default": 1
                            },
                            "reason": {
                                    "type": "string"
                            },
                            "location": {
                                    "type": "string"
                            },
                            "lock": {
                                    "type": "boolean",
                                    "default": false
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "id",
                            "password",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_signatures",
            "description": "Inspect digital signature fields, certificate details, and signature validity.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "path": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "path"
                    ]
            }
    },
    {
            "name": "pdf_to_images",
            "description": "Export PDF pages as PNG or JPEG images into a directory.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "output_dir": {
                                    "type": "string"
                            },
                            "format": {
                                    "type": "string",
                                    "enum": [
                                            "png",
                                            "jpeg"
                                    ],
                                    "default": "png"
                            },
                            "dpi": {
                                    "type": "number",
                                    "default": 150
                            },
                            "pages": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "output_dir"
                    ]
            }
    },
    {
            "name": "pdf_protect",
            "description": "Password-protect a PDF using AES-256 encryption, with optional permission restrictions. The password is passed as an argument.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "password": {
                                    "type": "string"
                            },
                            "no_print": {
                                    "type": "boolean",
                                    "default": false
                            },
                            "no_copy": {
                                    "type": "boolean",
                                    "default": false
                            },
                            "no_modify": {
                                    "type": "boolean",
                                    "default": false
                            },
                            "no_annotate": {
                                    "type": "boolean",
                                    "default": false
                            },
                            "no_fill_forms": {
                                    "type": "boolean",
                                    "default": false
                            },
                            "no_assemble": {
                                    "type": "boolean",
                                    "default": false
                            },
                            "no_high_quality_print": {
                                    "type": "boolean",
                                    "default": false
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "password",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_unlock",
            "description": "Remove password protection from an encrypted PDF. The password is passed as an argument.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "password": {
                                    "type": "string"
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "password",
                            "output"
                    ]
            }
    },
    {
            "name": "pdf_watermark",
            "description": "Add a centered diagonal watermark across every page.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": {
                                    "type": "string"
                            },
                            "text": {
                                    "type": "string"
                            },
                            "opacity": {
                                    "type": "number",
                                    "default": 0.22
                            },
                            "size": {
                                    "type": "number",
                                    "default": 54
                            },
                            "output": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "input",
                            "text",
                            "output"
                    ]
            }
    }
    ])
}

fn tool_definitions_part3() -> Value {
    json!([
    {
            "name": "pdf_index_build",
            "description": "Build or incrementally update a persistent JSON full-text search index for PDFs in a folder.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "dir": { "type": "string" },
                            "index": { "type": "string" },
                            "recursive": { "type": "boolean", "default": true }
                    },
                    "required": ["dir", "index"]
            }
    },
    {
            "name": "pdf_index_search",
            "description": "Search a persistent local JSON full-text index created by pdf_index_build.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "index": { "type": "string" },
                            "query": { "type": "string" },
                            "limit": { "type": "integer", "minimum": 1, "maximum": 500, "default": 20 }
                    },
                    "required": ["index", "query"]
            }
    },
    {
            "name": "pdf_measure",
            "description": "Compute calibrated distance, perimeter, or area on a PDF page using normalized [0..1] points.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "path": { "type": "string" },
                            "page": { "type": "integer", "minimum": 1, "default": 1 },
                            "kind": { "type": "string", "enum": ["distance", "perimeter", "area"], "default": "distance" },
                            "points": { "type": "array", "items": { "type": "object", "properties": { "x": { "type": "number" }, "y": { "type": "number" } }, "required": ["x", "y"] } },
                            "unit": { "type": "string", "enum": ["pt", "in", "mm", "cm", "m", "ft"], "default": "mm" },
                            "calibration": {
                                    "type": "object",
                                    "properties": {
                                            "p1": { "type": "object", "properties": { "x": { "type": "number" }, "y": { "type": "number" } }, "required": ["x", "y"] },
                                            "p2": { "type": "object", "properties": { "x": { "type": "number" }, "y": { "type": "number" } }, "required": ["x", "y"] },
                                            "known_value": { "type": "number" },
                                            "unit": { "type": "string", "enum": ["pt", "in", "mm", "cm", "m", "ft"] }
                                    }
                            }
                    },
                    "required": ["path", "points"]
            }
    },
    {
            "name": "pdf_annotate_measurement",
            "description": "Measure distance, perimeter, or area on a PDF page and draw the vector overlay and label onto output.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": { "type": "string" },
                            "output": { "type": "string" },
                            "page": { "type": "integer", "minimum": 1, "default": 1 },
                            "kind": { "type": "string", "enum": ["distance", "perimeter", "area"], "default": "distance" },
                            "points": { "type": "array", "items": { "type": "object", "properties": { "x": { "type": "number" }, "y": { "type": "number" } }, "required": ["x", "y"] } },
                            "unit": { "type": "string", "enum": ["pt", "in", "mm", "cm", "m", "ft"], "default": "mm" },
                            "calibration": {
                                    "type": "object",
                                    "properties": {
                                            "p1": { "type": "object", "properties": { "x": { "type": "number" }, "y": { "type": "number" } }, "required": ["x", "y"] },
                                            "p2": { "type": "object", "properties": { "x": { "type": "number" }, "y": { "type": "number" } }, "required": ["x", "y"] },
                                            "known_value": { "type": "number" },
                                            "unit": { "type": "string", "enum": ["pt", "in", "mm", "cm", "m", "ft"] }
                                    }
                            }
                    },
                    "required": ["input", "output", "points"]
            }
    },
    {
            "name": "pdf_convert_pdfa",
            "description": "Prepare a PDF toward PDF/A-1b, PDF/A-2b, or PDF/A-3b compliance (strips forbidden active/script entries, re-encodes LZW, writes XMP pdfaid metadata, optionally attaches a real ICC OutputIntent) and report remaining blockers honestly.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": { "type": "string" },
                            "output": { "type": "string" },
                            "level": { "type": "string", "enum": ["1b", "2b", "3b"], "default": "1b" },
                            "icc_path": { "type": "string" },
                            "output_condition": { "type": "string" },
                            "embed_fonts": { "type": "boolean", "default": false }
                    },
                    "required": ["input", "output"]
            }
    },
    {
            "name": "pdf_list_ink_strokes",
            "description": "List stored /Ink annotation strokes (with stroke references and pressure values) in a PDF.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "path": { "type": "string" }
                    },
                    "required": ["path"]
            }
    },
    {
            "name": "pdf_edit_ink",
            "description": "Add and/or erase /Ink annotation strokes (with pen pressure, width, and RGB color) in a single save pass.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "input": { "type": "string" },
                            "output": { "type": "string" },
                            "erase": {
                                    "type": "array",
                                    "description": "Array of { page, annot_index, stroke_index } objects to erase."
                            },
                            "add": {
                                    "type": "array",
                                    "description": "Array of { page, points: [{ x, y, pressure }], width, color: { r, g, b } } strokes to add."
                            }
                    },
                    "required": ["input", "output"]
            }
    },
    {
            "name": "pdf_extract_citation",
            "description": "Extract offline bibliographic metadata (title, authors, year, DOI, arXiv ID) and formatted BibTeX, APA, IEEE, and Markdown citations from a PDF.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "path": { "type": "string" },
                            "style": { "type": "string", "enum": ["all", "bibtex", "apa", "ieee", "markdown"], "default": "all" }
                    },
                    "required": ["path"]
            }
    },
    {
            "name": "pdf_find_quotes",
            "description": "Find ranked supporting quotes with page numbers and inline citations across local PDF files or a folder for a claim.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "claim": { "type": "string" },
                            "paths": { "type": "array", "items": { "type": "string" } },
                            "dir": { "type": "string" },
                            "recursive": { "type": "boolean", "default": true },
                            "max_results": { "type": "integer", "minimum": 1, "maximum": 100, "default": 10 }
                    },
                    "required": ["claim"]
            }
    },
    {
            "name": "pdf_export_bibtex",
            "description": "Export a deduplicated BibTeX library from one or more local PDF files or a folder completely offline.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "paths": { "type": "array", "items": { "type": "string" } },
                            "dir": { "type": "string" },
                            "recursive": { "type": "boolean", "default": true }
                    }
            }
    },
    {
            "name": "pdf_search",
            "description": "Search for text across all pages of a PDF.",
            "inputSchema": {
                    "type": "object",
                    "properties": {
                            "path": {
                                    "type": "string"
                            },
                            "query": {
                                    "type": "string"
                            }
                    },
                    "required": [
                            "path",
                            "query"
                    ]
            }
    }
        ])
}

fn to_pretty_json<T: serde::Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string_pretty(value).map_err(|e| format!("Failed to serialize MCP result: {e}"))
}

/// Normalized rectangle argument with per-tool defaults.
fn rect_arg(args: &Value, x: f32, y: f32, width: f32, height: f32) -> NormalizedRect {
    NormalizedRect {
        x: args.get("x").and_then(Value::as_f64).unwrap_or(x as f64) as f32,
        y: args.get("y").and_then(Value::as_f64).unwrap_or(y as f64) as f32,
        width: args
            .get("width")
            .and_then(Value::as_f64)
            .unwrap_or(width as f64) as f32,
        height: args
            .get("height")
            .and_then(Value::as_f64)
            .unwrap_or(height as f64) as f32,
    }
}

/// RRGGBB color argument with a per-tool default.
fn color_arg(args: &Value, default: &str) -> Result<RgbColor, String> {
    parse_color(args.get("color").and_then(Value::as_str).unwrap_or(default))
}

fn parse_color(hex: &str) -> Result<RgbColor, String> {
    let digits = hex.trim().trim_start_matches('#');
    match u32::from_str_radix(digits, 16) {
        Ok(v) if digits.len() == 6 => {
            let channel = |shift: u32| (v >> shift & 0xFF) as f32 / 255.0;
            Ok(RgbColor {
                r: channel(16),
                g: channel(8),
                b: channel(0),
            })
        }
        _ => Err(format!("Invalid color '{hex}', expected RRGGBB")),
    }
}

fn dispatch_tool(name: &str, args: &Value, policy: &McpSecurityPolicy) -> Result<Value, String> {
    let has_output = args
        .get("output")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let read_only_ocr = name == "pdf_ocr" && !has_output;
    if !read_only_ocr && !policy.is_tool_allowed(name) {
        return Err(format!(
            "Access denied: tool '{name}' is disabled in --read-only mode"
        ));
    }

    let get_str = |key: &str| -> Result<String, String> {
        args.get(key)
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .ok_or_else(|| format!("Missing required string argument '{key}'"))
    };

    match name {
        "pdf_inspect" => {
            let path = policy.check_read_path(&get_str("path")?)?;
            let meta = inspect_pdf(&path).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&meta)? }]))
        }
        "pdf_extract_text" => {
            let path = policy.check_read_path(&get_str("path")?)?;
            let pages = match args.get("pages").and_then(Value::as_str) {
                Some(spec) if !spec.trim().is_empty() => {
                    let meta = inspect_pdf(&path).map_err(|e| e.to_string())?;
                    Some(parse_page_ranges(spec, meta.page_count).map_err(|e| e.to_string())?)
                }
                _ => None,
            };
            let text = extract_text(&path, pages.as_deref()).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": text }]))
        }
        "pdf_render_page" => {
            let path = policy.check_read_path(&get_str("path")?)?;
            let page = args
                .get("page")
                .and_then(Value::as_u64)
                .ok_or_else(|| "Missing required integer argument 'page'".to_string())?
                as u32;
            let scale = args.get("scale").and_then(Value::as_f64).unwrap_or(1.25) as f32;
            let rendered = render_page_png(&path, page, scale).map_err(|e| e.to_string())?;
            Ok(json!([{
                "type": "image",
                "data": STANDARD.encode(&rendered.png_bytes),
                "mimeType": "image/png"
            }]))
        }
        "pdf_merge" => {
            let raw_inputs = args
                .get("inputs")
                .and_then(Value::as_array)
                .ok_or_else(|| "Missing array argument 'inputs'".to_string())?;
            let mut inputs = Vec::with_capacity(raw_inputs.len());
            for item in raw_inputs {
                let s = item
                    .as_str()
                    .ok_or_else(|| "Every entry in 'inputs' must be a string path".to_string())?;
                inputs.push(policy.check_read_path(s)?);
            }
            let output = policy.check_write_file(&get_str("output")?)?;
            let count = merge_pdfs(&inputs, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Merged {count} pages into {}", output.display()) }]),
            )
        }
        "pdf_split" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let pages = get_str("pages")?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let count = split_pdf(&input, &pages, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Extracted {count} pages into {}", output.display()) }]),
            )
        }
        "pdf_burst" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let pages_per_chunk = args
                .get("pages_per_chunk")
                .and_then(Value::as_u64)
                .unwrap_or(1) as u32;
            let output_dir = policy.check_write_dir(&get_str("output_dir")?)?;
            let parts =
                burst_pdf(&input, pages_per_chunk, &output_dir).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&parts)? }]))
        }
        "pdf_split_bookmarks" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let max_depth = args.get("max_depth").and_then(Value::as_u64).unwrap_or(0) as u32;
            let output_dir = policy.check_write_dir(&get_str("output_dir")?)?;
            let parts = split_pdf_by_bookmarks(&input, max_depth, &output_dir)
                .map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&parts)? }]))
        }
        "pdf_compress" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let preset = match args
                .get("preset")
                .and_then(Value::as_str)
                .unwrap_or("balanced")
            {
                "light" => CompressPreset::Light,
                "extreme" => CompressPreset::Extreme,
                _ => CompressPreset::Balanced,
            };
            let report = compress_pdf(&input, CompressOptions::from_preset(preset), &output)
                .map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&report)? }]))
        }
        "pdf_from_images" => {
            let raw_images = args
                .get("images")
                .and_then(Value::as_array)
                .ok_or_else(|| "Missing array argument 'images'".to_string())?;
            let mut images = Vec::with_capacity(raw_images.len());
            for item in raw_images {
                let s = item
                    .as_str()
                    .ok_or_else(|| "Every entry in 'images' must be a string path".to_string())?;
                images.push(policy.check_read_path(s)?);
            }
            let output = policy.check_write_file(&get_str("output")?)?;
            let count = images_to_pdf(&images, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Created {count}-page PDF at {}", output.display()) }]),
            )
        }
        "pdf_export_docx" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let pages = export_to_docx(&input, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Exported {pages} pages to DOCX at {}", output.display()) }]),
            )
        }
        "pdf_export_md" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let pages = export_to_markdown(&input, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Exported {pages} pages to Markdown at {}", output.display()) }]),
            )
        }
        "pdf_export_html" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let pages = export_to_html(&input, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Exported {pages} pages to HTML at {}", output.display()) }]),
            )
        }
        "pdf_extract_tables" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let meta = inspect_pdf(&input).map_err(|e| e.to_string())?;
            let selected = match args.get("pages").and_then(Value::as_str) {
                Some(spec) if !spec.trim().is_empty() => {
                    Some(parse_page_ranges(spec, meta.page_count).map_err(|e| e.to_string())?)
                }
                _ => None,
            };
            let tables = extract_tables(&input, selected.as_deref()).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": serde_json::to_string_pretty(&tables).unwrap_or_default() }]),
            )
        }
        "pdf_export_tables" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let fmt = args
                .get("format")
                .and_then(Value::as_str)
                .unwrap_or("csv")
                .trim()
                .to_ascii_lowercase();
            let meta = inspect_pdf(&input).map_err(|e| e.to_string())?;
            let selected = match args.get("pages").and_then(Value::as_str) {
                Some(spec) if !spec.trim().is_empty() => {
                    Some(parse_page_ranges(spec, meta.page_count).map_err(|e| e.to_string())?)
                }
                _ => None,
            };
            let count = match fmt.as_str() {
                "csv" => export_tables_to_csv(&input, selected.as_deref(), &output),
                "xlsx" | "excel" => export_tables_to_xlsx(&input, selected.as_deref(), &output),
                _ => {
                    return Err(format!("Unknown format '{fmt}'. Expected 'csv' or 'xlsx'."));
                }
            }
            .map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Exported {count} table(s) as {fmt} -> {}", output.display()) }]),
            )
        }
        "pdf_preflight" => {
            let path = policy.check_read_path(&get_str("path")?)?;
            let profile_name = args
                .get("profile")
                .and_then(Value::as_str)
                .unwrap_or("standard");
            let profile = PreflightProfile::from_name(profile_name).ok_or_else(|| {
                format!(
                    "Unknown preflight profile '{profile_name}'. Expected: standard, screen, print-300dpi, pdfa-1b, pdfa-2b, or pdfa-3b"
                )
            })?;
            let report = preflight_audit_with_profile(&path, profile).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&report)? }]))
        }
        "pdf_validate_pdfa" => {
            let path = policy.check_read_path(&get_str("path")?)?;
            let level_name = args.get("level").and_then(Value::as_str).unwrap_or("1b");
            let level = PdfALevel::from_name(level_name).ok_or_else(|| {
                format!("Unknown PDF/A level '{level_name}'. Expected: 1b, 2b, or 3b")
            })?;
            let report = validate_pdfa(&path, level).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&report)? }]))
        }
        "pdf_bookmarks" => {
            let path = policy.check_read_path(&get_str("path")?)?;
            let items = list_bookmarks(&path).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&items)? }]))
        }
        "pdf_add_bookmark" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let title = get_str("title")?;
            let page = args.get("page").and_then(Value::as_u64).unwrap_or(1) as u32;
            let depth = args.get("depth").and_then(Value::as_u64).unwrap_or(0) as u32;
            let total =
                add_bookmark(&input, &title, page, depth, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Added bookmark '{title}' -> page {page} ({total} total) -> {}", output.display()) }]),
            )
        }
        "pdf_delete_bookmark" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let index = args
                .get("index")
                .and_then(Value::as_u64)
                .ok_or_else(|| "Missing integer argument 'index'".to_string())?
                as usize;
            let total = delete_bookmark(&input, index, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Deleted bookmark #{index} ({total} remaining) -> {}", output.display()) }]),
            )
        }
        "pdf_add_form_field" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let name = get_str("name")?;
            let page = args.get("page").and_then(Value::as_u64).unwrap_or(1) as u32;
            let kind_str = args.get("kind").and_then(Value::as_str).unwrap_or("text");
            let kind = FormFieldKind::from_name(kind_str).ok_or_else(|| {
                format!(
                    "Unknown field kind '{kind_str}'. Expected: text, checkbox, radio, or dropdown"
                )
            })?;
            let options: Vec<String> = args
                .get("options")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let field = NewFormField {
                page_number: page,
                name: name.clone(),
                kind,
                rect: NormalizedRect {
                    x: args.get("x").and_then(Value::as_f64).unwrap_or(0.1) as f32,
                    y: args.get("y").and_then(Value::as_f64).unwrap_or(0.1) as f32,
                    width: args.get("width").and_then(Value::as_f64).unwrap_or(0.3) as f32,
                    height: args.get("height").and_then(Value::as_f64).unwrap_or(0.045) as f32,
                },
                default_value: args
                    .get("value")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                options,
                multiline: args
                    .get("multiline")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                read_only: args
                    .get("read_only")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                font_size: args
                    .get("font_size")
                    .and_then(Value::as_f64)
                    .map(|v| v as f32),
            };
            add_form_field(&input, &field, &output).map_err(|e| e.to_string())?;
            Ok(json!([{
                "type": "text",
                "text": format!("Added {kind_str} field '{name}' on page {page} -> {}", output.display())
            }]))
        }
        "pdf_flatten" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let count = flatten_pdf(&input, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Flattened {count} annotation(s)/form field(s) -> {}", output.display()) }]),
            )
        }
        "pdf_resize_pages" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let size = args.get("size").and_then(Value::as_str).unwrap_or("a4");
            let (w, h) = if let Some(preset) = PageSizePreset::from_name(size) {
                preset.points()
            } else {
                let norm = size.trim().to_ascii_lowercase();
                let (ws, hs) = norm
                    .split_once('x')
                    .ok_or_else(|| format!("Unknown page size '{size}'. Use a3, a4, a5, letter, legal, tabloid, or WxH points."))?;
                let w = ws
                    .trim()
                    .parse::<f32>()
                    .map_err(|_| format!("Invalid width in '{size}'"))?;
                let h = hs
                    .trim()
                    .parse::<f32>()
                    .map_err(|_| format!("Invalid height in '{size}'"))?;
                (w, h)
            };
            let meta = inspect_pdf(&input).map_err(|e| e.to_string())?;
            let selected = match args.get("pages").and_then(Value::as_str) {
                Some(spec) if !spec.trim().is_empty() => {
                    Some(parse_page_ranges(spec, meta.page_count).map_err(|e| e.to_string())?)
                }
                _ => None,
            };
            let scale_content = args
                .get("scale_content")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let count = resize_pages(&input, selected.as_deref(), w, h, scale_content, &output)
                .map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Resized {count} page(s) to {w:.2}x{h:.2} pt -> {}", output.display()) }]),
            )
        }
        "pdf_redact_pattern" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let mut presets = Vec::new();
            if let Some(arr) = args.get("presets").and_then(Value::as_array) {
                for item in arr {
                    let raw = item
                        .as_str()
                        .ok_or_else(|| "Each item in 'presets' must be a string".to_string())?;
                    let preset = RedactPreset::from_name(raw).ok_or_else(|| {
                        format!(
                            "Unknown redaction preset '{raw}'. Expected: email, phone, credit-card, ssn, ipv4"
                        )
                    })?;
                    presets.push(preset);
                }
            }
            let mut terms = Vec::new();
            if let Some(arr) = args.get("terms").and_then(Value::as_array) {
                for item in arr {
                    let s = item
                        .as_str()
                        .ok_or_else(|| "Each item in 'terms' must be a string".to_string())?;
                    terms.push(s.to_string());
                }
            }
            let case_sensitive = args
                .get("case_sensitive")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let target_pages = match args.get("pages").and_then(Value::as_str) {
                Some(spec) => {
                    let meta = inspect_pdf(&input).map_err(|e| e.to_string())?;
                    Some(parse_page_ranges(spec, meta.page_count).map_err(|e| e.to_string())?)
                }
                None => None,
            };
            let report = redact_text_patterns(
                &input,
                &presets,
                &terms,
                case_sensitive,
                target_pages.as_deref(),
                &output,
            )
            .map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&report)? }]))
        }
        "pdf_list_forms" => {
            let path = policy.check_read_path(&get_str("path")?)?;
            let fields = list_form_fields(&path).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&fields)? }]))
        }
        "pdf_fill_forms" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let obj = args
                .get("values")
                .and_then(Value::as_object)
                .ok_or_else(|| "Missing object argument 'values'".to_string())?;
            let mut map = HashMap::new();
            for (k, v) in obj {
                if let Some(s) = v.as_str() {
                    map.insert(k.clone(), s.to_string());
                } else {
                    map.insert(k.clone(), v.to_string());
                }
            }
            let updated = fill_form_fields(&input, &map, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Updated {updated} form field(s) into {}", output.display()) }]),
            )
        }
        "pdf_crop" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let margins = CropMargins {
                top: args.get("top").and_then(Value::as_f64).unwrap_or(0.05) as f32,
                bottom: args.get("bottom").and_then(Value::as_f64).unwrap_or(0.05) as f32,
                left: args.get("left").and_then(Value::as_f64).unwrap_or(0.05) as f32,
                right: args.get("right").and_then(Value::as_f64).unwrap_or(0.05) as f32,
            };
            let pages = match args.get("pages").and_then(Value::as_str) {
                Some(spec) if !spec.trim().is_empty() => {
                    let meta = inspect_pdf(&input).map_err(|e| e.to_string())?;
                    Some(parse_page_ranges(spec, meta.page_count).map_err(|e| e.to_string())?)
                }
                _ => None,
            };
            let cropped = crop_pages(&input, margins, pages.as_deref(), &output)
                .map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Cropped {cropped} page(s) into {}", output.display()) }]),
            )
        }
        "pdf_bates" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let cfg = HeaderFooterConfig {
                header_text: args
                    .get("header")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                footer_text: args
                    .get("footer")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                include_page_numbers: args
                    .get("page_numbers")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                bates_prefix: args
                    .get("prefix")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                bates_start: args.get("start").and_then(Value::as_u64).unwrap_or(1) as u32,
                font_size: args.get("font_size").and_then(Value::as_f64).unwrap_or(9.0) as f32,
            };
            let count =
                add_header_footer_bates(&input, &cfg, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Applied headers/footers/Bates to {count} page(s) -> {}", output.display()) }]),
            )
        }
        "pdf_sanitize" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let report = sanitize_pdf_deep(&input, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": serde_json::to_string_pretty(&report).unwrap_or_default() }]),
            )
        }
        "pdf_compare_all" => {
            let a = policy.check_read_path(&get_str("a")?)?;
            let b = policy.check_read_path(&get_str("b")?)?;
            let report = compare_pdfs_all_pages(&a, &b).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": serde_json::to_string_pretty(&report).unwrap_or_default() }]),
            )
        }
        "pdf_ocr" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = match args.get("output").and_then(Value::as_str) {
                Some(raw) if !raw.trim().is_empty() => Some(policy.check_write_file(raw)?),
                _ => None,
            };
            let pages = match args.get("pages").and_then(Value::as_str) {
                Some(spec) if !spec.trim().is_empty() => {
                    let meta = inspect_pdf(&input).map_err(|e| e.to_string())?;
                    Some(parse_page_ranges(spec, meta.page_count).map_err(|e| e.to_string())?)
                }
                _ => None,
            };
            let lang = args.get("lang").and_then(Value::as_str).unwrap_or("auto");
            let dpi = args.get("dpi").and_then(Value::as_u64).unwrap_or(220) as u32;
            let engine = args.get("engine").and_then(Value::as_str).unwrap_or("auto");
            let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);
            let models_dir = args
                .get("models_dir")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from);
            let opts = OcrRunOptions {
                pages: pages.as_deref(),
                lang,
                dpi,
                engine,
                force,
                models_dir: models_dir.as_deref(),
                detect_orientation: args
                    .get("detect_orientation")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            };
            let res = ocr_pdf_with_options(&input, output.as_deref(), &opts)
                .map_err(|e| e.to_string())?;
            if let Some(min_conf) = args.get("min_confidence").and_then(Value::as_f64) {
                let threshold = min_conf as f32;
                let payload = json!({
                    "ocr": res,
                    "confidence_summary": ocr_confidence_summary(&res, threshold),
                    "suspects": extract_ocr_suspects(&res, threshold),
                });
                Ok(json!([{ "type": "text", "text": to_pretty_json(&payload)? }]))
            } else {
                Ok(json!([{ "type": "text", "text": to_pretty_json(&res)? }]))
            }
        }
        "pdf_compare" => {
            let a = policy.check_read_path(&get_str("a")?)?;
            let b = policy.check_read_path(&get_str("b")?)?;
            let page = args.get("page").and_then(Value::as_u64).unwrap_or(1) as u32;
            let report = compare_pdfs(&a, &b, page).map_err(|e| e.to_string())?;
            let meta = json!({
                "page_number": report.page_number,
                "pages_a": report.pages_a,
                "pages_b": report.pages_b,
                "diff_pixel_percent": report.diff_pixel_percent,
                "added_lines": report.added_lines,
                "removed_lines": report.removed_lines
            });
            Ok(json!([
                { "type": "text", "text": to_pretty_json(&meta)? },
                {
                    "type": "image",
                    "data": STANDARD.encode(&report.diff_png_bytes),
                    "mimeType": "image/png"
                }
            ]))
        }
        "pdf_summary" => {
            let path = policy.check_read_path(&get_str("path")?)?;
            let max_points = args.get("max_points").and_then(Value::as_u64).unwrap_or(5) as usize;
            let summary = summarize_pdf(&path, max_points).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&summary)? }]))
        }
        "pdf_insert_blank" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let after = args.get("after").and_then(Value::as_u64).unwrap_or(0) as u32;
            let output = policy.check_write_file(&get_str("output")?)?;
            let total = insert_blank_page(&input, after, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Inserted blank page after page {after} (now {total} pages) -> {}", output.display()) }]),
            )
        }
        "pdf_insert_image" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let image = policy.check_read_path(&get_str("image")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let page = args.get("page").and_then(Value::as_u64).unwrap_or(1) as u32;
            let rect = NormalizedRect {
                x: args.get("x").and_then(Value::as_f64).unwrap_or(0.1) as f32,
                y: args.get("y").and_then(Value::as_f64).unwrap_or(0.1) as f32,
                width: args.get("width").and_then(Value::as_f64).unwrap_or(0.35) as f32,
                height: args.get("height").and_then(Value::as_f64).unwrap_or(0.25) as f32,
            };
            insert_image_on_page(&input, page, &image, rect, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Inserted image on page {page} -> {}", output.display()) }]),
            )
        }

        "pdf_word_to_pdf" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let pages = docx_to_pdf(&input, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Converted Word document ({pages} pages) -> {}", output.display()) }]),
            )
        }
        "pdf_template" => {
            let kind = crate::parse_template_kind(&get_str("kind")?)?;
            let lang = args.get("lang").and_then(Value::as_str).unwrap_or("en");
            let output = policy.check_write_file(&get_str("output")?)?;
            create_template_pdf_localized(kind, &output, lang).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Created template ({lang}) -> {}", output.display()) }]),
            )
        }
        "pdf_redact" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let page = args.get("page").and_then(Value::as_u64).unwrap_or(1) as u32;
            add_redact_rect(&input, page, rect_arg(args, 0.1, 0.1, 0.3, 0.1), &output)
                .map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Redacted region on page {page} -> {}", output.display()) }]),
            )
        }
        "pdf_stamp" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let page = args.get("page").and_then(Value::as_u64).unwrap_or(1) as u32;
            let label = get_str("label")?;
            add_stamp(
                &input,
                page,
                &label,
                rect_arg(args, 0.62, 0.06, 0.32, 0.1),
                color_arg(args, "b91c1c")?,
                &output,
            )
            .map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Stamped '{label}' on page {page} -> {}", output.display()) }]),
            )
        }
        "pdf_reverse_pages" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let meta = inspect_pdf(&input).map_err(|e| e.to_string())?;
            let selected = match args.get("pages").and_then(Value::as_str) {
                Some(spec) if !spec.trim().is_empty() => {
                    Some(parse_page_ranges(spec, meta.page_count).map_err(|e| e.to_string())?)
                }
                _ => None,
            };
            let order = crate::reversed_page_order(meta.page_count, selected.as_deref());
            let count = crate::apply_page_order(&input, &order, &output)?;
            Ok(
                json!([{ "type": "text", "text": format!("Reversed pages ({count} pages) -> {}", output.display()) }]),
            )
        }
        "pdf_move_pages" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let meta = inspect_pdf(&input).map_err(|e| e.to_string())?;
            let selected = parse_page_ranges(&get_str("pages")?, meta.page_count)
                .map_err(|e| e.to_string())?;
            let to = args
                .get("to")
                .and_then(Value::as_u64)
                .ok_or_else(|| "Missing required integer argument 'to'".to_string())?
                as u32;
            let order = crate::moved_page_order(meta.page_count, &selected, to)?;
            let count = crate::apply_page_order(&input, &order, &output)?;
            Ok(
                json!([{ "type": "text", "text": format!("Moved {} page(s) before page {to} ({count} pages) -> {}", selected.len(), output.display()) }]),
            )
        }
        "pdf_comment" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let page = args.get("page").and_then(Value::as_u64).unwrap_or(1) as u32;
            add_sticky_note(
                &input,
                page,
                args.get("author")
                    .and_then(Value::as_str)
                    .unwrap_or("Paperbat"),
                &get_str("text")?,
                args.get("x").and_then(Value::as_f64).unwrap_or(0.08) as f32,
                args.get("y").and_then(Value::as_f64).unwrap_or(0.08) as f32,
                &output,
            )
            .map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Added comment on page {page} -> {}", output.display()) }]),
            )
        }
        "pdf_highlight" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let page = args.get("page").and_then(Value::as_u64).unwrap_or(1) as u32;
            add_highlight_rect(
                &input,
                page,
                rect_arg(args, 0.1, 0.1, 0.3, 0.1),
                color_arg(args, "fde047")?,
                &output,
            )
            .map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Highlighted region on page {page} -> {}", output.display()) }]),
            )
        }
        "pdf_add_text" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let page = args.get("page").and_then(Value::as_u64).unwrap_or(1) as u32;
            add_text_annotation(
                &input,
                page,
                &get_str("text")?,
                args.get("x").and_then(Value::as_f64).unwrap_or(0.1) as f32,
                args.get("y").and_then(Value::as_f64).unwrap_or(0.1) as f32,
                args.get("size").and_then(Value::as_f64).unwrap_or(14.0) as f32,
                color_arg(args, "111827")?,
                &output,
            )
            .map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Added text on page {page} -> {}", output.display()) }]),
            )
        }
        "pdf_rotate" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let degrees = args
                .get("degrees")
                .and_then(Value::as_i64)
                .ok_or_else(|| "Missing required integer argument 'degrees'".to_string())?
                as i32;
            let pages = match args.get("pages").and_then(Value::as_str) {
                Some(spec) if !spec.trim().is_empty() => {
                    let meta = inspect_pdf(&input).map_err(|e| e.to_string())?;
                    Some(parse_page_ranges(spec, meta.page_count).map_err(|e| e.to_string())?)
                }
                _ => None,
            };
            let count = rotate_pages(&input, pages.as_deref(), degrees, &output)
                .map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Rotated {count} page(s) by {degrees} degrees -> {}", output.display()) }]),
            )
        }
        "pdf_insert_file" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let file = policy.check_read_path(&get_str("file")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let after = args.get("after").and_then(Value::as_u64).unwrap_or(0) as u32;
            let inserted = insert_file_pages_after(&input, &file, after, &output)
                .map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Inserted {inserted} page(s) -> {}", output.display()) }]),
            )
        }
        "pdf_sign" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let signature = policy.check_read_path(&get_str("signature")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let sig_bytes =
                read_file_bounded(&signature, MAX_AUX_FILE_BYTES.min(policy.max_file_bytes))?;
            let target_pages = match args.get("pages").and_then(Value::as_str) {
                Some(spec) if spec.trim().eq_ignore_ascii_case("all") => {
                    let meta = inspect_pdf(&input).map_err(|e| e.to_string())?;
                    (1..=meta.page_count).collect::<Vec<_>>()
                }
                Some(spec) if !spec.trim().is_empty() => {
                    let meta = inspect_pdf(&input).map_err(|e| e.to_string())?;
                    parse_page_ranges(spec, meta.page_count).map_err(|e| e.to_string())?
                }
                _ => vec![args.get("page").and_then(Value::as_u64).unwrap_or(1) as u32],
            };
            stamp_signature_png_pages(
                &input,
                &target_pages,
                &sig_bytes,
                rect_arg(args, 0.6, 0.8, 0.25, 0.08),
                &output,
            )
            .map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Stamped signature on {} page(s) -> {}", target_pages.len(), output.display()) }]),
            )
        }
        "pdf_cut_signature" => {
            let image = policy.check_read_path(&get_str("image")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let ink = match args.get("ink").and_then(Value::as_str) {
                Some(hex) => Some(parse_color(hex)?),
                None => None,
            };
            let cut = extract_signature_image(
                &read_file_bounded(&image, MAX_AUX_FILE_BYTES.min(policy.max_file_bytes))?,
                &SignatureExtractOptions {
                    sensitivity: Some(
                        args.get("sensitivity")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.5) as f32,
                    ),
                    ink,
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
            std::fs::write(&output, &cut.png_bytes).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Cut out a {} x {} px signature -> {}", cut.width, cut.height, output.display()) }]),
            )
        }
        "pdf_sign_cert" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let id = policy.check_read_path(&get_str("id")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let identity = SigningIdentity::from_pkcs12_file(&id, &get_str("password")?)
                .map_err(|e| e.to_string())?;
            let options = CertSignOptions {
                page: args.get("page").and_then(Value::as_u64).unwrap_or(1) as u32,
                reason: args
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                location: args
                    .get("location")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                show_details: true,
                lock_document: args.get("lock").and_then(Value::as_bool).unwrap_or(false),
                time: Some(SigningTime::now(0)),
                ..Default::default()
            };
            let name = sign_pdf_with_certificate(&input, &identity, &options, &output)
                .map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Signed in field {name} -> {}", output.display()) }]),
            )
        }
        "pdf_signatures" => {
            let path = policy.check_read_path(&get_str("path")?)?;
            let sigs = inspect_signatures(&path).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&sigs)? }]))
        }
        "pdf_to_images" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output_dir = policy.check_write_dir(&get_str("output_dir")?)?;
            let format = match args.get("format").and_then(Value::as_str).unwrap_or("png") {
                "jpeg" | "jpg" => ImageExportFormat::Jpeg,
                _ => ImageExportFormat::Png,
            };
            let pages = match args.get("pages").and_then(Value::as_str) {
                Some(spec) if !spec.trim().is_empty() => {
                    let meta = inspect_pdf(&input).map_err(|e| e.to_string())?;
                    Some(parse_page_ranges(spec, meta.page_count).map_err(|e| e.to_string())?)
                }
                _ => None,
            };
            let written = export_pages_to_images(
                &input,
                &output_dir,
                format,
                args.get("dpi").and_then(Value::as_f64).unwrap_or(150.0) as f32,
                pages.as_deref(),
            )
            .map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Exported {} page images to {}", written.len(), output_dir.display()) }]),
            )
        }
        "pdf_protect" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let flag = |key: &str| args.get(key).and_then(Value::as_bool).unwrap_or(false);
            protect_pdf_with_permissions(
                &input,
                &get_str("password")?,
                None,
                &output,
                ProtectPermissions {
                    allow_printing: !flag("no_print"),
                    allow_high_quality_printing: !flag("no_high_quality_print"),
                    allow_copying: !flag("no_copy"),
                    allow_modifying: !flag("no_modify"),
                    allow_annotations: !flag("no_annotate"),
                    allow_form_filling: !flag("no_fill_forms"),
                    allow_document_assembly: !flag("no_assemble"),
                },
            )
            .map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Encrypted PDF with AES-256 -> {}", output.display()) }]),
            )
        }
        "pdf_unlock" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            unlock_pdf(&input, &get_str("password")?, &output).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": format!("Unlocked PDF -> {}", output.display()) }]))
        }
        "pdf_watermark" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let count = add_watermark(
                &input,
                &get_str("text")?,
                args.get("opacity").and_then(Value::as_f64).unwrap_or(0.22) as f32,
                args.get("size").and_then(Value::as_f64).unwrap_or(54.0) as f32,
                &output,
            )
            .map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Watermarked {count} pages -> {}", output.display()) }]),
            )
        }
        "pdf_index_build" => {
            let dir = policy.check_read_dir(&get_str("dir")?)?;
            let index = policy.check_write_file(&get_str("index")?)?;
            let recursive = args
                .get("recursive")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let report =
                build_or_update_search_index(&dir, &index, recursive).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&report)? }]))
        }
        "pdf_index_search" => {
            let index = policy.check_read_path(&get_str("index")?)?;
            let query = get_str("query")?;
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
            let hits = search_local_index(&index, &query, limit).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&hits)? }]))
        }
        "pdf_measure" | "pdf_annotate_measurement" => {
            let is_write = name == "pdf_annotate_measurement";
            let input = if is_write {
                policy.check_read_path(&get_str("input")?)?
            } else {
                policy.check_read_path(&get_str("path")?)?
            };
            let page = args.get("page").and_then(Value::as_u64).unwrap_or(1) as u32;
            let kind_str = args
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("distance");
            let kind = MeasurementKind::from_name(kind_str).ok_or_else(|| {
                format!(
                    "Unknown measurement kind '{kind_str}'. Expected: distance, perimeter, or area"
                )
            })?;
            let unit_str = args.get("unit").and_then(Value::as_str).unwrap_or("mm");
            let unit = MeasurementUnit::from_name(unit_str).ok_or_else(|| {
                format!("Unknown unit '{unit_str}'. Expected: pt, in, mm, cm, m, or ft")
            })?;
            let parse_obj_pt = |v: &Value| -> Result<NormPoint, String> {
                let x = v
                    .get("x")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| "Point missing numeric 'x'".to_string())?
                    as f32;
                let y = v
                    .get("y")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| "Point missing numeric 'y'".to_string())?
                    as f32;
                Ok(NormPoint { x, y })
            };
            let pts: Vec<NormPoint> = args
                .get("points")
                .and_then(Value::as_array)
                .ok_or_else(|| "Missing array argument 'points'".to_string())?
                .iter()
                .map(parse_obj_pt)
                .collect::<Result<_, _>>()?;
            let cal = if let Some(cobj) = args.get("calibration").and_then(Value::as_object) {
                let p1 = cobj
                    .get("p1")
                    .ok_or_else(|| "Calibration missing 'p1'".to_string())
                    .and_then(parse_obj_pt)?;
                let p2 = cobj
                    .get("p2")
                    .ok_or_else(|| "Calibration missing 'p2'".to_string())
                    .and_then(parse_obj_pt)?;
                let known = cobj
                    .get("known_value")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| "Calibration missing numeric 'known_value'".to_string())?;
                let cunit = match cobj.get("unit").and_then(Value::as_str) {
                    Some(u) => MeasurementUnit::from_name(u)
                        .ok_or_else(|| format!("Unknown calibration unit '{u}'"))?,
                    None => unit,
                };
                let meta = inspect_pdf(&input).map_err(|e| e.to_string())?;
                let info = meta
                    .pages
                    .iter()
                    .find(|p| p.page_number == page)
                    .ok_or_else(|| format!("Page {page} out of range"))?;
                Some(
                    calibrate_scale(info.width_pt, info.height_pt, p1, p2, known, cunit)
                        .map_err(|e| e.to_string())?,
                )
            } else {
                None
            };
            let res = if is_write {
                let output = policy.check_write_file(&get_str("output")?)?;
                annotate_measurement(&input, page, kind, &pts, unit, cal.as_ref(), &output)
                    .map_err(|e| e.to_string())?
            } else {
                measure_on_page(&input, page, kind, &pts, unit, cal.as_ref())
                    .map_err(|e| e.to_string())?
            };
            Ok(json!([{ "type": "text", "text": to_pretty_json(&res)? }]))
        }
        "pdf_convert_pdfa" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let level_name = args.get("level").and_then(Value::as_str).unwrap_or("1b");
            let level = PdfALevel::from_name(level_name).ok_or_else(|| {
                format!("Unknown PDF/A level '{level_name}'. Expected: 1b, 2b, or 3b")
            })?;
            let icc_bytes = match args.get("icc_path").and_then(Value::as_str) {
                Some(raw) if !raw.trim().is_empty() => {
                    let p = policy.check_read_path(raw)?;
                    Some(
                        read_file_bounded(&p, MAX_AUX_FILE_BYTES.min(policy.max_file_bytes))
                            .map_err(|e| format!("Failed to read ICC profile: {e}"))?,
                    )
                }
                _ => None,
            };
            let condition = args.get("output_condition").and_then(Value::as_str);
            let embed_fonts = args
                .get("embed_fonts")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let report = convert_to_pdfa_with_fonts(
                &input,
                level,
                icc_bytes.as_deref(),
                condition,
                embed_fonts,
                &output,
            )
            .map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&report)? }]))
        }
        "pdf_list_ink_strokes" => {
            let path = policy.check_read_path(&get_str("path")?)?;
            let strokes = list_ink_strokes(&path).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&strokes)? }]))
        }
        "pdf_edit_ink" => {
            let input = policy.check_read_path(&get_str("input")?)?;
            let output = policy.check_write_file(&get_str("output")?)?;
            let erase: Vec<InkStrokeRef> = match args.get("erase") {
                Some(v) => {
                    serde_json::from_value(v.clone()).map_err(|e| format!("Invalid erase: {e}"))?
                }
                None => Vec::new(),
            };
            let add: Vec<InkStroke> = match args.get("add") {
                Some(v) => {
                    serde_json::from_value(v.clone()).map_err(|e| format!("Invalid add: {e}"))?
                }
                None => Vec::new(),
            };
            if erase.is_empty() && add.is_empty() {
                return Err("Provide at least one stroke in 'erase' or 'add'".into());
            }
            edit_ink(&input, &erase, &add, &output).map_err(|e| e.to_string())?;
            Ok(json!([{
                "type": "text",
                "text": format!(
                    "Updated /Ink annotations (erased {}, added {}) -> {}",
                    erase.len(),
                    add.len(),
                    output.display()
                )
            }]))
        }
        "pdf_extract_citation" => {
            let path = policy.check_read_path(&get_str("path")?)?;
            let cit = extract_citation(&path).map_err(|e| e.to_string())?;
            let style = args.get("style").and_then(Value::as_str).unwrap_or("all");
            if style.eq_ignore_ascii_case("all") {
                Ok(json!([{ "type": "text", "text": to_pretty_json(&cit)? }]))
            } else {
                let parsed = CitationStyle::from_name(style).ok_or_else(|| {
                    format!("Unknown citation style '{style}'. Expected: all, bibtex, apa, ieee, or markdown")
                })?;
                Ok(json!([{ "type": "text", "text": cit.format_style(parsed) }]))
            }
        }
        "pdf_find_quotes" => {
            let claim = get_str("claim")?;
            let max_results = args
                .get("max_results")
                .and_then(Value::as_u64)
                .unwrap_or(10) as usize;
            let mut paths = Vec::new();
            if let Some(arr) = args.get("paths").and_then(Value::as_array) {
                for v in arr {
                    if let Some(raw) = v.as_str() {
                        paths.push(policy.check_read_path(raw)?);
                    }
                }
            }
            if let Some(dir_raw) = args.get("dir").and_then(Value::as_str)
                && !dir_raw.trim().is_empty()
            {
                let dir = policy.check_read_dir(dir_raw)?;
                let recursive = args
                    .get("recursive")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                collect_mcp_pdfs(&dir, recursive, 0, 200, &mut paths);
            }
            if paths.is_empty() {
                return Err("Provide at least one path in 'paths' or a folder in 'dir'".into());
            }
            let quotes =
                find_supporting_quotes(&paths, &claim, max_results).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&quotes)? }]))
        }
        "pdf_export_bibtex" => {
            let mut paths = Vec::new();
            if let Some(arr) = args.get("paths").and_then(Value::as_array) {
                for v in arr {
                    if let Some(raw) = v.as_str() {
                        paths.push(policy.check_read_path(raw)?);
                    }
                }
            }
            if let Some(dir_raw) = args.get("dir").and_then(Value::as_str)
                && !dir_raw.trim().is_empty()
            {
                let dir = policy.check_read_dir(dir_raw)?;
                let recursive = args
                    .get("recursive")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                collect_mcp_pdfs(&dir, recursive, 0, 200, &mut paths);
            }
            if paths.is_empty() {
                return Err("Provide at least one path in 'paths' or a folder in 'dir'".into());
            }
            let bibtex = export_bibtex_library(&paths).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": bibtex }]))
        }
        "pdf_search" => {
            let path = policy.check_read_path(&get_str("path")?)?;
            let hits = search_text(&path, &get_str("query")?).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": to_pretty_json(&hits)? }]))
        }
        _ => Err(format!("Unknown tool: {name}")),
    }
}

fn collect_mcp_pdfs(
    dir: &Path,
    recursive: bool,
    depth: usize,
    max_files: usize,
    out: &mut Vec<PathBuf>,
) {
    if depth > 16 || out.len() >= max_files {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    items.sort();
    for path in items {
        if out.len() >= max_files {
            break;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() && recursive {
            collect_mcp_pdfs(&path, true, depth + 1, max_files, out);
        } else if meta.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            out.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdf_core::create_sample_pdf;

    #[test]
    fn mcp_security_policy_blocks_escape_and_read_only_writes() {
        let base = std::env::temp_dir().join(format!("paperbat-sec-{}", std::process::id()));
        let allowed = base.join("allowed");
        let outside = base.join("outside");
        std::fs::create_dir_all(&allowed).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let inside_pdf = allowed.join("ok.pdf");
        let outside_pdf = outside.join("secret.pdf");
        create_sample_pdf(&inside_pdf, 1).unwrap();
        create_sample_pdf(&outside_pdf, 1).unwrap();

        let policy =
            McpSecurityPolicy::new(vec![allowed.clone()], vec![allowed.clone()], false, 10)
                .unwrap();

        // Inside root succeeds
        assert!(policy.check_read_path(inside_pdf.to_str().unwrap()).is_ok());
        // Outside root is blocked
        let err = policy
            .check_read_path(outside_pdf.to_str().unwrap())
            .unwrap_err();
        assert!(err.contains("Access denied"));

        // Parent traversal in write path is blocked
        let traversal = allowed.join("..").join("outside").join("evil.pdf");
        assert!(
            policy
                .check_write_file(traversal.to_str().unwrap())
                .is_err()
        );

        // Outside write path is blocked
        assert!(
            policy
                .check_write_file(outside.join("out.pdf").to_str().unwrap())
                .is_err()
        );
        // Inside write path succeeds
        assert!(
            policy
                .check_write_file(allowed.join("out.pdf").to_str().unwrap())
                .is_ok()
        );

        // Read-only mode hides and blocks mutating tools
        let ro = McpSecurityPolicy::new(vec![allowed.clone()], vec![], true, 10).unwrap();
        let ro_tools = filtered_tool_definitions(&ro);
        assert_eq!(ro_tools.as_array().unwrap().len(), READ_ONLY_TOOLS.len());
        let ro_err = dispatch_tool(
            "pdf_merge",
            &json!({ "inputs": [], "output": "x.pdf" }),
            &ro,
        )
        .unwrap_err();
        assert!(ro_err.contains("--read-only"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mcp_new_tools_dispatch_and_read_only_filter() {
        let base = std::env::temp_dir().join(format!("paperbat-mcp-new-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let policy = McpSecurityPolicy::new(vec![], vec![], false, 10).unwrap();
        let defs = tool_definitions();
        let names: Vec<&str> = defs
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        assert_eq!(names.len(), 64);
        for expected in [
            "pdf_word_to_pdf",
            "pdf_template",
            "pdf_redact",
            "pdf_redact_pattern",
            "pdf_add_form_field",
            "pdf_flatten",
            "pdf_resize_pages",
            "pdf_compare_all",
            "pdf_extract_tables",
            "pdf_export_tables",
            "pdf_validate_pdfa",
            "pdf_convert_pdfa",
            "pdf_list_ink_strokes",
            "pdf_edit_ink",
            "pdf_index_build",
            "pdf_index_search",
            "pdf_measure",
            "pdf_annotate_measurement",
            "pdf_add_bookmark",
            "pdf_delete_bookmark",
            "pdf_protect",
            "pdf_extract_citation",
            "pdf_find_quotes",
            "pdf_export_bibtex",
            "pdf_search",
        ] {
            assert!(names.contains(&expected), "missing {expected}");
        }

        let template = base.join("invoice-ar.pdf");
        let out = dispatch_tool(
            "pdf_template",
            &json!({ "kind": "invoice", "lang": "ar", "output": template.to_str().unwrap() }),
            &policy,
        )
        .unwrap();
        assert!(
            out[0]["text"]
                .as_str()
                .unwrap()
                .contains("Created template")
        );
        assert!(template.is_file());

        let moved = base.join("moved.pdf");
        dispatch_tool(
            "pdf_move_pages",
            &json!({ "input": template.to_str().unwrap(), "pages": "1", "to": 1, "output": moved.to_str().unwrap() }),
            &policy,
        )
        .unwrap();
        assert!(moved.is_file());

        let ro = McpSecurityPolicy::new(vec![], vec![], true, 10).unwrap();
        assert!(dispatch_tool("pdf_redact", &json!({}), &ro).is_err());
        assert!(dispatch_tool("pdf_redact_pattern", &json!({}), &ro).is_err());
        assert!(dispatch_tool("pdf_add_form_field", &json!({}), &ro).is_err());
        assert!(dispatch_tool("pdf_flatten", &json!({}), &ro).is_err());
        assert!(dispatch_tool("pdf_resize_pages", &json!({}), &ro).is_err());
        assert!(dispatch_tool("pdf_export_tables", &json!({}), &ro).is_err());
        assert!(dispatch_tool("pdf_index_build", &json!({}), &ro).is_err());
        assert!(dispatch_tool("pdf_annotate_measurement", &json!({}), &ro).is_err());
        assert!(dispatch_tool("pdf_convert_pdfa", &json!({}), &ro).is_err());
        assert!(dispatch_tool("pdf_edit_ink", &json!({}), &ro).is_err());
        assert!(dispatch_tool("pdf_add_bookmark", &json!({}), &ro).is_err());
        assert!(dispatch_tool("pdf_delete_bookmark", &json!({}), &ro).is_err());
        assert!(
            dispatch_tool(
                "pdf_validate_pdfa",
                &json!({ "path": template.to_str().unwrap(), "level": "1b" }),
                &ro
            )
            .is_ok()
        );
        // Round-trip /Ink add -> list (read-only allowed) -> erase.
        let inked = base.join("inked.pdf");
        dispatch_tool(
            "pdf_edit_ink",
            &json!({
                "input": template.to_str().unwrap(),
                "output": inked.to_str().unwrap(),
                "add": [{
                    "page": 1,
                    "points": [
                        { "x": 0.1, "y": 0.2, "pressure": 0.4 },
                        { "x": 0.3, "y": 0.4, "pressure": 0.8 }
                    ],
                    "width": 2.5,
                    "color": { "r": 0.0, "g": 0.2, "b": 0.8 }
                }]
            }),
            &policy,
        )
        .unwrap();
        let listed = dispatch_tool(
            "pdf_list_ink_strokes",
            &json!({ "path": inked.to_str().unwrap() }),
            &ro,
        )
        .unwrap();
        let strokes: Vec<Value> =
            serde_json::from_str(listed[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(strokes.len(), 1);
        let erased = base.join("erased.pdf");
        dispatch_tool(
            "pdf_edit_ink",
            &json!({
                "input": inked.to_str().unwrap(),
                "output": erased.to_str().unwrap(),
                "erase": [strokes[0]["at"].clone()]
            }),
            &policy,
        )
        .unwrap();
        let after = dispatch_tool(
            "pdf_list_ink_strokes",
            &json!({ "path": erased.to_str().unwrap() }),
            &ro,
        )
        .unwrap();
        let remaining: Vec<Value> =
            serde_json::from_str(after[0]["text"].as_str().unwrap()).unwrap();
        assert!(remaining.is_empty());
        assert!(
            dispatch_tool(
                "pdf_search",
                &json!({ "path": template.to_str().unwrap(), "query": "x" }),
                &ro
            )
            .is_ok()
        );
        assert!(
            dispatch_tool(
                "pdf_extract_citation",
                &json!({ "path": template.to_str().unwrap() }),
                &ro
            )
            .is_ok()
        );
        assert!(
            dispatch_tool(
                "pdf_find_quotes",
                &json!({ "paths": [template.to_str().unwrap()], "claim": "invoice" }),
                &ro
            )
            .is_ok()
        );
        assert!(
            dispatch_tool(
                "pdf_export_bibtex",
                &json!({ "paths": [template.to_str().unwrap()] }),
                &ro
            )
            .is_ok()
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mcp_read_file_bounded_rejects_oversized_file() {
        let path = std::env::temp_dir().join(format!(
            "paperbat_mcp_bounded_test_{}.bin",
            std::process::id()
        ));
        std::fs::write(&path, vec![1u8; 64]).unwrap();
        assert_eq!(read_file_bounded(&path, 64).unwrap().len(), 64);
        assert!(read_file_bounded(&path, 32).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn mcp_bounded_line_reader_discards_oversized_frames_safely() {
        let stream = b"{\"ok\":1}\n0123456789ABCDEF0123456789ABCDEF\n{\"ok\":2}\n";
        let mut cursor = io::Cursor::new(&stream[..]);
        let mut buf = Vec::new();

        assert_eq!(
            read_bounded_line(&mut cursor, 16, &mut buf).unwrap(),
            Some(true)
        );
        assert_eq!(std::str::from_utf8(&buf).unwrap().trim(), "{\"ok\":1}");

        // Second line is 33 bytes (> 16) — must be cleanly drained without exceeding cap
        assert_eq!(
            read_bounded_line(&mut cursor, 16, &mut buf).unwrap(),
            Some(false)
        );
        assert!(buf.is_empty());

        // Subsequent normal frame still reads cleanly
        assert_eq!(
            read_bounded_line(&mut cursor, 16, &mut buf).unwrap(),
            Some(true)
        );
        assert_eq!(std::str::from_utf8(&buf).unwrap().trim(), "{\"ok\":2}");

        assert_eq!(read_bounded_line(&mut cursor, 16, &mut buf).unwrap(), None);
    }
}
