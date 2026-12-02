//! Package identity for a title that was never installed as a package.
//!
//! The GDK runtime splits into a part that speaks to the console silicon and a
//! part that asks Windows' AppModel who the calling process is: package name,
//! family name, full name, install path. A machine that unzipped a console
//! package has the manifest on disk but nothing registered, so every one of
//! those queries returns "no package" and the runtime reports E_FAIL from
//! `InitializeApiImplEx2` before any GPU work starts.
//!
//! This module answers the AppModel queries the way a registered package would:
//! the identity declared in the title's own `appxmanifest.xml`, with the
//! publisher id derived from its publisher exactly as Windows derives it. The
//! patches are written into `xgameruntime.dll`'s import table because the entry
//! points it bound at load time are what the runtime actually calls.

use std::sync::OnceLock;

const ERROR_SUCCESS: i32 = 0;
const ERROR_INSUFFICIENT_BUFFER: i32 = 122;

/// `Identity` from the package's own manifest.
const NAME: &str = "RockstarGamesInc.28872443D20A7";
const PUBLISHER: &str = "CN=3164F9C2-2C28-4832-BBE3-A642A4EF0054";
/// SHA-256 of the publisher's UTF-16 form, first 64 bits, base32 over
/// `0123456789abcdefghjkmnpqrstvwxyz` — the value Windows appends to a package
/// family name.
const PUBLISHER_ID: &str = "k2ss7vbb13xte";
const FAMILY: &str = "RockstarGamesInc.28872443D20A7_k2ss7vbb13xte";
const FULL: &str = "RockstarGamesInc.28872443D20A7_1.0.2.1_x64__k2ss7vbb13xte";
const VERSION: [u16; 4] = [1, 0, 2, 1];
const ARCH_AMD64: u32 = 9;

static WIDE: OnceLock<[usize; 4]> = OnceLock::new();

fn wide(s: &str) -> usize {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    Box::leak(v.into_boxed_slice()).as_mut_ptr() as usize
}

/// The four strings `PACKAGE_ID` points at, allocated once for the process.
fn wide_strings() -> [usize; 4] {
    *WIDE.get_or_init(|| [wide(NAME), wide(PUBLISHER), wide(""), wide(PUBLISHER_ID)])
}

/// Copy `text` into a caller buffer with the AppModel convention: the length is
/// in UTF-16 code units, terminator included, and a short buffer reports only
/// how much would be needed.
unsafe fn fill(len: *mut u32, buf: *mut u16, text: &str) -> i32 {
    let need = text.encode_utf16().count() as u32 + 1;
    if !buf.is_null() && !len.is_null() && *len >= need {
        for (i, c) in text.encode_utf16().enumerate() {
            *buf.add(i) = c;
        }
        *buf.add(need as usize - 1) = 0;
        *len = need;
        return ERROR_SUCCESS;
    }
    if !len.is_null() {
        *len = need;
    }
    ERROR_INSUFFICIENT_BUFFER
}

pub(crate) fn game_dir() -> &'static str {
    static DIR: OnceLock<String> = OnceLock::new();
    DIR.get_or_init(|| unsafe {
        let mut buf = vec![0u16; 1024];
        let n =
            crate::fwd::GetModuleFileNameW(std::ptr::null_mut(), buf.as_mut_ptr(), 1024) as usize;
        let mut s = String::from_utf16_lossy(&buf[..n]);
        if let Some(cut) = s.rfind('\\') {
            s.truncate(cut + 1);
        }
        s
    })
}

// ---------------------------------------------------------------------------
// The answers. Each one is what a registered copy of this package returns.
// ---------------------------------------------------------------------------

#[no_mangle]
pub unsafe extern "system" fn XbsGetCurrentPackageFullName(len: *mut u32, buf: *mut u16) -> i32 {
    let rc = fill(len, buf, FULL);
    crate::journal(
        "identity",
        "GetCurrentPackageFullName",
        [len as usize, buf as usize, rc as usize, 0],
    );
    rc
}

#[no_mangle]
pub unsafe extern "system" fn XbsGetCurrentPackageFamilyName(len: *mut u32, buf: *mut u16) -> i32 {
    let rc = fill(len, buf, FAMILY);
    crate::journal(
        "identity",
        "GetCurrentPackageFamilyName",
        [len as usize, buf as usize, rc as usize, 0],
    );
    rc
}

#[no_mangle]
pub unsafe extern "system" fn XbsGetCurrentPackagePath(len: *mut u32, buf: *mut u16) -> i32 {
    let rc = fill(len, buf, game_dir());
    crate::journal(
        "identity",
        "GetCurrentPackagePath",
        [len as usize, buf as usize, rc as usize, 0],
    );
    rc
}

#[no_mangle]
pub unsafe extern "system" fn XbsGetCurrentPackagePath2(
    len: *mut u32,
    buf: *mut u16,
    kind: u32,
) -> i32 {
    let rc = fill(len, buf, game_dir());
    crate::journal(
        "identity",
        "GetCurrentPackagePath2",
        [len as usize, buf as usize, kind as usize, rc as usize],
    );
    rc
}

