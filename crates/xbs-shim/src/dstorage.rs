//! `XCRDAPI!DStorageGetFactory` for a Scarlett title: Xbox-shaped COM proxies
//! over the desktop DirectStorage runtime.
//!
//! The console asks for `IDStorageFactoryX` (`62959d11-…`); the desktop
//! runtime only answers `IDStorageFactory`. The two share method names but not
//! memory layouts (see `xbs-dstorage-abi`), so nothing the title holds is a
//! desktop object and nothing the title passes reaches the desktop runtime
//! unconverted:
//!
//! * factory, queue, file and status-array objects are proxies with the Xbox
//!   vtable order; each keeps the desktop object it wraps and releases it once;
//! * `EnqueueRequest` goes through `xbs_dstorage_abi::adapt_request`: plain
//!   memory/file requests are forwarded in the desktop layout, RFC 1950 zlib
//!   requests are decoded here, and physical-page, BCPack and swizzle requests
//!   are refused, journalled and recorded in the queue's error record — never
//!   passed through as if they were memory copies;
//! * `Query`, `Query1` and `RetrieveErrorRecord` read the desktop structure
//!   into a local buffer of the desktop size and write the Xbox layout back,
//!   so the desktop runtime never writes past the title's (smaller) buffer.
//!
//! Every COM failure is journalled as one text record:
//! `interface method input HRESULT stage source-module host-object`.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

use xbs_dstorage_abi as abi;
use xbs_dstorage_abi::{Adapted, RefusalClass};

const S_OK: i32 = 0;
const E_NOINTERFACE: i32 = 0x8000_4002u32 as i32;
const E_POINTER: i32 = 0x8000_4003u32 as i32;
const E_NOTIMPL: i32 = 0x8000_4001u32 as i32;

const IID_UNKNOWN: [u8; 16] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
const IID_DESKTOP_FACTORY: [u8; 16] = [
    0x0c, 0xea, 0x24, 0x69, 0xcd, 0xc3, 0x26, 0x48, 0xb1, 0x0a, 0xf6, 0x4f, 0x4e, 0xd9, 0x27, 0xc1,
];
/// From the ABI crate, where it is tested against the title's own call.
const IID_CONSOLE_FACTORY: [u8; 16] = abi::IID_CONSOLE_FACTORY;
/// `IDStorageQueue` (desktop base).
const IID_DESKTOP_QUEUE: [u8; 16] = [
    0x3f, 0xd8, 0xdb, 0xcf, 0x06, 0x9e, 0xda, 0x4f, 0x8e, 0xa5, 0x69, 0x04, 0x21, 0x37, 0xf4, 0x9b,
];
/// `IDStorageQueue1` (adds `EnqueueSetEvent` at slot 12).
const IID_DESKTOP_QUEUE1: [u8; 16] = [
    0x2c, 0x48, 0x2f, 0xdd, 0xff, 0x5e, 0xe8, 0x41, 0x9c, 0x9e, 0xd2, 0x37, 0x4b, 0x27, 0x81, 0x28,
];
const IID_DESKTOP_STATUS: [u8; 16] = [
    0x87, 0x75, 0x39, 0x82, 0xd5, 0x7c, 0x3b, 0x45, 0xa0, 0x2e, 0x31, 0x37, 0x9b, 0xd6, 0x46, 0x56,
];
const IID_DESKTOP_FILE: [u8; 16] = [
    0x7b, 0x5e, 0xe9, 0x5d, 0x5a, 0x95, 0x68, 0x48, 0xa7, 0x3c, 0x24, 0x3b, 0x29, 0xf4, 0xb8, 0xda,
];

const STAGE: &str = "probe_storage_init";

/// The staging buffer size the title configured (`SetStagingBufferSize`),
/// used to refuse file requests the host could not stage in one piece.
static STAGING_BUFFER: AtomicU32 = AtomicU32::new(abi::DEFAULT_STAGING_BUFFER);

// ---------------------------------------------------------------------------
// Journalling
// ---------------------------------------------------------------------------

/// One COM failure, in the fixed field order the launch report parses.
fn com_error(interface: &str, method: &str, input: usize, hresult: i32, host: usize) {
    crate::journal_text(
        "XCRDAPI",
        "com-error",
        &format!(
            "interface={interface} method={method} input=0x{input:X} hresult=0x{:08X} stage={STAGE} source_module=xbs_shim(XCRDAPI) host_object=0x{host:X}",
            hresult as u32
        ),
    );
}

/// A request the adapter did not forward, with its diagnostic class.
fn refusal(method: &str, class: RefusalClass, reason: &str, hresult: i32, input: usize) {
    crate::journal_text(
        "XCRDAPI",
        "storage-refusal",
        &format!(
            "classification={} reason={reason} method={method} input=0x{input:X} hresult=0x{:08X} stage={STAGE}",
            class.code(),
            hresult as u32
        ),
    );
}

fn guid_is(riid: *const u8, want: &[u8; 16]) -> bool {
    !riid.is_null()
        && crate::faults::readable(riid as usize, 16)
        && unsafe { std::slice::from_raw_parts(riid, 16) } == want
}

fn guid_words(riid: *const u8) -> [usize; 4] {
    let mut words = [0usize; 4];
    if riid.is_null() || !crate::faults::readable(riid as usize, 16) {
        return words;
    }
    let bytes = unsafe { std::slice::from_raw_parts(riid, 16) };
    for (i, word) in words.iter_mut().enumerate() {
        *word = u32::from_le_bytes([
            bytes[i * 4],
            bytes[i * 4 + 1],
            bytes[i * 4 + 2],
            bytes[i * 4 + 3],
        ]) as usize;
    }
    words
}

/// Slot `index` of the COM object `object`'s vtable, or `None`.
unsafe fn method<F>(object: *mut u8, index: usize) -> Option<F> {
    if object.is_null() || !crate::faults::readable(object as usize, 8) {
        return None;
    }
    let table = *(object as *const *const usize);
    if table.is_null() || !crate::faults::readable(table.add(index) as usize, 8) {
        return None;
    }
    let target = table.add(index).read();
    (target != 0).then(|| std::mem::transmute_copy::<usize, F>(&target))
}

/// Release a desktop COM object.
unsafe fn release_host(object: *mut u8) {
    if let Some(f) = method::<unsafe extern "system" fn(*mut u8) -> u32>(object, 2) {
        f(object);
    }
}

