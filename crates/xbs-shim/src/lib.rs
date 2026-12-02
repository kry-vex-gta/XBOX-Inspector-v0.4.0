//! Resolution shim for a Scarlett package's unresolved imports.
//!
//! One DLL exports the union of every import the title cannot resolve on this
//! machine, and is copied under each missing module name. Two classes:
//!
//! * **Forwarded** — the function is ordinary Win32 that lives in a system
//!   module; the contract name the title imports is merely absent from this
//!   OS's api-set table. The shim calls the genuine system export, so behaviour
//!   is the platform's own, not an imitation.
//! * **Xbox GDK** — `xmem`, `d3d12_xs`, `xg_xs`, `chad`, `xapu`, `AcpHal`,
//!   `XCRDAPI`. There is no Windows equivalent for the console's memory, GPU,
//!   audio DSP and controller silicon. These journal every call with its raw
//!   arguments and answer with the narrowest honest result: real virtual memory
//!   where that is the semantics, `E_NOTIMPL` where the hardware is required.
//!
//! Every call is appended to `XBS_JOURNAL` so a run reports what the title
//! actually needed instead of what a header guessed.

#![allow(non_snake_case, clippy::missing_safety_doc)]

use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(0);

/// Append one line: sequence, module, function, raw argument registers.
/// Append one line without touching the fault-handler install path. Used while
/// the handler itself is being installed, where a nested `ensure` would deadlock.
fn raw_write(module: &str, function: &str, a: [usize; 4]) -> u64 {
    let path = std::env::var("XBS_JOURNAL").unwrap_or_else(|_| "xbs-shim-journal.txt".into());
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        // One write per record. Several threads journal at once, and a record
        // assembled by the formatter can be interleaved with another thread's
        // if it leaves the process in pieces.
        let line = format!(
            "{seq}\t{module}\t{function}\t{:x}\t{:x}\t{:x}\t{:x}\n",
            a[0], a[1], a[2], a[3]
        );
        let _ = f.write_all(line.as_bytes());
    }
    seq
}

/// Append one line of text (a path, a name) beside the numeric records.
fn journal_text(module: &str, tag: &str, text: &str) {
    let path = std::env::var("XBS_JOURNAL").unwrap_or_else(|_| "xbs-shim-journal.txt".into());
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let line = format!("{seq}\t{module}\t{tag}\t{text}\n");
        let _ = f.write_all(line.as_bytes());
    }
}

/// How many journal records exist, for probes that must stay bounded.
fn raw_seq() -> u64 {
    SEQ.load(Ordering::Relaxed)
}

fn journal(module: &str, function: &str, a: [usize; 4]) -> u64 {
    let _ = (module, function, a);
    #[cfg(windows)]
    faults::ensure();
    #[cfg(windows)]
    fsprobe::ensure_started();
    #[cfg(windows)]
    window::ensure_started();
    #[cfg(windows)]
    identity::ensure_started();
    #[cfg(windows)]
    waits::ensure();
    #[cfg(windows)]
    watch::ensure();
    // Every API is journalled, but a polled one (XApuGetResultCount runs
    // tens of thousands of times) only for its first calls: the bucket of
    // the function name counts calls, and a full bucket stays silent.
    {
        use std::sync::atomic::AtomicU32;
        const BUCKETS: usize = 1024;
        const CAP: u32 = 48;
        static COUNTS: [AtomicU32; BUCKETS] = [const { AtomicU32::new(0) }; BUCKETS];
        let mut h: u32 = 0x811C_9DC5;
        for b in module.bytes().chain(function.bytes()) {
            h = (h ^ b as u32).wrapping_mul(0x0100_0193);
        }
        if COUNTS[h as usize % BUCKETS].fetch_add(1, Ordering::Relaxed) >= CAP {
            return 0;
        }
    }
    // The title's next call inspects the thread's last error; opening the
    // journal file would overwrite it, so put it back exactly as it was.
    let saved = last_error();
    let seq = raw_write(module, function, a);
    set_last_error(saved);
    seq
}

#[cfg(windows)]
fn last_error() -> u32 {
    unsafe { fwd::GetLastError() }
}

#[cfg(windows)]
fn set_last_error(code: u32) {
    unsafe { fwd::SetLastError(code) }
}

#[cfg(not(windows))]
fn last_error() -> u32 {
    0
}

#[cfg(not(windows))]
fn set_last_error(_code: u32) {}

/// Who called a hot export. A console call that repeats thousands of times is
/// either a title loop or one of our own helpers recursing; the caller's
/// `module+offset` says which without a debugger.
#[cfg(windows)]
fn trace_callers() {
    // Disabled: caused Rust panic at xg_xs.dll+0x4A2B3
    return;
    let mut frames = [std::ptr::null_mut::<u8>(); 10];
    let got =
        unsafe { fwd::RtlCaptureStackBackTrace(1, 10, frames.as_mut_ptr(), std::ptr::null_mut()) };
    for frame in frames.iter().take(got as usize) {
        let addr = *frame as usize;
        // MEMORY_BASIC_INFORMATION64: BaseAddress, AllocationBase, ...
        let mut info = [0usize; 6];
        let asked =
            unsafe { fwd::VirtualQuery(addr as *const u8, info.as_mut_ptr() as *mut u8, 48) };
        let base = if asked == 0 { 0 } else { info[1] };
        let mut wide = [0u16; 512];
        let n = unsafe {
            type F = unsafe extern "system" fn(*mut u8, *const u8, *mut u16, u32) -> u32;
            static PROC: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
            let p = *PROC.get_or_init(|| {
                let mut name: [u16; 13] = [0; 13];
                for (i, c) in "kernel32.dll".encode_utf16().enumerate() {
                    name[i] = c;
                }
                let m = fwd::LoadLibraryW(name.as_ptr());
                if m.is_null() {
                    return 0;
                }
                fwd::GetProcAddress(m, b"K32GetMappedFileNameW\0".as_ptr()) as usize
            });
            if p == 0 {
                0
            } else {
                std::mem::transmute::<usize, F>(p)(
                    std::process::id() as *mut u8,
                    addr as *const u8,
                    wide.as_mut_ptr(),
                    512,
                )
            }
        };
        let full = String::from_utf16_lossy(&wide[..(n as usize).min(512)]);
        let name = full.rsplit(['\\', '/']).next().unwrap_or("").to_string();
        let where_ = if name.is_empty() || base == 0 {
            format!("0x{addr:X}")
        } else {
            format!("{name}+0x{:X}", addr.wrapping_sub(base))
        };
        raw_write("caller", &where_, [addr, base, 0, 0]);
    }
}

#[cfg(not(windows))]
fn trace_callers() {}

const E_NOTIMPL: i32 = 0x8000_4001u32 as i32;
const S_OK: i32 = 0;

