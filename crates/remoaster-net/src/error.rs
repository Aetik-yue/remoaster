use thiserror::Error;

use remoaster_proto::{ProtoError, RejectReason};

#[derive(Debug, Error)]
pub enum NetError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("protocol error: {0}")]
    Proto(#[from] ProtoError),
    #[error("noise crypto error: {0}")]
    Crypto(String),
    #[error("authentication rejected ({reason:?}): {detail}")]
    AuthRejected {
        reason: RejectReason,
        detail: String,
    },
    #[error("connection timed out")]
    Timeout,
    #[error("handshake mismatch: remote public key does not match invite token")]
    PubkeyMismatch,
    #[error("transport closed")]
    Closed,
}

impl From<snow::Error> for NetError {
    fn from(value: snow::Error) -> Self {
        Self::Crypto(value.to_string())
    }
}
