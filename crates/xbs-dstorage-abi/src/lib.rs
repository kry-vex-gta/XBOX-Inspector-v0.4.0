//! Xbox (GDK) and desktop DirectStorage ABIs, side by side, and the one
//! adapter that turns an Xbox request into a desktop request.
//!
//! The two APIs share method names but not memory layouts. Handing an Xbox
//! structure to the desktop runtime is what ended earlier launches inside
//! `dstoragecore.dll` with `0x80070057` or `STATUS_STACK_BUFFER_OVERRUN`:
//!
//! * the desktop `DSTORAGE_REQUEST` is 104 bytes (16-byte options, a 24-byte
//!   source union, a 40-byte destination union), the Xbox one is 72 bytes;
//! * desktop `DSTORAGE_QUEUE_INFO` is 40 bytes, the Xbox one 32 — a desktop
//!   `Query` into the title's buffer writes 8 bytes past it;
//! * desktop `DSTORAGE_ERROR_RECORD` is 704 bytes, the Xbox one 656.
//!
//! Layout sources (offsets are asserted at compile time below):
//! * Xbox: `work/upstream/mandy/runtime/shims/dstorage_xs_abi.h` (pinned
//!   mandy `a917c54d`), which follows the public GDK reference;
//! * desktop: `work/dstorage.h` (DirectStorage 1.x public header).
//!
//! Everything here is plain data and pure functions, so it is unit-tested
//! without a DirectStorage runtime, a GPU or the title.

use std::mem::{offset_of, size_of};

// ---------------------------------------------------------------------------
// Xbox request options (DSTORAGE_REQUEST_OPTIONS, one 64-bit word)
// ---------------------------------------------------------------------------

/// Bit positions of the Xbox options word (MSVC allocates bit-fields from bit 0).
pub mod options {
    pub const ZLIB: u64 = 1 << 0;
    pub const BCPACK_SHIFT: u32 = 1;
    pub const BCPACK_MASK: u64 = 0xF << BCPACK_SHIFT;
    pub const SWIZZLE_SHIFT: u32 = 5;
    pub const SWIZZLE_MASK: u64 = 0xFFFF << SWIZZLE_SHIFT;
    pub const DESTINATION_PAGES: u64 = 1 << 21;
    pub const SOURCE_MEMORY: u64 = 1 << 22;
    pub const SOURCE_PAGES: u64 = 1 << 23;
    pub const RESERVED_MASK: u64 = !((1u64 << 24) - 1);

    pub const fn bcpack(o: u64) -> u64 {
        (o & BCPACK_MASK) >> BCPACK_SHIFT
    }
    pub const fn swizzle(o: u64) -> u64 {
        (o & SWIZZLE_MASK) >> SWIZZLE_SHIFT
    }
}

/// `DSTORAGE_MAX_REQUEST_SIZE` (source + destination), shared by both APIs.
pub const MAX_REQUEST_BYTES: u64 = 1 << 30;
/// `DSTORAGE_MIN_QUEUE_CAPACITY` / `DSTORAGE_MAX_QUEUE_CAPACITY`.
pub const MIN_QUEUE_CAPACITY: u16 = 0x80;
pub const MAX_QUEUE_CAPACITY: u16 = 0x2000;
pub const REQUEST_MAX_NAME: usize = 64;
pub const MAX_PATH: usize = 260;

// HRESULTs (FACILITY_GAME, desktop dstorageerr.h values; the GDK uses the same).
pub const S_OK: i32 = 0;
pub const E_INVALIDARG: i32 = 0x8007_0057u32 as i32;
pub const E_NOTIMPL: i32 = 0x8000_4001u32 as i32;
pub const E_DSTORAGE_INVALID_QUEUE_CAPACITY: i32 = 0x8924_0003u32 as i32;
pub const E_DSTORAGE_REQUEST_TOO_LARGE: i32 = 0x8924_0008u32 as i32;
pub const E_DSTORAGE_RESERVED_FIELDS: i32 = 0x8924_000Cu32 as i32;
pub const E_DSTORAGE_INVALID_BCPACK_MODE: i32 = 0x8924_000Du32 as i32;
pub const E_DSTORAGE_INVALID_SWIZZLE_MODE: i32 = 0x8924_000Eu32 as i32;
pub const E_DSTORAGE_INVALID_DESTINATION_SIZE: i32 = 0x8924_000Fu32 as i32;
pub const E_DSTORAGE_INVALID_QUEUE_PRIORITY: i32 = 0x8924_0013u32 as i32;
pub const E_DSTORAGE_INVALID_FILE_HANDLE: i32 = 0x8924_0017u32 as i32;
pub const E_DSTORAGE_INVALID_SOURCE_TYPE: i32 = 0x8924_001Bu32 as i32;
pub const E_DSTORAGE_INVALID_INTERMEDIATE_SIZE: i32 = 0x8924_001Cu32 as i32;
pub const E_DSTORAGE_DECOMPRESSION_ERROR: i32 = 0x8924_0030u32 as i32;
pub const E_DSTORAGE_ZLIB_BAD_HEADER: i32 = 0x8924_0031u32 as i32;
pub const E_DSTORAGE_ZLIB_BAD_DATA: i32 = 0x8924_0032u32 as i32;
pub const E_DSTORAGE_ZLIB_PARITY_FAIL: i32 = 0x8924_0033u32 as i32;

// ---------------------------------------------------------------------------
// Xbox structures
// ---------------------------------------------------------------------------

/// Xbox `DSTORAGE_REQUEST` (72 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XboxRequest {
    pub options: u64,
    /// `Destination`, or `DestinationPageArray` when `DESTINATION_PAGES` is set.
    pub destination: usize,
    pub destination_page_offset: u16,
    pub _destination_padding: [u8; 6],
    pub destination_size: u32,
    /// `File` (an `IDStorageFileX*`), `Source`, or `SourcePageArray`.
    pub source: usize,
    /// `FileOffset`, or `SourcePageOffset` (low 16 bits) for page sources.
    pub source_offset: u64,
    pub source_size: u32,
    pub intermediate_size: u32,
    pub cancellation_tag: u64,
    pub name: usize,
}
const _: () = {
    assert!(size_of::<XboxRequest>() == 72);
    assert!(offset_of!(XboxRequest, destination) == 8);
    assert!(offset_of!(XboxRequest, destination_page_offset) == 16);
    assert!(offset_of!(XboxRequest, destination_size) == 24);
    assert!(offset_of!(XboxRequest, source) == 32);
    assert!(offset_of!(XboxRequest, source_offset) == 40);
    assert!(offset_of!(XboxRequest, source_size) == 48);
    assert!(offset_of!(XboxRequest, intermediate_size) == 52);
    assert!(offset_of!(XboxRequest, cancellation_tag) == 56);
    assert!(offset_of!(XboxRequest, name) == 64);
};

