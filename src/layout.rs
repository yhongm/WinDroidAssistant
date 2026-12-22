//! 远程桌面布局与「仅远程桌面」可见性。几何计算与 UI 解耦，便于单测。

pub const MIRROR_CONTROLS_H: f32 = 44.0;
pub const MIRROR_BEZEL_PAD: f32 = 16.0;
pub const MIRROR_MIN_EDGE: f32 = 120.0;
pub const MIRROR_SCALE_MIN: f32 = 0.12;
pub const MIRROR_SCALE_MAX: f32 = 3.0;
/// 仅远程窗口把返回图标叠在画面上，不再预留信息条高度。
pub const MIRROR_ONLY_BAR_H: f32 = 0.0;
pub const CTRL_HEIGHT: f32 = 26.0;
/// 精简 UI 自动回退阈值：窗口/面板低于该宽度时只显示图标。
pub const TOP_COMPACT_W: f32 = 1280.0;
pub const WORKSPACE_COMPACT_W: f32 = 460.0;
pub const MIRROR_NAV_COMPACT_W: f32 = 340.0;

pub fn is_compact(manual_compact: bool, available_width: f32, threshold: f32) -> bool {
    manual_compact || available_width < threshold
}

/// 仅当投屏已成功运行且收到首帧画面时，才允许进入「仅远程桌面」模式。
pub fn can_enter_mirror_only(mirror_running: bool, has_frame: bool) -> bool {
    mirror_running && has_frame
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MirrorChrome {
    pub top_bar: bool,
    pub status_bar: bool,
    pub left_panel: bool,
    pub right_panel: bool,
    pub rails: bool,
    pub mirror_toolbar: bool,
    pub nav_controls: bool,
    pub resize_handle: bool,
    pub dialogs: bool,
    pub window_info: bool,
    pub return_normal: bool,
}

/// 仅远程桌面：其余按钮和控件全部关掉，只留画面和返回图标。
pub fn mirror_chrome(mirror_only: bool, left_open: bool, right_open: bool) -> MirrorChrome {
    if mirror_only {
        MirrorChrome {
            top_bar: false,
            status_bar: false,
            left_panel: false,
            right_panel: false,
            rails: false,
            mirror_toolbar: false,
            nav_controls: false,
            resize_handle: false,
            dialogs: false,
            window_info: false,
            return_normal: true,
        }
    } else {
        MirrorChrome {
            top_bar: true,
            status_bar: true,
            left_panel: left_open,
            right_panel: right_open,
            rails: true,
            mirror_toolbar: true,
            nav_controls: true,
            resize_handle: true,
            dialogs: true,
            window_info: true,
            return_normal: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MirrorFit {
    pub scale: f32,
    pub display: (f32, f32),
    pub viewport: (f32, f32),
}

/// 按同一比例缩放，避免宽高分别取整后把画面拉歪。
pub fn fit_mirror(
    device: (u32, u32),
    remain: (f32, f32),
    chrome_h: f32,
    manual_scale: Option<f32>,
    zoom_scale: Option<f32>,
) -> MirrorFit {
    let (dev_w, dev_h) = (device.0.max(1) as f32, device.1.max(1) as f32);
    let max_screen_h = (remain.1 - chrome_h).max(MIRROR_MIN_EDGE);
    let max_screen_w = (remain.0 - MIRROR_BEZEL_PAD).max(MIRROR_MIN_EDGE);
    let fit_scale = (max_screen_w / dev_w).min(max_screen_h / dev_h);
    let scale = if let Some(manual) = manual_scale {
        manual.clamp(MIRROR_SCALE_MIN, MIRROR_SCALE_MAX)
    } else {
        zoom_scale.unwrap_or(fit_scale)
    };
    let display = (
        (dev_w * scale).round().max(1.0),
        (dev_h * scale).round().max(1.0),
    );
    let overflow = display.0 > max_screen_w + 1.0 || display.1 > max_screen_h + 1.0;
    let viewport = if overflow {
        (display.0.min(max_screen_w), display.1.min(max_screen_h))
    } else {
        display
    };
    MirrorFit {
        scale,
        display,
        viewport,
    }
}

pub fn mirror_window_info(
    running: bool,
    connecting: bool,
    frame: (u32, u32),
    fallback: (u32, u32),
    frames: u64,
) -> String {
    if running {
        format!("远程窗口  {}×{}  ·  {}帧", frame.0, frame.1, frames)
    } else if connecting {
        format!("远程窗口  {}×{}  ·  正在连接", fallback.0, fallback.1)
    } else {
        format!("远程窗口  {}×{}", fallback.0, fallback.1)
    }
}

/// 同一行控件共用高度，列方向用同一宽度。
#[cfg(test)]
pub fn row_control_size(available_width: f32, count: usize) -> (f32, f32) {
    let count = count.max(1) as f32;
    let width = (available_width / count).clamp(36.0, 72.0);
    (width, CTRL_HEIGHT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_only_hides_window_info_and_keeps_return_icon() {
        let chrome = mirror_chrome(true, true, true);
        assert!(!chrome.top_bar);
        assert!(!chrome.status_bar);
        assert!(!chrome.left_panel);
        assert!(!chrome.right_panel);
        assert!(!chrome.rails);
        assert!(!chrome.mirror_toolbar);
        assert!(!chrome.nav_controls);
        assert!(!chrome.resize_handle);
        assert!(!chrome.dialogs);
        assert!(!chrome.window_info);
        assert!(chrome.return_normal);
        assert_eq!(MIRROR_ONLY_BAR_H, 0.0);
    }

    #[test]
    fn normal_mode_keeps_open_panels() {
        let chrome = mirror_chrome(false, true, false);
        assert!(chrome.top_bar);
        assert!(chrome.left_panel);
        assert!(!chrome.right_panel);
        assert!(chrome.rails);
        assert!(chrome.nav_controls);
        assert!(!chrome.return_normal);
    }

    #[test]
    fn fit_keeps_device_aspect_ratio() {
        let fit = fit_mirror((1440, 3200), (800.0, 900.0), MIRROR_CONTROLS_H, None, None);
        let aspect = fit.display.0 / fit.display.1;
        let device = 1440.0 / 3200.0;
        assert!((aspect - device).abs() < 0.01);
        assert!(fit.viewport.0 <= fit.display.0 + 0.1);
    }

    #[test]
    fn landscape_fit_uses_width_limit() {
        let fit = fit_mirror((3200, 2136), (900.0, 700.0), MIRROR_CONTROLS_H, None, None);
        assert!(fit.display.0 <= 900.0);
        let aspect = fit.display.0 / fit.display.1;
        assert!((aspect - 3200.0 / 2136.0).abs() < 0.01);
    }

    #[test]
    fn window_info_reports_live_frame_size() {
        assert_eq!(
            mirror_window_info(true, false, (1280, 856), (3200, 2136), 42),
            "远程窗口  1280×856  ·  42帧"
        );
        assert!(mirror_window_info(false, true, (0, 0), (1080, 2400), 0).contains("正在连接"));
    }

    #[test]
    fn row_controls_share_height_and_split_width() {
        let (w, h) = row_control_size(240.0, 3);
        assert_eq!(h, CTRL_HEIGHT);
        assert!((w - 72.0).abs() < f32::EPSILON);
        let (narrow, _) = row_control_size(210.0, 7);
        assert!(narrow >= 36.0);
    }

    #[test]
    fn compact_mode_respects_manual_and_narrow_fallback() {
        assert!(!is_compact(false, 1400.0, TOP_COMPACT_W));
        assert!(is_compact(false, 1180.0, TOP_COMPACT_W));
        assert!(is_compact(true, 1600.0, TOP_COMPACT_W));
        assert!(!is_compact(false, 520.0, WORKSPACE_COMPACT_W));
        assert!(is_compact(false, 400.0, WORKSPACE_COMPACT_W));
        assert!(!is_compact(false, 380.0, MIRROR_NAV_COMPACT_W));
        assert!(is_compact(false, 300.0, MIRROR_NAV_COMPACT_W));
    }

    #[test]
    fn mirror_only_requires_running_stream_and_frame() {
        assert!(!can_enter_mirror_only(false, false));
        assert!(!can_enter_mirror_only(true, false));
        assert!(!can_enter_mirror_only(false, true));
        assert!(can_enter_mirror_only(true, true));
    }
}
