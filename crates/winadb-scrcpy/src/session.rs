//! 视频流转发隧道读取：dummy 字节、codec 元数据、按包拆流。
//!
//! 正向隧道里服务端在每个通道都 accept 之后才写 codec 元数据，
//! 所以需要控制/音频时必须先连上那些 socket，再读元数据。

use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use crate::decoder::{RgbaFrame, VideoDecoder};
use crate::protocol::{CODEC_METADATA_BYTES, CodecMetadata, PACKET_HEADER_BYTES, PacketHeader};

/// 拆流循环只碰这一层解码接口，测试可以脚本化失败。
pub trait FrameDecoder {
    /// 解一个访问单元；`Ok(None)` 表示还没凑齐一帧。
    fn decode(&mut self, packet: &[u8]) -> Result<Option<RgbaFrame>, openh264::Error>;
    /// 丢掉全部解码状态。
    fn reset(&mut self) -> Result<(), openh264::Error>;
}

impl FrameDecoder for VideoDecoder {
    fn decode(&mut self, packet: &[u8]) -> Result<Option<RgbaFrame>, openh264::Error> {
        VideoDecoder::decode(self, packet)
    }

    fn reset(&mut self) -> Result<(), openh264::Error> {
        VideoDecoder::reset(self)
    }
}

/// 第一条 socket 在媒体包开始前宣布的内容。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StreamHeader {
    pub metadata: CodecMetadata,
}

/// 消费视频流时的失败。
#[derive(Debug)]
pub enum SessionError {
    Cancelled,
    Io(std::io::Error),
    Protocol(&'static str),
    Codec { id: u32 },
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(formatter, "mirror session cancelled"),
            Self::Io(error) => write!(formatter, "mirror stream io: {error}"),
            Self::Protocol(why) => write!(formatter, "mirror protocol: {why}"),
            Self::Codec { id } => {
                write!(formatter, "mirror stream codec id 0x{id:08x} is not h264")
            }
        }
    }
}

impl std::error::Error for SessionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Cancelled | Self::Protocol(_) | Self::Codec { .. } => None,
        }
    }
}

/// 读 dummy 字节再读 codec 元数据。
pub async fn read_stream_header(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
) -> Result<StreamHeader, SessionError> {
    read_dummy_byte(reader).await?;
    let metadata = read_codec_metadata(reader).await?;
    Ok(StreamHeader { metadata })
}

/// 正向隧道第一条连接上的 1 字节探测。读成功后不能重连，因为服务端已经 accept 过视频。
pub async fn read_dummy_byte(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
) -> Result<(), SessionError> {
    let mut dummy = [0u8; 1];
    reader
        .read_exact(&mut dummy)
        .await
        .map_err(SessionError::Io)?;
    Ok(())
}

/// 读并校验 12 字节 codec 元数据。
pub async fn read_codec_metadata(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
) -> Result<CodecMetadata, SessionError> {
    let mut bytes = [0u8; CODEC_METADATA_BYTES];
    reader
        .read_exact(&mut bytes)
        .await
        .map_err(SessionError::Io)?;
    let metadata =
        CodecMetadata::parse(&bytes).ok_or(SessionError::Protocol("short codec metadata"))?;
    if metadata.is_h264() {
        Ok(metadata)
    } else {
        Err(SessionError::Codec {
            id: metadata.codec_id,
        })
    }
}

