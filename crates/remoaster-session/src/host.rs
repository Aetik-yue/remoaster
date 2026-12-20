use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use remoaster_input::{
    CaptureBounds, GlobalPanicHotkey, HostKbmInjector, RumbleEvent, SeatManager,
    VirtualPadManager, current_virtual_desktop_bounds, probe_vigem_driver,
};
use remoaster_media::{
    AudioCaptureEvent, AudioCaptureTarget, AudioCapturer, EncoderInfo, HighResTimerGuard,
    HostVideoPipeline, VideoCaptureMode,
};
use remoaster_net::{
    AimdController, AnnotatedLocalAddr, HostNetEvent, HostNetHandle, SessionId,
    collect_annotated_local_addrs, collect_local_candidates, default_discovery_port,
    run_lan_broadcaster, start_host_network,
};
use remoaster_proto::{
    AppMessage, AudioFramePacket, AudioMuteReason, CandidateKind, ControlMessage, LanBeacon,
    MAX_SEATS, MAX_VIDEO_SLICE_BYTES, NetPathKind, NormalizedRect, SeatId, VideoCodec,
    slice_video_frame,
};
use tokio::sync::{mpsc, oneshot, watch};

use crate::types::{
    AudioSourceConfig, CaptureSourceConfig, HostConfig, HostStatusSnapshot, SeatSnapshot,
    SessionError, SessionEvent,
};

struct PeerTelemetryState {
    rtt_ms: f32,
    jitter_ms: f32,
    loss_pct: f32,
    video_loss_pct: f32,
    path_kind: Option<NetPathKind>,
    last_gamepad_seq: u32,
}

enum HostCmd {
    CreateInviteToken(oneshot::Sender<Result<HostStatusSnapshot, SessionError>>),
    AcceptAnswerToken(String, oneshot::Sender<Result<(), SessionError>>),
    SetPermissions {
        session_id: SessionId,
        allow_keyboard: bool,
        allow_mouse: bool,
    },
    ReassignSeat {
        session_id: SessionId,
        target_seat: SeatId,
    },
    KickGuest(SessionId),
    PanicRevoke,
    SetHostOccupiesP1(bool),
    ToggleAudioMute(bool),
    SwitchAudioSource(AudioSourceConfig),
    VideoFailed(String),
    Stop(oneshot::Sender<()>),
}

#[derive(Clone)]
pub struct HostSessionHandle {
    cmd_tx: mpsc::UnboundedSender<HostCmd>,
    latest_status: Arc<Mutex<HostStatusSnapshot>>,
    host_pubkey: [u8; 32],
    room_salt: [u8; 16],
}

impl HostSessionHandle {
    pub fn snapshot(&self) -> HostStatusSnapshot {
        self.latest_status.lock().clone()
    }

    pub fn host_pubkey(&self) -> [u8; 32] {
        self.host_pubkey
    }

    pub fn room_salt(&self) -> [u8; 16] {
        self.room_salt
    }

    pub async fn create_invite_token(&self) -> Result<HostStatusSnapshot, SessionError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(HostCmd::CreateInviteToken(tx))
            .map_err(|_| SessionError::InvalidState("host session stopped".into()))?;
        rx.await
            .map_err(|_| SessionError::InvalidState("host session dropped".into()))?
    }

    pub async fn accept_answer_token(&self, raw: String) -> Result<(), SessionError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(HostCmd::AcceptAnswerToken(raw, tx))
            .map_err(|_| SessionError::InvalidState("host session stopped".into()))?;
        rx.await
            .map_err(|_| SessionError::InvalidState("host session dropped".into()))?
    }

    pub fn set_permissions(&self, session_id: SessionId, allow_keyboard: bool, allow_mouse: bool) {
        let _ = self.cmd_tx.send(HostCmd::SetPermissions {
            session_id,
            allow_keyboard,
            allow_mouse,
        });
    }

    pub fn reassign_seat(&self, session_id: SessionId, target_seat: SeatId) {
        let _ = self.cmd_tx.send(HostCmd::ReassignSeat {
            session_id,
            target_seat,
        });
    }

    pub fn kick_guest(&self, session_id: SessionId) {
        let _ = self.cmd_tx.send(HostCmd::KickGuest(session_id));
    }

    pub fn panic_revoke(&self) {
        let _ = self.cmd_tx.send(HostCmd::PanicRevoke);
    }

    pub fn set_host_occupies_p1(&self, occupies: bool) {
        let _ = self.cmd_tx.send(HostCmd::SetHostOccupiesP1(occupies));
    }

    pub fn set_audio_muted(&self, muted: bool) {
        let _ = self.cmd_tx.send(HostCmd::ToggleAudioMute(muted));
    }

    pub fn switch_audio_source(&self, audio: AudioSourceConfig) {
        let _ = self.cmd_tx.send(HostCmd::SwitchAudioSource(audio));
    }

    pub async fn stop(&self) {
        let (tx, rx) = oneshot::channel();
        if self.cmd_tx.send(HostCmd::Stop(tx)).is_ok() {
            let _ = rx.await;
        }
    }
}

pub fn validate_host_config(config: &HostConfig) -> Result<(), SessionError> {
    if let CaptureSourceConfig::Window { hwnd, .. } = config.capture {
        if hwnd == 0 {
            return Err(SessionError::InvalidState(
                "未选定有效的游戏窗口，请先选择游戏窗口后再开启房间（禁止自动回退到整屏共享）"
                    .into(),
            ));
        }
        if !remoaster_media::is_window_alive(hwnd) {
            return Err(SessionError::InvalidState(
                "选定的游戏窗口已失效或关闭，请刷新并重新选择游戏窗口".into(),
            ));
        }
    }
    if let AudioSourceConfig::ProcessTree { pid } = config.audio
        && pid == 0
    {
        return Err(SessionError::InvalidState(
            "未选定有效的游戏音频进程，请重新选择目标进程或改为静音".into(),
        ));
    }
    Ok(())
}

