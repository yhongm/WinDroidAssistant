//! iOS 17+ wireless RemotePairing (`_remotepairing._tcp.local.`) + TLS-PSK CDTunnel.
//!
//! Bypasses `usbmuxd` completely once paired:
//! 1. Discover `_remotepairing._tcp.local.` services via pure-Rust `mdns-sd`
//!    (works on Windows even when Bonjour Service is stopped, and on macOS).
//! 2. Validate mDNS `authTag` against persisted `RpPairingFile` (`alt_irk`).
//! 3. Connect TCP -> `RemotePairingClient` (`attempt_pair_verify` + `validate_pairing`).
//! 4. Call `create_tcp_listener()` -> connect TCP -> `connect_tls_psk_tunnel_native()`.
//! 5. Wrap the resulting `CdTunnel` in `jktcp::adapter::Adapter` so all downstream
//!    CoreDevice services (DisplayServices, UniversalHID, IndigoHID, etc.) run identically.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use idevice::IdeviceService;
use idevice::provider::UsbmuxdProvider;
use idevice::remote_pairing::{
    PAIRABLE_HOST_SERVICE_TYPE, PairableHost, PairableHostInfo, PeerDevice, RemotePairingClient,
    RemotePairingLockdownService, RpPairingFile, RpPairingSocket, TunnelInfo,
    connect_tls_psk_tunnel_native,
};
use idevice::tcp::adapter::Adapter;
use idevice::tcp::handle::AdapterHandle;
use idevice::usbmuxd::{UsbmuxdAddr, UsbmuxdConnection};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use winadb_domain::{DeviceDescriptor, DevicePlatform, DeviceSerial, DeviceState};

use crate::discovery::format_ios_serial;

pub const REMOTE_PAIRING_SERVICE_TYPE: &str = "_remotepairing._tcp.local.";
pub const MANUAL_PAIRING_SERVICE_TYPE: &str = "_remotepairing-manual-pairing._tcp.local.";
const DEFAULT_DISCOVER_TIMEOUT: Duration = Duration::from_millis(1200);
const SENDING_HOST: &str = "WinDroidAssistant";

/// A discovered `_remotepairing._tcp.local.` endpoint from mDNS.
#[derive(Clone, Debug)]
pub struct DiscoveredRpService {
    pub instance_name: String,
    pub host: IpAddr,
    pub port: u16,
    pub identifier: Option<String>,
    pub auth_tag: Option<String>,
    pub paired_udid: Option<String>,
    pub paired_name: Option<String>,
}

/// A persisted iOS RemotePairing record on disk.
#[derive(Clone, Debug)]
pub struct SavedPairing {
    pub udid: String,
    pub name: String,
    pub model: String,
    pub pairing_file: RpPairingFile,
}

/// Directory storing per-device `RpPairingFile` plists and lightweight metadata.
#[must_use]
pub fn pairing_dir() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("LOCALAPPDATA"))
            .map(PathBuf::from)
    } else {
        std::env::var_os("HOME").map(PathBuf::from)
    };
    base.unwrap_or_else(|| PathBuf::from("."))
        .join(".windroidassistant")
        .join("ios_pairing")
}

fn pairing_plist_path(udid: &str) -> PathBuf {
    pairing_dir().join(format!("{udid}.plist"))
}

fn pairing_meta_path(udid: &str) -> PathBuf {
    pairing_dir().join(format!("{udid}.meta"))
}

/// Load all persisted `RpPairingFile` records from disk.
pub async fn load_saved_pairings() -> Vec<SavedPairing> {
    let dir = pairing_dir();
    let Ok(mut rd) = tokio::fs::read_dir(&dir).await else {
        return Vec::new();
    };
    let mut out = Vec::new();
    while let Ok(Some(entry)) = rd.next_entry().await {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("plist") {
            continue;
        }
        let Some(udid) = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else {
            continue;
        };
        let Ok(pairing_file) = RpPairingFile::read_from_file(&path).await else {
            warn!("failed to read remote pairing plist: {}", path.display());
            continue;
        };
        let (name, model) = read_meta(&udid).await.unwrap_or_else(|| {
            (format!("iPhone ({})", &udid[..udid.len().min(6)]), "iPhone".to_owned())
        });
        out.push(SavedPairing {
            udid,
            name,
            model,
            pairing_file,
        });
    }
    out
}

