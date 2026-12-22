//! 启动 scrcpy 3.3.4：推送 jar、转发一条本地端口、按连接顺序接上视频/音频/控制通道。
//!
//! `tunnel_forward=true` 时服务端只绑一个抽象套接字 `scrcpy_<scid>`，按 video → audio → control
//! 依次 accept。客户端必须先读到视频通道的 dummy byte，再连其余通道，最后才读 codec 元数据；
//! 否则服务端会停在 accept，客户端会一直等元数据。

use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::process::Command;
use winadb_domain::{BridgeError, DeviceSerial, ErrorCode};

use crate::ScrcpySessionPlan;
use crate::audio::{self, AudioMetadata};
use crate::protocol::CodecMetadata;
use crate::server::{
    SCRCPY_VERSION, SERVER_JAR, SERVER_REMOTE_PATH, abstract_socket_name, server_arguments,
};

/// 远端缓存 jar，长度匹配时跳过重复 push，无线切设备更快。
pub const CACHED_REMOTE_JAR: &str = "/data/local/tmp/winadb-scrcpy-3.3.4.jar";
/// OpenH264 只稳妥解 Constrained Baseline；骁龙机默认 High Profile 会卡住。
pub const BASELINE_CODEC_OPTION: &str = "video_codec_options=profile=1";

const CONNECT_ATTEMPTS: u32 = 40;
const CONNECT_PAUSE: Duration = Duration::from_millis(150);

pub fn video_socket_name(scid: u32) -> String {
    abstract_socket_name(scid)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Channel {
    Video,
    Audio,
    Control,
}

/// 服务端 accept 顺序就是通道顺序，禁用的通道直接跳过。
pub fn channel_slots(plan: &ScrcpySessionPlan) -> Vec<Channel> {
    let mut slots = Vec::with_capacity(3);
    slots.push(Channel::Video);
    if plan.enable_audio {
        slots.push(Channel::Audio);
    }
    if plan.enable_control {
        slots.push(Channel::Control);
    }
    slots
}

#[derive(Debug)]
pub struct LaunchedSession {
    pub video: TcpStream,
    pub audio: Option<TcpStream>,
    pub control: Option<TcpStream>,
    pub forwarded_port: u16,
    pub video_metadata: CodecMetadata,
    pub audio_metadata: Option<AudioMetadata>,
    pub server_version: String,
}

pub async fn launch(adb: &Path, plan: &ScrcpySessionPlan) -> Result<LaunchedSession, BridgeError> {
    let scid = fresh_scid();
    let port = pick_free_port()?;
    push_jar(adb, &plan.device, scid, SERVER_REMOTE_PATH).await?;
    open_forwarded_session(
        adb,
        plan,
        scid,
        port,
        SERVER_REMOTE_PATH,
        server_arguments(scid, plan),
    )
    .await
}

/// 会话 id 只取低 31 位。同一时刻并发启动极少，端口转发按次分配。
pub fn fresh_scid() -> u32 {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|delta| delta.as_nanos())
        .unwrap_or(1);
    let mixed = stamp ^ (u128::from(std::process::id()) << 17);
    (mixed as u32) & 0x7FFF_FFFF
}

fn push_arguments(local: &str, serial: &str, remote: &str) -> Vec<String> {
    vec![
        "-s".to_owned(),
        serial.to_owned(),
        "push".to_owned(),
        local.to_owned(),
        remote.to_owned(),
    ]
}

async fn push_jar(
    adb: &Path,
    serial: &DeviceSerial,
    scid: u32,
    remote: &str,
) -> Result<(), BridgeError> {
    let local =
        std::env::temp_dir().join(format!("winadb-scrcpy-{}-{scid}.jar", std::process::id()));
    std::fs::write(&local, SERVER_JAR)
        .map_err(|error| adb_io_error("scrcpy.launch.write_jar", &error))?;
    let local_text = local.to_string_lossy().into_owned();
    let arguments = push_arguments(&local_text, serial.as_str(), remote);
    let borrowed = arguments.iter().map(String::as_str).collect::<Vec<_>>();
    let result = run_adb(adb, &borrowed).await;
    let _ = std::fs::remove_file(&local);
    result.map(|_| ())
}

async fn adb_forward(
    adb: &Path,
    serial: &DeviceSerial,
    port: u16,
    socket: &str,
) -> Result<(), BridgeError> {
    let local = format!("tcp:{port}");
    let remote = format!("localabstract:{socket}");
    run_adb(adb, &["-s", serial.as_str(), "forward", &local, &remote])
        .await
        .map(|_| ())
}

