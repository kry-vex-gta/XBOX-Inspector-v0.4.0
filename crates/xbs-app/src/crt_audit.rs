//! CRT audit: which C/C++ runtime DLLs the title gets, and whether they
//! export everything the title imports from them.
//!
//! Nothing here replaces a CRT. A confirmed mismatch is reported (and turns
//! the run's classification into `crt_abi_mismatch`); substituting another
//! CRT would need its own explicit profile and is not done implicitly.

use serde::Serialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const CRT_DLLS: &[&str] = &[
    "vcruntime140.dll",
    "vcruntime140_1.dll",
    "msvcp140.dll",
    "ucrtbase.dll",
];

/// The parts of a PE image the audit needs.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PeImage {
    pub machine: u16,
    pub timestamp: u32,
    pub exports: BTreeSet<String>,
    /// `dll name (lowercase) -> imported function names` (ordinals as `#n`).
    pub imports: Vec<(String, BTreeSet<String>)>,
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}
fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    b.get(o..o + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn u64_at(b: &[u8], o: usize) -> Option<u64> {
    b.get(o..o + 8)
        .map(|s| u64::from_le_bytes(s.try_into().unwrap()))
}
fn c_string(b: &[u8], o: usize) -> Option<String> {
    let tail = b.get(o..)?;
    let end = tail.iter().take(4096).position(|&c| c == 0)?;
    Some(String::from_utf8_lossy(&tail[..end]).into_owned())
}

/// Parse a PE32+ (or PE32) image's header, export names and import names.
pub fn parse_pe(bytes: &[u8]) -> Option<PeImage> {
    if bytes.get(0..2)? != b"MZ" {
        return None;
    }
    let pe = u32_at(bytes, 0x3C)? as usize;
    if bytes.get(pe..pe + 4)? != b"PE\0\0" {
        return None;
    }
    let machine = u16_at(bytes, pe + 4)?;
    let sections = u16_at(bytes, pe + 6)? as usize;
    let timestamp = u32_at(bytes, pe + 8)?;
    let optional_size = u16_at(bytes, pe + 20)? as usize;
    let optional = pe + 24;
    let pe32_plus = u16_at(bytes, optional)? == 0x20B;
    let directories = optional + if pe32_plus { 112 } else { 96 };
    let table = optional + optional_size;
    let section_list: Vec<(u32, u32, u32)> = (0..sections)
        .filter_map(|i| {
            let s = table + i * 40;
            Some((
                u32_at(bytes, s + 12)?,
                u32_at(bytes, s + 8)?.max(u32_at(bytes, s + 16)?),
                u32_at(bytes, s + 20)?,
            ))
        })
        .collect();
    let offset = |rva: u32| -> Option<usize> {
        section_list
            .iter()
            .find(|(va, size, _)| rva >= *va && rva < va + size)
            .map(|(va, _, raw)| (rva - va + raw) as usize)
    };
    let mut image = PeImage {
        machine,
        timestamp,
        ..Default::default()
    };

    // Export names.
    if let (Some(rva), Some(size)) = (u32_at(bytes, directories), u32_at(bytes, directories + 4)) {
        if rva != 0 && size != 0 {
            if let Some(dir) = offset(rva) {
                let count = u32_at(bytes, dir + 24).unwrap_or(0) as usize;
                let names = u32_at(bytes, dir + 32).and_then(offset);
                if let Some(names) = names {
                    for i in 0..count.min(65536) {
                        if let Some(name) = u32_at(bytes, names + i * 4)
                            .and_then(offset)
                            .and_then(|o| c_string(bytes, o))
                        {
                            image.exports.insert(name);
                        }
                    }
                }
            }
        }
    }

    // Import names.
    if let Some(rva) = u32_at(bytes, directories + 8) {
        if let Some(mut desc) = (rva != 0).then(|| offset(rva)).flatten() {
            for _ in 0..4096 {
                let lookup = u32_at(bytes, desc).unwrap_or(0);
                let name_rva = u32_at(bytes, desc + 12).unwrap_or(0);
                let first = u32_at(bytes, desc + 16).unwrap_or(0);
                if name_rva == 0 && first == 0 {
                    break;
                }
                let dll = offset(name_rva)
                    .and_then(|o| c_string(bytes, o))
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let mut names = BTreeSet::new();
                if let Some(mut thunk) = offset(if lookup != 0 { lookup } else { first }) {
                    for _ in 0..65536 {
                        let entry = if pe32_plus {
                            u64_at(bytes, thunk).unwrap_or(0)
                        } else {
                            u64::from(u32_at(bytes, thunk).unwrap_or(0))
                        };
                        if entry == 0 {
                            break;
                        }
                        let ordinal_flag = if pe32_plus { 1u64 << 63 } else { 1u64 << 31 };
                        if entry & ordinal_flag != 0 {
                            names.insert(format!("#{}", entry & 0xFFFF));
                        } else if let Some(name) =
                            offset(entry as u32).and_then(|o| c_string(bytes, o + 2))
                        {
                            names.insert(name);
                        }
                        thunk += if pe32_plus { 8 } else { 4 };
                    }
                }
                image.imports.push((dll, names));
                desc += 20;
            }
        }
    }
    Some(image)
}

#[derive(Debug, Serialize, Clone, PartialEq)]
pub struct CrtEntry {
    pub dll: String,
    pub loaded_path: Option<PathBuf>,
    /// `package_root`, `system`, `run_directory` or `other`.
    pub location: &'static str,
    /// Resolved from the debugger's load events (true) or predicted from the
    /// loader search order without a launch (false).
    pub observed: bool,
    pub pe_machine: Option<String>,
    pub timestamp: Option<u32>,
    pub file_size: Option<u64>,
    pub sha256: Option<String>,
    pub required_exports: Vec<String>,
    pub actual_export_count: usize,
    pub missing_exports: Vec<String>,
    pub duplicate_loaded_paths: Vec<PathBuf>,
}

#[derive(Debug, Serialize)]
pub struct CrtAudit {
    pub schema: &'static str,
    pub title: PathBuf,
    pub package_root: PathBuf,
    pub entries: Vec<CrtEntry>,
    /// True when any required export is missing from the CRT that loads.
    pub mismatch: bool,
}

fn location(path: &Path, package_root: &Path, run_dir: Option<&Path>) -> &'static str {
    let p = path.to_string_lossy().to_ascii_lowercase();
    let starts = |base: &Path| p.starts_with(&base.to_string_lossy().to_ascii_lowercase());
    if run_dir.is_some_and(starts) {
        "run_directory"
    } else if starts(package_root) {
        "package_root"
    } else if p.contains("\\windows\\system32\\") || p.contains("\\windows\\syswow64\\") {
        "system"
    } else {
        "other"
    }
}

