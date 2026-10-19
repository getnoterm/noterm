#!/bin/sh
# externalBin staging: cargo target artifact →
# src-tauri/binaries/<name>-<target-triple> (Tauri matches by triple at
# bundle time, strips the suffix, and drops it into Contents/MacOS/).
# Used only within the tauri build chain (beforeBuildCommand); dev does
# not need it (the staged copy reads candidates under target/ directly;
# see stage_mcp_binary in lib.rs).
set -e
TRIPLE=$(rustc -vV | sed -n 's/^host: //p')
SRC="target/release/noterm-mcp"
DST_DIR="src-tauri/binaries"
DST="$DST_DIR/noterm-mcp-$TRIPLE"
if [ ! -f "$SRC" ]; then
  echo "error: $SRC does not exist — run pnpm build:mcp first" >&2
  exit 1
fi
mkdir -p "$DST_DIR"
cp "$SRC" "$DST"
echo "staged $DST"
