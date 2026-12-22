use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    println!("cargo:rerun-if-changed=assets/app-icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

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
