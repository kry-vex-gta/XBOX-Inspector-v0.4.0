//! 3D depth tests: real D3D12 hardware, a CPU z-buffer oracle, an explicit negative
//! control (DepthFunc = ALWAYS), determinism and reproducible evidence.
//!
//! Verification contract (fixed here and in `docs/GPU-3D-DEPTH.md`):
//! * colour of every *contracted* pixel (both sides agree it is covered) must match the
//!   CPU reference within 1 LSB per channel — mismatch outside edges is 0;
//! * pixels where the coverage classification differs are triangle-edge pixels caused by
//!   fill-rule rounding; they are reported as `mismatch_edge` and allowed up to 0.5 % of
//!   the framebuffer;
//! * depth itself is not part of the colour comparison — it is verified indirectly by
//!   the negative control (the ALWAYS image must differ and must match the CPU
//!   painter's-order reference).
#![cfg(windows)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use uee_d3d12::depth3d::{self, compare_depth, DepthDiff};
use uee_d3d12::raster::to_unorm8;
use uee_d3d12::{reference_at, reference_depth_disabled, DepthMode, Gpu, Scene, CLEAR};

/// Maximum share of framebuffer pixels allowed to differ on triangle edges.
const EDGE_ALLOWANCE: f64 = 0.005;
/// Maximum per-channel difference for contracted pixels (1 LSB, as in the 2D tests).
const COLOR_TOL: u8 = 1;

fn gpu() -> Option<Gpu> {
    match Gpu::new() {
        Ok(g) => {
            eprintln!(
                "adapter: {} (vendor 0x{:04x}, device 0x{:04x}), driver: {}, debug layer: {}",
                g.adapter.name,
                g.adapter.vendor_id,
                g.adapter.device_id,
                g.adapter.driver_version,
                g.debug_layer
            );
            Some(g)
        }
        Err(e) => {
            eprintln!("NOT_TESTED: no D3D12 device: {e}");
            None
        }
    }
}

fn clear8() -> [u8; 4] {
    CLEAR.map(to_unorm8)
}

fn covered(img: &[u8]) -> usize {
    let c = clear8();
    img.chunks_exact(4).filter(|p| **p != c).count()
}

fn report(label: &str, d: &DepthDiff) {
    eprintln!(
        "{label}: covered gpu={} cpu={} mismatch_edge={} ({:.4}%) max_delta={} color_over_tol={} (tol={COLOR_TOL}, edge_allowance={:.2}%)",
        d.covered_gpu,
        d.covered_cpu,
        d.coverage_mismatch,
        d.edge_ratio() * 100.0,
        d.max_channel_delta,
        d.color_over_tolerance,
        EDGE_ALLOWANCE * 100.0
    );
}

/// Compare a GPU image with the CPU oracle under the documented contract and assert it.
fn check_against_cpu(label: &str, gpu_img: &[u8], cpu: &[u8]) -> DepthDiff {
    let d = compare_depth(gpu_img, cpu, clear8(), COLOR_TOL);
    report(label, &d);
    assert!(d.covered_gpu > 0, "{label}: GPU image is empty");
    assert!(
        d.covered_gpu.abs_diff(d.covered_cpu) as f64 / d.total_pixels as f64 <= EDGE_ALLOWANCE,
        "{label}: coverage differs: gpu={} cpu={}",
        d.covered_gpu,
        d.covered_cpu
    );
    assert_eq!(
        d.color_over_tolerance, 0,
        "{label}: colour mismatch outside edges ({})",
        d.color_over_tolerance
    );
    assert!(
        d.max_channel_delta <= COLOR_TOL,
        "{label}: max channel delta {} > {}",
        d.max_channel_delta,
        COLOR_TOL
    );
    assert!(
        d.edge_ratio() <= EDGE_ALLOWANCE,
        "{label}: edge mismatch {:.4}% > {:.2}%",
        d.edge_ratio() * 100.0,
        EDGE_ALLOWANCE * 100.0
    );
    d
}

