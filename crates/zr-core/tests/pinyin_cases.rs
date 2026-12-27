//! Integration tests for pinyin matching (acceptance 6, fixture
//! `tests_data/apps/sample_apps.tsv`).

use std::path::Path;

use zr_core::provider::apps::{AppEntry, MatchKey, match_app, parse_entries_tsv, search_apps};
use zr_core::search::matcher::FuzzyMatcher;

fn fixture(rel: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests_data")
        .join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn apps(pinyin_enabled: bool) -> Vec<AppEntry> {
    parse_entries_tsv(&fixture("apps/sample_apps.tsv"), pinyin_enabled)
}

fn entry<'a>(list: &'a [AppEntry], name: &str) -> &'a AppEntry {
    list.iter()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("missing fixture app `{name}`"))
}

#[test]
fn fixture_full_and_initials_are_exact() {
    let list = apps(true);
    assert_eq!(list.len(), 6);
    let expected: [(&str, &str, &str); 6] = [
        ("计算器", "jisuanqi", "jsq"),
        ("微信 WeChat", "weixinwechat", "wxwechat"),
        ("Notepad", "notepad", "notepad"),
        ("Visual Studio Code", "visualstudiocode", "visualstudiocode"),
        ("QQ音乐", "qqyinle", "qqyl"),
        ("网易云音乐", "wangyiyunyinle", "wyyyl"),
    ];
    for (name, full, initials) in expected {
        let e = entry(&list, name);
        let py = e
            .pinyin
            .as_ref()
            .unwrap_or_else(|| panic!("pinyin missing for {name}"));
        assert_eq!(py.full, full, "full pinyin for {name}");
        assert_eq!(py.initials, initials, "initials for {name}");
        // Negative control: for names containing CJK the two forms differ
        // (pure-ASCII names intentionally have full == initials).
        let has_cjk = name.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
        if has_cjk {
            assert_ne!(
                py.full, py.initials,
                "{name}: full should differ from initials"
            );
        }
    }
    // A known-wrong reading must not be produced (pinyin's plain reading of
    // 乐 is "le", not "yue").
    let qq = entry(&list, "QQ音乐");
    assert_eq!(qq.pinyin.as_ref().unwrap().full, "qqyinle");
}

#[test]
fn full_pinyin_initials_and_short_prefix_queries() {
    let list = apps(true);
    let mut m = FuzzyMatcher::new();

    let cases: [(&str, &str, MatchKey); 8] = [
        ("jisuanqi", "计算器", MatchKey::PinyinFull),
        ("jisuan", "计算器", MatchKey::PinyinFull),
        ("jsq", "计算器", MatchKey::PinyinInitials),
        ("js", "计算器", MatchKey::PinyinInitials),
        ("weixin", "微信 WeChat", MatchKey::PinyinFull),
        ("wx", "微信 WeChat", MatchKey::PinyinInitials),
        ("wangyiyun", "网易云音乐", MatchKey::PinyinFull),
        ("wyyyl", "网易云音乐", MatchKey::PinyinInitials),
    ];
    for (query, expected_title, expected_key) in cases {
        let hits = search_apps(&list, query, &mut m);
        assert!(!hits.is_empty(), "query `{query}` must hit");
        assert_eq!(hits[0].item.title, expected_title, "query `{query}`");
        let best = match_app(entry(&list, expected_title), query, &mut m)
            .unwrap_or_else(|| panic!("direct match for `{query}`"));
        assert_eq!(best.key, expected_key, "query `{query}` key");
        assert_eq!(best.score, hits[0].score, "query `{query}` score");
    }

    // `wyyy` is a prefix of the initials `wyyyl`.
    let best = match_app(entry(&list, "网易云音乐"), "wyyy", &mut m).expect("initials prefix");
    assert_eq!(best.key, MatchKey::PinyinInitials);

    // `qqyl` hits QQ音乐 via initials (beating its full-pinyin subsequence).
    let best = match_app(entry(&list, "QQ音乐"), "qqyl", &mut m).expect("qqyl match");
    assert_eq!(best.key, MatchKey::PinyinInitials);
    let hits = search_apps(&list, "qqyl", &mut m);
    assert_eq!(hits[0].item.title, "QQ音乐");

    // `yinle` appears in both Chinese music apps' full pinyin.
    let hits = search_apps(&list, "yinle", &mut m);
    let titles: Vec<&str> = hits.iter().map(|h| h.item.title.as_str()).collect();
    assert_eq!(hits.len(), 2, "titles: {titles:?}");
    assert!(titles.contains(&"QQ音乐"));
    assert!(titles.contains(&"网易云音乐"));
    // Sorted descending by score.
    assert!(hits[0].score >= hits[1].score);
}

