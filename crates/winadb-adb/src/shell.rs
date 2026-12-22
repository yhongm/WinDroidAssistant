use std::{ffi::OsString, future::Future, path::PathBuf, process::Stdio, time::Duration};

use crate::process::configure_command;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, Command},
    sync::mpsc,
    task::JoinHandle,
    time::timeout,
};
use tokio_util::sync::CancellationToken;
use winadb_domain::{BridgeError, DeviceSerial, ErrorCode, ShellSize};

const READ_WINDOW: usize = 4096;
const MAILBOX: usize = 128;
const INPUT_BURST: usize = 16;
const SHUTDOWN_WAIT: Duration = Duration::from_millis(750);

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
    input: mpsc::Sender<Vec<u8>>,
    output: mpsc::Receiver<ShellOutputChunk>,
    cancellation: CancellationToken,
    completion: Option<JoinHandle<Result<Option<i32>, BridgeError>>>,
}

impl ShellSessionHandle {
    /// Channel-backed session for transports that do not own a child process.
    /// The handler receives input, emits output chunks, and stops when
    /// [`Self::close`] cancels the token.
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
        let (input, inbound) = mpsc::channel(MAILBOX);
        let (outbound, output) = mpsc::channel(MAILBOX);
        let cancellation = CancellationToken::new();
        let completion = tokio::spawn(handler(inbound, outbound, cancellation.clone()));
        Self {
            input,
            output,
            cancellation,
            completion: Some(completion),
        }
    }

    pub fn input(&self) -> mpsc::Sender<Vec<u8>> {
        self.input.clone()
    }

    pub fn output_mut(&mut self) -> &mut mpsc::Receiver<ShellOutputChunk> {
        &mut self.output
    }

    pub async fn close(mut self) -> Result<Option<i32>, BridgeError> {
        self.cancellation.cancel();
        let completion = self.completion.take().ok_or_else(|| {
            BridgeError::new(
                ErrorCode::Internal,
                "shell.already_closed",
                "shell is already closed",
            )
        })?;
        completion.await.map_err(|error| {
            BridgeError::new(
                ErrorCode::Internal,
                "runtime.task_failed",
                error.to_string(),
            )
        })?
    }
}

impl Drop for ShellSessionHandle {
    fn drop(&mut self) {
        self.cancellation.cancel();
        if let Some(completion) = self.completion.take() {
            completion.abort();
        }
    }
}

pub(crate) fn shell_arguments(serial: &DeviceSerial, size: ShellSize) -> Vec<OsString> {
    let boot = format!(
        "stty rows {} cols {} >/dev/null 2>&1; exec /system/bin/sh",
        size.rows(),
        size.columns()
    );
    [
        "-s",
        serial.as_str(),
        "shell",
        "-tt",
        "sh",
        "-c",
        boot.as_str(),
    ]
    .into_iter()
    .map(OsString::from)
    .collect()
}

pub(crate) fn start_shell(
    executable: PathBuf,
    serial: &DeviceSerial,
    size: ShellSize,
) -> Result<ShellSessionHandle, BridgeError> {
    let mut command = Command::new(executable);
    command
        .args(shell_arguments(serial, size))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_command(&mut command);
    let mut child = command.spawn().map_err(|error| {
        BridgeError::new(
            ErrorCode::AdbFailed,
            "shell.spawn_failed",
            error.to_string(),
        )
    })?;

    let stdin = take_stdio(child.stdin.take(), "stdin")?;
    let stdout = take_stdio(child.stdout.take(), "stdout")?;
    let stderr = take_stdio(child.stderr.take(), "stderr")?;
    Ok(ShellSessionHandle::from_handler(
        move |input, output, cancellation| async move {
            InteractiveShell {
                child,
                stdin,
                input,
                output,
                stdout,
                stderr,
                cancellation,
            }
            .drive()
            .await
        },
    ))
}

fn take_stdio<T>(pipe: Option<T>, name: &str) -> Result<T, BridgeError> {
    pipe.ok_or_else(|| {
        BridgeError::new(
            ErrorCode::Internal,
            "shell.pipe_missing",
            format!("{name} pipe missing"),
        )
    })
}

struct InteractiveShell<Out, Err> {
    child: Child,
    stdin: ChildStdin,
    input: mpsc::Receiver<Vec<u8>>,
    output: mpsc::Sender<ShellOutputChunk>,
    stdout: Out,
    stderr: Err,
    cancellation: CancellationToken,
}

