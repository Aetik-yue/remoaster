use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket as StdUdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use rand::RngCore;
use remoaster_proto::{
    AppMessage, CandidateAddr, CandidateKind, MAX_WIRE_PACKET_BYTES, NatType, NetPathKind,
    WirePacket,
};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::candidates::collect_local_candidates;
use crate::crypto::EncryptedChannel;
use crate::error::NetError;
use crate::scheduler::{PopDecision, PriorityScheduler};
use crate::stun::{
    DEFAULT_STUN_SERVERS, build_binding_request, classify_nat, is_stun_packet,
    parse_binding_response,
};

pub fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}

#[derive(Debug, Clone)]
pub struct StunProbeReport {
    pub nat_type: NatType,
    pub mapped_addrs: Vec<SocketAddr>,
    pub candidates: Vec<CandidateAddr>,
    pub stun_targets: Vec<SocketAddr>,
}

/// Guard owning the UDP reader background tasks for a `MuxUdpSocket`.
/// Dropping or shutting down this guard signals the reader loops to exit promptly
/// so the underlying UDP ports are released without lingering references.
#[must_use = "dropping MuxReaderGuard stops the UDP reader tasks"]
pub struct MuxReaderGuard {
    shutdown_tx: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl MuxReaderGuard {
    pub async fn shutdown(mut self) {
        let _ = self.shutdown_tx.send(true);
        for task in self.tasks.drain(..) {
            let _ = task.await;
        }
    }
}

impl Drop for MuxReaderGuard {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// Multiplexed IPv4 + optional IPv6 UDP socket sharing local ports across STUN probing,
/// UDP hole punching, Noise handshakes, and prioritized encrypted media/input frames.
pub struct MuxUdpSocket {
    v4: Arc<UdpSocket>,
    v6: Option<Arc<UdpSocket>>,
    v4_port: u16,
    v6_port: Option<u16>,
    pending_stun: Arc<Mutex<HashMap<[u8; 12], oneshot::Sender<SocketAddr>>>>,
    shutdown_tx: watch::Sender<bool>,
}

impl MuxUdpSocket {
    pub fn bind(preferred_port: u16) -> Result<Self, NetError> {
        let v4_std = bind_udp_v4(preferred_port).or_else(|_| bind_udp_v4(0))?;
        let v4_port = v4_std.local_addr()?.port();
        let v4 = Arc::new(UdpSocket::from_std(v4_std)?);

        let (v6, v6_port) = match bind_udp_v6(v4_port).or_else(|_| bind_udp_v6(0)) {
            Ok(sock6) => {
                let p6 = sock6.local_addr().ok().map(|a| a.port());
                match UdpSocket::from_std(sock6) {
                    Ok(u6) => (Some(Arc::new(u6)), p6),
                    Err(_) => (None, None),
                }
            }
            Err(_) => (None, None),
        };

        let (shutdown_tx, _) = watch::channel(false);

        Ok(Self {
            v4,
            v6,
            v4_port,
            v6_port,
            pending_stun: Arc::new(Mutex::new(HashMap::new())),
            shutdown_tx,
        })
    }

    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        self.pending_stun.lock().clear();
    }

    pub fn subscribe_shutdown(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    pub fn local_v4_port(&self) -> u16 {
        self.v4_port
    }

    pub fn local_v6_port(&self) -> Option<u16> {
        self.v6_port
    }

    pub async fn send_to(&self, addr: SocketAddr, data: &[u8]) -> Result<usize, NetError> {
        match addr {
            SocketAddr::V4(_) => Ok(self.v4.send_to(data, addr).await?),
            SocketAddr::V6(_) => {
                if let Some(ref s6) = self.v6 {
                    Ok(s6.send_to(data, addr).await?)
                } else {
                    Err(NetError::Io(std::io::Error::new(
                        std::io::ErrorKind::AddrNotAvailable,
                        "IPv6 UDP socket unavailable",
                    )))
                }
            }
        }
    }

    pub fn spawn_reader(&self, out_tx: mpsc::Sender<(SocketAddr, WirePacket)>) -> MuxReaderGuard {
        let mut tasks = Vec::with_capacity(2);
        let v4 = Arc::clone(&self.v4);
        let stun_map = Arc::clone(&self.pending_stun);
        let tx4 = out_tx.clone();
        let rx4 = self.subscribe_shutdown();
        tasks.push(tokio::spawn(async move {
            read_socket_loop(v4, stun_map, tx4, rx4).await;
        }));

        if let Some(ref v6) = self.v6 {
            let v6_clone = Arc::clone(v6);
            let stun_map = Arc::clone(&self.pending_stun);
            let rx6 = self.subscribe_shutdown();
            tasks.push(tokio::spawn(async move {
                read_socket_loop(v6_clone, stun_map, out_tx, rx6).await;
            }));
        }

        MuxReaderGuard {
            shutdown_tx: self.shutdown_tx.clone(),
            tasks,
        }
    }

    /// Sends a single lightweight STUN binding request to keep an existing NAT mapping warm.
    pub async fn send_stun_keepalive(&self, target: SocketAddr) {
        let mut tx_id = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut tx_id);
        let req = build_binding_request(tx_id);
        let _ = self.v4.send_to(&req, target).await;
    }

