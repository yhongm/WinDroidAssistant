//! scrcpy 3.3.4 控制通道消息序列化、输入转换与异步读写。

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use winadb_domain::{BridgeError, ErrorCode, MirrorInput, MirrorPointer, MirrorTouchAction};

/// 单条控制消息缓冲区上限（256 KiB）。
pub const CONTROL_MSG_MAX_SIZE: usize = 1 << 18;
/// `InjectText` 文本载荷最大 UTF-8 字节数。
pub const INJECT_TEXT_MAX_LEN: usize = 300;
/// `SetClipboard` 文本载荷上限（扣除 14 字节消息头）。
pub const CLIPBOARD_TEXT_MAX_LEN: usize = CONTROL_MSG_MAX_SIZE - 14;

/// 鼠标指针标识。
pub const POINTER_ID_MOUSE: u64 = u64::MAX;
/// 单指触控指针标识。
pub const POINTER_ID_GENERIC_FINGER: u64 = u64::MAX - 1;
/// 双指缩放/旋转模拟副指指针标识。
pub const POINTER_ID_VIRTUAL_FINGER: u64 = u64::MAX - 2;

/// 与 scrcpy 3.3.4 `enum sc_control_msg_type` 一致的消息类型编号。
#[repr(u8)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ControlMsgType {
    InjectKeycode = 0,
    InjectText = 1,
    InjectTouchEvent = 2,
    InjectScrollEvent = 3,
    BackOrScreenOn = 4,
    ExpandNotificationPanel = 5,
    ExpandSettingsPanel = 6,
    CollapsePanels = 7,
    GetClipboard = 8,
    SetClipboard = 9,
    SetDisplayPower = 10,
    RotateDevice = 11,
    UhidCreate = 12,
    UhidInput = 13,
    UhidDestroy = 14,
    OpenHardKeyboardSettings = 15,
    StartApp = 16,
    ResetVideo = 17,
}

impl From<ControlMsgType> for u8 {
    fn from(value: ControlMsgType) -> Self {
        value as u8
    }
}

/// Android 按键动作。
#[repr(u8)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum KeyAction {
    Down = 0,
    Up = 1,
}

/// Android 触控动作子集。
#[repr(u8)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum MotionAction {
    Down = 0,
    Up = 1,
    Move = 2,
    Cancel = 3,
    Outside = 4,
    PointerDown = 5,
    PointerUp = 6,
    HoverMove = 7,
    Scroll = 8,
    HoverEnter = 9,
    HoverExit = 10,
    ButtonPress = 11,
    ButtonRelease = 12,
}

/// Android `AMotionEventButton` 位掩码。
#[repr(u32)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum MotionButton {
    Primary = 1 << 0,
    Secondary = 1 << 1,
    Tertiary = 1 << 2,
    Back = 1 << 3,
    Forward = 1 << 4,
    StylusPrimary = 1 << 5,
    StylusSecondary = 1 << 6,
}

impl From<MotionButton> for u32 {
    fn from(value: MotionButton) -> Self {
        value as u32
    }
}

/// Android 按键修饰键位掩码。
pub mod meta_state {
    pub const NONE: u32 = 0;
    pub const SHIFT_ON: u32 = 0x01;
    pub const SHIFT_LEFT_ON: u32 = 0x40;
    pub const SHIFT_RIGHT_ON: u32 = 0x80;
    pub const CTRL_ON: u32 = 0x1000;
    pub const CTRL_LEFT_ON: u32 = 0x4000;
    pub const CTRL_RIGHT_ON: u32 = 0x8000;
    pub const ALT_ON: u32 = 0x02;
    pub const ALT_LEFT_ON: u32 = 0x10;
    pub const ALT_RIGHT_ON: u32 = 0x20;
    pub const META_ON: u32 = 0x0004;
    pub const META_LEFT_ON: u32 = 0x0008;
    pub const META_RIGHT_ON: u32 = 0x0020;
}

