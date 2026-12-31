//! `adb devices`、进程表和设备概况探针的解析。输出格式随 ROM 变化，这里按字段语义取值。

use std::collections::BTreeMap;

use winadb_domain::{
    BridgeError, DeviceDescriptor, DevicePlatform, DeviceSerial, DeviceState, ErrorCode,
    PerformanceMetrics, ProcessInfo,
};

pub fn parse_devices(output: &str) -> Result<Vec<DeviceDescriptor>, BridgeError> {
    let mut devices = Vec::new();
    for raw in output.lines() {
        let line = raw.trim();
        if line.is_empty() || is_devices_banner(line) {
            continue;
        }
        devices.push(parse_device_line(line)?);
    }
    devices.sort_by(|left, right| left.serial.cmp(&right.serial));
    Ok(devices)
}

fn is_devices_banner(line: &str) -> bool {
    line.starts_with("List of devices attached") || line.starts_with('*')
}

fn parse_device_line(line: &str) -> Result<DeviceDescriptor, BridgeError> {
    let mut tokens = line.split_whitespace();
    let serial = tokens
        .next()
        .ok_or_else(|| BridgeError::new(ErrorCode::AdbFailed, "adb.devices.invalid_line", line))?;
    let state = match tokens.next() {
        Some("device") => DeviceState::Online,
        Some("offline") => DeviceState::Offline,
        Some("unauthorized") => DeviceState::Unauthorized,
        _ => DeviceState::Unknown,
    };
    let mut product = None;
    let mut model = None;
    let mut device = None;
    let mut transport_id = None;
    for token in tokens {
        let Some((key, value)) = token.split_once(':') else {
            continue;
        };
        match key {
            "product" => product = Some(value.to_owned()),
            "model" => model = Some(value.replace('_', " ")),
            "device" => device = Some(value.to_owned()),
            "transport_id" => transport_id = value.parse().ok(),
            _ => {}
        }
    }
    Ok(DeviceDescriptor {
        serial: DeviceSerial::new(serial)?,
        state,
        platform: DevicePlatform::Android,
        product,
        model,
        device,
        transport_id,
    })
}

pub fn parse_processes(output: &str) -> Result<Vec<ProcessInfo>, BridgeError> {
    let mut processes = output
        .lines()
        .filter_map(parse_process_line)
        .collect::<Vec<_>>();
    processes.sort_by(|left, right| {
        right
            .cpu_percent
            .unwrap_or(0.0)
            .total_cmp(&left.cpu_percent.unwrap_or(0.0))
            .then(left.pid.cmp(&right.pid))
    });
    Ok(processes)
}

fn parse_process_line(line: &str) -> Option<ProcessInfo> {
    let line = line.trim();
    if line.is_empty() || line.starts_with("PID") || line.starts_with("USER") {
        return None;
    }
    let mut fields = line.split_whitespace();
    let pid = fields.next()?.parse().ok()?;
    let user = fields.next()?.to_owned();
    let state = fields.next()?.to_owned();
    let cpu = parse_percent(fields.next()?);
    let memory = parse_percent(fields.next()?);
    let rss = fields.next()?.parse().ok();
    let name = fields.collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return None;
    }
    Some(ProcessInfo {
        pid,
        user: Some(user).filter(|value| !value.is_empty()),
        state: Some(state).filter(|value| !value.is_empty()),
        cpu_percent: cpu,
        memory_percent: memory,
        resident_memory_kib: rss,
        name,
    })
}

fn parse_percent(value: &str) -> Option<f32> {
    value.strip_suffix('%').unwrap_or(value).parse().ok()
}

pub fn parse_prop_map(output: &str) -> BTreeMap<String, String> {
    let mut props = BTreeMap::new();
    for line in output.lines() {
        let line = line.trim();
        let Some(body) = line.strip_prefix('[') else {
            continue;
        };
        let Some((key, rest)) = body.split_once("]: [") else {
            continue;
        };
        let Some(value) = rest.strip_suffix(']') else {
            continue;
        };
        if !key.is_empty() && !value.is_empty() {
            props.insert(key.to_owned(), value.to_owned());
        }
    }
    props
}

pub fn prop<'a>(props: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    props.get(key).map(String::as_str)
}

pub fn parse_wm_value(output: &str, prefix: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let value = line.trim().strip_prefix(prefix)?.trim();
        (!value.is_empty()).then(|| value.to_owned())
    })
}

pub fn parse_named_u64(output: &str, name: &str) -> Option<u64> {
    output.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim() == name)
            .then(|| value.trim().parse().ok())
            .flatten()
    })
}

