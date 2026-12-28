# Install hostdns-core as a Windows service and configure firewall rules.
# 将 hostdns-core 安装为 Windows 服务并配置防火墙规则。
$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$Bin = if ($env:HOSTDNS_BIN) { $env:HOSTDNS_BIN } else { Join-Path $Root "target\release\hostdns-core.exe" }
if (-not (Test-Path $Bin)) {
    Write-Error "未找到 $Bin，请先执行 pnpm sidecar 或 cargo build --release -p hostdns-core"
    exit 1
}

$Identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$Principal = New-Object Security.Principal.WindowsPrincipal($Identity)
if (-not $Principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Write-Error "需要管理员权限：请以管理员身份运行 PowerShell"
    exit 1
}

$Cfg = if ($env:HOSTDNS_SERVICE_CONFIG_DIR) { $env:HOSTDNS_SERVICE_CONFIG_DIR } else { Join-Path $env:ProgramData "HostDNS" }
& $Bin service install --binary $Bin --config-dir $Cfg @args
exit $LASTEXITCODE
