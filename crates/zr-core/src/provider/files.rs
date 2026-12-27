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
}
