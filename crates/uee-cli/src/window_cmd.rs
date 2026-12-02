//! Independent validation and artifacts for the built-in HWND depth-cube proof.

use package_gate::sha256::digest_hex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};
use uee_core::{Result, UeeError};
use uee_d3d12::depth3d::{compare_depth, DepthDiff};
use uee_d3d12::raster::to_unorm8;
use uee_d3d12::{reference_at, Gpu, Scene, CLEAR};

fn matches_cpu(diff: &DepthDiff) -> bool {
    diff.covered_gpu > 0 && diff.edge_ratio() <= 0.005 && diff.color_over_tolerance == 0
}

fn io_err(e: std::io::Error) -> UeeError {
    UeeError::ResourceUnavailable(e.to_string())
}

fn record(out: &Path, keyboard: bool) -> Result<Value> {
    let mut gpu = Gpu::new()?;
    let run = if keyboard {
        gpu.present_keyboard_proof()?
    } else {
        gpu.present_depth_proof()?
    };
    let mut rows = Vec::with_capacity(run.frames.len());
    let mut hashes_by_size = BTreeMap::<_, BTreeSet<_>>::new();
    let mut buffers_by_size = BTreeMap::<_, BTreeSet<_>>::new();
    let mut csv = String::from("frame,pose,width,height,buffer,draws,dispatches,triangles,present_hresult,present_return_ms,cpu_ms,gpu_draw_ms,rgba_sha256,offscreen_match,cpu_match\n");
    let mut all_match = true;
    for frame in &run.frames {
        let (w, h, index, pose) = (frame.width, frame.height, frame.index, frame.pose_index);
        let expected_pose = index
            + if keyboard {
                if index >= 5 {
                    48
                } else if index >= 3 {
                    24
                } else {
                    0
                }
            } else {
                0
            };
        let offscreen = gpu.render(Scene::DepthCube, w, h, expected_pose + 1, 1)?;
        let cpu = reference_at(Scene::DepthCube, w, h, expected_pose);
        let expected_pose_match = pose == expected_pose;
        let differs_from_unstepped = if pose != index {
            let unstepped = reference_at(Scene::DepthCube, w, h, index);
            compare_depth(&frame.image, &unstepped, CLEAR.map(to_unorm8), 1).color_over_tolerance
                > 1_000
        } else {
            false
        };
        let diff = compare_depth(&frame.image, &cpu, CLEAR.map(to_unorm8), 1);
        let offscreen_match = frame.image == offscreen.image;
        let cpu_match = matches_cpu(&diff);
        all_match &= offscreen_match
            && cpu_match
            && expected_pose_match
            && (pose == index || differs_from_unstepped)
            && frame.draws == 1
            && frame.triangles == 12
            && frame.present_hresult == 0
            && frame.gpu_ms.is_finite()
            && frame.gpu_ms > 0.0;
        let sha = digest_hex(&frame.image);
        hashes_by_size
            .entry((w, h))
            .or_default()
            .insert(sha.clone());
        buffers_by_size
            .entry((w, h))
            .or_default()
            .insert(frame.buffer_index);
        let file = format!("frame-{index:02}.rgba");
        std::fs::write(out.join(&file), &frame.image).map_err(io_err)?;
        if index == 0 || index == 6 {
            let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
            for pixel in frame.image.chunks_exact(4) {
                ppm.extend_from_slice(&pixel[..3]);
            }
            std::fs::write(out.join(format!("frame-{index:02}.ppm")), ppm).map_err(io_err)?;
        }
        csv.push_str(&format!("{index},{pose},{w},{h},{},{},0,{},{},{:.6},{:.6},{:.6},{sha},{offscreen_match},{cpu_match}\n",
            frame.buffer_index, frame.draws, frame.triangles, frame.present_hresult,
            frame.present_at_ms, frame.cpu_ms, frame.gpu_ms));
        rows.push(json!({
            "frame": index, "pose_index": pose, "expected_pose_match": expected_pose_match,
            "differs_from_unstepped": differs_from_unstepped,
            "width": w, "height": h, "back_buffer_index": frame.buffer_index,
            "draws": frame.draws, "dispatches": 0, "triangles": frame.triangles,
            "present_hresult": frame.present_hresult, "present_return_ms": frame.present_at_ms,
            "cpu_ms": frame.cpu_ms, "gpu_draw_ms": frame.gpu_ms,
            "rgba_file": file, "rgba_sha256": sha, "offscreen_sha256": digest_hex(&offscreen.image),
            "offscreen_match": offscreen_match, "cpu_match": cpu_match,
            "cpu_covered_pixels": diff.covered_cpu, "gpu_covered_pixels": diff.covered_gpu,
            "cpu_coverage_mismatch": diff.coverage_mismatch, "cpu_max_channel_delta": diff.max_channel_delta,
            "cpu_color_over_tolerance": diff.color_over_tolerance,
        }));
    }
    std::fs::write(out.join("frames.csv"), csv).map_err(io_err)?;
    let unique: usize = hashes_by_size.values().map(BTreeSet::len).sum();
    let both_buffers = buffers_by_size
        .values()
        .all(|indices| indices.len() == run.buffer_count as usize);
    let intended_sizes = run
        .frames
        .iter()
        .take(6)
        .all(|f| (f.width, f.height) == (320, 240))
        && run
            .frames
            .iter()
            .skip(6)
            .all(|f| (f.width, f.height) == (384, 272));
    let (first, last) = (run.frames.first().unwrap(), run.frames.last().unwrap());
    let interval_s = (last.present_at_ms - first.present_at_ms) / 1e3;
    let key_events: Vec<_> = run
        .key_events
        .iter()
        .map(|e| {
            json!({
                "frame": e.frame, "message_time_ms": e.message_time_ms, "down": e.down,
                "repeat": e.repeat, "focused": e.focused, "applied": e.applied,
            })
        })
        .collect();
    let observed_keys: Vec<_> = run
        .key_events
        .iter()
        .map(|e| (e.frame, e.down, e.repeat, e.focused, e.applied))
        .collect();
    let key_match = !keyboard
        || observed_keys
            == [
                (3, true, false, true, true),
                (3, true, true, true, false),
                (4, false, true, true, false),
                (5, true, false, true, true),
                (5, false, true, true, false),
            ];
    let ok = all_match
        && rows.len() == 12
        && unique == 12
        && both_buffers
        && intended_sizes
        && run.resize_count == 1
        && interval_s > 0.0
        && key_match;
    Ok(json!({
        "schema": "uee-window-proof/1", "ok": ok, "version": uee_core::UEE_VERSION,
        "workload": "owned native depth-cube proof; no guest or title executed", "pid": std::process::id(),
        "adapter": gpu.adapter.name, "driver": gpu.adapter.driver_version, "debug_layer": gpu.debug_layer,
        "format": run.format, "swap_effect": "FLIP_DISCARD", "buffer_count": run.buffer_count,
        "sync_interval": run.sync_interval, "tearing_allowed": run.tearing_allowed,
        "resize_count": run.resize_count, "used_all_buffers_at_each_size": both_buffers,
        "draws": run.frames.iter().map(|f| f.draws).sum::<u32>(), "dispatches": 0,
        "accepted_presents": rows.len(), "unique_back_buffer_images": unique,
        "accepted_present_hz": (interval_s > 0.0).then(|| (rows.len() - 1) as f64 / interval_s),
        "timing_scope": "CPU synchronous readback proof; Present return cadence, not display events or guest FPS",
        "keyboard_source": keyboard.then_some("scripted WM_KEYDOWN/UP scoped to this proof HWND"),
        "key_events": key_events, "keyboard_match": keyboard.then_some(key_match),
        "frames_csv": "frames.csv", "frames": rows,
    }))
}

