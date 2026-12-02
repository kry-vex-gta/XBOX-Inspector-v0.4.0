//! Section mapping, base relocation and import binding into an owned image buffer.
//!
//! The buffer is plain data (`Vec<u8>`), never executable memory. Ownership:
//! `MappedImage` exclusively owns its bytes; relocation and binding mutate in place.

use crate::{rd_u16, rd_u32, rd_u64, Import, ImportKind, Pe, DIR_BASERELOC, FILE_RELOCS_STRIPPED};
use std::collections::HashMap;
use uee_core::{Result, UeeError};

pub const REL_ABSOLUTE: u16 = 0;
pub const REL_HIGHLOW: u16 = 3;
pub const REL_DIR64: u16 = 10;

#[derive(Debug, Clone)]
pub struct MappedImage {
    pub preferred_base: u64,
    pub base: u64,
    pub bytes: Vec<u8>,
    reloc_rva: u32,
    reloc_size: u32,
    relocs_stripped: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RelocStats {
    pub blocks: u32,
    pub dir64: u32,
    pub highlow: u32,
    pub absolute: u32,
}

impl MappedImage {
    /// Copy headers and section raw data to their RVAs inside a SizeOfImage buffer.
    pub fn map(pe: &Pe<'_>) -> Result<Self> {
        let size = pe.size_of_image as usize;
        if size == 0 || size > 0x4000_0000 {
            return Err(UeeError::ResourceUnavailable(format!(
                "SizeOfImage {size} outside supported 1..1GiB"
            )));
        }
        let data = pe.data();
        let mut bytes = vec![0u8; size];
        let hdr = (pe.size_of_headers as usize).min(data.len()).min(size);
        bytes[..hdr].copy_from_slice(&data[..hdr]);
        for s in &pe.sections {
            let n = if s.virtual_size == 0 {
                s.raw_size
            } else {
                s.raw_size.min(s.virtual_size)
            } as usize;
            if n == 0 {
                continue;
            }
            let src = data
                .get(s.raw_ptr as usize..s.raw_ptr as usize + n)
                .ok_or_else(|| {
                    UeeError::InvalidPackage(format!("section {} raw range invalid", s.name))
                })?;
            let dst = bytes
                .get_mut(s.virtual_address as usize..s.virtual_address as usize + n)
                .ok_or_else(|| {
                    UeeError::InvalidPackage(format!("section {} exceeds image", s.name))
                })?;
            dst.copy_from_slice(src);
        }
        let d = pe.dirs[DIR_BASERELOC];
        Ok(MappedImage {
            preferred_base: pe.image_base,
            base: pe.image_base,
            bytes,
            reloc_rva: d.rva,
            reloc_size: d.size,
            relocs_stripped: pe.characteristics & FILE_RELOCS_STRIPPED != 0,
        })
    }