/// Xbox `DSTORAGE_QUEUE_DESC` (24 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XboxQueueDesc {
    pub source_type: u64,
    pub capacity: u16,
    pub priority: i8,
    pub _padding: [u8; 5],
    pub name: usize,
}
const _: () = {
    assert!(size_of::<XboxQueueDesc>() == 24);
    assert!(offset_of!(XboxQueueDesc, capacity) == 8);
    assert!(offset_of!(XboxQueueDesc, priority) == 10);
    assert!(offset_of!(XboxQueueDesc, name) == 16);
};

/// Xbox `DSTORAGE_QUEUE_DESC1` (32 bytes): `DESC` + queue options.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XboxQueueDesc1 {
    pub desc: XboxQueueDesc,
    /// `DSTORAGE_QUEUE_OPTIONS`: bit 0 `AutoSubmitDisabled`.
    pub options: u64,
}
const _: () = {
    assert!(size_of::<XboxQueueDesc1>() == 32);
    assert!(offset_of!(XboxQueueDesc1, options) == 24);
};

/// Xbox `DSTORAGE_QUEUE_INFO` (32 bytes).
pub const XBOX_QUEUE_INFO_SIZE: usize = 32;
/// Xbox `DSTORAGE_QUEUE_INFO1` (40 bytes).
pub const XBOX_QUEUE_INFO1_SIZE: usize = 40;
/// Xbox `DSTORAGE_ERROR_RECORD` (656 bytes).
pub const XBOX_ERROR_RECORD_SIZE: usize = 656;

/// Byte offsets inside the Xbox `DSTORAGE_ERROR_RECORD`.
pub mod xbox_error {
    pub const FAILURE_COUNT: usize = 0;
    pub const HRESULT: usize = 8;
    pub const COMMAND_TYPE: usize = 12;
    // Request failure (`DSTORAGE_ERROR_REQUEST` at +16)
    pub const REQ_OPTIONS: usize = 16;
    pub const REQ_DESTINATION: usize = 24;
    pub const REQ_DESTINATION_SIZE: usize = 32;
    pub const REQ_FILENAME: usize = 36;
    pub const REQ_FILE_OFFSET: usize = 560;
    pub const REQ_SOURCE: usize = 568;
    pub const REQ_SOURCE_SIZE: usize = 576;
    pub const REQ_CANCELLATION_TAG: usize = 584;
    pub const REQ_NAME: usize = 592;
    // Status / signal failures share the union at +16.
    pub const UNION: usize = 16;
}

// ---------------------------------------------------------------------------
// Desktop structures
// ---------------------------------------------------------------------------

/// Desktop `DSTORAGE_REQUEST_DESTINATION_TYPE` values used by the adapter.
pub const DESKTOP_DESTINATION_MEMORY: u64 = 0;
/// Desktop `DSTORAGE_REQUEST_SOURCE_TYPE`.
pub const SOURCE_FILE: u64 = 0;
pub const SOURCE_MEMORY: u64 = 1;

/// Desktop `DSTORAGE_REQUEST` (104 bytes).
///
/// `options_lo` holds `CompressionFormat` in its low byte (the next seven
/// bytes are `Reserved1`); `options_hi` holds `SourceType` (bit 0),
/// `DestinationType` (bits 1..8) and 48 reserved bits.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DesktopRequest {
    pub options_lo: u64,
    pub options_hi: u64,
    /// `DSTORAGE_SOURCE`: `File{IDStorageFile*, Offset, Size}` or
    /// `Memory{Source, Size}` (24 bytes).
    pub source: [u64; 3],
    /// `DSTORAGE_DESTINATION`: largest members (`TEXTURE_REGION`, `TILES`)
    /// are 40 bytes.
    pub destination: [u64; 5],
    pub uncompressed_size: u32,
    pub _padding: u32,
    pub cancellation_tag: u64,
    pub name: usize,
}
const _: () = {
    assert!(size_of::<DesktopRequest>() == 104);
    assert!(offset_of!(DesktopRequest, source) == 16);
    assert!(offset_of!(DesktopRequest, destination) == 40);
    assert!(offset_of!(DesktopRequest, uncompressed_size) == 80);
    assert!(offset_of!(DesktopRequest, cancellation_tag) == 88);
    assert!(offset_of!(DesktopRequest, name) == 96);
};

impl DesktopRequest {
    pub fn source_type(&self) -> u64 {
        self.options_hi & 1
    }
    pub fn destination_type(&self) -> u64 {
        (self.options_hi >> 1) & 0x7F
    }
}

/// Desktop `DSTORAGE_REQUEST_OPTIONS` (16 bytes): `CompressionFormat:8`,
/// `Reserved1[7]`, then `SourceType:1`, `DestinationType:7`, `Reserved:48`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DesktopRequestOptions {
    pub lo: u64,
    pub hi: u64,
}
const _: () = {
    assert!(size_of::<DesktopRequestOptions>() == 16);
    assert!(std::mem::align_of::<DesktopRequestOptions>() == 8);
    assert!(offset_of!(DesktopRequestOptions, hi) == 8);
    // The first two words of the desktop request are exactly this struct.
    assert!(offset_of!(DesktopRequest, options_lo) == 0);
    assert!(offset_of!(DesktopRequest, options_hi) == 8);
    // Alignment of every structure the proxies copy.
    assert!(std::mem::align_of::<XboxRequest>() == 8);
    assert!(std::mem::align_of::<DesktopRequest>() == 8);
    assert!(std::mem::align_of::<XboxQueueDesc>() == 8);
    assert!(std::mem::align_of::<XboxQueueDesc1>() == 8);
    // The Xbox options word is one u64.
    assert!(size_of::<u64>() == 8);
};

/// Desktop `DSTORAGE_QUEUE_DESC` (32 bytes): the Xbox prefix + `ID3D12Device*`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DesktopQueueDesc {
    pub source_type: u64,
    pub capacity: u16,
    pub priority: i8,
    pub _padding: [u8; 5],
    pub name: usize,
    pub device: usize,
}
const _: () = {
    assert!(size_of::<DesktopQueueDesc>() == 32);
    assert!(offset_of!(DesktopQueueDesc, capacity) == 8);
    assert!(offset_of!(DesktopQueueDesc, priority) == 10);
    assert!(offset_of!(DesktopQueueDesc, name) == 16);
    assert!(offset_of!(DesktopQueueDesc, device) == 24);
};

