use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use remoaster_net::{
    derive_relay_credentials, derive_relay_guest_octet, pick_primary_local_ipv4,
};
use remoaster_proto::{CandidateKind, ConnectToken, DEFAULT_STREAM_PORT};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

/// Verified community EasyTier public relay peers (used only as fallback when direct P2P fails).
/// Users can override or add faster domestic / self-hosted nodes in Settings at any time.
pub const DEFAULT_PUBLIC_RELAY_PEERS: &[&str] = &[
    "tcp://161.33.207.13:51010",
    "tcp://225284.xyz:11010",
    "udp://225284.xyz:11010",
];

const RELAY_HOST_VIRTUAL_IP: &str = "10.144.220.1/24";
const RELAY_HOST_MAPPED_IP: &str = "10.144.221.1";

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayConfig {
    pub enabled: bool,
    pub custom_peers: Vec<String>,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            custom_peers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayStatusSnapshot {
    pub available: bool,
    pub enabled: bool,
    pub host_active: bool,
    pub host_message: String,
    pub guest_active: bool,
    pub default_peers: Vec<String>,
    pub custom_peers: Vec<String>,
    pub active_peer_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectProgressEvent {
    pub stage: String,
    pub message: String,
}

pub fn relay_config_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("relay_config.json"))
}

pub fn load_relay_config(app: &AppHandle) -> RelayConfig {
    if let Ok(path) = relay_config_path(app)
        && let Ok(raw) = std::fs::read_to_string(path)
        && let Ok(mut parsed) = serde_json::from_str::<RelayConfig>(&raw)
    {
        parsed.custom_peers = normalize_peer_list(&parsed.custom_peers);
        return parsed;
    }
    RelayConfig::default()
}

pub fn save_relay_config(app: &AppHandle, mut cfg: RelayConfig) -> Result<RelayConfig, String> {
    cfg.custom_peers = normalize_peer_list(&cfg.custom_peers);
    let path = relay_config_path(app)?;
    let raw = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
    std::fs::write(path, raw).map_err(|e| e.to_string())?;
    Ok(cfg)
}

/// Validates and normalizes peer URIs so user input can never inject CLI flags.
pub fn normalize_peer_list(inputs: &[String]) -> Vec<String> {
    let allowed_schemes = ["tcp://", "udp://", "ws://", "wss://", "quic://", "wg://"];
    let mut out = Vec::new();
    for raw in inputs {
        for piece in raw.split(|c: char| c == ',' || c == ';' || c.is_whitespace()) {
            let trimmed = piece.trim();
            if trimmed.is_empty() || trimmed.starts_with('-') {
                continue;
            }
            let lower = trimmed.to_ascii_lowercase();
            let valid = allowed_schemes.iter().any(|s| lower.starts_with(s))
                && trimmed.len() > 8
                && trimmed.chars().all(|c| !c.is_control());
            if valid && !out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(trimmed)) {
                out.push(trimmed.to_string());
                if out.len() >= 8 {
                    return out;
                }
            }
        }
    }
    out
}

pub fn effective_peers(cfg: &RelayConfig) -> Vec<String> {
    if !cfg.custom_peers.is_empty() {
        cfg.custom_peers.clone()
    } else {
        DEFAULT_PUBLIC_RELAY_PEERS
            .iter()
            .map(|s| (*s).to_string())
            .collect()
    }
}

/// Locates the bundled driverless EasyTier binary (installed resource dir, next to exe, or dev tree).
pub fn resolve_easytier_exe(app: Option<&AppHandle>) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(handle) = app
        && let Ok(res_dir) = handle.path().resource_dir()
    {
        candidates.push(res_dir.join("easytier").join("easytier-core.exe"));
        candidates.push(res_dir.join("resources").join("easytier").join("easytier-core.exe"));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("easytier").join("easytier-core.exe"));
        candidates.push(dir.join("resources").join("easytier").join("easytier-core.exe"));
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    candidates.push(manifest_dir.join("resources").join("easytier").join("easytier-core.exe"));

    candidates.into_iter().find(|p| p.is_file())
}

