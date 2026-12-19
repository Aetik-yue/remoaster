use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Highest first-byte protocol family tags (>= 0x80) so RFC 5389 STUN packets (0x00..=0x03)
/// multiplexed on the exact same UDP socket never collide.
pub const WIRE_TAG_MIN: u8 = 0x80;
pub const WIRE_TAG_HELLO: u8 = 0x80;
pub const WIRE_TAG_HELLO_ACK: u8 = 0x81;
pub const WIRE_TAG_AUTH_REJECTED: u8 = 0x82;
pub const WIRE_TAG_NOISE_HANDSHAKE: u8 = 0x83;
pub const WIRE_TAG_ENCRYPTED_FRAME: u8 = 0x84;
pub const WIRE_TAG_PUNCH_PROBE: u8 = 0x85;
pub const WIRE_TAG_PUNCH_ACK: u8 = 0x86;

pub const PROTOCOL_VERSION: u16 = 1;
pub const MAX_WIRE_PACKET_BYTES: usize = 1400;
pub const MAX_VIDEO_SLICE_BYTES: usize = 1120;

#[derive(Debug, Error)]
pub enum ProtoError {
    #[error("packet is empty")]
    EmptyPacket,
    #[error("non-remoaster packet tag 0x{0:02x}")]
    NonRemoasterTag(u8),
    #[error("unknown wire packet tag 0x{0:02x}")]
    UnknownTag(u8),
    #[error("packet exceeds maximum allowed size ({0} bytes)")]
    OversizedPacket(usize),
    #[error("serialization failed: {0}")]
    Codec(#[from] bincode::Error),
    #[error("invalid token: {0}")]
    InvalidToken(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum SeatId {
    Seat1 = 0,
    Seat2 = 1,
    Seat3 = 2,
    Seat4 = 3,
}

impl SeatId {
    pub const ALL: [SeatId; 4] = [SeatId::Seat1, SeatId::Seat2, SeatId::Seat3, SeatId::Seat4];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn player_number(self) -> u8 {
        (self as u8) + 1
    }

    pub fn from_index(idx: u8) -> Option<Self> {
        match idx {
            0 => Some(Self::Seat1),
            1 => Some(Self::Seat2),
            2 => Some(Self::Seat3),
            3 => Some(Self::Seat4),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthMode {
    None = 0,
    PinPsk = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RejectReason {
    InvalidPin,
    PinRequired,
    RoomFull,
    BadPubkey,
    VersionMismatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodec {
    H264 = 0,
    Hevc = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NetPathKind {
    Lan,
    VirtualLan,
    DirectIpv6,
    DirectIpv4,
    StunPunched,
    Relay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioMuteReason {
    Active,
    ProcessExited,
    ManualMute,
    UnsupportedOsFallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormalizedRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Default for NormalizedRect {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        }
    }
}

/// Outer unencrypted or Noise-wrapped transport packet carried in a single UDP datagram.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WirePacket {
    Hello {
        protocol_ver: u16,
        auth_mode: AuthMode,
        client_nonce: [u8; 16],
        guest_pubkey_hint: Option<[u8; 32]>,
        nickname: String,
    },
    HelloAck {
        accepted_auth: AuthMode,
        host_nonce: [u8; 16],
        room_name: String,
        assigned_session_id: u32,
    },
    AuthRejected {
        reason: RejectReason,
        detail: String,
    },
    NoiseHandshake {
        session_id: u32,
        step: u8,
        payload: Vec<u8>,
    },
    EncryptedFrame {
        session_id: u32,
        counter: u64,
        ciphertext: Vec<u8>,
    },
    PunchProbe {
        sender_pubkey: [u8; 32],
        probe_seq: u32,
        timestamp_us: u64,
        auth_mac: [u8; 16],
    },
    PunchAck {
        sender_pubkey: [u8; 32],
        echo_seq: u32,
        echo_ts_us: u64,
        auth_mac: [u8; 16],
    },
}

impl WirePacket {
    pub fn tag(&self) -> u8 {
        match self {
            Self::Hello { .. } => WIRE_TAG_HELLO,
            Self::HelloAck { .. } => WIRE_TAG_HELLO_ACK,
            Self::AuthRejected { .. } => WIRE_TAG_AUTH_REJECTED,
            Self::NoiseHandshake { .. } => WIRE_TAG_NOISE_HANDSHAKE,
            Self::EncryptedFrame { .. } => WIRE_TAG_ENCRYPTED_FRAME,
            Self::PunchProbe { .. } => WIRE_TAG_PUNCH_PROBE,
            Self::PunchAck { .. } => WIRE_TAG_PUNCH_ACK,
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
        let body = bincode::serialize(self)?;
        let mut out = Vec::with_capacity(1 + body.len());
        out.push(self.tag());
        out.extend_from_slice(&body);
        if out.len() > MAX_WIRE_PACKET_BYTES {
            return Err(ProtoError::OversizedPacket(out.len()));
        }
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtoError> {
        let Some(&tag) = bytes.first() else {
            return Err(ProtoError::EmptyPacket);
        };
        if tag < WIRE_TAG_MIN {
            return Err(ProtoError::NonRemoasterTag(tag));
        }
        if bytes.len() > MAX_WIRE_PACKET_BYTES {
            return Err(ProtoError::OversizedPacket(bytes.len()));
        }
        if !matches!(
            tag,
            WIRE_TAG_HELLO
                | WIRE_TAG_HELLO_ACK
                | WIRE_TAG_AUTH_REJECTED
                | WIRE_TAG_NOISE_HANDSHAKE
                | WIRE_TAG_ENCRYPTED_FRAME
                | WIRE_TAG_PUNCH_PROBE
                | WIRE_TAG_PUNCH_ACK
        ) {
            return Err(ProtoError::UnknownTag(tag));
        }
        let pkt: Self = bincode::deserialize(&bytes[1..])?;
        if pkt.tag() != tag {
            return Err(ProtoError::UnknownTag(tag));
        }
        Ok(pkt)
    }
}

/// Bitmask constants matching standard XInput gamepad buttons.
pub mod gamepad_bits {
    pub const DPAD_UP: u16 = 0x0001;
    pub const DPAD_DOWN: u16 = 0x0002;
    pub const DPAD_LEFT: u16 = 0x0004;
    pub const DPAD_RIGHT: u16 = 0x0008;
    pub const START: u16 = 0x0010;
    pub const BACK: u16 = 0x0020;
    pub const LEFT_THUMB: u16 = 0x0040;
    pub const RIGHT_THUMB: u16 = 0x0080;
    pub const LEFT_SHOULDER: u16 = 0x0100;
    pub const RIGHT_SHOULDER: u16 = 0x0200;
    pub const GUIDE: u16 = 0x0400;
    pub const A: u16 = 0x1000;
    pub const B: u16 = 0x2000;
    pub const X: u16 = 0x4000;
    pub const Y: u16 = 0x8000;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamepadState {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub thumb_lx: i16,
    pub thumb_ly: i16,
    pub thumb_rx: i16,
    pub thumb_ry: i16,
}

impl GamepadState {
    pub const fn zeroed() -> Self {
        Self {
            buttons: 0,
            left_trigger: 0,
            right_trigger: 0,
            thumb_lx: 0,
            thumb_ly: 0,
            thumb_rx: 0,
            thumb_ry: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyEvent {
    pub vk: u16,
    pub scan_code: u16,
    pub pressed: bool,
    pub extended: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum MouseEventKind {
    MoveAbsolute { x: f32, y: f32 },
    MoveRelative { dx: i32, dy: i32 },
    Button { button: MouseButton, pressed: bool },
    Wheel { delta_x: i16, delta_y: i16 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoSlicePacket {
    pub frame_id: u32,
    pub codec: VideoCodec,
    pub is_keyframe: bool,
    pub capture_ts_us: u64,
    pub slice_index: u16,
    pub total_slices: u16,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoFecPacket {
    pub frame_id: u32,
    pub codec: VideoCodec,
    pub is_keyframe: bool,
    pub capture_ts_us: u64,
    pub total_slices: u16,
    pub group_start: u16,
    pub group_len: u16,
    pub orig_lengths: Vec<u16>,
    pub parity_payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioFramePacket {
    pub seq: u32,
    pub timestamp_us: u64,
    pub opus_payload: Vec<u8>,
    pub prev_opus_payload: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamepadPacket {
    pub seq: u32,
    pub state: GamepadState,
    pub prev_state: Option<GamepadState>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyboardPacket {
    pub seq: u32,
    pub events: Vec<KeyEvent>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MousePacket {
    pub seq: u32,
    pub kind: MouseEventKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ControlMessage {
    AssignSeat {
        seat: Option<SeatId>,
        allow_keyboard: bool,
        allow_mouse: bool,
        encoder_backend: String,
        width: u16,
        height: u16,
        fps: u8,
        content_rect: NormalizedRect,
    },
    PermissionUpdate {
        seat: Option<SeatId>,
        allow_keyboard: bool,
        allow_mouse: bool,
    },
    RequestKeyframe,
    Rumble {
        seat: SeatId,
        large_motor: u8,
        small_motor: u8,
    },
    AudioStatus {
        muted: bool,
        reason: AudioMuteReason,
    },
    StreamFormat {
        width: u16,
        height: u16,
        fps: u8,
        content_rect: NormalizedRect,
        encoder_backend: String,
    },
    Kick {
        reason: String,
    },
    Leave,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeerTelemetry {
    pub rtt_ms: f32,
    pub jitter_ms: f32,
    pub loss_pct: f32,
    pub decode_ms: f32,
    pub encode_ms: f32,
    pub fps: f32,
    pub kbps: u32,
    pub path_kind: NetPathKind,
}

/// Application payload transported inside `WirePacket::EncryptedFrame`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AppMessage {
    Control(ControlMessage),
    Ping { seq: u32, sent_us: u64 },
    Pong { seq: u32, echo_sent_us: u64, recv_us: u64 },
    VideoSlice(VideoSlicePacket),
    VideoFec(VideoFecPacket),
    AudioFrame(AudioFramePacket),
    GamepadInput(GamepadPacket),
    KeyboardInput(KeyboardPacket),
    MouseInput(MousePacket),
    TelemetryReport(PeerTelemetry),
}

impl AppMessage {
    /// Scheduling priority lane (0 = highest, 3 = lowest).
    pub fn lane(&self) -> u8 {
        match self {
            Self::Control(_) | Self::Ping { .. } | Self::Pong { .. } | Self::TelemetryReport(_) => 0,
            Self::GamepadInput(_) | Self::KeyboardInput(_) | Self::MouseInput(_) => 1,
            Self::AudioFrame(_) => 2,
            Self::VideoSlice(_) | Self::VideoFec(_) => 3,
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
        Ok(bincode::serialize(self)?)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtoError> {
        Ok(bincode::deserialize(bytes)?)
    }
}