/// `PACKAGE_ID` as the AppModel defines it; the string pointers stay valid for
/// the life of the process.
#[no_mangle]
pub unsafe extern "system" fn XbsGetCurrentPackageId(len: *mut u32, buf: *mut u8) -> i32 {
    let need = 4 + 4 + 8 + 4 * 8;
    if !buf.is_null() && !len.is_null() && *len as usize >= need {
        let s = wide_strings();
        let id = buf as *mut u32;
        *id = 0;
        *id.add(1) = ARCH_AMD64;
        for (i, part) in VERSION.iter().enumerate() {
            *(buf.add(8 + i * 2) as *mut u16) = *part;
        }
        let p = buf.add(16) as *mut usize;
        *p = s[0] as usize;
        *p.add(1) = s[1] as usize;
        *p.add(2) = s[2] as usize;
        *p.add(3) = s[3] as usize;
        *len = need as u32;
        crate::journal(
            "identity",
            "GetCurrentPackageId",
            [len as usize, buf as usize, 0, 0],
        );
        return ERROR_SUCCESS;
    }
    if !len.is_null() {
        *len = need as u32;
    }
    crate::journal(
        "identity",
        "GetCurrentPackageId",
        [len as usize, buf as usize, need as usize, 0],
    );
    ERROR_INSUFFICIENT_BUFFER
}

#[no_mangle]
pub unsafe extern "system" fn XbsPackageNameAndPublisherIdFromFamilyName(
    family: *const u16,
    name_len: *mut u32,
    name: *mut u16,
    pub_len: *mut u32,
    pub_id: *mut u16,
) -> i32 {
    let rc = if fill(name_len, name, NAME) == ERROR_SUCCESS
        && fill(pub_len, pub_id, PUBLISHER_ID) == ERROR_SUCCESS
    {
        ERROR_SUCCESS
    } else {
        ERROR_INSUFFICIENT_BUFFER
    };
    crate::journal(
        "identity",
        "PackageNameAndPublisherIdFromFamilyName",
        [family as usize, name as usize, pub_id as usize, rc as usize],
    );
    rc
}

#[no_mangle]
pub unsafe extern "system" fn XbsPackageFamilyNameFromFullName(
    full: *const u16,
    len: *mut u32,
    family: *mut u16,
) -> i32 {
    let rc = fill(len, family, FAMILY);
    crate::journal(
        "identity",
        "PackageFamilyNameFromFullName",
        [full as usize, family as usize, rc as usize, 0],
    );
    rc
}

// ---------------------------------------------------------------------------
// Patching xgameruntime's import table.
// ---------------------------------------------------------------------------

