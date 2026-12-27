//! M24a / M24a-fix Settings window — gated interaction + measurement cases.
//!
//! 结构闸口径升级（PM seq 147，earlier-round A1 全死后本批声明静默窗口）：
//! 交互用例不再 compile-only —— 全部 `--ignored` 真实执行并交输出。
//! 批量运行：
//! `cargo test --release -p zr-app --test settings_ui_cases -- --ignored
//! --test-threads=1`（内存用例自带 settle 门，放最后）。
//!
//! Round-21 reds this file now pins:
//! * A1 — every stateful control is BS_OWNERDRAW; clicks are REAL
//!   WM_LBUTTONDOWN/UP posts (the checkbox path that was dead), the UI-side
//!   flip is proven through `WM_APP_PROBE_CHECKS` (owner-draw boxes carry no
//!   native BST state) and the disk write through the config file.
//! * A2 — `m24afix_settings_layout_contains_every_control_on_machine`
//!   checks every child rect against the live client rect on THIS machine
//!   (the user panel runs 150% DPI — exactly the geometry that cut the
//!   history title and hid the reset button).
//! * A5 — the settings window is a PLAIN TOP-LEVEL (GWLP_HWNDPARENT == 0)
//!   and stays behind the main popup when the popup is summoned.
//!
//! 隔离：唯一 namespace + 临时 APPDATA（autostart=false、不写用户 Run 键）
//! + 独占热键段 F20；识别主窗走 `WM_APP_IDENTIFY`；绝不触碰用户实例。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    AttachThreadInput, GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentThreadId, GetGuiResources,
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, IsWindowEnabled, KEYEVENTF_KEYUP, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    RegisterHotKey, UnregisterHotKey, VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F20, VK_F21,
    VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP, keybd_event,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, ES_AUTOHSCROLL, FindWindowExW, GUITHREADINFO, GWL_EXSTYLE, GWL_STYLE,
    GWLP_HWNDPARENT, GWLP_ID, GetClientRect, GetForegroundWindow, GetGUIThreadInfo,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindow,
    IsWindowVisible, PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SetForegroundWindow,
    WM_ACTIVATE, WM_APP, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU, WM_KEYDOWN, WM_KEYUP,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_PASTE, WS_BORDER, WS_EX_APPWINDOW, WS_EX_TOPMOST,
};
use windows::core::PCWSTR;
use windows::core::w;

/// WM_LBUTTONDOWN wParam key state flag (windows 0.62 exports MK_* elsewhere).
const MK_LBUTTON: usize = 0x0001;
use zr_win::single_instance::{
    INSTANCE_NS_ENV, WM_APP_IDENTIFY, WM_APP_IDENTIFY_REPLY, WM_APP_SHOW,
};
use zr_win::tray::CMD_SETTINGS;
use zr_win::window::{WINDOW_CLASS_NAME, WM_APP_PROBE_ICONS, WM_APP_PROBE_VISIBLE};

const SETTINGS_CLASS: PCWSTR = w!("ZeroLaunchSettings");
/// Mirror of the private menu class (choice buttons open a real #32768 menu).
const MENU_CLASS: PCWSTR = w!("#32768");
/// Win32 common dialog class — the M24b-fix folder browser
/// (SHBrowseForFolderW + BIF_NEWDIALOGSTYLE) is a #32770 owned by the app.
const DIALOG_CLASS: PCWSTR = w!("#32770");
/// Mirror of the private `EDIT_CMD_*` id space (105 = settings entry).
#[allow(dead_code)]
const EDIT_CMD_SETTINGS: usize = 105;

// Control ids (source-gated stable in settings.rs; mirrored for the probes).
const ID_COMBO_LANG: usize = 21;
const ID_CHK_HIDE_FOCUS: usize = 26;
/// Mirror of the private `ID_EDIT_EDITOR` (settings.rs keeps the ids).
const ID_EDIT_EDITOR: usize = 29;
const ID_EDIT_DEBOUNCE: usize = 37;
/// Bit index of `ID_CHK_HIDE_FOCUS` inside `CHECK_IDS` (WM_APP_PROBE_CHECKS).
const HIDE_BIT: u32 = 2;
// M24b mirrors (settings.rs keeps the private ids; the gates pin them).
// M24c: the slider (53) and show_icons (65) mirrors retired with the controls.
const ID_EDIT_HOTKEY: usize = 67;
// M25: the hotkey capture button (rows flush through it now).
const ID_BTN_HOTKEY_CAPTURE: usize = 96;
const ID_EDIT_SHELL_EXE: usize = 76;
const ID_EDIT_SHELL_ARGS: usize = 79;
const ID_COMBO_PRESET: usize = 81;
const ID_EDIT_WDIR: usize = 73;
const ID_BTN_BROWSE_DIR: usize = 74;
const ID_STATUS: usize = 50;
// M24c/C1+C2: the four level selectors (write domain IS the level set).
const ID_COMBO_WIDTH: usize = 86;
const ID_COMBO_TOP: usize = 87;
const ID_COMBO_TOTAL: usize = 88;
const ID_COMBO_FONT: usize = 89;
const ID_BTN_BROWSE_EXE: usize = 77;
/// EN_KILLFOCUS (the WM_COMMAND hiword every commit path rides).
const EN_KILLFOCUS_CODE: usize = 0x0200;
/// Every visible control the layout containment case must find in-window
/// (M24b grew the dialog to a two-column ledger; M24d re-cut it into a
/// four-page tab ledger). M24d note: ids 10/11/52/68 (the duplicate group
/// titles the tab bar replaces) retired — reserved, never reused; the tab
/// buttons 90-93 and the 「语言」 row label 94 joined; page membership means
/// half the list is HIDDEN at any moment — containment must still hold for
/// every one of them (the window is sized once for all four pages).
/// M24b-fix item 4 retired id 82; M24c/C1-C3 retired ids 53-61, 63 and 65
/// (sliders, percent labels, box/row/font edits, show_icons check) and grew
/// the ledger with 86-89. M24f/P4 added 95 (ID_LBL_PINYIN); M24g/Q4 added the
/// eight check-row labels 41 + 43-49 (同模 coverage).
const ALL_CONTROL_IDS: [usize; 58] = [
    // M25: +96 (the hotkey capture button).
    12, 13, 21, 23, 24, 25, 26, 27, 29, 30, 31, 33, 35, 37, 38, 40, 41, 42, 43, 44, 45, 46, 47, 48,
    49, 50, 51, 62, 64, 66, 67, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 83, 84, 85, 86,
    87, 88, 89, 90, 91, 92, 93, 94, 95, 96,
];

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

/// Fixture keeps the file style the owner uses by hand: a comment header,
/// an inline comment, and a custom unknown key — all must survive writes.
fn write_settings_config(appdata: &Path, hotkey: &str) -> PathBuf {
    let dir = appdata.join("ZeroLaunch");
    std::fs::create_dir_all(&dir).expect("create appdata/ZeroLaunch");
    let path = dir.join("config.toml");
    std::fs::write(
        &path,
        format!(
            "# owner comment header\r\n[general]\r\nautostart = false\r\nhide_on_focus_loss = true # keep me\r\nmy_custom_key = 7\r\n\r\n[hotkey]\r\nbinding = \"{hotkey}\"\r\n"
        ),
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

fn find_settings_windows(pid: u32) -> Vec<HWND> {
    let mut found = Vec::new();
    let mut after: Option<HWND> = None;
    for _ in 0..256 {
        let hwnd = match unsafe { FindWindowExW(None, after, SETTINGS_CLASS, PCWSTR::null()) } {
            Ok(hwnd) if !hwnd.0.is_null() => hwnd,
            _ => break,
        };
        let mut window_pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut window_pid));
        }
        if window_pid == pid {
            found.push(hwnd);
        }
        after = Some(hwnd);
    }
    found
}

fn find_menus(pid: u32) -> Vec<HWND> {
    let mut found = Vec::new();
    let mut after: Option<HWND> = None;
    for _ in 0..256 {
        let hwnd = match unsafe { FindWindowExW(None, after, MENU_CLASS, PCWSTR::null()) } {
            Ok(hwnd) if !hwnd.0.is_null() => hwnd,
            _ => break,
        };
        let mut window_pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut window_pid));
        }
        if window_pid == pid {
            found.push(hwnd);
        }
        after = Some(hwnd);
    }
    found
}

/// M24b-fix item 3: same enumeration, but for #32770 common dialogs.
fn find_dialogs(pid: u32) -> Vec<HWND> {
    let mut found = Vec::new();
    let mut after: Option<HWND> = None;
    for _ in 0..256 {
        let hwnd = match unsafe { FindWindowExW(None, after, DIALOG_CLASS, PCWSTR::null()) } {
            Ok(hwnd) if !hwnd.0.is_null() => hwnd,
            _ => break,
        };
        let mut window_pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut window_pid));
        }
        if window_pid == pid {
            found.push(hwnd);
        }
        after = Some(hwnd);
    }
    found
}

fn child_by_id(parent: HWND, id: usize) -> Option<HWND> {
    let mut after: Option<HWND> = None;
    for _ in 0..256 {
        let hwnd =
            match unsafe { FindWindowExW(Some(parent), after, PCWSTR::null(), PCWSTR::null()) } {
                Ok(hwnd) if !hwnd.0.is_null() => hwnd,
                _ => break,
            };
        if unsafe { GetWindowLongPtrW(hwnd, GWLP_ID) } as usize == id {
            return Some(hwnd);
        }
        after = Some(hwnd);
    }
    None
}

fn alive(hwnd: HWND) -> bool {
    unsafe { IsWindow(Some(hwnd)).as_bool() }
}

fn wait_until(timeout: Duration, mut probe: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if probe() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn post_wm_command(to: HWND, id: usize, code: usize) {
    unsafe {
        let _ = PostMessageW(Some(to), WM_COMMAND, WPARAM(id | (code << 16)), LPARAM(0));
    }
}

fn post_key(to: HWND, msg: u32, vk: u32) {
    unsafe {
        let _ = PostMessageW(Some(to), msg, WPARAM(vk as usize), LPARAM(0));
    }
}

/// Real mouse-message click into the centre of a child control (round-21 A1:
/// the dead-checkbox path — the message funnel that was broken, NOT BM_CLICK
/// which would have bypassed it).
fn click_button(btn: HWND) {
    unsafe {
        let mut rc = RECT::default();
        let _ = GetWindowRect(btn, &mut rc);
        let x = (rc.right - rc.left) / 2;
        let y = (rc.bottom - rc.top) / 2;
        let lparam = LPARAM(((y as isize) << 16) | (x as isize & 0xFFFF));
        let _ = PostMessageW(Some(btn), WM_LBUTTONDOWN, WPARAM(MK_LBUTTON), lparam);
        let _ = PostMessageW(Some(btn), WM_LBUTTONUP, WPARAM(0), lparam);
    }
}

fn send_probe(hwnd: HWND, msg: u32, ms: u32) -> Option<usize> {
    let mut reply: usize = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            msg,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            ms,
            Some(&mut reply),
        )
    };
    if ok.0 != 0 { Some(reply) } else { None }
}

/// Owner-draw checkbox states (bit `i` = CHECK_IDS[i]); None when the
/// settings thread is busy (modal menu tracking) or the state is gone.
fn probe_checks(settings: HWND) -> Option<u32> {
    send_probe(settings, zr_win::settings::WM_APP_PROBE_CHECKS, 1000).map(|reply| reply as u32)
}

/// M24d 改锦不改义 helper: activates settings tab `tab` (0=常规 1=外观
/// 2=命令行 3=搜索) through the real WM_COMMAND/BN_CLICKED funnel and waits
/// until the probe adopts it AND `watch_id` (a control of that page) is
/// visible. Silent-window convention: the switch really runs.
fn switch_tab_to(settings: HWND, tab: usize, watch_id: usize) {
    post_wm_command(settings, 90 + tab, 0);
    let ok = wait_until(Duration::from_secs(5), || {
        send_probe(settings, WM_APP_PROBE_TAB, 2000) == Some(tab)
            && child_by_id(settings, watch_id)
                .map(|c| unsafe { IsWindowVisible(c) }.as_bool())
                .unwrap_or(false)
    });
    assert!(
        ok,
        "M24d: tab {tab} must activate and show control {watch_id}"
    );
}

/// Foreground with the classic ALT-unlock retry (m5 keybd_event precedent;
/// silent window declared for this batch).
fn force_foreground(target: HWND) -> bool {
    for _ in 0..24 {
        if unsafe { GetForegroundWindow() } == target {
            return true;
        }
        unsafe {
            keybd_event(VK_MENU.0 as u8, 0, Default::default(), 0);
            keybd_event(VK_MENU.0 as u8, 0, KEYEVENTF_KEYUP, 0);
            let _ = SetForegroundWindow(target);
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    if unsafe { GetForegroundWindow() } != target {
        // Round-25 environment incident escalation: an INERT system window
        // (ShellExperienceHost's parked CoreWindow / an OpenWith broker) can
        // own the foreground and reject the plain ALT-tip grant for the whole
        // run. Joining the foreground thread's input queue is the classic,
        // non-destructive unstick (no process is touched, no system setting
        // changes; the detach always runs).
        let fg = unsafe { GetForegroundWindow() };
        let fg_tid = unsafe { GetWindowThreadProcessId(fg, None) };
        let cur_tid = unsafe { GetCurrentThreadId() };
        if fg_tid != 0 && fg_tid != cur_tid {
            for _ in 0..24 {
                if unsafe { GetForegroundWindow() } == target {
                    return true;
                }
                let attached = unsafe { AttachThreadInput(cur_tid, fg_tid, true) }.as_bool();
                unsafe {
                    let _ = SetForegroundWindow(target);
                    let _ = BringWindowToTop(target);
                }
                if attached {
                    let _ = unsafe { AttachThreadInput(cur_tid, fg_tid, false) };
                }
                std::thread::sleep(Duration::from_millis(60));
            }
        }
    }
    if unsafe { GetForegroundWindow() } != target {
        // Failure diagnostics (silent-window discipline): who owns the
        // foreground instead? A live user session steals it legitimately.
        let fg = unsafe { GetForegroundWindow() };
        let mut owner_pid = 0u32;
        unsafe { GetWindowThreadProcessId(fg, Some(&mut owner_pid)) };
        let mut buf = [0u16; 128];
        let mut cls = String::new();
        if !fg.0.is_null() {
            use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
            let n = unsafe { GetClassNameW(fg, &mut buf) }.max(0);
            if n > 0 {
                cls =
                    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]);
            }
        }
        println!("force-foreground-DENIED: fg={fg:?} pid={owner_pid} class={cls}");
        return false;
    }
    true
}

fn main_visible(main: HWND) -> bool {
    send_probe(main, WM_APP_PROBE_VISIBLE, 1000) == Some(1)
}

fn gui_counts(pid: u32) -> (u32, u32) {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .expect("openprocess for gui counts");
        let gdi = GetGuiResources(handle, GR_GDIOBJECTS);
        let user = GetGuiResources(handle, GR_USEROBJECTS);
        let _ = windows::Win32::Foundation::CloseHandle(handle);
        (gdi, user)
    }
}

fn working_set_bytes(pid: u32) -> usize {
    unsafe {
        let handle =
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).expect("openprocess ws");
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        let ok = GetProcessMemoryInfo(
            handle,
            &mut counters,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        );
        let _ = windows::Win32::Foundation::CloseHandle(handle);
        assert!(ok.is_ok(), "GetProcessMemoryInfo failed");
        counters.WorkingSetSize
    }
}

/// M24a #6: the IDLE_TRIM path can shrink the working set mid-measurement
/// (first run: −17MB), so growth is recorded through PrivateUsage — trim
/// does not touch committed private memory.
fn private_bytes(pid: u32) -> usize {
    use std::mem::size_of;
    use windows::Win32::System::ProcessStatus::{
        PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    unsafe {
        let handle =
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).expect("openprocess pb");
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        let ok = GetProcessMemoryInfo(
            handle,
            &mut counters as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS,
            size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        );
        let _ = windows::Win32::Foundation::CloseHandle(handle);
        assert!(ok.is_ok(), "GetProcessMemoryInfo failed");
        counters.PrivateUsage
    }
}

/// Sequential-suite overload hardening (round-25 reds: g7/g13 wait_settings
/// timeouts, g14 a check-then-call TOCTOU on wait_main — the identify probe
/// is a SendMessageTimeout that can transiently miss while the instance's
/// startup backlog still drains). These are fixture budgets, NOT contractual
/// deadlines (the contract stays with the probe-message cases); capture the
/// first success inside the poll instead of re-querying, and give the busy
/// machine more slack.
fn wait_main(pid: u32) -> HWND {
    let mut got = None;
    let ok = wait_until(Duration::from_secs(15), || {
        got = identified_window(pid);
        got.is_some()
    });
    assert!(ok, "identified main window");
    got.expect("main window after wait")
}

fn wait_settings(pid: u32) -> HWND {
    let mut got = None;
    let ok = wait_until(Duration::from_secs(15), || {
        // M24f race gate: the window becomes ENUMERABLE at CreateWindowExW
        // (hidden top-levels included — the round-21 comment's premise was
        // too weak), so a mid-build sighting can expose child handles whose
        // IsWindowVisible is still false (parent ShowWindow happens only
        // after build_controls+apply_view). Require VISIBLE here; every
        // call site opens settings expecting a shown window.
        got = find_settings_windows(pid)
            .into_iter()
            .find(|h| unsafe { IsWindowVisible(*h) }.as_bool());
        got.is_some()
    });
    // Failure must say whether the INSTANCE is still alive: alive ⇒ the open
    // path failed silently (see the instance log "settings open FAILED
    // code="); dead ⇒ startup died (tail its log).
    assert!(
        ok,
        "settings window must appear (main_identified={})",
        identified_window(pid).is_some()
    );
    got.expect("settings window after wait")
}

fn wait_child(settings: HWND, id: usize, what: &str) -> HWND {
    let mut found = None;
    let ok = wait_until(Duration::from_secs(8), || {
        found = child_by_id(settings, id);
        found.is_some()
    });
    assert!(ok, "{what} (control id {id}) must exist");
    found.expect("child after wait")
}

/// Top-level enumeration runs front -> back; returns the ranks of the
/// windows (smaller = higher in z). All must be top-level (A5/B2/C2).
fn z_positions(targets: &[HWND]) -> Vec<usize> {
    let mut ranks = vec![None; targets.len()];
    let mut after: Option<HWND> = None;
    for idx in 0..4096usize {
        let hwnd = match unsafe { FindWindowExW(None, after, PCWSTR::null(), PCWSTR::null()) } {
            Ok(hwnd) if !hwnd.0.is_null() => hwnd,
            _ => break,
        };
        for (slot, target) in targets.iter().enumerate() {
            if hwnd == *target && ranks[slot].is_none() {
                ranks[slot] = Some(idx);
            }
        }
        if ranks.iter().all(Option::is_some) {
            break;
        }
        after = Some(hwnd);
    }
    ranks
        .into_iter()
        .map(|rank| rank.expect("window is top-level"))
        .collect()
}

fn z_ranks(main: HWND, settings: HWND) -> (usize, usize) {
    let v = z_positions(&[main, settings]);
    (v[0], v[1])
}

/// A PLAIN (non-topmost, non-activated) harness window parked far off-screen
/// — the z references for the C2 sandwich assertion. A freshly shown
/// non-activating top-level enters the band TOP (directly under a later
/// activated window, directly above older ones), so decoy-B created AFTER
/// the settings window and decoy-A created BEFORE it sandwich the settings
/// window with adjacency that needs no cross-process z calls (which the
/// first fix3 run proved silently ineffective here). Never painted on a
/// monitor (negative coords), zero desktop contact otherwise.
fn plain_harness_window(tag: &str) -> HWND {
    use std::sync::Once;
    use windows::Win32::Foundation::{HINSTANCE, LRESULT};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, IDC_ARROW, LoadCursorW,
        RegisterClassW, SW_SHOWNOACTIVATE, ShowWindow, WINDOW_EX_STYLE, WNDCLASSW, WS_POPUP,
    };

    unsafe extern "system" fn decoy_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    static INIT: Once = Once::new();
    let class = w!("ZeroLaunchFix3Decoy");
    INIT.call_once(|| unsafe {
        let hmodule = GetModuleHandleW(None).expect("hmodule for decoy class");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(decoy_proc),
            hInstance: HINSTANCE(hmodule.0),
            hCursor: LoadCursorW(None, IDC_ARROW).expect("cursor for decoy class"),
            lpszClassName: class,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    });
    let title: Vec<u16> = tag.encode_utf16().chain(std::iter::once(0)).collect();
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            -32000,
            -32000,
            32,
            32,
            None,
            None,
            None,
            None,
        )
        .expect("create plain decoy window")
    };
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    hwnd
}

fn title_of(hwnd: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 256];
        let len = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..len.max(0) as usize])
    }
}

// ---------------------------------------------------------------------------
// GATED interaction cases — RUN for real in the PM-declared silent window
// (round-21 A1: compile-only was the exact gap that shipped dead buttons).
// ---------------------------------------------------------------------------

