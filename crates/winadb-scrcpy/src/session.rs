//! 正向隧道视频流读取与按包拆流。

use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use crate::decoder::{RgbaFrame, VideoDecoder};
use crate::protocol::{CODEC_METADATA_BYTES, CodecMetadata, PACKET_HEADER_BYTES, PacketHeader};

/// 供拆流器调用的最小解码接口。
pub trait FrameDecoder {
    fn decode(&mut self, packet: &[u8]) -> Result<Option<RgbaFrame>, openh264::Error>;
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

/// 视频流起始握手头信息。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StreamHeader {
    pub metadata: CodecMetadata,
}

/// 视频会话读取或解码过程中的错误。
#[derive(Debug)]
pub enum SessionError {
    Cancelled,
    Io(std::io::Error),
    Protocol(&'static str),
    Codec { id: u32 },
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("mirror session cancelled"),
            Self::Io(err) => write!(f, "mirror stream io: {err}"),
            Self::Protocol(reason) => write!(f, "mirror protocol: {reason}"),
            Self::Codec { id } => write!(f, "unsupported codec id 0x{id:08x}, expected h264"),
        }
    }
}

impl std::error::Error for SessionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Cancelled | Self::Protocol(_) | Self::Codec { .. } => None,
        }
    }
}

/// 读取 1 字节 dummy 探测值并校验 12 字节 H.264 编码元数据。
pub async fn read_stream_header(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
) -> Result<StreamHeader, SessionError> {
    read_dummy_byte(reader).await?;
    let metadata = read_codec_metadata(reader).await?;
    Ok(StreamHeader { metadata })
}

/// 读取正向隧道首连接的 1 字节 dummy 探测标记。
pub async fn read_dummy_byte(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
) -> Result<(), SessionError> {
    let mut probe = [0u8; 1];
    reader
        .read_exact(&mut probe)
        .await
        .map_err(SessionError::Io)?;
    Ok(())
}

/// 读取并验证 12 字节 codec 元数据是否为 H.264。
pub async fn read_codec_metadata(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
) -> Result<CodecMetadata, SessionError> {
    let mut raw = [0u8; CODEC_METADATA_BYTES];
    reader
        .read_exact(&mut raw)
        .await
        .map_err(SessionError::Io)?;
    let meta = CodecMetadata::parse(&raw).ok_or(SessionError::Protocol("short codec metadata"))?;
    if !meta.is_h264() {
        return Err(SessionError::Codec { id: meta.codec_id });
    }
    Ok(meta)
}

/// 可取消地读取完整 `target` 切片；遇到 EOF 返回 `Ok(false)`。
async fn read_exact_or_eof(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    target: &mut [u8],
    cancellation: &CancellationToken,
) -> Result<bool, SessionError> {
    let mut cursor = 0usize;
    while cursor < target.len() {
        tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err(SessionError::Cancelled),
            step = reader.read(&mut target[cursor..]) => match step {
                Ok(0) => return Ok(false),
                Ok(n) => cursor += n,
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(SessionError::Io(err)),
            },
        }
    }
    Ok(true)
}

