//! File result entries plus pure filtering / truncation logic (requirement 4).
//! The actual Everything IPC queries live in `zr-win` behind
//! [`crate::platform::FileSearchService`].

use std::path::{Path, PathBuf};

use crate::model::{Action, ItemSource, ResultItem};

/// One file hit (from the platform search service or a fixture).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
}

impl FileEntry {
    /// Builds an entry, deriving `name` from the last path component.
    pub fn from_path(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let name = file_name_of(&path);
        Self { name, path }
    }
}

/// Last component of `path`, treating both `\` and `/` as separators on every
/// platform (keeps fixtures deterministic).
pub fn file_name_of(path: &Path) -> String {
    let text = path.to_string_lossy();
    let trimmed = text.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return text.into_owned();
    }
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed)
        .to_string()
}

/// Parses a TSV fixture (`name<TAB>path` per line, or a bare full path;
/// blank lines and `#` comments ignored).
pub fn parse_files_tsv(text: &str) -> Vec<FileEntry> {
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
                out.push(FileEntry {
                    name: name.to_string(),
                    path: PathBuf::from(path),
                });
            }
        } else {
            out.push(FileEntry::from_path(PathBuf::from(line)));
        }
    }
    out
}

/// Case-insensitive substring filter on `name` or full `path`, truncated to
/// `max_results`. An empty query yields no rows (empty query => no results).
pub fn filter_files(files: &[FileEntry], query: &str, max_results: usize) -> Vec<FileEntry> {
    if query.is_empty() || max_results == 0 {
        return Vec::new();
    }
    let needle = query.to_lowercase();
    files
        .iter()
        .filter(|f| {
            f.name.to_lowercase().contains(&needle)
                || f.path.to_string_lossy().to_lowercase().contains(&needle)
        })
        .take(max_results)
        .cloned()
        .collect()
}

/// Converts entries into dropdown rows, truncated to `max_results`.
pub fn to_result_items(files: &[FileEntry], max_results: usize) -> Vec<ResultItem> {
    files
        .iter()
        .take(max_results)
        .map(|f| ResultItem {
            title: f.name.clone(),
            subtitle: f.path.to_string_lossy().into_owned(),
            source: ItemSource::File,
            action: Action::OpenFile {
                path: f.path.clone(),
            },
        })
        .collect()
}

/// M31: hard cap on how many file rows one query may run pinyin matching on
/// (throwaway build, no persistent cache). Same budget family as the file
/// row pipeline (default Everything budget 30, expansion cap is guarded by
/// `merge` truncation anyway); 64 covers the initial view with margin.
pub const FILE_PINYIN_MAX_ROWS: usize = 64;

/// M31 trigger gate (strict, 宁漏判不误判): only a pure ASCII-LETTERS query
/// (no spaces, dots, digits, CJK) may opt file rows into pinyin matching;
/// `search.pinyin` is checked by the caller.
pub fn pinyin_query_eligible(query: &str) -> bool {
    !query.is_empty() && query.bytes().all(|b| b.is_ascii_alphabetic())
}

