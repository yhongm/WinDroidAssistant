use std::{fmt, net::IpAddr, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::error::BridgeError;

#[derive(Clone, Debug, Default, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct DeviceSerial(String);

impl DeviceSerial {
    pub fn new(value: impl Into<String>) -> Result<Self, BridgeError> {
        let value = value.into();
        if serial_is_rejected(&value) {
            return Err(BridgeError::invalid_input("device.serial.invalid"));
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn redacted(&self) -> String {
        let chars: Vec<char> = self.0.chars().collect();
        let take = chars.len().min(4);
        let suffix: String = chars[chars.len() - take..].iter().copied().collect();
        format!("device-…{suffix}")
    }
}

impl fmt::Display for DeviceSerial {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

fn serial_is_rejected(value: &str) -> bool {
    if value.chars().all(char::is_whitespace) {
        return true;
    }
    value.bytes().any(|byte| matches!(byte, 0 | b'\n' | b'\r'))
}

/// A host and TCP port accepted by adb connect.
///
/// 主机名会原样拼进 `adb connect` 的单个参数，因此禁止空白与路径分隔符。
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub struct AdbEndpoint {
    host: String,
    port: u16,
}

impl AdbEndpoint {
    pub fn new(host: impl Into<String>, port: u16) -> Result<Self, BridgeError> {
        let raw_host = host.into();
        let host = raw_host.trim().to_owned();
        if endpoint_parts_invalid(&raw_host, &host, port) {
            return Err(BridgeError::invalid_input("adb.endpoint.invalid"));
        }
        Ok(Self { host, port })
    }

    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    #[must_use]
    pub fn adb_target(&self) -> String {
        if self.host.as_bytes().contains(&b':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    #[must_use]
    pub fn parse_target(host: &str, port: &str) -> Option<Self> {
        let port = u16::from_str(port).ok()?;
        Self::new(host, port).ok()
    }
}

impl fmt::Display for AdbEndpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.adb_target())
    }
}

fn endpoint_parts_invalid(raw_host: &str, host: &str, port: u16) -> bool {
    if port == 0 || host.is_empty() || raw_host != host {
        return true;
    }
    if host
        .chars()
        .any(|ch| ch.is_ascii_control() || ch.is_whitespace())
    {
        return true;
    }
    if host.chars().any(|ch| matches!(ch, '[' | ']' | '/' | '\\')) {
        return true;
    }
    host.contains(':') && host.parse::<IpAddr>().is_err()
}

/// Identifies one observed lifetime of a device connection.
///
/// generation 用来挡住同一序列号被后来的连接复用。
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub struct DeviceTarget {
    pub serial: DeviceSerial,
    pub generation: u64,
}

impl DeviceTarget {
    #[must_use]
    pub const fn new(serial: DeviceSerial, generation: u64) -> Self {
        Self { serial, generation }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceState {
    Online,
    Offline,
    Unauthorized,
    Unknown,
}

impl DeviceState {
    #[must_use]
    pub fn is_online(self) -> bool {
        matches!(self, Self::Online)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DevicePlatform {
    #[default]
    Android,
    Ios,
}

impl DevicePlatform {
    #[must_use]
    pub const fn is_android(self) -> bool {
        matches!(self, Self::Android)
    }

    #[must_use]
    pub const fn is_ios(self) -> bool {
        matches!(self, Self::Ios)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DeviceDescriptor {
    pub serial: DeviceSerial,
    pub state: DeviceState,
    #[serde(default)]
    pub platform: DevicePlatform,
    pub product: Option<String>,
    pub model: Option<String>,
    pub device: Option<String>,
    pub transport_id: Option<u64>,
}

impl DeviceDescriptor {
    #[must_use]
    pub fn display_name(&self) -> &str {
        match self.model.as_deref() {
            Some(model) => model,
            None => self.serial.as_str(),
        }
    }
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct DeviceCapabilities {
    pub shell: bool,
    pub files: bool,
    pub applications: bool,
    pub screenshots: bool,
    pub logcat: bool,
}

impl DeviceCapabilities {
    #[must_use]
    pub fn basic_online() -> Self {
        Self {
            shell: true,
            files: true,
            applications: true,
            screenshots: true,
            logcat: true,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct DeviceOverview {
    pub serial: DeviceSerial,
    #[serde(default)]
    pub platform: DevicePlatform,
    pub model: Option<String>,
    pub manufacturer: Option<String>,
    pub android_version: Option<String>,
    pub api_level: Option<u32>,
    pub abi: Option<String>,
    pub battery_percent: Option<u8>,
    pub memory_total_kib: Option<u64>,
    pub storage_total_kib: Option<u64>,
    pub storage_used_kib: Option<u64>,
    pub capabilities: DeviceCapabilities,
    pub brand: Option<String>,
    pub kernel_version: Option<String>,
    pub soc: Option<String>,
    pub cpu_cores: Option<u32>,
    pub screen_physical: Option<String>,
    pub screen_density: Option<String>,
    pub screen_override: Option<String>,
    pub font_scale: Option<String>,
    pub wifi_ssid: Option<String>,
    pub ip_address: Option<String>,
    pub mac_address: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DeviceRecord {
    pub descriptor: DeviceDescriptor,
    pub generation: u64,
}

impl DeviceRecord {
    #[must_use]
    pub fn target(&self) -> DeviceTarget {
        DeviceTarget::new(self.descriptor.serial.clone(), self.generation)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct DeviceSnapshot {
    pub devices: Vec<DeviceRecord>,
    pub selected: Option<DeviceSerial>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MdnsService {
    pub name: String,
    pub service_type: String,
    pub address: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;

    #[test]
    fn serial_keeps_internal_spaces_and_tabs() {
        let serial = DeviceSerial::new("pad\tme").expect("tab is not a forbidden delimiter");
        assert_eq!(serial.as_str(), "pad\tme");
        assert!(DeviceSerial::new("   ").is_err());
        assert!(DeviceSerial::new("a\rb").is_err());
        let err = DeviceSerial::new("a\0b").expect_err("nul");
        assert_eq!(err.code, ErrorCode::InvalidInput);
        assert_eq!(err.message_key, "device.serial.invalid");
    }

    #[test]
    fn redaction_of_short_serial_keeps_available_suffix() {
        let serial = DeviceSerial::new("ab").expect("valid");
        assert_eq!(serial.redacted(), "device-…ab");
    }

    #[test]
    fn endpoint_accepts_dns_and_rejects_padded_or_bracketed_hosts() {
        let dns = AdbEndpoint::new("phone.local", 5555).expect("dns");
        assert_eq!(dns.host(), "phone.local");
        assert_eq!(dns.port(), 5555);
        assert_eq!(dns.adb_target(), "phone.local:5555");
        assert!(AdbEndpoint::new(" 192.168.1.20", 5555).is_err());
        assert!(AdbEndpoint::new("[2001:db8::20]", 5555).is_err());
        assert!(AdbEndpoint::new("host/name", 5555).is_err());
        assert!(AdbEndpoint::parse_target("192.168.1.8", "not-a-port").is_none());
        let parsed = AdbEndpoint::parse_target("2001:db8::8", "5555").expect("ipv6");
        assert_eq!(parsed.to_string(), "[2001:db8::8]:5555");
        let err = AdbEndpoint::new("ok-host", 0).expect_err("zero port");
        assert_eq!(err.message_key, "adb.endpoint.invalid");
    }
}
