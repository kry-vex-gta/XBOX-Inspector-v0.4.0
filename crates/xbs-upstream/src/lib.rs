//! Verified loading of external graphics components.
//!
//! The runtime never ships NVIDIA DLSS, AMD FSR or Microsoft D3D12 binaries. On the
//! first run it locates the copy already installed on the user's system, hashes it and
//! loads it only when the hash matches the entry for that component in the manifest.
//! An unknown component, a missing manifest entry or a hash mismatch is a refusal, not
//! a fallback to "load anyway".

use sha2::{Digest, Sha256};
use std::path::{Component as PathComponent, Path, PathBuf};
use uee_core::{Result, UeeError};

/// One external component the runtime may load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Component {
    /// Logical name used in logs and reports (`dlss`, `dlss-fg`, `fsr`).
    pub name: String,
    /// File name inside the system's own directory tree.
    pub file: String,
    /// Lower-case hex SHA-256 the file must match.
    pub sha256: String,
}

impl Component {
    pub fn new(name: &str, file: &str, sha256: &str) -> Self {
        Self {
            name: name.into(),
            file: file.into(),
            sha256: sha256.to_ascii_lowercase(),
        }
    }
}

/// What the manifest declares. Components not listed here can never be loaded.
#[derive(Debug, Clone, Default)]
pub struct Manifest {
    components: Vec<Component>,
}

impl Manifest {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parse `name <space> file <space> sha256` lines. `#` starts a comment; blank
    /// lines are ignored. A malformed line rejects the whole manifest, because a
    /// partially understood policy is worse than none.
    pub fn parse(text: &str) -> Result<Self> {
        let mut components = Vec::new();
        for (index, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let fields: Vec<&str> = line.split_whitespace().collect();
            let [name, file, hash] = fields.as_slice() else {
                return Err(UeeError::InvalidPackage(format!(
                    "upstream manifest line {}: expected `name file sha256`",
                    index + 1
                )));
            };
            if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(UeeError::InvalidPackage(format!(
                    "upstream manifest line {}: sha256 must be 64 hex characters",
                    index + 1
                )));
            }
            if file.contains('/') || file.contains('\\') || file.contains("..") {
                return Err(UeeError::InvalidPackage(format!(
                    "upstream manifest line {}: file must be a bare file name",
                    index + 1
                )));
            }
            components.push(Component::new(name, file, hash));
        }
        Ok(Self { components })
    }

    pub fn get(&self, name: &str) -> Option<&Component> {
        self.components.iter().find(|c| c.name == name)
    }

    pub fn len(&self) -> usize {
        self.components.len()
    }

    /// Declared component names, in manifest order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.components.iter().map(|c| c.name.as_str())
    }

    pub fn is_empty(&self) -> bool {
        self.components.is_empty()
    }
}

/// Outcome of resolving one component: either a verified absolute path or a refusal
/// with the reason recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    Verified {
        name: String,
        path: PathBuf,
        sha256: String,
        bytes: u64,
    },
    Refused {
        name: String,
        reason: String,
    },
}

impl Resolution {
    pub fn is_verified(&self) -> bool {
        matches!(self, Self::Verified { .. })
    }
}

/// Resolve `name` inside `search_dir` using the manifest policy.
///
/// The file must live directly in `search_dir` (no traversal, no symlink escape is
/// followed by the caller's path check), exist as a regular file, and hash to the
/// declared digest. Anything else is refused with a reason.
pub fn resolve(manifest: &Manifest, name: &str, search_dir: &Path) -> Resolution {
    let refuse = |reason: String| Resolution::Refused {
        name: name.into(),
        reason,
    };
    let Some(component) = manifest.get(name) else {
        return refuse("component is not listed in the manifest".into());
    };
    if component.file.contains('/')
        || component.file.contains('\\')
        || component.file.contains("..")
    {
        return refuse("manifest file name is not a bare file name".into());
    }
    let path = search_dir.join(&component.file);
    let Ok(canonical_root) = search_dir.canonicalize() else {
        return refuse(format!(
            "system directory {} is not readable",
            search_dir.display()
        ));
    };
    let Ok(canonical) = path.canonicalize() else {
        return refuse(format!("{} is not present on this system", path.display()));
    };
    if !canonical.starts_with(&canonical_root) {
        return refuse("resolved path escapes the system directory".into());
    }
    let Ok(meta) = std::fs::metadata(&canonical) else {
        return refuse(format!("{} is not readable", canonical.display()));
    };
    if !meta.is_file() {
        return refuse(format!("{} is not a regular file", canonical.display()));
    }
    let Ok(bytes) = std::fs::read(&canonical) else {
        return refuse(format!("{} could not be read", canonical.display()));
    };
    let digest = format!("{:x}", Sha256::digest(&bytes));
    if digest != component.sha256 {
        return refuse(format!(
            "{} has SHA-256 {digest}, the manifest requires {}",
            canonical.display(),
            component.sha256
        ));
    }
    Resolution::Verified {
        name: name.into(),
        path: canonical,
        sha256: digest,
        bytes: meta.len(),
    }
}

/// Make sure a caller-supplied directory is a real, absolute directory. Used before a
/// search so that an empty or relative path cannot silently resolve elsewhere.
pub fn check_search_dir(dir: &Path) -> Result<PathBuf> {
    if !dir.is_absolute() {
        return Err(UeeError::InvalidState(format!(
            "upstream: search directory {} is not absolute",
            dir.display()
        )));
    }
    if dir
        .components()
        .any(|c| matches!(c, PathComponent::ParentDir))
    {
        return Err(UeeError::InvalidState(format!(
            "upstream: search directory {} contains `..`",
            dir.display()
        )));
    }
    Ok(dir.to_path_buf())
}

