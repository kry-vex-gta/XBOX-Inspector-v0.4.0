//! Package gate: path → entry → completeness → format → authorization → integrity → capability.
//!
//! Deny by default. A profile whose lawful source cannot be verified by the tool
//! is `BLOCKED_AUTHORIZATION` regardless of file contents; files of such packages are
//! never opened (presence checks only). Symlinks/junctions are refused.

pub mod sha256;

use std::fs;
use std::path::Path;
use uee_core::UeeError;

/// Maximum entry size the fixture backend accepts (guards against unexpected huge inputs).
pub const MAX_FIXTURE_BYTES: u64 = 64 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateStatus {
    PathNotFound(String),
    FileNotFound(String),
    FilePresentUnverified(String),
    UnsupportedFormat(String),
    BlockedAuthorization(String),
    PackageValidated,
    MissingCapability(String),
    ReadyForAuthorizedTest,
}

impl GateStatus {
    /// Stable machine id (UI must not convey status by colour alone).
    pub fn id(&self) -> &'static str {
        match self {
            GateStatus::PathNotFound(_) => "PATH_NOT_FOUND",
            GateStatus::FileNotFound(_) => "FILE_NOT_FOUND",
            GateStatus::FilePresentUnverified(_) => "FILE_PRESENT_UNVERIFIED",
            GateStatus::UnsupportedFormat(_) => "UNSUPPORTED_FORMAT",
            GateStatus::BlockedAuthorization(_) => "BLOCKED_AUTHORIZATION",
            GateStatus::PackageValidated => "PACKAGE_VALIDATED",
            GateStatus::MissingCapability(_) => "MISSING_CAPABILITY",
            GateStatus::ReadyForAuthorizedTest => "READY_FOR_AUTHORIZED_TEST",
        }
    }
    pub fn label_ru(&self) -> &'static str {
        match self {
            GateStatus::PathNotFound(_) => "путь не найден",
            GateStatus::FileNotFound(_) => "файл не найден",
            GateStatus::FilePresentUnverified(_) => "файл есть, пакет не проверен",
            GateStatus::UnsupportedFormat(_) => "неподдерживаемый формат",
            GateStatus::BlockedAuthorization(_) => "доступ не подтверждён",
            GateStatus::PackageValidated => "пакет проверен",
            GateStatus::MissingCapability(_) => "совместимый backend не готов",
            GateStatus::ReadyForAuthorizedTest => "готов к разрешённому тесту",
        }
    }
    pub fn label_en(&self) -> &'static str {
        match self {
            GateStatus::PathNotFound(_) => "path not found",
            GateStatus::FileNotFound(_) => "file not found",
            GateStatus::FilePresentUnverified(_) => "file present, package unverified",
            GateStatus::UnsupportedFormat(_) => "unsupported format",
            GateStatus::BlockedAuthorization(_) => "authorization not confirmed",
            GateStatus::PackageValidated => "package validated",
            GateStatus::MissingCapability(_) => "compatible backend not ready",
            GateStatus::ReadyForAuthorizedTest => "ready for authorized test",
        }
    }
    pub fn detail(&self) -> String {
        match self {
            GateStatus::PathNotFound(s)
            | GateStatus::FileNotFound(s)
            | GateStatus::FilePresentUnverified(s)
            | GateStatus::UnsupportedFormat(s)
            | GateStatus::BlockedAuthorization(s)
            | GateStatus::MissingCapability(s) => s.clone(),
            GateStatus::PackageValidated | GateStatus::ReadyForAuthorizedTest => String::new(),
        }
    }
    pub fn launchable(&self) -> bool {
        *self == GateStatus::ReadyForAuthorizedTest
    }
    pub fn to_error(&self) -> Option<UeeError> {
        match self {
            GateStatus::PathNotFound(_) => Some(UeeError::ResourceUnavailable(self.detail())),
            GateStatus::FileNotFound(_) | GateStatus::FilePresentUnverified(_) => {
                Some(UeeError::InvalidPackage(self.detail()))
            }
            GateStatus::UnsupportedFormat(_) => Some(UeeError::InvalidAbi(self.detail())),
            GateStatus::BlockedAuthorization(_) => Some(UeeError::NotAuthorized(self.detail())),
            GateStatus::MissingCapability(_) => Some(UeeError::MissingCapability(self.detail())),
            GateStatus::PackageValidated | GateStatus::ReadyForAuthorizedTest => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthPolicy {
    /// No verification mechanism exists for this profile: always blocked.
    Blocked(&'static str),
    /// A fixture produced by this repository; integrity is checked against
    /// `uee-fixture.sha256` (hex digest of the entry file) in the package root.
    SelfBuiltFixture,
}

#[derive(Debug, Clone, Copy)]
pub struct Profile {
    pub id: &'static str,
    pub display: &'static str,
    pub entry: &'static str,
    pub required: &'static [&'static str],
    pub auth: AuthPolicy,
    /// Shown in the folder-selection section before validation.
    pub warning_ru: Option<&'static str>,
    pub warning_en: Option<&'static str>,
}

pub const TARGET_WARNING_RU: &str = "ТРЕБУЮТСЯ ПРАВОМЕРНО ПОЛУЧЕННЫЕ ФАЙЛЫ ПОДДЕРЖИВАЕМОГО XBOX-ПРИЛОЖЕНИЯ. Для целевого тестового сценария ожидается game_scarlett_master.exe. Наличие файла не подтверждает право на запуск";
pub const TARGET_WARNING_EN: &str = "LAWFULLY OBTAINED FILES OF A SUPPORTED XBOX APPLICATION ARE REQUIRED. The target test scenario expects game_scarlett_master.exe. The presence of the file does not confirm the right to run it";

pub const PROFILE_GTA6: Profile = Profile {
    id: "gta6-xbox-series",
    display: "GTA VI (Xbox Series) - research profile",
    entry: "game_scarlett_master.exe",
    required: &["appxmanifest.xml", "MicrosoftGame.Config"],
    auth: AuthPolicy::Blocked(
        "BLOCKED_AUTHORIZATION: XBOX-Inspector has no mechanism to verify a lawful licence for this title; \
         execution of this profile is disabled. Use fixture profiles for engine development.",
    ),
    warning_ru: Some(TARGET_WARNING_RU),
    warning_en: Some(TARGET_WARNING_EN),
};

pub const PROFILE_FIXTURE: Profile = Profile {
    id: "uee-fixture",
    display: "UEE self-built fixture",
    entry: "fixture.dll",
    required: &["uee-fixture.sha256"],
    auth: AuthPolicy::SelfBuiltFixture,
    warning_ru: None,
    warning_en: None,
};

pub const PROFILES: &[Profile] = &[PROFILE_GTA6, PROFILE_FIXTURE];

pub fn profile(id: &str) -> Option<&'static Profile> {
    PROFILES.iter().find(|p| p.id == id)
}

fn is_link(p: &Path) -> bool {
    fs::symlink_metadata(p)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

/// Checks up to PACKAGE_VALIDATED. `capability` (backend preflight) is supplied by
/// the caller so the gate stays independent of the execution backend.
pub fn check_with(
    root: &Path,
    p: &Profile,
    capability: &dyn Fn(&[u8]) -> Result<(), UeeError>,
) -> GateStatus {
    if is_link(root) {
        return GateStatus::PathNotFound("package folder is a symlink/junction (refused)".into());
    }
    if !root.is_dir() {
        return GateStatus::PathNotFound(format!("{} is not an existing folder", root.display()));
    }
    let entry = root.join(p.entry);
    if is_link(&entry) {
        return GateStatus::UnsupportedFormat(format!("{} is a symlink (refused)", p.entry));
    }
    if !entry.is_file() {
        return GateStatus::FileNotFound(format!("{} not found", p.entry));
    }
    let missing: Vec<&str> = p
        .required
        .iter()
        .copied()
        .filter(|r| !root.join(r).is_file())
        .collect();
    if !missing.is_empty() {
        return GateStatus::FilePresentUnverified(format!(
            "{} present; missing: {}",
            p.entry,
            missing.join(", ")
        ));
    }
    match p.auth {
        // Never open files of a blocked profile.
        AuthPolicy::Blocked(reason) => GateStatus::BlockedAuthorization(reason.into()),
        AuthPolicy::SelfBuiltFixture => {
            let len = fs::metadata(&entry).map(|m| m.len()).unwrap_or(u64::MAX);
            if len > MAX_FIXTURE_BYTES {
                return GateStatus::UnsupportedFormat(format!(
                    "entry is {len} bytes, fixture limit {MAX_FIXTURE_BYTES}"
                ));
            }
            let bytes = match fs::read(&entry) {
                Ok(b) => b,
                Err(e) => return GateStatus::PathNotFound(format!("entry unreadable: {e}")),
            };
            let want = match fs::read_to_string(root.join("uee-fixture.sha256")) {
                Ok(s) => s
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase(),
                Err(e) => {
                    return GateStatus::BlockedAuthorization(format!("manifest unreadable: {e}"))
                }
            };
            let got = sha256::digest_hex(&bytes);
            if want != got {
                return GateStatus::BlockedAuthorization(format!(
                    "integrity mismatch: manifest {want}, file {got}"
                ));
            }
            match capability(&bytes) {
                Ok(()) => GateStatus::ReadyForAuthorizedTest,
                Err(e @ (UeeError::InvalidAbi(_) | UeeError::InvalidPackage(_))) => {
                    GateStatus::UnsupportedFormat(e.to_string())
                }
                Err(e) => GateStatus::MissingCapability(e.to_string()),
            }
        }
    }
}

/// Validation without a backend capability check: at best PACKAGE_VALIDATED.
pub fn check(root: &Path, p: &Profile) -> GateStatus {
    match check_with(root, p, &|_| Ok(())) {
        GateStatus::ReadyForAuthorizedTest => GateStatus::PackageValidated,
        s => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("uee-gate-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn fixture(tag: &str, body: &[u8]) -> PathBuf {
        let d = tmp(tag);
        fs::write(d.join("fixture.dll"), body).unwrap();
        fs::write(
            d.join("uee-fixture.sha256"),
            format!("{}  fixture.dll\n", sha256::digest_hex(body)),
        )
        .unwrap();
        d
    }

    #[test]
    fn missing_path() {
        let s = check(Path::new("Z:\\definitely\\not\\here"), &PROFILE_FIXTURE);
        assert_eq!(s.id(), "PATH_NOT_FOUND");
    }

    #[test]
    fn empty_folder_is_file_not_found() {
        let d = tmp("empty");
        assert_eq!(check(&d, &PROFILE_GTA6).id(), "FILE_NOT_FOUND");
        assert_eq!(check(&d, &PROFILE_FIXTURE).label_ru(), "файл не найден");
    }

    #[test]
    fn exe_only_is_present_unverified_not_ready() {
        let d = tmp("inc");
        fs::write(d.join("game_scarlett_master.exe"), b"placeholder").unwrap();
        let s = check(&d, &PROFILE_GTA6);
        assert_eq!(s.id(), "FILE_PRESENT_UNVERIFIED");
        assert!(!s.launchable());
    }

    #[test]
    fn target_profile_is_always_blocked() {
        let d = tmp("blk");
        for f in [
            "game_scarlett_master.exe",
            "appxmanifest.xml",
            "MicrosoftGame.Config",
        ] {
            fs::write(d.join(f), b"placeholder").unwrap();
        }
        let s = check_with(&d, &PROFILE_GTA6, &|_| {
            panic!("blocked profile must not be opened")
        });
        assert_eq!(s.id(), "BLOCKED_AUTHORIZATION");
        assert_eq!(s.to_error().unwrap().code(), "NOT_AUTHORIZED");
    }

    #[test]
    fn fixture_integrity_mismatch_is_blocked() {
        let d = tmp("mm");
        fs::write(d.join("fixture.dll"), b"abc").unwrap();
        fs::write(d.join("uee-fixture.sha256"), "00").unwrap();
        assert_eq!(check(&d, &PROFILE_FIXTURE).id(), "BLOCKED_AUTHORIZATION");
    }

    #[test]
    fn fixture_states_validated_ready_missing_unsupported() {
        let d = fixture("ok", b"abc");
        assert_eq!(check(&d, &PROFILE_FIXTURE).id(), "PACKAGE_VALIDATED");
        assert_eq!(
            check_with(&d, &PROFILE_FIXTURE, &|_| Ok(())).id(),
            "READY_FOR_AUTHORIZED_TEST"
        );
        let s = check_with(&d, &PROFILE_FIXTURE, &|_| {
            Err(UeeError::MissingCapability("x!y".into()))
        });
        assert_eq!(s.id(), "MISSING_CAPABILITY");
        let s = check_with(&d, &PROFILE_FIXTURE, &|_| {
            Err(UeeError::InvalidAbi("not PE".into()))
        });
        assert_eq!(s.id(), "UNSUPPORTED_FORMAT");
    }

    #[test]
    fn warning_texts_exact() {
        assert!(TARGET_WARNING_RU.starts_with("ТРЕБУЮТСЯ ПРАВОМЕРНО ПОЛУЧЕННЫЕ ФАЙЛЫ"));
        assert!(TARGET_WARNING_RU.ends_with("Наличие файла не подтверждает право на запуск"));
        assert!(TARGET_WARNING_EN.contains("game_scarlett_master.exe"));
        assert!(PROFILE_FIXTURE.warning_ru.is_none());
    }

    #[test]
    fn all_eight_status_ids_distinct() {
        let all = [
            GateStatus::PathNotFound(String::new()),
            GateStatus::FileNotFound(String::new()),
            GateStatus::FilePresentUnverified(String::new()),
            GateStatus::UnsupportedFormat(String::new()),
            GateStatus::BlockedAuthorization(String::new()),
            GateStatus::PackageValidated,
            GateStatus::MissingCapability(String::new()),
            GateStatus::ReadyForAuthorizedTest,
        ];
        let mut ids: Vec<_> = all.iter().map(|s| s.id()).collect();
        ids.dedup();
        assert_eq!(ids.len(), 8);
        assert_eq!(all.iter().filter(|s| s.launchable()).count(), 1);
    }
}