async fn read_meta(udid: &str) -> Option<(String, String)> {
    let content = tokio::fs::read_to_string(pairing_meta_path(udid)).await.ok()?;
    let mut lines = content.lines();
    let name = lines.next()?.trim().to_owned();
    let model = lines.next().unwrap_or("iPhone").trim().to_owned();
    Some((name, model))
}

async fn save_pairing(
    udid: &str,
    name: &str,
    model: &str,
    pairing_file: &RpPairingFile,
) -> Result<(), String> {
    let dir = pairing_dir();
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("无法创建配对目录 {}: {e}", dir.display()))?;
    let plist_path = pairing_plist_path(udid);
    pairing_file
        .write_to_file(&plist_path)
        .await
        .map_err(|e| format!("保存 RemotePairing 配对文件失败: {e}"))?;
    let meta = format!("{name}\n{model}\n");
    tokio::fs::write(pairing_meta_path(udid), meta)
        .await
        .map_err(|e| format!("保存配对元数据失败: {e}"))?;
    info!("saved RemotePairing record for {udid} ({name})");
    Ok(())
}

/// Remove a saved RemotePairing record for `udid`.
pub async fn delete_pairing(udid: &str) -> Result<(), String> {
    let _ = tokio::fs::remove_file(pairing_plist_path(udid)).await;
    let _ = tokio::fs::remove_file(pairing_meta_path(udid)).await;
    Ok(())
}

/// Browse `_remotepairing._tcp.local.` via macOS `dns-sd` (instant, zero UDP 5353 conflict)
/// or pure-Rust `mdns-sd` on Windows/Linux (works even when Bonjour Service is stopped).
pub async fn discover_remotepairing_services(timeout: Duration) -> Vec<DiscoveredRpService> {
    let saved = load_saved_pairings().await;
    let mut found = tokio::task::spawn_blocking(move || {
        #[cfg(target_os = "macos")]
        {
            let list = browse_dns_sd_blocking(timeout);
            if !list.is_empty() {
                return list;
            }
        }
        browse_mdns_blocking(timeout)
    })
    .await
    .unwrap_or_default();

    for svc in &mut found {
        if let (Some(ident), Some(tag)) = (svc.identifier.as_deref(), svc.auth_tag.as_deref()) {
            for p in &saved {
                if let Some(alt_irk) = p.pairing_file.alt_irk()
                    && PeerDevice::validate_auth_tag(alt_irk, ident, tag)
                {
                    svc.paired_udid = Some(p.udid.clone());
                    svc.paired_name = Some(p.name.clone());
                    break;
                }
            }
        }
    }
    found
}

