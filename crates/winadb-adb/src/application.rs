use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    path::Path,
    time::Duration,
};

use winadb_domain::{
    ApplicationDetails, ApplicationRecord, BridgeError, DeviceSerial, ErrorCode, PackageName,
};

use crate::process::{ProcessOutput, run_bounded};

pub const LIST_THIRD_PARTY: &[&str] = &["pm", "list", "packages", "-3"];
pub const LIST_SYSTEM: &[&str] = &["pm", "list", "packages", "-s"];
pub const LIST_DISABLED: &[&str] = &["pm", "list", "packages", "-d"];

const MAX_PERMISSIONS: usize = 256;
const INSTALL_TIMEOUT: Duration = Duration::from_secs(300);

pub fn parse_package_names(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| line.trim().strip_prefix("package:"))
        .filter_map(|rest| rest.split(|c: char| c == '=' || c.is_whitespace()).next())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn parse_applications(
    third_party: &str,
    system: &str,
    disabled: &str,
) -> Vec<ApplicationRecord> {
    let sys_set: BTreeSet<String> = parse_package_names(system).into_iter().collect();
    let disabled_set: BTreeSet<String> = parse_package_names(disabled).into_iter().collect();

    let mut by_name: BTreeMap<String, ApplicationRecord> = BTreeMap::new();
    for raw in parse_package_names(system)
        .into_iter()
        .chain(parse_package_names(third_party))
    {
        if by_name.contains_key(&raw) {
            continue;
        }
        let Ok(pkg) = PackageName::new(raw.clone()) else {
            continue;
        };
        let is_system = sys_set.contains(&raw);
        let is_disabled = disabled_set.contains(&raw);
        by_name.insert(
            raw,
            ApplicationRecord {
                package: pkg,
                system: is_system,
                disabled: is_disabled,
            },
        );
    }

    let mut third_group = Vec::new();
    let mut sys_group = Vec::new();
    for rec in by_name.into_values() {
        if rec.system {
            sys_group.push(rec);
        } else {
            third_group.push(rec);
        }
    }
    third_group.extend(sys_group);
    third_group
}

pub fn parse_application_details(package: &PackageName, output: &str) -> ApplicationDetails {
    let mut details = ApplicationDetails {
        package: package.clone(),
        version_name: None,
        version_code: None,
        min_sdk: None,
        target_sdk: None,
        first_install_time: None,
        last_update_time: None,
        installer: None,
        apk_path: None,
        permissions: Vec::new(),
    };

    let block = slice_package_block(package.as_str(), output);
    let mut reading_perms = false;

    for raw in block.lines() {
        let line = raw.trim();
        if line.eq_ignore_ascii_case("requested permissions:") {
            reading_perms = true;
            continue;
        }
        if reading_perms {
            let is_perm = !line.is_empty() && line.contains('.') && !line.contains([' ', '=']);
            if is_perm {
                if details.permissions.len() < MAX_PERMISSIONS {
                    details.permissions.push(line.to_owned());
                }
                continue;
            }
            reading_perms = false;
        }

        if let Some((k, v)) = line.split_once('=') {
            let val = v.trim();
            match k.trim() {
                "versionName" if !val.is_empty() => details.version_name = Some(val.to_owned()),
                "firstInstallTime" if !val.is_empty() => {
                    details.first_install_time = Some(val.to_owned())
                }
                "lastUpdateTime" if !val.is_empty() => {
                    details.last_update_time = Some(val.to_owned())
                }
                "installerPackageName" if !val.is_empty() => {
                    details.installer = Some(val.to_owned())
                }
                "codePath" if !val.is_empty() && details.apk_path.is_none() => {
                    details.apk_path = Some(val.to_owned())
                }
                _ => {
                    for tok in line.split_whitespace() {
                        if let Some(num) = tok.strip_prefix("versionCode=") {
                            details.version_code = details.version_code.or_else(|| num.parse().ok());
                        } else if let Some(num) = tok.strip_prefix("minSdk=") {
                            details.min_sdk = details.min_sdk.or_else(|| num.parse().ok());
                        } else if let Some(num) = tok.strip_prefix("targetSdk=") {
                            details.target_sdk = details.target_sdk.or_else(|| num.parse().ok());
                        }
                    }
                }
            }
        }
    }

    details
}

fn slice_package_block<'a>(pkg_name: &str, dump: &'a str) -> &'a str {
    let header = format!("Package [{pkg_name}]");
    let Some(idx) = dump.find(&header) else {
        return dump;
    };
    let slice = &dump[idx..];
    let body_offset = slice.find('\n').map_or(slice.len(), |n| n + 1);
    match slice[body_offset..].find("\n  Package [") {
        Some(end) => &slice[..body_offset + end],
        None => slice,
    }
}

pub async fn install_apk(
    executable: &Path,
    serial: &DeviceSerial,
    apk_path: &Path,
    max_output_bytes: usize,
) -> Result<(), BridgeError> {
    let args = vec![
        OsString::from("-s"),
        OsString::from(serial.as_str()),
        OsString::from("install"),
        OsString::from("-r"),
        apk_path.as_os_str().to_owned(),
    ];
    let out = run_bounded(
        executable,
        args,
        INSTALL_TIMEOUT,
        max_output_bytes,
        max_output_bytes,
    )
    .await?;
    check_install_output(&out)
}

