//! Service wiring and action execution for `zr-app` (M2).

// The state machine is consumed by the M3 UI; M2 wires and unit-tests it.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use zr_core::config::{self, Config};
use zr_core::model::{Action, ResultItem};
use zr_core::pins::PinStore;
use zr_core::platform::{
    AppRecord, ClipboardService, Clock, Env, FileSearchError, FileSearchService, ShellService,
};
use zr_core::provider::apps::{AppEntry, search_apps};
use zr_core::provider::cmd;
use zr_core::provider::files::{FileEntry, to_result_items};
use zr_core::router::{self, Route, RouteEnv};
use zr_core::search::matcher::FuzzyMatcher;
use zr_core::search::rank::{self, RankedRow, ScoredItem};

use crate::logging;

type ReadyWake = Arc<dyn Fn() + Send + Sync>;

/// Shared application index. The Start Menu scan is built lazily on the first
/// search request (never at startup) so the COM/Shell DLL chain is not pulled
/// into an idle process; the scan runs at most once per process.
#[derive(Clone, Default)]
pub struct AppIndex {
    entries: Arc<Mutex<Vec<AppEntry>>>,
    started: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    ready_wake: Arc<Mutex<Option<ReadyWake>>>,
}

impl AppIndex {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn preloaded(entries: Vec<AppEntry>) -> Self {
        Self {
            entries: Arc::new(Mutex::new(entries)),
            started: Arc::new(AtomicBool::new(true)),
            ready: Arc::new(AtomicBool::new(true)),
            ready_wake: Arc::new(Mutex::new(None)),
        }
    }

    /// Test double for a lazy scan that has started but not finished yet.
    #[cfg(test)]
    pub fn pending_scan() -> Self {
        Self {
            entries: Arc::new(Mutex::new(Vec::new())),
            started: Arc::new(AtomicBool::new(true)),
            ready: Arc::new(AtomicBool::new(false)),
            ready_wake: Arc::new(Mutex::new(None)),
        }
    }

    /// Completes a pending test scan without touching the Start Menu.
    #[cfg(test)]
    pub fn finish_scan(&self, entries: Vec<AppEntry>) {
        self.replace(entries);
        self.ready.store(true, Ordering::SeqCst);
    }

    /// Installs the callback invoked (from the scan thread) after `ready` is
    /// set so the UI can re-run the current search (posts `WM_APP_INDEX_READY`).
    pub fn set_ready_wake(&self, wake: ReadyWake) {
        *self.ready_wake.lock().unwrap_or_else(|e| e.into_inner()) = Some(wake);
    }

    fn notify_ready(&self) {
        let wake = self
            .ready_wake
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(wake) = wake {
            wake();
        }
    }

    pub fn replace(&self, entries: Vec<AppEntry>) {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        *guard = entries;
    }

    /// Claims the one-time build slot; `true` only for the first caller.
    fn claim_start(&self) -> bool {
        !self.started.swap(true, Ordering::SeqCst)
    }

    /// Starts the background Start Menu scan once (called on the first Search
    /// route). Returns `true` when this call started the build.
    pub fn ensure_started(&self, pinyin_enabled: bool) -> bool {
        if !self.claim_start() {
            return false;
        }
        let index = self.clone();
        let spawn_result = std::thread::Builder::new()
            .name("zerolaunch-app-index".to_string())
            .spawn(move || {
                let started = Instant::now();
                let (user, common) = zr_win::app_index::start_menu_dirs();
                match zr_win::app_index::scan_start_menu(user.as_deref(), common.as_deref()) {
                    Ok(stats) => {
                        let entries = app_entries_from_records(&stats.records, pinyin_enabled);
                        let indexed = entries.len();
                        index.replace(entries);
                        logging::info(
                            "app-index",
                            &format!(
                                "lnk_files={} parsed={} invalid={} skipped_uninstall={} duplicates={} indexed={} elapsed={}ms",
                                stats.lnk_files,
                                stats.parsed,
                                stats.invalid,
                                stats.skipped_uninstall,
                                stats.duplicates,
                                indexed,
                                started.elapsed().as_millis()
                            ),
                        );
                    }
                    Err(err) => logging::warn("app-index", &format!("scan failed: {err}")),
                }
                // The scan thread is done with Shell COM; trim its shared DLL
                // pages from the process working set before waking waiters.
                match zr_win::system::trim_working_set() {
                    Ok(()) => logging::debug("app-index", "working set trimmed after scan"),
                    Err(err) => {
                        logging::warn("app-index", &format!("trim working set failed: {err}"))
                    }
                }
                index.ready.store(true, Ordering::SeqCst);
                // Notify the UI after `ready` is visible to the UI thread; the
                // window re-runs the active query (generation guarded).
                index.notify_ready();
            });
        if let Err(err) = spawn_result {
            logging::warn("app-index", &format!("failed to spawn index thread: {err}"));
            self.ready.store(true, Ordering::SeqCst);
            return false;
        }
        true
    }