/// Android `KeyEvent` 常用键码常量。
pub mod keycode {
    pub const HOME: u32 = 3;
    pub const BACK: u32 = 4;
    pub const DPAD_UP: u32 = 19;
    pub const DPAD_DOWN: u32 = 20;
    pub const DPAD_LEFT: u32 = 21;
    pub const DPAD_RIGHT: u32 = 22;
    pub const DPAD_CENTER: u32 = 23;
    pub const VOLUME_UP: u32 = 24;
    pub const VOLUME_DOWN: u32 = 25;
    pub const POWER: u32 = 26;
    pub const TAB: u32 = 61;
    pub const SPACE: u32 = 62;
    pub const ENTER: u32 = 66;
    pub const DEL: u32 = 67;
    pub const PAGE_UP: u32 = 92;
    pub const PAGE_DOWN: u32 = 93;
    pub const ESCAPE: u32 = 111;
    pub const FORWARD_DEL: u32 = 112;
    pub const MOVE_HOME: u32 = 122;
    pub const MOVE_END: u32 = 123;
    pub const INSERT: u32 = 124;
    pub const MENU: u32 = 82;
    pub const APP_SWITCH: u32 = 187;
}

/// `GetClipboard` 复制模式。
#[repr(u8)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum CopyKey {
    None = 0,
    Copy = 1,
    Cut = 2,
}

/// 待发送控制消息。
#[derive(Clone, Debug, PartialEq)]
pub enum ControlMsg<'a> {
    InjectKeycode {
        action: KeyAction,
        keycode: u32,
        repeat: u32,
        metastate: u32,
    },
    InjectText(&'a str),
    InjectTouchEvent {
        action: MotionAction,
        pointer_id: u64,
        x: u32,
        y: u32,
        screen_width: u16,
        screen_height: u16,
        pressure: f32,
        action_button: u32,
        buttons: u32,
    },
    InjectScrollEvent {
        x: u32,
        y: u32,
        screen_width: u16,
        screen_height: u16,
        hscroll: f32,
        vscroll: f32,
        buttons: u32,
    },
    BackOrScreenOn(KeyAction),
    ExpandNotificationPanel,
    ExpandSettingsPanel,
    CollapsePanels,
    GetClipboard(CopyKey),
    SetClipboard {
        sequence: u64,
        paste: bool,
        text: &'a str,
    },
    SetDisplayPower(bool),
    RotateDevice,
    OpenHardKeyboardSettings,
    StartApp(&'a str),
    ResetVideo,
}

struct Encoder<'a> {
    dst: &'a mut [u8],
    offset: usize,
}

impl<'a> Encoder<'a> {
    fn new(dst: &'a mut [u8]) -> Self {
        Self { dst, offset: 0 }
    }

    fn emit(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        let next = self
            .offset
            .checked_add(bytes.len())
            .ok_or("control message overflow")?;
        let target = self
            .dst
            .get_mut(self.offset..next)
            .ok_or("control buffer too small")?;
        target.copy_from_slice(bytes);
        self.offset = next;
        Ok(())
    }

    fn emit_tag(&mut self, tag: ControlMsgType) -> Result<(), &'static str> {
        self.emit(&[tag.into()])
    }

    fn emit_u8(&mut self, v: u8) -> Result<(), &'static str> {
        self.emit(&[v])
    }

    fn emit_u16(&mut self, v: u16) -> Result<(), &'static str> {
        self.emit(&v.to_be_bytes())
    }

    fn emit_i16(&mut self, v: i16) -> Result<(), &'static str> {
        self.emit(&v.to_be_bytes())
    }

    fn emit_u32(&mut self, v: u32) -> Result<(), &'static str> {
        self.emit(&v.to_be_bytes())
    }

    fn emit_u64(&mut self, v: u64) -> Result<(), &'static str> {
        self.emit(&v.to_be_bytes())
    }

    fn emit_text_u32(&mut self, text: &str, max_bytes: usize) -> Result<(), &'static str> {
        let raw = text.as_bytes();
        if raw.len() > max_bytes {
            return Err("control text payload exceeds limit");
        }
        let len = u32::try_from(raw.len()).map_err(|_| "text length exceeds u32")?;
        self.emit_u32(len)?;
        self.emit(raw)
    }

    fn emit_text_u16(&mut self, text: &str) -> Result<(), &'static str> {
        let raw = text.as_bytes();
        let len = u16::try_from(raw.len()).map_err(|_| "app name exceeds u16")?;
        self.emit_u16(len)?;
        self.emit(raw)
    }
}

