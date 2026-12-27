//! M16 输入框多行显示+位置一致性批（L1–L3）窗口层用例（dev-notes「结构闸门」
//! 口径）：触碰真实 EDIT/样式资源，只在 PM 声明的静默窗口里以 `cargo test
//! --ignored` 跑；默认门禁不执行。新建即 `#[ignore]`。

/// M16 earlier-round观感验收前置（纯逻辑，无窗口）：L1/L2 单一几何源、原生滚动
/// 语义、L3 预设位数值——真实观感（逐行显示/光标行可见）归用户earlier-round。
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m16_round12_visual_precheck() {
    // L1/L2: ONE band geometry — default font (font_px 24@96) inside the
    // default box_h 52: (y, h) = (10, 32) in BOTH `>` and normal states.
    let font_px = 24;
    let box_h = 52;
    let h = (font_px + 8).max(10).min((box_h - 4).max(10));
    let y = (box_h - h).max(0) / 2;
    assert_eq!((y, h), (10, 32));
    // L2: band holds ONE row => a three-line `>` script cannot overflow the
    // box => the caret row is kept visible by ES_AUTOVSCROLL (native).
    assert!(
        h < 3 * font_px,
        "three lines cannot all fit: native scroll owns the caret"
    );
    // L3: preset rect at 1080p (every summon re-anchors here, Q13 修订).
    let (x, py, w, ph) = zr_win::window::popup_rect(1920, 1080);
    assert_eq!((x, py, w, ph), (480, 270, 960, 52));
}
