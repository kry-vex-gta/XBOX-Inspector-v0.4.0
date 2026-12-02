//! Carving of shader containers out of `shaders.rpf` without its (encrypted)
//! table of contents.
//!
//! A Rust port of mandy's `tools/shader_carve.py` (GPL-3.0-or-later). Each
//! shader is stored as
//!
//! ```text
//! <name> 00 <u8 kind> <u32 stored> <u32 id> <u32 stored> <u32 size> <raw deflate, `stored` bytes>
//! ```
//!
//! and inflates to a DXBC container (`size` bytes) holding DXIL plus the
//! Xbox native (GFX10) program.
//!
//! The scan is split in two so that it can run in parallel:
//! - [`scan`] is sequential and cheap: it inflates only the first bytes of
//!   each candidate to confirm the `DXBC` magic, then skips past the stored
//!   bytes, so deflate output never becomes a name;
//! - [`Candidate::inflate`] does the full inflate and checks the container.
//!   Workers call it.

use miniz_oxide::inflate::core::{decompress, inflate_flags, DecompressorOxide};
use miniz_oxide::inflate::TINFLStatus;

/// A located entry whose container still has to be inflated.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub name: String,
    /// Offset of the name in the archive.
    pub offset: usize,
    pub kind: u8,
    /// Start of the deflate stream (of the raw container when `stored` is 0).
    pub start: usize,
    /// Deflated length; 0 for a container embedded uncompressed in a binary.
    pub stored: usize,
    pub size: usize,
    /// Which input holds it: 0 the archive, 1.. the extra binaries.
    pub source: usize,
}

/// A carved container with its parsed header facts.
#[derive(Debug, Clone)]
pub struct Carved {
    pub stage: Option<&'static str>,
    pub shader_model: Option<String>,
    pub parts: Vec<(String, u32)>,
    pub container: Vec<u8>,
}

fn printable(b: u8) -> bool {
    (0x21..=0x7e).contains(&b)
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// The first `N` inflated bytes of a raw deflate stream (fewer if it ends
/// sooner), or `None` if the stream is broken before that.
fn inflate_head<const N: usize>(input: &[u8]) -> Option<([u8; N], usize)> {
    let mut state = DecompressorOxide::new();
    let mut out = [0u8; N];
    let (status, _, written) = decompress(
        &mut state,
        input,
        &mut out,
        0,
        inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF
            | inflate_flags::TINFL_FLAG_HAS_MORE_INPUT,
    );
    match status {
        TINFLStatus::Done | TINFLStatus::HasMoreOutput | TINFLStatus::NeedsMoreInput => {
            Some((out, written))
        }
        _ => None,
    }
}

/// Finds every shader entry in `archive`.
///
/// Returns the candidates in archive order and the number of rejected
/// headers (a header-shaped byte run whose stream does not start with a
/// DXBC container).
pub fn scan(archive: &[u8]) -> (Vec<Candidate>, usize) {
    let mut out = Vec::new();
    let mut rejected = 0usize;
    let mut pos = 0usize;
    let mut z = 0usize;
    let len = archive.len();
    while z + 22 <= len {
        // The NUL that ends a name, followed by kind and the twice-stored size.
        let Some(rel) = archive[z..len - 21].iter().position(|&b| b == 0) else {
            break;
        };
        z += rel;
        let here = z;
        z += 1;
        if here < pos + 3 {
            continue;
        }
        let stored_a = u32_at(archive, here + 2);
        let stored_b = u32_at(archive, here + 10);
        if stored_a.is_none() || stored_a != stored_b {
            continue;
        }
        // The name: the printable run before the NUL, 3..=200 bytes, never
        // reaching back before `pos`.
        let floor = pos.max(here.saturating_sub(200));
        let mut s = here;
        while s > floor && printable(archive[s - 1]) {
            s -= 1;
        }
        if here - s < 3 {
            continue;
        }
        let stored = stored_a.unwrap_or(0) as usize;
        let size = u32_at(archive, here + 14).unwrap_or(0) as usize;
        if !(16 < stored && stored < 64 << 20 && 32 < size && size < 256 << 20) {
            continue;
        }
        let start = here + 18;
        let Some(stream) = archive.get(start..start + stored) else {
            continue;
        };
        match inflate_head::<64>(stream) {
            Some((head, n)) if n >= 4 && &head[..4] == b"DXBC" => {}
            _ => {
                rejected += 1;
                continue;
            }
        }
        // The archive stores names with a length byte in front; when that byte is
        // printable it joined the run (`$GS_…` is 36 bytes long), so drop it.
        let raw = &archive[s..here];
        let raw = if raw.len() > 1 && usize::from(raw[0]) == raw.len() - 1 {
            &raw[1..]
        } else {
            raw
        };
        out.push(Candidate {
            name: String::from_utf8_lossy(raw).into_owned(),
            offset: s,
            kind: archive[here + 1],
            start,
            stored,
            size,
            source: 0,
        });
        pos = start + stored;
        z = pos;
    }
    (out, rejected)
}

/// Finds DXBC containers stored uncompressed inside a binary (the title's
/// executable and DLLs carry their own compute shaders: BVH builder, upscaler,
/// engine utilities). A container counts only if its declared size fits and its
/// part table parses.
pub fn scan_embedded(binary: &[u8], source: usize, label: &str) -> Vec<Candidate> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while let Some(rel) = binary
        .get(i..)
        .and_then(|b| b.windows(4).position(|w| w == b"DXBC"))
    {
        let at = i + rel;
        let size = u32_at(binary, at + 24).unwrap_or(0) as usize;
        // Container version 1 at +20, then the total size: a stray "DXBC" in
        // strings or code has neither.
        if u32_at(binary, at + 20) == Some(1)
            && (32..16 << 20).contains(&size)
            && at + size <= binary.len()
            && parts(&binary[at..at + size]).is_ok()
        {
            out.push(Candidate {
                name: format!("{label}@{at:#x}"),
                offset: at,
                kind: 0,
                start: at,
                stored: 0,
                size,
                source,
            });
            i = at + size;
        } else {
            i = at + 4;
        }
    }
    out
}

