//! End-to-end tests of `uee launch` through the real binary (child-process isolation).

use std::path::PathBuf;
use std::process::Command;

fn uee() -> Command {
    Command::new(env!("CARGO_BIN_EXE_uee"))
}

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("uee-launch-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn fixture(tag: &str, variant: &str) -> PathBuf {
    let d = tmp(tag);
    let st = uee()
        .args(["make-fixture", d.to_str().unwrap(), "--variant", variant])
        .status()
        .unwrap();
    assert!(st.success());
    d
}

fn launch(dir: &PathBuf, extra: &[&str]) -> (i32, String) {
    let logs = dir.join("logs");
    let out = uee()
        .args([
            "launch",
            "--package",
            dir.to_str().unwrap(),
            "--log-dir",
            logs.to_str().unwrap(),
        ])
        .args(extra)
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout).to_string();
    // A log file must exist for every launch, success or failure.
    let n = std::fs::read_dir(&logs).map(|r| r.count()).unwrap_or(0);
    assert_eq!(n, 1, "launch log missing");
    (out.status.code().unwrap_or(-1), s)
}

#[test]
fn ok_fixture_runs_entry_to_exit_in_child() {
    let d = fixture("ok", "ok");
    let (code, out) = launch(&d, &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("\"status\":\"READY_FOR_AUTHORIZED_TEST\""));
    assert!(out.contains("\"tls_attach\":1"));
    assert!(out.contains("\"to\":\"Executing\""));
    // entry_result = child pid + 0x1234 + 1 — verify against the reported pid.
    let num = |key: &str| -> u64 {
        let i = out.find(key).unwrap() + key.len();
        out[i..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse()
            .unwrap()
    };
    assert_eq!(num("\"entry_result\":"), num("\"pid\":") + 0x1234 + 1);
}

#[test]
fn crash_is_isolated_and_classified() {
    let d = fixture("crash", "crash");
    let (code, out) = launch(&d, &[]);
    assert_eq!(code, 17, "{out}");
    assert!(out.contains("STATUS_ACCESS_VIOLATION"), "{out}");
}

#[test]
fn hang_is_terminated_by_timeout() {
    let d = fixture("hang", "hang");
    let t = std::time::Instant::now();
    let (code, out) = launch(&d, &["--timeout-ms", "700"]);
    assert_eq!(code, 17, "{out}");
    assert!(out.contains("exceeded 700 ms"));
    assert!(t.elapsed().as_secs() < 10);
}

#[test]
fn gdk_import_is_missing_capability_before_execution() {
    let d = fixture("unsup", "unsupported");
    let (code, out) = launch(&d, &[]);
    assert_eq!(code, 12, "{out}");
    assert!(out.contains("xgameruntime.dll!XGameRuntimeInitialize"));
    assert!(out.contains("\"child\":null"), "child must not be spawned");
}

#[test]
fn wx_fixture_is_unsupported_format() {
    let d = fixture("wx", "wx");
    let (code, out) = launch(&d, &[]);
    assert_eq!(code, 11, "{out}");
    assert!(out.contains("UNSUPPORTED_FORMAT"));
}

#[test]
fn tampered_fixture_is_blocked() {
    let d = fixture("tamper", "ok");
    let f = d.join("fixture.dll");
    let mut b = std::fs::read(&f).unwrap();
    b[0x400] ^= 0xff;
    std::fs::write(&f, b).unwrap();
    let (code, out) = launch(&d, &[]);
    assert_eq!(code, 14, "{out}");
    assert!(out.contains("integrity mismatch"));
}

#[test]
fn target_profile_with_placeholders_is_blocked_and_not_spawned() {
    let d = tmp("target");
    std::fs::create_dir_all(&d).unwrap();
    for f in [
        "game_scarlett_master.exe",
        "appxmanifest.xml",
        "MicrosoftGame.Config",
    ] {
        std::fs::write(d.join(f), b"placeholder, not a game").unwrap();
    }
    let (code, out) = launch(&d, &["--profile", "gta6-xbox-series"]);
    assert_eq!(code, 14, "{out}");
    assert!(out.contains("BLOCKED_AUTHORIZATION"));
    assert!(out.contains("\"child\":null"));
}
