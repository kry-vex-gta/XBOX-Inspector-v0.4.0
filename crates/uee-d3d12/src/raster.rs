//! CPU reference rasterizer — the independent oracle for GPU readback.
//!
//! Implements D3D11/12 rasterization rules for non-MSAA triangles: sample at pixel
//! centers, top-left fill rule, linear attribute interpolation (w = 1), and
//! float→UNORM8 conversion by round-to-nearest.

#[derive(Debug, Clone, Copy)]
pub struct Vtx {
    /// NDC position (x right, y up).
    pub x: f32,
    pub y: f32,
    pub rgba: [f32; 4],
}

pub fn to_unorm8(c: f32) -> u8 {
    (c.clamp(0.0, 1.0) * 255.0 + 0.5).floor() as u8
}

/// Rasterize triangles into an RGBA8 image cleared to `clear`.
pub fn rasterize(w: u32, h: u32, clear: [f32; 4], tris: &[[Vtx; 3]]) -> Vec<u8> {
    let mut img = Vec::with_capacity((w * h * 4) as usize);
    let cc = clear.map(to_unorm8);
    for _ in 0..w * h {
        img.extend_from_slice(&cc);
    }
    for t in tris {
        // NDC → pixel space (D3D viewport transform).
        let p: Vec<(f64, f64)> = t
            .iter()
            .map(|v| {
                (
                    ((v.x as f64) + 1.0) * 0.5 * w as f64,
                    (1.0 - v.y as f64) * 0.5 * h as f64,
                )
            })
            .collect();
        let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[1].1 - p[0].1) * (p[2].0 - p[0].0);
        if area == 0.0 {
            continue;
        }
        // Normalize to clockwise-in-screen (positive area) so edge tests are uniform.
        let (i0, i1, i2) = if area > 0.0 { (0, 1, 2) } else { (0, 2, 1) };
        let (a, b, c) = (p[i0], p[i1], p[i2]);
        let (va, vb, vc) = (t[i0], t[i1], t[i2]);
        let area = area.abs();
        // Edge (p→q) is "top" if horizontal and the interior is below; "left" if going up.
        let top_left = |p: (f64, f64), q: (f64, f64)| -> bool {
            let (dx, dy) = (q.0 - p.0, q.1 - p.1);
            (dy == 0.0 && dx > 0.0) || dy < 0.0
        };
        let edge = |p: (f64, f64), q: (f64, f64), x: f64, y: f64| {
            (q.0 - p.0) * (y - p.1) - (q.1 - p.1) * (x - p.0)
        };
        let tl = [top_left(b, c), top_left(c, a), top_left(a, b)];
        let minx = a.0.min(b.0).min(c.0).floor().max(0.0) as u32;
        let maxx = (a.0.max(b.0).max(c.0).ceil() as u32).min(w);
        let miny = a.1.min(b.1).min(c.1).floor().max(0.0) as u32;
        let maxy = (a.1.max(b.1).max(c.1).ceil() as u32).min(h);
        for py in miny..maxy {
            for px in minx..maxx {
                let (x, y) = (px as f64 + 0.5, py as f64 + 0.5);
                let e = [edge(b, c, x, y), edge(c, a, x, y), edge(a, b, x, y)];
                let inside = e.iter().zip(tl).all(|(&v, t)| v > 0.0 || (v == 0.0 && t));
                if !inside {
                    continue;
                }
                let (l0, l1, l2) = (e[0] / area, e[1] / area, e[2] / area);
                let o = ((py * w + px) * 4) as usize;
                for k in 0..4 {
                    let v =
                        l0 * va.rgba[k] as f64 + l1 * vb.rgba[k] as f64 + l2 * vc.rgba[k] as f64;
                    img[o + k] = to_unorm8(v as f32);
                }
            }
        }
    }
    img
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diff {
    pub coverage_mismatch: usize,
    pub max_channel_delta: u8,
    pub pixels_over_tolerance: usize,
}

/// Compare a GPU image with the reference. Coverage = "pixel differs from clear colour".
pub fn compare(gpu: &[u8], reference: &[u8], clear: [u8; 4], tol: u8) -> Diff {
    let mut d = Diff {
        coverage_mismatch: 0,
        max_channel_delta: 0,
        pixels_over_tolerance: 0,
    };
    for (g, r) in gpu.chunks_exact(4).zip(reference.chunks_exact(4)) {
        if (g == clear) != (r == clear) {
            d.coverage_mismatch += 1;
        }
        let m = g
            .iter()
            .zip(r)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        d.max_channel_delta = d.max_channel_delta.max(m);
        if m > tol {
            d.pixels_over_tolerance += 1;
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f32, y: f32, c: [f32; 4]) -> Vtx {
        Vtx { x, y, rgba: c }
    }

    #[test]
    fn shared_edge_covered_exactly_once() {
        // Two triangles of a quad: every pixel inside is written by exactly one triangle.
        let w = 64;
        let (tl, tr, br, bl) = ((-0.5, 0.5), (0.5, 0.5), (0.5, -0.5), (-0.5, -0.5));
        let c = [1.0, 1.0, 1.0, 1.0];
        let t1 = [v(tl.0, tl.1, c), v(tr.0, tr.1, c), v(br.0, br.1, c)];
        let t2 = [v(tl.0, tl.1, c), v(br.0, br.1, c), v(bl.0, bl.1, c)];
        let a = rasterize(w, w, [0.0; 4], &[t1]);
        let b = rasterize(w, w, [0.0; 4], &[t2]);
        let mut both = 0;
        let mut either = 0;
        for i in 0..(w * w) as usize {
            let (x, y) = (a[i * 4] != 0, b[i * 4] != 0);
            both += (x && y) as usize;
            either += (x || y) as usize;
        }
        assert_eq!(both, 0);
        assert_eq!(either, 32 * 32);
    }

    #[test]
    fn triangle_area_matches_coverage() {
        let c = [1.0; 4];
        let img = rasterize(
            256,
            256,
            [0.0; 4],
            &[[v(-0.5, -0.5, c), v(0.0, 0.5, c), v(0.5, -0.5, c)]],
        );
        let n = img.chunks_exact(4).filter(|p| p[0] != 0).count();
        // Analytic area 128*128/2 = 8192; no edge passes through a pixel center.
        assert_eq!(n, 8192);
    }

    #[test]
    fn unorm_rounding() {
        assert_eq!(to_unorm8(0.5), 128);
        assert_eq!(to_unorm8(1.0), 255);
        assert_eq!(to_unorm8(-1.0), 0);
    }
}
