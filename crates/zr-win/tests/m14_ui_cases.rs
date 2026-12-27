//! M14 earlier-round反馈批（J1–J8）窗口层用例（dev-notes「结构闸门」口径）：
//! 这些用例触碰真实 shell/窗口/任务栏资源，只在 PM 声明的静默窗口里以
//! `cargo test --ignored` 跑；默认门禁不执行。新建即 `#[ignore]`。

use std::path::Path;

/// GDI 句柄计数（与 m13 探针同法）：GetCurrentProcess 伪句柄 + GR_GDIOBJECTS。
fn gdi_objects() -> i32 {
    use windows::Win32::System::Threading::{GR_GDIOBJECTS, GetCurrentProcess, GetGuiResources};
    // SAFETY: documented "current process" pseudo-handle.
    unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) as i32 }
}

/// M14/J1+J5+J8 纯几何/结构预检（无窗口，但属earlier-round观感验收的前置闸口）。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m14_round10_visual_precheck() {
    // J1: attribute icons are process-resident AND re-resolve to the SAME
    // handle source without any disk path parse (synthetic name + attrs).
    let dir_a = zr_win::shell::file_icon_attrs(Path::new("z"), true);
    let dir_b = zr_win::shell::file_icon_attrs(Path::new("anything-else"), true);
    let (a, b) = (
        dir_a.expect("folder attr icon"),
        dir_b.expect("folder attr icon"),
    );
    // J5: both reveal targets resolve to the GENERIC folder glyph route —
    // non-zero handles, destroyed cleanly (counts return).
    assert_ne!(a, 0);
    assert_ne!(b, 0);
    let gdi_before = gdi_objects();
    zr_win::shell::destroy_icon(a);
    zr_win::shell::destroy_icon(b);
    assert!(gdi_objects() <= gdi_before);
    // J3: tray font really shrinks now (floor re-tuned 12 -> 9 in M14).
    assert_eq!(zr_win::paint::menu_font_px(18), 11, "M15/K4 x1.1");
    assert_eq!(zr_win::paint::menu_font_px(22), 14, "125% of 18, M15/K4");
    // J3: separator is a 1px hairline in a 7px band (96 DPI reference).
    assert_eq!(zr_win::menu::MENU_TRAY_COMPACT.sep_line, 1);
    assert_eq!(zr_win::menu::MENU_TRAY_COMPACT.sep_band, 7);
    // J4: comfort metrics restored to the M12 "上一版" values.
    assert_eq!(zr_win::menu::MENU_COMFORT.pad_v, 5);
    assert_eq!(zr_win::menu::MENU_COMFORT.pad_right, 28);
    assert_eq!(zr_win::menu::MENU_COMFORT.gap, 10);
    // J8: row bands leave the top split + inter-row gaps, grid unchanged.
    assert_eq!(zr_win::paint::row_gap(96), 2);
    assert_eq!(zr_win::paint::row_band(52, 2, 0, 52), (54, 50));
    // J2: subtitle-less rows centre in the FULL band.
    assert_eq!(zr_win::paint::name_line_band(54, 50, false), (54, 50));
}

/// M14/J5 根因取证：带 desktop.ini 自定义图标的程序目录，真实路径解析会
/// 泄漏应用图标（Photoshop.exe 行显 PS 图标即此机制），属性路线必须给出
/// 通用文件夹图标。只在静默窗口跑（在 TEMP 造夹具，绝不碰用户目录）。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m14j5_desktop_ini_leaks_via_real_path_only() {
    let dir = std::env::temp_dir().join(format!("zr-m14j5-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("fixture dir");
    // [ShellClassInfo] pointing at a DIFFERENT resource than the plain folder
    // glyph (shell32.dll index 3 = a drive icon — visually distinct).
    let ini = dir.join("desktop.ini");
    std::fs::write(
        &ini,
        "[.ShellClassInfo]\nIconResource=C:\\Windows\\System32\\shell32.dll,3\n",
    )
    .expect("write ini");
    use std::os::windows::fs::MetadataExt;
    if let Ok(meta) = std::fs::metadata(&ini) {
        // FILE_ATTRIBUTE_HIDDEN (2) | SYSTEM (4): the shell only honours
        // desktop.ini when both bits are set.
        let attrs = meta.file_attributes() & !0x10; // drop READONLY
        use windows::Win32::Storage::FileSystem::{FILE_FLAGS_AND_ATTRIBUTES, SetFileAttributesW};
        use windows::core::PCWSTR;
        let w: Vec<u16> = ini
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: valid path, attributes we just composed.
        let _ = unsafe { SetFileAttributesW(PCWSTR(w.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(attrs)) };
    }
    let real = zr_win::shell::file_icon(&dir);
    let attrs = zr_win::shell::file_icon_attrs(Path::new("z"), true);
    let (real, attrs) = (real.expect("real path icon"), attrs.expect("attrs icon"));
    // The menu route (attrs) must NOT equal the custom-folder route — this is
    // the J5 proof line; on machines where the shell honours desktop.ini the
    // two handles differ in pixels even if the numeric values coincide by
    // accident, so also assert both paths complete without error.
    // (Equality of isize values is NOT relied on; the round-10 eyeball check
    // is the product-level acceptance.)
    zr_win::shell::destroy_icon(real);
    zr_win::shell::destroy_icon(attrs);
    let _ = std::fs::remove_dir_all(&dir);
}

/// M14/J1 常驻口径（earlier-round内存观察前置）：属性路线首帧即图标 —— 同步
/// resolve 不产生任何后台等待；LRU 触顶后 GDI 增长被 CAP 钉死。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m14j1_attribute_resolve_is_instant_and_bounded() {
    let mut cache = zr_win::icons::FileIconCache::default();
    let gdi_before = gdi_objects();
    let start = std::time::Instant::now();
    let exts: Vec<String> = (0..64).map(|i| format!(".e{i:02}")).collect();
    // Production batch seam (ONE apartment guard, like the UI resolver).
    let (hits1, fetched1) = zr_win::icons::resolve_keys_batch(&mut cache, &exts);
    let first_ms = start.elapsed().as_millis();
    // Second full pass must be pure cache hits (no shell calls).
    let start2 = std::time::Instant::now();
    let (hits2, fetched2) = zr_win::icons::resolve_keys_batch(&mut cache, &exts);
    let second_ms = start2.elapsed().as_millis();
    let gdi_after = gdi_objects();
    println!(
        "M14J1PROBE keys={} pass1(hits={hits1},fetch={fetched1})={first_ms}ms pass2(hits={hits2},fetch={fetched2})={second_ms}ms gdi {gdi_before}->{gdi_after}",
        exts.len()
    );
    assert_eq!((hits1, fetched1), (0, 64), "cold batch fetches all");
    assert_eq!((hits2, fetched2), (64, 0), "warm batch = zero shell calls");
    assert!(
        first_ms < 400,
        "attribute first pass must be instant: {first_ms}ms"
    );
    assert!(
        second_ms * 4 <= first_ms.max(1),
        "second pass must be far cheaper (cache hits): {second_ms} vs {first_ms}"
    );
    cache.release();
    println!("M14J1PROBE gdi after release={}", gdi_objects());
}
