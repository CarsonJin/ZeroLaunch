//! ZeroLaunch platform-agnostic core (M1: model, routing, calculation,
//! layout, config, history, theme, i18n, search and provider pure logic,
//! platform traits). This crate must never depend on Win32 or any
//! platform-specific crate (see `docs/开发计划.md` §4.1).

pub mod config;
pub mod expr;
pub mod history;
pub mod i18n;
pub mod layout;
pub mod model;
pub mod pins;
pub mod platform;
pub mod provider;
pub mod router;
pub mod search;
pub mod theme;
pub mod url;

/// Crate version reported by the `zr-core` package.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Stage marker used by smoke tests and diagnostics.
pub const CORE_STAGE: &str = "M1";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke_version_is_not_empty() {
        assert!(!VERSION.is_empty());
    }

    #[test]
    fn smoke_stage_is_m1() {
        assert_eq!(CORE_STAGE, "M1");
    }
}
