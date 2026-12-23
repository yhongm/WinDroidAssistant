use std::{collections::BTreeSet, ffi::OsString, path::Path, time::Duration};

use winadb_domain::{BridgeError, DeviceSerial, ErrorCode};

use crate::process::run_bounded;

const MAX_OUT: usize = 1024 * 1024;
const MAX_ERR: usize = 16 * 1024;
const DEVTOOLS_MARKER: &str = "devtools_remote";

pub(crate) async fn forward_port(
    executable: &Path,
    serial: &DeviceSerial,
    port: u16,
    socket: &str,
    timeout: Duration,
) -> Result<(), BridgeError> {
    let args = vec![
        OsString::from("-s"),
        OsString::from(serial.as_str()),
        OsString::from("forward"),
        OsString::from(format!("tcp:{port}")),
        OsString::from(format!("localabstract:{socket}")),
    ];
    exec_forward(executable, args, timeout).await
}

pub(crate) async fn remove_forward(
    executable: &Path,
    serial: &DeviceSerial,
    port: u16,
    timeout: Duration,
) -> Result<(), BridgeError> {
    let args = vec![
        OsString::from("-s"),
        OsString::from(serial.as_str()),
        OsString::from("forward"),
        OsString::from("--remove"),
        OsString::from(format!("tcp:{port}")),
    ];
    exec_forward(executable, args, timeout).await
}

async fn exec_forward(
    executable: &Path,
    args: Vec<OsString>,
    timeout: Duration,
) -> Result<(), BridgeError> {
    let out = run_bounded(executable, args, timeout, MAX_OUT, MAX_ERR).await?;
    if out.exit_code == Some(0) {
        return Ok(());
    }
    Err(BridgeError::new(
        ErrorCode::AdbFailed,
        "webview.forward_failed",
        String::from_utf8_lossy(&out.stderr).trim().to_owned(),
    ))
}

pub(crate) async fn list_devtools_sockets(
    executable: &Path,
    serial: &DeviceSerial,
    timeout: Duration,
) -> Result<Vec<String>, BridgeError> {
    let args = ["-s", serial.as_str(), "shell", "cat", "/proc/net/unix"]
        .into_iter()
        .map(OsString::from)
        .collect();
    let out = run_bounded(executable, args, timeout, MAX_OUT, MAX_ERR).await?;
    Ok(parse_unix_sockets(&String::from_utf8_lossy(&out.stdout)))
}

pub fn parse_unix_sockets(table: &str) -> Vec<String> {
    table
        .lines()
        .filter_map(|row| row.split_whitespace().last())
        .filter(|col| col.contains(DEVTOOLS_MARKER))
        .map(|col| col.strip_prefix('@').unwrap_or(col))
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_deduplicated_sorted_devtools_sockets() {
        let raw = "\
Num RefCount Protocol Flags Type St Inode Path
0000: 02 00 00 01 01 10 @beta_devtools_remote
0000: 02 00 00 01 01 11 @alpha_devtools_remote
0000: 02 00 00 01 01 12 /dev/socket/other
0000: 02 00 00 01 01 10 @beta_devtools_remote
";
        assert_eq!(
            parse_unix_sockets(raw),
            vec!["alpha_devtools_remote", "beta_devtools_remote"]
        );
    }

    #[test]
    fn handles_empty_and_filesystem_paths() {
        assert!(parse_unix_sockets("").is_empty());
        let fs_row = "0000: 02 00 00 01 01 99 /dev/socket/webview_devtools_remote\n";
        assert_eq!(
            parse_unix_sockets(fs_row),
            vec!["/dev/socket/webview_devtools_remote"]
        );
    }
}
