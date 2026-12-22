//! Control socket: serialize and send binary `ControlMessage`s.
//!
//! Layouts match scrcpy v3.3.4 `app/src/control_msg.h` (the only
//! authoritative source — confirmed against `app/tests/test_control_msg_serialize.c`).
//! Every message begins with a `u8` type id from [`ControlMsgType`].
//!
//! Receiving the reverse direction (device → client) is currently a
//! parsing-only utility; the GUI clipboard loop wires it later.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use winadb_domain::{BridgeError, ErrorCode, MirrorInput, MirrorPointer, MirrorTouchAction};

/// Maximum size of a serialized control message (1 << 18 = 256 KiB).
pub const CONTROL_MSG_MAX_SIZE: usize = 1 << 18;
/// Maximum length of an INJECT_TEXT payload (UTF-8 bytes excluding length).
pub const INJECT_TEXT_MAX_LEN: usize = 300;
/// Maximum length of a SET_CLIPBOARD payload — leaves 14 bytes of header
/// (type + sequence + paste flag + length prefix).
pub const CLIPBOARD_TEXT_MAX_LEN: usize = CONTROL_MSG_MAX_SIZE - 14;

/// Mouse pointer id (negative one).
pub const POINTER_ID_MOUSE: u64 = u64::MAX;
/// Generic-finger pointer id (negative two). Used for one-finger touch.
pub const POINTER_ID_GENERIC_FINGER: u64 = u64::MAX - 1;
/// Virtual-finger pointer id, used to inject a second finger for pinch.
pub const POINTER_ID_VIRTUAL_FINGER: u64 = u64::MAX - 2;

/// Numeric ids of the control messages, ordered exactly like the upstream
/// `enum sc_control_msg_type`. Changing them breaks server-side parsing.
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

/// Android key event action — `action_down` for press, `action_up` for release.
#[repr(u8)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum KeyAction {
    Down = 0,
    Up = 1,
}

/// Android motion event action (subset used by scrcpy).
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

/// Android motion event button bitmask (matches the C `AMotionEventButton`).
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

/// Android meta-state bitmask (subset commonly needed for typing).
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

/// Android key codes — only the ones typically used in scrcpy input here.
///
/// The values are the platform's `android.view.KeyEvent` constants; the
/// server passes them straight to `InputManager`, so they are part of the
/// wire contract and must not be "improved" locally.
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

/// The clipboard copy key passed to the GET_CLIPBOARD request.
#[repr(u8)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum CopyKey {
    None = 0,
    Copy = 1,
    Cut = 2,
}

/// Borrowed payload of a control message —each variant carries exactly the
/// bytes the upstream `sc_control_msg_serialize` would emit, in the same
/// big-endian / fixed-point encoding.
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
        /// Pressure in `[0.0, 1.0]`. Encoded as a 16-bit fixed-point where
        /// `1.0 == u16::MAX`. Clamped on write.
        pressure: f32,
        action_button: u32,
        buttons: u32,
    },
    InjectScrollEvent {
        x: u32,
        y: u32,
        screen_width: u16,
        screen_height: u16,
        /// Horizontal scroll, in **wheel notches**. Upstream
        /// `sc_control_msg` carries the raw notch count and normalizes
        /// it to `[-1, 1]` by dividing by 16 before the fixed-point
        /// encoding; the server multiplies by 16 again on the way out.
        /// One notch therefore travels as `0x0800` on the wire, and the
        /// full-scale `0x7FFF` corresponds to 16 notches.
        ///
        /// Values outside `[-16.0, 16.0]` are clamped, matching the
        /// upstream `CLAMP(hscroll_norm, -1, 1)`.
        hscroll: f32,
        /// Vertical scroll, in **wheel notches**. See [`Self::InjectScrollEvent`].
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

struct WireCursor<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl WireCursor<'_> {
    fn push(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        let end = self
            .len
            .checked_add(bytes.len())
            .ok_or("control message overflow")?;
        let slot = self
            .buf
            .get_mut(self.len..end)
            .ok_or("destination buffer smaller than CONTROL_MSG_MAX_SIZE")?;
        slot.copy_from_slice(bytes);
        self.len = end;
        Ok(())
    }

    fn u8(&mut self, value: u8) -> Result<(), &'static str> {
        self.push(&[value])
    }

    fn be_u16(&mut self, value: u16) -> Result<(), &'static str> {
        self.push(&value.to_be_bytes())
    }

    fn be_u32(&mut self, value: u32) -> Result<(), &'static str> {
        self.push(&value.to_be_bytes())
    }

    fn be_u64(&mut self, value: u64) -> Result<(), &'static str> {
        self.push(&value.to_be_bytes())
    }

    fn sized_text(&mut self, text: &str, limit: usize, wide: bool) -> Result<(), &'static str> {
        let bytes = text.as_bytes();
        if bytes.len() > limit {
            return Err("control text payload exceeds limit");
        }
        if wide {
            self.be_u32(length_prefix(bytes.len())?)?;
        } else {
            let len =
                u16::try_from(bytes.len()).map_err(|_| "start_app name length exceeds u16")?;
            self.be_u16(len)?;
        }
        self.push(bytes)
    }
}