type Hook = (&'static str, usize);

fn hooks() -> [Hook; 7] {
    [
        (
            "GetCurrentPackageFullName",
            XbsGetCurrentPackageFullName as *const () as usize,
        ),
        (
            "GetCurrentPackageFamilyName",
            XbsGetCurrentPackageFamilyName as *const () as usize,
        ),
        (
            "GetCurrentPackagePath",
            XbsGetCurrentPackagePath as *const () as usize,
        ),
        (
            "GetCurrentPackagePath2",
            XbsGetCurrentPackagePath2 as *const () as usize,
        ),
        (
            "GetCurrentPackageId",
            XbsGetCurrentPackageId as *const () as usize,
        ),
        (
            "PackageNameAndPublisherIdFromFamilyName",
            XbsPackageNameAndPublisherIdFromFamilyName as *const () as usize,
        ),
        (
            "PackageFamilyNameFromFullName",
            XbsPackageFamilyNameFromFullName as *const () as usize,
        ),
    ]
}

/// Rewrite every matching slot in the module's import table. Returns how many
/// entries changed; zero means the module did not import what we answer.
unsafe fn patch(module: *mut u8) -> usize {
    patch_named(module, &hooks())
}

/// The same rewrite for an arbitrary set of `(import name, replacement)`, so a
/// second interposer can share the table walk.
pub(crate) unsafe fn patch_named(module: *mut u8, list: &[Hook]) -> usize {
    let base = module as usize;
    let e_lfanew = *(base as *const u32).byte_add(0x3C) as usize;
    let optional = base + e_lfanew + 24;
    let magic = *(optional as *const u16);
    // PE32+ keeps the data directories 16 bytes further in than PE32.
    let dirs = optional + if magic == 0x20B { 112 } else { 96 };
    // Data directory entry 1 (imports): RVA then size, so eight bytes in.
    let import_rva = *(dirs as *const u32).byte_add(8) as usize;
    if import_rva == 0 {
        return 0;
    }

    // An unmapped table is retried a few dozen times while the loader works,
    // so the count of skipped slots is kept for the whole process: the journal
    // should say which slots were refused, not repeat it per attempt.
    static SKIPPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let mut patched = 0usize;
    let mut desc = base + import_rva;
    loop {
        let original = *(desc as *const u32) as usize;
        let name_rva = *(desc as *const u32).byte_add(12) as usize;
        let iat = *(desc as *const u32).byte_add(16) as usize;
        if original == 0 && name_rva == 0 && iat == 0 {
            break;
        }
        let thunk = base + if original != 0 { original } else { iat };
        let mut i = 0usize;
        loop {
            let entry = *(thunk as *const u64).add(i) as usize;
            if entry == 0 {
                break;
            }
            // Ordinals carry the high bit and have no name to match.
            if entry & (1 << 63) == 0 {
                let imported = base + entry + 2;
                for (want, replacement) in list.iter().copied() {
                    if cstr_eq(imported as *const u8, want) {
                        let slot = (base + iat) as *mut u64;
                        let slot = slot.add(i) as *mut usize;
                        // The loader inserts a module before mapping all of it;
                        // writing to an uncommitted IAT page is an access
                        // violation, so leave it for the next attempt.
                        if !committed(slot as usize) {
                            return patched;
                        }
                        if *slot != replacement {
                            // Only pages that are already writable are touched.
                            // An import slot can sit in a read-only image page,
                            // where VirtualProtect reports success but the
                            // store still faults, so it is skipped instead of
                            // attempted: such a slot is not one of ours.
                            if !writable(protection(slot as usize)) {
                                let skipped =
                                    SKIPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                                if skipped <= 8 {
                                    crate::raw_write(
                                        "identity",
                                        "patch-skipped-readonly",
                                        [slot as usize, protection(slot as usize) as usize, 0, 0],
                                    );
                                }
                            } else {
                                *slot = replacement;
                                patched += 1;
                            }
                        }
                    }
                }
            }
            i += 1;
        }
        desc += 20;
    }
    patched
}

/// Is this address inside a committed mapping right now?
fn committed(address: usize) -> bool {
    region(address)
        .map(|(state, _)| state == 0x1000)
        .unwrap_or(false)
}

/// Protection bits of the page holding `address`.
fn protection(address: usize) -> u32 {
    region(address).map(|(_, protect)| protect).unwrap_or(0)
}

/// A page this process may store into without touching its protection.
fn writable(protect: u32) -> bool {
    matches!(protect & 0xFF, 0x04 | 0x08 | 0x40 | 0x80)
}

fn region(address: usize) -> Option<(u32, u32)> {
    #[repr(C)]
    struct Info {
        base: usize,
        alloc_base: usize,
        alloc_protect: u32,
        _pad: u32,
        region_size: usize,
        state: u32,
        protect: u32,
        kind: u32,
        _pad2: u32,
    }
    let mut info: Info = unsafe { std::mem::zeroed() };
    let asked = unsafe {
        crate::fwd::VirtualQuery(
            address as *const u8,
            &mut info as *mut Info as *mut u8,
            std::mem::size_of::<Info>(),
        )
    };
    if asked == 0 {
        None
    } else {
        Some((info.state, info.protect))
    }
}

unsafe fn cstr_eq(a: *const u8, b: &str) -> bool {
    for (i, want) in b.bytes().enumerate() {
        if *a.add(i) != want {
            return false;
        }
    }
    *a.add(b.len()) == 0
}

/// One patcher per process: the shim rides along as seven copies, and seven
/// threads flipping the same page protection can fault each other mid-write.
fn claim() -> bool {
    let journal = match std::env::var_os("XBS_JOURNAL") {
        Some(path) => path,
        None => return true,
    };
    let mut lock = std::path::PathBuf::from(journal);
    lock.set_extension("identity.lock");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(lock)
        .is_ok()
}

extern "system" fn watcher(_: *mut u8) -> u32 {
    if !claim() {
        crate::raw_write("identity", "patch-owned-elsewhere", [0, 0, 0, 0]);
        return 0;
    }
    let name: Vec<u16> = "xgameruntime.dll\0".encode_utf16().collect();
    // The runtime is loaded as a dependency a little after our own module; the
    // table only matters before its first AppModel query.
    for _ in 0..4000 {
        unsafe {
            let module = crate::fwd::GetModuleHandleW(name.as_ptr());
            if !module.is_null() {
                // Let the loader finish mapping and run the module's own init.
                crate::fwd::Sleep(100);
                for _ in 0..40 {
                    let n = patch(module);
                    if n >= hooks().len() {
                        crate::raw_write(
                            "identity",
                            "patched-xgameruntime",
                            [module as usize, n, 0, 0],
                        );
                        return 0;
                    }
                    crate::fwd::Sleep(20);
                }
                crate::raw_write(
                    "identity",
                    "patched-partial",
                    [module as usize, patch(module), 0, 0],
                );
                return 0;
            }
            crate::fwd::Sleep(5);
        }
    }
    crate::raw_write("identity", "xgameruntime-never-loaded", [0, 0, 0, 0]);
    0
}

pub fn spawn_watcher() {
    unsafe {
        let start: extern "system" fn(*mut u8) -> u32 = watcher;
        crate::fwd::CreateThread(
            std::ptr::null_mut(),
            0,
            start,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
        );
    }
}

/// Start the watcher once, on the first shimmed call.
pub fn ensure_started() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(spawn_watcher);
}
