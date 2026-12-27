//! M10/F1 reveal transport — REAL Explorer window cases.
//!
//! `SHOpenFolderAndSelectItems` opens an Explorer window on the desktop, so
//! every test here is gated `#[ignore]` under the structural gate rule
//! (docs/dev-notes.md「结构闸门」): run manually ONLY in a PM-declared
//! silent window via `cargo test --release -p zr-win --test m10_reveal_com_cases -- --ignored --test-threads=1`.
//! The default `cargo test --workspace --locked` path stays zero-desktop.

/// Round-5 survivor re-test, same scene as user step: reveal an existing
/// file, an existing directory and a vanished path through the PIDL route.
/// Pass = Explorer windows appear with the file selected / folder opened and
/// NO other window ever flashes; vanished path returns Err (status line)
/// without any window.
#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m10f1_reveal_pidl_opens_explorer_without_flash() {
    let dir = std::env::temp_dir().join("zl-m10f1-com 测试");
    std::fs::create_dir_all(&dir).expect("fixture dir");
    let file = dir.join("zltest-reveal.txt");
    std::fs::write(&file, b"reveal fixture").expect("fixture file");
    // Existing file -> parent opened, file selected (no flash by design).
    zr_win::shell::reveal_path(&file).expect("file reveal");
    // Existing directory -> folder opened directly.
    zr_win::shell::reveal_path(&dir).expect("dir reveal");
    let _ = std::fs::remove_dir_all(&dir);
    // Vanished path -> fallback open_path fails -> Err only, no window.
    assert!(zr_win::shell::reveal_path(&file).is_err());
}
