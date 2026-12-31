//! iOS installed application listing via `com.apple.mobile.installation_proxy`
//! and app launch/stop via CoreDevice `com.apple.coredevice.appservice`.

use idevice::IdeviceService;
use idevice::RsdService;
use idevice::core_device::AppServiceClient;
use idevice::core_device_proxy::CoreDeviceProxy;
use idevice::installation_proxy::InstallationProxyClient;
use idevice::provider::UsbmuxdProvider;
use idevice::rsd::RsdHandshake;
use idevice::usbmuxd::{UsbmuxdAddr, UsbmuxdConnection};
use winadb_domain::{ApplicationRecord, PackageName};

use crate::discovery::raw_udid;

const APP_SERVICE_NAME: &str = "com.apple.coredevice.appservice";

/// Launch an installed iOS app by bundle identifier over CoreDevice AppService.
pub async fn launch_ios_app(serial: &str, bundle_id: &str) -> Result<u32, String> {
    let (mut app_service, _handle) = connect_app_service(serial).await?;
    let resp = app_service
        .launch_application(bundle_id, &[], false, false, None, None, None)
        .await
        .map_err(|e| format!("启动 iOS 应用 {bundle_id} 失败: {e}"))?;
    Ok(resp.pid)
}

/// Stop a running iOS app by matching its bundle/executable name and sending SIGKILL.
pub async fn stop_ios_app(serial: &str, bundle_id: &str) -> Result<(), String> {
    let (mut app_service, _handle) = connect_app_service(serial).await?;
    let apps = app_service
        .list_apps(false, false, false, true, true)
        .await
        .map_err(|e| format!("查询 iOS 应用路径失败: {e}"))?;
    let app_path = apps
        .iter()
        .find(|a| a.bundle_identifier == bundle_id)
        .map(|a| a.path.clone())
        .ok_or_else(|| format!("未找到 iOS 应用 {bundle_id}"))?;

    let procs = app_service
        .list_processes()
        .await
        .map_err(|e| format!("查询 iOS 进程列表失败: {e}"))?;
    let matching: Vec<u32> = procs
        .into_iter()
        .filter(|p| {
            p.executable_url
                .as_ref()
                .is_some_and(|u| u.relative.starts_with(&app_path))
        })
        .map(|p| p.pid)
        .collect();
    if matching.is_empty() {
        return Err(format!("应用 {bundle_id} 当前未在运行"));
    }
    for pid in matching {
        app_service
            .send_signal(pid, 9)
            .await
            .map_err(|e| format!("停止进程 {pid} 失败: {e}"))?;
    }
    Ok(())
}

async fn open_tunnel_for_apps(
    udid: &str,
) -> Result<(idevice::tcp::handle::AdapterHandle, u16), String> {
    let usb_res: Result<(idevice::tcp::handle::AdapterHandle, u16), String> = async {
        let mut mux = UsbmuxdConnection::default()
            .await
            .map_err(|e| format!("无法连接 usbmuxd: {e}"))?;
        let dev = mux
            .get_device(udid)
            .await
            .map_err(|e| format!("未找到 iOS 设备 {udid}: {e}"))?;
        if mux.get_pair_record(udid).await.is_err() {
            return Err("设备尚未信任此电脑，请先在 iPhone 上点击「信任」".to_owned());
        }
        let provider = UsbmuxdProvider {
            addr: UsbmuxdAddr::default(),
            tag: 51,
            udid: dev.udid,
            device_id: dev.device_id,
            label: "WinDroidAssistant".to_owned(),
        };
        let proxy = CoreDeviceProxy::connect(&provider)
            .await
            .map_err(|e| format!("无法建立 CoreDevice 隧道: {e}"))?;
        let rsd_port = proxy.tunnel_info().server_rsd_port;
        let adapter = proxy
            .create_software_tunnel()
            .map_err(|e| format!("创建软件隧道失败: {e}"))?;
        Ok((adapter.to_async_handle(), rsd_port))
    }
    .await;

    match usb_res {
        Ok(pair) => Ok(pair),
        Err(usb_err) => {
            let (handle, info) = crate::remote_pairing::open_remote_tunnel(udid)
                .await
                .map_err(|wifi_err| format!("{usb_err}\n无线隧道回退失败: {wifi_err}"))?;
            Ok((handle, info.server_rsd_port))
        }
    }
}

