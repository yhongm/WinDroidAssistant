use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use tokio_util::sync::CancellationToken;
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
        if winadb_ios::is_ios_serial(target.serial.as_str()) {
            let cancel = CancellationToken::new();
            let cancel_clone = cancel.clone();
            let events = self.events.clone();
            let context = self.context.clone();
            let serial = target.serial.as_str().to_owned();
            let epoch = self.selection_epoch.load(Ordering::SeqCst);
            let epoch_ref = Arc::clone(&self.selection_epoch);
            self.ios_logcat = Some(cancel);
            self.emit_now(Event::Status("iOS 日志流已开启 (syslog_relay)".to_owned()));
            tokio::spawn(async move {
                let events_cb = events.clone();
                let ctx_cb = context.clone();
                let res = winadb_ios::stream_ios_syslog(serial, cancel_clone, move |line| {
                    if !super::SHUTTING_DOWN.load(Ordering::Relaxed)
                        && events_cb.try_send(Event::Logcat(line)).is_ok()
                    {
                        ctx_cb.request_repaint();
                    }
                })
                .await;
                if let Err(err) = res
                    && epoch_ref.load(Ordering::SeqCst) == epoch
                {
                    super::emit(&events, &context, Event::Error(err)).await;
                }
            });
            return;
        }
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
        if let Some(cancel) = self.ios_logcat.take() {
            cancel.cancel();
        }
        if let Some(handle) = self.logcat.take() {
            tokio::spawn(async move {
                let _ = handle.close().await;
            });
        }
    }
}
