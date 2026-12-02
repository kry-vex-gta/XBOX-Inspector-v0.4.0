//! Which upscaler mode a render size calls for, and the camera constants that
//! go with it. Ported from `VIctory-NVIDIA-main`
//! `crates/victory-gpu/src/streamline/plan.rs` (the part that needs no library).

pub type Vec2 = [f32; 2];
/// Row-major 4x4, rows as stored (Streamline's layout).
pub type Mat4 = [[f32; 4]; 4];

// `sl::DLSSMode`.
pub const DLSS_OFF: u32 = 0;
pub const DLSS_MAX_PERFORMANCE: u32 = 1;
pub const DLSS_BALANCED: u32 = 2;
pub const DLSS_MAX_QUALITY: u32 = 3;
pub const DLSS_ULTRA_PERFORMANCE: u32 = 4;
pub const DLSS_ULTRA_QUALITY: u32 = 5;
pub const DLSS_DLAA: u32 = 6;

/// `VICTORY_DLSS_MODE`: the render scale asked for, named as DLSS names its modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Dlaa,
    Quality,
    Balanced,
    Performance,
    UltraPerformance,
}

impl Mode {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "dlaa" | "native" => Mode::Dlaa,
            "quality" => Mode::Quality,
            "balanced" => Mode::Balanced,
            "performance" => Mode::Performance,
            "ultraperformance" | "ultra-performance" | "ultra_performance"
            | "ultra performance" => Mode::UltraPerformance,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Mode::Dlaa => "dlaa",
            Mode::Quality => "quality",
            Mode::Balanced => "balanced",
            Mode::Performance => "performance",
            Mode::UltraPerformance => "ultraperformance",
        }
    }

    /// The render size over the output size (DLSS's ratios).
    pub fn scale(self) -> f32 {
        match self {
            Mode::Dlaa => 1.0,
            Mode::Quality => 2.0 / 3.0,
            Mode::Balanced => 0.58,
            Mode::Performance => 0.5,
            Mode::UltraPerformance => 1.0 / 3.0,
        }
    }

    /// The FidelityFX quality mode of the same ratio (`FFX_UPSCALER_MODE_*`).
    pub fn ffx_mode(self) -> u8 {
        match self {
            Mode::Dlaa => 0,
            Mode::Quality => 1,
            Mode::Balanced => 2,
            Mode::Performance => 3,
            Mode::UltraPerformance => 4,
        }
    }

    /// The `sl::DLSSMode` of the same ratio.
    pub fn sl_mode(self) -> u32 {
        match self {
            Mode::Dlaa => DLSS_DLAA,
            Mode::Quality => DLSS_MAX_QUALITY,
            Mode::Balanced => DLSS_BALANCED,
            Mode::Performance => DLSS_MAX_PERFORMANCE,
            Mode::UltraPerformance => DLSS_ULTRA_PERFORMANCE,
        }
    }

    /// The mode the title has room for: DLAA's scene is the whole output, which
    /// only fits where that is no larger than the scene the title laid out.
    pub fn for_scene(self, full_size_fits: bool) -> Self {
        if !full_size_fits && self == Mode::Dlaa {
            Mode::Quality
        } else {
            self
        }
    }

    /// On Series S the title renders at quality's scale; DLAA's scene stops it
    /// during the boot screens (measured in the source project).
    pub fn on_console(self, series_s: bool) -> Self {
        if series_s && self == Mode::Dlaa {
            Mode::Quality
        } else {
            self
        }
    }

    /// The render size of `output` at this scale (truncated, as the title does).
    pub fn render_size(self, output: [u32; 2]) -> [u32; 2] {
        output.map(|v| (v as f32 * self.scale()) as u32)
    }

    /// The mode whose scene for `output` is `size` (within a pixel), if one is.
    pub fn of_size(size: [u32; 2], output: [u32; 2]) -> Option<Self> {
        [
            Mode::Dlaa,
            Mode::Quality,
            Mode::Balanced,
            Mode::Performance,
            Mode::UltraPerformance,
        ]
        .into_iter()
        .find(|m| {
            m.render_size(output)
                .iter()
                .zip(size)
                .all(|(a, b)| a.abs_diff(b) <= 1)
        })
    }
}