#[cfg(target_os = "macos")]
fn browse_dns_sd_blocking(timeout: Duration) -> Vec<DiscoveredRpService> {
    use std::io::Read;
    use std::net::ToSocketAddrs;
    use std::process::{Command, Stdio};

    fn run_with_timeout(args: &[&str], limit: Duration) -> String {
        let Ok(mut child) = Command::new("/usr/bin/dns-sd")
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return String::new();
        };
        std::thread::sleep(limit);
        let _ = child.kill();
        let mut out = String::new();
        if let Some(mut stdout) = child.stdout.take() {
            let _ = stdout.read_to_string(&mut out);
        }
        let _ = child.wait();
        out
    }

    let browse_limit = timeout.clamp(Duration::from_millis(400), Duration::from_millis(900));
    let browse_out = run_with_timeout(&["-B", "_remotepairing._tcp", "local."], browse_limit);

    let mut instances: Vec<String> = Vec::new();
    for line in browse_out.lines() {
        if !line.contains(" Add ") || !line.contains("_remotepairing._tcp.") {
            continue;
        }
        if let Some(idx) = line.find("_remotepairing._tcp.") {
            let name = line[idx + "_remotepairing._tcp.".len()..].trim();
            if !name.is_empty() && !instances.iter().any(|x| x == name) {
                instances.push(name.to_owned());
            }
        }
    }

    let mut services = Vec::new();
    for inst in instances {
        let lookup_out = run_with_timeout(
            &["-L", &inst, "_remotepairing._tcp", "local."],
            Duration::from_millis(450),
        );
        let mut host_port: Option<(String, u16)> = None;
        let mut identifier = None;
        let mut auth_tag = None;
        for line in lookup_out.lines() {
            if let Some(idx) = line.find("can be reached at ") {
                let rest = &line[idx + "can be reached at ".len()..];
                let hp = rest.split_whitespace().next().unwrap_or("");
                if let Some((h, p_str)) = hp.rsplit_once(':')
                    && let Ok(p) = p_str.parse::<u16>()
                {
                    host_port = Some((h.trim_end_matches('.').to_owned(), p));
                }
            } else if line.contains("identifier=") || line.contains("authTag=") {
                for tok in line.split_whitespace() {
                    if let Some(v) = tok.strip_prefix("identifier=") {
                        identifier = Some(v.to_owned());
                    } else if let Some(v) = tok.strip_prefix("authTag=") {
                        auth_tag = Some(v.to_owned());
                    }
                }
            }
        }
        let Some((hostname, port)) = host_port else {
            continue;
        };
        let resolved_addrs: Vec<IpAddr> = (hostname.as_str(), port)
            .to_socket_addrs()
            .map(|it| it.map(|sa| sa.ip()).collect())
            .unwrap_or_default();
        let Some(host) = pick_preferred_ip(resolved_addrs) else {
            continue;
        };
        services.push(DiscoveredRpService {
            instance_name: inst,
            host,
            port,
            identifier,
            auth_tag,
            paired_udid: None,
            paired_name: None,
        });
    }
    services
}

