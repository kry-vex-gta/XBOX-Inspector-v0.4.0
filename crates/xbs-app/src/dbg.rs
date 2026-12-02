//! Debug-loop for the launch pipeline.
//!
//! A console title that dies inside its own start-up leaves nothing behind: the
//! console window closes, the redirected streams are empty because the title
//! kept its own console, and the only survivor is an NTSTATUS in the exit code.
//! Starting the child under `DEBUG_ONLY_THIS_PROCESS` turns that into readable
//! evidence: the loader's module list, every exception with the exact
//! `module+offset` (and the faulting data address), and the text the title sends
//! to `OutputDebugString` — which is where a game writes "out of memory" or
//! "device creation failed" instead of printing it.
//!
//! Nothing here changes the child: exceptions are handed back unhandled, so the
//! title's own processing is exactly what it would be without the loop.

use std::fs;
use std::path::Path;
use std::time::Instant;

const DBG_CONTINUE: u32 = 0x0001_0002;
const DBG_EXCEPTION_NOT_HANDLED: u32 = 0x8001_0001;

const EXCEPTION_DEBUG_EVENT: u32 = 1;
const CREATE_PROCESS_DEBUG_EVENT: u32 = 3;
const EXIT_PROCESS_DEBUG_EVENT: u32 = 5;
const LOAD_DLL_DEBUG_EVENT: u32 = 6;
const OUTPUT_DEBUG_STRING_EVENT: u32 = 8;

const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
const PROCESS_VM_READ: u32 = 0x0010;
const THREAD_GET_CONTEXT: u32 = 0x0008;
const THREAD_SUSPEND_RESUME: u32 = 0x0002;
const CONTEXT_FULL: u32 = 0x0010_0007;
const IMAGE_FILE_MACHINE_AMD64: u32 = 0x8664;

/// `CONTEXT` for x86-64 is 1232 bytes; `Rsp` sits at 0x98 and `Rip` at 0xE0.
const CONTEXT_SIZE: usize = 1232;

#[repr(C)]
#[derive(Clone, Copy)]
struct ExceptionRecord {
    code: u32,
    flags: u32,
    nested: *mut u8,
    address: *mut u8,
    count: u32,
    information: [usize; 15],
}

#[repr(C)]
struct DebugEvent {
    code: u32,
    pid: u32,
    tid: u32,
    /// The event union. `EXCEPTION_DEBUG_INFO` is the largest member at 160
    /// bytes; 24 words leave room without naming every variant.
    payload: [usize; 24],
}

/// `THREADENTRY32` from `tlhelp32.h`.
#[repr(C)]
struct ThreadEntry32 {
    size: u32,
    usage: u32,
    tid: u32,
    owner: u32,
    base_priority: i32,
    delta_priority: i32,
    flags: u32,
}

#[repr(C)]
struct MemoryInfo {
    base: *mut u8,
    allocation_base: *mut u8,
    allocation_protect: u32,
    _alignment1: u32,
    region_size: usize,
    state: u32,
    protect: u32,
    kind: u32,
    _alignment2: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn WaitForDebugEvent(event: *mut DebugEvent, milliseconds: u32) -> i32;
    fn ContinueDebugEvent(pid: u32, tid: u32, status: u32) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut u8;
    fn CloseHandle(handle: *mut u8) -> i32;
    fn ReadProcessMemory(
        process: *mut u8,
        address: *const u8,
        buffer: *mut u8,
        size: usize,
        read: *mut usize,
    ) -> i32;
    fn VirtualQueryEx(
        process: *mut u8,
        address: *const u8,
        out: *mut MemoryInfo,
        length: usize,
    ) -> usize;
    fn GetFinalPathNameByHandleW(handle: *mut u8, buf: *mut u16, len: u32, flags: u32) -> u32;
    fn LoadLibraryW(name: *const u16) -> *mut u8;
    fn GetProcAddress(module: *mut u8, name: *const u8) -> *mut u8;
    fn GetCurrentProcessId() -> u32;
    fn OpenThread(access: u32, inherit: i32, tid: u32) -> *mut u8;
    fn SuspendThread(thread: *mut u8) -> u32;
    fn ResumeThread(thread: *mut u8) -> u32;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut u8;
    fn Thread32First(snapshot: *mut u8, entry: *mut ThreadEntry32) -> i32;
    fn Thread32Next(snapshot: *mut u8, entry: *mut ThreadEntry32) -> i32;
    fn GetThreadContext(thread: *mut u8, context: *mut u8) -> i32;
}

