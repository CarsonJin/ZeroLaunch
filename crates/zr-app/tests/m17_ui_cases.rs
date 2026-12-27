//! M17 第 11+12 轮尾账批（N1–N3），M19 回退批口径更新。
//!
//! - N1（M19/K1' 口径）：启动遇真损坏 config → 气泡经**唯一** helper
//!   `show_tray_bubble` 与热键冲突气泡**同一函数同一时机**（创建流内同步直发）
//!   落账；探针 bit3 + WM_APP_PROBE_BUBBLES 计数（真实调用位计数，非 API
//!   返回旗标）+ 日志行三证。延迟补发链（TIMER_CFG_BALLOON）已删除。
//! - N2（M19/K2' 口径）：`>` 态 Alt+Enter / Shift+Enter 经同一函数插入
//!   **同一个** U+00A0 脚本分隔符（不再插 CRLF）；WM_SYSCHAR 的 0x0D 仍被吞。
//! - N3（M19/K2' 回退版）：输入框**永久单行**——样式位恒 0、盒高恒等于基线；
//!   旧「随行增高」断言整体反转为无增长回归守卫（earlier-round用户实测纵向截半
//!   回归的红灯位）。
//!
//! 隔离：唯一 `ZEROLAUNCH_INSTANCE_NS` 命名空间 + 临时 APPDATA +
//! `Ctrl+Alt+Shift+F25/F26` 独占热键段；不触碰用户实例、`Alt+E`、
//! `%APPDATA%`。GATED（结构闸门）：本文件每个用例都会建真实窗口/托盘，
//! 全部 `#[ignore]`——只在 PM 声明的静默窗口里
//! `cargo test --release -p zr-app --test m17_ui_cases -- --ignored --test-threads=1`
//! 运行。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardState, SetKeyboardState, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetDlgItem, GetWindowThreadProcessId, PostMessageW, SMTO_ABORTIFHUNG,
    SendMessageTimeoutW, WM_GETTEXT, WM_KEYUP, WM_SETTEXT, WM_SYSCHAR, WM_SYSKEYDOWN,
};
use windows::core::PCWSTR;
use zr_win::single_instance::{
    INSTANCE_NS_ENV, WM_APP_IDENTIFY, WM_APP_IDENTIFY_REPLY, WM_APP_SHOW,
};
use zr_win::window::{
    WINDOW_CLASS_NAME, WM_APP_PROBE, WM_APP_PROBE_BUBBLES, WM_APP_PROBE_EDIT, WM_APP_PROBE_LAYOUT,
    WM_APP_PROBE_VISIBLE,
};

const EDIT_CTRL_ID: i32 = 1001;
static LAST_HWND: AtomicUsize = AtomicUsize::new(0);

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
    let hwnd = wait_until(Duration::from_secs(10), || identified_window(pid))
        .expect("instance window must register");
    LAST_HWND.store(hwnd.0 as usize, Ordering::Relaxed);
    hwnd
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

/// Every helper resolves the live child handle via GetDlgItem per call
/// (round-13 hardening; M19 removes the recreate hazard but the discipline
/// stays — cheap and structurally safe).
fn edit_hwnd(hwnd: HWND) -> HWND {
    unsafe { GetDlgItem(Some(hwnd), EDIT_CTRL_ID) }.expect("edit child window")
}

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

/// 修饰键卫生（PM seq 80 rule 1 同法）：所有注入以配对 UP 结束。
fn release_modifiers_up() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        KEYEVENTF_KEYUP, VK_MENU, VK_SHIFT, keybd_event,
    };
    unsafe {
        keybd_event(VK_MENU.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        keybd_event(VK_SHIFT.0 as u8, 0, KEYEVENTF_KEYUP, 0);
    }
    std::thread::sleep(Duration::from_millis(40));
}

