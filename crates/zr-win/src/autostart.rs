//! Autostart via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteValueW, RegSetValueExW,
};
use windows::core::PCWSTR;

/// Registry key path under `HKEY_CURRENT_USER`.
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Value name written under `RUN_KEY`.
pub const VALUE_NAME: &str = "ZeroLaunch";

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Formats the `Run` registry value: the executable path wrapped in quotes so
/// paths containing spaces are launched correctly.
pub fn format_autostart_value(exe_path: &Path) -> String {
    format!("\"{}\"", exe_path.display())
}

fn reg_err(operation: &str, err: windows::Win32::Foundation::WIN32_ERROR) -> String {
    format!("{operation} failed: {err:?}")
}

/// Writes (`enabled = true`) or removes (`enabled = false`) the `ZeroLaunch`
/// value under HKCU `Run`. Removing a missing value succeeds.
pub fn set_autostart(exe_path: &Path, enabled: bool) -> Result<(), String> {
    let key_path = wide(RUN_KEY);
    let mut hkey = HKEY::default();
    // SAFETY: all buffers are null-terminated and out-pointers are valid.
    let create_err = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_path.as_ptr()),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if create_err != ERROR_SUCCESS {
        return Err(reg_err("RegCreateKeyExW", create_err));
    }

    let result = if enabled {
        let value = format_autostart_value(exe_path);
        let value_w = wide(&value);
        let value_name = wide(VALUE_NAME);
        // SAFETY: `value_w` lives for the call; REG_SZ bytes include the NUL.
        let bytes =
            unsafe { std::slice::from_raw_parts(value_w.as_ptr().cast::<u8>(), value_w.len() * 2) };
        let err =
            unsafe { RegSetValueExW(hkey, PCWSTR(value_name.as_ptr()), None, REG_SZ, Some(bytes)) };
        if err == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(reg_err("RegSetValueExW", err))
        }
    } else {
        let value_name = wide(VALUE_NAME);
        let err = unsafe { RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr())) };
        if err == ERROR_SUCCESS || err == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(reg_err("RegDeleteValueW", err))
        }
    };
    // SAFETY: `hkey` was opened by RegCreateKeyExW above.
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_key_and_value_names_match_plan() {
        assert_eq!(RUN_KEY, r"Software\Microsoft\Windows\CurrentVersion\Run");
        assert_eq!(VALUE_NAME, "ZeroLaunch");
    }

    #[test]
    fn autostart_value_is_quoted_exe_path() {
        assert_eq!(
            format_autostart_value(Path::new(r"C:\Program Files\ZeroLaunch\zerolaunch.exe")),
            r#""C:\Program Files\ZeroLaunch\zerolaunch.exe""#
        );
        assert_eq!(
            format_autostart_value(Path::new(r"D:\ZeroLaunch\zerolaunch.exe")),
            r#""D:\ZeroLaunch\zerolaunch.exe""#
        );
    }
}
