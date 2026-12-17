#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")" && pwd)"
ISO_DIR="$ROOT_DIR/.isolated-env"

mkdir -p "$ISO_DIR/gopath" "$ISO_DIR/gomodcache" "$ISO_DIR/gocache" "$ISO_DIR/gotmp" "$ROOT_DIR/dist" "$ROOT_DIR/assets"

# Strictly isolate ALL Go caches, module downloads, and temp files inside .isolated-env
export GOPATH="$ISO_DIR/gopath"
export GOMODCACHE="$ISO_DIR/gomodcache"
export GOCACHE="$ISO_DIR/gocache"
export GOTMPDIR="$ISO_DIR/gotmp"
export GOTELEMETRY=off

echo "==> [1/3] Generating multi-DPI Windows icon & PE manifest resource (.syso)..."
(
  cd "$ROOT_DIR/tools/genwinres"
  go mod tidy
  go run . "$ROOT_DIR/assets/app.ico" "$ROOT_DIR/rsrc_windows_amd64.syso" "$ROOT_DIR/web/app-icon.png"
)

echo "==> [2/3] Running unit tests..."
(
  cd "$ROOT_DIR"
  go test ./...
)

echo "==> [3/3] Cross-compiling standalone Windows x64 executable (CGO_ENABLED=0)..."
(
  cd "$ROOT_DIR"
  go mod tidy
  CGO_ENABLED=0 GOOS=windows GOARCH=amd64 go build \
    -trimpath \
    -ldflags="-H windowsgui -s -w" \
    -o "$ROOT_DIR/dist/SSHTunnelManager.exe" \
    .
)

echo ""
echo "Build complete!"
ls -lh "$ROOT_DIR/dist/SSHTunnelManager.exe"
file "$ROOT_DIR/dist/SSHTunnelManager.exe"
