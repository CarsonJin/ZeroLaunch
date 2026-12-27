//! Configuration defaults, loading and validation (plan §4.5).
//!
//! Parsing is done manually on top of `toml::Table` so that every invalid
//! field can fall back to its default independently and produce a warning
//! instead of aborting startup.

use std::path::{Path, PathBuf};

use toml::Value;

use crate::history::LastQueryPolicy;
use crate::theme::THEME_NAMES;

pub const DEFAULT_LANGUAGE: &str = "system";
pub const DEFAULT_THEME: &str = "light";
/// M12/G5: fallback text editor for the row menu “用文本编辑打开”.
pub const DEFAULT_EDITOR_PATH: &str = "C:\\Windows\\System32\\notepad.exe";
pub const DEFAULT_HOTKEY: &str = "Alt+E";
pub const DEFAULT_SEARCH_MAX_RESULTS: usize = 50;
pub const DEFAULT_DEBOUNCE_MS: u64 = 50;
pub const DEFAULT_EVERYTHING_MAX_RESULTS: usize = 30;
pub const DEFAULT_WIDTH_RATIO: f64 = 0.50;
pub const DEFAULT_TOP_RATIO: f64 = 0.25;
pub const DEFAULT_TOTAL_HEIGHT_RATIO: f64 = 0.40;
pub const DEFAULT_FONT_SIZE: i32 = 18;
pub const RATIO_MIN: f64 = 0.1;
// M24c/C1: the width level set tops at 1.00 (full-width popup), so the ratio
// ceiling moves 0.9 -> 1.0. M24c-fix/F1: top now caps at 0.35 (level set
// 0.15/0.25/0.35; total 0.30..=0.60) — the grid's worst sum is 0.95, so the
// cross-sum rule below never bites a legal grid combination.
pub const RATIO_MAX: f64 = 1.0;

/// M24c-fix2/G1: canonical tail tag on every warning that CHANGED an input
/// value (`[adjusted: key: old → new]`). Non-mutating warnings (unknown-key
/// ignores, escape-repair audit lines, load-failure texts) NEVER carry it,
/// so `adjusted_items` is the single classification funnel the host uses to
/// decide the soft-adjust balloon (硬损坏弹 / 软调整弹 / 转义修复不弹).
pub const ADJUST_TAG: &str = "[adjusted:";

/// Compact note appended to a value-adjustment warning.
fn adjusted_note(key: &str, old: &str, new: &str) -> String {
    format!(" {ADJUST_TAG} {key}: {old} → {new}]")
}

/// The `key: old → new` items behind a warning group (log-line source AND
/// the balloon trigger; empty = nothing was auto-adjusted).
pub fn adjusted_items(warnings: &[String]) -> Vec<String> {
    warnings
        .iter()
        .filter_map(|warning| {
            let (_, rest) = warning.split_once(ADJUST_TAG)?;
            let (item, _) = rest.split_once(']')?;
            Some(item.trim().to_string())
        })
        .collect()
}

/// Compact scalar rendering for the 原值 slot (containers degrade to the
/// type name, matching the surrounding warning prose).
fn value_repr(value: &Value) -> String {
    match value {
        Value::String(s) => format!("\"{s}\""),
        Value::Integer(i) => i.to_string(),
        Value::Float(f) => f.to_string(),
        Value::Boolean(b) => b.to_string(),
        other => type_name(other).to_string(),
    }
}

/// M24b/Q16: factory shell identity — the historical `cmd.exe /c` pair, now
/// expressed as config so the UI can switch it (custom = user fills both).
pub const DEFAULT_SHELL_EXE: &str = "cmd.exe";
pub const DEFAULT_SHELL_ARGS: &str = "/c";
pub const FONT_SIZE_MIN: i32 = 8;
pub const CONFIG_ENV: &str = "ZEROLAUNCH_CONFIG";

/// M24c: the RETIRED `[ui]` keys (box/row became font-derived, C2;
/// show_icons was deprecated, C3). They are no longer typed fields nor
/// KNOWN keys — parses WARN + ignore them (once per load, via the standard
/// audit channel) and the settings window surfaces a cleanup hint while any
/// of them is still on disk.
pub const RETIRED_UI_KEYS: [&str; 3] = ["box_height", "row_height", "show_icons"];

/// Safety ceiling for the progressive result expansion (M6/D1). The cap only
/// guards memory/latency; it is not an artificial product limit —
/// `search.max_results` and `everything.max_results` are the *initial*
/// display limits and the in-session limit doubles (50 → 100 → 200 …) up to
/// this cap (docs/待确认.md Q12, `developer notes`).
pub const RESULT_HARD_CAP: usize = 1000;

/// Next limit for a “显示更多” re-query: double the current limit, clamped to
/// [`RESULT_HARD_CAP`].
pub fn next_expanded_limit(current: usize) -> usize {
    current.saturating_mul(2).clamp(1, RESULT_HARD_CAP)
}

const SECTIONS: [&str; 7] = [
    "general",
    "hotkey",
    "search",
    "everything",
    "cmd",
    "ui",
    "history",
];

const GENERAL_KEYS: [&str; 7] = [
    "language",
    "theme",
    "autostart",
    "hide_on_focus_loss",
    "ignore_hotkey_fullscreen",
    "show_on_startup",
    "editor_path",
];
const HOTKEY_KEYS: [&str; 1] = ["binding"];
const SEARCH_KEYS: [&str; 4] = ["pinyin", "mode", "max_results", "debounce_ms"];
const EVERYTHING_KEYS: [&str; 2] = ["enabled", "max_results"];
const CMD_KEYS: [&str; 6] = [
    "show_console",
    "working_dir",
    "allow_multiline",
    "pause_on_exit",
    "executable",
    "arguments",
];
const UI_KEYS: [&str; 5] = [
    "width_ratio",
    "top_ratio",
    "total_height_ratio",
    "scrollbar",
    "font_size",
];
const HISTORY_KEYS: [&str; 1] = ["last_query"];

/// Search mode (`search.mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchMode {
    /// Contains match (Everything `in` mode); default.
    In,
    /// Everything regex mode.
    Regex,
}

