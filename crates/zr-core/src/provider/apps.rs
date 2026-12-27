//! Application entries and matching logic (requirement 2). The data comes
//! from the platform layer (`AppIndexSource`); this module only builds the
//! index entries and scores queries against them.

use std::path::PathBuf;

use crate::model::{Action, ItemSource, ResultItem};
use crate::search::matcher::FuzzyMatcher;
use crate::search::pinyin::PinyinIndex;
use crate::search::rank::{ScoredItem, sort_apps};

/// One application record from the platform index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    pub name: String,
    pub path: PathBuf,
    /// `None` when `search.pinyin = false` (index build skips pinyin work).
    pub pinyin: Option<PinyinIndex>,
    /// M12/G3: `.lnk` path to extract the row icon from (`None` = no icon;
    /// icon extraction is a zr-win concern and never affects matching).
    pub icon_source: Option<PathBuf>,
}

impl AppEntry {
    /// M12/G3: attach the shortcut icon source (builder; all existing
    /// constructors keep working with no icon).
    pub fn with_icon_source(mut self, source: Option<PathBuf>) -> Self {
        self.icon_source = source;
        self
    }
}

impl AppEntry {
    /// Builds an entry; pinyin is computed here once at index-build time
    /// when `pinyin_enabled` is true.
    pub fn new(name: impl Into<String>, path: impl Into<PathBuf>, pinyin_enabled: bool) -> Self {
        let name = name.into();
        let pinyin = pinyin_enabled.then(|| PinyinIndex::build(&name));
        Self {
            name,
            path: path.into(),
            pinyin,
            icon_source: None,
        }
    }
}

/// Which key produced the winning match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchKey {
    /// The display name itself.
    Name,
    /// Full pinyin string.
    PinyinFull,
    /// Pinyin initials string.
    PinyinInitials,
}

/// A single successful match against an [`AppEntry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppMatch {
    /// nucleo score (higher is better).
    pub score: u32,
    /// Key that produced `score`.
    pub key: MatchKey,
    /// Char indices into `entry.name` to highlight.
    pub highlights: Vec<usize>,
}

/// Matches `query` against one entry: direct fuzzy match on the name, plus
/// full pinyin and initials when the entry has a pinyin index. Returns the
/// highest score; ties keep the earlier key in order Name > Full > Initials.
pub fn match_app(entry: &AppEntry, query: &str, matcher: &mut FuzzyMatcher) -> Option<AppMatch> {
    if query.is_empty() {
        return None;
    }
    let mut best: Option<AppMatch> = None;

    if let Some(hit) = matcher.match_indices(&entry.name, query) {
        pick(&mut best, hit.score, MatchKey::Name, hit.indices);
    }
    if let Some(py) = &entry.pinyin {
        if let Some(hit) = matcher.match_indices(&py.full, query) {
            let highlights = py.name_indices_for_full(&hit.indices);
            pick(&mut best, hit.score, MatchKey::PinyinFull, highlights);
        }
        if let Some(hit) = matcher.match_indices(&py.initials, query) {
            let highlights = py.name_indices_for_initials(&hit.indices);
            pick(&mut best, hit.score, MatchKey::PinyinInitials, highlights);
        }
    }

    best
}

fn pick(best: &mut Option<AppMatch>, score: u32, key: MatchKey, highlights: Vec<usize>) {
    if best.as_ref().is_none_or(|b| score > b.score) {
        *best = Some(AppMatch {
            score,
            key,
            highlights,
        });
    }
}

/// Searches all entries and returns matches sorted by score (descending),
/// then title. An empty query yields no rows.
pub fn search_apps(
    entries: &[AppEntry],
    query: &str,
    matcher: &mut FuzzyMatcher,
) -> Vec<ScoredItem> {
    if query.is_empty() {
        return Vec::new();
    }
    let matched: Vec<ScoredItem> = entries
        .iter()
        .filter_map(|entry| {
            let m = match_app(entry, query, matcher)?;
            Some(ScoredItem {
                item: ResultItem {
                    title: entry.name.clone(),
                    subtitle: entry.path.to_string_lossy().into_owned(),
                    source: ItemSource::App,
                    action: Action::LaunchApp {
                        path: entry.path.clone(),
                    },
                },
                score: m.score,
                highlights: m.highlights,
                // M6/D2 tier input: only pinyin keys hit (not the name itself).
                pinyin_hit: !matches!(m.key, MatchKey::Name),
            })
        })
        .collect();
    sort_apps(matched)
}

