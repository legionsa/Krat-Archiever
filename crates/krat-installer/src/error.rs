use std::io;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum InstallerError {
    #[error("installer I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("invalid installer package: {0}")]
    InvalidPackage(String),
    #[error("signature verification failed: {0}")]
    BadSignature(String),
    #[error("the installer terms must be accepted before installing")]
    TermsNotAccepted,
    #[error("cloud antivirus scan blocked the build: {0}")]
    ScanBlocked(String),
    #[error("cloud antivirus scan failed: {0}")]
    ScanFailed(String),
    #[error("invalid installer input: {0}")]
    InvalidInput(String),
    #[error("operation cancelled")]
    Cancelled,
    #[error("archive operation failed: {0}")]
    Krat(#[from] krat_core::KratError),
    #[error("signing error: {0}")]
    Signing(String),
}

impl InstallerError {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::InvalidPackage(message.into())
    }

    pub fn input(message: impl Into<String>) -> Self {
        Self::InvalidInput(message.into())
    }
}
