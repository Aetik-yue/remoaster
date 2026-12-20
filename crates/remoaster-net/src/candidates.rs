use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};

use blake2::{Blake2s256, Digest};
use remoaster_proto::{CandidateAddr, CandidateKind};
use serde::{Deserialize, Serialize};

/// Rich local address descriptor for Host UI display so ordinary users can immediately tell
/// which IP to share with friends versus host-only VM/virtual adapters.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnnotatedLocalAddr {
    pub addr: SocketAddr,
    pub kind: CandidateKind,
    pub interface_name: String,
    pub label: String,
    pub hint: String,
    pub recommended: bool,
    pub is_virtual_noise: bool,
}

/// Queries the OS routing table (zero network packets sent) to find the local IPv4 address
/// associated with the active default outbound route (Wi-Fi / Ethernet).
fn detect_outbound_ipv4() -> Option<Ipv4Addr> {
    for probe in ["223.5.5.5:80", "119.29.29.29:80", "1.1.1.1:80"] {
        let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
            return None;
        };
        if sock.connect(probe).is_ok()
            && let Ok(SocketAddr::V4(local)) = sock.local_addr()
        {
            let ip = *local.ip();
            if !is_unusable_ipv4(ip) {
                return Some(ip);
            }
        }
    }
    None
}

/// Queries the OS routing table (zero network packets sent) to find the preferred global IPv6 address.
fn detect_outbound_ipv6() -> Option<Ipv6Addr> {
    for probe in ["[2400:3200::1]:80", "[2606:4700:4700::1111]:80"] {
        let Ok(sock) = UdpSocket::bind("[::]:0") else {
            return None;
        };
        if sock.connect(probe).is_ok()
            && let Ok(SocketAddr::V6(local)) = sock.local_addr()
        {
            let ip = *local.ip();
            if is_global_unicast_ipv6(ip) {
                return Some(ip);
            }
        }
    }
    None
}

fn is_unusable_ipv4(v4: Ipv4Addr) -> bool {
    if v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() || v4.is_multicast() {
        return true;
    }
    let o = v4.octets();
    // Skip proxy TUN fake-ip range 198.18.0.0/15
    o[0] == 198 && (o[1] == 18 || o[1] == 19)
}

/// Detects remote mesh/virtual-LAN tools (Tailscale, ZeroTier, Radmin, WireGuard, EasyTier, Hamachi).
fn detect_mesh_vpn_tool(iface_name_lower: &str, v4: Ipv4Addr) -> Option<&'static str> {
    let o = v4.octets();
    if iface_name_lower.contains("tailscale") {
        return Some("Tailscale");
    }
    if iface_name_lower.contains("zerotier") {
        return Some("ZeroTier");
    }
    if iface_name_lower.contains("radmin") {
        return Some("Radmin VPN");
    }
    if iface_name_lower.contains("hamachi") {
        return Some("Hamachi");
    }
    if iface_name_lower.contains("easytier") {
        return Some("EasyTier");
    }
    if iface_name_lower.contains("wireguard") || iface_name_lower.starts_with("wg") {
        return Some("WireGuard");
    }
    if o[0] == 100 && (64..=127).contains(&o[1]) {
        return Some("异地组网");
    }
    if o[0] == 25 || o[0] == 26 {
        return Some("异地组网");
    }
    None
}

