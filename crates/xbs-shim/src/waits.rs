//! Break the title's readiness polls.

//!

//! A console service announces itself by releasing a semaphore that a worker

//! thread signals once the console hardware has finished its part. Where that

//! hardware is absent the release never comes, and the title sits in

//!

//! ```text

//! loop { if WaitForSingleObject(semaphore, 0) == WAIT_OBJECT_0 { break } Sleep(10) }

//! ```

//!

//! forever — alive, idle, no window. A wait that has already spun dozens of

//! times without the handle ever being signalled is a readiness poll rather

//! than synchronisation, so it is answered as ready and the run continues.

//! Every break is journalled with the handle and the number of spins, so the

//! report shows exactly which service was faked instead of hanging silently.

#![allow(non_snake_case)]

use std::sync::atomic::{AtomicUsize, Ordering};

const WAIT_TIMEOUT: u32 = 258;

const WAIT_OBJECT_0: u32 = 0;

/// How many empty polls a handle gets before the wait is answered as ready.

/// The title's own loop sleeps 10 ms between polls, so this is ~a quarter of a

/// second of genuinely waiting before the shim decides the signal is absent.

const SPINS: usize = 24;

/// Handles and their empty-poll counts, fixed size so the hook never allocates

/// and never blocks.

const TRACKED: usize = 128;

static HANDLES: [AtomicUsize; TRACKED] = [const { AtomicUsize::new(0) }; TRACKED];

static COUNTS: [AtomicUsize; TRACKED] = [const { AtomicUsize::new(0) }; TRACKED];

static REAL_WAIT: AtomicUsize = AtomicUsize::new(0);

static REAL_WAIT_EX: AtomicUsize = AtomicUsize::new(0);

static ONCE: std::sync::Once = std::sync::Once::new();

#[link(name = "kernel32")]

extern "system" {

    fn VirtualProtect(address: *mut u8, size: usize, protect: u32, old: *mut u32) -> i32;

}

fn slot(handle: usize) -> usize {
    (handle >> 2) % TRACKED
}

fn bump(handle: usize) -> usize {
    let at = slot(handle);

    let known = HANDLES[at].load(Ordering::Relaxed);

    if known != handle {
        HANDLES[at].store(handle, Ordering::Relaxed);

        COUNTS[at].store(0, Ordering::Relaxed);
    }

    COUNTS[at].fetch_add(1, Ordering::Relaxed) + 1
}

const INFINITE: u32 = 0xFFFF_FFFF;

/// The render hand-off object the main thread waits on at `game+0x258DBA1`:

/// `obj = *(game+0x9844898) + 0x5A0`, counter at `obj+0x68`, semaphore at

/// `obj+0x70`. Read-only, for the journal.

/// Address of the hand-off counter (`obj+0x68`), once the object exists.

pub fn handoff_counter() -> Option<usize> {
    unsafe {
        let image = super::fwd::GetModuleHandleA(std::ptr::null()) as usize;

        let global = image + 0x9844898;

        if !super::faults::readable(global, 8) {
            return None;
        }

        let owner = (global as *const usize).read_unaligned();

        (owner >= 0x10000 && super::faults::readable(owner + 0x5A0, 0x80))
            .then_some(owner + 0x5A0 + 0x68)
    }
}

fn handoff() -> Option<(usize, usize)> {
    unsafe {
        let image = super::fwd::GetModuleHandleA(std::ptr::null()) as usize;

        let global = image + 0x9844898;

        if !super::faults::readable(global, 8) {
            return None;
        }

        let owner = (global as *const usize).read_unaligned();

        if owner < 0x10000 || !super::faults::readable(owner + 0x5A0, 0x80) {
            return None;
        }

        let obj = owner + 0x5A0;

        Some((
            ((obj + 0x70) as *const usize).read_unaligned(),
            ((obj + 0x68) as *const u32).read_unaligned() as usize,
        ))
    }
}

/// The job graph the barrier waits for (`game+0x14509B3E0` runs it): node

/// count at `owner+0xC`, node array at `owner+0x10`. Each node: its job at

