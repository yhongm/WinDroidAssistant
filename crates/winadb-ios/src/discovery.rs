//! iOS device discovery and basic overview over `usbmuxd` + `lockdownd`.

use idevice::lockdown::LockdownClient;
use idevice::provider::UsbmuxdProvider;
use idevice::usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection};
use idevice::IdeviceService;
use winadb_domain::{
    DeviceCapabilities, DeviceDescriptor, DeviceOverview, DevicePlatform, DeviceSerial, DeviceState,
};

const IOS_SERIAL_PREFIX: &str = "ios:";

/// Check whether a `DeviceSerial` belongs to an iOS device managed by `winadb-ios`.
#[must_use]
pub fn is_ios_serial(serial: &str) -> bool {
    serial.starts_with(IOS_SERIAL_PREFIX)
}

/// Strip the internal `ios:` prefix to obtain the raw UDID.
#[must_use]
pub fn raw_udid(serial: &str) -> &str {
    serial.strip_prefix(IOS_SERIAL_PREFIX).unwrap_or(serial)
}

/// Prefix a raw iOS UDID so it cannot collide with ADB serials in `DeviceRegistry`.
#[must_use]
pub fn format_ios_serial(udid: &str) -> String {
    format!("{IOS_SERIAL_PREFIX}{udid}")
}

/// Discover iOS devices currently attached via USB or Wi-Fi through `usbmuxd`.
///
/// Returns an empty list (without failing) when `usbmuxd` is not running so that
/// Android/ADB workflows remain unaffected on machines without Apple drivers.
pub async fn discover_ios_devices() -> Vec<DeviceDescriptor> {
    let mut out = Vec::new();
    let mut usb_udids = std::collections::HashSet::new();

    if let Ok(mut mux) = UsbmuxdConnection::default().await
        && let Ok(devices) = mux.get_devices().await
    {
        for dev in devices {
            usb_udids.insert(dev.udid.clone());
            let transport_tag = match dev.connection_type {
                Connection::Usb => "USB",
                Connection::Network(_) => "Wi-Fi",
                Connection::Unknown(_) => "Other",
            };
            let mut model = None;
            let mut product = None;
            let mut state = DeviceState::Online;

            let provider = UsbmuxdProvider {
                addr: UsbmuxdAddr::default(),
                tag: 1,
                udid: dev.udid.clone(),
                device_id: dev.device_id,
                label: "WinDroidAssistant".to_owned(),
            };

            if let Ok(mut lockdown) = LockdownClient::connect(&provider).await {
                if let Ok(val) = lockdown.get_value(Some("DeviceName"), None).await {
                    model = val.as_string().map(str::to_owned);
                }
                if let Ok(val) = lockdown.get_value(Some("ProductType"), None).await {
                    product = val.as_string().map(str::to_owned);
                }
                // Check whether pairing record exists / session can start.
                if mux.get_pair_record(&dev.udid).await.is_err() {
                    state = DeviceState::Unauthorized;
                }
            } else if mux.get_pair_record(&dev.udid).await.is_err() {
                state = DeviceState::Unauthorized;
            }

            let serial_str = format_ios_serial(&dev.udid);
            let Ok(serial) = DeviceSerial::new(serial_str) else {
                continue;
            };

            out.push(DeviceDescriptor {
                serial,
                state,
                platform: DevicePlatform::Ios,
                product,
                model: model.or_else(|| Some("iPhone / iPad".to_owned())),
                device: Some(transport_tag.to_owned()),
                transport_id: Some(u64::from(dev.device_id)),
            });
        }
    }

    // Also discover paired iOS 17+ devices over Wi-Fi via `_remotepairing._tcp`,
    // bypassing `usbmuxd`. USB always takes precedence when both are available.
    for wifi_dev in crate::remote_pairing::discover_paired_wifi_devices().await {
        let udid = raw_udid(wifi_dev.serial.as_str());
        if !usb_udids.contains(udid) {
            out.push(wifi_dev);
        }
    }

    out
}

