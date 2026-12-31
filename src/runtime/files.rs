use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
};

use tokio_util::sync::CancellationToken;
use winadb_adb::AdbTransport;
use winadb_domain::{OverwritePolicy, RemotePath};

use super::{Backend, Event, InternalMsg, emit, format_error};

impl Backend {
    pub(super) fn spawn_list_dir(&mut self, path: RemotePath) {
        let Some(target) = self.require_online() else {
            return;
        };
        let epoch = self.selection_epoch.load(Ordering::SeqCst);
        let epoch_ref = Arc::clone(&self.selection_epoch);
        let events = self.events.clone();
        let context = self.context.clone();
        if winadb_ios::is_ios_serial(target.serial.as_str()) {
            let serial = target.serial.as_str().to_owned();
            tokio::spawn(async move {
                let result = winadb_ios::list_ios_dir(&serial, &path).await;
                if epoch_ref.load(Ordering::SeqCst) == epoch {
                    match result {
                        Ok(entries) => {
                            emit(&events, &context, Event::Directory { path, entries }).await
                        }
                        Err(err) => emit(&events, &context, Event::Error(err)).await,
                    }
                }
            });
            return;
        }
        let transport = Arc::clone(&self.transport);
        tokio::spawn(async move {
            let result = transport.list_directory(&target.serial, &path).await;
            if epoch_ref.load(Ordering::SeqCst) == epoch {
                match result {
                    Ok(entries) => {
                        emit(&events, &context, Event::Directory { path, entries }).await
                    }
                    Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
                }
            }
        });
    }

    pub(super) fn spawn_push_file(
        &mut self,
        local: PathBuf,
        remote: RemotePath,
        overwrite: OverwritePolicy,
    ) {
        let Some(target) = self.require_online() else {
            return;
        };
        let epoch = self.selection_epoch.load(Ordering::SeqCst);
        let events = self.events.clone();
        let context = self.context.clone();
        let tx = self.internal_tx.clone();
        if winadb_ios::is_ios_serial(target.serial.as_str()) {
            let serial = target.serial.as_str().to_owned();
            tokio::spawn(async move {
                match winadb_ios::push_ios_file(&serial, &local, &remote).await {
                    Ok(()) => {
                        emit(
                            &events,
                            &context,
                            Event::TransferDone(format!("已上传 {}", remote.as_str())),
                        )
                        .await;
                        let _ = tx.send(InternalMsg::ReloadDir(epoch, remote.parent()));
                    }
                    Err(err) => emit(&events, &context, Event::Error(err)).await,
                }
            });
            return;
        }
        let transport = Arc::clone(&self.transport);
        tokio::spawn(async move {
            let cancel = CancellationToken::new();
            match transport
                .push_file(&target.serial, &local, &remote, overwrite, cancel)
                .await
            {
                Ok(()) => {
                    emit(
                        &events,
                        &context,
                        Event::TransferDone(format!("已上传 {}", remote.as_str())),
                    )
                    .await;
                    let _ = tx.send(InternalMsg::ReloadDir(epoch, remote.parent()));
                }
                Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
            }
        });
    }

    pub(super) fn spawn_pull_file(
        &mut self,
        remote: RemotePath,
        local: PathBuf,
        overwrite: OverwritePolicy,
    ) {
        let Some(target) = self.require_online() else {
            return;
        };
        let events = self.events.clone();
        let context = self.context.clone();
        if winadb_ios::is_ios_serial(target.serial.as_str()) {
            let serial = target.serial.as_str().to_owned();
            tokio::spawn(async move {
                match winadb_ios::pull_ios_file(&serial, &remote, &local).await {
                    Ok(()) => {
                        emit(
                            &events,
                            &context,
                            Event::TransferDone(format!("已下载到 {}", local.display())),
                        )
                        .await;
                    }
                    Err(err) => emit(&events, &context, Event::Error(err)).await,
                }
            });
            return;
        }
        let transport = Arc::clone(&self.transport);
        tokio::spawn(async move {
            let cancel = CancellationToken::new();
            match transport
                .pull_file(&target.serial, &remote, &local, overwrite, cancel)
                .await
            {
                Ok(()) => {
                    emit(
                        &events,
                        &context,
                        Event::TransferDone(format!("已下载到 {}", local.display())),
                    )
                    .await;
                }
                Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
            }
        });
    }

