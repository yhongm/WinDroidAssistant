use std::collections::{BTreeSet, HashMap};

use winadb_domain::{
    ApplicationDetails, ApplicationRecord, BridgeError, DeviceSerial, ErrorCode, PackageName,
};

/// `pm list packages -3`: third-party packages only.
pub const LIST_THIRD_PARTY: &[&str] = &["pm", "list", "packages", "-3"];
/// `pm list packages -s`: system packages only.
pub const LIST_SYSTEM: &[&str] = &["pm", "list", "packages", "-s"];
/// `pm list packages -d`: disabled packages only.
pub const LIST_DISABLED: &[&str] = &["pm", "list", "packages", "-d"];

const PERMISSION_CAP: usize = 256;
const INSTALL_BUDGET: std::time::Duration = std::time::Duration::from_secs(300);

/// Pulls `package:` names from `pm list packages`, including `name=uid` rows.
pub fn parse_package_names(output: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in output.lines() {
        if let Some(name) = package_token(line) {
            names.push(name);
        }
    }
    names
}

fn package_token(line: &str) -> Option<String> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("package:")?;
    let name = rest.split(['=', ' ', '\t']).next()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// Merges the three `pm list packages` filters into one snapshot.
///
/// `-s` is applied first so an updated system package that also appears in
/// `-3` stays classified as system. Third-party rows sort ahead of system
/// rows; names are alphabetical inside each group.
pub fn parse_applications(
    third_party: &str,
    system: &str,
    disabled: &str,
) -> Vec<ApplicationRecord> {
    let system_names = valid_packages(system);
    let third_names = valid_packages(third_party);
    let disabled_names: BTreeSet<String> = parse_package_names(disabled).into_iter().collect();

    let mut records = HashMap::<String, ApplicationRecord>::new();
    for package in system_names {
        records.insert(
            package.as_str().to_owned(),
            ApplicationRecord {
                package,
                system: true,
                disabled: false,
            },
        );
    }
    for package in third_names {
        records
            .entry(package.as_str().to_owned())
            .or_insert(ApplicationRecord {
                package,
                system: false,
                disabled: false,
            });
    }
    for (name, record) in &mut records {
        if disabled_names.contains(name) {
            record.disabled = true;
        }
    }

    let mut list: Vec<ApplicationRecord> = records.into_values().collect();
    list.sort_by(|left, right| {
        left.system
            .cmp(&right.system)
            .then_with(|| left.package.cmp(&right.package))
    });
    list
}

fn valid_packages(output: &str) -> Vec<PackageName> {
    parse_package_names(output)
        .into_iter()
        .filter_map(|name| PackageName::new(name).ok())
        .collect()
}

pub fn parse_application_details(package: &PackageName, output: &str) -> ApplicationDetails {
    let mut details = blank_details(package);
    let section = package_section(package, output);
    let mut in_permissions = false;
    for line in section.lines() {
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case("requested permissions:") {
            in_permissions = true;
            continue;
        }
        if in_permissions {
            if permission_line(trimmed) {
                if details.permissions.len() < PERMISSION_CAP {
                    details.permissions.push(trimmed.to_owned());
                }
                continue;
            }
            in_permissions = false;
        }
        absorb_detail_line(&mut details, trimmed);
    }
    details
}

fn package_section<'a>(package: &PackageName, output: &'a str) -> &'a str {
    let marker = format!("Package [{}]", package.as_str());
    let Some(start) = output.find(&marker) else {
        return output;
    };
    let rest = &output[start..];
    let after_header = rest.find('\n').map(|index| index + 1).unwrap_or(rest.len());
    let tail = &rest[after_header..];
    match tail.find("\n  Package [") {
        Some(end) => &rest[..after_header + end],
        None => rest,
    }
}

