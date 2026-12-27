//! Embeds the application icon and the Per-Monitor V2 manifest into
//! `zerolaunch.exe` by compiling a resource script with the Windows SDK
//! `rc.exe` and passing the resulting `.res` file to the linker.
//!
//! Why this lives in `zr-app` and not `zr-win`: resource link arguments only
//! apply to the package that emits them, and the `zerolaunch` binary target is
//! defined here (see docs/开发计划.md §4.2, amended at M0).

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// Locates `rc.exe`: first on PATH, then in the Windows Kits (newest first).
fn find_rc() -> Option<PathBuf> {
    if let Ok(output) = Command::new("where").arg("rc.exe").output()
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        if let Some(first) = text.lines().next() {
            let candidate = PathBuf::from(first.trim());
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<(u64, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&kits) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let parts: Vec<u64> = name.split('.').filter_map(|s| s.parse().ok()).collect();
            if parts.len() == 4 {
                let key = ((parts[0] * 1000 + parts[1]) * 1000 + parts[2]) * 10000 + parts[3];
                let rc = entry.path().join("x64").join("rc.exe");
                if rc.is_file() {
                    versions.push((key, rc));
                }
            }
        }
    }
    versions.sort_by_key(|(key, _)| std::cmp::Reverse(*key));
    versions.into_iter().next().map(|(_, p)| p)
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=winres/zerolaunch.manifest");
    println!("cargo:rerun-if-changed=../../assets/zerolaunch.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let ico = manifest_dir.join("../../assets/zerolaunch.ico");
    let manifest = manifest_dir.join("winres/zerolaunch.manifest");

    // Copy inputs into OUT_DIR and use bare file names in the .rc script so no
    // Windows path escaping is ever needed.
    fs::copy(&ico, out_dir.join("zerolaunch.ico")).expect("copy assets/zerolaunch.ico");
    fs::copy(&manifest, out_dir.join("zerolaunch.manifest"))
        .expect("copy winres/zerolaunch.manifest");
    let rc_src = "101 ICON \"zerolaunch.ico\"\n1 24 \"zerolaunch.manifest\"\n";
    fs::write(out_dir.join("zerolaunch.rc"), rc_src).expect("write zerolaunch.rc");

    let rc_exe =
        find_rc().expect("rc.exe not found (install the Windows SDK or add rc.exe to PATH)");
    let status = Command::new(&rc_exe)
        .current_dir(&out_dir)
        .arg("/nologo")
        .arg("/fo")
        .arg("zerolaunch.res")
        .arg("zerolaunch.rc")
        .status()
        .expect("failed to spawn rc.exe");
    assert!(status.success(), "rc.exe failed to compile zerolaunch.rc");

    let res_path = out_dir.join("zerolaunch.res");
    println!("cargo:rustc-link-arg-bin=zerolaunch={}", res_path.display());
}