/// Desktop `DSTORAGE_QUEUE_INFO` (40 bytes).
pub const DESKTOP_QUEUE_INFO_SIZE: usize = 40;
/// Desktop `DSTORAGE_ERROR_RECORD` (704 bytes).
pub const DESKTOP_ERROR_RECORD_SIZE: usize = 704;

/// Byte offsets inside the desktop `DSTORAGE_ERROR_RECORD`.
pub mod desktop_error {
    pub const FAILURE_COUNT: usize = 0;
    pub const HRESULT: usize = 8;
    pub const COMMAND_TYPE: usize = 12;
    pub const UNION: usize = 16;
    pub const REQ_FILENAME: usize = 16;
    pub const REQ_NAME: usize = 16 + 520;
    pub const REQ_REQUEST: usize = 16 + 520 + 64;
}
const _: () =
    assert!(desktop_error::REQ_REQUEST + size_of::<DesktopRequest>() == DESKTOP_ERROR_RECORD_SIZE);

// ---------------------------------------------------------------------------
// Queue descriptor validation and translation
// ---------------------------------------------------------------------------

/// Validate an Xbox queue descriptor and build the desktop one. The device
/// is null: the adapter only creates memory-destination queues, which is the
/// desktop contract for a null device.
pub fn adapt_queue_desc(desc: &XboxQueueDesc) -> Result<DesktopQueueDesc, i32> {
    if desc.source_type > SOURCE_MEMORY {
        return Err(E_DSTORAGE_INVALID_SOURCE_TYPE);
    }
    if !(MIN_QUEUE_CAPACITY..=MAX_QUEUE_CAPACITY).contains(&desc.capacity) {
        return Err(E_DSTORAGE_INVALID_QUEUE_CAPACITY);
    }
    if !(-1..=2).contains(&desc.priority) {
        return Err(E_DSTORAGE_INVALID_QUEUE_PRIORITY);
    }
    Ok(DesktopQueueDesc {
        source_type: desc.source_type,
        capacity: desc.capacity,
        priority: desc.priority,
        _padding: [0; 5],
        name: desc.name,
        device: 0,
    })
}

/// Fill an Xbox `DSTORAGE_QUEUE_INFO` (32 bytes) from a desktop one (40 bytes).
/// The 24-byte descriptor prefix is shared; the desktop `Device` pointer is
/// dropped and the two counters move from +32 to +24.
pub fn translate_queue_info(desktop: &[u8; DESKTOP_QUEUE_INFO_SIZE]) -> [u8; XBOX_QUEUE_INFO_SIZE] {
    let mut xbox = [0u8; XBOX_QUEUE_INFO_SIZE];
    xbox[..24].copy_from_slice(&desktop[..24]);
    xbox[24..28].copy_from_slice(&desktop[32..36]);
    xbox
}

/// Fill an Xbox `DSTORAGE_QUEUE_INFO1` (40 bytes): descriptor prefix, the
/// queue options the title created the queue with at +24, counters at +32.
pub fn translate_queue_info1(
    desktop: &[u8; DESKTOP_QUEUE_INFO_SIZE],
    queue_options: u64,
) -> [u8; XBOX_QUEUE_INFO1_SIZE] {
    let mut xbox = [0u8; XBOX_QUEUE_INFO1_SIZE];
    xbox[..24].copy_from_slice(&desktop[..24]);
    xbox[24..32].copy_from_slice(&queue_options.to_le_bytes());
    xbox[32..36].copy_from_slice(&desktop[32..36]);
    xbox
}

/// Translate a desktop error record (704 bytes) into the Xbox layout (656
/// bytes). `original_options` is the Xbox options word of the failed request
/// when the adapter still knows it (the desktop record cannot carry it).
pub fn translate_error_record(
    desktop: &[u8; DESKTOP_ERROR_RECORD_SIZE],
    original_options: Option<u64>,
) -> [u8; XBOX_ERROR_RECORD_SIZE] {
    use desktop_error as d;
    use xbox_error as x;
    let mut out = [0u8; XBOX_ERROR_RECORD_SIZE];
    out[x::FAILURE_COUNT..x::FAILURE_COUNT + 4]
        .copy_from_slice(&desktop[d::FAILURE_COUNT..d::FAILURE_COUNT + 4]);
    out[x::HRESULT..x::HRESULT + 8].copy_from_slice(&desktop[d::HRESULT..d::HRESULT + 8]);
    let command = i32::from_le_bytes(
        desktop[d::COMMAND_TYPE..d::COMMAND_TYPE + 4]
            .try_into()
            .unwrap(),
    );
    if command == 0 {
        let req = &desktop[d::REQ_REQUEST..d::REQ_REQUEST + size_of::<DesktopRequest>()];
        let word = |o: usize| u64::from_le_bytes(req[o..o + 8].try_into().unwrap());
        let source_memory = word(8) & 1 == SOURCE_MEMORY;
        let options = original_options.unwrap_or(if source_memory {
            options::SOURCE_MEMORY
        } else {
            0
        });
        out[x::REQ_OPTIONS..x::REQ_OPTIONS + 8].copy_from_slice(&options.to_le_bytes());
        // Memory destination: {Buffer, Size}.
        out[x::REQ_DESTINATION..x::REQ_DESTINATION + 8].copy_from_slice(&req[40..48]);
        out[x::REQ_DESTINATION_SIZE..x::REQ_DESTINATION_SIZE + 4].copy_from_slice(&req[48..52]);
        out[x::REQ_FILENAME..x::REQ_FILENAME + 520]
            .copy_from_slice(&desktop[d::REQ_FILENAME..d::REQ_FILENAME + 520]);
        if source_memory {
            out[x::REQ_SOURCE..x::REQ_SOURCE + 8].copy_from_slice(&req[16..24]);
            out[x::REQ_SOURCE_SIZE..x::REQ_SOURCE_SIZE + 4].copy_from_slice(&req[24..28]);
        } else {
            out[x::REQ_SOURCE..x::REQ_SOURCE + 8].copy_from_slice(&req[16..24]);
            out[x::REQ_FILE_OFFSET..x::REQ_FILE_OFFSET + 8].copy_from_slice(&req[24..32]);
            out[x::REQ_SOURCE_SIZE..x::REQ_SOURCE_SIZE + 4].copy_from_slice(&req[32..36]);
        }
        out[x::REQ_CANCELLATION_TAG..x::REQ_CANCELLATION_TAG + 8].copy_from_slice(&req[88..96]);
        out[x::REQ_NAME..x::REQ_NAME + REQUEST_MAX_NAME]
            .copy_from_slice(&desktop[d::REQ_NAME..d::REQ_NAME + REQUEST_MAX_NAME]);
    } else {
        // Status {array*, index} / signal {fence*, value} / event {handle}.
        out[x::UNION..x::UNION + 16].copy_from_slice(&desktop[d::UNION..d::UNION + 16]);
    }
    out
}

