# DirectStorage: Xbox (GDK) ABI vs desktop ABI

Date: 2026-12-02.
Implementation:
- `crates/xbs-dstorage-abi` — pure layouts and the adapter, unit-tested;
- `crates/xbs-shim/src/dstorage.rs` — the COM proxies.

Layout sources:
- Xbox: `work/upstream/mandy/runtime/shims/dstorage_xs_abi.h` (mandy `a917c54d`, which follows the public GDK reference);
- desktop: `work/dstorage.h`.

Cross-check of behaviour: `work/upstream/ReVIctory/crates/victory-hle/src/modules/dstorage.rs` (ReVIctory `27010378`).

## Why launches died in `dstoragecore.dll`

The previous adapter handed Xbox-shaped memory to the desktop runtime in three places. Each mismatch is now a compile-time assertion in `xbs-dstorage-abi`:

| Structure | Xbox | Desktop | What went wrong before |
|---|---|---|---|
| `DSTORAGE_REQUEST` | 72 bytes | **104 bytes** | The old desktop struct used a 48-byte destination union. The real union is 40 bytes. `UncompressedSize`, `CancellationTag` and `Name` were shifted by 8, so the runtime read the tag as the `Name` pointer. Result: `0x80070057` or a fail-fast. |
| `DSTORAGE_QUEUE_INFO` (`Query`) | 32 bytes | **40 bytes** | The desktop `Query` wrote 8 bytes past the title's buffer, which shows up as `STATUS_STACK_BUFFER_OVERRUN` (`0xC0000409`). |
| `DSTORAGE_ERROR_RECORD` | 656 bytes | **704 bytes** | `RetrieveErrorRecord` overran the title's buffer by 48 bytes. |
| `DSTORAGE_QUEUE_DESC` | 24 bytes | 32 bytes (`+ ID3D12Device*`) | `CreateQueue` passed the Xbox pointer through, so the runtime read 8 bytes of stack after it as a device pointer. |

## Offsets (asserted in code)

### Xbox `DSTORAGE_REQUEST` (72 bytes)

| Offset | Field |
|---|---|
| 0 | `Options` (u64) |
| 8 | `Destination` / `DestinationPageArray` |
| 16 | `DestinationPageOffset` (u16) + 6 bytes padding |
| 24 | `DestinationSize` (u32) |
| 32 | `File` (`IDStorageFileX*`) / `Source` / `SourcePageArray` |
| 40 | `FileOffset` / `SourcePageOffset` |
| 48 | `SourceSize` |
| 52 | `IntermediateSize` |
| 56 | `CancellationTag` |
| 64 | `Name` |

Bits of the options word:

| Bits | Meaning |
|---|---|
| 0 | zlib |
| 1–4 | BCPack mode |
| 5–20 | swizzle mode |
| 21 | DestinationIsPhysicalPages |
| 22 | SourceType = MEMORY |
| 23 | SourceIsPhysicalPages |
| 24–63 | reserved |

### Desktop `DSTORAGE_REQUEST` (104 bytes)

| Offset | Field |
|---|---|
| 0 | `CompressionFormat` (low byte) + `Reserved1[7]` |
| 8 | `SourceType` (bit 0) + `DestinationType` (bits 1–7) + 48 reserved bits |
| 16 | `DSTORAGE_SOURCE`, 24 bytes: `File{IDStorageFile*, Offset, Size}` or `Memory{Source, Size}` |
| 40 | `DSTORAGE_DESTINATION`, 40 bytes. The largest members are `TEXTURE_REGION` (8+4+24) and `TILES` (8+16+16). |
| 80 | `UncompressedSize` |
| 88 | `CancellationTag` |
| 96 | `Name` |

### Queue info and descriptors

| Structure | Layout |
|---|---|
| Xbox `QUEUE_DESC` (24) | SourceType u64 @0, Capacity u16 @8, Priority i8 @10, Name @16 |
| Xbox `QUEUE_DESC1` (32) | Xbox `QUEUE_DESC` + queue Options @24 |
| Xbox `QUEUE_INFO` (32) | Desc @0, EmptySlotCount @24, RequestCountUntilAutoSubmit @26 |
| Xbox `QUEUE_INFO1` (40) | Desc1 @0, counters @32 |
| Desktop `QUEUE_INFO` (40) | Desc (incl. Device @24) @0, counters @32 |

### Error records

| Field | Xbox `ERROR_RECORD` (656) | Desktop `ERROR_RECORD` (704) |
|---|---|---|
| FailureCount | @0 | @0 |
| HResult | @8 | @8 |
| CommandType | @12 | @12 |
| Request failure | Options @16, Destination @24, DestSize @32, Filename[260] @36, FileOffset @560, Source @568, SourceSize @576, Tag @584, Name[64] @592 | Filename[260] @16, RequestName[64] @536, `DSTORAGE_REQUEST` @600 |

## Vtable order

