//! OpenH264 把 H.264 访问单元解成 RGBA。
//!
//! 内置库只稳妥解 Baseline / Constrained Baseline；High Profile 会失败。
//! NAL 切分自己扫 Annex B 起始码，不再走 `openh264::nal_units`。

use openh264::decoder::{DecodedYUV, Decoder};
use openh264::formats::YUVSource;

/// 可直接交给 `egui::ColorImage::from_rgba_unmultiplied` 的一帧。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RgbaFrame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// 包装 OpenH264；`decode` 吃 MediaCodec 风格的整访问单元。
pub struct VideoDecoder {
    inner: Decoder,
}

impl VideoDecoder {
    pub fn new() -> Result<Self, openh264::Error> {
        Ok(Self {
            inner: Decoder::new()?,
        })
    }

    /// 丢掉参考帧和半解析 NAL。流坏了必须重建，否则后续 P 帧会拖影。
    pub fn reset(&mut self) -> Result<(), openh264::Error> {
        self.inner = Decoder::new()?;
        Ok(())
    }

    /// 喂入一个配置包或帧包；解码器凑齐一帧时返回最近一张图。
    pub fn decode(&mut self, packet: &[u8]) -> Result<Option<RgbaFrame>, openh264::Error> {
        let mut latest = None;
        for nal in AnnexBNals::new(packet) {
            if let Some(yuv) = self.inner.decode(nal)? {
                latest = Some(yuv_to_rgba(&yuv));
            }
        }
        Ok(latest)
    }
}

fn yuv_to_rgba(yuv: &DecodedYUV<'_>) -> RgbaFrame {
    let (width, height) = yuv.dimensions();
    let mut rgba = vec![0u8; yuv.rgba8_len()];
    yuv.write_rgba8(&mut rgba);
    RgbaFrame {
        width,
        height,
        rgba,
    }
}

/// 按 00 00 01 / 00 00 00 01 切开 Annex B；没有起始码时把整包当作一个 NAL。
pub(crate) struct AnnexBNals<'a> {
    packet: &'a [u8],
    offsets: Vec<usize>,
    next: usize,
    raw_once: bool,
}

impl<'a> AnnexBNals<'a> {
    fn new(packet: &'a [u8]) -> Self {
        let offsets = find_start_codes(packet);
        let raw_once = offsets.is_empty() && !packet.is_empty();
        Self {
            packet,
            offsets,
            next: 0,
            raw_once,
        }
    }
}

impl<'a> Iterator for AnnexBNals<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        if self.raw_once {
            self.raw_once = false;
            return Some(self.packet);
        }
        let start = *self.offsets.get(self.next)?;
        let end = self
            .offsets
            .get(self.next + 1)
            .copied()
            .unwrap_or(self.packet.len());
        self.next += 1;
        Some(&self.packet[start..end])
    }
}

fn find_start_codes(packet: &[u8]) -> Vec<usize> {
    let mut offsets = Vec::new();
    let mut index = 0;
    while index + 3 <= packet.len() {
        if packet[index..].starts_with(&[0, 0, 0, 1]) {
            offsets.push(index);
            index += 4;
        } else if packet[index..].starts_with(&[0, 0, 1]) {
            offsets.push(index);
            index += 3;
        } else {
            index += 1;
        }
    }
    offsets
}

/// 去掉起始码后的 NAL 负载，录制侧打 AVCC 时复用。
pub(crate) fn nal_payload(unit: &[u8]) -> &[u8] {
    if unit.starts_with(&[0, 0, 0, 1]) {
        &unit[4..]
    } else if unit.starts_with(&[0, 0, 1]) {
        &unit[3..]
    } else {
        unit
    }
}

pub(crate) fn annex_b_units(packet: &[u8]) -> AnnexBNals<'_> {
    AnnexBNals::new(packet)
}

#[cfg(test)]
mod tests {
    use super::*;
    use openh264::encoder::Encoder;
    use openh264::formats::{RgbSliceU8, YUVBuffer};

    fn gradient_rgb(width: usize, height: usize) -> Vec<u8> {
        let mut rgb = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            for x in 0..width {
                rgb.push(u8::try_from(x.saturating_mul(4)).unwrap_or(u8::MAX));
                rgb.push(u8::try_from(y.saturating_mul(4)).unwrap_or(u8::MAX));
                rgb.push(128);
            }
        }
        rgb
    }

    fn encode_gradient(width: usize, height: usize) -> Vec<u8> {
        let rgb = gradient_rgb(width, height);
        let yuv = YUVBuffer::from_rgb_source(RgbSliceU8::new(&rgb, (width, height)));
        let mut encoder = Encoder::new().expect("encoder");
        encoder.encode(&yuv).expect("encode").to_vec()
    }

    /// 把 64x64 RGB 梯度编成 H.264 再解回来；色度抽样后像素接近即可。
    #[test]
    fn roundtrips_an_encoded_gradient() {
        const WIDTH: usize = 64;
        const HEIGHT: usize = 64;
        let bitstream = encode_gradient(WIDTH, HEIGHT);
        assert!(!bitstream.is_empty());

        let mut decoder = VideoDecoder::new().expect("decoder");
        let frame = decoder
            .decode(&bitstream)
            .expect("decode")
            .expect("a keyframe yields a picture");
        assert_eq!(frame.width, WIDTH);
        assert_eq!(frame.height, HEIGHT);
        assert_eq!(frame.rgba.len(), WIDTH * HEIGHT * 4);

        assert!(frame.rgba[0] < 8, "r: {}", frame.rgba[0]);
        assert!(frame.rgba[1] < 8, "g: {}", frame.rgba[1]);
        assert_eq!(frame.rgba[3], 255, "a: {}", frame.rgba[3]);
    }

    #[test]
    fn reset_allows_a_second_independent_decode() {
        let bitstream = encode_gradient(32, 32);
        let mut decoder = VideoDecoder::new().expect("decoder");
        decoder.decode(&bitstream).expect("first").expect("frame");
        decoder.reset().expect("reset");
        let frame = decoder
            .decode(&bitstream)
            .expect("second")
            .expect("frame after reset");
        assert_eq!(frame.width, 32);
        assert_eq!(frame.height, 32);
    }

    #[test]
    fn annex_b_walker_finds_three_and_four_byte_start_codes() {
        let packet = [
            0, 0, 0, 1, 0x67, 0x42, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x65, 0x88,
        ];
        let units: Vec<&[u8]> = annex_b_units(&packet).collect();
        assert_eq!(units.len(), 3);
        assert_eq!(nal_payload(units[0]), &[0x67, 0x42]);
        assert_eq!(nal_payload(units[1]), &[0x68, 0xce]);
        assert_eq!(nal_payload(units[2]), &[0x65, 0x88]);
    }

    #[test]
    fn empty_packet_yields_no_nal() {
        assert_eq!(annex_b_units(&[]).count(), 0);
    }
}
