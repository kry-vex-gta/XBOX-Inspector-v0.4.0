//! Static self-checks of the delivered binary. None of these commands starts
//! a process, opens a window or launches the package's executable.
//!
//! * `abi-selftest`     — DirectStorage layouts and adapter verdicts;
//! * `staging-selftest` — package detection, entry resolution, shim copy
//!   verification and locked-destination handling on throw-away fixtures;
//! * `static-audit`     — everything a launch would rely on, checked without
//!   launching, written to `work\static-audit.json`.

use std::fs;
use std::path::{Path, PathBuf};

use crate::frames::{self, FrameEvidence, FramePolicy};
use crate::launch;
use crate::launch_profile::ModuleProfile;

/// `abi-selftest`: exit 0 when every check passes.
pub fn abi_selftest() -> i32 {
    let checks = xbs_dstorage_abi::selftest();
    let failed = checks.iter().filter(|c| !c.passed).count();
    for c in &checks {
        println!("{} {}", if c.passed { "PASS" } else { "FAIL" }, c.name);
    }
    println!("abi-selftest: {} checks, {failed} failed", checks.len());
    i32::from(failed != 0)
}

struct Outcome {
    name: &'static str,
    passed: bool,
    detail: String,
}

fn fixture_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "xbs-staging-selftest-{}-{nanos}-{tag}",
        std::process::id()
    ))
}

const FIXTURE_MANIFEST: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Package><Identity Name="Xbs.Fixture" Version="1.0.0.0" Publisher="CN=Fixture"/>
<Applications><Application Id="App" Executable="fixture_entry.exe"/></Applications></Package>"#;

fn staging_checks() -> Vec<Outcome> {
    let mut out = Vec::new();
    let mut push = |name, passed, detail: String| {
        out.push(Outcome {
            name,
            passed,
            detail,
        })
    };

    // Missing root.
    let missing = fixture_dir("missing");
    push(
        "missing_root_rejected",
        launch::detect(&missing).is_none(),
        missing.display().to_string(),
    );

    // A random folder without a package declaration.
    let random = fixture_dir("random");
    let _ = fs::create_dir_all(&random);
    let _ = fs::write(random.join("readme.txt"), b"not a package");
    push(
        "random_folder_rejected",
        launch::detect(&random).is_none(),
        random.display().to_string(),
    );

    // Declared package whose entry executable is missing.
    let no_entry = fixture_dir("no-entry");
    let _ = fs::create_dir_all(&no_entry);
    let _ = fs::write(no_entry.join("appxmanifest.xml"), FIXTURE_MANIFEST);
    push(
        "missing_entry_rejected",
        launch::detect(&no_entry).is_some() && launch::entry_point(&no_entry).is_none(),
        no_entry.display().to_string(),
    );

    // Complete fixture package.
    let ok = fixture_dir("ok");
    let _ = fs::create_dir_all(&ok);
    let _ = fs::write(ok.join("appxmanifest.xml"), FIXTURE_MANIFEST);
    let _ = fs::write(
        ok.join("fixture_entry.exe"),
        b"fixture entry, never executed",
    );
    let entry = launch::entry_point(&ok);
    push(
        "fixture_package_resolved",
        entry
            .as_ref()
            .is_some_and(|(name, path)| name == "fixture_entry.exe" && path.is_file()),
        format!("{entry:?}"),
    );

    // Shim copy: verified when intact, refused when the bytes differ.
    let shim = ok.join("shim.dll");
    let verified = launch::materialize(&shim, b"MZ embedded bytes").is_ok();
    let _ = fs::write(&shim, b"MZ tampered bytes");
    let mismatch = launch::verify_copy(&shim, b"MZ embedded bytes").is_err();
    push("shim_copy_verified", verified, shim.display().to_string());
    push(
        "shim_hash_mismatch_refused",
        mismatch,
        shim.display().to_string(),
    );

    // Fresh run directories are never reused.
    let runs = ok.join("work");
    let _ = fs::create_dir_all(&runs);
    let a = launch::fresh_run_dir(&runs).map(|(_, p)| p);
    let b = launch::fresh_run_dir(&runs).map(|(_, p)| p);
    push(
        "run_directory_unique",
        matches!((&a, &b), (Ok(a), Ok(b)) if a != b),
        format!("{a:?} {b:?}"),
    );

    // A destination held open without sharing cannot be overwritten, and the
    // failed copy leaves the original intact.
    let destination = ok.join("Inspector.exe");
    let _ = fs::write(&destination, b"previous delivery");
    let locked = lock_exclusive(&destination);
    let copy_failed = fs::write(&destination, b"new delivery").is_err();
    drop(locked);
    let intact = fs::read(&destination)
        .map(|b| b == b"previous delivery")
        .unwrap_or(false);
    push(
        "locked_destination_refused_without_partial_write",
        copy_failed && intact,
        destination.display().to_string(),
    );

    for dir in [random, no_entry, ok] {
        let _ = fs::remove_dir_all(dir);
    }
    out
}

#[cfg(windows)]
fn lock_exclusive(path: &Path) -> Option<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .ok()
}

#[cfg(not(windows))]
fn lock_exclusive(_path: &Path) -> Option<fs::File> {
    None
}