/// 按 scrcpy 3.3.4 控制消息布局写入缓冲区，返回已写字节数。
pub fn serialize(msg: &ControlMsg<'_>, buf: &mut [u8]) -> Result<usize, &'static str> {
    if buf.len() < CONTROL_MSG_MAX_SIZE {
        return Err("destination buffer smaller than CONTROL_MSG_MAX_SIZE");
    }
    let mut out = WireCursor { buf, len: 0 };
    match msg {
        ControlMsg::InjectKeycode {
            action,
            keycode,
            repeat,
            metastate,
        } => {
            out.u8(ControlMsgType::InjectKeycode.into())?;
            out.u8(*action as u8)?;
            out.be_u32(*keycode)?;
            out.be_u32(*repeat)?;
            out.be_u32(*metastate)?;
        }
        ControlMsg::InjectText(text) => {
            out.u8(ControlMsgType::InjectText.into())?;
            out.sized_text(text, INJECT_TEXT_MAX_LEN, true)?;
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
            out.u8(ControlMsgType::InjectTouchEvent.into())?;
            out.u8(*action as u8)?;
            out.be_u64(*pointer_id)?;
            out.be_u32(*x)?;
            out.be_u32(*y)?;
            out.be_u16(*screen_width)?;
            out.be_u16(*screen_height)?;
            out.be_u16(quantize_unit_f32_to_u16(*pressure))?;
            out.be_u32(*action_button)?;
            out.be_u32(*buttons)?;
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
            out.u8(ControlMsgType::InjectScrollEvent.into())?;
            out.be_u32(*x)?;
            out.be_u32(*y)?;
            out.be_u16(*screen_width)?;
            out.be_u16(*screen_height)?;
            out.push(&quantize_notches_to_i16(*hscroll).to_be_bytes())?;
            out.push(&quantize_notches_to_i16(*vscroll).to_be_bytes())?;
            out.be_u32(*buttons)?;
        }
        ControlMsg::BackOrScreenOn(action) => {
            out.u8(ControlMsgType::BackOrScreenOn.into())?;
            out.u8(*action as u8)?;
        }
        ControlMsg::ExpandNotificationPanel => {
            out.u8(ControlMsgType::ExpandNotificationPanel.into())?
        }
        ControlMsg::ExpandSettingsPanel => out.u8(ControlMsgType::ExpandSettingsPanel.into())?,
        ControlMsg::CollapsePanels => out.u8(ControlMsgType::CollapsePanels.into())?,
        ControlMsg::GetClipboard(key) => {
            out.u8(ControlMsgType::GetClipboard.into())?;
            out.u8(*key as u8)?;
        }
        ControlMsg::SetClipboard {
            sequence,
            paste,
            text,
        } => {
            out.u8(ControlMsgType::SetClipboard.into())?;
            out.be_u64(*sequence)?;
            out.u8(u8::from(*paste))?;
            out.sized_text(text, CLIPBOARD_TEXT_MAX_LEN, true)?;
        }
        ControlMsg::SetDisplayPower(on) => {
            out.u8(ControlMsgType::SetDisplayPower.into())?;
            out.u8(u8::from(*on))?;
        }
        ControlMsg::RotateDevice => out.u8(ControlMsgType::RotateDevice.into())?,
        ControlMsg::OpenHardKeyboardSettings => {
            out.u8(ControlMsgType::OpenHardKeyboardSettings.into())?;
        }
        ControlMsg::StartApp(name) => {
            out.u8(ControlMsgType::StartApp.into())?;
            out.sized_text(name, usize::from(u16::MAX), false)?;
        }
        ControlMsg::ResetVideo => out.u8(ControlMsgType::ResetVideo.into())?,
    }
    Ok(out.len)
}

/// Big-endian length prefix for a text payload. Callers have already
/// checked the payload against the per-message limit (300 bytes for inject
/// text, `CONTROL_MSG_MAX_SIZE - 14` for the clipboard), both well below
/// `u32::MAX`, so this only fails if a future limit is raised past 4 GiB.
fn length_prefix(len: usize) -> Result<u32, &'static str> {
    u32::try_from(len).map_err(|_| "text payload exceeds the u32 length prefix")
}