pub fn parse_mem_value_kib(output: &str, key: &str) -> Option<u64> {
    parse_named_u64(output, key).or_else(|| {
        output.lines().find_map(|line| {
            let (name, rest) = line.split_once(':')?;
            if name.trim() != key {
                return None;
            }
            rest.split_whitespace().next()?.parse().ok()
        })
    })
}

pub fn parse_mem_total_kib(output: &str) -> Option<u64> {
    parse_mem_value_kib(output, "MemTotal")
}

pub fn parse_storage_kib(output: &str) -> Option<(u64, u64)> {
    output.lines().find_map(|line| {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let mount = *fields.last()?;
        if mount != "/data" || fields.len() < 4 {
            return None;
        }
        Some((fields[1].parse().ok()?, fields[2].parse().ok()?))
    })
}

pub fn parse_load_average_1m(output: &str) -> Option<f32> {
    output
        .lines()
        .find(|line| {
            let mut parts = line.split_whitespace();
            parts
                .next()
                .is_some_and(|value| value.parse::<f32>().is_ok())
                && parts.count() >= 3
                && line.contains('/')
        })
        .and_then(|line| line.split_whitespace().next()?.parse().ok())
}

#[derive(Clone, Copy)]
struct CpuSample {
    total: u64,
    busy: u64,
}

fn parse_cpu_sample(line: &str) -> Option<CpuSample> {
    let mut fields = line.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let ticks = fields
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let idle = *ticks.get(3)?;
    let iowait = ticks.get(4).copied().unwrap_or(0);
    let total = ticks.iter().copied().sum::<u64>();
    Some(CpuSample {
        total,
        busy: total.saturating_sub(idle).saturating_sub(iowait),
    })
}

/// 两次合计 `cpu` 行的差值才是占用率；只有一次快照时不算。
pub fn parse_cpu_usage_from_stat(output: &str) -> Option<f32> {
    let samples = output
        .lines()
        .filter_map(parse_cpu_sample)
        .collect::<Vec<_>>();
    let first = *samples.first()?;
    let last = *samples.last()?;
    if samples.len() < 2 {
        return None;
    }
    let total = last.total.checked_sub(first.total)?;
    let busy = last.busy.checked_sub(first.busy)?;
    (total > 0).then(|| ((busy as f32) * 100.0 / total as f32).clamp(0.0, 100.0))
}

pub fn parse_performance_output(output: &str) -> PerformanceMetrics {
    let storage = parse_storage_kib(output);
    PerformanceMetrics {
        cpu_usage_percent: parse_cpu_usage_from_stat(output),
        load_average_1m: parse_load_average_1m(output),
        memory_total_kib: parse_mem_value_kib(output, "MemTotal"),
        memory_available_kib: parse_mem_value_kib(output, "MemAvailable")
            .or_else(|| parse_mem_value_kib(output, "MemFree")),
        storage_total_kib: storage.map(|pair| pair.0),
        storage_used_kib: storage.map(|pair| pair.1),
        battery_percent: parse_named_u64(output, "level")
            .and_then(|value| u8::try_from(value).ok()),
    }
}

pub fn parse_inet_address(output: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("inet ")?;
        let address = rest.split('/').next()?.split_whitespace().next()?;
        address.contains('.').then(|| address.to_owned())
    })
}

pub fn parse_mac_address(output: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("link/ether ")?;
        let mac = rest.split_whitespace().next()?;
        let parts = mac.split(':').collect::<Vec<_>>();
        (parts.len() == 6 && parts.iter().all(|part| part.len() == 2)).then(|| mac.to_owned())
    })
}

