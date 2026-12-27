//! M15 earlier-round反馈批（K1–K5）窗口层用例（dev-notes「结构闸门」口径）：
//! 这些用例触碰真实 shell/COM 资源或需要静默窗口计时，只在 PM 声明的
//! 静默窗口里以 `cargo test --ignored` 跑；默认门禁不执行。新建即 `#[ignore]`。

use std::path::Path;

/// GDI 句柄计数（与 m13/m14 探针同法）。
fn gdi_objects() -> i32 {
    use windows::Win32::System::Threading::{GR_GDIOBJECTS, GetCurrentProcess, GetGuiResources};
    // SAFETY: documented "current process" pseudo-handle.
    unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) as i32 }
}

/// M15/K3 实测耗时表（headless，无窗口）：属性路线单键
/// `SHGetFileInfoW(SHGFI_USEFILEATTRIBUTES)` 冷启动分布——首查延迟
/// 「1–2 秒」定量的原始数据（warm 线程在真实进程里跑的就是这条缝）。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m15k3_attribute_resolve_timing_distribution() {
    let keys = zr_win::icons::icon_warm_keys(zr_win::icons::ICON_WARM_DEFAULT_MAX);
    let gdi_before = gdi_objects();
    let start = std::time::Instant::now();
    let (handles, total_ms, slowest_us) = zr_win::icons::resolve_keys_timed(&keys);
    let wall_ms = start.elapsed().as_millis();
    println!(
        "M15K3PROBE keys={} ok={} total={}ms wall={}ms slowest_single_key={}us gdi {gdi_before}->{}",
        keys.len(),
        handles.len(),
        total_ms,
        wall_ms,
        slowest_us,
        gdi_objects()
    );
    // Common Windows associations must resolve on this machine class.
    assert!(
        handles.len() >= keys.len() / 2,
        "warm set should mostly resolve: {}/{}",
        handles.len(),
        keys.len()
    );
    assert!(total_ms < 5000, "background warm budget: {total_ms}ms");
    for (_, handle) in handles {
        zr_win::shell::destroy_icon(handle);
    }
    let after = gdi_objects();
    println!("M15K3PROBE gdi after release={after}");
    assert!(
        after <= gdi_before + 64,
        "release must return near baseline"
    );
    // Idempotency of the pure seed (belt-and-braces next to the unit gate).
    assert_eq!(keys, zr_win::icons::icon_warm_keys(9999).clone(),);
    assert!(Path::new("C:\\Windows\\System32").exists());
}

/// M15 earlier-round观感验收前置（纯几何/结构，无窗口）：K4 字号新表、
/// 分隔带常量保留（绘制已禁用）、K3 键集与首查键重合度。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m15_round11_visual_precheck() {
    // K4.2: tray font = M14 value x 1.1 (33/50), floor 9 untouched.
    assert_eq!(zr_win::paint::menu_font_px(18), 11);
    assert_eq!(zr_win::paint::menu_font_px(22), 14, "125% of 18");
    assert_eq!(zr_win::paint::menu_font_px(27), 17, "150% of 18");
    // K4.1: style constants REMAIN (definitions kept; draw pass disabled).
    assert_eq!(zr_win::menu::MENU_TRAY_COMPACT.sep_line, 1);
    assert_eq!(zr_win::menu::MENU_TRAY_COMPACT.sep_band, 7);
    // K3: the warm seed covers the extensions a typical first query hits.
    let warm = zr_win::icons::icon_warm_keys(zr_win::icons::ICON_WARM_DEFAULT_MAX);
    for core in [".exe", ".lnk", ".txt", ".pdf", ":dir"] {
        assert!(warm.iter().any(|k| k == core), "core key {core} in seed");
    }
    // The field-incident shape normalizes to the same key the cache stores.
    let (key, probe) = zr_win::icons::icon_key_for_text("d:\\tools\\7zip\\7z.exe");
    assert_eq!((key.as_str(), probe), (".exe", false));
}
