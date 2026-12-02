//! Frame-time statistics with published formulas.
//!
//! avg_fps   = frames / elapsed_seconds            (elapsed includes GPU drain)
//! pXX_ms    = nearest-rank percentile of per-frame times: sorted[ceil(p/100·n) − 1]
//! low1_fps  = 1000 / mean(slowest ceil(1 % · n) frame times)

#[derive(Debug, Clone, PartialEq)]
pub struct Stats {
    pub n: usize,
    pub mean_ms: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    pub low1_fps: f64,
}

pub fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

pub fn stats(samples: &[f64]) -> Stats {
    let mut s: Vec<f64> = samples.iter().copied().filter(|v| v.is_finite()).collect();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = s.len();
    let mean = if n == 0 {
        f64::NAN
    } else {
        s.iter().sum::<f64>() / n as f64
    };
    let k = ((n as f64) * 0.01).ceil().max(1.0) as usize;
    let worst = &s[n.saturating_sub(k)..];
    let low_mean = if worst.is_empty() {
        f64::NAN
    } else {
        worst.iter().sum::<f64>() / worst.len() as f64
    };
    Stats {
        n,
        mean_ms: mean,
        p50_ms: percentile(&s, 50.0),
        p95_ms: percentile(&s, 95.0),
        p99_ms: percentile(&s, 99.0),
        max_ms: s.last().copied().unwrap_or(f64::NAN),
        low1_fps: 1000.0 / low_mean,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank() {
        let v: Vec<f64> = (1..=100).map(|x| x as f64).collect();
        assert_eq!(percentile(&v, 50.0), 50.0);
        assert_eq!(percentile(&v, 95.0), 95.0);
        assert_eq!(percentile(&v, 99.0), 99.0);
        assert_eq!(percentile(&v, 100.0), 100.0);
        assert_eq!(percentile(&[7.0], 99.0), 7.0);
    }

    #[test]
    fn one_percent_low() {
        // 99 frames of 10 ms and one of 50 ms → worst 1 % = 50 ms → 20 FPS.
        let mut v = vec![10.0; 99];
        v.push(50.0);
        let s = stats(&v);
        assert!((s.low1_fps - 20.0).abs() < 1e-9);
        assert_eq!(s.p99_ms, 10.0);
        assert_eq!(s.max_ms, 50.0);
    }
}
