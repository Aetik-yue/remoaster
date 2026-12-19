use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::{Duration, Instant};

use remoaster_net::{
    AimdController, GuestNetEvent, HostNetEvent, NetError, PopDecision, PriorityScheduler,
    ReplayWindow, build_binding_request, classify_nat, connect_guest_direct,
    connect_guest_with_prepared, parse_binding_response, prepare_stun_join, start_host_network,
};
use remoaster_proto::{
    AppMessage, AudioFramePacket, CandidateAddr, CandidateKind, ConnectToken, GamepadPacket,
    GamepadState, NatType, RejectReason, VideoCodec, VideoSlicePacket,
};

#[test]
fn stun_xor_mapped_ipv4_and_ipv6_parsing() {
    let tx_id = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
    let req = build_binding_request(tx_id);
    assert_eq!(req[0..2], [0x00, 0x01]);

    // Build synthetic RFC 5389 Binding Response with XOR-MAPPED-ADDRESS IPv4 203.0.113.42:54321
    let port: u16 = 54321;
    let xport = port ^ 0x2112;
    let ip = [203u8, 0, 113, 42];
    let cookie = 0x2112_A442u32.to_be_bytes();
    let mut resp = vec![
        0x01, 0x01, // Binding Success
        0x00, 12,   // Attr len = 12
        cookie[0], cookie[1], cookie[2], cookie[3],
    ];
    resp.extend_from_slice(&tx_id);
    resp.extend_from_slice(&[
        0x00, 0x20, // XOR-MAPPED-ADDRESS
        0x00, 8,    // len 8
        0x00, 0x01, // IPv4
    ]);
    resp.extend_from_slice(&xport.to_be_bytes());
    for i in 0..4 {
        resp.push(ip[i] ^ cookie[i]);
    }

    let (parsed_tx, parsed_addr) = parse_binding_response(&resp).unwrap();
    assert_eq!(parsed_tx, tx_id);
    assert_eq!(
        parsed_addr,
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 42)), 54321)
    );

    // IPv6 XOR-MAPPED-ADDRESS test
    let v6_ip = Ipv6Addr::new(0x2001, 0xdb8, 1, 2, 3, 4, 5, 6);
    let mut key = [0u8; 16];
    key[0..4].copy_from_slice(&cookie);
    key[4..16].copy_from_slice(&tx_id);
    let mut resp6 = vec![0x01, 0x01, 0x00, 24, cookie[0], cookie[1], cookie[2], cookie[3]];
    resp6.extend_from_slice(&tx_id);
    resp6.extend_from_slice(&[0x00, 0x20, 0x00, 20, 0x00, 0x02]);
    resp6.extend_from_slice(&xport.to_be_bytes());
    for (i, b) in v6_ip.octets().iter().enumerate() {
        resp6.push(*b ^ key[i]);
    }
    let (_, addr6) = parse_binding_response(&resp6).unwrap();
    assert_eq!(addr6, SocketAddr::new(IpAddr::V6(v6_ip), 54321));
}

#[test]
fn nat_classification_matrix() {
    let local = [SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)), 47891)];
    let open = [SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)), 47891)];
    assert_eq!(classify_nat(&open, &local), NatType::OpenInternet);

    let cone = [
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 2, 3, 4)), 50000),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 2, 3, 4)), 50000),
    ];
    assert_eq!(classify_nat(&cone, &local), NatType::Cone);

    let symmetric = [
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 2, 3, 4)), 50000),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 2, 3, 4)), 50001),
    ];
    assert_eq!(classify_nat(&symmetric, &local), NatType::Symmetric);
}

#[test]
fn replay_window_handles_reordering_and_rejects_duplicates() {
    let mut win = ReplayWindow::default();
    assert!(win.check_and_accept(10));
    assert!(!win.check_and_accept(10));
    assert!(win.check_and_accept(8));
    assert!(!win.check_and_accept(8));
    assert!(win.check_and_accept(100));
    assert!(!win.check_and_accept(10));
}