/// `+0x0`, the remaining-dependency word at `+0x8`, the worker it is pinned

/// to at `+0xB`, and its dependents at `+0xA8`/`+0xB0`. The job object itself

/// carries the function to run at `+0xE8`, its state at `+0xF0` and its

/// affinity at `+0xE1`/`+0xE2`. Journalled on every barrier wait (capped),

/// so the node that never ran can be named and its function disassembled.

fn dump_graph() {
    use std::sync::atomic::AtomicU32;
    static DUMPS: AtomicU32 = AtomicU32::new(0);
    if DUMPS.fetch_add(1, Ordering::Relaxed) >= 4 {
        return;
    }
    unsafe {
        let image = super::fwd::GetModuleHandleA(std::ptr::null()) as usize;
        let owner = ((image + 0x9844898) as *const usize).read_unaligned();
        let ok = |p: usize, n: usize| p >= 0x10000 && super::faults::readable(p, n);
        if !ok(owner, 0x700) {
            return;
        }
        let q = |p: usize| (p as *const usize).read_unaligned();
        let d = |p: usize| (p as *const u32).read_unaligned() as usize;
        super::raw_write(
            "graph",
            "owner",
            [owner, d(owner + 0xC), d(owner + 0x1C), d(owner + 0x48)],
        );
        super::raw_write("graph", "image", [image, 0, 0, 0]);
        super::raw_write(
            "graph",
            "owner2",
            [
                q(owner),
                d(owner + 0xB0),
                d(owner + 0x608),
                d(owner + 0x690),
            ],
        );
        super::raw_write(
            "graph",
            "ptrs",
            [
                q(owner + 0x10),
                q(owner + 0xA8),
                q(owner + 0x8),
                d(owner + 0xB0),
            ],
        );
        // Dump every owner field that is a pointer to readable memory.
        for off in (0..0x700).step_by(8) {
            let v = q(owner + off);
            if v >= 0x10000 && ok(v, 0x40) {
                super::raw_write("graph", "fld", [off, v, q(v), q(v + 8)]);
            }
        }
        // Dump owner2 (q(owner)) fields too.
        let o2base = q(owner);
        if ok(o2base, 0x700) {
            for off in (0..0x700).step_by(8) {
                let v = q(o2base + off);
                if v >= 0x10000 && ok(v, 0x40) {
                    super::raw_write("graph", "fld2", [off, v, q(v), q(v + 8)]);
                }
            }
        }
        // Dump barrier (owner+0x5A0) fields.
        let barrier = owner + 0x5A0;
        if ok(barrier, 0x700) {
            for off in (0..0x700).step_by(8) {
                let v = q(barrier + off);
                if v >= 0x10000 && ok(v, 0x40) {
                    super::raw_write("graph", "fldbar", [off, v, q(v), q(v + 8)]);
                }
            }
        }
        // Dump structs pointed by barrier+0x78/+0x80/+0x90.
        for _boff in [0x78usize, 0x80, 0x90] {
            let _bp = q(barrier + _boff);
            if _bp >= 0x10000 && ok(_bp, 0x200) {
                for _k in 0..16usize {
                    super::raw_write("graph", "barstruct", [_boff, _k, q(_bp + _k * 8), 0]);
                }
            }
        }
        // Deep scan the three barrier-pointed structs for runs of readable ptrs.
        for _boff in [0x78usize, 0x80, 0x90] {
            let _bp = q(barrier + _boff);
            if _bp < 0x10000 || !ok(_bp, 0x40) {
                continue;
            }
            let mut _cur = 0usize;
            let mut _best = 0usize;
            let mut _bs = 0usize;
            let mut _cs = 0usize;
            for _k in 0..2048usize {
                let _e = q(_bp + _k * 8);
                if _e >= 0x10000 && ok(_e, 0x40) {
                    if _cur == 0 {
                        _cs = _k;
                    }
                    _cur += 1;
                    if _cur > _best {
                        _best = _cur;
                        _bs = _cs;
                    }
                } else {
                    _cur = 0;
                }
            }
            if _best >= 8 {
                super::raw_write("graph", "bararr", [_boff, _bp, _best, _bs]);
                // dump first 4
                for _t in 0..4usize {
                    let _idx = _bs + _t;
                    if _idx >= 2048 {
                        break;
                    }
                    let _e = q(_bp + _idx * 8);
                    if _e < 0x10000 || !ok(_e, 0x40) {
                        continue;
                    }
                    super::raw_write("graph", "bararrhead", [_boff, _idx, _e, q(_e)]);
                }
            }
        }
        // Barrier task array: count at barrier+0x8C, array at barrier+0x90 (0x28-byte elems).
        let bcount = d(barrier + 0x8C);
        super::raw_write("graph", "barcnt", [bcount, q(barrier + 0x90), 0, 0]);
        if bcount > 0 && bcount <= 256 {
            let barr = q(barrier + 0x90);
            if barr >= 0x10000 && ok(barr, bcount * 0x28) {
                for _i in 0..bcount {
                    let _e = barr + _i * 0x28;
                    super::raw_write("graph", "bartask", [_i, q(_e), q(_e + 8), q(_e + 0x10)]);
                    super::raw_write("graph", "bartask2", [q(_e + 0x18), q(_e + 0x20), 0, 0]);
                }
            }
        }
        let count = d(owner + 0xB0).min(128);
        if count == 0 {
            return;
        }
        // Large-array scan: for each owner field pointer, find runs of
        // consecutive readable pointers (potential task/node/job arrays).
        for off in (0..0x700).step_by(8) {
            let ptr = q(owner + off);
            if ptr < 0x10000 || !ok(ptr, 0x40) {
                continue;
            }
            let mut run_len = 0usize;
            let mut best_run = 0usize;
            let mut best_start = 0usize;
            let mut cur_start = 0usize;
            let mut cur_len = 0usize;
            for k in 0..512usize {
                let e = q(ptr + k * 8);
                if e >= 0x10000 && ok(e, 0x40) {
                    if cur_len == 0 {
                        cur_start = k;
                    }
                    cur_len += 1;
                    if cur_len > best_run {
                        best_run = cur_len;
                        best_start = cur_start;
                    }
                } else {
                    cur_len = 0;
                }
            }
            if best_run >= 16 {
                super::raw_write("graph", "bigarr", [off, ptr, best_run, best_start]);
                use std::sync::atomic::AtomicU32;
                static ST2: AtomicU32 = AtomicU32::new(0);
                if off == 0x40 && ST2.fetch_add(1, Ordering::Relaxed) == 0 {
                    for _t in 0..best_run {
                        let _idx = best_start + _t;
                        if _idx >= 512 {
                            break;
                        }
                        let _e = q(ptr + _idx * 8);
                        if _e < 0x10000 || !ok(_e, 0x100) {
                            continue;
                        }
                        let _f = q(_e + 0xE8);
                        if _f >= image + 0x1000 && _f < image + 0x5f40000 {
                            let _st = d(_e + 0xF0);
                            super::raw_write("graph", "pooljob", [_idx, _e, _f, _st]);
                        }
                        let _j = q(_e);
                        if _j >= 0x10000 && ok(_j, 0x100) {
                            let _f2 = q(_j + 0xE8);
                            if _f2 >= image + 0x1000 && _f2 < image + 0x5f40000 {
                                let _st2 = d(_j + 0xF0);
                                super::raw_write("graph", "poolnode", [_idx, _e, _j, _st2]);
                            }
                        }
                    }
                }
                static RH: AtomicU32 = AtomicU32::new(0);
                if RH.fetch_add(1, Ordering::Relaxed) < 6 {
                    for _t in 0..4usize {
                        let _idx = best_start + _t;
                        if _idx >= 512 {
                            break;
                        }
                        let _e = q(ptr + _idx * 8);
                        if _e < 0x10000 || !ok(_e, 0x40) {
                            continue;
                        }
                        super::raw_write("graph", "runhead", [off, _idx, _e, q(_e)]);
                        super::raw_write(
                            "graph",
                            "runhead2",
                            [q(_e + 8), q(_e + 0x10), q(_e + 0x18), q(_e + 0x20)],
                        );
                    }
                }
                // Dump entries that look like jobs or nodes (function in module range).
                let mut _i = best_start;
                while _i < best_start + best_run && _i < 512 {
                    let e = q(ptr + _i * 8);
                    if e >= 0x10000 && ok(e, 0x100) {
                        let f = q(e + 0xE8);
                        if f >= image + 0x1000 && f < image + 0x5f40000 {
                            let st = d(e + 0xF0);
                            let af = *((e + 0xE1) as *const u8) as usize
                                | ((*((e + 0xE2) as *const u8) as usize) << 8);
                            super::raw_write("graph", "bighit-job", [off, _i, e, f]);
                            super::raw_write("graph", "bighit-st", [st, af, 0, 0]);
                            use std::sync::atomic::AtomicU32;
                            static SDONE: AtomicU32 = AtomicU32::new(0);
                            if SDONE.fetch_add(1, Ordering::Relaxed) == 0 {
                                for _k in 0..32usize {
                                    super::raw_write("graph", "struct", [_k, q(e + _k * 8), 0, 0]);
                                }
                            }
                        }
                        if ok(e, 0xC0) {
                            let j = q(e);
                            if j >= 0x10000 && ok(j, 0x100) {
                                let f2 = q(j + 0xE8);
                                if f2 >= image + 0x1000 && f2 < image + 0x5f40000 {
                                    let st2 = d(j + 0xF0);
                                    super::raw_write("graph", "bighit-node", [off, _i, e, j]);
                                    super::raw_write("graph", "bighit-ndst", [st2, f2, 0, 0]);
                                }
                            }
                        }
                    }
                    _i += 1;
                }
            }
        }
        // Also scan owner2=q(owner).
        let o2 = q(owner);
        if o2 >= 0x10000 && ok(o2, 0x40) {
            let mut cur_len = 0usize;
            let mut best_run = 0usize;
            let mut best_start = 0usize;
            for k in 0..512usize {
                let e = q(o2 + k * 8);
                if e >= 0x10000 && ok(e, 0x40) {
                    if cur_len == 0 {
                        best_start = k;
                    } // track start lazily
                    cur_len += 1;
                    if cur_len > best_run {
                        best_run = cur_len;
                    }
                } else {
                    cur_len = 0;
                }
            }
            super::raw_write("graph", "bigarr2", [o2, best_run, 0, 0]);
        }
        // Candidate detection across owner and owner2=q(owner).
        let bases: [(usize, usize); 2] = [(owner, 0), (q(owner), 1)];
        for (base, tag) in bases.iter() {
            if *base < 0x10000 || !ok(*base, 0x700) {
                continue;
            }
            for off in (0..0x700).step_by(8) {
                let ptr = q(*base + off);
                if ptr < 0x10000 || !ok(ptr, 0x40) {
                    continue;
                }
                // node-array shape
                let mut vn = 0usize;
                for k in 0..8usize {
                    let n = q(ptr + k * 8);
                    if n < 0x10000 || !ok(n, 0xC0) {
                        break;
                    }
                    let j = q(n);
                    if j < 0x10000 || !ok(j, 0x100) {
                        break;
                    }
                    vn += 1;
                }
                if vn >= 2 {
                    super::raw_write("graph", "cand-node", [tag | (off << 4), ptr, vn, count]);
                }
                // job-array shape
                let mut vj = 0usize;
                for k in 0..8usize {
                    let j = q(ptr + k * 8);
                    if j < 0x10000 || !ok(j, 0x100) {
                        break;
                    }
                    let f = q(j + 0xE8);
                    if f < 0x10000 {
                        break;
                    }
                    vj += 1;
                }
                if vj >= 2 {
                    super::raw_write("graph", "cand-job", [tag | (off << 4), ptr, vj, count]);
                }
            }
        }
        // Pick best candidate.
        let mut best_ptr: usize = 0;
        let mut best_valid: usize = 0;
        let mut best_is_job: bool = false;
        for (base, _tag) in bases.iter() {
            if *base < 0x10000 || !ok(*base, 0x700) {
                continue;
            }
            for off in (0..0x700).step_by(8) {
                let ptr = q(*base + off);
                if ptr < 0x10000 || !ok(ptr, 0x40) {
                    continue;
                }
                let mut vn = 0usize;
                for k in 0..8usize {
                    let n = q(ptr + k * 8);
                    if n < 0x10000 || !ok(n, 0xC0) {
                        break;
                    }
                    let j = q(n);
                    if j < 0x10000 || !ok(j, 0x100) {
                        break;
                    }
                    vn += 1;
                }
                if vn > best_valid {
                    best_valid = vn;
                    best_ptr = ptr;
                    best_is_job = false;
                }
                let mut vj = 0usize;
                for k in 0..8usize {
                    let j = q(ptr + k * 8);
                    if j < 0x10000 || !ok(j, 0x100) {
                        break;
                    }
                    let f = q(j + 0xE8);
                    if f < 0x10000 {
                        break;
                    }
                    vj += 1;
                }
                if vj > best_valid {
                    best_valid = vj;
                    best_ptr = ptr;
                    best_is_job = true;
                }
            }
        }
        if best_ptr == 0 || best_valid < 2 {
            super::raw_write("graph", "scan-fail", [owner, count, best_valid, 0]);
            return;
        }
        super::raw_write(
            "graph",
            "scan-pick",
            [best_ptr, best_valid, if best_is_job { 1 } else { 0 }, count],
        );
        if best_is_job {
            for i in 0..count {
                let job = q(best_ptr + i * 8);
                if !ok(job, 0x100) {
                    super::raw_write("graph", "job-bad", [i, job, 0, 0]);
                    continue;
                }
                let function = q(job + 0xE8);
                let state = d(job + 0xF0);
                let affinity = *((job + 0xE1) as *const u8) as usize
                    | ((*((job + 0xE2) as *const u8) as usize) << 8);
                super::raw_write("graph", "job", [i, function, state, affinity]);
            }
            return;
        }
        let nodes = best_ptr;
        for i in 0..count {
            let node = q(nodes + i * 8);
            if !ok(node, 0xC0) {
                super::raw_write("graph", "node-bad", [i, node, 0, 0]);
                continue;
            }
            let word = (node as *const u8).add(8).cast::<u16>().read_unaligned() as usize;
            let pin = *((node + 0xB) as *const u8) as usize;
            let dependents = ((node + 0xB0) as *const u16).read_unaligned() as usize;
            let job = q(node);
            let target = if ok(job, 8) { q(job) } else { 0 };
            super::raw_write(
                "graph",
                "node",
                [i | (pin << 16) | (word << 32), job, target, dependents],
            );
            if ok(job, 0x100) {
                let function = q(job + 0xE8);
                let state = d(job + 0xF0);
                let affinity = *((job + 0xE1) as *const u8) as usize
                    | ((*((job + 0xE2) as *const u8) as usize) << 8);
                super::raw_write("graph", "job", [i, function, state, affinity]);
            }
        }
    }
}