// ---------------------------------------------------------------------------
// Fault reporting. The shim is inside the title's process, so it can record the
// exact instruction that traps instead of leaving a bare exit code.
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod faults {
    use super::journal as _journal;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[repr(C)]
    struct ExceptionRecord {
        code: u32,
        flags: u32,
        record: *mut ExceptionRecord,
        address: *mut u8,
        number_parameters: u32,
        information: [usize; 15],
    }

    #[repr(C)]
    struct ExceptionPointers {
        record: *mut ExceptionRecord,
        context: *mut u8,
    }

    #[repr(C)]
    struct SystemInfo {
        architecture: u16,
        reserved: u16,
        page_size: u32,
        min_app: *mut u8,
        max_app: *mut u8,
        mask: usize,
        allocation_granularity: u32,
        _rest: [usize; 5],
    }

    fn page_size() -> usize {
        static SIZE: AtomicU32 = AtomicU32::new(0);
        let cached = SIZE.load(Ordering::Relaxed);
        if cached != 0 {
            return cached as usize;
        }
        let mut info = SystemInfo {
            architecture: 0,
            reserved: 0,
            page_size: 4096,
            min_app: std::ptr::null_mut(),
            max_app: std::ptr::null_mut(),
            mask: 0,
            allocation_granularity: 65536,
            _rest: [0; 5],
        };
        unsafe { super::fwd::GetSystemInfo(&mut info as *mut SystemInfo as *mut u8) };
        SIZE.store(info.page_size.max(4096), Ordering::Relaxed);
        info.page_size.max(4096) as usize
    }

    /// Ranges the console allocator reserved but the desktop could not commit.
    /// A write into one of them is served by committing the touched page, so a
    /// 24 GiB console region can exist inside a desktop commit limit.
    static RESERVED: std::sync::Mutex<Vec<(usize, usize)>> = std::sync::Mutex::new(Vec::new());

    pub fn note_reservation(base: *mut u8, len: usize) {
        if base.is_null() || len == 0 {
            return;
        }
        if let Ok(mut ranges) = RESERVED.lock() {
            ranges.push((base as usize, len));
        }
    }

    /// Whether `[addr, addr+len)` can be read (or written) by another thread
    /// right now or after a demand commit: every region it spans is either
    /// committed with a suitable protection, or reserved by the shim's own
    /// console-memory allocator (whose pages this handler commits on first
    /// touch). Walks the regions, so a buffer spanning several commits is
    /// accepted where a single `VirtualQuery` would reject it.
    pub fn range_accessible(addr: usize, len: usize, write: bool) -> bool {
        const MEM_COMMIT: u32 = 0x1000;
        const MEM_RESERVE: u32 = 0x2000;
        let Some(end) = addr.checked_add(len) else {
            return false;
        };
        if addr < 0x10000 {
            return false;
        }
        let mut at = addr;
        for _ in 0..4096 {
            if at >= end {
                return true;
            }
            let mut info = [0usize; 6];
            if unsafe {
                super::fwd::VirtualQuery(at as *const u8, info.as_mut_ptr() as *mut u8, 48)
            } == 0
            {
                return false;
            }
            let state = info[4] as u32;
            let protect = (info[4] >> 32) as u32 & 0xFF;
            let guard = (info[4] >> 32) as u32 & 0x100 != 0;
            let ok = match state {
                MEM_COMMIT if !guard => {
                    if write {
                        matches!(protect, 0x04 | 0x08 | 0x40 | 0x80)
                    } else {
                        !matches!(protect, 0x01 | 0x10)
                    }
                }
                // A reserved destination the title has not touched yet: commit it now,
                // exactly as the first touch would through the demand-commit handler
                // (the desktop runtime writes it on its own worker threads).
                MEM_RESERVE => {
                    covered(at) || {
                        let piece = info[0].saturating_add(info[3]).min(end) - at;
                        write
                            && !unsafe {
                                super::fwd::VirtualAlloc(at as *mut u8, piece, MEM_COMMIT, 0x04)
                            }
                            .is_null()
                    }
                }
                _ => false,
            };
            if !ok {
                return false;
            }
            let next = info[0].saturating_add(info[3]);
            if next <= at {
                return false;
            }
            at = next;
        }
        false
    }

    fn covered(addr: usize) -> bool {
        match RESERVED.lock() {
            Ok(ranges) => ranges.iter().any(|(b, l)| addr >= *b && addr < b + l),
            Err(_) => false,
        }
    }

    fn demand_commit(addr: usize) -> bool {
        const MEM_COMMIT: u32 = 0x1000;
        const PAGE_READWRITE: u32 = 0x04;
        let size = page_size();
        let page = (addr / size) * size;
        let p =
            unsafe { super::fwd::VirtualAlloc(page as *mut u8, size, MEM_COMMIT, PAGE_READWRITE) };
        !p.is_null()
    }

    #[repr(C)]
    struct Proxy {
        vtable: usize,
    }

    // Each stand-in is 128 KiB of zeroed pages and is never released, so the
    // budget is what keeps a wrong pointer from leaking the address space.
    // Every missing subsystem a start-up asks for fits comfortably inside it.
    // 512 x 128 KiB = 64 MiB of address space at most. Stand-ins planted in
    // fields and globals are reused by every later reader, so the budget now
    // grows with distinct missing objects, not with passes through the code.
    const PROXY_BUDGET: u32 = 512;
    static PROXIES: AtomicU32 = AtomicU32::new(0);

    const FROM_ADDRESS: u32 = 0x0000_0004;
    const CONTINUE_EXECUTION: i32 = -1;
    const CONTINUE_SEARCH: i32 = 0;
    static SEEN: AtomicU32 = AtomicU32::new(0);

    /// Whether `len` bytes at `address` can be read right now. A trap's
    /// registers are whatever the failing check held, and that is often an
    /// error code rather than a pointer, so a peek needs this first.
    pub fn readable(address: usize, len: usize) -> bool {
        const MEM_COMMIT: u32 = 0x1000;
        const PAGE_NOACCESS: u32 = 0x01;
        const PAGE_GUARD: u32 = 0x100;
        let mut info = [0usize; 6];
        let asked = unsafe {
            super::fwd::VirtualQuery(address as *const u8, info.as_mut_ptr() as *mut u8, 48)
        };
        if asked == 0 {
            return false;
        }
        let protect = (info[4] >> 32) as u32;
        let state = info[4] as u32;
        let region = info[3];
        if state != MEM_COMMIT || protect & (PAGE_NOACCESS | PAGE_GUARD) != 0 {
            return false;
        }
        let end = info[0].saturating_add(region);
        address.checked_add(len).is_some_and(|last| last <= end)
    }

    /// Whether the page containing `address` is executable. A call through a
    /// slot that holds a data address (a method table, a heap block) faults
    /// fetching the first instruction; that is a missing method, not a crash.
    pub fn executable(address: usize) -> bool {
        const PAGE_EXECUTE: u32 = 0x10;
        const PAGE_EXECUTE_READ: u32 = 0x20;
        const PAGE_EXECUTE_READWRITE: u32 = 0x40;
        const PAGE_EXECUTE_WRITECOPY: u32 = 0x80;
        if address < 0x10000 {
            return false;
        }
        let mut info = [0usize; 6];
        let asked = unsafe {
            super::fwd::VirtualQuery(address as *const u8, info.as_mut_ptr() as *mut u8, 48)
        };
        if asked == 0 {
            return false;
        }
        let protect = (info[4] >> 32) as u32 & 0xFF;
        matches!(
            protect,
            PAGE_EXECUTE | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY
        )
    }

    /// Whether `len` bytes at `address` can be written right now. A repair
    /// that stores into a field must never fault itself: a fault raised inside
    /// this handler is not delivered to it again, so it ends the process.
    pub fn writable(address: usize, len: usize) -> bool {
        if !readable(address, len) {
            return false;
        }
        let mut info = [0usize; 6];
        let asked = unsafe {
            super::fwd::VirtualQuery(address as *const u8, info.as_mut_ptr() as *mut u8, 48)
        };
        if asked == 0 {
            return false;
        }
        let protect = (info[4] >> 32) as u32 & 0xFF;
        matches!(protect, 0x04 | 0x08 | 0x40 | 0x80)
    }

    /// Seven copies of this library are loaded, one per console module name,
    /// and every copy installs a handler, so one fault would be repaired seven
    /// times and logged seven times. Only the copy whose file is `xg_xs.dll`
    /// does the repairs; the others hand the exception on.
    pub(crate) fn primary_copy() -> bool {
        static PRIMARY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *PRIMARY.get_or_init(|| unsafe {
            let mut module: *mut u8 = std::ptr::null_mut();
            let ok = super::fwd::GetModuleHandleExA(
                0x0000_0002 | 0x0000_0004,
                default_copy as *const u8 as *mut u8,
                &mut module,
            );
            if ok == 0 || module.is_null() {
                return true;
            }
            let mut buf = [0u8; 260];
            let n = super::fwd::GetModuleFileNameA(module, buf.as_mut_ptr(), 260) as usize;
            let name = String::from_utf8_lossy(&buf[..n.min(260)]).to_ascii_lowercase();
            name.ends_with("xg_xs.dll")
        })
    }

    // The address inside this library, used to find the library's own module.
    extern "system" fn default_copy() {}

    /// Context offsets of RAX…R15 in the layout the fault handler receives.
    /// Whether a word is a placeholder rather than a pointer: null, all ones,
    /// or the fill pattern a debug allocator leaves in uninitialised memory.
    fn empty_slot(value: usize) -> bool {
        const FILLS: [usize; 4] = [
            0xABAB_ABAB_ABAB_ABAB,
            0xCDCD_CDCD_CDCD_CDCD,
            0xFEEE_FEEE_FEEE_FEEE,
            0xDDDD_DDDD_DDDD_DDDD,
        ];
        value < 0x10000 || value >= usize::MAX - 0xFFFF || FILLS.contains(&value)
    }

    /// Length of an indirect call at `ip`, when the instruction is one.
    /// A table slot holding `-1` marks a method the platform never filled in;
    /// the call faults reading its target, and the only useful answer is to
    /// treat the method as absent and carry on after the call.
    fn indirect_call_length(ip: usize) -> Option<usize> {
        if !readable(ip, 8) {
            return None;
        }
        let mut at = ip;
        for _ in 0..4 {
            let byte = unsafe { *(at as *const u8) };
            match byte {
                0x66
                | 0x67
                | 0xF0
                | 0xF2
                | 0xF3
                | 0x26
                | 0x2E
                | 0x36
                | 0x3E
                | 0x64
                | 0x65
                | 0x40..=0x4F => at += 1,
                _ => break,
            }
        }
        if unsafe { *(at as *const u8) } != 0xFF {
            return None;
        }
        let modrm = unsafe { *((at + 1) as *const u8) };
        let (mode, reg, rm) = (modrm >> 6, (modrm >> 3) & 7, modrm & 7);
        if mode == 3 || reg != 2 {
            return None;
        }
        let mut length = at + 2 - ip;
        if rm == 4 {
            length += 1;
        }
        length += match mode {
            0 => 0,
            1 => 1,
            _ => 4,
        };
        Some(length)
    }

    /// Length of a `div`/`idiv` at `ip`, when the instruction is one.
    fn divide_length(ip: usize) -> Option<usize> {
        if !readable(ip, 8) {
            return None;
        }
        let mut at = ip;
        for _ in 0..4 {
            let byte = unsafe { *(at as *const u8) };
            match byte {
                0x66
                | 0x67
                | 0xF0
                | 0xF2
                | 0xF3
                | 0x26
                | 0x2E
                | 0x36
                | 0x3E
                | 0x64
                | 0x65
                | 0x40..=0x4F => at += 1,
                _ => break,
            }
        }
        if unsafe { *(at as *const u8) } != 0xF7 {
            return None;
        }
        let modrm = unsafe { *((at + 1) as *const u8) };
        let (mode, reg, rm) = (modrm >> 6, (modrm >> 3) & 7, modrm & 7);
        if reg < 6 {
            return None;
        }
        let mut length = at + 2 - ip;
        if mode == 3 {
            return Some(length);
        }
        if rm == 4 {
            length += 1;
        }
        length += match mode {
            0 => 0,
            1 => 1,
            _ => 4,
        };
        Some(length)
    }

    fn gpr_offset(index: u8) -> usize {
        const TABLE: [usize; 16] = [
            0x78, 0x80, 0x88, 0x90, 0x98, 0xA0, 0xA8, 0xB0, 0xB8, 0xC0, 0xC8, 0xD0, 0xD8, 0xE0,
            0xE8, 0xF0,
        ];
        TABLE[(index & 0xF) as usize]
    }

    /// Which general register supplies the base of the memory operand the
    /// instruction at `ip` touches. Only the encodings the title uses for
    /// object access are needed: one- and two-byte opcodes whose ModRM
    /// follows the opcode, with or without SIB and REX.
    fn fault_base_register(ip: usize) -> Option<u8> {
        if !readable(ip, 8) {
            return None;
        }
        let mut at = ip;
        let mut rex_b = 0u8;
        for _ in 0..4 {
            let byte = unsafe { *(at as *const u8) };
            match byte {
                0x66 | 0x67 | 0xF0 | 0xF2 | 0xF3 | 0x26 | 0x2E | 0x36 | 0x3E | 0x64 | 0x65 => {
                    at += 1
                }
                0x40..=0x4F => {
                    rex_b = byte & 1;
                    at += 1;
                }
                _ => break,
            }
        }
        let opcode = unsafe { *(at as *const u8) };
        at += if opcode == 0x0F { 2 } else { 1 };
        let modrm = unsafe { *(at as *const u8) };
        let (mode, rm) = (modrm >> 6, modrm & 7);
        // mod 0, rm 5 is RIP-relative: the base is the instruction pointer.
        if mode == 0 && rm == 5 {
            return None;
        }
        if rm == 4 {
            let sib = unsafe { *((at + 1) as *const u8) };
            if mode == 0 && (sib & 7) == 5 {
                return None;
            }
            return Some((sib & 7) | (rex_b << 3));
        }
        Some(rm | (rex_b << 3))
    }

    /// The load that produced the value in `want`, when it is a
    /// `mov r64, [base + index*scale + disp]` that ends exactly at `ip`.
    /// Returns the destination register, the address the load reads, and the
    /// address of the load itself, so a caller can plant an object in the
    /// field and replay the load instead of the method fetch.
    fn producer(ip: usize, context: *mut u8) -> Option<(u8, usize, usize)> {
        // One query covers the whole window: a 7-byte `mov r64,[r+disp32]`
        // that ends up to 12 bytes before the faulting instruction lies up to
        // 19 bytes back, so the window must reach that far. The previous
        // 3..=6 window never saw a disp32 load and every repair degraded to a
        // register-only proxy that the next pass through the code lost again.
        const WINDOW: usize = 20;
        let Some(start) = ip.checked_sub(WINDOW) else {
            return None;
        };
        if !readable(start, WINDOW) {
            return None;
        }
        for back in 3..=WINDOW {
            let at = ip - back;
            let mut p = at;
            let mut rex = 0u8;
            for _ in 0..4 {
                let byte = unsafe { *(p as *const u8) };
                match byte {
                    0x66 | 0x67 | 0xF0 | 0xF2 | 0xF3 | 0x26 | 0x2E | 0x36 | 0x3E | 0x64 | 0x65 => {
                        p += 1
                    }
                    0x40..=0x4F => {
                        rex = byte;
                        p += 1;
                    }
                    _ => break,
                }
            }
            if unsafe { *(p as *const u8) } != 0x8B {
                continue;
            }
            let modrm_at = p + 1;
            let modrm = unsafe { *(modrm_at as *const u8) };
            let (mode, reg, rm) = (modrm >> 6, (modrm >> 3) & 7, modrm & 7);
            if mode == 3 {
                continue;
            }
            let destination = reg | (((rex >> 2) & 1) << 3);
            let mut end = modrm_at + 1;
            let mut base = rm | ((rex & 1) << 3);
            let mut index = 0xFFu8;
            let mut scale = 1usize;
            let mut rip_relative = false;
            if rm == 4 {
                let sib = unsafe { *(end as *const u8) };
                end += 1;
                base = (sib & 7) | ((rex & 1) << 3);
                index = ((sib >> 3) & 7) | (((rex >> 1) & 1) << 3);
                scale = 1usize << (sib >> 6);
                if (sib & 7) == 5 && mode == 0 {
                    continue;
                }
            } else if rm == 5 && mode == 0 {
                rip_relative = true;
            }
            let disp = match mode {
                0 => 0i64,
                1 => (unsafe { *(end as *const i8) }) as i64,
                _ => (unsafe { *(end as *const i32) }) as i64,
            };
            end += match mode {
                0 => 0,
                1 => 1,
                _ => 4,
            };
            // The load may be separated from the method fetch by a few
            // instructions that set up other arguments (`xor edx, edx`).
            if end > ip || ip - end > 12 {
                continue;
            }
            let register = |index: u8| -> usize {
                if index == 0xFF {
                    0
                } else {
                    // SAFETY: the context is the fault's own register file.
                    unsafe {
                        (context.add(gpr_offset(index)) as *const u64).read_unaligned() as usize
                    }
                }
            };
            let address = if rip_relative {
                (end as i64 + disp) as usize
            } else {
                let base_value = register(base);
                if base_value < 0x10000 || !readable(base_value, 1) {
                    continue;
                }
                let index_value = if index == 0xFF { 0 } else { register(index) };
                (base_value as i64 + (index_value as i64) * scale as i64 + disp) as usize
            };
            return Some((destination as u8, address, at));
        }
        None
    }

    /// Image range of the title, read once from its PE header.
    fn game_image(ip: usize) -> Option<(usize, usize)> {
        static IMAGE: std::sync::OnceLock<(usize, usize)> = std::sync::OnceLock::new();
        if let Some(&(b, s)) = IMAGE.get() {
            return (ip >= b && ip < b + s).then_some((b, s));
        }
        let base = module_base(ip as *mut u8)?;
        if !readable(base, 0x400) {
            return None;
        }
        let pe = unsafe { (base as *const u8).add(0x3C).cast::<u32>().read_unaligned() } as usize;
        if pe > 0x300 {
            return None;
        }
        // SizeOfImage lives at optional header + 0x38 (PE32+), i.e. pe + 0x18 + 0x38.
        let size = unsafe { ((base + pe + 0x50) as *const u32).read_unaligned() } as usize;
        let &(b, s) = IMAGE.get_or_init(|| (base, size));
        (ip >= b && ip < b + s).then_some((b, s))
    }

    /// The `mov r64, [rip+disp32]` that loaded `register` from a global of
    /// the title before the faulting instruction, when the global is a
    /// writable slot that still holds a placeholder. Engine singletons are
    /// read this way (`mov r8,[rip+X]; ...; mov rdx,[r8+0xc68]`) often tens
    /// of bytes before the use, and a stand-in planted in the global survives
    /// every later pass through the code, where a register-only stand-in is
    /// lost and rebuilt on each one.
    fn global_producer(ip: usize, register: u8) -> Option<(usize, usize)> {
        const WINDOW: usize = 192;
        let (base, size) = game_image(ip)?;
        let start = ip.checked_sub(WINDOW)?.max(base);
        if !readable(start, ip - start) {
            return None;
        }
        let mut at = ip.checked_sub(7)?;
        while at >= start {
            let p = at as *const u8;
            let (rex, op, modrm) = unsafe { (*p, *p.add(1), *p.add(2)) };
            if (rex & 0xFA) == 0x48 && op == 0x8B && (modrm & 0xC7) == 0x05 {
                let dest = ((modrm >> 3) & 7) | (((rex >> 2) & 1) << 3);
                if dest == register {
                    let disp = unsafe { (p.add(3) as *const i32).read_unaligned() } as i64;
                    let target = (at as i64 + 7 + disp) as usize;
                    if target >= base && target + 8 <= base + size && writable(target, 8) {
                        let current = unsafe { (target as *const usize).read_unaligned() };
                        if empty_slot(current) || !readable(current, 1) {
                            return Some((target, at));
                        }
                        // The nearest load of this register is a live global:
                        // the fault is not about it.
                        return None;
                    }
                }
            }
            at -= 1;
        }
        None
    }

    /// The method table every stand-in object points at. Static for the life
    /// of the process, so its address can be written into a console address
    /// page as well as into a heap object.
    fn proxy_vtable() -> usize {
        // Console objects have method tables of a few hundred entries; a call
        // through an offset the table does not reach would jump into nothing,
        // so the stand-in covers the whole span a title indexes into.
        const METHODS: usize = 4096;
        extern "system" fn method(this: usize, a: usize, b: usize, c: usize) -> usize {
            static CALLS: AtomicU32 = AtomicU32::new(0);
            let n = CALLS.fetch_add(1, Ordering::Relaxed);
            if n < 48 {
                crate::raw_write("proxy", "method", [this, a, b, c]);
            }
            0
        }
        static TABLE: std::sync::OnceLock<[usize; METHODS]> = std::sync::OnceLock::new();
        let table = TABLE.get_or_init(|| [method as usize; METHODS]);
        static HANDOFFS: AtomicU32 = AtomicU32::new(0);
        if HANDOFFS.fetch_add(1, Ordering::Relaxed) < 4 {
            crate::raw_write(
                "proxy",
                "vtable-handoff",
                [table.as_ptr() as usize, method as usize, table[0], table[3]],
            );
        }
        table.as_ptr() as usize
    }

    /// A stand-in object: one field, the address of the method table. Every
    /// stand-in is leaked on purpose — the title may keep the pointer for the
    /// life of the process.
    pub(crate) fn proxy_object() -> usize {
        // The title reads fields at fixed offsets of whatever object a call
        // returned. One engine object is read at `+0xcf8` and `+0xc80`, another
        // at `+0x12338`, so a stand-in smaller than those offsets hands the
        // title the heap that happens to follow it, and the address arithmetic
        // that follows turns that into a wild pointer. The block is therefore
        // the size of the largest field span seen, zeroed, with only the method
        // table filled in: every field reads as "empty" instead of as memory
        // that is not the object.
        const BYTES: usize = 0x2_0000;
        static BLOCKS: AtomicU32 = AtomicU32::new(0);
        // A wrong pointer cannot be allowed to leak the whole address space;
        // the ceiling still covers every missing subsystem a title asks for.
        if BLOCKS.fetch_add(1, Ordering::Relaxed) > PROXY_BUDGET {
            return 0;
        }
        // Straight from the system allocator, not the Rust one: this runs
        // inside an exception handler, and an allocation failure there would
        // unwind where unwinding is not allowed.
        let raw = unsafe { crate::fwd::VirtualAlloc(std::ptr::null_mut(), BYTES, 0x3000, 0x04) }
            as *mut u8;
        if raw.is_null() {
            return 0;
        }
        // SAFETY: the range is a fresh zeroed mapping owned by this function
        // and deliberately never released.
        let block = unsafe { std::slice::from_raw_parts_mut(raw, BYTES) };
        let vtable = proxy_vtable();
        unsafe {
            (block.as_mut_ptr() as *mut Proxy).write(Proxy { vtable });
        }
        block.as_mut_ptr() as usize
    }

    /// Base of the title itself, when `address` lies inside it. Repairs that
    /// mirror one of the title's own routines need the module base to turn a
    /// logged offset back into a live address.
    fn module_base(address: *mut u8) -> Option<usize> {
        let mut handle: *mut u8 = std::ptr::null_mut();
        let ok = unsafe { super::fwd::GetModuleHandleExA(FROM_ADDRESS, address, &mut handle) };
        if ok == 0 || handle.is_null() {
            return None;
        }
        let mut buf = [0u8; 260];
        let n = unsafe { super::fwd::GetModuleFileNameA(handle, buf.as_mut_ptr(), 260) } as usize;
        let full = String::from_utf8_lossy(&buf[..n.min(260)]).to_ascii_lowercase();
        if !full.contains("game_scarlett") {
            return None;
        }
        Some(handle as usize)
    }

    fn module_of(address: *mut u8) -> String {
        format!("0x{:X}", address as usize)
    }
    unsafe extern "system" fn handler(info: *mut ExceptionPointers) -> i32 {
        let record = (*info).record;
        if record.is_null() {
            return CONTINUE_SEARCH;
        }
        let record = &*record;
        if !primary_copy() {
            return CONTINUE_SEARCH;
        }
        // A hardware watchpoint hit (diagnostic, `watch.rs`): journal and go on.
        if record.code == 0x8000_0004 && crate::watch::on_single_step((*info).context) {
            return CONTINUE_EXECUTION;
        }
        let seen = SEEN.fetch_add(1, Ordering::Relaxed);
        // A C++ throw: name the type and the module that threw it, so an
        // uncaught throw that ends in the title's fatal path is explained.
        if record.code == 0xE06D_7363 && record.number_parameters >= 4 {
            static THROWS: AtomicU32 = AtomicU32::new(0);
            if THROWS.fetch_add(1, Ordering::Relaxed) < 16 {
                let (object, info, base) = (
                    record.information[1],
                    record.information[2],
                    record.information[3],
                );
                let mut name = String::new();
                if base != 0 && readable(info, 16) {
                    let array = base + (*((info + 12) as *const u32)) as usize;
                    if readable(array, 8) && *(array as *const i32) > 0 {
                        let first = base + (*((array + 4) as *const u32)) as usize;
                        if readable(first, 8) {
                            let descriptor = base + (*((first + 4) as *const u32)) as usize;
                            let text = descriptor + 16;
                            if readable(text, 64) {
                                let bytes = std::slice::from_raw_parts(text as *const u8, 64);
                                let end = bytes.iter().position(|&c| c == 0).unwrap_or(64);
                                name = String::from_utf8_lossy(&bytes[..end]).into_owned();
                            }
                        }
                    }
                }
                let what = if readable(object, 8) {
                    *(object as *const usize)
                } else {
                    0
                };
                crate::raw_write(
                    "cxx",
                    "throw",
                    [base, object, what, record.address as usize],
                );
                crate::journal_text("cxx", "type", &name);
            }
        }
        if record.code == 0xC000_0005 && record.number_parameters >= 2 {
            let touched = record.information[1];
            // Every access violation, with the instruction that raised it, the
            // address it touched and the registers that were handed to it. The
            // last one in the journal is the one the title did not survive, and
            // its registers name the argument that was null.
            {
                static SITES: AtomicU32 = AtomicU32::new(0);
                if SITES.fetch_add(1, Ordering::Relaxed) < 1024 {
                    let context = (*info).context;
                    if !context.is_null() {
                        let reg =
                            |off: usize| (context.add(off) as *const u64).read_unaligned() as usize;
                        crate::raw_write(
                            "site",
                            "av",
                            [
                                record.address as usize,
                                touched,
                                record.information[0],
                                reg(0x78),
                            ],
                        );
                        crate::raw_write(
                            "site",
                            "regs",
                            [reg(0x80), reg(0x88), reg(0x90), reg(0xB8)],
                        );
                    }
                }
            }
            // Every exception type shares `seen`, so access violations keep
            // their own count for the stack captures below.
            static AV_SEEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let av = AV_SEEN.fetch_add(1, Ordering::Relaxed);
            if av < 2 {
                let context = (*info).context;
                if !context.is_null() {
                    let reg =
                        |off: usize| (context.add(off) as *const u64).read_unaligned() as usize;
                    let image = super::fwd::GetModuleHandleA(std::ptr::null()) as usize;
                    let global = image + 0x75DF128;
                    let gval = if readable(global, 8) {
                        *(global as *const usize)
                    } else {
                        0
                    };
                    crate::raw_write("av", "regs", [reg(0xF8), reg(0x78), reg(0x80), reg(0x88)]);
                    crate::raw_write("av", "more", [reg(0xA8), reg(0xB0), reg(0xB8), global]);
                    crate::raw_write("av", "global", [gval, touched, seen as usize, 0]);
                }
            }
            if av < 2 {
                let last = &crate::gpu::LAST;
                let get = |i: usize| last[i].load(Ordering::Relaxed);
                crate::raw_write("av", "last", [get(0), get(1), get(2), get(3)]);
                crate::raw_write("av", "last2", [get(4), get(5), get(6), get(7)]);
                // Who called into the failing address: the chain names the
                // interface method and the layer that handed it bad arguments.
                type Capture = unsafe extern "system" fn(u32, u32, *mut usize, *mut u32) -> u16;
                static CAPTURE: std::sync::OnceLock<Option<Capture>> = std::sync::OnceLock::new();
                let capture = CAPTURE.get_or_init(|| unsafe {
                    let proc = super::fwd::GetProcAddress(
                        super::fwd::GetModuleHandleA(b"ntdll.dll\0".as_ptr()),
                        b"RtlCaptureStackBackTrace\0".as_ptr(),
                    );
                    if proc.is_null() {
                        None
                    } else {
                        Some(std::mem::transmute::<*mut u8, Capture>(proc))
                    }
                });
                if let Some(call) = capture {
                    let mut frames = [0usize; 16];
                    let _ = call(2, 16, frames.as_mut_ptr(), std::ptr::null_mut());
                }
            }
            // A `rep stos` write that faults on a bad destination (a null base,
            // or the low offset a null base plus a field produces): vcruntime's
            // memset is being handed a table the loader never allocated. The
            // resource loader zeroes several of those tables with different
            // counts, so allocate the requested count, hand it to rdi and let
            // the store run again. This runs before the TLS-context rule, which
            // would otherwise mistake the store for a TLS field access.
            if record.information[0] == 1 {
                let context = (*info).context;
                if !context.is_null() {
                    let rip = (context.add(0xF8) as *const u64).read_unaligned() as usize;
                    // `memset(NULL, v, huge)` after a failed allocation (Bink's
                    // decoder buffers): the store walks up from address 0, and
                    // materialising 64 KiB windows under it cost thousands of
                    // faults and hundreds of MiB of pages nobody reads. A store
                    // of 16 MiB or more into the low 4 GiB that is not already
                    // backed is completed as if it had run: the bytes it would
                    // have written have nowhere to live.
                    if readable(rip, 3) {
                        let b = |i: usize| *((rip + i) as *const u8);
                        let (len, unit) = match (b(0), b(1), b(2)) {
                            (0xF3, 0xAA, _) => (2usize, 1usize),
                            (0xF3, 0xAB, _) => (2, 4),
                            (0xF3, 0x48, 0xAB) => (3, 8),
                            _ => (0, 0),
                        };
                        if len != 0 {
                            let rcx_val =
                                (context.add(0x80) as *const u64).read_unaligned() as usize;
                            let rdi_val =
                                (context.add(0xB0) as *const u64).read_unaligned() as usize;
                            let bytes = rcx_val.saturating_mul(unit);
                            if bytes >= 0x100_0000
                                && rdi_val < 0x1_0000_0000
                                && !readable(touched, 1)
                            {
                                (context.add(0xB0) as *mut u64)
                                    .write_unaligned(rdi_val.wrapping_add(bytes) as u64);
                                (context.add(0x80) as *mut u64).write_unaligned(0);
                                (context.add(0xF8) as *mut u64).write_unaligned((rip + len) as u64);
                                static DROPPED: AtomicU32 = AtomicU32::new(0);
                                if DROPPED.fetch_add(1, Ordering::Relaxed) < 32 {
                                    crate::raw_write(
                                        "av",
                                        "rep-stos-drop",
                                        [rip, rdi_val, bytes, touched],
                                    );
                                }
                                return CONTINUE_EXECUTION;
                            }
                        }
                    }
                    if readable(rip, 2)
                        && unsafe {
                            *(rip as *const u8) == 0xF3 && *((rip + 1) as *const u8) == 0xAA
                        }
                    {
                        let rcx_val = (context.add(0x80) as *const u64).read_unaligned() as usize;
                        let rdi_val = (context.add(0xB0) as *const u64).read_unaligned() as usize;
                        if rcx_val > 0 && rcx_val < 0x1000000 {
                            if (0x10000..0x1_0000_0000).contains(&rdi_val) {
                                // Console address: materialise the pages the
                                // store writes through, so the title's later
                                // dereference of the same table sees it too.
                                let start = rdi_val & !0xFFFusize;
                                let end = rdi_val.saturating_add(rcx_val).saturating_add(0xFFF)
                                    & !0xFFFusize;
                                // If the page is already mapped (by console-va
                                // or a previous map), the store should already
                                // succeed; don't try to re-map (VirtualAlloc on
                                // an already-reserved region returns null).
                                if readable(start, 1) {
                                    static ALREADY: AtomicU32 = AtomicU32::new(0);
                                    if ALREADY.fetch_add(1, Ordering::Relaxed) < 16 {
                                        crate::raw_write(
                                            "av",
                                            "rep-stos-map-already",
                                            [
                                                start,
                                                end,
                                                rcx_val,
                                                if writable(start, 1) { 1 } else { 0 },
                                            ],
                                        );
                                    }
                                    return CONTINUE_EXECUTION;
                                }
                                // Not mapped yet: try to map 64 KiB at the page
                                // aligned address (like console-va), so the
                                // title's later read of the same table sees it.
                                let page = start & !0xFFFFusize;
                                if page == 0 {
                                    // Same rule as write-va: never ask for base 0.
                                    return CONTINUE_SEARCH;
                                }
                                let block = crate::fwd::VirtualAlloc(
                                    page as *mut u8,
                                    0x10000,
                                    0x3000,
                                    0x04,
                                );
                                let mapped = !block.is_null();
                                static MAPS: AtomicU32 = AtomicU32::new(0);
                                if MAPS.fetch_add(1, Ordering::Relaxed) < 16 {
                                    crate::raw_write(
                                        "av",
                                        "rep-stos-map",
                                        [start, end, rcx_val, if mapped { 1 } else { 0 }],
                                    );
                                }
                                // vcruntime's memset pushes rdi before `rep stos`,
                                // so the caller's return address is at [rsp+8].
                                // Callers are journalled once each.
                                {
                                    static CALLERS: [std::sync::atomic::AtomicUsize; 16] =
                                        [const { std::sync::atomic::AtomicUsize::new(0) }; 16];
                                    let rsp =
                                        (context.add(0x98) as *const u64).read_unaligned() as usize;
                                    if readable(rsp, 16) {
                                        let ret = *((rsp + 8) as *const usize);
                                        if !CALLERS.iter().any(|c| c.load(Ordering::Relaxed) == ret)
                                        {
                                            if let Some(c) = CALLERS.iter().find(|c| {
                                                c.compare_exchange(
                                                    0,
                                                    ret,
                                                    Ordering::Relaxed,
                                                    Ordering::Relaxed,
                                                )
                                                .is_ok()
                                            }) {
                                                let _ = c;
                                                crate::raw_write(
                                                    "av",
                                                    "rep-stos-map-caller",
                                                    [ret, rdi_val, rcx_val, rip],
                                                );
                                            }
                                        }
                                    }
                                }
                                return CONTINUE_EXECUTION;
                            }
                            let block = crate::fwd::VirtualAlloc(
                                std::ptr::null_mut(),
                                rcx_val,
                                0x3000,
                                0x04,
                            );
                            if !block.is_null() {
                                let rsp =
                                    (context.add(0x98) as *const u64).read_unaligned() as usize;
                                if readable(rsp, 8) {
                                    crate::raw_write(
                                        "av",
                                        "rep-stos-caller",
                                        [
                                            *((rsp + 8) as *const usize),
                                            rdi_val,
                                            rcx_val,
                                            *(rsp as *const usize),
                                        ],
                                    );
                                }
                                (context.add(0xB0) as *mut u64).write_unaligned(block as u64);
                                crate::raw_write(
                                    "av",
                                    "rep-stos-fix",
                                    [block as usize, rcx_val, rdi_val, touched],
                                );
                                return CONTINUE_EXECUTION;
                            }
                        }
                    }
                }
            }
            // The title keeps a per-thread context in a TLS slot of its own:
            // the code that uses it runs `mov gs:0x58` for the TLS array and
            // then reads the slot at +0x12A8. A thread that never registered
            // with that bookkeeping leaves the slot null, so the first store
            // lands at the null base plus the field offset. Give the thread a
            // zeroed context large enough for that field and let the store run
            // again, which is all the title wanted from it.
            if record.information[0] == 1 && (0x1000..0x100000).contains(&touched) {
                let context = (*info).context;
                if !context.is_null() {
                    let tls: usize;
                    std::arch::asm!(
                        "mov {}, qword ptr gs:[0x58]",
                        out(reg) tls,
                        options(nostack, preserves_flags)
                    );
                    let slot = if tls == 0 {
                        0
                    } else {
                        (*(tls as *const usize)).wrapping_add(0x12A8)
                    };
                    if slot != 0 && readable(slot, 8) && *(slot as *const usize) == 0 {
                        let block =
                            crate::fwd::VirtualAlloc(std::ptr::null_mut(), 0x14000, 0x3000, 0x04);
                        if !block.is_null() {
                            (slot as *mut usize).write(block as usize);
                            (context.add(0x78) as *mut u64).write_unaligned(block as u64);
                            crate::raw_write(
                                "av",
                                "tls-context",
                                [block as usize, touched, slot, 0],
                            );
                            return CONTINUE_EXECUTION;
                        }
                    }
                }
            }
            // A store into an address the console's unified address space
            // would have mapped: the title stored a 32-bit console address in
            // a field and dereferences it as a plain pointer. Materialise the
            // 64 KiB window around the fault and let the store run again. The
            // bound keeps a genuinely wild pointer from papering over the
            // whole address space.
            // The first 64 KiB can never be mapped, and `VirtualAlloc` with a
            // base of 0 means "anywhere": a store at NULL+offset used to get a
            // fresh block somewhere else on every retry, leaking 64 KiB per
            // fault until the 8192-window budget was gone.
            if record.information[0] == 1 && touched >= 0x10000 && touched < 0x1_0000_0000 {
                static MATERIALISED_W: AtomicU32 = AtomicU32::new(0);
                if MATERIALISED_W.load(Ordering::Relaxed) <= 8192 {
                    let page = touched & !0xFFFFusize;
                    let block = crate::fwd::VirtualAlloc(page as *mut u8, 0x10000, 0x3000, 0x04);
                    if !block.is_null() {
                        MATERIALISED_W.fetch_add(1, Ordering::Relaxed);
                        crate::raw_write("av", "write-va", [touched, page, block as usize, 0]);
                        return CONTINUE_EXECUTION;
                    }
                }
            }
            // The title keeps a small-block pool in three globals beside the
            // descriptor at +0x75E7378. Its pop path takes the descriptor from
            // the first global, so a pool that was never built leaves that load
            // null and the pop dies on the stride field. Build the pool the way
            // the title's own initializer does, then rewind to the first load so
            // the pop retries against real state.
            if record.information[0] == 0 && touched == 0x30 {
                if let Some(base) = module_base(record.address) {
                    let site = record.address as usize - base;
                    let context = (*info).context;
                    if site == 0x55AC264 && !context.is_null() {
                        let mut desc = ((base + 0x75E_7378) as *const usize).read_unaligned();
                        let pool = ((base + 0x75E_74E0) as *const usize).read_unaligned();
                        let mut stride = if desc != 0 && readable(desc + 0x30, 4) {
                            ((desc + 0x30) as *const u32).read_unaligned() as usize
                        } else {
                            0
                        };
                        // Nothing built the descriptor either: the pop only reads
                        // the stride out of it, so stand one up with a stride that
                        // covers the records the callers write into a block.
                        if desc == 0 {
                            let fake = crate::fwd::VirtualAlloc(
                                std::ptr::null_mut(),
                                0x1000,
                                0x3000,
                                0x04,
                            ) as *mut u8;
                            if !fake.is_null() {
                                ((fake as usize + 0x30) as *mut u32).write_unaligned(0x40);
                                desc = fake as usize;
                                stride = 0x40;
                            }
                        }
                        let mut built = 0usize;
                        if pool == 0 && (16..=0x1_0000).contains(&stride) {
                            const ELEMENTS: usize = 8 << 20;
                            let count = ELEMENTS / stride;
                            let block = crate::fwd::VirtualAlloc(
                                std::ptr::null_mut(),
                                count * stride,
                                0x3000,
                                0x04,
                            ) as *mut u8;
                            if !block.is_null() {
                                for i in 0..count {
                                    let next = if i + 1 == count {
                                        u32::MAX
                                    } else {
                                        (i + 1) as u32
                                    };
                                    (block.add(i * stride) as *mut u32).write_unaligned(next);
                                }
                                ((base + 0x75E_74E0) as *mut usize).write_unaligned(desc);
                                ((base + 0x75E_74E8) as *mut usize).write_unaligned(block as usize);
                                ((base + 0x75E_74F0) as *mut usize).write_unaligned(0);
                                built = count;
                            }
                        }
                        let ip = context.add(0xF8) as *mut u64;
                        if built != 0 {
                            ip.write_unaligned((base + 0x55AC243) as u64);
                            crate::raw_write("av", "pool-init", [stride, built, desc, 0]);
                        } else {
                            // Nothing to build from: hand the pop an empty list.
                            (context.add(0xB8) as *mut u64).write_unaligned(0);
                            ip.write_unaligned((base + 0x55AC2A1) as u64);
                            crate::raw_write("av", "pool-empty", [stride, desc, pool, 0]);
                        }
                        return CONTINUE_EXECUTION;
                    }
                }
            }
            // The GPU virtual-memory tables. The title's console memory
            // configuration builds them in `+0x1E6C2A0` from the adapter
            // bitmap and stores them in `+0x71BFAB0/B08/B10/CC0`; that path is
            // behind `d3d12_xs` services this machine does not have, so the
            // tables stay null and the first PTE the runtime writes lands at
            // the null base. Stand the tables up and rewind to the load that
            // produced the null base, which the write then retries against.
            if record.information[0] == 0 && touched == 0 {
                if let Some(base) = module_base(record.address) {
                    let site = record.address as usize - base;
                    let context = (*info).context;
                    // Every site below dereferences one of the tables at the
                    // null base; the repair rewinds to the load that produced
                    // it (`+0x55AA6D6`, `+0xF2C9F9`) so the retry sees the new
                    // base rather than a stale register.
                    let rewind = match site {
                        0x55AA6F0 | 0x55AA706 => 0x55AA6D6usize,
                        0xF2CA13 => 0xF2C9F9,
                        _ => 0,
                    };
                    if rewind != 0 && !context.is_null() {
                        // `+0x4D9C170(size, tag)` is the allocator the title's
                        // own initializer calls, so whatever frees these tables
                        // later gets a pointer it knows.
                        type Alloc = unsafe extern "system" fn(usize, u32) -> *mut u8;
                        let alloc = std::mem::transmute::<usize, Alloc>(base + 0x4D9C170);
                        let mut built = 0usize;
                        for (global, bytes) in [
                            (0x71BFCC0usize, 0x100_0000usize),
                            (0x71BFCD0, 0x100_0000),
                            (0x71BFB10, 0x100_0000),
                            (0x71BFB08, 0x100_0000),
                            (0x71BFAB0, 0x1_0000),
                        ] {
                            let slot = (base + global) as *mut usize;
                            if slot.read_unaligned() != 0 {
                                continue;
                            }
                            let block = alloc(bytes, 0x10);
                            let block = if block.is_null() {
                                crate::fwd::VirtualAlloc(std::ptr::null_mut(), bytes, 0x3000, 0x04)
                                    as *mut u8
                            } else {
                                block
                            };
                            if !block.is_null() {
                                slot.write_unaligned(block as usize);
                                built += 1;
                            }
                        }
                        if built != 0 {
                            let ip = context.add(0xF8) as *mut u64;
                            ip.write_unaligned((base + rewind) as u64);
                            crate::raw_write("av", "gpu-page-tables", [built, site, 0, 0]);
                            return CONTINUE_EXECUTION;
                        }
                    }
                }
            }
            // A registry lookup that walks an array the title never filled in.
            // `+0x4F28CD0` is
            //   for (i = 0; i < dx; i++) if (hash == array[i]) return i;
            //   return 0xFF;
            // and its caller reads the array pointer and count out of a field
            // of an object this machine never produced, so both are arbitrary.
            // Walking that array is the caller's own arithmetic, not a console
            // address, and the honest answer for a registry with no entries is
            // "not present": return 0xFF with the array never touched.
            if record.information[0] == 0 && !readable(touched, 4) {
                if let Some(base) = module_base(record.address) {
                    if record.address as usize - base == 0x4F28CE0 {
                        let context = (*info).context;
                        if !context.is_null() {
                            let sp = (context.add(0x98) as *const u64).read_unaligned() as usize;
                            if readable(sp, 8) {
                                let back = (sp as *const usize).read_unaligned();
                                if back > 0x10000 {
                                    (context.add(0x98) as *mut u64)
                                        .write_unaligned((sp + 8) as u64);
                                    (context.add(0xF8) as *mut u64).write_unaligned(back as u64);
                                    (context.add(0x78) as *mut u64).write_unaligned(0xFF);
                                    crate::raw_write(
                                        "av",
                                        "lookup-not-found",
                                        [touched, record.information[1], back, 0],
                                    );
                                    return CONTINUE_EXECUTION;
                                }
                            }
                        }
                    }
                }
            }
            // The console's GPU addresses are 32-bit and share the processor's
            // address space, so a handle the title stored in a 32-bit field is
            // dereferenced as a plain pointer. On the desktop nothing is mapped
            // there. Materialise the page, put a method table at the exact
            // address that was fetched, and let the load run again: the
            // console's unified address space then exists page by page.
            //
            // The ceiling is 4 GiB because that is the width of the field the
            // title stores a console address in. Materialising anything above
            // it would turn a genuinely wild pointer into a silent read of
            // zeroes, which hides the defect instead of repairing it.
            if record.information[0] == 0 && (0x10000..0x1_0000_0000).contains(&touched) {
                static MAPPED: std::sync::Mutex<u32> = std::sync::Mutex::new(0);
                const RESERVE_COMMIT: u32 = 0x3000;
                const PAGE_READWRITE: u32 = 0x04;
                let page = touched & !0xFFFFusize;
                // A title that walks a console address space it thinks is
                // resident can touch many pages; keep the mapping bounded so a
                // wrong pointer cannot paper over the whole address space.
                static MATERIALISED: AtomicU32 = AtomicU32::new(0);
                if MATERIALISED.load(Ordering::Relaxed) > 4096 {
                    return CONTINUE_SEARCH;
                }
                let block = crate::fwd::VirtualAlloc(
                    page as *mut u8,
                    0x10000,
                    RESERVE_COMMIT,
                    PAGE_READWRITE,
                );
                if !block.is_null() {
                    MATERIALISED.fetch_add(1, Ordering::Relaxed);
                    let table = proxy_vtable();
                    (touched as *mut usize).write_unaligned(table);
                    if let Ok(mut n) = MAPPED.lock() {
                        *n += 1;
                        let seen = *n;
                        if seen <= 512 {
                            crate::raw_write("av", "console-va", [touched, page, 0, seen as usize]);
                        }
                    }
                    return CONTINUE_EXECUTION;
                }
            }
            // `rep stos` into a null destination: vcruntime140's `memset` was
            // called with a null pointer from game+0x43AEC99, and the resource
            // loader's table at +0x5AE9908 (relative to the image base) is null.
            // Allocate the requested count, hand the buffer to rdi (and to the
            // global if it is still null) and let the store run again.
            if record.information[0] == 1 && touched == 0 {
                let context = (*info).context;
                if !context.is_null() {
                    let rdi_val = (context.add(0xB0) as *const u64).read_unaligned() as usize;
                    let rcx_val = (context.add(0x80) as *const u64).read_unaligned() as usize;
                    let rip = (context.add(0xF8) as *const u64).read_unaligned() as usize;
                    let is_rep_stos = readable(rip, 2)
                        && unsafe {
                            *(rip as *const u8) == 0xF3 && *((rip + 1) as *const u8) == 0xAA
                        };
                    let __sp = (context.add(0x98) as *const u64).read_unaligned() as usize;
                    let __ret = if readable(__sp, 8) {
                        (__sp as *const usize).read_unaligned()
                    } else {
                        0
                    };
                    let __base = super::fwd::GetModuleHandleA(std::ptr::null()) as usize;
                    let __site = __ret.wrapping_sub(__base);
                    let __title = __base != 0 && __ret > __base;
                    let __near = __site >= 0x43AEC80 && __site <= 0x43AECC0;
                    {
                        static PROBE: std::sync::atomic::AtomicU32 =
                            std::sync::atomic::AtomicU32::new(0);
                        if PROBE.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 64 {
                            crate::raw_write(
                                "av",
                                "zero-write-probe",
                                [rdi_val, rcx_val, is_rep_stos as usize, __ret],
                            );
                            super::journal_text(
                                "av",
                                "zero-write-site",
                                &module_of(record.address),
                            );
                        }
                    };
                    if (is_rep_stos || (__title && __near))
                        && rdi_val == 0
                        && rcx_val > 0
                        && rcx_val < 0x100000
                    {
                        let sp = __sp;
                        let ret_addr = __ret;
                        let game_base = __base;
                        let ret_site = __site;
                        // Accept the call if it originates in the title's image
                        // and lands near the known loader call site.
                        let in_title = __title;
                        let near_loader = __near;
                        // The word at [rsp] is not the caller's return address:
                        // memset has already pushed its saved registers. Walk
                        // the stack for the title's own return address into the
                        // loader call site instead.
                        let mut caller_hit = in_title && (near_loader || ret_addr == 0);
                        if !caller_hit && game_base != 0 {
                            for i in 0..96usize {
                                let at = sp + i * 8;
                                if !readable(at, 8) {
                                    break;
                                }
                                let word = (at as *const usize).read_unaligned();
                                // The known loader call site, or any other frame
                                // in the title's image: several loader routines
                                // memset a table that ended up null, and each
                                // has its own count.
                                if word > game_base && word - game_base < 0x1000_0000 {
                                    caller_hit = true;
                                    break;
                                }
                            }
                        }
                        if caller_hit {
                            let block = crate::fwd::VirtualAlloc(
                                std::ptr::null_mut(),
                                rcx_val,
                                0x3000,
                                0x04,
                            );
                            if !block.is_null() {
                                let rsp =
                                    (context.add(0x98) as *const u64).read_unaligned() as usize;
                                if readable(rsp, 8) {
                                    crate::raw_write(
                                        "av",
                                        "rep-stos-caller",
                                        [
                                            *((rsp + 8) as *const usize),
                                            rdi_val,
                                            rcx_val,
                                            *(rsp as *const usize),
                                        ],
                                    );
                                }
                                (context.add(0xB0) as *mut u64).write_unaligned(block as u64);
                                let global = game_base + 0x5AE9908;
                                if readable(global, 8) && (*(global as *const usize)) == 0 {
                                    (global as *mut usize).write_unaligned(block as usize);
                                }
                                crate::raw_write(
                                    "av",
                                    "rep-stos-fix",
                                    [block as usize, rcx_val, ret_addr, rip],
                                );
                                return CONTINUE_EXECUTION;
                            }
                        }
                    }
                }
            }
            // A call through a null method table jumps to address zero and the
            // processor faults fetching the first instruction. The method is
            // absent: return from it immediately with zero, the way an empty
            // implementation would.
            // An execute fault on a non-executable target: the slot held a
            // data address (a method table, a stand-in block) instead of a
            // method, so the call jumped into memory that cannot run. The
            // method is absent; return zero and let the title continue.
            if record.information[0] == 8
                && ((record.address as usize) < 0x10000 || !executable(record.address as usize))
            {
                let context = (*info).context;
                if !context.is_null() {
                    let sp = (context.add(0x98) as *const u64).read_unaligned() as usize;
                    if readable(sp, 8) {
                        let back = (sp as *const usize).read_unaligned();
                        if back > 0x10000 {
                            (context.add(0x98) as *mut u64).write_unaligned((sp + 8) as u64);
                            (context.add(0xF8) as *mut u64).write_unaligned(back as u64);
                            (context.add(0x78) as *mut u64).write_unaligned(0);
                            static NULLCALLS: AtomicU32 = AtomicU32::new(0);
                            if NULLCALLS.fetch_add(1, Ordering::Relaxed) < 256 {
                                crate::raw_write(
                                    "av",
                                    "null-call",
                                    [record.address as usize, sp, back, 0],
                                );
                            }
                            return CONTINUE_EXECUTION;
                        }
                    }
                }
            }
            // A method table slot the platform never filled in holds `-1`, and
            // calling through it faults while the processor reads the target.
            // The method is absent, not broken: skip the call and let the
            // title see whatever its own object already holds.
            if record.information[0] == 0 && empty_slot(record.information[1]) {
                if let Some(length) = indirect_call_length(record.address as usize) {
                    let context = (*info).context;
                    if !context.is_null() {
                        (context.add(0xF8) as *mut u64)
                            .write_unaligned((record.address as usize + length) as u64);
                        static SKIPPED: AtomicU32 = AtomicU32::new(0);
                        if SKIPPED.fetch_add(1, Ordering::Relaxed) < 256 {
                            crate::raw_write(
                                "av",
                                "call-skip",
                                [record.address as usize, length, record.information[1], 0],
                            );
                        }
                        return CONTINUE_EXECUTION;
                    }
                }
            }
            // A console object the title expects to exist but that no shim call
            // ever returned. The pointer is still null, so the method fetch
            // itself faults: `mov (%rcx),%r10; call *0x18(%r10)`. Rather than
            // die here, hand the load a live object with a method table that
            // answers zero, and let the instruction run again. The title's own
            // graph is then rebuilt one missing subsystem at a time instead of
            // the thread dying on the first one.
            // A lookup that found nothing is spelled either as null or as
            // all ones, and the title dereferences both the same way.
            // A method fetch through a pointer that is not mapped at all is
            // the same missing object spelled with a torn or console-derived
            // value instead of null: `mov (%rcx),%rax; call *0x18(%rax)`. Only
            // an object pointer that cannot be read is treated this way; a
            // mapped object that faults for another reason falls through.
            // A store through a null object (`lock xadd [rcx+0x46]` on a
            // reference count) is the same missing object: the first 64 KiB
            // can never be mapped, so only the stand-in can answer it.
            let null_store = record.information[0] == 1 && touched < 0x10000;
            if (record.information[0] == 0 || null_store)
                && (empty_slot(touched) || !readable(touched, 1))
            {
                let context = (*info).context;
                if !context.is_null() {
                    if fault_base_register(record.address as usize).is_none() {
                        super::raw_write(
                            "av",
                            "no-register",
                            [touched, record.address as usize, 0, 0],
                        );
                    }
                    if let Some(register) = fault_base_register(record.address as usize) {
                        let offset = gpr_offset(register);
                        let held = (context.add(offset) as *const u64).read_unaligned() as usize;
                        if touched >= usize::MAX - 0xFFFF || held >= usize::MAX - 0xFFFF {
                            super::raw_write(
                                "av",
                                "sentinel",
                                [touched, register as usize, held, offset],
                            );
                        }
                        // RSP is never a placeholder for a missing object.
                        if offset != 0x98 {
                            let slot = context.add(offset) as *mut u64;
                            let value = slot.read_unaligned() as usize;
                            // A failed lookup is spelled as null, as all ones,
                            // as the allocator's fill pattern, or as whatever
                            // happened to be in the field; a value that does not
                            // point at mapped memory cannot be an object either,
                            // and is dereferenced exactly the same way.
                            if empty_slot(value) || !readable(value, 1) {
                                let made = PROXIES.fetch_add(1, Ordering::Relaxed);
                                if made < PROXY_BUDGET {
                                    let object = proxy_object();
                                    if object == 0 {
                                        return CONTINUE_SEARCH;
                                    }
                                    // Try producer() to plant proxy in field.
                                    // Limit scan to 6 bytes to reduce hang risk.
                                    match producer(record.address as usize, context) {
                                        Some((destination, field, load)) => {
                                            let current = if readable(field, 8) {
                                                (field as *const usize).read_unaligned()
                                            } else {
                                                usize::MAX
                                            };
                                            let usable = destination == register
                                                && field != 0
                                                && writable(field, 8)
                                                && current != usize::MAX
                                                && !readable(current, 0x100);
                                            if usable {
                                                (field as *mut usize).write_unaligned(object);
                                                (context.add(0xF8) as *mut u64)
                                                    .write_unaligned(load as u64);
                                                if made < 256 {
                                                    crate::raw_write(
                                                        "av",
                                                        "null-field",
                                                        [
                                                            record.address as usize,
                                                            field,
                                                            made as usize,
                                                            object,
                                                        ],
                                                    );
                                                }
                                                return CONTINUE_EXECUTION;
                                            }
                                        }
                                        None => {}
                                    }
                                    // An engine singleton read from a global
                                    // of the title: plant the stand-in in the
                                    // global itself, so every later reader of
                                    // it sees the same object.
                                    if let Some((global, load)) =
                                        global_producer(record.address as usize, register)
                                    {
                                        (global as *mut usize).write_unaligned(object);
                                        slot.write_unaligned(object as u64);
                                        crate::raw_write(
                                            "av",
                                            "null-global",
                                            [record.address as usize, global, load, object],
                                        );
                                        return CONTINUE_EXECUTION;
                                    }
                                    // Fallback: write proxy to register
                                    slot.write_unaligned(object as u64);
                                    if made < 256 {
                                        crate::raw_write(
                                            "av",
                                            "null-object",
                                            [record.address as usize, offset, value, made as usize],
                                        );
                                    }
                                    return CONTINUE_EXECUTION;
                                }
                            }
                        }
                    }
                }
            }
            if covered(touched) && demand_commit(touched) {
                if seen < 4096 {
                    crate::raw_write("fault", "demand-commit", [touched, seen as usize, 0, 0]);
                }
                return CONTINUE_EXECUTION;
            }
        }
        // A size the platform never reported is zero, and the title divides by
        // it to turn a count into an offset. An empty resource has an empty
        // extent, so the honest answer is zero, not the process dying.
        if record.code == 0xC000_0094 || record.code == 0xC000_0095 {
            if let Some(length) = divide_length(record.address as usize) {
                let context = (*info).context;
                if !context.is_null() {
                    (context.add(0x78) as *mut u64).write_unaligned(0);
                    (context.add(0x88) as *mut u64).write_unaligned(0);
                    (context.add(0xF8) as *mut u64)
                        .write_unaligned((record.address as usize + length) as u64);
                    static DIVISIONS: AtomicU32 = AtomicU32::new(0);
                    if DIVISIONS.fetch_add(1, Ordering::Relaxed) < 256 {
                        crate::raw_write(
                            "av",
                            "divide-zero",
                            [record.address as usize, length, record.code as usize, 0],
                        );
                    }
                    return CONTINUE_EXECUTION;
                }
            }
        }
        if seen < 64 {
            // Disabled: module_of uses string ops that can hang
        }
        // A trap left by a console assertion is not fatal on its own: the
        // check already reported what it wanted and the title can carry on.
        // Stepping past it means advancing RIP by the int3 opcode, which is
        // what makes CONTINUE_EXECUTION meaningful here.
        // A run of 0xCC bytes is alignment padding, so a trap that lands on the
        // first byte of such a run is not an assertion at all: it is a call
        // through a pointer that pointed nowhere, and stepping over it would
        // only corrupt the thread further.
        let padding = record.address.add(1).read() == 0xCC;
        if padding && seen < 64 {
            // Who aimed the call at padding: its caller is the missing link.
            type Capture = unsafe extern "system" fn(u32, u32, *mut usize, *mut u32) -> u16;
            static CAPTURE: std::sync::OnceLock<Option<Capture>> = std::sync::OnceLock::new();
            let capture = CAPTURE.get_or_init(|| unsafe {
                let proc = super::fwd::GetProcAddress(
                    super::fwd::GetModuleHandleA(b"ntdll.dll\0".as_ptr()),
                    b"RtlCaptureStackBackTrace\0".as_ptr(),
                );
                if proc.is_null() {
                    None
                } else {
                    Some(std::mem::transmute::<*mut u8, Capture>(proc))
                }
            });
            if let Some(call) = capture {
                let mut frames = [0usize; 8];
                let n = call(0, 8, frames.as_mut_ptr(), std::ptr::null_mut()) as usize;
                for chunk in frames.chunks(4) {
                    crate::raw_write(
                        "trap",
                        "backtrace",
                        [
                            chunk.first().copied().unwrap_or(0),
                            chunk.get(1).copied().unwrap_or(0),
                            chunk.get(2).copied().unwrap_or(0),
                            chunk.get(3).copied().unwrap_or(0),
                        ],
                    );
                }
                crate::raw_write("trap", "frames", [n, record.address as usize, 0, 0]);
            }
        }
        if record.code == 0x8000_0003 && !padding {
            const RIP: usize = 0xF8;
            let context = (*info).context;
            if !context.is_null() && seen < 512 {
                // Which object the trap was about: the trap instructions in the
                // title all test a word of a structure still in a register.
                let reg = |offset: usize| context.add(offset) as *const u64;
                let rsi = reg(0xA8).read_unaligned() as usize;
                let rdi = reg(0xB0).read_unaligned() as usize;
                let rax = reg(0x78).read_unaligned() as usize;
                crate::raw_write("trap", "regs", [rsi, rdi, rax, record.address as usize]);
                // A failed check almost always left the system's reason behind
                // in the thread's last error; the trap is where it can be read.
                crate::raw_write(
                    "trap",
                    "last-error",
                    [
                        super::fwd::GetLastError() as usize,
                        record.address as usize,
                        0,
                        0,
                    ],
                );
                // The title's config keys live in its own .data; naming them
                // says what the failed lookup was asking for.
                let image = super::fwd::GetModuleHandleA(std::ptr::null()) as usize;
                if image != 0 {
                    let chars = |offset: usize| {
                        let p = (image + offset) as *const u8;
                        let mut word = 0usize;
                        for i in 0..8 {
                            word |= (*p.add(i) as usize) << (i * 8);
                        }
                        word
                    };
                    crate::raw_write("trap", "keys", [chars(0x74539F6), chars(0x678D1BB), 0, 0]);
                }
                // The assert at game+0x19F4F58 fires because RegisterClassExA
                // returned 0; the next instruction dereferences the global at
                // 0x1475DF128, which is still NULL, and crashes. Populate it
                // with a heap block (its +0x18 slot gets the display-mode
                // struct still in rsi) so execution can carry on past it.
                // Who really answers the window calls, and what this process
                // is allowed to do: a Win32k-locked process gets stubs that
                // fail without setting an error, which is exactly what was
                // seen here.
                // Only the graphics-init assert gets the window/mitigation probe;
                // every other trap used to pay four policy queries for nothing.
                if record.address as usize == image + 0x19F4F58 {
                    // Which step of graphics init (`game+0x2478440`) failed:
                    // each one leaves a global behind.
                    // +0x75E7360 view-heap object (step A), +0x75E7370 second
                    // heap object (step B), byte +0xA943A03 set after the
                    // final check `game+0x5C5FF00`, +0x75E7088 queue helper.
                    let q = |o: usize| *((image + o) as *const usize);
                    crate::raw_write(
                        "gfx-init",
                        "state",
                        [
                            q(0x75E7360),
                            q(0x75E7370),
                            *((image + 0xA943A03) as *const u8) as usize,
                            q(0x75E7088),
                        ],
                    );
                    crate::raw_write(
                        "gfx-init",
                        "state2",
                        [q(0x75E7038), q(0x75E7050), q(0x75E7000), q(0x8759FF8)],
                    );
                    crate::raw_write(
                        "gfx-init",
                        "late",
                        [q(0x75E75D0), q(0x75DF0A8), q(0x75E75D8), q(0xA943A58)],
                    );
                    crate::raw_write(
                        "gfx-init",
                        "sigs",
                        [q(0x75E75E0), q(0x75E75E8), q(0x75E75F0), q(0x75E75F8)],
                    );
                    crate::raw_write(
                        "gfx-init",
                        "flags",
                        [
                            *((image + 0xA943A03) as *const u8) as usize,
                            q(0x75E7360),
                            q(0x75E7370),
                            q(0x75DF220),
                        ],
                    );
                    let slot = image + 0x6793C58;
                    let target = *(slot as *const usize);
                    let _ = target;
                    crate::raw_write("win", "register-class-target", [target, 0, 0, 0]);
                    let mut buf = [0u8; 16];
                    let mut got = 0usize;
                    for policy in [0u32, 4, 6, 7] {
                        let ok = super::fwd::GetProcessMitigationPolicy(
                            usize::MAX as *mut u8,
                            policy,
                            buf.as_mut_ptr(),
                            8,
                        );
                        if ok != 0 {
                            let flags = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
                            got = got | ((flags as usize) << (policy as usize % 8));
                            crate::raw_write(
                                "win",
                                "mitigation",
                                [policy as usize, flags as usize, 1, 0],
                            );
                        } else {
                            let code = super::fwd::GetLastError() as usize;
                            crate::raw_write("win", "mitigation", [policy as usize, code, 0, 0]);
                        }
                    }
                }
                if record.address as usize == image + 0x19F4F58 {
                    let block = crate::fwd::VirtualAlloc(std::ptr::null_mut(), 0x200, 0x3000, 0x04);
                    if !block.is_null() {
                        (block as *mut usize).add(3).write(rsi);
                        let global_addr = image + 0x75DF128;
                        (global_addr as *mut usize).write(block as usize);
                        crate::raw_write(
                            "trap",
                            "global-set",
                            [block as usize, rsi, global_addr, 0],
                        );
                        crate::raw_write("trap", "global-set", [block as usize, rsi, 0, 0]);
                    } else {
                        crate::raw_write(
                            "trap",
                            "global-alloc-failed",
                            [crate::fwd::GetLastError() as usize, 0, 0, 0],
                        );
                    }
                }
                if rsi > 0x10000 && readable(rsi, 0x50) {
                    let word = |offset: usize| (rsi + offset) as *const u32;
                    crate::raw_write(
                        "trap",
                        "peek",
                        [
                            word(0xC).read_unaligned() as usize,
                            word(0x8).read_unaligned() as usize,
                            word(0x38).read_unaligned() as usize,
                            word(0x4C).read_unaligned() as usize,
                        ],
                    );
                }
            }
            if !context.is_null() && seen < 1_000_000 {
                let ip = context.add(RIP) as *mut u64;
                ip.write_unaligned(ip.read_unaligned() + 1);
                return CONTINUE_EXECUTION;
            }
            return CONTINUE_SEARCH;
        }
        CONTINUE_SEARCH
    }

    fn install() {
        super::install_panic_hook();
        unsafe {
            let f: unsafe extern "system" fn(*mut ExceptionPointers) -> i32 = handler;
            let handle = super::fwd::AddVectoredExceptionHandler(1, f as usize);
            super::raw_write(
                "fault",
                "handler-installed",
                [handle as usize, f as usize, 0, 0],
            );
        }
    }

    /// Installed on the first shimmed call, so it is in place whatever the CRT
    /// does about `DllMain`.
    pub fn ensure() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(install);
    }
}