#[test]
fn scheduler_preempts_video_and_paces_bursts() {
    let mut sched = PriorityScheduler::default();
    let now = Instant::now();

    for i in 0..10 {
        sched.enqueue(AppMessage::VideoSlice(VideoSlicePacket {
            frame_id: 1,
            codec: VideoCodec::H264,
            is_keyframe: true,
            capture_ts_us: 1000,
            slice_index: i,
            total_slices: 10,
            payload: vec![0xAA; 100],
        }));
    }
    sched.enqueue(AppMessage::AudioFrame(AudioFramePacket {
        seq: 1,
        timestamp_us: 1000,
        opus_payload: vec![1, 2, 3],
        prev_opus_payload: None,
    }));
    sched.enqueue(AppMessage::GamepadInput(GamepadPacket {
        seq: 1,
        state: GamepadState::zeroed(),
        prev_state: None,
    }));

    // Lane 1 input pops BEFORE audio and video
    assert!(matches!(
        sched.pop_next(now),
        PopDecision::Ready(AppMessage::GamepadInput(_))
    ));
    // Lane 2 audio pops BEFORE video
    assert!(matches!(
        sched.pop_next(now),
        PopDecision::Ready(AppMessage::AudioFrame(_))
    ));

    // Burst of 5 video slices pops immediately, 6th hits micro-pacing deadline
    for _ in 0..5 {
        assert!(matches!(
            sched.pop_next(now),
            PopDecision::Ready(AppMessage::VideoSlice(_))
        ));
    }
    assert!(matches!(sched.pop_next(now), PopDecision::WaitUntil(_)));
}

#[test]
fn aimd_controller_backs_off_and_recovers() {
    let mut aimd = AimdController::new(2000, 12000, 6000);
    let t0 = Instant::now();
    // Establish baseline RTT 15ms
    assert_eq!(aimd.update(t0, 15.0, 0.0), None);
    // Sudden RTT spike -> decrease 15%
    let dec = aimd.update(t0 + Duration::from_secs(2), 65.0, 0.0);
    assert_eq!(dec, Some(5100));
    // Stable link after cooldown -> ramps up by 250 kbps
    let inc = aimd.update(t0 + Duration::from_secs(6), 15.0, 0.0);
    assert_eq!(inc, Some(5350));
}

