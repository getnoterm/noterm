#!/bin/sh
# License-guard logic (invoked by the license-guard job in
# .github/workflows/ci.yml; a standalone script so it can run locally
# and be verified before pushing a license change to CI).
#
# Authoritative source: the SPDX expression in workspace Cargo.toml. The
# LICENSE-* files at the repo root must map to it one-to-one — checked in
# both directions:
#   forward (SPDX → files): declared but missing full text desyncs
#   crates.io metadata from the actual terms;
#   reverse (files → SPDX): an unclaimed license file lying in the repo =
#   a half-finished license change.
# Same class of anti-drift as the version guard: a single authoritative
# source + bidirectional consistency.

set -eu

cd "$(dirname "$0")/.."

SPDX=$(sed -n 's/^license = "\(.*\)"$/\1/p' Cargo.toml | head -1)
if [ -z "$SPDX" ]; then
  echo "error: workspace.package.license in Cargo.toml is empty" >&2
  exit 1
fi

# SPDX id → repo file name. Use an explicit map instead of a character
# transform: 'Apache-2.0' would transform into 'APACHE-2-0' while the
# file is LICENSE-APACHE (Rust ecosystem convention), so assembly could
# never line up. When changing the license, update this map and the file
# list together.
case "$SPDX" in
  "MIT OR Apache-2.0") EXPECTED="LICENSE-MIT LICENSE-APACHE" ;;
  "MIT")                EXPECTED="LICENSE-MIT" ;;
  "Apache-2.0")         EXPECTED="LICENSE-APACHE" ;;
  *)
    echo "error: unknown or unsupported SPDX expression '${SPDX}' — update scripts/check-license.sh together with the license change" >&2
    exit 1
    ;;
esac

# Forward: every license declared in SPDX must have its full-text file
for f in $EXPECTED; do
  if [ ! -f "$f" ]; then
    echo "error: SPDX '$SPDX' requires ${f}, but the file does not exist" >&2
    exit 1
  fi
done

# Reverse: every LICENSE-* in the repo must be covered by the SPDX expression
for f in LICENSE-*; do
  case " $EXPECTED " in
    *" $f "*) ;;
    *)
      echo "error: ${f} exists but SPDX '$SPDX' does not cover it — license declaration and repo files disagree" >&2
      exit 1
      ;;
  esac
done

echo "license ok: ${SPDX} -> ${EXPECTED}"
