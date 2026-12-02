//! Differential tests against the real Windows loader (independent oracle).
//! Inputs are OS system DLLs and this test binary itself — no third-party content.
#![cfg(windows)]

use std::ffi::{c_void, CString};
use uee_pe::map::MappedImage;
use uee_pe::{ImportKind, Pe};

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    fn LoadLibraryA(name: *const i8) -> *mut c_void;
    fn GetProcAddress(h: *mut c_void, name: *const i8) -> *mut c_void;
    fn GetSystemDirectoryW(buf: *mut u16, n: u32) -> u32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn system_dll(name: &str) -> (Vec<u8>, *mut c_void) {
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), 260) } as usize;
    let dir = String::from_utf16_lossy(&buf[..n]);
    let bytes = std::fs::read(format!("{dir}\\{name}")).expect("read system dll");
    let h = unsafe { GetModuleHandleW(wide(name).as_ptr()) };
    assert!(!h.is_null(), "{name} not loaded");
    (bytes, h)
}

fn check_exports(name: &str) -> usize {
    let (bytes, h) = system_dll(name);
    let pe = Pe::parse(&bytes).unwrap();
    let mut checked = 0;
    for e in pe.exports().unwrap() {
        let (Some(n), None) = (&e.name, &e.forwarder) else {
            continue;
        };
        if e.rva == 0 {
            continue;
        }
        let c = CString::new(n.as_str()).unwrap();
        let p = unsafe { GetProcAddress(h, c.as_ptr()) } as usize;
        assert_eq!(p, h as usize + e.rva as usize, "{name}!{n}");
        checked += 1;
    }
    checked
}

#[test]
fn ntdll_exports_match_getprocaddress() {
    let n = check_exports("ntdll.dll");
    eprintln!("ntdll.dll: {n} non-forwarded named exports matched");
    assert!(n > 1000);
}

#[test]
fn kernel32_exports_match_getprocaddress() {
    let n = check_exports("kernel32.dll");
    eprintln!("kernel32.dll: {n} non-forwarded named exports matched");
    assert!(n > 500);
}

/// Map kernel32.dll from disk, relocate to the base the OS actually chose, and
/// compare the executable section byte-for-byte with the live loaded image.
#[test]
fn kernel32_relocated_text_matches_live_image() {
    let (bytes, h) = system_dll("kernel32.dll");
    let pe = Pe::parse(&bytes).unwrap();
    let mut m = MappedImage::map(&pe).unwrap();
    let st = m.relocate(h as u64).unwrap();
    let text = pe
        .sections
        .iter()
        .find(|s| s.name == ".text")
        .expect(".text");
    let n = text.raw_size.min(text.virtual_size) as usize;
    let va = text.virtual_address as usize;
    let live = unsafe { std::slice::from_raw_parts((h as usize + va) as *const u8, n) };
    let ours = &m.bytes[va..va + n];
    let diff = ours.iter().zip(live).filter(|(a, b)| a != b).count();
    eprintln!(
        "kernel32 .text: {n} bytes, {} reloc blocks, {} DIR64, {diff} differing bytes",
        st.blocks, st.dir64
    );
    assert_eq!(diff, 0);
}

/// Our import parse of this very test executable must agree with the IAT the
/// Windows loader filled in at process start.
#[test]
fn own_exe_iat_matches_windows_loader() {
    let path = std::env::current_exe().unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let pe = Pe::parse(&bytes).unwrap();
    let base = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    let imps = pe.imports().unwrap();
    assert!(imps
        .iter()
        .any(|i| i.dll.eq_ignore_ascii_case("kernel32.dll")));
    let mut checked = 0;
    for imp in &imps {
        let dll = CString::new(imp.dll.as_str()).unwrap();
        let h = unsafe { LoadLibraryA(dll.as_ptr()) };
        assert!(!h.is_null(), "{}", imp.dll);
        let expected = match &imp.kind {
            ImportKind::ByName { name, .. } => {
                let c = CString::new(name.as_str()).unwrap();
                unsafe { GetProcAddress(h, c.as_ptr()) }
            }
            ImportKind::ByOrdinal(o) => unsafe { GetProcAddress(h, *o as usize as *const i8) },
        } as usize;
        let live =
            unsafe { std::ptr::read_unaligned((base + imp.iat_rva as usize) as *const usize) };
        assert_eq!(live, expected, "{} {:?}", imp.dll, imp.kind);
        checked += 1;
    }
    eprintln!("own exe: {checked} IAT slots matched across {} DLLs", {
        let mut d: Vec<_> = imps.iter().map(|i| i.dll.to_ascii_lowercase()).collect();
        d.sort();
        d.dedup();
        d.len()
    });
}
