# Portable per-user install for XBOX-Inspector 0.7.0 (no admin, no system changes).
# Copies the unpacked release into %LOCALAPPDATA%\XBOX-Inspector and creates a
# Start Menu shortcut. Does not download anything and does not touch game folders.
param([switch]$Uninstall)
$ErrorActionPreference = 'Stop'
$target = Join-Path $env:LOCALAPPDATA 'XBOX-Inspector'
$shortcutDir = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
$lnk = Join-Path $shortcutDir 'XBOX-Inspector.lnk'

if ($Uninstall) {
    if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Recurse -Force }
    if (Test-Path -LiteralPath $lnk) { Remove-Item -LiteralPath $lnk -Force }
    Write-Host "Removed $target"
    exit 0
}

$source = $PSScriptRoot
if (-not (Test-Path -LiteralPath (Join-Path $source 'bin\XBOX-Inspector.exe'))) {
    $source = Split-Path -Parent $PSScriptRoot
}
if (-not (Test-Path -LiteralPath (Join-Path $source 'bin\XBOX-Inspector.exe'))) {
    throw "Install.ps1 must sit in the unpacked release root (bin\XBOX-Inspector.exe not found at $source)."
}
if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Recurse -Force }
New-Item -ItemType Directory -Force -Path $target | Out-Null
Copy-Item -Path (Join-Path $source '*') -Destination $target -Recurse -Force
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($lnk)
$shortcut.TargetPath = Join-Path $target 'bin\XBOX-Inspector.exe'
$shortcut.WorkingDirectory = $target
$shortcut.Description = 'XBOX-Inspector 0.7.0 - read-only Xbox build inspector + UEE engine'
$shortcut.Save()
Write-Host "Installed to $target"
Write-Host "Shortcut: $lnk"
Write-Host "Uninstall: powershell -ExecutionPolicy Bypass -File `"$target\Uninstall.ps1`" -Uninstall"

