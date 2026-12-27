//! Command provider: pure logic for `>` commands (requirement 6).
//!
//! - single-line script: `cmd.exe /c <script>`
//! - multi-line script: written to `%TEMP%\ZeroLaunch\cmd-<pid>-<n>.cmd` and
//!   run as `cmd.exe /c ""<temp path>""` (Q7)
//! - `cmd.pause_on_exit` (Q11): visible consoles only; the script is routed
//!   through a temp `.cmd` wrapped with an `if errorlevel 1 … pause` block so
//!   a failing command keeps its window open and prints the exit code.
//! - working directory: `cmd.working_dir`; empty means `%USERPROFILE%`;
//!   unexpanded/invalid values fall back to `%USERPROFILE%` (Q7).
//!
//! Starting the process (`CreateProcessW`, console visibility flags) belongs
//! to `zr-win`; this module only builds the plan and arguments.

use std::path::{Path, PathBuf};

use crate::router::{RouteEnv, expand_env_vars, expand_tilde};

/// M19/K2': the ONE script line separator the (permanently single-line)
/// search-box EDIT inserts for `>` scripts: U+00A0 NO-BREAK SPACE — locked
/// by the hidden single-line EDIT matrix
/// (`crates/zr-win/tests/m19_ui_cases.rs`, round-14 run: buffer round-trip
/// exact, glyph present in Tahoma AND Segoe UI, black box 1×1 = a space-like
/// gap with zero ink). Shift+Enter and Alt+Enter insert this same codepoint
/// through the same function; the ONLY split point is
/// [`temp_script_content`], so no stray control chars can ever render.
pub const SCRIPT_SEPARATOR: char = '\u{00A0}';

/// `true` when `script` contains a line break (`\n` / `\r`) or the M19/K2'
/// script separator (which IS a line break for routing purposes).
pub fn is_multiline(script: &str) -> bool {
    script.contains('\n') || script.contains('\r') || script.contains(SCRIPT_SEPARATOR)
}

/// Errors that prevent building an execution plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CmdError {
    /// Script is empty or whitespace-only.
    EmptyScript,
    /// Script spans multiple lines but `cmd.allow_multiline` is `false`.
    MultilineDisabled,
    /// Multi-line plan handed to [`build_args`] without a temp script path.
    MissingTempScript,
    /// Neither `cmd.working_dir` nor `USERPROFILE` could be resolved.
    MissingWorkingDir,
}

/// Fully resolved execution plan for one `>` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmdPlan {
    pub script: String,
    pub multiline: bool,
    pub show_console: bool,
    /// `true` when the script must be written to a temporary `.cmd` file.
    pub use_temp_script: bool,
    /// The script was wrapped with a non-zero exit pause block (Q11).
    pub pause_on_exit: bool,
    /// Resolved starting directory.
    pub working_dir: PathBuf,
    /// M24b/Q16: the configured shell (`cmd.executable`, default cmd.exe).
    /// A wrong non-empty value is passed VERBATIM — no smart correction;
    /// the spawn failure surfaces as a visible error + WARN and the config
    /// file is untouched.
    pub executable: String,
    /// M24b/Q16: prefix arguments inserted BEFORE the script/temp path
    /// (`cmd.executable` companion key `cmd.arguments`; empty = bare pass).
    pub arguments: Vec<String>,
}

const PAUSE_ON_ERROR_BLOCK: &str = concat!(
    "if errorlevel 1 (\r\n",
    "    echo Exit code: %errorlevel%\r\n",
    "    pause\r\n",
    ")\r\n"
);

/// Appends the non-zero exit pause block to a temporary batch script.
pub fn with_pause_block(script: &str) -> String {
    format!("{}{PAUSE_ON_ERROR_BLOCK}", temp_script_content(script))
}

