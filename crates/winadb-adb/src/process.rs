use std::{ffi::OsString, path::Path, process::Stdio, time::Duration};

use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    time::sleep,
};
use tokio_util::sync::CancellationToken;
use winadb_domain::{BridgeError, ErrorCode};

#[derive(Debug)]
pub(crate) struct ProcessOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<i32>,
}

#[cfg(windows)]
pub(crate) fn configure_command(command: &mut Command) {
    // CREATE_NO_WINDOW：否则每次 adb 都会闪一个控制台。
    command.creation_flags(0x0800_0000);
}

#[cfg(target_os = "macos")]
pub(crate) fn configure_command(command: &mut Command) {
    command.env("ADB_MDNS_OPENSCREEN", "1");
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn configure_command(_: &mut Command) {}

pub(crate) async fn run_bounded(
    executable: &Path,
    arguments: Vec<OsString>,
    command_timeout: Duration,
    stdout_limit: usize,
    stderr_limit: usize,
) -> Result<ProcessOutput, BridgeError> {
    CommandBudget {
        executable,
        arguments,
        timeout: command_timeout,
        stdout_limit,
        stderr_limit,
        cancellation: CancellationToken::new(),
    }
    .run()
    .await
}

pub(crate) async fn run_bounded_cancellable(
    executable: &Path,
    arguments: Vec<OsString>,
    command_timeout: Duration,
    stdout_limit: usize,
    stderr_limit: usize,
    cancellation: CancellationToken,
) -> Result<ProcessOutput, BridgeError> {
    CommandBudget {
        executable,
        arguments,
        timeout: command_timeout,
        stdout_limit,
        stderr_limit,
        cancellation,
    }
    .run()
    .await
}

struct CommandBudget<'a> {
    executable: &'a Path,
    arguments: Vec<OsString>,
    timeout: Duration,
    stdout_limit: usize,
    stderr_limit: usize,
    cancellation: CancellationToken,
}

impl CommandBudget<'_> {
    async fn run(self) -> Result<ProcessOutput, BridgeError> {
        let mut child = spawn_piped(self.executable, self.arguments)?;
        let stdout = take_pipe(child.stdout.take(), "stdout")?;
        let stderr = take_pipe(child.stderr.take(), "stderr")?;
        drain_until_done(
            &mut child,
            stdout,
            stderr,
            self.timeout,
            self.stdout_limit,
            self.stderr_limit,
            self.cancellation,
        )
        .await
    }
}

async fn drain_until_done<Out, Err>(
    child: &mut Child,
    stdout: Out,
    stderr: Err,
    timeout: Duration,
    stdout_limit: usize,
    stderr_limit: usize,
    cancellation: CancellationToken,
) -> Result<ProcessOutput, BridgeError>
where
    Out: AsyncRead + Unpin,
    Err: AsyncRead + Unpin,
{
    let stdout_read = read_with_cap(stdout, stdout_limit);
    let stderr_read = read_with_cap(stderr, stderr_limit);
    tokio::pin!(stdout_read);
    tokio::pin!(stderr_read);

    let mut stdout_bytes: Option<Vec<u8>> = None;
    let mut stderr_bytes: Option<Vec<u8>> = None;
    let mut exit: Option<std::io::Result<std::process::ExitStatus>> = None;
    let mut first_error: Option<BridgeError> = None;
    let timer = sleep(timeout);
    tokio::pin!(timer);

    loop {
        if exit.is_some() && stdout_bytes.is_some() && stderr_bytes.is_some() {
            if let Some(error) = first_error {
                return Err(error);
            }
            let status = exit
                .take()
                .expect("exit status collected")
                .map_err(|error| {
                    BridgeError::new(ErrorCode::AdbFailed, "adb.wait_failed", error.to_string())
                })?;
            return Ok(ProcessOutput {
                stdout: stdout_bytes.take().unwrap_or_default(),
                stderr: stderr_bytes.take().unwrap_or_default(),
                exit_code: status.code(),
            });
        }

        tokio::select! {
            biased;
            () = cancellation.cancelled(), if first_error.is_none() => {
                first_error = Some(BridgeError::new(
                    ErrorCode::Cancelled,
                    "adb.cancelled",
                    "adb command cancelled",
                ));
                let _ = child.start_kill();
            }
            () = &mut timer, if first_error.is_none() => {
                first_error = Some(BridgeError::new(
                    ErrorCode::TimedOut,
                    "adb.timed_out",
                    "adb command timed out",
                ));
                let _ = child.start_kill();
            }
            status = child.wait(), if exit.is_none() => {
                exit = Some(status);
            }
            result = &mut stdout_read, if stdout_bytes.is_none() => {
                match result {
                    Ok(bytes) => stdout_bytes = Some(bytes),
                    Err(error) => {
                        // 超限后必须立刻停读并杀掉子进程，否则管道写满会把 wait 卡死。
                        if first_error.is_none() {
                            first_error = Some(error);
                            let _ = child.start_kill();
                        }
                        stdout_bytes = Some(Vec::new());
                    }
                }
            }
            result = &mut stderr_read, if stderr_bytes.is_none() => {
                match result {
                    Ok(bytes) => stderr_bytes = Some(bytes),
                    Err(error) => {
                        if first_error.is_none() {
                            first_error = Some(error);
                            let _ = child.start_kill();
                        }
                        stderr_bytes = Some(Vec::new());
                    }
                }
            }
        }
    }
}

