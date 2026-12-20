use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use remoaster_proto::{GamepadState, SeatId, gamepad_bits};
use remoaster_session::{
    AudioSourceConfig, CaptureSourceConfig, GuestJoinConfig, HostConfig, QualityPreset,
    SessionEvent, start_guest_direct, start_guest_direct_with_options, start_host_session,
};
use tokio::sync::mpsc;

#[tokio::test]
async fn full_host_guest_session_video_seat_and_panic_revoke() {
    let (host_ui_tx, mut host_ui_rx) = mpsc::unbounded_channel();
    let cfg = HostConfig {
        room_name: "IntegrationRoom".into(),
        port: Some(0),
        pin: Some("8899".into()),
        capture: CaptureSourceConfig::HeadlessSynthetic,
        audio: AudioSourceConfig::Disabled,
        quality: QualityPreset::P720Fps60,
        bitrate_kbps: 4000,
        host_occupies_p1: true,
        enable_fec: true,
        enable_aimd: true,
        stun_servers: vec!["127.0.0.1:9".into()],
    };

    let host = start_host_session(cfg, host_ui_tx).unwrap();
    let snap = host.snapshot();
    assert!(snap.running);
    assert!(snap.requires_pin);

    let host_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), snap.listen_v4_port);

    let (guest_ui_tx, mut guest_ui_rx) = mpsc::unbounded_channel();
    let guest_cfg = GuestJoinConfig {
        nickname: "PlayerTwo".into(),
        pin: Some("8899".into()),
        headless: true,
        ..Default::default()
    };

    let guest = start_guest_direct(vec![host_addr], guest_cfg, guest_ui_tx)
        .await
        .expect("guest should join host session");

    // Wait until Guest receives Seat2 assignment
    let mut assigned_seat = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(SessionEvent::GuestUpdated(st))) =
            tokio::time::timeout(Duration::from_millis(200), guest_ui_rx.recv()).await
            && st.seat.is_some() {
                assigned_seat = st.seat;
                break;
            }
    }
    assert_eq!(assigned_seat, Some(SeatId::Seat2));

    // Wait for >= 5 real GPU-encoded H.264 frames reassembled at Guest
    let frame_deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while tokio::time::Instant::now() < frame_deadline && guest.frames_received() < 5 {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        guest.frames_received() >= 5,
        "expected >= 5 reassembled H.264 frames, got {}",
        guest.frames_received()
    );

    // Guest sends gamepad input cleanly
    guest.send_test_gamepad(GamepadState {
        buttons: gamepad_bits::A | gamepad_bits::B,
        thumb_lx: 12000,
        ..GamepadState::zeroed()
    });

    // Find Guest session_id on Host and grant keyboard + mouse, then panic_revoke
    let guest_sid = host
        .snapshot()
        .seats
        .iter()
        .find(|s| s.seat == SeatId::Seat2)
        .and_then(|s| s.guest_session_id)
        .expect("Seat2 should be occupied by guest");

    host.set_permissions(guest_sid, true, true);
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(guest.snapshot().allow_keyboard);
    assert!(guest.snapshot().allow_mouse);

    host.panic_revoke();
    let mut saw_panic_event = false;
    let panic_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < panic_deadline {
        if let Ok(Some(SessionEvent::PanicRevoked)) =
            tokio::time::timeout(Duration::from_millis(100), host_ui_rx.recv()).await
        {
            saw_panic_event = true;
            break;
        }
    }
    assert!(saw_panic_event);

    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(!guest.snapshot().allow_keyboard);
    assert!(!guest.snapshot().allow_mouse);

    guest.disconnect().await;
    host.stop().await;
}

