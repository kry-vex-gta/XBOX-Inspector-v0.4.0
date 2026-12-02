//! The engine path: the default way `Inspector.exe` starts the title.
//!
//! `Inspector.exe` carries the VIctory-NVIDIA runtime (GPL-3.0-or-later, built from
//! `ggg/VIctory-NVIDIA-main` with this workspace's toolchain) inside itself. The
//! runtime is a loader: it maps `game_scarlett_master.exe` into its own process,
//! serves the console modules (memory, DirectStorage, XApu, GameInput…) in
//! process and translates the title's command lists and shaders to Direct3D 12.
//! It is the piece that gets past the render barrier our shim path stops at.
//!
//! What this module adds on top of the runtime:
//! - one file: the runtime is written, hash-verified, to
//!   `%LOCALAPPDATA%\XBOX-Inspector\runtime\<sha>\victory.exe`; nothing is written
//!   into the game folder;
//! - a supervised shader precompile before the first play (`victory shaders`): a
//!   child that prints nothing for `STALL` is killed and restarted, and the
//!   runtime resumes from its cache. A broken shader costs one stall, not hours;
//! - a policy that never turns on frame generation (`--framegen` is never passed,
//!   and every frame-generation switch is removed from the child's environment),
//!   at native resolution with no upscaler unless asked (`--dlss off`);
//! - FPS measured from the runtime's own once-every-5-s presentation counters
//!   (`victory_gpu::host: N fps`), reported per phase in
//!   `%LOCALAPPDATA%\XBOX-Inspector\work\play-<ms>\fps-report.json`.

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// XBOX-Inspector's engine: one runtime, built from `engine/` in this
/// repository, made of modules of every project (see `engine/MODULES.md`):
/// the VIctory-NVIDIA skeleton (loader, HLE, D3D12 translation), foxhound's
/// textures in the PC's memory and held picture, belobug's renderer ports,
/// mandy's and the forks' shader translators (`compile-shaders`), and our
/// own driver-out-of-memory deferral, memory governor and window name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Xbs,
}

impl Engine {
    pub const ALL: [Engine; 1] = [Engine::Xbs];

    pub fn name(self) -> &'static str {
        "xbs-engine"
    }

    pub fn from_name(n: &str) -> Option<Engine> {
        matches!(
            n.to_ascii_lowercase().as_str(),
            "xbs-engine" | "xbs" | "engine"
        )
        .then_some(Engine::Xbs)
    }

    fn bytes(self) -> &'static [u8] {
        include_bytes!("../assets/xbs-engine.exe")
    }

    /// The engine takes settings by `--set` with its `play` command.
    fn has_play(self) -> bool {
        true
    }

    /// The precompile command: every shader translated, then the pipelines made.
    fn precompile_verb(self) -> &'static str {
        "preload"
    }
}

/// The one engine.
pub fn auto_engine() -> Engine {
    Engine::Xbs
}

/// No output for this long during the shader precompile: the child is restarted.
/// The last shaders of the archive are the hardest: a run measured gaps of
/// 92 and 128 s between progress lines while still working, so the line is
/// well above them. A hang costs at most this, then the runtime resumes from
/// its cache.
const STALL: Duration = Duration::from_secs(900);
const PRECOMPILE_ATTEMPTS: usize = 6;

/// Switches that would turn frame generation on in the runtime.
const FRAME_GENERATION_SWITCHES: &[&str] = &[
    "VICTORY_FRAMEGEN",
    "VICTORY_FG",
    "VICTORY_FG_TYPE",
    "VICTORY_FRAME_GENERATION",
    "VICTORY_MFG",
    "VICTORY_DLSSG",
    "DLSSG",
    "FSR3_FG",
];

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn local_root() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("XBOX-Inspector")
}

/// Writes the embedded runtime once per build and verifies it on every start.
pub fn materialize(engine: Engine) -> Result<PathBuf, String> {
    let bytes = engine.bytes();
    let hash = sha256_hex(bytes);
    let dir = local_root()
        .join("runtime")
        .join(format!("{}-{}", engine.name(), &hash[..16]));
    // Named after the tool: the taskbar and Task Manager show the file name.
    let exe = dir.join("Inspector.exe");
    let good = std::fs::read(&exe).is_ok_and(|b| sha256_hex(&b) == hash);
    if !good {
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let tmp = dir.join("Inspector.exe.tmp");
        std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
        let back = std::fs::read(&tmp).map_err(|e| e.to_string())?;
        if sha256_hex(&back) != hash {
            let _ = std::fs::remove_file(&tmp);
            return Err("runtime copy does not match the embedded bytes".into());
        }
        let _ = std::fs::remove_file(&exe);
        std::fs::rename(&tmp, &exe).map_err(|e| format!("{}: {e}", exe.display()))?;
    }
    Ok(exe)
}

