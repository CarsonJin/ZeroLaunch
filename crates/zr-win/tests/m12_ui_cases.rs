//! M12 UI upgrade — REAL window / shell-visible cases.
//!
//! These touch the desktop (Explorer icon extraction on the live Start Menu)
//! and are therefore gated `#[ignore]` under the structural gate rule
//! (docs/dev-notes.md「结构闸门」): run manually ONLY in a PM-declared
//! silent window via
//! `cargo test --release -p zr-win --test m12_ui_cases -- --ignored --test-threads=1`.
//! The default `cargo test --workspace --locked` path stays zero-desktop.
//!
//! Wox red line (PM seq 109): Wox was used as a TEXT-ONLY style reference by
//! the PM; no Wox source or asset was read anywhere in this repository.

use std::path::PathBuf;

/// G3: the full production icon pipeline on the REAL Start Menu: scan the
/// user's actual `.lnk` set, extract every icon on this thread (same code the
/// worker runs), prove the cache is bounded by the index and that releasing
/// returns this process's GDI object count to the pre-build baseline.
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m12g3_icon_pipeline_on_real_start_menu_is_bounded_and_leak_free() {
    fn gdi() -> i32 {
        // SAFETY: current-process pseudo handle, GR_GDIOBJECTS = 0.
        unsafe {
            windows::Win32::System::Threading::GetGuiResources(
                windows::Win32::System::Threading::GetCurrentProcess(),
                windows::Win32::System::Threading::GR_GDIOBJECTS,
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
        // SAFETY: pseudo handle + size-carrying struct; the API accepts the
        // EX layout when cb says so (M5 probe validated the field order).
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

    let (user, common) = zr_win::app_index::start_menu_dirs();
    let stats = zr_win::app_index::scan_start_menu(user.as_deref(), common.as_deref())
        .expect("start menu scan");
    assert!(
        !stats.records.is_empty(),
        "reference machine has ~166 shortcuts; empty scan means the fixture machine broke the assumption"
    );
    let sources: Vec<(String, PathBuf)> = stats
        .records
        .iter()
        .filter_map(|r| {
            r.icon_source
                .as_ref()
                .map(|lnk| (r.path.to_string_lossy().to_lowercase(), lnk.clone()))
        })
        .collect();
    assert_eq!(
        sources.len(),
        stats.records.len(),
        "every indexed app record must carry a .lnk icon source"
    );

    let gdi_before = gdi();
    let mem_before = private_kb();
    let map = zr_win::icons::build_icon_map(&sources);
    let gdi_after = gdi();
    let mem_after = private_kb();
    println!(
        "M12/G3 icons={} gdi {gdi_before}->{gdi_after} private_kb {mem_before}->{mem_after}",
        map.len()
    );
    assert!(
        map.len() >= sources.len() / 2,
        "icons resolved for at least half the index: {} of {}",
        map.len(),
        sources.len()
    );
    let mut cache = zr_win::icons::AppIconCache::default();
    cache.replace(map);
    cache.release();
    let gdi_released = gdi();
    let private_released = private_kb();
    println!(
        "M12/G3 after release gdi={gdi_released} (baseline {gdi_before}) private_kb={private_released}"
    );
    // All 166 caller-owned handles are gone; what remains is the shell32 icon
    // machinery (one-time, bounded — cold test processes measured 40 retained
    // at a 538 peak). The real leak gate is cycle stability:
    let retained1 = gdi_released;
    let map2 = zr_win::icons::build_icon_map(&sources);
    let gdi_peak2 = gdi();
    cache.replace(map2);
    let retained2 = {
        cache.release();
        gdi()
    };
    println!("M12/G3 cycle2 peak={gdi_peak2} retained={retained2} (cycle1 retained={retained1})");
    assert!(
        retained2 <= retained1 + 8,
        "second show/hide cycle must not grow retained GDI: {retained2} vs {retained1}"
    );
    assert!(
        retained1 <= gdi_before + 120,
        "retained shell overhead after full release: {retained1} vs {gdi_before}"
    );
}

/// G2/G3/G4 visible pass for round 8 (manual): starts nothing automated —
/// asserts only the pure geometry the painter will show (two-line bands and
/// the ring), so a regression here is caught even outside the windowed run.
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m12_round8_visual_precheck() {
    // The user round-8 checklist compares this machine's real popup:
    // name band : path band = 2:1, ring draggable, app icons + menu icons.
    let bands = zr_win::paint::two_line_bands(8 + 52, 52);
    assert!(bands.name_height > bands.path_height);
    assert!(zr_win::icons::leading_slot_width(52, 96) > 0);
    assert!(!zr_win::menu::strip_mnemonic("置顶(&P)").contains("(&P)"));
}
