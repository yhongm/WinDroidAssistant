use eframe::egui::{self, RichText, Vec2};

use crate::app::WinAdbApp;
use crate::icons::{Icon, icon_button};
use crate::mapping::format_kib;
use crate::runtime::Command;
use crate::theme::{MUTED, aligned_row};

impl WinAdbApp {
    pub(crate) fn draw_info_panel(&mut self, ui: &mut egui::Ui) {
        aligned_row(ui, |ui| {
            ui.label(RichText::new("设备硬件与系统详细参数").color(MUTED));
            if icon_button(ui, Icon::Refresh, "刷新信息", self.compact_ui, None).clicked() {
                self.send(Command::LoadOverview);
            }
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("info_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(overview) = &self.overview {
                    info_row(ui, "型号", overview.model.as_deref());
                    info_row(ui, "厂商", overview.manufacturer.as_deref());
                    info_row(ui, "品牌", overview.brand.as_deref());
                    info_row(ui, "序列号", Some(overview.serial.as_str()));
                    info_row(ui, "Android 版本", overview.android_version.as_deref());
                    info_row(
                        ui,
                        "API 级别",
                        overview.api_level.map(|level| level.to_string()).as_deref(),
                    );
                    info_row(ui, "CPU 架构 (ABI)", overview.abi.as_deref());
                    info_row(ui, "内核版本", overview.kernel_version.as_deref());
                    info_row(ui, "SoC 芯片", overview.soc.as_deref());
                    info_row(
                        ui,
                        "CPU 核心数",
                        overview.cpu_cores.map(|cores| cores.to_string()).as_deref(),
                    );
                    info_row(
                        ui,
                        "当前电量",
                        overview
                            .battery_percent
                            .map(|percent| format!("{percent}%"))
                            .as_deref(),
                    );
                    info_row(
                        ui,
                        "运行内存",
                        overview.memory_total_kib.map(format_kib).as_deref(),
                    );
                    if let (Some(used), Some(total)) =
                        (overview.storage_used_kib, overview.storage_total_kib)
                    {
                        info_row(
                            ui,
                            "内部存储",
                            Some(&format!("{} / {}", format_kib(used), format_kib(total))),
                        );
                    }
                    info_row(ui, "物理分辨率", overview.screen_physical.as_deref());
                    info_row(ui, "覆盖分辨率", overview.screen_override.as_deref());
                    info_row(ui, "屏幕密度 (DPI)", overview.screen_density.as_deref());
                    info_row(ui, "字体缩放", overview.font_scale.as_deref());
                    info_row(ui, "Wi-Fi 网络", overview.wifi_ssid.as_deref());
                    info_row(ui, "IP 地址", overview.ip_address.as_deref());
                    info_row(ui, "MAC 地址", overview.mac_address.as_deref());
                } else {
                    ui.label(
                        RichText::new("选择在线设备后显示型号、电量、存储与分辨率详情。")
                            .color(MUTED),
                    );
                }
            });
    }
}

pub(crate) fn info_row(ui: &mut egui::Ui, label: &str, value: Option<&str>) {
    let text = value.filter(|v| !v.is_empty()).unwrap_or("—");
    aligned_row(ui, |ui| {
        ui.label(RichText::new(label).color(MUTED));
        let remaining = ui.available_width().max(24.0);
        ui.allocate_ui_with_layout(
            Vec2::new(remaining, ui.spacing().interact_size.y),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.set_max_width(remaining);
                let response = ui.add(egui::Label::new(text).truncate());
                if text.chars().count() > 24 {
                    response.on_hover_text(text);
                }
            },
        );
    });
}
