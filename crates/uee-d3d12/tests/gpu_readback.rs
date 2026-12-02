//! Real GPU tests: render on the hardware adapter, read back, compare with the CPU
//! reference rasterizer. Skipped (reported, not passed) if no D3D12 device exists.
#![cfg(windows)]

use uee_d3d12::raster::{compare, to_unorm8};
use uee_d3d12::{reference, Gpu, Scene, CLEAR};

fn gpu() -> Option<Gpu> {
    match Gpu::new() {
        Ok(g) => {
            eprintln!(
                "adapter: {} (vendor 0x{:04x}), debug layer: {}",
                g.adapter.name, g.adapter.vendor_id, g.debug_layer
            );
            Some(g)
        }
        Err(e) => {
            eprintln!("NOT_TESTED: no D3D12 device: {e}");
            None
        }
    }
}

fn check(g: &mut Gpu, scene: Scene, w: u32, h: u32) {
    let run = g.render(scene, w, h, 1, 1).unwrap();
    let r = reference(scene, w, h);
    let d = compare(&run.image, &r, CLEAR.map(to_unorm8), 1);
    let covered = run
        .image
        .chunks_exact(4)
        .filter(|p| *p != CLEAR.map(to_unorm8))
        .count();
    eprintln!(
        "{scene:?} {w}x{h}: covered={covered} coverage_mismatch={} max_delta={} over_tol={}",
        d.coverage_mismatch, d.max_channel_delta, d.pixels_over_tolerance
    );
    assert_eq!(d.coverage_mismatch, 0, "coverage differs from reference");
    assert_eq!(d.pixels_over_tolerance, 0, "colour differs > 1 LSB");
    assert!(covered > 0);
}

#[test]
fn triangle_matches_reference() {
    let Some(mut g) = gpu() else { return };
    check(&mut g, Scene::Triangle, 256, 256);
    // Analytic oracle independent of the rasterizer: 8192 covered pixels.
    let run = g.render(Scene::Triangle, 256, 256, 1, 1).unwrap();
    assert_eq!(
        run.image
            .chunks_exact(4)
            .filter(|p| *p != [0, 0, 0, 255])
            .count(),
        8192
    );
}

#[test]
fn quad_four_colours_matches_reference() {
    let Some(mut g) = gpu() else { return };
    check(&mut g, Scene::Quad, 256, 256);
    let run = g.render(Scene::Quad, 256, 256, 1, 1).unwrap();
    let px = |x: usize, y: usize| &run.image[(y * 256 + x) * 4..(y * 256 + x) * 4 + 4];
    // Corners of the quad (pixel centres 32.5 / 223.5) are ~pure corner colours.
    assert!(
        px(32, 32)[0] > 245 && px(32, 32)[1] < 10,
        "TL red: {:?}",
        px(32, 32)
    );
    assert!(
        px(223, 32)[1] > 245 && px(223, 32)[0] < 10,
        "TR green: {:?}",
        px(223, 32)
    );
    assert!(
        px(223, 223)[2] > 245 && px(223, 223)[0] < 10,
        "BR blue: {:?}",
        px(223, 223)
    );
    assert!(
        px(32, 223).iter().all(|c| *c > 245),
        "BL white: {:?}",
        px(32, 223)
    );
    assert_eq!(px(10, 10), &[0, 0, 0, 255]);
}

#[test]
fn non_square_and_odd_sizes() {
    let Some(mut g) = gpu() else { return };
    for (w, h) in [(321, 179), (1920, 1080), (64, 512)] {
        check(&mut g, Scene::Triangle, w, h);
    }
}

#[test]
fn fill_last_instance_wins_and_is_deterministic() {
    let Some(mut g) = gpu() else { return };
    check(&mut g, Scene::Fill { instances: 17 }, 128, 128);
    let a = g
        .render(Scene::Fill { instances: 17 }, 128, 128, 5, 1)
        .unwrap()
        .image;
    let b = g
        .render(Scene::Fill { instances: 17 }, 128, 128, 5, 3)
        .unwrap()
        .image;
    assert_eq!(a, b, "frames-in-flight changed the image");
}

#[test]
fn timings_and_memory_are_reported() {
    let Some(mut g) = gpu() else { return };
    let run = g
        .render(Scene::Fill { instances: 8 }, 640, 360, 20, 2)
        .unwrap();
    assert_eq!(run.frame_ms.len(), 20);
    assert_eq!(run.gpu_ms.len(), 20, "one GPU timestamp pair per frame");
    assert!(
        run.gpu_ms.iter().all(|t| *t > 0.0 && *t < 1000.0),
        "{:?}",
        run.gpu_ms
    );
    assert!(run.vram_before.budget > 0);
    eprintln!(
        "VRAM local budget {} MiB, usage before {} MiB, after alloc {} MiB",
        run.vram_before.budget >> 20,
        run.vram_before.current_usage >> 20,
        run.vram_after_alloc.current_usage >> 20
    );
}

#[test]
fn invalid_parameters_are_rejected() {
    let Some(mut g) = gpu() else { return };
    assert_eq!(
        g.render(Scene::Triangle, 0, 10, 1, 1).unwrap_err().code(),
        "INVALID_STATE"
    );
    assert_eq!(
        g.render(Scene::Triangle, 10, 10, 1, 9).unwrap_err().code(),
        "INVALID_STATE"
    );
}
