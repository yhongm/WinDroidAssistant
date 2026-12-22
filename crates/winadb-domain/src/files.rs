use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{device::DeviceTarget, path::RemotePath};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteFileKind {
    Directory,
    File,
    Symlink,
    Other,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RemoteFileEntry {
    pub path: RemotePath,
    pub name: String,
    pub kind: RemoteFileKind,
    /// For symlinks: the kind of the entry the link resolves to, so the UI
    /// can treat a link to a directory like a directory. `None` when the
    /// entry is not a symlink or its target does not exist.
    #[serde(default)]
    pub target_kind: Option<RemoteFileKind>,
    pub size_bytes: Option<u64>,
    pub modified_unix_seconds: Option<i64>,
    pub permissions: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DirectoryListing {
    pub target: DeviceTarget,
    pub directory: RemotePath,
    pub entries: Vec<RemoteFileEntry>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileTransferDirection {
    Upload,
    Download,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OverwritePolicy {
    Deny,
    ReplaceConfirmed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FileTransferSummary {
    pub direction: FileTransferDirection,
    pub target: DeviceTarget,
    pub remote_path: RemotePath,
    pub local_path: PathBuf,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteFileMutationKind {
    CreateDirectory,
    Rename,
    DeleteFile,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RemoteFileMutationSummary {
    pub kind: RemoteFileMutationKind,
    pub target: DeviceTarget,
    pub path: RemotePath,
    pub destination: Option<RemotePath>,
}
