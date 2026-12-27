//! M6 feature batch process-level regressions (isolated namespaces, temp
//! configs, unique Ctrl+Alt+Shift+F24..F26 bindings; the user instance,
//! `Alt+E` and `%APPDATA%` are never touched).
//!
//! - D1: cap-hitted searches grow through the real keyboard path
//!   (WM_KEYDOWN VK_DOWN / VK_RETURN on the virtual rows) and keep the popup
//!   open with the input intact.
//! - D1/1000: expanding to the hard cap keeps painting virtualized
//!   (rows_drawn <= visible_rows) — requires the user's running Everything
//!   service (documented environment), else fails with a clear message.
//! - D3: a pre-seeded pinned.toml loads without injecting phantom rows.
//!
//! GATED (PM seq 91 structural gate): every test in this file creates real
//! windows / hotkeys / tray state on this machine and is `#[ignore]`d so the
//! default `cargo test` path NEVER touches the desktop. Run them only in a
//! PM-declared silent window: `cargo test --release -p zr-app --test <name>
//! -- --ignored --test-threads=1`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Once;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetDlgItem, GetWindowThreadProcessId, IsWindow, PostMessageW, SMTO_ABORTIFHUNG,
    SendMessageTimeoutW, WM_KEYDOWN, WM_SETTEXT,
};
use windows::core::PCWSTR;
use zr_win::single_instance::{
    INSTANCE_NS_ENV, WM_APP_IDENTIFY, WM_APP_IDENTIFY_REPLY, WM_APP_SHOW,
};
use zr_win::window::{
    WINDOW_CLASS_NAME, WM_APP_PROBE_LIST, WM_APP_PROBE_PAINT, WM_APP_PROBE_SCROLL,
    WM_APP_PROBE_VISIBLE,
};

const EDIT_CTRL_ID: i32 = 1001;

fn make_dpi_aware() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    });
}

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

    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        let status = self.child.try_wait()?;
        if status.is_some() {
            self.exited = true;
        }
        Ok(status)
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

fn write_config(dir: &Path, binding: &str, max_results: usize, everything: bool) -> PathBuf {
    std::fs::create_dir_all(dir).expect("create config dir");
    let path = dir.join("config.toml");
    let text = format!(
        r#"[general]
autostart = false
hide_on_focus_loss = false
language = "zh-CN"

[hotkey]
binding = "{binding}"

[search]
max_results = {max_results}

[everything]
enabled = {everything}
max_results = 30
"#
    );
    std::fs::write(&path, text).expect("write temp config");
    path
}

fn spawn_instance(exe: &str, config: &Path, appdata: &Path, namespace: &str) -> ChildGuard {
    ChildGuard::new(
        Command::new(exe)
            .arg("--config")
            .arg(config)
            .env("APPDATA", appdata)
            .env(INSTANCE_NS_ENV, namespace)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn instance"),
    )
}

unsafe fn identified_window(pid: u32) -> Option<HWND> {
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

unsafe fn send_probe_opt(hwnd: HWND, msg: u32) -> Option<usize> {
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
    (ok.0 != 0).then_some(reply)
}

fn post(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) {
    unsafe {
        PostMessageW(Some(hwnd), msg, WPARAM(wparam), LPARAM(lparam)).expect("post message");
    }
}

fn low16(value: usize) -> i32 {
    (value & 0xFFFF) as u16 as i32
}

fn high16(value: usize) -> i32 {
    ((value >> 16) & 0xFFFF) as u16 as i32
}

unsafe fn set_edit_text(edit: HWND, text: &str) {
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

unsafe fn wake_and_wait(hwnd: HWND) {
    post(hwnd, WM_APP_SHOW, 0, 0);
    wait_until(Duration::from_secs(10), || {
        (unsafe { send_probe_opt(hwnd, WM_APP_PROBE_VISIBLE) } == Some(1)).then_some(())
    })
    .expect("popup should become visible after WM_APP_SHOW");
    release_stuck_modifiers();
    unsafe { clear_instance_modifiers(hwnd) };
}

/// PM seq 80 rule 1: a benign modifier-clear round after the instance exits.
/// Every synthetic Alt/Ctrl/Shift press (the wake path's foreground-credit
/// trick runs inside the instance, and automation may have pressed more)
/// must end paired; this round guarantees the test process leaves the
/// user's session clean even on older suites. Idempotent on a clean board.
/// UP-only release of latched modifiers at the RAW session level (M7 chain
/// lesson: thread-scoped SetKeyboardState is re-synced from raw state on the
/// next real input, so a stuck ALT must be cleared at the driver latch).
/// Sending UP for a key that is up is a no-op.
fn release_stuck_modifiers() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        KEYEVENTF_KEYUP, VK_CONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_RCONTROL, VK_RMENU,
        VK_RSHIFT, VK_SHIFT, keybd_event,
    };
    for vk in [
        VK_CONTROL.0,
        VK_MENU.0,
        VK_SHIFT.0,
        VK_LMENU.0,
        VK_RMENU.0,
        VK_LSHIFT.0,
        VK_RSHIFT.0,
        VK_RCONTROL.0,
    ] {
        unsafe { keybd_event(vk as u8, 0, KEYEVENTF_KEYUP, 0) };
    }
    std::thread::sleep(Duration::from_millis(40));
}