/// The one render size the upscaler answered for every mode, if it answered the
/// same for all (a driver-side DLSS override does that).
pub fn one_size_for_all(sizes: &[(u32, Option<[u32; 2]>)]) -> Option<[u32; 2]> {
    let first = sizes.first()?.1?;
    (sizes.len() > 1 && sizes.iter().all(|s| s.1 == Some(first))).then_some(first)
}

/// `VICTORY_DLSS_PRESET=auto`: not a preset but a promise to name one per mode.
pub const AUTO: u32 = u32::MAX;

/// The DLSS model for every mode, or [`AUTO`].
pub fn preset(name: &str) -> Option<u32> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "" | "default" => 0,
        "auto" | "recommended" => AUTO,
        "e" => 5,
        "f" => 6,
        "j" => 10,
        "k" => 11,
        "l" => 12,
        "m" => 13,
        _ => return None,
    })
}

/// The model to hand to Streamline for `mode`: `asked`, or, for [`AUTO`], the
/// per-mode model (`M` for performance, `L` for ultra performance, `K` else).
pub fn resolve(asked: u32, mode: u32) -> u32 {
    if asked != AUTO {
        return asked;
    }
    match mode {
        DLSS_MAX_PERFORMANCE => 13,
        DLSS_ULTRA_PERFORMANCE => 12,
        _ => 11,
    }
}

pub fn preset_name(asked: u32) -> &'static str {
    match asked {
        0 => "default",
        5 => "e",
        6 => "f",
        10 => "j",
        11 => "k",
        12 => "l",
        13 => "m",
        AUTO => "auto",
        _ => "?",
    }
}

pub fn sl_mode_name(mode: u32) -> &'static str {
    match mode {
        DLSS_OFF => "off",
        DLSS_MAX_PERFORMANCE => "performance",
        DLSS_BALANCED => "balanced",
        DLSS_MAX_QUALITY => "quality",
        DLSS_ULTRA_PERFORMANCE => "ultra performance",
        DLSS_ULTRA_QUALITY => "ultra quality",
        DLSS_DLAA => "DLAA",
        _ => "?",
    }
}

/// The DLSS modes tried for a render size, largest render size first.
pub const MODES: [u32; 6] = [
    DLSS_DLAA,
    DLSS_ULTRA_QUALITY,
    DLSS_MAX_QUALITY,
    DLSS_BALANCED,
    DLSS_MAX_PERFORMANCE,
    DLSS_ULTRA_PERFORMANCE,
];

/// The DLSS mode for a title that renders `render` for an `output`: of the modes
/// whose optimal render size (from the library) holds `render`, the smallest.
pub fn pick_mode(
    render: [u32; 2],
    output: [u32; 2],
    optimal: impl Fn(u32) -> Option<[u32; 2]>,
) -> Option<u32> {
    if render[0] == 0 || render[1] == 0 || render[0] > output[0] || render[1] > output[1] {
        return None;
    }
    MODES
        .iter()
        .filter_map(|&mode| optimal(mode).map(|size| (mode, size)))
        .filter(|&(_, size)| {
            size[0] >= render[0]
                && size[1] >= render[1]
                && size[0] <= output[0]
                && size[1] <= output[1]
        })
        .min_by_key(|&(_, size)| u64::from(size[0]) * u64::from(size[1]))
        .map(|(mode, _)| mode)
}

// FidelityFX API upscale flags (`FFX_UPSCALE_ENABLE_*`).
pub const FFX_HIGH_DYNAMIC_RANGE: u32 = 1 << 0;
pub const FFX_DISPLAY_RESOLUTION_MOTION_VECTORS: u32 = 1 << 1;
pub const FFX_MOTION_VECTORS_JITTER_CANCELLATION: u32 = 1 << 2;
pub const FFX_DEPTH_INVERTED: u32 = 1 << 3;
pub const FFX_DEPTH_INFINITE: u32 = 1 << 4;
pub const FFX_AUTO_EXPOSURE: u32 = 1 << 5;

/// A FidelityFX resource state as the host state it means; `None` for generic
/// read and indirect arguments, which a texture the upscaler reads cannot be in.
pub fn host_state(state: u32) -> Option<u32> {
    Some(match state {
        0x1 | 0x80 => 0,  // common, present
        0x2 => 0x8,       // unordered access
        0x4 => 0x40,      // compute read
        0x8 => 0x80,      // pixel read
        0xc => 0xc0,      // both
        0x10 => 0x800,    // copy source
        0x20 => 0x400,    // copy destination
        0x100 => 0x4,     // render target
        0x200 => 0x10,    // depth write
        _ => return None, // generic read, indirect arguments
    })
}