/// `staging-selftest`: exit 0 when every fixture scenario behaves.
pub fn staging_selftest() -> i32 {
    let results = staging_checks();
    let failed = results.iter().filter(|r| !r.passed).count();
    for r in &results {
        println!(
            "{} {} ({})",
            if r.passed { "PASS" } else { "FAIL" },
            r.name,
            r.detail
        );
    }
    println!(
        "staging-selftest: {} checks, {failed} failed",
        results.len()
    );
    i32::from(failed != 0)
}

/// `static-audit [package]`: the launch prerequisites, checked statically.
pub fn static_audit(args: &[String]) -> i32 {
    let root = args.first().map(PathBuf::from).or_else(|| {
        std::env::current_dir()
            .ok()
            .and_then(|d| launch::detect(&d))
    });
    let abi = xbs_dstorage_abi::selftest();
    let abi_failed: Vec<&str> = abi.iter().filter(|c| !c.passed).map(|c| c.name).collect();
    let staging = staging_checks();
    let staging_failed: Vec<&str> = staging
        .iter()
        .filter(|r| !r.passed)
        .map(|r| r.name)
        .collect();
    let (policy, ignored_fg) = FramePolicy::from_process_env();
    let pre_launch = FrameEvidence::default();
    let fps = frames::fps(&pre_launch);

    let package = root.as_ref().map(|root| {
        let detected = launch::detect(root).is_some();
        let entry = launch::entry_point(root);
        let gate = package_gate::check(root, &package_gate::PROFILE_GTA6);
        let crt = entry
            .as_ref()
            .and_then(|(_, path)| crate::crt_audit::audit(path, root, None, &[]).ok());
        serde_json::json!({
            "root": root,
            "config_present": root.join("MicrosoftGame.Config").is_file(),
            "manifest_present": root.join("appxmanifest.xml").is_file(),
            "detected": detected,
            "entry": entry.as_ref().map(|(name, _)| name.clone()),
            "entry_sha256": entry.as_ref().and_then(|(_, path)| fs::read(path).ok()).map(|b| xbs_core::hash::sha256_hex(&b)),
            "package_gate": {
                "profile": package_gate::PROFILE_GTA6.id,
                "status": gate.id(),
                "detail": gate.detail(),
                "launchable": gate.launchable(),
                // The `launch` command does not call the gate (see
                // docs/STAGE-3-STATIC-COMPLETION.md, "Package gate").
                "consulted_by_launch": false,
            },
            "crt_audit": crt,
        })
    });

    let profiles: Vec<serde_json::Value> = [
        ModuleProfile::Xmem,
        ModuleProfile::Mandy,
        ModuleProfile::ReVIctory,
        ModuleProfile::Leila,
        ModuleProfile::VictoryAmd,
        ModuleProfile::Unified,
    ]
    .iter()
    .map(|p| {
        serde_json::json!({
            "name": p.name(),
            "source": p.source(),
            "gpu_profile": p.gpu_profile(),
            "components": p.components(),
            // Profiles are data exported to the one child; none spawns.
            "starts_process": false,
        })
    })
    .collect();

    let embedded: Vec<serde_json::Value> = launch::embedded_hashes()
        .iter()
        .map(
            |(name, bytes, sha)| serde_json::json!({ "name": name, "bytes": bytes, "sha256": sha }),
        )
        .collect();

    let report = serde_json::json!({
        "schema": "xbox-inspector-static-audit/1",
        "tool_version": env!("CARGO_PKG_VERSION"),
        "launch_not_executed": true,
        "target_process_not_started": true,
        "window_not_verified": true,
        "device_not_verified": true,
        "swap_chain_not_verified": true,
        "present_not_verified": true,
        "first_frame_not_verified": true,
        "measured_fps": fps.measured_fps,
        "fps_status": fps.fps_status,
        "target_fps": fps.target_fps,
        "present_state": frames::present_state(&pre_launch),
        "frame_policy": policy,
        "frame_generation": policy.frame_generation.report_value(),
        "ignored_frame_generation_variables": ignored_fg,
        "package": package,
        "embedded": embedded,
        "module_profiles": profiles,
        "launch_contract": {
            "inspector_processes": 1,
            "child_processes": 1,
            "child": "the executable declared by MicrosoftGame.Config / appxmanifest.xml",
        },
        "classification_codes": crate::classify::ALL,
        "abi_selftest": { "checks": abi.len(), "failed": abi_failed },
        "staging_selftest": { "checks": staging.len(), "failed": staging_failed },
    });
    let text = serde_json::to_string_pretty(&report).unwrap_or_default();
    let work = crate::pipeline::work_root();
    let _ = fs::create_dir_all(&work);
    let out = work.join("static-audit.json");
    let _ = fs::write(&out, &text);
    println!("{text}");
    println!("static-audit: {}", out.display());
    i32::from(!abi_failed.is_empty() || !staging_failed.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_fixture_scenarios_pass() {
        let failed: Vec<String> = staging_checks()
            .into_iter()
            .filter(|r| !r.passed)
            .map(|r| format!("{}: {}", r.name, r.detail))
            .collect();
        assert!(failed.is_empty(), "{failed:?}");
    }

    #[test]
    fn abi_selftest_is_clean_in_the_app_build() {
        assert!(xbs_dstorage_abi::selftest().iter().all(|c| c.passed));
    }
}
