//! Integration tests for the routing matrix (plan §3 table + acceptance 1
//! extras: case, full-width space, surrounding whitespace, unpaired quotes,
//! `~` expansion, UNC, real filesystem via `route`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use zr_core::router::{Route, RouteEnv, route, route_with};

struct MockEnv {
    vars: HashMap<String, String>,
    existing: HashSet<String>,
}

impl MockEnv {
    fn new() -> Self {
        let paths = [
            r"C:\Windows",
            r"C:\Program Files",
            r"C:\a+b",
            r"C:\Users\tester",
            r"C:\Users\tester\Desktop",
            r"\\server\share\doc.txt",
        ];
        let existing = paths.iter().map(|p| normalize(p)).collect::<HashSet<_>>();
        Self {
            vars: HashMap::from([
                ("USERPROFILE".to_string(), r"C:\Users\tester".to_string()),
                ("PROGRAMFILES".to_string(), r"C:\Program Files".to_string()),
            ]),
            existing,
        }
    }
}

fn normalize(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

impl RouteEnv for MockEnv {
    fn env_var(&self, name: &str) -> Option<String> {
        self.vars.get(name).cloned()
    }

    fn path_exists(&self, path: &Path) -> bool {
        self.existing.contains(&normalize(&path.to_string_lossy()))
    }
}

fn search(q: &str) -> Route {
    Route::Search {
        query: q.to_string(),
    }
}

fn cmd(script: &str) -> Route {
    Route::Command {
        script: script.to_string(),
    }
}

fn calc(expr: &str, value: f64) -> Route {
    Route::Calc {
        expr: expr.to_string(),
        value,
    }
}

// --- §3 matrix, one assertion group per row -------------------------------

#[test]
fn matrix_row_empty_and_whitespace() {
    let env = MockEnv::new();
    assert_eq!(route_with("", &env), Route::Empty);
    assert_eq!(route_with("   ", &env), Route::Empty);
}

#[test]
fn matrix_row_command_ipconfig() {
    let env = MockEnv::new();
    assert_eq!(route_with(">ipconfig /all", &env), cmd("ipconfig /all"));
}

#[test]
fn matrix_row_command_multiline() {
    let env = MockEnv::new();
    assert_eq!(route_with(">echo a\necho b", &env), cmd("echo a\necho b"));
}

#[test]
fn matrix_row_command_hint() {
    let env = MockEnv::new();
    assert_eq!(route_with(">", &env), Route::CommandHint);
    assert_eq!(route_with(">   ", &env), Route::CommandHint);
}

#[test]
fn matrix_row_existing_directory() {
    let env = MockEnv::new();
    match route_with(r"C:\Windows", &env) {
        Route::OpenPath { path, display } => {
            assert_eq!(path, PathBuf::from(r"C:\Windows"));
            assert_eq!(display, r"C:\Windows");
        }
        other => panic!("expected OpenPath, got {other:?}"),
    }
}

#[test]
fn matrix_row_quoted_path_with_space() {
    let env = MockEnv::new();
    match route_with(r#""C:\Program Files""#, &env) {
        Route::OpenPath { path, display } => {
            assert_eq!(path, PathBuf::from(r"C:\Program Files"));
            assert_eq!(display, r"C:\Program Files");
        }
        other => panic!("expected OpenPath, got {other:?}"),
    }
}

#[test]
fn matrix_row_env_var_expansion() {
    let env = MockEnv::new();
    match route_with(r"%USERPROFILE%\Desktop", &env) {
        Route::OpenPath { path, display } => {
            assert_eq!(path, PathBuf::from(r"C:\Users\tester\Desktop"));
            assert_eq!(display, r"C:\Users\tester\Desktop");
        }
        other => panic!("expected OpenPath, got {other:?}"),
    }
}

#[test]
fn matrix_row_path_with_operator_beats_calc() {
    let env = MockEnv::new();
    match route_with(r"C:\a+b", &env) {
        Route::OpenPath { path, .. } => assert_eq!(path, PathBuf::from(r"C:\a+b")),
        other => panic!("expected OpenPath, got {other:?}"),
    }
}

#[test]
fn matrix_row_missing_path_falls_to_search() {
    let env = MockEnv::new();
    assert_eq!(
        route_with(r"C:\does-not-exist\a", &env),
        search(r"C:\does-not-exist\a")
    );
}

#[test]
fn matrix_row_arithmetic_expressions() {
    let env = MockEnv::new();
    assert_eq!(route_with("2+3*4", &env), calc("2+3*4", 14.0));
    assert_eq!(route_with("(1+2)**3", &env), calc("(1+2)**3", 27.0));
    assert_eq!(route_with("-2.5 / 2", &env), calc("-2.5 / 2", -1.25));
}

#[test]
fn matrix_row_plain_number_is_search() {
    let env = MockEnv::new();
    assert_eq!(route_with("2024", &env), search("2024"));
}

#[test]
fn matrix_row_calc_beats_file_search() {
    // Routing never consults Everything: even when a file logically named
    // "1+1" is indexed, the input is not path-like and has no existing
    // absolute path, so calculation wins before search is considered.
    let env = MockEnv::new();
    assert_eq!(route_with("1+1", &env), calc("1+1", 2.0));
}

#[test]
fn matrix_row_chinese_text_is_search() {
    let env = MockEnv::new();
    assert_eq!(route_with("计算器", &env), search("计算器"));
}

#[test]
fn matrix_row_command_notepad() {
    let env = MockEnv::new();
    assert_eq!(route_with(">notepad", &env), cmd("notepad"));
}

// --- Acceptance 1 extras ---------------------------------------------------

#[test]
fn case_variants() {
    let env = MockEnv::new();
    // Command keyword is case-sensitive, script keeps its original case.
    assert_eq!(route_with(">NOTEPAD", &env), cmd("NOTEPAD"));
    // Path existence is case-insensitive (drive letter and path segments);
    // the displayed/passed path keeps the user's original case.
    for input in [r"c:\WINDOWS", r"C:\windows", r"c:\windows", r"C:\Windows"] {
        match route_with(input, &env) {
            Route::OpenPath { path, display } => {
                assert_eq!(path, PathBuf::from(input));
                assert_eq!(display, input);
            }
            other => panic!("expected OpenPath for {input}, got {other:?}"),
        }
    }
    // Lowercase drive letters are path-like for any letter.
    assert!(zr_core::router::looks_like_path("z:"));
    assert!(zr_core::router::looks_like_path("Z:"));
}

#[test]
fn surrounding_whitespace_and_fullwidth_space() {
    let env = MockEnv::new();
    // Leading/trailing ASCII whitespace is trimmed before classification.
    assert_eq!(route_with("  2+3*4  ", &env), calc("2+3*4", 14.0));
    assert_eq!(route_with("  >ipconfig /all  ", &env), cmd("ipconfig /all"));
    match route_with("  C:\\Windows  ", &env) {
        Route::OpenPath { path, .. } => assert_eq!(path, PathBuf::from(r"C:\Windows")),
        other => panic!("expected OpenPath, got {other:?}"),
    }
    // U+3000 ideographic space is Unicode whitespace and is trimmed too.
    assert_eq!(route_with("\u{3000}", &env), Route::Empty);
    assert_eq!(route_with("\u{3000}\u{3000}\t ", &env), Route::Empty);
    assert_eq!(route_with("\u{3000}2+3*4", &env), calc("2+3*4", 14.0));
    assert_eq!(route_with("2+3*4\u{3000}", &env), calc("2+3*4", 14.0));
    assert_eq!(route_with("\u{3000}>ipconfig", &env), cmd("ipconfig"));
    // Trim after `>` also removes an ideographic space.
    assert_eq!(route_with(">\u{3000}ipconfig", &env), cmd("ipconfig"));
    assert_eq!(route_with(">\u{3000} ", &env), Route::CommandHint);
}

#[test]
fn unpaired_or_mismatched_quotes_are_not_stripped() {
    let env = MockEnv::new();
    // Leading quote only, trailing quote only, mismatched pairs, lone quote.
    assert_eq!(route_with(r#""C:\Windows"#, &env), search(r#""C:\Windows"#));
    assert_eq!(route_with(r#"C:\Windows""#, &env), search(r#"C:\Windows""#));
    assert_eq!(
        route_with(r#"'C:\Windows""#, &env),
        search(r#"'C:\Windows""#)
    );
    assert_eq!(
        route_with(r#""C:\Program Files'"#, &env),
        search(r#""C:\Program Files'"#)
    );
    assert_eq!(route_with(r#"""#, &env), search(r#"""#));
    assert_eq!(route_with("'", &env), search("'"));
    // Positive controls: matched pairs are stripped.
    assert!(matches!(
        route_with(r"'C:\Windows'", &env),
        Route::OpenPath { .. }
    ));
    assert!(matches!(
        route_with(r#"  "C:\Program Files"  "#, &env),
        Route::OpenPath { .. }
    ));
}

#[test]
fn tilde_expansion_and_non_expansion() {
    let env = MockEnv::new();
    match route_with("~", &env) {
        Route::OpenPath { path, display } => {
            assert_eq!(path, PathBuf::from(r"C:\Users\tester"));
            assert_eq!(display, r"C:\Users\tester");
        }
        other => panic!("expected OpenPath, got {other:?}"),
    }
    match route_with(r"~\Desktop", &env) {
        Route::OpenPath { path, .. } => assert_eq!(path, PathBuf::from(r"C:\Users\tester\Desktop")),
        other => panic!("expected OpenPath, got {other:?}"),
    }
    match route_with("~/Desktop", &env) {
        Route::OpenPath { path, .. } => assert_eq!(path, PathBuf::from(r"C:\Users\tester\Desktop")),
        other => panic!("expected OpenPath, got {other:?}"),
    }
    // `~foo` is path-like (starts with `~`) but is not expanded and does not
    // exist -> falls through to search.
    assert_eq!(route_with("~foo", &env), search("~foo"));
}

#[test]
fn unc_paths() {
    let env = MockEnv::new();
    match route_with(r"\\server\share\doc.txt", &env) {
        Route::OpenPath { path, .. } => {
            assert_eq!(path, PathBuf::from(r"\\server\share\doc.txt"))
        }
        other => panic!("expected OpenPath, got {other:?}"),
    }
    assert_eq!(
        route_with(r"\\server\share\missing.txt", &env),
        search(r"\\server\share\missing.txt")
    );
}

#[test]
fn env_var_edge_cases() {
    let env = MockEnv::new();
    // Unknown variable stays literal -> path does not exist -> search.
    assert_eq!(route_with(r"%NOPE%\x", &env), search(r"%NOPE%\x"));
    // Invalid variable name (`-` not allowed): kept literal even when a mock
    // env provides that key, then routed as a non-existent path -> search.
    let mut bad_name_env = MockEnv::new();
    bad_name_env
        .vars
        .insert("A-B".to_string(), r"C:\Windows".to_string());
    assert_eq!(route_with(r"%A-B%\x", &bad_name_env), search(r"%A-B%\x"));
    assert_eq!(route_with(r"%A-B%", &bad_name_env), search(r"%A-B%"));
    // Expansion can produce a path-like result without the original having
    // any separator.
    match route_with("%PROGRAMFILES%", &env) {
        Route::OpenPath { path, .. } => assert_eq!(path, PathBuf::from(r"C:\Program Files")),
        other => panic!("expected OpenPath, got {other:?}"),
    }
    match route_with("%USERPROFILE%", &env) {
        Route::OpenPath { path, .. } => assert_eq!(path, PathBuf::from(r"C:\Users\tester")),
        other => panic!("expected OpenPath, got {other:?}"),
    }
}

#[test]
fn calculation_rejections_fall_to_search() {
    let env = MockEnv::new();
    assert_eq!(route_with("abc", &env), search("abc"));
    assert_eq!(route_with("1+", &env), search("1+"));
    assert_eq!(route_with("1/0", &env), search("1/0"));
    assert_eq!(route_with("1+\u{4e00}", &env), search("1+\u{4e00}"));
    assert_eq!(route_with("2^10", &env), calc("2^10", 1024.0));
    assert_eq!(route_with("2**10", &env), calc("2**10", 1024.0));
    // Drive-like input that looks like a path but doesn't exist: the `+`
    // would parse as arithmetic, but the strict calculator rejects letters.
    assert_eq!(route_with("C:a+b", &env), search("C:a+b"));
}

#[test]
fn real_system_env_routes_existing_temp_entries() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("zr-router-it-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let file = dir.join("a+b");
    std::fs::write(&file, b"x").expect("write temp file");
    let dir_str = dir.to_string_lossy().into_owned();
    let file_str = file.to_string_lossy().into_owned();

    // Directory path -> OpenPath.
    match route(&dir_str) {
        Route::OpenPath { path, display } => {
            assert_eq!(path, dir);
            assert_eq!(display, dir_str);
        }
        other => panic!("expected OpenPath for dir, got {other:?}"),
    }

    // File path containing `+` -> OpenPath (path wins over calculation).
    match route(&file_str) {
        Route::OpenPath { path, .. } => {
            assert_eq!(path, file);
            assert!(path.is_file());
        }
        other => panic!("expected OpenPath for file with '+', got {other:?}"),
    }

    // Quoted directory path -> OpenPath.
    match route(&format!("\"{dir_str}\"")) {
        Route::OpenPath { path, .. } => assert_eq!(path, dir),
        other => panic!("expected OpenPath for quoted dir, got {other:?}"),
    }

    // Missing path under the existing directory -> Search.
    let missing = format!("{dir_str}\\no-such-entry-xyz");
    assert_eq!(route(&missing), search(&missing));

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn real_temp_env_expansion_routes_existing_temp_entry() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("zr-router-temp-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let dir_name = dir.file_name().expect("dir name").to_string_lossy();
    let input = format!("%TEMP%\\{dir_name}");
    match route(&input) {
        Route::OpenPath { display, .. } => {
            assert!(
                !display.contains('%'),
                "display must be expanded: {display}"
            );
            assert!(PathBuf::from(&display).is_dir(), "expanded path must exist");
        }
        other => panic!("expected OpenPath via %TEMP%, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}
