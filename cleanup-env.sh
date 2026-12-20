#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")" && pwd)"
ISO_DIR="$ROOT_DIR/.isolated-env"

for dir in "$ISO_DIR" "$ROOT_DIR/target"; do
  if [ -d "$dir" ]; then
    echo "Removing: $dir"
    chmod -R u+w "$dir" 2>/dev/null || true
    rm -rf "$dir"
  fi
done
echo "Done. The isolated Rust toolchain, llvm-mingw, cargo caches and build output are gone."
