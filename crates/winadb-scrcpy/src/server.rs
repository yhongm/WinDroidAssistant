//! 内置 scrcpy 3.3.4 服务端 jar 与启动参数生成。

use std::borrow::Cow;

use crate::ScrcpySessionPlan;

/// 服务端协议版本号。
pub const SCRCPY_VERSION: &str = "3.3.4";

/// 官方未改动 jar 字节；由单元测试锁定 SHA-256 与长度。
pub const SERVER_JAR: &[u8] = include_bytes!("../assets/scrcpy-server-v3.3.4");

/// 默认远端 jar 路径。
pub const SERVER_REMOTE_PATH: &str = "/data/local/tmp/scrcpy-server.jar";

fn format_scid(scid: u32) -> String {
    format!("{scid:08x}")
}

/// 生成转发隧道使用的抽象 Unix 套接字名称 `scrcpy_<scid>`。
#[must_use]
pub fn abstract_socket_name(scid: u32) -> String {
    let mut name = String::with_capacity(15);
    name.push_str("scrcpy_");
    name.push_str(&format_scid(scid));
    name
}

fn bool_str(enabled: bool) -> &'static str {
    if enabled { "true" } else { "false" }
}

/// 构建 `app_process / com.genymobile.scrcpy.Server` 之后的命令行参数列表。
#[must_use]
pub fn server_arguments(scid: u32, plan: &ScrcpySessionPlan) -> Vec<String> {
    let mut pairs: Vec<(&'static str, Cow<'static, str>)> = Vec::with_capacity(10);
    pairs.push(("log_level", Cow::Borrowed("warn")));
    pairs.push(("scid", Cow::Owned(format_scid(scid))));
    pairs.push(("tunnel_forward", Cow::Borrowed("true")));
    pairs.push(("audio", Cow::Borrowed(bool_str(plan.enable_audio))));
    pairs.push(("control", Cow::Borrowed(bool_str(plan.enable_control))));
    pairs.push(("cleanup", Cow::Borrowed(bool_str(plan.cleanup))));
    pairs.push(("video_codec", Cow::Borrowed("h264")));
    pairs.push(("send_device_meta", Cow::Borrowed("false")));
    if let Some(limit) = plan.max_size {
        pairs.push(("max_size", Cow::Owned(limit.to_string())));
    }
    pairs.push(("video_bit_rate", Cow::Owned(plan.video_bit_rate.to_string())));

    let mut args = Vec::with_capacity(pairs.len() + 1);
    args.push(SCRCPY_VERSION.to_owned());
    for (key, value) in pairs {
        args.push(format!("{key}={value}"));
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use winadb_domain::DeviceSerial;

    const EXPECTED_HEX: &str = "8588238c9a5a00aa542906b6ec7e6d5541d9ffb9b5d0f6e1bc0e365e2303079e";
    const EXPECTED_LEN: usize = 90_980;

    fn sample_plan() -> ScrcpySessionPlan {
        ScrcpySessionPlan::new(DeviceSerial::new("emulator-5554").expect("serial"))
    }

    fn encode_hex(bytes: &[u8]) -> String {
        bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            use std::fmt::Write;
            let _ = write!(&mut out, "{b:02x}");
            out
        })
    }

    #[test]
    fn bundled_jar_matches_pinned_digest_and_size() {
        let digest = Sha256::digest(SERVER_JAR);
        assert_eq!(encode_hex(&digest), EXPECTED_HEX);
        assert_eq!(SERVER_JAR.len(), EXPECTED_LEN);
    }

    #[test]
    fn default_plan_builds_video_only_forward_args() {
        let args = server_arguments(0x0A0B_0C0D, &sample_plan());
        assert_eq!(args[0], SCRCPY_VERSION);
        let expected = [
            "log_level=warn",
            "scid=0a0b0c0d",
            "tunnel_forward=true",
            "audio=false",
            "control=false",
            "cleanup=true",
            "video_codec=h264",
            "send_device_meta=false",
            "max_size=1280",
            "video_bit_rate=8000000",
        ];
        for entry in expected {
            assert!(args.iter().any(|item| item == entry), "missing {entry}");
        }
    }

    #[test]
    fn optional_flags_and_limits_are_reflected() {
        let mut plan = sample_plan();
        plan.enable_audio = true;
        plan.enable_control = true;
        plan.cleanup = false;
        plan.max_size = None;
        plan.video_bit_rate = 3_500_000;

        let args = server_arguments(0, &plan);
        assert!(args.iter().any(|item| item == "scid=00000000"));
        assert!(args.iter().any(|item| item == "audio=true"));
        assert!(args.iter().any(|item| item == "control=true"));
        assert!(args.iter().any(|item| item == "cleanup=false"));
        assert!(!args.iter().any(|item| item.starts_with("max_size=")));
        assert!(args.iter().any(|item| item == "video_bit_rate=3500000"));
    }

    #[test]
    fn socket_name_is_shared_and_zero_padded() {
        assert_eq!(abstract_socket_name(0), "scrcpy_00000000");
        assert_eq!(abstract_socket_name(0x2A), "scrcpy_0000002a");
        assert_eq!(abstract_socket_name(u32::MAX), "scrcpy_ffffffff");
    }
}
