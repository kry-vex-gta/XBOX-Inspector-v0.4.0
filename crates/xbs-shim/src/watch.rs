//! Hardware write watchpoint: who writes a given word, without touching code.
//!
//! A barrier the title waits on (`game+0x258DB70`) counts outstanding work in
//! a word that is reached through computed pointers, so a static search
//! cannot find every writer. Debug register 0 is armed on that word in every
//! thread of the process; each write raises a single-step exception that the
//! fault handler journals (`watch hit`: instruction, thread, new value) and
//! continues past. Nothing in the title changes: the watch only observes.
//!
//! Armed from a background thread once the watched object exists; threads
//! created later are armed on the next sweep.

#![allow(non_snake_case)]

use std::sync::atomic::{AtomicUsize, Ordering};

/// Address being watched (0 = none).
pub static TARGET: AtomicUsize = AtomicUsize::new(0);

const TH32CS_SNAPTHREAD: u32 = 0x4;
const THREAD_ALL: u32 = 0x0002 | 0x0008 | 0x0010; // suspend/resume, get, set context
const CONTEXT_DEBUG_REGISTERS: u32 = 0x0010_0010;

#[repr(C)]
struct ThreadEntry {
    size: u32,
    usage: u32,
    tid: u32,
    owner_pid: u32,
    base_pri: i32,
    delta_pri: i32,
    flags: u32,
}

#[repr(C, align(16))]
struct Context([u8; 0x4D0]);

#[link(name = "kernel32")]
extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
    fn Thread32First(snap: isize, entry: *mut ThreadEntry) -> i32;
    fn Thread32Next(snap: isize, entry: *mut ThreadEntry) -> i32;
    fn OpenThread(access: u32, inherit: i32, tid: u32) -> isize;
    fn SuspendThread(thread: isize) -> u32;
    fn ResumeThread(thread: isize) -> u32;
    fn GetThreadContext(thread: isize, ctx: *mut Context) -> i32;
    fn SetThreadContext(thread: isize, ctx: *const Context) -> i32;
    fn CloseHandle(h: isize) -> i32;
    fn GetCurrentProcessId() -> u32;
    fn GetCurrentThreadId() -> u32;
    fn Sleep(ms: u32);
}

/// Arm DR0 as a 4-byte write watch on `target` in thread `tid`.
unsafe fn arm(tid: u32, target: usize) -> bool {
    let h = OpenThread(THREAD_ALL, 0, tid);
    if h == 0 {
        return false;
    }
    let mut ok = false;
    if SuspendThread(h) != u32::MAX {
        let mut ctx = Context([0; 0x4D0]);
        (ctx.0.as_mut_ptr().add(0x30) as *mut u32).write(CONTEXT_DEBUG_REGISTERS);
        if GetThreadContext(h, &mut ctx) != 0 {
            let p = ctx.0.as_mut_ptr();
            (p.add(0x48) as *mut u64).write(target as u64); // Dr0
            let dr7 = (p.add(0x70) as *const u64).read();
            // L0 | RW0 = write (01) | LEN0 = 4 bytes (11)
            let dr7 = (dr7 & !0x000F_0003) | 1 | (1 << 16) | (3 << 18);
            (p.add(0x70) as *mut u64).write(dr7);
            (p.add(0x30) as *mut u32).write(CONTEXT_DEBUG_REGISTERS);
            ok = SetThreadContext(h, &ctx) != 0;
            // Read back: what the thread really holds now.
            let mut back = Context([0; 0x4D0]);
            (back.0.as_mut_ptr().add(0x30) as *mut u32).write(CONTEXT_DEBUG_REGISTERS);
            if GetThreadContext(h, &mut back) != 0 {
                static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                if N.fetch_add(1, Ordering::Relaxed) < 6 {
                    let q = back.0.as_ptr();
                    crate::raw_write(
                        "watch",
                        "readback",
                        [
                            tid as usize,
                            (q.add(0x48) as *const u64).read() as usize,
                            (q.add(0x70) as *const u64).read() as usize,
                            0,
                        ],
                    );
                }
            }
        }
        ResumeThread(h);
    }
    CloseHandle(h);
    ok
}

