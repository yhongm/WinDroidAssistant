use std::{ffi::OsString, future::Future, path::PathBuf, process::Stdio, time::Duration};

use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, Command},
    sync::mpsc,
    task::JoinHandle,
    time::timeout,
};
use tokio_util::sync::CancellationToken;
use winadb_domain::{BridgeError, DeviceSerial, ErrorCode, ShellSize};

use crate::process::configure_command;

const BUF_LEN: usize = 4096;
const CHANNEL_CAP: usize = 128;
const MAX_COALESCED: usize = 16;
const CLOSE_GRACE: Duration = Duration::from_millis(750);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShellStream {
    Stdout,
    Stderr,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShellOutputChunk {
    pub stream: ShellStream,
    pub bytes: Vec<u8>,
}

pub struct ShellSessionHandle {
    tx: mpsc::Sender<Vec<u8>>,
    rx: mpsc::Receiver<ShellOutputChunk>,
    stop: CancellationToken,
    task: Option<JoinHandle<Result<Option<i32>, BridgeError>>>,
}

impl ShellSessionHandle {
    pub fn from_handler<F, Fut>(handler: F) -> Self
    where
        F: FnOnce(
                mpsc::Receiver<Vec<u8>>,
                mpsc::Sender<ShellOutputChunk>,
                CancellationToken,
            ) -> Fut
            + Send
            + 'static,
        Fut: Future<Output = Result<Option<i32>, BridgeError>> + Send + 'static,
    {
        let (tx, in_rx) = mpsc::channel(CHANNEL_CAP);
        let (out_tx, rx) = mpsc::channel(CHANNEL_CAP);
        let stop = CancellationToken::new();
        let task = tokio::spawn(handler(in_rx, out_tx, stop.clone()));
        Self {
            tx,
            rx,
            stop,
            task: Some(task),
        }
    }

    pub fn input(&self) -> mpsc::Sender<Vec<u8>> {
        self.tx.clone()
    }

    pub fn output_mut(&mut self) -> &mut mpsc::Receiver<ShellOutputChunk> {
        &mut self.rx
    }

    pub async fn close(mut self) -> Result<Option<i32>, BridgeError> {
        self.stop.cancel();
        let handle = self.task.take().ok_or_else(|| {
            BridgeError::new(ErrorCode::Internal, "shell.already_closed", "already closed")
        })?;
        handle.await.map_err(|e| {
            BridgeError::new(ErrorCode::Internal, "runtime.task_failed", e.to_string())
        })?
    }
}

impl Drop for ShellSessionHandle {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(handle) = self.task.take() {
            handle.abort();
        }
    }
}

pub(crate) fn shell_arguments(serial: &DeviceSerial, size: ShellSize) -> Vec<OsString> {
    let init = format!(
        "stty rows {} cols {} >/dev/null 2>&1; exec /system/bin/sh",
        size.rows(),
        size.columns()
    );
    vec![
        OsString::from("-s"),
        OsString::from(serial.as_str()),
        OsString::from("shell"),
        OsString::from("-tt"),
        OsString::from("sh"),
        OsString::from("-c"),
        OsString::from(init),
    ]
}

pub(crate) fn start_shell(
    executable: PathBuf,
    serial: &DeviceSerial,
    size: ShellSize,
) -> Result<ShellSessionHandle, BridgeError> {
    let mut cmd = Command::new(executable);
    cmd.args(shell_arguments(serial, size))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_command(&mut cmd);

    let mut child = cmd.spawn().map_err(|e| {
        BridgeError::new(ErrorCode::AdbFailed, "shell.spawn_failed", e.to_string())
    })?;
    let stdin = require_pipe(child.stdin.take(), "stdin")?;
    let stdout = require_pipe(child.stdout.take(), "stdout")?;
    let stderr = require_pipe(child.stderr.take(), "stderr")?;

    Ok(ShellSessionHandle::from_handler(
        move |in_rx, out_tx, stop| run_pty_loop(child, stdin, in_rx, out_tx, stdout, stderr, stop),
    ))
}

fn require_pipe<T>(pipe: Option<T>, label: &str) -> Result<T, BridgeError> {
    pipe.ok_or_else(|| {
        BridgeError::new(
            ErrorCode::Internal,
            "shell.pipe_missing",
            format!("missing {label}"),
        )
    })
}

