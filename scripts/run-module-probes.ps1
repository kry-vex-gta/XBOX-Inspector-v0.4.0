param(
    [string]$PackageRoot = "<package-root>",
    [int]$WaitSeconds = 5,
    [switch]$NoDebug
)

$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$inspector = Join-Path $PackageRoot 'Inspector.exe'
$outRoot = Join-Path $projectRoot 'work\module-probes'
$localWork = if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'XBOX-Inspector\work' } else { Join-Path $env:TEMP 'XBOX-Inspector-work' }
$profiles = @('xmem', 'mandy', 'revictory', 'leila', 'victory-amd')

if (-not (Test-Path -LiteralPath $inspector)) { throw "Inspector.exe not found: $inspector" }
if (-not (Test-Path -LiteralPath (Join-Path $PackageRoot 'game_scarlett_master.exe'))) { throw "game package not found: $PackageRoot" }
New-Item -ItemType Directory -Force -Path $outRoot | Out-Null

$rows = foreach ($profile in $profiles) {
    $consoleLog = Join-Path $outRoot ($profile + '.console.log')
    $args = @('launch', '.', '--module', $profile, '--wait', $WaitSeconds)
    if (-not $NoDebug) { $args += '--debug' }
    Push-Location -LiteralPath $PackageRoot
    try {
        & $inspector @args *> $consoleLog
        $exitCode = $LASTEXITCODE
    }
    finally {
        Pop-Location
    }
    $report = Get-ChildItem -LiteralPath $localWork -File -Filter ('launch-*-' + $profile + '.json') -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    $json = if ($report) { Get-Content -Raw -LiteralPath $report.FullName | ConvertFrom-Json } else { $null }
    [ordered]@{
        module = $profile
        source = $json.module_source
        exit_code = $exitCode
        category = $json.category
        last_stage = $json.last_stage
        present_count = $json.present_count
        first_chance_count = $json.first_chance_count
        outcome = $json.outcome
        console_log = $consoleLog
        launch_report = if ($report) { $report.FullName } else { $null }
        crash_report = if ($json -and $json.category -eq 'access_violation') { Join-Path (Split-Path $json.stage_events) 'crash.json' } else { $null }
    }
}

$summary = [ordered]@{
    schema = 'xbox-inspector-module-probes/1'
    package_root = (Resolve-Path -LiteralPath $PackageRoot).Path
    inspector = (Resolve-Path -LiteralPath $inspector).Path
    frame_generation = 'disabled'
    profiles = @($rows)
}
$summaryPath = Join-Path $outRoot 'summary.json'
$summary | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $summaryPath -Encoding UTF8
$summary | ConvertTo-Json -Depth 8
Write-Output "summary: $summaryPath"