/// 持续拆包并送入解码器；解码出错时触发重置并丢弃非关键帧直至恢复。
pub async fn demux_packets<D: FrameDecoder>(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    decoder: &mut D,
    cancellation: &CancellationToken,
    on_packet: &mut impl FnMut(&PacketHeader, &[u8], Option<RgbaFrame>),
    on_resync: &mut impl FnMut(),
) -> Result<u64, SessionError> {
    let mut header_buf = [0u8; PACKET_HEADER_BYTES];
    let mut payload_buf = Vec::new();
    let mut decoded_count = 0u64;
    let mut waiting_keyframe = false;

    loop {
        if !read_exact_or_eof(reader, &mut header_buf, cancellation).await? {
            return Ok(decoded_count);
        }
        let header = PacketHeader::parse(&header_buf)
            .ok_or(SessionError::Protocol("short packet header"))?;
        payload_buf.resize(header.size as usize, 0);
        if !read_exact_or_eof(reader, &mut payload_buf, cancellation).await? {
            return Ok(decoded_count);
        }

        if waiting_keyframe {
            if !header.key_frame {
                continue;
            }
            waiting_keyframe = false;
        }

        match decoder.decode(&payload_buf) {
            Ok(maybe_frame) => {
                if maybe_frame.is_some() {
                    decoded_count = decoded_count.saturating_add(1);
                }
                on_packet(&header, &payload_buf, maybe_frame);
            }
            Err(_) => {
                decoder.reset().map_err(|_| {
                    SessionError::Protocol("decoder rejected the stream and would not reset")
                })?;
                waiting_keyframe = true;
                on_resync();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::H264_CODEC_ID;
    use openh264::encoder::Encoder;
    use openh264::formats::{RgbSliceU8, YUVBuffer};
    use std::collections::VecDeque;

    fn encode_test_frame(w: usize, h: usize) -> Vec<u8> {
        let mut rgb = vec![0u8; w * h * 3];
        for (idx, px) in rgb.chunks_exact_mut(3).enumerate() {
            px[0] = (idx % 256) as u8;
            px[1] = 80;
            px[2] = 150;
        }
        let yuv = YUVBuffer::from_rgb_source(RgbSliceU8::new(&rgb, (w, h)));
        Encoder::new()
            .expect("encoder")
            .encode(&yuv)
            .expect("encode")
            .to_vec()
    }

    fn append_packet(out: &mut Vec<u8>, config: bool, key_frame: bool, pts: u64, payload: &[u8]) {
        let hdr = PacketHeader {
            config,
            key_frame,
            pts,
            size: u32::try_from(payload.len()).expect("len"),
        };
        out.extend_from_slice(&hdr.pack_flags_pts().to_be_bytes());
        out.extend_from_slice(&hdr.size.to_be_bytes());
        out.extend_from_slice(payload);
    }

    fn sample_stream(w: usize, h: usize) -> Vec<u8> {
        let mut bytes = vec![0u8];
        bytes.extend_from_slice(&H264_CODEC_ID.to_be_bytes());
        bytes.extend_from_slice(&(w as u32).to_be_bytes());
        bytes.extend_from_slice(&(h as u32).to_be_bytes());
        append_packet(&mut bytes, true, true, 5, &encode_test_frame(w, h));
        bytes
    }

    struct StubDecoder {
        script: VecDeque<Result<Option<RgbaFrame>, openh264::Error>>,
        resets: usize,
        calls: usize,
    }

    impl FrameDecoder for StubDecoder {
        fn decode(&mut self, _packet: &[u8]) -> Result<Option<RgbaFrame>, openh264::Error> {
            self.calls += 1;
            self.script.pop_front().expect("stub exhausted")
        }

        fn reset(&mut self) -> Result<(), openh264::Error> {
            self.resets += 1;
            Ok(())
        }
    }

    #[tokio::test]
    async fn reads_header_and_decodes_single_frame() {
        let mut cursor = std::io::Cursor::new(sample_stream(32, 32));
        let header = read_stream_header(&mut cursor).await.expect("header");
        assert_eq!((header.metadata.width, header.metadata.height), (32, 32));

        let mut decoder = VideoDecoder::new().expect("decoder");
        let mut seen = Vec::new();
        let count = demux_packets(
            &mut cursor,
            &mut decoder,
            &CancellationToken::new(),
            &mut |hdr, body, frame| {
                seen.push((*hdr, body.len(), frame.map(|f| f.width)));
            },
            &mut || {},
        )
        .await
        .expect("demux");

        assert_eq!(count, 1);
        assert_eq!(seen.len(), 1);
        assert!(seen[0].0.config && seen[0].0.key_frame);
        assert_eq!(seen[0].2, Some(32));
    }

    #[tokio::test]
    async fn rejects_unexpected_codec_id() {
        let mut raw = vec![0u8];
        raw.extend_from_slice(b"av01");
        raw.extend_from_slice(&16u32.to_be_bytes());
        raw.extend_from_slice(&16u32.to_be_bytes());
        let err = read_stream_header(&mut std::io::Cursor::new(raw))
            .await
            .expect_err("bad codec");
        assert!(matches!(err, SessionError::Codec { id } if id == u32::from_be_bytes(*b"av01")));
    }

    #[tokio::test]
    async fn resyncs_on_keyframe_after_decoder_error() {
        let mut raw = sample_stream(32, 32);
        append_packet(&mut raw, false, false, 1, &[1, 2, 3]);
        append_packet(&mut raw, false, false, 2, &[4, 5, 6]);
        append_packet(&mut raw, false, true, 3, &[7, 8, 9]);

        let mut cursor = std::io::Cursor::new(raw);
        read_stream_header(&mut cursor).await.expect("header");

        let mut decoder = StubDecoder {
            script: VecDeque::from([
                Ok(None),
                Err(openh264::Error::msg("boom")),
                Ok(Some(RgbaFrame {
                    width: 4,
                    height: 4,
                    rgba: vec![0; 64],
                })),
            ]),
            resets: 0,
            calls: 0,
        };

        let mut emitted = 0;
        let mut resyncs = 0;
        let frames = demux_packets(
            &mut cursor,
            &mut decoder,
            &CancellationToken::new(),
            &mut |_, _, _| emitted += 1,
            &mut || resyncs += 1,
        )
        .await
        .expect("demux");

        assert_eq!((frames, emitted, resyncs, decoder.resets, decoder.calls), (1, 2, 1, 1, 3));
    }

    #[tokio::test]
    async fn honors_cancellation_and_truncated_eof() {
        let mut raw = vec![0u8];
        raw.extend_from_slice(&H264_CODEC_ID.to_be_bytes());
        raw.extend_from_slice(&8u32.to_be_bytes());
        raw.extend_from_slice(&8u32.to_be_bytes());
        raw.extend_from_slice(&[0u8; 5]);

        let mut cursor = std::io::Cursor::new(raw.clone());
        read_stream_header(&mut cursor).await.expect("header");
        let token = CancellationToken::new();
        token.cancel();
        let err = demux_packets(
            &mut cursor,
            &mut VideoDecoder::new().expect("decoder"),
            &token,
            &mut |_, _, _| {},
            &mut || {},
        )
        .await
        .expect_err("cancelled");
        assert!(matches!(err, SessionError::Cancelled));

        let mut cursor2 = std::io::Cursor::new(raw);
        read_stream_header(&mut cursor2).await.expect("header");
        let frames = demux_packets(
            &mut cursor2,
            &mut VideoDecoder::new().expect("decoder"),
            &CancellationToken::new(),
            &mut |_, _, _| {},
            &mut || {},
        )
        .await
        .expect("truncated eof");
        assert_eq!(frames, 0);
    }

    #[tokio::test]
    async fn dummy_byte_and_metadata_report_io_on_truncation() {
        let empty = read_dummy_byte(&mut std::io::Cursor::new(Vec::new()))
            .await
            .expect_err("empty");
        assert!(matches!(empty, SessionError::Io(_)));

        let mut short = std::io::Cursor::new(vec![0u8, 1, 2, 3]);
        read_dummy_byte(&mut short).await.expect("dummy");
        let err = read_codec_metadata(&mut short)
            .await
            .expect_err("truncated metadata");
        assert!(matches!(err, SessionError::Io(_)));
    }

    #[tokio::test]
    async fn clean_eof_after_header_returns_zero_frames() {
        let mut raw = vec![0u8];
        raw.extend_from_slice(&H264_CODEC_ID.to_be_bytes());
        raw.extend_from_slice(&1u32.to_be_bytes());
        raw.extend_from_slice(&1u32.to_be_bytes());
        let mut cursor = std::io::Cursor::new(raw);
        read_stream_header(&mut cursor).await.expect("header");
        let frames = demux_packets(
            &mut cursor,
            &mut VideoDecoder::new().expect("decoder"),
            &CancellationToken::new(),
            &mut |_, _, _| {},
            &mut || {},
        )
        .await
        .expect("eof");
        assert_eq!(frames, 0);
    }
}
