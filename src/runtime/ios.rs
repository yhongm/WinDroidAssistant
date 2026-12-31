use std::sync::{Arc, atomic::Ordering};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::warn;
use winadb_domain::{DeviceTarget, MirrorInput};
use winadb_ios::{IosMirrorConfig, IosMirrorEvent, fetch_ios_overview, is_ios_serial};

use super::{
    Backend, CONTROL_QUEUE, Event, IosMirrorSession, SHUTTING_DOWN, emit,
};

impl Backend {
    pub(super) fn start_ios_mirror(&mut self, target: DeviceTarget, max_size: Option<u32>) {
        self.stop_mirror_nonblocking();

        let cancellation = CancellationToken::new();
        let (input_tx, input_rx) = mpsc::channel(CONTROL_QUEUE);
        let frames = Arc::clone(&self.frames);
        let events = self.events.clone();
        let context = self.context.clone();
        let cancel_clone = cancellation.clone();
        let config = IosMirrorConfig::with_max_size(target.serial.as_str().to_owned(), max_size);

        tokio::spawn(async move {
            let frames_for_cb = Arc::clone(&frames);
            let ctx_for_cb = context.clone();
            winadb_ios::start_ios_mirror(
                config,
                cancel_clone,
                input_rx,
                move |frame| {
                    if let Ok(mut slot) = frames_for_cb.lock() {
                        slot.decoded = slot.decoded.saturating_add(1);
                        slot.frame = Some(frame);
                        if !SHUTTING_DOWN.load(Ordering::Relaxed) {
                            ctx_for_cb.request_repaint();
                        }
                    }
                },
                move |ev| {
                    if SHUTTING_DOWN.load(Ordering::Relaxed) {
                        return;
                    }
                    let mapped = match ev {
                        IosMirrorEvent::Status(s) => Event::Status(s),
                        IosMirrorEvent::Started { width, height } => {
                            Event::MirrorStarted { width, height }
                        }
                        IosMirrorEvent::ControlReady => Event::ControlReady,
                        IosMirrorEvent::Stopped => Event::MirrorStopped,
                        IosMirrorEvent::Failed(e) => Event::MirrorFailed(e),
                    };
                    if events.try_send(mapped).is_ok() {
                        context.request_repaint();
                    }
                },
            )
            .await;
        });

        self.ios_mirror = Some(IosMirrorSession {
            cancellation,
            control: input_tx,
        });
    }

    pub(super) fn stop_ios_mirror_nonblocking(&mut self) {
        let Some(session) = self.ios_mirror.take() else {
            return;
        };
        tracing::info!("stop_ios_mirror_nonblocking: cancelling active iOS mirror session");
        session.cancellation.cancel();
        if let Ok(mut slot) = self.frames.lock() {
            slot.frame = None;
        }
        self.emit_now(Event::MirrorStopped);
    }

    pub(super) fn send_ios_mirror_input(&self, input: MirrorInput) -> bool {
        let Some(session) = &self.ios_mirror else {
            return false;
        };
        if let Err(error) = session.control.try_send(input) {
            warn!("iOS mirror input dropped: {error}");
        }
        true
    }

    pub(super) fn spawn_load_ios_overview(&mut self, target: DeviceTarget) {
        if !is_ios_serial(target.serial.as_str()) {
            return;
        }
        let epoch = self.selection_epoch.load(Ordering::SeqCst);
        let epoch_ref = Arc::clone(&self.selection_epoch);
        let events = self.events.clone();
        let context = self.context.clone();
        tokio::spawn(async move {
            let result = fetch_ios_overview(&target.serial).await;
            if epoch_ref.load(Ordering::SeqCst) == epoch {
                match result {
                    Ok(overview) => {
                        emit(&events, &context, Event::Overview(Box::new(overview))).await;
                    }
                    Err(error) => emit(&events, &context, Event::Error(error)).await,
                }
            }
        });
    }

    pub(super) fn spawn_scan_ios_wifi(&self) {
        let events = self.events.clone();
        let context = self.context.clone();
        self.emit_now(Event::Status(
            "正在扫描局域网 iOS 无线配对服务 (_remotepairing._tcp)…".to_owned(),
        ));
        tokio::spawn(async move {
            let list =
                winadb_ios::discover_remotepairing_services(std::time::Duration::from_millis(1800))
                    .await;
            let count = list.len();
            emit(&events, &context, Event::IosWifiServices(list)).await;
            emit(
                &events,
                &context,
                Event::Status(format!("已扫描到 {count} 个 iOS RemotePairing 服务")),
            )
            .await;
        });
    }

