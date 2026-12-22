//! WinADB 内的 scrcpy 3.3.4 投屏：会话计划、拆包、解码、控制和音频。
//!
//! 视频始终占第一条转发连接；音频和控制由计划开关决定是否再连。

pub mod audio;
pub mod control;
pub mod decoder;
pub mod launch;
pub mod protocol;
pub mod recorder;
pub mod server;
pub mod session;

use winadb_domain::DeviceSerial;

/// 一次待启动的投屏会话。
///
/// 默认上限避免 4K 画面直接灌进纹理把主机解码打满。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScrcpySessionPlan {
    pub device: DeviceSerial,
    /// 短边上限，像素；`None` 表示设备原生分辨率。
    pub max_size: Option<u32>,
    /// 目标视频码率，单位 bit/s。
    pub video_bit_rate: u32,
    /// 打开音频 socket；服务端默认 OPUS。
    pub enable_audio: bool,
    /// 打开控制 socket，用于注入触摸和按键。
    pub enable_control: bool,
    /// 退出时让服务端删掉 `/data/local/tmp/scrcpy-server.jar`。
    pub cleanup: bool,
}

impl ScrcpySessionPlan {
    pub const DEFAULT_MAX_SIZE: u32 = 1280;
    pub const DEFAULT_BIT_RATE: u32 = 8_000_000;

    pub fn new(device: DeviceSerial) -> Self {
        Self {
            device,
            max_size: Some(Self::DEFAULT_MAX_SIZE),
            video_bit_rate: Self::DEFAULT_BIT_RATE,
            enable_audio: false,
            enable_control: false,
            cleanup: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_cap_resolution_and_bit_rate() {
        let plan = ScrcpySessionPlan::new(DeviceSerial::new("emulator-5554").expect("serial"));
        assert_eq!(plan.max_size, Some(1280));
        assert_eq!(plan.video_bit_rate, 8_000_000);
        assert!(!plan.enable_audio);
        assert!(!plan.enable_control);
        assert!(plan.cleanup);
    }

    #[test]
    fn plan_fields_are_independently_toggleable() {
        let mut plan = ScrcpySessionPlan::new(DeviceSerial::new("emulator-5554").expect("serial"));
        plan.max_size = None;
        plan.enable_audio = true;
        plan.enable_control = true;
        plan.cleanup = false;
        plan.video_bit_rate = 4_000_000;
        assert!(plan.max_size.is_none());
        assert!(plan.enable_audio);
        assert!(plan.enable_control);
        assert!(!plan.cleanup);
        assert_eq!(plan.video_bit_rate, 4_000_000);
    }
}