/// Detects host-only VM / container / Hyper-V / WSL / proxy TUN adapters that remote friends
/// on other computers cannot connect to.
fn detect_local_virtual_noise(iface_name_lower: &str) -> Option<&'static str> {
    if iface_name_lower.contains("vmware") || iface_name_lower.contains("vmnet") {
        return Some("VMware 虚拟机网卡");
    }
    if iface_name_lower.contains("virtualbox") || iface_name_lower.contains("vbox") {
        return Some("VirtualBox 虚拟机网卡");
    }
    if iface_name_lower.contains("wsl") {
        return Some("WSL 内部虚拟网卡");
    }
    if iface_name_lower.contains("vethernet")
        || iface_name_lower.contains("hyper-v")
        || iface_name_lower.contains("default switch")
    {
        return Some("Hyper-V 内部虚拟网卡");
    }
    if iface_name_lower.contains("docker")
        || iface_name_lower.contains("podman")
        || iface_name_lower.starts_with("br-")
        || iface_name_lower.starts_with("veth")
    {
        return Some("容器内部网卡");
    }
    if iface_name_lower.contains("clash")
        || iface_name_lower.contains("mihomo")
        || iface_name_lower.contains("flclash")
        || iface_name_lower.contains("sing-box")
        || iface_name_lower.contains("singbox")
        || iface_name_lower.contains("verge")
        || iface_name_lower.contains("wintun")
        || iface_name_lower.contains("meta")
    {
        return Some("代理软件虚拟网卡");
    }
    if iface_name_lower.contains("bluetooth")
        || iface_name_lower.contains("蓝牙")
        || iface_name_lower.contains("npcap")
        || iface_name_lower.contains("loopback")
        || iface_name_lower.contains("teredo")
        || iface_name_lower.contains("isatap")
        || iface_name_lower.contains("tap-windows")
        || iface_name_lower.contains("本地连接*")
        || iface_name_lower.contains("local area connection*")
    {
        return Some("系统/虚拟辅助网卡");
    }
    None
}

fn friendly_physical_lan_label(iface_name: &str, iface_lower: &str, is_primary: bool) -> String {
    let medium = if iface_lower.contains("wi-fi")
        || iface_lower.contains("wifi")
        || iface_lower.contains("wlan")
        || iface_lower.contains("无线")
    {
        "Wi-Fi 局域网"
    } else if iface_lower.contains("以太网") || iface_lower.contains("ethernet") {
        "有线局域网"
    } else if iface_name.trim().is_empty() {
        "局域网地址"
    } else {
        "局域网地址"
    };
    if is_primary {
        medium.to_string()
    } else {
        format!("备用{medium}")
    }
}

