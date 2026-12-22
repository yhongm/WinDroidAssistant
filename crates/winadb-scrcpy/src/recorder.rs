//! 把镜像的 H.264 基本流写成 MP4。
//!
//! scrcpy 的 PTS 是微秒，所以 MP4 timescale 取 1_000_000，样本时长就是 PTS 差。
//! 录到一半改参数集（例如旋转）会被忽略，文件保持开录时的 SPS/PPS。

use std::fs::File;
use std::path::{Path, PathBuf};

use mp4::Mp4Writer;

use crate::decoder::{annex_b_units, nal_payload};

const TIMESCALE: u32 = 1_000_000;
const SINGLE_SAMPLE_DURATION: u32 = 33_333;
const SPS_NAL: u8 = 7;
const PPS_NAL: u8 = 8;
const TRACK_ID: u32 = 1;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecorderOutcome {
    Written(u64),
    Empty,
    Failed(String),
}

struct HeldSample {
    start_time: u64,
    is_sync: bool,
    bytes: Vec<u8>,
}

enum RecordPhase {
    Waiting,
    Live,
    Broken(String),
    Closed,
}

pub struct VideoRecorder {
    path: PathBuf,
    width: u32,
    height: u32,
    writer: Option<Mp4Writer<File>>,
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
    origin_pts: Option<u64>,
    held: Option<HeldSample>,
    last_span: Option<u64>,
    samples: u64,
    phase: RecordPhase,
}

