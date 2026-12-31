//! Platform abstraction traits (plan §4.4). Definitions only: Win32
//! implementations live in `zr-win` (M2+); tests and future platforms provide
//! their own implementations.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

/// Reason a file search failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileSearchError {
    /// Everything IPC is unavailable (not installed / not running / IPC error).
    /// Callers degrade silently (requirement 4).
    Unavailable,
    /// Everything rejected the query (e.g. invalid regex).
    Query(String),
}

/// Rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

/// Primary monitor work area and DPI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorInfo {
    pub work_area: ScreenRect,
    pub dpi: u32,
}

/// One application discovered by the platform index source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRecord {
    /// Display name (e.g. `.lnk` file stem).
    pub name: String,
    /// Target executable path.
    pub path: PathBuf,
    /// M12/G3: `.lnk` path the record was resolved from (icon source; the
    /// shell resolves `GetIconLocation` with exe fallback when extracting).
    /// `None` for sources without a shortcut file.
    pub icon_source: Option<PathBuf>,
}

/// Global hotkey registration (`RegisterHotKey` / `UnregisterHotKey`).
pub trait HotkeyService {
    /// Registers the global hotkey described by `binding` (e.g. `"Alt+E"`).
    fn register(&mut self, binding: &str) -> Result<(), String>;
    /// Unregisters the current hotkey; no-op when none is registered.
    fn unregister(&mut self);
}

/// Tray icon and menu (`Shell_NotifyIconW` + `TrackPopupMenuEx`).
pub trait TrayService {
    /// Installs the tray icon with `tooltip`.
    fn install(&mut self, tooltip: &str) -> Result<(), String>;
    /// Updates the tray tooltip.
    fn update_tooltip(&mut self, tooltip: &str) -> Result<(), String>;
    /// Removes the tray icon.
    fn remove(&mut self);
}

/// Opening paths/files, running commands and Recycle Bin deletion
/// (`ShellExecuteW`, `CreateProcessW`, `SHFileOperationW`).
pub trait ShellService {
    /// Opens a directory in Explorer or a file with its default program.
    fn open(&mut self, path: &Path) -> Result<(), String>;
    /// M30: opens a web target (`http(s)://…` site or `mailto:…` address)
    /// with the system default handler. Implementations must fail soft —
    /// error string to the status line, never a dialog.
    fn open_url(&mut self, url: &str) -> Result<(), String>;
    /// Reveals `path` in Explorer (M7/T2): directories open themselves, files
    /// get selected inside their parent folder.
    fn reveal(&mut self, path: &Path) -> Result<(), String>;
    /// Runs a command with explicit program, arguments, working directory and
    /// console visibility (`show_console`). `temp_script` is the caller-owned
    /// temporary script file (multiline commands) to delete after the child
    /// exits; `None` deletes nothing (never inferred from `args`).
    fn run_command(
        &mut self,
        program: &str,
        args: &[String],
        working_dir: &Path,
        show_console: bool,
        temp_script: Option<&Path>,
    ) -> Result<(), String>;
    /// M12/G5: launch `editor` with `file` (row menu "用文本编辑打开").
    /// Implementations must not flash a console window (CREATE_NO_WINDOW).
    fn edit(&mut self, file: &Path, editor: &Path) -> Result<(), String>;
    /// Moves a file/directory to the Recycle Bin (`FOF_ALLOWUNDO`).
    fn move_to_recycle_bin(&mut self, path: &Path) -> Result<(), String>;
}

/// Plain-text clipboard access (`OpenClipboard`).
pub trait ClipboardService {
    /// Reads clipboard text; `Err` when the clipboard has no text.
    fn read_text(&mut self) -> Result<String, String>;
    /// Replaces the clipboard with plain text.
    fn write_text(&mut self, text: &str) -> Result<(), String>;
}

/// Enumerates installed applications (Start Menu `.lnk` + `IShellLinkW`).
pub trait AppIndexSource {
    fn enumerate(&self) -> Result<Vec<AppRecord>, String>;
}

