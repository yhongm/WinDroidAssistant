use std::path::PathBuf;

use crate::{
    apps::{
        ApplicationAction, ApplicationDetails, ApplicationIconData, ApplicationSnapshot,
        PackageName,
    },
    device::{AdbEndpoint, DeviceOverview, DeviceSerial, DeviceSnapshot, DeviceTarget},
    error::BridgeError,
    files::{
        DirectoryListing, FileTransferDirection, FileTransferSummary, OverwritePolicy,
        RemoteFileMutationKind, RemoteFileMutationSummary,
    },
    layout::LayoutSnapshot,
    mirror::MirrorInput,
    operation::OperationId,
    path::RemotePath,
    process::{PerformanceSnapshot, ProcessSnapshot},
    screenshot::{ScreenshotData, ScreenshotFormat},
    shell::{LogcatSessionId, ShellInput, ShellSessionId, ShellSize},
    webview::WebViewPage,
};

#[derive(Clone, Debug, PartialEq)]
pub enum BackendCommand {
    RefreshDevices,
    ConnectDevice(AdbEndpoint),
    DisconnectDevice(AdbEndpoint),
    SelectDevice(Option<DeviceSerial>),
    LoadOverview(DeviceSerial),
    LoadProcesses(DeviceTarget),
    LoadPerformance(DeviceTarget),
    LoadApplications(DeviceTarget),
    LoadApplicationDetails {
        request_id: OperationId,
        target: DeviceTarget,
        package: PackageName,
    },
    RunApplicationAction {
        request_id: OperationId,
        action: ApplicationAction,
        target: DeviceTarget,
        package: PackageName,
    },
    LoadApplicationIcons {
        target: DeviceTarget,
        packages: Vec<PackageName>,
    },
    OpenShell {
        target: DeviceTarget,
        session_id: ShellSessionId,
        size: ShellSize,
    },
    WriteShell {
        session_id: ShellSessionId,
        input: ShellInput,
    },
    ResizeShell {
        session_id: ShellSessionId,
        size: ShellSize,
    },
    CloseShell(ShellSessionId),
    CaptureScreenshot {
        request_id: OperationId,
        target: DeviceTarget,
        format: ScreenshotFormat,
    },
    ListDirectory {
        request_id: OperationId,
        target: DeviceTarget,
        path: RemotePath,
    },
    UploadFile {
        request_id: OperationId,
        target: DeviceTarget,
        local_path: PathBuf,
        remote_path: RemotePath,
        overwrite: OverwritePolicy,
    },
    DownloadFile {
        request_id: OperationId,
        target: DeviceTarget,
        remote_path: RemotePath,
        local_path: PathBuf,
        overwrite: OverwritePolicy,
    },
    CancelFileOperation(OperationId),
    CreateDirectory {
        request_id: OperationId,
        target: DeviceTarget,
        path: RemotePath,
    },
    RenameRemoteEntry {
        request_id: OperationId,
        target: DeviceTarget,
        source: RemotePath,
        destination: RemotePath,
    },
    DeleteRemoteFile {
        request_id: OperationId,
        target: DeviceTarget,
        path: RemotePath,
        confirmed: bool,
    },
    StartLogcat {
        target: DeviceTarget,
        session_id: LogcatSessionId,
    },
    StopLogcat(LogcatSessionId),
    CaptureLayout {
        request_id: OperationId,
        target: DeviceTarget,
    },
    ListWebviewSockets {
        request_id: OperationId,
        target: DeviceTarget,
    },
    ListWebviewPages {
        request_id: OperationId,
        target: DeviceTarget,
        socket: String,
        port: u16,
    },
    InstallApk {
        request_id: OperationId,
        target: DeviceTarget,
        apk_path: PathBuf,
    },
    PairDevice {
        request_id: OperationId,
        host: String,
        port: u16,
        code: String,
    },
    EnableTcpIp {
        request_id: OperationId,
        serial: DeviceSerial,
        port: u16,
    },
    ListMdnsServices,
    StartMirror {
        request_id: OperationId,
        target: DeviceTarget,
        max_size: Option<u32>,
        video_bit_rate: u32,
    },
    StopMirror,
    StartMirrorRecording,
    StopMirrorRecording,
    SendKeyEvent {
        target: DeviceTarget,
        keycode: u32,
    },
    MirrorControl(MirrorInput),
}