impl<Out, Err> InteractiveShell<Out, Err>
where
    Out: AsyncRead + Unpin + Send + 'static,
    Err: AsyncRead + Unpin + Send + 'static,
{
    async fn drive(mut self) -> Result<Option<i32>, BridgeError> {
        let stdout_job = tokio::spawn(forward_output(
            self.stdout,
            ShellStream::Stdout,
            self.output.clone(),
            self.cancellation.child_token(),
        ));
        let stderr_job = tokio::spawn(forward_output(
            self.stderr,
            ShellStream::Stderr,
            self.output,
            self.cancellation.child_token(),
        ));

        loop {
            tokio::select! {
                () = self.cancellation.cancelled() => break,
                inbound = self.input.recv() => {
                    let Some(first) = inbound else { break };
                    let payload = drain_burst(first, &mut self.input);
                    self.stdin.write_all(&payload).await.map_err(|error| {
                        BridgeError::new(
                            ErrorCode::AdbFailed,
                            "shell.write_failed",
                            error.to_string(),
                        )
                    })?;
                }
                status = self.child.wait() => {
                    self.cancellation.cancel();
                    finish_reader(stdout_job).await?;
                    finish_reader(stderr_job).await?;
                    return status
                        .map(|status| status.code())
                        .map_err(|error| {
                            BridgeError::new(
                                ErrorCode::AdbFailed,
                                "shell.wait_failed",
                                error.to_string(),
                            )
                        });
                }
            }
        }

        drop(self.stdin);
        let status = match timeout(SHUTDOWN_WAIT, self.child.wait()).await {
            Ok(result) => result.map_err(|error| {
                BridgeError::new(ErrorCode::AdbFailed, "shell.wait_failed", error.to_string())
            })?,
            Err(_) => {
                self.child.start_kill().map_err(|error| {
                    BridgeError::new(ErrorCode::AdbFailed, "shell.kill_failed", error.to_string())
                })?;
                timeout(SHUTDOWN_WAIT, self.child.wait())
                    .await
                    .map_err(|_| {
                        BridgeError::new(
                            ErrorCode::TimedOut,
                            "shell.close_timed_out",
                            "shell did not exit",
                        )
                    })?
                    .map_err(|error| {
                        BridgeError::new(
                            ErrorCode::AdbFailed,
                            "shell.wait_failed",
                            error.to_string(),
                        )
                    })?
            }
        };
        self.cancellation.cancel();
        finish_reader(stdout_job).await?;
        finish_reader(stderr_job).await?;
        Ok(status.code())
    }
}

fn drain_burst(mut first: Vec<u8>, input: &mut mpsc::Receiver<Vec<u8>>) -> Vec<u8> {
    for _ in 1..INPUT_BURST {
        match input.try_recv() {
            Ok(next) => first.extend_from_slice(&next),
            Err(_) => break,
        }
    }
    first
}

pub(crate) async fn forward_output<R>(
    reader: R,
    stream: ShellStream,
    sender: mpsc::Sender<ShellOutputChunk>,
    cancellation: CancellationToken,
) -> Result<(), BridgeError>
where
    R: AsyncRead + Unpin,
{
    let mut reader = reader;
    let mut window = [0_u8; READ_WINDOW];
    loop {
        let n = tokio::select! {
            () = cancellation.cancelled() => return Ok(()),
            result = reader.read(&mut window) => result.map_err(|error| {
                BridgeError::new(ErrorCode::AdbFailed, "shell.read_failed", error.to_string())
            })?,
        };
        if n == 0 {
            return Ok(());
        }
        let chunk = ShellOutputChunk {
            stream,
            bytes: window[..n].to_vec(),
        };
        tokio::select! {
            () = cancellation.cancelled() => return Ok(()),
            result = sender.send(chunk) => {
                if result.is_err() {
                    return Ok(());
                }
            }
        }
    }
}

pub(crate) async fn finish_reader(
    task: JoinHandle<Result<(), BridgeError>>,
) -> Result<(), BridgeError> {
    match timeout(SHUTDOWN_WAIT, task).await {
        Ok(result) => result.map_err(|error| {
            BridgeError::new(
                ErrorCode::Internal,
                "runtime.task_failed",
                error.to_string(),
            )
        })?,
        Err(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_argv_sets_pty_size_then_execs_sh() {
        let serial = DeviceSerial::new("emulator-5554").expect("valid serial");
        let size = ShellSize::new(100, 40).expect("valid terminal size");
        assert_eq!(
            shell_arguments(&serial, size),
            [
                "-s",
                "emulator-5554",
                "shell",
                "-tt",
                "sh",
                "-c",
                "stty rows 40 cols 100 >/dev/null 2>&1; exec /system/bin/sh",
            ]
            .into_iter()
            .map(OsString::from)
            .collect::<Vec<_>>()
        );
    }

    #[test]
    fn burst_keeps_order_and_stops_at_the_limit() {
        let (sender, mut receiver) = mpsc::channel(20);
        for byte in 0_u8..20 {
            sender.try_send(vec![byte]).expect("queue has capacity");
        }
        let first = receiver.try_recv().expect("first input chunk");
        let burst = u8::try_from(INPUT_BURST).expect("burst fits in a byte");
        assert_eq!(
            drain_burst(first, &mut receiver),
            (0_u8..burst).collect::<Vec<_>>()
        );
        assert_eq!(receiver.try_recv().expect("later chunk remains"), vec![16]);
    }

    #[tokio::test]
    async fn handler_session_roundtrip_without_a_device() {
        let mut handle =
            ShellSessionHandle::from_handler(|mut input, output, cancellation| async move {
                loop {
                    tokio::select! {
                        () = cancellation.cancelled() => return Ok(Some(0)),
                        chunk = input.recv() => {
                            let Some(bytes) = chunk else { return Ok(Some(0)); };
                            let _ = output
                                .send(ShellOutputChunk {
                                    stream: ShellStream::Stdout,
                                    bytes,
                                })
                                .await;
                        }
                    }
                }
            });
        handle
            .input()
            .send(b"ping".to_vec())
            .await
            .expect("session accepts input");
        let chunk = handle.output_mut().recv().await.expect("echoed chunk");
        assert_eq!(chunk.stream, ShellStream::Stdout);
        assert_eq!(chunk.bytes, b"ping");
        assert_eq!(handle.close().await.expect("closed"), Some(0));
    }
}
