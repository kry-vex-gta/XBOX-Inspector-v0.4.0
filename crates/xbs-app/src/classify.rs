//! Launch-result classification.
//!
//! One code per run, chosen from what the run actually produced: the
//! debugger's exception lines, the title's debug strings, the shim journal
//! and the process outcome. A storage failure inside DirectStorage is never
//! reported as a generic `access_violation`: the faulting module decides the
//! class, and `underlying_stage` says which stage it broke.

use serde::Serialize;

pub const COMPILE_ERROR: &str = "compile_error";
pub const PACKAGE_GATE_FAILURE: &str = "package_gate_failure";
pub const MISSING_MODULE: &str = "missing_module";
pub const SHIM_LOAD_FAILURE: &str = "shim_load_failure";
pub const RUNTIME_SERVICE_FAILURE: &str = "runtime_service_failure";
pub const STORAGE_FAILURE: &str = "storage_failure";
pub const MEMORY_FAILURE: &str = "memory_failure";
pub const D3D12_DEVICE_FAILURE: &str = "d3d12_device_failure";
pub const SWAP_CHAIN_FAILURE: &str = "swap_chain_failure";
pub const PRESENT_FAILURE: &str = "present_failure";
pub const FIRST_FRAME_FAILURE: &str = "first_frame_failure";
pub const SCENE_FAILURE: &str = "scene_failure";
pub const ACCESS_VIOLATION: &str = "access_violation";
pub const STACK_BUFFER_OVERRUN: &str = "stack_buffer_overrun";
pub const FAIL_FAST: &str = "fail_fast";
pub const CRT_ABI_MISMATCH: &str = "crt_abi_mismatch";
pub const UNSUPPORTED_PLATFORM_FEATURE: &str = "unsupported_platform_feature";
pub const FIXTURE_FAILURE: &str = "fixture_failure";
pub const GPU_CAPABILITY_FAILURE: &str = "gpu_capability_failure";
/// Not a failure: every first-frame criterion was confirmed.
pub const FIRST_FRAME_CONFIRMED: &str = "first_frame_confirmed";
/// The user stopped the run (Ctrl+C); recorded, not a failure class.
pub const CANCELLED: &str = "cancelled";

pub const ALL: &[&str] = &[
    COMPILE_ERROR,
    PACKAGE_GATE_FAILURE,
    MISSING_MODULE,
    SHIM_LOAD_FAILURE,
    RUNTIME_SERVICE_FAILURE,
    STORAGE_FAILURE,
    MEMORY_FAILURE,
    D3D12_DEVICE_FAILURE,
    SWAP_CHAIN_FAILURE,
    PRESENT_FAILURE,
    FIRST_FRAME_FAILURE,
    SCENE_FAILURE,
    ACCESS_VIOLATION,
    STACK_BUFFER_OVERRUN,
    FAIL_FAST,
    CRT_ABI_MISMATCH,
    UNSUPPORTED_PLATFORM_FEATURE,
    FIXTURE_FAILURE,
    GPU_CAPABILITY_FAILURE,
];

/// A parsed `exception <first|second>-chance 0xCODE at module+0xOFF` line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExceptionSite {
    pub second_chance: bool,
    pub code: u32,
    pub module: String,
    pub offset: u64,
}

pub fn parse_exception(line: &str) -> Option<ExceptionSite> {
    let rest = line.strip_prefix("exception ")?;
    let (chance, rest) = rest.split_once(' ')?;
    let second_chance = chance == "second-chance";
    let (code, rest) = rest.split_once(' ')?;
    let code = u32::from_str_radix(code.trim_start_matches("0x"), 16).ok()?;
    let site = rest.strip_prefix("at ")?;
    let site = site.split(' ').next().unwrap_or("");
    let (module, offset) = match site.rsplit_once('+') {
        Some((m, o)) => (
            m.to_string(),
            u64::from_str_radix(o.trim_start_matches("0x"), 16).unwrap_or(0),
        ),
        None => (site.to_string(), 0),
    };
    Some(ExceptionSite {
        second_chance,
        code,
        module,
        offset,
    })
}

/// Everything the classifier looks at.
#[derive(Debug, Default)]
pub struct Evidence<'a> {
    /// `exited:<code>`, `timeout-killed`, `spawn-error:<win32>`, `cancelled`.
    pub outcome: &'a str,
    pub exceptions: &'a [String],
    pub debug_strings: &'a [String],
    /// `(module, function)` pairs from the shim journal.
    pub journal: &'a [(String, String)],
    /// Text records of the journal (storage refusals, COM errors).
    pub journal_text: &'a [String],
    pub crt_mismatch: bool,
    pub frame_confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Classification {
    pub code: &'static str,
    /// The stage the failure belongs to (`probe_storage_init`, …).
    pub underlying_stage: Option<&'static str>,
    pub detail: String,
}