impl SearchMode {
    pub fn from_config(s: &str) -> Option<Self> {
        match s.trim() {
            "in" => Some(Self::In),
            "regex" => Some(Self::Regex),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::In => "in",
            Self::Regex => "regex",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneralConfig {
    pub language: String,
    pub theme: String,
    pub autostart: bool,
    pub hide_on_focus_loss: bool,
    pub ignore_hotkey_fullscreen: bool,
    /// M8/A1: summon the search box once after the first successful startup
    /// (equivalent to one hotkey press). Round-3 user requirement.
    pub show_on_startup: bool,
    /// M12/G5: editor executable for “用文本编辑打开”; parse guarantees the
    /// file exists (fallback + warning otherwise).
    pub editor_path: String,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            language: DEFAULT_LANGUAGE.to_string(),
            theme: DEFAULT_THEME.to_string(),
            autostart: true,
            hide_on_focus_loss: true,
            ignore_hotkey_fullscreen: true,
            show_on_startup: true,
            editor_path: DEFAULT_EDITOR_PATH.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyConfig {
    pub binding: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            binding: DEFAULT_HOTKEY.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchConfig {
    pub pinyin: bool,
    pub mode: SearchMode,
    pub max_results: usize,
    pub debounce_ms: u64,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            pinyin: true,
            mode: SearchMode::In,
            max_results: DEFAULT_SEARCH_MAX_RESULTS,
            debounce_ms: DEFAULT_DEBOUNCE_MS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EverythingConfig {
    pub enabled: bool,
    pub max_results: usize,
}

impl Default for EverythingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_results: DEFAULT_EVERYTHING_MAX_RESULTS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmdConfig {
    pub show_console: bool,
    /// Empty means `%USERPROFILE%` at execution time (plan §4.5 / Q7).
    pub working_dir: String,
    pub allow_multiline: bool,
    /// Keep a visible console open when the command exits non-zero (Q11).
    pub pause_on_exit: bool,
    /// M24b/Q16: the shell the `>` scripts run in. Default keeps the
    /// historical hard-wired `cmd.exe`; the UI offers cmd / PowerShell /
    /// custom presets. NO smart correction at execution time (user ruling:
    /// 「选错不智能兜底」) — a missing exe fails LOUDLY (visible error +
    /// WARN) but must never crash and never touches the stored config.
    pub executable: String,
    /// M24b/Q16: prefix argument string inserted BEFORE the script/temp
    /// path (`/c` for cmd, `-Command` for PowerShell, empty = bare pass).
    pub arguments: String,
}

impl Default for CmdConfig {
    fn default() -> Self {
        Self {
            show_console: true,
            working_dir: String::new(),
            allow_multiline: true,
            pause_on_exit: false,
            executable: DEFAULT_SHELL_EXE.to_string(),
            arguments: DEFAULT_SHELL_ARGS.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct UiConfig {
    /// M24c/C1 + M24c-fix/F1: level sets own the write domain (width
    /// 0.25/0.50/0.75/1.00, top 0.15/0.25/0.35, total 0.30/0.40/0.50/0.60 —
    /// the grid max sums to 0.95, so the level sets NEVER trip the cross
    /// guard). The parse layer still accepts any ratio in
    /// `RATIO_MIN..=RATIO_MAX` (legacy hand edits) — the settings face shows
    /// the NEAREST level and hints, never silently rewrites; the only cross
    /// rule is `top + total <= 1.0` (F2, geometry-driven).
    pub width_ratio: f64,
    pub top_ratio: f64,
    pub total_height_ratio: f64,
    pub scrollbar: bool,
    /// M24c/C2: the ONE master knob (level set 14/18/22/28 at 96 DPI,
    /// default 18; legacy any-int values keep working). Row height, box
    /// height and the icon slot all DERIVE from it through the single-source
    /// formulas in `zr_core::layout` — the retired `box_height`/`row_height`
    /// keys no longer exist here.
    pub font_size: i32,
    /// M24c: retired `[ui]` keys still present in the file (parse-side
    /// detection for the settings cleanup hint; never typed values).
    pub retired_keys: Vec<&'static str>,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            width_ratio: DEFAULT_WIDTH_RATIO,
            top_ratio: DEFAULT_TOP_RATIO,
            total_height_ratio: DEFAULT_TOTAL_HEIGHT_RATIO,
            scrollbar: true,
            font_size: DEFAULT_FONT_SIZE,
            retired_keys: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryConfig {
    pub last_query: LastQueryPolicy,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            last_query: LastQueryPolicy::SelectAll,
        }
    }
}

/// Full validated configuration.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Config {
    pub general: GeneralConfig,
    pub hotkey: HotkeyConfig,
    pub search: SearchConfig,
    pub everything: EverythingConfig,
    pub cmd: CmdConfig,
    pub ui: UiConfig,
    pub history: HistoryConfig,
}

/// Outcome of loading a config file.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadResult {
    pub config: Config,
    /// Human-readable fallback / unknown-key messages for logging.
    pub warnings: Vec<String>,
    /// M15/K1: the strict parse failed but the escape-repaired text loaded —
    /// only the in-memory copy was fixed, the on-disk file was NOT modified.
    pub repaired: bool,
    /// M15/K1: even after `repair_basic_string_escapes` the file is invalid;
    /// defaults are in memory and the file is left untouched on disk.
    pub corrupt: bool,
}

/// Candidate config locations and their precedence (plan §4.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigLocation {
    /// `ZEROLAUNCH_CONFIG` environment override (highest precedence).
    pub env_override: Option<PathBuf>,
    /// Portable override: `config.toml` next to the executable (used if it exists).
    pub exe_dir_config: Option<PathBuf>,
    /// `%APPDATA%\ZeroLaunch\config.toml`.
    pub appdata_config: PathBuf,
}

impl ConfigLocation {
    /// Discovers the candidate locations from the current process environment.
    pub fn discover(exe_dir: Option<&Path>) -> Self {
        let env_override = std::env::var_os(CONFIG_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let exe_dir_config = exe_dir.map(|d| d.join("config.toml"));
        let appdata_config = std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(|a| PathBuf::from(a).join("ZeroLaunch").join("config.toml"))
            .unwrap_or_else(|| PathBuf::from("config.toml"));
        Self {
            env_override,
            exe_dir_config,
            appdata_config,
        }
    }

    /// Picks the effective config path: env override > existing portable file
    /// next to the exe > `%APPDATA%` path (whether or not it exists yet).
    pub fn resolve(&self) -> PathBuf {
        if let Some(p) = &self.env_override {
            return p.clone();
        }
        if let Some(p) = &self.exe_dir_config
            && p.is_file()
        {
            return p.clone();
        }
        self.appdata_config.clone()
    }
}

/// Parses `text` directly; a TOML syntax error yields defaults plus one warning.
pub fn load_from_str(text: &str) -> (Config, Vec<String>) {
    match text.parse::<toml::Table>() {
        Ok(table) => from_table(&table),
        Err(e) => (
            Config::default(),
            vec![format!("config parse failed: {e}; using defaults")],
        ),
    }
}

/// Applies defaults, per-field validation and unknown-key warnings to a
/// parsed TOML root table.
pub fn from_table(root: &toml::Table) -> (Config, Vec<String>) {
    let mut w: Vec<String> = Vec::new();
    let d = Config::default();
    let mut cfg = Config::default();

    for key in root.keys() {
        if !SECTIONS.contains(&key.as_str()) {
            w.push(format!("unknown top-level key `{key}` ignored"));
        }
    }

    if let Some(t) = section(root, "general", &mut w) {
        warn_unknown("general", t, &GENERAL_KEYS, &mut w);
        let language = read_string(t, "general", "language", &d.general.language, &mut w);
        let language = language.trim();
        cfg.general.language = if language.is_empty() {
            w.push(format!(
                "general.language: empty value, using default `{}`{}",
                d.general.language,
                adjusted_note(
                    "general.language",
                    "\"\"",
                    &format!("\"{}\"", d.general.language)
                )
            ));
            d.general.language.clone()
        } else {
            language.to_string()
        };
        let theme = read_string(t, "general", "theme", &d.general.theme, &mut w);
        let theme = theme.trim();
        cfg.general.theme = if THEME_NAMES.contains(&theme) {
            theme.to_string()
        } else {
            w.push(format!(
                "general.theme: unsupported value `{theme}`, using default `{}`{}",
                d.general.theme,
                adjusted_note(
                    "general.theme",
                    &format!("\"{theme}\""),
                    &format!("\"{}\"", d.general.theme)
                )
            ));
            d.general.theme.clone()
        };
        cfg.general.autostart = read_bool(t, "general", "autostart", d.general.autostart, &mut w);
        cfg.general.show_on_startup = read_bool(
            t,
            "general",
            "show_on_startup",
            d.general.show_on_startup,
            &mut w,
        );
        cfg.general.hide_on_focus_loss = read_bool(
            t,
            "general",
            "hide_on_focus_loss",
            d.general.hide_on_focus_loss,
            &mut w,
        );
        cfg.general.ignore_hotkey_fullscreen = read_bool(
            t,
            "general",
            "ignore_hotkey_fullscreen",
            d.general.ignore_hotkey_fullscreen,
            &mut w,
        );
        // M12/G5: editor_path — empty/nonexistent values warn and fall back to
        // the system default editor path (no artificial second fallback: the
        // shell spawn still reports Err -> status line if the editor is
        // deleted after load).
        let editor = read_string(t, "general", "editor_path", &d.general.editor_path, &mut w);
        let editor = editor.trim().trim_matches('"').to_string();
        cfg.general.editor_path = if editor.is_empty() {
            w.push(format!(
                "general.editor_path: empty, using default `{}`{}",
                d.general.editor_path,
                adjusted_note(
                    "general.editor_path",
                    "\"\"",
                    &format!("\"{}\"", d.general.editor_path)
                )
            ));
            d.general.editor_path.clone()
        } else if !std::path::Path::new(&editor).exists() {
            w.push(format!(
                "general.editor_path: `{editor}` does not exist, using default `{}`{}",
                d.general.editor_path,
                adjusted_note(
                    "general.editor_path",
                    &format!("\"{editor}\""),
                    &format!("\"{}\"", d.general.editor_path)
                )
            ));
            d.general.editor_path.clone()
        } else {
            editor
        };
    }

    if let Some(t) = section(root, "hotkey", &mut w) {
        warn_unknown("hotkey", t, &HOTKEY_KEYS, &mut w);
        let binding = read_string(t, "hotkey", "binding", &d.hotkey.binding, &mut w);
        let binding = binding.trim();
        cfg.hotkey.binding = if binding.is_empty() {
            w.push(format!(
                "hotkey.binding: empty value, using default `{}`{}",
                d.hotkey.binding,
                adjusted_note(
                    "hotkey.binding",
                    "\"\"",
                    &format!("\"{}\"", d.hotkey.binding)
                )
            ));
            d.hotkey.binding.clone()
        } else {
            binding.to_string()
        };
    }

    if let Some(t) = section(root, "search", &mut w) {
        warn_unknown("search", t, &SEARCH_KEYS, &mut w);
        cfg.search.pinyin = read_bool(t, "search", "pinyin", d.search.pinyin, &mut w);
        let mode = read_string(t, "search", "mode", d.search.mode.as_str(), &mut w);
        cfg.search.mode = match SearchMode::from_config(&mode) {
            Some(m) => m,
            None => {
                w.push(format!(
                    "search.mode: unsupported value `{mode}`, using default `{}`{}",
                    d.search.mode.as_str(),
                    adjusted_note(
                        "search.mode",
                        &format!("\"{mode}\""),
                        &format!("\"{}\"", d.search.mode.as_str())
                    )
                ));
                d.search.mode
            }
        };
        cfg.search.max_results =
            read_usize_at_least_one(t, "search", "max_results", d.search.max_results, &mut w);
        let debounce = read_integer(
            t,
            "search",
            "debounce_ms",
            d.search.debounce_ms as i64,
            &mut w,
        );
        if debounce < 0 {
            w.push(format!(
                "search.debounce_ms: negative value {debounce}, using default {}{}",
                d.search.debounce_ms,
                adjusted_note(
                    "search.debounce_ms",
                    &debounce.to_string(),
                    &d.search.debounce_ms.to_string()
                )
            ));
            cfg.search.debounce_ms = d.search.debounce_ms;
        } else {
            cfg.search.debounce_ms = debounce as u64;
        }
    }

    if let Some(t) = section(root, "everything", &mut w) {
        warn_unknown("everything", t, &EVERYTHING_KEYS, &mut w);
        cfg.everything.enabled =
            read_bool(t, "everything", "enabled", d.everything.enabled, &mut w);
        cfg.everything.max_results = read_usize_at_least_one(
            t,
            "everything",
            "max_results",
            d.everything.max_results,
            &mut w,
        );
    }

    if let Some(t) = section(root, "cmd", &mut w) {
        warn_unknown("cmd", t, &CMD_KEYS, &mut w);
        cfg.cmd.show_console = read_bool(t, "cmd", "show_console", d.cmd.show_console, &mut w);
        cfg.cmd.allow_multiline =
            read_bool(t, "cmd", "allow_multiline", d.cmd.allow_multiline, &mut w);
        cfg.cmd.pause_on_exit = read_bool(t, "cmd", "pause_on_exit", d.cmd.pause_on_exit, &mut w);
        let dir = read_string(t, "cmd", "working_dir", &d.cmd.working_dir, &mut w);
        let dir = dir.trim();
        if dir.is_empty() || is_rooted_working_dir(dir) {
            cfg.cmd.working_dir = dir.to_string();
        } else {
            w.push(format!(
                "cmd.working_dir: relative path `{dir}` is not allowed, falling back to default (empty = %USERPROFILE%){}",
                adjusted_note(
                    "cmd.working_dir",
                    &format!("\"{dir}\""),
                    "\"%USERPROFILE%(empty)\""
                )
            ));
            cfg.cmd.working_dir = d.cmd.working_dir.clone();
        }
        // M24b/Q16: shell pair. An EMPTY executable is a parse-contract
        // fallback to the factory pair (loud warn, not a silent surprise);
        // a WRONG-but-non-empty one is kept VERBATIM — 「选错不智能兜底」
        // lives at the execution boundary, never here.
        let exe = read_string(t, "cmd", "executable", &d.cmd.executable, &mut w);
        let exe = exe.trim().to_string();
        if exe.is_empty() {
            w.push(format!(
                "cmd.executable: empty is not a runnable shell, falling back to default '{}'{}",
                d.cmd.executable,
                adjusted_note(
                    "cmd.executable",
                    "\"\"",
                    &format!("\"{}\"", d.cmd.executable)
                )
            ));
            cfg.cmd.executable = d.cmd.executable.clone();
        } else {
            cfg.cmd.executable = exe;
            cfg.cmd.arguments = read_string(t, "cmd", "arguments", &d.cmd.arguments, &mut w);
        }
    }

    if let Some(t) = section(root, "ui", &mut w) {
        warn_unknown("ui", t, &UI_KEYS, &mut w);
        // M24c: retired keys (box_height/row_height/show_icons) — `warn_unknown`
        // above already WARNs and ignores each; the extra list feeds the
        // settings-window cleanup hint while they are still on disk.
        cfg.ui.retired_keys = RETIRED_UI_KEYS
            .iter()
            .copied()
            .filter(|k| t.contains_key(*k))
            .collect();
        cfg.ui.width_ratio = read_ratio(t, "ui", "width_ratio", d.ui.width_ratio, &mut w);
        cfg.ui.top_ratio = read_ratio(t, "ui", "top_ratio", d.ui.top_ratio, &mut w);
        cfg.ui.total_height_ratio = read_ratio(
            t,
            "ui",
            "total_height_ratio",
            d.ui.total_height_ratio,
            &mut w,
        );
        // M24c-fix/F2: the ONE cross invariant is geometric — the box bottom
        // (top + total) must fit the work area. The old `total <= top` term
        // was artificial (layout.rs derives y and h independently) and it is
        // the proven root of the round-28 silent jumps (45→25 / 60→40 /
        // 30→40: any ordering breach reset to the FACTORY defaults).
        let ratios_invalid = |top: f64, total: f64| top + total > 1.0 + 1e-9;
        if ratios_invalid(cfg.ui.top_ratio, cfg.ui.total_height_ratio) {
            w.push(format!(
                "ui.total_height_ratio ({}): top_ratio + total_height_ratio must be <= 1.0 (top_ratio is {}); resetting to default {}{}",
                cfg.ui.total_height_ratio,
                cfg.ui.top_ratio,
                d.ui.total_height_ratio,
                adjusted_note(
                    "ui.total_height_ratio",
                    &cfg.ui.total_height_ratio.to_string(),
                    &d.ui.total_height_ratio.to_string()
                )
            ));
            cfg.ui.total_height_ratio = d.ui.total_height_ratio;
            if ratios_invalid(cfg.ui.top_ratio, cfg.ui.total_height_ratio) {
                w.push(format!(
                    "ui.top_ratio ({}): top_ratio + total_height_ratio must be <= 1.0 (total_height_ratio is {}); resetting to default {}{}",
                    cfg.ui.top_ratio,
                    cfg.ui.total_height_ratio,
                    d.ui.top_ratio,
                    adjusted_note(
                        "ui.top_ratio",
                        &cfg.ui.top_ratio.to_string(),
                        &d.ui.top_ratio.to_string()
                    )
                ));
                cfg.ui.top_ratio = d.ui.top_ratio;
            }
        }
        cfg.ui.scrollbar = read_bool(t, "ui", "scrollbar", d.ui.scrollbar, &mut w);
        let font_px = read_integer(t, "ui", "font_size", d.ui.font_size as i64, &mut w);
        if font_px < FONT_SIZE_MIN as i64 {
            w.push(format!(
                "ui.font_size: {font_px} is below minimum {FONT_SIZE_MIN}, using default {}{}",
                d.ui.font_size,
                adjusted_note(
                    "ui.font_size",
                    &font_px.to_string(),
                    &d.ui.font_size.to_string()
                )
            ));
            cfg.ui.font_size = d.ui.font_size;
        } else {
            match i32::try_from(font_px) {
                Ok(v) => cfg.ui.font_size = v,
                Err(_) => {
                    w.push(format!(
                        "ui.font_size: {font_px} is out of range for i32, using default {}{}",
                        d.ui.font_size,
                        adjusted_note(
                            "ui.font_size",
                            &font_px.to_string(),
                            &d.ui.font_size.to_string()
                        )
                    ));
                    cfg.ui.font_size = d.ui.font_size;
                }
            }
        }
    }

    if let Some(t) = section(root, "history", &mut w) {
        warn_unknown("history", t, &HISTORY_KEYS, &mut w);
        let raw = read_string(
            t,
            "history",
            "last_query",
            d.history.last_query.as_str(),
            &mut w,
        );
        cfg.history.last_query = match LastQueryPolicy::from_config(&raw) {
            Some(p) => p,
            None => {
                w.push(format!(
                    "history.last_query: unsupported value `{raw}`, using default `{}`{}",
                    d.history.last_query.as_str(),
                    adjusted_note(
                        "history.last_query",
                        &format!("\"{raw}\""),
                        &format!("\"{}\"", d.history.last_query.as_str())
                    )
                ));
                d.history.last_query
            }
        };
    }

    (cfg, w)
}

/// M15/K1.2: tolerant escape repair for hand-edited Windows paths.
///
/// The field incident (user config, M15): `editor_path = "D:\Program Files\...`
/// — inside a basic string every `\X` whose `X` is not a legal TOML escape
/// lead (`b f n r t " \ u U`) is an error. Such pairs get their backslash
/// doubled IN MEMORY so the value loads exactly as typed. The disk file is
/// never rewritten here (nor by any loader). Scope limits (paper): only
/// single-line double-quoted basic strings are repaired; literal strings
/// (`'...'`), multi-line strings and already-legal escapes (`\b` = backspace,
/// TOML semantics) are left untouched.
///
/// Returns `(repaired_text, warnings)`; warnings carry 1-based line numbers.
pub fn repair_basic_string_escapes(text: &str) -> (String, Vec<String>) {
    let mut out = String::with_capacity(text.len());
    let mut warnings: Vec<String> = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let ln = idx + 1;
        let mut fixed = 0usize;
        let mut in_str = false;
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            if in_str {
                if c == '\\' {
                    match chars.peek() {
                        Some('b' | 'f' | 'n' | 'r' | 't' | '"' | '\\' | 'u' | 'U') => {
                            // Legal escape: emit BOTH characters and consume the
                            // partner, else `\\` would be re-scanned as a new
                            // escape lead and wrongly doubled again.
                            out.push(c);
                            if let Some(n) = chars.next() {
                                out.push(n);
                            }
                        }
                        Some(_) => {
                            // Illegal escape lead: double the backslash so the
                            // path reads as typed (`\P` -> `\\P`). The partner
                            // char follows through the loop untouched.
                            out.push(c);
                            out.push(c);
                            fixed += 1;
                        }
                        None => out.push(c),
                    }
                } else {
                    if c == '"' {
                        in_str = false;
                    }
                    out.push(c);
                }
            } else if c == '"' {
                in_str = true;
                out.push(c);
            } else if c == '#' {
                // A `#` only opens a comment OUTSIDE strings (TOML grammar);
                // inside a basic string it is ordinary content.
                out.push(c);
                for rest in chars.by_ref() {
                    out.push(rest);
                }
                break;
            } else {
                out.push(c);
            }
        }
        if fixed > 0 {
            warnings.push(format!(
                "config line {ln}: {fixed} invalid escape(s) auto-repaired by doubling backslashes (file left untouched; rewrite with double backslashes or single quotes to silence)"
            ));
        }
        out.push('\n');
    }
    (out, warnings)
}

/// M15/K1: startup load. A missing file = defaults, silent. A corrupt file is
/// NEVER renamed or written (user red line "不得静默毁配置"): first the strict
/// parse, then the tolerant escape repair (warning per hit line), and only if
/// both fail fall back to defaults with an advisory warning carrying the
/// parser line/column, a fix suggestion and the file path. The old
/// "rename-to-.bak-*" behavior chain is fully retired.
pub fn load_or_default(path: &Path) -> LoadResult {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return LoadResult {
                config: Config::default(),
                warnings: Vec::new(),
                repaired: false,
                corrupt: false,
            };
        }
        Err(e) => {
            return LoadResult {
                config: Config::default(),
                warnings: vec![format!(
                    "config read failed ({}): {e}; using defaults",
                    path.display()
                )],
                repaired: false,
                corrupt: true,
            };
        }
    };
    if let Ok(table) = text.parse::<toml::Table>() {
        let (config, warnings) = from_table(&table);
        return LoadResult {
            config,
            warnings,
            repaired: false,
            corrupt: false,
        };
    }
    let (repaired_text, repair_warnings) = repair_basic_string_escapes(&text);
    match repaired_text.parse::<toml::Table>() {
        Ok(table) => {
            let (config, mut warnings) = from_table(&table);
            warnings.splice(0..0, repair_warnings);
            LoadResult {
                config,
                warnings,
                repaired: true,
                corrupt: false,
            }
        }
        Err(e) => {
            // toml 0.8 renders "TOML parse error at line L, column C" — the
            // advisory keeps it (line number requirement K1.3) and adds the
            // concrete fix recipes plus the file path.
            let warnings = vec![
                format!(
                    "config parse failed ({}): {e}; using defaults (file left untouched)",
                    path.display()
                ),
                "fix: double every backslash inside \"...\" paths (e.g. \"C:\\\\Windows\\\\notepad.exe\") or use single quotes (e.g. 'C:\\Windows\\notepad.exe')".to_string(),
            ];
            LoadResult {
                config: Config::default(),
                warnings,
                repaired: false,
                corrupt: true,
            }
        }
    }
}

/// M18/K1: WHY a hot-reload load failed — the shell only balloons on
/// `HardCorrupt` (a genuine parse fault after the tolerant repair). `Io`
/// (file vanished/locked mid-save) and `Repaired` (auto-fixed escapes) must
/// stay WARN-only per the M15 contract. Pure classification, unit tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReloadFault {
    /// File parsed (as-is or after the tolerant escape repair): usable.
    Ok,
    /// Only the tolerant escape repair was needed; config applied, WARN only.
    Repaired,
    /// Unparsable even after the repair — hard fault, live config kept.
    HardCorrupt,
    /// The file could not be read at all (missing / locked mid-save).
    Io,
}

/// M14/J6 (user round-9 defect: a half-written file during a live save was
/// renamed to `.bak-*` by the reload poll, silently resetting the config):
/// hot-reload loads must NEVER touch the disk. A read or parse failure keeps
/// the caller's previous in-memory config (returned as `None` here) and only
/// warns. M15/K1: `load_or_default` (startup) now shares the no-rename
/// contract and the tolerant escape repair; nothing in this module writes or
/// renames config files anymore.
pub fn load_reload_candidate(path: &Path) -> (Option<Config>, Vec<String>) {
    let (config, warnings, _) = load_reload_classified(path);
    (config, warnings)
}

/// M24a: render a scalar the way hand-written TOML carries it: strings
/// quoted (quotes/backslashes escaped), booleans and numbers raw.
pub fn render_scalar(value: &str) -> String {
    let v = value.trim();
    if v == "true" || v == "false" {
        return v.to_string();
    }
    if v.parse::<f64>().is_ok() {
        return v.to_string();
    }
    let mut out = String::from("\"");
    for ch in v.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// M24a: IN-PLACE key-line editor for the user config file. The settings
/// window must NEVER rewrite the whole file — user comments, unknown keys,
/// section order and the CRLF/LF style survive; only the target line changes
/// (or one line is inserted). Pinned by
/// `m24a_in_place_key_edit_preserves_everything_else`:
/// - key line exists in `[section]` -> that line becomes
///   `<indent>key = <rendered>` and its trailing `# comment` is preserved;
/// - section exists, key missing -> inserted after the section's last
///   non-blank content line (empty section: right after the header);
/// - section missing -> a new `[section]` block is appended at EOF;
/// - identical effective line -> the input comes back byte-identical.
pub fn set_key_in_text(text: &str, section: &str, key: &str, value: &str) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let ends_nl = text.ends_with('\n');
    let mut lines: Vec<String> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect();
    if ends_nl {
        lines.pop();
    }
    let rendered = format!("{key} = {}", render_scalar(value));
    let mut in_section = false;
    let mut section_start: Option<usize> = None;
    let mut target: Option<usize> = None;
    let mut last_content: Option<usize> = None;
    for (idx, raw) in lines.iter().enumerate() {
        let line = raw.trim();
        if let Some(head) = line.strip_prefix('[') {
            let name = head.split(']').next().unwrap_or("").trim();
            in_section = name == section;
            if in_section && section_start.is_none() {
                section_start = Some(idx);
            }
            continue;
        }
        if !in_section || line.is_empty() || line.starts_with('#') {
            continue;
        }
        last_content = Some(idx);
        if target.is_none() && line.split('=').next().unwrap_or("").trim() == key {
            target = Some(idx);
        }
    }
    match target.or(last_content).or(section_start) {
        Some(idx) if target.is_some() => {
            let old = lines[idx].clone();
            let indent: String = old.chars().take_while(char::is_ascii_whitespace).collect();
            let comment = find_inline_comment(&old).unwrap_or("");
            lines[idx] = if comment.is_empty() {
                format!("{indent}{rendered}")
            } else {
                format!("{indent}{rendered} {}", comment.trim_end())
            };
        }
        Some(idx) => lines.insert(idx + 1, rendered),
        None => {
            if lines.len() == 1 && lines[0].is_empty() {
                lines.clear();
            } else if !lines.is_empty() && !lines[lines.len() - 1].is_empty() {
                lines.push(String::new());
            }
            lines.push(format!("[{section}]"));
            lines.push(rendered);
        }
    }
    let mut out = lines.join(eol);
    if ends_nl || text.is_empty() {
        out.push_str(eol);
    }
    out
}

/// M24c: cheap line-scan twin of the parse-side retired-key detection —
/// true-list of retired `[ui]` keys still present in the raw text. The
/// settings writer calls it after every successful in-place edit so the
/// cleanup ask is VISIBLE on every write (never silent), while the parse
/// layer owns the authoritative "ignored + WARN once".
pub fn retired_ui_keys_in_text(text: &str) -> Vec<&'static str> {
    let mut in_ui = false;
    let mut found: Vec<&'static str> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            let name = line
                .trim_start_matches('[')
                .split(']')
                .next()
                .unwrap_or("")
                .trim();
            in_ui = name == "ui";
            continue;
        }
        if !in_ui || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let key = line.split('=').next().unwrap_or("").trim();
        if let Some(k) = RETIRED_UI_KEYS.iter().copied().find(|k| *k == key)
            && !found.contains(&k)
        {
            found.push(k);
        }
    }
    found
}

