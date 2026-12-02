//! UEE execution backend (Windows x64, in-process).
//!
//! Pipeline (each stage recorded in the lifecycle trace):
//!   policy checks (W^X, implicit TLS, entry in executable section)
//!   → resolve ALL imports against the capability table (fail before allocation)
//!   → VirtualAlloc(preferred base, else any) → map → relocate to actual base → bind IAT
//!   → copy → per-section VirtualProtect → FlushInstructionCache
//!   → TLS callbacks (DLL_PROCESS_ATTACH) → entry() → TLS callbacks (DLL_PROCESS_DETACH) → free.
//!
//! Only images authorized by package-gate may reach this code. Crash isolation is the
//! caller's job (`uee launch` runs this in a child process).

use std::ffi::{c_void, CString};
use uee_core::{Lifecycle, Result, Stage, UeeError};
use uee_pe::map::{bind_imports, ImportResolver, MappedImage};
use uee_pe::{ImportKind, Pe};

const SCN_EXEC: u32 = 0x2000_0000;
const SCN_READ: u32 = 0x4000_0000;
const SCN_WRITE: u32 = 0x8000_0000;

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;
    pub const MEM_COMMIT: u32 = 0x1000;
    pub const MEM_RESERVE: u32 = 0x2000;
    pub const MEM_RELEASE: u32 = 0x8000;
    pub const PAGE_NOACCESS: u32 = 0x01;
    pub const PAGE_READONLY: u32 = 0x02;
    pub const PAGE_READWRITE: u32 = 0x04;
    pub const PAGE_EXECUTE: u32 = 0x10;
    pub const PAGE_EXECUTE_READ: u32 = 0x20;
    #[link(name = "kernel32")]
    extern "system" {
        pub fn VirtualAlloc(a: *mut c_void, n: usize, t: u32, p: u32) -> *mut c_void;
        pub fn VirtualProtect(a: *mut c_void, n: usize, p: u32, old: *mut u32) -> i32;
        pub fn VirtualFree(a: *mut c_void, n: usize, t: u32) -> i32;
        pub fn FlushInstructionCache(h: *mut c_void, a: *const c_void, n: usize) -> i32;
        pub fn GetCurrentProcess() -> *mut c_void;
        pub fn GetModuleHandleA(n: *const i8) -> *mut c_void;
        pub fn GetProcAddress(h: *mut c_void, n: *const i8) -> *mut c_void;
        pub fn GetLastError() -> u32;
    }
}

/// Capability table: which imports UEE may satisfy, and how.
/// v0.1.0 has only OS passthrough for an explicit allowlist of side-effect-free
/// kernel32 functions resolved from already-loaded modules (no LoadLibrary).
#[derive(Debug, Clone)]
pub struct CapabilityTable {
    passthrough: Vec<(String, String)>,
}

impl Default for CapabilityTable {
    fn default() -> Self {
        let k = |n: &str| ("kernel32.dll".to_string(), n.to_string());
        CapabilityTable {
            passthrough: vec![
                k("GetCurrentProcessId"),
                k("GetCurrentThreadId"),
                k("GetTickCount64"),
                k("QueryPerformanceCounter"),
                k("QueryPerformanceFrequency"),
            ],
        }
    }
}

impl CapabilityTable {
    pub fn allows(&self, dll: &str, name: &str) -> bool {
        self.passthrough
            .iter()
            .any(|(d, n)| d.eq_ignore_ascii_case(dll) && n == name)
    }
}

impl ImportResolver for CapabilityTable {
    fn resolve(&self, dll: &str, kind: &ImportKind) -> Result<u64> {
        let name = match kind {
            ImportKind::ByName { name, .. } => name,
            ImportKind::ByOrdinal(o) => {
                return Err(UeeError::MissingCapability(format!(
                    "{dll}!#{o}: ordinal imports have no UEE capability (stage=bind)"
                )))
            }
        };
        if !self.allows(dll, name) {
            return Err(UeeError::MissingCapability(format!(
                "{dll}!{name}: not in UEE capability table (stage=bind)"
            )));
        }
        os_lookup(dll, name)
    }
}

