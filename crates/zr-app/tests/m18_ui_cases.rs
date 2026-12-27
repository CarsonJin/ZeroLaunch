//! M18 合并批（K1/K2/K3）进程级回归（M19 口径更新）。
//!
//! - K1（M19/K1' 口径）：运行中把配置改「真损坏」→ 下一个 config tick
//!   **当场**经唯一 helper `show_tray_bubble` 直发（与热键冲突气泡同一函数
//!   同一机制；延迟 TIMER_CFG_BALLOON 链已删除）。证据三件套：WM_APP_PROBE
//!   bit3、WM_APP_PROBE_BUBBLES 调用位计数、日志行。可修复场景由 zr-core 分类
//!   单测兜底，不弹。headless「shown=true」只证明 API 受理（earlier-round教训），
//!   最终仲裁仍是用户手测。
//! - K2（M19/K2' 回退版）：输入框永久单行——带 U+00A0 分隔符的 `>` 脚本
//!   样式位恒 0、盒高恒定；删 `>` 后分隔符仍在 → 不乱码不翻样式；分隔符删净
//!   → 状态自然回普通态。旧「保多行样式」断言整体反转。
//! - K3：隐藏实例（从不召唤）→ TIMER_INDEX_WARM 链必须把应用图标全量预热进
//!   驻留缓存（WM_APP_PROBE_ICONS low16>0 + 日志行），全程零桌面接触。
//!
//! 隔离：唯一 `ZEROLAUNCH_INSTANCE_NS` + 临时 APPDATA + 独占热键段；不触碰
//! 用户实例、`Alt+E`、`%APPDATA%`。GATED（结构闸门）：每个用例都建真实窗口/
//! 托盘，全部 `#[ignore]`——只在 PM 声明的静默窗口里
//! `cargo test --release -p zr-app --test m18_ui_cases -- --ignored --test-threads=1`
//! 运行。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetDlgItem, GetWindowThreadProcessId, PostMessageW, SMTO_ABORTIFHUNG,
    SendMessageTimeoutW, WM_GETTEXT, WM_SETTEXT,
};
use windows::core::PCWSTR;
use zr_win::single_instance::{
    INSTANCE_NS_ENV, WM_APP_IDENTIFY, WM_APP_IDENTIFY_REPLY, WM_APP_SHOW,
};
use zr_win::window::{
    WINDOW_CLASS_NAME, WM_APP_PROBE, WM_APP_PROBE_BUBBLES, WM_APP_PROBE_EDIT, WM_APP_PROBE_ICONS,
    WM_APP_PROBE_LAYOUT, WM_APP_PROBE_VISIBLE,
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

fn write_appdata_config(appdata: &Path, text: &str) -> PathBuf {
    let dir = appdata.join("ZeroLaunch");
    std::fs::create_dir_all(&dir).expect("create appdata/ZeroLaunch");
    let path = dir.join("config.toml");
    std::fs::write(&path, text).expect("write config");
    path
}

fn spawn_bare(exe: &str, appdata: &Path, namespace: &str, extra: &[&str]) -> ChildGuard {
    let mut cmd = Command::new(exe);
    cmd.env("APPDATA", appdata)
        .env(INSTANCE_NS_ENV, namespace)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for arg in extra {
        cmd.arg(arg);
    }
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
        std::thread::sleep(Duration::from_millis(25));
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

fn wait_window(child: &mut ChildGuard) -> HWND {
    let pid = child.child.id();
    wait_until(Duration::from_secs(10), || identified_window(pid))
        .expect("instance window must register")
}

fn post_show(hwnd: HWND) {
    unsafe {
        PostMessageW(Some(hwnd), WM_APP_SHOW, WPARAM(0), LPARAM(0)).expect("post WM_APP_SHOW");
    }
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if send_probe(hwnd, WM_APP_PROBE_VISIBLE) == 1 {
            break;
        }
        assert!(Instant::now() < until, "popup never became visible");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn edit_hwnd(hwnd: HWND) -> HWND {
    unsafe { GetDlgItem(Some(hwnd), EDIT_CTRL_ID) }.expect("edit child window")
}

/// M18/K2: the EDIT is recreated on style flips — resolve the live child
/// handle via GetDlgItem on EVERY access (a cached HWND dies with the flip).
fn set_edit_text(parent: HWND, text: &str) {
    let edit = edit_hwnd(parent);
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

fn get_edit_text(parent: HWND) -> String {
    let edit = edit_hwnd(parent);
    let mut buf = [0u16; 4096];
    // M21 取证修正（earlier-round入闸首跑假红根因）：SendMessageTimeoutW 的返回值
    // 是 BOOL，WM_GETTEXT 的真实长度在 lResult 出参里——旧版把 BOOL(1) 当长度
    // 截读，任何缓冲区读取都只剩首字符。纯测试脚手架缺陷，非产品缺陷。
    let mut reply: usize = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            edit,
            WM_GETTEXT,
            WPARAM(buf.len()),
            LPARAM(buf.as_mut_ptr() as isize),
            SMTO_ABORTIFHUNG,
            500,
            Some(&mut reply),
        )
    };
    assert!(ok.0 != 0, "WM_GETTEXT timed out");
    let n = reply.min(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

fn read_log(appdata: &Path) -> String {
    let log = appdata
        .join("ZeroLaunch")
        .join("logs")
        .join("zerolaunch.log");
    std::fs::read_to_string(&log).expect("startup log exists")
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

/// K1（M19 追加令 II 口径）：运行中真损坏 → 下一个 config tick **武装**
/// 共享 tray-ready 延迟通道（注册确认后弹出；bit3 + BUBBLES 调用位计数 +
/// 日志行三证；恢复合法=取消不发）。文案键在武装点定死（②防串台）。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m18k1_runtime_reload_balloon_probe() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m18k1");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("temp appdata");
    let namespace = unique_namespace(&root, "k1");
    let path = write_appdata_config(&appdata, "[general]\nshow_on_startup = false\n");
    let mut child = spawn_bare(exe, &appdata, &namespace, &["--debug"]);
    let hwnd = wait_window(&mut child);
    // tray registered, no balloon yet.
    let tray = wait_until(Duration::from_secs(8), || {
        (send_probe(hwnd, WM_APP_PROBE) & 0x2 != 0).then_some(true)
    });
    assert!(tray.is_some(), "tray bit1 must come up");
    assert_eq!(
        send_probe(hwnd, WM_APP_PROBE) & 0x8,
        0,
        "a HEALTHY startup must never arm the balloon"
    );
    // runtime hard corruption (truncated quote — the tolerant repair fails).
    std::fs::write(
        &path,
        "[general]\nlanguage = \"zh-CN\"\nshow_on_startup = false\ntheme = \"lig\n",
    )
    .expect("corrupt at runtime");
    // budget: reload gate ~2s + one poll tick + margin (M19: synchronous pop).
    let popped = wait_until(Duration::from_secs(12), || {
        (send_probe(hwnd, WM_APP_PROBE) & 0x8 != 0).then_some(true)
    });
    assert!(
        popped.is_some(),
        "M19 追加令 II: runtime corrupt must bubble via the tray-ready channel (probe bit3)"
    );
    // 调用位证据（同源）：计数器只在唯一 helper 的真实 tray::show_info 处自增。
    let bubbles = send_probe(hwnd, WM_APP_PROBE_BUBBLES);
    assert!(
        bubbles & 0xFFFF >= 1 && bubbles >> 16 >= 1,
        "M19/K1': the runtime fault must hit the ONE bubble call site, got {bubbles:#x}"
    );
    let text = read_log(&appdata);
    assert!(
        text.contains("config reload parse failed"),
        "reload fault must WARN on record"
    );
    assert!(
        text.contains("config-broken balloon shown=true runtime=true"),
        "the RUNTIME pop must log K1 wording via the shared channel"
    );
    // disk contract: the corrupt file is kept verbatim, no rename, no new .bak.
    assert_eq!(
        std::fs::read_to_string(&path).expect("reread"),
        "[general]\nlanguage = \"zh-CN\"\nshow_on_startup = false\ntheme = \"lig\n"
    );
    let leftovers: Vec<String> = std::fs::read_dir(appdata.join("ZeroLaunch"))
        .expect("list appdata dir")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_lowercase())
        .filter(|n| n.contains(".bak"))
        .collect();
    assert!(leftovers.is_empty(), "no .bak may appear: {leftovers:?}");
    quit_instance(exe, &appdata, &namespace);
    let _ = std::fs::remove_dir_all(&root);
}

/// K2（M19/K2' 回退版）：`>` 脚本带 U+00A0 分隔符 → 样式位恒 0（永久单行）、
/// 盒高恒定；删 `>` 分隔符仍在 → 不翻样式不炸雷；分隔符删净 → 普通态自然，
/// 全程缓冲区零 `\r\n`（earlier-round ᫰寺翺 乱码形态在源头消失）。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m18k2_separator_never_flips_style() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m18k2");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("temp appdata");
    let namespace = unique_namespace(&root, "k2");
    write_appdata_config(
        &appdata,
        "[general]\nshow_on_startup = false\n\n[hotkey]\nbinding = \"ctrl+alt+shift+F17\"\n",
    );
    let mut child = spawn_bare(exe, &appdata, &namespace, &["--debug"]);
    let hwnd = wait_window(&mut child);
    post_show(hwnd);
    let base_box = send_probe(hwnd, WM_APP_PROBE_LAYOUT) & 0xFFFF;
    let base_edit = send_probe(hwnd, WM_APP_PROBE_EDIT);
    let base_band = (base_edit >> 16) & 0xFFFF;
    assert_eq!(base_edit & 0x7, 0, "summoned EDIT is single-line (bits 0)");

    // `>` script carrying the locked separator: still ONE line of style.
    set_edit_text(hwnd, ">a\u{00A0}b");
    std::thread::sleep(Duration::from_millis(400));
    let multi = send_probe(hwnd, WM_APP_PROBE_EDIT);
    assert_eq!(
        multi & 0x7,
        0,
        "M19/K2': `>` + separator must NOT touch ES_MULTILINE/AUTOVSCROLL/WANTRETURN"
    );
    assert_eq!(
        send_probe(hwnd, WM_APP_PROBE_LAYOUT) & 0xFFFF,
        base_box,
        "box height constant in `>` mode (growth chain retired)"
    );
    let text = get_edit_text(hwnd);
    assert_eq!(
        text, ">a\u{00A0}b",
        "buffer round-trips the separator exactly"
    );
    assert_eq!(
        text.matches(['\r', '\n']).count(),
        0,
        "no raw breaks: {text:?}"
    );

    // delete `>`: separator stays — single-line style was NEVER flipped, so
    // the round-13/14 stray-glyph window (buffer break under ES_SINGLELINE)
    // is structurally impossible; assert the state simply holds.
    set_edit_text(hwnd, "a\u{00A0}b");
    std::thread::sleep(Duration::from_millis(400));
    let kept = send_probe(hwnd, WM_APP_PROBE_EDIT);
    assert_eq!(
        kept & 0x7,
        0,
        "no `>`: style unchanged (nothing to flip back)"
    );
    assert_eq!(
        (send_probe(hwnd, WM_APP_PROBE_LAYOUT) & 0xFFFF) as i32,
        base_box as i32,
        "box stays at base"
    );
    assert_eq!(
        (send_probe(hwnd, WM_APP_PROBE_EDIT) >> 16) & 0xFFFF,
        base_band,
        "EDIT band geometry constant (no recreate churn)"
    );

    // separator fully deleted -> plain single-line state, no landmines.
    set_edit_text(hwnd, "ab");
    std::thread::sleep(Duration::from_millis(400));
    let back = send_probe(hwnd, WM_APP_PROBE_EDIT);
    assert_eq!(back & 0x7, 0, "clean buffer stays single-line");
    let back_text = get_edit_text(hwnd);
    assert_eq!(
        back_text, "ab",
        "no residual control chars after clearing: {back_text:?}"
    );
    assert_eq!(
        (send_probe(hwnd, WM_APP_PROBE_LAYOUT) & 0xFFFF) as i32,
        base_box as i32,
        "box height never moved across the whole cycle"
    );
    // 多行照常执行 = zr-core 单测（temp_script_content 单点拆行）+ earlier-round
    // 手测清单；此处不 spawn cmd.exe（零桌面接触纪律）。
    quit_instance(exe, &appdata, &namespace);
    let _ = std::fs::remove_dir_all(&root);
}

/// K3：隐藏实例自启 → 应用图标全量预热进驻留缓存，全程不得显示弹窗。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m18k3_startup_preload_hidden_probe() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m18k3");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("temp appdata");
    let namespace = unique_namespace(&root, "k3");
    write_appdata_config(&appdata, "[general]\nshow_on_startup = false\n");
    let mut child = spawn_bare(exe, &appdata, &namespace, &["--debug"]);
    let hwnd = wait_window(&mut child);
    let warmed = wait_until(Duration::from_secs(30), || {
        let icons = send_probe(hwnd, WM_APP_PROBE_ICONS);
        (icons & 0xFFFF > 0).then_some(icons)
    })
    .expect("M18/K3: hidden startup must pre-warm the app-icon cache");
    // zero desktop contact: the popup never became visible during the run.
    assert_eq!(
        send_probe(hwnd, WM_APP_PROBE_VISIBLE),
        0,
        "preload must stay hidden"
    );
    let text = read_log(&appdata);
    assert!(
        text.contains("startup icon preload: app index warm requested"),
        "the warm timer must fire"
    );
    assert!(
        text.contains("icon preload done"),
        "the hidden adoption path must log the done line"
    );
    // warm count is the REAL cache size (lower16 of the probe).
    assert!(
        (warmed & 0xFFFF) >= 1,
        "at least one resident app icon after preload"
    );
    quit_instance(exe, &appdata, &namespace);
    let _ = std::fs::remove_dir_all(&root);
}

/// M24c-fix2/G1+G3（静默窗真跑）：软调整气泡——与硬损坏同源单 helper、
/// 共享 tray-ready 延迟通道。启动与运行中两时序都触达；转义修复负例维持
/// earlier-round判例（不弹）；同内容再保存去重不重弹；硬损坏事件只弹硬损坏
/// 一条（同事件无双泡）。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m24cg1_soft_adjust_bubble_and_dedup() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");

    // ===== Leg A：启动时序（越界值预置）=====
    let root_a = temp_root("m24cg1-boot");
    let appdata_a = root_a.join("appdata");
    std::fs::create_dir_all(&appdata_a).expect("appdata a");
    let ns_a = unique_namespace(&root_a, "g1boot");
    write_appdata_config(
        &appdata_a,
        "[general]\nshow_on_startup = false\n\n[hotkey]\nbinding = \"Ctrl+Alt+F21\"\n\n[search]\nmode = \"regex2\"\n\n[ui]\nwidth_ratio = 1.5\n",
    );
    let mut child_a = spawn_bare(exe, &appdata_a, &ns_a, &["--debug"]);
    let hwnd_a = wait_window(&mut child_a);
    assert!(
        wait_until(Duration::from_secs(8), || {
            (send_probe(hwnd_a, WM_APP_PROBE) & 0x2 != 0).then_some(true)
        })
        .is_some(),
        "tray bit1 must come up (startup leg)"
    );
    let popped_a = wait_until(Duration::from_secs(15), || {
        read_log(&appdata_a)
            .contains("config-adjusted balloon shown=true runtime=false")
            .then_some(true)
    });
    let text_a = read_log(&appdata_a);
    assert!(
        popped_a.is_some(),
        "G1: a startup file with adjusted values MUST surface one soft-adjust balloon; log tail {text_a}"
    );
    let bubbles_a = send_probe(hwnd_a, WM_APP_PROBE_BUBBLES);
    assert!(
        bubbles_a & 0xFFFF >= 1 && bubbles_a >> 16 >= 1,
        "G1: the soft-adjust pop rides the ONE helper, got {bubbles_a:#x}"
    );
    assert!(
        text_a.contains("config value adjusted: search.mode")
            && text_a.contains("config value adjusted: ui.width_ratio"),
        "G1: the log must list EVERY adjusted value as 键名: 原值 → 生效值; tail {text_a}"
    );
    assert_eq!(
        text_a.matches("config-adjusted balloon shown=true").count(),
        1,
        "G1: one startup event = exactly one pop"
    );
    assert_eq!(
        send_probe(hwnd_a, WM_APP_PROBE) & 0x8,
        0x8,
        "the shared cfg-channel bit3 must be set by the soft pop"
    );
    quit_instance(exe, &appdata_a, &ns_a);
    let _ = std::fs::remove_dir_all(&root_a);

    // ===== Leg B：运行中时序 =====
    let root = temp_root("m24cg1-run");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata b");
    let namespace = unique_namespace(&root, "g1run");
    let path = write_appdata_config(
        &appdata,
        "[general]\nshow_on_startup = false\n\n[hotkey]\nbinding = \"Ctrl+Alt+F22\"\n",
    );
    let mut child = spawn_bare(exe, &appdata, &namespace, &["--debug"]);
    let hwnd = wait_window(&mut child);
    wait_until(Duration::from_secs(8), || {
        (send_probe(hwnd, WM_APP_PROBE) & 0x2 != 0).then_some(true)
    })
    .expect("tray bit1 (runtime leg)");
    assert_eq!(
        send_probe(hwnd, WM_APP_PROBE) & 0x8,
        0,
        "a HEALTHY startup must never arm the balloon"
    );
    let base = send_probe(hwnd, WM_APP_PROBE_BUBBLES);

    // B1 转义修复负例（earlier-round判例：可修复且无值调整 = 零泡）。
    std::fs::write(
        &path,
        "[general]\neditor_path = \"C:\\Windows\\win.ini\"\nshow_on_startup = false\n\n[hotkey]\nbinding = \"Ctrl+Alt+F22\"\n",
    )
    .expect("escape-only damage");
    let repaired = wait_until(Duration::from_secs(10), || {
        read_log(&appdata).contains("auto-repaired").then_some(true)
    });
    assert!(
        repaired.is_some(),
        "the escape-repair WARN line must still appear"
    );
    assert_eq!(
        send_probe(hwnd, WM_APP_PROBE) & 0x8,
        0,
        "G1 判例: escape-only repair stays SILENT (no balloon)"
    );
    assert_eq!(
        send_probe(hwnd, WM_APP_PROBE_BUBBLES),
        base,
        "escape-only must not touch the ONE bubble call site"
    );

    // B2 转义+软调整并存：恰好一泡（软），且无 config-broken 线。
    std::fs::write(
        &path,
        "[general]\neditor_path = \"C:\\Windows\\win.ini\"\nshow_on_startup = false\n\n[hotkey]\nbinding = \"Ctrl+Alt+F22\"\n\n[ui]\nwidth_ratio = 1.5\n",
    )
    .expect("escape damage + adjusted value");
    let popped_b2 = wait_until(Duration::from_secs(15), || {
        read_log(&appdata)
            .contains("config-adjusted balloon shown=true runtime=true")
            .then_some(true)
    });
    let text_b2 = read_log(&appdata);
    assert!(
        popped_b2.is_some(),
        "G1: a runtime soft-adjust event must pop via the shared delayed channel; tail {text_b2}"
    );
    assert_eq!(
        send_probe(hwnd, WM_APP_PROBE_BUBBLES) & 0xFFFF,
        (base & 0xFFFF) + 1,
        "G1: exactly one bubble call for the event"
    );
    assert!(
        !text_b2.contains("config-broken balloon"),
        "repaired+adjusted must NOT masquerade as hard corruption; tail {text_b2}"
    );
    let after_b2 = send_probe(hwnd, WM_APP_PROBE_BUBBLES);

    // B3 同内容再保存：内容键去重，不重弹。
    std::fs::write(
        &path,
        "[general]\neditor_path = \"C:\\Windows\\win.ini\"\nshow_on_startup = false\n\n[hotkey]\nbinding = \"Ctrl+Alt+F22\"\n\n[ui]\nwidth_ratio = 1.5\n",
    )
    .expect("identical re-save");
    let deduped = wait_until(Duration::from_secs(10), || {
        read_log(&appdata)
            .contains("identical-content re-save detected by stamp: warning group deduped")
            .then_some(true)
    });
    assert!(
        deduped.is_some(),
        "the content-keyed audit must log the dedup"
    );
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(
        send_probe(hwnd, WM_APP_PROBE_BUBBLES),
        after_b2,
        "G1: an identical re-save must NOT re-pop (dedup contract)"
    );

    // B4 硬损坏：只弹硬损坏一条（同事件无双泡）。
    std::fs::write(
        &path,
        "[general]\nlanguage = \"zh-CN\"\ntheme = \"lig\nshow_on_startup = false\n",
    )
    .expect("hard corruption");
    let popped_b4 = wait_until(Duration::from_secs(15), || {
        read_log(&appdata)
            .contains("config-broken balloon shown=true runtime=true")
            .then_some(true)
    });
    assert!(
        popped_b4.is_some(),
        "K1 channel still delivers hard faults (regression guard)"
    );
    let text_end = read_log(&appdata);
    assert_eq!(
        text_end
            .matches("config-adjusted balloon shown=true runtime=true")
            .count(),
        1,
        "G1: the hard event adds NO second (soft) balloon; tail {text_end}"
    );
    assert_eq!(
        send_probe(hwnd, WM_APP_PROBE_BUBBLES) & 0xFFFF,
        (after_b2 & 0xFFFF) + 1,
        "G1: the hard event is exactly one bubble on the shared channel"
    );
    quit_instance(exe, &appdata, &namespace);
    let _ = std::fs::remove_dir_all(&root);
}