    /// Rebase the mapped image to `new_base`, applying every relocation block.
    /// The block table is fully validated before any byte is modified (all-or-nothing).
    pub fn relocate(&mut self, new_base: u64) -> Result<RelocStats> {
        if new_base & 0xffff != 0 {
            return Err(UeeError::InvalidAbi(format!(
                "base 0x{new_base:x} not 64K aligned"
            )));
        }
        let delta = new_base.wrapping_sub(self.base);
        if self.reloc_rva == 0 || self.reloc_size == 0 {
            if delta != 0 {
                let why = if self.relocs_stripped {
                    "relocations stripped"
                } else {
                    "no relocation directory"
                };
                return Err(UeeError::InvalidAbi(format!("cannot rebase: {why}")));
            }
            return Ok(RelocStats::default());
        }
        let start = self.reloc_rva as usize;
        let end = start
            .checked_add(self.reloc_size as usize)
            .filter(|&e| e <= self.bytes.len())
            .ok_or_else(|| UeeError::InvalidPackage("relocation directory outside image".into()))?;
        // Pass 1: validate and collect fixups.
        let mut fixups: Vec<(usize, u16)> = Vec::new();
        let mut stats = RelocStats::default();
        let mut off = start;
        while off + 8 <= end {
            let page = rd_u32(&self.bytes, off)?;
            let bsize = rd_u32(&self.bytes, off + 4)? as usize;
            if bsize == 0 && page == 0 {
                break;
            }
            if bsize < 8 || bsize % 2 != 0 || off + bsize > end {
                return Err(UeeError::InvalidPackage(format!(
                    "bad relocation block size {bsize} at 0x{off:x}"
                )));
            }
            stats.blocks += 1;
            for k in 0..(bsize - 8) / 2 {
                let e = rd_u16(&self.bytes, off + 8 + k * 2)?;
                let ty = e >> 12;
                let target = page as usize + (e & 0xfff) as usize;
                let width = match ty {
                    REL_ABSOLUTE => {
                        stats.absolute += 1;
                        continue;
                    }
                    REL_DIR64 => 8,
                    REL_HIGHLOW => 4,
                    other => {
                        return Err(UeeError::NotImplemented(format!(
                            "relocation type {other} at RVA 0x{target:x}"
                        )))
                    }
                };
                if target + width > self.bytes.len() {
                    return Err(UeeError::InvalidPackage(format!(
                        "relocation target 0x{target:x} outside image"
                    )));
                }
                if ty == REL_DIR64 {
                    stats.dir64 += 1
                } else {
                    stats.highlow += 1
                }
                fixups.push((target, ty));
            }
            off += bsize;
        }
        // Pass 2: apply.
        for (t, ty) in fixups {
            if ty == REL_DIR64 {
                let v = rd_u64(&self.bytes, t)?.wrapping_add(delta);
                self.bytes[t..t + 8].copy_from_slice(&v.to_le_bytes());
            } else {
                let v = rd_u32(&self.bytes, t)?.wrapping_add(delta as u32);
                self.bytes[t..t + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        self.base = new_base;
        Ok(stats)
    }

    pub fn read_u64(&self, rva: u32) -> Result<u64> {
        rd_u64(&self.bytes, rva as usize)
    }
}

/// Resolves an import to an absolute address. Implementations must NOT fabricate
/// addresses for symbols they do not provide: return `MissingCapability` instead.
pub trait ImportResolver {
    fn resolve(&self, dll: &str, kind: &ImportKind) -> Result<u64>;
}

#[derive(Debug, Default)]
pub struct BindReport {
    pub bound: usize,
    pub failures: Vec<(Import, UeeError)>,
}

impl BindReport {
    pub fn is_complete(&self) -> bool {
        self.failures.is_empty()
    }
}

/// Write resolved addresses into IAT slots. Unresolved slots keep their original
/// thunk value and are reported; there is no silent stub substitution.
pub fn bind_imports(
    img: &mut MappedImage,
    imports: &[Import],
    r: &dyn ImportResolver,
) -> BindReport {
    let mut rep = BindReport::default();
    for imp in imports {
        let slot = imp.iat_rva as usize;
        if slot + 8 > img.bytes.len() {
            rep.failures.push((
                imp.clone(),
                UeeError::InvalidPackage(format!("IAT slot 0x{slot:x} outside image")),
            ));
            continue;
        }
        match r.resolve(&imp.dll, &imp.kind) {
            Ok(addr) => {
                img.bytes[slot..slot + 8].copy_from_slice(&addr.to_le_bytes());
                rep.bound += 1;
            }
            Err(e) => rep.failures.push((imp.clone(), e)),
        }
    }
    rep
}

/// Table-driven resolver for tests and for explicitly registered UEE capabilities.
#[derive(Debug, Default)]
pub struct TableResolver {
    by_name: HashMap<(String, String), u64>,
    by_ord: HashMap<(String, u16), u64>,
}

impl TableResolver {
    fn key(dll: &str) -> String {
        dll.to_ascii_lowercase()
    }
    pub fn add_name(&mut self, dll: &str, name: &str, addr: u64) {
        self.by_name
            .insert((Self::key(dll), name.to_string()), addr);
    }
    pub fn add_ordinal(&mut self, dll: &str, ord: u16, addr: u64) {
        self.by_ord.insert((Self::key(dll), ord), addr);
    }
}

impl ImportResolver for TableResolver {
    fn resolve(&self, dll: &str, kind: &ImportKind) -> Result<u64> {
        let hit = match kind {
            ImportKind::ByName { name, .. } => self.by_name.get(&(Self::key(dll), name.clone())),
            ImportKind::ByOrdinal(o) => self.by_ord.get(&(Self::key(dll), *o)),
        };
        hit.copied().ok_or_else(|| {
            let what = match kind {
                ImportKind::ByName { name, .. } => name.clone(),
                ImportKind::ByOrdinal(o) => format!("#{o}"),
            };
            UeeError::MissingCapability(format!("{dll}!{what}"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth;

    fn mapped() -> MappedImage {
        let img = synth::build();
        MappedImage::map(&Pe::parse(&img).unwrap()).unwrap()
    }

    #[test]
    fn map_places_sections_at_rva() {
        let m = mapped();
        assert_eq!(m.bytes.len(), 0x4000);
        assert_eq!(&m.bytes[0x1000..0x1004], &synth::TEXT_MAGIC);
        assert_eq!(m.read_u64(0x1010).unwrap(), synth::IMAGE_BASE + 0x2000);
    }

    #[test]
    fn relocate_applies_dir64_delta() {
        let mut m = mapped();
        let nb = 0x0000_7ff6_1234_0000;
        let st = m.relocate(nb).unwrap();
        assert_eq!(
            st,
            RelocStats {
                blocks: 2,
                dir64: 6,
                highlow: 0,
                absolute: 2
            }
        );
        assert_eq!(m.read_u64(0x1010).unwrap(), nb + 0x2000);
        assert_eq!(m.read_u64(0x23a0).unwrap(), nb + 0x1020);
        assert_eq!(m.read_u64(0x2300).unwrap(), nb + 0x2380);
        // Parsing the relocated image's TLS from the mapped buffer must still agree.
        assert_eq!(m.read_u64(0x2318).unwrap(), nb + 0x23a0);
    }

    #[test]
    fn relocate_roundtrip_is_identity() {
        let orig = mapped();
        let mut m = orig.clone();
        m.relocate(0x1_0000_0000).unwrap();
        m.relocate(synth::IMAGE_BASE).unwrap();
        assert_eq!(m.bytes, orig.bytes);
    }

    #[test]
    fn relocate_rejects_unknown_type_without_partial_write() {
        let img = synth::build();
        let mut bytes = img.clone();
        // first entry of block 1: change type 10 -> 5 (MIPS_JMPADDR, unsupported on x64)
        let off = synth::reloc_off(8);
        let e = 0x5000u16 | 0x010;
        bytes[off..off + 2].copy_from_slice(&e.to_le_bytes());
        let mut m = MappedImage::map(&Pe::parse(&bytes).unwrap()).unwrap();
        let before = m.bytes.clone();
        let err = m.relocate(0x2_0000_0000).unwrap_err();
        assert_eq!(err.code(), "NOT_IMPLEMENTED");
        assert_eq!(m.bytes, before, "partial relocation leaked");
        assert_eq!(m.base, synth::IMAGE_BASE);
    }

    #[test]
    fn relocate_stripped_image_refuses_rebase() {
        let mut bytes = synth::build();
        // zero reloc data dir (index 5) and set RELOCS_STRIPPED
        let dd = 0x98 + 112 + 5 * 8;
        bytes[dd..dd + 8].fill(0);
        bytes[0x84 + 18] |= 1;
        let mut m = MappedImage::map(&Pe::parse(&bytes).unwrap()).unwrap();
        assert!(m.relocate(synth::IMAGE_BASE).is_ok());
        assert_eq!(m.relocate(0x2_0000_0000).unwrap_err().code(), "INVALID_ABI");
    }

    #[test]
    fn bind_reports_missing_and_never_fakes() {
        let img = synth::build();
        let pe = Pe::parse(&img).unwrap();
        let imps = pe.imports().unwrap();
        let mut m = MappedImage::map(&pe).unwrap();
        let mut r = TableResolver::default();
        r.add_name("UEE_TEST_A.DLL", "uee_add", 0x1111_0000);
        r.add_name("uee_test_b.dll", "uee_mul", 0x2222_0000);
        let original_ord_slot = m.read_u64(0x2188).unwrap();
        let rep = bind_imports(&mut m, &imps, &r);
        assert_eq!(rep.bound, 2);
        assert_eq!(rep.failures.len(), 1);
        assert_eq!(rep.failures[0].1.code(), "MISSING_CAPABILITY");
        assert!(rep.failures[0].1.detail().contains("#7"));
        assert_eq!(m.read_u64(0x2180).unwrap(), 0x1111_0000);
        assert_eq!(m.read_u64(0x21a0).unwrap(), 0x2222_0000);
        assert_eq!(m.read_u64(0x2188).unwrap(), original_ord_slot);
        assert!(!rep.is_complete());
    }
}
