# XBOX-Inspector 0.4.0

XBOX-Inspector is a Windows x64 runtime, graphics, memory, shader, and compatibility toolkit written in Rust.

The project is designed to provide a single-file Windows delivery path for a compatible GTA VI package that contains the expected game executable and package metadata. The repository contains the engineering source code, diagnostics, build materials, reports, and integration documentation.

The project does not contain GTA VI game files, game archives, proprietary assets, account data, credentials, or private package data.

## Quick start for users

Most users only need the Windows delivery artifact:

```text
Inspector.exe
```

The executable is published in the GitHub Release section of this repository. It is not necessary to download or build the complete source tree to use the published Windows artifact.

### Installation

1. Download `Inspector.exe` from the latest compatible GitHub Release.
2. Place `Inspector.exe` in the directory containing the compatible game package and:

```text
game_scarlett_master.exe
```

3. Start `Inspector.exe`.
4. Keep the terminal window open while the runtime initializes.
5. Wait for shader and pipeline preparation on the first run.
6. Continue using the game window created by the runtime.

The executable should be placed beside the package executable. It does not replace or rename the original game executable.

Use the tool only with a game package and software that you are authorized to use. The repository does not provide game content or package files.

## What the single-file delivery does

The published Windows artifact contains the project runtime and embedded compatibility components required by the supported profile.

At startup, the runtime:

1. detects the package root;
2. checks the expected package metadata;
3. locates the configured entry executable;
4. creates an external working directory for logs and reports;
5. initializes the selected Windows x64 and Direct3D 12 profile;
6. loads the embedded engine components;
7. prepares shader and pipeline state data;
8. configures memory, residency, upload, and descriptor services;
9. starts one runtime process;
10. records stage events, errors, frame counters, and performance data.

Runtime work files are written outside the package directory whenever possible. The original game executable and package archives are not replaced by the normal startup path.

## Supported target profile

The primary tested profile is:

```text
Windows x64
Direct3D 12
NVIDIA RTX 5060 8 GB
AMD Ryzen 5 5600X
32 GB system memory
native game resolution
frame generation disabled
```

The runtime is designed around a shared frame, queue, memory, descriptor, and pipeline model. Modules are integrated into one process and one coordinated runtime path; the tool does not intentionally create one independent game process per engine component.

## Frame generation

Frame generation is disabled by default.

Performance reports distinguish between:

- real presented frames;
- ordinary scaling or reconstruction;
- off-screen timing;
- generated or synthetic frames.

The FPS values listed in this document are based on measured presentation events. Off-screen timings and generated-frame counters are not reported as real presentation FPS.

The runtime can use ordinary rendering or game-side scaling when configured, but frame generation remains disabled for the measured baseline.

## Measured results

The following values were measured on the Windows x64 test system described above. Results depend on the selected resolution, shader-cache state, scene, driver version, memory pressure, and pipeline warm-up state.

### Intro and menus

```text
Observed range: approximately 50–775 FPS
Observed median range across runs: approximately 340–610 FPS
```

The wide range reflects menu state, frame pacing, synchronization settings, and different measurement windows.

### First entry into the 3D world

```text
Approximately 0.3–5 FPS during initial pipeline and shader preparation
```

The first entry is the most expensive phase because pipeline states and shader variants may still be created or validated.

### 3D world after pipeline warm-up

```text
Approximately 9.8–9.9 FPS
Approximately 5,300 draw calls per frame in the measured scene
```

### 3D scene with game-side scaling and descriptor interception

```text
Median: approximately 14.6 FPS
Sustained observed range: approximately 14–17.7 FPS
```

These results are measurements from one system and are not a performance guarantee for other hardware or scenes.

Detailed measurements are available in:

```text
reports/STAGE-3-ENGINE.md
```

## Project foundations and integrated sources

XBOX-Inspector is an independent integration project. It uses original code together with selected concepts, interfaces, patches, and engine-core components from multiple public projects.

The integration focuses on runtime, rendering, memory, pipeline, diagnostics, and shader-related components. Complete external launchers, menus, unrelated user interfaces, Linux-only setup code, and game-specific external assets are not included as part of the Windows runtime.

The documented source directions include:

- `VIctory-xmem` — page-oriented memory tracking, residency concepts, dirty-page handling, staging reuse, and memory-budget accounting;
- `mandy` — Direct3D 12 runtime structure, resource and view boundaries, shader translation interfaces, and runtime diagnostics;
- `ReVIctory` — resource lifetime, streaming, frame pacing, device diagnostics, and pipeline preparation;
- `Leila` — source fingerprinting, cache policy, pipeline prewarm workflow, build diagnostics, and reproducible reporting;
- `victory-amd` — hardware-neutral pacing and memory policies with AMD-specific behavior isolated behind a profile;
- `VIctory-NVIDIA` — loader, graphics command translation, memory profiles, and Windows-oriented runtime work;
- `foxhound` — texture retention, held-present behavior, and resource lifetime techniques;
- `belobug` — selected renderer and descriptor-related research components;
- `DexNom` — analyzed shader and texture-streaming components used where compatible with the current architecture;
- `kelvaroq` — selected residency, upload, pacing, and memory-management ideas documented in the attribution files.

The exact origin, selected paths, excluded paths, license, and local changes for each component are documented in:

