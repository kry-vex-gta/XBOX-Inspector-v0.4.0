//! `d3d12_xs!D3D12XboxCreateDevice` and the console device interface.
//!
//! The Scarlett entry point is `D3D12XboxCreateDevice(adapter, params, riid,
//! out)`: the adapter is null for the default GPU, `params` is the console's
//! create block (ring/scratch sizes, debug flags), and the caller gets back a
//! device. The desktop runtime has the same device behind `D3D12CreateDevice`,
//! so the console call is served by creating a real desktop device.
//!
//! The console device interface is not the desktop one slot for slot: it keeps
//! the first methods, adds a block of Scarlett-only ones after
//! `GetCustomHeapProperties`, and carries on with the rest. A title compiled
//! against the console headers therefore calls different slots than the
//! desktop vtable has, which is why the device is handed to the title with a
//! vtable of this shim's own:
//!
//! * every slot is a stub from `vtable_thunks` that names its console number;
//! * `dispatch` looks the number up in [`desktop_slot`] and forwards to that
//!   method of the real device, so the title's numbering never reaches the
//!   runtime;
//! * `GetCustomHeapProperties` has a different calling convention on the
//!   console (the properties come back by value), so slot 26 has its own stub;
//! * the interface IDs the runtime cannot answer are answered by slot 0.

const S_OK: i32 = 0;
const E_FAIL: i32 = 0x8000_4005u32 as i32;
const E_NOINTERFACE: i32 = 0x8000_4002u32 as i32;
const E_NOTIMPL: i32 = 0x8000_4001u32 as i32;

/// `IID_ID3D12Device`.
const IID_DEVICE: [u8; 16] = [
    0xf1, 0x19, 0x98, 0x18, 0xb6, 0x1d, 0x57, 0x4b, 0xbe, 0x54, 0x18, 0x21, 0x33, 0x9b, 0x85, 0xf7,
];

/// `ID3D12CommandAllocator`, for the create-list self test.
const IID_COMMAND_ALLOCATOR: [u8; 16] = [
    0xe4, 0xde, 0x02, 0x61, 0x59, 0xaf, 0x09, 0x4b, 0xb9, 0x99, 0xb4, 0x4d, 0x73, 0xf0, 0x9b, 0x24,
];

const LEVELS: [u32; 4] = [0xC100, 0xC000, 0xB100, 0xB000];

/// Slot 25 of the console device: `GetResourceAllocationInfo`.
///
/// The console form returns the info through a hidden pointer (the first
/// argument), exactly like the desktop runtime, but the title may hand the
/// shim a wrapper object instead of the device itself. The generic dispatch
/// path then substitutes the device for that hidden pointer and the runtime
/// writes into the device object, so a dedicated thunk forwards the title's
/// own destination buffer.
const SLOT_GET_RESOURCE_ALLOCATION_INFO: usize = 25;

/// Slot 26 of the console device: `GetCustomHeapProperties`.
const SLOT_GET_CUSTOM_HEAP_PROPERTIES: usize = 26;

/// The desktop slot that implements it; the runtime's vtable has one
/// `GetResourceAllocationInfo`, where the SDK header declares two.
const DESKTOP_GET_CUSTOM_HEAP_PROPERTIES: usize = 26;

/// Console slots carried by the proxy vtable.
pub const VTABLE_SLOTS: usize = crate::vtable_thunks::VTABLE_SLOTS;

/// `GetCustomHeapProperties`. Everything from `CreateCommandQueue` on sits that
/// many slots further along than it does on the desktop interface.

struct Proxy {
    /// The object the title holds (the one whose vtable was replaced).
    object: usize,
    /// The runtime's own device behind it.
    device: usize,
    /// The runtime vtable, for forwarding.
    table: usize,
    /// Runtime `QueryInterface` and `GetCustomHeapProperties`.
    query: usize,
    heap_properties: usize,
}

static PROXIES: std::sync::Mutex<Vec<Proxy>> = std::sync::Mutex::new(Vec::new());

/// The software rasteriser (`WARP`) when `XBS_WARP` is set.
///
/// The hardware driver answers a malformed descriptor call by faulting inside
/// itself, which ends the process with no clue about the argument at fault.
/// WARP validates the same call and returns `E_INVALIDARG`, and at the sizes a
/// console title asks for it renders a frame in software, which is why it is
/// worth a run even on a machine with a working GPU.
fn warp_adapter() -> usize {
    static ADAPTER: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *ADAPTER.get_or_init(|| unsafe {
        type CreateFactory = unsafe extern "system" fn(*const u8, *mut *mut u8) -> i32;
        type Enum = unsafe extern "system" fn(*mut u8, u32, *mut *mut u8) -> i32;
        type Release = unsafe extern "system" fn(*mut u8) -> u32;
        const IID_FACTORY1: [u8; 16] = [
            0x78, 0xae, 0x0a, 0x77, 0x6f, 0xf2, 0xba, 0x4d, 0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1,
            0xb3, 0x87,
        ];
        let proc = crate::real::resolve("dxgi.dll", "CreateDXGIFactory1");
        if proc == 0 {
            crate::journal("d3d12_xs", "warp-dxgi-missing", [0, 0, 0, 0]);
            return 0;
        }
        let create: CreateFactory = std::mem::transmute(proc);
        let mut factory: *mut u8 = std::ptr::null_mut();
        let rc = create(IID_FACTORY1.as_ptr(), &mut factory);
        if rc < 0 || factory.is_null() {
            crate::journal("d3d12_xs", "warp-factory", [rc as usize, 0, 0, 0]);
            return 0;
        }
        let table = *(factory as *const *const usize);
        let enumerator: Enum = std::mem::transmute(*table.add(12));
        let release: Release = std::mem::transmute(*table.add(2));
        let mut found = 0usize;
        let mut index = 0u32;
        loop {
            let mut adapter: *mut u8 = std::ptr::null_mut();
            if enumerator(factory, index, &mut adapter) < 0 || adapter.is_null() {
                break;
            }
            // `DXGI_ADAPTER_DESC1.Flags` sits past the description, the ids,
            // the three memory sizes and the LUID; bit 1 is "software".
            let flags = *(adapter.add(304) as *const u32);
            if flags & 2 != 0 && found == 0 {
                found = adapter as usize;
            } else {
                let drop: Release = std::mem::transmute(*(adapter as *const *const usize).add(2));
                drop(adapter);
            }
            index += 1;
        }
        release(factory);
        crate::journal("d3d12_xs", "warp-adapter", [found, index as usize, 0, 0]);
        found
    })
}

fn create_device_proc() -> usize {
    static PROC: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *PROC.get_or_init(|| crate::real::resolve("d3d12.dll", "D3D12CreateDevice"))
}

fn guid_bytes(riid: *const u8) -> [u8; 16] {
    if riid.is_null() {
        return [0; 16];
    }
    let mut bytes = [0u8; 16];
    unsafe { std::ptr::copy_nonoverlapping(riid, bytes.as_mut_ptr(), 16) };
    bytes
}

fn method(table: usize, slot: usize) -> usize {
    unsafe { *(table as *const usize).add(slot) }
}

fn guid_words(riid: *const u8) -> [usize; 4] {
    let bytes = guid_bytes(riid);
    let mut words = [0usize; 4];
    for (i, word) in words.iter_mut().enumerate() {
        *word = u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
    }
    words
}

fn is_device_iid(riid: *const u8) -> bool {
    !riid.is_null() && guid_bytes(riid) == IID_DEVICE
}

thread_local! {
    /// Interface ID the title asked the device for, answered by the proxy.
    static CONSOLE_IID: std::cell::RefCell<[u8; 16]> = const { std::cell::RefCell::new([0; 16]) };
}

/// `ID3D12GraphicsCommandList` as the desktop SDK defines it.
const IID_GRAPHICS_COMMAND_LIST: [u8; 16] = [
    0x0f, 0x0d, 0x16, 0x5b, 0x1b, 0xac, 0x85, 0x41, 0x8b, 0xa8, 0xb3, 0xae, 0x42, 0xa5, 0xa4, 0x55,
];

/// Interface IDs the title asks for while the runtime knows the desktop one.
///
/// The Scarlett SDK renames its D3D12 interfaces (`…GraphicsCommandListX` and
/// friends), so a create call that forwards the title's ID fails with
/// `E_INVALIDARG` even when the method itself is understood.
const IID_TRANSLATION: [(&[u8; 16], &[u8; 16]); 1] = [(
    &[
        0x90, 0x78, 0x82, 0xc3, 0x24, 0x40, 0x4c, 0x47, 0x98, 0xcf, 0x64, 0x5b, 0x51, 0xdc, 0x48,
        0x74,
    ],
    &IID_GRAPHICS_COMMAND_LIST,
)];

