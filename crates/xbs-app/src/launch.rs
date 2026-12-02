//! Real launch pipeline for an Xbox (Scarlett) package on desktop Windows.
//!
//! One Inspector process starts exactly one child, the package's declared
//! executable. The pipeline, in order:
//!
//! detect_package → validate_package_gate → create_run_directory →
//! parse_PE_and_imports → resolve_host_DLLs → materialize_embedded_shims →
//! configure_console_and_logging → optionally_mount_G_drive → launch_game →
//! activate_module_profile → collect_stage_events →
//! collect_first_chance_exceptions → collect_D3D12/present_events →
//! classify_result → write_report
//!
//! The package is never written to: shims, logs and reports live in a fresh
//! run directory under `%LOCALAPPDATA%\XBOX-Inspector\work\`. Module profiles
//! only select policies exported to the child; none of them starts a process.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::classify;
use crate::frames::{self, FrameEvidence, FramePolicy};
use crate::launch_profile::ModuleProfile;
use xbs_core::preflight;

/// The shim DLL, embedded so the delivered executable stays a single file.
const SHIM_DLL: &[u8] = include_bytes!("../assets/xbs_shim.dll");

/// DirectStorage runtime. `XCRDAPI!DStorageGetFactory` forwards to it, and this
/// host keeps no copy in `System32`, so the shipped redistribution rides along
/// in the shim directory the title searches first.
const DSTORAGE_DLL: &[u8] = include_bytes!("../assets/dstorage/dstorage.dll");
const DSTORAGE_CORE_DLL: &[u8] = include_bytes!("../assets/dstorage/dstoragecore.dll");

/// Console modules no desktop Windows provides. A name here is shimmed even if
/// something with the same name happens to load: the console semantics are not
/// on this host.
const CONSOLE_MODULES: &[&str] = &[
    "xmem.dll",
    "d3d12_xs.dll",
    "xg_xs.dll",
    "chad.dll",
    "xapu.dll",
    "AcpHal.dll",
    "XCRDAPI.dll",
];

// ---------------------------------------------------------------------------
// Ctrl+C: controlled child termination
// ---------------------------------------------------------------------------

static CANCEL: AtomicBool = AtomicBool::new(false);

/// "Until the game exits": ten years, which no deadline arithmetic overflows.
const UNTIL_EXIT_SECS: u64 = 10 * 365 * 24 * 3600;

pub fn cancel_requested() -> bool {
    CANCEL.load(Ordering::Acquire)
}

#[cfg(windows)]
fn install_ctrl_handler() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }
    unsafe extern "system" fn on_ctrl(kind: u32) -> i32 {
        // CTRL_C_EVENT, CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT: stop the child,
        // let the launcher flush logs and write its report.
        if kind <= 2 {
            CANCEL.store(true, Ordering::Release);
            1
        } else {
            0
        }
    }
    unsafe {
        SetConsoleCtrlHandler(Some(on_ctrl), 1);
    }
}

#[cfg(not(windows))]
fn install_ctrl_handler() {}

// ---------------------------------------------------------------------------
// Static commands (no process is started)
// ---------------------------------------------------------------------------

/// SHA-256 of the embedded DLLs, as (name, bytes, sha256).
pub(crate) fn embedded_hashes() -> [(&'static str, usize, String); 3] {
    [
        (
            "xbs_shim.dll",
            SHIM_DLL.len(),
            xbs_core::hash::sha256_hex(SHIM_DLL),
        ),
        (
            "dstorage.dll",
            DSTORAGE_DLL.len(),
            xbs_core::hash::sha256_hex(DSTORAGE_DLL),
        ),
        (
            "dstoragecore.dll",
            DSTORAGE_CORE_DLL.len(),
            xbs_core::hash::sha256_hex(DSTORAGE_CORE_DLL),
        ),
    ]
}

/// `embedded-info`: the SHA-256 of every DLL this executable materialises.
pub fn embedded_info() -> i32 {
    let info = serde_json::json!({
        "schema": "xbox-inspector-embedded/1",
        "tool_version": env!("CARGO_PKG_VERSION"),
        "xbs_shim.dll": { "bytes": SHIM_DLL.len(), "sha256": xbs_core::hash::sha256_hex(SHIM_DLL) },
        "dstorage.dll": { "bytes": DSTORAGE_DLL.len(), "sha256": xbs_core::hash::sha256_hex(DSTORAGE_DLL) },
        "dstoragecore.dll": { "bytes": DSTORAGE_CORE_DLL.len(), "sha256": xbs_core::hash::sha256_hex(DSTORAGE_CORE_DLL) },
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&info).unwrap_or_default()
    );
    0
}

/// `crt-audit [package]`: predict which CRT DLLs the title loads and check
/// them against its imports, without starting it.
pub fn crt_audit_command(args: &[String]) -> i32 {
    let root = match args
        .first()
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok().and_then(|d| detect(&d)))
    {
        Some(root) => root,
        None => {
            eprintln!(
                "crt-audit: package_gate_failure: no MicrosoftGame.Config / appxmanifest.xml"
            );
            return 2;
        }
    };
    let Some((_, entry)) = entry_point(&root) else {
        eprintln!(
            "crt-audit: package_gate_failure: no declared executable in {}",
            root.display()
        );
        return 2;
    };
    match crate::crt_audit::audit(&entry, &root, None, &[]) {
        Ok(audit) => {
            let json = serde_json::to_string_pretty(&audit).unwrap_or_default();
            let out = crate::pipeline::work_root().join("crt-audit.json");
            let _ = fs::create_dir_all(crate::pipeline::work_root());
            let _ = fs::write(&out, &json);
            println!("{json}");
            println!("crt-audit: {}", out.display());
            i32::from(audit.mismatch)
        }
        Err(error) => {
            eprintln!("crt-audit: {error}");
            1
        }
    }
}

// ---------------------------------------------------------------------------
// Pipeline
// ---------------------------------------------------------------------------

