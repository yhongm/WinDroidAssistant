//! Capture a live PNG screenshot from a connected iOS device via CoreDevice.
//!
//! Uses `com.apple.coredevice.screencaptureservice` over the CoreDevice L3 tunnel
//! (requires iOS 17+ with Developer Mode enabled and device trusted).

use idevice::IdeviceService;
use idevice::RsdService;
use idevice::core_device_proxy::CoreDeviceProxy;
use idevice::provider::UsbmuxdProvider;
use idevice::rsd::RsdHandshake;
use idevice::core_device::{ImageFormat, ScreenCaptureServiceClient};
use idevice::usbmuxd::{UsbmuxdAddr, UsbmuxdConnection};

use crate::discovery::raw_udid;

const SCREEN_CAPTURE_SERVICE: &str = "com.apple.coredevice.screencaptureservice";

/// Capture a PNG screenshot of the primary display of an iOS device.
///
/// Prefers USB `CoreDeviceProxy` (lowest latency) and automatically falls back
/// to the wireless `RemotePairing` TLS-PSK tunnel when the device is unplugged.
pub async fn capture_ios_screenshot(serial: Option<&str>) -> Result<Vec<u8>, String> {
    let udid_opt = serial.map(raw_udid);

    let (handle, rsd_port) = match try_usb_tunnel(udid_opt).await {
        Ok(pair) => pair,
        Err(usb_err) => {
            let target_udid = match udid_opt {
                Some(u) => u.to_owned(),
                None => {
                    let saved = crate::remote_pairing::load_saved_pairings().await;
                    saved
                        .into_iter()
                        .next()
                        .map(|p| p.udid)
                        .ok_or(usb_err)?
                }
            };
            let (h, info) = crate::remote_pairing::open_remote_tunnel(&target_udid).await?;
            (h, info.server_rsd_port)
        }
    };

    capture_via_tunnel(handle, rsd_port).await
}

async fn try_usb_tunnel(
    udid: Option<&str>,
) -> Result<(idevice::tcp::handle::AdapterHandle, u16), String> {
    let mut mux = UsbmuxdConnection::default()
        .await
        .map_err(|e| format!("{}: {e}", crate::environment::usbmuxd_error_message()))?;

    let dev = match udid {
        Some(u) => mux
            .get_device(u)
            .await
            .map_err(|e| format!("未找到 iOS 设备 {u}: {e}"))?,
        None => {
            let devices = mux
                .get_devices()
                .await
                .map_err(|e| format!("枚举 iOS 设备失败: {e}"))?;
            devices
                .into_iter()
                .next()
                .ok_or_else(|| "当前未检测到已连接的 iOS 设备".to_owned())?
        }
    };

    if mux.get_pair_record(&dev.udid).await.is_err() {
        return Err(format!(
            "设备 {} 尚未信任此电脑，请在 iPhone 上点击「信任」并输入锁屏密码后重试",
            dev.udid
        ));
    }

    let provider = UsbmuxdProvider {
        addr: UsbmuxdAddr::default(),
        tag: 20,
        udid: dev.udid.clone(),
        device_id: dev.device_id,
        label: "WinDroidAssistant".to_owned(),
    };

    let proxy = CoreDeviceProxy::connect(&provider).await.map_err(|e| {
        format!(
            "无法建立 CoreDevice 隧道（请确认 iPhone 已开启「设置 → 隐私与安全性 → 开发者模式」且已挂载 DeveloperDiskImage）: {e}"
        )
    })?;

    let rsd_port = proxy.tunnel_info().server_rsd_port;
    let adapter = proxy
        .create_software_tunnel()
        .map_err(|e| format!("创建软件隧道失败: {e}"))?;
    Ok((adapter.to_async_handle(), rsd_port))
}

async fn capture_via_tunnel(
    mut handle: idevice::tcp::handle::AdapterHandle,
    rsd_port: u16,
) -> Result<Vec<u8>, String> {
    let rsd_stream = handle
        .connect(rsd_port)
        .await
        .map_err(|e| format!("连接 RSD 端口 {rsd_port} 失败: {e}"))?;
    let handshake = RsdHandshake::new(rsd_stream)
        .await
        .map_err(|e| format!("RSD 握手失败: {e}"))?;

    let svc = handshake.services.get(SCREEN_CAPTURE_SERVICE).ok_or_else(|| {
        let mut names: Vec<_> = handshake.services.keys().cloned().collect();
        names.sort();
        format!(
            "设备未暴露 {SCREEN_CAPTURE_SERVICE}（当前发现 {} 个 RSD 服务，请确认开发者模式已开启）",
            names.len()
        )
    })?;

    let stream = handle
        .connect(svc.port)
        .await
        .map_err(|e| format!("连接 ScreenCaptureService 端口 {} 失败: {e}", svc.port))?;
    let mut client = ScreenCaptureServiceClient::from_stream(Box::new(stream))
        .await
        .map_err(|e| format!("初始化 ScreenCaptureServiceClient 失败: {e}"))?;

    client
        .take_screenshot(None, ImageFormat::Png)
        .await
        .map_err(|e| format!("截取 iPhone 屏幕失败: {e}"))
}