#[link(name = "dbghelp")]
extern "system" {
    fn SymInitialize(process: *mut u8, search: *const u16, invade: i32) -> i32;
    fn SymSetOptions(options: u32) -> u32;
    fn SymCleanup(process: *mut u8) -> i32;
    fn SymFunctionTableAccess64(process: *mut u8, base: u64) -> *mut u8;
    fn SymGetModuleBase64(process: *mut u8, address: u64) -> u64;
    fn StackWalk64(
        machine: u32,
        process: *mut u8,
        thread: *mut u8,
        frame: *mut u8,
        context: *mut u8,
        read_memory: Option<unsafe extern "system" fn(*mut u8, u64, *mut u8, u32, *mut u32) -> i32>,
        function_table: Option<unsafe extern "system" fn(*mut u8, u64) -> *mut u8>,
        module_base: Option<unsafe extern "system" fn(*mut u8, u64) -> u64>,
        translate: Option<unsafe extern "system" fn(*mut u8, u64) -> u64>,
    ) -> i32;
}

/// `K32GetMappedFileNameW` is resolved at run time: it lives in kernel32 on
/// every supported Windows, but not in every import library.
unsafe fn mapped_file_name(process: *mut u8, address: usize, buf: *mut u16, len: u32) -> u32 {
    type F = unsafe extern "system" fn(*mut u8, *const u8, *mut u16, u32) -> u32;
    static PROC: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let proc = *PROC.get_or_init(|| {
        let mut wide: [u16; 24] = [0; 24];
        for (i, c) in "kernel32.dll".encode_utf16().enumerate() {
            wide[i] = c;
        }
        let module = LoadLibraryW(wide.as_ptr());
        if module.is_null() {
            return 0;
        }
        GetProcAddress(module, b"K32GetMappedFileNameW\0".as_ptr()) as usize
    });
    if proc == 0 {
        return 0;
    }
    let f: F = std::mem::transmute::<usize, F>(proc);
    f(process, address as *const u8, buf, len)
}

/// `module+offset` for an address inside the debuggee.
unsafe fn describe(process: *mut u8, address: usize) -> String {
    if address == 0 || process.is_null() {
        return "0x0".into();
    }
    let mut info = MemoryInfo {
        base: std::ptr::null_mut(),
        allocation_base: std::ptr::null_mut(),
        allocation_protect: 0,
        _alignment1: 0,
        region_size: 0,
        state: 0,
        protect: 0,
        kind: 0,
        _alignment2: 0,
    };
    let asked = VirtualQueryEx(
        process,
        address as *const u8,
        &mut info,
        std::mem::size_of::<MemoryInfo>(),
    );
    let base = if asked == 0 {
        0
    } else {
        info.allocation_base as usize
    };
    let mut name = [0u16; 512];
    let n = mapped_file_name(process, address, name.as_mut_ptr(), 512);
    let full = if n > 0 {
        String::from_utf16_lossy(&name[..n as usize])
    } else {
        String::new()
    };
    let file = full.rsplit(['\\', '/']).next().unwrap_or("").to_string();
    if file.is_empty() || base == 0 {
        format!("0x{address:X}")
    } else {
        format!("{file}+0x{:X}", address.wrapping_sub(base))
    }
}

fn path_basename(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_string()
}

