//! Depth-tested 3D reference — independent CPU oracle for `Scene::DepthCube`.
//!
//! The GPU and this module consume **the same clip-space vertices**: `cube_clip_for_frame`
//! computes `clip = P·V·M·v` in `f64`, rounds the result to `f32` once, hands those exact
//! `f32` values to the GPU as root constants (32 DWORDs) and keeps the same `f32` values
//! here for rasterization. The GPU vertex shader therefore performs no matrix arithmetic,
//! so a GPU/CPU divergence can only come from the rasterizer itself (fill rule, attribute
//! interpolation, float precision), never from a different matrix.
//!
//! Pipeline replicated here:
//!   world (8 vertices at ±0.6, individual RGB) → model rotation around Y then X
//!   (frame-dependent) → right-handed look-at, eye (0,0,3), target origin, up +Y
//!   → right-handed perspective, FOV_Y = 60°, aspect = w/h, near 0.1, far 10, z ∈ [0,1]
//!   → D3D viewport transform → pixel-centre sampling with the top-left fill rule
//!   → perspective-correct attribute interpolation (`c = Σ λᵢcᵢ/wᵢ ÷ Σ λᵢ/wᵢ`)
//!   → `LESS_EQUAL` z-buffer (the depth the GPU compares and writes: NDC z, linear in
//!     screen space because `z_ndc = a + b/w` and 1/w is linear in screen space).
//!
//! `depth_test = false` reproduces the negative-control PSO (DepthFunc = ALWAYS): every
//! fragment passes and overwrites, i.e. painter's order, no depth comparison.

use crate::raster::to_unorm8;

/// Cube half extent in world units (vertices sit at ±CUBE_HALF on each axis).
pub const CUBE_HALF: f32 = 0.6;
/// Camera eye, world space. The camera looks down −Z at the origin.
pub const CAMERA_EYE: [f32; 3] = [0.0, 0.0, 3.0];
pub const FOV_Y_DEG: f32 = 60.0;
pub const NEAR: f32 = 0.1;
pub const FAR: f32 = 10.0;
/// Depth compare implemented by the GPU PSO and by `rasterize_depth`.
pub const DEPTH_FUNC: &str = "LESS_EQUAL";
/// Depth buffer clear value (D32_FLOAT).
pub const DEPTH_CLEAR: f32 = 1.0;
/// Rotation of the cube per frame (radians): frame 0 is the fixed verification pose.
pub const YAW_BASE: f64 = 0.55;
pub const YAW_PER_FRAME: f64 = 0.043;
pub const PITCH_BASE: f64 = 0.35;
pub const PITCH_PER_FRAME: f64 = 0.031;

/// Eight cube vertices, world space, with individual RGB colours.
pub const CUBE_POSITIONS: [[f32; 3]; 8] = [
    [-CUBE_HALF, -CUBE_HALF, -CUBE_HALF],
    [CUBE_HALF, -CUBE_HALF, -CUBE_HALF],
    [CUBE_HALF, CUBE_HALF, -CUBE_HALF],
    [-CUBE_HALF, CUBE_HALF, -CUBE_HALF],
    [-CUBE_HALF, -CUBE_HALF, CUBE_HALF],
    [CUBE_HALF, -CUBE_HALF, CUBE_HALF],
    [CUBE_HALF, CUBE_HALF, CUBE_HALF],
    [-CUBE_HALF, CUBE_HALF, CUBE_HALF],
];

/// Per-vertex colours (must match `CUBE_COL` in `SHADERS_HLSL` exactly; all values are
/// binary-exact in f32, so no literal rounding can differ between CPU and GPU).
pub const CUBE_COLORS: [[f32; 3]; 8] = [
    [1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, 0.0, 1.0],
    [1.0, 1.0, 0.0],
    [1.0, 0.0, 1.0],
    [0.0, 1.0, 1.0],
    [1.0, 0.5, 0.0],
    [1.0, 1.0, 1.0],
];

