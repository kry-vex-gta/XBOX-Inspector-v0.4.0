# Stage 2 — implementation status (2026-12-02)

This stage produced sources, a build and reports only. **No launch was performed:**
- `game_scarlett_master.exe` was not started;
- `Inspector.exe launch` was not run;
- no game window was created;
- no FPS was measured.

The only Inspector modes executed were the static `embedded-info` and `crt-audit`, plus the unit tests.

Related documents:
- [DSTORAGE-ABI.md](DSTORAGE-ABI.md) — DirectStorage layouts and proxies;
- [LAUNCH-DIAGNOSTICS.md](LAUNCH-DIAGNOSTICS.md) — pipeline, stages, classification, crash report;
- [UPSTREAM-INTEGRATION.md](UPSTREAM-INTEGRATION.md) — pinned sources and adapters.

## Implemented

| Area | Where | What |
|---|---|---|
| DirectStorage ABI | `crates/xbs-dstorage-abi` (new) | Xbox/desktop layouts with compile-time offset assertions; `adapt_request`; queue-descriptor validation; `QUEUE_INFO`, `QUEUE_INFO1` and `ERROR_RECORD` translation; RFC 1950 inflate; 12 unit tests |
| DirectStorage proxies | `crates/xbs-shim/src/dstorage.rs` (rewritten) | Xbox-order factory, queue, file and status proxies; desktop objects released once; double-release guard; `E_POINTER` on null outputs; per-request journal; COM-error and storage-refusal records |
| Root cause of the `dstoragecore` fail-fast | the same two files | Desktop request is 104 bytes, not 112; `Query` and `RetrieveErrorRecord` no longer write past the title's buffers; `CreateQueue` no longer passes the 24-byte Xbox descriptor as a 32-byte desktop one |
| Classification | `crates/xbs-app/src/classify.rs` (new) | The 19 codes from the work order plus `underlying_stage`; storage fail-fast and overrun are never `access_violation`; 8 tests |
| Frame policy and evidence | `crates/xbs-app/src/frames.rs` (new) | `FrameGeneration::Off`, `generation_rect [0,0,0,0]`; legacy variables ignored and stripped from the child; first-frame criteria; `measured_fps` / `target_fps` / `unavailable_fps`; 3 tests |
| CRT audit | `crates/xbs-app/src/crt_audit.rs` (new) | PE export/import parser; per-DLL path, machine, timestamp, size, SHA-256, required/missing exports, duplicate paths, location class; `crt-audit` command; 4 tests |
| Launch pipeline | `crates/xbs-app/src/launch.rs` (rewritten on the same API) | One child; fresh run directory; SHA-256-verified shim materialisation; tee logging; Ctrl+C termination; full stage events; classifier; expanded `crash.json`; CRT audit; terminal summary; `embedded-info` command; 5 tests |
| Debugger | `crates/xbs-app/src/dbg.rs` | Ctrl+C stops the debug loop and is reported as `cancelled` |
| PSO queue | `crates/xbs-render/src/pso_queue.rs` | `fail()` returns a `PsoError` with key, shader hash and reason, with no fallback; `PsoCache` with key and generation invalidation; 2 tests |
| Source manifest | `crates/xbs-upstream/src/lib.rs` | `source_manifest`/`manifest_digest`: sorted, deterministic, refuses `..`; 1 test |
| Upstream provenance | `scripts/record-upstream-checkouts.ps1` | Verifies the five pinned commits offline; writes `docs/UPSTREAM-CHECKOUTS.json` and `work/upstream-manifest.json` |
| Staging | `scripts/stage-inspector.ps1` | Builds, embeds and verifies the shim; copies only `Inspector.exe`; records game-exe/archive/gate hashes before and after; `package_gate_failure` (exit 3); busy destination (exit 4) |

Tests already present and kept:
- page allocation/reuse (`heap_ranges`, `upload_pool`);
- sorted dirty-page drain (`unified_memory`, `residency`);
- upload budget overflow;
- descriptor generation mismatch and double free (`descriptor_pool`);
- duplicate PSO coalescing;
- frame fence ordering (`uee-d3d12::frame`).

## Why each fallback is (not) allowed

