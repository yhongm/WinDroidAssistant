//! Windows / cross-platform iOS mirroring and control backend.
//!
//! Architecture follows `zenlink-apple`:
//! - Device discovery & pairing check via `usbmuxd` + `lockdownd`
//! - CoreDevice L3 tunnel via `com.apple.internal.devicecompute.CoreDeviceProxy`
//! - RemoteXPC / RSD service discovery (`com.apple.coredevice.displayservice`, HID)
//! - Video decoding via external `ffmpeg` subprocess (HEVC/H.264 -> RGBA32)
//! - Input injection via CoreDevice HID (`IndigoHidClient` / `UniversalHidServiceClient`)

pub mod apps;
pub mod control;
pub mod decoder;
pub mod discovery;
pub mod environment;
pub mod files;
pub mod mirror;
pub mod remote_pairing;
pub mod screenshot;
pub mod syslog;

pub use apps::{launch_ios_app, list_ios_apps, stop_ios_app};
pub use control::{IosHidAction, map_mirror_input};
pub use decoder::{FfmpegVideoDecoder, VideoCodec};
pub use discovery::{discover_ios_devices, fetch_ios_overview, is_ios_serial};
pub use environment::{IosEnvironment, probe_environment};
pub use files::{
    create_ios_dir, delete_ios_path, list_ios_dir, pull_ios_file, push_ios_file, rename_ios_path,
};
pub use mirror::{IosMirrorConfig, IosMirrorError, IosMirrorEvent, start_ios_mirror};
pub use remote_pairing::{
    DiscoveredRpService, PairableHostEvent, SavedPairing, delete_pairing,
    discover_paired_wifi_devices, discover_remotepairing_services, load_saved_pairings,
    open_remote_tunnel, pair_remote_device, pair_remote_device_interactive, pair_via_usb_lockdown,
    run_pairable_host,
};
pub use screenshot::capture_ios_screenshot;
pub use syslog::stream_ios_syslog;
