# EIRVAN uninstaller.
#
# Preferred path is Windows 设置「应用」→ EIRVAN (or the Start-menu
# "卸载 EIRVAN" shortcut), which runs the installed exe with
# --uninstall. This script is the same thing for when the
# shortcuts are already gone: it asks the installed exe to
# unregister everything and delete its install folder.
# User data (%APPDATA%\EIRVAN: settings, layout) is kept.
[CmdletBinding()]
param(
    [switch]$Quiet
)

$ErrorActionPreference = 'Stop'
$installDir = Join-Path $env:LOCALAPPDATA 'Programs\EIRVAN'
$installedExe = Join-Path $installDir 'eirvan.exe'

if (-not (Test-Path -LiteralPath $installedExe)) {
    Write-Host "没找到已安装的 EIRVAN（$installedExe），可能已经卸载。" -ForegroundColor Yellow
    if (-not $Quiet) { Read-Host "按回车退出" }
    exit 0
}

if (-not $Quiet) {
    $answer = Read-Host "卸载 EIRVAN？文件关联、右键菜单、开机启动、快捷方式和程序本身会被清掉；设置与文档数据保留。(y/N)"
    if ($answer -notmatch '^(y|yes)$') {
        Write-Host "已取消。"
        exit 0
    }
}

# Stop a running copy from the install folder so it can delete
# itself; the exe schedules the folder deletion after it exits.
Get-Process -Name 'eirvan' -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -eq $installedExe } |
    Stop-Process -Force

& $installedExe --uninstall
if ($LASTEXITCODE -ne 0) {
    Write-Host "卸载失败（退出码 $LASTEXITCODE）。" -ForegroundColor Red
    if (-not $Quiet) { Read-Host "按回车退出" }
    exit $LASTEXITCODE
}

Write-Host "EIRVAN 已卸载。设置与文档数据保留在 $env:APPDATA\EIRVAN，重装后还在。" -ForegroundColor Green
if (-not $Quiet) { Read-Host "按回车退出" }