/// `[0.0, 1.0]` 压力值按截断语义量化为 16 位无符号定点（对齐服务端 `sc_float_to_u16fp`）。
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn pressure_to_u16fp(value: f32) -> u16 {
    let scaled = value.clamp(0.0, 1.0) * 65_536.0;
    if scaled >= f32::from(u16::MAX) {
        u16::MAX
    } else {
        scaled as u16
    }
}

/// 滚轮格数（`[-16, 16]`）按截断语义量化为 16 位有符号定点（对齐服务端 `sc_float_to_i16fp`）。
#[allow(clippy::cast_possible_truncation)]
fn scroll_to_i16fp(notches: f32) -> i16 {
    let scaled = (notches / 16.0).clamp(-1.0, 1.0) * 32_768.0;
    if scaled >= 32_767.0 {
        i16::MAX
    } else if scaled <= -32_768.0 {
        i16::MIN
    } else {
        scaled as i16
    }
}

/// 将控制消息序列化到 `buf`，返回写入的字节数。
pub fn serialize(msg: &ControlMsg<'_>, buf: &mut [u8]) -> Result<usize, &'static str> {
    if buf.len() < CONTROL_MSG_MAX_SIZE {
        return Err("destination buffer smaller than CONTROL_MSG_MAX_SIZE");
    }
    let mut enc = Encoder::new(buf);
    match msg {
        ControlMsg::InjectKeycode {
            action,
            keycode,
            repeat,
            metastate,
        } => {
            enc.emit_tag(ControlMsgType::InjectKeycode)?;
            enc.emit_u8(*action as u8)?;
            enc.emit_u32(*keycode)?;
            enc.emit_u32(*repeat)?;
            enc.emit_u32(*metastate)?;
        }
        ControlMsg::InjectText(text) => {
            enc.emit_tag(ControlMsgType::InjectText)?;
            enc.emit_text_u32(text, INJECT_TEXT_MAX_LEN)?;
        }
        ControlMsg::InjectTouchEvent {
            action,
            pointer_id,
            x,
            y,
            screen_width,
            screen_height,
            pressure,
            action_button,
            buttons,
        } => {
            enc.emit_tag(ControlMsgType::InjectTouchEvent)?;
            enc.emit_u8(*action as u8)?;
            enc.emit_u64(*pointer_id)?;
            enc.emit_u32(*x)?;
            enc.emit_u32(*y)?;
            enc.emit_u16(*screen_width)?;
            enc.emit_u16(*screen_height)?;
            enc.emit_u16(pressure_to_u16fp(*pressure))?;
            enc.emit_u32(*action_button)?;
            enc.emit_u32(*buttons)?;
        }
        ControlMsg::InjectScrollEvent {
            x,
            y,
            screen_width,
            screen_height,
            hscroll,
            vscroll,
            buttons,
        } => {
            enc.emit_tag(ControlMsgType::InjectScrollEvent)?;
            enc.emit_u32(*x)?;
            enc.emit_u32(*y)?;
            enc.emit_u16(*screen_width)?;
            enc.emit_u16(*screen_height)?;
            enc.emit_i16(scroll_to_i16fp(*hscroll))?;
            enc.emit_i16(scroll_to_i16fp(*vscroll))?;
            enc.emit_u32(*buttons)?;
        }
        ControlMsg::BackOrScreenOn(action) => {
            enc.emit_tag(ControlMsgType::BackOrScreenOn)?;
            enc.emit_u8(*action as u8)?;
        }
        ControlMsg::ExpandNotificationPanel => {
            enc.emit_tag(ControlMsgType::ExpandNotificationPanel)?;
        }
        ControlMsg::ExpandSettingsPanel => {
            enc.emit_tag(ControlMsgType::ExpandSettingsPanel)?;
        }
        ControlMsg::CollapsePanels => {
            enc.emit_tag(ControlMsgType::CollapsePanels)?;
        }
        ControlMsg::GetClipboard(key) => {
            enc.emit_tag(ControlMsgType::GetClipboard)?;
            enc.emit_u8(*key as u8)?;
        }
        ControlMsg::SetClipboard {
            sequence,
            paste,
            text,
        } => {
            enc.emit_tag(ControlMsgType::SetClipboard)?;
            enc.emit_u64(*sequence)?;
            enc.emit_u8(u8::from(*paste))?;
            enc.emit_text_u32(text, CLIPBOARD_TEXT_MAX_LEN)?;
        }
        ControlMsg::SetDisplayPower(on) => {
            enc.emit_tag(ControlMsgType::SetDisplayPower)?;
            enc.emit_u8(u8::from(*on))?;
        }
        ControlMsg::RotateDevice => {
            enc.emit_tag(ControlMsgType::RotateDevice)?;
        }
        ControlMsg::OpenHardKeyboardSettings => {
            enc.emit_tag(ControlMsgType::OpenHardKeyboardSettings)?;
        }
        ControlMsg::StartApp(name) => {
            enc.emit_tag(ControlMsgType::StartApp)?;
            enc.emit_text_u16(name)?;
        }
        ControlMsg::ResetVideo => {
            enc.emit_tag(ControlMsgType::ResetVideo)?;
        }
    }
    Ok(enc.offset)
}

/// 在 UTF-8 字符边界上将文本截断到不超过 `max_bytes`。
#[must_use]
pub fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
    text.char_indices()
        .take_while(|(idx, ch)| idx + ch.len_utf8() <= max_bytes)
        .last()
        .map_or("", |(idx, ch)| &text[..idx + ch.len_utf8()])
}