#[cfg(windows)]
fn os_lookup(dll: &str, name: &str) -> Result<u64> {
    let d = CString::new(dll).map_err(|_| UeeError::InvalidPackage("NUL in dll name".into()))?;
    let n =
        CString::new(name).map_err(|_| UeeError::InvalidPackage("NUL in import name".into()))?;
    let h = unsafe { sys::GetModuleHandleA(d.as_ptr()) };
    if h.is_null() {
        return Err(UeeError::MissingCapability(format!(
            "{dll} not loaded in host (stage=bind)"
        )));
    }
    let p = unsafe { sys::GetProcAddress(h, n.as_ptr()) };
    if p.is_null() {
        return Err(UeeError::MissingCapability(format!(
            "{dll}!{name} not exported by host OS (stage=bind)"
        )));
    }
    Ok(p as u64)
}

#[cfg(not(windows))]
fn os_lookup(dll: &str, name: &str) -> Result<u64> {
    Err(UeeError::MissingCapability(format!(
        "{dll}!{name}: OS passthrough only on Windows"
    )))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecReport {
    pub preferred_base: u64,
    pub actual_base: u64,
    pub relocations_applied: u32,
    pub imports_bound: usize,
    pub tls_attach_callbacks: usize,
    pub tls_detach_callbacks: usize,
    pub entry_result: u64,
}

/// Page protection for a section; `None` = forbidden by W^X policy.
fn protection(ch: u32) -> Option<u32> {
    let (x, r, w) = (ch & SCN_EXEC != 0, ch & SCN_READ != 0, ch & SCN_WRITE != 0);
    #[cfg(windows)]
    use sys::*;
    #[cfg(not(windows))]
    let (PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE, PAGE_EXECUTE, PAGE_EXECUTE_READ) =
        (1u32, 2u32, 4u32, 0x10u32, 0x20u32);
    Some(match (x, r, w) {
        (true, _, true) => return None,
        (true, true, false) => PAGE_EXECUTE_READ,
        (true, false, false) => PAGE_EXECUTE,
        (false, _, true) => PAGE_READWRITE,
        (false, true, false) => PAGE_READONLY,
        (false, false, false) => PAGE_NOACCESS,
    })
}

/// Static policy checks that need no memory allocation.
pub fn preflight(pe: &Pe<'_>, caps: &CapabilityTable) -> Result<()> {
    for s in &pe.sections {
        if protection(s.characteristics).is_none() {
            return Err(UeeError::InvalidAbi(format!(
                "section {} is writable+executable (W^X policy, stage=prepare)",
                s.name
            )));
        }
    }
    let entry_ok = pe.sections.iter().any(|s| {
        s.characteristics & SCN_EXEC != 0
            && pe.entry_rva >= s.virtual_address
            && (pe.entry_rva as u64)
                < s.virtual_address as u64 + s.virtual_size.max(s.raw_size) as u64
    });
    if pe.entry_rva == 0 || !entry_ok {
        return Err(UeeError::InvalidAbi(format!(
            "entry RVA 0x{:x} not inside an executable section",
            pe.entry_rva
        )));
    }
    if let Some(t) = pe.tls()? {
        if t.raw_end_rva > t.raw_start_rva || t.zero_fill > 0 {
            return Err(UeeError::NotImplemented(
                "implicit (static) TLS data requires ntdll TLS-slot integration (stage=prepare)"
                    .into(),
            ));
        }
        for cb in &t.callback_rvas {
            if !pe.sections.iter().any(|s| {
                s.characteristics & SCN_EXEC != 0
                    && *cb >= s.virtual_address
                    && *cb < s.virtual_address + s.virtual_size.max(s.raw_size)
            }) {
                return Err(UeeError::InvalidAbi(format!(
                    "TLS callback RVA 0x{cb:x} not executable"
                )));
            }
        }
    }
    let missing: Vec<String> = pe
        .imports()?
        .iter()
        .filter_map(|i| {
            caps.resolve(&i.dll, &i.kind)
                .err()
                .map(|e| e.detail().to_string())
        })
        .collect();
    if !missing.is_empty() {
        return Err(UeeError::MissingCapability(format!(
            "{} unresolved import(s): {}",
            missing.len(),
            missing.join("; ")
        )));
    }
    Ok(())
}

#[cfg(windows)]
struct Region {
    ptr: *mut c_void,
}

#[cfg(windows)]
impl Drop for Region {
    fn drop(&mut self) {
        unsafe { sys::VirtualFree(self.ptr, 0, sys::MEM_RELEASE) };
    }
}

/// Execute an image whose entry follows the UEE fixture ABI `u64 entry(void)`.
/// `life` must be in `Validated`; on return it is in `Shutdown` or `Failed`.
#[cfg(windows)]
pub fn execute(bytes: &[u8], caps: &CapabilityTable, life: &mut Lifecycle) -> Result<ExecReport> {
    match execute_inner(bytes, caps, life) {
        Ok(r) => Ok(r),
        Err(e) => Err(life.fail(e)),
    }
}

#[cfg(windows)]
fn execute_inner(bytes: &[u8], caps: &CapabilityTable, life: &mut Lifecycle) -> Result<ExecReport> {
    use sys::*;
    let pe = Pe::parse(bytes)?;
    preflight(&pe, caps)?;
    let imports = pe.imports()?;
    let tls = pe.tls()?;
    let size = pe.size_of_image as usize;

    let mut p = unsafe {
        VirtualAlloc(
            pe.image_base as *mut c_void,
            size,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_READWRITE,
        )
    };
    if p.is_null() {
        p = unsafe {
            VirtualAlloc(
                std::ptr::null_mut(),
                size,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            )
        };
    }
    if p.is_null() {
        return Err(UeeError::ResourceUnavailable(format!(
            "VirtualAlloc({size}) failed, GetLastError={}",
            unsafe { GetLastError() }
        )));
    }
    let region = Region { ptr: p };
    let base = p as u64;

    let mut m = MappedImage::map(&pe)?;
    let st = m.relocate(base)?;
    let bind = bind_imports(&mut m, &imports, caps);
    if let Some((imp, e)) = bind.failures.first() {
        return Err(UeeError::MissingCapability(format!(
            "{}: {:?}: {}",
            imp.dll,
            imp.kind,
            e.detail()
        )));
    }
    unsafe { std::ptr::copy_nonoverlapping(m.bytes.as_ptr(), p as *mut u8, size) };
    let protect = |off: usize, len: usize, prot: u32| -> Result<()> {
        let mut old = 0u32;
        if unsafe { VirtualProtect((base as usize + off) as *mut c_void, len, prot, &mut old) } == 0
        {
            return Err(UeeError::ResourceUnavailable(format!(
                "VirtualProtect(0x{off:x},{len}) failed, GetLastError={}",
                unsafe { GetLastError() }
            )));
        }
        Ok(())
    };
    let align = pe.section_alignment as usize;
    protect(
        0,
        (pe.size_of_headers as usize).div_ceil(align) * align,
        PAGE_READONLY,
    )?;
    for s in &pe.sections {
        let span = (s.virtual_size.max(s.raw_size) as usize).div_ceil(align) * align;
        let span = span.min(size - s.virtual_address as usize);
        protect(
            s.virtual_address as usize,
            span,
            protection(s.characteristics).unwrap(),
        )?;
    }
    unsafe { FlushInstructionCache(GetCurrentProcess(), p, size) };
    life.advance(
        Stage::Prepared,
        format!("mapped at 0x{base:x} (preferred 0x{:x}), {} relocs, {} imports bound, sections protected", pe.image_base, st.dir64 + st.highlow, bind.bound),
    )?;

    type TlsCb = unsafe extern "system" fn(*mut c_void, u32, *mut c_void);
    let cbs: Vec<TlsCb> = tls
        .as_ref()
        .map(|t| {
            t.callback_rvas
                .iter()
                .map(|r| unsafe {
                    std::mem::transmute::<usize, TlsCb>(base as usize + *r as usize)
                })
                .collect()
        })
        .unwrap_or_default();
    for cb in &cbs {
        unsafe { cb(p, 1, std::ptr::null_mut()) };
    }
    life.advance(
        Stage::Initialized,
        format!("{} TLS callback(s) DLL_PROCESS_ATTACH", cbs.len()),
    )?;

    type Entry = unsafe extern "win64" fn() -> u64;
    let entry: Entry =
        unsafe { std::mem::transmute::<usize, Entry>(base as usize + pe.entry_rva as usize) };
    life.advance(
        Stage::Executing,
        format!("call entry at RVA 0x{:x}", pe.entry_rva),
    )?;
    let result = unsafe { entry() };
    for cb in &cbs {
        unsafe { cb(p, 0, std::ptr::null_mut()) };
    }
    drop(region);
    life.advance(
        Stage::Shutdown,
        format!(
            "entry returned 0x{result:x}; {} TLS DLL_PROCESS_DETACH; image freed",
            cbs.len()
        ),
    )?;
    Ok(ExecReport {
        preferred_base: pe.image_base,
        actual_base: base,
        relocations_applied: st.dir64 + st.highlow,
        imports_bound: bind.bound,
        tls_attach_callbacks: cbs.len(),
        tls_detach_callbacks: cbs.len(),
        entry_result: result,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uee_pe::exec_fixture::{build, ExecVariant};

    fn validated() -> Lifecycle {
        let mut l = Lifecycle::new();
        l.advance(Stage::Selected, "t").unwrap();
        l.advance(Stage::Validated, "t").unwrap();
        l
    }

    #[test]
    fn preflight_rejects_wx() {
        let img = build(ExecVariant::WritableCode);
        let e = preflight(&Pe::parse(&img).unwrap(), &CapabilityTable::default()).unwrap_err();
        assert_eq!(e.code(), "INVALID_ABI");
    }

    #[test]
    fn preflight_reports_gdk_import_precisely() {
        let img = build(ExecVariant::UnsupportedImport);
        let e = preflight(&Pe::parse(&img).unwrap(), &CapabilityTable::default()).unwrap_err();
        assert_eq!(e.code(), "MISSING_CAPABILITY");
        assert!(
            e.detail()
                .contains("xgameruntime.dll!XGameRuntimeInitialize"),
            "{}",
            e.detail()
        );
    }

    #[test]
    fn capability_table_denies_unlisted_kernel32() {
        let c = CapabilityTable::default();
        let e = c
            .resolve(
                "kernel32.dll",
                &ImportKind::ByName {
                    hint: 0,
                    name: "WinExec".into(),
                },
            )
            .unwrap_err();
        assert_eq!(e.code(), "MISSING_CAPABILITY");
    }

    #[cfg(windows)]
    #[test]
    fn executes_fixture_entry_to_exit() {
        let img = build(ExecVariant::Ok);
        let mut l = validated();
        let r = execute(&img, &CapabilityTable::default(), &mut l).unwrap();
        let pid = std::process::id() as u64;
        assert_eq!(r.entry_result, pid + uee_pe::exec_fixture::DATA_VALUE + 1);
        assert_eq!(r.relocations_applied, 4);
        assert_eq!(r.imports_bound, 1);
        assert_eq!(r.tls_attach_callbacks, 1);
        assert_eq!(l.stage(), Stage::Shutdown);
        let stages: Vec<_> = l.trace().iter().map(|e| e.to.name()).collect();
        assert_eq!(
            stages,
            [
                "Selected",
                "Validated",
                "Prepared",
                "Initialized",
                "Executing",
                "Shutdown"
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn executes_repeatedly_without_leak_of_state() {
        // Each run allocates a fresh region; results must be identical (no stale TLS marker effects).
        let img = build(ExecVariant::Ok);
        let mut first = None;
        for _ in 0..200 {
            let mut l = validated();
            let r = execute(&img, &CapabilityTable::default(), &mut l)
                .unwrap()
                .entry_result;
            assert_eq!(*first.get_or_insert(r), r);
        }
    }

    #[cfg(windows)]
    #[test]
    fn unsupported_import_fails_before_allocation_with_trace() {
        let img = build(ExecVariant::UnsupportedImport);
        let mut l = validated();
        let e = execute(&img, &CapabilityTable::default(), &mut l).unwrap_err();
        assert_eq!(e.code(), "MISSING_CAPABILITY");
        assert_eq!(l.stage(), Stage::Failed);
        assert_eq!(
            l.trace().last().unwrap().error_code,
            Some("MISSING_CAPABILITY")
        );
    }
}
