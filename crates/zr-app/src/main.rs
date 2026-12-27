//! ZeroLaunch binary entry point (M2: CLI, config, logging, single instance,
//! autostart, app index, Everything worker and window service wiring).
//!
//! The full dropdown UI arrives in M3; M2 wires the real services and keeps
//! the M0 hidden window + tray + hotkey shell alive.

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod controller;
mod logging;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use zr_core::config::{Config, ConfigLocation, SearchMode, load_from_str, load_or_default};
use zr_core::history::PopupInput;
use zr_core::i18n::I18n;
use zr_core::platform::{Env, SystemService};

use crate::app::AppCore;
use crate::controller::{AppIndex, Controller};

/// Default configuration template written on first run at the default
/// `%APPDATA%\ZeroLaunch\config.toml` location (matches `Config::default()`).
pub const CONFIG_TEMPLATE: &str = r#"# ZeroLaunch configuration
# Location: %APPDATA%\ZeroLaunch\config.toml
# Precedence: ZEROLAUNCH_CONFIG env > config.toml next to exe (portable) > this file.

[general]
language = "system"
theme = "light"
autostart = true
hide_on_focus_loss = true
ignore_hotkey_fullscreen = true
show_on_startup = true
# Windows 路径写法：双反斜杠 "C:\\dir\\app.exe"，或改用单引号 'C:\dir\app.exe'
# (backslashes inside double quotes MUST be doubled, or use single quotes)
editor_path = "C:\\Windows\\System32\\notepad.exe"

[hotkey]
binding = "Alt+E"

[search]
pinyin = true
mode = "in"
max_results = 50
debounce_ms = 50

[everything]
enabled = true
max_results = 30

[cmd]
show_console = true
working_dir = ""
allow_multiline = true
pause_on_exit = false
# M24b/Q16: the shell `>` scripts run in. Presets: cmd.exe + "/c",
# powershell.exe/pwsh.exe + "-Command"; custom = fill both yourself.
# A wrong non-empty choice is kept verbatim (no smart rewrite) — the run
# then fails LOUDLY (visible error + WARN) without touching this file.
executable = "cmd.exe"
arguments = "/c"

[ui]
width_ratio = 0.50
top_ratio = 0.25
total_height_ratio = 0.40
scrollbar = true
font_size = 18

[history]
last_query = "select_all"
"#;

/// Parsed command-line options.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cli {
    pub show_version: bool,
    pub show_help: bool,
    pub quit: bool,
    pub debug: bool,
    pub config: Option<PathBuf>,
}

/// Parses arguments excluding the program name.
pub fn parse_cli<I>(args: I) -> Result<Cli, String>
where
    I: IntoIterator<Item = String>,
{
    let mut cli = Cli::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--version" | "-V" => cli.show_version = true,
            "--help" | "-h" => cli.show_help = true,
            "--quit" => cli.quit = true,
            "--debug" => cli.debug = true,
            "--config" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value for --config".to_string())?;
                if value.trim().is_empty() {
                    return Err("empty value for --config".to_string());
                }
                cli.config = Some(PathBuf::from(value));
            }
            other if other.starts_with("--config=") => {
                let value = &other["--config=".len()..];
                if value.trim().is_empty() {
                    return Err("empty value for --config".to_string());
                }
                cli.config = Some(PathBuf::from(value));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(cli)
}

/// M24a: CLI output is localized from the SAME config the GUI reads
/// (discovered read-only: never created, never rewritten, corrupt files
/// simply fall back to defaults for this one print).
fn cli_i18n() -> I18n {
    let exe_dir = zr_win::system::WinEnv
        .current_exe()
        .ok()
        .and_then(|path| path.parent().map(|dir| dir.to_path_buf()));
    let location = ConfigLocation::discover(exe_dir.as_deref());
    let system_locale = zr_win::system::WinSystem.system_locale();
    let config = std::fs::read_to_string(location.resolve())
        .ok()
        .map(|text| load_from_str(&text).0)
        .unwrap_or_default();
    I18n::new(&config.general.language, &system_locale)
}

fn print_help(i18n: &I18n) {
    // The TOML locale already decodes `\n` escapes to real newlines.
    let text = i18n.t("cli.help").replace("{version}", zr_core::VERSION);
    println!("{text}");
}

/// Only the default `%APPDATA%` location auto-creates the first-run template;
/// explicit `--config`, `ZEROLAUNCH_CONFIG` and portable files do not.
fn should_write_default_config(
    explicit: Option<&Path>,
    has_env_override: bool,
    resolved: &Path,
    appdata: &Path,
) -> bool {
    explicit.is_none() && !has_env_override && resolved == appdata
}

fn ensure_first_run_config(location: &ConfigLocation, explicit: Option<&Path>, resolved: &Path) {
    if !should_write_default_config(
        explicit,
        location.env_override.is_some(),
        resolved,
        &location.appdata_config,
    ) {
        return;
    }
    if resolved.exists() {
        return;
    }
    if let Some(parent) = resolved.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        logging::warn(
            "config",
            &format!("failed to create config dir '{}': {err}", parent.display()),
        );
        return;
    }
    match std::fs::write(resolved, CONFIG_TEMPLATE) {
        Ok(()) => logging::info(
            "config",
            &format!("wrote default config to {}", resolved.display()),
        ),
        Err(err) => logging::warn(
            "config",
            &format!(
                "failed to write default config '{}': {err}",
                resolved.display()
            ),
        ),
    }
}

