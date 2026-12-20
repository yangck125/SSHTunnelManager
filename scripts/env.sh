# Sourced by the build scripts. Puts rustup, cargo caches, llvm-mingw and temp
# files under .isolated-env/ in the repository so nothing touches the system.
# Can also be sourced manually for development:  . scripts/env.sh
_stm_root="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")/.." && pwd)"
export STM_ROOT="$_stm_root"
export STM_ISO_DIR="$_stm_root/.isolated-env"
export RUSTUP_HOME="$STM_ISO_DIR/rustup"
export CARGO_HOME="$STM_ISO_DIR/cargo"
export CARGO_TARGET_DIR="$_stm_root/target"
mkdir -p "$STM_ISO_DIR/tmp"
export TMPDIR="$STM_ISO_DIR/tmp"
export PATH="$CARGO_HOME/bin:$STM_ISO_DIR/llvm-mingw/bin:$PATH"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER="$STM_ISO_DIR/llvm-mingw/bin/x86_64-w64-mingw32-clang"
unset _stm_root

# Installs the isolated Rust toolchain on first use.
stm_ensure_rust() {
  if [ ! -x "$CARGO_HOME/bin/rustup" ]; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs -o "$STM_ISO_DIR/rustup-init.sh"
    sh "$STM_ISO_DIR/rustup-init.sh" -y --no-modify-path --profile minimal --default-toolchain stable
    rm -f "$STM_ISO_DIR/rustup-init.sh"
  fi
}