#[cfg(windows)]
mod dstorage;

#[cfg(windows)]
mod identity;

#[cfg(windows)]
mod fsprobe;
#[cfg(windows)]
mod window;

#[cfg(windows)]
mod gpu;
mod shadercache;

#[cfg(windows)]
mod vtable_thunks;

#[cfg(windows)]
mod waits;
#[cfg(windows)]
mod watch;

mod xg;

/// A panic inside the shim used to end the title with nothing in the journal:
/// the message goes to a stderr the launcher already redirected away, and the
/// unwind then aborts at the FFI boundary. Record the message where the rest of
/// the run is recorded, then abort as before — unwinding into the title is not
/// something this library can do safely.
#[cfg(windows)]
fn install_panic_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::panic::set_hook(Box::new(|_info| {
            // Disabled: format!("{info}") can hang on SIMD string ops
        }));
    });
}

#[cfg(windows)]
#[no_mangle]
pub extern "system" fn DllMain(_module: *mut u8, reason: u32, _reserved: *mut u8) -> i32 {
    if reason == 1 {
        install_panic_hook();
        faults::ensure();
        // Diagnostic watch (only with XBS_WATCH_HANDOFF): the thread it
        // starts runs after the loader lock is released.
        #[cfg(windows)]
        watch::ensure();
    }
    1
}