/// Asynchronous file search backend (Everything IPC).
pub trait FileSearchService {
    /// Cheap availability probe run once at startup.
    fn probe(&mut self) -> bool;
    /// Returns up to `max_results` full paths, or `Unavailable` when
    /// Everything cannot be reached (caller disables the provider silently).
    fn search(&mut self, query: &str, max_results: usize) -> Result<Vec<PathBuf>, FileSearchError>;
    /// Starts an asynchronous search and returns a receiver for its result.
    /// The default implementation runs the synchronous search immediately so
    /// test doubles keep simple behaviour; real backends queue work on a
    /// worker thread and return without blocking the UI thread.
    fn search_async(
        &mut self,
        query: &str,
        max_results: usize,
    ) -> Receiver<Result<Vec<PathBuf>, FileSearchError>> {
        let result = self.search(query, max_results);
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = tx.send(result);
        rx
    }
    /// Updates the backend's regex mode after a config hot reload.
    fn set_regex(&mut self, _regex: bool) {}
}

/// System information and OS integration (`GetUserDefaultLocaleName`,
/// `GetMonitorInfoW`, `SHQueryUserNotificationState`, HKCU `Run`).
pub trait SystemService {
    /// System locale tag such as `"zh-CN"` or `"en-US"`.
    fn system_locale(&self) -> String;
    /// Primary monitor work area and DPI.
    fn primary_monitor(&self) -> MonitorInfo;
    /// `true` when a fullscreen application currently owns the foreground.
    fn is_fullscreen(&self) -> bool;
    /// Writes or removes the HKCU `Run` entry for `exe_path`.
    fn set_autostart(&mut self, exe_path: &Path, enabled: bool) -> Result<(), String>;
}

/// Injectable wall clock.
pub trait Clock {
    /// Milliseconds since the Unix epoch.
    fn now_unix_millis(&self) -> u64;
}

/// Injectable process environment.
pub trait Env {
    /// Reads an environment variable; `None` when unset.
    fn var(&self, name: &str) -> Option<String>;
    /// Temporary directory (`%TEMP%`).
    fn temp_dir(&self) -> PathBuf;
    /// Path of the running executable.
    fn current_exe(&self) -> Result<PathBuf, String>;
    /// Current process id (used in temp script names).
    fn process_id(&self) -> u32;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compile-time proof that the traits are object-safe and can be mocked.
    struct MockShell {
        opened: Vec<PathBuf>,
        urls: Vec<String>,
    }

    impl ShellService for MockShell {
        fn open(&mut self, path: &Path) -> Result<(), String> {
            self.opened.push(path.to_path_buf());
            Ok(())
        }
        fn open_url(&mut self, url: &str) -> Result<(), String> {
            self.urls.push(url.to_string());
            Ok(())
        }
        fn reveal(&mut self, path: &Path) -> Result<(), String> {
            self.opened.push(path.to_path_buf());
            Ok(())
        }
        fn run_command(
            &mut self,
            _program: &str,
            _args: &[String],
            _working_dir: &Path,
            _show_console: bool,
            _temp_script: Option<&Path>,
        ) -> Result<(), String> {
            Ok(())
        }
        fn edit(&mut self, file: &Path, _editor: &Path) -> Result<(), String> {
            self.opened.push(file.to_path_buf());
            Ok(())
        }
        fn move_to_recycle_bin(&mut self, _path: &Path) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn traits_are_object_safe_and_mockable() {
        let mut shell = MockShell {
            opened: Vec::new(),
            urls: Vec::new(),
        };
        {
            let service: &mut dyn ShellService = &mut shell;
            service.open(Path::new(r"C:\Windows")).expect("mock open");
        }
        assert_eq!(shell.opened, vec![PathBuf::from(r"C:\Windows")]);

        fn accepts_hotkey(_h: &mut dyn HotkeyService) {}
        fn accepts_tray(_t: &mut dyn TrayService) {}
        fn accepts_clipboard(_c: &mut dyn ClipboardService) {}
        fn accepts_apps(_a: &dyn AppIndexSource) {}
        fn accepts_files(_f: &mut dyn FileSearchService) {}
        fn accepts_system(_s: &mut dyn SystemService) {}
        fn accepts_clock(_c: &dyn Clock) {}
        fn accepts_env(_e: &dyn Env) {}
        let _ = (
            accepts_hotkey,
            accepts_tray,
            accepts_clipboard,
            accepts_apps,
            accepts_files,
            accepts_system,
            accepts_clock,
            accepts_env,
        );
    }

    #[test]
    fn screen_rect_is_copy_and_comparable() {
        let rect = ScreenRect {
            left: 0,
            top: 0,
            width: 1920,
            height: 1040,
        };
        let copy = rect;
        assert_eq!(rect, copy);
    }
}
