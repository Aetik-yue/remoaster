use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Sender, bounded};
use parking_lot::Mutex;
use remoaster_input::{
    KeyboardGamepadMap, KeyboardGamepadMapper, poll_xinput_gamepad, set_xinput_rumble,
};
use remoaster_media::{
    AudioPlayer, HighResTimerGuard, HudStats, MediaGuestPlayer, MfH264Decoder, PlayerWindowEvent,
};
use remoaster_net::{
    GuestNetEvent, GuestNetHandle, PeerKeypair, PreparedStunJoin, connect_guest_direct,
    connect_guest_direct_with_options, connect_guest_with_prepared, prepare_stun_join,
    prepare_stun_join_with_keypair,
};
use remoaster_proto::{
    AppMessage, AssembledFrame, AudioMuteReason, ControlMessage, FrameReassembler, GamepadPacket,
    GamepadState, KeyEvent, KeyboardPacket, MouseEventKind, MousePacket, NetPathKind,
    PeerTelemetry, SeatId,
};
use tokio::sync::{mpsc, oneshot};

use crate::types::{GuestJoinConfig, GuestStatusSnapshot, SessionError, SessionEvent, StunJoinPrepResult};

enum GuestCmd {
    SetKeyboardGamepad {
        enabled: bool,
        map: Option<KeyboardGamepadMap>,
    },
    SetXInputIndex(Option<u32>),
    SetPointerLock(bool),
    SendTestGamepad(GamepadState),
    SendTestKeys(Vec<KeyEvent>),
    Disconnect(oneshot::Sender<()>),
}

#[derive(Clone)]
pub struct GuestSessionHandle {
    cmd_tx: mpsc::UnboundedSender<GuestCmd>,
    latest_status: Arc<Mutex<GuestStatusSnapshot>>,
    frames_received: Arc<AtomicU32>,
    audio_received: Arc<AtomicU32>,
}

impl GuestSessionHandle {
    pub fn snapshot(&self) -> GuestStatusSnapshot {
        self.latest_status.lock().clone()
    }

    pub fn frames_received(&self) -> u32 {
        self.frames_received.load(Ordering::Relaxed)
    }

    pub fn audio_received(&self) -> u32 {
        self.audio_received.load(Ordering::Relaxed)
    }

    pub fn set_keyboard_gamepad(&self, enabled: bool, map: Option<KeyboardGamepadMap>) {
        let _ = self
            .cmd_tx
            .send(GuestCmd::SetKeyboardGamepad { enabled, map });
    }

    pub fn set_xinput_index(&self, idx: Option<u32>) {
        let _ = self.cmd_tx.send(GuestCmd::SetXInputIndex(idx));
    }

    pub fn set_pointer_lock(&self, locked: bool) {
        let _ = self.cmd_tx.send(GuestCmd::SetPointerLock(locked));
    }

    pub fn send_test_gamepad(&self, state: GamepadState) {
        let _ = self.cmd_tx.send(GuestCmd::SendTestGamepad(state));
    }

    pub fn send_test_keys(&self, events: Vec<KeyEvent>) {
        let _ = self.cmd_tx.send(GuestCmd::SendTestKeys(events));
    }

    pub async fn disconnect(&self) {
        let (tx, rx) = oneshot::channel();
        if self.cmd_tx.send(GuestCmd::Disconnect(tx)).is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(4), rx).await;
        }
    }
}

pub async fn prepare_guest_stun_join(
    host_token: &str,
    stun_servers: &[String],
) -> Result<(PreparedStunJoin, StunJoinPrepResult), SessionError> {
    let prep = prepare_stun_join(host_token, stun_servers).await?;
    let summary = StunJoinPrepResult {
        answer_token: prep.answer_token.clone(),
        host_nat_type: prep.host_token.nat_type,
        guest_nat_type: prep.guest_nat_type,
        both_symmetric_warning: prep.both_symmetric_warning,
        requires_pin: prep.host_token.requires_pin,
    };
    Ok((prep, summary))
}