/// The hand-off barrier break is opt-in (`XBS_BREAK_HANDOFF=1`) until it is

/// proven safe: answering the barrier early lets the main thread read state

/// the stuck job graph never produced.

fn handoff_break_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

    *ON.get_or_init(|| std::env::var_os("XBS_BREAK_HANDOFF").is_some())
}

/// Observation only: every INFINITE wait, the thread that makes it and, once

/// it returns, what it returned. Capped so a busy waiter cannot flood.

fn note_infinite(tag: &str, handle: usize, result: usize) {
    use std::sync::atomic::AtomicU32;

    static N: AtomicU32 = AtomicU32::new(0);

    if N.fetch_add(1, Ordering::Relaxed) >= 256 {
        return;
    }

    // TEB.ClientId.UniqueThread

    let tid: usize;

    unsafe {
        std::arch::asm!("mov {}, qword ptr gs:[0x48]", out(reg) tid, options(nostack, preserves_flags))
    };

    let (lock, counter) = handoff().unwrap_or((0, 0));

    let tag = if lock != 0 && lock == handle {
        if tag == "infinite-enter" {
            "handoff-enter"
        } else {
            "handoff-exit"
        }
    } else {
        tag
    };

    super::raw_write("wait", tag, [handle, tid, result, counter]);
}

