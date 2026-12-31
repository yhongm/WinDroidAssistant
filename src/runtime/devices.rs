use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use eframe::egui;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use winadb_adb::{AdbTransport, ProcessAdbTransport};
use winadb_domain::{AdbEndpoint, DeviceDescriptor, DeviceSerial, DeviceState};

use crate::mapping::parse_endpoint;

use super::{
    Backend, Event, InternalMsg, MAX_PENDING_SELECT_RETRIES, QR_MDNS_POLL, emit, format_error,
};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum SelectionDecision {
    None,
    SelectPending(DeviceSerial),
    RetryPending {
        serial: DeviceSerial,
        next_retry: u8,
    },
    GiveUpPending(DeviceSerial),
    AutoSelect(DeviceSerial),
}

pub(super) fn decide_device_selection(
    devices: &[DeviceDescriptor],
    pending: Option<DeviceSerial>,
    retries: u8,
    has_selected: bool,
    auto_selected_once: bool,
) -> SelectionDecision {
    if let Some(serial) = pending {
        let online = devices
            .iter()
            .any(|d| d.serial == serial && d.state == DeviceState::Online);
        if online {
            SelectionDecision::SelectPending(serial)
        } else if retries < MAX_PENDING_SELECT_RETRIES {
            SelectionDecision::RetryPending {
                serial,
                next_retry: retries + 1,
            }
        } else {
            SelectionDecision::GiveUpPending(serial)
        }
    } else if !auto_selected_once && !has_selected {
        let mut online_iter = devices.iter().filter(|d| d.state == DeviceState::Online);
        if let (Some(first), None) = (online_iter.next(), online_iter.next()) {
            SelectionDecision::AutoSelect(first.serial.clone())
        } else {
            SelectionDecision::None
        }
    } else {
        SelectionDecision::None
    }
}

impl Backend {
    pub(super) fn apply_device_list(&mut self, mut devices: Vec<DeviceDescriptor>) {
        // Preserve an actively mirrored wireless iOS device across transient mDNS
        // misses so `devices.selected` stays intact and the UI never flips back
        // to Android icons.
        if let Some(target) = &self.selected
            && winadb_ios::is_ios_serial(target.serial.as_str())
            && self.ios_mirror.is_some()
            && !devices.iter().any(|d| d.serial == target.serial)
            && let Some(existing) = self
                .registry
                .snapshot()
                .devices
                .into_iter()
                .find(|r| r.descriptor.serial == target.serial)
        {
            devices.push(existing.descriptor);
        }

        let snapshot = self.registry.reconcile(devices);
        if let Some(target) = &self.selected
            && self.registry.current_online(target).is_none()
        {
            // Keep an active wireless iOS mirror session alive across transient
            // mDNS discovery misses; only tear it down when the stream itself ends.
            let keep_ios_mirror = winadb_ios::is_ios_serial(target.serial.as_str())
                && self.ios_mirror.is_some();
            if !keep_ios_mirror {
                self.selection_epoch.fetch_add(1, Ordering::SeqCst);
                self.selected = None;
                self.cancel_mirror_launch();
                self.stop_mirror_nonblocking();
                self.stop_shell_nonblocking();
                self.stop_logcat_nonblocking();
            }
        }
        self.emit_now(Event::Devices(snapshot));

        let pending = self.pending_select_on_list.take();
        let descriptors: Vec<_> = self
            .registry
            .snapshot()
            .devices
            .into_iter()
            .map(|r| r.descriptor)
            .collect();
        match decide_device_selection(
            &descriptors,
            pending,
            self.pending_select_retries,
            self.selected.is_some(),
            self.auto_selected_once,
        ) {
            SelectionDecision::None => {}
            SelectionDecision::SelectPending(serial) => {
                self.pending_select_retries = 0;
                self.auto_selected_once = true;
                self.select_device(serial);
            }
            SelectionDecision::RetryPending { serial, next_retry } => {
                self.pending_select_retries = next_retry;
                self.pending_select_on_list = Some(serial);
            }
            SelectionDecision::GiveUpPending(serial) => {
                self.pending_select_retries = 0;
                self.emit_now(Event::Status(format!(
                    "未找到在线设备 {}，请在左侧列表手动选择",
                    serial.as_str()
                )));
            }
            SelectionDecision::AutoSelect(serial) => {
                self.auto_selected_once = true;
                self.select_device(serial);
            }
        }
    }

