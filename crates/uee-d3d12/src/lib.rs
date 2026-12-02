//! UEE graphics core (Direct3D 12).
//!
//! `Gpu` owns the device and queue shared by offscreen and windowed scene recording.
//! The windowed proof reads the actual swap-chain back buffer before Present.

pub mod depth3d;
pub mod frame;
pub mod memory;
pub mod perf;
pub mod queue;
pub mod raster;
pub mod residency;

#[cfg(windows)]
pub mod proof;

#[cfg(windows)]
mod gpu;
#[cfg(windows)]
pub use gpu::*;

/// HLSL for all built-in scenes (compiled at runtime with the OS d3dcompiler_47.dll).
///
/// `vs_depth` receives the eight cube clip-space vertices as root 32-bit constants
/// (`b0`, 8 × float4) — the CPU computes `P·V·M·v` once and both sides consume the exact
/// same `f32` values, so the GPU never performs matrix arithmetic for the 3D scene.
/// `CUBE_COL` / `CUBE_IDX` must stay identical to `depth3d::CUBE_COLORS` /
/// `depth3d::CUBE_INDICES` (the inverse-order negative-control test cross-checks them).
pub const SHADERS_HLSL: &str = r#"
struct V { float4 pos : SV_Position; float4 col : COLOR; };

V vs_tri(uint id : SV_VertexID) {
    const float2 p[3] = { float2(-0.5, -0.5), float2(0.0, 0.5), float2(0.5, -0.5) };
    const float4 c[3] = { float4(1,0,0,1), float4(0,1,0,1), float4(0,0,1,1) };
    V o; o.pos = float4(p[id], 0, 1); o.col = c[id]; return o;
}

V vs_quad(uint id : SV_VertexID) {
    const float2 p[4] = { float2(-0.75, 0.75), float2(0.75, 0.75), float2(0.75, -0.75), float2(-0.75, -0.75) };
    const float4 c[4] = { float4(1,0,0,1), float4(0,1,0,1), float4(0,0,1,1), float4(1,1,1,1) };
    const uint idx[6] = { 0, 1, 2, 0, 2, 3 };
    V o; o.pos = float4(p[idx[id]], 0, 1); o.col = c[idx[id]]; return o;
}

V vs_full(uint id : SV_VertexID, uint inst : SV_InstanceID) {
    const float2 p[3] = { float2(-1, -1), float2(-1, 3), float2(3, -1) };
    V o; o.pos = float4(p[id], 0, 1);
    o.col = float4(frac(inst * 0.37), frac(inst * 0.61), frac(inst * 0.13), 1);
    return o;
}

cbuffer DepthClip : register(b0) { float4 g_clip[8]; };

static const float3 CUBE_COL[8] = {
    float3(1.0, 0.0, 0.0), float3(0.0, 1.0, 0.0), float3(0.0, 0.0, 1.0), float3(1.0, 1.0, 0.0),
    float3(1.0, 0.0, 1.0), float3(0.0, 1.0, 1.0), float3(1.0, 0.5, 0.0), float3(1.0, 1.0, 1.0)
};

static const uint CUBE_IDX[36] = {
    0, 1, 2, 0, 2, 3,
    4, 6, 5, 4, 7, 6,
    0, 3, 7, 0, 7, 4,
    1, 5, 6, 1, 6, 2,
    0, 4, 5, 0, 5, 1,
    3, 2, 6, 3, 6, 7
};

V vs_depth(uint id : SV_VertexID) {
    uint vi = CUBE_IDX[id];
    V o;
    o.pos = g_clip[vi];
    o.col = float4(CUBE_COL[vi], 1.0);
    return o;
}

float4 ps(V i) : SV_Target { return i.col; }

struct T { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
Texture2D<float4> material_tex : register(t0);
SamplerState material_sampler : register(s0);

T vs_textured_depth(uint id : SV_VertexID) {
    uint vi = CUBE_IDX[id];
    uint axis = id / 12;
    float x = (vi ^ (vi >> 1)) & 1;
    float y = (vi >> 1) & 1;
    float z = vi >> 2;
    T o;
    o.pos = g_clip[vi];
    o.uv = axis == 0 ? float2(x, 1-y) : (axis == 1 ? float2(z, 1-y) : float2(x, z));
    return o;
}

float4 ps_textured_depth(T i) : SV_Target {
    return material_tex.SampleLevel(material_sampler, i.uv, 0);
}

Texture2DArray<float4> material_array : register(t1);
cbuffer TextureSelection : register(b1) { uint array_layer; uint mip_level; };

float4 ps_textured_array_depth(T i) : SV_Target {
    return material_array.SampleLevel(material_sampler, float3(i.uv, array_layer), mip_level);
}
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scene {
    /// One RGB triangle (2D, no depth).
    Triangle,
    /// Two triangles forming a quad with four corner colours (2D, no depth).
    Quad,
    /// `instances` full-screen triangles (overdraw workload for timing).
    Fill { instances: u32 },
    /// 3D cube, 12 triangles, depth-tested with a D32_FLOAT z-buffer; rotates with the
    /// frame number (`frame index 0` is the fixed verification pose).
    DepthCube,
}

pub const CLEAR: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// Reference image for a scene from the CPU rasterizer.
///
/// For the 2D scenes `frame` is ignored; for `Scene::DepthCube` it selects the rotated
/// pose (the GPU image returned by `Gpu::render*` is the pose of the final frame).
pub fn reference_at(scene: Scene, w: u32, h: u32, frame: u32) -> Vec<u8> {
    use raster::Vtx;
    let v = |x: f32, y: f32, c: [f32; 4]| Vtx { x, y, rgba: c };
    match scene {
        Scene::Triangle => raster::rasterize(
            w,
            h,
            CLEAR,
            &[[
                v(-0.5, -0.5, [1., 0., 0., 1.]),
                v(0.0, 0.5, [0., 1., 0., 1.]),
                v(0.5, -0.5, [0., 0., 1., 1.]),
            ]],
        ),
        Scene::Quad => {
            let (tl, tr, br, bl) = (
                v(-0.75, 0.75, [1., 0., 0., 1.]),
                v(0.75, 0.75, [0., 1., 0., 1.]),
                v(0.75, -0.75, [0., 0., 1., 1.]),
                v(-0.75, -0.75, [1., 1., 1., 1.]),
            );
            raster::rasterize(w, h, CLEAR, &[[tl, tr, br], [tl, br, bl]])
        }
        Scene::Fill { instances } => {
            let i = instances.saturating_sub(1) as f32;
            let fr = |x: f32| x - x.floor();
            let c = [fr(i * 0.37), fr(i * 0.61), fr(i * 0.13), 1.0];
            if instances == 0 {
                raster::rasterize(w, h, CLEAR, &[])
            } else {
                raster::rasterize(
                    w,
                    h,
                    CLEAR,
                    &[[v(-1., -1., c), v(-1., 3., c), v(3., -1., c)]],
                )
            }
        }
        Scene::DepthCube => depth3d::rasterize_cube(w, h, CLEAR, frame, true),
    }
}

/// Frame-0 reference (the fixed verification pose).
pub fn reference(scene: Scene, w: u32, h: u32) -> Vec<u8> {
    reference_at(scene, w, h, 0)
}

/// CPU reference of the depth-disabled negative control for `Scene::DepthCube`:
/// the same 12 triangles in the same draw order, no depth comparison (painter's
/// order), matching a GPU PSO with `DepthFunc = ALWAYS`.
pub fn reference_depth_disabled(w: u32, h: u32, frame: u32) -> Vec<u8> {
    depth3d::rasterize_cube(w, h, CLEAR, frame, false)
}
