//! Global hotkey registration and binding parser (`RegisterHotKey`).
//!
//! Bindings look like `Alt+E`, `Ctrl+Shift+Space`, `Win+F1`. The key must be
//! accompanied by at least one modifier; `MOD_NOREPEAT` is always added.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_HOME, VK_INSERT,
    VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use zr_core::platform::HotkeyService;

/// Hotkey id used with `RegisterHotKey` / `WM_HOTKEY`.
pub const HOTKEY_ID: i32 = 1;

/// Default modifiers: Alt without auto-repeat.
pub const DEFAULT_MODIFIERS: HOT_KEY_MODIFIERS = HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_NOREPEAT.0);

/// Default virtual key: `E` → binding is Alt+E.
pub const DEFAULT_VK: u32 = VK_E_VK;

const VK_E_VK: u32 = b'E' as u32;

/// Parsed hotkey binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub modifiers: HOT_KEY_MODIFIERS,
    pub vk: u32,
}

/// Parses a binding string such as `"Alt+E"` into modifiers and virtual key.
pub fn parse_binding(binding: &str) -> Result<Binding, String> {
    let tokens: Vec<&str> = binding.split('+').map(str::trim).collect();
    if tokens.is_empty() || tokens.iter().any(|t| t.is_empty()) {
        return Err(format!("invalid hotkey binding: '{binding}'"));
    }
    let (key_token, modifier_tokens) = tokens.split_last().expect("non-empty tokens");
    let mut modifiers = MOD_NOREPEAT.0;
    let mut has_modifier = false;
    for token in modifier_tokens {
        match token.to_ascii_lowercase().as_str() {
            "alt" => {
                modifiers |= MOD_ALT.0;
                has_modifier = true;
            }
            "ctrl" | "control" => {
                modifiers |= MOD_CONTROL.0;
                has_modifier = true;
            }
            "shift" => {
                modifiers |= MOD_SHIFT.0;
                has_modifier = true;
            }
            "win" | "super" | "windows" => {
                modifiers |= MOD_WIN.0;
                has_modifier = true;
            }
            other => return Err(format!("unknown hotkey modifier: '{other}'")),
        }
    }
    if !has_modifier {
        return Err(format!(
            "hotkey binding requires at least one modifier: '{binding}'"
        ));
    }
    let vk = parse_key(key_token)?;
    Ok(Binding {
        modifiers: HOT_KEY_MODIFIERS(modifiers),
        vk,
    })
}

fn parse_key(token: &str) -> Result<u32, String> {
    let upper = token.to_ascii_uppercase();
    if upper.len() == 1 {
        let ch = upper.as_bytes()[0];
        if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
            return Ok(ch as u32);
        }
    }
    if let Some(rest) = upper.strip_prefix('F')
        && let Ok(n) = rest.parse::<u32>()
        && (1..=24).contains(&n)
    {
        return Ok(VK_F1.0 as u32 + (n - 1));
    }
    let vk = match upper.as_str() {
        "SPACE" => VK_SPACE.0 as u32,
        "TAB" => VK_TAB.0 as u32,
        "ENTER" | "RETURN" => VK_RETURN.0 as u32,
        "ESC" | "ESCAPE" => VK_ESCAPE.0 as u32,
        "BACKSPACE" | "BACK" => VK_BACK.0 as u32,
        "DELETE" | "DEL" => VK_DELETE.0 as u32,
        "INSERT" | "INS" => VK_INSERT.0 as u32,
        "HOME" => VK_HOME.0 as u32,
        "END" => VK_END.0 as u32,
        "PAGEUP" | "PGUP" => VK_PRIOR.0 as u32,
        "PAGEDOWN" | "PGDN" => VK_NEXT.0 as u32,
        "UP" => VK_UP.0 as u32,
        "DOWN" => VK_DOWN.0 as u32,
        "LEFT" => VK_LEFT.0 as u32,
        "RIGHT" => VK_RIGHT.0 as u32,
        other => return Err(format!("unknown hotkey key: '{other}'")),
    };
    Ok(vk)
}

/// Registers the default Alt+E hotkey on `hwnd`.
pub fn register(hwnd: HWND) -> Result<(), windows::core::Error> {
    unsafe { RegisterHotKey(Some(hwnd), HOTKEY_ID, DEFAULT_MODIFIERS, DEFAULT_VK) }
}

/// Registers the hotkey described by `binding`; returns a readable error.
pub fn register_with_binding(hwnd: HWND, binding: &str) -> Result<(), String> {
    let parsed = parse_binding(binding)?;
    // SAFETY: `hwnd` is a live window; the id is unique per window.
    unsafe { RegisterHotKey(Some(hwnd), HOTKEY_ID, parsed.modifiers, parsed.vk) }
        .map_err(|e| format!("RegisterHotKey('{binding}') failed: {e}"))
}

/// Unregisters the hotkey (safe to call even if registration failed).
pub fn unregister(hwnd: HWND) {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
    }
}

/// `HotkeyService` adapter bound to a window handle.
pub struct WinHotkeyService {
    hwnd: HWND,
}

impl WinHotkeyService {
    pub fn new(hwnd: HWND) -> Self {
        Self { hwnd }
    }
}

impl HotkeyService for WinHotkeyService {
    fn register(&mut self, binding: &str) -> Result<(), String> {
        register_with_binding(self.hwnd, binding)
    }

    fn unregister(&mut self) {
        unregister(self.hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_binding_is_alt_e() {
        assert_eq!(DEFAULT_VK, b'E' as u32);
        assert_ne!(DEFAULT_MODIFIERS.0 & MOD_ALT.0, 0);
        assert_ne!(DEFAULT_MODIFIERS.0 & MOD_NOREPEAT.0, 0);
        let parsed = parse_binding("Alt+E").expect("default binding parses");
        assert_eq!(parsed.modifiers, DEFAULT_MODIFIERS);
        assert_eq!(parsed.vk, DEFAULT_VK);
    }

    #[test]
    fn parses_modifiers_and_keys() {
        let b = parse_binding("Ctrl+Shift+Space").expect("parse");
        assert_ne!(b.modifiers.0 & MOD_CONTROL.0, 0);
        assert_ne!(b.modifiers.0 & MOD_SHIFT.0, 0);
        assert_ne!(b.modifiers.0 & MOD_NOREPEAT.0, 0);
        assert_eq!(b.vk, VK_SPACE.0 as u32);

        let b = parse_binding("Win+F12").expect("parse");
        assert_ne!(b.modifiers.0 & MOD_WIN.0, 0);
        assert_eq!(b.vk, VK_F1.0 as u32 + 11);

        let b = parse_binding("alt+1").expect("parse");
        assert_eq!(b.vk, b'1' as u32);
    }

    #[test]
    fn rejects_invalid_bindings() {
        assert!(parse_binding("").is_err());
        assert!(parse_binding("E").is_err());
        assert!(parse_binding("Alt+").is_err());
        assert!(parse_binding("Foo+E").is_err());
        assert!(parse_binding("Alt+F25").is_err());
        assert!(parse_binding("Alt+中").is_err());
    }
}