    /// `true` once the lazy scan thread has finished (success or failure).
    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }

    pub fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn search(&self, query: &str, matcher: &mut FuzzyMatcher) -> Vec<ScoredItem> {
        let guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        search_apps(&guard, query, matcher)
    }

    /// M12/G3: (lowercased exe path -> icon source `.lnk`) pairs for the
    /// window-side icon cache; entries without a shortcut are skipped.
    pub fn icon_sources(&self) -> Vec<(String, PathBuf)> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(|entry| {
                entry
                    .icon_source
                    .clone()
                    .map(|src| (entry.path.to_string_lossy().to_lowercase(), src))
            })
            .collect()
    }
}

/// Builds index entries from platform records (pinyin computed once here).
pub fn app_entries_from_records(records: &[AppRecord], pinyin_enabled: bool) -> Vec<AppEntry> {
    records
        .iter()
        .map(|r| {
            AppEntry::new(r.name.clone(), r.path.clone(), pinyin_enabled)
                .with_icon_source(r.icon_source.clone())
        })
        .collect()
}

/// Adapts `Env` to the router's `RouteEnv` (`path_exists` uses the real FS).
struct EnvRoute<'a, E: Env>(&'a E);

impl<E: Env> RouteEnv for EnvRoute<'_, E> {
    fn env_var(&self, name: &str) -> Option<String> {
        self.0.var(name)
    }

    fn path_exists(&self, path: &Path) -> bool {
        path.exists()
    }
}

/// Owns platform services, config, the application index and the pin store.
pub struct Controller<S: ShellService, C: ClipboardService, E: Env, K: Clock, F: FileSearchService>
{
    shell: S,
    clipboard: C,
    env: E,
    clock: K,
    everything: Option<F>,
    config: Config,
    index: AppIndex,
    matcher: FuzzyMatcher,
    next_cmd_seq: u64,
    pins: PinStore,
    pins_path: PathBuf,
}

