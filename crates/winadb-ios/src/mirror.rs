//! CoreDevice tunnel, DisplayServices media streaming, and Indigo HID session.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use idevice::core_device_proxy::CoreDeviceProxy;
use idevice::provider::UsbmuxdProvider;
use idevice::rsd::RsdHandshake;
use idevice::services::core_device::display_stream::{
    CallInfoBlob, DisplayServiceClient, HevcDepacketizer, ReportBlock, RtpPacket, SenderReport,
    build_keyframe_request, build_liveness, build_screen_audio_offer, build_screen_video_offer,
    build_start_audio_parameters, build_start_video_parameters, is_rtcp,
};
use idevice::services::core_device::hid::{
    ButtonState, DigitizerEdge, DigitizerEventType, DigitizerTarget, IndigoHidClient,
    KeyboardUsage, MainKeyboardService, TOUCHSCREEN_STATE_CONTACT, TOUCHSCREEN_STATE_RELEASE,
    UniversalHidServiceClient,
};
use idevice::usbmuxd::{UsbmuxdAddr, UsbmuxdConnection};
use idevice::IdeviceService;
use idevice::RsdService;
use thiserror::Error;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use uuid::Uuid;
use winadb_domain::MirrorInput;
use winadb_scrcpy::decoder::RgbaFrame;

use crate::control::{IosHidAction, IosTouchPhase, ascii_to_hid_usage, map_mirror_input};
use crate::decoder::{FfmpegVideoDecoder, VideoCodec};
use crate::discovery::raw_udid;
use crate::environment::locate_ffmpeg;

const DISPLAY_SERVICE_NAME: &str = "com.apple.coredevice.displayservice";
const HID_SERVICE_NAME: &str = "com.apple.coredevice.hid.indigo";
const UNIVERSAL_HID_SERVICE_NAME: &str = "com.apple.coredevice.hid.universalhidservice";
// Native iPhone 15 display dimensions (aspect ratio 1179:2556).
const NATIVE_IOS_WIDTH: u32 = 1179;
const NATIVE_IOS_HEIGHT: u32 = 2556;
const DEFAULT_IOS_WIDTH: u32 = 886;
const DEFAULT_IOS_HEIGHT: u32 = 1920;
const DEFAULT_RTP_PORT: u16 = 45_678;
const DEFAULT_AUDIO_PORT: u16 = 45_676;

#[derive(Clone, Debug)]
pub struct IosMirrorConfig {
    pub serial: String,
    pub width: u32,
    pub height: u32,
    pub ffmpeg_path: Option<PathBuf>,
}

impl IosMirrorConfig {
    #[must_use]
    pub fn new(serial: String) -> Self {
        Self {
            serial,
            width: DEFAULT_IOS_WIDTH,
            height: DEFAULT_IOS_HEIGHT,
            ffmpeg_path: None,
        }
    }

