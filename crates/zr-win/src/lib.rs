//! ZeroLaunch Windows shell layer.
//!
//! M2 adds the real platform services: Start Menu application index, Everything
//! IPC, shell/command execution, clipboard, Recycle Bin, autostart, single
//! instance, monitor and fullscreen detection. The full results UI is M3.

pub mod app_index;
pub mod autostart;
pub mod dialog;
pub mod everything;
pub mod fullscreen;
pub mod hotkey;
pub mod icons;
pub mod listview;
pub mod menu;
pub mod monitor;
pub mod paint;
pub mod settings;
pub mod shell;
pub mod single_instance;
pub mod system;
pub mod tray;
pub mod window;

/// M26 返工批：源针闸读入一律剥 `\r` —— 本仓 `core.autocrlf=true`，
/// 工作树 CRLF/LF 两态都必须绿（12 闸红教训：多行 needle 的 split 对 EOL 敏感）。
/// 所有 `include_str!` 源闸必须经本函数取数（`m26_gates_are_eol_agnostic` 入闸）。
#[cfg(test)]
pub(crate) fn src_norm(raw: &str) -> String {
    raw.replace("\r\n", "\n")
}