/// Stage names of the DXIL program kind, as `shader_carve.py` prints them.
pub fn stage_name(kind: u16) -> Option<&'static str> {
    Some(match kind {
        0 => "ps",
        1 => "vs",
        2 => "gs",
        3 => "hs",
        4 => "ds",
        5 => "cs",
        6 => "lib",
        13 => "ms",
        14 => "as",
        _ => return None,
    })
}

/// The parts of a DXBC container: fourcc, payload offset, payload size.
pub fn parts(dxbc: &[u8]) -> Result<Vec<(String, usize, u32)>, &'static str> {
    if dxbc.len() < 32 || &dxbc[..4] != b"DXBC" {
        return Err("truncated DXBC header");
    }
    let count = u32_at(dxbc, 28).ok_or("truncated DXBC header")? as usize;
    let table_end = 32usize
        .checked_add(count.checked_mul(4).ok_or("part count overflow")?)
        .ok_or("part count overflow")?;
    if table_end > dxbc.len() {
        return Err("truncated DXBC part table");
    }
    let mut out = Vec::with_capacity(count);
    for entry in (32..table_end).step_by(4) {
        let off = u32_at(dxbc, entry).ok_or("truncated part table")? as usize;
        if off < table_end || off + 8 > dxbc.len() {
            return Err("DXBC part header outside the part data");
        }
        let fourcc = String::from_utf8_lossy(&dxbc[off..off + 4]).into_owned();
        let size = u32_at(dxbc, off + 4).ok_or("truncated part")?;
        if off + 8 + size as usize > dxbc.len() {
            return Err("truncated DXBC part payload");
        }
        out.push((fourcc, off + 8, size));
    }
    Ok(out)
}

