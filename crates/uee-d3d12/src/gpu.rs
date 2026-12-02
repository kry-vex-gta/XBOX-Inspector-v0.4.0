//! Direct3D 12 / DXGI via raw COM vtables. Every HRESULT is checked and reported.
//!
//! Vtable indices follow d3d12.h / dxgi1_4.h declaration order (IUnknown 0..2,
//! ID3D12Object 3..6, ID3D12DeviceChild 7, then interface methods). Methods that
//! return structs use the MSVC hidden-return-pointer convention.
#![allow(non_snake_case, non_upper_case_globals, clippy::too_many_arguments)]

use crate::frame::FrameContext;
use crate::memory::{MemoryPool, PageClass};
use crate::queue::CommandQueue;
use crate::{depth3d, Scene, CLEAR, SHADERS_HLSL};
use std::ffi::{c_void, CString};
use std::time::Instant;
use uee_core::{Result, UeeError};

#[path = "texture.rs"]
mod texture;
#[path = "window.rs"]
mod window;
use texture::DepthMaterial;
pub use window::{KeyEvent, WindowFrame, WindowRun};

type HRESULT = i32;
pub(crate) type P = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GUID(u32, u16, u16, [u8; 8]);

const IID_ID3D12Device: GUID = GUID(
    0x189819f1,
    0x1db6,
    0x4b57,
    [0xbe, 0x54, 0x18, 0x21, 0x33, 0x9b, 0x85, 0xf7],
);
const IID_ID3D12CommandQueue: GUID = GUID(
    0x0ec870a6,
    0x5d7e,
    0x4c22,
    [0x8c, 0xfc, 0x5b, 0xaa, 0xe0, 0x76, 0x16, 0xed],
);
pub(crate) const IID_ID3D12CommandAllocator: GUID = GUID(
    0x6102dee4,
    0xaf59,
    0x4b09,
    [0xb9, 0x99, 0xb4, 0x4d, 0x73, 0xf0, 0x9b, 0x24],
);
pub(crate) const IID_ID3D12GraphicsCommandList: GUID = GUID(
    0x5b160d0f,
    0xac1b,
    0x4185,
    [0x8b, 0xa8, 0xb3, 0xae, 0x42, 0xa5, 0xa4, 0x55],
);
const IID_ID3D12Fence: GUID = GUID(
    0x0a753dcf,
    0xc4d8,
    0x4b91,
    [0xad, 0xf6, 0xbe, 0x5a, 0x60, 0xd9, 0x5a, 0x76],
);
const IID_ID3D12Resource: GUID = GUID(
    0x696442be,
    0xa72e,
    0x4059,
    [0xbc, 0x79, 0x5b, 0x5c, 0x98, 0x04, 0x0f, 0xad],
);
const IID_ID3D12DescriptorHeap: GUID = GUID(
    0x8efb471d,
    0x616c,
    0x4f49,
    [0x90, 0xf7, 0x12, 0x7b, 0xb7, 0x63, 0xfa, 0x51],
);
const IID_ID3D12RootSignature: GUID = GUID(
    0xc54a6b66,
    0x72df,
    0x4ee8,
    [0x8b, 0xe5, 0xa9, 0x46, 0xa1, 0x42, 0x92, 0x14],
);
const IID_ID3D12PipelineState: GUID = GUID(
    0x765a30f3,
    0xf624,
    0x4c6f,
    [0xa8, 0x28, 0xac, 0xe9, 0x48, 0x62, 0x24, 0x45],
);
const IID_ID3D12QueryHeap: GUID = GUID(
    0x0d9658ae,
    0xed45,
    0x469e,
    [0xa6, 0x1d, 0x97, 0x0e, 0xc5, 0x83, 0xca, 0xb4],
);
const IID_ID3D12Debug: GUID = GUID(
    0x344488b7,
    0x6846,
    0x474b,
    [0xb9, 0x89, 0xf0, 0x27, 0x44, 0x82, 0x45, 0xe0],
);
const IID_ID3D11Device: GUID = GUID(
    0xdb6f6ddb,
    0xac77,
    0x4e88,
    [0x82, 0x53, 0x81, 0x9d, 0xf9, 0xbb, 0xf1, 0x40],
);
const IID_IDXGIFactory1: GUID = GUID(
    0x770aae78,
    0xf26f,
    0x4dba,
    [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
);
const IID_IDXGIAdapter3: GUID = GUID(
    0x645967a4,
    0x1392,
    0x4310,
    [0xa7, 0x98, 0x80, 0x53, 0xce, 0x3e, 0x93, 0xfd],
);

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryA(n: *const i8) -> P;
    fn GetProcAddress(h: P, n: *const i8) -> P;
    fn CreateEventW(a: P, manual: i32, init: i32, name: *const u16) -> P;
}

#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(hkey: P, sub: *const u16, options: u32, sam: u32, out: *mut P) -> i32;
    fn RegEnumKeyExW(
        hkey: P,
        index: u32,
        name: *mut u16,
        name_len: *mut u32,
        reserved: *mut u32,
        class: *mut u16,
        class_len: *mut u32,
        last_write: *mut c_void,
    ) -> i32;
    fn RegQueryValueExW(
        hkey: P,
        name: *const u16,
        reserved: *mut u32,
        ty: *mut u32,
        data: *mut u8,
        size: *mut u32,
    ) -> i32;
    fn RegCloseKey(hkey: P) -> i32;
}

pub(crate) fn hr(what: &str, h: HRESULT) -> Result<()> {
    if h < 0 {
        Err(UeeError::ResourceUnavailable(format!(
            "{what} failed: HRESULT 0x{:08X}",
            h as u32
        )))
    } else {
        Ok(())
    }
}

/// Owned COM pointer; Release on drop.
pub(crate) struct Com(pub(crate) P);
impl Com {
    pub(crate) unsafe fn f<T: Copy>(&self, idx: usize) -> T {
        let vt = *(self.0 as *const *const P);
        std::mem::transmute_copy::<P, T>(&*vt.add(idx))
    }
    pub(crate) fn raw(&self) -> P {
        self.0
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let rel: unsafe extern "system" fn(P) -> u32 = self.f(2);
                rel(self.0);
            }
        }
    }
}

fn sym(dll: &str, name: &str) -> Result<P> {
    let d = CString::new(dll).unwrap();
    let n = CString::new(name).unwrap();
    let h = unsafe { LoadLibraryA(d.as_ptr()) };
    if h.is_null() {
        return Err(UeeError::MissingCapability(format!("{dll} not available")));
    }
    let p = unsafe { GetProcAddress(h, n.as_ptr()) };
    if p.is_null() {
        return Err(UeeError::MissingCapability(format!(
            "{dll}!{name} not exported"
        )));
    }
    Ok(p)
}

// ---------------- D3D12 structures (repr(C) mirrors of d3d12.h) ----------------