// ---------------------------------------------------------------------------
// Request adaptation
// ---------------------------------------------------------------------------

/// Diagnostic class of a request the adapter does not forward.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalClass {
    /// The request needs a console feature the host does not have.
    UnsupportedPlatformFeature,
    /// The request is malformed or uses a codec the host cannot honour.
    StorageFailure,
}

impl RefusalClass {
    pub const fn code(self) -> &'static str {
        match self {
            Self::UnsupportedPlatformFeature => "unsupported_platform_feature",
            Self::StorageFailure => "storage_failure",
        }
    }
}

/// Why a request is not forwarded to the desktop queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub class: RefusalClass,
    pub reason: &'static str,
    pub hresult: i32,
}

/// What the adapter decided for one Xbox request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adapted {
    /// Uncompressed memory/file request: forward this desktop request.
    Forward(DesktopRequest),
    /// RFC 1950 zlib request: the adapter decodes it itself (see `inflate`).
    DecodeZlib,
    /// Not forwarded; the queue records the failure.
    Refused(Refusal),
}

const fn refuse(class: RefusalClass, reason: &'static str, hresult: i32) -> Adapted {
    Adapted::Refused(Refusal {
        class,
        reason,
        hresult,
    })
}

/// Decide how one Xbox request is executed.
///
/// `resolve_file` maps the title's `IDStorageFileX*` (the adapter's own file
/// proxy) to the desktop `IDStorageFile*` it wraps; any other pointer is
/// refused rather than handed to the desktop runtime.
pub fn adapt_request(
    request: &XboxRequest,
    resolve_file: impl Fn(usize) -> Option<usize>,
    staging_budget: u32,
) -> Adapted {
    use RefusalClass::*;
    let o = request.options;
    if o & options::RESERVED_MASK != 0 {
        return refuse(
            StorageFailure,
            "reserved_option_bits",
            E_DSTORAGE_RESERVED_FIELDS,
        );
    }
    if o & options::DESTINATION_PAGES != 0 {
        return refuse(
            UnsupportedPlatformFeature,
            "destination_physical_pages",
            E_NOTIMPL,
        );
    }
    if o & options::SOURCE_PAGES != 0 {
        return refuse(
            UnsupportedPlatformFeature,
            "source_physical_pages",
            E_NOTIMPL,
        );
    }
    if options::swizzle(o) != 0 {
        if options::swizzle(o) > 4 {
            return refuse(
                StorageFailure,
                "invalid_swizzle_mode",
                E_DSTORAGE_INVALID_SWIZZLE_MODE,
            );
        }
        return refuse(
            UnsupportedPlatformFeature,
            "texture_swizzle_mode",
            E_NOTIMPL,
        );
    }
    if options::bcpack(o) != 0 {
        if options::bcpack(o) > 7 {
            return refuse(
                StorageFailure,
                "invalid_bcpack_mode",
                E_DSTORAGE_INVALID_BCPACK_MODE,
            );
        }
        return refuse(StorageFailure, "bcpack_codec_unavailable", E_NOTIMPL);
    }
    if request.destination == 0 || request.destination_size == 0 {
        return refuse(
            StorageFailure,
            "invalid_destination",
            E_DSTORAGE_INVALID_DESTINATION_SIZE,
        );
    }
    if request.source_size == 0 {
        return refuse(StorageFailure, "empty_source", E_INVALIDARG);
    }
    if u64::from(request.source_size) + u64::from(request.destination_size) > MAX_REQUEST_BYTES {
        return refuse(
            StorageFailure,
            "request_too_large",
            E_DSTORAGE_REQUEST_TOO_LARGE,
        );
    }
    if request
        .destination
        .checked_add(request.destination_size as usize)
        .is_none()
    {
        return refuse(StorageFailure, "destination_range_overflow", E_INVALIDARG);
    }
    let zlib = o & options::ZLIB != 0;
    if !zlib && request.intermediate_size != 0 {
        return refuse(
            StorageFailure,
            "intermediate_size_without_codec",
            E_DSTORAGE_INVALID_INTERMEDIATE_SIZE,
        );
    }
    let memory = o & options::SOURCE_MEMORY != 0;
    if memory && request.source == 0 {
        return refuse(StorageFailure, "null_memory_source", E_INVALIDARG);
    }
    if memory
        && request
            .source
            .checked_add(request.source_size as usize)
            .is_none()
    {
        return refuse(StorageFailure, "source_range_overflow", E_INVALIDARG);
    }
    if !memory
        && request
            .source_offset
            .checked_add(u64::from(request.source_size))
            .is_none()
    {
        return refuse(StorageFailure, "file_offset_overflow", E_INVALIDARG);
    }
    // File reads go through the host staging buffer: a request larger than
    // the buffer the title configured is refused, not split behind its back.
    if !memory
        && (request.source_size > staging_budget || request.destination_size > staging_budget)
    {
        return refuse(
            StorageFailure,
            "exceeds_staging_buffer",
            E_DSTORAGE_REQUEST_TOO_LARGE,
        );
    }
    let file = if memory {
        0
    } else {
        match resolve_file(request.source) {
            Some(file) if file != 0 => file,
            _ => {
                return refuse(
                    StorageFailure,
                    "unknown_file_object",
                    E_DSTORAGE_INVALID_FILE_HANDLE,
                )
            }
        }
    };
    if zlib {
        return Adapted::DecodeZlib;
    }
    if request.destination_size != request.source_size {
        return refuse(
            StorageFailure,
            "uncompressed_size_mismatch",
            E_DSTORAGE_INVALID_DESTINATION_SIZE,
        );
    }
    let mut desktop = DesktopRequest {
        options_lo: 0, // CompressionFormat NONE
        options_hi: (if memory { SOURCE_MEMORY } else { SOURCE_FILE })
            | (DESKTOP_DESTINATION_MEMORY << 1),
        cancellation_tag: request.cancellation_tag,
        name: request.name,
        ..DesktopRequest::default()
    };
    if memory {
        desktop.source = [request.source as u64, u64::from(request.source_size), 0];
    } else {
        desktop.source = [
            file as u64,
            request.source_offset,
            u64::from(request.source_size),
        ];
    }
    desktop.destination = [
        request.destination as u64,
        u64::from(request.destination_size),
        0,
        0,
        0,
    ];
    Adapted::Forward(desktop)
}