/// The desktop ID for the ID the title passed, or the title's own ID.
fn translate_iid(riid: usize) -> usize {
    if riid == 0 {
        return 0;
    }
    let asked = guid_bytes(riid as *const u8);
    for (console, desktop) in IID_TRANSLATION {
        if asked == *console {
            return desktop.as_ptr() as usize;
        }
    }
    riid
}

/// console slot -> desktop slot, or `None` for a method the desktop runtime
/// does not have.
///
/// The console interface is not the desktop interface plus appended methods:
/// Scarlett-only methods are mixed in, and a few desktop methods sit at other
/// numbers. Every entry below was read off the title calling it: the arguments
/// it passes and the interface ID it asks for name the method.
fn desktop_slot(console: usize) -> Option<usize> {
    Some(match console {
        // Slots below 47 mean the same thing on both interfaces: 8
        // `CreateCommandQueue`, 9 `CreateCommandAllocator`, 26
        // `GetCustomHeapProperties` (through `SLOT_GET_CUSTOM_HEAP_PROPERTIES`)
        // and 36 `CreateFence`, all confirmed by their interface IDs.
        // The console's later slots are its own numbering, not desktop ones:
        // 48 creates another queue and 73 creates a command list, which on the
        // desktop runtime are 8 and 12. Their descriptors are unpacked in
        // `dispatch`.
        48 => 8,
        73 => 12,
        _ if console < 47 => console,
        _ => return None,
    })
}

fn proxy_of(object: *mut u8) -> Option<(usize, usize, usize, usize)> {
    PROXIES.lock().ok().and_then(|list| {
        list.iter()
            .rev()
            .find(|p| p.object == object as usize)
            .map(|p| (p.device, p.table, p.query, p.heap_properties))
    })
}

/// The most recently installed proxy.
///
/// The vtable this thunk came from is only ever written onto a device proxy, so
/// a call whose `this` is some other object is the title handing an internal
/// wrapper where COM expects the device itself. At start-up there is one device
/// in the process and the wrapper stands for it, so the call is forwarded to it;
/// refusing instead sends the title down its error path, which tears the device
/// down.
fn last_proxy() -> Option<(usize, usize, usize, usize)> {
    PROXIES.lock().ok().and_then(|list| {
        list.last()
            .map(|p| (p.device, p.table, p.query, p.heap_properties))
    })
}

/// Calls forwarded from a wrapper object rather than from the device pointer.
static WRAPPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `IID_ID3D12DescriptorHeap`.
const IID_DESCRIPTOR_HEAP: [u8; 16] = [
    0x1d, 0x47, 0xfb, 0x8e, 0x6c, 0x61, 0x49, 0x4f, 0x90, 0xf7, 0x12, 0x7b, 0xb7, 0x63, 0xfa, 0x51,
];

/// A descriptor heap the shim owns, for the destination handles a title forms
/// as heap indices instead of addresses.
static SHIM_HEAP: std::sync::Mutex<Option<(usize, usize)>> = std::sync::Mutex::new(None);

/// Where the console form of a view call keeps its destination descriptor, and
/// where it keeps the resource that descriptor views.
///
/// The destination is not the same argument for every method: reading `args[1]`
/// for all of them turns the null `pCounterResource` of an unordered-access view
/// into a descriptor index, and the view call is then answered without the
/// runtime ever seeing it. That is why no render target existed by the time the
/// depth target was created.
fn view_arguments(console: usize) -> Option<(usize, Option<usize>)> {
    Some(match console {
        // `CreateConstantBufferView(pDesc, DestDescriptor)`
        17 => (1, None),
        // `CreateShaderResourceView(pResource, pDesc, DestDescriptor)`
        18 => (2, Some(0)),
        // `CreateUnorderedAccessView(pResource, pCounterResource, pDesc, Dest)`
        19 => (3, Some(0)),
        // `CreateRenderTargetView` / `CreateDepthStencilView(pResource, pDesc, Dest)`
        20 | 21 => (2, Some(0)),
        // `CreateSampler(pDesc, DestDescriptor)`
        22 => (1, None),
        _ => return None,
    })
}

/// A destination descriptor the console wrote as a heap slot, as the CPU
/// address the desktop runtime writes descriptors to.
unsafe fn descriptor_address(device: usize, table: usize, value: usize) -> usize {
    if value == 0 || value >= 0x10000 {
        return value;
    }
    shim_descriptor_heap(device, table)
        .map(|(base, stride)| base + value * stride)
        .unwrap_or(value)
}

/// Create (once) a heap large enough for every index the title has used, and
/// report its first CPU handle and the increment between descriptors.
unsafe fn shim_descriptor_heap(device: usize, table: usize) -> Option<(usize, usize)> {
    if let Ok(cache) = SHIM_HEAP.lock() {
        if let Some(found) = *cache {
            return Some(found);
        }
    }
    // `D3D12_DESCRIPTOR_HEAP_DESC { Type, NumDescriptors, Flags, NodeMask }`.
    let desc: [u32; 4] = [0, 1 << 16, 0, 0];
    type Create = unsafe extern "system" fn(usize, *const u32, *const u8, *mut usize) -> i32;
    let create: Create = std::mem::transmute(method(table, 14));
    let mut heap = 0usize;
    let hr = create(
        device,
        desc.as_ptr(),
        IID_DESCRIPTOR_HEAP.as_ptr(),
        &mut heap,
    );
    if hr < 0 || heap == 0 {
        crate::journal("d3d12_xs", "shim-heap-failed", [hr as usize, heap, 0, 0]);
        return None;
    }
    type Increment = unsafe extern "system" fn(usize, u32) -> u32;
    let increment: Increment = std::mem::transmute(method(table, 15));
    let stride = increment(device, 0) as usize;
    let heap_table = *(heap as *const *const usize);
    if heap_table.is_null() || stride == 0 {
        return None;
    }
    // `GetCPUDescriptorHandleForHeapStart` returns the 8-byte handle in `rax`.
    // Desktop ABI of a member returning a struct: `(this, *out)`.
    type Start = unsafe extern "system" fn(usize, *mut usize) -> *mut usize;
    let start: Start = std::mem::transmute(method(heap_table as usize, 9));
    let mut base = 0usize;
    start(heap, &mut base);
    if base == 0 {
        return None;
    }
    crate::journal(
        "d3d12_xs",
        "shim-heap",
        [heap, base, stride, desc[1] as usize],
    );
    let found = (base, stride);
    if let Ok(mut cache) = SHIM_HEAP.lock() {
        *cache = Some(found);
    }
    Some(found)
}

/// How often each console slot has been called, so the journal shows the
/// sequence of methods once instead of a frame's worth of repetition.
static CALLS: [std::sync::atomic::AtomicU32; VTABLE_SLOTS] =
    [const { std::sync::atomic::AtomicU32::new(0) }; VTABLE_SLOTS];

/// The call in flight, so an access violation inside the runtime can name the
/// method and the words that were handed to it instead of only its stack.
pub static LAST: [std::sync::atomic::AtomicUsize; 8] =
    [const { std::sync::atomic::AtomicUsize::new(0) }; 8];