    pub(super) fn spawn_create_dir(&mut self, path: RemotePath) {
        let Some(target) = self.require_online() else {
            return;
        };
        let epoch = self.selection_epoch.load(Ordering::SeqCst);
        let events = self.events.clone();
        let context = self.context.clone();
        let tx = self.internal_tx.clone();
        if winadb_ios::is_ios_serial(target.serial.as_str()) {
            let serial = target.serial.as_str().to_owned();
            tokio::spawn(async move {
                match winadb_ios::create_ios_dir(&serial, &path).await {
                    Ok(()) => {
                        emit(
                            &events,
                            &context,
                            Event::Status(format!("已创建 {}", path.as_str())),
                        )
                        .await;
                        let _ = tx.send(InternalMsg::ReloadDir(epoch, path.parent()));
                    }
                    Err(err) => emit(&events, &context, Event::Error(err)).await,
                }
            });
            return;
        }
        let transport = Arc::clone(&self.transport);
        tokio::spawn(async move {
            match transport.create_directory(&target.serial, &path).await {
                Ok(()) => {
                    emit(
                        &events,
                        &context,
                        Event::Status(format!("已创建 {}", path.as_str())),
                    )
                    .await;
                    let _ = tx.send(InternalMsg::ReloadDir(epoch, path.parent()));
                }
                Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
            }
        });
    }

    pub(super) fn spawn_rename(&mut self, from: RemotePath, to: RemotePath) {
        let Some(target) = self.require_online() else {
            return;
        };
        let epoch = self.selection_epoch.load(Ordering::SeqCst);
        let events = self.events.clone();
        let context = self.context.clone();
        let tx = self.internal_tx.clone();
        if winadb_ios::is_ios_serial(target.serial.as_str()) {
            let serial = target.serial.as_str().to_owned();
            tokio::spawn(async move {
                match winadb_ios::rename_ios_path(&serial, &from, &to).await {
                    Ok(()) => {
                        emit(
                            &events,
                            &context,
                            Event::Status(format!("已重命名为 {}", to.as_str())),
                        )
                        .await;
                        let _ = tx.send(InternalMsg::ReloadDir(epoch, from.parent()));
                    }
                    Err(err) => emit(&events, &context, Event::Error(err)).await,
                }
            });
            return;
        }
        let transport = Arc::clone(&self.transport);
        tokio::spawn(async move {
            match transport.rename_entry(&target.serial, &from, &to).await {
                Ok(()) => {
                    emit(
                        &events,
                        &context,
                        Event::Status(format!("已重命名为 {}", to.as_str())),
                    )
                    .await;
                    let _ = tx.send(InternalMsg::ReloadDir(epoch, from.parent()));
                }
                Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
            }
        });
    }

    pub(super) fn spawn_delete(&mut self, path: RemotePath) {
        let Some(target) = self.require_online() else {
            return;
        };
        let epoch = self.selection_epoch.load(Ordering::SeqCst);
        let events = self.events.clone();
        let context = self.context.clone();
        let tx = self.internal_tx.clone();
        if winadb_ios::is_ios_serial(target.serial.as_str()) {
            let serial = target.serial.as_str().to_owned();
            tokio::spawn(async move {
                match winadb_ios::delete_ios_path(&serial, &path).await {
                    Ok(()) => {
                        emit(
                            &events,
                            &context,
                            Event::Status(format!("已删除 {}", path.as_str())),
                        )
                        .await;
                        let _ = tx.send(InternalMsg::ReloadDir(epoch, path.parent()));
                    }
                    Err(err) => emit(&events, &context, Event::Error(err)).await,
                }
            });
            return;
        }
        let transport = Arc::clone(&self.transport);
        tokio::spawn(async move {
            match transport.delete_file(&target.serial, &path).await {
                Ok(()) => {
                    emit(
                        &events,
                        &context,
                        Event::Status(format!("已删除 {}", path.as_str())),
                    )
                    .await;
                    let _ = tx.send(InternalMsg::ReloadDir(epoch, path.parent()));
                }
                Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
            }
        });
    }
}
