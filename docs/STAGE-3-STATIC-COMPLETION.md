# Stage 3 — static completion (2026-12-02)

The work order asked for static work only. During the session the user lifted the launch restriction. After the static work, **three real launches** were therefore run (`--module unified --wait 120 --debug`). Their results are reported below as runtime evidence and are kept apart from the static results.

## Status per area

| Area | implemented | statically_verified | unit_tested | integration_tested | release_built | staged |
|---|---|---|---|---|---|---|
| DirectStorage ABI (`xbs-dstorage-abi`) | yes | yes (compile-time offsets, `abi-selftest` 22/22) | yes (15 tests) | yes (real run: 25 queues, 12 files, 48+ requests forwarded, 0 refusals, no `dstoragecore` crash) | yes | yes |
| DirectStorage proxies (`xbs-shim/src/dstorage.rs`) | yes | yes | indirectly through the ABI crate (the shim crate has `test = false`) | yes (same run) | yes | yes (embedded) |
| Classification (19 codes) | yes | yes | yes | yes (real run: `swap_chain_failure`, not `access_violation`) | yes | yes |
| Present/FPS state machine | yes | yes | yes | yes (real run: `present_count 0`, hashes `null`, `fps_status unavailable`) | yes | yes |
| Frame generation off | yes | yes | yes | yes (child env `XBS_FRAME_GENERATION=off`) | yes | yes |
| CRT audit | yes | yes (`crt-audit`: no mismatch) | yes | yes (debugger load paths) | yes | yes |
| Staging | yes | yes | `-SelfTest` 5/5, `staging-selftest` 8/8 | yes | — | yes |
| Upstream manifest | yes | yes (5 pinned commits, clean checkouts) | yes (deterministic digest test) | — | — | — |

Runtime state (true, measured):
- `not_frame_confirmed`;
- `fps_unavailable`;
- the window, swap chain, Present and first frame are **not** confirmed. The game's window stays white; see "White window".

## Problems found and fixed in this pass

1. **Console factory IID — my regression from stage 2.**
   - The byte constant had Data2 reversed (`d4 5f` instead of `5f d4`), so the factory proxy never engaged and the title received `E_NOTIMPL` for DirectStorage.
   - The constant now lives in `xbs-dstorage-abi`. It is checked against the words the title passes, as journalled: `62959d11 4884d45f 86f7a3a0 ae43a22e`.
   - The real IID is `62959d11-d45f-4884-a0a3-f7862ea243ae`.
2. **DirectStorage bounds**
   - Integer overflow of `FileOffset+SourceSize`, of the destination range and of the memory-source range is refused.
   - The staging-buffer budget (`SetStagingBufferSize`, default 32 MiB) is enforced for file requests.
   - Request names are passed to the runtime only when NUL-terminated within 64 readable bytes.
   - Source and destination ranges are checked region by region before forwarding, including console reservations that are committed on demand.
3. **zlib** is decoded through `miniz_oxide::inflate::core` with a fixed-size output buffer. Rejected: a bad header, truncated input, trailing bytes after the Adler-32 trailer, output larger or smaller than `DestinationSize`, and anything above the 1 GiB request cap. No partial result is ever written.
4. **Layout assertions** added for the desktop `DSTORAGE_REQUEST_OPTIONS` (16 bytes) and for the alignment of every copied structure.
5. **False Present.** `present_count` used to count any journal record containing "present". It now counts only explicit `swapchain.Present` records.
6. **Frame evidence**
   - Hashes are `null` until a readback happens.
   - A `source` field (`target_process`, `fixture`, `none`) keeps fixture evidence from ever confirming a target frame.
   - `occluded` and `resize_pending` were added, with a `present_state` machine.
   - `fps_status` is reported, and the targets are 60 / 1 / 5 / 10 / 15–20.
7. **Staging**
   - The copy goes to a temporary file and is renamed into place only after the SHA-256 matches, so a failure never leaves a partial copy.
   - A busy destination is detected by opening the file itself, not only by process path. The holding process is never killed.
   - `artifact-hashes.json` is written.
   - `-SelfTest` covers missing root, missing entry, locked destination, hash mismatch and success, all on fixture packages.
8. **Static commands** added: `abi-selftest`, `staging-selftest`, `static-audit` (besides `embedded-info`, `crt-audit`, `categories`). None of them starts a process.
9. **Double-click launch.** Started from the package folder without arguments, `Inspector.exe` waited only 20 s and then **killed the game**. A user launch (no arguments, or `--wait 0`) now runs until the game exits or the user stops it.