    pub(super) fn spawn_pair_ios_remote(&mut self, host: String, port: u16, pin: String) {
        let events = self.events.clone();
        let context = self.context.clone();
        let tx = self.internal_tx.clone();
        let transport = Arc::clone(&self.transport);

        let (pin_tx, pin_rx) = tokio::sync::oneshot::channel();
        if !pin.trim().is_empty() {
            let _ = pin_tx.send(pin.trim().to_owned());
            self.ios_pair_pin_tx = None;
        } else {
            self.ios_pair_pin_tx = Some(pin_tx);
        }

        self.emit_now(Event::Status(format!(
            "正在向 {host}:{port} 发起 iOS RemotePairing 请求…"
        )));
        tokio::spawn(async move {
            let ip: std::net::IpAddr = match host.trim().parse() {
                Ok(ip) => ip,
                Err(_) => {
                    emit(
                        &events,
                        &context,
                        Event::Error(format!("无效的 IP 地址: {host}")),
                    )
                    .await;
                    emit(&events, &context, Event::IosPairingWaitingPin(false)).await;
                    return;
                }
            };
            let events_prompt = events.clone();
            let ctx_prompt = context.clone();
            let res = winadb_ios::pair_remote_device_interactive(ip, port, pin_rx, move || {
                if events_prompt
                    .try_send(Event::IosPairingWaitingPin(true))
                    .is_ok()
                {
                    let _ = events_prompt.try_send(Event::Status(
                        "请在 iPhone 上查看 6 位配对码，输入后点击「确认」".to_owned(),
                    ));
                    ctx_prompt.request_repaint();
                }
            })
            .await;

            emit(&events, &context, Event::IosPairingWaitingPin(false)).await;
            match res {
                Ok(saved) => {
                    emit(
                        &events,
                        &context,
                        Event::Status(format!(
                            "iOS 无线配对成功：{} ({})，已保存配对记录",
                            saved.name, saved.udid
                        )),
                    )
                    .await;
                    let (android_res, ios_devices) = tokio::join!(
                        winadb_adb::AdbTransport::list_devices(transport.as_ref()),
                        winadb_ios::discover_ios_devices()
                    );
                    let devices = match android_res {
                        Ok(mut list) => {
                            list.extend(ios_devices);
                            Ok(list)
                        }
                        Err(_) if !ios_devices.is_empty() => Ok(ios_devices),
                        Err(err) => Err(err),
                    };
                    let _ = tx.send(super::InternalMsg::DevicesListed {
                        devices,
                        silent: false,
                    });
                }
                Err(err) => emit(&events, &context, Event::Error(err)).await,
            }
        });
    }

    pub(super) fn submit_ios_remote_pin(&mut self, pin: String) {
        if let Some(tx) = self.ios_pair_pin_tx.take() {
            let _ = tx.send(pin.trim().to_owned());
            self.emit_now(Event::Status("已提交配对码，正在校验…".to_owned()));
        } else {
            self.emit_now(Event::Error("当前没有等待输入配对码的配对会话".to_owned()));
        }
    }

    pub(super) fn spawn_pair_ios_via_usb(&self, udid: String) {
        let events = self.events.clone();
        let context = self.context.clone();
        let tx = self.internal_tx.clone();
        let transport = Arc::clone(&self.transport);
        self.emit_now(Event::Status(
            "正在通过 USB (remotepairingdeviced) 创建无线配对记录…".to_owned(),
        ));
        tokio::spawn(async move {
            match winadb_ios::pair_via_usb_lockdown(&udid).await {
                Ok(saved) => {
                    emit(
                        &events,
                        &context,
                        Event::Status(format!(
                            "USB 无线配对成功：{} ({})，现在可以拔掉数据线通过 Wi-Fi 连接",
                            saved.name, saved.udid
                        )),
                    )
                    .await;
                    let (android_res, ios_devices) = tokio::join!(
                        winadb_adb::AdbTransport::list_devices(transport.as_ref()),
                        winadb_ios::discover_ios_devices()
                    );
                    let devices = match android_res {
                        Ok(mut list) => {
                            list.extend(ios_devices);
                            Ok(list)
                        }
                        Err(_) if !ios_devices.is_empty() => Ok(ios_devices),
                        Err(err) => Err(err),
                    };
                    let _ = tx.send(super::InternalMsg::DevicesListed {
                        devices,
                        silent: false,
                    });
                }
                Err(err) => emit(&events, &context, Event::Error(err)).await,
            }
        });
    }

