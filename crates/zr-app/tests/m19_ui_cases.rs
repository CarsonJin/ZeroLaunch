//! M19/K4 内存归因批（任务书：只落数据，不改功能）。
//!
//! 用户earlier-round序列（冷启动→≥10s→召唤输 `a` 看结果→隐藏 60s）实测
//! WS 0.85MB ✔ / PB **16.4MB**；执行者自测 t=60 PB=10.3MB，Δ≈6MB。本探针
//! 以同序列做进程级 headless 归因：A=冷实例（从不召唤，对照预热量）、
//! B=完整用户序列（搜索命中 → 应用/文件图标条目新增 = 主嫌疑带）。
//! 数据以 `M19K4PROBE` 行输出（WS/PrivateBytes 双口径 + 驻留图标计数 +
//! 日志预热量），回写 docs/dev-notes.md M19 节。
//!
//! 硬门禁断言只有一条（dev-notes 三态口径）：**稳态 WS ≤ 20MB**；
//! PB 是记录口径（Q14），超 8MB 只记录不红。若归因显示真实会话稳态可能
//! 逼近 18MB ⇒ 停下来报 PM 收紧 ICON_PRELOAD_MAX，不得私改。
//!
//! 隔离：唯一 `ZEROLAUNCH_INSTANCE_NS` + 临时 APPDATA + 独占热键段
//! （F17/F24，注册失败仅影响热键本身）；不触碰用户实例、`Alt+E`、
//! `%APPDATA%`。GATED：B 会短暂真实召唤弹窗（零桌面接触纪律 ⇒ 只在 PM
//! 声明的静默窗口里 `cargo test --release -p zr-app --test m19_ui_cases
//! -- --ignored --test-threads=1` 运行，预计墙钟 ~100s）。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetDlgItem, GetWindowThreadProcessId, PostMessageW, SMTO_ABORTIFHUNG,
    SendMessageTimeoutW, WM_KEYDOWN, WM_KEYUP, WM_SETTEXT,
};
use windows::core::PCWSTR;
use zr_win::single_instance::{
    INSTANCE_NS_ENV, WM_APP_IDENTIFY, WM_APP_IDENTIFY_REPLY, WM_APP_SHOW,
};
use zr_win::window::{
    WINDOW_CLASS_NAME, WM_APP_PROBE_ICONS, WM_APP_PROBE_LIST, WM_APP_PROBE_VISIBLE,
};

const EDIT_CTRL_ID: i32 = 1001;

struct ChildGuard {
    child: Child,
    exited: bool,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self {
            child,
            exited: false,
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.exited {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn temp_root(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("zerolaunch-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp root");
    dir
}

fn unique_namespace(root: &Path, suffix: &str) -> String {
    let base = root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("ns");
    format!("test-{base}-{suffix}")
}

fn write_appdata_config(appdata: &Path, hotkey: &str) -> PathBuf {
    let dir = appdata.join("ZeroLaunch");
    std::fs::create_dir_all(&dir).expect("create appdata/ZeroLaunch");
    let path = dir.join("config.toml");
    std::fs::write(
        &path,
        format!("[general]\nshow_on_startup = false\n\n[hotkey]\nbinding = \"{hotkey}\"\n"),
    )
    .expect("write config");
    path
}

fn spawn_bare(exe: &str, appdata: &Path, namespace: &str) -> ChildGuard {
    let mut cmd = Command::new(exe);
    cmd.env("APPDATA", appdata)
        .env(INSTANCE_NS_ENV, namespace)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .arg("--debug");
    ChildGuard::new(cmd.spawn().expect("spawn instance"))
}

fn identified_window(pid: u32) -> Option<HWND> {
    let mut after: Option<HWND> = None;
    for _ in 0..128 {
        let hwnd = match unsafe { FindWindowExW(None, after, WINDOW_CLASS_NAME, PCWSTR::null()) } {
            Ok(hwnd) if !hwnd.0.is_null() => hwnd,
            _ => break,
        };
        let mut window_pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut window_pid));
        }
        if window_pid == pid {
            let mut reply: usize = 0;
            let ok = unsafe {
                SendMessageTimeoutW(
                    hwnd,
                    WM_APP_IDENTIFY,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG,
                    100,
                    Some(&mut reply),
                )
            };
            if ok.0 != 0 && reply == WM_APP_IDENTIFY_REPLY {
                return Some(hwnd);
            }
        }
        after = Some(hwnd);
    }
    None
}

