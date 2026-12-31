#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
APP_NAME="WinDroidAssistant"
VERSION="0.1.1"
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

# Bundle ffmpeg alongside adb when available so iOS HEVC mirroring works out of the box.
FFMPEG_BIN=""
for candidate in \
    "$(command -v ffmpeg || true)" \
    "/opt/homebrew/bin/ffmpeg" \
    "/usr/local/bin/ffmpeg"; do
    if [[ -n "$candidate" && -x "$candidate" ]]; then
        FFMPEG_BIN="$candidate"
        break
    fi
done
if [[ -n "$FFMPEG_BIN" ]]; then
    cp "$FFMPEG_BIN" "$MACOS_DIR/ffmpeg"
    chmod +x "$MACOS_DIR/ffmpeg"
    echo "Bundled ffmpeg from $FFMPEG_BIN"

    # Make bundled ffmpeg self-contained by copying any non-system dylibs (e.g. Homebrew)
    # into Contents/MacOS/ffmpeg_libs and rewriting load commands to @executable_path/@loader_path.
    python3 - "$MACOS_DIR/ffmpeg" "$MACOS_DIR/ffmpeg_libs" <<'PY'
import os, re, shutil, subprocess, sys

ffmpeg_bin, lib_dir = sys.argv[1], sys.argv[2]
os.makedirs(lib_dir, exist_ok=True)

def deps_of(path):
    out = subprocess.check_output(["otool", "-L", path], text=True)
    res = []
    for line in out.splitlines()[1:]:
        m = re.match(r"\s+(\S+)\s+\(", line)
        if m:
            res.append(m.group(1))
    return res

def is_non_system(dep):
    return dep.startswith("/opt/homebrew/") or dep.startswith("/usr/local/")

def resolve_dep(dep, owner_orig):
    if dep.startswith("@loader_path/"):
        cand = os.path.join(os.path.dirname(owner_orig), dep[len("@loader_path/"):])
        return cand if os.path.exists(cand) else None
    if dep.startswith("@rpath/"):
        name = dep[len("@rpath/"):]
        for base in [os.path.dirname(owner_orig), "/opt/homebrew/lib", "/usr/local/lib"]:
            cand = os.path.join(base, name)
            if os.path.exists(cand):
                return cand
    return dep if os.path.exists(dep) else None

# Map original dep string / basename -> destination filename
copied = {}  # basename -> (src_real, dst_path)
queue = [(ffmpeg_bin, ffmpeg_bin, True)]

while queue:
    cur_dst, cur_orig, is_root = queue.pop()
    for dep in deps_of(cur_dst):
        if dep.startswith("/System/") or dep.startswith("/usr/lib/"):
            continue
        if not (is_non_system(dep) or dep.startswith("@loader_path/") or dep.startswith("@rpath/")):
            continue
        src = resolve_dep(dep, cur_orig)
        if not src:
            print(f"WARN: unresolved dep {dep} from {cur_orig}", file=sys.stderr)
            continue
        src_real = os.path.realpath(src)
        name = os.path.basename(dep)
        if name not in copied:
            dst = os.path.join(lib_dir, name)
            shutil.copy2(src_real, dst)
            os.chmod(dst, 0o755)
            subprocess.check_call(["install_name_tool", "-id", f"@loader_path/{name}", dst])
            copied[name] = (src_real, dst)
            queue.append((dst, src_real, False))
        new_ref = f"@executable_path/ffmpeg_libs/{name}" if is_root else f"@loader_path/{name}"
        subprocess.check_call(["install_name_tool", "-change", dep, new_ref, cur_dst])

print(f"Bundled {len(copied)} self-contained ffmpeg dylib(s) into {lib_dir}")
PY
    if [[ -d "$MACOS_DIR/ffmpeg_libs" ]] && [[ -z "$(ls -A "$MACOS_DIR/ffmpeg_libs")" ]]; then
        rmdir "$MACOS_DIR/ffmpeg_libs"
    fi
else
    echo "Note: ffmpeg not found on build machine (users can run 'brew install ffmpeg' for iOS mirroring)."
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
    <string>WinDroidAssistant needs local network access to discover and connect to Android (wireless ADB) and iOS (RemotePairing) devices on your LAN.</string>
    <key>NSBonjourServices</key>
    <array>
        <string>_adb-tls-connect._tcp</string>
        <string>_adb-tls-pairing._tcp</string>
        <string>_adb._tcp</string>
        <string>_remotepairing._tcp</string>
        <string>_remotepairing-pairable-host._tcp</string>
    </array>
</dict>
</plist>
EOF

echo "[4/4] Ad-hoc sign and verify ${APP_NAME}.app..."
if command -v codesign >/dev/null; then
    if [[ -d "$MACOS_DIR/lib64" ]]; then
        find "$MACOS_DIR/lib64" -type f -name "*.dylib" -exec codesign --force --sign - {} \;
    fi
    if [[ -d "$MACOS_DIR/ffmpeg_libs" ]]; then
        find "$MACOS_DIR/ffmpeg_libs" -type f -name "*.dylib" -exec codesign --force --sign - {} \;
    fi
    if [[ -f "$MACOS_DIR/ffmpeg" ]]; then
        codesign --force --sign - "$MACOS_DIR/ffmpeg"
    fi
    codesign --force --sign - "$MACOS_DIR/adb"
    codesign --force --sign - "$MACOS_DIR/WinDroidAssistant"
    codesign --force --sign - "$APP_DIR"
    codesign --verify --deep --strict --verbose=2 "$APP_DIR"
fi

ZIP_OUT="$DIST_DIR/${APP_NAME}-${VERSION}-macos-arm64.zip"
rm -f "$ZIP_OUT"
if command -v ditto >/dev/null; then
    ditto -c -k --keepParent "$APP_DIR" "$ZIP_OUT"
    echo "Packaged: $ZIP_OUT"
fi

echo "Done: $APP_DIR"
ls -lh "$MACOS_DIR"
ls -lh "$ZIP_OUT" 2>/dev/null || true
