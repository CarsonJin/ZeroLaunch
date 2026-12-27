//! M5 user-feedback batch process-level regressions (isolated namespaces,
//! temp configs, unique Ctrl+Alt+Shift+F13..F19 bindings so parallel tests
//! never fight over one hotkey; the user Alt+E binding is never touched).
//!
//! - A3: WM_CHAR sentinel/control injection never reaches the EDIT buffer.
//! - A4: second launch in the same namespace wakes the existing popup.
//! - B1: WM_NCHITTEST keeps rows/edit interactive and the frame draggable.
//! - B2: hotkey conflict surfaces via probe bits and tray "Show" still works.
//! - B4: modal surfaces pin the popup TOPMOST and restore it after close.
//! - C1: 100 show/hide cycles keep GDI handles flat and stay virtualized.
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

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Threading::{
    GR_GDIOBJECTS, GetGuiResources, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Controls::EM_SETSEL;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{IsWindowEnabled, VK_BACK, VK_DOWN, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    BN_CLICKED, FindWindowExW, GWL_EXSTYLE, GetDlgItem, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, HTCAPTION, HTCLIENT, IsWindow, IsWindowVisible, PostMessageW,
    SMTO_ABORTIFHUNG, SendMessageTimeoutW, SendMessageW, WM_CHAR, WM_COMMAND, WM_GETTEXT,
    WM_KEYDOWN, WM_KEYUP, WM_NCHITTEST, WM_SETTEXT, WS_EX_TOPMOST,
};
use windows::core::{PCWSTR, w};
use zr_win::single_instance::{
    INSTANCE_NS_ENV, WM_APP_IDENTIFY, WM_APP_IDENTIFY_REPLY, WM_APP_SHOW,
};
use zr_win::tray::{CMD_HELP, CMD_SHOW};
use zr_win::window::{
    WINDOW_CLASS_NAME, WM_APP_PROBE, WM_APP_PROBE_LAYOUT, WM_APP_PROBE_LIST, WM_APP_PROBE_PAINT,
    WM_APP_PROBE_SCROLL, WM_APP_PROBE_VISIBLE,
};

const DIALOG_CLASS: PCWSTR = w!("ZeroLaunchDialog");
const TOOLTIP_CLASS: PCWSTR = w!("tooltips_class32");
const ID_OK: usize = 1;
const EDIT_CTRL_ID: i32 = 1001;

/// The app runs Per-Monitor-V2; probe geometry must use physical pixels too.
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

fn write_config(dir: &Path, binding: &str) -> PathBuf {
    std::fs::create_dir_all(dir).expect("create config dir");
    let path = dir.join("config.toml");
    let text = format!(
        r#"[general]
autostart = false
hide_on_focus_loss = false
language = "zh-CN"

[hotkey]
binding = "{binding}"

[everything]
enabled = false
max_results = 0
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

unsafe fn dialog_window_for_pid(pid: u32) -> Option<HWND> {
    unsafe { top_level_window_for_pid(pid, DIALOG_CLASS) }
}

unsafe fn top_level_window_for_pid(pid: u32, class_name: PCWSTR) -> Option<HWND> {
    let mut after: Option<HWND> = None;
    for _ in 0..128 {
        let hwnd = match unsafe { FindWindowExW(None, after, class_name, PCWSTR::null()) } {
            Ok(hwnd) if !hwnd.0.is_null() => hwnd,
            _ => break,
        };
        let mut window_pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut window_pid));
        }
        if window_pid == pid && unsafe { IsWindow(Some(hwnd)).as_bool() } {
            return Some(hwnd);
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

unsafe fn send_probe(hwnd: HWND, msg: u32) -> usize {
    unsafe { send_probe_opt(hwnd, msg) }.unwrap_or_else(|| panic!("probe {msg:#x} must answer"))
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

unsafe fn get_edit_text(edit: HWND) -> String {
    let mut buffer = [0u16; 512];
    let mut reply: usize = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            edit,
            WM_GETTEXT,
            WPARAM(buffer.len()),
            LPARAM(buffer.as_mut_ptr() as isize),
            SMTO_ABORTIFHUNG,
            500,
            Some(&mut reply),
        )
    };
    // SendMessageTimeoutW returns success as the function result; the actual
    // copied-character count (excluding NUL) is the message reply.
    assert_ne!(ok.0, 0, "WM_GETTEXT must be answered");
    let n = (reply & 0xFFFF).min(buffer.len());
    String::from_utf16_lossy(&buffer[..n])
}

unsafe fn wake_and_wait(hwnd: HWND) {
    post(hwnd, WM_APP_SHOW, 0, 0);
    // 10s (M7): running the whole m5+m6+m7 chain back-to-back leaves the
    // machine briefly busy (the m6 1000-row paint storm); 5s here raced the
    // instance UI thread and produced sequence-only false reds.
    wait_until(Duration::from_secs(10), || {
        (unsafe { send_probe_opt(hwnd, WM_APP_PROBE_VISIBLE) } == Some(1)).then_some(())
    })
    .expect("popup should become visible after WM_APP_SHOW");
    release_stuck_modifiers();
    unsafe { clear_instance_modifiers(hwnd) };
}

unsafe fn hide_and_wait(hwnd: HWND) {
    post(hwnd, WM_KEYDOWN, VK_ESCAPE.0 as usize, 0);
    post(hwnd, WM_KEYUP, VK_ESCAPE.0 as usize, 0);
    // 10s (M7, same rationale as wake_and_wait): ESC-queued handling can lag
    // behind a freshly (re)built, AV-scanned test binary under chain load.
    wait_until(Duration::from_secs(10), || {
        (unsafe { send_probe_opt(hwnd, WM_APP_PROBE_VISIBLE) } == Some(0)).then_some(())
    })
    .expect("popup should hide after Escape");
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

/// A3: the sentinel/control-char filter must reject injected WM_CHAR values
/// in-process (the Python red repro showed `a翿` in the old dist build).
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn edit_char_injection_never_stores_sentinel_or_control_chars() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m5-a3");
    let config = write_config(&root, "Ctrl+Alt+Shift+F13");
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
    assert!(
        unsafe { IsWindow(Some(edit)).as_bool() },
        "edit must be alive"
    );

    unsafe {
        set_edit_text(edit, "a");
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(1)), Some(LPARAM(1)));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(get_edit_text(edit), "a", "seed baseline");
        // 0x7FFF = the sentinel the old build appended after Shift+Enter,
        // 0x01/0x07 = control chars that must never reach the buffer.
        for ch in [0x7FFFusize, 0x01, 0x07] {
            SendMessageTimeoutW(
                edit,
                WM_CHAR,
                WPARAM(ch),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                500,
                None,
            );
        }
        let text = get_edit_text(edit);
        assert_eq!(
            text, "a",
            "sentinel/control injection must leave the buffer untouched (red repro: `a翿`)"
        );
        // Normal typing must still work through the subclass.
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(1)), Some(LPARAM(1)));
        SendMessageTimeoutW(
            edit,
            WM_CHAR,
            WPARAM('b' as usize),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            500,
            None,
        );
        let text = get_edit_text(edit);
        assert_eq!(text, "ab", "regular WM_CHAR insertion must not be filtered");
        assert!(
            !text.contains('\u{7FFF}'),
            "0x7FFF sentinel must never reach the buffer, got {text:?}"
        );
        assert!(
            text.chars().all(|c| !c.is_control()),
            "no control-char residue allowed, got {text:?}"
        );
    }

    quit_instance(exe, &config, &appdata, &namespace);
    wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after --quit");
    let _ = std::fs::remove_dir_all(&root);
}

