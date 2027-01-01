# Security Policy

Paperbat is built for sensitive documents (contracts, tax filings, medical records, and identity documents) where privacy and safety come first.

## Supported Versions

| Version | Supported |
| :--- | :---: |
| `1.1.x` | Yes |
| `1.0.x` | No |

## Security Architecture

- **Memory Safety (`#![forbid(unsafe_code)]`)**: `crates/pdf-core`, `apps/cli`, and `apps/desktop/src-tauri` forbid `unsafe` Rust at compile time, with zero native C/C++ PDFium or Poppler shared libraries.
- **Release Binary Hardening**: Release builds compile with `overflow-checks = true`, `lto = "fat"`, `strip = true`, and `panic = "abort"` to prevent silent integer wraparound on hostile PDFs and remove debug symbols and unwind metadata.
- **Desktop Sandbox and Opt-In Updates**: The Tauri 2 desktop app enforces an offline WebView Content Security Policy (`connect-src 'self' ipc: http://ipc.localhost`, `script-src 'self' 'wasm-unsafe-eval'`, `object-src 'none'`), uses least-privilege Tauri capabilities, and wipes session temp files on exit. The built-in GitHub Releases update checker runs from Rust only when requested manually or when the user enables the opt-in startup toggle (off by default). It contacts only `github.com/TargetZero1/paperbat` / `api.github.com/repos/TargetZero1/paperbat`, and verifies every download against `SHA256SUMS.txt` before launching an installer or replacing the portable binary.
- **Opt-In Sandboxed MCP Server**: `paperbat mcp` binds no network ports, runs only over stdin/stdout when launched by an AI client, and supports strict access gating:
  - `--read-root <DIR>`: canonicalizes and jails every input path inside approved read directories (blocks `../` and symlink escapes).
  - `--write-root <DIR>`: canonicalizes and jails every output path inside approved write directories.
  - `--read-only`: disables and hides all mutating/exporting tools.
  - `--max-file-mb <N>`: rejects oversized hostile inputs before parsing (default `100` MB).
- **Local Print & Scan Helpers**: Windows `PrintDocument` / `WIA.CommonDialog` (PowerShell) and Linux/macOS `lp` / `scanimage` run strictly locally on explicit user action, write temporary files only inside the session temp folder (deleted right after use), and make zero network connections.
- **Verified Checksums**: Every GitHub Release includes `SHA256SUMS.txt` so installers and binaries can be verified before execution.

## Code Signing Policy

Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).

### Signed Artifacts

The Windows release artifacts covered by this policy are:

- `Paperbat_*_x64-setup.exe` (Windows NSIS installer)
- `Paperbat_*_x64_en-US.msi` (Windows MSI installer)
- `Paperbat-Portable.exe` (Windows portable desktop binary)
- `paperbat-cli.exe` (Windows CLI and stdio MCP server binary)

### Build Provenance

All signed Windows binaries are built directly from public commits in `TargetZero1/paperbat` on hosted Azure Pipelines runners via [`azure-pipelines.yml`](azure-pipelines.yml), with SignPath Origin Verification enabled. The artifact signing definition is maintained publicly in [`packaging/signpath/artifact-configuration.xml`](packaging/signpath/artifact-configuration.xml).

### Team Roles and Security

- **Committers and reviewers:** Project maintainers led by `TargetZero1`, with changes reviewed in public pull requests before integration onto `main`.
- **Signing approvers:** Project maintainers led by `TargetZero1`. Accounts with commit, CI, or signing approval access are protected by two-factor authentication.

### Privacy

This program does not transfer user documents or telemetry to any remote service. All PDF reading, editing, OCR, redaction, signing, and conversion run strictly locally on the user's machine. Any network access is limited to explicit opt-in update checks against `github.com/TargetZero1/paperbat` and optional user-initiated model pack downloads verified by SHA-256.

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Instead, report vulnerabilities privately via **GitHub Security Advisories** on `TargetZero1/paperbat` (**Security → Advisories → Report a vulnerability**). Include:
1. Affected component (`pdf-core`, `paperbat-cli`, `mcp`, or `paperbat-desktop`) and version.
2. Minimal reproduction steps or sample malformed PDF.
3. Expected vs. observed impact.

We aim to acknowledge reports within 48 hours and ship a patched release as quickly as possible.