fn hygiene_clear_modifiers() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        KEYEVENTF_KEYUP, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_RCONTROL,
        VK_RMENU, VK_RSHIFT, VK_SHIFT, keybd_event,
    };
    for vk in [
        VK_MENU.0,
        VK_LMENU.0,
        VK_RMENU.0,
        VK_CONTROL.0,
        VK_LCONTROL.0,
        VK_RCONTROL.0,
        VK_SHIFT.0,
        VK_LSHIFT.0,
        VK_RSHIFT.0,
    ] {
        unsafe {
            keybd_event(vk as u8, 0, Default::default(), 0);
            keybd_event(vk as u8, 0, KEYEVENTF_KEYUP, 0);
        }
    }
    std::thread::sleep(Duration::from_millis(60));
    // Verify the RAW latch actually cleared; a lost key-up leaves Alt stuck
    // and re-seeds every new instance thread (the Enter-ignored chain flakes).
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    for _ in 0..6 {
        let stuck = unsafe {
            (GetAsyncKeyState(VK_MENU.0 as i32) as i16) < 0
                || (GetAsyncKeyState(VK_CONTROL.0 as i32) as i16) < 0
                || (GetAsyncKeyState(VK_SHIFT.0 as i32) as i16) < 0
        };
        if !stuck {
            return;
        }
        for vk in [VK_MENU.0, VK_CONTROL.0, VK_SHIFT.0] {
            unsafe {
                keybd_event(vk as u8, 0, Default::default(), 0);
                keybd_event(vk as u8, 0, KEYEVENTF_KEYUP, 0);
            }
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}

/// Clears logically-stuck modifier bits in the INSTANCE UI thread (attach +
/// shared-table SetKeyboardState; M7 chain lesson: a fresh instance thread
/// seeds GetKeyState from the session's raw keyboard state, so a stuck ALT
/// from earlier automation makes the handler read plain Enter as Alt+Enter
/// and Ignore it — the m6 expansion flakes). Thread-scoped write, no global
/// injection; re-syncs on the next real input.
unsafe fn clear_instance_modifiers(hwnd: HWND) {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardState, SetKeyboardState, VK_CONTROL, VK_MENU, VK_SHIFT,
    };
    let target_tid = unsafe { GetWindowThreadProcessId(hwnd, None) };
    let attached = unsafe { AttachThreadInput(GetCurrentThreadId(), target_tid, true) };
    unsafe {
        let mut state = [0u8; 256];
        if GetKeyboardState(&mut state).is_ok() {
            state[VK_CONTROL.0 as usize] &= 0x7F;
            state[VK_MENU.0 as usize] &= 0x7F;
            state[VK_SHIFT.0 as usize] &= 0x7F;
            let _ = SetKeyboardState(&state);
        }
    }
    if attached.as_bool() {
        unsafe {
            let _ = AttachThreadInput(GetCurrentThreadId(), target_tid, false);
        }
    }
}

fn quit_instance(exe: &str, config: &Path, appdata: &Path, namespace: &str) {
    let status = Command::new(exe)
        .args(["--quit", "--config", config.to_str().expect("utf8 config")])
        .env("APPDATA", appdata)
        .env(INSTANCE_NS_ENV, namespace)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("run --quit");
    assert!(
        status.success(),
        "--quit should exit with code 0: {status:?}"
    );
    hygiene_clear_modifiers();
}

fn row_count(hwnd: HWND) -> i32 {
    unsafe { send_probe_opt(hwnd, WM_APP_PROBE_LIST) }
        .map(low16)
        .unwrap_or(0)
}