/// Forward one console device call to the desktop method it means.
pub unsafe fn dispatch(console: usize, object: *mut u8, args: [usize; 7]) -> usize {
    for (cell, value) in LAST.iter().zip([
        console,
        object as usize,
        args[0],
        args[1],
        args[2],
        args[3],
        args[4],
        args[5],
    ]) {
        cell.store(value, std::sync::atomic::Ordering::Relaxed);
    }
    let proxy = proxy_of(object).or_else(|| {
        let found = last_proxy();
        if let Some((device, _, _, _)) = found {
            let n = WRAPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n < 16 {
                crate::journal(
                    "d3d12_xs",
                    "dispatch-wrapper",
                    [console, object as usize, device, n as usize],
                );
            }
        }
        found
    });
    let Some((device, table, query, _)) = proxy else {
        crate::journal(
            "d3d12_xs",
            "dispatch-unowned",
            [console, object as usize, 0, 0],
        );
        return E_FAIL as usize;
    };
    let seen = CALLS[console].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if seen < 2 && matches!(console, 8 | 9 | 36 | 48 | 73) {
        let riid_at = match console {
            36 => args[2],
            73 => args[3],
            _ => args[1],
        };
        let words = guid_words(riid_at as *const u8);
        crate::journal(
            "d3d12_xs",
            &format!("device[{console}]-riid"),
            [words[0], words[1], words[2], words[3]],
        );
    }
    if seen < 4 {
        crate::journal(
            "d3d12_xs",
            &format!("device[{console}]"),
            [device, args[0], args[1], args[2]],
        );
        if matches!(console, 16..=32) {
            crate::journal(
                "d3d12_xs",
                &format!("device[{console}]-args"),
                [args[3], args[4], args[5], args[6]],
            );
            if seen == 0 {
                crate::trace_callers();
            }
        }
    }
    let mut args = args;
    // The Scarlett queue descriptor has flag bits and node masks the desktop
    // runtime rejects (`E_INVALIDARG`), so the queue is created with the parts
    // both sides agree on: its type, priority and the timeout bit.
    let mut queue_desc = [0u32; 4];
    if matches!(console, 8 | 48) {
        if args[0] == 0 {
            return E_FAIL as usize;
        }
        let words = args[0] as *const u32;
        queue_desc[0] = *words;
        queue_desc[1] = *words.add(1);
        queue_desc[2] = *words.add(2) & 1;
        args[0] = queue_desc.as_mut_ptr() as usize;
    }
    // The title's own list interface ID, kept for the fallback form.
    let riid_raw = if console == 73 { args[3] } else { 0 };
    // Interface IDs the runtime has no idea about, on the slots that take one.
    match console {
        8 | 9 | 48 => args[1] = translate_iid(args[1]),
        36 => args[2] = translate_iid(args[2]),
        73 => args[3] = translate_iid(args[3]),
        _ => {}
    }
    // The console `CreateCommandList` describes the list with a block the
    // desktop method does not take: its type is the block's first word.
    let mut list_type = 0usize;
    if console == 73 {
        if args[0] == 0 {
            return E_FAIL as usize;
        }
        list_type = *(args[0] as *const u32) as usize & 3;
        if seen < 4 {
            crate::journal(
                "d3d12_xs",
                "device[73]-desc",
                [list_type, args[1], args[2], args[3]],
            );
            // Every word the console form carries: which of them is the
            // allocator, which is the out pointer, and which is nothing the
            // desktop runtime wants, is decided from this, not from guessing.
            crate::journal(
                "d3d12_xs",
                "device[73]-args",
                [args[0], args[1], args[2], args[3]],
            );
            crate::journal(
                "d3d12_xs",
                "device[73]-args2",
                [args[4], args[5], args[6], 0],
            );
            // The first words of the descriptor block say what kind of list
            // the console form is asking for.
            let block = args[0] as *const u32;
            if crate::faults::readable(args[0], 0x20) {
                crate::journal(
                    "d3d12_xs",
                    "device[73]-block",
                    [
                        *block as usize,
                        *block.add(1) as usize,
                        *block.add(2) as usize,
                        *block.add(3) as usize,
                    ],
                );
            }
        }
    }
    // Scarlett hands the title descriptor handles that are heap-relative
    // indices (`{0}`, `{1}`), where the desktop runtime expects CPU addresses
    // into a heap it allocated. Passing an index through reaches the driver as
    // an address and traps inside it, so the index forms are recognised here
    // and answered without the runtime: a copy onto the same slot is a no-op by
    // definition, and a copy between two index slots has no desktop storage to
    // land in until the title creates its own heap.
    if console == 24 {
        let (count, dest, src) = (args[0], args[1], args[2]);
        if count < 0x10000 && dest < 0x10000 && src < 0x10000 {
            if seen < 8 {
                crate::journal(
                    "d3d12_xs",
                    "copy-descriptors-index",
                    [count, dest, src, args[3]],
                );
            }
            if dest == src {
                if seen < 8 {
                    crate::journal("d3d12_xs", "copy-descriptors-noop", [count, dest, src, 0]);
                }
                return S_OK as usize;
            }
            return S_OK as usize;
        }
    }
    // A view's destination descriptor is a different argument on every method,
    // and the console writes it as a heap slot where the desktop runtime wants
    // a CPU address. Translate the right argument, and tell the runtime what the
    // view is being created for.
    if let Some((dest_at, resource_at)) = view_arguments(console) {
        let mut dest = args[dest_at];
        let resource = resource_at.map(|at| args[at]).unwrap_or(0);
        // A target view needs a resource. The runtime answers a null one with
        // `DXGI_ERROR_INVALID_CALL`, which the title reads as a dead device and
        // reacts to by removing it, so the call is skipped and the descriptor
        // stays empty instead.
        // The same holds for shader-resource and unordered-access views while
        // the console resource-creation slot (70) has no desktop counterpart:
        // the resource the view names was never created, and a null view with
        // a console view description is refused the same way.
        if matches!(console, 18 | 19 | 20 | 21) && resource == 0 {
            if seen < 8 {
                crate::journal(
                    "d3d12_xs",
                    &format!("device[{console}]-null-resource"),
                    [dest, args[1], args[2], args[3]],
                );
            }
            return S_OK as usize;
        }
        if dest != 0 && dest < 0x10000 {
            dest = descriptor_address(device, table, dest);
            args[dest_at] = dest;
        }
        if seen < 8 {
            crate::journal(
                "d3d12_xs",
                &format!("device[{console}]-view"),
                [resource, args[dest_at], args[0], args[1]],
            );
        }
        if args[dest_at] == 0 {
            return S_OK as usize;
        }
    }
    if console == SLOT_VIEW_FROM_ADDRESS {
        return view_from_address(device, table, query, args, seen) as usize;
    }
    // Slot 62 must always return a live pipeline object. Returning S_OK with
    // a null output was the direct cause of repeated AVs in
    // XboxBvhBuilder.dll+0xC4F3 after its SetName/use path. The stand-in is
    // the default deterministic contract; real DXIL compilation remains an
    // explicit experiment because the title's BVH watchdog can otherwise
    // hold the render barrier indefinitely.
    if console == SLOT_COMPUTE_PIPELINE {
        return compute_pipeline(device, table, args, seen) as usize;
    }
    // Slot 86: the title's graphics pipeline stream. Its shaders are looked up in the
    // precompiled cache (journalled coverage); the call itself is handled as before.
    if console == SLOT_PIPELINE_STATE {
        crate::shadercache::observe_stream(args[0]);
    }
    // Slot 86 (graphics pipeline) is left console-only on purpose: a stand-in
    // object there is handed to the real runtime (`SetPipelineState`) and the
    // NVIDIA driver fail-fasts on it (0xC0000409, Phase 3 run). See
    // `pipeline_state` for the experiment; it needs real shader translation.
    if console == SLOT_PLACED_AT_ADDRESS {
        return placed_at_address(device, table, query, args, seen) as usize;
    }
    // `CreateCommandSignature(desc, rootSignature, riid, out)`: the console
    // numbers some indirect-argument types past the desktop enum (graphics
    // init at `game+0x2479605` asks for type 0x69 with a 12-byte stride, a
    // dispatch). A type the desktop does not know is mapped by the size of
    // the argument it describes.
    let mut signature = [0usize; 3];
    let mut arguments = [0u32; 64];
    if console == 41 && args[0] != 0 && crate::faults::readable(args[0], 24) {
        let d = args[0] as *const u8;
        let stride = (d as *const u32).read_unaligned();
        let count = ((d.add(4) as *const u32).read_unaligned() as usize).min(8);
        let list = (d.add(8) as *const usize).read_unaligned();
        if list != 0 && crate::faults::readable(list, count * 32) {
            // D3D12_INDIRECT_ARGUMENT_DESC is 16 bytes (type + 12-byte union).
            std::ptr::copy_nonoverlapping(list as *const u32, arguments.as_mut_ptr(), count * 4);
            for i in 0..count {
                let kind = arguments[i * 4];
                if kind > 11 {
                    let mapped = match stride {
                        16 => 0,
                        20 => 1,
                        _ => 2,
                    };
                    crate::journal(
                        "d3d12_xs",
                        "indirect-type",
                        [kind as usize, mapped as usize, stride as usize, count],
                    );
                    arguments[i * 4] = mapped;
                }
            }
            std::ptr::copy_nonoverlapping(d as *const usize, signature.as_mut_ptr(), 3);
            signature[1] = arguments.as_ptr() as usize;
            args[0] = signature.as_ptr() as usize;
        }
    }
    // `CreateDescriptorHeap(desc, riid, out)`: console flag bits and limits
    // the desktop refuses, and a heap whose handle getters use the console
    // return convention.
    let mut heap_desc = [0u32; 4];
    if console == 14 && args[0] != 0 && crate::faults::readable(args[0], 16) {
        let d = args[0] as *const u32;
        for (i, w) in heap_desc.iter_mut().enumerate() {
            *w = d.add(i).read_unaligned();
        }
        if seen < 8 {
            crate::journal("d3d12_xs", "heap-desc", heap_desc.map(|w| w as usize));
        }
        let kind = heap_desc[0];
        heap_desc[2] &= 1;
        if kind >= 2 {
            heap_desc[2] = 0;
        }
        if kind == 1 && heap_desc[2] == 1 {
            heap_desc[1] = heap_desc[1].min(2048);
        }
        heap_desc[1] = heap_desc[1].clamp(1, 1_000_000);
        heap_desc[3] = 0;
        args[0] = heap_desc.as_ptr() as usize;
    }
    let Some(desktop) = desktop_slot(console) else {
        // A Scarlett-only method: no desktop equivalent exists.
        if seen < 4 {
            crate::journal(
                "d3d12_xs",
                &format!("device[{console}]-console-only"),
                [args[0], args[1], args[2], args[3]],
            );
            crate::journal(
                "d3d12_xs",
                &format!("device[{console}]-console-args"),
                [args[4], args[5], args[6], object as usize],
            );
            if seen == 0 {
                crate::trace_callers();
            }
        }
        return S_OK as usize;
    };
    if desktop >= VTABLE_SLOTS {
        return E_NOTIMPL as usize;
    }
    let slot = *(table as *const usize).add(desktop);
    if slot == 0 {
        return E_NOTIMPL as usize;
    }
    type F =
        unsafe extern "system" fn(usize, usize, usize, usize, usize, usize, usize, usize) -> usize;
    let f: F = std::mem::transmute(slot);
    if console == 73 {
        // On the runtimes measured here the create-list slot takes two extra
        // leading words (`node mask` and a flags word that has to be zero)
        // before the allocator, and the documented five-argument form answers
        // `E_INVALIDARG`. The shifted form goes first so that a refused call
        // cannot leave the allocator claimed by a half-built list; the
        // documented form stays as the fallback for runtimes that want it.
        let (alloc, state, out) = (args[1], args[2], args[4]);
        let translated = args[3];
        if seen == 0 {
            // Does a pair the shim builds itself work from this process? If it
            // does, the title's own objects are what the runtime refuses.
            type Alloc = unsafe extern "system" fn(usize, usize, usize, usize) -> usize;
            let make: Alloc = std::mem::transmute(method(table, 9));
            let mut test_alloc: usize = 0;
            let made = make(
                device,
                0,
                IID_COMMAND_ALLOCATOR.as_ptr() as usize,
                &mut test_alloc as *mut usize as usize,
            );
            let mut test_list: usize = 0;
            let listed = f(
                device,
                0,
                0,
                test_alloc,
                0,
                IID_GRAPHICS_COMMAND_LIST.as_ptr() as usize,
                &mut test_list as *mut usize as usize,
                0,
            );
            crate::journal(
                "d3d12_xs",
                "device[73]-selftest",
                [made, test_alloc, listed, test_list],
            );
        }
        let mut result = f(device, 0, list_type, alloc, state, translated, out, 0);
        if (result as i32) < 0 {
            crate::journal("d3d12_xs", "device[73]-retry", [0, list_type, result, 1]);
            result = f(device, 0, list_type, alloc, state, riid_raw, out, 0);
        }
        if (result as i32) < 0 {
            crate::journal(
                "d3d12_xs",
                "device[73]-retry",
                [list_type, alloc, result, 2],
            );
            result = f(device, list_type, alloc, state, translated, out, 0, 0);
        }
        if seen < 4 {
            crate::journal(
                "d3d12_xs",
                "device[73]-retry-final",
                [list_type, out, result, 0],
            );
        }
        if (result as i32) >= 0 && out != 0 && crate::faults::readable(out, 8) {
            wrap_command_list(*(out as *const usize));
        }
        if (result as i32) < 0 {
            static FAILED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            if FAILED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 16 {
                crate::journal(
                    "d3d12_xs",
                    "device[73]-failed",
                    [seen as usize, list_type, alloc, result],
                );
            }
        }
        if seen < 4 {
            crate::journal(
                "d3d12_xs",
                &format!("device[{console}]-result"),
                [console, desktop, result, slot],
            );
        }
        return result;
    }
    let result = f(
        device, args[0], args[1], args[2], args[3], args[4], args[5], args[6],
    );
    if console == 14 && (result as i32) >= 0 && args[2] != 0 && crate::faults::readable(args[2], 8)
    {
        wrap_descriptor_heap(*(args[2] as *const usize));
    }
    if (result as i32) < 0 && desktop < 44 && !(17..=24).contains(&desktop) {
        static FAILED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if FAILED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 32 {
            crate::journal(
                "d3d12_xs",
                &format!("device[{console}]-failed"),
                [seen as usize, result, args[0], args[1]],
            );
        }
    }
    if seen < 4 {
        crate::journal(
            "d3d12_xs",
            &format!("device[{console}]-result"),
            [console, desktop, result, slot],
        );
        // What the runtime handed back. The title passes these pointers into
        // later create calls, so a released or never-created object shows up
        // here as a mismatch instead of as a removed device.
        if (result as i32) >= 0 {
            let out = match console {
                8 | 9 => args[2],
                36 => args[3],
                _ => 0,
            };
            if out != 0 && crate::faults::readable(out, 8) {
                let made = (out as *const usize).read_unaligned();
                crate::journal(
                    "d3d12_xs",
                    &format!("device[{console}]-out"),
                    [made, out, args[0], args[1]],
                );
            }
        }
    }
    result
}

