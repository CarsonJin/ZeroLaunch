//! Integration tests for configuration loading, defaults, validation and
//! backup/fallback (acceptance 3, fixtures in `tests_data/configs/`).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use zr_core::config::{
    Config, ConfigLocation, GeneralConfig, SearchMode, load_from_str, load_or_default,
};
use zr_core::history::LastQueryPolicy;

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests_data")
        .join(rel)
}

fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("zr-config-it-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn m8a1_show_on_startup_defaults_true_and_validates() {
    // M8/A1: new key must default to true (round-3 user requirement), parse
    // explicit false, and fall back to the default with a warning on junk.
    let c = Config::default();
    assert!(
        c.general.show_on_startup,
        "show_on_startup defaults to true"
    );
    let (cfg, warns) = load_from_str(
        "[general]
show_on_startup = false
",
    );
    assert!(!cfg.general.show_on_startup);
    assert!(
        warns.iter().all(|w| !w.contains("unknown")),
        "show_on_startup is a known key: {warns:?}"
    );
    let (bad, warns) = load_from_str(
        "[general]
show_on_startup = \"yes\"
",
    );
    assert!(
        bad.general.show_on_startup,
        "non-bool falls back to default"
    );
    assert!(
        warns.iter().any(|w| w.contains("show_on_startup")),
        "junk value must warn: {warns:?}"
    );
}

#[test]
fn all_defaults_match_plan_4_5_table() {
    let c = Config::default();
    // [general]
    assert_eq!(c.general.language, "system");
    assert_eq!(c.general.theme, "light");
    assert!(c.general.autostart, "autostart 默认开启");
    assert!(c.general.hide_on_focus_loss, "hide_on_focus_loss 默认开启");
    assert!(
        c.general.ignore_hotkey_fullscreen,
        "ignore_hotkey_fullscreen 默认开启"
    );
    // [hotkey]
    assert_eq!(c.hotkey.binding, "Alt+E");
    // [search]
    assert!(c.search.pinyin, "pinyin 默认开启");
    assert_eq!(c.search.mode, SearchMode::In);
    assert_eq!(c.search.mode.as_str(), "in");
    assert_eq!(c.search.max_results, 50);
    assert_eq!(c.search.debounce_ms, 50);
    // [everything]
    assert!(c.everything.enabled);
    assert_eq!(c.everything.max_results, 30);
    // [cmd]
    assert!(c.cmd.show_console);
    assert_eq!(c.cmd.working_dir, "");
    assert!(c.cmd.allow_multiline);
    assert!(!c.cmd.pause_on_exit);
    // [ui]
    assert_eq!(c.ui.width_ratio, 0.50);
    assert_eq!(c.ui.top_ratio, 0.25);
    assert_eq!(c.ui.total_height_ratio, 0.40);
    assert!(
        c.ui.retired_keys.is_empty(),
        "defaults carry no retired keys"
    );
    assert!(c.ui.scrollbar);
    assert_eq!(c.ui.font_size, 18);
    // [history]
    assert_eq!(c.history.last_query, LastQueryPolicy::SelectAll);
    assert_eq!(c.history.last_query.as_str(), "select_all");
    // Sanity (M24c-fix/F2): the ONLY cross invariant is the geometric sum;
    // the defaults sit one notch below it.
    assert!(c.ui.top_ratio + c.ui.total_height_ratio <= 1.0);
}

