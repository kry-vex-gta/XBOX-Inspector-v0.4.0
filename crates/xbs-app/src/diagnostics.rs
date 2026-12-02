//! Structured failure diagnostics (spec 2.5): one JSON record per failed scan.
//!
//! The category vocabulary is shared with the package gate and the engine exit
//! codes: INPUT_INVALID / FORMAT_UNSUPPORTED / DEPENDENCY_MISSING /
//! RUNTIME_UNAVAILABLE / AUTHORIZATION_REQUIRED / AUTHORIZATION_ERROR /
//! BLOCKED_AUTHORIZATION / GRAPHICS_INIT_FAILED / PROCESS_EXITED /
//! READY_FOR_AUTHORIZED_TEST. A scan can only produce the subset that its
//! read-only work can actually reach; the rest belong to the gate and engine.

use serde::Serialize;
use std::path::{Path, PathBuf};

pub const SCHEMA: &str = "xbox-inspector-diagnostic/1";

/// The failure is in the user-supplied input (missing folder, denied path).
pub const INPUT_INVALID: &str = "INPUT_INVALID";
/// A container/table does not match the documented format.
pub const FORMAT_UNSUPPORTED: &str = "FORMAT_UNSUPPORTED";
/// A required runtime component (engine binary, index set) is absent.
pub const DEPENDENCY_MISSING: &str = "DEPENDENCY_MISSING";
/// The environment cannot run the requested operation.
pub const RUNTIME_UNAVAILABLE: &str = "RUNTIME_UNAVAILABLE";
/// The operation needs an authorization the tool cannot verify.
pub const AUTHORIZATION_REQUIRED: &str = "AUTHORIZATION_REQUIRED";
/// An authorization check itself failed (not "not verified").
pub const AUTHORIZATION_ERROR: &str = "AUTHORIZATION_ERROR";
/// The profile is deliberately refused by policy.
pub const BLOCKED_AUTHORIZATION: &str = "BLOCKED_AUTHORIZATION";
/// Output device or swap-chain creation failed.
pub const GRAPHICS_INIT_FAILED: &str = "GRAPHICS_INIT_FAILED";
/// A child process ended without the expected report.
pub const PROCESS_EXITED: &str = "PROCESS_EXITED";
/// The owned fixture is validated and may be launched.
pub const READY_FOR_AUTHORIZED_TEST: &str = "READY_FOR_AUTHORIZED_TEST";
/// The user cancelled; not an error, recorded for completeness.
pub const CANCELLED: &str = "CANCELLED";

/// Every category this build can emit, in display order. Used by the report
/// tooling and by the coverage test so the vocabulary cannot drift silently.
pub const ALL: &[&str] = &[
    INPUT_INVALID,
    FORMAT_UNSUPPORTED,
    DEPENDENCY_MISSING,
    RUNTIME_UNAVAILABLE,
    AUTHORIZATION_REQUIRED,
    AUTHORIZATION_ERROR,
    BLOCKED_AUTHORIZATION,
    GRAPHICS_INIT_FAILED,
    PROCESS_EXITED,
    READY_FOR_AUTHORIZED_TEST,
    CANCELLED,
];

/// Map an I/O or format failure to a stable category.
pub fn classify(err: &xbs_core::Error) -> &'static str {
    match err {
        xbs_core::Error::Io(e) => match e.kind() {
            std::io::ErrorKind::NotFound => INPUT_INVALID,
            std::io::ErrorKind::PermissionDenied => AUTHORIZATION_ERROR,
            _ => RUNTIME_UNAVAILABLE,
        },
        xbs_core::Error::Format(_) => FORMAT_UNSUPPORTED,
        xbs_core::Error::Input(_) => INPUT_INVALID,
        xbs_core::Error::InputChanged => INPUT_INVALID,
        xbs_core::Error::Cancelled => CANCELLED,
    }
}

/// Unique id for one scan attempt; used in the log and diagnostic file name.
pub fn operation_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("scan-{}-{nanos}", std::process::id())
}

/// Machine-readable vocabulary, printed by `XBOX-Inspector categories` and
/// embedded in the release report tooling.
pub fn vocabulary() -> serde_json::Value {
    serde_json::json!({
        "schema": "xbox-inspector-diagnostics/1",
        "categories": ALL,
        "launch_classifications": crate::classify::ALL,
        "launch_non_failure_codes": [crate::classify::FIRST_FRAME_CONFIRMED, crate::classify::CANCELLED],
    })
}

#[derive(Debug, Serialize)]
pub struct Diagnostic {
    pub schema: &'static str,
    pub operation_id: String,
    /// Absolute or user-supplied source path the operation was reading.
    pub source: String,
    /// Pipeline stage in which the failure happened.
    pub stage: String,
    pub category: &'static str,
    /// Technical cause, not localized.
    pub technical: String,
    /// Path to the full JSON record. The record contains itself by path;
    /// per-file pass logs stay in the same work directory.
    pub log_path: String,
}

impl Diagnostic {
    pub fn new(
        source: &Path,
        stage: &str,
        category: &'static str,
        technical: String,
        operation_id: String,
    ) -> Self {
        Diagnostic {
            schema: SCHEMA,
            operation_id,
            source: source.display().to_string(),
            stage: stage.to_string(),
            category,
            technical,
            log_path: String::new(),
        }
    }

    /// Persist the record; returns its path. Never fails the scan.
    pub fn write(mut self, work_dir: &Path) -> Option<PathBuf> {
        std::fs::create_dir_all(work_dir).ok()?;
        let path = work_dir.join(format!("diagnostic-{}.json", self.operation_id));
        self.log_path = path.display().to_string();
        let json = serde_json::to_vec_pretty(&self).ok()?;
        std::fs::write(&path, json).ok()?;
        Some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_are_stable_and_distinct() {
        for (i, a) in ALL.iter().enumerate() {
            assert!(!a.is_empty() && a.chars().all(|c| c.is_ascii_uppercase() || c == '_'));
            for b in &ALL[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn io_and_format_errors_map_to_the_right_category() {
        let missing = xbs_core::Error::Io(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert_eq!(classify(&missing), INPUT_INVALID);
        let denied =
            xbs_core::Error::Io(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert_eq!(classify(&denied), AUTHORIZATION_ERROR);
        let format = xbs_core::Error::Format("x".into());
        assert_eq!(classify(&format), FORMAT_UNSUPPORTED);
        assert_eq!(
            classify(&xbs_core::Error::Input("folder missing".into())),
            INPUT_INVALID
        );
        assert_eq!(classify(&xbs_core::Error::InputChanged), INPUT_INVALID);
        assert_eq!(classify(&xbs_core::Error::Cancelled), CANCELLED);
    }

    #[test]
    fn record_round_trips_with_its_own_path() {
        let dir = std::env::temp_dir().join(format!("xbs-diag-{}", std::process::id()));
        let id = operation_id();
        let d = Diagnostic::new(
            Path::new("C:/pkg"),
            "Инвентаризация",
            FORMAT_UNSUPPORTED,
            "format: bad header".into(),
            id.clone(),
        );
        let path = d.write(&dir).expect("diagnostic written");
        let text = std::fs::read_to_string(&path).expect("readable");
        assert!(path.file_name().unwrap().to_string_lossy().contains(&id));
        assert!(text.contains("FORMAT_UNSUPPORTED") && text.contains(&id));
        assert!(text.contains("C:/pkg") && text.contains("Инвентаризация"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