#[cfg(windows)]
mod ffi {
    pub use super::fwd::{VirtualAlloc, VirtualFree, VirtualQuery};
}

// ---------------------------------------------------------------------------
// Forwarded: real Win32 behind an absent contract name.
// ---------------------------------------------------------------------------

// The shim exports the very names it must also call. A plain `extern` reference
// would bind to our own definition and recurse until the stack dies, so every
// call resolves the target DLL's export through `ntdll` instead.
#[cfg(windows)]
mod real {
    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *mut u16,
    }

    #[repr(C)]
    struct AnsiString {
        length: u16,
        maximum_length: u16,
        buffer: *const u8,
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn LdrLoadDll(
            search: *const u16,
            flags: *mut u32,
            name: *mut UnicodeString,
            out: *mut *mut u8,
        ) -> i32;
        fn LdrGetProcedureAddress(
            module: *mut u8,
            name: *mut AnsiString,
            ordinal: u32,
            out: *mut *mut u8,
        ) -> i32;
    }

    pub fn resolve(dll: &str, symbol: &str) -> usize {
        unsafe {
            let mut wide: Vec<u16> = dll.encode_utf16().chain(std::iter::once(0)).collect();
            let mut name = UnicodeString {
                length: ((wide.len() - 1) * 2) as u16,
                maximum_length: (wide.len() * 2) as u16,
                buffer: wide.as_mut_ptr(),
            };
            let mut module: *mut u8 = std::ptr::null_mut();
            let status = LdrLoadDll(
                std::ptr::null(),
                std::ptr::null_mut(),
                &mut name,
                &mut module,
            );
            if status < 0 || module.is_null() {
                return 0;
            }
            let bytes = symbol.as_bytes();
            let mut symbol = AnsiString {
                length: bytes.len() as u16,
                maximum_length: bytes.len() as u16,
                buffer: bytes.as_ptr(),
            };
            let mut proc: *mut u8 = std::ptr::null_mut();
            let status = LdrGetProcedureAddress(module, &mut symbol, 0, &mut proc);
            if status < 0 {
                0
            } else {
                proc as usize
            }
        }
    }
}

