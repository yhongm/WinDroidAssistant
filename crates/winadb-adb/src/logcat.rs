//! 实时 logcat：拉起 `adb exec-out logcat`，并解析 threadtime 行供界面过滤。
//!
//! 流本身仍是长连接子进程，输出走与交互 shell 相同的通道。包名、tag、级别
//! 过滤不改采集命令，这样改过滤条件时已缓存的行还能重新筛。

use std::{path::PathBuf, process::Stdio};

use tokio::process::Command;
use winadb_domain::{BridgeError, DeviceSerial, ErrorCode};

use crate::{
    process::configure_command,
    shell::{ShellSessionHandle, ShellStream, finish_reader, forward_output},
};

/// 界面可选的日志级别门槛。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LogcatLevel {
    #[default]
    All,
    WarnAndAbove,
    ErrorOnly,
}

/// 解析后的 threadtime 行。tag 不含后面的冒号。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ThreadtimeLine {
    pub pid: u32,
    pub tid: u32,
    pub level: char,
    pub tag: String,
    pub message: String,
}

/// 日志显示过滤。空字符串表示该项不限制。
#[derive(Clone, Copy, Debug)]
pub struct LogcatFilter<'a> {
    pub level: LogcatLevel,
    pub keyword: &'a str,
    pub tag: &'a str,
    pub package: &'a str,
    pub package_pids: &'a [u32],
}

pub(crate) fn logcat_arguments(serial: &DeviceSerial) -> Vec<String> {
    vec![
        "-s".to_owned(),
        serial.as_str().to_owned(),
        "exec-out".to_owned(),
        "logcat".to_owned(),
        "-v".to_owned(),
        "threadtime".to_owned(),
    ]
}

/// `pidof` 查当前包对应进程；失败时再扫 `ps`。
pub fn package_pid_arguments(serial: &DeviceSerial, package: &str) -> Vec<String> {
    vec![
        "-s".to_owned(),
        serial.as_str().to_owned(),
        "shell".to_owned(),
        "pidof".to_owned(),
        package.to_owned(),
    ]
}

pub fn process_list_arguments(serial: &DeviceSerial) -> Vec<String> {
    vec![
        "-s".to_owned(),
        serial.as_str().to_owned(),
        "shell".to_owned(),
        "ps".to_owned(),
        "-A".to_owned(),
    ]
}

/// 解析 threadtime：`MM-DD HH:MM:SS.mmm PID TID LEVEL TAG: message`。
pub fn parse_threadtime(line: &str) -> Option<ThreadtimeLine> {
    let mut fields = line.split_whitespace();
    let date = fields.next()?;
    let time = fields.next()?;
    let pid = fields.next()?.parse().ok()?;
    let tid = fields.next()?.parse().ok()?;
    let level = fields.next()?;
    if !is_log_date(date) || !is_log_time(time) || level.len() != 1 {
        return None;
    }
    let level = level.chars().next()?;
    if !matches!(level, 'V' | 'D' | 'I' | 'W' | 'E' | 'F' | 'S') {
        return None;
    }
    let rest = fields.collect::<Vec<_>>().join(" ");
    let (tag, message) = match rest.split_once(':') {
        Some((tag, message)) => (tag.trim().to_owned(), message.trim_start().to_owned()),
        None => (String::new(), rest),
    };
    Some(ThreadtimeLine {
        pid,
        tid,
        level,
        tag,
        message,
    })
}