/// Inline `#` comment start (outside quotes, after `=`) of a key line, if any.
fn find_inline_comment(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let eq = bytes.iter().position(|&b| b == b'=')?;
    let mut in_str = false;
    let mut escaped = false;
    let mut prev_ws = false;
    for (i, &b) in bytes.iter().enumerate().skip(eq + 1) {
        if escaped {
            escaped = false;
            continue;
        }
        match b {
            b'\\' if in_str => escaped = true,
            b'"' => in_str = !in_str,
            b'#' if !in_str && prev_ws => return Some(&line[i..]),
            _ => prev_ws = b == b' ' || b == b'\t',
        }
    }
    None
}

/// M18/K1: same contract as [`load_reload_candidate`] plus the fault class.
pub fn load_reload_classified(path: &Path) -> (Option<Config>, Vec<String>, ReloadFault) {
    // M14 red stub (about to be replaced): the old poll path renames corrupt
    // files — kept OUT on purpose; this function must never call it.
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            return (
                None,
                vec![format!(
                    "config reload read failed ({}): {e}; keeping previous config",
                    path.display()
                )],
                ReloadFault::Io,
            );
        }
    };
    match text.parse::<toml::Table>() {
        Ok(table) => {
            let (config, warnings) = from_table(&table);
            (Some(config), warnings, ReloadFault::Ok)
        }
        Err(_) => {
            // M15/K1: same tolerant in-memory repair as the startup path.
            let (repaired_text, repair_warnings) = repair_basic_string_escapes(&text);
            match repaired_text.parse::<toml::Table>() {
                Ok(table) => {
                    let (config, mut warnings) = from_table(&table);
                    warnings.splice(0..0, repair_warnings);
                    (Some(config), warnings, ReloadFault::Repaired)
                }
                Err(e) => (
                    None,
                    vec![format!(
                        "config reload parse failed: {e}; keeping previous config (file left untouched)"
                    )],
                    ReloadFault::HardCorrupt,
                ),
            }
        }
    }
}