| Path | Allowed? | Reason |
|---|---|---|
| Uncompressed memory/file DirectStorage request → desktop | Yes | Same semantics; the layout is translated explicitly. |
| Xbox zlib → in-shim inflate | Yes | An explicit decoder for the same format (RFC 1950, Adler-32 checked), not a different codec. |
| BCPack, swizzle, physical pages → desktop copy | **No** | They would silently produce wrong data. Refused and classified. |
| Status array stand-in that reports completion | **No** | It would hide failed work. Removed; the host error is returned. |
| Desktop object handed to the title | **No** | Every object the title holds uses the Xbox vtable order. |
| Frame generation | **No** | Off in every profile. |
| CRT substitution | **No** | Only an audit; a mismatch is classified. |
| PSO fallback pipeline | Fixture/offscreen only | Diagnostic mode must see compilation failures (`PsoWaitQueue::fail`). |

## Verification performed (static and build only)

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo check --workspace --locked --offline` | PASS |
| `cargo test --workspace --locked --offline` | PASS — 246 tests, 0 failed |
| `cargo clippy --workspace --all-targets --all-features --locked --offline --keep-going -- -D warnings` | FAIL on 128 pre-existing findings, none in this stage's files. Listed with exact lines in `work/clippy-baseline.md`. |
| Strict clippy on `xbs-dstorage-abi`, `xbs-render`, `xbs-upstream` | PASS |
| `cargo build --release --locked --offline` (inside the staging script) | PASS |
| `scripts\stage-inspector.ps1` | Build and embed verification PASS. **Copy blocked**: `Inspector.exe` in the package root is held by a running process (PID 34604, started 16:38:57, not started by this work). Exit 4, with `staging_blocked_destination_in_use` in `work/staging-report.json`. |
| `XBOX-Inspector.exe crt-audit <package>` | No mismatch (see below). |

Artifacts:

| Artifact | SHA-256 |
|---|---|
| `target/release/XBOX-Inspector.exe` | `b566a5cf5d01cda5332f185ec241a44da0b6b7def384e3574f57b96e1dff5b8d` |
| Embedded `xbs_shim.dll` (= `target/release/xbs_shim.dll`) | `6a7b3aa49682de390dee189bc01342e74b50b140498fecaa9018b590c842bbc5` |
| Embedded `dstorage.dll` | `cae65787f61514bec6f012f44546e68b19e39d8854a9ab52af813370d44b272a` |
| Embedded `dstoragecore.dll` | `cf85b19a92a8276f8baca0db9bbcd60735bad50768deb303d310e84d5f4fdd11` |
| `game_scarlett_master.exe` (unchanged; this work never writes the package) | `e95020b2fa4a721db3df59fdecf75621730ac559d8835252f6c3b658d5a08993` |

Other checks:
- `crates/package-gate/src`: not edited by this stage; `cargo fmt --check` reported no diff there.
- No `game_scarlett_master.exe` process was running during the checks.

CRT audit (static, package root first in the loader order):

| DLL | Location | Required exports present |
|---|---|---|
| `vcruntime140.dll` | package root | 23/23 |
| `vcruntime140_1.dll` | package root | 1/1 |
| `msvcp140.dll` | package root | 113/113 |
| `ucrtbase.dll` | system | not imported directly by the title (it uses api-set contracts) |

## Manual launch (by the user)

1. Close the running `Inspector.exe` (PID 34604), then stage:

   ```
   powershell -NoProfile -ExecutionPolicy Bypass -File "<package-root>\ggg\xbox-inspector-v0.4.0\scripts\stage-inspector.ps1"
   ```

2. Launch:

   ```
   cd "<package-root>"
   .\Inspector.exe launch "<package-root>" --module unified --wait 120 --debug
   ```

Expected artifacts in `%LOCALAPPDATA%\XBOX-Inspector\work\launch-<ms>\`:
- `stage-events.jsonl`, `launch-report.json`, `crash.json` (unless the first frame is confirmed);
- `crt-audit.json`, `debug.log`, `stdout.log`, `stderr.log`;
- `xbs-shim-journal.txt`, `shim\` (hash-verified copies).

The summary is also written to `%LOCALAPPDATA%\XBOX-Inspector\work\launch.json`.

Other profiles, one run each, never in parallel: `--module xmem | mandy | revictory | leila | victory-amd`.

## Known limits

- **No first-frame evidence yet.** No window, swap-chain, `Present` or readback hooks exist yet, so `first_frame_confirmed` cannot be reached and FPS stays `unavailable`.
- **DirectStorage:** BCPack, swizzle and physical-page requests are refused, not executed. zlib is decoded synchronously.
- **Earlier blocker still open:** the main-thread render barrier at `game+0x258DBA6` (STAGE-3-PHASE3) is unchanged by this stage.
- **Upstream updates not checked:** no network was used; the pinned commits were verified locally and recorded as such.
