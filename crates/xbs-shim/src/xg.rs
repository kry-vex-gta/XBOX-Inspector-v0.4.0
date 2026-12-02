//! `xg_xs!XGCreateTextureComputer` — the console's texture layout computer.
//!
//! The title does not use the pointer only as a token: it calls methods on it.
//! The first call after creation is slot `0x40` (copy into a subresource), and
//! an `E_NOTIMPL` from the create call leaves the out pointer uninitialised, so
//! the title builds a call through whatever was on the stack (`game+0x16F71FB`:
//! `mov (%rcx),%r10; call *0x40(%r10)`).
//!
//! The slot list is the one the reference HLE implementation documents for this
//! library (Release `0x08`, layout `0x10`, element offset `0x30`, copy in
//! `0x40`, copy out `0x48`, tiling `0x50`). The layout slot answers with real
//! sizes and alignments: the title uses it to know how big the GPU resource
//! behind a texture is and where each mip sits, and zeroes there collapse the
//! glyph atlas arithmetic to an empty atlas.
//!
//! The layout is linear (row major): rows padded to the 256-byte copy pitch,
//! every mip rounded up to the 64 KiB placement alignment D3D12 requires, so a
//! resource placed from this description is valid on both sides.

use std::sync::atomic::{AtomicU32, Ordering};

const S_OK: i32 = 0;
const E_INVALIDARG: i32 = 0x8000_7005u32 as i32;
const E_FAIL: i32 = 0x8000_4005u32 as i32;

/// `D3D12_RESOURCE_DESC` as the console passes it to the computer.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ResourceDesc {
    pub dimension: u32,
    pub alignment: u64,
    pub width: u64,
    pub height: u32,
    pub depth_or_array: u16,
    pub mips: u16,
    pub format: u32,
    pub samples: u32,
    pub quality: u32,
    pub layout: u32,
    pub flags: u32,
}

const TEXTURE_1D: u32 = 2;
const TEXTURE_2D: u32 = 3;
const TEXTURE_3D: u32 = 4;

/// `D3D12_TEXTURE_DATA_PITCH_ALIGNMENT`, and the placement alignment of a
/// subresource.
const ROW_ALIGN: u64 = 256;
const PLACEMENT: u64 = 64 << 10;
const MIPS: usize = 15;