fn spawn_server(
    adb: &Path,
    serial: &DeviceSerial,
    remote_jar: &str,
    args: &[String],
) -> Result<(), BridgeError> {
    let command = app_process_command(remote_jar, args);
    let mut cmd = Command::new(adb);
    cmd.args(["-s", serial.as_str(), "shell"])
        .arg(&command)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    hide_console_window(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|error| adb_io_error("scrcpy.launch.spawn_app_process", &error))?;
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    Ok(())
}

fn shell_quote(arg: &str) -> String {
    if arg.bytes().any(|byte| byte.is_ascii_whitespace()) {
        format!("'{}'", arg.replace('\'', "'\\''"))
    } else {
        arg.to_owned()
    }
}

/// 组装 `adb shell` 启动 scrcpy server 的整段命令。
pub fn app_process_command(remote_jar: &str, args: &[String]) -> String {
    let mut command = format!("CLASSPATH={remote_jar} app_process / com.genymobile.scrcpy.Server");
    for arg in args {
        command.push(' ');
        command.push_str(&shell_quote(arg));
    }
    command
}

/// `wc -c` 输出里取出远端 jar 字节数。
pub fn parse_remote_jar_size(output: &str) -> Option<usize> {
    output
        .split(|ch: char| !ch.is_ascii_digit())
        .find(|part| !part.is_empty())?
        .parse()
        .ok()
}

/// 远端缓存是否已经是当前内置 jar。
pub fn jar_cache_matches(output: &str) -> bool {
    parse_remote_jar_size(output) == Some(SERVER_JAR.len())
}

/// WinADB 会话参数：固定走缓存路径，并按需附加 Baseline profile。
pub fn winadb_server_arguments(
    scid: u32,
    plan: &ScrcpySessionPlan,
    force_baseline_profile: bool,
) -> Vec<String> {
    let mut effective = plan.clone();
    effective.cleanup = false;
    let mut args = server_arguments(scid, &effective);
    if force_baseline_profile {
        args.push(BASELINE_CODEC_OPTION.to_owned());
    }
    args
}

#[cfg(test)]
fn cached_push_arguments(local: &str, serial: &str) -> Vec<String> {
    push_arguments(local, serial, CACHED_REMOTE_JAR)
}

/// 面向 OpenH264 与无线 ADB 的启动：先复用远端 jar，再优先 Baseline，失败则无参回退。
pub async fn launch_cached_baseline(
    adb: &Path,
    plan: &ScrcpySessionPlan,
) -> Result<LaunchedSession, BridgeError> {
    ensure_cached_jar(adb, &plan.device).await?;
    match try_cached_launch(adb, plan, true).await {
        Ok(session) => Ok(session),
        Err(first) => try_cached_launch(adb, plan, false).await.map_err(|_| first),
    }
}

async fn try_cached_launch(
    adb: &Path,
    plan: &ScrcpySessionPlan,
    force_baseline_profile: bool,
) -> Result<LaunchedSession, BridgeError> {
    let scid = fresh_scid();
    let port = pick_free_port()?;
    let args = winadb_server_arguments(scid, plan, force_baseline_profile);
    open_forwarded_session(adb, plan, scid, port, CACHED_REMOTE_JAR, args).await
}

async fn open_forwarded_session(
    adb: &Path,
    plan: &ScrcpySessionPlan,
    scid: u32,
    port: u16,
    remote_jar: &str,
    args: Vec<String>,
) -> Result<LaunchedSession, BridgeError> {
    adb_forward(adb, &plan.device, port, &video_socket_name(scid)).await?;
    if let Err(error) = spawn_server(adb, &plan.device, remote_jar, &args) {
        let _ = remove_forward(adb, &plan.device, port).await;
        return Err(error);
    }
    match connect_launched_channels(port, plan).await {
        Ok(session) => Ok(session),
        Err(error) => {
            let _ = remove_forward(adb, &plan.device, port).await;
            Err(error)
        }
    }
}

async fn connect_launched_channels(
    port: u16,
    plan: &ScrcpySessionPlan,
) -> Result<LaunchedSession, BridgeError> {
    let mut video = connect_video_with_retry(port).await?;
    let mut audio = None;
    let mut control = None;
    for channel in channel_slots(plan).into_iter().skip(1) {
        let stream = connect_with_retry(port).await.map_err(|error| {
            adb_io_error(
                match channel {
                    Channel::Audio => "scrcpy.audio.connect_failed",
                    Channel::Control => "scrcpy.control.connect_failed",
                    Channel::Video => "scrcpy.video.connect_failed",
                },
                &error,
            )
        })?;
        match channel {
            Channel::Video => unreachable!("video slot is connected first"),
            Channel::Audio => audio = Some(stream),
            Channel::Control => control = Some(stream),
        }
    }
    let video_metadata = crate::session::read_codec_metadata(&mut video)
        .await
        .map_err(|error| session_error("scrcpy.video.codec_meta_failed", &error))?;
    Ok(LaunchedSession {
        video,
        audio,
        control,
        forwarded_port: port,
        video_metadata,
        audio_metadata: None,
        server_version: SCRCPY_VERSION.to_owned(),
    })
}

