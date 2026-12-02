# Launch diagnostics

Applies to `Inspector.exe launch` (implementation: `crates/xbs-app/src/{launch,classify,frames,crt_audit,dbg}.rs`).

## One process, one pipeline

- `Inspector.exe` is the only parent. It starts **one** child: the executable declared in `MicrosoftGame.Config` / `appxmanifest.xml`.
- Module profiles only select policies exported to the child (`XBS_MODULE_PROFILE`, `XBS_GPU_PROFILE`). No profile starts a process or opens a window.
- `--module unified` is a single run, not five.

The pipeline, in order:

```
detect_package → validate_package_gate → create_run_directory → parse_PE_and_imports
→ resolve_host_DLLs → materialize_embedded_shims → configure_console_and_logging
→ optionally_mount_G_drive → launch_game → activate_module_profile → collect_stage_events
→ collect_first_chance_exceptions → collect_D3D12/present_events → classify_result → write_report
```

Properties of every run:
- **Run directory:** `%LOCALAPPDATA%\XBOX-Inspector\work\launch-<ms>[-n]`. It is created fresh every time; a name that already exists is never reused.
- **Shims:** written into `<run>\shim`. Each copy is read back and compared by SHA-256 with the embedded bytes, so a stale or damaged DLL stops the run (`shim_load_failure`).
- **Child environment:**

  | Variable | Value |
  |---|---|
  | `XBS_JOURNAL` | journal path in the run directory |
  | `XBS_RUN_DIR` | run directory |
  | `XBS_MODULE_PROFILE` | selected profile |
  | `XBS_GPU_PROFILE` | `nvidia` by default; `amd` only with `--module victory-amd` |
  | `XBS_FRAME_GENERATION` | `off` |
  | `XBS_PRESENT_MODE` | `real` |
  | `XBS_STAGE_REPORT` | `stage-events.jsonl` path |
  | `XBS_PACKAGE_DRIVE` | `G:` when the drive was mounted |

  Legacy frame-generation variables are removed from the child's environment.
- **stdout/stderr:** teed. Each line goes to the terminal (prefixed `[stdout]`/`[stderr]`) and to `<run>\stdout.log` / `stderr.log`; the files are flushed after every chunk.
- **Ctrl+C:** controlled termination. The child is killed, the tee threads drain, and the stage events, `launch-report.json` and `crash.json` are still written. The classification is `cancelled`.

## Frame generation

`FramePolicy` always resolves to the same state:
- `FrameGeneration::Off`, `generation_rect = [0,0,0,0]`;
- no FG runtime is loaded and no FG scheduler is called;
- the launch report records `frame_generation: "disabled"`.

Variables such as `XBS_FRAME_GENERATION=on`, `DLSSG=1`, `FSR3_FG=1`, `VICTORY_FG`, `LEONIDA_FRAME_GENERATION` are reported as ignored and are not passed to the child.

Upscaling is a separate parameter and is not affected.

## Double-click launch (engine path)

Since stage 3 a double click on `Inspector.exe` in the game folder runs **xbs-engine** (`engine/`, see `engine/MODULES.md`) (`crates/xbs-app/src/engine.rs`), the same as `Inspector.exe play`:
1. The embedded VIctory-NVIDIA runtime is written, hash-verified, to `%LOCALAPPDATA%\XBOX-Inspector\runtime\<sha>\victory.exe`. Nothing is written to the game folder.
2. First start only: a supervised `preload` translates every shader and makes the pipelines ahead. A child with no output for 15 min is killed and restarted; the runtime resumes from its cache.
3. The title is played at Series X quality, native resolution, no upscaler, **frame generation off**. `--framegen` is refused and frame-generation variables are removed from the child's environment.
4. A memory profile is chosen for the card: on 8 GB, 2 pipeline workers, a 1536 MiB target reserve and synchronous recording.
5. FPS is read from the runtime's presentation counters and written per phase (before 3D / 3D world) to `work\play-<ms>\fps-report.json`. Samples with no draws (loading pauses) are not counted as a frame rate.

`Inspector.exe launch …` keeps the older shim path (console DLL proxies) for diagnostics.

## Files of a run

| File | Content |
|---|---|
| `stage-events.jsonl` | One JSON object per stage: `timestamp, pid, profile, stage, status, source, details, last_error, hresult, module, address`. |
| `launch-report.json` (+ `work\launch.json`) | Package, entry point, profile, GPU profile, FG state, resolved/shimmed DLLs, materialised hashes, classification, last successful and current stage, first-chance count, last exception, Present count, frame hashes, FPS block, CRT audit, storage diagnostics, reproduce command. |
| `crash.json` | Written for every result other than `first_frame_confirmed`. See below. |
| `crt-audit.json` | CRT DLL paths, machine, timestamp, size, SHA-256, required/missing exports. |
| `debug.log` | Debugger timeline (`--debug` only): loads, exceptions, debug strings, stacks. |
| `xbs-shim-journal.txt` | Every console call, including the DirectStorage request journal. |

`crash.json` fields:
- the exception: code, first/second chance, faulting module, module base, relative and instruction address, registers, stack frames, loaded-module map;
- the run's position: last successful stage, current stage, last shim call, last DirectStorage call, last D3D12 call, queue request summary (forwarded / zlib-decoded / refused);
- the run's identity: package root, executable path, profile, GPU profile, frame generation, process exit code, classification, reproducible command.

