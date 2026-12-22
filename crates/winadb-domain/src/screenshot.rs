use serde::{Deserialize, Serialize};

use crate::error::{BridgeError, ErrorCode};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenshotFormat {
    DecodedRgba8,
    RawPng,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScreenshotImage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl ScreenshotImage {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, BridgeError> {
        let expected_len = rgba_buffer_len(width, height)
            .ok_or_else(|| BridgeError::invalid_input("screenshot.dimensions.invalid"))?;
        if [width, height].contains(&0) || rgba.len() != expected_len {
            return Err(BridgeError::new(
                ErrorCode::InvalidInput,
                "screenshot.rgba.invalid",
                format!(
                    "expected {expected_len} RGBA bytes, received {}",
                    rgba.len()
                ),
            ));
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    #[must_use]
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    #[must_use]
    pub fn into_rgba(self) -> Vec<u8> {
        self.rgba
    }
}

fn rgba_buffer_len(width: u32, height: u32) -> Option<usize> {
    let pixels = u64::from(width).checked_mul(u64::from(height))?;
    let bytes = pixels.checked_mul(4)?;
    usize::try_from(bytes).ok()
}

/// Raw bytes returned by a PNG screenshot capture.
///
/// 传输层只保存原始字节，真正的 PNG 校验留给解码方。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawScreenshotPng(Vec<u8>);

impl RawScreenshotPng {
    #[must_use]
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScreenshotData {
    DecodedRgba8(ScreenshotImage),
    RawPng(RawScreenshotPng),
    DecodedWithPng {
        image: ScreenshotImage,
        png: RawScreenshotPng,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_rejects_overlong_rgba_and_reports_length() {
        let err = ScreenshotImage::new(1, 1, vec![0; 5]).expect_err("too many bytes");
        assert_eq!(err.message_key, "screenshot.rgba.invalid");
        assert!(err.detail.contains("expected 4"));
        let zero = ScreenshotImage::new(0, 4, Vec::new()).expect_err("zero width");
        assert_eq!(zero.message_key, "screenshot.rgba.invalid");
        let image = ScreenshotImage::new(1, 3, vec![7; 12]).expect("exact length");
        assert_eq!(image.into_rgba(), vec![7; 12]);
    }

    #[test]
    fn screenshot_overflow_uses_dimensions_key() {
        let err = ScreenshotImage::new(u32::MAX, u32::MAX, Vec::new()).expect_err("overflow");
        assert_eq!(err.message_key, "screenshot.dimensions.invalid");
    }
}