/// Extracts Host's actual UDP listening port from its invite token (ignoring NAT-mapped STUN ports).
pub fn extract_host_stream_port(host_token: &ConnectToken) -> u16 {
    for target_kind in [
        CandidateKind::Lan,
        CandidateKind::VirtualLan,
        CandidateKind::Direct,
        CandidateKind::PublicIpv6,
    ] {
        if let Some(c) = host_token.candidates.iter().find(|c| c.kind == target_kind) {
            return c.addr.port();
        }
    }
    DEFAULT_STREAM_PORT
}

/// Picks a free local loopback UDP port for EasyTier `--port-forward`.
pub fn allocate_local_udp_port() -> Result<u16, String> {
    let sock = UdpSocket::bind("127.0.0.1:0")
        .map_err(|e| format!("无法分配本地转发端口: {e}"))?;
    sock.local_addr()
        .map(|a| a.port())
        .map_err(|e| format!("无法读取本地转发端口: {e}"))
}

pub fn build_host_relay_args(
    room_salt: &[u8; 16],
    host_pubkey: &[u8; 32],
    primary_ipv4: Ipv4Addr,
    peers: &[String],
) -> Vec<String> {
    let (net_name, net_secret) = derive_relay_credentials(room_salt, host_pubkey);
    let mut args = vec![
        "--no-tun".to_string(),
        "true".to_string(),
        "--rpc-portal".to_string(),
        "0".to_string(),
        "--no-listener".to_string(),
        "--network-name".to_string(),
        net_name,
        "--network-secret".to_string(),
        net_secret,
        "--ipv4".to_string(),
        RELAY_HOST_VIRTUAL_IP.to_string(),
        "-n".to_string(),
        format!("{primary_ipv4}/32->{RELAY_HOST_MAPPED_IP}/32"),
        "--latency-first".to_string(),
        "true".to_string(),
    ];
    for p in peers {
        args.push("-p".to_string());
        args.push(p.clone());
    }
    args
}

pub fn build_guest_relay_args(
    room_salt: &[u8; 16],
    host_pubkey: &[u8; 32],
    guest_pubkey: &[u8; 32],
    local_fwd_port: u16,
    host_stream_port: u16,
    peers: &[String],
) -> Vec<String> {
    let (net_name, net_secret) = derive_relay_credentials(room_salt, host_pubkey);
    let guest_octet = derive_relay_guest_octet(guest_pubkey);
    let mut args = vec![
        "--no-tun".to_string(),
        "true".to_string(),
        "--rpc-portal".to_string(),
        "0".to_string(),
        "--no-listener".to_string(),
        "--network-name".to_string(),
        net_name,
        "--network-secret".to_string(),
        net_secret,
        "--ipv4".to_string(),
        format!("10.144.220.{guest_octet}/24"),
        "--port-forward".to_string(),
        format!("udp://127.0.0.1:{local_fwd_port}/{RELAY_HOST_MAPPED_IP}:{host_stream_port}"),
        "--latency-first".to_string(),
        "true".to_string(),
    ];
    for p in peers {
        args.push("-p".to_string());
        args.push(p.clone());
    }
    args
}

pub struct RelayProcessGuard {
    child: Child,
    pub local_forward_addr: Option<SocketAddr>,
}

impl RelayProcessGuard {
    fn spawn(
        exe_path: &Path,
        args: &[String],
        local_forward_addr: Option<SocketAddr>,
    ) -> Result<Self, String> {
        let mut cmd = Command::new(exe_path);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(parent) = exe_path.parent() {
            cmd.current_dir(parent);
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动内置备用通道组件失败: {e}"))?;

        // Give the binary a short beat to fail fast on missing DLLs or bad flags.
        std::thread::sleep(Duration::from_millis(160));
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("内置备用通道组件意外退出 (状态码: {status})"));
        }

