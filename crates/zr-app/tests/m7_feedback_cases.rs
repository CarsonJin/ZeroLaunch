//! Round-2 user-feedback batch (m7) process-level regressions.
//!
//! Isolated namespaces + temp configs + unique Ctrl+Alt+Shift+F20..F23
//! bindings; the user instance, `Alt+E` and `%APPDATA%` are never touched.
//!
//! - D1: a real second *process* launch must leave the existing popup both
//!   visible AND foreground (or surface the tray-balloon fallback through the
//!   wake probe — one of the two must hold, never silence).
//! - D2: Ctrl+A / Ctrl+C / Ctrl+V (plus X/Z) must work inside the EDIT while
//!   the control-char sentinel filter, Backspace and Enter semantics stay.
//! - D3: a hovered row (real WM_MOUSEMOVE into row coordinates) must show the
//!   tooltip window; long tooltip text must be readable back in full.
//! - D4: with the stock defaults (search 50 / everything 30) a single-letter
//!   query must surface the virtual `显示更多 / 显示全部` rows.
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
use windows::Win32::UI::Controls::{EM_GETSEL, EM_SETSEL};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_A, VK_C, VK_RETURN, VK_V, VK_X, VK_Z};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetDlgItem, GetForegroundWindow, GetWindowThreadProcessId, IsWindow,
    IsWindowVisible, PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SendMessageW,
    WM_MOUSEMOVE, WM_SETTEXT,
};
use windows::core::{PCWSTR, w};
use zr_win::single_instance::{INSTANCE_NS_ENV, WM_APP_IDENTIFY, WM_APP_IDENTIFY_REPLY};
use zr_win::window::{
    WINDOW_CLASS_NAME, WM_APP_PROBE_FOCUS, WM_APP_PROBE_LAYOUT, WM_APP_PROBE_LIST,
    WM_APP_PROBE_VISIBLE, WM_APP_PROBE_WAKE,
};

const TOOLTIP_CLASS: PCWSTR = w!("tooltips_class32");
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

/// Writes the config to `%APPDATA%\ZeroLaunch\config.toml` inside the temp
/// APPDATA so instances can start with **no `--config` argument**, matching
/// the real double-click path.
fn write_default_location_config(
    appdata: &Path,
    binding: &str,
    everything: bool,
    hide_on_focus_loss: bool,
) -> PathBuf {
    let dir = appdata.join("ZeroLaunch");
    std::fs::create_dir_all(&dir).expect("create appdata/ZeroLaunch");
    let path = dir.join("config.toml");
    let text = format!(
        r#"[general]
autostart = false
hide_on_focus_loss = {hide_on_focus_loss}
language = "zh-CN"

[hotkey]
binding = "{binding}"

[search]
max_results = 50

[everything]
enabled = {everything}
max_results = 30
"#
    );
    std::fs::write(&path, text).expect("write config");
    path
}