pub fn start_host_session(
    config: HostConfig,
    ui_tx: mpsc::UnboundedSender<SessionEvent>,
) -> Result<HostSessionHandle, SessionError> {
    validate_host_config(&config)?;

    let (width, height, fps, preset_kbps) = config.quality.resolution_fps();
    let init_kbps = if config.bitrate_kbps > 0 {
        config.bitrate_kbps
    } else {
        preset_kbps
    };
    let bitrate_arc = Arc::new(AtomicU32::new(init_kbps));
    let worst_loss_tenths = Arc::new(AtomicU32::new(0));
    let has_non_lan_peer = Arc::new(AtomicBool::new(false));
    let force_idr = Arc::new(AtomicBool::new(true));
    let stop_media = Arc::new(AtomicBool::new(false));
    let content_rect_arc = Arc::new(Mutex::new(NormalizedRect::default()));
    let capture_bounds_arc = Arc::new(Mutex::new(current_virtual_desktop_bounds()));
    let encoder_info_arc = Arc::new(Mutex::new(None::<EncoderInfo>));
    let measured_fps_arc = Arc::new(Mutex::new(0.0f32));

    // Initialize video capture & encoder BEFORE starting the network room or reporting running=true.
    let (init_tx, init_rx) =
        std::sync::mpsc::sync_channel::<Result<EncoderInfo, remoaster_media::MediaError>>(1);
    let (video_start_tx, video_start_rx) =
        std::sync::mpsc::sync_channel::<(HostNetHandle, mpsc::UnboundedSender<HostCmd>)>(1);

    let video_thread = {
        let cap_cfg = config.capture.clone();
        let stop_v = Arc::clone(&stop_media);
        let force_idr_v = Arc::clone(&force_idr);
        let bitrate_v = Arc::clone(&bitrate_arc);
        let loss_v = Arc::clone(&worst_loss_tenths);
        let non_lan_v = Arc::clone(&has_non_lan_peer);
        let rect_v = Arc::clone(&content_rect_arc);
        let bounds_v = Arc::clone(&capture_bounds_arc);
        let enc_info_v = Arc::clone(&encoder_info_arc);
        let fps_v = Arc::clone(&measured_fps_arc);
        let ui_v = ui_tx.clone();
        let enable_fec = config.enable_fec;

        std::thread::spawn(move || {
            run_host_video_loop(
                cap_cfg,
                width,
                height,
                fps,
                enable_fec,
                stop_v,
                force_idr_v,
                bitrate_v,
                loss_v,
                non_lan_v,
                rect_v,
                bounds_v,
                enc_info_v,
                fps_v,
                ui_v,
                init_tx,
                video_start_rx,
            );
        })
    };

    let enc_info = match init_rx.recv_timeout(Duration::from_secs(15)) {
        Ok(Ok(info)) => info,
        Ok(Err(e)) => {
            stop_media.store(true, Ordering::Relaxed);
            drop(video_start_tx);
            let _ = video_thread.join();
            return Err(SessionError::Media(e));
        }
        Err(_) => {
            stop_media.store(true, Ordering::Relaxed);
            drop(video_start_tx);
            let _ = video_thread.join();
            let msg = "视频采集/编码初始化超时或异常退出".to_string();
            let _ = ui_tx.send(SessionEvent::Error(msg.clone()));
            return Err(SessionError::InvalidState(msg));
        }
    };
    *encoder_info_arc.lock() = Some(enc_info.clone());

    let (net, mut net_rx) = match start_host_network(
        config.room_name.clone(),
        config.port,
        config.pin.clone(),
    ) {
        Ok(pair) => pair,
        Err(e) => {
            stop_media.store(true, Ordering::Relaxed);
            drop(video_start_tx);
            let _ = video_thread.join();
            return Err(SessionError::Net(e));
        }
    };

    let vigem_status = probe_vigem_driver();
    let (rumble_tx, rumble_rx) = std::sync::mpsc::channel::<RumbleEvent>();
    let mut pads = VirtualPadManager::connect(Some(rumble_tx)).ok();
    let mut seat_mgr = SeatManager::new(config.host_occupies_p1);
    let mut kbm_injector = HostKbmInjector::new();

    let (panic_tx, panic_rx) = std::sync::mpsc::channel::<()>();
    let mut panic_hotkey = GlobalPanicHotkey::start(panic_tx);

    let local_addrs = collect_local_candidates(net.local_v4_port(), net.local_v6_port());
    let annotated_addrs = collect_annotated_local_addrs(net.local_v4_port(), net.local_v6_port());
    let init_snapshot = HostStatusSnapshot {
        running: true,
        room_name: config.room_name.clone(),
        listen_v4_port: net.local_v4_port(),
        listen_v6_port: net.local_v6_port(),
        local_addrs,
        annotated_addrs,
        requires_pin: config.pin.as_ref().is_some_and(|p| !p.trim().is_empty()),
        encoder: Some(enc_info),
        vigem: vigem_status.clone(),
        audio_muted: matches!(config.audio, AudioSourceConfig::Disabled),
        audio_mute_reason: if matches!(config.audio, AudioSourceConfig::Disabled) {
            AudioMuteReason::ManualMute
        } else {
            AudioMuteReason::Active
        },
        seats: build_seat_snapshots(&seat_mgr, &HashMap::new()),
        invite_token: None,
        nat_type: None,
        current_bitrate_kbps: init_kbps,
        fps: 0.0,
    };
    let latest_status = Arc::new(Mutex::new(init_snapshot.clone()));
    let _ = ui_tx.send(SessionEvent::HostUpdated(init_snapshot));

    // Start LAN discovery broadcaster
    let (beacon_tx, beacon_rx) = watch::channel(Some(LanBeacon {
        room_name: config.room_name.clone(),
        host_name: std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Host".into()),
        stream_port: net.local_v4_port(),
        requires_pin: config.pin.as_ref().is_some_and(|p| !p.trim().is_empty()),
        pubkey_fingerprint: net.pubkey_fingerprint(),
        occupied_seats: if config.host_occupies_p1 { 1 } else { 0 },
        max_seats: MAX_SEATS as u8,
    }));
    let (beacon_stop_tx, beacon_stop_rx) = oneshot::channel();
    tokio::spawn(async move {
        let _ = run_lan_broadcaster(beacon_rx, default_discovery_port(), beacon_stop_rx).await;
    });

    // Start Audio Capturer (unless disabled)
    let audio_muted_flag = Arc::new(AtomicBool::new(matches!(
        config.audio,
        AudioSourceConfig::Disabled
    )));
    let mut audio_capturer = match config.audio {
        AudioSourceConfig::SystemLoopback => Some(AudioCapturer::start(AudioCaptureTarget::SystemLoopback)),
        AudioSourceConfig::ProcessTree { pid } => {
            Some(AudioCapturer::start(AudioCaptureTarget::ProcessTree(pid)))
        }
        AudioSourceConfig::Disabled => None,
    };

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<HostCmd>();
    net.set_pacing_bitrate_kbps(init_kbps);
    let _ = video_start_tx.send((net.clone(), cmd_tx.clone()));

    let latest_status_bg = Arc::clone(&latest_status);
    let host_pubkey = net.pubkey();
    let room_salt = net.room_salt();
    let handle = HostSessionHandle {
        cmd_tx,
        latest_status,
        host_pubkey,
        room_salt,
    };

    tokio::spawn(async move {
        let mut peer_stats: HashMap<SessionId, PeerTelemetryState> = HashMap::new();
        let min_aimd_kbps = if fps <= 30 { 1_500 } else { 2_000 };
        let base_max_kbps = init_kbps.max(min_aimd_kbps);
        let mut aimd = AimdController::new(min_aimd_kbps, base_max_kbps, init_kbps);
        let mut last_pli_handled = Instant::now() - Duration::from_secs(1);
        let mut audio_seq: u32 = 0;
        let mut prev_opus: Option<Vec<u8>> = None;
        let mut poll_tick = tokio::time::interval(Duration::from_millis(4));
        let mut status_tick = tokio::time::interval(Duration::from_millis(400));

        let mut beacon_stop = Some(beacon_stop_tx);
        let mut video_handle = Some(video_thread);
        let mut stop_reply: Option<oneshot::Sender<()>> = None;

        loop {
            tokio::select! {
                cmd_opt = cmd_rx.recv() => {
                    let Some(cmd) = cmd_opt else {
                        break;
                    };
                    match cmd {
                        HostCmd::CreateInviteToken(reply) => {
                            let res = net.create_invite_token(&config.stun_servers).await.map(|(tok, rep)| {
                                let mut annotated = collect_annotated_local_addrs(
                                    net.local_v4_port(),
                                    net.local_v6_port(),
                                );
                                for cand in &rep.candidates {
                                    if cand.kind == CandidateKind::StunMapped
                                        && !annotated.iter().any(|a| a.addr == cand.addr)
                                    {
                                        annotated.push(AnnotatedLocalAddr {
                                            addr: cand.addr,
                                            kind: CandidateKind::StunMapped,
                                            interface_name: "公网 NAT 出口".into(),
                                            label: "STUN 公网映射".into(),
                                            hint: "供房间口令与 P2P 打洞自动使用，通常无需手动复制给好友"
                                                .into(),
                                            recommended: false,
                                            is_virtual_noise: true,
                                        });
                                    }
                                }
                                let mut st = latest_status_bg.lock();
                                st.invite_token = Some(tok);
                                st.nat_type = Some(rep.nat_type);
                                st.local_addrs = rep.candidates.clone();
                                st.annotated_addrs = annotated;
                                let snap = st.clone();
                                let _ = ui_tx.send(SessionEvent::HostUpdated(snap.clone()));
                                snap
                            }).map_err(SessionError::from);
                            let _ = reply.send(res);
                        }
                        HostCmd::AcceptAnswerToken(raw, reply) => {
                            let res = net.accept_guest_answer_token(&raw).map(|_| ()).map_err(SessionError::from);
                            let _ = reply.send(res);
                        }
                        HostCmd::SetPermissions { session_id, allow_keyboard, allow_mouse } => {
                            if let Some((rev_k, rev_m)) = seat_mgr.set_permissions(session_id, allow_keyboard, allow_mouse) {
                                if rev_k || rev_m {
                                    kbm_injector.zero_session(session_id);
                                }
                                let seat = seat_mgr.guest_seat(session_id);
                                net.send_to_peer(session_id, AppMessage::Control(ControlMessage::PermissionUpdate {
                                    seat,
                                    allow_keyboard,
                                    allow_mouse,
                                }));
                                publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                            }
                        }
                        HostCmd::ReassignSeat { session_id, target_seat } => {
                            if let Some((old_seat, new_seat)) = seat_mgr.reassign_seat(session_id, target_seat) {
                                if let Some(ref mut pm) = pads {
                                    pm.detach_seat(old_seat);
                                    pm.detach_seat(new_seat);
                                    let _ = pm.attach_seat(new_seat);
                                }
                                if let Some(swapped_sid) = seat_mgr.session_for_seat(old_seat) {
                                    if let Some(ref mut pm) = pads {
                                        let _ = pm.attach_seat(old_seat);
                                    }
                                    let (ak, am) = seat_mgr.guest_permissions(swapped_sid);
                                    net.send_to_peer(swapped_sid, AppMessage::Control(ControlMessage::PermissionUpdate {
                                        seat: Some(old_seat),
                                        allow_keyboard: ak,
                                        allow_mouse: am,
                                    }));
                                }
                                let (ak, am) = seat_mgr.guest_permissions(session_id);
                                net.send_to_peer(session_id, AppMessage::Control(ControlMessage::PermissionUpdate {
                                    seat: Some(new_seat),
                                    allow_keyboard: ak,
                                    allow_mouse: am,
                                }));
                                publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                            }
                        }
                        HostCmd::KickGuest(sid) => {
                            kbm_injector.zero_session(sid);
                            if let Some(seat) = seat_mgr.disconnect_guest(sid, false, Instant::now())
                                && let Some(ref mut pm) = pads {
                                    pm.detach_seat(seat);
                                }
                            peer_stats.remove(&sid);
                            net.send_to_peer(sid, AppMessage::Control(ControlMessage::Kick { reason: "kicked by host".into() }));
                            net.disconnect_peer(sid, "kicked by host");
                            publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                        }
                        HostCmd::PanicRevoke => {
                            revoke_all_kbm_and_notify(&mut seat_mgr, &mut kbm_injector, &net, &ui_tx);
                            publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                        }
                        HostCmd::SetHostOccupiesP1(occupies) => {
                            match seat_mgr.set_host_occupies_p1(occupies, Instant::now()) {
                                Ok(Some((moved_sid, old_seat, new_seat))) => {
                                    if let Some(ref mut pm) = pads {
                                        pm.zero_seat(old_seat);
                                        pm.detach_seat(old_seat);
                                        let _ = pm.attach_seat(new_seat);
                                    }
                                    let (ak, am) = seat_mgr.guest_permissions(moved_sid);
                                    net.send_to_peer(
                                        moved_sid,
                                        AppMessage::Control(ControlMessage::PermissionUpdate {
                                            seat: Some(new_seat),
                                            allow_keyboard: ak,
                                            allow_mouse: am,
                                        }),
                                    );
                                    publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                                }
                                Ok(None) => {
                                    publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                                }
                                Err(reason) => {
                                    let _ = ui_tx.send(SessionEvent::Alert(reason));
                                    publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                                }
                            }
                        }
                        HostCmd::ToggleAudioMute(muted) => {
                            audio_muted_flag.store(muted, Ordering::Relaxed);
                            let reason = if muted { AudioMuteReason::ManualMute } else { AudioMuteReason::Active };
                            {
                                let mut st = latest_status_bg.lock();
                                st.audio_muted = muted;
                                st.audio_mute_reason = reason;
                            }
                            net.broadcast_media(&[AppMessage::Control(ControlMessage::AudioStatus { muted, reason })]);
                            publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                        }
                        HostCmd::SwitchAudioSource(new_audio) => {
                            if matches!(new_audio, AudioSourceConfig::ProcessTree { pid: 0 }) {
                                let _ = ui_tx.send(SessionEvent::Alert(
                                    "未选择有效的游戏音频进程，已保持当前音频设置".into(),
                                ));
                                continue;
                            }
                            if let Some(mut old_cap) = audio_capturer.take() {
                                old_cap.stop();
                            }
                            let (muted, reason, next_cap) = match new_audio {
                                AudioSourceConfig::SystemLoopback => (
                                    false,
                                    AudioMuteReason::Active,
                                    Some(AudioCapturer::start(AudioCaptureTarget::SystemLoopback)),
                                ),
                                AudioSourceConfig::ProcessTree { pid } => (
                                    false,
                                    AudioMuteReason::Active,
                                    Some(AudioCapturer::start(AudioCaptureTarget::ProcessTree(pid))),
                                ),
                                AudioSourceConfig::Disabled => (true, AudioMuteReason::ManualMute, None),
                            };
                            audio_capturer = next_cap;
                            audio_muted_flag.store(muted, Ordering::Relaxed);
                            {
                                let mut st = latest_status_bg.lock();
                                st.audio_muted = muted;
                                st.audio_mute_reason = reason;
                            }
                            net.broadcast_media(&[AppMessage::Control(ControlMessage::AudioStatus { muted, reason })]);
                            publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                        }
                        HostCmd::VideoFailed(reason) => {
                            let _ = ui_tx.send(SessionEvent::Error(reason));
                            break;
                        }
                        HostCmd::Stop(reply) => {
                            stop_reply = Some(reply);
                            break;
                        }
                    }
                }

                ev_opt = net_rx.recv() => {
                    let Some(ev) = ev_opt else {
                        break;
                    };
                    match ev {
                        HostNetEvent::PeerConnected { session_id, pubkey, nickname, remote_addr: _, path_kind } => {
                            // If the same guest identity reconnects before its previous session timed out,
                            // cleanly retire the stale session so its seat is reclaimed immediately.
                            if let Some(old_sid) = seat_mgr.session_for_pubkey(&pubkey)
                                && old_sid != session_id
                            {
                                kbm_injector.zero_session(old_sid);
                                if let Some(old_seat) = seat_mgr.disconnect_guest(old_sid, true, Instant::now())
                                    && let Some(ref mut pm) = pads
                                {
                                    pm.zero_seat(old_seat);
                                    pm.detach_seat(old_seat);
                                }
                                peer_stats.remove(&old_sid);
                                net.disconnect_peer(old_sid, "reconnected with newer session");
                            }

                            let Some(seat) = seat_mgr.assign_guest(session_id, pubkey, nickname.clone(), Instant::now()) else {
                                let reason = "房间席位已满（可能有掉线好友的席位仍在 60 秒保留期内）".to_string();
                                net.send_to_peer(
                                    session_id,
                                    AppMessage::Control(ControlMessage::Kick {
                                        reason: reason.clone(),
                                    }),
                                );
                                net.disconnect_peer(session_id, reason.clone());
                                let _ = ui_tx.send(SessionEvent::Alert(format!(
                                    "玩家 {nickname} 加入失败：{reason}"
                                )));
                                continue;
                            };

                            if let Some(ref mut pm) = pads {
                                let _ = pm.attach_seat(seat);
                            }
                            peer_stats.insert(session_id, PeerTelemetryState {
                                rtt_ms: 0.0,
                                jitter_ms: 0.0,
                                loss_pct: 0.0,
                                video_loss_pct: 0.0,
                                path_kind: Some(path_kind),
                                last_gamepad_seq: 0,
                            });
                            sync_peer_network_policy(&peer_stats, &mut aimd, base_max_kbps, &bitrate_arc, &net, &worst_loss_tenths, &has_non_lan_peer);

                            let enc_name = encoder_info_arc
                                .lock()
                                .as_ref()
                                .map_or_else(|| "Initializing".into(), |e| e.name.clone());
                            let rect = *content_rect_arc.lock();
                            let (audio_muted, audio_mute_reason) = {
                                let st = latest_status_bg.lock();
                                (st.audio_muted, st.audio_mute_reason)
                            };
                            net.send_to_peer(session_id, AppMessage::Control(ControlMessage::AssignSeat {
                                seat: Some(seat),
                                allow_keyboard: false,
                                allow_mouse: false,
                                encoder_backend: enc_name,
                                width: width as u16,
                                height: height as u16,
                                fps: fps as u8,
                                content_rect: rect,
                            }));
                            net.send_to_peer(session_id, AppMessage::Control(ControlMessage::AudioStatus {
                                muted: audio_muted,
                                reason: audio_mute_reason,
                            }));
                            force_idr.store(true, Ordering::Relaxed);
                            publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                        }
                        HostNetEvent::PeerMessage { session_id, message } => {
                            match message {
                                AppMessage::GamepadInput(gp) => {
                                    if let Some(seat) = seat_mgr.guest_seat(session_id) {
                                        if let Some(st) = peer_stats.get_mut(&session_id) {
                                            if st.last_gamepad_seq > 0 && gp.seq > st.last_gamepad_seq + 1
                                                && let Some(prev) = gp.prev_state
                                                    && let Some(ref mut pm) = pads {
                                                        let _ = pm.update_seat(seat, prev);
                                                    }
                                            st.last_gamepad_seq = gp.seq;
                                        }
                                        if let Some(ref mut pm) = pads {
                                            let _ = pm.update_seat(seat, gp.state);
                                        }
                                    }
                                }
                                AppMessage::KeyboardInput(kb) => {
                                    let (allow_k, _) = seat_mgr.guest_permissions(session_id);
                                    kbm_injector.inject_keyboard(session_id, allow_k, &kb.events);
                                }
                                AppMessage::MouseInput(ms) => {
                                    let (_, allow_m) = seat_mgr.guest_permissions(session_id);
                                    let rect = *content_rect_arc.lock();
                                    let bounds = *capture_bounds_arc.lock();
                                    let vdesk = current_virtual_desktop_bounds();
                                    kbm_injector.inject_mouse(session_id, allow_m, ms.kind, rect, bounds, vdesk);
                                }
                                AppMessage::Control(ControlMessage::RequestKeyframe) => {
                                    if last_pli_handled.elapsed() >= Duration::from_millis(250) {
                                        last_pli_handled = Instant::now();
                                        force_idr.store(true, Ordering::Relaxed);
                                    }
                                }
                                AppMessage::TelemetryReport(rep) => {
                                    if let Some(st) = peer_stats.get_mut(&session_id) {
                                        st.video_loss_pct = rep.loss_pct.clamp(0.0, 100.0);
                                        if rep.path_kind == NetPathKind::Relay
                                            && st.path_kind != Some(NetPathKind::Relay)
                                        {
                                            st.path_kind = Some(NetPathKind::Relay);
                                            net.set_peer_path_kind(session_id, NetPathKind::Relay);
                                            publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                                        }
                                    }
                                    sync_peer_network_policy(&peer_stats, &mut aimd, base_max_kbps, &bitrate_arc, &net, &worst_loss_tenths, &has_non_lan_peer);
                                    if config.enable_aimd {
                                        let worst_rtt = peer_stats.values().map(|s| s.rtt_ms).fold(0.0f32, f32::max);
                                        let worst_loss = peer_stats
                                            .values()
                                            .map(|s| s.loss_pct.max(s.video_loss_pct))
                                            .fold(0.0f32, f32::max);
                                        if let Some(next_kbps) = aimd.update(Instant::now(), worst_rtt, worst_loss) {
                                            bitrate_arc.store(next_kbps, Ordering::Relaxed);
                                            net.set_pacing_bitrate_kbps(next_kbps);
                                        }
                                    }
                                }
                                AppMessage::Control(ControlMessage::Leave) => {
                                    kbm_injector.zero_session(session_id);
                                    if let Some(seat) = seat_mgr.disconnect_guest(session_id, false, Instant::now())
                                        && let Some(ref mut pm) = pads {
                                            pm.detach_seat(seat);
                                        }
                                    peer_stats.remove(&session_id);
                                    sync_peer_network_policy(&peer_stats, &mut aimd, base_max_kbps, &bitrate_arc, &net, &worst_loss_tenths, &has_non_lan_peer);
                                    net.disconnect_peer(session_id, "left cleanly");
                                    publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                                }
                                _ => {}
                            }
                        }
                        HostNetEvent::PeerStats { session_id, rtt_ms, jitter_ms, loss_pct, path_kind } => {
                            if let Some(st) = peer_stats.get_mut(&session_id) {
                                st.rtt_ms = rtt_ms;
                                st.jitter_ms = jitter_ms;
                                st.loss_pct = loss_pct;
                                if st.path_kind != Some(NetPathKind::Relay) {
                                    st.path_kind = Some(path_kind);
                                }
                            }
                            sync_peer_network_policy(&peer_stats, &mut aimd, base_max_kbps, &bitrate_arc, &net, &worst_loss_tenths, &has_non_lan_peer);
                            if config.enable_aimd {
                                let worst_rtt = peer_stats.values().map(|s| s.rtt_ms).fold(0.0f32, f32::max);
                                let worst_loss = peer_stats
                                    .values()
                                    .map(|s| s.loss_pct.max(s.video_loss_pct))
                                    .fold(0.0f32, f32::max);
                                if let Some(next_kbps) = aimd.update(Instant::now(), worst_rtt, worst_loss) {
                                    bitrate_arc.store(next_kbps, Ordering::Relaxed);
                                    net.set_pacing_bitrate_kbps(next_kbps);
                                }
                            }
                        }
                        HostNetEvent::PeerDisconnected { session_id, reason: _ } => {
                            kbm_injector.zero_session(session_id);
                            if let Some(seat) = seat_mgr.disconnect_guest(session_id, true, Instant::now())
                                && let Some(ref mut pm) = pads {
                                    pm.zero_seat(seat);
                                    pm.detach_seat(seat);
                                }
                            peer_stats.remove(&session_id);
                            sync_peer_network_policy(&peer_stats, &mut aimd, base_max_kbps, &bitrate_arc, &net, &worst_loss_tenths, &has_non_lan_peer);
                            publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                        }
                    }
                }

                _ = poll_tick.tick() => {
                    while let Ok(rumble) = rumble_rx.try_recv() {
                        if let Some(sid) = seat_mgr.session_for_seat(rumble.seat) {
                            net.send_to_peer(sid, AppMessage::Control(ControlMessage::Rumble {
                                seat: rumble.seat,
                                large_motor: rumble.large_motor,
                                small_motor: rumble.small_motor,
                            }));
                        }
                    }
                    if panic_rx.try_recv().is_ok() {
                        revoke_all_kbm_and_notify(&mut seat_mgr, &mut kbm_injector, &net, &ui_tx);
                        publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                    }
                    if let Some(ref mut cap) = audio_capturer {
                        while let Ok(aev) = cap.receiver().try_recv() {
                            match aev {
                                AudioCaptureEvent::OpusPacket(pkt) => {
                                    if !audio_muted_flag.load(Ordering::Relaxed) {
                                        audio_seq = audio_seq.wrapping_add(1);
                                        let piggy = if config.enable_fec { prev_opus.clone() } else { None };
                                        prev_opus = Some(pkt.clone());
                                        net.broadcast_media(&[AppMessage::AudioFrame(AudioFramePacket {
                                            seq: audio_seq,
                                            timestamp_us: remoaster_net::mux::now_micros(),
                                            opus_payload: pkt,
                                            prev_opus_payload: piggy,
                                        })]);
                                    }
                                }
                                AudioCaptureEvent::ProcessExited(_pid) => {
                                    audio_muted_flag.store(true, Ordering::Relaxed);
                                    {
                                        let mut st = latest_status_bg.lock();
                                        st.audio_muted = true;
                                        st.audio_mute_reason = AudioMuteReason::ProcessExited;
                                    }
                                    net.broadcast_media(&[AppMessage::Control(ControlMessage::AudioStatus {
                                        muted: true,
                                        reason: AudioMuteReason::ProcessExited,
                                    })]);
                                    let _ = ui_tx.send(SessionEvent::Alert(
                                        "目标游戏进程已退出，音频已自动静音以防回声泄露，请重新绑定游戏进程或切换回系统音频。".into(),
                                    ));
                                    publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                                }
                                AudioCaptureEvent::Error(err) => {
                                    let _ = ui_tx.send(SessionEvent::Alert(format!("音频采集提示：{err}")));
                                }
                            }
                        }
                    }
                }

                _ = status_tick.tick() => {
                    publish_host_status(&latest_status_bg, &seat_mgr, &peer_stats, &ui_tx, &beacon_tx, &config, &net, &bitrate_arc, &measured_fps_arc, &encoder_info_arc);
                }
            }
        }

        // Clean shutdown with guaranteed Zero-Out and prompt UDP port release
        stop_media.store(true, Ordering::Relaxed);
        kbm_injector.zero_all();
        if let Some(ref mut pm) = pads {
            for s in SeatId::ALL {
                pm.zero_seat(s);
            }
            pm.detach_all();
        }
        panic_hotkey.stop();
        if let Some(mut ac) = audio_capturer.take() {
            ac.stop();
        }
        if let Some(tx) = beacon_stop.take() {
            let _ = tx.send(());
        }
        if let Some(h) = video_handle.take() {
            let _ = h.join();
        }
        net.shutdown();
        drop(net);
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            while net_rx.recv().await.is_some() {}
        })
        .await;

        let stopped_snap = {
            let mut st = latest_status_bg.lock();
            st.running = false;
            st.fps = 0.0;
            st.seats = build_seat_snapshots(&SeatManager::new(config.host_occupies_p1), &HashMap::new());
            st.clone()
        };
        let _ = ui_tx.send(SessionEvent::HostUpdated(stopped_snap));

        if let Some(reply) = stop_reply {
            let _ = reply.send(());
        }
    });

    Ok(handle)
}

