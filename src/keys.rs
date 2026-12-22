use eframe::egui;
use winadb_scrcpy::control::keycode;

/// 只映射有明确 Android 对应关系的物理键；字母走文本注入。
pub fn keycode_for(key: egui::Key) -> Option<u32> {
    Some(match key {
        egui::Key::ArrowUp => keycode::DPAD_UP,
        egui::Key::ArrowDown => keycode::DPAD_DOWN,
        egui::Key::ArrowLeft => keycode::DPAD_LEFT,
        egui::Key::ArrowRight => keycode::DPAD_RIGHT,
        egui::Key::Enter => keycode::ENTER,
        egui::Key::Backspace => keycode::DEL,
        egui::Key::Delete => keycode::FORWARD_DEL,
        egui::Key::Home => keycode::MOVE_HOME,
        egui::Key::End => keycode::MOVE_END,
        egui::Key::PageUp => keycode::PAGE_UP,
        egui::Key::PageDown => keycode::PAGE_DOWN,
        egui::Key::Insert => keycode::INSERT,
        egui::Key::Tab => keycode::TAB,
        egui::Key::Space => keycode::SPACE,
        egui::Key::Escape => keycode::ESCAPE,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_navigation_keys() {
        assert_eq!(keycode_for(egui::Key::Escape), Some(keycode::ESCAPE));
        assert_eq!(keycode_for(egui::Key::A), None);
    }
}