pub async fn prepare_guest_stun_join_with_keypair(
    host_token: &str,
    stun_servers: &[String],
    keypair: PeerKeypair,
) -> Result<(PreparedStunJoin, StunJoinPrepResult), SessionError> {
    let prep = prepare_stun_join_with_keypair(host_token, stun_servers, Some(keypair)).await?;
    let summary = StunJoinPrepResult {
        answer_token: prep.answer_token.clone(),
        host_nat_type: prep.host_token.nat_type,
        guest_nat_type: prep.guest_nat_type,
        both_symmetric_warning: prep.both_symmetric_warning,
        requires_pin: prep.host_token.requires_pin,
    };
    Ok((prep, summary))
}

pub async fn start_guest_direct(
    target_addrs: Vec<std::net::SocketAddr>,
    config: GuestJoinConfig,
    ui_tx: mpsc::UnboundedSender<SessionEvent>,
) -> Result<GuestSessionHandle, SessionError> {
    let (net, net_rx) = connect_guest_direct(
        target_addrs,
        config.nickname.clone(),
        config.pin.clone(),
        Duration::from_secs(5),
    )
    .await?;
    spawn_guest_session(net, net_rx, config, ui_tx)
}

pub async fn start_guest_direct_with_keypair(
    target_addrs: Vec<std::net::SocketAddr>,
    config: GuestJoinConfig,
    ui_tx: mpsc::UnboundedSender<SessionEvent>,
    keypair: PeerKeypair,
) -> Result<GuestSessionHandle, SessionError> {
    start_guest_direct_with_options(target_addrs, config, ui_tx, keypair, None, None, Duration::from_secs(5)).await
}

pub async fn start_guest_direct_with_options(
    target_addrs: Vec<std::net::SocketAddr>,
    config: GuestJoinConfig,
    ui_tx: mpsc::UnboundedSender<SessionEvent>,
    keypair: PeerKeypair,
    expected_host_pubkey: Option<[u8; 32]>,
    path_kind_override: Option<NetPathKind>,
    timeout: Duration,
) -> Result<GuestSessionHandle, SessionError> {
    let (net, net_rx) = connect_guest_direct_with_options(
        target_addrs,
        config.nickname.clone(),
        config.pin.clone(),
        timeout,
        keypair,
        expected_host_pubkey,
        path_kind_override,
    )
    .await?;
    spawn_guest_session(net, net_rx, config, ui_tx)
}

pub async fn start_guest_with_prepared(
    prepared: PreparedStunJoin,
    config: GuestJoinConfig,
    ui_tx: mpsc::UnboundedSender<SessionEvent>,
) -> Result<GuestSessionHandle, SessionError> {
    let (net, net_rx) = connect_guest_with_prepared(
        prepared,
        config.nickname.clone(),
        config.pin.clone(),
        Duration::from_secs(25),
    )
    .await?;
    spawn_guest_session(net, net_rx, config, ui_tx)
}

