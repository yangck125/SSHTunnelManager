#!/usr/bin/env bash
# Builds the Windows x64 executable (cross-compiled from Linux or macOS).
# All toolchains, caches and downloads stay inside .isolated-env/.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$ROOT_DIR"
. ./env.sh
mkdir -p "$ROOT_DIR/dist"

TARGET=x86_64-pc-windows-gnullvm
LLVM_MINGW_VERSION=20261215

echo "==> [1/4] Preparing isolated Rust toolchain..."
if [ ! -x "$CARGO_HOME/bin/rustup" ]; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs -o "$STM_ISO_DIR/rustup-init.sh"
  sh "$STM_ISO_DIR/rustup-init.sh" -y --no-modify-path --profile minimal --default-toolchain stable
fi
rustup target add "$TARGET" >/dev/null

echo "==> [2/4] Preparing llvm-mingw cross linker..."
if [ ! -x "$STM_ISO_DIR/llvm-mingw/bin/x86_64-w64-mingw32-clang" ]; then
  case "$(uname -s)-$(uname -m)" in
    Linux-x86_64)  asset="ucrt-ubuntu-22.04-x86_64.tar.xz" ;;
    Linux-aarch64) asset="ucrt-ubuntu-22.04-aarch64.tar.xz" ;;
    Darwin-*)      asset="ucrt-macos-universal.tar.xz" ;;
    *) echo "Unsupported build host: $(uname -s)-$(uname -m)" >&2; exit 1 ;;
  esac
  name="llvm-mingw-${LLVM_MINGW_VERSION}-${asset}"
  curl -fsSL -o "$STM_ISO_DIR/$name" \
    "https://github.com/mstorsjo/llvm-mingw/releases/download/${LLVM_MINGW_VERSION}/${name}"
  tar -xf "$STM_ISO_DIR/$name" -C "$STM_ISO_DIR"
  rm -f "$STM_ISO_DIR/$name"
  mv "$STM_ISO_DIR/llvm-mingw-${LLVM_MINGW_VERSION}-${asset%.tar.xz}" "$STM_ISO_DIR/llvm-mingw"
fi

echo "==> [3/4] Running unit tests (host)..."
cargo test --release --quiet

echo "==> [4/4] Building Windows x64 executable..."
cargo build --release --target "$TARGET"
cp "target/$TARGET/release/SSHTunnelManager.exe" "$ROOT_DIR/dist/SSHTunnelManager.exe"

# Fail loudly if the exe would need a DLL that Windows does not ship.
deps=$(llvm-objdump -p "$ROOT_DIR/dist/SSHTunnelManager.exe" | awk '/DLL Name:/ {print tolower($3)}' | sort -u)
unexpected=$(echo "$deps" | grep -vE '^(kernel32|user32|gdi32|advapi32|shell32|ole32|oleaut32|comctl32|comdlg32|dwmapi|uxtheme|shlwapi|ws2_32|iphlpapi|powrprof|bcrypt|bcryptprimitives|ntdll|userenv|version|winmm|imm32|crypt32|secur32|propsys|dbghelp|uiautomationcore|api-ms-win-[a-z0-9-]+)\.dll$' || true)
if [ -n "$unexpected" ]; then
  echo "Unexpected DLL dependencies:" >&2
  echo "$unexpected" >&2
  exit 1
fi

echo ""
echo "Build complete!"
ls -lh "$ROOT_DIR/dist/SSHTunnelManager.exe"
file "$ROOT_DIR/dist/SSHTunnelManager.exe" 2>/dev/null || true
