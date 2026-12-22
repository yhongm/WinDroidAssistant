use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
};

use winadb_adb::AdbTransport;
use winadb_domain::PackageName;

use super::{Backend, Event, InternalMsg, emit, format_error};

impl Backend {
    pub(super) fn spawn_list_apps(&mut self) {
        let Some(target) = self.require_online() else {
            return;
        };
        let epoch = self.selection_epoch.load(Ordering::SeqCst);
        let epoch_ref = Arc::clone(&self.selection_epoch);
        let transport = Arc::clone(&self.transport);
        let events = self.events.clone();
        let context = self.context.clone();
        tokio::spawn(async move {
            let result = transport.list_applications(&target.serial).await;
            if epoch_ref.load(Ordering::SeqCst) == epoch {
                match result {
                    Ok(apps) => emit(&events, &context, Event::Apps(apps)).await,
                    Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
                }
            }
        });
    }

    pub(super) fn spawn_launch_app(&mut self, package: PackageName) {
        let Some(target) = self.require_online() else {
            return;
        };
        let transport = Arc::clone(&self.transport);
        let events = self.events.clone();
        let context = self.context.clone();
        tokio::spawn(async move {
            match transport.launch_application(&target.serial, &package).await {
                Ok(()) => {
                    emit(
                        &events,
                        &context,
                        Event::Status(format!("已启动 {}", package.as_str())),
                    )
                    .await;
                }
                Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
            }
        });
    }

    pub(super) fn spawn_stop_app(&mut self, package: PackageName) {
        let Some(target) = self.require_online() else {
            return;
        };
        let transport = Arc::clone(&self.transport);
        let events = self.events.clone();
        let context = self.context.clone();
        tokio::spawn(async move {
            match transport
                .force_stop_application(&target.serial, &package)
                .await
            {
                Ok(()) => {
                    emit(
                        &events,
                        &context,
                        Event::Status(format!("已停止 {}", package.as_str())),
                    )
                    .await;
                }
                Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
            }
        });
    }

    pub(super) fn spawn_install_apk(&mut self, path: PathBuf) {
        let Some(target) = self.require_online() else {
            return;
        };
        let epoch = self.selection_epoch.load(Ordering::SeqCst);
        let transport = Arc::clone(&self.transport);
        let events = self.events.clone();
        let context = self.context.clone();
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            match transport.install_apk(&target.serial, &path).await {
                Ok(()) => {
                    emit(
                        &events,
                        &context,
                        Event::Status(format!("已安装 {}", path.display())),
                    )
                    .await;
                    let _ = tx.send(InternalMsg::ReloadApps(epoch));
                }
                Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
            }
        });
    }
}