#[tokio::test]
async fn direct_loopback_handshake_pin_validation_and_messaging() {
    let (host, mut host_rx) =
        start_host_network("TestRoom".into(), Some(0), Some("4321".into())).unwrap();
    let host_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), host.local_v4_port());

    // 1. Omitting PIN fails cleanly with PinRequired
    let missing_pin = connect_guest_direct(
        vec![host_addr],
        "Bob".into(),
        None,
        Duration::from_secs(2),
    )
    .await;
    assert!(matches!(
        missing_pin,
        Err(NetError::AuthRejected {
            reason: RejectReason::PinRequired,
            ..
        })
    ));

    // 2. Wrong PIN fails cleanly with InvalidPin
    let wrong_pin = connect_guest_direct(
        vec![host_addr],
        "Bob".into(),
        Some("9999".into()),
        Duration::from_secs(2),
    )
    .await;
    assert!(matches!(
        wrong_pin,
        Err(NetError::AuthRejected {
            reason: RejectReason::InvalidPin,
            ..
        })
    ));

    // 3. Correct PIN succeeds and delivers encrypted messages bidirectionally
    let (guest, mut guest_rx) = connect_guest_direct(
        vec![host_addr],
        "Bob".into(),
        Some("4321".into()),
        Duration::from_secs(3),
    )
    .await
    .expect("valid PIN should connect");

    let sid = loop {
        if let HostNetEvent::PeerConnected { session_id, nickname, .. } = tokio::time::timeout(Duration::from_secs(2), host_rx.recv())
            .await
            .unwrap()
            .unwrap() {
            assert_eq!(nickname, "Bob");
            break session_id;
        }
    };

    // Consume Guest Connected event
    match tokio::time::timeout(Duration::from_secs(2), guest_rx.recv())
        .await
        .unwrap()
        .unwrap()
    {
        GuestNetEvent::Connected { room_name, .. } => assert_eq!(room_name, "TestRoom"),
        other => panic!("unexpected guest event: {other:?}"),
    }

    // Guest sends GamepadInput -> Host receives
    let input_msg = AppMessage::GamepadInput(GamepadPacket {
        seq: 7,
        state: GamepadState {
            buttons: 0x1000,
            ..GamepadState::zeroed()
        },
        prev_state: None,
    });
    guest.send(input_msg.clone());

    let got_input = loop {
        if let HostNetEvent::PeerMessage { session_id, message } =
            tokio::time::timeout(Duration::from_secs(2), host_rx.recv())
                .await
                .unwrap()
                .unwrap()
            && session_id == sid {
                break message;
            }
    };
    assert_eq!(got_input, input_msg);

    // Host broadcasts VideoSlice -> Guest receives
    let slice_msg = AppMessage::VideoSlice(VideoSlicePacket {
        frame_id: 55,
        codec: VideoCodec::H264,
        is_keyframe: true,
        capture_ts_us: 12345,
        slice_index: 0,
        total_slices: 1,
        payload: vec![0xDE, 0xAD, 0xBE, 0xEF],
    });
    host.broadcast_media(std::slice::from_ref(&slice_msg));

    let got_slice = loop {
        if let GuestNetEvent::Message(m) =
            tokio::time::timeout(Duration::from_secs(2), guest_rx.recv())
                .await
                .unwrap()
                .unwrap()
        {
            break m;
        }
    };
    assert_eq!(got_slice, slice_msg);

    guest.disconnect().await;
    host.shutdown();
}

#[tokio::test]
async fn stun_token_exchange_hole_punch_flow_on_loopback() {
    let (host, mut host_rx) = start_host_network("PunchRoom".into(), Some(0), None).unwrap();
    let host_port = host.local_v4_port();

    // Generate invite token with unreachable STUN server (fast offline timeout) + localhost candidate
    let (raw_invite, _report) = host
        .create_invite_token(&["127.0.0.1:9".to_string()])
        .await
        .unwrap();
    let mut host_tok = ConnectToken::decode(&raw_invite).unwrap();
    host_tok.candidates.insert(
        0,
        CandidateAddr {
            kind: CandidateKind::Lan,
            addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), host_port),
        },
    );
    let patched_invite = host_tok.encode().unwrap();

    // Guest prepares answer token
    let mut prepared = prepare_stun_join(&patched_invite, &["127.0.0.1:9".to_string()])
        .await
        .unwrap();
    assert_eq!(prepared.host_token.pubkey, host.pubkey());

    // Inject guest's loopback candidate into its answer token for local test
    let guest_port = prepared.sock.local_v4_port();
    let mut ans_tok = ConnectToken::decode(&prepared.answer_token).unwrap();
    ans_tok.candidates.insert(
        0,
        CandidateAddr {
            kind: CandidateKind::Lan,
            addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), guest_port),
        },
    );
    prepared.answer_token = ans_tok.encode().unwrap();

    // Host imports guest answer token -> starts punch probes
    host.accept_guest_answer_token(&prepared.answer_token).unwrap();

    // Guest connects using prepared socket + token pubkey verification
    let (guest, _guest_rx) = connect_guest_with_prepared(
        prepared,
        "PunchGuest".into(),
        None,
        Duration::from_secs(3),
    )
    .await
    .expect("token punch handshake should connect");

    let connected = loop {
        if let HostNetEvent::PeerConnected { nickname, .. } =
            tokio::time::timeout(Duration::from_secs(2), host_rx.recv())
                .await
                .unwrap()
                .unwrap()
        {
            break nickname;
        }
    };
    assert_eq!(connected, "PunchGuest");

    guest.disconnect().await;
    host.shutdown();
}

