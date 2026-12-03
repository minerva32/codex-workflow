#!/bin/sh
set -eu

mkdir -p "${1:?Pass the output directory}"
output=$(cd "$1" && pwd)
cd "$(dirname "$0")/.."
if [ "$(uname -s):$(uname -m)" != Darwin:arm64 ]; then
  printf '%s\n' 'The Apple Silicon package must be built on macOS arm64.' >&2
  exit 1
fi
git diff --quiet HEAD
version=$(node -p 'require("./workflow-dag/.codex-plugin/plugin.json").version')
release="codex-workflow-v$version"
archive="$release-macos-arm64.tar.gz"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
npm run build
git archive --format=tar --prefix="$release/" --output="$scratch/source.tar" HEAD -- \
  .agents README.md CHANGELOG.md CONTRIBUTING.md docs skills workflow-dag
tar -xf "$scratch/source.tar" -C "$scratch"
payload="$scratch/$release/workflow-dag/dist"
mkdir -p "$payload"
install -m 755 workflow-dag/dist/workflow workflow-dag/dist/workflow-mcp "$payload/"
install -m 644 workflow-dag/dist/panel.js "$payload/"
COPYFILE_DISABLE=1 tar -czf "$output/$archive" -C "$scratch" "$release"
(cd "$output" && shasum -a 256 "$archive" > SHA256SUMS)
