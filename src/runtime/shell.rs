use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use eframe::egui;
use tokio::sync::mpsc;
use winadb_adb::{AdbTransport, ShellSessionHandle};
use winadb_domain::{DeviceSerial, ShellSize};

use super::{Backend, Event, InternalMsg, emit, format_error};

impl Backend {
    pub(super) fn spawn_start_shell(&mut self, pending_line: Option<String>) {
        let Some(target) = self.require_online() else {
            return;
        };
        self.stop_shell_nonblocking();
        let size = match ShellSize::new(120, 32) {
            Ok(size) => size,
            Err(error) => {
                self.emit_now(Event::Error(format_error(&error)));
                return;
            }
        };
        let epoch = self.selection_epoch.load(Ordering::SeqCst);
        let transport = Arc::clone(&self.transport);
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let result = transport.start_shell(&target.serial, size).await;
            let _ = tx.send(InternalMsg::ShellStarted {
                epoch,
                result,
                pending_line,
            });
        });
    }

    pub(super) fn shell_line(&mut self, line: String) {
        let Some(handle) = &self.shell else {
            self.spawn_start_shell(Some(line));
            return;
        };
        send_line_to_shell(handle, line, self.events.clone(), self.context.clone());
    }

    pub(super) fn stop_shell_nonblocking(&mut self) {
        if let Some(handle) = self.shell.take() {
            tokio::spawn(async move {
                let _ = handle.close().await;
            });
        }
    }
}

pub(super) fn send_line_to_shell(
    handle: &ShellSessionHandle,
    line: String,
    events: mpsc::Sender<Event>,
    context: egui::Context,
) {
    let input = handle.input().clone();
    tokio::spawn(async move {
        let mut payload = line.into_bytes();
        if !payload.ends_with(b"\n") {
            payload.push(b'\n');
        }
        if input.send(payload).await.is_err() {
            emit(&events, &context, Event::Error("终端已断开".to_owned())).await;
        }
    });
}

pub(super) fn pump_shell_output(
    handle: &mut ShellSessionHandle,
    events: mpsc::Sender<Event>,
    context: egui::Context,
    logcat: bool,
) {
    let mut output = std::mem::replace(handle.output_mut(), mpsc::channel(1).1);
    tokio::spawn(async move {
        while let Some(chunk) = output.recv().await {
            let text = String::from_utf8_lossy(&chunk.bytes).into_owned();
            let event = if logcat {
                Event::Logcat(text)
            } else {
                Event::ShellOutput(text)
            };
            emit(&events, &context, event).await;
        }
    });
}

pub(super) async fn run_adb_shell(
    adb: &std::path::Path,
    serial: &DeviceSerial,
    shell_args: &[&str],
) -> Result<(), String> {
    let mut cmd = tokio::process::Command::new(adb);
    cmd.args(["-s", serial.as_str(), "shell"]).args(shell_args);
    hide_console_window(&mut cmd);
    let output = tokio::time::timeout(Duration::from_secs(10), cmd.output())
        .await
        .map_err(|_| "执行设备命令超时".to_owned())?
        .map_err(|err| format!("无法调用 adb: {err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Err(if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("命令退出码 {:?}", output.status.code())
        })
    }
}

#[cfg(windows)]
fn hide_console_window(command: &mut tokio::process::Command) {
    // CREATE_NO_WINDOW：避免调用 adb 时弹出控制台窗口。
    command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn hide_console_window(_command: &mut tokio::process::Command) {}
