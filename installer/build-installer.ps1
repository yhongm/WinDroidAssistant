$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$releaseDir = Join-Path $root 'target\release'
$distDir = Join-Path $root 'dist'
$nsiFile = Join-Path $PSScriptRoot 'WinDroidAssistant.nsi'

New-Item -ItemType Directory -Force -Path $distDir | Out-Null

Write-Host '[1/3] Build WinDroidAssistant Release...' -ForegroundColor Cyan
cargo build --manifest-path (Join-Path $root 'Cargo.toml') -p WinDroidAssistant --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host '[2/3] Ensure bundled adb, DLLs, and ffmpeg...' -ForegroundColor Cyan
$adbFiles = @('adb.exe', 'AdbWinApi.dll', 'AdbWinUsbApi.dll')
$missing = $adbFiles | Where-Object { -not (Test-Path (Join-Path $releaseDir $_)) }
if ($missing.Count -gt 0) {
    $adbCmd = Get-Command adb -ErrorAction SilentlyContinue
    $adbDir = if ($adbCmd) { Split-Path $adbCmd.Source } elseif ($env:ANDROID_SDK_ROOT) { Join-Path $env:ANDROID_SDK_ROOT 'platform-tools' } elseif ($env:ANDROID_HOME) { Join-Path $env:ANDROID_HOME 'platform-tools' } else { $null }
    if ($adbDir -and (Test-Path (Join-Path $adbDir 'adb.exe'))) {
        foreach ($f in $adbFiles) {
            Copy-Item (Join-Path $adbDir $f) -Destination $releaseDir -Force
        }
    } else {
        throw "Missing adb files in $releaseDir ($($missing -join ', ')) and no Android platform-tools found."
    }
}

$ffmpegTarget = Join-Path $releaseDir 'ffmpeg.exe'
if (-not (Test-Path $ffmpegTarget)) {
    $ffmpegCmd = Get-Command ffmpeg -ErrorAction SilentlyContinue
    if ($ffmpegCmd -and (Test-Path $ffmpegCmd.Source)) {
        Copy-Item $ffmpegCmd.Source -Destination $ffmpegTarget -Force
        Write-Host "Bundled ffmpeg from $($ffmpegCmd.Source)" -ForegroundColor Green
    } else {
        throw 'ffmpeg.exe not found in PATH or target\release. Install ffmpeg first to bundle iOS HEVC decoding.'
    }
}

Write-Host '[3/3] Build NSIS installer...' -ForegroundColor Cyan
$makensis = (Get-Command makensis -ErrorAction SilentlyContinue).Source
if (-not $makensis) {
    foreach ($c in @('C:\Program Files (x86)\NSIS\makensis.exe', 'C:\Program Files\NSIS\makensis.exe')) {
        if (Test-Path $c) { $makensis = $c; break }
    }
}
if (-not $makensis) {
    throw 'makensis.exe not found. Install NSIS first.'
}

& $makensis /INPUTCHARSET UTF8 $nsiFile
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Get-ChildItem $distDir -Filter '*.exe' | Select-Object Name, Length, LastWriteTime
