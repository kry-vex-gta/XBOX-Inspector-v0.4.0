//! `Inspector.exe compile-shaders <package root> [--threads N] [--limit N] [--no-validate] [--amd]`
//!
//! Carves every shader container out of `<package root>\shaders.rpf` (read only),
//! translates it with the combined recompiler (`xbs-shader`: leonida → victory
//! cascade, dxil.dll validation and signing) and fills the shader cache under
//! `%LOCALAPPDATA%\XBOX-Inspector\work\shader-cache\<fingerprint>`.
//! No process is started and no game file is written.

use std::path::PathBuf;

/// The package's executable and DLLs: they carry compute shaders of their own.
pub fn package_binaries(root: &std::path::Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(root)
        .map(|d| {
            d.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.extension().and_then(|x| x.to_str()).is_some_and(|x| {
                        x.eq_ignore_ascii_case("exe") || x.eq_ignore_ascii_case("dll")
                    })
                })
                .filter(|p| {
                    !p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case("Inspector.exe"))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

pub fn cache_root() -> PathBuf {
    crate::pipeline::work_root().join("shader-cache")
}

pub fn compile_command(args: &[String]) -> i32 {
    let mut root: Option<PathBuf> = None;
    let mut threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let mut limit = None;
    let mut validate = true;
    let mut host = xbs_shader::HostSettings::NVIDIA;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--threads" => threads = it.next().and_then(|v| v.parse().ok()).unwrap_or(threads),
            "--limit" => limit = it.next().and_then(|v| v.parse().ok()),
            "--no-validate" => validate = false,
            "--amd" => host = xbs_shader::HostSettings::AMD,
            other => root = Some(PathBuf::from(other)),
        }
    }
    let root = root
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    let archive = if root.is_file() {
        root.clone()
    } else {
        root.join("shaders.rpf")
    };
    if !archive.is_file() {
        eprintln!("compile-shaders: {} не найден", archive.display());
        return 2;
    }
    let package = archive.parent().map(PathBuf::from).unwrap_or_default();
    let opts = xbs_shader::CompileOptions {
        archive,
        extra: package_binaries(&package),
        cache_root: cache_root(),
        threads,
        validate,
        limit,
        host,
        stack_bytes: 256 << 20,
    };
    println!(
        "compile-shaders: {} потоков, проверка dxil.dll: {}",
        opts.threads,
        if validate { "да" } else { "нет" }
    );
    let progress = |n: usize, total: usize| println!("  {n}/{total}");
    match xbs_shader::compile_all(&opts, &progress) {
        Ok(c) => {
            println!(
                "вырезано шейдеров: {} (отброшено заголовков: {}, ошибок распаковки: {})",
                c.carved, c.rejected_headers, c.inflate_failures
            );
            for (name, n) in &c.embedded_sources {
                println!("  встроено в {name}: {n}");
            }
            println!(
                "переведено: {} / {}  (не переведено: {}, из кеша: {})",
                c.translated, c.carved, c.failed, c.from_cache
            );
            for (e, n) in &c.by_engine {
                println!("  движок {e}: {n}");
            }
            println!(
                "  спасено следующими движками каскада: {}",
                c.rescued_by_cascade
            );
            for (s, sc) in &c.by_stage {
                println!(
                    "  {s}: {}/{} (ошибок {})",
                    sc.translated, sc.total, sc.failed
                );
            }
            for (r, n) in c.failure_reasons.iter().take(15) {
                println!("  причина x{n}: {r}");
            }
            println!("кеш: {}", c.cache_dir);
            println!(
                "время: {:.1} c (сканирование {:.1} c)",
                c.seconds_total, c.seconds_scan
            );
            let summary = crate::pipeline::work_root().join("shader-census.json");
            if let Ok(t) = serde_json::to_string_pretty(&c) {
                let _ = std::fs::write(&summary, t);
            }
            0
        }
        Err(e) => {
            eprintln!("compile-shaders: {e}");
            1
        }
    }
}

/// Before a launch: makes sure the shader cache for this translator build and GPU
/// profile is complete, compiling the archive when it is not. Returns the cache folder
/// handed to the shim as `XBS_SHADER_CACHE`.
pub fn ensure_cache(root: &std::path::Path, gpu_profile: &str) -> Option<PathBuf> {
    let host = if gpu_profile == "amd" {
        xbs_shader::HostSettings::AMD
    } else {
        xbs_shader::HostSettings::NVIDIA
    };
    host.apply();
    let dir = cache_root().join(xbs_shader::fingerprint(true));
    if let Ok(text) = std::fs::read_to_string(dir.join("census.json")) {
        if let Some(v) = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .filter(|v| v.get("embedded").is_some())
        {
            println!(
                "shader cache:     {} / {} translated ({})",
                v["translated"],
                v["carved"],
                dir.display()
            );
            return Some(dir);
        }
    }
    let archive = root.join("shaders.rpf");
    if !archive.is_file() || std::env::var_os("XBS_SKIP_SHADER_COMPILE").is_some() {
        return dir.is_dir().then_some(dir);
    }
    println!(
        "shader cache:     compiling {} (first launch only)…",
        archive.display()
    );
    // Supervised: the compile runs as a child `compile-shaders`, and a child that prints
    // nothing for STALL is killed. Its unfinished shaders are quarantined by the next
    // child, which resumes from the cache. A broken shader costs one stall, not hours.
    const STALL: std::time::Duration = std::time::Duration::from_secs(60);
    const ATTEMPTS: usize = 8;
    let Ok(me) = std::env::current_exe() else {
        return None;
    };
    let gpu = if gpu_profile == "amd" {
        Some("--amd")
    } else {
        None
    };
    for attempt in 1..=ATTEMPTS {
        let mut cmd = std::process::Command::new(&me);
        cmd.arg("compile-shaders").arg(&archive);
        if let Some(g) = gpu {
            cmd.arg(g);
        }
        cmd.stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let Ok(mut child) = cmd.spawn() else {
            return None;
        };
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        if let Some(out) = child.stdout.take() {
            std::thread::spawn(move || {
                use std::io::BufRead;
                for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            });
        }
        let mut last_shown = 0usize;
        let stalled = loop {
            match rx.recv_timeout(STALL) {
                Ok(line) => {
                    let t = line.trim();
                    if let Some((n, total)) = t.split_once('/') {
                        if let (Ok(n), Ok(_)) = (n.parse::<usize>(), total.parse::<usize>()) {
                            if n >= last_shown + 5000 {
                                last_shown = n;
                                println!("                  {t}");
                            }
                            continue;
                        }
                    }
                    if t.starts_with("переведено") || t.starts_with("время") {
                        println!("shader cache:     {t}");
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break false,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break true,
            }
        };
        if stalled {
            let _ = child.kill();
            let _ = child.wait();
            println!(
                "shader cache:     no progress for {} s: stuck shaders quarantined, resuming (attempt {attempt}/{ATTEMPTS})",
                STALL.as_secs()
            );
            continue;
        }
        let ok = child.wait().map(|s| s.success()).unwrap_or(false);
        if ok && dir.join("census.json").is_file() {
            return Some(dir);
        }
        println!("shader cache:     compile ended without a census (attempt {attempt}/{ATTEMPTS})");
    }
    dir.is_dir().then_some(dir)
}
