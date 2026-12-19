use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use remoaster_proto::{
    AppMessage, AuthMode, CandidateAddr, CandidateKind, ConnectToken, ControlMessage,
    FrameReassembler, GamepadPacket, GamepadState, LanBeacon, NatType, NetPathKind,
    NormalizedRect, PROTOCOL_VERSION, ProtoError, RejectReason, SeatId, TokenRole, VideoCodec,
    WirePacket, gamepad_bits, slice_video_frame,
};

#[test]
fn wire_packet_rejects_stun_tags_and_roundtrips() {
    let stun_binding = [0x00u8, 0x01, 0x00, 0x00];
    assert!(matches!(
        WirePacket::decode(&stun_binding),
        Err(ProtoError::NonRemoasterTag(0x00))
    ));

    let hello = WirePacket::Hello {
        protocol_ver: PROTOCOL_VERSION,
        auth_mode: AuthMode::PinPsk,
        client_nonce: [7u8; 16],
        guest_pubkey_hint: Some([9u8; 32]),
        nickname: "Alice".to_string(),
    };
    let encoded = hello.encode().unwrap();
    assert!(encoded[0] >= 0x80);
    assert_eq!(WirePacket::decode(&encoded).unwrap(), hello);

    let rejected = WirePacket::AuthRejected {
        reason: RejectReason::InvalidPin,
        detail: "wrong 4-digit pin".into(),
    };
    let enc_rej = rejected.encode().unwrap();
    assert_eq!(WirePacket::decode(&enc_rej).unwrap(), rejected);
}

#[test]
fn app_message_lanes_and_roundtrip() {
    let ctrl = AppMessage::Control(ControlMessage::AssignSeat {
        seat: Some(SeatId::Seat2),
        allow_keyboard: false,
        allow_mouse: false,
        encoder_backend: "NVIDIA NVENC H.264".into(),
        width: 1280,
        height: 720,
        fps: 60,
        content_rect: NormalizedRect::default(),
    });
    assert_eq!(ctrl.lane(), 0);
    assert_eq!(AppMessage::decode(&ctrl.encode().unwrap()).unwrap(), ctrl);

    let pad = AppMessage::GamepadInput(GamepadPacket {
        seq: 42,
        state: GamepadState {
            buttons: gamepad_bits::A | gamepad_bits::RIGHT_SHOULDER,
            left_trigger: 128,
            right_trigger: 255,
            thumb_lx: 12000,
            thumb_ly: -8000,
            thumb_rx: 0,
            thumb_ry: 0,
        },
        prev_state: Some(GamepadState::zeroed()),
    });
    assert_eq!(pad.lane(), 1);
    assert_eq!(AppMessage::decode(&pad.encode().unwrap()).unwrap(), pad);
}

#[test]
fn video_slice_out_of_order_and_xor_fec_recovery() {
    // 5000 bytes split into 500-byte slices => 10 slices, last slice is 500 bytes; let's use 4833 bytes so tail is uneven
    let payload: Vec<u8> = (0..4833).map(|i| (i % 251) as u8).collect();
    let (slices, fecs) = slice_video_frame(100, VideoCodec::H264, true, 999_000, &payload, 500, 4);
    assert_eq!(slices.len(), 10);
    assert_eq!(fecs.len(), 3); // [0..4), [4..8), [8..10)

    let mut reassembler = FrameReassembler::new(4);

    // Drop slice 2 (in group 0..4) and slice 9 (uneven last slice in group 8..10!)
    // Feed in reverse order + FEC packets
    for s in slices.iter().rev() {
        if s.slice_index == 2 || s.slice_index == 9 {
            continue;
        }
        let out = reassembler.push_slice(s.clone());
        assert!(out.completed.is_none());
    }

    let out0 = reassembler.push_fec(fecs[0].clone());
    assert!(out0.completed.is_none());
    let out1 = reassembler.push_fec(fecs[1].clone());
    assert!(out1.completed.is_none());
    let out2 = reassembler.push_fec(fecs[2].clone());

    let assembled = out2.completed.expect("FEC should recover both dropped slices");
    assert_eq!(assembled.frame_id, 100);
    assert!(assembled.is_keyframe);
    assert_eq!(assembled.data, payload);
}

#[test]
fn stale_incomplete_frame_dropped_when_newer_completes() {
    let mut reassembler = FrameReassembler::new(4);
    let (f1_slices, _) = slice_video_frame(1, VideoCodec::H264, false, 100, &vec![1u8; 2000], 500, 0);
    let (f2_slices, _) = slice_video_frame(2, VideoCodec::H264, false, 200, &vec![2u8; 400], 500, 0);

    // Only half of frame 1 arrives
    assert!(reassembler.push_slice(f1_slices[0].clone()).completed.is_none());

    // Frame 2 completes -> Frame 1 should be dropped and flagged
    let out = reassembler.push_slice(f2_slices[0].clone());
    assert!(out.dropped_incomplete);
    assert_eq!(out.completed.unwrap().frame_id, 2);
}

