use remoaster_input::{KeyboardGamepadMap, VigemDriverStatus};
use remoaster_media::EncoderInfo;
use remoaster_net::AnnotatedLocalAddr;
use remoaster_proto::{
    AudioMuteReason, CandidateAddr, NatType, NetPathKind, SeatId,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("network error: {0}")]
    Net(#[from] remoaster_net::NetError),
    #[error("media error: {0}")]
    Media(#[from] remoaster_media::MediaError),
    #[error("input error: {0}")]
    Input(#[from] remoaster_input::InputError),
    #[error("protocol error: {0}")]
    Proto(#[from] remoaster_proto::ProtoError),
    #[error("session state error: {0}")]
    InvalidState(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QualityPreset {
    P720Fps30,
    P720Fps60,
    P720Fps120,
    P1080Fps60,
}

impl QualityPreset {
    pub fn resolution_fps(self) -> (u32, u32, u32, u32) {
        match self {
            Self::P720Fps30 => (1280, 720, 30, 3_500),
            Self::P720Fps60 => (1280, 720, 60, 6_000),
            Self::P720Fps120 => (1280, 720, 120, 10_000),
            Self::P1080Fps60 => (1920, 1080, 60, 12_000),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum CaptureSourceConfig {
    Monitor { monitor_index: usize },
    Window { hwnd: isize, pid: u32 },
    HeadlessSynthetic,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum AudioSourceConfig {
    SystemLoopback,
    ProcessTree { pid: u32 },
    Disabled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostConfig {
    pub room_name: String,
    pub port: Option<u16>,
    pub pin: Option<String>,
    pub capture: CaptureSourceConfig,
    pub audio: AudioSourceConfig,
    pub quality: QualityPreset,
    pub bitrate_kbps: u32,
    pub host_occupies_p1: bool,
    pub enable_fec: bool,
    pub enable_aimd: bool,
    pub stun_servers: Vec<String>,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            room_name: "Remoaster 联机房间".into(),
            port: None,
            pin: None,
            capture: CaptureSourceConfig::Monitor { monitor_index: 0 },
            audio: AudioSourceConfig::SystemLoopback,
            quality: QualityPreset::P720Fps60,
            bitrate_kbps: 6_000,
            host_occupies_p1: true,
            enable_fec: true,
            enable_aimd: true,
            stun_servers: remoaster_net::DEFAULT_STUN_SERVERS
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeatSnapshot {
    pub seat: SeatId,
    pub occupied_by_host: bool,
    pub guest_session_id: Option<u32>,
    pub guest_nickname: Option<String>,
    pub allow_keyboard: bool,
    pub allow_mouse: bool,
    pub rtt_ms: f32,
    pub jitter_ms: f32,
    pub loss_pct: f32,
    pub path_kind: Option<NetPathKind>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostStatusSnapshot {
    pub running: bool,
    pub room_name: String,
    pub listen_v4_port: u16,
    pub listen_v6_port: Option<u16>,
    pub local_addrs: Vec<CandidateAddr>,
    pub annotated_addrs: Vec<AnnotatedLocalAddr>,
    pub requires_pin: bool,
    pub encoder: Option<EncoderInfo>,
    pub vigem: VigemDriverStatus,
    pub audio_muted: bool,
    pub audio_mute_reason: AudioMuteReason,
    pub seats: Vec<SeatSnapshot>,
    pub invite_token: Option<String>,
    pub nat_type: Option<NatType>,
    pub current_bitrate_kbps: u32,
    pub fps: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuestJoinConfig {
    pub nickname: String,
    pub pin: Option<String>,
    pub selected_xinput_index: Option<u32>,
    pub keyboard_gamepad_enabled: bool,
    pub keymap: KeyboardGamepadMap,
    pub headless: bool,
}

impl Default for GuestJoinConfig {
    fn default() -> Self {
        Self {
            nickname: "好友".into(),
            pin: None,
            selected_xinput_index: Some(0),
            keyboard_gamepad_enabled: false,
            keymap: KeyboardGamepadMap::default(),
            headless: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StunJoinPrepResult {
    pub answer_token: String,
    pub host_nat_type: NatType,
    pub guest_nat_type: NatType,
    pub both_symmetric_warning: bool,
    pub requires_pin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuestStatusSnapshot {
    pub connected: bool,
    pub room_name: String,
    pub seat: Option<SeatId>,
    pub allow_keyboard: bool,
    pub allow_mouse: bool,
    pub pointer_locked: bool,
    pub keyboard_gamepad_enabled: bool,
    pub path_kind: Option<NetPathKind>,
    pub rtt_ms: f32,
    pub jitter_ms: f32,
    pub loss_pct: f32,
    pub decode_ms: f32,
    pub fps: f32,
    pub audio_muted: bool,
    pub audio_mute_reason: AudioMuteReason,
    pub encoder_backend: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredRoomDto {
    pub addr: String,
    pub room_name: String,
    pub host_name: String,
    pub requires_pin: bool,
    pub occupied_seats: u8,
    pub max_seats: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", content = "payload")]
pub enum SessionEvent {
    HostUpdated(HostStatusSnapshot),
    GuestUpdated(GuestStatusSnapshot),
    Alert(String),
    PanicRevoked,
    Error(String),
}
