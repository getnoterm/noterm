#!/bin/sh
# 协议门禁的逻辑实现（.github/workflows/ci.yml 的 license-guard job 调用；
# 单独放脚本是为了能本地跑、能在改协议时先验证再推 CI）。
#
# 权威源：workspace Cargo.toml 的 SPDX 表达式。仓库根的 LICENSE-* 文件必须
# 与它一一对应——正反两个方向都查：
#   正向（SPDX → 文件）：声明了却缺全文，crates.io 元数据与实际条款对不上；
#   反向（文件 → SPDX）：仓库躺着没人声明的协议文件 = 改协议只改了一半。
# 这与版本门禁（tauri 事故）是同一类防漂移：单一权威源 + 双向一致性。

set -eu

cd "$(dirname "$0")/.."

SPDX=$(sed -n 's/^license = "\(.*\)"$/\1/p' Cargo.toml | head -1)
if [ -z "$SPDX" ]; then
  echo "error: Cargo.toml 的 workspace.package.license 是空的" >&2
  exit 1
fi

# SPDX id → 仓库文件名。用显式映射而非字符变换：'Apache-2.0' 变换出来是
# 'APACHE-2-0' 而文件叫 LICENSE-APACHE（Rust 生态惯例），拼装必然对不齐。
# 改协议时，同步改这里与本文件列表。
case "$SPDX" in
  "MIT OR Apache-2.0") EXPECTED="LICENSE-MIT LICENSE-APACHE" ;;
  "MIT")                EXPECTED="LICENSE-MIT" ;;
  "Apache-2.0")         EXPECTED="LICENSE-APACHE" ;;
  *)
    echo "error: 未知或不支持的 SPDX 表达式 '${SPDX}'——改协议时同步更新 scripts/check-license.sh" >&2
    exit 1
    ;;
esac

# 正向：SPDX 声明的每个协议都必须有全文文件
for f in $EXPECTED; do
  if [ ! -f "$f" ]; then
    echo "error: SPDX '$SPDX' 要求 ${f}，但文件不存在" >&2
    exit 1
  fi
done

# 反向：仓库里每份 LICENSE-* 都必须被 SPDX 覆盖
for f in LICENSE-*; do
  case " $EXPECTED " in
    *" $f "*) ;;
    *)
      echo "error: ${f} 存在，但 SPDX '$SPDX' 未覆盖它——协议声明与仓库文件不一致" >&2
      exit 1
      ;;
  esac
done

echo "license ok: ${SPDX} -> ${EXPECTED}"