extern "system" fn wait_hook(handle: usize, milliseconds: u32) -> u32 {
    let address = REAL_WAIT.load(Ordering::Relaxed);

    if address == 0 {
        return WAIT_TIMEOUT;
    }

    let real: unsafe extern "system" fn(usize, u32) -> u32 =
        unsafe { std::mem::transmute(address) };

    if milliseconds == INFINITE && handoff_break_enabled() {
        if let Some((lock, before)) = handoff() {
            if lock == handle {
                // The barrier at `game+0x258DB70`: wait for real, in slices,

                // and only answer it when the outstanding-work counter has

                // not moved for the whole window (nothing is completing).

                note_infinite("infinite-enter", handle, 0);

                for _ in 0..20 {
                    let got = unsafe { real(handle, 100) };

                    if got != WAIT_TIMEOUT {
                        note_infinite("infinite-exit", handle, got as usize);

                        return got;
                    }
                }

                let after = handoff().map(|h| h.1).unwrap_or(0);

                if after == before {
                    super::raw_write("wait", "handoff-break", [handle, before, after, 2000]);

                    return WAIT_OBJECT_0;
                }

                return unsafe { real(handle, milliseconds) };
            }
        }
    }

    if milliseconds == INFINITE {
        if let Some((lock, _)) = handoff() {
            if lock == handle {
                let got = unsafe { real(handle, 1000) };

                if got != WAIT_TIMEOUT {
                    return got;
                }

                dump_graph();
            }
        }

        note_infinite("infinite-enter", handle, 0);

        let answered = unsafe { real(handle, milliseconds) };

        note_infinite("infinite-exit", handle, answered as usize);

        return answered;
    }

    let answered = unsafe { real(handle, milliseconds) };

    if answered != WAIT_TIMEOUT || milliseconds != 0 {
        return answered;
    }

    let spins = bump(handle);

    if spins > SPINS {
        if spins == SPINS + 1 {
            super::raw_write(
                "wait",
                "spin-break",
                [handle, milliseconds as usize, spins, 0],
            );
        }

        return WAIT_OBJECT_0;
    }

    answered
}