/// Shared reference counting with a double-release guard: a Release that
/// would take the count below zero is journalled and ignored instead of
/// freeing the proxy (and the desktop object) a second time.
fn add_ref_count(refs: &AtomicU32) -> u32 {
    refs.fetch_add(1, Ordering::AcqRel) + 1
}

/// Returns the remaining count, and whether this call is the final release.
fn release_count(refs: &AtomicU32, interface: &str, object: usize) -> (u32, bool) {
    let mut current = refs.load(Ordering::Acquire);
    loop {
        if current == 0 {
            com_error(interface, "Release(double)", object, E_POINTER, 0);
            return (0, false);
        }
        match refs.compare_exchange(current, current - 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return (current - 1, current == 1),
            Err(seen) => current = seen,
        }
    }
}

// ---------------------------------------------------------------------------
// Status array proxy (IDStorageStatusArrayX)
// ---------------------------------------------------------------------------

#[repr(C)]
struct StatusArray {
    vtbl: *const usize,
    real: *mut u8,
    refs: AtomicU32,
}

unsafe extern "system" fn status_query_interface(
    this: *mut StatusArray,
    riid: *const u8,
    out: *mut *mut u8,
) -> i32 {
    if out.is_null() {
        com_error(
            "IDStorageStatusArrayX",
            "QueryInterface",
            riid as usize,
            E_POINTER,
            (*this).real as usize,
        );
        return E_POINTER;
    }
    add_ref_count(&(*this).refs);
    *out = this.cast();
    S_OK
}

unsafe extern "system" fn status_add_ref(this: *mut StatusArray) -> u32 {
    add_ref_count(&(*this).refs)
}

unsafe extern "system" fn status_release(this: *mut StatusArray) -> u32 {
    let (left, last) = release_count(&(*this).refs, "IDStorageStatusArrayX", this as usize);
    if last {
        release_host((*this).real);
        drop(Box::from_raw(this));
    }
    left
}

unsafe extern "system" fn status_is_complete(this: *mut StatusArray, index: u32) -> bool {
    match method::<unsafe extern "system" fn(*mut u8, u32) -> bool>(
        (*this).real,
        abi::status_slots::IS_COMPLETE,
    ) {
        Some(f) => f((*this).real, index),
        None => false,
    }
}

unsafe extern "system" fn status_get_hresult(this: *mut StatusArray, index: u32) -> i32 {
    match method::<unsafe extern "system" fn(*mut u8, u32) -> i32>(
        (*this).real,
        abi::status_slots::GET_HRESULT,
    ) {
        Some(f) => f((*this).real, index),
        None => E_NOTIMPL,
    }
}

fn status_vtable() -> &'static [usize; abi::status_slots::COUNT] {
    static TABLE: std::sync::OnceLock<[usize; abi::status_slots::COUNT]> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        [
            status_query_interface as *const () as usize,
            status_add_ref as *const () as usize,
            status_release as *const () as usize,
            status_is_complete as *const () as usize,
            status_get_hresult as *const () as usize,
        ]
    })
}

/// The desktop status array behind one of our proxies, or `None`.
unsafe fn unwrap_status(object: *mut u8) -> Option<*mut u8> {
    if object.is_null()
        || !crate::faults::readable(object as usize, std::mem::size_of::<StatusArray>())
    {
        return None;
    }
    let proxy = object.cast::<StatusArray>();
    ((*proxy).vtbl == status_vtable().as_ptr() && !(*proxy).real.is_null()).then(|| (*proxy).real)
}

// ---------------------------------------------------------------------------
// File proxy (IDStorageFileX: Close, GetHandle)
// ---------------------------------------------------------------------------

#[repr(C)]
struct File {
    vtbl: *const usize,
    real: *mut u8,
    refs: AtomicU32,
    /// NUL-terminated path the title opened, for zlib decoding and GetHandle.
    path: Vec<u16>,
    /// Win32 handle served by GetHandle, opened lazily, closed on release.
    handle: Mutex<usize>,
}

const INVALID_HANDLE: usize = usize::MAX;

type CreateFileW =
    unsafe extern "system" fn(*const u16, u32, u32, *mut u8, u32, u32, *mut u8) -> usize;
type CloseHandle = unsafe extern "system" fn(usize) -> i32;

fn kernel32<F>(name: &str) -> Option<F> {
    let address = crate::real::resolve("kernel32", name);
    (address != 0).then(|| unsafe { std::mem::transmute_copy::<usize, F>(&address) })
}

unsafe extern "system" fn file_query_interface(
    this: *mut File,
    riid: *const u8,
    out: *mut *mut u8,
) -> i32 {
    if out.is_null() {
        com_error(
            "IDStorageFileX",
            "QueryInterface",
            riid as usize,
            E_POINTER,
            (*this).real as usize,
        );
        return E_POINTER;
    }
    // Every file interface the title asks for is answered by the proxy:
    // a desktop object here would put GetFileInformation where the title
    // calls GetHandle.
    add_ref_count(&(*this).refs);
    *out = this.cast();
    S_OK
}

unsafe extern "system" fn file_add_ref(this: *mut File) -> u32 {
    add_ref_count(&(*this).refs)
}

unsafe extern "system" fn file_release(this: *mut File) -> u32 {
    let (left, last) = release_count(&(*this).refs, "IDStorageFileX", this as usize);
    if last {
        if let Ok(handle) = (*this).handle.lock() {
            if *handle != 0 && *handle != INVALID_HANDLE {
                if let Some(close) = kernel32::<CloseHandle>("CloseHandle") {
                    close(*handle);
                }
            }
        }
        release_host((*this).real);
        drop(Box::from_raw(this));
    }
    left
}

unsafe extern "system" fn file_close(this: *mut File) {
    crate::journal(
        "XCRDAPI",
        "file.Close",
        [this as usize, (*this).real as usize, 0, 0],
    );
    if let Some(f) =
        method::<unsafe extern "system" fn(*mut u8)>((*this).real, abi::file_slots::CLOSE)
    {
        f((*this).real);
    }
}

/// Xbox `GetHandle`: a real read-only Win32 handle to the same file, owned by
/// the proxy. The desktop slot 4 (`GetFileInformation`) is never called here.
unsafe extern "system" fn file_get_handle(this: *mut File) -> usize {
    let Ok(mut handle) = (*this).handle.lock() else {
        return INVALID_HANDLE;
    };
    if *handle == 0 {
        *handle = match kernel32::<CreateFileW>("CreateFileW") {
            // GENERIC_READ, share read|write|delete, OPEN_EXISTING.
            Some(open) => open(
                (*this).path.as_ptr(),
                0x8000_0000,
                0x7,
                std::ptr::null_mut(),
                3,
                0,
                std::ptr::null_mut(),
            ),
            None => INVALID_HANDLE,
        };
        if *handle == INVALID_HANDLE {
            com_error(
                "IDStorageFileX",
                "GetHandle",
                this as usize,
                0x8007_0002u32 as i32,
                (*this).real as usize,
            );
        }
    }
    crate::journal("XCRDAPI", "file.GetHandle", [this as usize, *handle, 0, 0]);
    *handle
}

