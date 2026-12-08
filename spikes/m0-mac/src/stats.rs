//! Frame-time statistics, same method as `evj_engine::stats::FrameStats` (sliding window,
//! nearest-rank percentile, "dropped" = interval longer than 1.5 refresh periods).
use std::collections::VecDeque;

/// Frames kept for the rolling numbers (10 s at 60 Hz) — as in EVJ.
pub const WINDOW: usize = 600;

#[derive(Default, Clone)]
pub struct FrameStats {
    recent: VecDeque<f64>,
    pub dropped: u64,
    pub total: u64,
}

impl FrameStats {
    pub fn record(&mut self, dt_ms: f64, refresh_ms: f64) {
        if self.recent.len() == WINDOW {
            self.recent.pop_front();
        }
        self.recent.push_back(dt_ms);
        self.total += 1;
        if dt_ms > refresh_ms * 1.5 {
            self.dropped += 1;
        }
    }

    /// Copied from `evj_engine::stats::FrameStats::recent_percentile`.
    pub fn percentile(&self, p: f64) -> f64 {
        if self.recent.is_empty() {
            return 0.0;
        }
        let mut v: Vec<f64> = self.recent.iter().copied().collect();
        v.sort_by(f64::total_cmp);
        v[(((p / 100.0) * (v.len() - 1) as f64).round() as usize).min(v.len() - 1)]
    }

    pub fn fps(&self) -> f64 {
        let sum: f64 = self.recent.iter().sum();
        if sum <= 0.0 { 0.0 } else { 1000.0 * self.recent.len() as f64 / sum }
    }

    pub fn mean(&self) -> f64 {
        if self.recent.is_empty() { 0.0 } else { self.recent.iter().sum::<f64>() / self.recent.len() as f64 }
    }

    pub fn reset(&mut self) {
        *self = FrameStats::default();
    }
}

/// Running mean of a per-frame cost (ms), reset with the frame stats after warm-up.
#[derive(Default, Clone, Copy)]
pub struct Mean {
    sum: f64,
    n: u64,
}

impl Mean {
    pub fn add(&mut self, ms: f64) {
        self.sum += ms;
        self.n += 1;
    }
    pub fn get(&self) -> f64 {
        if self.n == 0 { 0.0 } else { self.sum / self.n as f64 }
    }
    pub fn count(&self) -> u64 {
        self.n
    }
}

/// The numbers shown in the control window and written by `bench`.
#[derive(Default, Clone, Debug)]
pub struct Stats {
    pub fps: f64,
    pub p99_ms: f64,
    pub dropped: u64,
    pub upload_ms: f64,
    pub gpu_ms: Option<f64>,
    pub ui_ms: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p99_of_known_samples() {
        let mut s = FrameStats::default();
        for _ in 0..98 {
            s.record(10.0, 16.67);
        }
        s.record(30.0, 16.67);
        s.record(30.0, 16.67);
        // EVJ's nearest-rank method: index round(0.99 × 99) = 98 → the first 30 ms sample.
        assert_eq!(s.percentile(99.0), 30.0);
        assert_eq!(s.percentile(50.0), 10.0);
        // One slow frame in 100 is below EVJ's p99 (index 98 of 0..=99) but is the p100.
        let mut one = FrameStats::default();
        for _ in 0..99 {
            one.record(10.0, 16.67);
        }
        one.record(30.0, 16.67);
        assert_eq!(one.percentile(99.0), 10.0);
        assert_eq!(one.percentile(100.0), 30.0);
    }

    #[test]
    fn dropped_counts_late_frames() {
        let mut s = FrameStats::default();
        s.record(16.6, 16.67);
        s.record(25.0, 16.67); // exactly 1.5 periods: still on time
        s.record(25.1, 16.67); // later than 1.5 periods: dropped
        s.record(33.4, 16.67);
        assert_eq!((s.dropped, s.total), (2, 4));
        assert!((s.fps() - 4000.0 / (16.6 + 25.0 + 25.1 + 33.4)).abs() < 1e-9);
    }

    #[test]
    fn window_is_bounded() {
        let mut s = FrameStats::default();
        for _ in 0..WINDOW * 2 {
            s.record(50.0, 16.67);
        }
        for _ in 0..WINDOW {
            s.record(10.0, 16.67);
        }
        assert_eq!(s.percentile(100.0), 10.0);
        assert_eq!(s.total, (WINDOW * 3) as u64);
    }

    #[test]
    fn mean_of_costs() {
        let mut m = Mean::default();
        assert_eq!(m.get(), 0.0);
        m.add(1.0);
        m.add(3.0);
        assert_eq!((m.get(), m.count()), (2.0, 2));
    }
}