/// One adapted source file of an upstream checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceEntry {
    /// Path relative to the checkout root, with `/` separators.
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

/// SHA-256 of every selected file under `root`, sorted by relative path, so
/// the same checkout always yields the same manifest whatever order the files
/// were listed or found in. Paths that escape `root` are refused.
pub fn source_manifest(root: &Path, files: &[&str]) -> Result<Vec<SourceEntry>> {
    let mut entries = Vec::with_capacity(files.len());
    for file in files {
        let relative = file.replace('\\', "/");
        if Path::new(&relative)
            .components()
            .any(|c| !matches!(c, PathComponent::Normal(_)))
        {
            return Err(UeeError::InvalidState(format!(
                "{relative}: not a plain relative path"
            )));
        }
        let bytes = std::fs::read(root.join(&relative))
            .map_err(|e| UeeError::InvalidState(format!("{relative}: {e}")))?;
        entries.push(SourceEntry {
            sha256: format!("{:x}", Sha256::digest(&bytes)),
            bytes: bytes.len() as u64,
            path: relative,
        });
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries.dedup_by(|a, b| a.path == b.path);
    Ok(entries)
}

/// One digest over a manifest: `path<TAB>sha256<LF>` lines in sorted order.
pub fn manifest_digest(entries: &[SourceEntry]) -> String {
    let mut hasher = Sha256::new();
    for e in entries {
        hasher.update(e.path.as_bytes());
        hasher.update(b"\t");
        hasher.update(e.sha256.as_bytes());
        hasher.update(b"\n");
    }
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_manifest_is_deterministic_and_refuses_escapes() {
        let dir = std::env::temp_dir().join(format!("xbs-src-manifest-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/b.rs"), b"fn b() {}").unwrap();
        std::fs::write(dir.join("a.rs"), b"fn a() {}").unwrap();
        let one = source_manifest(&dir, &["src/b.rs", "a.rs"]).unwrap();
        let two = source_manifest(&dir, &["a.rs", "src\\b.rs", "a.rs"]).unwrap();
        assert_eq!(one, two);
        assert_eq!(
            one.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(),
            ["a.rs", "src/b.rs"]
        );
        assert_eq!(manifest_digest(&one), manifest_digest(&two));
        assert!(source_manifest(&dir, &["../x"]).is_err());
        std::fs::write(dir.join("a.rs"), b"fn a() { changed }").unwrap();
        let three = source_manifest(&dir, &["a.rs", "src/b.rs"]).unwrap();
        assert_ne!(manifest_digest(&one), manifest_digest(&three));
        let _ = std::fs::remove_dir_all(&dir);
    }

    const HASH: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"; // sha256("test")

    fn tempdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xbs-upstream-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn manifest() -> Manifest {
        Manifest::parse(&format!("# comment\n\ndlss nvngx_dlss.dll {HASH}\n")).unwrap()
    }

    #[test]
    fn a_manifest_parses_names_files_and_hashes() {
        let m = manifest();
        assert_eq!(m.len(), 1);
        let c = m.get("dlss").unwrap();
        assert_eq!(c.file, "nvngx_dlss.dll");
        assert_eq!(c.sha256, HASH);
    }

    #[test]
    fn a_malformed_manifest_is_rejected_whole() {
        assert!(Manifest::parse("dlss nvngx_dlss.dll not-a-hash").is_err());
        assert!(Manifest::parse("dlss").is_err());
        assert!(Manifest::parse("dlss ../evil.dll ").is_err());
    }

    #[test]
    fn an_unlisted_component_is_refused() {
        let dir = tempdir("unlisted");
        let r = resolve(&manifest(), "fsr", &dir);
        assert!(matches!(r, Resolution::Refused { .. }));
        assert!(!r.is_verified());
    }

    #[test]
    fn a_missing_file_is_refused_with_a_reason() {
        let dir = tempdir("missing");
        match resolve(&manifest(), "dlss", &dir) {
            Resolution::Refused { reason, .. } => {
                assert!(reason.contains("not present"), "{reason}")
            }
            other => panic!("expected refusal, got {other:?}"),
        }
    }

    #[test]
    fn a_digest_mismatch_is_refused() {
        let dir = tempdir("mismatch");
        std::fs::write(dir.join("nvngx_dlss.dll"), b"tampered").unwrap();
        match resolve(&manifest(), "dlss", &dir) {
            Resolution::Refused { reason, .. } => assert!(reason.contains("SHA-256"), "{reason}"),
            other => panic!("expected refusal, got {other:?}"),
        }
    }

    #[test]
    fn a_matching_file_is_verified() {
        let dir = tempdir("match");
        std::fs::write(dir.join("nvngx_dlss.dll"), b"test").unwrap();
        match resolve(&manifest(), "dlss", &dir) {
            Resolution::Verified { sha256, bytes, .. } => {
                assert_eq!(sha256, HASH);
                assert_eq!(bytes, 4);
            }
            other => panic!("expected verification, got {other:?}"),
        }
    }

    #[test]
    fn a_relative_search_directory_is_rejected() {
        assert!(check_search_dir(Path::new("relative/dir")).is_err());
        assert!(check_search_dir(Path::new("C:/Windows/System32/..")).is_err());
    }
}