/// Fetch basic device metadata for the info panel using `lockdownd`.
/// Falls back to persisted `RemotePairing` metadata when the device is on Wi-Fi
/// and not currently present in `usbmuxd`.
pub async fn fetch_ios_overview(serial: &DeviceSerial) -> Result<DeviceOverview, String> {
    let udid = raw_udid(serial.as_str());
    let usb_conn = async {
        let mut mux = UsbmuxdConnection::default()
            .await
            .map_err(|e| format!("{}: {e}", crate::environment::usbmuxd_error_message()))?;
        let dev = mux
            .get_device(udid)
            .await
            .map_err(|e| format!("未找到 iOS 设备 {udid}: {e}"))?;
        let provider = UsbmuxdProvider {
            addr: UsbmuxdAddr::default(),
            tag: 2,
            udid: dev.udid.clone(),
            device_id: dev.device_id,
            label: "WinDroidAssistant".to_owned(),
        };
        let mut lockdown = LockdownClient::connect(&provider)
            .await
            .map_err(|e| format!("无法连接 lockdownd（请在手机上解锁并信任此电脑）: {e}"))?;
        // Start an encrypted lockdown session so restricted domains (e.g.
        // `com.apple.mobile.battery`) return live values like BatteryCurrentCapacity.
        if let Ok(pairing_file) = mux.get_pair_record(&dev.udid).await {
            let _ = lockdown.start_session(&pairing_file).await;
        }
        Ok::<_, String>(lockdown)
    }
    .await;

    let mut lockdown = match usb_conn {
        Ok(l) => l,
        Err(usb_err) => {
            if let Some(saved) = crate::remote_pairing::load_saved_pairings()
                .await
                .into_iter()
                .find(|p| p.udid == udid)
            {
                let screen_physical = known_ios_resolution(&saved.model).map(str::to_owned);
                return Ok(DeviceOverview {
                    serial: serial.clone(),
                    platform: DevicePlatform::Ios,
                    model: Some(saved.name),
                    manufacturer: Some("Apple".to_owned()),
                    brand: Some("Apple".to_owned()),
                    android_version: Some("Wi-Fi (RemotePairing)".to_owned()),
                    abi: Some("arm64".to_owned()),
                    screen_physical,
                    capabilities: DeviceCapabilities {
                        shell: false,
                        files: false,
                        applications: false,
                        screenshots: false,
                        logcat: false,
                    },
                    ..DeviceOverview::default()
                });
            }
            return Err(usb_err);
        }
    };

    let device_name = lockdown
        .get_value(Some("DeviceName"), None)
        .await
        .ok()
        .and_then(|v| v.as_string().map(str::to_owned));
    let product_type = lockdown
        .get_value(Some("ProductType"), None)
        .await
        .ok()
        .and_then(|v| v.as_string().map(str::to_owned));
    let product_version = lockdown
        .get_value(Some("ProductVersion"), None)
        .await
        .ok()
        .and_then(|v| v.as_string().map(str::to_owned));
    let cpu_arch = lockdown
        .get_value(Some("CPUArchitecture"), None)
        .await
        .ok()
        .and_then(|v| v.as_string().map(str::to_owned));
    let wifi_address = lockdown
        .get_value(Some("WiFiAddress"), None)
        .await
        .ok()
        .and_then(|v| v.as_string().map(str::to_owned));
    let battery_percent = lockdown
        .get_value(Some("BatteryCurrentCapacity"), Some("com.apple.mobile.battery"))
        .await
        .ok()
        .and_then(|v| v.as_unsigned_integer().or_else(|| v.as_signed_integer().and_then(|n| u64::try_from(n).ok())))
        .and_then(|v| u8::try_from(v.min(100)).ok());
    let screen_physical = product_type
        .as_deref()
        .and_then(known_ios_resolution)
        .map(str::to_owned);

    let capabilities = DeviceCapabilities {
        shell: false,
        files: false,
        applications: false,
        screenshots: true,
        logcat: false,
    };

    Ok(DeviceOverview {
        serial: serial.clone(),
        platform: DevicePlatform::Ios,
        model: device_name.or(product_type.clone()),
        manufacturer: Some("Apple".to_owned()),
        brand: Some("Apple".to_owned()),
        android_version: product_version.map(|v| format!("iOS {v}")),
        abi: cpu_arch,
        battery_percent,
        screen_physical,
        mac_address: wifi_address,
        capabilities,
        ..DeviceOverview::default()
    })
}

/// Known native pixel dimensions for common iPhone models (`ProductType`).
fn known_ios_resolution(product_type: &str) -> Option<&'static str> {
    match product_type {
        "iPhone17,2" => Some("1320x2868"),
        "iPhone17,1" => Some("1206x2622"),
        "iPhone17,3" | "iPhone17,4" => Some("1179x2556"),
        "iPhone16,2" | "iPhone15,5" | "iPhone15,3" => Some("1290x2796"),
        "iPhone16,1" | "iPhone15,4" | "iPhone15,2" | "iPhone14,7" => Some("1179x2556"),
        "iPhone14,8" | "iPhone14,3" | "iPhone13,4" => Some("1284x2778"),
        "iPhone14,5" | "iPhone14,2" | "iPhone13,3" | "iPhone13,2" | "iPhone12,3" => {
            Some("1170x2532")
        }
        "iPhone14,4" | "iPhone13,1" => Some("1080x2340"),
        "iPhone12,5" | "iPhone11,6" | "iPhone11,4" => Some("1242x2688"),
        "iPhone12,1" | "iPhone11,8" => Some("828x1792"),
        "iPhone11,2" | "iPhone10,6" | "iPhone10,3" => Some("1125x2436"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ios_serial_roundtrip() {
        let s = format_ios_serial("00008110-001234567890001E");
        assert!(is_ios_serial(&s));
        assert_eq!(raw_udid(&s), "00008110-001234567890001E");
        assert!(!is_ios_serial("emulator-5554"));
    }

    #[test]
    fn known_ios_resolution_maps_common_models() {
        assert_eq!(known_ios_resolution("iPhone15,4"), Some("1179x2556"));
        assert_eq!(known_ios_resolution("iPhone16,2"), Some("1290x2796"));
        assert_eq!(known_ios_resolution("iPhone17,2"), Some("1320x2868"));
        assert_eq!(known_ios_resolution("UnknownDevice99,1"), None);
    }
}
