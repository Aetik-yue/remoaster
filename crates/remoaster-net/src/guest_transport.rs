use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rand::RngCore;
use remoaster_proto::{
    AppMessage, AuthMode, CandidateKind, ConnectToken, NatType, NetPathKind, PROTOCOL_VERSION,
    TokenRole, WirePacket,
};
use tokio::sync::{mpsc, watch};

use crate::candidates::compute_punch_mac;
use crate::crypto::{EncryptedChannel, PeerKeypair, build_handshake, derive_pin_psk};
use crate::error::NetError;
use crate::mux::{
    MuxReaderGuard, MuxUdpSocket, classify_socket_addr, now_micros, spawn_outbound_loop_managed,
};

const GUEST_IDLE_TIMEOUT: Duration = Duration::from_secs(6);
const HELLO_RACE_GRACE: Duration = Duration::from_millis(120);
const PING_INTERVAL: Duration = Duration::from_millis(500);
const IDENTITY_CACHE_TTL: Duration = Duration::from_secs(600);
const STUN_PROBE_TIMEOUT: Duration = Duration::from_millis(1800);
const PREP_STUN_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(12);
const PREP_PUNCH_PREWARM_INTERVAL: Duration = Duration::from_secs(2);

struct PrepKeepaliveGuard {
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for PrepKeepaliveGuard {
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

struct CachedGuestIdentity {
    keypair: PeerKeypair,
    active: Weak<()>,
    last_used: Instant,
}

type IdentityCacheKey = (Vec<SocketAddr>, String);

fn direct_identity_cache() -> &'static Mutex<HashMap<IdentityCacheKey, Vec<CachedGuestIdentity>>> {
    static CACHE: OnceLock<Mutex<HashMap<IdentityCacheKey, Vec<CachedGuestIdentity>>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn acquire_direct_identity(
    target_addrs: &[SocketAddr],
    nickname: &str,
) -> Result<(PeerKeypair, Arc<()>), NetError> {
    let mut normalized_addrs = target_addrs.to_vec();
    normalized_addrs.sort_unstable();
    normalized_addrs.dedup();
    let normalized_nick: String = nickname.trim().chars().take(24).collect();
    let key = (normalized_addrs, normalized_nick);

    let now = Instant::now();
    let mut cache = direct_identity_cache().lock();
    cache.retain(|_, entries| {
        entries.retain(|e| e.active.strong_count() > 0 || now.duration_since(e.last_used) < IDENTITY_CACHE_TTL);
        !entries.is_empty()
    });

    let entries = cache.entry(key).or_default();
    if let Some(existing) = entries.iter_mut().find(|e| e.active.strong_count() == 0) {
        let lease = Arc::new(());
        existing.active = Arc::downgrade(&lease);
        existing.last_used = now;
        return Ok((existing.keypair.clone(), lease));
    }

    let keypair = PeerKeypair::generate()?;
    let lease = Arc::new(());
    entries.push(CachedGuestIdentity {
        keypair: keypair.clone(),
        active: Arc::downgrade(&lease),
        last_used: now,
    });
    Ok((keypair, lease))
}

#[derive(Debug)]
pub enum GuestNetEvent {
    Connected {
        session_id: u32,
        room_name: String,
        remote_addr: SocketAddr,
        path_kind: NetPathKind,
        host_pubkey: [u8; 32],
    },
    Message(AppMessage),
    Stats {
        rtt_ms: f32,
        jitter_ms: f32,
        loss_pct: f32,
        path_kind: NetPathKind,
    },
    Disconnected {
        reason: String,
    },
}

#[derive(Clone)]
pub struct GuestNetHandle {
    outbound_tx: mpsc::UnboundedSender<AppMessage>,
    shutdown_tx: watch::Sender<bool>,
    done_rx: watch::Receiver<bool>,
    session_id: u32,
    path_kind: NetPathKind,
}

impl GuestNetHandle {
    pub fn session_id(&self) -> u32 {
        self.session_id
    }

    pub fn path_kind(&self) -> NetPathKind {
        self.path_kind
    }

    pub fn send(&self, msg: AppMessage) {
        let _ = self.outbound_tx.send(msg);
    }

    pub async fn disconnect(&self) {
        let _ = self.outbound_tx.send(AppMessage::Control(
            remoaster_proto::ControlMessage::Leave,
        ));
        tokio::time::sleep(Duration::from_millis(15)).await;
        let _ = self.shutdown_tx.send(true);
        let mut done = self.done_rx.clone();
        if *done.borrow() {
            return;
        }
        let _ = tokio::time::timeout(Duration::from_millis(1000), async {
            while done.changed().await.is_ok() {
                if *done.borrow() {
                    break;
                }
            }
        })
        .await;
    }
}

pub struct PreparedStunJoin {
    pub sock: Arc<MuxUdpSocket>,
    pub keypair: PeerKeypair,
    pub host_token: ConnectToken,
    pub answer_token: String,
    pub guest_nat_type: NatType,
    pub both_symmetric_warning: bool,
    pkt_rx: mpsc::Receiver<(SocketAddr, WirePacket)>,
    reader_guard: MuxReaderGuard,
    keepalive_guard: PrepKeepaliveGuard,
}

pub async fn prepare_stun_join(
    host_token_str: &str,
    stun_servers: &[String],
) -> Result<PreparedStunJoin, NetError> {
    prepare_stun_join_with_keypair(host_token_str, stun_servers, None).await
}

pub async fn prepare_stun_join_with_keypair(
    host_token_str: &str,
    stun_servers: &[String],
    keypair: Option<PeerKeypair>,
) -> Result<PreparedStunJoin, NetError> {
    let host_token = ConnectToken::decode(host_token_str)?;
    if host_token.role != TokenRole::Host {
        return Err(NetError::Proto(remoaster_proto::ProtoError::InvalidToken(
            "expected RM1:H: host invite token".into(),
        )));
    }

    let sock = Arc::new(MuxUdpSocket::bind(0)?);
    let (pkt_tx, pkt_rx) = mpsc::channel::<(SocketAddr, WirePacket)>(2048);
    let reader_guard = sock.spawn_reader(pkt_tx);

    let keypair = match keypair {
        Some(kp) => kp,
        None => PeerKeypair::generate()?,
    };
    let report = sock
        .probe_candidates(stun_servers, STUN_PROBE_TIMEOUT)
        .await;

    let guest_has_v6 = report
        .candidates
        .iter()
        .any(|c| c.kind == CandidateKind::PublicIpv6);
    let host_has_v6 = host_token
        .candidates
        .iter()
        .any(|c| c.kind == CandidateKind::PublicIpv6);

    let both_symmetric_warning = host_token.nat_type == NatType::Symmetric
        && report.nat_type == NatType::Symmetric
        && !(guest_has_v6 && host_has_v6);

    let answer = ConnectToken {
        role: TokenRole::Guest,
        nat_type: report.nat_type,
        requires_pin: host_token.requires_pin,
        seat_hint: host_token.seat_hint,
        pubkey: keypair.public,
        room_salt: host_token.room_salt,
        candidates: report.candidates,
    };

    // Keep guest's NAT pinhole warm and pre-open outbound routes to host candidates
    // while waiting for the host to paste RM1:G: and click import.
    let keepalive_task = {
        let sock_ka = Arc::clone(&sock);
        let mut shutdown_rx = sock.subscribe_shutdown();
        let stun_targets = report.stun_targets;
        let host_cands: Vec<SocketAddr> = host_token.candidates.iter().map(|c| c.addr).collect();
        let room_salt = host_token.room_salt;
        let my_pub = keypair.public;
        tokio::spawn(async move {
            let mut stun_tick = tokio::time::interval_at(
                tokio::time::Instant::now() + PREP_STUN_KEEPALIVE_INTERVAL,
                PREP_STUN_KEEPALIVE_INTERVAL,
            );
            let mut punch_tick = tokio::time::interval_at(
                tokio::time::Instant::now() + Duration::from_secs(1),
                PREP_PUNCH_PREWARM_INTERVAL,
            );
            let mut seq: u32 = 100_000;
            loop {
                tokio::select! {
                    biased;
                    res = shutdown_rx.changed() => {
                        if res.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    _ = stun_tick.tick() => {
                        for target in &stun_targets {
                            sock_ka.send_stun_keepalive(*target).await;
                        }
                    }
                    _ = punch_tick.tick() => {
                        if !host_cands.is_empty() {
                            seq = seq.wrapping_add(1);
                            let mac = compute_punch_mac(&room_salt, &my_pub, seq);
                            let probe = WirePacket::PunchProbe {
                                sender_pubkey: my_pub,
                                probe_seq: seq,
                                timestamp_us: now_micros(),
                                auth_mac: mac,
                            };
                            if let Ok(bytes) = probe.encode() {
                                for addr in &host_cands {
                                    let _ = sock_ka.send_to(*addr, &bytes).await;
                                }
                            }
                        }
                    }
                }
            }
        })
    };

    Ok(PreparedStunJoin {
        sock,
        keypair,
        host_token,
        answer_token: answer.encode()?,
        guest_nat_type: report.nat_type,
        both_symmetric_warning,
        pkt_rx,
        reader_guard,
        keepalive_guard: PrepKeepaliveGuard {
            task: Some(keepalive_task),
        },
    })
}

pub async fn connect_guest_direct(
    target_addrs: Vec<SocketAddr>,
    nickname: String,
    pin: Option<String>,
    timeout: Duration,
) -> Result<(GuestNetHandle, mpsc::UnboundedReceiver<GuestNetEvent>), NetError> {
    let (keypair, lease) = acquire_direct_identity(&target_addrs, &nickname)?;
    let sock = Arc::new(MuxUdpSocket::bind(0)?);
    let (pkt_tx, pkt_rx) = mpsc::channel::<(SocketAddr, WirePacket)>(2048);
    let reader_guard = sock.spawn_reader(pkt_tx);
    run_guest_connect(
        sock,
        keypair,
        pkt_rx,
        reader_guard,
        Some(lease),
        target_addrs,
        None,
        None,
        None,
        nickname,
        pin,
        timeout,
    )
    .await
}

pub async fn connect_guest_direct_with_keypair(
    target_addrs: Vec<SocketAddr>,
    nickname: String,
    pin: Option<String>,
    timeout: Duration,
    keypair: PeerKeypair,
) -> Result<(GuestNetHandle, mpsc::UnboundedReceiver<GuestNetEvent>), NetError> {
    connect_guest_direct_with_options(
        target_addrs,
        nickname,
        pin,
        timeout,
        keypair,
        None,
        None,
    )
    .await
}

pub async fn connect_guest_direct_with_options(
    target_addrs: Vec<SocketAddr>,
    nickname: String,
    pin: Option<String>,
    timeout: Duration,
    keypair: PeerKeypair,
    expected_host_pubkey: Option<[u8; 32]>,
    path_kind_override: Option<NetPathKind>,
) -> Result<(GuestNetHandle, mpsc::UnboundedReceiver<GuestNetEvent>), NetError> {
    let sock = Arc::new(MuxUdpSocket::bind(0)?);
    let (pkt_tx, pkt_rx) = mpsc::channel::<(SocketAddr, WirePacket)>(2048);
    let reader_guard = sock.spawn_reader(pkt_tx);
    run_guest_connect(
        sock,
        keypair,
        pkt_rx,
        reader_guard,
        None,
        target_addrs,
        None,
        expected_host_pubkey,
        path_kind_override,
        nickname,
        pin,
        timeout,
    )
    .await
}

pub async fn connect_guest_with_prepared(
    prepared: PreparedStunJoin,
    nickname: String,
    pin: Option<String>,
    timeout: Duration,
) -> Result<(GuestNetHandle, mpsc::UnboundedReceiver<GuestNetEvent>), NetError> {
    let PreparedStunJoin {
        sock,
        keypair,
        host_token,
        pkt_rx,
        reader_guard,
        keepalive_guard,
        ..
    } = prepared;
    drop(keepalive_guard);
    let addrs: Vec<SocketAddr> = host_token.candidates.iter().map(|c| c.addr).collect();
    run_guest_connect(
        sock,
        keypair,
        pkt_rx,
        reader_guard,
        None,
        addrs,
        Some(host_token),
        None,
        None,
        nickname,
        pin,
        timeout,
    )
    .await
}

fn path_priority(kind: NetPathKind) -> u8 {
    match kind {
        NetPathKind::Lan => 0,
        NetPathKind::VirtualLan => 1,
        NetPathKind::DirectIpv6 => 2,
        NetPathKind::DirectIpv4 => 3,
        NetPathKind::StunPunched => 4,
        NetPathKind::Relay => 5,
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_guest_connect(
    sock: Arc<MuxUdpSocket>,
    keypair: PeerKeypair,
    mut pkt_rx: mpsc::Receiver<(SocketAddr, WirePacket)>,
    reader_guard: MuxReaderGuard,
    identity_lease: Option<Arc<()>>,
    candidate_addrs: Vec<SocketAddr>,
    host_token: Option<ConnectToken>,
    expected_host_pubkey: Option<[u8; 32]>,
    path_kind_override: Option<NetPathKind>,
    nickname: String,
    pin: Option<String>,
    timeout: Duration,
) -> Result<(GuestNetHandle, mpsc::UnboundedReceiver<GuestNetEvent>), NetError> {
    if candidate_addrs.is_empty() {
        return Err(NetError::Timeout);
    }

    let clean_pin = pin.and_then(|p| {
        let t = p.trim().to_string();
        if t.is_empty() { None } else { Some(t) }
    });
    let auth_mode = if clean_pin.is_some() {
        AuthMode::PinPsk
    } else {
        AuthMode::None
    };

    let mut client_nonce = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut client_nonce);

    let hello_pkt = WirePacket::Hello {
        protocol_ver: PROTOCOL_VERSION,
        auth_mode,
        client_nonce,
        guest_pubkey_hint: Some(keypair.public),
        nickname: nickname.chars().take(24).collect(),
    };
    let hello_bytes = hello_pkt.encode()?;

    let deadline = tokio::time::Instant::now() + timeout;
    let mut probe_interval = tokio::time::interval(Duration::from_millis(80));
    let mut punch_seq: u32 = 0;

    // Phase A: Probe candidates and race HelloAcks briefly so higher-priority paths
    // (LAN / VirtualLAN / Direct IPv6) beat slower STUN-punched replies.
    let mut punched_addrs: Vec<SocketAddr> = Vec::new();
    let mut best_ack: Option<(SocketAddr, u32, [u8; 16], String, AuthMode, u8)> = None;
    let mut grace_deadline: Option<tokio::time::Instant> = None;

    let (chosen_addr, assigned_session_id, host_nonce, room_name, accepted_auth) = loop {
        let effective_deadline = grace_deadline.map_or(deadline, |g| g.min(deadline));
        tokio::select! {
            _ = tokio::time::sleep_until(effective_deadline) => {
                if let Some((addr, sid, hn, rn, am, _)) = best_ack.take() {
                    break (addr, sid, hn, rn, am);
                }
                return Err(NetError::Timeout);
            }
            _ = probe_interval.tick() => {
                if best_ack.is_some() {
                    continue;
                }
                if let Some(ref tok) = host_token {
                    punch_seq = punch_seq.wrapping_add(1);
                    let mac = compute_punch_mac(&tok.room_salt, &keypair.public, punch_seq);
                    let probe = WirePacket::PunchProbe {
                        sender_pubkey: keypair.public,
                        probe_seq: punch_seq,
                        timestamp_us: now_micros(),
                        auth_mac: mac,
                    };
                    if let Ok(pb) = probe.encode() {
                        for addr in &candidate_addrs {
                            let _ = sock.send_to(*addr, &pb).await;
                        }
                    }
                }

                // Send Hello immediately to all candidates (plus punched addrs if different)
                for addr in &candidate_addrs {
                    let _ = sock.send_to(*addr, &hello_bytes).await;
                }
                for addr in &punched_addrs {
                    if !candidate_addrs.contains(addr) {
                        let _ = sock.send_to(*addr, &hello_bytes).await;
                    }
                }
            }
            Some((src, pkt)) = pkt_rx.recv() => {
                match pkt {
                    WirePacket::PunchProbe { sender_pubkey, probe_seq, timestamp_us, auth_mac } => {
                        if let Some(ref tok) = host_token
                            && sender_pubkey == tok.pubkey
                        {
                            let expected = compute_punch_mac(&tok.room_salt, &sender_pubkey, probe_seq);
                            if auth_mac == expected {
                                if !punched_addrs.contains(&src) {
                                    punched_addrs.push(src);
                                }
                                let reply_mac = compute_punch_mac(&tok.room_salt, &keypair.public, probe_seq);
                                let ack = WirePacket::PunchAck {
                                    sender_pubkey: keypair.public,
                                    echo_seq: probe_seq,
                                    echo_ts_us: timestamp_us,
                                    auth_mac: reply_mac,
                                };
                                if let Ok(bytes) = ack.encode() {
                                    let _ = sock.send_to(src, &bytes).await;
                                }
                                // Immediately send Hello to the host's real punched source address
                                // (crucial when Host is behind Symmetric NAT and Guest is Cone NAT).
                                let _ = sock.send_to(src, &hello_bytes).await;
                            }
                        }
                    }
                    WirePacket::PunchAck { sender_pubkey, echo_seq, auth_mac, .. } => {
                        if let Some(ref tok) = host_token
                            && sender_pubkey == tok.pubkey
                        {
                            let expected = compute_punch_mac(&tok.room_salt, &sender_pubkey, echo_seq);
                            if auth_mac == expected {
                                if !punched_addrs.contains(&src) {
                                    punched_addrs.push(src);
                                }
                                let _ = sock.send_to(src, &hello_bytes).await;
                            }
                        }
                    }
                    WirePacket::AuthRejected { reason, detail } => {
                        return Err(NetError::AuthRejected { reason, detail });
                    }
                    WirePacket::HelloAck {
                        accepted_auth,
                        host_nonce,
                        room_name,
                        assigned_session_id,
                    } => {
                        let is_stun = host_token.as_ref().is_some_and(|t| {
                            t.candidates
                                .iter()
                                .any(|c| c.addr == src && c.kind == CandidateKind::StunMapped)
                        }) || punched_addrs.contains(&src);
                        let kind = path_kind_override
                            .unwrap_or_else(|| classify_socket_addr(src, is_stun));
                        let prio = path_priority(kind);
                        if prio == 0 || candidate_addrs.len() <= 1 || path_kind_override.is_some() {
                            break (src, assigned_session_id, host_nonce, room_name, accepted_auth);
                        }
                        if best_ack.as_ref().is_none_or(|b| prio < b.5) {
                            best_ack = Some((
                                src,
                                assigned_session_id,
                                host_nonce,
                                room_name,
                                accepted_auth,
                                prio,
                            ));
                        }
                        if prio <= 2 {
                            // LAN / VirtualLAN / Direct IPv6 arrived — lock immediately
                            let (addr, sid, hn, rn, am, _) = best_ack.take().unwrap();
                            break (addr, sid, hn, rn, am);
                        }
                        if grace_deadline.is_none() {
                            grace_deadline = Some(tokio::time::Instant::now() + HELLO_RACE_GRACE);
                        }
                    }
                    _ => {}
                }
            }
        }
    };

    // Phase B: Noise_XX handshake
    let psk = if accepted_auth == AuthMode::PinPsk {
        let pin_val = clean_pin.as_deref().ok_or(NetError::AuthRejected {
            reason: remoaster_proto::RejectReason::PinRequired,
            detail: "host requires PIN".into(),
        })?;
        Some(derive_pin_psk(&host_nonce, pin_val))
    } else {
        None
    };

    let mut hs = Some(build_handshake(true, &keypair, psk)?);
    let mut msg1 = vec![0u8; 256];
    let len1 = hs.as_mut().unwrap().write_message(&[], &mut msg1)?;
    msg1.truncate(len1);
    let step1_pkt = WirePacket::NoiseHandshake {
        session_id: assigned_session_id,
        step: 1,
        payload: msg1,
    };
    sock.send_to(chosen_addr, &step1_pkt.encode()?).await?;

    let mut retry_tick = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_millis(250),
        Duration::from_millis(250),
    );
    let mut last_sent_pkt = step1_pkt.encode()?;
    let mut completed_chan: Option<EncryptedChannel> = None;

    let (channel, initial_msg) = loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                return Err(NetError::Timeout);
            }
            _ = retry_tick.tick() => {
                let _ = sock.send_to(chosen_addr, &last_sent_pkt).await;
            }
            Some((src, pkt)) = pkt_rx.recv() => {
                if src != chosen_addr {
                    continue;
                }
                match pkt {
                    WirePacket::AuthRejected { reason, detail } => {
                        return Err(NetError::AuthRejected { reason, detail });
                    }
                    WirePacket::NoiseHandshake { session_id, step, payload } if session_id == assigned_session_id => {
                        if completed_chan.is_some() {
                            // Duplicate step 2 after we already sent step 3: resend step 3
                            let _ = sock.send_to(chosen_addr, &last_sent_pkt).await;
                            continue;
                        }
                        if step != 2 {
                            continue;
                        }
                        let Some(mut hs_val) = hs.take() else {
                            continue;
                        };
                        let mut read_buf = vec![0u8; 256];
                        hs_val.read_message(&payload, &mut read_buf)?;
                        if !hs_val.is_handshake_finished() {
                            let mut msg3 = vec![0u8; 256];
                            let len3 = hs_val.write_message(&[], &mut msg3)?;
                            msg3.truncate(len3);
                            let step3_pkt = WirePacket::NoiseHandshake {
                                session_id,
                                step: step.saturating_add(1),
                                payload: msg3,
                            };
                            last_sent_pkt = step3_pkt.encode()?;
                            sock.send_to(chosen_addr, &last_sent_pkt).await?;
                        }
                        if hs_val.is_handshake_finished() {
                            let chan = EncryptedChannel::from_handshake(hs_val)?;
                            let required_pk = host_token
                                .as_ref()
                                .map(|t| t.pubkey)
                                .or(expected_host_pubkey);
                            if let Some(expected_pk) = required_pk
                                && chan.remote_pubkey() != expected_pk {
                                    return Err(NetError::PubkeyMismatch);
                                }
                            completed_chan = Some(chan);
                        } else {
                            hs = Some(hs_val);
                        }
                    }
                    WirePacket::EncryptedFrame { session_id, counter, ciphertext } if session_id == assigned_session_id => {
                        if let Some(mut chan) = completed_chan.take() {
                            if let Ok(plain) = chan.decrypt(counter, &ciphertext) {
                                let initial = match AppMessage::decode(&plain) {
                                    Ok(AppMessage::Pong { seq: 0, echo_sent_us: 0, .. }) => None,
                                    Ok(other) => Some(other),
                                    Err(_) => None,
                                };
                                break (chan, initial);
                            }
                            completed_chan = Some(chan);
                        }
                    }
                    _ => {}
                }
            }
        }
    };

