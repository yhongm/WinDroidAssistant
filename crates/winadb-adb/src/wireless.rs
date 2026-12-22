use std::{ffi::OsString, path::Path, time::Duration};

use winadb_domain::{BridgeError, DeviceSerial, ErrorCode, MdnsService};

const PAIR_BUDGET: Duration = Duration::from_secs(30);
const TCPIP_BUDGET: Duration = Duration::from_secs(15);
const MDNS_BUDGET: Duration = Duration::from_secs(10);
const STDOUT_CAP: usize = 64 * 1024;
const STDERR_CAP: usize = 16 * 1024;

pub async fn pair(executable: &Path, host: &str, port: u16, code: &str) -> Result<(), BridgeError> {
    let host = host.trim();
    let code = code.trim();
    validate_pair_input(host, code)?;
    let target = format!("{host}:{port}");
    let output = crate::process::run_bounded(
        executable,
        vec![
            OsString::from("pair"),
            OsString::from(target),
            OsString::from(code),
        ],
        PAIR_BUDGET,
        STDOUT_CAP,
        STDERR_CAP,
    )
    .await?;
    interpret_pair(&output)
}

fn validate_pair_input(host: &str, code: &str) -> Result<(), BridgeError> {
    if host.is_empty() || !pairing_code_ok(code) {
        return Err(BridgeError::new(
            ErrorCode::InvalidInput,
            "wireless.pair_invalid",
            if host.is_empty() {
                "empty host"
            } else {
                "pairing code must be 6-8 digits"
            },
        ));
    }
    Ok(())
}

fn pairing_code_ok(code: &str) -> bool {
    matches!(code.len(), 6..=8) && code.bytes().all(|byte| byte.is_ascii_digit())
}

fn interpret_pair(output: &crate::process::ProcessOutput) -> Result<(), BridgeError> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    if stdout.to_ascii_lowercase().contains("successfully paired") {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = join_streams(stdout.trim(), stderr.trim());
    Err(BridgeError::new(
        ErrorCode::AdbFailed,
        "adb.pair_failed",
        detail,
    ))
}

fn join_streams(stdout: &str, stderr: &str) -> String {
    match (stdout.is_empty(), stderr.is_empty()) {
        (true, true) => String::new(),
        (false, true) => stdout.to_owned(),
        (true, false) => stderr.to_owned(),
        (false, false) => format!("{stdout} — {stderr}"),
    }
}

pub async fn enable_tcpip(
    executable: &Path,
    serial: &DeviceSerial,
    port: u16,
) -> Result<(), BridgeError> {
    let output = crate::process::run_bounded(
        executable,
        vec![
            OsString::from("-s"),
            OsString::from(serial.as_str()),
            OsString::from("tcpip"),
            OsString::from(port.to_string()),
        ],
        TCPIP_BUDGET,
        STDOUT_CAP,
        STDERR_CAP,
    )
    .await?;
    interpret_tcpip(&output)
}

fn interpret_tcpip(output: &crate::process::ProcessOutput) -> Result<(), BridgeError> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    if stdout
        .to_ascii_lowercase()
        .contains("restarting in tcp mode")
    {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(BridgeError::new(
        ErrorCode::AdbFailed,
        "adb.tcpip_failed",
        if stdout.trim().is_empty() {
            stderr.trim().to_owned()
        } else {
            stdout.trim().to_owned()
        },
    ))
}

/// Parses `adb mdns services`. Primary shape is `name<TAB>type<TAB>address`.
/// Some daemons pad with spaces, so a three-token fallback is accepted when
/// the middle token looks like an mDNS type and the last token has a port.
pub fn parse_mdns_services(output: &str) -> Vec<MdnsService> {
    let mut services = Vec::new();
    for raw in output.lines() {
        if let Some(service) = parse_mdns_line(raw) {
            services.push(service);
        }
    }
    services
}

fn parse_mdns_line(raw: &str) -> Option<MdnsService> {
    let line = raw.trim();
    if line.is_empty() || line.starts_with("List of ") {
        return None;
    }
    if let Some(service) = parse_tab_mdns(line) {
        return Some(service);
    }
    parse_spaced_mdns(line)
}

fn parse_tab_mdns(line: &str) -> Option<MdnsService> {
    if !line.contains('\t') {
        return None;
    }
    let mut columns = line.split('\t').map(str::trim);
    let name = columns.next().filter(|value| !value.is_empty())?;
    let service_type = columns.next().filter(|value| !value.is_empty())?;
    let address = columns.next().filter(|value| !value.is_empty())?;
    Some(MdnsService {
        name: name.to_owned(),
        service_type: service_type.to_owned(),
        address: address.to_owned(),
    })
}