```text
engine/MODULES.md
third_party/README.md
ATTRIBUTION.md
licenses/
patches/
```

The project does not claim that every upstream project is included in full. Only selected components and documented adaptations are present.

## Repository layout

| Path | Description |
|---|---|
| `crates/xbs-app/` | Windows application, orchestration, staging, diagnostics, and reporting |
| `crates/xbs-core/` | Shared platform-neutral runtime logic |
| `crates/xbs-render/` | Memory, residency, upload, resource, and rendering support |
| `crates/xbs-shader/` | Shader extraction, translation, validation, and reporting |
| `crates/xbs-shim/` | Compatibility and diagnostic shim components |
| `crates/xbs-dstorage-abi/` | DirectStorage ABI declarations and validation |
| `crates/uee-*` | Engine and Direct3D 12 support crates |
| `crates/package-gate/` | Package validation and deny-by-default gate logic |
| `engine/` | `xbs-engine` source tree |
| `third_party/` | Imported or adapted third-party components and notices |
| `licenses/` | Dependency and component license records |
| `patches/` | Integration patches and engineering notes |
| `scripts/` | Build, staging, verification, and diagnostic scripts |
| `docs/` | Architecture, ABI, build, and runtime documentation |
| `reports/` | Reproducible test, audit, and benchmark reports |
| `assets/` | Build-time and embedded runtime resources |

## Build from source

Recommended environment:

- Windows x64;
- Rust toolchains listed in `rust-toolchain.toml`;
- MinGW-w64 where required by the selected target;
- Windows SDK and DirectX shader tooling;
- PowerShell;
- a Direct3D 12-capable GPU for graphics validation.

Run the workspace checks:

```powershell
cargo fmt --all -- --check
cargo check --workspace --locked
cargo test --workspace --locked --offline
cargo build --release --locked
```

To build the engine component:

```powershell
Set-Location engine
cargo build --release --locked
Set-Location ..
```

To stage a Windows delivery artifact:

```powershell
powershell -ExecutionPolicy Bypass `
  -File scripts\stage-inspector.ps1 `
  -PackageRoot "<package-root>"
```

The exact output depends on the installed Rust toolchain, Windows SDK, target triple, and host system.

## Diagnostic commands

Available commands depend on the build profile:

```text
scan
exe-check
crt-audit
static-audit
abi-selftest
embedded-info
bench
compile-shaders
launch
```

Commands that require a package root must receive that path explicitly. No personal machine path is embedded in the public source documentation.

## Reports and failure classes

Runtime reports should distinguish between:

```text
compile_error
unit_test_failure
fixture_failure
package_gate_failure
missing_module
shim_load_failure
memory_failure
storage_failure
d3d12_device_failure
swap_chain_failure
present_failure
first_frame_failure
access_violation
unsupported_platform_feature
runtime_failure
```

A reproducible report should include:

- the command used;
- the selected profile;
- the operating system and target architecture;
- the runtime stage reached;
- the result class;
- the relevant log and artifact paths;
- the SHA-256 value of generated delivery artifacts where applicable.

## Architecture

The runtime uses shared state for frame, queue, memory, descriptor, and pipeline management.

The intended frame model is:

```text
FrameContext
├── command allocator
├── command list
├── frame fence
├── upload batch
├── pipeline wait state
├── dirty-page state
└── present state
```

The intended queue model is:

```text
GpuQueue
├── command submission
├── completion tracking
├── fence synchronization
├── pending resource transitions
├── pipeline work
└── device-removed state
```

Subsystems are expected to use shared services rather than creating hidden independent frame or residency systems.

## Performance reporting rules

Every published benchmark should identify:

- CPU model;
- GPU model and VRAM size;
- system memory;
- resolution;
- scaling mode;
- frame-generation state;
- shader-cache state;
- warm-up duration;
- number of measured frames;
- average, median, minimum, and percentile frame times.

A result from one computer is not a performance guarantee for another computer.

## Source and license information

This repository contains components under multiple licenses.

GPL-covered engine and translator components are distributed under:

```text
GNU General Public License, version 3 or later
GPL-3.0-or-later
```

Independent crates retain their own declared licenses where applicable, including MIT for components that explicitly carry an MIT license.

Third-party dependencies and imported components retain their original license terms. Review:

```text
LICENSE
engine/LICENSE
licenses/
third_party/
ATTRIBUTION.md
engine/MODULES.md
```

The root `LICENSE` file contains the GPL-3.0-or-later text used for GPL-covered project components.

## Security and private data

Do not commit the following to a public repository:

- credentials;
- access tokens;
- private keys;
- absolute personal paths;
- memory dumps;
- private package files;
- proprietary game assets;
- private runtime logs.

For sensitive findings, provide a minimal reproducible description without attaching private runtime artifacts.

## Contributing

Contributions should:

- preserve copyright and license notices;
- document the origin of imported code;
- identify modified components;
- avoid machine-specific paths;
- include reproducible test commands;
- preserve package-gate behavior;
- keep platform-specific code isolated;
- update public interface documentation;
- avoid unverified performance claims.

## Acknowledgement

XBOX-Inspector is maintained as an independent engineering project. The names of external projects and contributors are used only to identify source provenance, technical references, or integrated components where documented.

The project is not presented as an official product of Microsoft, Rockstar Games, Xbox, NVIDIA, AMD, or any upstream project listed in the attribution files.
