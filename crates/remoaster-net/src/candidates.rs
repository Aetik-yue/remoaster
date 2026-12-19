use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use blake2::{Blake2s256, Digest};
use remoaster_proto::{CandidateAddr, CandidateKind};

pub fn collect_local_candidates(v4_port: u16, v6_port: Option<u16>) -> Vec<CandidateAddr> {
    let Ok(addrs) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for iface in addrs {
        let name_lower = iface.name.to_ascii_lowercase();
        let ip = iface.ip();
        match ip {
            IpAddr::V4(v4) => {
                if let Some(kind) = classify_ipv4(&name_lower, v4) {
                    let cand = CandidateAddr {
                        kind,
                        addr: SocketAddr::new(IpAddr::V4(v4), v4_port),
                    };
                    if !out.contains(&cand) {
                        out.push(cand);
                    }
                }
            }
            IpAddr::V6(v6) => {
                if let Some(p6) = v6_port
                    && is_global_unicast_ipv6(v6) {
                        let cand = CandidateAddr {
                            kind: CandidateKind::PublicIpv6,
                            addr: SocketAddr::new(IpAddr::V6(v6), p6),
                        };
                        if !out.contains(&cand) {
                            out.push(cand);
                        }
                    }
            }
        }
    }

    // Order preference: Lan -> VirtualLan -> PublicIpv6 -> Direct
    out.sort_by_key(|c| match c.kind {
        CandidateKind::Lan => 0,
        CandidateKind::VirtualLan => 1,
        CandidateKind::PublicIpv6 => 2,
        CandidateKind::Direct => 3,
        CandidateKind::StunMapped => 4,
    });
    out.truncate(10);
    out
}

fn classify_ipv4(iface_name: &str, v4: Ipv4Addr) -> Option<CandidateKind> {
    if v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() || v4.is_multicast() {
        return None;
    }
    let o = v4.octets();
    // Skip proxy TUN fake-ip range 198.18.0.0/15
    if o[0] == 198 && (o[1] == 18 || o[1] == 19) {
        return None;
    }
    // Tailscale / CGNAT 100.64.0.0/10
    if o[0] == 100 && (64..=127).contains(&o[1]) {
        return Some(CandidateKind::VirtualLan);
    }
    // Radmin / Hamachi / ZeroTier virtual interfaces
    if o[0] == 25 || o[0] == 26
        || iface_name.contains("tailscale")
        || iface_name.contains("zerotier")
        || iface_name.contains("radmin")
        || iface_name.contains("wireguard")
    {
        return Some(CandidateKind::VirtualLan);
    }
    // Skip common Docker / WSL / Hyper-V internal bridge noise unless explicitly used
    if iface_name.contains("vethernet") && o[0] == 172 {
        return None;
    }
    if v4.is_private() {
        Some(CandidateKind::Lan)
    } else {
        Some(CandidateKind::Direct)
    }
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

/// Returns the best non-loopback, non-fake-IP local IPv4 address for EasyTier no-tun subnet mapping.
pub fn pick_primary_local_ipv4() -> Option<Ipv4Addr> {
    let addrs = if_addrs::get_if_addrs().ok()?;
    let mut scored: Vec<(u8, Ipv4Addr)> = Vec::new();
    for iface in addrs {
        let IpAddr::V4(v4) = iface.ip() else {
            continue;
        };
        if v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() || v4.is_multicast() {
            continue;
        }
        let o = v4.octets();
        // Skip proxy TUN fake-ip range 198.18.0.0/15
        if o[0] == 198 && (o[1] == 18 || o[1] == 19) {
            continue;
        }
        let name = iface.name.to_ascii_lowercase();
        let is_virtual = name.contains("vethernet")
            || name.contains("tailscale")
            || name.contains("zerotier")
            || name.contains("radmin")
            || name.contains("wireguard")
            || name.contains("vmware")
            || name.contains("virtualbox")
            || name.contains("clash")
            || name.contains("mihomo")
            || name.contains("sing")
            || name.contains("meta");
        let score = if !is_virtual && v4.is_private() {
            0
        } else if !is_virtual {
            1
        } else if v4.is_private() {
            2
        } else {
            3
        };
        scored.push((score, v4));
    }
    scored.sort_by_key(|(s, _)| *s);
    scored.first().map(|(_, ip)| *ip)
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
}
