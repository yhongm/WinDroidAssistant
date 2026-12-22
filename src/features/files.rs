use eframe::egui::{self, Key, RichText, Vec2};
use winadb_domain::{OverwritePolicy, RemoteFileKind, RemotePath};

use crate::app::{ConfirmDelete, WinAdbApp};
use crate::icons::{Icon, icon_button};
use crate::layout::CTRL_HEIGHT;
use crate::mapping::format_bytes;
use crate::runtime::Command;
use crate::theme::{ACCENT, DANGER, MUTED, aligned_row, aligned_wrap_row};

impl WinAdbApp {
    pub(crate) fn draw_files_panel(&mut self, ui: &mut egui::Ui) {
        let compact = self.compact_ui;
        aligned_wrap_row(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if icon_button(ui, Icon::FolderUp, "上级", compact, None).clicked() {
                self.send(Command::ListDir(self.current_dir.parent()));
            }
            if icon_button(ui, Icon::Refresh, "刷新", compact, None).clicked() {
                self.send(Command::ListDir(self.current_dir.clone()));
            }
            let path_w = (ui.available_width() - 270.0).clamp(140.0, 420.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.path_edit)
                    .desired_width(path_w)
                    .min_size(Vec2::new(path_w, CTRL_HEIGHT))
                    .font(egui::TextStyle::Monospace),
            );
            let go = icon_button(ui, Icon::ArrowRight, "转到", compact, None).clicked()
                || (resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
            if go && let Ok(path) = RemotePath::new(self.path_edit.trim()) {
                self.send(Command::ListDir(path));
            }
            ui.separator();
            if icon_button(ui, Icon::Upload, "上传文件", compact, None).clicked()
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
                    .hint_text("新文件夹名")
                    .desired_width(110.0)
                    .min_size(Vec2::new(110.0, CTRL_HEIGHT)),
            );
            if icon_button(ui, Icon::FolderPlus, "新建", compact, None).clicked()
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
                            "目录为空或正在读取…"
                        } else {
                            "连接并选择设备后浏览 /sdcard 文件。"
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
                        ui.label(RichText::new("名称").strong().color(MUTED));
                        ui.label(RichText::new("类型").strong().color(MUTED));
                        ui.label(RichText::new("大小").strong().color(MUTED));
                        if show_perms {
                            ui.label(RichText::new("权限").strong().color(MUTED));
                        }
                        ui.label(RichText::new("操作").strong().color(MUTED));
                        ui.end_row();

                        let mut action = None;
                        for entry in &self.entries {
                            let is_dir = entry.kind == RemoteFileKind::Directory
                                || entry.target_kind == Some(RemoteFileKind::Directory);
                            let display_owned;
                            let display = if is_dir {
                                display_owned = format!("[目录] {}", entry.name);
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

                            ui.label(RichText::new(kind_label(entry.kind)).small().color(MUTED));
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
                                    && icon_button(ui, Icon::Download, "下载", compact, None)
                                        .clicked()
                                    && let Some(folder) = rfd::FileDialog::new().pick_folder()
                                {
                                    action = Some(FileRowAction::Pull {
                                        remote: entry.path.clone(),
                                        local: folder.join(&entry.name),
                                    });
                                }
                                if icon_button(ui, Icon::Rename, "重命名", compact, None).clicked()
                                {
                                    action = Some(FileRowAction::Rename(
                                        entry.path.clone(),
                                        entry.name.clone(),
                                    ));
                                }
                                if icon_button(ui, Icon::Trash, "删除", compact, Some(DANGER))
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

fn kind_label(kind: RemoteFileKind) -> &'static str {
    match kind {
        RemoteFileKind::Directory => "目录",
        RemoteFileKind::File => "文件",
        RemoteFileKind::Symlink => "链接",
        RemoteFileKind::Other => "其他",
    }
}
