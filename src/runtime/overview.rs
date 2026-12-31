use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use winadb_adb::AdbTransport;
use winadb_domain::{DeviceSerial, RemotePath};

use super::shell::run_adb_shell;
use super::{Backend, DEFAULT_REMOTE_DIR, Event, InternalMsg, emit, format_error};

impl Backend {
    pub(super) fn spawn_load_overview(&mut self) {
        let Some(target) = self.require_online() else {
            return;
        };
        if winadb_ios::is_ios_serial(target.serial.as_str()) {
            self.spawn_load_ios_overview(target);
            return;
        }
        if self
            .overview_in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let epoch = self.selection_epoch.load(Ordering::SeqCst);
        let epoch_ref = Arc::clone(&self.selection_epoch);
        let flag = Arc::clone(&self.overview_in_flight);
        let transport = Arc::clone(&self.transport);
        let events = self.events.clone();
        let context = self.context.clone();
        tokio::spawn(async move {
            let result = transport.device_overview(&target.serial).await;
            if epoch_ref.load(Ordering::SeqCst) == epoch {
                flag.store(false, Ordering::SeqCst);
                match result {
                    Ok(overview) => {
                        emit(&events, &context, Event::Overview(Box::new(overview))).await
                    }
                    Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
                }
            }
        });
    }

    pub(super) fn spawn_set_display_size(&mut self, size: Option<(u32, u32)>) {
        let Some(target) = self.require_online() else {
            return;
        };
        let epoch = self.selection_epoch.load(Ordering::SeqCst);
        let adb = self.transport.executable().to_path_buf();
        let events = self.events.clone();
        let context = self.context.clone();
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let arg = match size {
                Some((w, h)) => format!("{w}x{h}"),
                None => "reset".to_owned(),
            };
            match run_adb_shell(&adb, &target.serial, &["wm", "size", &arg]).await {
                Ok(()) => {
                    let msg = match size {
                        Some((w, h)) => format!("设备屏幕分辨率已设为 {w}×{h}"),
                        None => "设备屏幕分辨率已恢复默认".to_owned(),
                    };
                    emit(&events, &context, Event::Status(msg)).await;
                    let _ = tx.send(InternalMsg::ReloadOverviewAndMirror {
                        epoch,
                        restart_mirror: true,
                    });
                }
                Err(detail) => emit(&events, &context, Event::Error(detail)).await,
            }
        });
    }

    pub(super) fn spawn_set_density(&mut self, density: Option<u32>) {
        let Some(target) = self.require_online() else {
            return;
        };
        let epoch = self.selection_epoch.load(Ordering::SeqCst);
        let adb = self.transport.executable().to_path_buf();
        let events = self.events.clone();
        let context = self.context.clone();
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let arg = match density {
                Some(dpi) => dpi.to_string(),
                None => "reset".to_owned(),
            };
            match run_adb_shell(&adb, &target.serial, &["wm", "density", &arg]).await {
                Ok(()) => {
                    let msg = match density {
                        Some(dpi) => format!("设备屏幕 DPI 已设为 {dpi}"),
                        None => "设备屏幕 DPI 已恢复默认".to_owned(),
                    };
                    emit(&events, &context, Event::Status(msg)).await;
                    let _ = tx.send(InternalMsg::ReloadOverviewAndMirror {
                        epoch,
                        restart_mirror: false,
                    });
                }
                Err(detail) => emit(&events, &context, Event::Error(detail)).await,
            }
        });
    }

    pub(super) fn spawn_capture_screenshot(&mut self) {
        let Some(target) = self.require_online() else {
            return;
        };
        let transport = Arc::clone(&self.transport);
        let events = self.events.clone();
        let context = self.context.clone();
        if winadb_ios::is_ios_serial(target.serial.as_str()) {
            let serial = target.serial.as_str().to_owned();
            tokio::spawn(async move {
                match winadb_ios::capture_ios_screenshot(Some(&serial)).await {
                    Ok(png) => match decode_png(&png) {
                        Ok((width, height, rgba)) => {
                            emit(
                                &events,
                                &context,
                                Event::Screenshot {
                                    width,
                                    height,
                                    rgba,
                                },
                            )
                            .await;
                        }
                        Err(detail) => emit(&events, &context, Event::Error(detail)).await,
                    },
                    Err(error) => emit(&events, &context, Event::Error(error)).await,
                }
            });
            return;
        }
        tokio::spawn(async move {
            match transport.capture_screenshot(&target.serial).await {
                Ok(png) => match decode_png(&png) {
                    Ok((width, height, rgba)) => {
                        emit(
                            &events,
                            &context,
                            Event::Screenshot {
                                width,
                                height,
                                rgba,
                            },
                        )
                        .await;
                    }
                    Err(detail) => emit(&events, &context, Event::Error(detail)).await,
                },
                Err(error) => emit(&events, &context, Event::Error(format_error(&error))).await,
            }
        });
    }

    pub(super) fn spawn_initial_queries(&self, serial: DeviceSerial, epoch: u64) {
        if let Ok(path) = RemotePath::new(DEFAULT_REMOTE_DIR) {
            let transport = Arc::clone(&self.transport);
            let events = self.events.clone();
            let context = self.context.clone();
            let epoch_ref = Arc::clone(&self.selection_epoch);
            let serial = serial.clone();
            tokio::spawn(async move {
                match transport.list_directory(&serial, &path).await {
                    Ok(entries) if epoch_ref.load(Ordering::SeqCst) == epoch => {
                        emit(&events, &context, Event::Directory { path, entries }).await;
                    }
                    Err(error) if epoch_ref.load(Ordering::SeqCst) == epoch => {
                        emit(&events, &context, Event::Error(format_error(&error))).await;
                    }
                    _ => {}
                }
            });
        }
        {
            let transport = Arc::clone(&self.transport);
            let events = self.events.clone();
            let context = self.context.clone();
            let epoch_ref = Arc::clone(&self.selection_epoch);
            let serial = serial.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(900)).await;
                if epoch_ref.load(Ordering::SeqCst) != epoch {
                    return;
                }
                match transport.list_applications(&serial).await {
                    Ok(apps) if epoch_ref.load(Ordering::SeqCst) == epoch => {
                        emit(&events, &context, Event::Apps(apps)).await;
                    }
                    Err(error) if epoch_ref.load(Ordering::SeqCst) == epoch => {
                        emit(&events, &context, Event::Error(format_error(&error))).await;
                    }
                    _ => {}
                }
            });
        }
        {
            let transport = Arc::clone(&self.transport);
            let events = self.events.clone();
            let context = self.context.clone();
            let epoch_ref = Arc::clone(&self.selection_epoch);
            let flag = Arc::clone(&self.overview_in_flight);
            flag.store(true, Ordering::SeqCst);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(1100)).await;
                if epoch_ref.load(Ordering::SeqCst) != epoch {
                    flag.store(false, Ordering::SeqCst);
                    return;
                }
                let result = transport.device_overview(&serial).await;
                if epoch_ref.load(Ordering::SeqCst) == epoch {
                    flag.store(false, Ordering::SeqCst);
                    match result {
                        Ok(overview) => {
                            emit(&events, &context, Event::Overview(Box::new(overview))).await;
                        }
                        Err(error) => {
                            emit(&events, &context, Event::Error(format_error(&error))).await;
                        }
                    }
                }
            });
        }
    }
}

fn decode_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let image = image::load_from_memory(bytes).map_err(|error| error.to_string())?;
    let rgba = image.to_rgba8();
    Ok((rgba.width(), rgba.height(), rgba.into_raw()))
}
