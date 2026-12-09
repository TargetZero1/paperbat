use base64::{Engine as _, engine::general_purpose::STANDARD};
use pdf_core::{
    CompressOptions, CompressPreset, CropMargins, HeaderFooterConfig, NormalizedRect,
    add_header_footer_bates, burst_pdf, compare_pdfs, compress_pdf, crop_pages, export_to_docx,
    export_to_html, export_to_markdown, extract_text, fill_form_fields, images_to_pdf,
    insert_blank_page, insert_image_on_page, inspect_pdf, list_bookmarks, list_form_fields,
    merge_pdfs, parse_page_ranges, preflight_audit, render_page_png, sanitize_metadata, split_pdf,
    summarize_pdf,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

/// Lightweight, zero-overhead JSON-RPC 2.0 Model Context Protocol (MCP) server over stdio.
/// Lets AI coding agents (Claude, Codex, Cursor, Antigravity) inspect, read, render, merge,
/// split, burst, compress, export, compare, audit, and transform local PDFs natively offline.
pub fn serve_stdio() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line in stdin.lock().lines() {
        let line = line?;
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
                "result": { "tools": tool_definitions() }
            }),
            "tools/call" => {
                let params = req.get("params").cloned().unwrap_or(Value::Null);
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match dispatch_tool(name, &args) {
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

fn tool_definitions() -> Value {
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
            "name": "pdf_preflight",
            "description": "Run a print & archival preflight audit checking fonts, image resolution, metadata, encryption, and page size consistency.",
            "inputSchema": {
                "type": "object",
                "properties": { "path": { "type": "string" } },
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
            "description": "Strip hidden /Info dictionary and XMP /Metadata streams for privacy hygiene.",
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
        }
    ])
}

fn dispatch_tool(name: &str, args: &Value) -> Result<Value, String> {
    let get_str = |key: &str| -> Result<String, String> {
        args.get(key)
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .ok_or_else(|| format!("Missing required string argument '{key}'"))
    };

    match name {
        "pdf_inspect" => {
            let path = PathBuf::from(get_str("path")?);
            let meta = inspect_pdf(&path).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": serde_json::to_string_pretty(&meta).unwrap() }]))
        }
        "pdf_extract_text" => {
            let path = PathBuf::from(get_str("path")?);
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
            let path = PathBuf::from(get_str("path")?);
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
            let inputs: Vec<PathBuf> = args
                .get("inputs")
                .and_then(Value::as_array)
                .ok_or_else(|| "Missing array argument 'inputs'".to_string())?
                .iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect();
            let output = PathBuf::from(get_str("output")?);
            let count = merge_pdfs(&inputs, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Merged {count} pages into {}", output.display()) }]),
            )
        }
        "pdf_split" => {
            let input = PathBuf::from(get_str("input")?);
            let pages = get_str("pages")?;
            let output = PathBuf::from(get_str("output")?);
            let count = split_pdf(&input, &pages, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Extracted {count} pages into {}", output.display()) }]),
            )
        }
        "pdf_burst" => {
            let input = PathBuf::from(get_str("input")?);
            let pages_per_chunk = args
                .get("pages_per_chunk")
                .and_then(Value::as_u64)
                .unwrap_or(1) as u32;
            let output_dir = PathBuf::from(get_str("output_dir")?);
            let parts =
                burst_pdf(&input, pages_per_chunk, &output_dir).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": serde_json::to_string_pretty(&parts).unwrap() }]))
        }
        "pdf_compress" => {
            let input = PathBuf::from(get_str("input")?);
            let output = PathBuf::from(get_str("output")?);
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
            Ok(json!([{ "type": "text", "text": serde_json::to_string_pretty(&report).unwrap() }]))
        }
        "pdf_from_images" => {
            let images: Vec<PathBuf> = args
                .get("images")
                .and_then(Value::as_array)
                .ok_or_else(|| "Missing array argument 'images'".to_string())?
                .iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect();
            let output = PathBuf::from(get_str("output")?);
            let count = images_to_pdf(&images, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Created {count}-page PDF at {}", output.display()) }]),
            )
        }
        "pdf_export_docx" => {
            let input = PathBuf::from(get_str("input")?);
            let output = PathBuf::from(get_str("output")?);
            let pages = export_to_docx(&input, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Exported {pages} pages to DOCX at {}", output.display()) }]),
            )
        }
        "pdf_export_md" => {
            let input = PathBuf::from(get_str("input")?);
            let output = PathBuf::from(get_str("output")?);
            let pages = export_to_markdown(&input, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Exported {pages} pages to Markdown at {}", output.display()) }]),
            )
        }
        "pdf_export_html" => {
            let input = PathBuf::from(get_str("input")?);
            let output = PathBuf::from(get_str("output")?);
            let pages = export_to_html(&input, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Exported {pages} pages to HTML at {}", output.display()) }]),
            )
        }
        "pdf_preflight" => {
            let path = PathBuf::from(get_str("path")?);
            let report = preflight_audit(&path).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": serde_json::to_string_pretty(&report).unwrap() }]))
        }
        "pdf_bookmarks" => {
            let path = PathBuf::from(get_str("path")?);
            let items = list_bookmarks(&path).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": serde_json::to_string_pretty(&items).unwrap() }]))
        }
        "pdf_list_forms" => {
            let path = PathBuf::from(get_str("path")?);
            let fields = list_form_fields(&path).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": serde_json::to_string_pretty(&fields).unwrap() }]))
        }
        "pdf_fill_forms" => {
            let input = PathBuf::from(get_str("input")?);
            let output = PathBuf::from(get_str("output")?);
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
            let input = PathBuf::from(get_str("input")?);
            let output = PathBuf::from(get_str("output")?);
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
            let input = PathBuf::from(get_str("input")?);
            let output = PathBuf::from(get_str("output")?);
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
            let input = PathBuf::from(get_str("input")?);
            let output = PathBuf::from(get_str("output")?);
            let stripped = sanitize_metadata(&input, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Stripped {stripped} metadata object(s) -> {}", output.display()) }]),
            )
        }
        "pdf_compare" => {
            let a = PathBuf::from(get_str("a")?);
            let b = PathBuf::from(get_str("b")?);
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
                { "type": "text", "text": serde_json::to_string_pretty(&meta).unwrap() },
                {
                    "type": "image",
                    "data": STANDARD.encode(&report.diff_png_bytes),
                    "mimeType": "image/png"
                }
            ]))
        }
        "pdf_summary" => {
            let path = PathBuf::from(get_str("path")?);
            let max_points = args.get("max_points").and_then(Value::as_u64).unwrap_or(5) as usize;
            let summary = summarize_pdf(&path, max_points).map_err(|e| e.to_string())?;
            Ok(json!([{ "type": "text", "text": serde_json::to_string_pretty(&summary).unwrap() }]))
        }
        "pdf_insert_blank" => {
            let input = PathBuf::from(get_str("input")?);
            let after = args.get("after").and_then(Value::as_u64).unwrap_or(0) as u32;
            let output = PathBuf::from(get_str("output")?);
            let total = insert_blank_page(&input, after, &output).map_err(|e| e.to_string())?;
            Ok(
                json!([{ "type": "text", "text": format!("Inserted blank page after page {after} (now {total} pages) -> {}", output.display()) }]),
            )
        }
        "pdf_insert_image" => {
            let input = PathBuf::from(get_str("input")?);
            let image = PathBuf::from(get_str("image")?);
            let output = PathBuf::from(get_str("output")?);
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
        _ => Err(format!("Unknown tool: {name}")),
    }
}