extern "system" fn sweeper(_: *mut u8) -> u32 {
    unsafe {
        let me = GetCurrentThreadId();
        let pid = GetCurrentProcessId();
        let mut armed: Vec<u32> = Vec::new();
        // Wait for the watched object, then keep arming new threads for ~2 min.
        for _ in 0..240_000 {
            // The owner global is replaced during start-up; follow it.
            if let Some(now) = crate::waits::handoff_counter() {
                let was = TARGET.load(Ordering::Relaxed);
                if was != 0 && now != was {
                    TARGET.store(now, Ordering::Relaxed);
                    armed.clear();
                    crate::raw_write(
                        "watch",
                        "retarget",
                        [now, (now as *const u32).read_volatile() as usize, was, 0],
                    );
                }
            }
            let target = TARGET.load(Ordering::Relaxed);
            if target == 0 {
                if let Some(t) = crate::waits::handoff_counter() {
                    TARGET.store(t, Ordering::Relaxed);
                    crate::raw_write(
                        "watch",
                        "target",
                        [t, (t as *const u32).read_volatile() as usize, 0, 0],
                    );
                }
                Sleep(1);
                continue;
            }
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snap != -1 {
                let mut e = ThreadEntry {
                    size: std::mem::size_of::<ThreadEntry>() as u32,
                    usage: 0,
                    tid: 0,
                    owner_pid: 0,
                    base_pri: 0,
                    delta_pri: 0,
                    flags: 0,
                };
                let mut more = Thread32First(snap, &mut e) != 0;
                while more {
                    if e.owner_pid == pid && e.tid != me && !armed.contains(&e.tid) {
                        let ok = arm(e.tid, target);
                        static LOGGED: std::sync::atomic::AtomicU32 =
                            std::sync::atomic::AtomicU32::new(0);
                        if LOGGED.fetch_add(1, Ordering::Relaxed) < 24 {
                            crate::raw_write(
                                "watch",
                                "arm",
                                [e.tid as usize, ok as usize, target, 0],
                            );
                        }
                        if ok {
                            armed.push(e.tid);
                        }
                    }
                    more = Thread32Next(snap, &mut e) != 0;
                }
                CloseHandle(snap);
            }
            Sleep(50);
        }
    }
    0
}

/// Start the sweeper once, when `XBS_WATCH_HANDOFF` is set.
pub fn ensure() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        // One sweeper per process, from whichever copy of the shim runs
        // first: the variable lives in the process environment block.
        if std::env::var_os("XBS_WATCH_HANDOFF").is_none()
            || std::env::var_os("XBS_WATCH_RUNNING").is_some()
        {
            return;
        }
        std::env::set_var("XBS_WATCH_RUNNING", "1");
        let start: extern "system" fn(*mut u8) -> u32 = sweeper;
        crate::fwd::CreateThread(
            std::ptr::null_mut(),
            0,
            start,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
        );
    });
}

/// Called from the fault handler for `EXCEPTION_SINGLE_STEP`: journal a hit
/// on the watched word and continue. Returns false if it was not ours.
pub unsafe fn on_single_step(context: *mut u8) -> bool {
    // The sweeper may live in another copy of this library; the target is
    // derived from the title's own global, so every copy agrees on it.
    let target = crate::waits::handoff_counter().unwrap_or(0);
    if target == 0 || context.is_null() {
        return false;
    }
    let dr6 = context.add(0x68) as *mut u64;
    // Any DR0 hit is ours, even on an old target: clear it and go on.
    if dr6.read_unaligned() & 1 == 0 {
        return false;
    }
    dr6.write_unaligned(0);
    static HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if HITS.fetch_add(1, Ordering::Relaxed) < 128 {
        let rip = (context.add(0xF8) as *const u64).read_unaligned() as usize;
        let rsp = (context.add(0x98) as *const u64).read_unaligned() as usize;
        let ret = if crate::faults::readable(rsp, 8) {
            (rsp as *const usize).read_unaligned()
        } else {
            0
        };
        crate::raw_write(
            "watch",
            "hit",
            [
                rip,
                GetCurrentThreadId() as usize,
                (target as *const u32).read_volatile() as usize,
                ret,
            ],
        );
    }
    true
}
