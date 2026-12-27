//! "Last query" strategy (requirement 12, `docs/待确认.md` Q2).
//!
//! The search text is kept in memory for the lifetime of the process only;
//! the three configured policies decide what the popup shows when it is
//! summoned again.

/// Configured value of `history.last_query`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LastQueryPolicy {
    /// Keep the previous text and select all of it.
    #[default]
    SelectAll,
    /// Keep the previous text with the caret at the end (not selected).
    Keep,
    /// Discard the previous text; the box opens empty.
    Clear,
}

impl LastQueryPolicy {
    /// Parses the config string (`select_all` | `keep` | `clear`). Leading and
    /// trailing whitespace is ignored.
    pub fn from_config(value: &str) -> Option<Self> {
        match value.trim() {
            "select_all" => Some(Self::SelectAll),
            "keep" => Some(Self::Keep),
            "clear" => Some(Self::Clear),
            _ => None,
        }
    }

    /// Canonical config string for this policy.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SelectAll => "select_all",
            Self::Keep => "keep",
            Self::Clear => "clear",
        }
    }
}

/// What the edit control should do with the text when the popup is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionBehavior {
    /// Select the whole text so typing replaces it.
    SelectAll,
    /// Place the caret at the end, nothing selected.
    CaretAtEnd,
}

/// Text + selection state to apply when the popup is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupInput {
    pub text: String,
    pub selection: SelectionBehavior,
}

/// In-memory last query state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryState {
    last_query: String,
}

impl HistoryState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Current stored text (empty before any query was recorded).
    pub fn last_query(&self) -> &str {
        &self.last_query
    }

    /// Records the latest query text (called whenever the edit text changes).
    pub fn record(&mut self, query: &str) {
        self.last_query.clear();
        self.last_query.push_str(query);
    }

    /// Applies `policy` when the popup is summoned. Under [`LastQueryPolicy::Clear`]
    /// the stored text is released as well.
    pub fn begin_popup(&mut self, policy: LastQueryPolicy) -> PopupInput {
        match policy {
            LastQueryPolicy::SelectAll => PopupInput {
                text: self.last_query.clone(),
                selection: SelectionBehavior::SelectAll,
            },
            LastQueryPolicy::Keep => PopupInput {
                text: self.last_query.clone(),
                selection: SelectionBehavior::CaretAtEnd,
            },
            LastQueryPolicy::Clear => {
                self.last_query.clear();
                self.last_query.shrink_to_fit();
                PopupInput {
                    text: String::new(),
                    selection: SelectionBehavior::CaretAtEnd,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_round_trips_config_strings() {
        for (text, policy) in [
            ("select_all", LastQueryPolicy::SelectAll),
            ("keep", LastQueryPolicy::Keep),
            ("clear", LastQueryPolicy::Clear),
        ] {
            assert_eq!(LastQueryPolicy::from_config(text), Some(policy));
            assert_eq!(policy.as_str(), text);
        }
        assert_eq!(LastQueryPolicy::from_config("unknown"), None);
    }

    #[test]
    fn from_config_trims_surrounding_whitespace() {
        assert_eq!(
            LastQueryPolicy::from_config("  keep\t"),
            Some(LastQueryPolicy::Keep)
        );
        assert_eq!(
            LastQueryPolicy::from_config("\nselect_all "),
            Some(LastQueryPolicy::SelectAll)
        );
        assert_eq!(
            LastQueryPolicy::from_config(" clear\r\n"),
            Some(LastQueryPolicy::Clear)
        );
        assert_eq!(LastQueryPolicy::from_config("  unknown  "), None);
    }

    #[test]
    fn select_all_keeps_text_and_selects_it() {
        let mut state = HistoryState::new();
        state.record("calc");
        let input = state.begin_popup(LastQueryPolicy::SelectAll);
        assert_eq!(input.text, "calc");
        assert_eq!(input.selection, SelectionBehavior::SelectAll);
        assert_eq!(state.last_query(), "calc");
    }

    #[test]
    fn keep_keeps_text_without_selection() {
        let mut state = HistoryState::new();
        state.record("calc");
        let input = state.begin_popup(LastQueryPolicy::Keep);
        assert_eq!(input.text, "calc");
        assert_eq!(input.selection, SelectionBehavior::CaretAtEnd);
        assert_eq!(state.last_query(), "calc");
    }

    #[test]
    fn clear_returns_empty_text_and_drops_history() {
        let mut state = HistoryState::new();
        state.record("calc");
        let input = state.begin_popup(LastQueryPolicy::Clear);
        assert!(input.text.is_empty());
        assert_eq!(input.selection, SelectionBehavior::CaretAtEnd);
        assert!(state.last_query().is_empty());
        // A second popup under SelectAll still opens empty.
        let again = state.begin_popup(LastQueryPolicy::SelectAll);
        assert!(again.text.is_empty());
        assert_eq!(again.selection, SelectionBehavior::SelectAll);
    }
}
