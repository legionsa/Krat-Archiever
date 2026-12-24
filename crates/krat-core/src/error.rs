use thiserror::Error;

#[derive(Debug, Error)]
pub enum KratError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported archive format: {0}")]
    UnsupportedFormat(String),
    #[error("unsupported feature: {0}")]
    UnsupportedFeature(String),
    #[error("invalid or corrupted archive: {0}")]
    InvalidArchive(String),
    #[error("unsafe archive entry rejected: {0}")]
    UnsafePath(String),
    #[error("decompression bomb guard triggered: {0}")]
    BombGuard(String),
    #[error("wrong password")]
    WrongPassword,
    #[error("a password is required")]
    PasswordRequired,
    #[error("operation cancelled")]
    Cancelled,
    #[error("limit exceeded: {0}")]
    LimitExceeded(String),
    #[error("codec error: {0}")]
    Codec(String),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, KratError>;

impl KratError {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::InvalidArchive(message.into())
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::UnsupportedFeature(message.into())
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self::Other(message.into())
    }
}
