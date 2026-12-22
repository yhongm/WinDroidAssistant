use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    AdbNotFound,
    AdbFailed,
    DeviceNotFound,
    DeviceUnavailable,
    InvalidInput,
    TimedOut,
    OutputLimit,
    PathNotFound,
    AlreadyExists,
    PermissionDenied,
    Cancelled,
    Internal,
}

#[derive(Clone, Debug, Error, Deserialize, Eq, PartialEq, Serialize)]
#[error("{message_key}: {detail}")]
pub struct BridgeError {
    pub code: ErrorCode,
    pub message_key: String,
    pub detail: String,
}

impl BridgeError {
    pub fn new(code: ErrorCode, message_key: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            code,
            message_key: message_key.into(),
            detail: detail.into(),
        }
    }

    pub fn invalid_input(message_key: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidInput, message_key, "invalid input")
    }
}
