use thiserror::Error;

#[derive(Debug, Error)]
pub enum InputError {
    #[error("ViGEmBus driver not available: {0}")]
    VigemUnavailable(String),
    #[error("ViGEmBus operation failed: {0}")]
    Vigem(String),
    #[error("windows input API failed: {0}")]
    Win(#[from] windows::core::Error),
}