    /// Queries up to 4 STUN servers concurrently on the shared IPv4 socket within `timeout`.
    /// Never fails if offline: falls back gracefully to LAN/VirtualLAN/IPv6 candidates,
    /// and never drops already-received responses if another server's DNS/UDP times out.
    pub async fn probe_candidates(
        &self,
        stun_servers: &[String],
        timeout: Duration,
    ) -> StunProbeReport {
        const MAX_TOKEN_CANDIDATES: usize = 12;

        let local_cands = collect_local_candidates(self.v4_port, self.v6_port);
        let local_addrs: Vec<SocketAddr> = local_cands.iter().map(|c| c.addr).collect();

        let mut servers: Vec<String> = Vec::new();
        let raw_list: Vec<String> = if stun_servers.is_empty() {
            DEFAULT_STUN_SERVERS.iter().map(|s| (*s).to_string()).collect()
        } else {
            stun_servers.to_vec()
        };
        for s in raw_list {
            let trimmed = s.trim();
            if !trimmed.is_empty() && !servers.iter().any(|x| x.eq_ignore_ascii_case(trimmed)) {
                servers.push(trimmed.to_string());
                if servers.len() >= 4 {
                    break;
                }
            }
        }

        let deadline = tokio::time::Instant::now() + timeout;
        let probed_targets: Arc<Mutex<Vec<SocketAddr>>> = Arc::new(Mutex::new(Vec::new()));
        let (res_tx, mut res_rx) = mpsc::unbounded_channel::<Option<(SocketAddr, SocketAddr)>>();
        let total_tasks = servers.len();
        let mut probe_tasks: Vec<JoinHandle<()>> = Vec::with_capacity(total_tasks);

        for server in servers {
            let v4 = Arc::clone(&self.v4);
            let pending_stun = Arc::clone(&self.pending_stun);
            let probed = Arc::clone(&probed_targets);
            let tx_out = res_tx.clone();
            probe_tasks.push(tokio::spawn(async move {
                let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
                if rem.is_zero() {
                    let _ = tx_out.send(None);
                    return;
                }
                let Ok(Ok(mut addrs)) =
                    tokio::time::timeout(rem, tokio::net::lookup_host(&server)).await
                else {
                    let _ = tx_out.send(None);
                    return;
                };
                let Some(target) = addrs.find(|a| a.is_ipv4()) else {
                    let _ = tx_out.send(None);
                    return;
                };
                {
                    let mut seen = probed.lock();
                    if seen.contains(&target) {
                        let _ = tx_out.send(None);
                        return;
                    }
                    seen.push(target);
                }

                let mut tx_id = [0u8; 12];
                rand::thread_rng().fill_bytes(&mut tx_id);
                let req = build_binding_request(tx_id);
                let (otx, mut orx) = oneshot::channel();
                pending_stun.lock().insert(tx_id, otx);
                let _ = v4.send_to(&req, target).await;

                // Retry once after 350ms if the first UDP request is lost, while respecting deadline
                let retry_at = (tokio::time::Instant::now() + Duration::from_millis(350)).min(deadline);
                let first_wait = tokio::time::timeout_at(retry_at, &mut orx).await;
                let mapped_opt = match first_wait {
                    Ok(Ok(mapped)) => Some(mapped),
                    Ok(Err(_)) => None,
                    Err(_) => {
                        let rem2 = deadline.saturating_duration_since(tokio::time::Instant::now());
                        if rem2.is_zero() {
                            None
                        } else {
                            let _ = v4.send_to(&req, target).await;
                            tokio::time::timeout_at(deadline, &mut orx)
                                .await
                                .ok()
                                .and_then(Result::ok)
                        }
                    }
                };

                pending_stun.lock().remove(&tx_id);
                let _ = tx_out.send(mapped_opt.map(|m| (target, m)));
            }));
        }
        drop(res_tx);

        // Collect responses concurrently; once >= 2 independent STUN servers respond,
        // wait at most 250ms extra for remaining fast servers instead of stalling on a dead/slow DNS.
        let mut raw_mapped_addrs = Vec::new();
        let mut mapped_addrs = Vec::new();
        let mut stun_targets = Vec::new();
        let mut finished = 0usize;
        let mut wait_deadline = deadline;

        while finished < total_tasks {
            let rem = wait_deadline.saturating_duration_since(tokio::time::Instant::now());
            if rem.is_zero() {
                break;
            }
            match tokio::time::timeout(rem, res_rx.recv()).await {
                Ok(Some(Some((target, mapped)))) => {
                    finished += 1;
                    raw_mapped_addrs.push(mapped);
                    if !mapped_addrs.contains(&mapped) {
                        mapped_addrs.push(mapped);
                    }
                    if !stun_targets.contains(&target) {
                        stun_targets.push(target);
                    }
                    if raw_mapped_addrs.len() >= 2 {
                        let early = tokio::time::Instant::now() + Duration::from_millis(250);
                        if early < wait_deadline {
                            wait_deadline = early;
                        }
                    }
                }
                Ok(Some(None)) => {
                    finished += 1;
                }
                Ok(None) | Err(_) => break,
            }
        }

        // Drain any responses that arrived right as the timer elapsed
        while let Ok(item) = res_rx.try_recv() {
            if let Some((target, mapped)) = item {
                raw_mapped_addrs.push(mapped);
                if !mapped_addrs.contains(&mapped) {
                    mapped_addrs.push(mapped);
                }
                if !stun_targets.contains(&target) {
                    stun_targets.push(target);
                }
            }
        }
        for t in probe_tasks {
            t.abort();
        }

        let nat_type = classify_nat(&raw_mapped_addrs, &local_addrs);

        // Guarantee StunMapped and PublicIpv6 candidates always fit within MAX_TOKEN_CANDIDATES (12).
        let mut stun_cands: Vec<CandidateAddr> = Vec::new();
        for addr in &mapped_addrs {
            let cand = CandidateAddr {
                kind: CandidateKind::StunMapped,
                addr: *addr,
            };
            if !stun_cands.contains(&cand) {
                stun_cands.push(cand);
            }
        }
        stun_cands.truncate(4);

        let local_budget = MAX_TOKEN_CANDIDATES.saturating_sub(stun_cands.len());
        let mut prioritized_local = local_cands;
        prioritized_local.sort_by_key(|c| match c.kind {
            CandidateKind::PublicIpv6 => 0,
            CandidateKind::Direct => 1,
            CandidateKind::VirtualLan => 2,
            CandidateKind::Lan => 3,
            CandidateKind::StunMapped => 4,
        });
        prioritized_local.truncate(local_budget);

        let mut candidates = prioritized_local;
        for cand in stun_cands {
            if !candidates.contains(&cand) && candidates.len() < MAX_TOKEN_CANDIDATES {
                candidates.push(cand);
            }
        }

        StunProbeReport {
            nat_type,
            mapped_addrs,
            candidates,
            stun_targets,
        }
    }
}

async fn read_socket_loop(
    sock: Arc<UdpSocket>,
    pending_stun: Arc<Mutex<HashMap<[u8; 12], oneshot::Sender<SocketAddr>>>>,
    out_tx: mpsc::Sender<(SocketAddr, WirePacket)>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    if *shutdown_rx.borrow() {
        return;
    }
    let mut buf = vec![0u8; MAX_WIRE_PACKET_BYTES + 128];
    loop {
        let recv_res = tokio::select! {
            biased;
            _ = shutdown_rx.wait_for(|&stopped| stopped) => break,
            _ = out_tx.closed() => break,
            res = sock.recv_from(&mut buf) => res,
        };
        match recv_res {
            Ok((len, src)) => {
                let slice = &buf[..len];
                if is_stun_packet(slice) {
                    if let Some((tx_id, mapped)) = parse_binding_response(slice)
                        && let Some(waiter) = pending_stun.lock().remove(&tx_id) {
                            let _ = waiter.send(mapped);
                        }
                    continue;
                }
                if let Ok(pkt) = WirePacket::decode(slice) {
                    let send_ok = tokio::select! {
                        biased;
                        _ = shutdown_rx.wait_for(|&stopped| stopped) => false,
                        res = out_tx.send((src, pkt)) => res.is_ok(),
                    };
                    if !send_ok {
                        break;
                    }
                }
            }
            Err(e) => {
                // Ignore transient Windows ICMP Port Unreachable errors (WSAECONNRESET = 10054)
                if e.raw_os_error() == Some(10054)
                    || e.kind() == std::io::ErrorKind::ConnectionReset
                {
                    continue;
                }
                break;
            }
        }
    }
}

const UDP_SOCKET_BUFFER_BYTES: usize = 4 * 1024 * 1024;

fn tune_udp_buffers(sock: &Socket) {
    for size in [UDP_SOCKET_BUFFER_BYTES, 2 * 1024 * 1024, 1024 * 1024] {
        if sock.set_recv_buffer_size(size).is_ok() {
            break;
        }
    }
    for size in [UDP_SOCKET_BUFFER_BYTES, 2 * 1024 * 1024, 1024 * 1024] {
        if sock.set_send_buffer_size(size).is_ok() {
            break;
        }
    }
}

fn bind_udp_v4(port: u16) -> Result<StdUdpSocket, std::io::Error> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    tune_udp_buffers(&sock);
    sock.set_nonblocking(true)?;
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
    sock.bind(&addr.into())?;
    Ok(sock.into())
}