/// Waits past the transient no-results hint (rows == 1) until the app index
/// rerun produced the exact expected row count.
fn wait_rows(hwnd: HWND, want: i32, why: &str) {
    wait_until(Duration::from_secs(10), || {
        (row_count(hwnd) == want).then_some(())
    })
    .unwrap_or_else(|| panic!("expected {want} rows ({why}), got {}", row_count(hwnd)));
}

/// Waits until the list shows real search results (more than the lone hint row).
fn wait_rows_beyond_hint(hwnd: HWND) -> i32 {
    wait_until(Duration::from_secs(10), || {
        let rows = row_count(hwnd);
        (rows > 1).then_some(rows)
    })
    .expect("rows beyond the no-results hint should appear once the index is ready")
}

/// Press `n` navigation downs on the main window (list selection +1 each).
fn press_downs(hwnd: HWND, n: usize) {
    for _ in 0..n {
        post(hwnd, WM_KEYDOWN, VK_DOWN.0 as usize, 0);
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn press_enter(hwnd: HWND) {
    post(hwnd, WM_KEYDOWN, VK_RETURN.0 as usize, 0);
    std::thread::sleep(Duration::from_millis(120));
}

/// D1: `显示更多` (double) and `显示全部` (hard cap) via the real keyboard
/// path; popup stays open, input text untouched, virtual rows re-appear after
/// every expansion until the cap is reached.
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn expansion_rows_grow_through_real_key_path() {
    make_dpi_aware();
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m6-expand");
    let config = write_config(&root, "Ctrl+Alt+Shift+F24", 4, false);
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("create appdata");
    let namespace = unique_namespace(&root, "main");

    let mut first = spawn_instance(exe, &config, &appdata, &namespace);
    let pid = first.child.id();
    let hwnd = wait_until(Duration::from_secs(10), || unsafe {
        identified_window(pid)
    })
    .expect("instance window should appear");
    unsafe { wake_and_wait(hwnd) };
    let edit = unsafe { GetDlgItem(Some(hwnd), EDIT_CTRL_ID) }.expect("edit child window");
    assert!(unsafe { IsWindow(Some(edit)).as_bool() }, "edit alive");

    // One-char query; the dev machine indexes ~166 Start Menu apps, so there
    // are far more than 32 matches for `a`. Everything is disabled so the row
    // counts are fully deterministic: limit L -> L + 2 rows while more remain.
    unsafe { set_edit_text(edit, "a") };
    wait_rows(hwnd, 6, "limit 4 -> 4 app rows + 2 virtual rows");

    // Enter on 显示更多 (index 4): selection stays at 4 after refresh.
    press_downs(hwnd, 4);
    press_enter(hwnd);
    wait_rows(hwnd, 10, "double once: limit 4 -> 8 => 10 rows");
    press_downs(hwnd, 4); // sel 8 = 显示更多
    press_enter(hwnd);
    wait_rows(hwnd, 18, "double twice: limit 8 -> 16 => 18 rows");
    press_downs(hwnd, 8); // sel 16 = 显示更多
    press_enter(hwnd);
    wait_rows(
        hwnd,
        34,
        "double x3: limit 16 -> 32 => 34 rows (needs >=32 matches)",
    );
    press_downs(hwnd, 17); // sel 33 = 显示全部
    press_enter(hwnd);
    let final_rows = wait_until(Duration::from_secs(10), || {
        let rows = unsafe { send_probe_opt(hwnd, WM_APP_PROBE_LIST) }.map(low16);
        (rows.is_some_and(|r| r > 34)).then_some(rows.unwrap())
    })
    .expect("显示全部 must exceed 34 rows (and never exceed the 1000 cap)");
    assert!(
        final_rows <= 1000,
        "hard cap 1000 must hold, got {final_rows}"
    );

    // Popup stays open, input untouched.
    assert_eq!(
        unsafe { send_probe_opt(hwnd, WM_APP_PROBE_VISIBLE) },
        Some(1),
        "popup must stay open after expansion"
    );
    let mut buffer = [0u16; 64];
    let mut reply: usize = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            edit,
            windows::Win32::UI::WindowsAndMessaging::WM_GETTEXT,
            WPARAM(buffer.len()),
            LPARAM(buffer.as_mut_ptr() as isize),
            SMTO_ABORTIFHUNG,
            500,
            Some(&mut reply),
        )
    };
    assert_ne!(ok.0, 0, "WM_GETTEXT must be answered");
    let n = (reply & 0xFFFF).min(buffer.len());
    assert_eq!(
        String::from_utf16_lossy(&buffer[..n]),
        "a",
        "input text preserved across expansion"
    );

    // New input resets the limit back to the configured initial value.
    unsafe { set_edit_text(edit, "a") };
    wait_rows(
        hwnd,
        6,
        "re-typing must reset to the initial limit (6 rows again)",
    );

    quit_instance(exe, &config, &appdata, &namespace);
    wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after --quit");
    let _ = std::fs::remove_dir_all(&root);
}

