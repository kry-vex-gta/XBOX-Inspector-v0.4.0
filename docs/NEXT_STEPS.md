# XBOX-Inspector 0.8.0 — continuation checkpoint

This is an engineering checkpoint, not a release or an Xbox Series title launch. It uses only source-owned fixtures. No game files were read or edited during this work.

The combined local run passed 125 workspace tests, fifteen verification steps,
three deterministic window proofs, the original texture and mip/array controls,
and the automatic-check and diagnostics tests. The GUI now selects checks itself
(no manual checkboxes) with logged budgets, writes a structured diagnostic record
on failure, and was captured at 100/125/150 % DPI. The legacy renderer matched
both rebuilt 0.7.0 fixture hashes.
See [validation](../reports/VALIDATION.json), [GPU evidence](../reports/GPU_EVIDENCE.json)
and the [report](../REPORT.md).
Raw logs and captures from this run are under `work/final-checkpoint`; the earlier
array checkpoint (`work/checkpoint-array`) still holds the focused-keyboard proof,
because this non-interactive session gave the proof window no foreground focus and
the keyboard run reported `keyboard_match=false`. The pre-array checkpoint remains
under `work/checkpoint-080` for texture hash comparison.

## Resume locally

From the development source root, use a Windows x64 desktop with an available D3D12 hardware adapter, Rust 1.100.0 (`x86_64-pc-windows-gnu`), cached locked dependencies, Python 3.11+, and MinGW binutils. Run:

```powershell
python .\tools\verify_window_checkpoint.py --out .\work\recheck
.\target\release\uee.exe window-proof --keyboard --log-dir .\work\keyboard-recheck
```

The output directory for the Python runner must be new. Use its `--keyboard` flag to require the focused HWND proof in the same regression run; a locked or noninteractive desktop is not an input test. Use `--baseline-legacy PATH` with the baseline `legacy-window/runtime-evidence.json` to require equality with both original legacy fixture hashes. Add `--baseline-texture .\work\checkpoint-080\validation.json` to require both original 2D texture hashes. The project did not install Windows Graphics Tools. Test on a host with Graphics Tools and collect debug-layer messages and DRED before claiming device-loss recovery. Do not disable OS protections.

The sibling 0.7.0 baseline extraction, archive SHA-256 values, local rebuild logs, and `baseline.py` are preserved outside this development tree. The source archive did not carry a `.git` directory; `git rev-parse HEAD` could not supply a commit. Use the archive hash for provenance and re-extract the original source ZIP for rollback. The inherited root `SHA256SUMS` describes the original ZIP payload only; do not treat it as a manifest for this edited tree or publish it as 0.8.0 evidence.

## Next code and acceptance gates

1. Use `Gpu::record_scene` and the `window.rs` presentation and frame ownership for both legacy fixtures. Port their exact triangle and swatch assets/shaders and keep the `runtime-proof` command, capture interface, and JSON contract. Require matching per-pixel readbacks, hashes, and nonzero Draw and accepted Present on both paths before retiring the legacy renderer. Exercise close, minimize, resize, and injected device-loss failures; recreate device and swap-chain resources only after the original failure has been recorded and queue/resource ownership is clear.
2. The offscreen `DepthMaterial` proof now covers two supplied mips on two array layers. Next, exercise multiple materials in two original scenes with moving cameras and independent CPU/GPU checks. Test automatic LOD, MSAA resolve, render-to-texture, compute, and unsupported shader paths. Keep content and quality fixed for any before/after measurements.
3. Extend the proof window's input path to real keyboard focus transitions, mouse and controller events. Verify state and rendered output. Add a source-generated audio workload with a Windows backend and measured buffer latency, clock drift, endpoint recovery and graceful shutdown.
4. Add an explicit read-only resource mount with containment checks, bounded requests/buffers, deadlines, cancellation and lifetime tests. Stress RAM/VRAM and resource residency on an owned scene. Wire the resource, graphics and input/audio services into the gated guest process with an explicit capability table. The current PE fixture launch and the graphics proofs are separate commands.
5. Obtain an authorized Xbox Series or legally runnable GDK/open-source workload and proceed through [all four acceptance stages](../reports/FOUR_STAGES.md) in order. Do not alter the authorization gate or run the commercial target on the basis of file access. Package 0.8.0 only after acceptance, dependency/provenance checks and a clean-host smoke test; publication needs separate permission.