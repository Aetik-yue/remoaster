use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};

use crate::packet::{ProtoError, SeatId};

pub const TOKEN_PREFIX_HOST: &str = "RM1:H:";
pub const TOKEN_PREFIX_GUEST: &str = "RM1:G:";
const TOKEN_BINARY_VERSION: u8 = 1;
const MAX_CANDIDATES: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum TokenRole {
    Host = 0,
    Guest = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum NatType {
    Unknown = 0,
    OpenInternet = 1,
    Cone = 2,
    Symmetric = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum CandidateKind {
    Lan = 0,
    VirtualLan = 1,
    PublicIpv6 = 2,
    StunMapped = 3,
    Direct = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateAddr {
    pub kind: CandidateKind,
    pub addr: SocketAddr,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectToken {
    pub role: TokenRole,
    pub nat_type: NatType,
    pub requires_pin: bool,
    pub seat_hint: Option<SeatId>,
    pub pubkey: [u8; 32],
    pub room_salt: [u8; 16],
    pub candidates: Vec<CandidateAddr>,
}

impl ConnectToken {
    pub fn encode(&self) -> Result<String, ProtoError> {
        if self.candidates.len() > MAX_CANDIDATES {
            return Err(ProtoError::InvalidToken(format!(
                "too many candidates ({})",
                self.candidates.len()
            )));
        }

        let mut buf = Vec::with_capacity(128);
        buf.push(TOKEN_BINARY_VERSION);
        buf.push(self.role as u8);
        buf.push(self.nat_type as u8);
        buf.push(u8::from(self.requires_pin));
        buf.push(self.seat_hint.map_or(0xFF, |s| s as u8));
        buf.extend_from_slice(&self.pubkey);
        buf.extend_from_slice(&self.room_salt);
        buf.push(self.candidates.len() as u8);

        for cand in &self.candidates {
            buf.push(cand.kind as u8);
            match cand.addr.ip() {
                IpAddr::V4(v4) => {
                    buf.push(4);
                    buf.extend_from_slice(&v4.octets());
                }
                IpAddr::V6(v6) => {
                    buf.push(6);
                    buf.extend_from_slice(&v6.octets());
                }
            }
            buf.extend_from_slice(&cand.addr.port().to_be_bytes());
        }

        let crc = crc32fast::hash(&buf);
        buf.extend_from_slice(&crc.to_be_bytes());

        let prefix = match self.role {
            TokenRole::Host => TOKEN_PREFIX_HOST,
            TokenRole::Guest => TOKEN_PREFIX_GUEST,
        };
        Ok(format!("{prefix}{}", URL_SAFE_NO_PAD.encode(buf)))
    }

    pub fn decode(raw: &str) -> Result<Self, ProtoError> {
        let trimmed = raw.trim();
        let (expected_role, body_b64) = if let Some(rest) = trimmed.strip_prefix(TOKEN_PREFIX_HOST) {
            (TokenRole::Host, rest)
        } else if let Some(rest) = trimmed.strip_prefix(TOKEN_PREFIX_GUEST) {
            (TokenRole::Guest, rest)
        } else {
            return Err(ProtoError::InvalidToken(
                "missing RM1:H: or RM1:G: prefix".into(),
            ));
        };

        let bytes = URL_SAFE_NO_PAD
            .decode(body_b64)
            .map_err(|e| ProtoError::InvalidToken(format!("base64 decode failed: {e}")))?;

        if bytes.len() < 1 + 1 + 1 + 1 + 1 + 32 + 16 + 1 + 4 {
            return Err(ProtoError::InvalidToken("token payload truncated".into()));
        }

        let (payload, crc_bytes) = bytes.split_at(bytes.len() - 4);
        let expected_crc = u32::from_be_bytes(crc_bytes.try_into().unwrap());
        let actual_crc = crc32fast::hash(payload);
        if expected_crc != actual_crc {
            return Err(ProtoError::InvalidToken(
                "checksum mismatch (token may be truncated or modified)".into(),
            ));
        }

        let mut cursor = 0usize;
        let version = payload[cursor];
        cursor += 1;
        if version != TOKEN_BINARY_VERSION {
            return Err(ProtoError::InvalidToken(format!(
                "unsupported token version {version}"
            )));
        }

        let role = match payload[cursor] {
            0 => TokenRole::Host,
            1 => TokenRole::Guest,
            v => return Err(ProtoError::InvalidToken(format!("invalid role {v}"))),
        };
        cursor += 1;
        if role != expected_role {
            return Err(ProtoError::InvalidToken(
                "token prefix does not match encoded role".into(),
            ));
        }

        let nat_type = match payload[cursor] {
            0 => NatType::Unknown,
            1 => NatType::OpenInternet,
            2 => NatType::Cone,
            3 => NatType::Symmetric,
            v => return Err(ProtoError::InvalidToken(format!("invalid nat type {v}"))),
        };
        cursor += 1;

        let requires_pin = match payload[cursor] {
            0 => false,
            1 => true,
            v => return Err(ProtoError::InvalidToken(format!("invalid pin flag {v}"))),
        };
        cursor += 1;

        let seat_hint = match payload[cursor] {
            0xFF => None,
            idx => Some(
                SeatId::from_index(idx)
                    .ok_or_else(|| ProtoError::InvalidToken(format!("invalid seat hint {idx}")))?,
            ),
        };
        cursor += 1;

        let mut pubkey = [0u8; 32];
        pubkey.copy_from_slice(&payload[cursor..cursor + 32]);
        cursor += 32;

        let mut room_salt = [0u8; 16];
        room_salt.copy_from_slice(&payload[cursor..cursor + 16]);
        cursor += 16;

        let cand_count = payload[cursor] as usize;
        cursor += 1;
        if cand_count > MAX_CANDIDATES {
            return Err(ProtoError::InvalidToken(format!(
                "too many candidates ({cand_count})"
            )));
        }

        let mut candidates = Vec::with_capacity(cand_count);
        for _ in 0..cand_count {
            if cursor + 2 > payload.len() {
                return Err(ProtoError::InvalidToken("truncated candidate header".into()));
            }
            let kind = match payload[cursor] {
                0 => CandidateKind::Lan,
                1 => CandidateKind::VirtualLan,
                2 => CandidateKind::PublicIpv6,
                3 => CandidateKind::StunMapped,
                4 => CandidateKind::Direct,
                v => {
                    return Err(ProtoError::InvalidToken(format!(
                        "invalid candidate kind {v}"
                    )));
                }
            };
            cursor += 1;

            let family = payload[cursor];
            cursor += 1;

            let ip = match family {
                4 => {
                    if cursor + 4 + 2 > payload.len() {
                        return Err(ProtoError::InvalidToken("truncated ipv4 candidate".into()));
                    }
                    let octets: [u8; 4] = payload[cursor..cursor + 4].try_into().unwrap();
                    cursor += 4;
                    IpAddr::V4(Ipv4Addr::from(octets))
                }
                6 => {
                    if cursor + 16 + 2 > payload.len() {
                        return Err(ProtoError::InvalidToken("truncated ipv6 candidate".into()));
                    }
                    let octets: [u8; 16] = payload[cursor..cursor + 16].try_into().unwrap();
                    cursor += 16;
                    IpAddr::V6(Ipv6Addr::from(octets))
                }
                v => {
                    return Err(ProtoError::InvalidToken(format!(
                        "invalid address family {v}"
                    )));
                }
            };

            let port = u16::from_be_bytes(payload[cursor..cursor + 2].try_into().unwrap());
            cursor += 2;
            candidates.push(CandidateAddr {
                kind,
                addr: SocketAddr::new(ip, port),
            });
        }

        if cursor != payload.len() {
            return Err(ProtoError::InvalidToken("trailing bytes in token".into()));
        }

        Ok(Self {
            role,
            nat_type,
            requires_pin,
            seat_hint,
            pubkey,
            room_salt,
            candidates,
        })
    }
}
