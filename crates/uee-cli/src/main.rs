//! `uee` — developer CLI for the Unified Execution Engine.
//!
//!   uee version
//!   uee selftest                               deterministic in-process checks, JSON report
//!   uee pe-check <file>                        read-only PE32+ inspection, JSON report
//!   uee gate <dir> [--profile <id>]            package gate status (8 states)
//!   uee launch --package <dir> [--profile <id>] [--timeout-ms N] [--log-dir DIR]
//!                                              gate → isolated child execution → JSON log
//!   uee make-fixture <dir> [--variant ok|crash|hang|unsupported|wx]
//!   uee exec-child <file>                      (internal) executes an already-gated image
//!
//! Exit codes: 0 ok, 2 usage, 10..17 = UeeError classes (see uee-core).

#[cfg(windows)]
mod gpu_cmd;
mod json;
#[cfg(windows)]
mod window_cmd;

use json::js;
use package_gate::{check_with, profile, sha256, AuthPolicy, GateStatus, Profile, PROFILES};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uee_core::{Lifecycle, Stage, UeeError, UEE_VERSION};
use uee_exec::CapabilityTable;
use uee_pe::exec_fixture::{self, ExecVariant};
use uee_pe::map::{bind_imports, MappedImage, TableResolver};
use uee_pe::{synth, Pe};

const GIT_COMMIT: &str = env!("UEE_GIT_COMMIT");

fn fail(e: UeeError) -> ExitCode {
    println!(
        "{{\"ok\":false,\"error\":{},\"detail\":{}}}",
        js(e.code()),
        js(e.detail())
    );
    ExitCode::from(e.exit_code() as u8)
}

fn usage() -> ExitCode {
    eprintln!("usage: uee <version|selftest|pe-check FILE|gate DIR [--profile ID]|launch --package DIR [--profile ID] [--timeout-ms N] [--log-dir DIR]|make-fixture DIR [--variant V]>");
    #[cfg(windows)]
    eprintln!("GPU commands: gpu-proof | gpu-bench | window-proof [--keyboard] [--log-dir DIR]");
    eprintln!(
        "profiles: {}",
        PROFILES.iter().map(|p| p.id).collect::<Vec<_>>().join(", ")
    );
    ExitCode::from(2)
}

fn opt<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

/// Refuse to inspect files that sit inside a package of a blocked profile.
fn guard_blocked(file: &Path) -> Result<(), UeeError> {
    let dir = file.parent().unwrap_or(Path::new("."));
    for p in PROFILES {
        if let AuthPolicy::Blocked(_) = p.auth {
            if dir.join(p.entry).is_file() {
                return Err(UeeError::NotAuthorized(format!(
                    "{} is inside a '{}' package folder; inspection of unauthorized title content is disabled",
                    file.display(),
                    p.id
                )));
            }
        }
    }
    Ok(())
}

