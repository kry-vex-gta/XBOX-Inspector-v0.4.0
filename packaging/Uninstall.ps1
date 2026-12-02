# Removes the per-user portable install created by Install.ps1.
param([switch]$Uninstall = $true)
$ErrorActionPreference = 'Stop'
$target = Join-Path $env:LOCALAPPDATA 'XBOX-Inspector'
$lnk = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\XBOX-Inspector.lnk'
if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Recurse -Force }
if (Test-Path -LiteralPath $lnk) { Remove-Item -LiteralPath $lnk -Force }
Write-Host "Removed $target and shortcut (settings in %APPDATA%\XBOX-Inspector are kept)."