    let host_pubkey = channel.remote_pubkey();
    let from_punch = host_token
        .as_ref()
        .is_some_and(|t| t.candidates.iter().any(|c| c.addr == chosen_addr && c.kind == CandidateKind::StunMapped))
        || punched_addrs.contains(&chosen_addr);
    let path_kind = path_kind_override.unwrap_or_else(|| classify_socket_addr(chosen_addr, from_punch));

    let remote_addr_arc = Arc::new(Mutex::new(chosen_addr));
    let chan_arc = Arc::new(Mutex::new(channel));
    let (outbound_tx, outbound_handle) = spawn_outbound_loop_managed(
        assigned_session_id,
        Arc::clone(&sock),
        Arc::clone(&remote_addr_arc),
        Arc::clone(&chan_arc),
        None,
    );

    let (evt_tx, evt_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let (done_tx, done_rx) = watch::channel(false);

    let _ = evt_tx.send(GuestNetEvent::Connected {
        session_id: assigned_session_id,
        room_name,
        remote_addr: chosen_addr,
        path_kind,
        host_pubkey,
    });
    if let Some(msg) = initial_msg {
        let _ = evt_tx.send(GuestNetEvent::Message(msg));
    }

    let out_tx_loop = outbound_tx.clone();
    tokio::spawn(async move {
        let _identity_lease = identity_lease;
        let mut last_rx = Instant::now();
        let mut ping_interval = tokio::time::interval(PING_INTERVAL);
        let mut ping_seq: u32 = 0;
        let mut pending_pings: HashMap<u32, Instant> = HashMap::new();
        let mut pings_sent: u32 = 0;
        let mut pings_acked: u32 = 0;
        let mut rtt_ms = 0.0f32;
        let mut jitter_ms = 0.0f32;

        loop {
            if *shutdown_rx.borrow() {
                let _ = evt_tx.send(GuestNetEvent::Disconnected {
                    reason: "disconnected locally".into(),
                });
                break;
            }
            tokio::select! {
                biased;
                res = shutdown_rx.changed() => {
                    if res.is_err() || *shutdown_rx.borrow() {
                        let _ = evt_tx.send(GuestNetEvent::Disconnected {
                            reason: "disconnected locally".into(),
                        });
                        break;
                    }
                }
                _ = ping_interval.tick() => {
                    if last_rx.elapsed() > GUEST_IDLE_TIMEOUT {
                        let _ = evt_tx.send(GuestNetEvent::Disconnected {
                            reason: "host timed out (>6s)".into(),
                        });
                        break;
                    }
                    ping_seq = ping_seq.wrapping_add(1);
                    pending_pings.insert(ping_seq, Instant::now());
                    pings_sent += 1;
                    if pings_sent > 20 {
                        pings_sent = 10;
                        pings_acked = (pings_acked / 2).min(10);
                    }
                    pending_pings.retain(|_, t| t.elapsed() < Duration::from_secs(3));
                    let _ = out_tx_loop.send(AppMessage::Ping {
                        seq: ping_seq,
                        sent_us: now_micros(),
                    });
                }
                maybe_pkt = pkt_rx.recv() => {
                    let Some((src, pkt)) = maybe_pkt else {
                        break;
                    };
                    match pkt {
                        WirePacket::EncryptedFrame { session_id, counter, ciphertext } if session_id == assigned_session_id => {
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
                            last_rx = Instant::now();
                            *remote_addr_arc.lock() = src;

                            match msg {
                                AppMessage::Ping { seq, sent_us } => {
                                    let _ = out_tx_loop.send(AppMessage::Pong {
                                        seq,
                                        echo_sent_us: sent_us,
                                        recv_us: now_micros(),
                                    });
                                }
                                AppMessage::Pong { seq, .. } => {
                                    if let Some(sent_at) = pending_pings.remove(&seq) {
                                        let sample = sent_at.elapsed().as_secs_f32() * 1000.0;
                                        let prev = if rtt_ms > 0.0 { rtt_ms } else { sample };
                                        let delta = (sample - prev).abs();
                                        rtt_ms = prev * 0.75 + sample * 0.25;
                                        jitter_ms = jitter_ms * 0.8 + delta * 0.2;
                                        pings_acked += 1;
                                        let loss_pct = if pings_sent > 0 {
                                            ((pings_sent.saturating_sub(pings_acked)) as f32 / pings_sent as f32) * 100.0
                                        } else {
                                            0.0
                                        }.clamp(0.0, 100.0);
                                        let _ = evt_tx.send(GuestNetEvent::Stats {
                                            rtt_ms,
                                            jitter_ms,
                                            loss_pct,
                                            path_kind,
                                        });
                                    }
                                }
                                other => {
                                    let _ = evt_tx.send(GuestNetEvent::Message(other));
                                }
                            }
                        }
                        WirePacket::AuthRejected { detail, .. } => {
                            let _ = evt_tx.send(GuestNetEvent::Disconnected { reason: detail });
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }

        drop(out_tx_loop);
        drop(pkt_rx);
        sock.shutdown();
        let _ = tokio::time::timeout(Duration::from_millis(400), reader_guard.shutdown()).await;
        let mut outbound_handle = outbound_handle;
        if tokio::time::timeout(Duration::from_millis(300), &mut outbound_handle)
            .await
            .is_err()
        {
            outbound_handle.abort();
        }
        drop(_identity_lease);
        let _ = done_tx.send(true);
    });

    Ok((
        GuestNetHandle {
            outbound_tx,
            shutdown_tx,
            done_rx,
            session_id: assigned_session_id,
            path_kind,
        },
        evt_rx,
    ))
}
