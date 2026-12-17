use serde::{Deserialize, Serialize};

use crate::packet::ProtoError;

pub const BEACON_MAGIC: &[u8; 4] = b"RMB1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanBeacon {
    pub room_name: String,
    pub host_name: String,
    pub stream_port: u16,
    pub requires_pin: bool,
    pub pubkey_fingerprint: String,
    pub occupied_seats: u8,
    pub max_seats: u8,
}

impl LanBeacon {
    pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
        let json = serde_json::to_vec(self)
            .map_err(|e| ProtoError::InvalidToken(format!("beacon encode error: {e}")))?;
        let mut out = Vec::with_capacity(BEACON_MAGIC.len() + json.len());
        out.extend_from_slice(BEACON_MAGIC);
        out.extend_from_slice(&json);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtoError> {
        if bytes.len() < BEACON_MAGIC.len() || &bytes[..4] != BEACON_MAGIC {
            return Err(ProtoError::InvalidToken("invalid lan beacon magic".into()));
        }
        serde_json::from_slice(&bytes[4..])
            .map_err(|e| ProtoError::InvalidToken(format!("beacon decode error: {e}")))
    }
}
