#!/bin/bash
# Build "Paperbat.app" and its .dmg on an Apple Silicon Mac.
# Installs what is missing: Rust (rustup), the wasm target, Trunk and the Tauri CLI.
set -euo pipefail
cd "$(dirname "$0")/.."

if [ "$(uname -s)" != Darwin ] || [ "$(uname -m)" != arm64 ]; then
  echo "Run this in a normal (not Rosetta) Terminal on an Apple Silicon Mac." >&2
  exit 1
fi
if ! xcode-select -p >/dev/null 2>&1; then
  xcode-select --install
  echo "Finish installing the Command Line Tools, then run this script again."
  exit 1
fi

export PATH="$HOME/.cargo/bin:$PATH"
if ! command -v rustup >/dev/null; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
fi
rustup toolchain install stable --profile minimal
export RUSTUP_TOOLCHAIN=stable
rustup target add aarch64-apple-darwin wasm32-unknown-unknown

mkdir -p "$HOME/.cargo/bin"
if ! command -v trunk >/dev/null; then
  curl -fsSL "https://github.com/trunk-rs/trunk/releases/download/v0.22.2/trunk-aarch64-apple-darwin.tar.gz" |
    tar -xz -C "$HOME/.cargo/bin"
fi
if ! cargo tauri --version 2>/dev/null | grep -q '^tauri-cli 2\.'; then
  zip=$(mktemp)
  curl -fsSL -o "$zip" "https://github.com/tauri-apps/tauri/releases/download/tauri-cli-v2.13.0/cargo-tauri-aarch64-apple-darwin.zip"
  unzip -o "$zip" cargo-tauri -d "$HOME/.cargo/bin"
  rm -f "$zip"
fi

(cd apps/desktop/src-tauri && cargo tauri build --target aarch64-apple-darwin --bundles app,dmg)

out=target/aarch64-apple-darwin/release/bundle/dmg
echo "Done. The installer is in $PWD/$out"
open "$out"
