//! Bounds-checked PE32+ (x64) parser.
//!
//! Every read is range-checked; malformed input yields `INVALID_PACKAGE`,
//! a wrong machine / optional-header magic yields `INVALID_ABI`.
//! Nothing here executes code from the image.

pub mod exec_fixture;
pub mod map;
pub mod synth;

use uee_core::{Result, UeeError};

pub const MACHINE_AMD64: u16 = 0x8664;
pub const MAGIC_PE32PLUS: u16 = 0x20b;
pub const FILE_RELOCS_STRIPPED: u16 = 0x0001;
pub const FILE_DLL: u16 = 0x2000;

pub const DIR_EXPORT: usize = 0;
pub const DIR_IMPORT: usize = 1;
pub const DIR_BASERELOC: usize = 5;
pub const DIR_TLS: usize = 9;

/// Hard limits that keep hostile inputs from causing unbounded work.
pub const MAX_SECTIONS: usize = 96;
pub const MAX_IMPORT_DLLS: usize = 4096;
pub const MAX_THUNKS_PER_DLL: usize = 65536;
pub const MAX_EXPORTS: usize = 1 << 20;
pub const MAX_TLS_CALLBACKS: usize = 1024;
pub const MAX_NAME: usize = 4096;

fn bad(msg: impl Into<String>) -> UeeError {
    UeeError::InvalidPackage(msg.into())
}

