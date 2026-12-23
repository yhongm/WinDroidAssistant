# WinDroidAssistant

[English](README.md) | **中文**

基于 Rust (`egui` / `eframe` + `tokio`) 的 Android 远程投屏与设备管理桌面工具，支持 Windows 与 macOS，内置 ADB 自动定位与打包分发，开箱即用。

**作者**: [yhongm](https://github.com/yhongm) · **仓库**: [WinDroidAssistant](https://github.com/yhongm/WinDroidAssistant) · **协议**: [MIT](LICENSE)

---

## 程序截图

### Windows 端
![WinDroidAssistant Windows 截图](assets/screenshots/windows-main.jpg)

### macOS 端（英文界面与截图预览）
![WinDroidAssistant macOS 英文界面截图](assets/screenshots/macos-main.jpg)

### macOS 端（中文界面与关于弹窗）
![WinDroidAssistant macOS 中文界面截图](assets/screenshots/macos-about-zh.jpg)

## 功能特性

- **设备管理与无线调试**
  - USB、IP:端口、mDNS/TLS 设备自动发现与单在线设备自动连接
  - Android 11+ 二维码扫码无线配对（免输 IP 与配对码）
  - mDNS 配对服务点击直接弹出配对码输入窗
  - 一键开启 TCP/IP（`5555` 端口）、断开当前选中设备
- **低延迟投屏与遥控**
  - 兼容 `scrcpy` 协议并基于 `openh264` 解码，支持鼠标点击/滑动/滚轮、右键返回、中键回桌面、键盘输入
  - 支持动态调整最大分辨率（原生 ~ 540p）与码率（2M ~ 16M）
  - 支持系统分辨率（`wm size`）与屏幕密度（`wm density`）快捷调整与恢复
  - **仅远程桌面模式**：无边框透明窗口，投屏画面四角紧贴「移动 / 返回 / 缩放」手势图标
- **一体化工作区**
  - **文件管理**：目录浏览、上传、下载、新建文件夹、重命名、删除
  - **应用管理**：包名过滤、隐藏系统应用、安装 APK、启动/停止应用
  - **实时日志（Logcat）**：按级别、关键字、Tag、包名（自动解析 PID）过滤
  - **终端命令（Shell）**：交互式 `adb shell`
  - **设备信息**：型号、Android/API 版本、ABI、内核、SoC、电量、内存、存储、屏幕与网络参数
- **界面与效率**
  - 自绘矢量图标（不依赖系统图标字体），支持「精简 UI」模式与窄屏自动折叠
  - 配置自动持久化（精简模式、侧栏折叠、投屏参数、常用连接地址）
  - 点击截图自动以 `WinDroidAssistant_YYYYMMDD_HHMMSS.png` 保存至系统下载目录
  - Windows 下全链路 `CREATE_NO_WINDOW`，不弹 `adb` 控制台黑框

## 快捷键

| 快捷键 | 功能 |
| --- | --- |
| `Ctrl+Shift+M` | 切换精简 UI / 完整 UI |
| `Ctrl+Shift+F` | 进入 / 退出仅远程桌面（需已成功投屏） |
| `Esc` | 退出仅远程桌面 |
| `F5` / `Ctrl+R` | 刷新设备列表 |
| `Ctrl+Shift+S` | 截取设备屏幕并保存至下载目录 |

## 从源码构建

### 前置条件
- Rust 1.90+（Edition 2024）
- Windows：MSVC 工具链与 Windows SDK（`rc.exe` 用于嵌入 exe 图标），可选 NSIS 3.x（打安装包）
- macOS：Xcode Command Line Tools

### 运行与测试
```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release -p WinDroidAssistant
```

### 打包 Windows 安装程序（NSIS）
```powershell
powershell -File installer/build-installer.ps1
```
产物位于 `dist/WinDroidAssistant-0.1.1-Setup.exe`，已内置 `adb.exe`、`AdbWinApi.dll`、`AdbWinUsbApi.dll` 与图标资源。

### 打包 macOS 应用（`.app`）
```bash
bash installer/build-macos.sh
```
产物位于 `dist/WinDroidAssistant.app`。若本机未安装 `adb`，脚本会自动下载官方 `platform-tools-latest-darwin.zip` 并将 `adb` 与 `lib64/libc++.dylib` 内置进 `Contents/MacOS/`。

> **macOS 首次打开提示**：Release 包使用 ad-hoc 签名（未进行 Apple Developer 付费公证）。若通过浏览器下载后提示「已损坏，无法打开」或无法验证开发者，请在终端执行一次：
> ```bash
> xattr -cr /Applications/WinDroidAssistant.app
> ```

### ADB 查找顺序
1. 显式配置路径
2. 环境变量 `WINADB_ADB`
3. **可执行文件同目录的 `adb` / `adb.exe`**（打包分发默认命中）
4. `ANDROID_SDK_ROOT` / `ANDROID_HOME` 下的 `platform-tools`
5. 系统 `PATH`

## 致谢与第三方协议声明

本项目在协议实现与底层组件上使用或参考了以下开源项目，特此致谢：

- **[scrcpy](https://github.com/Genymobile/scrcpy)**（Apache-2.0 License, © Genymobile / Romain Vimont）  
  本项目 `crates/winadb-scrcpy` 实现了兼容 `scrcpy` v2/v3 协议的视频流、控制通道与服务启动逻辑，并内置了对应版本的 `scrcpy-server-v3.3.4` 二进制组件，其版权与许可归原项目所有。
- **[Android Platform Tools (`adb`)](https://developer.android.com/tools/releases/platform-tools)**（© Google LLC）
- **[egui / eframe](https://github.com/emilk/egui)**（MIT OR Apache-2.0）
- **[openh264](https://github.com/cisco/openh264)**（BSD-2-Clause License）
- **[tokio](https://github.com/tokio-rs/tokio)**（MIT License）

## License

本项目自身代码采用 [MIT License](LICENSE) 开源。