fn parse_spaced_mdns(line: &str) -> Option<MdnsService> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.len() < 3 {
        return None;
    }
    let address = tokens[tokens.len() - 1];
    let service_type = tokens[tokens.len() - 2];
    if !service_type.contains("._tcp") || !address.contains(':') {
        return None;
    }
    let name = tokens[..tokens.len() - 2].join(" ");
    if name.is_empty() {
        return None;
    }
    Some(MdnsService {
        name,
        service_type: service_type.to_owned(),
        address: address.to_owned(),
    })
}

pub async fn mdns_services(executable: &Path) -> Result<Vec<MdnsService>, BridgeError> {
    let output = crate::process::run_bounded(
        executable,
        vec![OsString::from("mdns"), OsString::from("services")],
        MDNS_BUDGET,
        STDOUT_CAP,
        STDERR_CAP,
    )
    .await?;
    Ok(parse_mdns_services(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mdns_parser_reads_tab_rows_and_skips_header() {
        let services = parse_mdns_services(
            "List of discovered mdns services\r\n\
             Pixel_8\t_adb-tls-connect._tcp\t192.168.1.20:5555\r\n\
             \r\n\
             pairing-abc\t_adb-tls-pairing._tcp\t192.168.1.20:41234\r\n",
        );
        assert_eq!(
            services,
            vec![
                MdnsService {
                    name: "Pixel_8".to_owned(),
                    service_type: "_adb-tls-connect._tcp".to_owned(),
                    address: "192.168.1.20:5555".to_owned(),
                },
                MdnsService {
                    name: "pairing-abc".to_owned(),
                    service_type: "_adb-tls-pairing._tcp".to_owned(),
                    address: "192.168.1.20:41234".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn mdns_parser_accepts_space_padded_rows() {
        let services = parse_mdns_services("Living Room  _adb-tls-connect._tcp  10.0.0.8:5555\n");
        assert_eq!(services.len(), 1);
        assert_eq!(services[0].name, "Living Room");
        assert_eq!(services[0].address, "10.0.0.8:5555");
    }

    #[test]
    fn mdns_parser_tolerates_empty_output() {
        assert!(parse_mdns_services("List of discovered mdns services\n").is_empty());
        assert!(parse_mdns_services("").is_empty());
    }

    #[test]
    fn pair_success_line_is_accepted() {
        let output = crate::process::ProcessOutput {
            stdout: b"Successfully paired to 192.168.1.20:41234".to_vec(),
            stderr: Vec::new(),
            exit_code: Some(0),
        };
        assert!(interpret_pair(&output).is_ok());
    }

    #[test]
    fn pair_failure_keeps_stderr() {
        let output = crate::process::ProcessOutput {
            stdout: Vec::new(),
            stderr: b"error: protocol fault".to_vec(),
            exit_code: Some(1),
        };
        let error = interpret_pair(&output).expect_err("must fail");
        assert_eq!(error.message_key, "adb.pair_failed");
        assert!(error.detail.contains("protocol fault"));
    }

    #[test]
    fn tcpip_restart_line_is_accepted() {
        let output = crate::process::ProcessOutput {
            stdout: b"restarting in TCP mode port: 5555".to_vec(),
            stderr: Vec::new(),
            exit_code: Some(0),
        };
        assert!(interpret_tcpip(&output).is_ok());
    }

    #[test]
    fn pair_rejects_bad_host_and_code_before_spawn() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let missing_host = runtime.block_on(pair(std::path::Path::new("adb"), " ", 5555, "123456"));
        assert_eq!(
            missing_host.expect_err("must fail").message_key,
            "wireless.pair_invalid"
        );
        let short_code = runtime.block_on(pair(
            std::path::Path::new("adb"),
            "192.168.1.20",
            5555,
            "12345",
        ));
        assert_eq!(
            short_code.expect_err("must fail").message_key,
            "wireless.pair_invalid"
        );
    }

    #[test]
    fn pairing_codes_are_six_to_eight_digits() {
        assert!(pairing_code_ok("123456"));
        assert!(pairing_code_ok("12345678"));
        assert!(!pairing_code_ok("12345"));
        assert!(!pairing_code_ok("123456789"));
        assert!(!pairing_code_ok("12345a"));
        assert!(!pairing_code_ok(""));
    }
}