fn is_storage_module(module: &str) -> bool {
    let m = module.to_ascii_lowercase();
    m.starts_with("dstorage") || m.starts_with("xcrdapi")
}

fn is_graphics_module(module: &str) -> bool {
    let m = module.to_ascii_lowercase();
    [
        "d3d12",
        "dxgi",
        "nvwgf2um",
        "nvoglv",
        "amdxc",
        "atidxx",
        "igd12",
        "d3d12core",
    ]
    .iter()
    .any(|p| m.starts_with(p))
}

fn is_crt_module(module: &str) -> bool {
    let m = module.to_ascii_lowercase();
    m.starts_with("vcruntime140") || m.starts_with("msvcp140") || m.starts_with("ucrtbase")
}

const STATUS_ACCESS_VIOLATION: u32 = 0xC000_0005;
const STATUS_STACK_BUFFER_OVERRUN: u32 = 0xC000_0409;
const STATUS_FAIL_FAST: u32 = 0xC000_0602;
const STATUS_NO_MEMORY: u32 = 0xC000_0017;
const STATUS_DLL_NOT_FOUND: u32 = 0xC000_0135;
const STATUS_ENTRYPOINT_NOT_FOUND: u32 = 0xC000_0139;
const STATUS_DLL_INIT_FAILED: u32 = 0xC000_0142;
const STATUS_CXX_EXCEPTION: u32 = 0xE06D_7363;

fn exit_code(outcome: &str) -> Option<u32> {
    outcome
        .strip_prefix("exited:")
        .and_then(|c| c.parse::<i64>().ok())
        .map(|c| c as u32)
}

/// The class of a fatal exception, by code and faulting module.
fn classify_site(site: &ExceptionSite, crt_mismatch: bool) -> Classification {
    let storage = is_storage_module(&site.module);
    let stage = if storage {
        Some("probe_storage_init")
    } else if is_graphics_module(&site.module) {
        Some("probe_d3d12_init")
    } else {
        None
    };
    let detail = format!(
        "second-chance 0x{:08X} at {}+0x{:X}",
        site.code, site.module, site.offset
    );
    let code = match site.code {
        STATUS_STACK_BUFFER_OVERRUN if storage => STORAGE_FAILURE,
        STATUS_STACK_BUFFER_OVERRUN => STACK_BUFFER_OVERRUN,
        STATUS_FAIL_FAST if storage => STORAGE_FAILURE,
        STATUS_FAIL_FAST => FAIL_FAST,
        STATUS_NO_MEMORY => MEMORY_FAILURE,
        STATUS_ACCESS_VIOLATION if storage => STORAGE_FAILURE,
        STATUS_ACCESS_VIOLATION if is_graphics_module(&site.module) => D3D12_DEVICE_FAILURE,
        STATUS_ACCESS_VIOLATION if crt_mismatch && is_crt_module(&site.module) => CRT_ABI_MISMATCH,
        STATUS_ACCESS_VIOLATION => ACCESS_VIOLATION,
        STATUS_CXX_EXCEPTION => RUNTIME_SERVICE_FAILURE,
        _ => FAIL_FAST,
    };
    let underlying_stage = match code {
        STACK_BUFFER_OVERRUN | FAIL_FAST | ACCESS_VIOLATION => stage,
        _ => stage.or(Some("probe_failure")),
    };
    Classification {
        code,
        underlying_stage,
        detail,
    }
}

