//! Minimal embedded i18n: language selection, fallback chain and lookups
//! (requirement 7, plan §5.3).
//!
//! Locales are TOML files compiled into the binary via `include_str!`. Each
//! file has `[section]` tables of string values; a lookup key is
//! `section.name`.
//!
//! Language resolution (plan M1 acceptance 4):
//! - `general.language = "system"` (or empty) -> mapped system locale, else `en`;
//! - an explicit language name -> mapped language, else `en`;
//! - unsupported locales (`fr-FR`, `zh-TW`, ...) always resolve to `en`.
//!
//! Lookup order for a key: primary language -> `en` -> the key itself.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use toml::Value;

/// Languages compiled into this binary.
pub const SUPPORTED_LANGUAGES: [&str; 2] = ["zh-CN", "en"];

/// Ultimate fallback language.
pub const FALLBACK_LANGUAGE: &str = "en";

const ZH_CN_SRC: &str = include_str!("locales/zh-CN.toml");
const EN_SRC: &str = include_str!("locales/en.toml");

static ZH_CN_MAP: OnceLock<BTreeMap<String, String>> = OnceLock::new();
static EN_MAP: OnceLock<BTreeMap<String, String>> = OnceLock::new();

/// Flattens a two-level locale TOML (`[section]` of string keys) into
/// `section.key -> value`. Returns an error for malformed files.
pub fn flatten_locale(src: &str) -> Result<BTreeMap<String, String>, String> {
    let table: toml::Table = src.parse().map_err(|e| format!("TOML parse error: {e}"))?;
    let mut out = BTreeMap::new();
    for (section, value) in &table {
        let Value::Table(inner) = value else {
            return Err(format!("top-level key `{section}` must be a table"));
        };
        for (key, v) in inner {
            let Value::String(s) = v else {
                return Err(format!("`{section}.{key}` must be a string"));
            };
            out.insert(format!("{section}.{key}"), s.clone());
        }
    }
    Ok(out)
}

fn locale_map(lang: &str) -> Option<&'static BTreeMap<String, String>> {
    let (cell, src) = match lang {
        "zh-CN" => (&ZH_CN_MAP, ZH_CN_SRC),
        "en" => (&EN_MAP, EN_SRC),
        _ => return None,
    };
    Some(cell.get_or_init(|| {
        flatten_locale(src).unwrap_or_else(|e| panic!("invalid embedded locale {lang}: {e}"))
    }))
}

/// Sorted key list of a built-in language, or `None` if `lang` is unknown.
/// Intended for consistency checks (every language must expose the same keys).
pub fn keys_of(lang: &str) -> Option<Vec<&'static str>> {
    locale_map(lang).map(|m| m.keys().map(String::as_str).collect())
}

/// Raw lookup without fallback; `None` when the language is unknown or the
/// key is absent.
pub fn lookup_raw(lang: &str, key: &str) -> Option<&'static str> {
    locale_map(lang)?.get(key).map(String::as_str)
}

/// Maps a BCP-47-ish locale tag (`zh-CN`, `zh_Hans_CN`, `en-US`, `fr-FR`, ...)
/// to a supported language tag.
///
/// - Simplified Chinese (`zh`, `zh-CN`, `zh-Hans*`, `zh-SG`) -> `zh-CN`
/// - any English variant (`en`, `en-US`, `en-GB`, ...) -> `en`
/// - everything else, including Traditional Chinese (`zh-TW`, `zh-HK`,
///   `zh-Hant`) -> `None` (callers fall back to `en`).
pub fn map_locale(locale: &str) -> Option<&'static str> {
    let tag = locale.trim().replace('_', "-").to_ascii_lowercase();
    if tag.is_empty() {
        return None;
    }
    if tag == "zh" || tag.starts_with("zh-") {
        if tag == "zh"
            || tag == "zh-cn"
            || tag == "zh-hans"
            || tag.starts_with("zh-hans-")
            || tag == "zh-sg"
        {
            return Some("zh-CN");
        }
        return None;
    }
    if tag == "en" || tag.starts_with("en-") {
        return Some("en");
    }
    None
}

/// Resolves the effective language from the `general.language` setting and
/// the system locale tag reported by the platform layer.
///
/// `setting == "system"` (or blank) maps `system_locale`; any other setting
/// is treated as an explicit language choice. Unmappable values (both for the
/// setting and for the system locale) fall back to `en`.
pub fn resolve_language(setting: &str, system_locale: &str) -> &'static str {
    let setting = setting.trim();
    if setting.is_empty() || setting.eq_ignore_ascii_case("system") {
        map_locale(system_locale).unwrap_or(FALLBACK_LANGUAGE)
    } else {
        map_locale(setting).unwrap_or(FALLBACK_LANGUAGE)
    }
}

