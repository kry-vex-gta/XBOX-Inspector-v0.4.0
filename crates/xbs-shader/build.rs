//! Hashes the source of every vendored translator engine (`third_party/*/src`)
//! into `XBS_ENGINES_SOURCE_HASH`, part of the shader-cache fingerprint: a change
//! to any engine invalidates the cache, a rebuild that changes none keeps it.

use std::path::{Path, PathBuf};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party");
    let mut list = Vec::new();
    if let Ok(engines) = std::fs::read_dir(&root) {
        for e in engines.flatten() {
            files(&e.path().join("src"), &mut list);
        }
    }
    list.sort();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in &list {
        for b in p.strip_prefix(&root).unwrap_or(p).to_string_lossy().bytes().chain(std::fs::read(p).unwrap_or_default()) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    println!("cargo:rustc-env=XBS_ENGINES_SOURCE_HASH={h:016x}");
    println!("cargo:rerun-if-changed=../../third_party");
}