| Interface | Slots |
|---|---|
| `IDStorageFactoryX2` | 0 QI, 1 AddRef, 2 Release, 3 CreateQueue, 4 OpenFile, 5 CreateStatusArray, 6 SetCpuAffinity, 7 SetDebugFlags, 8 SetStagingBufferSize, 9 GetStats (X1), 10 CreateQueue1 (X2). Slots 11–15 journal `unmapped-slot` and return `E_NOTIMPL`. |
| Desktop factory (forwarded) | 3 CreateQueue, 4 OpenFile, 5 CreateStatusArray, 6 SetDebugFlags, 7 SetStagingBufferSize |
| `IDStorageQueueX2` | 3 EnqueueRequest, 4 EnqueueStatus, 5 EnqueueSignal, 6 Submit, 7 CancelRequestsWithTag, 8 Close, 9 GetErrorEvent, 10 RetrieveErrorRecord, 11 Query, 12 EnqueueSetEvent (X1), 13 Query1 (X2) |
| `IDStorageFileX` | 3 Close, 4 **GetHandle** (desktop slot 4 is `GetFileInformation` and is never read as a HANDLE) |
| `IDStorageStatusArrayX` | 3 IsComplete, 4 GetHResult |

## What the proxies do

**Factory**
- `QueryInterface` answers only the console IID and `IUnknown`. Desktop IIDs are refused, because handing out a desktop vtable would let the title call it in Xbox order.
- `CreateQueue` and `CreateQueue1` validate the descriptor:
  - source type 0/1, capacity 0x80–0x2000, priority −1..2, reserved option bits 0;
  - the desktop descriptor is built with a null device (the documented contract for memory-destination queues);
  - the queue is asked for as `IDStorageQueue1`, with a fall back to `IDStorageQueue`; `EnqueueSetEvent` is then reported as unsupported.
- `OpenFile` returns a file proxy that keeps the path.
- `CreateStatusArray` returns a status proxy. There is **no** stand-in status array that would report completion for work the host never did.
- `GetStats` zeroes the 256-byte `DSTORAGE_STATS`.

**Queue — `EnqueueRequest`** goes through `xbs_dstorage_abi::adapt_request`:

| Request | Action |
|---|---|
| Uncompressed memory or file request | Forwarded in the desktop layout. The file source is the desktop file **unwrapped from our proxy**; any other pointer is refused (`unknown_file_object`). Destination size must equal source size. |
| zlib (RFC 1950) | Explicit decode path: read (memory or file at `FileOffset`), inflate with Adler-32 checked, write exactly `DestinationSize` bytes. Errors map to `E_DSTORAGE_ZLIB_BAD_HEADER` / `_BAD_DATA` / `_PARITY_FAIL` / `E_DSTORAGE_DECOMPRESSION_ERROR`. |
| BCPack | `storage_failure` / `bcpack_codec_unavailable`. Not forwarded; the codecs are not interchangeable. |
| Swizzle | `unsupported_platform_feature` / `texture_swizzle_mode`. |
| Physical-page destination or source | `unsupported_platform_feature`. The frames behind `XMemAllocatePhysicalPages` are opaque numbers with no host memory, so a "memory copy" there would silently lose data. |
| Reserved bits, null destination, size mismatch, > 1 GiB | `storage_failure` with a specific reason. |

**Queue — other methods**
- A refused or failed request is recorded in the queue's own error record (Xbox layout, first failure kept, failure count summed with the host's). It is also journalled as `storage-refusal` with `classification=…`.
- `EnqueueStatus` unwraps the status proxy. A foreign pointer is refused, so it never reaches the runtime.
- `Query`, `Query1` and `RetrieveErrorRecord` read into a local buffer of the desktop size and copy the Xbox layout out.
- `Close` is idempotent.

**Every object**
- Release has a double-release guard: a Release below zero is journalled as `Release(double)` and ignored. The desktop object is released exactly once, on the final Release.
- A null output pointer returns `E_POINTER`.

**Per-request journal** (`xbs-shim-journal.txt`)

| Record | Fields |
|---|---|
| `queue.request-a` | options; source type (bits 0–7) / destination type (bits 8–15) / page flags (bits 16+); source pointer; destination pointer |
| `queue.request-b` | source size; destination size; source offset; cancellation tag |
| `queue.request-c` | name pointer; intermediate size; verdict (0 forward, 1 zlib, 2 refused); HRESULT |

**COM failures** are one text record each:

```
interface=<I> method=<M> input=0x… hresult=0x… stage=probe_storage_init source_module=xbs_shim(XCRDAPI) host_object=0x…
```

## Stage 3 additions

- **Console factory IID corrected.** It is `62959d11-d45f-4884-a0a3-f7862ea243ae`, in memory `11 9d 95 62 5f d4 84 48 …`.
  - Stage 2 had Data2 reversed, so the proxy never engaged.
  - The constant is now in `xbs-dstorage-abi` and checked by `abi-selftest` against the title's journalled words.
- **Overflow checks** on file offset + size, the destination range and the memory-source range.
- **Staging-buffer budget** (`SetStagingBufferSize`, default 32 MiB) for file requests.
- **Request names:** null unless NUL-terminated within 64 readable bytes.
- **Range checks** on source and destination, region by region, including console reservations that are committed on demand.
- **Bounded zlib:** header, truncation, trailing bytes, output size and the 1 GiB cap are all checked; no partial writes.
- **Real run `launch-1796216782216`:** 25 queues, 12 files, all requests forwarded (verdict 0), no refusals, no `dstoragecore` fail-fast.

## Not implemented (honest limits)

- **BCPack decoding.** Mandy calibrates it from a local profile; not ported.
- **Swizzled destinations.**
- **Physical-page destinations** need a page-frame model with real memory behind each frame. The current `XMemAllocatePhysicalPages` frames have none.
- **zlib decoding is synchronous** on the caller's thread. It completes before any later status or signal in the same queue, so ordering holds, but it is not overlapped with I/O.
- **Nothing was verified against the running title.** No launch was performed in this stage, so the effect on the title is unmeasured.
