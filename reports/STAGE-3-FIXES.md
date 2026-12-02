# Stage 3 — fixes (2026-12-01)

All numbers below come from `%LOCALAPPDATA%\XBOX-Inspector\work\launch-*\debug.log` and
`xbs-shim-journal.txt` of 120 s runs (`--wait 60 --debug`). Baseline = `launch-1796120776971`,
final = `launch-1796126404884`. Build: `cargo build --release -p xbs-shim/-p xbs-app --offline`, both succeed.
Repeatable build+run+summary script: `scratch/bt.sh`.

## Result

| Metric | Baseline | Final |
|---|---|---|
| Process outcome | **crash**, second-chance AV at `game+0x57821EF` (main) and `game+0x86F9DF` (worker), exit `0xC0000005` | **no second-chance, process alive at the 120 s timeout** |
| Crash site `game+0x57821EF` | fatal | passed (now repaired via `null-global` + `null-field`) |
| `D3D12XboxCreateDevice` → device usable | device vtable clobbered to `-1` (see §2) | device works; slots 1,2,8,9,13,15,16,18,19,21,24,27,36,39,48,61,70,73,78,79,86,108,133 reached |
| `GetResourceAllocationInfo` (slot 25) | wrote into device object | returns real sizes (`0x8000/0x1000`, `0x3C0000/0x10000`) |
| `887A0001` INVALID_CALL | 0 (code never reached) | 0 (code reached, guarded) |
| `D3D12: Removing Device.` | 0 (never reached) | 0 (was 1 in intermediate run, fixed) |
| `call-skip` loop on device | 234–252 | 0 |
| `null-field` plants | 1 | 21 |
| `null-global` plants (new) | — | 6 |
| Modules loaded | 130 | 138 |
| Command-list `Close()` assert `game+0x2478BD4` | hit | gone |

**About "hang threads":** the launcher prints a `hang thread` line for every live thread when the
`--wait` timer expires. In the baseline the process crashed before that, so the count was 0. Now the
process survives, and the 69 lines are idle threads blocked in `ntdll` waits (67 of them have an `ntdll`
top frame, 1 is in `xg_xs.dll` (the waits hook), and 1 is in the game). None is in an AV loop. The old
`xg_xs.dll+0x4DEB3/0x54B41` AV-storm hang was not reproduced.

## Changes

### 1. Null-object repair actually plants proxies (Problem 1, issue 2, issue 9)
`crates/xbs-shim/src/lib.rs`
- `producer()`: the scan window was 3..=6 bytes, which cannot reach a 7-byte `mov r64,[r+disp32]`
  (for example `mov rdx,[r8+0xC68]`) or a load followed by a short instruction. The scan window is now
  up to 20 bytes back, checked with a single `VirtualQuery` for the whole window (no per-byte queries).
  The load still has to end ≤12 bytes before the fault, and its destination register has to match the
  faulting base register.
- New `global_producer()` + `null-global` repair: it scans ≤192 bytes back for
  `mov reg,[rip+disp32]` loading the faulting base register from a **writable global of the title image**
  that still holds a placeholder value. The proxy is planted in the global, so every later reader reuses
  it. Before this change, each pass through the code burned a new proxy. The crash at `game+0x57821EF`
  came from the null global `0x149187430` (read 0x37 bytes before the use).
- New `game_image()` reads the image range from the PE header once.
- `PROXY_BUDGET` 64 → 512 (≤64 MiB). The budget is now spent on distinct objects, not on repeats.
- `vtable-handoff` logging limited to 4 records. Dead code after `return` in the null-object path removed.

### 2. D3D12 device corruption: `GetResourceAllocationInfo` ABI (Problem 5, issue 3)
`crates/xbs-shim/src/gpu.rs::get_resource_allocation_info_thunk`
- The desktop call was `f(out, device, …)`. For a C++ member that returns a struct, MSVC x64 puts
  `this` in rcx and the hidden buffer in rdx. So the runtime wrote `{SizeInBytes=~0, Alignment}`
  **over the device's vtable pointer**. The title copies the device into 12 globals (`game+0x2478621`),
  so every later device call fetched its method from `-1` and the allocator thread spun in `call-skip`.
  Fixed: `f(device, out, …)`.
- Console `D3D12_RESOURCE_DESC` values that the desktop rejects make the call return `~0`. These are
  console layouts (e.g. `0x102`), console flag bits (`0x100000/0x200000`) and console alignments. New
  `sanitize_resource_desc()` converts the description to its desktop-legal subset and retries. The
  `alloc-info-desc` and `alloc-info-sanitized` records in the journal show the before and after values.

### 3. Views over never-created resources (Problem 5)
`dispatch()`: the null-resource guard covered RTV/DSV only (20/21). It now also covers SRV/UAV (18/19).
The console resource-creation slot 70 has no desktop counterpart yet, so UAVs arrived with
`pResource=NULL`. The runtime answered `887A0001` and the title removed the device.

