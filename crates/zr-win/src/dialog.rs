//! Small modal dialogs built from native Win32 STATIC/BUTTON controls
//! (`ZeroLaunchDialog`). Used for the Recycle Bin confirmation and the tray
//! Help / About windows.
//!
//! Dialogs run a nested message loop; the popup increments its `modal_depth`
//! around calls so focus loss cannot hide the owner while a dialog is open.

use std::ffi::c_void;
use std::sync::Mutex;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, DEFAULT_GUI_FONT, GetStockObject, HBRUSH, HFONT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::{
    BN_CLICKED, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CREATESTRUCTW, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, ES_LEFT, GWLP_USERDATA, GetClientRect, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, HMENU, IsDialogMessageW, IsWindow,
    IsWindowVisible, MSG, PostQuitMessage, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow, TranslateMessage,
    WINDOW_STYLE, WM_COMMAND, WM_DESTROY, WM_KEYDOWN, WM_NCCREATE, WM_SETFONT, WNDCLASSEXW,
    WS_CAPTION, WS_CHILD, WS_EX_DLGMODALFRAME, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

const DIALOG_CLASS: PCWSTR = w!("ZeroLaunchDialog");
const ID_OK: usize = 1;
const ID_CANCEL: usize = 2;

/// Live dialog window handles on the UI thread. Kept outside the stack-owned
/// `DialogState` so shutdown paths can close every live dialog before the
/// owner window (and the stack state) goes away.
static ACTIVE_DIALOGS: Mutex<Vec<isize>> = Mutex::new(Vec::new());

fn remember_active(hwnd: HWND) {
    if let Ok(mut guard) = ACTIVE_DIALOGS.lock() {
        let raw = hwnd.0 as isize;
        if !guard.contains(&raw) {
            guard.push(raw);
        }
    }
}

fn forget_active(hwnd: HWND) {
    if let Ok(mut guard) = ACTIVE_DIALOGS.lock() {
        let raw = hwnd.0 as isize;
        guard.retain(|&item| item != raw);
    }
}

/// Destroys every live dialog on the UI thread. Called before destroying the
/// owner window on exit so the nested dialog loop unwinds while its stack
/// `DialogState` is still valid.
pub fn close_active_dialogs() {
    let handles: Vec<HWND> = match ACTIVE_DIALOGS.lock() {
        Ok(guard) => guard.iter().map(|&raw| HWND(raw as *mut c_void)).collect(),
        Err(_) => Vec::new(),
    };
    for dialog in handles {
        unsafe {
            if IsWindow(Some(dialog)).as_bool() {
                let _ = DestroyWindow(dialog);
            }
        }
        forget_active(dialog);
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

struct DialogState {
    confirmed: bool,
    has_cancel: bool,
}

unsafe fn state_of<'a>(hwnd: HWND) -> Option<&'a mut DialogState> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut DialogState;
    unsafe { ptr.as_mut() }
}

unsafe fn set_state_pointer(hwnd: HWND, state: &mut DialogState) {
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (state as *mut DialogState) as isize);
    }
}

