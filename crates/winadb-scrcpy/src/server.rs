//! 钉死的 scrcpy 3.3.4 server 与启动参数。
//!
//! 正向隧道只绑一个抽象 socket `scrcpy_<scid>`，按 video → audio → control
//! 的 accept 顺序区分通道，没有带后缀的 socket 名。

use crate::ScrcpySessionPlan;

/// 服务端会校验的版本字符串。
pub const SCRCPY_VERSION: &str = "3.3.4";

/// 未改动的官方 jar；测试钉 SHA-256 与长度。
pub const SERVER_JAR: &[u8] = include_bytes!("../assets/scrcpy-server-v3.3.4");

/// 推到设备上的默认路径。
pub const SERVER_REMOTE_PATH: &str = "/data/local/tmp/scrcpy-server.jar";

/// 会话 id 格式化成 8 位小写十六进制，与服务端 `scid=` 解析一致。
pub fn abstract_socket_name(scid: u32) -> String {
    format!("scrcpy_{}", scid_hex(scid))
}

fn scid_hex(scid: u32) -> String {
    format!("{scid:08x}")
}

/// `app_process / com.genymobile.scrcpy.Server` 之后的参数。
///
/// `send_device_meta=false`：第一条 socket 不再前置设备名，避免打乱 dummy + 元数据布局。
pub fn server_arguments(scid: u32, plan: &ScrcpySessionPlan) -> Vec<String> {
    let mut bag = ArgBag::new();
    bag.push(SCRCPY_VERSION);
    bag.kv("log_level", "warn");
    bag.kv("scid", &scid_hex(scid));
    bag.kv("tunnel_forward", "true");
    bag.flag("audio", plan.enable_audio);
    bag.flag("control", plan.enable_control);
    bag.flag("cleanup", plan.cleanup);
    bag.kv("video_codec", "h264");
    bag.kv("send_device_meta", "false");
    if let Some(max_size) = plan.max_size {
        bag.kv("max_size", &max_size.to_string());
    }
    // 服务端键名是 `video_bit_rate`，没有 `max_` 前缀。
    bag.kv("video_bit_rate", &plan.video_bit_rate.to_string());
    bag.into_vec()
}

struct ArgBag {
    items: Vec<String>,
}

impl ArgBag {
    fn new() -> Self {
        Self { items: Vec::new() }
    }

    fn push(&mut self, value: &str) {
        self.items.push(value.to_owned());
    }

    fn kv(&mut self, key: &str, value: &str) {
        self.items.push(format!("{key}={value}"));
    }

    fn flag(&mut self, key: &str, enabled: bool) {
        self.kv(key, if enabled { "true" } else { "false" });
    }

    fn into_vec(self) -> Vec<String> {
        self.items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use winadb_domain::DeviceSerial;

    fn hex_lower(bytes: &[u8]) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(bytes.len() * 2);
        for &byte in bytes {
            out.push(DIGITS[usize::from(byte >> 4)] as char);
            out.push(DIGITS[usize::from(byte & 0x0f)] as char);
        }
        out
    }

    fn sample_plan() -> ScrcpySessionPlan {
        ScrcpySessionPlan::new(DeviceSerial::new("emulator-5554").expect("serial"))
    }

    const PINNED_SHA256: [u8; 32] = [
        0x85, 0x88, 0x23, 0x8c, 0x9a, 0x5a, 0x00, 0xaa, 0x54, 0x29, 0x06, 0xb6, 0xec, 0x7e, 0x6d,
        0x55, 0x41, 0xd9, 0xff, 0xb9, 0xb5, 0xd0, 0xf6, 0xe1, 0xbc, 0x0e, 0x36, 0x5e, 0x23, 0x03,
        0x07, 0x9e,
    ];

    #[test]
    fn vendored_server_jar_matches_pinned_hash() {
        let digest = Sha256::digest(SERVER_JAR);
        assert_eq!(digest.as_slice(), PINNED_SHA256);
        assert_eq!(
            hex_lower(&digest),
            "8588238c9a5a00aa542906b6ec7e6d5541d9ffb9b5d0f6e1bc0e365e2303079e"
        );
        assert_eq!(SERVER_JAR.len(), 90_980);
    }

    #[test]
    fn arguments_pin_video_only_forward_session() {
        let args = server_arguments(0x1234_5678, &sample_plan());
        assert_eq!(args[0], "3.3.4");
        for required in [
            "tunnel_forward=true",
            "audio=false",
            "control=false",
            "cleanup=true",
            "video_codec=h264",
            "send_device_meta=false",
            "max_size=1280",
            "video_bit_rate=8000000",
        ] {
            assert!(args.iter().any(|arg| arg == required), "missing {required}");
        }
        assert!(args.iter().any(|arg| arg == "scid=12345678"));
    }

    #[test]
    fn arguments_open_control_and_audio_when_enabled() {
        let mut plan = sample_plan();
        plan.enable_audio = true;
        plan.enable_control = true;
        plan.cleanup = false;
        let args = server_arguments(1, &plan);
        assert!(args.iter().any(|arg| arg == "audio=true"));
        assert!(args.iter().any(|arg| arg == "control=true"));
        assert!(args.iter().any(|arg| arg == "cleanup=false"));
    }

    #[test]
    fn arguments_omit_max_size_when_unset() {
        let mut plan = sample_plan();
        plan.max_size = None;
        let args = server_arguments(1, &plan);
        assert!(!args.iter().any(|arg| arg.starts_with("max_size=")));
        assert!(args.iter().any(|arg| arg == "video_bit_rate=8000000"));
    }

    #[test]
    fn arguments_emit_custom_bit_rate_and_max_size() {
        let mut plan = sample_plan();
        plan.max_size = Some(720);
        plan.video_bit_rate = 2_000_000;
        let args = server_arguments(0, &plan);
        assert!(args.iter().any(|arg| arg == "max_size=720"));
        assert!(args.iter().any(|arg| arg == "video_bit_rate=2000000"));
        assert!(args.iter().any(|arg| arg == "scid=00000000"));
    }

    #[test]
    fn socket_name_uses_padded_hex_scid() {
        assert_eq!(abstract_socket_name(42), "scrcpy_0000002a");
        assert_eq!(abstract_socket_name(0x1234_5678), "scrcpy_12345678");
        assert_eq!(abstract_socket_name(0), "scrcpy_00000000");
        assert_eq!(abstract_socket_name(u32::MAX), "scrcpy_ffffffff");
    }

    #[test]
    fn one_socket_name_serves_every_channel() {
        assert_eq!(abstract_socket_name(42), "scrcpy_0000002a");
        assert!(!abstract_socket_name(42).contains("audio"));
        assert!(!abstract_socket_name(42).contains("control"));
    }
}
