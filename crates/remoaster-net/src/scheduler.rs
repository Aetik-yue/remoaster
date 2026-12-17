use std::collections::VecDeque;
use std::time::{Duration, Instant};

use remoaster_proto::AppMessage;

const MAX_LANE1_INPUT_QUEUE: usize = 64;
const MAX_LANE2_AUDIO_QUEUE: usize = 6;
const MAX_LANE3_VIDEO_QUEUE: usize = 160;
const VIDEO_BURST_BEFORE_PACE: usize = 5;
const VIDEO_PACE_STEP: Duration = Duration::from_micros(450);

#[derive(Debug)]
pub struct PriorityScheduler {
    lanes: [VecDeque<AppMessage>; 4],
    video_burst_sent: usize,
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
                VecDeque::with_capacity(128),
            ],
            video_burst_sent: 0,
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
                        // Drop queued stale non-keyframe slices when a fresh IDR starts
                        self.lanes[3].retain(|m| match m {
                            AppMessage::VideoSlice(s) => s.frame_id == slice.frame_id,
                            AppMessage::VideoFec(f) => f.frame_id == slice.frame_id,
                            _ => true,
                        });
                    }
                while self.lanes[3].len() >= MAX_LANE3_VIDEO_QUEUE {
                    self.lanes[3].pop_front();
                }
                self.lanes[3].push_back(msg);
            }
        }
    }

    /// Strict priority pop: Control(0) -> Input(1) -> Audio(2) ALWAYS preempt Video(3).
    /// Video slices micro-pace after initial burst to prevent router bufferbloat.
    pub fn pop_next(&mut self, now: Instant) -> PopDecision {
        for lane in 0..=2 {
            if let Some(msg) = self.lanes[lane].pop_front() {
                return PopDecision::Ready(msg);
            }
        }

        if self.lanes[3].is_empty() {
            self.video_burst_sent = 0;
            self.next_video_allowed_at = None;
            return PopDecision::Empty;
        }

        if let Some(deadline) = self.next_video_allowed_at
            && now < deadline {
                return PopDecision::WaitUntil(deadline);
            }

        let msg = self.lanes[3].pop_front().unwrap();
        self.video_burst_sent += 1;
        if self.video_burst_sent >= VIDEO_BURST_BEFORE_PACE && !self.lanes[3].is_empty() {
            self.next_video_allowed_at = Some(now + VIDEO_PACE_STEP);
        } else {
            self.next_video_allowed_at = None;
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