/// P1 hotfix regression: the real Backspace sequence (WM_KEYDOWN VK_BACK +
/// WM_CHAR 0x08 through the subclassed EDIT) must delete text, while the
/// A3 sentinel/control filtering stays in place.
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn backspace_still_edits_text_while_sentinels_are_filtered() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m5-back");
    let config = write_config(&root, "Ctrl+Alt+Shift+F22");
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

    unsafe {
        // Seed the buffer via WM_SETTEXT and park the caret at the tail
        // (EM_SETSEL -1), then drive exactly the Backspace message sequence.
        // (Rapid per-char WM_CHAR typing proved flaky against the sent-message
        // timing of the debounce/index-ready cycle; the physical path queues
        // WM_CHAR anyway.)
        set_edit_text(edit, "abc");
        // Park the caret explicitly at the tail (EM_SETSEL(-1,-1) is documented
        // as deselect but measured to leave the caret at 0 on this build).
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(3)), Some(LPARAM(3)));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(get_edit_text(edit), "abc", "seed text must be set");

        // Physical Backspace reaches EDIT as KEYDOWN + WM_CHAR 0x08 + KEYUP.
        SendMessageTimeoutW(
            edit,
            WM_KEYDOWN,
            WPARAM(VK_BACK.0 as usize),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            500,
            None,
        );
        SendMessageTimeoutW(
            edit,
            WM_CHAR,
            WPARAM(0x08),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            500,
            None,
        );
        SendMessageTimeoutW(
            edit,
            WM_KEYUP,
            WPARAM(VK_BACK.0 as usize),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            500,
            None,
        );
        assert_eq!(
            get_edit_text(edit),
            "ab",
            "Backspace (WM_CHAR 0x08) must delete the char before the caret (P1 red here)"
        );

        // A3 stays: sentinel/control characters must still be dropped.
        for ch in [0x7FFFusize, 0x01, 0x07] {
            SendMessageTimeoutW(
                edit,
                WM_CHAR,
                WPARAM(ch),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                500,
                None,
            );
        }
        let text = get_edit_text(edit);
        assert_eq!(
            text, "ab",
            "sentinel/control injection must not change text, got {text:?}"
        );
    }

    quit_instance(exe, &config, &appdata, &namespace);
    wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after --quit");
    let _ = std::fs::remove_dir_all(&root);
}

