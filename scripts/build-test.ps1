param(
    [string]$Binutils = "C:\msys64\mingw64\bin",
    [string]$TargetDir,
    [switch]$SkipTests
)
# One command: offline release build, workspace tests, selftest, GPU proof,
# legacy runtime proof, artifact hashes. Writes evidence under work/.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
if (-not (Test-Path -LiteralPath $cargo)) { $cargo = 'cargo' }
if ($Binutils -and (Test-Path -LiteralPath $Binutils)) { $env:PATH = "$Binutils;$env:PATH" }
if (-not (Get-Command dlltool.exe -ErrorAction SilentlyContinue)) {
    throw "dlltool.exe not found; pass -Binutils <dir containing dlltool.exe>"
}
$stamp = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
$logs = Join-Path $root 'work\logs'
$evidence = Join-Path $root 'work\evidence'
New-Item -ItemType Directory -Force -Path $logs, $evidence | Out-Null
$testLog = Join-Path $logs "tests-$stamp.log"

# Native tools write progress to stderr; with ErrorActionPreference=Stop that would
# abort the script, so run tools in Continue mode and branch on $LASTEXITCODE.
function Invoke-Tool {
    param([scriptblock]$Block, [string]$What)
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { $global:LASTEXITCODE = 0; & $Block } finally { $ErrorActionPreference = $previous }
    if ($LASTEXITCODE -ne 0) { throw "$What failed with exit code $LASTEXITCODE" }
}

Push-Location -LiteralPath $root
try {
    if ($TargetDir) { $env:CARGO_TARGET_DIR = [IO.Path]::GetFullPath($TargetDir, $root) }
    $targetRoot = if ($TargetDir) { [IO.Path]::GetFullPath($TargetDir, $root) } else { Join-Path $root 'target' }
    Write-Host "[1/6] cargo build --release --locked --offline"
    Invoke-Tool { & $cargo build --release --locked --offline } 'release build'

    if (-not $SkipTests) {
        Write-Host "[2/6] cargo test --workspace --release --locked --offline"
        $previous = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        try {
            & $cargo test --workspace --release --locked --offline 2>&1 | Tee-Object -FilePath $testLog
        } finally { $ErrorActionPreference = $previous }
        if ($LASTEXITCODE -ne 0) { throw "workspace tests failed with exit code $LASTEXITCODE" }
    }

    $exe = Join-Path $targetRoot 'release\XBOX-Inspector.exe'
    $uee = Join-Path $targetRoot 'release\uee.exe'
    Write-Host "[3/6] selftest (app line, expect 10/10)"
    $self = Invoke-Tool { & $exe selftest 2>&1 } 'selftest'
    $self | Tee-Object -FilePath (Join-Path $evidence "selftest-$stamp.log") | Out-Null
    if (($self -join "`n") -notmatch '10/10') { throw 'selftest did not report 10/10' }

    Write-Host "[4/6] uee selftest + gpu-proof (D3D12 vs CPU oracle)"
    Invoke-Tool { & $uee selftest } 'uee selftest' | Out-Null
    $proofLog = Join-Path $evidence "gpu-proof-$stamp.log"
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & $uee gpu-proof 2>&1 | Tee-Object -FilePath $proofLog
    } finally { $ErrorActionPreference = $previous }
    if ($LASTEXITCODE -ne 0) { throw "gpu-proof failed with exit code $LASTEXITCODE" }
    $proofFile = Join-Path $evidence "gpu-proof-$stamp.json"
    Get-ChildItem -Path (Join-Path $root 'work\logs\gpu-proof-*.json') |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1 |
        Copy-Item -Destination $proofFile -Force

    Write-Host "[5/6] runtime-proof (legacy window + Present + readback)"
    $runtimeDir = Join-Path $evidence "runtime-check-$stamp"
    Invoke-Tool { & $exe runtime-proof $runtimeDir } 'runtime-proof' | Out-Null

    Write-Host "[6/6] artifact hashes"
    $artifacts = @($exe, $uee) | ForEach-Object {
        [ordered]@{ path = $_; sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $_).Hash.ToLower() }
    }
    $summary = [ordered]@{
        schema = 'xbox-inspector-build-evidence/1'
        timestamp_unix_ms = $stamp
        git_commit = (& git -C $root rev-parse --short=12 HEAD 2>$null)
        tests_log = $testLog
        selftest_passed = 10
        gpu_proof = $proofFile
        runtime_evidence = (Join-Path $runtimeDir 'runtime-evidence.json')
        artifacts = $artifacts
    }
    $summaryPath = Join-Path $logs "build-$stamp.json"
    $summary | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $summaryPath -Encoding utf8
    Write-Host "build evidence: $summaryPath"
    $artifacts | ForEach-Object { "{0}  {1}" -f $_.sha256, $_.path }
}
finally {
    Remove-Item Env:\CARGO_TARGET_DIR -ErrorAction SilentlyContinue
    Pop-Location
}