// ---------------------------------------------------------------------------
// Self-contained SHA-256 (the crate is std-only; no extra dependency for evidence)
// ---------------------------------------------------------------------------

fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

#[test]
fn sha256_known_vectors() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256_hex(b"The quick brown fox jumps over the lazy dog"),
        "d7a8fbb307d7809469ca9abcb0082e4f8d5651e46d3cdb762d02d0bf37c9e592"
    );
    assert_eq!(
        sha256_hex(&[0u8; 1000]),
        "541b3e9daa09b20bf85fa273e5cbd3e80185aa4ec298e765db87742b70138a53"
    );
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn depth_texture_matches_cpu_and_rejects_a_different_upload() {
    let mut gpu = Gpu::new().expect("a D3D12 device is required for this texture proof");
    let w = 319;
    let h = 239;
    let frame = 2;
    let palette = [
        [36, 96, 148, 255],
        [88, 176, 76, 255],
        [152, 76, 44, 255],
        [204, 116, 184, 255],
    ];
    let alternate = [palette[3], palette[2], palette[1], palette[0]];
    let cpu = |texels| depth3d::rasterize_textured_cube(w, h, CLEAR, frame, texels);
    let a = gpu
        .render_textured_depth(w, h, frame + 1, &palette)
        .expect("upload and draw A");
    let b = gpu
        .render_textured_depth(w, h, frame + 1, &alternate)
        .expect("upload and draw B");
    assert_eq!(a.draws, 3);
    assert_eq!(b.draws, 3);
    assert_eq!(a.image.len(), (w * h * 4) as usize);
    check_against_cpu("texture A", &a.image, &cpu(&palette));
    check_against_cpu("texture B", &b.image, &cpu(&alternate));
    let wrong = compare_depth(&a.image, &cpu(&alternate), clear8(), COLOR_TOL);
    assert!(
        wrong.color_over_tolerance > 1_000,
        "wrong texture did not change enough pixels: {wrong:?}"
    );
    eprintln!(
        "texture evidence: {} {} mismatches_wrong_upload={}",
        sha256_hex(&a.image),
        sha256_hex(&b.image),
        wrong.color_over_tolerance
    );
}

#[test]
fn depth_texture_array_checks_each_mip_and_layer() {
    let mut gpu = Gpu::new().expect("a D3D12 device is required for the texture array proof");
    let (w, h, frame) = (319, 239, 2);
    // Every subresource has a distinct red band, and every row/column has its own
    // pattern so a bad row pitch or constant-color sample cannot pass the oracle.
    let layers: [depth3d::DepthTextureLayer; 2] = std::array::from_fn(|layer| {
        let texel = |mip: usize, width: usize, index: usize| {
            let (x, y) = ((index % width) as u8, (index / width) as u8);
            [
                20 + (layer * 104 + mip * 48) as u8 + x * 4,
                40 + y * 20,
                70 + x * 16 + y * 8,
                255,
            ]
        };
        depth3d::DepthTextureLayer {
            mip0: std::array::from_fn(|i| texel(0, 4, i)),
            mip1: std::array::from_fn(|i| texel(1, 2, i)),
        }
    });
    let cpu = |layer: usize, mip: u32| layers[layer].reference(w, h, CLEAR, frame, mip).unwrap();
    for layer in 0..2 {
        for mip in 0..2 {
            let run = gpu
                .render_textured_depth_array(w, h, frame + 1, &layers, layer, mip)
                .expect("upload and sample mip/slice");
            assert_eq!(u64::from(run.draws), u64::from(frame + 1));
            assert_eq!(run.frame_index, frame);
            assert_eq!(run.image.len(), (w * h * 4) as usize);
            let label = format!("array layer={layer} mip={mip}");
            check_against_cpu(&label, &run.image, &cpu(layer as usize, mip));
            let wrong_layer = compare_depth(
                &run.image,
                &cpu(1 - layer as usize, mip),
                clear8(),
                COLOR_TOL,
            );
            let wrong_mip = compare_depth(
                &run.image,
                &cpu(layer as usize, 1 - mip),
                clear8(),
                COLOR_TOL,
            );
            assert!(
                wrong_layer.color_over_tolerance > 1_000,
                "wrong layer must disagree: {wrong_layer:?}"
            );
            assert!(
                wrong_mip.color_over_tolerance > 1_000,
                "wrong mip must disagree: {wrong_mip:?}"
            );
            eprintln!(
                "array evidence: layer={layer} mip={mip} sha256={} wrong_layer={} wrong_mip={}",
                sha256_hex(&run.image),
                wrong_layer.color_over_tolerance,
                wrong_mip.color_over_tolerance
            );
        }
    }
    for (layer, mip) in [(2, 0), (0, 2)] {
        assert!(matches!(
            gpu.render_textured_depth_array(w, h, 1, &layers, layer, mip),
            Err(uee_core::UeeError::InvalidState(_))
        ));
    }
}