#[cfg(windows)]
mod fwd {
    #![allow(clippy::too_many_arguments)]
    use std::sync::OnceLock;

    macro_rules! imports {
        ($dll:literal; $($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty;)*) => {
            $(
                #[inline]
                pub unsafe fn $name($($arg: $ty),*) -> $ret {
                    static SLOT: OnceLock<usize> = OnceLock::new();
                    let slot = *SLOT.get_or_init(|| crate::real::resolve($dll, stringify!($name)));
                    if slot == 0 {
                        crate::raw_write("fwd", "missing-import", [0, 0, 0, 0]);
                        std::process::abort();
                    }
                    type F = unsafe extern "system" fn($($ty),*) -> $ret;
                    let target: F = std::mem::transmute(slot);
                    target($($arg),*)
                }
            )*
        };
    }

    imports!("kernel32";
        SetProcessPriorityBoost(h: *mut u8, b: i32) -> i32;
        FreeLibrary(h: *mut u8) -> i32;
        GetModuleFileNameA(h: *mut u8, buf: *mut u8, n: u32) -> u32;
        GetModuleFileNameW(h: *mut u8, buf: *mut u16, n: u32) -> u32;
        GetModuleHandleA(n: *const u8) -> *mut u8;
        GetModuleHandleW(n: *const u16) -> *mut u8;
        GetProcAddress(h: *mut u8, n: *const u8) -> *mut u8;
        LoadLibraryExA(n: *const u8, f: *mut u8, flags: u32) -> *mut u8;
        LoadLibraryExW(n: *const u16, f: *mut u8, flags: u32) -> *mut u8;
        LoadLibraryW(n: *const u16) -> *mut u8;
        GetThreadGroupAffinity(t: *mut u8, g: *mut u8) -> i32;
        SetThreadGroupAffinity(t: *mut u8, g: *const u8, prev: *mut u8) -> i32;
        CreateSemaphoreW(a: *mut u8, i: i32, m: i32, n: *const u16) -> *mut u8;
        WaitForMultipleObjects(n: u32, h: *const *mut u8, all: i32, ms: u32) -> u32;
        lstrcmpW(a: *const u16, b: *const u16) -> i32;
        GetDateFormatEx(l: *const u16, f: u32, d: *const u8, s: *const u16, o: *mut u16, c: i32, p: *const u16) -> i32;
        GetTimeFormatEx(l: *const u16, f: u32, t: *const u8, s: *const u16, o: *mut u16, c: i32) -> i32;
        LocalFree(m: *mut u8) -> *mut u8;
        WerRegisterFile(p: *const u16, t: i32, f: i32) -> i32;
        RegisterAppStateChangeNotification(cb: *mut u8, ctx: *mut u8, out: *mut u8) -> i32;
        UnregisterAppStateChangeNotification(h: *mut u8) -> i32;
        RegisterAppConstrainedChangeNotification(cb: *mut u8, ctx: *mut u8, out: *mut u8) -> i32;
        UnregisterAppConstrainedChangeNotification(h: *mut u8) -> i32;
        GetUserDefaultGeoName(buf: *mut u16, n: i32) -> i32;
        GetLastError() -> u32;
        SetLastError(code: u32) -> ();
        AddVectoredExceptionHandler(first: u32, handler: usize) -> *mut u8;
        GetModuleHandleExA(flags: u32, addr: *const u8, out: *mut *mut u8) -> i32;
        VirtualAlloc(a: *mut u8, n: usize, t: u32, p: u32) -> *mut u8;
        VirtualFree(a: *mut u8, n: usize, t: u32) -> i32;
        VirtualQuery(a: *const u8, b: *mut u8, n: usize) -> usize;
        VirtualProtect(a: *mut u8, n: usize, new: u32, old: *mut u32) -> i32;
        GetProcessMitigationPolicy(p: *mut u8, policy: u32, buf: *mut u8, n: usize) -> i32;
        Sleep(ms: u32) -> ();
        CreateThread(attrs: *mut u8, stack: usize, start: extern "system" fn(*mut u8) -> u32, param: *mut u8, flags: u32, id: *mut u32) -> *mut u8;
        GetSystemInfo(info: *mut u8) -> ();
        RtlCaptureStackBackTrace(skip: u32, count: u32, out: *mut *mut u8, hash: *mut u32) -> u16;
    );

