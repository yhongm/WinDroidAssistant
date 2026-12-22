use eframe::egui::{
    self, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind,
    Ui, Vec2, pos2,
};

use crate::layout::CTRL_HEIGHT;
use crate::theme::{ACCENT, CARD, LINE, MUTED};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Icon {
    SidebarLeft,
    SidebarRight,
    Compact,
    MirrorOnly,
    Refresh,
    QrCode,
    Camera,
    Play,
    Stop,
    Back,
    Home,
    Recents,
    Power,
    VolumeUp,
    VolumeDown,
    Menu,
    Send,
    Sliders,
    Devices,
    Workspace,
    Folder,
    FolderUp,
    FolderPlus,
    Upload,
    Download,
    Rename,
    Trash,
    Apps,
    Logcat,
    Terminal,
    Info,
    Link,
    Unlink,
    Wifi,
    Radar,
    Clear,
    Check,
    Close,
    Save,
    ArrowRight,
    CollapseLeft,
    CollapseRight,
    Key,
}

#[derive(Clone, Copy)]
pub(crate) struct IconButtonStyle {
    pub(crate) icon_only: bool,
    pub(crate) selected: bool,
    pub(crate) fill: Option<Color32>,
    pub(crate) stroke: Option<Stroke>,
    pub(crate) fg: Color32,
    pub(crate) min_size: Vec2,
    pub(crate) icon_size: f32,
}

impl Default for IconButtonStyle {
    fn default() -> Self {
        Self {
            icon_only: false,
            selected: false,
            fill: None,
            stroke: None,
            fg: Color32::from_rgb(225, 232, 240),
            min_size: Vec2::new(0.0, CTRL_HEIGHT),
            icon_size: 14.0,
        }
    }
}

/// 基础图标按钮：正常模式下为「图标 + 文字」，精简模式下仅显示图标并自动附带悬停提示。
pub(crate) fn icon_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    icon_only: bool,
    tint: Option<Color32>,
) -> Response {
    let fg = tint.unwrap_or(Color32::from_rgb(225, 232, 240));
    icon_button_styled(
        ui,
        icon,
        label,
        IconButtonStyle {
            icon_only,
            fg,
            ..Default::default()
        },
    )
}

/// 可切换状态的图标按钮（例如「精简 UI」「仅远程桌面」）。
pub(crate) fn icon_toggle(
    ui: &mut Ui,
    value: &mut bool,
    icon: Icon,
    label: &str,
    icon_only: bool,
) -> Response {
    let response = icon_button_styled(
        ui,
        icon,
        label,
        IconButtonStyle {
            icon_only,
            selected: *value,
            fg: if *value {
                ACCENT
            } else {
                Color32::from_rgb(225, 232, 240)
            },
            ..Default::default()
        },
    );
    if response.clicked() {
        *value = !*value;
    }
    response
}

/// 带完整样式控制的图标按钮（Tab、底部导航键、危险操作等复用）。
pub(crate) fn icon_button_styled(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    style: IconButtonStyle,
) -> Response {
    let font_id = FontId::proportional(13.0);
    let pad_x = if style.icon_only { 7.0 } else { 9.0 };
    let gap = 5.0;
    let icon_size = style.icon_size;

    let galley = if style.icon_only {
        None
    } else {
        Some(
            ui.painter()
                .layout_no_wrap(label.to_owned(), font_id, style.fg),
        )
    };

    let content_w = match &galley {
        Some(g) => icon_size + gap + g.size().x,
        None => icon_size,
    };
    let desired = Vec2::new(
        (content_w + pad_x * 2.0)
            .max(style.min_size.x)
            .max(if style.icon_only {
                CTRL_HEIGHT + 2.0
            } else {
                0.0
            }),
        style.min_size.y.max(CTRL_HEIGHT),
    );

    let (rect, mut response) = ui.allocate_exact_size(desired, Sense::click());
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let hovered = response.hovered();
        let active = response.is_pointer_button_down_on();
        let bg = if active {
            visuals.widgets.active.bg_fill
        } else if style.selected {
            style
                .fill
                .unwrap_or(Color32::from_rgba_unmultiplied(46, 196, 182, 34))
        } else if hovered {
            visuals.widgets.hovered.bg_fill
        } else {
            style.fill.unwrap_or(visuals.widgets.inactive.bg_fill)
        };
        let stroke = if active {
            Stroke::new(1.2, ACCENT)
        } else if style.selected {
            style.stroke.unwrap_or(Stroke::new(1.5, ACCENT))
        } else if hovered {
            style
                .stroke
                .unwrap_or(Stroke::new(1.0, Color32::from_rgb(86, 112, 134)))
        } else {
            style.stroke.unwrap_or(Stroke::new(1.0, LINE))
        };
        let fg = if style.selected || hovered {
            if style.fg == MUTED {
                Color32::from_rgb(230, 236, 244)
            } else {
                style.fg
            }
        } else {
            style.fg
        };

        let painter = ui.painter();
        painter.rect(rect, CornerRadius::same(6), bg, stroke, StrokeKind::Inside);

        let start_x = rect.center().x - content_w * 0.5;
        let icon_rect = Rect::from_center_size(
            pos2(start_x + icon_size * 0.5, rect.center().y),
            Vec2::splat(icon_size),
        );
        draw_icon(painter, icon_rect, icon, fg);

        if let Some(g) = galley {
            let text_pos = pos2(
                start_x + icon_size + gap,
                rect.center().y - g.size().y * 0.5,
            );
            painter.galley_with_override_text_color(text_pos, g, fg);
        }
    }

    if response.hovered() {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    if style.icon_only {
        response = response.on_hover_text(label);
    }
    response
}