fn revoke_all_kbm_and_notify(
    seat_mgr: &mut SeatManager,
    kbm_injector: &mut HostKbmInjector,
    net: &HostNetHandle,
    ui_tx: &mpsc::UnboundedSender<SessionEvent>,
) {
    let changed = seat_mgr.revoke_all_kbm();
    kbm_injector.zero_all();
    for sid in changed {
        let seat = seat_mgr.guest_seat(sid);
        net.send_to_peer(
            sid,
            AppMessage::Control(ControlMessage::PermissionUpdate {
                seat,
                allow_keyboard: false,
                allow_mouse: false,
            }),
        );
    }
    let _ = ui_tx.send(SessionEvent::PanicRevoked);
}

#[allow(clippy::too_many_arguments)]
fn publish_host_status(
    latest_status: &Arc<Mutex<HostStatusSnapshot>>,
    seat_mgr: &SeatManager,
    peer_stats: &HashMap<SessionId, PeerTelemetryState>,
    ui_tx: &mpsc::UnboundedSender<SessionEvent>,
    beacon_tx: &watch::Sender<Option<LanBeacon>>,
    config: &HostConfig,
    net: &HostNetHandle,
    bitrate_arc: &Arc<AtomicU32>,
    measured_fps: &Arc<Mutex<f32>>,
    encoder_info: &Arc<Mutex<Option<EncoderInfo>>>,
) {
    let seats = build_seat_snapshots(seat_mgr, peer_stats);
    let occupied = seats
        .iter()
        .filter(|s| s.occupied_by_host || s.guest_session_id.is_some())
        .count() as u8;

    let mut st = latest_status.lock();
    st.seats = seats;
    st.current_bitrate_kbps = bitrate_arc.load(Ordering::Relaxed);
    st.fps = *measured_fps.lock();
    st.encoder = encoder_info.lock().clone();
    let snap = st.clone();
    drop(st);

    let _ = beacon_tx.send(Some(LanBeacon {
        room_name: config.room_name.clone(),
        host_name: std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Host".into()),
        stream_port: net.local_v4_port(),
        requires_pin: config.pin.as_ref().is_some_and(|p| !p.trim().is_empty()),
        pubkey_fingerprint: net.pubkey_fingerprint(),
        occupied_seats: occupied,
        max_seats: MAX_SEATS as u8,
    }));
    let _ = ui_tx.send(SessionEvent::HostUpdated(snap));
}