fn dll_path(handle: *mut u8) -> String {
    if handle.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 1024];
    let n = unsafe { GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), 1024, 0) };
    let full = String::from_utf16_lossy(&buf[..(n as usize).min(1024)]);
    // Strip the \\?\ prefix the API returns for long paths.
    full.trim_start_matches("\\\\?\\").to_string()
}

/// A module the debuggee mapped, for turning an address into `name+offset`.
struct Module {
    base: usize,
    name: String,
}

#[derive(Debug, Clone, Copy)]
pub struct RegisterSnapshot {
    pub rax: u64,
    pub rbx: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub rbp: u64,
    pub rsp: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rip: u64,
}

fn module_of(modules: &[Module], address: usize) -> Option<(&str, usize)> {
    let found = modules
        .iter()
        .filter(|m| m.base != 0 && m.base <= address)
        .max_by_key(|m| m.base)?;
    // A module ends where the next loaded image begins; treating every address
    // above a base as that module turns unrelated stack words into frames.
    let limit = modules
        .iter()
        .filter(|m| m.base > found.base)
        .map(|m| m.base)
        .min()
        .unwrap_or(found.base + 0x0800_0000);
    (address < limit).then_some((found.name.as_str(), address - found.base))
}

/// A real x64 unwind of the faulting thread, so the frames are call sites and
/// not whatever pointers happen to sit on the stack.
unsafe fn unwind(process: *mut u8, tid: u32, modules: &[Module]) -> (String, Vec<String>) {
    let thread = OpenThread(THREAD_GET_CONTEXT | THREAD_SUSPEND_RESUME, 0, tid);
    if thread.is_null() || process.is_null() {
        return ("?".into(), Vec::new());
    }
    let mut context = vec![0u8; CONTEXT_SIZE];
    context[0x30..0x34].copy_from_slice(&CONTEXT_FULL.to_le_bytes());
    // A thread that is still running has no settled context, so stop it for
    // the duration of the read and the walk.
    let suspended = SuspendThread(thread) != u32::MAX;
    let got = GetThreadContext(thread, context.as_mut_ptr());
    if suspended {
        ResumeThread(thread);
    }
    if got == 0 {
        CloseHandle(thread);
        return ("?".into(), Vec::new());
    }

    let mut frame = vec![0u8; 0x200];
    // StackFrame64: AddrPC, AddrReturn, AddrFrame, AddrStack, ...
    let rip = u64::from_le_bytes(context[0xF8..0x100].try_into().unwrap());
    let rsp = u64::from_le_bytes(context[0x98..0xA0].try_into().unwrap());
    let rbp = u64::from_le_bytes(context[0xA0..0xA8].try_into().unwrap());
    frame[0x00..0x08].copy_from_slice(&rip.to_le_bytes());
    frame[0x0C..0x10].copy_from_slice(&3u32.to_le_bytes()); // AddrModeFlat
    frame[0x20..0x28].copy_from_slice(&rbp.to_le_bytes());
    frame[0x2C..0x30].copy_from_slice(&3u32.to_le_bytes());
    frame[0x30..0x38].copy_from_slice(&rsp.to_le_bytes());
    frame[0x3C..0x40].copy_from_slice(&3u32.to_le_bytes());

    SymSetOptions(0x0000_0004); // SYMOPT_UNDNAME
    SymInitialize(process, std::ptr::null(), 1);

    let mut frames: Vec<String> = Vec::new();
    for _ in 0..40 {
        let ok = StackWalk64(
            IMAGE_FILE_MACHINE_AMD64,
            process,
            thread,
            frame.as_mut_ptr() as *mut u8,
            context.as_mut_ptr() as *mut u8,
            Some(read_memory),
            Some(SymFunctionTableAccess64),
            Some(SymGetModuleBase64),
            None,
        );
        if ok == 0 {
            break;
        }
        let pc = u64::from_le_bytes(frame[0x00..0x08].try_into().unwrap()) as usize;
        if pc != 0 {
            let label = match module_of(modules, pc) {
                Some((name, offset)) => format!("{name}+0x{offset:X}"),
                None => format!("0x{pc:X}"),
            };
            if frames.last() != Some(&label) {
                frames.push(label);
            }
        }
    }
    SymCleanup(process);
    CloseHandle(thread);

    let here = frames.first().cloned().unwrap_or_else(|| "?".into());
    (here, frames)
}

