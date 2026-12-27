//! M19 批（K1'/K2'/K4）用例（dev-notes「结构闸门」口径）：新建即
//! `#[ignore]`，默认门禁不执行。K2′ 分隔符矩阵是**隐藏控件**实验（窗口从不
//! ShowWindow、不进任务栏、不抢焦点）——延续 M18 任务书的无窗口实验授权；
//! K4 归因探针在 zr-app 侧（进程级，见 crates/zr-app/tests/m19_ui_cases.rs）；
//! 其余进程级用例只在 PM 声明的静默窗口里以 `cargo test --ignored` 跑。

use std::mem::size_of;
use std::ptr;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, GetFontUnicodeRanges, HFONT, SelectObject,
};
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

/// `true` when the font mapped the codepoint to a real glyph (NOT the
/// `.notdef` box path of an out-of-range char). Enumerates the font's
/// Unicode ranges (GetFontUnicodeRanges) after selecting it in a memory DC.
unsafe fn font_has_glyph(font: HFONT, ch: u16) -> bool {
    unsafe {
        use windows::Win32::Graphics::Gdi::{GLYPHSET, WCRANGE};
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return false;
        }
        let old = SelectObject(dc, font.into());
        let need = GetFontUnicodeRanges(dc, None) as usize;
        let mut ok = false;
        if need > 0 && need < 64 * 1024 {
            let mut buf = vec![0u8; need];
            let got =
                GetFontUnicodeRanges(dc, Some(&mut *(buf.as_mut_ptr() as *mut GLYPHSET))) as usize;
            if got > 0 {
                let header = &*(buf.as_ptr() as *const GLYPHSET);
                let ranges =
                    std::slice::from_raw_parts(header.ranges.as_ptr(), header.cRanges as usize);
                let _ = std::mem::size_of::<WCRANGE>();
                ok = ranges
                    .iter()
                    .any(|r| ch >= r.wcLow && ch < r.wcLow.saturating_add(r.cGlyphs));
            }
        }
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        ok
    }
}