#[test]
fn missing_file_yields_defaults_without_warnings_or_backup() {
    let dir = unique_temp_dir("missing");
    let path = dir.join("does-not-exist.toml");
    let res = load_or_default(&path);
    assert_eq!(res.config, Config::default());
    assert!(res.warnings.is_empty(), "warnings: {:?}", res.warnings);
    assert!(!res.corrupt && !res.repaired);
    assert!(!path.exists(), "load must not create the config file");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn minimal_fixture_defaults_every_missing_field() {
    let res = load_or_default(&fixture("configs/minimal.toml"));
    assert!(
        res.warnings.is_empty(),
        "minimal.toml must not warn: {:?}",
        res.warnings
    );
    assert!(!res.corrupt && !res.repaired);
    assert_eq!(res.config.general.theme, "dark");
    assert_eq!(
        res.config,
        Config {
            general: GeneralConfig {
                theme: "dark".to_string(),
                ..GeneralConfig::default()
            },
            ..Config::default()
        }
    );
    // Explicit defaults untouched by minimal.toml.
    assert_eq!(res.config.general.language, "system");
    assert_eq!(res.config.search.max_results, 50);
    assert_eq!(res.config.ui.width_ratio, 0.50);
    assert_eq!(res.config.history.last_query, LastQueryPolicy::SelectAll);
}

#[test]
fn full_fixture_overrides_every_field_without_warnings() {
    let res = load_or_default(&fixture("configs/full.toml"));
    assert!(
        res.warnings.is_empty(),
        "full.toml must load cleanly: {:?}",
        res.warnings
    );
    assert!(!res.corrupt && !res.repaired);
    let c = res.config;
    assert_eq!(c.general.language, "zh-CN");
    assert_eq!(c.general.theme, "dark");
    assert!(!c.general.autostart);
    assert!(!c.general.hide_on_focus_loss);
    assert!(!c.general.ignore_hotkey_fullscreen);
    assert_eq!(c.hotkey.binding, "Ctrl+Space");
    assert!(!c.search.pinyin);
    assert_eq!(c.search.mode, SearchMode::Regex);
    assert_eq!(c.search.mode.as_str(), "regex");
    assert_eq!(c.search.max_results, 10);
    assert_eq!(c.search.debounce_ms, 120);
    assert!(!c.everything.enabled);
    assert_eq!(c.everything.max_results, 5);
    assert!(!c.cmd.show_console);
    assert_eq!(c.cmd.working_dir, "%USERPROFILE%");
    assert!(!c.cmd.allow_multiline);
    assert!(c.cmd.pause_on_exit);
    assert_eq!(c.ui.width_ratio, 0.6);
    assert_eq!(c.ui.top_ratio, 0.2);
    assert_eq!(c.ui.total_height_ratio, 0.7);
    assert!(!c.ui.scrollbar);
    assert_eq!(c.ui.font_size, 24);
    assert_eq!(c.history.last_query, LastQueryPolicy::Keep);
    // A full config differs from defaults in every section.
    let d = Config::default();
    assert_ne!(c.general, d.general);
    assert_ne!(c.hotkey, d.hotkey);
    assert_ne!(c.search, d.search);
    assert_ne!(c.everything, d.everything);
    assert_ne!(c.cmd, d.cmd);
    assert_ne!(c.ui, d.ui);
    assert_ne!(c.history, d.history);
}

#[test]
fn invalid_fixture_falls_back_per_field_with_warnings_and_keeps_valid_overrides() {
    let res = load_or_default(&fixture("configs/invalid.toml"));
    let c = res.config;
    let d = Config::default();
    assert!(!res.corrupt && !res.repaired);

    // Invalid fields fell back to defaults.
    assert_eq!(c.general.language, d.general.language);
    assert_eq!(c.general.theme, d.general.theme);
    assert_eq!(c.general.autostart, d.general.autostart);
    assert_eq!(c.hotkey.binding, d.hotkey.binding);
    assert_eq!(c.search.pinyin, d.search.pinyin);
    assert_eq!(c.search.mode, d.search.mode);
    assert_eq!(c.search.max_results, d.search.max_results);
    assert_eq!(c.search.debounce_ms, d.search.debounce_ms);
    assert_eq!(c.everything.max_results, d.everything.max_results);
    assert_eq!(c.cmd.working_dir, d.cmd.working_dir);
    assert_eq!(c.ui.width_ratio, d.ui.width_ratio);
    assert_eq!(c.ui.top_ratio, d.ui.top_ratio);
    assert_eq!(c.ui.font_size, d.ui.font_size);
    assert_eq!(c.history.last_query, d.history.last_query);
    // M24c: the two retired keys in invalid.toml surface for the settings
    // cleanup hint (they fell out of the typed struct; WARNs below).
    assert_eq!(c.ui.retired_keys, vec!["box_height", "row_height"]);

    // Valid values in the same file survived.
    assert!(!c.general.hide_on_focus_loss);
    assert!(c.everything.enabled);
    assert!(!c.cmd.show_console);
    assert!(c.cmd.allow_multiline);
    assert_eq!(c.ui.total_height_ratio, 0.5);
    assert!(!c.ui.scrollbar);

    // Every invalid/unknown entry produced a warning naming the field.
    for needle in [
        "general.language",
        "general.theme",
        "general.autostart",
        "general.unknown_key",
        "hotkey.binding",
        "search.pinyin",
        "search.mode",
        "search.max_results",
        "search.debounce_ms",
        "everything.max_results",
        "cmd.working_dir",
        "ui.width_ratio",
        "ui.top_ratio",
        "ui.box_height",
        "ui.row_height",
        "ui.font_size",
        "history.last_query",
        "bogus",
    ] {
        assert!(
            res.warnings.iter().any(|m| m.contains(needle)),
            "missing warning for `{needle}`; warnings = {:#?}",
            res.warnings
        );
    }
    // Valid fields must not be warned about.
    for clean in [
        "general.hide_on_focus_loss",
        "everything.enabled",
        "cmd.show_console",
        "cmd.allow_multiline",
        "ui.total_height_ratio",
        "ui.scrollbar",
    ] {
        assert!(
            !res.warnings.iter().any(|m| m.contains(clean)),
            "unexpected warning for valid field `{clean}`; warnings = {:#?}",
            res.warnings
        );
    }
}

#[test]
fn corrupt_fixture_is_left_untouched_and_defaults_are_used() {
    // M15/K1: startup NEVER renames/writes; corrupt -> defaults + advisory.
    let dir = unique_temp_dir("corrupt");
    let path = dir.join("config.toml");
    let original = std::fs::read_to_string(fixture("configs/corrupt.toml")).expect("read fixture");
    std::fs::write(&path, &original).expect("write corrupt copy");

    let res = load_or_default(&path);
    assert_eq!(res.config, Config::default());
    assert!(res.corrupt && !res.repaired);
    assert!(
        res.warnings.iter().any(|w| w.contains("parse failed")
            && w.contains("file left untouched")
            && w.contains("line")),
        "warnings must carry parse-fail + untouched + parser line: {:?}",
        res.warnings
    );
    assert!(
        res.warnings
            .iter()
            .any(|w| w.contains("single quotes") && w.contains("double every backslash")),
        "warnings must carry the fix recipe: {:?}",
        res.warnings
    );
    // The original stays exactly where and what it was.
    assert!(path.is_file(), "M15/K1 red line: file must NOT be moved");
    assert_eq!(std::fs::read_to_string(&path).expect("reread"), original);
    // And NO `.bak-*` sibling may ever appear from a load.
    let baks: Vec<_> = std::fs::read_dir(&dir)
        .expect("read dir")
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".bak-"))
        .collect();
    assert!(baks.is_empty(), "load must create no backup files");

    // Loading again is idempotent (still corrupt, still untouched, same size).
    let res2 = load_or_default(&path);
    assert_eq!(res2.config, Config::default());
    assert!(res2.corrupt);
    assert!(path.is_file());
    assert_eq!(std::fs::read_to_string(&path).expect("reread 2"), original);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn malformed_string_returns_defaults_and_one_warning() {
    let (cfg, warnings) = load_from_str("[general\ntheme = ");
    assert_eq!(cfg, Config::default());
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("parse failed"));
}

