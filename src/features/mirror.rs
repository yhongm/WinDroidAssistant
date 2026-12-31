use eframe::egui::{self, Color32, RichText, Sense, TextureHandle, Vec2};
use winadb_domain::MirrorInput;
use winadb_scrcpy::control::keycode;

use crate::app::{MirrorZoom, WinAdbApp};
use crate::icons::{Icon, IconButtonStyle, icon_button, icon_button_styled, icon_toggle};
use crate::layout::{self, CTRL_HEIGHT, MIRROR_CONTROLS_H, MIRROR_SCALE_MAX, MIRROR_SCALE_MIN};
use crate::mapping::parse_resolution;
use crate::runtime::Command;
use crate::theme::{ACCENT, LINE, MUTED, aligned_row, aligned_wrap_row};

const MIRROR_HANDLE: f32 = 16.0;
const MIRROR_NAV_ROW_W: f32 = 392.0;

const STREAM_RES_OPTIONS: [(Option<u32>, &str); 6] = [
    (None, "原生"),
    (Some(1920), "1920p"),
    (Some(1280), "1280p"),
    (Some(960), "960p"),
    (Some(720), "720p"),
    (Some(540), "540p"),
];

const STREAM_BITRATE_OPTIONS: [(u32, &str); 5] = [
    (2_000_000, "2M"),
    (4_000_000, "4M"),
    (8_000_000, "8M"),
    (12_000_000, "12M"),
    (16_000_000, "16M"),
];

impl WinAdbApp {
    pub(crate) fn restart_mirror_with_prefs(&mut self) {
        if self.devices.selected.is_some() || self.pending_select.is_some() {
            self.mirror_connecting = true;
            self.error = None;
            self.send(Command::StartMirror {
                max_size: self.stream_max_size,
                bit_rate: self.stream_bit_rate,
            });
        }
    }

    /// 获取当前设备的真实画面宽高比参考尺寸（优先取实时投屏帧尺寸，其次取设备物理/覆盖屏幕尺寸）。
    pub(crate) fn device_reference_size(&self) -> (u32, u32) {
        if self.mirror_size.0 > 0 && self.mirror_size.1 > 0 {
            return self.mirror_size;
        }
        if let Some(ov) = &self.overview {
            if let Some(sz) = ov.screen_override.as_deref().and_then(parse_resolution) {
                return sz;
            }
            if let Some(sz) = ov.screen_physical.as_deref().and_then(parse_resolution) {
                return sz;
            }
        }
        (1080, 2400)
    }