unsafe extern "system" fn query_interface_thunk(
    object: *mut u8,
    riid: *const u8,
    out: *mut *mut u8,
) -> i32 {
    if out.is_null() {
        return E_FAIL;
    }
    let console = CONSOLE_IID.with(|iid| *iid.borrow());
    if is_device_iid(riid) || guid_bytes(riid) == console {
        let Some((_device, table, _, _)) = proxy_of(object) else {
            return E_NOINTERFACE;
        };
        type AddRef = unsafe extern "system" fn(*mut u8) -> u32;
        let add_ref: AddRef = std::mem::transmute(*(table as *const usize).add(1));
        add_ref(object);
        *out = object;
        return S_OK;
    }
    let Some((device, _, query, _)) = proxy_of(object) else {
        return E_NOINTERFACE;
    };
    if query == 0 {
        return E_NOINTERFACE;
    }
    type Query = unsafe extern "system" fn(usize, *const u8, *mut *mut u8) -> i32;
    let query: Query = std::mem::transmute(query);
    query(device, riid, out)
}

/// Console `GetCustomHeapProperties(nodeMask, heapType)` returns the properties
/// by value, so the hidden return slot holds the destination and `this` moves
/// to `rdx`. The desktop slot wants `(this, out, nodeMask, heapType)`.
unsafe extern "system" fn get_custom_heap_properties_thunk(
    out: *mut u8,
    object: *mut u8,
    node_mask: u32,
    heap_type: u32,
) {
    let Some((device, _table, _, heap_properties)) = proxy_of(object) else {
        return;
    };
    let seen =
        CALLS[SLOT_GET_CUSTOM_HEAP_PROPERTIES].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if seen < 4 {
        crate::journal(
            "d3d12_xs",
            "heap-props",
            [device, out as usize, node_mask as usize, heap_type as usize],
        );
    }
    if heap_properties == 0 {
        return;
    }
    type F = unsafe extern "system" fn(usize, *mut u8, u32, u32);
    let f: F = std::mem::transmute(heap_properties);
    f(device, out, node_mask, heap_type);
}