fn classify_annotated_entries(
    raw_ifaces: Vec<(String, IpAddr)>,
    v4_port: u16,
    v6_port: Option<u16>,
    outbound_v4: Option<Ipv4Addr>,
    outbound_v6: Option<Ipv6Addr>,
) -> Vec<AnnotatedLocalAddr> {
    // First pass: check if outbound_v4 actually belongs to a non-noise physical LAN interface;
    // otherwise elect the first clean private IPv4 as primary LAN.
    let mut primary_v4: Option<Ipv4Addr> = None;
    if let Some(ov4) = outbound_v4 {
        let is_clean = raw_ifaces.iter().any(|(name, ip)| {
            *ip == IpAddr::V4(ov4)
                && !is_unusable_ipv4(ov4)
                && detect_local_virtual_noise(&name.to_ascii_lowercase()).is_none()
                && detect_mesh_vpn_tool(&name.to_ascii_lowercase(), ov4).is_none()
        });
        if is_clean {
            primary_v4 = Some(ov4);
        }
    }
    if primary_v4.is_none() {
        for (name, ip) in &raw_ifaces {
            if let IpAddr::V4(v4) = *ip {
                let lower = name.to_ascii_lowercase();
                if !is_unusable_ipv4(v4)
                    && v4.is_private()
                    && detect_local_virtual_noise(&lower).is_none()
                    && detect_mesh_vpn_tool(&lower, v4).is_none()
                {
                    primary_v4 = Some(v4);
                    break;
                }
            }
        }
    }

    let mut items: Vec<(u8, AnnotatedLocalAddr)> = Vec::new();
    let mut seen_addrs: Vec<SocketAddr> = Vec::new();
    let mut marked_primary_v6 = false;

    for (iface_name, ip) in raw_ifaces {
        let lower = iface_name.to_ascii_lowercase();
        match ip {
            IpAddr::V4(v4) => {
                if is_unusable_ipv4(v4) {
                    continue;
                }
                let sock_addr = SocketAddr::new(IpAddr::V4(v4), v4_port);
                if seen_addrs.contains(&sock_addr) {
                    continue;
                }
                seen_addrs.push(sock_addr);

                if let Some(tool) = detect_mesh_vpn_tool(&lower, v4) {
                    items.push((
                        1,
                        AnnotatedLocalAddr {
                            addr: sock_addr,
                            kind: CandidateKind::VirtualLan,
                            interface_name: iface_name,
                            label: format!("虚拟局域网 ({tool})"),
                            hint: "异地组网直连 · 双方加入同一虚拟组网后填入此地址即可跨网直连"
                                .into(),
                            recommended: primary_v4.is_none(),
                            is_virtual_noise: false,
                        },
                    ));
                } else if let Some(noise_label) = detect_local_virtual_noise(&lower) {
                    items.push((
                        9,
                        AnnotatedLocalAddr {
                            addr: sock_addr,
                            kind: CandidateKind::Lan,
                            interface_name: iface_name,
                            label: noise_label.into(),
                            hint: "仅本机虚拟机、容器或代理软件内部使用，其他电脑的好友无法连接此地址"
                                .into(),
                            recommended: false,
                            is_virtual_noise: true,
                        },
                    ));
                } else if v4.is_private() {
                    let is_primary = primary_v4 == Some(v4);
                    let label = friendly_physical_lan_label(&iface_name, &lower, is_primary);
                    let hint = if is_primary {
                        "同路由器、同宿舍或同校园网内网好友首选，直连延迟最低、画质最稳".into()
                    } else {
                        "本机其他物理网卡地址；若上方推荐地址连不上，可让同局域网好友尝试此地址"
                            .into()
                    };
                    items.push((
                        if is_primary { 0 } else { 4 },
                        AnnotatedLocalAddr {
                            addr: sock_addr,
                            kind: CandidateKind::Lan,
                            interface_name: iface_name,
                            label,
                            hint,
                            recommended: is_primary,
                            is_virtual_noise: false,
                        },
                    ));
                } else {
                    items.push((
                        3,
                        AnnotatedLocalAddr {
                            addr: sock_addr,
                            kind: CandidateKind::Direct,
                            interface_name: iface_name,
                            label: "公网 IPv4".into(),
                            hint: "公网直连地址 · 若路由器或光猫已放行端口，异地好友可直接连入"
                                .into(),
                            recommended: false,
                            is_virtual_noise: false,
                        },
                    ));
                }
            }
            IpAddr::V6(v6) => {
                let Some(p6) = v6_port else {
                    continue;
                };
                if !is_global_unicast_ipv6(v6) {
                    continue;
                }
                if detect_local_virtual_noise(&lower).is_some() {
                    continue;
                }
                let sock_addr = SocketAddr::new(IpAddr::V6(v6), p6);
                if seen_addrs.contains(&sock_addr) {
                    continue;
                }
                seen_addrs.push(sock_addr);

                let is_preferred_v6 = outbound_v6 == Some(v6)
                    || (outbound_v6.is_none() && !marked_primary_v6);
                if is_preferred_v6 {
                    marked_primary_v6 = true;
                }
                items.push((
                    if is_preferred_v6 { 2 } else { 5 },
                    AnnotatedLocalAddr {
                        addr: sock_addr,
                        kind: CandidateKind::PublicIpv6,
                        interface_name: iface_name,
                        label: if is_preferred_v6 {
                            "公网 IPv6".into()
                        } else {
                            "备用公网 IPv6".into()
                        },
                        hint: "跨省/异地直连 · 双方均有公网 IPv6 时可直接连接（部分校园网或路由器可能屏蔽入站）"
                            .into(),
                        recommended: is_preferred_v6 && primary_v4.is_none(),
                        is_virtual_noise: false,
                    },
                ));
            }
        }
    }

    items.sort_by_key(|(prio, item)| (*prio, item.addr.to_string()));
    items.into_iter().map(|(_, item)| item).collect()
}

/// Collects human-annotated local addresses (including hidden host-only VM adapters flagged as
/// `is_virtual_noise = true`) for the Host UI.
pub fn collect_annotated_local_addrs(
    v4_port: u16,
    v6_port: Option<u16>,
) -> Vec<AnnotatedLocalAddr> {
    let Ok(addrs) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let raw_ifaces: Vec<(String, IpAddr)> = addrs
        .into_iter()
        .map(|iface| {
            let ip = iface.ip();
            (iface.name, ip)
        })
        .collect();
    let outbound_v4 = detect_outbound_ipv4();
    let outbound_v6 = v6_port.and_then(|_| detect_outbound_ipv6());
    classify_annotated_entries(raw_ifaces, v4_port, v6_port, outbound_v4, outbound_v6)
}

