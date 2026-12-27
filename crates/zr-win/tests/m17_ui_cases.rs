//! M17 第 11+12 轮尾账批（N5）窗口层用例（dev-notes「结构闸门」口径）：
//! 触碰真实 shell/COM 资源，只在 PM 声明的静默窗口里以 `cargo test --ignored`
//! 跑；默认门禁不执行。新建即 `#[ignore]`。

/// M17/N5：应用图标冷启动预热的**全链内存代价**实测（调研批——任务书门槛：
/// 稳态增量 ≤~3MB 且 S1 口径不破（隐藏态 WS≤10MB / PB≤8MB），超标即停下带
/// 数据报 PM，不得凭估计实现）。headless：不建窗、不注键，只复刻预热线程
/// 会做的三步（索引扫描 → App 图标批 → 文件键 warm 批），每步记录
/// WS/PB/GDI/USER，最后 trim + 静置复测稳态，再整体释放对照。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m17n5_startup_preload_memory_probe() {
    use std::mem::size_of;
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::{
        GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetGuiResources,
    };

    fn mem_counters() -> (u64, u64) {
        let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
        let ok = unsafe {
            GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut counters as *mut PROCESS_MEMORY_COUNTERS_EX as *mut _,
                size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            )
        };
        if ok.is_ok() {
            (
                counters.WorkingSetSize as u64 / 1024,
                counters.PrivateUsage as u64 / 1024,
            )
        } else {
            (0, 0)
        }
    }
    fn stage(name: &str) {
        let (ws, pb) = mem_counters();
        println!(
            "M17N5PROBE stage={name} ws_kb={ws} pb_kb={pb} gdi={} user={}",
            unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) },
            unsafe { GetGuiResources(GetCurrentProcess(), GR_USEROBJECTS) },
        );
    }

    stage("t0_process");

    // step 1: the lazy app index the preload thread would build at startup.
    let (user_dir, common_dir) = zr_win::app_index::start_menu_dirs();
    let stats = zr_win::app_index::scan_start_menu(user_dir.as_deref(), common_dir.as_deref())
        .expect("start menu scan");
    let sources: Vec<(String, std::path::PathBuf)> = stats
        .records
        .iter()
        .filter_map(|r| {
            r.icon_source
                .as_ref()
                .map(|lnk| (r.path.to_string_lossy().to_lowercase(), lnk.clone()))
        })
        .collect();
    assert!(!sources.is_empty(), "start menu must yield apps");
    println!(
        "M17N5PROBE records={} icon_sources={}",
        stats.records.len(),
        sources.len()
    );
    stage("t1_index");

    // step 2: ALL app icon handles resident (the exact production cache).
    let mut apps = zr_win::icons::AppIconCache::default();
    apps.replace(zr_win::icons::build_icon_map(&sources));
    stage("t2_app_icons");

    // step 3: the M15/K3 file-key warm batch (attribute route, same keys).
    let mut files = zr_win::icons::FileIconCache::default();
    let keys = zr_win::icons::icon_warm_keys(zr_win::icons::ICON_WARM_DEFAULT_MAX);
    let (batch, _total_ms, _slowest_us) = zr_win::icons::resolve_keys_timed(&keys);
    let attempted = batch.len();
    let (adopted, dup) = files.adopt_warm(batch, &mut zr_win::shell::destroy_icon);
    assert_eq!(adopted + dup, attempted, "every handle lands exactly once");
    stage("t3_warm_files");

    // steady state: startup-trim + idle-trim equivalents, then a pause so
    // the shell/COM working set settles (S1-style hidden-idle point).
    let _ = zr_win::system::trim_working_set();
    std::thread::sleep(std::time::Duration::from_secs(3));
    stage("t4_after_trim_idle");
    assert!(
        mem_counters().1 > 0 && mem_counters().0 > 0,
        "counters must resolve for the report table"
    );

    // teardown (the probe must not leak into the next ignored test).
    apps.release();
    files.release();
    let _ = zr_win::system::trim_working_set();
    std::thread::sleep(std::time::Duration::from_secs(1));
    stage("t5_release");
}
