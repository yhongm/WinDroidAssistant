mod apps;
mod devices;
mod files;
mod ios;
mod logcat;
mod mirror;
mod overview;
mod shell;

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use eframe::egui;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use winadb_adb::AdbLocator;
pub(super) use winadb_adb::{AdbTransport, ProcessAdbTransport, ShellSessionHandle};
use winadb_device::DeviceRegistry;
use winadb_domain::{
    ApplicationRecord, BridgeError, DeviceDescriptor, DeviceOverview, DeviceSerial, DeviceSnapshot,
    DeviceTarget, MdnsService, MirrorInput, OverwritePolicy, PackageName, RemoteFileEntry,
    RemotePath,
};
use winadb_scrcpy::ScrcpySessionPlan;
use winadb_scrcpy::decoder::RgbaFrame;
use winadb_scrcpy::launch::LaunchedSession;

const EVENT_CAPACITY: usize = 256;
pub(super) const CONTROL_QUEUE: usize = 128;
const DEVICE_POLL: Duration = Duration::from_millis(2500);
pub(super) const QR_MDNS_POLL: Duration = Duration::from_millis(1200);
pub(super) const DEFAULT_REMOTE_DIR: &str = "/sdcard";
pub(super) const MAX_PENDING_SELECT_RETRIES: u8 = 4;

#[derive(Clone, Debug)]
pub enum Command {
    RefreshDevices,
    SelectDevice(DeviceSerial),
    Connect {
        host: String,
        port: u16,
    },
    DisconnectSelected,
    Pair {
        host: String,
        port: u16,
        code: String,
    },
    ScanIosWifi,
    PairIosViaUsb(String),
    StartIosPairableHost,
    StopIosPairableHost,
    PairIosRemote {
        host: String,
        port: u16,
        pin: String,
    },
    SubmitIosRemotePin(String),
    StartQrPairing {
        service_name: String,
        code: String,
    },
    StopQrPairing,
    EnableTcpip,
    ScanMdns,
    LoadOverview,
    SetDeviceDisplaySize(Option<(u32, u32)>),
    SetDeviceDensity(Option<u32>),
    ListDir(RemotePath),
    PushFile {
        local: PathBuf,
        remote: RemotePath,
        overwrite: OverwritePolicy,
    },
    PullFile {
        remote: RemotePath,
        local: PathBuf,
        overwrite: OverwritePolicy,
    },
    CreateDir(RemotePath),
    Rename {
        from: RemotePath,
        to: RemotePath,
    },
    Delete(RemotePath),
    StartMirror {
        max_size: Option<u32>,
        bit_rate: u32,
    },
    StopMirror,
    MirrorInput(MirrorInput),
    CaptureScreenshot,
    StartShell,
    ShellLine(String),
    StopShell,
    ListApps,
    LaunchApp(PackageName),
    StopApp(PackageName),
    InstallApk(PathBuf),
    StartLogcat,
    StopLogcat,
    ResolveLogcatPids(String),
    Shutdown,
}