fn bind_udp_v6(port: u16) -> Result<StdUdpSocket, std::io::Error> {
    let sock = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    sock.set_only_v6(true)?;
    tune_udp_buffers(&sock);
    sock.set_nonblocking(true)?;
    let addr = SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), port);
    sock.bind(&addr.into())?;
    Ok(sock.into())
}

pub fn classify_socket_addr(addr: SocketAddr, from_punch: bool) -> NetPathKind {
    match addr.ip() {
        IpAddr::V6(_) => NetPathKind::DirectIpv6,
        IpAddr::V4(v4) => {
            let o = v4.octets();
            if o[0] == 100 && (64..=127).contains(&o[1]) {
                NetPathKind::VirtualLan
            } else if v4.is_loopback() || v4.is_private() {
                NetPathKind::Lan
            } else if from_punch {
                NetPathKind::StunPunched
            } else {
                NetPathKind::DirectIpv4
            }
        }
    }
}

/// Runs the prioritized outbound loop shared by Host peer links and Guest uplinks.
pub fn spawn_outbound_loop(
    session_id: u32,
    sock: Arc<MuxUdpSocket>,
    remote_addr: Arc<Mutex<SocketAddr>>,
    channel: Arc<Mutex<EncryptedChannel>>,
) -> mpsc::UnboundedSender<AppMessage> {
    spawn_outbound_loop_managed(session_id, sock, remote_addr, channel, None).0
}