/// `true` if `dir` is rooted or starts with an env var / `~` placeholder.
/// Relative paths are rejected (Q7: fallback to `%USERPROFILE%` + log).
pub fn is_rooted_working_dir(dir: &str) -> bool {
    let bytes = dir.as_bytes();
    if dir.starts_with('%') || dir.starts_with('~') || dir.starts_with('/') {
        return true;
    }
    if dir.starts_with("\\\\") {
        return true;
    }
    // Drive-rooted: `X:\` or `X:/`.
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

fn section<'a>(root: &'a toml::Table, name: &str, w: &mut Vec<String>) -> Option<&'a toml::Table> {
    match root.get(name) {
        None => None,
        Some(Value::Table(t)) => Some(t),
        Some(other) => {
            w.push(format!(
                "[{name}]: expected table, got {}; using defaults",
                type_name(other)
            ));
            None
        }
    }
}

fn warn_unknown(section: &str, t: &toml::Table, known: &[&str], w: &mut Vec<String>) {
    for key in t.keys() {
        if !known.contains(&key.as_str()) {
            w.push(format!("unknown key `{section}.{key}` ignored"));
        }
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::String(_) => "string",
        Value::Integer(_) => "integer",
        Value::Float(_) => "float",
        Value::Boolean(_) => "boolean",
        Value::Datetime(_) => "datetime",
        Value::Array(_) => "array",
        Value::Table(_) => "table",
    }
}

