//! Deterministic synthetic PE32+ fixture written from the PE/COFF specification.
//! Contains: 3 sections, imports by name + ordinal from two DLLs, exports with a
//! forwarder, a TLS directory with one callback, and DIR64 base relocations.
//! It is never executed; it exists to give the parser/mapper an exact oracle.

pub const IMAGE_BASE: u64 = 0x1_4000_0000;
pub const TEXT_MAGIC: [u8; 4] = [0x55, 0x45, 0x45, 0x01];

const TEXT_RAW: usize = 0x400;
const RDATA_RAW: usize = 0x600;
const RELOC_RAW: usize = 0xc00;
const FILE_SIZE: usize = 0xe00;

/// File offset of an RVA inside .rdata (RVA 0x2000..0x2600).
pub fn rdata_off(rva: u32) -> usize {
    RDATA_RAW + (rva as usize - 0x2000)
}
/// File offset of byte `k` inside .reloc.
pub fn reloc_off(k: usize) -> usize {
    RELOC_RAW + k
}

struct W(Vec<u8>);
impl W {
    fn u16(&mut self, o: usize, v: u16) {
        self.0[o..o + 2].copy_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, o: usize, v: u32) {
        self.0[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, o: usize, v: u64) {
        self.0[o..o + 8].copy_from_slice(&v.to_le_bytes());
    }
    fn s(&mut self, o: usize, v: &str) {
        self.0[o..o + v.len()].copy_from_slice(v.as_bytes());
        self.0[o + v.len()] = 0;
    }
    fn section(
        &mut self,
        idx: usize,
        name: &str,
        vsize: u32,
        va: u32,
        raw: u32,
        ptr: u32,
        ch: u32,
    ) {
        let o = 0x188 + idx * 40;
        self.0[o..o + name.len()].copy_from_slice(name.as_bytes());
        self.u32(o + 8, vsize);
        self.u32(o + 12, va);
        self.u32(o + 16, raw);
        self.u32(o + 20, ptr);
        self.u32(o + 36, ch);
    }
    fn dir(&mut self, idx: usize, rva: u32, size: u32) {
        let o = 0x98 + 112 + idx * 8;
        self.u32(o, rva);
        self.u32(o + 4, size);
    }
}

pub fn build() -> Vec<u8> {
    let mut w = W(vec![0u8; FILE_SIZE]);
    // DOS header
    w.u16(0, 0x5a4d);
    w.u32(0x3c, 0x80);
    // PE signature + COFF
    w.u32(0x80, 0x0000_4550);
    w.u16(0x84, 0x8664);
    w.u16(0x86, 3);
    w.u16(0x94, 0xf0);
    w.u16(0x96, 0x2022); // EXECUTABLE_IMAGE | LARGE_ADDRESS_AWARE | DLL
                         // Optional header (PE32+)
    let o = 0x98;
    w.u16(o, 0x20b);
    w.u32(o + 4, 0x200);
    w.u32(o + 8, 0x800);
    w.u32(o + 16, 0x1000);
    w.u32(o + 20, 0x1000);
    w.u64(o + 24, IMAGE_BASE);
    w.u32(o + 32, 0x1000);
    w.u32(o + 36, 0x200);
    w.u16(o + 40, 6);
    w.u16(o + 48, 6);
    w.u32(o + 56, 0x4000);
    w.u32(o + 60, 0x400);
    w.u16(o + 68, 2);
    w.u16(o + 70, 0x0160);
    w.u64(o + 72, 0x10_0000);
    w.u64(o + 80, 0x1000);
    w.u64(o + 88, 0x10_0000);
    w.u64(o + 96, 0x1000);
    w.u32(o + 108, 16);
    w.dir(0, 0x2400, 0x100);
    w.dir(1, 0x2000, 0x3c);
    w.dir(5, 0x3000, 32);
    w.dir(9, 0x2300, 40);
    // Sections
    w.section(
        0,
        ".text",
        0x200,
        0x1000,
        0x200,
        TEXT_RAW as u32,
        0x6000_0020,
    );
    w.section(
        1,
        ".rdata",
        0x600,
        0x2000,
        0x600,
        RDATA_RAW as u32,
        0x4000_0040,
    );
    w.section(
        2,
        ".reloc",
        0x200,
        0x3000,
        0x200,
        RELOC_RAW as u32,
        0x4200_0040,
    );
    // .text: magic, an absolute pointer to .rdata, and a ret at the TLS callback
    w.0[TEXT_RAW..TEXT_RAW + 4].copy_from_slice(&TEXT_MAGIC);
    w.u64(TEXT_RAW + 0x10, IMAGE_BASE + 0x2000);
    w.0[TEXT_RAW + 0x20] = 0xc3;
    // Import descriptors
    let r = rdata_off;
    w.u32(r(0x2000), 0x2100);
    w.u32(r(0x2000) + 12, 0x2200);
    w.u32(r(0x2000) + 16, 0x2180);
    w.u32(r(0x2014), 0x2120);
    w.u32(r(0x2014) + 12, 0x2210);
    w.u32(r(0x2014) + 16, 0x21a0);
    for base in [0x2100u32, 0x2180] {
        w.u64(r(base), 0x2240);
        w.u64(r(base + 8), 0x8000_0000_0000_0007);
    }
    for base in [0x2120u32, 0x21a0] {
        w.u64(r(base), 0x2260);
    }
    w.s(r(0x2200), "uee_test_a.dll");
    w.s(r(0x2210), "uee_test_b.dll");
    w.u16(r(0x2240), 3);
    w.s(r(0x2242), "uee_add");
    w.u16(r(0x2260), 0);
    w.s(r(0x2262), "uee_mul");
    // TLS directory + callbacks
    w.u64(r(0x2300), IMAGE_BASE + 0x2380);
    w.u64(r(0x2308), IMAGE_BASE + 0x2390);
    w.u64(r(0x2310), IMAGE_BASE + 0x2398);
    w.u64(r(0x2318), IMAGE_BASE + 0x23a0);
    w.u32(r(0x2320), 0x10);
    w.u64(r(0x23a0), IMAGE_BASE + 0x1020);
    // Export directory
    let e = r(0x2400);
    w.u32(e + 12, 0x2480);
    w.u32(e + 16, 1);
    w.u32(e + 20, 2);
    w.u32(e + 24, 2);
    w.u32(e + 28, 0x2440);
    w.u32(e + 32, 0x2450);
    w.u32(e + 36, 0x2458);
    w.u32(r(0x2440), 0x1000);
    w.u32(r(0x2444), 0x24d0);
    w.u32(r(0x2450), 0x24a0);
    w.u32(r(0x2454), 0x24b0);
    w.u16(r(0x2458), 0);
    w.u16(r(0x245a), 1);
    w.s(r(0x2480), "uee_synth.dll");
    w.s(r(0x24a0), "alpha");
    w.s(r(0x24b0), "beta");
    w.s(r(0x24d0), "uee_test_b.uee_mul");
    // Base relocations: block 1 (.text), block 2 (.rdata TLS fields + callback)
    let b = RELOC_RAW;
    w.u32(b, 0x1000);
    w.u32(b + 4, 12);
    w.u16(b + 8, 0xa000 | 0x010);
    w.u16(b + 10, 0);
    let b2 = b + 12;
    w.u32(b2, 0x2000);
    w.u32(b2 + 4, 20);
    for (k, off) in [0x300u16, 0x308, 0x310, 0x318, 0x3a0].iter().enumerate() {
        w.u16(b2 + 8 + k * 2, 0xa000 | off);
    }
    w.u16(b2 + 18, 0);
    w.0
}