/// Default staging buffer of the desktop runtime (32 MiB) until the title
/// calls `SetStagingBufferSize`.
pub const DEFAULT_STAGING_BUFFER: u32 = 32 << 20;

/// Decode an Xbox zlib payload (RFC 1950) into exactly `destination_size`
/// bytes, with every bound checked:
/// * header (method 8, FCHECK, no preset dictionary);
/// * output capped at `destination_size` (no allocation beyond it), and an
///   output that would be larger is an error, not a truncation;
/// * a stream that ends early (truncated) or decodes to fewer bytes;
/// * trailing bytes after the Adler-32 trailer;
/// * the Adler-32 trailer itself.
///
/// Errors map to the DirectStorage zlib HRESULTs; nothing is returned on
/// failure, so a caller never writes a partial result.
pub fn inflate(source: &[u8], destination_size: usize) -> Result<Vec<u8>, i32> {
    use miniz_oxide::inflate::core::{decompress, inflate_flags, DecompressorOxide};
    use miniz_oxide::inflate::TINFLStatus;
    if destination_size as u64 > MAX_REQUEST_BYTES {
        return Err(E_DSTORAGE_REQUEST_TOO_LARGE);
    }
    if source.len() < 6 {
        return Err(E_DSTORAGE_ZLIB_BAD_HEADER);
    }
    let cmf = source[0];
    let flg = source[1];
    if cmf & 0x0F != 8 || (u16::from(cmf) << 8 | u16::from(flg)) % 31 != 0 || flg & 0x20 != 0 {
        return Err(E_DSTORAGE_ZLIB_BAD_HEADER);
    }
    let mut out = vec![0u8; destination_size];
    let mut state = DecompressorOxide::new();
    let flags = inflate_flags::TINFL_FLAG_PARSE_ZLIB_HEADER
        | inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF
        | inflate_flags::TINFL_FLAG_COMPUTE_ADLER32;
    let (status, consumed, written) = decompress(&mut state, source, &mut out, 0, flags);
    match status {
        TINFLStatus::Done => {
            if consumed != source.len() {
                return Err(E_DSTORAGE_DECOMPRESSION_ERROR); // trailing bytes
            }
            if written != destination_size {
                return Err(E_DSTORAGE_DECOMPRESSION_ERROR); // short output
            }
            Ok(out)
        }
        // The stream wants to produce more than the destination holds.
        TINFLStatus::HasMoreOutput => Err(E_DSTORAGE_DECOMPRESSION_ERROR),
        TINFLStatus::Adler32Mismatch => Err(E_DSTORAGE_ZLIB_PARITY_FAIL),
        // Truncated input or corrupt data.
        _ => Err(E_DSTORAGE_ZLIB_BAD_DATA),
    }
}

/// Copy a NUL-terminated name into a fixed field, truncating like the runtime.
pub fn copy_name(name: &[u8], field: &mut [u8]) {
    let n = name
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(name.len())
        .min(field.len().saturating_sub(1));
    field[..n].copy_from_slice(&name[..n]);
    for b in &mut field[n..] {
        *b = 0;
    }
}

// ---------------------------------------------------------------------------
// Interface IDs
// ---------------------------------------------------------------------------

/// `IDStorageFactoryX` as the title passes it to `DStorageGetFactory`, in
/// memory order. Read off the title's own call (shim journal words
/// `62959d11 4884d45f 86f7a3a0 ae43a22e`), i.e. the GUID
/// `62959d11-d45f-4884-a0a3-f7862ea243ae`.
pub const IID_CONSOLE_FACTORY: [u8; 16] = [
    0x11, 0x9d, 0x95, 0x62, 0x5f, 0xd4, 0x84, 0x48, 0xa0, 0xa3, 0xf7, 0x86, 0x2e, 0xa2, 0x43, 0xae,
];

/// The four little-endian words of an IID, as the shim journals them.
pub fn guid_words(iid: &[u8; 16]) -> [u32; 4] {
    let mut words = [0u32; 4];
    for (i, w) in words.iter_mut().enumerate() {
        *w = u32::from_le_bytes([iid[i * 4], iid[i * 4 + 1], iid[i * 4 + 2], iid[i * 4 + 3]]);
    }
    words
}

// ---------------------------------------------------------------------------
// Runtime self-test (used by `Inspector.exe abi-selftest`)
// ---------------------------------------------------------------------------

/// One named check of the ABI self-test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Check {
    pub name: &'static str,
    pub passed: bool,
}