fn absorb_detail_line(details: &mut ApplicationDetails, line: &str) {
    if let Some(value) = keyed(line, "versionName=") {
        details.version_name = nonempty(value);
        return;
    }
    if let Some(value) = keyed(line, "firstInstallTime=") {
        details.first_install_time = nonempty(value);
        return;
    }
    if let Some(value) = keyed(line, "lastUpdateTime=") {
        details.last_update_time = nonempty(value);
        return;
    }
    if let Some(value) = keyed(line, "installerPackageName=") {
        details.installer = nonempty(value);
        return;
    }
    if let Some(value) = keyed(line, "codePath=")
        && details.apk_path.is_none()
    {
        details.apk_path = nonempty(value);
        return;
    }
    for token in line.split_whitespace() {
        if let Some(value) = token.strip_prefix("versionCode=") {
            details.version_code = details.version_code.or_else(|| value.parse().ok());
        } else if let Some(value) = token.strip_prefix("minSdk=") {
            details.min_sdk = details.min_sdk.or_else(|| value.parse().ok());
        } else if let Some(value) = token.strip_prefix("targetSdk=") {
            details.target_sdk = details.target_sdk.or_else(|| value.parse().ok());
        }
    }
}

fn keyed<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    line.strip_prefix(prefix)
}

fn permission_line(line: &str) -> bool {
    !line.is_empty() && !line.contains([' ', '=']) && line.contains('.')
}

fn nonempty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn blank_details(package: &PackageName) -> ApplicationDetails {
    ApplicationDetails {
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
    }
}

pub async fn install_apk(
    executable: &std::path::Path,
    serial: &DeviceSerial,
    apk_path: &std::path::Path,
    max_output_bytes: usize,
) -> Result<(), BridgeError> {
    let output = crate::process::run_bounded(
        executable,
        vec![
            std::ffi::OsString::from("-s"),
            std::ffi::OsString::from(serial.as_str()),
            std::ffi::OsString::from("install"),
            std::ffi::OsString::from("-r"),
            std::ffi::OsString::from(apk_path.as_os_str()),
        ],
        INSTALL_BUDGET,
        max_output_bytes,
        max_output_bytes,
    )
    .await?;
    interpret_install(&output)
}

fn interpret_install(output: &crate::process::ProcessOutput) -> Result<(), BridgeError> {
    match classify_install(output) {
        InstallVerdict::Succeeded => Ok(()),
        InstallVerdict::Failed { key, detail } => {
            Err(BridgeError::new(ErrorCode::AdbFailed, key, detail))
        }
    }
}