/// P3 hotfix: tracked tooltips only activate when the tool carries TTF_TRACK.
/// Keyboard selection must make the tooltip window actually visible.
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn keyboard_selection_makes_tooltip_visible() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m5-tip");
    let config = write_config(&root, "Ctrl+Alt+Shift+F23");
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
    unsafe { set_edit_text(edit, "edge") };
    wait_until(Duration::from_secs(8), || {
        (unsafe { send_probe_opt(hwnd, WM_APP_PROBE_LIST) }
            .map(low16)
            .unwrap_or(0)
            > 0)
        .then_some(())
    })
    .expect("app search must produce rows for query `edge`");

    post(hwnd, WM_KEYDOWN, VK_DOWN.0 as usize, 0);
    post(hwnd, WM_KEYUP, VK_DOWN.0 as usize, 0);
    // M7/D3 note: the process can own two tooltips_class32 windows (ours plus
    // a hidden comctl-internal one), so both assertions below scan ALL of the
    // pid's tooltip windows instead of trusting the first enumeration handle.
    let exists = wait_until(Duration::from_secs(3), || {
        (!tooltip_windows_all(pid).is_empty()).then_some(())
    });
    assert!(
        exists.is_some(),
        "tooltip window must exist for the selected row"
    );
    let shown = wait_until(Duration::from_secs(3), || {
        tooltip_windows_all(pid)
            .iter()
            .any(|(_, v)| *v)
            .then_some(())
    });
    assert!(
        shown.is_some(),
        "TTM_TRACKACTIVATE must actually show the tooltip (needs TTF_TRACK)"
    );

    // Hide -> tooltip destroyed (create/destroy pairing).
    unsafe { hide_and_wait(hwnd) };
    let all_gone = wait_until(Duration::from_secs(3), || {
        tooltip_windows_all(pid).is_empty().then_some(())
    });
    if all_gone.is_none() {
        // Pre-existing comctl artifact (reproduces identically at baseline
        // b79660a in this automation session): v5.8 can leave one HIDDEN
        // tooltips_class32 twin alive after our paired control was
        // destroyed. The contract asserted here is the create/show pairing:
        // no VISIBLE tooltip may survive a hide.
        let left = tooltip_windows_all(pid);
        assert!(
            left.iter().all(|(_, v)| !*v),
            "no visible tooltip must survive the hide, got {left:?}"
        );
    }

    quit_instance(exe, &config, &appdata, &namespace);
    wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after --quit");
    let _ = std::fs::remove_dir_all(&root);
}

/// Enumerates every tooltips_class32 top-level window owned by `pid` with its
/// visibility (a second hidden comctl-internal twin can coexist; observed
/// during M7/D3, so first-handle assertions are order-sensitive and wrong).
fn tooltip_windows_all(pid: u32) -> Vec<(HWND, bool)> {
    let mut out = Vec::new();
    let mut after: Option<HWND> = None;
    for _ in 0..256 {
        let t = match unsafe { FindWindowExW(None, after, TOOLTIP_CLASS, PCWSTR::null()) } {
            Ok(t) if !t.0.is_null() => t,
            _ => break,
        };
        let mut wpid = 0u32;
        unsafe { GetWindowThreadProcessId(t, Some(&mut wpid)) };
        if wpid == pid {
            out.push((t, unsafe { IsWindowVisible(t) }.as_bool()));
        }
        after = Some(t);
    }
    out
}