/// Re-run, inside the delivered binary, the layout and adapter facts the
/// unit tests prove: sizes and offsets of both ABIs, the request adapter's
/// verdicts, the info/record translations and the bounded zlib decoder.
pub fn selftest() -> Vec<Check> {
    let mut checks = Vec::new();
    let mut check = |name: &'static str, passed: bool| checks.push(Check { name, passed });

    check("xbox_request_72", size_of::<XboxRequest>() == 72);
    check(
        "xbox_request_name_at_64",
        offset_of!(XboxRequest, name) == 64,
    );
    check("desktop_request_104", size_of::<DesktopRequest>() == 104);
    check(
        "desktop_request_name_at_96",
        offset_of!(DesktopRequest, name) == 96,
    );
    check(
        "desktop_options_16",
        size_of::<DesktopRequestOptions>() == 16,
    );
    check("xbox_queue_desc_24", size_of::<XboxQueueDesc>() == 24);
    check("xbox_queue_desc1_32", size_of::<XboxQueueDesc1>() == 32);
    check("desktop_queue_desc_32", size_of::<DesktopQueueDesc>() == 32);
    check(
        "queue_info_sizes_32_40",
        XBOX_QUEUE_INFO_SIZE == 32 && DESKTOP_QUEUE_INFO_SIZE == 40,
    );
    check(
        "error_record_sizes_656_704",
        XBOX_ERROR_RECORD_SIZE == 656 && DESKTOP_ERROR_RECORD_SIZE == 704,
    );
    check(
        "console_factory_iid_matches_title",
        guid_words(&IID_CONSOLE_FACTORY) == [0x6295_9d11, 0x4884_d45f, 0x86f7_a3a0, 0xae43_a22e],
    );

    let file = XboxRequest {
        destination: 0x1000_0000,
        destination_size: 0x1000,
        source: 0xAA00,
        source_offset: 0x40,
        source_size: 0x1000,
        ..XboxRequest::default()
    };
    let resolve = |p: usize| (p == 0xAA00).then_some(0xDE5C);
    check(
        "file_request_forwarded_with_desktop_file",
        matches!(adapt_request(&file, resolve, DEFAULT_STAGING_BUFFER), Adapted::Forward(d) if d.source[0] == 0xDE5C),
    );
    check(
        "foreign_file_pointer_refused",
        matches!(
            adapt_request(&file, |_| None, DEFAULT_STAGING_BUFFER),
            Adapted::Refused(_)
        ),
    );
    let pages = XboxRequest {
        options: options::DESTINATION_PAGES,
        ..file
    };
    check(
        "physical_pages_unsupported",
        matches!(
            adapt_request(&pages, resolve, DEFAULT_STAGING_BUFFER),
            Adapted::Refused(Refusal {
                class: RefusalClass::UnsupportedPlatformFeature,
                ..
            })
        ),
    );
    let bcpack = XboxRequest {
        options: 1 << options::BCPACK_SHIFT,
        ..file
    };
    check(
        "bcpack_refused",
        matches!(
            adapt_request(&bcpack, resolve, DEFAULT_STAGING_BUFFER),
            Adapted::Refused(_)
        ),
    );
    let swizzle = XboxRequest {
        options: 1 << options::SWIZZLE_SHIFT,
        ..file
    };
    check(
        "swizzle_refused",
        matches!(
            adapt_request(&swizzle, resolve, DEFAULT_STAGING_BUFFER),
            Adapted::Refused(_)
        ),
    );
    check(
        "queue_capacity_validated",
        adapt_queue_desc(&XboxQueueDesc {
            capacity: 1,
            ..XboxQueueDesc::default()
        })
        .is_err(),
    );
    let info = translate_queue_info(&[0xAB; DESKTOP_QUEUE_INFO_SIZE]);
    check(
        "queue_info_translated_to_32",
        info.len() == XBOX_QUEUE_INFO_SIZE,
    );

    // zlib("hello") at level 6, with its Adler-32 trailer.
    const HELLO: [u8; 13] = [
        0x78, 0x9c, 0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x07, 0x00, 0x06, 0x2c, 0x02, 0x15,
    ];
    check(
        "zlib_roundtrip",
        inflate(&HELLO, 5).as_deref() == Ok(b"hello".as_slice()),
    );
    let mut bad = HELLO;
    bad[12] ^= 0xFF;
    check(
        "zlib_adler_checked",
        inflate(&bad, 5) == Err(E_DSTORAGE_ZLIB_PARITY_FAIL),
    );
    check("zlib_oversize_rejected", inflate(&HELLO, 4).is_err());
    let mut trailing = HELLO.to_vec();
    trailing.push(0);
    check("zlib_trailing_rejected", inflate(&trailing, 5).is_err());
    check("zlib_truncated_rejected", inflate(&HELLO[..10], 5).is_err());
    checks
}

// ---------------------------------------------------------------------------
// Interface vtable orders (slot numbers), shared by proxies and tests
// ---------------------------------------------------------------------------

/// Xbox `IDStorageQueueX2` slot order (IUnknown, X, X1 `EnqueueSetEvent`, X2 `Query1`).
pub mod queue_slots {
    pub const QUERY_INTERFACE: usize = 0;
    pub const ADD_REF: usize = 1;
    pub const RELEASE: usize = 2;
    pub const ENQUEUE_REQUEST: usize = 3;
    pub const ENQUEUE_STATUS: usize = 4;
    pub const ENQUEUE_SIGNAL: usize = 5;
    pub const SUBMIT: usize = 6;
    pub const CANCEL_REQUESTS_WITH_TAG: usize = 7;
    pub const CLOSE: usize = 8;
    pub const GET_ERROR_EVENT: usize = 9;
    pub const RETRIEVE_ERROR_RECORD: usize = 10;
    pub const QUERY: usize = 11;
    pub const ENQUEUE_SET_EVENT: usize = 12;
    pub const QUERY1: usize = 13;
    pub const COUNT: usize = 14;
}

/// Xbox `IDStorageFileX`: `Close`, `GetHandle` (desktop slot 4 is
/// `GetFileInformation`, which must never be read as a HANDLE).
pub mod file_slots {
    pub const CLOSE: usize = 3;
    pub const GET_HANDLE: usize = 4;
    pub const COUNT: usize = 5;
}

/// Xbox `IDStorageStatusArrayX`: `IsComplete`, `GetHResult` (same as desktop).
pub mod status_slots {
    pub const IS_COMPLETE: usize = 3;
    pub const GET_HRESULT: usize = 4;
    pub const COUNT: usize = 5;
}

/// Xbox `IDStorageFactoryX2` slot order.
pub mod factory_slots {
    pub const CREATE_QUEUE: usize = 3;
    pub const OPEN_FILE: usize = 4;
    pub const CREATE_STATUS_ARRAY: usize = 5;
    pub const SET_CPU_AFFINITY: usize = 6;
    pub const SET_DEBUG_FLAGS: usize = 7;
    pub const SET_STAGING_BUFFER_SIZE: usize = 8;
    pub const GET_STATS: usize = 9;
    pub const CREATE_QUEUE1: usize = 10;
}

/// Desktop `IDStorageFactory` slots the adapter forwards to.
pub mod desktop_factory_slots {
    pub const CREATE_QUEUE: usize = 3;
    pub const OPEN_FILE: usize = 4;
    pub const CREATE_STATUS_ARRAY: usize = 5;
    pub const SET_DEBUG_FLAGS: usize = 6;
    pub const SET_STAGING_BUFFER_SIZE: usize = 7;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_selftest_passes() {
        let failed: Vec<_> = selftest().into_iter().filter(|c| !c.passed).collect();
        assert!(failed.is_empty(), "{failed:?}");
    }