/// One mip in the layout the title reads. Field order and padding match the
/// library's public struct (`0x70` bytes), which its callers rely on.
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct MipOut {
    pub size: u64,
    pub offset: u64,
    pub slice_size: u64,
    pub pitch_texels: u32,
    pub pitch_bytes: u32,
    pub alignment: u32,
    pub padded: [u32; 3],
    pub elements: [u32; 2],
    pub texels: [u32; 2],
    pub depth_or_array: u32,
    pub samples: u32,
    pub swizzle: u32,
    pub bank_rotation: [u64; 2],
    pub slice_depth: u32,
    pub in_tail: u32,
    pub tail_position: u32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct PlaneOut {
    /// 1 data, 7 depth, 8 stencil.
    pub usage: u32,
    pub size: u64,
    pub slice_size: u64,
    pub offset: u64,
    pub alignment: u64,
    pub element_bytes: u32,
    pub standard_mips: u32,
    pub tail_mips: u32,
    pub mips: [MipOut; MIPS],
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct LayoutOut {
    pub size: u64,
    pub alignment: u64,
    pub mips: u32,
    pub planes: u32,
    pub plane: [PlaneOut; 4],
    pub dimension: u32,
}

const _: () = assert!(std::mem::size_of::<MipOut>() == 0x70);
const _: () = assert!(std::mem::size_of::<PlaneOut>() == 0x6C8);
const _: () = assert!(std::mem::size_of::<LayoutOut>() == 0x1B40);

/// Bytes in one block of a format, and the block's shape in texels.
fn format_block(format: u32) -> (u32, u32, u32) {
    match format {
        // BC1 and BC4 are 8-byte blocks; the rest of the BCn family is 16.
        71 | 77 => (4, 4, 8),
        72 | 74 | 78 | 80 | 83 | 98 | 99 => (4, 4, 16),
        _ => (1, 1, bytes_per_texel(format)),
    }
}

fn bytes_per_texel(format: u32) -> u32 {
    match format {
        61 | 49 | 62 | 65 => 1, // R8 family
        28 | 87 | 27 | 29 => 4, // RGBA8 / BGRA8
        10 | 11 => 8,           // RGBA16
        41 | 42 => 4,           // R32
        16 | 17 => 8,           // R32G32
        2 | 6 => 16,            // RGBA32
        _ => 4,
    }
}

fn align(value: u64, to: u64) -> u64 {
    value.div_ceil(to) * to
}

/// Everything the computer answers with, computed once at creation.
#[derive(Clone, Copy, Default)]
pub struct Layout {
    pub size: u64,
    pub alignment: u64,
    pub mips: u32,
    pub dimension: u32,
    pub element_bytes: u32,
    pub slices: u32,
    pub depth: u32,
    pub block: [u32; 3],
    pub mip: [MipOut; MIPS],
}

fn compute(desc: &ResourceDesc) -> Option<Layout> {
    let dimension = match desc.dimension {
        TEXTURE_1D | TEXTURE_2D | TEXTURE_3D => desc.dimension,
        _ => return None,
    };
    let width = u32::try_from(desc.width).ok().filter(|w| *w != 0)?;
    let height = if dimension == TEXTURE_1D {
        1
    } else {
        desc.height.max(1)
    };
    let depth = if dimension == TEXTURE_3D {
        u32::from(desc.depth_or_array).max(1)
    } else {
        1
    };
    let slices = if dimension == TEXTURE_3D {
        1
    } else {
        u32::from(desc.depth_or_array).max(1)
    };
    let samples = desc.samples.max(1);
    let (block_w, block_h, block_bytes) = format_block(desc.format);
    let chain = 32 - width.max(height).leading_zeros();
    let mips = if desc.mips == 0 {
        chain.clamp(1, MIPS as u32)
    } else {
        u32::from(desc.mips).clamp(1, MIPS as u32)
    };
    let mut out = Layout {
        alignment: PLACEMENT,
        mips,
        dimension,
        element_bytes: bytes_per_texel(desc.format),
        slices,
        depth,
        block: [block_w, block_h, depth],
        ..Layout::default()
    };
    let mut offset = 0u64;
    for i in 0..mips as usize {
        let w = (width >> i).max(1);
        let h = (height >> i).max(1);
        let blocks = w.div_ceil(block_w);
        let pitch_bytes = align(u64::from(blocks) * u64::from(block_bytes), ROW_ALIGN);
        let rows = h.div_ceil(block_h);
        let slice = pitch_bytes * u64::from(rows) * u64::from(samples);
        let size = slice * u64::from(depth) * u64::from(slices);
        out.mip[i] = MipOut {
            size,
            offset,
            slice_size: slice,
            pitch_texels: blocks * block_w,
            pitch_bytes: pitch_bytes as u32,
            alignment: ROW_ALIGN as u32,
            padded: [
                blocks * block_w,
                rows * block_h,
                if dimension == TEXTURE_3D {
                    depth
                } else {
                    slices
                },
            ],
            elements: [w, h],
            texels: [w, h],
            depth_or_array: if dimension == TEXTURE_3D {
                depth
            } else {
                slices
            },
            samples,
            // 1 = linear: the copies below move plain rows, so the layout the
            // title reads and the data it gets describe the same memory.
            swizzle: 1,
            slice_depth: 1,
            ..MipOut::default()
        };
        offset = align(offset + size, PLACEMENT);
    }
    out.size = offset.max(PLACEMENT);
    Some(out)
}

#[repr(C)]
pub struct Computer {
    /// Method table; the title reads it as `mov (%rcx),%r10`.
    vtable: usize,
    refs: AtomicU32,
    desc: ResourceDesc,
    layout: Layout,
}

type This = *mut Computer;

fn computer<'a>(this: This) -> &'a Computer {
    // SAFETY: called from the object's own methods, with the object live.
    unsafe { &*this }
}

const SLOTS: usize = 16;

extern "system" fn add_ref(this: This) -> u32 {
    computer(this).refs.fetch_add(1, Ordering::Relaxed) + 1
}

extern "system" fn release(this: This) -> u32 {
    let left = computer(this).refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: made by `Box::into_raw` in `create`; the last reference.
        drop(unsafe { Box::from_raw(this) });
    }
    left
}

/// Slot `0x10`: the whole layout, including the plane size and alignment the
/// title passes on as a resource's footprint.
extern "system" fn layout(this: This, out: *mut LayoutOut) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let c = computer(this);
    let l = &c.layout;
    // SAFETY: the title passes room for the struct, which is plain data.
    let out = unsafe {
        out.write_bytes(0, 1);
        &mut *out
    };
    out.size = l.size;
    out.alignment = l.alignment;
    out.mips = l.mips;
    out.planes = 1;
    out.dimension = l.dimension;
    let plane = &mut out.plane[0];
    plane.usage = 1;
    plane.size = l.size;
    plane.slice_size = l.mip[0].slice_size;
    plane.offset = 0;
    plane.alignment = l.alignment;
    plane.element_bytes = l.element_bytes;
    plane.standard_mips = l.mips;
    plane.tail_mips = 0;
    plane.mips = l.mip;
    crate::journal(
        "xg_xs",
        "computer[2]-layout",
        [
            l.size as usize,
            l.alignment as usize,
            l.mips as usize,
            l.mip[0].pitch_bytes as usize,
        ],
    );
    S_OK
}