/// Maps a `[0.0, 1.0]` pressure to the 16-bit wire value used by scrcpy.
///
/// Byte-for-byte equivalent to upstream `sc_float_to_u16fp()`
/// (`app/src/util/binary.h` @ v3.3.4):
///
/// ```c
/// uint32_t u = f * 0x1p16f; // 2^16
/// if (u >= 0xffff) { u = 0xffff; }  // for f == 1.0f
/// return (uint16_t) u;
/// ```
///
/// Note the **truncation** (the C cast rounds toward zero) and the
/// multiplier `0x1p16f` = 65536, not `u16::MAX` = 65535. Rounding
/// instead of truncating costs one LSB for values such as `0.1`
/// (upstream: 6553, rounding: 6554).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn quantize_unit_f32_to_u16(value: f32) -> u16 {
    let clamped = value.clamp(0.0, 1.0);
    let scaled = clamped * 65_536.0;
    if scaled >= f32::from(u16::MAX) {
        return u16::MAX;
    }
    scaled as u16
}

/// Maps a scroll amount in **wheel notches** to the signed 16-bit wire
/// value.
///
/// Byte-for-byte equivalent to upstream `sc_control_msg`'s scroll
/// encoding (`app/src/control_msg.c` @ v3.3.4) followed by
/// `sc_float_to_i16fp()`:
///
/// ```c
/// // Accept values in the range [-16, 16].
/// // Normalize to [-1, 1] in order to use sc_float_to_i16fp().
/// float hscroll_norm = msg->inject_scroll_event.hscroll / 16;
/// hscroll_norm = CLAMP(hscroll_norm, -1, 1);
/// int16_t hscroll = sc_float_to_i16fp(hscroll_norm);
/// ```
///
/// with `sc_float_to_i16fp()` itself being
/// `int32_t i = f * 0x1p15f;` followed by a **truncating** C cast and a
/// clamp of `+1.0` to `0x7fff`.
///
/// So one notch (`1.0`) travels as `0x0800`, `-1.0` as `0xF800`, and the
/// full scale `16.0` as `0x7FFF`.
#[allow(clippy::cast_possible_truncation)]
fn quantize_notches_to_i16(notches: f32) -> i16 {
    let normalized = (notches / 16.0).clamp(-1.0, 1.0);
    let scaled = normalized * 32_768.0;
    if scaled >= 32_767.0 {
        return i16::MAX;
    }
    if scaled <= -32_768.0 {
        return i16::MIN;
    }
    scaled as i16
}

/// Truncates `text` to at most `max_bytes` UTF-8 bytes without splitting a
/// character.
///
/// The wire format caps an injected text payload at
/// [`INJECT_TEXT_MAX_LEN`] bytes; a longer payload would be rejected by
/// [`serialize`], so the translation layer cuts it here — on a character
/// boundary, so the device never receives half a code point.
pub fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Translates a platform-neutral [`MirrorInput`] into the wire message the
/// scrcpy server expects.
///
/// `screen` is the **video frame size** in pixels, not the device's physical
/// display size. The client fills the message's `screen_width` /
/// `screen_height` with it and expresses `x` / `y` in the same space; the
/// server then scales the point onto the real display. This mirrors what
/// upstream scrcpy does (`position.screen_size = screen->frame_size`) and
/// what the headless CLI already does with the negotiated video metadata.
///
/// The returned message borrows its text payload from `input`, so the
/// caller must send it before dropping the input.
pub fn control_message(input: &MirrorInput, screen: (u16, u16)) -> ControlMsg<'_> {
    match input {
        MirrorInput::Touch {
            action,
            pointer,
            x,
            y,
        } => {
            let (motion, pressure, button) = match action {
                MirrorTouchAction::Down => (MotionAction::Down, 1.0, MotionButton::Primary as u32),
                MirrorTouchAction::Move => (MotionAction::Move, 1.0, MotionButton::Primary as u32),
                MirrorTouchAction::Up => (MotionAction::Up, 0.0, 0),
                MirrorTouchAction::Cancel => (MotionAction::Cancel, 0.0, 0),
            };
            // The virtual finger is injected by the pinch / rotate / tilt
            // simulation and carries no mouse buttons — upstream
            // `simulate_virtual_finger()` (`app/src/input_manager.c`)
            // zeroes both `action_button` and `buttons`.
            let (pointer_id, button) = match pointer {
                MirrorPointer::GenericFinger => (POINTER_ID_GENERIC_FINGER, button),
                MirrorPointer::VirtualFinger => (POINTER_ID_VIRTUAL_FINGER, 0),
            };
            ControlMsg::InjectTouchEvent {
                action: motion,
                pointer_id,
                x: *x,
                y: *y,
                screen_width: screen.0,
                screen_height: screen.1,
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
            screen_width: screen.0,
            screen_height: screen.1,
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
            // `repeat` only carries meaning for the down event; the server
            // ignores it on release (upstream sends 0 there too).
            repeat: 0,
            metastate: 0,
        },
        MirrorInput::Text(text) => ControlMsg::InjectText(truncate_utf8(text, INJECT_TEXT_MAX_LEN)),
        MirrorInput::ResetVideo => ControlMsg::ResetVideo,
    }
}