/// Collects clean, routable local candidates (excluding host-only VMware/VirtualBox/WSL/Docker/proxy
/// virtual noise) for `RM1:H:` invite tokens and direct connection racing.
pub fn collect_local_candidates(v4_port: u16, v6_port: Option<u16>) -> Vec<CandidateAddr> {
    let annotated = collect_annotated_local_addrs(v4_port, v6_port);
    let mut out: Vec<CandidateAddr> = annotated
        .into_iter()
        .filter(|a| !a.is_virtual_noise)
        .map(|a| CandidateAddr {
            kind: a.kind,
            addr: a.addr,
        })
        .collect();
    out.truncate(10);
    out
}

fn is_global_unicast_ipv6(v6: Ipv6Addr) -> bool {
    if v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() {
        return false;
    }
    let segs = v6.segments();
    let seg0 = segs[0];
    // Skip fe80::/10 link-local and fc00::/7 ULA
    if (seg0 & 0xffc0) == 0xfe80 || (seg0 & 0xfe00) == 0xfc00 {
        return false;
    }
    // Skip deprecated transition addresses (Teredo 2001:0000::/32, 6to4 2002::/16)
    if (seg0 == 0x2001 && segs[1] == 0x0000) || seg0 == 0x2002 {
        return false;
    }
    // Skip documentation prefix 2001:db8::/32
    if seg0 == 0x2001 && segs[1] == 0x0db8 {
        return false;
    }
    true
}

pub fn compute_punch_mac(room_salt: &[u8; 16], sender_pubkey: &[u8; 32], seq: u32) -> [u8; 16] {
    let mut hasher = Blake2s256::new();
    hasher.update(b"remoaster-punch-v1");
    hasher.update(room_salt);
    hasher.update(sender_pubkey);
    hasher.update(seq.to_be_bytes());
    let digest = hasher.finalize();
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    out
}

/// Derives deterministic, room-isolated EasyTier relay credentials from a `RM1:H:` token's
/// `room_salt` and `host_pubkey` without changing the wire token format.
pub fn derive_relay_credentials(room_salt: &[u8; 16], host_pubkey: &[u8; 32]) -> (String, String) {
    let mut hasher = Blake2s256::new();
    hasher.update(b"remoaster-et-relay-v1");
    hasher.update(room_salt);
    hasher.update(host_pubkey);
    let digest = hasher.finalize();
    let mut name = String::with_capacity(19);
    name.push_str("rm-");
    for b in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut name, "{b:02x}");
    }
    let mut secret = String::with_capacity(32);
    for b in &digest[8..24] {
        use std::fmt::Write;
        let _ = write!(&mut secret, "{b:02x}");
    }
    (name, secret)
}

/// Derives a collision-resistant EasyTier virtual IPv4 host octet in `2..=254` from a peer pubkey.
pub fn derive_relay_guest_octet(guest_pubkey: &[u8; 32]) -> u8 {
    let mut hasher = Blake2s256::new();
    hasher.update(b"remoaster-et-ip-v1");
    hasher.update(guest_pubkey);
    let digest = hasher.finalize();
    2 + (digest[0] % 253)
}

