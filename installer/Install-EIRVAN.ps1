# EIRVAN per-user installer (no administrator rights needed).
#
# Copies eirvan.exe into %LOCALAPPDATA%\Programs\EIRVAN and then
# asks the exe itself to register the Windows integration
# (.md/.van file association, Explorer "用 EIRVAN 打开" context
# menu, desktop/Start-menu shortcuts, Add/Remove Programs entry)
# via `--register-integration`, so the registry layout has one
# source of truth in crates/settings/src/install.rs.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File Install-EIRVAN.ps1
#   ... -ExePath C:\path\to\eirvan.exe   (default: next to script)
#   ... -AutoStart                       (also enable 开机启动)
#   ... -NoShortcuts / -NoAssociation / -NoContextMenu
#   ... -Quiet                           (no prompts, no launch)
[CmdletBinding()]
param(
    [string]$ExePath,
    [switch]$AutoStart,
    [switch]$NoShortcuts,
    [switch]$NoAssociation,
    [switch]$NoContextMenu,
    [switch]$Quiet
)

$ErrorActionPreference = 'Stop'

if (-not $ExePath) {
    $ExePath = Join-Path $PSScriptRoot 'eirvan.exe'
}
if (-not (Test-Path -LiteralPath $ExePath)) {
    Write-Host "找不到 eirvan.exe：$ExePath" -ForegroundColor Red
    Write-Host "请把从 Release 下载的 eirvan.exe 放到本脚本旁边，再双击安装；或用 -ExePath 指定它的位置。"
    if (-not $Quiet) { Read-Host "按回车退出" }
    exit 1
}

$installDir = Join-Path $env:LOCALAPPDATA 'Programs\EIRVAN'
$installedExe = Join-Path $installDir 'eirvan.exe'

# Interactive choices only when double-clicked without switches.
if (-not $Quiet -and -not $AutoStart) {
    $answer = Read-Host "是否开机自动启动 EIRVAN？(y/N，之后也能在设置「关于」→「系统集成」里改)"
    if ($answer -match '^(y|yes)$') { $AutoStart = $true }
}

New-Item -ItemType Directory -Force -Path $installDir | Out-Null

# Upgrading over a running copy: stop it first so the exe can be
# replaced. Only processes running from the install folder.
Get-Process -Name 'eirvan' -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -eq $installedExe } |
    Stop-Process -Force

if ((Resolve-Path -LiteralPath $ExePath).Path -ne $installedExe) {
    Copy-Item -LiteralPath $ExePath -Destination $installedExe -Force
}

$registerArgs = @('--register-integration')
if ($AutoStart) { $registerArgs += '--autostart' }
if ($NoShortcuts) { $registerArgs += '--no-shortcuts' }
if ($NoAssociation) { $registerArgs += '--no-association' }
if ($NoContextMenu) { $registerArgs += '--no-context-menu' }

& $installedExe @registerArgs
if ($LASTEXITCODE -ne 0) {
    Write-Host "注册系统集成失败（退出码 $LASTEXITCODE）。程序已复制到 $installDir，可直接运行后在设置「关于」→「系统集成」里重试各开关。" -ForegroundColor Red
    if (-not $Quiet) { Read-Host "按回车退出" }
    exit $LASTEXITCODE
}

Write-Host ""
Write-Host "EIRVAN 安装完成：$installedExe" -ForegroundColor Green
if (-not $NoAssociation) { Write-Host "  · 双击 .md / .van 文件用 EIRVAN 打开（若仍打开别的软件，去 Windows 设置「默认应用」里选 EIRVAN）" }
if (-not $NoContextMenu) { Write-Host "  · 文件/文件夹右键有「用 EIRVAN 打开」" }
if (-not $NoShortcuts) { Write-Host "  · 桌面与开始菜单已建快捷方式" }
if ($AutoStart) { Write-Host "  · 已开启开机启动" }
Write-Host "  · 卸载：Windows 设置「应用」→ EIRVAN，或开始菜单「卸载 EIRVAN」"
Write-Host "  · 以上都可在 EIRVAN 设置「关于」→「系统集成」里随时开关"

if (-not $Quiet) {
    $answer = Read-Host "现在打开 EIRVAN？(Y/n)"
    if ($answer -notmatch '^(n|no)$') {
        Start-Process -FilePath $installedExe
    }
}