/// Async-capable control socket; payload writes go to the server.
///
/// winadb-scrcpy surfaces this so callers stay independent from ADB transport:
/// the caller establishes the TCP tunnel connection itself (the control
/// channel is the third `accept()` on the single forwarded port, so the
/// order is the caller's business) and hands the socket over via
/// [`Self::from_socket`], while [`Self::send`] works on that raw stream.
#[derive(Debug)]
pub struct ControlMessageWriter {
    socket: TcpStream,
    /// Scratch space for one serialized message. Held by the writer rather
    /// than allocated per `send` because the control channel is chatty
    /// (every key repeat is a message) and 256 KiB on the stack per call is
    /// a real cost; one heap buffer per writer amortizes it to zero.
    buf: Box<[u8]>,
}

impl ControlMessageWriter {
    /// Builds a writer from an already-connected control socket.
    ///
    /// The socket is **not** established here on purpose: on a forward
    /// tunnel the control channel is the *third* `accept()` on the single
    /// forwarded port, so the connection order is the caller's
    /// responsibility. A writer created from a socket that was opened in
    /// the wrong order would occupy the audio slot instead of the control
    /// slot. See `docs/protocol-sources.md`.
    pub fn from_socket(socket: TcpStream) -> Self {
        Self {
            socket,
            buf: vec![0; CONTROL_MSG_MAX_SIZE].into_boxed_slice(),
        }
    }

    /// Serializes and sends one message; returns when all bytes are flushed.
    pub async fn send(&mut self, msg: ControlMsg<'_>) -> Result<(), BridgeError> {
        let written = serialize(&msg, &mut self.buf).map_err(|error| {
            BridgeError::new(
                ErrorCode::Internal,
                "scrcpy.control.serialize_failed",
                error,
            )
        })?;
        self.socket
            .write_all(&self.buf[..written])
            .await
            .map_err(|error| {
                BridgeError::new(
                    ErrorCode::AdbFailed,
                    "scrcpy.control.write_failed",
                    error.to_string(),
                )
            })?;
        self.socket.flush().await.map_err(|error| {
            BridgeError::new(
                ErrorCode::AdbFailed,
                "scrcpy.control.flush_failed",
                error.to_string(),
            )
        })?;
        Ok(())
    }
}

/// A device→client message. The mirror only receives `Clipboard` updates; the
/// remaining variants are parsed-and-dropped until a GUI consumer exists.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeviceMessage {
    Clipboard { sequence: u64, text: String },
}

const DEVICE_MSG_TYPE_CLIPBOARD: u8 = 0;

/// Parses one device message from `buf`. Returns `Ok(None)` when the buffer
/// does not yet contain a full message; `Ok(Some(_))` on success.
pub fn parse_device_message(buf: &mut Vec<u8>) -> Result<Option<DeviceMessage>, &'static str> {
    let Some(&kind) = buf.first() else {
        return Ok(None);
    };
    if kind != DEVICE_MSG_TYPE_CLIPBOARD {
        return Err("unknown device message kind");
    }
    const HEADER: usize = 13;
    if buf.len() < HEADER {
        return Ok(None);
    }
    let sequence = u64::from_be_bytes(buf[1..9].try_into().expect("sequence"));
    let text_len = u32::from_be_bytes(buf[9..13].try_into().expect("length")) as usize;
    let total = HEADER + text_len;
    if buf.len() < total {
        return Ok(None);
    }
    let text = String::from_utf8(buf[HEADER..total].to_vec())
        .map_err(|_| "clipboard text is not utf-8")?;
    buf.drain(..total);
    Ok(Some(DeviceMessage::Clipboard { sequence, text }))
}

