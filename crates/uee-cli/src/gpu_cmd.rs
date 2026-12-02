//! `uee gpu-proof` and `uee gpu-bench` — evidence-producing GPU commands.

use crate::json::{err, js};
use package_gate::sha256;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};
use uee_d3d12::perf::{stats, Stats};
use uee_d3d12::raster::{compare, to_unorm8};
use uee_d3d12::{reference, FrameRun, Gpu, Scene, CLEAR};

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn opt<T: std::str::FromStr>(args: &[String], name: &str, d: T) -> T {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(d)
}

fn stats_json(s: &Stats) -> String {
    format!(
        "{{\"n\":{},\"mean_ms\":{:.4},\"p50_ms\":{:.4},\"p95_ms\":{:.4},\"p99_ms\":{:.4},\"max_ms\":{:.4},\"low1_fps\":{:.2}}}",
        s.n, s.mean_ms, s.p50_ms, s.p95_ms, s.p99_ms, s.max_ms, s.low1_fps
    )
}

fn adapter_json(g: &Gpu) -> String {
    let a = &g.adapter;
    format!(
        "{{\"name\":{},\"vendor_id\":\"0x{:04x}\",\"device_id\":\"0x{:04x}\",\"dedicated_vram_mib\":{},\"local_budget_mib\":{},\"local_usage_mib\":{},\"non_local_budget_mib\":{},\"debug_layer\":{},\"timestamp_hz\":{},\"pso_compile_ms\":{:.2}}}",
        js(&a.name),
        a.vendor_id,
        a.device_id,
        a.dedicated_vram >> 20,
        a.local.budget >> 20,
        a.local.current_usage >> 20,
        a.non_local.budget >> 20,
        js(&g.debug_layer),
        g.timestamp_frequency(),
        g.pso_compile_ms
    )
}

fn write_ppm(path: &Path, w: u32, h: u32, rgba: &[u8]) -> std::io::Result<()> {
    let mut b = format!("P6\n{w} {h}\n255\n").into_bytes();
    for p in rgba.chunks_exact(4) {
        b.extend_from_slice(&p[..3]);
    }
    std::fs::write(path, b)
}

