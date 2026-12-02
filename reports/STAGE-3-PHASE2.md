# Stage 3 — Phase 2 (2026-12-01)

Evidence comes from `%LOCALAPPDATA%\XBOX-Inspector\work\launch-*\{debug.log, xbs-shim-journal.txt}`.
All runs use the standard 120 s / `--wait 60 --debug` protocol, driven by `scratch/bt.sh`.
- Phase 1 final run: `launch-1796126404884`.
- Phase 2 final run: `launch-1796129214913`.

Both `xbs-shim` and `xbs-app` build without errors.

## Result

| Metric | Phase 1 end | Phase 2 end |
|---|---|---|
| Graphics init `game+0x2478440` | **false** (assert `+0x19F4F58`) | **true**: assert gone, all 5 command signatures created |
| First-chance exceptions per run | 6211 | **324** |
| `memset` on NULL-based tables (`vcruntime140+0x1989`) | ~5940 | **0** |
| Second-chance / exit | none, alive at 120 s | none, alive at 120 s |
| `887A0001` / `D3D12: Removing Device.` | 0 / 0 | 0 / 0 |
| Device slots reached | 23 | 29 (new: 14, 20, 41, 62, 74, 127) |
| Console slot 70 (view from GPU VA) | stub | buffer SRVs created over console memory (`va-heap`, `va-view`) |
| Console slot 133 (resource at GPU VA) | stub (caused a D3D12Core crash once init got that far) | live resource returned (`placed-at-address`) |
| Descriptor heaps | never created | CBV/SRV/UAV (0x130000, shader-visible), sampler, RTV, DSV |
| Root signatures | `E_INVALIDARG` → uncaught C++ throw in XboxBvhBuilder | serialized after the flag fix-up |
| Audio memory (AcpHal) | all NULL | APU heap, `ApuAlloc`, shape contexts |

The 70 `hang thread` lines are the launcher's per-thread snapshot at the timeout. Of the 70:
- 68 are blocked in `ntdll` waits;
- 2 are game worker loops;
- none is in an AV loop.

The main thread waits at `game+0x258DBA6` through the waits hook.

## Root causes found and fixed

### P1. Console slot 70 is not resource creation: it is "SRV over a GPU address" (`gpu.rs`)
- What the title does: the wrapper at `game+0x4ECC800` calls `m70(this, D3D12_RESOURCE_DESC*, SRV_DESC*, Dest)` and then runs `clwb` over the destination descriptor.
- What the caller passes (`game+0x4EC5BB0`):
  - a desktop buffer `D3D12_RESOURCE_DESC`;
  - a desktop `D3D12_SHADER_RESOURCE_VIEW_DESC` with one console extension, the **GPU VA at `+0x28`**.
  - The journal (`device[70]-rdesc`, `-srv`, `-srv2`) confirms both layouts.
- The fix is a **UMA bridge** (`view_from_address`, `buffer_over`):
  1. The memory allocation is opened as a D3D12 heap with `ID3D12Device3::OpenExistingHeapFromAddress`.
  2. One cross-adapter row-major buffer is placed over the whole allocation.
  3. The SRV is created over that buffer with `FirstElement` shifted by the address offset.
  - Heaps and buffers are cached by allocation base.
  - Raw views (R32_TYPELESS) and structured views (stride from `Width/NumElements`) are handled, with range and alignment checks.
- Texture views (Tex1D/Tex2D) reach this slot too. They point at console-tiled memory, so they are journalled (`va-view-texture`) and skipped. Treating them as buffers removed the device in one test run.
- Pitfall found along the way: QI for `ID3D12Device3` returns the same object, whose vtable is the console proxy. The method has to come from the saved runtime table.

### P2. Why graphics init returned false: four separate gaps, all on its path
1. **Placeholder memory (`lib.rs::placeholder_alloc`).**
   - The descriptor-memory allocator `game+0x1E86440` does three things: `XMemVirtualAlloc(MEM_RESERVE | MEM_RESERVE_PLACEHOLDER)`, then `VirtualFree(MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER)` to split the range, then `XMemVirtualAlloc(MEM_REPLACE_PLACEHOLDER)` on each piece.
   - Plain `VirtualAlloc` ignores the placeholder bit, so the split failed.
   - Fix: these calls are now served by `VirtualAlloc2`. Replacements are committed, with a reserve-only fallback.
2. **Physical pages.**
   - `XMemAllocatePhysicalPages(attr, &count, pages)` and `XMemMapPhysicalPages(addr, n, pages)` were stubs that returned 0.
   - They now hand out opaque 64 KiB frame numbers and commit the mapped range, returning the address.
   - `XMemMapPhysicalPagesScatter` is handled the same way.
   - True aliasing (one frame mapped twice) is not modelled. The init path never does it.
