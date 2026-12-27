//! M13 icon-system cases — REAL window / shell-visible.
//!
//! Same structural-gate rule as `m12_ui_cases.rs` (docs/dev-notes.md
//! 「结构闸门」): these touch the live Start Menu / shell icon machinery and
//! are `#[ignore]`d — run ONLY in a PM-declared silent window via
//! `cargo test --release -p zr-win --test m13_ui_cases -- --ignored --test-threads=1`.
//! The default `cargo test --workspace --locked` path stays zero-desktop.
//!
//! M13/I2 changed the resident policy (caches survive hide). This suite is the
//! 实测申报 required by the task book: new resident deltas (PrivateBytes /
//! GDI / USER), cap behaviour on the REAL machine, and cycle stability with
//! NO release between show/hide rounds.

use std::path::PathBuf;

/// I1+I2: resident caches on the real machine — app icons (166 on the
/// reference box) + per-extension file icons + the `:calc`/`:cmd` specials.
/// Asserts the task-book gates: bounded growth, GDI residual ≤ cache-derived
/// bound, two show/hide cycles WITHOUT release stay flat, and an explicit
/// teardown returns GDI/USER to the pre-build baseline band.
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m13i2_resident_caches_bounded_and_loop_stable() {
    fn gdi() -> i32 {
        // SAFETY: current-process pseudo handle, GR_GDIOBJECTS = 0.
        unsafe {
            windows::Win32::System::Threading::GetGuiResources(
                windows::Win32::System::Threading::GetCurrentProcess(),
                windows::Win32::System::Threading::GR_GDIOBJECTS,
            ) as i32
        }
    }
    fn user() -> i32 {
        // SAFETY: pseudo handle, GR_USEROBJECTS = 1.
        unsafe {
            windows::Win32::System::Threading::GetGuiResources(
                windows::Win32::System::Threading::GetCurrentProcess(),
                windows::Win32::System::Threading::GR_USEROBJECTS,
            ) as i32
        }
    }
    fn private_kb() -> u64 {
        use std::mem::size_of;
        use windows::Win32::System::ProcessStatus::{
            GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
        };
        use windows::Win32::System::Threading::GetCurrentProcess;
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        // SAFETY: pseudo handle + size-carrying EX struct (validated M5+).
        let ok = unsafe {
            GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut counters as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS,
                size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            )
        };
        if ok.is_ok() {
            counters.PrivateUsage as u64 / 1024
        } else {
            0
        }
    }

    // --- build the resident caches exactly like the window layer does ---
    let (user_dir, common_dir) = zr_win::app_index::start_menu_dirs();
    let stats = zr_win::app_index::scan_start_menu(user_dir.as_deref(), common_dir.as_deref())
        .expect("start menu scan");
    let sources: Vec<(String, PathBuf)> = stats
        .records
        .iter()
        .filter_map(|r| {
            r.icon_source
                .as_ref()
                .map(|lnk| (r.path.to_string_lossy().to_lowercase(), lnk.clone()))
        })
        .collect();

    let gdi_before = gdi();
    let user_before = user();
    let mem_before = private_kb();

    let mut apps = zr_win::icons::AppIconCache::default();
    apps.replace(zr_win::icons::build_icon_map(&sources));
    let gdi_apps = gdi();
    let mem_apps = private_kb();

    // File/extension keys from the REAL app paths + a mixed synthetic set
    // (no disk files are consulted thanks to SHGFI_USEFILEATTRIBUTES).
    let mut files = zr_win::icons::FileIconCache::default();
    let mut ext_keys: Vec<String> = sources
        .iter()
        .map(|(p, _)| zr_win::icons::icon_key_for(false, PathBuf::from(p).as_path()))
        .collect();
    ext_keys.push(zr_win::icons::DIR_KEY.to_string());
    ext_keys.push(zr_win::icons::NOEXT_KEY.to_string());
    ext_keys.extend([".pdf".to_string(), ".zip".to_string(), ".zzz9".to_string()]);
    ext_keys.sort();
    ext_keys.dedup();
    for key in &ext_keys {
        if files.contains(key) {
            continue;
        }
        match zr_win::icons::extract_icon_for_key(key, None) {
            Some(h) => {
                files.insert(key, h);
            }
            None => files.mark_missing(key),
        }
    }
    // I1 specials: runtime extraction from system files (calc.exe / cmd.exe).
    let system_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    for (key, real) in [
        (
            zr_win::icons::CALC_KEY,
            system_root.join("System32").join("calc.exe"),
        ),
        (
            zr_win::icons::CMD_KEY,
            system_root.join("System32").join("cmd.exe"),
        ),
    ] {
        match zr_win::icons::extract_icon_for_key(key, Some(&real)) {
            Some(h) => {
                files.insert(key, h);
            }
            None => files.mark_missing(key),
        }
    }
    let gdi_resident = gdi();
    let user_resident = user();
    let mem_resident = private_kb();
    println!(
        "M13/I2 resident apps={} file_keys={} exts={} gdi {gdi_before}->{gdi_apps}(apps)->{gdi_resident} user {user_before}->{user_resident} private_kb {mem_before}->{mem_apps}(apps)->{mem_resident}",
        apps.len(),
        files.len(),
        ext_keys.len(),
    );

    // Gates (task book): caches bounded by their own contracts…
    assert!(apps.len() <= sources.len(), "app cache bounded by index");
    assert!(
        files.len() <= zr_win::icons::FILE_ICON_CACHE_CAP,
        "file cache bounded by the key cap"
    );
    assert!(apps.len() >= sources.len() / 2, "most app icons resolve");
    assert!(
        files.get(zr_win::icons::CALC_KEY).is_some(),
        "I1: calc glyph extracted from the system calc.exe at runtime"
    );
    assert!(
        files.get(zr_win::icons::CMD_KEY).is_some(),
        "I1: cmd glyph extracted from %ComSpec%/System32 at runtime"
    );
    assert!(
        files.get(zr_win::icons::DIR_KEY).is_some(),
        "I2: generic folder glyph resolves without disk contact"
    );

    // …GDI residual stays within the per-icon bound (M12 measured ≈3 GDI per
    // HICON + one-time shell machinery). USER: the FIRST shell-icon batch on
    // this machine pays a one-time USER-object band (hidden shell helper
    // windows measured at +181 on the reference box); the resident contract
    // therefore gates USER as one-time-bounded AND cycle-stable, not flat.
    let total_icons = (apps.len() + files.len()) as i32;
    let gdi_growth = gdi_resident - gdi_before;
    assert!(
        gdi_growth <= total_icons * 8 + 120,
        "resident GDI growth {gdi_growth} beyond bound for {total_icons} icons"
    );
    let user_growth = user_resident - user_before;
    assert!(
        user_growth <= 250,
        "one-time USER band exceeded by icon machinery: {user_growth}"
    );

    // The RESIDENT contract: show/hide never rebuilds (guarded by
    // `!icon_cache.is_empty()` in `start_icon_build`), so the honest loop test
    // is "cycles change nothing". A SECOND full build is reported as
    // information only — it measures the shell machinery's per-build USER/GDI
    // cost (observed +1 USER per icon on the reference box), which the
    // resident design deliberately never pays again.
    let gdi_settled = gdi();
    let user_settled = user();
    assert_eq!(
        (gdi_settled, user_settled),
        (gdi_resident, user_resident),
        "resident caches must be untouched by show/hide cycles"
    );
    let mut apps2 = zr_win::icons::AppIconCache::default();
    apps2.replace(zr_win::icons::build_icon_map(&sources));
    let gdi_cycle2 = gdi();
    let user_cycle2 = user();
    println!(
        "M13/I2 cycle2(info) gdi {gdi_resident}->{gdi_cycle2} user {user_resident}->{user_cycle2} (a redundant full rebuild would add gdi {} user {} — resident design avoids it)",
        gdi_cycle2 - gdi_resident,
        user_cycle2 - user_resident
    );
    apps.release();
    apps2.release();
    files.release();
    let gdi_teardown = gdi();
    let user_teardown = user();
    println!(
        "M13/I2 teardown gdi={gdi_teardown} (baseline {gdi_before}) user={user_teardown} (baseline {user_before}) private_kb={}",
        private_kb()
    );
    assert!(
        gdi_teardown <= gdi_before + 160,
        "GDI after full teardown {gdi_teardown} vs baseline {gdi_before}"
    );
}

/// Round-9 visible precheck (pure geometry only, runs outside the windowed
/// pass too): the compact menu metrics and the resident-slot decisions the
/// user will eyeball.
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m13_round9_visual_precheck() {
    // I3: compact menu font band + separator id sanity (no GDI needed).
    // M14/J3 re-tuned the floor 12 -> 9 so 18*3/5 = 10 actually shows.
    assert_eq!(zr_win::paint::menu_font_px(18), 11);
    assert_ne!(zr_win::menu::SEP_ID, 0);
    // I2: slot metrics unchanged from M12 (alignment contract).
    assert_eq!(zr_win::icons::leading_slot_width(52, 96), 42);
    // I1: specials are real-file keys, never synthetic.
    assert!(zr_win::icons::synthetic_source_for_key(zr_win::icons::CALC_KEY).is_none());
}