pub fn parse_package_pids(output: &str) -> Vec<u32> {
    let mut pids = output
        .split_whitespace()
        .filter_map(|token| token.parse().ok())
        .collect::<Vec<u32>>();
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// `ps -A` 里进程名等于包名，或 `包名:子进程`。
pub fn parse_ps_package_pids(output: &str, package: &str) -> Vec<u32> {
    if package.is_empty() {
        return Vec::new();
    }
    let child_prefix = format!("{package}:");
    let mut pids = Vec::new();
    for line in output.lines() {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        if fields.len() < 2 {
            continue;
        }
        let name = fields[fields.len() - 1];
        if name != package && !name.starts_with(&child_prefix) {
            continue;
        }
        if let Some(pid) = fields.iter().find_map(|field| field.parse().ok()) {
            pids.push(pid);
        }
    }
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// 按 threadtime 头行归并续行，长日志换行后仍按整条记录过滤。
pub fn filter_log_text(text: &str, filter: &LogcatFilter<'_>) -> String {
    let mut kept = Vec::new();
    let mut record: Vec<&str> = Vec::new();
    for line in text.lines() {
        if parse_threadtime(line).is_some() || record.is_empty() {
            push_record(&mut record, &mut kept, filter);
            record.push(line);
        } else {
            record.push(line);
        }
    }
    push_record(&mut record, &mut kept, filter);
    kept.join("\n")
}

fn push_record(record: &mut Vec<&str>, kept: &mut Vec<String>, filter: &LogcatFilter<'_>) {
    if record.is_empty() {
        return;
    }
    if record_matches(record, filter) {
        kept.push(record.join("\n"));
    }
    record.clear();
}

fn record_matches(record: &[&str], filter: &LogcatFilter<'_>) -> bool {
    let header = record[0];
    let parsed = parse_threadtime(header);
    if !level_matches(parsed.as_ref(), filter.level) {
        return false;
    }
    if !tag_matches(parsed.as_ref(), filter.tag) {
        return false;
    }
    let joined = record.join("\n");
    if !package_matches(
        &joined,
        parsed.as_ref(),
        filter.package,
        filter.package_pids,
    ) {
        return false;
    }
    keyword_matches(&joined, filter.keyword)
}

pub fn line_matches(line: &str, filter: &LogcatFilter<'_>) -> bool {
    let parsed = parse_threadtime(line);
    if !level_matches(parsed.as_ref(), filter.level) {
        return false;
    }
    if !tag_matches(parsed.as_ref(), filter.tag) {
        return false;
    }
    if !package_matches(line, parsed.as_ref(), filter.package, filter.package_pids) {
        return false;
    }
    keyword_matches(line, filter.keyword)
}

fn level_matches(parsed: Option<&ThreadtimeLine>, level: LogcatLevel) -> bool {
    match level {
        LogcatLevel::All => true,
        LogcatLevel::WarnAndAbove => {
            parsed.is_some_and(|line| matches!(line.level, 'W' | 'E' | 'F'))
        }
        LogcatLevel::ErrorOnly => parsed.is_some_and(|line| matches!(line.level, 'E' | 'F')),
    }
}

fn tag_matches(parsed: Option<&ThreadtimeLine>, tag: &str) -> bool {
    let tag = tag.trim();
    if tag.is_empty() {
        return true;
    }
    parsed.is_some_and(|line| contains_ignore_case(&line.tag, tag))
}

fn package_matches(
    line: &str,
    parsed: Option<&ThreadtimeLine>,
    package: &str,
    package_pids: &[u32],
) -> bool {
    let package = package.trim();
    if package.is_empty() {
        return true;
    }
    if parsed.is_some_and(|entry| package_pids.contains(&entry.pid)) {
        return true;
    }
    // 进程还没起来或 pidof 失败时，仍允许按日志正文里的包名兜底。
    contains_ignore_case(line, package)
}

fn keyword_matches(line: &str, keyword: &str) -> bool {
    let keyword = keyword.trim();
    keyword.is_empty() || contains_ignore_case(line, keyword)
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn is_log_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 5
        && bytes[2] == b'-'
        && bytes[0].is_ascii_digit()
        && bytes[1].is_ascii_digit()
        && bytes[3].is_ascii_digit()
        && bytes[4].is_ascii_digit()
}

fn is_log_time(value: &str) -> bool {
    let Some((clock, frac)) = value.split_once('.') else {
        return false;
    };
    let parts = clock.split(':').collect::<Vec<_>>();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| part.len() == 2 && part.bytes().all(|b| b.is_ascii_digit()))
        && !frac.is_empty()
        && frac.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) fn start_logcat(
    executable: PathBuf,
    serial: &DeviceSerial,
) -> Result<ShellSessionHandle, BridgeError> {
    let mut command = Command::new(executable);
    command
        .args(logcat_arguments(serial))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_command(&mut command);
    let mut child = command.spawn().map_err(|error| {
        BridgeError::new(
            ErrorCode::AdbFailed,
            "logcat.spawn_failed",
            error.to_string(),
        )
    })?;

    let stdout = child.stdout.take().ok_or_else(|| missing_pipe("stdout"))?;
    let stderr = child.stderr.take().ok_or_else(|| missing_pipe("stderr"))?;
    Ok(ShellSessionHandle::from_handler(
        move |_input, output, cancellation| async move {
            let stdout_task = tokio::spawn(forward_output(
                stdout,
                ShellStream::Stdout,
                output.clone(),
                cancellation.child_token(),
            ));
            let stderr_task = tokio::spawn(forward_output(
                stderr,
                ShellStream::Stderr,
                output,
                cancellation.child_token(),
            ));
            let status = child.wait().await.map_err(|error| {
                BridgeError::new(
                    ErrorCode::AdbFailed,
                    "logcat.wait_failed",
                    error.to_string(),
                )
            })?;
            finish_reader(stdout_task).await?;
            finish_reader(stderr_task).await?;
            // 设备断开时 logcat 非 0 退出，界面仍保留已缓存行。
            let _ = status;
            Ok(None)
        },
    ))
}

fn missing_pipe(name: &str) -> BridgeError {
    BridgeError::new(
        ErrorCode::Internal,
        "shell.pipe_missing",
        format!("{name} pipe missing"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str =
        "12-21 17:00:00.123  1234  5678 I ActivityManager: Start proc com.demo.app";

    #[test]
    fn builds_expected_logcat_arguments() {
        let serial = DeviceSerial::new("emulator-5554").expect("valid serial");
        assert_eq!(
            logcat_arguments(&serial),
            [
                "-s",
                "emulator-5554",
                "exec-out",
                "logcat",
                "-v",
                "threadtime"
            ]
        );
    }

    #[test]
    fn parses_threadtime_pid_level_and_tag() {
        let parsed = parse_threadtime(SAMPLE).expect("threadtime");
        assert_eq!(parsed.pid, 1234);
        assert_eq!(parsed.tid, 5678);
        assert_eq!(parsed.level, 'I');
        assert_eq!(parsed.tag, "ActivityManager");
        assert_eq!(parsed.message, "Start proc com.demo.app");
        let live =
            "12-21 17:59:25.380  1738 12113 W qdgralloc: getInterlacedFlag: getMetaData returned 3";
        let live_parsed = parse_threadtime(live).expect("live threadtime");
        assert_eq!(live_parsed.tag, "qdgralloc");
        let filter = LogcatFilter {
            level: LogcatLevel::All,
            keyword: "",
            tag: "qdgralloc",
            package: "",
            package_pids: &[],
        };
        assert!(line_matches(live, &filter));
        assert_eq!(filter_log_text(live, &filter), live);
    }

    #[test]
    fn rejects_banner_and_brief_lines() {
        assert!(parse_threadtime("--------- beginning of main").is_none());
        assert!(parse_threadtime("I/ActivityManager( 1234): hello").is_none());
    }

    #[test]
    fn tag_filter_uses_parsed_tag_not_message() {
        let filter = LogcatFilter {
            level: LogcatLevel::All,
            keyword: "",
            tag: "Activity",
            package: "",
            package_pids: &[],
        };
        assert!(line_matches(SAMPLE, &filter));
        let other = "12-21 17:00:00.123  1234  5678 I OtherTag: ActivityManager mentioned";
        assert!(!line_matches(other, &filter));
    }

    #[test]
    fn package_filter_matches_pid_or_text() {
        let by_pid = LogcatFilter {
            level: LogcatLevel::All,
            keyword: "",
            tag: "",
            package: "com.demo.app",
            package_pids: &[1234],
        };
        let silent = "12-21 17:00:00.123  1234  5678 D Demo: ready";
        assert!(line_matches(silent, &by_pid));

        let by_text = LogcatFilter {
            package_pids: &[],
            ..by_pid
        };
        assert!(line_matches(SAMPLE, &by_text));
        assert!(!line_matches(silent, &by_text));
    }

    #[test]
    fn level_and_keyword_narrow_the_same_line() {
        let warn = "12-21 17:00:01.000  9  9 W Demo: disk full";
        let filter = LogcatFilter {
            level: LogcatLevel::WarnAndAbove,
            keyword: "disk",
            tag: "Demo",
            package: "",
            package_pids: &[],
        };
        assert!(line_matches(warn, &filter));
        assert!(!line_matches(SAMPLE, &filter));
        let error_only = LogcatFilter {
            level: LogcatLevel::ErrorOnly,
            ..filter
        };
        assert!(!line_matches(warn, &error_only));
    }

    #[test]
    fn parses_pidof_and_ps_package_rows() {
        assert_eq!(parse_package_pids("1234 5678\n"), vec![1234, 5678]);
        assert!(parse_package_pids("pidof: not found").is_empty());
        let ps = "USER PID PPID VSZ RSS WCHAN ADDR S NAME\nu0_a1 42 1 0 0 0 0 S com.demo.app\nu0_a1 43 1 0 0 0 0 S com.demo.app:remote\nu0_a2 44 1 0 0 0 0 S com.other\n";
        assert_eq!(parse_ps_package_pids(ps, "com.demo.app"), vec![42, 43]);
    }

    #[test]
    fn keeps_wrapped_continuation_with_matching_header() {
        let text = "12-21 17:00:00.123  1234  5678 I Demo: hello\ncontinued body\n12-21 17:00:01.000  9  9 W Other: skip\n";
        let filter = LogcatFilter {
            level: LogcatLevel::All,
            keyword: "",
            tag: "Demo",
            package: "",
            package_pids: &[],
        };
        assert_eq!(
            filter_log_text(text, &filter),
            "12-21 17:00:00.123  1234  5678 I Demo: hello\ncontinued body"
        );
    }

    #[test]
    fn builds_package_lookup_arguments() {
        let serial = DeviceSerial::new("abc").expect("serial");
        assert_eq!(
            package_pid_arguments(&serial, "com.demo.app"),
            ["-s", "abc", "shell", "pidof", "com.demo.app"]
        );
        assert_eq!(
            process_list_arguments(&serial),
            ["-s", "abc", "shell", "ps", "-A"]
        );
    }
}