/// The state the upscaler is told an input is in: the one the title gave, or,
/// where that cannot be a texture's, shader resource.
pub fn input_state(ffx_state: u32) -> u32 {
    host_state(ffx_state)
        .filter(|&s| s != 0x800 && s != 0x400 && s != 0)
        .unwrap_or(0xc0)
}

/// The state the upscaler is told the output is in: unordered access.
pub fn output_state(ffx_state: u32) -> u32 {
    host_state(ffx_state).filter(|&s| s == 0x8).unwrap_or(0x8)
}

pub const IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// What an upscaling says of the camera, and of how to read its inputs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub jitter: Vec2,
    /// Multiplies the motion vectors into render pixels (FidelityFX).
    pub motion_scale: Vec2,
    pub render: [u32; 2],
    pub output: [u32; 2],
    pub near: f32,
    pub far: f32,
    pub fov_y: f32,
    pub reset: bool,
    /// The context's creation flags (`FFX_*`).
    pub flags: u32,
}

impl Camera {
    pub fn depth_inverted(&self) -> bool {
        self.flags & FFX_DEPTH_INVERTED != 0
    }

    pub fn display_motion_vectors(&self) -> bool {
        self.flags & FFX_DISPLAY_RESOLUTION_MOTION_VECTORS != 0
    }

    /// The camera with its nearer plane as the near one: the title, whose depth
    /// is inverted, names the far plane first.
    pub fn planes_in_order(&self) -> Camera {
        let mut camera = *self;
        if self.near > self.far && self.far > 0.0 {
            (camera.near, camera.far) = (self.far, self.near);
        }
        camera
    }

    pub fn motion_size(&self) -> [u32; 2] {
        if self.display_motion_vectors() {
            self.output
        } else {
            self.render
        }
    }

    /// Streamline's motion vector scale: FidelityFX's per-pixel scale back into
    /// the size the vectors cover.
    pub fn mvec_scale(&self, multiplier: Vec2) -> Vec2 {
        let size = self.motion_size();
        [0, 1].map(|i| self.motion_scale[i] * multiplier[i] / size[i].max(1) as f32)
    }

    pub fn aspect(&self) -> f32 {
        self.render[0].max(1) as f32 / self.render[1].max(1) as f32
    }

    /// The projection the constants carry: made of the field of view, the
    /// aspect and the depth range; camera motion is in the motion vectors.
    pub fn view_to_clip(&self) -> Mat4 {
        projection(
            self.near,
            self.far,
            self.fov_y,
            self.aspect(),
            self.depth_inverted(),
        )
    }

    pub fn clip_to_view(&self) -> Mat4 {
        invert(&self.view_to_clip()).unwrap_or(IDENTITY)
    }
}

/// A left-handed perspective projection in Streamline's layout (row vectors,
/// rows as stored): depth 0 at `near` and 1 at `far`, or reversed; a far plane
/// past 1e30 (or not finite) is at infinity. Degenerate inputs give identity.
pub fn projection(near: f32, far: f32, fov_y: f32, aspect: f32, inverted: bool) -> Mat4 {
    if !(near > 0.0 && fov_y > 0.0 && fov_y < std::f32::consts::PI && aspect > 0.0) || near.is_nan()
    {
        return IDENTITY;
    }
    let y = 1.0 / (fov_y * 0.5).tan();
    let x = y / aspect;
    let infinite = !far.is_finite() || far > 1e30 || far <= near;
    let (a, b) = match (infinite, inverted) {
        (false, false) => (far / (far - near), -near * far / (far - near)),
        (false, true) => (near / (near - far), far * near / (far - near)),
        (true, false) => (1.0, -near),
        (true, true) => (0.0, near),
    };
    [
        [x, 0.0, 0.0, 0.0],
        [0.0, y, 0.0, 0.0],
        [0.0, 0.0, a, 1.0],
        [0.0, 0.0, b, 0.0],
    ]
}

