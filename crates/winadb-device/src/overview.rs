use winadb_adb::AdbTransport;
use winadb_domain::{BridgeError, DeviceOverview, DeviceSerial, ErrorCode};

use crate::DeviceRegistry;

pub async fn load_overview(
    transport: &dyn AdbTransport,
    serial: &DeviceSerial,
    expected_generation: u64,
    registry: &DeviceRegistry,
) -> Result<DeviceOverview, BridgeError> {
    if registry.generation(serial) != Some(expected_generation) {
        return Err(BridgeError::new(
            ErrorCode::DeviceUnavailable,
            "device.generation_changed",
            serial.redacted(),
        ));
    }
    transport.device_overview(serial).await
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use tokio_util::sync::CancellationToken;
    use winadb_adb::ShellSessionHandle;
    use winadb_domain::{
        AdbEndpoint, ApplicationDetails, ApplicationIconData, ApplicationRecord, DeviceDescriptor,
        DeviceState, LayoutSnapshot, MdnsService, OverwritePolicy, PackageName, PerformanceMetrics,
        ProcessInfo, RemoteFileEntry, RemotePath, ShellSize,
    };

    use super::*;

    struct OverviewStub {
        calls: AtomicUsize,
        overview: DeviceOverview,
    }

    impl OverviewStub {
        fn new(serial: DeviceSerial) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                overview: DeviceOverview {
                    serial,
                    ..DeviceOverview::default()
                },
            }
        }
    }

    fn unused() -> BridgeError {
        BridgeError::new(ErrorCode::Internal, "test.unused", "unused")
    }

    #[async_trait]
    impl AdbTransport for OverviewStub {
        async fn version(&self) -> Result<String, BridgeError> {
            Err(unused())
        }
        async fn list_devices(&self) -> Result<Vec<DeviceDescriptor>, BridgeError> {
            Err(unused())
        }
        async fn connect_endpoint(&self, _endpoint: &AdbEndpoint) -> Result<String, BridgeError> {
            Err(unused())
        }
        async fn disconnect_endpoint(
            &self,
            _endpoint: &AdbEndpoint,
        ) -> Result<String, BridgeError> {
            Err(unused())
        }
        async fn device_overview(
            &self,
            _serial: &DeviceSerial,
        ) -> Result<DeviceOverview, BridgeError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.overview.clone())
        }
        async fn list_processes(
            &self,
            _serial: &DeviceSerial,
        ) -> Result<Vec<ProcessInfo>, BridgeError> {
            Err(unused())
        }
        async fn list_applications(
            &self,
            _serial: &DeviceSerial,
        ) -> Result<Vec<ApplicationRecord>, BridgeError> {
            Err(unused())
        }
        async fn application_details(
            &self,
            _serial: &DeviceSerial,
            _package: &PackageName,
        ) -> Result<ApplicationDetails, BridgeError> {
            Err(unused())
        }
        async fn launch_application(
            &self,
            _serial: &DeviceSerial,
            _package: &PackageName,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn force_stop_application(
            &self,
            _serial: &DeviceSerial,
            _package: &PackageName,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn clear_application_data(
            &self,
            _serial: &DeviceSerial,
            _package: &PackageName,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn set_application_frozen(
            &self,
            _serial: &DeviceSerial,
            _package: &PackageName,
            _frozen: bool,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn uninstall_application(
            &self,
            _serial: &DeviceSerial,
            _package: &PackageName,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn send_key_event(
            &self,
            _serial: &DeviceSerial,
            _keycode: u32,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn application_icon(
            &self,
            _serial: &DeviceSerial,
            _package: &PackageName,
        ) -> Result<Option<ApplicationIconData>, BridgeError> {
            Err(unused())
        }
        async fn performance_metrics(
            &self,
            _serial: &DeviceSerial,
        ) -> Result<PerformanceMetrics, BridgeError> {
            Err(unused())
        }
        async fn start_shell(
            &self,
            _serial: &DeviceSerial,
            _size: ShellSize,
        ) -> Result<ShellSessionHandle, BridgeError> {
            Err(unused())
        }
        async fn capture_screenshot(&self, _serial: &DeviceSerial) -> Result<Vec<u8>, BridgeError> {
            Err(unused())
        }
        async fn list_directory(
            &self,
            _serial: &DeviceSerial,
            _path: &RemotePath,
        ) -> Result<Vec<RemoteFileEntry>, BridgeError> {
            Err(unused())
        }
        async fn push_file(
            &self,
            _serial: &DeviceSerial,
            _local_path: &Path,
            _remote_path: &RemotePath,
            _overwrite: OverwritePolicy,
            _cancellation: CancellationToken,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn pull_file(
            &self,
            _serial: &DeviceSerial,
            _remote_path: &RemotePath,
            _local_path: &Path,
            _overwrite: OverwritePolicy,
            _cancellation: CancellationToken,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn create_directory(
            &self,
            _serial: &DeviceSerial,
            _path: &RemotePath,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn rename_entry(
            &self,
            _serial: &DeviceSerial,
            _source: &RemotePath,
            _destination: &RemotePath,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn delete_file(
            &self,
            _serial: &DeviceSerial,
            _path: &RemotePath,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn start_logcat(
            &self,
            _serial: &DeviceSerial,
        ) -> Result<ShellSessionHandle, BridgeError> {
            Err(unused())
        }
        async fn dump_layout(&self, _serial: &DeviceSerial) -> Result<LayoutSnapshot, BridgeError> {
            Err(unused())
        }
        async fn list_webview_sockets(
            &self,
            _serial: &DeviceSerial,
        ) -> Result<Vec<String>, BridgeError> {
            Err(unused())
        }
        async fn forward_port(
            &self,
            _serial: &DeviceSerial,
            _port: u16,
            _socket: &str,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn remove_forward(
            &self,
            _serial: &DeviceSerial,
            _port: u16,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn install_apk(
            &self,
            _serial: &DeviceSerial,
            _apk_path: &Path,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn pair_device(
            &self,
            _host: &str,
            _port: u16,
            _code: &str,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn enable_tcpip(
            &self,
            _serial: &DeviceSerial,
            _port: u16,
        ) -> Result<(), BridgeError> {
            Err(unused())
        }
        async fn mdns_services(&self) -> Result<Vec<MdnsService>, BridgeError> {
            Err(unused())
        }
    }

    fn serial(value: &str) -> DeviceSerial {
        DeviceSerial::new(value).expect("valid serial")
    }

    fn online(value: &str) -> DeviceDescriptor {
        DeviceDescriptor {
            serial: serial(value),
            state: DeviceState::Online,
            product: None,
            model: None,
            device: None,
            transport_id: Some(1),
        }
    }

    #[tokio::test]
    async fn load_overview_rejects_generation_mismatch() {
        let mut registry = DeviceRegistry::default();
        let one = serial("one");
        registry.reconcile(vec![online("one")]);
        let expected = registry.generation(&one).expect("generation");
        registry.reconcile(Vec::new());
        registry.reconcile(vec![online("one")]);

        let stub = OverviewStub::new(one.clone());
        let error = load_overview(&stub, &one, expected, &registry)
            .await
            .expect_err("stale generation must fail");
        assert_eq!(error.code, ErrorCode::DeviceUnavailable);
        assert_eq!(error.message_key, "device.generation_changed");
        assert_eq!(stub.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn load_overview_uses_transport_when_generation_matches() {
        let mut registry = DeviceRegistry::default();
        let one = serial("one");
        registry.reconcile(vec![online("one")]);
        let expected = registry.generation(&one).expect("generation");

        let stub = OverviewStub::new(one.clone());
        let overview = load_overview(&stub, &one, expected, &registry)
            .await
            .expect("matching generation loads overview");
        assert_eq!(overview.serial, one);
        assert_eq!(stub.calls.load(Ordering::SeqCst), 1);
    }
}
