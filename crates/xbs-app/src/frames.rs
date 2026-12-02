//! Frame policy and frame evidence.
//!
//! * Frame generation has exactly one state in this build: off. No variable,
//!   old or new, turns it on; no FG runtime is loaded and no FG scheduler is
//!   called. Upscaling is a separate parameter and is not touched here.
//! * A first frame counts only when every criterion is confirmed from the
//!   real child process, and a frame rate is reported only when it was
//!   measured from consecutive real Presents. Offscreen proofs, fixtures,
//!   shader compilation and CPU oracles never produce `measured_fps`.

use serde::Serialize;

/// The one frame-generation state this build supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FrameGeneration {
    Off,
}

impl FrameGeneration {
    /// Value exported to the child as `XBS_FRAME_GENERATION`.
    pub const fn env_value(self) -> &'static str {
        "off"
    }
    /// Value written to the launch report as `frame_generation`.
    pub const fn report_value(self) -> &'static str {
        "disabled"
    }
}

/// Frame-generation policy handed to every module profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FramePolicy {
    pub frame_generation: FrameGeneration,
    /// `[x, y, width, height]` of the generated region: always empty.
    pub generation_rect: [u32; 4],
    pub load_fg_runtime: bool,
    pub call_fg_scheduler: bool,
}

/// Variables earlier builds and upstream projects used to enable frame
/// generation. They are read only to record that they were ignored.
pub const LEGACY_FG_VARIABLES: &[&str] = &[
    "XBS_FRAME_GENERATION",
    "XBS_FG",
    "XBS_FRAMEGEN",
    "VICTORY_FRAME_GENERATION",
    "VICTORY_FG",
    "DLSSG",
    "DLSS_FG",
    "FSR3_FG",
    "FSR_FRAME_GENERATION",
    "LEONIDA_FRAME_GENERATION",
];

impl FramePolicy {
    /// The policy, whatever the environment says. `lookup` is the
    /// environment reader (injected for tests); the return value lists every
    /// legacy variable that asked for something other than off.
    pub fn resolve(lookup: impl Fn(&str) -> Option<String>) -> (Self, Vec<String>) {
        let ignored = LEGACY_FG_VARIABLES
            .iter()
            .filter_map(|name| {
                let value = lookup(name)?;
                let off = matches!(
                    value.trim().to_ascii_lowercase().as_str(),
                    "" | "0" | "off" | "false" | "disabled" | "no"
                );
                (!off).then(|| format!("{name}={value}"))
            })
            .collect();
        (
            FramePolicy {
                frame_generation: FrameGeneration::Off,
                generation_rect: [0, 0, 0, 0],
                load_fg_runtime: false,
                call_fg_scheduler: false,
            },
            ignored,
        )
    }

    pub fn from_process_env() -> (Self, Vec<String>) {
        Self::resolve(|name| std::env::var(name).ok())
    }
}

/// Where frame evidence came from. Only `TargetProcess` evidence can confirm
/// a first frame or yield a frame rate in a launch report; fixture and
/// offscreen evidence are kept for their own diagnostic modes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceSource {
    /// Nothing observed yet (the state before any launch).
    #[default]
    None,
    /// Observed in the real child process of a launch.
    TargetProcess,
    /// Produced by a fixture or offscreen proof: never a game frame.
    Fixture,
}

/// What the run proved about frames. Every field defaults to "not seen".
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct FrameEvidence {
    pub source: EvidenceSource,
    pub window_created: bool,
    pub device_created: bool,
    pub swap_chain_created: bool,
    pub present_count: u64,
    /// Hash of the first back buffer read back after a confirmed Present;
    /// `null` until a readback happened.
    pub first_frame_hash: Option<String>,
    pub second_frame_hash: Option<String>,
    pub device_removed: bool,
    /// The window is occluded (Present returns `DXGI_STATUS_OCCLUDED`).
    pub occluded: bool,
    /// A resize is pending (`ResizeBuffers` not yet completed).
    pub resize_pending: bool,
    pub second_chance_exception: bool,
    /// Microsecond timestamps of consecutive real Presents of the child.
    pub present_timestamps_us: Vec<u64>,
}

fn non_empty(hash: &Option<String>) -> Option<&str> {
    hash.as_deref().filter(|h| !h.is_empty())
}