pub fn run(args: &[String]) -> i32 {
    let mut root_arg: Option<PathBuf> = None;
    let mut wait_secs = 20u64;
    let mut no_shim = false;
    let mut debug = false;
    let mut module = ModuleProfile::Unified;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--wait" => {
                i += 1;
                wait_secs = args
                    .get(i)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(wait_secs);
            }
            "--no-shim" => no_shim = true,
            "--debug" => debug = true,
            "--module" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    eprintln!(
                        "launch: --module requires xmem|mandy|revictory|leila|victory-amd|unified"
                    );
                    return 2;
                };
                module = match ModuleProfile::parse(value) {
                    Some(profile) => profile,
                    None => {
                        eprintln!("launch: unknown module profile {value}");
                        return 2;
                    }
                };
            }
            other if !other.starts_with("--") && root_arg.is_none() => {
                root_arg = Some(PathBuf::from(other));
            }
            other => {
                eprintln!("launch: неизвестный аргумент {other}");
                return 2;
            }
        }
        i += 1;
    }
    let root = match root_arg.or_else(|| {
        let cwd = std::env::current_dir().ok()?;
        detect(&cwd)
    }) {
        Some(root) => root,
        None => {
            eprintln!("launch: package_gate_failure: рядом нет Xbox-пакета (MicrosoftGame.Config / appxmanifest.xml)");
            eprintln!(
                "launch <папка сборки> [--wait секунды] [--no-shim] [--debug] [--module профиль]"
            );
            return 2;
        }
    };
    install_ctrl_handler();
    // A double-clicked executable owns a fresh console that vanishes the moment
    // the process exits; keep the report on screen when nobody asked from a
    // terminal.
    let hold = args.is_empty() && std::io::IsTerminal::is_terminal(&std::io::stdin());
    // A user launch (double-click from the package folder, no arguments) or an
    // explicit `--wait 0` runs until the game exits by itself or the user
    // stops it (Ctrl+C / closing the console). The bounded wait is only for
    // diagnostic runs that ask for one; it used to end a double-clicked game
    // after 20 seconds.
    if args.is_empty() || wait_secs == 0 {
        wait_secs = UNTIL_EXIT_SECS;
    }
    let code = match execute(&root, wait_secs, no_shim, debug, module) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("launch: {error}");
            1
        }
    };
    if hold && !cancel_requested() {
        println!("\nНажмите Enter, чтобы закрыть окно…");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }
    code
}

/// A directory is a package root when it declares a title.
pub fn detect(dir: &Path) -> Option<PathBuf> {
    for name in ["MicrosoftGame.Config", "appxmanifest.xml"] {
        if dir.join(name).is_file() {
            return Some(dir.to_path_buf());
        }
    }
    None
}

/// The declared executable's name and path.
pub(crate) fn entry_point(root: &Path) -> Option<(String, PathBuf)> {
    let (config, manifest) = preflight::read_configuration(root);
    let name = config
        .as_ref()
        .and_then(|c| c.executables.first().map(|e| e.name.clone()))
        .or_else(|| manifest.as_ref().map(|m| m.executable.clone()))?;
    let path = root.join(&name);
    path.is_file().then_some((name, path))
}

/// Create a run directory that did not exist before this call.
pub(crate) fn fresh_run_dir(work: &Path) -> Result<(u128, PathBuf), String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    for attempt in 0..1000u32 {
        let name = if attempt == 0 {
            format!("launch-{stamp}")
        } else {
            format!("launch-{stamp}-{attempt}")
        };
        let run = work.join(name);
        match fs::create_dir(&run) {
            Ok(()) => return Ok((stamp, run)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", run.display())),
        }
    }
    Err("no free run directory name".into())
}

/// Write an embedded DLL and verify the copy on disk byte-for-byte by SHA-256.
pub(crate) fn materialize(path: &Path, bytes: &[u8]) -> Result<serde_json::Value, String> {
    fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    verify_copy(path, bytes)
}

/// Re-read a materialised file and compare it with the embedded bytes by
/// SHA-256. A stale or damaged copy is a `shim_load_failure`, never used.
pub(crate) fn verify_copy(path: &Path, bytes: &[u8]) -> Result<serde_json::Value, String> {
    let expected = xbs_core::hash::sha256_hex(bytes);
    let written = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let actual = xbs_core::hash::sha256_hex(&written);
    if actual != expected {
        return Err(format!(
            "{}: shim_load_failure: SHA-256 {actual} != embedded {expected}",
            path.display()
        ));
    }
    Ok(
        serde_json::json!({ "path": path, "sha256": actual, "bytes": written.len(), "verified": true }),
    )
}

/// One parsed shim-journal record.
#[derive(Debug, Clone)]
struct Record {
    module: String,
    function: String,
    fields: Vec<String>,
}

fn read_journal_records(path: &Path) -> Vec<Record> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes).replace('\0', "");
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let _seq = parts.next()?;
            let module = parts.next()?.to_string();
            let function = parts.next()?.to_string();
            Some(Record {
                module,
                function,
                fields: parts.map(str::to_string).collect(),
            })
        })
        .collect()
}

type Call = (String, String, u64);

fn aggregate(records: &[Record]) -> Vec<Call> {
    let mut seen: Vec<Call> = Vec::new();
    for r in records {
        match seen
            .iter_mut()
            .find(|(m, f, _)| *m == r.module && *f == r.function)
        {
            Some(slot) => slot.2 += 1,
            None => seen.push((r.module.clone(), r.function.clone(), 1)),
        }
    }
    seen
}