    pub(super) fn spawn_refresh_devices(&self, silent: bool) {
        if silent
            && self
                .refresh_in_flight
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return;
        }
        let transport = Arc::clone(&self.transport);
        let tx = self.internal_tx.clone();
        let flag = Arc::clone(&self.refresh_in_flight);
        let events = self.events.clone();
        let context = self.context.clone();
        tokio::spawn(async move {
            let (android_res, ios_devices) = tokio::join!(
                transport.list_devices(),
                winadb_ios::discover_ios_devices()
            );
            if !silent {
                let env = winadb_ios::probe_environment().await;
                emit(&events, &context, Event::IosEnvironment(env)).await;
            }
            let devices = match android_res {
                Ok(mut list) => {
                    list.extend(ios_devices);
                    Ok(list)
                }
                Err(_) if !ios_devices.is_empty() => Ok(ios_devices),
                Err(err) => Err(err),
            };
            if silent {
                flag.store(false, Ordering::SeqCst);
            }
            let _ = tx.send(InternalMsg::DevicesListed { devices, silent });
        });
    }

    pub(super) fn select_device(&mut self, serial: DeviceSerial) {
        tracing::info!("select_device({}) called", serial.as_str());
        if self.registry.select(Some(serial.clone())).is_err() {
            // 新上线设备若尚未进入 registry，交由有限次重试等待其出现，避免死循环
            if self.pending_select_retries < MAX_PENDING_SELECT_RETRIES {
                self.pending_select_retries += 1;
                self.pending_select_on_list = Some(serial);
                self.spawn_refresh_devices(false);
            } else {
                self.pending_select_retries = 0;
                self.emit_now(Event::Status(format!(
                    "设备 {} 暂未就绪，请稍后手动选择",
                    serial.as_str()
                )));
            }
            return;
        }
        self.pending_select_retries = 0;
        self.auto_selected_once = true;

        let epoch = self.selection_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.overview_in_flight.store(false, Ordering::SeqCst);
        self.cancel_mirror_launch();
        self.stop_mirror_nonblocking();
        self.stop_shell_nonblocking();
        self.stop_logcat_nonblocking();

        self.selected = self.registry.current_online_target();
        self.emit_now(Event::Devices(self.registry.snapshot()));

        if let Some(target) = self.selected.clone() {
            if winadb_ios::is_ios_serial(target.serial.as_str()) {
                self.emit_now(Event::Status(format!(
                    "已切换至 iOS 设备 {}，正在建立 CoreDevice 投屏…",
                    target.serial.as_str()
                )));
                self.spawn_load_ios_overview(target.clone());
                if let Ok(root) = winadb_domain::RemotePath::new("/") {
                    self.spawn_list_dir(root);
                }
                let (max_size, _) = self.mirror_prefs;
                self.start_ios_mirror(target, max_size);
            } else {
                self.emit_now(Event::Status(format!(
                    "已切换至 {}，正在加载设备信息与投屏…",
                    target.serial.as_str()
                )));
                self.spawn_initial_queries(target.serial, epoch);
                let (max_size, bit_rate) = self.mirror_prefs;
                self.start_mirror(max_size, bit_rate);
            }
        } else {
            self.emit_now(Event::Error("设备当前不在线，无法操作".to_owned()));
        }
    }

    pub(super) fn spawn_connect(&self, host: String, port: u16) {
        let transport = Arc::clone(&self.transport);
        let events = self.events.clone();
        let context = self.context.clone();
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            match AdbEndpoint::new(host, port) {
                Ok(endpoint) => match transport.connect_endpoint(&endpoint).await {
                    Ok(detail) => {
                        emit(&events, &context, Event::Status(detail)).await;
                        let devices = transport.list_devices().await;
                        let _ = tx.send(InternalMsg::DevicesListed {
                            devices,
                            silent: false,
                        });
                    }
                    Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
                },
                Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
            }
        });
    }

    pub(super) fn spawn_disconnect_selected(&mut self) {
        let Some(target) = self.selected.clone() else {
            self.emit_now(Event::Status("请先选择要断开的设备".to_owned()));
            return;
        };
        let serial_str = target.serial.as_str().to_owned();
        let adb_exe = self.transport.executable().to_path_buf();
        let transport = Arc::clone(&self.transport);
        let events = self.events.clone();
        let context = self.context.clone();
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let result = if let Some((host, port)) = parse_explicit_endpoint(&serial_str)
                && let Ok(endpoint) = AdbEndpoint::new(host, port)
            {
                transport
                    .disconnect_endpoint(&endpoint)
                    .await
                    .map_err(|error| format_error(&error))
            } else {
                // mDNS/TLS 序列号（例如 adb-xxx._adb-tls-connect._tcp）不含端口，直接 disconnect
                disconnect_serial_raw(&adb_exe, &serial_str).await
            };
            match result {
                Ok(detail) => {
                    let msg = if detail.trim().is_empty() {
                        format!("已断开 {serial_str}")
                    } else {
                        detail
                    };
                    emit(&events, &context, Event::Status(msg)).await;
                }
                Err(error) => {
                    emit(&events, &context, Event::Error(error)).await;
                }
            }
            let devices = transport.list_devices().await;
            let _ = tx.send(InternalMsg::DevicesListed {
                devices,
                silent: false,
            });
        });
    }

    pub(super) fn spawn_pair(&self, host: String, port: u16, code: String) {
        let transport = Arc::clone(&self.transport);
        let events = self.events.clone();
        let context = self.context.clone();
        tokio::spawn(async move {
            match transport.pair_device(&host, port, &code).await {
                Ok(()) => {
                    emit(
                        &events,
                        &context,
                        Event::Status(format!("已配对 {host}:{port}")),
                    )
                    .await
                }
                Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
            }
        });
    }

    pub(super) fn start_qr_pairing(&mut self, service_name: String, code: String) {
        self.stop_qr_pairing();
        let cancel = CancellationToken::new();
        self.qr_pairing = Some(cancel.clone());
        let transport = Arc::clone(&self.transport);
        let events = self.events.clone();
        let context = self.context.clone();
        let internal_tx = self.internal_tx.clone();
        tokio::spawn(async move {
            watch_qr_pairing(
                transport,
                service_name,
                code,
                cancel,
                events,
                context,
                internal_tx,
            )
            .await;
        });
    }

    pub(super) fn stop_qr_pairing(&mut self) {
        if let Some(cancel) = self.qr_pairing.take() {
            cancel.cancel();
        }
    }

    pub(super) fn spawn_enable_tcpip(&mut self) {
        let Some(target) = self.require_online() else {
            return;
        };
        let transport = Arc::clone(&self.transport);
        let events = self.events.clone();
        let context = self.context.clone();
        tokio::spawn(async move {
            match transport.enable_tcpip(&target.serial, 5555).await {
                Ok(()) => {
                    emit(
                        &events,
                        &context,
                        Event::Status("已切换到 TCP 5555，可用设备 IP 无线连接".to_owned()),
                    )
                    .await;
                }
                Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
            }
        });
    }

    pub(super) fn spawn_scan_mdns(&self) {
        let transport = Arc::clone(&self.transport);
        let events = self.events.clone();
        let context = self.context.clone();
        tokio::spawn(async move {
            match transport.mdns_services().await {
                Ok(services) => emit(&events, &context, Event::Mdns(services)).await,
                Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
            }
        });
    }
}

