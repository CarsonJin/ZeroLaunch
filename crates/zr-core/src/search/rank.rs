//! Multi-source result merging, tiered ranking and truncation
//! (plan §3 rule 5; M6/D2 tiering + M6/D3 pinned block).
//!
//! Final order (developer notes):
//! 1. pinned block (rows whose path is pinned, newest pin first);
//! 2. match tiers: equal > literal contains > pinyin > fuzzy;
//! 3. inside one tier applications precede files (M2 regression guard);
//! 4. apps by score desc then title asc, files keep provider order.
//!
//! [依据·用户需求] 拼音命中语义等同子串命中（归入「包含」层，排在字面包含
//! 之后、模糊相关之前）。

use std::cmp::Ordering;
use std::path::Path;

use crate::model::{Action, ResultItem};
use crate::pins::PinStore;

/// A ranked application result with its score and highlight indices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScoredItem {
    pub item: ResultItem,
    /// Higher is better.
    pub score: u32,
    /// Char indices into `item.title` to highlight. For Equal/Contains tiers
    /// `merge` RECOMPUTES these via `contains_indices` (M10/F2); the provider
    /// values survive only on the Pinyin/Fuzzy tiers.
    pub highlights: Vec<usize>,
    /// `true` when the winning match key was a pinyin key (full/initials)
    /// rather than the display name itself (M6/D2 tier input).
    pub pinyin_hit: bool,
}

/// A final dropdown row: item plus highlight indices for the title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankedRow {
    pub item: ResultItem,
    pub highlights: Vec<usize>,
    /// The row's path is pinned (M7/T3): the paint layer tints its background.
    pub pinned: bool,
}

/// How strongly a title matches the query, best first (M6/D2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RankTier {
    /// Case-insensitive full equality of the display name.
    Equal,
    /// Literal substring containment of the query in the name.
    Contains,
    /// Pinyin (full/initials) hit whose name itself does not contain the
    /// query: treated as a sub-tier of 「包含」, right after literal contains.
    Pinyin,
    /// Remaining fuzzy/subsequence relevance, sorted by nucleo score.
    Fuzzy,
}

/// Tier of `title` against `query`; `pinyin_hit` marks matches that only the
/// pinyin keys produced.
pub fn tier_of(title: &str, query: &str, pinyin_hit: bool) -> RankTier {
    let name = title.to_lowercase();
    let needle = query.to_lowercase();
    if !needle.is_empty() && name == needle {
        RankTier::Equal
    } else if !needle.is_empty() && name.contains(&needle) {
        RankTier::Contains
    } else if pinyin_hit {
        RankTier::Pinyin
    } else {
        RankTier::Fuzzy
    }
}

/// M10/F2 highlight contract: char indices of EVERY case-insensitive
/// occurrence of `query` inside `title` (sorted, dedup-free because windows
/// are disjoint per position). Equal/Contains-tier rows — any source — are
/// highlighted with this function, so the first query and post-expansion
/// rebuilds render identically (both go through `merge`). Pinyin/Fuzzy tiers
/// keep the provider-mapped indices (a pinyin hit may legitimately mark
/// characters that are not the query letters; documented in
/// developer notes). Per-char Unicode lowercase comparison; exotic
/// 1→2 lowercase expansions (e.g. `İ`) are compared by their first char, an
/// accepted, documented simplification. Empty query yields no indices.
pub fn contains_indices(title: &str, query: &str) -> Vec<usize> {
    if query.is_empty() {
        return Vec::new();
    }
    let tc: Vec<char> = title.chars().collect();
    let qc: Vec<char> = query.chars().collect();
    if qc.len() > tc.len() {
        return Vec::new();
    }
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let mut out = Vec::new();
    for i in 0..=(tc.len() - qc.len()) {
        if (0..qc.len()).all(|j| lower(tc[i + j]) == lower(qc[j])) {
            out.extend(i..i + qc.len());
        }
    }
    // Overlapping occurrences (e.g. "aa" in "aaa") may add a char twice.
    out.sort_unstable();
    out.dedup();
    out
}

/// The path a row acts on (used for pin lookup), if any.
pub fn item_path(item: &ResultItem) -> Option<&Path> {
    match &item.action {
        Action::LaunchApp { path } | Action::OpenPath { path } | Action::OpenFile { path } => {
            Some(path.as_path())
        }
        _ => None,
    }
}

/// Sorts application matches by score (descending), then by title (ascending)
/// for deterministic order on ties. Kept for the pre-tier provider order.
pub fn sort_apps(mut apps: Vec<ScoredItem>) -> Vec<ScoredItem> {
    apps.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.item.title.cmp(&b.item.title))
    });
    apps
}

