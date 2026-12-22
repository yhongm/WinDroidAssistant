//! 音频 socket：4 字节 codec id，随后与视频相同的 12 字节包头。
//!
//! 本 crate 不解码码流，只把包交给 [`AudioSink`]。

use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use crate::protocol::{PACKET_HEADER_BYTES, PacketHeader};

/// 音频 socket 在首包前只宣布 codec id。
pub const AUDIO_METADATA_BYTES: usize = 4;

pub const OPUS_CODEC_ID: u32 = u32::from_be_bytes(*b"opus");
pub const AAC_CODEC_ID: u32 = u32::from_be_bytes(*b"aac ");
pub const RAW_CODEC_ID: u32 = u32::from_be_bytes(*b"raw ");

/// 音频 socket 头里的 codec id。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AudioMetadata {
    pub codec_id: u32,
}

impl AudioMetadata {
    pub fn parse(bytes: &[u8; AUDIO_METADATA_BYTES]) -> Option<Self> {
        Self::parse_slice(bytes)
    }

    /// 短于 4 字节直接失败；未知 codec 也失败。
    pub fn parse_slice(bytes: &[u8]) -> Option<Self> {
        let id_bytes: [u8; 4] = bytes.get(..AUDIO_METADATA_BYTES)?.try_into().ok()?;
        let codec_id = u32::from_be_bytes(id_bytes);
        AudioCodec::from_id(codec_id).map(|_| Self { codec_id })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AudioCodec {
    Opus,
    Aac,
    Raw,
}

impl AudioCodec {
    fn from_id(id: u32) -> Option<Self> {
        match id {
            OPUS_CODEC_ID => Some(Self::Opus),
            AAC_CODEC_ID => Some(Self::Aac),
            RAW_CODEC_ID => Some(Self::Raw),
            _ => None,
        }
    }
}

pub async fn read_audio_header(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
) -> Result<AudioMetadata, AudioSessionError> {
    let mut bytes = [0u8; AUDIO_METADATA_BYTES];
    reader
        .read_exact(&mut bytes)
        .await
        .map_err(AudioSessionError::Io)?;
    AudioMetadata::parse(&bytes).ok_or(AudioSessionError::Unsupported {
        id: u32::from_be_bytes(bytes),
    })
}

#[derive(Debug)]
pub enum AudioSessionError {
    Cancelled,
    Io(std::io::Error),
    Unsupported { id: u32 },
}

impl std::fmt::Display for AudioSessionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(formatter, "audio session cancelled"),
            Self::Io(error) => write!(formatter, "audio stream io: {error}"),
            Self::Unsupported { id } => write!(
                formatter,
                "audio stream codec 0x{id:08x} is not opus/aac/raw"
            ),
        }
    }
}

impl std::error::Error for AudioSessionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Cancelled | Self::Unsupported { .. } => None,
        }
    }
}

/// 与视频包头同布局。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AudioPacketHeader {
    pub config: bool,
    pub key_frame: bool,
    pub pts: u64,
    pub size: u32,
}

impl AudioPacketHeader {
    pub fn parse(bytes: &[u8; 12]) -> Self {
        Self::parse_slice(bytes).expect("fixed 12-byte header")
    }