pub fn runtime_hash(engine: Engine) -> String {
    sha256_hex(engine.bytes())
}

#[derive(Debug, Clone)]
pub struct PlayOptions {
    pub res: String,
    pub dlss: String,
    pub fps_cap: u32,
    /// Stop the title after this long (measurement runs); `None`: until it exits.
    pub seconds: Option<u64>,
    /// The title's own `-skipToIIS`: opening scenes run through quickly.
    pub skip_intro: bool,
    /// `VICTORY_KEYS` script (`<seconds>:<key>,…`) for unattended measurement.
    pub keys: Option<String>,
    pub precompile: bool,
    pub extra: Vec<(String, String)>,
    /// `None`: [`auto_engine`].
    pub engine: Option<Engine>,
}

impl Default for PlayOptions {
    fn default() -> Self {
        PlayOptions {
            // The console's own scheme: the scene at 1920x1080, brought to
            // 2560x1440 by the title's own upscaler (no frame generation).
            // Run 5 against run 4: median 11.7 against 10.6 FPS in the world.
            res: "1080to1440".into(),
            dlss: "off".into(),
            fps_cap: 1000,
            seconds: None,
            skip_intro: false,
            keys: None,
            precompile: true,
            extra: Vec::new(),
            engine: None,
        }
    }
}

fn strip_frame_generation(cmd: &mut Command) {
    for name in FRAME_GENERATION_SWITCHES {
        cmd.env_remove(name);
    }
    for (k, _) in std::env::vars() {
        let up = k.to_ascii_uppercase();
        if up.starts_with("VICTORY_") && (up.contains("FRAMEGEN") || up.contains("_FG")) {
            cmd.env_remove(&k);
        }
    }
}