async fn run_pty_loop<O, E>(
    mut child: Child,
    mut stdin: ChildStdin,
    mut in_rx: mpsc::Receiver<Vec<u8>>,
    out_tx: mpsc::Sender<ShellOutputChunk>,
    stdout: O,
    stderr: E,
    stop: CancellationToken,
) -> Result<Option<i32>, BridgeError>
where
    O: AsyncRead + Unpin + Send + 'static,
    E: AsyncRead + Unpin + Send + 'static,
{
    let out_task = tokio::spawn(forward_output(
        stdout,
        ShellStream::Stdout,
        out_tx.clone(),
        stop.child_token(),
    ));
    let err_task = tokio::spawn(forward_output(
        stderr,
        ShellStream::Stderr,
        out_tx,
        stop.child_token(),
    ));

    let exit = loop {
        tokio::select! {
            () = stop.cancelled() => break None,
            msg = in_rx.recv() => {
                let Some(first) = msg else { break None };
                let batch = coalesce_input(first, &mut in_rx);
                if let Err(e) = stdin.write_all(&batch).await {
                    stop.cancel();
                    let _ = finish_reader(out_task).await;
                    let _ = finish_reader(err_task).await;
                    return Err(BridgeError::new(
                        ErrorCode::AdbFailed,
                        "shell.write_failed",
                        e.to_string(),
                    ));
                }
            }
            res = child.wait() => {
                stop.cancel();
                finish_reader(out_task).await?;
                finish_reader(err_task).await?;
                return res
                    .map(|s| s.code())
                    .map_err(|e| BridgeError::new(ErrorCode::AdbFailed, "shell.wait_failed", e.to_string()));
            }
        }
    };

    drop(stdin);
    let _ = timeout(CLOSE_GRACE, child.wait()).await;
    let _ = finish_reader(out_task).await;
    let _ = finish_reader(err_task).await;
    Ok(exit)
}

fn coalesce_input(mut buf: Vec<u8>, rx: &mut mpsc::Receiver<Vec<u8>>) -> Vec<u8> {
    for _ in 1..MAX_COALESCED {
        match rx.try_recv() {
            Ok(more) => buf.extend_from_slice(&more),
            Err(_) => break,
        }
    }
    buf
}

pub(crate) async fn forward_output<R>(
    mut reader: R,
    stream: ShellStream,
    tx: mpsc::Sender<ShellOutputChunk>,
    stop: CancellationToken,
) -> Result<(), BridgeError>
where
    R: AsyncRead + Unpin,
{
    let mut scratch = vec![0u8; BUF_LEN];
    loop {
        let n = tokio::select! {
            () = stop.cancelled() => break,
            res = reader.read(&mut scratch) => res.map_err(|e| {
                BridgeError::new(ErrorCode::AdbFailed, "shell.read_failed", e.to_string())
            })?,
        };
        if n == 0 {
            break;
        }
        if tx
            .send(ShellOutputChunk {
                stream,
                bytes: scratch[..n].to_vec(),
            })
            .await
            .is_err()
        {
            break;
        }
    }
    Ok(())
}

pub(crate) async fn finish_reader(
    handle: JoinHandle<Result<(), BridgeError>>,
) -> Result<(), BridgeError> {
    match timeout(CLOSE_GRACE, handle).await {
        Ok(joined) => joined.map_err(|e| {
            BridgeError::new(ErrorCode::Internal, "runtime.task_failed", e.to_string())
        })?,
        Err(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_queued_chunks_up_to_limit() {
        let (tx, mut rx) = mpsc::channel(32);
        for i in 0..20u8 {
            tx.try_send(vec![i]).expect("send");
        }
        let first = rx.try_recv().expect("first");
        let batch = coalesce_input(first, &mut rx);
        assert_eq!(batch.len(), MAX_COALESCED);
        assert_eq!(batch[0], 0);
        assert_eq!(batch[15], 15);
    }

    #[test]
    fn formats_pty_shell_argv() {
        let serial = DeviceSerial::new("emu-1").expect("serial");
        let args = shell_arguments(&serial, ShellSize::new(80, 24).expect("size"));
        assert_eq!(args[0], "-s");
        assert_eq!(args[1], "emu-1");
        assert_eq!(args[2], "shell");
    }
}