/// K2′ 矩阵（永久单行样式的隐藏 EDIT）：候选分隔码点逐一 EM_REPLACESEL 插入
/// 行尾，读回 WM_GETTEXT（缓冲是否保真）+ 控件字体的 Unicode 覆盖判定
/// （缺字形=渲染为 .notdef 方块=乱字符源）+ Segoe UI 字形黑盒
/// （GetGlyphOutlineW：0×0=纯空位；>0=有墨）。行为判据：保真 + 纯空位 +
/// 字形在位 ⇒「空格状空位」候选；缺字形或有墨 ⇒ 淘汰。
/// earlier-round实测结论（锁定）：nbsp 12px 前进量 1×1 无墨 = 唯一合格候选。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m19k2_hidden_separator_matrix() {
    const ES_AUTOHSCROLL: u32 = 0x0080;
    let candidates: [(&str, &str); 8] = [
        ("space", " "),             // 参照：真实空格
        ("nbsp", "\u{00A0}"),       // 候选：不间断空格（矩阵定案=生产分隔符）
        ("softhyphen", "\u{00AD}"), // 候选：软连字符（多数渲染不可见）
        ("zwsp", "\u{200B}"),       // 候选：零宽空格（无空位=淘汰向）
        ("LS2028", "\u{2028}"),     // 候选：行分隔符
        ("LF", "\n"),               // M16 旧缓冲（单行样式=乱字符，复测留档）
        ("CRLF", "\r\n"),           // M18 payload（earlier-round ᫰寺翺 确认位）
        ("CR", "\r"),
    ];
    unsafe {
        for (label, payload) in candidates {
            let h = CreateWindowExW(
                Default::default(),
                PCWSTR(wstr("EDIT").as_ptr()),
                PCWSTR::null(),
                windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                    WS_POPUP.0 | ES_AUTOHSCROLL, // 生产样式：单行，从不 ShowWindow
                ),
                0,
                0,
                200,
                30,
                None,
                None,
                Some(HINSTANCE(ptr::null_mut())),
                None,
            )
            .expect("hidden EDIT must exist");
            set_text(h, ">ab");
            let _ = SendMessageW(h, 0x00B1, Some(WPARAM(3)), Some(LPARAM(3))); // caret 末尾
            let wide = wstr(&format!("{payload}c"));
            let _ = SendMessageW(
                h,
                0x00C2,
                Some(WPARAM(1)),
                Some(LPARAM(wide.as_ptr() as isize)),
            );
            let text = get_text(h);
            let kept = text.contains(payload);
            // 宽度取证（EM_POSFROMCHAR 在从未布局的隐藏窗上恒 0=无效，申报）：
            // 用 DEFAULT_GUI_FONT（与生产 edit_font 同族回退）经
            // GetTextExtentPoint32W 差分直接测每码元像素前进量——空格为参照基线。
            let font = match SendMessageW(h, 0x003F, None, None).0 {
                0 => {
                    use windows::Win32::Graphics::Gdi::{DEFAULT_GUI_FONT, GetStockObject};
                    HFONT(GetStockObject(DEFAULT_GUI_FONT).0 as *mut _)
                }
                p => HFONT(p as *mut _),
            };
            let mut total = 0i32;
            let mut glyph = true;
            {
                use windows::Win32::Foundation::SIZE;
                use windows::Win32::Graphics::Gdi::GetTextExtentPoint32W;
                let dc = CreateCompatibleDC(None);
                let old = SelectObject(dc, font.into());
                let extent = |t: &str| -> i32 {
                    let w: Vec<u16> = t.encode_utf16().collect();
                    let mut sz = SIZE { cx: 0, cy: 0 };
                    let ok = GetTextExtentPoint32W(dc, &w, &mut sz);
                    if ok.as_bool() { sz.cx } else { -1 }
                };
                let base = extent("zzzz");
                let with = extent(&format!("zzzz{payload}"));
                if base >= 0 && with >= 0 {
                    total = with - base;
                }
                for u in payload.encode_utf16() {
                    glyph &= font_has_glyph(font, u);
                }
                SelectObject(dc, old);
                let _ = DeleteDC(dc);
            }
            // 生产字体面（Segoe UI，同 paint.rs create 参数：-18 DEFAULT_CHARSET）。
            // GetGlyphOutlineW 黑盒：0×0=真空位；>0=有墨（连字符横线/方块）。
            let face: Vec<u16> = "Segoe UI"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            use windows::Win32::Graphics::Gdi::{
                CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET,
                DEFAULT_PITCH, FF_DONTCARE, GGO_BEZIER, GLYPHMETRICS, GetGlyphOutlineW,
                OUT_DEFAULT_PRECIS,
            };
            let seg = CreateFontW(
                -18,
                0,
                0,
                0,
                windows::Win32::Graphics::Gdi::FW_NORMAL.0 as i32 & 0xFFFF,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                DEFAULT_PITCH.0 as u32 | FF_DONTCARE.0 as u32,
                windows::core::PCWSTR(face.as_ptr()),
            );
            let dc2 = CreateCompatibleDC(None);
            let old2 = SelectObject(dc2, seg.into());
            let mut boxinfo = String::new();
            use windows::Win32::Graphics::Gdi::{FIXED, MAT2};
            let one = FIXED { value: 1, fract: 0 };
            let zero = FIXED { value: 0, fract: 0 };
            let identity = MAT2 {
                eM11: one,
                eM12: zero,
                eM21: zero,
                eM22: one,
            };
            for u in payload.encode_utf16() {
                let mut gm = GLYPHMETRICS::default();
                let r = GetGlyphOutlineW(dc2, u as u32, GGO_BEZIER, &mut gm, 0, None, &identity);
                if r == windows::Win32::Graphics::Gdi::GDI_ERROR as u32 {
                    boxinfo.push_str("ERR");
                } else {
                    boxinfo.push_str(&format!("{}x{}", gm.gmBlackBoxX, gm.gmBlackBoxY));
                }
                boxinfo.push('+');
            }
            SelectObject(dc2, old2);
            let _ = DeleteDC(dc2);
            let _ = windows::Win32::Graphics::Gdi::DeleteObject(seg.into());
            let mut ave = -1i32;
            {
                use windows::Win32::Graphics::Gdi::{GetTextMetricsW, TEXTMETRICW};
                let dc3 = CreateCompatibleDC(None);
                let old3 = SelectObject(dc3, seg.into());
                let mut tm = TEXTMETRICW::default();
                if GetTextMetricsW(dc3, &mut tm).as_bool() {
                    ave = tm.tmAveCharWidth;
                }
                SelectObject(dc3, old3);
                let _ = DeleteDC(dc3);
            }
            println!(
                "M19K2PROBE label={label} payload={:?} buffer={:?} kept={} advance_px={} glyph_in_font={} segoe_box={} segoe_ave={}",
                payload,
                text,
                kept,
                total,
                glyph,
                boxinfo.trim_end_matches('+'),
                ave
            );
            let _ = DestroyWindow(h);
        }
        let _ = size_of::<HWND>();
    }
}