fn read_bool(
    t: &toml::Table,
    section: &str,
    key: &str,
    default: bool,
    w: &mut Vec<String>,
) -> bool {
    match t.get(key) {
        None => default,
        Some(Value::Boolean(b)) => *b,
        Some(other) => {
            w.push(format!(
                "{section}.{key}: expected boolean, got {}; using default {default}{}",
                type_name(other),
                adjusted_note(
                    &format!("{section}.{key}"),
                    &value_repr(other),
                    &default.to_string()
                )
            ));
            default
        }
    }
}

fn read_integer(
    t: &toml::Table,
    section: &str,
    key: &str,
    default: i64,
    w: &mut Vec<String>,
) -> i64 {
    match t.get(key) {
        None => default,
        Some(Value::Integer(i)) => *i,
        Some(other) => {
            w.push(format!(
                "{section}.{key}: expected integer, got {}; using default {default}{}",
                type_name(other),
                adjusted_note(
                    &format!("{section}.{key}"),
                    &value_repr(other),
                    &default.to_string()
                )
            ));
            default
        }
    }
}

fn read_string(
    t: &toml::Table,
    section: &str,
    key: &str,
    default: &str,
    w: &mut Vec<String>,
) -> String {
    match t.get(key) {
        None => default.to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => {
            w.push(format!(
                "{section}.{key}: expected string, got {}; using default `{default}`{}",
                type_name(other),
                adjusted_note(
                    &format!("{section}.{key}"),
                    &value_repr(other),
                    &format!("\"{default}\"")
                )
            ));
            default.to_string()
        }
    }
}

fn read_ratio(t: &toml::Table, section: &str, key: &str, default: f64, w: &mut Vec<String>) -> f64 {
    let raw = match t.get(key) {
        None => return default,
        Some(Value::Float(f)) => *f,
        Some(Value::Integer(i)) => *i as f64,
        Some(other) => {
            w.push(format!(
                "{section}.{key}: expected number, got {}; using default {default}{}",
                type_name(other),
                adjusted_note(
                    &format!("{section}.{key}"),
                    &value_repr(other),
                    &default.to_string()
                )
            ));
            return default;
        }
    };
    if !raw.is_finite() || !(RATIO_MIN..=RATIO_MAX).contains(&raw) {
        w.push(format!(
            "{section}.{key}: {raw} is out of range {RATIO_MIN}..={RATIO_MAX}; using default {default}{}",
            adjusted_note(
                &format!("{section}.{key}"),
                &raw.to_string(),
                &default.to_string()
            )
        ));
        return default;
    }
    raw
}