## Stages and when they pass

A positive checkpoint needs direct evidence:
- a loaded DLL is not an initialised service;
- a window hook is not a window;
- a window is not a Present.

| Stage | Passes when |
|---|---|
| `probe_prepare` | The run directory and verified shims exist. |
| `probe_process_start` | `CreateProcess` succeeded. |
| `probe_package_detected` | The package root and entry point were resolved. |
| `probe_console_modules` | The shim journal holds records. |
| `probe_memory_init` | `XMemVirtualAlloc` was served. |
| `probe_runtime_service` | The title printed "Runtime Service … Created". |
| `probe_storage_init` | `DStorageGetFactory-wrapped` was journalled. It **fails** on a desktop factory error. |
| `probe_d3d12_init` | `device-proxy` was journalled: a desktop device was created. |
| `probe_swap_chain`, `probe_first_present`, `probe_first_frame`, `probe_3d_scene` | Never inferred. They need swap-chain and frame-readback evidence that this build does not collect yet (see Limits). |
| `probe_failure` | Carries the classification, the HRESULT/code, the module and the address. |

## Classification codes

`compile_error, package_gate_failure, missing_module, shim_load_failure, runtime_service_failure, storage_failure, memory_failure, d3d12_device_failure, swap_chain_failure, present_failure, first_frame_failure, scene_failure, access_violation, stack_buffer_overrun, fail_fast, crt_abi_mismatch, unsupported_platform_feature, fixture_failure, gpu_capability_failure`

Non-failure codes: `first_frame_confirmed`, `cancelled`.

The most specific evidence wins:
- **A second-chance exception** decides by code and faulting module:

  | Code | Module | Class |
  |---|---|---|
  | `0xC0000409` or `0xC0000602` | `dstorage*` / `XCRDAPI` | `storage_failure` (`underlying_stage = probe_storage_init`) |
  | `0xC0000409` | other | `stack_buffer_overrun` |
  | `0xC0000602` | other | `fail_fast` |
  | AV (`0xC0000005`) | `dstorage*` | `storage_failure` |
  | AV | D3D12/DXGI/driver | `d3d12_device_failure` |
  | AV | other | `access_violation` |
  | `0xC0000017` | any | `memory_failure` |

- `D3D12: Removing Device.` → `d3d12_device_failure`.
- A DirectStorage debug string with `80070057` → `storage_failure`.
- A journalled `storage-refusal` → its own `classification=` (`storage_failure` or `unsupported_platform_feature`).
- A CRT audit with missing exports → `crt_abi_mismatch`.
- Otherwise the first missing stage: no D3D12 → `runtime_service_failure`, no swap chain → `swap_chain_failure`, no Present → `present_failure`, timeout with Present → `first_frame_failure`, any other ending → `scene_failure`.

`fixture_failure`, `gpu_capability_failure`, `compile_error` and `package_gate_failure` belong to the offscreen/fixture, capability, build and staging paths. The staging script uses `package_gate_failure` (exit code 3) and copies nothing.

## First frame and FPS

A first frame is confirmed only when **all** of these hold:
- `window_created`, `device_created`, `swap_chain_created`;
- `present_count > 0`;
- two non-empty, **different** frame hashes;
- no device removal;
- no second-chance access violation.

`measured_fps` is computed only from consecutive real Present timestamps of the child, after that confirmation. The report keeps three fields apart:
- `measured_fps`;
- `target_fps`: intro/menu 60, 3D runtime minimum 1, first stage 1–5;
- `unavailable_fps`.

Offscreen proofs, fixtures, shader compilation and CPU oracles never fill `measured_fps`.

## CRT audit

For `vcruntime140.dll`, `vcruntime140_1.dll`, `msvcp140.dll` and `ucrtbase.dll` the audit records:
- the loaded path (from the debugger's load events), or the path predicted by the loader search order (application directory, i.e. the package root, then System32);
- PE machine, timestamp, size, SHA-256;
- the exports the title imports, the actual export count, the missing exports and any duplicate loaded paths;
- the location class: `package_root`, `system`, `run_directory` or `other`.

Nothing is substituted. A mismatch is reported and classified. Replacing a CRT would need its own explicit profile.

Static form, without a launch:

```
Inspector.exe crt-audit "<package-root>"
```

## White-window causes addressed

- stdout/stderr are shown live and kept in files.
- A missing Present is visible in the report (`present_count: 0`, `probe_first_present` absent, `present_failure`/`first_frame_failure`).
- Device removal is its own class and appears in the stage events.
- Ctrl+C and timeout kill the child, so no empty window is left behind.
- The terminal prints the current and last successful stage.
- Frame hashes are only filled after a confirmed readback (none yet: see Limits).
- Every run gets a new directory, and shims are hash-verified on every run.

## Limits

This build has **no** hooks for window creation, swap-chain creation, `Present` or back-buffer readback in the title's process. As a result:
- `window_created`, `swap_chain_created` and the two frame hashes stay false/empty;
- no run can reach `first_frame_confirmed` yet;
- `present_count` counts only explicit `swapchain.Present` records (no hook writes them yet, so it is 0);
- the swap-chain resize, minimized and occluded paths are classified only through those missing-stage rules.

These are the next instruments to add, not results to claim.
