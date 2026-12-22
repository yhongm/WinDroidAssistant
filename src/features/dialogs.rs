use eframe::egui::{self, Color32, RichText, Vec2};

use crate::app::WinAdbApp;
use crate::icons::{Icon, icon_button};
use crate::runtime::Command;
use crate::theme::{ACCENT, DANGER, LINE, MUTED, aligned_row};

impl WinAdbApp {
    pub(crate) fn draw_dialogs(&mut self, ctx: &egui::Context) {
        if self.qr_dialog_open {
            let mut open = true;
            egui::Window::new("ADB 无线扫码连接")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(340.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_width(320.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("Android 11+ 无线调试免输入配对")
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
                                    RichText::new("1. 确保手机与电脑处于同一局域网 Wi-Fi").small(),
                                );
                                ui.label(
                                    RichText::new("2. 手机打开「设置 → 开发者选项 → 无线调试」")
                                        .small(),
                                );
                                ui.label(
                                    RichText::new("3. 点击「使用二维码配对设备」扫描上方二维码")
                                        .small(),
                                );
                            });
                        });

                    if let Some(session) = &self.qr_session {
                        ui.add_space(4.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "标识: {}  ·  配对码: {}",
                                    session.service_name, session.pairing_code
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
                        ui.label(RichText::new(&self.qr_status).small().color(ACCENT));
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let est_btns_w = 258.0;
                        let pad = ((ui.available_width() - est_btns_w) * 0.5).max(0.0);
                        ui.add_space(pad);
                        if icon_button(ui, Icon::Refresh, "刷新二维码", false, None).clicked()
                        {
                            self.refresh_qr_pairing(ctx);
                        }
                        if icon_button(ui, Icon::Radar, "扫描局域网 mDNS", false, None).clicked()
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
            let mut close = false;
            egui::Window::new("无线调试配对")
                .collapsible(false)
                .resizable(false)
                .default_width(300.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_width(280.0);
                    ui.label(
                        RichText::new(format!("目标服务: {}:{}", self.pair_host, self.pair_port))
                            .small()
                            .monospace()
                            .color(ACCENT),
                    );
                    ui.add_space(4.0);
                    ui.label(RichText::new("请输入手机上显示的 6 位无线配对码：").small());
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.pair_code)
                            .hint_text("6 位配对码")
                            .desired_width(260.0),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.add_space(6.0);
                    aligned_row(ui, |ui| {
                        if icon_button(ui, Icon::Close, "取消", false, None).clicked() {
                            close = true;
                        }
                        if (icon_button(ui, Icon::Key, "开始配对", false, Some(ACCENT)).clicked()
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
            let mut open = true;
            egui::Window::new("设备截图预览")
                .open(&mut open)
                .default_size([360.0, 640.0])
                .show(ctx, |ui| {
                    ui.add(egui::Image::from_texture(&texture).max_width(340.0));
                    if icon_button(ui, Icon::Save, "保存 PNG", false, Some(ACCENT)).clicked()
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
            egui::Window::new("确认删除")
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(format!("删除 {} ？此操作不可恢复。", confirm.name));
                    aligned_row(ui, |ui| {
                        if icon_button(ui, Icon::Close, "取消", false, None).clicked() {
                            self.confirm_delete = None;
                        }
                        if icon_button(ui, Icon::Trash, "删除", false, Some(DANGER)).clicked() {
                            self.send(Command::Delete(confirm.path));
                            self.confirm_delete = None;
                        }
                    });
                });
        }

        if let Some((path, mut name)) = self.rename_target.clone() {
            let mut close = false;
            egui::Window::new("重命名")
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.text_edit_singleline(&mut name);
                    aligned_row(ui, |ui| {
                        if icon_button(ui, Icon::Close, "取消", false, None).clicked() {
                            close = true;
                        }
                        if icon_button(ui, Icon::Check, "确定", false, Some(ACCENT)).clicked() {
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
    }
}