extern "system" fn wait_ex_hook(handle: usize, milliseconds: u32, alertable: u32) -> u32 {
    let address = REAL_WAIT_EX.load(Ordering::Relaxed);

    if address == 0 {
        return WAIT_TIMEOUT;
    }

    let real: unsafe extern "system" fn(usize, u32, u32) -> u32 =
        unsafe { std::mem::transmute(address) };

    let answered = unsafe { real(handle, milliseconds, alertable) };

    if answered != WAIT_TIMEOUT || milliseconds != 0 {
        return answered;
    }

    let spins = bump(handle);

    if spins > SPINS {
        if spins == SPINS + 1 {
            super::raw_write(
                "wait",
                "spin-break-ex",
                [handle, milliseconds as usize, spins, 0],
            );
        }

        return WAIT_OBJECT_0;
    }

    answered
}

/// The name an import thunk points at, `None` past the end of the array.

unsafe fn thunk_name(original: *const usize, index: usize) -> Option<&'static [u8]> {
    let value = original.add(index).read_unaligned();

    if value == 0 || value >> 63 != 0 {
        return None;
    }

    let name = (value as *const u8).add(2);

    let mut len = 0usize;

    while len < 128 && *name.add(len) != 0 {
        len += 1;
    }

    Some(std::slice::from_raw_parts(name, len))
}

