//! The area of the back buffer frame generation works on, and the letterbox
//! detection that finds it. Ported from `VIctory-NVIDIA-main`
//! `crates/victory-gpu/src/streamline/fg_rect.rs` (the part without readback).

/// Presents that must see the same bands before the rectangle follows.
pub const CONSISTENT: u32 = 8;
/// Rows of difference two detections may have and still be the same.
pub const TOLERANCE: u32 = 2;
/// Rows (of the texture's height, in percent) looked at from each edge.
pub const SCAN_PERCENT: u32 = 30;

/// Rows `top..bottom` of the display (bottom not included).
pub type Band = (u32, u32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    Px(u32),
    Percent(f32),
}

impl Edge {
    pub fn rows(self, height: u32) -> u32 {
        match self {
            Edge::Px(p) => p.min(height),
            Edge::Percent(p) => ((p / 100.0) * height as f32)
                .round()
                .clamp(0.0, height as f32) as u32,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Off,
    Manual(Edge, Edge),
    Auto,
}

/// One edge of a manual rectangle: rows or a percentage of the height.
pub fn edge(text: &str) -> Result<Edge, String> {
    let text = text.trim();
    if let Some(p) = text.strip_suffix('%') {
        let v: f32 = p
            .trim()
            .parse()
            .map_err(|_| format!("'{text}' is not a percentage"))?;
        if !(0.0..=100.0).contains(&v) {
            return Err(format!("'{text}' is outside 0..100%"));
        }
        Ok(Edge::Percent(v))
    } else {
        text.parse()
            .map(Edge::Px)
            .map_err(|_| format!("'{text}' is not a row count"))
    }
}

/// `VICTORY_FG_RECT`: empty, `0`, `off`: off; `auto`; `<top>,<bottom>`.
pub fn parse(text: &str) -> Result<Mode, String> {
    let text = text.trim();
    if text.is_empty() || text == "0" || text.eq_ignore_ascii_case("off") {
        return Ok(Mode::Off);
    }
    if text.eq_ignore_ascii_case("auto") {
        return Ok(Mode::Auto);
    }
    let (top, bottom) = text
        .split_once(',')
        .ok_or("expected auto or <top>,<bottom>")?;
    Ok(Mode::Manual(edge(top)?, edge(bottom)?))
}

/// The band of a manual rectangle on a display `height` rows high; `None`
/// (the whole back buffer) when it is empty or the whole.
pub fn manual_band(top: Edge, bottom: Edge, height: u32) -> Option<Band> {
    let (t, b) = (top.rows(height), bottom.rows(height));
    (t < b && (t, b) != (0, height)).then_some((t, b))
}

/// Rows of the run of bar rows from the first (or last) row of a texture
/// `height` rows high, looking at most `cap` rows deep. A run that reaches the
/// cap is no bar (the whole picture is that still and flat), and one row is noise.
pub fn bar_run(is_bar: impl Fn(u32) -> bool, height: u32, from_end: bool, cap: u32) -> u32 {
    let mut n = 0;
    while n < cap.min(height) && is_bar(if from_end { height - 1 - n } else { n }) {
        n += 1;
    }
    if n >= cap || n < 2 {
        0
    } else {
        n
    }
}

/// Rows looked at from each edge of a texture `height` rows high.
pub fn scan_cap(height: u32) -> u32 {
    (height * SCAN_PERCENT / 100).max(1)
}

/// The detected band, in display rows, from the bar rows found at each edge of
/// the depth and of the motion vectors (each as a count of its texture's rows);
/// both must hold, and rows round in, so the band never takes in a bar row.
pub fn detected(top: [(u32, u32); 2], bottom: [(u32, u32); 2], display: u32) -> Option<Band> {
    let frac = |runs: [(u32, u32); 2]| {
        runs.iter()
            .map(|&(n, h)| n as f32 / h.max(1) as f32)
            .fold(f32::MAX, f32::min)
    };
    let t = (frac(top) * display as f32).ceil() as u32;
    let b = display.saturating_sub((frac(bottom) * display as f32).ceil() as u32);
    (t < b && (t, b) != (0, display)).then_some((t, b))
}

/// Whether two detections are the same band within [`TOLERANCE`].
pub fn same(a: Option<Band>, b: Option<Band>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.0.abs_diff(b.0) <= TOLERANCE && a.1.abs_diff(b.1) <= TOLERANCE,
        _ => false,
    }
}

/// The band in use, which follows what is detected only after it has been the
/// same for [`CONSISTENT`] presents in a row.
#[derive(Default)]
pub struct Hysteresis {
    active: Option<Band>,
    candidate: Option<Band>,
    seen: u32,
}

impl Hysteresis {
    pub fn active(&self) -> Option<Band> {
        self.active
    }

