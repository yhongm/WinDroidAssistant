use eframe::egui::{self, RichText, Vec2};

use crate::app::WinAdbApp;
use crate::icons::{Icon, icon_button};
use crate::mapping::format_kib;
use crate::runtime::Command;
use crate::theme::{MUTED, aligned_row};

impl WinAdbApp {
    pub(crate) fn draw_info_panel(&mut self, ui: &mut egui::Ui) {
        let lang = self.language;
        aligned_row(ui, |ui| {
            ui.label(
                RichText::new(
                    lang.tr("设备硬件与系统详细参数", "Device Hardware & System Details"),
                )
                .color(MUTED),
            );
            if icon_button(
                ui,
                Icon::Refresh,
                lang.tr("刷新信息", "Refresh"),
                self.compact_ui,
                None,
            )
            .clicked()
            {
                self.send(Command::LoadOverview);
            }
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("info_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(overview) = &self.overview {
                    let is_ios = overview.platform.is_ios();
                    info_row(ui, lang.tr("型号", "Model"), overview.model.as_deref());
                    info_row(
                        ui,
                        lang.tr("厂商", "Manufacturer"),
                        overview.manufacturer.as_deref(),
                    );
                    info_row(ui, lang.tr("品牌", "Brand"), overview.brand.as_deref());
                    info_row(
                        ui,
                        lang.tr("序列号", "Serial"),
                        Some(overview.serial.as_str()),
                    );
                    info_row(
                        ui,
                        if is_ios {
                            lang.tr("系统版本", "OS Version")
                        } else {
                            lang.tr("Android 版本", "Android Version")
                        },
                        overview.android_version.as_deref(),
                    );
                    if !is_ios {
                        info_row(
                            ui,
                            lang.tr("API 级别", "API Level"),
                            overview.api_level.map(|level| level.to_string()).as_deref(),
                        );
                    }
                    info_row(
                        ui,
                        lang.tr("CPU 架构 (ABI)", "CPU ABI"),
                        overview.abi.as_deref(),
                    );
                    if !is_ios {
                        info_row(
                            ui,
                            lang.tr("内核版本", "Kernel"),
                            overview.kernel_version.as_deref(),
                        );
                        info_row(ui, lang.tr("SoC 芯片", "SoC"), overview.soc.as_deref());
                        info_row(
                            ui,
                            lang.tr("CPU 核心数", "CPU Cores"),
                            overview.cpu_cores.map(|cores| cores.to_string()).as_deref(),
                        );
                    }
                    info_row(
                        ui,
                        lang.tr("当前电量", "Battery"),
                        overview
                            .battery_percent
                            .map(|percent| format!("{percent}%"))
                            .as_deref(),
                    );
                    if !is_ios {
                        info_row(
                            ui,
                            lang.tr("运行内存", "Memory"),
                            overview.memory_total_kib.map(format_kib).as_deref(),
                        );
                        if let (Some(used), Some(total)) =
                            (overview.storage_used_kib, overview.storage_total_kib)
                        {
                            info_row(
                                ui,
                                lang.tr("内部存储", "Storage"),
                                Some(&format!("{} / {}", format_kib(used), format_kib(total))),
                            );
                        }
                    }
                    info_row(
                        ui,
                        lang.tr("物理分辨率", "Physical Size"),
                        overview.screen_physical.as_deref(),
                    );
                    if !is_ios {
                        info_row(
                            ui,
                            lang.tr("覆盖分辨率", "Override Size"),
                            overview.screen_override.as_deref(),
                        );
                        info_row(
                            ui,
                            lang.tr("屏幕密度 (DPI)", "Density (DPI)"),
                            overview.screen_density.as_deref(),
                        );
                        info_row(
                            ui,
                            lang.tr("字体缩放", "Font Scale"),
                            overview.font_scale.as_deref(),
                        );
                        info_row(
                            ui,
                            lang.tr("Wi-Fi 网络", "Wi-Fi"),
                            overview.wifi_ssid.as_deref(),
                        );
                        info_row(
                            ui,
                            lang.tr("IP 地址", "IP Address"),
                            overview.ip_address.as_deref(),
                        );
                    }
                    info_row(
                        ui,
                        lang.tr("MAC 地址", "MAC Address"),
                        overview.mac_address.as_deref(),
                    );
                    if is_ios {
                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(6.0);
                        let unsupported = overview
                            .android_version
                            .as_deref()
                            .and_then(|v| v.strip_prefix("iOS "))
                            .and_then(|v| v.split('.').next())
                            .and_then(|m| m.parse::<u32>().ok())
                            .is_some_and(|major| major < 17);
                        let (color, msg) = if unsupported {
                            (
                                egui::Color32::from_rgb(245, 198, 108),
                                lang.tr(
                                    "当前系统版本低于 iOS 17，不支持 CoreDevice 投屏与控制。",
                                    "iOS version is below 17; CoreDevice mirroring & control require iOS 17+.",
                                ),
                            )
                        } else {
                            (
                                MUTED,
                                lang.tr(
                                    "版本要求：支持 iOS 17 及以上版本（需开启「隐私与安全性 → 开发者模式」并信任此电脑）。",
                                    "Compatibility: Requires iOS 17+ with Developer Mode enabled and computer trusted.",
                                ),
                            )
                        };
                        ui.label(RichText::new(msg).small().color(color));
                    }
                } else {
                    ui.label(
                        RichText::new(lang.tr(
                            "选择在线设备后显示型号、电量、存储与分辨率详情。",
                            "Select an online device to view model, battery, storage, and display details.",
                        ))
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