fn execute(
    root: &Path,
    wait_secs: u64,
    no_shim: bool,
    debug: bool,
    module: ModuleProfile,
) -> Result<i32, String> {
    // detect_package / validate_package_gate
    let root = root
        .canonicalize()
        .map_err(|e| format!("package_gate_failure: {}: {e}", root.display()))?;
    let (config, _manifest) = preflight::read_configuration(&root);
    let (entry_name, entry) = entry_point(&root)
        .ok_or("package_gate_failure: конфигурация не объявляет существующий исполняемый файл")?;

    // create_run_directory
    let work = crate::pipeline::work_root();
    fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let (stamp, run) = fresh_run_dir(&work)?;

    // parse_PE_and_imports / resolve_host_DLLs
    let pe = xbs_core::pe::parse(&entry).map_err(|e| format!("разбор PE: {e}"))?;
    let package_dlls: Vec<String> = fs::read_dir(&root)
        .map_err(|e| format!("{}: {e}", root.display()))?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            name.ends_with(".dll").then_some(name)
        })
        .collect();
    let mut missing: Vec<String> = Vec::new();
    let mut resolved: Vec<String> = Vec::new();
    for import in &pe.imports {
        let base = import
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(import)
            .to_ascii_lowercase();
        let in_package = package_dlls.contains(&base);
        let console = CONSOLE_MODULES
            .iter()
            .any(|m| m.eq_ignore_ascii_case(&base));
        if console || !(in_package || loads(&base)) {
            if !missing.iter().any(|m| m.eq_ignore_ascii_case(&base)) {
                missing.push(base);
            }
        } else if !resolved.contains(&base) {
            resolved.push(base);
        }
    }
    missing.sort();
    resolved.sort();

    // materialize_embedded_shims (fresh directory, hash-verified copies)
    let shim_dir = run.join("shim");
    let mut shimmed: Vec<String> = Vec::new();
    let mut materialized: Vec<serde_json::Value> = Vec::new();
    if !no_shim && !missing.is_empty() {
        fs::create_dir_all(&shim_dir).map_err(|e| format!("{}: {e}", shim_dir.display()))?;
        for name in &missing {
            materialized.push(materialize(&shim_dir.join(name), SHIM_DLL)?);
            shimmed.push(name.clone());
        }
        if missing
            .iter()
            .any(|m| m.eq_ignore_ascii_case("XCRDAPI.dll"))
        {
            for (name, bytes) in [
                ("dstorage.dll", DSTORAGE_DLL),
                ("dstoragecore.dll", DSTORAGE_CORE_DLL),
            ] {
                materialized.push(materialize(&shim_dir.join(name), bytes)?);
            }
        }
    }

    // configure_console_and_logging
    let journal = run.join("xbs-shim-journal.txt");
    let stdout_path = run.join("stdout.log");
    let stderr_path = run.join("stderr.log");
    let stage_path = run.join("stage-events.jsonl");
    let (policy, ignored_fg) = FramePolicy::from_process_env();
    let mut path = std::ffi::OsString::new();
    if !shimmed.is_empty() {
        path.push(&shim_dir);
        path.push(";");
    }
    path.push(&root);
    path.push(";");
    path.push(std::env::var_os("PATH").unwrap_or_default());

    println!("XBOX-Inspector {} · запуск", env!("CARGO_PKG_VERSION"));
    println!("package:          {}", root.display());
    println!("entry point:      {entry_name}");
    println!(
        "profile:          {} ({}) · {}",
        module.name(),
        module.source(),
        module.components().join(", ")
    );
    println!("GPU profile:      {}", module.gpu_profile());
    println!(
        "frame generation: {} (generation_rect {:?}){}",
        policy.frame_generation.report_value(),
        policy.generation_rect,
        if ignored_fg.is_empty() {
            String::new()
        } else {
            format!(" · ignored: {}", ignored_fg.join(", "))
        }
    );
    if let Some(cfg) = config.as_ref() {
        println!(
            "version:          {} · TitleId {} · {}",
            cfg.identity_version, cfg.title_id, cfg.executables[0].target_device_family
        );
    }
    println!(
        "resolved DLLs:    {} ({})",
        resolved.len(),
        resolved.join(", ")
    );
    println!(
        "shimmed DLLs:     {}",
        if shimmed.is_empty() {
            "none".into()
        } else {
            shimmed.join(", ")
        }
    );
    println!("run directory:    {}", run.display());

    // optionally_mount_G_drive
    let console_drive = crate::drive::Drive::mount('G', &root);
    if console_drive.defined() {
        println!("drive:            G: → {}", root.display());
    }

    // compile_shaders: the combined recompiler fills the cache once per translator build.
    let shader_cache = crate::shaders::ensure_cache(&root, module.gpu_profile());

    // launch_game: the one child process of this run.
    let mut child = Command::new(&entry);
    if let Some(dir) = shader_cache.as_ref() {
        child.env("XBS_SHADER_CACHE", dir);
    }
    child
        .current_dir(&root)
        .env("PATH", path)
        .env("XBS_JOURNAL", &journal)
        .env("XBS_RUN_DIR", &run)
        .env("XBS_MODULE_PROFILE", module.name())
        .env("XBS_GPU_PROFILE", module.gpu_profile())
        .env("XBS_FRAME_GENERATION", policy.frame_generation.env_value())
        .env("XBS_PRESENT_MODE", "real")
        .env("XBS_STAGE_REPORT", &stage_path)
        .env(
            "XBS_PACKAGE_DRIVE",
            if console_drive.defined() { "G:" } else { "" },
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Legacy frame-generation switches must not reach the child either.
    for name in frames::LEGACY_FG_VARIABLES
        .iter()
        .filter(|n| **n != "XBS_FRAME_GENERATION")
    {
        child.env_remove(name);
    }
    if debug {
        child.env("XBS_FS_TRACE", "1");
    }
    #[cfg(windows)]
    if debug {
        use std::os::windows::process::CommandExt;
        // The child runs as our debuggee; our loop only observes.
        child.creation_flags(0x0000_0002);
    }
    let started = Instant::now();
    let mut debugger: Option<crate::dbg::Report> = None;
    let mut pid = 0u32;
    let outcome = match child.spawn() {
        Ok(mut c) => {
            pid = c.id();
            let stdout_thread = c
                .stdout
                .take()
                .map(|stream| spawn_tee(stream, stdout_path.clone(), "stdout"));
            let stderr_thread = c
                .stderr
                .take()
                .map(|stream| spawn_tee(stream, stderr_path.clone(), "stderr"));
            println!(
                "process:          pid {pid} · {}{} · Ctrl+C завершает дочерний процесс",
                if wait_secs >= UNTIL_EXIT_SECS {
                    "работает до выхода из игры".to_string()
                } else {
                    format!("ожидание до {wait_secs} с")
                },
                if debug {
                    " · отладчик включён"
                } else {
                    ""
                }
            );
            crate::window_title::retitle(pid, wait_secs.clamp(10, 120));
            let deadline = Instant::now() + Duration::from_secs(wait_secs);
            let outcome = if debug {
                let report = crate::dbg::pump(&mut c, deadline, &run);
                let outcome = match (report.exit_code, report.timed_out, report.cancelled) {
                    (_, _, true) => "cancelled".to_string(),
                    (Some(code), _, _) => format!("exited:{code}"),
                    (None, true, _) => "timeout-killed".into(),
                    (None, false, _) => "exited:-1".into(),
                };
                debugger = Some(report);
                outcome
            } else {
                let mut outcome = String::new();
                while outcome.is_empty() {
                    if cancel_requested() {
                        outcome = "cancelled".into();
                    } else if Instant::now() >= deadline {
                        outcome = "timeout-killed".into();
                    } else {
                        match c.try_wait() {
                            Ok(Some(status)) => {
                                outcome = format!("exited:{}", status.code().unwrap_or(-1))
                            }
                            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                            Err(e) => outcome = format!("wait-error:{e}"),
                        }
                    }
                }
                if outcome == "cancelled" || outcome == "timeout-killed" {
                    // Controlled termination: no orphaned, empty window stays.
                    let _ = c.kill();
                    let _ = c.wait();
                }
                outcome
            };
            if let Some(thread) = stdout_thread {
                let _ = thread.join();
            }
            if let Some(thread) = stderr_thread {
                let _ = thread.join();
            }
            outcome
        }
        Err(e) => format!("spawn-error:{}", e.raw_os_error().unwrap_or(0)),
    };
    let elapsed = started.elapsed();
    drop(console_drive);

    // collect_stage_events / exceptions / D3D12 & present events
    let records = read_journal_records(&journal);
    let calls = aggregate(&records);
    let journal_text: Vec<String> = records
        .iter()
        .filter(|r| r.function == "storage-refusal" || r.function == "com-error")
        .map(|r| r.fields.join("\t"))
        .collect();
    let journal_pairs: Vec<(String, String)> = calls
        .iter()
        .map(|(m, f, _)| (m.clone(), f.clone()))
        .collect();
    let exceptions: &[String] = debugger.as_ref().map_or(&[], |d| &d.exceptions);
    let debug_strings: &[String] = debugger.as_ref().map_or(&[], |d| &d.debug_strings);
    let has = |needle: &str| {
        calls
            .iter()
            .any(|(m, f, _)| (m.clone() + f).to_ascii_lowercase().contains(needle))
    };

    // Only an explicit `swapchain.Present` record (written by a Present hook)
    // counts. A substring match on "present" would count unrelated calls and
    // report a Present that never happened.
    let present_count: u64 = records
        .iter()
        .filter(|r| r.function == "swapchain.Present")
        .count() as u64;
    let evidence = FrameEvidence {
        source: frames::EvidenceSource::TargetProcess,
        // No hook in this build confirms a created window or swap chain, and
        // no back-buffer readback exists yet: those stay unconfirmed rather
        // than inferred from a loaded DLL or a window hook.
        window_created: false,
        device_created: has("device-proxy"),
        swap_chain_created: false,
        present_count,
        first_frame_hash: None,
        second_frame_hash: None,
        device_removed: debug_strings.iter().any(|s| s.contains("Removing Device")),
        occluded: false,
        resize_pending: false,
        second_chance_exception: exceptions
            .iter()
            .filter_map(|l| classify::parse_exception(l))
            .any(|s| s.second_chance),
        present_timestamps_us: Vec::new(),
    };
    let frame_verdict = frames::first_frame_verdict(&evidence);
    let fps = frames::fps(&evidence);

    // CRT audit, from the real load events when the debugger was attached.
    let loaded = debugger
        .as_ref()
        .map(|d| crate::crt_audit::loaded_paths(&d.lines))
        .unwrap_or_default();
    let crt = crate::crt_audit::audit(&entry, &root, Some(&run), &loaded).ok();
    if let Some(audit) = crt.as_ref() {
        let _ = fs::write(
            run.join("crt-audit.json"),
            serde_json::to_vec_pretty(audit).unwrap_or_default(),
        );
    }

    // classify_result
    let classification = classify::classify(&classify::Evidence {
        outcome: &outcome,
        exceptions,
        debug_strings,
        journal: &journal_pairs,
        journal_text: &journal_text,
        crt_mismatch: crt.as_ref().is_some_and(|a| a.mismatch),
        frame_confirmed: frame_verdict.is_ok(),
    });
    let context = StageContext {
        pid,
        profile: module.name(),
    };
    let events = infer_stage_events(
        &context,
        &records,
        debugger.as_ref(),
        &outcome,
        &classification,
        &evidence,
    );
    write_stage_events(&stage_path, &events);
    let last_success = events
        .iter()
        .rev()
        .find(|e| e["status"] == "pass")
        .and_then(|e| e["stage"].as_str())
        .unwrap_or("probe_prepare")
        .to_string();
    let current_stage = events
        .last()
        .and_then(|e| e["stage"].as_str())
        .unwrap_or("probe_failure")
        .to_string();
    let last_exception = exceptions.last().cloned();

    // write_report
    let mut report = summarize(&outcome, &missing, &shimmed, &calls, &run);
    if let Some(found) = debugger.as_ref() {
        report.push_str("\nЧто видел отладчик\n");
        report.push_str(&found.headline());
        report.push_str(&format!("  загружено модулей: {}\n", found.modules));
    }
    println!("{report}");
    let exit_code = outcome
        .strip_prefix("exited:")
        .and_then(|c| c.parse::<i64>().ok());
    let reproduce = format!(
        "\"{}\" launch \"{}\" --module {} --wait {wait_secs}{}",
        std::env::current_exe().unwrap_or_default().display(),
        root.display(),
        module.name(),
        if debug { " --debug" } else { "" }
    );
    let summary_path = work.join("launch.json");
    println!("current stage:    {current_stage}");
    println!("last success:     {last_success}");
    println!("first-chance:     {}", exceptions.len());
    println!(
        "last exception:   {}",
        last_exception.as_deref().unwrap_or("none")
    );
    println!("Present count:    {present_count}");
    println!(
        "first frame hash: {}",
        evidence.first_frame_hash.as_deref().unwrap_or("null")
    );
    println!(
        "second frame hash: {}",
        evidence.second_frame_hash.as_deref().unwrap_or("null")
    );
    println!("present state:    {:?}", frames::present_state(&evidence));
    println!(
        "first frame:      {}",
        match &frame_verdict {
            Ok(()) => "confirmed".to_string(),
            Err(why) => format!("not confirmed ({why})"),
        }
    );
    println!(
        "fps:              {}",
        fps.measured_fps.map_or_else(
            || format!("unavailable ({})", fps.unavailable_fps.unwrap_or("")),
            |v| format!("{v:.2} measured")
        )
    );
    println!(
        "exit code:        {}",
        exit_code.map_or_else(|| outcome.clone(), |c| format!("{c} (0x{:08X})", c as u32))
    );
    println!(
        "classification:   {}{}",
        classification.code,
        classification
            .underlying_stage
            .map(|s| format!(" · underlying_stage {s}"))
            .unwrap_or_default()
    );
    println!("report:           {}", summary_path.display());

    let json = serde_json::json!({
        "schema": "xbox-inspector-launch/2",
        "tool_version": env!("CARGO_PKG_VERSION"),
        "package": root,
        "executable": entry,
        "entry_point": entry_name,
        "pid": pid,
        "module_profile": module.name(),
        "module_source": module.source(),
        "module_components": module.components(),
        "gpu_profile": module.gpu_profile(),
        "frame_generation": policy.frame_generation.report_value(),
        "frame_policy": policy,
        "ignored_frame_generation_variables": ignored_fg,
        "present_mode": "real",
        "device_family": config.as_ref().map(|c| c.executables[0].target_device_family.clone()),
        "resolved_dlls": resolved,
        "missing_modules": missing,
        "shimmed_modules": shimmed,
        "materialized": materialized,
        "outcome": outcome,
        "exit_code": exit_code,
        "elapsed_ms": elapsed.as_millis() as u64,
        "classification": classification,
        "last_successful_stage": last_success,
        "current_stage": current_stage,
        "first_chance_count": exceptions.len(),
        "last_exception": last_exception,
        "present_count": present_count,
        "frame_evidence": evidence,
        "first_frame": match &frame_verdict { Ok(()) => serde_json::json!({"confirmed": true}), Err(why) => serde_json::json!({"confirmed": false, "missing": why}) },
        "fps": fps,
        "first_frame_hash": evidence.first_frame_hash,
        "second_frame_hash": evidence.second_frame_hash,
        "present_state": frames::present_state(&evidence),
        "measured_fps": fps.measured_fps,
        "fps_status": fps.fps_status,
        "crt_audit": crt,
        "storage_diagnostics": journal_text,
        "stage_events": stage_path,
        "stdout_log": stdout_path,
        "stderr_log": stderr_path,
        "shim_calls": calls.len(),
        "calls": calls,
        "debug": debugger.as_ref().map(|d| serde_json::json!({
            "modules": d.modules,
            "module_map": d.module_map,
            "exceptions": d.exceptions,
            "debug_strings": d.debug_strings,
            "registers": register_json(d.registers),
            "hang": d.hang,
        })),
        "run_dir": run,
        "reproduce": reproduce,
    });
    let encoded = serde_json::to_vec_pretty(&json).unwrap_or_default();
    let _ = fs::write(&summary_path, &encoded);
    let _ = fs::write(run.join("launch-report.json"), &encoded);
    let _ = fs::write(
        work.join(format!("launch-{stamp}-{}.json", module.name())),
        &encoded,
    );

    if classification.code != classify::FIRST_FRAME_CONFIRMED {
        let crash = crash_report(CrashInput {
            records: &records,
            debugger: debugger.as_ref(),
            classification: &classification,
            last_success: &last_success,
            current_stage: &current_stage,
            root: &root,
            entry: &entry,
            module,
            policy: &policy,
            outcome: &outcome,
            exit_code,
            reproduce: &reproduce,
        });
        let _ = fs::write(
            run.join("crash.json"),
            serde_json::to_vec_pretty(&crash).unwrap_or_default(),
        );
    }
    let _ = fs::write(work.join("launch.md"), &report);

    Ok(
        if outcome.starts_with("exited:0") || classification.code == classify::FIRST_FRAME_CONFIRMED
        {
            0
        } else {
            1
        },
    )
}

