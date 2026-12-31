//! Integration tests for embedded locales and the language fallback chain
//! (acceptance 4).

use zr_core::i18n::{
    FALLBACK_LANGUAGE, I18n, SUPPORTED_LANGUAGES, keys_of, lookup_raw, map_locale, resolve_language,
};

#[test]
fn zh_cn_and_en_have_identical_key_sets() {
    let zh = keys_of("zh-CN").expect("zh-CN embedded");
    let en = keys_of("en").expect("en embedded");
    assert!(!zh.is_empty());
    assert_eq!(zh, en, "key sets of zh-CN and en must be identical");
    // Sorted (BTreeMap order), so duplicate-key detection is implicit; verify
    // uniqueness explicitly as well.
    let mut sorted = zh.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), zh.len(), "keys must be unique");
    // Negative control: unsupported languages have no key list.
    assert!(keys_of("fr-FR").is_none());
    assert!(keys_of("zh-TW").is_none());
    assert!(SUPPORTED_LANGUAGES.contains(&"zh-CN"));
    assert!(SUPPORTED_LANGUAGES.contains(&"en"));
    assert_eq!(FALLBACK_LANGUAGE, "en");
}

#[test]
fn every_value_in_every_language_is_non_empty() {
    for lang in SUPPORTED_LANGUAGES {
        let keys = keys_of(lang).expect("supported language");
        assert!(keys.len() >= 30, "{lang} has only {} keys", keys.len());
        for key in keys {
            let value = lookup_raw(lang, key).unwrap_or_else(|| panic!("{lang} missing {key}"));
            assert!(!value.trim().is_empty(), "empty value for {lang} {key}");
        }
    }
    // Unknown language / unknown key lookups return None.
    assert!(lookup_raw("xx-YY", "tray.exit").is_none());
    assert!(lookup_raw("zh-CN", "no.such.key").is_none());
}

#[test]
fn required_key_families_are_present_in_both_languages() {
    let required = [
        // Tray menu (requirement 5).
        "tray.show",
        "tray.exit",
        "tray.help",
        "tray.about",
        // Result row context menu (requirement 9).
        "row.copy",
        "row.copy_path",
        "row.delete",
        // Input box context menu (requirement 8).
        "edit.cut",
        "edit.copy",
        "edit.paste",
        // Delete confirmation dialog.
        "dialog.delete_title",
        "dialog.delete_confirm",
        "dialog.confirm",
        "dialog.cancel",
        // Help / About (embedded text).
        "help.title",
        "help.body",
        "about.title",
        "about.body",
        // Hints / status messages.
        "hints.placeholder",
        "hints.no_results",
        "hints.calc_copy",
        "hints.command_run",
        "hints.command_multiline",
        "status.copied",
        "status.open_failed",
    ];
    for lang in SUPPORTED_LANGUAGES {
        let keys = keys_of(lang).expect("supported language");
        for key in required {
            assert!(
                keys.contains(&key),
                "required key `{key}` missing from {lang}"
            );
        }
    }
}

#[test]
fn zh_cn_values_are_chinese_and_en_values_are_english() {
    let zh = I18n::new("zh-CN", "");
    let en = I18n::new("en", "");
    assert_eq!(zh.language(), "zh-CN");
    assert_eq!(en.language(), "en");

    assert_eq!(zh.t("tray.exit"), "退出(&X)");
    assert_eq!(en.t("tray.exit"), "Exit (&X)");
    assert_eq!(zh.t("row.delete"), "删除");
    assert_eq!(en.t("row.delete"), "Delete");
    assert_eq!(zh.t("edit.cut"), "剪切(&T)");
    assert_eq!(en.t("edit.cut"), "Cut (&T)");
    assert_eq!(zh.t("dialog.confirm"), "确定");
    assert_eq!(en.t("dialog.confirm"), "OK");
    assert_eq!(zh.t("hints.no_results"), "无匹配结果");
    assert_eq!(en.t("hints.no_results"), "No matching results");

    // Key-by-key: no two distinct language values accidentally equal for
    // these representative UI entries.
    for key in [
        "tray.show",
        "tray.exit",
        "tray.help",
        "tray.about",
        "row.copy",
        "row.copy_path",
        "row.delete",
        "edit.cut",
        "edit.copy",
        "edit.paste",
        "dialog.confirm",
        "dialog.cancel",
        "hints.no_results",
        "status.open_failed",
    ] {
        assert_ne!(
            zh.t(key),
            en.t(key),
            "zh-CN and en values identical for {key}"
        );
    }

    // Multi-line embedded bodies are real multi-line texts.
    for key in ["help.body", "about.body"] {
        assert!(zh.t(key).contains('\n'), "zh-CN {key} should be multiline");
        assert!(en.t(key).contains('\n'), "en {key} should be multiline");
        assert!(zh.t(key).chars().count() > 20);
        assert!(en.t(key).chars().count() > 20);
    }
}