#[derive(Clone, Debug)]
pub enum Event {
    Status(String),
    Error(String),
    AdbReady {
        path: String,
        version: String,
    },
    IosEnvironment(winadb_ios::IosEnvironment),
    IosWifiServices(Vec<winadb_ios::DiscoveredRpService>),
    IosPairingWaitingPin(bool),
    IosPairableHostState {
        active: bool,
        pin: Option<String>,
        info: Option<String>,
    },
    Devices(DeviceSnapshot),
    Overview(Box<DeviceOverview>),
    Directory {
        path: RemotePath,
        entries: Vec<RemoteFileEntry>,
    },
    TransferDone(String),
    MirrorStarted {
        width: u32,
        height: u32,
    },
    MirrorStopped,
    MirrorFailed(String),
    ControlReady,
    Screenshot {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    ShellOutput(String),
    Apps(Vec<ApplicationRecord>),
    Logcat(String),
    LogcatPids {
        package: String,
        pids: Vec<u32>,
    },
    Mdns(Vec<MdnsService>),
    QrPairingStatus(String),
    QrPairingSuccess(DeviceSerial),
}

pub(super) enum InternalMsg {
    DevicesListed {
        devices: Result<Vec<DeviceDescriptor>, BridgeError>,
        silent: bool,
    },
    QrConnected {
        devices: Vec<DeviceDescriptor>,
        serial: DeviceSerial,
    },
    MirrorLaunched {
        epoch: u64,
        launch_id: u64,
        target: DeviceTarget,
        result: Result<LaunchedSession, BridgeError>,
    },
    ShellStarted {
        epoch: u64,
        result: Result<ShellSessionHandle, BridgeError>,
        pending_line: Option<String>,
    },
    LogcatStarted {
        epoch: u64,
        result: Result<ShellSessionHandle, BridgeError>,
    },
    LogcatPids {
        epoch: u64,
        package: String,
        pids: Vec<u32>,
    },
    ReloadDir(u64, RemotePath),
    ReloadApps(u64),
    ReloadOverviewAndMirror {
        epoch: u64,
        restart_mirror: bool,
    },
}

#[derive(Default)]
pub struct FrameSlot {
    pub frame: Option<Arc<RgbaFrame>>,
    pub decoded: u64,
}

pub(super) static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

pub struct RuntimeHandle {
    pub commands: mpsc::UnboundedSender<Command>,
    pub events: mpsc::Receiver<Event>,
    pub frames: Arc<Mutex<FrameSlot>>,
    done_rx: Option<std::sync::mpsc::Receiver<()>>,
}

impl RuntimeHandle {
    pub fn shutdown(&mut self) {
        SHUTTING_DOWN.store(true, Ordering::SeqCst);
        let _ = self.commands.send(Command::Shutdown);
        if let Some(done_rx) = self.done_rx.take() {
            let _ = done_rx.recv_timeout(Duration::from_millis(1500));
        }
    }
}

pub(super) struct MirrorSession {
    pub(super) cancellation: CancellationToken,
    pub(super) control: mpsc::Sender<MirrorInput>,
    pub(super) forwarded_port: u16,
    pub(super) serial: DeviceSerial,
}

pub(super) struct IosMirrorSession {
    pub(super) cancellation: CancellationToken,
    pub(super) control: mpsc::Sender<MirrorInput>,
}

pub(super) struct Backend {
    pub(super) transport: Arc<ProcessAdbTransport>,
    pub(super) registry: DeviceRegistry,
    pub(super) selected: Option<DeviceTarget>,
    pub(super) pending_select_on_list: Option<DeviceSerial>,
    pub(super) pending_select_retries: u8,
    pub(super) auto_selected_once: bool,
    pub(super) selection_epoch: Arc<AtomicU64>,
    pub(super) mirror_launch_seq: u64,
    pub(super) mirror_launch_cancel: Option<CancellationToken>,
    pub(super) mirror: Option<MirrorSession>,
    pub(super) ios_mirror: Option<IosMirrorSession>,
    pub(super) mirror_prefs: (Option<u32>, u32),
    pub(super) qr_pairing: Option<CancellationToken>,
    pub(super) refresh_in_flight: Arc<AtomicBool>,
    pub(super) overview_in_flight: Arc<AtomicBool>,
    pub(super) shell: Option<ShellSessionHandle>,
    pub(super) logcat: Option<ShellSessionHandle>,
    pub(super) ios_logcat: Option<CancellationToken>,
    pub(super) ios_pairable_host: Option<CancellationToken>,
    pub(super) ios_pair_pin_tx: Option<tokio::sync::oneshot::Sender<String>>,
    pub(super) frames: Arc<Mutex<FrameSlot>>,
    pub(super) internal_tx: mpsc::UnboundedSender<InternalMsg>,
    pub(super) events: mpsc::Sender<Event>,
    pub(super) context: egui::Context,
}

pub fn spawn(context: egui::Context) -> RuntimeHandle {
    SHUTTING_DOWN.store(false, Ordering::SeqCst);
    let (command_tx, command_rx) = mpsc::unbounded_channel();
    let (event_tx, event_rx) = mpsc::channel(EVENT_CAPACITY);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let frames = Arc::new(Mutex::new(FrameSlot::default()));
    let frames_for_thread = Arc::clone(&frames);
    std::thread::Builder::new()
        .name("winadb-runtime".to_owned())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            runtime.block_on(run(command_rx, event_tx, frames_for_thread, context));
            let _ = done_tx.send(());
            runtime.shutdown_timeout(Duration::from_millis(300));
        })
        .expect("runtime thread");
    RuntimeHandle {
        commands: command_tx,
        events: event_rx,
        frames,
        done_rx: Some(done_rx),
    }
}