/// 12 triangles / 36 indices (must match `CUBE_IDX` in `SHADERS_HLSL`; the GPU draws
/// 36 non-indexed vertices and the order defines ALWAYS-mode overwrite order).
pub const CUBE_INDICES: [u16; 36] = [
    0, 1, 2, 0, 2, 3, // z = −0.6
    4, 6, 5, 4, 7, 6, // z = +0.6
    0, 3, 7, 0, 7, 4, // x = −0.6
    1, 5, 6, 1, 6, 2, // x = +0.6
    0, 4, 5, 0, 5, 1, // y = −0.6
    3, 2, 6, 3, 6, 7, // y = +0.6
];

/// Number of triangles drawn by the cube scene.
pub const CUBE_TRIANGLES: u32 = 12;

// ---------------------------------------------------------------------------
// Math (f64 internally; only the final clip coordinates are narrowed to f32)
// ---------------------------------------------------------------------------

fn mat_mul(a: &[[f64; 4]; 4], b: &[[f64; 4]; 4]) -> [[f64; 4]; 4] {
    let mut r = [[0.0f64; 4]; 4];
    for (i, row) in r.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            let mut s = 0.0;
            for k in 0..4 {
                s += a[i][k] * b[k][j];
            }
            *cell = s;
        }
    }
    r
}

