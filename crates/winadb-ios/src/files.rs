//! iOS media directory file management over AFC (`com.apple.afc`).
//!
//! Access is scoped to `/var/mobile/Media` (DCIM, Downloads, Books, etc.)
//! per iOS sandbox rules.

use std::path::Path;

use idevice::IdeviceService;
use idevice::RsdService;
use idevice::afc::AfcClient;
use idevice::afc::opcode::AfcFopenMode;
use idevice::provider::UsbmuxdProvider;
use idevice::rsd::RsdHandshake;
use idevice::usbmuxd::{UsbmuxdAddr, UsbmuxdConnection};
use winadb_domain::{RemoteFileEntry, RemoteFileKind, RemotePath};

use crate::discovery::raw_udid;

async fn connect_afc(serial: &str) -> Result<AfcClient, String> {
    let udid = raw_udid(serial);
    match connect_afc_usb(udid).await {
        Ok(client) => Ok(client),
        Err(usb_err) => connect_afc_wireless(udid)
            .await
            .map_err(|wifi_err| format!("{usb_err}\n无线 AFC 回退失败: {wifi_err}")),
    }
}

async fn connect_afc_usb(udid: &str) -> Result<AfcClient, String> {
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
        tag: 40,
        udid: dev.udid,
        device_id: dev.device_id,
        label: "WinDroidAssistant".to_owned(),
    };
    AfcClient::connect(&provider)
        .await
        .map_err(|e| format!("连接 iOS AFC 文件服务失败: {e}"))
}

async fn connect_afc_wireless(udid: &str) -> Result<AfcClient, String> {
    let (mut handle, info) = crate::remote_pairing::open_remote_tunnel(udid).await?;
    let rsd_stream = handle
        .connect(info.server_rsd_port)
        .await
        .map_err(|e| format!("连接 RSD 端口 {} 失败: {e}", info.server_rsd_port))?;
    let handshake = RsdHandshake::new(rsd_stream)
        .await
        .map_err(|e| format!("RSD 握手失败: {e}"))?;
    let svc_name = <AfcClient as RsdService>::rsd_service_name();
    let svc = handshake
        .services
        .get(svc_name.as_ref())
        .ok_or_else(|| format!("设备未暴露无线 AFC 服务 ({svc_name})"))?;
    let stream = handle
        .connect(svc.port)
        .await
        .map_err(|e| format!("连接无线 AFC 端口 {} 失败: {e}", svc.port))?;
    <AfcClient as RsdService>::from_stream(Box::new(stream))
        .await
        .map_err(|e| format!("初始化无线 AFC 客户端失败: {e}"))
}

/// List files and directories under an AFC path (root is `/`).
pub async fn list_ios_dir(
    serial: &str,
    path: &RemotePath,
) -> Result<Vec<RemoteFileEntry>, String> {
    let mut afc = connect_afc(serial).await?;
    let names = afc
        .list_dir(path.as_str())
        .await
        .map_err(|e| format!("读取 iOS 目录 {} 失败: {e}", path.as_str()))?;

    let mut entries = Vec::new();
    for name in names {
        if name == "." || name == ".." {
            continue;
        }
        let Ok(entry_path) = path.join_component(&name) else {
            continue;
        };
        let (kind, size_bytes, modified_unix_seconds) =
            match afc.get_file_info(entry_path.as_str()).await {
                Ok(info) => {
                    let kind = match info.st_ifmt.as_str() {
                        "S_IFDIR" => RemoteFileKind::Directory,
                        "S_IFREG" => RemoteFileKind::File,
                        "S_IFLNK" => RemoteFileKind::Symlink,
                        _ => RemoteFileKind::Other,
                    };
                    let modified = info.modified.and_utc().timestamp();
                    (kind, Some(info.size as u64), Some(modified))
                }
                Err(_) => (RemoteFileKind::Other, None, None),
            };
        entries.push(RemoteFileEntry {
            path: entry_path,
            name,
            kind,
            target_kind: None,
            size_bytes,
            modified_unix_seconds,
            permissions: None,
        });
    }
    entries.sort_by(|a, b| {
        let a_dir = matches!(a.kind, RemoteFileKind::Directory);
        let b_dir = matches!(b.kind, RemoteFileKind::Directory);
        b_dir.cmp(&a_dir).then_with(|| a.name.cmp(&b.name))
    });
    Ok(entries)
}

/// Download a file from the iOS AFC share to a local path.
pub async fn pull_ios_file(
    serial: &str,
    remote: &RemotePath,
    local: &Path,
) -> Result<(), String> {
    let mut afc = connect_afc(serial).await?;
    let mut file = afc
        .open(remote.as_str(), AfcFopenMode::RdOnly)
        .await
        .map_err(|e| format!("打开 iOS 文件 {} 失败: {e}", remote.as_str()))?;
    let data = file
        .read_entire()
        .await
        .map_err(|e| format!("读取 iOS 文件 {} 失败: {e}", remote.as_str()))?;
    tokio::fs::write(local, data)
        .await
        .map_err(|e| format!("保存本地文件 {} 失败: {e}", local.display()))
}

/// Upload a local file to the iOS AFC share.
pub async fn push_ios_file(
    serial: &str,
    local: &Path,
    remote: &RemotePath,
) -> Result<(), String> {
    let data = tokio::fs::read(local)
        .await
        .map_err(|e| format!("读取本地文件 {} 失败: {e}", local.display()))?;
    let mut afc = connect_afc(serial).await?;
    let mut file = afc
        .open(remote.as_str(), AfcFopenMode::WrOnly)
        .await
        .map_err(|e| format!("创建 iOS 文件 {} 失败: {e}", remote.as_str()))?;
    file.write_entire(&data)
        .await
        .map_err(|e| format!("写入 iOS 文件 {} 失败: {e}", remote.as_str()))
}

/// Create a directory in the iOS AFC share.
pub async fn create_ios_dir(serial: &str, path: &RemotePath) -> Result<(), String> {
    let mut afc = connect_afc(serial).await?;
    afc.mk_dir(path.as_str())
        .await
        .map_err(|e| format!("新建 iOS 目录 {} 失败: {e}", path.as_str()))
}

/// Rename/move a path in the iOS AFC share.
pub async fn rename_ios_path(
    serial: &str,
    from: &RemotePath,
    to: &RemotePath,
) -> Result<(), String> {
    let mut afc = connect_afc(serial).await?;
    afc.rename(from.as_str(), to.as_str())
        .await
        .map_err(|e| format!("重命名 iOS 路径失败: {e}"))
}

/// Recursively remove a file or directory in the iOS AFC share.
pub async fn delete_ios_path(serial: &str, path: &RemotePath) -> Result<(), String> {
    let mut afc = connect_afc(serial).await?;
    afc.remove_all(path.as_str())
        .await
        .map_err(|e| format!("删除 iOS 路径 {} 失败: {e}", path.as_str()))
}
