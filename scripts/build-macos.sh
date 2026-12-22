#!/usr/bin/env bash
set -euo pipefail

# Builds a universal (arm64 + x86_64) SSHTunnelManager.app. Run on macOS.
. "$(dirname "$0")/env.sh"
ROOT_DIR="$STM_ROOT"
DIST_DIR="$ROOT_DIR/dist"
APP_DIR="$DIST_DIR/SSHTunnelManager.app"
cd "$ROOT_DIR"
ISO_DIR="$STM_ISO_DIR"
mkdir -p "$DIST_DIR"

echo "==> Preparing isolated Rust toolchain..."
stm_ensure_rust
rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null

echo "==> Running unit tests..."
cargo test --release --quiet

echo "==> Building native macOS arm64 and x86_64 binaries..."
export MACOSX_DEPLOYMENT_TARGET=11.0
cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin
lipo -create \
  target/aarch64-apple-darwin/release/SSHTunnelManager \
  target/x86_64-apple-darwin/release/SSHTunnelManager \
  -output "$DIST_DIR/SSHTunnelManager"

echo "==> Packaging SSHTunnelManager.app..."
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"
cp "$DIST_DIR/SSHTunnelManager" "$APP_DIR/Contents/MacOS/SSHTunnelManager"
chmod 755 "$APP_DIR/Contents/MacOS/SSHTunnelManager"

ICONSET="$ISO_DIR/AppIcon.iconset"
rm -rf "$ICONSET"
mkdir -p "$ICONSET"
for pair in '16:icon_16x16.png' '32:icon_16x16@2x.png' '32:icon_32x32.png' '64:icon_32x32@2x.png' '128:icon_128x128.png' '256:icon_128x128@2x.png' '256:icon_256x256.png' '512:icon_256x256@2x.png' '512:icon_512x512.png' '1024:icon_512x512@2x.png'; do
  size=$(printf '%s' "$pair" | cut -d: -f1)
  name=$(printf '%s' "$pair" | cut -d: -f2-)
  sips -z "$size" "$size" "$ROOT_DIR/assets/app-icon.png" --out "$ICONSET/$name" >/dev/null
done
iconutil --convert icns --output "$APP_DIR/Contents/Resources/AppIcon.icns" "$ICONSET"

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cat > "$APP_DIR/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key><string>en</string>
    <key>CFBundleDisplayName</key><string>SSHTunnelManager</string>
    <key>CFBundleExecutable</key><string>SSHTunnelManager</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundleIconName</key><string>AppIcon</string>
    <key>CFBundleIdentifier</key><string>com.yangck.SSHTunnelManager</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundleName</key><string>SSHTunnelManager</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>CFBundleVersion</key><string>$VERSION</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>LSUIElement</key><true/>
    <key>LSMultipleInstancesProhibited</key><true/>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSAppleEventsUsageDescription</key><string>Used to open an SSH login test in Terminal.</string>
</dict>
</plist>
PLIST
for lang in en zh-Hans; do mkdir -p "$APP_DIR/Contents/Resources/$lang.lproj"; done
echo 'NSAppleEventsUsageDescription = "Used to open an SSH login test in Terminal.";' > "$APP_DIR/Contents/Resources/en.lproj/InfoPlist.strings"
echo 'NSAppleEventsUsageDescription = "用于在「终端」中打开 SSH 登录测试。";' > "$APP_DIR/Contents/Resources/zh-Hans.lproj/InfoPlist.strings"

codesign --force --deep --sign - "$APP_DIR" >/dev/null
codesign --verify --deep --strict "$APP_DIR"

echo "Build complete!"
file "$APP_DIR/Contents/MacOS/SSHTunnelManager"
ls -lh "$APP_DIR/Contents/MacOS/SSHTunnelManager" "$APP_DIR/Contents/Resources/AppIcon.icns"
