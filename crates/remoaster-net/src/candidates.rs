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
    let seg0 = v6.segments()[0];
    // Skip fe80::/10 link-local and fc00::/7 ULA
    if (seg0 & 0xffc0) == 0xfe80 || (seg0 & 0xfe00) == 0xfc00 {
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
