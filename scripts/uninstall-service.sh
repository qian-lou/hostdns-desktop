#!/usr/bin/env bash
# Uninstall the hostdns-core system service (macOS LaunchDaemon / Linux systemd).
# 卸载 hostdns-core 系统服务（macOS LaunchDaemon / Linux systemd）。
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${HOSTDNS_BIN:-$ROOT/target/release/hostdns-core}"
if [[ ! -x "$BIN" ]]; then
  BIN="$(command -v hostdns-core || true)"
fi
if [[ -z "$BIN" || ! -x "$BIN" ]]; then
  echo "未找到 hostdns-core 可执行文件，请通过 HOSTDNS_BIN 指定路径" >&2
  exit 1
fi

if [[ "${EUID:-$(id -u)}" -ne 0 ]]; then
  echo "需要管理员权限，请使用: sudo $0" >&2
  exit 1
fi

exec "$BIN" service uninstall