fn pe_report(bytes: &[u8]) -> Result<String, UeeError> {
    let pe = Pe::parse(bytes)?;
    let imps = pe.imports()?;
    let exps = pe.exports()?;
    let tls = pe.tls()?;
    let mut dlls: Vec<String> = imps.iter().map(|i| i.dll.to_ascii_lowercase()).collect();
    dlls.sort();
    dlls.dedup();
    let by_ord = imps
        .iter()
        .filter(|i| matches!(i.kind, uee_pe::ImportKind::ByOrdinal(_)))
        .count();
    let mut m = MappedImage::map(&pe)?;
    let alt = if pe.image_base == 0x7ff0_0000_0000 {
        0x7fe0_0000_0000
    } else {
        0x7ff0_0000_0000
    };
    let reloc = match m.relocate(alt) {
        Ok(s) => format!(
            "{{\"ok\":true,\"blocks\":{},\"dir64\":{},\"highlow\":{},\"absolute\":{}}}",
            s.blocks, s.dir64, s.highlow, s.absolute
        ),
        Err(e) => json::err(&e),
    };
    let secs: Vec<String> = pe
        .sections
        .iter()
        .map(|s| {
            format!(
                "{{\"name\":{},\"va\":{},\"vsize\":{},\"raw\":{},\"ch\":{}}}",
                js(&s.name),
                s.virtual_address,
                s.virtual_size,
                s.raw_size,
                s.characteristics
            )
        })
        .collect();
    let tls_s = match tls {
        None => "null".to_string(),
        Some(t) => format!(
            "{{\"callbacks\":{},\"zero_fill\":{}}}",
            t.callback_rvas.len(),
            t.zero_fill
        ),
    };
    let preflight = match uee_exec::preflight(&pe, &CapabilityTable::default()) {
        Ok(()) => "{\"ok\":true}".to_string(),
        Err(e) => json::err(&e),
    };
    Ok(format!(
        "{{\"ok\":true,\"sha256\":{},\"size\":{},\"machine\":\"0x{:04x}\",\"image_base\":\"0x{:x}\",\"size_of_image\":{},\"entry_rva\":\"0x{:x}\",\"dll\":{},\"sections\":[{}],\"import_dlls\":{},\"imports\":{},\"imports_by_name\":{},\"imports_by_ordinal\":{},\"exports\":{},\"tls\":{},\"relocate_test\":{},\"exec_preflight\":{}}}",
        js(&sha256::digest_hex(bytes)),
        bytes.len(),
        pe.machine,
        pe.image_base,
        pe.size_of_image,
        pe.entry_rva,
        pe.characteristics & uee_pe::FILE_DLL != 0,
        secs.join(","),
        dlls.len(),
        imps.len(),
        imps.len() - by_ord,
        by_ord,
        exps.len(),
        tls_s,
        reloc,
        preflight
    ))
}