fn run_quit(i18n: &I18n) -> i32 {
    match zr_win::single_instance::acquire() {
        Ok(zr_win::single_instance::AcquireOutcome::Acquired(guard)) => {
            drop(guard);
            println!("{}", i18n.t("cli.quit_not_running"));
            0
        }
        Ok(zr_win::single_instance::AcquireOutcome::AlreadyRunning) => {
            if zr_win::single_instance::notify_existing(
                zr_win::single_instance::WM_APP_QUIT,
                Duration::from_secs(2),
            ) {
                logging::debug("single-instance", "sent quit request to running instance");
                println!("{}", i18n.t("cli.quit_sent"));
                0
            } else {
                logging::warn(
                    "single-instance",
                    "failed to reach running instance for --quit",
                );
                eprintln!("{}", i18n.t("cli.quit_failed"));
                1
            }
        }
        Err(err) => {
            logging::error("single-instance", &err);
            let msg = i18n.t("cli.single_instance_error").replace("{err}", &err);
            eprintln!("{msg}");
            1
        }
    }
}

fn start_everything_service(
    config: &Config,
    unavailable_message: String,
) -> Option<zr_win::everything::EverythingService> {
    if !config.everything.enabled || config.everything.max_results == 0 {
        return None;
    }
    let regex = config.search.mode == SearchMode::Regex;
    match zr_win::everything::EverythingService::start(
        regex,
        zr_win::everything::RECOVERY_PROBE_INTERVAL,
        move |event| {
            use zr_win::everything::EverythingEvent;
            match event {
                EverythingEvent::Available => logging::info("everything", "available"),
                EverythingEvent::Unavailable => logging::info("everything", &unavailable_message),
                EverythingEvent::Recovered => {
                    logging::info("everything", "recovered (available again)")
                }
                EverythingEvent::QueryOk {
                    query,
                    elapsed_ms,
                    count,
                } => logging::debug(
                    "everything",
                    &format!("query='{query}' count={count} elapsed={elapsed_ms}ms"),
                ),
                EverythingEvent::QueryError { query, error } if error != "unavailable" => {
                    logging::debug("everything", &format!("query='{query}' error={error}"))
                }
                EverythingEvent::QueryError { .. } => {}
            }
        },
    ) {
        Ok(service) => Some(service),
        Err(err) => {
            logging::warn("everything", &format!("worker start failed: {err}"));
            None
        }
    }
}

type FullAppCore = AppCore<
    zr_win::shell::WinShell,
    zr_win::shell::WinShell,
    zr_win::system::WinEnv,
    zr_win::system::WinClock,
    zr_win::everything::EverythingService,
>;

/// Metadata stamp of the config file for hot reload detection.
type ConfigStamp = Option<(u128, u64)>;

fn config_stamp(path: &Path) -> ConfigStamp {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some((modified, meta.len()))
}

/// M14/J6: two-tick stability window for the config poll. An editor save can
/// expose a half-written file for one poll; applying (or even parsing) the
/// change on the FIRST tick that notices it raced the writer. The gate only
/// hands a stamp to the caller after it has been observed IDENTICAL on two
/// consecutive polls and differs from the last applied stamp.
#[derive(Debug, Default)]
struct ReloadGate {
    applied: ConfigStamp,
    /// M14/J6: `pending` alone cannot encode "the file is gone" (stamp
    /// `None`), so stability is tracked with an explicit seen-flag.
    pending_seen: bool,
    pending: ConfigStamp,
}

impl ReloadGate {
    fn new(initial: ConfigStamp) -> Self {
        Self {
            applied: initial,
            pending_seen: false,
            pending: None,
        }
    }

    /// Returns `Some(stamp)` exactly when `stamp` is new vs `applied` and was
    /// already `pending` (second consecutive observation).
    fn observe(&mut self, stamp: ConfigStamp) -> Option<ConfigStamp> {
        if stamp == self.applied {
            self.pending_seen = false;
            self.pending = None;
            return None;
        }
        if self.pending_seen && self.pending == stamp {
            // Stable across two polls: hand the caller this stamp once.
            self.pending_seen = false;
            self.pending = None;
            return Some(stamp);
        }
        self.pending_seen = true;
        self.pending = stamp;
        None
    }

    fn mark_applied(&mut self, stamp: ConfigStamp) {
        self.applied = stamp;
        self.pending_seen = false;
        self.pending = None;
    }
}

/// M19 追加令#3 (user round-14 evidence: an editor re-saving IDENTICAL bytes
/// every 10–15s re-fires the whole auto-repaired + value-range WARN group —
/// the stamp gate notices mtime, not content). Content-keyed audit dedup:
/// warnings (and the hard-corrupt balloon arm) fire on the FIRST detection of
/// a given file content only; any further byte change re-arms the audit.
#[derive(Default)]
struct ReloadAudit {
    last: Option<Vec<u8>>,
}

impl ReloadAudit {
    /// `true` when `content` differs from the last audited bytes (first
    /// sight included) — only then may the warning group / balloon fire.
    fn observe(&mut self, content: Option<Vec<u8>>) -> bool {
        let fresh = self.last.as_deref() != content.as_deref();
        if fresh {
            self.last = content;
        }
        fresh
    }
}

/// M19 追加令 II ③: the PURE post-reload decision (unit-tested matrix in
/// `m19x2_reload_effect_matrix`). Success — `Ok` OR `Repaired` — ALWAYS
/// applies and cancels the corrupt channel (「Repaired/Ok 永远静默并清空
/// pending」); only a FRESH hard corruption arms exactly one balloon for
/// that event; an `Io` blip or an already-audited (stale) fault stays
/// silent and never re-arms (「同一硬损坏事件气泡只发一次」).
#[derive(Debug, PartialEq, Eq)]
enum ReloadEffect {
    Apply,
    Arm,
    Silent,
}