async fn run(
    mut commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::Sender<Event>,
    frames: Arc<Mutex<FrameSlot>>,
    context: egui::Context,
) {
    let locator = AdbLocator::new(std::env::var_os("WINADB_ADB").map(PathBuf::from));
    let executable = match locator.locate() {
        Ok(path) => path,
        Err(error) => {
            emit(&events, &context, Event::Error(format_error(&error))).await;
            return;
        }
    };
    let transport = Arc::new(ProcessAdbTransport::new(executable.clone()));
    match transport.version().await {
        Ok(version) => {
            emit(
                &events,
                &context,
                Event::AdbReady {
                    path: executable.display().to_string(),
                    version,
                },
            )
            .await;
        }
        Err(error) => {
            emit(&events, &context, Event::Error(format_error(&error))).await;
            return;
        }
    }

    let (internal_tx, mut internal_rx) = mpsc::unbounded_channel();
    let mut backend = Backend {
        transport,
        registry: DeviceRegistry::default(),
        selected: None,
        pending_select_on_list: std::env::var("WINADB_SELECT")
            .ok()
            .and_then(|s| DeviceSerial::new(s).ok()),
        pending_select_retries: 0,
        auto_selected_once: false,
        selection_epoch: Arc::new(AtomicU64::new(0)),
        mirror_launch_seq: 0,
        mirror_launch_cancel: None,
        mirror: None,
        ios_mirror: None,
        mirror_prefs: (
            Some(ScrcpySessionPlan::DEFAULT_MAX_SIZE),
            ScrcpySessionPlan::DEFAULT_BIT_RATE,
        ),
        qr_pairing: None,
        refresh_in_flight: Arc::new(AtomicBool::new(false)),
        overview_in_flight: Arc::new(AtomicBool::new(false)),
        shell: None,
        logcat: None,
        ios_logcat: None,
        ios_pairable_host: None,
        ios_pair_pin_tx: None,
        frames,
        internal_tx,
        events,
        context,
    };
    backend.spawn_refresh_devices(false);
    {
        let events_env = backend.events.clone();
        let ctx_env = backend.context.clone();
        tokio::spawn(async move {
            let env = winadb_ios::probe_environment().await;
            emit(&events_env, &ctx_env, Event::IosEnvironment(env)).await;
        });
    }

    let mut poll = tokio::time::interval(DEVICE_POLL);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            command = commands.recv() => {
                let Some(command) = command else { break };
                if matches!(command, Command::Shutdown) {
                    break;
                }
                backend.handle(command);
            }
            internal = internal_rx.recv() => {
                let Some(msg) = internal else { break };
                backend.handle_internal(msg);
            }
            _ = poll.tick() => backend.spawn_refresh_devices(true),
        }
    }
    backend.stop_qr_pairing();
    backend.cancel_mirror_launch();
    backend.stop_mirror_on_shutdown().await;
    backend.stop_shell_nonblocking();
    backend.stop_logcat_nonblocking();
}

