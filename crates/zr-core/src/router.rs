//! Input routing function (plan §3).
//!
//! Order: empty -> `>` command -> existing path -> calculation -> web
//! (M30 strict whitelist, 宁可漏判不可误判) -> search.
//! `route_with` takes a [`RouteEnv`] so tests can inject environment variables
//! and filesystem existence without touching the real machine.

use std::path::{Path, PathBuf};

use crate::expr;
use crate::url::{self, WebTarget};

/// Result of routing one input string.
#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    /// Empty / whitespace-only input.
    Empty,
    /// `>` prefix with a non-empty script; may contain newlines.
    Command { script: String },
    /// Only `>` (or `>` followed by whitespace).
    CommandHint,
    /// An existing file or directory.
    OpenPath { path: PathBuf, display: String },
    /// A strict arithmetic expression.
    Calc { expr: String, value: f64 },
    /// M30: a recognised web target (scheme/IPv4/domain → `Site`, email →
    /// `Mail`). `url` is the full open target, `display` the row title.
    Web { url: String, display: String },
    /// Default: application + Everything file search.
    Search { query: String },
}

/// Environment needed by the pure routing logic.
pub trait RouteEnv {
    /// Reads an environment variable; `None` when unset.
    fn env_var(&self, name: &str) -> Option<String>;
    /// Returns `true` iff `path` exists (file or directory).
    fn path_exists(&self, path: &Path) -> bool;
}

/// Real process environment + filesystem.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemEnv;

impl RouteEnv for SystemEnv {
    fn env_var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn path_exists(&self, path: &Path) -> bool {
        std::fs::metadata(path).is_ok()
    }
}

/// Routes `input` using the real environment.
pub fn route(input: &str) -> Route {
    route_with(input, &SystemEnv)
}

/// Routes `input` using `env`.
pub fn route_with(input: &str, env: &dyn RouteEnv) -> Route {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Route::Empty;
    }

    // 2. `>` command prefix (highest priority).
    if let Some(rest) = trimmed.strip_prefix('>') {
        let script = rest.trim_start();
        if script.is_empty() {
            return Route::CommandHint;
        }
        return Route::Command {
            script: script.to_string(),
        };
    }

    // 3. Existing path (after quote stripping, `~` and `%VAR%` expansion).
    if let Some(open) = try_open_path(trimmed, env) {
        return open;
    }

    // 4. Strict arithmetic expression (BEFORE the web classifier: every
    // shape the classifier accepts either contains letters/`@` (never
    // evaluable) or is a dotted quad (never evaluable) — see m30 tests).
    if let Ok(value) = expr::try_evaluate(trimmed) {
        return Route::Calc {
            expr: trimmed.to_string(),
            value,
        };
    }

    // 4b. M30 web target: strict scheme / IPv4 / whitelisted-domain / email
    // shapes only. A miss costs nothing (falls through to search, exactly
    // like before this feature existed).
    if let Some(target) = url::classify(trimmed) {
        return match target {
            WebTarget::Site { url, display } | WebTarget::Mail { url, display } => {
                Route::Web { url, display }
            }
        };
    }

    // 5. Default search.
    Route::Search {
        query: trimmed.to_string(),
    }
}

fn try_open_path(trimmed: &str, env: &dyn RouteEnv) -> Option<Route> {
    let unquoted = strip_paired_quotes(trimmed);
    let with_env = expand_env_vars(unquoted, env);
    let expanded = expand_tilde(&with_env, env);
    if !looks_like_path(&expanded) {
        return None;
    }
    let path = PathBuf::from(&expanded);
    if env.path_exists(&path) {
        return Some(Route::OpenPath {
            path,
            display: expanded,
        });
    }
    None
}

/// Removes one matching pair of surrounding ASCII quotes (`"..."` or `'...'`).
/// Unpaired or mismatched quotes are left untouched.
pub fn strip_paired_quotes(s: &str) -> &str {
    let bytes = s.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        // Quotes are ASCII, so slicing off the first/last byte is char-safe.
        &s[1..s.len() - 1]
    } else {
        s
    }
}

/// Expands `%NAME%` environment variable references. Unknown variables (and
/// names containing characters other than ASCII alnum / `_`) are kept as-is;
/// an unterminated `%` is kept literally.
pub fn expand_env_vars(input: &str, env: &dyn RouteEnv) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let name = &after[..end];
            let valid_name =
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if valid_name && let Some(value) = env.env_var(name) {
                out.push_str(&value);
            } else {
                out.push('%');
                out.push_str(name);
                out.push('%');
            }
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
        }
    }
    out.push_str(rest);
    out
}

/// Expands a leading `~`, `~\` or `~/` to `%USERPROFILE%`. Other inputs
/// (including `~foo`) are returned unchanged.
pub fn expand_tilde(input: &str, env: &dyn RouteEnv) -> String {
    let is_tilde = input == "~" || input.starts_with("~\\") || input.starts_with("~/");
    if !is_tilde {
        return input.to_string();
    }
    let Some(home) = env.env_var("USERPROFILE").filter(|h| !h.is_empty()) else {
        return input.to_string();
    };
    if input == "~" {
        return home;
    }
    let rest = &input[2..];
    let mut out = home;
    if !out.ends_with('\\') && !out.ends_with('/') {
        out.push('\\');
    }
    out.push_str(rest);
    out
}

