use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn main() {
    println!("cargo:rerun-if-changed=assets/app-icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-env-changed=WDA_BUILD_TIME");
    emit_rerun_for_dir(Path::new("src"));
    emit_rerun_for_dir(Path::new("crates"));
    let build_time = env::var("WDA_BUILD_TIME")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(format_build_time);
    println!("cargo:rustc-env=WDA_BUILD_TIME={build_time}");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icon_path = manifest_dir.join("assets").join("app-icon.ico");
    if !icon_path.is_file() {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let rc_file = out_dir.join("app-icon.rc");
    let res_file = out_dir.join("app-icon.res");

    let escaped_icon = icon_path.to_string_lossy().replace('\\', "/");
    let rc_content = format!("1 ICON \"{escaped_icon}\"\n");
    fs::write(&rc_file, rc_content).expect("write app-icon.rc");

    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=未找到 rc.exe，跳过嵌入 exe 图标");
        return;
    };

    let status = Command::new(rc_exe)
        .args([
            "/nologo",
            "/fo",
            &res_file.to_string_lossy(),
            &rc_file.to_string_lossy(),
        ])
        .status()
        .expect("invoke rc.exe");

    if status.success() && res_file.is_file() {
        println!("cargo:rustc-link-arg-bins={}", res_file.display());
    } else {
        println!("cargo:warning=rc.exe 编译 app-icon.ico 失败: {status}");
    }
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(output) = Command::new("where.exe").arg("rc.exe").output()
        && output.status.success()
        && let Some(line) = String::from_utf8_lossy(&output.stdout).lines().next()
    {
        let p = PathBuf::from(line.trim());
        if p.is_file() {
            return Some(p);
        }
    }

    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut candidates = fs::read_dir(kits_bin)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path().join("x64").join("rc.exe"))
        .filter(|p| p.is_file())
        .collect::<Vec<_>>();
    candidates.sort();
    candidates.pop()
}

fn format_build_time() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Shift by +08:00 (CST) for readable local build time.
    let shifted = secs + 8 * 3600;
    let days = (shifted / 86_400) as i64;
    let tod = shifted % 86_400;
    let hour = tod / 3600;
    let min = (tod % 3600) / 60;
    let sec = tod % 60;

    // Howard Hinnant civil-from-days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };

    format!("{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02} (UTC+8)")
}

fn emit_rerun_for_dir(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            emit_rerun_for_dir(&path);
        } else if path.extension().is_some_and(|e| e == "rs") {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}