fn spawn_tee<R: Read + Send + 'static>(
    mut stream: R,
    path: PathBuf,
    label: &'static str,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut file = match fs::File::create(&path) {
            Ok(file) => file,
            Err(error) => {
                eprintln!("{label}: cannot create {}: {error}", path.display());
                return;
            }
        };
        let mut buffer = [0u8; 8192];
        loop {
            let read = match stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) => {
                    eprintln!("{label}: read error: {error}");
                    break;
                }
            };
            let _ = file.write_all(&buffer[..read]);
            let _ = file.flush();
            let mut stdout = std::io::stdout().lock();
            let _ = stdout.write_all(format!("[{label}] ").as_bytes());
            let _ = stdout.write_all(&buffer[..read]);
            let _ = stdout.flush();
        }
        let _ = file.flush();
    })
}

fn register_json(registers: Option<crate::dbg::RegisterSnapshot>) -> serde_json::Value {
    let Some(r) = registers else {
        return serde_json::Value::Null;
    };
    serde_json::json!({
        "rax": format!("0x{:016X}", r.rax),
        "rbx": format!("0x{:016X}", r.rbx),
        "rcx": format!("0x{:016X}", r.rcx),
        "rdx": format!("0x{:016X}", r.rdx),
        "rsi": format!("0x{:016X}", r.rsi),
        "rdi": format!("0x{:016X}", r.rdi),
        "rbp": format!("0x{:016X}", r.rbp),
        "rsp": format!("0x{:016X}", r.rsp),
        "r8": format!("0x{:016X}", r.r8),
        "r9": format!("0x{:016X}", r.r9),
        "r10": format!("0x{:016X}", r.r10),
        "r11": format!("0x{:016X}", r.r11),
        "r12": format!("0x{:016X}", r.r12),
        "r13": format!("0x{:016X}", r.r13),
        "r14": format!("0x{:016X}", r.r14),
        "r15": format!("0x{:016X}", r.r15),
        "rip": format!("0x{:016X}", r.rip),
    })
}

