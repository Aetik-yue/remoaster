use std::collections::BTreeMap;

use crate::packet::{MAX_VIDEO_SLICE_BYTES, VideoCodec, VideoFecPacket, VideoSlicePacket};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssembledFrame {
    pub frame_id: u32,
    pub codec: VideoCodec,
    pub is_keyframe: bool,
    pub capture_ts_us: u64,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReassembleOutput {
    pub completed: Option<AssembledFrame>,
    pub dropped_incomplete: bool,
    pub dropped_slices: u32,
    pub fec_recovered_slices: u32,
}

fn is_frame_id_older_or_eq(frame_id: u32, reference: u32) -> bool {
    let diff = reference.wrapping_sub(frame_id);
    diff < (u32::MAX / 2)
}

fn is_frame_id_older(frame_id: u32, reference: u32) -> bool {
    frame_id != reference && is_frame_id_older_or_eq(frame_id, reference)
}

/// Splits an encoded video Access Unit into MTU-safe `VideoSlicePacket`s and optional
/// XOR FEC parity packets (typically enabled on IDR keyframes).
pub fn slice_video_frame(
    frame_id: u32,
    codec: VideoCodec,
    is_keyframe: bool,
    capture_ts_us: u64,
    data: &[u8],
    max_slice_bytes: usize,
    fec_group_size: usize,
) -> (Vec<VideoSlicePacket>, Vec<VideoFecPacket>) {
    let slice_cap = max_slice_bytes.clamp(64, MAX_VIDEO_SLICE_BYTES);
    if data.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let chunks: Vec<&[u8]> = data.chunks(slice_cap).collect();
    let total_slices = u16::try_from(chunks.len()).unwrap_or(u16::MAX);
    let mut slices = Vec::with_capacity(chunks.len());

    for (idx, chunk) in chunks.iter().take(total_slices as usize).enumerate() {
        slices.push(VideoSlicePacket {
            frame_id,
            codec,
            is_keyframe,
            capture_ts_us,
            slice_index: idx as u16,
            total_slices,
            payload: chunk.to_vec(),
        });
    }

    let mut fec_packets = Vec::new();
    if fec_group_size >= 2 && slices.len() >= 2 {
        let mut start = 0usize;
        while start < slices.len() {
            let end = (start + fec_group_size).min(slices.len());
            let group = &slices[start..end];
            if group.len() >= 2 {
                let max_len = group.iter().map(|s| s.payload.len()).max().unwrap_or(0);
                let mut parity = vec![0u8; max_len];
                let mut orig_lengths = Vec::with_capacity(group.len());
                for s in group {
                    orig_lengths.push(s.payload.len() as u16);
                    for (dst, src) in parity.iter_mut().zip(s.payload.iter()) {
                        *dst ^= *src;
                    }
                }
                fec_packets.push(VideoFecPacket {
                    frame_id,
                    codec,
                    is_keyframe,
                    capture_ts_us,
                    total_slices,
                    group_start: start as u16,
                    group_len: group.len() as u16,
                    orig_lengths,
                    parity_payload: parity,
                });
            }
            start = end;
        }
    }

    (slices, fec_packets)
}

#[derive(Debug)]
struct PartialFrame {
    codec: VideoCodec,
    is_keyframe: bool,
    capture_ts_us: u64,
    total_slices: u16,
    slices: Vec<Option<Vec<u8>>>,
    received_count: u16,
    fec_groups: Vec<VideoFecPacket>,
}

impl PartialFrame {
    fn new(
        codec: VideoCodec,
        is_keyframe: bool,
        capture_ts_us: u64,
        total_slices: u16,
    ) -> Self {
        Self {
            codec,
            is_keyframe,
            capture_ts_us,
            total_slices,
            slices: vec![None; total_slices as usize],
            received_count: 0,
            fec_groups: Vec::new(),
        }
    }

    fn insert_slice(&mut self, index: u16, payload: Vec<u8>) {
        if index >= self.total_slices {
            return;
        }
        let slot = &mut self.slices[index as usize];
        if slot.is_none() {
            *slot = Some(payload);
            self.received_count += 1;
        }
    }

    fn insert_fec(&mut self, fec: VideoFecPacket) {
        if fec.group_len < 2
            || fec.group_start.saturating_add(fec.group_len) > self.total_slices
            || fec.orig_lengths.len() != fec.group_len as usize
        {
            return;
        }
        if !self
            .fec_groups
            .iter()
            .any(|g| g.group_start == fec.group_start && g.group_len == fec.group_len)
        {
            self.fec_groups.push(fec);
        }
    }

    fn try_recover_fec(&mut self) -> u32 {
        let mut recovered_count = 0u32;
        for fec in &self.fec_groups {
            let start = fec.group_start as usize;
            let len = fec.group_len as usize;
            let mut missing_offset = None;
            let mut missing_count = 0usize;
            for offset in 0..len {
                if self.slices[start + offset].is_none() {
                    missing_offset = Some(offset);
                    missing_count += 1;
                }
            }
            if missing_count == 1
                && let Some(miss_off) = missing_offset {
                    let target_len = fec.orig_lengths[miss_off] as usize;
                    if target_len > fec.parity_payload.len() {
                        continue;
                    }
                    let mut recovered = fec.parity_payload.clone();
                    for offset in 0..len {
                        if offset == miss_off {
                            continue;
                        }
                        if let Some(existing) = &self.slices[start + offset] {
                            for (dst, src) in recovered.iter_mut().zip(existing.iter()) {
                                *dst ^= *src;
                            }
                        }
                    }
                    recovered.truncate(target_len);
                    self.slices[start + miss_off] = Some(recovered);
                    self.received_count += 1;
                    recovered_count += 1;
                }
        }
        recovered_count
    }

    fn missing_slice_count(&self) -> u32 {
        self.total_slices.saturating_sub(self.received_count) as u32
    }

    fn is_complete(&self) -> bool {
        self.total_slices > 0 && self.received_count == self.total_slices
    }

    fn assemble(self, frame_id: u32) -> AssembledFrame {
        let total_bytes: usize = self
            .slices
            .iter()
            .filter_map(|s| s.as_ref().map(Vec::len))
            .sum();
        let mut data = Vec::with_capacity(total_bytes);
        for slice in self.slices.into_iter().flatten() {
            data.extend_from_slice(&slice);
        }
        AssembledFrame {
            frame_id,
            codec: self.codec,
            is_keyframe: self.is_keyframe,
            capture_ts_us: self.capture_ts_us,
            data,
        }
    }
}

/// Bounded, zero-bloat reassembler that immediately emits complete frames
/// and discards stale incomplete frames rather than introducing jitter-buffer delay.
#[derive(Debug)]
pub struct FrameReassembler {
    max_in_flight: usize,
    last_completed_frame: Option<u32>,
    partials: BTreeMap<u32, PartialFrame>,
}

impl Default for FrameReassembler {
    fn default() -> Self {
        Self::new(4)
    }
}

impl FrameReassembler {
    pub fn new(max_in_flight: usize) -> Self {
        Self {
            max_in_flight: max_in_flight.max(2),
            last_completed_frame: None,
            partials: BTreeMap::new(),
        }
    }

    pub fn push_slice(&mut self, slice: VideoSlicePacket) -> ReassembleOutput {
        if slice.total_slices == 0 || slice.slice_index >= slice.total_slices {
            return ReassembleOutput {
                completed: None,
                dropped_incomplete: false,
                dropped_slices: 0,
                fec_recovered_slices: 0,
            };
        }
        if let Some(last) = self.last_completed_frame
            && is_frame_id_older_or_eq(slice.frame_id, last) {
                return ReassembleOutput {
                    completed: None,
                    dropped_incomplete: false,
                    dropped_slices: 0,
                    fec_recovered_slices: 0,
                };
            }

        let frame_id = slice.frame_id;
        let partial = self.partials.entry(frame_id).or_insert_with(|| {
            PartialFrame::new(
                slice.codec,
                slice.is_keyframe,
                slice.capture_ts_us,
                slice.total_slices,
            )
        });
        if partial.total_slices != slice.total_slices {
            return ReassembleOutput {
                completed: None,
                dropped_incomplete: false,
                dropped_slices: 0,
                fec_recovered_slices: 0,
            };
        }

        partial.insert_slice(slice.slice_index, slice.payload);
        let recovered = partial.try_recover_fec();
        self.finalize_or_evict(frame_id, recovered)
    }

    pub fn push_fec(&mut self, fec: VideoFecPacket) -> ReassembleOutput {
        if fec.total_slices == 0 {
            return ReassembleOutput {
                completed: None,
                dropped_incomplete: false,
                dropped_slices: 0,
                fec_recovered_slices: 0,
            };
        }
        if let Some(last) = self.last_completed_frame
            && is_frame_id_older_or_eq(fec.frame_id, last) {
                return ReassembleOutput {
                    completed: None,
                    dropped_incomplete: false,
                    dropped_slices: 0,
                    fec_recovered_slices: 0,
                };
            }

        let frame_id = fec.frame_id;
        let partial = self.partials.entry(frame_id).or_insert_with(|| {
            PartialFrame::new(
                fec.codec,
                fec.is_keyframe,
                fec.capture_ts_us,
                fec.total_slices,
            )
        });
        if partial.total_slices != fec.total_slices {
            return ReassembleOutput {
                completed: None,
                dropped_incomplete: false,
                dropped_slices: 0,
                fec_recovered_slices: 0,
            };
        }

        partial.insert_fec(fec);
        let recovered = partial.try_recover_fec();
        self.finalize_or_evict(frame_id, recovered)
    }

    fn finalize_or_evict(&mut self, frame_id: u32, fec_recovered_slices: u32) -> ReassembleOutput {
        let mut dropped_incomplete = false;
        let mut dropped_slices = 0u32;
        let is_complete = self
            .partials
            .get(&frame_id)
            .is_some_and(PartialFrame::is_complete);

        if is_complete {
            let partial = self.partials.remove(&frame_id).unwrap();
            let older_keys: Vec<u32> = self
                .partials
                .keys()
                .copied()
                .filter(|&k| is_frame_id_older(k, frame_id))
                .collect();
            for k in older_keys {
                if let Some(stale) = self.partials.remove(&k) {
                    dropped_incomplete = true;
                    dropped_slices = dropped_slices.saturating_add(stale.missing_slice_count());
                }
            }
            self.last_completed_frame = Some(frame_id);
            return ReassembleOutput {
                completed: Some(partial.assemble(frame_id)),
                dropped_incomplete,
                dropped_slices,
                fec_recovered_slices,
            };
        }

        while self.partials.len() > self.max_in_flight {
            let oldest_opt = self
                .partials
                .keys()
                .copied()
                .min_by(|&a, &b| {
                    if a == b {
                        std::cmp::Ordering::Equal
                    } else if is_frame_id_older(a, b) {
                        std::cmp::Ordering::Less
                    } else {
                        std::cmp::Ordering::Greater
                    }
                });
            if let Some(oldest_key) = oldest_opt
                && let Some(stale) = self.partials.remove(&oldest_key)
            {
                dropped_incomplete = true;
                dropped_slices = dropped_slices.saturating_add(stale.missing_slice_count());
            }
        }

        ReassembleOutput {
            completed: None,
            dropped_incomplete,
            dropped_slices,
            fec_recovered_slices,
        }
    }

    pub fn reset(&mut self) {
        self.last_completed_frame = None;
        self.partials.clear();
    }
}