/// Slot `0x18`: the resource's total size.
extern "system" fn total_size(this: This) -> u64 {
    computer(this).layout.size
}

/// Slot `0x20`: the resource's alignment.
extern "system" fn align_of(this: This) -> u64 {
    computer(this).layout.alignment
}

/// Slot `0x28`: the byte offset of a mip.
extern "system" fn mip_offset(this: This, mip: u32) -> u64 {
    let c = computer(this);
    c.layout
        .mip
        .get(mip as usize)
        .map(|m| m.offset)
        .unwrap_or(0)
}

/// Slot `0x30` `(plane, mip, x, y, z, sample, bit position)`: an element's
/// byte offset inside the resource, linear rows.
extern "system" fn element_offset(
    this: This,
    plane: u32,
    mip: u32,
    x: u64,
    y: u32,
    z: u32,
    _sample: u32,
    bit: *mut u32,
) -> u64 {
    if !bit.is_null() {
        // SAFETY: the caller passes room for the bit position, or null.
        unsafe { bit.write(0) };
    }
    let c = computer(this);
    if plane != 0 {
        return 0;
    }
    let Some(m) = c.layout.mip.get(mip as usize) else {
        return 0;
    };
    let x = u32::try_from(x).unwrap_or(u32::MAX);
    if x >= m.padded[0] || y >= m.padded[1] || z >= m.padded[2] {
        return 0;
    }
    let (bw, bh, _) = (c.layout.block[0], c.layout.block[1], 0);
    let row = (y / bh) * m.pitch_bytes;
    m.offset + u64::from(row) + u64::from(x / bw) * u64::from(c.layout.element_bytes)
}

/// The linear bytes one subresource copy touches, and where they start.
struct Copy<'a> {
    mip: &'a MipOut,
    rows: u32,
    row_bytes: usize,
}

fn copy_args(c: &Computer, subresource: u32, row: u32, depth: u32) -> Option<Copy<'_>> {
    let mip = c.layout.mip.get(subresource as usize)?;
    let (bw, bh, _) = (c.layout.block[0], c.layout.block[1], c.layout.block[2]);
    let _ = bw;
    let rows = mip.elements[1].div_ceil(bh);
    let _ = depth;
    Some(Copy {
        mip,
        rows,
        row_bytes: (row as usize).min(mip.pitch_bytes as usize),
    })
}

/// Slot `0x40` `(tiled base, plane, subresource, linear, row pitch, depth
/// pitch)`: move linear rows into the resource.
extern "system" fn copy_into(
    this: This,
    tiled: *mut u8,
    plane: u32,
    subresource: u32,
    linear: *const u8,
    row: u32,
    depth: u32,
) -> i32 {
    let c = computer(this);
    if tiled.is_null() || linear.is_null() || plane != 0 {
        return E_INVALIDARG;
    }
    let Some(a) = copy_args(c, subresource, row, depth) else {
        return E_INVALIDARG;
    };
    let rows = a.rows as usize;
    let row_bytes = a.row_bytes;
    let src_pitch = (row as usize).max(row_bytes);
    let dst_pitch = a.mip.pitch_bytes as usize;
    // SAFETY: the title's memory holds the whole subresource on both sides.
    unsafe {
        let dst = tiled.add(a.mip.offset as usize);
        for y in 0..rows {
            std::ptr::copy_nonoverlapping(
                linear.add(y * src_pitch),
                dst.add(y * dst_pitch),
                row_bytes,
            );
        }
    }
    crate::journal(
        "xg_xs",
        "computer[8]-copy-in",
        [a.mip.offset as usize, rows, row_bytes, subresource as usize],
    );
    S_OK
}