#[test]
fn mixed_chinese_latin_names_match_by_name_and_pinyin() {
    let list = apps(true);
    let mut m = FuzzyMatcher::new();

    // Latin part of a mixed name.
    let best = match_app(entry(&list, "微信 WeChat"), "wechat", &mut m).expect("wechat");
    assert_eq!(best.key, MatchKey::Name);
    // Chinese part.
    let best = match_app(entry(&list, "微信 WeChat"), "微信", &mut m).expect("微信");
    assert_eq!(best.key, MatchKey::Name);
    // Mixed-language query spanning Chinese + Latin. The space in the name
    // (char index 2) is skipped, so 微 信 W e C map to [0, 1, 3, 4, 5].
    let best = match_app(entry(&list, "微信 WeChat"), "微信wec", &mut m).expect("微信wec");
    assert_eq!(best.key, MatchKey::Name);
    assert_eq!(best.highlights, vec![0, 1, 3, 4, 5]);

    // Pure English names.
    let hits = search_apps(&list, "notepad", &mut m);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].item.title, "Notepad");
    let hits = search_apps(&list, "vsc", &mut m);
    assert_eq!(hits[0].item.title, "Visual Studio Code");
    let hits = search_apps(&list, "code", &mut m);
    assert_eq!(hits[0].item.title, "Visual Studio Code");
}

#[test]
fn pinyin_disabled_only_matches_original_names() {
    let off = apps(false);
    assert!(off.iter().all(|e| e.pinyin.is_none()));
    let on = apps(true);
    assert!(on.iter().all(|e| e.pinyin.is_some()));

    let mut m = FuzzyMatcher::new();
    let pinyin_only_queries = [
        "jsq",
        "jisuanqi",
        "weixin",
        "wx",
        "qqyl",
        "wyyyl",
        "wangyiyun",
    ];
    for query in pinyin_only_queries {
        assert!(
            search_apps(&off, query, &mut m).is_empty(),
            "pinyin-off must not match `{query}`"
        );
        // Positive control: the exact same query hits when pinyin is enabled.
        assert!(
            !search_apps(&on, query, &mut m).is_empty(),
            "pinyin-on must match `{query}`"
        );
    }

    // Original names still match with pinyin off.
    for (query, expected) in [
        ("计算器", "计算器"),
        ("微信", "微信 WeChat"),
        ("wechat", "微信 WeChat"),
        ("notepad", "Notepad"),
        ("visual", "Visual Studio Code"),
    ] {
        let hits = search_apps(&off, query, &mut m);
        assert_eq!(hits[0].item.title, expected, "pinyin-off query `{query}`");
    }
}

#[test]
fn highlights_are_sorted_unique_and_within_title() {
    let list = apps(true);
    let mut m = FuzzyMatcher::new();
    let queries = [
        "jsq",
        "jisuanqi",
        "weixin",
        "wx",
        "qqyl",
        "wyyyl",
        "wxwechat",
        "计算",
        "notepad",
        "vsc",
        "wechat",
        "微信wec",
    ];
    let mut pinyin_hits = 0;
    for query in queries {
        let hits = search_apps(&list, query, &mut m);
        assert!(
            !hits.is_empty(),
            "query `{query}` must hit at least one app"
        );
        for hit in &hits {
            let char_count = hit.item.title.chars().count();
            assert!(
                hit.highlights.iter().all(|&i| i < char_count),
                "highlight out of range for `{query}` -> {}: {:?}",
                hit.item.title,
                hit.highlights
            );
            assert!(
                hit.highlights.windows(2).all(|w| w[0] < w[1]),
                "highlights must be sorted & unique for `{query}` -> {}: {:?}",
                hit.item.title,
                hit.highlights
            );
        }
        if let Some(py) = entry(&list, "计算器").pinyin.as_ref() {
            for key_query in ["jsq", "jisuanqi"] {
                if query == key_query {
                    let best = match_app(entry(&list, "计算器"), query, &mut m).unwrap();
                    assert!(!best.highlights.is_empty());
                    // Full pinyin match covers all three characters; initials too.
                    assert_eq!(best.highlights, vec![0, 1, 2]);
                    pinyin_hits += 1;
                }
            }
            let _ = py;
        }
    }
    assert_eq!(
        pinyin_hits, 2,
        "the two calculator pinyin queries were checked"
    );

    // Partial pinyin: `weixin` highlights only 微 and 信 (indices 0 and 1).
    let best = match_app(entry(&list, "微信 WeChat"), "weixin", &mut m).expect("weixin");
    assert_eq!(best.highlights, vec![0, 1]);
    // Initials `wx` also map back to 微 and 信.
    let best = match_app(entry(&list, "微信 WeChat"), "wx", &mut m).expect("wx");
    assert_eq!(best.highlights, vec![0, 1]);

    // `wyyy` covers the first four characters of 网易云音乐.
    let best = match_app(entry(&list, "网易云音乐"), "wyyy", &mut m).expect("wyyy");
    assert_eq!(best.highlights, vec![0, 1, 2, 3]);
}

#[test]
fn empty_query_and_non_matching_queries_yield_no_rows() {
    let list = apps(true);
    let mut m = FuzzyMatcher::new();
    assert!(search_apps(&list, "", &mut m).is_empty());
    assert!(search_apps(&list, "zzzzzz", &mut m).is_empty());
    assert!(search_apps(&list, "987654321", &mut m).is_empty());
    for e in &list {
        assert!(match_app(e, "", &mut m).is_none());
    }
    assert!(match_app(entry(&list, "计算器"), "xyz", &mut m).is_none());
    // Positive control: a real query returns something.
    assert!(!search_apps(&list, "notepad", &mut m).is_empty());
}