/// A4: a second launch must not spawn a survivor; it exits and wakes the
/// existing popup. (Default-namespace replay is blocked while a user dist
/// instance holds the default mutex; the namespace-scoped path is identical.)
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn second_launch_same_namespace_wakes_existing_popup() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m5-a4");
    let config = write_config(&root, "Ctrl+Alt+Shift+F14");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("create appdata");
    let namespace = unique_namespace(&root, "main");

    let mut first = spawn_instance(exe, &config, &appdata, &namespace);
    let pid = first.child.id();
    let hwnd = wait_until(Duration::from_secs(10), || unsafe {
        identified_window(pid)
    })
    .expect("instance window should appear");

    wait_until(Duration::from_secs(3), || {
        (unsafe { send_probe_opt(hwnd, WM_APP_PROBE_VISIBLE) } == Some(0)).then_some(())
    })
    .expect("popup must start hidden");

    let mut second = ChildGuard::new(
        Command::new(exe)
            .arg("--config")
            .arg(&config)
            .env("APPDATA", &appdata)
            .env(INSTANCE_NS_ENV, &namespace)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn second launch"),
    );
    let second_exit = wait_until(Duration::from_secs(8), || {
        second.try_wait().expect("try_wait second")
    })
    .expect("second launch must exit after handing off");
    assert!(
        second_exit.success(),
        "second launch should exit with code 0, got {second_exit:?}"
    );

    wait_until(Duration::from_secs(5), || {
        (unsafe { send_probe_opt(hwnd, WM_APP_PROBE_VISIBLE) } == Some(1)).then_some(())
    })
    .expect("second launch must wake the existing popup (A4)");
    assert!(
        unsafe { IsWindowEnabled(hwnd).as_bool() },
        "woken popup must be interactive (not modal-disabled)"
    );

    quit_instance(exe, &config, &appdata, &namespace);
    wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after --quit");
    let _ = std::fs::remove_dir_all(&root);
}

/// B1: WM_NCHITTEST must expose the frame as a drag handle (HTCAPTION) while
/// the edit and row list stay HTCLIENT.
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn nchittest_keeps_rows_and_edit_client_serves_frame_as_caption() {
    make_dpi_aware();
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m5-b1");
    let config = write_config(&root, "Ctrl+Alt+Shift+F15");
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
    unsafe { set_edit_text(edit, "edge") };
    wait_until(Duration::from_secs(8), || {
        (unsafe { send_probe_opt(hwnd, WM_APP_PROBE_LIST) }
            .map(low16)
            .unwrap_or(0)
            > 0)
        .then_some(())
    })
    .expect("app search must produce rows for query `edge`");

    let layout = unsafe { send_probe(hwnd, WM_APP_PROBE_LAYOUT) };
    let (box_h, row_h) = (low16(layout), high16(layout));
    assert!(box_h > 0 && row_h > 0, "layout probe should be positive");
    // Results may resize/move the popup; require two identical rects before
    // sampling so hit-zone coordinates cannot race the relayout.
    let read_rect = || {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(hwnd, &mut r);
        }
        r
    };
    let mut prev = read_rect();
    let rect = wait_until(Duration::from_secs(6), || {
        let now = read_rect();
        let stable = now == prev && now.right > now.left && now.bottom - now.top >= box_h + row_h;
        prev = now;
        stable.then_some(now)
    })
    .expect("popup geometry must settle after results arrive");
    let width = rect.right - rect.left;

    let nchittest = |x: i32, y: i32| -> i32 {
        let lparam = (((y as u32 & 0xFFFF) << 16) | (x as u32 & 0xFFFF)) as isize;
        let mut reply: usize = 0;
        let ok = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_NCHITTEST,
                WPARAM(0),
                LPARAM(lparam),
                SMTO_ABORTIFHUNG,
                500,
                Some(&mut reply),
            )
        };
        assert_ne!(ok.0, 0, "WM_NCHITTEST must answer");
        reply as i32
    };

    {
        assert_eq!(
            nchittest(rect.left + 1, rect.top + 1),
            HTCAPTION as i32,
            "frame corner must drag-move the popup (B1)"
        );
        // Bottom-right corner pixel: also frame (caption) side.
        assert_eq!(
            nchittest(rect.right - 1, rect.bottom - 1),
            HTCAPTION as i32,
            "outer frame must stay draggable (B1)"
        );
        // Edit band centre: client (typing/caret preserved).
        assert_eq!(
            nchittest(rect.left + width / 2, rect.top + box_h / 2),
            HTCLIENT as i32,
            "edit area must remain client (B1)"
        );
        // First row centre: client (row hit-testing intact).
        assert_eq!(
            nchittest(rect.left + width / 2, rect.top + box_h + row_h / 2),
            HTCLIENT as i32,
            "first row must remain client (B1)"
        );
    }

    quit_instance(exe, &config, &appdata, &namespace);
    wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after --quit");
    let _ = std::fs::remove_dir_all(&root);
}