pub(crate) fn spawn_outbound_loop_managed(
    session_id: u32,
    sock: Arc<MuxUdpSocket>,
    remote_addr: Arc<Mutex<SocketAddr>>,
    channel: Arc<Mutex<EncryptedChannel>>,
    pacing_bitrate_kbps: Option<Arc<AtomicU32>>,
) -> (mpsc::UnboundedSender<AppMessage>, JoinHandle<()>) {
    let (tx, mut rx) = mpsc::unbounded_channel::<AppMessage>();
    let mut shutdown_rx = sock.subscribe_shutdown();
    let handle = tokio::spawn(async move {
        let mut sched = PriorityScheduler::default();
        let mut last_kbps = 0u32;
        loop {
            if *shutdown_rx.borrow() {
                break;
            }
            if let Some(ref br) = pacing_bitrate_kbps {
                let kbps = br.load(Ordering::Relaxed);
                if kbps > 0 && kbps != last_kbps {
                    sched.set_target_bitrate_kbps(kbps);
                    last_kbps = kbps;
                }
            }
            while let Ok(msg) = rx.try_recv() {
                sched.enqueue(msg);
            }

            let now = std::time::Instant::now();
            match sched.pop_next(now) {
                PopDecision::Ready(msg) => {
                    if let Ok(plain) = msg.encode() {
                        let pkt_bytes = {
                            let mut ch = channel.lock();
                            ch.encrypt(&plain).ok().and_then(|(counter, ciphertext)| {
                                WirePacket::EncryptedFrame {
                                    session_id,
                                    counter,
                                    ciphertext,
                                }
                                .encode()
                                .ok()
                            })
                        };
                        if let Some(bytes) = pkt_bytes {
                            let addr = *remote_addr.lock();
                            let _ = sock.send_to(addr, &bytes).await;
                        }
                    }
                }
                PopDecision::WaitUntil(deadline) => {
                    let wait_dur = deadline.saturating_duration_since(now);
                    tokio::select! {
                        biased;
                        _ = shutdown_rx.wait_for(|&stopped| stopped) => break,
                        maybe_msg = rx.recv() => {
                            match maybe_msg {
                                Some(msg) => sched.enqueue(msg),
                                None => break,
                            }
                        }
                        _ = tokio::time::sleep(wait_dur) => {}
                    }
                }
                PopDecision::Empty => {
                    tokio::select! {
                        biased;
                        _ = shutdown_rx.wait_for(|&stopped| stopped) => break,
                        maybe_msg = rx.recv() => {
                            match maybe_msg {
                                Some(msg) => sched.enqueue(msg),
                                None => break,
                            }
                        }
                    }
                }
            }
        }
    });
    (tx, handle)
}