#[test]
fn depth_cube_matches_cpu_reference() {
    let Some(mut g) = gpu() else { return };
    for (w, h) in [(320u32, 240u32), (192, 108)] {
        let run = g.render(Scene::DepthCube, w, h, 1, 1).unwrap();
        assert_eq!(
            run.triangles,
            depth3d::CUBE_TRIANGLES as u64,
            "cube must be 12 triangles"
        );
        assert_eq!(run.frame_index, 0);
        let cpu = reference_at(Scene::DepthCube, w, h, 0);
        let hash = sha256_hex(&run.image);
        eprintln!(
            "Scene::DepthCube {w}x{h} frame 0: sha256(rgba)={hash} covered={} gpu_ms={:?}",
            covered(&run.image),
            run.gpu_ms
        );
        let d = check_against_cpu(&format!("DepthCube {w}x{h} frame 0"), &run.image, &cpu);
        assert!(
            d.coverage_mismatch < d.total_pixels / 2,
            "sanity: most pixels are contracted, not edges"
        );
    }
}

#[test]
fn depth_test_changes_image() {
    let Some(mut g) = gpu() else { return };
    let (w, h) = (320u32, 240u32);
    let normal = g
        .render_with(Scene::DepthCube, w, h, 1, 1, DepthMode::Test)
        .unwrap()
        .image;
    let always = g
        .render_with(Scene::DepthCube, w, h, 1, 1, DepthMode::Always)
        .unwrap()
        .image;

    // 1) The normal (depth-tested) image matches the CPU z-buffer reference.
    let cpu_normal = reference_at(Scene::DepthCube, w, h, 0);
    check_against_cpu("depth-test normal", &normal, &cpu_normal);
    // 2) The ALWAYS image must differ: that is the negative control proving depth is used.
    let differing = normal
        .chunks_exact(4)
        .zip(always.chunks_exact(4))
        .filter(|(a, b)| a != b)
        .count();
    let n_covered = covered(&normal);
    eprintln!(
        "negative control 320x240: sha256(normal)={} sha256(always)={} differing_pixels={differing} of {} covered",
        sha256_hex(&normal),
        sha256_hex(&always),
        n_covered
    );
    assert_ne!(
        normal, always,
        "DepthFunc=ALWAYS produced the identical image — depth is not being tested"
    );
    assert!(
        differing >= 500,
        "depth test must visibly change the image, only {differing} pixels differ"
    );
    // 3) The ALWAYS image must match the CPU painter's-order reference (proves the control
    //    differs exactly because of the depth function, not because of a broken pipeline).
    let cpu_always = reference_depth_disabled(w, h, 0);
    check_against_cpu("depth-disabled ALWAYS", &always, &cpu_always);
}

