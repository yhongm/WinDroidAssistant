use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};
use uuid::Uuid;

use crate::error::{BridgeError, ErrorCode};

pub const MAX_SHELL_INPUT_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ShellSessionId(Uuid);

impl ShellSessionId {
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    #[must_use]
    pub const fn from_uuid(value: Uuid) -> Self {
        Self(value)
    }

    #[must_use]
    pub const fn as_uuid(self) -> Uuid {
        self.0
    }
}

impl Default for ShellSessionId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for ShellSessionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct LogcatSessionId(Uuid);

impl LogcatSessionId {
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for LogcatSessionId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct ShellInput(Vec<u8>);

impl ShellInput {
    pub fn new(bytes: impl Into<Vec<u8>>) -> Result<Self, BridgeError> {
        let bytes = bytes.into();
        match bytes.len() {
            0 => Err(BridgeError::invalid_input("shell.input.empty")),
            length if length > MAX_SHELL_INPUT_BYTES => Err(BridgeError::new(
                ErrorCode::OutputLimit,
                "shell.input.too_large",
                format!("maximum input chunk is {MAX_SHELL_INPUT_BYTES} bytes"),
            )),
            _ => Ok(Self(bytes)),
        }
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

impl<'de> Deserialize<'de> for ShellInput {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let bytes = Vec::<u8>::deserialize(deserializer)?;
        Self::new(bytes).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct ShellSize {
    columns: u16,
    rows: u16,
}

impl ShellSize {
    pub fn new(columns: u16, rows: u16) -> Result<Self, BridgeError> {
        match (columns, rows) {
            (0, _) | (_, 0) => Err(BridgeError::invalid_input("shell.size.invalid")),
            (columns, rows) => Ok(Self { columns, rows }),
        }
    }

    #[must_use]
    pub const fn columns(self) -> u16 {
        self.columns
    }

    #[must_use]
    pub const fn rows(self) -> u16 {
        self.rows
    }
}

impl<'de> Deserialize<'de> for ShellSize {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct WireSize {
            columns: u16,
            rows: u16,
        }

        let wire = WireSize::deserialize(deserializer)?;
        Self::new(wire.columns, wire.rows).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_input_rejects_one_byte_over_limit() {
        let input = ShellInput::new(vec![1]).expect("one byte");
        assert_eq!(input.into_bytes(), vec![1]);
        let oversized = ShellInput::new(vec![0; MAX_SHELL_INPUT_BYTES + 8]).expect_err("too large");
        assert_eq!(oversized.code, ErrorCode::OutputLimit);
        assert_eq!(
            oversized.detail,
            format!("maximum input chunk is {MAX_SHELL_INPUT_BYTES} bytes")
        );
    }

    #[test]
    fn shell_size_round_trips_through_json() {
        let size = ShellSize::new(120, 40).expect("size");
        let json = serde_json::to_string(&size).expect("serialize");
        let decoded: ShellSize = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, size);
        assert!(serde_json::from_str::<ShellSize>(r#"{"columns":0,"rows":24}"#).is_err());
    }
}