impl Backend {
    fn handle(&mut self, command: Command) {
        match command {
            Command::RefreshDevices => self.spawn_refresh_devices(false),
            Command::SelectDevice(serial) => self.select_device(serial),
            Command::Connect { host, port } => self.spawn_connect(host, port),
            Command::DisconnectSelected => self.spawn_disconnect_selected(),
            Command::Pair { host, port, code } => self.spawn_pair(host, port, code),
            Command::ScanIosWifi => self.spawn_scan_ios_wifi(),
            Command::PairIosViaUsb(udid) => self.spawn_pair_ios_via_usb(udid),
            Command::StartIosPairableHost => self.start_ios_pairable_host(),
            Command::StopIosPairableHost => self.stop_ios_pairable_host(),
            Command::PairIosRemote { host, port, pin } => {
                self.spawn_pair_ios_remote(host, port, pin);
            }
            Command::SubmitIosRemotePin(pin) => {
                self.submit_ios_remote_pin(pin);
            }
            Command::StartQrPairing { service_name, code } => {
                self.start_qr_pairing(service_name, code);
            }
            Command::StopQrPairing => self.stop_qr_pairing(),
            Command::EnableTcpip => self.spawn_enable_tcpip(),
            Command::ScanMdns => self.spawn_scan_mdns(),
            Command::LoadOverview => self.spawn_load_overview(),
            Command::SetDeviceDisplaySize(size) => self.spawn_set_display_size(size),
            Command::SetDeviceDensity(density) => self.spawn_set_density(density),
            Command::ListDir(path) => self.spawn_list_dir(path),
            Command::PushFile {
                local,
                remote,
                overwrite,
            } => self.spawn_push_file(local, remote, overwrite),
            Command::PullFile {
                remote,
                local,
                overwrite,
            } => self.spawn_pull_file(remote, local, overwrite),
            Command::CreateDir(path) => self.spawn_create_dir(path),
            Command::Rename { from, to } => self.spawn_rename(from, to),
            Command::Delete(path) => self.spawn_delete(path),
            Command::StartMirror { max_size, bit_rate } => self.start_mirror(max_size, bit_rate),
            Command::StopMirror => {
                self.cancel_mirror_launch();
                self.stop_mirror_nonblocking();
            }
            Command::MirrorInput(input) => self.send_mirror_input(input),
            Command::CaptureScreenshot => self.spawn_capture_screenshot(),
            Command::StartShell => self.spawn_start_shell(None),
            Command::ShellLine(line) => self.shell_line(line),
            Command::StopShell => self.stop_shell_nonblocking(),
            Command::ListApps => self.spawn_list_apps(),
            Command::LaunchApp(package) => self.spawn_launch_app(package),
            Command::StopApp(package) => self.spawn_stop_app(package),
            Command::InstallApk(path) => self.spawn_install_apk(path),
            Command::StartLogcat => self.spawn_start_logcat(),
            Command::StopLogcat => self.stop_logcat_nonblocking(),
            Command::ResolveLogcatPids(package) => self.spawn_resolve_logcat_pids(package),
            Command::Shutdown => {}
        }
    }

