use std::collections::VecDeque;
use std::time::{Duration, Instant};

use remoaster_proto::AppMessage;

const MAX_LANE1_INPUT_QUEUE: usize = 64;
const MAX_LANE2_AUDIO_QUEUE: usize = 6;
const MAX_LANE3_VIDEO_QUEUE: usize = 512;
const VIDEO_BURST_BEFORE_PACE: usize = 5;
const VIDEO_MAX_BURST_CREDIT: usize = 32;
const VIDEO_PACE_STEP: Duration = Duration::from_micros(300);

fn video_frame_id(msg: &AppMessage) -> Option<u32> {
    match msg {
        AppMessage::VideoSlice(s) => Some(s.frame_id),
        AppMessage::VideoFec(f) => Some(f.frame_id),
        _ => None,
    }
}

#[derive(Debug)]
pub struct PriorityScheduler {
    lanes: [VecDeque<AppMessage>; 4],
    video_burst_sent: usize,
    video_burst_budget: usize,
    next_video_allowed_at: Option<Instant>,
}

#[derive(Debug)]
pub enum PopDecision {
    Ready(AppMessage),
    WaitUntil(Instant),
    Empty,
}

impl Default for PriorityScheduler {
    fn default() -> Self {
        Self {
            lanes: [
                VecDeque::with_capacity(32),
                VecDeque::with_capacity(32),
                VecDeque::with_capacity(8),
                VecDeque::with_capacity(256),
            ],
            video_burst_sent: 0,
            video_burst_budget: VIDEO_BURST_BEFORE_PACE,
            next_video_allowed_at: None,
        }
    }
}

impl PriorityScheduler {
    pub fn enqueue(&mut self, msg: AppMessage) {
        let lane = msg.lane() as usize;
        match lane {
            0 => {
                self.lanes[0].push_back(msg);
            }
            1 => {
                if self.lanes[1].len() >= MAX_LANE1_INPUT_QUEUE {
                    self.lanes[1].pop_front();
                }
                self.lanes[1].push_back(msg);
            }
            2 => {
                if self.lanes[2].len() >= MAX_LANE2_AUDIO_QUEUE {
                    self.lanes[2].pop_front();
                }
                self.lanes[2].push_back(msg);
            }
            _ => {
                if let AppMessage::VideoSlice(ref slice) = msg
                    && slice.is_keyframe && slice.slice_index == 0 {
                        // Drop queued stale frames when a fresh IDR starts
                        self.lanes[3].retain(|m| match m {
                            AppMessage::VideoSlice(s) => s.frame_id == slice.frame_id,
                            AppMessage::VideoFec(f) => f.frame_id == slice.frame_id,
                            _ => true,
                        });
                    }
                if self.lanes[3].len() >= MAX_LANE3_VIDEO_QUEUE {
                    let incoming_fid = video_frame_id(&msg);
                    // Evict an entire oldest frame rather than chopping individual slices
                    // from a frame in flight (which causes broken reassembly + PLI loops).
                    while self.lanes[3].len() >= MAX_LANE3_VIDEO_QUEUE {
                        let oldest_fid = self.lanes[3].front().and_then(video_frame_id);
                        if oldest_fid.is_some() && oldest_fid != incoming_fid {
                            self.lanes[3].retain(|m| video_frame_id(m) != oldest_fid);
                        } else {
                            self.lanes[3].pop_front();
                        }
                    }
                }
                self.lanes[3].push_back(msg);
            }
        }
    }

    /// Strict priority pop: Control(0) -> Input(1) -> Audio(2) ALWAYS preempt Video(3).
    /// Video slices send in smooth paced bursts with oversleep credit so coarse OS timers
    /// never throttle throughput down to single-digit FPS.
    pub fn pop_next(&mut self, now: Instant) -> PopDecision {
        for lane in 0..=2 {
            if let Some(msg) = self.lanes[lane].pop_front() {
                return PopDecision::Ready(msg);
            }
        }

        if self.lanes[3].is_empty() {
            self.video_burst_sent = 0;
            self.video_burst_budget = VIDEO_BURST_BEFORE_PACE;
            self.next_video_allowed_at = None;
            return PopDecision::Empty;
        }

        if let Some(deadline) = self.next_video_allowed_at {
            if now < deadline {
                return PopDecision::WaitUntil(deadline);
            }
            // Credit oversleep time (e.g., if an OS sleep took 1–2ms instead of 300us)
            // so sustained send rate stays high without multi-millisecond stalls per slice.
            let oversleep = now.saturating_duration_since(deadline);
            let extra_bursts = (oversleep.as_micros() / VIDEO_PACE_STEP.as_micros().max(1)) as usize;
            self.video_burst_sent = 0;
            self.video_burst_budget = VIDEO_BURST_BEFORE_PACE
                .saturating_mul(1 + extra_bursts)
                .clamp(VIDEO_BURST_BEFORE_PACE, VIDEO_MAX_BURST_CREDIT);
            self.next_video_allowed_at = None;
        }

        let msg = self.lanes[3].pop_front().unwrap();
        self.video_burst_sent += 1;
        if self.video_burst_sent >= self.video_burst_budget && !self.lanes[3].is_empty() {
            self.next_video_allowed_at = Some(now + VIDEO_PACE_STEP);
            self.video_burst_sent = 0;
        }
        PopDecision::Ready(msg)
    }

    pub fn pending_counts(&self) -> [usize; 4] {
        [
            self.lanes[0].len(),
            self.lanes[1].len(),
            self.lanes[2].len(),
            self.lanes[3].len(),
        ]
    }
}