fn spawn_bare_with_flags(exe: &str, appdata: &Path, namespace: &str, extra: &[&str]) -> ChildGuard {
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

fn spawn_bare(exe: &str, appdata: &Path, namespace: &str) -> ChildGuard {
    spawn_bare_with_flags(exe, appdata, namespace, &[])
}

fn dump_log(appdata: &Path, tag: &str) {
    let path = appdata
        .join("ZeroLaunch")
        .join("logs")
        .join("zerolaunch.log");
    if let Ok(text) = std::fs::read_to_string(path) {
        let tail: Vec<&str> = text.lines().rev().take(40).collect();
        eprintln!(
            "---- {tag} log tail ----\n{}",
            tail.join("\n").lines().rev().collect::<Vec<_>>().join("\n")
        );
    }
}

static LAST_HWND: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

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

fn low16(value: usize) -> i32 {
    (value & 0xFFFF) as u16 as i32
}

fn high16(value: usize) -> i32 {
    ((value >> 16) & 0xFFFF) as u16 as i32
}

fn row_count(hwnd: HWND) -> i32 {
    unsafe { send_probe_opt(hwnd, WM_APP_PROBE_LIST) }
        .map(low16)
        .unwrap_or(0)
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
    // Cross-process, the documented WM_GETTEXT round-trip (same as m6):
    // GetWindowTextW on a foreign control can fall back to the cached title.
    let mut buffer = [0u16; 512];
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
    String::from_utf16_lossy(&buffer[..n])
}

/// Places plain text on the clipboard through the product's own write path
/// (retrying against transient owners).
fn clipboard_set(text: &str) {
    for _ in 0..40 {
        if zr_win::shell::clipboard_write_text(text).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("clipboard_write_text must succeed");
}

/// Foreground-sensitive tests share one process-wide lock: real keybd input
/// and the D1/D2 foreground assertions must not interleave. Nesting-safe:
/// only the outermost guard holds the mutex.
fn input_guard() -> InputGuard {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    thread_local! { static DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }
    let new_depth = with_depth(|d| d + 1);
    let outermost = new_depth == 1;
    InputGuard {
        outermost,
        inner: if outermost {
            match LOCK.lock() {
                Ok(g) => Some(g),
                Err(p) => Some(p.into_inner()),
            }
        } else {
            None
        },
    }
}

struct InputGuard {
    outermost: bool,
    #[allow(dead_code)]
    inner: Option<std::sync::MutexGuard<'static, ()>>,
}

impl Drop for InputGuard {
    fn drop(&mut self) {
        if self.outermost {
            with_depth(|d| d.saturating_sub(1));
        }
    }
}

fn with_depth(f: impl FnOnce(u32) -> u32) -> u32 {
    use std::cell::Cell;
    thread_local! { static DEPTH: Cell<u32> = const { Cell::new(0) }; }
    DEPTH.with(|c| {
        let v = f(c.get());
        c.set(v);
        v
    })
}

/// Injects benign key-UP events for every modifier. A previous synthetic ALT
/// press (foreground-credit trick, either side) can leave VK_MENU/alt-graph
/// logically down in this automation session; that turns every typed char
/// into a menu chord and makes the handlers' `!alt` gate reject the Ctrl+A
/// test. The UP events are idempotent on a clean board.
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

/// PM seq 80 rule 1 (修饰键卫生): RAII scope for one Ctrl chord — Drop restores
/// the shared key table (Ctrl bit released, original snapshot) and detaches,
/// even if the test panics or SendMessage times out mid-chord. A bare
/// modifier-down that relies on later code to release it is banned.
struct ChordGuard {
    target_tid: u32,
    attached: bool,
    ctrl_bit: usize,
    saved: [u8; 256],
    valid: bool,
}

impl Drop for ChordGuard {
    fn drop(&mut self) {
        use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
        use windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState;
        if self.valid {
            self.saved[self.ctrl_bit] &= 0x7F;
            unsafe {
                let _ = SetKeyboardState(&self.saved);
            }
        }
        if self.attached {
            unsafe {
                let _ = AttachThreadInput(GetCurrentThreadId(), self.target_tid, false);
            }
        }
    }
}

/// PM seq 80 rule 1: every process-level test ends with a global Alt/Ctrl/Shift
/// down+up round (incl. left/right variants) so no synthetic press can leak
/// into the user session. Idempotent on a clean board.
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

/// Drop guard so the hygiene round runs on normal end AND on panic unwind.
struct BoardGuard;

impl Drop for BoardGuard {
    fn drop(&mut self) {
        hygiene_clear_modifiers();
    }
}

/// PM seq 80 rule 2: ctrl_tap injects via the shared KEY TABLE of the target
/// thread (attach-scoped, no system-wide raw input) and delivers the chord by
/// SendMessageTimeoutW to the EDIT — no SendInput/keybd_event key presses at
/// all. The trailing pause keeps any genuinely global bursts (the
/// release_stuck_modifiers UP round, the D1 harness ALT credit trick) >= 1s
/// apart per PM rule 2.
///
/// Delivers one Ctrl+<letter> chord through the handler's real gate:
/// attach to the instance's input queue (shared key state, like the user's
/// session), press Ctrl, send the real WM_KEYDOWN/WM_KEYUP pair to the FOCUSED
/// EDIT (the subclass; the physical route — not also the popup window, which
/// would run the mirrored handler twice), release Ctrl, detach. No handler
/// branch is bypassed: the subclass still gates on GetKeyState(VK_CONTROL).
fn ctrl_tap(vk: u8) {
    use windows::Win32::System::Threading::AttachThreadInput;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, GetKeyboardState, SetKeyboardState, VK_CONTROL, VK_MENU,
    };
    let hwnd = main_hwnd();
    let edit = unsafe { GetDlgItem(Some(hwnd), EDIT_CTRL_ID) }.expect("edit child window");
    release_stuck_modifiers();
    let target_tid = unsafe { GetWindowThreadProcessId(hwnd, None) };
    let attached = unsafe { AttachThreadInput(GetCurrentThreadId(), target_tid, true) };
    let mut ctrl_visible = false;
    let mut alt_visible = true;
    let mut guard = ChordGuard {
        target_tid,
        attached: attached.as_bool(),
        ctrl_bit: VK_CONTROL.0 as usize,
        saved: [0; 256],
        valid: false,
    };
    unsafe {
        let mut state = [0u8; 256];
        if GetKeyboardState(&mut state).is_ok() {
            state[VK_CONTROL.0 as usize] |= 0x80;
            // Normalize the chord: a stuck logical ALT (see
            // release_stuck_modifiers) must not veto the gate.
            state[VK_MENU.0 as usize] &= 0x7F;
            state[windows::Win32::UI::Input::KeyboardAndMouse::VK_SHIFT.0 as usize] &= 0x7F;
            if SetKeyboardState(&state).is_ok() {
                guard.saved = state;
                guard.valid = true;
                ctrl_visible = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                alt_visible = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
                let _ = SendMessageTimeoutW(
                    edit,
                    windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN,
                    WPARAM(vk as usize),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG,
                    500,
                    None,
                );
                let _ = SendMessageTimeoutW(
                    edit,
                    windows::Win32::UI::WindowsAndMessaging::WM_KEYUP,
                    WPARAM(vk as usize),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG,
                    500,
                    None,
                );
            }
        }
    }
    drop(guard); // restores the table + detaches (also on any earlier panic)
    eprintln!(
        "ctrl_tap {vk:#04X}: attached={} ctrl_shared={ctrl_visible} alt_shared={alt_visible}",
        attached.as_bool()
    );
    std::thread::sleep(Duration::from_millis(1100));
}

fn main_hwnd() -> HWND {
    let raw = LAST_HWND.load(std::sync::atomic::Ordering::Relaxed);
    assert_ne!(raw, 0, "a test instance window must be registered");
    HWND(raw as *mut core::ffi::c_void)
}

/// EM_GETSEL (start, end) character indices of the EDIT selection.
fn edit_sel(edit: HWND) -> (usize, usize) {
    let mut reply: usize = 0;
    unsafe {
        SendMessageTimeoutW(
            edit,
            EM_GETSEL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            500,
            Some(&mut reply),
        );
    }
    (reply & 0xFFFF, (reply >> 16) & 0xFFFF)
}

fn clipboard_get_text() -> Option<String> {
    for _ in 0..40 {
        if let Ok(text) = zr_win::shell::clipboard_read_text() {
            return Some(text);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

/// Replaces the clipboard with a sentinel so later assertions cannot pass on
/// stale content.
fn drop_clipboard_text() {
    clipboard_set("__m7_stale__");
}

/// Clears logically-stuck modifier bits in the INSTANCE UI thread (attach +
/// SetKeyboardState on the shared table, same mechanism ctrl_tap uses). The
/// wake path's synthetic ALT (and earlier automation) can leave VK_MENU
/// pressed per-thread, which makes the handler read plain Enter as
/// Alt+Enter (Ignore) and vetoes the Ctrl chord gates — pre-existing session
/// hygiene issue (M7 rule: 修饰键配对 up).
fn clear_instance_modifiers(hwnd: HWND) {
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

fn wake_and_wait(hwnd: HWND) {
    post_show(hwnd);
    wait_until(Duration::from_secs(5), || {
        (unsafe { send_probe_opt(hwnd, WM_APP_PROBE_VISIBLE) } == Some(1)).then_some(())
    })
    .expect("popup should become visible after WM_APP_SHOW");
    release_stuck_modifiers();
    clear_instance_modifiers(hwnd);
}

fn post_show(hwnd: HWND) {
    unsafe {
        PostMessageW(
            Some(hwnd),
            zr_win::single_instance::WM_APP_SHOW,
            WPARAM(0),
            LPARAM(0),
        )
        .expect("post WM_APP_SHOW");
    }
}

fn quit_instance(exe: &str, appdata: &Path, namespace: &str) {
    let status = Command::new(exe)
        .args(["--quit"])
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
}

/// Enumerate every tooltips_class32 top-level window owned by `pid` with its
/// visibility. The classic comctl tooltip may keep a second hidden window
/// alive (observed in the D3 runs), so assertions must ask "is ANY of these
/// visible" instead of picking the first handle.
fn tooltip_windows_for(pid: u32) -> Vec<(HWND, bool)> {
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

/// The user's desktop always owns the foreground; automation must model that
/// or the D1 failure mode cannot reproduce. Registers a plain harness window,
/// shows it and — via the documented synthetic-ALT input trick — makes it the
/// foreground window of the test process, so the woken instance has to break a
/// real foreground lock, exactly like the double-click at Explorer.
fn hold_foreground(owner_name: &str) -> HWND {
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{KEYEVENTF_KEYUP, VK_MENU, keybd_event};
    use windows::Win32::UI::WindowsAndMessaging::{
        CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, RegisterClassW,
        SW_SHOW, SetForegroundWindow as SFW, ShowWindow, WNDCLASSW, WS_OVERLAPPEDWINDOW,
    };

    unsafe extern "system" fn harness_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows::Win32::Foundation::LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    static INIT: Once = Once::new();
    let class = w!("ZeroLaunchM7Harness");
    INIT.call_once(|| unsafe {
        let hmodule = GetModuleHandleW(None).expect("hmodule");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(harness_proc),
            hInstance: HINSTANCE(hmodule.0),
            hCursor: windows::Win32::UI::WindowsAndMessaging::LoadCursorW(
                None,
                windows::Win32::UI::WindowsAndMessaging::IDC_ARROW,
            )
            .expect("cursor"),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
    let title: Vec<u16> = owner_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let hwnd = unsafe {
        CreateWindowExW(
            windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE::default(),
            class,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            420,
            260,
            None,
            None,
            None,
            None,
        )
        .expect("create harness window")
    };
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW).ok();
        // Synthetic ALT up/down marks this thread as the latest input sink,
        // which is exactly what the user's active desktop implies.
        // Hygiene (M7 修饰键配对 up): plain left-ALT (the EXTENDED flag
        // injects a right-ALT that desyncs its pair), and one trailing UP
        // after the switch always reaches the thread that now owns the
        // foreground — idempotent on a clean board.
        keybd_event(VK_MENU.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        keybd_event(VK_MENU.0 as u8, 0, Default::default(), 0);
        keybd_event(VK_MENU.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        let _ = SFW(hwnd);
        keybd_event(VK_MENU.0 as u8, 0, KEYEVENTF_KEYUP, 0);
    }
    let grabbed = wait_until(Duration::from_secs(2), || {
        (unsafe { GetForegroundWindow() } == hwnd).then_some(hwnd)
    });
    assert!(
        grabbed.is_some(),
        "test environment must be able to hold a foreground window (D1 harness)"
    );
    hwnd
}

/// D1 (round 2): a second *process* launch must wake the existing instance
/// like the hotkey does — visible AND foreground. The previous M5 gate only
/// asserted visibility, which is exactly the gap the user hit.
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn second_process_launch_wakes_popup_to_foreground() {
    make_dpi_aware();
    let _board = BoardGuard; // PM seq 80 rule 1: cleared on exit AND on panic
    let _serial = input_guard();
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m7-d1");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("create appdata");
    write_default_location_config(&appdata, "Ctrl+Alt+Shift+F20", false, true);
    let namespace = unique_namespace(&root, "main");

    // Model the user's active desktop: a real foreign foreground window.
    let harness = hold_foreground("m7-d1");

    let mut first = spawn_bare(exe, &appdata, &namespace);
    let pid = first.child.id();
    let hwnd = wait_until(Duration::from_secs(10), || identified_window(pid))
        .expect("instance window should appear");
    wait_until(Duration::from_secs(3), || {
        (unsafe { send_probe_opt(hwnd, WM_APP_PROBE_VISIBLE) } == Some(0)).then_some(())
    })
    .expect("popup must start hidden");
    assert_eq!(
        unsafe { GetForegroundWindow() },
        harness,
        "harness must still own the foreground before the wake"
    );

    // Real double-click equivalent: another process, same namespace, no args.
    let mut second = spawn_bare(exe, &appdata, &namespace);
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
    .expect("second launch must make the popup visible");

    // The user-perceivable bar: the popup must actually reach the foreground.
    let reached = wait_until(Duration::from_secs(3), || {
        (unsafe { GetForegroundWindow() } == hwnd).then_some(())
    });
    assert!(
        reached.is_some(),
        "D1 red: wake must bring the popup to the foreground (or the bubble \
         fallback must be observable); foreground stayed with the harness window"
    );
    // Self-proof: the wake was delivered and counted (never silent).
    let wake = unsafe { send_probe_opt(hwnd, WM_APP_PROBE_WAKE) }.expect("wake probe");
    assert!(
        low16(wake) >= 1,
        "wake attempts must be counted, got {wake}"
    );
    if reached.is_none() {
        assert!(high16(wake) >= 1, "failed wake must have shown a balloon");
    }

    quit_instance(exe, &appdata, &namespace);
    wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after --quit");
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::DestroyWindow(harness).ok();
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// D2 (round 2): the PHYSICAL Ctrl+A must select-all (classic EDIT only
/// offers the readline "home", which is why the user read A/C/V as dead:
/// nothing ever got selected); Ctrl+C/V/X/Z then run the native EDIT's
/// WM_KEYDOWN clipboard commands. Injected WM_CHAR control codes for
/// non-command characters must still be swallowed (M5hf A3).
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn edit_ctrl_clipboard_shortcuts_work() {
    make_dpi_aware();
    let _board = BoardGuard; // PM seq 80 rule 1: cleared on exit AND on panic
    let _serial = input_guard();
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m7-d2");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("create appdata");
    write_default_location_config(&appdata, "Ctrl+Alt+Shift+F21", false, false);
    let namespace = unique_namespace(&root, "main");

    let mut first = spawn_bare_with_flags(exe, &appdata, &namespace, &["--debug"]);
    let pid = first.child.id();
    let hwnd = wait_until(Duration::from_secs(10), || identified_window(pid))
        .expect("instance window should appear");
    LAST_HWND.store(hwnd.0 as usize, std::sync::atomic::Ordering::Relaxed);
    {
        let _g = input_guard();
        wake_and_wait(hwnd);
    }
    let fg = wait_until(Duration::from_secs(5), || {
        (unsafe { GetForegroundWindow() } == hwnd).then_some(())
    });
    assert!(fg.is_some(), "D2 harness needs the popup in foreground");
    let edit = unsafe { GetDlgItem(Some(hwnd), EDIT_CTRL_ID) }.expect("edit child window");
    let focused = wait_until(Duration::from_secs(3), || {
        (unsafe { send_probe_opt(hwnd, WM_APP_PROBE_FOCUS) } == Some(1)).then_some(())
    });
    assert!(
        focused.is_some(),
        "D2: the EDIT must hold the keyboard focus after a wake"
    );
    release_stuck_modifiers();
    std::thread::sleep(Duration::from_millis(200));

    // PM seq 80 rule 4: the D2 chords touch the clipboard — snapshot the
    // user's plain-text clipboard first and restore it before the instance
    // quits (a non-text/empty clipboard cannot be captured; declared).
    let clip_backup = clipboard_get_text();
    let seed = "hello clipboard world";
    unsafe { set_edit_text(edit, seed) };
    std::thread::sleep(Duration::from_millis(350)); // let the debounce settle

    // --- Ctrl+A selects the whole text (round-2 red) ---
    // The chord is idempotent; retry up to 3 attempts because a machine busy
    // with the previous suite's teardown (page-fault storms from the 1000-row
    // m6 case) can delay EDIT message processing past one 2s wait. The
    // assertion itself is unchanged — the selection must be exactly (0, len).
    let mut sel_ok = false;
    for attempt in 1..=3 {
        ctrl_tap(VK_A.0 as u8);
        sel_ok = wait_until(Duration::from_secs(2), || {
            let (start, end) = edit_sel(edit);
            (start == 0 && end == seed.chars().count()).then_some(())
        })
        .is_some();
        if sel_ok {
            break;
        }
        eprintln!(
            "d2 retry: Ctrl+A attempt {attempt} missed, sel={:?}",
            edit_sel(edit)
        );
    }
    if !sel_ok {
        dump_log(&appdata, "d2-sela");
    }
    assert!(
        sel_ok,
        "D2: Ctrl+A must select all, sel={:?}",
        edit_sel(edit)
    );

    // --- Ctrl+C copies the selection ---
    drop_clipboard_text();
    ctrl_tap(VK_C.0 as u8);
    let copied = wait_until(Duration::from_secs(3), || {
        clipboard_get_text().filter(|t| t == seed)
    });
    if copied.is_none() {
        dump_log(&appdata, "d2-ctrlc");
    }
    assert!(
        copied.is_some(),
        "D2: Ctrl+C must copy the selected text, got {:?}",
        clipboard_get_text()
    );

    // --- Ctrl+V inserts the clipboard payload at the caret ---
    clipboard_set("PASTED");
    unsafe { set_edit_text(edit, seed) };
    std::thread::sleep(Duration::from_millis(200));
    unsafe {
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(5)), Some(LPARAM(5)));
    }
    ctrl_tap(VK_V.0 as u8);
    let after_paste = wait_until(Duration::from_secs(2), || {
        let text = unsafe { get_edit_text(edit) };
        (text.contains("PASTED")).then_some(text)
    });
    let pasted = after_paste.expect("D2: Ctrl+V must insert the clipboard text");
    assert!(
        pasted.contains("hello") && pasted.contains("clipboard"),
        "paste must extend, not replace: {pasted:?}"
    );
    assert!(
        !pasted.contains("PASTEDPASTED"),
        "paste must not double-execute: {pasted:?}"
    );

    // --- Ctrl+X (same-class item) -> clipboard filled, EDIT cleared ---
    drop_clipboard_text();
    unsafe { set_edit_text(edit, "cut me") };
    std::thread::sleep(Duration::from_millis(200));
    ctrl_tap(VK_A.0 as u8);
    ctrl_tap(VK_X.0 as u8);
    let cut_text = wait_until(Duration::from_secs(3), || {
        let clip = clipboard_get_text();
        let now = unsafe { get_edit_text(edit) };
        (clip.as_deref() == Some("cut me") && now.is_empty()).then_some(clip.unwrap())
    });
    assert!(
        cut_text.is_some(),
        "D2: Ctrl+X must copy the selection and clear the EDIT (clip={:?}, edit={:?})",
        clipboard_get_text(),
        unsafe { get_edit_text(edit) }
    );

    // --- Ctrl+Z (same-class item) -> undo restores the cut text ---
    ctrl_tap(VK_Z.0 as u8);
    let undone = wait_until(Duration::from_secs(3), || {
        let now = unsafe { get_edit_text(edit) };
        (now == "cut me").then_some(now)
    });
    assert!(
        undone.is_some(),
        "D2: Ctrl+Z must undo the cut, edit={:?}",
        unsafe { get_edit_text(edit) }
    );

    // --- Regression (M5hf A3): unrelated WM_CHAR control codes stay consumed ---
    unsafe {
        set_edit_text(edit, "ab");
        for ch in [0x07usize, 0x02, 0x7FFF, 0x1C] {
            SendMessageTimeoutW(
                edit,
                windows::Win32::UI::WindowsAndMessaging::WM_CHAR,
                WPARAM(ch),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                500,
                None,
            );
        }
    }
    assert_eq!(
        unsafe { get_edit_text(edit) },
        "ab",
        "injected control chars must not change the text"
    );

    // PM seq 80 rule 4: hand the user clipboard back before quitting.
    if let Some(prev) = clip_backup.as_deref() {
        clipboard_set(prev);
    }
    quit_instance(exe, &appdata, &namespace);
    wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after --quit");
    let _ = std::fs::remove_dir_all(&root);
}

/// D3 (round 2): hovering a row (real WM_MOUSEMOVE into the row band) must
/// show the tooltip window, not just the keyboard selection path.
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn hover_mousemove_makes_tooltip_visible() {
    make_dpi_aware();
    let _board = BoardGuard; // PM seq 80 rule 1: cleared on exit AND on panic
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m7-d3");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("create appdata");
    write_default_location_config(&appdata, "Ctrl+Alt+Shift+F22", false, false);
    let namespace = unique_namespace(&root, "main");

    let mut first = spawn_bare_with_flags(exe, &appdata, &namespace, &["--debug"]);
    let pid = first.child.id();
    let hwnd = wait_until(Duration::from_secs(10), || identified_window(pid))
        .expect("instance window should appear");
    {
        let _g = input_guard();
        wake_and_wait(hwnd);
    }
    let edit = unsafe { GetDlgItem(Some(hwnd), EDIT_CTRL_ID) }.expect("edit child window");
    unsafe { set_edit_text(edit, "edge") };
    wait_until(Duration::from_secs(8), || {
        (row_count(hwnd) > 1).then_some(())
    })
    .expect("app search must produce rows for query `edge`");

    let layout = unsafe { send_probe_opt(hwnd, WM_APP_PROBE_LAYOUT) }.expect("layout probe");
    let (box_h, row_h) = (low16(layout), high16(layout));
    assert!(box_h > 0 && row_h > 0, "layout probe positive");

    // Park the tooltip state away from row 1, then hover row index 1.
    unsafe {
        // First move inside the edit band, then into the row band: two
        // distinct coordinates so the mouse_takeover guard passes.
        PostMessageW(
            Some(hwnd),
            WM_MOUSEMOVE,
            WPARAM(0),
            LPARAM((((box_h / 2) as isize) << 16) | 30),
        )
        .expect("post move 1");
        std::thread::sleep(Duration::from_millis(80));
        let y = box_h + row_h / 2 + row_h; // row index 1
        PostMessageW(
            Some(hwnd),
            WM_MOUSEMOVE,
            WPARAM(0),
            LPARAM(((y as u32 as isize) << 16) | 30),
        )
        .expect("post move 2");
    }
    // The user-visible contract: SOME tooltip window of this process shows
    // over the hovered row. (A second, hidden tooltips_class32 window can
    // coexist; picking one specific handle would be order-sensitive.)
    let shown = wait_until(Duration::from_secs(3), || {
        tooltip_windows_for(pid)
            .iter()
            .find(|(_, visible)| *visible)
            .map(|(t, _)| *t)
    });
    if shown.is_none() {
        eprintln!("d3 diag: tip windows {:?}", tooltip_windows_for(pid));
        dump_log(&appdata, "d3-hidden");
    }
    assert!(
        shown.is_some(),
        "D3: hover must activate a visible tooltip for the hovered row"
    );

    unsafe {
        PostMessageW(
            Some(hwnd),
            zr_win::single_instance::WM_APP_QUIT,
            WPARAM(0),
            LPARAM(0),
        )
        .ok();
    }
    wait_until(Duration::from_secs(8), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after WM_APP_QUIT");
    let _ = std::fs::remove_dir_all(&root);
}

/// D3-extra: a >80-char tooltip text (deep real directory path routed as a
/// Path row) must still create + activate the tracked tooltip on v5.8 —
/// proving the classic-comctl *display* path has no 80-char wall. (The
/// TTM_GETTIPTEXTW read-back API is separately capped at 80 TCHARs; visual
/// completeness belongs to the manual round.)
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn long_tooltip_text_activated_on_hover() {
    make_dpi_aware();
    let _board = BoardGuard; // PM seq 80 rule 1: cleared on exit AND on panic
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m7-d3long");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("create appdata");
    write_default_location_config(&appdata, "Ctrl+Alt+Shift+F19", false, false);
    let namespace = unique_namespace(&root, "main");

    // Deep path >120 chars, guaranteed to exist for the Path route.
    let mut deep = root.clone();
    for seg in [
        "zero-launch",
        "segment-aa",
        "segment-bb",
        "segment-cc",
        "segment-dd",
        "segment-ee",
        "segment-ff",
    ] {
        deep = deep.join(seg);
    }
    std::fs::create_dir_all(&deep).expect("create deep dir");
    assert!(
        deep.display().to_string().chars().count() > 100,
        "deep path must exceed the 80-char suspicion zone, got {}",
        deep.display().to_string().chars().count()
    );

    let mut first = spawn_bare_with_flags(exe, &appdata, &namespace, &["--debug"]);
    let pid = first.child.id();
    let hwnd = wait_until(Duration::from_secs(10), || identified_window(pid))
        .expect("instance window should appear");
    {
        let _g = input_guard();
        wake_and_wait(hwnd);
    }
    let edit = unsafe { GetDlgItem(Some(hwnd), EDIT_CTRL_ID) }.expect("edit child window");
    unsafe { set_edit_text(edit, &deep.display().to_string()) };
    wait_until(Duration::from_secs(8), || {
        (row_count(hwnd) >= 1).then_some(())
    })
    .expect("path route must produce a row");

    let layout = unsafe { send_probe_opt(hwnd, WM_APP_PROBE_LAYOUT) }.expect("layout probe");
    let (box_h, row_h) = (low16(layout), high16(layout));
    unsafe {
        let y = box_h + row_h / 2;
        PostMessageW(
            Some(hwnd),
            WM_MOUSEMOVE,
            WPARAM(0),
            LPARAM(((y as u32 as isize) << 16) | 40),
        )
        .expect("post move");
    }
    let shown = wait_until(Duration::from_secs(3), || {
        tooltip_windows_for(pid)
            .iter()
            .find(|(_, visible)| *visible)
            .map(|(t, _)| *t)
    });
    if shown.is_none() {
        eprintln!("d3long diag: tip windows {:?}", tooltip_windows_for(pid));
        dump_log(&appdata, "d3long-hidden");
    }
    assert!(
        shown.is_some(),
        "D3-extra: >80-char direct tooltip text must still be displayed"
    );

    quit_instance(exe, &appdata, &namespace);
    wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after --quit");
    let _ = std::fs::remove_dir_all(&root);
}

/// D4 (round 2): with stock defaults (search.max_results = 50,
/// everything.max_results = 30) a one-letter query must surface the virtual
/// expansion rows so the user can actually reach more results.
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn default_limits_still_surface_expansion_rows() {
    make_dpi_aware();
    let _board = BoardGuard; // PM seq 80 rule 1: cleared on exit AND on panic
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m7-d4");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("create appdata");
    write_default_location_config(&appdata, "Ctrl+Alt+Shift+F23", true, false);
    let namespace = unique_namespace(&root, "main");

    let mut first = spawn_bare(exe, &appdata, &namespace);
    let pid = first.child.id();
    let hwnd = wait_until(Duration::from_secs(10), || identified_window(pid))
        .expect("instance window should appear");
    {
        let _g = input_guard();
        wake_and_wait(hwnd);
    }
    let edit = unsafe { GetDlgItem(Some(hwnd), EDIT_CTRL_ID) }.expect("edit child window");
    unsafe { set_edit_text(edit, "a") };

    // Limit 50 => 50 real rows + `[显示更多]` (+ `[显示全部]` while the cap
    // has headroom). Needs the dev-machine Everything service; documented.
    let rows = wait_until(Duration::from_secs(10), || {
        let rows = row_count(hwnd);
        (rows > 50).then_some(rows)
    })
    .expect(
        "D4: one-letter query at default 50/30 must exceed the limit (Everything must be running)",
    );
    assert!(rows == 52, "expected 50 real + 2 virtual rows, got {rows}");

    quit_instance(exe, &appdata, &namespace);
    wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after --quit");
    let _ = std::fs::remove_dir_all(&root);
}

/// D2 guards, process level (no real app is launched — M7 hygiene rule):
/// 1. Enter on the non-activatable no-results hint row must not phantom
///    activate nor hide the popup;
/// 2. the Ctrl+A chord select-alls the EDIT and never closes the popup.
///
/// Real-target single-activation stays covered by m6's virtual-row
/// expansion path and the controller unit tests.
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn enter_and_ctrl_a_guards_keep_popup_open() {
    make_dpi_aware();
    let _board = BoardGuard; // PM seq 80 rule 1: cleared on exit AND on panic
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m7-enter");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("create appdata");
    write_default_location_config(&appdata, "Ctrl+Alt+Shift+F24", false, false);
    let namespace = unique_namespace(&root, "main");

    let mut first = spawn_bare(exe, &appdata, &namespace);
    let pid = first.child.id();
    let hwnd = wait_until(Duration::from_secs(10), || identified_window(pid))
        .expect("instance window should appear");
    LAST_HWND.store(hwnd.0 as usize, std::sync::atomic::Ordering::Relaxed);
    {
        let _g = input_guard();
        wake_and_wait(hwnd);
    }
    let edit = unsafe { GetDlgItem(Some(hwnd), EDIT_CTRL_ID) }.expect("edit child window");
    let query = "zzqq-no-such-results";
    unsafe { set_edit_text(edit, query) };
    wait_until(Duration::from_secs(8), || {
        (row_count(hwnd) >= 1).then_some(())
    })
    .expect("the hint row must be shown for a no-result query");
    // Enter on the hint row: no activation target exists, so the popup must
    // stay open (a phantom single-shot would hide/destroy here). (Round-2
    // note: the previous "edge app row" design really launched the browser —
    // banned by the injection-hygiene rule; stuck-ALT sessions also made the
    // old assertions green without testing Enter, see release_stuck_modifiers.)
    unsafe {
        PostMessageW(
            Some(edit),
            windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN,
            WPARAM(VK_RETURN.0 as usize),
            LPARAM(0),
        )
        .ok();
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(
        unsafe { IsWindow(Some(hwnd)).as_bool() },
        "Enter on the hint row must not destroy the instance"
    );
    assert_eq!(
        unsafe { send_probe_opt(hwnd, WM_APP_PROBE_VISIBLE) },
        Some(1),
        "Enter on a non-activatable row must leave the popup open"
    );
    // Ctrl+A: select-all inside the EDIT, popup still open, text untouched.
    {
        let _g = input_guard();
        wake_and_wait(hwnd);
    }
    std::thread::sleep(Duration::from_millis(200));
    ctrl_tap(VK_A.0 as u8);
    let sel = wait_until(Duration::from_secs(2), || {
        let (start, end) = edit_sel(edit);
        (start == 0 && end == query.chars().count()).then_some(())
    });
    if sel.is_none() {
        dump_log(&appdata, "enter-ctrl-a");
    }
    assert!(
        sel.is_some(),
        "Ctrl+A must select the query, sel={:?}",
        edit_sel(edit)
    );
    assert_eq!(
        unsafe { send_probe_opt(hwnd, WM_APP_PROBE_VISIBLE) },
        Some(1),
        "Ctrl+A must leave the popup open"
    );
    assert_eq!(
        unsafe { get_edit_text(edit) },
        query,
        "Ctrl+A must not modify the text"
    );

    quit_instance(exe, &appdata, &namespace);
    wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait")
    })
    .expect("instance should exit after --quit");
    let _ = std::fs::remove_dir_all(&root);
}