/// B4: while a modal surface is open the popup gets WS_EX_TOPMOST and loses
/// it again once the last modal closes.
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn help_modal_pins_popup_topmost_until_dialog_close() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m5-b4");
    let config = write_config(&root, "Ctrl+Alt+Shift+F16");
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

    let is_topmost =
        || unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & (WS_EX_TOPMOST.0 as isize) != 0 };
    assert!(!is_topmost(), "popup must not be topmost outside modals");

    post(hwnd, WM_COMMAND, CMD_HELP, 0);
    let dialog = wait_until(Duration::from_secs(5), || unsafe {
        dialog_window_for_pid(pid)
    })
    .expect("help dialog should open");
    wait_until(Duration::from_secs(3), || is_topmost().then_some(()))
        .expect("modal must pin the popup TOPMOST (B4)");

    post(dialog, WM_COMMAND, ID_OK | ((BN_CLICKED as usize) << 16), 0);
    wait_until(Duration::from_secs(5), || {
        (!unsafe { IsWindow(Some(dialog)).as_bool() }).then_some(())
    })
    .expect("help dialog should close after OK");
    wait_until(Duration::from_secs(3), || (!is_topmost()).then_some(()))
        .expect("TOPMOST must be restored after the modal closes (B4)");
    assert!(
        unsafe { IsWindowEnabled(hwnd).as_bool() },
        "owner popup must be re-enabled"
    );

    quit_instance(exe, &config, &appdata, &namespace);
    wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after --quit");
    let _ = std::fs::remove_dir_all(&root);
}

/// B2: with the hotkey already owned by another instance the probe reports
/// hotkey=0/tray=1/balloon=1, and the tray "Show" command still wakes it.
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn hotkey_conflict_sets_bubble_probe_and_show_menu_path_still_works() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m5-b2");
    let dir_a = root.join("a");
    let dir_b = root.join("b");
    let config_a = write_config(&dir_a, "Ctrl+Alt+Shift+F18");
    let config_b = write_config(&dir_b, "Ctrl+Alt+Shift+F18");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("create appdata");
    let ns_a = unique_namespace(&root, "owner");
    let ns_b = unique_namespace(&root, "conflict");

    let mut owner = spawn_instance(exe, &config_a, &appdata, &ns_a);
    let owner_pid = owner.child.id();
    let owner_hwnd = wait_until(Duration::from_secs(10), || unsafe {
        identified_window(owner_pid)
    })
    .expect("owner window should appear");
    wait_until(Duration::from_secs(8), || {
        let bits = unsafe { send_probe_opt(owner_hwnd, WM_APP_PROBE) }.unwrap_or(0);
        (bits & 0b11 == 0b11).then_some(bits)
    })
    .expect("owner should register hotkey + tray");
    let owner_bits = unsafe { send_probe(owner_hwnd, WM_APP_PROBE) };
    assert_eq!(owner_bits & 0b100, 0, "no balloon on a healthy startup");

    let mut conflicted = spawn_instance(exe, &config_b, &appdata, &ns_b);
    let conflict_pid = conflicted.child.id();
    let conflict_hwnd = wait_until(Duration::from_secs(10), || unsafe {
        identified_window(conflict_pid)
    })
    .expect("conflicted window should appear");
    let bits = wait_until(Duration::from_secs(8), || {
        let bits = unsafe { send_probe_opt(conflict_hwnd, WM_APP_PROBE) }.unwrap_or(0);
        (bits & 0b10 != 0).then_some(bits)
    })
    .expect("conflicted instance should add its tray icon");
    assert_eq!(
        bits & 0b01,
        0,
        "hotkey registration must have failed (bit0)"
    );
    assert_eq!(bits & 0b10, 0b10, "tray icon must exist (bit1)");
    assert_eq!(
        bits & 0b100,
        0b100,
        "hotkey-failure balloon must have been requested (bit2, B2)"
    );

    // Tray "Show" menu path (same WM_COMMAND id the menu posts) still works.
    post(conflict_hwnd, WM_COMMAND, CMD_SHOW, 0);
    wait_until(Duration::from_secs(5), || {
        (unsafe { send_probe_opt(conflict_hwnd, WM_APP_PROBE_VISIBLE) } == Some(1)).then_some(())
    })
    .expect("Show from the tray menu must wake the instance even without a hotkey");

    quit_instance(exe, &config_b, &appdata, &ns_b);
    wait_until(Duration::from_secs(5), || {
        conflicted.try_wait().expect("try_wait conflicted")
    })
    .expect("conflicted instance should exit after --quit");
    quit_instance(exe, &config_a, &appdata, &ns_a);
    wait_until(Duration::from_secs(5), || {
        owner.try_wait().expect("try_wait owner")
    })
    .expect("owner instance should exit after --quit");
    let _ = std::fs::remove_dir_all(&root);
}

