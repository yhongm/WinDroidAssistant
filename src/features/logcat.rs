use eframe::egui::{self, RichText, Vec2};
use winadb_adb::{LogcatFilter, LogcatLevel, filter_log_text};

use crate::app::{LogLevelFilter, WinAdbApp};
use crate::icons::{Icon, icon_button};
use crate::layout::CTRL_HEIGHT;
use crate::runtime::Command;
use crate::theme::{ACCENT, MUTED, aligned_wrap_row};

impl WinAdbApp {
    pub(crate) fn draw_logcat_panel(&mut self, ui: &mut egui::Ui) {
        let compact = self.compact_ui;
        let lang = self.language;
        aligned_wrap_row(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if self.logcat_running {
                if icon_button(ui, Icon::Stop, lang.tr("停止采集", "Stop"), compact, None).clicked()
                {
                    self.send(Command::StopLogcat);
                    self.logcat_running = false;
                }
            } else if icon_button(
                ui,
                Icon::Play,
                lang.tr("开始采集", "Start"),
                compact,
                Some(ACCENT),
            )
            .clicked()
            {
                self.send(Command::StartLogcat);
                self.logcat_running = true;
            }
            if icon_button(ui, Icon::Clear, lang.tr("清空", "Clear"), compact, None).clicked() {
                self.logcat.clear();
                self.logcat_version = self.logcat_version.wrapping_add(1);
                self.logcat_cached.clear();
            }
            let can_copy = !self.logcat.is_empty();
            ui.add_enabled_ui(can_copy, |ui| {
                if icon_button(ui, Icon::Check, lang.tr("复制日志", "Copy"), compact, None)
                    .on_hover_text(lang.tr(
                        "复制当前筛选后的日志内容到剪贴板",
                        "Copy filtered log text to clipboard",
                    ))
                    .clicked()
                {
                    let text = if !self.logcat_cached.is_empty() {
                        self.logcat_cached.clone()
                    } else {
                        self.logcat.clone()
                    };
                    let lines = text.lines().count();
                    ui.ctx().copy_text(text);
                    self.status = match lang {
                        crate::app::Language::Zh => format!("已复制 {lines} 行日志到剪贴板"),
                        crate::app::Language::En => format!("Copied {lines} log lines to clipboard"),
                    };
                }
            });
            ui.separator();
            ui.label(
                RichText::new(lang.tr("级别:", "Level:"))
                    .small()
                    .color(MUTED),
            );
            for (level, label) in [
                (LogLevelFilter::All, lang.tr("全部", "All")),
                (LogLevelFilter::WarnUp, "Warn+"),
                (LogLevelFilter::ErrorOnly, lang.tr("仅Error", "Error")),
            ] {
                if ui
                    .selectable_label(self.logcat_level == level, label)
                    .clicked()
                {
                    self.logcat_level = level;
                }
            }
            let search_w = (ui.available_width() - 10.0).clamp(120.0, 260.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.logcat_filter)
                    .hint_text(lang.tr("关键字", "Keyword"))
                    .desired_width(search_w)
                    .min_size(Vec2::new(search_w, CTRL_HEIGHT)),
            );
        });
        aligned_wrap_row(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(
                RichText::new(lang.tr("包名", "Package"))
                    .small()
                    .color(MUTED),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.logcat_package)
                    .hint_text("com.example.app")
                    .desired_width(180.0)
                    .min_size(Vec2::new(180.0, CTRL_HEIGHT)),
            );
            ui.label(RichText::new("Tag").small().color(MUTED));
            ui.add(
                egui::TextEdit::singleline(&mut self.logcat_tag)
                    .hint_text("ActivityManager")
                    .desired_width(150.0)
                    .min_size(Vec2::new(150.0, CTRL_HEIGHT)),
            );
            self.refresh_logcat_pids();
            if !self.logcat_package.trim().is_empty() {
                let hint = if self.logcat_pids.is_empty() {
                    lang.tr(
                        "未解析到进程，按日志文本匹配",
                        "No PID resolved; matching log text",
                    )
                    .to_owned()
                } else {
                    format!(
                        "{} {}",
                        lang.tr("进程", "PID"),
                        self.logcat_pids
                            .iter()
                            .map(u32::to_string)
                            .collect::<Vec<_>>()
                            .join(",")
                    )
                };
                ui.label(RichText::new(hint).small().color(MUTED));
            }
        });

        ui.add_space(4.0);
        let keyword = self.logcat_filter.trim().to_owned();
        let tag = self.logcat_tag.trim().to_owned();
        let package = self.logcat_package.trim().to_owned();
        let level = logcat_level(self.logcat_level);
        let needs_filter = level != LogcatLevel::All
            || !keyword.is_empty()
            || !tag.is_empty()
            || !package.is_empty();
        let cache_key = format!(
            "{:?}\0{keyword}\0{tag}\0{package}\0{:?}",
            level, self.logcat_pids
        );
        if self.logcat_cache_version != self.logcat_version || self.logcat_cache_key != cache_key {
            self.logcat_cached = if needs_filter {
                let filter = LogcatFilter {
                    level,
                    keyword: &keyword,
                    tag: &tag,
                    package: &package,
                    package_pids: &self.logcat_pids,
                };
                filter_log_text(&self.logcat, &filter)
            } else {
                self.logcat.clone()
            };
            self.logcat_cache_version = self.logcat_version;
            self.logcat_cache_key = cache_key;
        }

        egui::ScrollArea::vertical()
            .id_salt("logcat_scroll")
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut placeholder;
                let view: &mut String = if self.logcat_cached.is_empty() {
                    placeholder = if needs_filter && !self.logcat.is_empty() {
                        lang.tr("没有符合过滤条件的日志。", "No log lines match the filter.")
                            .to_owned()
                    } else if self.logcat_running {
                        lang.tr("等待设备日志输出…", "Waiting for device logs…")
                            .to_owned()
                    } else {
                        lang.tr(
                            "点击「开始采集」接收实时 Logcat 日志。",
                            "Click \"Start\" to stream live Logcat logs.",
                        )
                        .to_owned()
                    };
                    &mut placeholder
                } else {
                    &mut self.logcat_cached
                };
                ui.add(
                    egui::TextEdit::multiline(view)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Monospace)
                        .interactive(false),
                );
            });
    }
}

fn logcat_level(filter: LogLevelFilter) -> LogcatLevel {
    match filter {
        LogLevelFilter::All => LogcatLevel::All,
        LogLevelFilter::WarnUp => LogcatLevel::WarnAndAbove,
        LogLevelFilter::ErrorOnly => LogcatLevel::ErrorOnly,
    }
}
