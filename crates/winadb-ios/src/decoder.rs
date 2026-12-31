//! Subprocess-based HEVC / H.264 decoder using `ffmpeg`.
//!
//! Avoids C/C++ FFMPEG binding builds and keeps `unsafe_code = "deny"`.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, Command};
use winadb_scrcpy::decoder::RgbaFrame;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoCodec {
    Hevc,
    H264,
}

impl VideoCodec {
    fn ffmpeg_format(self) -> &'static str {
        match self {
            Self::Hevc => "hevc",
            Self::H264 => "h264",
        }
    }
}

/// Handle to a running `ffmpeg` decoder pipeline.
pub struct FfmpegVideoDecoder {
    child: Child,
    stdin: Option<ChildStdin>,
}

impl FfmpegVideoDecoder {
    /// Spawn `ffmpeg` converting elementary `codec` Annex-B packets from stdin
    /// into fixed-size raw RGBA32 frames passed to `on_frame`.
    pub fn spawn<F>(
        ffmpeg_path: &Path,
        codec: VideoCodec,
        width: usize,
        height: usize,
        mut on_frame: F,
    ) -> Result<Self, String>
    where
        F: FnMut(Arc<RgbaFrame>) + Send + 'static,
    {
        if width == 0 || height == 0 {
            return Err("视频解码尺寸无效 (width/height 不能为 0)".to_owned());
        }
        let mut cmd = Command::new(ffmpeg_path);
        cmd.args([
            "-loglevel",
            "error",
            "-threads",
            "1",
            "-probesize",
            "32",
            "-analyzeduration",
            "0",
            "-fflags",
            "nobuffer",
            "-flags",
            "low_delay",
            "-f",
            codec.ffmpeg_format(),
            "-i",
            "pipe:0",
            "-an",
            "-fps_mode",
            "passthrough",
            "-vf",
            &format!("scale={width}:{height}:flags=bicubic"),
            "-pix_fmt",
            "rgba",
            "-flush_packets",
            "1",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("无法启动 ffmpeg 解码器 ({}): {e}", ffmpeg_path.display()))?;
        let stdin = child.stdin.take();
        let Some(mut stdout) = child.stdout.take() else {
            return Err("ffmpeg 未提供 stdout 输出管道".to_owned());
        };
        if let Some(mut stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut err_buf = vec![0u8; 4096];
                while let Ok(n) = stderr.read(&mut err_buf).await {
                    if n == 0 {
                        break;
                    }
                    let msg = String::from_utf8_lossy(&err_buf[..n]);
                    tracing::warn!("ffmpeg stderr: {}", msg.trim());
                }
            });
        }

        let frame_bytes = width.saturating_mul(height).saturating_mul(4);
        tokio::spawn(async move {
            let mut buf = vec![0u8; frame_bytes];
            let mut frame_count: u64 = 0;
            while stdout.read_exact(&mut buf).await.is_ok() {
                frame_count += 1;
                if frame_count <= 5 || frame_count.is_multiple_of(30) {
                    tracing::info!("ffmpeg decoded frame #{frame_count} ({width}x{height})");
                }
                let rgba = std::mem::replace(&mut buf, vec![0u8; frame_bytes]);
                on_frame(Arc::new(RgbaFrame {
                    width,
                    height,
                    rgba,
                }));
            }
            tracing::warn!("ffmpeg stdout closed after {frame_count} frame(s)");
        });

        Ok(Self { child, stdin })
    }

    /// Push raw Annex-B NAL unit bytes into `ffmpeg`.
    pub async fn push(&mut self, data: &[u8]) -> Result<(), String> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err("ffmpeg 输入管道已关闭".to_owned());
        };
        stdin
            .write_all(data)
            .await
            .map_err(|e| format!("写入 ffmpeg 解码流失败: {e}"))
    }

    /// Terminate the decoder process gracefully.
    pub async fn shutdown(mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill().await;
    }
}
