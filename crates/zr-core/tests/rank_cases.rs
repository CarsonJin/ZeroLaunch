//! Integration tests for multi-source ranking, merging and truncation
//! (plan §3 rule 5; M6/D2 tiering + M6/D3 pinned block, fixtures
//! `tests_data/apps` + `tests_data/files`).
//!
//! Migration notes (M6, PM task: 逐条申报行为变更 vs 断言适配):
//! * `apps_sorted_by_score_desc_then_title_asc_on_ties` /
//!   `equal_score_and_title_keeps_input_order` — 断言适配（sort_apps 行为未变，
//!   仅 ScoredItem 新增 pinyin_hit 字段）。
//! * `merge_puts_apps_before_files_even_when_app_scores_are_low` /
//!   `merge_truncates_to_max_results` / `files_fill_the_budget_when_apps_are_fewer` /
//!   `empty_queries_produce_no_rows_from_any_source` /
//!   `merge_sorts_unsorted_apps_before_appending_files` — 断言适配（同层内
//!   应用在前 + 分数序保持；这些用例全部构造为同 tier，输出序与 M5 一致）。
//! * `fixture_search_combines_apps_and_files_with_config_caps` — 行为变更点
//!   核对：`report` 两个文件在 M6 分层下仍是 fixture 顺序（无 Equal/Contains
//!   差异：二者文件名都含 report → 同层保持原序），断言不变即绿。
//! * `everything_cap_and_search_cap_interplay` — 断言适配：25 个 app 名均为
//!   `app-XX` 同层（Fuzzy，query "zzz" 不含 app 名），files 同为 Fuzzy
//!   且含字面包含 → 见下：query 改为分层中性的 "zzz" 并显式记录。

use std::path::{Path, PathBuf};

use zr_core::config::Config;
use zr_core::model::{Action, ItemSource, ResultItem};
use zr_core::pins::PinStore;
use zr_core::provider::apps::{parse_entries_tsv, search_apps};
use zr_core::provider::files::{FileEntry, filter_files, parse_files_tsv, to_result_items};
use zr_core::search::matcher::FuzzyMatcher;
use zr_core::search::rank::{FileMatch, merge_pinyin};
use zr_core::search::rank::{RankTier, ScoredItem, merge, sort_apps, tier_of};

