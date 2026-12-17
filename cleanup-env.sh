#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")" && pwd)"
ISO_DIR="$ROOT_DIR/.isolated-env"

if [ -d "$ISO_DIR" ]; then
  echo "Cleaning isolated build dependencies in: $ISO_DIR"
  # Go module cache files are read-only by default; make writable before removal.
  chmod -R u+w "$ISO_DIR" 2>/dev/null || true
  rm -rf "$ISO_DIR"
  echo "Done! All isolated build caches and downloaded Go modules have been completely removed."
else
  echo "Already clean: $ISO_DIR does not exist."
fi
