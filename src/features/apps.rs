use eframe::egui::{self, Color32, RichText, Vec2};
use winadb_domain::PackageName;

use crate::app::WinAdbApp;
use crate::icons::{Icon, icon_button};
use crate::layout::CTRL_HEIGHT;
use crate::runtime::Command;
use crate::theme::{ACCENT, DANGER, MUTED, aligned_row, aligned_wrap_row};

impl WinAdbApp {
    pub(crate) fn draw_apps_panel(&mut self, ui: &mut egui::Ui) {
        let compact = self.compact_ui;
        let lang = self.language;
        aligned_wrap_row(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add(
                egui::TextEdit::singleline(&mut self.app_filter)
                    .hint_text(lang.tr("搜索过滤包名…", "Filter package name…"))
                    .desired_width(220.0)
                    .min_size(Vec2::new(220.0, CTRL_HEIGHT)),
            );
            ui.checkbox(
                &mut self.hide_system_apps,
                lang.tr("隐藏系统应用", "Hide system apps"),
            );
            if icon_button(ui, Icon::Refresh, lang.tr("刷新", "Refresh"), compact, None).clicked()
            {
                self.send(Command::ListApps);
            }
            if !self.is_selected_ios()
                && icon_button(
                    ui,
                    Icon::Upload,
                    lang.tr("安装 APK", "Install APK"),
                    compact,
                    None,
                )
                .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("APK", &["apk"])
                    .pick_file()
            {
                self.send(Command::InstallApk(path));
            }
        });

        let filter = self.app_filter.trim().to_lowercase();
        let filtered: Vec<_> = self
            .apps
            .iter()
            .filter(|app| !self.hide_system_apps || !app.system)
            .filter(|app| {
                filter.is_empty() || app.package.as_str().to_lowercase().contains(&filter)
            })
            .collect();

        ui.add_space(2.0);
        ui.label(
            RichText::new(match lang {
                crate::app::Language::Zh => format!("共 {} 个匹配应用", filtered.len()),
                crate::app::Language::En => format!("{} matching apps", filtered.len()),
            })
            .small()
            .color(MUTED),
        );
        ui.add_space(2.0);

        let row_w = ui.available_width();
        let mut action: Option<(bool, PackageName)> = None;
        egui::ScrollArea::vertical()
            .id_salt("apps_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Grid::new("apps_grid")
                    .striped(true)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        let pkg_w = (row_w - 130.0).max(160.0);
                        for app in filtered {
                            let package = app.package.as_str();
                            ui.allocate_ui_with_layout(
                                Vec2::new(pkg_w, ui.spacing().interact_size.y),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_max_width(pkg_w);
                                    let label_owned;
                                    let label = if app.disabled {
                                        label_owned = format!(
                                            "{package}  {}",
                                            lang.tr("[已冻结]", "[Disabled]")
                                        );
                                        label_owned.as_str()
                                    } else {
                                        package
                                    };
                                    let color = if app.disabled {
                                        DANGER
                                    } else {
                                        Color32::from_rgb(225, 231, 240)
                                    };
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(label).monospace().color(color),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(package);
                                },
                            );
                            aligned_row(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if icon_button(
                                    ui,
                                    Icon::Play,
                                    lang.tr("启动", "Launch"),
                                    compact,
                                    Some(ACCENT),
                                )
                                .clicked()
                                {
                                    action = Some((true, app.package.clone()));
                                }
                                if icon_button(
                                    ui,
                                    Icon::Stop,
                                    lang.tr("停止", "Stop"),
                                    compact,
                                    None,
                                )
                                .clicked()
                                {
                                    action = Some((false, app.package.clone()));
                                }
                            });
                            ui.end_row();
                        }
                    });
            });
        if let Some((launch, name)) = action {
            if launch {
                self.send(Command::LaunchApp(name));
            } else {
                self.send(Command::StopApp(name));
            }
        }
    }
}