/// Why a first frame is (not) confirmed: the first unmet criterion.
pub fn first_frame_verdict(e: &FrameEvidence) -> Result<(), &'static str> {
    if e.source != EvidenceSource::TargetProcess {
        return Err("no target-process evidence");
    }
    if !e.window_created {
        return Err("window_created=false");
    }
    if !e.device_created {
        return Err("device_created=false");
    }
    if !e.swap_chain_created {
        return Err("swap_chain_created=false");
    }
    if e.present_count == 0 {
        return Err("present_count=0");
    }
    let Some(first) = non_empty(&e.first_frame_hash) else {
        return Err("first_frame_hash missing");
    };
    let Some(second) = non_empty(&e.second_frame_hash) else {
        return Err("second_frame_hash missing");
    };
    if first == second {
        return Err("first_frame_hash == second_frame_hash");
    }
    if e.device_removed {
        return Err("device_removed");
    }
    if e.second_chance_exception {
        return Err("second_chance_exception");
    }
    Ok(())
}

/// The presentation state a run ended in, for the report and the classifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PresentState {
    NoWindow,
    NoDevice,
    NoSwapChain,
    DeviceRemoved,
    Occluded,
    ResizePending,
    NoPresent,
    NoReadback,
    FramesIdentical,
    FrameConfirmed,
}

pub fn present_state(e: &FrameEvidence) -> PresentState {
    if e.device_removed {
        return PresentState::DeviceRemoved;
    }
    if !e.window_created {
        return PresentState::NoWindow;
    }
    if !e.device_created {
        return PresentState::NoDevice;
    }
    if !e.swap_chain_created {
        return PresentState::NoSwapChain;
    }
    if e.resize_pending {
        return PresentState::ResizePending;
    }
    if e.occluded {
        return PresentState::Occluded;
    }
    if e.present_count == 0 {
        return PresentState::NoPresent;
    }
    match (
        non_empty(&e.first_frame_hash),
        non_empty(&e.second_frame_hash),
    ) {
        (Some(a), Some(b)) if a == b => PresentState::FramesIdentical,
        (Some(_), Some(_)) if first_frame_verdict(e).is_ok() => PresentState::FrameConfirmed,
        _ => PresentState::NoReadback,
    }
}

/// FPS fields of the launch report, kept apart on purpose.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FpsReport {
    /// Measured from consecutive real Presents; `None` when not measured.
    pub measured_fps: Option<f64>,
    /// `measured` or `unavailable`.
    pub fps_status: &'static str,
    /// Targets for the project stages; none of them is a result.
    pub target_fps: TargetFps,
    /// Why `measured_fps` is absent, when it is.
    pub unavailable_fps: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct TargetFps {
    pub intro_menu: f64,
    pub runtime_3d_minimum: f64,
    pub runtime_3d_preferred: f64,
    pub later: f64,
    pub later_range: [f64; 2],
}

pub const TARGETS: TargetFps = TargetFps {
    intro_menu: 60.0,
    runtime_3d_minimum: 1.0,
    runtime_3d_preferred: 5.0,
    later: 10.0,
    later_range: [15.0, 20.0],
};