async fn ensure_cached_jar(adb: &Path, serial: &DeviceSerial) -> Result<(), BridgeError> {
    let check = format!("wc -c < {CACHED_REMOTE_JAR} 2>/dev/null");
    if let Ok(output) = run_adb(adb, &["-s", serial.as_str(), "shell", &check]).await
        && jar_cache_matches(&output)
    {
        return Ok(());
    }
    push_jar(adb, serial, fresh_scid(), CACHED_REMOTE_JAR).await
}

async fn remove_forward(
    adb: &Path,
    serial: &DeviceSerial,
    port: u16,
) -> Result<String, BridgeError> {
    let local = format!("tcp:{port}");
    run_adb(adb, &["-s", serial.as_str(), "forward", "--remove", &local]).await
}

async fn run_adb(adb: &Path, args: &[&str]) -> Result<String, BridgeError> {
    let owned = args.iter().map(OsString::from).collect::<Vec<_>>();
    let mut cmd = Command::new(adb);
    cmd.args(&owned)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console_window(&mut cmd);
    let output = cmd
        .output()
        .await
        .map_err(|error| adb_io_error("scrcpy.launch.adb_spawn", &error))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Err(BridgeError::new(
        ErrorCode::AdbFailed,
        "scrcpy.launch.adb_failed",
        if detail.is_empty() {
            format!("adb exited with {:?}", output.status.code())
        } else {
            detail
        },
    ))
}

