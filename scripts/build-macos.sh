#!/bin/bash
# Build "Paperbat.app" and its .dmg on a Mac (Apple Silicon or Intel).
# Installs what is missing: Rust (rustup), the wasm target, Trunk and the Tauri CLI.
set -euo pipefail
cd "$(dirname "$0")/.."

if [ "$(uname -s)" != Darwin ]; then
  echo "Run this on macOS." >&2
  exit 1
fi
case "$(uname -m)" in
  arm64) TARGET=aarch64-apple-darwin ;;
  x86_64) TARGET=x86_64-apple-darwin ;;
  *)
    echo "Unsupported Mac architecture: $(uname -m)" >&2
    exit 1
    ;;
esac
# A translated (Rosetta) shell reports x86_64 on Apple Silicon and would
# silently build an Intel app; refuse so the build matches the hardware.
if [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = 1 ]; then
  echo "Run this in a normal (not Rosetta) Terminal." >&2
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
rustup target add "$TARGET" wasm32-unknown-unknown

mkdir -p "$HOME/.cargo/bin"
# Check the binary actually runs, not just exists: a trunk/cargo-tauri
# downloaded for the other Mac architecture is present but unusable.
if ! trunk --version >/dev/null 2>&1; then
  curl -fsSL "https://github.com/trunk-rs/trunk/releases/download/v0.22.2/trunk-$TARGET.tar.gz" |
    tar -xz -C "$HOME/.cargo/bin"
fi
if ! cargo tauri --version 2>/dev/null | grep -q '^tauri-cli 2\.'; then
  zip=$(mktemp)
  curl -fsSL -o "$zip" "https://github.com/tauri-apps/tauri/releases/download/tauri-cli-v2.13.0/cargo-tauri-$TARGET.zip"
  unzip -o "$zip" cargo-tauri -d "$HOME/.cargo/bin"
  rm -f "$zip"
fi

(cd apps/desktop/src-tauri && cargo tauri build --target "$TARGET" --bundles app,dmg)

out=target/$TARGET/release/bundle/dmg
echo "Done. The installer is in $PWD/$out"
open "$out"