/// 精简侧边折叠条专用圆形/方角图标按钮。
pub(crate) fn rail_icon_button(ui: &mut Ui, icon: Icon, hover: &str) -> Response {
    icon_button_styled(
        ui,
        icon,
        hover,
        IconButtonStyle {
            icon_only: true,
            fill: Some(CARD),
            stroke: Some(Stroke::new(1.0, LINE)),
            fg: ACCENT,
            min_size: Vec2::new(28.0, CTRL_HEIGHT),
            icon_size: 14.0,
            ..Default::default()
        },
    )
}

/// 在给定矩形内绘制居中的矢量图标。
pub(crate) fn draw_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height()) * 0.5;
    let stroke = Stroke::new((s * 0.22).clamp(1.2, 1.8), color);
    let thin = Stroke::new((s * 0.17).clamp(1.0, 1.5), color);
    let pt = |x: f32, y: f32| pos2(c.x + x * s, c.y + y * s);

    match icon {
        Icon::SidebarLeft => {
            painter.rect_stroke(
                Rect::from_min_max(pt(-0.85, -0.72), pt(0.85, 0.72)),
                1.5,
                stroke,
                StrokeKind::Inside,
            );
            painter.line_segment([pt(-0.28, -0.72), pt(-0.28, 0.72)], stroke);
            painter.rect_filled(
                Rect::from_min_max(pt(-0.82, -0.68), pt(-0.32, 0.68)),
                0.5,
                color.gamma_multiply(0.45),
            );
        }
        Icon::SidebarRight => {
            painter.rect_stroke(
                Rect::from_min_max(pt(-0.85, -0.72), pt(0.85, 0.72)),
                1.5,
                stroke,
                StrokeKind::Inside,
            );
            painter.line_segment([pt(0.28, -0.72), pt(0.28, 0.72)], stroke);
            painter.rect_filled(
                Rect::from_min_max(pt(0.32, -0.68), pt(0.82, 0.68)),
                0.5,
                color.gamma_multiply(0.45),
            );
        }
        Icon::Compact => {
            // 精简菜单图标：三横带小点/简洁视图切换
            for y in [-0.52, 0.0, 0.52] {
                painter.circle_filled(pt(-0.62, y), s * 0.14, color);
                painter.line_segment([pt(-0.24, y), pt(0.76, y)], stroke);
            }
        }
        Icon::MirrorOnly => {
            // 聚焦全屏角标
            let d = 0.78;
            let l = 0.34;
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                painter.line_segment([pt(sx * d, sy * (d - l)), pt(sx * d, sy * d)], stroke);
                painter.line_segment([pt(sx * (d - l), sy * d), pt(sx * d, sy * d)], stroke);
            }
            painter.rect_stroke(
                Rect::from_min_max(pt(-0.28, -0.40), pt(0.28, 0.40)),
                1.0,
                thin,
                StrokeKind::Inside,
            );
        }
        Icon::Refresh => {
            draw_arc(painter, c, s * 0.68, -2.2, 2.3, 18, stroke);
            let tip = pos2(
                c.x + (-2.2_f32).cos() * s * 0.68,
                c.y + (-2.2_f32).sin() * s * 0.68,
            );
            painter.line_segment([tip, tip + Vec2::new(s * 0.34, -s * 0.08)], stroke);
            painter.line_segment([tip, tip + Vec2::new(s * 0.02, s * 0.34)], stroke);
        }
        Icon::QrCode => {
            painter.rect_stroke(
                Rect::from_min_max(pt(-0.82, -0.82), pt(-0.12, -0.12)),
                0.8,
                thin,
                StrokeKind::Inside,
            );
            painter.rect_stroke(
                Rect::from_min_max(pt(0.12, -0.82), pt(0.82, -0.12)),
                0.8,
                thin,
                StrokeKind::Inside,
            );
            painter.rect_stroke(
                Rect::from_min_max(pt(-0.82, 0.12), pt(-0.12, 0.82)),
                0.8,
                thin,
                StrokeKind::Inside,
            );
            painter.rect_filled(
                Rect::from_min_max(pt(0.18, 0.18), pt(0.46, 0.46)),
                0.0,
                color,
            );
            painter.rect_filled(
                Rect::from_min_max(pt(0.54, 0.54), pt(0.82, 0.82)),
                0.0,
                color,
            );
        }
        Icon::Camera => {
            painter.rect_stroke(
                Rect::from_min_max(pt(-0.86, -0.42), pt(0.86, 0.68)),
                1.5,
                stroke,
                StrokeKind::Inside,
            );
            painter.line_segment([pt(-0.36, -0.42), pt(-0.22, -0.68)], stroke);
            painter.line_segment([pt(-0.22, -0.68), pt(0.22, -0.68)], stroke);
            painter.line_segment([pt(0.22, -0.68), pt(0.36, -0.42)], stroke);
            painter.circle_stroke(pt(0.0, 0.13), s * 0.28, thin);
        }
        Icon::Play => {
            painter.add(egui::Shape::convex_polygon(
                vec![pt(-0.42, -0.66), pt(0.68, 0.0), pt(-0.42, 0.66)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Stop => {
            painter.rect_filled(
                Rect::from_min_max(pt(-0.56, -0.56), pt(0.56, 0.56)),
                1.5,
                color,
            );
        }
        Icon::Back => {
            painter.line_segment([pt(0.32, -0.64), pt(-0.36, 0.0)], stroke);
            painter.line_segment([pt(-0.36, 0.0), pt(0.32, 0.64)], stroke);
        }
        Icon::Home => {
            painter.line_segment([pt(-0.78, -0.02), pt(0.0, -0.74)], stroke);
            painter.line_segment([pt(0.0, -0.74), pt(0.78, -0.02)], stroke);
            painter.line_segment([pt(-0.54, -0.08), pt(-0.54, 0.72)], stroke);
            painter.line_segment([pt(0.54, -0.08), pt(0.54, 0.72)], stroke);
            painter.line_segment([pt(-0.54, 0.72), pt(0.54, 0.72)], stroke);
        }
        Icon::Recents => {
            painter.rect_stroke(
                Rect::from_min_max(pt(-0.62, -0.62), pt(0.62, 0.62)),
                1.5,
                stroke,
                StrokeKind::Inside,
            );
        }
        Icon::Power => {
            draw_arc(painter, pt(0.0, 0.08), s * 0.64, -1.05, 4.19, 18, stroke);
            painter.line_segment([pt(0.0, -0.78), pt(0.0, 0.04)], stroke);
        }
        Icon::VolumeUp => {
            draw_speaker(painter, &pt, color);
            painter.line_segment([pt(0.32, 0.0), pt(0.84, 0.0)], stroke);
            painter.line_segment([pt(0.58, -0.26), pt(0.58, 0.26)], stroke);
        }
        Icon::VolumeDown => {
            draw_speaker(painter, &pt, color);
            painter.line_segment([pt(0.34, 0.0), pt(0.84, 0.0)], stroke);
        }
        Icon::Menu => {
            for y in [-0.52, 0.0, 0.52] {
                painter.line_segment([pt(-0.74, y), pt(0.74, y)], stroke);
            }
        }
        Icon::Send => {
            painter.line_segment([pt(-0.76, 0.0), pt(0.74, -0.62)], stroke);
            painter.line_segment([pt(0.74, -0.62), pt(0.22, 0.72)], stroke);
            painter.line_segment([pt(0.22, 0.72), pt(-0.08, 0.14)], stroke);
            painter.line_segment([pt(-0.08, 0.14), pt(-0.76, 0.0)], stroke);
        }
        Icon::Sliders => {
            for (y, x) in [(-0.5, -0.2), (0.0, 0.35), (0.5, -0.35)] {
                painter.line_segment([pt(-0.78, y), pt(0.78, y)], thin);
                painter.circle_filled(pt(x, y), s * 0.20, color);
            }
        }
        Icon::Devices => {
            painter.rect_stroke(
                Rect::from_min_max(pt(-0.50, -0.82), pt(0.50, 0.82)),
                1.8,
                stroke,
                StrokeKind::Inside,
            );
            painter.circle_filled(pt(0.0, 0.56), s * 0.09, color);
        }
        Icon::Workspace => {
            painter.rect_stroke(
                Rect::from_min_max(pt(-0.78, -0.72), pt(0.78, 0.72)),
                1.5,
                stroke,
                StrokeKind::Inside,
            );
            painter.line_segment([pt(-0.78, -0.20), pt(0.78, -0.20)], thin);
            painter.line_segment([pt(-0.18, -0.20), pt(-0.18, 0.72)], thin);
        }
        Icon::Folder => {
            painter.line_segment([pt(-0.82, -0.60), pt(-0.18, -0.60)], stroke);
            painter.line_segment([pt(-0.18, -0.60), pt(0.02, -0.34)], stroke);
            painter.line_segment([pt(0.02, -0.34), pt(0.82, -0.34)], stroke);
            painter.line_segment([pt(0.82, -0.34), pt(0.82, 0.64)], stroke);
            painter.line_segment([pt(0.82, 0.64), pt(-0.82, 0.64)], stroke);
            painter.line_segment([pt(-0.82, 0.64), pt(-0.82, -0.60)], stroke);
        }
        Icon::FolderUp => {
            painter.line_segment([pt(-0.78, 0.42), pt(-0.78, 0.66)], stroke);
            painter.line_segment([pt(-0.78, 0.66), pt(0.78, 0.66)], stroke);
            painter.line_segment([pt(0.78, 0.66), pt(0.78, 0.42)], stroke);
            painter.line_segment([pt(0.0, 0.36), pt(0.0, -0.64)], stroke);
            painter.line_segment([pt(-0.42, -0.24), pt(0.0, -0.66)], stroke);
            painter.line_segment([pt(0.42, -0.24), pt(0.0, -0.66)], stroke);
        }
        Icon::FolderPlus => {
            painter.line_segment([pt(-0.80, -0.58), pt(-0.16, -0.58)], thin);
            painter.line_segment([pt(-0.16, -0.58), pt(0.02, -0.34)], thin);
            painter.line_segment([pt(0.02, -0.34), pt(0.80, -0.34)], thin);
            painter.line_segment([pt(0.80, -0.34), pt(0.80, 0.64)], thin);
            painter.line_segment([pt(0.80, 0.64), pt(-0.80, 0.64)], thin);
            painter.line_segment([pt(-0.80, 0.64), pt(-0.80, -0.58)], thin);
            painter.line_segment([pt(0.0, -0.10), pt(0.0, 0.42)], stroke);
            painter.line_segment([pt(-0.26, 0.16), pt(0.26, 0.16)], stroke);
        }
        Icon::Upload => {
            painter.line_segment([pt(0.0, 0.40), pt(0.0, -0.68)], stroke);
            painter.line_segment([pt(-0.44, -0.26), pt(0.0, -0.70)], stroke);
            painter.line_segment([pt(0.44, -0.26), pt(0.0, -0.70)], stroke);
            painter.line_segment([pt(-0.76, 0.38), pt(-0.76, 0.70)], stroke);
            painter.line_segment([pt(-0.76, 0.70), pt(0.76, 0.70)], stroke);
            painter.line_segment([pt(0.76, 0.70), pt(0.76, 0.38)], stroke);
        }
        Icon::Download => {
            painter.line_segment([pt(0.0, -0.68), pt(0.0, 0.36)], stroke);
            painter.line_segment([pt(-0.44, -0.06), pt(0.0, 0.38)], stroke);
            painter.line_segment([pt(0.44, -0.06), pt(0.0, 0.38)], stroke);
            painter.line_segment([pt(-0.76, 0.38), pt(-0.76, 0.70)], stroke);
            painter.line_segment([pt(-0.76, 0.70), pt(0.76, 0.70)], stroke);
            painter.line_segment([pt(0.76, 0.70), pt(0.76, 0.38)], stroke);
        }
        Icon::Rename => {
            painter.line_segment([pt(-0.62, 0.68), pt(-0.50, 0.24)], stroke);
            painter.line_segment([pt(-0.50, 0.24), pt(0.40, -0.66)], stroke);
            painter.line_segment([pt(0.40, -0.66), pt(0.70, -0.36)], stroke);
            painter.line_segment([pt(0.70, -0.36), pt(-0.20, 0.54)], stroke);
            painter.line_segment([pt(-0.20, 0.54), pt(-0.62, 0.68)], stroke);
        }
        Icon::Trash => {
            painter.line_segment([pt(-0.74, -0.46), pt(0.74, -0.46)], stroke);
            painter.line_segment([pt(-0.28, -0.46), pt(-0.20, -0.74)], thin);
            painter.line_segment([pt(-0.20, -0.74), pt(0.20, -0.74)], thin);
            painter.line_segment([pt(0.20, -0.74), pt(0.28, -0.46)], thin);
            painter.line_segment([pt(-0.54, -0.46), pt(-0.46, 0.70)], stroke);
            painter.line_segment([pt(0.54, -0.46), pt(0.46, 0.70)], stroke);
            painter.line_segment([pt(-0.46, 0.70), pt(0.46, 0.70)], stroke);
            painter.line_segment([pt(-0.14, -0.18), pt(-0.14, 0.44)], thin);
            painter.line_segment([pt(0.14, -0.18), pt(0.14, 0.44)], thin);
        }
        Icon::Apps => {
            for (x0, y0) in [(-0.76, -0.76), (0.12, -0.76), (-0.76, 0.12), (0.12, 0.12)] {
                painter.rect_stroke(
                    Rect::from_min_max(pt(x0, y0), pt(x0 + 0.64, y0 + 0.64)),
                    1.2,
                    thin,
                    StrokeKind::Inside,
                );
            }
        }
        Icon::Logcat => {
            painter.rect_stroke(
                Rect::from_min_max(pt(-0.68, -0.78), pt(0.68, 0.78)),
                1.2,
                thin,
                StrokeKind::Inside,
            );
            for y in [-0.36, 0.0, 0.36] {
                painter.line_segment([pt(-0.38, y), pt(0.38, y)], stroke);
            }
        }
        Icon::Terminal => {
            painter.rect_stroke(
                Rect::from_min_max(pt(-0.84, -0.68), pt(0.84, 0.68)),
                1.5,
                thin,
                StrokeKind::Inside,
            );
            painter.line_segment([pt(-0.48, -0.28), pt(-0.14, 0.0)], stroke);
            painter.line_segment([pt(-0.14, 0.0), pt(-0.48, 0.28)], stroke);
            painter.line_segment([pt(0.06, 0.28), pt(0.48, 0.28)], stroke);
        }
        Icon::Info => {
            painter.circle_stroke(c, s * 0.76, thin);
            painter.circle_filled(pt(0.0, -0.34), s * 0.12, color);
            painter.line_segment([pt(0.0, -0.02), pt(0.0, 0.44)], stroke);
        }
        Icon::Link => {
            painter.line_segment([pt(-0.24, 0.24), pt(0.24, -0.24)], stroke);
            draw_arc(painter, pt(-0.38, 0.38), s * 0.36, 0.78, 3.92, 10, stroke);
            draw_arc(painter, pt(0.38, -0.38), s * 0.36, -2.36, 0.78, 10, stroke);
        }
        Icon::Unlink => {
            painter.line_segment([pt(-0.62, -0.62), pt(0.62, 0.62)], stroke);
            draw_arc(painter, pt(-0.38, 0.38), s * 0.34, 0.78, 3.92, 10, thin);
            draw_arc(painter, pt(0.38, -0.38), s * 0.34, -2.36, 0.78, 10, thin);
        }
        Icon::Wifi => {
            draw_arc(painter, pt(0.0, 0.50), s * 1.15, -2.35, -0.79, 14, thin);
            draw_arc(painter, pt(0.0, 0.50), s * 0.72, -2.30, -0.84, 12, stroke);
            painter.circle_filled(pt(0.0, 0.50), s * 0.15, color);
        }
        Icon::Radar => {
            painter.circle_stroke(c, s * 0.74, thin);
            painter.circle_stroke(c, s * 0.36, thin);
            painter.line_segment([c, pt(0.56, -0.48)], stroke);
            painter.circle_filled(c, s * 0.12, color);
        }
        Icon::Clear => {
            painter.circle_stroke(c, s * 0.74, thin);
            painter.line_segment([pt(-0.34, -0.34), pt(0.34, 0.34)], stroke);
            painter.line_segment([pt(0.34, -0.34), pt(-0.34, 0.34)], stroke);
        }
        Icon::Check => {
            painter.line_segment([pt(-0.64, 0.04), pt(-0.18, 0.50)], stroke);
            painter.line_segment([pt(-0.18, 0.50), pt(0.68, -0.46)], stroke);
        }
        Icon::Close => {
            painter.line_segment([pt(-0.56, -0.56), pt(0.56, 0.56)], stroke);
            painter.line_segment([pt(0.56, -0.56), pt(-0.56, 0.56)], stroke);
        }
        Icon::Save => {
            painter.rect_stroke(
                Rect::from_min_max(pt(-0.72, -0.72), pt(0.72, 0.72)),
                1.2,
                stroke,
                StrokeKind::Inside,
            );
            painter.rect_stroke(
                Rect::from_min_max(pt(-0.36, -0.72), pt(0.36, -0.22)),
                0.5,
                thin,
                StrokeKind::Inside,
            );
            painter.rect_stroke(
                Rect::from_min_max(pt(-0.42, 0.14), pt(0.42, 0.72)),
                0.5,
                thin,
                StrokeKind::Inside,
            );
        }
        Icon::ArrowRight => {
            painter.line_segment([pt(-0.64, 0.0), pt(0.60, 0.0)], stroke);
            painter.line_segment([pt(0.16, -0.44), pt(0.62, 0.0)], stroke);
            painter.line_segment([pt(0.16, 0.44), pt(0.62, 0.0)], stroke);
        }
        Icon::CollapseLeft => {
            painter.line_segment([pt(0.12, -0.54), pt(-0.42, 0.0)], stroke);
            painter.line_segment([pt(-0.42, 0.0), pt(0.12, 0.54)], stroke);
            painter.line_segment([pt(0.58, -0.54), pt(0.04, 0.0)], thin);
            painter.line_segment([pt(0.04, 0.0), pt(0.58, 0.54)], thin);
        }
        Icon::CollapseRight => {
            painter.line_segment([pt(-0.12, -0.54), pt(0.42, 0.0)], stroke);
            painter.line_segment([pt(0.42, 0.0), pt(-0.12, 0.54)], stroke);
            painter.line_segment([pt(-0.58, -0.54), pt(-0.04, 0.0)], thin);
            painter.line_segment([pt(-0.04, 0.0), pt(-0.58, 0.54)], thin);
        }
        Icon::Key => {
            painter.circle_stroke(pt(-0.34, 0.0), s * 0.36, stroke);
            painter.line_segment([pt(0.02, 0.0), pt(0.80, 0.0)], stroke);
            painter.line_segment([pt(0.48, 0.0), pt(0.48, 0.30)], stroke);
            painter.line_segment([pt(0.76, 0.0), pt(0.76, 0.24)], stroke);
        }
    }
}

fn draw_speaker(painter: &Painter, pt: &impl Fn(f32, f32) -> Pos2, color: Color32) {
    painter.add(egui::Shape::convex_polygon(
        vec![
            pt(-0.80, -0.26),
            pt(-0.44, -0.26),
            pt(0.02, -0.62),
            pt(0.02, 0.62),
            pt(-0.44, 0.26),
            pt(-0.80, 0.26),
        ],
        color,
        Stroke::NONE,
    ));
}

fn draw_arc(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    start: f32,
    end: f32,
    steps: usize,
    stroke: Stroke,
) {
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = start + (end - start) * t;
        pts.push(pos2(
            center.x + a.cos() * radius,
            center.y + a.sin() * radius,
        ));
    }
    painter.add(egui::Shape::line(pts, stroke));
}