#[cfg(windows)]
fn hide_console_window(command: &mut Command) {
    // CREATE_NO_WINDOW：避免调用 adb 时弹出控制台窗口。
    command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn hide_console_window(_command: &mut Command) {}

async fn connect_with_retry(port: u16) -> std::io::Result<TcpStream> {
    let addr = format!("127.0.0.1:{port}");
    let mut last_error = None;
    for attempt in 0..CONNECT_ATTEMPTS {
        match TcpStream::connect(&addr).await {
            Ok(stream) => return Ok(stream),
            Err(error) => {
                last_error = Some(error);
                if attempt + 1 < CONNECT_ATTEMPTS {
                    tokio::time::sleep(CONNECT_PAUSE).await;
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| std::io::Error::other("connect retries exhausted")))
}

/// dummy byte 读到之前，失败重试是安全的：服务端还没消费 video accept。
async fn connect_video_with_retry(port: u16) -> Result<TcpStream, BridgeError> {
    let addr = format!("127.0.0.1:{port}");
    let mut last_error = None;
    for attempt in 0..CONNECT_ATTEMPTS {
        let Ok(mut stream) = TcpStream::connect(&addr).await else {
            if attempt + 1 < CONNECT_ATTEMPTS {
                tokio::time::sleep(CONNECT_PAUSE).await;
            }
            continue;
        };
        match crate::session::read_dummy_byte(&mut stream).await {
            Ok(()) => return Ok(stream),
            Err(crate::session::SessionError::Io(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                last_error = Some(error.to_string());
                if attempt + 1 < CONNECT_ATTEMPTS {
                    tokio::time::sleep(CONNECT_PAUSE).await;
                }
            }
            Err(error) => return Err(session_error("scrcpy.video.dummy_byte_failed", &error)),
        }
    }
    Err(BridgeError::new(
        ErrorCode::AdbFailed,
        "scrcpy.video.dummy_byte_failed",
        last_error.unwrap_or_else(|| "connect retries exhausted".to_owned()),
    ))
}

fn pick_free_port() -> Result<u16, BridgeError> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| adb_io_error("scrcpy.launch.port_alloc", &error))?;
    listener
        .local_addr()
        .map(|addr| addr.port())
        .map_err(|error| adb_io_error("scrcpy.launch.port_addr", &error))
}

fn adb_io_error(key: &'static str, error: &std::io::Error) -> BridgeError {
    BridgeError::new(ErrorCode::AdbFailed, key, error.to_string())
}

fn session_error(key: &'static str, error: &crate::session::SessionError) -> BridgeError {
    BridgeError::new(ErrorCode::AdbFailed, key, error.to_string())
}

pub async fn prepare_audio(stream: &mut TcpStream) -> Result<AudioMetadata, BridgeError> {
    audio::read_audio_header(stream).await.map_err(|error| {
        BridgeError::new(
            ErrorCode::AdbFailed,
            "scrcpy.audio.header_failed",
            error.to_string(),
        )
    })
}

pub async fn write_all(socket: &mut TcpStream, buf: &[u8]) -> Result<(), BridgeError> {
    socket
        .write_all(buf)
        .await
        .map_err(|error| adb_io_error("scrcpy.launch.write_failed", &error))?;
    socket
        .flush()
        .await
        .map_err(|error| adb_io_error("scrcpy.launch.flush_failed", &error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use winadb_domain::DeviceSerial;

    #[test]
    fn socket_names_follow_scrcpy_v2_1_convention() {
        assert_eq!(video_socket_name(0x1234_5678), "scrcpy_12345678");
    }

    #[test]
    fn channel_slots_follow_the_upstream_accept_order() {
        let mut plan = ScrcpySessionPlan::new(DeviceSerial::new("emulator-5554").expect("serial"));
        assert_eq!(channel_slots(&plan), vec![Channel::Video]);
        plan.enable_control = true;
        assert_eq!(channel_slots(&plan), vec![Channel::Video, Channel::Control]);
        plan.enable_audio = true;
        assert_eq!(
            channel_slots(&plan),
            vec![Channel::Video, Channel::Audio, Channel::Control]
        );
    }

    #[test]
    fn push_jar_does_not_pass_a_force_flag() {
        let args = push_arguments("/tmp/jar", "device:serial", SERVER_REMOTE_PATH);
        assert_eq!(
            args,
            vec![
                "-s".to_owned(),
                "device:serial".to_owned(),
                "push".to_owned(),
                "/tmp/jar".to_owned(),
                SERVER_REMOTE_PATH.to_owned(),
            ]
        );
        assert!(!args.iter().any(|arg| arg == "-f"));
    }

    #[test]
    fn fresh_scid_is_within_31_bits() {
        let ids = (0..16).map(|_| fresh_scid()).collect::<Vec<_>>();
        assert!(ids.iter().all(|id| *id < 1 << 31));
    }

    #[test]
    fn shell_quote_handles_whitespace() {
        assert_eq!(shell_quote("CLASSPATH=foo bar"), "'CLASSPATH=foo bar'");
        assert_eq!(shell_quote("simple"), "simple");
    }

    #[test]
    fn parses_remote_jar_size_from_wc_output() {
        assert_eq!(parse_remote_jar_size("90980\n"), Some(90_980));
        assert_eq!(
            parse_remote_jar_size("  90980  /data/local/tmp/x.jar"),
            Some(90_980)
        );
        assert_eq!(parse_remote_jar_size(""), None);
        assert_eq!(parse_remote_jar_size("not-a-size"), None);
    }

    #[test]
    fn jar_cache_matches_only_embedded_length() {
        assert!(jar_cache_matches(&format!("{}\n", SERVER_JAR.len())));
        assert!(!jar_cache_matches("1\n"));
        assert!(!jar_cache_matches(""));
    }

    #[test]
    fn winadb_arguments_keep_cache_and_optional_baseline() {
        let plan = ScrcpySessionPlan::new(DeviceSerial::new("emulator-5554").expect("serial"));
        let with_profile = winadb_server_arguments(1, &plan, true);
        assert!(with_profile.contains(&"cleanup=false".to_owned()));
        assert!(with_profile.contains(&BASELINE_CODEC_OPTION.to_owned()));
        let fallback = winadb_server_arguments(1, &plan, false);
        assert!(fallback.contains(&"cleanup=false".to_owned()));
        assert!(
            !fallback
                .iter()
                .any(|arg| arg.starts_with("video_codec_options="))
        );
    }

    #[test]
    fn cached_push_targets_versioned_remote_jar() {
        let args = cached_push_arguments("/tmp/jar", "192.168.3.199:5555");
        assert_eq!(args[4], CACHED_REMOTE_JAR);
        assert!(!args.iter().any(|arg| arg == "-f"));
    }

    #[test]
    fn app_process_command_uses_cached_classpath() {
        let command = app_process_command(
            CACHED_REMOTE_JAR,
            &["3.3.4".to_owned(), BASELINE_CODEC_OPTION.to_owned()],
        );
        assert!(command.starts_with(&format!("CLASSPATH={CACHED_REMOTE_JAR} ")));
        assert!(command.contains("com.genymobile.scrcpy.Server"));
        assert!(command.contains(BASELINE_CODEC_OPTION));
    }
}