pub(crate) fn rd_u16(d: &[u8], off: usize) -> Result<u16> {
    d.get(off..off.checked_add(2).ok_or_else(|| bad("offset overflow"))?)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or_else(|| bad(format!("u16 read out of bounds at 0x{off:x}")))
}
pub(crate) fn rd_u32(d: &[u8], off: usize) -> Result<u32> {
    d.get(off..off.checked_add(4).ok_or_else(|| bad("offset overflow"))?)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .ok_or_else(|| bad(format!("u32 read out of bounds at 0x{off:x}")))
}
pub(crate) fn rd_u64(d: &[u8], off: usize) -> Result<u64> {
    d.get(off..off.checked_add(8).ok_or_else(|| bad("offset overflow"))?)
        .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
        .ok_or_else(|| bad(format!("u64 read out of bounds at 0x{off:x}")))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub virtual_size: u32,
    pub virtual_address: u32,
    pub raw_size: u32,
    pub raw_ptr: u32,
    pub characteristics: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DataDir {
    pub rva: u32,
    pub size: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportKind {
    ByName { hint: u16, name: String },
    ByOrdinal(u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    pub dll: String,
    pub kind: ImportKind,
    /// RVA of the IAT slot the loader must fill.
    pub iat_rva: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    pub ordinal: u32,
    pub name: Option<String>,
    pub rva: u32,
    pub forwarder: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tls {
    pub raw_start_rva: u32,
    pub raw_end_rva: u32,
    pub index_rva: u32,
    pub zero_fill: u32,
    pub callback_rvas: Vec<u32>,
}

/// Parsed view of a PE32+ file. Borrows the file bytes.
#[derive(Debug)]
pub struct Pe<'a> {
    data: &'a [u8],
    pub machine: u16,
    pub characteristics: u16,
    pub timestamp: u32,
    pub entry_rva: u32,
    pub image_base: u64,
    pub section_alignment: u32,
    pub file_alignment: u32,
    pub size_of_image: u32,
    pub size_of_headers: u32,
    pub subsystem: u16,
    pub dll_characteristics: u16,
    pub sections: Vec<Section>,
    pub dirs: [DataDir; 16],
}

impl<'a> Pe<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        if rd_u16(data, 0)? != 0x5a4d {
            return Err(bad("missing MZ signature"));
        }
        let pe_off = rd_u32(data, 0x3c)? as usize;
        if rd_u32(data, pe_off)? != 0x0000_4550 {
            return Err(bad("missing PE\\0\\0 signature"));
        }
        let coff = pe_off + 4;
        let machine = rd_u16(data, coff)?;
        if machine != MACHINE_AMD64 {
            return Err(UeeError::InvalidAbi(format!(
                "machine 0x{machine:04x} is not AMD64"
            )));
        }
        let nsec = rd_u16(data, coff + 2)? as usize;
        let timestamp = rd_u32(data, coff + 4)?;
        let opt_size = rd_u16(data, coff + 16)? as usize;
        let characteristics = rd_u16(data, coff + 18)?;
        if nsec == 0 || nsec > MAX_SECTIONS {
            return Err(bad(format!(
                "section count {nsec} outside 1..={MAX_SECTIONS}"
            )));
        }
        let opt = coff + 20;
        let magic = rd_u16(data, opt)?;
        if magic != MAGIC_PE32PLUS {
            return Err(UeeError::InvalidAbi(format!(
                "optional header magic 0x{magic:x} is not PE32+"
            )));
        }
        if opt_size < 112 {
            return Err(bad("optional header too small"));
        }
        let entry_rva = rd_u32(data, opt + 16)?;
        let image_base = rd_u64(data, opt + 24)?;
        let section_alignment = rd_u32(data, opt + 32)?;
        let file_alignment = rd_u32(data, opt + 36)?;
        let size_of_image = rd_u32(data, opt + 56)?;
        let size_of_headers = rd_u32(data, opt + 60)?;
        let subsystem = rd_u16(data, opt + 68)?;
        let dll_characteristics = rd_u16(data, opt + 70)?;
        let ndirs = rd_u32(data, opt + 108)? as usize;
        if image_base & 0xffff != 0 {
            return Err(UeeError::InvalidAbi(format!(
                "image base 0x{image_base:x} not 64K aligned"
            )));
        }
        if !section_alignment.is_power_of_two()
            || !file_alignment.is_power_of_two()
            || file_alignment > section_alignment
        {
            return Err(UeeError::InvalidAbi(
                "invalid section/file alignment".into(),
            ));
        }
        let mut dirs = [DataDir::default(); 16];
        let ndirs_eff = ndirs.min(16).min((opt_size - 112) / 8);
        for (i, d) in dirs.iter_mut().enumerate().take(ndirs_eff) {
            d.rva = rd_u32(data, opt + 112 + i * 8)?;
            d.size = rd_u32(data, opt + 116 + i * 8)?;
        }
        let sec_tab = opt + opt_size;
        let mut sections = Vec::with_capacity(nsec);
        for i in 0..nsec {
            let s = sec_tab + i * 40;
            let raw_name = data
                .get(s..s + 8)
                .ok_or_else(|| bad("section table truncated"))?;
            let end = raw_name.iter().position(|&b| b == 0).unwrap_or(8);
            let sec = Section {
                name: String::from_utf8_lossy(&raw_name[..end]).into_owned(),
                virtual_size: rd_u32(data, s + 8)?,
                virtual_address: rd_u32(data, s + 12)?,
                raw_size: rd_u32(data, s + 16)?,
                raw_ptr: rd_u32(data, s + 20)?,
                characteristics: rd_u32(data, s + 36)?,
            };
            if sec.raw_size > 0 && (sec.raw_ptr as u64 + sec.raw_size as u64) > data.len() as u64 {
                return Err(bad(format!(
                    "section {} raw data beyond end of file",
                    sec.name
                )));
            }
            let vspan = sec.virtual_size.max(sec.raw_size) as u64;
            if sec.virtual_address as u64 + vspan > size_of_image as u64 {
                return Err(bad(format!("section {} beyond SizeOfImage", sec.name)));
            }
            if let Some(prev) = sections.last() {
                let p: &Section = prev;
                let pend = p.virtual_address as u64 + p.virtual_size.max(p.raw_size) as u64;
                if (sec.virtual_address as u64) < pend {
                    return Err(bad(format!("section {} overlaps {}", sec.name, p.name)));
                }
            }
            if (sec.virtual_address as u64) < size_of_headers as u64 {
                return Err(bad(format!("section {} overlaps headers", sec.name)));
            }
            sections.push(sec);
        }
        if (sec_tab + nsec * 40) as u64 > size_of_headers as u64 {
            return Err(bad("section table extends past SizeOfHeaders"));
        }
        Ok(Pe {
            data,
            machine,
            characteristics,
            timestamp,
            entry_rva,
            image_base,
            section_alignment,
            file_alignment,
            size_of_image,
            size_of_headers,
            subsystem,
            dll_characteristics,
            sections,
            dirs,
        })
    }

    pub fn data(&self) -> &'a [u8] {
        self.data
    }

    /// Translate an RVA to a file offset, requiring `len` bytes to be backed by file data.
    pub fn rva_to_offset(&self, rva: u32, len: usize) -> Result<usize> {
        let end = rva as u64 + len as u64;
        if end <= self.size_of_headers.min(self.data.len() as u32) as u64 {
            return Ok(rva as usize);
        }
        for s in &self.sections {
            let va = s.virtual_address as u64;
            // The loader only backs min(raw, virtual) bytes with file data.
            let backed = if s.virtual_size == 0 {
                s.raw_size
            } else {
                s.raw_size.min(s.virtual_size)
            };
            if (rva as u64) >= va && end <= va + backed as u64 {
                return Ok((s.raw_ptr as u64 + (rva as u64 - va)) as usize);
            }
        }
        Err(bad(format!("RVA 0x{rva:x}+{len} not backed by file data")))
    }

    fn cstr_at_rva(&self, rva: u32) -> Result<String> {
        let off = self.rva_to_offset(rva, 1)?;
        let tail = &self.data[off..];
        let n = tail
            .iter()
            .take(MAX_NAME)
            .position(|&b| b == 0)
            .ok_or_else(|| bad(format!("unterminated string at RVA 0x{rva:x}")))?;
        // Names must lie within one section/header region.
        self.rva_to_offset(rva, n + 1)?;
        std::str::from_utf8(&tail[..n])
            .map(str::to_owned)
            .map_err(|_| bad(format!("non-UTF8 name at RVA 0x{rva:x}")))
    }

    fn va_to_rva(&self, va: u64, what: &str) -> Result<u32> {
        let rva = va
            .checked_sub(self.image_base)
            .ok_or_else(|| UeeError::InvalidAbi(format!("{what} VA 0x{va:x} below image base")))?;
        if rva >= self.size_of_image as u64 {
            return Err(UeeError::InvalidAbi(format!(
                "{what} VA 0x{va:x} outside image"
            )));
        }
        Ok(rva as u32)
    }

    pub fn imports(&self) -> Result<Vec<Import>> {
        let dir = self.dirs[DIR_IMPORT];
        let mut out = Vec::new();
        if dir.rva == 0 {
            return Ok(out);
        }
        for i in 0..=MAX_IMPORT_DLLS {
            if i == MAX_IMPORT_DLLS {
                return Err(bad("import descriptor table not terminated"));
            }
            let off = self.rva_to_offset(dir.rva + (i as u32) * 20, 20)?;
            let oft = rd_u32(self.data, off)?;
            let name_rva = rd_u32(self.data, off + 12)?;
            let ft = rd_u32(self.data, off + 16)?;
            if oft == 0 && name_rva == 0 && ft == 0 {
                break;
            }
            let dll = self.cstr_at_rva(name_rva)?;
            let lookup = if oft != 0 { oft } else { ft };
            for j in 0..=MAX_THUNKS_PER_DLL {
                if j == MAX_THUNKS_PER_DLL {
                    return Err(bad(format!("thunk table of {dll} not terminated")));
                }
                let toff = self.rva_to_offset(lookup + (j as u32) * 8, 8)?;
                let t = rd_u64(self.data, toff)?;
                if t == 0 {
                    break;
                }
                let iat_rva = ft + (j as u32) * 8;
                let kind = if t & (1 << 63) != 0 {
                    if t & 0x7fff_ffff_ffff_0000 != 0 {
                        return Err(UeeError::InvalidAbi(format!(
                            "ordinal thunk 0x{t:x} has reserved bits set"
                        )));
                    }
                    ImportKind::ByOrdinal(t as u16)
                } else {
                    if t > 0x7fff_ffff {
                        return Err(UeeError::InvalidAbi(format!(
                            "name thunk 0x{t:x} has reserved bits set"
                        )));
                    }
                    let hn = t as u32;
                    let hoff = self.rva_to_offset(hn, 2)?;
                    ImportKind::ByName {
                        hint: rd_u16(self.data, hoff)?,
                        name: self.cstr_at_rva(hn + 2)?,
                    }
                };
                out.push(Import {
                    dll: dll.clone(),
                    kind,
                    iat_rva,
                });
            }
        }
        Ok(out)
    }

    pub fn exports(&self) -> Result<Vec<Export>> {
        let dir = self.dirs[DIR_EXPORT];
        if dir.rva == 0 {
            return Ok(Vec::new());
        }
        let off = self.rva_to_offset(dir.rva, 40)?;
        let base = rd_u32(self.data, off + 16)?;
        let nfunc = rd_u32(self.data, off + 20)? as usize;
        let nnames = rd_u32(self.data, off + 24)? as usize;
        let aof = rd_u32(self.data, off + 28)?;
        let aon = rd_u32(self.data, off + 32)?;
        let aono = rd_u32(self.data, off + 36)?;
        if nfunc > MAX_EXPORTS || nnames > nfunc {
            return Err(bad(format!(
                "export counts invalid: functions={nfunc} names={nnames}"
            )));
        }
        let foff = self.rva_to_offset(aof, nfunc * 4)?;
        let mut out: Vec<Export> = Vec::with_capacity(nfunc);
        for i in 0..nfunc {
            let rva = rd_u32(self.data, foff + i * 4)?;
            let in_dir = rva >= dir.rva && (rva as u64) < dir.rva as u64 + dir.size as u64;
            let forwarder = if rva != 0 && in_dir {
                Some(self.cstr_at_rva(rva)?)
            } else {
                None
            };
            out.push(Export {
                ordinal: base + i as u32,
                name: None,
                rva,
                forwarder,
            });
        }
        if nnames > 0 {
            let noff = self.rva_to_offset(aon, nnames * 4)?;
            let ooff = self.rva_to_offset(aono, nnames * 2)?;
            for i in 0..nnames {
                let idx = rd_u16(self.data, ooff + i * 2)? as usize;
                let name = self.cstr_at_rva(rd_u32(self.data, noff + i * 4)?)?;
                let e = out
                    .get_mut(idx)
                    .ok_or_else(|| bad(format!("export name ordinal index {idx} out of range")))?;
                e.name = Some(name);
            }
        }
        Ok(out)
    }

    pub fn tls(&self) -> Result<Option<Tls>> {
        let dir = self.dirs[DIR_TLS];
        if dir.rva == 0 {
            return Ok(None);
        }
        let off = self.rva_to_offset(dir.rva, 40)?;
        let start = rd_u64(self.data, off)?;
        let end = rd_u64(self.data, off + 8)?;
        let index = rd_u64(self.data, off + 16)?;
        let cbs = rd_u64(self.data, off + 24)?;
        let zero_fill = rd_u32(self.data, off + 32)?;
        let raw_start_rva = if start == 0 {
            0
        } else {
            self.va_to_rva(start, "TLS start")?
        };
        let raw_end_rva = if end == 0 {
            0
        } else {
            self.va_to_rva(end, "TLS end")?
        };
        if raw_end_rva < raw_start_rva {
            return Err(UeeError::InvalidAbi("TLS end before start".into()));
        }
        let index_rva = if index == 0 {
            0
        } else {
            self.va_to_rva(index, "TLS index")?
        };
        let mut callback_rvas = Vec::new();
        if cbs != 0 {
            let cb_rva = self.va_to_rva(cbs, "TLS callback array")?;
            for i in 0..=MAX_TLS_CALLBACKS {
                if i == MAX_TLS_CALLBACKS {
                    return Err(bad("TLS callback array not terminated"));
                }
                let o = self.rva_to_offset(cb_rva + (i as u32) * 8, 8)?;
                let va = rd_u64(self.data, o)?;
                if va == 0 {
                    break;
                }
                callback_rvas.push(self.va_to_rva(va, "TLS callback")?);
            }
        }
        Ok(Some(Tls {
            raw_start_rva,
            raw_end_rva,
            index_rva,
            zero_fill,
            callback_rvas,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth;

    #[test]
    fn parses_synthetic_headers() {
        let img = synth::build();
        let pe = Pe::parse(&img).unwrap();
        assert_eq!(pe.machine, MACHINE_AMD64);
        assert_eq!(pe.image_base, synth::IMAGE_BASE);
        assert_eq!(pe.sections.len(), 3);
        assert_eq!(pe.sections[0].name, ".text");
        assert_eq!(pe.size_of_image, 0x4000);
    }

    #[test]
    fn parses_imports_by_name_and_ordinal() {
        let img = synth::build();
        let imps = Pe::parse(&img).unwrap().imports().unwrap();
        assert_eq!(imps.len(), 3);
        assert_eq!(
            imps[0],
            Import {
                dll: "uee_test_a.dll".into(),
                kind: ImportKind::ByName {
                    hint: 3,
                    name: "uee_add".into()
                },
                iat_rva: 0x2180
            }
        );
        assert_eq!(
            imps[1],
            Import {
                dll: "uee_test_a.dll".into(),
                kind: ImportKind::ByOrdinal(7),
                iat_rva: 0x2188
            }
        );
        assert_eq!(imps[2].dll, "uee_test_b.dll");
        assert_eq!(imps[2].iat_rva, 0x21a0);
    }

    #[test]
    fn parses_exports_with_forwarder() {
        let img = synth::build();
        let ex = Pe::parse(&img).unwrap().exports().unwrap();
        assert_eq!(ex.len(), 2);
        assert_eq!(ex[0].name.as_deref(), Some("alpha"));
        assert_eq!(ex[0].rva, 0x1000);
        assert_eq!(ex[0].ordinal, 1);
        assert_eq!(ex[1].forwarder.as_deref(), Some("uee_test_b.uee_mul"));
    }

    #[test]
    fn parses_tls() {
        let img = synth::build();
        let t = Pe::parse(&img).unwrap().tls().unwrap().unwrap();
        assert_eq!(t.raw_start_rva, 0x2380);
        assert_eq!(t.raw_end_rva, 0x2390);
        assert_eq!(t.index_rva, 0x2398);
        assert_eq!(t.callback_rvas, vec![0x1020]);
        assert_eq!(t.zero_fill, 0x10);
    }

    // ---- negative tests: each corruption must map to a specific error class ----

    fn code_of(img: &[u8]) -> &'static str {
        match Pe::parse(img) {
            Err(e) => e.code(),
            Ok(pe) => match pe.imports().and(pe.exports()).and(pe.tls()) {
                Err(e) => e.code(),
                Ok(_) => "OK",
            },
        }
    }

    #[test]
    fn rejects_truncation_at_every_length() {
        let img = synth::build();
        // Every proper prefix must fail cleanly (no panic), never return OK.
        for len in 0..img.len() {
            let c = code_of(&img[..len]);
            assert_ne!(c, "OK", "prefix {len} accepted");
        }
    }

    #[test]
    fn rejects_wrong_machine_as_abi() {
        let mut img = synth::build();
        img[0x84] = 0x4c; // i386 0x014c
        img[0x85] = 0x01;
        assert_eq!(code_of(&img), "INVALID_ABI");
    }

    #[test]
    fn rejects_pe32_magic_as_abi() {
        let mut img = synth::build();
        img[0x98] = 0x0b;
        img[0x99] = 0x01;
        assert_eq!(code_of(&img), "INVALID_ABI");
    }

    #[test]
    fn rejects_import_name_out_of_bounds() {
        let mut img = synth::build();
        let off = synth::rdata_off(0x2000) + 12; // desc0.Name
        img[off..off + 4].copy_from_slice(&0x0009_0000u32.to_le_bytes());
        assert_eq!(code_of(&img), "INVALID_PACKAGE");
    }

    #[test]
    fn rejects_reserved_bits_in_ordinal_thunk() {
        let mut img = synth::build();
        let off = synth::rdata_off(0x2108);
        img[off..off + 8].copy_from_slice(&(0x8000_0000_0001_0007u64).to_le_bytes());
        assert_eq!(code_of(&img), "INVALID_ABI");
    }

    #[test]
    fn rejects_section_overlap() {
        let mut img = synth::build();
        // .rdata VA (section 1) := 0x1100, overlapping .text
        let off = 0x188 + 40 + 12;
        img[off..off + 4].copy_from_slice(&0x1100u32.to_le_bytes());
        assert_eq!(code_of(&img), "INVALID_PACKAGE");
    }

    #[test]
    fn rejects_tls_callback_outside_image() {
        let mut img = synth::build();
        let off = synth::rdata_off(0x23a0);
        img[off..off + 8].copy_from_slice(&(synth::IMAGE_BASE + 0x10_0000).to_le_bytes());
        assert_eq!(code_of(&img), "INVALID_ABI");
    }

    #[test]
    fn rejects_huge_export_count() {
        let mut img = synth::build();
        let off = synth::rdata_off(0x2400) + 20;
        img[off..off + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(code_of(&img), "INVALID_PACKAGE");
    }

    #[test]
    fn deterministic_byte_flip_fuzz_never_panics() {
        // Simple deterministic LCG fuzz over the whole image (property: no panic).
        let base = synth::build();
        let mut s: u64 = 0x9e37_79b9_7f4a_7c15;
        for _ in 0..20_000 {
            let mut img = base.clone();
            for _ in 0..4 {
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let pos = (s >> 33) as usize % img.len();
                img[pos] = (s >> 13) as u8;
            }
            let _ = code_of(&img);
            if let Ok(pe) = Pe::parse(&img) {
                if let Ok(mut m) = map::MappedImage::map(&pe) {
                    let _ = m.relocate(0x7ff0_0000_0000);
                }
            }
        }
    }
}