#[tokio::test]
async fn guest_answer_includes_stun_mapping_from_active_reader() {
    let server = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let servers = [server.local_addr().unwrap().to_string()];
    let responder = tokio::spawn(async move {
        for _ in 0..2 {
            let mut buf = [0u8; 64];
            let (_, src) = server.recv_from(&mut buf).await.unwrap();
            let mut reply = vec![1, 1, 0, 12];
            reply.extend_from_slice(&buf[4..20]);
            reply.extend_from_slice(&[0, 1, 0, 8, 0, 1, 0x9c, 0x40, 203, 0, 113, 9]);
            server.send_to(&reply, src).await.unwrap();
        }
    });

    let (host, _) = start_host_network("stun-qa".into(), Some(0), None).unwrap();
    let (invite, report) = host.create_invite_token(&servers).await.unwrap();
    let guest = prepare_stun_join(&invite, &servers).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), responder)
        .await
        .unwrap()
        .unwrap();

    let token = ConnectToken::decode(&guest.answer_token).unwrap();
    let mapped: Vec<SocketAddr> = token
        .candidates
        .iter()
        .filter(|c| c.kind == CandidateKind::StunMapped)
        .map(|c| c.addr)
        .collect();
    host.shutdown();
    assert_eq!(report.mapped_addrs.len(), 1);
    assert_eq!(mapped, report.mapped_addrs);
}

#[tokio::test]
async fn matching_stun_servers_diagnose_cone_nat() {
    let mut servers = Vec::new();
    let mut tasks = Vec::new();
    for _ in 0..2 {
        let server = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        servers.push(server.local_addr().unwrap().to_string());
        tasks.push(tokio::spawn(async move {
            let mut buf = [0u8; 64];
            let (_, src) = server.recv_from(&mut buf).await.unwrap();
            let mut reply = vec![1, 1, 0, 12];
            reply.extend_from_slice(&buf[4..20]);
            reply.extend_from_slice(&[0, 1, 0, 8, 0, 1, 0x9c, 0x40, 203, 0, 113, 9]);
            server.send_to(&reply, src).await.unwrap();
        }));
    }

    let (host, _) = start_host_network("nat-qa".into(), Some(0), None).unwrap();
    let (_, report) = host.create_invite_token(&servers).await.unwrap();
    for t in tasks {
        tokio::time::timeout(Duration::from_secs(2), t)
            .await
            .unwrap()
            .unwrap();
    }
    host.shutdown();
    assert_eq!(report.mapped_addrs.len(), 1);
    assert_eq!(report.nat_type, NatType::Cone);
}

#[tokio::test]
async fn host_shutdown_releases_udp_port_promptly() {
    let (host, mut rx) = start_host_network("port-qa".into(), Some(0), None).unwrap();
    let port = host.local_v4_port();
    host.shutdown();
    drop(host);
    assert!(
        tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .is_none()
    );
    let rebound = std::net::UdpSocket::bind(("0.0.0.0", port));
    assert!(rebound.is_ok(), "UDP port {port} should be released after shutdown: {rebound:?}");
}

#[test]
fn replay_window_accepts_large_keyframe_reordering() {
    let mut win = ReplayWindow::default();
    assert!(win.check_and_accept(300));
    // Packet 100 packets behind highest (within 512-packet window) must still be accepted once
    assert!(win.check_and_accept(200));
    assert!(!win.check_and_accept(200));
    // Packet > 512 behind highest is rejected as stale
    assert!(win.check_and_accept(1000));
    assert!(!win.check_and_accept(400));
}

