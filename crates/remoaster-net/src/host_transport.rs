use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rand::RngCore;
use remoaster_proto::{
    AppMessage, AuthMode, ConnectToken, DEFAULT_STREAM_PORT, MAX_GUESTS, NetPathKind,
    PROTOCOL_VERSION, RejectReason, TokenRole, WirePacket,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::candidates::compute_punch_mac;
use crate::crypto::{EncryptedChannel, PeerKeypair, build_handshake, derive_pin_psk};
use crate::error::NetError;
use crate::mux::{
    MuxUdpSocket, StunProbeReport, classify_socket_addr, now_micros, spawn_outbound_loop_managed,
};

pub type SessionId = u32;

const PEER_IDLE_TIMEOUT: Duration = Duration::from_secs(6);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(8);
const PING_INTERVAL: Duration = Duration::from_millis(500);
const PUNCH_WINDOW: Duration = Duration::from_secs(90);
const STUN_PROBE_TIMEOUT: Duration = Duration::from_millis(1800);
const NAT_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(12);
const NAT_KEEPALIVE_TTL: Duration = Duration::from_secs(300);

#[derive(Debug)]
pub enum HostNetEvent {
    PeerConnected {
        session_id: SessionId,
        pubkey: [u8; 32],
        nickname: String,
        remote_addr: SocketAddr,
        path_kind: NetPathKind,
    },
    PeerMessage {
        session_id: SessionId,
        message: AppMessage,
    },
    PeerStats {
        session_id: SessionId,
        rtt_ms: f32,
        jitter_ms: f32,
        loss_pct: f32,
        path_kind: NetPathKind,
    },
    PeerDisconnected {
        session_id: SessionId,
        reason: String,
    },
}

struct ActiveHostPeer {
    session_id: SessionId,
    nickname: String,
    client_nonce: [u8; 16],
    host_nonce: [u8; 16],
    accepted_auth: AuthMode,
    remote_addr: Arc<Mutex<SocketAddr>>,
    path_kind: NetPathKind,
    expected_pubkey: Option<[u8; 32]>,
    expected_step: u8,
    cached_step2: Option<Vec<u8>>,
    handshake: Option<snow::HandshakeState>,
    channel: Option<Arc<Mutex<EncryptedChannel>>>,
    outbound_tx: Option<mpsc::UnboundedSender<AppMessage>>,
    outbound_handle: Option<JoinHandle<()>>,
    created_at: Instant,
    last_rx: Instant,
    last_ping_sent: Instant,
    ping_seq: u32,
    pending_pings: HashMap<u32, Instant>,
    pings_sent_window: u32,
    pings_acked_window: u32,
    rtt_ms: f32,
    jitter_ms: f32,
    loss_pct: f32,
}

enum HostNetCmd {
    SendToPeer {
        session_id: SessionId,
        msg: AppMessage,
    },
    BroadcastMedia {
        msgs: Vec<AppMessage>,
    },
    PunchPeer {
        token: ConnectToken,
    },
    SetKeepaliveTargets {
        targets: Vec<SocketAddr>,
    },
    DisconnectPeer {
        session_id: SessionId,
        reason: String,
    },
    SetPeerPathKind {
        session_id: SessionId,
        path_kind: NetPathKind,
    },
    Shutdown,
}

#[derive(Clone)]
pub struct HostNetHandle {
    cmd_tx: mpsc::UnboundedSender<HostNetCmd>,
    sock: Arc<MuxUdpSocket>,
    keypair: PeerKeypair,
    room_salt: [u8; 16],
    requires_pin: bool,
    pacing_bitrate_kbps: Arc<AtomicU32>,
}

impl HostNetHandle {
    pub fn local_v4_port(&self) -> u16 {
        self.sock.local_v4_port()
    }

    pub fn local_v6_port(&self) -> Option<u16> {
        self.sock.local_v6_port()
    }

    pub fn pubkey(&self) -> [u8; 32] {
        self.keypair.public
    }

    pub fn room_salt(&self) -> [u8; 16] {
        self.room_salt
    }

    pub fn pubkey_fingerprint(&self) -> String {
        self.keypair.fingerprint()
    }

    pub fn set_pacing_bitrate_kbps(&self, kbps: u32) {
        self.pacing_bitrate_kbps.store(kbps, Ordering::Relaxed);
    }

    pub fn set_peer_path_kind(&self, session_id: SessionId, path_kind: NetPathKind) {
        let _ = self
            .cmd_tx
            .send(HostNetCmd::SetPeerPathKind {
                session_id,
                path_kind,
            });
    }

    pub fn send_to_peer(&self, session_id: SessionId, msg: AppMessage) {
        let _ = self
            .cmd_tx
            .send(HostNetCmd::SendToPeer { session_id, msg });
    }

    pub fn broadcast_media(&self, msgs: &[AppMessage]) {
        if !msgs.is_empty() {
            let _ = self.cmd_tx.send(HostNetCmd::BroadcastMedia {
                msgs: msgs.to_vec(),
            });
        }
    }

    pub async fn create_invite_token(
        &self,
        stun_servers: &[String],
    ) -> Result<(String, StunProbeReport), NetError> {
        let report = self
            .sock
            .probe_candidates(stun_servers, STUN_PROBE_TIMEOUT)
            .await;
        if !report.stun_targets.is_empty() {
            let _ = self.cmd_tx.send(HostNetCmd::SetKeepaliveTargets {
                targets: report.stun_targets.clone(),
            });
        }
        let token = ConnectToken {
            role: TokenRole::Host,
            nat_type: report.nat_type,
            requires_pin: self.requires_pin,
            seat_hint: None,
            pubkey: self.keypair.public,
            room_salt: self.room_salt,
            candidates: report.candidates.clone(),
        };
        Ok((token.encode()?, report))
    }

    pub fn accept_guest_answer_token(&self, raw: &str) -> Result<ConnectToken, NetError> {
        let token = ConnectToken::decode(raw)?;
        if token.role != TokenRole::Guest {
            return Err(NetError::Proto(remoaster_proto::ProtoError::InvalidToken(
                "expected RM1:G: guest answer token".into(),
            )));
        }
        if token.room_salt != self.room_salt {
            return Err(NetError::Proto(remoaster_proto::ProtoError::InvalidToken(
                "token belongs to a different room".into(),
            )));
        }
        let _ = self.cmd_tx.send(HostNetCmd::PunchPeer {
            token: token.clone(),
        });
        Ok(token)
    }

    pub fn disconnect_peer(&self, session_id: SessionId, reason: impl Into<String>) {
        let _ = self.cmd_tx.send(HostNetCmd::DisconnectPeer {
            session_id,
            reason: reason.into(),
        });
    }

    pub fn shutdown(&self) {
        self.sock.shutdown();
        let _ = self.cmd_tx.send(HostNetCmd::Shutdown);
    }
}

pub fn start_host_network(
    room_name: String,
    preferred_port: Option<u16>,
    pin: Option<String>,
) -> Result<(HostNetHandle, mpsc::UnboundedReceiver<HostNetEvent>), NetError> {
    let port = preferred_port.unwrap_or(DEFAULT_STREAM_PORT);
    let sock = Arc::new(MuxUdpSocket::bind(port)?);
    let keypair = PeerKeypair::generate()?;
    let mut room_salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut room_salt);

    let clean_pin = pin.and_then(|p| {
        let t = p.trim().to_string();
        if t.is_empty() { None } else { Some(t) }
    });
    let requires_pin = clean_pin.is_some();

    let (pkt_tx, mut pkt_rx) = mpsc::channel::<(SocketAddr, WirePacket)>(2048);
    let reader_guard = sock.spawn_reader(pkt_tx);

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<HostNetCmd>();
    let (evt_tx, evt_rx) = mpsc::unbounded_channel::<HostNetEvent>();

    let pacing_bitrate_kbps = Arc::new(AtomicU32::new(0));
    let pacing_for_loop = Arc::clone(&pacing_bitrate_kbps);

    let handle = HostNetHandle {
        cmd_tx,
        sock: Arc::clone(&sock),
        keypair: keypair.clone(),
        room_salt,
        requires_pin,
        pacing_bitrate_kbps,
    };

    tokio::spawn(async move {
        let mut peers: HashMap<SessionId, ActiveHostPeer> = HashMap::new();
        let mut draining_outbound: Vec<JoinHandle<()>> = Vec::new();
        let mut pending_tokens: HashMap<[u8; 32], (ConnectToken, Instant)> = HashMap::new();
        let mut keepalive_targets: Vec<SocketAddr> = Vec::new();
        let mut keepalive_until: Option<Instant> = None;
        let mut last_keepalive = Instant::now();
        let mut next_session_id: SessionId = 1;
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        let mut punch_seq: u32 = 0;

        loop {
            tokio::select! {
                cmd_opt = cmd_rx.recv() => {
                    let Some(cmd) = cmd_opt else {
                        break;
                    };
                    match cmd {
                        HostNetCmd::SendToPeer { session_id, msg } => {
                            if let Some(peer) = peers.get(&session_id)
                                && let Some(ref tx) = peer.outbound_tx {
                                    let _ = tx.send(msg);
                                }
                        }
                        HostNetCmd::BroadcastMedia { msgs } => {
                            for peer in peers.values() {
                                if let Some(ref tx) = peer.outbound_tx {
                                    for m in &msgs {
                                        let _ = tx.send(m.clone());
                                    }
                                }
                            }
                        }
                        HostNetCmd::PunchPeer { token } => {
                            let pk = token.pubkey;
                            pending_tokens.insert(pk, (token, Instant::now() + PUNCH_WINDOW));
                        }
                        HostNetCmd::SetKeepaliveTargets { targets } => {
                            keepalive_targets = targets;
                            keepalive_until = Some(Instant::now() + NAT_KEEPALIVE_TTL);
                            last_keepalive = Instant::now();
                        }
                        HostNetCmd::DisconnectPeer { session_id, reason } => {
                            if let Some(peer) = peers.remove(&session_id) {
                                if let Some(h) = peer.outbound_handle {
                                    draining_outbound.push(h);
                                }
                                let _ = evt_tx.send(HostNetEvent::PeerDisconnected {
                                    session_id,
                                    reason,
                                });
                            }
                        }
                        HostNetCmd::SetPeerPathKind { session_id, path_kind } => {
                            if let Some(peer) = peers.get_mut(&session_id) {
                                peer.path_kind = path_kind;
                            }
                        }
                        HostNetCmd::Shutdown => break,
                    }
                }

                pkt_opt = pkt_rx.recv() => {
                    let Some((src, pkt)) = pkt_opt else {
                        break;
                    };
                    match pkt {
                        WirePacket::PunchProbe { sender_pubkey, probe_seq, timestamp_us, auth_mac } => {
                            if let Some((tok, exp)) = pending_tokens.get_mut(&sender_pubkey) {
                                let expected = compute_punch_mac(&room_salt, &sender_pubkey, probe_seq);
                                if auth_mac == expected {
                                    *exp = Instant::now() + PUNCH_WINDOW;
                                    if !tok.candidates.iter().any(|c| c.addr == src) {
                                        tok.candidates.push(remoaster_proto::CandidateAddr {
                                            kind: remoaster_proto::CandidateKind::StunMapped,
                                            addr: src,
                                        });
                                    }
                                    let reply_mac = compute_punch_mac(&room_salt, &keypair.public, probe_seq);
                                    let ack = WirePacket::PunchAck {
                                        sender_pubkey: keypair.public,
                                        echo_seq: probe_seq,
                                        echo_ts_us: timestamp_us,
                                        auth_mac: reply_mac,
                                    };
                                    if let Ok(bytes) = ack.encode() {
                                        let _ = sock.send_to(src, &bytes).await;
                                    }
                                }
                            }
                        }
                        WirePacket::PunchAck { sender_pubkey, echo_seq, auth_mac, .. } => {
                            if let Some((tok, exp)) = pending_tokens.get_mut(&sender_pubkey) {
                                let expected = compute_punch_mac(&room_salt, &sender_pubkey, echo_seq);
                                if auth_mac == expected {
                                    *exp = Instant::now() + PUNCH_WINDOW;
                                    if !tok.candidates.iter().any(|c| c.addr == src) {
                                        tok.candidates.push(remoaster_proto::CandidateAddr {
                                            kind: remoaster_proto::CandidateKind::StunMapped,
                                            addr: src,
                                        });
                                    }
                                }
                            }
                        }
                        WirePacket::Hello { protocol_ver, auth_mode, client_nonce, guest_pubkey_hint, nickname } => {
                            if protocol_ver != PROTOCOL_VERSION {
                                send_reject(&sock, src, RejectReason::VersionMismatch, format!("protocol {protocol_ver} != {PROTOCOL_VERSION}")).await;
                                continue;
                            }
                            if clean_pin.is_some() && auth_mode != AuthMode::PinPsk {
                                send_reject(&sock, src, RejectReason::PinRequired, "host requires room PIN".into()).await;
                                continue;
                            }

                            // Idempotent retry if Hello arrives twice before HelloAck reaches guest
                            if let Some(existing) = peers.values().find(|p| p.channel.is_none() && p.client_nonce == client_nonce) {
                                let ack = WirePacket::HelloAck {
                                    accepted_auth: existing.accepted_auth,
                                    host_nonce: existing.host_nonce,
                                    room_name: room_name.clone(),
                                    assigned_session_id: existing.session_id,
                                };
                                if let Ok(b) = ack.encode() {
                                    let _ = sock.send_to(src, &b).await;
                                }
                                continue;
                            }

                            let connected_count = peers.values().filter(|p| p.channel.is_some()).count();
                            let is_existing_reconnect = guest_pubkey_hint.is_some_and(|pk| {
                                peers.values().any(|p| {
                                    p.channel
                                        .as_ref()
                                        .is_some_and(|c| c.lock().remote_pubkey() == pk)
                                })
                            });
                            if connected_count >= MAX_GUESTS && !is_existing_reconnect {
                                send_reject(&sock, src, RejectReason::RoomFull, "room is full (max 3 guests)".into()).await;
                                continue;
                            }

                            let mut host_nonce = [0u8; 16];
                            rand::thread_rng().fill_bytes(&mut host_nonce);
                            let psk = clean_pin.as_deref().map(|p| derive_pin_psk(&host_nonce, p));
                            let accepted_auth = if psk.is_some() { AuthMode::PinPsk } else { AuthMode::None };

                            let Ok(hs) = build_handshake(false, &keypair, psk) else {
                                continue;
                            };

                            let sid = next_session_id;
                            next_session_id = next_session_id.wrapping_add(1).max(1);
                            let expected_pk = guest_pubkey_hint.filter(|pk| pending_tokens.contains_key(pk));
                            let path_kind = classify_socket_addr(src, expected_pk.is_some());
                            let now = Instant::now();

                            peers.insert(sid, ActiveHostPeer {
                                session_id: sid,
                                nickname: nickname.chars().take(24).collect(),
                                client_nonce,
                                host_nonce,
                                accepted_auth,
                                remote_addr: Arc::new(Mutex::new(src)),
                                path_kind,
                                expected_pubkey: expected_pk,
                                expected_step: 1,
                                cached_step2: None,
                                handshake: Some(hs),
                                channel: None,
                                outbound_tx: None,
                                outbound_handle: None,
                                created_at: now,
                                last_rx: now,
                                last_ping_sent: now,
                                ping_seq: 0,
                                pending_pings: HashMap::new(),
                                pings_sent_window: 0,
                                pings_acked_window: 0,
                                rtt_ms: 0.0,
                                jitter_ms: 0.0,
                                loss_pct: 0.0,
                            });

                            let ack = WirePacket::HelloAck {
                                accepted_auth,
                                host_nonce,
                                room_name: room_name.clone(),
                                assigned_session_id: sid,
                            };
                            if let Ok(b) = ack.encode() {
                                let _ = sock.send_to(src, &b).await;
                            }
                        }
                        WirePacket::NoiseHandshake { session_id, step, payload } => {
                            let Some(peer) = peers.get_mut(&session_id) else {
                                continue;
                            };
                            *peer.remote_addr.lock() = src;
                            peer.last_rx = Instant::now();

                            if step < peer.expected_step {
                                if step == 1 {
                                    if let Some(ref cached) = peer.cached_step2 {
                                        let _ = sock.send_to(src, cached).await;
                                    }
                                } else if step == 3
                                    && let Some(ref tx) = peer.outbound_tx {
                                        let _ = tx.send(AppMessage::Pong {
                                            seq: 0,
                                            echo_sent_us: 0,
                                            recv_us: now_micros(),
                                        });
                                    }
                                continue;
                            }
                            if step != peer.expected_step {
                                continue;
                            }

                            let Some(mut hs) = peer.handshake.take() else {
                                continue;
                            };

                            let mut read_buf = vec![0u8; 256];
                            if hs.read_message(&payload, &mut read_buf).is_err() {
                                send_reject(&sock, src, RejectReason::InvalidPin, "authentication failed (check PIN)".into()).await;
                                peers.remove(&session_id);
                                continue;
                            }

                            if !hs.is_handshake_finished() {
                                let mut resp = vec![0u8; 256];
                                if let Ok(len) = hs.write_message(&[], &mut resp) {
                                    resp.truncate(len);
                                    let msg = WirePacket::NoiseHandshake {
                                        session_id,
                                        step: step.saturating_add(1),
                                        payload: resp,
                                    };
                                    if let Ok(b) = msg.encode() {
                                        peer.cached_step2 = Some(b.clone());
                                        peer.expected_step = 3;
                                        let _ = sock.send_to(src, &b).await;
                                    }
                                }
                            }

                            if hs.is_handshake_finished() {
                                match EncryptedChannel::from_handshake(hs) {
                                    Ok(chan) => {
                                        let pk = chan.remote_pubkey();
                                        let expected_pubkey = peer.expected_pubkey;
                                        let nickname = peer.nickname.clone();
                                        let path_kind = peer.path_kind;
                                        let remote_addr = Arc::clone(&peer.remote_addr);
                                        if let Some(exp) = expected_pubkey
                                            && exp != pk {
                                                send_reject(&sock, src, RejectReason::BadPubkey, "remote pubkey mismatch".into()).await;
                                                peers.remove(&session_id);
                                                continue;
                                            }
                                        let other_connected_count = peers
                                            .values()
                                            .filter(|p| {
                                                p.session_id != session_id
                                                    && p.channel.as_ref().is_some_and(|c| {
                                                        c.lock().remote_pubkey() != pk
                                                    })
                                            })
                                            .count();
                                        if other_connected_count >= MAX_GUESTS {
                                            send_reject(&sock, src, RejectReason::RoomFull, "room is full (max 3 guests)".into()).await;
                                            peers.remove(&session_id);
                                            continue;
                                        }
                                        pending_tokens.remove(&pk);
                                        let chan_arc = Arc::new(Mutex::new(chan));
                                        let (out_tx, out_handle) = spawn_outbound_loop_managed(
                                            session_id,
                                            Arc::clone(&sock),
                                            remote_addr,
                                            Arc::clone(&chan_arc),
                                            Some(Arc::clone(&pacing_for_loop)),
                                        );
                                        let _ = out_tx.send(AppMessage::Pong {
                                            seq: 0,
                                            echo_sent_us: 0,
                                            recv_us: now_micros(),
                                        });
                                        if let Some(peer) = peers.get_mut(&session_id) {
                                            peer.expected_step = 4;
                                            peer.channel = Some(chan_arc);
                                            peer.outbound_tx = Some(out_tx);
                                            peer.outbound_handle = Some(out_handle);
                                        }
                                        let _ = evt_tx.send(HostNetEvent::PeerConnected {
                                            session_id,
                                            pubkey: pk,
                                            nickname,
                                            remote_addr: src,
                                            path_kind,
                                        });
                                    }
                                    Err(_) => {
                                        peers.remove(&session_id);
                                    }
                                }
                            } else {
                                peer.handshake = Some(hs);
                            }
                        }
                        WirePacket::EncryptedFrame { session_id, counter, ciphertext } => {
                            let Some(peer) = peers.get_mut(&session_id) else {
                                continue;
                            };
                            let Some(ref chan_arc) = peer.channel else {
                                continue;
                            };
                            let plain = {
                                let mut ch = chan_arc.lock();
                                ch.decrypt(counter, &ciphertext)
                            };
                            let Ok(plain) = plain else {
                                continue;
                            };
                            let Ok(msg) = AppMessage::decode(&plain) else {
                                continue;
                            };

                            peer.last_rx = Instant::now();
                            *peer.remote_addr.lock() = src;

                            match msg {
                                AppMessage::Ping { seq, sent_us } => {
                                    if let Some(ref tx) = peer.outbound_tx {
                                        let _ = tx.send(AppMessage::Pong {
                                            seq,
                                            echo_sent_us: sent_us,
                                            recv_us: now_micros(),
                                        });
                                    }
                                }
                                AppMessage::Pong { seq, .. } => {
                                    if let Some(sent_at) = peer.pending_pings.remove(&seq) {
                                        let sample_rtt = sent_at.elapsed().as_secs_f32() * 1000.0;
                                        let prev_rtt = if peer.rtt_ms > 0.0 { peer.rtt_ms } else { sample_rtt };
                                        let delta = (sample_rtt - prev_rtt).abs();
                                        peer.rtt_ms = prev_rtt * 0.75 + sample_rtt * 0.25;
                                        peer.jitter_ms = peer.jitter_ms * 0.8 + delta * 0.2;
                                        peer.pings_acked_window += 1;
                                        let loss = if peer.pings_sent_window > 0 {
                                            ((peer.pings_sent_window.saturating_sub(peer.pings_acked_window)) as f32
                                                / peer.pings_sent_window as f32)
                                                * 100.0
                                        } else {
                                            0.0
                                        };
                                        peer.loss_pct = loss.clamp(0.0, 100.0);
                                        let _ = evt_tx.send(HostNetEvent::PeerStats {
                                            session_id,
                                            rtt_ms: peer.rtt_ms,
                                            jitter_ms: peer.jitter_ms,
                                            loss_pct: peer.loss_pct,
                                            path_kind: peer.path_kind,
                                        });
                                    }
                                }
                                other => {
                                    let _ = evt_tx.send(HostNetEvent::PeerMessage {
                                        session_id,
                                        message: other,
                                    });
                                }
                            }
                        }
                        _ => {}
                    }
                }

                _ = tick.tick() => {
                    let now = Instant::now();

                    // Keep host NAT mapping warm while exchanging tokens / punching
                    if let Some(until) = keepalive_until {
                        if now < until && now.duration_since(last_keepalive) >= NAT_KEEPALIVE_INTERVAL {
                            last_keepalive = now;
                            for target in &keepalive_targets {
                                sock.send_stun_keepalive(*target).await;
                            }
                        } else if now >= until {
                            keepalive_until = None;
                            keepalive_targets.clear();
                        }
                    }

                    // Send periodic STUN hole punches to pending guest answer tokens
                    pending_tokens.retain(|_, (_, exp)| *exp > now);
                    if !pending_tokens.is_empty() {
                        punch_seq = punch_seq.wrapping_add(1);
                        let mac = compute_punch_mac(&room_salt, &keypair.public, punch_seq);
                        let probe = WirePacket::PunchProbe {
                            sender_pubkey: keypair.public,
                            probe_seq: punch_seq,
                            timestamp_us: now_micros(),
                            auth_mac: mac,
                        };
                        if let Ok(bytes) = probe.encode() {
                            for (tok, _) in pending_tokens.values() {
                                for cand in &tok.candidates {
                                    let _ = sock.send_to(cand.addr, &bytes).await;
                                }
                            }
                        }
                    }

                    // Ping connected peers & evict timed-out peers
                    let mut dead = Vec::new();
                    for (sid, peer) in &mut peers {
                        if peer.channel.is_none() {
                            if now.duration_since(peer.created_at) > HANDSHAKE_TIMEOUT {
                                dead.push((*sid, "handshake timeout".to_string()));
                            }
                            continue;
                        }
                        if now.duration_since(peer.last_rx) > PEER_IDLE_TIMEOUT {
                            dead.push((*sid, "peer timed out (>6s)".to_string()));
                            continue;
                        }
                        if now.duration_since(peer.last_ping_sent) >= PING_INTERVAL {
                            peer.last_ping_sent = now;
                            peer.ping_seq = peer.ping_seq.wrapping_add(1);
                            let seq = peer.ping_seq;
                            peer.pending_pings.insert(seq, now);
                            peer.pings_sent_window += 1;
                            if peer.pings_sent_window > 20 {
                                peer.pings_sent_window = 10;
                                peer.pings_acked_window = (peer.pings_acked_window / 2).min(10);
                            }
                            // Prune old unacked pings > 3s
                            peer.pending_pings.retain(|_, t| now.duration_since(*t) < Duration::from_secs(3));
                            if let Some(ref tx) = peer.outbound_tx {
                                let _ = tx.send(AppMessage::Ping {
                                    seq,
                                    sent_us: now_micros(),
                                });
                            }
                        }
                    }
                    draining_outbound.retain(|h| !h.is_finished());
                    for (sid, reason) in dead {
                        if let Some(peer) = peers.remove(&sid) {
                            let had_channel = peer.channel.is_some();
                            if let Some(h) = peer.outbound_handle {
                                draining_outbound.push(h);
                            }
                            if had_channel {
                                let _ = evt_tx.send(HostNetEvent::PeerDisconnected {
                                    session_id: sid,
                                    reason,
                                });
                            }
                        }
                    }
                }
            }
        }

        sock.shutdown();
        for (_, peer) in peers.drain() {
            if let Some(h) = peer.outbound_handle {
                draining_outbound.push(h);
            }
        }
        drop(pkt_rx);
        reader_guard.shutdown().await;
        for h in draining_outbound {
            let _ = h.await;
        }
    });

    Ok((handle, evt_rx))
}

async fn send_reject(
    sock: &MuxUdpSocket,
    dst: SocketAddr,
    reason: RejectReason,
    detail: String,
) {
    let rej = WirePacket::AuthRejected { reason, detail };
    if let Ok(b) = rej.encode() {
        let _ = sock.send_to(dst, &b).await;
    }
}