    pub(super) fn start_ios_pairable_host(&mut self) {
        self.stop_ios_pairable_host();
        let cancel = CancellationToken::new();
        let cancel_task = cancel.clone();
        let events = self.events.clone();
        let context = self.context.clone();
        let tx = self.internal_tx.clone();
        let transport = Arc::clone(&self.transport);

        tokio::spawn(async move {
            let events_cb = events.clone();
            let ctx_cb = context.clone();
            let tx_cb = tx.clone();
            let transport_cb = Arc::clone(&transport);
            winadb_ios::run_pairable_host(cancel_task, move |ev| {
                let events_inner = events_cb.clone();
                let ctx_inner = ctx_cb.clone();
                match ev {
                    winadb_ios::PairableHostEvent::Advertising { port, host_name } => {
                        let _ = events_inner.try_send(Event::IosPairableHostState {
                            active: true,
                            pin: None,
                            info: Some(format!("{host_name} (:{port})")),
                        });
                        let _ = events_inner.try_send(Event::Status(format!(
                            "已开启反向配对广播：{host_name}（请在 iPhone「设置 → 开发者」中选择并配对）"
                        )));
                        ctx_inner.request_repaint();
                    }
                    winadb_ios::PairableHostEvent::PinReady(pin) => {
                        let _ = events_inner.try_send(Event::IosPairableHostState {
                            active: true,
                            pin: Some(pin.clone()),
                            info: None,
                        });
                        let _ = events_inner.try_send(Event::Status(format!(
                            "请在 iPhone 上输入反向配对码：{pin}"
                        )));
                        ctx_inner.request_repaint();
                    }
                    winadb_ios::PairableHostEvent::Paired(saved) => {
                        let _ = events_inner.try_send(Event::IosPairableHostState {
                            active: false,
                            pin: None,
                            info: None,
                        });
                        let _ = events_inner.try_send(Event::Status(format!(
                            "iOS 反向无线配对成功：{} ({})",
                            saved.name, saved.udid
                        )));
                        ctx_inner.request_repaint();
                        let tx_r = tx_cb.clone();
                        let tr_r = Arc::clone(&transport_cb);
                        tokio::spawn(async move {
                            let (android_res, ios_devices) = tokio::join!(
                                winadb_adb::AdbTransport::list_devices(tr_r.as_ref()),
                                winadb_ios::discover_ios_devices()
                            );
                            let devices = match android_res {
                                Ok(mut list) => {
                                    list.extend(ios_devices);
                                    Ok(list)
                                }
                                Err(_) if !ios_devices.is_empty() => Ok(ios_devices),
                                Err(err) => Err(err),
                            };
                            let _ = tx_r.send(super::InternalMsg::DevicesListed {
                                devices,
                                silent: false,
                            });
                        });
                    }
                    winadb_ios::PairableHostEvent::Stopped => {
                        let _ = events_inner.try_send(Event::IosPairableHostState {
                            active: false,
                            pin: None,
                            info: None,
                        });
                        ctx_inner.request_repaint();
                    }
                    winadb_ios::PairableHostEvent::Failed(err) => {
                        let _ = events_inner.try_send(Event::IosPairableHostState {
                            active: false,
                            pin: None,
                            info: None,
                        });
                        let _ = events_inner.try_send(Event::Error(err));
                        ctx_inner.request_repaint();
                    }
                }
            })
            .await;
        });

        self.ios_pairable_host = Some(cancel);
    }

    pub(super) fn stop_ios_pairable_host(&mut self) {
        if let Some(cancel) = self.ios_pairable_host.take() {
            cancel.cancel();
            self.emit_now(Event::IosPairableHostState {
                active: false,
                pin: None,
                info: None,
            });
            self.emit_now(Event::Status("已停止 iOS 反向配对广播".to_owned()));
        }
    }
}
