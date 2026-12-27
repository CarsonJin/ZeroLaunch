//! M18 合并批（K1/K2/K3）用例（dev-notes「结构闸门」口径）：新建即
//! `#[ignore]`，默认门禁不执行。K2 的渲染矩阵用例是**隐藏窗口**实验（窗口
//! 从不 ShowWindow、不进任务栏、不抢焦点）——按任务书「先用无窗口手段确认
//! EDIT 对 \r\n/\n/\r 的实际渲染」授权执行；其余进程级用例只在 PM 声明的
//! 静默窗口里以 `cargo test --ignored` 跑。

use std::mem::size_of;
use std::ptr;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SendMessageW, WM_GETTEXT, WM_GETTEXTLENGTH, WM_SETTEXT,
    WS_POPUP,
};
use windows::core::PCWSTR;

fn wstr(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn set_text(h: HWND, s: &str) {
    let wide = wstr(s);
    let _ = unsafe {
        SendMessageW(
            h,
            WM_SETTEXT,
            Some(WPARAM(0)),
            Some(LPARAM(wide.as_ptr() as isize)),
        )
    };
}

unsafe fn get_text(h: HWND) -> String {
    let len = unsafe { SendMessageW(h, WM_GETTEXTLENGTH, Some(WPARAM(0)), None) }
        .0
        .max(0) as usize;
    let mut buf = vec![0u16; len + 1];
    let n = unsafe {
        SendMessageW(
            h,
            WM_GETTEXT,
            Some(WPARAM(buf.len())),
            Some(LPARAM(buf.as_mut_ptr() as isize)),
        )
    }
    .0
    .max(0) as usize;
    String::from_utf16_lossy(&buf[..n.min(len)])
}

unsafe fn em(h: HWND, msg: u32) -> i32 {
    unsafe { SendMessageW(h, msg, Some(WPARAM(0)), None) }.0 as i32
}

unsafe fn replace_sel(h: HWND, s: &str) {
    let wide = wstr(s);
    let _ = unsafe {
        SendMessageW(
            h,
            0x00C2, // EM_REPLACESEL, TRUE + pointer
            Some(WPARAM(1)),
            Some(LPARAM(wide.as_ptr() as isize)),
        )
    };
}

/// K2 实验矩阵（隐藏 EDIT）：单行/多行样式 × 先换样式后设文本 / 先设文本后
/// 换样式（=运行时翻转为 ES_MULTILINE 的两条真实时序）× 翻转后是否做
/// WM_SETTEXT 重设（M18 修复动作），插入 `\r\n` / `\n` / `\r` 三种 payload，
/// 逐一读回缓冲（WM_GETTEXT 码点）+ EM_GETLINECOUNT + 行数。渲染乱字符的头号
/// 嫌疑（缓冲被写脏 vs 样式翻转失效）在这张表里直接分诊；
/// `flip-after-text-reset` 行证明生产端重设修复有效（`\r\n` → lines=2）。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m18k2_hidden_edit_render_matrix() {
    const ES_MULTILINE: u32 = 0x0004;
    const ES_AUTOVSCROLL: u32 = 0x0040;
    const ES_AUTOHSCROLL: u32 = 0x0080;
    const ES_WANTRETURN: u32 = 0x1000;
    const EM_GETLINECOUNT: u32 = 0x00BA;
    const EM_LINEINDEX: u32 = 0x00BB;

    unsafe {
        for (label, style, flip_after_text, flip_to_single) in [
            ("single", ES_AUTOHSCROLL, false, false),
            (
                "multi",
                ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN,
                false,
                false,
            ),
            ("flip-after-text", ES_AUTOHSCROLL, true, false),
            ("flip-after-text-reset", ES_AUTOHSCROLL, true, false),
            // two-step WM_SETTEXT (clear then restore) — does ANY content
            // re-entry recompute the line engine after a runtime flip?
            ("flip-reset-twostep", ES_AUTOHSCROLL, true, false),
            // SetWindowPos(SWP_FRAMECHANGED) after the flip — the classic
            // "style took effect" nudge.
            ("flip-framechange", ES_AUTOHSCROLL, true, false),
            (
                "back-to-single",
                ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN,
                false,
                true,
            ),
        ] {
            for payload in ["\r\n", "\n", "\r"] {
                let h = CreateWindowExW(
                    Default::default(),
                    PCWSTR(wstr("EDIT").as_ptr()),
                    PCWSTR::null(),
                    windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(WS_POPUP.0 | style), // never ShowWindow'd
                    0,
                    0,
                    200,
                    40,
                    None,
                    None,
                    Some(HINSTANCE(ptr::null_mut())),
                    None,
                )
                .expect("hidden EDIT must exist");
                set_text(h, ">a");
                // caret at end = the real production state after typing.
                let _ = SendMessageW(h, 0x00B1, Some(WPARAM(2)), Some(LPARAM(2))); // EM_SETSEL
                replace_sel(h, &format!("{payload}b"));
                let gwl = windows::Win32::UI::WindowsAndMessaging::GWL_STYLE;
                if flip_after_text {
                    // runtime ES_MULTILINE flip on a control that ALREADY
                    // carries the newline — the exact M16/M17 suspect timing.
                    let cur =
                        windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(h, gwl) as u32;
                    let st =
                        (cur | ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) & !ES_AUTOHSCROLL;
                    windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(h, gwl, st as isize);
                }
                if flip_to_single {
                    // user deleted the leading `>`: runtime flip BACK while
                    // the buffer still carries the newline (round-13 sighting).
                    let cur =
                        windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(h, gwl) as u32;
                    let st =
                        (cur | ES_AUTOHSCROLL) & !(ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN);
                    windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(h, gwl, st as isize);
                }
                // Candidate repair mechanisms for the DEAD runtime flip
                // (proven: a plain WM_SETTEXT re-set does not recompute).
                match label {
                    "flip-after-text-reset" => {
                        let cur = get_text(h);
                        set_text(h, &cur);
                    }
                    "flip-reset-twostep" => {
                        let cur = get_text(h);
                        set_text(h, "");
                        set_text(h, &cur);
                    }
                    "flip-framechange" => {
                        use windows::Win32::UI::WindowsAndMessaging::{
                            SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
                        };
                        let _ = SetWindowPos(
                            h,
                            None,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
                        );
                        let cur = get_text(h);
                        set_text(h, &cur);
                    }
                    _ => {}
                }
                let text = get_text(h);
                let lines = em(h, EM_GETLINECOUNT);
                let idx1 = windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                    h,
                    EM_LINEINDEX,
                    Some(WPARAM(1)),
                    Some(LPARAM(0)),
                )
                .0 as i32; // start of VISUAL line 1 (>=1 only with a real break)
                println!(
                    "M18K2PROBE label={label} payload={:?} buffer={:?} len={} lines={} line1_index={}",
                    payload,
                    text,
                    text.encode_utf16().count(),
                    lines,
                    idx1
                );
                let _ = DestroyWindow(h);
            }
        }
    }
    let _ = size_of::<HWND>();
}