// ---------------------------------------------------------------------------
// Stage events
// ---------------------------------------------------------------------------

struct StageContext<'a> {
    pid: u32,
    profile: &'a str,
}

/// One `stage-events.jsonl` record with every required field.
#[allow(clippy::too_many_arguments)]
fn stage_event(
    ctx: &StageContext,
    stage: &str,
    status: &str,
    source: &str,
    details: impl Into<String>,
    hresult: Option<u32>,
    module: Option<&str>,
    address: Option<u64>,
) -> serde_json::Value {
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    serde_json::json!({
        "schema": "xbox-inspector-stage-event/2",
        "timestamp": timestamp_ms,
        "pid": ctx.pid,
        "profile": ctx.profile,
        "stage": stage,
        "status": status,
        "source": source,
        "details": details.into(),
        "last_error": serde_json::Value::Null,
        "hresult": hresult.map(|h| format!("0x{h:08X}")),
        "module": module,
        "address": address.map(|a| format!("0x{a:X}")),
    })
}

fn hex_field(record: &Record, index: usize) -> u64 {
    record
        .fields
        .get(index)
        .and_then(|v| u64::from_str_radix(v.trim_start_matches("0x"), 16).ok())
        .unwrap_or(0)
}

/// Positive checkpoints only for what the journal or debugger confirms: a
/// loaded DLL is not an initialised service, a window hook is not a window,
/// and nothing short of a frame readback is a frame.
fn infer_stage_events(
    ctx: &StageContext,
    records: &[Record],
    debugger: Option<&crate::dbg::Report>,
    outcome: &str,
    classification: &classify::Classification,
    frames: &FrameEvidence,
) -> Vec<serde_json::Value> {
    let mut events = vec![stage_event(
        ctx,
        "probe_prepare",
        "pass",
        "inspector",
        "run directory and shims prepared",
        None,
        None,
        None,
    )];
    if outcome.starts_with("spawn-error") {
        events.push(stage_event(
            ctx,
            "probe_process_start",
            "fail",
            "inspector",
            outcome,
            None,
            None,
            None,
        ));
    } else {
        events.push(stage_event(
            ctx,
            "probe_process_start",
            "pass",
            "inspector",
            "child process created",
            None,
            None,
            None,
        ));
        events.push(stage_event(
            ctx,
            "probe_package_detected",
            "pass",
            "inspector",
            "package root and entry resolved",
            None,
            None,
            None,
        ));
    }
    if !records.is_empty() {
        events.push(stage_event(
            ctx,
            "probe_console_modules",
            "pass",
            "shim-journal",
            format!("{} journal records from console shims", records.len()),
            None,
            None,
            None,
        ));
    }
    let find = |module: &str, function: &str| {
        records
            .iter()
            .find(|r| r.module.eq_ignore_ascii_case(module) && r.function == function)
    };
    if let Some(r) = records
        .iter()
        .find(|r| r.module == "xmem" && r.function == "XMemVirtualAlloc")
    {
        events.push(stage_event(
            ctx,
            "probe_memory_init",
            "pass",
            "shim-journal",
            "XMemVirtualAlloc served",
            None,
            Some("xmem.dll"),
            Some(hex_field(r, 0)),
        ));
    }
    if debugger.is_some_and(|d| {
        d.debug_strings
            .iter()
            .any(|l| l.contains("Runtime Service"))
    }) {
        events.push(stage_event(
            ctx,
            "probe_runtime_service",
            "pass",
            "debug-string",
            "title reported runtime services created",
            None,
            None,
            None,
        ));
    }
    if let Some(r) = find("XCRDAPI", "DStorageGetFactory-wrapped") {
        events.push(stage_event(
            ctx,
            "probe_storage_init",
            "pass",
            "shim-journal",
            "Xbox DirectStorage factory proxy created",
            None,
            Some("XCRDAPI.dll"),
            Some(hex_field(r, 0)),
        ));
    } else if let Some(r) = find("XCRDAPI", "DStorageGetFactory-desktop") {
        let hr = hex_field(r, 0) as u32;
        events.push(stage_event(
            ctx,
            "probe_storage_init",
            "fail",
            "shim-journal",
            "desktop DStorageGetFactory failed",
            Some(hr),
            Some("XCRDAPI.dll"),
            None,
        ));
    }
    if find("d3d12_xs", "device-proxy").is_some() {
        events.push(stage_event(
            ctx,
            "probe_d3d12_init",
            "pass",
            "shim-journal",
            "desktop D3D12 device created and proxied",
            None,
            Some("d3d12_xs.dll"),
            None,
        ));
    }
    // Swap chain, Present and frames are recorded only with direct evidence.
    if frames.swap_chain_created {
        events.push(stage_event(
            ctx,
            "probe_swap_chain",
            "pass",
            "frame-evidence",
            "swap chain created",
            None,
            None,
            None,
        ));
    }
    if frames.present_count > 0 {
        events.push(stage_event(
            ctx,
            "probe_first_present",
            "observed",
            "shim-journal",
            format!("{} Present calls", frames.present_count),
            None,
            None,
            None,
        ));
    }
    if frames::first_frame_verdict(frames).is_ok() {
        events.push(stage_event(
            ctx,
            "probe_first_frame",
            "pass",
            "frame-evidence",
            "two distinct frame hashes read back",
            None,
            None,
            None,
        ));
    }
    let site = debugger.and_then(|d| {
        d.exceptions
            .iter()
            .filter_map(|l| classify::parse_exception(l))
            .rfind(|s| s.second_chance)
    });
    if classification.code != classify::FIRST_FRAME_CONFIRMED {
        events.push(stage_event(
            ctx,
            "probe_failure",
            "fail",
            classification.underlying_stage.unwrap_or("classifier"),
            format!("{}: {}", classification.code, classification.detail),
            site.as_ref().map(|s| s.code),
            site.as_ref().map(|s| s.module.as_str()),
            site.as_ref().map(|s| s.offset),
        ));
    }
    events
}

