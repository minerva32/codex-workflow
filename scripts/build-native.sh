#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/native/target}"

cargo_release() {
  if command -v cargo >/dev/null 2>&1; then
    cargo build --locked --release "$@"
  elif command -v rustup >/dev/null 2>&1; then
    stable_cargo=$(rustup which --toolchain stable cargo)
    PATH="$(dirname "$stable_cargo"):$PATH" "$stable_cargo" build --locked --release "$@"
  else
    printf '%s\n' 'Install Rust and Cargo before building WorkFlow.' >&2
    return 1
  fi
}

cargo_release --manifest-path native/watcher/Cargo.toml --bin workflow
cargo_release --manifest-path native/mcp/Cargo.toml --bin workflow-mcp
npm run build:panel
install -m 755 "$CARGO_TARGET_DIR/release/workflow" workflow-dag/dist/workflow
install -m 755 "$CARGO_TARGET_DIR/release/workflow-mcp" workflow-dag/dist/workflow-mcp
