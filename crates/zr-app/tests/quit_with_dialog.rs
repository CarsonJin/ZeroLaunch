//! Regression: Help/About nested dialog loop + owner shutdown (P1-2/P2-3).
//!
//! Launches the real binary with an isolated temp config/log directory,
//! opens the Help dialog while the popup owner is disabled (true modal), runs
//! a second `--quit`, then asserts:
//! - the second process exits with code 0;
//! - the first instance exits cleanly (code 0);
//! - no `ZeroLaunchDialog` / identified popup window of the first process
//!   remains alive (no dangling nested loop / residual dialog).
//!
//! GATED (PM seq 91 structural gate): every test in this file creates real
//! windows / hotkeys / tray state on this machine and is `#[ignore]`d so the
//! default `cargo test` path NEVER touches the desktop. Run them only in a
//! PM-declared silent window: `cargo test --release -p zr-app --test <name>
//! -- --ignored --test-threads=1`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    BN_CLICKED, FindWindowExW, GetWindowThreadProcessId, IsWindow, PostMessageW, SMTO_ABORTIFHUNG,
    SendMessageTimeoutW, WM_COMMAND,
};
use windows::core::{PCWSTR, w};
use zr_win::single_instance::{INSTANCE_NS_ENV, WM_APP_IDENTIFY, WM_APP_IDENTIFY_REPLY};
use zr_win::tray::CMD_HELP;
use zr_win::window::WINDOW_CLASS_NAME;

const DIALOG_CLASS: PCWSTR = w!("ZeroLaunchDialog");
const ID_OK: usize = 1;
const ID_CANCEL: usize = 2;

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

fn temp_root() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "zerolaunch-quit-dialog-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp root");
    dir
}

fn unique_namespace(root: &Path) -> String {
    root.file_name()
        .and_then(|name| name.to_str())
        .map(|name| format!("test-{name}"))
        .unwrap_or_else(|| format!("test-{}", std::process::id()))
}

