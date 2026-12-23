//! scrcpy 3.3.4 视频协议线格式：12 字节编解码元数据与 12 字节包头。

/// 视频通道 H.264 四字符标识。
pub const H264_CODEC_ID: u32 = u32::from_be_bytes(*b"h264");

/// `codec_id(4) + width(4) + height(4)`。
pub const CODEC_METADATA_BYTES: usize = 12;
/// `flags_and_pts(8) + payload_len(4)`。
pub const PACKET_HEADER_BYTES: usize = 12;

const BIT_CONFIG: u64 = 1_u64 << 63;
const BIT_KEY_FRAME: u64 = 1_u64 << 62;
const MASK_PTS: u64 = !(BIT_CONFIG | BIT_KEY_FRAME);

/// 从缓冲区前缀按大端读取 `u32`。
#[inline]
fn read_be_u32(src: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        src[offset],
        src[offset + 1],
        src[offset + 2],
        src[offset + 3],
    ])
}

/// 从缓冲区前缀按大端读取 `u64`。
#[inline]
fn read_be_u64(src: &[u8], offset: usize) -> u64 {
    let hi = u64::from(read_be_u32(src, offset));
    let lo = u64::from(read_be_u32(src, offset + 4));
    (hi << 32) | lo
}

/// 首包前下发的视频编码器与帧尺寸。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CodecMetadata {
    pub codec_id: u32,
    pub width: u32,
    pub height: u32,
}

impl CodecMetadata {
    /// 解析 12 字节大端元数据；不足 12 字节返回 `None`，多余字节忽略。
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let block: &[u8; CODEC_METADATA_BYTES] = bytes.first_chunk()?;
        Some(Self {
            codec_id: read_be_u32(block, 0),
            width: read_be_u32(block, 4),
            height: read_be_u32(block, 8),
        })
    }

    #[must_use]
    pub fn is_h264(self) -> bool {
        self.codec_id == H264_CODEC_ID
    }
}

/// 单个媒体包的 12 字节帧头。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PacketHeader {
    pub config: bool,
    pub key_frame: bool,
    pub pts: u64,
    pub size: u32,
}

impl PacketHeader {
    /// 解析 12 字节大端包头；不足 12 字节返回 `None`。
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let block: &[u8; PACKET_HEADER_BYTES] = bytes.first_chunk()?;
        let word = read_be_u64(block, 0);
        let size = read_be_u32(block, 8);
        Some(Self {
            config: (word & BIT_CONFIG) != 0,
            key_frame: (word & BIT_KEY_FRAME) != 0,
            pts: word & MASK_PTS,
            size,
        })
    }

    /// 编码标志位与微秒 PTS 为线格式 64 位整数。
    #[must_use]
    pub fn pack_flags_pts(self) -> u64 {
        let flags = (u64::from(self.config) << 63) | (u64::from(self.key_frame) << 62);
        flags | (self.pts & MASK_PTS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack_meta(codec: u32, width: u32, height: u32) -> [u8; CODEC_METADATA_BYTES] {
        let mut out = [0u8; CODEC_METADATA_BYTES];
        out[0..4].copy_from_slice(&codec.to_be_bytes());
        out[4..8].copy_from_slice(&width.to_be_bytes());
        out[8..12].copy_from_slice(&height.to_be_bytes());
        out
    }

    fn pack_header(word: u64, size: u32) -> [u8; PACKET_HEADER_BYTES] {
        let mut out = [0u8; PACKET_HEADER_BYTES];
        out[0..8].copy_from_slice(&word.to_be_bytes());
        out[8..12].copy_from_slice(&size.to_be_bytes());
        out
    }

    #[test]
    fn parses_h264_codec_metadata() {
        let raw = pack_meta(H264_CODEC_ID, 1280, 720);
        let meta = CodecMetadata::parse(&raw).expect("meta");
        assert!(meta.is_h264());
        assert_eq!((meta.width, meta.height), (1280, 720));
    }

    #[test]
    fn rejects_non_h264_and_short_metadata() {
        let vp9 = CodecMetadata::parse(&pack_meta(u32::from_be_bytes(*b"vp09"), 64, 64))
            .expect("vp9 meta");
        assert!(!vp9.is_h264());

        let valid = pack_meta(H264_CODEC_ID, 1, 1);
        for len in 0..CODEC_METADATA_BYTES {
            assert!(CodecMetadata::parse(&valid[..len]).is_none());
        }
    }

    #[test]
    fn ignores_trailing_metadata_bytes() {
        let mut raw = pack_meta(H264_CODEC_ID, 16, 32).to_vec();
        raw.extend_from_slice(&[0xDE, 0xAD]);
        let meta = CodecMetadata::parse(&raw).expect("meta");
        assert_eq!((meta.width, meta.height), (16, 32));
    }

    #[test]
    fn roundtrips_packet_header_flags_and_pts() {
        let cases = [
            (false, false, 0),
            (true, false, 15),
            (false, true, 999),
            (true, true, 0x1234_5678),
            (false, false, MASK_PTS),
        ];
        for (config, key_frame, pts) in cases {
            let hdr = PacketHeader {
                config,
                key_frame,
                pts,
                size: 4096,
            };
            let decoded =
                PacketHeader::parse(&pack_header(hdr.pack_flags_pts(), hdr.size)).expect("hdr");
            assert_eq!(decoded, hdr);
        }
    }

    #[test]
    fn rejects_short_packet_headers() {
        let raw = pack_header(BIT_KEY_FRAME | 7, 12);
        for len in 0..PACKET_HEADER_BYTES {
            assert!(PacketHeader::parse(&raw[..len]).is_none());
        }
    }
}