fn file_vtable() -> &'static [usize; abi::file_slots::COUNT] {
    static TABLE: std::sync::OnceLock<[usize; abi::file_slots::COUNT]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        [
            file_query_interface as *const () as usize,
            file_add_ref as *const () as usize,
            file_release as *const () as usize,
            file_close as *const () as usize,
            file_get_handle as *const () as usize,
        ]
    })
}

/// Our file proxy behind an `IDStorageFileX*`, or `None` for any other pointer.
unsafe fn file_proxy(object: usize) -> Option<*mut File> {
    if object == 0 || !crate::faults::readable(object, std::mem::size_of::<File>()) {
        return None;
    }
    let proxy = object as *mut File;
    ((*proxy).vtbl == file_vtable().as_ptr() && !(*proxy).real.is_null()).then_some(proxy)
}

// ---------------------------------------------------------------------------
// Queue proxy (IDStorageQueueX2)
// ---------------------------------------------------------------------------

/// The first failure the adapter itself recorded (requests it refused or
/// decoded and failed), in the Xbox error-record layout.
struct OwnFailures {
    count: u32,
    first: Option<[u8; abi::XBOX_ERROR_RECORD_SIZE]>,
}

#[repr(C)]
struct Queue {
    vtbl: *const usize,
    real: *mut u8,
    refs: AtomicU32,
    /// The desktop object was obtained as `IDStorageQueue1` (slot 12 valid).
    has_set_event: bool,
    /// `DSTORAGE_QUEUE_OPTIONS` from `CreateQueue1`, reported by `Query1`.
    options: u64,
    failures: Mutex<OwnFailures>,
    closed: AtomicBool,
}

unsafe fn record_request_failure(queue: *mut Queue, request: &abi::XboxRequest, hresult: i32) {
    let Ok(mut own) = (*queue).failures.lock() else {
        return;
    };
    own.count += 1;
    if own.first.is_none() {
        use abi::xbox_error as x;
        let mut record = [0u8; abi::XBOX_ERROR_RECORD_SIZE];
        record[x::HRESULT..x::HRESULT + 4].copy_from_slice(&hresult.to_le_bytes());
        record[x::COMMAND_TYPE..x::COMMAND_TYPE + 4].copy_from_slice(&0i32.to_le_bytes());
        record[x::REQ_OPTIONS..x::REQ_OPTIONS + 8].copy_from_slice(&request.options.to_le_bytes());
        record[x::REQ_DESTINATION..x::REQ_DESTINATION + 8]
            .copy_from_slice(&(request.destination as u64).to_le_bytes());
        record[x::REQ_DESTINATION_SIZE..x::REQ_DESTINATION_SIZE + 4]
            .copy_from_slice(&request.destination_size.to_le_bytes());
        if let Some(file) = file_proxy(request.source) {
            let path = &(*file).path;
            let n = path.len().min(abi::MAX_PATH - 1);
            for (i, c) in path[..n].iter().enumerate() {
                let at = x::REQ_FILENAME + i * 2;
                record[at..at + 2].copy_from_slice(&c.to_le_bytes());
            }
        }
        record[x::REQ_FILE_OFFSET..x::REQ_FILE_OFFSET + 8]
            .copy_from_slice(&request.source_offset.to_le_bytes());
        record[x::REQ_SOURCE..x::REQ_SOURCE + 8]
            .copy_from_slice(&(request.source as u64).to_le_bytes());
        record[x::REQ_SOURCE_SIZE..x::REQ_SOURCE_SIZE + 4]
            .copy_from_slice(&request.source_size.to_le_bytes());
        record[x::REQ_CANCELLATION_TAG..x::REQ_CANCELLATION_TAG + 8]
            .copy_from_slice(&request.cancellation_tag.to_le_bytes());
        if request.name != 0 && crate::faults::readable(request.name, abi::REQUEST_MAX_NAME) {
            let name = std::slice::from_raw_parts(request.name as *const u8, abi::REQUEST_MAX_NAME);
            abi::copy_name(
                name,
                &mut record[x::REQ_NAME..x::REQ_NAME + abi::REQUEST_MAX_NAME],
            );
        }
        own.first = Some(record);
    }
}

unsafe fn record_command_failure(
    queue: *mut Queue,
    command_type: i32,
    object: usize,
    value: u64,
    hresult: i32,
) {
    let Ok(mut own) = (*queue).failures.lock() else {
        return;
    };
    own.count += 1;
    if own.first.is_none() {
        use abi::xbox_error as x;
        let mut record = [0u8; abi::XBOX_ERROR_RECORD_SIZE];
        record[x::HRESULT..x::HRESULT + 4].copy_from_slice(&hresult.to_le_bytes());
        record[x::COMMAND_TYPE..x::COMMAND_TYPE + 4].copy_from_slice(&command_type.to_le_bytes());
        record[x::UNION..x::UNION + 8].copy_from_slice(&(object as u64).to_le_bytes());
        record[x::UNION + 8..x::UNION + 16].copy_from_slice(&value.to_le_bytes());
        own.first = Some(record);
    }
}

unsafe extern "system" fn queue_query_interface(
    this: *mut Queue,
    riid: *const u8,
    out: *mut *mut u8,
) -> i32 {
    crate::journal("XCRDAPI", "queue.QueryInterface", guid_words(riid));
    if out.is_null() {
        com_error(
            "IDStorageQueueX",
            "QueryInterface",
            riid as usize,
            E_POINTER,
            (*this).real as usize,
        );
        return E_POINTER;
    }
    // IDStorageQueueX/X1/X2 share one object and one vtable prefix; every
    // queue IID stays on the proxy so no desktop vtable reaches the title.
    add_ref_count(&(*this).refs);
    *out = this.cast();
    S_OK
}

unsafe extern "system" fn queue_add_ref(this: *mut Queue) -> u32 {
    add_ref_count(&(*this).refs)
}

