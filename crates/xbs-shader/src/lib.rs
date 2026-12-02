//! The combined console shader recompiler.
//!
//! Upstream pieces:
//! - **leonida-shader** (mandy, GPL-3.0-or-later): GFX10 → DXIL translator, the primary engine;
//! - **victory-shader** (VIctory-xmem, GPL-3.0-or-later): a separately evolved fork of the same
//!   translator with its own fixes (raw loads, int64, wave regressions, shadow masks), the second engine;
//! - mandy's `shader_carve.py`, ported to Rust in [`carve`].
//!
//! Our layer:
//! - parallel carving of `shaders.rpf` (sequential header scan, parallel inflate);
//! - de-duplication by container content: identical containers are translated once;
//! - a cascade: leonida → victory. Each engine's output must pass `dxil.dll` validation,
//!   which also signs it. An engine whose output the validator refuses does not count, and
//!   the next engine gets the shader;
//! - isolation: a panicking engine fails one shader, not the run;
//! - a content-addressed cache keyed by SHA-256 of the console container, under a
//!   fingerprint of both engines' sources, the host settings and this layer's version;
//! - a census: per stage, per engine, failure reasons, timings.
//!
//! Nothing here touches the game's files: the archive is only read.

pub mod carve;

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

/// Bumped whenever the cascade or the cache layout changes.
pub const LAYER_VERSION: &str = "xbs-shader/1";

/// Host settings of the NVIDIA desktop path (as in mandy's NVIDIA run):
/// waves of 32, a view heap of 2^21 slots with raw twins, no RDNA shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostSettings {
    pub max_wave: u32,
    pub raw_views: u32,
    pub view_heap_limit: u32,
    pub rdna: bool,
}

impl HostSettings {
    pub const NVIDIA: HostSettings = HostSettings {
        max_wave: 32,
        raw_views: 1 << 21,
        view_heap_limit: (1 << 21) - 1,
        rdna: false,
    };
    pub const AMD: HostSettings = HostSettings {
        max_wave: 64,
        raw_views: 1 << 21,
        view_heap_limit: (1 << 21) - 1,
        rdna: true,
    };

    /// Applies the settings to both engines (their settings are process-wide).
    pub fn apply(&self) {
        use leonida_shader::emit as l;
        use victory_shader::emit as v;
        l::set_host_max_wave(self.max_wave);
        l::set_raw_views(self.raw_views);
        l::set_view_heap_limit(self.view_heap_limit);
        l::set_host_rdna(self.rdna);
        v::set_host_max_wave(self.max_wave);
        v::set_raw_views(self.raw_views);
        v::set_view_heap_limit(self.view_heap_limit);
        v::set_host_rdna(self.rdna);
        for (wave, raw, limit, rdna) in [(self.max_wave, self.raw_views, self.view_heap_limit, self.rdna)] {
            nvidia_shader::emit::set_host_max_wave(wave);
            nvidia_shader::emit::set_raw_views(raw);
            nvidia_shader::emit::set_view_heap_limit(limit);
            nvidia_shader::emit::set_host_rdna(rdna);
            foxhound_shader::emit::set_host_max_wave(wave);
            foxhound_shader::emit::set_raw_views(raw);
            foxhound_shader::emit::set_view_heap_limit(limit);
            foxhound_shader::emit::set_host_rdna(rdna);
            belobug_shader::emit::set_host_max_wave(wave);
            belobug_shader::emit::set_raw_views(raw);
            belobug_shader::emit::set_view_heap_limit(limit);
            belobug_shader::emit::set_host_rdna(rdna);
            dexnom_shader::emit::set_host_max_wave(wave);
            dexnom_shader::emit::set_view_heap_limit(limit);
        }
    }
}

/// The cache fingerprint: both engines' build-time source hashes, the
/// switches leonida reads, the host settings and this layer's version.
/// Call after [`HostSettings::apply`].
pub fn fingerprint(validate: bool) -> String {
    let mut h = Sha256::new();
    h.update(LAYER_VERSION.as_bytes());
    h.update(leonida_shader::emit::translation_fingerprint());
    h.update(victory_shader::emit::SOURCE.as_bytes());
    // Every vendored engine's source, hashed by build.rs.
    h.update(env!("XBS_ENGINES_SOURCE_HASH").as_bytes());
    h.update([u8::from(validate)]);
    hex(&h.finalize()[..8])
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn content_hash(container: &[u8]) -> String {
    hex(&Sha256::digest(container))
}

/// Which engine produced a cached translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Engine {
    Leonida,
    Nvidia,
    Foxhound,
    Belobug,
    Victory,
    Dexnom,
}