fn reload_effect(loaded: bool, fault: &zr_core::config::ReloadFault, fresh: bool) -> ReloadEffect {
    if loaded {
        ReloadEffect::Apply
    } else if matches!(fault, zr_core::config::ReloadFault::HardCorrupt) && fresh {
        ReloadEffect::Arm
    } else {
        ReloadEffect::Silent
    }
}

/// UI host for the Win32 shell: owns `AppCore`, config path and hot-reload
/// state, and translates window callbacks into `AppCore` calls.
struct AppHost {
    app: FullAppCore,
    config: Config,
    config_path: PathBuf,
    gate: ReloadGate,
    /// M19 追加令#3: content-keyed warning/balloon dedup (see `ReloadAudit`).
    audit: ReloadAudit,
    system_locale: String,
    exe_path: Option<PathBuf>,
    /// M15/K1.3: startup load stayed corrupt even after the tolerant repair;
    /// one tray balloon is shown once the shell registers the tray icon.
    startup_config_broken: bool,
    /// M24c-fix2/G1: the STARTUP load PARSED but auto-adjusted at least one
    /// value (never set alongside `startup_config_broken` — hard wins).
    startup_config_adjusted: bool,
    /// M24c-fix2/G1: a FRESH hot-reload event adjusted values WITHOUT hard
    /// failure; consumed once by the config tick into the shared delayed
    /// channel. `reload_now` (our own settings write) NEVER arms it — the
    /// settings window already announces the same facts on its status row.
    reload_config_adjusted: bool,
    /// M18/K1: a HOT-RELOAD load hard-failed (corrupt even after the tolerant
    /// repair); the window ARMS the shared tray-ready balloon channel on the
    /// next config tick (M19 追加令 II — popped only after `NIM_ADD` is
    /// CONFIRMED, cancelled when a later reload succeeds). Consumed via
    /// `take_config_broken`; cleared by every successful reload (③).
    reload_config_broken: bool,
    /// M19 追加令 II ③: monotonic count of SUCCESSFUL hot reloads
    /// (`Ok`/`Repaired`). The balloon channel records this at arm time and
    /// cancels a pending bubble when it advances — a restored healthy file
    /// must never be followed by a late corrupt pop.
    reload_success_gen: u64,
}

/// M24c-fix2/G1: the two one-shot STARTUP balloon flags carried into
/// AppHost (hard corruption wins over soft adjust; escape-only = neither).
struct StartupBalloons {
    broken: bool,
    adjusted: bool,
}

impl AppHost {
    fn new(
        app: FullAppCore,
        config: Config,
        config_path: PathBuf,
        config_stamp: ConfigStamp,
        system_locale: String,
        exe_path: Option<PathBuf>,
        startup: StartupBalloons,
    ) -> Self {
        let startup_bytes = std::fs::read(&config_path).ok();
        Self {
            app,
            config,
            config_path,
            gate: ReloadGate::new(config_stamp),
            // The STARTUP load already emitted its warning group for these
            // exact bytes (or for the corruption) — seed the dedup so the
            // first runtime reload of an UNCHANGED file stays silent.
            audit: ReloadAudit {
                last: startup_bytes,
            },
            system_locale,
            exe_path,
            startup_config_broken: startup.broken,
            startup_config_adjusted: startup.adjusted,
            reload_config_adjusted: false,
            reload_config_broken: false,
            reload_success_gen: 0,
        }
    }

    fn reload_if_changed(&mut self) -> bool {
        let stamp = config_stamp(&self.config_path);
        // M14/J6.2: only act on a stamp that held stable across two polls.
        let Some(stamp) = self.gate.observe(stamp) else {
            return false;
        };
        self.gate.mark_applied(stamp);
        // M14/J6.1 (comment corrected in M18: the startup helper no longer
        // renames since M15/K1): reload must NEVER go through `load_or_default`
        // — that path substitutes defaults. A failed reload keeps the live config.
        // M18/K1: the reload fault taxonomy decides WHO gets the balloon:
        // only a HARD parse fault arms it (file kept, live config kept);
        // `Io` (vanished/locked mid-save) and `Repaired` stay WARN-only.
        // M19 追加令#3: the whole audit (warning group + balloon arm) is
        // CONTENT-keyed — an identical-bytes re-save never re-warns.
        let fresh = self.audit.observe(std::fs::read(&self.config_path).ok());
        let (reloaded, warnings, fault) =
            zr_core::config::load_reload_classified(&self.config_path);
        if fresh {
            for warning in &warnings {
                logging::warn("config", warning);
            }
            // M24c-fix2/G1: per-value 原值→生效值 ledger (INFO/WARN pair of
            // the tagged warnings above; the compact line is what the user
            // is pointed to from the balloon).
            for item in zr_core::config::adjusted_items(&warnings) {
                logging::warn("config", &format!("config value adjusted: {item}"));
            }
        } else {
            logging::debug(
                "config",
                "identical-content re-save detected by stamp: warning group deduped",
            );
        }
        // M19 追加令 II ③: PURE decision (matrix unit-tested) — Arm only for a
        // FRESH hard fault (one balloon per event, no re-arm while the same
        // corrupt bytes sit on disk); a later successful reload (Ok/Repaired)
        // both clears the pending flag below and advances the generation the
        // window channel watches, cancelling an armed-but-unpopped balloon.
        let effect = reload_effect(reloaded.is_some(), &fault, fresh);
        if effect == ReloadEffect::Arm {
            self.reload_config_broken = true;
            logging::warn(
                "config",
                "reload hard-fault: config bubble armed for next tick",
            );
        } else if fresh && !zr_core::config::adjusted_items(&warnings).is_empty() {
            // M24c-fix2/G1: a FRESH soft-adjust event arms the SAME delayed
            // channel with the softer wording — but NEVER beside a hard arm
            // (同事件只一泡) and NEVER for stale content (audit above).
            self.reload_config_adjusted = true;
            logging::warn(
                "config",
                "config soft-adjust armed: values auto-adjusted (see WARN group)",
            );
        }
        let Some(new_config) = reloaded else {
            return false;
        };
        self.adopt_config(new_config);
        logging::debug(
            "config",
            &format!("hot-reloaded config from {}", self.config_path.display()),
        );
        true
    }