/// Console `GetResourceAllocationInfo(out, this, visibleMask, numDescs, pDescs)`
/// returns the info through the hidden pointer the title supplies. The generic
/// dispatch path substitutes the device for that pointer, so the runtime writes
/// into the device object instead of the title's buffer; this thunk keeps the
/// title's destination and forwards the rest.
unsafe extern "system" fn get_resource_allocation_info_thunk(
    out: *mut u8,
    object: *mut u8,
    visible_mask: u32,
    num_descs: u32,
    p_descs: *const u8,
) -> *mut u8 {
    let (device, table) = match proxy_of(object) {
        Some((d, t, _, _)) => (d, t),
        None => match last_proxy() {
            Some((d, t, _, _)) => (d, t),
            None => return std::ptr::null_mut(),
        },
    };
    let slot = *(table as *const usize).add(25);
    if slot == 0 || out.is_null() {
        return out;
    }
    // Desktop ABI of a C++ member returning a struct: `this` in rcx, the
    // hidden return buffer in rdx. Handing the buffer as `this` made the
    // runtime write `{SizeInBytes, Alignment}` over the device's own vtable
    // pointer, after which every call through the device (and through the
    // twelve globals the title copies it into) fetched its method from -1.
    type F = unsafe extern "system" fn(usize, *mut u8, u32, u32, *const u8) -> *mut u8;
    let f: F = std::mem::transmute(slot);
    let seen =
        CALLS[SLOT_GET_RESOURCE_ALLOCATION_INFO].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    f(device, out, visible_mask, num_descs, p_descs);
    let failed = (out as *const usize).read_unaligned() == usize::MAX;
    if failed && !p_descs.is_null() && num_descs as usize <= 64 {
        if seen < 8 {
            for i in 0..4usize {
                let w = p_descs.add(i * 16) as *const u32;
                crate::journal(
                    "d3d12_xs",
                    "alloc-info-desc",
                    [
                        w.read_unaligned() as usize,
                        w.add(1).read_unaligned() as usize,
                        w.add(2).read_unaligned() as usize,
                        w.add(3).read_unaligned() as usize,
                    ],
                );
            }
        }
        // Console descriptions carry values the desktop runtime rejects:
        // console-only layouts (swizzle modes), console flag bits and
        // alignments the desktop has no placement for. Retry with the
        // desktop-legal subset so the title gets a real size back.
        let n = num_descs as usize;
        let mut copy = vec![0u8; n * DESC_BYTES];
        std::ptr::copy_nonoverlapping(p_descs, copy.as_mut_ptr(), n * DESC_BYTES);
        for d in copy.chunks_mut(DESC_BYTES) {
            sanitize_resource_desc(d.as_mut_ptr());
        }
        f(device, out, visible_mask, num_descs, copy.as_ptr());
        if seen < 8 {
            crate::journal(
                "d3d12_xs",
                "alloc-info-sanitized",
                [
                    n,
                    (out as *const usize).read_unaligned(),
                    (out as *const usize).add(1).read_unaligned(),
                    0,
                ],
            );
        }
    }
    if seen < 8 {
        let info = out as *const usize;
        crate::journal(
            "d3d12_xs",
            "alloc-info",
            [
                num_descs as usize,
                info.read_unaligned(),
                info.add(1).read_unaligned(),
                object as usize,
            ],
        );
    }
    out
}

/// Console slot 70: a shader-resource view over a raw GPU virtual address.
///
/// Read off the title (`game+0x4EC5BB0` → `game+0x4ECC800`):
/// `m70(this, const D3D12_RESOURCE_DESC*, const SrvDescX*, DestDescriptor)`,
/// followed by a cache-line write-back of the destination descriptor. The
/// view description is the desktop `D3D12_SHADER_RESOURCE_VIEW_DESC` (buffer
/// form, 0x28 bytes) with one console extension: the GPU address of the data
/// at `+0x28`. The console has unified memory, so the address is an ordinary
/// address of this process. The desktop has no "view of an address" call, so
/// the memory is opened as a heap (`ID3D12Device3::OpenExistingHeapFromAddress`),
/// one buffer is placed over the whole allocation, and the view is created
/// over that buffer with its first element moved to the address.
const SLOT_VIEW_FROM_ADDRESS: usize = 70;

const IID_DEVICE3: [u8; 16] = [
    0x15, 0xdc, 0xda, 0x81, 0xad, 0x2b, 0x92, 0x43, 0x93, 0xc5, 0x10, 0x13, 0x45, 0xc4, 0xaa, 0x98,
];
const IID_HEAP: [u8; 16] = [
    0x02, 0x25, 0x3b, 0x6b, 0x51, 0x6e, 0xb3, 0x45, 0x90, 0xee, 0x98, 0x84, 0x26, 0x5e, 0x8d, 0xf3,
];
const IID_RESOURCE: [u8; 16] = [
    0xbe, 0x42, 0x64, 0x69, 0x2e, 0xa7, 0x59, 0x40, 0xbc, 0x79, 0x5b, 0x5c, 0x98, 0x04, 0x0f, 0xad,
];

/// Allocations already opened as a heap: (base, size, buffer).
static ADDRESS_BUFFERS: std::sync::Mutex<Vec<(usize, usize, usize)>> =
    std::sync::Mutex::new(Vec::new());

/// The whole `VirtualAlloc` allocation that contains `address`: its base and
/// the length of every region that shares that base.
unsafe fn allocation_of(address: usize) -> Option<(usize, usize)> {
    let mut info = [0usize; 6];
    if crate::fwd::VirtualQuery(address as *const u8, info.as_mut_ptr() as *mut u8, 48) == 0 {
        return None;
    }
    let base = info[1];
    if base == 0 || (info[4] as u32) != 0x1000 {
        return None;
    }
    let mut end = base;
    loop {
        if crate::fwd::VirtualQuery(end as *const u8, info.as_mut_ptr() as *mut u8, 48) == 0
            || info[1] != base
        {
            break;
        }
        end = info[0] + info[3];
    }
    (end > base).then_some((base, end - base))
}

/// A desktop buffer whose storage is the process memory at `address`.
unsafe fn buffer_over(
    device: usize,
    table: usize,
    query: usize,
    address: usize,
) -> Option<(usize, usize)> {
    let (base, size) = allocation_of(address)?;
    if let Ok(list) = ADDRESS_BUFFERS.lock() {
        if let Some(&(b, _, buffer)) = list
            .iter()
            .find(|&&(b, s, _)| address >= b && address < b + s)
        {
            return (buffer != 0).then_some((buffer, address - b));
        }
    }
    let remember = |buffer: usize| {
        if let Ok(mut list) = ADDRESS_BUFFERS.lock() {
            list.push((base, size, buffer));
        }
    };
    // The heap must cover a whole allocation and come in 64 KiB units.
    if base & 0xFFFF != 0 || size & 0xFFFF != 0 || query == 0 {
        crate::journal("d3d12_xs", "va-view-unaligned", [address, base, size, 0]);
        remember(0);
        return None;
    }
    type Query = unsafe extern "system" fn(usize, *const u8, *mut usize) -> i32;
    let mut device3 = 0usize;
    let hr = std::mem::transmute::<usize, Query>(query)(device, IID_DEVICE3.as_ptr(), &mut device3);
    if hr < 0 || device3 == 0 {
        crate::journal("d3d12_xs", "va-view-no-device3", [hr as usize, 0, 0, 0]);
        remember(0);
        return None;
    }
    // ID3D12Device3::OpenExistingHeapFromAddress. The interface answers with
    // the same object, whose vtable is now the console proxy, so the method
    // comes from the runtime table saved when the proxy was installed (the
    // runtime's device interfaces are one single-inheritance table).
    type Open = unsafe extern "system" fn(usize, usize, *const u8, *mut usize) -> i32;
    let open: Open = std::mem::transmute(method(table, 48));
    let mut heap = 0usize;
    let hr = open(device, base, IID_HEAP.as_ptr(), &mut heap);
    if hr < 0 || heap == 0 {
        crate::journal(
            "d3d12_xs",
            "va-view-heap-failed",
            [hr as usize, base, size, 0],
        );
        remember(0);
        return None;
    }
    if let Ok(mut heaps) = ADDRESS_HEAPS.lock() {
        heaps.push((base, size, heap));
    }
    // A row-major buffer over the whole heap. Heaps opened from an address
    // are cross-adapter heaps, and resources in them must say so.
    let mut desc = [0u8; DESC_BYTES];
    let d = desc.as_mut_ptr();
    (d as *mut u32).write_unaligned(1);
    (d.add(16) as *mut u64).write_unaligned(size as u64);
    (d.add(24) as *mut u32).write_unaligned(1);
    (d.add(28) as *mut u16).write_unaligned(1);
    (d.add(30) as *mut u16).write_unaligned(1);
    (d.add(36) as *mut u32).write_unaligned(1);
    (d.add(44) as *mut u32).write_unaligned(1);
    (d.add(48) as *mut u32).write_unaligned(0x10);
    // ID3D12Device::CreatePlacedResource
    type Place = unsafe extern "system" fn(
        usize,
        usize,
        u64,
        *const u8,
        u32,
        usize,
        *const u8,
        *mut usize,
    ) -> i32;
    let place: Place = std::mem::transmute(method(table, 29));
    let mut buffer = 0usize;
    let hr = place(device, heap, 0, d, 0, 0, IID_RESOURCE.as_ptr(), &mut buffer);
    crate::journal("d3d12_xs", "va-heap", [base, size, hr as usize, buffer]);
    if hr < 0 || buffer == 0 {
        remember(0);
        return None;
    }
    remember(buffer);
    Some((buffer, address - base))
}