/// A 4x4 inverse by cofactors in f64; `None` if singular.
pub fn invert(m: &Mat4) -> Option<Mat4> {
    let a: [f64; 16] = std::array::from_fn(|i| f64::from(m[i / 4][i % 4]));
    let mut inv = [0f64; 16];
    inv[0] = a[5] * a[10] * a[15] - a[5] * a[11] * a[14] - a[9] * a[6] * a[15]
        + a[9] * a[7] * a[14]
        + a[13] * a[6] * a[11]
        - a[13] * a[7] * a[10];
    inv[4] = -a[4] * a[10] * a[15] + a[4] * a[11] * a[14] + a[8] * a[6] * a[15]
        - a[8] * a[7] * a[14]
        - a[12] * a[6] * a[11]
        + a[12] * a[7] * a[10];
    inv[8] = a[4] * a[9] * a[15] - a[4] * a[11] * a[13] - a[8] * a[5] * a[15]
        + a[8] * a[7] * a[13]
        + a[12] * a[5] * a[11]
        - a[12] * a[7] * a[9];
    inv[12] = -a[4] * a[9] * a[14] + a[4] * a[10] * a[13] + a[8] * a[5] * a[14]
        - a[8] * a[6] * a[13]
        - a[12] * a[5] * a[10]
        + a[12] * a[6] * a[9];
    inv[1] = -a[1] * a[10] * a[15] + a[1] * a[11] * a[14] + a[9] * a[2] * a[15]
        - a[9] * a[3] * a[14]
        - a[13] * a[2] * a[11]
        + a[13] * a[3] * a[10];
    inv[5] = a[0] * a[10] * a[15] - a[0] * a[11] * a[14] - a[8] * a[2] * a[15]
        + a[8] * a[3] * a[14]
        + a[12] * a[2] * a[11]
        - a[12] * a[3] * a[10];
    inv[9] = -a[0] * a[9] * a[15] + a[0] * a[11] * a[13] + a[8] * a[1] * a[15]
        - a[8] * a[3] * a[13]
        - a[12] * a[1] * a[11]
        + a[12] * a[3] * a[9];
    inv[13] = a[0] * a[9] * a[14] - a[0] * a[10] * a[13] - a[8] * a[1] * a[14]
        + a[8] * a[2] * a[13]
        + a[12] * a[1] * a[10]
        - a[12] * a[2] * a[9];
    inv[2] = a[1] * a[6] * a[15] - a[1] * a[7] * a[14] - a[5] * a[2] * a[15]
        + a[5] * a[3] * a[14]
        + a[13] * a[2] * a[7]
        - a[13] * a[3] * a[6];
    inv[6] = -a[0] * a[6] * a[15] + a[0] * a[7] * a[14] + a[4] * a[2] * a[15]
        - a[4] * a[3] * a[14]
        - a[12] * a[2] * a[7]
        + a[12] * a[3] * a[6];
    inv[10] = a[0] * a[5] * a[15] - a[0] * a[7] * a[13] - a[4] * a[1] * a[15]
        + a[4] * a[3] * a[13]
        + a[12] * a[1] * a[7]
        - a[12] * a[3] * a[5];
    inv[14] = -a[0] * a[5] * a[14] + a[0] * a[6] * a[13] + a[4] * a[1] * a[14]
        - a[4] * a[2] * a[13]
        - a[12] * a[1] * a[6]
        + a[12] * a[2] * a[5];
    inv[3] = -a[1] * a[6] * a[11] + a[1] * a[7] * a[10] + a[5] * a[2] * a[11]
        - a[5] * a[3] * a[10]
        - a[9] * a[2] * a[7]
        + a[9] * a[3] * a[6];
    inv[7] = a[0] * a[6] * a[11] - a[0] * a[7] * a[10] - a[4] * a[2] * a[11]
        + a[4] * a[3] * a[10]
        + a[8] * a[2] * a[7]
        - a[8] * a[3] * a[6];
    inv[11] = -a[0] * a[5] * a[11] + a[0] * a[7] * a[9] + a[4] * a[1] * a[11]
        - a[4] * a[3] * a[9]
        - a[8] * a[1] * a[7]
        + a[8] * a[3] * a[5];
    inv[15] = a[0] * a[5] * a[10] - a[0] * a[6] * a[9] - a[4] * a[1] * a[10]
        + a[4] * a[2] * a[9]
        + a[8] * a[1] * a[6]
        - a[8] * a[2] * a[5];
    let det = a[0] * inv[0] + a[1] * inv[4] + a[2] * inv[8] + a[3] * inv[12];
    if det.abs() < 1e-30 || !det.is_finite() {
        return None;
    }
    Some(std::array::from_fn(|r| {
        std::array::from_fn(|c| (inv[r * 4 + c] / det) as f32)
    }))
}