### 4. Command lists: console-only slots (Problem 5)
New `wrap_command_list()`. Right after the title creates a list, it calls methods 131/132
(`[rax+0x418/0x420]`), which lie past the end of the desktop `ID3D12GraphicsCommandList` vtable. Those
calls jumped into unrelated runtime code, and then `Close()` failed, which is the assert at
`game+0x2478BD4`. Each runtime list vtable is now copied once:
- the desktop slots are kept (up to 100 code pointers);
- the remaining slots (up to 512) go to `list_console_method`, which journals the call and returns 0.

### 5. Journal re-enabled (issue 10)
`journal()` had an early `return 0`, so **no** API call (D3D12, XMem, XApu, XCRDAPI, XG) reached the
journal. It is enabled again, with a per-function cap of 48 records (FNV hash into 1024 buckets). The
saved/restored last-error is kept. This change is what exposed problems 2–4.

### 6. `memset(NULL, …, huge)` (issue 1)
New `rep-stos-drop` repair. A `rep stos{b,d,q}` of ≥16 MiB into unbacked low memory is completed in
place (rdi advanced, rcx=0, RIP past the instruction) instead of being materialised 64 KiB at a time.
It fired once. It removed about 500 faults and the matching dead pages (6971 → 6211 first-chance).

### 7. Trap-branch noise
The window/mitigation probe (4 × `GetProcessMitigationPolicy` + journal) now runs only for the
`game+0x19F4F58` trap instead of every `int3`. Before the change: 532 `win mitigation` records per run.

## Findings that correct the brief

- **Problem 2 (window):** in these runs `RegisterClassExA` and `CreateWindowExA` succeed. The code passes
  both `je 0x1424787a7` checks at `game+0x24784DE/0x2478543` and goes on to `D3D12XboxCreateDevice`.
  The assert at `game+0x19F4F58` tests the **bool returned by graphics init `game+0x2478440`**, not the
  RegisterClass atom. The existing `global-set` hack in the trap branch (writes `0x1475DF128`) is based
  on the wrong reading. It is left in place for now, but should be removed once graphics init returns
  true. `window::hooks-installed` patches 0 slots (IAT is read-only), which is irrelevant now.
- The view-slot table in the brief is shifted by one. Desktop slots are 17 CBV, 18 SRV, 19 UAV, 20 RTV,
  21 DSV, 22 Sampler, 23 CopyDescriptors, 24 CopyDescriptorsSimple, 25 GetResourceAllocationInfo,
  26 GetCustomHeapProperties, 27 CreateCommittedResource. The code (`view_arguments`) already used the
  correct numbering.
- No binary-patch script for `xg_xs.dll` RVA 0x4A1B/0x4A20/0x4AF0 exists in the repo, and the builds
  ran without it.

## Status of the 7 problems

| # | Status |
|---|---|
| 1 Hangs / null-object | **Fixed for the reported sites.** Proxies are planted in fields and globals; there is no AV-storm hang; the crash point is passed. Splitting the handler into small functions and the per-RIP producer cache were **not** done. A bounded window + a single query made them unnecessary for now. |
| 2 Window | **Re-diagnosed.** The window path works; the remaining blocker is `game+0x2478440` returning false (see Next). |
| 3 WinRT 0x80073D54 | **Not changed.** Still logged from `packagefactory.cpp(44)`; not fatal in these runs. |
| 4 Shaders | Out of scope (as instructed). |
| 5 Descriptors / root sig | **Partially done.** Slot 25 is fixed, resource descriptions are sanitized, SRV/UAV null-resource is guarded, list vtable is wrapped, `D3D12SerializeVersionedRootSignature` + `device[16]` CreateRootSignature succeed. **Open:** console slot 70 (resource creation) is unimplemented, so views stay empty. Console descriptor memory (`dest` = title heap addresses with 0x40 stride) is not translated. |
| 6 Audio XApu | **Not changed.** `XApuGetResultCount`/`DequeueResult` are still polled (capped in journal now). |
| 7 Pool / console memory | Pool init still fires (`pool-init` 1×). Null-based table memsets are partly handled (§6); the loader still zeroes ~5900 64 KiB windows at `0+offset` (`rep-stos-map`); the caller is not yet identified. |

## Next (ordered by expected payoff)

1. Find where `game+0x2478440` returns false after the queue and list setup (`0x1424787d1` onwards)
   → this unblocks the `game+0x19F4F58` assert and presentation.
2. Implement console `device[70]` (resource creation): unpack its args, call
   `CreateCommittedResource` / `CreatePlacedResource` with `sanitize_resource_desc()`.
3. Identify the loader that memsets tables at `NULL+offset` (vcruntime `+0x1989`, ~5900 faults/run).
   Plant a real base there instead of mapping low VA.
4. Remove the `0x1475DF128` trap hack after (1).
