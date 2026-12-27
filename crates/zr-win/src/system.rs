//! Win32 implementations of `SystemService`, `Env` and `Clock`.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Globalization::GetUserDefaultLocaleName;
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use zr_core::platform::{Clock, Env, MonitorInfo, SystemService};

use crate::{autostart, fullscreen, monitor};

/// Attaches stdout/stderr to the parent console when the GUI-subsystem exe is
/// invoked from an interactive console (best-effort; ignores failures).
pub fn attach_parent_console() {
    // SAFETY: parameterless console attach; harmless when there is no parent
    // console (e.g. launched from Start Menu) or stdio is redirected.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Trims the current process working set (`SetProcessWorkingSetSize(-1, -1)`),
/// releasing shared DLL pages left mapped by short-lived work such as the
/// Start Menu Shell/COM scan. Private bytes are unaffected.
pub fn trim_working_set() -> Result<(), String> {
    // SAFETY: GetCurrentProcess returns a pseudo handle for this process;
    // usize::MAX (-1) values ask the OS to trim as much as possible.
    unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) }
        .map_err(|e| format!("SetProcessWorkingSetSize failed: {e}"))
}

/// Windows implementation of `SystemService`.
#[derive(Debug, Default)]
pub struct WinSystem;

impl SystemService for WinSystem {
    fn system_locale(&self) -> String {
        // LOCALE_NAME_MAX_LENGTH is 85 on Windows.
        let mut buffer = [0u16; 85];
        // SAFETY: buffer is valid and large enough for LOCALE_NAME_MAX_LENGTH.
        let len = unsafe { GetUserDefaultLocaleName(&mut buffer) };
        if len > 1 {
            let end = (len as usize).saturating_sub(1);
            let tag = String::from_utf16_lossy(&buffer[..end]);
            if !tag.is_empty() {
                return tag;
            }
        }
        "en-US".to_string()
    }

    fn primary_monitor(&self) -> MonitorInfo {
        monitor::primary_monitor_info()
    }

    fn is_fullscreen(&self) -> bool {
        fullscreen::is_fullscreen()
    }

    fn set_autostart(&mut self, exe_path: &Path, enabled: bool) -> Result<(), String> {
        autostart::set_autostart(exe_path, enabled)
    }
}

/// Real process environment.
#[derive(Debug, Default)]
pub struct WinEnv;

impl Env for WinEnv {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn temp_dir(&self) -> PathBuf {
        std::env::temp_dir()
    }

    fn current_exe(&self) -> Result<PathBuf, String> {
        std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))
    }

    fn process_id(&self) -> u32 {
        std::process::id()
    }
}

/// Wall clock backed by `SystemTime`.
#[derive(Debug, Default)]
pub struct WinClock;

impl Clock for WinClock {
    fn now_unix_millis(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_looks_like_bcp47_tag() {
        let locale = WinSystem.system_locale();
        assert!(!locale.is_empty());
        assert!(
            locale.contains('-'),
            "locale tag should contain '-': {locale}"
        );
    }

    #[test]
    fn env_reports_process_and_temp() {
        let env = WinEnv;
        assert_ne!(env.process_id(), 0);
        assert!(env.temp_dir().is_absolute());
        assert!(env.current_exe().is_ok());
    }

    #[test]
    fn clock_returns_plausible_epoch_millis() {
        let now = WinClock.now_unix_millis();
        // After 2020-01-01.
        assert!(now > 1_577_836_800_000);
    }
}
