/// 把画面上的点击位置换算成解码帧像素。
///
/// 控制协议的坐标活在帧像素空间，服务端再映射到真实屏幕。
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn frame_point(
    rect_min: (f32, f32),
    rect_size: (f32, f32),
    frame_size: (u32, u32),
    pos: (f32, f32),
) -> Option<(u32, u32)> {
    if frame_size.0 == 0 || frame_size.1 == 0 || rect_size.0 <= 0.0 || rect_size.1 <= 0.0 {
        return None;
    }
    let max_x = rect_min.0 + rect_size.0;
    let max_y = rect_min.1 + rect_size.1;
    if pos.0 < rect_min.0 || pos.1 < rect_min.1 || pos.0 > max_x || pos.1 > max_y {
        return None;
    }
    let relative_x = pos.0 - rect_min.0;
    let relative_y = pos.1 - rect_min.1;
    let x = (f64::from(relative_x) / f64::from(rect_size.0) * f64::from(frame_size.0)).floor();
    let y = (f64::from(relative_y) / f64::from(rect_size.1) * f64::from(frame_size.1)).floor();
    let x = x.clamp(0.0, f64::from(frame_size.0 - 1)) as u32;
    let y = y.clamp(0.0, f64::from(frame_size.1 - 1)) as u32;
    Some((x, y))
}

/// 解析 `host:port` 或单独主机名（默认 5555）。
pub fn parse_endpoint(input: &str) -> Option<(String, u16)> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((host, port)) = trimmed.rsplit_once(':')
        && !host.is_empty()
        && !host.contains(':')
        && let Ok(port) = port.parse::<u16>()
        && port > 0
    {
        return Some((host.to_owned(), port));
    }
    Some((trimmed.to_owned(), 5555))
}

/// 解析形如 `1080x2400` / `1080*2400` 的屏幕分辨率，限制在合理像素范围 `240..=7680`。
pub fn parse_resolution(input: &str) -> Option<(u32, u32)> {
    let normalized = input.trim().replace(['X', '*', '×'], "x");
    let (w_str, h_str) = normalized.split_once('x')?;
    let width = w_str.trim().parse::<u32>().ok()?;
    let height = h_str.trim().parse::<u32>().ok()?;
    if (240..=7680).contains(&width) && (240..=7680).contains(&height) {
        Some((width, height))
    } else {
        None
    }
}

pub fn format_kib(kib: u64) -> String {
    const MIB: f64 = 1024.0;
    const GIB: f64 = 1024.0 * 1024.0;
    let value = kib as f64;
    if value >= GIB {
        format!("{:.1} GB", value / GIB)
    } else if value >= MIB {
        format!("{:.1} MB", value / MIB)
    } else {
        format!("{kib} KB")
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let value = bytes as f64;
    if value >= GIB {
        format!("{:.1} GB", value / GIB)
    } else if value >= MIB {
        format!("{:.1} MB", value / MIB)
    } else if value >= KIB {
        format!("{:.1} KB", value / KIB)
    } else {
        format!("{bytes} B")
    }
}

pub fn screenshot_filename() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_screenshot_filename_from_unix(secs)
}

pub fn format_screenshot_filename_from_unix(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let rem = unix_secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);

    format!("WinDroidAssistant_{year:04}{m:02}{d:02}_{hour:02}{min:02}{sec:02}.png")
}

/// 返回系统默认下载目录；若环境变量缺失则回退到当前工作目录。
pub fn default_downloads_dir() -> std::path::PathBuf {
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let dir = std::path::PathBuf::from(profile).join("Downloads");
        if dir.is_dir() {
            return dir;
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let dir = std::path::PathBuf::from(home).join("Downloads");
        if dir.is_dir() {
            return dir;
        }
    }
    std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_screenshot_filename_with_timestamp() {
        assert_eq!(
            format_screenshot_filename_from_unix(0),
            "WinDroidAssistant_19700101_000000.png"
        );
        assert_eq!(
            format_screenshot_filename_from_unix(1_700_000_000),
            "WinDroidAssistant_20231114_221320.png"
        );
    }

    #[test]
    fn maps_center_click_into_frame() {
        let point = frame_point((10.0, 20.0), (100.0, 200.0), (50, 100), (60.0, 120.0));
        assert_eq!(point, Some((25, 50)));
    }

    #[test]
    fn rejects_click_outside_picture() {
        assert_eq!(
            frame_point((0.0, 0.0), (10.0, 10.0), (10, 10), (11.0, 5.0)),
            None
        );
    }

    #[test]
    fn parses_host_port_and_defaults() {
        assert_eq!(
            parse_endpoint("192.168.3.199:5555"),
            Some(("192.168.3.199".to_owned(), 5555))
        );
        assert_eq!(
            parse_endpoint("emulator-host"),
            Some(("emulator-host".to_owned(), 5555))
        );
        assert_eq!(parse_endpoint("  "), None);
    }

    #[test]
    fn parses_display_resolutions() {
        assert_eq!(parse_resolution("1080x2400"), Some((1080, 2400)));
        assert_eq!(parse_resolution(" 720*1600 "), Some((720, 1600)));
        assert_eq!(parse_resolution("100x100"), None);
        assert_eq!(parse_resolution("invalid"), None);
    }
}