unsafe extern "system" fn queue_release(this: *mut Queue) -> u32 {
    let (left, last) = release_count(&(*this).refs, "IDStorageQueueX", this as usize);
    if last {
        release_host((*this).real);
        drop(Box::from_raw(this));
    }
    left
}

/// A request name the runtime may read (it copies up to 64 characters): the
/// pointer when a NUL is reachable within readable memory, otherwise null.
fn safe_name(name: usize) -> usize {
    if name == 0 {
        return 0;
    }
    for i in 0..abi::REQUEST_MAX_NAME {
        if !crate::faults::readable(name + i, 1) {
            return 0;
        }
        if unsafe { *((name + i) as *const u8) } == 0 {
            return name;
        }
    }
    // No terminator within the field size: the runtime would read past it.
    0
}

/// Read the title's Xbox request, or `None` if the pointer is unusable.
unsafe fn read_request(request: *const u8) -> Option<abi::XboxRequest> {
    if request.is_null()
        || !crate::faults::readable(request as usize, std::mem::size_of::<abi::XboxRequest>())
    {
        return None;
    }
    Some(request.cast::<abi::XboxRequest>().read_unaligned())
}

/// The per-request journal: every field the adapter looked at, and its verdict.
fn journal_request(request: &abi::XboxRequest, verdict: usize, hresult: i32) {
    let o = request.options;
    let source_type = usize::from(o & abi::options::SOURCE_MEMORY != 0);
    let destination_type = 0usize; // Xbox destinations are memory (or page arrays)
    let page_flags = usize::from(o & abi::options::DESTINATION_PAGES != 0)
        | (usize::from(o & abi::options::SOURCE_PAGES != 0) << 1);
    crate::journal(
        "XCRDAPI",
        "queue.request-a",
        [
            o as usize,
            source_type | (destination_type << 8) | (page_flags << 16),
            request.source,
            request.destination,
        ],
    );
    crate::journal(
        "XCRDAPI",
        "queue.request-b",
        [
            request.source_size as usize,
            request.destination_size as usize,
            request.source_offset as usize,
            request.cancellation_tag as usize,
        ],
    );
    crate::journal(
        "XCRDAPI",
        "queue.request-c",
        [
            request.name,
            request.intermediate_size as usize,
            verdict,
            hresult as u32 as usize,
        ],
    );
}

/// Read the compressed bytes of a zlib request.
unsafe fn zlib_source(request: &abi::XboxRequest) -> Result<Vec<u8>, i32> {
    let size = request.source_size as usize;
    if request.options & abi::options::SOURCE_MEMORY != 0 {
        if !crate::faults::range_accessible(request.source, size, false) {
            return Err(abi::E_INVALIDARG);
        }
        return Ok(std::slice::from_raw_parts(request.source as *const u8, size).to_vec());
    }
    let Some(file) = file_proxy(request.source) else {
        return Err(abi::E_DSTORAGE_INVALID_FILE_HANDLE);
    };
    let path = &(*file).path;
    let end = path.iter().position(|&c| c == 0).unwrap_or(path.len());
    let path = String::from_utf16_lossy(&path[..end]);
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(&path).map_err(|_| abi::E_DSTORAGE_INVALID_FILE_HANDLE)?;
    f.seek(SeekFrom::Start(request.source_offset))
        .map_err(|_| abi::E_INVALIDARG)?;
    let mut bytes = vec![0u8; size];
    f.read_exact(&mut bytes)
        .map_err(|_| 0x8924_0007u32 as i32)?; // E_DSTORAGE_END_OF_FILE
    Ok(bytes)
}

/// The explicit decode path for Xbox zlib requests: read, inflate (RFC 1950,
/// Adler-32 checked), write exactly `DestinationSize` bytes.
unsafe fn decode_zlib(request: &abi::XboxRequest) -> Result<(), i32> {
    let source = zlib_source(request)?;
    let size = request.destination_size as usize;
    if !crate::faults::range_accessible(request.destination, size, true) {
        return Err(abi::E_DSTORAGE_INVALID_DESTINATION_SIZE);
    }
    let plain = abi::inflate(&source, size)?;
    std::ptr::copy_nonoverlapping(plain.as_ptr(), request.destination as *mut u8, size);
    Ok(())
}

unsafe extern "system" fn queue_enqueue_request(this: *mut Queue, request: *const u8) {
    let Some(xbox) = read_request(request) else {
        com_error(
            "IDStorageQueueX",
            "EnqueueRequest",
            request as usize,
            abi::E_INVALIDARG,
            (*this).real as usize,
        );
        return;
    };
    let resolve = |object: usize| file_proxy(object).map(|f| (*f).real as usize);
    match abi::adapt_request(&xbox, resolve, STAGING_BUFFER.load(Ordering::Acquire)) {
        Adapted::Forward(mut desktop) => {
            // The desktop runtime reads and writes these buffers on its own
            // threads; an unusable range would fault there, far from here.
            let destination_ok = crate::faults::range_accessible(
                xbox.destination,
                xbox.destination_size as usize,
                true,
            );
            let source_ok = xbox.options & abi::options::SOURCE_MEMORY == 0
                || crate::faults::range_accessible(xbox.source, xbox.source_size as usize, false);
            if !destination_ok || !source_ok {
                let reason = if destination_ok {
                    "unmapped_source"
                } else {
                    "unmapped_destination"
                };
                journal_request(&xbox, 2, abi::E_INVALIDARG);
                refusal(
                    "EnqueueRequest",
                    RefusalClass::StorageFailure,
                    reason,
                    abi::E_INVALIDARG,
                    request as usize,
                );
                record_request_failure(this, &xbox, abi::E_INVALIDARG);
                return;
            }
            desktop.name = safe_name(desktop.name);
            journal_request(&xbox, 0, S_OK);
            match method::<unsafe extern "system" fn(*mut u8, *const abi::DesktopRequest)>(
                (*this).real,
                abi::queue_slots::ENQUEUE_REQUEST,
            ) {
                Some(f) => f((*this).real, &desktop),
                None => {
                    com_error(
                        "IDStorageQueueX",
                        "EnqueueRequest",
                        request as usize,
                        E_NOTIMPL,
                        (*this).real as usize,
                    );
                    record_request_failure(this, &xbox, E_NOTIMPL);
                }
            }
        }
        Adapted::DecodeZlib => {
            let result = decode_zlib(&xbox);
            let hr = result.err().unwrap_or(S_OK);
            journal_request(&xbox, 1, hr);
            if hr < 0 {
                refusal(
                    "EnqueueRequest(zlib)",
                    RefusalClass::StorageFailure,
                    "zlib_decode_failed",
                    hr,
                    request as usize,
                );
                record_request_failure(this, &xbox, hr);
            }
        }
        Adapted::Refused(why) => {
            journal_request(&xbox, 2, why.hresult);
            refusal(
                "EnqueueRequest",
                why.class,
                why.reason,
                why.hresult,
                request as usize,
            );
            record_request_failure(this, &xbox, why.hresult);
        }
    }
}

