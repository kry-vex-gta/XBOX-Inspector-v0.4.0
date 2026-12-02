//! Executable synthetic PE32+ fixtures (hand-assembled x64, written from the spec).
//!
//! Fixture entry contract (documented UEE test ABI, not the Windows EXE contract):
//!   `u64 entry(void)` — Win64 calling convention, returns a value the test checks.
//!
//! Behaviour of the `Ok` variant:
//!   TLS callback (reason in EDX) stores the reason into .data+0x10.
//!   entry() = kernel32!GetCurrentProcessId() + *(*(.data+0x08)) + *(.data+0x10)
//!           = pid + 0x1234 + 1   (after DLL_PROCESS_ATTACH callback)
//! The .data+0x08 slot is an absolute pointer, so the result is only right if
//! relocation, IAT binding, TLS callback dispatch and section protection all worked.

pub const IMAGE_BASE: u64 = 0x1_8000_0000;
pub const DATA_VALUE: u64 = 0x1234;
pub const IAT_SLOT_RVA: u32 = 0x2060;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecVariant {
    /// Correct fixture importing kernel32!GetCurrentProcessId.
    Ok,
    /// Imports a GDK-only symbol that UEE does not provide.
    UnsupportedImport,
    /// Entry dereferences address 0 (access violation) — crash-isolation test.
    Crash,
    /// .text marked writable+executable — W^X policy test.
    WritableCode,
    /// Entry never returns (`jmp $`) — timeout test.
    Hang,
}

struct W(Vec<u8>);
impl W {
    fn b(&mut self, o: usize, v: &[u8]) {
        self.0[o..o + v.len()].copy_from_slice(v);
    }
    fn u16(&mut self, o: usize, v: u16) {
        self.b(o, &v.to_le_bytes());
    }
    fn u32(&mut self, o: usize, v: u32) {
        self.b(o, &v.to_le_bytes());
    }
    fn u64(&mut self, o: usize, v: u64) {
        self.b(o, &v.to_le_bytes());
    }
    fn s(&mut self, o: usize, v: &str) {
        self.b(o, v.as_bytes());
        self.0[o + v.len()] = 0;
    }
}

const TEXT: usize = 0x400; // file offset of RVA 0x1000
const RDATA: usize = 0x600; // RVA 0x2000
const DATA: usize = 0x800; // RVA 0x3000
const RELOC: usize = 0xa00; // RVA 0x4000

fn rel32(next_rva: u32, target_rva: u32) -> [u8; 4] {
    (target_rva as i64 - next_rva as i64).to_le_bytes()[..4]
        .try_into()
        .unwrap()
}

