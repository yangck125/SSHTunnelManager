#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")" && pwd)"
ISO_DIR="$ROOT_DIR/.isolated-env"
DIST_DIR="$ROOT_DIR/dist"
APP_DIR="$DIST_DIR/SSHTunnelManager.app"

mkdir -p "$ISO_DIR/gopath" "$ISO_DIR/gomodcache" "$ISO_DIR/gocache" "$ISO_DIR/gotmp" "$DIST_DIR" "$ROOT_DIR/assets"
export GOPATH="$ISO_DIR/gopath"
export GOMODCACHE="$ISO_DIR/gomodcache"
export GOCACHE="$ISO_DIR/gocache"
export GOTMPDIR="$ISO_DIR/gotmp"
export GOTELEMETRY=off

echo "==> Generating embedded application icon..."
(
  cd "$ROOT_DIR/tools/genwinres"
  go mod tidy
  go run . "$ROOT_DIR/assets/app.ico" "$ROOT_DIR/rsrc_windows_amd64.syso" "$ROOT_DIR/web/app-icon.png"
)

echo "==> Running unit tests..."
(
  cd "$ROOT_DIR"
  go test ./...
)

echo "==> Building native macOS arm64 and x86_64 binaries..."
(
  cd "$ROOT_DIR"
  CGO_ENABLED=1 GOOS=darwin GOARCH=arm64 go build -trimpath -ldflags="-s -w" -o "$DIST_DIR/SSHTunnelManager-arm64" .
  CGO_ENABLED=1 GOOS=darwin GOARCH=amd64 go build -trimpath -ldflags="-s -w" -o "$DIST_DIR/SSHTunnelManager-amd64" .
  lipo -create "$DIST_DIR/SSHTunnelManager-arm64" "$DIST_DIR/SSHTunnelManager-amd64" -output "$DIST_DIR/SSHTunnelManager"
)

echo "==> Packaging SSHTunnelManager.app..."
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"
cp "$DIST_DIR/SSHTunnelManager" "$APP_DIR/Contents/MacOS/SSHTunnelManager"
chmod 755 "$APP_DIR/Contents/MacOS/SSHTunnelManager"

ICONSET="$ISO_DIR/AppIcon.iconset"
rm -rf "$ICONSET"
mkdir -p "$ICONSET"
sips -s format png "$ROOT_DIR/assets/app.ico" --out "$ISO_DIR/app-icon-source.png" >/dev/null
for pair in '16:icon_16x16.png' '32:icon_16x16@2x.png' '32:icon_32x32.png' '64:icon_32x32@2x.png' '128:icon_128x128.png' '256:icon_128x128@2x.png' '256:icon_256x256.png' '512:icon_256x256@2x.png' '512:icon_512x512.png' '1024:icon_512x512@2x.png'; do
  size=$(printf '%s' "$pair" | cut -d: -f1)
  name=$(printf '%s' "$pair" | cut -d: -f2-)
  sips -z "$size" "$size" "$ISO_DIR/app-icon-source.png" --out "$ICONSET/$name" >/dev/null
done
iconutil --convert icns --output "$APP_DIR/Contents/Resources/AppIcon.icns" "$ICONSET"

cat > "$APP_DIR/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key><string>zh_CN</string>
    <key>CFBundleDisplayName</key><string>SSHTunnelManager</string>
    <key>CFBundleExecutable</key><string>SSHTunnelManager</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundleIconName</key><string>AppIcon</string>
    <key>CFBundleIdentifier</key><string>com.yangck.SSHTunnelManager</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundleName</key><string>SSHTunnelManager</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>1.0.0</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>LSUIElement</key><true/>
    <key>LSMultipleInstancesProhibited</key><true/>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

codesign --force --deep --sign - "$APP_DIR" >/dev/null
codesign --verify --deep --strict "$APP_DIR"

echo "Build complete!"
file "$APP_DIR/Contents/MacOS/SSHTunnelManager"
ls -lh "$APP_DIR/Contents/MacOS/SSHTunnelManager" "$APP_DIR/Contents/Resources/AppIcon.icns"