/// Parses a TSV fixture (`name<TAB>path` per line; blank lines and `#`
/// comments ignored) into entries.
pub fn parse_entries_tsv(text: &str, pinyin_enabled: bool) -> Vec<AppEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((name, path)) = line.split_once('\t') {
            let name = name.trim();
            let path = path.trim();
            if !name.is_empty() && !path.is_empty() {
                out.push(AppEntry::new(name, path, pinyin_enabled));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(pinyin_enabled: bool) -> Vec<AppEntry> {
        vec![
            AppEntry::new("计算器", r"C:\Apps\calc.exe", pinyin_enabled),
            AppEntry::new("微信 WeChat", r"C:\Apps\wechat.exe", pinyin_enabled),
            AppEntry::new("Notepad", r"C:\Apps\notepad.exe", pinyin_enabled),
        ]
    }

    #[test]
    fn pinyin_disabled_skips_index_build() {
        let off = AppEntry::new("计算器", r"C:\Apps\calc.exe", false);
        assert!(off.pinyin.is_none());
        let on = AppEntry::new("计算器", r"C:\Apps\calc.exe", true);
        let py = on.pinyin.as_ref().expect("pinyin index built");
        assert_eq!(py.full, "jisuanqi");
        assert_eq!(py.initials, "jsq");
    }

    #[test]
    fn full_pinyin_and_initials_match() {
        let mut m = FuzzyMatcher::new();
        let list = entries(true);
        let calc = &list[0];

        let full = match_app(calc, "jisuanqi", &mut m).expect("full pinyin matches");
        assert_eq!(full.key, MatchKey::PinyinFull);
        assert_eq!(full.highlights, vec![0, 1, 2]);

        let initials = match_app(calc, "jsq", &mut m).expect("initials match");
        assert_eq!(initials.key, MatchKey::PinyinInitials);
        assert_eq!(initials.highlights, vec![0, 1, 2]);

        // Direct Chinese name still matches.
        let direct = match_app(calc, "计算", &mut m).expect("direct name matches");
        assert_eq!(direct.key, MatchKey::Name);
    }

    #[test]
    fn pinyin_disabled_matches_name_only() {
        let mut m = FuzzyMatcher::new();
        let off = entries(false);
        let calc_off = &off[0];
        assert!(match_app(calc_off, "jsq", &mut m).is_none());
        assert!(match_app(calc_off, "jisuanqi", &mut m).is_none());
        assert!(match_app(calc_off, "计算", &mut m).is_some());

        // Positive control: same query hits when pinyin is enabled.
        let on = entries(true);
        assert!(match_app(&on[0], "jsq", &mut m).is_some());
    }

    #[test]
    fn mixed_name_matches_latin_and_pinyin() {
        let mut m = FuzzyMatcher::new();
        let list = entries(true);
        let wechat = &list[1];
        assert!(match_app(wechat, "wechat", &mut m).is_some());
        let wx = match_app(wechat, "wx", &mut m).expect("initials match mixed name");
        assert!(matches!(
            wx.key,
            MatchKey::PinyinFull | MatchKey::PinyinInitials
        ));
        assert_eq!(wx.highlights, vec![0, 1]);
    }

    #[test]
    fn empty_query_and_no_hit() {
        let mut m = FuzzyMatcher::new();
        let list = entries(true);
        assert!(search_apps(&list, "", &mut m).is_empty());
        assert!(search_apps(&list, "zzzzzz", &mut m).is_empty());
        assert!(match_app(&list[0], "", &mut m).is_none());
    }

    #[test]
    fn search_apps_results_are_sorted_and_carry_actions() {
        let mut m = FuzzyMatcher::new();
        let list = entries(true);
        let hits = search_apps(&list, "notepad", &mut m);
        assert_eq!(hits.len(), 1);
        let hit = &hits[0];
        assert_eq!(hit.item.title, "Notepad");
        assert_eq!(hit.item.subtitle, r"C:\Apps\notepad.exe");
        assert_eq!(hit.item.source, ItemSource::App);
        assert_eq!(
            hit.item.action,
            Action::LaunchApp {
                path: PathBuf::from(r"C:\Apps\notepad.exe")
            }
        );
        assert!(!hit.highlights.is_empty());

        let hits = search_apps(&list, "计算", &mut m);
        assert_eq!(hits[0].item.title, "计算器");
    }

    #[test]
    fn parse_entries_tsv_skips_comments_and_blanks() {
        let text = "# comment\n\n计算器\tC:\\Apps\\calc.exe\n Notepad \t C:\\Apps\\notepad.exe \n";
        let parsed = parse_entries_tsv(text, true);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "计算器");
        assert_eq!(parsed[1].path, PathBuf::from(r"C:\Apps\notepad.exe"));
        assert!(parsed[1].pinyin.is_some());
        assert!(parse_entries_tsv("only-one-column\n", true).is_empty());
    }
}
