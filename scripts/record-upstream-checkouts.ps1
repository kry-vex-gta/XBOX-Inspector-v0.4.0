param(
    [string]$ProjectRoot = (Split-Path -Parent $PSScriptRoot)
)

# Records the five pinned upstream checkouts used as engine-core references.
# Offline by design: no fetch, no pull. Each checkout must sit at its pinned
# commit; a mismatch stops the script instead of recording another revision.
# Outputs:
#   docs/UPSTREAM-CHECKOUTS.json  (per-file hashes of every selected file)
#   work/upstream-manifest.json   (full provenance record per source)

$ErrorActionPreference = 'Stop'
$upstreamRoot = Join-Path $ProjectRoot 'work\upstream'
$checkoutsOut = Join-Path $ProjectRoot 'docs\UPSTREAM-CHECKOUTS.json'
$manifestOut = Join-Path $ProjectRoot 'work\upstream-manifest.json'

$specs = @(
    [ordered]@{
        name = 'VIctory-xmem'; url = 'https://github.com/lobomfz/VIctory-xmem.git'; branch = 'main'
        commit = 'd04424865976b18bc0eab85f376e8fef1fe71218'
        module = 'xmem'
        selected = @('crates/victory-gpu/src/card_pool.rs', 'crates/victory-gpu/src/gpuvm.rs', 'crates/victory-gpu/src/memory', 'crates/victory-gpu/src/queue', 'crates/victory-gpu/src/pipeline')
        excluded = @('apps/victory (launcher)', 'Wine/RADV/Mesa setup', 'kernel/sysfs setup', 'UI', 'game files')
        adapters = @('crates/xbs-render/src/unified_memory.rs', 'crates/uee-d3d12/src/residency.rs', 'crates/xbs-render/src/pso_queue.rs')
        tests = 'cargo test -p xbs-render -p uee-d3d12'
        inclusion = 'page-granular unified memory, dirty-page tracking and upload budgeting'
        exclusion = 'launcher, Linux driver stack setup and game-specific code are not engine core'
    },
    [ordered]@{
        name = 'mandy'; url = 'https://github.com/ProjectLeonida/mandy.git'; branch = 'main'
        commit = 'a917c54d6aff8c9ef5dda2d8ebf938cb5c693902'
        module = 'mandy'
        selected = @('d3d12/crates/leonida-gpu/src/descriptor', 'd3d12/crates/leonida-gpu/src/frame.rs', 'd3d12/crates/leonida-gpu/src/fence.rs', 'd3d12/crates/leonida-gpu/src/pipeline', 'runtime/shims/dstorage_xs_abi.h', 'runtime/shims/dstorage.cpp')
        excluded = @('launcher/', 'mods/', 'viewer/', 'make_game.py', 'tools/ (asset exporters)', 'game/ manifests', 'shader translator')
        adapters = @('crates/xbs-dstorage-abi/src/lib.rs', 'crates/xbs-shim/src/dstorage.rs', 'crates/xbs-render/src/descriptor_pool.rs', 'crates/uee-d3d12/src/frame.rs')
        tests = 'cargo test -p xbs-dstorage-abi -p xbs-render -p uee-d3d12'
        inclusion = 'Xbox DirectStorage ABI layouts (dstorage_xs_abi.h) and request semantics; descriptor/frame/fence lifetime'
        exclusion = 'launcher, UI, mods, translators and asset tools are not part of the runtime adapter'
    },
    [ordered]@{
        name = 'ReVIctory'; url = 'https://github.com/HendersonC20/revictory.git'; branch = 'main'
        commit = '2701037820d2fc300e69b30b26e841e072d577c3'
        module = 'revictory'
        selected = @('crates/victory-gpu/src/descriptor', 'crates/victory-gpu/src/frame.rs', 'crates/victory-gpu/src/pipeline', 'crates/victory-gpu/src/queue', 'crates/victory-gpu/src/host', 'crates/victory-hle/src/modules/dstorage.rs')
        excluded = @('apps/ (launcher)', 'GUI', 'game-specific HLE modules other than dstorage', 'loader tools')
        adapters = @('crates/xbs-dstorage-abi/src/lib.rs', 'crates/xbs-shim/src/dstorage.rs', 'crates/uee-d3d12/src/queue.rs', 'crates/xbs-render/src/pacing.rs')
        tests = 'cargo test -p xbs-dstorage-abi -p uee-d3d12 -p xbs-render'
        inclusion = 'DirectStorage HLE behaviour cross-check, frame pacing and device diagnostics'
        exclusion = 'launcher, GUI and unrelated HLE modules are not engine core'
    },
    [ordered]@{
        name = 'Leila'; url = 'https://github.com/tshadofr/Leila.git'; branch = 'main'
        commit = '9f22c1ab143fc49abb7dbb12741015423403ca4c'
        module = 'leila'
        selected = @('engine/patches/0006-Leila-the-pipeline-library-keeps-pipelines-whose-sta.patch', 'engine/patches/0014-Leila-the-preload-builds-only-the-pipelines-runs-dre.patch')
        excluded = @('launcher', 'UI', 'game-specific patches', 'loader')
        adapters = @('crates/xbs-render/src/pso_queue.rs')
        tests = 'cargo test -p xbs-render'
        inclusion = 'pipeline prewarm and cache retention policy'
        exclusion = 'only two pipeline-cache patches are engine policy; the rest is launcher/game-specific'
    },
    [ordered]@{
        name = 'victory-amd'; url = 'https://github.com/eikkapine/victory-amd.git'; branch = 'main'
        commit = 'a60ac13880928c61c1cc3013b07ae1781039bbc1'
        module = 'victory-amd'
        selected = @('crates/jaxe-gpu/src/descriptor', 'crates/jaxe-gpu/src/frame.rs', 'crates/jaxe-gpu/src/memory.rs', 'crates/jaxe-gpu/src/pipeline', 'crates/jaxe-gpu/src/queue')
        excluded = @('launcher', 'UI', 'AMD driver setup scripts', 'game files')
        adapters = @('crates/uee-d3d12/src/memory.rs', 'crates/xbs-render/src/pacing.rs')
        tests = 'cargo test -p uee-d3d12 -p xbs-render'
        inclusion = 'AMD-isolated VRAM budget and neutral pacing (profile victory-amd only, never default)'
        exclusion = 'driver/OS setup and launcher are outside the engine'
    }
)