#[test]
#[ignore]
fn m24a_settings_opens_single_window_via_tray_command() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24a-single");
    let ns = unique_namespace(&root, "single");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    write_settings_config(&appdata, "F20");
    let mut child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    // First trigger opens; second trigger must BUMP, never create a second.
    post_wm_command(main, CMD_SETTINGS, 0);
    std::thread::sleep(Duration::from_millis(600));
    post_wm_command(main, CMD_SETTINGS, 0);
    std::thread::sleep(Duration::from_millis(600));
    let windows = find_settings_windows(pid);
    assert_eq!(
        windows.len(),
        1,
        "single instance must hold exactly one window"
    );
    // Close it; the window must be really gone.
    unsafe {
        let _ = PostMessageW(Some(windows[0]), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    assert!(
        wait_until(Duration::from_secs(4), || !alive(windows[0])),
        "settings window must be destroyed on close"
    );
    // Main window still alive afterwards.
    assert!(alive(main));
    let status = child.child.try_wait().expect("try_wait");
    assert!(status.is_none(), "instance must stay alive");
    drop(child); // guard kills the test instance (never the user's)
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24a_settings_checkbox_real_click_flips_state() {
    // A1 re-verification with REAL mouse messages (WM_LBUTTONDOWN/UP into the
    // BS_OWNERDRAW box): UI state flips (probe bitmask), disk flips (inline
    // comment kept), and the flip round-trips back.
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24a-check");
    let ns = unique_namespace(&root, "check");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    let chk = wait_child(settings, ID_CHK_HIDE_FOCUS, "hide_on_focus_loss checkbox");
    // Dead-button family root causes ruled out first: enabled, visible.
    assert!(
        unsafe { IsWindowEnabled(chk) }.as_bool(),
        "checkbox must not be WS_DISABLED"
    );
    let before = std::fs::read_to_string(&config).expect("read config");
    assert!(before.contains("# owner comment header"));
    let probe0 = probe_checks(settings).expect("checks probe");
    assert_eq!(probe0 & (1 << HIDE_BIT), 1 << HIDE_BIT, "fixture says true");
    click_button(chk);
    let wrote = wait_until(Duration::from_secs(8), || {
        std::fs::read_to_string(&config)
            .map(|text| text.contains("hide_on_focus_loss = false"))
            .unwrap_or(false)
    });
    assert!(wrote, "real click must write hide_on_focus_loss in place");
    let probe1 = probe_checks(settings).expect("checks probe after click");
    assert_eq!(
        probe1 & (1 << HIDE_BIT),
        0,
        "UI bitmask must flip with the disk (A1 state-flip proof)"
    );
    // Round-trip: second real click returns to true everywhere.
    click_button(chk);
    let back = wait_until(Duration::from_secs(8), || {
        std::fs::read_to_string(&config)
            .map(|text| text.contains("hide_on_focus_loss = true"))
            .unwrap_or(false)
    });
    assert!(back, "second click must flip back");
    let probe2 = probe_checks(settings).expect("checks probe after round-trip");
    assert_eq!(probe2, probe0, "bitmask must return to the start");
    let text = std::fs::read_to_string(&config).expect("read config");
    assert!(text.contains("# owner comment header"), "top comment lost");
    assert!(text.contains("# keep me"), "inline comment lost");
    assert!(text.contains("my_custom_key = 7"), "unknown key lost");
    assert!(text.contains("[hotkey]"), "other sections lost");
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24a_settings_hide_on_focus_loss_behavior_chain() {
    // A1 addendum: toggling hide_on_focus_loss OFF through the real click
    // must stop the popup from hiding on focus loss — and the baseline
    // (hide while still checked) is asserted FIRST so the positive leg can
    // never be vacuous green.
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24a-chain");
    let ns = unique_namespace(&root, "chain");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    let chk = wait_child(settings, ID_CHK_HIDE_FOCUS, "hide_on_focus_loss checkbox");
    let show_and_focus_main = || {
        unsafe {
            let _ = PostMessageW(Some(main), WM_APP_SHOW, WPARAM(0), LPARAM(0));
        }
        assert!(
            wait_until(Duration::from_secs(4), || main_visible(main)),
            "WM_APP_SHOW must make the popup visible"
        );
        assert!(force_foreground(main), "main must reach foreground");
    };
    // Baseline leg: setting still true -> losing focus HIDES the popup.
    show_and_focus_main();
    assert!(
        force_foreground(settings),
        "settings must reach foreground (silent window)"
    );
    assert!(
        wait_until(Duration::from_secs(4), || !main_visible(main)),
        "with hide_on_focus_loss=true the popup must hide on deactivation"
    );
    // Toggle OFF with a real click while settings holds the foreground.
    click_button(chk);
    assert!(
        wait_until(Duration::from_secs(8), || {
            std::fs::read_to_string(&config)
                .map(|text| text.contains("hide_on_focus_loss = false"))
                .unwrap_or(false)
        }),
        "click must persist the OFF state"
    );
    std::thread::sleep(Duration::from_millis(600)); // adopt_config tail
    // Behaviour leg: focus away again -> the popup STAYS visible.
    show_and_focus_main();
    assert!(
        force_foreground(settings),
        "settings must reach foreground again"
    );
    std::thread::sleep(Duration::from_millis(1200));
    assert!(
        main_visible(main),
        "A1 chain: hide_on_focus_loss=false must NOT hide on focus loss"
    );
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24a_settings_choice_button_opens_owner_menu() {
    // (child handle used in the diagnostics branch below)
    // A3 architecture: the combo replacements are owner-draw buttons that
    // open a REAL popup menu. The menu appearing under the button is the
    // dead-control proof for the combo family; ESC cancels cleanly with no
    // disk change and the window stays responsive afterwards.
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24a-menu");
    let ns = unique_namespace(&root, "menu");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    let mut child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    let btn = wait_child(settings, ID_COMBO_LANG, "language choice button");
    click_button(btn);
    assert!(
        wait_until(Duration::from_secs(5), || !find_menus(pid).is_empty()),
        "choice button must open a #32768 menu (dead-button re-check)"
    );
    let menu = find_menus(pid).remove(0);
    post_key(menu, WM_KEYDOWN, VK_ESCAPE.0 as u32);
    // `menu` handle dies with the tracking loop; only its absence is probed.
    post_key(menu, WM_KEYUP, VK_ESCAPE.0 as u32);
    assert!(
        wait_until(Duration::from_secs(5), || find_menus(pid).is_empty()),
        "ESC must close the menu"
    );
    let mut responsive = wait_until(Duration::from_secs(6), || probe_checks(settings).is_some());
    if !responsive {
        // Scene dump BEFORE the failure (round-21 A1 debugging): is it the
        // settings thread or the whole process that went silent?
        let main_probe = send_probe(main, WM_APP_PROBE_VISIBLE, 3000);
        let direct = send_probe(settings, zr_win::settings::WM_APP_PROBE_CHECKS, 3000);
        let died = child
            .child
            .try_wait()
            .expect("try_wait")
            .map(|st| format!("DIED {st:?}"))
            .unwrap_or_else(|| "alive".to_string());
        println!(
            "m24af-menu-stuck: child={died} alive(settings)={} main_probe={main_probe:?} settings_direct={direct:?} menus={}",
            alive(settings),
            find_menus(pid).len()
        );
        responsive = wait_until(Duration::from_secs(6), || probe_checks(settings).is_some());
    }
    assert!(
        responsive,
        "settings thread must be responsive after the modal menu"
    );
    std::thread::sleep(Duration::from_millis(600));
    let text = std::fs::read_to_string(&config).expect("read config");
    assert!(
        !text.contains("language ="),
        "cancelled menu must never write language"
    );
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24a_settings_language_switch_is_instant() {
    // Keyboard-driven real selection: click -> menu -> DOWN x3 -> ENTER.
    // Posted keys go through the menu's modal loop; if the posted route
    // ever stops landing, the test falls back to injected keys (m5
    // keybd_event precedent, silent window declared) before going red.
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24a-lang");
    let ns = unique_namespace(&root, "lang");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    let btn = wait_child(settings, ID_COMBO_LANG, "language choice button");
    // M24k: capture the zh-created label column BEFORE the switch — the
    // relayout funnel must move it (the old build kept the create-time
    // geometry and clipped the longest en rows).
    let lbl_w_before = unsafe {
        let l = wait_child(settings, 44, "startup label");
        let mut rc = RECT::default();
        let _ = GetWindowRect(l, &mut rc);
        rc.right - rc.left
    };
    assert!(lbl_w_before > 0, "label column must be placed");
    click_button(btn);
    assert!(
        wait_until(Duration::from_secs(5), || !find_menus(pid).is_empty()),
        "menu must open"
    );
    let _menu = find_menus(pid).remove(0);
    let landed = || {
        std::fs::read_to_string(&config)
            .map(|text| text.contains("language = \"en\""))
            .unwrap_or(false)
    };
    let drive = |k: u32| {
        if let Some(menu) = find_menus(pid).first() {
            post_key(*menu, WM_KEYDOWN, k);
            post_key(*menu, WM_KEYUP, k);
        }
        std::thread::sleep(Duration::from_millis(150));
    };
    for _ in 0..3 {
        drive(VK_DOWN.0 as u32);
    }
    drive(VK_RETURN.0 as u32);
    if !wait_until(Duration::from_secs(4), landed) {
        // Fallback: close the possibly-open menu, then drive injected keys.
        // Round-26 hardening (TaskManagerWindow foreground incident): an
        // external holder steals the foreground back between steps, so the
        // injected leg RE-ASSERTS it before every key and retries the whole
        // leg (max three) instead of firing once.
        let mut injected_ok = false;
        for _ in 0..3 {
            if let Some(stale) = find_menus(pid).first() {
                post_key(*stale, WM_KEYDOWN, VK_ESCAPE.0 as u32);
                post_key(*stale, WM_KEYUP, VK_ESCAPE.0 as u32);
                let _ = wait_until(Duration::from_secs(3), || find_menus(pid).is_empty());
            }
            let _ = force_foreground(settings);
            click_button(btn);
            let opened = wait_until(Duration::from_secs(5), || !find_menus(pid).is_empty());
            if !opened {
                continue;
            }
            for _ in 0..3 {
                let _ = force_foreground(settings);
                unsafe {
                    keybd_event(VK_DOWN.0 as u8, 0, Default::default(), 0);
                    keybd_event(VK_DOWN.0 as u8, 0, KEYEVENTF_KEYUP, 0);
                }
                std::thread::sleep(Duration::from_millis(120));
            }
            let _ = force_foreground(settings);
            unsafe {
                keybd_event(VK_RETURN.0 as u8, 0, Default::default(), 0);
                keybd_event(VK_RETURN.0 as u8, 0, KEYEVENTF_KEYUP, 0);
            }
            if wait_until(Duration::from_secs(4), landed) {
                injected_ok = true;
                break;
            }
        }
        assert!(
            injected_ok,
            "language switch must land via the menu (posted or injected)"
        );
    }
    // Window relabels to the English template (instant, no restart).
    assert!(
        wait_until(Duration::from_secs(6), || {
            title_of(settings).contains("ZeroLaunch Settings")
        }),
        "settings title must relabel to English (live refresh_if_open)"
    );
    assert!(find_menus(pid).is_empty(), "menu must be gone");
    // M24k: geometry rides the switch — the label column re-measures for en
    // (shorter after the R3 trims), and the longest row carries its VERBATIM
    // short caption. The pre-funnel build kept create() geometry: same width,
    // clipped text.
    let col_w = || unsafe {
        let l = child_by_id(settings, 44).expect("startup label");
        let mut rc = RECT::default();
        let _ = GetWindowRect(l, &mut rc);
        rc.right - rc.left
    };
    let longest_text = || unsafe {
        let t = child_by_id(settings, 46).expect("fullscreen label");
        let mut buf = [0u16; 64];
        let n = GetWindowTextW(t, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..n])
    };
    let lbl_w_after = col_w();
    assert!(
        wait_until(Duration::from_secs(3), || {
            let w = col_w();
            w != lbl_w_before && w > 0
        }),
        "M24k: label column width must follow the language switch (was {lbl_w_before}, still {lbl_w_after})"
    );
    assert_eq!(
        longest_text(),
        "No hotkey in fullscreen",
        "M24k live: longest check label relabels VERBATIM"
    );
    let text = std::fs::read_to_string(&config).expect("read config");
    assert!(text.contains("# owner comment header"), "comment lost");
    assert!(
        text.contains("hide_on_focus_loss = true"),
        "other keys lost"
    );
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m25_hotkey_capture_pause_reject_commit_and_restore_live() {
    // M25 gated (hard constraint: 读键与用户事件同路径 = physical keybd_event
    // chords into the focused capture button; NO polling). The pause/restore
    // count proof is OS-level: RegisterHotKey is EXCLUSIVE, so the test
    // thread can only grab a chord the app is NOT holding — probe-fail means
    // "app holds it", probe-ok means "app released it". Chord lanes:
    // Alt+F20 = startup binding, Ctrl+Alt+F21 = the captured target.
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m25-capture");
    let ns = unique_namespace(&root, "cap");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "Alt+F20");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    let btn = wait_child(settings, 96, "capture button");
    let status = wait_child(settings, 50, "status static");
    std::thread::sleep(Duration::from_millis(700)); // settle first paint
    let txt = |h: HWND| -> String {
        unsafe {
            let mut buf = [0u16; 128];
            let n = GetWindowTextW(h, &mut buf).max(0) as usize;
            String::from_utf16_lossy(&buf[..n.min(128)])
        }
    };
    let probe = |mods: HOT_KEY_MODIFIERS, vk: VIRTUAL_KEY| -> bool {
        // true = the test thread CAN grab the chord (nobody holds it).
        unsafe {
            let free = RegisterHotKey(None, 0x9501, mods, vk.0 as u32).is_ok();
            if free {
                let _ = UnregisterHotKey(None, 0x9501);
            }
            free
        }
    };
    let idle_caption = txt(btn);
    assert!(
        idle_caption.contains("录制") || idle_caption.contains("Record"),
        "M25 gated: idle caption must carry the keyed text (got {idle_caption:?})"
    );
    assert!(
        !probe(MOD_ALT | MOD_NOREPEAT, VK_F20),
        "M25 gated: startup Alt+F20 must be app-held (environment conflict otherwise)"
    );
    let enter = || {
        let _ = force_foreground(settings);
        click_button(btn);
        assert!(
            wait_until(Duration::from_secs(4), || txt(btn) != idle_caption),
            "M25 gated: click must flip the caption to the capture prompt"
        );
        // Physical chords need OS-level foreground (diagnosed failure mode).
        assert!(
            wait_until(Duration::from_secs(3), || unsafe {
                GetForegroundWindow() == settings
            }),
            "M25 gated: settings must own the foreground for physical chords"
        );
    };
    let tap = |vk: VIRTUAL_KEY, down: bool| unsafe {
        keybd_event(
            vk.0 as u8,
            0,
            if down {
                Default::default()
            } else {
                KEYEVENTF_KEYUP
            },
            0,
        );
        std::thread::sleep(Duration::from_millis(60));
    };
    // Chord lane PROVEN by the diag run: modifiers held PHYSICALLY (the app
    // reads them live through GetAsyncKeyState — the E1 fix#4 lane) + the
    // base key posted into the focused capture button's REAL subclassed
    // message path (not polling, not a side channel). Physical base taps
    // proved unreliable for F-keys against this window pairing.
    let chord = |mods: &[VIRTUAL_KEY], base: u32| {
        for m in mods {
            tap(*m, true);
        }
        std::thread::sleep(Duration::from_millis(80));
        post_key(btn, WM_KEYDOWN, base);
        post_key(btn, WM_KEYUP, base);
        for m in mods.iter().rev() {
            tap(*m, false);
        }
        std::thread::sleep(Duration::from_millis(60));
    };
    // A previous aborted run can leave INJECTED modifiers logically held
    // (keybd_event down without up) — clear the latch before any leg.
    for m in [VK_CONTROL, VK_MENU, VK_SHIFT] {
        tap(m, false);
    }
    std::thread::sleep(Duration::from_millis(120));
    // ---- leg1: ENTER capture pauses (OS-proven) ----
    enter();
    assert!(
        probe(MOD_ALT | MOD_NOREPEAT, VK_F20),
        "M25 gated: capture entry must UNREGISTER the live chord (反注册)"
    );
    // ---- leg2: a bare key reads RED on the spot, capture STAYS ----
    post_key(btn, WM_KEYDOWN, 0x4B); // 'K', no modifiers
    let rejected = || txt(status).contains("无效") || txt(status).contains("Invalid hotkey format");
    assert!(
        wait_until(Duration::from_secs(4), rejected),
        "M25 gated: 无修饰键必须当场红拒（复用既有短句）"
    );
    assert!(
        txt(btn) != idle_caption,
        "M25 gated: reject must STAY in capture"
    );
    assert!(
        probe(MOD_ALT | MOD_NOREPEAT, VK_F20),
        "M25 gated: reject must NOT resume the chord early"
    );
    // ---- leg3: Esc cancels and RESTORES (the count closes 1=1) ----
    post_key(btn, WM_KEYDOWN, VK_ESCAPE.0 as u32);
    assert!(
        wait_until(Duration::from_secs(4), || txt(btn) == idle_caption),
        "M25 gated: Esc must exit capture back to the idle caption"
    );
    assert!(
        !probe(MOD_ALT | MOD_NOREPEAT, VK_F20),
        "M25 gated: Esc cancel must RE-REGISTER the live chord (恢复)"
    );
    let cfg_now = std::fs::read_to_string(&config).expect("read config");
    assert!(
        cfg_now.contains("Alt+F20"),
        "M25 gated: cancel writes NOTHING (disk verbatim): {cfg_now}"
    );
    // ---- leg4: registration conflict stays in capture, then re-pauses ----
    // The squat uses the EXACT modifier bits the app will request (the parser
    // adds MOD_NOREPEAT to every registration — bare-vs-NOREPEAT slots are
    // NOT guaranteed to collide, so the probe/squats mirror NOREPEAT too).
    let squatted =
        unsafe { RegisterHotKey(None, 0x9502, MOD_CONTROL | MOD_NOREPEAT, VK_F21.0 as u32) };
    assert!(squatted.is_ok(), "M25 gated: test squats Ctrl+NOREPEAT+F21");
    assert!(
        !probe(MOD_CONTROL | MOD_NOREPEAT, VK_F21),
        "M25 gated: squat sanity — the probe chord must be blocked"
    );
    enter();
    chord(&[VK_CONTROL], VK_F21.0 as u32);
    let conflict = || txt(status).contains("占用") || txt(status).contains("registration failed");
    let committed_despite_squat = || {
        std::fs::read_to_string(&config)
            .map(|t| t.contains("Ctrl+F21"))
            .unwrap_or(false)
    };
    if !wait_until(Duration::from_secs(5), conflict) {
        // One re-fire (foreground blip precedent, m24afix4).
        assert!(
            !committed_despite_squat(),
            "M25 gated: a squatted chord must NEVER reach the disk"
        );
        let _ = force_foreground(settings);
        chord(&[VK_CONTROL], VK_F21.0 as u32);
        assert!(
            wait_until(Duration::from_secs(5), conflict),
            "M25 gated: conflict must read RED (status={:?} cap={:?} cfg={:?})",
            txt(status),
            txt(btn),
            std::fs::read_to_string(&config).unwrap_or_default()
        );
    }
    assert!(
        txt(btn) != idle_caption,
        "M25 gated: a registration failure must STAY in capture (可重按)"
    );
    assert!(
        probe(MOD_ALT | MOD_NOREPEAT, VK_F20),
        "M25 gated: staying in capture must RE-PAUSE the restored chord"
    );
    post_key(btn, WM_KEYDOWN, VK_ESCAPE.0 as u32);
    assert!(
        wait_until(Duration::from_secs(4), || txt(btn) == idle_caption
            && !probe(MOD_ALT | MOD_NOREPEAT, VK_F20)),
        "M25 gated: Esc after conflict restores the old chord"
    );
    // ---- leg5: the free chord commits through the ONE funnel ----
    let _ = unsafe { UnregisterHotKey(None, 0x9502) };
    enter();
    let _ = force_foreground(settings);
    chord(&[VK_CONTROL], VK_F21.0 as u32);
    let landed = || {
        std::fs::read_to_string(&config)
            .map(|t| t.contains("Ctrl+F21"))
            .unwrap_or(false)
    };
    let landed = landed() || wait_until(Duration::from_secs(5), landed) || {
        // one re-press inside the SAME capture (task-book: 可重按)
        chord(&[VK_CONTROL], VK_F21.0 as u32);
        wait_until(Duration::from_secs(5), landed)
    };
    assert!(
        landed,
        "M25 gated: physical Ctrl+F21 must commit through the funnel (status={:?})",
        txt(status)
    );
    assert!(
        wait_until(Duration::from_secs(4), || txt(btn) == idle_caption),
        "M25 gated: success must EXIT capture (idle caption back)"
    );
    let saved = || txt(status).contains("已保存") || txt(status).contains("Saved and applied");
    assert!(saved(), "M25 gated: success shows the grey saved line");
    assert!(
        probe(MOD_ALT | MOD_NOREPEAT, VK_F20),
        "M25 gated: the OLD chord must be released after the commit"
    );
    assert!(
        !probe(MOD_CONTROL | MOD_NOREPEAT, VK_F21),
        "M25 gated: the NEW chord must be app-held after the commit"
    );
    let cfg_now = std::fs::read_to_string(&config).expect("read config");
    assert!(
        cfg_now.contains("# owner comment header"),
        "M25 gated: the in-place write keeps comments"
    );
    // ---- leg6: tab switch = cancel + restore ----
    enter();
    assert!(
        probe(MOD_CONTROL | MOD_NOREPEAT, VK_F21),
        "M25 gated: second capture must pause the NEW chord too"
    );
    let tab = wait_child(settings, 91, "appearance tab");
    click_button(tab);
    assert!(
        wait_until(Duration::from_secs(4), || txt(btn) == idle_caption),
        "M25 gated: switching tabs exits capture"
    );
    assert!(
        !probe(MOD_CONTROL | MOD_NOREPEAT, VK_F21),
        "M25 gated: switching tabs RESTORES the chord (取消+恢复旧注册)"
    );
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24a_settings_numeric_reject_never_writes() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24a-num");
    let ns = unique_namespace(&root, "num");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    // M24d 改锦不改义: the debounce edit lives on the 搜索 tab — activate
    // the page first (the semantics stay: junk must never reach the disk).
    switch_tab_to(settings, 3, ID_EDIT_DEBOUNCE);
    let edit = wait_child(settings, ID_EDIT_DEBOUNCE, "debounce edit");
    let before = std::fs::read_to_string(&config).expect("read config");
    unsafe {
        let junk: Vec<u16> = "99999999999"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        SendMessageTimeoutW(
            edit,
            0x000C, // WM_SETTEXT
            WPARAM(0),
            LPARAM(junk.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            2000,
            None,
        );
    }
    post_wm_command(settings, ID_EDIT_DEBOUNCE, 0x0200); // EN_KILLFOCUS
    std::thread::sleep(Duration::from_millis(1200));
    let after = std::fs::read_to_string(&config).expect("read config");
    assert_eq!(before, after, "invalid numbers must never reach the disk");
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24afix_settings_layout_contains_every_control_on_machine() {
    // A2 on-machine leg (user panel = 150% DPI): every listed control, from
    // the first group title to the reset button, sits COMPLETELY inside the
    // live client rect. The pure unit gate covers 96/125/150 geometry; this
    // case catches any drift between that model and real Win32 placement.
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24a-layout");
    let ns = unique_namespace(&root, "layout");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    write_settings_config(&appdata, "F20");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    wait_child(settings, 51, "reset button");
    std::thread::sleep(Duration::from_millis(700)); // settle first paint
    let (client_w, client_h) = unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(settings, &mut rc);
        (rc.right.max(1), rc.bottom.max(1))
    };
    assert!(client_w > 300, "client width must be laid out: {client_w}");
    let mut tops = Vec::new();
    for id in ALL_CONTROL_IDS {
        let ctrl = wait_child(settings, id, "listed control");
        unsafe {
            let mut rc = RECT::default();
            let _ = GetWindowRect(ctrl, &mut rc);
            let mut tl = POINT {
                x: rc.left,
                y: rc.top,
            };
            let mut br = POINT {
                x: rc.right,
                y: rc.bottom,
            };
            let _ = ScreenToClient(settings, &mut tl);
            let _ = ScreenToClient(settings, &mut br);
            let (tx, ty, bx, by) = (tl.x, tl.y, br.x, br.y);
            assert!(
                tx >= 0 && bx <= client_w && ty >= 0 && by <= client_h,
                "A2: control {id} escapes the client rect: ({tx},{ty})-({bx},{by}) client {client_w}x{client_h}"
            );
            tops.push((id, tl.y, br.y));
        }
    }
    // Round-21 A2 keeps: the bottom-most listed control must be a real row,
    // never an off-screen casualty. M24e/L2 made the TWO-LINE status row the
    // deepest control; M24h/R1 added 恢复默认 as the nav column's bottom
    // button, so the bottom row is now {status, reset} — either may win the
    // tie (both are intended bottom-row members).
    let last = tops
        .iter()
        .max_by_key(|(_, _, bottom)| *bottom)
        .expect("controls");
    assert!(
        last.0 == 50 || last.0 == 51,
        "M24h: the bottom-most control is status or reset, got {}",
        last.0
    );
    assert!(
        wait_until(Duration::from_secs(3), || child_by_id(settings, 51)
            .map(|b| unsafe { IsWindowEnabled(b) }.as_bool())
            .unwrap_or(false)),
        "reset button must exist and be enabled"
    );
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24afix_settings_not_owned_and_out_of_foreground_chain() {
    // A5: summoning the popup while settings is open used to drag the
    // settings window to the front WITH it (owned window + BringWindowToTop).
    // The window is a plain top-level now: GWLP_HWNDPARENT == 0, and after a
    // summon the main popup sits ABOVE the settings window in the real
    // top-level z-order while settings stays visible but not foreground.
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24a-zorder");
    let ns = unique_namespace(&root, "zorder");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    write_settings_config(&appdata, "F20");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    let owner = unsafe { GetWindowLongPtrW(settings, GWLP_HWNDPARENT) };
    assert_eq!(owner, 0, "A5: settings must not be an owned window");
    // Foreground settings, then summon the popup: it must come up ALONE.
    assert!(force_foreground(settings), "settings must hold foreground");
    unsafe {
        let _ = PostMessageW(Some(main), WM_APP_SHOW, WPARAM(0), LPARAM(0));
    }
    assert!(
        wait_until(Duration::from_secs(4), || main_visible(main)),
        "summon must show the popup"
    );
    assert!(force_foreground(main), "main must reach foreground");
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        unsafe { IsWindowVisible(settings) }.as_bool(),
        "A5: settings stays open (never hidden by the summon)"
    );
    // Real z-order: top-level enumeration runs front -> back; main must be
    // closer to the top than settings (both live in the topmost band since
    // M24a-fix2 — band membership must NOT defeat A5, this is the sentinel).
    let (rank_main, rank_settings) = z_ranks(main, settings);
    assert!(
        rank_main < rank_settings,
        "A5: summoned popup must sit above the settings window (ranks {rank_main} vs {rank_settings})"
    );
    assert_ne!(
        unsafe { GetForegroundWindow() },
        settings,
        "A5: settings must not be pulled to the foreground"
    );
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24afix2_edit_menu_entry_matches_tray_entry() {
    // Round-22 B2+B3 headless leg (band posture corrected by round-23 C2),
    // single silent-window instance:
    // * tray entrance (WM_COMMAND CMD_SETTINGS) NEW window must sit ABOVE
    //   the visible popup (rank check) and carry the ex-style pair;
    // * right-click entrance (WM_CONTEXTMENU -> UP+ENTER picks the always
    //   enabled last row「设置」) must BUMP the existing window to the
    //   foreground (restore_popup_focus no longer re-fronts the popup) and
    //   never create a second window;
    // * A5 sentinel after both: re-summoning the popup must not drag the
    //   settings window up (same rank assertion as the dedicated case).
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24afix2-entry");
    let ns = unique_namespace(&root, "entry");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    write_settings_config(&appdata, "F20");
    let mut child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    // Popup visible (plain band since fix3) BEFORE any settings entrance exists.
    unsafe {
        let _ = PostMessageW(Some(main), WM_APP_SHOW, WPARAM(0), LPARAM(0));
    }
    assert!(
        wait_until(Duration::from_secs(4), || main_visible(main)),
        "popup must be visible"
    );
    assert!(force_foreground(main), "popup must hold foreground");
    // --- entrance A: tray path, NEW window above the popup ---
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    wait_child(settings, 51, "reset button");
    std::thread::sleep(Duration::from_millis(500));
    let ex = unsafe { GetWindowLongPtrW(settings, GWL_EXSTYLE) } as u32;
    // Round-23 C2 correction: the settings window must NOT be permanently
    // topmost (that was the band-resident premise that covered every
    // summoned popup) — B2 now rides the shared NORMAL band + explicit
    // HWND_TOP bumps on both entrances.
    assert!(
        ex & WS_EX_TOPMOST.0 == 0,
        "C2: settings must ride the normal band, never a permanent topmost (ex={ex:#x})"
    );
    assert!(
        ex & WS_EX_APPWINDOW.0 != 0,
        "B3: settings must own a taskbar/Alt+Tab entry (ex={ex:#x})"
    );
    let (rank_main, rank_settings) = z_ranks(main, settings);
    assert!(
        rank_settings < rank_main,
        "B2: NEW settings window must sit above the visible popup (main {rank_main} vs settings {rank_settings})"
    );
    // --- popup reclaimed, then entrance B: right-click menu ---
    unsafe {
        let _ = PostMessageW(Some(main), WM_APP_SHOW, WPARAM(0), LPARAM(0));
    }
    assert!(force_foreground(main), "popup foreground again");
    std::thread::sleep(Duration::from_millis(300));
    // The WM_CONTEXTMENU that opens the edit menu rides the EDIT subclass
    // (window.rs edit proc); the MAIN proc arm is a bare swallow. Deliver to
    // the real receiver, wparam = the edit itself (shell convention), and
    // lparam = -1 so the menu anchors at the cursor (GetCursorPos leg).
    let edit =
        unsafe { FindWindowExW(Some(main), None, w!("EDIT"), PCWSTR::null()) }.unwrap_or_default();
    assert!(!edit.0.is_null(), "the popup must own its EDIT child");
    unsafe {
        let _ = PostMessageW(
            Some(edit),
            WM_CONTEXTMENU,
            WPARAM(edit.0 as usize),
            LPARAM(-1),
        );
    }
    let mut opened = wait_until(Duration::from_secs(5), || !find_menus(pid).is_empty());
    if !opened {
        // Scene dump BEFORE the failure (silent-window discipline): is the
        // popup really alive+foreground, and what holds the foreground?
        let fg = unsafe { GetForegroundWindow() };
        let mut fg_pid = 0u32;
        unsafe { GetWindowThreadProcessId(fg, Some(&mut fg_pid)) };
        let mut buf = [0u16; 128];
        let mut cls = String::new();
        if !fg.0.is_null() {
            use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
            let n = unsafe { GetClassNameW(fg, &mut buf) }.max(0);
            if n > 0 {
                cls =
                    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]);
            }
        }
        println!(
            "m24afix2-ctx-stuck: main_visible={} fg={fg:?} fg_pid={fg_pid} fg_class={cls} menus={} settings_alive={} child={}",
            main_visible(main),
            find_menus(pid).len(),
            alive(settings),
            child.child.try_wait().expect("try_wait").is_none(),
        );
        opened = wait_until(Duration::from_secs(3), || !find_menus(pid).is_empty());
    }
    assert!(opened, "edit context menu must open (plain-band owner)");
    let menu = find_menus(pid).remove(0);
    // UP selects the LAST enabled row — 「设置」 is plain(id, _, true), the
    // final entry, so one UP + ENTER is state-independent (no DOWN counting).
    post_key(menu, WM_KEYDOWN, VK_UP.0 as u32);
    post_key(menu, WM_KEYUP, VK_UP.0 as u32);
    std::thread::sleep(Duration::from_millis(150));
    post_key(menu, WM_KEYDOWN, VK_RETURN.0 as u32);
    post_key(menu, WM_KEYUP, VK_RETURN.0 as u32);
    assert!(
        wait_until(Duration::from_secs(6), || find_menus(pid).is_empty()),
        "menu must close on ENTER"
    );
    assert!(
        wait_until(Duration::from_secs(6), || probe_checks(settings).is_some()),
        "settings thread must stay responsive (same thread as popup)"
    );
    // Bump semantics: existing window is NOT duplicated...
    let windows = find_settings_windows(pid);
    assert_eq!(
        windows.len(),
        1,
        "right-click entrance must bump, never create a second window"
    );
    // ...is on top of the popup, and holds the foreground (the
    // restore_popup_focus tail was the round-22 B2 defect).
    let (rank_main, rank_settings) = z_ranks(main, settings);
    assert!(
        rank_settings < rank_main,
        "B2: bumped settings window must sit above the popup (main {rank_main} vs settings {rank_settings})"
    );
    assert_eq!(
        unsafe { GetForegroundWindow() },
        settings,
        "B2: right-click entrance must land the foreground on settings"
    );
    // A5 sentinel (normal band keeps it): re-summon keeps popup
    // above settings WITHOUT moving settings.
    unsafe {
        let _ = PostMessageW(Some(main), WM_APP_SHOW, WPARAM(0), LPARAM(0));
    }
    assert!(
        wait_until(Duration::from_secs(4), || {
            main_visible(main) && unsafe { GetForegroundWindow() } == main
        }),
        "popup re-summoned to foreground"
    );
    std::thread::sleep(Duration::from_millis(300));
    let (rank_main, rank_settings) = z_ranks(main, settings);
    assert!(
        rank_main < rank_settings,
        "A5 sentinel: summon must not drag the (topmost) settings window up (main {rank_main} vs settings {rank_settings})"
    );
    // B3 residue leg: close => window gone => taskbar entry structurally gone.
    unsafe {
        let _ = PostMessageW(Some(settings), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    assert!(
        wait_until(Duration::from_secs(4), || !alive(settings)),
        "B3: closing must destroy the window (no taskbar residue possible)"
    );
    assert!(find_settings_windows(pid).is_empty(), "no orphan window");
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24afix3_summon_wins_plain_band_over_settings() {
    // Round-23 C2 headless leg (silent window): with the settings window
    // OPEN and above the popup, a fresh summon must land the search box
    // ABOVE settings while settings itself does NOT move. Two plain
    // off-screen harness windows (decoy-B created after, decoy-A before
    // the entrance) park BELOW the app windows (the first fix3 runs
    // proved cross-process SetWindowPos silently ineffective and that a
    // non-activating show does not reach band top here). "Settings did
    // not move" is therefore pinned as: the rank distances from settings
    // down to BOTH decoys are identical before/after the summon — static
    // desktop clutter between them cancels out, a real drag cannot.
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24afix3-z");
    let ns = unique_namespace(&root, "summonz");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    write_settings_config(&appdata, "F20");
    let mut child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    let decoy_a = plain_harness_window("zerolaunch-fix3-decoy-a");
    unsafe {
        let _ = PostMessageW(Some(main), WM_APP_SHOW, WPARAM(0), LPARAM(0));
    }
    assert!(
        wait_until(Duration::from_secs(4), || main_visible(main)),
        "popup must be visible"
    );
    assert!(force_foreground(main), "popup must hold foreground");
    // Entrance leg: tray path opens settings ABOVE the visible popup (B2).
    post_wm_command(main, CMD_SETTINGS, 0);
    let mut opened = wait_until(Duration::from_secs(8), || {
        !find_settings_windows(pid).is_empty()
    });
    if !opened {
        // Scene dump BEFORE the failure: did the instance survive the post?
        let died = child
            .child
            .try_wait()
            .expect("try_wait")
            .map(|st| format!("DIED {st:?}"))
            .unwrap_or_else(|| "alive".to_string());
        println!(
            "m24afix3-no-settings: child={died} mainvis={} fg={:?} decoy_alive={}",
            main_visible(main),
            unsafe { GetForegroundWindow() },
            alive(decoy_a),
        );
        opened = wait_until(Duration::from_secs(4), || {
            !find_settings_windows(pid).is_empty()
        });
    }
    assert!(opened, "settings window must appear (tray entrance)");
    let settings = find_settings_windows(pid).remove(0);
    wait_child(settings, 51, "reset button");
    std::thread::sleep(Duration::from_millis(500));
    // Reference half: decoy-B (newer) also lands below settings but above
    // decoy-A — the pair gives two fixed distances under the settings
    // window for the "did not move" leg.
    let decoy_b = plain_harness_window("zerolaunch-fix3-decoy-b");
    std::thread::sleep(Duration::from_millis(200));
    // indices: 0=main 1=settings 2=decoy_a 3=decoy_b
    let before = z_positions(&[main, settings, decoy_a, decoy_b]);
    assert!(
        before[1] < before[0],
        "B2: settings must sit above the visible popup (main {} vs settings {})",
        before[0],
        before[1]
    );
    assert!(
        before[1] < before[3] && before[3] < before[2],
        "decoys must sit below settings, B above A (before {before:?})"
    );
    // C2 core leg: re-summon the popup while settings stays open. The
    // wake-path (WM_APP_SHOW -> force_popup_foreground) is the very funnel
    // the hotkey runs; it must insert the popup at the band top FIRST.
    unsafe {
        let _ = PostMessageW(Some(main), WM_APP_SHOW, WPARAM(0), LPARAM(0));
    }
    assert!(
        wait_until(Duration::from_secs(4), || {
            main_visible(main) && unsafe { GetForegroundWindow() } == main
        }),
        "summon must show the popup and take the foreground"
    );
    std::thread::sleep(Duration::from_millis(300));
    let after = z_positions(&[main, settings, decoy_a, decoy_b]);
    assert!(
        after[0] < after[1],
        "C2: summoned search box must sit ABOVE the open settings window (main {} vs settings {})",
        after[0],
        after[1]
    );
    assert!(
        after[1] < after[3] && after[3] < after[2],
        "C2: settings must stay above plain windows, decoy order kept (after {after:?})"
    );
    // Movement ledger (round-23 run numbers): before the popup sat ONE slot
    // under settings; the correct summon makes it CROSS the settings line
    // (settings +1 from that insertion) while both decoys drift by the same
    // background churn offset. Settings dragged instead of parked =>
    // (settings_delta - decoy_delta) != 1; any one-sided churn crossing the
    // decoy pair => the two decoy deltas diverge.
    let d_settings = after[1] as i64 - before[1] as i64;
    let d_a = after[2] as i64 - before[2] as i64;
    let d_b = after[3] as i64 - before[3] as i64;
    assert_eq!(
        d_a, d_b,
        "decoy-A/B must drift together (no unrelated window crossed them; \
         before {before:?} after {after:?})"
    );
    assert_eq!(
        d_settings - d_b,
        1,
        "A5: settings may only shift by the popup crossing its line \
         (before {before:?} after {after:?})"
    );
    assert!(
        unsafe { IsWindowVisible(settings) }.as_bool(),
        "A5: settings stays visible through the summon"
    );
    assert_eq!(
        find_settings_windows(pid).len(),
        1,
        "C2: the summon must not duplicate the settings window"
    );
    // Residue leg: close => destroyed; decoy torn down with the harness.
    unsafe {
        let _ = PostMessageW(Some(settings), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    assert!(
        wait_until(Duration::from_secs(4), || !alive(settings)),
        "settings must be destroyed on close"
    );
    assert!(find_settings_windows(pid).is_empty(), "no orphan window");
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24afix3_paste_multiline_script_lands_separator_separated() {
    // Round-23 D gated leg (silent window; the instance itself stays HIDDEN):
    // the popup's EDIT child is the real subclassed control, and WM_PASTE is
    // the single message BOTH entrances (Ctrl+V chord / menu 「粘贴」) send.
    //   leg1 `>` state: CRLF+CR+LF fixture => whole script lands, every break
    //        mapped to the locked U+00A0 separator; zr-core's split view
    //        yields exactly 3 commands. POSITIVE CONTROL: pre-fix the buffer
    //        was ">echo one" (native first-line truncation) — the equality
    //        pins below make that shape red.
    //   leg2 plain state (D#2): paste MUST keep native first-line truncation.
    //   leg3 non-text clipboard (empty formats): native no-op, no crash,
    //        the thread stays responsive.
    // User clipboard is saved/restored best-effort (text-only, declared).
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24afix3-paste");
    let ns = unique_namespace(&root, "paste");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    write_settings_config(&appdata, "F20");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    let edit =
        unsafe { FindWindowExW(Some(main), None, w!("EDIT"), PCWSTR::null()) }.unwrap_or_default();
    assert!(!edit.0.is_null(), "the popup must own its EDIT child");
    let saved = zr_win::shell::clipboard_read_text().ok();
    let sep = '\u{00A0}';
    let set_text = |text: &str| {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            SendMessageTimeoutW(
                edit,
                0x000C, // WM_SETTEXT (cross-process marshalled)
                WPARAM(0),
                LPARAM(wide.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            );
        }
        // Determinism: park the caret at the END (EM_SETSEL end/end) —
        // post-WM_SETTEXT caret placement is not contractual.
        let end = text.encode_utf16().count();
        unsafe {
            SendMessageTimeoutW(
                edit,
                0x00B1, // EM_SETSEL (raw const; the test crate lacks the Controls feature)
                WPARAM(end),
                LPARAM(end as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            );
        }
        std::thread::sleep(Duration::from_millis(300)); // EN_CHANGE routing
    };
    let get_text = || -> String {
        let mut buf = [0u16; 4096];
        unsafe {
            let _ = SendMessageTimeoutW(
                edit,
                0x000D, // WM_GETTEXT
                WPARAM(buf.len()),
                LPARAM(buf.as_mut_ptr() as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            );
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        String::from_utf16_lossy(&buf[..len])
    };
    // --- leg1: `>` state, mixed break shapes ---
    set_text(">");
    zr_win::shell::clipboard_write_text("echo one\r\necho two\recho three")
        .expect("clipboard fixture written");
    unsafe {
        let _ = PostMessageW(Some(edit), WM_PASTE, WPARAM(0), LPARAM(0));
    }
    let ok1 = wait_until(Duration::from_secs(4), || get_text().contains(sep));
    let buffer1 = get_text();
    assert!(
        ok1,
        "D: `>`-state paste must convert breaks (buffer {buffer1:?}) — positive control: pre-fix this is the truncated \">echo one\""
    );
    assert_eq!(
        buffer1,
        format!(">echo one{sep}echo two{sep}echo three"),
        "D: whole script must land at once, separator-joined, caret after `>`"
    );
    // The single split chain (zr-core cmd) sees exactly 3 commands.
    let script = buffer1.trim_start_matches('>').to_string();
    assert!(
        zr_core::provider::cmd::is_multiline(&script),
        "split chain must treat the buffer as a script"
    );
    let lines = script.replace(sep, "\n").lines().count();
    assert_eq!(lines, 3, "split chain command count (D#3)");
    // --- leg2: plain search state keeps the FIRST LINE (D#2 pin) ---
    set_text("findme");
    zr_win::shell::clipboard_write_text("x\ny").expect("clipboard fixture 2");
    unsafe {
        let _ = PostMessageW(Some(edit), WM_PASTE, WPARAM(0), LPARAM(0));
    }
    std::thread::sleep(Duration::from_millis(400));
    let buffer2 = get_text();
    assert_eq!(
        buffer2, "findmex",
        "D#2: non-`>` paste must keep native first-line truncation (no conversion)"
    );
    // --- leg3: no CF_UNICODETEXT on the clipboard => safe native no-op ---
    set_text(">");
    unsafe {
        use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard};
        if OpenClipboard(None).is_ok() {
            let _ = EmptyClipboard();
            let _ = CloseClipboard();
        }
    }
    unsafe {
        let _ = PostMessageW(Some(edit), WM_PASTE, WPARAM(0), LPARAM(0));
    }
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(
        get_text(),
        ">",
        "non-text clipboard must be a no-op (never junk)"
    );
    assert!(
        send_probe(main, WM_APP_PROBE_VISIBLE, 2000).is_some(),
        "D#3 safety: the UI thread survived the paste matrix"
    );
    // Best-effort user-clipboard restore (text formats only, declared).
    if let Some(text) = saved {
        let _ = zr_win::shell::clipboard_write_text(&text);
    }
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------
// Measured regression cases.
// ---------------------------------------------------------------------------

#[test]
#[ignore]
fn m24a_settings_memory_gdi_regression() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24a-mem");
    let ns = unique_namespace(&root, "mem");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    write_settings_config(&appdata, "F20");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    // Let the startup settle (tray, icons warm) AND require the icon cache
    // to be STABLE before sampling the GDI baseline (the first M24a run
    // raced the lazy icon build; a drifting cache invalidates the delta).
    std::thread::sleep(Duration::from_secs(6));
    let icon_probe =
        || -> usize { send_probe(main, WM_APP_PROBE_ICONS, 500).expect("icon probe reply") };
    assert!(
        wait_until(Duration::from_secs(30), || icon_probe() == icon_probe()),
        "icon cache must settle before the GDI baseline"
    );
    // Warm-up cycle (round-21 fix run): the FIRST owner-draw settings window
    // primes one-time process GDI caches (+3 measured: font-fallback/button
    // draw state — a second cycle stays flat, so it is a cache, not a
    // leak). Sampling after the warm cycle keeps the <=+2 LEAK budget exact.
    post_wm_command(main, CMD_SETTINGS, 0);
    let warm = wait_settings(pid);
    std::thread::sleep(Duration::from_millis(600));
    unsafe {
        let _ = PostMessageW(Some(warm), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    assert!(
        wait_until(Duration::from_secs(5), || !alive(warm)),
        "warm-up window must close"
    );
    std::thread::sleep(Duration::from_millis(800));
    let (gdi0, user0) = gui_counts(pid);
    let ws0 = working_set_bytes(pid);
    let pb0 = private_bytes(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    std::thread::sleep(Duration::from_millis(800));
    let (gdi1, user1) = gui_counts(pid);
    let ws1 = working_set_bytes(pid);
    let pb1 = private_bytes(pid);
    println!(
        "m24af-while: gdi {gdi0}->{gdi1} user {user0}->{user1} ws {:.2}->{:.2}MB pb {:.2}->{:.2}MB (pb-delta {:+.2}MB)",
        ws0 as f64 / 1_048_576.0,
        ws1 as f64 / 1_048_576.0,
        pb0 as f64 / 1_048_576.0,
        pb1 as f64 / 1_048_576.0,
        (pb1 as f64 - pb0 as f64) / 1_048_576.0,
    );
    // Owner-draw proof: every control paints through WM_DRAWITEM with
    // per-call pens/brushes freed inside the handler; the only persistent
    // surface brush is the one in SettingsState (deleted on WM_DESTROY).
    unsafe {
        let _ = PostMessageW(Some(settings), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    assert!(
        wait_until(Duration::from_secs(5), || !alive(settings)),
        "settings window must close"
    );
    std::thread::sleep(Duration::from_millis(800));
    let (gdi2, user2) = gui_counts(pid);
    let ws2 = working_set_bytes(pid);
    let pb2 = private_bytes(pid);
    println!(
        "m24af-after: gdi {gdi0}->{gdi2} (+{}) user {user0}->{user2} (+{}) ws {:+.2}MB pb {:+.2}MB",
        gdi2 as i64 - gdi0 as i64,
        user2 as i64 - user0 as i64,
        (ws2 as f64 - ws0 as f64) / 1_048_576.0,
        (pb2 as f64 - pb0 as f64) / 1_048_576.0,
    );
    assert!(
        gdi2 as i64 <= gdi0 as i64 + 2,
        "GDI handles must return to baseline after closing: {gdi0} -> {gdi2}"
    );
    assert!(
        user2 as i64 <= user0 as i64 + 2,
        "USER handles must return to baseline after closing: {user0} -> {user2}"
    );
    assert!(
        pb1.saturating_sub(pb0) < 16 * 1_048_576,
        "settings window private-bytes spike too large: {} -> {}",
        pb0,
        pb1
    );
    assert!(find_settings_windows(pid).is_empty(), "no orphan window");
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24a_settings_window_dies_with_the_main_instance() {
    // Tray exit path while settings is open: WM_DESTROY must tear the
    // modeless window down BEFORE the UiContext goes away (close_live hook).
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24a-exit");
    let ns = unique_namespace(&root, "exit");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    write_settings_config(&appdata, "F20");
    let mut child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    // CMD_EXIT = 2 (tray menu) — posts the destroy chain.
    post_wm_command(main, zr_win::tray::CMD_EXIT, 0);
    let exited = wait_until(Duration::from_secs(8), || {
        child.child.try_wait().expect("try_wait").is_some()
    });
    assert!(exited, "instance must exit through the tray command");
    let status: Option<ExitStatus> = child.child.try_wait().expect("status");
    assert!(status.map(|s| s.success()).unwrap_or(false), "clean exit");
    assert!(
        !alive(settings),
        "settings window must not outlive the main window"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24afix4_physical_chords_insert_bare_enter_executes() {
    // Round-24 E1 gated legs (silent window; real keybd_event injection — the
    // m24a-lang fallback precedent). Since fix4 the DECISION reads only the
    // realtime async modifier state, so POSTED chords can no longer steer the
    // Newline branch (the in-process m19x3 probe now asserts the inverse: a
    // stuck latch must NEVER veto). The「两 Enter 键各插且只插一个 NBSP」
    // promise therefore MOVES here, onto the physical route:
    //   leg1 physical Shift+Enter in `>` state => EXACTLY one U+00A0 appended,
    //        zero raw breaks (regression pin — the promise was held pre-fix
    //        too, so this leg protects the decision-source change).
    //   leg2 physical Alt+Enter (WM_SYSKEYDOWN lane) => likewise exactly one.
    //   leg3 the E1 shape, POSTED through the real cross-process funnel
    //        (same-path discipline: PostMessage delivers the very messages the
    //        OS delivers — the subclass arm cannot tell them apart, proven by
    //        the round-23 D paste legs): PostMessage WM_KEYDOWN(VK_SHIFT) to
    //        the EDIT (arms BOTH the mirror latch and the per-thread
    //        GetKeyState), then post WM_ACTIVATE/WA_INACTIVE (the real
    //        focus-loss hide funnel), re-summon via WM_APP_SHOW, then a BARE
    //        Enter (KEYDOWN/CHAR/KEYUP RETURN) — the shift WM_KEYUP is never
    //        delivered, exactly the user's leak. POSITIVE CONTROL: pre-fix
    //        the stuck latch/thread-state OR-vetoed the branch => NBSP
    //        inserted and the popup stayed visible = RED here. Post-fix the
    //        Enter must EXECUTE: the popup hides and no separator appears.
    // The fixture pins cmd.show_console=false so the execute leg never flashes
    // a console window during the silent-window run.
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24afix4-enter");
    let ns = unique_namespace(&root, "enter");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    std::fs::write(
        &config,
        format!(
            "{}\r\n[cmd]\r\nshow_console = false\r\n",
            std::fs::read_to_string(&config).expect("read config")
        ),
    )
    .expect("config cmd leg");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    let edit =
        unsafe { FindWindowExW(Some(main), None, w!("EDIT"), PCWSTR::null()) }.unwrap_or_default();
    assert!(!edit.0.is_null(), "the popup must own its EDIT child");
    let sep = '\u{00A0}';
    let visible = || unsafe { IsWindowVisible(main) }.as_bool();
    let get_text = || -> String {
        let mut buf = [0u16; 4096];
        unsafe {
            let _ = SendMessageTimeoutW(
                edit,
                0x000D, // WM_GETTEXT
                WPARAM(buf.len()),
                LPARAM(buf.as_mut_ptr() as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            );
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        String::from_utf16_lossy(&buf[..len])
    };
    let set_text = |text: &str| {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            SendMessageTimeoutW(
                edit,
                0x000C, // WM_SETTEXT
                WPARAM(0),
                LPARAM(wide.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            );
        }
        let end = text.encode_utf16().count();
        unsafe {
            SendMessageTimeoutW(
                edit,
                0x00B1, // EM_SETSEL end/end — caret placement is not contractual
                WPARAM(end),
                LPARAM(end as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            );
        }
        // Round-24 race lessons (final run): WM_APP_SHOW processing (show_popup
        // re-applies the stored input text after refresh_snapshot work) can
        // land AFTER a blind fixture write — legs must (a) only post a SHOW
        // when the popup is actually hidden and (b) insist the text is STABLE
        // across a settle window, rewriting if the echo clobbers it.
        let want = text.to_string();
        let mut landed = false;
        for _ in 0..3 {
            if wait_until(Duration::from_secs(3), || {
                if get_text() != want {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(150));
                get_text() == want
            }) {
                landed = true;
                break;
            }
            let wide2: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            unsafe {
                SendMessageTimeoutW(
                    edit,
                    0x000C,
                    WPARAM(0),
                    LPARAM(wide2.as_ptr() as isize),
                    SMTO_ABORTIFHUNG,
                    2000,
                    None,
                );
                let end2 = text.encode_utf16().count();
                SendMessageTimeoutW(
                    edit,
                    0x00B1,
                    WPARAM(end2),
                    LPARAM(end2 as isize),
                    SMTO_ABORTIFHUNG,
                    2000,
                    None,
                );
            }
        }
        assert!(
            landed,
            "fixture text must land AND survive the re-apply drain (buffer {:?})",
            get_text()
        );
    };
    let scene = || {
        format!(
            "fg={:?} main_visible={} edit_alive={}",
            unsafe { GetForegroundWindow() }.0,
            visible(),
            unsafe { IsWindow(Some(edit)) }.as_bool(),
        )
    };
    let tap = |vk: VIRTUAL_KEY, down: bool| unsafe {
        keybd_event(
            vk.0 as u8,
            0,
            if down {
                Default::default()
            } else {
                KEYEVENTF_KEYUP
            },
            0,
        );
        std::thread::sleep(Duration::from_millis(60));
    };
    let chord = |modifier: VIRTUAL_KEY| {
        tap(modifier, true);
        tap(VK_RETURN, true);
        tap(VK_RETURN, false);
        tap(modifier, false);
    };
    let raise = || {
        // Only post a SHOW when actually hidden — every WM_APP_SHOW re-plays
        // show_popup's input-text re-apply, a pure clobber risk for a leg that
        // is already on screen.
        if !visible() {
            let _ = unsafe { PostMessageW(Some(main), WM_APP_SHOW, WPARAM(0), LPARAM(0)) };
        }
        assert!(
            wait_until(Duration::from_secs(3), visible),
            "E1 gated: popup must be visible for injected keys ({})",
            scene()
        );
        assert!(
            force_foreground(main),
            "E1 gated: popup must hold FOREGROUND for injected keys ({})",
            scene()
        );
    };
    // --- leg1: physical Shift+Enter inserts EXACTLY one separator ---
    raise();
    set_text(">echo one");
    chord(VK_SHIFT);
    let landed1 = |buf: &str| buf == format!(">echo one{sep}");
    if !wait_until(Duration::from_secs(4), || landed1(&get_text())) {
        // One retry: the chord may have raced a foreground blip.
        raise();
        set_text(">echo one");
        chord(VK_SHIFT);
    }
    let b1 = get_text();
    assert!(
        landed1(&b1),
        "E1 reg#1: physical Shift+Enter in `>` must insert EXACTLY one U+00A0 (buffer {b1:?}; {})",
        scene()
    );
    assert!(
        !b1.contains(['\r', '\n']),
        "E1 reg#1: no raw break may enter the buffer (buffer {b1:?})"
    );
    // --- leg2: physical Alt+Enter (SYSKEYDOWN lane) likewise exactly one ---
    raise();
    set_text(">echo two");
    chord(VK_MENU);
    let landed2 = |buf: &str| buf == format!(">echo two{sep}");
    if !wait_until(Duration::from_secs(4), || landed2(&get_text())) {
        raise();
        set_text(">echo two");
        chord(VK_MENU);
    }
    let b2 = get_text();
    assert!(
        landed2(&b2),
        "E1 reg#2: physical Alt+Enter in `>` must insert EXACTLY one U+00A0 (buffer {b2:?}; {})",
        scene()
    );
    assert!(
        !b2.contains(['\r', '\n']),
        "E1 reg#2: no raw break may enter the buffer (buffer {b2:?})"
    );
    // --- leg3: the E1 leak shape must EXECUTE, never insert ---
    set_text(">echo zlfix4");
    post_key(edit, WM_KEYDOWN, VK_SHIFT.0 as u32); // arms latch + thread state
    let _ = unsafe { PostMessageW(Some(main), WM_ACTIVATE, WPARAM(0), LPARAM(0)) }; // WA_INACTIVE -> hide_popup
    assert!(
        wait_until(Duration::from_secs(4), || !visible()),
        "E1 scene: posted WA_INACTIVE must hide the popup mid-chord ({})",
        scene()
    );
    // The shift WM_KEYUP is NEVER delivered — exactly the user's leak.
    let _ = unsafe { PostMessageW(Some(main), WM_APP_SHOW, WPARAM(0), LPARAM(0)) };
    assert!(
        wait_until(Duration::from_secs(4), visible),
        "E1 scene: re-summon must show the popup ({})",
        scene()
    );
    post_key(edit, WM_KEYDOWN, VK_RETURN.0 as u32);
    post_key(edit, WM_CHAR, 13);
    post_key(edit, WM_KEYUP, VK_RETURN.0 as u32);
    let executed = wait_until(Duration::from_secs(6), || !visible());
    let b3 = get_text();
    assert!(
        executed,
        "E1: bare Enter after a lost Shift keyup must EXECUTE, not insert — pre-fix the stuck latch/thread GetKeyState vetoed it into a separator (POSITIVE CONTROL). buffer {b3:?}; {}",
        scene()
    );
    assert!(
        !b3.contains(sep) && !b3.contains(['\r', '\n']),
        "E1: the rescued Enter must leave no separator behind (buffer {b3:?})"
    );
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24c_levels_probe_roundtrip_and_hints() {
    // C1/C2 (silent window): the four level selectors seed to the NEAREST
    // level of legacy values, NEVER rewrite the disk by themselves, hint on
    // the status line (off-level + retired keys), and a menu pick commits one
    // EXACT level string — probe<->disk self-consistency. Comments and the
    // retired line stay put (writer WARNs, never edits them).
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24c-levels");
    let ns = unique_namespace(&root, "lvl");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    std::fs::write(
        &config,
        format!(
            "{}\r\n[ui]\r\nwidth_ratio = 0.55\r\nbox_height = 60\r\n",
            std::fs::read_to_string(&config).expect("read seeded config")
        ),
    )
    .expect("seed off-level width + retired box_height");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    let status = wait_child(settings, ID_STATUS, "status line");
    let cfg_text = || std::fs::read_to_string(&config).expect("read config");
    let probe_levels = || -> Option<[i32; 4]> {
        send_probe(settings, zr_win::settings::WM_APP_PROBE_LEVELS, 2000)
            .map(|v| [0i32, 1, 2, 3].map(|k| ((v as i32) >> (8 * k)) & 0xFF))
    };
    // Factory top/total/font are exact levels; 0.55 shows NEAREST (0.50).
    let seeded = wait_until(Duration::from_secs(6), || {
        probe_levels() == Some([1, 1, 1, 1])
    });
    let lv = probe_levels();
    assert!(seeded, "C1: selectors must seed [1,1,1,1]; got {lv:?}");
    let early = cfg_text();
    assert!(
        early.contains("width_ratio = 0.55") && early.contains("box_height = 60"),
        "C1/C2: opening the window must NOT rewrite legacy values: {early}"
    );
    let st = wait_until(Duration::from_secs(4), || {
        let t = title_of(status);
        (t.contains("档位") || t.contains("off-level"))
            && (t.contains("已废弃") || t.contains("retired"))
    });
    let hint = title_of(status);
    assert!(
        st,
        "C1/C2: the status line must carry BOTH hints (level + retired): {hint:?}"
    );
    // Drive one selector: click -> menu -> `downs` x DOWN -> ENTER.
    let drive = |btn: HWND, downs: usize| {
        let _ = force_foreground(settings);
        click_button(btn);
        if wait_until(Duration::from_secs(4), || !find_menus(pid).is_empty())
            && let Some(menu) = find_menus(pid).first()
        {
            for _ in 0..downs {
                post_key(*menu, WM_KEYDOWN, VK_DOWN.0 as u32);
                post_key(*menu, WM_KEYUP, VK_DOWN.0 as u32);
                std::thread::sleep(Duration::from_millis(150));
            }
            post_key(*menu, WM_KEYDOWN, VK_RETURN.0 as u32);
            post_key(*menu, WM_KEYUP, VK_RETURN.0 as u32);
            std::thread::sleep(Duration::from_millis(300));
        }
    };
    let width_btn = wait_child(settings, ID_COMBO_WIDTH, "width level button");
    // M24d 改锦不改义: the four level selectors live on the 外观 tab —
    // activate it before driving any menu (the disk semantics are unchanged).
    switch_tab_to(settings, 1, ID_COMBO_WIDTH);
    let disk_width_idx = || -> Option<usize> {
        let t = cfg_text();
        [("0.25", 0usize), ("0.50", 1), ("0.75", 2), ("1.00", 3)]
            .into_iter()
            .find(|(v, _)| t.contains(&format!("width_ratio = {v}")))
            .map(|(_, i)| i)
    };
    // The menu highlight start is environment-shaped (language-case
    // precedent): sweep 1..=3 DOWNs until SOME level lands. The hard
    // contract is not WHICH row first, but disk ∈ level set AND probe==disk.
    let mut landed = None;
    for downs in [1usize, 2, 3, 1, 2, 3] {
        drive(width_btn, downs);
        if let Some(i) = wait_until_res(Duration::from_secs(3), disk_width_idx) {
            landed = Some(i);
            break;
        }
        if let Some(stale) = find_menus(pid).first() {
            post_key(*stale, WM_KEYDOWN, VK_ESCAPE.0 as u32);
            post_key(*stale, WM_KEYUP, VK_ESCAPE.0 as u32);
            let _ = wait_until(Duration::from_secs(3), || find_menus(pid).is_empty());
        }
    }
    let wi = landed.expect("C1: a width menu pick must land SOME level string");
    let after = cfg_text();
    assert!(after.contains("# owner comment header"), "comments lost");
    assert!(
        after.contains("hide_on_focus_loss = true"),
        "other sections must survive"
    );
    assert!(
        after.contains("box_height = 60"),
        "C2: the retired line is WARNED about, never silently removed: {after}"
    );
    let lv = probe_levels().expect("levels probe after width commit");
    assert_eq!(
        lv[0] as usize, wi,
        "C1: probe width index must equal the DISK level ({wi})"
    );
    // Font knob through the same funnel.
    let font_btn = wait_child(settings, ID_COMBO_FONT, "font level button");
    let disk_font_idx = || -> Option<usize> {
        let t = cfg_text();
        [("14", 0usize), ("18", 1), ("22", 2), ("28", 3)]
            .into_iter()
            .find(|(v, _)| t.contains(&format!("font_size = {v}")))
            .map(|(_, i)| i)
    };
    let mut flanded = None;
    for downs in [1usize, 2, 3, 1, 2, 3] {
        drive(font_btn, downs);
        if let Some(i) = wait_until_res(Duration::from_secs(3), disk_font_idx) {
            flanded = Some(i);
            break;
        }
        if let Some(stale) = find_menus(pid).first() {
            post_key(*stale, WM_KEYDOWN, VK_ESCAPE.0 as u32);
            post_key(*stale, WM_KEYUP, VK_ESCAPE.0 as u32);
            let _ = wait_until(Duration::from_secs(3), || find_menus(pid).is_empty());
        }
    }
    let fi = flanded.expect("C2: a font menu pick must land SOME level string");
    let lv = probe_levels().expect("levels probe after font commit");
    assert_eq!(
        lv[3] as usize, fi,
        "C2: probe font index must equal the DISK level ({fi})"
    );
    // Writer-side retired WARN rode the same commit (visible, never silent).
    let log = appdata
        .join("ZeroLaunch")
        .join("logs")
        .join("zerolaunch.log");
    let warned = wait_until(Duration::from_secs(4), || {
        std::fs::read_to_string(&log)
            .map(|t| t.contains("config still carries retired ui.box_height"))
            .unwrap_or(false)
    });
    let log_text = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        warned,
        "C2: the in-place writer must WARN once about the retired line; tail {log_text:?}"
    );
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24cf2_visible_clamp_and_three_top_levels() {
    // M24c-fix (silent window). Seeds the legacy SUM-BREAKING pair
    // (top 0.45 + total 0.60 = 1.05) — the exact shape whose old cross-key
    // chain produced the round-28 静默跳档 trio (45→25 / 60→40 / 30→40):
    //   * faces: top snaps to the nearest LEGAL level 35 (the 45% row is
    //     gone from the selector), total shows the EFFECTIVE 40 (the sum
    //     guard), and the file is NEVER rewritten by opening;
    //   * the top selector walks PAST its end and clamps at 35 — the retired
    //     45% is unreachable (F1 value domain, landing-probe form);
    //   * clamp leg: picking total 60 lands `0.60` on disk, the effective
    //     total stays 40 — the status line MUST announce 「受屏幕限制已调整为
    //     40%」 (F2: 禁止静默改值; the old code silently re-seeded 60→40).
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24cf2-clamp");
    let ns = unique_namespace(&root, "clamp");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    std::fs::write(
        &config,
        format!(
            "{}\r\n[ui]\r\ntop_ratio = 0.45\r\ntotal_height_ratio = 0.60\r\n",
            std::fs::read_to_string(&config).expect("read seeded config")
        ),
    )
    .expect("seed the legacy sum-breaking pair");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    let status = wait_child(settings, ID_STATUS, "status line");
    let cfg_text = || std::fs::read_to_string(&config).expect("read config");
    let probe_levels = || -> Option<[i32; 4]> {
        send_probe(settings, zr_win::settings::WM_APP_PROBE_LEVELS, 2000)
            .map(|v| [0i32, 1, 2, 3].map(|k| ((v as i32) >> (8 * k)) & 0xFF))
    };
    // Adopted faces: [width 50->1, top 0.45->35%=2, total effective 0.40->1,
    // font 18->1]. The OLD build seeds [1,1,1,1] here (the 45→25 jump).
    let seeded = wait_until(Duration::from_secs(6), || {
        probe_levels() == Some([1, 2, 1, 1])
    });
    let lv = probe_levels();
    assert!(
        seeded,
        "F1/F2: faces must seed [1,2,1,1] (nearest 35 + effective 40); got {lv:?}"
    );
    let early = cfg_text();
    assert!(
        early.contains("top_ratio = 0.45") && early.contains("total_height_ratio = 0.60"),
        "F1: opening the window must NOT rewrite the legacy pair: {early}"
    );
    let hinted = wait_until(Duration::from_secs(4), || {
        let t = title_of(status);
        t.contains("档位") || t.contains("off-level")
    });
    assert!(
        hinted,
        "F1: the off-level hint must ride the status line: {:?}",
        title_of(status)
    );
    // M24c-fix2/G2 (先红): the same hint must ride the RED channel — the
    // existing status_error probe answers 1 while 「不在档位上」 shows.
    let flagged = wait_until(Duration::from_secs(4), || {
        send_probe(settings, zr_win::settings::WM_APP_PROBE_STATUS_ERR, 1000) == Some(1)
    });
    let flag = send_probe(settings, zr_win::settings::WM_APP_PROBE_STATUS_ERR, 1000);
    assert!(
        flagged,
        "G2: the off-level hint must be ERROR-class (red), probe got {flag:?}"
    );
    // Clamp leg (FIRST — it needs the legacy 0.45 still on disk): pick
    // total 60 (idx 3 => DOWN x4 under the first-key menu model). Disk keeps
    // 0.60; the effective total stays 0.40 AND the status line MUST announce
    // the adjustment (禁止静默改值).
    // M24d 改锦不改义: clamp + top-walk legs drive the 外观 tab selectors —
    // one page activation before the first menu click.
    switch_tab_to(settings, 1, ID_COMBO_TOTAL);
    let total_btn = wait_child(settings, ID_COMBO_TOTAL, "total level button");
    let mut landed = false;
    for downs in [4usize, 5, 4] {
        let _ = force_foreground(settings);
        click_button(total_btn);
        if wait_until(Duration::from_secs(4), || !find_menus(pid).is_empty())
            && let Some(menu) = find_menus(pid).first()
        {
            for _ in 0..downs {
                post_key(*menu, WM_KEYDOWN, VK_DOWN.0 as u32);
                post_key(*menu, WM_KEYUP, VK_DOWN.0 as u32);
                std::thread::sleep(Duration::from_millis(150));
            }
            post_key(*menu, WM_KEYDOWN, VK_RETURN.0 as u32);
            post_key(*menu, WM_KEYUP, VK_RETURN.0 as u32);
            std::thread::sleep(Duration::from_millis(300));
        }
        if wait_until(Duration::from_secs(3), || {
            cfg_text().contains("total_height_ratio = 0.60")
        }) {
            landed = true;
            break;
        }
        if let Some(stale) = find_menus(pid).first() {
            post_key(*stale, WM_KEYDOWN, VK_ESCAPE.0 as u32);
            post_key(*stale, WM_KEYUP, VK_ESCAPE.0 as u32);
            let _ = wait_until(Duration::from_secs(3), || find_menus(pid).is_empty());
        }
    }
    assert!(
        landed,
        "F2: a total menu pick must land the 0.60 level on disk; config={}",
        cfg_text()
    );
    let announced = wait_until(Duration::from_secs(4), || {
        let t = title_of(status);
        (t.contains("已调整") || t.to_lowercase().contains("adjusted")) && t.contains("40%")
    });
    let st = title_of(status);
    assert!(
        announced,
        "F2: the sum clamp MUST be announced on the status line (禁止静默改值); got {st:?}"
    );
    // G2: the clamp announcement is the same ERROR-class family.
    let cflag = send_probe(settings, zr_win::settings::WM_APP_PROBE_STATUS_ERR, 1000);
    assert_eq!(
        cflag,
        Some(1),
        "G2: the clamp announcement must be red (status_error class)"
    );
    let lv = probe_levels().expect("levels probe after the clamp leg");
    assert_eq!(
        lv[2], 1,
        "F2: the total face snaps to the EFFECTIVE 40% level, not the picked 60"
    );
    // F1 value-domain leg (OS facts: GetMenu is empty on #32768 popups here
    // AND the tracked highlight WRAPS past the last row — new build note):
    // the row count is proven through the LANDINGS instead. 3 DOWNs (and 6,
    // one full wrap cycle later) both sit on the LAST row; with the OLD
    // four-level menu that row was 45% and it is now unreachable — while the
    // pick on the orthogonal set can only be 0.35. Fixing top to 0.35 also
    // makes (0.35, 0.60)=0.95 legal, so the total face RECOVERS to 60.
    let top_btn = wait_child(settings, ID_COMBO_TOP, "top level button");
    let mut hit35 = false;
    for downs in [3usize, 6, 3] {
        let _ = force_foreground(settings);
        click_button(top_btn);
        if wait_until(Duration::from_secs(4), || !find_menus(pid).is_empty())
            && let Some(menu) = find_menus(pid).first()
        {
            for _ in 0..downs {
                post_key(*menu, WM_KEYDOWN, VK_DOWN.0 as u32);
                post_key(*menu, WM_KEYUP, VK_DOWN.0 as u32);
                std::thread::sleep(Duration::from_millis(150));
            }
            post_key(*menu, WM_KEYDOWN, VK_RETURN.0 as u32);
            post_key(*menu, WM_KEYUP, VK_RETURN.0 as u32);
            std::thread::sleep(Duration::from_millis(300));
        }
        if wait_until(Duration::from_secs(3), || {
            cfg_text().contains("top_ratio = 0.35")
        }) {
            hit35 = true;
            break;
        }
        if let Some(stale) = find_menus(pid).first() {
            post_key(*stale, WM_KEYDOWN, VK_ESCAPE.0 as u32);
            post_key(*stale, WM_KEYUP, VK_ESCAPE.0 as u32);
            let _ = wait_until(Duration::from_secs(3), || find_menus(pid).is_empty());
        }
    }
    let after_top = cfg_text();
    assert!(
        hit35,
        "F1: walking past the end must clamp at the last legal 35%; config={after_top}"
    );
    assert!(
        !after_top.contains("top_ratio = 0.45"),
        "F1: the retired 45% must be UNreachable from the selector; config={after_top}"
    );
    let lv = probe_levels().expect("probe after the top walk-past leg");
    assert_eq!(
        lv,
        [1, 2, 3, 1],
        "F1/F2: after the top fix the grid is legal — faces = [50%,35%,60%,18px]"
    );
    // G2 tail: a clean legal pick returns the row to the INFO class.
    let oflag = send_probe(settings, zr_win::settings::WM_APP_PROBE_STATUS_ERR, 1000);
    assert_eq!(
        oflag,
        Some(0),
        "G2: after the legal grid the status line must leave the red class"
    );
    let after = cfg_text();
    assert!(
        after.contains("total_height_ratio = 0.60") && after.contains("top_ratio = 0.35"),
        "F2: the writer keeps the picked values on disk (never silently tampered); got {after}"
    );
    assert!(
        after.contains("# owner comment header"),
        "comments must survive the clamp leg"
    );
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

/// wait_until for a value-producing probe (the sweep helper above).
fn wait_until_res<T: Clone>(timeout: Duration, mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(v) = probe() {
            return Some(v);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore]
fn m24b_hotkey_invalid_rollback_and_enter_commit() {
    // S2/S5: both commit triggers (EN_KILLFOCUS + subclass ENTER) run the
    // TRY-FIRST funnel. The invalid shape (F25 > F24 cap) must (a) show the
    // bilingual invalid text on the status line (M24b-fix short sentences:
    // zh 「热键格式无效…」/ en 「Invalid hotkey format…」) and (b) leave the
    // file VERBATIM (rollback = never written). A valid
    // retype lands via ENTER (subclass path), then the restore lands via
    // focus loss (standard path) — both trigger shapes exercised.
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24b-hotkey");
    let ns = unique_namespace(&root, "hk");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    let edit = wait_child(settings, ID_EDIT_HOTKEY, "hotkey edit");
    let status = wait_child(settings, ID_STATUS, "status line");
    let set_hotkey = |text: &str| {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            SendMessageTimeoutW(
                edit,
                0x000C, // WM_SETTEXT
                WPARAM(0),
                LPARAM(wide.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            );
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    let status_text = || title_of(status);
    let cfg_text = || std::fs::read_to_string(&config).expect("read config");
    // --- invalid shape: F25 beyond the cap ---
    set_hotkey("Alt+F25");
    post_wm_command(settings, ID_EDIT_HOTKEY, EN_KILLFOCUS_CODE);
    let shown = wait_until(Duration::from_secs(3), || {
        let t = status_text();
        t.contains("格式无效") || t.contains("Invalid hotkey format")
    });
    let st = status_text();
    assert!(
        shown,
        "S2: the invalid format must show the short bilingual hint (status {st:?})"
    );
    assert!(
        cfg_text().contains("binding = \"F20\""),
        "S2: invalid input must NOT reach the disk: {}",
        cfg_text()
    );
    // --- valid via ENTER (subclass forward; focus stays) ---
    set_hotkey("Alt+F21");
    post_key(edit, WM_KEYDOWN, VK_RETURN.0 as u32);
    let ok21 = wait_until(Duration::from_secs(5), || {
        cfg_text().contains("binding = \"Alt+F21\"")
    });
    assert!(
        ok21,
        "S2: ENTER must commit a registerable chord through the try-first funnel: {}",
        cfg_text()
    );
    // --- restore via EN_KILLFOCUS (standard path) ---
    // NOTE the fixture seed `binding = "F20"` is itself an INVALID chord
    // (no modifier — the instance logs the refusal and runs un-registered;
    // the project's exclusive test band is Ctrl+Alt+Shift+F13..F26). The
    // restore therefore targets a LEGAL member of that band, not "F20".
    set_hotkey("Ctrl+Alt+Shift+F20");
    post_wm_command(settings, ID_EDIT_HOTKEY, EN_KILLFOCUS_CODE);
    let back = wait_until(Duration::from_secs(5), || {
        cfg_text().contains("binding = \"Ctrl+Alt+Shift+F20\"")
    });
    assert!(
        back,
        "S2: focus-loss commit must land (fixture restored): {}",
        cfg_text()
    );
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24b_shell_preset_pair_missing_exe_and_liveness() {
    // S1/S5: the preset button writes the (executable, arguments) PAIR; a
    // missing absolute exe SAVES as typed with the verbatim warning (选错
    // 不兜底), the run against it must neither crash the instance nor hang
    // the UI (activate closes the popup, the process stays alive), and the
    // preset restore puts the factory pair back.
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24b-shell");
    let ns = unique_namespace(&root, "sh");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    let mut child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    // M24d 改锦不改义: the shell preset/exe/args rows live on the 命令行 tab.
    switch_tab_to(settings, 2, ID_EDIT_SHELL_EXE);
    let exe_edit = wait_child(settings, ID_EDIT_SHELL_EXE, "shell exe edit");
    let status = wait_child(settings, ID_STATUS, "status line");
    let cfg_text = || std::fs::read_to_string(&config).expect("read config");
    let set_edit = |hwnd: HWND, text: &str| {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            SendMessageTimeoutW(
                hwnd,
                0x000C,
                WPARAM(0),
                LPARAM(wide.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            );
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    // --- missing absolute exe: saved AS TYPED + visible warning ---
    // M24c/C4: the factory cmd preset LOCKS the shell edits — the typing leg
    // must switch to 自定义 first (the lock itself is gated by
    // `m24c_shell_preset_lock_and_custom_edit`; here only the unlock drive).
    let preset_btn = wait_child(settings, ID_COMBO_PRESET, "preset button");
    let args_edit0 = wait_child(settings, ID_EDIT_SHELL_ARGS, "shell args edit (unlock leg)");
    let mut unlocked = false;
    // 自定义 = row 2 under the loop-consume math (N downs -> row N-1).
    for downs in [3usize, 4, 3] {
        let _ = force_foreground(settings);
        click_button(preset_btn);
        if wait_until(Duration::from_secs(4), || !find_menus(pid).is_empty())
            && let Some(menu) = find_menus(pid).first()
        {
            for _ in 0..downs {
                post_key(*menu, WM_KEYDOWN, VK_DOWN.0 as u32);
                post_key(*menu, WM_KEYUP, VK_DOWN.0 as u32);
                std::thread::sleep(Duration::from_millis(150));
            }
            post_key(*menu, WM_KEYDOWN, VK_RETURN.0 as u32);
            post_key(*menu, WM_KEYUP, VK_RETURN.0 as u32);
        }
        if wait_until(Duration::from_secs(4), || {
            unsafe { IsWindowEnabled(exe_edit) }.as_bool()
                && unsafe { IsWindowEnabled(args_edit0) }.as_bool()
        }) {
            unlocked = true;
            break;
        }
        if let Some(stale) = find_menus(pid).first() {
            post_key(*stale, WM_KEYDOWN, VK_ESCAPE.0 as u32);
            post_key(*stale, WM_KEYUP, VK_ESCAPE.0 as u32);
            let _ = wait_until(Duration::from_secs(3), || find_menus(pid).is_empty());
        }
    }
    assert!(unlocked, "C4: 自定义 must unlock the typing leg");
    set_edit(exe_edit, "D:\\zl-no-such-dir\\ghost.exe");
    post_wm_command(settings, ID_EDIT_SHELL_EXE, EN_KILLFOCUS_CODE);
    // Round-26 hardening: the disk write and the status line are TWO steps on
    // the commit path (apply_kv hops to the main thread, status_raw follows)
    // — wait for both, never race the warning text.
    let pair = wait_until(Duration::from_secs(4), || {
        let t = cfg_text();
        let saved_now = t.contains("executable = \"D:\\\\zl-no-such-dir\\\\ghost.exe\"")
            || t.contains("executable = 'D:\\zl-no-such-dir\\ghost.exe'");
        let st = title_of(status);
        saved_now && (st.contains("不存在") || st.contains("does not exist"))
    });
    let t = cfg_text();
    let saved = t.contains("executable = \"D:\\\\zl-no-such-dir\\\\ghost.exe\"")
        || t.contains("executable = 'D:\\zl-no-such-dir\\ghost.exe'");
    let _ = pair;
    let st = title_of(status);
    assert!(
        saved,
        "S1: the missing exe must be SAVED verbatim (no smart reject): {}",
        cfg_text()
    );
    assert!(
        st.contains("不存在") || st.contains("does not exist"),
        "S1: the status line must carry the missing-exe warning (status {st:?})"
    );
    // --- run against the ghost shell: NO crash, NO hang, a logged visible
    // error (the three 底线). activate_index KEEPS the popup open on
    // failure BY DESIGN (the error surface stays with the user), so the
    // popup state is NOT asserted — the failure log + liveness + UI
    // response are the honest half of the contract.
    let log = appdata
        .join("ZeroLaunch")
        .join("logs")
        .join("zerolaunch.log");
    let edit =
        unsafe { FindWindowExW(Some(main), None, w!("EDIT"), PCWSTR::null()) }.unwrap_or_default();
    assert!(!edit.0.is_null(), "the popup must own its EDIT child");
    // m24afix4 lesson (applied verbatim): SHOW first, then the text must LAND
    // AND SURVIVE a settle window — WM_APP_SHOW re-applies the stored input
    // text after refresh work and clobbers a blind write, which would make
    // the posted ENTER execute an EMPTY buffer (no run, no log = false red).
    let _ = unsafe { PostMessageW(Some(main), WM_APP_SHOW, WPARAM(0), LPARAM(0)) };
    let shown = wait_until(Duration::from_secs(3), || {
        unsafe { IsWindowVisible(main) }.as_bool()
    });
    assert!(
        shown,
        "S1: the popup must be visible to receive the command"
    );
    let get_buffer = || -> String {
        let mut buf = [0u16; 4096];
        unsafe {
            let _ = SendMessageTimeoutW(
                edit,
                0x000D, // WM_GETTEXT
                WPARAM(buf.len()),
                LPARAM(buf.as_mut_ptr() as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            );
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        String::from_utf16_lossy(&buf[..len])
    };
    let seed = {
        let want = ">echo zl24b";
        let wide: Vec<u16> = want.encode_utf16().chain(std::iter::once(0)).collect();
        let mut landed = false;
        for _ in 0..3 {
            unsafe {
                let _ = SendMessageTimeoutW(
                    edit,
                    0x000C, // WM_SETTEXT
                    WPARAM(0),
                    LPARAM(wide.as_ptr() as isize),
                    SMTO_ABORTIFHUNG,
                    2000,
                    None,
                );
            }
            if wait_until(Duration::from_secs(3), || {
                if get_buffer() != want {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(150));
                get_buffer() == want
            }) {
                landed = true;
                break;
            }
        }
        landed
    };
    assert!(seed, "S1: the command text must survive the re-apply drain");
    post_key(edit, WM_KEYDOWN, VK_RETURN.0 as u32);
    post_key(edit, WM_CHAR, 13);
    post_key(edit, WM_KEYUP, VK_RETURN.0 as u32);
    let logged = wait_until(Duration::from_secs(6), || {
        std::fs::read_to_string(&log)
            .map(|t| {
                t.contains("activation failed")
                    || t.contains("command plan error")
                    || t.contains("command args error")
            })
            .unwrap_or(false)
    });
    let log_tail = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        logged,
        "S1: the ghost-shell run must log a visible failure (底线#3); tail {log_tail:?}"
    );
    std::thread::sleep(Duration::from_millis(500));
    let alive = child.child.try_wait().expect("try_wait").is_none();
    assert!(
        alive,
        "S1: the ghost-shell run must NOT crash the instance (底线#1)"
    );
    let probe = send_probe(settings, zr_win::settings::WM_APP_PROBE_CHECKS, 2000);
    assert!(
        probe.is_some(),
        "S1: the settings UI thread must stay responsive (底线#2)"
    );
    let _ = &log_tail;
    // --- preset menu path: pick the PowerShell row (pair write). With the
    // ghost exe the highlighted start row is 「自定义」 (derived index 2),
    // so the row count to reach PowerShell is environment-shaped; retry
    // DOWN 1..=2 the way the language case retries its menu drive. (The
    // cmd row is covered by preset_pair at unit level + the text-field
    // restore leg below — no menu-position gamble on a wrap behavior.)
    let btn = wait_child(settings, ID_COMBO_PRESET, "preset button");
    let mut got_ps = false;
    // Round-26 hardening (TaskManagerWindow foreground incident): re-assert
    // the foreground before every open, and give the 1-vs-2-DOWN position
    // gamble two full rounds.
    for downs in [1usize, 2, 1, 2] {
        let _ = force_foreground(settings);
        click_button(btn);
        if wait_until(Duration::from_secs(4), || !find_menus(pid).is_empty())
            && let Some(menu) = find_menus(pid).first()
        {
            for _ in 0..downs {
                post_key(*menu, WM_KEYDOWN, VK_DOWN.0 as u32);
                post_key(*menu, WM_KEYUP, VK_DOWN.0 as u32);
                std::thread::sleep(Duration::from_millis(200));
            }
            post_key(*menu, WM_KEYDOWN, VK_RETURN.0 as u32);
            post_key(*menu, WM_KEYUP, VK_RETURN.0 as u32);
        }
        got_ps = wait_until(Duration::from_secs(4), || {
            let t = cfg_text();
            t.contains("executable = \"powershell.exe\"") && t.contains("arguments = \"-Command\"")
        });
        if got_ps {
            break;
        }
        if let Some(stale) = find_menus(pid).first() {
            post_key(*stale, WM_KEYDOWN, VK_ESCAPE.0 as u32);
            post_key(*stale, WM_KEYUP, VK_ESCAPE.0 as u32);
            let _ = wait_until(Duration::from_secs(3), || find_menus(pid).is_empty());
        }
    }
    assert!(
        got_ps,
        "S1: the PowerShell preset must write powershell.exe + -Command: {}",
        cfg_text()
    );
    // Restore the factory pair so the next cases' fixture is clean — M24c/C4
    // rides the PRESET row for this (typed restore would fight the lock):
    // pick cmd from the menu (highlight start is environment-shaped after
    // the PowerShell leg, so sweep 0..=2 DOWNs), which writes the exact
    // cmd.exe + /c pair in one go.
    let mut restored = false;
    let moves = [
        (VK_UP.0 as u32, 1usize),
        (VK_UP.0 as u32, 2),
        (VK_DOWN.0 as u32, 1),
        (VK_DOWN.0 as u32, 2),
        (VK_DOWN.0 as u32, 0),
    ];
    for (key, steps) in moves {
        let _ = force_foreground(settings);
        click_button(btn);
        if wait_until(Duration::from_secs(4), || !find_menus(pid).is_empty())
            && let Some(menu) = find_menus(pid).first()
        {
            for _ in 0..steps {
                post_key(*menu, WM_KEYDOWN, key);
                post_key(*menu, WM_KEYUP, key);
                std::thread::sleep(Duration::from_millis(150));
            }
            post_key(*menu, WM_KEYDOWN, VK_RETURN.0 as u32);
            post_key(*menu, WM_KEYUP, VK_RETURN.0 as u32);
        }
        restored = wait_until(Duration::from_secs(4), || {
            let t = cfg_text();
            t.contains("executable = \"cmd.exe\"") && t.contains("arguments = \"/c\"")
        });
        if restored {
            break;
        }
        if let Some(stale) = find_menus(pid).first() {
            post_key(*stale, WM_KEYDOWN, VK_ESCAPE.0 as u32);
            post_key(*stale, WM_KEYUP, VK_ESCAPE.0 as u32);
            let _ = wait_until(Duration::from_secs(3), || find_menus(pid).is_empty());
        }
    }
    assert!(
        restored,
        "S1: the cmd preset restore must land: {}",
        cfg_text()
    );
    assert!(
        cfg_text().contains("# owner comment header"),
        "Q16 writes must stay in place (comments survive)"
    );
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24c_icon_warm_always_and_retired_line_untouched() {
    // C3 (silent window): the gear is GONE — an old config still carrying
    // the retired show_icons=false must run the FULL warm chain (skip lines
    // forbidden, terminal + adoption lines present), the retired line stays
    // UNTOUCHED on disk (startup parses-and-ignores; nobody deletes it),
    // and the settings window owns NO control with the retired id 65.
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24c-iconsonly");
    let ns = unique_namespace(&root, "ioff");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    std::fs::write(
        &config,
        format!(
            "{}\r\n[ui]\r\nshow_icons = false\r\n",
            std::fs::read_to_string(&config).expect("read seed")
        ),
    )
    .expect("seed retired show_icons");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let _ = wait_main(pid);
    let log = appdata
        .join("ZeroLaunch")
        .join("logs")
        .join("zerolaunch.log");
    // Positive control INVERTED (vs the retired M24b case): the SAME false
    // value now has no effect — the attribute warm terminal line APPEARS.
    // This instance stays SUMMONED, so the adoption marker is the visible-
    // branch line (the hidden branch is exercised by m24c_hidden_steady_pb).
    let done = wait_until(Duration::from_secs(30), || {
        std::fs::read_to_string(&log)
            .map(|t| t.contains("icon warm done attempted=52"))
            .unwrap_or(false)
    });
    let log_text = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        done,
        "C3: the retired gear cannot cold-start the chain; tail {log_text:?}"
    );
    for needle in ["icon warm skipped", "app icon prewarm skipped"] {
        assert!(
            !log_text.contains(needle),
            "C3: skip line returned: {needle}"
        );
    }
    let adopted = wait_until(Duration::from_secs(20), || {
        std::fs::read_to_string(&log)
            .map(|t| t.contains("icons ready count="))
            .unwrap_or(false)
    });
    assert!(
        adopted,
        "C3: the app-icon adoption must run (M22 permanent form)"
    );
    let disk = std::fs::read_to_string(&config).expect("read config after warm");
    assert!(
        disk.contains("show_icons = false"),
        "C3: startup must NOT silently delete the retired line: {disk}"
    );
    // The check control is gone: enumerate direct children by GWLP_ID —
    // 65 absent; 64 (neighbour) present; 86/89 (new) present; 53/60/63 gone.
    let main_h = wait_main(pid);
    post_wm_command(main_h, CMD_SETTINGS, 0);
    let settings_h = wait_settings(pid);
    let has_child = |probe_id: usize| -> bool {
        let mut after = HWND(std::ptr::null_mut());
        for _ in 0..128 {
            let next = match unsafe {
                FindWindowExW(
                    Some(settings_h),
                    Some(after),
                    PCWSTR::null(),
                    PCWSTR::null(),
                )
            } {
                Ok(h) if !h.0.is_null() => h,
                _ => break,
            };
            if unsafe { GetWindowLongPtrW(next, GWLP_ID) } as usize == probe_id {
                return true;
            }
            after = next;
        }
        false
    };
    assert!(
        !has_child(65),
        "C3: the show_icons check must no longer exist"
    );
    assert!(has_child(64), "sanity: the scrollbar check still lives");
    assert!(
        !has_child(53) && !has_child(60) && !has_child(63),
        "C1/C2: slider + box/row/font edits must be gone too"
    );
    assert!(
        has_child(86) && has_child(89),
        "C1/C2: the level selectors exist"
    );
    assert!(
        has_child(ID_COMBO_TOP) && has_child(ID_COMBO_TOTAL),
        "C1: the top/total selectors exist too"
    );
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24c_shell_preset_lock_and_custom_edit() {
    // C4 (silent window): the factory cmd preset LOCKS both shell edits and
    // the browse button (standard values shown, dimmed), simulated
    // keystrokes change NOTHING (posted input bypasses EnableWindow — the
    // subclass swallows it), a stray EN_KILLFOCUS never writes; 自定义
    // unlocks and the standard commit chain lands; re-picking cmd restores
    // the pair on disk + faces and re-locks.
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24c-lock");
    let ns = unique_namespace(&root, "lk");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    // M24d 改锦不改义: the whole lock chain lives on the 命令行 tab.
    switch_tab_to(settings, 2, ID_EDIT_SHELL_EXE);
    let exe_edit = wait_child(settings, ID_EDIT_SHELL_EXE, "shell exe edit");
    let args_edit = wait_child(settings, ID_EDIT_SHELL_ARGS, "shell args edit");
    let browse = wait_child(settings, ID_BTN_BROWSE_EXE, "browse exe button");
    let cfg_text = || std::fs::read_to_string(&config).expect("read config");
    let edit_text = |h: HWND| -> String {
        let mut buf = [0u16; 64];
        unsafe {
            let _ = SendMessageTimeoutW(
                h,
                0x000D, // WM_GETTEXT
                WPARAM(buf.len()),
                LPARAM(buf.as_mut_ptr() as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            );
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        String::from_utf16_lossy(&buf[..len])
    };
    // Factory pair derived => locked face showing the STANDARD values.
    let locked0 = wait_until(Duration::from_secs(6), || {
        !unsafe { IsWindowEnabled(exe_edit) }.as_bool()
            && !unsafe { IsWindowEnabled(args_edit) }.as_bool()
            && !unsafe { IsWindowEnabled(browse) }.as_bool()
    });
    assert!(
        locked0,
        "C4: cmd preset must lock both edits + the browse button"
    );
    assert_eq!(
        edit_text(exe_edit),
        "cmd.exe",
        "C4: locked face shows the standard exe"
    );
    assert_eq!(
        edit_text(args_edit),
        "/c",
        "C4: locked face shows the standard arguments"
    );
    // Simulated keystrokes (the gated hammer, not a focus play).
    post_key(exe_edit, WM_KEYDOWN, 0x58); // 'X'
    let _ = unsafe { PostMessageW(Some(exe_edit), WM_CHAR, WPARAM(0x78), LPARAM(1)) };
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(
        edit_text(exe_edit),
        "cmd.exe",
        "C4: keystrokes must NOT change the locked edit contents"
    );
    post_wm_command(settings, ID_EDIT_SHELL_EXE, EN_KILLFOCUS_CODE);
    std::thread::sleep(Duration::from_millis(600));
    let t = cfg_text();
    assert!(
        !t.contains("executable"),
        "C4: the stray commit from a locked edit must be dropped: {t}"
    );
    // 自定义 unlocks (menu highlight starts at row 0 and the FIRST posted
    // key is consumed by the tracking loop — round-24 dump math: N downs
    // land on row N-1; 自定义 = row 2 needs THREE downs, retry +1 as a
    // safety for a wrap-free re-open).
    let preset_btn = wait_child(settings, ID_COMBO_PRESET, "preset button");
    let mut custom = false;
    for downs in [3usize, 4, 3] {
        let _ = force_foreground(settings);
        click_button(preset_btn);
        if wait_until(Duration::from_secs(4), || !find_menus(pid).is_empty())
            && let Some(menu) = find_menus(pid).first()
        {
            for _ in 0..downs {
                post_key(*menu, WM_KEYDOWN, VK_DOWN.0 as u32);
                post_key(*menu, WM_KEYUP, VK_DOWN.0 as u32);
                std::thread::sleep(Duration::from_millis(150));
            }
            post_key(*menu, WM_KEYDOWN, VK_RETURN.0 as u32);
            post_key(*menu, WM_KEYUP, VK_RETURN.0 as u32);
        }
        if wait_until(Duration::from_secs(4), || {
            unsafe { IsWindowEnabled(exe_edit) }.as_bool()
                && unsafe { IsWindowEnabled(args_edit) }.as_bool()
        }) {
            custom = true;
            break;
        }
        if let Some(stale) = find_menus(pid).first() {
            post_key(*stale, WM_KEYDOWN, VK_ESCAPE.0 as u32);
            post_key(*stale, WM_KEYUP, VK_ESCAPE.0 as u32);
            let _ = wait_until(Duration::from_secs(3), || find_menus(pid).is_empty());
        }
    }
    assert!(custom, "C4: 自定义 must unlock both shell edits");
    // The unlock is real: the standard commit chain writes from the edit.
    let wide: Vec<u16> = "notepad.exe"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let _ = SendMessageTimeoutW(
            exe_edit,
            0x000C, // WM_SETTEXT
            WPARAM(0),
            LPARAM(wide.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            2000,
            None,
        );
    }
    std::thread::sleep(Duration::from_millis(250));
    post_wm_command(settings, ID_EDIT_SHELL_EXE, EN_KILLFOCUS_CODE);
    let written = wait_until(Duration::from_secs(5), || {
        cfg_text().contains("notepad.exe")
    });
    let t = cfg_text();
    assert!(written, "C4: custom-mode typing must commit to disk: {t}");
    // Re-pick the cmd preset -> pair restored on disk AND on the faces,
    // locked again (row 0 under the loop-consume math = ONE down; direct
    // ENTER as the zero-move fallback).
    let mut back = false;
    for downs in [1usize, 0, 2, 1] {
        let _ = force_foreground(settings);
        click_button(preset_btn);
        if wait_until(Duration::from_secs(4), || !find_menus(pid).is_empty())
            && let Some(menu) = find_menus(pid).first()
        {
            for _ in 0..downs {
                post_key(*menu, WM_KEYDOWN, VK_DOWN.0 as u32);
                post_key(*menu, WM_KEYUP, VK_DOWN.0 as u32);
                std::thread::sleep(Duration::from_millis(150));
            }
            post_key(*menu, WM_KEYDOWN, VK_RETURN.0 as u32);
            post_key(*menu, WM_KEYUP, VK_RETURN.0 as u32);
        }
        back = wait_until(Duration::from_secs(4), || {
            let t = cfg_text();
            t.contains("executable = \"cmd.exe\"")
                && t.contains("arguments = \"/c\"")
                && !unsafe { IsWindowEnabled(exe_edit) }.as_bool()
        });
        if back {
            break;
        }
        if let Some(stale) = find_menus(pid).first() {
            post_key(*stale, WM_KEYDOWN, VK_ESCAPE.0 as u32);
            post_key(*stale, WM_KEYUP, VK_ESCAPE.0 as u32);
            let _ = wait_until(Duration::from_secs(3), || find_menus(pid).is_empty());
        }
    }
    assert!(back, "C4: re-picking cmd restores the pair AND the lock");
    assert_eq!(
        edit_text(exe_edit),
        "cmd.exe",
        "C4: the face refreshes on preset switch"
    );
    assert_eq!(
        edit_text(args_edit),
        "/c",
        "C4: the args face refreshes too"
    );
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24c_hidden_steady_pb() {
    // C3 measurement (single gear after the retirement): hidden steady-state
    // WorkingSet + PB through the proven gated funnel, recorded as
    // `ZL24CMEM ...` 现场原文 for docs/dev-notes.md (expect ~= the M24b
    // show_icons=true leg: the removal only DELETED a runtime branch).
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24c-mem");
    let ns = unique_namespace(&root, "mem");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    write_settings_config(&appdata, "F20");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    let _ = unsafe { PostMessageW(Some(main), WM_ACTIVATE, WPARAM(0), LPARAM(0)) };
    assert!(
        wait_until(Duration::from_secs(8), || !main_visible(main)),
        "MEM: the startup popup must hide"
    );
    let log = appdata
        .join("ZeroLaunch")
        .join("logs")
        .join("zerolaunch.log");
    let terminal = wait_until(Duration::from_secs(30), || {
        std::fs::read_to_string(&log)
            .map(|t| t.contains("icon preload done count="))
            .unwrap_or(false)
    });
    assert!(terminal, "MEM: the warm chain must reach its terminal line");
    std::thread::sleep(Duration::from_secs(5)); // idle-trim settle
    let mut ws = Vec::new();
    let mut pb = Vec::new();
    for _ in 0..3 {
        assert!(
            !main_visible(main),
            "MEM: every sample must be taken HIDDEN"
        );
        ws.push(working_set_bytes(pid) / 1024);
        pb.push(private_bytes(pid) / 1024);
        std::thread::sleep(Duration::from_millis(2000));
    }
    ws.sort_unstable();
    pb.sort_unstable();
    eprintln!(
        "ZL24CMEM ws_med_kb={} pb_med_kb={} samples_ws={:?} samples_pb={:?}",
        ws[1], pb[1], ws, pb
    );
    assert!(pb[1] > 1024, "PB median must be sane");
    assert!(
        ws[1] < 20 * 1024 * 4,
        "WS median sane for a hidden steady process (record gate; the hard 20MB band lives in the M18 sections)"
    );
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

/// M24b-append E1 (gated): the path row's edit is now a STANDARD input box
/// (live WS_BORDER + ES_AUTOHSCROLL style bits), its client band is vertically
/// centered inside the row-tall control (the user-visible drift was the v5
/// edit pinning text to the TOP; fixed via the WM_NCCALCSIZE subclass), and a
/// pasted absolute path — single backslashes + smuggled control chars + edge
/// spaces — commits through the sanitizer and lands on disk TOML-escaped.
/// E2 is source-gated (pad_left 引用点 unit gates) + earlier-round manual UI leg.
#[test]
#[ignore]
fn m24be1_path_box_standard_centered_and_paste_escapes() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24be1");
    let ns = unique_namespace(&root, "e1");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    let edit = wait_child(settings, ID_EDIT_EDITOR, "editor path edit");
    // Round-26 hardening: wait_child can observe the edit in the sliver
    // BETWEEN CreateWindowExW (window enumerable) and the post-creation
    // WS_BORDER + FRAMECHANGED fixes in build_controls — poll the geometry
    // instead of reading once (the same capture-style discipline as
    // wait_main/wait_settings).
    let chrome = wait_until(Duration::from_secs(5), || unsafe {
        let st = GetWindowLongPtrW(edit, GWL_STYLE) as u32;
        st & WS_BORDER.0 != 0 && st & (ES_AUTOHSCROLL as u32) != 0
    });
    let style = unsafe { GetWindowLongPtrW(edit, GWL_STYLE) as u32 };
    assert!(
        chrome,
        "WS_BORDER + ES_AUTOHSCROLL must be live: {style:#x}"
    );
    let geo = || -> (i32, i32, i32) {
        unsafe {
            let mut wr = RECT::default();
            let _ = GetWindowRect(edit, &mut wr);
            let mut cr = RECT::default();
            let _ = GetClientRect(edit, &mut cr);
            let mut pt = POINT { x: 0, y: 0 };
            let _ = ClientToScreen(edit, &mut pt);
            let diff = (pt.y + cr.bottom / 2 - (wr.top + wr.bottom) / 2).abs();
            (diff, cr.bottom, wr.bottom - wr.top)
        }
    };
    // Centerline gate (≤2px) + font-sized band; equal-height row box is the
    // untouched B1 gate's domain.
    let centered = wait_until(Duration::from_secs(5), || {
        let (diff, ch, wh) = geo();
        diff <= 2 && ch < wh
    });
    let (diff, cr_h, win_h) = geo();
    assert!(
        centered,
        "E1 center diff {diff}px (need <=2), client {cr_h} vs window {win_h}"
    );
    // M24b-fix item 5 leg: the NC band also insets the text horizontally by
    // the SAME pad constant source as the menu left inset (E2 discipline).
    // This test process is DPI-UNAWARE, so both rects arrive in 96-space
    // (the app's real 249/223 at 150% read as 166/148 here) — the gate is
    // therefore the scale-invariant gap >= 2x the 96-DPI pad constant
    // (pad-less the gap is ~2px; with pad it is 16+ even at 96 virtual
    // scale, pinned by the source-needle unit gate on the app side).
    let inset = wait_until(Duration::from_secs(5), || unsafe {
        let mut wr = RECT::default();
        let _ = GetWindowRect(edit, &mut wr);
        let mut cr = RECT::default();
        let _ = GetClientRect(edit, &mut cr);
        (wr.right - wr.left) - cr.right >= 2 * zr_win::menu::pad_left(96)
    });
    unsafe {
        let mut wr = RECT::default();
        let _ = GetWindowRect(edit, &mut wr);
        let mut cr = RECT::default();
        let _ = GetClientRect(edit, &mut cr);
        assert!(
            inset,
            "item 5: text must not hug the frame — win {} vs client {}, need gap {}",
            wr.right - wr.left,
            cr.right,
            2 * zr_win::menu::pad_left(96)
        );
    }
    unsafe {
        // Paste leg: single backslashes + CR/LF/TAB smuggling + edge spaces.
        let pasted = "  C:\\Windows\\System32\\notepad.exe\r\n\t";
        let units: Vec<u16> = pasted.encode_utf16().chain(std::iter::once(0)).collect();
        let _ = SendMessageTimeoutW(
            edit,
            0x000C, // WM_SETTEXT
            WPARAM(0),
            LPARAM(units.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            2000,
            None,
        );
    }
    post_wm_command(settings, ID_EDIT_EDITOR, EN_KILLFOCUS_CODE);
    std::thread::sleep(Duration::from_millis(1200));
    let text = std::fs::read_to_string(&config).expect("read config");
    // The escaped, sanitized value lands verbatim (writer owns escaping).
    assert!(
        text.contains("editor_path = \"C:\\\\Windows\\\\System32\\\\notepad.exe\""),
        "escaped paste must land: {text}"
    );
    // No control-char leak: neither a raw TAB nor an escaped \r sequence may
    // appear (a leaked CR would be written as the two chars backslash + r).
    assert!(!text.contains('\t'), "raw tab leaked to disk: {text}");
    assert!(!text.contains(r"\r"), "escaped CR leaked to disk: {text}");
    // The seeded comment/section structure survives the write (M24a contract).
    assert!(text.contains("# owner comment header"), "comment lost");
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn m24bfix_status_red_probe_and_folder_dialog() {
    // M24b-fix items 1+3, one launch, silent-window interactions 真跑:
    // (leg 1) the status CLASS probe rides the new WM_APP_PROBE_STATUS_ERR:
    //   an invalid hotkey commit flips it to ERROR(1); a valid retype
    //   commits and clears it back to INFO(0).
    // (leg 2) the working_dir browse button now opens a REAL folder dialog
    //   (#32770 on our pid); cancelling it writes nothing and leaves the
    //   settings window alive.
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24bfix");
    let ns = unique_namespace(&root, "fx");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    let edit = wait_child(settings, ID_EDIT_HOTKEY, "hotkey edit");
    let cfg_text = || std::fs::read_to_string(&config).expect("read config");
    let status_probe = || send_probe(settings, zr_win::settings::WM_APP_PROBE_STATUS_ERR, 1000);
    let set_hotkey = |text: &str| {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            SendMessageTimeoutW(
                edit,
                0x000C, // WM_SETTEXT
                WPARAM(0),
                LPARAM(wide.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            );
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    // --- leg 1: ERROR class on rejection, INFO after a valid commit ---
    assert_eq!(
        status_probe(),
        Some(0),
        "item 1: a fresh settings window starts INFO-class"
    );
    set_hotkey("Alt+F25");
    post_wm_command(settings, ID_EDIT_HOTKEY, EN_KILLFOCUS_CODE);
    let red = wait_until(Duration::from_secs(3), || status_probe() == Some(1));
    assert!(
        red,
        "item 1: the invalid hotkey rejection must flip the status probe to ERROR(1)"
    );
    set_hotkey("Alt+F21");
    post_wm_command(settings, ID_EDIT_HOTKEY, EN_KILLFOCUS_CODE);
    let info = wait_until(Duration::from_secs(5), || {
        status_probe() == Some(0) && cfg_text().contains("binding = \"Alt+F21\"")
    });
    let st = status_probe();
    assert!(
        info,
        "item 1: a valid commit clears back to INFO(0) and lands (probe {st:?}, disk {})",
        cfg_text()
    );
    // --- leg 2: the folder dialog really opens and cancel stays silent ---
    // M24d 改锦不改义: the working-dir row lives on the 命令行 tab (leg 1
    // ran on the 常规 tab where the hotkey edit lives by default).
    switch_tab_to(settings, 2, ID_EDIT_WDIR);
    let _ = wait_child(settings, ID_EDIT_WDIR, "working dir edit");
    let btn = wait_child(settings, ID_BTN_BROWSE_DIR, "browse-dir button");
    let before = cfg_text();
    click_button(btn);
    let opened = wait_until(Duration::from_secs(8), || !find_dialogs(pid).is_empty());
    assert!(
        opened,
        "item 3: working_dir browse must open a #32770 dialog on the app pid"
    );
    for hwnd in find_dialogs(pid) {
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    let gone = wait_until(Duration::from_secs(5), || find_dialogs(pid).is_empty());
    assert!(gone, "item 3: cancel must close the folder dialog");
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(cfg_text(), before, "item 3: cancel must never write");
    assert!(alive(settings), "item 3: settings survives the modal");
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------
// M24d — 4-tab settings structure + row-named off-level hint (先红 case).
// ---------------------------------------------------------------------------

/// Mirrors of the M24d production ids (settings.rs keeps them private).
const ID_TAB_GENERAL: usize = 90;
const ID_TAB_APPEARANCE: usize = 91;
const ID_TAB_CMD: usize = 92;
const ID_TAB_SEARCH: usize = 93;
const ID_LBL_LANG: usize = 94;
const ID_CHK_SHOW_CONSOLE: usize = 69;
const ID_CHK_ALLOW_MULTI: usize = 70;
const ID_COMBO_LQ: usize = 42;
const ID_COMBO_MODE: usize = 33;
const ID_BTN_RESET: usize = 51;
/// Mirror of the active-tab probe slot (WM_APP + 43 in settings.rs).
const WM_APP_PROBE_TAB: u32 = WM_APP + 43;

#[test]
#[ignore]
fn m24d_tabs_row_order_keyboard_and_named_hint() {
    // T1 (silent window, real run): four owner-draw tab buttons ride the top
    // row; pages swap through ShowWindow only — the window never closes, the
    // size never jumps, values and unsaved edits survive the round trip, and
    // a control on an INACTIVE page must not commit stray posts (hidden
    // instances really run: the visibility/hit assertions below are live).
    // T2: the off-level red hint NAMES the off rows (width / popup position /
    // font size here — total height stays out) and keeps 档位/off-level.
    // Command-page row order is the user's ask: preset ABOVE the working-dir
    // row. Keyboard: arrows + Ctrl+Tab move the active tab (real keybd_event).
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24d-tabs");
    let ns = unique_namespace(&root, "tabs");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    std::fs::write(
        &config,
        format!(
            "{}\r\n[ui]\r\nwidth_ratio = 0.55\r\ntop_ratio = 0.45\r\nfont_size = 20\r\n",
            std::fs::read_to_string(&config).expect("read seeded config")
        ),
    )
    .expect("seed three off-level rows (width/top/font; total stays on 0.40)");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    let status = wait_child(settings, ID_STATUS, "status line");
    let cfg_text = || std::fs::read_to_string(&config).expect("read config");
    let probe_tab = || send_probe(settings, WM_APP_PROBE_TAB, 2000);
    let visible = |id: usize| -> Option<bool> {
        child_by_id(settings, id).map(|c| unsafe { IsWindowVisible(c) }.as_bool())
    };
    let row_y = |id: usize| -> i32 {
        let c = child_by_id(settings, id).unwrap_or(HWND(std::ptr::null_mut()));
        let mut rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(c, &mut rc);
            let mut tl = POINT {
                x: rc.left,
                y: rc.top,
            };
            let _ = ScreenToClient(settings, &mut tl);
            tl.y
        }
    };

    // ---- leg 1 (M24e/L1 re-knit): the tab column — four buttons stacked
    // LEFT, uniform width; pages sit to its right, below the top band ----
    let col_x = |id: usize| -> i32 {
        let c = child_by_id(settings, id).unwrap_or(HWND(std::ptr::null_mut()));
        let mut rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(c, &mut rc);
            let mut tl = POINT {
                x: rc.left,
                y: rc.top,
            };
            let _ = ScreenToClient(settings, &mut tl);
            tl.x
        }
    };
    let box_w = |id: usize| -> i32 {
        let c = child_by_id(settings, id).unwrap_or(HWND(std::ptr::null_mut()));
        let mut rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(c, &mut rc);
            rc.right - rc.left
        }
    };
    let mut tab_y = Vec::new();
    for id in [ID_TAB_GENERAL, ID_TAB_APPEARANCE, ID_TAB_CMD, ID_TAB_SEARCH] {
        let btn = wait_child(settings, id, "tab button");
        assert!(
            unsafe { IsWindowVisible(btn) }.as_bool(),
            "tab {id} must be visible"
        );
        let caption = title_of(btn);
        assert!(!caption.is_empty(), "tab {id} must carry a caption");
        assert_eq!(
            col_x(id),
            col_x(ID_TAB_GENERAL),
            "L1: tab {id} shares the column x"
        );
        assert_eq!(
            box_w(id),
            box_w(ID_TAB_GENERAL),
            "L1: tab {id} width is uniform (measured single source)"
        );
        tab_y.push(row_y(id));
    }
    assert!(
        tab_y.windows(2).all(|w| w[1] > w[0]),
        "M24e/L1: the four tab buttons stack vertically: {tab_y:?}"
    );
    assert_eq!(probe_tab(), Some(0), "M24d: the 常规 tab opens active");
    assert!(
        col_x(ID_COMBO_LANG) > col_x(ID_TAB_SEARCH) + box_w(ID_TAB_SEARCH),
        "M24e/L1: page content sits RIGHT of the tab column"
    );
    // M24f/P1: 恢复默认 stacks in the NAV column below tab 4 (同列同宽).
    assert!(
        row_y(ID_BTN_RESET) > row_y(ID_TAB_SEARCH),
        "M24f/P1: reset sits below the four tabs"
    );
    assert_eq!(
        col_x(ID_BTN_RESET),
        col_x(ID_TAB_GENERAL),
        "M24f/P1: reset shares the nav column x"
    );
    assert_eq!(
        box_w(ID_BTN_RESET),
        box_w(ID_TAB_GENERAL),
        "M24f/P1: reset 同列同宽 with the tabs"
    );

    // ---- leg 2: page membership (隐藏实例真跑) ----
    assert_eq!(
        visible(ID_COMBO_LANG),
        Some(true),
        "lang is on the 常规 page"
    );
    assert_eq!(
        visible(ID_COMBO_WIDTH),
        Some(false),
        "width selector starts HIDDEN (外观 page)"
    );
    assert_eq!(
        visible(ID_COMBO_PRESET),
        Some(false),
        "preset starts HIDDEN (命令行 page)"
    );
    assert_eq!(
        visible(ID_EDIT_DEBOUNCE),
        Some(false),
        "debounce edit starts HIDDEN (搜索 page)"
    );
    // The retired group-title STATICs are gone for real (10/11/52/68).
    for gone in [10usize, 11, 52, 68] {
        assert!(
            child_by_id(settings, gone).is_none(),
            "M24d: the tab bar replaces the duplicate 常规/搜索/外观/命令行 title row {gone}"
        );
    }
    let lang_lbl = wait_child(settings, ID_LBL_LANG, "language row label");
    assert!(
        !title_of(lang_lbl).is_empty(),
        "the language row has its own label"
    );

    // ---- leg 3 (T2): the off-level hint NAMES the three off rows ----
    let hinted = wait_until(Duration::from_secs(5), || {
        let t = title_of(status);
        t.contains("档位") || t.contains("off-level")
    });
    assert!(hinted, "T2: the off-level hint must ride the status line");
    let flag = send_probe(settings, zr_win::settings::WM_APP_PROBE_STATUS_ERR, 1000);
    assert_eq!(flag, Some(1), "T2: the named hint stays ERROR-class (red)");
    let hint = {
        let mut best = String::new();
        for _ in 0..20 {
            let t = title_of(status);
            if t.contains("档位") || t.contains("off-level") {
                best = t;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        best
    };
    let pw = hint
        .find("宽度")
        .or_else(|| hint.find("Width"))
        .unwrap_or(usize::MAX);
    let pt = hint
        .find("出现位置")
        .or_else(|| hint.find("Popup position"))
        .unwrap_or(usize::MAX);
    let pf = hint
        .find("字号")
        .or_else(|| hint.find("Font size"))
        .unwrap_or(usize::MAX);
    assert!(
        pw < pt && pt < pf && pf != usize::MAX,
        "T2: the hint must name 宽度/出现位置/字号 in row order: {hint:?}"
    );
    assert!(
        !hint.contains("总高度") && !hint.contains("Total height"),
        "T2: an ON-LEVEL row must NOT be named: {hint:?}"
    );

    // ---- leg 4: switch to 外观 — no close, no jump, membership flips ----
    let rect_before = unsafe {
        let mut rc = RECT::default();
        let _ = GetWindowRect(settings, &mut rc);
        (rc.left, rc.top, rc.right, rc.bottom)
    };
    post_wm_command(settings, ID_TAB_APPEARANCE, 0);
    assert!(
        wait_until(Duration::from_secs(4), || probe_tab() == Some(1)),
        "M24d: the 外观 tab must activate (probe got {:?})",
        probe_tab()
    );
    let rect_after = unsafe {
        let mut rc = RECT::default();
        let _ = GetWindowRect(settings, &mut rc);
        (rc.left, rc.top, rc.right, rc.bottom)
    };
    assert_eq!(
        rect_before, rect_after,
        "M24d: switching tabs must NOT resize/move the window"
    );
    assert!(
        unsafe { IsWindow(Some(settings)) }.as_bool(),
        "M24d: switching must not close the window"
    );
    let shown = wait_until(Duration::from_secs(4), || {
        visible(ID_COMBO_WIDTH) == Some(true)
    });
    assert!(shown, "M24d: width selector shows on the 外观 page");
    assert_eq!(visible(ID_COMBO_LANG), Some(false), "lang hides off-page");

    // ---- leg 5: hidden-page stray posts must not commit ----
    let mask_before = probe_checks(settings);
    let hide_chk = child_by_id(settings, ID_CHK_HIDE_FOCUS).expect("hide-focus child exists");
    click_button(hide_chk);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(
        probe_checks(settings),
        mask_before,
        "M24d: a stray click into a HIDDEN check must not flip it"
    );
    assert!(
        cfg_text().contains("hide_on_focus_loss = true # keep me"),
        "M24d: hidden-page stray posts must not touch the disk"
    );

    // ---- leg 6: 命令行 row order (M24g/Q5 用户拍板: preset → 可执行文件 →
    // 参数 → 工作目录 → 三勾选沉底) ----
    post_wm_command(settings, ID_TAB_CMD, 0);
    assert!(
        wait_until(Duration::from_secs(4), || probe_tab() == Some(2)),
        "M24d: the 命令行 tab must activate"
    );
    assert!(
        wait_until(Duration::from_secs(4), || visible(ID_COMBO_PRESET)
            == Some(true)),
        "M24d: preset shows on the 命令行 page"
    );
    let y_console = row_y(ID_CHK_SHOW_CONSOLE);
    let y_multi = row_y(ID_CHK_ALLOW_MULTI);
    let y_preset = row_y(ID_COMBO_PRESET);
    let y_wdir = row_y(ID_EDIT_WDIR);
    let y_exe = row_y(ID_EDIT_SHELL_EXE);
    let y_args = row_y(ID_EDIT_SHELL_ARGS);
    assert!(
        y_preset < y_exe
            && y_exe < y_args
            && y_args < y_wdir
            && y_wdir < y_console
            && y_console < y_multi,
        "M24g: command page order = preset → exe → args → wdir → checks sunk, got \
         preset={y_preset} exe={y_exe} args={y_args} wdir={y_wdir} console={y_console} multi={y_multi}"
    );
    // M24g/Q4: the first command check row pairs its meaning label with the
    // box ON THE SAME ROW (label column x < field column x).
    assert_eq!(
        row_y(48),
        y_console,
        "M24g: the show-console label shares the box row"
    );
    assert!(
        col_x(48) < col_x(ID_CHK_SHOW_CONSOLE),
        "M24g: label left, box right (同模)"
    );

    // ---- leg 7: values + unsaved edits survive the round trip ----
    // READS ride WM_GETTEXT (SendMessageTimeout): cross-process
    // GetWindowTextW returns the CACHED title for EDIT children (empty here)
    // — the m24afix3 get_text precedent; writes ride the proven
    // SendMessageTimeout WM_SETTEXT shape (m24bfix set_hotkey).
    let wdir_edit = child_by_id(settings, ID_EDIT_WDIR).expect("wdir edit");
    let dirty = "D:\\m24d-unsaved";
    let get_edit = |h: HWND| -> String {
        let mut buf = [0u16; 512];
        unsafe {
            let _ = SendMessageTimeoutW(
                h,
                0x000D, // WM_GETTEXT
                WPARAM(buf.len()),
                LPARAM(buf.as_mut_ptr() as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            );
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        String::from_utf16_lossy(&buf[..len])
    };
    unsafe {
        let wide_v: Vec<u16> = dirty.encode_utf16().chain(std::iter::once(0)).collect();
        let ok = SendMessageTimeoutW(
            wdir_edit,
            0x000C, // WM_SETTEXT
            WPARAM(0),
            LPARAM(wide_v.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            2000,
            None,
        );
        assert!(ok.0 != 0, "M24d: the WM_SETTEXT leg must land");
    }
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(get_edit(wdir_edit), dirty, "M24d: typed text must be set");
    post_wm_command(settings, ID_TAB_SEARCH, 0);
    assert!(
        wait_until(Duration::from_secs(4), || probe_tab() == Some(3)),
        "M24d: the 搜索 tab must activate"
    );
    let mid = get_edit(wdir_edit);
    assert_eq!(mid, dirty, "M24d: hiding the page must keep the edit text");
    post_wm_command(settings, ID_TAB_SEARCH, 0);
    assert!(
        wait_until(Duration::from_secs(4), || probe_tab() == Some(3)),
        "M24d: the 搜索 tab must activate"
    );
    assert!(
        wait_until(Duration::from_secs(3), || visible(ID_EDIT_DEBOUNCE)
            == Some(true)),
        "M24d: debounce edit shows on the 搜索 page"
    );
    // M24f/P4: the last-query row MOVED to 常规 — the search page must show
    // the mode row and keep NO orphan history control hidden on it.
    assert_eq!(
        visible(ID_COMBO_LQ),
        Some(false),
        "M24f: last_query left the 搜索 page (no orphan control)"
    );
    assert_eq!(
        visible(ID_COMBO_MODE),
        Some(true),
        "M24f: the mode row rides the 搜索 page"
    );
    post_wm_command(settings, ID_TAB_GENERAL, 0);
    assert!(
        wait_until(Duration::from_secs(4), || probe_tab() == Some(0)),
        "M24f: back to 常规"
    );
    assert_eq!(
        visible(ID_COMBO_LQ),
        Some(true),
        "M24f: last_query shows on the 常规 page"
    );
    post_wm_command(settings, ID_TAB_CMD, 0);
    assert!(
        wait_until(Duration::from_secs(4), || probe_tab() == Some(2)),
        "M24d: back to 命令行"
    );
    let held = get_edit(wdir_edit);
    assert_eq!(
        held, dirty,
        "M24d: an UNSAVED edit must survive the tab round trip"
    );
    let after_round = cfg_text();
    assert!(
        !after_round.contains("m24d-unsaved"),
        "M24d: tab switching alone must never write the disk"
    );
    assert_eq!(probe_tab(), Some(2), "M24d: tab state after the round trip");

    // ---- leg 8: keyboard — arrows + Ctrl+Tab move the tab ring ----
    let tab0 = child_by_id(settings, ID_TAB_GENERAL).expect("tab 常规");
    let _ = force_foreground(settings);
    click_button(tab0);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        probe_tab(),
        Some(0),
        "M24d: clicking the 常规 tab activates it"
    );
    unsafe {
        keybd_event(VK_RIGHT.0 as u8, 0, Default::default(), 0);
        keybd_event(VK_RIGHT.0 as u8, 0, KEYEVENTF_KEYUP, 0);
    }
    assert!(
        wait_until(Duration::from_secs(4), || probe_tab() == Some(1)),
        "M24d: VK_RIGHT on the focused tab must move to 外观 (probe {:?})",
        probe_tab()
    );
    unsafe {
        keybd_event(VK_CONTROL.0 as u8, 0, Default::default(), 0);
        keybd_event(VK_TAB.0 as u8, 0, Default::default(), 0);
        keybd_event(VK_TAB.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        keybd_event(VK_CONTROL.0 as u8, 0, KEYEVENTF_KEYUP, 0);
    }
    assert!(
        wait_until(Duration::from_secs(4), || probe_tab() == Some(2)),
        "M24d: Ctrl+Tab must advance the tab ring (probe {:?})",
        probe_tab()
    );
    unsafe {
        keybd_event(VK_LEFT.0 as u8, 0, Default::default(), 0);
        keybd_event(VK_LEFT.0 as u8, 0, KEYEVENTF_KEYUP, 0);
    }
    assert!(
        wait_until(Duration::from_secs(4), || probe_tab() == Some(1)),
        "M24d: VK_LEFT must step back (probe {:?})",
        probe_tab()
    );
    // The keyboard focus stays on a VISIBLE control (焦点环不困人): the
    // newly active tab button takes it, never a hidden page control.
    let focus_id = focused_tab_id(settings);
    assert!(
        (ID_TAB_GENERAL..=ID_TAB_SEARCH).contains(&focus_id.unwrap_or(usize::MAX)),
        "M24d: keyboard focus must rest on a tab button after the switch, got {focus_id:?}"
    );
    assert_eq!(
        focus_id,
        Some(ID_TAB_GENERAL + 1),
        "M24d: focus must ride the ACTIVE tab button (probe {:?})",
        probe_tab()
    );

    // ---- leg 9: close survives (no orphan) ----
    unsafe {
        let _ = PostMessageW(Some(settings), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    assert!(
        wait_until(Duration::from_secs(5), || find_settings_windows(pid)
            .is_empty()),
        "M24d: the tabbed window closes cleanly"
    );
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

/// The control id holding the keyboard focus while `root` is foreground
/// (cross-process via GetGUIThreadInfo — the settings thread owns focus).
fn focused_tab_id(root: HWND) -> Option<usize> {
    let fg = unsafe { GetForegroundWindow() };
    if fg != root {
        return None;
    }
    let tid = unsafe { GetWindowThreadProcessId(fg, None) };
    let mut gui = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetGUIThreadInfo(tid, &mut gui) }.is_err() {
        return None;
    }
    let focus = gui.hwndFocus;
    if focus.0.is_null() {
        return None;
    }
    Some(unsafe { GetWindowLongPtrW(focus, GWLP_ID) } as usize)
}

#[test]
#[ignore]
fn m24e_live_no_overlap_status_band_and_esc_close() {
    // M24e gated 真跑 (silent window):
    //  L4 — on EVERY tab the live child rects are pairwise DISJOINT (the
    //       round-32 搜索页 overlap is the regression this pins; unit side is
    //       the pure ledger, this is the real Win32 placement);
    //  L2 — the status row is a full-width band at least TWO font lines tall
    //       and the four-named long hint is carried whole (red probe stays 1);
    //  L6 — ESC closes the dialog from a BUTTON child, from an EDIT child and
    //       from the bare frame — and the SEARCH POPUP's own Esc-hide chain is
    //       untouched (两窗独立: popup Esc hides the popup, settings survives;
    //       settings Esc never hides the popup).
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24e-esc");
    let ns = unique_namespace(&root, "esc");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let config = write_settings_config(&appdata, "F20");
    std::fs::write(
        &config,
        format!(
            "{}\r\n[ui]\r\nwidth_ratio = 0.55\r\ntop_ratio = 0.45\r\ntotal_height_ratio = 0.55\r\nfont_size = 20\r\n",
            std::fs::read_to_string(&config).expect("read seeded config")
        ),
    )
    .expect("seed FOUR off-level rows");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    let status = wait_child(settings, ID_STATUS, "status line");

    let visible_children = || -> Vec<(usize, HWND, RECT)> {
        let mut out = Vec::new();
        let mut after = HWND(std::ptr::null_mut());
        for _ in 0..256 {
            let next = match unsafe {
                FindWindowExW(Some(settings), Some(after), PCWSTR::null(), PCWSTR::null())
            } {
                Ok(h) if !h.0.is_null() => h,
                _ => break,
            };
            if unsafe { IsWindowVisible(next) }.as_bool() {
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetWindowRect(next, &mut rc);
                }
                let id = unsafe { GetWindowLongPtrW(next, GWLP_ID) } as usize;
                out.push((id, next, rc));
            }
            after = next;
        }
        out
    };
    // ---- leg 1 (L4): pairwise-disjoint live rects on all four tabs ----
    for tab in 0..4 {
        if tab > 0 {
            switch_tab_to(
                settings,
                tab,
                // M24f/P4: 搜索页第一行改挂拼音/匹配方式闸（last_query 已迁常规）
                [
                    ID_COMBO_LANG,
                    ID_COMBO_WIDTH,
                    ID_COMBO_PRESET,
                    ID_COMBO_MODE,
                ][tab],
            );
        }
        std::thread::sleep(Duration::from_millis(250));
        let kids = visible_children();
        assert!(
            kids.len() > 6,
            "tab {tab}: the visible set must be populated"
        );
        for a in 0..kids.len() {
            for b in (a + 1)..kids.len() {
                let ra = kids[a].2;
                let rb = kids[b].2;
                let ix0 = ra.left.max(rb.left);
                let iy0 = ra.top.max(rb.top);
                let ix1 = ra.right.min(rb.right);
                let iy1 = ra.bottom.min(rb.bottom);
                assert!(
                    ix0 >= ix1 || iy0 >= iy1,
                    "L4: tab {tab} live rects overlap: id {} {:?} vs id {} {:?}",
                    kids[a].0,
                    ra,
                    kids[b].0,
                    rb
                );
            }
        }
    }

    // ---- leg 2 (L2): full-width 2-line status band + whole named hint ----
    switch_tab_to(settings, 1, ID_COMBO_WIDTH);
    let band = unsafe {
        let mut rc = RECT::default();
        let _ = GetWindowRect(status, &mut rc);
        let mut srect = RECT::default();
        let _ = GetClientRect(settings, &mut srect);
        (
            rc.right - rc.left,
            rc.bottom - rc.top,
            srect.right - srect.left,
        )
    };
    // M24g/Q1: the band starts RIGHT of the nav column (its corner cell
    // belongs to the panel) — still the dominant horizontal run.
    assert!(
        band.0 >= band.2 * 7 / 10,
        "L2+Q1: the status row spans the content side of the nav band: {band:?}"
    );
    // M24i/S1 口径: the band is no longer an always-two-line full-width
    // reserve — it keeps its ONE anchored line and grows upward ONLY when
    // the text needs it (96-DPI fits the named hint on a single line here;
    // the two-line growth path is pinned headless by the pure funnel +
    // layout gate, and the fold scenario rides the round-39 manual card).
    assert!(
        band.1 >= 24,
        "L2+M24i: the anchored status row keeps at least one full line: {band:?}"
    );
    // M24j live leg: 顶边平齐——状态行与导航列 Reset 共用锚行（±1px），
    // 整行仍位于竖分隔线右侧（多行向下生长由无头针钉死）。
    let reset_btn = wait_child(settings, ID_BTN_RESET, "reset (M24j leg)");
    let anchored = unsafe {
        let mut a = RECT::default();
        let mut b = RECT::default();
        let _ = GetWindowRect(status, &mut a);
        let _ = GetWindowRect(reset_btn, &mut b);
        let mut tl = POINT {
            x: a.left,
            y: a.top,
        };
        let _ = ScreenToClient(settings, &mut tl);
        (a.top - b.top, tl.x)
    };
    assert!(
        anchored.0.abs() <= 1,
        "M24j: status and reset share the anchored TOP line: {anchored:?}"
    );
    assert!(
        anchored.1 > 0,
        "M24i/S1: the status row starts right of the nav separator: {anchored:?}"
    );
    let hinted = wait_until(Duration::from_secs(5), || {
        let t = title_of(status);
        t.contains("档位") || t.contains("off-level")
    });
    let hint = title_of(status);
    assert!(
        hinted,
        "L2: the four-row named hint must ride the status line: {hint:?}"
    );
    // bilingual-safe: all FOUR rows must be named (总高度 joined the family)
    assert!(
        (hint.contains("总高度") || hint.contains("Total height"))
            && (hint.contains("宽度") || hint.contains("Width"))
            && (hint.contains("出现位置") || hint.contains("Popup position"))
            && (hint.contains("字号") || hint.contains("Font size")),
        "L2: the long hint names all four rows: {hint:?}"
    );
    assert_eq!(
        send_probe(settings, zr_win::settings::WM_APP_PROBE_STATUS_ERR, 1000),
        Some(1),
        "L2: the named hint stays ERROR-class (red) on the new band"
    );

    // ---- leg 3 (L6): ESC from a BUTTON child closes the window ----
    // The CHECK (not a combo!): a combo click opens the modal track_menu and
    // the thread stops pumping this leg until it lands — the check is the
    // quiet focused BUTTON (btn_esc_proc chain), same WM_KEYDOWN lane.
    switch_tab_to(settings, 0, ID_COMBO_LANG);
    let chk = wait_child(settings, 31, "pinyin check (esc leg)");
    let _ = force_foreground(settings);
    click_button(chk);
    std::thread::sleep(Duration::from_millis(250));
    post_key(chk, WM_KEYDOWN, VK_ESCAPE.0 as u32);
    post_key(chk, WM_KEYUP, VK_ESCAPE.0 as u32);
    let closed = wait_until(Duration::from_secs(5), || {
        find_settings_windows(pid).is_empty()
    });
    assert!(
        closed,
        "L6: ESC over a focused BUTTON must close settings (× 同径)"
    );
    assert!(alive(main), "L6: the main instance survives");

    // ---- leg 4 (L6): ESC from the bare frame closes it too ----
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings2 = wait_settings(pid);
    let _ = force_foreground(settings2);
    post_key(settings2, WM_KEYDOWN, VK_ESCAPE.0 as u32);
    post_key(settings2, WM_KEYUP, VK_ESCAPE.0 as u32);
    let closed2 = wait_until(Duration::from_secs(5), || {
        find_settings_windows(pid).is_empty()
    });
    assert!(
        closed2,
        "L6: ESC with the FRAME focused must close settings"
    );

    // ---- leg 5 (L6): ESC from an EDIT child closes it (hotkey chain) ----
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings3 = wait_settings(pid);
    let hk = wait_child(settings3, ID_EDIT_HOTKEY, "hotkey edit (esc leg)");
    let _ = force_foreground(settings3);
    click_button(hk);
    std::thread::sleep(Duration::from_millis(250));
    post_key(hk, WM_KEYDOWN, VK_ESCAPE.0 as u32);
    post_key(hk, WM_KEYUP, VK_ESCAPE.0 as u32);
    let closed3 = wait_until(Duration::from_secs(5), || {
        find_settings_windows(pid).is_empty()
    });
    assert!(
        closed3,
        "L6: ESC inside the hotkey EDIT must close settings"
    );

    // ---- leg 6 (L6 isolation): popup Esc stays popup-business ----
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings4 = wait_settings(pid);
    unsafe {
        let _ = PostMessageW(Some(main), WM_APP_SHOW, WPARAM(0), LPARAM(0));
    }
    let shown = wait_until(Duration::from_secs(5), || main_visible(main));
    assert!(
        shown,
        "isolation: the popup must summon back while settings is open"
    );
    let edit =
        unsafe { FindWindowExW(Some(main), None, w!("EDIT"), PCWSTR::null()) }.unwrap_or_default();
    assert!(!edit.0.is_null(), "isolation: the popup owns its EDIT");
    post_key(edit, WM_KEYDOWN, VK_ESCAPE.0 as u32);
    post_key(edit, WM_KEYUP, VK_ESCAPE.0 as u32);
    let hidden = wait_until(Duration::from_secs(5), || !main_visible(main));
    assert!(hidden, "isolation: popup Esc still HIDES the popup");
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        alive(settings4),
        "isolation: the popup Esc must NOT touch the settings window"
    );
    assert_eq!(
        find_settings_windows(pid).len(),
        1,
        "isolation: exactly the one settings window survives the popup Esc"
    );
    // and the reverse direction: closing settings leaves the popup chain alone
    unsafe {
        let _ = PostMessageW(Some(settings4), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    assert!(
        wait_until(Duration::from_secs(5), || find_settings_windows(pid)
            .is_empty()),
        "cleanup: settings closes cleanly"
    );
    assert!(alive(main), "cleanup: main survives");
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------
// M24f — nav-column 恢复默认 + four-page row order + EXPANDED fields.
// ---------------------------------------------------------------------------

/// Mirrors of the M24f production ids (settings.rs keeps them private).
const ID_LBL_PINYIN: usize = 95;
const ID_CHK_PINYIN: usize = 31;
const ID_GRP_HISTORY: usize = 13;
const ID_GRP_HOTKEY: usize = 66;
const ID_GRP_EVERYTHING: usize = 12;
const ID_EDIT_SMAX: usize = 35;
const ID_EDIT_EMAX: usize = 40;
const ID_CHK_AUTOSTART: usize = 24;
const ID_LBL_EDITOR: usize = 28;
const ID_BTN_BROWSE: usize = 30;

#[test]
#[ignore]
fn m24f_nav_column_row_order_and_expanded_fields_live() {
    // 静默窗口真跑: P1 恢复默认 stacks in the NAV column below tab 4 (同列同宽);
    // P4 the new row orders read from LIVE rects — 常规 lang < hotkey <
    // last-query < editor < checks-sunk (the history row MOVED in, no orphan
    // stays on 搜索), 搜索 pinyin(95/31, empty box caption) < max < debounce <
    // mode < Everything zone; P3 number/hotkey/field rows EXPAND and flush
    // right with the combo column.
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m24f-nav");
    let ns = unique_namespace(&root, "nav");
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("appdata");
    let _config = write_settings_config(&appdata, "F20");
    let child = spawn_bare(exe, &appdata, &ns);
    let pid = child.child.id();
    let main = wait_main(pid);
    post_wm_command(main, CMD_SETTINGS, 0);
    let settings = wait_settings(pid);
    let client_pt = |id: usize| -> (i32, i32, i32) {
        let c = child_by_id(settings, id).unwrap_or(HWND(std::ptr::null_mut()));
        let mut rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(c, &mut rc);
            let mut tl = POINT {
                x: rc.left,
                y: rc.top,
            };
            let _ = ScreenToClient(settings, &mut tl);
            (tl.x, tl.y, rc.right - rc.left)
        }
    };
    let row_y = |id: usize| -> i32 { client_pt(id).1 };
    let col_x = |id: usize| -> i32 { client_pt(id).0 };
    let box_w = |id: usize| -> i32 { client_pt(id).2 };
    let right_x = |id: usize| -> i32 {
        let (x, _, w) = client_pt(id);
        x + w
    };
    let visible = |id: usize| -> Option<bool> {
        child_by_id(settings, id).map(|c| unsafe { IsWindowVisible(c) }.as_bool())
    };

    // ---- leg 1 (P1): 恢复默认 rides the nav column, NOT the top band ----
    assert!(
        row_y(ID_BTN_RESET) > row_y(ID_TAB_SEARCH),
        "M24f: reset sits BELOW the four tabs"
    );
    assert_eq!(
        col_x(ID_BTN_RESET),
        col_x(ID_TAB_GENERAL),
        "M24f: reset shares the nav column x"
    );
    assert_eq!(
        box_w(ID_BTN_RESET),
        box_w(ID_TAB_GENERAL),
        "M24f: reset 同列同宽 with the tabs"
    );
    // P1 top band released: row 1 sits level with tab 1.
    assert_eq!(
        row_y(ID_COMBO_LANG),
        row_y(ID_TAB_GENERAL),
        "M24f: the released top band levels row 1 with tab 1"
    );

    // ---- leg 1b (M24h/R1): 恢复默认 sinks to the nav column BOTTOM — it
    // shares the status-band row (同排) instead of hugging tab 4 ----
    let bottom_of = |id: usize| -> i32 {
        let c = child_by_id(settings, id).expect("control for bottom");
        let mut rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(c, &mut rc);
            let mut br = POINT {
                x: rc.right,
                y: rc.bottom,
            };
            let _ = ScreenToClient(settings, &mut br);
            br.y
        }
    };
    let client_h = unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(settings, &mut rc);
        rc.bottom
    };
    assert!(
        (bottom_of(ID_BTN_RESET) - bottom_of(ID_STATUS)).abs() <= 4,
        "M24h/R1: reset and the status band share the bottom row"
    );
    assert!(
        bottom_of(ID_BTN_RESET) >= client_h - 40,
        "M24h/R1: reset rides the window bottom, not the tab stack"
    );
    assert!(
        row_y(ID_BTN_RESET) - bottom_of(ID_TAB_SEARCH)
            > bottom_of(ID_TAB_SEARCH) - bottom_of(ID_TAB_GENERAL),
        "M24h/R1: the reset gap dwarfs one tab step (clear separation)"
    );

    // ---- leg 2 (P4 常规): 语言 < 热键 < 上次查询 < 编辑器 < 四勾选沉底 ----
    assert!(
        row_y(ID_COMBO_LANG) < row_y(ID_GRP_HOTKEY)
            && row_y(ID_GRP_HOTKEY) < row_y(ID_GRP_HISTORY)
            && row_y(ID_GRP_HISTORY) < row_y(ID_LBL_EDITOR),
        "M24f: general order lang < hotkey < last-query < editor"
    );
    assert!(
        row_y(ID_CHK_AUTOSTART) > row_y(ID_LBL_EDITOR),
        "M24f: checks sank below the editor row"
    );
    assert_eq!(
        row_y(ID_GRP_HISTORY),
        row_y(ID_COMBO_LQ),
        "last-query row pair"
    );
    assert_eq!(
        visible(ID_COMBO_LQ),
        Some(true),
        "M24f: last_query is VISIBLE on the 常规 page"
    );

    // ---- leg 3 (P4 搜索): 拼音(95/31) → 上限 → 去抖 → 匹配方式 → Everything ----
    switch_tab_to(settings, 3, ID_COMBO_MODE);
    assert_eq!(
        row_y(ID_LBL_PINYIN),
        row_y(ID_CHK_PINYIN),
        "M24f: the pinyin label shares the box row (不再裸勾选)"
    );
    assert!(
        row_y(ID_CHK_PINYIN) < row_y(ID_EDIT_SMAX)
            && row_y(ID_EDIT_SMAX) < row_y(ID_EDIT_DEBOUNCE)
            && row_y(ID_EDIT_DEBOUNCE) < row_y(ID_COMBO_MODE)
            && row_y(ID_COMBO_MODE) < row_y(ID_GRP_EVERYTHING)
            && row_y(ID_GRP_EVERYTHING) < row_y(ID_EDIT_EMAX),
        "M24f: search order pinyin < max < debounce < mode < everything"
    );
    // 无孤儿控件: the history row left the search page for real.
    assert_eq!(
        visible(ID_COMBO_LQ),
        Some(false),
        "M24f: last_query stays HIDDEN while 搜索 is active"
    );
    // The box carries the shared short caption (M24g/Q4 — the old empty
    // caption is history); the label column still names the row.
    let pinyin_lbl = wait_child(settings, ID_LBL_PINYIN, "pinyin label");
    let pinyin_chk = wait_child(settings, ID_CHK_PINYIN, "pinyin box");
    let lbl_text = title_of(pinyin_lbl);
    assert!(
        lbl_text.contains("拼音") || lbl_text.contains("Pinyin"),
        "Q4: the pinyin label reads the meaning: {lbl_text:?}"
    );
    let box_text = title_of(pinyin_chk);
    assert!(
        box_text == "启用" || box_text == "Enable",
        "Q4: the pinyin box caption is the shared short word: {box_text:?}"
    );

    // ---- leg 4 (P3): EXPANDED fields flush the combo column ----
    let mode_right = right_x(ID_COMBO_MODE);
    for id in [ID_EDIT_SMAX, ID_EDIT_DEBOUNCE, ID_EDIT_EMAX] {
        assert_eq!(
            right_x(id),
            mode_right,
            "M24f: numeric edit {id} must flush with the field column"
        );
    }
    // Path rows flush THROUGH the browse button (edit + gap + browse = same right).
    assert_eq!(
        right_x(ID_BTN_BROWSE),
        mode_right,
        "M24f: the editor browse button ends the row flush"
    );
    // M25 re-aim: the hotkey row now ends at the CAPTURE BUTTON (the edit
    // shrank by it) — the flush duty moved with the right edge.
    assert_eq!(
        right_x(ID_BTN_HOTKEY_CAPTURE),
        mode_right,
        "M25: the hotkey capture button flushes the field column"
    );

    // ---- leg 5 (M24g/Q4): 同模 rows on the GENERAL page — 43 pairs the
    // autostart box, the caption is the shared short word ----
    switch_tab_to(settings, 0, ID_COMBO_LANG);
    assert!(
        wait_until(Duration::from_secs(4), || visible(ID_COMBO_LANG)
            == Some(true)),
        "M24g: back to the 常规 page"
    );
    assert_eq!(
        row_y(43),
        row_y(ID_CHK_AUTOSTART),
        "Q4: the autostart label shares the box row"
    );
    assert!(
        col_x(43) < col_x(ID_CHK_AUTOSTART),
        "Q4: label column sits left of the box"
    );
    let auto_chk = wait_child(settings, ID_CHK_AUTOSTART, "autostart box");
    let cap = title_of(auto_chk);
    assert!(
        cap == "启用" || cap == "Enable",
        "Q4: the general box caption is the shared word: {cap:?}"
    );

    // ---- leg 6 (M24g/Q1): the status band starts RIGHT of the nav column
    // (the corner cell belongs to the panel — 三段清晰分界) ----
    let _status = wait_child(settings, ID_STATUS, "status line (Q1 leg)");
    assert!(
        col_x(ID_STATUS) >= col_x(ID_BTN_RESET) + box_w(ID_BTN_RESET),
        "Q1: the status row lives on the content side of the nav band"
    );

    // ---- cleanup ----
    unsafe {
        let _ = PostMessageW(Some(settings), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    assert!(
        wait_until(Duration::from_secs(5), || find_settings_windows(pid)
            .is_empty()),
        "cleanup: settings closes cleanly"
    );
    assert!(alive(main), "cleanup: main survives");
    drop(child);
    let _ = std::fs::remove_dir_all(&root);
}
