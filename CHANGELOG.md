# Changelog

All notable changes to Paperbat are documented in this file.

## 1.1.0

### 100% Pure-Rust UI Rewrite & Security Hardening
- **Pure-Rust Leptos WASM Frontend (`apps/desktop/src-ui`, `#![forbid(unsafe_code)]`)**: Replaced the entire TypeScript/React/Node.js frontend with pure-Rust **Leptos 0.8 + Trunk** WebAssembly — zero TypeScript, zero Node.js, zero `node_modules`, keeping the exact Acrobat-grade visual design and all 34 tools.
- **`Ctrl+K` Command Palette**: Instant fuzzy-searchable launcher for every tool, view, and action.
- **Autosave & Crash Recovery**: Automatically saves active session tabs and offers one-click recovery after unexpected closure.
- **10-Language UI (`i18n`)**: English, Bahasa Indonesia, Español, Deutsch, Français, 日本語, 中文, Português, Русский, and Italiano.
- **Bespoke Origami-Bat Icon**: New app emblem across desktop icons, taskbar, System Tray, wordmarks, and social banner.
- **Hardened MCP Sandboxing & Release Security**:
  - Added `--read-root`, `--write-root`, `--read-only`, and `--max-file-mb` path-jail access gating to `paperbat mcp`.
  - Enforced workspace-wide `#![forbid(unsafe_code)]`, release `overflow-checks = true`, `lto = "fat"`, `strip = true`, `panic = "abort"`, strict zero-network Tauri CSP (`connect-src 'none'`), atomic `.pdf` saves, and session temp cleanup on exit.

## 1.0.0

Initial public release of **Paperbat** — a free, 100% offline Adobe Acrobat alternative built in pure Rust (`#![forbid(unsafe_code)]`), shipping as a native Desktop PDF Studio, single-binary CLI, and 22-tool MCP server.

### Highlights
- **Pure-Rust Engine (`crates/pdf-core`, `#![forbid(unsafe_code)]`)**:
  - CPU rasterization via `hayro 0.10` with embedded fonts and CMaps (`34.6 ms` for 150 DPI PNG).
  - True in-place PDF content-stream editing (`edit_in_place`): click existing text to edit, re-color, bold, move, or delete directly from the stream; Find & Replace; replace or delete embedded image XObjects.
  - Native PDF `/SMask` soft-mask transparency for drawn/typed signatures and inserted RGBA images.
  - PDF 2.0 AES-256 encryption & decryption, permanent black redaction, and `/Info` + XMP metadata sanitization.
  - Pure-Rust offline exporters: editable Word (`.docx` OOXML ZIP), Markdown (`.md`), standalone HTML5 (`.html`), PNG, and JPEG.
  - Pro tools: visual pixel + text diff (`compare`), 0–100 print preflight audit, AcroForm listing & filling, bookmarks/outlines, `/CropBox` cropping, headers/footers/page numbers/Bates numbering, burst split, 4 pure-Rust PDF templates, and offline TF extractive summary.
- **Desktop PDF Studio (`apps/desktop`, Tauri 2.0 + React 19)**:
  - Acrobat-grade 2-view workspace (Home Dashboard, Multi-Tab Studio, 34-tool All Tools Directory, Organize Pages drag-and-drop Grid, and PDF Spaces *"Work across files"*).
  - Live session Undo/Redo (`Ctrl+Z` / `Ctrl+Y`), Dark Studio & Light Paper themes + Document Paper Invert, native OS drag-and-drop, and standard Acrobat keyboard shortcuts.
  - Windows integration: **5.91 MB** NSIS installer & **8.45 MB** MSI installer with `.pdf` file association, single-instance tab forwarding, and lingering System Tray quick launcher.
- **CLI & 22-Tool MCP Server (`apps/cli`, `12.46 MB` single binary)**:
  - 30 CLI subcommands (29 PDF operations + `mcp`).
  - Built-in JSON-RPC 2.0 stdio MCP server (`paperbat mcp`) exposing 22 typed tools for Claude Code, Claude Desktop, Cursor, Codex, and Antigravity.