unsafe extern "system" fn dialog_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCREATE => {
                let cs = lparam.0 as *const CREATESTRUCTW;
                if !cs.is_null() {
                    let state = (*cs).lpCreateParams as *mut DialogState;
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_COMMAND => {
                let id = wparam.0 & 0xFFFF;
                let code = (wparam.0 >> 16) & 0xFFFF;
                if code == BN_CLICKED as usize {
                    if let Some(state) = state_of(hwnd) {
                        if id == ID_OK {
                            state.confirmed = true;
                            let _ = DestroyWindow(hwnd);
                        } else if id == ID_CANCEL {
                            state.confirmed = false;
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u32;
                if vk == VK_ESCAPE.0 as u32 {
                    if let Some(state) = state_of(hwnd)
                        && (state.has_cancel || !state.confirmed)
                    {
                        state.confirmed = false;
                    }
                    let _ = DestroyWindow(hwnd);
                    return LRESULT(0);
                }
                if vk == VK_RETURN.0 as u32 {
                    if let Some(state) = state_of(hwnd) {
                        state.confirmed = true;
                    }
                    let _ = DestroyWindow(hwnd);
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_DESTROY => {
                // Drop the stack pointer before the nested loop unwinds:
                // later messages (if any) must never dereference it.
                // Do not post WM_QUIT here: the nested loop exits on
                // `IsWindow(dialog)` without consuming it, which would leave a
                // stale quit in the UI queue and terminate the owner app. Only
                // `owner_gone` in `show_inner` posts a quit for the outer loop.
                let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                forget_active(hwnd);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn register_class(hinstance: HINSTANCE) -> bool {
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(dialog_proc),
        hInstance: hinstance,
        hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as usize as *mut core::ffi::c_void),
        lpszClassName: DIALOG_CLASS,
        ..Default::default()
    };
    unsafe { RegisterClassExW(&wc) != 0 }
}

/// Shows a modal dialog with a body and one or two buttons. Returns `true`
/// when the confirm/OK button was chosen, `false` for cancel/close/Esc.
pub fn show_confirm_or_info(
    owner: Option<HWND>,
    title: &str,
    body: &str,
    confirm_label: &str,
    cancel_label: Option<&str>,
) -> bool {
    unsafe { show_inner(owner, title, body, confirm_label, cancel_label) }
}

/// Convenience wrapper for Help / About (single OK button). Pass the popup
/// window as `owner` so the dialog is truly modal over it.
pub fn show_message(owner: Option<HWND>, title: &str, body: &str, ok_label: &str) {
    let _ = show_confirm_or_info(owner, title, body, ok_label, None);
}

/// Convenience wrapper for the Recycle Bin confirmation (`true` = delete).
pub fn confirm(
    owner: Option<HWND>,
    title: &str,
    body: &str,
    ok_label: &str,
    cancel_label: &str,
) -> bool {
    show_confirm_or_info(owner, title, body, ok_label, Some(cancel_label))
}

unsafe fn show_inner(
    owner: Option<HWND>,
    title: &str,
    body: &str,
    confirm_label: &str,
    cancel_label: Option<&str>,
) -> bool {
    unsafe {
        let hmodule = match GetModuleHandleW(None) {
            Ok(m) => HINSTANCE(m.0),
            Err(_) => return false,
        };
        let _ = register_class(hmodule);
        let mut state = DialogState {
            confirmed: false,
            has_cancel: cancel_label.is_some(),
        };
        let screen_w = GetSystemMetrics(SM_CXSCREEN).max(320);
        let screen_h = GetSystemMetrics(SM_CYSCREEN).max(240);
        let width = (screen_w / 3).clamp(360, 520);
        let height = if cancel_label.is_some() { 190 } else { 230 };
        let mut x = (screen_w - width) / 2;
        let mut y = (screen_h - height) / 2;
        if let Some(owner) = owner
            && IsWindowVisible(owner).as_bool()
        {
            let mut rc = RECT::default();
            if GetWindowRect(owner, &mut rc).is_ok() {
                x = rc.left + ((rc.right - rc.left) - width) / 2;
                y = rc.top + ((rc.bottom - rc.top) - height) / 2;
            }
        }
        let title_w = wide(title);
        let dialog = match CreateWindowExW(
            WS_EX_DLGMODALFRAME | WS_EX_TOPMOST,
            DIALOG_CLASS,
            PCWSTR(title_w.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            x,
            y,
            width,
            height,
            owner,
            None,
            Some(hmodule),
            Some((&mut state as *mut DialogState) as *const core::ffi::c_void),
        ) {
            Ok(hwnd) => hwnd,
            Err(_) => return false,
        };
        set_state_pointer(dialog, &mut state);
        remember_active(dialog);
        let font = HFONT(GetStockObject(DEFAULT_GUI_FONT).0);
        let mut client = RECT::default();
        let _ = GetClientRect(dialog, &mut client);
        let client_w = (client.right - client.left).max(240);
        let client_h = (client.bottom - client.top).max(120);
        let margin = 20;
        let button_w = 96;
        let button_h = 30;
        let buttons_y = client_h - button_h - 16;
        let body_y = 16;
        let body_h = (buttons_y - body_y - 10).max(40);

        let body_w = wide(body);
        if let Ok(body_child) = CreateWindowExW(
            windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
            w!("STATIC"),
            PCWSTR(body_w.as_ptr()),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_LEFT as u32),
            margin,
            body_y,
            client_w - margin * 2,
            body_h,
            Some(dialog),
            None,
            Some(hmodule),
            None,
        ) && !font.0.is_null()
        {
            SendMessageW(
                body_child,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
        }

        let ok_x = if cancel_label.is_some() {
            client_w - margin - button_w * 2 - 10
        } else {
            client_w - margin - button_w
        };
        let ok_w = wide(confirm_label);
        if let Ok(ok_btn) = CreateWindowExW(
            windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            PCWSTR(ok_w.as_ptr()),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            ok_x,
            buttons_y,
            button_w,
            button_h,
            Some(dialog),
            Some(HMENU(ID_OK as *mut core::ffi::c_void)),
            Some(hmodule),
            None,
        ) && !font.0.is_null()
        {
            SendMessageW(
                ok_btn,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
        }

        if let Some(cancel_label) = cancel_label {
            let cancel_w = wide(cancel_label);
            if let Ok(cancel_btn) = CreateWindowExW(
                windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                PCWSTR(cancel_w.as_ptr()),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(BS_PUSHBUTTON as u32),
                client_w - margin - button_w,
                buttons_y,
                button_w,
                button_h,
                Some(dialog),
                Some(HMENU(ID_CANCEL as *mut core::ffi::c_void)),
                Some(hmodule),
                None,
            ) && !font.0.is_null()
            {
                SendMessageW(
                    cancel_btn,
                    WM_SETFONT,
                    Some(WPARAM(font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
        }

        // Both confirm and info (Help / About) dialogs are truly modal over
        // their owner.
        let disabled_owner = match owner {
            Some(owner) if IsWindow(Some(owner)).as_bool() => Some(owner),
            _ => None,
        };
        if let Some(owner) = disabled_owner {
            let _ = EnableWindow(owner, false);
        }
        let _ = ShowWindow(dialog, SW_SHOW);
        let _ = SetForegroundWindow(dialog);
        let _ = SetFocus(Some(dialog));

        let mut msg = MSG::default();
        while IsWindow(Some(dialog)).as_bool() {
            if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                // A quit was posted while the dialog was still alive (for
                // example because the owner is going away): tear the dialog
                // down before returning so `state` cannot be left dangling.
                if IsWindow(Some(dialog)).as_bool() {
                    let _ = DestroyWindow(dialog);
                }
                break;
            }
            if !IsWindow(Some(dialog)).as_bool() {
                break;
            }
            if !IsDialogMessageW(dialog, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if IsWindow(Some(dialog)).as_bool() {
            let _ = DestroyWindow(dialog);
        }
        let _ = SetWindowLongPtrW(dialog, GWLP_USERDATA, 0);
        forget_active(dialog);
        let owner_gone = owner.is_some_and(|owner| !IsWindow(Some(owner)).as_bool());
        if let Some(owner) = disabled_owner
            && IsWindow(Some(owner)).as_bool()
        {
            let _ = EnableWindow(owner, true);
            if IsWindowVisible(owner).as_bool() {
                let _ = SetForegroundWindow(owner);
            }
        }
        if owner_gone {
            // The outer main loop must still see a quit if its window died
            // while the nested loop consumed the original WM_QUIT.
            PostQuitMessage(0);
        }
        state.confirmed
    }
}