impl VideoRecorder {
    pub fn new(path: PathBuf, width: u32, height: u32) -> Self {
        Self {
            path,
            width,
            height,
            writer: None,
            sps: None,
            pps: None,
            origin_pts: None,
            held: None,
            last_span: None,
            samples: 0,
            phase: RecordPhase::Waiting,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 配置包只刷新参数集；样本从第一张带齐 SPS/PPS 的关键帧开始。
    pub fn feed(&mut self, config: bool, key_frame: bool, pts: u64, payload: &[u8]) {
        if matches!(self.phase, RecordPhase::Broken(_) | RecordPhase::Closed) {
            return;
        }
        self.harvest_parameter_sets(payload);
        if matches!(self.phase, RecordPhase::Waiting) {
            if !key_frame || self.sps.is_none() || self.pps.is_none() {
                return;
            }
            if let Err(error) = self.open_file(pts) {
                self.phase = RecordPhase::Broken(error);
                return;
            }
            self.phase = RecordPhase::Live;
        }
        if config {
            return;
        }
        self.queue_sample(key_frame, pts, payload);
    }

    pub fn finish(&mut self) -> RecorderOutcome {
        if let RecordPhase::Broken(reason) = &self.phase {
            let reason = reason.clone();
            self.phase = RecordPhase::Closed;
            self.writer.take();
            return RecorderOutcome::Failed(reason);
        }
        if matches!(self.phase, RecordPhase::Waiting) {
            self.phase = RecordPhase::Closed;
            return RecorderOutcome::Empty;
        }
        let duration = self
            .last_span
            .map_or(SINGLE_SAMPLE_DURATION, clamp_duration);
        if let Some(held) = self.held.take() {
            self.commit_sample(held, duration);
        }
        if let RecordPhase::Broken(reason) = &self.phase {
            let reason = reason.clone();
            self.phase = RecordPhase::Closed;
            self.writer.take();
            return RecorderOutcome::Failed(reason);
        }
        let samples = self.samples;
        self.phase = RecordPhase::Closed;
        match self.writer.as_mut() {
            Some(writer) => match writer.write_end() {
                Ok(()) => {
                    self.writer.take();
                    RecorderOutcome::Written(samples)
                }
                Err(error) => RecorderOutcome::Failed(error.to_string()),
            },
            None => RecorderOutcome::Empty,
        }
    }

    fn harvest_parameter_sets(&mut self, payload: &[u8]) {
        for unit in annex_b_units(payload) {
            let body = nal_payload(unit);
            match nal_kind(body) {
                Some(SPS_NAL) => self.sps = Some(body.to_vec()),
                Some(PPS_NAL) => self.pps = Some(body.to_vec()),
                _ => {}
            }
        }
    }

    fn queue_sample(&mut self, key_frame: bool, pts: u64, payload: &[u8]) {
        let bytes = annex_b_to_avcc(payload);
        let origin = self.origin_pts.unwrap_or(pts);
        let start_time = pts.saturating_sub(origin);
        if let Some(previous) = self.held.take() {
            let span = start_time.saturating_sub(previous.start_time).max(1);
            self.last_span = Some(span);
            self.commit_sample(previous, clamp_duration(span));
        }
        self.held = Some(HeldSample {
            start_time,
            is_sync: key_frame,
            bytes,
        });
    }

    fn open_file(&mut self, first_pts: u64) -> Result<(), String> {
        let file = File::create(&self.path).map_err(|error| error.to_string())?;
        let config = mp4::Mp4Config {
            major_brand: mp4::FourCC::from(*b"isom"),
            minor_version: 0,
            compatible_brands: vec![
                mp4::FourCC::from(*b"isom"),
                mp4::FourCC::from(*b"iso2"),
                mp4::FourCC::from(*b"avc1"),
                mp4::FourCC::from(*b"mp41"),
            ],
            timescale: TIMESCALE,
        };
        let mut writer =
            Mp4Writer::write_start(file, &config).map_err(|error| error.to_string())?;
        // 不能用 `TrackConfig::from(AvcConfig)`：它把 timescale 写死成毫秒。
        writer
            .add_track(&mp4::TrackConfig {
                track_type: mp4::TrackType::Video,
                timescale: TIMESCALE,
                language: String::from("und"),
                media_conf: mp4::MediaConfig::AvcConfig(mp4::AvcConfig {
                    width: u16::try_from(self.width).unwrap_or(u16::MAX),
                    height: u16::try_from(self.height).unwrap_or(u16::MAX),
                    seq_param_set: self.sps.clone().expect("sps harvested before open"),
                    pic_param_set: self.pps.clone().expect("pps harvested before open"),
                }),
            })
            .map_err(|error| error.to_string())?;
        self.origin_pts = Some(first_pts);
        self.writer = Some(writer);
        Ok(())
    }

    fn commit_sample(&mut self, sample: HeldSample, duration: u32) {
        let Some(writer) = self.writer.as_mut() else {
            return;
        };
        let mp4_sample = mp4::Mp4Sample {
            start_time: sample.start_time,
            duration,
            rendering_offset: 0,
            is_sync: sample.is_sync,
            bytes: mp4::Bytes::from(sample.bytes),
        };
        match writer.write_sample(TRACK_ID, &mp4_sample) {
            Ok(()) => self.samples = self.samples.saturating_add(1),
            Err(error) => {
                if !matches!(self.phase, RecordPhase::Broken(_)) {
                    self.phase = RecordPhase::Broken(error.to_string());
                }
            }
        }
    }
}

impl Drop for VideoRecorder {
    fn drop(&mut self) {
        // 没 finish 就丢掉会留下没有 moov 的半成品，关掉句柄后删掉。
        self.writer.take();
        if !matches!(self.phase, RecordPhase::Closed) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn nal_kind(unit: &[u8]) -> Option<u8> {
    unit.first().map(|header| header & 0x1F)
}

fn annex_b_to_avcc(payload: &[u8]) -> Vec<u8> {
    let mut sample = Vec::with_capacity(payload.len().saturating_add(16));
    for unit in annex_b_units(payload) {
        let body = nal_payload(unit);
        let len = u32::try_from(body.len()).unwrap_or(u32::MAX);
        sample.extend_from_slice(&len.to_be_bytes());
        sample.extend_from_slice(body);
    }
    sample
}

fn clamp_duration(delta: u64) -> u32 {
    u32::try_from(delta).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use openh264::encoder::Encoder;
    use openh264::formats::{RgbSliceU8, YUVBuffer};

    fn encoded_frame(red: u8) -> Vec<u8> {
        const WIDTH: usize = 64;
        const HEIGHT: usize = 64;
        let rgb = vec![red; WIDTH * HEIGHT * 3];
        let yuv = YUVBuffer::from_rgb_source(RgbSliceU8::new(&rgb, (WIDTH, HEIGHT)));
        let mut encoder = Encoder::new().expect("encoder");
        encoder.encode(&yuv).expect("encode").to_vec()
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "winadb-recorder-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn records_key_and_delta_frames_into_a_readable_mp4() {
        let dir = temp_dir("valid");
        let path = dir.join("out.mp4");
        let key = encoded_frame(10);
        let delta = encoded_frame(200);
        let mut recorder = VideoRecorder::new(path.clone(), 64, 64);
        recorder.feed(false, true, 1_000, &key);
        recorder.feed(false, false, 61_000, &delta);
        recorder.feed(false, false, 91_000, &delta);
        assert_eq!(recorder.finish(), RecorderOutcome::Written(3));
        assert!(path.exists());

        let file = std::fs::File::open(&path).expect("open");
        let size = file.metadata().expect("meta").len();
        let reader = mp4::Mp4Reader::read_header(file, size).expect("readable mp4");
        assert_eq!(reader.tracks().len(), 1);
        let track = reader.tracks().values().next().expect("track");
        assert_eq!(track.sample_count(), 3);
        assert_eq!(track.duration(), std::time::Duration::from_micros(120_000));
        drop(reader);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drops_packets_before_the_first_key_frame() {
        let dir = temp_dir("wait-keyframe");
        let path = dir.join("out.mp4");
        let key = encoded_frame(30);
        let mut recorder = VideoRecorder::new(path.clone(), 64, 64);
        recorder.feed(true, false, 0, &key);
        recorder.feed(false, false, 20_000, &key);
        recorder.feed(false, true, 40_000, &key);
        recorder.feed(false, false, 80_000, &key);
        assert_eq!(recorder.finish(), RecorderOutcome::Written(2));
        let file = std::fs::File::open(&path).expect("open");
        let size = file.metadata().expect("meta").len();
        let reader = mp4::Mp4Reader::read_header(file, size).expect("readable mp4");
        assert_eq!(
            reader
                .tracks()
                .values()
                .next()
                .expect("track")
                .sample_count(),
            2
        );
        drop(reader);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stopping_before_any_key_frame_reports_empty() {
        let dir = temp_dir("empty");
        let path = dir.join("out.mp4");
        let mut recorder = VideoRecorder::new(path.clone(), 64, 64);
        assert_eq!(recorder.finish(), RecorderOutcome::Empty);
        assert!(!path.exists(), "no file should be created without samples");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_recorder_dropped_without_finish_removes_its_file() {
        let dir = temp_dir("abandoned");
        let path = dir.join("out.mp4");
        let key = encoded_frame(5);
        let mut recorder = VideoRecorder::new(path.clone(), 64, 64);
        recorder.feed(false, true, 0, &key);
        drop(recorder);
        assert!(!path.exists(), "abandoned recordings must not leave debris");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_only_feed_does_not_create_a_file() {
        let dir = temp_dir("config-only");
        let path = dir.join("out.mp4");
        let key = encoded_frame(8);
        let mut recorder = VideoRecorder::new(path.clone(), 64, 64);
        recorder.feed(true, false, 0, &key);
        assert_eq!(recorder.finish(), RecorderOutcome::Empty);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
