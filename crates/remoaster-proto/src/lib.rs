pub mod beacon;
pub mod fragment;
pub mod packet;
pub mod token;

pub const DEFAULT_DISCOVERY_PORT: u16 = 47890;
pub const DEFAULT_STREAM_PORT: u16 = 47891;
pub const MAX_GUESTS: usize = 3;
pub const MAX_SEATS: usize = 4;

pub use beacon::LanBeacon;
pub use fragment::{AssembledFrame, FrameReassembler, ReassembleOutput, slice_video_frame};
pub use packet::{
    AppMessage, AudioFramePacket, AudioMuteReason, AuthMode, ControlMessage, GamepadPacket,
    GamepadState, KeyEvent, KeyboardPacket, MAX_VIDEO_SLICE_BYTES, MAX_WIRE_PACKET_BYTES,
    MouseButton, MouseEventKind, MousePacket, NetPathKind, NormalizedRect, PROTOCOL_VERSION,
    PeerTelemetry, ProtoError, RejectReason, SeatId, VideoCodec, VideoFecPacket, VideoSlicePacket,
    WIRE_TAG_MIN, WirePacket, gamepad_bits,
};
pub use token::{
    CandidateAddr, CandidateKind, ConnectToken, NatType, TOKEN_PREFIX_GUEST, TOKEN_PREFIX_HOST,
    TokenRole,
};
