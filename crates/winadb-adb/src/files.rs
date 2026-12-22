use std::{ffi::OsString, path::Path, time::Duration};

use tokio_util::sync::CancellationToken;
use winadb_domain::{
    BridgeError, DeviceSerial, ErrorCode, OverwritePolicy, RemoteFileEntry, RemoteFileKind,
    RemotePath,
};

use crate::process::{self, ProcessOutput};

const TRANSFER_BUDGET: Duration = Duration::from_secs(5 * 60);
const LISTING_STDOUT_CAP: usize = 8 * 1024 * 1024;
const ERROR_CAP: usize = 1024 * 1024;
const RECORD_SEP: u8 = 0x1e;
const FIELD_SEP: u8 = 0x1f;

/// 用 RS/US 而不是 NUL：脚本和解析器一起换协议，文件名仍按字节原样回来。
const LISTING_SCRIPT: &str = r#"root=$1
stamp=$(date +%s 2>/dev/null || echo 0)
printf 'clock\036%s\036\036\036\036\036\n' "$stamp"
emit() {
  path=$1
  [ -e "$path" ] || [ -L "$path" ] || return 0
  base=${path##*/}
  if [ -L "$path" ]; then
    kind=l
    if [ -d "$path" ]; then dest=d
    elif [ -f "$path" ]; then dest=f
    else dest=o
    fi
  elif [ -d "$path" ]; then kind=d; dest=d
  elif [ -f "$path" ]; then kind=f; dest=f
  else kind=o; dest=o
  fi
  info=$(stat -c '%s %Y %A' "$path" 2>/dev/null || echo '  ')
  set -- $info
  size=$1
  mtime=$2
  mode=$3
  printf 'item\036%s\036%s\036%s\036%s\036%s\036%s\n' "$kind" "$dest" "$size" "$mtime" "$mode" "$base"
}
for path in "$root"/* "$root"/.[!.]* "$root"/..?*; do
  emit "$path"
done"#;

fn quote_posix(word: &str) -> String {
    let mut quoted = String::with_capacity(word.len() + 2);
    quoted.push('\'');
    for ch in word.chars() {
        if ch == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

fn remote_shell_argv(serial: &DeviceSerial, script: &str, args: &[&str]) -> Vec<OsString> {
    // 旧设备会把 `adb shell` 后面的参数用空格拼回一行，所以整段命令必须预先引用。
    let mut line = format!("sh -c {}", quote_posix(script));
    for arg in args {
        line.push(' ');
        line.push_str(&quote_posix(arg));
    }
    vec![
        OsString::from("-s"),
        OsString::from(serial.as_str()),
        OsString::from("shell"),
        OsString::from(line),
    ]
}

pub(crate) async fn list_directory(
    executable: &Path,
    serial: &DeviceSerial,
    path: &RemotePath,
    timeout: Duration,
) -> Result<Vec<RemoteFileEntry>, BridgeError> {
    let output = process::run_bounded(
        executable,
        remote_shell_argv(serial, LISTING_SCRIPT, &["winadb-dir", path.as_str()]),
        timeout,
        LISTING_STDOUT_CAP,
        ERROR_CAP,
    )
    .await?;
    if output.exit_code != Some(0) {
        return Err(classify_stderr(&output.stderr, "file.list_failed"));
    }
    let host_now = unix_now();
    decode_listing(path, &output.stdout, host_now)
}

pub(crate) async fn push_file(
    executable: &Path,
    serial: &DeviceSerial,
    local_path: &Path,
    remote_path: &RemotePath,
    overwrite: OverwritePolicy,
    cancellation: CancellationToken,
    timeout: Duration,
) -> Result<(), BridgeError> {
    let meta = tokio::fs::metadata(local_path).await.map_err(|error| {
        BridgeError::new(
            ErrorCode::PathNotFound,
            "file.local_source_missing",
            error.to_string(),
        )
    })?;
    if !meta.is_file() {
        return Err(BridgeError::invalid_input("file.local_source_not_file"));
    }
    if matches!(overwrite, OverwritePolicy::Deny)
        && remote_path_taken(executable, serial, remote_path).await?
    {
        return Err(BridgeError::new(
            ErrorCode::AlreadyExists,
            "file.remote_exists",
            remote_path.to_string(),
        ));
    }
    transfer(
        executable,
        [
            OsString::from("-s"),
            OsString::from(serial.as_str()),
            OsString::from("push"),
            local_path.as_os_str().to_owned(),
            OsString::from(remote_path.as_str()),
        ],
        "file.upload_failed",
        cancellation,
        timeout,
    )
    .await
}

pub(crate) async fn pull_file(
    executable: &Path,
    serial: &DeviceSerial,
    remote_path: &RemotePath,
    local_path: &Path,
    overwrite: OverwritePolicy,
    cancellation: CancellationToken,
    timeout: Duration,
) -> Result<(), BridgeError> {
    match tokio::fs::symlink_metadata(local_path).await {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(BridgeError::new(
                ErrorCode::PermissionDenied,
                "file.local_symlink_refused",
                local_path.display().to_string(),
            ));
        }
        Ok(_) if matches!(overwrite, OverwritePolicy::Deny) => {
            return Err(BridgeError::new(
                ErrorCode::AlreadyExists,
                "file.local_exists",
                local_path.display().to_string(),
            ));
        }
        _ => {}
    }
    transfer(
        executable,
        [
            OsString::from("-s"),
            OsString::from(serial.as_str()),
            OsString::from("pull"),
            OsString::from(remote_path.as_str()),
            local_path.as_os_str().to_owned(),
        ],
        "file.download_failed",
        cancellation,
        timeout,
    )
    .await
}

pub(crate) async fn create_directory(
    executable: &Path,
    serial: &DeviceSerial,
    path: &RemotePath,
    timeout: Duration,
) -> Result<(), BridgeError> {
    mutate(
        executable,
        serial,
        "if [ -e \"$1\" ] || [ -L \"$1\" ]; then exit 17; fi; mkdir -- \"$1\"",
        &[path],
        timeout,
        "file.create_directory_failed",
    )
    .await
}

pub(crate) async fn rename_entry(
    executable: &Path,
    serial: &DeviceSerial,
    source: &RemotePath,
    destination: &RemotePath,
    timeout: Duration,
) -> Result<(), BridgeError> {
    if source.as_str() == "/" || source == destination {
        return Err(BridgeError::invalid_input("file.rename_invalid"));
    }
    mutate(
        executable,
        serial,
        "if [ ! -e \"$1\" ] && [ ! -L \"$1\" ]; then exit 2; fi; if [ -e \"$2\" ] || [ -L \"$2\" ]; then exit 17; fi; mv -- \"$1\" \"$2\"",
        &[source, destination],
        timeout,
        "file.rename_failed",
    )
    .await
}

pub(crate) async fn delete_file(
    executable: &Path,
    serial: &DeviceSerial,
    path: &RemotePath,
    timeout: Duration,
) -> Result<(), BridgeError> {
    if path.as_str() == "/" {
        return Err(BridgeError::invalid_input("file.delete_invalid"));
    }
    mutate(
        executable,
        serial,
        "if [ ! -e \"$1\" ] && [ ! -L \"$1\" ]; then exit 22; fi; rm -r -- \"$1\"",
        &[path],
        timeout,
        "file.delete_failed",
    )
    .await
}

async fn mutate(
    executable: &Path,
    serial: &DeviceSerial,
    script: &str,
    paths: &[&RemotePath],
    timeout: Duration,
    message_key: &'static str,
) -> Result<(), BridgeError> {
    let mut args = vec!["winadb-dir"];
    args.extend(paths.iter().map(|path| path.as_str()));
    let output = process::run_bounded(
        executable,
        remote_shell_argv(serial, script, &args),
        timeout,
        4096,
        ERROR_CAP,
    )
    .await?;
    interpret_mutation(output, message_key)
}

fn interpret_mutation(output: ProcessOutput, message_key: &'static str) -> Result<(), BridgeError> {
    match output.exit_code {
        Some(0) => Ok(()),
        Some(17) => Err(BridgeError::new(
            ErrorCode::AlreadyExists,
            "file.remote_exists",
            "destination already exists",
        )),
        Some(22) => Err(BridgeError::invalid_input("file.delete_not_regular_file")),
        _ => Err(classify_stderr(&output.stderr, message_key)),
    }
}

async fn remote_path_taken(
    executable: &Path,
    serial: &DeviceSerial,
    path: &RemotePath,
) -> Result<bool, BridgeError> {
    let output = process::run_bounded(
        executable,
        remote_shell_argv(
            serial,
            "if [ -e \"$1\" ] || [ -L \"$1\" ]; then exit 0; else exit 1; fi",
            &["winadb-dir", path.as_str()],
        ),
        Duration::from_secs(15),
        1024,
        1024,
    )
    .await?;
    Ok(output.exit_code == Some(0))
}

async fn transfer<const N: usize>(
    executable: &Path,
    arguments: [OsString; N],
    message_key: &'static str,
    cancellation: CancellationToken,
    timeout: Duration,
) -> Result<(), BridgeError> {
    let output = process::run_bounded_cancellable(
        executable,
        arguments.into_iter().collect(),
        TRANSFER_BUDGET.max(timeout),
        64 * 1024,
        ERROR_CAP,
        cancellation,
    )
    .await?;
    if output.exit_code == Some(0) {
        Ok(())
    } else {
        Err(classify_stderr(&output.stderr, message_key))
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_secs()).ok())
        .unwrap_or(0)
}

fn decode_listing(
    directory: &RemotePath,
    output: &[u8],
    host_now_seconds: i64,
) -> Result<Vec<RemoteFileEntry>, BridgeError> {
    let mut shift = 0_i64;
    let mut entries = Vec::new();
    for raw in split_records(output) {
        let fields = split_fields(raw);
        match fields.first().copied() {
            Some(b"clock") => {
                if let Some(stamp) = fields.get(1).and_then(|bytes| parse_i64(bytes)) {
                    shift = quarter_hour_shift(stamp - host_now_seconds);
                }
            }
            Some(b"item") => {
                entries.push(entry_from_fields(directory, &fields)?);
            }
            Some(b"") | None => {}
            _ => {
                return Err(BridgeError::new(
                    ErrorCode::AdbFailed,
                    "file.list_invalid_record",
                    "device returned an invalid directory record",
                ));
            }
        }
    }
    if shift != 0 {
        for entry in &mut entries {
            if let Some(seconds) = entry.modified_unix_seconds {
                entry.modified_unix_seconds = Some(seconds.saturating_add(shift));
            }
        }
    }
    entries.sort_by(|left, right| {
        directory_rank(left)
            .cmp(&directory_rank(right))
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    Ok(entries)
}

fn directory_rank(entry: &RemoteFileEntry) -> u8 {
    u8::from(entry.kind != RemoteFileKind::Directory)
}

fn split_records(output: &[u8]) -> Vec<&[u8]> {
    output
        .split(|byte| *byte == b'\n')
        .map(trim_cr)
        .filter(|record| !record.is_empty())
        .collect()
}

fn trim_cr(record: &[u8]) -> &[u8] {
    record.strip_suffix(b"\r").unwrap_or(record)
}

fn split_fields(record: &[u8]) -> Vec<&[u8]> {
    if record.contains(&RECORD_SEP) {
        record.split(|byte| *byte == RECORD_SEP).collect()
    } else {
        record.split(|byte| *byte == FIELD_SEP).collect()
    }
}

fn parse_i64(bytes: &[u8]) -> Option<i64> {
    std::str::from_utf8(bytes).ok()?.trim().parse().ok()
}

fn parse_u64(bytes: &[u8]) -> Option<u64> {
    std::str::from_utf8(bytes).ok()?.trim().parse().ok()
}

fn utf8_name(bytes: &[u8]) -> Result<String, BridgeError> {
    String::from_utf8(bytes.to_vec()).map_err(|error| {
        BridgeError::new(
            ErrorCode::AdbFailed,
            "file.name_not_utf8",
            error.to_string(),
        )
    })
}

fn kind_from_token(token: &[u8]) -> RemoteFileKind {
    match token {
        b"d" => RemoteFileKind::Directory,
        b"f" => RemoteFileKind::File,
        b"l" => RemoteFileKind::Symlink,
        _ => RemoteFileKind::Other,
    }
}

fn target_from_token(token: &[u8]) -> Option<RemoteFileKind> {
    match token {
        b"d" => Some(RemoteFileKind::Directory),
        b"f" => Some(RemoteFileKind::File),
        b"o" => Some(RemoteFileKind::Other),
        _ => None,
    }
}

fn entry_from_fields(
    directory: &RemotePath,
    fields: &[&[u8]],
) -> Result<RemoteFileEntry, BridgeError> {
    // item, kind, dest, size, mtime, mode, name
    if fields.len() < 7 {
        return Err(BridgeError::new(
            ErrorCode::AdbFailed,
            "file.list_invalid_record",
            "device returned an invalid directory record",
        ));
    }
    let kind = kind_from_token(fields[1]);
    let name = utf8_name(fields[6])?;
    let permissions = utf8_name(fields[5]).ok().filter(|value| !value.is_empty());
    Ok(RemoteFileEntry {
        path: directory.join_component(&name)?,
        name,
        kind,
        target_kind: (kind == RemoteFileKind::Symlink)
            .then(|| target_from_token(fields[2]))
            .flatten(),
        size_bytes: parse_u64(fields[3]),
        modified_unix_seconds: parse_i64(fields[4]),
        permissions,
    })
}

fn quarter_hour_shift(delta_seconds: i64) -> i64 {
    ((delta_seconds + 450) / 900) * 900
}

fn classify_stderr(stderr: &[u8], message_key: &'static str) -> BridgeError {
    let detail = String::from_utf8_lossy(stderr).trim().to_owned();
    let lowered = detail.to_ascii_lowercase();
    let code = if lowered.contains("permission denied") {
        ErrorCode::PermissionDenied
    } else if lowered.contains("no such file") || lowered.contains("not found") {
        ErrorCode::PathNotFound
    } else {
        ErrorCode::AdbFailed
    };
    BridgeError::new(
        code,
        message_key,
        if detail.is_empty() {
            "adb file command failed".to_owned()
        } else {
            detail
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing_bytes(clock: i64, items: &[&str]) -> Vec<u8> {
        let mut out = format!("clock\x1e{clock}\x1e\x1e\x1e\x1e\x1e\n").into_bytes();
        for item in items {
            out.extend_from_slice(item.as_bytes());
            out.push(b'\n');
        }
        out
    }

    #[test]
    fn parses_listing_records_with_size_and_mtime() {
        let directory = RemotePath::new("/sdcard").expect("valid path");
        let output = listing_bytes(
            1_700_003_600,
            &[
                "item\x1ed\x1ed\x1e4096\x1e1700000000\x1edrwxr-xr-x\x1eDownload",
                "item\x1ef\x1ef\x1e12\x1e1690000000\x1e-rw-r--r--\x1espace name.txt",
            ],
        );
        let entries = decode_listing(&directory, &output, 1_700_000_000).expect("valid listing");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "Download");
        assert_eq!(entries[0].kind, RemoteFileKind::Directory);
        assert_eq!(entries[0].size_bytes, Some(4096));
        assert_eq!(
            entries[0].modified_unix_seconds,
            Some(1_700_000_000 + 3_600)
        );
        assert_eq!(entries[1].path.as_str(), "/sdcard/space name.txt");
        assert_eq!(entries[1].permissions.as_deref(), Some("-rw-r--r--"));
        assert_eq!(entries[1].size_bytes, Some(12));
    }

    #[test]
    fn listing_keeps_symlink_targets() {
        let directory = RemotePath::new("/").expect("valid path");
        let output = listing_bytes(
            0,
            &[
                "item\x1el\x1ed\x1e\x1e1690000000\x1elrw-r--r--\x1esdcard",
                "item\x1el\x1eo\x1e\x1e\x1e\x1ebroken",
                "item\x1el\x1ef\x1e12\x1e1690000000\x1elrwxrwxrwx\x1elink.txt",
            ],
        );
        let entries = decode_listing(&directory, &output, 0).expect("valid listing");
        assert_eq!(entries[0].name, "broken");
        assert_eq!(entries[0].target_kind, Some(RemoteFileKind::Other));
        assert_eq!(entries[1].target_kind, Some(RemoteFileKind::File));
        assert_eq!(entries[2].name, "sdcard");
        assert_eq!(entries[2].target_kind, Some(RemoteFileKind::Directory));
    }

    #[test]
    fn clock_shift_rounds_to_quarter_hours() {
        let directory = RemotePath::new("/sdcard").expect("valid path");
        let listing = |device_now: i64| {
            let output = listing_bytes(
                device_now,
                &["item\x1ef\x1ef\x1e1\x1e1000000\x1e-rw-r--r--\x1ea.txt"],
            );
            decode_listing(&directory, &output, 1_000_000).expect("valid listing")
        };
        assert_eq!(listing(1_000_449)[0].modified_unix_seconds, Some(1_000_000));
        assert_eq!(listing(1_000_450)[0].modified_unix_seconds, Some(1_000_900));
    }

    #[test]
    fn posix_quote_survives_embedded_quotes() {
        let serial = DeviceSerial::new("a").expect("valid");
        let arguments = remote_shell_argv(&serial, "test -e \"$1\"", &["winadb-dir", "/a'b"]);
        assert_eq!(arguments.len(), 4);
        let expected = "sh -c 'test -e \"$1\"' 'winadb-dir' '/a'\\''b'";
        assert_eq!(arguments[3].to_string_lossy(), expected);
    }

    #[test]
    fn crlf_from_adb_shell_is_ignored() {
        let directory = RemotePath::new("/data").expect("valid path");
        let output = b"clock\x1e100\x1e\x1e\x1e\x1e\x1e\r\nitem\x1ef\x1ef\x1e3\x1e50\x1e-rw-------\x1enote\r\n";
        let entries = decode_listing(&directory, output, 100).expect("valid listing");
        assert_eq!(entries[0].name, "note");
        assert_eq!(entries[0].modified_unix_seconds, Some(50));
    }
}