    /// M24a: shared tail of EVERY successful config adoption — restart hints,
    /// autostart sync, live config / i18n swap, balloon-clear + success
    /// generation. Used by the poll-gated reload and by the settings window's
    /// immediate reload, so both paths behave identically.
    fn adopt_config(&mut self, new_config: Config) {
        self.reload_config_broken = false;
        self.reload_success_gen += 1;
        let i18n = I18n::new(&new_config.general.language, &self.system_locale);
        if self.config.everything.enabled != new_config.everything.enabled {
            logging::warn(
                "config",
                "everything.enabled changed: restart ZeroLaunch to start/stop the Everything worker",
            );
        }
        if self.config.search.pinyin != new_config.search.pinyin {
            logging::warn(
                "config",
                "search.pinyin changed: restart required to rebuild the application index",
            );
        }
        if self.config.general.autostart != new_config.general.autostart
            && let Some(exe) = self.exe_path.as_deref()
        {
            let mut system = zr_win::system::WinSystem;
            if let Err(err) = system.set_autostart(exe, new_config.general.autostart) {
                logging::warn("autostart", &format!("reload update failed: {err}"));
            }
        }
        self.config = new_config.clone();
        self.app.reload_config(new_config);
        self.app.set_i18n(i18n);
    }

    /// M24a: reload IMMEDIATELY after our own settings write instead of
    /// waiting for the two-round poll gate (the content is ours; gating would
    /// only delay our change). External edits keep the gated `tick_config`
    /// path. Syncs the gate stamp AND the audit bytes to the just-written
    /// file, so the next poll sees an applied state — our own write can
    /// never arm a corrupt balloon or re-warn.
    fn reload_now(&mut self) -> Result<(), String> {
        let (reloaded, warnings, fault) =
            zr_core::config::load_reload_classified(&self.config_path);
        for warning in &warnings {
            logging::warn("config", warning);
        }
        // M24c-fix2/G1: our OWN settings write logs the compact ledger too,
        // but NEVER arms a balloon — the settings window announces the same
        // fact (档位提示/钳制通告) on its status row (申报口径见 dev-notes).
        for item in zr_core::config::adjusted_items(&warnings) {
            logging::warn("config", &format!("config value adjusted: {item}"));
        }
        let Some(new_config) = reloaded else {
            let reason = match fault {
                zr_core::config::ReloadFault::Io => "config file unreadable after write",
                _ => "reloaded config failed to parse after write",
            };
            logging::warn("config", reason);
            return Err(reason.to_string());
        };
        self.gate.mark_applied(config_stamp(&self.config_path));
        // Seed the content audit with the bytes we just wrote (the tick must
        // stay silent about our own change).
        self.audit = ReloadAudit {
            last: std::fs::read(&self.config_path).ok(),
        };
        self.adopt_config(new_config);
        Ok(())
    }
}

impl zr_win::window::UiHost for AppHost {
    /// M15/K1.3: the shell turns this into ONE tray balloon, armed onto the
    /// shared tray-ready channel (M19 追加令 II — silent config destruction is
    /// the user red line; the pop waits for a CONFIRMED tray registration).
    fn startup_config_broken(&mut self) -> Option<String> {
        if self.startup_config_broken {
            Some(self.config_path.display().to_string())
        } else {
            None
        }
    }

    /// M18/K1: one-shot consumption of the reload hard-fault (M19 追加令 II:
    /// the window ARMS the tray-ready channel with RUNTIME wording).
    fn take_config_broken(&mut self) -> Option<String> {
        if self.reload_config_broken {
            self.reload_config_broken = false;
            Some(self.config_path.display().to_string())
        } else {
            None
        }
    }

    /// M24c-fix2/G1: one-shot STARTUP soft-adjust flag.
    fn startup_config_adjusted(&mut self) -> Option<String> {
        if self.startup_config_adjusted {
            self.startup_config_adjusted = false;
            Some(self.config_path.display().to_string())
        } else {
            None
        }
    }

    /// M24c-fix2/G1: one-shot consumption of the reload soft-adjust event
    /// (window arms it on the SAME tray-ready channel, softer wording).
    fn take_config_adjusted(&mut self) -> Option<String> {
        if self.reload_config_adjusted {
            self.reload_config_adjusted = false;
            Some(self.config_path.display().to_string())
        } else {
            None
        }
    }

    /// M19 追加令 II ③: successful-reload counter used by the window to
    /// cancel an armed-but-unpopped corrupt bubble (③ no late pop).
    fn reload_success_gen(&self) -> u64 {
        self.reload_success_gen
    }

    /// M18/K3: claim the lazy app index so the icon pipeline pre-warms the
    /// resident cache while the popup is still hidden (idempotent — the same
    /// one-time slot `search_apps` uses).
    fn warm_index(&mut self) {
        self.app
            .controller()
            .index()
            .ensure_started(self.config.search.pinyin);
    }

    fn on_show(&mut self) -> PopupInput {
        let input = self.app.on_popup_show();
        logging::debug(
            "ui",
            &format!(
                "popup show history_text_len={} selection={:?}",
                input.text.encode_utf16().count(),
                input.selection
            ),
        );
        input
    }

