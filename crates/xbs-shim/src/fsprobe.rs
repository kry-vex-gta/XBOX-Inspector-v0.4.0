//! File namespace trace.
//!
//! The title builds its own virtual file system on top of a mount list that the
//! console platform is supposed to fill in. When a lookup inside that layer
//! fails, the title asserts with nothing on the outside saying which path it was
//! after. This module rewrites the title's own import table for the handful of
//! file APIs it uses, and calls the genuine system export. Two things happen on
//! the way through: a path naming the console's package drive (`G:\`) is
//! rewritten onto the directory the title runs from, and — when the launcher
//! asked for it with `XBS_FS_TRACE=1` — every path is journalled with its
//! result. The rewrite always runs, because without it the title cannot find
//! its own package; only the journalling is optional.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

const LIMIT: u32 = 60_000;

static CALLS: AtomicU32 = AtomicU32::new(0);

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("XBS_FS_TRACE").is_some())
}

fn note(kind: &str, path: &str, result: i64, error: u32) {
    if !enabled() || CALLS.fetch_add(1, Ordering::Relaxed) >= LIMIT {
        return;
    }
    crate::journal_text("fs", kind, &format!("{path}\t{result}\t{error}"));
}

unsafe fn wide_text(p: *const u16) -> String {
    if p.is_null() {
        return "<null>".into();
    }
    let mut n = 0usize;
    while n < 520 && *p.add(n) != 0 {
        n += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
}

unsafe fn ansi_text(p: *const u8) -> String {
    if p.is_null() {
        return "<null>".into();
    }
    let mut n = 0usize;
    while n < 520 && *p.add(n) != 0 {
        n += 1;
    }
    String::from_utf8_lossy(std::slice::from_raw_parts(p, n)).into_owned()
}

fn resolve(name: &str) -> usize {
    crate::real::resolve("kernel32", name)
}

/// The console drive the package is mounted on, mapped onto the directory the
/// title runs from. Without this the title asks the system for `G:\…`, which
/// only resolves when somebody happens to have set up a `subst` for it.
/// Whether the package letter is already a real drive in this session — the
/// launcher defines it, and then the system resolves the title's paths itself,
/// which is what the title's own file system expects to see.
fn drive_defined() -> bool {
    static DEFINED: OnceLock<bool> = OnceLock::new();
    *DEFINED.get_or_init(|| unsafe {
        // The launcher says whether it managed to define the letter; this is
        // the reliable answer, since a raw DOS device is not always reported
        // as a drive by the system either.
        if std::env::var_os("XBS_PACKAGE_DRIVE").is_some_and(|v| !v.is_empty()) {
            return true;
        }
        let slot = resolve("GetLogicalDrives");
        if slot == 0 {
            return false;
        }
        let drives: unsafe extern "system" fn() -> u32 = std::mem::transmute(slot);
        drives() & (1 << ('G' as u32 - 'A' as u32)) != 0
    })
}

fn mapped(path: &str) -> Option<String> {
    if drive_defined() {
        return None;
    }
    let mut chars = path.chars();
    let drive = chars.next()?;
    if !drive.eq_ignore_ascii_case(&'G') || chars.next()? != ':' {
        return None;
    }
    let rest = path[2..].trim_start_matches(['\\', '/']);
    let mut out = String::from(crate::identity::game_dir());
    out.push_str(rest);
    Some(out)
}

/// The title's path as the system should see it, when it names the package
/// drive, as a NUL-terminated wide string kept alive by the caller.
unsafe fn mapped_wide(name: *const u16) -> Option<Vec<u16>> {
    let translated = mapped(&wide_text(name))?;
    note("mapped", &translated, 0, 0);
    let mut wide: Vec<u16> = translated.encode_utf16().collect();
    wide.push(0);
    Some(wide)
}

unsafe fn mapped_ansi(name: *const u8) -> Option<Vec<u8>> {
    let translated = mapped(&ansi_text(name))?;
    note("mapped", &translated, 0, 0);
    let mut bytes = translated.into_bytes();
    bytes.push(0);
    Some(bytes)
}

type CreateFileW =
    unsafe extern "system" fn(*const u16, u32, u32, *mut u8, u32, u32, *mut u8) -> *mut u8;
type GetFileAttributesW = unsafe extern "system" fn(*const u16) -> u32;
type GetFileAttributesA = unsafe extern "system" fn(*const u8) -> u32;
type GetFileAttributesExW = unsafe extern "system" fn(*const u16, u32, *mut u8) -> i32;
type FindFirstFileW = unsafe extern "system" fn(*const u16, *mut u8) -> *mut u8;

fn real<T>(name: &'static str, cell: &'static OnceLock<usize>) -> Option<T> {
    let slot = *cell.get_or_init(|| resolve(name));
    if slot == 0 {
        None
    } else {
        Some(unsafe { std::mem::transmute_copy::<usize, T>(&slot) })
    }
}

unsafe extern "system" fn create_file_w(
    name: *const u16,
    access: u32,
    share: u32,
    sa: *mut u8,
    disposition: u32,
    flags: u32,
    template: *mut u8,
) -> *mut u8 {
    static REAL: OnceLock<usize> = OnceLock::new();
    let Some(f) = real::<CreateFileW>("CreateFileW", &REAL) else {
        return usize::MAX as *mut u8;
    };
    let translated = mapped_wide(name);
    let effective = translated.as_ref().map_or(name, |wide| wide.as_ptr());
    let path = wide_text(effective);
    let rc = f(effective, access, share, sa, disposition, flags, template);
    let error = crate::fwd::GetLastError();
    let ok = rc as isize != -1;
    note(
        if ok { "open" } else { "open-fail" },
        &path,
        rc as isize as i64,
        error,
    );
    rc
}

unsafe extern "system" fn get_attributes_w(name: *const u16) -> u32 {
    static REAL: OnceLock<usize> = OnceLock::new();
    let Some(f) = real::<GetFileAttributesW>("GetFileAttributesW", &REAL) else {
        return u32::MAX;
    };
    let translated = mapped_wide(name);
    let effective = translated.as_ref().map_or(name, |wide| wide.as_ptr());
    let path = wide_text(effective);
    let rc = f(effective);
    let error = crate::fwd::GetLastError();
    note("attributes", &path, rc as i64, error);
    rc
}

unsafe extern "system" fn get_attributes_a(name: *const u8) -> u32 {
    static REAL: OnceLock<usize> = OnceLock::new();
    let Some(f) = real::<GetFileAttributesA>("GetFileAttributesA", &REAL) else {
        return u32::MAX;
    };
    let translated = mapped_ansi(name);
    let effective = translated.as_ref().map_or(name, |bytes| bytes.as_ptr());
    let path = ansi_text(effective);
    let rc = f(effective);
    let error = crate::fwd::GetLastError();
    note("attributes-a", &path, rc as i64, error);
    rc
}

unsafe extern "system" fn get_attributes_ex_w(name: *const u16, level: u32, info: *mut u8) -> i32 {
    static REAL: OnceLock<usize> = OnceLock::new();
    let Some(f) = real::<GetFileAttributesExW>("GetFileAttributesExW", &REAL) else {
        return 0;
    };
    let translated = mapped_wide(name);
    let effective = translated.as_ref().map_or(name, |wide| wide.as_ptr());
    let path = wide_text(effective);
    let rc = f(effective, level, info);
    let error = crate::fwd::GetLastError();
    note("attributes-ex", &path, rc as i64, error);
    rc
}

unsafe extern "system" fn find_first_file_w(pattern: *const u16, data: *mut u8) -> *mut u8 {
    static REAL: OnceLock<usize> = OnceLock::new();
    let Some(f) = real::<FindFirstFileW>("FindFirstFileW", &REAL) else {
        return usize::MAX as *mut u8;
    };
    let translated = mapped_wide(pattern);
    let effective = translated.as_ref().map_or(pattern, |wide| wide.as_ptr());
    let path = wide_text(effective);
    let rc = f(effective, data);
    let error = crate::fwd::GetLastError();
    note("find", &path, rc as isize as i64, error);
    rc
}

fn hooks() -> [(&'static str, usize); 5] {
    [
        ("CreateFileW", create_file_w as *const () as usize),
        ("GetFileAttributesW", get_attributes_w as *const () as usize),
        ("GetFileAttributesA", get_attributes_a as *const () as usize),
        (
            "GetFileAttributesExW",
            get_attributes_ex_w as *const () as usize,
        ),
        ("FindFirstFileW", find_first_file_w as *const () as usize),
    ]
}

extern "system" fn watcher(_: *mut u8) -> u32 {
    unsafe {
        let image = crate::fwd::GetModuleHandleA(std::ptr::null());
        if image.is_null() {
            return 0;
        }
        let list = hooks();
        let n = crate::identity::patch_named(image, &list);
        if enabled() {
            crate::raw_write("fs", "trace-installed", [image as usize, n, list.len(), 0]);
        }
    }
    0
}

/// Install the file namespace hooks once, on the first shimmed call. The path
/// translation has to run whether or not the journal is on.
pub fn ensure_started() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let start: extern "system" fn(*mut u8) -> u32 = watcher;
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