fn finish(log_dir: &Path, name: &str, body: &str, ok: bool) -> ExitCode {
    let p = log_dir.join(format!("{name}-{}.json", now_ms()));
    let wrote = std::fs::create_dir_all(log_dir)
        .and_then(|_| std::fs::write(&p, body))
        .is_ok();
    println!("{body}");
    eprintln!(
        "[uee] log: {}",
        if wrote {
            p.display().to_string()
        } else {
            "NOT WRITTEN".into()
        }
    );
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// Render each proof scene once, compare with the CPU reference, save PPM images.
pub fn proof(args: &[String]) -> ExitCode {
    let log_dir = PathBuf::from(
        args.iter()
            .position(|a| a == "--log-dir")
            .and_then(|i| args.get(i + 1))
            .map(String::as_str)
            .unwrap_or("work/logs"),
    );
    let mut g = match Gpu::new() {
        Ok(g) => g,
        Err(e) => {
            return finish(
                &log_dir,
                "gpu-proof",
                &format!(
                    "{{\"ok\":false,\"stage\":\"device\",\"error\":{}}}",
                    err(&e)
                ),
                false,
            )
        }
    };
    let scenes = [
        (Scene::Triangle, 256, 256, "triangle"),
        (Scene::Quad, 256, 256, "quad4"),
        (Scene::Triangle, 1920, 1080, "triangle-1080p"),
        (Scene::Fill { instances: 17 }, 320, 180, "fill17"),
    ];
    let mut all_ok = true;
    let mut items = Vec::new();
    for (scene, w, h, tag) in scenes {
        let item = match g.render(scene, w, h, 1, 1) {
            Err(e) => {
                all_ok = false;
                format!(
                    "{{\"scene\":{},\"ok\":false,\"error\":{}}}",
                    js(tag),
                    err(&e)
                )
            }
            Ok(run) => {
                let r = reference(scene, w, h);
                let d = compare(&run.image, &r, CLEAR.map(to_unorm8), 1);
                let ok = d.coverage_mismatch == 0 && d.pixels_over_tolerance == 0;
                all_ok &= ok;
                let _ = std::fs::create_dir_all(&log_dir);
                let img = log_dir.join(format!("proof-{tag}.ppm"));
                let _ = write_ppm(&img, w, h, &run.image);
                let covered = run
                    .image
                    .chunks_exact(4)
                    .filter(|p| *p != CLEAR.map(to_unorm8))
                    .count();
                format!(
                    "{{\"scene\":{},\"ok\":{},\"width\":{},\"height\":{},\"draws\":{},\"covered_pixels\":{},\"coverage_mismatch\":{},\"max_channel_delta\":{},\"pixels_over_tolerance\":{},\"gpu_ms\":{:.4},\"image_sha256\":{},\"reference_sha256\":{},\"image\":{}}}",
                    js(tag), ok, w, h, run.draws, covered, d.coverage_mismatch, d.max_channel_delta, d.pixels_over_tolerance,
                    run.gpu_ms.first().copied().unwrap_or(f64::NAN),
                    js(&sha256::digest_hex(&run.image)), js(&sha256::digest_hex(&r)), js(&img.display().to_string())
                )
            }
        };
        items.push(item);
    }
    let body = format!(
        "{{\"tool\":\"uee gpu-proof\",\"commit\":{},\"timestamp_unix_ms\":{},\"present\":\"NOT_APPLICABLE (offscreen render + readback only)\",\"adapter\":{},\"oracle\":\"CPU reference rasterizer, D3D top-left rule, tolerance 1 LSB\",\"ok\":{},\"scenes\":[{}]}}",
        js(env!("UEE_GIT_COMMIT")), now_ms(), adapter_json(&g), all_ok, items.join(",")
    );
    finish(&log_dir, "gpu-proof", &body, all_ok)
}

fn run_json(label: &str, rep: u32, r: &FrameRun) -> String {
    let fs = stats(&r.frame_ms);
    let gs = stats(&r.gpu_ms);
    format!(
        "{{\"variant\":{},\"rep\":{},\"in_flight\":{},\"frames\":{},\"elapsed_s\":{:.4},\"avg_offscreen_fps\":{:.2},\"cpu_frame\":{},\"gpu_frame\":{},\"image_sha256\":{},\"vram_local_usage_mib_after_alloc\":{}}}",
        js(label), rep, r.in_flight, r.frames, r.elapsed_s, r.frames as f64 / r.elapsed_s, stats_json(&fs), stats_json(&gs),
        js(&sha256::digest_hex(&r.image)), r.vram_after_alloc.current_usage >> 20
    )
}

/// A/B: frames-in-flight 1 (A, CPU waits for each frame) vs N (B, pipelined).
/// Interleaved ABAB… with a discarded warm-up run; identical scene, size, PSO.
pub fn bench(args: &[String]) -> ExitCode {
    let log_dir = PathBuf::from(
        args.iter()
            .position(|a| a == "--log-dir")
            .and_then(|i| args.get(i + 1))
            .map(String::as_str)
            .unwrap_or("work/logs"),
    );
    let w: u32 = opt(args, "--width", 1920);
    let h: u32 = opt(args, "--height", 1080);
    let frames: u32 = opt(args, "--frames", 600);
    let instances: u32 = opt(args, "--instances", 16);
    let reps: u32 = opt(args, "--reps", 3).max(3);
    let b_inflight: u32 = opt(args, "--in-flight", 3);
    let scene = Scene::Fill { instances };
    let mut g = match Gpu::new() {
        Ok(g) => g,
        Err(e) => {
            return finish(
                &log_dir,
                "gpu-bench",
                &format!(
                    "{{\"ok\":false,\"stage\":\"device\",\"error\":{}}}",
                    err(&e)
                ),
                false,
            )
        }
    };
    let warm = g.render(scene, w, h, 60, 1).map(|r| r.frames);
    let reference_sha = sha256::digest_hex(&reference(scene, w, h));
    let mut runs = Vec::new();
    let mut a_fps = Vec::new();
    let mut b_fps = Vec::new();
    let mut images_ok = true;
    let mut error: Option<String> = None;
    'outer: for rep in 0..reps {
        for (label, inflight) in [("A_inflight_1", 1u32), ("B_inflight_n", b_inflight)] {
            match g.render(scene, w, h, frames, inflight) {
                Ok(r) => {
                    let fps = r.frames as f64 / r.elapsed_s;
                    if inflight == 1 {
                        a_fps.push(fps)
                    } else {
                        b_fps.push(fps)
                    }
                    images_ok &=
                        compare(&r.image, &reference(scene, w, h), CLEAR.map(to_unorm8), 1)
                            .pixels_over_tolerance
                            == 0;
                    runs.push(run_json(label, rep, &r));
                }
                Err(e) => {
                    error = Some(err(&e));
                    break 'outer;
                }
            }
        }
    }
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
    let (ma, mb) = (mean(&a_fps), mean(&b_fps));
    let min_b = b_fps.iter().cloned().fold(f64::INFINITY, f64::min);
    let max_a = a_fps.iter().cloned().fold(0.0, f64::max);
    let verdict = if error.is_some() || !images_ok {
        "INVALID"
    } else if min_b > max_a {
        "B_FASTER_ALL_REPS"
    } else if mb > ma {
        "B_FASTER_MEAN_ONLY_OVERLAP"
    } else {
        "NO_IMPROVEMENT"
    };
    let body = format!(
        "{{\"tool\":\"uee gpu-bench\",\"commit\":{},\"timestamp_unix_ms\":{},\"adapter\":{},\"present\":\"none (offscreen frames, not displayed)\",\"workload\":{{\"scene\":\"fill\",\"instances\":{},\"width\":{},\"height\":{},\"frames_per_run\":{},\"format\":\"R8G8B8A8_UNORM\",\"msaa\":1}},\"warmup_frames\":{},\"reference_sha256\":{},\"images_match_reference\":{},\"error\":{},\"a_mean_fps\":{:.2},\"b_mean_fps\":{:.2},\"speedup\":{:.4},\"verdict\":{},\"formulas\":\"avg_fps=frames/elapsed; pXX nearest-rank; low1_fps=1000/mean(slowest ceil(1%) frames)\",\"runs\":[{}]}}",
        js(env!("UEE_GIT_COMMIT")), now_ms(), adapter_json(&g), instances, w, h, frames,
        match warm { Ok(n) => n.to_string(), Err(e) => format!("{}", js(&e.to_string())) },
        js(&reference_sha), images_ok, error.unwrap_or("null".into()), ma, mb, mb / ma, js(verdict), runs.join(",")
    );
    finish(&log_dir, "gpu-bench", &body, verdict != "INVALID")
}