/// 拆包直到流结束或取消。解码失败时重建解码器、回调 `on_resync`，并丢弃直到下一关键帧。
pub async fn demux_packets<D: FrameDecoder>(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    decoder: &mut D,
    cancellation: &CancellationToken,
    on_packet: &mut impl FnMut(&PacketHeader, &[u8], Option<RgbaFrame>),
    on_resync: &mut impl FnMut(),
) -> Result<u64, SessionError> {
    let mut machine = DemuxMachine::new();
    loop {
        match machine.phase {
            DemuxPhase::Finished => return Ok(machine.frames),
            DemuxPhase::Header | DemuxPhase::AwaitKey => {
                let Some(header_bytes) =
                    fill_or_eof(reader, PACKET_HEADER_BYTES, cancellation).await?
                else {
                    machine.phase = DemuxPhase::Finished;
                    continue;
                };
                let header = PacketHeader::parse(&header_bytes)
                    .ok_or(SessionError::Protocol("short packet header"))?;
                let Some(payload) = fill_or_eof(reader, header.size as usize, cancellation).await?
                else {
                    machine.phase = DemuxPhase::Finished;
                    continue;
                };
                machine.ingest(decoder, header, payload, on_packet, on_resync)?;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DemuxPhase {
    Header,
    AwaitKey,
    Finished,
}

struct DemuxMachine {
    phase: DemuxPhase,
    frames: u64,
}

impl DemuxMachine {
    fn new() -> Self {
        Self {
            phase: DemuxPhase::Header,
            frames: 0,
        }
    }

    fn ingest<D: FrameDecoder>(
        &mut self,
        decoder: &mut D,
        header: PacketHeader,
        payload: Vec<u8>,
        on_packet: &mut impl FnMut(&PacketHeader, &[u8], Option<RgbaFrame>),
        on_resync: &mut impl FnMut(),
    ) -> Result<(), SessionError> {
        if self.phase == DemuxPhase::AwaitKey {
            if !header.key_frame {
                return Ok(());
            }
            // 关键帧落在包边界上，新解码器可以从零拥有这张图。
            self.phase = DemuxPhase::Header;
        }
        match decoder.decode(&payload) {
            Ok(frame) => {
                if frame.is_some() {
                    self.frames = self.frames.saturating_add(1);
                }
                on_packet(&header, &payload, frame);
                Ok(())
            }
            Err(_) => {
                decoder.reset().map_err(|_| {
                    SessionError::Protocol("decoder rejected the stream and would not reset")
                })?;
                on_resync();
                self.phase = DemuxPhase::AwaitKey;
                Ok(())
            }
        }
    }
}

/// 可取消的定长读取。干净 EOF 返回 `None`；读到一半断开也当作流结束。
async fn fill_or_eof(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    len: usize,
    cancellation: &CancellationToken,
) -> Result<Option<Vec<u8>>, SessionError> {
    let mut buffer = vec![0u8; len];
    let mut filled = 0usize;
    while filled < len {
        tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err(SessionError::Cancelled),
            read = reader.read(&mut buffer[filled..]) => match read {
                Ok(0) if filled == 0 => return Ok(None),
                Ok(0) => return Ok(None),
                Ok(n) => filled += n,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(SessionError::Io(error)),
            },
        }
    }
    Ok(Some(buffer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::H264_CODEC_ID;
    use openh264::encoder::Encoder;
    use openh264::formats::{RgbSliceU8, YUVBuffer};
    use std::collections::VecDeque;

    fn encode_square(width: usize, height: usize) -> Vec<u8> {
        let mut rgb = vec![0u8; width * height * 3];
        for (index, pixel) in rgb.chunks_exact_mut(3).enumerate() {
            pixel[0] = u8::try_from(index % 256).unwrap_or(0);
            pixel[1] = 90;
            pixel[2] = 160;
        }
        let yuv = YUVBuffer::from_rgb_source(RgbSliceU8::new(&rgb, (width, height)));
        let mut encoder = Encoder::new().expect("encoder");
        encoder.encode(&yuv).expect("encode").to_vec()
    }

    fn push_header(stream: &mut Vec<u8>, packed: u64, size: u32) {
        stream.extend_from_slice(&packed.to_be_bytes());
        stream.extend_from_slice(&size.to_be_bytes());
    }

    fn fixture_stream() -> Vec<u8> {
        const WIDTH: usize = 32;
        const HEIGHT: usize = 32;
        let payload = encode_square(WIDTH, HEIGHT);
        let mut stream = Vec::new();
        stream.push(0);
        stream.extend_from_slice(&H264_CODEC_ID.to_be_bytes());
        stream.extend_from_slice(&(WIDTH as u32).to_be_bytes());
        stream.extend_from_slice(&(HEIGHT as u32).to_be_bytes());
        let packed = PacketHeader {
            config: true,
            key_frame: true,
            pts: 5,
            size: u32::try_from(payload.len()).expect("payload fits"),
        }
        .pack_flags_pts();
        push_header(
            &mut stream,
            packed,
            u32::try_from(payload.len()).expect("payload fits"),
        );
        stream.extend_from_slice(&payload);
        stream
    }

    fn token() -> CancellationToken {
        CancellationToken::new()
    }

    #[tokio::test]
    async fn reads_header_and_demuxes_fixture() {
        let mut stream = std::io::Cursor::new(fixture_stream());
        let header = read_stream_header(&mut stream).await.expect("header");
        assert_eq!(header.metadata.width, 32);
        assert_eq!(header.metadata.height, 32);
        assert!(header.metadata.is_h264());

        let mut decoder = VideoDecoder::new().expect("decoder");
        let mut frames_seen = Vec::new();
        let mut packets = Vec::new();
        let frames = demux_packets(
            &mut stream,
            &mut decoder,
            &token(),
            &mut |packet, payload, frame| {
                packets.push((*packet, payload.len()));
                if let Some(frame) = frame {
                    frames_seen.push(frame.width);
                }
            },
            &mut || {},
        )
        .await
        .expect("demux");
        assert_eq!(frames, 1);
        assert_eq!(frames_seen, vec![32]);
        assert_eq!(packets.len(), 1);
        assert!(packets[0].0.config && packets[0].0.key_frame);
        assert!(packets[0].1 > 0);
    }

    #[tokio::test]
    async fn rejects_non_h264_codec_id() {
        let mut bytes = vec![0u8];
        bytes.extend_from_slice(b"vp08");
        bytes.extend_from_slice(&16u32.to_be_bytes());
        bytes.extend_from_slice(&16u32.to_be_bytes());
        let mut stream = std::io::Cursor::new(bytes);
        let error = read_stream_header(&mut stream)
            .await
            .expect_err("codec mismatch");
        assert!(matches!(error, SessionError::Codec { id } if id == u32::from_be_bytes(*b"vp08")));
    }

    #[tokio::test]
    async fn reads_dummy_byte_and_metadata_separately() {
        let mut bytes = vec![0u8];
        bytes.extend_from_slice(&H264_CODEC_ID.to_be_bytes());
        bytes.extend_from_slice(&1080u32.to_be_bytes());
        bytes.extend_from_slice(&1920u32.to_be_bytes());
        let mut stream = std::io::Cursor::new(bytes);

        read_dummy_byte(&mut stream).await.expect("dummy byte");
        let metadata = read_codec_metadata(&mut stream).await.expect("metadata");
        assert_eq!(metadata.width, 1080);
        assert_eq!(metadata.height, 1920);
    }

    #[tokio::test]
    async fn dummy_byte_read_fails_on_empty_stream() {
        let mut stream = std::io::Cursor::new(Vec::new());
        let error = read_dummy_byte(&mut stream)
            .await
            .expect_err("no dummy byte");
        assert!(matches!(error, SessionError::Io(_)));
    }

    #[tokio::test]
    async fn metadata_read_fails_on_truncated_block() {
        let mut stream = std::io::Cursor::new(vec![0u8, 1, 2, 3]);
        read_dummy_byte(&mut stream).await.expect("dummy byte");
        let error = read_codec_metadata(&mut stream)
            .await
            .expect_err("truncated metadata");
        assert!(matches!(error, SessionError::Io(_)));
    }

    #[tokio::test]
    async fn codec_metadata_short_header_after_dummy_is_io() {
        for missing in 1..CODEC_METADATA_BYTES {
            let mut bytes = vec![0u8];
            bytes.extend_from_slice(&H264_CODEC_ID.to_be_bytes());
            bytes.extend_from_slice(&1u32.to_be_bytes());
            bytes.extend_from_slice(&1u32.to_be_bytes());
            bytes.truncate(1 + CODEC_METADATA_BYTES - missing);
            let mut stream = std::io::Cursor::new(bytes);
            let error = read_stream_header(&mut stream)
                .await
                .expect_err("short metadata");
            assert!(matches!(error, SessionError::Io(_)), "missing {missing}");
        }
    }

    #[tokio::test]
    async fn clean_eof_returns_frame_count() {
        let mut bytes = vec![0u8];
        bytes.extend_from_slice(&H264_CODEC_ID.to_be_bytes());
        bytes.extend_from_slice(&1u32.to_be_bytes());
        bytes.extend_from_slice(&1u32.to_be_bytes());
        let mut stream = std::io::Cursor::new(bytes);
        read_stream_header(&mut stream).await.expect("header");
        let mut decoder = VideoDecoder::new().expect("decoder");
        let frames = demux_packets(
            &mut stream,
            &mut decoder,
            &token(),
            &mut |_, _, _| {},
            &mut || {},
        )
        .await
        .expect("demux");
        assert_eq!(frames, 0);
    }

    #[tokio::test]
    async fn truncated_packet_header_ends_the_stream() {
        let mut bytes = vec![0u8];
        bytes.extend_from_slice(&H264_CODEC_ID.to_be_bytes());
        bytes.extend_from_slice(&1u32.to_be_bytes());
        bytes.extend_from_slice(&1u32.to_be_bytes());
        bytes.extend_from_slice(&[0, 0, 0, 0]); // 不足 12 字节包头
        let mut stream = std::io::Cursor::new(bytes);
        read_stream_header(&mut stream).await.expect("header");
        let mut decoder = VideoDecoder::new().expect("decoder");
        let frames = demux_packets(
            &mut stream,
            &mut decoder,
            &token(),
            &mut |_, _, _| {},
            &mut || {},
        )
        .await
        .expect("truncated header is eof");
        assert_eq!(frames, 0);
    }

    #[tokio::test]
    async fn cancellation_interrupts_a_stalled_stream() {
        let mut bytes = vec![0u8];
        bytes.extend_from_slice(&H264_CODEC_ID.to_be_bytes());
        bytes.extend_from_slice(&1u32.to_be_bytes());
        bytes.extend_from_slice(&1u32.to_be_bytes());
        let mut stream = std::io::Cursor::new(bytes);
        read_stream_header(&mut stream).await.expect("header");
        let cancellation = token();
        let mut decoder = VideoDecoder::new().expect("decoder");
        cancellation.cancel();
        let error = demux_packets(
            &mut stream,
            &mut decoder,
            &cancellation,
            &mut |_, _, _| {},
            &mut || {},
        )
        .await
        .expect_err("cancelled");
        assert!(matches!(error, SessionError::Cancelled));
    }

    struct ScriptedDecoder {
        outcomes: VecDeque<Result<Option<RgbaFrame>, openh264::Error>>,
        resets: usize,
        fed: usize,
    }

    impl FrameDecoder for ScriptedDecoder {
        fn decode(&mut self, _packet: &[u8]) -> Result<Option<RgbaFrame>, openh264::Error> {
            self.fed += 1;
            self.outcomes.pop_front().expect("script exhausted")
        }

        fn reset(&mut self) -> Result<(), openh264::Error> {
            self.resets += 1;
            Ok(())
        }
    }

    fn corrupt() -> openh264::Error {
        openh264::Error::msg("corrupt")
    }

    fn stream_with_extra_packets(keys: &[bool]) -> std::io::Cursor<Vec<u8>> {
        let mut bytes = fixture_stream();
        let payload = vec![0xABu8; 8];
        for key in keys {
            let packed = PacketHeader {
                config: false,
                key_frame: *key,
                pts: 0,
                size: 8,
            }
            .pack_flags_pts();
            push_header(&mut bytes, packed, 8);
            bytes.extend_from_slice(&payload);
        }
        std::io::Cursor::new(bytes)
    }

    #[tokio::test]
    async fn a_decode_failure_resyncs_on_the_next_keyframe() {
        let mut decoder = ScriptedDecoder {
            outcomes: VecDeque::from(vec![
                Ok(None),
                Err(corrupt()),
                Ok(Some(RgbaFrame {
                    width: 4,
                    height: 4,
                    rgba: vec![0; 64],
                })),
            ]),
            resets: 0,
            fed: 0,
        };
        let mut stream = stream_with_extra_packets(&[false, true]);
        read_stream_header(&mut stream).await.expect("header");

        let mut fed_packets = 0;
        let mut resyncs = 0;
        let frames = demux_packets(
            &mut stream,
            &mut decoder,
            &token(),
            &mut |_, _, _| fed_packets += 1,
            &mut || resyncs += 1,
        )
        .await
        .expect("demux survives a decode failure");

        assert_eq!(resyncs, 1, "one resync callback");
        assert_eq!(decoder.resets, 1, "decoder rebuilt once");
        assert_eq!(decoder.fed, 3, "all three packets reached decode");
        assert_eq!(
            fed_packets, 2,
            "packets 1 and 3; the failed packet is silent"
        );
        assert_eq!(frames, 1, "only the recovery keyframe yields a picture");
    }

    #[tokio::test]
    async fn non_keyframes_are_skipped_until_resync_completes() {
        let mut decoder = ScriptedDecoder {
            outcomes: VecDeque::from(vec![
                Ok(None),
                Err(corrupt()),
                Ok(Some(RgbaFrame {
                    width: 4,
                    height: 4,
                    rgba: vec![0; 64],
                })),
            ]),
            resets: 0,
            fed: 0,
        };
        let mut stream = stream_with_extra_packets(&[false, false, true]);
        read_stream_header(&mut stream).await.expect("header");

        let mut fed_packets = 0;
        let mut resyncs = 0;
        let frames = demux_packets(
            &mut stream,
            &mut decoder,
            &token(),
            &mut |_, _, _| fed_packets += 1,
            &mut || resyncs += 1,
        )
        .await
        .expect("demux");

        assert_eq!(resyncs, 1);
        assert_eq!(decoder.fed, 3, "skipped packets never reach decode");
        assert_eq!(fed_packets, 2);
        assert_eq!(frames, 1);
    }

    #[tokio::test]
    async fn demux_forwards_isolated_flag_bits() {
        let mut bytes = vec![0u8];
        bytes.extend_from_slice(&H264_CODEC_ID.to_be_bytes());
        bytes.extend_from_slice(&8u32.to_be_bytes());
        bytes.extend_from_slice(&8u32.to_be_bytes());
        let payload = [1u8, 2, 3, 4];
        let packed = PacketHeader {
            config: true,
            key_frame: false,
            pts: 77,
            size: 4,
        }
        .pack_flags_pts();
        push_header(&mut bytes, packed, 4);
        bytes.extend_from_slice(&payload);

        let mut stream = std::io::Cursor::new(bytes);
        read_stream_header(&mut stream).await.expect("header");
        let mut decoder = ScriptedDecoder {
            outcomes: VecDeque::from(vec![Ok(None)]),
            resets: 0,
            fed: 0,
        };
        let mut seen = None;
        demux_packets(
            &mut stream,
            &mut decoder,
            &token(),
            &mut |header, body, _| {
                seen = Some((*header, body.to_vec()));
            },
            &mut || {},
        )
        .await
        .expect("demux");
        let (header, body) = seen.expect("packet");
        assert!(header.config);
        assert!(!header.key_frame);
        assert_eq!(header.pts, 77);
        assert_eq!(body, payload);
    }
}