fn system_dir() -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    PathBuf::from(root).join("System32")
}

/// Audit the CRTs for `title`. `loaded` holds full paths from the debugger's
/// load events of a real run; when it is empty the loader's search order
/// (application directory first, then System32) predicts the path.
pub fn audit(
    title: &Path,
    package_root: &Path,
    run_dir: Option<&Path>,
    loaded: &[PathBuf],
) -> std::io::Result<CrtAudit> {
    let bytes = std::fs::read(title)?;
    let image = parse_pe(&bytes)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "not a PE image"))?;
    let mut entries = Vec::new();
    let mut mismatch = false;
    for dll in CRT_DLLS {
        let mut paths: Vec<PathBuf> = loaded
            .iter()
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(dll))
            })
            .cloned()
            .collect();
        paths.dedup_by(|a, b| {
            a.to_string_lossy()
                .eq_ignore_ascii_case(&b.to_string_lossy())
        });
        let observed = !paths.is_empty();
        let path = paths.first().cloned().or_else(|| {
            [package_root.join(dll), system_dir().join(dll)]
                .into_iter()
                .find(|p| p.is_file())
        });
        let required: BTreeSet<String> = image
            .imports
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(dll))
            .flat_map(|(_, names)| names.iter().cloned())
            .collect();
        let mut entry = CrtEntry {
            dll: dll.to_string(),
            loaded_path: path.clone(),
            location: path
                .as_deref()
                .map_or("other", |p| location(p, package_root, run_dir)),
            observed,
            pe_machine: None,
            timestamp: None,
            file_size: None,
            sha256: None,
            required_exports: required.iter().cloned().collect(),
            actual_export_count: 0,
            missing_exports: Vec::new(),
            duplicate_loaded_paths: if paths.len() > 1 {
                paths.clone()
            } else {
                Vec::new()
            },
        };
        if let Some(path) = path {
            if let Ok(data) = std::fs::read(&path) {
                entry.file_size = Some(data.len() as u64);
                entry.sha256 = Some(xbs_core::hash::sha256_hex(&data));
                if let Some(pe) = parse_pe(&data) {
                    entry.pe_machine = Some(match pe.machine {
                        0x8664 => "x64".to_string(),
                        0x014C => "x86".to_string(),
                        0xAA64 => "arm64".to_string(),
                        other => format!("0x{other:04X}"),
                    });
                    entry.timestamp = Some(pe.timestamp);
                    entry.actual_export_count = pe.exports.len();
                    entry.missing_exports = required
                        .iter()
                        .filter(|n| !n.starts_with('#') && !pe.exports.contains(*n))
                        .cloned()
                        .collect();
                }
            }
        } else if !required.is_empty() {
            entry.missing_exports = required.iter().cloned().collect();
        }
        mismatch |= !entry.missing_exports.is_empty();
        entries.push(entry);
    }
    Ok(CrtAudit {
        schema: "xbox-inspector-crt-audit/1",
        title: title.to_path_buf(),
        package_root: package_root.to_path_buf(),
        entries,
        mismatch,
    })
}