/// `"x,y"` as two multipliers: unset or malformed is `[1, 1]`.
pub fn pair(value: Option<&str>) -> Vec2 {
    let Some(value) = value else {
        return [1.0, 1.0];
    };
    let mut parts = value.split(',').map(|p| p.trim().parse::<f32>());
    match (parts.next(), parts.next(), parts.next()) {
        (Some(Ok(x)), Some(Ok(y)), None) if x.is_finite() && y.is_finite() => [x, y],
        _ => [1.0, 1.0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DLSS's optimal render sizes for a 2560x1440 output, as the 310 SDK
    /// reports them (ultra quality has none).
    fn optimal_1440p(mode: u32) -> Option<[u32; 2]> {
        match mode {
            DLSS_DLAA => Some([2560, 1440]),
            DLSS_MAX_QUALITY => Some([1706, 960]),
            DLSS_BALANCED => Some([1484, 835]),
            DLSS_MAX_PERFORMANCE => Some([1280, 720]),
            DLSS_ULTRA_PERFORMANCE => Some([853, 480]),
            _ => None,
        }
    }

    #[test]
    fn mode_names_and_ratios_round_trip() {
        for mode in [
            Mode::Dlaa,
            Mode::Quality,
            Mode::Balanced,
            Mode::Performance,
            Mode::UltraPerformance,
        ] {
            assert_eq!(Mode::from_name(mode.name()), Some(mode));
        }
        assert_eq!(Mode::from_name("native"), Some(Mode::Dlaa));
        assert_eq!(
            Mode::from_name("ultra performance"),
            Some(Mode::UltraPerformance)
        );
        assert_eq!(Mode::from_name("insane"), None);
        assert_eq!(Mode::Quality.scale(), 2.0 / 3.0);
        assert_eq!(Mode::Quality.render_size([1920, 1080]), [1280, 720]);
        assert_eq!(
            Mode::UltraPerformance.render_size([3840, 2160]),
            [1280, 720]
        );
    }

    #[test]
    fn dlaa_falls_back_where_its_scene_does_not_fit() {
        assert_eq!(Mode::Dlaa.for_scene(false), Mode::Quality);
        assert_eq!(Mode::Dlaa.for_scene(true), Mode::Dlaa);
        assert_eq!(Mode::Balanced.for_scene(false), Mode::Balanced);
        assert_eq!(Mode::Dlaa.on_console(true), Mode::Quality);
        assert_eq!(Mode::Dlaa.on_console(false), Mode::Dlaa);
    }

    #[test]
    fn of_size_accepts_a_pixel_of_slop_and_rejects_the_rest() {
        assert_eq!(
            Mode::of_size([1280, 720], [1920, 1080]),
            Some(Mode::Quality)
        );
        assert_eq!(
            Mode::of_size([1281, 721], [1920, 1080]),
            Some(Mode::Quality)
        );
        assert_eq!(Mode::of_size([1000, 700], [1920, 1080]), None);
        // Ambiguous sizes resolve to the largest render size listed first.
        assert_eq!(Mode::of_size([1920, 1080], [1920, 1080]), Some(Mode::Dlaa));
    }

    #[test]
    fn picks_the_smallest_optimal_scene_that_holds_the_render() {
        assert_eq!(
            pick_mode([1280, 720], [2560, 1440], optimal_1440p),
            Some(DLSS_MAX_PERFORMANCE)
        );
        assert_eq!(
            pick_mode([1706, 960], [2560, 1440], optimal_1440p),
            Some(DLSS_MAX_QUALITY)
        );
        assert_eq!(
            pick_mode([640, 360], [2560, 1440], optimal_1440p),
            Some(DLSS_ULTRA_PERFORMANCE)
        );
        assert_eq!(pick_mode([0, 720], [2560, 1440], optimal_1440p), None);
        assert_eq!(pick_mode([3000, 720], [2560, 1440], optimal_1440p), None);
        assert_eq!(pick_mode([1920, 1080], [2560, 1440], |_| None), None);
    }

    #[test]
    fn a_driver_override_is_recognised_by_one_size_for_all() {
        assert_eq!(
            one_size_for_all(&[(1, Some([640, 360])), (2, Some([640, 360]))]),
            Some([640, 360])
        );
        assert_eq!(
            one_size_for_all(&[(1, Some([640, 360])), (2, Some([853, 480]))]),
            None
        );
        assert_eq!(one_size_for_all(&[(1, Some([640, 360])), (2, None)]), None);
        assert_eq!(one_size_for_all(&[(1, Some([640, 360]))]), None);
    }

    #[test]
    fn presets_resolve_per_mode() {
        assert_eq!(preset("auto"), Some(AUTO));
        assert_eq!(preset(""), Some(0));
        assert_eq!(preset("m"), Some(13));
        assert_eq!(preset("z"), None);
        assert_eq!(resolve(6, DLSS_MAX_PERFORMANCE), 6);
        assert_eq!(resolve(AUTO, DLSS_MAX_PERFORMANCE), 13);
        assert_eq!(resolve(AUTO, DLSS_ULTRA_PERFORMANCE), 12);
        assert_eq!(resolve(AUTO, DLSS_DLAA), 11);
        assert_eq!(preset_name(13), "m");
        assert_eq!(sl_mode_name(DLSS_DLAA), "DLAA");
    }

    #[test]
    fn ffx_states_map_or_fall_back() {
        assert_eq!(input_state(0x8), 0x80);
        assert_eq!(input_state(0x10), 0xc0, "a copy source cannot be sampled");
        assert_eq!(
            input_state(0x40),
            0xc0,
            "generic read is not a texture state"
        );
        assert_eq!(output_state(0x2), 0x8);
        assert_eq!(output_state(0x100), 0x8);
        assert_eq!(host_state(0x40), None);
    }

    #[test]
    fn the_title_planes_are_put_in_order() {
        let camera = Camera {
            jitter: [0.0, 0.0],
            motion_scale: [1.0, 1.0],
            render: [1280, 720],
            output: [1920, 1080],
            near: 10000.0,
            far: 0.15,
            fov_y: 1.0,
            reset: false,
            flags: FFX_DEPTH_INVERTED,
        };
        let ordered = camera.planes_in_order();
        assert_eq!((ordered.near, ordered.far), (0.15, 10000.0));
        assert!(camera.depth_inverted());
        assert_eq!(camera.motion_size(), [1280, 720]);
        let display = Camera {
            flags: FFX_DISPLAY_RESOLUTION_MOTION_VECTORS,
            ..camera
        };
        assert_eq!(display.motion_size(), [1920, 1080]);
        assert!((camera.aspect() - 1280.0 / 720.0).abs() < 1e-6);
    }

    #[test]
    fn projection_round_trips_through_its_inverse() {
        let p = projection(0.1, 1000.0, 1.2, 16.0 / 9.0, false);
        let inv = invert(&p).unwrap();
        let mut product = [[0f32; 4]; 4];
        for (r, row) in product.iter_mut().enumerate() {
            for (c, cell) in row.iter_mut().enumerate() {
                *cell = (0..4).map(|k| p[r][k] * inv[k][c]).sum();
            }
        }
        for (r, row) in product.iter().enumerate() {
            for (c, &value) in row.iter().enumerate() {
                let expected = if r == c { 1.0 } else { 0.0 };
                assert!((value - expected).abs() < 1e-4, "{r},{c}: {value}");
            }
        }
        assert_eq!(projection(0.0, 1.0, 1.0, 1.0, false), IDENTITY);
        assert_eq!(
            projection(1.0, 1.0, 4.0, 1.0, false),
            IDENTITY,
            "a 4 rad fov is degenerate"
        );
        assert_eq!(invert(&[[0.0; 4]; 4]), None);
    }

    #[test]
    fn multipliers_parse_or_default() {
        assert_eq!(pair(Some("1, -1")), [1.0, -1.0]);
        assert_eq!(pair(Some("1")), [1.0, 1.0]);
        assert_eq!(pair(Some("1,2,3")), [1.0, 1.0]);
        assert_eq!(pair(Some("a,b")), [1.0, 1.0]);
        assert_eq!(pair(None), [1.0, 1.0]);
    }
}
