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
npm run build
git -c tar.umask=0022 -c 'tar.tar.gz.command=git archive gzip' archive \
  --format=tar.gz --output="$output/$archive" \
  --prefix="$release/workflow-dag/dist/" \
  --add-file=workflow-dag/dist/workflow \
  --add-file=workflow-dag/dist/workflow-mcp \
  --add-file=workflow-dag/dist/panel.js \
  --prefix="$release/" HEAD -- \
  .agents README.md CHANGELOG.md CONTRIBUTING.md docs examples skills workflow-dag
(cd "$output" && shasum -a 256 "$archive" > SHA256SUMS)