function Get-SelectedHashes($checkout, $selected) {
    $files = foreach ($item in $selected) {
        $path = Join-Path $checkout ($item -replace '/', '\')
        if (Test-Path -LiteralPath $path -PathType Container) {
            Get-ChildItem -LiteralPath $path -Recurse -File
        } elseif (Test-Path -LiteralPath $path -PathType Leaf) {
            Get-Item -LiteralPath $path
        } else {
            throw "selected path missing in checkout: $path"
        }
    }
    foreach ($file in ($files | Sort-Object FullName -Unique)) {
        [ordered]@{
            path = $file.FullName.Substring($checkout.Length).TrimStart('\').Replace('\', '/')
            size = $file.Length
            sha256 = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        }
    }
}

$checkouts = @()
$sources = @()
foreach ($spec in $specs) {
    $checkout = Join-Path $upstreamRoot $spec.name
    if (-not (Test-Path -LiteralPath (Join-Path $checkout '.git'))) {
        throw "missing checkout: $checkout"
    }
    $head = (git -C $checkout rev-parse HEAD).Trim()
    if ($head -ne $spec.commit) {
        throw "$($spec.name): pinned $($spec.commit), checkout is at $head"
    }
    $dirty = @(git -C $checkout status --porcelain).Count
    $hashes = @(Get-SelectedHashes $checkout $spec.selected)
    # One digest over the sorted "path<TAB>sha256<LF>" lines: the checkout hash manifest.
    $lines = ($hashes | ForEach-Object { "$($_.path)`t$($_.sha256)`n" }) -join ''
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $digest = ($sha.ComputeHash([System.Text.Encoding]::UTF8.GetBytes($lines)) | ForEach-Object { $_.ToString('x2') }) -join ''
    $adapters = foreach ($adapter in $spec.adapters) {
        $path = Join-Path $ProjectRoot ($adapter -replace '/', '\')
        [ordered]@{
            path = $adapter
            sha256 = if (Test-Path -LiteralPath $path) { (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant() } else { $null }
        }
    }
    $checkouts += [ordered]@{
        name = $spec.name; url = $spec.url; commit = $spec.commit; checkout_path = $checkout; selected_files = $hashes
    }
    $sources += [ordered]@{
        name = $spec.name
        repository_url = $spec.url
        commit_sha = $spec.commit
        branch_ref = $spec.branch
        checkout_head = $head
        checkout_clean = ($dirty -eq 0)
        checkout_hash_manifest = $digest
        selected_module = $spec.module
        selected_files = $hashes
        excluded = $spec.excluded
        local_adapter_files = @($adapters)
        test_command = $spec.tests
        reason_for_inclusion = $spec.inclusion
        reason_for_exclusion = $spec.exclusion
        update_check = 'not performed: offline run; the existing pinned checkout was verified instead'
    }
}

New-Item -ItemType Directory -Force -Path (Split-Path -Parent $manifestOut) | Out-Null
[ordered]@{
    schema = 'xbox-inspector-upstream-checkouts/1'
    checked_at = [DateTime]::UtcNow.ToString('o')
    project = $ProjectRoot
    sources = $checkouts
} | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $checkoutsOut -Encoding UTF8

[ordered]@{
    schema = 'xbox-inspector-upstream-manifest/2'
    checked_at = [DateTime]::UtcNow.ToString('o')
    network = 'unavailable by policy for this run; pinned checkouts verified locally'
    policy = [ordered]@{
        integration = 'adapted-engine-core'
        vendored_full_repositories = $false
        launchers_and_gui = $false
        package_gate = 'deny-by-default'
        authorization_bypass = $false
    }
    sources = $sources
} | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $manifestOut -Encoding UTF8

Write-Output "written: $checkoutsOut"
Write-Output "written: $manifestOut"
