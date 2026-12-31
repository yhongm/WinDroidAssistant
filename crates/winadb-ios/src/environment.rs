//! Environment diagnostics for iOS mirroring & control on Windows, macOS, and Linux.

use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct IosEnvironment {
    /// Whether `usbmuxd` is reachable (Apple Devices / iTunes on Windows, built-in daemon on macOS).
    pub usbmuxd_available: bool,
    /// Path to `ffmpeg` executable if found.
    pub ffmpeg_path: Option<PathBuf>,
}

impl IosEnvironment {
    /// Whether both `usbmuxd` and `ffmpeg` are ready for mirroring.
    #[must_use]
    pub fn ready_for_mirror(&self) -> bool {
        self.usbmuxd_available && self.ffmpeg_path.is_some()
    }

    /// Concise human-readable status note for UI display (Chinese).
    #[must_use]
    pub fn summary_zh(&self) -> String {
        match (self.usbmuxd_available, self.ffmpeg_path.is_some()) {
            (true, true) => "iOS 环境就绪 (usbmuxd + ffmpeg)".to_owned(),
            (false, true) => {
                if cfg!(target_os = "macos") {
                    "未检测到系统 usbmuxd 服务 (/var/run/usbmuxd)，请重新插拔数据线".to_owned()
                } else {
                    "未检测到 Apple 驱动 (usbmuxd)，请安装「Apple 设备」或 iTunes".to_owned()
                }
            }
            (true, false) => {
                if cfg!(target_os = "macos") {
                    "usbmuxd 已就绪，但未检测到 ffmpeg（可执行 brew install ffmpeg）".to_owned()
                } else {
                    "iOS 已连接驱动，但未检测到 ffmpeg，无法解码投屏画面".to_owned()
                }
            }
            (false, false) => {
                if cfg!(target_os = "macos") {
                    "未检测到 usbmuxd 与 ffmpeg（可执行 brew install ffmpeg）".to_owned()
                } else {
                    "未检测到 Apple 驱动 (usbmuxd) 与 ffmpeg".to_owned()
                }
            }
        }
    }

    /// Concise human-readable status note for UI display (English).
    #[must_use]
    pub fn summary_en(&self) -> String {
        match (self.usbmuxd_available, self.ffmpeg_path.is_some()) {
            (true, true) => "iOS ready (usbmuxd + ffmpeg)".to_owned(),
            (false, true) => {
                if cfg!(target_os = "macos") {
                    "macOS usbmuxd (/var/run/usbmuxd) not reachable; replug cable".to_owned()
                } else {
                    "Apple driver (usbmuxd) missing; install Apple Devices or iTunes".to_owned()
                }
            }
            (true, false) => {
                if cfg!(target_os = "macos") {
                    "usbmuxd ready, but ffmpeg not found (run: brew install ffmpeg)".to_owned()
                } else {
                    "Apple driver ready, but ffmpeg not found for video decode".to_owned()
                }
            }
            (false, false) => {
                if cfg!(target_os = "macos") {
                    "Missing usbmuxd and ffmpeg (run: brew install ffmpeg)".to_owned()
                } else {
                    "Missing Apple driver (usbmuxd) and ffmpeg".to_owned()
                }
            }
        }
    }
}

/// Probe local `usbmuxd` availability and `ffmpeg` binary.
pub async fn probe_environment() -> IosEnvironment {
    let usbmuxd_available = check_usbmuxd().await;
    let ffmpeg_path = locate_ffmpeg();
    IosEnvironment {
        usbmuxd_available,
        ffmpeg_path,
    }
}

async fn check_usbmuxd() -> bool {
    #[cfg(windows)]
    {
        tokio::time::timeout(
            Duration::from_millis(350),
            tokio::net::TcpStream::connect("127.0.0.1:27015"),
        )
        .await
        .is_ok_and(|res| res.is_ok())
    }
    #[cfg(unix)]
    {
        tokio::time::timeout(
            Duration::from_millis(350),
            tokio::net::UnixStream::connect("/var/run/usbmuxd"),
        )
        .await
        .is_ok_and(|res| res.is_ok())
    }
}

/// Locate `ffmpeg` via `WINADB_FFMPEG`, app-bundle adjacent binary, `PATH`,
/// and standard Homebrew locations on macOS (GUI apps often omit `/opt/homebrew/bin`).
#[must_use]
pub fn locate_ffmpeg() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("WINADB_FFMPEG") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }
    let exe_name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };

    // Check next to the running binary (e.g. WinDroidAssistant.app/Contents/MacOS/ffmpeg).
    if let Ok(current) = std::env::current_exe()
        && let Some(dir) = current.parent()
    {
        let sibling = dir.join(exe_name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        for fallback in ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"] {
            let candidate = PathBuf::from(fallback);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

/// Platform-appropriate error text when `usbmuxd` cannot be reached.
#[must_use]
pub fn usbmuxd_error_message() -> &'static str {
    if cfg!(target_os = "macos") {
        "无法连接系统 usbmuxd (/var/run/usbmuxd)，请重新插拔数据线或重启 macOS 后重试"
    } else {
        "无法连接 usbmuxd（请确认已安装并运行 Apple 设备 / iTunes）"
    }
}