fn check_install_output(out: &ProcessOutput) -> Result<(), BridgeError> {
    let stdout = String::from_utf8_lossy(&out.stdout);
    if stdout
        .lines()
        .any(|l| l.trim().eq_ignore_ascii_case("success"))
    {
        return Ok(());
    }

    if let Some(reason) = stdout.lines().find_map(|l| {
        l.trim()
            .strip_prefix("Failure")
            .map(str::trim)
            .filter(|r| !r.is_empty() && *r != "[]")
            .map(str::to_owned)
    }) {
        return Err(BridgeError::new(
            ErrorCode::AdbFailed,
            "applications.install_failed",
            reason,
        ));
    }

    let stderr = String::from_utf8_lossy(&out.stderr);
    let err_trimmed = stderr.trim();
    if !err_trimmed.is_empty() && !err_trimmed.ends_with(':') {
        return Err(BridgeError::new(
            ErrorCode::AdbFailed,
            "applications.install_failed",
            err_trimmed.to_owned(),
        ));
    }

    Err(BridgeError::new(
        ErrorCode::AdbFailed,
        "applications.install_no_reason",
        "apk installation aborted without a reason",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_package_rows_and_orders_third_party_first() {
        let apps = parse_applications(
            "package:com.z.app=1001\npackage:com.android.sys\npackage:com.a.app\n",
            "package:com.android.sys\n",
            "package:com.z.app\n",
        );
        let ids: Vec<_> = apps.iter().map(|a| a.package.as_str()).collect();
        assert_eq!(ids, vec!["com.a.app", "com.z.app", "com.android.sys"]);
        assert!(!apps[0].disabled);
        assert!(apps[1].disabled);
        assert!(apps[2].system);
    }

    #[test]
    fn parses_dumpsys_details_and_permissions() {
        let pkg = PackageName::new("com.demo.app").expect("pkg");
        let dump = "\
  Package [com.demo.app] (abc):
    codePath=/data/app/demo
    versionCode=12 minSdk=24 targetSdk=34
    versionName=1.2.0
    firstInstallTime=2025-01-01 00:00:00
    lastUpdateTime=2025-02-01 00:00:00
    installerPackageName=com.android.vending
    requested permissions:
      android.permission.INTERNET
  Package [com.other.app] (def):
    versionName=9.9.9
";
        let d = parse_application_details(&pkg, dump);
        assert_eq!(d.version_name.as_deref(), Some("1.2.0"));
        assert_eq!(d.version_code, Some(12));
        assert_eq!(d.min_sdk, Some(24));
        assert_eq!(d.target_sdk, Some(34));
        assert_eq!(d.permissions, vec!["android.permission.INTERNET"]);
    }

    #[test]
    fn classifies_install_results() {
        let ok = ProcessOutput {
            stdout: b"Performing Streamed Install\nSuccess\n".to_vec(),
            stderr: Vec::new(),
            exit_code: Some(0),
        };
        assert!(check_install_output(&ok).is_ok());

        let fail_no_reason = ProcessOutput {
            stdout: Vec::new(),
            stderr: b"adb: failed to install demo.apk:".to_vec(),
            exit_code: Some(1),
        };
        assert_eq!(
            check_install_output(&fail_no_reason)
                .expect_err("err")
                .message_key,
            "applications.install_no_reason"
        );

        let empty_brackets = ProcessOutput {
            stdout: b"Failure []\n".to_vec(),
            stderr: Vec::new(),
            exit_code: Some(1),
        };
        assert_eq!(
            check_install_output(&empty_brackets)
                .expect_err("empty brackets")
                .message_key,
            "applications.install_no_reason"
        );

        let failure_reason = ProcessOutput {
            stdout: b"Performing Streamed Install\nFailure [INSTALL_FAILED_ALREADY_EXISTS]\n".to_vec(),
            stderr: Vec::new(),
            exit_code: Some(1),
        };
        let err = check_install_output(&failure_reason).expect_err("failure reason");
        assert_eq!(err.message_key, "applications.install_failed");
        assert!(err.detail.contains("INSTALL_FAILED_ALREADY_EXISTS"));
    }

    #[test]
    fn updated_system_app_keeps_system_flag_and_ignores_noise() {
        let apps = parse_applications(
            "package:com.android.webview\nnot a package line\n",
            "package:com.android.webview\n",
            "",
        );
        assert_eq!(apps.len(), 1);
        assert!(apps[0].system);
        assert!(parse_package_names("").is_empty());
    }

    #[test]
    fn unrecognized_dumpsys_returns_empty_details() {
        let pkg = PackageName::new("com.empty.app").expect("pkg");
        let d = parse_application_details(&pkg, "DUMP OF SERVICE package:\n(empty)\n");
        assert_eq!(d.package, pkg);
        assert!(d.version_name.is_none());
        assert!(d.version_code.is_none());
        assert!(d.min_sdk.is_none());
        assert!(d.target_sdk.is_none());
        assert!(d.apk_path.is_none());
        assert!(d.permissions.is_empty());
    }
}