    fn on_text(&mut self, text: &str) {
        self.app.on_input(text);
        logging::debug(
            "app",
            &format!(
                "search input rows={} status={:?}",
                self.app.rows().len(),
                self.app.last_status()
            ),
        );
    }

    fn on_activate(&mut self, index: usize) -> zr_win::window::ActivateOutcome {
        let outcome = self.app.activate_index(index);
        logging::debug(
            "app",
            &format!(
                "activate row={index} hide={} ok={}",
                outcome.hide,
                outcome.result.is_ok()
            ),
        );
        zr_win::window::ActivateOutcome {
            result: outcome.result,
            hide: outcome.hide,
        }
    }

    fn row_target(&self, index: usize) -> Option<zr_win::window::RowTarget> {
        self.app.row_target(index)
    }

    fn on_copy_row(
        &mut self,
        target: &zr_win::window::RowTarget,
        copy_path: bool,
    ) -> Result<(), String> {
        self.app.copy_row_target(target, copy_path)
    }

    fn on_delete_row(
        &mut self,
        target: &zr_win::window::RowTarget,
        confirmed: bool,
    ) -> Result<(), String> {
        self.app.delete_row_target(target, confirmed)
    }

    fn poll_async(&mut self) -> bool {
        self.app.poll_async_files()
    }

    fn on_index_ready(&mut self) -> bool {
        self.app.on_index_ready()
    }

    fn on_hide(&mut self) {
        self.app.on_hide();
        logging::debug("app", "popup hidden: state cleared");
    }

    fn snapshot(&self) -> zr_win::window::AppSnapshot {
        zr_win::window::AppSnapshot {
            rows: self.app.rows().to_vec(),
            status: self.app.last_status().map(str::to_string),
        }
    }

    fn settings(&self) -> zr_win::window::UiSettings {
        let labels = zr_win::window::UiLabels::from_i18n(self.app.i18n());
        zr_win::window::UiSettings::from_config(&self.config, labels)
    }

    /// M24a: raw live config for the settings window (already reloaded on
    /// every successful tick, so this mirrors the file).
    fn settings_config(&self) -> Option<Config> {
        Some(self.config.clone())
    }

    /// M24a: the settings window's in-place key edit. The file keeps its
    /// comments / unknown keys / layout — ONLY the target line moves. A
    /// write that changes nothing is an `Ok` no-op (the live config already
    /// matches). Failures return the OS/parse text; the shell shows it.
    fn config_set_key(&mut self, section: &str, key: &str, value: &str) -> Result<(), String> {
        let text = std::fs::read_to_string(&self.config_path)
            .map_err(|err| format!("read {}: {err}", self.config_path.display()))?;
        let updated = zr_core::config::set_key_in_text(&text, section, key, value);
        if updated == text {
            logging::debug(
                "config",
                &format!("settings [{section}] {key} already current"),
            );
            return Ok(());
        }
        std::fs::write(&self.config_path, updated.as_bytes())
            .map_err(|err| format!("write {}: {err}", self.config_path.display()))?;
        logging::debug(
            "config",
            &format!(
                "settings wrote [{section}] {key} to {}",
                self.config_path.display()
            ),
        );
        // M24c/C2/C3: the writer never silently keeps retired [ui] keys — each
        // surviving residue gets a visible WARN naming the cleanup ask.
        for retired in zr_core::config::retired_ui_keys_in_text(&updated) {
            logging::warn(
                "config",
                &format!(
                    "config still carries retired ui.{retired}; remove the line (see developer notes)"
                ),
            );
        }
        self.reload_now()
    }

    /// M24a: 「恢复默认」 — the ONLY whole-file rewrite path; factory template
    /// then immediate reload (same audit/gate hygiene as a key edit).
    fn config_reset_template(&mut self) -> Result<(), String> {
        std::fs::write(&self.config_path, CONFIG_TEMPLATE)
            .map_err(|err| format!("write {}: {err}", self.config_path.display()))?;
        logging::debug(
            "config",
            &format!(
                "settings restored factory template at {}",
                self.config_path.display()
            ),
        );
        self.reload_now()
    }

    fn row_menu_state(&self, index: usize) -> zr_win::window::RowMenuState {
        match self.app.row_context(index) {
            Some(ctx) => zr_win::window::RowMenuState {
                can_copy: ctx.can_copy,
                can_copy_path: ctx.can_copy_path,
                can_delete: ctx.can_delete,
                can_pin: ctx.can_pin,
                is_pinned: ctx.is_pinned,
                can_reveal: ctx.can_reveal,
                can_edit: ctx.can_edit,
            },
            None => zr_win::window::RowMenuState::default(),
        }
    }

    fn on_reveal_row(&mut self, target: &zr_win::window::RowTarget) -> Result<(), String> {
        self.app.reveal_row_target(target)
    }

    fn on_edit_row(&mut self, target: &zr_win::window::RowTarget) -> Result<(), String> {
        self.app.edit_row_target(target)
    }

    fn app_icon_sources(&self) -> Vec<(String, std::path::PathBuf)> {
        self.app.controller().index().icon_sources()
    }

    fn on_toggle_pin(&mut self, target: &zr_win::window::RowTarget) -> Result<(), String> {
        self.app.toggle_pin_target(target)
    }

    fn tick_config(&mut self) -> bool {
        self.reload_if_changed()
    }
}