#[test]
fn deterministic_across_repeats() {
    let Some(mut g) = gpu() else { return };
    let (w, h) = (320u32, 240u32);
    let a = g.render(Scene::DepthCube, w, h, 1, 1).unwrap();
    let b = g.render(Scene::DepthCube, w, h, 1, 1).unwrap();
    let c = g.render(Scene::DepthCube, w, h, 1, 3).unwrap();
    let (ha, hb, hc) = (
        sha256_hex(&a.image),
        sha256_hex(&b.image),
        sha256_hex(&c.image),
    );
    eprintln!("determinism: run1={ha} run2={hb} run3(in_flight=3)={hc}");
    assert_eq!(ha, hb, "two runs of frame 0 must produce identical RGBA");
    assert_eq!(ha, hc, "frames-in-flight must not change the image");
    // With 2 frames / 2 frame contexts each command list must keep its own root
    // constants (the frame-1 pose must not be clobbered by the next recording).
    let f1a = g.render(Scene::DepthCube, w, h, 2, 1).unwrap();
    let f1b = g.render(Scene::DepthCube, w, h, 2, 2).unwrap();
    assert_eq!(
        sha256_hex(&f1a.image),
        sha256_hex(&f1b.image),
        "in-flight frame contexts must record their own root constants"
    );
    assert_ne!(
        sha256_hex(&f1a.image),
        ha,
        "frame 1 must differ from frame 0"
    );
    // A brand-new device must produce the same bits as well.
    if let Some(mut g2) = gpu() {
        let d = sha256_hex(&g2.render(Scene::DepthCube, w, h, 1, 1).unwrap().image);
        eprintln!("determinism: fresh device={d}");
        assert_eq!(ha, d, "a fresh device must produce the identical image");
    }
}

#[test]
fn depth_cube_rotates_with_frame_number() {
    let Some(mut g) = gpu() else { return };
    let (w, h) = (320u32, 240u32);
    let f0 = g.render(Scene::DepthCube, w, h, 1, 1).unwrap();
    let f1 = g.render(Scene::DepthCube, w, h, 2, 1).unwrap();
    assert_eq!(f0.frame_index, 0);
    assert_eq!(f1.frame_index, 1);
    assert_ne!(
        sha256_hex(&f0.image),
        sha256_hex(&f1.image),
        "rotation must depend on the frame number"
    );
    // Frame 1 must also match its own CPU reference (rotation is real, not decorative).
    let cpu1 = reference_at(Scene::DepthCube, w, h, 1);
    check_against_cpu("DepthCube 320x240 frame 1", &f1.image, &cpu1);
}

#[test]
fn depth_mode_always_is_rejected_for_2d_scenes() {
    let Some(mut g) = gpu() else { return };
    let err = g
        .render_with(Scene::Triangle, 64, 64, 1, 1, DepthMode::Always)
        .unwrap_err();
    assert_eq!(err.code(), "INVALID_STATE");
}

// ---------------------------------------------------------------------------
// Evidence (work/evidence/depth3d-<unix_ms>.json + PPM dumps)
// ---------------------------------------------------------------------------

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .to_path_buf()
}

fn git_revision(root: &Path) -> String {
    let out = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(root)
        .output();
    let Ok(out) = out else {
        return "uncommitted".into();
    };
    if !out.status.success() {
        return "uncommitted".into();
    }
    let rev = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let dirty = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(root)
        .output()
        .map(|o| o.status.success() && !o.stdout.is_empty())
        .unwrap_or(true);
    if dirty {
        format!("{rev}+uncommitted")
    } else {
        rev
    }
}

fn write_ppm(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    let mut out = Vec::with_capacity((w * h * 3) as usize + 32);
    out.extend_from_slice(format!("P6\n{w} {h}\n255\n").as_bytes());
    for px in rgba.chunks_exact(4) {
        out.extend_from_slice(&px[..3]);
    }
    fs::write(path, out).expect("write PPM");
}

fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[test]
fn depth3d_evidence_written() {
    let Some(mut g) = gpu() else { return };
    let root = workspace_root();
    let dir = root.join("work").join("evidence");
    fs::create_dir_all(&dir).expect("create work/evidence");
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let stem = format!("depth3d-{unix_ms}");

    let mut frames_json = Vec::new();
    let mut sha_normal_all = Vec::new();
    let mut sha_always_all = Vec::new();
    let mut edge_total = 0usize;
    let mut color_total = 0usize;
    let mut covered_total = 0usize;
    let mut gpu_ms_total = 0.0f64;
    let mut ppm_names = Vec::new();

    for (w, h) in [(320u32, 240u32), (192, 108)] {
        let normal = g.render(Scene::DepthCube, w, h, 1, 1).unwrap();
        let always = g
            .render_with(Scene::DepthCube, w, h, 1, 1, DepthMode::Always)
            .unwrap();
        let cpu_normal = reference_at(Scene::DepthCube, w, h, 0);
        let cpu_always = reference_depth_disabled(w, h, 0);
        let dn = compare_depth(&normal.image, &cpu_normal, clear8(), COLOR_TOL);
        let da = compare_depth(&always.image, &cpu_always, clear8(), COLOR_TOL);
        let sha_n = sha256_hex(&normal.image);
        let sha_a = sha256_hex(&always.image);
        let n_covered = covered(&normal.image);
        let differing = normal
            .image
            .chunks_exact(4)
            .zip(always.image.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        let gpu_ms = normal.gpu_ms.first().copied().unwrap_or(f64::NAN);
        eprintln!(
            "evidence {w}x{h} frame 0: sha256_normal={sha_n} sha256_always={sha_a} covered={n_covered} mismatch_edge={} ({:.4}%) color_over_tol={} differing_pixels={differing} gpu_ms={gpu_ms:.4}",
            dn.coverage_mismatch,
            dn.edge_ratio() * 100.0,
            dn.color_over_tolerance
        );
        assert_eq!(normal.triangles, 12);
        assert_eq!(
            dn.color_over_tolerance, 0,
            "{w}x{h}: colour mismatch outside edges"
        );
        assert!(
            dn.edge_ratio() <= EDGE_ALLOWANCE,
            "{w}x{h}: edge mismatch {:.4}%",
            dn.edge_ratio() * 100.0
        );
        assert_eq!(
            da.color_over_tolerance, 0,
            "{w}x{h}: ALWAYS control colour mismatch outside edges"
        );
        assert!(
            differing >= 500,
            "{w}x{h}: depth test did not change the image"
        );
        edge_total += dn.coverage_mismatch;
        color_total += dn.color_over_tolerance;
        covered_total += n_covered;
        gpu_ms_total += gpu_ms;
        sha_normal_all.push(sha_n.clone());
        sha_always_all.push(sha_a.clone());
        let ppm_n = format!("{stem}-{w}x{h}-normal.ppm");
        let ppm_a = format!("{stem}-{w}x{h}-always.ppm");
        write_ppm(&dir.join(&ppm_n), w, h, &normal.image);
        write_ppm(&dir.join(&ppm_a), w, h, &always.image);
        ppm_names.push(ppm_n);
        ppm_names.push(ppm_a);
        frames_json.push(format!(
            "    {{\"width\":{w},\"height\":{h},\"frame_index\":0,\"triangles\":{},\"covered_pixels\":{n_covered},\"sha256_rgba_normal\":\"{sha_n}\",\"sha256_rgba_depth_always\":\"{sha_a}\",\"differing_pixels_normal_vs_always\":{differing},\"mismatch_edge\":{},\"mismatch_edge_ratio\":{:.6},\"color_mismatch_outside_edges\":{},\"max_channel_delta\":{},\"gpu_ms\":{gpu_ms:.6},\"matches_cpu_depth_reference\":{},\"always_matches_cpu_painter_reference\":{}}}",
            normal.triangles,
            dn.coverage_mismatch,
            dn.edge_ratio(),
            dn.color_over_tolerance,
            dn.max_channel_delta,
            dn.is_match(COLOR_TOL, EDGE_ALLOWANCE),
            da.is_match(COLOR_TOL, EDGE_ALLOWANCE)
        ));
    }

    // Two repeat renders of frame 0 must hash identically.
    let repeat_a = sha256_hex(&g.render(Scene::DepthCube, 320, 240, 1, 1).unwrap().image);
    let repeat_b = sha256_hex(&g.render(Scene::DepthCube, 320, 240, 1, 1).unwrap().image);
    assert_eq!(
        repeat_a, repeat_b,
        "determinism violated while writing evidence"
    );
    assert_eq!(
        repeat_a, sha_normal_all[0],
        "repeat differs from the evidence frame"
    );

    let repeat_json: Vec<String> = [repeat_a.clone(), repeat_b.clone()]
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect();
    let ppm_json: Vec<String> = ppm_names.iter().map(|s| format!("\"{s}\"")).collect();
    let json = format!(
        concat!(
            "{{\n",
            "  \"schema\": \"uee-d3d12/depth3d/1\",\n",
            "  \"unix_ms\": {unix_ms},\n",
            "  \"git\": \"{git}\",\n",
            "  \"adapter\": {{\"name\": \"{name}\", \"vendor_id\": {vendor}, \"device_id\": {device}, \"dedicated_vram_bytes\": {vram}}},\n",
            "  \"driver_version\": \"{driver}\",\n",
            "  \"debug_layer\": \"{debug}\",\n",
            "  \"scene\": {{\"name\": \"Scene::DepthCube\", \"vertices\": 8, \"triangles\": 12, \"indices\": 36, \"rotation\": \"Ry({yaw0:.3} + {yaw_step:.3}*frame) then Rx({pitch0:.3} + {pitch_step:.3}*frame) radians\", \"camera\": \"RH look-at from (0,0,3) to origin, FOV_Y 60 deg, aspect w/h, near 0.1, far 10\", \"projection_depth\": \"D3D z in [0,1]\"}},\n",
            "  \"depth\": {{\"format\": \"DXGI_FORMAT_D32_FLOAT (40)\", \"func\": \"{func}\", \"write_mask\": \"ALL\", \"stencil\": false, \"clear\": {depth_clear}}},\n",
            "  \"tolerance\": {{\"color_lsb\": {tol}, \"edge_allowance_ratio\": {edge_allowance}}},\n",
            "  \"gpu_ms_total_all_sizes\": {gpu_ms_total:.6},\n",
            "  \"coverage_mismatch_total\": {edge_total},\n",
            "  \"color_mismatch_outside_edges_total\": {color_total},\n",
            "  \"covered_pixels_total\": {covered_total},\n",
            "  \"repeat_sha256_rgba_frame0_320x240\": [{repeats}],\n",
            "  \"ppm_files\": [{ppms}],\n",
            "  \"frames\": [\n{frames}\n  ]\n",
            "}}\n"
        ),
        unix_ms = unix_ms,
        git = git_revision(&root),
        name = json_escape(&g.adapter.name),
        vendor = g.adapter.vendor_id,
        device = g.adapter.device_id,
        vram = g.adapter.dedicated_vram,
        driver = json_escape(&g.adapter.driver_version),
        debug = json_escape(&g.debug_layer),
        yaw0 = depth3d::YAW_BASE,
        yaw_step = depth3d::YAW_PER_FRAME,
        pitch0 = depth3d::PITCH_BASE,
        pitch_step = depth3d::PITCH_PER_FRAME,
        func = depth3d::DEPTH_FUNC,
        depth_clear = depth3d::DEPTH_CLEAR,
        tol = COLOR_TOL,
        edge_allowance = EDGE_ALLOWANCE,
        gpu_ms_total = gpu_ms_total,
        edge_total = edge_total,
        color_total = color_total,
        covered_total = covered_total,
        repeats = repeat_json.join(", "),
        ppms = ppm_json.join(", "),
        frames = frames_json.join(",\n")
    );
    let json_path = dir.join(format!("{stem}.json"));
    fs::write(&json_path, &json).expect("write evidence JSON");
    eprintln!("evidence: {}", json_path.display());
    assert!(json_path.exists());
}