/// Expands `cmd.working_dir`: empty means `%USERPROFILE%`; otherwise `~` and
/// `%VAR%` are expanded. Returns `None` if no usable directory can be derived
/// (e.g. `USERPROFILE` unset and the configured value had unknown variables).
pub fn resolve_working_dir(configured: &str, env: &dyn RouteEnv) -> Option<PathBuf> {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        let expanded = expand_tilde(&expand_env_vars(trimmed, env), env);
        if !expanded.is_empty() && !expanded.contains('%') {
            return Some(PathBuf::from(expanded));
        }
    }
    env.env_var("USERPROFILE")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// Builds the plan for `script`.
///
/// `show_console` and `allow_multiline` come from `config.cmd`;
/// `working_dir_config` is `config.cmd.working_dir` (empty = `%USERPROFILE%`).
#[allow(clippy::too_many_arguments)]
pub fn plan(
    script: &str,
    show_console: bool,
    allow_multiline: bool,
    pause_on_exit: bool,
    working_dir_config: &str,
    executable: &str,
    arguments: &str,
    env: &dyn RouteEnv,
) -> Result<CmdPlan, CmdError> {
    if script.trim().is_empty() {
        return Err(CmdError::EmptyScript);
    }
    let multiline = is_multiline(script);
    if multiline && !allow_multiline {
        return Err(CmdError::MultilineDisabled);
    }
    let working_dir =
        resolve_working_dir(working_dir_config, env).ok_or(CmdError::MissingWorkingDir)?;
    // A hidden console cannot be paused usefully; Q11 only applies to visible
    // command windows.
    let effective_pause = pause_on_exit && show_console;
    let use_temp_script = multiline || effective_pause;
    let stored_script = if effective_pause {
        with_pause_block(script)
    } else {
        script.to_string()
    };
    Ok(CmdPlan {
        script: stored_script,
        multiline,
        show_console,
        use_temp_script,
        pause_on_exit: effective_pause,
        working_dir,
        executable: executable.trim().to_string(),
        arguments: arguments.split_whitespace().map(str::to_string).collect(),
    })
}

/// M24b/Q16: the three settings-window presets for the shell pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellPreset {
    Cmd,
    PowerShell,
    /// 「自定义」— the user fills BOTH fields; selecting the preset writes
    /// nothing (None), which is the honest no-op, not a silent default.
    Custom,
}

/// Name-tail compatibility for the PowerShell preset (task-book wording:
/// 「兼容 powershell/pwsh 名尾自动选档」): whatever the user already typed
/// decides WHICH powershell-family exe the preset keeps, else the Windows
/// built-in is named.
pub fn preset_executable(current_exe: &str) -> &'static str {
    let stem = current_exe
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(current_exe)
        .to_ascii_lowercase();
    let stem = stem.trim_end_matches(".exe");
    if stem.ends_with("pwsh") {
        "pwsh.exe"
    } else {
        "powershell.exe"
    }
}

/// The (executable, arguments) pair a preset click writes; `None` for
/// Custom (no-op). Pure — gated and unit tested without a window.
pub fn preset_pair(preset: ShellPreset, current_exe: &str) -> Option<(String, String)> {
    match preset {
        ShellPreset::Cmd => Some(("cmd.exe".to_string(), "/c".to_string())),
        ShellPreset::PowerShell => Some((
            preset_executable(current_exe).to_string(),
            "-Command".to_string(),
        )),
        ShellPreset::Custom => None,
    }
}

/// Builds the shell arguments: `plan.arguments` prefix (factory `/c`) then
/// the payload:
/// - single-line: `[<prefix…>, <script>]`
/// - multi-line:  `[<prefix…>, "\"\"<temp path>\"\""]`
///
/// With the default `/c` prefix this is byte-identical to the pre-Q16 form.
pub fn build_args(plan: &CmdPlan, temp_script: Option<&Path>) -> Result<Vec<String>, CmdError> {
    let mut args = plan.arguments.clone();
    if !plan.use_temp_script {
        args.push(plan.script.clone());
        return Ok(args);
    }
    let path = temp_script.ok_or(CmdError::MissingTempScript)?;
    args.push(format!("\"\"{}\"\"", path.display()));
    Ok(args)
}