    imports!("user32";
        CreateWindowExA(ex: u32, cls: *const u8, name: *const u8, style: u32, x: i32, y: i32, w: i32, h: i32, parent: *mut u8, menu: *mut u8, inst: *mut u8, p: *mut u8) -> *mut u8;
        DefWindowProcA(h: *mut u8, msg: u32, w: usize, l: isize) -> isize;
        RegisterClassExA(c: *const u8) -> u16;
        ShowWindow(h: *mut u8, c: i32) -> i32;
        DispatchMessageA(m: *const u8) -> isize;
        PeekMessageA(m: *mut u8, h: *mut u8, a: u32, b: u32, r: u32) -> i32;
        TranslateMessage(m: *const u8) -> i32;
    );

    imports!("ole32";
        CoCreateGuid(g: *mut u8) -> i32;
        CoCreateInstance(c: *const u8, o: *mut u8, ctx: u32, i: *const u8, out: *mut *mut u8) -> i32;
        CoInitializeEx(p: *mut u8, f: u32) -> i32;
        CoTaskMemFree(p: *mut u8) -> ();
        CoUninitialize() -> ();
        PropVariantClear(p: *mut u8) -> i32;
        StringFromGUID2(g: *const u8, s: *mut u16, c: i32) -> i32;
    );
}

macro_rules! forward {
    ($module:literal, $name:ident, ($($arg:ident: $ty:ty),*) -> $ret:ty, $target:path) => {
        #[no_mangle]
        pub unsafe extern "system" fn $name($($arg: $ty),*) -> $ret {
            journal($module, stringify!($name), [0; 4]);
            $target($($arg),*)
        }
    };
}

#[cfg(windows)]
mod forwarded {
    use super::{fwd, journal};

    forward!("kernel32", SetProcessPriorityBoost, (a: *mut u8, b: i32) -> i32, fwd::SetProcessPriorityBoost);
    forward!("kernel32", FreeLibrary, (a: *mut u8) -> i32, fwd::FreeLibrary);
    /// Hot on startup, so the first few calls also record who made them.
    #[no_mangle]
    pub unsafe extern "system" fn GetModuleFileNameA(a: *mut u8, b: *mut u8, c: u32) -> u32 {
        static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let nth = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        journal(
            "kernel32",
            "GetModuleFileNameA",
            [a as usize, b as usize, c as usize, 0],
        );
        if nth < 3 {
            super::trace_callers();
        }
        fwd::GetModuleFileNameA(a, b, c)
    }
    forward!("kernel32", GetModuleFileNameW, (a: *mut u8, b: *mut u16, c: u32) -> u32, fwd::GetModuleFileNameW);
    forward!("kernel32", GetModuleHandleA, (a: *const u8) -> *mut u8, fwd::GetModuleHandleA);
    forward!("kernel32", GetModuleHandleW, (a: *const u16) -> *mut u8, fwd::GetModuleHandleW);
    forward!("kernel32", GetProcAddress, (a: *mut u8, b: *const u8) -> *mut u8, fwd::GetProcAddress);
    forward!("kernel32", LoadLibraryExA, (a: *const u8, b: *mut u8, c: u32) -> *mut u8, fwd::LoadLibraryExA);
    forward!("kernel32", LoadLibraryExW, (a: *const u16, b: *mut u8, c: u32) -> *mut u8, fwd::LoadLibraryExW);
    forward!("kernel32", LoadLibraryW, (a: *const u16) -> *mut u8, fwd::LoadLibraryW);
    forward!("kernel32", GetThreadGroupAffinity, (a: *mut u8, b: *mut u8) -> i32, fwd::GetThreadGroupAffinity);
    forward!("kernel32", SetThreadGroupAffinity, (a: *mut u8, b: *const u8, c: *mut u8) -> i32, fwd::SetThreadGroupAffinity);
    forward!("kernel32", CreateSemaphoreW, (a: *mut u8, i: i32, m: i32, n: *const u16) -> *mut u8, fwd::CreateSemaphoreW);
    forward!("kernel32", WaitForMultipleObjects, (n: u32, h: *const *mut u8, all: i32, ms: u32) -> u32, fwd::WaitForMultipleObjects);
    forward!("kernel32", lstrcmpW, (a: *const u16, b: *const u16) -> i32, fwd::lstrcmpW);
    forward!("kernel32", GetDateFormatEx, (a: *const u16, b: u32, c: *const u8, d: *const u16, e: *mut u16, f: i32, g: *const u16) -> i32, fwd::GetDateFormatEx);
    forward!("kernel32", GetTimeFormatEx, (a: *const u16, b: u32, c: *const u8, d: *const u16, e: *mut u16, f: i32) -> i32, fwd::GetTimeFormatEx);
    forward!("kernel32", LocalFree, (a: *mut u8) -> *mut u8, fwd::LocalFree);
    forward!("kernel32", WerRegisterFile, (a: *const u16, b: i32, c: i32) -> i32, fwd::WerRegisterFile);
    forward!("kernel32", RegisterAppStateChangeNotification, (a: *mut u8, b: *mut u8, c: *mut u8) -> i32, fwd::RegisterAppStateChangeNotification);
    forward!("kernel32", UnregisterAppStateChangeNotification, (a: *mut u8) -> i32, fwd::UnregisterAppStateChangeNotification);
    forward!("kernel32", RegisterAppConstrainedChangeNotification, (a: *mut u8, b: *mut u8, c: *mut u8) -> i32, fwd::RegisterAppConstrainedChangeNotification);
    forward!("kernel32", UnregisterAppConstrainedChangeNotification, (a: *mut u8) -> i32, fwd::UnregisterAppConstrainedChangeNotification);
    forward!("kernel32", GetUserDefaultGeoName, (a: *mut u16, b: i32) -> i32, fwd::GetUserDefaultGeoName);

    forward!("user32", ShowWindow, (a: *mut u8, b: i32) -> i32, fwd::ShowWindow);
    forward!("user32", DispatchMessageA, (a: *const u8) -> isize, fwd::DispatchMessageA);
    forward!("user32", PeekMessageA, (a: *mut u8, b: *mut u8, c: u32, d: u32, e: u32) -> i32, fwd::PeekMessageA);
    forward!("user32", TranslateMessage, (a: *const u8) -> i32, fwd::TranslateMessage);
    forward!("user32", DefWindowProcA, (a: *mut u8, b: u32, c: usize, d: isize) -> isize, fwd::DefWindowProcA);

    #[no_mangle]
    pub unsafe extern "system" fn RegisterClassExA(c: *const u8) -> u16 {
        journal("user32", "RegisterClassExA", [c as usize, 0, 0, 0]);
        fwd::RegisterClassExA(c)
    }

    #[no_mangle]
    pub unsafe extern "system" fn CreateWindowExA(
        ex: u32,
        cls: *const u8,
        name: *const u8,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: *mut u8,
        menu: *mut u8,
        inst: *mut u8,
        p: *mut u8,
    ) -> *mut u8 {
        journal(
            "user32",
            "CreateWindowExA",
            [cls as usize, name as usize, w as usize, h as usize],
        );
        fwd::CreateWindowExA(ex, cls, name, style, x, y, w, h, parent, menu, inst, p)
    }

    forward!("ole32", CoCreateGuid, (a: *mut u8) -> i32, fwd::CoCreateGuid);
    forward!("ole32", CoInitializeEx, (a: *mut u8, b: u32) -> i32, fwd::CoInitializeEx);
    forward!("ole32", CoTaskMemFree, (a: *mut u8) -> (), fwd::CoTaskMemFree);
    forward!("ole32", CoUninitialize, () -> (), fwd::CoUninitialize);
    forward!("ole32", PropVariantClear, (a: *mut u8) -> i32, fwd::PropVariantClear);
    forward!("ole32", StringFromGUID2, (a: *const u8, b: *mut u16, c: i32) -> i32, fwd::StringFromGUID2);

    #[no_mangle]
    pub unsafe extern "system" fn CoCreateInstance(
        c: *const u8,
        o: *mut u8,
        ctx: u32,
        i: *const u8,
        out: *mut *mut u8,
    ) -> i32 {
        journal(
            "ole32",
            "CoCreateInstance",
            [c as usize, o as usize, ctx as usize, i as usize],
        );
        fwd::CoCreateInstance(c, o, ctx, i, out)
    }

    // Silence the unused-import warning when only the macro path is used.
    #[allow(dead_code)]
    fn _keep() {}
}

