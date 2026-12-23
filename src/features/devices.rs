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

                        if self.devices.devices.is_empty() {
                            ui.label(
                                RichText::new(lang.tr("未发现设备", "No devices found"))
                                    .small()
                                    .color(MUTED),
                            );
                        }
                        let active_serial = self
                            .pending_select
                            .as_ref()
                            .or(self.devices.selected.as_ref());
                        let mut select_clicked = None;
                        let card_w = (ui.available_width() - 4.0).max(120.0);
                        for record in &self.devices.devices {
                            let serial = &record.descriptor.serial;
                            let online = record.descriptor.state == DeviceState::Online;
                            let is_selected = active_serial == Some(serial);
                            let is_switching = self.pending_select.as_ref() == Some(serial)
                                && self.devices.selected.as_ref() != Some(serial);
                            let title = format!(
                                "{}  [{}]",
                                record.descriptor.display_name(),
                                connection_kind_tag(serial.as_str())
                            );
                            let subtitle = if is_switching {
                                format!(
                                    "{} · {}",
                                    serial.as_str(),
                                    lang.tr("切换中…", "Switching…")
                                )
                            } else {
                                format!(
                                    "{} · {}",
                                    serial.as_str(),
                                    state_label(record.descriptor.state, lang)
                                )
                            };

                            let (rect, response) = ui.allocate_exact_size(
                                Vec2::new(card_w, 54.0),
                                Sense::click_and_drag(),
                            );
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
                                egui::Stroke::new(
                                    if is_selected { 1.5 } else { 1.0 },
                                    border_color,
                                ),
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
                                select_clicked = Some(serial.clone());
                            }
                            ui.add_space(4.0);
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

                        ui.separator();
                        ui.label(
                            RichText::new(lang.tr("无线调试与连接", "Wireless & Connection"))
                                .strong(),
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
                            let has_selected = self.devices.selected.is_some();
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
                                .on_disabled_hover_text(
                                    lang.tr("请先选择要断开的设备", "Select a device first"),
                                )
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
                                    .on_hover_text(format!(
                                        "{}\n{}",
                                        service.name, service.service_type
                                    ))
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
                                    // 发现需要配对的 mDNS 服务，直接进入配对弹窗流程
                                    self.pair_host = host.clone();
                                    self.pair_port = port.to_string();
                                    self.pair_code.clear();
                                    self.pair_dialog_open = true;
                                    self.status =
                                        format!("已识别配对服务 {host}:{port}，请输入 6 位配对码");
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
                                if icon_button(
                                    ui,
                                    Icon::Key,
                                    lang.tr("配对", "Pair"),
                                    self.compact_ui,
                                    None,
                                )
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

fn connection_kind_tag(serial: &str) -> &'static str {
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