pub fn parse_wifi_ssid(output: &str) -> Option<String> {
    let line = output.lines().find(|line| line.contains("connected to"))?;
    let rest = line.split_once("connected to")?.1.trim();
    let rest = rest.strip_prefix(':').unwrap_or(rest).trim();
    let segment = rest.split(',').next()?.trim();
    let ssid = segment.trim_matches(|ch: char| matches!(ch, '"' | '\'' | '\u{201c}' | '\u{201d}'));
    let ssid = ssid.trim_matches('"');
    (!ssid.is_empty()).then(|| ssid.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_lines_keep_state_and_readable_model() {
        let input = "List of devices attached\nemulator-5554 device product:sdk model:Pixel_8 device:emu transport_id:1\nABC offline transport_id:2\nXYZ unauthorized\n";
        let devices = parse_devices(input).expect("devices");
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0].state, DeviceState::Offline);
        let emulator = devices
            .iter()
            .find(|device| device.serial.as_str() == "emulator-5554")
            .expect("emulator");
        assert_eq!(emulator.model.as_deref(), Some("Pixel 8"));
        assert_eq!(emulator.transport_id, Some(1));
    }

    #[test]
    fn daemon_banner_is_not_a_device() {
        let input = "* daemon started successfully\nList of devices attached\n\n";
        assert!(parse_devices(input).expect("empty").is_empty());
    }

    #[test]
    fn process_table_sorts_busy_rows_first() {
        let output = "PID USER STAT %CPU %MEM RSS NAME\n42 root S 0.5 1.2 128 system_server\n7 user S 12.5 2.0 256 app process\n";
        let processes = parse_processes(output).expect("ps");
        assert_eq!(processes[0].pid, 7);
        assert_eq!(processes[0].name, "app process");
        assert_eq!(processes[1].resident_memory_kib, Some(128));
    }

    #[test]
    fn getprop_dump_skips_blank_values() {
        let props = parse_prop_map(
            "[ro.product.model]: [Pixel 8]\n[ro.build.version.release]: [14]\nnot a prop line\n[empty]: []\n",
        );
        assert_eq!(prop(&props, "ro.product.model"), Some("Pixel 8"));
        assert_eq!(prop(&props, "ro.build.version.release"), Some("14"));
        assert_eq!(prop(&props, "empty"), None);
    }

    #[test]
    fn wm_and_network_probes_read_expected_fields() {
        let size = "Physical size: 1080x2400\nOverride size: 900x2000\n";
        assert_eq!(
            parse_wm_value(size, "Physical size:").as_deref(),
            Some("1080x2400")
        );
        assert_eq!(parse_wm_value("Physical size:", "Physical size:"), None);
        let addr = "    inet 172.16.1.15/24 brd 172.16.1.255 scope global wlan0\n    inet6 fe80::1/64 scope link\n";
        assert_eq!(parse_inet_address(addr).as_deref(), Some("172.16.1.15"));
        assert_eq!(parse_inet_address("    inet6 fe80::1/64\n"), None);
        let link = "    link/ether 00:db:8d:66:14:0a brd ff:ff:ff:ff:ff:ff\n";
        assert_eq!(
            parse_mac_address(link).as_deref(),
            Some("00:db:8d:66:14:0a")
        );
        assert_eq!(parse_mac_address("    link/ether short\n"), None);
    }

    #[test]
    fn wifi_status_unwraps_quoted_ssid() {
        assert_eq!(
            parse_wifi_ssid("Wifi is connected to \"lab-net\", Wi-Fi is Full").as_deref(),
            Some("lab-net")
        );
        assert_eq!(
            parse_wifi_ssid("Wifi is connected to \"\"lab-net\"\"").as_deref(),
            Some("lab-net")
        );
        assert_eq!(
            parse_wifi_ssid("Wifi is connected to: bare-net, …").as_deref(),
            Some("bare-net")
        );
        assert_eq!(parse_wifi_ssid("Wifi is disabled"), None);
    }

    #[test]
    fn cpu_usage_needs_two_aggregate_samples() {
        let output = "cpu  100 0 100 700 0 0 0 0\ncpu0 50 0 50 350 0 0 0 0\n\
                      cpu  200 0 200 1100 100 0 0 0\n";
        let percent = parse_cpu_usage_from_stat(output).expect("cpu");
        assert!((percent - 28.57).abs() < 0.01);
        assert_eq!(parse_cpu_usage_from_stat("cpu  1 2 3 4 5 6 7 8\n"), None);
    }

    #[test]
    fn combined_performance_probe_reads_each_section() {
        let output = "0.42 0.30 0.25 1/1234 5678\n\
                      cpu  100 0 100 700 0 0 0 0\n\
                      MemTotal:       5944320 kB\n\
                      MemAvailable:   2097152 kB\n\
                      Current Battery Service state:\n  level: 84\n\
                      Filesystem     1K-blocks     Used Available Use% Mounted on\n\
                      /dev/block/dm-12  5944320 2254438   3689882  38% /data\n\
                      cpu  160 0 160 1100 100 0 0 0\n";
        let metrics = parse_performance_output(output);
        assert!((metrics.cpu_usage_percent.unwrap() - 19.35).abs() < 0.01);
        assert_eq!(metrics.load_average_1m, Some(0.42));
        assert_eq!(metrics.memory_total_kib, Some(5_944_320));
        assert_eq!(metrics.battery_percent, Some(84));
        assert_eq!(metrics.storage_used_kib, Some(2_254_438));
    }

    #[test]
    fn battery_and_memory_helpers_accept_dumpsys_spacing() {
        assert_eq!(parse_named_u64(" level: 87\n", "level"), Some(87));
        assert_eq!(parse_mem_total_kib("MemTotal: 123456 kB\n"), Some(123_456));
        assert_eq!(
            parse_storage_kib(
                "Filesystem 1K-blocks Used Available Use% Mounted on\n/dev/a 1000 250 750 25% /data\n"
            ),
            Some((1000, 250))
        );
    }
}