impl Engine {
    /// Cascade order: the engine with the widest measured coverage first, then the
    /// forks from the newest (most fixes) to the oldest.
    pub const CASCADE: [Engine; 6] = [
        Engine::Leonida,
        Engine::Nvidia,
        Engine::Foxhound,
        Engine::Belobug,
        Engine::Victory,
        Engine::Dexnom,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Engine::Leonida => "leonida",
            Engine::Nvidia => "nvidia",
            Engine::Foxhound => "foxhound",
            Engine::Belobug => "belobug",
            Engine::Victory => "victory",
            Engine::Dexnom => "dexnom",
        }
    }

    pub fn from_name(name: &str) -> Option<Engine> {
        Engine::CASCADE.into_iter().find(|e| e.name() == name)
    }
}

/// A successful translation and what the host must bind for it.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Translated {
    pub engine: &'static str,
    pub stage: String,
    #[serde(skip)]
    pub dxil: Vec<u8>,
    pub validated: bool,
    /// (console user-data dword, root parameter, root kind, dword in parameter)
    pub user_data: Vec<(u32, u8, String, u32)>,
    pub user_data_dwords: u32,
    pub samplers: Vec<[u32; 4]>,
    pub root_cbvs: Vec<u8>,
    pub root_srvs: Vec<u8>,
    pub root_uavs: Vec<u8>,
}

macro_rules! from_host {
    ($engine:expr, $h:expr) => {{
        let h = $h;
        let user_data_dwords = h.user_data_dwords();
        Translated {
            engine: $engine.name(),
            stage: format!("{:?}", h.stage),
            user_data: h
                .user_data
                .iter()
                .map(|u| (u.index, u.slot, format!("{:?}", u.root), u.dword))
                .collect(),
            user_data_dwords,
            samplers: h.samplers.clone(),
            root_cbvs: h.root_cbvs.clone(),
            root_srvs: h.root_srvs.clone(),
            root_uavs: h.root_uavs.clone(),
            validated: false,
            dxil: h.dxil,
        }
    }};
}

/// Reads back the `engine: reason | engine: reason` text a failure is stored as.
pub fn parse_failure(text: &str) -> Vec<Attempt> {
    text.split(" | ")
        .map(|part| {
            let (engine, reason) = match part.split_once(": ") {
                Some((name, r)) if Engine::from_name(name).is_some() => {
                    (Engine::from_name(name).unwrap_or(Engine::Leonida), r)
                }
                _ => (Engine::Leonida, part),
            };
            Attempt {
                engine,
                reason: reason.to_string(),
            }
        })
        .collect()
}

/// Why one engine failed a shader.
#[derive(Debug, Clone)]
pub struct Attempt {
    pub engine: Engine,
    pub reason: String,
}

/// Shortens an engine error to a census key: offsets dropped, so the same
/// unsupported construct counts once.
pub fn reason_key(text: &str) -> String {
    let t = text.lines().next().unwrap_or("").trim();
    if let Some(rest) = t.strip_prefix("GFX10 code at ") {
        if let Some((_, tail)) = rest.split_once(": ") {
            return format!("gfx10: {tail}");
        }
    }
    let mut out = String::with_capacity(t.len());
    let mut last_digit = false;
    for ch in t.chars() {
        // Collapse numbers so per-instance values do not split the census.
        if ch.is_ascii_hexdigit() && last_digit || ch.is_ascii_digit() {
            if !last_digit {
                out.push('#');
            }
            last_digit = true;
        } else {
            last_digit = false;
            out.push(ch);
        }
    }
    out.chars().take(160).collect()
}

fn run_engine(engine: Engine, container: &[u8]) -> Result<Translated, String> {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match engine {
        Engine::Leonida => leonida_shader::emit::translate(container)
            .map(|h| from_host!(engine, h))
            .map_err(|e| e.to_string()),
        Engine::Victory => victory_shader::emit::translate(container)
            .map(|h| from_host!(engine, h))
            .map_err(|e| e.to_string()),
        Engine::Nvidia => nvidia_shader::emit::translate(container)
            .map(|h| from_host!(engine, h))
            .map_err(|e| e.to_string()),
        Engine::Foxhound => foxhound_shader::emit::translate(container)
            .map(|h| from_host!(engine, h))
            .map_err(|e| e.to_string()),
        Engine::Belobug => belobug_shader::emit::translate(container)
            .map(|h| from_host!(engine, h))
            .map_err(|e| e.to_string()),
        Engine::Dexnom => dexnom_shader::emit::translate(container)
            .map(|h| from_host!(engine, h))
            .map_err(|e| e.to_string()),
    }));
    match r {
        Ok(v) => v,
        Err(p) => {
            let msg = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".into());
            Err(format!("panic: {msg}"))
        }
    }
}

