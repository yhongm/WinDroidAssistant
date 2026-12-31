use eframe::egui::{self, Color32, Vec2};

use crate::app::{WinAdbApp, WorkspaceTab};
use crate::icons::{Icon, IconButtonStyle, icon_button, icon_button_styled};
use crate::layout;
use crate::runtime::Command;
use crate::theme::{ACCENT, CARD, LINE, MUTED, aligned_row};

const RIGHT_PANEL_DEFAULT_W: f32 = 520.0;
const RIGHT_PANEL_MIN_W: f32 = 260.0;
const RIGHT_PANEL_MAX_W: f32 = 920.0;

const WORKSPACE_TABS: [(WorkspaceTab, Icon, &str, &str); 5] = [
    (WorkspaceTab::Files, Icon::Folder, "文件管理", "Files"),
    (WorkspaceTab::Apps, Icon::Apps, "应用管理", "Apps"),
    (WorkspaceTab::Logcat, Icon::Logcat, "实时日志", "Logcat"),
    (WorkspaceTab::Shell, Icon::Terminal, "终端命令", "Shell"),
    (WorkspaceTab::Info, Icon::Info, "设备信息", "Info"),
];

impl WinAdbApp {
    pub(crate) fn draw_right_workspace(&mut self, ctx: &egui::Context) {
        egui::SidePanel::right("workspace")
            .resizable(true)
            .default_width(RIGHT_PANEL_DEFAULT_W)
            .width_range(RIGHT_PANEL_MIN_W..=RIGHT_PANEL_MAX_W)
            .show(ctx, |ui| {
                self.draw_tabbed_workspace(ui);
            });
    }

    pub(crate) fn draw_tabbed_workspace(&mut self, ui: &mut egui::Ui) {
        let available = ui.available_size();
        egui::Frame::new()
            .fill(Color32::from_rgb(15, 19, 25))
            .stroke(egui::Stroke::new(1.0, LINE))
            .corner_radius(8.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                let inner_w = (available.x - 22.0).max(200.0);
                let inner_h = (available.y - 22.0).max(160.0);
                ui.set_min_size(Vec2::new(inner_w, inner_h));
                ui.set_max_width(inner_w);

                // 顶部 Tab 切换栏
                let lang = self.language;
                let tab_compact =
                    layout::is_compact(self.compact_ui, inner_w, layout::WORKSPACE_COMPACT_W);
                aligned_row(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if (self.mirror_running || self.mirror_connecting)
                        && icon_button(
                            ui,
                            Icon::CollapseRight,
                            lang.tr("收起", "Hide"),
                            tab_compact,
                            None,
                        )
                        .on_hover_text(lang.tr("折叠右侧工作区", "Collapse workspace"))
                        .clicked()
                    {
                        self.show_right_workspace = false;
                    }
                    let is_ios = self.is_selected_ios();
                    for (tab, icon, zh_label, en_label) in WORKSPACE_TABS {
                        if is_ios && tab == WorkspaceTab::Shell {
                            continue;
                        }
                        let label = lang.tr(zh_label, en_label);
                        let selected = self.active_tab == tab;
                        let style = IconButtonStyle {
                            icon_only: tab_compact,
                            selected,
                            fill: Some(if selected { CARD } else { Color32::TRANSPARENT }),
                            stroke: Some(if selected {
                                egui::Stroke::new(1.5, ACCENT)
                            } else {
                                egui::Stroke::new(1.0, LINE)
                            }),
                            fg: if selected { ACCENT } else { MUTED },
                            ..Default::default()
                        };
                        if icon_button_styled(ui, icon, label, style).clicked()
                            && self.active_tab != tab
                        {
                            self.active_tab = tab;
                            self.ensure_tab_data_started(tab);
                        }
                    }
                });
                ui.add_space(2.0);
                ui.separator();
                ui.add_space(2.0);

                // 当前激活的 Tab 窗口内容
                let effective_tab = if self.is_selected_ios() && self.active_tab == WorkspaceTab::Shell
                {
                    WorkspaceTab::Info
                } else {
                    self.active_tab
                };
                match effective_tab {
                    WorkspaceTab::Files => self.draw_files_panel(ui),
                    WorkspaceTab::Apps => self.draw_apps_panel(ui),
                    WorkspaceTab::Logcat => self.draw_logcat_panel(ui),
                    WorkspaceTab::Shell => self.draw_shell_panel(ui),
                    WorkspaceTab::Info => self.draw_info_panel(ui),
                }
            });
    }

    pub(crate) fn ensure_tab_data_started(&mut self, tab: WorkspaceTab) {
        if self.devices.selected.is_none() {
            return;
        }
        match tab {
            WorkspaceTab::Shell if !self.shell_connected => {
                self.send(Command::StartShell);
                self.shell_connected = true;
            }
            WorkspaceTab::Logcat if !self.logcat_running => {
                self.send(Command::StartLogcat);
                self.logcat_running = true;
            }
            WorkspaceTab::Files if self.entries.is_empty() => {
                if let Ok(root) = winadb_domain::RemotePath::new("/") {
                    self.send(Command::ListDir(root));
                }
            }
            WorkspaceTab::Apps if self.apps.is_empty() => {
                self.send(Command::ListApps);
            }
            WorkspaceTab::Info if self.overview.is_none() => {
                self.send(Command::LoadOverview);
            }
            _ => {}
        }
    }
}