fn run(cli: Cli) -> i32 {
    let log_level = if cli.debug {
        logging::LogLevel::Debug
    } else {
        logging::LogLevel::Warn
    };
    logging::init(Some(logging::default_log_path()), log_level);
    logging::debug(
        "app",
        &format!(
            "starting zerolaunch {} debug={} config={:?}",
            zr_core::VERSION,
            cli.debug,
            cli.config
        ),
    );

    if cli.quit {
        return run_quit(&cli_i18n());
    }

    // Single instance: the guard lives for the whole window loop.
    let _instance_guard = match zr_win::single_instance::acquire() {
        Ok(zr_win::single_instance::AcquireOutcome::Acquired(guard)) => guard,
        Ok(zr_win::single_instance::AcquireOutcome::AlreadyRunning) => {
            if zr_win::single_instance::notify_existing(
                zr_win::single_instance::WM_APP_SHOW,
                Duration::from_secs(5),
            ) {
                logging::info("single-instance", "woke existing instance");
                return 0;
            }
            logging::warn(
                "single-instance",
                "existing instance did not respond to wake message",
            );
            return 1;
        }
        Err(err) => {
            logging::error("single-instance", &err);
            return 1;
        }
    };

    let win_system = zr_win::system::WinSystem;
    let win_env = zr_win::system::WinEnv;
    let win_clock = zr_win::system::WinClock;

    let exe_path = match win_env.current_exe() {
        Ok(path) => Some(path),
        Err(err) => {
            logging::warn("app", &format!("current_exe failed: {err}"));
            None
        }
    };
    let exe_dir = exe_path.as_deref().and_then(|p| p.parent());
    let location = ConfigLocation::discover(exe_dir);
    let resolved = match &cli.config {
        Some(path) => path.clone(),
        None => location.resolve(),
    };
    ensure_first_run_config(&location, cli.config.as_deref(), &resolved);
    let loaded = load_or_default(&resolved);
    let config = loaded.config;
    logging::debug(
        "config",
        &format!("loaded config from {}", resolved.display()),
    );

    let system_locale = win_system.system_locale();
    let i18n = I18n::new(&config.general.language, &system_locale);
    for warning in &loaded.warnings {
        logging::warn("config", warning);
    }
    // M24c-fix2/G1: the startup soft-adjust ledger + the one-shot balloon
    // flag (hard corruption wins; escape-only repair warns but NEVER pops).
    let startup_adjusted = zr_core::config::adjusted_items(&loaded.warnings);
    for item in &startup_adjusted {
        logging::warn("config", &format!("config value adjusted: {item}"));
    }
    let startup_config_adjusted = !loaded.corrupt && !startup_adjusted.is_empty();
    if loaded.corrupt {
        logging::warn("config", &i18n.t("status.config_recovered"));
    }
    if loaded.repaired {
        logging::warn(
            "config",
            "config escapes auto-repaired in memory (file untouched)",
        );
    }

    // Autostart follows `general.autostart` (Q8: default true writes HKCU Run
    // on first run; path changes are refreshed on every start).
    if let Some(exe) = exe_path.as_deref() {
        let mut system = zr_win::system::WinSystem;
        match system.set_autostart(exe, config.general.autostart) {
            Ok(()) => logging::debug(
                "autostart",
                &format!(
                    "autostart={} exe={}",
                    config.general.autostart,
                    exe.display()
                ),
            ),
            Err(err) => logging::warn("autostart", &format!("update failed: {err}")),
        }
    }

    let removed = zr_win::shell::cleanup_stale_temp_scripts(&win_env.temp_dir());
    if removed > 0 {
        logging::debug("cmd", &format!("removed {removed} stale temp scripts"));
    }

    // The Start Menu index stays ONE-TIME-LAZY (built on the first claim, see
    // AppIndex::ensure_started). M18/K3: the first claim now usually comes
    // from the window's TIMER_INDEX_WARM shortly after startup (icon
    // preload), otherwise from the first Search route — never inline here.
    let index = AppIndex::new();
    index.set_ready_wake(Arc::new(zr_win::window::post_index_ready));

    let unavailable_message = i18n.t("status.everything_unavailable");
    let everything = start_everything_service(&config, unavailable_message);

    // M6/D3: pinned results live in %APPDATA%\ZeroLaunch\pinned.toml (never in
    // config.toml). Load failures are warn-level only; the app runs normally
    // with an empty store.
    let pins_path = location
        .appdata_config
        .parent()
        .map(|dir| dir.join("pinned.toml"))
        .unwrap_or_else(|| PathBuf::from("pinned.toml"));
    let (pins, pin_warnings) = zr_core::pins::PinStore::load(&pins_path);
    for warning in &pin_warnings {
        logging::warn("pins", warning);
    }

    let controller = Controller::new(
        zr_win::shell::WinShell,
        zr_win::shell::WinShell,
        win_env,
        win_clock,
        config.clone(),
        index,
        everything,
    )
    .with_pins(pins, pins_path);
    let mut app = AppCore::new(controller, i18n);
    // M24a audit: keep the localized fatal-startup template alive past the
    // i18n move into AppCore (printed only when `run_with` fails).
    let start_failed_tmpl = app.i18n().t("cli.start_failed");
    app.set_async_wake(Arc::new(zr_win::window::post_async_wake));
    let labels = zr_win::window::UiLabels::from_i18n(app.i18n());
    let settings = zr_win::window::UiSettings::from_config(&config, labels);
    let initial_stamp = config_stamp(&resolved);
    let host = AppHost::new(
        app,
        config,
        resolved,
        initial_stamp,
        system_locale,
        exe_path,
        StartupBalloons {
            broken: loaded.corrupt,
            adjusted: startup_config_adjusted,
        },
    );
    let options = zr_win::window::WindowOptions {
        host: Box::new(host),
        settings,
        log: Some(Box::new(|msg| logging::warn("window", msg))),
        debug: Some(Box::new(|msg| logging::debug("ui", msg))),
    };

    match zr_win::window::run_with(options) {
        Ok(()) => {
            logging::debug("app", "window loop exited cleanly");
            0
        }
        Err(err) => {
            logging::error("window", &err);
            let msg = start_failed_tmpl.replace("{err}", &err);
            eprintln!("zerolaunch {msg}");
            1
        }
    }
}