#[test]
fn scheduler_resets_burst_with_oversleep_credit_and_evicts_whole_frames() {
    let mut sched = PriorityScheduler::default();
    let t0 = Instant::now();

    for i in 0..30u16 {
        sched.enqueue(AppMessage::VideoSlice(VideoSlicePacket {
            frame_id: 1,
            codec: VideoCodec::H264,
            is_keyframe: false,
            capture_ts_us: 1000,
            slice_index: i,
            total_slices: 30,
            payload: vec![1; 100],
        }));
    }

    // First burst of 5 pops immediately, 6th waits
    for _ in 0..5 {
        assert!(matches!(sched.pop_next(t0), PopDecision::Ready(_)));
    }
    let deadline = match sched.pop_next(t0) {
        PopDecision::WaitUntil(d) => d,
        other => panic!("expected WaitUntil, got {other:?}"),
    };

    // Simulate a 1.5ms OS timer oversleep after deadline -> should credit a multi-packet burst
    // instead of stalling on every single packet.
    let t1 = deadline + Duration::from_micros(1200);
    let mut burst_count = 0;
    loop {
        match sched.pop_next(t1) {
            PopDecision::Ready(_) => burst_count += 1,
            PopDecision::WaitUntil(_) | PopDecision::Empty => break,
        }
    }
    assert!(
        burst_count >= 15,
        "expected >= 15 slices after oversleep credit, got {burst_count}"
    );
}

#[tokio::test]
async fn concurrent_stun_probe_keeps_fast_responses_despite_silent_server() {
    let silent = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let s1 = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let s2 = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();

    let servers = vec![
        silent.local_addr().unwrap().to_string(),
        s1.local_addr().unwrap().to_string(),
        s2.local_addr().unwrap().to_string(),
    ];

    let spawn_responder = |sock: tokio::net::UdpSocket| {
        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            let (_, src) = sock.recv_from(&mut buf).await.unwrap();
            let mut reply = vec![1, 1, 0, 12];
            reply.extend_from_slice(&buf[4..20]);
            reply.extend_from_slice(&[0, 1, 0, 8, 0, 1, 0xa1, 0x12, 203, 0, 113, 55]);
            sock.send_to(&reply, src).await.unwrap();
        })
    };
    let t1 = spawn_responder(s1);
    let t2 = spawn_responder(s2);

    let (host, _) = start_host_network("stun-resilience".into(), Some(0), None).unwrap();
    let started = Instant::now();
    let (invite, report) = host.create_invite_token(&servers).await.unwrap();
    let elapsed = started.elapsed();

    tokio::time::timeout(Duration::from_secs(2), t1).await.unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(2), t2).await.unwrap().unwrap();
    host.shutdown();

    assert_eq!(report.nat_type, NatType::Cone);
    assert_eq!(report.mapped_addrs.len(), 1);
    assert!(
        elapsed < Duration::from_millis(1200),
        "expected fast early completion once 2 STUN servers answered, took {elapsed:?}"
    );
    let tok = ConnectToken::decode(&invite).unwrap();
    assert!(tok.candidates.iter().any(|c| c.kind == CandidateKind::StunMapped));
}

#[tokio::test]
async fn symmetric_host_punches_through_to_cone_guest_via_incoming_probe() {
    let (host, mut host_rx) = start_host_network("SymHostRoom".into(), Some(0), None).unwrap();

    // Simulate a Symmetric NAT host whose invite token only contains an unreachable STUN port
    // (127.0.0.1:9), so Guest CANNOT initiate directly to Host's advertised candidate.
    let (raw_invite, _) = host
        .create_invite_token(&["127.0.0.1:9".to_string()])
        .await
        .unwrap();
    let mut host_tok = ConnectToken::decode(&raw_invite).unwrap();
    host_tok.nat_type = NatType::Symmetric;
    host_tok.candidates = vec![CandidateAddr {
        kind: CandidateKind::StunMapped,
        addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9),
    }];
    let sym_invite = host_tok.encode().unwrap();

    // Guest prepares answer token (simulating Cone NAT with reachable loopback address)
    let mut prepared = prepare_stun_join(&sym_invite, &["127.0.0.1:9".to_string()])
        .await
        .unwrap();
    let guest_port = prepared.sock.local_v4_port();
    let mut ans_tok = ConnectToken::decode(&prepared.answer_token).unwrap();
    ans_tok.nat_type = NatType::Cone;
    ans_tok.candidates = vec![CandidateAddr {
        kind: CandidateKind::StunMapped,
        addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), guest_port),
    }];
    prepared.answer_token = ans_tok.encode().unwrap();

    // Host imports guest answer -> sends PunchProbe from Host's real port to Guest
    host.accept_guest_answer_token(&prepared.answer_token).unwrap();

    // Guest must learn Host's real source address from incoming PunchProbe and complete handshake!
    let (guest, _guest_rx) = connect_guest_with_prepared(
        prepared,
        "ConeGuest".into(),
        None,
        Duration::from_secs(4),
    )
    .await
    .expect("guest should connect by learning Symmetric host real addr from PunchProbe");

    let connected_nick = loop {
        if let HostNetEvent::PeerConnected { nickname, .. } =
            tokio::time::timeout(Duration::from_secs(2), host_rx.recv())
                .await
                .unwrap()
                .unwrap()
        {
            break nickname;
        }
    };
    assert_eq!(connected_nick, "ConeGuest");

    guest.disconnect().await;
    host.shutdown();
}