fn rot_x(a: f64) -> [[f64; 4]; 4] {
    let (s, c) = a.sin_cos();
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, c, -s, 0.0],
        [0.0, s, c, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn rot_y(a: f64) -> [[f64; 4]; 4] {
    let (s, c) = a.sin_cos();
    [
        [c, 0.0, s, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [-s, 0.0, c, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// View matrix: eye (0,0,3) looking down −Z, up +Y (right-handed).
pub fn view_matrix() -> [[f64; 4]; 4] {
    let [ex, ey, ez] = [
        CAMERA_EYE[0] as f64,
        CAMERA_EYE[1] as f64,
        CAMERA_EYE[2] as f64,
    ];
    [
        [1.0, 0.0, 0.0, -ex],
        [0.0, 1.0, 0.0, -ey],
        [0.0, 0.0, 1.0, -ez],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// Right-handed perspective projection with D3D depth range [0,1]:
/// z_ndc(near) = 0, z_ndc(far) = 1.
pub fn projection_matrix(aspect: f64) -> [[f64; 4]; 4] {
    let f = 1.0 / (f64::to_radians(FOV_Y_DEG as f64) * 0.5).tan();
    let (n, fa) = (NEAR as f64, FAR as f64);
    [
        [f / aspect, 0.0, 0.0, 0.0],
        [0.0, f, 0.0, 0.0],
        [0.0, 0.0, fa / (n - fa), n * fa / (n - fa)],
        [0.0, 0.0, -1.0, 0.0],
    ]
}

/// Model matrix for a frame: rotate around Y (yaw) and X (pitch).
pub fn model_matrix(frame: u32) -> [[f64; 4]; 4] {
    let f = frame as f64;
    let yaw = YAW_BASE + YAW_PER_FRAME * f;
    let pitch = PITCH_BASE + PITCH_PER_FRAME * f;
    // v' = Ry · (Rx · v)
    mat_mul(&rot_y(yaw), &rot_x(pitch))
}

/// View-projection matrix (no model rotation).
pub fn view_projection(aspect: f64) -> [[f64; 4]; 4] {
    mat_mul(&projection_matrix(aspect), &view_matrix())
}

/// Full model-view-projection matrix for `frame`.
pub fn mvp_for_frame(frame: u32, aspect: f64) -> [[f64; 4]; 4] {
    let pv = view_projection(aspect);
    mat_mul(&pv, &model_matrix(frame))
}

fn transform(m: &[[f64; 4]; 4], v: [f64; 4]) -> [f64; 4] {
    let mut r = [0.0f64; 4];
    for (i, cell) in r.iter_mut().enumerate() {
        *cell = m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2] + m[i][3] * v[3];
    }
    r
}

/// The exact `f32` clip-space vertices handed to the GPU (root constants, 8 × float4).
pub fn cube_clip_for_frame(frame: u32, w: u32, h: u32) -> [[f32; 4]; 8] {
    let aspect = w as f64 / h as f64;
    let m = mvp_for_frame(frame, aspect);
    let mut out = [[0.0f32; 4]; 8];
    for (i, p) in CUBE_POSITIONS.iter().enumerate() {
        let c = transform(&m, [p[0] as f64, p[1] as f64, p[2] as f64, 1.0]);
        for k in 0..4 {
            out[i][k] = c[k] as f32;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// CPU rasterizer
// ---------------------------------------------------------------------------

/// One triangle in clip space with one RGB colour per vertex.
#[derive(Debug, Clone, Copy)]
pub struct DepthTri {
    pub clip: [[f32; 4]; 3],
    pub rgb: [[f32; 3]; 3],
}

/// Build the 12 cube triangles for `frame` (the same clip vertices the GPU receives).
pub fn cube_triangles(frame: u32, w: u32, h: u32) -> Vec<DepthTri> {
    let clip = cube_clip_for_frame(frame, w, h);
    CUBE_INDICES
        .chunks_exact(3)
        .map(|ix| {
            let i = [ix[0] as usize, ix[1] as usize, ix[2] as usize];
            DepthTri {
                clip: [clip[i[0]], clip[i[1]], clip[i[2]]],
                rgb: [CUBE_COLORS[i[0]], CUBE_COLORS[i[1]], CUBE_COLORS[i[2]]],
            }
        })
        .collect()
}

/// Per-vertex screen data: x, y (pixel space), z (NDC depth), 1/w.
fn screen_vertex(c: &[f32; 4], w: f64, h: f64) -> Option<[f64; 4]> {
    if c[3] <= 0.0 || !c[3].is_finite() {
        return None; // behind the eye — the GPU clipper drops such triangles.
    }
    let inv_w = 1.0 / c[3] as f64;
    let x = c[0] as f64 * inv_w;
    let y = c[1] as f64 * inv_w;
    let z = c[2] as f64 * inv_w;
    Some([(x + 1.0) * 0.5 * w, (1.0 - y) * 0.5 * h, z, inv_w])
}

/// Rasterize `tris` into an RGBA8 image cleared to `clear`, with a `LESS_EQUAL` z-buffer.
///
/// `depth_test = false` writes colour in draw order without depth comparison and without
/// depth writes — exactly what the DepthFunc = ALWAYS control PSO produces.
pub fn rasterize_depth(
    w: u32,
    h: u32,
    clear: [f32; 4],
    tris: &[DepthTri],
    depth_test: bool,
) -> Vec<u8> {
    rasterize_attributes(w, h, clear, tris, depth_test, |rgb| {
        [to_unorm8(rgb[0]), to_unorm8(rgb[1]), to_unorm8(rgb[2]), 255]
    })
}

fn rasterize_attributes(
    w: u32,
    h: u32,
    clear: [f32; 4],
    tris: &[DepthTri],
    depth_test: bool,
    shade: impl Fn([f32; 3]) -> [u8; 4],
) -> Vec<u8> {
    let cc = clear.map(to_unorm8);
    let mut img = vec![0u8; (w * h * 4) as usize];
    for px in img.chunks_exact_mut(4) {
        px.copy_from_slice(&cc);
    }
    let mut zbuf = vec![DEPTH_CLEAR as f64; (w * h) as usize];
    let (wf, hf) = (w as f64, h as f64);
    for t in tris {
        let Some(sv) = [
            screen_vertex(&t.clip[0], wf, hf),
            screen_vertex(&t.clip[1], wf, hf),
            screen_vertex(&t.clip[2], wf, hf),
        ]
        .into_iter()
        .collect::<Option<Vec<[f64; 4]>>>() else {
            continue;
        };
        // Normalize winding so the edge tests are uniform (D3D cull mode is NONE).
        let area = (sv[1][0] - sv[0][0]) * (sv[2][1] - sv[0][1])
            - (sv[1][1] - sv[0][1]) * (sv[2][0] - sv[0][0]);
        if !(area.is_finite()) || area == 0.0 {
            continue;
        }
        let (i0, i1, i2) = if area > 0.0 {
            (0usize, 1usize, 2usize)
        } else {
            (0, 2, 1)
        };
        let (pa, pb, pc) = (sv[i0], sv[i1], sv[i2]);
        let (ca, cb, cc_col) = (t.rgb[i0], t.rgb[i1], t.rgb[i2]);
        let area = area.abs();
        // Top-left fill rule: edge p→q is a "top" edge if horizontal and going right in
        // screen space, a "left" edge if going up (y decreasing).
        let top_left = |p: [f64; 4], q: [f64; 4]| -> bool {
            let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
            (dy == 0.0 && dx > 0.0) || dy < 0.0
        };
        let edge = |p: [f64; 4], q: [f64; 4], x: f64, y: f64| {
            (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0])
        };
        let tl = [top_left(pb, pc), top_left(pc, pa), top_left(pa, pb)];
        let minx = pa[0].min(pb[0]).min(pc[0]).floor().max(0.0) as u32;
        let maxx = (pa[0].max(pb[0]).max(pc[0]).ceil() as u32).min(w);
        let miny = pa[1].min(pb[1]).min(pc[1]).floor().max(0.0) as u32;
        let maxy = (pa[1].max(pb[1]).max(pc[1]).ceil() as u32).min(h);
        for py in miny..maxy {
            for px in minx..maxx {
                let (x, y) = (px as f64 + 0.5, py as f64 + 0.5);
                let e = [edge(pb, pc, x, y), edge(pc, pa, x, y), edge(pa, pb, x, y)];
                if !e.iter().zip(tl).all(|(&v, t)| v > 0.0 || (v == 0.0 && t)) {
                    continue;
                }
                let l = [e[0] / area, e[1] / area, e[2] / area];
                // GPU depth: NDC z is linear in screen space (z_ndc = a + b/w, 1/w linear).
                let z = l[0] * pa[2] + l[1] * pb[2] + l[2] * pc[2];
                if !(0.0..=1.0).contains(&z) {
                    continue; // outside the depth range; hardware clips this.
                }
                let idx = (py * w + px) as usize;
                if depth_test {
                    if z > zbuf[idx] {
                        continue; // LESS_EQUAL: equal or nearer fragment wins.
                    }
                    zbuf[idx] = z;
                }
                // Perspective-correct attribute interpolation.
                let iw = l[0] * pa[3] + l[1] * pb[3] + l[2] * pc[3];
                let o = idx * 4;
                let attributes = std::array::from_fn(|k| {
                    let num = l[0] * ca[k] as f64 * pa[3]
                        + l[1] * cb[k] as f64 * pb[3]
                        + l[2] * cc_col[k] as f64 * pc[3];
                    (num / iw) as f32
                });
                img[o..o + 4].copy_from_slice(&shade(attributes));
            }
        }
    }
    img
}

/// Rasterize the cube scene for `frame` with the CPU oracle.
pub fn rasterize_cube(w: u32, h: u32, clear: [f32; 4], frame: u32, depth_test: bool) -> Vec<u8> {
    let tris = cube_triangles(frame, w, h);
    rasterize_depth(w, h, clear, &tris, depth_test)
}

/// CPU reference for UV mapping and bilinear clamp sampling of an RGBA8 2×2 texture.
/// Texels are in row-major order. This does not call the graphics backend.
pub fn rasterize_textured_cube(
    w: u32,
    h: u32,
    clear: [f32; 4],
    frame: u32,
    texels: &[[u8; 4]; 4],
) -> Vec<u8> {
    rasterize_sampled_cube(w, h, clear, frame, texels, 2)
}

/// One layer of the owned RGBA8 proof array, with tightly packed row-major texels.
#[derive(Clone, Debug)]
pub struct DepthTextureLayer {
    pub mip0: [[u8; 4]; 16], // 4×4
    pub mip1: [[u8; 4]; 4],  // 2×2
}

impl DepthTextureLayer {
    /// Render an explicit mip with the independent CPU z-buffer and RGBA8 sampler.
    pub fn reference(
        &self,
        w: u32,
        h: u32,
        clear: [f32; 4],
        frame: u32,
        mip: u32,
    ) -> Option<Vec<u8>> {
        let (texels, dimension): (&[[u8; 4]], usize) = match mip {
            0 => (&self.mip0, 4),
            1 => (&self.mip1, 2),
            _ => return None,
        };
        Some(rasterize_sampled_cube(
            w, h, clear, frame, texels, dimension,
        ))
    }
}

fn rasterize_sampled_cube(
    w: u32,
    h: u32,
    clear: [f32; 4],
    frame: u32,
    texels: &[[u8; 4]],
    dimension: usize,
) -> Vec<u8> {
    let mut tris = cube_triangles(frame, w, h);
    for (i, tri) in tris.iter_mut().enumerate() {
        for (a, vi) in tri.rgb.iter_mut().zip(&CUBE_INDICES[i * 3..i * 3 + 3]) {
            let [x, y, z] = CUBE_POSITIONS[*vi as usize].map(|v| if v > 0.0 { 1.0 } else { 0.0 });
            *a = match i / 2 {
                0 | 1 => [x, 1.0 - y, 0.0],
                2 | 3 => [z, 1.0 - y, 0.0],
                _ => [x, z, 0.0],
            };
        }
    }
    rasterize_attributes(w, h, clear, &tris, true, |[u, v, _]| {
        let taps = |coord: f32| {
            let p = (coord * dimension as f32 - 0.5).clamp(0.0, (dimension - 1) as f32);
            let i = p.floor() as usize;
            (i, (i + 1).min(dimension - 1), p - i as f32)
        };
        let (x0, x1, x) = taps(u);
        let (y0, y1, y) = taps(v);
        std::array::from_fn(|k| {
            let line = |row: usize| {
                (1.0 - x) * texels[row * dimension + x0][k] as f32
                    + x * texels[row * dimension + x1][k] as f32
            };
            ((1.0 - y) * line(y0) + y * line(y1)).round() as u8
        })
    })
}

// ---------------------------------------------------------------------------
// GPU vs CPU comparison with an explicit edge allowance
// ---------------------------------------------------------------------------

/// Difference between a GPU depth-tested image and the CPU reference.
///
/// A pixel whose "covered vs cleared" classification differs is an **edge** pixel
/// (fill-rule rounding); colour is only compared where both sides agree that the pixel
/// is covered. `coverage_mismatch` therefore counts exactly the pixels allowed by the
/// documented edge allowance (≤ 0.5 % of the framebuffer is accepted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepthDiff {
    pub total_pixels: usize,
    pub covered_gpu: usize,
    pub covered_cpu: usize,
    pub coverage_mismatch: usize,
    pub color_over_tolerance: usize,
    pub max_channel_delta: u8,
}

impl DepthDiff {
    pub fn edge_ratio(&self) -> f64 {
        if self.total_pixels == 0 {
            return 0.0;
        }
        self.coverage_mismatch as f64 / self.total_pixels as f64
    }
    /// `true` if colour agrees within `tol` on every contract pixel and edge pixels stay
    /// within the allowance.
    pub fn is_match(&self, tol: u8, edge_allowance: f64) -> bool {
        self.color_over_tolerance == 0
            && self.max_channel_delta <= tol
            && self.edge_ratio() <= edge_allowance
            && self.covered_gpu > 0
    }
}

/// Compare a GPU image against a CPU reference image.
pub fn compare_depth(gpu: &[u8], cpu: &[u8], clear: [u8; 4], tol: u8) -> DepthDiff {
    let mut d = DepthDiff {
        total_pixels: gpu.len() / 4,
        covered_gpu: 0,
        covered_cpu: 0,
        coverage_mismatch: 0,
        color_over_tolerance: 0,
        max_channel_delta: 0,
    };
    for (g, r) in gpu.chunks_exact(4).zip(cpu.chunks_exact(4)) {
        let gc = g != clear;
        let rc = r != clear;
        d.covered_gpu += gc as usize;
        d.covered_cpu += rc as usize;
        if gc != rc {
            d.coverage_mismatch += 1;
            continue; // edge pixel: colour classification intentionally differs
        }
        if !gc {
            continue;
        }
        let m = g
            .iter()
            .zip(r)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        d.max_channel_delta = d.max_channel_delta.max(m);
        if m > tol {
            d.color_over_tolerance += 1;
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip_from_ndc(x: f32, y: f32, z: f32, w: f32) -> [f32; 4] {
        [x * w, y * w, z * w, w]
    }

    #[test]
    fn projection_maps_near_and_far_to_unit_depth() {
        let pv = view_projection(16.0 / 9.0);
        // Camera looks down −Z from z = 3: the near plane is at world z = 3 − near.
        let near_world = [0.0, 0.0, 3.0 - NEAR as f64, 1.0];
        let far_world = [0.0, 0.0, 3.0 - FAR as f64, 1.0];
        let cn = transform(&pv, near_world);
        let cf = transform(&pv, far_world);
        assert!(
            (cn[2] / cn[3]).abs() < 1e-6,
            "near z_ndc = {}",
            cn[2] / cn[3]
        );
        assert!(
            (cf[2] / cf[3] - 1.0).abs() < 1e-6,
            "far z_ndc = {}",
            cf[2] / cf[3]
        );
        // Right-handed: visible points have positive w.
        assert!(cn[3] > 0.0 && cf[3] > 0.0);
    }

    #[test]
    fn cube_stays_inside_the_frustum_for_rotating_frames() {
        for frame in 0..=40u32 {
            let clip = cube_clip_for_frame(frame, 320, 240);
            for (i, c) in clip.iter().enumerate() {
                assert!(
                    c[3] > 0.0,
                    "frame {frame} vertex {i} is behind the eye: {c:?}"
                );
                assert!(
                    (c[0]).abs() <= c[3] + 1e-5,
                    "frame {frame} vertex {i} outside x clip: {c:?}"
                );
                assert!(
                    (c[1]).abs() <= c[3] + 1e-5,
                    "frame {frame} vertex {i} outside y clip: {c:?}"
                );
                let z = c[2] / c[3];
                assert!(
                    (0.0..=1.0).contains(&z),
                    "frame {frame} vertex {i} outside depth: {z}"
                );
            }
        }
    }

    #[test]
    fn frame_zero_is_fixed_and_later_frames_rotate() {
        let a = cube_clip_for_frame(0, 320, 240);
        let b = cube_clip_for_frame(0, 320, 240);
        assert_eq!(a, b, "frame 0 must be deterministic");
        let c = cube_clip_for_frame(1, 320, 240);
        assert_ne!(a, c, "rotation must depend on the frame number");
        // Aspect ratio changes the projection.
        assert_ne!(a, cube_clip_for_frame(0, 192, 108));
    }

    #[test]
    fn depth_test_changes_the_cpu_image() {
        // This is the CPU half of the negative control: if depth were ignored, hidden
        // (back-facing) cube triangles would paint over visible ones.
        let (w, h) = (320, 240);
        let with_depth = rasterize_cube(w, h, crate::CLEAR, 0, true);
        let without_depth = rasterize_cube(w, h, crate::CLEAR, 0, false);
        let diff = with_depth
            .chunks_exact(4)
            .zip(without_depth.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        let covered = with_depth
            .chunks_exact(4)
            .filter(|p| **p != [0, 0, 0, 255])
            .count();
        assert!(
            covered > 1000,
            "cube should cover a large area, got {covered}"
        );
        assert!(
            diff > 500,
            "depth test must change the image, only {diff} of {covered} covered pixels differ"
        );
    }

    #[test]
    fn near_fragment_wins_regardless_of_draw_order() {
        // Two full-viewport triangles, same geometry, different depth and colour.
        let (w, h) = (64, 64);
        let tri = |z: f32, rgb: [f32; 3]| DepthTri {
            clip: [
                clip_from_ndc(-1.0, -1.0, z, 1.0),
                clip_from_ndc(3.0, -1.0, z, 1.0),
                clip_from_ndc(-1.0, 3.0, z, 1.0),
            ],
            rgb: [rgb; 3],
        };
        let far = tri(0.8, [1.0, 0.0, 0.0]);
        let near = tri(0.2, [0.0, 1.0, 0.0]);
        let a = rasterize_depth(w, h, [0.0; 4], &[far, near], true);
        let b = rasterize_depth(w, h, [0.0; 4], &[near, far], true);
        assert_eq!(a, b, "z-buffer result must be order independent");
        assert_eq!(
            &a[0..4],
            &[0, 255, 0, 255],
            "near (green) triangle must win"
        );
        // Without depth tests, order decides.
        let c = rasterize_depth(w, h, [0.0; 4], &[far, near], false);
        let d = rasterize_depth(w, h, [0.0; 4], &[near, far], false);
        assert_eq!(&c[0..4], &[0, 255, 0, 255]);
        assert_eq!(&d[0..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn attributes_are_interpolated_perspective_correctly() {
        // Triangle whose screen-space vertices land on pixel centres: A(0.5,0.5),
        // B(100.5,0.5), C(0.5,100.5) in a 128×128 target. Pixel (25,25) has screen
        // barycentrics exactly (0.5, 0.25, 0.25). With w = 1, 3, 2 and colours R/G/B:
        //   iw = 0.5 + 0.25/3 + 0.25/2 = 0.708333…
        //   c  = ((λᵢcᵢ/wᵢ)) / iw  →  R 180, G 30, B 45   (affine would be 128/64/64)
        let (w, h) = (128u32, 128u32);
        let ndc = |sx: f64, sy: f64| -> (f32, f32) {
            let x = (2.0 * sx / w as f64 - 1.0) as f32;
            let y = (1.0 - 2.0 * sy / h as f64) as f32;
            (x, y)
        };
        let (ax, ay) = ndc(0.5, 0.5);
        let (bx, by) = ndc(100.5, 0.5);
        let (cx, cy) = ndc(0.5, 100.5);
        let tri = DepthTri {
            clip: [
                clip_from_ndc(ax, ay, 0.1, 1.0),
                clip_from_ndc(bx, by, 0.1, 3.0),
                clip_from_ndc(cx, cy, 0.1, 2.0),
            ],
            rgb: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        };
        let img = rasterize_depth(w, h, [0.0; 4], &[tri], true);
        let px = &img[(25 * w as usize + 25) * 4..(25 * w as usize + 25) * 4 + 4];
        let expect = [180, 30, 45];
        for k in 0..3 {
            assert!(
                (px[k] as i32 - expect[k]).abs() <= 1,
                "channel {k}: got {px:?}, want {expect:?}"
            );
        }
    }

    #[test]
    fn compare_depth_allows_edge_pixels_but_not_colour_errors() {
        let clear = [0, 0, 0, 255];
        let a = vec![255u8, 0, 0, 255, 0, 0, 0, 255];
        let same = a.clone();
        let d = compare_depth(&a, &same, clear, 1);
        assert!(d.is_match(1, 0.0), "{d:?}");
        // Coverage disagreement = edge pixel.
        let mut edge = a.clone();
        edge[4..8].copy_from_slice(&[10, 20, 30, 255]);
        let d = compare_depth(&a, &edge, clear, 1);
        assert_eq!(d.coverage_mismatch, 1);
        assert!(d.is_match(1, 0.5));
        assert!(!d.is_match(1, 0.0), "edge allowance must be enforced");
        // Colour disagreement on a covered pixel must fail.
        let mut wrong = a.clone();
        wrong[0] = 200;
        let d = compare_depth(&a, &wrong, clear, 1);
        assert_eq!(d.color_over_tolerance, 1);
        assert!(!d.is_match(1, 0.5));
    }
}