enum InstallVerdict {
    Succeeded,
    Failed { key: &'static str, detail: String },
}

fn classify_install(output: &crate::process::ProcessOutput) -> InstallVerdict {
    let stdout = String::from_utf8_lossy(&output.stdout);
    if stdout
        .lines()
        .any(|line| line.trim().eq_ignore_ascii_case("Success"))
    {
        return InstallVerdict::Succeeded;
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    let failure = stdout.lines().find_map(|line| {
        let trimmed = line.trim();
        trimmed
            .strip_prefix("Failure")
            .map(str::trim)
            .filter(|reason| !reason.is_empty() && *reason != "[]")
            .map(str::to_owned)
    });
    if let Some(reason) = failure {
        return InstallVerdict::Failed {
            key: "applications.install_failed",
            detail: reason,
        };
    }
    // 部分 MIUI 设备只留下 `failed to install <path>:`，冒号后面没有原因。
    if !stderr.is_empty() && !stderr.ends_with(':') {
        return InstallVerdict::Failed {
            key: "applications.install_failed",
            detail: stderr.to_owned(),
        };
    }
    InstallVerdict::Failed {
        key: "applications.install_no_reason",
        detail: if stderr.is_empty() {
            format!("adb exited with {:?}", output.exit_code)
        } else {
            stderr.to_owned()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_names_skip_noise_and_uid_suffix() {
        let names = parse_package_names(
            "package:com.a\nnot a package line\npackage:com.b=10086\npackage:\n",
        );
        assert_eq!(names, vec!["com.a".to_owned(), "com.b".to_owned()]);
        assert!(parse_package_names("").is_empty());
    }

    #[test]
    fn applications_sort_third_party_ahead_of_system() {
        let records = parse_applications(
            "package:com.example.app\npackage:org.mozilla.firefox\n",
            "package:com.android.settings\n",
            "package:org.mozilla.firefox\npackage:com.android.unknown\n",
        );
        assert_eq!(records.len(), 3);
        assert_eq!(records[0].package.as_str(), "com.example.app");
        assert!(!records[0].system);
        assert_eq!(records[1].package.as_str(), "org.mozilla.firefox");
        assert!(records[1].disabled);
        assert_eq!(records[2].package.as_str(), "com.android.settings");
        assert!(records[2].system);
    }

    #[test]
    fn updated_system_apps_stay_system() {
        let records = parse_applications(
            "package:com.android.webview\n",
            "package:com.android.webview\n",
            "",
        );
        assert_eq!(records.len(), 1);
        assert!(records[0].system);
    }

    #[test]
    fn details_read_dumpsys_package_block() {
        let package = PackageName::new("com.example.app").expect("valid package");
        let output = "DUMP OF SERVICE package:\n  Activity Resolver Table:\n    \
            Schemes:\n      https:\n  Packages:\n    Package [com.example.app] (12ab):\n      \
            userId=10086\n      pkgFlags=[ HAS_CODE ALLOW_CLEAR_USER_DATA ]\n      \
            versionCode=1234567 minSdk=24 targetSdk=34\n      versionName=2.3.1\n      \
            firstInstallTime=2023-11-02 10:14:33\n      lastUpdateTime=2024-05-11 08:02:10\n      \
            installerPackageName=com.android.vending\n      \
            codePath=/data/app/~~abc/com.example.app-xyz/base.apk\n      \
            pkg=PackageInfo{1234 com.example.app}\n      \
            requested permissions:\n        android.permission.INTERNET\n        \
            android.permission.CAMERA\n      install permissions:\n        \
            android.permission.INTERNET granted=true\n";
        let details = parse_application_details(&package, output);
        assert_eq!(details.version_name.as_deref(), Some("2.3.1"));
        assert_eq!(details.version_code, Some(1_234_567));
        assert_eq!(details.min_sdk, Some(24));
        assert_eq!(details.target_sdk, Some(34));
        assert_eq!(
            details.first_install_time.as_deref(),
            Some("2023-11-02 10:14:33")
        );
        assert_eq!(details.installer.as_deref(), Some("com.android.vending"));
        assert_eq!(
            details.apk_path.as_deref(),
            Some("/data/app/~~abc/com.example.app-xyz/base.apk")
        );
        assert_eq!(
            details.permissions,
            vec![
                "android.permission.INTERNET".to_owned(),
                "android.permission.CAMERA".to_owned()
            ]
        );
    }

    #[test]
    fn details_stay_blank_when_dump_is_unrecognized() {
        let package = PackageName::new("com.example.app").expect("valid package");
        let details = parse_application_details(&package, "DUMP OF SERVICE package:\n(empty)\n");
        assert_eq!(details, blank_details(&package));
    }

    fn install_output(
        stdout: &str,
        stderr: &str,
        exit_code: Option<i32>,
    ) -> crate::process::ProcessOutput {
        crate::process::ProcessOutput {
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
            exit_code,
        }
    }

    #[test]
    fn install_success_line_is_enough() {
        let output = install_output("Performing Streamed Install\nSuccess\n", "", Some(0));
        assert!(interpret_install(&output).is_ok());
    }

    #[test]
    fn install_failure_keeps_reason() {
        let output = install_output(
            "Performing Streamed Install\nFailure [INSTALL_FAILED_ALREADY_EXISTS]\n",
            "",
            Some(1),
        );
        let error = interpret_install(&output).expect_err("must fail");
        assert_eq!(error.message_key, "applications.install_failed");
        assert!(error.detail.contains("INSTALL_FAILED_ALREADY_EXISTS"));
    }

    #[test]
    fn install_reasonless_abort_uses_dedicated_key() {
        let output = install_output(
            "Performing Streamed Install\n",
            "adb.exe: failed to install D:\\Users\\x\\app.apk:",
            Some(1),
        );
        let error = interpret_install(&output).expect_err("must fail");
        assert_eq!(error.message_key, "applications.install_no_reason");

        let empty = install_output("Failure []\n", "", Some(1));
        let error = interpret_install(&empty).expect_err("must fail");
        assert_eq!(error.message_key, "applications.install_no_reason");
    }
}