/// Reads whatever device→client bytes are on the wire into `buf`, then tries
/// to extract a message. Returns `Ok(None)` if no message is ready yet.
pub async fn try_read_device_message(
    socket: &mut TcpStream,
    buf: &mut Vec<u8>,
) -> Result<Option<DeviceMessage>, BridgeError> {
    let mut scratch = [0u8; 4096];
    let n = socket.read(&mut scratch).await.map_err(|error| {
        BridgeError::new(
            ErrorCode::AdbFailed,
            "scrcpy.control.read_failed",
            error.to_string(),
        )
    })?;
    if n == 0 {
        return Ok(None);
    }
    buf.extend_from_slice(&scratch[..n]);
    match parse_device_message(buf) {
        Ok(message) => Ok(message),
        Err(error) => Err(BridgeError::new(
            ErrorCode::Internal,
            "scrcpy.control.parse_failed",
            error,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eq_bytes(actual: &[u8], expected: &[u8]) {
        assert_eq!(actual, expected, "mismatch");
    }

    #[test]
    fn serializes_inject_keycode_like_scrcpy_upstream() {
        let mut buf = vec![0u8; CONTROL_MSG_MAX_SIZE];
        let n = serialize(
            &ControlMsg::InjectKeycode {
                action: KeyAction::Up,
                keycode: 66,
                repeat: 5,
                metastate: meta_state::SHIFT_ON | meta_state::SHIFT_LEFT_ON,
            },
            &mut buf,
        )
        .expect("serialize");
        assert_eq!(n, 14);
        let expected = [
            ControlMsgType::InjectKeycode as u8,
            KeyAction::Up as u8,
            0x00,
            0x00,
            0x00,
            0x42, // keycode 66 BE
            0x00,
            0x00,
            0x00,
            0x05, // repeat 5 BE
            0x00,
            0x00,
            0x00,
            0x41, // 0x01 | 0x40 BE
        ];
        eq_bytes(&buf[..n], &expected);
    }

    #[test]
    fn serializes_inject_text() {
        let mut buf = vec![0u8; CONTROL_MSG_MAX_SIZE];
        let n = serialize(&ControlMsg::InjectText("hello, world!"), &mut buf).expect("serialize");
        assert_eq!(n, 18);
        let mut expected = Vec::new();
        expected.push(ControlMsgType::InjectText as u8);
        expected.extend_from_slice(&13u32.to_be_bytes());
        expected.extend_from_slice(b"hello, world!");
        eq_bytes(&buf[..n], expected.as_slice());
    }

    #[test]
    fn serializes_inject_touch_event_like_scrcpy_upstream() {
        let mut buf = vec![0u8; CONTROL_MSG_MAX_SIZE];
        let n = serialize(
            &ControlMsg::InjectTouchEvent {
                action: MotionAction::Down,
                pointer_id: 0x1234_5678_8765_4321,
                x: 100,
                y: 200,
                screen_width: 1080,
                screen_height: 1920,
                pressure: 1.0,
                action_button: MotionButton::Primary as u32,
                buttons: MotionButton::Primary as u32,
            },
            &mut buf,
        )
        .expect("serialize");
        assert_eq!(n, 32);
        let expected = [
            ControlMsgType::InjectTouchEvent as u8,
            MotionAction::Down as u8,
            0x12,
            0x34,
            0x56,
            0x78,
            0x87,
            0x65,
            0x43,
            0x21, // pointer_id BE
            0x00,
            0x00,
            0x00,
            0x64, // x 100 BE
            0x00,
            0x00,
            0x00,
            0xc8, // y 200 BE
            0x04,
            0x38, // screen_width 1080 BE (u16)
            0x07,
            0x80, // screen_height 1920 BE (u16)
            0xff,
            0xff, // pressure 1.0 -> u16::MAX
            0x00,
            0x00,
            0x00,
            0x01, // action_button
            0x00,
            0x00,
            0x00,
            0x01, // buttons
        ];
        eq_bytes(&buf[..n], &expected);
    }

    #[test]
    fn serializes_inject_scroll_event_like_scrcpy_upstream() {
        let mut buf = vec![0u8; CONTROL_MSG_MAX_SIZE];
        let n = serialize(
            &ControlMsg::InjectScrollEvent {
                x: 260,
                y: 1026,
                screen_width: 1080,
                screen_height: 1920,
                hscroll: 1.0,
                vscroll: -1.0,
                buttons: 1,
            },
            &mut buf,
        )
        .expect("serialize");
        assert_eq!(n, 21);
        // Upstream normalizes the notch count by 16 before the fixed-point
        // encoding, so one notch is i16fp(1/16) = 2048 = 0x0800 and -1.0
        // notch is -2048 = 0xF800.
        let expected = [
            ControlMsgType::InjectScrollEvent as u8,
            0x00,
            0x00,
            0x01,
            0x04, // 260 BE
            0x00,
            0x00,
            0x04,
            0x02, // 1026 BE
            0x04,
            0x38, // 1080 BE (u16)
            0x07,
            0x80, // 1920 BE (u16)
            0x08,
            0x00, // hscroll +1.0 notch -> 0x0800
            0xF8,
            0x00, // vscroll -1.0 notch -> 0xF800
            0x00,
            0x00,
            0x00,
            0x01, // buttons
        ];
        eq_bytes(&buf[..n], &expected);
    }

    #[test]
    fn scroll_notches_map_to_the_upstream_wire_values() {
        // Full scale is 16 notches -> i16fp(1.0) clamped to 0x7FFF, and
        // -16 notches -> 0x8000.
        assert_eq!(quantize_notches_to_i16(16.0), i16::MAX);
        assert_eq!(quantize_notches_to_i16(-16.0), i16::MIN);
        // One notch each way: 2048 and -2048.
        assert_eq!(quantize_notches_to_i16(1.0), 2048);
        assert_eq!(quantize_notches_to_i16(-1.0), -2048);
        // Out-of-range values clamp to the full scale.
        assert_eq!(quantize_notches_to_i16(100.0), i16::MAX);
        assert_eq!(quantize_notches_to_i16(-100.0), i16::MIN);
        // Zero stays zero.
        assert_eq!(quantize_notches_to_i16(0.0), 0);
    }

    #[test]
    fn fixed_point_quantization_truncates_like_upstream() {
        // Upstream `sc_float_to_u16fp` is `f * 0x1p16f` followed by a
        // truncating C cast: 0.1 -> 6553, while rounding would give 6554.
        assert_eq!(quantize_unit_f32_to_u16(0.1), 6553);
        assert_eq!(quantize_unit_f32_to_u16(0.0), 0);
        assert_eq!(quantize_unit_f32_to_u16(1.0), 0xFFFF);
        // Out-of-range values clamp.
        assert_eq!(quantize_unit_f32_to_u16(-1.0), 0);
        assert_eq!(quantize_unit_f32_to_u16(2.0), 0xFFFF);
    }

    #[test]
    fn serializes_back_or_screen_on_rotate_and_panel_singles() {
        let mut buf = vec![0u8; CONTROL_MSG_MAX_SIZE];
        let n = serialize(&ControlMsg::BackOrScreenOn(KeyAction::Up), &mut buf).expect("serialize");
        assert_eq!(n, 2);
        assert_eq!(buf[0], ControlMsgType::BackOrScreenOn as u8);
        assert_eq!(buf[1], KeyAction::Up as u8);

        for (msg, kind) in [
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
            let n = serialize(&msg, &mut buf).expect("serialize");
            assert_eq!(n, 1, "single-byte message");
            assert_eq!(buf[0], kind, "single-byte kind");
        }
    }

    #[test]
    fn serializes_clipboard_get_set_and_power() {
        let mut buf = vec![0u8; CONTROL_MSG_MAX_SIZE];
        let n = serialize(&ControlMsg::GetClipboard(CopyKey::Copy), &mut buf).expect("serialize");
        assert_eq!(n, 2);
        assert_eq!(
            &buf[..n],
            &[ControlMsgType::GetClipboard as u8, CopyKey::Copy as u8]
        );

        let n = serialize(
            &ControlMsg::SetClipboard {
                sequence: 0x0102_0304_0506_0708,
                paste: true,
                text: "hello, world!",
            },
            &mut buf,
        )
        .expect("serialize");
        assert_eq!(n, 27);
        let expected = [
            ControlMsgType::SetClipboard as u8,
            0x01,
            0x02,
            0x03,
            0x04,
            0x05,
            0x06,
            0x07,
            0x08,
            0x01, // paste
            0x00,
            0x00,
            0x00,
            0x0d, // length
            b'h',
            b'e',
            b'l',
            b'l',
            b'o',
            b',',
            b' ',
            b'w',
            b'o',
            b'r',
            b'l',
            b'd',
            b'!',
        ];
        eq_bytes(&buf[..n], &expected);

        let n = serialize(&ControlMsg::SetDisplayPower(true), &mut buf).expect("serialize");
        assert_eq!(&buf[..n], &[ControlMsgType::SetDisplayPower as u8, 0x01]);
    }

    #[test]
    fn parses_clipboard_device_message() {
        let mut buf = vec![
            0u8, // DEVICE_MSG_TYPE_CLIPBOARD
            0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x00, 0x00, 0x00,
            0x05, // length 5
            b'h', b'e', b'l', b'l', b'o',
        ];
        let msg = parse_device_message(&mut buf)
            .expect("parse")
            .expect("present");
        let DeviceMessage::Clipboard { sequence, text } = msg;
        assert_eq!(sequence, 0x0102_0304_0506_0708);
        assert_eq!(text, "hello");
        assert!(buf.is_empty());
    }

    // --- MirrorInput -> ControlMsg translation -----------------------------

    #[test]
    fn translates_touch_down_into_a_primary_pointer_touch() {
        let input = MirrorInput::Touch {
            action: MirrorTouchAction::Down,
            pointer: MirrorPointer::GenericFinger,
            x: 100,
            y: 200,
        };
        let msg = control_message(&input, (1080, 1920));
        let mut buf = vec![0u8; CONTROL_MSG_MAX_SIZE];
        let n = serialize(&msg, &mut buf).expect("serialize");
        assert_eq!(n, 32);
        // The generic-finger pointer id is what upstream scrcpy uses for a
        // one-finger touch; the device treats it as the first finger.
        let expected = [
            ControlMsgType::InjectTouchEvent as u8,
            MotionAction::Down as u8,
            0xff,
            0xff,
            0xff,
            0xff,
            0xff,
            0xff,
            0xff,
            0xfe, // POINTER_ID_GENERIC_FINGER
            0x00,
            0x00,
            0x00,
            0x64, // x 100
            0x00,
            0x00,
            0x00,
            0xc8, // y 200
            0x04,
            0x38, // screen_width 1080
            0x07,
            0x80, // screen_height 1920
            0xff,
            0xff, // pressure 1.0
            0x00,
            0x00,
            0x00,
            0x01, // action_button primary
            0x00,
            0x00,
            0x00,
            0x01, // buttons primary
        ];
        eq_bytes(&buf[..n], &expected);
    }

    #[test]
    fn translates_touch_up_into_a_zero_pressure_release() {
        let input = MirrorInput::Touch {
            action: MirrorTouchAction::Up,
            pointer: MirrorPointer::GenericFinger,
            x: 10,
            y: 20,
        };
        let msg = control_message(&input, (1080, 1920));
        let mut buf = vec![0u8; CONTROL_MSG_MAX_SIZE];
        let n = serialize(&msg, &mut buf).expect("serialize");
        assert_eq!(n, 32, "a touch message is always 32 bytes");
        assert_eq!(buf[1], MotionAction::Up as u8);
        assert_eq!(&buf[22..24], &[0x00, 0x00], "pressure must be 0 on release");
        assert_eq!(&buf[24..28], &[0, 0, 0, 0], "no action button on release");
        assert_eq!(&buf[28..32], &[0, 0, 0, 0], "no buttons on release");
    }

    #[test]
    fn translates_a_virtual_finger_touch_like_upstreams_simulate_virtual_finger() {
        // Upstream `simulate_virtual_finger()` injects the pinch partner
        // with pointer id -3, pressure 1.0/0.0 and **no** buttons — the
        // event must not look like a mouse click to the server.
        let input = MirrorInput::Touch {
            action: MirrorTouchAction::Down,
            pointer: MirrorPointer::VirtualFinger,
            x: 500,
            y: 700,
        };
        let msg = control_message(&input, (1080, 1920));
        let mut buf = vec![0u8; CONTROL_MSG_MAX_SIZE];
        let n = serialize(&msg, &mut buf).expect("serialize");
        assert_eq!(n, 32);
        let expected = [
            ControlMsgType::InjectTouchEvent as u8,
            MotionAction::Down as u8,
            0xff,
            0xff,
            0xff,
            0xff,
            0xff,
            0xff,
            0xff,
            0xfd, // POINTER_ID_VIRTUAL_FINGER (-3)
            0x00,
            0x00,
            0x01,
            0xf4, // x 500
            0x00,
            0x00,
            0x02,
            0xbc, // y 700
            0x04,
            0x38, // screen_width 1080
            0x07,
            0x80, // screen_height 1920
            0xff,
            0xff, // pressure 1.0
            0x00,
            0x00,
            0x00,
            0x00, // action_button — none
            0x00,
            0x00,
            0x00,
            0x00, // buttons — none
        ];
        eq_bytes(&buf[..n], &expected);
    }

    #[test]
    fn translates_scroll_into_a_scroll_message_in_frame_coordinates() {
        let input = MirrorInput::Scroll {
            x: 260,
            y: 1026,
            hscroll: 0.0,
            vscroll: -1.0,
        };
        let msg = control_message(&input, (1080, 1920));
        let mut buf = vec![0u8; CONTROL_MSG_MAX_SIZE];
        let n = serialize(&msg, &mut buf).expect("serialize");
        assert_eq!(n, 21);
        assert_eq!(buf[0], ControlMsgType::InjectScrollEvent as u8);
        assert_eq!(&buf[1..5], &260u32.to_be_bytes());
        assert_eq!(&buf[5..9], &1026u32.to_be_bytes());
        assert_eq!(&buf[9..11], &1080u16.to_be_bytes());
        assert_eq!(&buf[11..13], &1920u16.to_be_bytes());
        assert_eq!(&buf[13..15], &[0x00, 0x00], "hscroll 0.0");
        assert_eq!(
            &buf[15..17],
            &[0xF8, 0x00],
            "vscroll -1.0 notch -> i16fp(-1/16) = 0xF800"
        );
    }

    #[test]
    fn translates_key_into_an_inject_keycode_action_byte() {
        let down = MirrorInput::Key {
            pressed: true,
            keycode: keycode::HOME,
        };
        let msg = control_message(&down, (1080, 1920));
        let mut buf = vec![0u8; CONTROL_MSG_MAX_SIZE];
        let n = serialize(&msg, &mut buf).expect("serialize");
        assert_eq!(n, 14);
        assert_eq!(buf[0], ControlMsgType::InjectKeycode as u8);
        assert_eq!(buf[1], KeyAction::Down as u8);
        assert_eq!(&buf[2..6], &keycode::HOME.to_be_bytes());

        let up = MirrorInput::Key {
            pressed: false,
            keycode: keycode::HOME,
        };
        let msg = control_message(&up, (1080, 1920));
        let n = serialize(&msg, &mut buf).expect("serialize");
        assert_eq!(n, 14, "a keycode message is always 14 bytes");
        assert_eq!(buf[1], KeyAction::Up as u8);
    }

    #[test]
    fn translates_text_into_inject_text_and_caps_the_payload() {
        let input = MirrorInput::Text("hello".to_owned());
        let msg = control_message(&input, (1080, 1920));
        let mut buf = vec![0u8; CONTROL_MSG_MAX_SIZE];
        let n = serialize(&msg, &mut buf).expect("serialize");
        assert_eq!(n, 10);
        assert_eq!(buf[0], ControlMsgType::InjectText as u8);
        assert_eq!(&buf[1..5], &5u32.to_be_bytes());
        assert_eq!(&buf[5..10], b"hello");
    }

    #[test]
    fn truncates_overlong_text_on_a_character_boundary() {
        // 3 bytes per char, 100 chars = 300 bytes exactly: allowed.
        let exact = "中".repeat(100);
        assert_eq!(exact.len(), INJECT_TEXT_MAX_LEN);
        let input = MirrorInput::Text(exact);
        let msg = control_message(&input, (1080, 1920));
        let mut buf = vec![0u8; CONTROL_MSG_MAX_SIZE];
        let n = serialize(&msg, &mut buf).expect("serialize");
        assert_eq!(n, 1 + 4 + INJECT_TEXT_MAX_LEN);

        // 101 chars = 303 bytes: the last (partial) character is dropped.
        let over = "中".repeat(101);
        let input = MirrorInput::Text(over);
        let msg = control_message(&input, (1080, 1920));
        let n = serialize(&msg, &mut buf).expect("serialize");
        assert_eq!(n, 1 + 4 + INJECT_TEXT_MAX_LEN);
        assert_eq!(
            &buf[5..5 + INJECT_TEXT_MAX_LEN],
            "中".repeat(100).as_bytes()
        );
    }

    #[test]
    fn truncates_multibyte_text_without_splitting_a_code_point() {
        // 4-byte emoji; a 300-byte cap lands mid-character and must back off.
        let text = "😀".repeat(80); // 320 bytes
        let truncated = truncate_utf8(&text, INJECT_TEXT_MAX_LEN);
        assert!(truncated.len() <= INJECT_TEXT_MAX_LEN);
        assert_eq!(truncated.len(), 300);
        assert!(text.starts_with(truncated));
        // The truncated tail must still be valid UTF-8 (no lone surrogate).
        assert_eq!(truncated.chars().count(), 75);
    }
}