unsafe extern "system" fn queue_enqueue_status(this: *mut Queue, status: *mut u8, index: u32) {
    crate::journal(
        "XCRDAPI",
        "queue.EnqueueStatus",
        [status as usize, index as usize, 0, 0],
    );
    let Some(real_status) = unwrap_status(status) else {
        // Not an array this adapter created: the desktop runtime would treat
        // it as its own object.
        refusal(
            "EnqueueStatus",
            RefusalClass::StorageFailure,
            "unknown_status_array",
            abi::E_INVALIDARG,
            status as usize,
        );
        record_command_failure(
            this,
            1,
            status as usize,
            u64::from(index),
            abi::E_INVALIDARG,
        );
        return;
    };
    if let Some(f) = method::<unsafe extern "system" fn(*mut u8, *mut u8, u32)>(
        (*this).real,
        abi::queue_slots::ENQUEUE_STATUS,
    ) {
        f((*this).real, real_status, index);
    }
}

unsafe extern "system" fn queue_enqueue_signal(this: *mut Queue, fence: *mut u8, value: u64) {
    crate::journal(
        "XCRDAPI",
        "queue.EnqueueSignal",
        [fence as usize, value as usize, 0, 0],
    );
    if fence.is_null() {
        com_error(
            "IDStorageQueueX",
            "EnqueueSignal",
            0,
            abi::E_INVALIDARG,
            (*this).real as usize,
        );
        record_command_failure(this, 2, 0, value, abi::E_INVALIDARG);
        return;
    }
    if let Some(f) = method::<unsafe extern "system" fn(*mut u8, *mut u8, u64)>(
        (*this).real,
        abi::queue_slots::ENQUEUE_SIGNAL,
    ) {
        f((*this).real, fence, value);
    }
}

unsafe extern "system" fn queue_submit(this: *mut Queue) {
    crate::journal("XCRDAPI", "queue.Submit", [this as usize, 0, 0, 0]);
    if let Some(f) =
        method::<unsafe extern "system" fn(*mut u8)>((*this).real, abi::queue_slots::SUBMIT)
    {
        f((*this).real);
    }
}

unsafe extern "system" fn queue_cancel(this: *mut Queue, mask: u64, value: u64) {
    crate::journal(
        "XCRDAPI",
        "queue.CancelRequestsWithTag",
        [mask as usize, value as usize, 0, 0],
    );
    if let Some(f) = method::<unsafe extern "system" fn(*mut u8, u64, u64)>(
        (*this).real,
        abi::queue_slots::CANCEL_REQUESTS_WITH_TAG,
    ) {
        f((*this).real, mask, value);
    }
}

unsafe extern "system" fn queue_close(this: *mut Queue) {
    crate::journal("XCRDAPI", "queue.Close", [this as usize, 0, 0, 0]);
    if (*this).closed.swap(true, Ordering::AcqRel) {
        return;
    }
    if let Some(f) =
        method::<unsafe extern "system" fn(*mut u8)>((*this).real, abi::queue_slots::CLOSE)
    {
        f((*this).real);
    }
}

unsafe extern "system" fn queue_error_event(this: *mut Queue) -> *mut u8 {
    method::<unsafe extern "system" fn(*mut u8) -> *mut u8>(
        (*this).real,
        abi::queue_slots::GET_ERROR_EVENT,
    )
    .map_or(std::ptr::null_mut(), |f| f((*this).real))
}

unsafe extern "system" fn queue_error_record(this: *mut Queue, record: *mut u8) {
    if record.is_null() || !crate::faults::writable(record as usize, abi::XBOX_ERROR_RECORD_SIZE) {
        com_error(
            "IDStorageQueueX",
            "RetrieveErrorRecord",
            record as usize,
            E_POINTER,
            (*this).real as usize,
        );
        return;
    }
    let mut desktop = [0u8; abi::DESKTOP_ERROR_RECORD_SIZE];
    if let Some(f) = method::<unsafe extern "system" fn(*mut u8, *mut u8)>(
        (*this).real,
        abi::queue_slots::RETRIEVE_ERROR_RECORD,
    ) {
        f((*this).real, desktop.as_mut_ptr());
    }
    let mut xbox = abi::translate_error_record(&desktop, None);
    let host_count = u32::from_le_bytes([desktop[0], desktop[1], desktop[2], desktop[3]]);
    if let Ok(own) = (*this).failures.lock() {
        if let (0, Some(first)) = (host_count, own.first.as_ref()) {
            xbox = *first;
        }
        xbox[0..4].copy_from_slice(&(host_count + own.count).to_le_bytes());
    }
    std::ptr::copy_nonoverlapping(xbox.as_ptr(), record, abi::XBOX_ERROR_RECORD_SIZE);
}

/// Desktop `Query` into a buffer of the desktop size.
unsafe fn desktop_info(this: *mut Queue) -> [u8; abi::DESKTOP_QUEUE_INFO_SIZE] {
    let mut info = [0u8; abi::DESKTOP_QUEUE_INFO_SIZE];
    if let Some(f) =
        method::<unsafe extern "system" fn(*mut u8, *mut u8)>((*this).real, abi::queue_slots::QUERY)
    {
        f((*this).real, info.as_mut_ptr());
    }
    info
}

unsafe extern "system" fn queue_query(this: *mut Queue, info: *mut u8) {
    if info.is_null() || !crate::faults::writable(info as usize, abi::XBOX_QUEUE_INFO_SIZE) {
        com_error(
            "IDStorageQueueX",
            "Query",
            info as usize,
            E_POINTER,
            (*this).real as usize,
        );
        return;
    }
    let xbox = abi::translate_queue_info(&desktop_info(this));
    std::ptr::copy_nonoverlapping(xbox.as_ptr(), info, abi::XBOX_QUEUE_INFO_SIZE);
}