## Package gate (open decision for the user)

- `crates/package-gate` declares the profile `gta6-xbox-series` as `BLOCKED_AUTHORIZATION`: "no mechanism to verify a lawful licence; execution of this profile is disabled". `static-audit` reports exactly that.
- The `launch` command has **never** consulted the gate. This was true before this stage too.
- Wiring the gate into `launch` as deny-by-default would refuse every launch of this package.
- The user has explicitly allowed launching. The gate code was therefore left unchanged and unbypassed, and launch was left as it was. `static-audit` records `consulted_by_launch: false`.

## Single runtime architecture

Checked statically:
- Module profiles are data (`launch_profile.rs`): name, source, components, GPU profile. None of them spawns a process or owns a queue or pool.
- The only spawn of the package executable is `launch.rs::execute`. The other `Command::new` uses are the GUI editor/engine, XCL and tests.
- The memory, descriptor and PSO primitives are single shared types in `xbs-render` / `uee-d3d12`:
  - `FrameContext` owns one `PsoWaitQueue`;
  - `GpuQueue` is one type.

## Runtime evidence (after the user allowed launches)

| Run | first-chance | Classification | Notes |
|---|---|---|---|
| `launch-1796216539857` | 196 | `swap_chain_failure` | DirectStorage not engaged: the IID bug |
| `launch-1796216782216` | 159 | `swap_chain_failure` | DirectStorage active, no refusals, no storage crash |

In both runs:
- the process stays alive for 120 s with no second-chance exception;
- `last_successful_stage = probe_d3d12_init`;
- the main thread is still held at the render barrier `game+0x258DBA6` (STAGE-3-PHASE3).

## White window: cause and what it takes

The white window is the game's own window. The game never presents a frame into it:
1. **Render barrier.** The main thread waits forever at `game+0x258DBA6` for a job graph that never finishes (STAGE-3-PHASE3, section A). Breaking the wait was tested and crashes (`game+0xCC95BA`), so the barrier is a real dependency.
2. **Shaders.** The title's shaders are console GPU ISA (RDNA2), not DXIL. Without the shader translator (the separate shader phase), graphics pipelines cannot be created on the desktop (console slot 86). Even an unblocked frame would not draw the scene.

Neither is a launcher defect. Both are the next engineering stages. Until they are done, the honest result of a launch is a white window with `swap_chain_failure` / `present_failure` in the report, not a "success".

## Verification

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo check --workspace --locked --offline` | PASS |
| `cargo test --workspace --locked --offline` | PASS — 254 tests, 0 failed |
| `cargo build --release --locked --offline` | PASS (inside staging) |
| `cargo clippy -p xbs-dstorage-abi -p xbs-render -p xbs-upstream --all-targets --all-features -- -D warnings` | PASS |
| `cargo clippy -p xbs-app --all-targets --all-features -- -D warnings` | FAIL on pre-existing findings in its dependencies `xbs-core`, `uee-pe`, `uee-d3d12` (new toolchain lints). Listed in `work/clippy-baseline.md`; the files changed in this stage have no findings. |
| `scripts\stage-inspector.ps1` | PASS — staged |
| `scripts\stage-inspector.ps1 -SelfTest` | PASS — 5/5 |
| `Inspector.exe abi-selftest` / `staging-selftest` / `static-audit` | PASS (22/22, 8/8, no failures) |

| Hash | SHA-256 |
|---|---|
| `Inspector.exe` (staged) | `d45a6accd9b9fc00474725979ec33136228ab48774c5e0ba7bf0999ba6c6f4e6` |
| Embedded `xbs_shim.dll` | `7750bd83d6f83fe129767b736e6f46f76c1d0f2146c9a67f8f5c9d16f4ef830f` |
| `game_scarlett_master.exe` before and after | `e95020b2fa4a721db3df59fdecf75621730ac559d8835252f6c3b658d5a08993` (unchanged) |
| `package-gate` sources | listed in `work/artifact-hashes.json`; not edited |

Final flags (truthful after the user-approved launches):

```
launch_not_executed=false          (3 user-approved diagnostic launches)
target_process_not_started=false
window_not_verified=true
device_not_verified=false          (desktop D3D12 device created: probe_d3d12_init)
swap_chain_not_verified=true
present_not_verified=true
first_frame_not_verified=true
measured_fps=null
fps_status=unavailable
```

## Launch command

From the package folder, either double-click `Inspector.exe` (it runs until the game exits), or:

```powershell
Set-Location "<package-root>"
.\Inspector.exe launch "<package-root>" --module unified --wait 120 --debug
```