#[test]
fn map_locale_tags() {
    assert_eq!(map_locale("zh-CN"), Some("zh-CN"));
    assert_eq!(map_locale("zh_CN"), Some("zh-CN"));
    assert_eq!(map_locale("zh-Hans-CN"), Some("zh-CN"));
    assert_eq!(map_locale("zh-SG"), Some("zh-CN"));
    assert_eq!(map_locale("en"), Some("en"));
    assert_eq!(map_locale("en-US"), Some("en"));
    assert_eq!(map_locale("EN-gb"), Some("en"));
    // Traditional Chinese and other languages are not mapped.
    assert_eq!(map_locale("zh-TW"), None);
    assert_eq!(map_locale("zh-HK"), None);
    assert_eq!(map_locale("zh-Hant"), None);
    assert_eq!(map_locale("fr-FR"), None);
    assert_eq!(map_locale("ja-JP"), None);
    assert_eq!(map_locale(""), None);
    assert_eq!(map_locale("   "), None);
}

#[test]
fn resolve_chain_system_and_explicit() {
    // system -> map(system locale) else en.
    assert_eq!(resolve_language("system", "zh-CN"), "zh-CN");
    assert_eq!(resolve_language("system", "zh_CN"), "zh-CN");
    assert_eq!(resolve_language("system", "zh-Hans-CN"), "zh-CN");
    assert_eq!(resolve_language("system", "en-US"), "en");
    assert_eq!(resolve_language("system", "fr-FR"), "en");
    assert_eq!(resolve_language("system", "zh-TW"), "en");
    assert_eq!(resolve_language("system", "zh-Hant-TW"), "en");
    assert_eq!(resolve_language("system", ""), "en");
    // Explicit supported setting wins over the system locale.
    assert_eq!(resolve_language("zh-CN", "en-US"), "zh-CN");
    assert_eq!(resolve_language("en", "zh-CN"), "en");
    // Explicit unsupported setting -> en (acceptance 4: 未知语言 -> en).
    assert_eq!(resolve_language("fr-FR", "zh-CN"), "en");
    assert_eq!(resolve_language("nl-NL", "zh-CN"), "en");
    assert_eq!(resolve_language("zh-TW", "zh-CN"), "en");
}

#[test]
fn i18n_new_follows_the_resolution_chain() {
    assert_eq!(I18n::new("system", "zh-CN").language(), "zh-CN");
    assert_eq!(I18n::new("system", "zh-TW").language(), "en");
    assert_eq!(I18n::new("system", "fr-FR").language(), "en");
    assert_eq!(I18n::new("unknown", "zh-CN").language(), "en");
    assert_eq!(I18n::new("zh-CN", "fr-FR").language(), "zh-CN");
    assert_eq!(I18n::new("en", "zh-CN").language(), "en");

    // Translated text follows the resolved language.
    assert_eq!(
        I18n::new("system", "zh-CN").t("hints.calc_copy"),
        "Enter 复制结果"
    );
    assert_eq!(
        I18n::new("system", "fr-FR").t("hints.calc_copy"),
        "Enter to copy result"
    );
    assert_eq!(I18n::new("en", "zh-CN").t("tray.about"), "About (&A)");
}

#[test]
fn missing_key_falls_back_to_key_itself() {
    for setting in ["zh-CN", "en"] {
        let i18n = I18n::new(setting, "");
        assert_eq!(i18n.t("no.such.key"), "no.such.key");
        assert_eq!(i18n.lookup("no.such.key"), None);
    }
    // Positive control: a real key resolves and is not echoed back.
    let i18n = I18n::new("en", "");
    assert_eq!(i18n.lookup("tray.exit"), Some("Exit (&X)"));
    assert_ne!(i18n.t("tray.exit"), "tray.exit");
}

#[test]
fn m30_url_title_templates_are_verbatim_locked_with_placeholder() {
    // 追加令③：行题面必须自带动作+目标（双语 VERBATIM 锁，改字即红）；
    // `{target}` 占位符与 about.version 同一单点 replace 机制。
    let zh = I18n::new("zh-CN", "");
    let en = I18n::new("en", "");
    assert_eq!(zh.t("hints.url_open_browser"), "用浏览器打开 {target}");
    assert_eq!(zh.t("hints.url_open_mail"), "发送邮件到 {target}");
    assert_eq!(en.t("hints.url_open_browser"), "Open {target} in browser");
    assert_eq!(en.t("hints.url_open_mail"), "Send email to {target}");
    assert_eq!(
        zh.t("hints.url_open_browser")
            .replace("{target}", "baidu.com"),
        "用浏览器打开 baidu.com"
    );
    // 两语模板都必须携带占位符（漏一侧则替换空转，行面退化为裸动作词）。
    for key in ["hints.url_open_browser", "hints.url_open_mail"] {
        assert!(zh.t(key).contains("{target}"), "{key} zh loses placeholder");
        assert!(en.t(key).contains("{target}"), "{key} en loses placeholder");
        // 省略号规约照旧（行面永不含 …）。
        assert!(!zh.t(key).contains('…') && !en.t(key).contains('…'));
    }
}