fn spawn_guest_session(
    net: GuestNetHandle,
    mut net_rx: mpsc::UnboundedReceiver<GuestNetEvent>,
    config: GuestJoinConfig,
    ui_tx: mpsc::UnboundedSender<SessionEvent>,
) -> Result<GuestSessionHandle, SessionError> {
    let init_status = GuestStatusSnapshot {
        connected: true,
        room_name: "连接中...".into(),
        seat: None,
        allow_keyboard: false,
        allow_mouse: false,
        pointer_locked: false,
        keyboard_gamepad_enabled: config.keyboard_gamepad_enabled,
        path_kind: Some(net.path_kind()),
        rtt_ms: 0.0,
        jitter_ms: 0.0,
        loss_pct: 0.0,
        decode_ms: 0.0,
        fps: 0.0,
        audio_muted: false,
        audio_mute_reason: AudioMuteReason::Active,
        encoder_backend: String::new(),
    };
    let latest_status = Arc::new(Mutex::new(init_status.clone()));
    let _ = ui_tx.send(SessionEvent::GuestUpdated(init_status));

    let frames_received = Arc::new(AtomicU32::new(0));
    let audio_received = Arc::new(AtomicU32::new(0));

    let (player_opt, mut frame_tx_opt, audio_player_opt, decode_stop, decode_exited, decode_thread) =
        if !config.headless {
            let player = Arc::new(Mutex::new(MediaGuestPlayer::launch(
                "Remoaster 播放窗口".into(),
                1280,
                720,
            )?));
            let (dev, ctx) = {
                let p = player.lock();
                (p.d3d11_device(), p.d3d11_context())
            };
            let mut decoder = MfH264Decoder::probe_and_create(dev, ctx, 1280, 720)?;
            let audio_player = AudioPlayer::start().ok();
            let (ftx, frx) = bounded::<AssembledFrame>(16);
            let stop_dec = Arc::new(AtomicBool::new(false));
            let dec_exited = Arc::new(AtomicBool::new(false));
            decoder.set_cancel_flag(Arc::clone(&stop_dec));

            let player_dec = Arc::clone(&player);
            let status_dec = Arc::clone(&latest_status);
            let stop_dec_bg = Arc::clone(&stop_dec);
            let dec_exited_bg = Arc::clone(&dec_exited);

            let th = std::thread::spawn(move || {
                struct ExitGuard(Arc<AtomicBool>);
                impl Drop for ExitGuard {
                    fn drop(&mut self) {
                        self.0.store(true, Ordering::Release);
                    }
                }
                let _exit_guard = ExitGuard(dec_exited_bg);

                let mut frames_in_sec = 0u32;
                let mut fps_start = Instant::now();
                let mut pending: VecDeque<AssembledFrame> = VecDeque::with_capacity(16);
                while !stop_dec_bg.load(Ordering::Acquire) {
                    if pending.is_empty() {
                        match frx.recv_timeout(Duration::from_millis(20)) {
                            Ok(frame) => pending.push_back(frame),
                            Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                        }
                    }

                    // Drain queued frames: only jump forward if a newer IDR keyframe exists,
                    // never drop intermediate P-frames (which corrupts H.264 reference pictures).
                    while let Ok(newer) = frx.try_recv() {
                        pending.push_back(newer);
                    }
                    if let Some(last_idr_pos) = pending.iter().rposition(|f| f.is_keyframe) {
                        pending.drain(0..last_idr_pos);
                    }

                    let mut latest_decoded = None;
                    while !stop_dec_bg.load(Ordering::Acquire)
                        && let Some(frame) = pending.pop_front()
                    {
                        let t0 = Instant::now();
                        if let Ok(Some(decoded)) = decoder.decode_frame(&frame.data) {
                            let dec_ms = t0.elapsed().as_secs_f32() * 1000.0;
                            frames_in_sec += 1;
                            {
                                let mut st = status_dec.lock();
                                st.decode_ms = st.decode_ms * 0.7 + dec_ms * 0.3;
                                if fps_start.elapsed() >= Duration::from_secs(1) {
                                    st.fps = frames_in_sec as f32
                                        / fps_start.elapsed().as_secs_f32().max(0.1);
                                    frames_in_sec = 0;
                                    fps_start = Instant::now();
                                }
                            }
                            latest_decoded = Some(decoded);
                        }
                        if stop_dec_bg.load(Ordering::Acquire) {
                            break;
                        }
                        while let Ok(newer) = frx.try_recv() {
                            pending.push_back(newer);
                        }
                        if let Some(last_idr_pos) = pending.iter().rposition(|f| f.is_keyframe) {
                            pending.drain(0..last_idr_pos);
                        }
                    }

                    if !stop_dec_bg.load(Ordering::Acquire)
                        && let Some(decoded) = latest_decoded
                    {
                        let hud = build_hud_stats(&status_dec.lock());
                        let p = player_dec.lock();
                        p.update_hud(hud);
                        p.present_frame(decoded);
                    }
                }
            });

            (
                Some(player),
                Some(ftx),
                audio_player,
                Some(stop_dec),
                Some(dec_exited),
                Some(th),
            )
        } else {
            (None, None, None, None, None, None)
        };

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<GuestCmd>();
    let latest_bg = Arc::clone(&latest_status);
    let frames_bg = Arc::clone(&frames_received);
    let audio_bg = Arc::clone(&audio_received);

    let handle = GuestSessionHandle {
        cmd_tx,
        latest_status,
        frames_received,
        audio_received,
    };

    tokio::spawn(async move {
        let _timer_guard = HighResTimerGuard::activate_1ms();
        let mut reassembler = FrameReassembler::new(8);
        let mut last_pli = Instant::now() - Duration::from_secs(1);
        let mut awaiting_keyframe = true;
        let mut last_submitted_frame_id: Option<u32> = None;
        let mut last_audio_seq: Option<u32> = None;
        let mut win_received_slices: u32 = 0;
        let mut win_dropped_slices: u32 = 0;
        let mut win_fec_recovered: u32 = 0;
        let mut last_telemetry_sent = Instant::now() - Duration::from_millis(500);
        let mut xinput_idx = config.selected_xinput_index;
        let mut kbm_gamepad_on = config.keyboard_gamepad_enabled;
        let mut mapper = KeyboardGamepadMapper::new(config.keymap.clone());
        let mut window_focused = true;

        let mut gp_seq: u32 = 1;
        let mut kb_seq: u32 = 1;
        let mut ms_seq: u32 = 1;
        let mut last_gp_state = GamepadState::zeroed();
        let mut prev_gp_state: Option<GamepadState> = None;
        let mut last_gp_keepalive = Instant::now();
        let mut last_abs_mouse_sent = Instant::now();

        let mut input_tick = tokio::time::interval(Duration::from_millis(4));
        let mut audio_player = audio_player_opt;
        let mut disconnect_reply: Option<oneshot::Sender<()>> = None;

        loop {
            tokio::select! {
                biased;
                cmd_opt = cmd_rx.recv() => {
                    let Some(cmd) = cmd_opt else {
                        net.disconnect().await;
                        break;
                    };
                    match cmd {
                        GuestCmd::SetKeyboardGamepad { enabled, map } => {
                            let was_enabled = kbm_gamepad_on;
                            kbm_gamepad_on = enabled;
                            if let Some(m) = map {
                                mapper.set_map(m);
                            } else {
                                mapper.reset();
                            }
                            if was_enabled && !enabled {
                                let zero = GamepadState::zeroed();
                                gp_seq = gp_seq.wrapping_add(1);
                                net.send(AppMessage::GamepadInput(GamepadPacket {
                                    seq: gp_seq,
                                    state: zero,
                                    prev_state: Some(last_gp_state),
                                }));
                                last_gp_state = zero;
                            }
                            latest_bg.lock().keyboard_gamepad_enabled = enabled;
                            let _ = ui_tx.send(SessionEvent::GuestUpdated(latest_bg.lock().clone()));
                        }
                        GuestCmd::SetXInputIndex(idx) => {
                            xinput_idx = idx;
                        }
                        GuestCmd::SetPointerLock(locked) => {
                            latest_bg.lock().pointer_locked = locked;
                            if let Some(ref p) = player_opt {
                                p.lock().set_pointer_lock(locked);
                            }
                        }
                        GuestCmd::SendTestGamepad(state) => {
                            gp_seq = gp_seq.wrapping_add(1);
                            net.send(AppMessage::GamepadInput(GamepadPacket {
                                seq: gp_seq,
                                state,
                                prev_state: Some(last_gp_state),
                            }));
                            last_gp_state = state;
                        }
                        GuestCmd::SendTestKeys(events) => {
                            kb_seq = kb_seq.wrapping_add(1);
                            net.send(AppMessage::KeyboardInput(KeyboardPacket {
                                seq: kb_seq,
                                events,
                            }));
                        }
                        GuestCmd::Disconnect(reply) => {
                            net.disconnect().await;
                            disconnect_reply = Some(reply);
                            break;
                        }
                    }
                }

                ev_opt = net_rx.recv() => {
                    let Some(ev) = ev_opt else {
                        break;
                    };
                    match ev {
                        GuestNetEvent::Connected { room_name, path_kind, .. } => {
                            let mut st = latest_bg.lock();
                            st.connected = true;
                            st.room_name = room_name;
                            st.path_kind = Some(path_kind);
                            let snap = st.clone();
                            drop(st);
                            if path_kind == NetPathKind::Relay {
                                net.send(AppMessage::TelemetryReport(PeerTelemetry {
                                    rtt_ms: 0.0,
                                    jitter_ms: 0.0,
                                    loss_pct: 0.0,
                                    decode_ms: 0.0,
                                    encode_ms: 0.0,
                                    fps: 0.0,
                                    kbps: 0,
                                    path_kind,
                                }));
                            }
                            let _ = ui_tx.send(SessionEvent::GuestUpdated(snap));
                        }
                        GuestNetEvent::Stats { rtt_ms, jitter_ms, loss_pct, path_kind } => {
                            let mut st = latest_bg.lock();
                            st.rtt_ms = rtt_ms;
                            st.jitter_ms = jitter_ms;
                            let total_video = win_received_slices
                                .saturating_add(win_dropped_slices)
                                .saturating_add(win_fec_recovered);
                            let video_loss_pct = if total_video >= 8 {
                                ((win_dropped_slices.saturating_add(win_fec_recovered) as f32)
                                    / (total_video as f32))
                                    * 100.0
                            } else {
                                0.0
                            }
                            .clamp(0.0, 100.0);
                            st.loss_pct = loss_pct.max(video_loss_pct);
                            st.path_kind = Some(path_kind);
                            let snap = st.clone();
                            drop(st);
                            if last_telemetry_sent.elapsed() >= Duration::from_millis(450) {
                                last_telemetry_sent = Instant::now();
                                win_received_slices = 0;
                                win_dropped_slices = 0;
                                win_fec_recovered = 0;
                                net.send(AppMessage::TelemetryReport(PeerTelemetry {
                                    rtt_ms: snap.rtt_ms,
                                    jitter_ms: snap.jitter_ms,
                                    loss_pct: snap.loss_pct,
                                    decode_ms: snap.decode_ms,
                                    encode_ms: 0.0,
                                    fps: snap.fps,
                                    kbps: 0,
                                    path_kind,
                                }));
                            }
                            if let Some(ref p) = player_opt {
                                p.lock().update_hud(build_hud_stats(&snap));
                            }
                            let _ = ui_tx.send(SessionEvent::GuestUpdated(snap));
                        }
                        GuestNetEvent::Message(msg) => {
                            match msg {
                                AppMessage::VideoSlice(slice) => {
                                    win_received_slices = win_received_slices.saturating_add(1);
                                    let out = reassembler.push_slice(slice);
                                    win_dropped_slices = win_dropped_slices.saturating_add(out.dropped_slices);
                                    win_fec_recovered = win_fec_recovered.saturating_add(out.fec_recovered_slices);
                                    handle_reassembled(
                                        out,
                                        &frames_bg,
                                        &frame_tx_opt,
                                        &mut last_pli,
                                        &mut awaiting_keyframe,
                                        &mut last_submitted_frame_id,
                                        &net,
                                    );
                                }
                                AppMessage::VideoFec(fec) => {
                                    let out = reassembler.push_fec(fec);
                                    win_dropped_slices = win_dropped_slices.saturating_add(out.dropped_slices);
                                    win_fec_recovered = win_fec_recovered.saturating_add(out.fec_recovered_slices);
                                    handle_reassembled(
                                        out,
                                        &frames_bg,
                                        &frame_tx_opt,
                                        &mut last_pli,
                                        &mut awaiting_keyframe,
                                        &mut last_submitted_frame_id,
                                        &net,
                                    );
                                }
                                AppMessage::AudioFrame(af) => {
                                    audio_bg.fetch_add(1, Ordering::Relaxed);
                                    if let Some(ref ap) = audio_player {
                                        if let Some(prev_seq) = last_audio_seq {
                                            let gap = af.seq.wrapping_sub(prev_seq);
                                            if gap == 2 {
                                                if let Some(ref piggy) = af.prev_opus_payload {
                                                    ap.push_opus_packet(piggy);
                                                } else {
                                                    ap.push_plc_10ms();
                                                }
                                            } else if (3..=4).contains(&gap) {
                                                let plc_frames = (gap - 1).min(2);
                                                for _ in 0..plc_frames {
                                                    ap.push_plc_10ms();
                                                }
                                            }
                                        }
                                        last_audio_seq = Some(af.seq);
                                        ap.push_opus_packet(&af.opus_payload);
                                    }
                                }
                                AppMessage::Control(ctrl) => {
                                    match ctrl {
                                        ControlMessage::AssignSeat {
                                            seat,
                                            allow_keyboard,
                                            allow_mouse,
                                            encoder_backend,
                                            ..
                                        } => {
                                            let mut st = latest_bg.lock();
                                            st.seat = seat;
                                            st.allow_keyboard = allow_keyboard;
                                            st.allow_mouse = allow_mouse;
                                            st.encoder_backend = encoder_backend;
                                            let snap = st.clone();
                                            drop(st);
                                            if let Some(ref p) = player_opt {
                                                p.lock().update_hud(build_hud_stats(&snap));
                                            }
                                            let _ = ui_tx.send(SessionEvent::GuestUpdated(snap));
                                        }
                                        ControlMessage::PermissionUpdate {
                                            seat,
                                            allow_keyboard,
                                            allow_mouse,
                                        } => {
                                            let mut st = latest_bg.lock();
                                            if seat.is_some() {
                                                st.seat = seat;
                                            }
                                            st.allow_keyboard = allow_keyboard;
                                            st.allow_mouse = allow_mouse;
                                            if !allow_mouse && st.pointer_locked {
                                                st.pointer_locked = false;
                                                if let Some(ref p) = player_opt {
                                                    p.lock().set_pointer_lock(false);
                                                }
                                            }
                                            let snap = st.clone();
                                            drop(st);
                                            if let Some(ref p) = player_opt {
                                                p.lock().update_hud(build_hud_stats(&snap));
                                            }
                                            let _ = ui_tx.send(SessionEvent::GuestUpdated(snap));
                                        }
                                        ControlMessage::AudioStatus { muted, reason } => {
                                            let mut st = latest_bg.lock();
                                            st.audio_muted = muted;
                                            st.audio_mute_reason = reason;
                                            let snap = st.clone();
                                            drop(st);
                                            if let Some(ref p) = player_opt {
                                                p.lock().update_hud(build_hud_stats(&snap));
                                            }
                                            let _ = ui_tx.send(SessionEvent::GuestUpdated(snap));
                                        }
                                        ControlMessage::Rumble { large_motor, small_motor, .. } => {
                                            if let Some(idx) = xinput_idx {
                                                set_xinput_rumble(idx, large_motor, small_motor);
                                            }
                                        }
                                        ControlMessage::Kick { reason } => {
                                            let _ = ui_tx.send(SessionEvent::Alert(format!("已被房主移出房间: {reason}")));
                                            break;
                                        }
                                        _ => {}
                                    }
                                }
                                _ => {}
                            }
                        }
                        GuestNetEvent::Disconnected { reason } => {
                            let _ = ui_tx.send(SessionEvent::Alert(format!("与房主断开连接: {reason}")));
                            break;
                        }
                    }
                }

                _ = input_tick.tick() => {
                    // Drain native player window input events
                    if let Some(ref p) = player_opt {
                        let events: Vec<PlayerWindowEvent> = p.lock().event_receiver().try_iter().collect();
                        let mut should_close = false;
                        for pe in events {
                            match pe {
                                PlayerWindowEvent::Closed => {
                                    should_close = true;
                                }
                                PlayerWindowEvent::FocusChanged(focused) => {
                                    window_focused = focused;
                                    if !focused {
                                        let zero = mapper.reset();
                                        if kbm_gamepad_on && zero != last_gp_state {
                                            gp_seq = gp_seq.wrapping_add(1);
                                            net.send(AppMessage::GamepadInput(GamepadPacket {
                                                seq: gp_seq,
                                                state: zero,
                                                prev_state: Some(last_gp_state),
                                            }));
                                            last_gp_state = zero;
                                        }
                                    }
                                }
                                PlayerWindowEvent::PointerLockChanged(locked) => {
                                    latest_bg.lock().pointer_locked = locked;
                                    let _ = ui_tx.send(SessionEvent::GuestUpdated(latest_bg.lock().clone()));
                                }
                                PlayerWindowEvent::Key(ke) => {
                                    if !window_focused {
                                        continue;
                                    }
                                    if kbm_gamepad_on {
                                        if let Some(next_gp) = mapper.on_key(ke) {
                                            gp_seq = gp_seq.wrapping_add(1);
                                            net.send(AppMessage::GamepadInput(GamepadPacket {
                                                seq: gp_seq,
                                                state: next_gp,
                                                prev_state: Some(last_gp_state),
                                            }));
                                            prev_gp_state = Some(last_gp_state);
                                            last_gp_state = next_gp;
                                        }
                                    } else if latest_bg.lock().allow_keyboard {
                                        kb_seq = kb_seq.wrapping_add(1);
                                        net.send(AppMessage::KeyboardInput(KeyboardPacket {
                                            seq: kb_seq,
                                            events: vec![ke],
                                        }));
                                    }
                                }
                                PlayerWindowEvent::Mouse(me) => {
                                    if !window_focused || !latest_bg.lock().allow_mouse {
                                        continue;
                                    }
                                    let send_now = match me {
                                        MouseEventKind::MoveAbsolute { .. } => {
                                            if last_abs_mouse_sent.elapsed() >= Duration::from_millis(5) {
                                                last_abs_mouse_sent = Instant::now();
                                                true
                                            } else {
                                                false
                                            }
                                        }
                                        _ => true,
                                    };
                                    if send_now {
                                        ms_seq = ms_seq.wrapping_add(1);
                                        net.send(AppMessage::MouseInput(MousePacket {
                                            seq: ms_seq,
                                            kind: me,
                                        }));
                                    }
                                }
                            }
                        }
                        if should_close {
                            net.disconnect().await;
                            break;
                        }
                    }

                    // Physical XInput polling (when not using keyboard-gamepad override)
                    if !kbm_gamepad_on && !config.headless
                        && let Some(idx) = xinput_idx
                            && let Some(st) = poll_xinput_gamepad(idx)
                                && (st != last_gp_state || last_gp_keepalive.elapsed() >= Duration::from_millis(50)) {
                                    gp_seq = gp_seq.wrapping_add(1);
                                    net.send(AppMessage::GamepadInput(GamepadPacket {
                                        seq: gp_seq,
                                        state: st,
                                        prev_state: prev_gp_state,
                                    }));
                                    prev_gp_state = Some(last_gp_state);
                                    last_gp_state = st;
                                    last_gp_keepalive = Instant::now();
                                }
                }
            }
        }

        // Teardown: signal all worker threads to stop in parallel BEFORE waiting,
        // and offload blocking joins to spawn_blocking so Tokio workers never stall.
        drop(frame_tx_opt.take());
        if let Some(ref stop_dec) = decode_stop {
            stop_dec.store(true, Ordering::Release);
        }
        if let Some(ref p) = player_opt {
            p.lock().request_close();
        }
        if let Some(ref ap) = audio_player {
            ap.request_stop();
        }

        let ap_owned = audio_player.take();
        let _ = tokio::time::timeout(
            Duration::from_secs(3),
            tokio::task::spawn_blocking(move || {
                if let Some(idx) = xinput_idx {
                    set_xinput_rumble(idx, 0, 0);
                }
                if let Some(th) = decode_thread {
                    if let Some(exited) = decode_exited {
                        let deadline = Instant::now() + Duration::from_millis(1500);
                        while !exited.load(Ordering::Acquire) && Instant::now() < deadline {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        if exited.load(Ordering::Acquire) {
                            let _ = th.join();
                        }
                    } else {
                        let _ = th.join();
                    }
                }
                if let Some(p) = player_opt {
                    p.lock().close();
                }
                if let Some(mut ap) = ap_owned {
                    ap.stop();
                }
            }),
        )
        .await;

        let mut st = latest_bg.lock();
        st.connected = false;
        let _ = ui_tx.send(SessionEvent::GuestUpdated(st.clone()));
        drop(st);
        if let Some(reply) = disconnect_reply {
            let _ = reply.send(());
        }
    });

    Ok(handle)
}

fn request_keyframe_throttled(last_pli: &mut Instant, net: &GuestNetHandle) {
    if last_pli.elapsed() >= Duration::from_millis(250) {
        *last_pli = Instant::now();
        net.send(AppMessage::Control(ControlMessage::RequestKeyframe));
    }
}

fn handle_reassembled(
    out: remoaster_proto::ReassembleOutput,
    frames_bg: &Arc<AtomicU32>,
    frame_tx_opt: &Option<Sender<AssembledFrame>>,
    last_pli: &mut Instant,
    awaiting_keyframe: &mut bool,
    last_submitted_frame_id: &mut Option<u32>,
    net: &GuestNetHandle,
) {
    if out.dropped_incomplete {
        *awaiting_keyframe = true;
        request_keyframe_throttled(last_pli, net);
    }
    if let Some(frame) = out.completed {
        frames_bg.fetch_add(1, Ordering::Relaxed);
        if frame.is_keyframe {
            *awaiting_keyframe = false;
            *last_submitted_frame_id = Some(frame.frame_id);
        } else {
            let contiguous = last_submitted_frame_id
                .is_some_and(|prev| frame.frame_id == prev.wrapping_add(1).max(1));
            if *awaiting_keyframe || !contiguous {
                *awaiting_keyframe = true;
                request_keyframe_throttled(last_pli, net);
                return;
            }
            *last_submitted_frame_id = Some(frame.frame_id);
        }

        if let Some(tx) = frame_tx_opt
            && tx.try_send(frame).is_err()
        {
            // Decode queue saturated: wait for next clean IDR rather than feeding broken P-frames
            *awaiting_keyframe = true;
            *last_submitted_frame_id = None;
            request_keyframe_throttled(last_pli, net);
        }
    }
}

fn build_hud_stats(st: &GuestStatusSnapshot) -> HudStats {
    let seat_label = st
        .seat
        .map_or_else(|| "观战".into(), |s| format!("P{}", s.player_number()));
    let path_label = match st.path_kind {
        Some(NetPathKind::Lan) => "局域网直连",
        Some(NetPathKind::VirtualLan) => "虚拟局域网",
        Some(NetPathKind::DirectIpv6) => "IPv6 直连",
        Some(NetPathKind::DirectIpv4) => "IPv4 直连",
        Some(NetPathKind::StunPunched) => "STUN P2P",
        Some(NetPathKind::Relay) => "备用加速通道",
        None => "连接中",
    };
    HudStats {
        seat_label,
        rtt_ms: st.rtt_ms,
        jitter_ms: st.jitter_ms,
        loss_pct: st.loss_pct,
        path_label: path_label.into(),
        decode_ms: st.decode_ms,
        fps: st.fps,
        pointer_locked: st.pointer_locked,
    }
}

pub fn format_seat_label(seat: Option<SeatId>) -> String {
    seat.map_or_else(|| "未分配".into(), |s| format!("P{}", s.player_number()))
}