/// `true` when `name` contains a CJK ideograph (BMP + ext-A core ranges);
/// pure-ASCII names never need the pinyin supplement.
pub fn contains_cjk(name: &str) -> bool {
    name.chars()
        .any(|c| matches!(c, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}'))
}

/// M31: query-time, throwaway pinyin match of one file NAME against an
/// ASCII-letter `query` (full + initials keys, mirrors `match_app`). Returns
/// `(score, char indices into name)` — indices via the existing
/// `name_indices_for_*` maps so the CJK glyphs highlight.
/// Callers must pre-gate on `search.pinyin` + `pinyin_query_eligible` and
/// cap the row count with `FILE_PINYIN_MAX_ROWS`.
pub fn file_pinyin_hit(
    name: &str,
    query: &str,
    matcher: &mut crate::search::matcher::FuzzyMatcher,
) -> Option<(u32, Vec<usize>)> {
    if !pinyin_query_eligible(query) || !contains_cjk(name) {
        return None;
    }
    let py = crate::search::pinyin::PinyinIndex::build(name);
    let mut best: Option<(u32, Vec<usize>)> = None;
    if let Some(hit) = matcher.match_indices(&py.full, query) {
        best = Some((hit.score, py.name_indices_for_full(&hit.indices)));
    }
    if let Some(hit) = matcher.match_indices(&py.initials, query)
        && best.as_ref().is_none_or(|b| hit.score > b.0)
    {
        best = Some((hit.score, py.name_indices_for_initials(&hit.indices)));
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<FileEntry> {
        vec![
            FileEntry::from_path(r"C:\Users\tester\Documents\Report.docx"),
            FileEntry::from_path(r"D:\Docs\readme.md"),
            FileEntry::from_path(r"D:\Docs\report-2024.pdf"),
        ]
    }

    #[test]
    fn name_is_derived_from_both_separators() {
        assert_eq!(file_name_of(Path::new(r"C:\a\b\c.txt")), "c.txt");
        assert_eq!(file_name_of(Path::new("D:/a/b/c.txt")), "c.txt");
        assert_eq!(file_name_of(Path::new(r"C:\dir\")), "dir");
        assert_eq!(file_name_of(Path::new("readme.md")), "readme.md");
    }

    #[test]
    fn m11h2_file_titles_keep_extension_end_to_end() {
        // H2 audit: Everything IPC yields FULL PATHS (`extract_paths` in
        // zr-win/everything.rs) -> FileEntry::from_path -> to_result_items.
        // The extension is never dropped on this chain.
        let entries: Vec<FileEntry> = [
            r"D:\zl-test\zltest-demo.txt",
            r"D:\文档 报告\一.txt",
            r"C:\Users\me\notes",
            r"D:\Program Files\Notepad--\",
            r"C:\",
        ]
        .iter()
        .map(FileEntry::from_path)
        .collect();
        let titles: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            titles,
            vec!["zltest-demo.txt", "一.txt", "notes", "Notepad--", "C:"]
        );
        let items = to_result_items(&entries, 10);
        assert_eq!(items[0].title, "zltest-demo.txt");
        assert_eq!(items[0].subtitle, r"D:\zl-test\zltest-demo.txt");
    }

    #[test]
    fn filter_is_case_insensitive_and_matches_name_or_path() {
        let files = sample();
        let hits = filter_files(&files, "REPORT", 10);
        assert_eq!(hits.len(), 2);
        // Matches directory part of the path too.
        let hits = filter_files(&files, "d:\\docs", 10);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name, "readme.md");
    }

    #[test]
    fn filter_truncates_and_handles_empty_or_zero() {
        let files = sample();
        assert_eq!(filter_files(&files, "report", 1).len(), 1);
        assert!(filter_files(&files, "", 10).is_empty());
        assert!(filter_files(&files, "report", 0).is_empty());
        assert!(filter_files(&files, "no-such-term", 10).is_empty());
    }

    #[test]
    fn result_items_carry_open_file_action_and_truncate() {
        let files = sample();
        let items = to_result_items(&files, 2);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Report.docx");
        assert_eq!(items[0].subtitle, r"C:\Users\tester\Documents\Report.docx");
        assert_eq!(items[0].source, ItemSource::File);
        assert_eq!(
            items[0].action,
            Action::OpenFile {
                path: PathBuf::from(r"C:\Users\tester\Documents\Report.docx")
            }
        );
        assert!(to_result_items(&files, 0).is_empty());
    }

    #[test]
    fn parse_files_tsv_accepts_named_and_bare_paths() {
        let text = "# fixtures\n\nReport.docx\tC:\\Docs\\Report.docx\nD:\\Docs\\readme.md\n";
        let parsed = parse_files_tsv(text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "Report.docx");
        assert_eq!(parsed[1].name, "readme.md");
        assert_eq!(parsed[1].path, PathBuf::from(r"D:\Docs\readme.md"));
    }

    // ---- M31: query-time file-name pinyin supplement ----

    #[test]
    fn m31_file_pinyin_positive_matrix() {
        use crate::search::matcher::FuzzyMatcher;
        let mut m = FuzzyMatcher::new();
        // initials: w-b-p -> 我不配
        let (score, hl) = file_pinyin_hit("我不配.docx", "wbp", &mut m).expect("initials hit");
        assert!(score > 0);
        assert_eq!(hl, vec![0, 1, 2], "highlights map onto the CJK glyphs");
        // full pinyin on the same name
        assert!(file_pinyin_hit("我不配.docx", "wobupei", &mut m).is_some());
        // directory-style name (no extension)
        assert!(file_pinyin_hit("计算器", "jsq", &mut m).is_some());
        // case-insensitive query normalization is the caller gate's job; the
        // matcher already lowercases both sides, mixed case must still hit.
        assert!(file_pinyin_hit("光伏计算器.xlsx", "JSQ", &mut m).is_some());
    }

    #[test]
    fn m31_file_pinyin_negative_matrix() {
        use crate::search::matcher::FuzzyMatcher;
        let mut m = FuzzyMatcher::new();
        // query gate: digits/dots/spaces/CJK never trigger
        for q in ["wbp2", "w.b", "w b", "不配", ""] {
            assert_eq!(file_pinyin_hit("我不配.docx", q, &mut m), None, "q={q}");
            assert!(!pinyin_query_eligible(q), "eligible gate q={q}");
        }
        // pure-ASCII names never enter the supplement
        assert_eq!(file_pinyin_hit("readme.txt", "jsq", &mut m), None);
        assert!(!contains_cjk("readme.txt"));
        // unrelated letters must not hit (no shared subsequence in pinyin)
        assert_eq!(file_pinyin_hit("我不配.docx", "zzz", &mut m), None);
    }

    #[test]
    fn m31_file_pinyin_budget_constant_is_single_source() {
        // Single hard cap, comfortably above the default Everything budget.
        assert_eq!(FILE_PINYIN_MAX_ROWS, 64);
    }

    #[test]
    fn m31_benchmark_thousand_cjk_names_bounded() {
        // Latency guardrail (wide margin): 1000 CJK titles, build+match each.
        use crate::search::matcher::FuzzyMatcher;
        use std::time::Instant;
        let mut m = FuzzyMatcher::new();
        let names: Vec<String> = (0..1000)
            .map(|i| format!("第{i:03}季度光伏组件阴影计算报表修订版{i}.xlsx"))
            .collect();
        let t = Instant::now();
        let mut hits = 0usize;
        for n in &names {
            if file_pinyin_hit(n, "wbp", &mut m).is_some() {
                hits += 1;
            }
        }
        let ms = t.elapsed().as_millis();
        println!("M31BENCH names=1000 elapsed_ms={ms} hits={hits}");
        assert!(
            ms < 30,
            "1000-row pinyin supplement must stay <30ms, got {ms}ms"
        );
    }
}