fn browse_mdns_blocking(timeout: Duration) -> Vec<DiscoveredRpService> {
    let Ok(mdns) = ServiceDaemon::new() else {
        return Vec::new();
    };
    let Ok(rx_rp) = mdns.browse(REMOTE_PAIRING_SERVICE_TYPE) else {
        let _ = mdns.shutdown();
        return Vec::new();
    };
    let rx_manual = mdns.browse(MANUAL_PAIRING_SERVICE_TYPE).ok();

    let deadline = Instant::now() + timeout;
    let mut services: Vec<DiscoveredRpService> = Vec::new();
    let mut handle_event = |event: ServiceEvent| {
        if let ServiceEvent::ServiceResolved(info) = event {
            let Some(addr) =
                pick_preferred_ip(info.get_addresses().iter().map(|s| s.to_ip_addr()))
            else {
                return;
            };
            let identifier = info
                .get_property_val_str("identifier")
                .map(str::to_owned);
            let auth_tag = info
                .get_property_val_str("authTag")
                .map(str::to_owned);
            let port = info.get_port();
            let instance_name = info.get_fullname().to_owned();
            if let Some(existing) = services
                .iter_mut()
                .find(|s| s.instance_name == instance_name)
            {
                existing.host = addr;
                existing.port = port;
                existing.identifier = identifier;
                existing.auth_tag = auth_tag;
            } else {
                services.push(DiscoveredRpService {
                    instance_name,
                    host: addr,
                    port,
                    identifier,
                    auth_tag,
                    paired_udid: None,
                    paired_name: None,
                });
            }
        }
    };
    while Instant::now() < deadline {
        while let Ok(event) = rx_rp.try_recv() {
            handle_event(event);
        }
        if let Some(ref rx_m) = rx_manual {
            while let Ok(event) = rx_m.try_recv() {
                handle_event(event);
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = mdns.shutdown();
    services
}

fn pick_preferred_ip(addrs: impl IntoIterator<Item = IpAddr>) -> Option<IpAddr> {
    let mut ipv6_fallback = None;
    for ip in addrs {
        match ip {
            IpAddr::V4(v4) if !v4.is_loopback() => return Some(IpAddr::V4(v4)),
            IpAddr::V6(v6) if !v6.is_loopback() && ipv6_fallback.is_none() => {
                ipv6_fallback = Some(IpAddr::V6(v6));
            }
            _ => {}
        }
    }
    ipv6_fallback
}

/// Discover already-paired iOS devices reachable over Wi-Fi via `_remotepairing._tcp`.
pub async fn discover_paired_wifi_devices() -> Vec<DeviceDescriptor> {
    let services = discover_remotepairing_services(DEFAULT_DISCOVER_TIMEOUT).await;
    let saved = load_saved_pairings().await;
    let mut out = Vec::new();
    for svc in services {
        let Some(udid) = svc.paired_udid else {
            continue;
        };
        let meta = saved.iter().find(|p| p.udid == udid);
        let model = meta.map(|m| m.name.clone()).or(svc.paired_name);
        let product = meta.map(|m| m.model.clone());
        let Ok(serial) = DeviceSerial::new(format_ios_serial(&udid)) else {
            continue;
        };
        out.push(DeviceDescriptor {
            serial,
            state: DeviceState::Online,
            platform: DevicePlatform::Ios,
            product,
            model,
            device: Some("Wi-Fi".to_owned()),
            transport_id: Some(u64::from(svc.port)),
        });
    }
    out
}

/// Perform interactive RemotePairing over Wi-Fi:
/// 1. Connects TCP and runs `attempt_pair_verify()`.
/// 2. Starts `client.pair(...)`, which causes the iPhone to display the 6-digit PIN.
/// 3. Invokes `on_pin_prompt()` once the device requests the PIN, then awaits `pin_rx`.
/// 4. Saves the resulting `RpPairingFile` to `~/.windroidassistant/ios_pairing/`.
pub async fn pair_remote_device_interactive<F>(
    host: IpAddr,
    port: u16,
    pin_rx: tokio::sync::oneshot::Receiver<String>,
    on_pin_prompt: F,
) -> Result<SavedPairing, String>
where
    F: FnOnce() + Send + 'static,
{
    let addr = SocketAddr::new(host, port);
    let stream = tokio::time::timeout(Duration::from_secs(6), TcpStream::connect(addr))
        .await
        .map_err(|_| format!("连接 {addr} 超时，请确认与 iPhone 在同一局域网"))?
        .map_err(|e| format!("无法连接 {addr}: {e}"))?;

    let socket = RpPairingSocket::new(stream);
    let mut client = RemotePairingClient::new(socket, SENDING_HOST);
    let mut pairing_file = RpPairingFile::generate(SENDING_HOST);

    let verify_resp = client
        .attempt_pair_verify()
        .await
        .map_err(|e| format!("RemotePairing 握手失败 (attempt_pair_verify): {e}"))?;
    info!("attempt_pair_verify response: {verify_resp:?}");

    let allows_pair_setup = verify_resp
        .as_dictionary()
        .and_then(|d| d.get("deviceOptions"))
        .and_then(|v| v.as_dictionary())
        .and_then(|d| d.get("allowsPairSetup"))
        .and_then(|v| v.as_boolean());
    if allows_pair_setup == Some(false) {
        return Err(
            "该 iPhone 返回 allowsPairSetup=false（iOS 不允许通过 Wi-Fi 直接发起配对）。请改用：1) 插上 USB 点击「USB 启用无线配对」；或 2) iOS 27+ 点击「开启反向配对广播」并在手机「设置 → 开发者」中连接。".to_owned(),
        );
    }

    let pin_rx = std::sync::Arc::new(tokio::sync::Mutex::new(Some(pin_rx)));
    let on_prompt = std::sync::Arc::new(std::sync::Mutex::new(Some(on_pin_prompt)));

    let pair_fut = client.pair(&mut pairing_file, move || {
        let pin_rx = std::sync::Arc::clone(&pin_rx);
        let on_prompt = std::sync::Arc::clone(&on_prompt);
        async move {
            if let Ok(mut guard) = on_prompt.lock()
                && let Some(cb) = guard.take()
            {
                cb();
            }
            let rx_opt = pin_rx.lock().await.take();
            match rx_opt {
                Some(rx) => rx.await.unwrap_or_default().trim().to_owned(),
                None => String::new(),
            }
        }
    });
    tokio::time::timeout(Duration::from_secs(45), pair_fut)
        .await
        .map_err(|_| "等待 iPhone 配对确认超时 (45s)。请保持 iPhone 解锁亮屏，或先通过 USB 在「访达/Apple 设备」中完成信任".to_owned())?
        .map_err(|e| format!("RemotePairing 配对失败: {e}"))?;

    let peer = client
        .paired_peer_device()
        .map_err(|e| format!("配对完成但未返回设备信息: {e}"))?;
    let udid = peer.remotepairing_udid.clone();
    let name = peer.name.clone();
    let model = peer.model.clone();

    save_pairing(&udid, &name, &model, &pairing_file).await?;
    Ok(SavedPairing {
        udid,
        name,
        model,
        pairing_file,
    })
}

/// Convenience wrapper for single-shot pairing when the 6-digit PIN is already known.
pub async fn pair_remote_device(
    host: IpAddr,
    port: u16,
    pin: String,
) -> Result<SavedPairing, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let _ = tx.send(pin);
    pair_remote_device_interactive(host, port, rx, || {}).await
}

/// Establish a wireless CoreDevice CDTunnel (TLS-PSK over TCP) bypassing `usbmuxd`.
pub async fn open_remote_tunnel(udid: &str) -> Result<(AdapterHandle, TunnelInfo), String> {
    let mut saved = load_saved_pairings()
        .await
        .into_iter()
        .find(|p| p.udid == udid)
        .ok_or_else(|| "未找到该 iPhone 的无线 RemotePairing 配对记录，请先在「iOS 无线配对」中配对".to_owned())?;

    let services = discover_remotepairing_services(Duration::from_millis(2000)).await;
    let svc = services
        .into_iter()
        .find(|s| s.paired_udid.as_deref() == Some(udid))
        .ok_or_else(|| "局域网内未发现已配对的 iPhone (_remotepairing._tcp)，请确认在同一 Wi-Fi 且手机未休眠".to_owned())?;

    let rp_addr = SocketAddr::new(svc.host, svc.port);
    let rp_stream = tokio::time::timeout(Duration::from_secs(6), TcpStream::connect(rp_addr))
        .await
        .map_err(|_| format!("连接无线配对端口 {rp_addr} 超时"))?
        .map_err(|e| format!("连接无线配对端口 {rp_addr} 失败: {e}"))?;

    let socket = RpPairingSocket::new(rp_stream);
    let mut client = RemotePairingClient::new(socket, SENDING_HOST);
    client
        .attempt_pair_verify()
        .await
        .map_err(|e| format!("无线 pair-verify 失败: {e}"))?;
    client
        .validate_pairing(&mut saved.pairing_file)
        .await
        .map_err(|e| format!("无线配对校验失败（可能需要重新配对）: {e}"))?;

    let tunnel_port = client
        .create_tcp_listener()
        .await
        .map_err(|e| format!("请求设备开启 TLS-PSK 隧道监听端口失败: {e}"))?;

    let tunnel_addr = SocketAddr::new(svc.host, tunnel_port);
    let tunnel_stream = tokio::time::timeout(Duration::from_secs(6), TcpStream::connect(tunnel_addr))
        .await
        .map_err(|_| format!("连接 TLS-PSK 隧道端口 {tunnel_addr} 超时"))?
        .map_err(|e| format!("连接 TLS-PSK 隧道端口 {tunnel_addr} 失败: {e}"))?;

    let cd_tunnel = connect_tls_psk_tunnel_native(tunnel_stream, client.encryption_key())
        .await
        .map_err(|e| format!("TLS-PSK / CDTunnel 握手失败: {e}"))?;

    let info = cd_tunnel.info.clone();
    let our_ip: IpAddr = info
        .client_address
        .parse()
        .map_err(|e| format!("无效隧道客户端 IP {}: {e}", info.client_address))?;
    let their_ip: IpAddr = info
        .server_address
        .parse()
        .map_err(|e| format!("无效隧道服务端 IP {}: {e}", info.server_address))?;
    let mtu = usize::from(info.mtu);
    let raw_stream = cd_tunnel.into_inner();
    let mut adapter = Adapter::new(Box::new(raw_stream), our_ip, their_ip);
    adapter.set_mss(mtu.min(8192).saturating_sub(60).max(512));
    info!(
        "opened wireless RemotePairing TLS-PSK tunnel to {udid} ({tunnel_addr}, rsd_port={})",
        info.server_rsd_port
    );
    Ok((adapter.to_async_handle(), info))
}

/// Pair with a USB-connected iOS 17+ device over `com.apple.dt.remotepairingdeviced.lockdown`.
///
/// Once saved to `~/.windroidassistant/ios_pairing/<udid>.plist`, the device can
/// be unplugged and reconnected directly over Wi-Fi via `_remotepairing._tcp` +
/// TLS-PSK CDTunnel without `usbmuxd`.
pub async fn pair_via_usb_lockdown(udid: &str) -> Result<SavedPairing, String> {
    let clean_udid = crate::discovery::raw_udid(udid);
    let mut mux = UsbmuxdConnection::default()
        .await
        .map_err(|e| format!("{}: {e}", crate::environment::usbmuxd_error_message()))?;
    let dev = mux
        .get_device(clean_udid)
        .await
        .map_err(|e| format!("未找到 USB 连接的 iOS 设备 {clean_udid}: {e}"))?;

    let provider = UsbmuxdProvider {
        addr: UsbmuxdAddr::default(),
        tag: 10,
        udid: dev.udid.clone(),
        device_id: dev.device_id,
        label: SENDING_HOST.to_owned(),
    };

    let service = RemotePairingLockdownService::connect(&provider)
        .await
        .map_err(|e| {
            format!(
                "无法连接 com.apple.dt.remotepairingdeviced.lockdown（请确认 iOS 17+、已信任电脑且开启开发者模式）: {e}"
            )
        })?;
    let mut client = service
        .into_client(SENDING_HOST)
        .map_err(|e| format!("初始化 RemotePairing USB 客户端失败: {e}"))?;
    let mut pairing_file = RpPairingFile::generate(SENDING_HOST);

    let verify_resp = client
        .attempt_pair_verify()
        .await
        .map_err(|e| format!("USB RemotePairing 握手失败 (attempt_pair_verify): {e}"))?;
    info!("USB lockdown attempt_pair_verify response: {verify_resp:?}");

    // Required state transition on `remotepairingdeviced`: send `verifyManualPairing`
    // (expected to fail with `PairVerifyFailed` and emit `pairVerifyFailed`) before
    // `setupManualPairing`, otherwise iOS silently ignores the pair-setup request.
    match client.validate_pairing(&mut pairing_file).await {
        Ok(()) => info!("USB RemotePairing validate_pairing unexpectedly succeeded"),
        Err(e) => info!("USB RemotePairing validate_pairing returned (expected before pair): {e}"),
    }

    let pair_fut = client.pair(&mut pairing_file, || async { "000000".to_owned() });
    tokio::time::timeout(Duration::from_secs(45), pair_fut)
        .await
        .map_err(|_| "等待 USB 无线配对确认超时 (45s)，请在 iPhone 解锁亮屏并点击「信任/允许」".to_owned())?
        .map_err(|e| format!("USB RemotePairing 配对失败: {e}"))?;

    let peer = client
        .paired_peer_device()
        .map_err(|e| format!("USB 配对完成但未返回设备信息: {e}"))?;
    let saved_udid = if peer.remotepairing_udid.is_empty() {
        dev.udid.clone()
    } else {
        peer.remotepairing_udid.clone()
    };
    let name = peer.name.clone();
    let model = peer.model.clone();

    save_pairing(&saved_udid, &name, &model, &pairing_file).await?;
    Ok(SavedPairing {
        udid: saved_udid,
        name,
        model,
        pairing_file,
    })
}

/// Lifecycle events emitted by the iOS 27+ `PairableHost` responder.
#[derive(Clone, Debug)]
pub enum PairableHostEvent {
    Advertising { port: u16, host_name: String },
    PinReady(String),
    Paired(SavedPairing),
    Stopped,
    Failed(String),
}

fn host_display_name() -> String {
    let raw = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_default();
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(SENDING_HOST) {
        SENDING_HOST.to_owned()
    } else {
        format!("WinDroidAssistant ({trimmed})")
    }
}

struct MdnsAdvertiserGuard {
    #[cfg(target_os = "macos")]
    child: Option<std::process::Child>,
    daemon: Option<ServiceDaemon>,
}

impl Drop for MdnsAdvertiserGuard {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(d) = self.daemon.take() {
            let _ = d.shutdown();
        }
    }
}

fn register_pairable_host_mdns(
    instance_name: &str,
    port: u16,
    txt_records: &[(String, String)],
) -> Result<MdnsAdvertiserGuard, String> {
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("/usr/bin/dns-sd");
        cmd.args([
            "-R",
            instance_name,
            "_remotepairing-pairable-host._tcp",
            "local.",
            &port.to_string(),
        ]);
        for (k, v) in txt_records {
            cmd.arg(format!("{k}={v}"));
        }
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Ok(child) = cmd.spawn() {
            return Ok(MdnsAdvertiserGuard {
                child: Some(child),
                daemon: None,
            });
        }
    }

    let daemon = ServiceDaemon::new().map_err(|e| format!("启动 mDNS 广播失败: {e}"))?;
    let host_label = format!("{instance_name}.local.");
    let properties: Vec<(&str, &str)> = txt_records
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let info = ServiceInfo::new(
        PAIRABLE_HOST_SERVICE_TYPE,
        instance_name,
        &host_label,
        "",
        port,
        properties.as_slice(),
    )
    .map_err(|e| format!("创建 mDNS 服务记录失败: {e}"))?
    .enable_addr_auto();
    daemon
        .register(info)
        .map_err(|e| format!("注册 _remotepairing-pairable-host._tcp 失败: {e}"))?;
    Ok(MdnsAdvertiserGuard {
        #[cfg(target_os = "macos")]
        child: None,
        daemon: Some(daemon),
    })
}