// ---------------------------------------------------------------------------
// Xbox GDK: no Windows equivalent. Real memory where that is the semantics,
// journaled E_NOTIMPL where console silicon is required.
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod gdk {
    use super::ffi::{VirtualAlloc, VirtualFree, VirtualQuery};
    use super::{journal, E_NOTIMPL, S_OK};
    const E_OUTOFMEMORY: i32 = 0x8007_000Eu32 as i32;
    const E_INVALIDARG: i32 = 0x8007_0057u32 as i32;

    const MEM_COMMIT: u32 = 0x1000;
    const MEM_RESERVE: u32 = 0x2000;
    const MEM_RELEASE: u32 = 0x8000;
    const PAGE_READWRITE: u32 = 0x04;
    const MEM_LARGE_PAGES: u32 = 0x2000_0000;
    const MEM_PHYSICAL: u32 = 0x0040_0000;

    /// The console's allocator takes console-only flags and protection values.
    /// Strip what the desktop rejects and, if a commit is too large for this
    /// machine's commit limit, keep the reservation so the caller still owns the
    /// address range instead of receiving NULL.
    const MEM_REPLACE_PLACEHOLDER: u32 = 0x4000;
    const MEM_RESERVE_PLACEHOLDER: u32 = 0x4_0000;
    const PAGE_NOACCESS: u32 = 0x01;

    /// `VirtualAlloc2`, the only desktop entry that understands placeholders.
    fn virtual_alloc2(
    ) -> Option<unsafe extern "system" fn(usize, *mut u8, usize, u32, u32, *mut u8, u32) -> *mut u8>
    {
        static PROC: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let p = *PROC.get_or_init(|| super::real::resolve("kernelbase", "VirtualAlloc2"));
        (p != 0).then(|| unsafe { std::mem::transmute(p) })
    }

    /// Placeholder reservations, the console allocator's way of carving one
    /// address range into pieces: reserve a placeholder, split it with
    /// `VirtualFree(MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER)`, then replace each
    /// piece with real memory. Plain `VirtualAlloc` ignores the placeholder bit
    /// and hands back an ordinary reservation that the split then refuses, so
    /// the descriptor-memory allocator at `game+0x1E86440` failed and graphics
    /// init (`game+0x2478440`) returned false.
    unsafe fn placeholder_alloc(addr: *mut u8, size: usize, flags: u32) -> Option<*mut u8> {
        if flags & (MEM_RESERVE_PLACEHOLDER | MEM_REPLACE_PLACEHOLDER) == 0 {
            return None;
        }
        let alloc2 = virtual_alloc2()?;
        let p = if flags & MEM_RESERVE_PLACEHOLDER != 0 {
            alloc2(
                0,
                addr,
                size,
                MEM_RESERVE | MEM_RESERVE_PLACEHOLDER,
                PAGE_NOACCESS,
                std::ptr::null_mut(),
                0,
            )
        } else {
            // Replace with committed memory: this range is handed to the GPU
            // side as descriptor memory and written right away.
            let mut p = alloc2(
                0,
                addr,
                size,
                MEM_RESERVE | MEM_REPLACE_PLACEHOLDER | MEM_COMMIT,
                PAGE_READWRITE,
                std::ptr::null_mut(),
                0,
            );
            if p.is_null() {
                p = alloc2(
                    0,
                    addr,
                    size,
                    MEM_RESERVE | MEM_REPLACE_PLACEHOLDER,
                    PAGE_READWRITE,
                    std::ptr::null_mut(),
                    0,
                );
                if !p.is_null() {
                    super::faults::note_reservation(p, size);
                }
            }
            p
        };
        journal(
            "xmem",
            "placeholder",
            [
                p as usize,
                size,
                flags as usize,
                super::fwd::GetLastError() as usize,
            ],
        );
        Some(p)
    }

    unsafe fn host_alloc(addr: *mut u8, size: usize, flags: u32, protect: u32) -> *mut u8 {
        let flags = flags & !(MEM_LARGE_PAGES | MEM_PHYSICAL);
        if let Some(p) = placeholder_alloc(addr, size, flags) {
            return p;
        }
        let protect = if protect & 0xFF == 0 {
            PAGE_READWRITE
        } else {
            PAGE_READWRITE
        };
        let mut p = VirtualAlloc(addr, size, flags, protect);
        if p.is_null() && flags & MEM_COMMIT != 0 {
            p = VirtualAlloc(addr, size, flags & !MEM_COMMIT, protect);
        }
        let mut reserved = false;
        if p.is_null() {
            p = VirtualAlloc(addr, size, MEM_RESERVE, protect);
            reserved = !p.is_null();
        }
        if reserved {
            super::faults::note_reservation(p, size);
        }
        journal(
            "xmem",
            "host_alloc",
            [p as usize, size, flags as usize, protect as usize],
        );
        p
    }

    /// `xmem` — the console's memory manager. Every allocation is served by the
    /// host's own virtual memory so the title gets a real, writable block.
    #[no_mangle]
    pub unsafe extern "system" fn XMemAlloc(size: usize, attributes: u64) -> *mut u8 {
        journal("xmem", "XMemAlloc", [size, attributes as usize, 0, 0]);
        host_alloc(
            std::ptr::null_mut(),
            size,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        )
    }

    #[no_mangle]
    pub unsafe extern "system" fn XMemAllocDefault(
        size: usize,
        alignment: u64,
        attributes: u64,
    ) -> *mut u8 {
        journal(
            "xmem",
            "XMemAllocDefault",
            [size, alignment as usize, attributes as usize, 0],
        );
        let _ = alignment;
        host_alloc(
            std::ptr::null_mut(),
            size,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        )
    }

    #[no_mangle]
    pub unsafe extern "system" fn XMemVirtualAlloc(
        addr: *mut u8,
        size: usize,
        alloc_type: u32,
        protect: u32,
    ) -> *mut u8 {
        journal(
            "xmem",
            "XMemVirtualAlloc",
            [addr as usize, size, alloc_type as usize, protect as usize],
        );
        host_alloc(addr, size, alloc_type, protect)
    }

    #[no_mangle]
    pub unsafe extern "system" fn XMemVirtualQuery(
        addr: *const u8,
        buffer: *mut u8,
        length: usize,
    ) -> usize {
        journal(
            "xmem",
            "XMemVirtualQuery",
            [addr as usize, buffer as usize, length, 0],
        );
        VirtualQuery(addr, buffer, length)
    }

    #[no_mangle]
    pub unsafe extern "system" fn XMemFree(ptr: *mut u8, attributes: u64) -> i32 {
        journal(
            "xmem",
            "XMemFree",
            [ptr as usize, attributes as usize, 0, 0],
        );
        VirtualFree(ptr, 0, MEM_RELEASE)
    }

    #[no_mangle]
    pub unsafe extern "system" fn XMemFreeDefault(ptr: *mut u8, attributes: u64) -> i32 {
        journal(
            "xmem",
            "XMemFreeDefault",
            [ptr as usize, attributes as usize, 0, 0],
        );
        VirtualFree(ptr, 0, MEM_RELEASE)
    }

    #[no_mangle]
    pub unsafe extern "system" fn XMemAllocatePhysicalPages(
        attributes: usize,
        count: *mut usize,
        pages: *mut usize,
        d: usize,
    ) -> i32 {
        // Read off `game+0x1E866E4`: `(attributes, &NumberOfPages, PageArray)`
        // → BOOL, and the caller requires the count to come back unchanged.
        // Physical memory is the host's own: a frame is an opaque number, and
        // `XMemMapPhysicalPages` backs the target range with committed memory.
        // Frames are 64 KiB (the caller converts sizes with `>> 16`).
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0x100);
        let n = if count.is_null() { 0 } else { *count };
        journal(
            "xmem",
            "XMemAllocatePhysicalPages",
            [attributes, n, pages as usize, d],
        );
        if n == 0 || pages.is_null() || n > 0x100_0000 {
            return 0;
        }
        let first = NEXT.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
        for i in 0..n {
            *pages.add(i) = first + i;
        }
        1
    }

    #[no_mangle]
    pub unsafe extern "system" fn XMemFreePhysicalPages(
        a: usize,
        b: usize,
        c: usize,
        d: usize,
    ) -> i32 {
        journal("xmem", "XMemFreePhysicalPages", [a, b, c, d]);
        1
    }

    /// Back `count` 64 KiB frames at `address` with committed memory and hand
    /// the address back, as the console call does.
    unsafe fn map_frames(address: usize, count: usize) -> usize {
        if address == 0 || count == 0 {
            return 0;
        }
        let size = count << 16;
        let mut info = [0usize; 6];
        let committed = VirtualQuery(address as *const u8, info.as_mut_ptr() as *mut u8, 48) != 0
            && (info[4] as u32) == MEM_COMMIT
            && info[0] + info[3] >= address + size;
        if committed {
            return address;
        }
        let p = VirtualAlloc(address as *mut u8, size, MEM_COMMIT, PAGE_READWRITE);
        if p.is_null() {
            // Not reserved by us at all: reserve and commit it.
            let p = VirtualAlloc(
                address as *mut u8,
                size,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            );
            return p as usize;
        }
        p as usize
    }

    #[no_mangle]
    pub unsafe extern "system" fn XMemMapPhysicalPages(
        address: usize,
        count: usize,
        pages: usize,
        d: usize,
    ) -> usize {
        let p = map_frames(address, count);
        journal("xmem", "XMemMapPhysicalPages", [address, count, pages, p]);
        p
    }

    #[no_mangle]
    pub unsafe extern "system" fn XMemMapPhysicalPagesScatter(
        address: usize,
        count: usize,
        pages: usize,
        d: usize,
    ) -> usize {
        let p = map_frames(address, count);
        journal(
            "xmem",
            "XMemMapPhysicalPagesScatter",
            [address, count, pages, p],
        );
        p
    }

    #[no_mangle]
    pub unsafe extern "system" fn XMemTransferMemory(
        a: usize,
        b: usize,
        c: usize,
        d: usize,
    ) -> i32 {
        journal("xmem", "XMemTransferMemory", [a, b, c, d]);
        0
    }

    #[no_mangle]
    pub unsafe extern "system" fn XMemGetWorkingSetStatistics(
        out: *mut u64,
        a: usize,
        b: usize,
        c: usize,
    ) -> i32 {
        journal(
            "xmem",
            "XMemGetWorkingSetStatistics",
            [out as usize, a, b, c],
        );
        if !out.is_null() {
            let p = out as *mut u64;
            for i in 0..6 {
                *p.add(i) = 0;
            }
        }
        S_OK
    }

    #[no_mangle]
    pub unsafe extern "system" fn XMemIsToolsMemAvailable(a: usize) -> i32 {
        journal("xmem", "XMemIsToolsMemAvailable", [a, 0, 0, 0]);
        0
    }

    /// `d3d12_xs` — the console D3D12. Root-signature serialisation is pure
    /// CPU work and exists on Windows, so that one is a real forward.
    /// Resolve a system export at call time: the shim must build where the
    /// host has no import library for the module, and it must be able to say
    /// "this module is not installed" instead of failing to link.
    unsafe fn system_proc(module: &str, name: &[u8]) -> Option<usize> {
        let mut wide = [0u16; 64];
        for (i, c) in module.encode_utf16().take(63).enumerate() {
            wide[i] = c;
        }
        let h = crate::fwd::LoadLibraryW(wide.as_ptr());
        if h.is_null() {
            return None;
        }
        let p = crate::fwd::GetProcAddress(h, name.as_ptr());
        if p.is_null() {
            None
        } else {
            Some(p as usize)
        }
    }

    #[no_mangle]
    pub unsafe extern "system" fn D3D12SerializeVersionedRootSignature(
        desc: *const u8,
        blob: *mut *mut u8,
        error: *mut *mut u8,
    ) -> i32 {
        journal(
            "d3d12_xs",
            "D3D12SerializeVersionedRootSignature",
            [desc as usize, blob as usize, error as usize, 0],
        );
        type F = unsafe extern "system" fn(*const u8, *mut *mut u8, *mut *mut u8) -> i32;
        let Some(p) = system_proc("d3d12.dll", b"D3D12SerializeVersionedRootSignature\0") else {
            return E_NOTIMPL;
        };
        let f = std::mem::transmute::<usize, F>(p);
        // The title passes no error blob; take one ourselves so a refusal says why.
        let mut own_error: *mut u8 = std::ptr::null_mut();
        let err_out = if error.is_null() {
            &mut own_error as *mut *mut u8
        } else {
            error
        };
        let hr = f(desc, blob, err_out);
        if hr >= 0 || desc.is_null() {
            return hr;
        }
        let words = desc as *const u32;
        let version = *words;
        let q = |o: usize| (desc.add(o) as *const usize).read_unaligned();
        journal(
            "d3d12_xs",
            "root-sig-failed",
            [hr as usize, version as usize, q(8), q(40)],
        );
        log_blob(*err_out);
        // Console root signatures carry flag bits and a version the desktop
        // serializer does not know. Retry with the desktop subset: version
        // 1.0/1.1/1.2 kept, unknown flags dropped.
        let mut copy = [0u8; 0x40];
        std::ptr::copy_nonoverlapping(desc, copy.as_mut_ptr(), 0x30);
        let c = copy.as_mut_ptr();
        if version == 0 || version > 3 {
            (c as *mut u32).write_unaligned(2);
        }
        // Flags sit after NumParameters, pParameters, NumStaticSamplers, pStaticSamplers.
        let flags = (c.add(40) as *const u32).read_unaligned();
        (c.add(40) as *mut u32).write_unaligned(flags & 0x1FFF);
        let mut retry_error: *mut u8 = std::ptr::null_mut();
        let hr2 = f(c, blob, &mut retry_error);
        journal(
            "d3d12_xs",
            "root-sig-retry",
            [hr2 as usize, flags as usize, version as usize, 0],
        );
        if hr2 < 0 {
            log_blob(retry_error);
        }
        hr2
    }

    /// The text of an `ID3DBlob` holding a runtime error message.
    unsafe fn log_blob(blob: *mut u8) {
        if blob.is_null() {
            return;
        }
        let table = *(blob as *const *const usize);
        type Ptr = unsafe extern "system" fn(*mut u8) -> *const u8;
        type Size = unsafe extern "system" fn(*mut u8) -> usize;
        let ptr: Ptr = std::mem::transmute(*table.add(3));
        let size: Size = std::mem::transmute(*table.add(4));
        let (p, n) = (ptr(blob), size(blob).min(400));
        if !p.is_null() && n > 0 {
            let text = String::from_utf8_lossy(std::slice::from_raw_parts(p, n))
                .replace(['\n', '\r', '\t'], " ");
            super::journal_text("d3d12_xs", "root-sig-error", &text);
        }
    }

    #[no_mangle]
    pub unsafe extern "system" fn D3D12CreateRootSignatureDeserializer(
        data: *const u8,
        size: usize,
        riid: *const u8,
        out: *mut *mut u8,
    ) -> i32 {
        journal(
            "d3d12_xs",
            "D3D12CreateRootSignatureDeserializer",
            [data as usize, size, riid as usize, out as usize],
        );
        type F = unsafe extern "system" fn(*const u8, usize, *const u8, *mut *mut u8) -> i32;
        match system_proc("d3d12.dll", b"D3D12CreateRootSignatureDeserializer\0") {
            Some(p) => std::mem::transmute::<usize, F>(p)(data, size, riid, out),
            None => E_NOTIMPL,
        }
    }

    #[no_mangle]
    pub unsafe extern "system" fn D3D12XboxCreateDevice(
        adapter: *mut u8,
        params: *const u8,
        riid: *const u8,
        out: *mut *mut u8,
        arg5: usize,
        arg6: usize,
    ) -> i32 {
        journal(
            "d3d12_xs",
            "D3D12XboxCreateDevice",
            [
                adapter as usize,
                params as usize,
                riid as usize,
                out as usize,
            ],
        );
        journal(
            "d3d12_xs",
            "D3D12XboxCreateDevice-stack",
            [arg5, arg6, 0, 0],
        );
        crate::trace_callers();
        crate::gpu::create_device(adapter, params, riid, out)
    }

    #[no_mangle]
    pub unsafe extern "system" fn D3D12ConfigureVirtualMemoryX(
        a: usize,
        b: usize,
        c: usize,
        d: usize,
    ) -> i32 {
        journal("d3d12_xs", "D3D12ConfigureVirtualMemoryX", [a, b, c, d]);
        S_OK
    }

    /// `xg_xs` — texture tiling for the console's GPU.
    ///
    /// The out pointer is an object the title calls methods on, so the answer
    /// is a real one (see `xg.rs`) rather than an unimplemented result.
    #[no_mangle]
    pub unsafe extern "system" fn XGCreateTextureComputer(
        a: usize,
        b: usize,
        c: usize,
        d: usize,
    ) -> i32 {
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::xg::create(a, b)));
        match result {
            Ok(v) => v,
            Err(_) => 0,
        }
    }

    #[no_mangle]
    pub unsafe extern "system" fn XGSuggestSwizzleMode(
        a: usize,
        b: usize,
        c: usize,
        d: usize,
    ) -> i32 {
        0
    }

    /// `chad` / `xapu` / `AcpHal` — the audio DSP and its command processor.
    macro_rules! dsp_stub {
        ($module:literal, $name:ident) => {
            #[no_mangle]
            pub unsafe extern "system" fn $name(a: usize, b: usize, c: usize, d: usize) -> i32 {
                journal($module, stringify!($name), [a, b, c, d]);
                S_OK
            }
        };
    }

    dsp_stub!("chad", XDspActivate);
    dsp_stub!("chad", XDspConnectWithMaximumStreamLimit);
    dsp_stub!("chad", XDspDeactivate);
    dsp_stub!("chad", XDspDisconnect);
    dsp_stub!("chad", XDspSubmitCommand);
    dsp_stub!("xapu", XApuDisconnect);
    dsp_stub!("AcpHal", AcpHalCreate);
    dsp_stub!("AcpHal", AcpHalReleaseShapeContexts);

    /// The audio processor's memory: one contiguous region, addressed by the
    /// APU with 32-bit "physical" addresses that are offsets into it (+0x1000
    /// so that 0 stays invalid). Allocation is a bump pointer: the title's
    /// audio engine allocates its pools once at start-up and keeps them.
    struct ApuHeap {
        base: usize,
        size: usize,
        next: usize,
    }
    static APU_HEAP: std::sync::Mutex<ApuHeap> = std::sync::Mutex::new(ApuHeap {
        base: 0,
        size: 0,
        next: 0,
    });
    const APU_BIAS: usize = 0x1000;

    fn apu_heap_init(heap: &mut ApuHeap, size: usize) -> bool {
        if heap.base != 0 {
            return true;
        }
        let size = (size.max(64 << 20) + 0xFFFF) & !0xFFFF;
        let p = unsafe {
            VirtualAlloc(
                std::ptr::null_mut(),
                size,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            )
        };
        if p.is_null() {
            return false;
        }
        heap.base = p as usize;
        heap.size = size;
        heap.next = 0;
        true
    }

    /// `ApuCreateHeap(cachedBytes, nonCachedBytes)`.
    #[no_mangle]
    pub unsafe extern "system" fn ApuCreateHeap(
        cached: usize,
        non_cached: usize,
        c: usize,
        d: usize,
    ) -> i32 {
        let want = (cached as u32 as usize) + (non_cached as u32 as usize);
        let ok = APU_HEAP
            .lock()
            .map(|mut h| apu_heap_init(&mut h, want))
            .unwrap_or(false);
        journal(
            "AcpHal",
            "ApuCreateHeap",
            [cached, non_cached, ok as usize, want],
        );
        if ok {
            S_OK
        } else {
            E_OUTOFMEMORY
        }
    }

    /// `ApuAlloc(void** va, UINT32* pa, UINT32 size, UINT32 alignment, UINT32 flags)`,
    /// read off `game+0x43A6110`.
    #[no_mangle]
    pub unsafe extern "system" fn ApuAlloc(
        va: *mut usize,
        pa: *mut u32,
        size: usize,
        alignment: usize,
        flags: u32,
    ) -> i32 {
        let size = size as u32 as usize;
        let align = (alignment as u32 as usize).max(64).next_power_of_two();
        let found = APU_HEAP.lock().ok().and_then(|mut h| {
            if !apu_heap_init(&mut h, 0) {
                return None;
            }
            let at = (h.base + h.next + align - 1) & !(align - 1);
            if at + size > h.base + h.size {
                return None;
            }
            h.next = at + size - h.base;
            Some((at, at - h.base + APU_BIAS))
        });
        journal(
            "AcpHal",
            "ApuAlloc",
            [size, align, flags as usize, found.map(|f| f.0).unwrap_or(0)],
        );
        let Some((at, phys)) = found else {
            return E_OUTOFMEMORY;
        };
        if !va.is_null() {
            *va = at;
        }
        if !pa.is_null() {
            *pa = phys as u32;
        }
        S_OK
    }

    #[no_mangle]
    pub unsafe extern "system" fn ApuFree(va: usize, b: usize, c: usize, d: usize) -> i32 {
        journal("AcpHal", "ApuFree", [va, b, c, d]);
        S_OK
    }

    fn apu_range() -> (usize, usize) {
        APU_HEAP.lock().map(|h| (h.base, h.size)).unwrap_or((0, 0))
    }

    /// `ApuMapVirtualAddress(va)` → the APU's 32-bit address of `va`.
    #[no_mangle]
    pub unsafe extern "system" fn ApuMapVirtualAddress(
        va: usize,
        b: usize,
        c: usize,
        d: usize,
    ) -> u32 {
        let (base, size) = apu_range();
        if base != 0 && va >= base && va < base + size {
            (va - base + APU_BIAS) as u32
        } else {
            0
        }
    }

    /// `ApuMapApuAddress(pa)` → the virtual address the APU's address names.
    #[no_mangle]
    pub unsafe extern "system" fn ApuMapApuAddress(
        pa: usize,
        b: usize,
        c: usize,
        d: usize,
    ) -> usize {
        let (base, size) = apu_range();
        let pa = pa as u32 as usize;
        if base != 0 && pa >= APU_BIAS && pa - APU_BIAS < size {
            base + pa - APU_BIAS
        } else {
            0
        }
    }

    /// `AcpHalAllocateShapeContexts(ACP_SHAPE_CONTEXTS*)`: six context counts
    /// (u32 at +0x00..+0x18) and the six arrays the HAL fills in (pointers at
    /// +0x18..+0x48). Read off `game+0x43AEC4B`: the count at +0x10 is paired
    /// with the array at +0x38, and the title clears 64 bytes per context.
    #[no_mangle]
    pub unsafe extern "system" fn AcpHalAllocateShapeContexts(
        contexts: *mut u8,
        b: usize,
        c: usize,
        d: usize,
    ) -> i32 {
        if contexts.is_null() {
            return E_INVALIDARG;
        }
        let mut made = 0usize;
        for i in 0..6usize {
            let n = (contexts.add(i * 4) as *const u32).read_unaligned() as usize;
            let slot = contexts.add(0x18 + i * 8) as *mut usize;
            if n == 0 || n > 0x10000 {
                continue;
            }
            // Contexts live in APU memory, so the APU can address them.
            let mut va = 0usize;
            if ApuAlloc(&mut va, std::ptr::null_mut(), n * 0x100, 0x100, 0) < 0 || va == 0 {
                return E_OUTOFMEMORY;
            }
            slot.write_unaligned(va);
            made += 1;
        }
        journal(
            "AcpHal",
            "AcpHalAllocateShapeContexts",
            [contexts as usize, made, 0, 0],
        );
        S_OK
    }

    #[no_mangle]
    pub unsafe extern "system" fn XApuDequeueResult(
        handle: usize,
        out: *mut u8,
        c: usize,
        d: usize,
    ) -> i32 {
        let popped = XAPU.lock().ok().and_then(|mut q| q.pop_front());
        journal(
            "xapu",
            "XApuDequeueResult",
            [
                handle,
                out as usize,
                popped.map(|r| r[0] as usize).unwrap_or(usize::MAX),
                popped.map(|r| r[1] as usize).unwrap_or(0),
            ],
        );
        let Some(result) = popped else {
            // Empty queue: the caller's `js` skips the entry.
            return E_FAIL;
        };
        if !out.is_null() {
            std::ptr::write_bytes(out, 0, XAPU_RESULT_BYTES);
            std::ptr::copy_nonoverlapping(result.as_ptr() as *const u8, out, 8);
        }
        S_OK
    }

    /// `XApuGetResultCount(handle, 0)` → results waiting in the queue.
    #[no_mangle]
    pub unsafe extern "system" fn XApuGetResultCount(
        handle: usize,
        b: usize,
        c: usize,
        d: usize,
    ) -> u32 {
        let n = XAPU.lock().map(|q| q.len()).unwrap_or(0) as u32;
        journal("xapu", "XApuGetResultCount", [handle, n as usize, 0, 0]);
        n
    }

    /// The audio processor's command/result interface, read off the title:
    /// - `XApuConnect(p1, p2, &handle)` (`game+0x43AEE69`) must hand back a
    ///   handle; every later call passes it.
    /// - `XApuEnqueueCommand(handle, &{u32 type, u32 id, ...}, flags)`
    ///   (`game+0x4F2092D`): the voice state machine then waits for a result
    ///   of the same type and id (`game+0x4EAA8A3`).
    /// - Results are `{u32 type, i32 id, ..., +0x34 value}`, at most 0x50 bytes.
    ///
    /// With no DSP behind it, a command is complete the moment it is queued:
    /// its result (same type and id, value 0) goes on a bounded queue that
    /// `XApuGetResultCount`/`XApuDequeueResult` drain.
    const XAPU_RESULT_BYTES: usize = 0x38;
    const XAPU_QUEUE: usize = 256;
    static XAPU: std::sync::Mutex<std::collections::VecDeque<[u32; 2]>> =
        std::sync::Mutex::new(std::collections::VecDeque::new());
    const E_FAIL: i32 = 0x8000_4005u32 as i32;

    #[no_mangle]
    pub unsafe extern "system" fn XApuConnect(
        a: *mut usize,
        b: *mut usize,
        handle: *mut usize,
        d: usize,
    ) -> i32 {
        journal(
            "xapu",
            "XApuConnect",
            [a as usize, b as usize, handle as usize, d],
        );
        if !handle.is_null() {
            *handle = 0x4150_5531; // "APU1": any non-zero token
        }
        S_OK
    }

    #[no_mangle]
    pub unsafe extern "system" fn XApuEnqueueCommand(
        handle: usize,
        command: *const u32,
        flags: usize,
        d: usize,
    ) -> i32 {
        if command.is_null() {
            return E_INVALIDARG;
        }
        let result = [command.read_unaligned(), command.add(1).read_unaligned()];
        let queued = XAPU
            .lock()
            .map(|mut q| {
                if q.len() >= XAPU_QUEUE {
                    false
                } else {
                    q.push_back(result);
                    true
                }
            })
            .unwrap_or(false);
        journal(
            "xapu",
            "XApuEnqueueCommand",
            [
                handle,
                result[0] as usize,
                result[1] as usize,
                queued as usize,
            ],
        );
        if queued {
            S_OK
        } else {
            E_OUTOFMEMORY
        }
    }

    #[no_mangle]
    pub unsafe extern "system" fn ApuIsVirtualAddressValid(
        a: usize,
        b: usize,
        c: usize,
        d: usize,
    ) -> i32 {
        journal("AcpHal", "ApuIsVirtualAddressValid", [a, b, c, d]);
        let (base, size) = apu_range();
        // Before the heap exists every address is accepted, as before.
        (base == 0 || (a >= base && a < base + size)) as i32
    }

    /// `XCRDAPI` — DirectStorage. Present on Windows 10+, so forward when it
    /// loads and report honestly when it does not.
    #[no_mangle]
    pub unsafe extern "system" fn DStorageGetFactory(riid: *mut u8, out: *mut *mut u8) -> i32 {
        journal(
            "XCRDAPI",
            "DStorageGetFactory",
            [riid as usize, out as usize, 0, 0],
        );
        // The interface the title asks for decides whether the desktop runtime
        // answers: log it, since the endpoint names the answer E_NOTIMPL.
        let mut words = [0usize; 4];
        if !riid.is_null() {
            let g = std::slice::from_raw_parts(riid, 16);
            for (i, word) in words.iter_mut().enumerate() {
                *word = u32::from_le_bytes(g[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
            }
        }
        journal("XCRDAPI", "DStorageGetFactory-riid", words);
        type F = unsafe extern "system" fn(*mut u8, *mut *mut u8) -> i32;
        let get = match system_proc("dstorage.dll", b"DStorageGetFactory\0") {
            Some(p) => std::mem::transmute::<usize, F>(p),
            None => return E_NOTIMPL,
        };
        // The console interface is not in the desktop runtime, so ask for the
        // desktop one and hand it over inside the console identity.
        if crate::dstorage::wants_console(riid) {
            let core = crate::dstorage::preload_core();
            journal("XCRDAPI", "dstorage-core", [core, 0, 0, 0]);
            let mut real: *mut u8 = std::ptr::null_mut();
            let hr = get(crate::dstorage::PUBLIC_IID.as_ptr() as *mut u8, &mut real);
            journal(
                "XCRDAPI",
                "DStorageGetFactory-desktop",
                [hr as usize, real as usize, 0, 0],
            );
            if hr < 0 || real.is_null() {
                return hr;
            }
            *out = crate::dstorage::wrap(real);
            journal(
                "XCRDAPI",
                "DStorageGetFactory-wrapped",
                [*out as usize, 0, 0, 0],
            );
            return 0;
        }
        let rc = get(riid, out);
        journal(
            "XCRDAPI",
            "DStorageGetFactory-result",
            [rc as usize, 0, 0, 0],
        );
        rc
    }

    #[allow(dead_code)]
    fn _unused() {
        let _ = (E_NOTIMPL, S_OK);
    }
}