#[repr(C)]
struct QueueDesc {
    ty: i32,
    priority: i32,
    flags: u32,
    node: u32,
}
#[repr(C)]
struct HeapProps {
    ty: u32,
    cpu_page: u32,
    pool: u32,
    create_node: u32,
    visible_node: u32,
}
#[repr(C)]
struct SampleDesc {
    count: u32,
    quality: u32,
}
#[repr(C)]
struct ResourceDesc {
    dim: u32,
    align: u64,
    width: u64,
    height: u32,
    depth: u16,
    mips: u16,
    format: u32,
    sample: SampleDesc,
    layout: u32,
    flags: u32,
}
#[repr(C)]
struct ClearValue {
    format: u32,
    color: [f32; 4],
}
#[repr(C)]
struct DescHeapDesc {
    ty: u32,
    num: u32,
    flags: u32,
    node: u32,
}
#[repr(C)]
struct RootSigDesc {
    nparams: u32,
    params: P,
    nsamplers: u32,
    samplers: P,
    flags: u32,
}
/// Mirrors `D3D12_ROOT_PARAMETER` (x64: 32 bytes, union 16 bytes @ offset 8). The union is
/// laid out as `D3D12_ROOT_CONSTANTS { shader_register, register_space, num32 }`.
#[repr(C, align(8))]
struct RootParam {
    ty: u32,
    _pad0: u32,
    shader_register: u32,
    register_space: u32,
    num32: u32,
    _pad1: u32,
    visibility: u32,
    _pad2: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Bytecode {
    ptr: *const c_void,
    len: usize,
}
#[repr(C)]
struct SoDesc {
    decl: P,
    n: u32,
    strides: P,
    nstrides: u32,
    rasterized: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct RtBlend {
    enable: i32,
    logic_enable: i32,
    src: u32,
    dst: u32,
    op: u32,
    src_a: u32,
    dst_a: u32,
    op_a: u32,
    logic_op: u32,
    mask: u8,
}
#[repr(C)]
struct BlendDesc {
    a2c: i32,
    independent: i32,
    rt: [RtBlend; 8],
}
#[repr(C)]
struct RasterDesc {
    fill: u32,
    cull: u32,
    ccw: i32,
    bias: i32,
    bias_clamp: f32,
    slope_bias: f32,
    depth_clip: i32,
    msaa: i32,
    aa_lines: i32,
    forced_samples: u32,
    conservative: u32,
}
#[repr(C)]
struct StencilOp {
    fail: u32,
    depth_fail: u32,
    pass: u32,
    func: u32,
}
#[repr(C)]
struct DepthDesc {
    enable: i32,
    write_mask: u32,
    func: u32,
    stencil: i32,
    read_mask: u8,
    write_mask_s: u8,
    front: StencilOp,
    back: StencilOp,
}
#[repr(C)]
struct InputLayout {
    elems: P,
    n: u32,
}
#[repr(C)]
struct PsoDesc {
    root: P,
    vs: Bytecode,
    ps: Bytecode,
    ds: Bytecode,
    hs: Bytecode,
    gs: Bytecode,
    so: SoDesc,
    blend: BlendDesc,
    sample_mask: u32,
    raster: RasterDesc,
    depth: DepthDesc,
    input: InputLayout,
    strip_cut: u32,
    topology_type: u32,
    num_rt: u32,
    rtv_formats: [u32; 8],
    dsv_format: u32,
    sample: SampleDesc,
    node: u32,
    cached: Bytecode,
    flags: u32,
}
#[repr(C)]
struct TransitionBarrier {
    ty: u32,
    flags: u32,
    res: P,
    sub: u32,
    before: u32,
    after: u32,
}
#[repr(C)]
struct Footprint {
    format: u32,
    width: u32,
    height: u32,
    depth: u32,
    row_pitch: u32,
}
#[repr(C)]
struct PlacedFootprint {
    offset: u64,
    fp: Footprint,
}
#[repr(C)]
struct CopyLoc {
    res: P,
    ty: u32,
    placed: PlacedFootprint,
}
#[repr(C)]
struct Viewport {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    min_d: f32,
    max_d: f32,
}
#[repr(C)]
struct Rect {
    l: i32,
    t: i32,
    r: i32,
    b: i32,
}
#[repr(C)]
struct QueryHeapDesc {
    ty: u32,
    count: u32,
    node: u32,
}
#[repr(C)]
struct Range {
    begin: usize,
    end: usize,
}
#[repr(C)]
struct AdapterDesc1 {
    desc: [u16; 128],
    vendor: u32,
    device: u32,
    subsys: u32,
    rev: u32,
    dedicated_vram: usize,
    dedicated_sys: usize,
    shared_sys: usize,
    luid_lo: u32,
    luid_hi: i32,
    flags: u32,
}
#[repr(C)]
#[derive(Default, Clone, Copy, Debug)]
pub struct VideoMemoryInfo {
    pub budget: u64,
    pub current_usage: u64,
    pub available_for_reservation: u64,
    pub current_reservation: u64,
}

const FORMAT_RGBA8_UNORM: u32 = 28;
/// DXGI_FORMAT_D32_FLOAT — the depth-stencil format of the 3D scene.
const FORMAT_D32_FLOAT: u32 = 40;
const STATE_RENDER_TARGET: u32 = 0x4;
const STATE_DEPTH_WRITE: u32 = 0x10;
const STATE_COPY_SOURCE: u32 = 0x800;
const STATE_COPY_DEST: u32 = 0x400;
const ALL_SUBRESOURCES: u32 = 0xffff_ffff;
const HEAP_TYPE_DSV: u32 = 3;
const CLEAR_FLAG_DEPTH: u32 = 1;
const DEPTH_WRITE_ALL: u32 = 1;
/// D3D12_COMPARISON_FUNC values.
const CMP_LESS_EQUAL: u32 = 4;
const CMP_ALWAYS: u32 = 8;
/// D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS.
const ROOT_PARAM_32BIT_CONSTANTS: u32 = 1;
/// D3D12_SHADER_VISIBILITY_ALL (0; note DOMAIN is 3 — a wrong value makes the PSO
/// creation fail with E_INVALIDARG because the vertex shader reads b0).
const SHADER_VISIBILITY_ALL: u32 = 0;
/// Root constants consumed by `vs_depth`: the 8 cube vertices in clip space.
const DEPTH_ROOT_CONSTANTS: u32 = 32;

/// Depth behaviour of the 3D pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DepthMode {
    /// Real pipeline: `DepthEnable = TRUE`, `DepthWriteMask = ALL`, `DepthFunc = LESS_EQUAL`.
    #[default]
    Test,
    /// Negative control: `DepthFunc = ALWAYS` (every fragment passes and writes depth, so
    /// the last-drawn triangle wins). Ignored for 2D scenes — using it there is an error.
    Always,
}

/// Adapter identity and memory as reported by DXGI (observed, not inferred).
#[derive(Debug, Clone)]
pub struct AdapterInfo {
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    /// Driver version from `IDXGIAdapter::CheckInterfaceSupport`, formatted as
    /// `major.minor.sub.build` (e.g. `32.0.16.1088`) or `unavailable: <reason>`.
    pub driver_version: String,
    pub dedicated_vram: u64,
    pub local: VideoMemoryInfo,
    pub non_local: VideoMemoryInfo,
}

/// Single owner of the D3D12 device and every object created from it.
pub struct Gpu {
    pub adapter: AdapterInfo,
    pub debug_layer: String,
    factory: Com,
    adapter3: Com,
    device: Com,
    /// The one command queue of the process.
    pub(crate) queue: CommandQueue,
    /// The one GPU memory pool of the process (8 GiB target profile).
    pub memory: MemoryPool,
    ts_freq: u64,
    root: Com,
    /// Root signature for `vs_depth`: one 32-bit-constants parameter (32 DWORDs, b0).
    root_depth: Com,
    pso_tri: Com,
    pso_quad: Com,
    pso_full: Com,
    /// Depth-tested cube PSO (D32_FLOAT DSV, LESS_EQUAL) and its ALWAYS negative control.
    pso_depth: Com,
    pso_depth_always: Com,
    pub pso_compile_ms: f64,
}

impl Drop for Gpu {
    fn drop(&mut self) {
        let _ = self.wait_idle();
    }
}

/// `GetDeviceRemovedReason` through the raw vtable (slot 37 of ID3D12Device).
pub(crate) fn device_removed_reason(device: P) -> i32 {
    unsafe {
        let vtable = *(device as *const *const usize);
        let f: unsafe extern "system" fn(P) -> HRESULT = std::mem::transmute(*vtable.add(37));
        f(device)
    }
}

/// A GPU failure carrying the device-removal HRESULT.
pub(crate) fn device_error_raw(device: P, ctx: &str) -> UeeError {
    UeeError::ResourceUnavailable(format!(
        "{ctx}; GetDeviceRemovedReason=0x{:08X}",
        device_removed_reason(device) as u32
    ))
}

pub(crate) fn out() -> P {
    std::ptr::null_mut()
}

/// D3D12_STENCIL_OP_KEEP / D3D12_COMPARISON_FUNC_ALWAYS — stencil is disabled everywhere.
fn stencil_keep() -> StencilOp {
    StencilOp {
        fail: 1,
        depth_fail: 1,
        pass: 1,
        func: 8,
    }
}

/// Driver version for `adapter`, or an honest `unavailable: …` string.
///
/// Two observed routes are tried in order:
/// 1. `IDXGIAdapter::CheckInterfaceSupport` (vtable slot 9) — DXGI returns a packed
///    LARGE_INTEGER whose WMI form is `major.minor.sub.build`. This NVIDIA driver answers
///    `DXGI_ERROR_UNSUPPORTED` for both D3D12 and D3D11 interface GUIDs.
/// 2. The display-class registry key
///    `HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-…}\NNNN\DriverVersion`,
///    matched to the adapter through its `DriverDesc` (the same source WMI reports).
fn driver_version(adapter: &Com, adapter_name: &str) -> String {
    unsafe {
        let f: unsafe extern "system" fn(P, *const GUID, *mut i64) -> HRESULT = adapter.f(9);
        let mut first_err = 0i32;
        for iid in [&IID_ID3D12Device, &IID_ID3D11Device] {
            let mut v: i64 = 0;
            let h = f(adapter.raw(), iid, &mut v);
            if h >= 0 {
                let q = v as u64;
                return format!(
                    "{}.{}.{}.{}",
                    q >> 48,
                    (q >> 32) & 0xffff,
                    (q >> 16) & 0xffff,
                    q & 0xffff
                );
            }
            if first_err == 0 {
                first_err = h;
            }
        }
        if let Some(v) = registry_driver_version(adapter_name) {
            return v;
        }
        format!(
            "unavailable: CheckInterfaceSupport HRESULT 0x{:08X}",
            first_err as u32
        )
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// One `REG_SZ` value from an open key; `None` on any mismatch/error.
unsafe fn reg_string(hkey: P, name: &str) -> Option<String> {
    const REG_SZ: u32 = 1;
    let w = wide(name);
    let (mut ty, mut size) = (0u32, 0u32);
    if unsafe {
        RegQueryValueExW(
            hkey,
            w.as_ptr(),
            std::ptr::null_mut(),
            &mut ty,
            std::ptr::null_mut(),
            &mut size,
        )
    } != 0
        || size == 0
    {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    if unsafe {
        RegQueryValueExW(
            hkey,
            w.as_ptr(),
            std::ptr::null_mut(),
            &mut ty,
            buf.as_mut_ptr(),
            &mut size,
        )
    } != 0
        || ty != REG_SZ
    {
        return None;
    }
    let units: Vec<u16> = buf
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    Some(
        String::from_utf16_lossy(&units)
            .trim_end_matches('\0')
            .trim()
            .to_string(),
    )
}

/// `DriverVersion` from the display adapter's registry class key whose `DriverDesc`
/// matches the DXGI adapter name (observed fact, not inferred from the card model).
fn registry_driver_version(adapter_name: &str) -> Option<String> {
    const HKEY_LOCAL_MACHINE: usize = 0x8000_0002;
    const KEY_READ: u32 = 0x20019;
    let hklm = HKEY_LOCAL_MACHINE as P;
    let class =
        wide("SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}");
    unsafe {
        let mut root = out();
        if RegOpenKeyExW(hklm, class.as_ptr(), 0, KEY_READ, &mut root) != 0 {
            return None;
        }
        let mut found = None;
        for index in 0..64u32 {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(
                root,
                index,
                name.as_mut_ptr(),
                &mut len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) != 0
            {
                break;
            }
            let mut child = out();
            if RegOpenKeyExW(root, name.as_ptr(), 0, KEY_READ, &mut child) != 0 {
                continue;
            }
            let desc = reg_string(child, "DriverDesc");
            if desc.as_deref() == Some(adapter_name.trim()) {
                found = reg_string(child, "DriverVersion");
            }
            RegCloseKey(child);
            if found.is_some() {
                break;
            }
        }
        RegCloseKey(root);
        found
    }
}

struct Blob(Com);
impl Blob {
    fn bytes(&self) -> Bytecode {
        unsafe {
            let ptr: unsafe extern "system" fn(P) -> P = self.0.f(3);
            let len: unsafe extern "system" fn(P) -> usize = self.0.f(4);
            Bytecode {
                ptr: ptr(self.0.raw()),
                len: len(self.0.raw()),
            }
        }
    }
    fn text(&self) -> String {
        let b = self.bytes();
        let s = unsafe { std::slice::from_raw_parts(b.ptr as *const u8, b.len) };
        String::from_utf8_lossy(s)
            .trim_end_matches('\0')
            .trim()
            .to_string()
    }
}

fn compile(entry: &str, target: &str) -> Result<Blob> {
    type D3DCompile = unsafe extern "system" fn(
        *const c_void,
        usize,
        *const i8,
        P,
        P,
        *const i8,
        *const i8,
        u32,
        u32,
        *mut P,
        *mut P,
    ) -> HRESULT;
    let f: D3DCompile = unsafe { std::mem::transmute(sym("d3dcompiler_47.dll", "D3DCompile")?) };
    let (e, t, n) = (
        CString::new(entry).unwrap(),
        CString::new(target).unwrap(),
        CString::new("uee_scenes.hlsl").unwrap(),
    );
    let (mut code, mut errs) = (out(), out());
    let h = unsafe {
        f(
            SHADERS_HLSL.as_ptr() as _,
            SHADERS_HLSL.len(),
            n.as_ptr(),
            out(),
            out(),
            e.as_ptr(),
            t.as_ptr(),
            1 << 15,
            0,
            &mut code,
            &mut errs,
        )
    };
    let err_text = if errs.is_null() {
        String::new()
    } else {
        Blob(Com(errs)).text()
    };
    if h < 0 {
        return Err(UeeError::InvalidPackage(format!(
            "D3DCompile {entry}/{target} HRESULT 0x{:08X}: {err_text}",
            h as u32
        )));
    }
    Ok(Blob(Com(code)))
}

impl Gpu {
    /// Create the device on the first hardware adapter.
    pub fn new() -> Result<Gpu> {
        // Debug layer: requested, and its real availability recorded.
        let debug_layer = {
            type GetDbg = unsafe extern "system" fn(*const GUID, *mut P) -> HRESULT;
            match sym("d3d12.dll", "D3D12GetDebugInterface") {
                Err(e) => format!("unavailable: {e}"),
                Ok(p) => {
                    let f: GetDbg = unsafe { std::mem::transmute(p) };
                    let mut d = out();
                    let h = unsafe { f(&IID_ID3D12Debug, &mut d) };
                    if h < 0 || d.is_null() {
                        format!("unavailable: D3D12GetDebugInterface HRESULT 0x{:08X} (Graphics Tools / D3D12SDKLayers.dll not installed)", h as u32)
                    } else {
                        let dbg = Com(d);
                        unsafe {
                            let enable: unsafe extern "system" fn(P) = dbg.f(3);
                            enable(dbg.raw());
                        }
                        "enabled".into()
                    }
                }
            }
        };

        type CreateFactory = unsafe extern "system" fn(*const GUID, *mut P) -> HRESULT;
        let cf: CreateFactory =
            unsafe { std::mem::transmute(sym("dxgi.dll", "CreateDXGIFactory1")?) };
        let mut f = out();
        hr("CreateDXGIFactory1", unsafe {
            cf(&IID_IDXGIFactory1, &mut f)
        })?;
        let factory = Com(f);
        let mut chosen: Option<(Com, AdapterDesc1)> = None;
        for i in 0..16u32 {
            let mut a = out();
            let h = unsafe {
                let enum1: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT = factory.f(12);
                enum1(factory.raw(), i, &mut a)
            };
            if h < 0 {
                break;
            }
            let ad = Com(a);
            let mut d: AdapterDesc1 = unsafe { std::mem::zeroed() };
            unsafe {
                let gd: unsafe extern "system" fn(P, *mut AdapterDesc1) -> HRESULT = ad.f(10);
                hr("IDXGIAdapter1::GetDesc1", gd(ad.raw(), &mut d))?;
            }
            if d.flags & 2 == 0 {
                chosen = Some((ad, d));
                break;
            }
        }
        let (adapter1, desc) =
            chosen.ok_or_else(|| UeeError::MissingCapability("no hardware DXGI adapter".into()))?;
        let mut a3 = out();
        unsafe {
            let qi: unsafe extern "system" fn(P, *const GUID, *mut P) -> HRESULT = adapter1.f(0);
            hr(
                "QueryInterface(IDXGIAdapter3)",
                qi(adapter1.raw(), &IID_IDXGIAdapter3, &mut a3),
            )?;
        }
        let adapter3 = Com(a3);

        type CreateDevice = unsafe extern "system" fn(P, u32, *const GUID, *mut P) -> HRESULT;
        let cd: CreateDevice =
            unsafe { std::mem::transmute(sym("d3d12.dll", "D3D12CreateDevice")?) };
        let mut d = out();
        hr("D3D12CreateDevice(FL 11_0)", unsafe {
            cd(adapter1.raw(), 0xb000, &IID_ID3D12Device, &mut d)
        })?;
        let device = Com(d);

        let qd = QueueDesc {
            ty: 0,
            priority: 0,
            flags: 0,
            node: 0,
        };
        let mut q = out();
        unsafe {
            let f: unsafe extern "system" fn(P, *const QueueDesc, *const GUID, *mut P) -> HRESULT =
                device.f(8);
            hr(
                "CreateCommandQueue",
                f(device.raw(), &qd, &IID_ID3D12CommandQueue, &mut q),
            )?;
        }
        let queue_raw = Com(q);
        let mut fe = out();
        unsafe {
            let f: unsafe extern "system" fn(P, u64, u32, *const GUID, *mut P) -> HRESULT =
                device.f(36);
            hr(
                "CreateFence",
                f(device.raw(), 0, 0, &IID_ID3D12Fence, &mut fe),
            )?;
        }
        let fence = Com(fe);
        let event = unsafe { CreateEventW(out(), 0, 0, std::ptr::null()) };
        if event.is_null() {
            return Err(UeeError::ResourceUnavailable("CreateEventW failed".into()));
        }
        let queue = CommandQueue::new(queue_raw, fence, event);
        let ts_freq = queue.timestamp_frequency()?;

        // Empty root signature (scenes use SV_VertexID/SV_InstanceID only).
        type Serialize =
            unsafe extern "system" fn(*const RootSigDesc, u32, *mut P, *mut P) -> HRESULT;
        let ser: Serialize =
            unsafe { std::mem::transmute(sym("d3d12.dll", "D3D12SerializeRootSignature")?) };
        let rsd = RootSigDesc {
            nparams: 0,
            params: out(),
            nsamplers: 0,
            samplers: out(),
            flags: 0,
        };
        let (mut blob, mut err) = (out(), out());
        let h = unsafe { ser(&rsd, 1, &mut blob, &mut err) };
        if !err.is_null() {
            drop(Blob(Com(err)));
        }
        hr("D3D12SerializeRootSignature", h)?;
        let blob = Blob(Com(blob));
        let bc = blob.bytes();
        let mut r = out();
        unsafe {
            let f: unsafe extern "system" fn(
                P,
                u32,
                *const c_void,
                usize,
                *const GUID,
                *mut P,
            ) -> HRESULT = device.f(16);
            hr(
                "CreateRootSignature",
                f(
                    device.raw(),
                    0,
                    bc.ptr,
                    bc.len,
                    &IID_ID3D12RootSignature,
                    &mut r,
                ),
            )?;
        }
        let root = Com(r);

        let t0 = Instant::now();
        let ps = compile("ps", "ps_5_0")?;
        let mk = |vs: &str| -> Result<Com> {
            let v = compile(vs, "vs_5_0")?;
            Self::pso(&device, &root, v.bytes(), ps.bytes())
        };
        let pso_tri = mk("vs_tri")?;
        let pso_quad = mk("vs_quad")?;
        let pso_full = mk("vs_full")?;
        // 3D: depth-tested cube PSO (D32_FLOAT) + its DepthFunc=ALWAYS negative control.
        let root_depth = Self::root_signature_constants(&device, DEPTH_ROOT_CONSTANTS)?;
        let vs_depth = compile("vs_depth", "vs_5_0")?;
        let depth_state = |func: u32| DepthDesc {
            enable: 1,
            write_mask: DEPTH_WRITE_ALL,
            func,
            stencil: 0,
            read_mask: 0xff,
            write_mask_s: 0xff,
            front: stencil_keep(),
            back: stencil_keep(),
        };
        let pso_depth = Self::pso_ex(
            &device,
            &root_depth,
            vs_depth.bytes(),
            ps.bytes(),
            depth_state(CMP_LESS_EQUAL),
            FORMAT_D32_FLOAT,
            "depth",
        )?;
        let pso_depth_always = Self::pso_ex(
            &device,
            &root_depth,
            vs_depth.bytes(),
            ps.bytes(),
            depth_state(CMP_ALWAYS),
            FORMAT_D32_FLOAT,
            "depth_always",
        )?;
        let pso_compile_ms = t0.elapsed().as_secs_f64() * 1e3;

        let name = String::from_utf16_lossy(&desc.desc)
            .trim_end_matches('\0')
            .to_string();
        let driver_version = driver_version(&adapter1, &name);
        let mut gpu = Gpu {
            adapter: AdapterInfo {
                name,
                vendor_id: desc.vendor,
                device_id: desc.device,
                driver_version,
                dedicated_vram: desc.dedicated_vram as u64,
                local: VideoMemoryInfo::default(),
                non_local: VideoMemoryInfo::default(),
            },
            debug_layer,
            factory,
            adapter3,
            device,
            queue,
            memory: MemoryPool::with_default_budget(),
            ts_freq,
            root,
            root_depth,
            pso_tri,
            pso_quad,
            pso_full,
            pso_depth,
            pso_depth_always,
            pso_compile_ms,
        };
        gpu.refresh_memory()?;
        Ok(gpu)
    }

    /// DXGI budget for LOCAL (segment group 0) and NON_LOCAL (1) memory.
    pub fn refresh_memory(&mut self) -> Result<(VideoMemoryInfo, VideoMemoryInfo)> {
        let mut l = VideoMemoryInfo::default();
        let mut n = VideoMemoryInfo::default();
        unsafe {
            let f: unsafe extern "system" fn(P, u32, u32, *mut VideoMemoryInfo) -> HRESULT =
                self.adapter3.f(14);
            hr(
                "QueryVideoMemoryInfo(LOCAL)",
                f(self.adapter3.raw(), 0, 0, &mut l),
            )?;
            hr(
                "QueryVideoMemoryInfo(NON_LOCAL)",
                f(self.adapter3.raw(), 0, 1, &mut n),
            )?;
        }
        self.adapter.local = l;
        self.adapter.non_local = n;
        Ok((l, n))
    }

    /// 2D PSO: no depth/stencil at all (`DSVFormat = UNKNOWN`).
    fn pso(device: &Com, root: &Com, vs: Bytecode, ps: Bytecode) -> Result<Com> {
        let depth = DepthDesc {
            enable: 0,
            write_mask: 0,
            func: 2,
            stencil: 0,
            read_mask: 0xff,
            write_mask_s: 0xff,
            front: stencil_keep(),
            back: stencil_keep(),
        };
        Self::pso_ex(device, root, vs, ps, depth, 0, "2d")
    }

    /// Create a graphics PSO with an explicit depth-stencil state and DSV format.
    fn pso_ex(
        device: &Com,
        root: &Com,
        vs: Bytecode,
        ps: Bytecode,
        depth: DepthDesc,
        dsv_format: u32,
        label: &str,
    ) -> Result<Com> {
        let none = Bytecode {
            ptr: std::ptr::null(),
            len: 0,
        };
        let rt = RtBlend {
            enable: 0,
            logic_enable: 0,
            src: 2,
            dst: 1,
            op: 1,
            src_a: 2,
            dst_a: 1,
            op_a: 1,
            logic_op: 4,
            mask: 0xf,
        };
        let d = PsoDesc {
            root: root.raw(),
            vs,
            ps,
            ds: none,
            hs: none,
            gs: none,
            so: SoDesc {
                decl: out(),
                n: 0,
                strides: out(),
                nstrides: 0,
                rasterized: 0,
            },
            blend: BlendDesc {
                a2c: 0,
                independent: 0,
                rt: [rt; 8],
            },
            sample_mask: u32::MAX,
            // CULL_MODE_NONE: both faces are rasterized, the z-buffer decides visibility.
            raster: RasterDesc {
                fill: 3,
                cull: 1,
                ccw: 0,
                bias: 0,
                bias_clamp: 0.0,
                slope_bias: 0.0,
                depth_clip: 1,
                msaa: 0,
                aa_lines: 0,
                forced_samples: 0,
                conservative: 0,
            },
            depth,
            input: InputLayout { elems: out(), n: 0 },
            strip_cut: 0,
            topology_type: 3,
            num_rt: 1,
            rtv_formats: [FORMAT_RGBA8_UNORM, 0, 0, 0, 0, 0, 0, 0],
            dsv_format,
            sample: SampleDesc {
                count: 1,
                quality: 0,
            },
            node: 0,
            cached: none,
            flags: 0,
        };
        let mut p = out();
        unsafe {
            let f: unsafe extern "system" fn(P, *const PsoDesc, *const GUID, *mut P) -> HRESULT =
                device.f(10);
            hr(
                &format!("CreateGraphicsPipelineState[{label}]"),
                f(device.raw(), &d, &IID_ID3D12PipelineState, &mut p),
            )?;
        }
        Ok(Com(p))
    }

    /// Root signature with a single 32-bit-constants parameter (register b0).
    fn root_signature_constants(device: &Com, num32: u32) -> Result<Com> {
        type Serialize =
            unsafe extern "system" fn(*const RootSigDesc, u32, *mut P, *mut P) -> HRESULT;
        let ser: Serialize =
            unsafe { std::mem::transmute(sym("d3d12.dll", "D3D12SerializeRootSignature")?) };
        let param = RootParam {
            ty: ROOT_PARAM_32BIT_CONSTANTS,
            _pad0: 0,
            shader_register: 0,
            register_space: 0,
            num32,
            _pad1: 0,
            visibility: SHADER_VISIBILITY_ALL,
            _pad2: 0,
        };
        let rsd = RootSigDesc {
            nparams: 1,
            params: &param as *const RootParam as P,
            nsamplers: 0,
            samplers: out(),
            flags: 0,
        };
        let (mut blob, mut err) = (out(), out());
        let h = unsafe { ser(&rsd, 1, &mut blob, &mut err) };
        if !err.is_null() {
            drop(Blob(Com(err)));
        }
        hr("D3D12SerializeRootSignature(constants)", h)?;
        let blob = Blob(Com(blob));
        let bc = blob.bytes();
        let mut r = out();
        unsafe {
            let f: unsafe extern "system" fn(
                P,
                u32,
                *const c_void,
                usize,
                *const GUID,
                *mut P,
            ) -> HRESULT = device.f(16);
            hr(
                "CreateRootSignature(constants)",
                f(
                    device.raw(),
                    0,
                    bc.ptr,
                    bc.len,
                    &IID_ID3D12RootSignature,
                    &mut r,
                ),
            )?;
        }
        Ok(Com(r))
    }

    fn committed(
        &self,
        heap: u32,
        desc: &ResourceDesc,
        state: u32,
        clear: Option<&ClearValue>,
    ) -> Result<Com> {
        let hp = HeapProps {
            ty: heap,
            cpu_page: 0,
            pool: 0,
            create_node: 1,
            visible_node: 1,
        };
        let mut r = out();
        unsafe {
            let f: unsafe extern "system" fn(
                P,
                *const HeapProps,
                u32,
                *const ResourceDesc,
                u32,
                *const ClearValue,
                *const GUID,
                *mut P,
            ) -> HRESULT = self.device.f(27);
            hr(
                "CreateCommittedResource",
                f(
                    self.device.raw(),
                    &hp,
                    0,
                    desc,
                    state,
                    clear.map_or(std::ptr::null(), |c| c as *const _),
                    &IID_ID3D12Resource,
                    &mut r,
                ),
            )?;
        }
        Ok(Com(r))
    }

    fn signal_and_wait(&mut self) -> Result<()> {
        let device = self.device.raw();
        self.queue
            .wait_idle(&mut |message| device_error_raw(device, message))?;
        Ok(())
    }

    fn wait_for(&self, v: u64) -> Result<()> {
        let device = self.device.raw();
        self.queue
            .wait_for(v, 10_000, &mut |message| device_error_raw(device, message))
    }

    /// Raw device pointer for the frame/queue diagnostics closures.
    pub(crate) fn device(&self) -> &Com {
        &self.device
    }

    fn wait_idle(&mut self) -> Result<()> {
        self.signal_and_wait()
    }

    /// First HRESULT from GetDeviceRemovedReason, attached to a GPU failure.
    fn device_error(&self, ctx: &str) -> UeeError {
        device_error_raw(self.device.raw(), ctx)
    }

    pub fn timestamp_frequency(&self) -> u64 {
        self.ts_freq
    }

    fn depth_target(&self, w: u32, h: u32) -> Result<(Com, Com, usize)> {
        // The resource is never sampled and stays in DEPTH_WRITE until dropped.
        let desc = ResourceDesc {
            dim: 3,
            align: 0,
            width: w as u64,
            height: h,
            depth: 1,
            mips: 1,
            format: FORMAT_D32_FLOAT,
            sample: SampleDesc {
                count: 1,
                quality: 0,
            },
            layout: 0,
            flags: 2,
        };
        let res = self.committed(
            1,
            &desc,
            STATE_DEPTH_WRITE,
            Some(&ClearValue {
                format: FORMAT_D32_FLOAT,
                color: [depth3d::DEPTH_CLEAR, 0.0, 0.0, 0.0],
            }),
        )?;
        let mut heap = out();
        unsafe {
            let create: unsafe extern "system" fn(
                P,
                *const DescHeapDesc,
                *const GUID,
                *mut P,
            ) -> HRESULT = self.device.f(14);
            hr(
                "CreateDescriptorHeap(DSV)",
                create(
                    self.device.raw(),
                    &DescHeapDesc {
                        ty: HEAP_TYPE_DSV,
                        num: 1,
                        flags: 0,
                        node: 0,
                    },
                    &IID_ID3D12DescriptorHeap,
                    &mut heap,
                ),
            )?;
            let heap = Com(heap);
            let mut dsv = 0;
            let start: unsafe extern "system" fn(P, *mut usize) -> *mut usize = heap.f(9);
            start(heap.raw(), &mut dsv);
            let view: unsafe extern "system" fn(P, P, P, usize) = self.device.f(21);
            view(self.device.raw(), res.raw(), out(), dsv);
            Ok((res, heap, dsv))
        }
    }

    fn scene_pipeline(&self, scene: Scene, depth_mode: DepthMode) -> (P, u32, u32) {
        match scene {
            Scene::Triangle => (self.pso_tri.raw(), 3, 1),
            Scene::Quad => (self.pso_quad.raw(), 6, 1),
            Scene::Fill { instances } => (self.pso_full.raw(), 3, instances),
            Scene::DepthCube => {
                let pso = if depth_mode == DepthMode::Always {
                    &self.pso_depth_always
                } else {
                    &self.pso_depth
                };
                (pso.raw(), 36, 1) // The vertex shader maps SV_VertexID to 12 triangles.
            }
        }
    }

    /// The caller owns the open command list, bound PSO and valid target descriptors.
    unsafe fn record_scene(
        &self,
        list: &Com,
        (w, h): (u32, u32),
        rtv: usize,
        dsv: Option<usize>,
        frame: u32,
        verts: u32,
        inst: u32,
        material: Option<&DepthMaterial>,
    ) -> bool {
        let l = list.raw();
        let set_rs: unsafe extern "system" fn(P, P) = list.f(30);
        if dsv.is_some() {
            // The CPU oracle and GPU consume the same f32 clip coordinates.
            let clip = depth3d::cube_clip_for_frame(frame, w, h);
            set_rs(l, material.map_or(self.root_depth.raw(), |m| m.root.raw()));
            if let Some(material) = material {
                material.bind(list);
            }
            let set_consts: unsafe extern "system" fn(P, u32, u32, *const c_void, u32) = list.f(36);
            set_consts(l, 0, DEPTH_ROOT_CONSTANTS, clip.as_ptr().cast(), 0);
        } else {
            set_rs(l, self.root.raw());
        }
        let vp: unsafe extern "system" fn(P, u32, *const Viewport) = list.f(21);
        vp(
            l,
            1,
            &Viewport {
                x: 0.0,
                y: 0.0,
                w: w as f32,
                h: h as f32,
                min_d: 0.0,
                max_d: 1.0,
            },
        );
        let sc: unsafe extern "system" fn(P, u32, *const Rect) = list.f(22);
        sc(
            l,
            1,
            &Rect {
                l: 0,
                t: 0,
                r: w as i32,
                b: h as i32,
            },
        );
        let om: unsafe extern "system" fn(P, u32, *const usize, i32, *const usize) = list.f(46);
        om(l, 1, &rtv, 0, dsv.as_ref().map_or(std::ptr::null(), |v| v));
        let clear: unsafe extern "system" fn(P, usize, *const [f32; 4], u32, *const Rect) =
            list.f(48);
        clear(l, rtv, &CLEAR, 0, std::ptr::null());
        if let Some(dsv) = dsv {
            let clear_ds: unsafe extern "system" fn(P, usize, u32, f32, u8, u32, *const Rect) =
                list.f(47);
            clear_ds(
                l,
                dsv,
                CLEAR_FLAG_DEPTH,
                depth3d::DEPTH_CLEAR,
                0,
                0,
                std::ptr::null(),
            );
        }
        let topo: unsafe extern "system" fn(P, u32) = list.f(20);
        topo(l, 4);
        if inst == 0 {
            return false;
        }
        let draw: unsafe extern "system" fn(P, u32, u32, u32, u32) = list.f(12);
        draw(l, verts, inst, 0, 0);
        true
    }

    /// Render `frames` frames of `scene` offscreen at w×h with `in_flight` CPU-side
    /// frame contexts, then read back the final image (the image is the last frame).
    ///
    /// 3D scenes use the default `DepthMode::Test`.
    pub fn render(
        &mut self,
        scene: Scene,
        w: u32,
        h: u32,
        frames: u32,
        in_flight: u32,
    ) -> Result<FrameRun> {
        self.render_with(scene, w, h, frames, in_flight, DepthMode::Test)
    }

    /// Render with an explicit `DepthMode`; `DepthMode::Always` (DepthFunc = ALWAYS) is the
    /// negative control for `Scene::DepthCube` and is rejected for 2D scenes.
    pub fn render_with(
        &mut self,
        scene: Scene,
        w: u32,
        h: u32,
        frames: u32,
        in_flight: u32,
        depth_mode: DepthMode,
    ) -> Result<FrameRun> {
        self.render_inner(scene, w, h, frames, in_flight, depth_mode, None)
    }

    /// Draw the depth cube offscreen with a caller-supplied 2×2 RGBA8 fixture material.
    pub fn render_textured_depth(
        &mut self,
        w: u32,
        h: u32,
        frames: u32,
        texels: &[[u8; 4]; 4],
    ) -> Result<FrameRun> {
        let material = DepthMaterial::new(self, texels)?;
        self.render_inner(
            Scene::DepthCube,
            w,
            h,
            frames,
            1,
            DepthMode::Test,
            Some(&material),
        )
    }

    /// Draw the same depth cube with one explicit layer and mip of a two-layer fixture.
    pub fn render_textured_depth_array(
        &mut self,
        w: u32,
        h: u32,
        frames: u32,
        layers: &[depth3d::DepthTextureLayer; 2],
        layer: u32,
        mip: u32,
    ) -> Result<FrameRun> {
        let material = DepthMaterial::new_array(self, layers, layer, mip)?;
        self.render_inner(
            Scene::DepthCube,
            w,
            h,
            frames,
            1,
            DepthMode::Test,
            Some(&material),
        )
    }

    fn render_inner(
        &mut self,
        scene: Scene,
        w: u32,
        h: u32,
        frames: u32,
        in_flight: u32,
        depth_mode: DepthMode,
        material: Option<&DepthMaterial>,
    ) -> Result<FrameRun> {
        if !(1..=8).contains(&in_flight) || frames == 0 || w == 0 || h == 0 || w > 8192 || h > 8192
        {
            return Err(UeeError::InvalidState("render: invalid parameters".into()));
        }
        let use_depth = matches!(scene, Scene::DepthCube);
        if !use_depth && depth_mode != DepthMode::Test {
            return Err(UeeError::InvalidState(
                "render: DepthMode::Always requires Scene::DepthCube".into(),
            ));
        }
        let mem_before = self.refresh_memory()?.0;
        let rt_desc = ResourceDesc {
            dim: 3,
            align: 0,
            width: w as u64,
            height: h,
            depth: 1,
            mips: 1,
            format: FORMAT_RGBA8_UNORM,
            sample: SampleDesc {
                count: 1,
                quality: 0,
            },
            layout: 0,
            flags: 1,
        };
        let rt = self.committed(
            1,
            &rt_desc,
            STATE_RENDER_TARGET,
            Some(&ClearValue {
                format: FORMAT_RGBA8_UNORM,
                color: CLEAR,
            }),
        )?;
        let row_pitch = (w * 4).div_ceil(256) * 256;
        let rb_size = row_pitch as u64 * h as u64;
        let buf = |size: u64| ResourceDesc {
            dim: 1,
            align: 0,
            width: size,
            height: 1,
            depth: 1,
            mips: 1,
            format: 0,
            sample: SampleDesc {
                count: 1,
                quality: 0,
            },
            layout: 1,
            flags: 0,
        };
        let readback = self.committed(3, &buf(rb_size), STATE_COPY_DEST, None)?;
        let ts_buf = self.committed(3, &buf(16 * in_flight as u64), STATE_COPY_DEST, None)?;
        let mut qh = out();
        unsafe {
            let f: unsafe extern "system" fn(
                P,
                *const QueryHeapDesc,
                *const GUID,
                *mut P,
            ) -> HRESULT = self.device.f(39);
            hr(
                "CreateQueryHeap(TIMESTAMP)",
                f(
                    self.device.raw(),
                    &QueryHeapDesc {
                        ty: 1,
                        count: 2 * in_flight,
                        node: 0,
                    },
                    &IID_ID3D12QueryHeap,
                    &mut qh,
                ),
            )?;
        }
        let qheap = Com(qh);
        let mut hp = out();
        unsafe {
            let f: unsafe extern "system" fn(
                P,
                *const DescHeapDesc,
                *const GUID,
                *mut P,
            ) -> HRESULT = self.device.f(14);
            hr(
                "CreateDescriptorHeap(RTV)",
                f(
                    self.device.raw(),
                    &DescHeapDesc {
                        ty: 2,
                        num: 1,
                        flags: 0,
                        node: 0,
                    },
                    &IID_ID3D12DescriptorHeap,
                    &mut hp,
                ),
            )?;
        }
        let rtv_heap = Com(hp);
        let rtv = unsafe {
            let mut handle = 0usize;
            let f: unsafe extern "system" fn(P, *mut usize) -> *mut usize = rtv_heap.f(9);
            f(rtv_heap.raw(), &mut handle);
            let crt: unsafe extern "system" fn(P, P, P, usize) = self.device.f(20);
            crt(self.device.raw(), rt.raw(), out(), handle);
            handle
        };
        let depth = if use_depth {
            Some(self.depth_target(w, h)?)
        } else {
            None
        };
        let mem_after_alloc = self.refresh_memory()?.0;

        // One frame object for the run; its slots are the frames in flight.
        let mut frame_ctx = FrameContext::new(self.device(), in_flight)?;
        let device_ptr = self.device.raw();
        self.memory
            .reserve(PageClass::RenderTarget, w as u64 * h as u64 * 4)?;
        self.memory.reserve(PageClass::Readback, rb_size)?;
        self.memory
            .reserve(PageClass::Transient, 16 * in_flight as u64)?;
        if depth.is_some() {
            self.memory
                .reserve(PageClass::DepthStencil, w as u64 * h as u64 * 4)?;
        }

        let (base_pso, verts, inst) = self.scene_pipeline(scene, depth_mode);
        let pso = material.map_or(base_pso, |m| m.pso.raw());
        let mut slot_fence = vec![0u64; in_flight as usize];
        let mut gpu_ms: Vec<f64> = Vec::with_capacity(frames as usize);
        let mut frame_ms: Vec<f64> = Vec::with_capacity(frames as usize);
        let mut draws = 0u64;
        let mut triangles = 0u64;
        let ts_map = |slot: usize| -> Result<(u64, u64)> {
            unsafe {
                let map: unsafe extern "system" fn(P, u32, *const Range, *mut P) -> HRESULT =
                    ts_buf.f(8);
                let unmap: unsafe extern "system" fn(P, u32, *const Range) = ts_buf.f(9);
                let mut p = out();
                let r = Range {
                    begin: slot * 16,
                    end: slot * 16 + 16,
                };
                hr("Map(timestamps)", map(ts_buf.raw(), 0, &r, &mut p))?;
                let t = p as *const u64;
                let v = (*t.add(slot * 2), *t.add(slot * 2 + 1));
                unmap(ts_buf.raw(), 0, &Range { begin: 0, end: 0 });
                Ok(v)
            }
        };

        let t_start = Instant::now();
        let mut t_prev = t_start;
        for i in 0..frames {
            let s = frame_ctx.slot();
            if frame_ctx.slot_fence(s) != 0 {
                self.wait_for(frame_ctx.slot_fence(s))?;
                let (a, b) = ts_map(s)?;
                gpu_ms.push(b.wrapping_sub(a) as f64 * 1e3 / self.ts_freq as f64);
            }
            let last = i + 1 == frames;
            let lr = frame_ctx.begin(&self.queue, pso, &mut |m| device_error_raw(device_ptr, m))?;
            {
                unsafe {
                    let l = frame_ctx.list_com();
                    let end_q: unsafe extern "system" fn(P, P, u32, u32) = l.f(53);
                    end_q(lr, qheap.raw(), 2, (s * 2) as u32);
                    if self.record_scene(
                        l,
                        (w, h),
                        rtv,
                        depth.as_ref().map(|(_, _, dsv)| *dsv),
                        i,
                        verts,
                        inst,
                        material,
                    ) {
                        draws += 1;
                        triangles += (verts as u64 / 3) * inst as u64;
                    }
                    let barrier: unsafe extern "system" fn(P, u32, *const TransitionBarrier) =
                        l.f(26);
                    if last {
                        barrier(
                            lr,
                            1,
                            &TransitionBarrier {
                                ty: 0,
                                flags: 0,
                                res: rt.raw(),
                                sub: ALL_SUBRESOURCES,
                                before: STATE_RENDER_TARGET,
                                after: STATE_COPY_SOURCE,
                            },
                        );
                        let dst = CopyLoc {
                            res: readback.raw(),
                            ty: 1,
                            placed: PlacedFootprint {
                                offset: 0,
                                fp: Footprint {
                                    format: FORMAT_RGBA8_UNORM,
                                    width: w,
                                    height: h,
                                    depth: 1,
                                    row_pitch,
                                },
                            },
                        };
                        let src = CopyLoc {
                            res: rt.raw(),
                            ty: 0,
                            placed: PlacedFootprint {
                                offset: 0,
                                fp: Footprint {
                                    format: 0,
                                    width: 0,
                                    height: 0,
                                    depth: 0,
                                    row_pitch: 0,
                                },
                            },
                        };
                        let copy: unsafe extern "system" fn(
                            P,
                            *const CopyLoc,
                            u32,
                            u32,
                            u32,
                            *const CopyLoc,
                            *const c_void,
                        ) = l.f(16);
                        copy(lr, &dst, 0, 0, 0, &src, std::ptr::null());
                        barrier(
                            lr,
                            1,
                            &TransitionBarrier {
                                ty: 0,
                                flags: 0,
                                res: rt.raw(),
                                sub: ALL_SUBRESOURCES,
                                before: STATE_COPY_SOURCE,
                                after: STATE_RENDER_TARGET,
                            },
                        );
                    }
                    end_q(lr, qheap.raw(), 2, (s * 2 + 1) as u32);
                    let resolve: unsafe extern "system" fn(P, P, u32, u32, u32, P, u64) = l.f(54);
                    resolve(
                        lr,
                        qheap.raw(),
                        2,
                        (s * 2) as u32,
                        2,
                        ts_buf.raw(),
                        (s * 16) as u64,
                    );
                }
            }
            slot_fence[s] = frame_ctx.submit(&self.queue)?;
            let now = Instant::now();
            frame_ms.push((now - t_prev).as_secs_f64() * 1e3);
            t_prev = now;
        }
        // Drain: collect remaining GPU timings in submission order.
        let mut pending: Vec<(u64, usize)> = slot_fence
            .iter()
            .enumerate()
            .filter(|(_, v)| **v != 0)
            .map(|(s, v)| (*v, s))
            .collect();
        pending.sort();
        for (v, s) in &pending {
            self.wait_for(*v)?;
            let (a, b) = ts_map(*s)?;
            gpu_ms.push(b.wrapping_sub(a) as f64 * 1e3 / self.ts_freq as f64);
        }
        frame_ctx.finish(&self.queue, &mut |m| device_error_raw(device_ptr, m))?;
        self.memory.reset_frame();
        let elapsed_s = t_start.elapsed().as_secs_f64();

        let mut image = vec![0u8; (w * h * 4) as usize];
        unsafe {
            let map: unsafe extern "system" fn(P, u32, *const Range, *mut P) -> HRESULT =
                readback.f(8);
            let unmap: unsafe extern "system" fn(P, u32, *const Range) = readback.f(9);
            let mut p = out();
            hr(
                "Map(readback)",
                map(
                    readback.raw(),
                    0,
                    &Range {
                        begin: 0,
                        end: rb_size as usize,
                    },
                    &mut p,
                ),
            )?;
            for y in 0..h as usize {
                std::ptr::copy_nonoverlapping(
                    (p as *const u8).add(y * row_pitch as usize),
                    image.as_mut_ptr().add(y * w as usize * 4),
                    w as usize * 4,
                );
            }
            unmap(readback.raw(), 0, &Range { begin: 0, end: 0 });
        }
        let removed = unsafe {
            let f: unsafe extern "system" fn(P) -> HRESULT = self.device.f(37);
            f(self.device.raw())
        };
        if removed != 0 {
            return Err(UeeError::ResourceUnavailable(format!(
                "device removed: 0x{:08X}",
                removed as u32
            )));
        }
        Ok(FrameRun {
            width: w,
            height: h,
            frames,
            in_flight,
            draws,
            triangles,
            // The image is the final frame's pose (frame index `frames - 1`).
            frame_index: frames - 1,
            elapsed_s,
            frame_ms,
            gpu_ms,
            image,
            vram_before: mem_before,
            vram_after_alloc: mem_after_alloc,
        })
    }
}

/// Raw results of one render run. Offscreen frames: no Present, no display.
#[derive(Debug, Clone)]
pub struct FrameRun {
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub in_flight: u32,
    pub draws: u64,
    /// Triangles submitted over the whole run (12 for one `Scene::DepthCube` frame).
    pub triangles: u64,
    /// Pose index of the returned image (the last rendered frame, 0-based).
    pub frame_index: u32,
    pub elapsed_s: f64,
    /// CPU submit-to-submit interval per frame.
    pub frame_ms: Vec<f64>,
    /// GPU timestamp delta per frame (begin..end of the command list).
    pub gpu_ms: Vec<f64>,
    pub image: Vec<u8>,
    pub vram_before: VideoMemoryInfo,
    pub vram_after_alloc: VideoMemoryInfo,
}
