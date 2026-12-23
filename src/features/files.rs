use eframe::egui::{self, Key, RichText, Vec2};
use winadb_domain::{OverwritePolicy, RemoteFileKind, RemotePath};

use crate::app::{ConfirmDelete, Language, WinAdbApp};
use crate::icons::{Icon, icon_button};
use crate::layout::CTRL_HEIGHT;
use crate::mapping::format_bytes;
use crate::runtime::Command;
use crate::theme::{ACCENT, DANGER, MUTED, aligned_row, aligned_wrap_row};

impl WinAdbApp {
    pub(crate) fn draw_files_panel(&mut self, ui: &mut egui::Ui) {
        let compact = self.compact_ui;
        let lang = self.language;
        aligned_wrap_row(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if icon_button(ui, Icon::FolderUp, lang.tr("上级", "Up"), compact, None).clicked() {
                self.send(Command::ListDir(self.current_dir.parent()));
            }
            if icon_button(ui, Icon::Refresh, lang.tr("刷新", "Refresh"), compact, None).clicked()
            {
                self.send(Command::ListDir(self.current_dir.clone()));
            }
            let path_w = (ui.available_width() - 270.0).clamp(140.0, 420.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.path_edit)
                    .desired_width(path_w)
                    .min_size(Vec2::new(path_w, CTRL_HEIGHT))
                    .font(egui::TextStyle::Monospace),
            );
            let go = icon_button(ui, Icon::ArrowRight, lang.tr("转到", "Go"), compact, None)
                .clicked()
                || (resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
            if go && let Ok(path) = RemotePath::new(self.path_edit.trim()) {
                self.send(Command::ListDir(path));
            }
            ui.separator();
            if icon_button(
                ui,
                Icon::Upload,
                lang.tr("上传文件", "Upload"),
                compact,
                None,
            )
            .clicked()
                && let Some(local) = rfd::FileDialog::new().pick_file()
            {
                let name = local
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("upload.bin");
                if let Ok(remote) = self.current_dir.join_component(name) {
                    self.send(Command::PushFile {
                        local,
                        remote,
                        overwrite: OverwritePolicy::ReplaceConfirmed,
                    });
                }
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.mkdir_name)
                    .hint_text(lang.tr("新文件夹名", "New folder"))
                    .desired_width(110.0)
                    .min_size(Vec2::new(110.0, CTRL_HEIGHT)),
            );
            if icon_button(
                ui,
                Icon::FolderPlus,
                lang.tr("新建", "Create"),
                compact,
                None,
            )
            .clicked()
                && !self.mkdir_name.trim().is_empty()
                && let Ok(path) = self.current_dir.join_component(self.mkdir_name.trim())
            {
                self.send(Command::CreateDir(path));
                self.mkdir_name.clear();
            }
        });

        ui.add_space(4.0);
        let max_w = ui.available_width();
        let show_perms = max_w >= 460.0;

        egui::ScrollArea::vertical()
            .id_salt("files_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.entries.is_empty() {
                    ui.label(
                        RichText::new(if self.devices.selected.is_some() {
                            lang.tr("目录为空或正在读取…", "Directory is empty or loading…")
                        } else {
                            lang.tr(
                                "连接并选择设备后浏览 /sdcard 文件。",
                                "Select a connected device to browse /sdcard.",
                            )
                        })
                        .color(MUTED),
                    );
                    return;
                }
                let name_col_w = if show_perms {
                    (max_w - 310.0).max(140.0)
                } else {
                    (max_w - 200.0).max(110.0)
                };
                egui::Grid::new("files_grid")
                    .striped(true)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new(lang.tr("名称", "Name")).strong().color(MUTED));
                        ui.label(RichText::new(lang.tr("类型", "Type")).strong().color(MUTED));
                        ui.label(RichText::new(lang.tr("大小", "Size")).strong().color(MUTED));
                        if show_perms {
                            ui.label(
                                RichText::new(lang.tr("权限", "Perms"))
                                    .strong()
                                    .color(MUTED),
                            );
                        }
                        ui.label(
                            RichText::new(lang.tr("操作", "Actions"))
                                .strong()
                                .color(MUTED),
                        );
                        ui.end_row();

                        let mut action = None;
                        for entry in &self.entries {
                            let is_dir = entry.kind == RemoteFileKind::Directory
                                || entry.target_kind == Some(RemoteFileKind::Directory);
                            let display_owned;
                            let display = if is_dir {
                                display_owned =
                                    format!("{} {}", lang.tr("[目录]", "[DIR]"), entry.name);
                                display_owned.as_str()
                            } else {
                                entry.name.as_str()
                            };
                            ui.allocate_ui_with_layout(
                                Vec2::new(name_col_w, ui.spacing().interact_size.y),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_max_width(name_col_w);
                                    if is_dir {
                                        let resp = ui.add(
                                            egui::Label::new(RichText::new(display).color(ACCENT))
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                        );
                                        if resp
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .on_hover_text(entry.path.as_str())
                                            .clicked()
                                        {
                                            action =
                                                Some(FileRowAction::OpenDir(entry.path.clone()));
                                        }
                                    } else {
                                        ui.add(egui::Label::new(display).truncate())
                                            .on_hover_text(entry.path.as_str());
                                    }
                                },
                            );

                            ui.label(
                                RichText::new(kind_label(entry.kind, lang))
                                    .small()
                                    .color(MUTED),
                            );
                            let size_text = entry
                                .size_bytes
                                .map(format_bytes)
                                .unwrap_or_else(|| "—".to_owned());
                            ui.label(RichText::new(size_text).small().color(MUTED));

                            if show_perms {
                                ui.label(
                                    RichText::new(entry.permissions.as_deref().unwrap_or("—"))
                                        .small()
                                        .monospace()
                                        .color(MUTED),
                                );
                            }

                            aligned_row(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                if !is_dir
                                    && icon_button(
                                        ui,
                                        Icon::Download,
                                        lang.tr("下载", "Pull"),
                                        compact,
                                        None,
                                    )
                                    .clicked()
                                    && let Some(folder) = rfd::FileDialog::new().pick_folder()
                                {
                                    action = Some(FileRowAction::Pull {
                                        remote: entry.path.clone(),
                                        local: folder.join(&entry.name),
                                    });
                                }
                                if icon_button(
                                    ui,
                                    Icon::Rename,
                                    lang.tr("重命名", "Rename"),
                                    compact,
                                    None,
                                )
                                .clicked()
                                {
                                    action = Some(FileRowAction::Rename(
                                        entry.path.clone(),
                                        entry.name.clone(),
                                    ));
                                }
                                if icon_button(
                                    ui,
                                    Icon::Trash,
                                    lang.tr("删除", "Delete"),
                                    compact,
                                    Some(DANGER),
                                )
                                .clicked()
                                {
                                    action = Some(FileRowAction::Delete(
                                        entry.path.clone(),
                                        entry.name.clone(),
                                    ));
                                }
                            });
                            ui.end_row();
                        }
                        match action {
                            Some(FileRowAction::OpenDir(path)) => {
                                self.send(Command::ListDir(path));
                            }
                            Some(FileRowAction::Pull { remote, local }) => {
                                self.send(Command::PullFile {
                                    remote,
                                    local,
                                    overwrite: OverwritePolicy::ReplaceConfirmed,
                                });
                            }
                            Some(FileRowAction::Rename(path, name)) => {
                                self.rename_target = Some((path, name));
                            }
                            Some(FileRowAction::Delete(path, name)) => {
                                self.confirm_delete = Some(ConfirmDelete { path, name });
                            }
                            None => {}
                        }
                    });
            });
    }
}

enum FileRowAction {
    OpenDir(RemotePath),
    Pull {
        remote: RemotePath,
        local: std::path::PathBuf,
    },
    Rename(RemotePath, String),
    Delete(RemotePath, String),
}

fn kind_label(kind: RemoteFileKind, lang: Language) -> &'static str {
    match kind {
        RemoteFileKind::Directory => lang.tr("目录", "Dir"),
        RemoteFileKind::File => lang.tr("文件", "File"),
        RemoteFileKind::Symlink => lang.tr("链接", "Link"),
        RemoteFileKind::Other => lang.tr("其他", "Other"),
    }
}
