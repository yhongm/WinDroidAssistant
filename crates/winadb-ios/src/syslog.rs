//! Live iOS syslog streaming over `com.apple.syslog_relay` (USB) or
//! `com.apple.syslog_relay.shim.remote` (wireless RemotePairing TLS-PSK tunnel).

use idevice::IdeviceService;
use idevice::RsdService;
use idevice::provider::UsbmuxdProvider;
use idevice::rsd::RsdHandshake;
use idevice::syslog_relay::SyslogRelayClient;
use idevice::usbmuxd::{UsbmuxdAddr, UsbmuxdConnection};
use tokio_util::sync::CancellationToken;

use crate::discovery::raw_udid;

async fn connect_syslog_usb(udid: &str) -> Result<SyslogRelayClient, String> {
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
        tag: 30,
        udid: dev.udid,
        device_id: dev.device_id,
        label: "WinDroidAssistant".to_owned(),
    };
    SyslogRelayClient::connect(&provider)
        .await
        .map_err(|e| format!("连接 iOS syslog_relay 失败: {e}"))
}

async fn connect_syslog_wireless(udid: &str) -> Result<SyslogRelayClient, String> {
    let (mut handle, info) = crate::remote_pairing::open_remote_tunnel(udid).await?;
    let rsd_stream = handle
        .connect(info.server_rsd_port)
        .await
        .map_err(|e| format!("连接 RSD 端口 {} 失败: {e}", info.server_rsd_port))?;
    let handshake = RsdHandshake::new(rsd_stream)
        .await
        .map_err(|e| format!("RSD 握手失败: {e}"))?;
    let svc_name = <SyslogRelayClient as RsdService>::rsd_service_name();
    let svc = handshake
        .services
        .get(svc_name.as_ref())
        .ok_or_else(|| format!("设备未暴露无线 syslog 服务 ({svc_name})"))?;
    let stream = handle
        .connect(svc.port)
        .await
        .map_err(|e| format!("连接无线 syslog 端口 {} 失败: {e}", svc.port))?;
    <SyslogRelayClient as RsdService>::from_stream(Box::new(stream))
        .await
        .map_err(|e| format!("初始化无线 SyslogRelayClient 失败: {e}"))
}

/// Stream log lines from an iOS device until cancelled or disconnected.
pub async fn stream_ios_syslog<F>(
    serial: String,
    cancel: CancellationToken,
    mut on_line: F,
) -> Result<(), String>
where
    F: FnMut(String) + Send + 'static,
{
    let udid = raw_udid(&serial).to_owned();
    let mut client = match connect_syslog_usb(&udid).await {
        Ok(c) => c,
        Err(usb_err) => connect_syslog_wireless(&udid)
            .await
            .map_err(|wifi_err| format!("{usb_err}\n无线日志回退失败: {wifi_err}"))?,
    };

    loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok(()),
            res = client.next() => match res {
                Ok(line) => {
                    let trimmed = line.trim_end_matches(['\r', '\n', '\0']);
                    if !trimmed.is_empty() {
                        on_line(format!("{trimmed}\n"));
                    }
                }
                Err(e) => return Err(format!("iOS 日志流中断: {e}")),
            }
        }
    }
}