unsafe extern "system" fn queue_enqueue_set_event(this: *mut Queue, event: usize) {
    crate::journal(
        "XCRDAPI",
        "queue.EnqueueSetEvent",
        [event, (*this).has_set_event as usize, 0, 0],
    );
    if (*this).has_set_event {
        if let Some(f) = method::<unsafe extern "system" fn(*mut u8, usize)>(
            (*this).real,
            abi::queue_slots::ENQUEUE_SET_EVENT,
        ) {
            f((*this).real, event);
            return;
        }
    }
    // The host queue has no IDStorageQueue1: there is no ordered way to set
    // the event, and setting it now would claim work that has not completed.
    refusal(
        "EnqueueSetEvent",
        RefusalClass::UnsupportedPlatformFeature,
        "host_queue_lacks_set_event",
        E_NOTIMPL,
        event,
    );
    record_command_failure(this, 3, event, 0, E_NOTIMPL);
}

unsafe extern "system" fn queue_query1(this: *mut Queue, info: *mut u8) {
    if info.is_null() || !crate::faults::writable(info as usize, abi::XBOX_QUEUE_INFO1_SIZE) {
        com_error(
            "IDStorageQueueX2",
            "Query1",
            info as usize,
            E_POINTER,
            (*this).real as usize,
        );
        return;
    }
    let xbox = abi::translate_queue_info1(&desktop_info(this), (*this).options);
    std::ptr::copy_nonoverlapping(xbox.as_ptr(), info, abi::XBOX_QUEUE_INFO1_SIZE);
}

fn queue_vtable() -> &'static [usize; abi::queue_slots::COUNT] {
    static TABLE: std::sync::OnceLock<[usize; abi::queue_slots::COUNT]> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        [
            queue_query_interface as *const () as usize,
            queue_add_ref as *const () as usize,
            queue_release as *const () as usize,
            queue_enqueue_request as *const () as usize,
            queue_enqueue_status as *const () as usize,
            queue_enqueue_signal as *const () as usize,
            queue_submit as *const () as usize,
            queue_cancel as *const () as usize,
            queue_close as *const () as usize,
            queue_error_event as *const () as usize,
            queue_error_record as *const () as usize,
            queue_query as *const () as usize,
            queue_enqueue_set_event as *const () as usize,
            queue_query1 as *const () as usize,
        ]
    })
}

// ---------------------------------------------------------------------------
// Factory proxy (IDStorageFactoryX2)
// ---------------------------------------------------------------------------

#[repr(C)]
pub struct Factory {
    vtbl: *const usize,
    real: *mut u8,
    refs: AtomicU32,
}

unsafe extern "system" fn factory_query_interface(
    this: *mut Factory,
    riid: *const u8,
    out: *mut *mut u8,
) -> i32 {
    crate::journal("XCRDAPI", "factory.QueryInterface", guid_words(riid));
    if out.is_null() {
        com_error(
            "IDStorageFactoryX",
            "QueryInterface",
            riid as usize,
            E_POINTER,
            (*this).real as usize,
        );
        return E_POINTER;
    }
    *out = std::ptr::null_mut();
    if guid_is(riid, &IID_CONSOLE_FACTORY) || guid_is(riid, &IID_UNKNOWN) {
        add_ref_count(&(*this).refs);
        *out = this.cast();
        return S_OK;
    }
    // Desktop interfaces are refused: handing one out would give the title a
    // desktop vtable it calls with the Xbox order.
    com_error(
        "IDStorageFactoryX",
        "QueryInterface",
        guid_words(riid)[0],
        E_NOINTERFACE,
        (*this).real as usize,
    );
    E_NOINTERFACE
}

unsafe extern "system" fn factory_add_ref(this: *mut Factory) -> u32 {
    add_ref_count(&(*this).refs)
}

unsafe extern "system" fn factory_release(this: *mut Factory) -> u32 {
    let (left, last) = release_count(&(*this).refs, "IDStorageFactoryX", this as usize);
    if last {
        release_host((*this).real);
        drop(Box::from_raw(this));
    }
    left
}

type CreateQueueFn = unsafe extern "system" fn(
    *mut u8,
    *const abi::DesktopQueueDesc,
    *const u8,
    *mut *mut u8,
) -> i32;

/// Create a desktop queue for a validated descriptor and wrap it.
unsafe fn create_queue_common(
    this: *mut Factory,
    xbox: &abi::XboxQueueDesc,
    queue_options: u64,
    method_name: &str,
    out: *mut *mut u8,
) -> i32 {
    let desktop = match abi::adapt_queue_desc(xbox) {
        Ok(desktop) => desktop,
        Err(hr) => {
            com_error(
                "IDStorageFactoryX",
                method_name,
                xbox.capacity as usize,
                hr,
                (*this).real as usize,
            );
            return hr;
        }
    };
    crate::journal(
        "XCRDAPI",
        "factory.queue-desc",
        [
            desktop.source_type as usize,
            desktop.capacity as usize,
            desktop.priority as u8 as usize,
            queue_options as usize,
        ],
    );
    let Some(create) =
        method::<CreateQueueFn>((*this).real, abi::desktop_factory_slots::CREATE_QUEUE)
    else {
        com_error(
            "IDStorageFactoryX",
            method_name,
            0,
            E_NOTIMPL,
            (*this).real as usize,
        );
        return E_NOTIMPL;
    };
    let mut host: *mut u8 = std::ptr::null_mut();
    let mut has_set_event = true;
    let mut hr = create(
        (*this).real,
        &desktop,
        IID_DESKTOP_QUEUE1.as_ptr(),
        &mut host,
    );
    if hr < 0 || host.is_null() {
        has_set_event = false;
        host = std::ptr::null_mut();
        hr = create(
            (*this).real,
            &desktop,
            IID_DESKTOP_QUEUE.as_ptr(),
            &mut host,
        );
    }
    if hr < 0 || host.is_null() {
        com_error(
            "IDStorageFactoryX",
            method_name,
            xbox.capacity as usize,
            hr,
            (*this).real as usize,
        );
        return if hr < 0 { hr } else { E_NOINTERFACE };
    }
    *out = Box::into_raw(Box::new(Queue {
        vtbl: queue_vtable().as_ptr(),
        real: host,
        refs: AtomicU32::new(1),
        has_set_event,
        options: queue_options,
        failures: Mutex::new(OwnFailures {
            count: 0,
            first: None,
        }),
        closed: AtomicBool::new(false),
    }))
    .cast();
    crate::journal(
        "XCRDAPI",
        "factory.queue-created",
        [*out as usize, host as usize, has_set_event as usize, 0],
    );
    S_OK
}