/// Advertise this computer as an iOS 27+ `_remotepairing-pairable-host._tcp` responder.
///
/// The user opens **Settings → Developer → Paired Computers** (or pair prompt) on
/// the iPhone, taps this computer, and enters the 6-digit PIN emitted via
/// [`PairableHostEvent::PinReady`].
pub async fn run_pairable_host<F>(cancel: CancellationToken, on_event: F)
where
    F: Fn(PairableHostEvent) + Send + Sync + 'static,
{
    let host_name = host_display_name();
    let mut pairing_file = RpPairingFile::generate(&host_name);
    let mut host_info = PairableHostInfo::generate(&host_name, "Mac17,7");
    host_info.identifier = pairing_file.identifier.clone();

    let listener = match TcpListener::bind("0.0.0.0:0").await {
        Ok(l) => l,
        Err(e) => {
            on_event(PairableHostEvent::Failed(format!(
                "无法监听本地端口以开启反向配对广播: {e}"
            )));
            return;
        }
    };
    let port = match listener.local_addr() {
        Ok(addr) => addr.port(),
        Err(e) => {
            on_event(PairableHostEvent::Failed(format!(
                "无法获取监听端口: {e}"
            )));
            return;
        }
    };

    let txt = host_info.mdns_txt_records(&pairing_file.identifier);
    let _mdns_guard = match register_pairable_host_mdns(&pairing_file.identifier, port, &txt) {
        Ok(g) => g,
        Err(e) => {
            on_event(PairableHostEvent::Failed(e));
            return;
        }
    };

    info!(
        "advertising _remotepairing-pairable-host._tcp as '{host_name}' on port {port} (id={})",
        pairing_file.identifier
    );
    on_event(PairableHostEvent::Advertising { port, host_name });

    let stream = tokio::select! {
        () = cancel.cancelled() => {
            on_event(PairableHostEvent::Stopped);
            return;
        }
        res = listener.accept() => match res {
            Ok((stream, peer_addr)) => {
                info!("incoming PairableHost connection from {peer_addr}");
                stream
            }
            Err(e) => {
                on_event(PairableHostEvent::Failed(format!("接受 iPhone 连接失败: {e}")));
                return;
            }
        }
    };

    let socket = RpPairingSocket::new_device(stream);
    let mut host = PairableHost::new(socket, host_info);
    let on_event_arc = std::sync::Arc::new(on_event);
    let on_pin = std::sync::Arc::clone(&on_event_arc);

    let accept_res = tokio::select! {
        () = cancel.cancelled() => {
            on_event_arc(PairableHostEvent::Stopped);
            return;
        }
        res = host.accept(&mut pairing_file, move |pin| {
            let on_pin = std::sync::Arc::clone(&on_pin);
            async move {
                on_pin(PairableHostEvent::PinReady(pin));
            }
        }) => res,
    };

    match accept_res {
        Ok(peer) => {
            if let Err(e) = save_pairing(
                &peer.remotepairing_udid,
                &peer.name,
                &peer.model,
                &pairing_file,
            )
            .await
            {
                on_event_arc(PairableHostEvent::Failed(e));
                return;
            }
            on_event_arc(PairableHostEvent::Paired(SavedPairing {
                udid: peer.remotepairing_udid,
                name: peer.name,
                model: peer.model,
                pairing_file,
            }));
        }
        Err(e) => {
            on_event_arc(PairableHostEvent::Failed(format!(
                "PairableHost 反向配对失败: {e}"
            )));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn pick_preferred_ip_prefers_non_loopback_ipv4() {
        let addrs = [
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)),
        ];
        assert_eq!(
            pick_preferred_ip(addrs),
            Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)))
        );
    }

    #[test]
    fn pick_preferred_ip_falls_back_to_ipv6_and_skips_loopback() {
        let v6 = IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 2));
        assert_eq!(
            pick_preferred_ip([IpAddr::V6(Ipv6Addr::LOCALHOST), v6]),
            Some(v6)
        );
        assert_eq!(pick_preferred_ip([IpAddr::V4(Ipv4Addr::LOCALHOST)]), None);
        assert_eq!(pick_preferred_ip([]), None);
    }

    #[test]
    fn pairing_paths_use_udid_and_expected_extensions() {
        let plist = pairing_plist_path("00008110-001234567890001E");
        let meta = pairing_meta_path("00008110-001234567890001E");
        assert_eq!(plist.extension().and_then(|e| e.to_str()), Some("plist"));
        assert_eq!(meta.extension().and_then(|e| e.to_str()), Some("meta"));
        assert_eq!(
            plist.file_stem().and_then(|s| s.to_str()),
            Some("00008110-001234567890001E")
        );
    }
}