/// 共享键表注入一条 Enter 键序（零全局键鼠，同 ctrl_tap 机制）：
/// `sys` 置 ALT（WM_SYSKEYDOWN/WM_SYSCHAR 路线 = 物理 Alt+Enter 形态），
/// 否则置 SHIFT（WM_KEYDOWN/WM_CHAR 路线 = 物理 Shift+Enter 形态）。
/// 消息后必回读缓冲（键可能丢）。
fn enter_tap(hwnd: HWND, sys: bool) {
    let edit = edit_hwnd(hwnd);
    release_modifiers_up();
    let target_tid = unsafe { GetWindowThreadProcessId(hwnd, None) };
    let attached = unsafe { AttachThreadInput(GetCurrentThreadId(), target_tid, true) };
    let mut delivered = false;
    unsafe {
        let mut state = [0u8; 256];
        if GetKeyboardState(&mut state).is_ok() {
            state[VK_CONTROL.0 as usize] &= 0x7F;
            if sys {
                state[VK_MENU.0 as usize] |= 0x80;
                state[VK_SHIFT.0 as usize] &= 0x7F;
            } else {
                state[VK_MENU.0 as usize] &= 0x7F;
                state[VK_SHIFT.0 as usize] |= 0x80;
            }
            if SetKeyboardState(&state).is_ok() {
                delivered = true;
                let down_msg = if sys {
                    WM_SYSKEYDOWN
                } else {
                    windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN
                };
                let char_msg = if sys {
                    WM_SYSCHAR
                } else {
                    windows::Win32::UI::WindowsAndMessaging::WM_CHAR
                };
                let lflags = if sys { 0x02100001isize } else { 0x00000001 };
                let _ = SendMessageTimeoutW(
                    edit,
                    down_msg,
                    WPARAM(windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN.0 as usize),
                    LPARAM(lflags),
                    SMTO_ABORTIFHUNG,
                    500,
                    None,
                );
                let _ = SendMessageTimeoutW(
                    edit,
                    char_msg,
                    WPARAM(0x0D),
                    LPARAM(lflags),
                    SMTO_ABORTIFHUNG,
                    500,
                    None,
                );
                let _ = SendMessageTimeoutW(
                    edit,
                    WM_KEYUP,
                    WPARAM(windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN.0 as usize),
                    LPARAM(0xC0020001),
                    SMTO_ABORTIFHUNG,
                    500,
                    None,
                );
                if sys {
                    state[VK_MENU.0 as usize] &= 0x7F;
                } else {
                    state[VK_SHIFT.0 as usize] &= 0x7F;
                }
                let _ = SetKeyboardState(&state);
            }
        }
    }
    if attached.as_bool() {
        unsafe {
            let _ = AttachThreadInput(GetCurrentThreadId(), target_tid, false);
        }
    }
    assert!(delivered, "shared keyboard table could not be set");
    std::thread::sleep(Duration::from_millis(300));
}

/// M17/N2 兼容入口：Alt+Enter（syskey 路线）。
fn alt_enter_tap(hwnd: HWND) {
    enter_tap(hwnd, true);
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

/// N1（M19 追加令 II 口径）：真损坏 config 启动 → 唯一 helper 经**共享
/// tray-ready 延迟通道**弹出（arm → `tray::is_registered` 确认后才发；
/// 热键气泡仍创建流同步=黄金对照基准）；bit3 + BUBBLES 调用位计数 +
/// 日志行三证。注意：headless 的 shown=true 只是 API 受理（earlier-round①
/// 现场教训），物理目击以用户手测为准。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m17n1_corrupt_startup_balloon_probe() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m17n1");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("temp appdata");
    let namespace = unique_namespace(&root, "n1");
    // 真损坏（截断的引号串）：宽容修复只处理非法转义，救不回这一行。
    write_appdata_config(
        &appdata,
        "[general]\nlanguage = \"zh-CN\"\nshow_on_startup = false\ntheme = \"lig\n",
    );
    let mut child = spawn_bare(exe, &appdata, &namespace, &["--debug"]);
    let hwnd = wait_window(&mut child);
    let tray = wait_until(Duration::from_secs(8), || {
        (send_probe(hwnd, WM_APP_PROBE) & 0x2 != 0).then_some(true)
    });
    assert!(tray.is_some(), "tray bit1 must come up");
    let popped = wait_until(Duration::from_secs(6), || {
        (send_probe(hwnd, WM_APP_PROBE) & 0x8 != 0).then_some(true)
    });
    assert!(
        popped.is_some(),
        "M19 追加令 II: tray-ready channel must pop within budget (probe bit3)"
    );
    // 调用位证据：helper 内单一真实调用，计数低 16 位 = 发起次数。
    let bubbles = send_probe(hwnd, WM_APP_PROBE_BUBBLES);
    assert!(
        bubbles & 0xFFFF >= 1,
        "M19/K1': WM_APP_PROBE_BUBBLES total must be >=1, got {bubbles:#x}"
    );
    assert!(
        bubbles >> 16 >= 1,
        "M19/K1': accepted count must be >=1, got {bubbles:#x}"
    );
    let log = appdata
        .join("ZeroLaunch")
        .join("logs")
        .join("zerolaunch.log");
    let text = std::fs::read_to_string(&log).expect("startup log exists");
    assert!(
        text.contains("config-broken balloon shown=true runtime=false"),
        "the STARTUP pop must log the K1' wording (attempt suffix allowed)"
    );
    quit_instance(exe, &appdata, &namespace);
    let _ = std::fs::remove_dir_all(&root);
}

