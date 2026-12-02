param(
    [string]$PackageRoot = "<package-root>",
    [string]$ReportDir = '',
    [switch]$SkipBuild,
    [switch]$SelfTest,
    # Test-only fault injection: corrupt the staged copy before verification.
    [switch]$InjectHashMismatch
)

# Builds the release Inspector, embeds the freshly built shim, and stages the
# single delivery file Inspector.exe into the package root.
#
# Never launches the game or Inspector in launch mode. Writes nothing into the
# package root except Inspector.exe (via a temporary file that is renamed into
# place only after its SHA-256 matches), and proves it: the game executable's
# SHA-256, the size/time of every RPF/XVD file and the DLL list are recorded
# before and after.
#
# Exit codes: 0 staged, 3 package_gate_failure, 4 destination in use,
#             5 hash mismatch, 1 any other failure.
# -SelfTest runs every scenario against throw-away fixture packages in %TEMP%.

$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$releaseDir = Join-Path $projectRoot 'target\release'
$sourceExe = Join-Path $releaseDir 'XBOX-Inspector.exe'
$builtShim = Join-Path $releaseDir 'xbs_shim.dll'
$embeddedShim = Join-Path $projectRoot 'crates\xbs-app\assets\xbs_shim.dll'
$workRoot = if ($ReportDir) { $ReportDir } else { Join-Path $projectRoot 'work' }
$reportPath = Join-Path $workRoot 'staging-report.json'
$hashesPath = Join-Path $workRoot 'artifact-hashes.json'

