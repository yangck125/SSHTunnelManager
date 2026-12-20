# Source this file to use the project-local, isolated toolchain:
#   . ./env.sh
# Everything (rustup, cargo registry, llvm-mingw, temp files) lives in .isolated-env/.
_STM_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")" && pwd)"
export STM_ISO_DIR="$_STM_ROOT/.isolated-env"
export RUSTUP_HOME="$STM_ISO_DIR/rustup"
export CARGO_HOME="$STM_ISO_DIR/cargo"
export CARGO_TARGET_DIR="$_STM_ROOT/target"
mkdir -p "$STM_ISO_DIR/tmp"
export TMPDIR="$STM_ISO_DIR/tmp"
export PATH="$CARGO_HOME/bin:$STM_ISO_DIR/llvm-mingw/bin:$PATH"
unset _STM_ROOT