pub fn proof(args: &[String]) -> ExitCode {
    let keyboard = args.first().is_some_and(|value| value == "--keyboard");
    let root = match &args[usize::from(keyboard)..] {
        [] => PathBuf::from("work/logs"),
        [flag, dir] if flag == "--log-dir" && !dir.is_empty() => PathBuf::from(dir),
        _ => return crate::usage(),
    };
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let out = root.join(format!("window-proof-{stamp}-{}", std::process::id()));
    if let Err(error) = std::fs::create_dir_all(&root).and_then(|_| std::fs::create_dir(&out)) {
        return crate::fail(io_err(error));
    }
    let report = record(&out, keyboard).unwrap_or_else(|error| json!({
        "schema": "uee-window-proof/1", "ok": false, "error": error.code(), "detail": error.detail(),
    }));
    let report_path = out.join("window-proof.json");
    if let Err(error) = std::fs::write(&report_path, format!("{report:#}\n")) {
        return crate::fail(io_err(error));
    }
    println!("{report}");
    eprintln!("[uee] log: {}", report_path.display());
    if report["ok"] == true {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_oracle_rejects_clear_and_wrong_interior_color() {
        let clear = CLEAR.map(to_unorm8);
        let mut frame = vec![clear; 256];
        frame[128] = [255, 0, 0, 255];
        let reference = frame.as_flattened();
        assert!(matches_cpu(&compare_depth(reference, reference, clear, 1)));
        assert!(!matches_cpu(&compare_depth(
            vec![clear; 256].as_flattened(),
            reference,
            clear,
            1
        )));
        let mut wrong = frame.clone();
        wrong[128] = [0, 255, 0, 255];
        assert!(!matches_cpu(&compare_depth(
            wrong.as_flattened(),
            reference,
            clear,
            1
        )));
    }
}
