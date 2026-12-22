use eframe::egui::{self, Key, PointerButton, RichText, Vec2};
use winadb_domain::{MirrorInput, MirrorPointer, MirrorTouchAction};
use winadb_scrcpy::control::keycode;

use crate::app::WinAdbApp;
use crate::icons::{Icon, icon_button};
use crate::keys::keycode_for;
use crate::layout::CTRL_HEIGHT;
use crate::mapping::{frame_point, parse_resolution};
use crate::runtime::Command;
use crate::theme::{ACCENT, CARD, LINE, MUTED, aligned_row, aligned_wrap_row};

use super::mirror::tap_key;

impl WinAdbApp {
    pub(super) fn draw_wm_controls_card(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new()
            .fill(CARD)
            .stroke(egui::Stroke::new(1.0, LINE))
            .corner_radius(7.0)
            .inner_margin(7.0)
            .show(ui, |ui| {
                if let Some(ov) = &self.overview {
                    ui.label(
                        RichText::new(format!(
                            "物理: {}  ·  覆盖: {}  ·  DPI: {}",
                            ov.screen_physical.as_deref().unwrap_or("—"),
                            ov.screen_override.as_deref().unwrap_or("无"),
                            ov.screen_density.as_deref().unwrap_or("—")
                        ))
                        .small()
                        .color(MUTED),
                    );
                }
                aligned_wrap_row(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new("预设:").small().color(MUTED));
                    for (w, h, label) in [
                        (720, 1600, "720×1600"),
                        (1080, 1920, "1080×1920"),
                        (1080, 2400, "1080×2400"),
                        (1440, 3200, "1440×3200"),
                    ] {
                        if ui
                            .add(egui::Button::new(label).min_size(Vec2::new(0.0, CTRL_HEIGHT)))
                            .clicked()
                        {
                            self.wm_size_input = format!("{w}x{h}");
                            self.send(Command::SetDeviceDisplaySize(Some((w, h))));
                        }
                    }
                    if icon_button(ui, Icon::Refresh, "恢复默认", self.compact_ui, Some(ACCENT))
                        .clicked()
                    {
                        self.send(Command::SetDeviceDisplaySize(None));
                    }
                });

                aligned_row(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new("自定义:").small().color(MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.wm_size_input)
                            .hint_text("宽x高 如 1080x2400")
                            .desired_width(105.0)
                            .min_size(Vec2::new(105.0, CTRL_HEIGHT)),
                    );
                    if icon_button(ui, Icon::Check, "应用分辨率", self.compact_ui, None).clicked()
                    {
                        if let Some(size) = parse_resolution(&self.wm_size_input) {
                            self.send(Command::SetDeviceDisplaySize(Some(size)));
                        } else {
                            self.error = Some(
                                "分辨率格式无效，请输入如 1080x2400（范围 240..7680）".to_owned(),
                            );
                        }
                    }
                });

                aligned_wrap_row(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new("DPI:").small().color(MUTED));
                    for dpi in [320u32, 400, 480, 560] {
                        if ui
                            .add(
                                egui::Button::new(dpi.to_string())
                                    .min_size(Vec2::new(0.0, CTRL_HEIGHT)),
                            )
                            .clicked()
                        {
                            self.wm_density_input = dpi.to_string();
                            self.send(Command::SetDeviceDensity(Some(dpi)));
                        }
                    }
                    ui.add(
                        egui::TextEdit::singleline(&mut self.wm_density_input)
                            .hint_text("DPI")
                            .desired_width(48.0)
                            .min_size(Vec2::new(48.0, CTRL_HEIGHT)),
                    );
                    if icon_button(ui, Icon::Check, "应用", self.compact_ui, None).clicked() {
                        if let Ok(dpi) = self.wm_density_input.trim().parse::<u32>()
                            && (120..=960).contains(&dpi)
                        {
                            self.send(Command::SetDeviceDensity(Some(dpi)));
                        } else {
                            self.error = Some("DPI 需在 120..=960 之间".to_owned());
                        }
                    }
                    if icon_button(ui, Icon::Refresh, "重置", self.compact_ui, Some(ACCENT))
                        .clicked()
                    {
                        self.send(Command::SetDeviceDensity(None));
                    }
                });
            });
    }

    pub(super) fn handle_pointer(
        &mut self,
        ui: &egui::Ui,
        rect: egui::Rect,
        response: &egui::Response,
    ) {
        if !self.control_ready {
            return;
        }
        let pointer = ui.input(|input| input.pointer.clone());
        let Some(pos) = pointer.interact_pos().or_else(|| pointer.latest_pos()) else {
            return;
        };
        let mapped = frame_point(
            (rect.min.x, rect.min.y),
            (rect.width(), rect.height()),
            self.mirror_size,
            (pos.x, pos.y),
        );

        if response.clicked_by(PointerButton::Secondary) {
            tap_key(self, keycode::BACK);
            return;
        }
        if response.clicked_by(PointerButton::Middle) {
            tap_key(self, keycode::HOME);
            return;
        }

        if let Some((x, y)) = mapped {
            let pressed = pointer.button_pressed(PointerButton::Primary)
                && (response.hovered() || response.is_pointer_button_down_on());
            let released = pointer.button_released(PointerButton::Primary);
            if pressed {
                self.touch_down = true;
                self.last_touch = Some((x, y));
                self.send(Command::MirrorInput(MirrorInput::Touch {
                    action: MirrorTouchAction::Down,
                    pointer: MirrorPointer::GenericFinger,
                    x,
                    y,
                }));
            } else if self.touch_down
                && pointer.button_down(PointerButton::Primary)
                && self.last_touch != Some((x, y))
            {
                self.last_touch = Some((x, y));
                self.send(Command::MirrorInput(MirrorInput::Touch {
                    action: MirrorTouchAction::Move,
                    pointer: MirrorPointer::GenericFinger,
                    x,
                    y,
                }));
            }
            if released && self.touch_down {
                self.touch_down = false;
                self.send(Command::MirrorInput(MirrorInput::Touch {
                    action: MirrorTouchAction::Up,
                    pointer: MirrorPointer::GenericFinger,
                    x,
                    y,
                }));
            }

            let scroll = ui.input(|input| input.smooth_scroll_delta);
            if response.hovered() && (scroll.x.abs() > 0.1 || scroll.y.abs() > 0.1) {
                self.send(Command::MirrorInput(MirrorInput::Scroll {
                    x,
                    y,
                    hscroll: -scroll.x / 40.0,
                    vscroll: -scroll.y / 40.0,
                }));
            }
        } else if self.touch_down && pointer.button_released(PointerButton::Primary) {
            self.touch_down = false;
            if let Some((x, y)) = self.last_touch {
                self.send(Command::MirrorInput(MirrorInput::Touch {
                    action: MirrorTouchAction::Up,
                    pointer: MirrorPointer::GenericFinger,
                    x,
                    y,
                }));
            }
        }
    }

    pub(super) fn forward_keys(&mut self, ui: &egui::Ui) {
        if !self.control_ready || ui.ctx().wants_keyboard_input() {
            return;
        }
        let events = ui.input(|input| input.events.clone());
        for event in events {
            match event {
                egui::Event::Key {
                    key,
                    pressed,
                    repeat: false,
                    modifiers,
                    ..
                } => {
                    if self.mirror_only && key == Key::Escape {
                        continue;
                    }
                    let cmd = modifiers.command || modifiers.ctrl;
                    if key == Key::F5 || (cmd && matches!(key, Key::M | Key::F | Key::R | Key::S)) {
                        continue;
                    }
                    if let Some(code) = keycode_for(key) {
                        self.send(Command::MirrorInput(MirrorInput::Key {
                            pressed,
                            keycode: code,
                        }));
                    }
                }
                egui::Event::Text(text) if !text.is_empty() => {
                    self.send(Command::MirrorInput(MirrorInput::Text(text)));
                }
                _ => {}
            }
        }
    }
}