unsafe extern "system" fn factory_create_queue(
    this: *mut Factory,
    desc: *const u8,
    riid: *const u8,
    out: *mut *mut u8,
) -> i32 {
    crate::journal(
        "XCRDAPI",
        "factory.CreateQueue",
        [desc as usize, riid as usize, out as usize, 0],
    );
    if out.is_null() {
        com_error(
            "IDStorageFactoryX",
            "CreateQueue",
            desc as usize,
            E_POINTER,
            (*this).real as usize,
        );
        return E_POINTER;
    }
    *out = std::ptr::null_mut();
    if desc.is_null()
        || !crate::faults::readable(desc as usize, std::mem::size_of::<abi::XboxQueueDesc>())
    {
        com_error(
            "IDStorageFactoryX",
            "CreateQueue",
            desc as usize,
            abi::E_INVALIDARG,
            (*this).real as usize,
        );
        return abi::E_INVALIDARG;
    }
    let xbox = desc.cast::<abi::XboxQueueDesc>().read_unaligned();
    create_queue_common(this, &xbox, 0, "CreateQueue", out)
}

unsafe extern "system" fn factory_create_queue1(
    this: *mut Factory,
    desc: *const u8,
    riid: *const u8,
    out: *mut *mut u8,
) -> i32 {
    crate::journal(
        "XCRDAPI",
        "factory.CreateQueue1",
        [desc as usize, riid as usize, out as usize, 0],
    );
    if out.is_null() {
        com_error(
            "IDStorageFactoryX2",
            "CreateQueue1",
            desc as usize,
            E_POINTER,
            (*this).real as usize,
        );
        return E_POINTER;
    }
    *out = std::ptr::null_mut();
    if desc.is_null()
        || !crate::faults::readable(desc as usize, std::mem::size_of::<abi::XboxQueueDesc1>())
    {
        com_error(
            "IDStorageFactoryX2",
            "CreateQueue1",
            desc as usize,
            abi::E_INVALIDARG,
            (*this).real as usize,
        );
        return abi::E_INVALIDARG;
    }
    let xbox = desc.cast::<abi::XboxQueueDesc1>().read_unaligned();
    if xbox.options >> 1 != 0 {
        com_error(
            "IDStorageFactoryX2",
            "CreateQueue1",
            xbox.options as usize,
            abi::E_DSTORAGE_RESERVED_FIELDS,
            (*this).real as usize,
        );
        return abi::E_DSTORAGE_RESERVED_FIELDS;
    }
    create_queue_common(this, &xbox.desc, xbox.options, "CreateQueue1", out)
}

unsafe extern "system" fn factory_open_file(
    this: *mut Factory,
    path: *const u16,
    riid: *const u8,
    out: *mut *mut u8,
) -> i32 {
    crate::journal(
        "XCRDAPI",
        "factory.OpenFile",
        [path as usize, riid as usize, out as usize, 0],
    );
    if out.is_null() {
        com_error(
            "IDStorageFactoryX",
            "OpenFile",
            path as usize,
            E_POINTER,
            (*this).real as usize,
        );
        return E_POINTER;
    }
    *out = std::ptr::null_mut();
    if path.is_null() {
        com_error(
            "IDStorageFactoryX",
            "OpenFile",
            0,
            abi::E_INVALIDARG,
            (*this).real as usize,
        );
        return abi::E_INVALIDARG;
    }
    let mut wide: Vec<u16> = Vec::new();
    let mut at = path;
    while wide.len() < 32768 && crate::faults::readable(at as usize, 2) && *at != 0 {
        wide.push(*at);
        at = at.add(1);
    }
    wide.push(0);
    let Some(open) = method::<
        unsafe extern "system" fn(*mut u8, *const u16, *const u8, *mut *mut u8) -> i32,
    >((*this).real, abi::desktop_factory_slots::OPEN_FILE) else {
        com_error(
            "IDStorageFactoryX",
            "OpenFile",
            path as usize,
            E_NOTIMPL,
            (*this).real as usize,
        );
        return E_NOTIMPL;
    };
    let mut host: *mut u8 = std::ptr::null_mut();
    let hr = open(
        (*this).real,
        wide.as_ptr(),
        IID_DESKTOP_FILE.as_ptr(),
        &mut host,
    );
    if hr < 0 || host.is_null() {
        com_error(
            "IDStorageFactoryX",
            "OpenFile",
            path as usize,
            hr,
            (*this).real as usize,
        );
        return if hr < 0 { hr } else { E_NOINTERFACE };
    }
    *out = Box::into_raw(Box::new(File {
        vtbl: file_vtable().as_ptr(),
        real: host,
        refs: AtomicU32::new(1),
        path: wide,
        handle: Mutex::new(0),
    }))
    .cast();
    crate::journal(
        "XCRDAPI",
        "factory.OpenFile-result",
        [hr as u32 as usize, *out as usize, host as usize, 0],
    );
    hr
}

unsafe extern "system" fn factory_create_status_array(
    this: *mut Factory,
    capacity: u32,
    name: *const u8,
    riid: *const u8,
    out: *mut *mut u8,
) -> i32 {
    crate::journal(
        "XCRDAPI",
        "factory.CreateStatusArray",
        [
            capacity as usize,
            name as usize,
            riid as usize,
            out as usize,
        ],
    );
    if out.is_null() {
        com_error(
            "IDStorageFactoryX",
            "CreateStatusArray",
            capacity as usize,
            E_POINTER,
            (*this).real as usize,
        );
        return E_POINTER;
    }
    *out = std::ptr::null_mut();
    let Some(create) = method::<
        unsafe extern "system" fn(*mut u8, u32, *const u8, *const u8, *mut *mut u8) -> i32,
    >(
        (*this).real,
        abi::desktop_factory_slots::CREATE_STATUS_ARRAY,
    ) else {
        com_error(
            "IDStorageFactoryX",
            "CreateStatusArray",
            capacity as usize,
            E_NOTIMPL,
            (*this).real as usize,
        );
        return E_NOTIMPL;
    };
    let mut host: *mut u8 = std::ptr::null_mut();
    let hr = create(
        (*this).real,
        capacity,
        name,
        IID_DESKTOP_STATUS.as_ptr(),
        &mut host,
    );
    if hr < 0 || host.is_null() {
        // No stand-in: a status array that reports completion for work the
        // host never did would hide the failure from the title.
        com_error(
            "IDStorageFactoryX",
            "CreateStatusArray",
            capacity as usize,
            hr,
            (*this).real as usize,
        );
        return if hr < 0 { hr } else { E_NOINTERFACE };
    }
    *out = Box::into_raw(Box::new(StatusArray {
        vtbl: status_vtable().as_ptr(),
        real: host,
        refs: AtomicU32::new(1),
    }))
    .cast();
    S_OK
}