/// Point every reference the title image holds to `WaitForSingleObject` and

/// `WaitForSingleObjectEx` at the breaker. The loader has already bound the

/// import table, so the slots hold the resolved system addresses; scanning the

/// image for those exact words finds the import slots without parsing the

/// import directory, and cannot touch anything else.

unsafe fn patch() {
    if !super::faults::primary_copy() {
        return;
    }

    let image = super::fwd::GetModuleHandleA(std::ptr::null()) as usize;

    if image < 0x10000 || (image as *const u16).read_unaligned() != 0x5A4D {
        return;
    }

    let pe = image + (image as *const u32).add(0xF).read_unaligned() as usize;

    if (pe as *const u32).read_unaligned() != 0x0000_4550 {
        return;
    }

    let optional = pe + 24;

    let size = ((optional + 56) as *const u32).read_unaligned() as usize; // SizeOfImage

    let real_wait = resolve(b"WaitForSingleObject");

    let real_ex = resolve(b"WaitForSingleObjectEx");

    if real_wait.is_null() || size == 0 {
        return;
    }

    REAL_WAIT.store(real_wait as usize, Ordering::Relaxed);

    if !real_ex.is_null() {
        REAL_WAIT_EX.store(real_ex as usize, Ordering::Relaxed);
    }

    // The title's own import slots, by their offsets in this build. The generic

    // scan below catches every other reference, but these two are the ones the

    // start-up wait loop calls, and they must be found even when the api-set

    // forwarder address differs from the one `GetProcAddress` reports.

    let mut patched = 0usize;

    for (rva, hook, store) in [
        (0x6793B20usize, wait_hook as usize, &REAL_WAIT),
        (0x6793B28usize, wait_ex_hook as usize, &REAL_WAIT_EX),
    ] {
        let at = image + rva;

        if !super::faults::readable(at, 8) {
            continue;
        }

        let previous = (at as *const usize).read_unaligned();

        if previous < 0x10000 || previous == hook {
            continue;
        }

        store.store(previous, Ordering::Relaxed);

        let mut old = 0u32;

        VirtualProtect(at as *mut u8, 8, 0x04, &mut old);

        (at as *mut usize).write_unaligned(hook);

        VirtualProtect(at as *mut u8, 8, old, &mut old);

        patched += 1;
    }

    let (wait, wait_ex) = (real_wait as usize, real_ex as usize);

    let mut page = image;

    while page < image + size {
        if super::faults::readable(page, 8) {
            let mut at = page;

            while at + 8 <= page + 0x1000 {
                let value = (at as *const usize).read_unaligned();

                let hook = if value == wait {
                    Some(wait_hook as usize)
                } else if wait_ex != 0 && value == wait_ex {
                    Some(wait_ex_hook as usize)
                } else {
                    None
                };

                if let Some(hook) = hook {
                    let mut old = 0u32;

                    VirtualProtect(at as *mut u8, 8, 0x04, &mut old);

                    (at as *mut usize).write_unaligned(hook);

                    VirtualProtect(at as *mut u8, 8, old, &mut old);

                    patched += 1;
                }

                at += 8;
            }
        }

        page += 0x1000;
    }

    super::raw_write("wait", "patched", [patched, image, size, 0]);
}

/// The address the loader bound a synchronisation export to. It is asked of

/// every module that could own it, because an api-set forwarder, `kernelbase`

/// and `kernel32` can each answer with a different thunk.

unsafe fn resolve(name: &[u8]) -> *mut u8 {
    let mut full = name.to_vec();

    full.push(0);

    for module in [
        c"api-ms-win-core-synch-l1-1-0.dll".as_ptr(),
        c"api-ms-win-core-synch-l2-1-0.dll".as_ptr(),
        c"kernelbase.dll".as_ptr(),
        c"kernel32.dll".as_ptr(),
    ] {
        let handle = super::fwd::GetModuleHandleA(module as *const u8);

        if handle.is_null() {
            continue;
        }

        let found = super::fwd::GetProcAddress(handle, full.as_ptr());

        if !found.is_null() {
            return found;
        }
    }

    std::ptr::null_mut()
}

/// Installed from the first shimmed call, never under the loader lock.

pub fn ensure() {
    ONCE.call_once(|| unsafe { patch() });
}
