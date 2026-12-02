# Stage 3 — Phase 3 (2026-12-01)

Every run used the standard protocol: 120 s, `--wait 60 --debug`, driven by `scratch/bt.sh`. Evidence comes from
`%LOCALAPPDATA%\XBOX-Inspector\work\launch-*\{debug.log, xbs-shim-journal.txt}`. The final default run is
`launch-1796134614473`. The run-by-run log is in `work/stage3-phase3-progress.md`.

## Result

| Metric | Phase 2 end | Phase 3 end (default build) |
|---|---|---|
| Graphics init | true | true |
| First-chance | 324 | 325 (**target < 200 not met**, see D) |
| Main thread | waits at `+0x258DBA6` | **still waits.** Root cause narrowed down (A); not unblocked |
| second-chance / exit | 0 / alive | 0 / alive (3 consecutive default runs) |
| `887A0001` / `Removing Device` | 0 / 0 | 0 / 0 |
| XApu queue | stub (count = 1, dequeue = 0) | **implemented** (Connect returns a handle; real queue) |
| Texture SRVs (slot 70) | skipped | skipped, now with size, format and layout in the journal |
| Device slots reached | 29 | 29 |

Checklist from the work order (section 14):
- Main thread leaves `+0x258DBA6`: no, documented below.
- Alive 120 s with 0 second-chance: yes.
- `887A0001` / `Removing Device` = 0 / 0: yes.
- First-chance < 200: no. It can be reached (224 in one run) only through a path that destabilises the process, see D.
- XApu queue: implemented.
- Texture SRVs do not crash the device: yes.
- This report: written.
- Reproducible through `scratch/bt.sh`: yes.

## A. Main thread at `+0x258DBA6`: what it really is

**What the barrier is.** `game+0x258DB70` is not a lock that another thread holds. It is a **barrier "wait for outstanding work"** on the object `obj = *(game+0x9844898) + 0x5A0`:
- `obj+0x68` counts outstanding work;
- `obj+0x70` is a semaphore;
- the waiter sets bit `0x80000000`, and the last finisher releases the semaphore.

**Who increments the counter.** The main thread itself, in `game+0x21B8A5D..+0x21B8A70`:
1. It calls `game+0x21B8B20(owner)`, which does `lock inc [owner+0x608]` (= `obj+0x68`) and then tail-calls the job-graph runner `game+0x509B3E0(owner)`.
2. It then calls `game+0x21B8BD0(owner)`, which is this barrier.

**What is outstanding.** A dump of the owner at the moment of the wait (journal `graph owner/owner2`, new `waits::dump_graph`):
- `[owner+0xB0] = 0x79` root jobs;
- `[owner+0x48] = 1`: the "graph running" flag is never cleared;
- `[owner+0x608] = 0x80000001`: one unit outstanding plus the waiter bit.

So the runner handed out its jobs (`0x509B890` per root, `0x1400560B0(ctx, 0, 7, 4)`), but the epilogue that clears `+0x48` and decrements `+0x608` never ran. All job-system workers sit idle at `game+0x221C3C2`, which means the missing job is waiting on something other than the worker pool.

**Handle evidence** (journal `wait infinite-enter/exit/handoff-enter`, logging only, behaviour unchanged):

| Handle | Kind | Signalled? | Waiter | Action |
|---|---|---|---|---|
| readiness polls (`0xFA4`, `0x1AEC`, …) | 0-ms polls | answered after 24 spins | — | unchanged |
| handoff semaphore (e.g. `0x17C4`) | barrier `obj+0x70` | **never** within 120 s | main thread | analysed; see the experiment below |
| ~13 others at `+0x221C3C2` | job-system idle waits | yes (they cycle) | workers | normal |

**Experiment: break only the barrier wait.**
- Implementation: answer the barrier only after 2 s of real waiting, only if the counter did not move, and only for that handle. Opt-in: `XBS_BREAK_HANDOFF=1`.
- Result: the main thread passes `+0x258DC1D` and then dies with a second-chance AV at **`game+0xCC95BA`**, reading `0xA2CDBB00000`. It is reading frame state that the unfinished job graph never built.
- Conclusion: the barrier is a **real dependency**. Breaking it fakes progress, so the switch stays off by default. The VEH loop guard proposed in the work order (A.4, skipping `cmpl $0x245, 0x150(%rdi,%rcx)`) was not added. The crash site is a different one, and blanket instruction skipping would hide the same missing state further down.

**Tooling built to find the missing job, and its limits.**
- `watch.rs`: a hardware write watchpoint (DR0) on the counter in every thread, opt-in with `XBS_WATCH_HANDOFF=1`.
- The registers verifiably arm in every thread: read-back shows `DR0` = target and `DR7 = 0xD0001`.
- But **no data-breakpoint exception ever fires** in this environment: not to the VEH, and not to the Inspector debugger, with or without `--debug`.
- Likely cause: a hypervisor or VBS setup that does not deliver DR traps. The tool is kept for machines where it works.

