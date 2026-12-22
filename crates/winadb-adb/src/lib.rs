mod application;
mod application_icon;
mod files;
mod layout;
mod logcat;
mod probe;
mod process;
mod screenshot;
mod shell;
mod webview;
mod wireless;

use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;
use winadb_domain::{
    AdbEndpoint, ApplicationDetails, ApplicationIconData, ApplicationRecord, BridgeError,
    DeviceCapabilities, DeviceDescriptor, DeviceOverview, DeviceSerial, ErrorCode, LayoutSnapshot,
    MdnsService, OverwritePolicy, PackageName, PerformanceMetrics, ProcessInfo, RemoteFileEntry,
    RemotePath, ShellSize,
};

pub use layout::parse_hierarchy;
pub use logcat::{
    LogcatFilter, LogcatLevel, ThreadtimeLine, filter_log_text, line_matches,
    package_pid_arguments, parse_package_pids, parse_ps_package_pids, parse_threadtime,
    process_list_arguments,
};
pub use probe::{parse_devices, parse_processes};
pub use shell::{ShellOutputChunk, ShellSessionHandle, ShellStream};
pub use wireless::parse_mdns_services;

/// Every `adb` invocation shares this cap. 8s was tuned on USB, where a
/// command round-trip is milliseconds; over wireless adb (`adb connect`
/// on a LAN) Wi-Fi latency and retransmits make routine `shell` calls
/// take whole seconds, so the budget is generous. A dead device is
/// detected by the connect attempt itself, not by the timeout.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Default)]
pub struct AdbLocator {
    explicit: Option<PathBuf>,
}

impl AdbLocator {
    pub fn new(explicit: Option<PathBuf>) -> Self {
        Self { explicit }
    }

    pub fn candidates(&self) -> Vec<PathBuf> {
        let sdk_roots = ["ANDROID_SDK_ROOT", "ANDROID_HOME"]
            .into_iter()
            .filter_map(env::var_os)
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        let path_dirs = env::var_os("PATH")
            .map(|path| env::split_paths(&path).collect::<Vec<_>>())
            .unwrap_or_default();
        let mut candidates = locator_candidates(
            self.explicit.as_deref(),
            env::var_os("WINADB_ADB").as_deref().map(Path::new),
            &sdk_roots,
            &path_dirs,
        );
        // 优先使用与当前可执行文件同目录自带的 adb，避免未配置环境变量时无法启动。
        if let Some(bundled) = env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join(adb_executable_name())))
        {
            let insert_at = usize::from(self.explicit.is_some())
                + usize::from(env::var_os("WINADB_ADB").is_some());
            let key = locator_key(&bundled);
            candidates.retain(|p| locator_key(p) != key);
            candidates.insert(insert_at.min(candidates.len()), bundled);
        }
        candidates
    }

    pub fn locate(&self) -> Result<PathBuf, BridgeError> {
        self.candidates()
            .into_iter()
            .find(|path| path.is_file())
            .ok_or_else(|| {
                BridgeError::new(
                    ErrorCode::AdbNotFound,
                    "adb.not_found",
                    "adb was not found in settings, Android SDK, or PATH",
                )
            })
    }
}

fn adb_executable_name() -> &'static str {
    if cfg!(windows) { "adb.exe" } else { "adb" }
}

/// 显式路径、`WINADB_ADB`、SDK、PATH 的查找顺序。
pub fn locator_candidates(
    explicit: Option<&Path>,
    winadb_adb: Option<&Path>,
    sdk_roots: &[PathBuf],
    path_dirs: &[PathBuf],
) -> Vec<PathBuf> {
    let executable = adb_executable_name();
    let ordered = explicit
        .into_iter()
        .chain(winadb_adb)
        .map(Path::to_path_buf)
        .chain(
            sdk_roots
                .iter()
                .map(|root| root.join("platform-tools").join(executable)),
        )
        .chain(path_dirs.iter().map(|dir| dir.join(executable)));
    let mut seen = Vec::<String>::new();
    let mut candidates = Vec::new();
    for path in ordered {
        let key = locator_key(&path);
        if seen.iter().any(|existing| existing == &key) {
            continue;
        }
        seen.push(key);
        candidates.push(path);
    }
    candidates
}