fn main() {
    zr_win::system::attach_parent_console();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = match parse_cli(args) {
        Ok(cli) => cli,
        Err(err) => {
            // Argument-contract errors stay English by design (M24a audit:
            // parse_cli is pure + unit-tested; the localized help still
            // follows the config language below).
            eprintln!("error: {err}");
            print_help(&cli_i18n());
            std::process::exit(2);
        }
    };
    if cli.show_version {
        println!("zerolaunch {}", zr_core::VERSION);
        return;
    }
    if cli.show_help {
        print_help(&cli_i18n());
        return;
    }
    std::process::exit(run(cli));
}

#[cfg(test)]
mod tests {
    use super::*;
    use zr_core::config::load_from_str;

    #[test]
    fn smoke_binary_name_is_zerolaunch() {
        assert_eq!(env!("CARGO_BIN_NAME"), "zerolaunch");
    }

    #[test]
    fn m19_audit_identical_content_reloads_warn_only_once() {
        // 追加令#3 判据：连续两轮 reload 同一 repairable 内容只告警一次
        // （mtime-only 再存 = 静默；内容变化 = 重新开口；文件消失也是键位）。
        let mut audit = ReloadAudit::default();
        let repairable = b"[general]\ntheme = \"lig\n".to_vec();
        assert!(
            audit.observe(Some(repairable.clone())),
            "first detection of a content must warn"
        );
        assert!(
            !audit.observe(Some(repairable.clone())),
            "second reload of the SAME bytes must NOT re-warn"
        );
        assert!(
            !audit.observe(Some(repairable.clone())),
            "third tick of the SAME bytes stays deduped"
        );
        assert!(
            audit.observe(Some(b"[general]\ntheme = \"light\"\n".to_vec())),
            "changed content re-arms the audit"
        );
        assert!(audit.observe(None), "vanishing file is a new state");
        assert!(!audit.observe(None), "still-vanishing does not repeat");
        // The seed contract: AppHost::new seeds the startup bytes (the startup
        // load already logged the group), so the FIRST runtime reload of an
        // unchanged file is immediately deduped.
        let mut host_like = ReloadAudit {
            last: Some(repairable.clone()),
        };
        assert!(
            !host_like.observe(Some(repairable.clone())),
            "seeded audit: unchanged re-save must be silent from tick one"
        );
    }

    #[test]
    fn m19x2_reload_effect_matrix() {
        // 追加令 II ③ 判据矩阵（纯函数）：
        // Ok/Repaired（loaded）永远 Apply —— 顺带清空 pending + 计数代际；
        // 只有 FRESH 的硬损坏 Arm（同一事件只发一次，同字节再存不重复武装）；
        // Io / 陈旧损坏一律 Silent（不弹、不清、不重武装）。
        use zr_core::config::ReloadFault as F;
        assert_eq!(reload_effect(true, &F::Ok, true), ReloadEffect::Apply);
        assert_eq!(
            reload_effect(true, &F::Repaired, false),
            ReloadEffect::Apply,
            "repaired reload must ALSO clear a stale pending arm"
        );
        assert_eq!(
            reload_effect(false, &F::HardCorrupt, true),
            ReloadEffect::Arm
        );
        assert_eq!(
            reload_effect(false, &F::HardCorrupt, false),
            ReloadEffect::Silent,
            "same corrupt bytes re-saved: one event, one balloon"
        );
        assert_eq!(reload_effect(false, &F::Io, true), ReloadEffect::Silent);
        assert_eq!(reload_effect(false, &F::Io, false), ReloadEffect::Silent);
    }

    #[test]
    fn smoke_core_version_is_exposed() {
        assert!(!zr_core::VERSION.is_empty());
    }

    #[test]
    fn parse_cli_accepts_all_documented_flags() {
        let cli = parse_cli(
            [
                "--debug",
                "--quit",
                "--config",
                r"C:\tmp\my.toml",
                "--version",
            ]
            .into_iter()
            .map(String::from),
        )
        .expect("parse");
        assert!(cli.debug);
        assert!(cli.quit);
        assert!(cli.show_version);
        assert!(!cli.show_help);
        assert_eq!(cli.config, Some(PathBuf::from(r"C:\tmp\my.toml")));

        let cli = parse_cli(
            ["--config=C:\\tmp\\eq.toml", "--help"]
                .into_iter()
                .map(String::from),
        )
        .expect("parse eq");
        assert_eq!(cli.config, Some(PathBuf::from(r"C:\tmp\eq.toml")));
        assert!(cli.show_help);
    }

    #[test]
    fn parse_cli_rejects_unknown_or_incomplete_args() {
        assert!(parse_cli(["--nope"].into_iter().map(String::from)).is_err());
        assert!(parse_cli(["--config"].into_iter().map(String::from)).is_err());
        assert!(parse_cli(["--config", ""].into_iter().map(String::from)).is_err());
        assert!(parse_cli(["--config="].into_iter().map(String::from)).is_err());
    }

    #[test]
    fn default_template_loads_without_warnings_and_matches_defaults() {
        let (config, warnings) = load_from_str(CONFIG_TEMPLATE);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert_eq!(config, Config::default());
    }