fn spawn_piped(executable: &Path, arguments: Vec<OsString>) -> Result<Child, BridgeError> {
    let mut command = Command::new(executable);
    command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_command(&mut command);
    command.spawn().map_err(|error| {
        BridgeError::new(ErrorCode::AdbFailed, "adb.spawn_failed", error.to_string())
    })
}

fn take_pipe<T>(pipe: Option<T>, name: &'static str) -> Result<T, BridgeError> {
    pipe.ok_or_else(|| {
        BridgeError::new(
            ErrorCode::Internal,
            if name == "stdout" {
                "adb.stdout_missing"
            } else {
                "adb.stderr_missing"
            },
            format!("{name} pipe missing"),
        )
    })
}

async fn read_with_cap<R>(reader: R, limit: usize) -> Result<Vec<u8>, BridgeError>
where
    R: AsyncRead + Unpin,
{
    let mut reader = reader;
    let mut collected = Vec::new();
    let mut window = [0_u8; 4096];
    loop {
        let n = reader.read(&mut window).await.map_err(|error| {
            BridgeError::new(ErrorCode::AdbFailed, "adb.read_failed", error.to_string())
        })?;
        if n == 0 {
            return Ok(collected);
        }
        let next = collected.len().saturating_add(n);
        if next > limit {
            return Err(BridgeError::new(
                ErrorCode::OutputLimit,
                "adb.output_limit",
                "adb output exceeded the configured limit",
            ));
        }
        collected.extend_from_slice(&window[..n]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_command() -> (
        std::path::PathBuf,
        Vec<OsString>,
        Vec<OsString>,
        Vec<OsString>,
    ) {
        if cfg!(windows) {
            (
                std::path::PathBuf::from("cmd.exe"),
                vec![OsString::from("/C"), OsString::from("echo bounded-ok")],
                vec![OsString::from("/C"), OsString::from("exit 7")],
                vec![
                    OsString::from("/C"),
                    OsString::from("echo 12345678901234567890"),
                ],
            )
        } else {
            (
                std::path::PathBuf::from("/bin/sh"),
                vec![
                    OsString::from("-c"),
                    OsString::from("printf 'bounded-ok\\n'"),
                ],
                vec![OsString::from("-c"), OsString::from("exit 7")],
                vec![
                    OsString::from("-c"),
                    OsString::from("printf '12345678901234567890'"),
                ],
            )
        }
    }

    #[tokio::test]
    async fn captures_stdout_without_a_device() {
        let (exe, ok, _, _) = fixture_command();
        let output = run_bounded(&exe, ok, Duration::from_secs(5), 4096, 4096)
            .await
            .expect("local command");
        assert_eq!(output.exit_code, Some(0));
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("bounded-ok"), "{text:?}");
    }

    #[tokio::test]
    async fn reports_nonzero_exit_code() {
        let (exe, _, fail, _) = fixture_command();
        let output = run_bounded(&exe, fail, Duration::from_secs(5), 4096, 4096)
            .await
            .expect("local command");
        assert_eq!(output.exit_code, Some(7));
    }

    #[tokio::test]
    async fn rejects_stdout_over_the_cap() {
        let (exe, _, _, bulky) = fixture_command();
        let error = run_bounded(&exe, bulky, Duration::from_secs(5), 4, 4096)
            .await
            .expect_err("must hit cap");
        assert_eq!(error.code, ErrorCode::OutputLimit);
    }

    #[tokio::test]
    async fn cap_reader_keeps_raw_bytes() {
        let payload = [0_u8, 13, 10, 255, 128];
        let bytes = read_with_cap(payload.as_slice(), 16)
            .await
            .expect("in-memory read");
        assert_eq!(bytes, payload);
    }

    #[tokio::test]
    async fn cap_reader_fails_past_limit() {
        let error = read_with_cap([1_u8, 2, 3, 4].as_slice(), 3)
            .await
            .expect_err("must reject");
        assert_eq!(error.code, ErrorCode::OutputLimit);
    }
}
