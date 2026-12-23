use std::{fs, path::Path};

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Vec2,
};

use crate::layout::CTRL_HEIGHT;

pub const ACCENT: Color32 = Color32::from_rgb(46, 196, 182);
pub const DANGER: Color32 = Color32::from_rgb(232, 93, 93);
pub const PANEL: Color32 = Color32::from_rgb(18, 22, 28);
pub const CARD: Color32 = Color32::from_rgb(27, 33, 42);
pub const LINE: Color32 = Color32::from_rgb(48, 58, 72);
pub const MUTED: Color32 = Color32::from_rgb(148, 160, 176);

pub fn configure(context: &egui::Context) {
    set_fonts(context);
    context.set_theme(egui::ThemePreference::Dark);
    context.set_visuals(build_visuals());
    context.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 7.0);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);
        style.spacing.interact_size.y = CTRL_HEIGHT;
        style.text_styles = [
            (egui::TextStyle::Small, FontId::proportional(11.5)),
            (egui::TextStyle::Body, FontId::proportional(13.5)),
            (egui::TextStyle::Button, FontId::proportional(13.0)),
            (egui::TextStyle::Heading, FontId::proportional(18.0)),
            (egui::TextStyle::Monospace, FontId::monospace(12.5)),
        ]
        .into();
    });
}

fn build_visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL;
    visuals.window_fill = CARD;
    visuals.extreme_bg_color = Color32::from_rgb(12, 15, 20);
    visuals.faint_bg_color = CARD;
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(46, 196, 182, 70);
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    visuals.widgets.noninteractive.bg_stroke = eframe::egui::Stroke::new(1.0, LINE);
    visuals
}

/// 行内控件垂直居中，避免按钮和输入框高低错位。
pub fn aligned_row<R>(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    ui.horizontal(|ui| {
        ui.spacing_mut().interact_size.y = CTRL_HEIGHT;
        add_contents(ui)
    })
}

/// 可换行的工具条，交叉轴仍垂直居中。
pub fn aligned_wrap_row<R>(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().interact_size.y = CTRL_HEIGHT;
        add_contents(ui)
    })
}

/// 列内控件左缘拉齐，避免长短按钮错落。
pub fn aligned_col<R>(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    ui.vertical(add_contents)
}

fn set_fonts(context: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/System/Library/Fonts/STHeiti Light.ttc",
            "/System/Library/Fonts/STHeiti Medium.ttc",
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
        ]
    } else if cfg!(windows) {
        &[
            "C:/Windows/Fonts/msyh.ttc",
            "C:/Windows/Fonts/simhei.ttf",
            "C:/Windows/Fonts/msyh.ttf",
        ]
    } else {
        &[
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        ]
    };
    for candidate in candidates {
        if let Ok(bytes) = fs::read(Path::new(candidate)) {
            let mut font_data = FontData::from_owned(bytes);
            if cfg!(target_os = "macos") && candidate.contains("Hiragino") {
                font_data.tweak.y_offset_factor = 0.12;
            }
            fonts
                .font_data
                .insert("winadb-cjk".to_owned(), font_data.into());
            if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
                if cfg!(target_os = "macos") {
                    // Keep egui's Latin metrics first so ASCII menu labels center properly with icons.
                    family.push("winadb-cjk".to_owned());
                } else {
                    family.insert(0, "winadb-cjk".to_owned());
                }
            }
            if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
                family.push("winadb-cjk".to_owned());
            }
            break;
        }
    }
    context.set_fonts(fonts);
}
