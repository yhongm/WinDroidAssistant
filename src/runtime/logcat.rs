use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use winadb_adb::AdbTransport;
use winadb_domain::PackageName;

use super::{Backend, Event, InternalMsg};

impl Backend {
    pub(super) fn spawn_resolve_logcat_pids(&mut self, package: String) {
        let Some(target) = self.require_online() else {
            return;
        };
        let Ok(parsed) = PackageName::new(&package) else {
            self.emit_now(Event::LogcatPids {
                package,
                pids: Vec::new(),
            });
            return;
        };
        let epoch = self.selection_epoch.load(Ordering::SeqCst);
        let transport = Arc::clone(&self.transport);
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let pids = transport.package_pids(&target.serial, &parsed).await;
            let _ = tx.send(InternalMsg::LogcatPids {
                epoch,
                package,
                pids,
            });
        });
    }

    pub(super) fn spawn_start_logcat(&mut self) {
        let Some(target) = self.require_online() else {
            return;
        };
        self.stop_logcat_nonblocking();
        let epoch = self.selection_epoch.load(Ordering::SeqCst);
        let epoch_ref = Arc::clone(&self.selection_epoch);
        let delay = self.mirror_launch_cancel.is_some();
        let transport = Arc::clone(&self.transport);
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            if delay {
                tokio::time::sleep(Duration::from_millis(1200)).await;
                if epoch_ref.load(Ordering::SeqCst) != epoch {
                    return;
                }
            }
            let result = transport.start_logcat(&target.serial).await;
            let _ = tx.send(InternalMsg::LogcatStarted { epoch, result });
        });
    }

    pub(super) fn stop_logcat_nonblocking(&mut self) {
        if let Some(handle) = self.logcat.take() {
            tokio::spawn(async move {
                let _ = handle.close().await;
            });
        }
    }
}