    pub(crate) fn draw_mirror_only(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::TRANSPARENT))
            .show(ctx, |ui| {
                let (dev_w, dev_h) = self.device_reference_size();
                let remain = ui.available_size();
                let fit = layout::fit_mirror(
                    (dev_w, dev_h),
                    (remain.x, remain.y),
                    layout::MIRROR_ONLY_BAR_H,
                    None,
                    None,
                );
                let display = Vec2::new(fit.display.0, fit.display.1);
                let viewport = Vec2::new(fit.viewport.0, fit.viewport.1);
                let panel_rect = ui.max_rect();
                let mirror_rect = egui::Rect::from_center_size(panel_rect.center(), viewport);
                let icon_size = (viewport.x.min(viewport.y) * 0.08).clamp(22.0, 32.0);
                let inset = (icon_size * 0.25).clamp(6.0, 10.0);

                ui.scope_builder(egui::UiBuilder::new().max_rect(mirror_rect), |ui| {
                    if let Some(texture) = self.mirror_texture.clone() {
                        self.paint_mirror_exact(ui, &texture, display, viewport);
                    } else {
                        ui.centered_and_justified(|ui| {
                            ui.label(
                                RichText::new(if self.mirror_connecting {
                                    "正在连接远程窗口…"
                                } else {
                                    "等待远程窗口画面"
                                })
                                .small()
                                .color(MUTED),
                            );
                        });
                    }
                });

                self.draw_mirror_only_move_grip(ui, ctx, mirror_rect.left_top(), icon_size, inset);
                if layout::mirror_chrome(true, false, false).return_normal {
                    let icon_rect = egui::Rect::from_min_size(
                        mirror_rect.right_top() + Vec2::new(-icon_size - inset, inset),
                        Vec2::splat(icon_size),
                    );
                    if return_normal_icon(ui, icon_rect).clicked() {
                        self.mirror_only = false;
                    }
                }
                self.draw_mirror_only_resize_grip(
                    ui,
                    ctx,
                    mirror_rect.right_bottom(),
                    icon_size,
                    inset,
                );
                self.forward_keys(ui);
            });
    }

    fn draw_mirror_only_move_grip(
        &self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        corner: egui::Pos2,
        size: f32,
        inset: f32,
    ) {
        let rect = egui::Rect::from_min_size(corner + Vec2::splat(inset), Vec2::splat(size));
        let response = ui.interact(rect, ui.id().with("mirror_only_move_grip"), Sense::drag());
        if response.dragged() {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if response.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }
        let painter = ui.painter();
        let fill = if response.dragged() {
            Color32::from_rgba_unmultiplied(46, 196, 182, 220)
        } else if response.hovered() {
            Color32::from_rgba_unmultiplied(18, 24, 32, 215)
        } else {
            Color32::from_rgba_unmultiplied(12, 16, 22, 168)
        };
        painter.circle_filled(rect.center(), size * 0.5, fill);
        let ink = if response.dragged() {
            Color32::from_rgb(12, 16, 22)
        } else if response.hovered() {
            ACCENT
        } else {
            Color32::from_rgb(226, 232, 240)
        };
        let stroke = egui::Stroke::new((size * 0.055).clamp(1.3, 1.8), ink);
        let c = rect.center();
        let arm = size * 0.22;
        let tip = size * 0.095;
        // 四向十字拖拽移动图标
        painter.line_segment([c + Vec2::new(-arm, 0.0), c + Vec2::new(arm, 0.0)], stroke);
        painter.line_segment([c + Vec2::new(0.0, -arm), c + Vec2::new(0.0, arm)], stroke);
        for (dx, dy) in [(-1.0_f32, 0.0), (1.0, 0.0)] {
            let end = c + Vec2::new(dx * arm, dy * arm);
            painter.line_segment([end, end + Vec2::new(-dx * tip, -tip)], stroke);
            painter.line_segment([end, end + Vec2::new(-dx * tip, tip)], stroke);
        }
        for (dx, dy) in [(0.0_f32, -1.0), (0.0, 1.0)] {
            let end = c + Vec2::new(dx * arm, dy * arm);
            painter.line_segment([end, end + Vec2::new(-tip, -dy * tip)], stroke);
            painter.line_segment([end, end + Vec2::new(tip, -dy * tip)], stroke);
        }
        let response = response.on_hover_text("拖动移动远程桌面窗口");
        if response.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
    }

    fn draw_mirror_only_resize_grip(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        corner: egui::Pos2,
        size: f32,
        inset: f32,
    ) {
        let rect = egui::Rect::from_min_size(corner - Vec2::splat(size + inset), Vec2::splat(size));
        let response = ui.interact(rect, ui.id().with("mirror_only_resize_grip"), Sense::drag());
        if response.hovered() || response.dragged() {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeNwSe);
        }
        let painter = ui.painter();
        let fill = if response.dragged() {
            Color32::from_rgba_unmultiplied(46, 196, 182, 220)
        } else if response.hovered() {
            Color32::from_rgba_unmultiplied(18, 24, 32, 215)
        } else {
            Color32::from_rgba_unmultiplied(12, 16, 22, 168)
        };
        painter.circle_filled(rect.center(), size * 0.5, fill);
        let ink = if response.dragged() {
            Color32::from_rgb(12, 16, 22)
        } else if response.hovered() {
            ACCENT
        } else {
            Color32::from_rgb(226, 232, 240)
        };
        let stroke = egui::Stroke::new((size * 0.055).clamp(1.3, 1.8), ink);
        let c = rect.center();
        let d = size * 0.20;
        let tip = size * 0.14;
        // 对角双向缩放手势箭头图标
        painter.line_segment([c + Vec2::new(-d, -d), c + Vec2::new(d, d)], stroke);
        painter.line_segment([c + Vec2::new(-d, -d), c + Vec2::new(-d + tip, -d)], stroke);
        painter.line_segment([c + Vec2::new(-d, -d), c + Vec2::new(-d, -d + tip)], stroke);
        painter.line_segment([c + Vec2::new(d, d), c + Vec2::new(d - tip, d)], stroke);
        painter.line_segment([c + Vec2::new(d, d), c + Vec2::new(d, d - tip)], stroke);
        let response = response.on_hover_text("拖动整体缩放窗口与远程画面");
        #[cfg(windows)]
        if response.drag_started() {
            // Win32 native resize avoids lag from async InnerSize round-trips.
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(
                egui::ResizeDirection::SouthEast,
            ));
        }
        #[cfg(not(windows))]
        {
            // macOS winit does not implement BeginResize; delta from drag start stays stable.
            if response.drag_started()
                && let Some(pos) = response.interact_pointer_pos()
            {
                let start_size = ctx.content_rect().size();
                self.mirror_only_resize_start = Some((pos, start_size));
            }
            if response.dragged()
                && let Some((start_pos, start_size)) = self.mirror_only_resize_start
                && let Some(pos) = response.interact_pointer_pos()
            {
                let delta = pos - start_pos;
                let next = Vec2::new(
                    (start_size.x + delta.x).max(240.0),
                    (start_size.y + delta.y).max(240.0),
                );
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(next));
            }
            if response.drag_stopped() {
                self.mirror_only_resize_start = None;
            }
        }
    }

    pub(crate) fn draw_mirror_pod(&mut self, ctx: &egui::Context) {
        let lang = self.language;
        egui::CentralPanel::default().show(ctx, |ui| {
            let (dev_w, dev_h) = self.device_reference_size();

            aligned_row(ui, |ui| {
                ui.heading(lang.tr("远程桌面", "Mirror"));
                ui.label(
                    RichText::new(layout::mirror_window_info(
                        self.mirror_running,
                        self.mirror_connecting,
                        self.mirror_size,
                        (dev_w, dev_h),
                        self.decoded_seen,
                    ))
                    .small()
                    .color(MUTED),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.mirror_running || self.mirror_connecting {
                        let btn_label = if self.mirror_connecting {
                            lang.tr("取消连接", "Cancel")
                        } else {
                            lang.tr("停止投屏", "Stop")
                        };
                        if icon_button(ui, Icon::Stop, btn_label, self.compact_ui, None).clicked() {
                            self.mirror_connecting = false;
                            self.send(Command::StopMirror);
                        }
                    } else if icon_button(
                        ui,
                        Icon::Play,
                        lang.tr("开始投屏", "Start"),
                        self.compact_ui,
                        Some(ACCENT),
                    )
                    .clicked()
                    {
                        self.restart_mirror_with_prefs();
                    }
                });
            });

            aligned_wrap_row(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let current_res_label = match self.stream_max_size {
                    None => lang.tr("原生", "Native"),
                    Some(1920) => "1920p",
                    Some(1280) => "1280p",
                    Some(960) => "960p",
                    Some(720) => "720p",
                    Some(540) => "540p",
                    _ => "1280p",
                };
                egui::ComboBox::from_id_salt("stream_res_combo")
                    .width(62.0)
                    .selected_text(current_res_label)
                    .show_ui(ui, |ui| {
                        for (val, label) in STREAM_RES_OPTIONS {
                            let label = if val.is_none() {
                                lang.tr("原生", "Native")
                            } else {
                                label
                            };
                            if ui
                                .selectable_value(&mut self.stream_max_size, val, label)
                                .changed()
                            {
                                self.restart_mirror_with_prefs();
                            }
                        }
                    })
                    .response
                    .on_hover_text("投屏视频流最大边像素（保持原设备宽高比）");

                let is_ios = self.is_selected_ios();
                if !is_ios {
                    let current_br_label = STREAM_BITRATE_OPTIONS
                        .iter()
                        .find(|(val, _)| *val == self.stream_bit_rate)
                        .map_or("8M", |(_, label)| *label);
                    egui::ComboBox::from_id_salt("stream_bitrate_combo")
                        .width(50.0)
                        .selected_text(current_br_label)
                        .show_ui(ui, |ui| {
                            for (val, label) in STREAM_BITRATE_OPTIONS {
                                if ui
                                    .selectable_value(&mut self.stream_bit_rate, val, label)
                                    .changed()
                                {
                                    self.restart_mirror_with_prefs();
                                }
                            }
                        })
                        .response
                        .on_hover_text("投屏 H.264 视频流目标码率");
                }

                let zoom_label = if self.mirror_manual_scale.is_some() {
                    lang.tr("鼠标缩放", "Custom")
                } else {
                    self.mirror_zoom.label(lang)
                };
                egui::ComboBox::from_id_salt("mirror_zoom_combo")
                    .width(86.0)
                    .selected_text(zoom_label)
                    .show_ui(ui, |ui| {
                        for zoom in [
                            MirrorZoom::Fit,
                            MirrorZoom::Percent50,
                            MirrorZoom::Percent75,
                            MirrorZoom::Percent100,
                        ] {
                            if ui
                                .selectable_value(&mut self.mirror_zoom, zoom, zoom.label(lang))
                                .changed()
                            {
                                self.mirror_manual_scale = None;
                            }
                        }
                    })
                    .response
                    .on_hover_text(lang.tr(
                        "拖动画面右下角可按原设备比例调整大小",
                        "Drag bottom-right corner to resize proportionally",
                    ));

                if !is_ios
                    && icon_toggle(
                        ui,
                        &mut self.show_wm_controls,
                        Icon::Sliders,
                        lang.tr("屏幕参数", "Display"),
                        self.compact_ui,
                    )
                    .on_hover_text("修改手机/模拟器系统分辨率 (wm size) 与屏幕密度 (wm density)")
                    .clicked()
                {}
            });

            if !self.is_selected_ios() && self.show_wm_controls {
                self.draw_wm_controls_card(ui);
            }

            let remain = ui.available_size();
            let zoom_scale = match self.mirror_zoom {
                MirrorZoom::Fit => None,
                MirrorZoom::Percent50 => Some(0.5),
                MirrorZoom::Percent75 => Some(0.75),
                MirrorZoom::Percent100 => Some(1.0),
            };
            let fit = layout::fit_mirror(
                (dev_w, dev_h),
                (remain.x, remain.y),
                MIRROR_CONTROLS_H,
                self.mirror_manual_scale,
                zoom_scale,
            );
            let scale = fit.scale;
            let target_display = Vec2::new(fit.display.0, fit.display.1);
            let viewport_size = Vec2::new(fit.viewport.0, fit.viewport.1);

            ui.add_space(4.0);
            ui.vertical_centered(|ui| {
                let bezel_stroke = if self.control_ready {
                    egui::Stroke::new(1.5, Color32::from_rgb(56, 132, 128))
                } else {
                    egui::Stroke::new(1.5, LINE)
                };
                let frame = egui::Frame::new()
                    .fill(Color32::from_rgb(8, 10, 14))
                    .stroke(bezel_stroke)
                    .corner_radius(10.0)
                    .inner_margin(3.0)
                    .show(ui, |ui| {
                        ui.set_min_size(viewport_size);
                        ui.set_max_size(viewport_size);
                        ui.set_max_height(viewport_size.y);
                        ui.set_max_width(viewport_size.x);
                        if let Some(texture) = self.mirror_texture.clone() {
                            self.paint_mirror_exact(ui, &texture, target_display, viewport_size);
                        } else if self.mirror_connecting {
                            ui.vertical_centered(|ui| {
                                ui.add_space((viewport_size.y * 0.40).max(20.0));
                                ui.add(egui::Spinner::new().size(24.0).color(ACCENT));
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new(lang.tr(
                                        "正在连接设备投屏流，请稍候…",
                                        "Connecting to device stream…",
                                    ))
                                    .small()
                                    .color(ACCENT),
                                );
                            });
                        } else {
                            ui.vertical_centered(|ui| {
                                ui.add_space((viewport_size.y * 0.44).max(20.0));
                                ui.label(
                                    RichText::new(lang.tr(
                                        "选择设备后自动投屏\n或点击右上「开始投屏」",
                                        "Select a device to mirror\nor click \"Start\" above",
                                    ))
                                    .small()
                                    .color(MUTED),
                                );
                            });
                        }
                    });
                self.drag_resize_mirror(ui, frame.response.rect, (dev_w, dev_h), remain, scale);
            });

            ui.add_space(8.0);
            self.draw_centered_mirror_controls(ui, viewport_size.x);
            self.forward_keys(ui);
        });
    }

    fn drag_resize_mirror(
        &mut self,
        ui: &mut egui::Ui,
        bezel: egui::Rect,
        device: (u32, u32),
        remain: Vec2,
        current_scale: f32,
    ) {
        let (dev_w, dev_h) = (device.0.max(1) as f32, device.1.max(1) as f32);
        let max_fit =
            layout::fit_mirror(device, (remain.x, remain.y), MIRROR_CONTROLS_H, None, None)
                .scale
                .max(MIRROR_SCALE_MIN);
        let handle = egui::Rect::from_min_size(
            bezel.right_bottom() - Vec2::splat(MIRROR_HANDLE),
            Vec2::splat(MIRROR_HANDLE),
        );
        let response = ui.interact(handle, ui.id().with("mirror_resize"), Sense::drag());
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
        }
        ui.painter().rect_filled(
            handle.shrink(4.0),
            2.0,
            if response.dragged() { ACCENT } else { LINE },
        );
        if response.dragged() {
            let delta = response.drag_delta();
            let diag_scale = (delta.x * dev_w + delta.y * dev_h) / (dev_w * dev_w + dev_h * dev_h);
            let next_scale =
                (current_scale + diag_scale).clamp(MIRROR_SCALE_MIN, max_fit.min(MIRROR_SCALE_MAX));
            self.mirror_manual_scale = Some(next_scale);
        }
    }

    fn draw_centered_mirror_controls(&mut self, ui: &mut egui::Ui, screen_w: f32) {
        let total_w = ui.available_width();
        let nav_compact = layout::is_compact(
            self.compact_ui,
            screen_w.max(320.0).min(total_w),
            layout::MIRROR_NAV_COMPACT_W,
        );
        let is_ios = self.is_selected_ios();
        let row_w = if is_ios {
            if nav_compact {
                (4.0_f32 * 32.0 + 3.0 * 4.0).min(total_w)
            } else {
                260.0_f32.min(total_w)
            }
        } else if nav_compact {
            (7.0_f32 * 32.0 + 6.0 * 4.0).min(total_w)
        } else {
            (MIRROR_NAV_ROW_W + 76.0).min(total_w)
        };
        let pad = ((total_w - row_w) * 0.5).max(0.0);
        let lang = self.language;
        aligned_wrap_row(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
            ui.add_space(pad);
            let btn_h = CTRL_HEIGHT;
            if !is_ios {
                key_button(
                    ui,
                    self,
                    Icon::Back,
                    lang.tr("返回", "Back"),
                    keycode::BACK,
                    nav_compact,
                    btn_h,
                );
            }
            key_button(
                ui,
                self,
                Icon::Home,
                lang.tr("桌面", "Home"),
                keycode::HOME,
                nav_compact,
                btn_h,
            );
            if !is_ios {
                key_button(
                    ui,
                    self,
                    Icon::Recents,
                    lang.tr("多任务", "Recents"),
                    keycode::APP_SWITCH,
                    nav_compact,
                    btn_h,
                );
            }
            key_button(
                ui,
                self,
                Icon::Power,
                lang.tr("电源", "Power"),
                keycode::POWER,
                nav_compact,
                btn_h,
            );
            key_button(
                ui,
                self,
                Icon::VolumeUp,
                lang.tr("音量+", "Vol+"),
                keycode::VOLUME_UP,
                nav_compact,
                btn_h,
            );
            key_button(
                ui,
                self,
                Icon::VolumeDown,
                lang.tr("音量-", "Vol-"),
                keycode::VOLUME_DOWN,
                nav_compact,
                btn_h,
            );
            if !is_ios {
                key_button(
                    ui,
                    self,
                    Icon::Menu,
                    lang.tr("菜单", "Menu"),
                    keycode::MENU,
                    nav_compact,
                    btn_h,
                );
            }
        });
    }

    fn paint_mirror_exact(
        &mut self,
        ui: &mut egui::Ui,
        texture: &TextureHandle,
        display: Vec2,
        viewport: Vec2,
    ) {
        if display.x <= viewport.x + 1.0 && display.y <= viewport.y + 1.0 {
            let (rect, response) =
                ui.allocate_exact_size(display, Sense::click_and_drag().union(Sense::hover()));
            egui::Image::from_texture(texture)
                .fit_to_exact_size(display)
                .paint_at(ui, rect);
            let grip = egui::Rect::from_min_size(
                rect.right_bottom() - Vec2::splat(MIRROR_HANDLE),
                Vec2::splat(MIRROR_HANDLE),
            );
            let on_grip = ui.input(|i| {
                i.pointer
                    .interact_pos()
                    .or_else(|| i.pointer.latest_pos())
                    .is_some_and(|p| grip.contains(p))
            });
            if !on_grip {
                self.handle_pointer(ui, rect, &response);
            }
        } else {
            egui::ScrollArea::both()
                .id_salt("mirror_zoom_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let (rect, response) = ui.allocate_exact_size(
                        display,
                        Sense::click_and_drag().union(Sense::hover()),
                    );
                    egui::Image::from_texture(texture)
                        .fit_to_exact_size(display)
                        .paint_at(ui, rect);
                    self.handle_pointer(ui, rect, &response);
                });
        }
    }
}