fn read_usize_at_least_one(
    t: &toml::Table,
    section: &str,
    key: &str,
    default: usize,
    w: &mut Vec<String>,
) -> usize {
    let raw = read_integer(t, section, key, default as i64, w);
    if raw < 1 {
        w.push(format!(
            "{section}.{key}: {raw} must be >= 1; using default {default}{}",
            adjusted_note(
                &format!("{section}.{key}"),
                &raw.to_string(),
                &default.to_string()
            )
        ));
        default
    } else {
        usize::try_from(raw).unwrap_or(default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expansion_limit_doubles_and_clamps_to_hard_cap() {
        assert_eq!(RESULT_HARD_CAP, 1000);
        let mut seen = vec![50usize];
        let mut limit = 50;
        for _ in 0..6 {
            limit = next_expanded_limit(limit);
            seen.push(limit);
        }
        assert_eq!(seen, vec![50, 100, 200, 400, 800, 1000, 1000]);
        assert_eq!(next_expanded_limit(0), 1);
        assert_eq!(next_expanded_limit(RESULT_HARD_CAP), RESULT_HARD_CAP);
    }

    #[test]
    fn default_config_matches_plan_table() {
        let c = Config::default();
        assert_eq!(c.general.language, "system");
        assert_eq!(c.general.theme, "light");
        assert!(c.general.autostart);
        assert!(c.general.hide_on_focus_loss);
        assert!(c.general.ignore_hotkey_fullscreen);
        assert_eq!(c.hotkey.binding, "Alt+E");
        assert!(c.search.pinyin);
        assert_eq!(c.search.mode, SearchMode::In);
        assert_eq!(c.search.max_results, 50);
        assert_eq!(c.search.debounce_ms, 50);
        assert!(c.everything.enabled);
        assert_eq!(c.everything.max_results, 30);
        assert!(c.cmd.show_console);
        assert_eq!(c.cmd.working_dir, "");
        assert!(c.cmd.allow_multiline);
        assert_eq!(c.ui.width_ratio, 0.50);
        assert_eq!(c.ui.top_ratio, 0.25);
        assert_eq!(c.ui.total_height_ratio, 0.40);
        assert!(c.ui.retired_keys.is_empty());
        assert!(c.ui.scrollbar);
        assert_eq!(c.ui.font_size, 18);
        assert_eq!(c.history.last_query, LastQueryPolicy::SelectAll);
    }

    #[test]
    fn m24c_retired_ui_keys_are_ignored_and_warn_once() {
        // C2/C3: the three retired keys stay PARSE-INVISIBLE (ignored + WARN
        // via the standard unknown-key channel) yet VISIBLE to the settings
        // face through `UiConfig::retired_keys` (cleanup hint, never silent).
        let (c, w) = load_from_str(
            "[ui]\nbox_height = 60\nrow_height = 0\nshow_icons = false\nfont_size = 18\n",
        );
        assert_eq!(c.ui.font_size, 18);
        assert_eq!(
            c.ui.retired_keys,
            vec!["box_height", "row_height", "show_icons"]
        );
        for key in ["box_height", "row_height", "show_icons"] {
            let needle = format!("unknown key `ui.{key}` ignored");
            assert!(
                w.iter().filter(|m| m.contains(&needle)).count() == 1,
                "exactly one WARN for {key}; got {w:?}"
            );
        }
        // No retired key present -> clean list, zero extra WARNs.
        let (c, w) = load_from_str("[ui]\nfont_size = 18\n");
        assert!(c.ui.retired_keys.is_empty());
        assert!(w.is_empty(), "unexpected warnings: {w:?}");
    }

    #[test]
    fn m24c_retired_key_line_scan_matches_the_parse_layer() {
        // Writer-side twin (line scan, section aware, comment-safe).
        let text = "# box_height = 99\n[ui]\nfont_size = 18\nrow_height = 52 # box_height = 7\n\n[cmd]\nworking_dir = \"\"\nbox_height = 44\n";
        assert_eq!(
            super::retired_ui_keys_in_text(text),
            vec!["row_height"],
            "comments and foreign sections must not trip the scan"
        );
        let hit = super::retired_ui_keys_in_text("[ui]\nshow_icons = true\n");
        assert_eq!(hit, vec!["show_icons"]);
    }

    #[test]
    fn minimal_file_keeps_defaults_without_warnings() {
        let (c, w) = load_from_str("[general]\ntheme = \"dark\"\n");
        assert_eq!(c.general.theme, "dark");
        assert_eq!(c.search.max_results, 50);
        assert!(w.is_empty(), "unexpected warnings: {w:?}");
    }

    #[test]
    fn full_file_overrides_every_field() {
        let text = r#"
[general]
language = "zh-CN"
theme = "dark"
autostart = false
hide_on_focus_loss = false
ignore_hotkey_fullscreen = false

[hotkey]
binding = "Ctrl+Space"

[search]
pinyin = false
mode = "regex"
max_results = 10
debounce_ms = 120

[everything]
enabled = false
max_results = 5

[cmd]
show_console = false
working_dir = "%USERPROFILE%"
allow_multiline = false
pause_on_exit = false

[ui]
width_ratio = 0.6
top_ratio = 0.2
total_height_ratio = 0.7
scrollbar = false
font_size = 24

[history]
last_query = "clear"
"#;
        let (c, w) = load_from_str(text);
        assert!(w.is_empty(), "unexpected warnings: {w:?}");
        assert_eq!(c.general.language, "zh-CN");
        assert_eq!(c.general.theme, "dark");
        assert!(!c.general.autostart);
        assert!(!c.general.hide_on_focus_loss);
        assert!(!c.general.ignore_hotkey_fullscreen);
        assert_eq!(c.hotkey.binding, "Ctrl+Space");
        assert!(!c.search.pinyin);
        assert_eq!(c.search.mode, SearchMode::Regex);
        assert_eq!(c.search.max_results, 10);
        assert_eq!(c.search.debounce_ms, 120);
        assert!(!c.everything.enabled);
        assert_eq!(c.everything.max_results, 5);
        assert!(!c.cmd.show_console);
        assert_eq!(c.cmd.working_dir, "%USERPROFILE%");
        assert!(!c.cmd.allow_multiline);
        assert_eq!(c.ui.width_ratio, 0.6);
        assert_eq!(c.ui.top_ratio, 0.2);
        assert_eq!(c.ui.total_height_ratio, 0.7);
        assert!(!c.ui.scrollbar);
        assert_eq!(c.ui.font_size, 24);
        assert_eq!(c.history.last_query, LastQueryPolicy::Clear);
    }

    #[test]
    fn invalid_values_fall_back_per_field_and_warn() {
        let text = r#"
[general]
theme = "blue"
language = "  "

[hotkey]
binding = ""

[search]
mode = "fuzzy"
max_results = 0
debounce_ms = -5
pinyin = "yes"

[everything]
max_results = -1

[cmd]
working_dir = "relative\\dir"
show_console = 1

[ui]
width_ratio = 0.05
top_ratio = 1.5
total_height_ratio = 0.5
font_size = 4

[history]
last_query = "nope"
"#;
        let (c, w) = load_from_str(text);
        let d = Config::default();
        assert_eq!(c.general.theme, d.general.theme);
        assert_eq!(c.general.language, d.general.language);
        assert_eq!(c.hotkey.binding, d.hotkey.binding);
        assert_eq!(c.search.mode, d.search.mode);
        assert_eq!(c.search.max_results, d.search.max_results);
        assert_eq!(c.search.debounce_ms, d.search.debounce_ms);
        assert_eq!(c.search.pinyin, d.search.pinyin);
        assert_eq!(c.everything.max_results, d.everything.max_results);
        assert_eq!(c.cmd.working_dir, "");
        assert_eq!(c.cmd.show_console, d.cmd.show_console);
        assert_eq!(c.ui.width_ratio, d.ui.width_ratio);
        // top 1.5 is out of range (even under the M24c RATIO_MAX=1.0) ->
        // default 0.25; total 0.5 is in range and the sum stays <= 1.0, so
        // it is kept.
        assert_eq!(c.ui.top_ratio, d.ui.top_ratio);
        assert_eq!(c.ui.total_height_ratio, 0.5);
        assert_eq!(c.ui.font_size, d.ui.font_size);
        assert_eq!(c.history.last_query, d.history.last_query);

        for needle in [
            "general.theme",
            "general.language",
            "hotkey.binding",
            "search.mode",
            "search.max_results",
            "search.debounce_ms",
            "search.pinyin",
            "everything.max_results",
            "cmd.working_dir",
            "cmd.show_console",
            "ui.width_ratio",
            "ui.top_ratio",
            "ui.font_size",
            "history.last_query",
        ] {
            assert!(
                w.iter().any(|m| m.contains(needle)),
                "missing warning for {needle}; got {w:?}"
            );
        }
    }

    #[test]
    fn m24cg1_adjusted_items_are_the_single_soft_class_funnel() {
        // G1: every VALUE-adjustment warning carries the `[adjusted:` tail
        // and surfaces as a compact `key: old → new` item; unknown-key and
        // escape-repair lines NEVER do (判例: 转义修复不弹).
        let text = "[general]\ntheme = \"neon\"\nautostart = \"yes\"\nbogus_key = 1\n\n[search]\nmode = \"regex2\"\n\n[ui]\nwidth_ratio = 1.5\ntop_ratio = 0.75\ntotal_height_ratio = 0.45\n\n[history]\nlast_query = \"nope\"\n";
        let (_c, w) = load_from_str(text);
        let items = adjusted_items(&w);
        assert_eq!(
            items,
            vec![
                "general.theme: \"neon\" → \"light\"",
                "general.autostart: \"yes\" → true",
                "search.mode: \"regex2\" → \"in\"",
                "ui.width_ratio: 1.5 → 0.5",
                "ui.total_height_ratio: 0.45 → 0.4",
                "ui.top_ratio: 0.75 → 0.25",
                "history.last_query: \"nope\" → \"select_all\"",
            ],
            "exact item list (order = warning order); got {items:?}"
        );
        assert!(
            w.iter()
                .any(|m| m.contains("unknown key `general.bogus_key` ignored")
                    && !m.contains(ADJUST_TAG)),
            "unknown-key must stay UNTAGGED; got {w:?}"
        );
        // The escape-repair channel never emits the tag (unit-level 负例).
        let (_fixed, rwarns) = repair_basic_string_escapes("editor_path = \"C:\\\\a\\\\b\"");
        assert!(rwarns.iter().all(|m| !m.contains(ADJUST_TAG)));
        assert_eq!(
            rwarns
                .iter()
                .filter(|m| m.contains("auto-repaired"))
                .count(),
            0
        );
        let (_, rwarns2) = repair_basic_string_escapes("editor_path = \"C:\\a\\b\"");
        assert!(
            rwarns2.iter().any(|m| m.contains("auto-repaired"))
                && adjusted_items(&rwarns2).is_empty(),
            "escape repair warns but is NOT a soft-adjust: {rwarns2:?}"
        );
    }

    #[test]
    fn m24cf2_ratio_cross_validation_is_sum_only() {
        // M24c-fix/F2 forensics (the round-28 silent jumps, user scene):
        // the OLD rule `total <= top -> reset` produced, with the factory
        // defaults (top 0.25 / total 0.40):
        //   pick top 45  -> (0.45, 0.40) total<=top -> total:=0.40, still
        //                   <=top -> top:=0.25            = the 「45变25」 jump;
        //   then pick total 60 -> (0.45, 0.60) sum>1.0 -> total:=0.40
        //                                          = the 「60变40」 jump;
        //   pick total 30 with top>=0.35 on disk -> total:=0.40
        //                                          = the 「30变40」 jump.
        // M24c-fix replaces the whole chain with the ONE geometric invariant
        // `top + total <= 1.0` (the renderer needs nothing more: y=top*H,
        // h=total*H — layout.rs). Ordering between the two keys is NOT a
        // constraint; the level sets (top 0.15/0.25/0.35 × total
        // 0.30..=0.60, sum ≤ 0.95) are self-consistent without any clamp.
        // Equal pair — legal, untouched.
        let (c, w) = load_from_str("[ui]\ntop_ratio = 0.30\ntotal_height_ratio = 0.30\n");
        assert_eq!(c.ui.top_ratio, 0.30);
        assert_eq!(c.ui.total_height_ratio, 0.30);
        assert!(w.iter().all(|m| !m.contains("ratio")), "got {w:?}");

        // F1 worst grid pair (0.35 + 0.60 = 0.95) round-trips clean.
        let (c, w) = load_from_str("[ui]\ntop_ratio = 0.35\ntotal_height_ratio = 0.60\n");
        assert_eq!(c.ui.top_ratio, 0.35);
        assert_eq!(c.ui.total_height_ratio, 0.60);
        assert!(w.iter().all(|m| !m.contains("ratio")), "got {w:?}");

        // Old scene ①: (0.45, 0.40) must KEEP both values (was: top:=0.25).
        let (c, w) = load_from_str("[ui]\ntop_ratio = 0.45\ntotal_height_ratio = 0.40\n");
        assert_eq!(c.ui.top_ratio, 0.45);
        assert_eq!(c.ui.total_height_ratio, 0.40);
        assert!(w.iter().all(|m| !m.contains("ratio")), "got {w:?}");

        // Old scene ③: (0.35, 0.30) must KEEP both values (was: total:=0.40).
        let (c, w) = load_from_str("[ui]\ntop_ratio = 0.35\ntotal_height_ratio = 0.30\n");
        assert_eq!(c.ui.top_ratio, 0.35);
        assert_eq!(c.ui.total_height_ratio, 0.30);
        assert!(w.iter().all(|m| !m.contains("ratio")), "got {w:?}");

        // Sum breach: total resets first, and 0.60+0.40=1.0 is EXACTLY
        // within the limit, so top survives at 0.60 (old code: top:=0.25).
        let (c, w) = load_from_str("[ui]\ntop_ratio = 0.60\ntotal_height_ratio = 0.70\n");
        assert_eq!(c.ui.total_height_ratio, 0.40);
        assert_eq!(c.ui.top_ratio, 0.60);
        assert!(w.iter().any(|m| m.contains("total_height_ratio")));
        assert!(w.iter().all(|m| !m.contains("ui.top_ratio")), "got {w:?}");

        // Deep breach: even the default total breaks the sum -> top resets
        // too (0.90 + 0.40 > 1.0).
        let (c, w) = load_from_str("[ui]\ntop_ratio = 0.90\ntotal_height_ratio = 0.90\n");
        assert_eq!(c.ui.total_height_ratio, 0.40);
        assert_eq!(c.ui.top_ratio, 0.25);
        assert!(w.iter().any(|m| m.contains("total_height_ratio")));
        assert!(w.iter().any(|m| m.contains("ui.top_ratio")));
    }

    #[test]
    fn m15k1_repair_fixes_illegal_escapes_only_in_basic_strings() {
        // legal file: byte-identical, no warnings
        let (fixed, warns) =
            repair_basic_string_escapes("editor_path = \"C:\\\\Windows\\\\notepad.exe\"");
        assert_eq!(fixed, "editor_path = \"C:\\\\Windows\\\\notepad.exe\"\n");
        assert!(warns.is_empty(), "legal escapes must not warn: {warns:?}");
        // field incident: single-backslash path -> doubled + line-numbered warning
        let (fixed, warns) = repair_basic_string_escapes(
            "editor_path = \"D:\\Program Files\\Notepad--\\Notepad--.exe\"",
        );
        assert!(
            fixed.contains("D:\\\\Program Files\\\\Notepad--\\\\Notepad--.exe"),
            "{fixed}"
        );
        assert_eq!(warns.len(), 1, "{warns:?}");
        assert!(warns[0].contains("line 1"), "{warns:?}");
        assert!(warns[0].contains("file left untouched"), "{warns:?}");
        // legal TOML escapes stay byte-identical; only illegal leads double
        let (kept, warns) = repair_basic_string_escapes("a = \"x\\by\\q\"");
        assert_eq!(kept, "a = \"x\\by\\\\q\"\n");
        assert_eq!(warns.len(), 1, "{warns:?}");
        // comments are never entered; literal-style text outside strings stays
        let (kept, warns) = repair_basic_string_escapes("# path C:\\temp\\x stays\nn = \"raw\\v\"");
        assert!(kept.contains("# path C:\\temp\\x stays"), "{kept}");
        assert!(kept.contains("n = \"raw\\\\v\""), "{kept}");
        assert_eq!(warns.len(), 1, "{warns:?}");
        assert!(warns[0].contains("line 2"), "{warns:?}");
    }

    #[test]
    fn m15k1_startup_corrupt_never_renames_and_falls_back() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("zr-m15k1-corrupt-{}.toml", std::process::id()));
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, "not = [valid toml").expect("write corrupt config");
        let res = load_or_default(&path);
        assert_eq!(res.config, Config::default());
        assert!(res.corrupt && !res.repaired);
        assert!(
            res.warnings
                .iter()
                .any(|w| w.contains("file left untouched") && w.contains("line")),
            "advisory must carry untouched + parser line: {:?}",
            res.warnings
        );
        assert!(
            res.warnings.iter().any(|w| w.contains("single quotes")),
            "advisory must carry fix recipe: {:?}",
            res.warnings
        );
        assert!(path.is_file(), "config must still be there");
        assert_eq!(
            std::fs::read_to_string(&path).expect("reread"),
            "not = [valid toml"
        );
        let baks: Vec<_> = std::fs::read_dir(&dir)
            .expect("read temp")
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name().to_string_lossy().starts_with(&format!(
                    "zr-m15k1-corrupt-{}.toml.bak-",
                    std::process::id()
                ))
            })
            .collect();
        assert!(
            baks.is_empty(),
            "no .bak siblings may appear: {:?}",
            baks.len()
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn m15k1_startup_repair_makes_users_config_effective_and_keeps_file() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("zr-m15k1-repair-{}.toml", std::process::id()));
        let _ = std::fs::remove_file(&path);
        // NOTE: `explorer.exe` on purpose — a `\n`/`\t` segment would be a
        // LEGAL TOML escape (newline/tab) and must not be "repaired"; every
        // lead here (`\W`, `\e`) is illegal and gets doubled.
        let body = "# cfg\n[general]\neditor_path = \"C:\\Windows\\explorer.exe\"\n";
        std::fs::write(&path, body).expect("write");
        let res = load_or_default(&path);
        assert!(res.repaired && !res.corrupt, "{:?}", res.warnings);
        assert_eq!(
            res.config.general.editor_path, "C:\\Windows\\explorer.exe",
            "repaired value must land as typed (explorer exists on every Windows box)"
        );
        assert!(
            res.warnings.iter().any(|w| w.contains("line 3")),
            "{:?}",
            res.warnings
        );
        assert_eq!(std::fs::read_to_string(&path).expect("reread"), body);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn m15k1_field_incident_repairs_without_touching_disk() {
        // The exact user config shape from the M15 task book (single-backslash path).
        let dir = std::env::temp_dir();
        let path = dir.join(format!("zr-m15k1-incident-{}.toml", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let body = "[general]\ntheme = \"light\"\neditor_path = \"D:\\Program Files\\Notepad--\\Notepad--.exe\"\n";
        std::fs::write(&path, body).expect("write");
        let res = load_or_default(&path);
        assert!(res.repaired && !res.corrupt, "{:?}", res.warnings);
        assert!(
            res.warnings.iter().any(|w| w.contains("line 3")),
            "{:?}",
            res.warnings
        );
        // The editor existence gate depends on THIS machine; both outcomes are honest.
        let real = std::path::Path::new("D:\\Program Files\\Notepad--\\Notepad--.exe");
        if real.exists() {
            assert_eq!(
                res.config.general.editor_path, "D:\\Program Files\\Notepad--\\Notepad--.exe",
                "installed editor must land as typed"
            );
        } else {
            assert!(res.config.general.editor_path.contains("notepad.exe"));
        }
        assert_eq!(std::fs::read_to_string(&path).expect("reread"), body);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn m15k1_reload_candidate_shares_repair_tolerance() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("zr-m15k1-reload-{}.toml", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let body = "[general]\neditor_path = \"C:\\Windows\\explorer.exe\"\n";
        std::fs::write(&path, body).expect("write");
        let (cfg, warns) = load_reload_candidate(&path);
        let cfg = cfg.expect("repair must make the reload parseable");
        assert_eq!(cfg.general.editor_path, "C:\\Windows\\explorer.exe");
        assert!(
            warns.iter().any(|w| w.contains("auto-repaired")),
            "{:?}",
            warns
        );
        assert_eq!(std::fs::read_to_string(&path).expect("reread"), body);
        let _ = std::fs::remove_file(&path);
    }

    /// M18/K1: the reload fault taxonomy — ONLY `HardCorrupt` may arm the
    /// balloon; clean files, tolerant repairs and vanished files must not.
    #[test]
    fn m18k1_reload_fault_classification() {
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let clean = dir.join(format!("zr-m18k1-clean-{pid}.toml"));
        let repairable = dir.join(format!("zr-m18k1-repair-{pid}.toml"));
        let hard = dir.join(format!("zr-m18k1-hard-{pid}.toml"));
        let missing = dir.join(format!("zr-m18k1-missing-{pid}.toml"));
        let _ = std::fs::remove_file(&missing);
        std::fs::write(&clean, "[general]\ntheme = \"light\"\n").expect("write clean");
        std::fs::write(
            &repairable,
            "[general]\neditor_path = \"C:\\Windows\\explorer.exe\"\n",
        )
        .expect("write repairable");
        std::fs::write(
            &hard,
            "[general]\nlanguage = \"zh-CN\"\nshow_on_startup = false\ntheme = \"lig\n",
        )
        .expect("write hard");
        let (cfg, warns, fault) = load_reload_classified(&clean);
        assert_eq!(fault, ReloadFault::Ok);
        assert!(cfg.is_some() && warns.is_empty(), "{warns:?}");
        let (cfg, warns, fault) = load_reload_classified(&repairable);
        assert_eq!(fault, ReloadFault::Repaired);
        assert!(cfg.is_some(), "repairable must still apply");
        assert!(warns.iter().any(|w| w.contains("auto-repaired")));
        let (cfg, warns, fault) = load_reload_classified(&hard);
        assert_eq!(fault, ReloadFault::HardCorrupt);
        assert!(cfg.is_none(), "hard fault never yields a config");
        assert!(warns.iter().any(|w| w.contains("reload parse failed")));
        let (cfg, warns, fault) = load_reload_classified(&missing);
        assert_eq!(fault, ReloadFault::Io);
        assert!(cfg.is_none());
        assert!(warns.iter().any(|w| w.contains("reload read failed")));
        // The disk contract (M14/M15 red line): nothing was written anywhere.
        assert_eq!(
            std::fs::read_to_string(&hard).expect("reread hard"),
            "[general]\nlanguage = \"zh-CN\"\nshow_on_startup = false\ntheme = \"lig\n"
        );
        for p in [&clean, &repairable, &hard] {
            let _ = std::fs::remove_file(p);
        }
    }

    /// M18/K1: the STARTUP taxonomy mirrors the reload one: `repaired` and
    /// `corrupt` are mutually exclusive, defaults always land, disk untouched.
    #[test]
    fn m18k1_startup_load_result_taxonomy() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("zr-m18k1-startup-{}.toml", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let hard = "[general]\ntheme = \"lig\n";
        std::fs::write(&path, hard).expect("write");
        let res = load_or_default(&path);
        assert!(res.corrupt && !res.repaired, "{:?}", res.warnings);
        assert_eq!(res.config, Config::default());
        let repairable = "[general]\neditor_path = \"C:\\Windows\\explorer.exe\"\n";
        std::fs::write(&path, repairable).expect("rewrite");
        let res = load_or_default(&path);
        assert!(res.repaired && !res.corrupt, "{:?}", res.warnings);
        assert_eq!(res.config.general.editor_path, "C:\\Windows\\explorer.exe");
        assert_eq!(std::fs::read_to_string(&path).expect("reread"), repairable);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn unknown_keys_and_sections_are_warned_not_fatal() {
        let (c, w) = load_from_str("[general]\ntheme = \"dark\"\nfoo = 1\n\n[extra]\nbar = true\n");
        assert_eq!(c.general.theme, "dark");
        assert!(w.iter().any(|m| m.contains("general.foo")));
        assert!(w.iter().any(|m| m.contains("extra")));
    }

    #[test]
    fn wrong_section_type_is_warned() {
        let (c, w) = load_from_str("search = 5\n");
        assert_eq!(c, Config::default());
        assert!(w.iter().any(|m| m.contains("[search]")));
    }

    #[test]
    fn malformed_toml_yields_defaults_and_warning() {
        let (c, w) = load_from_str("[general\ntheme = ");
        assert_eq!(c, Config::default());
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("parse failed"));
    }

    #[test]
    fn working_dir_rooted_rules() {
        assert!(is_rooted_working_dir("%USERPROFILE%"));
        assert!(is_rooted_working_dir("~"));
        assert!(is_rooted_working_dir("~\\Desktop"));
        assert!(is_rooted_working_dir("/tmp"));
        assert!(is_rooted_working_dir("\\\\server\\share"));
        assert!(is_rooted_working_dir("C:\\Windows"));
        assert!(is_rooted_working_dir("D:/Work"));
        assert!(!is_rooted_working_dir("relative\\dir"));
        assert!(!is_rooted_working_dir("dir"));
        assert!(!is_rooted_working_dir("C:relative"));
    }

    #[test]
    fn missing_file_returns_defaults_without_warning() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("zr-config-missing-{}.toml", std::process::id()));
        let res = load_or_default(&path);
        assert_eq!(res.config, Config::default());
        assert!(res.warnings.is_empty());
        assert!(!res.corrupt && !res.repaired);
    }

    #[test]
    fn config_location_precedence() {
        let dir = std::env::temp_dir().join(format!("zr-config-loc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe_cfg = dir.join("config.toml");
        let appdata_cfg = dir.join("appdata").join("config.toml");
        let env_cfg = dir.join("env.toml");

        // 1. env override wins even when exe config exists.
        std::fs::write(&exe_cfg, "[general]\n").unwrap();
        let loc = ConfigLocation {
            env_override: Some(env_cfg.clone()),
            exe_dir_config: Some(exe_cfg.clone()),
            appdata_config: appdata_cfg.clone(),
        };
        assert_eq!(loc.resolve(), env_cfg);

        // 2. exe config exists -> wins over appdata.
        let loc = ConfigLocation {
            env_override: None,
            exe_dir_config: Some(exe_cfg.clone()),
            appdata_config: appdata_cfg.clone(),
        };
        assert_eq!(loc.resolve(), exe_cfg);

        // 3. exe config absent -> appdata.
        std::fs::remove_file(&exe_cfg).unwrap();
        let loc = ConfigLocation {
            env_override: None,
            exe_dir_config: Some(exe_cfg),
            appdata_config: appdata_cfg.clone(),
        };
        assert_eq!(loc.resolve(), appdata_cfg);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// M24a: the settings-window disk writer must be SURGICAL — every byte
    /// outside the single target line (user comments, unknown keys, section
    /// order, CRLF style, trailing-newline discipline) survives.
    #[test]
    fn m24a_in_place_key_edit_preserves_everything_else() {
        // Fixture mirrors the user habit: hand edits + comments + junk keys.
        let src = "# top comment\r\n[general]\r\n# keep me\r\ntheme = \"light\" # inline\r\nmy_custom = 7\r\n\r\n[search]\r\npinyin = true\r\n\r\n\r\n# EOF comment\r\n";
        let out = set_key_in_text(src, "general", "theme", "dark");
        // (single space re-inserted before the preserved comment) and every
        // other byte of the file survive.
        assert_eq!(
            out,
            "# top comment\r\n[general]\r\n# keep me\r\ntheme = \"dark\" # inline\r\nmy_custom = 7\r\n\r\n[search]\r\npinyin = true\r\n\r\n\r\n# EOF comment\r\n",
            "only the theme line may move"
        );
        assert_eq!(
            out.matches("\r\n").count(),
            src.matches("\r\n").count(),
            "no newline-style drift"
        );
        // Boolean + path rendering (quotes escaped, backslashes doubled).
        let out = set_key_in_text(src, "general", "autostart", "false");
        assert!(out.contains("autostart = false"), "{out}");
        let out = set_key_in_text(src, "general", "editor_path", "C:\\tmp\\my editor.exe");
        assert!(
            out.contains("editor_path = \"C:\\\\tmp\\\\my editor.exe\""),
            "{out}"
        );
        // Key missing, section present -> inserted INSIDE the section.
        let out = set_key_in_text(src, "general", "show_on_startup", "true");
        let g = out.find("[general]").unwrap();
        let s_at = out.find("[search]").unwrap();
        let k = out.find("show_on_startup = true").unwrap();
        assert!(g < k && k < s_at, "must land inside [general]: {out}");
        // Section missing entirely -> appended block at EOF, CRLF honoured.
        let out = set_key_in_text(src, "history", "last_query", "keep");
        assert!(
            out.ends_with("[history]\r\nlast_query = \"keep\"\r\n"),
            "{out}"
        );
        // Byte-identical no-op for the same effective value.
        let out = set_key_in_text(src, "general", "theme", "light");
        assert_eq!(out, src);
        // LF file keeps LF.
        let lf = "[general]\ntheme = \"light\"\n";
        let out = set_key_in_text(lf, "general", "theme", "dark");
        assert_eq!(out, "[general]\ntheme = \"dark\"\n");
        assert!(!out.contains('\r'));
        // Empty file -> minimal valid block.
        let out = set_key_in_text("", "search", "debounce_ms", "50");
        assert_eq!(out, "[search]\ndebounce_ms = 50\n");
        // Result stays parseable, carries the new value, loses no known key.
        let merged = set_key_in_text(src, "general", "theme", "dark");
        let (cfg, warnings) = load_from_str(&merged.replace("\r\n", "\n"));
        assert!(
            warnings.iter().all(|w| !w.contains("theme")),
            "{warnings:?}"
        );
        assert_eq!(cfg.general.theme, "dark");
        assert!(
            cfg.general.autostart,
            "unknown sections must not disturb parses"
        );
    }

    #[test]
    fn m24a_render_scalar_shapes() {
        assert_eq!(render_scalar("true"), "true");
        assert_eq!(render_scalar(" 50 "), "50");
        assert_eq!(render_scalar("0.4"), "0.4");
        assert_eq!(render_scalar("dark"), "\"dark\"");
        assert_eq!(render_scalar("a\"b"), "\"a\\\"b\"");
        assert_eq!(render_scalar("12px"), "\"12px\"");
    }
}
