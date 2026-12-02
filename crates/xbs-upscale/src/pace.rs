//! The frame-rate model: a rate becomes a frame time, a frame time becomes an
//! interval, and the interval becomes a wait. Ported from `VIctory-NVIDIA-main`
//! `crates/victory-loader/src/frame_rate.rs`, which documents the title's own
//! arithmetic (`frame_us = 1e6 / clamp(rate)`, the interval table at 60 and
//! 120 Hz, `min(display / rate, 4)`).
//!
//! The source project *patches* those sites in the game image. This port keeps
//! the arithmetic only: nothing here reads or writes a game file.

use std::time::Duration;

/// `VICTORY_FRAME_INTERVAL_US`'s accepted range.
pub const MIN_INTERVAL_US: u64 = 1_000;
pub const MAX_INTERVAL_US: u64 = 1_000_000;

/// `1000` → 1000; outside 1,000..=1,000,000 → `None`.
pub fn parse_interval_us(spec: &str) -> Option<u64> {
    let us = spec.trim().parse::<u64>().ok()?;
    (MIN_INTERVAL_US..=MAX_INTERVAL_US)
        .contains(&us)
        .then_some(us)
}

/// `16.667` → 16.667; 0 is allowed (no wait), more than a second is not.
pub fn parse_interval_ms(spec: &str) -> Option<f64> {
    spec.trim()
        .parse::<f64>()
        .ok()
        .filter(|ms| ms.is_finite() && (0.0..=1000.0).contains(ms))
}

/// The frame rate an interval asks for: `1000 / ms` rounded (16.667 → 60),
/// 0 for no wait, capped at 1000.
pub fn title_rate(interval_ms: f64) -> u32 {
    if interval_ms <= 0.0 {
        return 0;
    }
    ((1000.0 / interval_ms).round() as u32).clamp(1, 1000)
}

/// The frame time the title derives from a rate, in microseconds, as its code
/// computes it (single-precision division, truncated; 0 and >= 1000 are 1000).
pub fn title_frame_us(rate: u32) -> u32 {
    let clamped = if rate == 0 || rate >= 1000 {
        1000
    } else {
        rate
    };
    (1_000_000.0_f32 / clamped as f32) as u32
}

/// The interval the title then asks for (`SetFrameIntervalX`), in microseconds,
/// on a display of 60 Hz (or 120 Hz).
pub fn title_interval_us(rate: u32, display_120: bool) -> u32 {
    const TABLE: [[u32; 5]; 2] = [
        [16667, 16667, 33333, 50000, 66667],
        [8333, 8333, 16667, 25000, 33333],
    ];
    let fps = (1_000_000.0_f32 / title_frame_us(rate) as f32) as u32 & 0xffff;
    let display = if display_120 { 120 } else { 60 };
    let index = if fps <= display {
        (display / fps.max(1)).min(4)
    } else {
        1
    };
    TABLE[usize::from(display_120)][index as usize]
}

/// A frame clock: the wait one frame needs so that frames come no faster than
/// the target interval. The caller measures the frame and asks what is left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameClock {
    interval: Duration,
}

impl FrameClock {
    /// `None` for no wait at all (the title's own "no limit").
    pub fn new(interval_us: u64) -> Option<Self> {
        (interval_us > 0).then(|| Self {
            interval: Duration::from_micros(interval_us),
        })
    }

    pub fn from_ms(ms: f64) -> Option<Self> {
        if ms <= 0.0 || ms.is_nan() {
            return None;
        }
        Some(Self {
            interval: Duration::from_secs_f64(ms / 1000.0),
        })
    }

    pub fn interval(&self) -> Duration {
        self.interval
    }

    /// The frames a second this clock allows.
    pub fn rate(&self) -> u32 {
        title_rate(self.interval.as_secs_f64() * 1000.0)
    }

    /// How long to wait after a frame that took `elapsed`: nothing when the
    /// frame already overran the interval.
    pub fn wait_after(&self, elapsed: Duration) -> Duration {
        self.interval.saturating_sub(elapsed)
    }

    /// Whether a frame that took `elapsed` met the interval.
    pub fn met(&self, elapsed: Duration) -> bool {
        elapsed <= self.interval
    }
}

/// Frame generation pacing: how many generated frames a real one may be
/// followed by, and whether the conditions for one hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameGeneration {
    /// `VICTORY_FRAMEGEN`-style switch.
    pub enabled: bool,
    /// Generated frames after each real one (FidelityFX and DLSS FG take one).
    pub per_real: u32,
}