fn return_normal_icon(ui: &mut egui::Ui, rect: egui::Rect) -> egui::Response {
    let response = ui.interact(rect, ui.id().with("mirror-only-return"), Sense::click());
    let painter = ui.painter();
    let fill = if response.hovered() {
        Color32::from_rgba_unmultiplied(18, 24, 32, 210)
    } else {
        Color32::from_rgba_unmultiplied(12, 16, 22, 168)
    };
    painter.circle_filled(rect.center(), rect.width() * 0.5, fill);
    let ink = if response.hovered() {
        ACCENT
    } else {
        Color32::from_rgb(226, 232, 240)
    };
    let stroke = egui::Stroke::new(1.6, ink);
    let back =
        egui::Rect::from_center_size(rect.center() + Vec2::new(2.5, -2.0), Vec2::new(11.0, 9.0));
    let front =
        egui::Rect::from_center_size(rect.center() + Vec2::new(-2.0, 2.0), Vec2::new(11.0, 9.0));
    painter.rect_stroke(back, 1.5, stroke, egui::StrokeKind::Outside);
    painter.rect_filled(front, 1.5, Color32::from_rgba_unmultiplied(12, 16, 22, 220));
    painter.rect_stroke(front, 1.5, stroke, egui::StrokeKind::Outside);
    response.on_hover_text("返回正常模式")
}

fn key_button(
    ui: &mut egui::Ui,
    app: &mut WinAdbApp,
    icon: Icon,
    label: &str,
    code: u32,
    icon_only: bool,
    height: f32,
) {
    let min_w = if icon_only { 32.0 } else { 0.0 };
    if icon_button_styled(
        ui,
        icon,
        label,
        IconButtonStyle {
            icon_only,
            min_size: Vec2::new(min_w, height),
            ..Default::default()
        },
    )
    .clicked()
    {
        tap_key(app, code);
    }
}

pub(super) fn tap_key(app: &mut WinAdbApp, code: u32) {
    app.send(Command::MirrorInput(MirrorInput::Key {
        pressed: true,
        keycode: code,
    }));
    app.send(Command::MirrorInput(MirrorInput::Key {
        pressed: false,
        keycode: code,
    }));
}