fn selftest() -> ExitCode {
    type Check = Box<dyn Fn() -> Result<(), String>>;
    let s = |e: UeeError| e.to_string();
    let checks: Vec<(&str, Check)> = vec![
        (
            "sha256.nist_abc",
            Box::new(|| {
                let h = sha256::digest_hex(b"abc");
                (h == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
                    .then_some(())
                    .ok_or(h)
            }),
        ),
        (
            "sha256.nist_empty",
            Box::new(|| {
                let h = sha256::digest_hex(b"");
                (h == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
                    .then_some(())
                    .ok_or(h)
            }),
        ),
        (
            "pe.synth_parse",
            Box::new(move || {
                let img = synth::build();
                let n = Pe::parse(&img).map_err(s)?.imports().map_err(s)?.len();
                (n == 3).then_some(()).ok_or(format!("imports={n}"))
            }),
        ),
        (
            "pe.synth_relocate",
            Box::new(move || {
                let img = synth::build();
                let mut m = MappedImage::map(&Pe::parse(&img).map_err(s)?).map_err(s)?;
                m.relocate(0x7ff6_0000_0000).map_err(s)?;
                let v = m.read_u64(0x1010).map_err(s)?;
                (v == 0x7ff6_0000_2000)
                    .then_some(())
                    .ok_or(format!("0x{v:x}"))
            }),
        ),
        (
            "pe.synth_bind_missing_is_reported",
            Box::new(move || {
                let img = synth::build();
                let pe = Pe::parse(&img).map_err(s)?;
                let imps = pe.imports().map_err(s)?;
                let mut m = MappedImage::map(&pe).map_err(s)?;
                let rep = bind_imports(&mut m, &imps, &TableResolver::default());
                (rep.bound == 0
                    && rep.failures.len() == 3
                    && rep
                        .failures
                        .iter()
                        .all(|f| f.1.code() == "MISSING_CAPABILITY"))
                .then_some(())
                .ok_or(format!(
                    "bound={} failures={}",
                    rep.bound,
                    rep.failures.len()
                ))
            }),
        ),
        (
            "pe.rejects_pe32",
            Box::new(|| {
                let mut img = synth::build();
                img[0x98] = 0x0b;
                img[0x99] = 0x01;
                match Pe::parse(&img) {
                    Err(e) if e.code() == "INVALID_ABI" => Ok(()),
                    other => Err(format!("{:?}", other.err())),
                }
            }),
        ),
        (
            "pe.self_exe_parse",
            Box::new(|| {
                let b = std::fs::read(std::env::current_exe().map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
                pe_report(&b).map(|_| ()).map_err(|e| e.to_string())
            }),
        ),
        (
            "lifecycle.skip_rejected",
            Box::new(|| {
                let mut l = Lifecycle::new();
                l.advance(Stage::Executing, "x")
                    .is_err()
                    .then_some(())
                    .ok_or("accepted skip".into())
            }),
        ),
        (
            "gate.target_profile_blocked",
            Box::new(|| {
                matches!(package_gate::PROFILE_GTA6.auth, AuthPolicy::Blocked(_))
                    .then_some(())
                    .ok_or("not blocked".into())
            }),
        ),
        (
            "exec.fixture_entry_to_exit",
            Box::new(move || {
                let img = exec_fixture::build(ExecVariant::Ok);
                let mut l = Lifecycle::new();
                l.advance(Stage::Selected, "selftest").map_err(s)?;
                l.advance(Stage::Validated, "selftest").map_err(s)?;
                let r = uee_exec::execute(&img, &CapabilityTable::default(), &mut l).map_err(s)?;
                let want = std::process::id() as u64 + exec_fixture::DATA_VALUE + 1;
                (r.entry_result == want)
                    .then_some(())
                    .ok_or(format!("got 0x{:x} want 0x{want:x}", r.entry_result))
            }),
        ),
    ];
    let mut pass = 0;
    let mut items = Vec::new();
    for (n, c) in &checks {
        match c() {
            Ok(()) => {
                pass += 1;
                items.push(format!("{{\"name\":{},\"pass\":true}}", js(n)));
            }
            Err(e) => items.push(format!(
                "{{\"name\":{},\"pass\":false,\"detail\":{}}}",
                js(n),
                js(&e)
            )),
        }
    }
    println!(
        "{{\"uee_version\":{},\"commit\":{},\"pass\":{},\"total\":{},\"results\":[{}]}}",
        js(UEE_VERSION),
        js(GIT_COMMIT),
        pass,
        checks.len(),
        items.join(",")
    );
    if pass == checks.len() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn exec_capability(bytes: &[u8]) -> Result<(), UeeError> {
    let pe = Pe::parse(bytes)?;
    uee_exec::preflight(&pe, &CapabilityTable::default())
}

fn gate_json(dir: &Path, p: &Profile, s: &GateStatus) -> String {
    format!(
        "{{\"profile\":{},\"dir\":{},\"status\":{},\"label_ru\":{},\"label_en\":{},\"detail\":{},\"launchable\":{},\"warning_ru\":{},\"warning_en\":{}}}",
        js(p.id),
        js(&dir.display().to_string()),
        js(s.id()),
        js(s.label_ru()),
        js(s.label_en()),
        js(&s.detail()),
        s.launchable(),
        p.warning_ru.map(js).unwrap_or_else(|| "null".into()),
        p.warning_en.map(js).unwrap_or_else(|| "null".into())
    )
}

// Child side: the package was gated by the parent; execute and print one JSON line.
#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn SetErrorMode(mode: u32) -> u32;
}

fn exec_child(file: &Path) -> ExitCode {
    // No WER/GP-fault dialog for guest crashes: the parent classifies the NTSTATUS.
    #[cfg(windows)]
    unsafe {
        SetErrorMode(0x0001 | 0x0002 | 0x8000);
    }
    let bytes = match std::fs::read(file) {
        Ok(b) => b,
        Err(e) => return fail(UeeError::ResourceUnavailable(e.to_string())),
    };
    let mut l = Lifecycle::new();
    let _ = l.advance(Stage::Selected, "child");
    let _ = l.advance(Stage::Validated, "gated by parent");
    let r = uee_exec::execute(&bytes, &CapabilityTable::default(), &mut l);
    let trace = json::trace(&l);
    match r {
        Ok(r) => {
            println!(
                "{{\"ok\":true,\"pid\":{},\"preferred_base\":\"0x{:x}\",\"actual_base\":\"0x{:x}\",\"relocations\":{},\"imports_bound\":{},\"tls_attach\":{},\"tls_detach\":{},\"entry_result\":{},\"trace\":{}}}",
                std::process::id(),
                r.preferred_base,
                r.actual_base,
                r.relocations_applied,
                r.imports_bound,
                r.tls_attach_callbacks,
                r.tls_detach_callbacks,
                r.entry_result,
                trace
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!(
                "{{\"ok\":false,\"error\":{},\"detail\":{},\"trace\":{}}}",
                js(e.code()),
                js(e.detail()),
                trace
            );
            ExitCode::from(e.exit_code() as u8)
        }
    }
}

fn ntstatus_name(code: u32) -> &'static str {
    match code {
        0xC000_0005 => "STATUS_ACCESS_VIOLATION",
        0xC000_001D => "STATUS_ILLEGAL_INSTRUCTION",
        0xC000_0096 => "STATUS_PRIVILEGED_INSTRUCTION",
        0xC000_00FD => "STATUS_STACK_OVERFLOW",
        0xC000_0409 => "STATUS_STACK_BUFFER_OVERRUN",
        0x8000_0003 => "STATUS_BREAKPOINT",
        _ => "UNKNOWN_NTSTATUS",
    }
}

fn launch(args: &[String]) -> ExitCode {
    let Some(pkg) = opt(args, "--package") else {
        return usage();
    };
    let Some(p) = profile(opt(args, "--profile").unwrap_or("uee-fixture")) else {
        return usage();
    };
    let timeout = Duration::from_millis(
        opt(args, "--timeout-ms")
            .and_then(|s| s.parse().ok())
            .unwrap_or(10_000),
    );
    let log_dir = PathBuf::from(opt(args, "--log-dir").unwrap_or("work/logs"));
    let dir = PathBuf::from(pkg);
    let started = Instant::now();
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);

    let mut l = Lifecycle::new();
    let _ = l.advance(Stage::Selected, format!("profile {}", p.id));
    let gate = check_with(&dir, p, &exec_capability);
    let mut child_json = "null".to_string();
    let outcome: Result<(), UeeError>;

    if let Some(e) = gate.to_error() {
        outcome = Err(l.fail(e));
    } else if !gate.launchable() {
        outcome = Err(l.fail(UeeError::InvalidState(format!(
            "gate state {} is not launchable",
            gate.id()
        ))));
    } else {
        let _ = l.advance(Stage::Validated, gate.id());
        let exe = std::env::current_exe().unwrap_or_default();
        match Command::new(&exe)
            .arg("exec-child")
            .arg(dir.join(p.entry))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Err(e) => {
                outcome = Err(l.fail(UeeError::ResourceUnavailable(format!("spawn child: {e}"))))
            }
            Ok(mut child) => {
                let deadline = Instant::now() + timeout;
                let status = loop {
                    match child.try_wait() {
                        Ok(Some(s)) => break Some(s),
                        Ok(None) if Instant::now() >= deadline => {
                            let _ = child.kill();
                            let _ = child.wait();
                            break None;
                        }
                        Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                        Err(_) => break None,
                    }
                };
                let mut out = String::new();
                if let Some(mut so) = child.stdout.take() {
                    use std::io::Read;
                    let _ = so.read_to_string(&mut out);
                }
                let line = out.lines().rev().find(|l| l.starts_with('{')).unwrap_or("");
                if !line.is_empty() {
                    child_json = line.to_string();
                }
                outcome = match status {
                    None => Err(UeeError::GuestFault(format!(
                        "guest exceeded {} ms and was terminated",
                        timeout.as_millis()
                    ))),
                    Some(s) if s.success() => Ok(()),
                    Some(s) => {
                        let code = s.code().unwrap_or(-1) as u32;
                        if code >= 0xC000_0000 || code == 0x8000_0003 {
                            Err(UeeError::GuestFault(format!(
                                "guest process terminated with 0x{code:08X} {}",
                                ntstatus_name(code)
                            )))
                        } else if line.is_empty() {
                            Err(UeeError::GuestFault(format!(
                                "child exit {code} without report"
                            )))
                        } else {
                            Err(UeeError::MissingCapability(format!(
                                "child reported failure (exit {code}); see child.trace"
                            )))
                        }
                    }
                };
                match &outcome {
                    Ok(()) => {
                        let _ = l.advance(
                            Stage::Shutdown,
                            "child completed entry→exit; see child.trace",
                        );
                    }
                    Err(e) => {
                        l.fail(e.clone());
                    }
                }
            }
        }
    }

    let self_hash = std::env::current_exe()
        .ok()
        .and_then(|p| sha256::file_hex(&p).ok())
        .unwrap_or_default();
    let pkg_hash = if gate.launchable() {
        sha256::file_hex(&dir.join(p.entry)).unwrap_or_default()
    } else {
        String::new()
    };
    let report = format!(
        "{{\"tool\":\"uee\",\"uee_version\":{},\"commit\":{},\"uee_sha256\":{},\"timestamp_unix_ms\":{},\"elapsed_ms\":{},\"package_entry_sha256\":{},\"gate\":{},\"outcome\":{},\"trace\":{},\"child\":{}}}",
        js(UEE_VERSION),
        js(GIT_COMMIT),
        js(&self_hash),
        ts,
        started.elapsed().as_millis(),
        js(&pkg_hash),
        gate_json(&dir, p, &gate),
        match &outcome {
            Ok(()) => "{\"ok\":true}".to_string(),
            Err(e) => json::err(e),
        },
        json::trace(&l),
        child_json
    );
    let log_path = log_dir.join(format!("launch-{ts}.json"));
    let logged = std::fs::create_dir_all(&log_dir)
        .and_then(|_| std::fs::write(&log_path, &report))
        .is_ok();
    println!("{report}");
    eprintln!(
        "[uee] log: {}",
        if logged {
            log_path.display().to_string()
        } else {
            "NOT WRITTEN".into()
        }
    );
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => ExitCode::from(e.exit_code() as u8),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("version") => {
            println!("XBOX-Inspector UEE {UEE_VERSION} ({GIT_COMMIT})");
            ExitCode::SUCCESS
        }
        Some("selftest") => selftest(),
        Some("make-fixture") => {
            let Some(d) = args.get(1) else { return usage() };
            let v = match opt(&args, "--variant").unwrap_or("ok") {
                "ok" => ExecVariant::Ok,
                "crash" => ExecVariant::Crash,
                "hang" => ExecVariant::Hang,
                "unsupported" => ExecVariant::UnsupportedImport,
                "wx" => ExecVariant::WritableCode,
                _ => return usage(),
            };
            let dir = PathBuf::from(d);
            let img = exec_fixture::build(v);
            let h = sha256::digest_hex(&img);
            let r = std::fs::create_dir_all(&dir)
                .and_then(|_| std::fs::write(dir.join("fixture.dll"), &img))
                .and_then(|_| {
                    std::fs::write(
                        dir.join("uee-fixture.sha256"),
                        format!("{h}  fixture.dll\n"),
                    )
                });
            match r {
                Ok(()) => {
                    println!(
                        "{{\"ok\":true,\"dir\":{},\"variant\":{},\"sha256\":{}}}",
                        js(d),
                        js(&format!("{v:?}")),
                        js(&h)
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => fail(UeeError::ResourceUnavailable(e.to_string())),
            }
        }
        Some("pe-check") => {
            let Some(f) = args.get(1) else { return usage() };
            let path = PathBuf::from(f);
            if let Err(e) = guard_blocked(&path) {
                return fail(e);
            }
            match std::fs::read(&path)
                .map_err(|e| UeeError::ResourceUnavailable(format!("{f}: {e}")))
                .and_then(|b| pe_report(&b))
            {
                Ok(j) => {
                    println!("{j}");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        Some("gate") => {
            let Some(d) = args.get(1) else { return usage() };
            let Some(p) = profile(opt(&args, "--profile").unwrap_or("uee-fixture")) else {
                return usage();
            };
            let dir = PathBuf::from(d);
            let s = check_with(&dir, p, &exec_capability);
            println!("{}", gate_json(&dir, p, &s));
            match s.to_error() {
                Some(e) => ExitCode::from(e.exit_code() as u8),
                None => ExitCode::SUCCESS,
            }
        }
        #[cfg(windows)]
        Some("gpu-proof") => gpu_cmd::proof(&args[1..]),
        #[cfg(windows)]
        Some("gpu-bench") => gpu_cmd::bench(&args[1..]),
        #[cfg(windows)]
        Some("window-proof") => window_cmd::proof(&args[1..]),
        Some("launch") => launch(&args[1..]),
        Some("exec-child") => match args.get(1) {
            Some(f) => exec_child(Path::new(f)),
            None => usage(),
        },
        _ => usage(),
    }
}
