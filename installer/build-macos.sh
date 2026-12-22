#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
APP_NAME="WinDroidAssistant"
VERSION="0.1.0"
BUNDLE_ID="com.yhongm.windroidassistant"
DIST_DIR="$ROOT/dist"
APP_DIR="$DIST_DIR/${APP_NAME}.app"
CONTENTS_DIR="$APP_DIR/Contents"
MACOS_DIR="$CONTENTS_DIR/MacOS"
RES_DIR="$CONTENTS_DIR/Resources"
PLATFORM_TOOLS_URL="https://dl.google.com/android/repository/platform-tools-latest-darwin.zip"

echo "[1/4] Build ${APP_NAME} Release..."
cargo build --manifest-path "$ROOT/Cargo.toml" -p WinDroidAssistant --release

echo "[2/4] Generate AppIcon.icns..."
ICON_SRC="$ROOT/assets/app-icon.png"
ICONSET_DIR="$DIST_DIR/AppIcon.iconset"
rm -rf "$ICONSET_DIR" "$APP_DIR"
mkdir -p "$ICONSET_DIR" "$MACOS_DIR" "$RES_DIR"

if [[ -f "$ICON_SRC" ]] && command -v sips >/dev/null && command -v iconutil >/dev/null; then
    for sz in 16 32 128 256 512; do
        sips -z "$sz" "$sz" "$ICON_SRC" --out "$ICONSET_DIR/icon_${sz}x${sz}.png" >/dev/null
        sz2=$((sz * 2))
        sips -z "$sz2" "$sz2" "$ICON_SRC" --out "$ICONSET_DIR/icon_${sz}x${sz}@2x.png" >/dev/null
    done
    iconutil -c icns "$ICONSET_DIR" -o "$RES_DIR/AppIcon.icns"
    rm -rf "$ICONSET_DIR"
fi

echo "[3/4] Assemble ${APP_NAME}.app and bundle adb..."
cp "$ROOT/target/release/WinDroidAssistant" "$MACOS_DIR/WinDroidAssistant"
chmod +x "$MACOS_DIR/WinDroidAssistant"

ADB_DIR=""
for candidate in \
    "$(command -v adb || true)" \
    "$HOME/Library/Android/sdk/platform-tools/adb" \
    "/opt/homebrew/bin/adb" \
    "/usr/local/bin/adb"; do
    if [[ -n "$candidate" && -x "$candidate" ]]; then
        ADB_DIR="$(cd "$(dirname "$candidate")" && pwd)"
        break
    fi
done

TMP_PT=""
if [[ -z "$ADB_DIR" ]]; then
    TMP_PT="$(mktemp -d)"
    curl -fsSL --retry 3 -o "$TMP_PT/platform-tools.zip" "$PLATFORM_TOOLS_URL"
    unzip -q "$TMP_PT/platform-tools.zip" -d "$TMP_PT"
    ADB_DIR="$TMP_PT/platform-tools"
fi

cp "$ADB_DIR/adb" "$MACOS_DIR/adb"
chmod +x "$MACOS_DIR/adb"
if [[ -d "$ADB_DIR/lib64" ]]; then
    cp -R "$ADB_DIR/lib64" "$MACOS_DIR/lib64"
fi
if [[ -n "$TMP_PT" ]]; then
    rm -rf "$TMP_PT"
fi

cat > "$CONTENTS_DIR/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>${APP_NAME}</string>
    <key>CFBundleDisplayName</key>
    <string>${APP_NAME}</string>
    <key>CFBundleIdentifier</key>
    <string>${BUNDLE_ID}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleExecutable</key>
    <string>WinDroidAssistant</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSLocalNetworkUsageDescription</key>
    <string>WinDroidAssistant needs local network access to discover and connect to Android devices over wireless ADB.</string>
    <key>NSBonjourServices</key>
    <array>
        <string>_adb-tls-connect._tcp</string>
        <string>_adb-tls-pairing._tcp</string>
        <string>_adb._tcp</string>
    </array>
</dict>
</plist>
EOF

echo "[4/4] Ad-hoc sign and verify ${APP_NAME}.app..."
if command -v codesign >/dev/null; then
    if [[ -d "$MACOS_DIR/lib64" ]]; then
        find "$MACOS_DIR/lib64" -type f -name "*.dylib" -exec codesign --force --sign - {} \;
    fi
    codesign --force --sign - "$MACOS_DIR/adb"
    codesign --force --sign - "$MACOS_DIR/WinDroidAssistant"
    codesign --force --sign - "$APP_DIR"
    codesign --verify --deep --strict --verbose=2 "$APP_DIR"
fi

echo "Done: $APP_DIR"
ls -lh "$MACOS_DIR"