        Ok(Self {
            child,
            local_forward_addr,
        })
    }

    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    #[cfg(test)]
    pub(crate) fn spawn_for_test(exe_path: &Path, args: &[String]) -> Result<Self, String> {
        Self::spawn(exe_path, args, None)
    }

    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let deadline = std::time::Instant::now() + Duration::from_millis(800);
        while std::time::Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) | Err(_) => return,
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }
}

impl Drop for RelayProcessGuard {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn start_host_relay(
    app: Option<&AppHandle>,
    room_salt: &[u8; 16],
    host_pubkey: &[u8; 32],
    cfg: &RelayConfig,
) -> Result<RelayProcessGuard, String> {
    let exe = resolve_easytier_exe(app)
        .ok_or_else(|| "未找到内置备用通道组件 (easytier-core.exe)".to_string())?;
    let primary_ip = pick_primary_local_ipv4()
        .ok_or_else(|| "未检测到可用的本地 IPv4 网卡地址".to_string())?;
    let peers = effective_peers(cfg);
    if peers.is_empty() {
        return Err("没有可用的备用中继节点地址".to_string());
    }
    let args = build_host_relay_args(room_salt, host_pubkey, primary_ip, &peers);
    RelayProcessGuard::spawn(&exe, &args, None)
}

pub fn start_guest_relay(
    app: Option<&AppHandle>,
    host_token: &ConnectToken,
    guest_pubkey: &[u8; 32],
    cfg: &RelayConfig,
) -> Result<RelayProcessGuard, String> {
    let exe = resolve_easytier_exe(app)
        .ok_or_else(|| "未找到内置备用通道组件 (easytier-core.exe)".to_string())?;
    let peers = effective_peers(cfg);
    if peers.is_empty() {
        return Err("没有可用的备用中继节点地址".to_string());
    }
    let fwd_port = allocate_local_udp_port()?;
    let host_stream_port = extract_host_stream_port(host_token);
    let args = build_guest_relay_args(
        &host_token.room_salt,
        &host_token.pubkey,
        guest_pubkey,
        fwd_port,
        host_stream_port,
        &peers,
    );
    let fwd_addr = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), fwd_port);
    RelayProcessGuard::spawn(&exe, &args, Some(fwd_addr))
}

#[cfg(test)]
mod tests {
    use super::*;
    use remoaster_proto::{CandidateAddr, NatType, TokenRole};

    #[test]
    fn peer_normalization_rejects_cli_injection_and_deduplicates() {
        let raw = vec![
            "tcp://161.33.207.13:51010, --no-listener  udp://225284.xyz:11010".into(),
            "TCP://161.33.207.13:51010".into(),
            "http://not-allowed:80".into(),
            "".into(),
        ];
        let norm = normalize_peer_list(&raw);
        assert_eq!(
            norm,
            vec!["tcp://161.33.207.13:51010", "udp://225284.xyz:11010"]
        );
    }

    #[test]
    fn extract_stream_port_skips_stun_mapped_port() {
        let tok = ConnectToken {
            role: TokenRole::Host,
            nat_type: NatType::Symmetric,
            requires_pin: false,
            seat_hint: None,
            pubkey: [1; 32],
            room_salt: [2; 16],
            candidates: vec![
                CandidateAddr {
                    kind: CandidateKind::StunMapped,
                    addr: "222.178.10.177:6578".parse().unwrap(),
                },
                CandidateAddr {
                    kind: CandidateKind::Lan,
                    addr: "192.168.1.50:47899".parse().unwrap(),
                },
            ],
        };
        assert_eq!(extract_host_stream_port(&tok), 47899);
    }

