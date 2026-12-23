use std::{ffi::OsString, path::Path, time::Duration};

use tokio_util::sync::CancellationToken;
use winadb_domain::{
    BridgeError, DeviceSerial, ErrorCode, OverwritePolicy, RemoteFileEntry, RemoteFileKind,
    RemotePath,
};

use crate::process::{self, ProcessOutput};

const MAX_LIST_BYTES: usize = 8 * 1024 * 1024;
const MAX_ERR_BYTES: usize = 1024 * 1024;
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(300);

const DIR_PROBE_SCRIPT: &str = r#"dir="$1"
now_s=$(date +%s 2>/dev/null || echo 0)
printf 'T\t%s\n' "$now_s"
for entry in "$dir"/* "$dir"/.[!.]* "$dir"/..?*; do
  [ -e "$entry" ] || [ -L "$entry" ] || continue
  name=${entry##*/}
  if [ -L "$entry" ]; then
    t=L
    if [ -d "$entry" ]; then rt=D; elif [ -f "$entry" ]; then rt=F; else rt=O; fi
  elif [ -d "$entry" ]; then t=D; rt=D
  elif [ -f "$entry" ]; then t=F; rt=F
  else t=O; rt=O
  fi
  meta=$(stat -c '%s|%Y|%A' "$entry" 2>/dev/null || echo '||')
  printf 'E\t%s\t%s\t%s\t%s\n' "$t" "$rt" "$meta" "$name"
done"#;

fn single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn build_sh_invocation(serial: &DeviceSerial, script: &str, params: &[&str]) -> Vec<OsString> {
    let mut cmd = format!("sh -c {}", single_quote(script));
    for p in params {
        cmd.push(' ');
        cmd.push_str(&single_quote(p));
    }
    vec![
        OsString::from("-s"),
        OsString::from(serial.as_str()),
        OsString::from("shell"),
        OsString::from(cmd),
    ]
}

fn map_error(stderr: &[u8], fallback_key: &'static str) -> BridgeError {
    let text = String::from_utf8_lossy(stderr).trim().to_owned();
    let lower = text.to_ascii_lowercase();
    let code = if lower.contains("permission denied") {
        ErrorCode::PermissionDenied
    } else if lower.contains("no such file") || lower.contains("not found") {
        ErrorCode::PathNotFound
    } else if lower.contains("already exists") {
        ErrorCode::AlreadyExists
    } else {
        ErrorCode::AdbFailed
    };
    BridgeError::new(code, fallback_key, text)
}

fn host_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

fn round_quarter_hour_delta(diff_secs: i64) -> i64 {
    const STEP: i64 = 900;
    let half = if diff_secs >= 0 { STEP / 2 } else { -(STEP / 2) };
    ((diff_secs + half) / STEP) * STEP
}

pub(crate) async fn list_directory(
    executable: &Path,
    serial: &DeviceSerial,
    path: &RemotePath,
    timeout: Duration,
) -> Result<Vec<RemoteFileEntry>, BridgeError> {
    let argv = build_sh_invocation(serial, DIR_PROBE_SCRIPT, &["wda", path.as_str()]);
    let out = process::run_bounded(executable, argv, timeout, MAX_LIST_BYTES, MAX_ERR_BYTES).await?;
    if out.exit_code != Some(0) {
        return Err(map_error(&out.stderr, "file.list_failed"));
    }
    parse_dir_output(path, &String::from_utf8_lossy(&out.stdout), host_unix_secs())
}