**Next step:** identify the outstanding job without DR traps, by walking the runner's job objects (`0x509B890`: `[job+0xE8]` function, `[job+0xF0]` state, `[job+0xE1/0xE2]` affinity mask). A job pinned to a thread that never starts, or one gated on a console-only device method (61/74/78/79/108/127 answer `S_OK` without acting), is the likely holder.

## B. XApu queue (implemented)

Signatures were read off the title:
- `XApuConnect(p1, p2, &handle)` at `game+0x43AEE69`;
- `XApuEnqueueCommand(handle, &{u32 type, u32 id, …}, flags)` at `game+0x4F2092D`;
- `XApuGetResultCount(handle, 0) → u32` at `game+0x4EAA86B`;
- `XApuDequeueResult(handle, &result) → HRESULT`: result `+0` is the type, `+4` the id, `+0x34` a value; a negative HRESULT is skipped.

What was wrong before:
- `Connect` never wrote a handle, so every later call passed 0;
- the count was always 1, so every poll dequeued one bogus `{0, 0}` result.

Implementation:
- `Connect` returns a non-zero token.
- `Enqueue` completes the command immediately: a result with the same type and id goes onto a bounded 256-entry queue. This is what the voice state machine waits for (`game+0x4EAA8A3`).
- `GetResultCount` returns the real queue length.
- `Dequeue` pops one entry, or returns `E_FAIL` when the queue is empty.

Result: count = 0 and no `Dequeue` while nothing is queued. The title has not enqueued commands yet at this point of start-up.

## C. Texture SRVs (slot 70)

The skip is unchanged. The journal now also records `va-view-texture-desc`: Width, Height, DepthOrArraySize|Mips and the layout word. Observed:
- 128×1 Tex1D;
- 256×128 Tex2D;
- 1×1 views;
- `R8_UNORM`, `R8G8B8A8_UNORM`, `R32_FLOAT`.

## D. First-chance reduction: what was tried

- The biggest source is `XboxBvhBuilder.dll+0xC4F3`, 106 per run. It comes from **console device slot 62**, which is `CreateComputePipelineState(desc, 0, 0, riid = ID3D12PipelineState, ppv)` and answered `S_OK` without an object. The builder then calls `SetName` on NULL.
  - Implemented in `gpu.rs::compute_pipeline`: DXBC/DXIL bytecode goes to the desktop runtime. **The BVH builder's shaders are real DXIL, and the runtime compiles them** (`compute-pso … hr 0`, more than 8 pipelines).
  - First-chance dropped to **224** in the first run.
  - Repeat runs then ended in the title's **own hang watchdog** (`game+0x2215B6C` → deliberate `mov [0], 0` at `+0x2215C35`). With real pipelines, start-up advances far enough for the watchdog to see the main thread, which is still held at the barrier from A, as hung.
  - Disabling the title's watchdog would weaken its checks, so it was not done. The real pipelines are therefore **opt-in (`XBS_REAL_COMPUTE_PSO=1`)** until A is solved. With A solved they should be turned on; that removes the 106 faults.
- Slot 86 (graphics PSO, `riid = ID3D12PipelineState`) was tried with a stand-in object. The title passes the stand-in to the real runtime (`SetPipelineState`), and the NVIDIA driver fail-fasts (`0xC0000409` in `nvwgf2umx.dll`). **Reverted.** The code is kept, unused, as a record. A real fix needs shader translation (the shader phase).
- The rest of the 324 are mostly the title's own `int3` asserts (`+0x28C95CE` ×25, `+0xABFE1B`, `+0x2219650`, `+0xCC2834`) and object reads on console-only device objects. None can be removed without the root causes above.

## Engine improvements in this phase (kept, default build)

- VEH: **C++ throw decoding** (`cxx throw/type`): it names the thrown type through ThrowInfo → CatchableType → TypeDescriptor, plus the throwing module. Used here to rule out `_com_error`, which D3D12Core throws and catches internally.
- waits: INFINITE waits are journalled (`infinite-enter/exit`, thread, counter). A barrier wait is tagged `handoff-*`, and the job graph is dumped once. This is observation only.
- `watch.rs`: a DR0 write watch across all threads (opt-in; see A for its limit here).
- XApu: the real queue (B).
- gpu: slot 62 real compute pipelines (opt-in), texture-view descriptions in the journal.

## Changed files

- `crates/xbs-shim/src/waits.rs`: INFINITE journalling, handoff detection, graph dump, opt-in barrier break.
- `crates/xbs-shim/src/watch.rs` (new): hardware write watchpoint.
- `crates/xbs-shim/src/lib.rs`: watch hooks (DllMain, VEH single-step), C++ throw decoding, XApu queue, `proxy_object` made `pub(crate)`.
- `crates/xbs-shim/src/gpu.rs`: slot 62 (opt-in), slot 86 experiment (unused), texture-view description logging.

## Not done / open

- **The main thread is still at `+0x258DBA6`.** The outstanding job in the owner's graph has not been identified (see A, next step).
- **First-chance < 200** depends on real compute pipelines, which depend on A.
- WinRT `0x80073D54`: not touched, not fatal.
- Asserts `+0x1CF336C` / `+0x247AF2D`: not touched, not fatal.
- No present or swap-chain calls appear yet.
