//! Lookup of the title's shaders in the precompiled shader cache.
//!
//! `Inspector.exe` fills `%LOCALAPPDATA%\XBOX-Inspector\work\shader-cache\<fingerprint>`
//! with the combined recompiler (`xbs-shader`) before it starts the title, and passes the
//! folder as `XBS_SHADER_CACHE`. Each translation is stored as `<sha256 of the console
//! container>.dxil` (validated and signed by dxil.dll) with `<hash>.json` describing its
//! bindings.
//!
//! Here the shim hashes every container the title hands to pipeline creation and records
//! whether a translation exists. This measures how much of what the title actually asks for
//! is covered. It does not change what the title receives.

use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

static HITS: AtomicUsize = AtomicUsize::new(0);
static MISSES: AtomicUsize = AtomicUsize::new(0);
static FAILED: AtomicUsize = AtomicUsize::new(0);

fn dir() -> Option<&'static PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        std::env::var_os("XBS_SHADER_CACHE")
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
    })
    .as_ref()
}

/// Lookup result for one container.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    /// A validated translation exists.
    Hit,
    /// The recompiler tried and refused it (`<hash>.fail`).
    Refused,
    /// The container is not in the cache at all.
    Miss,
    /// No cache was configured.
    NoCache,
}

/// The cached DXIL for a container, if any.
pub fn translated(code: &[u8]) -> Option<Vec<u8>> {
    let d = dir()?;
    let hash = hex(&Sha256::digest(code));
    std::fs::read(d.join(format!("{hash}.dxil"))).ok()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Looks a container up and journals the result (`shader-cache` records:
/// first 8 bytes of the hash, length, result 1 hit / 2 refused / 3 miss, running hits).
///
/// # Safety
/// `code..code+len` must be readable.
pub unsafe fn observe(stage: usize, code: usize, len: usize) -> Lookup {
    if code == 0 || !(32..=(64 << 20)).contains(&len) || !crate::faults::readable(code, len) {
        return Lookup::Miss;
    }
    let bytes = std::slice::from_raw_parts(code as *const u8, len);
    if &bytes[..4] != b"DXBC" {
        return Lookup::Miss;
    }
    let Some(d) = dir() else {
        return Lookup::NoCache;
    };
    let digest = Sha256::digest(bytes);
    let hash = hex(&digest);
    let result = if d.join(format!("{hash}.dxil")).is_file() {
        HITS.fetch_add(1, Ordering::Relaxed);
        Lookup::Hit
    } else if d.join(format!("{hash}.fail")).is_file() {
        FAILED.fetch_add(1, Ordering::Relaxed);
        Lookup::Refused
    } else {
        MISSES.fetch_add(1, Ordering::Relaxed);
        Lookup::Miss
    };
    let prefix = u64::from_be_bytes(digest[..8].try_into().unwrap_or([0; 8])) as usize;
    let code_kind = match result {
        Lookup::Hit => 1,
        Lookup::Refused => 2,
        _ => 3,
    };
    let total = HITS.load(Ordering::Relaxed)
        + MISSES.load(Ordering::Relaxed)
        + FAILED.load(Ordering::Relaxed);
    // Every lookup up to 4096, then every 256th, so the journal stays bounded.
    if total <= 4096 || total % 256 == 0 {
        crate::journal(
            "d3d12_xs",
            "shader-cache",
            [
                prefix,
                len | (stage << 48),
                code_kind,
                HITS.load(Ordering::Relaxed),
            ],
        );
    }
    result
}

/// Console pipeline-stream subobject sizes (type included) and whether it is a shader
/// (stage number). The console numbers amplification and mesh 23 and 24 (desktop: 24 and 25).
/// Layout read off mandy's `leonida-gpu` (`pipeline.rs::subobject`).
fn subobject(kind: u32) -> Option<(usize, usize)> {
    Some(match kind {
        1..=6 => (24, kind as usize),
        23 => (24, 23),
        24 => (24, 24),
        0 => (16, 0),
        12 | 19 => (24, 0),
        7 | 15 => (40, 0),
        8 => (336, 0),
        10 => (48, 0),
        11 => (56, 0),
        17 => (16, 0),
        21 => (64, 0),
        22 => (32, 0),
        9 | 13 | 14 | 16 | 18 | 20 => (8, 0),
        _ => return None,
    })
}

/// Walks a console pipeline stream (`{SizeInBytes, pStream}`) and looks up each shader.
/// Returns (shaders seen, hits).
///
/// # Safety
/// `desc` is the title's argument; everything is range-checked before it is read.
pub unsafe fn observe_stream(desc: usize) -> (usize, usize) {
    if desc == 0 || !crate::faults::readable(desc, 16) {
        return (0, 0);
    }
    let size = (desc as *const usize).read_unaligned();
    let stream = (desc as *const usize).add(1).read_unaligned();
    if stream == 0 || size > 1 << 16 || !crate::faults::readable(stream, size) {
        return (0, 0);
    }
    let (mut seen, mut hits) = (0, 0);
    let mut at = 0;
    while at + 8 <= size {
        let kind = ((stream + at) as *const u32).read_unaligned();
        let Some((len, stage)) = subobject(kind) else {
            break;
        };
        if stage != 0 && at + 24 <= size {
            let code = ((stream + at + 8) as *const usize).read_unaligned();
            let n = ((stream + at + 16) as *const usize).read_unaligned();
            if code != 0 && n != 0 {
                seen += 1;
                if observe(stage, code, n) == Lookup::Hit {
                    hits += 1;
                }
            }
        }
        at += len;
    }
    (seen, hits)
}

/// Totals so far: (hits, refused, misses).
pub fn totals() -> (usize, usize, usize) {
    (
        HITS.load(Ordering::Relaxed),
        FAILED.load(Ordering::Relaxed),
        MISSES.load(Ordering::Relaxed),
    )
}