struct Entry {
    item: ResultItem,
    highlights: Vec<usize>,
    tier: RankTier,
    score: u32,
    is_app: bool,
    seq: usize,
    pinned_at: Option<u64>,
}

fn compare_entries(a: &Entry, b: &Entry) -> Ordering {
    match (a.pinned_at, b.pinned_at) {
        (Some(pa), Some(pb)) => pb.cmp(&pa),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a
            .tier
            .cmp(&b.tier)
            .then_with(|| (!a.is_app).cmp(&!b.is_app))
            .then_with(|| match (a.is_app, b.is_app) {
                (true, true) => b
                    .score
                    .cmp(&a.score)
                    .then_with(|| a.item.title.cmp(&b.item.title))
                    .then_with(|| a.seq.cmp(&b.seq)),
                (false, false) => a.seq.cmp(&b.seq),
                _ => Ordering::Equal,
            }),
    }
}

/// Merges application matches and file rows into the final list under the
/// M6 tiering rules, hoisting pinned rows to the top block, then truncates to
/// `max_results`. `query` is the active search text; `pins` is the live pin
/// store (non-matching pinned paths are never injected).
pub fn merge(
    query: &str,
    apps: Vec<ScoredItem>,
    files: Vec<ResultItem>,
    pins: &PinStore,
    max_results: usize,
) -> Vec<RankedRow> {
    let matched = files
        .into_iter()
        .map(|item| FileMatch { item, pinyin: None })
        .collect();
    merge_pinyin(query, apps, matched, pins, max_results)
}

/// M31: one file row plus its optional query-time pinyin hit
/// `(nucleo score, char indices into title)` precomputed by the controller
/// (`provider::files::file_pinyin_hit`, throwaway — nothing is cached).
#[derive(Debug, Clone)]
pub struct FileMatch {
    pub item: ResultItem,
    pub pinyin: Option<(u32, Vec<usize>)>,
}

/// `merge` with the M31 file-pinyin supplement. Literal containment still
/// wins: a title that already Contains/Equals the query keeps its original
/// tier, so pinyin can only UPLIFT a would-be Fuzzy file row into the Pinyin
/// tier — where `compare_entries` already ranks app rows first. No existing
/// ordering semantics move.
pub fn merge_pinyin(
    query: &str,
    apps: Vec<ScoredItem>,
    files: Vec<FileMatch>,
    pins: &PinStore,
    max_results: usize,
) -> Vec<RankedRow> {
    if max_results == 0 {
        return Vec::new();
    }
    let mut entries: Vec<Entry> = Vec::with_capacity(apps.len() + files.len());
    for (seq, app) in apps.into_iter().enumerate() {
        let pinned_at = item_path(&app.item).and_then(|p| pins.rank(p));
        let tier = tier_of(&app.item.title, query, app.pinyin_hit);
        // M10/F2: equal/contains tiers use the shared all-occurrence rule for
        // BOTH sources; pinyin/fuzzy keep provider-mapped indices.
        let highlights = match tier {
            RankTier::Equal | RankTier::Contains => contains_indices(&app.item.title, query),
            RankTier::Pinyin | RankTier::Fuzzy => app.highlights,
        };
        entries.push(Entry {
            tier,
            score: app.score,
            is_app: true,
            highlights,
            seq,
            pinned_at,
            item: app.item,
        });
    }
    for (seq, file) in files.into_iter().enumerate() {
        let pinned_at = item_path(&file.item).and_then(|p| pins.rank(p));
        // M31: the literal tier always wins; a pinyin hit only lifts a
        // would-be Fuzzy file row into the Pinyin tier (apps first there).
        let lit = tier_of(&file.item.title, query, false);
        let tier = match lit {
            RankTier::Equal | RankTier::Contains => lit,
            _ if file.pinyin.is_some() => RankTier::Pinyin,
            _ => RankTier::Fuzzy,
        };
        // M10/F2: the old hardcoded `Vec::new()` starved every Everything row
        // of title highlights while app rows painted blue — the round-5
        // 「规律吃不准」defect. Contains/equal tiers now compute all literal
        // occurrences; pinyin tiers use the mapped CJK glyph indices; plain
        // files without a title hit (path-only/regex hits) stay blank.
        let highlights = match tier {
            RankTier::Equal | RankTier::Contains => contains_indices(&file.item.title, query),
            RankTier::Pinyin => file.pinyin.map(|(_, idx)| idx).unwrap_or_default(),
            RankTier::Fuzzy => Vec::new(),
        };
        entries.push(Entry {
            tier,
            score: 0,
            is_app: false,
            highlights,
            seq,
            pinned_at,
            item: file.item,
        });
    }
    entries.sort_by(compare_entries);
    entries
        .into_iter()
        .take(max_results)
        .map(|e| RankedRow {
            item: e.item,
            highlights: e.highlights,
            pinned: e.pinned_at.is_some(),
        })
        .collect()
}

