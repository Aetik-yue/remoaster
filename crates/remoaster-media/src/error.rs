use thiserror::Error;

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("windows API error: {0}")]
    Win(#[from] windows::core::Error),
    #[error("no suitable display or capture target found: {0}")]
    CaptureNotFound(String),
    #[error("capture access temporarily lost")]
    AccessLost,
    #[error("media foundation encoder initialization failed: {0}")]
    EncoderInit(String),
    #[error("media foundation decoder initialization failed: {0}")]
    DecoderInit(String),
    #[error("opus codec error: {0}")]
    Opus(String),
    #[error("audio device error: {0}")]
    Audio(String),
    #[error("player window closed")]
    WindowClosed,
}
