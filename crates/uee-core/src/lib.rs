//! UEE (Unified Execution Engine) core: error taxonomy, lifecycle controller, event trace.
//!
//! Design rule: no operation may report success for something it did not do.
//! Every failure maps to exactly one distinguishable [`UeeError`] code.

use std::fmt;

pub const UEE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Distinguishable failure classes required by the engineering spec (section 9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UeeError {
    /// The engine knows the feature exists but has no implementation for it.
    NotImplemented(String),
    /// Binary/ABI contract violated (wrong machine, wrong magic, bad layout).
    InvalidAbi(String),
    /// A required capability (symbol, GPU feature, backend) is absent.
    MissingCapability(String),
    /// Package or file structure is malformed, truncated or inconsistent.
    InvalidPackage(String),
    /// The package is not authorized for execution by the package gate.
    NotAuthorized(String),
    /// An OS/hardware resource (file, memory, device) is unavailable.
    ResourceUnavailable(String),
    /// A lifecycle transition was requested from the wrong state.
    InvalidState(String),
    /// Guest code faulted (access violation, illegal instruction) or exceeded its time budget.
    GuestFault(String),
}

impl UeeError {
    pub fn code(&self) -> &'static str {
        match self {
            UeeError::NotImplemented(_) => "NOT_IMPLEMENTED",
            UeeError::InvalidAbi(_) => "INVALID_ABI",
            UeeError::MissingCapability(_) => "MISSING_CAPABILITY",
            UeeError::InvalidPackage(_) => "INVALID_PACKAGE",
            UeeError::NotAuthorized(_) => "NOT_AUTHORIZED",
            UeeError::ResourceUnavailable(_) => "RESOURCE_UNAVAILABLE",
            UeeError::InvalidState(_) => "INVALID_STATE",
            UeeError::GuestFault(_) => "GUEST_FAULT",
        }
    }
    pub fn detail(&self) -> &str {
        match self {
            UeeError::NotImplemented(s)
            | UeeError::InvalidAbi(s)
            | UeeError::MissingCapability(s)
            | UeeError::InvalidPackage(s)
            | UeeError::NotAuthorized(s)
            | UeeError::ResourceUnavailable(s)
            | UeeError::InvalidState(s)
            | UeeError::GuestFault(s) => s,
        }
    }
    /// Stable process exit code per class (0 is reserved for success).
    pub fn exit_code(&self) -> i32 {
        match self {
            UeeError::NotImplemented(_) => 10,
            UeeError::InvalidAbi(_) => 11,
            UeeError::MissingCapability(_) => 12,
            UeeError::InvalidPackage(_) => 13,
            UeeError::NotAuthorized(_) => 14,
            UeeError::ResourceUnavailable(_) => 15,
            UeeError::InvalidState(_) => 16,
            UeeError::GuestFault(_) => 17,
        }
    }
}

impl fmt::Display for UeeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code(), self.detail())
    }
}

impl std::error::Error for UeeError {}

pub type Result<T> = std::result::Result<T, UeeError>;

/// Lifecycle: SelectPackage → Validate → Prepare → Initialize → Execute → FrameLoop → Shutdown/Recover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Idle,
    Selected,
    Validated,
    Prepared,
    Initialized,
    Executing,
    FrameLoop,
    Shutdown,
    Failed,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Stage::Idle => "Idle",
            Stage::Selected => "Selected",
            Stage::Validated => "Validated",
            Stage::Prepared => "Prepared",
            Stage::Initialized => "Initialized",
            Stage::Executing => "Executing",
            Stage::FrameLoop => "FrameLoop",
            Stage::Shutdown => "Shutdown",
            Stage::Failed => "Failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceEvent {
    pub seq: u64,
    pub from: Stage,
    pub to: Stage,
    pub detail: String,
    pub error_code: Option<&'static str>,
}

/// Lifecycle controller. Progress is proven by the trace, never by an exit code.
#[derive(Debug, Default)]
pub struct Lifecycle {
    stage: Option<Stage>,
    trace: Vec<TraceEvent>,
    last_error: Option<UeeError>,
}

fn allowed(from: Stage, to: Stage) -> bool {
    use Stage::*;
    matches!(
        (from, to),
        (Idle, Selected)
            | (Selected, Validated)
            | (Validated, Prepared)
            | (Prepared, Initialized)
            | (Initialized, Executing)
            | (Executing, FrameLoop)
            | (FrameLoop, FrameLoop)
            | (
                Selected | Validated | Prepared | Initialized | Executing | FrameLoop,
                Shutdown
            )
            | (Shutdown, Idle)
            | (Failed, Idle)
    )
}

