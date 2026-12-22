use std::{ffi::OsString, path::Path, time::Duration};

use winadb_domain::{BridgeError, DeviceSerial, ErrorCode};

use crate::process::run_bounded;

const CAPTURE_BUDGET: Duration = Duration::from_secs(10);
const PNG_CAP: usize = 32 * 1024 * 1024;
const STDERR_CAP: usize = 64 * 1024;
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

pub(crate) fn screenshot_arguments(serial: &DeviceSerial) -> Vec<OsString> {
    AdbExecOut::screencap_png(serial).into_args()
}

struct AdbExecOut {
    serial: String,
    remote: Vec<&'static str>,
}

impl AdbExecOut {
    fn screencap_png(serial: &DeviceSerial) -> Self {
        Self {
            serial: serial.as_str().to_owned(),
            remote: vec!["screencap", "-p"],
        }
    }

    fn into_args(self) -> Vec<OsString> {
        let mut args = vec![
            OsString::from("-s"),
            OsString::from(self.serial),
            OsString::from("exec-out"),
        ];
        args.extend(self.remote.into_iter().map(OsString::from));
        args
    }
}

pub(crate) async fn capture_screenshot(
    executable: &Path,
    serial: &DeviceSerial,
) -> Result<Vec<u8>, BridgeError> {
    let output = run_bounded(
        executable,
        screenshot_arguments(serial),
        CAPTURE_BUDGET,
        PNG_CAP,
        STDERR_CAP,
    )
    .await?;
    png_from_capture(output.exit_code, output.stdout, &output.stderr)
}

fn png_from_capture(
    exit_code: Option<i32>,
    stdout: Vec<u8>,
    stderr: &[u8],
) -> Result<Vec<u8>, BridgeError> {
    if exit_code != Some(0) {
        return Err(BridgeError::new(
            ErrorCode::AdbFailed,
            "screenshot.capture_failed",
            stderr_or_exit(stderr, exit_code),
        ));
    }
    if !looks_like_png(&stdout) {
        return Err(BridgeError::new(
            ErrorCode::AdbFailed,
            "screenshot.invalid_png",
            "screencap did not return a PNG image",
        ));
    }
    Ok(stdout)
}

fn looks_like_png(bytes: &[u8]) -> bool {
    bytes.len() >= PNG_MAGIC.len() && bytes[..PNG_MAGIC.len()] == PNG_MAGIC
}

fn stderr_or_exit(stderr: &[u8], code: Option<i32>) -> String {
    let message = String::from_utf8_lossy(stderr).trim().to_owned();
    if message.is_empty() {
        match code {
            Some(value) => format!("adb exited with {value}"),
            None => "adb exited with unknown".to_owned(),
        }
    } else {
        message
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_argv_uses_exec_out_screencap() {
        let serial = DeviceSerial::new("ABC123").expect("valid serial");
        assert_eq!(
            screenshot_arguments(&serial),
            ["-s", "ABC123", "exec-out", "screencap", "-p"]
                .into_iter()
                .map(OsString::from)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn png_magic_is_checked_on_raw_bytes() {
        let mut png = PNG_MAGIC.to_vec();
        png.extend_from_slice(&[0, 13, 10, 255]);
        assert!(looks_like_png(&png));
        assert!(!looks_like_png(b"not a png"));
        let accepted = png_from_capture(Some(0), png.clone(), b"").expect("png");
        assert_eq!(accepted, png);
        let rejected = png_from_capture(Some(0), b"JFIF".to_vec(), b"").expect_err("not png");
        assert_eq!(rejected.message_key, "screenshot.invalid_png");
    }
}
