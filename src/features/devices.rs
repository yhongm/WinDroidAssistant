use std::time::Instant;

use eframe::egui::{self, Color32, RichText, Sense, Vec2};
use winadb_domain::DeviceState;

use crate::app::{Language, WinAdbApp};
use crate::icons::{Icon, IconButtonStyle, icon_button, icon_button_styled};
use crate::layout::CTRL_HEIGHT;
use crate::mapping::parse_endpoint;
use crate::runtime::Command;
use crate::theme::{ACCENT, CARD, LINE, MUTED, aligned_row, aligned_wrap_row};

impl WinAdbApp {
    pub(crate) fn draw_left(&mut self, ctx: &egui::Context) {
        let lang = self.language;
        egui::SidePanel::left("devices")
            .resizable(true)
            .default_width(215.0)
            .width_range(195.0..=300.0)
            .show(ctx, |ui| {
                let panel_w = ui.min_rect().width().clamp(195.0, 300.0);
                ui.set_max_width(panel_w);
                egui::ScrollArea::vertical()
                    .scroll_source(egui::scroll_area::ScrollSource {
                        drag: false,
                        ..egui::scroll_area::ScrollSource::ALL
                    })
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        aligned_row(ui, |ui| {
                            ui.heading(lang.tr("设备", "Devices"));
                            ui.label(
                                RichText::new(format!("({})", self.devices.devices.len()))
                                    .small()
                                    .color(MUTED),
                            );
                            if self.can_fold_after_mirror() {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if icon_button(
                                            ui,
                                            Icon::CollapseLeft,
                                            "收起",
                                            self.compact_ui,
                                            None,
                                        )
                                        .on_hover_text("折叠左侧设备列表")
                                        .clicked()
                                        {
                                            self.show_left_sidebar = false;
                                        }
                                    },
                                );
                            }
                        });
                        ui.add_space(4.0);

                        let active_serial = self
                            .pending_select
                            .clone()
                            .or_else(|| self.devices.selected.clone());
                        let mut select_clicked = None;
                        let card_w = (ui.available_width() - 4.0).max(120.0);

                        let android_records: Vec<_> = self
                            .devices
                            .devices
                            .iter()
                            .filter(|r| r.descriptor.platform.is_android())
                            .cloned()
                            .collect();
                        let ios_records: Vec<_> = self
                            .devices
                            .devices
                            .iter()
                            .filter(|r| r.descriptor.platform.is_ios())
                            .cloned()
                            .collect();

                        // --- Android 分组 ---
                        aligned_row(ui, |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} ({})",
                                    lang.tr("Android 设备", "Android Devices"),
                                    android_records.len()
                                ))
                                .small()
                                .strong()
                                .color(MUTED),
                            );
                        });
                        ui.add_space(2.0);
                        if android_records.is_empty() {
                            ui.label(
                                RichText::new(lang.tr("未发现 Android 设备", "No Android devices"))
                                    .small()
                                    .color(MUTED),
                            );
                        }
                        for record in &android_records {
                            if let Some(s) = draw_device_card(
                                ui,
                                record,
                                active_serial.as_ref(),
                                self.pending_select.as_ref(),
                                self.devices.selected.as_ref(),
                                card_w,
                                lang,
                            ) {
                                select_clicked = Some(s);
                            }
                            ui.add_space(4.0);
                        }

                        // Android 无线调试与连接归入 Android 区域
                        ui.add_space(4.0);
                        self.draw_android_wireless_section(ui, ctx, lang);

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // --- iOS 分组 ---
                        aligned_row(ui, |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} ({})",
                                    lang.tr("iOS 设备", "iOS Devices"),
                                    ios_records.len()
                                ))
                                .small()
                                .strong()
                                .color(MUTED),
                            );
                        });
                        ui.label(
                            RichText::new(lang.tr(
                                "支持 iOS 17+（需开启开发者模式）",
                                "Supports iOS 17+ (Developer Mode required)",
                            ))
                            .small()
                            .color(MUTED),
                        );
                        ui.add_space(2.0);

                        if let Some(ios_env) = &self.ios_env {
                            if !ios_env.usbmuxd_available && ios_records.is_empty() {
                                egui::Frame::new()
                                    .fill(Color32::from_rgb(38, 30, 18))
                                    .stroke(egui::Stroke::new(1.0, Color32::from_rgb(168, 120, 48)))
                                    .corner_radius(6.0)
                                    .inner_margin(6.0)
                                    .show(ui, |ui| {
                                        if cfg!(target_os = "macos") {
                                            ui.label(
                                                RichText::new(lang.tr(
                                                    "未检测到系统 usbmuxd 服务",
                                                    "macOS usbmuxd service not found",
                                                ))
                                                .small()
                                                .strong()
                                                .color(Color32::from_rgb(245, 198, 108)),
                                            );
                                            ui.label(
                                                RichText::new(lang.tr(
                                                    "请重新插拔数据线，或确认 /var/run/usbmuxd 正常运行。",
                                                    "Replug the USB cable and verify /var/run/usbmuxd is running.",
                                                ))
                                                .small()
                                                .color(MUTED),
                                            );
                                        } else {
                                            ui.label(
                                                RichText::new(lang.tr(
                                                    "未检测到「Apple 设备」驱动",
                                                    "Apple Devices driver not found",
                                                ))
                                                .small()
                                                .strong()
                                                .color(Color32::from_rgb(245, 198, 108)),
                                            );
                                            ui.label(
                                                RichText::new(lang.tr(
                                                    "请先安装 Microsoft Store「Apple 设备」或 iTunes 以启用 iPhone 连接。",
                                                    "Install Apple Devices (Microsoft Store) or iTunes to enable iPhone support.",
                                                ))
                                                .small()
                                                .color(MUTED),
                                            );
                                            ui.hyperlink_to(
                                                RichText::new(lang.tr(
                                                    "前往 Microsoft Store 安装",
                                                    "Open Microsoft Store",
                                                ))
                                                .small()
                                                .color(ACCENT),
                                                "https://apps.microsoft.com/detail/9NP83LWLPZ9K",
                                            );
                                        }
                                    });
                                ui.add_space(4.0);
                            } else if ios_env.ffmpeg_path.is_none() {
                                let msg = if cfg!(target_os = "macos") {
                                    lang.tr(
                                        "提示：未检测到 ffmpeg（可执行 brew install ffmpeg），iPhone 画面将无法解码。",
                                        "Hint: ffmpeg not found (run: brew install ffmpeg); iOS video cannot decode.",
                                    )
                                } else {
                                    lang.tr(
                                        "提示：未检测到 ffmpeg，iPhone 画面将无法解码。",
                                        "Hint: ffmpeg not found; iOS video cannot decode.",
                                    )
                                };
                                ui.label(
                                    RichText::new(msg)
                                        .small()
                                        .color(Color32::from_rgb(245, 198, 108)),
                                );
                                ui.add_space(4.0);
                            }
                        }

                        if ios_records.is_empty() {
                            let driver_ready = self
                                .ios_env
                                .as_ref()
                                .is_some_and(|e| e.usbmuxd_available);
                            if driver_ready {
                                egui::Frame::new()
                                    .fill(Color32::from_rgb(16, 22, 30))
                                    .stroke(egui::Stroke::new(1.0, LINE))
                                    .corner_radius(6.0)
                                    .inner_margin(6.0)
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(lang.tr(
                                                "未连接 iPhone / iPad",
                                                "No iPhone / iPad connected",
                                            ))
                                            .small()
                                            .color(MUTED),
                                        );
                                        let guide = if cfg!(target_os = "macos") {
                                            lang.tr(
                                                "1. 数据线连接并在访达 (Finder) 中信任此 Mac\n2. 手机点击「信任此电脑」\n3. 开启「隐私与安全性 → 开发者模式」\n提示：USB 配对并勾选 Wi-Fi 显示后可无线连接",
                                                "1. Connect via USB and trust in Finder\n2. Tap Trust This Computer on iPhone\n3. Enable Developer Mode in Privacy & Security\nTip: Wi-Fi works after USB pairing + Wi-Fi sync",
                                            )
                                        } else {
                                            lang.tr(
                                                "1. 数据线连接并在「Apple 设备」中配对\n2. 手机点击「信任此电脑」\n3. 开启「隐私与安全性 → 开发者模式」\n提示：USB 配对并勾选 Wi-Fi 同步后可无线连接",
                                                "1. Connect via USB and pair in Apple Devices\n2. Tap Trust This Computer on iPhone\n3. Enable Developer Mode in Privacy & Security\nTip: Wi-Fi works after USB pairing + Wi-Fi sync",
                                            )
                                        };
                                        ui.label(RichText::new(guide).small().color(MUTED));
                                    });
                            }
                        } else {
                            for record in &ios_records {
                                if record.descriptor.state == DeviceState::Unauthorized {
                                    let msg = if cfg!(target_os = "macos") {
                                        lang.tr(
                                            "请在访达 (Finder) 中完成配对，并在 iPhone 上点击「信任」",
                                            "Pair in Finder and tap Trust on iPhone",
                                        )
                                    } else {
                                        lang.tr(
                                            "请在「Apple 设备」中完成配对，并在 iPhone 上点击「信任」",
                                            "Pair in Apple Devices and tap Trust on iPhone",
                                        )
                                    };
                                    ui.label(
                                        RichText::new(msg)
                                            .small()
                                            .color(Color32::from_rgb(245, 198, 108)),
                                    );
                                }
                                if let Some(s) = draw_device_card(
                                    ui,
                                    record,
                                    active_serial.as_ref(),
                                    self.pending_select.as_ref(),
                                    self.devices.selected.as_ref(),
                                    card_w,
                                    lang,
                                ) {
                                    select_clicked = Some(s);
                                }
                                ui.add_space(4.0);
                            }
                        }
                        if let Some(serial) = select_clicked {
                            self.pending_select = Some(serial.clone());
                            self.status = format!("正在切换至设备 {} …", serial.as_str());
                            self.error = None;
                            self.overview = None;
                            self.entries.clear();
                            self.apps.clear();
                            self.logcat.clear();
                            self.logcat_version = self.logcat_version.wrapping_add(1);
                            self.logcat_cached.clear();
                            self.mirror_texture = None;
                            self.mirror_connecting = true;
                            self.mirror_running = false;
                            self.mirror_manual_scale = None;
                            self.control_ready = false;
                            self.logcat_running = false;
                            self.shell_connected = false;
                            self.last_overview_refresh = Instant::now();
                            self.send(Command::SelectDevice(serial));
                        }

                        // iOS 无线 RemotePairing 配对与扫描
                        ui.add_space(4.0);
                        self.draw_ios_wireless_section(ui, lang);

                        ui.add_space(10.0);
                        ui.separator();
                        ui.vertical_centered(|ui| {
                            ui.hyperlink_to(
                                RichText::new("author:yhongm").small().color(MUTED),
                                "https://github.com/yhongm/WinDroidAssistant",
                            )
                            .on_hover_text("https://github.com/yhongm/WinDroidAssistant");
                        });
                    });
            });
    }

    fn draw_ios_wireless_section(&mut self, ui: &mut egui::Ui, lang: Language) {
        egui::CollapsingHeader::new(
            RichText::new(lang.tr(
                "iOS 无线配对 (RemotePairing)",
                "iOS Wireless (RemotePairing)",
            ))
            .small(),
        )
        .default_open(false)
        .show(ui, |ui| {
            let full_btn_w = ui.available_width();

            // 1) Primary path (iOS 17+, Windows & macOS): USB one-click wireless pairing
            let usb_ios_udid = self
                .devices
                .selected
                .as_ref()
                .filter(|s| winadb_ios::is_ios_serial(s.as_str()))
                .map(|s| s.as_str().to_owned())
                .or_else(|| {
                    self.devices
                        .devices
                        .iter()
                        .find(|r| {
                            r.descriptor.platform == winadb_domain::DevicePlatform::Ios
                                && r.descriptor.device.as_deref() == Some("USB")
                        })
                        .map(|r| r.descriptor.serial.as_str().to_owned())
                });
            if let Some(udid) = usb_ios_udid {
                if icon_button_styled(
                    ui,
                    Icon::Wifi,
                    lang.tr("USB 启用无线配对", "Enable Wi-Fi Pairing (USB)"),
                    IconButtonStyle {
                        icon_only: self.compact_ui,
                        fg: ACCENT,
                        min_size: Vec2::new(full_btn_w, 28.0),
                        ..Default::default()
                    },
                )
                .on_hover_text(lang.tr(
                    "通过 USB (remotepairingdeviced) 生成配对记录，完成后拔线即可走 Wi-Fi TLS-PSK 隧道",
                    "Pairs over USB remotepairingdeviced so unplugging switches to Wi-Fi TLS-PSK tunnel",
                ))
                .clicked()
                {
                    self.send(Command::PairIosViaUsb(udid));
                }
                ui.add_space(3.0);
            }

            // 2) Secondary path (iOS 27+ pure wireless): PairableHost responder broadcast
            let host_btn_label = if self.ios_pairable_active {
                lang.tr("停止反向配对广播", "Stop PairableHost Broadcast")
            } else {
                lang.tr("开启反向配对广播 (iOS 27+)", "Start PairableHost (iOS 27+)")
            };
            if icon_button_styled(
                ui,
                Icon::Radar,
                host_btn_label,
                IconButtonStyle {
                    icon_only: self.compact_ui,
                    min_size: Vec2::new(full_btn_w, 26.0),
                    ..Default::default()
                },
            )
            .clicked()
            {
                if self.ios_pairable_active {
                    self.send(Command::StopIosPairableHost);
                } else {
                    self.send(Command::StartIosPairableHost);
                }
            }
            if self.ios_pairable_active {
                egui::Frame::new()
                    .fill(Color32::from_rgb(16, 28, 34))
                    .stroke(egui::Stroke::new(1.0, ACCENT))
                    .corner_radius(6.0)
                    .inner_margin(6.0)
                    .show(ui, |ui| {
                        if let Some(info) = &self.ios_pairable_info {
                            ui.label(RichText::new(info).small().color(MUTED));
                        }
                        if let Some(pin) = &self.ios_pairable_pin {
                            ui.label(
                                RichText::new(format!(
                                    "{} {pin}",
                                    lang.tr("请在手机输入配对码：", "Enter PIN on iPhone:")
                                ))
                                .strong()
                                .color(Color32::from_rgb(245, 198, 108)),
                            );
                        } else {
                            ui.label(
                                RichText::new(lang.tr(
                                    "广播中…请在 iPhone「设置 → 开发者」中选择本机配对",
                                    "Advertising... select this host in iPhone Settings -> Developer",
                                ))
                                .small()
                                .color(Color32::from_rgb(245, 198, 108)),
                            );
                        }
                    });
                ui.add_space(3.0);
            }

            // 3) Scan local `_remotepairing._tcp` services
            if icon_button_styled(
                ui,
                Icon::Radar,
                lang.tr("扫描无线 iPhone", "Scan Wi-Fi iPhone"),
                IconButtonStyle {
                    icon_only: self.compact_ui,
                    min_size: Vec2::new(full_btn_w, 26.0),
                    ..Default::default()
                },
            )
            .clicked()
            {
                self.send(Command::ScanIosWifi);
            }
            if !self.ios_wifi_services.is_empty() {
                ui.add_space(2.0);
                let mut connect_udid: Option<String> = None;
                let mut unpaired_clicked = false;
                for svc in &self.ios_wifi_services {
                    let is_paired = svc.paired_udid.is_some();
                    let tag = if is_paired {
                        lang.tr("[已配对]", "[Paired]")
                    } else {
                        lang.tr("[未配对]", "[Unpaired]")
                    };
                    let label = format!("{tag} {}:{}", svc.host, svc.port);
                    let fg = if is_paired { Some(ACCENT) } else { None };
                    if icon_button(ui, Icon::Wifi, &label, false, fg)
                        .on_hover_text(if is_paired {
                            lang.tr(
                                "点击直接通过 Wi-Fi TLS-PSK 隧道连接投屏",
                                "Click to connect and mirror via Wi-Fi TLS-PSK tunnel",
                            )
                        } else {
                            svc.instance_name.as_str()
                        })
                        .clicked()
                    {
                        if let Some(udid) = &svc.paired_udid {
                            connect_udid = Some(udid.clone());
                        } else {
                            self.ios_pair_host = svc.host.to_string();
                            self.ios_pair_port = svc.port.to_string();
                            unpaired_clicked = true;
                        }
                    }
                }
                if let Some(udid) = connect_udid
                    && let Ok(serial) = winadb_domain::DeviceSerial::new(format!("ios:{udid}"))
                {
                    self.pending_select = Some(serial.clone());
                    self.status = lang
                        .tr(
                            "正在通过 Wi-Fi TLS-PSK 隧道连接 iPhone…",
                            "Connecting to iPhone over Wi-Fi TLS-PSK tunnel...",
                        )
                        .to_owned();
                    self.error = None;
                    self.mirror_connecting = true;
                    self.mirror_running = false;
                    self.send(Command::SelectDevice(serial));
                } else if unpaired_clicked {
                    self.status = lang
                        .tr(
                            "该 iPhone 尚未配对，请先插线点击「USB 启用无线配对」或使用 iOS 27+ 反向配对广播",
                            "This iPhone is not paired yet. Use USB pairing or iOS 27+ PairableHost first.",
                        )
                        .to_owned();
                }
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new(lang.tr(
                    "提示：iPhone 禁止 Wi-Fi 直接发起配对（allowsPairSetup=false）。请优先插线点击「USB 启用无线配对」，或使用 iOS 27+ 反向配对广播。",
                    "Note: iPhone disables direct Wi-Fi pair-setup (allowsPairSetup=false). Use USB pairing (iOS 17+) or PairableHost (iOS 27+).",
                ))
                .small()
                .color(MUTED),
            );
        });
    }

    fn draw_android_wireless_section(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        lang: Language,
    ) {
        ui.label(
            RichText::new(lang.tr("无线调试与连接 (ADB)", "Wireless Debugging (ADB)"))
                .small()
                .color(MUTED),
        );
        let full_btn_w = ui.available_width();
        if icon_button_styled(
            ui,
            Icon::QrCode,
            lang.tr("二维码扫码连接 (推荐)", "QR Code Pair"),
            IconButtonStyle {
                icon_only: self.compact_ui,
                fg: ACCENT,
                min_size: Vec2::new(full_btn_w, 30.0),
                ..Default::default()
            },
        )
        .clicked()
        {
            self.open_qr_pairing(ctx);
        }

        ui.add_space(4.0);
        aligned_row(ui, |ui| {
            let btn_reserve = if self.compact_ui { 36.0 } else { 70.0 };
            let input_w = (ui.available_width() - btn_reserve).max(80.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.connect_input)
                    .hint_text("IP:端口")
                    .desired_width(input_w)
                    .min_size(Vec2::new(input_w, CTRL_HEIGHT)),
            );
            if icon_button(
                ui,
                Icon::Link,
                lang.tr("连接", "Connect"),
                self.compact_ui,
                None,
            )
            .clicked()
                && let Some((host, port)) = parse_endpoint(&self.connect_input)
            {
                self.send(Command::Connect { host, port });
            }
        });
        aligned_wrap_row(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let has_selected = self.devices.selected.is_some() && !self.is_selected_ios();
            ui.add_enabled_ui(has_selected, |ui| {
                if icon_button(
                    ui,
                    Icon::Unlink,
                    lang.tr("断开", "Disconnect"),
                    self.compact_ui,
                    None,
                )
                .on_hover_text(lang.tr(
                    "断开当前选中设备的 ADB 连接",
                    "Disconnect selected device",
                ))
                .on_disabled_hover_text(lang.tr("请先选择要断开的 Android 设备", "Select an Android device first"))
                .clicked()
                {
                    self.send(Command::DisconnectSelected);
                }
            });
            if icon_button(
                ui,
                Icon::Wifi,
                lang.tr("开启 TCPIP", "TCP/IP"),
                self.compact_ui,
                None,
            )
            .on_hover_text(lang.tr(
                "以 5555 端口开启 ADB TCPIP 无线调试",
                "Enable ADB TCP/IP on port 5555",
            ))
            .clicked()
            {
                self.send(Command::EnableTcpip);
            }
            if icon_button(
                ui,
                Icon::Radar,
                lang.tr("扫描 mDNS", "Scan mDNS"),
                self.compact_ui,
                None,
            )
            .clicked()
            {
                self.send(Command::ScanMdns);
            }
        });

        if !self.mdns.is_empty() {
            ui.label(RichText::new("发现的无线服务:").small().color(MUTED));
            let mut mdns_clicked = None;
            for service in &self.mdns {
                let is_pairing = service.service_type.contains("pairing");
                let (icon, tag) = if is_pairing {
                    (Icon::Key, "[配对]")
                } else {
                    (Icon::Wifi, "[连接]")
                };
                let label = format!("{tag} {}", service.address);
                if icon_button(ui, icon, &label, false, None)
                    .on_hover_text(format!("{}\n{}", service.name, service.service_type))
                    .clicked()
                {
                    mdns_clicked = Some((service.address.clone(), !is_pairing));
                }
            }
            if let Some((address, auto_connect)) = mdns_clicked {
                if auto_connect {
                    self.connect_input = address.clone();
                    if let Some((host, port)) = parse_endpoint(&address) {
                        self.send(Command::Connect { host, port });
                    }
                } else if let Some((host, port)) = parse_endpoint(&address) {
                    self.pair_host = host.clone();
                    self.pair_port = port.to_string();
                    self.pair_code.clear();
                    self.pair_dialog_open = true;
                    self.status = format!("已识别配对服务 {host}:{port}，请输入 6 位配对码");
                }
            }
        }

        ui.add_space(4.0);
        egui::CollapsingHeader::new(
            RichText::new(lang.tr("配对码手动配对", "Manual Pairing")).small(),
        )
        .default_open(false)
        .show(ui, |ui| {
            aligned_row(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.pair_host)
                        .hint_text(lang.tr("主机 IP", "Host IP"))
                        .desired_width(105.0)
                        .min_size(Vec2::new(105.0, CTRL_HEIGHT)),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.pair_port)
                        .hint_text(lang.tr("端口", "Port"))
                        .desired_width(54.0)
                        .min_size(Vec2::new(54.0, CTRL_HEIGHT)),
                );
            });
            aligned_row(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.pair_code)
                        .hint_text(lang.tr("6 位配对码", "6-digit code"))
                        .desired_width(90.0)
                        .min_size(Vec2::new(90.0, CTRL_HEIGHT)),
                );
                if icon_button(ui, Icon::Key, lang.tr("配对", "Pair"), self.compact_ui, None)
                    .clicked()
                    && let Ok(port) = self.pair_port.parse::<u16>()
                {
                    self.send(Command::Pair {
                        host: self.pair_host.clone(),
                        port,
                        code: self.pair_code.clone(),
                    });
                }
            });
        });
    }
}