fn fixture(rel: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests_data")
        .join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn app(title: &str, score: u32, highlights: Vec<usize>) -> ScoredItem {
    app_hit(title, score, highlights, false)
}

fn app_hit(title: &str, score: u32, highlights: Vec<usize>, pinyin_hit: bool) -> ScoredItem {
    ScoredItem {
        item: ResultItem {
            title: title.to_string(),
            subtitle: format!("C:\\Apps\\{title}.lnk"),
            source: ItemSource::App,
            action: Action::LaunchApp {
                path: format!("C:\\Apps\\{title}.lnk").into(),
            },
        },
        score,
        highlights,
        pinyin_hit,
    }
}

fn file(title: &str) -> ResultItem {
    ResultItem {
        title: title.to_string(),
        subtitle: format!("C:\\Files\\{title}"),
        source: ItemSource::File,
        action: Action::OpenFile {
            path: format!("C:\\Files\\{title}").into(),
        },
    }
}

fn titles_of(rows: &[zr_core::search::rank::RankedRow]) -> Vec<&str> {
    rows.iter().map(|r| r.item.title.as_str()).collect()
}

fn no_pins() -> PinStore {
    PinStore::new()
}

#[test]
fn apps_sorted_by_score_desc_then_title_asc_on_ties() {
    let sorted = sort_apps(vec![
        app("c", 10, vec![]),
        app("a", 10, vec![]),
        app("top", 30, vec![]),
        app("b", 10, vec![]),
    ]);
    let titles: Vec<&str> = sorted.iter().map(|s| s.item.title.as_str()).collect();
    assert_eq!(titles, vec!["top", "a", "b", "c"]);
    // Scores are non-increasing.
    assert!(sorted.windows(2).all(|w| w[0].score >= w[1].score));
    // Positive control: title tie-break is really applied (input was c, a, b).
    assert_ne!(
        titles,
        vec!["top", "c", "a", "b"],
        "tie order must not just preserve input order"
    );
}

#[test]
fn equal_score_and_title_keeps_input_order() {
    let first = ScoredItem {
        item: ResultItem {
            title: "dup".to_string(),
            subtitle: "first".to_string(),
            source: ItemSource::App,
            action: Action::None,
        },
        score: 5,
        highlights: vec![],
        pinyin_hit: false,
    };
    let second = ScoredItem {
        item: ResultItem {
            title: "dup".to_string(),
            subtitle: "second".to_string(),
            source: ItemSource::App,
            action: Action::None,
        },
        score: 5,
        highlights: vec![],
        pinyin_hit: false,
    };
    let sorted = sort_apps(vec![first, second]);
    assert_eq!(sorted[0].item.subtitle, "first");
    assert_eq!(sorted[1].item.subtitle, "second");
}

#[test]
fn merge_puts_apps_before_files_even_when_app_scores_are_low() {
    // All titles share the Fuzzy tier for query "zzz" -> identical order to M5.
    let rows = merge(
        "zzz",
        vec![app("app-low", 1, vec![0, 2]), app("app-high", 5, vec![1])],
        vec![file("f1.txt"), file("f2.txt")],
        &no_pins(),
        10,
    );
    assert_eq!(
        titles_of(&rows),
        vec!["app-high", "app-low", "f1.txt", "f2.txt"]
    );
    let sources: Vec<ItemSource> = rows.iter().map(|r| r.item.source).collect();
    assert_eq!(
        sources,
        vec![
            ItemSource::App,
            ItemSource::App,
            ItemSource::File,
            ItemSource::File
        ]
    );
    // M10/F2 口径：Equal/Contains 层高亮由 merge 统一重算；本用例 query "zzz"
    // 无任何标题包含（全部 Fuzzy），故 app 保留 provider 索引、file 为空。
    assert_eq!(rows[0].highlights, vec![1]);
    assert_eq!(rows[1].highlights, vec![0, 2]);
    assert!(rows[2].highlights.is_empty());
    assert!(rows[3].highlights.is_empty());
}

#[test]
fn merge_truncates_to_max_results() {
    // Query "zz" puts everything in the Fuzzy tier (assertion adaptation:
    // same-tier apps-before-files order equals the M5 output).
    let apps = vec![app("a1", 9, vec![]), app("a2", 5, vec![])];
    let files = vec![file("f1"), file("f2"), file("f3"), file("f4"), file("f5")];

    let rows = merge("zz", apps.clone(), files.clone(), &no_pins(), 4);
    assert_eq!(titles_of(&rows), vec!["a1", "a2", "f1", "f2"]);

    let rows = merge("zz", apps.clone(), files.clone(), &no_pins(), 1);
    assert_eq!(titles_of(&rows), vec!["a1"]);

    let rows = merge("zz", apps.clone(), files.clone(), &no_pins(), 0);
    assert!(rows.is_empty());

    let rows = merge("zz", apps, files, &no_pins(), 100);
    assert_eq!(rows.len(), 7);

    // Truncation with apps alone exceeding the budget.
    let many_apps: Vec<ScoredItem> = (0..5)
        .map(|i| app(&format!("app-{i}"), 100 - i as u32, vec![]))
        .collect();
    let rows = merge("zz", many_apps, vec![file("f1")], &no_pins(), 3);
    assert_eq!(titles_of(&rows), vec!["app-0", "app-1", "app-2"]);
}

#[test]
fn files_fill_the_budget_when_apps_are_fewer_or_absent() {
    let files = vec![file("f1"), file("f2"), file("f3")];
    let rows = merge(
        "zz",
        vec![app("only-app", 7, vec![])],
        files.clone(),
        &no_pins(),
        4,
    );
    assert_eq!(titles_of(&rows), vec!["only-app", "f1", "f2", "f3"]);

    let rows = merge("zz", Vec::new(), files.clone(), &no_pins(), 2);
    assert_eq!(titles_of(&rows), vec!["f1", "f2"]);
    assert!(rows.iter().all(|r| r.item.source == ItemSource::File));

    let rows = merge("zz", Vec::new(), files, &no_pins(), 10);
    assert_eq!(rows.len(), 3);
}

#[test]
fn empty_queries_produce_no_rows_from_any_source() {
    let apps = parse_entries_tsv(&fixture("apps/sample_apps.tsv"), true);
    let files = parse_files_tsv(&fixture("files/sample_files.tsv"));
    let mut m = FuzzyMatcher::new();

    let app_hits = search_apps(&apps, "", &mut m);
    let file_hits = filter_files(&files, "", 30);
    assert!(app_hits.is_empty());
    assert!(file_hits.is_empty());
    let rows = merge(
        "",
        app_hits,
        to_result_items(&file_hits, 30),
        &no_pins(),
        50,
    );
    assert!(rows.is_empty());
}

#[test]
fn fixture_search_combines_apps_and_files_with_config_caps() {
    let cfg = Config::default();
    let apps = parse_entries_tsv(&fixture("apps/sample_apps.tsv"), true);
    let files = parse_files_tsv(&fixture("files/sample_files.tsv"));
    let mut m = FuzzyMatcher::new();

    // Query "report": no app matches, two files match case-insensitively in
    // fixture order. Both file names contain "report" -> same Contains tier,
    // fixture order preserved (M5 behaviour unchanged).
    let app_hits = search_apps(&apps, "report", &mut m);
    assert!(app_hits.is_empty());
    let file_hits = filter_files(&files, "report", cfg.everything.max_results);
    let file_titles: Vec<&str> = file_hits.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(file_titles, vec!["Report 2024.docx", "report-notes.txt"]);
    let rows = merge(
        "report",
        app_hits,
        to_result_items(&file_hits, cfg.everything.max_results),
        &no_pins(),
        cfg.search.max_results,
    );
    assert_eq!(
        titles_of(&rows),
        vec!["Report 2024.docx", "report-notes.txt"]
    );
    assert_eq!(
        rows[0].item.subtitle,
        r"C:\Users\tester\Documents\Report 2024.docx"
    );
    assert!(rows.iter().all(|r| r.item.source == ItemSource::File));
    assert_eq!(
        rows[0].item.action,
        Action::OpenFile {
            path: r"C:\Users\tester\Documents\Report 2024.docx".into()
        }
    );

    // Query "notepad": one app match (Equal tier), no file matches.
    let app_hits = search_apps(&apps, "notepad", &mut m);
    let file_hits = filter_files(&files, "notepad", cfg.everything.max_results);
    assert_eq!(app_hits.len(), 1);
    assert!(file_hits.is_empty());
    let rows = merge(
        "notepad",
        app_hits,
        to_result_items(&file_hits, cfg.everything.max_results),
        &no_pins(),
        cfg.search.max_results,
    );
    assert_eq!(titles_of(&rows), vec!["Notepad"]);
    assert_eq!(rows[0].item.source, ItemSource::App);
    assert_eq!(
        rows[0].item.action,
        Action::LaunchApp {
            path: r"C:\Windows\System32\notepad.exe".into()
        }
    );
    assert!(!rows[0].highlights.is_empty());

    // Query "readme": file-only hit keeps its derived action.
    let app_hits = search_apps(&apps, "readme", &mut m);
    assert!(app_hits.is_empty());
    let file_hits = filter_files(&files, "readme", cfg.everything.max_results);
    assert_eq!(file_hits.len(), 1);
    assert_eq!(file_hits[0].name, "readme.md");
    let rows = merge(
        "readme",
        app_hits,
        to_result_items(&file_hits, cfg.everything.max_results),
        &no_pins(),
        cfg.search.max_results,
    );
    assert_eq!(titles_of(&rows), vec!["readme.md"]);
    assert_eq!(rows[0].item.source, ItemSource::File);
}

#[test]
fn everything_cap_and_search_cap_interplay() {
    let cfg = Config::default();
    let many: Vec<FileEntry> = (0..35)
        .map(|i| FileEntry::from_path(format!("C:\\Data\\file-{i:02}.txt")))
        .collect();

    // Provider truncates to everything.max_results (default 30).
    let capped = to_result_items(&many, cfg.everything.max_results);
    assert_eq!(capped.len(), 30);
    assert_eq!(capped.first().unwrap().title, "file-00.txt");
    assert_eq!(capped.last().unwrap().title, "file-29.txt");

    // 25 apps + 30 files = 55 -> merged list truncated to search.max_results (50).
    // Query "zzz" keeps every row in the Fuzzy tier (assertion adaptation,
    // M5 output unchanged).
    let apps25: Vec<ScoredItem> = (0..25)
        .map(|i| app(&format!("app-{i:02}"), 1000 - i as u32, vec![0]))
        .collect();
    let rows = merge(
        "zzz",
        apps25,
        capped.clone(),
        &no_pins(),
        cfg.search.max_results,
    );
    assert_eq!(rows.len(), 50);
    assert!(rows[..25].iter().all(|r| r.item.source == ItemSource::App));
    assert!(rows[25..].iter().all(|r| r.item.source == ItemSource::File));
    assert_eq!(rows[25].item.title, "file-00.txt");
    assert_eq!(rows[49].item.title, "file-24.txt");

    // 10 apps + 30 files = 40 <= 50: budget is not exceeded and nothing drops.
    let apps10: Vec<ScoredItem> = (0..10)
        .map(|i| app(&format!("app-{i:02}"), 100 - i as u32, vec![]))
        .collect();
    let rows = merge(
        "zzz",
        apps10,
        to_result_items(&many, cfg.everything.max_results),
        &no_pins(),
        cfg.search.max_results,
    );
    assert_eq!(rows.len(), 40);
    assert_eq!(rows[10].item.title, "file-00.txt");
    assert_eq!(rows[39].item.title, "file-29.txt");
}

#[test]
fn merge_sorts_unsorted_apps_before_appending_files() {
    // Same Fuzzy tier for "zzz" -> pure score order like M5.
    let rows = merge(
        "zzz",
        vec![
            app("low", 1, vec![]),
            app("high", 9, vec![]),
            app("mid", 5, vec![]),
        ],
        vec![file("f.txt")],
        &no_pins(),
        10,
    );
    assert_eq!(titles_of(&rows), vec!["high", "mid", "low", "f.txt"]);
}

// ── M6/D2 分层排序（相等 > 包含 > 拼音 > 模糊）──────────────────────────────

#[test]
fn m6d2_equal_name_ranks_above_contains_even_with_lower_score() {
    // Pre-M6 baseline (red evidence): the old merge() sorted purely by score
    // and produced ["calculator", "calc"] for this fixture.
    let rows = merge(
        "calc",
        vec![app("calculator", 100, vec![]), app("calc", 50, vec![])],
        vec![],
        &no_pins(),
        10,
    );
    assert_eq!(
        titles_of(&rows),
        vec!["calc", "calculator"],
        "exact-name match must outrank contains-match regardless of score"
    );
}

#[test]
fn m6d2_file_name_equal_beats_app_contains_when_tier_differs() {
    let rows = merge(
        "calc",
        vec![app("calc-tool", 300, vec![])],
        vec![file("calc")],
        &no_pins(),
        10,
    );
    assert_eq!(
        titles_of(&rows),
        vec!["calc", "calc-tool"],
        "file exact-name (equal tier) must precede app contains"
    );
}

#[test]
fn m6d2_pinyin_hits_rank_after_literal_contains_and_before_fuzzy() {
    // 拼音命中（名称不含 query）落在字面包含之后、模糊相关之前。
    let rows = merge(
        "jsb",
        vec![
            app_hit("JunkSubBox", 999, vec![], false),
            app_hit("记事本", 500, vec![0], true),
            app_hit("JsBrowser", 100, vec![], false),
        ],
        vec![],
        &no_pins(),
        10,
    );
    assert_eq!(
        titles_of(&rows),
        vec!["JsBrowser", "记事本", "JunkSubBox"],
        "contains > pinyin > fuzzy"
    );
}

#[test]
fn m6d2_full_pinyin_of_name_counting_as_contains_stays_in_contains_tier() {
    // A name literally containing the query wins the Contains tier even when
    // the winning key was pinyin (tier_of precedence).
    assert_eq!(tier_of("JSBrowser", "jsb", true), RankTier::Contains);
    assert_eq!(tier_of("记事本", "jsb", true), RankTier::Pinyin);
}

#[test]
fn m6d2_remerge_after_expansion_keeps_tier_order() {
    // D1 regression guard: re-merging the same candidate sets with a bigger
    // budget must reproduce the identical prefix order.
    let apps = vec![
        app("calc", 40, vec![]),
        app("calculator", 90, vec![]),
        app("misc", 80, vec![]),
    ];
    let files = vec![file("calc-readme.md"), file("unrelated.bin")];
    let small = merge("calc", apps.clone(), files.clone(), &no_pins(), 4);
    let big = merge("calc", apps, files, &no_pins(), 50);
    assert_eq!(
        titles_of(&small),
        titles_of(&big)[..4],
        "truncated prefix must equal the expanded order"
    );
    assert_eq!(
        titles_of(&big),
        vec![
            "calc",
            "calculator",
            "calc-readme.md",
            "misc",
            "unrelated.bin"
        ]
    );
}

// ---- M31: file-pinyin uplift ordering ----

fn m31_file_item(title: &str, path: &str) -> ResultItem {
    ResultItem {
        title: title.to_string(),
        subtitle: path.to_string(),
        source: ItemSource::File,
        action: Action::OpenFile {
            path: PathBuf::from(path),
        },
    }
}

#[test]
fn m31_pinyin_file_row_lands_in_pinyin_tier_below_app_pinyin_rows() {
    // App row (pinyin hit, same tier) must stay BEFORE the uplifted file row
    // (compare_entries is_app rule), and the file row must beat plain-fuzzy
    // file rows while carrying its CJK highlights.
    let apps = vec![ScoredItem {
        item: m31_file_item("我不配.docx", "D:\\x"),
        score: 40,
        highlights: vec![0, 1, 2],
        pinyin_hit: true,
    }];
    let files = vec![
        FileMatch {
            item: m31_file_item("report.pdf", "D:\\y"),
            pinyin: None, // fuzzy file row (Everything path hit, no title link)
        },
        FileMatch {
            item: m31_file_item("我不配.txt", "D:\\z"),
            pinyin: Some((50, vec![0, 1, 2])),
        },
    ];
    let rows = merge_pinyin("wbp", apps, files, &PinStore::new(), 50);
    let titles: Vec<&str> = rows.iter().map(|r| r.item.title.as_str()).collect();
    assert_eq!(
        titles,
        vec!["我不配.docx", "我不配.txt", "report.pdf"],
        "app pinyin first, uplifted file second, fuzzy file last"
    );
    assert_eq!(
        rows[1].highlights,
        vec![0, 1, 2],
        "CJK glyph highlights survive"
    );
}

#[test]
fn m31_literal_contains_wins_over_pinyin_for_file_rows() {
    // A file whose title literally contains the query stays in Contains tier
    // (literal hit beats pinyin); pinyin info is ignored for it.
    let files = vec![FileMatch {
        item: m31_file_item("wbp工具.txt", "D:\\w"),
        pinyin: Some((99, vec![3, 4])),
    }];
    let rows = merge_pinyin("wbp", vec![], files, &PinStore::new(), 50);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].highlights,
        vec![0, 1, 2],
        "literal Contains indices win"
    );
}

#[test]
fn m31_merge_delegation_keeps_old_semantics_without_pinyin() {
    // `merge` (delegate) must behave exactly as before: no pinyin marks,
    // path-only file hits keep blank highlights in Fuzzy tier.
    let files = vec![m31_file_item("我不配.docx", "D:\\z")];
    let rows = zr_core::search::rank::merge("jsq", vec![], files, &PinStore::new(), 50);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].highlights.is_empty());
}
