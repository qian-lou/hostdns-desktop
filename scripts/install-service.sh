#!/usr/bin/env bash
# Install hostdns-core as a system service (macOS LaunchDaemon / Linux systemd).
# 将 hostdns-core 安装为系统服务（macOS LaunchDaemon / Linux systemd）。
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${HOSTDNS_BIN:-$ROOT/target/release/hostdns-core}"

if [[ ! -x "$BIN" ]]; then
  echo "未找到可执行文件 $BIN，请先执行: pnpm sidecar 或 cargo build --release -p hostdns-core" >&2
  exit 1
fi

case "$(uname -s)" in
  Darwin) CFG="${HOSTDNS_SERVICE_CONFIG_DIR:-/Library/Application Support/HostDNS}" ;;
  Linux)  CFG="${HOSTDNS_SERVICE_CONFIG_DIR:-/var/lib/hostdns}" ;;
  *)
    echo "当前系统不支持该脚本，Windows 请使用 scripts/install-service.ps1" >&2
    exit 1
    ;;
esac

if [[ "${EUID:-$(id -u)}" -ne 0 ]]; then
  echo "需要管理员权限，请使用: sudo $0" >&2
  exit 1
fi

exec "$BIN" service install --binary "$BIN" --config-dir "$CFG" "$@"