unsafe fn view_from_address(
    device: usize,
    table: usize,
    query: usize,
    args: [usize; 7],
    seen: u32,
) -> i32 {
    let (resource_desc, view, dest) = (args[0], args[1], args[2]);
    if view == 0 || dest == 0 || !crate::faults::readable(view, 0x30) {
        return S_OK;
    }
    let address = (view as *const u8)
        .add(0x28)
        .cast::<usize>()
        .read_unaligned();
    if seen < 4 {
        let q = |p: usize, i: usize| {
            if p != 0 && crate::faults::readable(p + i * 8, 8) {
                ((p + i * 8) as *const usize).read_unaligned()
            } else {
                0
            }
        };
        crate::journal(
            "d3d12_xs",
            "device[70]-rdesc",
            [
                q(resource_desc, 0),
                q(resource_desc, 2),
                q(resource_desc, 3),
                q(resource_desc, 5),
            ],
        );
        crate::journal(
            "d3d12_xs",
            "device[70]-srv",
            [q(view, 0), q(view, 1), q(view, 2), q(view, 3)],
        );
        crate::journal(
            "d3d12_xs",
            "device[70]-srv2",
            [q(view, 4), address, dest, 0],
        );
    }
    // Only buffer views map onto a linear buffer over the memory. Texture
    // views through this slot address console-tiled memory; a desktop view
    // over it would read garbage and a malformed one removes the device.
    let dimension = (view as *const u8).add(4).cast::<u32>().read_unaligned();
    if dimension != 1 {
        static TEXTURES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if TEXTURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 8 {
            crate::journal(
                "d3d12_xs",
                "va-view-texture",
                [
                    dimension as usize,
                    (view as *const u32).read_unaligned() as usize,
                    address,
                    dest,
                ],
            );
            // The texture the view describes: width, height, depth/array,
            // mips and the console layout word, for the tiling work to come.
            if resource_desc != 0 && crate::faults::readable(resource_desc, DESC_BYTES) {
                let r = resource_desc as *const u8;
                crate::journal(
                    "d3d12_xs",
                    "va-view-texture-desc",
                    [
                        (r.add(16) as *const u64).read_unaligned() as usize,
                        (r.add(24) as *const u32).read_unaligned() as usize,
                        (r.add(28) as *const u32).read_unaligned() as usize,
                        (r.add(44) as *const u32).read_unaligned() as usize,
                    ],
                );
            }
        }
        return S_OK;
    }
    let dest = if dest < 0x10000 {
        descriptor_address(device, table, dest)
    } else {
        dest
    };
    let Some((buffer, offset)) = (if address >= 0x10000 {
        buffer_over(device, table, query, address)
    } else {
        None
    }) else {
        return S_OK;
    };
    // Desktop view: the 0x28-byte description, first element moved by the
    // address' offset into the buffer.
    let mut desc = [0u8; 0x28];
    std::ptr::copy_nonoverlapping(view as *const u8, desc.as_mut_ptr(), 0x28);
    let p = desc.as_mut_ptr();
    let format = (p as *const u32).read_unaligned();
    let flags = (p.add(0x20) as *const u32).read_unaligned();
    let mut stride = (p.add(0x1C) as *const u32).read_unaligned() as usize;
    let count = (p.add(0x18) as *const u32).read_unaligned() as usize;
    let raw = flags & 1 != 0 || format == 0x27;
    if raw {
        stride = 4;
        (p as *mut u32).write_unaligned(0x27);
        (p.add(0x20) as *mut u32).write_unaligned(1);
    } else if format == 0 && stride == 0 {
        // A structured view without its stride: the resource description's
        // width is count x stride.
        let width = if resource_desc != 0 && crate::faults::readable(resource_desc + 16, 8) {
            ((resource_desc + 16) as *const u64).read_unaligned() as usize
        } else {
            0
        };
        stride = if count != 0 && width % count == 0 {
            width / count
        } else {
            4
        };
        (p.add(0x1C) as *mut u32).write_unaligned(stride as u32);
    } else if stride == 0 {
        stride = 4;
    }
    if offset % stride != 0 {
        crate::journal(
            "d3d12_xs",
            "va-view-misaligned",
            [address, offset, stride, 0],
        );
        return S_OK;
    }
    let first = (p.add(0x10) as *const u64).read_unaligned() + (offset / stride) as u64;
    let size = ADDRESS_BUFFERS
        .lock()
        .ok()
        .and_then(|l| l.iter().find(|&&(_, _, b)| b == buffer).map(|&(_, s, _)| s))
        .unwrap_or(0);
    if (first as usize + count).saturating_mul(stride) > size {
        crate::journal(
            "d3d12_xs",
            "va-view-out-of-range",
            [address, first as usize, count, stride],
        );
        return S_OK;
    }
    (p.add(0x10) as *mut u64).write_unaligned(first);
    // ID3D12Device::CreateShaderResourceView
    type Srv = unsafe extern "system" fn(usize, usize, *const u8, usize);
    let srv: Srv = std::mem::transmute(method(table, 18));
    srv(device, buffer, p, dest);
    static MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 16 {
        crate::journal(
            "d3d12_xs",
            "va-view",
            [buffer, first as usize, stride, dest],
        );
    }
    S_OK
}

/// Console slot 62: `CreateComputePipelineState(desc, 0, 0, riid, ppv)`.
///
/// Read off `XboxBvhBuilder.dll+0xC470`: the description is the desktop
/// `D3D12_COMPUTE_PIPELINE_STATE_DESC` and the interface is
/// `ID3D12PipelineState`. A failure is thrown as a C++ exception nobody
/// catches, and the old answer (S_OK, no object) made the caller's
/// `SetName` fault on NULL 106 times per run. Console compute shaders are
/// GPU ISA, not DXIL; translating them is the shader phase. Until then:
/// DXBC/DXIL bytecode goes to the runtime, anything else gets one shared,
/// journalled stand-in object whose methods answer 0.
const SLOT_COMPUTE_PIPELINE: usize = 62;

const IID_PIPELINE_STATE: [u8; 16] = [
    0xf3, 0x30, 0x5a, 0x76, 0x24, 0xf6, 0x6f, 0x4c, 0xa8, 0x28, 0xac, 0xe9, 0x48, 0x62, 0x24, 0x45,
];

unsafe fn compute_pipeline(device: usize, table: usize, args: [usize; 7], seen: u32) -> i32 {
    let (desc, out) = (args[0], args[4]);
    if desc == 0
        || out == 0
        || !crate::faults::readable(desc, 0x38)
        || !crate::faults::readable(out, 8)
    {
        return E_FAIL;
    }
    let code = (desc as *const u8).add(8).cast::<usize>().read_unaligned();
    let length = (desc as *const u8).add(16).cast::<usize>().read_unaligned();
    let dxbc = code != 0
        && length >= 4
        && crate::faults::readable(code, 4)
        && (code as *const u32).read_unaligned() == 0x4342_5844;
    if dxbc {
        crate::shadercache::observe(6, code, length);
    }
    if dxbc && std::env::var_os("XBS_REAL_COMPUTE_PSO").is_some() {
        // ID3D12Device::CreateComputePipelineState(desc, riid, ppv)
        type F = unsafe extern "system" fn(usize, usize, *const u8, usize) -> i32;
        let f: F = std::mem::transmute(method(table, 11));
        let hr = f(device, desc, IID_PIPELINE_STATE.as_ptr(), out);
        if seen < 8 {
            crate::journal(
                "d3d12_xs",
                "compute-pso",
                [code, length, hr as usize, *(out as *const usize)],
            );
        }
        if hr >= 0 {
            return hr;
        }
    }
    static STANDIN: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let object = *STANDIN.get_or_init(|| crate::faults::proxy_object());
    if object == 0 {
        return E_FAIL;
    }
    *(out as *mut usize) = object;
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 8 {
        crate::journal(
            "d3d12_xs",
            "pso-standin",
            [code, length, object, dxbc as usize],
        );
    }
    S_OK
}

/// Console slot 86: `(desc, riid = ID3D12PipelineState, ppv)`, the title's
/// graphics pipeline creation. Its shaders are console GPU ISA, which only
/// the shader phase can translate; until then the call answers with the same
/// journalled stand-in as slot 62 instead of S_OK with no object (which made
/// every later use of the pipeline fault on NULL).
const SLOT_PIPELINE_STATE: usize = 86;