const RELAY_BITRATE_CAP_KBPS: u32 = 3_200;

fn sync_peer_network_policy(
    peer_stats: &HashMap<SessionId, PeerTelemetryState>,
    aimd: &mut AimdController,
    base_max_kbps: u32,
    bitrate_arc: &Arc<AtomicU32>,
    net: &HostNetHandle,
    worst_loss_tenths: &Arc<AtomicU32>,
    has_non_lan_peer: &Arc<AtomicBool>,
) {
    let any_relay = peer_stats
        .values()
        .any(|s| s.path_kind == Some(NetPathKind::Relay));
    let any_non_lan = peer_stats
        .values()
        .any(|s| matches!(s.path_kind, Some(NetPathKind::StunPunched | NetPathKind::DirectIpv4 | NetPathKind::DirectIpv6 | NetPathKind::Relay)));
    has_non_lan_peer.store(any_non_lan, Ordering::Relaxed);

    let worst_loss = peer_stats
        .values()
        .map(|s| s.loss_pct.max(s.video_loss_pct))
        .fold(0.0f32, f32::max);
    worst_loss_tenths.store((worst_loss * 10.0).round().clamp(0.0, 1000.0) as u32, Ordering::Relaxed);

    let effective_max = if any_relay {
        base_max_kbps.min(RELAY_BITRATE_CAP_KBPS)
    } else {
        base_max_kbps
    };
    aimd.set_max_kbps(effective_max);
    let next = aimd.current_kbps();
    if bitrate_arc.load(Ordering::Relaxed) > effective_max {
        bitrate_arc.store(next, Ordering::Relaxed);
        net.set_pacing_bitrate_kbps(next);
    }
}