fn write_stage_events(path: &Path, events: &[serde_json::Value]) {
    let text = events
        .iter()
        .map(|event| serde_json::to_string(event).unwrap_or_else(|_| "{}".into()))
        .collect::<Vec<_>>()
        .join("\n");
    let _ = fs::write(path, format!("{text}\n"));
}

// ---------------------------------------------------------------------------
// Crash report
// ---------------------------------------------------------------------------

struct CrashInput<'a> {
    records: &'a [Record],
    debugger: Option<&'a crate::dbg::Report>,
    classification: &'a classify::Classification,
    last_success: &'a str,
    current_stage: &'a str,
    root: &'a Path,
    entry: &'a Path,
    module: ModuleProfile,
    policy: &'a FramePolicy,
    outcome: &'a str,
    exit_code: Option<i64>,
    reproduce: &'a str,
}

fn module_base(map: &[String], module: &str) -> Option<u64> {
    map.iter().find_map(|line| {
        let (name, base) = line.split_once(" base=0x")?;
        name.eq_ignore_ascii_case(module)
            .then(|| u64::from_str_radix(base, 16).ok())
            .flatten()
    })
}

fn record_line(r: &Record) -> String {
    format!("{}!{} {}", r.module, r.function, r.fields.join(" "))
}

fn crash_report(c: CrashInput) -> serde_json::Value {
    let exceptions: &[String] = c.debugger.map_or(&[], |d| &d.exceptions);
    let site = exceptions
        .iter()
        .filter_map(|l| classify::parse_exception(l))
        .rfind(|s| s.second_chance);
    let map: &[String] = c.debugger.map_or(&[], |d| &d.module_map);
    let base = site.as_ref().and_then(|s| module_base(map, &s.module));
    let last_of =
        |pred: &dyn Fn(&Record) -> bool| c.records.iter().rev().find(|r| pred(r)).map(record_line);
    let requests: Vec<&Record> = c
        .records
        .iter()
        .filter(|r| r.function == "queue.request-c")
        .collect();
    let verdict = |v: u64| requests.iter().filter(|r| hex_field(r, 2) == v).count();
    serde_json::json!({
        "schema": "xbox-inspector-crash/2",
        "exception_code": site.as_ref().map(|s| format!("0x{:08X}", s.code)),
        "chance": site.as_ref().map(|s| if s.second_chance { "second" } else { "first" }),
        "faulting_module": site.as_ref().map(|s| s.module.clone()),
        "module_base": base.map(|b| format!("0x{b:X}")),
        "relative_address": site.as_ref().map(|s| format!("0x{:X}", s.offset)),
        "instruction_address": site.as_ref().zip(base).map(|(s, b)| format!("0x{:X}", b + s.offset)),
        "registers": c.debugger.map_or(serde_json::Value::Null, |d| register_json(d.registers)),
        "stack_frames": c.debugger.map(|d| d.stack.clone()).unwrap_or_default(),
        "loaded_modules": map,
        "last_successful_stage": c.last_success,
        "current_stage": c.current_stage,
        "last_shim_call": c.records.last().map(record_line),
        "last_directstorage_call": last_of(&|r: &Record| r.module.eq_ignore_ascii_case("XCRDAPI")),
        "last_d3d12_call": last_of(&|r: &Record| r.module.eq_ignore_ascii_case("d3d12_xs")),
        "queue_request_summary": {
            "journalled": requests.len(),
            "forwarded": verdict(0),
            "zlib_decoded": verdict(1),
            "refused": verdict(2),
        },
        "package_root": c.root,
        "executable_path": c.entry,
        "profile": c.module.name(),
        "gpu_profile": c.module.gpu_profile(),
        "frame_generation": c.policy.frame_generation.report_value(),
        "process_exit_code": c.exit_code,
        "outcome": c.outcome,
        "classification": c.classification,
        "reproducible_command": c.reproduce,
    })
}