#[derive(Clone, Debug, PartialEq)]
pub enum BackendEvent {
    AdbReady {
        path: String,
        version: String,
    },
    AdbUnavailable(BridgeError),
    AdbConnecting(AdbEndpoint),
    AdbConnected(AdbEndpoint),
    AdbConnectFailed {
        endpoint: AdbEndpoint,
        error: BridgeError,
    },
    DevicesChanged(DeviceSnapshot),
    OverviewLoading(DeviceSerial),
    OverviewLoaded(DeviceOverview),
    ProcessesLoading(DeviceTarget),
    ProcessesLoaded(ProcessSnapshot),
    ProcessesFailed {
        target: DeviceTarget,
        error: BridgeError,
    },
    PerformanceLoading(DeviceTarget),
    PerformanceLoaded(PerformanceSnapshot),
    PerformanceFailed {
        target: DeviceTarget,
        error: BridgeError,
    },
    ApplicationsLoading(DeviceTarget),
    ApplicationsLoaded(ApplicationSnapshot),
    ApplicationsFailed {
        target: DeviceTarget,
        error: BridgeError,
    },
    ApplicationDetailsLoading {
        request_id: OperationId,
        target: DeviceTarget,
        package: PackageName,
    },
    ApplicationDetailsLoaded {
        request_id: OperationId,
        details: ApplicationDetails,
    },
    ApplicationDetailsFailed {
        request_id: OperationId,
        target: DeviceTarget,
        package: PackageName,
        error: BridgeError,
    },
    ApplicationActionStarted {
        request_id: OperationId,
        action: ApplicationAction,
        target: DeviceTarget,
        package: PackageName,
    },
    ApplicationActionCompleted {
        request_id: OperationId,
        action: ApplicationAction,
        target: DeviceTarget,
        package: PackageName,
    },
    ApplicationActionFailed {
        request_id: OperationId,
        action: ApplicationAction,
        target: DeviceTarget,
        package: PackageName,
        error: BridgeError,
    },
    ApplicationIconLoaded {
        target: DeviceTarget,
        package: PackageName,
        icon: ApplicationIconData,
    },
    ApkInstallLoading {
        request_id: OperationId,
        target: DeviceTarget,
    },
    ApkInstallFinished {
        request_id: OperationId,
        target: DeviceTarget,
    },
    ApkInstallFailed {
        request_id: OperationId,
        target: DeviceTarget,
        error: BridgeError,
    },
    PairFinished {
        request_id: OperationId,
    },
    PairFailed {
        request_id: OperationId,
        error: BridgeError,
    },
    TcpIpEnabled {
        request_id: OperationId,
        serial: DeviceSerial,
    },
    TcpIpFailed {
        request_id: OperationId,
        serial: DeviceSerial,
        error: BridgeError,
    },
    MdnsServicesLoaded {
        services: Vec<crate::device::MdnsService>,
    },
    MdnsFailed {
        error: BridgeError,
    },
    MirrorStarted {
        request_id: OperationId,
        target: DeviceTarget,
        width: u32,
        height: u32,
    },
    MirrorStopped {
        request_id: OperationId,
        target: DeviceTarget,
    },
    MirrorFailed {
        request_id: OperationId,
        target: DeviceTarget,
        error: BridgeError,
    },
    MirrorRecordingSaved {
        target: DeviceTarget,
        path: PathBuf,
        frames: u64,
    },
    MirrorRecordingFailed {
        target: DeviceTarget,
        error: BridgeError,
    },
    MirrorControlReady {
        request_id: OperationId,
        target: DeviceTarget,
    },
    MirrorControlFailed {
        request_id: OperationId,
        target: DeviceTarget,
        error: BridgeError,
    },
    OperationFailed(BridgeError),
    ShellOpened {
        target: DeviceTarget,
        session_id: ShellSessionId,
    },
    ShellOutput {
        session_id: ShellSessionId,
        bytes: Vec<u8>,
    },
    ShellClosed {
        session_id: ShellSessionId,
        exit_code: Option<i32>,
    },
    ShellFailed {
        session_id: ShellSessionId,
        error: BridgeError,
    },
    LogcatStarted {
        target: DeviceTarget,
        session_id: LogcatSessionId,
    },
    LogcatOutput {
        session_id: LogcatSessionId,
        bytes: Vec<u8>,
    },
    LogcatClosed {
        session_id: LogcatSessionId,
    },
    LogcatFailed {
        session_id: LogcatSessionId,
        error: BridgeError,
    },
    LayoutLoading {
        request_id: OperationId,
        target: DeviceTarget,
    },
    LayoutCaptured {
        request_id: OperationId,
        snapshot: LayoutSnapshot,
    },
    LayoutFailed {
        request_id: OperationId,
        target: DeviceTarget,
        error: BridgeError,
    },
    WebviewSocketsLoading {
        request_id: OperationId,
        target: DeviceTarget,
    },
    WebviewSocketsLoaded {
        request_id: OperationId,
        target: DeviceTarget,
        sockets: Vec<String>,
    },
    WebviewPagesLoading {
        request_id: OperationId,
        target: DeviceTarget,
        socket: String,
    },
    WebviewPagesLoaded {
        request_id: OperationId,
        target: DeviceTarget,
        socket: String,
        port: u16,
        pages: Vec<WebViewPage>,
    },
    WebviewFailed {
        request_id: OperationId,
        target: DeviceTarget,
        error: BridgeError,
    },
    ScreenshotLoading {
        request_id: OperationId,
        target: DeviceTarget,
        format: ScreenshotFormat,
    },
    ScreenshotCaptured {
        request_id: OperationId,
        target: DeviceTarget,
        data: ScreenshotData,
    },
    ScreenshotFailed {
        request_id: OperationId,
        target: DeviceTarget,
        error: BridgeError,
    },
    DirectoryLoading {
        request_id: OperationId,
        target: DeviceTarget,
        path: RemotePath,
    },
    DirectoryLoaded {
        request_id: OperationId,
        listing: DirectoryListing,
    },
    DirectoryFailed {
        request_id: OperationId,
        target: DeviceTarget,
        path: RemotePath,
        error: BridgeError,
    },
    FileTransferStarted {
        request_id: OperationId,
        direction: FileTransferDirection,
        target: DeviceTarget,
        remote_path: RemotePath,
        local_path: PathBuf,
    },
    FileTransferCompleted {
        request_id: OperationId,
        summary: FileTransferSummary,
    },
    FileTransferFailed {
        request_id: OperationId,
        target: DeviceTarget,
        error: BridgeError,
    },
    FileTransferCancelled {
        request_id: OperationId,
        target: DeviceTarget,
    },
    FileMutationStarted {
        request_id: OperationId,
        kind: RemoteFileMutationKind,
        target: DeviceTarget,
        path: RemotePath,
        destination: Option<RemotePath>,
    },
    FileMutationCompleted {
        request_id: OperationId,
        summary: RemoteFileMutationSummary,
    },
    FileMutationFailed {
        request_id: OperationId,
        target: DeviceTarget,
        error: BridgeError,
    },
}