unsafe fn registers(process: *mut u8, tid: u32) -> Option<RegisterSnapshot> {
    let thread = OpenThread(THREAD_GET_CONTEXT | THREAD_SUSPEND_RESUME, 0, tid);
    if thread.is_null() || process.is_null() {
        return None;
    }
    let mut context = vec![0u8; CONTEXT_SIZE];
    context[0x30..0x34].copy_from_slice(&CONTEXT_FULL.to_le_bytes());
    let suspended = SuspendThread(thread) != u32::MAX;
    let got = GetThreadContext(thread, context.as_mut_ptr());
    if suspended {
        ResumeThread(thread);
    }
    CloseHandle(thread);
    if got == 0 {
        return None;
    }
    let get = |offset: usize| -> u64 {
        u64::from_le_bytes(context[offset..offset + 8].try_into().unwrap())
    };
    Some(RegisterSnapshot {
        rax: get(0x78),
        rcx: get(0x80),
        rdx: get(0x88),
        rbx: get(0x90),
        rsp: get(0x98),
        rbp: get(0xA0),
        rsi: get(0xA8),
        rdi: get(0xB0),
        r8: get(0xB8),
        r9: get(0xC0),
        r10: get(0xC8),
        r11: get(0xD0),
        r12: get(0xD8),
        r13: get(0xE0),
        r14: get(0xE8),
        r15: get(0xF0),
        rip: get(0xF8),
    })
}

unsafe extern "system" fn read_memory(
    process: *mut u8,
    base: u64,
    buffer: *mut u8,
    size: u32,
    read: *mut u32,
) -> i32 {
    ReadProcessMemory(
        process,
        base as *const u8,
        buffer,
        size as usize,
        read as *mut usize,
    )
}

/// Every thread of the debuggee, with its call stack. A title that stops
/// making progress without faulting is waiting on something — usually a
/// console object a shim call handed it — and the stacks name the wait.
unsafe fn hang(process: *mut u8, pid: u32, modules: &[Module]) -> Vec<String> {
    const TH32CS_SNAPTHREAD: u32 = 0x0000_0004;
    let mut out = Vec::new();
    let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
    if snapshot as isize == -1 {
        return out;
    }
    let mut entry = ThreadEntry32 {
        size: std::mem::size_of::<ThreadEntry32>() as u32,
        usage: 0,
        tid: 0,
        owner: 0,
        base_priority: 0,
        delta_priority: 0,
        flags: 0,
    };
    let mut more = Thread32First(snapshot, &mut entry) != 0;
    let mut threads = 0;
    while more && threads < 96 {
        if entry.owner == pid {
            threads += 1;
            let (here, frames) = unwind(process, entry.tid, modules);
            out.push(format!(
                "thread {} at {here}: {}",
                entry.tid,
                frames.join(" · ")
            ));
        }
        entry.size = std::mem::size_of::<ThreadEntry32>() as u32;
        more = Thread32Next(snapshot, &mut entry) != 0;
    }
    CloseHandle(snapshot);
    out
}

/// One line per event, so `debug.log` reads as the child's own timeline.
pub struct Report {
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub lines: Vec<String>,
    pub exceptions: Vec<String>,
    pub debug_strings: Vec<String>,
    pub modules: usize,
    pub module_map: Vec<String>,
    pub stack: Vec<String>,
    pub registers: Option<RegisterSnapshot>,
    /// One line per thread when the launch ended in a hang.
    pub hang: Vec<String>,
    /// The user pressed Ctrl+C; the child was terminated under control.
    pub cancelled: bool,
}

