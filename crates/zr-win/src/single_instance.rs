//! Single-instance guard: named mutex + window wake-up message.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, WPARAM,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowExW, GetWindowThreadProcessId, PostMessageW,
    SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_APP,
};
use windows::core::PCWSTR;

use crate::window::WINDOW_CLASS_NAME;

/// Named mutex used for single-instance detection.
pub const MUTEX_NAME: &str = r"Local\ZeroLaunch.SingleInstance";

/// Test-only environment variable that scopes the single-instance mutex and
/// window wake-up targeting to an isolated namespace. Unset in normal use, so
/// user-visible behavior is unchanged.
pub const INSTANCE_NS_ENV: &str = "ZEROLAUNCH_INSTANCE_NS";

/// Posted to the running instance window to show the search box.
pub const WM_APP_SHOW: u32 = WM_APP + 3;
/// Posted to the running instance window to request a graceful exit.
pub const WM_APP_QUIT: u32 = WM_APP + 4;
/// Self-identification probe sent to candidate windows of our class. Old M0
/// windows share `ZeroLaunchSmokeWindow` but do not answer this message.
pub const WM_APP_IDENTIFY: u32 = WM_APP + 11;
/// Reply value returned by current ZeroLaunch windows for
/// [`WM_APP_IDENTIFY`] ("ZLNC" magic).
pub const WM_APP_IDENTIFY_REPLY: usize = 0x5A4C_4E43;
/// Namespace probe: replies with [`current_namespace_id`] so a namespaced
/// launch only wakes the instance in its own namespace.
pub const WM_APP_IDENTIFY_NS: u32 = WM_APP + 12;

/// Result of acquiring the single-instance mutex.
pub enum AcquireOutcome {
    /// This process owns the instance; the handle closes on drop.
    Acquired(SingleInstance),
    /// Another instance already owns the mutex.
    AlreadyRunning,
}

/// Owned handle to the single-instance mutex.
pub struct SingleInstance {
    handle: HANDLE,
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        // SAFETY: `handle` is owned by this guard and closed exactly once.
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

fn instance_namespace() -> Option<String> {
    std::env::var(INSTANCE_NS_ENV)
        .ok()
        .filter(|ns| !ns.is_empty())
}

/// FNV-1a 64-bit hash of the namespace string (0 means the default namespace).
fn namespace_hash(namespace: Option<&str>) -> usize {
    let Some(namespace) = namespace else {
        return 0;
    };
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in namespace.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    if hash == 0 { 1 } else { hash as usize }
}

/// Identifier of the active instance namespace; 0 when the env var is unset.
pub fn current_namespace_id() -> usize {
    namespace_hash(instance_namespace().as_deref())
}

fn mutex_name_for(namespace: Option<&str>) -> String {
    match namespace {
        None => MUTEX_NAME.to_string(),
        Some(namespace) => format!(
            "{MUTEX_NAME}.ns-{:016x}",
            namespace_hash(Some(namespace)) as u64
        ),
    }
}

/// Attempts to become the single running instance.
pub fn acquire() -> Result<AcquireOutcome, String> {
    let namespace = instance_namespace();
    let name = windows::core::HSTRING::from(mutex_name_for(namespace.as_deref()));
    // SAFETY: `name` is a valid wide NUL-terminated string for the call.
    let handle = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }
        .map_err(|e| format!("CreateMutexW failed: {e}"))?;
    // SAFETY: reading the calling thread's last-error value.
    let last = unsafe { GetLastError() };
    if last == ERROR_ALREADY_EXISTS {
        // SAFETY: close the handle we just opened; we do not own the instance.
        let _ = unsafe { CloseHandle(handle) };
        Ok(AcquireOutcome::AlreadyRunning)
    } else {
        Ok(AcquireOutcome::Acquired(SingleInstance { handle }))
    }
}