#[tokio::test]
async fn host_p1_toggle_relocates_guest_without_dual_ownership() {
    let host = start_host_session(
        HostConfig {
            port: Some(0),
            audio: AudioSourceConfig::Disabled,
            capture: CaptureSourceConfig::HeadlessSynthetic,
            host_occupies_p1: false,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    )
    .unwrap();
    let host_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), host.snapshot().listen_v4_port);

    let guest = start_guest_direct(
        vec![host_addr],
        GuestJoinConfig {
            nickname: "P1Player".into(),
            headless: true,
            selected_xinput_index: None,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(guest.snapshot().seat, Some(SeatId::Seat1));

    host.set_host_occupies_p1(true);
    tokio::time::sleep(Duration::from_millis(300)).await;

    let snap = host.snapshot();
    assert!(snap.seats[0].occupied_by_host);
    assert!(snap.seats[0].guest_session_id.is_none());
    assert!(snap.seats[1].guest_session_id.is_some());
    assert_eq!(guest.snapshot().seat, Some(SeatId::Seat2));

    guest.disconnect().await;
    host.stop().await;
}

#[tokio::test]
async fn guest_receives_initial_mute_status_on_join() {
    let host = start_host_session(
        HostConfig {
            port: Some(0),
            audio: AudioSourceConfig::Disabled,
            capture: CaptureSourceConfig::HeadlessSynthetic,
            host_occupies_p1: true,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    )
    .unwrap();
    let host_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), host.snapshot().listen_v4_port);

    let guest = start_guest_direct(
        vec![host_addr],
        GuestJoinConfig {
            nickname: "MuteCheck".into(),
            headless: true,
            selected_xinput_index: None,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;

    assert!(host.snapshot().audio_muted);
    assert!(guest.snapshot().audio_muted);

    guest.disconnect().await;
    host.stop().await;
}

#[tokio::test]
async fn invalid_window_capture_fails_before_opening_room() {
    let zero_res = start_host_session(
        HostConfig {
            port: Some(0),
            audio: AudioSourceConfig::Disabled,
            capture: CaptureSourceConfig::Window { hwnd: 0, pid: 0 },
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    );
    assert!(zero_res.is_err());

    let dead_hwnd_res = start_host_session(
        HostConfig {
            port: Some(0),
            audio: AudioSourceConfig::Disabled,
            capture: CaptureSourceConfig::Window {
                hwnd: 0x000F_DEAD,
                pid: 999999,
            },
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    );
    assert!(dead_hwnd_res.is_err());

    let zero_audio_pid = start_host_session(
        HostConfig {
            port: Some(0),
            audio: AudioSourceConfig::ProcessTree { pid: 0 },
            capture: CaptureSourceConfig::HeadlessSynthetic,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    );
    assert!(zero_audio_pid.is_err());
}

#[tokio::test]
async fn full_room_timeout_reconnect_reclaims_seat_and_rejects_unseated_peer() {
    let host = start_host_session(
        HostConfig {
            port: Some(0),
            audio: AudioSourceConfig::Disabled,
            capture: CaptureSourceConfig::HeadlessSynthetic,
            host_occupies_p1: true,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    )
    .unwrap();
    let host_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), host.snapshot().listen_v4_port);

    let (a_net, a_rx) = remoaster_net::connect_guest_direct(
        vec![host_addr],
        "A".into(),
        None,
        Duration::from_secs(4),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(host.snapshot().seats[1].guest_session_id, Some(a_net.session_id()));

    let b = start_guest_direct(
        vec![host_addr],
        GuestJoinConfig {
            nickname: "B".into(),
            headless: true,
            selected_xinput_index: None,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    )
    .await
    .unwrap();
    let c = start_guest_direct(
        vec![host_addr],
        GuestJoinConfig {
            nickname: "C".into(),
            headless: true,
            selected_xinput_index: None,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((b.snapshot().seat, c.snapshot().seat), (Some(SeatId::Seat3), Some(SeatId::Seat4)));

    // Simulate ungraceful disconnect of A (Seat2 enters 60s reservation)
    drop((a_net, a_rx));
    tokio::time::timeout(Duration::from_secs(9), async {
        while host.snapshot().seats[1].guest_session_id.is_some() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();

    // A brand-new player D must not remain connected without a seat while Seat2 is reserved
    let d = start_guest_direct(
        vec![host_addr],
        GuestJoinConfig {
            nickname: "D".into(),
            headless: true,
            selected_xinput_index: None,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while d.snapshot().connected {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert!(!d.snapshot().connected);
    assert_eq!(d.snapshot().seat, None);

    // Original player A reconnects within 60s and reclaims Seat2
    let new_a = start_guest_direct(
        vec![host_addr],
        GuestJoinConfig {
            nickname: "A".into(),
            headless: true,
            selected_xinput_index: None,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert!(new_a.snapshot().connected);
    assert_eq!(new_a.snapshot().seat, Some(SeatId::Seat2));

    new_a.disconnect().await;
    b.disconnect().await;
    c.disconnect().await;
    host.stop().await;
}

#[tokio::test]
async fn host_to_guest_sustains_high_fps_over_loopback() {
    let host = start_host_session(
        HostConfig {
            port: Some(0),
            audio: AudioSourceConfig::Disabled,
            capture: CaptureSourceConfig::HeadlessSynthetic,
            quality: QualityPreset::P720Fps60,
            bitrate_kbps: 8000,
            host_occupies_p1: true,
            enable_fec: true,
            enable_aimd: true,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    )
    .unwrap();
    let host_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), host.snapshot().listen_v4_port);

    let guest = start_guest_direct(
        vec![host_addr],
        GuestJoinConfig {
            nickname: "FpsBench".into(),
            headless: true,
            selected_xinput_index: None,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    )
    .await
    .unwrap();

    // Wait briefly for initial handshake + IDR
    tokio::time::sleep(Duration::from_millis(300)).await;
    let start_frames = guest.frames_received();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let delta_frames = guest.frames_received().saturating_sub(start_frames);
    let measured_fps = delta_frames as f32 / 2.0;
    println!("720p60 @ 8Mbps loopback measured: {measured_fps:.1} fps ({delta_frames} frames in 2s)");

    guest.disconnect().await;
    host.stop().await;

    assert!(
        measured_fps >= 50.0,
        "expected smooth high FPS (>= 50 fps over 2s window), got {measured_fps:.1} fps ({delta_frames} frames)"
    );
}

#[tokio::test]
async fn quality_preset_720p30_streams_smoothly_at_30fps() {
    assert_eq!(QualityPreset::P720Fps30.resolution_fps(), (1280, 720, 30, 3_500));

    let host = start_host_session(
        HostConfig {
            port: Some(0),
            audio: AudioSourceConfig::Disabled,
            capture: CaptureSourceConfig::HeadlessSynthetic,
            quality: QualityPreset::P720Fps30,
            bitrate_kbps: 3500,
            host_occupies_p1: true,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    )
    .unwrap();
    let host_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), host.snapshot().listen_v4_port);

    let guest = start_guest_direct(
        vec![host_addr],
        GuestJoinConfig {
            nickname: "Fps30Check".into(),
            headless: true,
            selected_xinput_index: None,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    )
    .await
    .unwrap();

    tokio::time::sleep(Duration::from_millis(300)).await;
    let start_frames = guest.frames_received();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let delta_frames = guest.frames_received().saturating_sub(start_frames);
    println!("720p30 @ 3.5Mbps loopback measured: {delta_frames} fps");

    guest.disconnect().await;
    host.stop().await;

    assert!(
        (25..=34).contains(&delta_frames),
        "expected ~30 fps for P720Fps30, got {delta_frames} frames in 1s"
    );
}

#[tokio::test]
async fn relay_override_path_caps_host_bitrate_and_verifies_host_pubkey() {
    let host = start_host_session(
        HostConfig {
            port: Some(0),
            audio: AudioSourceConfig::Disabled,
            capture: CaptureSourceConfig::HeadlessSynthetic,
            quality: QualityPreset::P720Fps60,
            bitrate_kbps: 6_000,
            host_occupies_p1: true,
            enable_fec: true,
            enable_aimd: true,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    )
    .unwrap();
    let host_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), host.snapshot().listen_v4_port);

    // Wrong expected pubkey must fail immediately
    let bad_pk = start_guest_direct_with_options(
        vec![host_addr],
        GuestJoinConfig {
            nickname: "BadPk".into(),
            headless: true,
            selected_xinput_index: None,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
        remoaster_net::PeerKeypair::generate().unwrap(),
        Some([0xFF; 32]),
        Some(remoaster_proto::NetPathKind::Relay),
        Duration::from_secs(2),
    )
    .await;
    assert!(bad_pk.is_err());

    // Matching pubkey with Relay path override succeeds and causes Host to classify peer as Relay
    // and cap bitrate to <= 3200 kbps automatically.
    let guest = start_guest_direct_with_options(
        vec![host_addr],
        GuestJoinConfig {
            nickname: "RelayGuest".into(),
            headless: true,
            selected_xinput_index: None,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
        remoaster_net::PeerKeypair::generate().unwrap(),
        Some(host.host_pubkey()),
        Some(remoaster_proto::NetPathKind::Relay),
        Duration::from_secs(3),
    )
    .await
    .expect("relay override join should succeed with matching pubkey");

    tokio::time::timeout(Duration::from_secs(3), async {
        while host.snapshot().current_bitrate_kbps > 3_200 {
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    })
    .await
    .expect("host should cap bitrate <= 3200 kbps when a Relay peer connects");

    assert_eq!(guest.snapshot().path_kind, Some(remoaster_proto::NetPathKind::Relay));
    let host_snap = host.snapshot();
    assert!(
        host_snap
            .seats
            .iter()
            .any(|s| s.path_kind == Some(remoaster_proto::NetPathKind::Relay)),
        "host seat snapshot should reflect Relay path"
    );

    guest.disconnect().await;
    host.stop().await;
}

#[tokio::test]
async fn non_headless_guest_disconnect_is_fast_idempotent_and_never_hangs() {
    let host = start_host_session(
        HostConfig {
            room_name: "DisconnectRegression".into(),
            port: Some(0),
            pin: None,
            capture: CaptureSourceConfig::HeadlessSynthetic,
            audio: AudioSourceConfig::SystemLoopback,
            quality: QualityPreset::P720Fps30,
            bitrate_kbps: 3500,
            host_occupies_p1: true,
            enable_fec: true,
            enable_aimd: true,
            stun_servers: vec!["127.0.0.1:9".into()],
        },
        mpsc::unbounded_channel().0,
    )
    .expect("host should start");
    let host_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), host.snapshot().listen_v4_port);

    // Two consecutive non-headless cycles (real D3D11 player window + MFT decoder + WASAPI audio),
    // including pointer-lock teardown and double-disconnect idempotency.
    for round in 1..=2 {
        let guest = start_guest_direct(
            vec![host_addr],
            GuestJoinConfig {
                nickname: format!("WinGuest{round}"),
                pin: None,
                selected_xinput_index: None,
                keyboard_gamepad_enabled: true,
                headless: false,
                ..Default::default()
            },
            mpsc::unbounded_channel().0,
        )
        .await
        .expect("non-headless guest should join");

        tokio::time::sleep(Duration::from_millis(600)).await;
        if round == 2 {
            guest.set_pointer_lock(true);
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        assert!(guest.frames_received() >= 3, "round {round} expected decoded frames");

        tokio::time::timeout(Duration::from_secs(3), guest.disconnect())
            .await
            .unwrap_or_else(|_| panic!("round {round} guest.disconnect() hung >3s"));
        assert!(!guest.snapshot().connected);

        // Second disconnect call must be an instant no-op.
        tokio::time::timeout(Duration::from_millis(200), guest.disconnect())
            .await
            .expect("second disconnect call should return immediately");
    }

    // Disconnecting after the host has already stopped must also complete cleanly.
    let guest = start_guest_direct(
        vec![host_addr],
        GuestJoinConfig {
            nickname: "PostStopGuest".into(),
            headless: false,
            selected_xinput_index: None,
            ..Default::default()
        },
        mpsc::unbounded_channel().0,
    )
    .await
    .expect("guest should join before host stop");
    tokio::time::sleep(Duration::from_millis(400)).await;
    host.stop().await;

    tokio::time::timeout(Duration::from_secs(3), guest.disconnect())
        .await
        .expect("guest.disconnect() after host.stop() must not hang");
    assert!(!guest.snapshot().connected);
}
