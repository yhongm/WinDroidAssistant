use std::{ffi::OsString, path::Path, time::Duration};

use winadb_domain::{BridgeError, DeviceSerial, ErrorCode};

use crate::process::run_bounded;

const MAX_PNG_BYTES: usize = 32 * 1024 * 1024;
const MAX_ERR_BYTES: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);
const PNG_SIGNATURE: &[u8] = &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

pub(crate) fn screenshot_arguments(serial: &DeviceSerial) -> Vec<OsString> {
    ["-s", serial.as_str(), "exec-out", "screencap", "-p"]
        .into_iter()
        .map(OsString::from)
        .collect()
}

pub(crate) async fn capture_screenshot(
    executable: &Path,
    serial: &DeviceSerial,
) -> Result<Vec<u8>, BridgeError> {
    let res = run_bounded(
        executable,
        screenshot_arguments(serial),
        TIMEOUT,
        MAX_PNG_BYTES,
        MAX_ERR_BYTES,
    )
    .await?;

    match res.exit_code {
        Some(0) if res.stdout.starts_with(PNG_SIGNATURE) => Ok(res.stdout),
        Some(0) => Err(BridgeError::new(
            ErrorCode::AdbFailed,
            "screenshot.invalid_png",
            "device output lacks PNG signature",
        )),
        code => {
            let err_text = String::from_utf8_lossy(&res.stderr);
            let trimmed = err_text.trim();
            let detail = if trimmed.is_empty() {
                format!("screencap failed (status={code:?})")
            } else {
                trimmed.to_owned()
            };
            Err(BridgeError::new(
                ErrorCode::AdbFailed,
                "screenshot.capture_failed",
                detail,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_exec_out_png_argv() {
        let s = DeviceSerial::new("DEV-01").expect("serial");
        let argv: Vec<String> = screenshot_arguments(&s)
            .into_iter()
            .map(|x| x.to_string_lossy().into_owned())
            .collect();
        assert_eq!(argv, vec!["-s", "DEV-01", "exec-out", "screencap", "-p"]);
    }

    #[test]
    fn validates_png_header_constant() {
        assert_eq!(PNG_SIGNATURE.len(), 8);
        assert!(PNG_SIGNATURE.starts_with(b"\x89PNG"));
    }
}
