use std::{
    sync::{Arc, Mutex, atomic::Ordering},
    time::Duration,
};

use eframe::egui;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use winadb_adb::AdbTransport;
use winadb_domain::{DeviceTarget, MirrorInput};
use winadb_scrcpy::decoder::VideoDecoder;
use winadb_scrcpy::launch::LaunchedSession;
use winadb_scrcpy::session::{self, SessionError};
use winadb_scrcpy::{ScrcpySessionPlan, control as scrcpy_control};

use super::{
    Backend, CONTROL_QUEUE, Event, FrameSlot, InternalMsg, MirrorSession, SHUTTING_DOWN, emit,
    format_error,
};

impl Backend {
    pub(super) fn cancel_mirror_launch(&mut self) {
        self.mirror_launch_seq = self.mirror_launch_seq.wrapping_add(1);
        if let Some(cancel) = self.mirror_launch_cancel.take() {
            cancel.cancel();
        }
    }

    pub(super) fn start_mirror(&mut self, max_size: Option<u32>, bit_rate: u32) {
        self.mirror_prefs = (max_size, bit_rate);
        let Some(target) = self.require_online() else {
            return;
        };

        if winadb_ios::is_ios_serial(target.serial.as_str()) {
            self.cancel_mirror_launch();
            self.start_ios_mirror(target, max_size);
            return;
        }

        self.cancel_mirror_launch();
        self.stop_mirror_nonblocking();

        let epoch = self.selection_epoch.load(Ordering::SeqCst);
        let launch_id = self.mirror_launch_seq;
        let cancel = CancellationToken::new();
        self.mirror_launch_cancel = Some(cancel.clone());

        let mut plan = ScrcpySessionPlan::new(target.serial.clone());
        plan.max_size = max_size;
        plan.video_bit_rate = bit_rate;
        plan.enable_control = true;
        plan.enable_audio = false;

        let adb = self.transport.executable().to_path_buf();
        let tx = self.internal_tx.clone();
        self.emit_now(Event::Status(format!(
            "正在连接 {} 投屏流…",
            target.serial.as_str()
        )));

        tokio::spawn(async move {
            let result = tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                res = winadb_scrcpy::launch::launch_cached_baseline(&adb, &plan) => res,
            };
            let _ = tx.send(InternalMsg::MirrorLaunched {
                epoch,
                launch_id,
                target,
                result,
            });
        });
    }

    pub(super) fn attach_mirror(&mut self, target: DeviceTarget, session: LaunchedSession) {
        let Some(control_stream) = session.control else {
            self.emit_now(Event::MirrorFailed("控制通道未建立".to_owned()));
            return;
        };
        let _ = control_stream.set_nodelay(true);
        let cancellation = CancellationToken::new();
        let (control_tx, control_rx) = mpsc::channel(CONTROL_QUEUE);
        let width = session.video_metadata.width;
        let height = session.video_metadata.height;
        spawn_control(
            control_stream,
            width,
            height,
            cancellation.clone(),
            control_rx,
            self.events.clone(),
            self.context.clone(),
        );
        spawn_video(
            session.video,
            cancellation.clone(),
            Arc::clone(&self.frames),
            control_tx.clone(),
            self.events.clone(),
            self.context.clone(),
        );
        self.mirror = Some(MirrorSession {
            cancellation,
            control: control_tx,
            forwarded_port: session.forwarded_port,
            serial: target.serial,
        });
        self.emit_now(Event::MirrorStarted { width, height });
        info!("mirror started {width}x{height}");
    }

    pub(super) fn stop_mirror_nonblocking(&mut self) {
        self.stop_ios_mirror_nonblocking();
        let Some(session) = self.mirror.take() else {
            return;
        };
        session.cancellation.cancel();
        if let Ok(mut slot) = self.frames.lock() {
            slot.frame = None;
        }
        let transport = Arc::clone(&self.transport);
        tokio::spawn(async move {
            let _ = transport
                .remove_forward(&session.serial, session.forwarded_port)
                .await;
        });
        self.emit_now(Event::MirrorStopped);
    }

    pub(super) async fn stop_mirror_on_shutdown(&mut self) {
        self.stop_ios_mirror_nonblocking();
        let Some(session) = self.mirror.take() else {
            return;
        };
        session.cancellation.cancel();
        let _ = tokio::time::timeout(
            Duration::from_millis(800),
            self.transport
                .remove_forward(&session.serial, session.forwarded_port),
        )
        .await;
    }

    pub(super) fn send_mirror_input(&self, input: MirrorInput) {
        if self.send_ios_mirror_input(input.clone()) {
            return;
        }
        let Some(session) = &self.mirror else { return };
        if let Err(error) = session.control.try_send(input) {
            warn!("mirror input dropped: {error}");
        }
    }
}

fn spawn_control(
    stream: tokio::net::TcpStream,
    width: u32,
    height: u32,
    cancellation: CancellationToken,
    mut input_rx: mpsc::Receiver<MirrorInput>,
    events: mpsc::Sender<Event>,
    context: egui::Context,
) {
    tokio::spawn(async move {
        let screen = (
            u16::try_from(width).unwrap_or(u16::MAX),
            u16::try_from(height).unwrap_or(u16::MAX),
        );
        let mut writer = scrcpy_control::ControlMessageWriter::from_socket(stream);
        emit(&events, &context, Event::ControlReady).await;
        let _ = writer
            .send(scrcpy_control::control_message(
                &MirrorInput::ResetVideo,
                screen,
            ))
            .await;
        loop {
            let input = tokio::select! {
                biased;
                () = cancellation.cancelled() => return,
                input = input_rx.recv() => match input {
                    Some(input) => input,
                    None => return,
                },
            };
            if let Err(error) = writer
                .send(scrcpy_control::control_message(&input, screen))
                .await
            {
                emit(&events, &context, Event::Error(format_error(&error))).await;
                return;
            }
        }
    });
}

fn spawn_video(
    mut video: tokio::net::TcpStream,
    cancellation: CancellationToken,
    frames: Arc<Mutex<FrameSlot>>,
    control: mpsc::Sender<MirrorInput>,
    events: mpsc::Sender<Event>,
    context: egui::Context,
) {
    tokio::spawn(async move {
        let mut decoder = match VideoDecoder::new() {
            Ok(decoder) => decoder,
            Err(error) => {
                emit(&events, &context, Event::MirrorFailed(error.to_string())).await;
                return;
            }
        };
        let result = session::demux_packets(
            &mut video,
            &mut decoder,
            &cancellation,
            &mut |_header, _payload, frame| {
                if let Some(frame) = frame
                    && let Ok(mut slot) = frames.lock()
                {
                    slot.decoded = slot.decoded.saturating_add(1);
                    slot.frame = Some(Arc::new(frame));
                    if !SHUTTING_DOWN.load(Ordering::Relaxed) {
                        context.request_repaint();
                    }
                }
            },
            &mut || {
                let _ = control.try_send(MirrorInput::ResetVideo);
            },
        )
        .await;
        match result {
            Ok(_) | Err(SessionError::Cancelled) => {
                emit(&events, &context, Event::MirrorStopped).await;
            }
            Err(error) => {
                emit(&events, &context, Event::MirrorFailed(error.to_string())).await;
            }
        }
    });
}