function Sha256([string]$path) {
    (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Write-Report($report) {
    New-Item -ItemType Directory -Force -Path $workRoot | Out-Null
    $report | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $reportPath -Encoding UTF8
}

# ---------------------------------------------------------------------------
# Self-test: every outcome on fixtures, the real package root is not touched.
# ---------------------------------------------------------------------------
if ($SelfTest) {
    if (-not (Test-Path -LiteralPath $sourceExe)) { throw "self-test needs a release build: $sourceExe" }
    $base = Join-Path $env:TEMP ("xbs-stage-selftest-" + [Guid]::NewGuid().ToString('N'))
    $reports = Join-Path $base 'reports'
    New-Item -ItemType Directory -Force -Path $reports | Out-Null
    function New-Fixture([string]$name, [string[]]$files) {
        $dir = Join-Path $base $name
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        foreach ($f in $files) { Set-Content -LiteralPath (Join-Path $dir $f) -Value "fixture $f" -Encoding ASCII }
        $dir
    }
    function Invoke-Stage([string]$root, [string[]]$extra) {
        $argsList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $PSCommandPath, '-SkipBuild', '-PackageRoot', $root, '-ReportDir', $reports) + $extra
        $p = Start-Process -FilePath 'powershell.exe' -ArgumentList $argsList -Wait -PassThru -WindowStyle Hidden
        $p.ExitCode
    }
    $full = @('MicrosoftGame.Config', 'appxmanifest.xml', 'game_scarlett_master.exe')
    $results = @()
    $results += [ordered]@{ name = 'missing_root'; expected = 3; actual = (Invoke-Stage (Join-Path $base 'absent') @()) }
    $noEntry = New-Fixture 'no-entry' @('MicrosoftGame.Config', 'appxmanifest.xml')
    $results += [ordered]@{ name = 'missing_entry'; expected = 3; actual = (Invoke-Stage $noEntry @()) }
    $locked = New-Fixture 'locked' $full
    Set-Content -LiteralPath (Join-Path $locked 'Inspector.exe') -Value 'previous' -Encoding ASCII
    $handle = [System.IO.File]::Open((Join-Path $locked 'Inspector.exe'), 'Open', 'Read', 'None')
    try { $code = Invoke-Stage $locked @() } finally { $handle.Dispose() }
    $intact = (Get-Content -LiteralPath (Join-Path $locked 'Inspector.exe') -Raw).Trim() -eq 'previous'
    $results += [ordered]@{ name = 'locked_destination'; expected = 4; actual = $code; previous_file_intact = $intact }
    $mismatch = New-Fixture 'mismatch' $full
    Set-Content -LiteralPath (Join-Path $mismatch 'Inspector.exe') -Value 'previous' -Encoding ASCII
    $code = Invoke-Stage $mismatch @('-InjectHashMismatch')
    $intact = (Get-Content -LiteralPath (Join-Path $mismatch 'Inspector.exe') -Raw).Trim() -eq 'previous'
    $leftover = @(Get-ChildItem -LiteralPath $mismatch -Filter '*.staging').Count -eq 0
    $results += [ordered]@{ name = 'hash_mismatch'; expected = 5; actual = $code; previous_file_intact = $intact; no_partial_file = $leftover }
    $success = New-Fixture 'success' $full
    $code = Invoke-Stage $success @()
    $staged = Join-Path $success 'Inspector.exe'
    $same = (Test-Path -LiteralPath $staged) -and ((Sha256 $staged) -eq (Sha256 $sourceExe))
    $onlyExe = @(Get-ChildItem -LiteralPath $success -File | Where-Object { $_.Name -notin ($full + 'Inspector.exe') }).Count -eq 0
    $results += [ordered]@{ name = 'success'; expected = 0; actual = $code; hash_matches = $same; only_inspector_added = $onlyExe }
    $passed = 0
    foreach ($r in $results) {
        $ok = ($r.actual -eq $r.expected)
        foreach ($k in @('previous_file_intact', 'no_partial_file', 'hash_matches', 'only_inspector_added')) {
            if ($r.Contains($k)) { $ok = $ok -and $r[$k] }
        }
        $r.passed = $ok
        if ($ok) { $passed++ }
        Write-Output ("{0} {1} (exit {2}, expected {3})" -f ($(if ($ok) { 'PASS' } else { 'FAIL' })), $r.name, $r.actual, $r.expected)
    }
    $selfReport = Join-Path (Join-Path $projectRoot 'work') 'staging-selftest.json'
    [ordered]@{
        schema = 'xbox-inspector-staging-selftest/1'
        timestamp_utc = [DateTime]::UtcNow.ToString('o')
        fixture_root = $base
        real_package_root_touched = $false
        results = $results
        passed = $passed
        total = $results.Count
    } | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $selfReport -Encoding UTF8
    Remove-Item -LiteralPath $base -Recurse -Force -ErrorAction SilentlyContinue
    Write-Output "staging self-test: $passed/$($results.Count) passed · $selfReport"
    if ($passed -ne $results.Count) { exit 1 } else { exit 0 }
}

# ---------------------------------------------------------------------------
# Staging
# ---------------------------------------------------------------------------

# Native tools write progress to stderr; with ErrorActionPreference=Stop,
# Windows PowerShell 5.1 would turn that into a terminating error. Judge them
# by their exit code instead.
function Invoke-Native([string]$what, [scriptblock]$command) {
    $saved = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { & $command 2>&1 | ForEach-Object { "$_" } | Out-Host } finally { $ErrorActionPreference = $saved }
    if ($LASTEXITCODE -ne 0) { throw "$what failed with exit code $LASTEXITCODE" }
}

function Fail-Gate([string]$why) {
    Write-Report ([ordered]@{
        schema = 'xbox-inspector-staging/3'
        timestamp_utc = [DateTime]::UtcNow.ToString('o')
        classification = 'package_gate_failure'
        reason = $why
        package_root = $PackageRoot
        staged = $false
        launched = $false
    })
    [Console]::Error.WriteLine("package_gate_failure: $why (nothing was copied)")
    exit 3
}

# --- package detection (deny by default) -------------------------------------
if (-not (Test-Path -LiteralPath $PackageRoot -PathType Container)) {
    Fail-Gate "package root does not exist: $PackageRoot"
}
foreach ($required in @('MicrosoftGame.Config', 'appxmanifest.xml', 'game_scarlett_master.exe')) {
    if (-not (Test-Path -LiteralPath (Join-Path $PackageRoot $required) -PathType Leaf)) {
        Fail-Gate "$required not found in $PackageRoot"
    }
}
$PackageRoot = (Resolve-Path -LiteralPath $PackageRoot).Path
$destinationExe = Join-Path $PackageRoot 'Inspector.exe'
$stagingFile = "$destinationExe.staging"
$gameExe = Join-Path $PackageRoot 'game_scarlett_master.exe'

function Snapshot-Package {
    [ordered]@{
        game_exe_sha256 = Sha256 $gameExe
        archives = @(Get-ChildItem -LiteralPath $PackageRoot -File |
            Where-Object { $_.Extension -in '.rpf', '.xvd' } |
            Sort-Object Name |
            ForEach-Object { [ordered]@{ name = $_.Name; size = $_.Length; last_write_utc = $_.LastWriteTimeUtc.ToString('o') } })
        dlls = @(Get-ChildItem -LiteralPath $PackageRoot -File -Filter '*.dll' | Sort-Object Name | ForEach-Object { $_.Name })
    }
}

function Snapshot-Gate {
    @(Get-ChildItem -LiteralPath (Join-Path $projectRoot 'crates\package-gate\src') -File -Recurse |
        Sort-Object FullName |
        ForEach-Object { [ordered]@{ path = $_.FullName.Substring($projectRoot.Length + 1); sha256 = Sha256 $_.FullName } })
}

# Can the destination be replaced right now? Opening it without sharing fails
# while any process (a running Inspector, an antivirus scan) holds it.
function Test-DestinationFree {
    if (-not (Test-Path -LiteralPath $destinationExe)) { return $true }
    try {
        $h = [System.IO.File]::Open($destinationExe, 'Open', 'ReadWrite', 'None')
        $h.Dispose()
        return $true
    } catch {
        return $false
    }
}

$running = @(Get-Process -Name 'game_scarlett_master' -ErrorAction SilentlyContinue)
$before = Snapshot-Package
$gateBefore = Snapshot-Gate

Push-Location -LiteralPath $projectRoot
try {
    if (-not $SkipBuild) {
        # 1. build the workspace (the shim is built with the workspace's unified
        #    features, which a `-p xbs-shim` build would not match),
        # 2. embed that shim, 3. rebuild so the app carries the new asset.
        Invoke-Native 'release build (shim)' { cargo build --release --locked --offline }
        Copy-Item -LiteralPath $builtShim -Destination $embeddedShim -Force
        # include_bytes! is tracked by cargo, but touch the includer as well so a
        # same-size asset with an old timestamp cannot be missed.
        (Get-Item -LiteralPath (Join-Path $projectRoot 'crates\xbs-app\src\launch.rs')).LastWriteTime = Get-Date
        Invoke-Native 'release build' { cargo build --release --locked --offline }
    }
    if (-not (Test-Path -LiteralPath $sourceExe)) { throw "release binary not found: $sourceExe" }

    # 4. the embedded shim is the one just built (static query, no launch).
    $builtShimSha = Sha256 $builtShim
    $assetSha = Sha256 $embeddedShim
    if ($builtShimSha -ne $assetSha) { throw "embedded asset $assetSha != built shim $builtShimSha" }
    $embedded = (& $sourceExe embedded-info | Out-String | ConvertFrom-Json)
    $embeddedSha = $embedded.'xbs_shim.dll'.sha256
    if ($embeddedSha -ne $builtShimSha) { throw "Inspector embeds $embeddedSha, built shim is $builtShimSha" }
    $sourceHash = Sha256 $sourceExe

    # 5. destination: never kill the holder, never write a partial file.
    if (-not (Test-DestinationFree)) {
        $holders = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -and ($_.Path -ieq $destinationExe) } | ForEach-Object { $_.Id })
        Write-Report ([ordered]@{
            schema = 'xbox-inspector-staging/3'
            timestamp_utc = [DateTime]::UtcNow.ToString('o')
            classification = 'staging_blocked_destination_in_use'
            reason = "$destinationExe is open in another process$(if ($holders.Count) { ' (PID ' + ($holders -join ', ') + ')' })"
            package_root = $PackageRoot
            built = [ordered]@{ path = $sourceExe; sha256 = $sourceHash; bytes = (Get-Item -LiteralPath $sourceExe).Length }
            embedded = $embedded
            game_exe_sha256 = $before.game_exe_sha256
            staged = $false
            launched = $false
        })
        [Console]::Error.WriteLine("staging blocked: $destinationExe is in use. Close it and run this script again.")
        exit 4
    }

    # 6. copy to a temporary name, verify, then rename into place.
    Copy-Item -LiteralPath $sourceExe -Destination $stagingFile -Force
    if ($InjectHashMismatch) { Add-Content -LiteralPath $stagingFile -Value 'x' -Encoding ASCII }
    $stagedHash = Sha256 $stagingFile
    if ($stagedHash -ne $sourceHash) {
        Remove-Item -LiteralPath $stagingFile -Force -ErrorAction SilentlyContinue
        Write-Report ([ordered]@{
            schema = 'xbox-inspector-staging/3'
            timestamp_utc = [DateTime]::UtcNow.ToString('o')
            classification = 'staging_hash_mismatch'
            reason = "copy $stagedHash != source $sourceHash; destination left unchanged"
            package_root = $PackageRoot
            staged = $false
            launched = $false
        })
        [Console]::Error.WriteLine("staging hash mismatch: destination left unchanged")
        exit 5
    }
    try {
        Move-Item -LiteralPath $stagingFile -Destination $destinationExe -Force
    } catch {
        Remove-Item -LiteralPath $stagingFile -Force -ErrorAction SilentlyContinue
        [Console]::Error.WriteLine("staging blocked while renaming: $($_.Exception.Message)")
        exit 4
    }
    $destinationHash = Sha256 $destinationExe
    if ($destinationHash -ne $sourceHash) { throw "staged binary hash mismatch after rename: $destinationHash" }

    # 7-9. the package and the gate sources are unchanged.
    $after = Snapshot-Package
    $gateAfter = Snapshot-Gate
    $packageUnchanged = ($before | ConvertTo-Json -Depth 5) -eq ($after | ConvertTo-Json -Depth 5)
    $gateUnchanged = ($gateBefore | ConvertTo-Json -Depth 5) -eq ($gateAfter | ConvertTo-Json -Depth 5)
    $newDlls = @($after.dlls | Where-Object { $_ -notin $before.dlls })
    if (-not $packageUnchanged) { throw "package root changed during staging (game exe, archives or DLLs)" }
    if ($newDlls.Count -gt 0) { throw "DLLs appeared next to the delivery EXE: $($newDlls -join ', ')" }

    $artifacts = [ordered]@{
        schema = 'xbox-inspector-artifact-hashes/1'
        timestamp_utc = [DateTime]::UtcNow.ToString('o')
        'Inspector.exe' = [ordered]@{ path = $destinationExe; sha256 = $destinationHash; bytes = (Get-Item -LiteralPath $destinationExe).Length }
        'target/release/XBOX-Inspector.exe' = [ordered]@{ path = $sourceExe; sha256 = $sourceHash }
        'target/release/xbs_shim.dll' = [ordered]@{ path = $builtShim; sha256 = $builtShimSha }
        'crates/xbs-app/assets/xbs_shim.dll' = [ordered]@{ path = $embeddedShim; sha256 = $assetSha }
        embedded = $embedded
        game_scarlett_master_exe = [ordered]@{ before = $before.game_exe_sha256; after = $after.game_exe_sha256 }
        package_gate_sources = $gateAfter
    }
    New-Item -ItemType Directory -Force -Path $workRoot | Out-Null
    $artifacts | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $hashesPath -Encoding UTF8

    Write-Report ([ordered]@{
        schema = 'xbox-inspector-staging/3'
        timestamp_utc = [DateTime]::UtcNow.ToString('o')
        classification = 'staged'
        package_root = $PackageRoot
        source = $sourceExe
        destination = $destinationExe
        delivery_artifacts = @([ordered]@{ name = 'Inspector.exe'; path = $destinationExe; sha256 = $destinationHash })
        artifact_hashes = $hashesPath
        package_files_written = @('Inspector.exe')
        game_exe_sha256_before = $before.game_exe_sha256
        game_exe_sha256_after = $after.game_exe_sha256
        archives_and_dlls_unchanged = $packageUnchanged
        package_gate_sources_unchanged = $gateUnchanged
        game_process_running_during_staging = ($running.Count -gt 0)
        staged = $true
        launched = $false
    })
    Write-Output "staged:   $destinationExe"
    Write-Output "sha256:   $destinationHash"
    Write-Output "shim:     $builtShimSha"
    Write-Output "game exe: $($after.game_exe_sha256) (unchanged: $packageUnchanged)"
    Write-Output "report:   $reportPath"
    Write-Output "hashes:   $hashesPath"
}
finally {
    Pop-Location
}