#[test]
fn connect_token_compact_roundtrip_and_tamper_detection() {
    let token = ConnectToken {
        role: TokenRole::Host,
        nat_type: NatType::Cone,
        requires_pin: true,
        seat_hint: Some(SeatId::Seat2),
        pubkey: [0xAB; 32],
        room_salt: [0xCD; 16],
        candidates: vec![
            CandidateAddr {
                kind: CandidateKind::Lan,
                addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)), 47891),
            },
            CandidateAddr {
                kind: CandidateKind::PublicIpv6,
                addr: SocketAddr::new(
                    IpAddr::V6(Ipv6Addr::new(0x240e, 0x3b0, 0x10, 0x20, 0, 0, 0, 1)),
                    47891,
                ),
            },
            CandidateAddr {
                kind: CandidateKind::StunMapped,
                addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(114, 114, 114, 114)), 51234),
            },
        ],
    };

    let encoded = token.encode().unwrap();
    assert!(encoded.starts_with("RM1:H:"));
    assert!(encoded.len() < 180, "token was {} chars", encoded.len());

    let decoded = ConnectToken::decode(&encoded).unwrap();
    assert_eq!(decoded, token);

    // Flip a character -> CRC mismatch
    let mut tampered = encoded.clone().into_bytes();
    let last = tampered.len() - 1;
    tampered[last] = if tampered[last] == b'A' { b'B' } else { b'A' };
    let tampered_str = String::from_utf8(tampered).unwrap();
    assert!(matches!(
        ConnectToken::decode(&tampered_str),
        Err(ProtoError::InvalidToken(_))
    ));

    // Wrong prefix
    let wrong_prefix = encoded.replacen("RM1:H:", "RM1:G:", 1);
    assert!(ConnectToken::decode(&wrong_prefix).is_err());
}

#[test]
fn lan_beacon_roundtrip() {
    let beacon = LanBeacon {
        room_name: "Overcooked Night".into(),
        host_name: "HostPC".into(),
        stream_port: 47891,
        requires_pin: false,
        pubkey_fingerprint: "ab12cd34".into(),
        occupied_seats: 2,
        max_seats: 4,
    };
    let bytes = beacon.encode().unwrap();
    assert_eq!(LanBeacon::decode(&bytes).unwrap(), beacon);
}

#[test]
fn path_kind_enum_sanity() {
    let _ = NetPathKind::StunPunched;
    let _ = NetPathKind::Relay;
}

#[test]
fn reassembler_handles_frame_id_wraparound_and_reports_fec_recovery() {
    let payload: Vec<u8> = (0..2200).map(|i| (i % 199) as u8).collect();
    let (slices, fecs) = slice_video_frame(u32::MAX, VideoCodec::H264, false, 100, &payload, 600, 4);
    assert_eq!(slices.len(), 4);
    assert_eq!(fecs.len(), 1);

    let mut reassembler = FrameReassembler::new(4);
    // Complete frame u32::MAX using FEC after dropping slice 1
    for s in &slices {
        if s.slice_index == 1 {
            continue;
        }
        assert!(reassembler.push_slice(s.clone()).completed.is_none());
    }
    let out = reassembler.push_fec(fecs[0].clone());
    assert_eq!(out.fec_recovered_slices, 1);
    assert_eq!(out.completed.unwrap().frame_id, u32::MAX);

    // Next wrapped frame_id = 1 must be accepted (not rejected as <= u32::MAX)
    let (next_slices, _) = slice_video_frame(1, VideoCodec::H264, false, 200, &[9u8; 300], 600, 0);
    let out_next = reassembler.push_slice(next_slices[0].clone());
    assert_eq!(out_next.completed.unwrap().frame_id, 1);

    // Incomplete old frame reports missing slice count when evicted by newer frame
    let (s2, _) = slice_video_frame(2, VideoCodec::H264, false, 300, &[3u8; 1500], 600, 0);
    assert_eq!(s2.len(), 3);
    assert!(reassembler.push_slice(s2[0].clone()).completed.is_none());
    let (s3, _) = slice_video_frame(3, VideoCodec::H264, false, 400, &[4u8; 200], 600, 0);
    let evicted = reassembler.push_slice(s3[0].clone());
    assert!(evicted.dropped_incomplete);
    assert_eq!(evicted.dropped_slices, 2);
}
