#!/usr/bin/env bash
# Build hostdns-core (release by default, or debug with --debug) and copy it as a Tauri sidecar binary.
# 构建 hostdns-core（默认 release，传入 --debug 使用 debug 模式）并复制为 Tauri sidecar 二进制。
# Time: O(1) script dispatch (excluding cargo compilation) | Space: O(1)
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PROFILE_ARG="${1:---release}"
if [[ $# -gt 1 ]]; then
  echo "用法 / Usage: $0 [--debug|--release]" >&2
  exit 1
fi

case "$PROFILE_ARG" in
  --debug)
    PROFILE_DIR="debug"
    CARGO_ARGS=(build -p hostdns-core)
    ;;
  --release)
    PROFILE_DIR="release"
    CARGO_ARGS=(build --release -p hostdns-core)
    ;;
  *)
    echo "未知参数: $PROFILE_ARG（仅支持 --debug 或 --release） / Unknown option: $PROFILE_ARG" >&2
    exit 1
    ;;
esac

HOST_TARGET="$(rustc -vV | sed -n 's/^host: //p')"
TARGET="${HOSTDNS_TARGET:-$HOST_TARGET}"
if [[ -z "$TARGET" ]]; then
  echo "无法探测 Rust 目标三元组，请设置 HOSTDNS_TARGET / Failed to detect Rust target triple" >&2
  exit 1
fi

# Only pass --target when HOSTDNS_TARGET is explicitly specified so native builds share target/<profile>.
# 仅在显式设置 HOSTDNS_TARGET 时传递 --target，使本机构建与 hostdns-gui 共享 target/<profile> 缓存。
if [[ -n "${HOSTDNS_TARGET:-}" ]]; then
  CARGO_ARGS+=(--target "$HOSTDNS_TARGET")
  SRC_BASE="target/$HOSTDNS_TARGET/$PROFILE_DIR"
else
  SRC_BASE="target/$PROFILE_DIR"
fi

cargo "${CARGO_ARGS[@]}"

EXT=""
if [[ "$TARGET" == *windows* ]]; then
  EXT=".exe"
fi
mkdir -p src-tauri/binaries
SRC="$SRC_BASE/hostdns-core$EXT"
DST="src-tauri/binaries/hostdns-core-$TARGET$EXT"
cp "$SRC" "$DST"
chmod +x "$DST" 2>/dev/null || true
echo "sidecar 已生成 ($PROFILE_DIR): $DST"
