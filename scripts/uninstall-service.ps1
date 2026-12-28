# Uninstall the hostdns-core Windows service and remove firewall rules.
# 卸载 hostdns-core Windows 服务并移除防火墙规则。
$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$Bin = if ($env:HOSTDNS_BIN) { $env:HOSTDNS_BIN } else { Join-Path $Root "target\release\hostdns-core.exe" }
if (-not (Test-Path $Bin)) {
    Write-Error "未找到 $Bin，请通过 HOSTDNS_BIN 指定 hostdns-core.exe 路径"
    exit 1
}

$Identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$Principal = New-Object Security.Principal.WindowsPrincipal($Identity)
if (-not $Principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Write-Error "需要管理员权限：请以管理员身份运行 PowerShell"
    exit 1
}

& $Bin service uninstall
exit $LASTEXITCODE