/// Full paths of loaded modules from the debugger's `load <path> base=…` lines.
pub fn loaded_paths(lines: &[String]) -> Vec<PathBuf> {
    lines
        .iter()
        .filter_map(|l| l.strip_prefix("load "))
        .filter_map(|l| l.rsplit_once(" base=").map(|(p, _)| PathBuf::from(p)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_this_test_binary() {
        let me = std::env::current_exe().unwrap();
        let image = parse_pe(&std::fs::read(&me).unwrap()).expect("test binary is a PE");
        assert!(matches!(image.machine, 0x8664 | 0xAA64 | 0x014C));
        assert!(
            !image.imports.is_empty(),
            "a Windows executable imports kernel32"
        );
        assert!(image
            .imports
            .iter()
            .any(|(dll, names)| dll.contains("kernel32") && !names.is_empty()));
    }

    #[test]
    fn rejects_non_pe() {
        assert!(parse_pe(b"not a pe").is_none());
        assert!(parse_pe(&[]).is_none());
    }

    #[test]
    fn loaded_paths_come_from_load_lines() {
        let lines = vec![
            "load C:\\Windows\\System32\\ucrtbase.dll base=0x7FF000".to_string(),
            "exception first-chance 0xC0000005 at x".to_string(),
        ];
        assert_eq!(
            loaded_paths(&lines),
            vec![PathBuf::from("C:\\Windows\\System32\\ucrtbase.dll")]
        );
    }

    #[test]
    fn location_classes() {
        let pkg = Path::new("C:\\Pkg");
        assert_eq!(
            location(Path::new("C:\\Pkg\\msvcp140.dll"), pkg, None),
            "package_root"
        );
        assert_eq!(
            location(Path::new("C:\\Windows\\System32\\msvcp140.dll"), pkg, None),
            "system"
        );
        assert_eq!(
            location(Path::new("D:\\run\\x.dll"), pkg, Some(Path::new("D:\\run"))),
            "run_directory"
        );
    }
}