/// Slot `0x48` `(linear, plane, subresource, sample, tiled base, row pitch,
/// depth pitch)`: move the resource back out.
#[allow(clippy::too_many_arguments)]
extern "system" fn copy_from(
    this: This,
    linear: *mut u8,
    plane: u32,
    subresource: u32,
    _sample: u32,
    tiled: *const u8,
    row: u32,
    depth: u32,
) -> i32 {
    let c = computer(this);
    if linear.is_null() || tiled.is_null() || plane != 0 {
        return E_INVALIDARG;
    }
    let Some(a) = copy_args(c, subresource, row, depth) else {
        return E_INVALIDARG;
    };
    let rows = a.rows as usize;
    let row_bytes = a.row_bytes;
    let dst_pitch = (row as usize).max(row_bytes);
    let src_pitch = a.mip.pitch_bytes as usize;
    // SAFETY: the title's memory holds the whole subresource on both sides.
    unsafe {
        let src = tiled.add(a.mip.offset as usize);
        for y in 0..rows {
            std::ptr::copy_nonoverlapping(
                src.add(y * src_pitch),
                linear.add(y * dst_pitch),
                row_bytes,
            );
        }
    }
    S_OK
}

/// Slot `0x50`: the 64 KiB tile description. A linear resource has no tiles,
/// which the library itself reports as a failure for non-64 KiB modes.
extern "system" fn tiling(this: This) -> i32 {
    let c = computer(this);
    crate::journal(
        "xg_xs",
        "computer[10]-tiling",
        [c.layout.size as usize, 0, 0, 0],
    );
    E_FAIL
}

/// Every slot the title has not reached yet: logged, and failed rather than
/// claimed, so a later run shows exactly which one is needed.
macro_rules! unused {
    ($name:ident, $index:literal) => {
        extern "system" fn $name(this: This, a: usize, b: usize, c: usize) -> usize {
            crate::journal(
                "xg_xs",
                concat!("computer[", stringify!($index), "]-unused"),
                [this as usize, a, b, c],
            );
            0
        }
    };
}

unused!(slot03, 3);
unused!(slot04, 4);
unused!(slot05, 5);
unused!(slot07, 7);
unused!(slot11, 11);
unused!(slot12, 12);
unused!(slot13, 13);
unused!(slot14, 14);
unused!(slot15, 15);

type Stub = usize;

fn vtable() -> usize {
    static TABLE: std::sync::OnceLock<[usize; SLOTS]> = std::sync::OnceLock::new();
    let words = TABLE.get_or_init(|| {
        // Function addresses only; every slot has the same call shape as the
        // title uses (`this` plus up to three register arguments).
        [
            add_ref as usize,
            release as usize,
            layout as Stub,
            total_size as Stub,
            align_of as Stub,
            mip_offset as Stub,
            element_offset as Stub,
            slot07 as Stub,
            copy_into as Stub,
            copy_from as Stub,
            tiling as Stub,
            slot11 as Stub,
            slot12 as Stub,
            slot13 as Stub,
            slot14 as Stub,
            slot15 as Stub,
        ]
    });
    words.as_ptr() as usize
}

/// `HRESULT XGCreateTextureComputer(const D3D12_RESOURCE_DESC*, Computer**)`.
pub unsafe fn create(desc: usize, out: usize) -> i32 {
    if out == 0 {
        return E_INVALIDARG;
    }
    let desc = if desc == 0 {
        ResourceDesc::default()
    } else {
        // SAFETY: the title passes a description it owns for the call.
        unsafe { *(desc as *const ResourceDesc) }
    };
    let Some(layout) = compute(&desc) else {
        crate::journal(
            "xg_xs",
            "XGCreateTextureComputer-bad",
            [
                desc.dimension as usize,
                desc.width as usize,
                desc.height as usize,
                desc.format as usize,
            ],
        );
        return E_INVALIDARG;
    };
    crate::journal(
        "xg_xs",
        "XGCreateTextureComputer-desc",
        [
            desc.width as usize,
            desc.height as usize,
            desc.format as usize,
            desc.layout as usize,
        ],
    );
    crate::journal(
        "xg_xs",
        "XGCreateTextureComputer-layout",
        [
            layout.size as usize,
            layout.alignment as usize,
            layout.mips as usize,
            layout.mip[0].pitch_bytes as usize,
        ],
    );
    let computer = Box::new(Computer {
        vtable: vtable(),
        refs: AtomicU32::new(1),
        desc,
        layout,
    });
    // SAFETY: the title passes room for the pointer it asked to receive.
    unsafe { *(out as *mut usize) = Box::into_raw(computer) as usize };
    S_OK
}
