//! 启动 scrcpy 3.3.4 服务端：缓存推送 jar、建立正向端口转发并按序连接通道。

use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::process::Command;
use winadb_domain::{BridgeError, DeviceSerial, ErrorCode};

use crate::ScrcpySessionPlan;
use crate::protocol::CodecMetadata;
use crate::server::{
    SCRCPY_VERSION, SERVER_JAR, SERVER_REMOTE_PATH, abstract_socket_name, server_arguments,
};

/// 远端复用 jar 路径；长度一致时跳过重复推送。
pub const CACHED_REMOTE_JAR: &str = "/data/local/tmp/winadb-scrcpy-3.3.4.jar";
/// 强制编码器输出 Constrained Baseline 以兼容内置 OpenH264 解码器。
pub const BASELINE_CODEC_OPTION: &str = "video_codec_options=profile=1";

const MAX_CONNECT_TRIES: u32 = 40;
const RETRY_INTERVAL: Duration = Duration::from_millis(150);

#[must_use]
pub fn video_socket_name(scid: u32) -> String {
    abstract_socket_name(scid)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Channel {
    Video,
    Audio,
    Control,
}

/// 返回正向隧道 `accept()` 顺序对应的通道列表。
#[must_use]
pub fn channel_slots(plan: &ScrcpySessionPlan) -> Vec<Channel> {
    let mut order = vec![Channel::Video];
    if plan.enable_audio {
        order.push(Channel::Audio);
    }
    if plan.enable_control {
        order.push(Channel::Control);
    }
    order
}

/// 已完成握手、可直接读取视频帧和发送控制消息的会话句柄。
#[derive(Debug)]
pub struct LaunchedSession {
    pub video: TcpStream,
    pub control: Option<TcpStream>,
    pub forwarded_port: u16,
    pub video_metadata: CodecMetadata,
    pub server_version: String,
}

pub async fn launch(adb: &Path, plan: &ScrcpySessionPlan) -> Result<LaunchedSession, BridgeError> {
    let scid = fresh_scid();
    let port = allocate_loopback_port()?;
    upload_server_jar(adb, &plan.device, scid, SERVER_REMOTE_PATH).await?;
    start_and_connect(
        adb,
        plan,
        scid,
        port,
        SERVER_REMOTE_PATH,
        server_arguments(scid, plan),
    )
    .await
}

/// 优先复用远端缓存 jar，先尝试 Baseline profile，失败后无 profile 回退。
pub async fn launch_cached_baseline(
    adb: &Path,
    plan: &ScrcpySessionPlan,
) -> Result<LaunchedSession, BridgeError> {
    ensure_remote_cache(adb, &plan.device).await?;
    match launch_cached_variant(adb, plan, true).await {
        Ok(session) => Ok(session),
        Err(primary_err) => launch_cached_variant(adb, plan, false)
            .await
            .map_err(|_| primary_err),
    }
}

async fn launch_cached_variant(
    adb: &Path,
    plan: &ScrcpySessionPlan,
    baseline: bool,
) -> Result<LaunchedSession, BridgeError> {
    let scid = fresh_scid();
    let port = allocate_loopback_port()?;
    let args = winadb_server_arguments(scid, plan, baseline);
    start_and_connect(adb, plan, scid, port, CACHED_REMOTE_JAR, args).await
}

/// 生成 31 位正整数会话 ID。
#[must_use]
pub fn fresh_scid() -> u32 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1_u128, |d| d.as_nanos());
    let pid_mix = u128::from(std::process::id()).rotate_left(17);
    ((nanos ^ pid_mix) as u32) & 0x7FFF_FFFF
}

/// 组装 `adb shell` 启动 scrcpy server 的命令字符串。
#[must_use]
pub fn app_process_command(remote_jar: &str, args: &[String]) -> String {
    let mut parts = Vec::with_capacity(args.len() + 4);
    parts.push(format!("CLASSPATH={remote_jar}"));
    parts.push("app_process".to_owned());
    parts.push("/".to_owned());
    parts.push("com.genymobile.scrcpy.Server".to_owned());
    for arg in args {
        parts.push(quote_shell_arg(arg));
    }
    parts.join(" ")
}