/// Path-like heuristic from plan §3 rule 3: contains `\` or `/`, starts with
/// `~`, or looks like a drive letter (`X:`).
pub fn looks_like_path(s: &str) -> bool {
    if s.contains('\\') || s.contains('/') || s.starts_with('~') {
        return true;
    }
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    struct MockEnv {
        vars: HashMap<String, String>,
        existing: HashSet<String>,
    }

    impl RouteEnv for MockEnv {
        fn env_var(&self, name: &str) -> Option<String> {
            self.vars.get(name).cloned()
        }
        fn path_exists(&self, path: &Path) -> bool {
            self.existing.contains(&path.to_string_lossy().into_owned())
        }
    }

    fn env() -> MockEnv {
        MockEnv {
            vars: HashMap::from([("USERPROFILE".to_string(), r"C:\Users\tester".to_string())]),
            existing: HashSet::from([
                r"C:\Windows".to_string(),
                r"C:\Program Files".to_string(),
                r"C:\a+b".to_string(),
                r"C:\Users\tester\Desktop".to_string(),
                r"C:\Users\tester".to_string(),
                r"\\server\share\doc.txt".to_string(),
            ]),
        }
    }

    #[test]
    fn empty_and_whitespace_are_empty() {
        let e = env();
        assert_eq!(route_with("", &e), Route::Empty);
        assert_eq!(route_with("   ", &e), Route::Empty);
        assert_eq!(route_with("\t\n", &e), Route::Empty);
    }

    #[test]
    fn command_prefix_wins_over_everything() {
        let e = env();
        assert_eq!(
            route_with(">ipconfig /all", &e),
            Route::Command {
                script: "ipconfig /all".to_string()
            }
        );
        // `>` path-like script is still a command.
        assert_eq!(
            route_with(r">C:\Windows", &e),
            Route::Command {
                script: r"C:\Windows".to_string()
            }
        );
        // `>` arithmetic script is still a command.
        assert_eq!(
            route_with(">1+1", &e),
            Route::Command {
                script: "1+1".to_string()
            }
        );
        // Multi-line script keeps internal newlines.
        assert_eq!(
            route_with(">echo a\necho b", &e),
            Route::Command {
                script: "echo a\necho b".to_string()
            }
        );
        assert_eq!(route_with(">", &e), Route::CommandHint);
        assert_eq!(route_with(">   ", &e), Route::CommandHint);
        assert_eq!(route_with(">\n  ", &e), Route::CommandHint);
    }

    #[test]
    fn existing_paths_route_to_open_path() {
        let e = env();
        match route_with(r"C:\Windows", &e) {
            Route::OpenPath { path, display } => {
                assert_eq!(path, PathBuf::from(r"C:\Windows"));
                assert_eq!(display, r"C:\Windows");
            }
            other => panic!("expected OpenPath, got {other:?}"),
        }
        // Quoted path with a space.
        assert!(matches!(
            route_with(r#""C:\Program Files""#, &e),
            Route::OpenPath { .. }
        ));
        // Env var expansion.
        match route_with(r"%USERPROFILE%\Desktop", &e) {
            Route::OpenPath { path, display } => {
                assert_eq!(path, PathBuf::from(r"C:\Users\tester\Desktop"));
                assert_eq!(display, r"C:\Users\tester\Desktop");
            }
            other => panic!("expected OpenPath, got {other:?}"),
        }
        // Path with operators wins over calculation.
        assert!(matches!(route_with(r"C:\a+b", &e), Route::OpenPath { .. }));
    }

    #[test]
    fn missing_path_falls_through() {
        let e = env();
        assert_eq!(
            route_with(r"C:\does-not-exist\a", &e),
            Route::Search {
                query: r"C:\does-not-exist\a".to_string()
            }
        );
    }

    #[test]
    fn calculation_routes() {
        let e = env();
        assert_eq!(
            route_with("2+3*4", &e),
            Route::Calc {
                expr: "2+3*4".to_string(),
                value: 14.0
            }
        );
        assert_eq!(
            route_with("(1+2)**3", &e),
            Route::Calc {
                expr: "(1+2)**3".to_string(),
                value: 27.0
            }
        );
        // No operator -> search.
        assert_eq!(
            route_with("2024", &e),
            Route::Search {
                query: "2024".to_string()
            }
        );
        // Invalid expression -> search.
        assert_eq!(
            route_with("1+", &e),
            Route::Search {
                query: "1+".to_string()
            }
        );
        // Division by zero -> not a calculation -> search.
        assert_eq!(
            route_with("1/0", &e),
            Route::Search {
                query: "1/0".to_string()
            }
        );
    }

    #[test]
    fn mixed_text_routes_to_search() {
        let e = env();
        assert_eq!(
            route_with("计算器", &e),
            Route::Search {
                query: "计算器".to_string()
            }
        );
    }

    #[test]
    fn unpaired_quotes_are_not_stripped() {
        assert_eq!(strip_paired_quotes(r#""C:\x"#), r#""C:\x"#);
        assert_eq!(strip_paired_quotes(r#"C:\x""#), r#"C:\x""#);
        assert_eq!(strip_paired_quotes(r#""C:\x"'"#), r#""C:\x"'"#);
        assert_eq!(strip_paired_quotes("\""), "\"");
        assert_eq!(strip_paired_quotes(r#""C:\x""#), r"C:\x");
        let e = env();
        // Unpaired quote: heuristic still sees `\`, but path doesn't exist.
        assert!(matches!(
            route_with(r#""C:\Windows"#, &e),
            Route::Search { .. }
        ));
    }

    #[test]
    fn tilde_expansion_only_for_tilde_prefix() {
        let e = env();
        assert_eq!(expand_tilde("~", &e), r"C:\Users\tester");
        assert_eq!(expand_tilde(r"~\Desktop", &e), r"C:\Users\tester\Desktop");
        assert_eq!(expand_tilde("~/Desktop", &e), r"C:\Users\tester\Desktop");
        assert_eq!(expand_tilde("~foo", &e), "~foo");
        assert!(matches!(
            route_with(r"~\Desktop", &e),
            Route::OpenPath { .. }
        ));
        // `~foo` is path-like (starts with ~) but not expanded -> not found -> Search.
        assert_eq!(
            route_with("~foo", &e),
            Route::Search {
                query: "~foo".to_string()
            }
        );
    }

    #[test]
    fn unknown_env_var_is_kept_literal() {
        let mut e = env();
        // Invalid variable name: `-` is not allowed in `%NAME%` expansion even
        // if a mock env provides such a key.
        e.vars.insert("A-B".to_string(), r"C:\Windows".to_string());
        assert_eq!(expand_env_vars(r"%NOPE%\x", &e), r"%NOPE%\x");
        assert_eq!(expand_env_vars(r"%A-B%\x", &e), r"%A-B%\x");
        assert_eq!(expand_env_vars(r"%A-B%", &e), r"%A-B%");
        assert_eq!(expand_env_vars("%USERPROFILE%", &e), r"C:\Users\tester");
        assert_eq!(expand_env_vars("50%", &e), "50%");
        assert_eq!(
            route_with(r"%A-B%\x", &e),
            Route::Search {
                query: r"%A-B%\x".to_string()
            }
        );
    }

    #[test]
    fn m30_web_route_sits_after_paths_and_math() {
        let e = env();
        // Scheme forms reach the web route (not path, not calc).
        assert_eq!(
            route_with("http://baidu.com", &e),
            Route::Web {
                url: "http://baidu.com".to_string(),
                display: "baidu.com".to_string()
            }
        );
        assert_eq!(
            route_with("192.168.1.1:8080/x", &e),
            Route::Web {
                url: "https://192.168.1.1:8080/x".to_string(),
                display: "192.168.1.1:8080/x".to_string()
            }
        );
        assert_eq!(
            route_with("mailto:a@b.com", &e),
            Route::Web {
                url: "mailto:a@b.com".to_string(),
                display: "a@b.com".to_string()
            }
        );
        // Existing paths keep priority over every web shape.
        e_existing_file_with_whitelisted_tld();
        // Math stays ahead of the classifier.
        assert!(matches!(route_with("1.2+3", &e), Route::Calc { .. }));
        // `>` command still outranks the web route.
        assert!(matches!(
            route_with(">baidu.com", &e),
            Route::Command { .. }
        ));
        // Task-book anti-swallow list stays a search.
        assert!(matches!(route_with("1.2", &e), Route::Search { .. }));
        assert!(matches!(route_with("1.2.3", &e), Route::Search { .. }));
        assert!(matches!(route_with("999.1.1.1", &e), Route::Search { .. }));
        assert!(matches!(route_with("jsq", &e), Route::Search { .. }));
        assert!(matches!(route_with("readme.txt", &e), Route::Search { .. }));
    }

    fn e_existing_file_with_whitelisted_tld() {
        // A real file literally named like a domain wins as OpenPath: the
        // path stage runs before the web classifier and the display keeps
        // the raw path form.
        let mut e = env();
        e.existing.insert(r"C:\tools\baidu.com".to_string());
        assert!(matches!(
            route_with(r"C:\tools\baidu.com", &e),
            Route::OpenPath { .. }
        ));
    }

    #[test]
    fn drive_letter_and_unc_are_path_like() {
        assert!(looks_like_path("Z:"));
        assert!(looks_like_path("z:"));
        assert!(looks_like_path("A:"));
        assert!(looks_like_path(r"\\server\share"));
        assert!(looks_like_path("a/b"));
        assert!(!looks_like_path("abc"));
        assert!(!looks_like_path("1+1"));
    }
}