fn locator_key(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.to_ascii_lowercase()
    } else {
        text.into_owned()
    }
}

#[async_trait]
pub trait AdbTransport: Send + Sync {
    async fn version(&self) -> Result<String, BridgeError>;
    async fn list_devices(&self) -> Result<Vec<DeviceDescriptor>, BridgeError>;
    async fn connect_endpoint(&self, endpoint: &AdbEndpoint) -> Result<String, BridgeError>;
    /// Disconnect a network device (`adb disconnect host:port`); USB serials
    /// are rejected by the caller.
    async fn disconnect_endpoint(&self, endpoint: &AdbEndpoint) -> Result<String, BridgeError>;
    async fn device_overview(&self, serial: &DeviceSerial) -> Result<DeviceOverview, BridgeError>;
    async fn list_processes(&self, serial: &DeviceSerial) -> Result<Vec<ProcessInfo>, BridgeError>;
    async fn list_applications(
        &self,
        serial: &DeviceSerial,
    ) -> Result<Vec<ApplicationRecord>, BridgeError>;
    async fn application_details(
        &self,
        serial: &DeviceSerial,
        package: &PackageName,
    ) -> Result<ApplicationDetails, BridgeError>;
    async fn launch_application(
        &self,
        serial: &DeviceSerial,
        package: &PackageName,
    ) -> Result<(), BridgeError>;
    async fn force_stop_application(
        &self,
        serial: &DeviceSerial,
        package: &PackageName,
    ) -> Result<(), BridgeError>;
    async fn clear_application_data(
        &self,
        serial: &DeviceSerial,
        package: &PackageName,
    ) -> Result<(), BridgeError>;
    async fn set_application_frozen(
        &self,
        serial: &DeviceSerial,
        package: &PackageName,
        frozen: bool,
    ) -> Result<(), BridgeError>;
    async fn uninstall_application(
        &self,
        serial: &DeviceSerial,
        package: &PackageName,
    ) -> Result<(), BridgeError>;
    /// Send one key event to the device (`input keyevent <code>`).
    async fn send_key_event(&self, serial: &DeviceSerial, keycode: u32) -> Result<(), BridgeError>;
    /// Best-effort launcher icon; `Ok(None)` means "no extractable icon"
    /// (device offline, parse failure, unsupported resource shape, …) and
    /// the UI falls back to a generated tile.
    async fn application_icon(
        &self,
        serial: &DeviceSerial,
        package: &PackageName,
    ) -> Result<Option<ApplicationIconData>, BridgeError>;
    async fn performance_metrics(
        &self,
        serial: &DeviceSerial,
    ) -> Result<PerformanceMetrics, BridgeError>;
    async fn start_shell(
        &self,
        serial: &DeviceSerial,
        size: ShellSize,
    ) -> Result<ShellSessionHandle, BridgeError>;
    async fn capture_screenshot(&self, serial: &DeviceSerial) -> Result<Vec<u8>, BridgeError>;
    async fn list_directory(
        &self,
        serial: &DeviceSerial,
        path: &RemotePath,
    ) -> Result<Vec<RemoteFileEntry>, BridgeError>;
    async fn push_file(
        &self,
        serial: &DeviceSerial,
        local_path: &Path,
        remote_path: &RemotePath,
        overwrite: OverwritePolicy,
        cancellation: CancellationToken,
    ) -> Result<(), BridgeError>;
    async fn pull_file(
        &self,
        serial: &DeviceSerial,
        remote_path: &RemotePath,
        local_path: &Path,
        overwrite: OverwritePolicy,
        cancellation: CancellationToken,
    ) -> Result<(), BridgeError>;
    async fn create_directory(
        &self,
        serial: &DeviceSerial,
        path: &RemotePath,
    ) -> Result<(), BridgeError>;
    async fn rename_entry(
        &self,
        serial: &DeviceSerial,
        source: &RemotePath,
        destination: &RemotePath,
    ) -> Result<(), BridgeError>;
    async fn delete_file(
        &self,
        serial: &DeviceSerial,
        path: &RemotePath,
    ) -> Result<(), BridgeError>;
    /// Opens a streaming `logcat` session; the returned handle behaves like a
    /// shell handle (output channel, cancellation) and lives until dropped.
    async fn start_logcat(&self, serial: &DeviceSerial) -> Result<ShellSessionHandle, BridgeError>;
    /// Dumps the active window's view hierarchy via `uiautomator`.
    async fn dump_layout(&self, serial: &DeviceSerial) -> Result<LayoutSnapshot, BridgeError>;
    /// Lists abstract sockets whose names mention `devtools_remote`.
    async fn list_webview_sockets(&self, serial: &DeviceSerial)
    -> Result<Vec<String>, BridgeError>;
    /// Forwards a local TCP port to a device abstract socket.
    async fn forward_port(
        &self,
        serial: &DeviceSerial,
        port: u16,
        socket: &str,
    ) -> Result<(), BridgeError>;
    /// Removes a previously installed local TCP forward.
    async fn remove_forward(&self, serial: &DeviceSerial, port: u16) -> Result<(), BridgeError>;
    /// Installs an APK from the host filesystem (`adb install -r`).
    async fn install_apk(&self, serial: &DeviceSerial, apk_path: &Path) -> Result<(), BridgeError>;
    /// Pairs with a wireless-debugging device using its pairing code.
    async fn pair_device(&self, host: &str, port: u16, code: &str) -> Result<(), BridgeError>;
    /// Switches a connected device to TCP listening mode.
    async fn enable_tcpip(&self, serial: &DeviceSerial, port: u16) -> Result<(), BridgeError>;
    /// Lists the wireless-debugging services advertised via mDNS.
    async fn mdns_services(&self) -> Result<Vec<MdnsService>, BridgeError>;
}