    fn handle_internal(&mut self, msg: InternalMsg) {
        match msg {
            InternalMsg::DevicesListed { devices, silent } => match devices {
                Ok(list) => self.apply_device_list(list),
                Err(error) if !silent => self.emit_now(Event::Error(format_error(&error))),
                Err(_) => {}
            },
            InternalMsg::QrConnected { devices, serial } => {
                let _ = self.registry.reconcile(devices);
                self.select_device(serial.clone());
                self.emit_now(Event::QrPairingSuccess(serial));
            }
            InternalMsg::MirrorLaunched {
                epoch,
                launch_id,
                target,
                result,
            } => {
                let current_epoch = self.selection_epoch.load(Ordering::SeqCst);
                if epoch != current_epoch || launch_id != self.mirror_launch_seq {
                    // 已过期的投屏握手：立即释放其端口转发与流
                    if let Ok(stale) = result {
                        let transport = Arc::clone(&self.transport);
                        let serial = target.serial;
                        let port = stale.forwarded_port;
                        tokio::spawn(async move {
                            let _ = transport.remove_forward(&serial, port).await;
                        });
                    }
                    return;
                }
                self.mirror_launch_cancel = None;
                match result {
                    Ok(session) => self.attach_mirror(target, session),
                    Err(error) => self.emit_now(Event::MirrorFailed(format_error(&error))),
                }
            }
            InternalMsg::ShellStarted {
                epoch,
                result,
                pending_line,
            } => {
                if epoch != self.selection_epoch.load(Ordering::SeqCst) {
                    if let Ok(stale) = result {
                        tokio::spawn(async move {
                            let _ = stale.close().await;
                        });
                    }
                    return;
                }
                match result {
                    Ok(mut handle) => {
                        shell::pump_shell_output(
                            &mut handle,
                            self.events.clone(),
                            self.context.clone(),
                            false,
                        );
                        if let Some(line) = pending_line {
                            shell::send_line_to_shell(
                                &handle,
                                line,
                                self.events.clone(),
                                self.context.clone(),
                            );
                        }
                        self.shell = Some(handle);
                        self.emit_now(Event::Status("终端已连接".to_owned()));
                    }
                    Err(error) => self.emit_now(Event::Error(format_error(&error))),
                }
            }
            InternalMsg::LogcatPids {
                epoch,
                package,
                pids,
            } => {
                if epoch == self.selection_epoch.load(Ordering::SeqCst) {
                    self.emit_now(Event::LogcatPids { package, pids });
                }
            }
            InternalMsg::LogcatStarted { epoch, result } => {
                if epoch != self.selection_epoch.load(Ordering::SeqCst) {
                    if let Ok(stale) = result {
                        tokio::spawn(async move {
                            let _ = stale.close().await;
                        });
                    }
                    return;
                }
                match result {
                    Ok(mut handle) => {
                        shell::pump_shell_output(
                            &mut handle,
                            self.events.clone(),
                            self.context.clone(),
                            true,
                        );
                        self.logcat = Some(handle);
                        self.emit_now(Event::Status("日志流已开启".to_owned()));
                    }
                    Err(error) => self.emit_now(Event::Error(format_error(&error))),
                }
            }
            InternalMsg::ReloadDir(epoch, path) => {
                if epoch == self.selection_epoch.load(Ordering::SeqCst) {
                    self.spawn_list_dir(path);
                }
            }
            InternalMsg::ReloadApps(epoch) => {
                if epoch == self.selection_epoch.load(Ordering::SeqCst) {
                    self.spawn_list_apps();
                }
            }
            InternalMsg::ReloadOverviewAndMirror {
                epoch,
                restart_mirror,
            } => {
                if epoch == self.selection_epoch.load(Ordering::SeqCst) {
                    self.overview_in_flight.store(false, Ordering::SeqCst);
                    self.spawn_load_overview();
                    if restart_mirror
                        && (self.mirror.is_some() || self.mirror_launch_cancel.is_some())
                    {
                        let (max_size, bit_rate) = self.mirror_prefs;
                        self.start_mirror(max_size, bit_rate);
                    }
                }
            }
        }
    }

    pub(super) fn require_online(&mut self) -> Option<DeviceTarget> {
        if let Some(target) = &self.selected
            && self.registry.current_online(target).is_some()
        {
            return Some(target.clone());
        }
        self.emit_now(Event::Error("请先选择一台在线设备".to_owned()));
        None
    }

    pub(super) fn emit_now(&self, event: Event) {
        if SHUTTING_DOWN.load(Ordering::Relaxed) {
            return;
        }
        let events = self.events.clone();
        let context = self.context.clone();
        if events.try_send(event).is_ok() && !SHUTTING_DOWN.load(Ordering::Relaxed) {
            context.request_repaint();
        }
    }
}

pub(super) fn format_error(error: &BridgeError) -> String {
    if error.detail.is_empty() {
        error.message_key.clone()
    } else {
        format!("{}: {}", error.message_key, error.detail)
    }
}

pub(super) async fn emit(events: &mpsc::Sender<Event>, context: &egui::Context, event: Event) {
    if SHUTTING_DOWN.load(Ordering::Relaxed) {
        return;
    }
    let _ = events.send(event).await;
    if !SHUTTING_DOWN.load(Ordering::Relaxed) {
        context.request_repaint();
    }
}