fn parse_dir_output(
    parent: &RemotePath,
    raw: &str,
    host_now: i64,
) -> Result<Vec<RemoteFileEntry>, BridgeError> {
    let mut clock_offset = 0_i64;
    let mut rows = Vec::new();

    for line in raw.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.is_empty()) {
        let cols: Vec<&str> = line.splitn(5, '\t').collect();
        match cols.first().copied() {
            Some("T") => {
                if let Some(dev_secs) = cols.get(1).and_then(|s| s.trim().parse::<i64>().ok()) {
                    clock_offset = round_quarter_hour_delta(dev_secs - host_now);
                }
            }
            Some("E") if cols.len() == 5 => {
                let kind = match cols[1] {
                    "D" => RemoteFileKind::Directory,
                    "F" => RemoteFileKind::File,
                    "L" => RemoteFileKind::Symlink,
                    _ => RemoteFileKind::Other,
                };
                let target_kind = match cols[2] {
                    "D" => Some(RemoteFileKind::Directory),
                    "F" => Some(RemoteFileKind::File),
                    "O" => Some(RemoteFileKind::Other),
                    _ => None,
                };
                let mut meta = cols[3].split('|');
                let size_bytes = meta.next().and_then(|s| s.trim().parse::<u64>().ok());
                let modified_unix_seconds = meta.next().and_then(|s| s.trim().parse::<i64>().ok());
                let permissions = meta
                    .next()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let name = cols[4].to_owned();
                let entry_path = parent.join_component(&name)?;
                rows.push(RemoteFileEntry {
                    path: entry_path,
                    name,
                    kind,
                    target_kind,
                    size_bytes,
                    modified_unix_seconds,
                    permissions,
                });
            }
            _ => {
                return Err(BridgeError::new(
                    ErrorCode::AdbFailed,
                    "file.list_invalid_record",
                    "unexpected directory probe record",
                ));
            }
        }
    }

    if clock_offset != 0 {
        for entry in &mut rows {
            if let Some(ts) = entry.modified_unix_seconds {
                entry.modified_unix_seconds = Some(ts.saturating_add(clock_offset));
            }
        }
    }

    rows.sort_by(|a, b| {
        let a_is_file = a.kind != RemoteFileKind::Directory;
        let b_is_file = b.kind != RemoteFileKind::Directory;
        a_is_file
            .cmp(&b_is_file)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(rows)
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
    let meta = tokio::fs::metadata(local_path).await.map_err(|e| {
        BridgeError::new(ErrorCode::PathNotFound, "file.local_source_missing", e.to_string())
    })?;
    if !meta.is_file() {
        return Err(BridgeError::invalid_input("file.local_source_not_file"));
    }
    if matches!(overwrite, OverwritePolicy::Deny)
        && remote_exists(executable, serial, remote_path).await?
    {
        return Err(BridgeError::new(
            ErrorCode::AlreadyExists,
            "file.remote_exists",
            remote_path.to_string(),
        ));
    }
    run_transfer(
        executable,
        vec![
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
    if let Ok(meta) = tokio::fs::symlink_metadata(local_path).await {
        if meta.file_type().is_symlink() {
            return Err(BridgeError::new(
                ErrorCode::PermissionDenied,
                "file.local_symlink_refused",
                local_path.display().to_string(),
            ));
        }
        if matches!(overwrite, OverwritePolicy::Deny) {
            return Err(BridgeError::new(
                ErrorCode::AlreadyExists,
                "file.local_exists",
                local_path.display().to_string(),
            ));
        }
    }
    run_transfer(
        executable,
        vec![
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
    run_mutation(
        executable,
        serial,
        r#"test -e "$1" -o -L "$1" && exit 17; mkdir -- "$1""#,
        &[path.as_str()],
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
    run_mutation(
        executable,
        serial,
        r#"[ -e "$1" ] || [ -L "$1" ] || exit 2; [ -e "$2" ] || [ -L "$2" ] && exit 17; mv -- "$1" "$2""#,
        &[source.as_str(), destination.as_str()],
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
    run_mutation(
        executable,
        serial,
        r#"[ -e "$1" ] || [ -L "$1" ] || exit 22; rm -r -- "$1""#,
        &[path.as_str()],
        timeout,
        "file.delete_failed",
    )
    .await
}

async fn run_mutation(
    executable: &Path,
    serial: &DeviceSerial,
    script: &str,
    paths: &[&str],
    timeout: Duration,
    err_key: &'static str,
) -> Result<(), BridgeError> {
    let mut params = Vec::with_capacity(paths.len() + 1);
    params.push("wda");
    params.extend_from_slice(paths);
    let out = process::run_bounded(
        executable,
        build_sh_invocation(serial, script, &params),
        timeout,
        4096,
        MAX_ERR_BYTES,
    )
    .await?;
    check_mutation_status(out, err_key)
}

fn check_mutation_status(out: ProcessOutput, err_key: &'static str) -> Result<(), BridgeError> {
    match out.exit_code {
        Some(0) => Ok(()),
        Some(17) => Err(BridgeError::new(
            ErrorCode::AlreadyExists,
            "file.remote_exists",
            "destination already exists",
        )),
        Some(22) => Err(BridgeError::invalid_input("file.delete_not_regular_file")),
        _ => Err(map_error(&out.stderr, err_key)),
    }
}

async fn remote_exists(
    executable: &Path,
    serial: &DeviceSerial,
    path: &RemotePath,
) -> Result<bool, BridgeError> {
    let out = process::run_bounded(
        executable,
        build_sh_invocation(
            serial,
            r#"[ -e "$1" ] || [ -L "$1" ]"#,
            &["wda", path.as_str()],
        ),
        Duration::from_secs(15),
        1024,
        1024,
    )
    .await?;
    Ok(out.exit_code == Some(0))
}

async fn run_transfer(
    executable: &Path,
    args: Vec<OsString>,
    err_key: &'static str,
    cancellation: CancellationToken,
    timeout: Duration,
) -> Result<(), BridgeError> {
    let out = process::run_bounded_cancellable(
        executable,
        args,
        TRANSFER_TIMEOUT.max(timeout),
        64 * 1024,
        MAX_ERR_BYTES,
        cancellation,
    )
    .await?;
    if out.exit_code == Some(0) {
        Ok(())
    } else {
        Err(map_error(&out.stderr, err_key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_embedded_single_quotes() {
        assert_eq!(single_quote("it's ok"), "'it'\\''s ok'");
    }

    #[test]
    fn parses_dir_output_and_sorts_dirs_first() {
        let root = RemotePath::new("/sdcard").expect("root");
        let raw = "T\t1000\r\nE\tF\tF\t42|100|-rw-r--r--\tb.txt\r\nE\tD\tD\t4096|200|drwxr-xr-x\ta_dir\r\n";
        let list = parse_dir_output(&root, raw, 1000).expect("list");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "a_dir");
        assert_eq!(list[0].kind, RemoteFileKind::Directory);
        assert_eq!(list[1].name, "b.txt");
        assert_eq!(list[1].size_bytes, Some(42));
    }

    #[test]
    fn rounds_clock_shift_to_15_minutes() {
        assert_eq!(round_quarter_hour_delta(449), 0);
        assert_eq!(round_quarter_hour_delta(450), 900);
        assert_eq!(round_quarter_hour_delta(890), 900);
        assert_eq!(round_quarter_hour_delta(-449), 0);
        assert_eq!(round_quarter_hour_delta(-450), -900);
        assert_eq!(round_quarter_hour_delta(-910), -900);
        assert_eq!(round_quarter_hour_delta(120), 0);
    }

    #[test]
    fn resolves_symlink_target_kinds_and_applies_clock_offset() {
        let root = RemotePath::new("/").expect("root");
        let raw = concat!(
            "T\t1700003600\n",
            "E\tL\tD\t|1700000000|lrw-r--r--\tsdcard\n",
            "E\tL\tF\t12|1700000000|lrwxrwxrwx\tlink.txt\n",
            "E\tL\tO\t||\tbroken\n",
        );
        let list = parse_dir_output(&root, raw, 1_700_000_000).expect("list");
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].name, "broken");
        assert_eq!(list[0].kind, RemoteFileKind::Symlink);
        assert_eq!(list[0].target_kind, Some(RemoteFileKind::Other));
        assert_eq!(list[1].name, "link.txt");
        assert_eq!(list[1].target_kind, Some(RemoteFileKind::File));
        assert_eq!(
            list[1].modified_unix_seconds,
            Some(1_700_000_000 + 3_600)
        );
        assert_eq!(list[2].name, "sdcard");
        assert_eq!(list[2].target_kind, Some(RemoteFileKind::Directory));
    }

    #[test]
    fn builds_single_quoted_shell_invocation() {
        let serial = DeviceSerial::new("a").expect("serial");
        let argv = build_sh_invocation(&serial, r#"test -e "$1""#, &["wda", "/a'b"]);
        assert_eq!(argv.len(), 4);
        assert_eq!(
            argv[3].to_string_lossy(),
            "sh -c 'test -e \"$1\"' 'wda' '/a'\\''b'"
        );
    }
}