fn quote_shell_arg(arg: &str) -> String {
    if arg.bytes().any(|b| b.is_ascii_whitespace()) {
        format!("'{}'", arg.replace('\'', "'\\''"))
    } else {
        arg.to_owned()
    }
}

/// 从 `wc -c` 输出解析远端 jar 字节长度。
#[must_use]
pub fn parse_remote_jar_size(output: &str) -> Option<usize> {
    output
        .split_whitespace()
        .next()
        .filter(|tok| tok.bytes().all(|b| b.is_ascii_digit()))?
        .parse()
        .ok()
}

/// 判断远端缓存 jar 是否与当前内置字节长度一致。
#[must_use]
pub fn jar_cache_matches(output: &str) -> bool {
    parse_remote_jar_size(output) == Some(SERVER_JAR.len())
}

/// 生成缓存模式下使用的服务端参数。
#[must_use]
pub fn winadb_server_arguments(
    scid: u32,
    plan: &ScrcpySessionPlan,
    force_baseline_profile: bool,
) -> Vec<String> {
    let mut adjusted = plan.clone();
    adjusted.cleanup = false;
    let mut args = server_arguments(scid, &adjusted);
    if force_baseline_profile {
        args.push(BASELINE_CODEC_OPTION.to_owned());
    }
    args
}

fn build_push_args(local: &str, serial: &str, remote: &str) -> Vec<String> {
    vec![
        "-s".to_owned(),
        serial.to_owned(),
        "push".to_owned(),
        local.to_owned(),
        remote.to_owned(),
    ]
}

async fn ensure_remote_cache(adb: &Path, serial: &DeviceSerial) -> Result<(), BridgeError> {
    let probe = format!("wc -c < {CACHED_REMOTE_JAR} 2>/dev/null");
    if let Ok(stdout) = exec_adb(adb, &["-s", serial.as_str(), "shell", &probe]).await
        && jar_cache_matches(&stdout)
    {
        return Ok(());
    }
    upload_server_jar(adb, serial, fresh_scid(), CACHED_REMOTE_JAR).await
}

async fn upload_server_jar(
    adb: &Path,
    serial: &DeviceSerial,
    scid: u32,
    remote: &str,
) -> Result<(), BridgeError> {
    let temp_path =
        std::env::temp_dir().join(format!("winadb-scrcpy-{}-{scid}.jar", std::process::id()));
    std::fs::write(&temp_path, SERVER_JAR)
        .map_err(|err| io_bridge_err("scrcpy.launch.write_jar", &err))?;
    let local_str = temp_path.to_string_lossy().into_owned();
    let owned = build_push_args(&local_str, serial.as_str(), remote);
    let borrowed: Vec<&str> = owned.iter().map(String::as_str).collect();
    let push_res = exec_adb(adb, &borrowed).await;
    let _ = std::fs::remove_file(&temp_path);
    push_res.map(|_| ())
}

async fn start_and_connect(
    adb: &Path,
    plan: &ScrcpySessionPlan,
    scid: u32,
    port: u16,
    remote_jar: &str,
    args: Vec<String>,
) -> Result<LaunchedSession, BridgeError> {
    let local_spec = format!("tcp:{port}");
    let remote_spec = format!("localabstract:{}", video_socket_name(scid));
    exec_adb(
        adb,
        &["-s", plan.device.as_str(), "forward", &local_spec, &remote_spec],
    )
    .await?;

    if let Err(err) = spawn_remote_server(adb, &plan.device, remote_jar, &args) {
        let _ = drop_forward(adb, &plan.device, port).await;
        return Err(err);
    }

    match dial_channels(port, plan).await {
        Ok(session) => Ok(session),
        Err(err) => {
            let _ = drop_forward(adb, &plan.device, port).await;
            Err(err)
        }
    }
}

