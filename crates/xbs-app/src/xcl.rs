//! Launch an explicitly selected XCL runtime with work files outside the package.

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use xbs_core::safe_path::{is_link, outside_source, resolve_within};
use xbs_core::{preflight, Error, Result};

pub fn boot(args: &[String]) -> i32 {
    let [root, runtime, sha256, work] = args else {
        eprintln!("boot-xcl <папка сборки> <xcl.exe> <SHA-256 игрового EXE> <рабочая папка>");
        return 2;
    };
    match run(Path::new(root), Path::new(runtime), sha256, Path::new(work)) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("boot-xcl: {error}");
            1
        }
    }
}

fn run(root: &Path, runtime: &Path, sha256: &str, work: &Path) -> Result<i32> {
    let root = root.canonicalize()?;
    let (config, manifest) = preflight::read_configuration(&root);
    let entry = config
        .as_ref()
        .and_then(|config| config.executables.first().map(|exe| exe.name.as_str()))
        .or_else(|| {
            manifest
                .as_ref()
                .map(|manifest| manifest.executable.as_str())
        })
        .ok_or_else(|| Error::Format("launch executable is not declared".into()))?;
    let entry = resolve_within(&root, entry)?;
    let pe = preflight::parse_verified_candidate(&entry, sha256, &xbs_core::new_cancel())?;
    if pe.machine != 0x8664 || pe.is_dll || !pe.entry_in_executable_section {
        return Err(Error::Format(
            "expected an x64 executable with a code entry point".into(),
        ));
    }
    let runtime_metadata = fs::symlink_metadata(runtime)?;
    if !runtime_metadata.is_file() || is_link(&runtime_metadata) {
        return Err(Error::Format("select a regular XCL executable".into()));
    }
    let runtime = runtime.canonicalize()?;
    if runtime == entry {
        return Err(Error::Format("select XCL as the separate runtime".into()));
    }

    let work = outside_source(&root, work)?;
    fs::create_dir_all(&work)?;
    let _session = open_session(&root, &work)?;
    let data = outside_source(&root, &work.join("data"))?;
    fs::create_dir_all(&data)?;
    let run = new_run(&root, &work)?;
    let stdout = File::create_new(run.join("stdout.log"))?;
    let stderr = File::create_new(run.join("stderr.log"))?;
    println!("{}", run.display());

    let mut child = Command::new(&runtime);
    child
        .arg("run")
        .arg(&entry)
        .current_dir(runtime.parent().unwrap_or(&work))
        .env_remove("XCL_HOST")
        .env_remove("XCL_SKIP_CPU_CHECK")
        .env("XCL_NETWORK", "0")
        .env("XCL_DATA_ROOT", data)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        child.creation_flags(0x0800_0000); // CREATE_NO_WINDOW applies to the console.
    }
    let started = Instant::now();
    let status = child.status()?;
    let result = serde_json::json!({
        "schema": "xbox-inspector-xcl-run/1",
        "candidate_sha256": sha256.to_ascii_lowercase(),
        "candidate": entry,
        "runtime": runtime,
        "tool_version": env!("CARGO_PKG_VERSION"),
        "xcl_network": "0",
        "elapsed_ms": started.elapsed().as_millis(),
        "runtime_returned_success": status.success(),
        "runtime_exit_code": status.code(),
        "runtime_exit_hex": status.code().map(|code| format!("0x{:08X}", code as u32)),
    });
    let mut file = File::create_new(run.join("result.json"))?;
    serde_json::to_writer_pretty(&mut file, &result).map_err(|e| Error::Format(e.to_string()))?;
    Ok(status.code().unwrap_or(1))
}

fn new_run(root: &Path, work: &Path) -> Result<PathBuf> {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let run = outside_source(
        root,
        &work.join(format!("run-{}-{}", time.as_millis(), std::process::id())),
    )?;
    fs::create_dir(&run)?;
    Ok(run)
}

fn open_session(root: &Path, work: &Path) -> Result<File> {
    let path = outside_source(root, &work.join("xcl-session.lock"))?;
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    Ok(options.open(path)?)
}