/// Translator bound to one resolved language with `en` as fallback.
#[derive(Debug, Clone)]
pub struct I18n {
    language: &'static str,
    primary: &'static BTreeMap<String, String>,
    fallback: &'static BTreeMap<String, String>,
}

impl I18n {
    /// Builds a translator for the `general.language` setting and the system
    /// locale tag (e.g. from `GetUserDefaultLocaleName`).
    pub fn new(setting: &str, system_locale: &str) -> Self {
        let language = resolve_language(setting, system_locale);
        let primary = locale_map(language).expect("resolved language must be embedded");
        let fallback = locale_map(FALLBACK_LANGUAGE).expect("fallback language must be embedded");
        Self {
            language,
            primary,
            fallback,
        }
    }

    /// Effective language tag (`zh-CN` or `en`).
    pub fn language(&self) -> &'static str {
        self.language
    }

    /// Looks up `key` in the primary language, then `en`, then returns `None`.
    pub fn lookup(&self, key: &str) -> Option<&'static str> {
        let primary: &'static BTreeMap<String, String> = self.primary;
        let fallback: &'static BTreeMap<String, String> = self.fallback;
        primary
            .get(key)
            .or_else(|| fallback.get(key))
            .map(String::as_str)
    }

    /// Translates `key`; missing keys fall back to `en`, then to the key
    /// itself.
    pub fn t(&self, key: &str) -> String {
        self.lookup(key).unwrap_or(key).to_string()
    }

    #[cfg(test)]
    fn from_maps(
        language: &'static str,
        primary: &'static BTreeMap<String, String>,
        fallback: &'static BTreeMap<String, String>,
    ) -> Self {
        Self {
            language,
            primary,
            fallback,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> &'static BTreeMap<String, String> {
        Box::leak(Box::new(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>(),
        ))
    }

    #[test]
    fn embedded_locales_parse_and_have_identical_key_sets() {
        let zh = keys_of("zh-CN").expect("zh-CN embedded");
        let en = keys_of("en").expect("en embedded");
        assert!(!zh.is_empty());
        assert_eq!(zh, en, "zh-CN and en must expose the same keys");
        assert!(keys_of("fr-FR").is_none());
    }

    #[test]
    fn every_embedded_value_is_non_empty() {
        for lang in SUPPORTED_LANGUAGES {
            let keys = keys_of(lang).expect("supported language");
            for key in keys {
                let value = lookup_raw(lang, key).expect("key exists");
                assert!(!value.trim().is_empty(), "empty value for {lang} {key}");
            }
        }
    }

    #[test]
    fn zh_cn_and_en_translate_the_same_key_differently() {
        let zh = I18n::new("zh-CN", "");
        let en = I18n::new("en", "");
        assert_eq!(zh.language(), "zh-CN");
        assert_eq!(en.language(), "en");
        assert_eq!(zh.t("tray.show"), "显示(&S)");
        assert_eq!(en.t("tray.show"), "Show (&S)");
        assert_ne!(zh.t("help.body"), en.t("help.body"));
    }

    #[test]
    fn m20_copy_gates_bubble_slim_and_multiline_hint() {
        let zh = I18n::new("zh-CN", "");
        let en = I18n::new("en", "");
        // stage-III/P2 终稿曾被earlier-round A4（用户红点：英文提示尾部 `…` 截断）
        // 推翻重写：新终稿整句逐字钉死——免手测的唯一保险仍是这条字面断言。
        // 改短版不再带「换行/break a line」从句（paint.rs 的 96/150 度量闸
        // m24afix_hint_command_empty_fits_96_and_150 保证不再截断）。
        let zh_hint = zh.t("hints.command_empty");
        assert_eq!(
            zh_hint, "请输入要执行的命令；多行命令请直接粘贴，或shift+Enter",
            "A4 终稿 zh 文案被改动（免手测口径：改字即红）"
        );
        let en_hint = en.t("hints.command_empty");
        assert_eq!(
            en_hint, "Type a command to run; paste or Shift+Enter for multiline",
            "A4 终稿 en 文案被改动（免手测口径：改字即红）"
        );
        // Self-proof of the original requirement inside the pinned text:
        // BOTH newline routes are named in every locale (zh 终稿为小写
        // shift+Enter，断言随字面走 to_lowercase).
        assert!(zh_hint.contains("粘贴") && zh_hint.to_lowercase().contains("shift+enter"));
        assert!(en_hint.to_lowercase().contains("paste") && en_hint.contains("Shift+Enter"));
        // Non-`>` placeholder is explicitly OUT OF SCOPE — pinned verbatim.
        assert_eq!(
            zh.t("hints.placeholder"),
            "搜索应用或文件，输入算式直接计算，> 执行命令"
        );
        assert_eq!(
            en.t("hints.placeholder"),
            "Search apps or files, type an expression to calculate, > to run a command"
        );
        // M20/P3: bubble bodies slimmed — the backslash/single-quote teaching
        // sentence lives ONLY in the log hint (config.rs `fix:` line). The
        // check-or-delete ask and the startup/runtime split must survive.
        for (lang, i18n) in [("zh-CN", &zh), ("en", &en)] {
            for key in ["tray.config_broken_text", "tray.config_reload_text"] {
                let text = i18n.t(key);
                let lower = text.to_lowercase();
                assert!(
                    !text.contains("反斜杠")
                        && !text.contains('\\')
                        && !lower.contains("backslash")
                        && !lower.contains("single-quoted")
                        && !lower.contains("单引号"),
                    "P3 {lang} {key} must stay tutorial-free: {text}"
                );
                assert!(
                    text.contains("删除") || lower.contains("delete"),
                    "P3 {lang} {key} must keep the delete ask: {text}"
                );
            }
        }
        assert!(zh.t("tray.config_broken_text").contains("默认"));
        assert!(zh.t("tray.config_reload_text").contains("未生效"));
        assert!(en.t("tray.config_broken_text").contains("defaults"));
        assert!(en.t("tray.config_reload_text").contains("not applied"));
    }

    #[test]
    fn missing_key_falls_back_to_en_then_key_itself() {
        let primary = map(&[("k.both", "中文"), ("k.zh_only", "仅中文")]);
        let fallback = map(&[("k.both", "EN-both"), ("k.en_only", "EN-only")]);
        let i18n = I18n::from_maps("zh-CN", primary, fallback);

        assert_eq!(i18n.t("k.both"), "中文");
        assert_eq!(i18n.t("k.zh_only"), "仅中文");
        // Missing in primary -> fallback language (`en`).
        assert_eq!(i18n.t("k.en_only"), "EN-only");
        // Missing everywhere -> the key itself.
        assert_eq!(i18n.t("k.missing"), "k.missing");
        assert_eq!(i18n.lookup("k.missing"), None);
        // Positive control: the fallback map really is consulted for k.en_only.
        assert!(primary.get("k.en_only").is_none());
        assert_eq!(
            fallback.get("k.en_only").map(String::as_str),
            Some("EN-only")
        );
    }

    #[test]
    fn unknown_key_in_embedded_locale_returns_key_itself() {
        let i18n = I18n::new("zh-CN", "zh-CN");
        assert_eq!(i18n.t("no.such.key"), "no.such.key");
        assert_eq!(i18n.lookup("no.such.key"), None);
    }

    #[test]
    fn resolve_language_chain() {
        // system -> system locale mapping
        assert_eq!(resolve_language("system", "zh-CN"), "zh-CN");
        assert_eq!(resolve_language("system", "zh_CN"), "zh-CN");
        assert_eq!(resolve_language("system", "zh-Hans-CN"), "zh-CN");
        assert_eq!(resolve_language("system", "en-US"), "en");
        // unsupported system locales -> en
        assert_eq!(resolve_language("system", "fr-FR"), "en");
        assert_eq!(resolve_language("system", "zh-TW"), "en");
        assert_eq!(resolve_language("system", "zh-Hant-TW"), "en");
        assert_eq!(resolve_language("system", ""), "en");
        // explicit choices
        assert_eq!(resolve_language("zh-CN", "en-US"), "zh-CN");
        assert_eq!(resolve_language("en", "zh-CN"), "en");
        assert_eq!(resolve_language("en-GB", "zh-CN"), "en");
        // explicit unsupported -> en (does not consult system locale)
        assert_eq!(resolve_language("fr-FR", "zh-CN"), "en");
        assert_eq!(resolve_language("zh-TW", "zh-CN"), "en");
        // blank setting behaves like system
        assert_eq!(resolve_language("  ", "zh-CN"), "zh-CN");
        assert_eq!(resolve_language(" SYSTEM ", "en-US"), "en");
    }

    #[test]
    fn i18n_new_uses_resolution_chain() {
        assert_eq!(I18n::new("system", "zh-CN").language(), "zh-CN");
        assert_eq!(I18n::new("system", "fr-FR").language(), "en");
        assert_eq!(I18n::new("unknown", "zh-CN").language(), "en");
        assert_eq!(I18n::new("zh-CN", "en-US").t("tray.exit"), "退出(&X)");
    }

    #[test]
    fn flatten_locale_rejects_malformed_input() {
        assert!(flatten_locale("not = [toml").is_err());
        assert!(flatten_locale("top = \"value\"").is_err());
        assert!(flatten_locale("[s]\nk = 1\n").is_err());
        let ok = flatten_locale("[s]\nk = \"v\"\n").expect("valid two-level locale");
        assert_eq!(ok.get("s.k").map(String::as_str), Some("v"));
    }
}