async fn connect_app_service(
    serial: &str,
) -> Result<(AppServiceClient<Box<dyn idevice::ReadWrite>>, idevice::tcp::handle::AdapterHandle), String> {
    let udid = raw_udid(serial);
    let (mut handle, rsd_port) = open_tunnel_for_apps(udid).await?;
    let rsd_stream = handle
        .connect(rsd_port)
        .await
        .map_err(|e| format!("连接 RSD 失败: {e}"))?;
    let handshake = RsdHandshake::new(rsd_stream)
        .await
        .map_err(|e| format!("RSD 握手失败: {e}"))?;
    let svc = handshake
        .services
        .get(APP_SERVICE_NAME)
        .ok_or_else(|| format!("设备未暴露 {APP_SERVICE_NAME}（请确认已开启开发者模式）"))?;
    let stream = handle
        .connect(svc.port)
        .await
        .map_err(|e| format!("连接 AppService 失败: {e}"))?;
    let client = AppServiceClient::from_stream(Box::new(stream))
        .await
        .map_err(|e| format!("初始化 AppServiceClient 失败: {e}"))?;
    Ok((client, handle))
}

async fn connect_installation_proxy_usb(udid: &str) -> Result<InstallationProxyClient, String> {
    let mut mux = UsbmuxdConnection::default()
        .await
        .map_err(|e| format!("无法连接 usbmuxd: {e}"))?;
    let dev = mux
        .get_device(udid)
        .await
        .map_err(|e| format!("未找到 iOS 设备 {udid}: {e}"))?;
    if mux.get_pair_record(udid).await.is_err() {
        return Err("设备尚未信任此电脑，请先在 iPhone 上点击「信任」".to_owned());
    }
    let provider = UsbmuxdProvider {
        addr: UsbmuxdAddr::default(),
        tag: 50,
        udid: dev.udid,
        device_id: dev.device_id,
        label: "WinDroidAssistant".to_owned(),
    };
    InstallationProxyClient::connect(&provider)
        .await
        .map_err(|e| format!("连接 iOS installation_proxy 失败: {e}"))
}

async fn connect_installation_proxy_wireless(
    udid: &str,
) -> Result<(InstallationProxyClient, idevice::tcp::handle::AdapterHandle), String> {
    let (mut handle, info) = crate::remote_pairing::open_remote_tunnel(udid).await?;
    let rsd_stream = handle
        .connect(info.server_rsd_port)
        .await
        .map_err(|e| format!("连接 RSD 端口 {} 失败: {e}", info.server_rsd_port))?;
    let handshake = RsdHandshake::new(rsd_stream)
        .await
        .map_err(|e| format!("RSD 握手失败: {e}"))?;
    let svc_name = <InstallationProxyClient as RsdService>::rsd_service_name();
    let svc = handshake
        .services
        .get(svc_name.as_ref())
        .ok_or_else(|| format!("设备未暴露无线应用列表服务 ({svc_name})"))?;
    let stream = handle
        .connect(svc.port)
        .await
        .map_err(|e| format!("连接无线 installation_proxy 端口 {} 失败: {e}", svc.port))?;
    let client = <InstallationProxyClient as RsdService>::from_stream(Box::new(stream))
        .await
        .map_err(|e| format!("初始化无线 InstallationProxyClient 失败: {e}"))?;
    Ok((client, handle))
}

/// List installed applications on an iOS device (USB or wireless RemotePairing).
pub async fn list_ios_apps(serial: &str) -> Result<Vec<ApplicationRecord>, String> {
    let udid = raw_udid(serial);
    let (mut client, _keepalive_handle) = match connect_installation_proxy_usb(udid).await {
        Ok(c) => (c, None),
        Err(usb_err) => {
            let (c, h) = connect_installation_proxy_wireless(udid)
                .await
                .map_err(|wifi_err| format!("{usb_err}\n无线应用列表回退失败: {wifi_err}"))?;
            (c, Some(h))
        }
    };
    let apps = client
        .get_apps(Some("Any"), None)
        .await
        .map_err(|e| format!("读取 iOS 应用列表失败: {e}"))?;

    let mut records = Vec::with_capacity(apps.len());
    for (bundle_id, info) in apps {
        // Skip identifiers incompatible with Android-strict PackageName checks (e.g. hyphens).
        let Ok(package) = PackageName::new(&bundle_id) else {
            continue;
        };
        let is_system = info
            .as_dictionary()
            .and_then(|d| d.get("ApplicationType"))
            .and_then(|v| v.as_string())
            .is_some_and(|t| t == "System");
        records.push(ApplicationRecord {
            package,
            system: is_system,
            disabled: false,
        });
    }
    records.sort_by(|a, b| {
        a.system
            .cmp(&b.system)
            .then_with(|| a.package.as_str().cmp(b.package.as_str()))
    });
    Ok(records)
}
