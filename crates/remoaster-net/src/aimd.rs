use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct AimdController {
    min_kbps: u32,
    max_kbps: u32,
    current_kbps: u32,
    baseline_rtt_ms: Option<f32>,
    last_decrease: Option<Instant>,
    last_increase: Option<Instant>,
}

impl AimdController {
    pub fn new(min_kbps: u32, max_kbps: u32, initial_kbps: u32) -> Self {
        let clamped = initial_kbps.clamp(min_kbps, max_kbps);
        Self {
            min_kbps,
            max_kbps,
            current_kbps: clamped,
            baseline_rtt_ms: None,
            last_decrease: None,
            last_increase: None,
        }
    }

    pub fn current_kbps(&self) -> u32 {
        self.current_kbps
    }

    pub fn set_max_kbps(&mut self, max_kbps: u32) {
        self.max_kbps = max_kbps.max(self.min_kbps);
        self.current_kbps = self.current_kbps.clamp(self.min_kbps, self.max_kbps);
    }

    /// Updates target bitrate using observed RTT and packet loss percentage.
    /// Returns `Some(new_kbps)` if bitrate changed.
    pub fn update(&mut self, now: Instant, rtt_ms: f32, loss_pct: f32) -> Option<u32> {
        if self.baseline_rtt_ms.is_none() {
            if rtt_ms > 0.0 {
                self.baseline_rtt_ms = Some(rtt_ms);
            }
            self.last_increase = Some(now);
            return None;
        }
        if rtt_ms > 0.0 {
            let base = self.baseline_rtt_ms.unwrap();
            let updated_base = if rtt_ms <= base {
                base * 0.85 + rtt_ms * 0.15
            } else if loss_pct < 0.5 {
                // Allow baseline RTT to gently follow legitimate cross-province route changes
                base * 0.992 + rtt_ms * 0.008
            } else {
                base
            };
            self.baseline_rtt_ms = Some(updated_base);
        }

        let rtt_inflated = self
            .baseline_rtt_ms
            .is_some_and(|base| rtt_ms > (base * 1.45 + 18.0));

        if loss_pct > 2.5 || rtt_inflated {
            let can_decrease = self
                .last_decrease
                .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1));
            if can_decrease {
                let next = ((self.current_kbps as f32) * 0.85).round() as u32;
                let clamped = next.clamp(self.min_kbps, self.max_kbps);
                self.last_decrease = Some(now);
                if clamped != self.current_kbps {
                    self.current_kbps = clamped;
                    return Some(clamped);
                }
            }
            return None;
        }

        if loss_pct < 0.5 && !rtt_inflated {
            let can_increase = self
                .last_increase
                .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(2))
                && self
                    .last_decrease
                    .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(3));
            if can_increase && self.current_kbps < self.max_kbps {
                let next = (self.current_kbps + 250).min(self.max_kbps);
                self.last_increase = Some(now);
                if next != self.current_kbps {
                    self.current_kbps = next;
                    return Some(next);
                }
            }
        }

        None
    }
}
