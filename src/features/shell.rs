use eframe::egui::{self, Key, Vec2};

use crate::app::WinAdbApp;
use crate::icons::{Icon, icon_button};
use crate::layout::CTRL_HEIGHT;
use crate::runtime::Command;
use crate::theme::{ACCENT, aligned_row};

impl WinAdbApp {
    pub(crate) fn draw_shell_panel(&mut self, ui: &mut egui::Ui) {
        let compact = self.compact_ui;
        let lang = self.language;
        aligned_row(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if icon_button(
                ui,
                Icon::Link,
                lang.tr("连接终端", "Connect"),
                compact,
                Some(ACCENT),
            )
            .clicked()
            {
                self.send(Command::StartShell);
                self.shell_connected = true;
            }
            if icon_button(
                ui,
                Icon::Unlink,
                lang.tr("断开", "Disconnect"),
                compact,
                None,
            )
            .clicked()
            {
                self.send(Command::StopShell);
                self.shell_connected = false;
            }
            if icon_button(ui, Icon::Clear, lang.tr("清屏", "Clear"), compact, None).clicked() {
                self.shell_log.clear();
            }
        });

        ui.add_space(4.0);
        let out_height = (ui.available_height() - 38.0).max(100.0);
        egui::ScrollArea::vertical()
            .id_salt("shell_scroll")
            .stick_to_bottom(true)
            .max_height(out_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.shell_log)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Monospace)
                        .interactive(false),
                );
            });

        aligned_row(ui, |ui| {
            let btn_reserve = if compact { 36.0 } else { 76.0 };
            let input_w = (ui.available_width() - btn_reserve).max(100.0);
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.shell_input)
                    .desired_width(input_w)
                    .min_size(Vec2::new(input_w, CTRL_HEIGHT))
                    .font(egui::TextStyle::Monospace)
                    .hint_text(lang.tr(
                        "输入 adb shell 命令后按回车执行…",
                        "Type an adb shell command and press Enter…",
                    )),
            );
            let submit = icon_button(ui, Icon::Send, lang.tr("执行", "Run"), compact, None)
                .clicked()
                || (response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)));
            if submit && !self.shell_input.trim().is_empty() {
                self.shell_connected = true;
                self.send(Command::ShellLine(self.shell_input.clone()));
                self.shell_input.clear();
                response.request_focus();
            }
        });
    }
}
