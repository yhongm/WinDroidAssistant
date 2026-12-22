use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{device::DeviceTarget, error::BridgeError};

const MAX_PACKAGE_NAME_BYTES: usize = 255;

/// Android package identifier used as a single `adb shell pm` argument.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct PackageName(String);

impl PackageName {
    pub fn new(value: impl Into<String>) -> Result<Self, BridgeError> {
        let value = value.into();
        if !package_bytes_are_safe(value.as_bytes()) {
            return Err(BridgeError::invalid_input("application.package.invalid"));
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PackageName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

fn package_bytes_are_safe(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > MAX_PACKAGE_NAME_BYTES {
        return false;
    }
    let first = bytes[0];
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.'))
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ApplicationRecord {
    pub package: PackageName,
    pub system: bool,
    pub disabled: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ApplicationSnapshot {
    pub target: DeviceTarget,
    pub applications: Vec<ApplicationRecord>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ApplicationDetails {
    pub package: PackageName,
    pub version_name: Option<String>,
    pub version_code: Option<u64>,
    pub min_sdk: Option<u32>,
    pub target_sdk: Option<u32>,
    pub first_install_time: Option<String>,
    pub last_update_time: Option<String>,
    pub installer: Option<String>,
    pub apk_path: Option<String>,
    pub permissions: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApplicationAction {
    Launch,
    ForceStop,
    ClearData,
    Freeze,
    Unfreeze,
    Uninstall,
}

impl ApplicationAction {
    #[must_use]
    pub fn mutates_listing(self) -> bool {
        match self {
            Self::Freeze | Self::Unfreeze | Self::Uninstall => true,
            Self::Launch | Self::ForceStop | Self::ClearData => false,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ApplicationIconData {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_names_allow_digits_underscores_and_max_length() {
        assert!(PackageName::new("a").is_ok());
        assert!(PackageName::new("1com_example.app2").is_ok());
        let max = "a".repeat(MAX_PACKAGE_NAME_BYTES);
        assert_eq!(PackageName::new(&max).expect("max").as_str(), max);
        assert!(PackageName::new("_leading").is_err());
        assert!(PackageName::new("com-example").is_err());
        assert!(PackageName::new("com/example").is_err());
        assert!(PackageName::new("com example").is_err());
        let err = PackageName::new("").expect_err("empty");
        assert_eq!(err.message_key, "application.package.invalid");
    }

    #[test]
    fn listing_mutations_are_limited_to_freeze_and_uninstall() {
        assert!(!ApplicationAction::Launch.mutates_listing());
        assert!(!ApplicationAction::ForceStop.mutates_listing());
        assert!(!ApplicationAction::ClearData.mutates_listing());
        assert!(ApplicationAction::Freeze.mutates_listing());
        assert!(ApplicationAction::Unfreeze.mutates_listing());
        assert!(ApplicationAction::Uninstall.mutates_listing());
    }
}