fn build_seat_snapshots(
    seat_mgr: &SeatManager,
    peer_stats: &HashMap<SessionId, PeerTelemetryState>,
) -> Vec<SeatSnapshot> {
    seat_mgr
        .snapshot()
        .into_iter()
        .map(|s| {
            let stats = s.guest_session_id.and_then(|sid| peer_stats.get(&sid));
            SeatSnapshot {
                seat: s.seat,
                occupied_by_host: s.occupied_by_host,
                guest_session_id: s.guest_session_id,
                guest_nickname: s.guest_nickname,
                allow_keyboard: s.allow_keyboard,
                allow_mouse: s.allow_mouse,
                rtt_ms: stats.map_or(0.0, |p| p.rtt_ms),
                jitter_ms: stats.map_or(0.0, |p| p.jitter_ms),
                loss_pct: stats.map_or(0.0, |p| p.loss_pct.max(p.video_loss_pct)),
                path_kind: stats.and_then(|p| p.path_kind),
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn run_host_video_loop(
    cap_cfg: CaptureSourceConfig,
    dst_w: u32,
    dst_h: u32,
    fps: u32,
    enable_fec: bool,
    stop: Arc<AtomicBool>,
    force_idr: Arc<AtomicBool>,
    bitrate_arc: Arc<AtomicU32>,
    worst_loss_tenths: Arc<AtomicU32>,
    has_non_lan_peer: Arc<AtomicBool>,
    content_rect_arc: Arc<Mutex<NormalizedRect>>,
    capture_bounds_arc: Arc<Mutex<CaptureBounds>>,
    encoder_info_arc: Arc<Mutex<Option<EncoderInfo>>>,
    measured_fps_arc: Arc<Mutex<f32>>,
    ui_tx: mpsc::UnboundedSender<SessionEvent>,
    init_tx: std::sync::mpsc::SyncSender<Result<EncoderInfo, remoaster_media::MediaError>>,
    video_start_rx: std::sync::mpsc::Receiver<(HostNetHandle, mpsc::UnboundedSender<HostCmd>)>,
) {
    let mode = match cap_cfg {
        CaptureSourceConfig::Monitor { monitor_index } => {
            VideoCaptureMode::Monitor { monitor_index }
        }
        CaptureSourceConfig::Window { hwnd, .. } => VideoCaptureMode::Window { hwnd },
        CaptureSourceConfig::HeadlessSynthetic => VideoCaptureMode::Synthetic,
    };

    let init_kbps = bitrate_arc.load(Ordering::Relaxed);
    let mut pipeline = match HostVideoPipeline::new(mode, dst_w, dst_h, fps, init_kbps) {
        Ok(p) => p,
        Err(e) => {
            let _ = ui_tx.send(SessionEvent::Error(format!("视频采集/编码初始化失败: {e}")));
            let _ = init_tx.send(Err(e));
            return;
        }
    };

    let enc_info = pipeline.encoder_info().clone();
    *encoder_info_arc.lock() = Some(enc_info.clone());
    let _ = init_tx.send(Ok(enc_info));

    let Ok((net, host_cmd_tx)) = video_start_rx.recv() else {
        return;
    };

    let _timer_guard = HighResTimerGuard::activate_1ms();
    let mut last_bitrate = init_kbps;
    let mut frame_id: u32 = 1;
    let frame_period = Duration::from_nanos(1_000_000_000 / (fps.max(1) as u64));
    let mut next_frame_deadline = Instant::now() + frame_period;
    let mut last_encode_time = Instant::now();
    let mut fps_counter = 0u32;
    let mut fps_window_start = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        let cur_kbps = bitrate_arc.load(Ordering::Relaxed);
        if cur_kbps != last_bitrate {
            pipeline.set_bitrate_kbps(cur_kbps);
            last_bitrate = cur_kbps;
        }

        let idr = force_idr.swap(false, Ordering::Relaxed);
        let heartbeat_due = last_encode_time.elapsed() >= Duration::from_millis(500);

        match pipeline.step_encode(idr, heartbeat_due) {
            Ok(Some(enc_frame)) => {
                *content_rect_arc.lock() = pipeline.content_rect;
                let (bl, bt, bw, bh) = pipeline.capture_bounds;
                *capture_bounds_arc.lock() = CaptureBounds {
                    left: bl,
                    top: bt,
                    width: bw,
                    height: bh,
                };

                let loss_pct = worst_loss_tenths.load(Ordering::Relaxed) as f32 / 10.0;
                let non_lan = has_non_lan_peer.load(Ordering::Relaxed);
                let fec_group = if !enable_fec {
                    0
                } else if enc_frame.is_keyframe {
                    if loss_pct >= 3.0 { 3 } else { 4 }
                } else if loss_pct >= 5.0 {
                    3
                } else if loss_pct >= 2.0 {
                    4
                } else if loss_pct >= 0.5 {
                    6
                } else if non_lan {
                    8
                } else {
                    0
                };
                let (slices, fecs) = slice_video_frame(
                    frame_id,
                    VideoCodec::H264,
                    enc_frame.is_keyframe,
                    remoaster_net::mux::now_micros(),
                    &enc_frame.data,
                    MAX_VIDEO_SLICE_BYTES,
                    fec_group,
                );
                frame_id = frame_id.wrapping_add(1).max(1);
                let mut msgs = Vec::with_capacity(slices.len() + fecs.len());
                for s in slices {
                    msgs.push(AppMessage::VideoSlice(s));
                }
                for f in fecs {
                    msgs.push(AppMessage::VideoFec(f));
                }
                net.broadcast_media(&msgs);
                last_encode_time = Instant::now();
                fps_counter += 1;
            }
            Ok(None) => {}
            Err(remoaster_media::MediaError::CaptureNotFound(msg)) => {
                let _ = host_cmd_tx.send(HostCmd::VideoFailed(format!(
                    "视频采集目标已失效，房间已自动停止：{msg}"
                )));
                break;
            }
            Err(e) => {
                let _ = ui_tx.send(SessionEvent::Alert(format!("视频编码帧异常: {e}")));
            }
        }

        if fps_window_start.elapsed() >= Duration::from_secs(1) {
            let secs = fps_window_start.elapsed().as_secs_f32().max(0.1);
            *measured_fps_arc.lock() = fps_counter as f32 / secs;
            fps_counter = 0;
            fps_window_start = Instant::now();
        }

        let now = Instant::now();
        if now < next_frame_deadline {
            let rem = next_frame_deadline - now;
            if rem > Duration::from_millis(2) {
                std::thread::sleep(rem - Duration::from_millis(1));
            }
            while !stop.load(Ordering::Relaxed) && Instant::now() < next_frame_deadline {
                std::thread::yield_now();
            }
        }
        next_frame_deadline += frame_period;
        let after = Instant::now();
        if after > next_frame_deadline + frame_period * 2 {
            next_frame_deadline = after + frame_period;
        }
    }
}