    #[test]
    fn relay_args_use_driverless_no_tun_and_no_listener() {
        let salt = [7u8; 16];
        let hpk = [8u8; 32];
        let gpk = [9u8; 32];
        let peers = vec!["tcp://161.33.207.13:51010".to_string()];

        let h_args = build_host_relay_args(&salt, &hpk, Ipv4Addr::new(192, 168, 1, 5), &peers);
        assert!(h_args.windows(2).any(|w| w == ["--no-tun", "true"]));
        assert!(h_args.contains(&"--no-listener".to_string()));
        assert!(h_args.contains(&"192.168.1.5/32->10.144.221.1/32".to_string()));

        let g_args = build_guest_relay_args(&salt, &hpk, &gpk, 55555, 47891, &peers);
        assert!(g_args.windows(2).any(|w| w == ["--no-tun", "true"]));
        assert!(g_args.contains(&"--no-listener".to_string()));
        assert!(g_args.contains(&"udp://127.0.0.1:55555/10.144.221.1:47891".to_string()));
        // Credentials must match across Host and Guest
        let h_name = &h_args[h_args.iter().position(|x| x == "--network-name").unwrap() + 1];
        let g_name = &g_args[g_args.iter().position(|x| x == "--network-name").unwrap() + 1];
        assert_eq!(h_name, g_name);
    }

    #[tokio::test]
    async fn bundled_easytier_sidecar_spawns_and_forwards_udp_end_to_end() {
        let Some(exe) = resolve_easytier_exe(None) else {
            panic!("bundled easytier-core.exe missing from resources/easytier/");
        };
        let primary_ip = pick_primary_local_ipv4().expect("expected non-loopback IPv4");
        let host_udp = tokio::net::UdpSocket::bind("0.0.0.0:0").await.unwrap();
        let host_port = host_udp.local_addr().unwrap().port();
        let fwd_port = allocate_local_udp_port().unwrap();
        let salt = [0x42u8; 16];
        let hpk = [0x11u8; 32];
        let gpk = [0x22u8; 32];
        let listener_port = {
            let t = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
            t.local_addr().unwrap().port()
        };

        // Run Host with a local TCP listener solely so the test verifies bidirectional UDP
        // forwarding offline/deterministically without stressing public nodes in CI.
        let (net_name, net_secret) = derive_relay_credentials(&salt, &hpk);
        let h_args = vec![
            "--no-tun".into(), "true".into(),
            "--rpc-portal".into(), "0".into(),
            "--network-name".into(), net_name,
            "--network-secret".into(), net_secret,
            "--ipv4".into(), RELAY_HOST_VIRTUAL_IP.into(),
            "-l".into(), format!("tcp://0.0.0.0:{listener_port}"),
            "-n".into(), format!("{primary_ip}/32->{RELAY_HOST_MAPPED_IP}/32"),
            "--latency-first".into(), "true".into(),
        ];
        let _host_guard = RelayProcessGuard::spawn(&exe, &h_args, None).unwrap();

        let peer_url = vec![format!("tcp://{primary_ip}:{listener_port}")];
        let g_args = build_guest_relay_args(&salt, &hpk, &gpk, fwd_port, host_port, &peer_url);
        let _guest_guard = RelayProcessGuard::spawn(&exe, &g_args, Some(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), fwd_port))).unwrap();

        let guest_udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), fwd_port);
        let mut echoed = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut h_buf = [0u8; 128];
        let mut g_buf = [0u8; 128];

        while tokio::time::Instant::now() < deadline && !echoed {
            let _ = guest_udp.send_to(b"RM-PING", target).await;
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(120)) => {}
                res = host_udp.recv_from(&mut h_buf) => {
                    if let Ok((n, src)) = res {
                        let mut reply = b"RM-ECHO:".to_vec();
                        reply.extend_from_slice(&h_buf[..n]);
                        let _ = host_udp.send_to(&reply, src).await;
                    }
                }
                res = guest_udp.recv_from(&mut g_buf) => {
                    if let Ok((n, _)) = res && &g_buf[..n] == b"RM-ECHO:RM-PING" {
                        echoed = true;
                    }
                }
            }
        }
        assert!(echoed, "expected bidirectional UDP echo via driverless EasyTier sidecar");
    }
}