fn wait_until<T>(timeout: Duration, mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(value) = probe() {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn send_probe(hwnd: HWND, msg: u32) -> usize {
    let mut reply: usize = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            msg,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            500,
            Some(&mut reply),
        )
    };
    assert!(ok.0 != 0, "probe {msg} timed out");
    reply
}

/// K4 双口径（dev-notes 统一门禁）：WorkingSet + PrivateBytes，KB。
fn memory_kb(pid: u32) -> (u64, u64) {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .expect("open process for memory probe");
        let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        let ok = GetProcessMemoryInfo(
            handle,
            &mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX
                as *mut windows::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        );
        let _ = windows::Win32::Foundation::CloseHandle(handle);
        assert!(
            ok.is_ok(),
            "GetProcessMemoryInfo must succeed for pid {pid}"
        );
        (
            pmc.WorkingSetSize as u64 / 1024,
            pmc.PrivateUsage as u64 / 1024,
        )
    }
}

fn post_show(hwnd: HWND) {
    unsafe {
        PostMessageW(Some(hwnd), WM_APP_SHOW, WPARAM(0), LPARAM(0)).expect("post WM_APP_SHOW");
    }
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if send_probe(hwnd, WM_APP_PROBE_VISIBLE) == 1 {
            break;
        }
        assert!(Instant::now() < until, "popup never became visible");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn hide_and_wait(hwnd: HWND) {
    unsafe {
        let _ = PostMessageW(
            Some(hwnd),
            WM_KEYDOWN,
            WPARAM(VK_ESCAPE.0 as usize),
            LPARAM(0),
        );
        let _ = PostMessageW(
            Some(hwnd),
            WM_KEYUP,
            WPARAM(VK_ESCAPE.0 as usize),
            LPARAM(0),
        );
    }
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if send_probe(hwnd, WM_APP_PROBE_VISIBLE) == 0 {
            break;
        }
        assert!(Instant::now() < until, "popup never hid after Escape");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn set_edit_text(parent: HWND, text: &str) {
    let edit = unsafe { GetDlgItem(Some(parent), EDIT_CTRL_ID) }.expect("edit child window");
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        SendMessageTimeoutW(
            edit,
            WM_SETTEXT,
            WPARAM(0),
            LPARAM(wide.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            500,
            None,
        );
    }
}

fn quit_instance(exe: &str, appdata: &Path, namespace: &str) {
    let status: ExitStatus = Command::new(exe)
        .args(["--quit"])
        .env("APPDATA", appdata)
        .env(INSTANCE_NS_ENV, namespace)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("run --quit");
    assert!(status.success(), "--quit must exit 0: {status:?}");
}

fn read_log(appdata: &Path) -> String {
    let log = appdata
        .join("ZeroLaunch")
        .join("logs")
        .join("zerolaunch.log");
    std::fs::read_to_string(&log).unwrap_or_default()
}

/// K4：用户同序列 headless 复现归因。A=冷对照，B=召唤→输 `a`→看结果→隐藏。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m19k4_user_sequence_pb_attribution_probe() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m19k4");
    let data_a = root.join("appdata-a");
    let data_b = root.join("appdata-b");
    std::fs::create_dir_all(&data_a).expect("temp appdata a");
    std::fs::create_dir_all(&data_b).expect("temp appdata b");
    write_appdata_config(&data_a, "ctrl+alt+shift+F17");
    write_appdata_config(&data_b, "ctrl+alt+shift+F24");
    let ns_a = unique_namespace(&root, "k4a");
    let ns_b = unique_namespace(&root, "k4b");

    let inst_a = spawn_bare(exe, &data_a, &ns_a);
    let inst_b = spawn_bare(exe, &data_b, &ns_b);
    let pid_a = inst_a.child.id();
    let pid_b = inst_b.child.id();
    let hwnd_a = wait_until(Duration::from_secs(10), || identified_window(pid_a))
        .expect("A window must register");
    let hwnd_b = wait_until(Duration::from_secs(10), || identified_window(pid_b))
        .expect("B window must register");

    // 用户序列 B：等 ≥10s（含 TIMER_INDEX_WARM 预热链）→ 召唤 → 输 `a` →
    // 等结果行出现（图标条目新增带）→ 隐藏 → 60s 稳态。
    std::thread::sleep(Duration::from_secs(11));
    let (ws, pb) = memory_kb(pid_b);
    println!("M19K4PROBE role=B phase=t11_idle_ws_pb ws_kb={ws} pb_kb={pb}");
    post_show(hwnd_b);
    set_edit_text(hwnd_b, "a");
    let rows = wait_until(Duration::from_secs(15), || {
        let list = send_probe(hwnd_b, WM_APP_PROBE_LIST);
        (list & 0xFFFF > 0).then_some(list & 0xFFFF)
    })
    .expect("search `a` must produce result rows");
    // 让结果带图标绘制带出文件/应用图标缓存填充（等一轮 icon 交付+paint）。
    std::thread::sleep(Duration::from_millis(2500));
    let icons_seen = send_probe(hwnd_b, WM_APP_PROBE_ICONS);
    let (ws_vis, pb_vis) = memory_kb(pid_b);
    println!(
        "M19K4PROBE role=B phase=visible_results rows={rows} icons_app={} icons_file={} ws_kb={ws_vis} pb_kb={pb_vis}",
        icons_seen & 0xFFFF,
        icons_seen >> 16
    );
    hide_and_wait(hwnd_b);
    std::thread::sleep(Duration::from_secs(60));
    let (ws_b, pb_b) = memory_kb(pid_b);
    let icons_b = send_probe(hwnd_b, WM_APP_PROBE_ICONS);
    println!(
        "M19K4PROBE role=B phase=t60_hidden icons_app={} icons_file={} ws_kb={ws_b} pb_kb={pb_b}",
        icons_b & 0xFFFF,
        icons_b >> 16
    );

    // A：全程隐藏（冷对照 = 基线驻留 + 预热量；B-A 差 = 搜索命中新增带）。
    let (ws_a, pb_a) = memory_kb(pid_a);
    let icons_a = send_probe(hwnd_a, WM_APP_PROBE_ICONS);
    println!(
        "M19K4PROBE role=A phase=cold_never_summoned icons_app={} icons_file={} ws_kb={ws_a} pb_kb={pb_a}",
        icons_a & 0xFFFF,
        icons_a >> 16
    );
    let log_a = read_log(&data_a);
    let log_b = read_log(&data_b);
    let preload = |log: &str| -> String {
        log.lines()
            .rev()
            .find(|l| l.contains("icon preload done") || l.contains("icon build done"))
            .unwrap_or("<none>")
            .to_string()
    };
    println!("M19K4PROBE role=A log_preload={}", preload(&log_a));
    println!("M19K4PROBE role=B log_preload={}", preload(&log_b));
    println!(
        "M19K4PROBE delta d_pb_kb={} d_ws_kb={} (B_hidden - A_cold; earlier-round用户差值≈6100KB)",
        pb_b as i64 - pb_a as i64,
        ws_b as i64 - ws_a as i64
    );

    // 唯一硬断言：稳态 WS ≤ 20MB（三态口径；PB 只记录）。
    for (role, ws, pb) in [("A", ws_a, pb_a), ("B", ws_b, pb_b)] {
        assert!(
            ws <= 20 * 1024,
            "M19/K4: steady WS gate breached for {role}: ws={ws}KB pb={pb}KB — 停并上报"
        );
    }

    quit_instance(exe, &data_a, &ns_a);
    quit_instance(exe, &data_b, &ns_b);
    let _ = std::fs::remove_dir_all(&root);
}