async fn watch_qr_pairing(
    transport: Arc<ProcessAdbTransport>,
    service_name: String,
    code: String,
    cancel: CancellationToken,
    events: mpsc::Sender<Event>,
    context: egui::Context,
    internal_tx: mpsc::UnboundedSender<InternalMsg>,
) {
    emit(
        &events,
        &context,
        Event::QrPairingStatus(
            "等待手机扫码（开发者选项 → 无线调试 → 使用二维码配对设备）…".to_owned(),
        ),
    )
    .await;

    let before_online: Vec<DeviceSerial> = transport
        .list_devices()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|d| d.state.is_online())
        .map(|d| d.serial)
        .collect();

    let mut paired_host: Option<String> = None;
    for _ in 0..100 {
        if cancel.is_cancelled() {
            return;
        }
        if let Ok(services) = transport.mdns_services().await
            && let Some(service) = services.iter().find(|s| {
                s.service_type.contains("_adb-tls-pairing")
                    && (s.name == service_name || s.name.contains(&service_name))
            })
            && let Some((host, port)) = parse_endpoint(&service.address)
        {
            emit(
                &events,
                &context,
                Event::QrPairingStatus(format!("检测到扫码设备 {host}:{port}，正在自动配对…")),
            )
            .await;
            match transport.pair_device(&host, port, &code).await {
                Ok(()) => {
                    paired_host = Some(host);
                    break;
                }
                Err(error) => {
                    emit(
                        &events,
                        &context,
                        Event::QrPairingStatus(format!(
                            "配对失败：{}，可点击「刷新二维码」重试",
                            format_error(&error)
                        )),
                    )
                    .await;
                    return;
                }
            }
        }
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(QR_MDNS_POLL) => {}
        }
    }

    let Some(host) = paired_host else {
        emit(
            &events,
            &context,
            Event::QrPairingStatus("二维码等待超时，请点击「刷新二维码」重新生成".to_owned()),
        )
        .await;
        return;
    };

    emit(
        &events,
        &context,
        Event::QrPairingStatus(format!("已成功配对 {host}，正在自动连接无线调试服务…")),
    )
    .await;

    for _ in 0..12 {
        if cancel.is_cancelled() {
            return;
        }
        if let Ok(services) = transport.mdns_services().await
            && let Some(conn) = services.iter().find(|s| {
                s.service_type.contains("_adb-tls-connect") && s.address.starts_with(&host)
            })
            && let Some((conn_host, conn_port)) = parse_endpoint(&conn.address)
            && let Ok(endpoint) = AdbEndpoint::new(conn_host, conn_port)
        {
            let _ = transport.connect_endpoint(&endpoint).await;
        }

        if let Ok(devices) = transport.list_devices().await
            && let Some(found) = devices.iter().find(|d| {
                d.state.is_online()
                    && (d.serial.as_str().starts_with(&host) || !before_online.contains(&d.serial))
            })
        {
            let serial = found.serial.clone();
            let _ = internal_tx.send(InternalMsg::QrConnected { devices, serial });
            return;
        }

        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(Duration::from_millis(900)) => {}
        }
    }

    if let Ok(devices) = transport.list_devices().await {
        let _ = internal_tx.send(InternalMsg::DevicesListed {
            devices: Ok(devices),
            silent: false,
        });
    }
    emit(
        &events,
        &context,
        Event::QrPairingStatus(format!(
            "已完成与 {host} 的配对！若未自动上线，请在左侧点击「扫描 mDNS」连接。"
        )),
    )
    .await;
}