/// Frames per second over consecutive Presents, only once the first frame is
/// confirmed from the target process and at least two intervals were observed.
pub fn fps(e: &FrameEvidence) -> FpsReport {
    let unavailable = |why| FpsReport {
        measured_fps: None,
        fps_status: "unavailable",
        target_fps: TARGETS,
        unavailable_fps: Some(why),
    };
    if first_frame_verdict(e).is_err() {
        return unavailable("first frame not confirmed");
    }
    let t = &e.present_timestamps_us;
    if t.len() < 3 || t.windows(2).any(|w| w[1] <= w[0]) {
        return unavailable("fewer than two consecutive Present intervals");
    }
    let span = (t[t.len() - 1] - t[0]) as f64 / 1_000_000.0;
    FpsReport {
        measured_fps: Some((t.len() - 1) as f64 / span),
        fps_status: "measured",
        target_fps: TARGETS,
        unavailable_fps: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_variables_never_enable_frame_generation() {
        let on = |name: &str| match name {
            "XBS_FRAME_GENERATION" => Some("on".to_string()),
            "DLSSG" => Some("1".to_string()),
            "FSR3_FG" => Some("true".to_string()),
            "VICTORY_FG" => Some("0".to_string()),
            _ => None,
        };
        let (policy, ignored) = FramePolicy::resolve(on);
        assert_eq!(policy.frame_generation, FrameGeneration::Off);
        assert_eq!(policy.generation_rect, [0, 0, 0, 0]);
        assert!(!policy.load_fg_runtime && !policy.call_fg_scheduler);
        assert_eq!(
            ignored,
            vec!["XBS_FRAME_GENERATION=on", "DLSSG=1", "FSR3_FG=true"]
        );
        assert_eq!(policy.frame_generation.report_value(), "disabled");
        assert_eq!(policy.frame_generation.env_value(), "off");
    }

    fn confirmed() -> FrameEvidence {
        FrameEvidence {
            window_created: true,
            device_created: true,
            swap_chain_created: true,
            present_count: 3,
            source: EvidenceSource::TargetProcess,
            first_frame_hash: Some("aa".into()),
            second_frame_hash: Some("bb".into()),
            present_timestamps_us: vec![0, 16_666, 33_333],
            ..Default::default()
        }
    }

    #[test]
    fn every_criterion_is_required() {
        assert_eq!(first_frame_verdict(&confirmed()), Ok(()));
        let same = FrameEvidence {
            second_frame_hash: Some("aa".into()),
            ..confirmed()
        };
        assert!(first_frame_verdict(&same).is_err());
        assert!(first_frame_verdict(&FrameEvidence {
            present_count: 0,
            ..confirmed()
        })
        .is_err());
        assert!(first_frame_verdict(&FrameEvidence {
            device_removed: true,
            ..confirmed()
        })
        .is_err());
        assert!(first_frame_verdict(&FrameEvidence {
            first_frame_hash: None,
            ..confirmed()
        })
        .is_err());
        assert!(first_frame_verdict(&FrameEvidence::default()).is_err());
    }

    #[test]
    fn fixture_evidence_never_confirms_a_target_frame() {
        let fixture = FrameEvidence {
            source: EvidenceSource::Fixture,
            ..confirmed()
        };
        assert_eq!(
            first_frame_verdict(&fixture),
            Err("no target-process evidence")
        );
        assert_eq!(fps(&fixture).measured_fps, None);
        assert_ne!(present_state(&fixture), PresentState::FrameConfirmed);
    }

    #[test]
    fn pre_launch_state_is_all_unavailable() {
        let e = FrameEvidence::default();
        assert_eq!(e.present_count, 0);
        assert!(e.first_frame_hash.is_none() && e.second_frame_hash.is_none());
        let r = fps(&e);
        assert_eq!((r.measured_fps, r.fps_status), (None, "unavailable"));
        assert_eq!(present_state(&e), PresentState::NoWindow);
        let json = serde_json::to_value(&e).unwrap();
        assert!(json["first_frame_hash"].is_null() && json["second_frame_hash"].is_null());
    }

    #[test]
    fn present_states_cover_white_window_causes() {
        let base = confirmed();
        assert_eq!(present_state(&base), PresentState::FrameConfirmed);
        assert_eq!(
            present_state(&FrameEvidence {
                occluded: true,
                ..base.clone()
            }),
            PresentState::Occluded
        );
        assert_eq!(
            present_state(&FrameEvidence {
                resize_pending: true,
                ..base.clone()
            }),
            PresentState::ResizePending
        );
        assert_eq!(
            present_state(&FrameEvidence {
                present_count: 0,
                ..base.clone()
            }),
            PresentState::NoPresent
        );
        assert_eq!(
            present_state(&FrameEvidence {
                second_frame_hash: None,
                ..base.clone()
            }),
            PresentState::NoReadback
        );
        assert_eq!(
            present_state(&FrameEvidence {
                second_frame_hash: Some("aa".into()),
                ..base.clone()
            }),
            PresentState::FramesIdentical
        );
        assert_eq!(
            present_state(&FrameEvidence {
                device_removed: true,
                ..base.clone()
            }),
            PresentState::DeviceRemoved
        );
        assert_eq!(
            present_state(&FrameEvidence {
                swap_chain_created: false,
                ..base
            }),
            PresentState::NoSwapChain
        );
    }

    #[test]
    fn fps_only_from_confirmed_consecutive_presents() {
        let r = fps(&confirmed());
        let measured = r.measured_fps.unwrap();
        assert!((measured - 60.0).abs() < 0.1, "{measured}");
        let r = fps(&FrameEvidence {
            window_created: false,
            ..confirmed()
        });
        assert!(r.measured_fps.is_none() && r.unavailable_fps.is_some());
        let r = fps(&FrameEvidence {
            present_timestamps_us: vec![0, 10],
            ..confirmed()
        });
        assert!(r.measured_fps.is_none());
    }
}