/// One worker's validator (each thread loads its own instance).
pub struct Checker {
    validator: Option<leonida_shader::emit::validator::Validator>,
}

impl Checker {
    pub fn new(validate: bool) -> Result<Self, String> {
        if !validate {
            return Ok(Checker { validator: None });
        }
        use leonida_shader::emit::validator::Validator;
        let v = Validator::load(Validator::default_path().as_deref())?;
        Ok(Checker { validator: Some(v) })
    }

    pub fn validating(&self) -> bool {
        self.validator.is_some()
    }

    /// Validates and signs `t.dxil` in place.
    fn check(&mut self, t: &mut Translated) -> Result<(), String> {
        let Some(v) = self.validator.as_mut() else {
            return Ok(());
        };
        let mut copy = t.dxil.clone();
        v.validate(&mut copy)?;
        t.dxil = copy;
        t.validated = true;
        Ok(())
    }
}

/// The cascade for one container.
pub fn translate(container: &[u8], checker: &mut Checker) -> Result<Translated, Vec<Attempt>> {
    let mut attempts = Vec::new();
    for engine in Engine::CASCADE {
        match run_engine(engine, container) {
            Ok(mut t) => match checker.check(&mut t) {
                Ok(()) => return Ok(t),
                Err(e) => attempts.push(Attempt {
                    engine,
                    reason: format!("invalid DXIL: {}", e.lines().next().unwrap_or("")),
                }),
            },
            Err(reason) => attempts.push(Attempt { engine, reason }),
        }
    }
    Err(attempts)
}

