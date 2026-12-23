//! 基于 OpenH264 的 H.264 访问单元解码器。
//!
//! 仅支持 Baseline / Constrained Baseline 配置；NAL 单元按 Annex B 起始码零分配切分。

use openh264::decoder::{DecodedYUV, Decoder};
use openh264::formats::YUVSource;

/// 可直接上传为纹理的 RGBA8 像素帧。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RgbaFrame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// 包装 OpenH264 解码状态。
pub struct VideoDecoder {
    decoder: Decoder,
}

impl VideoDecoder {
    pub fn new() -> Result<Self, openh264::Error> {
        Ok(Self {
            decoder: Decoder::new()?,
        })
    }

    /// 重建底层解码器以丢弃损坏的参考帧状态。
    pub fn reset(&mut self) -> Result<(), openh264::Error> {
        self.decoder = Decoder::new()?;
        Ok(())
    }

    /// 输入一个配置包或视频帧包；若产出图像则返回最新一帧。
    pub fn decode(&mut self, packet: &[u8]) -> Result<Option<RgbaFrame>, openh264::Error> {
        let mut frame_out = None;
        for unit in annex_b_units(packet) {
            if let Some(yuv) = self.decoder.decode(unit)? {
                frame_out = Some(convert_yuv_to_rgba(&yuv));
            }
        }
        Ok(frame_out)
    }
}

fn convert_yuv_to_rgba(yuv: &DecodedYUV<'_>) -> RgbaFrame {
    let (width, height) = yuv.dimensions();
    let mut rgba = vec![0u8; yuv.rgba8_len()];
    yuv.write_rgba8(&mut rgba);
    RgbaFrame {
        width,
        height,
        rgba,
    }
}

/// 在 `data[from..]` 中定位下一个 Annex B 起始码 `(offset, prefix_len)`。
fn next_start_code(data: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut pos = from;
    while pos + 3 <= data.len() {
        if data[pos] == 0 && data[pos + 1] == 0 {
            if data[pos + 2] == 1 {
                return Some((pos, 3));
            }
            if pos + 3 < data.len() && data[pos + 2] == 0 && data[pos + 3] == 1 {
                return Some((pos, 4));
            }
        }
        pos += 1;
    }
    None
}

/// 零分配 Annex B NAL 单元迭代器；无起始码时将非空包整体作为单个单元返回。
pub(crate) struct AnnexBNals<'a> {
    remaining: &'a [u8],
}

impl<'a> Iterator for AnnexBNals<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining.is_empty() {
            return None;
        }
        let Some((start, prefix)) = next_start_code(self.remaining, 0) else {
            let whole = self.remaining;
            self.remaining = &[];
            return Some(whole);
        };
        let body_start = start + prefix;
        let end = next_start_code(self.remaining, body_start)
            .map_or(self.remaining.len(), |(next, _)| next);
        let unit = &self.remaining[start..end];
        self.remaining = &self.remaining[end..];
        Some(unit)
    }
}

pub(crate) fn annex_b_units(packet: &[u8]) -> AnnexBNals<'_> {
    AnnexBNals { remaining: packet }
}

/// 剥离 NAL 单元前导的 3 或 4 字节起始码。
#[allow(dead_code)]
pub(crate) fn nal_payload(unit: &[u8]) -> &[u8] {
    match unit {
        [0, 0, 0, 1, rest @ ..] => rest,
        [0, 0, 1, rest @ ..] => rest,
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openh264::encoder::Encoder;
    use openh264::formats::{RgbSliceU8, YUVBuffer};

    fn make_h264_keyframe(width: usize, height: usize) -> Vec<u8> {
        let mut rgb = Vec::with_capacity(width * height * 3);
        for row in 0..height {
            for col in 0..width {
                rgb.push(u8::try_from(col.saturating_mul(3)).unwrap_or(u8::MAX));
                rgb.push(u8::try_from(row.saturating_mul(3)).unwrap_or(u8::MAX));
                rgb.push(110);
            }
        }
        let yuv = YUVBuffer::from_rgb_source(RgbSliceU8::new(&rgb, (width, height)));
        let mut encoder = Encoder::new().expect("encoder");
        encoder.encode(&yuv).expect("encode").to_vec()
    }

    #[test]
    fn decodes_encoded_frame_and_recovers_after_reset() {
        let encoded = make_h264_keyframe(64, 64);
        let mut decoder = VideoDecoder::new().expect("decoder");

        let first = decoder.decode(&encoded).expect("decode").expect("frame");
        assert_eq!((first.width, first.height), (64, 64));
        assert_eq!(first.rgba.len(), 64 * 64 * 4);
        assert_eq!(first.rgba[3], 255);

        decoder.reset().expect("reset");
        let second = decoder.decode(&encoded).expect("decode2").expect("frame2");
        assert_eq!((second.width, second.height), (64, 64));
    }

    #[test]
    fn splits_mixed_annex_b_start_codes_without_allocating() {
        let stream = [
            0, 0, 0, 1, 0x67, 0x42, 0xE0, 0, 0, 1, 0x68, 0xCE, 0, 0, 0, 1, 0x65, 0x88,
        ];
        let payloads: Vec<&[u8]> = annex_b_units(&stream).map(nal_payload).collect();
        assert_eq!(
            payloads,
            vec![
                &[0x67u8, 0x42, 0xE0][..],
                &[0x68u8, 0xCE][..],
                &[0x65u8, 0x88][..],
            ]
        );
    }

    #[test]
    fn handles_empty_and_raw_packets() {
        assert_eq!(annex_b_units(&[]).count(), 0);
        let raw = [0x67u8, 0x42, 0x00];
        let units: Vec<&[u8]> = annex_b_units(&raw).collect();
        assert_eq!(units, vec![&raw[..]]);
    }
}
