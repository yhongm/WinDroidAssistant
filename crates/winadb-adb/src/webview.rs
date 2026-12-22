use std::{collections::BTreeSet, path::Path, time::Duration};

use winadb_domain::{BridgeError, DeviceSerial, ErrorCode};

use crate::process::run_bounded;

const STDERR_CAP: usize = 16 * 1024;
const STDOUT_CAP: usize = 1024 * 1024;

fn serial_forward_args(serial: &DeviceSerial, rest: &[String]) -> Vec<std::ffi::OsString> {
    let mut arguments = vec![
        std::ffi::OsString::from("-s"),
        std::ffi::OsString::from(serial.as_str()),
        std::ffi::OsString::from("forward"),
    ];
    arguments.extend(rest.iter().map(std::ffi::OsString::from));
    arguments
}

async fn run_forward(
    executable: &Path,
    serial: &DeviceSerial,
    rest: &[String],
    timeout: Duration,
) -> Result<(), BridgeError> {
    let output = run_bounded(
        executable,
        serial_forward_args(serial, rest),
        timeout,
        STDOUT_CAP,
        STDERR_CAP,
    )
    .await?;
    if output.exit_code != Some(0) {
        return Err(BridgeError::new(
            ErrorCode::AdbFailed,
            "webview.forward_failed",
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    Ok(())
}

pub(crate) async fn forward_port(
    executable: &Path,
    serial: &DeviceSerial,
    port: u16,
    socket: &str,
    timeout: Duration,
) -> Result<(), BridgeError> {
    run_forward(
        executable,
        serial,
        &[format!("tcp:{port}"), format!("localabstract:{socket}")],
        timeout,
    )
    .await
}

pub(crate) async fn remove_forward(
    executable: &Path,
    serial: &DeviceSerial,
    port: u16,
    timeout: Duration,
) -> Result<(), BridgeError> {
    run_forward(
        executable,
        serial,
        &["--remove".to_owned(), format!("tcp:{port}")],
        timeout,
    )
    .await
}

pub(crate) async fn list_devtools_sockets(
    executable: &Path,
    serial: &DeviceSerial,
    timeout: Duration,
) -> Result<Vec<String>, BridgeError> {
    let output = run_bounded(
        executable,
        ["-s", serial.as_str(), "shell", "cat", "/proc/net/unix"]
            .into_iter()
            .map(std::ffi::OsString::from)
            .collect(),
        timeout,
        STDOUT_CAP,
        STDERR_CAP,
    )
    .await?;
    Ok(parse_unix_sockets(&String::from_utf8_lossy(&output.stdout)))
}

/// Collects abstract socket names that mention `devtools_remote`.
///
/// `/proc/net/unix` puts the path in the last column; abstract sockets are
/// prefixed with `@`, which `localabstract:` does not use.
pub fn parse_unix_sockets(table: &str) -> Vec<String> {
    let mut names = BTreeSet::new();
    for line in table.lines() {
        if let Some(name) = socket_name_from_unix_row(line) {
            names.insert(name);
        }
    }
    names.into_iter().collect()
}

fn socket_name_from_unix_row(line: &str) -> Option<String> {
    let path = line.split_whitespace().last()?;
    if !path.contains("devtools_remote") {
        return None;
    }
    let name = path.strip_prefix('@').unwrap_or(path);
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str =
        "00000000: 00000002 00000000 00010000 0001 01  9793 @com.example.app_devtools_remote
00000000: 00000002 00000000 00010000 0001 01 12345 @chrome_devtools_remote
00000000: 00000003 00000000 00010000 0001 03 23456 /dev/socket/mdns
00000000: 00000002 00000000 00010000 0001 01  9793 @com.example.app_devtools_remote
short line
";

    #[test]
    fn unix_table_yields_unique_sorted_devtools_names() {
        assert_eq!(
            parse_unix_sockets(TABLE),
            vec!["chrome_devtools_remote", "com.example.app_devtools_remote",]
        );
    }

    #[test]
    fn unix_table_ignores_rows_without_a_path() {
        assert!(parse_unix_sockets("").is_empty());
        assert!(parse_unix_sockets("garbage columns only").is_empty());
        assert!(parse_unix_sockets("Num RefCount Protocol Flags Type St Inode Path\n").is_empty());
    }

    #[test]
    fn filesystem_devtools_path_keeps_the_slash_name() {
        let table =
            "00000000: 00000002 00000000 00010000 0001 01 1 /dev/socket/webview_devtools_remote\n";
        assert_eq!(
            parse_unix_sockets(table),
            vec!["/dev/socket/webview_devtools_remote"]
        );
    }
}