impl Report {
    /// The few lines worth printing in the launcher itself.
    pub fn headline(&self) -> String {
        let mut out = String::new();
        if let Some(message) = self.debug_strings.last() {
            out.push_str(&format!("  заголовок сообщил: {message}\n"));
        }
        if let Some(site) = self.exceptions.last() {
            out.push_str(&format!("  последнее исключение: {site}\n"));
        }
        for line in self.hang.iter().take(6) {
            out.push_str(&format!(
                "  зависший поток: {line}
"
            ));
        }
        if !self.stack.is_empty() {
            out.push_str("  стек упавшего потока (первые кадры):\n");
            for frame in self.stack.iter().take(12) {
                out.push_str(&format!("    {frame}\n"));
            }
        }
        out
    }
}

/// Pump debug events until the child exits or the deadline passes. The child
/// must have been created with `DEBUG_ONLY_THIS_PROCESS`.
pub fn pump(child: &mut std::process::Child, deadline: Instant, log_dir: &Path) -> Report {
    let mut report = Report {
        exit_code: None,
        timed_out: false,
        lines: Vec::new(),
        exceptions: Vec::new(),
        debug_strings: Vec::new(),
        modules: 0,
        module_map: Vec::new(),
        stack: Vec::new(),
        registers: None,
        hang: Vec::new(),
        cancelled: false,
    };
    let mut modules: Vec<Module> = Vec::new();
    let pid = child.id();
    // The debuggee cannot be read through our own handle until it exists, but
    // OpenProcess works as soon as the pid is valid and the process is alive.
    let mut process = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid) };
    let mut event = DebugEvent {
        code: 0,
        pid: 0,
        tid: 0,
        payload: [0; 24],
    };
    let mut assert_stacks = 0usize;
    loop {
        let cancelled = crate::launch::cancel_requested();
        if cancelled || Instant::now() >= deadline {
            report.timed_out = !cancelled;
            report.cancelled = cancelled;
            if !process.is_null() {
                report.hang = unsafe { hang(process, pid, &modules) };
                for line in report.hang.iter().take(400) {
                    report.lines.push(format!("hang {line}"));
                }
            }
            let _ = child.kill();
            break;
        }
        let waited = unsafe { WaitForDebugEvent(&mut event, 200) };
        if waited == 0 {
            // No event available; the child may already be gone.
            if let Ok(Some(status)) = child.try_wait() {
                report.exit_code = status.code();
                break;
            }
            continue;
        }
        if process.is_null() {
            process = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid) };
        }
        let mut status = DBG_CONTINUE;
        match event.code {
            CREATE_PROCESS_DEBUG_EVENT => {
                // payload: hFile, hProcess, hThread, lpBaseOfImage, ...
                let file = event.payload[0] as *mut u8;
                let path = if file.is_null() {
                    String::new()
                } else {
                    dll_path(file)
                };
                if !path.is_empty() {
                    report.lines.push(format!("start {path}"));
                }
                if !file.is_null() {
                    unsafe { CloseHandle(file) };
                }
                let base = event.payload[3];
                report.lines.push(format!("image base 0x{base:X}"));
                modules.push(Module {
                    base,
                    name: path_basename(&path),
                });
            }
            LOAD_DLL_DEBUG_EVENT => {
                let file = event.payload[0] as *mut u8;
                let base = event.payload[1];
                let path = dll_path(file);
                if !file.is_null() {
                    unsafe { CloseHandle(file) };
                }
                if !path.is_empty() {
                    report.modules += 1;
                    report.lines.push(format!("load {path} base=0x{base:X}"));
                    modules.push(Module {
                        base,
                        name: path_basename(&path),
                    });
                }
            }
            EXCEPTION_DEBUG_EVENT => {
                let record = unsafe { &*(event.payload.as_ptr() as *const ExceptionRecord) };
                let first = event.payload[19] != 0;
                let site = unsafe { describe(process, record.address as usize) };
                let detail = if record.code == 0xC000_0005 && record.count >= 2 {
                    format!(" (обращение по 0x{:X})", record.information[1])
                } else {
                    String::new()
                };
                let line = format!(
                    "exception {} 0x{:08X} at {site}{detail} · tid {}",
                    if first {
                        "first-chance"
                    } else {
                        "second-chance"
                    },
                    record.code,
                    event.tid
                );
                report.lines.push(line.clone());
                report.exceptions.push(line);
                let overflow = record.code == 0xC000_00FD;
                // The first event is the loader's own breakpoint; the next few are
                // where the title starts complaining, so sample those.
                let early = report.exceptions.len() >= 2 && report.exceptions.len() <= 3;
                // A breakpoint is the title's own assert: its stack says which
                // contract the shim did not meet, so sample those separately.
                let assert = record.code == 0x8000_0003;
                let sample_assert = assert && assert_stacks < 3;
                if sample_assert {
                    assert_stacks += 1;
                }
                // A fatal fault is the one stack worth having even when an
                // earlier sample already filled the slot.
                let fatal = !first && record.code != 0x4001_0006;
                if sample_assert || fatal || ((overflow || early) && report.stack.is_empty()) {
                    let (here, frames) = unsafe { unwind(process, event.tid, &modules) };
                    report
                        .lines
                        .push(format!("stack at {here}: {}", frames.join(" · ")));
                    report.stack = frames;
                }
                if record.code == 0xC000_0005 && report.registers.is_none() {
                    report.registers = unsafe { registers(process, event.tid) };
                }
                // Hand every exception back untouched: the loop observes, it
                // does not decide.
                status = DBG_EXCEPTION_NOT_HANDLED;
            }
            OUTPUT_DEBUG_STRING_EVENT => {
                let ptr = event.payload[0] as *const u8;
                let meta = event.payload[1];
                let unicode = (meta & 0xFFFF) != 0;
                let len = (meta >> 16) & 0xFFFF;
                let text = unsafe { read_string(process, ptr, len, unicode) };
                if !text.is_empty() {
                    let trimmed = text.trim_end_matches(['\r', '\n']).to_string();
                    report.lines.push(format!("say {trimmed}"));
                    report.debug_strings.push(trimmed);
                }
            }
            EXIT_PROCESS_DEBUG_EVENT => {
                let code = event.payload[0] as u32 as i32;
                report.exit_code = Some(code);
                report.lines.push(format!("exit {code}"));
                unsafe { ContinueDebugEvent(event.pid, event.tid, DBG_CONTINUE) };
                break;
            }
            _ => {}
        }
        unsafe { ContinueDebugEvent(event.pid, event.tid, status) };
    }
    if !process.is_null() {
        unsafe { CloseHandle(process) };
    }
    report.module_map = modules
        .iter()
        .map(|module| format!("{} base=0x{:X}", module.name, module.base))
        .collect();
    if report.exit_code.is_none() && !report.timed_out {
        let _ = child.wait();
    }
    let _ = fs::create_dir_all(log_dir);
    let _ = fs::write(
        log_dir.join("debug.log"),
        format!(
            "debuggee pid {pid} · launcher pid {}\n{}\n",
            unsafe { GetCurrentProcessId() },
            report.lines.join("\n")
        ),
    );
    report
}

unsafe fn read_string(process: *mut u8, address: *const u8, len: usize, unicode: bool) -> String {
    if address.is_null() || len == 0 || process.is_null() {
        return String::new();
    }
    let bytes = len.min(4096);
    let mut buf = vec![0u8; if unicode { bytes * 2 } else { bytes }];
    let mut read = 0usize;
    let ok = ReadProcessMemory(process, address, buf.as_mut_ptr(), buf.len(), &mut read);
    if ok == 0 {
        return String::new();
    }
    if unicode {
        let units: Vec<u16> = buf[..read]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(&buf[..read]).to_string()
    }
}
