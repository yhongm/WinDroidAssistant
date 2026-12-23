use std::{ffi::OsString, path::Path, time::Duration};

use winadb_domain::{BridgeError, DeviceSerial, ErrorCode, MdnsService};

use crate::process::{ProcessOutput, run_bounded};

const MAX_OUT: usize = 64 * 1024;
const MAX_ERR: usize = 16 * 1024;
const PAIR_TIMEOUT: Duration = Duration::from_secs(30);
const TCPIP_TIMEOUT: Duration = Duration::from_secs(15);
const MDNS_TIMEOUT: Duration = Duration::from_secs(10);

fn combine_output(out: &ProcessOutput) -> String {
    let a = String::from_utf8_lossy(&out.stdout);
    let b = String::from_utf8_lossy(&out.stderr);
    let a = a.trim();
    let b = b.trim();
    if !a.is_empty() && !b.is_empty() {
        format!("{a} | {b}")
    } else if !a.is_empty() {
        a.to_owned()
    } else {
        b.to_owned()
    }
}

fn is_valid_code(code: &str) -> bool {
    (6..=8).contains(&code.len()) && code.chars().all(|c| c.is_ascii_digit())
}

pub async fn pair(executable: &Path, host: &str, port: u16, code: &str) -> Result<(), BridgeError> {
    let (host, code) = (host.trim(), code.trim());
    if host.is_empty() || !is_valid_code(code) {
        let reason = if host.is_empty() {
            "host is required"
        } else {
            "pairing code must contain 6 to 8 digits"
        };
        return Err(BridgeError::new(
            ErrorCode::InvalidInput,
            "wireless.pair_invalid",
            reason,
        ));
    }

    let args = vec![
        OsString::from("pair"),
        OsString::from(format!("{host}:{port}")),
        OsString::from(code),
    ];
    let out = run_bounded(executable, args, PAIR_TIMEOUT, MAX_OUT, MAX_ERR).await?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if stdout.to_ascii_lowercase().contains("successfully paired") {
        Ok(())
    } else {
        Err(BridgeError::new(
            ErrorCode::AdbFailed,
            "adb.pair_failed",
            combine_output(&out),
        ))
    }
}

pub async fn enable_tcpip(
    executable: &Path,
    serial: &DeviceSerial,
    port: u16,
) -> Result<(), BridgeError> {
    let args = vec![
        OsString::from("-s"),
        OsString::from(serial.as_str()),
        OsString::from("tcpip"),
        OsString::from(port.to_string()),
    ];
    let out = run_bounded(executable, args, TCPIP_TIMEOUT, MAX_OUT, MAX_ERR).await?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if stdout
        .to_ascii_lowercase()
        .contains("restarting in tcp mode")
    {
        Ok(())
    } else {
        Err(BridgeError::new(
            ErrorCode::AdbFailed,
            "adb.tcpip_failed",
            combine_output(&out),
        ))
    }
}

pub async fn mdns_services(executable: &Path) -> Result<Vec<MdnsService>, BridgeError> {
    let args = vec![OsString::from("mdns"), OsString::from("services")];
    let out = run_bounded(executable, args, MDNS_TIMEOUT, MAX_OUT, MAX_ERR).await?;
    Ok(parse_mdns_services(&String::from_utf8_lossy(&out.stdout)))
}

pub fn parse_mdns_services(raw_output: &str) -> Vec<MdnsService> {
    raw_output
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("List of "))
        .filter_map(decode_mdns_entry)
        .collect()
}

fn decode_mdns_entry(line: &str) -> Option<MdnsService> {
    if line.contains('\t') {
        let mut fields = line.split('\t').map(str::trim);
        let name = fields.next().filter(|s| !s.is_empty())?;
        let service_type = fields.next().filter(|s| !s.is_empty())?;
        let address = fields.next().filter(|s| !s.is_empty())?;
        return Some(MdnsService {
            name: name.to_owned(),
            service_type: service_type.to_owned(),
            address: address.to_owned(),
        });
    }

    let parts: Vec<&str> = line.split_whitespace().collect();
    let (&addr, rest) = parts.split_last()?;
    let (&svc_type, name_parts) = rest.split_last()?;
    if name_parts.is_empty() || !svc_type.contains("._tcp") || !addr.contains(':') {
        return None;
    }
    Some(MdnsService {
        name: name_parts.join(" "),
        service_type: svc_type.to_owned(),
        address: addr.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tab_and_space_mdns_entries() {
        let input = "\
List of discovered mdns services
Phone\t_adb-tls-connect._tcp\t192.168.1.5:33333
Living Room _adb-tls-pairing._tcp 192.168.1.5:44444
invalid line
";
        let list = parse_mdns_services(input);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].address, "192.168.1.5:33333");
        assert_eq!(list[1].name, "Living Room");
        assert_eq!(list[1].service_type, "_adb-tls-pairing._tcp");
    }

    #[test]
    fn validates_pairing_code_bounds() {
        assert!(is_valid_code("123456"));
        assert!(is_valid_code("99999999"));
        assert!(!is_valid_code("12345"));
        assert!(!is_valid_code("123456789"));
        assert!(!is_valid_code("12a456"));
        assert!(!is_valid_code(""));
    }

    #[test]
    fn mdns_parser_handles_empty_and_header_only_outputs() {
        assert!(parse_mdns_services("").is_empty());
        assert!(parse_mdns_services("List of discovered mdns services\r\n").is_empty());
    }

    #[tokio::test]
    async fn pair_rejects_invalid_host_and_code_before_spawning() {
        let missing_host = pair(Path::new("adb"), "   ", 5555, "123456")
            .await
            .expect_err("missing host");
        assert_eq!(missing_host.message_key, "wireless.pair_invalid");

        let bad_code = pair(Path::new("adb"), "192.168.1.20", 5555, "12345")
            .await
            .expect_err("short code");
        assert_eq!(bad_code.message_key, "wireless.pair_invalid");
    }
}
