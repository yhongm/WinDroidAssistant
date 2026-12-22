//! scrcpy 3.3.4 视频线格式：12 字节 codec 元数据，以及 12 字节包头。
//!
//! 解析走游标切大端整数，避免按固定下标切片后再 `try_into`。

/// 视频 socket 上的 H.264 四字符 codec id。
pub const H264_CODEC_ID: u32 = u32::from_be_bytes(*b"h264");

/// codec id + width + height，三个大端 `u32`。
pub const CODEC_METADATA_BYTES: usize = 12;
/// 标志位/PTS 的大端 `u64`，再跟大端负载长度 `u32`。
pub const PACKET_HEADER_BYTES: usize = 12;

const FLAG_CONFIG: u64 = 1 << 63;
const FLAG_KEY_FRAME: u64 = 1 << 62;
const PTS_MASK: u64 = FLAG_KEY_FRAME - 1;

/// 顺序消费大端字段；剩余不足时立刻失败，不越界读。
struct BeCursor<'a> {
    rest: &'a [u8],
}

impl<'a> BeCursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { rest: bytes }
    }

    fn take_array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, tail) = self.rest.split_at_checked(N)?;
        self.rest = tail;
        head.try_into().ok()
    }

    fn u32_be(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take_array()?))
    }

    fn u64_be(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(self.take_array()?))
    }
}

/// 首包之前宣布的编码器与画面尺寸。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CodecMetadata {
    pub codec_id: u32,
    pub width: u32,
    pub height: u32,
}

impl CodecMetadata {
    /// 至少 12 字节才解析；更短返回 `None`。尾部多余字节忽略。
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let mut cursor = BeCursor::new(bytes);
        Some(Self {
            codec_id: cursor.u32_be()?,
            width: cursor.u32_be()?,
            height: cursor.u32_be()?,
        })
    }

    #[must_use]
    pub fn is_h264(self) -> bool {
        self.codec_id == H264_CODEC_ID
    }
}

/// 媒体包头。高两位分别是 config 与关键帧，低 62 位是微秒 PTS。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PacketHeader {
    /// 负载是 SPS/PPS 等配置，而不是一帧图像。
    pub config: bool,
    /// 可独立解码的关键帧。
    pub key_frame: bool,
    /// 微秒时间戳。
    pub pts: u64,
    pub size: u32,
}

impl PacketHeader {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let mut cursor = BeCursor::new(bytes);
        let packed = cursor.u64_be()?;
        let size = cursor.u32_be()?;
        Some(Self::from_packed(packed, size))
    }

    fn from_packed(packed: u64, size: u32) -> Self {
        Self {
            config: packed & FLAG_CONFIG != 0,
            key_frame: packed & FLAG_KEY_FRAME != 0,
            pts: packed & PTS_MASK,
            size,
        }
    }

    /// 把标志位重新打回线格式，供测试和音频侧复用。
    #[must_use]
    pub fn pack_flags_pts(self) -> u64 {
        let mut packed = self.pts & PTS_MASK;
        if self.config {
            packed |= FLAG_CONFIG;
        }
        if self.key_frame {
            packed |= FLAG_KEY_FRAME;
        }
        packed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata_bytes(codec: u32, width: u32, height: u32) -> [u8; 12] {
        let mut bytes = [0u8; 12];
        bytes[0..4].copy_from_slice(&codec.to_be_bytes());
        bytes[4..8].copy_from_slice(&width.to_be_bytes());
        bytes[8..12].copy_from_slice(&height.to_be_bytes());
        bytes
    }

    fn header_bytes(packed: u64, size: u32) -> [u8; 12] {
        let mut bytes = [0u8; 12];
        bytes[0..8].copy_from_slice(&packed.to_be_bytes());
        bytes[8..12].copy_from_slice(&size.to_be_bytes());
        bytes
    }

    #[test]
    fn codec_metadata_reads_h264_and_dimensions() {
        let bytes = metadata_bytes(H264_CODEC_ID, 1080, 1920);
        let metadata = CodecMetadata::parse(&bytes).expect("metadata");
        assert_eq!(metadata.codec_id, u32::from_be_bytes(*b"h264"));
        assert_eq!(metadata.width, 1080);
        assert_eq!(metadata.height, 1920);
        assert!(metadata.is_h264());
    }

    #[test]
    fn codec_metadata_rejects_every_short_buffer() {
        let bytes = metadata_bytes(H264_CODEC_ID, 8, 16);
        for len in 0..CODEC_METADATA_BYTES {
            assert!(
                CodecMetadata::parse(&bytes[..len]).is_none(),
                "len {len} should be short"
            );
        }
        assert!(CodecMetadata::parse(&[]).is_none());
    }

    #[test]
    fn codec_metadata_accepts_trailing_bytes() {
        let mut bytes = metadata_bytes(H264_CODEC_ID, 2, 4).to_vec();
        bytes.extend_from_slice(&[0xAA, 0xBB]);
        let metadata = CodecMetadata::parse(&bytes).expect("prefix");
        assert_eq!(metadata.width, 2);
        assert_eq!(metadata.height, 4);
    }

    #[test]
    fn packet_header_extracts_flags_pts_and_size() {
        let packed = FLAG_CONFIG | FLAG_KEY_FRAME | 123_456;
        let header = PacketHeader::parse(&header_bytes(packed, 65_536)).expect("header");
        assert!(header.config);
        assert!(header.key_frame);
        assert_eq!(header.pts, 123_456);
        assert_eq!(header.size, 65_536);
    }

    #[test]
    fn packet_header_isolates_each_flag_bit() {
        let config_only = PacketHeader::parse(&header_bytes(FLAG_CONFIG | 9, 1)).expect("config");
        assert!(config_only.config);
        assert!(!config_only.key_frame);
        assert_eq!(config_only.pts, 9);

        let key_only = PacketHeader::parse(&header_bytes(FLAG_KEY_FRAME | 11, 2)).expect("key");
        assert!(!key_only.config);
        assert!(key_only.key_frame);
        assert_eq!(key_only.pts, 11);

        let neither = PacketHeader::parse(&header_bytes(42, 7)).expect("delta");
        assert!(!neither.config);
        assert!(!neither.key_frame);
        assert_eq!(neither.pts, 42);
        assert_eq!(neither.size, 7);
    }

    #[test]
    fn packet_header_keeps_max_pts_without_flag_bits() {
        let header = PacketHeader::parse(&header_bytes(PTS_MASK, 3)).expect("max pts");
        assert!(!header.config);
        assert!(!header.key_frame);
        assert_eq!(header.pts, PTS_MASK);
        assert_eq!(header.pack_flags_pts(), PTS_MASK);
    }

    #[test]
    fn packet_header_rejects_every_short_buffer() {
        let bytes = header_bytes(FLAG_KEY_FRAME | 1, 4);
        for len in 0..PACKET_HEADER_BYTES {
            assert!(
                PacketHeader::parse(&bytes[..len]).is_none(),
                "len {len} should be short"
            );
        }
    }
}