/// 仅在序列号显式包含 `:port` 时解析为端点；避免给 mDNS/TLS 或 USB 序列号误补 `:5555`。
fn parse_explicit_endpoint(serial: &str) -> Option<(String, u16)> {
    let trimmed = serial.trim();
    let (host, port_str) = trimmed.rsplit_once(':')?;
    if host.is_empty() || host.contains(':') {
        return None;
    }
    let port = port_str.parse::<u16>().ok()?;
    (port > 0).then(|| (host.to_owned(), port))
}

async fn disconnect_serial_raw(adb: &std::path::Path, serial: &str) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new(adb);
    cmd.args(["disconnect", serial]);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let output = tokio::time::timeout(Duration::from_secs(10), cmd.output())
        .await
        .map_err(|_| "断开设备超时".to_owned())?
        .map_err(|err| format!("无法调用 adb: {err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if output.status.success() {
        Ok(if !stdout.is_empty() { stdout } else { stderr })
    } else {
        Err(if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("断开失败，退出码 {:?}", output.status.code())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(serial: &str, state: DeviceState) -> DeviceDescriptor {
        DeviceDescriptor {
            serial: DeviceSerial::new(serial).expect("serial"),
            state,
            platform: winadb_domain::DevicePlatform::Android,
            model: None,
            product: None,
            device: None,
            transport_id: None,
        }
    }

    #[test]
    fn pending_select_waits_then_gives_up() {
        let target = DeviceSerial::new("target-1").expect("serial");
        let list = vec![device("other-1", DeviceState::Online)];
        assert_eq!(
            decide_device_selection(&list, Some(target.clone()), 0, false, false),
            SelectionDecision::RetryPending {
                serial: target.clone(),
                next_retry: 1
            }
        );
        assert_eq!(
            decide_device_selection(
                &list,
                Some(target.clone()),
                MAX_PENDING_SELECT_RETRIES,
                false,
                false
            ),
            SelectionDecision::GiveUpPending(target)
        );
    }

    #[test]
    fn pending_select_picks_device_when_online() {
        let target = DeviceSerial::new("target-1").expect("serial");
        let list = vec![
            device("other-1", DeviceState::Offline),
            device("target-1", DeviceState::Online),
        ];
        assert_eq!(
            decide_device_selection(&list, Some(target.clone()), 2, false, false),
            SelectionDecision::SelectPending(target)
        );
    }

    #[test]
    fn auto_selects_only_single_online_device_once() {
        let single = vec![
            device("dev-a", DeviceState::Offline),
            device("dev-b", DeviceState::Online),
        ];
        assert_eq!(
            decide_device_selection(&single, None, 0, false, false),
            SelectionDecision::AutoSelect(DeviceSerial::new("dev-b").expect("serial"))
        );
        assert_eq!(
            decide_device_selection(&single, None, 0, false, true),
            SelectionDecision::None
        );
        let multi = vec![
            device("dev-a", DeviceState::Online),
            device("dev-b", DeviceState::Online),
        ];
        assert_eq!(
            decide_device_selection(&multi, None, 0, false, false),
            SelectionDecision::None
        );
    }

    #[test]
    fn explicit_endpoint_rejects_mdns_and_usb_serials() {
        assert_eq!(
            parse_explicit_endpoint("192.168.1.20:5555"),
            Some(("192.168.1.20".to_owned(), 5555))
        );
        assert_eq!(
            parse_explicit_endpoint("adb-1cad2d37-GibFOq._adb-tls-connect._tcp"),
            None
        );
        assert_eq!(parse_explicit_endpoint("emulator-5554"), None);
        assert_eq!(parse_explicit_endpoint("192.168.1.20:0"), None);
    }
}