    #[test]
    fn ranges_and_staging_budget_are_checked() {
        let overflow = XboxRequest {
            source_offset: u64::MAX - 1,
            ..file_request()
        };
        assert!(matches!(
            adapt_request(&overflow, resolver, DEFAULT_STAGING_BUFFER),
            Adapted::Refused(Refusal {
                reason: "file_offset_overflow",
                ..
            })
        ));
        let wrap = XboxRequest {
            destination: usize::MAX - 4,
            ..file_request()
        };
        assert!(matches!(
            adapt_request(&wrap, resolver, DEFAULT_STAGING_BUFFER),
            Adapted::Refused(Refusal {
                reason: "destination_range_overflow",
                ..
            })
        ));
        assert!(matches!(
            adapt_request(&file_request(), resolver, 0x1000),
            Adapted::Refused(Refusal {
                reason: "exceeds_staging_buffer",
                ..
            })
        ));
        // Memory sources do not use the staging buffer.
        let memory = XboxRequest {
            options: options::SOURCE_MEMORY,
            source: 0x5000_0000,
            ..file_request()
        };
        assert!(matches!(
            adapt_request(&memory, resolver, 0x1000),
            Adapted::Forward(_)
        ));
    }

    #[test]
    fn inflate_rejects_truncation_trailing_bytes_and_oversize() {
        let data = vec![7u8; 4096];
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(&data, 6);
        assert_eq!(inflate(&packed, data.len()).unwrap(), data);
        // Truncated stream.
        assert!(inflate(&packed[..packed.len() - 6], data.len()).is_err());
        // Trailing bytes after the Adler-32 trailer.
        let mut trailing = packed.clone();
        trailing.extend_from_slice(&[0, 1, 2]);
        assert_eq!(
            inflate(&trailing, data.len()),
            Err(E_DSTORAGE_DECOMPRESSION_ERROR)
        );
        // Output larger than the destination: an error, never a truncation.
        assert_eq!(
            inflate(&packed, data.len() - 1),
            Err(E_DSTORAGE_DECOMPRESSION_ERROR)
        );
        // Output smaller than the destination.
        assert_eq!(
            inflate(&packed, data.len() + 1),
            Err(E_DSTORAGE_DECOMPRESSION_ERROR)
        );
        // Cap: never allocate more than the request limit.
        assert_eq!(
            inflate(&packed, (MAX_REQUEST_BYTES + 1) as usize),
            Err(E_DSTORAGE_REQUEST_TOO_LARGE)
        );
    }

    fn file_request() -> XboxRequest {
        XboxRequest {
            options: 0,
            destination: 0x1000_0000,
            destination_size: 0x4000,
            source: 0xAA00,
            source_offset: 0x20_0000,
            source_size: 0x4000,
            cancellation_tag: 7,
            name: 0xBEEF,
            ..XboxRequest::default()
        }
    }

    fn resolver(p: usize) -> Option<usize> {
        (p == 0xAA00).then_some(0xDE5C)
    }

    #[test]
    fn uncompressed_file_request_maps_every_field() {
        let Adapted::Forward(d) = adapt_request(&file_request(), resolver, DEFAULT_STAGING_BUFFER)
        else {
            panic!("expected forward");
        };
        assert_eq!(d.options_lo & 0xFF, 0, "no compression");
        assert_eq!(d.source_type(), SOURCE_FILE);
        assert_eq!(d.destination_type(), DESKTOP_DESTINATION_MEMORY);
        assert_eq!(
            d.source,
            [0xDE5C, 0x20_0000, 0x4000],
            "desktop file, offset, size"
        );
        assert_eq!(d.destination[..2], [0x1000_0000, 0x4000]);
        assert_eq!(d.cancellation_tag, 7);
        assert_eq!(d.name, 0xBEEF);
        assert_eq!(d.uncompressed_size, 0);
    }

    #[test]
    fn memory_request_uses_memory_source_union() {
        let mut r = file_request();
        r.options = options::SOURCE_MEMORY;
        r.source = 0x5000_0000;
        let Adapted::Forward(d) = adapt_request(&r, |_| None, DEFAULT_STAGING_BUFFER) else {
            panic!("expected forward");
        };
        assert_eq!(d.source_type(), SOURCE_MEMORY);
        assert_eq!(d.source, [0x5000_0000, 0x4000, 0]);
    }

    #[test]
    fn xbox_pointer_is_never_forwarded_as_a_desktop_file() {
        let r = XboxRequest {
            source: 0xFFFF,
            ..file_request()
        };
        assert!(matches!(
            adapt_request(&r, resolver, DEFAULT_STAGING_BUFFER),
            Adapted::Refused(Refusal {
                reason: "unknown_file_object",
                ..
            })
        ));
    }

    #[test]
    fn physical_pages_are_unsupported_not_copied() {
        for bit in [options::DESTINATION_PAGES, options::SOURCE_PAGES] {
            let r = XboxRequest {
                options: bit,
                ..file_request()
            };
            match adapt_request(&r, resolver, DEFAULT_STAGING_BUFFER) {
                Adapted::Refused(f) => {
                    assert_eq!(f.class, RefusalClass::UnsupportedPlatformFeature)
                }
                other => panic!("physical pages must be refused, got {other:?}"),
            }
        }
    }

    #[test]
    fn codecs_are_not_interchangeable() {
        let zlib = XboxRequest {
            options: options::ZLIB,
            destination_size: 0x8000,
            ..file_request()
        };
        assert_eq!(
            adapt_request(&zlib, resolver, DEFAULT_STAGING_BUFFER),
            Adapted::DecodeZlib
        );
        let bcpack = XboxRequest {
            options: 3 << options::BCPACK_SHIFT,
            ..file_request()
        };
        match adapt_request(&bcpack, resolver, DEFAULT_STAGING_BUFFER) {
            Adapted::Refused(f) => {
                assert_eq!(f.class, RefusalClass::StorageFailure);
                assert_eq!(f.reason, "bcpack_codec_unavailable");
            }
            other => panic!("BCPack must be refused, got {other:?}"),
        }
        let swizzle = XboxRequest {
            options: 2 << options::SWIZZLE_SHIFT,
            ..file_request()
        };
        assert!(matches!(
            adapt_request(&swizzle, resolver, DEFAULT_STAGING_BUFFER),
            Adapted::Refused(_)
        ));
    }