    /// Build a crisp decode config respecting the UI's `max_size` setting.
    ///
    /// - `None` ("原生" / Native) decodes at full `1179x2556` without scaling.
    /// - `Some(max_h)` scales proportionally to even dimensions.
    #[must_use]
    pub fn with_max_size(serial: String, max_size: Option<u32>) -> Self {
        let (width, height) = match max_size {
            None => (NATIVE_IOS_WIDTH, NATIVE_IOS_HEIGHT),
            Some(max_h) => {
                let target_h = max_h.clamp(540, NATIVE_IOS_HEIGHT);
                let target_w = ((u64::from(target_h) * u64::from(NATIVE_IOS_WIDTH))
                    / u64::from(NATIVE_IOS_HEIGHT)) as u32;
                // Keep both dimensions even for yuv/rgba scaling.
                ((target_w / 2) * 2, (target_h / 2) * 2)
            }
        };
        Self {
            serial,
            width,
            height,
            ffmpeg_path: None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum IosMirrorEvent {
    Status(String),
    Started { width: u32, height: u32 },
    ControlReady,
    Stopped,
    Failed(String),
}

#[derive(Debug, Error)]
pub enum IosMirrorError {
    #[error("{}", crate::environment::usbmuxd_error_message())]
    UsbmuxdUnavailable,
    #[error("未找到 iOS 设备: {0}")]
    DeviceNotFound(String),
    #[error("设备尚未信任此电脑或未配对，请在 iPhone 上点击「信任」并输入锁屏密码")]
    NotPaired,
    #[error("无法建立 CoreDevice 隧道（请确认 iOS ≥ 17 且已在「设置 → 隐私与安全性 → 开发者模式」中开启）: {0}")]
    TunnelFailed(String),
    #[error("未检测到 ffmpeg，无法解码 iPhone 投屏视频流")]
    FfmpegMissing,
    #[error("iOS 投屏会话错误: {0}")]
    Other(String),
}

/// Start an iOS mirroring + HID control session on the current Tokio runtime.
///
/// Mirrors the `zenlink-apple` pipeline:
/// `usbmuxd` -> `CoreDeviceProxy` -> software `jktcp` tunnel -> `RsdHandshake`
/// -> `DisplayServiceClient` (RTP/HEVC) + `IndigoHidClient` (touch/keys/buttons).
pub async fn start_ios_mirror<F, E>(
    config: IosMirrorConfig,
    cancel: CancellationToken,
    input_rx: mpsc::Receiver<MirrorInput>,
    mut on_frame: F,
    mut on_event: E,
) where
    F: FnMut(Arc<RgbaFrame>) + Send + 'static,
    E: FnMut(IosMirrorEvent) + Send + 'static,
{
    let got_first_frame = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let got_first_frame_cb = Arc::clone(&got_first_frame);
    let last_frame_ms = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let last_frame_ms_cb = Arc::clone(&last_frame_ms);
    let wrapped_on_frame = move |frame: Arc<RgbaFrame>| {
        got_first_frame_cb.store(true, std::sync::atomic::Ordering::Relaxed);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        last_frame_ms_cb.store(now_ms, std::sync::atomic::Ordering::Relaxed);
        on_frame(frame);
    };
    let udid = raw_udid(&config.serial).to_owned();
    let Some(ffmpeg_path) = config.ffmpeg_path.clone().or_else(locate_ffmpeg) else {
        on_event(IosMirrorEvent::Failed(
            IosMirrorError::FfmpegMissing.to_string(),
        ));
        return;
    };

    on_event(IosMirrorEvent::Status(format!(
        "正在连接 iOS 设备 {udid}…"
    )));

    // Prefer USB CoreDeviceProxy (lowest latency); if the device is unplugged,
    // automatically fall back to wireless RemotePairing TLS-PSK tunnel (bypassing usbmuxd).
    let (mut handle, tunnel_info) = match try_usb_tunnel(&udid, &mut on_event).await {
        Ok(pair) => pair,
        Err(usb_err) => {
            on_event(IosMirrorEvent::Status(
                "未走 USB，正在尝试无线 RemotePairing (TLS-PSK) 隧道…".to_owned(),
            ));
            match crate::remote_pairing::open_remote_tunnel(&udid).await {
                Ok(pair) => pair,
                Err(wifi_err) => {
                    on_event(IosMirrorEvent::Failed(format!(
                        "{usb_err}\n无线回退失败: {wifi_err}"
                    )));
                    return;
                }
            }
        }
    };

    let client_ip = tunnel_info.client_address.clone();
    let server_ip = tunnel_info.server_address.clone();
    let rsd_port = tunnel_info.server_rsd_port;

    let rsd_addr = match server_ip.parse() {
        Ok(ip) => std::net::SocketAddr::new(ip, rsd_port),
        Err(e) => {
            on_event(IosMirrorEvent::Failed(
                IosMirrorError::TunnelFailed(format!("无效隧道 IP {server_ip}: {e}")).to_string(),
            ));
            return;
        }
    };

    let rsd_stream = match handle.connect(rsd_addr.port()).await {
        Ok(s) => s,
        Err(e) => {
            on_event(IosMirrorEvent::Failed(
                IosMirrorError::TunnelFailed(format!("连接 RSD 端口 {rsd_port} 失败: {e}"))
                    .to_string(),
            ));
            return;
        }
    };

    let handshake = match RsdHandshake::new(rsd_stream).await {
        Ok(h) => h,
        Err(e) => {
            on_event(IosMirrorEvent::Failed(
                IosMirrorError::TunnelFailed(format!("RSD 握手失败: {e}")).to_string(),
            ));
            return;
        }
    };

    let Some(display_svc) = handshake.services.get(DISPLAY_SERVICE_NAME) else {
        on_event(IosMirrorEvent::Failed(
            "设备未暴露 com.apple.coredevice.displayservice（请确认已开启开发者模式且 iOS 版本支持 CoreDevice 投屏）"
                .to_owned(),
        ));
        return;
    };

    let display_stream = match handle.connect(display_svc.port).await {
        Ok(s) => s,
        Err(e) => {
            on_event(IosMirrorEvent::Failed(format!(
                "连接 DisplayService 失败: {e}"
            )));
            return;
        }
    };

    let mut display_client = match DisplayServiceClient::from_stream(Box::new(display_stream)).await
    {
        Ok(c) => c,
        Err(e) => {
            on_event(IosMirrorEvent::Failed(format!(
                "初始化 DisplayServiceClient 失败: {e}"
            )));
            return;
        }
    };

    let rtp_sock = match handle.bind_udp(DEFAULT_RTP_PORT).await {
        Ok(s) => s,
        Err(e) => {
            on_event(IosMirrorEvent::Failed(format!(
                "在 jktcp 隧道内绑定 UDP 端口 {DEFAULT_RTP_PORT} 失败: {e}"
            )));
            return;
        }
    };
    let _audio_sock = handle.bind_udp(DEFAULT_AUDIO_PORT).await.ok();

    let session_id = Uuid::new_v4();
    let video_call_id = session_id.to_string().to_uppercase();
    let audio_call_id = Uuid::new_v4().to_string().to_uppercase();
    let ssrc = (session_id.as_u128() & 0xFFFF_FFFF) as u32;
    let call_info = CallInfoBlob::default();

    // Device Hub starts an audio screen-sharing stream before video so the
    // device negotiator establishes screen-video rules.
    if let Ok(audio_offer) = build_screen_audio_offer(&audio_call_id, &call_info) {
        let audio_params = build_start_audio_parameters(
            &client_ip,
            DEFAULT_AUDIO_PORT,
            &server_ip,
            DEFAULT_AUDIO_PORT,
            audio_offer,
            0,
            session_id,
        );
        match display_client.start_media_stream(audio_params).await {
            Ok(_) => info!("iOS audio screen-sharing session started"),
            Err(e) => warn!("iOS audio screen-sharing pre-negotiation failed: {e}"),
        }
    }

    let offer = match build_screen_video_offer(&video_call_id, &call_info, ssrc) {
        Ok(bytes) => bytes,
        Err(e) => {
            on_event(IosMirrorEvent::Failed(format!(
                "构造视频协商 Offer 失败: {e}"
            )));
            return;
        }
    };

    let params = build_start_video_parameters(
        &client_ip,
        DEFAULT_RTP_PORT,
        &server_ip,
        DEFAULT_RTP_PORT,
        offer,
        0,
        1,
        session_id,
    );

    let mut decoder = match FfmpegVideoDecoder::spawn(
        &ffmpeg_path,
        VideoCodec::Hevc,
        config.width as usize,
        config.height as usize,
        wrapped_on_frame,
    ) {
        Ok(d) => d,
        Err(e) => {
            on_event(IosMirrorEvent::Failed(e));
            return;
        }
    };

    let start_resp = match display_client.start_media_stream(params).await {
        Ok(resp) => resp,
        Err(e) => {
            decoder.shutdown().await;
            on_event(IosMirrorEvent::Failed(format!(
                "启动 iOS 视频流失败: {e}"
            )));
            return;
        }
    };

    let peer_rtp_port = start_resp
        .as_dictionary()
        .and_then(|d| d.get("senderPort"))
        .and_then(|v| v.as_unsigned_integer())
        .and_then(|p| u16::try_from(p).ok())
        .unwrap_or(DEFAULT_RTP_PORT);
    info!(
        "iOS display stream started ({}x{}, local_udp={}, peer_udp={})",
        config.width, config.height, DEFAULT_RTP_PORT, peer_rtp_port
    );

    on_event(IosMirrorEvent::Started {
        width: config.width,
        height: config.height,
    });

    let hid_services: Vec<_> = handshake
        .services
        .keys()
        .filter(|k| k.contains("hid") || k.contains("input"))
        .cloned()
        .collect();
    info!("iOS advertised HID/input RSD services: {:?}", hid_services);

    // Connect UniversalHidServiceClient (real mainTouchscreen 0..=65535 reports).
    let (universal_hid, main_keyboard) =
        if let Some(uhid_svc) = handshake.services.get(UNIVERSAL_HID_SERVICE_NAME) {
            match handle.connect(uhid_svc.port).await {
                Ok(s) => match UniversalHidServiceClient::from_stream(Box::new(s)).await {
                    Ok(mut c) => {
                        match c.list_connected_services().await {
                            Ok(svcs) => {
                                info!("UniversalHID connected services ({}): {:?}", svcs.len(), svcs);
                            }
                            Err(e) => warn!("UniversalHID list_connected_services failed: {e}"),
                        }
                        let kb = match c.create_main_keyboard().await {
                            Ok(kb) => {
                                info!("UniversalHID mainKeyboard ready for Cmd+H Home shortcut");
                                Some(kb)
                            }
                            Err(e) => {
                                warn!("UniversalHID create_main_keyboard failed: {e:?}");
                                None
                            }
                        };
                        info!("UniversalHidServiceClient ready on port {}", uhid_svc.port);
                        (Some(c), kb)
                    }
                    Err(e) => {
                        warn!("UniversalHidServiceClient init failed: {e}");
                        (None, None)
                    }
                },
                Err(e) => {
                    warn!("connect UniversalHID service failed: {e}");
                    (None, None)
                }
            }
        } else {
            warn!("device did not advertise {UNIVERSAL_HID_SERVICE_NAME}");
            (None, None)
        };

    // Connect IndigoHidClient for hardware buttons and keyboard events (and fallback touch).
    let hid_client = if let Some(hid_svc) = handshake.services.get(HID_SERVICE_NAME) {
        match handle.connect(hid_svc.port).await {
            Ok(s) => match IndigoHidClient::from_stream(Box::new(s)).await {
                Ok(c) => {
                    info!("IndigoHidClient ready on port {}", hid_svc.port);
                    Some(c)
                }
                Err(e) => {
                    warn!("IndigoHidClient init failed: {e}");
                    None
                }
            },
            Err(e) => {
                warn!("connect HID service failed: {e}");
                None
            }
        }
    } else {
        warn!("device did not advertise {HID_SERVICE_NAME}");
        None
    };

    if universal_hid.is_some() || hid_client.is_some() {
        on_event(IosMirrorEvent::ControlReady);
    }

    // Run HID dispatch on a dedicated background task so rapid mouse swipes/scrolls
    // or multi-step gestures never starve `rtp_sock.recv()` / RTCP keepalives over Wi-Fi.
    let hid_cancel = cancel.clone();
    let hid_width = config.width;
    let hid_height = config.height;
    let hid_task = tokio::spawn(async move {
        let mut universal_hid = universal_hid;
        let mut main_keyboard = main_keyboard;
        let mut hid_client = hid_client;
        let mut input_rx = input_rx;
        loop {
            let first = tokio::select! {
                () = hid_cancel.cancelled() => break,
                item = input_rx.recv() => match item {
                    Some(i) => i,
                    None => break,
                },
            };
            // Coalesce consecutive Touch Move events so bursts don't queue stale XPC round-trips.
            let mut action = map_mirror_input(&first, hid_width, hid_height);
            if matches!(
                action,
                Some(IosHidAction::Touch {
                    phase: IosTouchPhase::Move,
                    ..
                })
            ) {
                while let Ok(next) = input_rx.try_recv() {
                    if let Some(next_act) = map_mirror_input(&next, hid_width, hid_height) {
                        if matches!(
                            next_act,
                            IosHidAction::Touch {
                                phase: IosTouchPhase::Move,
                                ..
                            }
                        ) {
                            action = Some(next_act);
                        } else {
                            if let Some(a) = action.take()
                                && let Err(e) = dispatch_hid_action(
                                    universal_hid.as_mut(),
                                    main_keyboard.as_mut(),
                                    hid_client.as_mut(),
                                    a,
                                    hid_width,
                                    hid_height,
                                )
                                .await
                            {
                                warn!("HID dispatch error: {e}");
                            }
                            action = Some(next_act);
                            break;
                        }
                    }
                }
            }
            if let Some(a) = action
                && let Err(e) = dispatch_hid_action(
                    universal_hid.as_mut(),
                    main_keyboard.as_mut(),
                    hid_client.as_mut(),
                    a,
                    hid_width,
                    hid_height,
                )
                .await
            {
                warn!("HID dispatch error: {e}");
            }
        }
    });

    let mut depacketizer = HevcDepacketizer::new();
    let mut rtp_packets: u64 = 0;
    let mut rtcp_packets: u64 = 0;
    let mut hevc_bytes: u64 = 0;
    let mut device_ssrc: u32 = 0;
    let mut highest_seq: u32 = 0;
    let mut fir_seq: u8 = 0;
    let mut peer_port = peer_rtp_port;
    let mut last_lsr: u32 = 0;
    let cname = "WinDroidAssistant";
    let mut keepalive = tokio::time::interval(Duration::from_millis(750));
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    // Send an immediate RTCP liveness / keyframe request once we have the peer SSRC.
    let _ = &last_frame_ms;

    loop {
        tokio::select! {
            () = cancel.cancelled() => {
                info!("iOS mirror loop exiting: cancelled");
                break;
            }
            _ = keepalive.tick() => {
                if device_ssrc != 0 {
                    let rb = [ReportBlock {
                        source_ssrc: device_ssrc,
                        highest_seq,
                        lsr: last_lsr,
                        ..ReportBlock::default()
                    }];
                    let live = build_liveness(ssrc, cname, &rb);
                    let _ = rtp_sock.send_to(peer_port, live).await;
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    let prev_ms = last_frame_ms.load(std::sync::atomic::Ordering::Relaxed);
                    let stalled = now_ms.saturating_sub(prev_ms) > 1000;
                    if rtp_packets > 0
                        && (!got_first_frame.load(std::sync::atomic::Ordering::Relaxed) || stalled)
                    {
                        fir_seq = fir_seq.wrapping_add(1);
                        let kf = build_keyframe_request(ssrc, cname, device_ssrc, &rb, fir_seq);
                        let _ = rtp_sock.send_to(peer_port, kf).await;
                    }
                }
            }
            res = rtp_sock.recv() => {
                let dg = match res {
                    Ok(dg) => dg,
                    Err(e) => {
                        on_event(IosMirrorEvent::Failed(format!(
                            "jktcp 隧道 UDP 接收中断: {e}"
                        )));
                        break;
                    }
                };
                if dg.source_port != 0 {
                    peer_port = dg.source_port;
                }
                if is_rtcp(&dg.data) {
                    rtcp_packets += 1;
                    if let Some(sr) = SenderReport::parse_first(&dg.data) {
                        device_ssrc = sr.ssrc;
                        last_lsr = sr.ntp_middle;
                        let rb = [ReportBlock {
                            source_ssrc: device_ssrc,
                            highest_seq,
                            lsr: last_lsr,
                            ..ReportBlock::default()
                        }];
                        let live = build_liveness(ssrc, cname, &rb);
                        let _ = rtp_sock.send_to(peer_port, live).await;
                        if rtcp_packets == 1 {
                            info!("iOS RTCP SR received (ssrc={device_ssrc:#x}, port={peer_port})");
                            fir_seq = fir_seq.wrapping_add(1);
                            let kf = build_keyframe_request(ssrc, cname, device_ssrc, &rb, fir_seq);
                            let _ = rtp_sock.send_to(peer_port, kf).await;
                        }
                    }
                    continue;
                }
                if let Some(pkt) = RtpPacket::parse(&dg.data) {
                    rtp_packets += 1;
                    highest_seq = u32::from(pkt.sequence_number);
                    if rtp_packets == 1 {
                        info!(
                            "iOS first RTP packet received ({} bytes, pt={}, ssrc={:#x}, port={})",
                            dg.data.len(),
                            pkt.payload_type,
                            pkt.ssrc,
                            dg.source_port
                        );
                        device_ssrc = pkt.ssrc;
                        let rb = [ReportBlock {
                            source_ssrc: device_ssrc,
                            highest_seq,
                            lsr: last_lsr,
                            ..ReportBlock::default()
                        }];
                        fir_seq = fir_seq.wrapping_add(1);
                        let kf = build_keyframe_request(ssrc, cname, device_ssrc, &rb, fir_seq);
                        let _ = rtp_sock.send_to(peer_port, kf).await;
                    } else if rtp_packets.is_multiple_of(300) {
                        info!(
                            "iOS RTP progress: {rtp_packets} rtp, {rtcp_packets} rtcp, hevc_bytes={hevc_bytes}, has_ps={}",
                            depacketizer.has_parameter_sets()
                        );
                    }
                    depacketizer.push(pkt.sequence_number, pkt.timestamp, pkt.payload);
                    let chunk = depacketizer.take_output();
                    if !chunk.is_empty() {
                        hevc_bytes += chunk.len() as u64;
                        if let Err(e) = decoder.push(&chunk).await {
                            on_event(IosMirrorEvent::Failed(e));
                            break;
                        }
                    }
                }
            }
        }
    }

    let _ = tokio::time::timeout(
        Duration::from_millis(800),
        display_client.stop_media_stream(),
    )
    .await;
    hid_task.abort();
    decoder.shutdown().await;
    on_event(IosMirrorEvent::Stopped);
}

async fn try_usb_tunnel<E>(
    udid: &str,
    on_event: &mut E,
) -> Result<(idevice::tcp::handle::AdapterHandle, idevice::tunnel::TunnelInfo), String>
where
    E: FnMut(IosMirrorEvent),
{
    let mut mux = UsbmuxdConnection::default()
        .await
        .map_err(|_| IosMirrorError::UsbmuxdUnavailable.to_string())?;
    let dev = mux
        .get_device(udid)
        .await
        .map_err(|_| IosMirrorError::DeviceNotFound(udid.to_owned()).to_string())?;
    if mux.get_pair_record(udid).await.is_err() {
        return Err(IosMirrorError::NotPaired.to_string());
    }
    let provider = UsbmuxdProvider {
        addr: UsbmuxdAddr::default(),
        tag: 10,
        udid: dev.udid,
        device_id: dev.device_id,
        label: "WinDroidAssistant".to_owned(),
    };
    on_event(IosMirrorEvent::Status(
        "正在建立 USB CoreDevice 安全隧道…".to_owned(),
    ));
    let proxy = CoreDeviceProxy::connect(&provider)
        .await
        .map_err(|e| IosMirrorError::TunnelFailed(e.to_string()).to_string())?;
    let tunnel_info = proxy.tunnel_info().clone();
    let adapter = proxy
        .create_software_tunnel()
        .map_err(|e| IosMirrorError::TunnelFailed(e.to_string()).to_string())?;
    Ok((adapter.to_async_handle(), tunnel_info))
}

fn to_norm_u16(val: f64, max: u32) -> u16 {
    let denom = f64::from(max.max(1));
    ((val / denom) * f64::from(u16::MAX))
        .clamp(0.0, f64::from(u16::MAX))
        .round() as u16
}

async fn dispatch_hid_action<R: idevice::ReadWrite>(
    universal_hid: Option<&mut UniversalHidServiceClient<R>>,
    main_keyboard: Option<&mut MainKeyboardService>,
    indigo_hid: Option<&mut IndigoHidClient<R>>,
    action: IosHidAction,
    width: u32,
    height: u32,
) -> Result<(), idevice::IdeviceError> {
    match action {
        IosHidAction::Touch { x, y, phase } => {
            if let Some(uhid) = universal_hid {
                let state = match phase {
                    IosTouchPhase::Start | IosTouchPhase::Move => TOUCHSCREEN_STATE_CONTACT,
                    IosTouchPhase::End => TOUCHSCREEN_STATE_RELEASE,
                };
                let nx = to_norm_u16(x, width);
                let ny = to_norm_u16(y, height);
                uhid.send_touchscreen(state, nx, ny, None).await
            } else if let Some(hid) = indigo_hid {
                let event_type = match phase {
                    IosTouchPhase::Start => DigitizerEventType::Start,
                    IosTouchPhase::Move => DigitizerEventType::Position,
                    IosTouchPhase::End => DigitizerEventType::End,
                };
                hid.send_digitizer(
                    (x, y),
                    None,
                    event_type,
                    DigitizerEdge::None,
                    DigitizerTarget::MainScreen,
                )
                .await
            } else {
                Ok(())
            }
        }
        IosHidAction::SwipeScroll { x, y, dx, dy } => {
            if let Some(uhid) = universal_hid {
                let steps = 5u32;
                let nx1 = to_norm_u16(x, width);
                let ny1 = to_norm_u16(y, height);
                let nx2 = to_norm_u16(x + dx, width);
                let ny2 = to_norm_u16(y + dy, height);
                uhid.drag(nx1, ny1, nx2, ny2, steps, 12).await
            } else if let Some(hid) = indigo_hid {
                let steps = 5;
                hid.send_digitizer(
                    (x, y),
                    None,
                    DigitizerEventType::Start,
                    DigitizerEdge::None,
                    DigitizerTarget::MainScreen,
                )
                .await?;
                for i in 1..=steps {
                    let t = f64::from(i) / f64::from(steps);
                    hid.send_digitizer(
                        (x + dx * t, y + dy * t),
                        None,
                        DigitizerEventType::Position,
                        DigitizerEdge::None,
                        DigitizerTarget::MainScreen,
                    )
                    .await?;
                }
                hid.send_digitizer(
                    (x + dx, y + dy),
                    None,
                    DigitizerEventType::End,
                    DigitizerEdge::None,
                    DigitizerTarget::MainScreen,
                )
                .await
            } else {
                Ok(())
            }
        }
        IosHidAction::Button {
            usage_page,
            usage_code,
            pressed,
        } => {
            // On iOS 17–27, try IndigoHID Consumer AC Home (0x0C, 0x223) and Consumer Menu
            // (0x0C, 0x40), falling back to UniversalHID mainKeyboard Cmd+H if IndigoHID is absent.
            if usage_page == 0x0C && usage_code == 0x40 {
                if !pressed {
                    return Ok(());
                }
                if let Some(hid) = indigo_hid {
                    info!("iOS Home button -> IndigoHID AC Home (0x0C/0x223) + Menu (0x0C/0x40)");
                    let r1 = hid.send_button(0x0C, 0x223, ButtonState::Down).await;
                    let r2 = hid.send_button(0x0C, 0x223, ButtonState::Up).await;
                    let r3 = hid.send_button(0x0C, 0x40, ButtonState::Down).await;
                    let r4 = hid.send_button(0x0C, 0x40, ButtonState::Up).await;
                    info!("iOS Home button results: ac_down={r1:?} ac_up={r2:?} menu_down={r3:?} menu_up={r4:?}");
                    return Ok(());
                }
                if let (Some(uhid), Some(kb)) = (universal_hid, main_keyboard)
                    && let (Ok(gui), Ok(h_key)) = (KeyboardUsage::new(0xE3), KeyboardUsage::new(0x0B))
                {
                    info!("iOS Home button -> sending Cmd+H via UniversalHID mainKeyboard fallback");
                    let _ = uhid.set_main_keyboard_usages(kb, [gui, h_key]).await;
                    tokio::time::sleep(Duration::from_millis(35)).await;
                    let _ = uhid.set_main_keyboard_usages(kb, []).await;
                }
                return Ok(());
            }
            if let Some(hid) = indigo_hid {
                let state = if pressed {
                    ButtonState::Down
                } else {
                    ButtonState::Up
                };
                if let Err(e) = hid.send_button(usage_page, usage_code, state).await {
                    warn!(
                        "IndigoHid send_button(page=0x{usage_page:02x}, code=0x{usage_code:02x}, pressed={pressed}) failed: {e}"
                    );
                    return Err(e);
                }
                Ok(())
            } else {
                Ok(())
            }
        }
        IosHidAction::Key {
            usage_code,
            pressed,
        } => {
            if let Some(hid) = indigo_hid {
                let state = if pressed {
                    ButtonState::Down
                } else {
                    ButtonState::Up
                };
                hid.send_keyboard(usage_code, state).await
            } else {
                Ok(())
            }
        }
        IosHidAction::Text(text) => {
            if let Some(hid) = indigo_hid {
                for ch in text.chars() {
                    if let Some(usage) = ascii_to_hid_usage(ch) {
                        if usage.0 {
                            hid.send_keyboard(0xE1, ButtonState::Down).await?;
                        }
                        hid.send_keyboard(usage.1, ButtonState::Down).await?;
                        hid.send_keyboard(usage.1, ButtonState::Up).await?;
                        if usage.0 {
                            hid.send_keyboard(0xE1, ButtonState::Up).await?;
                        }
                    }
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_config_scales_proportionally_with_even_dims() {
        let cfg = IosMirrorConfig::with_max_size("ios:test".to_owned(), Some(1280));
        assert_eq!(cfg.height, 1280);
        assert_eq!(cfg.width % 2, 0);
        assert!(cfg.width > 500 && cfg.width < 650);

        let native = IosMirrorConfig::with_max_size("ios:test".to_owned(), None);
        assert_eq!(native.width, NATIVE_IOS_WIDTH);
        assert_eq!(native.height, NATIVE_IOS_HEIGHT);
    }

    #[test]
    fn to_norm_u16_clamps_bounds() {
        assert_eq!(to_norm_u16(-50.0, 1000), 0);
        assert_eq!(to_norm_u16(0.0, 1000), 0);
        assert_eq!(to_norm_u16(500.0, 1000), 32_768);
        assert_eq!(to_norm_u16(1500.0, 1000), 65_535);
    }
}