/// Supervised `victory preload <package>`: every shader translated, then the
/// pipelines made ahead into the driver cache and the pipeline library, so the
/// intro does not stall on pipeline creation. Done once per runtime build; a
/// stopped preload resumes where it was.
fn precompile(engine: Engine, exe: &Path, root: &Path) {
    let marker = exe.with_file_name("shaders-precompiled.txt");
    if marker.is_file() {
        println!("shaders:          already precompiled for this runtime build");
        return;
    }
    println!("shaders:          precompiling every shader of the package (first start only)…");
    let started = Instant::now();
    for attempt in 1..=PRECOMPILE_ATTEMPTS {
        let mut cmd = Command::new(exe);
        cmd.arg(engine.precompile_verb()).arg(root);
        // On an 8 GB card the driver runs out of memory making many pipelines at once.
        let v = vram_mib();
        if v > 0 && v <= 8 * 1024 + 512 && engine.has_play() {
            cmd.args(["--jobs", "4"]);
        }
        cmd.current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        strip_frame_generation(&mut cmd);
        let Ok(mut child) = cmd.spawn() else {
            println!(
                "shaders:          the runtime did not start; shaders will be made while playing"
            );
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        for pipe in [
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(pipe).lines().map_while(Result::ok) {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let mut shown = Instant::now();
        let stalled = loop {
            match rx.recv_timeout(STALL) {
                Ok(line) => {
                    if shown.elapsed() > Duration::from_secs(10) {
                        shown = Instant::now();
                        let clean = strip_ansi(&line);
                        println!(
                            "                  {}",
                            clean.chars().take(150).collect::<String>()
                        );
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
                "shaders:          no progress for {} s: restarting where it stopped (attempt {attempt}/{PRECOMPILE_ATTEMPTS})",
                STALL.as_secs()
            );
            continue;
        }
        let ok = child.wait().is_ok_and(|s| s.success());
        if ok {
            let _ = std::fs::write(
                &marker,
                format!("precompiled in {:.0} s\n", started.elapsed().as_secs_f64()),
            );
            println!(
                "shaders:          done in {:.0} s",
                started.elapsed().as_secs_f64()
            );
            return;
        }
        println!("shaders:          the precompile ended with an error (attempt {attempt}/{PRECOMPILE_ATTEMPTS})");
    }
    println!("shaders:          left to be made while playing");
}

/// Before a start: what else holds the memory the title needs. Measured in run
/// 20261202-162023 on this PC: two Python processes held ~27 GB of commit and one
/// of them, with another game and the browsers, most of the 8 GB card; the world
/// then waited 10 s a frame on a texture queue with no room. Nothing is closed
/// here; the user is told what to close.
pub fn preflight() {
    let ps = "Get-Process | Where-Object { $_.PrivateMemorySize64 -gt 1.5GB -and $_.Name -notmatch '^(victory|Inspector|XBOX-Inspector|MsMpEng|Memory Compression)$' } | Sort-Object PrivateMemorySize64 -Descending | ForEach-Object { '{0} (pid {1}): {2:N1} GB' -f $_.Name, $_.Id, ($_.PrivateMemorySize64/1GB) }";
    let heavy = Command::new("powershell")
        .args(["-NoProfile", "-Command", ps])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let vram_used = Command::new("nvidia-smi")
        .args([
            "--query-gpu=memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|t| {
            let mut it = t
                .lines()
                .next()?
                .split(',')
                .map(|v| v.trim().parse::<u64>().ok());
            Some((it.next()??, it.next()??))
        });
    let lines: Vec<&str> = heavy.lines().filter(|l| !l.trim().is_empty()).collect();
    if !lines.is_empty() {
        println!("preflight:        other programs hold memory the title needs (close them for the 3D scene):");
        for l in &lines {
            println!("                  - {l}");
        }
    }
    if let Some((used, total)) = vram_used {
        if total > 0 && used * 100 / total > 25 {
            println!(
                "preflight:        the graphics card already has {used} of {total} MiB in use before the title starts; close other games, GPU compute (Python/AI) and browsers"
            );
        }
    }
}

/// Local VRAM in MiB of the first NVIDIA card (`nvidia-smi`), 0 when unknown.
fn vram_mib() -> u64 {
    Command::new("nvidia-smi")
        .args(["--query-gpu=memory.total", "--format=csv,noheader,nounits"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|t| t.lines().next().and_then(|l| l.trim().parse().ok()))
        .unwrap_or(0)
}

/// Switches for this PC that keep the picture (Series X, no upscaler) and fit it in
/// memory. Measured upstream on an 8 GB RTX 3060 Ti with 32 GB of RAM
/// (VIctory-NVIDIA docs/windows-memory.md): eight pipeline workers ran the
/// driver out of memory while the world loaded (our run on the RTX 5060: 1,261
/// pipelines refused with E_OUTOFMEMORY); two workers, a 1,536 MiB target
/// reserve and synchronous recording drew the 3D scene.
pub fn rig_switches() -> Vec<(&'static str, String)> {
    let vram = vram_mib();
    let mut out = Vec::new();
    if vram > 0 && vram <= 8 * 1024 + 512 {
        // Pipeline workers by the commit free now: two only when it is short
        // (they ran the driver out of memory then); more make a new place's
        // pipelines sooner (run 20261202-173642: 558 waited, 2,632 draws a
        // frame dropped, with 36 GB of commit free and two workers).
        let workers = match free_commit_gb() {
            Some(gb) if gb >= 24 => 6,
            Some(gb) if gb >= 12 => 4,
            _ => 2,
        };
        out.push(("VICTORY_PIPELINE_WORKERS", workers.to_string()));
        // Leave the card headroom: past its budget Windows moves memory out
        // blindly (6 GB went to shared memory in the same run); under this
        // line the textures that do not fit go to the PC's memory on purpose.
        out.push(("VICTORY_TEXTURE_ROOM_PERCENT", "80".to_string()));
        // Empty texture blocks kept for later: up to 64 (4 GiB) while the card
        // is under 85 %; run 20261202-174701 held 896 MB of them while the
        // card was over its budget. Four, scaled to the budget.
        out.push(("VICTORY_SPARE_BLOCKS", "4".to_string()));
        out.push(("VICTORY_SPARE_SCALE", "1".to_string()));
        out.push(("VICTORY_CARD_ROOM_FOR_TARGETS_MB", "1536".to_string()));
        out.push(("VICTORY_THIN", "0".to_string()));
        out.push(("VICTORY_JOIN_PARTS", "1".to_string()));
    } else if vram > 0 && vram <= 12 * 1024 + 512 {
        out.push(("VICTORY_PIPELINE_WORKERS", "4".to_string()));
    }
    if vram > 0 && vram <= 12 * 1024 + 512 {
        out.extend(memory_governor(vram, vram_free_mib()));
    }
    // The title's stores into its descriptor heap are hooked and say which
    // slots they wrote, instead of 400,000 slots compared every frame.
    // Run 6 against run 5 (same 1080-to-1440 picture): median 14.6 against
    // 11.7 FPS, and no collapse at the end of the run.
    out.push(("VICTORY_HEAP_HOOKS", "1".to_string()));
    // Acid-green and electric-cyan blotches on floors and walls (seen in the
    // prison yard on this PC): what the screen probes' memory held where the
    // title's rays found nothing. The engine's own scrub drops those spikes and
    // the indirect-light estimate takes their place; daylight, sky, water,
    // warm lamps and foliage stay within its channel ratios.
    out.push(("VICTORY_AMBIENT_CHROMA_SCRUB", "1".to_string()));
    out
}

/// System commit free now, in GiB (`GlobalMemoryStatusEx`'s available page file).
fn free_commit_gb() -> Option<u64> {
    let out = Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "[math]::Floor((Get-CimInstance Win32_OperatingSystem).FreeVirtualMemory / 1MB)",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// Free local VRAM in MiB as the driver reports it now (`nvidia-smi`), 0 when unknown.
fn vram_free_mib() -> u64 {
    Command::new("nvidia-smi")
        .args(["--query-gpu=memory.free", "--format=csv,noheader,nounits"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|t| t.lines().next().and_then(|l| l.trim().parse().ok()))
        .unwrap_or(0)
}

/// XBOX-Inspector's memory governor for cards of 12 GB and less: the world's
/// textures do not all fit, so the engine's three levers are set from what the
/// card has free at the start, none of which lowers the picture:
/// - textures that find no room are made in the PC's memory and read over the
///   bus (foxhound's module), not left black;
/// - idle textures shown by slots are let go under pressure and made again at
///   their next use (`VICTORY_SLOT_EVICT`, the engine's own);
/// - copies of textures idle for seconds are let go past a soft line sized to
///   the card's free memory less the render-target reserve
///   (`VICTORY_TEXTURE_SOFT_MB`: it never refuses a new copy, unlike a hard
///   budget, which turned scenes black).
pub fn memory_governor(vram: u64, free: u64) -> Vec<(&'static str, String)> {
    // From the card's whole size, not from what happens to be free at the
    // start: another program's passing use set a 1,024 MB line in run
    // 20261202-171821, and the engine let go of textures the scene drew with.
    let usable = if free > 0 {
        free.max(vram * 3 / 4).min(vram)
    } else {
        vram * 7 / 8
    };
    let soft = usable.saturating_sub(1536 + 512).max(vram * 5 / 8);
    vec![
        ("VICTORY_TEXTURES_IN_PC", "1".to_string()),
        ("VICTORY_TEXTURES_BACK", "1".to_string()),
        ("VICTORY_FIRST_HOLD", "1".to_string()),
        ("VICTORY_SLOT_EVICT", "1".to_string()),
        ("VICTORY_SLOT_EVICT_PERCENT", "85".to_string()),
        ("VICTORY_TEXTURE_SOFT_MB", soft.to_string()),
    ]
}

pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            for d in it.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// One presentation counter of the runtime: `… victory_gpu::host: 580.6 fps, 1.7 ms/frame (…), 14 draws/frame …`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct FpsSample {
    pub time: String,
    pub fps: f64,
    pub ms_per_frame: f64,
    pub draws_per_frame: f64,
}

pub fn parse_fps_line(line: &str) -> Option<FpsSample> {
    let clean = strip_ansi(line);
    let at = clean.find("victory_gpu::host: ")?;
    let rest = &clean[at + "victory_gpu::host: ".len()..];
    let (fps, rest) = rest.split_once(" fps, ")?;
    let fps: f64 = fps.trim().parse().ok()?;
    let (ms, rest) = rest.split_once(" ms/frame")?;
    let ms: f64 = ms.trim().parse().ok()?;
    let draws = rest
        .split_once(" draws/frame")
        .and_then(|(head, _)| head.rsplit([' ', ',']).next())
        .and_then(|d| d.trim().parse().ok())
        .unwrap_or(0.0);
    Some(FpsSample {
        time: clean.split_whitespace().next().unwrap_or("").to_string(),
        fps,
        ms_per_frame: ms,
        draws_per_frame: draws,
    })
}

/// A run's samples split into the phase before the 3D world and the world.
/// The world is recognised by its draw load: the intro, legal screens and menus
/// draw a few dozen calls a frame, the 3D scene hundreds to thousands.
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct PhaseFps {
    pub samples: usize,
    pub min: f64,
    pub median: f64,
    pub max: f64,
}

fn phase(v: &[f64]) -> PhaseFps {
    if v.is_empty() {
        return PhaseFps::default();
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    PhaseFps {
        samples: s.len(),
        min: s[0],
        median: s[s.len() / 2],
        max: s[s.len() - 1],
    }
}

pub const WORLD_DRAWS: f64 = 200.0;

/// Under this rate with a menu's draw load, the title is loading, not showing a menu.
/// (A menu stalling on pipeline creation was measured at 31 FPS in the first run.)
pub const LOAD_FPS: f64 = 10.0;

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct FpsReport {
    pub frame_generation: &'static str,
    pub measured_from: &'static str,
    pub before_3d: PhaseFps,
    pub world_3d: PhaseFps,
    pub reached_3d: bool,
    /// Counters during the world load (after the menus, before the 3D scene).
    pub loading_samples: usize,
    pub targets: serde_json::Value,
    pub samples: Vec<FpsSample>,
}

pub fn report(samples: Vec<FpsSample>) -> FpsReport {
    // Samples while loading (a handful of draws after the world was seen) count to the world.
    // A counter with no draws is a loading pause with nothing presented, not a frame rate.
    let samples: Vec<FpsSample> = samples
        .into_iter()
        .filter(|s| s.draws_per_frame > 0.0)
        .collect();
    // The intro and menus end where the world load begins: the first counter under
    // LOAD_FPS (a load stalls presenting). After it, counters with a
    // world's draw load are the 3D scene; the rest is the load itself.
    let load_start = samples
        .iter()
        .position(|s| s.fps < LOAD_FPS)
        .unwrap_or(samples.len());
    // The world comes after the intro and menus: a heavy counter before them
    // (the start, while the engine sets up) is not the 3D scene.
    let menu_seen = samples
        .iter()
        .position(|s| s.draws_per_frame < WORLD_DRAWS && s.fps >= LOAD_FPS)
        .unwrap_or(0);
    let first_world = samples
        .iter()
        .enumerate()
        .skip(menu_seen.max(load_start.min(samples.len())))
        .find(|(_, s)| s.draws_per_frame >= WORLD_DRAWS)
        .map(|(i, _)| i);
    let load_start = samples[menu_seen..]
        .iter()
        .position(|s| s.fps < LOAD_FPS)
        .map_or(samples.len(), |i| i + menu_seen);
    let before: Vec<f64> = samples[menu_seen
        ..load_start
            .min(first_world.unwrap_or(usize::MAX))
            .max(menu_seen)]
        .iter()
        .map(|s| s.fps)
        .collect();
    let world: Vec<f64> = match first_world {
        Some(i) => samples[i..]
            .iter()
            .filter(|s| s.draws_per_frame >= WORLD_DRAWS)
            .map(|s| s.fps)
            .collect(),
        None => Vec::new(),
    };
    let loading = samples.len().saturating_sub(before.len() + world.len());
    let before_3d = phase(&before);
    let world_3d = phase(&world);
    let ladder: Vec<serde_json::Value> = [1.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0, 45.0, 60.0]
        .iter()
        .map(|t| serde_json::json!({"target": t, "met_by_median": world_3d.samples > 0 && world_3d.median >= *t}))
        .collect();
    FpsReport {
        frame_generation: "disabled",
        measured_from: "runtime presentation counters (victory_gpu::host, every 5 s)",
        reached_3d: first_world.is_some(),
        loading_samples: loading,
        targets: serde_json::json!({
            "before_3d_min_60": before_3d.samples > 0 && before_3d.min >= 60.0,
            "world_ladder": ladder,
        }),
        before_3d,
        world_3d,
        samples,
    }
}

/// `Inspector.exe play [package] [--res 1440|1080to1440|4k] [--dlss off|dlaa|quality|…]
/// [--fps N] [--seconds N] [--skip-intro] [--keys SCRIPT] [--no-precompile] [--set NAME=VALUE]`
pub fn play_command(args: &[String]) -> i32 {
    let mut opts = PlayOptions::default();
    let mut root: Option<PathBuf> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--res" => opts.res = it.next().cloned().unwrap_or(opts.res),
            "--dlss" => opts.dlss = it.next().cloned().unwrap_or(opts.dlss),
            "--fps" => {
                opts.fps_cap = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(opts.fps_cap)
            }
            "--seconds" => opts.seconds = it.next().and_then(|v| v.parse().ok()),
            "--skip-intro" => opts.skip_intro = true,
            "--keys" => opts.keys = it.next().cloned(),
            "--no-precompile" => opts.precompile = false,
            "--engine" => {
                let name = it.next().cloned().unwrap_or_default();
                if name != "auto" {
                    match Engine::from_name(&name) {
                        Some(e) => opts.engine = Some(e),
                        None => {
                            eprintln!("unknown engine {name}: xbs-engine");
                            return 2;
                        }
                    }
                }
            }
            "--set" => {
                if let Some((k, v)) = it.next().and_then(|kv| kv.split_once('=')) {
                    opts.extra.push((k.to_string(), v.to_string()));
                }
            }
            "--framegen" | "--framegen-ready" => {
                eprintln!("frame generation is not offered: frames shown must be frames rendered");
                return 2;
            }
            other => root = Some(PathBuf::from(other)),
        }
    }
    let root = root.or_else(package_folder).unwrap_or_default();
    play(&root, &opts)
}

/// The package folder: the folder `Inspector.exe` sits in, else the current folder.
pub fn package_folder() -> Option<PathBuf> {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    [beside, std::env::current_dir().ok()]
        .into_iter()
        .flatten()
        .find(|d| d.join("game_scarlett_master.exe").is_file())
}

pub fn play(root: &Path, opts: &PlayOptions) -> i32 {
    play_measured(root, opts).0
}

/// [`play`], also returning the run's FPS report.
pub fn play_measured(root: &Path, opts: &PlayOptions) -> (i32, Option<FpsReport>) {
    let game = root.join("game_scarlett_master.exe");
    if !game.is_file() {
        eprintln!(
            "game_scarlett_master.exe not found in {}: put Inspector.exe into the game folder",
            root.display()
        );
        return (3, None);
    }
    println!("XBOX-Inspector · engine");
    println!("package:          {}", root.display());
    preflight();
    let engine = opts.engine.unwrap_or_else(auto_engine);
    println!("engine:           {}", engine.name());
    let exe = match materialize(engine) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("runtime: {e}");
            return (4, None);
        }
    };
    println!(
        "runtime:          {} ({})",
        exe.display(),
        &runtime_hash(engine)[..16]
    );
    println!(
        "picture:          --res {} · upscaler {} · frame cap {} · frame generation OFF",
        opts.res, opts.dlss, opts.fps_cap
    );
    if opts.precompile {
        precompile(engine, &exe, root);
    }

    let run = local_root().join("work").join(format!(
        "play-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis())
    ));
    let _ = std::fs::create_dir_all(&run);
    let mut cmd = Command::new(&exe);
    if engine.has_play() {
        cmd.arg("play")
            .arg(&game)
            .args(["--res", &opts.res, "--dlss", &opts.dlss, "--fps"])
            .arg(opts.fps_cap.to_string());
    } else {
        cmd.arg("run")
            .arg(&game)
            .args(["--execute", "--console", "series-x"]);
    }
    // A switch: `--set` where the runtime has `play`, the environment otherwise.
    let set = |cmd: &mut Command, k: &str, v: &str| {
        if engine.has_play() {
            cmd.arg("--set").arg(format!("{k}={v}"));
        } else {
            cmd.env(k, v);
        }
    };
    cmd.current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    strip_frame_generation(&mut cmd);
    for (k, v) in rig_switches() {
        if !opts.extra.iter().any(|(e, _)| e.eq_ignore_ascii_case(k)) {
            println!("rig:              {k}={v}");
            set(&mut cmd, k, &v);
        }
    }
    if opts.skip_intro {
        cmd.env("VICTORY_SKIP_TO_IIS", "1");
    }
    if let Some(k) = &opts.keys {
        cmd.env("VICTORY_KEYS", k);
    }
    for (k, v) in &opts.extra {
        let up = k.to_ascii_uppercase();
        if up.contains("FRAMEGEN") || up.contains("_FG") {
            println!("ignored:          {k} (frame generation stays off)");
            continue;
        }
        set(&mut cmd, k, v);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("runtime: {e}");
            return (5, None);
        }
    };
    println!("process:          pid {}", child.id());
    let started = Instant::now();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    for pipe in [
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(pipe).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    let mut out_log = std::fs::File::create(run.join("runtime-output.log")).ok();
    let mut log_path: Option<PathBuf> = None;
    let mut samples = Vec::new();
    let exit;
    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(line) => {
                if let Some(f) = out_log.as_mut() {
                    use std::io::Write;
                    let _ = writeln!(f, "{}", strip_ansi(&line));
                }
                let clean = strip_ansi(&line);
                if log_path.is_none() {
                    if let Some(p) = clean.split("Log: ").nth(1) {
                        log_path = Some(PathBuf::from(p.trim()));
                        println!("runtime log:      {}", p.trim());
                    }
                }
                if let Some(s) = parse_fps_line(&clean) {
                    println!(
                        "fps:              {:7.1}  ({:.2} ms, {:.0} draws/frame)",
                        s.fps, s.ms_per_frame, s.draws_per_frame
                    );
                    samples.push(s);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                exit = child.wait().ok();
                break;
            }
        }
        if let Ok(Some(status)) = child.try_wait() {
            exit = Some(status);
            // drain what is left
            while let Ok(line) = rx.recv_timeout(Duration::from_millis(200)) {
                if let Some(s) = parse_fps_line(&line) {
                    samples.push(s);
                }
            }
            break;
        }
        if opts
            .seconds
            .is_some_and(|s| started.elapsed() >= Duration::from_secs(s))
        {
            println!(
                "measurement:      {} s reached, stopping the title",
                opts.seconds.unwrap_or(0)
            );
            let _ = child.kill();
            exit = child.wait().ok();
            break;
        }
    }
    // The runtime's own play log has every counter even when stdout is quiet.
    if let Some(p) = log_path.as_ref() {
        if let Ok(text) = std::fs::read_to_string(p) {
            let from_log: Vec<FpsSample> = text.lines().filter_map(parse_fps_line).collect();
            if from_log.len() > samples.len() {
                samples = from_log;
            }
        }
    }
    let r = report(samples);
    println!(
        "before 3D:        {} samples · min {:.1} · median {:.1} · max {:.1} FPS",
        r.before_3d.samples, r.before_3d.min, r.before_3d.median, r.before_3d.max
    );
    if r.reached_3d {
        println!(
            "3D world:         {} samples · min {:.1} · median {:.1} · max {:.1} FPS",
            r.world_3d.samples, r.world_3d.min, r.world_3d.median, r.world_3d.max
        );
    } else {
        println!("3D world:         not reached in this run");
    }
    let path = run.join("fps-report.json");
    if let Ok(t) = serde_json::to_string_pretty(&r) {
        let _ = std::fs::write(&path, t);
    }
    println!("report:           {}", path.display());
    (exit.and_then(|s| s.code()).unwrap_or(0), Some(r))
}

/// `Inspector.exe bench [package] [--seconds N]`: every embedded engine plays the
/// same start of the title for the same time, frame generation off, after its own
/// precompile. The engine with the best 3D median (else the best pre-3D minimum)
/// becomes `--engine auto`, kept in `workench.json`.
pub fn bench_command(args: &[String]) -> i32 {
    let mut seconds = 900u64;
    let mut root: Option<PathBuf> = None;
    let mut only: Vec<Engine> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--seconds" => seconds = it.next().and_then(|v| v.parse().ok()).unwrap_or(seconds),
            "--engine" => only.extend(it.next().and_then(|n| Engine::from_name(n))),
            other => root = Some(PathBuf::from(other)),
        }
    }
    let Some(root) = root.or_else(package_folder) else {
        eprintln!("bench: put Inspector.exe into the game folder");
        return 3;
    };
    let engines = if only.is_empty() {
        Engine::ALL.to_vec()
    } else {
        only
    };
    let mut rows = Vec::new();
    for engine in engines {
        println!(
            "
=== bench: {} ({} s) ===",
            engine.name(),
            seconds
        );
        let opts = PlayOptions {
            engine: Some(engine),
            seconds: Some(seconds),
            ..PlayOptions::default()
        };
        let (code, report) = play_measured(&root, &opts);
        let r = report.unwrap_or_default();
        rows.push(serde_json::json!({
            "engine": engine.name(),
            "exit": code,
            "reached_3d": r.reached_3d,
            "before_3d": r.before_3d,
            "world_3d": r.world_3d,
        }));
    }
    let score = |v: &serde_json::Value| {
        let world = v["world_3d"]["median"].as_f64().unwrap_or(0.0);
        let before = v["before_3d"]["min"].as_f64().unwrap_or(0.0);
        if v["reached_3d"].as_bool() == Some(true) {
            1.0e6 + world
        } else {
            before
        }
    };
    let best = rows
        .iter()
        .max_by(|a, b| score(a).total_cmp(&score(b)))
        .and_then(|v| v["engine"].as_str())
        .unwrap_or("nvidia")
        .to_string();
    let out = serde_json::json!({"best": best, "seconds": seconds, "frame_generation": "disabled", "engines": rows});
    let path = local_root().join("work").join("bench.json");
    let _ = std::fs::write(
        &path,
        serde_json::to_string_pretty(&out).unwrap_or_default(),
    );
    println!(
        "
best engine:      {best}  ({})",
        path.display()
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_runtime_counter() {
        let line = "\u{1b}[2m2026-12-02T16:05:23.769718Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m \u{1b}[2mvictory_gpu::host\u{1b}[0m\u{1b}[2m:\u{1b}[0m 580.6 fps, 1.7 ms/frame (0.2 preparing: copies 0.0 ms 0.0 MB), 11 draws/frame, dropped 0";
        let s = parse_fps_line(line).unwrap();
        assert_eq!(s.fps, 580.6);
        assert_eq!(s.ms_per_frame, 1.7);
        assert_eq!(s.draws_per_frame, 11.0);
    }

    #[test]
    fn splits_phases_by_draw_load() {
        let mk = |fps, draws| FpsSample {
            time: String::new(),
            fps,
            ms_per_frame: 0.0,
            draws_per_frame: draws,
        };
        let r = report(vec![
            mk(580.0, 14.0),
            mk(560.0, 20.0),
            mk(0.1, 60.0),
            mk(24.0, 2500.0),
            mk(30.0, 3000.0),
        ]);
        assert_eq!(r.loading_samples, 1);
        assert!(r.reached_3d);
        assert_eq!(r.before_3d.min, 560.0);
        assert_eq!(r.world_3d.samples, 2);
        assert_eq!(r.world_3d.max, 30.0);
    }

    #[test]
    fn a_stalled_world_load_is_not_counted_as_the_menu() {
        let mk = |fps, draws| FpsSample {
            time: String::new(),
            fps,
            ms_per_frame: 0.0,
            draws_per_frame: draws,
        };
        let r = report(vec![
            mk(743.0, 14.0),
            mk(74.0, 10.0),
            mk(4.7, 9.0),
            mk(0.1, 120.0),
        ]);
        assert!(!r.reached_3d);
        assert_eq!(r.before_3d.samples, 2);
        assert_eq!(r.before_3d.min, 74.0);
        assert_eq!(r.loading_samples, 2);
    }

    #[test]
    fn governor_sizes_the_soft_line_from_free_memory() {
        let g = memory_governor(8151, 6500);
        let soft: u64 = g
            .iter()
            .find(|(k, _)| *k == "VICTORY_TEXTURE_SOFT_MB")
            .unwrap()
            .1
            .parse()
            .unwrap();
        assert_eq!(soft, (6500u64 - 2048).max(8151 * 5 / 8));
        let tight = memory_governor(8151, 900);
        let soft: u64 = tight
            .iter()
            .find(|(k, _)| *k == "VICTORY_TEXTURE_SOFT_MB")
            .unwrap()
            .1
            .parse()
            .unwrap();
        assert!(
            soft >= 8151 * 5 / 8,
            "a busy card at the start must not shrink the line: {soft}"
        );
        assert!(g
            .iter()
            .any(|(k, v)| *k == "VICTORY_TEXTURES_IN_PC" && v == "1"));
    }

    #[test]
    fn a_heavy_counter_at_the_start_is_not_the_world() {
        let mk = |fps, draws| FpsSample {
            time: String::new(),
            fps,
            ms_per_frame: 0.0,
            draws_per_frame: draws,
        };
        let r = report(vec![
            mk(3.5, 764.0),
            mk(712.0, 14.0),
            mk(409.0, 8.0),
            mk(1.0, 9.0),
            mk(2.4, 105.0),
            mk(0.2, 403.0),
        ]);
        assert_eq!(r.before_3d.samples, 2);
        assert_eq!(r.before_3d.min, 409.0);
        assert_eq!(r.world_3d.samples, 1);
        assert_eq!(r.world_3d.max, 0.2);
    }

    #[test]
    fn non_counter_lines_are_ignored() {
        assert!(parse_fps_line("victory_gpu::list::thin: list calls").is_none());
    }
}