    #[test]
    fn m13i5_template_lists_every_user_key_and_parses_to_defaults() {
        // M13/I5 (user round-8 defect: template lacked the M8/M12 keys): a
        // missing line parses to the default SILENTLY, so equality alone is
        // not enough — the TEXT must carry each key, and the parse must land
        // on the documented default per key.
        let required = [
            "language = \"system\"",
            "theme = \"light\"",
            "autostart = true",
            "hide_on_focus_loss = true",
            "ignore_hotkey_fullscreen = true",
            "show_on_startup = true",
            "editor_path = \"C:\\\\Windows\\\\System32\\\\notepad.exe\"",
            "binding = \"Alt+E\"",
            "pinyin = true",
            "mode = \"in\"",
            "max_results = 50",
            "debounce_ms = 50",
            "enabled = true",
            "show_console = true",
            "working_dir = \"\"",
            "allow_multiline = true",
            "pause_on_exit = false",
            "max_results = 30",
            "width_ratio = 0.50",
            "top_ratio = 0.25",
            "total_height_ratio = 0.40",
            "scrollbar = true",
            "font_size = 18",
            "last_query = \"select_all\"",
        ];
        for needle in required {
            assert!(
                CONFIG_TEMPLATE.contains(needle),
                "CONFIG_TEMPLATE missing line: {needle}"
            );
        }
        let (config, warnings) = load_from_str(CONFIG_TEMPLATE);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        let d = Config::default();
        assert_eq!(config.general.show_on_startup, d.general.show_on_startup);
        assert_eq!(config.general.editor_path, d.general.editor_path);
        assert_eq!(config.cmd.pause_on_exit, d.cmd.pause_on_exit);
        assert_eq!(config.general.autostart, d.general.autostart);
        assert_eq!(config.ui.font_size, d.ui.font_size);
        assert_eq!(config.history.last_query, d.history.last_query);
    }

    #[test]
    fn m14j6_reload_gate_waits_for_two_stable_polls() {
        // M14/J6.2 (user round-9 defect: the 1s poll read a half-written save
        // and the corrupt path renamed the config). The gate must apply a new
        // stamp only after it was observed IDENTICAL on two consecutive polls.
        let mut gate = ReloadGate::new(Some((100, 10)));
        assert_eq!(gate.observe(Some((100, 10))), None, "unchanged file");
        assert_eq!(
            gate.observe(Some((200, 20))),
            None,
            "first changed tick must WAIT one more poll (writer may be mid-save)"
        );
        let stable = gate.observe(Some((200, 20)));
        assert_eq!(
            stable,
            Some(Some((200, 20))),
            "second identical tick applies"
        );
        gate.mark_applied(stable.unwrap());
        assert_eq!(
            gate.observe(Some((200, 20))),
            None,
            "applied stamp is quiet"
        );
        // A stamp that keeps moving never passes the window.
        assert_eq!(gate.observe(Some((300, 30))), None);
        assert_eq!(
            gate.observe(Some((400, 40))),
            None,
            "a changed stamp RESETS the pending window"
        );
        assert_eq!(gate.observe(Some((400, 40))), Some(Some((400, 40))));
        // Deleted file (stamp None) also needs two observations.
        gate.mark_applied(Some((400, 40)));
        assert_eq!(gate.observe(None), None);
        assert_eq!(gate.observe(None), Some(None), "missing file settles too");
    }

    #[test]
    fn m14j6_corrupt_reload_keeps_file_and_config() {
        // M14/J6.1 + J6.3: the reload loader must never rename anything;
        // the startup backup mechanism stays intact.
        let dir = std::env::temp_dir().join(format!("zr-m14j6-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("config.toml");

        std::fs::write(&path, "[general]\ntheme = \"dark\"\n").expect("write");
        let (reloaded, warnings) = zr_core::config::load_reload_candidate(&path);
        let config = reloaded.unwrap_or_else(|| panic!("valid reload must parse: {warnings:?}"));
        assert_eq!(config.general.theme, "dark");

        // Half-written save (exactly what the poll used to choke on).
        std::fs::write(&path, "[general]\ntheme = \"da").expect("write half");
        let (reloaded, warnings) = zr_core::config::load_reload_candidate(&path);
        assert_eq!(reloaded, None, "corrupt reload yields no candidate");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("keeping previous config")),
            "warning must state the keep-previous contract: {warnings:?}"
        );
        // Disk untouched: the file is STILL THERE with the same bytes, and no
        // `.bak-*` sibling was created.
        assert_eq!(
            std::fs::read_to_string(&path).expect("file must survive"),
            "[general]\ntheme = \"da"
        );
        let baks = std::fs::read_dir(&dir)
            .expect("read dir")
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(".bak-")
            })
            .count();
        assert_eq!(baks, 0, "reload path must never create backups");

        // M15/K1 supersedes the old J6.3 contract: startup NEVER renames —
        // the corrupt file stays on disk untouched and the loader only warns.
        let startup = zr_core::config::load_or_default(&path);
        assert!(
            startup.corrupt && path.is_file(),
            "startup must never move the user file (K1 red line)"
        );
        assert_eq!(
            std::fs::read_to_string(&path).expect("bytes intact"),
            "[general]\ntheme = \"da"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn first_run_template_only_for_default_appdata_location() {
        let appdata = Path::new(r"C:\Users\me\AppData\Roaming\ZeroLaunch\config.toml");
        let portable = Path::new(r"D:\ZeroLaunch\config.toml");
        assert!(should_write_default_config(None, false, appdata, appdata));
        assert!(!should_write_default_config(
            Some(portable),
            false,
            portable,
            appdata
        ));
        assert!(!should_write_default_config(None, true, appdata, appdata));
        assert!(!should_write_default_config(None, false, portable, appdata));
    }
}