#[test]
fn scheduler_bitrate_aware_pacing_throttles_low_bitrate_bursts() {
    let mut sched = PriorityScheduler::default();
    sched.set_target_bitrate_kbps(3_000);
    let t0 = Instant::now();
    for i in 0..6u16 {
        sched.enqueue(AppMessage::VideoSlice(VideoSlicePacket {
            frame_id: 1,
            codec: VideoCodec::H264,
            is_keyframe: false,
            capture_ts_us: 1000,
            slice_index: i,
            total_slices: 6,
            payload: vec![7; 100],
        }));
    }
    // At 3 Mbps, burst base drops from 5 down to 2 slices
    assert!(matches!(sched.pop_next(t0), PopDecision::Ready(_)));
    assert!(matches!(sched.pop_next(t0), PopDecision::Ready(_)));
    match sched.pop_next(t0) {
        PopDecision::WaitUntil(deadline) => {
            let wait = deadline.duration_since(t0);
            assert!(
                wait >= Duration::from_millis(2),
                "expected bitrate-aware pacing delay >= 2ms at 3Mbps, got {wait:?}"
            );
        }
        other => panic!("expected WaitUntil, got {other:?}"),
    }
}

#[test]
fn relay_credentials_are_deterministic_and_isolated() {
    let salt_a = [1u8; 16];
    let salt_b = [2u8; 16];
    let host_pk = [3u8; 32];
    let (n1, s1) = remoaster_net::derive_relay_credentials(&salt_a, &host_pk);
    let (n2, s2) = remoaster_net::derive_relay_credentials(&salt_a, &host_pk);
    let (n3, s3) = remoaster_net::derive_relay_credentials(&salt_b, &host_pk);
    assert_eq!((&n1, &s1), (&n2, &s2));
    assert_ne!(n1, n3);
    assert_ne!(s1, s3);
    assert!(n1.starts_with("rm-"));

    let oct = remoaster_net::derive_relay_guest_octet(&host_pk);
    assert!((2..=254).contains(&oct));
}

#[test]
fn aimd_baseline_rtt_drifts_gently_on_clean_cross_province_link() {
    let mut aimd = AimdController::new(2000, 8000, 5000);
    let mut t = Instant::now();
    // Low initial RTT sample (e.g. 15ms)
    assert_eq!(aimd.update(t, 15.0, 0.0), None);
    // Simulate a clean route shift to 42ms (zero loss). Should stay calm once baseline drifts upward.
    for _ in 0..80 {
        t += Duration::from_millis(500);
        let _ = aimd.update(t, 42.0, 0.0);
    }
    let after = aimd.update(t + Duration::from_secs(3), 45.0, 0.0);
    assert!(
        after.is_none_or(|kbps| kbps >= 5000),
        "baseline should drift up to tolerate clean 45ms route without slashing bitrate, got {after:?}"
    );
}