fn spawn_remote_server(
    adb: &Path,
    serial: &DeviceSerial,
    remote_jar: &str,
    args: &[String],
) -> Result<(), BridgeError> {
    let shell_cmd = app_process_command(remote_jar, args);
    let mut cmd = Command::new(adb);
    cmd.args(["-s", serial.as_str(), "shell"])
        .arg(&shell_cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    suppress_console(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|err| io_bridge_err("scrcpy.launch.spawn_app_process", &err))?;
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    Ok(())
}

async fn dial_channels(port: u16, plan: &ScrcpySessionPlan) -> Result<LaunchedSession, BridgeError> {
    let mut video = dial_video_with_probe(port).await?;
    let mut control = None;

    for slot in channel_slots(plan).into_iter().skip(1) {
        let stream = dial_tcp_with_retry(port).await.map_err(|err| {
            let key = match slot {
                Channel::Audio => "scrcpy.audio.connect_failed",
                Channel::Control => "scrcpy.control.connect_failed",
                Channel::Video => "scrcpy.video.connect_failed",
            };
            io_bridge_err(key, &err)
        })?;
        if slot == Channel::Control {
            control = Some(stream);
        }
    }

    let video_metadata = crate::session::read_codec_metadata(&mut video)
        .await
        .map_err(|err| session_bridge_err("scrcpy.video.codec_meta_failed", &err))?;

    Ok(LaunchedSession {
        video,
        control,
        forwarded_port: port,
        video_metadata,
        server_version: SCRCPY_VERSION.to_owned(),
    })
}

async fn dial_video_with_probe(port: u16) -> Result<TcpStream, BridgeError> {
    let endpoint = format!("127.0.0.1:{port}");
    let mut last_reason = None;
    for attempt in 0..MAX_CONNECT_TRIES {
        match TcpStream::connect(&endpoint).await {
            Ok(mut stream) => match crate::session::read_dummy_byte(&mut stream).await {
                Ok(()) => return Ok(stream),
                Err(crate::session::SessionError::Io(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    last_reason = Some(err.to_string());
                }
                Err(err) => return Err(session_bridge_err("scrcpy.video.dummy_byte_failed", &err)),
            },
            Err(err) => last_reason = Some(err.to_string()),
        }
        if attempt + 1 < MAX_CONNECT_TRIES {
            tokio::time::sleep(RETRY_INTERVAL).await;
        }
    }
    Err(BridgeError::new(
        ErrorCode::AdbFailed,
        "scrcpy.video.dummy_byte_failed",
        last_reason.unwrap_or_else(|| "connect retries exhausted".to_owned()),
    ))
}

async fn dial_tcp_with_retry(port: u16) -> std::io::Result<TcpStream> {
    let endpoint = format!("127.0.0.1:{port}");
    let mut last_err = None;
    for attempt in 0..MAX_CONNECT_TRIES {
        match TcpStream::connect(&endpoint).await {
            Ok(stream) => return Ok(stream),
            Err(err) => {
                last_err = Some(err);
                if attempt + 1 < MAX_CONNECT_TRIES {
                    tokio::time::sleep(RETRY_INTERVAL).await;
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("connect retries exhausted")))
}

async fn drop_forward(
    adb: &Path,
    serial: &DeviceSerial,
    port: u16,
) -> Result<String, BridgeError> {
    let local_spec = format!("tcp:{port}");
    exec_adb(adb, &["-s", serial.as_str(), "forward", "--remove", &local_spec]).await
}

async fn exec_adb(adb: &Path, args: &[&str]) -> Result<String, BridgeError> {
    let owned: Vec<OsString> = args.iter().map(OsString::from).collect();
    let mut cmd = Command::new(adb);
    cmd.args(&owned)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    suppress_console(&mut cmd);
    let output = cmd
        .output()
        .await
        .map_err(|err| io_bridge_err("scrcpy.launch.adb_spawn", &err))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let detail = if stderr.is_empty() {
        format!("adb exited with {:?}", output.status.code())
    } else {
        stderr
    };
    Err(BridgeError::new(
        ErrorCode::AdbFailed,
        "scrcpy.launch.adb_failed",
        detail,
    ))
}

#[cfg(windows)]
fn suppress_console(command: &mut Command) {
    // CREATE_NO_WINDOW：避免后台拉起 adb 时闪现终端窗口。
    command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn suppress_console(_command: &mut Command) {}

fn allocate_loopback_port() -> Result<u16, BridgeError> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|err| io_bridge_err("scrcpy.launch.port_alloc", &err))?;
    listener
        .local_addr()
        .map(|addr| addr.port())
        .map_err(|err| io_bridge_err("scrcpy.launch.port_addr", &err))
}

fn io_bridge_err(key: &'static str, err: &std::io::Error) -> BridgeError {
    BridgeError::new(ErrorCode::AdbFailed, key, err.to_string())
}

fn session_bridge_err(key: &'static str, err: &crate::session::SessionError) -> BridgeError {
    BridgeError::new(ErrorCode::AdbFailed, key, err.to_string())
}

pub async fn write_all(socket: &mut TcpStream, buf: &[u8]) -> Result<(), BridgeError> {
    socket
        .write_all(buf)
        .await
        .map_err(|err| io_bridge_err("scrcpy.launch.write_failed", &err))?;
    socket
        .flush()
        .await
        .map_err(|err| io_bridge_err("scrcpy.launch.flush_failed", &err))
}

#[cfg(test)]
mod tests {
    use super::*;
    use winadb_domain::DeviceSerial;

    fn test_plan() -> ScrcpySessionPlan {
        ScrcpySessionPlan::new(DeviceSerial::new("emulator-5554").expect("serial"))
    }

    #[test]
    fn channel_slots_preserve_accept_order() {
        let mut plan = test_plan();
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
    fn parses_jar_size_and_matches_bundled_len() {
        let len_str = SERVER_JAR.len().to_string();
        assert_eq!(parse_remote_jar_size(&format!("  {len_str} /tmp/a.jar\n")), Some(SERVER_JAR.len()));
        assert!(jar_cache_matches(&format!("{len_str}\n")));
        assert!(!jar_cache_matches("123\n"));
        assert!(!jar_cache_matches("invalid"));
        assert!(!jar_cache_matches(""));
    }

    #[test]
    fn builds_cached_command_and_push_args() {
        let args = build_push_args("/tmp/server.jar", "127.0.0.1:5555", CACHED_REMOTE_JAR);
        assert_eq!(args[0], "-s");
        assert_eq!(args[2], "push");
        assert_eq!(args[4], CACHED_REMOTE_JAR);

        let cmd = app_process_command(
            CACHED_REMOTE_JAR,
            &[SCRCPY_VERSION.to_owned(), "foo bar".to_owned()],
        );
        assert!(cmd.starts_with(&format!("CLASSPATH={CACHED_REMOTE_JAR} app_process / ")));
        assert!(cmd.contains("'foo bar'"));
    }

    #[test]
    fn server_args_toggle_baseline_profile_and_disable_cleanup() {
        let plan = test_plan();
        let baseline = winadb_server_arguments(7, &plan, true);
        assert!(baseline.contains(&"cleanup=false".to_owned()));
        assert!(baseline.contains(&BASELINE_CODEC_OPTION.to_owned()));

        let plain = winadb_server_arguments(7, &plan, false);
        assert!(plain.contains(&"cleanup=false".to_owned()));
        assert!(!plain.iter().any(|item| item.starts_with("video_codec_options=")));
    }

    #[test]
    fn fresh_scid_stays_within_signed_32_bits() {
        for _ in 0..16 {
            assert!(fresh_scid() < (1 << 31));
        }
    }
}
