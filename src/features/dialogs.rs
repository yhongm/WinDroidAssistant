use eframe::egui::{self, Color32, RichText, Vec2};

use crate::app::WinAdbApp;
use crate::icons::{Icon, icon_button};
use crate::runtime::Command;
use crate::theme::{ACCENT, DANGER, LINE, MUTED, aligned_row};

impl WinAdbApp {
    pub(crate) fn draw_dialogs(&mut self, ctx: &egui::Context) {
        if self.qr_dialog_open {
            let lang = self.language;
            let mut open = true;
            egui::Window::new(lang.tr("ADB 无线扫码连接", "ADB Wireless QR Pairing"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(340.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_width(320.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(lang.tr(
                                "Android 11+ 无线调试免输入配对",
                                "Android 11+ Wireless Debugging QR Pair",
                            ))
                            .strong()
                            .color(ACCENT),
                        );
                        ui.add_space(6.0);
                        if let Some(texture) = &self.qr_texture {
                            egui::Frame::new()
                                .fill(Color32::WHITE)
                                .corner_radius(8.0)
                                .inner_margin(8.0)
                                .show(ui, |ui| {
                                    ui.vertical_centered(|ui| {
                                        ui.add(
                                            egui::Image::from_texture(texture)
                                                .fit_to_exact_size(Vec2::splat(238.0)),
                                        );
                                    });
                                });
                        }
                        ui.add_space(6.0);
                    });

                    egui::Frame::new()
                        .fill(Color32::from_rgb(18, 23, 30))
                        .stroke(egui::Stroke::new(1.0, LINE))
                        .corner_radius(6.0)
                        .inner_margin(8.0)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(lang.tr(
                                        "1. 确保手机与电脑处于同一局域网 Wi-Fi",
                                        "1. Connect phone and computer to the same Wi-Fi",
                                    ))
                                    .small(),
                                );
                                ui.label(
                                    RichText::new(lang.tr(
                                        "2. 手机打开「设置 → 开发者选项 → 无线调试」",
                                        "2. Open Settings → Developer Options → Wireless Debugging",
                                    ))
                                    .small(),
                                );
                                ui.label(
                                    RichText::new(lang.tr(
                                        "3. 点击「使用二维码配对设备」扫描上方二维码",
                                        "3. Tap \"Pair device with QR code\" and scan above",
                                    ))
                                    .small(),
                                );
                            });
                        });

                    if let Some(session) = &self.qr_session {
                        ui.add_space(4.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{}: {}  ·  {}: {}",
                                    lang.tr("标识", "ID"),
                                    session.service_name,
                                    lang.tr("配对码", "Code"),
                                    session.pairing_code
                                ))
                                .small()
                                .monospace()
                                .color(MUTED),
                            )
                            .on_hover_text(&session.payload);
                        });
                    }

                    ui.add_space(4.0);
                    ui.vertical_centered(|ui| {
                        let status_text = if self.qr_status.starts_with("等待手机扫码")
                            && lang == crate::app::Language::En
                        {
                            "Waiting for phone scan (Developer Options → Wireless Debugging)…"
                        } else {
                            self.qr_status.as_str()
                        };
                        ui.label(RichText::new(status_text).small().color(ACCENT));
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let est_btns_w = match lang {
                            crate::app::Language::Zh => 258.0,
                            crate::app::Language::En => 236.0,
                        };
                        let pad = ((ui.available_width() - est_btns_w) * 0.5).max(0.0);
                        ui.add_space(pad);
                        if icon_button(
                            ui,
                            Icon::Refresh,
                            lang.tr("刷新二维码", "Refresh QR"),
                            false,
                            None,
                        )
                        .clicked()
                        {
                            self.refresh_qr_pairing(ctx);
                        }
                        if icon_button(
                            ui,
                            Icon::Radar,
                            lang.tr("扫描局域网 mDNS", "Scan mDNS"),
                            false,
                            None,
                        )
                        .clicked()
                        {
                            self.send(Command::ScanMdns);
                        }
                    });
                });

            if !open {
                self.qr_dialog_open = false;
                self.send(Command::StopQrPairing);
            }
        }

        if self.pair_dialog_open {
            let lang = self.language;
            let mut close = false;
            egui::Window::new(lang.tr("无线调试配对", "Wireless Pairing"))
                .collapsible(false)
                .resizable(false)
                .default_width(300.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_width(280.0);
                    ui.label(
                        RichText::new(format!(
                            "{}: {}:{}",
                            lang.tr("目标服务", "Target"),
                            self.pair_host,
                            self.pair_port
                        ))
                        .small()
                        .monospace()
                        .color(ACCENT),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(lang.tr(
                            "请输入手机上显示的 6 位无线配对码：",
                            "Enter the 6-digit pairing code shown on device:",
                        ))
                        .small(),
                    );
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.pair_code)
                            .hint_text(lang.tr("6 位配对码", "6-digit code"))
                            .desired_width(260.0),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.add_space(6.0);
                    aligned_row(ui, |ui| {
                        if icon_button(ui, Icon::Close, lang.tr("取消", "Cancel"), false, None)
                            .clicked()
                        {
                            close = true;
                        }
                        if (icon_button(
                            ui,
                            Icon::Key,
                            lang.tr("开始配对", "Pair"),
                            false,
                            Some(ACCENT),
                        )
                        .clicked()
                            || enter)
                            && let Ok(port) = self.pair_port.trim().parse::<u16>()
                            && !self.pair_code.trim().is_empty()
                        {
                            self.send(Command::Pair {
                                host: self.pair_host.trim().to_owned(),
                                port,
                                code: self.pair_code.trim().to_owned(),
                            });
                            close = true;
                        }
                    });
                });
            if close {
                self.pair_dialog_open = false;
            }
        }

        if self.show_screenshot
            && let Some(texture) = self.screenshot.clone()
        {
            let lang = self.language;
            let mut open = true;
            egui::Window::new(lang.tr("设备截图预览", "Screenshot Preview"))
                .open(&mut open)
                .default_size([360.0, 640.0])
                .show(ctx, |ui| {
                    ui.add(egui::Image::from_texture(&texture).max_width(340.0));
                    if icon_button(
                        ui,
                        Icon::Save,
                        lang.tr("保存 PNG", "Save PNG"),
                        false,
                        Some(ACCENT),
                    )
                    .clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .set_file_name(crate::mapping::screenshot_filename())
                            .save_file()
                        && let Some((width, height, rgba)) = &self.screenshot_rgba
                        && let Some(buffer) =
                            image::RgbaImage::from_raw(*width, *height, rgba.clone())
                    {
                        let _ = buffer.save(path);
                    }
                });
            self.show_screenshot = open;
        }

        if let Some(confirm) = self.confirm_delete.clone() {
            let lang = self.language;
            egui::Window::new(lang.tr("确认删除", "Confirm Delete"))
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(match lang {
                        crate::app::Language::Zh => {
                            format!("删除 {} ？此操作不可恢复。", confirm.name)
                        }
                        crate::app::Language::En => {
                            format!("Delete {}? This cannot be undone.", confirm.name)
                        }
                    });
                    aligned_row(ui, |ui| {
                        if icon_button(ui, Icon::Close, lang.tr("取消", "Cancel"), false, None)
                            .clicked()
                        {
                            self.confirm_delete = None;
                        }
                        if icon_button(
                            ui,
                            Icon::Trash,
                            lang.tr("删除", "Delete"),
                            false,
                            Some(DANGER),
                        )
                        .clicked()
                        {
                            self.send(Command::Delete(confirm.path));
                            self.confirm_delete = None;
                        }
                    });
                });
        }

        if let Some((path, mut name)) = self.rename_target.clone() {
            let lang = self.language;
            let mut close = false;
            egui::Window::new(lang.tr("重命名", "Rename"))
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.text_edit_singleline(&mut name);
                    aligned_row(ui, |ui| {
                        if icon_button(ui, Icon::Close, lang.tr("取消", "Cancel"), false, None)
                            .clicked()
                        {
                            close = true;
                        }
                        if icon_button(ui, Icon::Check, lang.tr("确定", "OK"), false, Some(ACCENT))
                            .clicked()
                        {
                            if let Ok(destination) = path.parent().join_component(name.trim()) {
                                self.send(Command::Rename {
                                    from: path.clone(),
                                    to: destination,
                                });
                            }
                            close = true;
                        }
                    });
                });
            if close {
                self.rename_target = None;
            } else {
                self.rename_target = Some((path, name));
            }
        }

        if self.show_about {
            let lang = self.language;
            let mut open = true;
            egui::Window::new(lang.tr("关于 WinDroidAssistant", "About WinDroidAssistant"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(340.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_width(320.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("WinDroidAssistant")
                                .size(18.0)
                                .strong()
                                .color(ACCENT),
                        );
                        ui.label(
                            RichText::new(lang.tr(
                                "Android 远程投屏与 ADB 管理工具",
                                "Android Screen Mirroring & ADB Toolkit",
                            ))
                            .small()
                            .color(MUTED),
                        );
                    });
                    ui.add_space(8.0);
                    egui::Frame::new()
                        .fill(Color32::from_rgb(18, 23, 30))
                        .stroke(egui::Stroke::new(1.0, LINE))
                        .corner_radius(6.0)
                        .inner_margin(10.0)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            egui::Grid::new("about_info_grid")
                                .num_columns(2)
                                .spacing([12.0, 6.0])
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(lang.tr("版本号", "Version"))
                                            .small()
                                            .color(MUTED),
                                    );
                                    ui.label(
                                        RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                                            .small()
                                            .monospace(),
                                    );
                                    ui.end_row();

                                    ui.label(
                                        RichText::new(lang.tr("编译时间", "Build Time"))
                                            .small()
                                            .color(MUTED),
                                    );
                                    ui.label(
                                        RichText::new(env!("WDA_BUILD_TIME")).small().monospace(),
                                    );
                                    ui.end_row();

                                    ui.label(
                                        RichText::new(lang.tr("运行平台", "Platform"))
                                            .small()
                                            .color(MUTED),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "{} / {}",
                                            std::env::consts::OS,
                                            std::env::consts::ARCH
                                        ))
                                        .small()
                                        .monospace(),
                                    );
                                    ui.end_row();

                                    ui.label(
                                        RichText::new(lang.tr("作者", "Author"))
                                            .small()
                                            .color(MUTED),
                                    );
                                    ui.hyperlink_to(
                                        RichText::new("yhongm").small().color(ACCENT),
                                        "https://github.com/yhongm/WinDroidAssistant",
                                    );
                                    ui.end_row();

                                    ui.label(
                                        RichText::new(lang.tr("开源协议", "License"))
                                            .small()
                                            .color(MUTED),
                                    );
                                    ui.label(RichText::new("MIT").small().monospace());
                                    ui.end_row();
                                });
                        });
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| {
                        if icon_button(ui, Icon::Close, lang.tr("关闭", "Close"), false, None)
                            .clicked()
                        {
                            self.show_about = false;
                        }
                    });
                });
            if !open {
                self.show_about = false;
            }
        }
    }
}