    pub fn parse_slice(bytes: &[u8]) -> Option<Self> {
        PacketHeader::parse(bytes).map(|header| Self {
            config: header.config,
            key_frame: header.key_frame,
            pts: header.pts,
            size: header.size,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct AudioPacket<'a> {
    pub header: AudioPacketHeader,
    pub payload: &'a [u8],
}

pub trait AudioSink {
    fn codec(&self) -> u32;
    fn consume(&mut self, packet: AudioPacket<'_>);
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NullAudioSink;

impl AudioSink for NullAudioSink {
    fn codec(&self) -> u32 {
        0
    }

    fn consume(&mut self, _packet: AudioPacket<'_>) {}
}

pub async fn demux_packets(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    sink: &mut impl AudioSink,
    cancellation: &CancellationToken,
) -> Result<u64, AudioSessionError> {
    let mut packets = 0u64;
    let mut header_buf = [0u8; PACKET_HEADER_BYTES];
    loop {
        if !read_exact_or_eof(reader, &mut header_buf, cancellation).await? {
            return Ok(packets);
        }
        let parsed = AudioPacketHeader::parse(&header_buf);
        let mut payload = vec![0u8; parsed.size as usize];
        if !read_exact_or_eof(reader, &mut payload, cancellation).await? {
            return Ok(packets);
        }
        sink.consume(AudioPacket {
            header: parsed,
            payload: &payload,
        });
        packets = packets.saturating_add(1);
    }
}

async fn read_exact_or_eof(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    buffer: &mut [u8],
    cancellation: &CancellationToken,
) -> Result<bool, AudioSessionError> {
    if buffer.is_empty() {
        return Ok(true);
    }
    let mut filled = 0usize;
    while filled < buffer.len() {
        tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err(AudioSessionError::Cancelled),
            read = reader.read(&mut buffer[filled..]) => match read {
                Ok(0) => return Ok(false),
                Ok(n) => filled += n,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(AudioSessionError::Io(error)),
            },
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::PacketHeader;

    #[test]
    fn parses_opus_metadata() {
        let bytes = OPUS_CODEC_ID.to_be_bytes();
        let meta = AudioMetadata::parse(&bytes).expect("opus").codec_id;
        assert_eq!(meta, OPUS_CODEC_ID);
    }

    #[test]
    fn parses_aac_and_raw_markers() {
        assert_eq!(
            AudioMetadata::parse(&AAC_CODEC_ID.to_be_bytes())
                .expect("aac")
                .codec_id,
            AAC_CODEC_ID
        );
        assert_eq!(
            AudioMetadata::parse(&RAW_CODEC_ID.to_be_bytes())
                .expect("raw")
                .codec_id,
            RAW_CODEC_ID
        );
    }

    #[test]
    fn rejects_unknown_audio_codec() {
        let bytes = 0xdead_beef_u32.to_be_bytes();
        assert!(AudioMetadata::parse(&bytes).is_none());
        assert!(AudioMetadata::parse_slice(b"h264").is_none());
    }

    #[test]
    fn audio_metadata_rejects_short_buffers() {
        let bytes = OPUS_CODEC_ID.to_be_bytes();
        for len in 0..AUDIO_METADATA_BYTES {
            assert!(AudioMetadata::parse_slice(&bytes[..len]).is_none());
        }
    }

    #[test]
    fn packet_header_matches_video_format() {
        let packed = PacketHeader {
            config: true,
            key_frame: true,
            pts: 123_456,
            size: 32,
        }
        .pack_flags_pts();
        let mut bytes = [0u8; 12];
        bytes[0..8].copy_from_slice(&packed.to_be_bytes());
        bytes[8..12].copy_from_slice(&32u32.to_be_bytes());
        let parsed = AudioPacketHeader::parse(&bytes);
        assert!(parsed.config);
        assert!(parsed.key_frame);
        assert_eq!(parsed.pts, 123_456);
        assert_eq!(parsed.size, 32);
    }

    #[test]
    fn audio_packet_header_isolates_flag_bits_and_short_buffers() {
        let config = PacketHeader {
            config: true,
            key_frame: false,
            pts: 3,
            size: 1,
        };
        let mut bytes = [0u8; 12];
        bytes[0..8].copy_from_slice(&config.pack_flags_pts().to_be_bytes());
        bytes[8..12].copy_from_slice(&1u32.to_be_bytes());
        let parsed = AudioPacketHeader::parse(&bytes);
        assert!(parsed.config);
        assert!(!parsed.key_frame);
        assert_eq!(parsed.pts, 3);

        assert!(AudioPacketHeader::parse_slice(&bytes[..11]).is_none());
        assert!(AudioPacketHeader::parse_slice(&[]).is_none());
    }

    #[tokio::test]
    async fn read_audio_header_rejects_codec_mismatch() {
        let mut stream = std::io::Cursor::new(b"h264".to_vec());
        let error = read_audio_header(&mut stream).await.expect_err("not audio");
        assert!(matches!(
            error,
            AudioSessionError::Unsupported { id } if id == u32::from_be_bytes(*b"h264")
        ));
    }

    #[tokio::test]
    async fn read_audio_header_fails_on_short_socket() {
        let mut stream = std::io::Cursor::new(vec![0x6f, 0x70]);
        let error = read_audio_header(&mut stream).await.expect_err("short");
        assert!(matches!(error, AudioSessionError::Io(_)));
    }

    #[tokio::test]
    async fn null_sink_drops_packets_without_panicking() {
        let mut stream = std::io::Cursor::new({
            let mut v = Vec::new();
            v.extend_from_slice(&OPUS_CODEC_ID.to_be_bytes());
            let packed = PacketHeader {
                config: true,
                key_frame: false,
                pts: 9,
                size: 4,
            }
            .pack_flags_pts();
            v.extend_from_slice(&packed.to_be_bytes());
            v.extend_from_slice(&4u32.to_be_bytes());
            v.extend_from_slice(b"opus");
            v
        });
        let header = read_audio_header(&mut stream).await.expect("opus header");
        assert_eq!(header.codec_id, OPUS_CODEC_ID);

        let mut sink = NullAudioSink;
        let packets = demux_packets(&mut stream, &mut sink, &CancellationToken::new())
            .await
            .expect("demux");
        assert_eq!(packets, 1);
    }
}