pub fn classify(e: &Evidence) -> Classification {
    if e.outcome == "cancelled" {
        return Classification {
            code: CANCELLED,
            underlying_stage: None,
            detail: "Ctrl+C".into(),
        };
    }
    if let Some(code) = e.outcome.strip_prefix("spawn-error:") {
        let code_value: u32 = code.parse().unwrap_or(0);
        let class = match code_value {
            126 | 2 => MISSING_MODULE,
            _ => RUNTIME_SERVICE_FAILURE,
        };
        return Classification {
            code: class,
            underlying_stage: Some("probe_process_start"),
            detail: e.outcome.into(),
        };
    }
    // A fatal exception decides first: it is the most specific evidence.
    if let Some(site) = e
        .exceptions
        .iter()
        .filter_map(|l| parse_exception(l))
        .rfind(|s| s.second_chance)
    {
        return classify_site(&site, e.crt_mismatch);
    }
    match exit_code(e.outcome) {
        Some(STATUS_DLL_NOT_FOUND) => {
            return Classification {
                code: MISSING_MODULE,
                underlying_stage: Some("probe_process_start"),
                detail: e.outcome.into(),
            }
        }
        Some(STATUS_ENTRYPOINT_NOT_FOUND) | Some(STATUS_DLL_INIT_FAILED) => {
            return Classification {
                code: SHIM_LOAD_FAILURE,
                underlying_stage: Some("probe_console_modules"),
                detail: e.outcome.into(),
            }
        }
        Some(STATUS_STACK_BUFFER_OVERRUN) => {
            let storage = e
                .journal
                .iter()
                .any(|(m, _)| m.eq_ignore_ascii_case("XCRDAPI"));
            return Classification {
                code: if storage {
                    STORAGE_FAILURE
                } else {
                    STACK_BUFFER_OVERRUN
                },
                underlying_stage: storage.then_some("probe_storage_init"),
                detail: e.outcome.into(),
            };
        }
        Some(STATUS_FAIL_FAST) => {
            return Classification {
                code: FAIL_FAST,
                underlying_stage: None,
                detail: e.outcome.into(),
            }
        }
        _ => {}
    }
    if e.debug_strings
        .iter()
        .any(|s| s.contains("Removing Device"))
    {
        return Classification {
            code: D3D12_DEVICE_FAILURE,
            underlying_stage: Some("probe_d3d12_init"),
            detail: "D3D12: Removing Device.".into(),
        };
    }
    let dstorage_invalid_arg = e
        .debug_strings
        .iter()
        .any(|s| s.to_ascii_lowercase().contains("dstorage") && s.contains("80070057"));
    let refusals: Vec<&String> = e
        .journal_text
        .iter()
        .filter(|t| t.contains("classification="))
        .collect();
    if dstorage_invalid_arg {
        return Classification {
            code: STORAGE_FAILURE,
            underlying_stage: Some("probe_storage_init"),
            detail: "dstoragecore 0x80070057".into(),
        };
    }
    if e.frame_confirmed {
        return Classification {
            code: FIRST_FRAME_CONFIRMED,
            underlying_stage: None,
            detail: "all first-frame criteria confirmed".into(),
        };
    }
    if let Some(first) = refusals.first() {
        let code = if first.contains("classification=unsupported_platform_feature") {
            UNSUPPORTED_PLATFORM_FEATURE
        } else {
            STORAGE_FAILURE
        };
        return Classification {
            code,
            underlying_stage: Some("probe_storage_init"),
            detail: (*first).clone(),
        };
    }
    if e.crt_mismatch {
        return Classification {
            code: CRT_ABI_MISMATCH,
            underlying_stage: Some("probe_console_modules"),
            detail: "CRT audit found missing exports".into(),
        };
    }
    let has = |needle: &str| {
        e.journal
            .iter()
            .any(|(m, f)| (m.clone() + f).to_ascii_lowercase().contains(needle))
    };
    let code = if !has("d3d12") {
        RUNTIME_SERVICE_FAILURE
    } else if !has("swapchain") && !has("swap-chain") {
        SWAP_CHAIN_FAILURE
    } else if !has("present") {
        PRESENT_FAILURE
    } else if e.outcome == "timeout-killed" {
        FIRST_FRAME_FAILURE
    } else {
        SCENE_FAILURE
    };
    Classification {
        code,
        underlying_stage: None,
        detail: e.outcome.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exceptions(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn vocabulary_is_complete_and_distinct() {
        assert_eq!(ALL.len(), 19);
        for (i, a) in ALL.iter().enumerate() {
            assert!(a
                .chars()
                .all(|c| c.is_ascii_lowercase() || c == '_' || c.is_ascii_digit()));
            assert!(!ALL[i + 1..].contains(a));
        }
    }

    #[test]
    fn parses_debugger_lines() {
        let s = parse_exception(
            "exception second-chance 0xC0000409 at dstoragecore.dll+0x1A2B · tid 5",
        )
        .unwrap();
        assert!(s.second_chance);
        assert_eq!(s.code, 0xC000_0409);
        assert_eq!(s.module, "dstoragecore.dll");
        assert_eq!(s.offset, 0x1A2B);
    }

    #[test]
    fn dstorage_overrun_is_a_storage_failure_not_access_violation() {
        let ex =
            exceptions(&["exception second-chance 0xC0000409 at dstoragecore.dll+0x10 · tid 1"]);
        let c = classify(&Evidence {
            outcome: "exited:-1073740791",
            exceptions: &ex,
            ..Default::default()
        });
        assert_eq!(c.code, STORAGE_FAILURE);
        assert_eq!(c.underlying_stage, Some("probe_storage_init"));
        let ex =
            exceptions(&["exception second-chance 0xC0000005 at dstoragecore.dll+0x10 · tid 1"]);
        assert_eq!(
            classify(&Evidence {
                exceptions: &ex,
                ..Default::default()
            })
            .code,
            STORAGE_FAILURE
        );
    }

    #[test]
    fn overrun_and_fail_fast_elsewhere_keep_their_own_class() {
        let ex = exceptions(&["exception second-chance 0xC0000409 at game.exe+0x10 · tid 1"]);
        assert_eq!(
            classify(&Evidence {
                exceptions: &ex,
                ..Default::default()
            })
            .code,
            STACK_BUFFER_OVERRUN
        );
        let ex = exceptions(&["exception second-chance 0xC0000602 at ntdll.dll+0x10 · tid 1"]);
        assert_eq!(
            classify(&Evidence {
                exceptions: &ex,
                ..Default::default()
            })
            .code,
            FAIL_FAST
        );
        let ex = exceptions(&["exception second-chance 0xC0000005 at game.exe+0x10 · tid 1"]);
        assert_eq!(
            classify(&Evidence {
                exceptions: &ex,
                ..Default::default()
            })
            .code,
            ACCESS_VIOLATION
        );
        let ex = exceptions(&["exception second-chance 0xC0000409 at nvwgf2umx.dll+0x10 · tid 1"]);
        assert_eq!(
            classify(&Evidence {
                exceptions: &ex,
                ..Default::default()
            })
            .code,
            STACK_BUFFER_OVERRUN
        );
    }

    #[test]
    fn first_chance_alone_is_not_fatal() {
        let ex = exceptions(&["exception first-chance 0xC0000005 at game.exe+0x10 · tid 1"]);
        let c = classify(&Evidence {
            outcome: "timeout-killed",
            exceptions: &ex,
            ..Default::default()
        });
        assert_ne!(c.code, ACCESS_VIOLATION);
    }

    #[test]
    fn invalid_argument_in_dstorage_and_refusals_are_storage_classes() {
        let s = vec!["dstoragecore.dll!0x1 LogHr 80070057".to_string()];
        assert_eq!(
            classify(&Evidence {
                outcome: "timeout-killed",
                debug_strings: &s,
                ..Default::default()
            })
            .code,
            STORAGE_FAILURE
        );
        let t = vec![
            "classification=unsupported_platform_feature reason=destination_physical_pages"
                .to_string(),
        ];
        let c = classify(&Evidence {
            outcome: "timeout-killed",
            journal_text: &t,
            ..Default::default()
        });
        assert_eq!(c.code, UNSUPPORTED_PLATFORM_FEATURE);
    }

    #[test]
    fn missing_frames_name_the_missing_stage() {
        let j = vec![("d3d12_xs".to_string(), "device[8]".to_string())];
        let c = classify(&Evidence {
            outcome: "timeout-killed",
            journal: &j,
            ..Default::default()
        });
        assert_eq!(c.code, SWAP_CHAIN_FAILURE);
        let c = classify(&Evidence {
            outcome: "timeout-killed",
            ..Default::default()
        });
        assert_eq!(c.code, RUNTIME_SERVICE_FAILURE);
        let c = classify(&Evidence {
            outcome: "timeout-killed",
            frame_confirmed: true,
            ..Default::default()
        });
        assert_eq!(c.code, FIRST_FRAME_CONFIRMED);
    }

    #[test]
    fn device_removal_and_loader_failures() {
        let s = vec!["D3D12: Removing Device.".to_string()];
        assert_eq!(
            classify(&Evidence {
                debug_strings: &s,
                ..Default::default()
            })
            .code,
            D3D12_DEVICE_FAILURE
        );
        assert_eq!(
            classify(&Evidence {
                outcome: "spawn-error:126",
                ..Default::default()
            })
            .code,
            MISSING_MODULE
        );
        assert_eq!(
            classify(&Evidence {
                outcome: "exited:-1073741502",
                ..Default::default()
            })
            .code,
            SHIM_LOAD_FAILURE
        );
    }
}