/// 将领域层 `MirrorInput` 映射为 scrcpy 协议控制消息。
#[must_use]
pub fn control_message(input: &MirrorInput, screen: (u16, u16)) -> ControlMsg<'_> {
    let (screen_width, screen_height) = screen;
    match input {
        MirrorInput::Touch {
            action,
            pointer,
            x,
            y,
        } => {
            let (motion, pressure, base_button) = match action {
                MirrorTouchAction::Down => (MotionAction::Down, 1.0, MotionButton::Primary as u32),
                MirrorTouchAction::Move => (MotionAction::Move, 1.0, MotionButton::Primary as u32),
                MirrorTouchAction::Up => (MotionAction::Up, 0.0, 0),
                MirrorTouchAction::Cancel => (MotionAction::Cancel, 0.0, 0),
            };
            let (pointer_id, button) = match pointer {
                MirrorPointer::GenericFinger => (POINTER_ID_GENERIC_FINGER, base_button),
                MirrorPointer::VirtualFinger => (POINTER_ID_VIRTUAL_FINGER, 0),
            };
            ControlMsg::InjectTouchEvent {
                action: motion,
                pointer_id,
                x: *x,
                y: *y,
                screen_width,
                screen_height,
                pressure,
                action_button: button,
                buttons: button,
            }
        }
        MirrorInput::Scroll {
            x,
            y,
            hscroll,
            vscroll,
        } => ControlMsg::InjectScrollEvent {
            x: *x,
            y: *y,
            screen_width,
            screen_height,
            hscroll: *hscroll,
            vscroll: *vscroll,
            buttons: MotionButton::Primary as u32,
        },
        MirrorInput::Key { pressed, keycode } => ControlMsg::InjectKeycode {
            action: if *pressed {
                KeyAction::Down
            } else {
                KeyAction::Up
            },
            keycode: *keycode,
            repeat: 0,
            metastate: meta_state::NONE,
        },
        MirrorInput::Text(text) => ControlMsg::InjectText(truncate_utf8(text, INJECT_TEXT_MAX_LEN)),
        MirrorInput::ResetVideo => ControlMsg::ResetVideo,
    }
}

