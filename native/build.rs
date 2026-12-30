use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/app-icon.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icon_path = manifest_dir.join("assets").join("app-icon.ico");
    if !icon_path.is_file() {
        println!(
            "cargo:warning=App icon {} not found; skipping Windows resource embedding.",
            icon_path.display()
        );
        return;
    }

    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=Windows SDK rc.exe not found; skipping exe icon resource.");
        return;
    };

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let rc_path = out_dir.join("app-icon.rc");
    let res_path = out_dir.join("app-icon.res");

    let escaped_icon = icon_path.to_string_lossy().replace('\\', "/");
    let rc_source = format!("1 ICON \"{escaped_icon}\"\n");
    fs::write(&rc_path, rc_source).expect("write app-icon.rc");

    let status = Command::new(&rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg(&rc_path)
        .status()
        .unwrap_or_else(|err| panic!("failed to run {}: {err}", rc_exe.display()));
    assert!(
        status.success(),
        "rc.exe failed to compile app-icon.rc (exit: {status})"
    );

    println!("cargo:rustc-link-arg-bins={}", res_path.display());
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(path_var) = env::var("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86") => "x86",
        Ok("aarch64") => "arm64",
        _ => "x64",
    };

    let mut candidates = Vec::new();
    for root in [
        r"C:\Program Files (x86)\Windows Kits\10\bin",
        r"C:\Program Files\Windows Kits\10\bin",
        r"C:\Program Files (x86)\Windows Kits\11\bin",
    ] {
        let bin_root = Path::new(root);
        let Ok(entries) = fs::read_dir(bin_root) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path().join(arch).join("rc.exe");
            if p.is_file() {
                candidates.push(p);
            }
        }
        let direct = bin_root.join(arch).join("rc.exe");
        if direct.is_file() {
            candidates.push(direct);
        }
    }
    candidates.sort();
    candidates.pop()
}