/// Name of the `seq`-th temporary script of process `pid`:
/// `cmd-<pid>-<seq>.cmd`.
pub fn temp_script_file_name(pid: u32, seq: u64) -> String {
    format!("cmd-{pid}-{seq}.cmd")
}

/// Full path `%TEMP%\ZeroLaunch\cmd-<pid>-<seq>.cmd` (given `temp_dir`).
pub fn temp_script_path(temp_dir: &Path, pid: u32, seq: u64) -> PathBuf {
    temp_dir
        .join("ZeroLaunch")
        .join(temp_script_file_name(pid, seq))
}

/// Content written to a temporary `.cmd` file: line endings normalised to
/// CRLF, trailing newline ensured, no BOM. M19/K2' single split point: the
/// U+00A0 script separator maps back to a line break FIRST, so every later
/// stage (pause block, OEM encode, UTF-8 fallback) sees only `\n`.
pub fn temp_script_content(script: &str) -> String {
    let normalized = script
        .replace(SCRIPT_SEPARATOR, "\n")
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut out = normalized.replace('\n', "\r\n");
    if !out.ends_with("\r\n") {
        out.push_str("\r\n");
    }
    out
}

/// Fallback for scripts that cannot be represented losslessly in the system
/// OEM code page: switches the console to UTF-8 first, then writes the script
/// as UTF-8 (no BOM).
pub fn utf8_fallback_script(script: &str) -> String {
    format!("@chcp 65001>nul\r\n{}", temp_script_content(script))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct MockEnv(HashMap<String, String>);

    impl RouteEnv for MockEnv {
        fn env_var(&self, name: &str) -> Option<String> {
            self.0.get(name).cloned()
        }
        fn path_exists(&self, _path: &Path) -> bool {
            false
        }
    }

    fn env() -> MockEnv {
        MockEnv(HashMap::from([(
            "USERPROFILE".to_string(),
            r"C:\Users\tester".to_string(),
        )]))
    }

    #[test]
    fn m24b_q16_shell_pair_passthrough_and_presets() {
        // Q16: the configured pair flows into the plan VERBATIM (no smart
        // correction) and build_args prefixes the payload with it — the
        // factory pair stays byte-identical to the pre-Q16 output.
        let p = plan("ipconfig", true, true, false, "", "cmd.exe", "/c", &env()).unwrap();
        assert_eq!(p.executable, "cmd.exe");
        assert_eq!(build_args(&p, None).unwrap(), vec!["/c", "ipconfig"]);
        // PowerShell family: prefix travels, script is appended after it.
        let p = plan(
            "gci",
            true,
            true,
            false,
            "",
            "powershell.exe",
            "-Command",
            &env(),
        )
        .unwrap();
        assert_eq!(build_args(&p, None).unwrap(), vec!["-Command", "gci"]);
        // Multiline + custom prefix: temp path lands AFTER the prefix.
        let p = plan(
            "echo a\necho b",
            false,
            true,
            false,
            "",
            "pwsh",
            "-NoProfile -File",
            &env(),
        )
        .unwrap();
        let temp = temp_script_path(Path::new(r"C:\Tmp"), 1, 1);
        let args = build_args(&p, Some(&temp)).unwrap();
        assert_eq!(args[0], "-NoProfile");
        assert_eq!(args[1], "-File");
        assert_eq!(args.len(), 3);
        assert!(args[2].contains("cmd-1-1.cmd"));
        // Bare pass: empty prefix = the script alone.
        let mut p = plan("echo hi", true, true, false, "", "any.exe", "", &env()).unwrap();
        assert!(p.arguments.is_empty());
        p.use_temp_script = false;
        assert_eq!(build_args(&p, None).unwrap(), vec!["echo hi"]);
        // Preset pairs (pure; the settings buttons write exactly these).
        assert_eq!(
            preset_pair(ShellPreset::Cmd, "powershell.exe"),
            Some(("cmd.exe".to_string(), "/c".to_string()))
        );
        assert_eq!(
            preset_pair(ShellPreset::PowerShell, "C:\\x\\pwsh.EXE"),
            Some(("pwsh.exe".to_string(), "-Command".to_string()))
        );
        assert_eq!(
            preset_pair(ShellPreset::PowerShell, "cmd.exe"),
            Some(("powershell.exe".to_string(), "-Command".to_string()))
        );
        assert_eq!(preset_pair(ShellPreset::Custom, "anything"), None);
        assert_eq!(
            preset_executable(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"),
            "powershell.exe"
        );
    }

    #[test]
    fn single_line_plan_uses_script_inline() {
        let p = plan(
            "ipconfig /all",
            true,
            true,
            false,
            "",
            "cmd.exe",
            "/c",
            &env(),
        )
        .expect("valid plan");
        assert!(!p.multiline);
        assert!(!p.use_temp_script);
        assert!(p.show_console);
        assert_eq!(p.working_dir, PathBuf::from(r"C:\Users\tester"));
        let args = build_args(&p, None).expect("single-line args need no temp file");
        assert_eq!(args, vec!["/c".to_string(), "ipconfig /all".to_string()]);
    }

    #[test]
    fn multiline_plan_requires_temp_script() {
        let p = plan(
            "echo a\necho b",
            false,
            true,
            false,
            "",
            "cmd.exe",
            "/c",
            &env(),
        )
        .expect("valid plan");
        assert!(p.multiline);
        assert!(p.use_temp_script);
        assert!(!p.show_console);
        // Missing temp path is an error for multiline plans.
        assert_eq!(build_args(&p, None), Err(CmdError::MissingTempScript));
        let temp = temp_script_path(Path::new(r"C:\Tmp"), 4321, 1);
        assert_eq!(temp, PathBuf::from(r"C:\Tmp\ZeroLaunch\cmd-4321-1.cmd"));
        let args = build_args(&p, Some(&temp)).expect("multiline args");
        let expected_path = format!("\"\"{}\"\"", r"C:\Tmp\ZeroLaunch\cmd-4321-1.cmd");
        assert_eq!(args, vec!["/c".to_string(), expected_path]);
    }

    #[test]
    fn multiline_can_be_disabled() {
        let err = plan(
            "echo a\necho b",
            true,
            false,
            false,
            "",
            "cmd.exe",
            "/c",
            &env(),
        )
        .unwrap_err();
        assert_eq!(err, CmdError::MultilineDisabled);
        // Single-line still works when multiline is disabled.
        assert!(plan("echo a", true, false, false, "", "cmd.exe", "/c", &env()).is_ok());
    }

    #[test]
    fn empty_script_is_rejected() {
        assert_eq!(
            plan("", true, true, false, "", "cmd.exe", "/c", &env()).unwrap_err(),
            CmdError::EmptyScript
        );
        assert_eq!(
            plan("   \n ", true, true, false, "", "cmd.exe", "/c", &env()).unwrap_err(),
            CmdError::EmptyScript
        );
    }

    #[test]
    fn working_dir_expands_vars_and_tilde() {
        let e = env();
        let p = plan(
            "dir",
            true,
            true,
            false,
            r"%USERPROFILE%\Desktop",
            "cmd.exe",
            "/c",
            &e,
        )
        .unwrap();
        assert_eq!(p.working_dir, PathBuf::from(r"C:\Users\tester\Desktop"));
        let p = plan("dir", true, true, false, r"~\Desktop", "cmd.exe", "/c", &e).unwrap();
        assert_eq!(p.working_dir, PathBuf::from(r"C:\Users\tester\Desktop"));
        let p = plan("dir", true, true, false, r"C:\Work", "cmd.exe", "/c", &e).unwrap();
        assert_eq!(p.working_dir, PathBuf::from(r"C:\Work"));
    }

    #[test]
    fn unknown_var_or_missing_userprofile_falls_back() {
        let e = env();
        // Unresolved %VAR% -> fall back to USERPROFILE.
        let p = plan(
            "dir",
            true,
            true,
            false,
            r"%NO_SUCH_VAR%\x",
            "cmd.exe",
            "/c",
            &e,
        )
        .unwrap();
        assert_eq!(p.working_dir, PathBuf::from(r"C:\Users\tester"));

        // No USERPROFILE and no configured dir -> error.
        let empty = MockEnv(HashMap::new());
        assert_eq!(
            plan("dir", true, true, false, "", "cmd.exe", "/c", &empty).unwrap_err(),
            CmdError::MissingWorkingDir
        );
    }

    #[test]
    fn temp_script_naming_and_content() {
        assert_eq!(temp_script_file_name(7, 3), "cmd-7-3.cmd");
        assert!(is_multiline("a\r\nb"));
        assert!(!is_multiline("a && b"));
        assert_eq!(
            temp_script_content("echo a\necho b"),
            "echo a\r\necho b\r\n"
        );
        assert_eq!(
            temp_script_content("echo a\r\necho b\r\n"),
            "echo a\r\necho b\r\n"
        );
        assert_eq!(temp_script_content("echo a"), "echo a\r\n");
    }

    #[test]
    fn pause_on_exit_only_visible_console_wraps_single_line_script() {
        let p = plan("echo hi", true, true, true, "", "cmd.exe", "/c", &env()).unwrap();
        assert!(p.pause_on_exit);
        assert!(p.use_temp_script, "single-line needs temp to pause");
        assert_eq!(p.script, with_pause_block("echo hi"));
        assert!(p.script.ends_with("pause\r\n)\r\n"));
        assert_eq!(
            with_pause_block(""),
            format!("{}{}", temp_script_content(""), PAUSE_ON_ERROR_BLOCK)
        );
        let hidden = plan("echo hi", false, true, true, "", "cmd.exe", "/c", &env()).unwrap();
        assert!(!hidden.pause_on_exit);
        assert!(!hidden.use_temp_script);
        assert_eq!(hidden.script, "echo hi");
    }

    #[test]
    fn pause_on_exit_appends_once_to_multiline_script() {
        let p = plan(
            "echo a\r\necho b",
            true,
            true,
            true,
            "",
            "cmd.exe",
            "/c",
            &env(),
        )
        .unwrap();
        assert!(p.pause_on_exit);
        assert!(p.use_temp_script);
        assert!(p.script.contains("echo a\r\necho b\r\nif errorlevel 1"));
        assert_eq!(p.script.matches("if errorlevel 1").count(), 1);
    }

    #[test]
    fn m19k2_script_separator_splits_at_the_single_point() {
        // K2' locked codepoint + SINGLE split point (temp_script_content).
        assert_eq!(SCRIPT_SEPARATOR, '\u{00A0}');
        let mixed = "echo a\u{00A0}echo b";
        assert!(
            is_multiline(mixed),
            "the separator IS a line break for routing"
        );
        assert_eq!(temp_script_content(mixed), "echo a\r\necho b\r\n");
        // Mixed legacy payloads: NBSP maps FIRST, then CRLF/CR normalise —
        // one pass, no double conversion.
        assert_eq!(
            temp_script_content("a\r\nb\u{00A0}c\rd"),
            "a\r\nb\r\nc\r\nd\r\n"
        );
        // Routing parity: a separator-only script behaves EXACTLY like a
        // newline script (allow_multiline gate + temp script).
        let p = plan(mixed, false, true, false, "", "cmd.exe", "/c", &env()).unwrap();
        assert!(p.multiline && p.use_temp_script);
        let err = plan(mixed, false, false, false, "", "cmd.exe", "/c", &env()).unwrap_err();
        assert_eq!(err, CmdError::MultilineDisabled);
        // Pause wrap keeps working over separator scripts.
        let paused = plan(mixed, true, true, true, "", "cmd.exe", "/c", &env()).unwrap();
        assert!(
            paused.script.contains("echo a\r\necho b\r\n"),
            "{:?}",
            paused.script
        );
        // A plain single-line script is untouched by the separator mapping.
        assert_eq!(temp_script_content("echo ok"), "echo ok\r\n");
    }
}
