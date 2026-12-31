//! Result model shared by providers, ranking and the UI layer
//! (see `docs/开发计划.md` §4.7).

use std::path::PathBuf;

/// Where a result row came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItemSource {
    App,
    Path,
    Calc,
    Command,
    File,
    /// M30 web-target row (site or mailto).
    Url,
    /// Virtual progressive-disclosure row (M6/D1 “显示更多 / 显示全部”).
    Expansion,
}

/// What activating a result row does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Launch an indexed application (`.lnk` target).
    LaunchApp { path: PathBuf },
    /// Open a directory (Explorer) or a file that was typed as a path.
    OpenPath { path: PathBuf },
    /// Open a file returned by the file-search provider.
    OpenFile { path: PathBuf },
    /// Put a calculation result on the clipboard.
    CopyText(String),
    /// Run a `>` command script.
    RunCommand { script: String },
    /// M30: open a web target (http/https site or mailto address) with the
    /// system default handler.
    OpenUrl { url: String },
    /// Re-run the active search with a doubled display limit (M6/D1).
    ShowMore { next_limit: usize },
    /// Re-run the active search at the hard cap (M6/D1).
    ShowAll,
    /// Informational row (hint / "no results"), does nothing on Enter.
    None,
}

/// A single dropdown row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultItem {
    /// Primary text (app name, value, file name, hint).
    pub title: String,
    /// Secondary text (path, expression, description).
    pub subtitle: String,
    pub source: ItemSource,
    pub action: Action,
}

impl ResultItem {
    /// Hint row that carries no action.
    pub fn hint(title: impl Into<String>, subtitle: impl Into<String>, source: ItemSource) -> Self {
        Self {
            title: title.into(),
            subtitle: subtitle.into(),
            source,
            action: Action::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hint_row_has_no_action_and_keeps_source() {
        let item = ResultItem::hint("回车执行", "ipconfig /all", ItemSource::Command);
        assert_eq!(item.title, "回车执行");
        assert_eq!(item.subtitle, "ipconfig /all");
        assert_eq!(item.source, ItemSource::Command);
        assert_eq!(item.action, Action::None);
    }

    #[test]
    fn action_carries_its_payload() {
        let a = Action::CopyText("14".to_string());
        assert_ne!(a, Action::None);
        let b = Action::OpenFile {
            path: PathBuf::from(r"C:\x.txt"),
        };
        assert!(matches!(b, Action::OpenFile { .. }));
    }
}