// ---------------------------------------------------------------------------
// Human-readable summary
// ---------------------------------------------------------------------------

fn summarize(
    outcome: &str,
    missing: &[String],
    shimmed: &[String],
    calls: &[Call],
    run: &Path,
) -> String {
    let mut out = String::new();
    out.push_str("\nитог: ");
    let (verdict, detail) = describe(outcome);
    out.push_str(verdict);
    out.push_str(" — ");
    out.push_str(&detail);
    out.push('\n');
    if outcome == "spawn-error:126" || outcome.contains("0xC0000135") {
        out.push_str("\nЗагрузчик отказал: модуль не найден. Неразрешённые на хосте:");
        for name in missing.iter().filter(|n| !shimmed.contains(n)) {
            out.push_str("\n  - ");
            out.push_str(name);
        }
        out.push('\n');
    }
    if !calls.is_empty() {
        out.push_str("\nВызовы консольного слоя, которые сделал заголовок:\n");
        for (module, function, count) in calls.iter().take(40) {
            out.push_str(&format!("  {module}!{function} ×{count}\n"));
        }
        if calls.len() > 40 {
            out.push_str(&format!("  … ещё {}\n", calls.len() - 40));
        }
    } else {
        out.push_str("\nЗаголовок не дошёл ни до одного вызова консольного слоя.\n");
    }
    out.push_str(&format!("\nжурнал и логи: {}\n", run.display()));
    out
}

fn describe(outcome: &str) -> (&'static str, String) {
    if outcome == "cancelled" {
        return (
            "запуск остановлен",
            "Ctrl+C: дочерний процесс завершён, логи и отчёт записаны".into(),
        );
    }
    if let Some(rest) = outcome.strip_prefix("exited:") {
        let code: i64 = rest.parse().unwrap_or(-1);
        let hex = code as u32;
        let meaning = match hex {
            0x0000_0000 => "процесс завершился штатно",
            0xC000_0135 => "STATUS_DLL_NOT_FOUND: не найден модуль из таблицы импорта",
            0xC000_0139 => {
                "STATUS_ENTRYPOINT_NOT_FOUND: модуль найден, но нужного экспорта в нём нет"
            }
            0xC000_0142 => "STATUS_DLL_INIT_FAILED: инициализация модуля не удалась",
            0xC000_007B => "STATUS_INVALID_IMAGE_FORMAT: разрядность или формат образа не подходит",
            0xC000_0005 => "STATUS_ACCESS_VIOLATION: обращение по недопустимому адресу",
            0xC000_001D => "STATUS_ILLEGAL_INSTRUCTION: инструкция, недоступная на этом CPU",
            0x8000_0003 => "STATUS_BREAKPOINT: остановка, оставленная консольной проверкой",
            0xC000_0409 => "STATUS_STACK_BUFFER_OVERRUN: сработала проверка целостности",
            0xC000_0602 => "STATUS_FAIL_FAST_EXCEPTION: немедленное завершение процесса",
            0xE043_4352 => "исключение среды выполнения .NET/CRT",
            _ => "код завершения Windows",
        };
        return ("процесс стартовал", format!("код 0x{hex:08X} — {meaning}"));
    }
    if let Some(rest) = outcome.strip_prefix("spawn-error:") {
        let code: u32 = rest.parse().unwrap_or(0);
        let meaning = match code {
            126 => "ERROR_MOD_NOT_FOUND: загрузчик не смог собрать зависимости образа",
            193 => "ERROR_BAD_EXE_FORMAT: не PE-образ x64",
            5 => "ERROR_ACCESS_DENIED: отказано в доступе",
            2 => "ERROR_FILE_NOT_FOUND: файл не найден",
            _ => "ошибка создания процесса",
        };
        return ("процесс не создан", format!("Win32 {code} — {meaning}"));
    }
    if outcome == "timeout-killed" {
        return (
            "процесс работал до таймаута",
            "заголовок не завершился сам; снят по лимиту ожидания".into(),
        );
    }
    ("неизвестный исход", outcome.into())
}