/// N2（M19/K2' 口径）：`>` 态 Alt+Enter 插入且只插入**一个 U+00A0**，
/// 零 CRLF；样式位保持单行（bit0=0）；WM_SYSCHAR 0x0D 被吞（无 2×插字符）。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m17n2_alt_enter_syskey_separator_probe() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m17n2");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("temp appdata");
    let namespace = unique_namespace(&root, "n2");
    write_appdata_config(
        &appdata,
        "[general]\nshow_on_startup = false\n\n[hotkey]\nbinding = \"ctrl+alt+shift+F25\"\n",
    );
    let mut child = spawn_bare(exe, &appdata, &namespace, &["--debug"]);
    let hwnd = wait_window(&mut child);
    post_show(hwnd);
    set_edit_text(hwnd, ">dir");
    std::thread::sleep(Duration::from_millis(400));
    let before = send_probe(hwnd, WM_APP_PROBE_EDIT);
    assert_eq!(
        before & 0x7,
        0,
        "M19/K2': permanent single-line (style bits 0..2 must stay 0)"
    );
    alt_enter_tap(hwnd);
    let text = get_edit_text(hwnd);
    assert_eq!(
        text.matches('\u{00A0}').count(),
        1,
        "Alt+Enter must insert exactly ONE U+00A0 separator; text={text:?}"
    );
    assert_eq!(
        text.matches(['\r', '\n']).count(),
        0,
        "no raw CRLF may enter the buffer any more (K2' 乱字符根治) {text:?}"
    );
    let after = send_probe(hwnd, WM_APP_PROBE_EDIT);
    assert_eq!(after & 0x7, 0, "style stays single-line after the insert");
    release_modifiers_up();
    quit_instance(exe, &appdata, &namespace);
    let _ = std::fs::remove_dir_all(&root);
}

/// N3（M19/K2' 回退版 = 无增长回归守卫）：样式永不翻多行、盒高恒等于基线；
/// 两键各插一个 U+00A0（同一函数同一字符）；历史脏缓冲（WM_SETTEXT 直塞
/// CRLF）也只保持单行样式、盒高不变、不崩——删除/补 `>` 无地雷。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m17n3_single_line_never_grows_probe() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m17n3");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("temp appdata");
    let namespace = unique_namespace(&root, "n3");
    write_appdata_config(
        &appdata,
        "[general]\nshow_on_startup = false\n\n[hotkey]\nbinding = \"ctrl+alt+shift+F26\"\n",
    );
    let mut child = spawn_bare(exe, &appdata, &namespace, &["--debug"]);
    let hwnd = wait_window(&mut child);
    post_show(hwnd);
    let base_box = send_probe(hwnd, WM_APP_PROBE_LAYOUT) & 0xFFFF;
    let base_edit = send_probe(hwnd, WM_APP_PROBE_EDIT);
    let base_band = (base_edit >> 16) & 0xFFFF;

    // 两键一致（K2' 行为判据 1）：Shift+Enter 与 Alt+Enter 各加一个 NBSP。
    set_edit_text(hwnd, ">a");
    std::thread::sleep(Duration::from_millis(300));
    enter_tap(hwnd, false); // Shift+Enter
    enter_tap(hwnd, true); // Alt+Enter
    let text = get_edit_text(hwnd);
    assert_eq!(
        text.matches('\u{00A0}').count(),
        2,
        "both keys insert the SAME separator through the SAME function; text={text:?}"
    );
    assert_eq!(
        text.matches(['\r', '\n']).count(),
        0,
        "no raw breaks: {text:?}"
    );
    let probe = send_probe(hwnd, WM_APP_PROBE_EDIT);
    assert_eq!(probe & 0x7, 0, "single-line bits hold after two taps");
    assert_eq!(
        send_probe(hwnd, WM_APP_PROBE_LAYOUT) & 0xFFFF,
        base_box,
        "M19/K2': box height must NOT grow with separators (growth chain retired)"
    );

    // 历史脏缓冲：直接 WM_SETTEXT 塞 CRLF（模拟旧会话残留/粘贴）。样式与
    // 盒高不得动摇（round-13/14 乱字符地雷在 K2' 下只剩单行渲染位，控件本身
    // 把 CR/LF 当普通字符——这正是永久单行口径接受的行为，执行层由 cmd 归一）。
    set_edit_text(hwnd, ">a\r\nb");
    std::thread::sleep(Duration::from_millis(400));
    let dirty = send_probe(hwnd, WM_APP_PROBE_EDIT);
    assert_eq!(
        dirty & 0x7,
        0,
        "a break in the buffer must NOT flip the style"
    );
    assert_eq!(
        send_probe(hwnd, WM_APP_PROBE_LAYOUT) & 0xFFFF,
        base_box,
        "dirty buffer must not extend the box"
    );
    assert_eq!(
        (send_probe(hwnd, WM_APP_PROBE_EDIT) >> 16) & 0xFFFF,
        base_band,
        "EDIT band geometry is constant (no recreate churn)"
    );
    release_modifiers_up();
    quit_instance(exe, &appdata, &namespace);
    let _ = std::fs::remove_dir_all(&root);
}