/// Convenience wrapper: pin rank lookup for a path reference (used by `zr-app`
/// where rows are rebuilt frequently).
pub fn pin_rank_for(pins: &PinStore, path: Option<&Path>) -> Option<u64> {
    path.and_then(|p| pins.rank(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Action, ItemSource};
    use std::path::PathBuf;

    fn app(title: &str, score: u32) -> ScoredItem {
        app_with(title, score, false)
    }

    fn app_with(title: &str, score: u32, pinyin_hit: bool) -> ScoredItem {
        ScoredItem {
            item: ResultItem {
                title: title.to_string(),
                subtitle: format!(r"C:\Apps\{title}.lnk"),
                source: ItemSource::App,
                action: Action::LaunchApp {
                    path: PathBuf::from(format!(r"C:\Apps\{title}.lnk")),
                },
            },
            score,
            highlights: vec![0],
            pinyin_hit,
        }
    }

    fn file(title: &str) -> ResultItem {
        ResultItem {
            title: title.to_string(),
            subtitle: String::new(),
            source: ItemSource::File,
            action: Action::None,
        }
    }

    fn empty_pins() -> PinStore {
        PinStore::new()
    }

    #[test]
    fn apps_are_sorted_by_score_then_title() {
        let sorted = sort_apps(vec![app("b", 10), app("c", 30), app("a", 10)]);
        let titles: Vec<&str> = sorted.iter().map(|s| s.item.title.as_str()).collect();
        assert_eq!(titles, vec!["c", "a", "b"]);
    }

    #[test]
    fn tier_of_classifies_equal_contains_pinyin_fuzzy() {
        assert_eq!(tier_of("Calc", "calc", false), RankTier::Equal);
        assert_eq!(tier_of("Calc.exe", "calc", false), RankTier::Contains);
        assert_eq!(tier_of("计算器", "jsq", true), RankTier::Pinyin);
        // literal containment wins over the pinyin flag
        assert_eq!(tier_of("JsqTool", "jsq", true), RankTier::Contains);
        assert_eq!(tier_of("Notepad", "npd", false), RankTier::Fuzzy);
    }

    #[test]
    fn merge_orders_tiers_equal_then_contains_then_pinyin_then_fuzzy() {
        let rows = merge(
            "calc",
            vec![
                app_with("fuzzy-cafxl", 900, false),
                app_with("计算器", 800, true),
                app_with("Calculator", 700, false),
                app_with("Calc", 100, false),
            ],
            vec![file("calc-ref.txt")],
            &empty_pins(),
            10,
        );
        let titles: Vec<&str> = rows.iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(
            titles,
            vec![
                "Calc",
                "Calculator",
                "calc-ref.txt",
                "计算器",
                "fuzzy-cafxl"
            ]
        );
    }

    #[test]
    fn merge_pinned_block_first_newest_pin_first() {
        let mut pins = PinStore::new();
        assert!(pins.toggle(Path::new(r"C:\Apps\low-score.lnk")));
        assert!(pins.toggle(Path::new(r"C:\Apps\fuzzy.lnk")));
        let rows = merge(
            "calc",
            vec![
                app_with("Calc", 900, false),
                app("low-score", 1),
                app("fuzzy", 50),
            ],
            vec![],
            &pins,
            10,
        );
        let titles: Vec<&str> = rows.iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(titles, vec!["fuzzy", "low-score", "Calc"]);
        // M7/T3: pinned rows carry the flag the paint layer tints from.
        let flags: Vec<bool> = rows.iter().map(|r| r.pinned).collect();
        assert_eq!(flags, vec![true, true, false]);
    }

    #[test]
    fn merge_pins_files_by_their_action_path() {
        let mut pins = PinStore::new();
        let mut pinned_file = file("beta.txt");
        pinned_file.action = Action::OpenFile {
            path: PathBuf::from(r"C:\Data\beta.txt"),
        };
        let other = file("alpha.txt");
        assert!(pins.toggle(Path::new(r"C:\Data\beta.txt")));
        let rows = merge("alpha", Vec::new(), vec![other, pinned_file], &pins, 10);
        let titles: Vec<&str> = rows.iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(titles, vec!["beta.txt", "alpha.txt"]);
    }

    #[test]
    fn merge_puts_apps_before_files_within_tier_and_truncates() {
        let rows = merge(
            "q",
            vec![app("app1", 5), app("app2", 9)],
            vec![file("f1"), file("f2"), file("f3")],
            &empty_pins(),
            4,
        );
        let titles: Vec<&str> = rows.iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(titles, vec!["app2", "app1", "f1", "f2"]);
        assert_eq!(rows.last().unwrap().item.source, ItemSource::File);
        assert_eq!(rows[0].highlights, vec![0]);
    }

    #[test]
    fn merge_with_zero_budget_is_empty() {
        assert!(merge("a", vec![app("a", 1)], vec![file("f")], &empty_pins(), 0).is_empty());
    }

    #[test]
    fn files_fill_budget_when_apps_are_fewer() {
        let rows = merge(
            "x",
            Vec::new(),
            vec![file("f1"), file("f2")],
            &empty_pins(),
            5,
        );
        assert_eq!(rows.len(), 2);
        let rows = merge(
            "x",
            Vec::new(),
            vec![file("f1"), file("f2")],
            &empty_pins(),
            1,
        );
        assert_eq!(rows.len(), 1);
    }

    // ── M10/F2 高亮一致性（用户earlier-round #2：query `a` 时 `$PatchCache$` 等
    // 文件行标题不高亮、应用行高亮 — 文件分支此前在 merge() 里硬编码为空）──

    #[test]
    fn m10f2_contains_tier_rows_highlight_every_query_occurrence_any_source() {
        let rows = merge(
            "a",
            vec![app_with("Calculator", 700, false)],
            vec![file("$PatchCache$"), file("readme.a.txt")],
            &empty_pins(),
            10,
        );
        let got = |title: &str| -> Vec<usize> {
            rows.iter()
                .find(|r| r.item.title == title)
                .unwrap_or_else(|| panic!("row {title} present"))
                .highlights
                .clone()
        };
        // FILE rows (Everything source) must highlight every 'a' occurrence:
        // `$PatchCache$` = $ P a t c h C a c h e $ -> indices 2 and 7.
        assert_eq!(
            got("$PatchCache$"),
            vec![2, 7],
            "M10/F2: contains-tier file rows highlight all occurrences"
        );
        // APP rows in the SAME tier follow the SAME all-occurrence rule
        // (previously the provider's single best-match indices leaked the
        // inconsistency): Calculator -> 'a' at 1 and 6.
        assert_eq!(got("Calculator"), vec![1, 6]);
        assert_eq!(got("readme.a.txt"), vec![2, 7]);
    }

    #[test]
    fn m10f2_pinyin_fuzzy_tiers_pass_through_and_equal_tier_is_whole_title() {
        // Pinyin tier keeps provider-mapped indices (may point at characters
        // other than the query letters — documented as normal, F2 口径).
        let rows = merge(
            "jsb",
            vec![app_with("记事本", 500, true)],
            vec![file("其他.txt")],
            &empty_pins(),
            10,
        );
        assert_eq!(rows[0].highlights, vec![0], "pinyin pass-through");
        assert!(
            rows[1].highlights.is_empty(),
            "non-containing file stays blank"
        );
        // Fuzzy apps pass their provider indices through untouched.
        let rows = merge("q", vec![app("app1", 5)], vec![], &empty_pins(), 4);
        assert_eq!(rows[0].highlights, vec![0], "fuzzy pass-through");
        // Equal tier = the whole title highlighted (case-insensitive).
        let rows = merge("calc", vec![app("Calc", 1)], vec![], &empty_pins(), 4);
        assert_eq!(rows[0].highlights, vec![0, 1, 2, 3]);
        let rows = merge(
            "a",
            Vec::new(),
            vec![file("Aardvark.txt")],
            &empty_pins(),
            4,
        );
        assert_eq!(rows[0].highlights, vec![0, 1, 5], "case-insensitive hits");
    }

    #[test]
    fn m10f2_contains_indices_pure_matrix() {
        assert_eq!(contains_indices("$PatchCache$", "a"), vec![2, 7]);
        assert_eq!(
            contains_indices("aaa", "aa"),
            vec![0, 1, 2],
            "overlap dedup"
        );
        assert_eq!(contains_indices("Calculator", "CALC"), vec![0, 1, 2, 3]);
        assert_eq!(contains_indices("readme", ""), Vec::new());
        assert_eq!(contains_indices("readme", "zz"), Vec::new());
        assert_eq!(contains_indices("中文 文件", "文件"), vec![3, 4]);
    }
}