    /// One present's detection (`None`: no bars at all). Returns whether the
    /// band in use changed.
    pub fn feed(&mut self, seen: Option<Band>) -> bool {
        if same(seen, self.active) {
            self.seen = 0;
            return false;
        }
        if self.seen > 0 && same(seen, self.candidate) {
            self.seen += 1;
        } else {
            self.candidate = seen;
            self.seen = 1;
        }
        if self.seen < CONSISTENT {
            return false;
        }
        self.active = seen;
        self.seen = 0;
        true
    }

    /// A camera reset puts the whole back buffer back at once.
    pub fn reset(&mut self) {
        self.active = None;
        self.candidate = None;
        self.seen = 0;
    }
}

/// The generation rectangle in pixels: the active band, or the whole buffer.
pub fn generation_rect(active: Option<Band>, height: u32, width: u32) -> [u32; 4] {
    let (top, bottom) = active.unwrap_or((0, height));
    [0, top, width, bottom]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_specs() {
        assert_eq!(parse(""), Ok(Mode::Off));
        assert_eq!(parse("off"), Ok(Mode::Off));
        assert_eq!(parse(" AUTO "), Ok(Mode::Auto));
        assert_eq!(
            parse("140,940"),
            Ok(Mode::Manual(Edge::Px(140), Edge::Px(940)))
        );
        assert_eq!(
            parse("12%, 88%"),
            Ok(Mode::Manual(Edge::Percent(12.0), Edge::Percent(88.0)))
        );
        assert!(parse("12").is_err());
        assert!(parse("a,b").is_err());
        assert!(parse("120%,5").is_err());
    }

    #[test]
    fn manual_bands_never_take_a_bar_row() {
        let p = |t, b| manual_band(Edge::Percent(t), Edge::Percent(b), 1080);
        assert_eq!(p(12.0, 88.0), Some((130, 950)));
        assert_eq!(p(0.0, 100.0), None);
        assert_eq!(p(60.0, 40.0), None);
        assert_eq!(manual_band(Edge::Px(0), Edge::Px(2000), 1080), None);
        assert_eq!(
            manual_band(Edge::Px(100), Edge::Px(2000), 1080),
            Some((100, 1080))
        );
    }

    #[test]
    fn runs_reject_flat_pictures_and_noise() {
        let rows = |n: u32, h: u32| move |y: u32| y < n || y >= h - n;
        assert_eq!(bar_run(rows(40, 540), 540, false, 162), 40);
        assert_eq!(bar_run(rows(40, 540), 540, true, 162), 40);
        assert_eq!(bar_run(rows(1, 540), 540, false, 162), 0);
        assert_eq!(bar_run(rows(0, 540), 540, false, 162), 0);
        assert_eq!(bar_run(|_| true, 540, false, 162), 0);
        assert_eq!(scan_cap(540), 162);
        assert_eq!(scan_cap(3), 1);
    }

    #[test]
    fn detected_takes_the_smaller_run_of_depth_and_motion() {
        // 40 bar rows of 540 in both textures: 40/540 of 1080 is 80 rows.
        assert_eq!(
            detected([(40, 540), (40, 540)], [(40, 540), (40, 540)], 1080),
            Some((80, 1000))
        );
        // Motion vectors only partly still: the band shrinks.
        assert_eq!(
            detected([(40, 540), (20, 540)], [(40, 540), (40, 540)], 1080),
            Some((40, 1000))
        );
        // No bars.
        assert_eq!(
            detected([(0, 540), (0, 540)], [(0, 540), (0, 540)], 1080),
            None
        );
        // The whole picture as a bar: no rectangle.
        assert_eq!(
            detected([(540, 540), (540, 540)], [(540, 540), (540, 540)], 1080),
            None
        );
    }

    #[test]
    fn the_band_follows_only_after_it_settles() {
        let mut h = Hysteresis::default();
        assert_eq!(h.active(), None);
        let band = Some((80, 1000));
        for _ in 0..CONSISTENT - 1 {
            assert!(!h.feed(band));
            assert_eq!(h.active(), None);
        }
        assert!(h.feed(band));
        assert_eq!(h.active(), band);
        // The same band again is not a change.
        assert!(!h.feed(band));
        // A one-present blip is not followed.
        assert!(!h.feed(Some((300, 700))));
        assert!(!h.feed(band));
        assert_eq!(h.active(), band);
        // Within the tolerance counts as the same band.
        assert!(!h.feed(Some((81, 1002))));
        // None after the band took hold is a change of its own.
        for _ in 0..CONSISTENT - 1 {
            assert!(!h.feed(None));
        }
        assert!(h.feed(None));
        assert_eq!(h.active(), None);
        // A reset drops everything at once.
        let mut h = Hysteresis::default();
        for _ in 0..CONSISTENT {
            h.feed(band);
        }
        h.reset();
        assert_eq!(h.active(), None);
    }

    #[test]
    fn the_rectangle_covers_the_band_or_the_whole_buffer() {
        assert_eq!(
            generation_rect(Some((80, 1000)), 1080, 1920),
            [0, 80, 1920, 1000]
        );
        assert_eq!(generation_rect(None, 1080, 1920), [0, 0, 1920, 1080]);
    }
}