impl Lifecycle {
    pub fn new() -> Self {
        Self {
            stage: Some(Stage::Idle),
            trace: Vec::new(),
            last_error: None,
        }
    }
    pub fn stage(&self) -> Stage {
        self.stage.unwrap_or(Stage::Idle)
    }
    pub fn trace(&self) -> &[TraceEvent] {
        &self.trace
    }
    pub fn last_error(&self) -> Option<&UeeError> {
        self.last_error.as_ref()
    }
    fn push(&mut self, from: Stage, to: Stage, detail: String, code: Option<&'static str>) {
        let seq = self.trace.len() as u64;
        self.trace.push(TraceEvent {
            seq,
            from,
            to,
            detail,
            error_code: code,
        });
        self.stage = Some(to);
    }
    pub fn advance(&mut self, to: Stage, detail: impl Into<String>) -> Result<()> {
        let from = self.stage();
        if to == Stage::Failed || !allowed(from, to) {
            return Err(UeeError::InvalidState(format!(
                "{} -> {} not allowed",
                from.name(),
                to.name()
            )));
        }
        self.push(from, to, detail.into(), None);
        Ok(())
    }
    /// Record a failure: moves to Failed and stores the first error of this run.
    pub fn fail(&mut self, err: UeeError) -> UeeError {
        let from = self.stage();
        self.push(
            from,
            Stage::Failed,
            err.detail().to_string(),
            Some(err.code()),
        );
        if self.last_error.is_none() {
            self.last_error = Some(err.clone());
        }
        err
    }
    /// Recover from Failed/Shutdown to Idle, clearing the stored error.
    pub fn recover(&mut self) -> Result<()> {
        let r = self.advance(Stage::Idle, "recover");
        if r.is_ok() {
            self.last_error = None;
        }
        r
    }
    /// Run a step: on Ok advance to `to`, on Err record failure.
    pub fn step<T>(&mut self, to: Stage, detail: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
        match f() {
            Ok(v) => {
                self.advance(to, detail)?;
                Ok(v)
            }
            Err(e) => Err(self.fail(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_happy_path_trace() {
        let mut l = Lifecycle::new();
        for s in [
            Stage::Selected,
            Stage::Validated,
            Stage::Prepared,
            Stage::Initialized,
            Stage::Executing,
            Stage::FrameLoop,
            Stage::FrameLoop,
            Stage::Shutdown,
            Stage::Idle,
        ] {
            l.advance(s, "t").unwrap();
        }
        assert_eq!(l.trace().len(), 9);
        assert_eq!(l.trace()[8].seq, 8);
        assert_eq!(l.stage(), Stage::Idle);
    }

    #[test]
    fn skipping_stages_is_rejected() {
        let mut l = Lifecycle::new();
        let e = l.advance(Stage::Executing, "skip").unwrap_err();
        assert_eq!(e.code(), "INVALID_STATE");
        assert_eq!(l.stage(), Stage::Idle);
        assert!(l.trace().is_empty());
    }

    #[test]
    fn failure_keeps_first_error_and_recovers() {
        let mut l = Lifecycle::new();
        l.advance(Stage::Selected, "pkg").unwrap();
        let r: Result<()> = l.step(Stage::Validated, "validate", || {
            Err(UeeError::NotAuthorized("x".into()))
        });
        assert_eq!(r.unwrap_err().code(), "NOT_AUTHORIZED");
        assert_eq!(l.stage(), Stage::Failed);
        assert!(l.advance(Stage::Prepared, "no").is_err());
        assert_eq!(l.last_error().unwrap().code(), "NOT_AUTHORIZED");
        l.recover().unwrap();
        assert!(l.last_error().is_none());
    }

    #[test]
    fn error_codes_are_distinct() {
        let all = [
            UeeError::NotImplemented(String::new()),
            UeeError::InvalidAbi(String::new()),
            UeeError::MissingCapability(String::new()),
            UeeError::InvalidPackage(String::new()),
            UeeError::NotAuthorized(String::new()),
            UeeError::ResourceUnavailable(String::new()),
            UeeError::InvalidState(String::new()),
            UeeError::GuestFault(String::new()),
        ];
        let mut codes: Vec<_> = all.iter().map(|e| e.code()).collect();
        let mut exits: Vec<_> = all.iter().map(|e| e.exit_code()).collect();
        codes.sort();
        codes.dedup();
        exits.sort();
        exits.dedup();
        assert_eq!(codes.len(), all.len());
        assert_eq!(exits.len(), all.len());
        assert!(!exits.contains(&0));
    }
}
