#!/bin/sh
# externalBin 暂存：cargo target 产物 → src-tauri/binaries/<name>-<target-triple>
# （Tauri 打包时按 triple 匹配并剥掉后缀落进 Contents/MacOS/）。仅在
# tauri build 链内使用（beforeBuildCommand）；dev 不需要（staged copy 直接
# 读 target/ 下的候选，见 lib.rs stage_mcp_binary）。
set -e
TRIPLE=$(rustc -vV | sed -n 's/^host: //p')
SRC="target/release/noterm-mcp"
DST_DIR="src-tauri/binaries"
DST="$DST_DIR/noterm-mcp-$TRIPLE"
if [ ! -f "$SRC" ]; then
  echo "error: $SRC 不存在——先跑 pnpm build:mcp" >&2
  exit 1
fi
mkdir -p "$DST_DIR"
cp "$SRC" "$DST"
echo "staged $DST"