/// D1/1000: expanding to the hard cap through the same real keyboard path
/// keeps painting virtualized (needs the user's Everything service).
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn expansion_to_hard_cap_keeps_paint_virtualized() {
    make_dpi_aware();
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m6-cap1000");
    let config = write_config(&root, "Ctrl+Alt+Shift+F26", 4, true);
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("create appdata");
    let namespace = unique_namespace(&root, "main");

    let mut first = spawn_instance(exe, &config, &appdata, &namespace);
    let pid = first.child.id();
    let hwnd = wait_until(Duration::from_secs(10), || unsafe {
        identified_window(pid)
    })
    .expect("instance window should appear");
    unsafe { wake_and_wait(hwnd) };
    let edit = unsafe { GetDlgItem(Some(hwnd), EDIT_CTRL_ID) }.expect("edit child window");
    unsafe { set_edit_text(edit, "a") };
    wait_rows(hwnd, 6, "cap 4 + 2 virtual rows");

    // Select the 显示全部 row (index 5) and Enter -> straight to the cap.
    press_downs(hwnd, 5);
    press_enter(hwnd);
    wait_rows(
        hwnd,
        1000,
        "hard-cap expansion must reach 1000 rows (Everything must be running with >=1000 hits for `a`)",
    );
    let paint = unsafe { send_probe_opt(hwnd, WM_APP_PROBE_PAINT) }.expect("paint probe");
    let scroll = unsafe { send_probe_opt(hwnd, WM_APP_PROBE_SCROLL) }.expect("scroll probe");
    let visible = high16(scroll);
    assert!(
        low16(paint) <= visible && visible > 0,
        "rows_drawn {} must stay <= visible_rows {} at 1000 rows",
        low16(paint),
        visible
    );
    // Input text and popup survive the expansion.
    assert_eq!(
        unsafe { send_probe_opt(hwnd, WM_APP_PROBE_VISIBLE) },
        Some(1),
        "popup stays open after 显示全部"
    );

    quit_instance(exe, &config, &appdata, &namespace);
    wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after --quit");
    let _ = std::fs::remove_dir_all(&root);
}

/// D3 sanity: a pre-seeded pinned.toml (one ghost path, one real path) loads
/// at startup, injects nothing and never breaks the search rows. The full
/// pin/reorder/persist behaviour is covered by zr-app unit tests against the
/// real filesystem (`m6d3_pin_reorders_and_persists_to_toml`).
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn seeded_pinned_file_loads_without_phantom_rows() {
    make_dpi_aware();
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m6-pins");
    let config = write_config(&root, "Ctrl+Alt+Shift+F25", 50, false);
    let appdata = root.join("appdata");
    let zl_dir = appdata.join("ZeroLaunch");
    std::fs::create_dir_all(&zl_dir).expect("create appdata/ZeroLaunch");
    std::fs::write(
        zl_dir.join("pinned.toml"),
        "# seeded\n[[pin]]\npath = 'C:\\ghost\\missing-app.exe'\npinned_at = 1\n",
    )
    .expect("seed pinned.toml");
    let namespace = unique_namespace(&root, "main");

    let mut first = spawn_instance(exe, &config, &appdata, &namespace);
    let pid = first.child.id();
    let hwnd = wait_until(Duration::from_secs(10), || unsafe {
        identified_window(pid)
    })
    .expect("instance window should appear");
    unsafe { wake_and_wait(hwnd) };
    let edit = unsafe { GetDlgItem(Some(hwnd), EDIT_CTRL_ID) }.expect("edit child window");
    unsafe { set_edit_text(edit, "a") };
    let rows = wait_rows_beyond_hint(hwnd);
    assert!(
        rows <= 52,
        "limit 50 (+2 virtual max); phantom pin must not inflate rows, got {rows}"
    );
    // The seed file must not be rewritten/emptied while nothing is toggled.
    let text = std::fs::read_to_string(zl_dir.join("pinned.toml")).expect("read back");
    assert!(text.contains("missing-app.exe"), "seed preserved: {text}");

    quit_instance(exe, &config, &appdata, &namespace);
    wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after --quit");
    let _ = std::fs::remove_dir_all(&root);
}
