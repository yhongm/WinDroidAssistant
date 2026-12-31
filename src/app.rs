use std::time::{Duration, Instant};

use eframe::egui::{self, ColorImage, Key, TextureHandle, TextureOptions};
use winadb_domain::{
    ApplicationRecord, DeviceOverview, DeviceSnapshot, MdnsService, RemoteFileEntry, RemotePath,
};
use winadb_scrcpy::decoder::RgbaFrame;

use crate::layout;
use crate::qr::AdbQrSession;
use crate::runtime::{Command, Event, RuntimeHandle};
use crate::theme;

const MAX_LOG_CHARS: usize = 80_000;
const PREFS_STORAGE_KEY: &str = "winadb_prefs_v1";
const REPAINT_ACTIVE: Duration = Duration::from_millis(33);
const REPAINT_IDLE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Language {
    #[default]
    Zh,
    En,
}

impl Language {
    pub(crate) fn tr(self, zh: &'static str, en: &'static str) -> &'static str {
        match self {
            Self::Zh => zh,
            Self::En => en,
        }
    }

    pub(crate) fn toggle(self) -> Self {
        match self {
            Self::Zh => Self::En,
            Self::En => Self::Zh,
        }
    }

    pub(crate) fn button_label(self) -> &'static str {
        match self {
            Self::Zh => "EN",
            Self::En => "中文",
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PersistedPrefs {
    compact_ui: bool,
    show_left_sidebar: bool,
    show_right_workspace: bool,
    stream_max_size: Option<u32>,
    stream_bit_rate: u32,
    mirror_zoom: MirrorZoom,
    hide_system_apps: bool,
    connect_input: String,
    #[serde(default)]
    language: Language,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkspaceTab {
    Files,
    Apps,
    Logcat,
    Shell,
    Info,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum MirrorZoom {
    Fit,
    Percent50,
    Percent75,
    Percent100,
}

impl MirrorZoom {
    pub(crate) fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Fit => lang.tr("等比自适应", "Fit"),
            Self::Percent50 => lang.tr("等比 50%", "50%"),
            Self::Percent75 => lang.tr("等比 75%", "75%"),
            Self::Percent100 => lang.tr("原尺寸 100%", "100%"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogLevelFilter {
    All,
    WarnUp,
    ErrorOnly,
}

#[derive(Clone)]
pub(crate) struct ConfirmDelete {
    pub(crate) path: RemotePath,
    pub(crate) name: String,
}

pub struct WinAdbApp {
    pub(crate) runtime: RuntimeHandle,
    pub(crate) adb_path: String,
    pub(crate) adb_version: String,
    pub(crate) ios_env: Option<winadb_ios::IosEnvironment>,
    pub(crate) ios_wifi_services: Vec<winadb_ios::DiscoveredRpService>,
    pub(crate) ios_pair_host: String,
    pub(crate) ios_pair_port: String,
    pub(crate) ios_pair_pin: String,
    pub(crate) ios_pairing_waiting_pin: bool,
    pub(crate) ios_pairable_active: bool,
    pub(crate) ios_pairable_pin: Option<String>,
    pub(crate) ios_pairable_info: Option<String>,
    pub(crate) status: String,
    pub(crate) error: Option<String>,
    pub(crate) devices: DeviceSnapshot,
    pub(crate) pending_select: Option<winadb_domain::DeviceSerial>,
    pub(crate) overview: Option<DeviceOverview>,
    pub(crate) current_dir: RemotePath,
    pub(crate) entries: Vec<RemoteFileEntry>,
    pub(crate) path_edit: String,
    pub(crate) connect_input: String,
    pub(crate) pair_host: String,
    pub(crate) pair_port: String,
    pub(crate) pair_code: String,
    pub(crate) mdns: Vec<MdnsService>,
    pub(crate) mirror_connecting: bool,
    pub(crate) mirror_running: bool,
    pub(crate) control_ready: bool,
    pub(crate) mirror_size: (u32, u32),
    pub(crate) decoded_seen: u64,
    pub(crate) mirror_texture: Option<TextureHandle>,
    pub(crate) stream_max_size: Option<u32>,
    pub(crate) stream_bit_rate: u32,
    pub(crate) mirror_zoom: MirrorZoom,
    pub(crate) show_wm_controls: bool,
    pub(crate) wm_size_input: String,
    pub(crate) wm_density_input: String,
    pub(crate) show_left_sidebar: bool,
    pub(crate) show_right_workspace: bool,
    pub(crate) compact_ui: bool,
    pub(crate) mirror_only: bool,
    pub(crate) show_about: bool,
    pub(crate) language: Language,
    pub(crate) pair_dialog_open: bool,
    last_mirror_only_chrome: Option<bool>,
    #[cfg(not(windows))]
    pub(crate) mirror_only_resize_start: Option<(egui::Pos2, egui::Vec2)>,
    pub(crate) mirror_manual_scale: Option<f32>,
    pub(crate) active_tab: WorkspaceTab,
    pub(crate) qr_dialog_open: bool,
    pub(crate) qr_seed: u64,
    pub(crate) qr_session: Option<AdbQrSession>,
    pub(crate) qr_texture: Option<TextureHandle>,
    pub(crate) qr_status: String,
    pub(crate) screenshot: Option<TextureHandle>,
    pub(crate) screenshot_rgba: Option<(u32, u32, Vec<u8>)>,
    pub(crate) show_screenshot: bool,
    pub(crate) apps: Vec<ApplicationRecord>,
    pub(crate) app_filter: String,
    pub(crate) hide_system_apps: bool,
    pub(crate) shell_log: String,
    pub(crate) shell_input: String,
    pub(crate) shell_connected: bool,
    pub(crate) logcat: String,
    pub(crate) logcat_version: u64,
    pub(crate) logcat_cache_version: u64,
    pub(crate) logcat_cache_key: String,
    pub(crate) logcat_cached: String,
    pub(crate) logcat_running: bool,
    pub(crate) logcat_filter: String,
    pub(crate) logcat_package: String,
    pub(crate) logcat_tag: String,
    pub(crate) logcat_pids: Vec<u32>,
    pub(crate) logcat_pid_query: String,
    pub(crate) last_logcat_pid_refresh: Instant,
    pub(crate) logcat_level: LogLevelFilter,
    pub(crate) confirm_delete: Option<ConfirmDelete>,
    pub(crate) rename_target: Option<(RemotePath, String)>,
    pub(crate) mkdir_name: String,
    pub(crate) touch_down: bool,
    pub(crate) last_touch: Option<(u32, u32)>,
    pub(crate) last_overview_refresh: Instant,
    window_shot_path: Option<std::path::PathBuf>,
    window_shot_started: Instant,
    window_shot_requested: bool,
}

impl WinAdbApp {
    pub fn new(creation: &eframe::CreationContext<'_>) -> Self {
        theme::configure(&creation.egui_ctx);
        let runtime = crate::runtime::spawn(creation.egui_ctx.clone());
        let mut app = Self {
            runtime,
            adb_path: String::new(),
            adb_version: String::new(),
            ios_env: None,
            ios_wifi_services: Vec::new(),
            ios_pair_host: String::new(),
            ios_pair_port: String::new(),
            ios_pair_pin: String::new(),
            ios_pairing_waiting_pin: false,
            ios_pairable_active: false,
            ios_pairable_pin: None,
            ios_pairable_info: None,
            status: "正在定位 ADB…".to_owned(),
            error: None,
            devices: DeviceSnapshot::default(),
            pending_select: None,
            overview: None,
            current_dir: RemotePath::new("/sdcard").expect("sdcard path"),
            entries: Vec::new(),
            path_edit: "/sdcard".to_owned(),
            connect_input: String::new(),
            pair_host: String::new(),
            pair_port: "37099".to_owned(),
            pair_code: String::new(),
            mdns: Vec::new(),
            mirror_connecting: false,
            mirror_running: false,
            control_ready: false,
            mirror_size: (0, 0),
            decoded_seen: 0,
            mirror_texture: None,
            stream_max_size: Some(1280),
            stream_bit_rate: 8_000_000,
            mirror_zoom: MirrorZoom::Fit,
            show_wm_controls: false,
            wm_size_input: "1080x2400".to_owned(),
            wm_density_input: "420".to_owned(),
            show_left_sidebar: true,
            show_right_workspace: true,
            compact_ui: std::env::var_os("WINADB_COMPACT_UI").is_some(),
            mirror_only: false,
            show_about: false,
            language: Language::default(),
            pair_dialog_open: false,
            last_mirror_only_chrome: None,
            #[cfg(not(windows))]
            mirror_only_resize_start: None,
            mirror_manual_scale: None,
            active_tab: WorkspaceTab::Files,
            qr_dialog_open: false,
            qr_seed: 1,
            qr_session: None,
            qr_texture: None,
            qr_status: String::new(),
            screenshot: None,
            screenshot_rgba: None,
            show_screenshot: false,
            apps: Vec::new(),
            app_filter: String::new(),
            hide_system_apps: true,
            shell_log: String::new(),
            shell_input: String::new(),
            shell_connected: false,
            logcat: String::new(),
            logcat_version: 0,
            logcat_cache_version: u64::MAX,
            logcat_cache_key: String::new(),
            logcat_cached: String::new(),
            logcat_running: false,
            logcat_filter: String::new(),
            logcat_package: String::new(),
            logcat_tag: String::new(),
            logcat_pids: Vec::new(),
            logcat_pid_query: String::new(),
            last_logcat_pid_refresh: Instant::now(),
            logcat_level: LogLevelFilter::All,
            confirm_delete: None,
            rename_target: None,
            mkdir_name: String::new(),
            touch_down: false,
            last_touch: None,
            last_overview_refresh: Instant::now(),
            window_shot_path: std::env::var_os("WINADB_SAVE_WINDOW_SHOT")
                .map(std::path::PathBuf::from),
            window_shot_started: Instant::now(),
            window_shot_requested: false,
        };
        if let Some(storage) = creation.storage
            && let Some(raw) = storage.get_string(PREFS_STORAGE_KEY)
            && let Ok(prefs) = serde_json::from_str::<PersistedPrefs>(&raw)
        {
            app.compact_ui = prefs.compact_ui;
            app.show_left_sidebar = prefs.show_left_sidebar;
            app.show_right_workspace = prefs.show_right_workspace;
            app.stream_max_size = prefs.stream_max_size;
            app.stream_bit_rate = prefs.stream_bit_rate;
            app.mirror_zoom = prefs.mirror_zoom;
            app.hide_system_apps = prefs.hide_system_apps;
            app.language = prefs.language;
            if !prefs.connect_input.trim().is_empty() {
                app.connect_input = prefs.connect_input;
            }
        }
        if std::env::var_os("WINADB_COMPACT_UI").is_some() {
            app.compact_ui = true;
        }
        if std::env::var_os("WINADB_SHOW_QR").is_some() {
            app.open_qr_pairing(&creation.egui_ctx);
        }
        app
    }

    pub(crate) fn is_selected_ios(&self) -> bool {
        if let Some(s) = self.pending_select.as_ref().or(self.devices.selected.as_ref()) {
            return winadb_ios::is_ios_serial(s.as_str());
        }
        self.overview
            .as_ref()
            .is_some_and(|o| o.platform == winadb_domain::DevicePlatform::Ios)
    }

    pub(crate) fn send(&self, command: Command) {
        let _ = self.runtime.commands.send(command);
    }

    /// 包名变化或间隔到期时重新解析进程号，日志过滤才能跟上应用重启。
    pub(crate) fn refresh_logcat_pids(&mut self) {
        let package = self.logcat_package.trim().to_owned();
        if package.is_empty() {
            self.logcat_pids.clear();
            self.logcat_pid_query.clear();
            return;
        }
        let changed = package != self.logcat_pid_query;
        let due = self.last_logcat_pid_refresh.elapsed() >= Duration::from_secs(2);
        if !changed && !due {
            return;
        }
        if changed {
            self.logcat_pids.clear();
            self.logcat_pid_query.clone_from(&package);
        }
        self.last_logcat_pid_refresh = Instant::now();
        if winadb_domain::PackageName::new(&package).is_ok() {
            self.send(Command::ResolveLogcatPids(package));
        }
    }

    pub(crate) fn open_qr_pairing(&mut self, ctx: &egui::Context) {
        self.qr_dialog_open = true;
        self.refresh_qr_pairing(ctx);
    }

    pub(crate) fn refresh_qr_pairing(&mut self, ctx: &egui::Context) {
        self.qr_seed = self.qr_seed.wrapping_add(1);
        match AdbQrSession::generate(self.qr_seed) {
            Ok(session) => {
                let size = session.image_size as usize;
                let image = ColorImage::from_rgba_unmultiplied([size, size], &session.rgba);
                self.qr_texture = Some(ctx.load_texture("adb_qr", image, TextureOptions::NEAREST));
                self.qr_status =
                    "等待手机扫码（开发者选项 → 无线调试 → 使用二维码配对设备）…".to_owned();
                self.send(Command::StartQrPairing {
                    service_name: session.service_name.clone(),
                    code: session.pairing_code.clone(),
                });
                self.qr_session = Some(session);
            }
            Err(err) => {
                self.error = Some(err.to_owned());
            }
        }
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        let prev_selected = self.devices.selected.clone();
        while let Ok(event) = self.runtime.events.try_recv() {
            match event {
                Event::Status(text) => {
                    let is_background_stream = text == "日志流已开启" || text == "终端已连接";
                    self.status = text;
                    if !is_background_stream {
                        self.error = None;
                    }
                }
                Event::Error(text) => self.error = Some(text),
                Event::AdbReady { path, version } => {
                    self.adb_path = path;
                    self.adb_version = version;
                    self.status = "ADB 已就绪".to_owned();
                }
                Event::IosEnvironment(env) => {
                    self.ios_env = Some(env);
                }
                Event::IosWifiServices(services) => {
                    self.ios_wifi_services = services;
                }
                Event::IosPairingWaitingPin(waiting) => {
                    self.ios_pairing_waiting_pin = waiting;
                }
                Event::IosPairableHostState { active, pin, info } => {
                    self.ios_pairable_active = active;
                    if let Some(p) = pin {
                        self.ios_pairable_pin = Some(p);
                    } else if !active {
                        self.ios_pairable_pin = None;
                    }
                    if let Some(i) = info {
                        self.ios_pairable_info = Some(i);
                    } else if !active {
                        self.ios_pairable_info = None;
                    }
                }
                Event::Devices(snapshot) => {
                    let changed = snapshot.selected != prev_selected;
                    if snapshot.selected.is_some() && snapshot.selected == self.pending_select {
                        self.pending_select = None;
                    }
                    if snapshot.selected.is_none() || changed {
                        self.logcat_running = false;
                        self.shell_connected = false;
                        self.logcat_pids.clear();
                        self.logcat_pid_query.clear();
                    }
                    if snapshot.selected.is_none() {
                        self.mirror_connecting = false;
                        self.mirror_running = false;
                        self.control_ready = false;
                        self.mirror_texture = None;
                        self.mirror_only = false;
                    }
                    self.devices = snapshot;
                    if changed && self.devices.selected.is_some() {
                        if !self.mirror_running {
                            self.mirror_connecting = true;
                        }
                        if self.is_selected_ios() {
                            if self.active_tab == WorkspaceTab::Shell {
                                self.active_tab = WorkspaceTab::Info;
                            }
                            if self.current_dir.as_str() == "/sdcard" {
                                self.current_dir = RemotePath::new("/").expect("root path");
                                self.path_edit = "/".to_owned();
                            }
                            self.show_wm_controls = false;
                        }
                        let active = self.active_tab;
                        self.ensure_tab_data_started(active);
                    }
                }
                Event::Overview(overview) => self.overview = Some(*overview),
                Event::Directory { path, entries } => {
                    self.path_edit = path.as_str().to_owned();
                    self.current_dir = path;
                    self.entries = entries;
                }
                Event::TransferDone(text) => self.status = text,
                Event::MirrorStarted { width, height } => {
                    self.mirror_connecting = false;
                    self.mirror_running = true;
                    self.control_ready = false;
                    self.mirror_size = (width, height);
                    self.mirror_manual_scale = None;
                    self.status = format!("投屏已启动 {width}×{height}");
                }
                Event::MirrorStopped => {
                    self.mirror_connecting = false;
                    self.mirror_running = false;
                    self.control_ready = false;
                    self.mirror_texture = None;
                    self.mirror_only = false;
                }
                Event::MirrorFailed(text) => {
                    self.mirror_connecting = false;
                    self.mirror_running = false;
                    self.control_ready = false;
                    self.mirror_only = false;
                    self.error = Some(text);
                }
                Event::ControlReady => {
                    self.control_ready = true;
                    self.status = "遥控通道已就绪".to_owned();
                }
                Event::Screenshot {
                    width,
                    height,
                    rgba,
                } => {
                    let image = ColorImage::from_rgba_unmultiplied(
                        [width as usize, height as usize],
                        &rgba,
                    );
                    self.screenshot =
                        Some(ctx.load_texture("screenshot", image, TextureOptions::LINEAR));
                    self.screenshot_rgba = Some((width, height, rgba.clone()));
                    self.show_screenshot = true;
                    let file_name = crate::mapping::screenshot_filename();
                    let target_path = crate::mapping::default_downloads_dir().join(&file_name);
                    if let Some(buffer) = image::RgbaImage::from_raw(width, height, rgba) {
                        match buffer.save(&target_path) {
                            Ok(()) => {
                                self.status = format!("截图已保存: {}", target_path.display());
                            }
                            Err(err) => {
                                self.error = Some(format!("截图保存失败: {err}"));
                            }
                        }
                    } else {
                        self.status = "截图完成".to_owned();
                    }
                }
                Event::ShellOutput(text) => append_capped(&mut self.shell_log, &text),
                Event::Apps(apps) => self.apps = apps,
                Event::Logcat(text) => {
                    append_capped(&mut self.logcat, &text);
                    self.logcat_version = self.logcat_version.wrapping_add(1);
                }
                Event::LogcatPids { package, pids } => {
                    if package == self.logcat_package.trim() {
                        self.logcat_pids = pids;
                    }
                }
                Event::Mdns(services) => {
                    self.mdns = services;
                    self.status = format!("发现 {} 个无线调试服务", self.mdns.len());
                }
                Event::QrPairingStatus(text) => {
                    self.qr_status = text;
                }
                Event::QrPairingSuccess(serial) => {
                    self.qr_dialog_open = false;
                    self.status = format!("无线扫码连接成功：{}", serial.as_str());
                    self.error = None;
                }
            }
        }
        self.sync_mirror_texture(ctx);
        if self.devices.selected.is_some()
            && self.pending_select.is_none()
            && self.last_overview_refresh.elapsed() > Duration::from_secs(30)
        {
            self.last_overview_refresh = Instant::now();
            self.send(Command::LoadOverview);
        }
    }

    fn sync_mirror_texture(&mut self, ctx: &egui::Context) {
        let Ok(slot) = self.runtime.frames.lock() else {
            return;
        };
        if slot.decoded == self.decoded_seen {
            return;
        }
        let Some(frame) = slot.frame.clone() else {
            return;
        };
        self.decoded_seen = slot.decoded;
        drop(slot);
        self.upload_frame(ctx, &frame);
    }

    fn upload_frame(&mut self, ctx: &egui::Context, frame: &RgbaFrame) {
        let image = ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
        match &mut self.mirror_texture {
            Some(texture) => texture.set(image, TextureOptions::LINEAR),
            None => {
                self.mirror_texture =
                    Some(ctx.load_texture("mirror", image, TextureOptions::LINEAR));
            }
        }
        self.mirror_size = (frame.width as u32, frame.height as u32);
    }
}

impl WinAdbApp {
    pub(crate) fn can_enter_mirror_only(&self) -> bool {
        layout::can_enter_mirror_only(self.mirror_running, self.mirror_texture.is_some())
    }

    pub(crate) fn enter_mirror_only(&mut self) {
        if !self.can_enter_mirror_only() {
            self.mirror_only = false;
            self.status = "请先连接设备并成功投屏后再进入仅远程桌面".to_owned();
            return;
        }
        self.mirror_only = true;
        self.mirror_manual_scale = None;
        self.mirror_zoom = MirrorZoom::Fit;
        self.qr_dialog_open = false;
        self.show_screenshot = false;
        self.show_wm_controls = false;
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let (toggle_compact, toggle_mirror_only, refresh, screenshot) = ctx.input(|input| {
            let cmd = input.modifiers.command || input.modifiers.ctrl;
            let shift = input.modifiers.shift;
            (
                cmd && shift && input.key_pressed(Key::M),
                cmd && shift && input.key_pressed(Key::F),
                input.key_pressed(Key::F5) || (cmd && !shift && input.key_pressed(Key::R)),
                cmd && shift && input.key_pressed(Key::S),
            )
        });
        if toggle_compact {
            self.compact_ui = !self.compact_ui;
            self.status = if self.compact_ui {
                "已切换至精简 UI 模式（Ctrl+Shift+M）".to_owned()
            } else {
                "已切换至完整 UI 模式（Ctrl+Shift+M）".to_owned()
            };
        }
        if toggle_mirror_only {
            if self.mirror_only {
                self.mirror_only = false;
            } else {
                self.enter_mirror_only();
            }
        }
        if refresh {
            self.send(Command::RefreshDevices);
            self.status = "正在刷新设备列表…".to_owned();
        }
        if screenshot {
            self.send(Command::CaptureScreenshot);
            self.status = "正在截取设备屏幕…".to_owned();
        }
    }

    fn handle_window_shot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.window_shot_path.clone() else {
            return;
        };
        if self.window_shot_started.elapsed() < Duration::from_secs(1) {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::Vec2::new(
                1520.0, 900.0,
            )));
        }
        if !self.window_shot_requested {
            let elapsed = self.window_shot_started.elapsed();
            let ready = (self.decoded_seen >= 2 && elapsed >= Duration::from_secs(2))
                || elapsed >= Duration::from_secs(8);
            if ready {
                self.window_shot_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            }
        }
        let image = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            let [w, h] = image.size;
            let bytes = image.as_raw();
            let _ = image::save_buffer(&path, bytes, w as u32, h as u32, image::ColorType::Rgba8);
            self.window_shot_path = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl eframe::App for WinAdbApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if self.mirror_only {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            theme::PANEL.to_normalized_gamma_f32()
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events(ctx);
        self.handle_shortcuts(ctx);
        if self.mirror_only && ctx.input(|input| input.key_pressed(Key::Escape)) {
            self.mirror_only = false;
        }
        // 仅远程桌面移除边框与标题栏并放开最小窗口尺寸，通过右下角拖手整体缩放。
        if self.last_mirror_only_chrome != Some(self.mirror_only) {
            self.last_mirror_only_chrome = Some(self.mirror_only);
            ctx.send_viewport_cmd(egui::ViewportCommand::Transparent(self.mirror_only));
            ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(!self.mirror_only));
            let min_size = if self.mirror_only {
                egui::Vec2::new(240.0, 240.0)
            } else {
                egui::Vec2::new(1120.0, 700.0)
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(min_size));
        }
        let chrome = layout::mirror_chrome(
            self.mirror_only,
            self.show_left_sidebar,
            self.show_right_workspace,
        );
        if chrome.top_bar {
            self.draw_top(ctx);
        }
        if chrome.left_panel {
            self.draw_left(ctx);
        } else if chrome.rails && !self.show_left_sidebar {
            self.draw_collapsed_rail(ctx, true);
        }
        if chrome.right_panel {
            self.draw_right_workspace(ctx);
        } else if chrome.rails && !self.show_right_workspace {
            self.draw_collapsed_rail(ctx, false);
        }
        if self.mirror_only {
            self.draw_mirror_only(ctx);
        } else {
            self.draw_mirror_pod(ctx);
        }
        if chrome.dialogs {
            self.draw_dialogs(ctx);
        }
        self.handle_window_shot(ctx);
        let active = self.mirror_running
            || self.mirror_connecting
            || self.logcat_running
            || self.shell_connected
            || self.qr_dialog_open;
        ctx.request_repaint_after(if active { REPAINT_ACTIVE } else { REPAINT_IDLE });
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let prefs = PersistedPrefs {
            compact_ui: self.compact_ui,
            show_left_sidebar: self.show_left_sidebar,
            show_right_workspace: self.show_right_workspace,
            stream_max_size: self.stream_max_size,
            stream_bit_rate: self.stream_bit_rate,
            mirror_zoom: self.mirror_zoom,
            hide_system_apps: self.hide_system_apps,
            connect_input: self.connect_input.clone(),
            language: self.language,
        };
        if let Ok(json) = serde_json::to_string(&prefs) {
            storage.set_string(PREFS_STORAGE_KEY, json);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.runtime.shutdown();
    }
}

fn append_capped(buffer: &mut String, chunk: &str) {
    buffer.push_str(chunk);
    if buffer.len() > MAX_LOG_CHARS {
        let mut drain = buffer.len() - MAX_LOG_CHARS;
        while drain < buffer.len() && !buffer.is_char_boundary(drain) {
            drain += 1;
        }
        buffer.drain(..drain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_tr_returns_matching_locale() {
        assert_eq!(Language::Zh.tr("中文", "English"), "中文");
        assert_eq!(Language::En.tr("中文", "English"), "English");
    }

    #[test]
    fn persisted_prefs_roundtrip_with_language_and_empty_ip() {
        let prefs = PersistedPrefs {
            compact_ui: false,
            show_left_sidebar: true,
            show_right_workspace: true,
            stream_max_size: Some(1280),
            stream_bit_rate: 8_000_000,
            mirror_zoom: MirrorZoom::Fit,
            hide_system_apps: true,
            connect_input: String::new(),
            language: Language::En,
        };
        let json = serde_json::to_string(&prefs).expect("serialize prefs");
        let parsed: PersistedPrefs = serde_json::from_str(&json).expect("deserialize prefs");
        assert_eq!(parsed.language, Language::En);
        assert_eq!(parsed.stream_max_size, Some(1280));
        assert!(parsed.connect_input.is_empty());
    }

    #[test]
    fn append_capped_preserves_utf8_boundaries() {
        let mut buf = "你".repeat(MAX_LOG_CHARS / 3);
        append_capped(&mut buf, "世界");
        assert!(buf.len() <= MAX_LOG_CHARS);
        assert!(buf.ends_with("世界"));
    }
}