#[allow(dead_code)]
unsafe fn pipeline_state(args: [usize; 7], seen: u32) -> i32 {
    let (desc, riid, out) = (args[0], args[1], args[2]);
    if out == 0
        || !crate::faults::readable(out, 8)
        || riid == 0
        || !crate::faults::readable(riid, 16)
    {
        return E_FAIL;
    }
    if guid_bytes(riid as *const u8) != IID_PIPELINE_STATE {
        return E_NOINTERFACE;
    }
    if seen < 4 && desc != 0 && crate::faults::readable(desc, 32) {
        let q = |i: usize| (desc as *const usize).add(i).read_unaligned();
        crate::journal("d3d12_xs", "device[86]-desc", [q(0), q(1), q(2), q(3)]);
    }
    static STANDIN: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let object = *STANDIN.get_or_init(|| crate::faults::proxy_object());
    if object == 0 {
        return E_FAIL;
    }
    *(out as *mut usize) = object;
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 8 {
        crate::journal("d3d12_xs", "pso-standin", [desc, 86, object, 0]);
    }
    S_OK
}

/// Console slot 133: a resource placed at a GPU virtual address.
///
/// Read off `game+0x1E8684C`: `m133(this, address, const D3D12_RESOURCE_DESC*,
/// state, const D3D12_CLEAR_VALUE*, riid, void** out)`, called right after the
/// title maps physical pages at `address`. The desktop form is a placed
/// resource in a heap opened over that memory; when the runtime refuses the
/// placement (textures need a layout cross-adapter heaps cannot hold), a
/// committed resource of the same description stands in, so the title always
/// gets a live object.
const SLOT_PLACED_AT_ADDRESS: usize = 133;

unsafe fn placed_at_address(
    device: usize,
    table: usize,
    query: usize,
    args: [usize; 7],
    seen: u32,
) -> i32 {
    let (address, desc_at, clear, out) = (args[0], args[1], args[3], args[5]);
    if out == 0 || desc_at == 0 || !crate::faults::readable(desc_at, DESC_BYTES) {
        return E_FAIL;
    }
    let mut desc = [0u8; DESC_BYTES];
    std::ptr::copy_nonoverlapping(desc_at as *const u8, desc.as_mut_ptr(), DESC_BYTES);
    sanitize_resource_desc(desc.as_mut_ptr());
    let d = desc.as_mut_ptr();
    let is_buffer = (d as *const u32).read_unaligned() == 1;
    let flags = (d.add(48) as *const u32).read_unaligned();
    let clear = if flags & 0x3 != 0 { clear } else { 0 };
    let mut object = 0usize;
    let mut hr = E_FAIL;
    let mut how = 0usize;
    if is_buffer {
        if let Some((heap, base)) = heap_over(device, table, query, address) {
            let mut placed = desc;
            (placed.as_mut_ptr().add(48) as *mut u32).write_unaligned(flags | 0x10);
            type Place = unsafe extern "system" fn(
                usize,
                usize,
                u64,
                *const u8,
                u32,
                usize,
                *const u8,
                *mut usize,
            ) -> i32;
            let place: Place = std::mem::transmute(method(table, 29));
            hr = place(
                device,
                heap,
                (address - base) as u64,
                placed.as_ptr(),
                0,
                clear,
                IID_RESOURCE.as_ptr(),
                &mut object,
            );
            how = 1;
        }
    }
    if hr < 0 || object == 0 {
        // D3D12_HEAP_PROPERTIES { DEFAULT, 0, 0, 0, 0 }
        let props: [u32; 5] = [1, 0, 0, 0, 0];
        type Commit = unsafe extern "system" fn(
            usize,
            *const u32,
            u32,
            *const u8,
            u32,
            usize,
            *const u8,
            *mut usize,
        ) -> i32;
        let commit: Commit = std::mem::transmute(method(table, 27));
        object = 0;
        hr = commit(
            device,
            props.as_ptr(),
            0,
            d,
            0,
            clear,
            IID_RESOURCE.as_ptr(),
            &mut object,
        );
        how = 2;
    }
    static MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if seen < 8 || (hr < 0 && MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 16) {
        crate::journal(
            "d3d12_xs",
            "placed-at-address",
            [address, how, hr as usize, object],
        );
    }
    if hr >= 0 && object != 0 {
        *(out as *mut usize) = object;
    }
    hr
}

/// The heap opened over the allocation holding `address`, and its base.
unsafe fn heap_over(
    device: usize,
    table: usize,
    query: usize,
    address: usize,
) -> Option<(usize, usize)> {
    buffer_over(device, table, query, address)?;
    let list = ADDRESS_HEAPS.lock().ok()?;
    list.iter()
        .find(|&&(b, s, _)| address >= b && address < b + s)
        .map(|&(b, _, h)| (h, b))
}

/// Heaps opened over process memory: (base, size, heap).
static ADDRESS_HEAPS: std::sync::Mutex<Vec<(usize, usize, usize)>> =
    std::sync::Mutex::new(Vec::new());

/// Runtime descriptor-heap vtables and the copies handed to the title.
static HEAP_TABLES: std::sync::Mutex<Vec<(usize, usize)>> = std::sync::Mutex::new(Vec::new());

fn original_heap_method(this: usize, slot: usize) -> usize {
    let table = unsafe { *(this as *const usize) };
    HEAP_TABLES
        .lock()
        .ok()
        .and_then(|l| l.iter().find(|&&(_, w)| w == table).map(|&(o, _)| o))
        .map(|o| method(o, slot))
        .unwrap_or(0)
}

/// Console `GetCPUDescriptorHandleForHeapStart(this)`: the 8-byte handle comes
/// back in `rax`. The desktop runtime takes a hidden out pointer instead.
unsafe extern "system" fn heap_cpu_start(this: usize) -> usize {
    let f = original_heap_method(this, 9);
    if f == 0 {
        return 0;
    }
    let mut handle = 0usize;
    std::mem::transmute::<usize, unsafe extern "system" fn(usize, *mut usize) -> *mut usize>(f)(
        this,
        &mut handle,
    );
    handle
}

/// Console `GetGPUDescriptorHandleForHeapStart(this)`, same convention.
unsafe extern "system" fn heap_gpu_start(this: usize) -> usize {
    let f = original_heap_method(this, 10);
    if f == 0 {
        return 0;
    }
    let mut handle = 0usize;
    std::mem::transmute::<usize, unsafe extern "system" fn(usize, *mut usize) -> *mut usize>(f)(
        this,
        &mut handle,
    );
    handle
}

/// Give a descriptor heap a vtable whose handle getters follow the console
/// return convention; everything else is the runtime's own.
unsafe fn wrap_descriptor_heap(heap: usize) {
    if heap < 0x10000 || !crate::faults::readable(heap, 8) {
        return;
    }
    let table = *(heap as *const usize);
    let Ok(mut known) = HEAP_TABLES.lock() else {
        return;
    };
    if known.iter().any(|&(_, w)| w == table) {
        return;
    }
    let wrapped = match known.iter().find(|&&(o, _)| o == table) {
        Some(&(_, w)) => w,
        None => {
            const SLOTS: usize = 16;
            if !crate::faults::readable(table, 11 * 8) {
                return;
            }
            let mut copy: Box<[usize; SLOTS]> = Box::new([0; SLOTS]);
            for (i, slot) in copy.iter_mut().enumerate().take(11) {
                *slot = *((table + i * 8) as *const usize);
            }
            copy[9] = heap_cpu_start as usize;
            copy[10] = heap_gpu_start as usize;
            let w = Box::leak(copy).as_ptr() as usize;
            known.push((table, w));
            crate::journal("d3d12_xs", "heap-wrapped", [heap, table, w, 0]);
            w
        }
    };
    *(heap as *mut usize) = wrapped;
}

/// Slots a console command list may be called through. The Scarlett list
/// interface carries console-only methods far past the end of the desktop
/// `ID3D12GraphicsCommandList` table (the title calls 131 and 132 right after
/// creating one), and a call through a desktop vtable at that depth lands in
/// whatever follows the table in the runtime image.
const LIST_SLOTS: usize = 512;

/// A console-only command-list method: recorded and answered with success.
unsafe extern "system" fn list_console_method(this: usize, a: usize, b: usize, c: usize) -> usize {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 16 {
        crate::journal("d3d12_xs", "list-console-method", [this, a, b, c]);
    }
    0
}