fn draw_device_card(
    ui: &mut egui::Ui,
    record: &winadb_domain::DeviceRecord,
    active_serial: Option<&winadb_domain::DeviceSerial>,
    pending_select: Option<&winadb_domain::DeviceSerial>,
    selected_serial: Option<&winadb_domain::DeviceSerial>,
    card_w: f32,
    lang: Language,
) -> Option<winadb_domain::DeviceSerial> {
    let serial = &record.descriptor.serial;
    let online = record.descriptor.state == DeviceState::Online;
    let is_selected = active_serial == Some(serial);
    let is_switching = pending_select == Some(serial) && selected_serial != Some(serial);
    let title = format!(
        "{}  [{}]",
        record.descriptor.display_name(),
        connection_kind_tag(&record.descriptor)
    );
    let subtitle = if is_switching {
        format!("{} · {}", serial.as_str(), lang.tr("切换中…", "Switching…"))
    } else {
        format!(
            "{} · {}",
            serial.as_str(),
            state_label(record.descriptor.state, lang)
        )
    };

    let (rect, response) = ui.allocate_exact_size(Vec2::new(card_w, 54.0), Sense::click_and_drag());
    let hovered = online && response.hovered();
    let fill = if is_selected {
        CARD
    } else if hovered {
        Color32::from_rgb(22, 28, 37)
    } else {
        Color32::from_rgb(14, 18, 24)
    };
    let border_color = if is_selected {
        ACCENT
    } else if hovered {
        Color32::from_rgb(82, 108, 132)
    } else {
        LINE
    };

    let painter = ui.painter_at(rect);
    painter.rect(
        rect,
        8.0,
        fill,
        egui::Stroke::new(if is_selected { 1.5 } else { 1.0 }, border_color),
        egui::StrokeKind::Inside,
    );

    let text_max_w = (rect.width() - 18.0).max(40.0);
    let title_galley = painter.layout_no_wrap(
        truncate_chars(&title, 22),
        egui::FontId::proportional(13.5),
        Color32::from_rgb(235, 240, 248),
    );
    painter.galley(
        egui::pos2(rect.min.x + 9.0, rect.min.y + 8.0),
        title_galley,
        Color32::WHITE,
    );

    let sub_color = if online { ACCENT } else { MUTED };
    let mut sub_job = egui::text::LayoutJob::simple_singleline(
        subtitle.clone(),
        egui::FontId::proportional(11.5),
        sub_color,
    );
    sub_job.wrap.max_width = text_max_w;
    sub_job.wrap.max_rows = 1;
    sub_job.wrap.break_anywhere = true;
    let sub_galley = ui.fonts_mut(|f| f.layout_job(sub_job));
    painter.galley(
        egui::pos2(rect.min.x + 9.0, rect.min.y + 30.0),
        sub_galley,
        sub_color,
    );

    let pointer_released_inside = response.drag_stopped()
        && ui
            .input(|i| i.pointer.interact_pos())
            .is_some_and(|pos| rect.contains(pos));
    let clicked = response.clicked() || pointer_released_inside;
    let response = if online {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    };
    response.on_hover_text(format!("{title}\n{subtitle}"));

    if clicked && online && !is_selected {
        Some(serial.clone())
    } else {
        None
    }
}

fn state_label(state: DeviceState, lang: Language) -> &'static str {
    match state {
        DeviceState::Online => lang.tr("在线", "Online"),
        DeviceState::Offline => lang.tr("离线", "Offline"),
        DeviceState::Unauthorized => lang.tr("未授权", "Unauthorized"),
        DeviceState::Unknown => lang.tr("未知", "Unknown"),
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_owned()
    } else {
        let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn connection_kind_tag(desc: &winadb_domain::DeviceDescriptor) -> &'static str {
    if desc.platform.is_ios() {
        return match desc.device.as_deref() {
            Some("Wi-Fi") => "iOS·W",
            _ => "iOS",
        };
    }
    let serial = desc.serial.as_str();
    if serial.contains("_adb-tls-") {
        "TLS"
    } else if serial.starts_with("emulator-") {
        "模拟器"
    } else if serial.contains(':') {
        "IP"
    } else {
        "USB"
    }
}