#[derive(Clone, Debug)]
pub struct ProcessAdbTransport {
    executable: PathBuf,
    timeout: Duration,
    max_output_bytes: usize,
}

impl ProcessAdbTransport {
    pub fn new(executable: PathBuf) -> Self {
        Self {
            executable,
            timeout: DEFAULT_TIMEOUT,
            max_output_bytes: MAX_OUTPUT_BYTES,
        }
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }

    /// 包名对应的进程号。`pidof` 没有结果时再扫一遍 `ps`。
    pub async fn package_pids(&self, serial: &DeviceSerial, package: &PackageName) -> Vec<u32> {
        if let Some(output) = self
            .optional_shell(serial, &["pidof", package.as_str()])
            .await
        {
            let pids = parse_package_pids(&output);
            if !pids.is_empty() {
                return pids;
            }
        }
        self.optional_shell(serial, &["ps", "-A"])
            .await
            .map(|output| parse_ps_package_pids(&output, package.as_str()))
            .unwrap_or_default()
    }

    async fn run<I, S>(&self, arguments: I) -> Result<String, BridgeError>
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        let arguments = arguments.into_iter().map(Into::into).collect();
        let output = process::run_bounded(
            &self.executable,
            arguments,
            self.timeout,
            self.max_output_bytes,
            self.max_output_bytes,
        )
        .await?;
        if output.exit_code != Some(0) {
            let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(BridgeError::new(
                ErrorCode::AdbFailed,
                "adb.command_failed",
                if detail.is_empty() {
                    format!("adb exited with {:?}", output.exit_code)
                } else {
                    detail
                },
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    async fn shell(&self, serial: &DeviceSerial, command: &[&str]) -> Result<String, BridgeError> {
        let mut arguments = vec![
            OsString::from("-s"),
            OsString::from(serial.as_str()),
            OsString::from("shell"),
        ];
        arguments.extend(command.iter().map(OsString::from));
        self.run(arguments).await
    }

    async fn optional_shell(&self, serial: &DeviceSerial, command: &[&str]) -> Option<String> {
        self.shell(serial, command)
            .await
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    }

    /// `ip addr|link show wlan0`, falling back to eth0: phones expose their
    /// address on wlan0, while emulators and Wi-Fi-less devices use eth0.
    async fn interface_report(&self, serial: &DeviceSerial, verb: &str) -> Option<String> {
        if let Some(output) = self
            .optional_shell(serial, &["ip", verb, "show", "wlan0"])
            .await
        {
            return Some(output);
        }
        self.optional_shell(serial, &["ip", verb, "show", "eth0"])
            .await
    }

    /// System font scale; ROMs report the literal `null` when the scale was
    /// never changed, where Android's effective default is 1.0.
    async fn font_scale(&self, serial: &DeviceSerial) -> Option<String> {
        self.optional_shell(serial, &["settings", "get", "system", "font_scale"])
            .await
            .and_then(|value| match value.as_str() {
                "null" => Some("1.0".to_owned()),
                _ => value
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .map(|scale| scale.to_string()),
            })
    }
}

#[async_trait]
impl AdbTransport for ProcessAdbTransport {
    async fn version(&self) -> Result<String, BridgeError> {
        let output = self.run(["version"]).await?;
        Ok(output.lines().take(2).collect::<Vec<_>>().join(" · "))
    }

    async fn list_devices(&self) -> Result<Vec<DeviceDescriptor>, BridgeError> {
        let output = self.run(["devices", "-l"]).await?;
        probe::parse_devices(&output)
    }

    async fn connect_endpoint(&self, endpoint: &AdbEndpoint) -> Result<String, BridgeError> {
        self.run(connect_arguments(endpoint)).await
    }

    async fn disconnect_endpoint(&self, endpoint: &AdbEndpoint) -> Result<String, BridgeError> {
        self.run(disconnect_arguments(endpoint)).await
    }

    async fn device_overview(&self, serial: &DeviceSerial) -> Result<DeviceOverview, BridgeError> {
        let descriptors = self.list_devices().await?;
        let descriptor = descriptors
            .into_iter()
            .find(|device| &device.serial == serial)
            .ok_or_else(|| {
                BridgeError::new(
                    ErrorCode::DeviceNotFound,
                    "device.not_found",
                    serial.redacted(),
                )
            })?;
        if !descriptor.state.is_online() {
            return Err(BridgeError::new(
                ErrorCode::DeviceUnavailable,
                "device.unavailable",
                format!("{} is {:?}", serial.redacted(), descriptor.state),
            ));
        }

        // One full `getprop` dump covers every ro.* field the overview shows;
        // individual lookups would each pay a full device round-trip.
        let props = self
            .optional_shell(serial, &["getprop"])
            .await
            .map(|output| probe::parse_prop_map(&output))
            .unwrap_or_default();
        let prop = |name: &str| probe::prop(&props, name).map(str::to_owned);

        let manufacturer = prop("ro.product.manufacturer");
        let wm_size = self.optional_shell(serial, &["wm", "size"]).await;
        let wm_density = self.optional_shell(serial, &["wm", "density"]).await;
        let ip_address = self
            .interface_report(serial, "addr")
            .await
            .and_then(|output| probe::parse_inet_address(&output));
        let mac_address = self
            .interface_report(serial, "link")
            .await
            .and_then(|output| probe::parse_mac_address(&output));
        let battery_percent = self
            .optional_shell(serial, &["dumpsys", "battery"])
            .await
            .and_then(|value| probe::parse_named_u64(&value, "level"))
            .and_then(|value| u8::try_from(value).ok());
        let memory_total_kib = self
            .optional_shell(serial, &["cat", "/proc/meminfo"])
            .await
            .and_then(|value| probe::parse_mem_total_kib(&value));
        let storage = self
            .optional_shell(serial, &["df", "-k", "/data"])
            .await
            .and_then(|value| probe::parse_storage_kib(&value));

        Ok(DeviceOverview {
            serial: serial.clone(),
            model: prop("ro.product.model").or(descriptor.model),
            manufacturer,
            brand: prop("ro.product.brand"),
            android_version: prop("ro.build.version.release"),
            api_level: prop("ro.build.version.sdk").and_then(|value| value.parse().ok()),
            abi: prop("ro.product.cpu.abi"),
            soc: prop("ro.soc.model")
                .or_else(|| prop("ro.board.platform"))
                .or_else(|| prop("ro.hardware")),
            cpu_cores: self
                .optional_shell(serial, &["nproc"])
                .await
                .and_then(|value| value.parse().ok()),
            kernel_version: self.optional_shell(serial, &["uname", "-r"]).await,
            screen_physical: wm_size
                .as_deref()
                .and_then(|value| probe::parse_wm_value(value, "Physical size:")),
            screen_override: wm_size
                .as_deref()
                .and_then(|value| probe::parse_wm_value(value, "Override size:")),
            screen_density: wm_density
                .as_deref()
                .and_then(|value| probe::parse_wm_value(value, "Physical density:")),
            font_scale: self.font_scale(serial).await,
            wifi_ssid: self
                .optional_shell(serial, &["cmd", "wifi", "status"])
                .await
                .and_then(|value| probe::parse_wifi_ssid(&value)),
            ip_address,
            mac_address,
            battery_percent,
            memory_total_kib,
            storage_total_kib: storage.map(|(total, _)| total),
            storage_used_kib: storage.map(|(_, used)| used),
            capabilities: DeviceCapabilities::basic_online(),
        })
    }

    async fn list_processes(&self, serial: &DeviceSerial) -> Result<Vec<ProcessInfo>, BridgeError> {
        let output = self
            .shell(
                serial,
                &["ps", "-A", "-o", "PID,USER,STAT,%CPU,%MEM,RSS,NAME"],
            )
            .await?;
        probe::parse_processes(&output)
    }

    async fn list_applications(
        &self,
        serial: &DeviceSerial,
    ) -> Result<Vec<ApplicationRecord>, BridgeError> {
        let third_party = self.shell(serial, application::LIST_THIRD_PARTY).await?;
        let system = self.shell(serial, application::LIST_SYSTEM).await?;
        // `-d` is only a decoration on top of the two required filters; an
        // error there must not blind the whole listing.
        let disabled = self
            .optional_shell(serial, application::LIST_DISABLED)
            .await
            .unwrap_or_default();
        Ok(application::parse_applications(
            &third_party,
            &system,
            &disabled,
        ))
    }

    async fn application_details(
        &self,
        serial: &DeviceSerial,
        package: &PackageName,
    ) -> Result<ApplicationDetails, BridgeError> {
        let output = self
            .shell(serial, &["dumpsys", "package", package.as_str()])
            .await?;
        Ok(application::parse_application_details(package, &output))
    }

    async fn launch_application(
        &self,
        serial: &DeviceSerial,
        package: &PackageName,
    ) -> Result<(), BridgeError> {
        // monkey exits non-zero (with a `** Error:` message) when the package
        // has no launcher activity, so the exit-code check in `run` doubles
        // as the launchability check.
        self.shell(
            serial,
            &[
                "monkey",
                "-p",
                package.as_str(),
                "-c",
                "android.intent.category.LAUNCHER",
                "1",
            ],
        )
        .await
        .map(|_| ())
    }

    async fn force_stop_application(
        &self,
        serial: &DeviceSerial,
        package: &PackageName,
    ) -> Result<(), BridgeError> {
        self.shell(serial, &["am", "force-stop", package.as_str()])
            .await
            .map(|_| ())
    }

    async fn send_key_event(&self, serial: &DeviceSerial, keycode: u32) -> Result<(), BridgeError> {
        let code = keycode.to_string();
        // Numeric codes are used on purpose: symbolic KEYCODE_* names are not
        // accepted by every ROM's `input` implementation.
        self.shell(serial, &["input", "keyevent", code.as_str()])
            .await
            .map(|_| ())
    }

    async fn clear_application_data(
        &self,
        serial: &DeviceSerial,
        package: &PackageName,
    ) -> Result<(), BridgeError> {
        self.shell(serial, &["pm", "clear", package.as_str()])
            .await
            .map(|_| ())
    }

    async fn set_application_frozen(
        &self,
        serial: &DeviceSerial,
        package: &PackageName,
        frozen: bool,
    ) -> Result<(), BridgeError> {
        let command: &[&str] = if frozen {
            &["pm", "disable-user", "--user", "0", package.as_str()]
        } else {
            &["pm", "enable", package.as_str()]
        };
        self.shell(serial, command).await.map(|_| ())
    }

    async fn uninstall_application(
        &self,
        serial: &DeviceSerial,
        package: &PackageName,
    ) -> Result<(), BridgeError> {
        // Uninstall for the current user only: works for system apps too,
        // where a full uninstall would be refused without root.
        self.shell(
            serial,
            &["pm", "uninstall", "--user", "0", package.as_str()],
        )
        .await
        .map(|_| ())
    }

    async fn application_icon(
        &self,
        serial: &DeviceSerial,
        package: &PackageName,
    ) -> Result<Option<ApplicationIconData>, BridgeError> {
        application_icon::extract_application_icon(&self.executable, serial, package, self.timeout)
            .await
    }

    async fn performance_metrics(
        &self,
        serial: &DeviceSerial,
    ) -> Result<PerformanceMetrics, BridgeError> {
        // One adb roundtrip instead of five: loadavg, /proc/stat and meminfo
        // in a single cat, then battery and storage, then — after an
        // on-device pause — a second /proc/stat whose diff is the CPU usage.
        // `dumpsys cpuinfo` is gone entirely: it was by far the slowest
        // command of the previous five-call pipeline.
        let output = self.shell(
            serial,
            &[
                "cat /proc/loadavg /proc/stat /proc/meminfo; dumpsys battery; df -k /data; sleep 0.4; cat /proc/stat",
            ],
        )
        .await?;
        Ok(probe::parse_performance_output(&output))
    }

    async fn start_shell(
        &self,
        serial: &DeviceSerial,
        size: ShellSize,
    ) -> Result<ShellSessionHandle, BridgeError> {
        shell::start_shell(self.executable.clone(), serial, size)
    }

    async fn capture_screenshot(&self, serial: &DeviceSerial) -> Result<Vec<u8>, BridgeError> {
        screenshot::capture_screenshot(&self.executable, serial).await
    }

    async fn list_directory(
        &self,
        serial: &DeviceSerial,
        path: &RemotePath,
    ) -> Result<Vec<RemoteFileEntry>, BridgeError> {
        files::list_directory(&self.executable, serial, path, self.timeout).await
    }

    async fn push_file(
        &self,
        serial: &DeviceSerial,
        local_path: &Path,
        remote_path: &RemotePath,
        overwrite: OverwritePolicy,
        cancellation: CancellationToken,
    ) -> Result<(), BridgeError> {
        files::push_file(
            &self.executable,
            serial,
            local_path,
            remote_path,
            overwrite,
            cancellation,
            self.timeout,
        )
        .await
    }

    async fn pull_file(
        &self,
        serial: &DeviceSerial,
        remote_path: &RemotePath,
        local_path: &Path,
        overwrite: OverwritePolicy,
        cancellation: CancellationToken,
    ) -> Result<(), BridgeError> {
        files::pull_file(
            &self.executable,
            serial,
            remote_path,
            local_path,
            overwrite,
            cancellation,
            self.timeout,
        )
        .await
    }

    async fn create_directory(
        &self,
        serial: &DeviceSerial,
        path: &RemotePath,
    ) -> Result<(), BridgeError> {
        files::create_directory(&self.executable, serial, path, self.timeout).await
    }

    async fn rename_entry(
        &self,
        serial: &DeviceSerial,
        source: &RemotePath,
        destination: &RemotePath,
    ) -> Result<(), BridgeError> {
        files::rename_entry(&self.executable, serial, source, destination, self.timeout).await
    }

    async fn delete_file(
        &self,
        serial: &DeviceSerial,
        path: &RemotePath,
    ) -> Result<(), BridgeError> {
        files::delete_file(&self.executable, serial, path, self.timeout).await
    }

    async fn start_logcat(&self, serial: &DeviceSerial) -> Result<ShellSessionHandle, BridgeError> {
        logcat::start_logcat(self.executable.clone(), serial)
    }

    async fn dump_layout(&self, serial: &DeviceSerial) -> Result<LayoutSnapshot, BridgeError> {
        layout::dump_layout(&self.executable, serial, self.timeout).await
    }

    async fn list_webview_sockets(
        &self,
        serial: &DeviceSerial,
    ) -> Result<Vec<String>, BridgeError> {
        webview::list_devtools_sockets(&self.executable, serial, self.timeout).await
    }

    async fn forward_port(
        &self,
        serial: &DeviceSerial,
        port: u16,
        socket: &str,
    ) -> Result<(), BridgeError> {
        webview::forward_port(&self.executable, serial, port, socket, self.timeout).await
    }

    async fn remove_forward(&self, serial: &DeviceSerial, port: u16) -> Result<(), BridgeError> {
        webview::remove_forward(&self.executable, serial, port, self.timeout).await
    }

    async fn install_apk(&self, serial: &DeviceSerial, apk_path: &Path) -> Result<(), BridgeError> {
        application::install_apk(&self.executable, serial, apk_path, self.max_output_bytes).await
    }

    async fn pair_device(&self, host: &str, port: u16, code: &str) -> Result<(), BridgeError> {
        wireless::pair(&self.executable, host, port, code).await
    }

    async fn enable_tcpip(&self, serial: &DeviceSerial, port: u16) -> Result<(), BridgeError> {
        wireless::enable_tcpip(&self.executable, serial, port).await
    }

    async fn mdns_services(&self) -> Result<Vec<MdnsService>, BridgeError> {
        wireless::mdns_services(&self.executable).await
    }
}

fn connect_arguments(endpoint: &AdbEndpoint) -> [OsString; 2] {
    [
        OsString::from("connect"),
        OsString::from(endpoint.adb_target()),
    ]
}

fn disconnect_arguments(endpoint: &AdbEndpoint) -> [OsString; 2] {
    [
        OsString::from("disconnect"),
        OsString::from(endpoint.adb_target()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_expected_connect_arguments() {
        let endpoint = AdbEndpoint::new("192.168.1.20", 5555).expect("valid endpoint");
        assert_eq!(
            connect_arguments(&endpoint),
            [
                OsString::from("connect"),
                OsString::from("192.168.1.20:5555")
            ]
        );
    }

    #[test]
    fn locator_prefers_explicit_then_winadb_env_then_sdk() {
        let explicit = PathBuf::from("C:/explicit/adb.exe");
        let winadb = PathBuf::from("C:/winadb/adb.exe");
        let sdk = PathBuf::from("C:/sdk");
        let path_dir = PathBuf::from("C:/bin");
        let candidates = locator_candidates(
            Some(explicit.as_path()),
            Some(winadb.as_path()),
            std::slice::from_ref(&sdk),
            std::slice::from_ref(&path_dir),
        );
        assert_eq!(candidates[0], explicit);
        assert_eq!(candidates[1], winadb);
        assert!(candidates[2].ends_with(Path::new("platform-tools").join(adb_executable_name())));
        assert_eq!(candidates[3], path_dir.join(adb_executable_name()));
    }

    #[test]
    fn locator_deduplicates_repeated_paths() {
        let adb = PathBuf::from("C:/tools/adb.exe");
        let candidates = locator_candidates(Some(adb.as_path()), Some(adb.as_path()), &[], &[]);
        assert_eq!(candidates, vec![adb]);
    }
}