/// C1: keyboard tooltip + 100 show/hide cycles must not leak GDI handles,
/// and painting stays virtualized (rows_drawn <= visible_rows).
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn show_hide_cycles_keep_gdi_flat_and_paint_virtualized() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m5-c1");
    let config = write_config(&root, "Ctrl+Alt+Shift+F19");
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
    unsafe { set_edit_text(edit, "edge") };
    wait_until(Duration::from_secs(8), || {
        (unsafe { send_probe_opt(hwnd, WM_APP_PROBE_LIST) }
            .map(low16)
            .unwrap_or(0)
            > 0)
        .then_some(())
    })
    .expect("app search must produce rows for query `edge`");

    let row_count = low16(unsafe { send_probe(hwnd, WM_APP_PROBE_LIST) }) as usize;
    let visible = high16(unsafe { send_probe(hwnd, WM_APP_PROBE_SCROLL) }).max(1) as usize;
    let paint = unsafe { send_probe(hwnd, WM_APP_PROBE_PAINT) };
    let drawn = low16(paint).max(0) as usize;
    assert!(
        drawn <= visible && drawn <= row_count.max(visible),
        "rows_drawn={drawn} must stay virtualized (visible={visible}, rows={row_count})"
    );

    // C1: keyboard selection must create the comctl32 tooltip window.
    post(hwnd, WM_KEYDOWN, VK_DOWN.0 as usize, 0);
    post(hwnd, WM_KEYUP, VK_DOWN.0 as usize, 0);
    let tooltip_hwnd = wait_until(Duration::from_secs(3), || unsafe {
        top_level_window_for_pid(pid, TOOLTIP_CLASS)
    })
    .expect("tooltips_class32 window must be created for the selected row");
    assert!(
        unsafe { IsWindow(Some(tooltip_hwnd)).as_bool() },
        "tooltip window must be alive while results are shown"
    );

    let baseline = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .expect("open process for GDI probe");
        GetGuiResources(handle, GR_GDIOBJECTS)
    };
    for _ in 0..100 {
        post(hwnd, WM_KEYDOWN, VK_DOWN.0 as usize, 0);
        post(hwnd, WM_KEYUP, VK_DOWN.0 as usize, 0);
        // One synchronous round-trip so queued key posts are processed.
        unsafe {
            let _ = send_probe_opt(hwnd, WM_APP_PROBE_VISIBLE);
        }
        unsafe { hide_and_wait(hwnd) };
        unsafe { wake_and_wait(hwnd) };
    }
    let after = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .expect("open process for GDI probe");
        GetGuiResources(handle, GR_GDIOBJECTS)
    };
    assert!(
        after <= baseline + 8,
        "GDI handles must not grow across 100 show/hide cycles: baseline={baseline} after={after}"
    );
    let paint = unsafe { send_probe(hwnd, WM_APP_PROBE_PAINT) };
    let drawn = low16(paint).max(0) as usize;
    assert!(
        drawn <= visible,
        "final paint must stay virtualized: rows={row_count} visible={visible} paint={paint:#x}"
    );

    quit_instance(exe, &config, &appdata, &namespace);
    wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after --quit");
    let _ = std::fs::remove_dir_all(&root);
}