fn write_config(dir: &Path) -> PathBuf {
    let path = dir.join("config.toml");
    let text = r#"[general]
autostart = false
hide_on_focus_loss = false
language = "zh-CN"

[hotkey]
binding = "Ctrl+Alt+Shift+F12"

[everything]
enabled = false
max_results = 0
"#;
    std::fs::write(&path, text).expect("write temp config");
    path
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
    let mut after: Option<HWND> = None;
    for _ in 0..128 {
        let hwnd = match unsafe { FindWindowExW(None, after, DIALOG_CLASS, PCWSTR::null()) } {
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

#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn quit_with_open_help_dialog_closes_dialog_and_exits_cleanly() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root();
    let config = write_config(&root);
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("create appdata");
    let namespace = unique_namespace(&root);

    let mut first = ChildGuard::new(
        Command::new(exe)
            .arg("--config")
            .arg(&config)
            .env("APPDATA", &appdata)
            .env(INSTANCE_NS_ENV, &namespace)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn first instance"),
    );
    let first_pid = first.child.id();
    let main_hwnd = wait_until(Duration::from_secs(10), || unsafe {
        identified_window(first_pid)
    })
    .expect("first instance window should appear");

    // Open Help via the same CMD_HELP path the tray menu uses.
    unsafe {
        PostMessageW(Some(main_hwnd), WM_COMMAND, WPARAM(CMD_HELP), LPARAM(0))
            .expect("post CMD_HELP");
    }
    let dialog = wait_until(Duration::from_secs(5), || unsafe {
        dialog_window_for_pid(first_pid)
    })
    .expect("help dialog should open");
    assert!(
        unsafe { IsWindow(Some(dialog)).as_bool() },
        "dialog handle should be live"
    );
    wait_until(Duration::from_secs(2), || {
        (!unsafe { IsWindowEnabled(main_hwnd).as_bool() }).then_some(())
    })
    .expect("owner popup must be disabled while Help dialog is open (true modal)");

    // Second launch `--quit` must close the live dialog and let the owner exit.
    let quit = Command::new(exe)
        .args(["--quit", "--config", config.to_str().expect("utf8 config")])
        .env("APPDATA", &appdata)
        .env(INSTANCE_NS_ENV, &namespace)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("run --quit");
    assert!(quit.success(), "--quit should exit with code 0: {quit:?}");

    let status = wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait first")
    })
    .expect("first instance should exit after --quit with open dialog");
    assert!(
        status.success(),
        "first instance should exit cleanly with code 0, got {status:?}"
    );
    assert!(
        !unsafe { IsWindow(Some(main_hwnd)).as_bool() },
        "main window must be destroyed"
    );
    assert_eq!(
        unsafe { dialog_window_for_pid(first_pid) },
        None,
        "no residual ZeroLaunchDialog window may remain"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn instance_namespace_isolates_concurrent_test_instances() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root();
    let base_ns = unique_namespace(&root);
    let foreign_ns = format!("{base_ns}-foreign");
    let isolated_ns = format!("{base_ns}-isolated");

    let foreign_appdata = root.join("foreign-appdata");
    std::fs::create_dir_all(&foreign_appdata).expect("create foreign appdata");
    let foreign_dir = root.join("foreign");
    std::fs::create_dir_all(&foreign_dir).expect("create foreign dir");
    let foreign_config = write_config(&foreign_dir);

    let mut foreign = ChildGuard::new(
        Command::new(exe)
            .arg("--config")
            .arg(&foreign_config)
            .env("APPDATA", &foreign_appdata)
            .env(INSTANCE_NS_ENV, &foreign_ns)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn foreign instance"),
    );
    let foreign_pid = foreign.child.id();
    let foreign_hwnd = wait_until(Duration::from_secs(10), || unsafe {
        identified_window(foreign_pid)
    })
    .expect("foreign-namespace instance window should appear");

    let isolated_dir = root.join("isolated");
    std::fs::create_dir_all(&isolated_dir).expect("create isolated dir");
    let isolated_config = write_config(&isolated_dir);
    let isolated_appdata = root.join("isolated-appdata");
    std::fs::create_dir_all(&isolated_appdata).expect("create isolated appdata");
    let mut isolated = ChildGuard::new(
        Command::new(exe)
            .arg("--config")
            .arg(&isolated_config)
            .env("APPDATA", &isolated_appdata)
            .env(INSTANCE_NS_ENV, &isolated_ns)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn isolated instance"),
    );
    let isolated_pid = isolated.child.id();
    let isolated_hwnd = wait_until(Duration::from_secs(5), || unsafe {
        identified_window(isolated_pid)
    });
    let Some(_) = isolated_hwnd else {
        let exit = isolated.try_wait().expect("try_wait isolated");
        panic!(
            "isolated-namespace instance must not contend with the foreign-namespace instance; exited={exit:?}"
        );
    };

    let quit_isolated = Command::new(exe)
        .args([
            "--quit",
            "--config",
            isolated_config.to_str().expect("utf8 config"),
        ])
        .env("APPDATA", &isolated_appdata)
        .env(INSTANCE_NS_ENV, &isolated_ns)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("run isolated --quit");
    assert!(
        quit_isolated.success(),
        "isolated --quit should exit with code 0: {quit_isolated:?}"
    );
    let status = wait_until(Duration::from_secs(5), || {
        isolated.try_wait().expect("try_wait isolated")
    })
    .expect("isolated instance should exit after its --quit");
    assert!(
        status.success(),
        "isolated instance should exit cleanly, got {status:?}"
    );
    assert!(
        !unsafe { IsWindow(Some(isolated_hwnd.unwrap_or(HWND::default()))).as_bool() },
        "isolated window must be destroyed"
    );
    assert!(
        unsafe { IsWindow(Some(foreign_hwnd)).as_bool() },
        "foreign-namespace instance must stay alive when another namespace quits"
    );
    assert_eq!(
        foreign.try_wait().expect("try_wait foreign"),
        None,
        "foreign-namespace instance must still be running"
    );

    let quit_foreign = Command::new(exe)
        .args([
            "--quit",
            "--config",
            foreign_config.to_str().expect("utf8 config"),
        ])
        .env("APPDATA", &foreign_appdata)
        .env(INSTANCE_NS_ENV, &foreign_ns)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("run foreign --quit");
    assert!(
        quit_foreign.success(),
        "foreign --quit should exit with code 0: {quit_foreign:?}"
    );
    let status = wait_until(Duration::from_secs(5), || {
        foreign.try_wait().expect("try_wait foreign")
    })
    .expect("foreign instance should exit after its --quit");
    assert!(
        status.success(),
        "foreign instance should exit cleanly, got {status:?}"
    );
    assert!(
        !unsafe { IsWindow(Some(foreign_hwnd)).as_bool() },
        "foreign window must be destroyed"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn closing_help_dialogs_normally_keeps_app_alive_until_quit() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root();
    let config = write_config(&root);
    let appdata = root.join("appdata");
    std::fs::create_dir_all(&appdata).expect("create appdata");
    let namespace = unique_namespace(&root);

    let mut first = ChildGuard::new(
        Command::new(exe)
            .arg("--config")
            .arg(&config)
            .env("APPDATA", &appdata)
            .env(INSTANCE_NS_ENV, &namespace)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn first instance"),
    );
    let first_pid = first.child.id();
    let main_hwnd = wait_until(Duration::from_secs(10), || unsafe {
        identified_window(first_pid)
    })
    .expect("first instance window should appear");

    for (command_id, label) in [(ID_OK, "OK"), (ID_CANCEL, "Cancel")] {
        unsafe {
            PostMessageW(Some(main_hwnd), WM_COMMAND, WPARAM(CMD_HELP), LPARAM(0))
                .expect("post CMD_HELP");
        }
        let dialog = wait_until(Duration::from_secs(5), || unsafe {
            dialog_window_for_pid(first_pid)
        })
        .unwrap_or_else(|| panic!("help dialog should open before {label}"));
        wait_until(Duration::from_secs(2), || {
            (!unsafe { IsWindowEnabled(main_hwnd).as_bool() }).then_some(())
        })
        .unwrap_or_else(|| panic!("owner popup must be disabled while Help is open ({label})"));

        let wparam = WPARAM(command_id | ((BN_CLICKED as usize) << 16));
        unsafe {
            PostMessageW(Some(dialog), WM_COMMAND, wparam, LPARAM(0))
                .unwrap_or_else(|e| panic!("post dialog {label}: {e}"));
        }
        wait_until(Duration::from_secs(5), || {
            (!unsafe { IsWindow(Some(dialog)).as_bool() }).then_some(())
        })
        .unwrap_or_else(|| panic!("help dialog should close after {label}"));

        if let Some(status) = wait_until(Duration::from_millis(500), || {
            first.try_wait().expect("try_wait first")
        }) {
            panic!("closing Help via {label} must not exit the app, but it exited with {status:?}");
        }
        assert!(
            unsafe { IsWindow(Some(main_hwnd)).as_bool() },
            "main window must stay alive after closing Help via {label}"
        );
        assert!(
            unsafe { IsWindowEnabled(main_hwnd).as_bool() },
            "owner popup must be re-enabled after closing Help via {label}"
        );
        assert_eq!(
            unsafe { dialog_window_for_pid(first_pid) },
            None,
            "no dialog may remain after closing via {label}"
        );
    }

    let quit = Command::new(exe)
        .args(["--quit", "--config", config.to_str().expect("utf8 config")])
        .env("APPDATA", &appdata)
        .env(INSTANCE_NS_ENV, &namespace)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("run --quit");
    assert!(quit.success(), "--quit should exit with code 0: {quit:?}");

    let status = wait_until(Duration::from_secs(5), || {
        first.try_wait().expect("try_wait first")
    })
    .expect("first instance should exit after --quit");
    assert!(
        status.success(),
        "first instance should exit cleanly with code 0, got {status:?}"
    );
    assert!(
        !unsafe { IsWindow(Some(main_hwnd)).as_bool() },
        "main window must be destroyed after --quit"
    );
    assert_eq!(
        unsafe { dialog_window_for_pid(first_pid) },
        None,
        "no residual ZeroLaunchDialog window may remain"
    );

    let _ = std::fs::remove_dir_all(&root);
}