/// Returns the best non-loopback, non-fake-IP, non-VM local IPv4 address for EasyTier no-tun subnet mapping.
pub fn pick_primary_local_ipv4() -> Option<Ipv4Addr> {
    let annotated = collect_annotated_local_addrs(1, None);
    if let Some(best) = annotated
        .iter()
        .find(|a| !a.is_virtual_noise && a.addr.is_ipv4() && a.kind == CandidateKind::Lan)
        && let IpAddr::V4(v4) = best.addr.ip()
    {
        return Some(v4);
    }
    if let Some(any_clean) = annotated.iter().find(|a| !a.is_virtual_noise && a.addr.is_ipv4())
        && let IpAddr::V4(v4) = any_clean.addr.ip()
    {
        return Some(v4);
    }
    if let Some(fallback) = annotated.iter().find(|a| a.addr.is_ipv4())
        && let IpAddr::V4(v4) = fallback.addr.ip()
    {
        return Some(v4);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_deprecated_and_non_global_ipv6_prefixes() {
        assert!(!is_global_unicast_ipv6("fe80::1".parse().unwrap()));
        assert!(!is_global_unicast_ipv6("fc00::1".parse().unwrap()));
        assert!(!is_global_unicast_ipv6("2001:0::1".parse().unwrap())); // Teredo
        assert!(!is_global_unicast_ipv6("2002:c0a8:101::1".parse().unwrap())); // 6to4
        assert!(!is_global_unicast_ipv6("2001:db8::1".parse().unwrap())); // Documentation
        assert!(is_global_unicast_ipv6("240e:3b0:10:20::1".parse().unwrap()));
        assert!(is_global_unicast_ipv6("2409:8900::1".parse().unwrap()));
    }

    #[test]
    fn classifies_physical_lan_as_recommended_and_hides_vm_noise_adapters() {
        let ifaces = vec![
            (
                "VMware Network Adapter VMnet8".to_string(),
                IpAddr::V4(Ipv4Addr::new(192, 168, 124, 1)),
            ),
            (
                "VMware Network Adapter VMnet1".to_string(),
                IpAddr::V4(Ipv4Addr::new(192, 168, 15, 1)),
            ),
            (
                "vEthernet (WSL (Hyper-V firewall))".to_string(),
                IpAddr::V4(Ipv4Addr::new(172, 22, 160, 1)),
            ),
            (
                "FlClash".to_string(),
                IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1)),
            ),
            (
                "以太网 3".to_string(),
                IpAddr::V4(Ipv4Addr::new(10, 244, 166, 192)),
            ),
            (
                "WLAN".to_string(),
                IpAddr::V4(Ipv4Addr::new(192, 168, 1, 88)),
            ),
            (
                "Tailscale".to_string(),
                IpAddr::V4(Ipv4Addr::new(100, 88, 12, 34)),
            ),
            (
                "以太网 3".to_string(),
                IpAddr::V6("240e:3b0:10:20::1".parse().unwrap()),
            ),
        ];

        let annotated = classify_annotated_entries(
            ifaces,
            47891,
            Some(47891),
            Some(Ipv4Addr::new(10, 244, 166, 192)),
            Some("240e:3b0:10:20::1".parse().unwrap()),
        );

        // Proxy fake-ip 198.18.0.1 is completely dropped
        assert!(!annotated.iter().any(|a| a.addr.ip() == IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1))));

        // Primary active outbound LAN is first and recommended
        let first = &annotated[0];
        assert_eq!(first.addr, "10.244.166.192:47891".parse().unwrap());
        assert!(first.recommended);
        assert!(!first.is_virtual_noise);
        assert_eq!(first.label, "有线局域网");

        // Tailscale VirtualLan and PublicIpv6 are clean and non-noise
        let ts = annotated
            .iter()
            .find(|a| a.kind == CandidateKind::VirtualLan)
            .expect("Tailscale virtual LAN should be present");
        assert!(!ts.is_virtual_noise);
        assert!(ts.label.contains("Tailscale"));

        let v6 = annotated
            .iter()
            .find(|a| a.kind == CandidateKind::PublicIpv6)
            .expect("Public IPv6 should be present");
        assert!(!v6.is_virtual_noise);
        assert_eq!(v6.label, "公网 IPv6");

        // Secondary physical Wi-Fi is non-noise, non-primary
        let wifi = annotated
            .iter()
            .find(|a| a.addr.ip() == IpAddr::V4(Ipv4Addr::new(192, 168, 1, 88)))
            .expect("secondary Wi-Fi LAN should be present");
        assert!(!wifi.is_virtual_noise);
        assert!(!wifi.recommended);
        assert!(wifi.label.contains("Wi-Fi"));

        // VMware VMnet1, VMnet8, WSL vEthernet are all marked as virtual noise
        let noise: Vec<&AnnotatedLocalAddr> = annotated.iter().filter(|a| a.is_virtual_noise).collect();
        assert_eq!(noise.len(), 3);
        assert!(noise.iter().all(|a| !a.recommended));
    }
}