/// Give a desktop command list a vtable whose desktop part is the runtime's
/// own and whose console-only tail answers success, once per runtime vtable.
unsafe fn wrap_command_list(list: usize) {
    if list < 0x10000 || !crate::faults::readable(list, 8) {
        return;
    }
    let table = *(list as *const usize);
    static TABLES: std::sync::Mutex<Vec<(usize, usize)>> = std::sync::Mutex::new(Vec::new());
    let Ok(mut known) = TABLES.lock() else { return };
    if known.iter().any(|&(_, w)| w == table) {
        return;
    }
    let wrapped = if let Some(&(_, w)) = known.iter().find(|&&(t, _)| t == table) {
        w
    } else {
        if !crate::faults::readable(table, 8) {
            return;
        }
        // The desktop table ends at the first word that is not code.
        let mut real = 0usize;
        // No desktop list revision reaches 100 methods; whatever follows the
        // table in the runtime image may be another table of code pointers.
        while real < 100
            && crate::faults::readable(table + real * 8, 8)
            && crate::faults::executable(*((table + real * 8) as *const usize))
        {
            real += 1;
        }
        let mut copy: Box<[usize; LIST_SLOTS]> =
            Box::new([list_console_method as usize; LIST_SLOTS]);
        for i in 0..real {
            copy[i] = *((table + i * 8) as *const usize);
        }
        let leaked: &'static mut [usize; LIST_SLOTS] = Box::leak(copy);
        let w = leaked.as_ptr() as usize;
        known.push((table, w));
        crate::journal("d3d12_xs", "list-wrapped", [list, table, real, w]);
        w
    };
    *(list as *mut usize) = wrapped;
}

/// Size of desktop `D3D12_RESOURCE_DESC`.
const DESC_BYTES: usize = 56;

/// Bring one console `D3D12_RESOURCE_DESC` into the range the desktop runtime
/// accepts. Layout: `Dimension@0 u32, Alignment@8 u64, Width@16 u64,
/// Height@24 u32, DepthOrArraySize@28 u16, MipLevels@30 u16, Format@32 u32,
/// SampleDesc@36 {u32,u32}, Layout@44 u32, Flags@48 u32`.
pub(crate) unsafe fn sanitize_resource_desc(d: *mut u8) {
    let dim = d as *mut u32;
    let align = d.add(8) as *mut u64;
    let width = d.add(16) as *mut u64;
    let height = d.add(24) as *mut u32;
    let depth = d.add(28) as *mut u16;
    let samples = d.add(36) as *mut u32;
    let quality = d.add(40) as *mut u32;
    let layout = d.add(44) as *mut u32;
    let flags = d.add(48) as *mut u32;
    if dim.read_unaligned() > 4 {
        dim.write_unaligned(1);
    }
    if !matches!(align.read_unaligned(), 0 | 0x1000 | 0x1_0000 | 0x40_0000) {
        align.write_unaligned(0);
    }
    if dim.read_unaligned() == 1 {
        // Buffers: row-major, one row, no format, no samples.
        layout.write_unaligned(1);
        height.write_unaligned(1);
        depth.write_unaligned(1);
        (d.add(30) as *mut u16).write_unaligned(1);
        (d.add(32) as *mut u32).write_unaligned(0);
        if align.read_unaligned() == 0x1000 {
            align.write_unaligned(0);
        }
    } else if layout.read_unaligned() > 3 || layout.read_unaligned() == 1 {
        // A console swizzle mode has no desktop counterpart; the runtime picks.
        layout.write_unaligned(0);
    }
    if width.read_unaligned() == 0 {
        width.write_unaligned(1);
    }
    if height.read_unaligned() == 0 {
        height.write_unaligned(1);
    }
    if depth.read_unaligned() == 0 {
        depth.write_unaligned(1);
    }
    if samples.read_unaligned() == 0 {
        samples.write_unaligned(1);
        quality.write_unaligned(0);
    }
    // Desktop flags end at 0x80; the rest are console-only.
    flags.write_unaligned(flags.read_unaligned() & 0x7F);
}

unsafe fn install_proxy(object: *mut u8, device: *mut u8, riid: *const u8) {
    CONSOLE_IID.with(|iid| *iid.borrow_mut() = guid_bytes(riid));
    let table = *(device as *const *const usize);
    if table.is_null() {
        return;
    }
    let mut copy: Box<[usize; VTABLE_SLOTS]> = Box::new([0; VTABLE_SLOTS]);
    for (console, slot) in copy.iter_mut().enumerate() {
        *slot = match desktop_slot(console) {
            Some(desktop) if desktop < VTABLE_SLOTS => *table.add(desktop),
            _ => 0,
        };
    }
    let query = *(table as *const usize);
    let heap_properties = method(table as usize, DESKTOP_GET_CUSTOM_HEAP_PROPERTIES);
    for (console, slot) in copy.iter_mut().enumerate() {
        *slot = crate::vtable_thunks::thunk(console);
    }
    copy[0] = query_interface_thunk as usize;
    copy[SLOT_GET_RESOURCE_ALLOCATION_INFO] = get_resource_allocation_info_thunk as usize;
    copy[SLOT_GET_CUSTOM_HEAP_PROPERTIES] = get_custom_heap_properties_thunk as usize;
    let leaked: &'static mut [usize; VTABLE_SLOTS] = Box::leak(copy);
    *(object as *mut *const usize) = leaked.as_ptr();
    if let Ok(mut list) = PROXIES.lock() {
        list.push(Proxy {
            object: object as usize,
            device: device as usize,
            table: table as usize,
            query,
            heap_properties,
        });
    }
    crate::journal(
        "d3d12_xs",
        "device-proxy",
        [
            object as usize,
            device as usize,
            table as usize,
            leaked.as_ptr() as usize,
        ],
    );
}

/// The console's create block, journalled word by word before it is dropped.
unsafe fn record_params(params: *const u8) {
    if params.is_null() {
        return;
    }
    for word in 0..4 {
        let base = params.add(word * 16);
        let mut cells = [0usize; 4];
        for (i, cell) in cells.iter_mut().enumerate() {
            *cell = base.add(i * 4).cast::<u32>().read_unaligned() as usize;
        }
        crate::journal("d3d12_xs", &format!("xbox-create-params[{word}]"), cells);
    }
}

/// Ask the object behind `device` for `riid` through its own vtable.
unsafe fn query_interface(device: *mut u8, riid: *const u8) -> *mut u8 {
    if device.is_null() {
        return std::ptr::null_mut();
    }
    let table = *(device as *const *const usize);
    if table.is_null() {
        return std::ptr::null_mut();
    }
    let slot = table.read();
    if slot == 0 {
        return std::ptr::null_mut();
    }
    type Query = unsafe extern "system" fn(*mut u8, *const u8, *mut *mut u8) -> i32;
    let query: Query = std::mem::transmute(slot);
    let mut out: *mut u8 = std::ptr::null_mut();
    if query(device, riid, &mut out) >= 0 {
        out
    } else {
        std::ptr::null_mut()
    }
}

pub unsafe fn create_device(
    adapter: *mut u8,
    params: *const u8,
    riid: *const u8,
    out: *mut *mut u8,
) -> i32 {
    record_params(params);
    crate::journal("d3d12_xs", "xbox-create-riid", guid_words(riid));
    if out.is_null() {
        return E_FAIL;
    }
    *out = std::ptr::null_mut();
    let proc = create_device_proc();
    if proc == 0 {
        crate::journal("d3d12_xs", "d3d12-create-device-missing", [0, 0, 0, 0]);
        return E_FAIL;
    }
    type Create = unsafe extern "system" fn(*mut u8, u32, *const u8, *mut *mut u8) -> i32;
    let create: Create = std::mem::transmute(proc);

    let want_base = riid.is_null() || is_device_iid(riid);
    let software = std::env::var_os("XBS_WARP")
        .is_some()
        .then(warp_adapter)
        .unwrap_or(0);
    let adapter = if software != 0 {
        software as *mut u8
    } else {
        adapter
    };
    crate::journal(
        "d3d12_xs",
        "device-adapter",
        [adapter as usize, software, 0, 0],
    );
    let mut last = E_FAIL;
    for level in LEVELS {
        let mut device: *mut u8 = std::ptr::null_mut();
        let rc = create(adapter, level, IID_DEVICE.as_ptr(), &mut device);
        crate::journal(
            "d3d12_xs",
            "d3d12-create-device",
            [level as usize, rc as usize, device as usize, 0],
        );
        if rc < 0 || device.is_null() {
            last = if rc < 0 { rc } else { E_FAIL };
            continue;
        }
        let asked = if want_base {
            device
        } else {
            query_interface(device, riid)
        };
        crate::journal(
            "d3d12_xs",
            "d3d12-device-qi",
            [riid as usize, asked as usize, device as usize, 0],
        );
        // The console interface ID always names the same object, so the proxy
        // is installed on the device even when the title asked for a revision
        // the runtime answered with a separate pointer.
        install_proxy(
            asked.is_null().then_some(device).unwrap_or(asked),
            device,
            riid,
        );
        *out = if asked.is_null() { device } else { asked };
        return S_OK;
    }
    last
}