/// 持有复用发送缓冲区的控制通道异步写入端。
#[derive(Debug)]
pub struct ControlMessageWriter {
    socket: TcpStream,
    scratch: Box<[u8]>,
}

impl ControlMessageWriter {
    pub fn from_socket(socket: TcpStream) -> Self {
        Self {
            socket,
            scratch: vec![0u8; CONTROL_MSG_MAX_SIZE].into_boxed_slice(),
        }
    }

    pub async fn send(&mut self, msg: ControlMsg<'_>) -> Result<(), BridgeError> {
        let len = serialize(&msg, &mut self.scratch).map_err(|err| {
            BridgeError::new(ErrorCode::Internal, "scrcpy.control.serialize_failed", err)
        })?;
        self.socket
            .write_all(&self.scratch[..len])
            .await
            .map_err(|err| {
                BridgeError::new(
                    ErrorCode::AdbFailed,
                    "scrcpy.control.write_failed",
                    err.to_string(),
                )
            })?;
        self.socket.flush().await.map_err(|err| {
            BridgeError::new(
                ErrorCode::AdbFailed,
                "scrcpy.control.flush_failed",
                err.to_string(),
            )
        })
    }
}

/// 服务端回传给客户端的控制消息。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeviceMessage {
    Clipboard { sequence: u64, text: String },
}

const DEVICE_CLIPBOARD_TAG: u8 = 0;
const DEVICE_CLIPBOARD_HEADER_LEN: usize = 13;

/// 从接收缓冲中解析一条完整设备消息；数据不足时返回 `Ok(None)`。
pub fn parse_device_message(buf: &mut Vec<u8>) -> Result<Option<DeviceMessage>, &'static str> {
    let Some((&tag, rest)) = buf.split_first() else {
        return Ok(None);
    };
    if tag != DEVICE_CLIPBOARD_TAG {
        return Err("unknown device message kind");
    }
    let Some(header) = rest.first_chunk::<12>() else {
        return Ok(None);
    };
    let sequence = u64::from_be_bytes([
        header[0], header[1], header[2], header[3], header[4], header[5], header[6], header[7],
    ]);
    let text_len = u32::from_be_bytes([header[8], header[9], header[10], header[11]]) as usize;
    let total = DEVICE_CLIPBOARD_HEADER_LEN
        .checked_add(text_len)
        .ok_or("clipboard frame length overflow")?;
    if buf.len() < total {
        return Ok(None);
    }
    let payload = buf[DEVICE_CLIPBOARD_HEADER_LEN..total].to_vec();
    let text = String::from_utf8(payload).map_err(|_| "clipboard text is not utf-8")?;
    buf.drain(..total);
    Ok(Some(DeviceMessage::Clipboard { sequence, text }))
}