#[test]
fn config_location_precedence() {
    let dir = unique_temp_dir("location");
    let appdata = dir.join("appdata").join("config.toml");
    let exe_cfg = dir.join("exe-config.toml");
    let env_cfg = dir.join("env-config.toml");

    // High priority: env override wins regardless of the others.
    std::fs::write(&exe_cfg, "[general]\n").expect("write exe config");
    let loc = ConfigLocation {
        env_override: Some(env_cfg.clone()),
        exe_dir_config: Some(exe_cfg.clone()),
        appdata_config: appdata.clone(),
    };
    assert_eq!(loc.resolve(), env_cfg);

    // Portable exe-dir config wins over %APPDATA% when it exists.
    let loc = ConfigLocation {
        env_override: None,
        exe_dir_config: Some(exe_cfg.clone()),
        appdata_config: appdata.clone(),
    };
    assert_eq!(loc.resolve(), exe_cfg);

    // Missing exe-dir config -> %APPDATA% path (used even if not created yet).
    std::fs::remove_file(&exe_cfg).expect("remove exe config");
    let loc = ConfigLocation {
        env_override: None,
        exe_dir_config: Some(exe_cfg),
        appdata_config: appdata.clone(),
    };
    assert_eq!(loc.resolve(), appdata);

    // discover() builds candidate paths from the provided exe dir.
    let discovered = ConfigLocation::discover(Some(dir.as_path()));
    assert_eq!(discovered.exe_dir_config, Some(dir.join("config.toml")));
    assert!(!discovered.appdata_config.as_os_str().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ratio_cross_validation_via_fixture_text() {
    // M24c-fix/F2: cross validation is SUM-only (`top + total <= 1.0`).
    // Ordering pairs that the old rule reset are now accepted verbatim.
    let (cfg, warnings) = load_from_str("[ui]\ntop_ratio = 0.30\ntotal_height_ratio = 0.30\n");
    assert_eq!(cfg.ui.top_ratio, 0.30);
    assert_eq!(cfg.ui.total_height_ratio, 0.30);
    assert!(warnings.iter().all(|w| !w.contains("ratio")));

    // User old scene (45变25 链): top 0.45 with the factory total stays put.
    let (cfg, warnings) = load_from_str("[ui]\ntop_ratio = 0.45\ntotal_height_ratio = 0.40\n");
    assert_eq!(cfg.ui.top_ratio, 0.45);
    assert_eq!(cfg.ui.total_height_ratio, 0.40);
    assert!(warnings.iter().all(|w| !w.contains("ratio")));

    // top > total is NO LONGER illegal (30变40 链终结).
    let (cfg, warnings) = load_from_str("[ui]\ntop_ratio = 0.80\ntotal_height_ratio = 0.10\n");
    assert_eq!(cfg.ui.top_ratio, 0.80);
    assert_eq!(cfg.ui.total_height_ratio, 0.10);
    assert!(warnings.iter().all(|w| !w.contains("ratio")));

    // top + total > 1.0: total is reset to 0.40; 0.60 + 0.40 = 1.0 is
    // EXACTLY legal, so top survives (old code also reset top).
    let (cfg, warnings) = load_from_str("[ui]\ntop_ratio = 0.6\ntotal_height_ratio = 0.7\n");
    assert_eq!(cfg.ui.top_ratio, 0.6);
    assert_eq!(cfg.ui.total_height_ratio, 0.40);
    assert!(warnings.iter().any(|w| w.contains("total_height_ratio")));
    assert!(warnings.iter().all(|w| !w.contains("ui.top_ratio")));

    // Sum breach even against the default total -> top is reset too.
    let (cfg, warnings) = load_from_str("[ui]\ntop_ratio = 0.9\ntotal_height_ratio = 0.9\n");
    assert_eq!(cfg.ui.top_ratio, 0.25);
    assert_eq!(cfg.ui.total_height_ratio, 0.40);
    assert!(warnings.iter().any(|w| w.contains("total_height_ratio")));
    assert!(warnings.iter().any(|w| w.contains("ui.top_ratio")));
}

#[test]
fn history_and_mode_values_via_inline_config() {
    for (raw, policy) in [
        ("select_all", LastQueryPolicy::SelectAll),
        ("keep", LastQueryPolicy::Keep),
        ("clear", LastQueryPolicy::Clear),
    ] {
        let (cfg, warnings) = load_from_str(&format!("[history]\nlast_query = \"{raw}\"\n"));
        assert!(warnings.is_empty(), "{raw}: {warnings:?}");
        assert_eq!(cfg.history.last_query, policy);
    }
    for (raw, mode) in [("in", SearchMode::In), ("regex", SearchMode::Regex)] {
        let (cfg, warnings) = load_from_str(&format!("[search]\nmode = \"{raw}\"\n"));
        assert!(warnings.is_empty(), "{raw}: {warnings:?}");
        assert_eq!(cfg.search.mode, mode);
    }
}

#[test]
fn m12g5_editor_path_matrix_default_empty_missing_and_quoted() {
    use zr_core::config::DEFAULT_EDITOR_PATH;
    // 1) key absent -> default, no editor warning.
    let (cfg, warns) = load_from_str("[general]\ntheme = \"light\"\n");
    assert_eq!(cfg.general.editor_path, DEFAULT_EDITOR_PATH);
    assert!(
        warns.iter().all(|w| !w.contains("editor_path")),
        "{warns:?}"
    );
    // 2) empty/whitespace value -> warn + fall back to the default.
    let (cfg, warns) = load_from_str("[general]\neditor_path = \"   \"\n");
    assert_eq!(cfg.general.editor_path, DEFAULT_EDITOR_PATH);
    assert!(
        warns
            .iter()
            .any(|w| w.contains("editor_path") && w.contains("empty")),
        "{warns:?}"
    );
    // 3) nonexistent path -> warn + fall back (never a silent custom editor).
    let (cfg, warns) = load_from_str("[general]\neditor_path = \"Z:\\\\no\\\\edit.exe\"\n");
    assert_eq!(cfg.general.editor_path, DEFAULT_EDITOR_PATH);
    assert!(
        warns
            .iter()
            .any(|w| w.contains("editor_path") && w.contains("does not exist")),
        "{warns:?}"
    );
    // 4) existing file, additionally wrapped in literal quotes -> quotes
    //    stripped, value KEPT verbatim (no artificial second fallback).
    //    TOML literal string ('…') keeps the Windows backslashes intact.
    let toml = format!("[general]\neditor_path = '\"{DEFAULT_EDITOR_PATH}\"'\n");
    let (cfg, warns) = load_from_str(&toml);
    assert_eq!(cfg.general.editor_path, DEFAULT_EDITOR_PATH);
    assert!(
        warns.iter().all(|w| !w.contains("editor_path")),
        "{warns:?}"
    );
}

#[test]
fn m24b_q16_shell_pair_parse_matrix() {
    // Q16: cmd.executable/arguments parse, round-trip through the in-place
    // editor, and an EMPTY exe is a loud parse fallback (WARN) while a wrong
    // NON-EMPTY one is kept verbatim (「选错不智能兜底」at the config layer).
    let (c, w) = load_from_str(
        "[cmd]\nexecutable = 'C:\\tools\\pwsh.exe'\narguments = '-NoProfile -Command'\n",
    );
    assert_eq!(c.cmd.executable, "C:\\tools\\pwsh.exe");
    assert_eq!(c.cmd.arguments, "-NoProfile -Command");
    assert!(w.iter().all(|x| !x.contains("cmd.executable")), "{w:?}");
    // Empty exe = not runnable => default pair + WARN (parse contract).
    let (c, w) = load_from_str("[cmd]\nexecutable = \"\"\n");
    assert_eq!(c.cmd.executable, zr_core::config::DEFAULT_SHELL_EXE);
    assert!(
        w.iter().any(|x| x.contains("cmd.executable")),
        "empty exe must warn: {w:?}"
    );
    // Factory defaults: the historical cmd.exe /c pair. (M24c: show_icons is a
    // retired key — its parse matrix moved to `m24c_retired_keys_matrix`.)
    let d = Config::default();
    assert_eq!(d.cmd.executable, "cmd.exe");
    assert_eq!(d.cmd.arguments, "/c");
    // In-place edit round-trip: the two new keys survive set_key_in_text and
    // comments elsewhere stay put (in-place editing contract).
    let src = "# keep me\n[cmd]\nexecutable = \"cmd.exe\"\narguments = \"/c\"\n";
    let mut text = src.to_string();
    text = zr_core::config::set_key_in_text(&text, "cmd", "executable", "pwsh.exe");
    text = zr_core::config::set_key_in_text(&text, "cmd", "arguments", "-Command");
    assert!(text.contains("# keep me"));
    assert!(text.contains("executable = \"pwsh.exe\""));
    assert!(text.contains("arguments = \"-Command\""));
    let (c, _w) = load_from_str(&text);
    assert_eq!(c.cmd.executable, "pwsh.exe");
    assert_eq!(c.cmd.arguments, "-Command");
}

/// M24c/C3: `ui.show_icons` retired — the typed field is gone and every
/// residue form (bool/junk) only produces the unknown-key WARN while feeding
/// the settings cleanup hint (`UiConfig::retired_keys`).
#[test]
fn m24c_retired_keys_matrix() {
    for raw in ["false", "true", "\"yes\""] {
        let (c, w) = load_from_str(&format!("[ui]\nshow_icons = {raw}\n"));
        assert_eq!(c.ui.retired_keys, vec!["show_icons"]);
        assert!(
            w.iter()
                .any(|x| x.contains("unknown key `ui.show_icons` ignored")),
            "{w:?}"
        );
        // The key never leaks into typed state.
        assert!(c.ui.font_size == 18 && c.ui.scrollbar);
    }
}

/// M24b-append E1: a pasted absolute Windows path (SINGLE backslashes,
/// quote-safe) must land in the config file with correct TOML escaping and
/// round-trip byte-identically — the writer owns escaping, the editor text
/// stays raw (task-book 「反斜杠原样存，TOML 双引号转义由写层负责」).
#[test]
fn m24be1_pasted_backslash_path_escapes_roundtrip() {
    let src = "# 用户注释\r\n[general]\r\neditor_path = \"notepad.exe\"\r\n\r\n[cmd]\r\nworking_dir = \"\"\r\n";
    // What a clipboard paste hands the EDIT control: single backslashes
    // (a REAL file — the parse layer only WARNs on missing editor paths,
    // which would drown the escape-level assertions below).
    let pasted = "C:\\Windows\\System32\\notepad.exe";
    let text = zr_core::config::set_key_in_text(src, "general", "editor_path", pasted);
    // On disk every backslash is DOUBLED inside the quoted scalar…
    assert!(
        text.contains("editor_path = \"C:\\\\Windows\\\\System32\\\\notepad.exe\""),
        "{text}"
    );
    // …and the raw single-backslash form is NEVER left bare.
    assert!(
        !text.contains("\"C:\\Windows\\"),
        "raw backslash leaked into the file: {text}"
    );
    // Round-trip: reparse returns the value byte-identically, zero warnings.
    let (cfg, warnings) = load_from_str(&text.replace("\r\n", "\n"));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(cfg.general.editor_path, pasted);
    // Embedded quotes escape too (a path may legitimately contain none, but
    // the writer must not produce a broken scalar). Verified at the FILE
    // text level; the exotic value itself cannot survive the parse layer's
    // existence check, so no round-trip assert here.
    let quoted = "C:\\x\\we\"ird.exe";
    let text2 = zr_core::config::set_key_in_text(&text, "general", "editor_path", quoted);
    assert!(
        text2.contains("editor_path = \"C:\\\\x\\\\we\\\"ird.exe\""),
        "{text2}"
    );
    // The file stays valid TOML: the only warning allowed is the existence
    // notice — a broken escape would surface as a syntax/wrong-shape warning.
    let (_cfg, warnings) = load_from_str(&text2.replace("\r\n", "\n"));
    assert!(
        warnings.iter().all(|w| w.contains("does not exist")),
        "{warnings:?}"
    );
    // Comment + untouched sections survive every rewrite above.
    assert!(text2.contains("# 用户注释"));
    assert!(text2.contains("working_dir = \"\""));
    // working_dir takes the same shape (same-form clause of the append order).
    // Reuse the editor-fixed text so the only load warning source is gone.
    let text =
        zr_core::config::set_key_in_text(&text, "cmd", "working_dir", "C:\\Windows\\System32");
    let (cfg, warnings) = load_from_str(&text.replace("\r\n", "\n"));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(cfg.cmd.working_dir, "C:\\Windows\\System32");
}