impl<S, C, E, K, F> Controller<S, C, E, K, F>
where
    S: ShellService,
    C: ClipboardService,
    E: Env,
    K: Clock,
    F: FileSearchService,
{
    pub fn new(
        shell: S,
        clipboard: C,
        env: E,
        clock: K,
        config: Config,
        index: AppIndex,
        everything: Option<F>,
    ) -> Self {
        Self {
            shell,
            clipboard,
            env,
            clock,
            everything,
            config,
            index,
            matcher: FuzzyMatcher::new(),
            next_cmd_seq: 1,
            pins: PinStore::new(),
            pins_path: PathBuf::from("pinned.toml"),
        }
    }

    /// Attaches the persisted pin store (M6/D3); used once at wiring time.
    pub fn with_pins(mut self, pins: PinStore, pins_path: PathBuf) -> Self {
        self.pins = pins;
        self.pins_path = pins_path;
        self
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn set_config(&mut self, config: Config) {
        let old_regex = self.config.search.mode == zr_core::config::SearchMode::Regex;
        let new_regex = config.search.mode == zr_core::config::SearchMode::Regex;
        self.config = config;
        if old_regex != new_regex
            && let Some(service) = self.everything.as_mut()
        {
            service.set_regex(new_regex);
        }
    }

    pub fn env(&self) -> &E {
        &self.env
    }

    pub fn shell(&self) -> &S {
        &self.shell
    }

    pub fn clipboard(&self) -> &C {
        &self.clipboard
    }

    pub fn index(&self) -> &AppIndex {
        &self.index
    }

    /// Routes `input` using the injected environment and the real filesystem.
    pub fn route(&self, input: &str) -> Route {
        router::route_with(input, &EnvRoute(&self.env))
    }

    /// Searches the application index (tier input preserved, truncated to the
    /// caller-provided `limit`). The first call triggers the lazy index build.
    pub fn search_apps(&mut self, query: &str, limit: usize) -> Vec<ScoredItem> {
        self.index.ensure_started(self.config.search.pinyin);
        let started = Instant::now();
        let mut apps = self.index.search(query, &mut self.matcher);
        apps.truncate(limit);
        let elapsed_ms = started.elapsed().as_millis();
        logging::debug(
            "search",
            &format!(
                "apps query='{query}' matches={} elapsed={elapsed_ms}ms at {}",
                apps.len(),
                self.clock.now_unix_millis()
            ),
        );
        apps
    }

    /// Runs the Everything file query (silent `Unavailable`). `limit == 0`
    /// falls back to `everything.max_results`; larger limits come from the
    /// M6/D1 expansion re-query path (AppCore computes the budget).
    pub fn search_files(
        &mut self,
        query: &str,
        generation: u64,
        limit: usize,
    ) -> Result<Vec<PathBuf>, FileSearchError> {
        if !self.config.everything.enabled {
            return Ok(Vec::new());
        }
        let max_results = self.file_budget(limit);
        if max_results == 0 || query.is_empty() {
            return Ok(Vec::new());
        }
        let started = Instant::now();
        let result = match self.everything.as_mut() {
            Some(service) => service.search(query, max_results),
            None => Err(FileSearchError::Unavailable),
        };
        match &result {
            Ok(paths) => logging::debug(
                "everything",
                &format!(
                    "query='{query}' gen={generation} files={} elapsed={}ms at {}",
                    paths.len(),
                    started.elapsed().as_millis(),
                    self.clock.now_unix_millis()
                ),
            ),
            Err(FileSearchError::Unavailable) => {}
            Err(FileSearchError::Query(msg)) => logging::debug(
                "everything",
                &format!("query='{query}' gen={generation} rejected: {msg}"),
            ),
        }
        result.map(|paths| paths.into_iter().take(max_results).collect())
    }

    /// Effective Everything provider budget: explicit `limit` (clamped to the
    /// hard cap) when given, otherwise the configured initial value.
    fn file_budget(&self, limit: usize) -> usize {
        if limit == 0 {
            self.config.everything.max_results
        } else {
            limit.min(zr_core::config::RESULT_HARD_CAP)
        }
    }

    /// Starts the Everything file query without blocking the UI thread.
    /// Returns `None` when file search is disabled/empty (caller treats it as
    /// an empty file result set). `limit == 0` falls back to config.
    pub fn search_files_async(
        &mut self,
        query: &str,
        generation: u64,
        limit: usize,
    ) -> Option<Receiver<Result<Vec<PathBuf>, FileSearchError>>> {
        if !self.config.everything.enabled {
            return None;
        }
        let max_results = self.file_budget(limit);
        if max_results == 0 || query.is_empty() {
            return None;
        }
        logging::debug(
            "everything",
            &format!("async query='{query}' gen={generation} max={max_results} started"),
        );
        let rx = match self.everything.as_mut() {
            Some(service) => service.search_async(query, max_results),
            None => {
                let (tx, rx) = std::sync::mpsc::channel();
                let _ = tx.send(Err(FileSearchError::Unavailable));
                rx
            }
        };
        Some(rx)
    }

    /// Moves `path` to the Recycle Bin via the shell service.
    pub fn recycle_path(&mut self, path: &Path) -> Result<(), String> {
        self.shell.move_to_recycle_bin(path)
    }

    /// Reveals `path` in Explorer via the shell service (M7/T2).
    pub fn reveal_path(&mut self, path: &Path) -> Result<(), String> {
        self.shell.reveal(path)
    }

    /// Writes plain text to the clipboard.
    pub fn copy_text(&mut self, text: &str) -> Result<(), String> {
        self.clipboard.write_text(text)
    }

    /// Merges app matches and file paths into final rows under the M6 tiering
    /// rules, hoisting pinned rows and truncating to the display `limit`.
    pub fn merge_rows(
        &mut self,
        query: &str,
        apps: Vec<ScoredItem>,
        file_paths: &[PathBuf],
        limit: usize,
    ) -> Vec<RankedRow> {
        let files: Vec<FileEntry> = file_paths
            .iter()
            .cloned()
            .map(FileEntry::from_path)
            .collect();
        let file_items: Vec<ResultItem> = to_result_items(&files, limit);
        // M31: query-time throwaway pinyin for CJK file names — strict gate
        // (config on + pure ASCII-letter query), capped row budget, nothing
        // cached across queries.
        let py_on =
            self.config.search.pinyin && zr_core::provider::files::pinyin_query_eligible(query);
        let matched: Vec<rank::FileMatch> = file_items
            .into_iter()
            .enumerate()
            .map(|(i, item)| {
                let pinyin = if py_on && i < zr_core::provider::files::FILE_PINYIN_MAX_ROWS {
                    zr_core::provider::files::file_pinyin_hit(&item.title, query, &mut self.matcher)
                } else {
                    None
                };
                rank::FileMatch { item, pinyin }
            })
            .collect();
        rank::merge_pinyin(query, apps, matched, &self.pins, limit)
    }

    /// Live pin store (M6/D3).
    pub fn pins(&self) -> &PinStore {
        &self.pins
    }

    pub fn pins_mut(&mut self) -> &mut PinStore {
        &mut self.pins
    }

    pub fn pins_path(&self) -> &Path {
        &self.pins_path
    }

    /// Persists the pin store; failures are logged (warn) and never pop a
    /// dialog nor revert the in-memory state (spec: 写失败仅 warn 日志).
    pub fn save_pins(&mut self) {
        if let Err(err) = self.pins.save(&self.pins_path) {
            logging::warn("pins", &err);
        }
    }

    /// Executes a row action via the platform services.
    pub fn execute(&mut self, action: &Action) -> Result<(), String> {
        match action {
            Action::LaunchApp { path } | Action::OpenPath { path } | Action::OpenFile { path } => {
                self.shell.open(path)
            }
            Action::OpenUrl { url } => self.shell.open_url(url),
            Action::CopyText(text) => self.clipboard.write_text(text),
            Action::RunCommand { script } => self.run_script(script),
            // Expansion rows are intercepted by `AppCore` before execution.
            Action::ShowMore { .. } | Action::ShowAll => Ok(()),
            Action::None => Ok(()),
        }
    }

    /// M12/G5: opens `file` with `general.editor_path` (read fresh from the
    /// live config so hot reload applies without a restart).
    pub fn edit_file(&mut self, file: &Path) -> Result<(), String> {
        let editor = PathBuf::from(self.config.general.editor_path.as_str());
        self.shell.edit(file, &editor)
    }

    /// Executes a `>` command script per `config.cmd`.
    pub fn run_script(&mut self, script: &str) -> Result<(), String> {
        let configured = self.config.cmd.working_dir.trim().to_string();
        let working_dir_config = if !configured.is_empty()
            && !config::is_rooted_working_dir(&configured)
        {
            logging::warn(
                "cmd",
                &format!(
                    "cmd.working_dir '{configured}' is not rooted; falling back to %USERPROFILE%"
                ),
            );
            String::new()
        } else {
            configured
        };
        let env_route = EnvRoute(&self.env);
        let plan = cmd::plan(
            script,
            self.config.cmd.show_console,
            self.config.cmd.allow_multiline,
            self.config.cmd.pause_on_exit,
            &working_dir_config,
            &self.config.cmd.executable,
            &self.config.cmd.arguments,
            &env_route,
        )
        .map_err(|e| format!("command plan error: {e:?}"))?;
        logging::debug(
            "cmd",
            &format!(
                "plan multiline={} use_temp={} show_console={} workdir={} shell={} prefix={:?}",
                plan.multiline,
                plan.use_temp_script,
                plan.show_console,
                plan.working_dir.display(),
                plan.executable,
                plan.arguments
            ),
        );
        if plan.use_temp_script {
            let seq = self.next_cmd_seq;
            self.next_cmd_seq = self.next_cmd_seq.saturating_add(1);
            let path = cmd::temp_script_path(&self.env.temp_dir(), self.env.process_id(), seq);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create temp script dir: {e}"))?;
            }
            let (bytes, used_fallback) = zr_win::shell::encode_cmd_script(&plan.script);
            if used_fallback {
                logging::warn(
                    "cmd",
                    "temp script contains characters outside the OEM code page; using chcp 65001 + UTF-8",
                );
            }
            std::fs::write(&path, bytes)
                .map_err(|e| format!("failed to write temp script '{}': {e}", path.display()))?;
            let args = match cmd::build_args(&plan, Some(&path)) {
                Ok(args) => args,
                Err(err) => {
                    let _ = std::fs::remove_file(&path);
                    return Err(format!("command args error: {err:?}"));
                }
            };
            if let Err(err) = self.shell.run_command(
                &plan.executable,
                &args,
                &plan.working_dir,
                plan.show_console,
                Some(&path),
            ) {
                let _ = std::fs::remove_file(&path);
                return Err(err);
            }
            Ok(())
        } else {
            let args =
                cmd::build_args(&plan, None).map_err(|e| format!("command args error: {e:?}"))?;
            self.shell.run_command(
                &plan.executable,
                &args,
                &plan.working_dir,
                plan.show_console,
                None,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use zr_core::model::ItemSource;

    struct MockShell {
        opened: Vec<PathBuf>,
        urls: Vec<String>,
        commands: Vec<(String, Vec<String>, PathBuf, bool)>,
        temp_scripts: Vec<Option<PathBuf>>,
        recycled: Vec<PathBuf>,
        fail: bool,
    }

    impl ShellService for MockShell {
        fn open(&mut self, path: &Path) -> Result<(), String> {
            if self.fail {
                return Err("open failed".to_string());
            }
            self.opened.push(path.to_path_buf());
            Ok(())
        }
        fn open_url(&mut self, url: &str) -> Result<(), String> {
            if self.fail {
                return Err("open failed".to_string());
            }
            self.urls.push(url.to_string());
            Ok(())
        }
        fn reveal(&mut self, path: &Path) -> Result<(), String> {
            if self.fail {
                return Err("reveal failed".to_string());
            }
            self.opened.push(path.to_path_buf());
            Ok(())
        }
        fn run_command(
            &mut self,
            program: &str,
            args: &[String],
            working_dir: &Path,
            show_console: bool,
            temp_script: Option<&Path>,
        ) -> Result<(), String> {
            if self.fail {
                return Err("run failed".to_string());
            }
            self.commands.push((
                program.to_string(),
                args.to_vec(),
                working_dir.to_path_buf(),
                show_console,
            ));
            self.temp_scripts.push(temp_script.map(Path::to_path_buf));
            Ok(())
        }
        fn move_to_recycle_bin(&mut self, path: &Path) -> Result<(), String> {
            self.recycled.push(path.to_path_buf());
            Ok(())
        }
        fn edit(&mut self, file: &Path, editor: &Path) -> Result<(), String> {
            if self.fail {
                return Err("edit failed".to_string());
            }
            self.commands.push((
                editor.to_string_lossy().into_owned(),
                vec![file.to_string_lossy().into_owned()],
                PathBuf::new(),
                false,
            ));
            Ok(())
        }
    }

    struct MockClipboard {
        text: Option<String>,
        fail: bool,
    }

    impl ClipboardService for MockClipboard {
        fn read_text(&mut self) -> Result<String, String> {
            self.text.clone().ok_or_else(|| "empty".to_string())
        }
        fn write_text(&mut self, text: &str) -> Result<(), String> {
            if self.fail {
                return Err("clipboard failed".to_string());
            }
            self.text = Some(text.to_string());
            Ok(())
        }
    }

    struct MockEnv {
        vars: HashMap<String, String>,
        temp: PathBuf,
        pid: u32,
    }

    impl Env for MockEnv {
        fn var(&self, name: &str) -> Option<String> {
            self.vars.get(name).cloned()
        }
        fn temp_dir(&self) -> PathBuf {
            self.temp.clone()
        }
        fn current_exe(&self) -> Result<PathBuf, String> {
            Ok(PathBuf::from(r"C:\ZeroLaunch\zerolaunch.exe"))
        }
        fn process_id(&self) -> u32 {
            self.pid
        }
    }

    struct MockClock;

    impl Clock for MockClock {
        fn now_unix_millis(&self) -> u64 {
            1_700_000_000_000
        }
    }

    struct FakeFiles {
        result: Option<Vec<PathBuf>>,
        unavailable: bool,
    }

    impl FileSearchService for FakeFiles {
        fn probe(&mut self) -> bool {
            !self.unavailable
        }
        fn search(
            &mut self,
            _query: &str,
            max_results: usize,
        ) -> Result<Vec<PathBuf>, FileSearchError> {
            if self.unavailable {
                return Err(FileSearchError::Unavailable);
            }
            Ok(self
                .result
                .clone()
                .unwrap_or_default()
                .into_iter()
                .take(max_results)
                .collect())
        }
    }

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zerolaunch-controller-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp root");
        dir
    }

    fn make_controller(
        shell: MockShell,
        clipboard: MockClipboard,
        env: MockEnv,
        config: Config,
        files: Option<FakeFiles>,
    ) -> Controller<MockShell, MockClipboard, MockEnv, MockClock, FakeFiles> {
        Controller::new(
            shell,
            clipboard,
            env,
            MockClock,
            config,
            AppIndex::new(),
            files,
        )
        .with_pins(
            zr_core::pins::PinStore::new(),
            PathBuf::from("unused-in-test-pinned.toml"),
        )
    }

    fn default_env(root: &Path) -> MockEnv {
        let mut vars = HashMap::new();
        vars.insert("USERPROFILE".to_string(), r"C:\Users\tester".to_string());
        MockEnv {
            vars,
            temp: root.join("temp"),
            pid: 4321,
        }
    }

    fn no_shell() -> MockShell {
        MockShell {
            opened: Vec::new(),
            urls: Vec::new(),
            commands: Vec::new(),
            temp_scripts: Vec::new(),
            recycled: Vec::new(),
            fail: false,
        }
    }

    fn no_clip() -> MockClipboard {
        MockClipboard {
            text: None,
            fail: false,
        }
    }

    #[test]
    fn m14j7_edit_file_reads_hot_reloaded_editor_path_live() {
        // M14/J7 (user round-9: after an editor_path config change "用文本编辑
        // 打开" still opened notepad): `edit_file` must consume the LIVE
        // controller config, so the hot-reload path (`set_config`) reaches the
        // very next call — no restart, no startup snapshot.
        let root = temp_root("m14j7");
        let env = default_env(&root);
        let mut config = Config::default();
        config.general.editor_path = r"C:\Tools\first-editor.exe".to_string();
        let mut c = make_controller(no_shell(), no_clip(), env, config, None);
        let file = Path::new(r"C:\tmp\note.txt");
        c.edit_file(file).expect("first edit");
        assert_eq!(c.shell().commands.len(), 1);
        assert_eq!(c.shell().commands[0].0, r"C:\Tools\first-editor.exe");
        // Hot reload: the same consumption path AppHost uses after a poll.
        let mut reloaded = c.config().clone();
        reloaded.general.editor_path = r"C:\Tools\second-editor.exe".to_string();
        c.set_config(reloaded);
        c.edit_file(file).expect("second edit");
        assert_eq!(c.shell().commands.len(), 2);
        assert_eq!(
            c.shell().commands[1].0,
            r"C:\Tools\second-editor.exe",
            "M14/J7: editor must switch without restart"
        );
        assert_eq!(
            c.shell().commands[1].1,
            vec![r"C:\tmp\note.txt".to_string()],
            "the file argument stays the row target"
        );
    }

    #[test]
    fn single_line_command_uses_userprofile_by_default() {
        let root = temp_root("cmd-single");
        let env = default_env(&root);
        let mut c = make_controller(no_shell(), no_clip(), env, Config::default(), None);
        c.run_script("echo hi").expect("run script");
        let commands = &c.shell().commands;
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].0, "cmd.exe");
        assert_eq!(commands[0].1, vec!["/c".to_string(), "echo hi".to_string()]);
        assert_eq!(commands[0].2, PathBuf::from(r"C:\Users\tester"));
        assert!(commands[0].3);
        // No temp script directory is created for single-line commands.
        assert!(!root.join("temp").join("ZeroLaunch").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn single_line_command_never_marks_same_shaped_path_as_temp_script() {
        let root = temp_root("cmd-shape");
        let env = default_env(&root);
        let script_dir = root.join("temp").join("ZeroLaunch");
        std::fs::create_dir_all(&script_dir).expect("create script dir");
        let user_file = script_dir.join("cmd-4321-1.cmd");
        std::fs::write(&user_file, "@exit /b 0").expect("write user file");
        let script = format!("\"\"{}\"\"", user_file.display());
        let mut c = make_controller(no_shell(), no_clip(), env, Config::default(), None);
        c.run_script(&script).expect("run single-line");
        let commands = &c.shell().commands;
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].1, vec!["/c".to_string(), script]);
        // The user's file is never handed to the shell as a temp script, so
        // no post-exit cleanup can delete it.
        assert_eq!(c.shell().temp_scripts, vec![None]);
        assert!(user_file.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn multiline_script_writes_temp_file_and_passes_double_quoted_arg() {
        let root = temp_root("cmd-multi");
        let env = default_env(&root);
        let mut c = make_controller(no_shell(), no_clip(), env, Config::default(), None);
        c.run_script("echo a\r\necho b").expect("run script");
        let temp_file = root.join("temp").join("ZeroLaunch").join("cmd-4321-1.cmd");
        assert!(temp_file.exists(), "temp script should exist");
        let content = std::fs::read_to_string(&temp_file).expect("read temp script");
        assert_eq!(content, "echo a\r\necho b\r\n");
        let commands = &c.shell().commands;
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].1[0], "/c");
        assert_eq!(commands[0].1[1], format!("\"\"{}\"\"", temp_file.display()));
        assert_eq!(commands[0].2, PathBuf::from(r"C:\Users\tester"));
        assert_eq!(c.shell().temp_scripts, vec![Some(temp_file.clone())]);
        // Next multiline script increments the sequence number.
        c.run_script("echo c\necho d").expect("second script");
        assert!(
            root.join("temp")
                .join("ZeroLaunch")
                .join("cmd-4321-2.cmd")
                .exists()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn multiline_chinese_script_uses_oem_encoding_when_possible() {
        let root = temp_root("cmd-multi-cn");
        let env = default_env(&root);
        let mut c = make_controller(no_shell(), no_clip(), env, Config::default(), None);
        c.run_script("echo 中文测试\necho 第二行").expect("run");
        let temp_file = root.join("temp").join("ZeroLaunch").join("cmd-4321-1.cmd");
        let bytes = std::fs::read(&temp_file).expect("read bytes");
        if zr_win::shell::oem_codepage() == 936 {
            assert!(
                zr_win::shell::decode_oem(&bytes)
                    .as_deref()
                    .is_some_and(|s| s.contains("中文测试") && s.contains("第二行")),
                "OEM decode must preserve Chinese text"
            );
        } else {
            assert!(
                zr_win::shell::decode_oem(&bytes)
                    .as_deref()
                    .is_some_and(|s| s.contains("中文测试")),
                "non-UTF8 OEM encoding expected, fallback is UTF-8 chcp"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn multiline_disabled_returns_plan_error() {
        let root = temp_root("cmd-multi-off");
        let env = default_env(&root);
        let mut config = Config::default();
        config.cmd.allow_multiline = false;
        let mut c = make_controller(no_shell(), no_clip(), env, config, None);
        let err = c.run_script("echo a\necho b").expect_err("must fail");
        assert!(err.contains("MultilineDisabled"), "unexpected error: {err}");
        assert!(!root.join("temp").join("ZeroLaunch").exists());
        assert!(c.shell().commands.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn working_dir_config_is_honored_and_relative_falls_back() {
        let root = temp_root("cmd-cwd");
        let env = default_env(&root);
        let mut config = Config::default();
        config.cmd.working_dir = r"D:\".to_string();
        let mut c = make_controller(no_shell(), no_clip(), env, config, None);
        c.run_script("cd").expect("run");
        assert_eq!(c.shell().commands[0].2, PathBuf::from(r"D:\"));

        let mut cfg = c.config().clone();
        cfg.cmd.working_dir = r"relative\dir".to_string();
        c.set_config(cfg);
        c.run_script("cd").expect("run fallback");
        assert_eq!(c.shell().commands[1].2, PathBuf::from(r"C:\Users\tester"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn show_console_false_is_forwarded() {
        let root = temp_root("cmd-console");
        let env = default_env(&root);
        let mut config = Config::default();
        config.cmd.show_console = false;
        let mut c = make_controller(no_shell(), no_clip(), env, config, None);
        c.run_script("echo hi").expect("run");
        assert!(!c.shell().commands[0].3);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn execute_open_copy_and_recycle_actions() {
        let root = temp_root("actions");
        let env = default_env(&root);
        let mut c = make_controller(no_shell(), no_clip(), env, Config::default(), None);
        let path = root.join("a b").join("file.txt");
        c.execute(&Action::OpenPath { path: path.clone() })
            .expect("open");
        c.execute(&Action::CopyText("14".to_string()))
            .expect("copy");
        c.execute(&Action::None).expect("none");
        assert_eq!(c.shell().opened, vec![path.clone()]);
        assert_eq!(c.clipboard().text.as_deref(), Some("14"));
        let mut clip = no_clip();
        clip.write_text("x").expect("clipboard write");
        assert_eq!(clip.read_text().expect("clipboard read"), "x");
        c.execute(&Action::RunCommand {
            script: "echo z".to_string(),
        })
        .expect("run command");
        assert_eq!(c.shell().commands.len(), 1);
        let mut shell = no_shell();
        shell.move_to_recycle_bin(&path).expect("mock recycle");
        assert_eq!(shell.recycled, vec![path]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn execute_failure_is_propagated() {
        let root = temp_root("actions-fail");
        let env = default_env(&root);
        let mut shell = no_shell();
        shell.fail = true;
        let mut c = make_controller(shell, no_clip(), env, Config::default(), None);
        let err = c
            .execute(&Action::OpenPath {
                path: PathBuf::from(r"C:\x"),
            })
            .expect_err("open must fail");
        assert!(err.contains("open failed"), "unexpected: {err}");
        let err = c
            .execute(&Action::RunCommand {
                script: "echo hi".to_string(),
            })
            .expect_err("run must fail");
        assert!(err.contains("run failed"), "unexpected: {err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn search_files_respects_enabled_and_max_results() {
        let root = temp_root("files");
        let env = default_env(&root);
        let files = FakeFiles {
            result: Some(vec![
                PathBuf::from(r"C:\tmp\a.txt"),
                PathBuf::from(r"C:\tmp\b.txt"),
                PathBuf::from(r"C:\tmp\c.txt"),
            ]),
            unavailable: false,
        };
        let mut config = Config::default();
        config.everything.max_results = 2;
        let mut c = make_controller(no_shell(), no_clip(), env, config, Some(files));
        let paths = c.search_files("txt", 7, 0).expect("search");
        assert_eq!(paths.len(), 2);

        c.set_config({
            let mut cfg = c.config().clone();
            cfg.everything.enabled = false;
            cfg
        });
        let paths = c.search_files("txt", 8, 0).expect("disabled ok");
        assert!(paths.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unavailable_files_degrade_to_empty_ok() {
        let root = temp_root("files-down");
        let env = default_env(&root);
        let files = FakeFiles {
            result: None,
            unavailable: true,
        };
        let mut c = make_controller(no_shell(), no_clip(), env, Config::default(), Some(files));
        assert_eq!(c.search_files("x", 1, 0), Err(FileSearchError::Unavailable));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn file_budget_follows_explicit_limit_and_config_default() {
        let root = temp_root("file-budget");
        let env = default_env(&root);
        let files = FakeFiles {
            result: Some(
                (0..10)
                    .map(|i| PathBuf::from(format!(r"C:\tmp\f{i}.txt")))
                    .collect(),
            ),
            unavailable: false,
        };
        let mut config = Config::default();
        config.everything.max_results = 2;
        let mut c = make_controller(no_shell(), no_clip(), env, config, Some(files));
        // limit == 0 falls back to the configured initial budget.
        assert_eq!(c.search_files("f", 1, 0).expect("cfg").len(), 2);
        // An explicit expansion limit passes through (M6/D1 re-query path).
        assert_eq!(c.search_files("f", 2, 7).expect("expanded").len(), 7);
        // Hard cap clamp: everything above RESULT_HARD_CAP is cut to the cap
        // (only 10 fixtures exist here, so len()==10 proves no error).
        assert_eq!(c.search_files("f", 3, 5000).expect("capped").len(), 10);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn routes_use_environment_and_real_paths() {
        let root = temp_root("route");
        let env = default_env(&root);
        let c = make_controller(no_shell(), no_clip(), env, Config::default(), None);
        assert_eq!(c.route(""), Route::Empty);
        assert!(matches!(c.route(">echo hi"), Route::Command { .. }));
        assert!(matches!(c.route("1+2*3"), Route::Calc { .. }));
        let existing = root.join("exists.txt");
        std::fs::write(&existing, b"x").expect("write");
        let input = format!("\"{}\"", existing.display());
        assert!(matches!(c.route(&input), Route::OpenPath { .. }));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m30_routes_web_targets_and_executes_open_url() {
        let root = temp_root("m30route");
        let env = default_env(&root);
        let mut c = make_controller(no_shell(), no_clip(), env, Config::default(), None);
        assert_eq!(
            c.route("http://baidu.com"),
            Route::Web {
                url: "http://baidu.com".to_string(),
                display: "baidu.com".to_string()
            }
        );
        assert!(matches!(c.route("baidu.com"), Route::Web { .. }));
        assert!(matches!(c.route("user@example.com"), Route::Web { .. }));
        // Misses keep their pre-M30 fate.
        assert!(matches!(c.route("1.2.3"), Route::Search { .. }));
        c.execute(&Action::OpenUrl {
            url: "https://baidu.com".to_string(),
        })
        .expect("mock open_url");
        assert_eq!(c.shell().urls, vec!["https://baidu.com".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m31_merge_rows_uplifts_cjk_file_names_with_pinyin() {
        let root = temp_root("m31merge");
        let env = default_env(&root);
        let mut cfg = Config::default();
        let mut c = make_controller(no_shell(), no_clip(), env, cfg.clone(), None);
        // Feed order puts the CJK name LAST: without uplift it stays a Fuzzy
        // row behind report.pdf, so the disabled branch is genuinely
        // distinguishable from the uplifted order asserted below.
        let files = vec![
            std::path::PathBuf::from(r"D:\docs\wbp-notes.txt"),
            std::path::PathBuf::from(r"D:\docs\report.pdf"),
            std::path::PathBuf::from(r"D:\docs\我不配.docx"),
        ];
        let rows = c.merge_rows("wbp", vec![], &files, 50);
        let titles: Vec<&str> = rows.iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(
            titles,
            vec!["wbp-notes.txt", "我不配.docx", "report.pdf"],
            "literal contains first, pinyin-uplifted CJK second, plain fuzzy last"
        );
        assert_eq!(rows[1].highlights, vec![0, 1, 2], "CJK glyphs highlighted");
        // pinyin=false keeps the old shape (no uplift): provider seq order inside
        // the Fuzzy tier => report.pdf returns to position 1, CJK row last.
        cfg.search.pinyin = false;
        let root2 = temp_root("m31off");
        let mut c2 = make_controller(no_shell(), no_clip(), default_env(&root2), cfg, None);
        let rows2 = c2.merge_rows("wbp", vec![], &files, 50);
        let titles2: Vec<&str> = rows2.iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(
            titles2,
            vec!["wbp-notes.txt", "report.pdf", "我不配.docx"],
            "no uplift when disabled"
        );
        assert!(
            rows2[2].highlights.is_empty(),
            "CJK row keeps no marks when disabled"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root2);
    }

    #[test]
    fn app_entries_from_records_builds_matches() {
        let records = vec![AppRecord {
            name: "Notepad".to_string(),
            path: PathBuf::from(r"C:\Windows\notepad.exe"),
            icon_source: None,
        }];
        let entries = app_entries_from_records(&records, false);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].pinyin.is_none());
        let entries = app_entries_from_records(&records, true);
        assert!(entries[0].pinyin.is_some());
    }

    #[test]
    fn lazy_index_build_is_claimed_only_once() {
        let index = AppIndex::new();
        assert!(!index.is_ready());
        assert!(index.claim_start());
        assert!(!index.claim_start());
    }

    #[test]
    fn index_search_matches_name_and_pinyin() {
        let index = AppIndex::new();
        assert!(index.is_empty());
        index.replace(vec![
            AppEntry::new("微信", r"C:\Apps\WeChat.exe", true),
            AppEntry::new("Notepad", r"C:\Windows\notepad.exe", true),
        ]);
        assert_eq!(index.len(), 2);
        let mut matcher = FuzzyMatcher::new();
        assert_eq!(index.search("weixin", &mut matcher).len(), 1);
        assert_eq!(index.search("wx", &mut matcher).len(), 1);
        assert_eq!(index.search("微信", &mut matcher).len(), 1);
        assert_eq!(index.search("note", &mut matcher)[0].item.title, "Notepad");
        assert!(index.search("zzzz", &mut matcher).is_empty());
    }

    #[test]
    fn merged_rows_order_apps_before_files() {
        let root = temp_root("merge");
        let env = default_env(&root);
        let mut c = make_controller(no_shell(), no_clip(), env, Config::default(), None);
        let apps = vec![ScoredItem {
            item: ResultItem {
                title: "Alpha".to_string(),
                subtitle: r"C:\Alpha.exe".to_string(),
                source: ItemSource::App,
                action: Action::LaunchApp {
                    path: PathBuf::from(r"C:\Alpha.exe"),
                },
            },
            score: 10,
            highlights: vec![0],
            pinyin_hit: false,
        }];
        // Query "zz" keeps every row in the Fuzzy tier (M5 order preserved).
        let rows = c.merge_rows(
            "zz",
            apps,
            &[
                PathBuf::from(r"C:\tmp\a.txt"),
                PathBuf::from(r"C:\tmp\b.txt"),
            ],
            50,
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].item.title, "Alpha");
        assert_eq!(rows[1].item.title, "a.txt");
        assert_eq!(rows[1].item.source, ItemSource::File);
        assert_eq!(rows[0].highlights, vec![0]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