/// Can this host load the module by name? Flags 0 so api-set contracts resolve
/// through the OS table, which a data-file load does not do.
#[cfg(windows)]
fn loads(name: &str) -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExW(n: *const u16, f: *mut u8, flags: u32) -> *mut u8;
        fn FreeLibrary(h: *mut u8) -> i32;
    }
    let mut wide = [0u16; 260];
    for (i, c) in name.encode_utf16().take(259).enumerate() {
        wide[i] = c;
    }
    let handle = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0) };
    if handle.is_null() {
        false
    } else {
        unsafe { FreeLibrary(handle) };
        true
    }
}

#[cfg(not(windows))]
fn loads(_name: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(module: &str, function: &str, fields: &[&str]) -> Record {
        Record {
            module: module.into(),
            function: function.into(),
            fields: fields.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn run_directories_are_never_reused() {
        let work = std::env::temp_dir().join(format!("xbs-run-{}", std::process::id()));
        fs::create_dir_all(&work).unwrap();
        let (_, a) = fresh_run_dir(&work).unwrap();
        let (_, b) = fresh_run_dir(&work).unwrap();
        assert_ne!(a, b);
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn materialized_shims_are_hash_verified() {
        let dir = std::env::temp_dir().join(format!("xbs-mat-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let v = materialize(&dir.join("x.dll"), b"MZ test bytes").unwrap();
        assert_eq!(v["verified"], true);
        assert_eq!(v["sha256"], xbs_core::hash::sha256_hex(b"MZ test bytes"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_events_carry_every_field_and_no_unconfirmed_pass() {
        let ctx = StageContext {
            pid: 42,
            profile: "unified",
        };
        let records = vec![
            record("XCRDAPI", "DStorageGetFactory-wrapped", &["1234"]),
            record("d3d12_xs", "device-proxy", &["1", "2", "3", "4"]),
        ];
        let class = classify::Classification {
            code: classify::FIRST_FRAME_FAILURE,
            underlying_stage: None,
            detail: "t".into(),
        };
        let events = infer_stage_events(
            &ctx,
            &records,
            None,
            "timeout-killed",
            &class,
            &FrameEvidence::default(),
        );
        for e in &events {
            for key in [
                "timestamp",
                "pid",
                "profile",
                "stage",
                "status",
                "source",
                "details",
                "last_error",
                "hresult",
                "module",
                "address",
            ] {
                assert!(e.get(key).is_some(), "missing {key} in {e}");
            }
        }
        let stages: Vec<_> = events
            .iter()
            .filter(|e| e["status"] == "pass")
            .map(|e| e["stage"].as_str().unwrap())
            .collect();
        assert!(stages.contains(&"probe_storage_init") && stages.contains(&"probe_d3d12_init"));
        for never in [
            "probe_swap_chain",
            "probe_first_present",
            "probe_first_frame",
        ] {
            assert!(
                !stages.contains(&never),
                "{never} must not pass without evidence"
            );
        }
        assert_eq!(events.last().unwrap()["stage"], "probe_failure");
    }

    #[test]
    fn crash_report_has_every_required_field() {
        let records = vec![
            record("XCRDAPI", "queue.request-c", &["0", "0", "2", "80004001"]),
            record("d3d12_xs", "device[8]", &["0"]),
        ];
        let class = classify::Classification {
            code: classify::STORAGE_FAILURE,
            underlying_stage: Some("probe_storage_init"),
            detail: "x".into(),
        };
        let (policy, _) = FramePolicy::resolve(|_| None);
        let crash = crash_report(CrashInput {
            records: &records,
            debugger: None,
            classification: &class,
            last_success: "probe_d3d12_init",
            current_stage: "probe_failure",
            root: Path::new("C:/pkg"),
            entry: Path::new("C:/pkg/game.exe"),
            module: ModuleProfile::Unified,
            policy: &policy,
            outcome: "timeout-killed",
            exit_code: None,
            reproduce: "Inspector.exe launch C:/pkg",
        });
        for key in [
            "exception_code",
            "chance",
            "faulting_module",
            "module_base",
            "relative_address",
            "instruction_address",
            "registers",
            "stack_frames",
            "loaded_modules",
            "last_successful_stage",
            "current_stage",
            "last_shim_call",
            "last_directstorage_call",
            "last_d3d12_call",
            "queue_request_summary",
            "package_root",
            "executable_path",
            "profile",
            "gpu_profile",
            "frame_generation",
            "process_exit_code",
            "classification",
            "reproducible_command",
        ] {
            assert!(crash.get(key).is_some(), "missing {key}");
        }
        assert_eq!(crash["queue_request_summary"]["refused"], 1);
        assert_eq!(crash["frame_generation"], "disabled");
        assert!(crash["last_d3d12_call"]
            .as_str()
            .unwrap()
            .starts_with("d3d12_xs!device[8]"));
    }

    #[test]
    fn module_base_is_read_from_the_module_map() {
        let map = vec!["dstoragecore.dll base=0x7FF000010000".to_string()];
        assert_eq!(
            module_base(&map, "DStorageCore.dll"),
            Some(0x7FF0_0001_0000)
        );
    }
}
