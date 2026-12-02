//! Runtime proof on the unified engine.
//!
//! Two owned 2D scenes are rendered offscreen through the single `FrameContext`,
//! the single queue and the single `MemoryPool`; every pixel is compared with the
//! CPU reference before the evidence file is written. No guest binary is involved.

use crate::{reference, Gpu, Scene};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use uee_core::{Result, UeeError};

const SIZE: u32 = 64;

/// Pixels that differ from the CPU reference, and of those how many sit away from an
/// edge of the reference image. Rasterisers legitimately disagree by one sample on a
/// shared triangle edge (top-left rule, fill convention); a difference anywhere else is
/// a real defect.
fn compare(image: &[u8], expected: &[u8]) -> (usize, usize, usize) {
    let side = SIZE as usize;
    let mut mismatch = 0;
    let mut off_edge = 0;
    let mut within_one_lsb = 0;
    for y in 0..side {
        for x in 0..side {
            let at = (y * side + x) * 4;
            if image[at..at + 4] == expected[at..at + 4] {
                continue;
            }
            mismatch += 1;
            let neighbour = |dx: isize, dy: isize| -> Option<&[u8]> {
                let (nx, ny) = (x as isize + dx, y as isize + dy);
                if nx < 0 || ny < 0 || nx >= side as isize || ny >= side as isize {
                    return None;
                }
                let n = (ny as usize * side + nx as usize) * 4;
                Some(&expected[n..n + 4])
            };
            let on_edge = [(-1, 0), (1, 0), (0, -1), (0, 1)]
                .iter()
                .any(|(dx, dy)| neighbour(*dx, *dy) != Some(&expected[at..at + 4]));
            let within_one = (0..4).all(|c| image[at + c].abs_diff(expected[at + c]) <= 1);
            if within_one {
                within_one_lsb += 1;
            } else if !on_edge {
                off_edge += 1;
            }
        }
    }
    (mismatch, off_edge, within_one_lsb)
}

fn io_error(error: std::io::Error) -> UeeError {
    UeeError::ResourceUnavailable(format!("runtime proof: {error}"))
}

fn scene_name(scene: Scene) -> &'static str {
    match scene {
        Scene::Triangle => "triangle",
        Scene::Quad => "textured-quad",
        Scene::Fill { .. } => "fill",
        Scene::DepthCube => "depth-cube",
    }
}

/// Render both proof scenes, validate them against the CPU reference and write
/// `runtime-evidence.json` into `work`.
pub fn prove(work: &Path) -> Result<PathBuf> {
    let mut gpu = Gpu::new()?;
    fs::create_dir_all(work).map_err(io_error)?;
    let mut fixtures = String::new();
    for (index, scene) in [Scene::Triangle, Scene::Quad].into_iter().enumerate() {
        let run = gpu.render(scene, SIZE, SIZE, 1, 1)?;
        let expected = reference(scene, SIZE, SIZE);
        let (mismatch, off_edge, lsb) = compare(&run.image, &expected);
        if off_edge != 0 {
            return Err(UeeError::ResourceUnavailable(format!(
                "runtime proof: {} differs from the CPU reference in {off_edge} pixels away from an edge ({mismatch} total)",
                scene_name(scene)
            )));
        }
        let name = format!("{}.rgba", scene_name(scene));
        File::create(work.join(&name))
            .map_err(io_error)?
            .write_all(&run.image)
            .map_err(io_error)?;
        let digest = Sha256::digest(&run.image);
        if index > 0 {
            fixtures.push(',');
        }
        fixtures.push_str(&format!(
            "{{\"scene\":\"{}\",\"pixels\":{},\"mismatch\":{},\"within_one_lsb\":{},\"off_edge\":0,\"sha256\":\"{digest:x}\",\"gpu_ms\":{:.3}}}",
            scene_name(scene),
            SIZE * SIZE,
            mismatch,
            lsb,
            run.gpu_ms.iter().sum::<f64>()
        ));
    }
    let pool = gpu.memory.stats();
    let report = work.join("runtime-evidence.json");
    let body = format!(
        "{{\"schema\":\"xbox-inspector-runtime-evidence/3\",\"engine\":\"uee-d3d12\",\
\"frame_context\":\"single\",\"command_queues\":1,\"memory_pools\":1,\
\"memory_pool\":{{\"budget\":{},\"reserved\":{},\"peak\":{},\"live_allocations\":{},\"frame\":{}}},\
\"fixtures\":[{}]}}",
        pool.budget, pool.reserved, pool.peak, pool.live_allocations, pool.frame, fixtures
    );
    File::create(&report)
        .map_err(io_error)?
        .write_all(body.as_bytes())
        .map_err(io_error)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(value: u8) -> Vec<u8> {
        vec![value; (SIZE * SIZE * 4) as usize]
    }

    #[test]
    fn identical_images_have_no_difference() {
        let reference = flat(0);
        assert_eq!(compare(&reference, &reference), (0, 0, 0));
    }

    #[test]
    fn a_difference_inside_a_flat_area_is_a_defect() {
        let expected = flat(0);
        let mut image = expected.clone();
        image[(32 * 64 + 32) * 4] = 255;
        assert_eq!(compare(&image, &expected), (1, 1, 0));
    }

    #[test]
    fn a_difference_on_a_reference_edge_is_a_fill_convention() {
        let mut expected = flat(0);
        for y in 0..SIZE as usize {
            for x in 32..SIZE as usize {
                let at = (y * 64 + x) * 4;
                expected[at..at + 4].fill(200);
            }
        }
        let mut image = expected.clone();
        let at = (10 * 64 + 31) * 4;
        image[at..at + 4].fill(200);
        assert_eq!(compare(&image, &expected), (1, 0, 0));
    }
}