impl Candidate {
    /// Inflates and checks the container.
    pub fn inflate(&self, archive: &[u8]) -> Result<Carved, &'static str> {
        if self.stored == 0 {
            let data = archive
                .get(self.start..self.start + self.size)
                .ok_or("embedded container outside the binary")?
                .to_vec();
            return Self::checked(data);
        }
        let stream = archive
            .get(self.start..self.start + self.stored)
            .ok_or("stored bytes outside the archive")?;
        let data = miniz_oxide::inflate::decompress_to_vec_with_limit(stream, self.size + 1)
            .map_err(|_| "deflate stream broken or larger than the declared size")?;
        if data.len() != self.size {
            return Err("inflated size differs from the declared size");
        }
        Self::checked(data)
    }

    fn checked(data: Vec<u8>) -> Result<Carved, &'static str> {
        let p = parts(&data)?;
        let (mut stage, mut sm) = (None, None);
        if let Some((_, off, size)) = p.iter().find(|(f, _, _)| f == "DXIL") {
            if *size < 4 {
                return Err("truncated DXIL version and stage");
            }
            let ver = u16::from_le_bytes([data[*off], data[off + 1]]);
            let kind = u16::from_le_bytes([data[off + 2], data[off + 3]]);
            stage = stage_name(kind);
            sm = Some(format!("{}.{}", ver >> 4, ver & 0xF));
        }
        Ok(Carved {
            stage,
            shader_model: sm,
            parts: p.into_iter().map(|(f, _, s)| (f, s)).collect(),
            container: data,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deflate_raw(data: &[u8]) -> Vec<u8> {
        miniz_oxide::deflate::compress_to_vec(data, 6)
    }

    fn container() -> Vec<u8> {
        // DXBC header + one DXIL part: version 6.6 pixel shader.
        let mut c = Vec::new();
        c.extend_from_slice(b"DXBC");
        c.extend_from_slice(&[0; 16]);
        c.extend_from_slice(&1u32.to_le_bytes());
        c.extend_from_slice(&0u32.to_le_bytes());
        c.extend_from_slice(&1u32.to_le_bytes());
        c.extend_from_slice(&36u32.to_le_bytes());
        c.extend_from_slice(b"DXIL");
        c.extend_from_slice(&8u32.to_le_bytes());
        c.extend_from_slice(&0x66u16.to_le_bytes());
        c.extend_from_slice(&0u16.to_le_bytes());
        c.extend_from_slice(&[0; 4]);
        let total = c.len() as u32;
        c[24..28].copy_from_slice(&total.to_le_bytes());
        c
    }

    fn entry(name: &str, body: &[u8]) -> Vec<u8> {
        let z = deflate_raw(body);
        let mut e = Vec::new();
        e.extend_from_slice(name.as_bytes());
        e.push(0);
        e.push(7);
        e.extend_from_slice(&(z.len() as u32).to_le_bytes());
        e.extend_from_slice(&0x1234u32.to_le_bytes());
        e.extend_from_slice(&(z.len() as u32).to_le_bytes());
        e.extend_from_slice(&(body.len() as u32).to_le_bytes());
        e.extend_from_slice(&z);
        e
    }

    #[test]
    fn carves_entries_and_skips_noise() {
        let body = container();
        let mut archive = vec![0xAAu8; 40];
        archive.extend(entry("ps_main.fxc", &body));
        archive.extend_from_slice(&[1, 2, 3, 0, 0, 0]);
        archive.extend(entry("vs_other", &body));
        // A header-shaped run whose stream is not DXBC.
        let junk: Vec<u8> = (0..256u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        archive.extend(entry("junk", &junk));
        let (found, rejected) = scan(&archive);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(rejected, 1);
        assert_eq!(found[0].name, "ps_main.fxc");
        let c = found[0].inflate(&archive).unwrap();
        assert_eq!(c.stage, Some("ps"));
        assert_eq!(c.shader_model.as_deref(), Some("6.6"));
        assert_eq!(c.container, body);
    }

    #[test]
    fn finds_embedded_containers() {
        let body = container();
        let mut bin = b"MZ....DXBC-not-a-header....".to_vec();
        let at = bin.len();
        bin.extend_from_slice(&body);
        bin.extend_from_slice(&[0u8; 16]);
        let found = scan_embedded(&bin, 2, "x.dll");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].offset, at);
        assert_eq!(found[0].source, 2);
        assert_eq!(found[0].inflate(&bin).unwrap().container, body);
    }

    #[test]
    fn rejects_truncated_parts() {
        let mut c = container();
        c.truncate(40);
        assert!(parts(&c).is_err());
    }
}