pub fn build(v: ExecVariant) -> Vec<u8> {
    let mut w = W(vec![0u8; 0xc00]);
    w.u16(0, 0x5a4d);
    w.u32(0x3c, 0x80);
    w.u32(0x80, 0x0000_4550);
    w.u16(0x84, 0x8664);
    w.u16(0x86, 4);
    w.u16(0x94, 0xf0);
    w.u16(0x96, 0x2022);
    let o = 0x98;
    w.u16(o, 0x20b);
    w.u32(o + 16, 0x1000);
    w.u64(o + 24, IMAGE_BASE);
    w.u32(o + 32, 0x1000);
    w.u32(o + 36, 0x200);
    w.u16(o + 40, 6);
    w.u16(o + 48, 6);
    w.u32(o + 56, 0x5000);
    w.u32(o + 60, 0x400);
    w.u16(o + 68, 2);
    w.u16(o + 70, 0x0160);
    w.u32(o + 108, 16);
    let dir = |w: &mut W, i: usize, rva: u32, size: u32| {
        w.u32(o + 112 + i * 8, rva);
        w.u32(o + 116 + i * 8, size);
    };
    dir(&mut w, 1, 0x2000, 40);
    dir(&mut w, 5, 0x4000, 28);
    dir(&mut w, 9, 0x2100, 40);
    dir(&mut w, 12, IAT_SLOT_RVA, 16);
    let text_ch = if v == ExecVariant::WritableCode {
        0xe000_0020
    } else {
        0x6000_0020
    };
    let secs: [(&str, u32, u32, usize, u32); 4] = [
        (".text", 0x200, 0x1000, TEXT, text_ch),
        (".rdata", 0x200, 0x2000, RDATA, 0x4000_0040),
        (".data", 0x100, 0x3000, DATA, 0xc000_0040),
        (".reloc", 0x200, 0x4000, RELOC, 0x4200_0040),
    ];
    for (i, (name, vs, va, ptr, ch)) in secs.iter().enumerate() {
        let s = 0x188 + i * 40;
        w.b(s, name.as_bytes());
        w.u32(s + 8, *vs);
        w.u32(s + 12, *va);
        w.u32(s + 16, 0x200);
        w.u32(s + 20, *ptr as u32);
        w.u32(s + 36, *ch);
    }

    // ---- .text ----
    let mut code: Vec<u8> = Vec::new();
    match v {
        ExecVariant::Crash => code.extend_from_slice(&[0x48, 0x8b, 0x04, 0x25, 0, 0, 0, 0, 0xc3]), // mov rax,[0]; ret
        ExecVariant::Hang => code.extend_from_slice(&[0xeb, 0xfe]), // jmp $
        _ => {
            code.extend_from_slice(&[0x48, 0x83, 0xec, 0x28]); // 1000 sub rsp,28h
            code.extend_from_slice(&[0xff, 0x15]); // 1004 call [rip+IAT]
            code.extend_from_slice(&rel32(0x100a, IAT_SLOT_RVA));
            code.extend_from_slice(&[0x89, 0xc1]); // 100a mov ecx,eax
            code.extend_from_slice(&[0x48, 0x8b, 0x05]); // 100c mov rax,[rip+ptr]
            code.extend_from_slice(&rel32(0x1013, 0x3008));
            code.extend_from_slice(&[0x48, 0x8b, 0x00]); // 1013 mov rax,[rax]
            code.extend_from_slice(&[0x48, 0x01, 0xc8]); // 1016 add rax,rcx
            code.extend_from_slice(&[0x48, 0x03, 0x05]); // 1019 add rax,[rip+marker]
            code.extend_from_slice(&rel32(0x1020, 0x3010));
            code.extend_from_slice(&[0x48, 0x83, 0xc4, 0x28]); // 1020 add rsp,28h
            code.push(0xc3); // 1024 ret
        }
    }
    w.b(TEXT, &code);
    // TLS callback at RVA 0x1100: mov [rip+marker],edx ; ret
    let mut cb = vec![0x89, 0x15];
    cb.extend_from_slice(&rel32(0x1106, 0x3010));
    cb.push(0xc3);
    w.b(TEXT + 0x100, &cb);

    // ---- .rdata: imports ----
    let r = |rva: u32| RDATA + (rva as usize - 0x2000);
    w.u32(r(0x2000), 0x2040); // OriginalFirstThunk
    w.u32(r(0x2000) + 12, 0x20a0); // Name
    w.u32(r(0x2000) + 16, IAT_SLOT_RVA); // FirstThunk
    w.u64(r(0x2040), 0x2080);
    w.u64(r(IAT_SLOT_RVA), 0x2080);
    let (dll, sym) = match v {
        ExecVariant::UnsupportedImport => ("xgameruntime.dll", "XGameRuntimeInitialize"),
        _ => ("kernel32.dll", "GetCurrentProcessId"),
    };
    w.s(r(0x2082), sym);
    w.s(r(0x20a0), dll);
    // TLS directory: no implicit TLS data, index slot, one callback
    w.u64(r(0x2110), IMAGE_BASE + 0x3018);
    w.u64(r(0x2118), IMAGE_BASE + 0x2140);
    w.u64(r(0x2140), IMAGE_BASE + 0x1100);

    // ---- .data ----
    w.u64(DATA, DATA_VALUE);
    w.u64(DATA + 8, IMAGE_BASE + 0x3000);

    // ---- .reloc ----
    w.u32(RELOC, 0x2000);
    w.u32(RELOC + 4, 16);
    w.u16(RELOC + 8, 0xa000 | 0x110);
    w.u16(RELOC + 10, 0xa000 | 0x118);
    w.u16(RELOC + 12, 0xa000 | 0x140);
    w.u32(RELOC + 16, 0x3000);
    w.u32(RELOC + 20, 12);
    w.u16(RELOC + 24, 0xa000 | 0x008);
    w.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{map::MappedImage, ImportKind, Pe};

    #[test]
    fn exec_fixture_parses_and_relocates() {
        let img = build(ExecVariant::Ok);
        let pe = Pe::parse(&img).unwrap();
        let imps = pe.imports().unwrap();
        assert_eq!(imps.len(), 1);
        assert_eq!(
            imps[0].kind,
            ImportKind::ByName {
                hint: 0,
                name: "GetCurrentProcessId".into()
            }
        );
        let tls = pe.tls().unwrap().unwrap();
        assert_eq!(tls.callback_rvas, vec![0x1100]);
        let mut m = MappedImage::map(&pe).unwrap();
        let st = m.relocate(0x7ff7_0000_0000).unwrap();
        assert_eq!(st.dir64, 4);
        assert_eq!(m.read_u64(0x3008).unwrap(), 0x7ff7_0000_3000);
    }

    #[test]
    fn unsupported_variant_imports_gdk_symbol() {
        let img = build(ExecVariant::UnsupportedImport);
        let imps = Pe::parse(&img).unwrap().imports().unwrap();
        assert_eq!(imps[0].dll, "xgameruntime.dll");
    }
}