/// 从控制 socket 读取一次可用字节并尝试提取设备消息。
pub async fn try_read_device_message(
    socket: &mut TcpStream,
    buf: &mut Vec<u8>,
) -> Result<Option<DeviceMessage>, BridgeError> {
    let mut chunk = [0u8; 4096];
    let n = socket.read(&mut chunk).await.map_err(|err| {
        BridgeError::new(
            ErrorCode::AdbFailed,
            "scrcpy.control.read_failed",
            err.to_string(),
        )
    })?;
    if n == 0 {
        return Ok(None);
    }
    buf.extend_from_slice(&chunk[..n]);
    parse_device_message(buf).map_err(|err| {
        BridgeError::new(ErrorCode::Internal, "scrcpy.control.parse_failed", err)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(msg: &ControlMsg<'_>) -> Vec<u8> {
        let mut buf = vec![0u8; CONTROL_MSG_MAX_SIZE];
        let n = serialize(msg, &mut buf).expect("serialize");
        buf.truncate(n);
        buf
    }

    #[test]
    fn encodes_keycode_text_and_single_byte_messages() {
        let key = encode(&ControlMsg::InjectKeycode {
            action: KeyAction::Up,
            keycode: keycode::ENTER,
            repeat: 2,
            metastate: meta_state::SHIFT_ON,
        });
        assert_eq!(key.len(), 14);
        assert_eq!(key[0], ControlMsgType::InjectKeycode as u8);
        assert_eq!(key[1], KeyAction::Up as u8);
        assert_eq!(&key[2..6], &keycode::ENTER.to_be_bytes());
        assert_eq!(&key[6..10], &2u32.to_be_bytes());
        assert_eq!(&key[10..14], &meta_state::SHIFT_ON.to_be_bytes());

        let text = encode(&ControlMsg::InjectText("winadb"));
        assert_eq!(text, [1, 0, 0, 0, 6, b'w', b'i', b'n', b'a', b'd', b'b']);

        for (msg, expected_tag) in [
            (
                ControlMsg::ExpandNotificationPanel,
                ControlMsgType::ExpandNotificationPanel as u8,
            ),
            (
                ControlMsg::ExpandSettingsPanel,
                ControlMsgType::ExpandSettingsPanel as u8,
            ),
            (
                ControlMsg::CollapsePanels,
                ControlMsgType::CollapsePanels as u8,
            ),
            (ControlMsg::RotateDevice, ControlMsgType::RotateDevice as u8),
            (
                ControlMsg::OpenHardKeyboardSettings,
                ControlMsgType::OpenHardKeyboardSettings as u8,
            ),
            (ControlMsg::ResetVideo, ControlMsgType::ResetVideo as u8),
        ] {
            assert_eq!(encode(&msg), vec![expected_tag]);
        }
    }

    #[test]
    fn encodes_touch_and_scroll_with_truncating_fixed_point() {
        assert_eq!(pressure_to_u16fp(0.1), 6553);
        assert_eq!(pressure_to_u16fp(1.0), u16::MAX);
        assert_eq!(pressure_to_u16fp(-0.5), 0);

        assert_eq!(scroll_to_i16fp(1.0), 0x0800);
        assert_eq!(scroll_to_i16fp(-1.0), -0x0800);
        assert_eq!(scroll_to_i16fp(20.0), i16::MAX);
        assert_eq!(scroll_to_i16fp(-20.0), i16::MIN);

        let touch = encode(&control_message(
            &MirrorInput::Touch {
                action: MirrorTouchAction::Down,
                pointer: MirrorPointer::VirtualFinger,
                x: 50,
                y: 60,
            },
            (1080, 1920),
        ));
        assert_eq!(touch.len(), 32);
        assert_eq!(&touch[2..10], &POINTER_ID_VIRTUAL_FINGER.to_be_bytes());
        assert_eq!(&touch[24..32], &[0u8; 8]);

        let scroll = encode(&control_message(
            &MirrorInput::Scroll {
                x: 100,
                y: 200,
                hscroll: 0.0,
                vscroll: -1.0,
            },
            (1080, 1920),
        ));
        assert_eq!(scroll.len(), 21);
        assert_eq!(&scroll[13..15], &[0x00, 0x00]);
        assert_eq!(&scroll[15..17], &[0xF8, 0x00]);
    }

    #[test]
    fn truncates_utf8_on_char_boundaries() {
        let cjk = "中".repeat(105);
        let cut = truncate_utf8(&cjk, INJECT_TEXT_MAX_LEN);
        assert_eq!(cut.len(), INJECT_TEXT_MAX_LEN);
        assert_eq!(cut.chars().count(), 100);

        let emoji = "😀".repeat(80);
        let cut_emoji = truncate_utf8(&emoji, INJECT_TEXT_MAX_LEN);
        assert_eq!(cut_emoji.len(), 300);
        assert_eq!(cut_emoji.chars().count(), 75);
        assert_eq!(truncate_utf8("abc", 0), "");
    }

    #[test]
    fn parses_clipboard_device_message_and_waits_for_full_frame() {
        let mut buf = vec![0u8, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 2, b'o'];
        assert_eq!(parse_device_message(&mut buf).expect("partial"), None);
        buf.push(b'k');
        assert_eq!(
            parse_device_message(&mut buf).expect("full"),
            Some(DeviceMessage::Clipboard {
                sequence: 7,
                text: "ok".to_owned(),
            })
        );
        assert!(buf.is_empty());
    }

    #[test]
    fn encodes_clipboard_power_back_and_start_app() {
        assert_eq!(
            encode(&ControlMsg::BackOrScreenOn(KeyAction::Down)),
            vec![ControlMsgType::BackOrScreenOn as u8, KeyAction::Down as u8]
        );
        assert_eq!(
            encode(&ControlMsg::GetClipboard(CopyKey::Cut)),
            vec![ControlMsgType::GetClipboard as u8, CopyKey::Cut as u8]
        );
        assert_eq!(
            encode(&ControlMsg::SetDisplayPower(false)),
            vec![ControlMsgType::SetDisplayPower as u8, 0]
        );
        let set_cb = encode(&ControlMsg::SetClipboard {
            sequence: 0x0102_0304_0506_0708,
            paste: true,
            text: "hi",
        });
        assert_eq!(set_cb.len(), 16);
        assert_eq!(set_cb[0], ControlMsgType::SetClipboard as u8);
        assert_eq!(&set_cb[1..9], &0x0102_0304_0506_0708u64.to_be_bytes());
        assert_eq!(set_cb[9], 1);
        assert_eq!(&set_cb[10..14], &2u32.to_be_bytes());
        assert_eq!(&set_cb[14..16], b"hi");

        let start = encode(&ControlMsg::StartApp("com.demo"));
        assert_eq!(start[0], ControlMsgType::StartApp as u8);
        assert_eq!(&start[1..3], &8u16.to_be_bytes());
        assert_eq!(&start[3..], b"com.demo");
    }

    #[test]
    fn translates_generic_finger_release_and_key_events() {
        let up = encode(&control_message(
            &MirrorInput::Touch {
                action: MirrorTouchAction::Up,
                pointer: MirrorPointer::GenericFinger,
                x: 10,
                y: 20,
            },
            (1080, 1920),
        ));
        assert_eq!(up.len(), 32);
        assert_eq!(up[1], MotionAction::Up as u8);
        assert_eq!(&up[2..10], &POINTER_ID_GENERIC_FINGER.to_be_bytes());
        assert_eq!(&up[22..24], &[0, 0]);
        assert_eq!(&up[24..32], &[0u8; 8]);

        let key_down = encode(&control_message(
            &MirrorInput::Key {
                pressed: true,
                keycode: keycode::HOME,
            },
            (1080, 1920),
        ));
        assert_eq!(key_down.len(), 14);
        assert_eq!(key_down[1], KeyAction::Down as u8);
        assert_eq!(&key_down[2..6], &keycode::HOME.to_be_bytes());
    }

    #[test]
    fn rejects_short_buffer_and_unknown_device_message() {
        let mut small = vec![0u8; 16];
        assert!(serialize(&ControlMsg::ResetVideo, &mut small).is_err());

        let mut bad_tag = vec![99u8, 0, 0];
        assert!(parse_device_message(&mut bad_tag).is_err());
    }
}