    #[test]
    fn malformed_requests_are_refused() {
        let reserved = XboxRequest {
            options: 1 << 40,
            ..file_request()
        };
        assert!(matches!(
            adapt_request(&reserved, resolver, DEFAULT_STAGING_BUFFER),
            Adapted::Refused(_)
        ));
        let no_dest = XboxRequest {
            destination: 0,
            ..file_request()
        };
        assert!(matches!(
            adapt_request(&no_dest, resolver, DEFAULT_STAGING_BUFFER),
            Adapted::Refused(_)
        ));
        let mismatch = XboxRequest {
            destination_size: 0x10,
            ..file_request()
        };
        assert!(matches!(
            adapt_request(&mismatch, resolver, DEFAULT_STAGING_BUFFER),
            Adapted::Refused(_)
        ));
        let huge = XboxRequest {
            source_size: u32::MAX,
            destination_size: u32::MAX,
            ..file_request()
        };
        assert!(matches!(
            adapt_request(&huge, resolver, DEFAULT_STAGING_BUFFER),
            Adapted::Refused(_)
        ));
    }

    #[test]
    fn queue_desc_is_validated_and_widened() {
        let x = XboxQueueDesc {
            source_type: 0,
            capacity: 0x400,
            priority: 1,
            name: 0x77,
            ..Default::default()
        };
        let d = adapt_queue_desc(&x).unwrap();
        assert_eq!(
            (d.source_type, d.capacity, d.priority, d.name, d.device),
            (0, 0x400, 1, 0x77, 0)
        );
        assert_eq!(
            adapt_queue_desc(&XboxQueueDesc {
                capacity: 0x10,
                ..x
            }),
            Err(E_DSTORAGE_INVALID_QUEUE_CAPACITY)
        );
        assert_eq!(
            adapt_queue_desc(&XboxQueueDesc { priority: 5, ..x }),
            Err(E_DSTORAGE_INVALID_QUEUE_PRIORITY)
        );
        assert_eq!(
            adapt_queue_desc(&XboxQueueDesc {
                source_type: 9,
                ..x
            }),
            Err(E_DSTORAGE_INVALID_SOURCE_TYPE)
        );
    }

    #[test]
    fn queue_info_never_exceeds_the_xbox_buffer() {
        let mut desktop = [0u8; DESKTOP_QUEUE_INFO_SIZE];
        desktop[..24].copy_from_slice(&[1; 24]);
        desktop[24..32].copy_from_slice(&[0xDD; 8]); // desktop Device pointer
        desktop[32..36].copy_from_slice(&[0x10, 0, 0x20, 0]);
        let x = translate_queue_info(&desktop);
        assert_eq!(x.len(), XBOX_QUEUE_INFO_SIZE);
        assert_eq!(&x[24..28], &[0x10, 0, 0x20, 0]);
        let x1 = translate_queue_info1(&desktop, 1);
        assert_eq!(x1.len(), XBOX_QUEUE_INFO1_SIZE);
        assert_eq!(u64::from_le_bytes(x1[24..32].try_into().unwrap()), 1);
        assert_eq!(&x1[32..36], &[0x10, 0, 0x20, 0]);
    }

    #[test]
    fn error_record_translation_moves_request_fields() {
        let mut desktop = [0u8; DESKTOP_ERROR_RECORD_SIZE];
        desktop[0..4].copy_from_slice(&3u32.to_le_bytes());
        desktop[8..12].copy_from_slice(&E_DSTORAGE_ZLIB_BAD_DATA.to_le_bytes());
        let req = desktop_error::REQ_REQUEST;
        desktop[req + 8..req + 16].copy_from_slice(&0u64.to_le_bytes()); // file source
        desktop[req + 16..req + 24].copy_from_slice(&0xF11Eu64.to_le_bytes());
        desktop[req + 24..req + 32].copy_from_slice(&0x400u64.to_le_bytes());
        desktop[req + 32..req + 36].copy_from_slice(&0x80u32.to_le_bytes());
        desktop[req + 40..req + 48].copy_from_slice(&0xDE57u64.to_le_bytes());
        desktop[req + 48..req + 52].copy_from_slice(&0x80u32.to_le_bytes());
        desktop[req + 88..req + 96].copy_from_slice(&9u64.to_le_bytes());
        desktop[desktop_error::REQ_NAME..desktop_error::REQ_NAME + 3].copy_from_slice(b"abc");
        let x = translate_error_record(&desktop, Some(options::ZLIB));
        let u64_at = |o: usize| u64::from_le_bytes(x[o..o + 8].try_into().unwrap());
        assert_eq!(u32::from_le_bytes(x[0..4].try_into().unwrap()), 3);
        assert_eq!(
            i32::from_le_bytes(x[8..12].try_into().unwrap()),
            E_DSTORAGE_ZLIB_BAD_DATA
        );
        assert_eq!(u64_at(xbox_error::REQ_OPTIONS), options::ZLIB);
        assert_eq!(u64_at(xbox_error::REQ_DESTINATION), 0xDE57);
        assert_eq!(u64_at(xbox_error::REQ_SOURCE), 0xF11E);
        assert_eq!(u64_at(xbox_error::REQ_FILE_OFFSET), 0x400);
        assert_eq!(u64_at(xbox_error::REQ_CANCELLATION_TAG), 9);
        assert_eq!(&x[xbox_error::REQ_NAME..xbox_error::REQ_NAME + 4], b"abc\0");
    }

    #[test]
    fn inflate_checks_header_adler_and_size() {
        // zlib stream of b"hello hello hello" produced by miniz (level 6).
        let data = b"hello hello hello";
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(data, 6);
        assert_eq!(inflate(&packed, data.len()).unwrap(), data);
        assert_eq!(
            inflate(&packed, data.len() - 1),
            Err(E_DSTORAGE_DECOMPRESSION_ERROR)
        );
        let mut bad_adler = packed.clone();
        let n = bad_adler.len();
        bad_adler[n - 1] ^= 0xFF;
        assert_eq!(
            inflate(&bad_adler, data.len()),
            Err(E_DSTORAGE_ZLIB_PARITY_FAIL)
        );
        assert_eq!(
            inflate(&[0x00, 0x00, 1, 2], 4),
            Err(E_DSTORAGE_ZLIB_BAD_HEADER)
        );
    }

    #[test]
    fn names_are_truncated_and_terminated() {
        let mut field = [0xFFu8; 4];
        copy_name(b"abcdef\0", &mut field);
        assert_eq!(&field, b"abc\0");
    }

    #[test]
    fn vtable_orders_match_the_gdk_reference() {
        assert_eq!(queue_slots::ENQUEUE_SET_EVENT, 12);
        assert_eq!(queue_slots::QUERY1, 13);
        assert_eq!(file_slots::GET_HANDLE, 4);
        assert_eq!(factory_slots::CREATE_QUEUE1, 10);
        assert_eq!(desktop_factory_slots::SET_STAGING_BUFFER_SIZE, 7);
    }
}
