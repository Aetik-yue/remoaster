use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use remoaster_proto::NatType;

pub const STUN_MAGIC_COOKIE: u32 = 0x2112_A442;
const STUN_BINDING_REQUEST: u16 = 0x0001;
const STUN_BINDING_RESPONSE: u16 = 0x0101;
const ATTR_MAPPED_ADDRESS: u16 = 0x0001;
const ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;

pub const DEFAULT_STUN_SERVERS: &[&str] = &[
    "stun.miwifi.com:3478",
    "stun.hitv.com:3478",
    "stun.chat.bilibili.com:3478",
    "stun.cloudflare.com:3478",
];

/// Returns true if the packet's top 2 bits are 00 (RFC 5389 STUN signature)
/// and magic cookie matches.
pub fn is_stun_packet(buf: &[u8]) -> bool {
    buf.len() >= 20
        && (buf[0] & 0xC0) == 0x00
        && u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]) == STUN_MAGIC_COOKIE
}

pub fn build_binding_request(tx_id: [u8; 12]) -> [u8; 20] {
    let mut pkt = [0u8; 20];
    pkt[0..2].copy_from_slice(&STUN_BINDING_REQUEST.to_be_bytes());
    pkt[2..4].copy_from_slice(&0u16.to_be_bytes());
    pkt[4..8].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
    pkt[8..20].copy_from_slice(&tx_id);
    pkt
}

/// Parses an RFC 5389 Binding Success Response and returns `(tx_id, mapped_addr)`.
pub fn parse_binding_response(buf: &[u8]) -> Option<([u8; 12], SocketAddr)> {
    if !is_stun_packet(buf) {
        return None;
    }
    let msg_type = u16::from_be_bytes([buf[0], buf[1]]);
    if msg_type != STUN_BINDING_RESPONSE {
        return None;
    }
    let msg_len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
    if buf.len() < 20 + msg_len {
        return None;
    }

    let mut tx_id = [0u8; 12];
    tx_id.copy_from_slice(&buf[8..20]);

    let attrs = &buf[20..20 + msg_len];
    let mut cursor = 0usize;
    let mut mapped_fallback = None;

    while cursor + 4 <= attrs.len() {
        let attr_type = u16::from_be_bytes([attrs[cursor], attrs[cursor + 1]]);
        let attr_len = u16::from_be_bytes([attrs[cursor + 2], attrs[cursor + 3]]) as usize;
        cursor += 4;
        if cursor + attr_len > attrs.len() {
            break;
        }
        let val = &attrs[cursor..cursor + attr_len];
        let padded_len = (attr_len + 3) & !3;
        cursor += padded_len.min(attrs.len() - cursor);

        match attr_type {
            ATTR_XOR_MAPPED_ADDRESS => {
                if let Some(addr) = parse_xor_mapped(val, &tx_id) {
                    return Some((tx_id, addr));
                }
            }
            ATTR_MAPPED_ADDRESS => {
                mapped_fallback = parse_mapped(val);
            }
            _ => {}
        }
    }

    mapped_fallback.map(|addr| (tx_id, addr))
}

fn parse_mapped(val: &[u8]) -> Option<SocketAddr> {
    if val.len() < 4 {
        return None;
    }
    let family = val[1];
    let port = u16::from_be_bytes([val[2], val[3]]);
    match family {
        0x01 if val.len() >= 8 => {
            let ip = Ipv4Addr::new(val[4], val[5], val[6], val[7]);
            Some(SocketAddr::new(IpAddr::V4(ip), port))
        }
        0x02 if val.len() >= 20 => {
            let octets: [u8; 16] = val[4..20].try_into().ok()?;
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port))
        }
        _ => None,
    }
}

fn parse_xor_mapped(val: &[u8], tx_id: &[u8; 12]) -> Option<SocketAddr> {
    if val.len() < 4 {
        return None;
    }
    let family = val[1];
    let xport = u16::from_be_bytes([val[2], val[3]]);
    let port = xport ^ ((STUN_MAGIC_COOKIE >> 16) as u16);
    match family {
        0x01 if val.len() >= 8 => {
            let cookie = STUN_MAGIC_COOKIE.to_be_bytes();
            let ip = Ipv4Addr::new(
                val[4] ^ cookie[0],
                val[5] ^ cookie[1],
                val[6] ^ cookie[2],
                val[7] ^ cookie[3],
            );
            Some(SocketAddr::new(IpAddr::V4(ip), port))
        }
        0x02 if val.len() >= 20 => {
            let mut key = [0u8; 16];
            key[0..4].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
            key[4..16].copy_from_slice(tx_id);
            let mut octets = [0u8; 16];
            for i in 0..16 {
                octets[i] = val[4 + i] ^ key[i];
            }
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port))
        }
        _ => None,
    }
}

/// Diagnoses NAT behavior from >=2 independent STUN server responses on the same UDP socket.
pub fn classify_nat(
    mapped_addrs: &[SocketAddr],
    local_addrs: &[SocketAddr],
) -> NatType {
    if mapped_addrs.is_empty() {
        return NatType::Unknown;
    }
    let first = mapped_addrs[0];
    if local_addrs.contains(&first) {
        return NatType::OpenInternet;
    }
    if mapped_addrs.len() >= 2 {
        let all_same_mapping = mapped_addrs.iter().all(|a| *a == first);
        if all_same_mapping {
            NatType::Cone
        } else {
            NatType::Symmetric
        }
    } else {
        NatType::Unknown
    }
}
