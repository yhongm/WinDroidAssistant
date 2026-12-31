mod apps;
mod device;
mod error;
mod files;
mod layout;
mod mirror;
mod operation;
mod path;
mod process;
mod protocol;
mod screenshot;
mod shell;
mod webview;

pub use apps::{
    ApplicationAction, ApplicationDetails, ApplicationIconData, ApplicationRecord,
    ApplicationSnapshot, PackageName,
};
pub use device::{
    AdbEndpoint, DeviceCapabilities, DeviceDescriptor, DeviceOverview, DevicePlatform,
    DeviceRecord, DeviceSerial, DeviceSnapshot, DeviceState, DeviceTarget, MdnsService,
};
pub use error::{BridgeError, ErrorCode};
pub use files::{
    DirectoryListing, FileTransferDirection, FileTransferSummary, OverwritePolicy, RemoteFileEntry,
    RemoteFileKind, RemoteFileMutationKind, RemoteFileMutationSummary,
};
pub use layout::{LayoutNode, LayoutSnapshot};
pub use mirror::{MirrorInput, MirrorPointer, MirrorTouchAction};
pub use operation::{OperationId, OperationRisk};
pub use path::RemotePath;
pub use process::{PerformanceMetrics, PerformanceSnapshot, ProcessInfo, ProcessSnapshot};
pub use protocol::{BackendCommand, BackendEvent};
pub use screenshot::{RawScreenshotPng, ScreenshotData, ScreenshotFormat, ScreenshotImage};
pub use shell::{LogcatSessionId, MAX_SHELL_INPUT_BYTES, ShellInput, ShellSessionId, ShellSize};
pub use webview::WebViewPage;

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use uuid::Uuid;

    use super::*;

    #[test]
    fn remote_paths_normalize_and_reject_escape() {
        assert_eq!(
            RemotePath::new("/sdcard/./Download/../demo.txt")
                .expect("valid")
                .as_str(),
            "/sdcard/demo.txt"
        );
        assert_eq!(RemotePath::new("/").expect("root").parent().as_str(), "/");
        assert!(RemotePath::new("relative").is_err());
        assert!(RemotePath::new("/../../escape").is_err());
        assert!(RemotePath::new("/bad\nname").is_err());
    }

    #[test]
    fn remote_path_joins_safe_components() {
        let path = RemotePath::new("/sdcard").expect("valid");
        assert_eq!(
            path.join_component("Download").expect("valid").as_str(),
            "/sdcard/Download"
        );
        assert!(path.join_component("../escape").is_err());
    }

    #[test]
    fn serial_rejects_control_characters() {
        assert!(DeviceSerial::new("serial\nother").is_err());
        assert!(DeviceSerial::new("").is_err());
    }

    #[test]
    fn package_names_reject_shell_metacharacters() {
        assert!(PackageName::new("com.example.app").is_ok());
        assert!(PackageName::new("com.example.android_app naïve").is_err());
        assert!(PackageName::new("com;rm -rf /").is_err());
        assert!(PackageName::new("$(reboot)").is_err());
        assert!(PackageName::new("com..example\n").is_err());
        assert!(PackageName::new(".starts.with.dot").is_err());
        assert!(PackageName::new("").is_err());
        assert!(PackageName::new("a".repeat(256)).is_err());
    }

    #[test]
    fn serial_redaction_keeps_only_suffix() {
        let serial = DeviceSerial::new("ABCDEF123456").expect("valid serial");
        assert_eq!(serial.redacted(), "device-…3456");
    }

    #[test]
    fn adb_endpoint_formats_ipv4_and_ipv6_targets() {
        let ipv4 = AdbEndpoint::new("192.168.1.20", 5555).expect("valid endpoint");
        assert_eq!(ipv4.adb_target(), "192.168.1.20:5555");
        let ipv6 = AdbEndpoint::new("2001:db8::20", 5555).expect("valid endpoint");
        assert_eq!(ipv6.to_string(), "[2001:db8::20]:5555");
    }

    #[test]
    fn adb_endpoint_rejects_unsafe_hosts_and_zero_ports() {
        assert!(AdbEndpoint::new("", 5555).is_err());
        assert!(AdbEndpoint::new("192.168.1.20:5555", 5555).is_err());
        assert!(AdbEndpoint::new("192.168.1.20", 0).is_err());
        assert!(AdbEndpoint::new("192.168.1.20\n", 5555).is_err());
    }

    #[test]
    fn descriptor_falls_back_to_serial_for_display() {
        let descriptor = DeviceDescriptor {
            serial: DeviceSerial::new("emulator-5554").expect("valid serial"),
            state: DeviceState::Online,
            platform: DevicePlatform::Android,
            product: None,
            model: None,
            device: None,
            transport_id: None,
        };
        assert_eq!(descriptor.display_name(), "emulator-5554");
    }

    #[test]
    fn record_produces_generation_bound_target() {
        let record = DeviceRecord {
            descriptor: DeviceDescriptor {
                serial: DeviceSerial::new("device").expect("valid serial"),
                state: DeviceState::Online,
                platform: DevicePlatform::Android,
                product: None,
                model: None,
                device: None,
                transport_id: Some(7),
            },
            generation: 12,
        };

        assert_eq!(
            record.target(),
            DeviceTarget::new(record.descriptor.serial, 12)
        );
    }

    #[test]
    fn shell_input_accepts_binary_and_maximum_chunk() {
        let mut bytes = vec![0; MAX_SHELL_INPUT_BYTES];
        bytes[0] = 0xff;
        let input = ShellInput::new(bytes.clone()).expect("bounded binary input");
        assert_eq!(input.as_bytes(), bytes);
    }

    #[test]
    fn shell_input_rejects_empty_and_oversized_chunks() {
        let empty = ShellInput::new(Vec::new()).expect_err("empty input must fail");
        assert_eq!(empty.message_key, "shell.input.empty");

        let oversized = ShellInput::new(vec![0; MAX_SHELL_INPUT_BYTES + 1])
            .expect_err("oversized input must fail");
        assert_eq!(oversized.code, ErrorCode::OutputLimit);
        assert_eq!(oversized.message_key, "shell.input.too_large");
    }

    #[test]
    fn shell_size_rejects_zero_dimensions() {
        assert!(ShellSize::new(0, 24).is_err());
        assert!(ShellSize::new(80, 0).is_err());
        let size = ShellSize::new(80, 24).expect("valid terminal size");
        assert_eq!((size.columns(), size.rows()), (80, 24));
    }

    #[test]
    fn shell_size_deserialization_enforces_invariants() {
        use serde::de::value::{Error, MapDeserializer};

        let valid =
            MapDeserializer::<_, Error>::new([("columns", 80_u16), ("rows", 24_u16)].into_iter());
        assert_eq!(
            ShellSize::deserialize(valid).expect("valid size"),
            ShellSize::new(80, 24).expect("valid size")
        );

        let invalid =
            MapDeserializer::<_, Error>::new([("columns", 0_u16), ("rows", 24_u16)].into_iter());
        assert!(ShellSize::deserialize(invalid).is_err());
    }

    #[test]
    fn screenshot_image_requires_exact_rgba_length() {
        assert!(ScreenshotImage::new(2, 2, vec![0; 15]).is_err());
        assert!(ScreenshotImage::new(0, 2, Vec::new()).is_err());

        let image = ScreenshotImage::new(2, 2, vec![0; 16]).expect("valid RGBA image");
        assert_eq!((image.width(), image.height()), (2, 2));
        assert_eq!(image.rgba().len(), 16);
    }

    #[test]
    fn raw_screenshot_png_preserves_unvalidated_capture_bytes() {
        let bytes = b"transport payload; decoder validates later".to_vec();
        let png = RawScreenshotPng::new(bytes.clone());
        assert_eq!(png.as_bytes(), bytes);
        assert_eq!(png.into_bytes(), bytes);
    }

    #[test]
    fn session_ids_support_deterministic_construction() {
        let uuid = Uuid::from_u128(42);
        let id = ShellSessionId::from_uuid(uuid);
        assert_eq!(id.as_uuid(), uuid);
        assert_eq!(id.to_string(), uuid.to_string());
    }

    #[test]
    fn remote_path_deserialize_revalidates() {
        let ok: RemotePath = serde_json::from_str("\"/sdcard/./a\"").expect("valid json path");
        assert_eq!(ok.as_str(), "/sdcard/a");
        assert!(serde_json::from_str::<RemotePath>("\"../escape\"").is_err());
    }
}
