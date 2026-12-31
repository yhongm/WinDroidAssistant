use eframe::egui::{self, RichText};

use crate::app::WinAdbApp;
use crate::icons::{self, Icon, icon_button, icon_toggle};
use crate::layout;
use crate::runtime::Command;
use crate::theme::{ACCENT, DANGER, MUTED, aligned_col, aligned_row};

const COLLAPSED_RAIL_W: f32 = 36.0;

impl WinAdbApp {
    pub(crate) fn draw_top(&mut self, ctx: &egui::Context) {
        let lang = self.language;
        let top_compact = layout::is_compact(
            self.compact_ui,
            ctx.content_rect().width(),
            layout::TOP_COMPACT_W,
        );
        egui::TopBottomPanel::top("top")
            .exact_height(48.0)
            .show(ctx, |ui| {
                aligned_row(ui, |ui| {
                    ui.label(
                        RichText::new("WinDroidAssistant")
                            .size(18.0)
                            .color(ACCENT)
                            .strong(),
                    );
                    if !top_compact {
                        ui.label(
                            RichText::new(lang.tr("远程操作台", "Remote Console"))
                                .small()
                                .color(MUTED),
                        );
                    }
                    ui.separator();

                    let sidebar_label = if self.show_left_sidebar {
                        lang.tr("收起设备栏", "Hide Devices")
                    } else {
                        lang.tr("展开设备栏", "Show Devices")
                    };
                    if icon_button(ui, Icon::SidebarLeft, sidebar_label, top_compact, None)
                        .clicked()
                    {
                        self.show_left_sidebar = !self.show_left_sidebar;
                    }
                    let workspace_label = if self.show_right_workspace {
                        lang.tr("收起工作区", "Hide Workspace")
                    } else {
                        lang.tr("展开工作区", "Show Workspace")
                    };
                    if icon_button(ui, Icon::SidebarRight, workspace_label, top_compact, None)
                        .clicked()
                    {
                        self.show_right_workspace = !self.show_right_workspace;
                    }
                    icon_toggle(
                        ui,
                        &mut self.compact_ui,
                        Icon::Compact,
                        lang.tr("精简 UI", "Compact"),
                        top_compact,
                    )
                    .on_hover_text(lang.tr(
                        "精简模式：按钮仅显示菜单图标（Ctrl+Shift+M）",
                        "Compact mode: icon-only toolbar buttons (Ctrl+Shift+M)",
                    ));
                    let can_mirror_only = self.can_enter_mirror_only() || self.mirror_only;
                    let mirror_hover = if can_mirror_only {
                        lang.tr(
                            "只保留远程画面和返回图标（Ctrl+Shift+F / Esc 退出）",
                            "Mirror-only floating window (Ctrl+Shift+F / Esc to exit)",
                        )
                    } else {
                        lang.tr(
                            "请先连接设备并成功投屏后再进入仅远程桌面",
                            "Connect and start mirroring before entering mirror-only mode",
                        )
                    };
                    ui.add_enabled_ui(can_mirror_only, |ui| {
                        if icon_toggle(
                            ui,
                            &mut self.mirror_only,
                            Icon::MirrorOnly,
                            lang.tr("仅远程桌面", "Mirror Only"),
                            top_compact,
                        )
                        .on_hover_text(mirror_hover)
                        .on_disabled_hover_text(lang.tr(
                            "请先连接设备并成功投屏后再进入仅远程桌面",
                            "Connect and start mirroring before entering mirror-only mode",
                        ))
                        .changed()
                            && self.mirror_only
                        {
                            self.enter_mirror_only();
                        }
                    });
                    if icon_button(
                        ui,
                        Icon::Refresh,
                        lang.tr("刷新设备", "Refresh"),
                        top_compact,
                        None,
                    )
                    .on_hover_text(lang.tr(
                        "刷新在线设备列表（F5 / Ctrl+R）",
                        "Refresh online devices (F5 / Ctrl+R)",
                    ))
                    .clicked()
                    {
                        self.send(Command::RefreshDevices);
                    }
                    if !self.is_selected_ios()
                        && icon_button(
                            ui,
                            Icon::QrCode,
                            lang.tr("扫码无线连接", "QR Pair"),
                            top_compact,
                            Some(ACCENT),
                        )
                        .clicked()
                    {
                        self.open_qr_pairing(ctx);
                    }
                    if icon_button(
                        ui,
                        Icon::Camera,
                        lang.tr("截图", "Screenshot"),
                        top_compact,
                        None,
                    )
                    .on_hover_text(lang.tr(
                        "截取设备屏幕（Ctrl+Shift+S）",
                        "Capture device screenshot (Ctrl+Shift+S)",
                    ))
                    .clicked()
                    {
                        self.send(Command::CaptureScreenshot);
                    }
                    ui.separator();
                    if ui
                        .small_button(RichText::new(lang.tr("关于", "About")).color(MUTED))
                        .on_hover_text(
                            lang.tr("查看版本号与编译时间", "View version and build time"),
                        )
                        .clicked()
                    {
                        self.show_about = true;
                    }
                    if ui
                        .small_button(RichText::new(lang.button_label()).color(ACCENT))
                        .on_hover_text(lang.tr("切换为英文界面", "Switch to Chinese"))
                        .clicked()
                    {
                        self.language = self.language.toggle();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let adb = if self.adb_version.is_empty() {
                            lang.tr("ADB 未就绪", "ADB unavailable").to_owned()
                        } else {
                            self.adb_version
                                .split('·')
                                .next()
                                .unwrap_or(&self.adb_version)
                                .trim()
                                .to_owned()
                        };
                        let max_w = ui.available_width().max(40.0);
                        ui.set_max_width(max_w);
                        ui.add(
                            egui::Label::new(RichText::new(adb).small().color(MUTED)).truncate(),
                        )
                        .on_hover_text(&self.adb_path);
                    });
                });
            });