unsafe extern "system" fn factory_set_cpu_affinity(this: *mut Factory, affinity: u64) -> i32 {
    // The desktop runtime schedules its own threads; the mask is recorded.
    crate::journal(
        "XCRDAPI",
        "factory.SetCpuAffinity",
        [affinity as usize, this as usize, 0, 0],
    );
    S_OK
}

unsafe extern "system" fn factory_set_debug_flags(this: *mut Factory, flags: u32) {
    crate::journal(
        "XCRDAPI",
        "factory.SetDebugFlags",
        [flags as usize, 0, 0, 0],
    );
    if let Some(f) = method::<unsafe extern "system" fn(*mut u8, u32)>(
        (*this).real,
        abi::desktop_factory_slots::SET_DEBUG_FLAGS,
    ) {
        f((*this).real, flags);
    }
}

unsafe extern "system" fn factory_set_staging_buffer_size(this: *mut Factory, size: u32) -> i32 {
    crate::journal(
        "XCRDAPI",
        "factory.SetStagingBufferSize",
        [size as usize, 0, 0, 0],
    );
    match method::<unsafe extern "system" fn(*mut u8, u32) -> i32>(
        (*this).real,
        abi::desktop_factory_slots::SET_STAGING_BUFFER_SIZE,
    ) {
        Some(f) => {
            let hr = f((*this).real, size);
            if hr >= 0 && size != 0 {
                STAGING_BUFFER.store(size, Ordering::Release);
            }
            if hr < 0 {
                com_error(
                    "IDStorageFactoryX",
                    "SetStagingBufferSize",
                    size as usize,
                    hr,
                    (*this).real as usize,
                );
            }
            hr
        }
        None => E_NOTIMPL,
    }
}

/// `DSTORAGE_STATS` (256 bytes): the desktop runtime has no equivalent, so
/// the counters are reported as zero rather than left uninitialised.
const XBOX_STATS_SIZE: usize = 256;

unsafe extern "system" fn factory_get_stats(this: *mut Factory, out: *mut u8) {
    crate::journal("XCRDAPI", "factory.GetStats", [out as usize, 0, 0, 0]);
    if out.is_null() || !crate::faults::writable(out as usize, XBOX_STATS_SIZE) {
        com_error(
            "IDStorageFactoryX1",
            "GetStats",
            out as usize,
            E_POINTER,
            (*this).real as usize,
        );
        return;
    }
    out.write_bytes(0, XBOX_STATS_SIZE);
}

/// Slots past `CreateQueue1`: journalled by index so the console surface is
/// identified from the title's own calls.
unsafe extern "system" fn factory_unmapped(
    this: *mut Factory,
    a: usize,
    b: usize,
    c: usize,
) -> i32 {
    com_error(
        "IDStorageFactoryX",
        "unmapped-slot",
        a,
        E_NOTIMPL,
        (*this).real as usize,
    );
    crate::journal("XCRDAPI", "factory.unmapped", [a, b, c, 0]);
    E_NOTIMPL
}

const FACTORY_SLOTS: usize = 16;

fn factory_vtable() -> &'static [usize; FACTORY_SLOTS] {
    static TABLE: std::sync::OnceLock<[usize; FACTORY_SLOTS]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [factory_unmapped as *const () as usize; FACTORY_SLOTS];
        table[0] = factory_query_interface as *const () as usize;
        table[1] = factory_add_ref as *const () as usize;
        table[2] = factory_release as *const () as usize;
        table[abi::factory_slots::CREATE_QUEUE] = factory_create_queue as *const () as usize;
        table[abi::factory_slots::OPEN_FILE] = factory_open_file as *const () as usize;
        table[abi::factory_slots::CREATE_STATUS_ARRAY] =
            factory_create_status_array as *const () as usize;
        table[abi::factory_slots::SET_CPU_AFFINITY] =
            factory_set_cpu_affinity as *const () as usize;
        table[abi::factory_slots::SET_DEBUG_FLAGS] = factory_set_debug_flags as *const () as usize;
        table[abi::factory_slots::SET_STAGING_BUFFER_SIZE] =
            factory_set_staging_buffer_size as *const () as usize;
        table[abi::factory_slots::GET_STATS] = factory_get_stats as *const () as usize;
        table[abi::factory_slots::CREATE_QUEUE1] = factory_create_queue1 as *const () as usize;
        table
    })
}

// ---------------------------------------------------------------------------
// Entry points used by `DStorageGetFactory`
// ---------------------------------------------------------------------------

/// Load `dstoragecore.dll` from beside the shimmed `dstorage.dll` by full path.
///
/// `dstorage.dll` resolves its core with a system-only search, which never
/// finds a copy that travels with the shim, and then reports `E_NOTIMPL` as if
/// the platform had no DirectStorage at all.
pub unsafe fn preload_core() -> usize {
    let name: Vec<u16> = "dstorage.dll\0".encode_utf16().collect();
    let module = crate::fwd::LoadLibraryW(name.as_ptr());
    if module.is_null() {
        return 0;
    }
    let mut path = [0u16; 1024];
    let written =
        crate::fwd::GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) as usize;
    crate::fwd::FreeLibrary(module);
    if written == 0 || written >= path.len() {
        return 0;
    }
    let cut = path[..written]
        .iter()
        .rposition(|&c| c == u16::from(b'\\'))
        .map(|i| i + 1)
        .unwrap_or(0);
    let mut full: Vec<u16> = path[..cut].to_vec();
    full.extend("dstoragecore.dll".encode_utf16());
    full.push(0);
    crate::fwd::LoadLibraryExW(full.as_ptr(), std::ptr::null_mut(), 0x0000_0008) as usize
}

/// Wrap a real desktop factory in the console identity the title asks for.
/// The proxy owns the reference `DStorageGetFactory` returned.
pub unsafe fn wrap(real: *mut u8) -> *mut u8 {
    Box::into_raw(Box::new(Factory {
        vtbl: factory_vtable().as_ptr(),
        real,
        refs: AtomicU32::new(1),
    }))
    .cast()
}

pub const PUBLIC_IID: &[u8; 16] = &IID_DESKTOP_FACTORY;
pub const CONSOLE_IID: &[u8; 16] = &IID_CONSOLE_FACTORY;

pub fn wants_console(riid: *const u8) -> bool {
    guid_is(riid, CONSOLE_IID)
}
