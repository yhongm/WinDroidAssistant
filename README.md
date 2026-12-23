# WinDroidAssistant

**English** | [中文](README.zh-CN.md)

A lightweight desktop assistant built with Rust (`egui` / `eframe` + `tokio`) for Android screen mirroring, remote control, and device management over ADB. Supports Windows and macOS with bundled ADB for zero-config startup.

**Author**: [yhongm](https://github.com/yhongm) · **Repository**: [WinDroidAssistant](https://github.com/yhongm/WinDroidAssistant) · **License**: [MIT](LICENSE)

---

## Screenshots

### Windows
![WinDroidAssistant on Windows](assets/screenshots/windows-main.jpg)

### macOS (English UI & Apps Panel)
![WinDroidAssistant on macOS (English UI)](assets/screenshots/macos-main.jpg)

### macOS (Chinese UI & About Dialog)
![WinDroidAssistant on macOS (Chinese UI & About)](assets/screenshots/macos-about-zh.jpg)

## Features

- **Device Connection & Wireless Debugging**
  - Automatic USB, IP:port, and mDNS/TLS device discovery with single-device auto-connect
  - Android 11+ QR code wireless pairing (no manual IP or pairing code input)
  - Direct pairing dialog when clicking discovered mDNS pairing services
  - One-click TCP/IP (`5555`) enable and disconnect for the currently selected device
- **Low-Latency Mirroring & Control**
  - Compatible with the `scrcpy` protocol and decoded via `openh264`
  - Mouse click/drag/scroll, right-click Back, middle-click Home, and keyboard forwarding
  - Live resolution cap (Native ~ 540p) and bitrate (2M ~ 16M) switching
  - System display size (`wm size`) and density (`wm density`) overrides with one-click reset
  - **Mirror-only mode**: borderless transparent window with tight corner grips for Move, Return, and proportional Resize
- **All-in-One Workspace**
  - **Files**: browse, upload, download, mkdir, rename, delete
  - **Apps**: package filter, hide system apps, install APK, launch / force-stop
  - **Logcat**: real-time log stream filtered by level, keyword, tag, and package (auto PID resolution)
  - **Shell**: interactive `adb shell`
  - **Device Info**: model, Android/API version, ABI, kernel, SoC, battery, memory, storage, display, and network details
- **UI & Packaging**
  - Custom vector icons (no system icon font dependency), Compact UI mode, and responsive icon-only fallback
  - Persistent preferences (layout, compact mode, stream settings, last endpoint)
  - One-click screenshots automatically saved to Downloads as `WinDroidAssistant_YYYYMMDD_HHMMSS.png`
  - Suppresses `adb` console popup windows on Windows (`CREATE_NO_WINDOW`)

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+Shift+M` | Toggle Compact UI / Full UI |
| `Ctrl+Shift+F` | Toggle Mirror-only mode (requires active mirroring) |
| `Esc` | Exit Mirror-only mode |
| `F5` / `Ctrl+R` | Refresh device list |
| `Ctrl+Shift+S` | Capture screenshot to Downloads |

## Build & Package

### Prerequisites
- Rust 1.90+ (Edition 2024)
- Windows: MSVC toolchain + Windows SDK (`rc.exe` for embedding `.exe` icon), optional NSIS 3.x
- macOS: Xcode Command Line Tools

### Test & Build
```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release -p WinDroidAssistant
```

### Windows Installer (NSIS)
```powershell
powershell -File installer/build-installer.ps1
```
Output: `dist/WinDroidAssistant-0.1.1-Setup.exe` (bundles `adb.exe`, `AdbWinApi.dll`, `AdbWinUsbApi.dll`, and icon).

### macOS App Bundle (`.app`)
```bash
bash installer/build-macos.sh
```
Output: `dist/WinDroidAssistant.app`. Automatically bundles local `adb` or downloads Google's official `platform-tools-latest-darwin.zip` (including `lib64/libc++.dylib`) into `Contents/MacOS/`.

> **macOS first launch note**: Release builds are ad-hoc signed (not notarized with a paid Apple Developer ID). If macOS Gatekeeper reports that the app cannot be opened or is damaged after downloading from a browser, run:
> ```bash
> xattr -cr /Applications/WinDroidAssistant.app
> ```

### ADB Resolution Order
1. Explicit configured path
2. `WINADB_ADB` environment variable
3. Bundled `adb` / `adb.exe` next to the executable
4. `ANDROID_SDK_ROOT` / `ANDROID_HOME` (`platform-tools`)
5. System `PATH`

## Acknowledgements & Third-Party Licenses

- **[scrcpy](https://github.com/Genymobile/scrcpy)** (Apache-2.0 License, © Genymobile / Romain Vimont)  
  `crates/winadb-scrcpy` implements a protocol compatible with `scrcpy` v2/v3 and bundles `scrcpy-server-v3.3.4` under its original Apache-2.0 license.
- **[Android Platform Tools (`adb`)](https://developer.android.com/tools/releases/platform-tools)** (© Google LLC)
- **[egui / eframe](https://github.com/emilk/egui)** (MIT OR Apache-2.0)
- **[openh264](https://github.com/cisco/openh264)** (BSD-2-Clause License)
- **[tokio](https://github.com/tokio-rs/tokio)** (MIT License)

## License

This project is licensed under the [MIT License](LICENSE).