        egui::TopBottomPanel::top("status")
            .exact_height(24.0)
            .show(ctx, |ui| {
                aligned_row(ui, |ui| {
                    if let Some(error) = &self.error {
                        ui.colored_label(DANGER, error);
                    } else {
                        ui.label(RichText::new(&self.status).small().color(MUTED));
                    }
                    if let Some(overview) = &self.overview {
                        ui.separator();
                        let summary = format!(
                            "{}: {} ({})  ·  {} {}  ·  {} {}",
                            lang.tr("当前设备", "Device"),
                            overview.model.as_deref().unwrap_or("Android"),
                            overview.serial.as_str(),
                            lang.tr("电量", "Battery"),
                            overview
                                .battery_percent
                                .map(|p| format!("{p}%"))
                                .unwrap_or_else(|| "—".to_owned()),
                            lang.tr("屏幕", "Display"),
                            overview
                                .screen_override
                                .as_deref()
                                .or(overview.screen_physical.as_deref())
                                .unwrap_or("—"),
                        );
                        ui.label(RichText::new(summary).small().color(MUTED));
                    }
                });
            });
    }

    pub(crate) fn can_fold_after_mirror(&self) -> bool {
        self.mirror_running || self.mirror_connecting
    }

    pub(crate) fn draw_collapsed_rail(&mut self, ctx: &egui::Context, left: bool) {
        let lang = self.language;
        let (id, icon, hover) = if left {
            (
                "left_rail",
                Icon::Devices,
                lang.tr("展开设备列表", "Show Devices"),
            )
        } else {
            (
                "right_rail",
                Icon::Workspace,
                lang.tr(
                    "展开文件 / 应用 / 日志 / 终端 / 信息",
                    "Show Files / Apps / Logcat / Shell / Info",
                ),
            )
        };
        let panel = if left {
            egui::SidePanel::left(id)
        } else {
            egui::SidePanel::right(id)
        };
        panel
            .resizable(false)
            .exact_width(COLLAPSED_RAIL_W)
            .show(ctx, |ui| {
                aligned_col(ui, |ui| {
                    ui.add_space(10.0);
                    if icons::rail_icon_button(ui, icon, hover).clicked() {
                        if left {
                            self.show_left_sidebar = true;
                        } else {
                            self.show_right_workspace = true;
                        }
                    }
                });
            });
    }
}
