# Contributing to Paperbat

Thanks for helping make Paperbat a faster, cleaner, 100% offline PDF tool!

## Prerequisites

- **Rust 1.92+** (Edition 2024) with `rustfmt` and `clippy` (`rustup component add rustfmt clippy`)
- **Node.js 22+** (only needed when working on `apps/desktop`)
- On Linux desktop builds, Tauri 2 system libraries (`libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`)

## Workspace Layout

- `crates/pdf-core` — Shared pure-Rust PDF engine (**must keep `#![forbid(unsafe_code)]`**)
- `apps/cli` — `paperbat` CLI & stdio JSON-RPC 2.0 MCP server
- `apps/desktop` — Tauri 2.0 + React 19 + TypeScript desktop studio
- `docs/` — Reproducible benchmark script (`bench.ps1`) and chart generator (`speed_chart.py`)

## Before Opening a Pull Request

Run all checks locally so CI stays green:

```sh
cargo fmt --all -- --check
cargo clippy -p pdf-core -p paperbat-cli --all-targets -- -D warnings
cargo test -p pdf-core -p paperbat-cli
```

If you changed `apps/desktop`:

```sh
cd apps/desktop
npm ci
npm run build
```

## Guidelines

1. **Zero network calls & zero telemetry**: every feature must work 100% offline.
2. **Keep `pdf-core` safe**: `#![forbid(unsafe_code)]` is strictly enforced in `crates/pdf-core/src/lib.rs`.
3. **Add integration tests**: new PDF operations in `crates/pdf-core` should be exercised in `crates/pdf-core/tests/engine_tests.rs`.
4. **Stay trademark-safe**: never use third-party product names in crate names, binary names, or UI branding.