/// Finds a current ZeroLaunch window by enumerating windows of our class and
/// requiring the [`WM_APP_IDENTIFY`] reply. Old M0 windows share the class
/// name (and may coexist with a newer instance), so `FindWindowW` alone could
/// deliver the wake/quit message to the wrong process.
fn find_identified_window(namespace_id: usize) -> Option<HWND> {
    let mut after: Option<HWND> = None;
    for _ in 0..64 {
        // SAFETY: class name is a static wide string; `after` is either None
        // (start at the top) or a window returned by the previous iteration.
        let hwnd = match unsafe { FindWindowExW(None, after, WINDOW_CLASS_NAME, PCWSTR::null()) } {
            Ok(hwnd) if !hwnd.0.is_null() => hwnd,
            _ => break,
        };
        let mut reply: usize = 0;
        // SAFETY: bounded send to a live window of our class; a hung/foreign
        // window simply yields 0 and is skipped without blocking the UI.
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
            if namespace_id == 0 {
                return Some(hwnd);
            }
            let mut ns_reply: usize = 0;
            // SAFETY: same bounded send as above; pre-namespace instances
            // ignore this message and are rejected by the non-zero check.
            let ns_ok = unsafe {
                SendMessageTimeoutW(
                    hwnd,
                    WM_APP_IDENTIFY_NS,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG,
                    100,
                    Some(&mut ns_reply),
                )
            };
            if ns_ok.0 != 0 && ns_reply == namespace_id {
                return Some(hwnd);
            }
        }
        after = Some(hwnd);
    }
    None
}

/// Finds the running instance's hidden window (verified via
/// [`WM_APP_IDENTIFY`], and by namespace when [`INSTANCE_NS_ENV`] is set) and
/// posts `message` to it. Retries briefly because a second launch may race the
/// first instance's window creation.
///
/// M7/D1: a second instance started by the user (Explorer double-click) holds
/// the system's foreground right, the background first instance does not.
/// Forwarding that right via `AllowSetForegroundWindow` before the post is
/// what lets a wake message show+focus the popup like the hotkey does; the
/// call is best-effort (it fails when this process is not the foreground
/// starter, which is exactly the automated-test case).
pub fn notify_existing(message: u32, timeout: Duration) -> bool {
    let namespace_id = current_namespace_id();
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(hwnd) = find_identified_window(namespace_id) {
            if message == WM_APP_SHOW {
                let mut pid = 0u32;
                // SAFETY: reading the owning pid of a live window we verified.
                unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
                if pid != 0 {
                    // SAFETY: documented best-effort foreground hand-off.
                    let _ = unsafe { AllowSetForegroundWindow(pid) };
                }
            }
            // SAFETY: posting a custom message is safe for any live window.
            if unsafe { PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0)) }.is_ok() {
                return true;
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::WINDOW_CLASS_NAME_STR;

    #[test]
    fn mutex_and_message_constants_are_distinct() {
        assert_eq!(MUTEX_NAME, r"Local\ZeroLaunch.SingleInstance");
        assert_eq!(WM_APP_SHOW, WM_APP + 3);
        assert_eq!(WM_APP_QUIT, WM_APP + 4);
        assert_ne!(WM_APP_SHOW, WM_APP_QUIT);
        assert_eq!(WM_APP_IDENTIFY, WM_APP + 11);
        assert_eq!(WM_APP_IDENTIFY_NS, WM_APP + 12);
        assert_ne!(WM_APP_IDENTIFY, crate::tray::WM_APP_TRAY);
        assert_ne!(WM_APP_IDENTIFY, crate::window::WM_APP_RESULTS);
        assert_ne!(WM_APP_IDENTIFY, crate::window::WM_APP_INDEX_READY);
        assert_ne!(WM_APP_IDENTIFY_REPLY, 0);
        assert_ne!(WINDOW_CLASS_NAME_STR, "");
    }

    #[test]
    fn namespace_scoping_changes_mutex_and_id_without_changing_default() {
        assert_eq!(mutex_name_for(None), MUTEX_NAME);
        assert_eq!(namespace_hash(None), 0);

        let hash_a = namespace_hash(Some("namespace-a"));
        let hash_b = namespace_hash(Some("namespace-b"));
        assert_ne!(hash_a, 0);
        assert_ne!(hash_b, 0);
        assert_ne!(hash_a, hash_b);

        let name_a = mutex_name_for(Some("namespace-a"));
        let name_b = mutex_name_for(Some("namespace-b"));
        assert!(name_a.starts_with(MUTEX_NAME));
        assert_ne!(name_a, MUTEX_NAME);
        assert_ne!(name_a, name_b);
        assert_eq!(name_a, mutex_name_for(Some("namespace-a")));
    }
}