impl FrameGeneration {
    pub const fn off() -> Self {
        Self {
            enabled: false,
            per_real: 0,
        }
    }

    pub const fn with_one() -> Self {
        Self {
            enabled: true,
            per_real: 1,
        }
    }

    /// Whether a frame may be generated now. Generation cannot invent the
    /// first frame of a run or a frame after a reset, and a scene whose real
    /// frame already meets the interval gains nothing from one.
    pub fn generate_now(&self, frame: u64, reset: bool, real_met_interval: bool) -> bool {
        self.enabled && self.per_real > 0 && frame > 0 && !reset && !real_met_interval
    }

    /// The clock a generating title needs: half the interval per presented
    /// frame, so a real frame plus its generated one still land on the target.
    pub fn presenting_clock(&self, real: FrameClock) -> FrameClock {
        let divisor = u64::from(self.per_real) + 1;
        FrameClock {
            interval: real.interval / u32::try_from(divisor).unwrap_or(2),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intervals_parse_within_range() {
        assert_eq!(parse_interval_us("1000"), Some(1000));
        assert_eq!(parse_interval_us(" 16667 "), Some(16667));
        assert_eq!(parse_interval_us("999"), None);
        assert_eq!(parse_interval_us("1000001"), None);
        assert_eq!(parse_interval_us("fast"), None);
        assert_eq!(parse_interval_ms("16.667"), Some(16.667));
        assert_eq!(parse_interval_ms("0"), Some(0.0));
        assert_eq!(parse_interval_ms("-1"), None);
        assert_eq!(parse_interval_ms("nan"), None);
        assert_eq!(parse_interval_ms("1000.5"), None);
    }

    #[test]
    fn rates_and_frame_times_match_the_title() {
        assert_eq!(title_rate(16.667), 60);
        assert_eq!(title_rate(8.333), 120);
        assert_eq!(title_rate(33.333), 30);
        assert_eq!(title_rate(0.0), 0);
        assert_eq!(title_rate(0.01), 1000);
        assert_eq!(title_frame_us(60), 16666);
        assert_eq!(title_frame_us(30), 33333);
        assert_eq!(title_frame_us(0), 1000);
        assert_eq!(title_frame_us(2000), 1000);
    }

    #[test]
    fn the_interval_table_is_the_titles() {
        // 60 Hz display: 30 and 60 fps land on the flat 33,333 / 16,667 us.
        assert_eq!(title_interval_us(30, false), 33333);
        assert_eq!(title_interval_us(60, false), 16667);
        assert_eq!(
            title_interval_us(120, false),
            16667,
            "above the display: divisor 1"
        );
        // A 120 Hz display: the entry is the divisor, so 60 fps is still one
        // 16,667 us interval (two vblanks) and 120 fps is 8,333 us.
        assert_eq!(title_interval_us(120, true), 8333);
        assert_eq!(title_interval_us(60, true), 16667);
        assert_eq!(title_interval_us(30, true), 33333);
        assert_eq!(title_interval_us(0, false), 16667);
    }

    #[test]
    fn the_clock_waits_only_for_what_the_frame_left() {
        let clock = FrameClock::new(16667).unwrap();
        assert_eq!(clock.rate(), 60);
        assert_eq!(clock.interval(), Duration::from_micros(16667));
        assert!(clock.met(Duration::from_millis(12)));
        assert_eq!(
            clock.wait_after(Duration::from_millis(12)),
            Duration::from_micros(4667)
        );
        assert!(!clock.met(Duration::from_millis(20)));
        assert_eq!(clock.wait_after(Duration::from_millis(20)), Duration::ZERO);
        assert_eq!(FrameClock::new(0), None);
        assert_eq!(FrameClock::from_ms(16.667).unwrap().rate(), 60);
        assert_eq!(FrameClock::from_ms(0.0), None);
    }

    #[test]
    fn generation_is_refused_where_it_cannot_help() {
        let fg = FrameGeneration::with_one();
        assert!(!fg.generate_now(0, false, false), "the first frame is real");
        assert!(!fg.generate_now(5, true, false), "a reset frame is real");
        assert!(fg.generate_now(5, false, false));
        assert!(!fg.generate_now(5, false, true), "already at the target");
        assert!(!FrameGeneration::off().generate_now(5, false, false));

        let real = FrameClock::new(16667).unwrap();
        assert_eq!(fg.presenting_clock(real).interval(), real.interval() / 2);
        assert_eq!(fg.presenting_clock(real).rate(), 120);
    }
}
