//! Mapping from `winadb_domain::MirrorInput` to CoreDevice HID events.

use winadb_domain::{MirrorInput, MirrorTouchAction};

/// Logical HID action sent to `IndigoHidClient` on the iOS device.
#[derive(Clone, Debug, PartialEq)]
pub enum IosHidAction {
    /// Touch start / move / end in display pixel coordinates.
    Touch {
        x: f64,
        y: f64,
        phase: IosTouchPhase,
    },
    /// Synthetic drag swipe for mouse wheel scrolling.
    SwipeScroll {
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
    },
    /// Consumer / system button press (e.g. Home, Power/Lock, Volume Up/Down).
    Button {
        usage_page: u64,
        usage_code: u64,
        pressed: bool,
    },
    /// Keyboard HID usage (`0x07` Keyboard/Keypad page).
    Key { usage_code: u64, pressed: bool },
    /// Plain ASCII text sequence typed key-by-key.
    Text(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IosTouchPhase {
    Start,
    Move,
    End,
}

/// Convert a generic `MirrorInput` into an `IosHidAction`.
///
/// Android keycodes used by the shared toolbar (`HOME`, `POWER`, `VOLUME_UP`,
/// `VOLUME_DOWN`, `BACK`, `APP_SWITCH`) are mapped onto the matching Apple
/// HID Consumer/Desktop usages or edge gestures.
#[must_use]
pub fn map_mirror_input(input: &MirrorInput, width: u32, height: u32) -> Option<IosHidAction> {
    let w = f64::from(width.max(1));
    let h = f64::from(height.max(1));
    match input {
        MirrorInput::Touch {
            action, x, y, ..
        } => {
            let phase = match action {
                MirrorTouchAction::Down => IosTouchPhase::Start,
                MirrorTouchAction::Move => IosTouchPhase::Move,
                MirrorTouchAction::Up | MirrorTouchAction::Cancel => IosTouchPhase::End,
            };
            Some(IosHidAction::Touch {
                x: f64::from(*x).clamp(0.0, w),
                y: f64::from(*y).clamp(0.0, h),
                phase,
            })
        }
        MirrorInput::Scroll {
            x,
            y,
            hscroll,
            vscroll,
        } => {
            let dx = f64::from(*hscroll) * 80.0;
            let dy = f64::from(*vscroll) * 80.0;
            if dx.abs() < 1.0 && dy.abs() < 1.0 {
                return None;
            }
            Some(IosHidAction::SwipeScroll {
                x: f64::from(*x).clamp(0.0, w),
                y: f64::from(*y).clamp(0.0, h),
                dx,
                dy,
            })
        }
        MirrorInput::Key { pressed, keycode } => map_android_keycode(*keycode, *pressed),
        MirrorInput::Text(text) if !text.is_empty() => Some(IosHidAction::Text(text.clone())),
        MirrorInput::Text(_) | MirrorInput::ResetVideo => None,
    }
}

fn map_android_keycode(keycode: u32, pressed: bool) -> Option<IosHidAction> {
    // Common Android KEYCODE_* constants used in WinDroidAssistant UI toolbar & keyboard forwarder.
    match keycode {
        // KEYCODE_HOME = 3 -> Consumer Menu (0x0C, 0x40)
        3 => Some(IosHidAction::Button {
            usage_page: 0x0C,
            usage_code: 0x40,
            pressed,
        }),
        // KEYCODE_POWER = 26 -> Consumer Power (0x0C, 0x30)
        26 => Some(IosHidAction::Button {
            usage_page: 0x0C,
            usage_code: 0x30,
            pressed,
        }),
        // KEYCODE_VOLUME_UP = 24 -> Consumer Volume Increment (0x0C, 0xE9)
        24 => Some(IosHidAction::Button {
            usage_page: 0x0C,
            usage_code: 0xE9,
            pressed,
        }),
        // KEYCODE_VOLUME_DOWN = 25 -> Consumer Volume Decrement (0x0C, 0xEA)
        25 => Some(IosHidAction::Button {
            usage_page: 0x0C,
            usage_code: 0xEA,
            pressed,
        }),
        // KEYCODE_ENTER = 66 -> HID Return (0x28)
        66 => Some(IosHidAction::Key {
            usage_code: 0x28,
            pressed,
        }),
        // KEYCODE_DEL = 67 -> HID Backspace (0x2A)
        67 => Some(IosHidAction::Key {
            usage_code: 0x2A,
            pressed,
        }),
        // KEYCODE_TAB = 61 -> HID Tab (0x2B)
        61 => Some(IosHidAction::Key {
            usage_code: 0x2B,
            pressed,
        }),
        // KEYCODE_SPACE = 62 -> HID Space (0x2C)
        62 => Some(IosHidAction::Key {
            usage_code: 0x2C,
            pressed,
        }),
        // KEYCODE_ESCAPE = 111 / KEYCODE_BACK = 4 -> HID Escape (0x29)
        4 | 111 => Some(IosHidAction::Key {
            usage_code: 0x29,
            pressed,
        }),
        // KEYCODE_DPAD_RIGHT/LEFT/DOWN/UP
        22 => Some(IosHidAction::Key {
            usage_code: 0x4F,
            pressed,
        }),
        21 => Some(IosHidAction::Key {
            usage_code: 0x50,
            pressed,
        }),
        20 => Some(IosHidAction::Key {
            usage_code: 0x51,
            pressed,
        }),
        19 => Some(IosHidAction::Key {
            usage_code: 0x52,
            pressed,
        }),
        // KEYCODE_A..=KEYCODE_Z (29..=54) -> HID 0x04..=0x1D
        29..=54 => Some(IosHidAction::Key {
            usage_code: u64::from(keycode - 29 + 0x04),
            pressed,
        }),
        // KEYCODE_0 (7) -> HID 0x27, KEYCODE_1..=9 (8..=16) -> HID 0x1E..=0x26
        7 => Some(IosHidAction::Key {
            usage_code: 0x27,
            pressed,
        }),
        8..=16 => Some(IosHidAction::Key {
            usage_code: u64::from(keycode - 8 + 0x1E),
            pressed,
        }),
        _ => None,
    }
}

/// Map an ASCII character to `(shift_needed, hid_usage_code)` on page `0x07`.
#[must_use]
pub fn ascii_to_hid_usage(ch: char) -> Option<(bool, u64)> {
    match ch {
        'a'..='z' => Some((false, u64::from((ch as u8) - b'a') + 0x04)),
        'A'..='Z' => Some((true, u64::from((ch as u8) - b'A') + 0x04)),
        '1'..='9' => Some((false, u64::from((ch as u8) - b'1') + 0x1E)),
        '0' => Some((false, 0x27)),
        '\n' | '\r' => Some((false, 0x28)),
        '\t' => Some((false, 0x2B)),
        ' ' => Some((false, 0x2C)),
        '-' => Some((false, 0x2D)),
        '_' => Some((true, 0x2D)),
        '=' => Some((false, 0x2E)),
        '+' => Some((true, 0x2E)),
        '.' => Some((false, 0x37)),
        ',' => Some((false, 0x36)),
        '/' => Some((false, 0x38)),
        ':' => Some((true, 0x33)),
        ';' => Some((false, 0x33)),
        '@' => Some((true, 0x1F)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winadb_domain::MirrorPointer;

    #[test]
    fn maps_touch_and_clamps_to_display_bounds() {
        let input = MirrorInput::Touch {
            action: MirrorTouchAction::Down,
            pointer: MirrorPointer::GenericFinger,
            x: 2000,
            y: 100,
        };
        assert_eq!(
            map_mirror_input(&input, 1179, 2556),
            Some(IosHidAction::Touch {
                x: 1179.0,
                y: 100.0,
                phase: IosTouchPhase::Start
            })
        );
    }

    #[test]
    fn maps_home_and_power_buttons() {
        assert_eq!(
            map_mirror_input(
                &MirrorInput::Key {
                    pressed: true,
                    keycode: 3
                },
                1179,
                2556
            ),
            Some(IosHidAction::Button {
                usage_page: 0x0C,
                usage_code: 0x40,
                pressed: true
            })
        );
        assert_eq!(
            map_mirror_input(
                &MirrorInput::Key {
                    pressed: false,
                    keycode: 26
                },
                1179,
                2556
            ),
            Some(IosHidAction::Button {
                usage_page: 0x0C,
                usage_code: 0x30,
                pressed: false
            })
        );
    }

    #[test]
    fn maps_ascii_text_with_shift() {
        assert_eq!(ascii_to_hid_usage('a'), Some((false, 0x04)));
        assert_eq!(ascii_to_hid_usage('A'), Some((true, 0x04)));
        assert_eq!(ascii_to_hid_usage('0'), Some((false, 0x27)));
        assert_eq!(ascii_to_hid_usage(' '), Some((false, 0x2C)));
    }
}