/// Options of a full compile.
#[derive(Debug, Clone)]
pub struct CompileOptions {
    pub archive: PathBuf,
    /// Binaries of the package whose embedded containers join the cache
    /// (executable, DLLs); read only.
    pub extra: Vec<PathBuf>,
    pub cache_root: PathBuf,
    pub threads: usize,
    pub validate: bool,
    pub limit: Option<usize>,
    pub host: HostSettings,
    /// Stack of each worker; the engines recurse over control flow.
    pub stack_bytes: usize,
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct StageCount {
    pub total: usize,
    pub translated: usize,
    pub failed: usize,
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct Census {
    pub archive: String,
    pub archive_bytes: u64,
    pub fingerprint: String,
    pub cache_dir: String,
    pub validated_with_dxil_dll: bool,
    pub threads: usize,
    pub carved: usize,
    /// Containers found uncompressed in the package's binaries.
    pub embedded: usize,
    pub embedded_sources: Vec<(String, usize)>,
    pub rejected_headers: usize,
    pub inflate_failures: usize,
    pub unique_containers: usize,
    pub translated: usize,
    pub failed: usize,
    pub from_cache: usize,
    pub by_engine: BTreeMap<String, usize>,
    pub by_stage: BTreeMap<String, StageCount>,
    pub failure_reasons: Vec<(String, usize)>,
    pub rescued_by_cascade: usize,
    /// Shaders whose translation hung in an earlier run and were refused for good.
    pub quarantined: usize,
    pub invalid_output_rejected: usize,
    pub seconds_scan: f64,
    pub seconds_total: f64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct IndexEntry {
    pub name: String,
    pub offset: usize,
    pub stage: Option<&'static str>,
    pub sm: Option<String>,
    pub hash: String,
    pub engine: Option<&'static str>,
    pub error: Option<String>,
}

enum Outcome {
    Done(Translated),
    Cached(String),
    Failed(Vec<Attempt>),
}

/// Carves, translates and caches every shader in the archive.
pub fn compile_all(
    opts: &CompileOptions,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<Census, String> {
    let t0 = Instant::now();
    opts.host.apply();
    let archive =
        std::fs::read(&opts.archive).map_err(|e| format!("{}: {e}", opts.archive.display()))?;
    let (mut candidates, rejected) = carve::scan(&archive);
    let mut sources = vec![archive];
    let mut embedded_sources = Vec::new();
    for path in &opts.extra {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let label = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let found = carve::scan_embedded(&bytes, sources.len(), &label);
        if !found.is_empty() {
            embedded_sources.push((label, found.len()));
            candidates.extend(found);
            sources.push(bytes);
        }
    }
    let archive = &sources[0];
    let seconds_scan = t0.elapsed().as_secs_f64();
    if let Some(n) = opts.limit {
        candidates.truncate(n);
    }
    let fp = fingerprint(opts.validate);
    let dir = opts.cache_root.join(&fp);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let quarantined = quarantine_unfinished(&dir);
    // Validators load before the workers start, so a missing dxil.dll fails the run early.
    if opts.validate {
        Checker::new(true)?;
    }

    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let index: Mutex<Vec<Option<IndexEntry>>> = Mutex::new(vec![None; candidates.len()]);
    // container hash → (claimed by a worker, outcome summary)
    let seen: Mutex<HashMap<String, Option<Result<&'static str, String>>>> =
        Mutex::new(HashMap::new());
    let stats = Mutex::new(Census::default());
    let reasons: Mutex<HashMap<String, usize>> = Mutex::new(HashMap::new());
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));

    std::thread::scope(|s| {
        for _ in 0..opts.threads.max(1) {
            let b = std::thread::Builder::new().stack_size(opts.stack_bytes);
            let _ = b.spawn_scoped(s, || {
                let mut checker = match Checker::new(opts.validate) {
                    Ok(c) => c,
                    Err(_) => return,
                };
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(c) = candidates.get(i) else { break };
                    let carved = match c.inflate(&sources[c.source]) {
                        Ok(x) => x,
                        Err(e) => {
                            stats.lock().unwrap().inflate_failures += 1;
                            index.lock().unwrap()[i] = Some(IndexEntry {
                                name: c.name.clone(),
                                offset: c.offset,
                                stage: None,
                                sm: None,
                                hash: String::new(),
                                engine: None,
                                error: Some(format!("carve: {e}")),
                            });
                            done.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                    };
                    let hash = content_hash(&carved.container);
                    let stage_key = carved.stage.unwrap_or("unknown").to_string();
                    let dxil_path = dir.join(format!("{hash}.dxil"));
                    let meta_path = dir.join(format!("{hash}.json"));
                    let fail_path = dir.join(format!("{hash}.fail"));
                    // A duplicate container: wait for whoever claimed it and reuse the result.
                    let dup = {
                        let mut g = seen.lock().unwrap();
                        match g.get(&hash) {
                            Some(_) => true,
                            None => {
                                g.insert(hash.clone(), None);
                                false
                            }
                        }
                    };
                    let outcome = if dup {
                        loop {
                            if let Some(Some(r)) = seen.lock().unwrap().get(&hash).cloned() {
                                break match r {
                                    Ok(engine) => Outcome::Cached(engine.to_string()),
                                    Err(text) => Outcome::Failed(parse_failure(&text)),
                                };
                            }
                            std::thread::yield_now();
                        }
                    } else if dxil_path.is_file() && meta_path.is_file() {
                        let engine = std::fs::read_to_string(&meta_path)
                            .ok()
                            .and_then(|m| serde_json::from_str::<serde_json::Value>(&m).ok())
                            .and_then(|v| v["engine"].as_str().map(str::to_string))
                            .unwrap_or_else(|| "leonida".into());
                        Outcome::Cached(engine)
                    } else if let Ok(text) = std::fs::read_to_string(&fail_path) {
                        Outcome::Failed(parse_failure(&text))
                    } else {
                        // The marker outlives a hang: a supervisor that kills this process
                        // finds it on the next run and quarantines the shader.
                        let marker = dir.join(format!("{hash}.inprogress"));
                        let _ = std::fs::write(&marker, &c.name);
                        let r = match translate(&carved.container, &mut checker) {
                            Ok(t) => Outcome::Done(t),
                            Err(a) => Outcome::Failed(a),
                        };
                        let _ = std::fs::remove_file(&marker);
                        r
                    };

                    let mut st = stats.lock().unwrap();
                    let sc = st.by_stage.entry(stage_key).or_default();
                    sc.total += 1;
                    let entry_engine;
                    let mut entry_error = None;
                    match outcome {
                        Outcome::Done(t) => {
                            sc.translated += 1;
                            st.translated += 1;
                            st.unique_containers += 1;
                            *st.by_engine.entry(t.engine.into()).or_default() += 1;
                            let first_engine_failed = t.engine != "leonida";
                            if first_engine_failed {
                                st.rescued_by_cascade += 1;
                            }
                            drop(st);
                            let tmp = dir.join(format!("{hash}.dxil.tmp"));
                            let _ = std::fs::write(&tmp, &t.dxil)
                                .and_then(|_| std::fs::rename(&tmp, &dxil_path));
                            if let Ok(meta) = serde_json::to_string(&t) {
                                let _ = std::fs::write(&meta_path, meta);
                            }
                            entry_engine = Some(t.engine);
                            seen.lock()
                                .unwrap()
                                .insert(hash.clone(), Some(Ok(t.engine)));
                        }
                        Outcome::Cached(engine) => {
                            sc.translated += 1;
                            st.translated += 1;
                            st.from_cache += 1;
                            let e: &'static str = Engine::from_name(&engine)
                                .unwrap_or(Engine::Leonida)
                                .name();
                            *st.by_engine.entry(e.into()).or_default() += 1;
                            drop(st);
                            entry_engine = Some(e);
                            seen.lock().unwrap().insert(hash.clone(), Some(Ok(e)));
                        }
                        Outcome::Failed(attempts) => {
                            sc.failed += 1;
                            st.failed += 1;
                            if attempts
                                .iter()
                                .any(|a| a.reason.starts_with("invalid DXIL"))
                            {
                                st.invalid_output_rejected += 1;
                            }
                            drop(st);
                            let text = attempts
                                .iter()
                                .map(|a| format!("{}: {}", a.engine.name(), a.reason))
                                .collect::<Vec<_>>()
                                .join(" | ");
                            let key = attempts
                                .first()
                                .map(|a| reason_key(&a.reason))
                                .unwrap_or_default();
                            *reasons.lock().unwrap().entry(key).or_default() += 1;
                            if !dup && !fail_path.is_file() {
                                let _ = std::fs::write(&fail_path, &text);
                            }
                            entry_engine = None;
                            entry_error = Some(text.clone());
                            seen.lock().unwrap().insert(hash.clone(), Some(Err(text)));
                        }
                    }
                    index.lock().unwrap()[i] = Some(IndexEntry {
                        name: c.name.clone(),
                        offset: c.offset,
                        stage: carved.stage,
                        sm: carved.shader_model,
                        hash,
                        engine: entry_engine,
                        error: entry_error,
                    });
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if n % 100 == 0 {
                        progress(n, candidates.len());
                    }
                }
            });
        }
    });
    std::panic::set_hook(prev_hook);

    let mut census = stats.into_inner().unwrap();
    census.archive = opts.archive.display().to_string();
    census.archive_bytes = archive.len() as u64;
    census.fingerprint = fp;
    census.cache_dir = dir.display().to_string();
    census.validated_with_dxil_dll = opts.validate;
    census.threads = opts.threads;
    census.carved = candidates.len();
    census.rejected_headers = rejected;
    census.quarantined = quarantined;
    census.embedded = embedded_sources.iter().map(|(_, n)| n).sum();
    census.embedded_sources = embedded_sources;
    let mut r: Vec<(String, usize)> = reasons.into_inner().unwrap().into_iter().collect();
    r.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    census.failure_reasons = r;
    census.seconds_scan = seconds_scan;
    census.seconds_total = t0.elapsed().as_secs_f64();

    let entries: Vec<IndexEntry> = index.into_inner().unwrap().into_iter().flatten().collect();
    write_json(&dir.join("index.json"), &entries)?;
    write_json(&dir.join("census.json"), &census)?;
    Ok(census)
}

/// Turns every `<hash>.inprogress` left by a run that was killed while it
/// translated into a `<hash>.fail`, so a shader that hangs a translator is
/// skipped from then on instead of hanging every later compile.
pub fn quarantine_unfinished(dir: &Path) -> usize {
    let mut n = 0;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "inprogress") {
            let name = std::fs::read_to_string(&p).unwrap_or_default();
            let fail = p.with_extension("fail");
            let text = format!(
                "leonida: quarantined: translation of {name} did not finish in time | victory: not tried"
            );
            if std::fs::write(&fail, text).is_ok() {
                let _ = std::fs::remove_file(&p);
                n += 1;
            }
        }
    }
    n
}

fn write_json<T: serde::Serialize>(path: &Path, v: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_keys_drop_offsets() {
        assert_eq!(
            reason_key("GFX10 code at 0x1a4: v_foo is not supported"),
            "gfx10: v_foo is not supported"
        );
        assert_eq!(
            reason_key("malformed shader: 12 parts"),
            "malformed shader: # parts"
        );
    }

    #[test]
    fn cascade_refuses_garbage_without_panicking() {
        let mut c = Checker::new(false).unwrap();
        let err = translate(b"not a container", &mut c).unwrap_err();
        assert_eq!(err.len(), Engine::CASCADE.len());
        assert!(err.iter().all(|a| !a.reason.is_empty()));
    }

    #[test]
    fn fingerprint_is_stable() {
        HostSettings::NVIDIA.apply();
        assert_eq!(fingerprint(true), fingerprint(true));
        assert_ne!(fingerprint(true), fingerprint(false));
    }
}