3. **Console slot 133 = resource at a GPU address.**
   - Signature (`game+0x1E8684C`): `(addr, desc, state, clear, riid, out)`.
   - Implemented as `placed_at_address`: a placed buffer in the heap opened over the address, otherwise a committed resource with the same sanitized description.
   - The old stub left `out` unset, which crashed D3D12Core once init got further.
4. **Indirect-argument types.**
   - Of the five `CreateCommandSignature` calls, the third used console type `0x69` with a 12-byte stride and got `E_INVALIDARG`.
   - Unknown types are now mapped by stride: 12 → DISPATCH, 16 → DRAW, 20 → DRAW_INDEXED.
   - Found by journalling init-step globals at the assert (`gfx-init state`, `state2`, `late`, `sigs`, `flags`).

These four D3D12 ABI/format gaps on the same path were fixed in the same pass:
- **Descriptor heap handle getters.** The title calls `GetCPU/GPUDescriptorHandleForHeapStart(this)` and expects the handle in `rax`. The desktop method is `(this, *out)`, so the runtime wrote through a garbage `rdx`. Heaps now get a wrapped vtable (`wrap_descriptor_heap`). The shim's own `shim_descriptor_heap` had the same ABI bug, also fixed.
- **`D3D12_DESCRIPTOR_HEAP_DESC`.** Flags are masked to SHADER_VISIBLE, RTV/DSV heaps are never shader-visible, and counts are clamped.
- **Root signatures.** Console flags `0x3000000` fail with "Unsupported bit-flag set". The shim now captures the runtime's own error blob even when the title passes none, then retries with the desktop flag subset (`root-sig-failed`, `-error`, `-retry` in the journal).

### P3. The ~5900 NULL-table memsets were the audio HAL
- The real return address sits at `[rsp+8]`, because vcruntime's memset does `push rdi` before `rep stos`.
- Logged with that offset, it leads to `game+0x43AED60` / `+0x43AED84` / `+0x43AEC99`. That code carves 350 voice buffers of 0x1700+0x200 bytes out of `AcpHal!ApuAlloc(&va, &pa, 0x222E00, 0x800, 2)`. A second NULL table comes from `AcpHalAllocateShapeContexts`.
- Both were S_OK stubs that never filled their outputs. Implemented:
  - a contiguous APU heap with 32-bit APU addresses;
  - `ApuCreateHeap`, `ApuAlloc`, `ApuFree`, `ApuMapVirtualAddress`, `ApuMapApuAddress`, `ApuIsVirtualAddressValid`;
  - shape contexts: six counts at `+0x00`, six arrays at `+0x18`, allocated from APU memory.

### VEH engine fixes found on the way (`lib.rs`)
- **Base-0 allocation leak.** `write-va` and `rep-stos-map` called `VirtualAlloc(page=0)` for stores at NULL+offset. Base 0 means "anywhere", so every retry leaked a 64 KiB block and "succeeded". 8192 retries leaked 512 MiB and exhausted the window budget. Fixed: these branches now require `touched >= 0x10000`.
- **Null stores.** The null-object repair now covers writes to `NULL+offset < 0x10000` as well as reads. Example: `lock xadd [rcx+0x46]` on a refcount.
- **Prefix decoding.** All four instruction decoders now accept `LOCK` (0xF0) and segment prefixes. Before, atomics were decoded with `F0` as the opcode.
- **Journal noise.** Void view methods (17–24) no longer produce false `-failed` records.

## Not done / open

- **P4 WinRT 0x80073D54:** not addressed. It is still logged once from `packagefactory.cpp(44)` and is not fatal.
- **P5 audio result queue:** the HAL memory is implemented (the part that caused the faults). `XApuGetResultCount`/`XApuDequeueResult` are still the polling stubs (count = 1, dequeue = 0). No runaway loop shows in the journal, but the semantics are not implemented.
- **Texture SRVs over console memory (slot 70, ViewDimension ≠ BUFFER):** skipped. They need tiled-to-linear handling (XG layouts).
- **`XboxBvhBuilder.dll+0xC4F3`:** 106 repaired reads at NULL and at console addresses inside the DXR builder. Not fatal.
- **Remaining assert noise:** `+0x1CF336C` (the console expects the heap at its own address) and `+0x247AF2D` (size > 0x1FFFFF). Both are non-fatal.
- **Next blocker candidate:** the main thread waits at `game+0x258DBA6` while the init thread has finished graphics init. Next step: identify the event it waits on (the window/present or a service it expects to be signalled).
