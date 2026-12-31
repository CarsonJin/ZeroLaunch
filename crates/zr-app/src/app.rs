//! UI-independent application state machine (route → rows → action, history,
//! generation-guarded async file results, hide-time memory release).

// The full dropdown UI is M3; M2 wires and unit-tests this state machine.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use zr_core::config::{RESULT_HARD_CAP, next_expanded_limit};
use zr_core::history::{HistoryState, PopupInput};
use zr_core::i18n::I18n;
use zr_core::model::{Action, ItemSource, ResultItem};
use zr_core::platform::{
    ClipboardService, Clock, Env, FileSearchError, FileSearchService, ShellService,
};
use zr_core::provider::cmd;
use zr_core::provider::expr;
use zr_core::router::Route;
use zr_core::search::rank::{RankedRow, ScoredItem};

use crate::controller::Controller;
use crate::logging;
use zr_win::window::RowTarget;

type AsyncFileResult = Option<(u64, Result<Vec<PathBuf>, FileSearchError>, Instant)>;
type WaitJob = (
    u64,
    Receiver<Result<Vec<PathBuf>, FileSearchError>>,
    Instant,
);

#[cfg(test)]
static WAITER_SPAWNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Publishes an async result into the single-slot mailbox, comparing
/// generations while holding the lock so an out-of-order older response can
/// never overwrite a newer one.
fn publish_async_result(
    slot: &Arc<Mutex<AsyncFileResult>>,
    generation: u64,
    result: Result<Vec<PathBuf>, FileSearchError>,
    started: Instant,
) -> bool {
    let Ok(mut guard) = slot.lock() else {
        return false;
    };
    let newer = match guard.as_ref() {
        None => true,
        Some((current, _, _)) => generation >= *current,
    };
    if newer {
        *guard = Some((generation, result, started));
    }
    newer
}

struct PendingFiles {
    generation: u64,
    rx: Receiver<Result<Vec<PathBuf>, FileSearchError>>,
    started: Instant,
}

/// M9/E4: stable identity of a result row (source + titles; paths are
/// normalized through their lossy string to survive rebuilds).
type RowIdentity = (zr_core::model::ItemSource, String, String);

fn row_identity(row: &RankedRow) -> RowIdentity {
    (
        row.item.source,
        row.item.title.clone(),
        row.item.subtitle.clone(),
    )
}

/// M9/E4: reorder freshly merged rows so the frozen expansion prefix keeps
/// its old indices; the remaining (new) rows keep their ranked order and are
/// appended after the prefix. Identities gone from the new list (deleted or
/// no longer matching) are simply skipped. Pure function — unit-testable.
fn stable_order(rows: &mut Vec<RankedRow>, prefix: &[RowIdentity]) {
    if prefix.is_empty() {
        return;
    }
    let mut pool = std::mem::take(rows);
    let mut ordered = Vec::with_capacity(pool.len());
    for key in prefix {
        if let Some(pos) = pool.iter().position(|r| row_identity(r) == *key) {
            ordered.push(pool.remove(pos));
        }
    }
    ordered.append(&mut pool);
    *rows = ordered;
}

fn action_path(action: &Action) -> Option<&Path> {
    match action {
        Action::LaunchApp { path } | Action::OpenPath { path } | Action::OpenFile { path } => {
            Some(path.as_path())
        }
        _ => None,
    }
}

/// Result of activating a row in the UI: the action result plus whether the
/// popup should hide (successful launch/open/run hides; copy/failure stays).
#[derive(Debug, Clone)]
pub struct ActivationOutcome {
    pub result: Result<(), String>,
    pub hide: bool,
}

/// Context-menu availability for one row (plan §4.7, M6/D3 pin flags).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowContext {
    pub title: String,
    pub path: Option<PathBuf>,
    pub can_copy: bool,
    pub can_copy_path: bool,
    pub can_delete: bool,
    /// Pin menu item is enabled (apps/files/paths with a known path).
    pub can_pin: bool,
    /// Row is currently pinned (label switches to “取消置顶”).
    pub is_pinned: bool,
    /// “打开所在位置” menu item is enabled (M7/T2: file/path rows only; app
    /// rows point at Start-Menu `.lnk` stores whose folder is meaningless to
    /// the user, so they are deliberately grayed out).
    pub can_reveal: bool,
    /// M12/G5: “用文本编辑打开” menu item is enabled — file/path rows whose
    /// path is an existing FILE (directories and app rows stay grayed out).
    pub can_edit: bool,
}

/// Application state for the (M3) UI layer.
pub struct AppCore<S, C, E, K, F>
where
    S: ShellService,
    C: ClipboardService,
    E: Env,
    K: Clock,
    F: FileSearchService,
{
    controller: Controller<S, C, E, K, F>,
    i18n: I18n,
    history: HistoryState,
    rows: Vec<RankedRow>,
    selected: usize,
    generation: u64,
    current_apps: Vec<ScoredItem>,
    current_search: Option<(u64, String)>,
    current_files: Vec<PathBuf>,
    last_query_text: String,
    last_status: Option<String>,
    pending_files: Option<PendingFiles>,
    async_result: Arc<Mutex<AsyncFileResult>>,
    async_wake: Option<Arc<dyn Fn() + Send + Sync>>,
    waiter_tx: Option<Sender<WaitJob>>,
    /// Current progressive display limit (M6/D1); starts at
    /// `search.max_results` and doubles on “显示更多”.
    limit: usize,
    /// M9/E4: row identities frozen at the moment an expansion starts.
    /// While this is non-empty, every in-place rebuild re-places these rows
    /// at their OLD indices (new results append behind them) so the previous
    /// batch never shifts position — the window-layer scroll anchor only
    /// compensates per frame, the DATA layer must be stable (round-4: the
    /// anchor math was green but staged Everything results still re-sorted
    /// old rows out from under it). Cleared by any new input/show/hide.
    expansion_prefix: Vec<RowIdentity>,
    /// Missing pinned paths reported once per change (M6/D3 log duty).
    last_missing_pins: Vec<PathBuf>,
}

impl<S, C, E, K, F> AppCore<S, C, E, K, F>
where
    S: ShellService,
    C: ClipboardService,
    E: Env,
    K: Clock,
    F: FileSearchService,
{
    pub fn new(controller: Controller<S, C, E, K, F>, i18n: I18n) -> Self {
        let initial_limit = controller.config().search.max_results.max(1);
        Self {
            controller,
            i18n,
            history: HistoryState::new(),
            rows: Vec::new(),
            selected: 0,
            generation: 0,
            current_apps: Vec::new(),
            current_search: None,
            current_files: Vec::new(),
            last_query_text: String::new(),
            last_status: None,
            pending_files: None,
            async_result: Arc::new(Mutex::new(None)),
            async_wake: None,
            waiter_tx: None,
            limit: initial_limit,
            expansion_prefix: Vec::new(),
            last_missing_pins: Vec::new(),
        }
    }

    /// Installs the wake callback used by the async worker waiter thread
    /// (posts `WM_APP_RESULTS` to the UI window).
    pub fn set_async_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.async_wake = Some(wake);
    }

    /// Replaces the translator after a config/language hot reload.
    pub fn set_i18n(&mut self, i18n: I18n) {
        self.i18n = i18n;
    }

    /// Applies a hot-reloaded configuration to the underlying controller.
    /// The display limit re-syncs to the (possibly new) initial value.
    pub fn reload_config(&mut self, config: zr_core::config::Config) {
        self.controller.set_config(config);
        self.limit = self.initial_limit();
    }

    pub fn controller(&self) -> &Controller<S, C, E, K, F> {
        &self.controller
    }

    pub fn controller_mut(&mut self) -> &mut Controller<S, C, E, K, F> {
        &mut self.controller
    }

    pub fn i18n(&self) -> &I18n {
        &self.i18n
    }

    pub fn rows(&self) -> &[RankedRow] {
        &self.rows
    }

    #[cfg(test)]
    pub fn rows_capacity(&self) -> usize {
        self.rows.capacity()
    }

    #[cfg(test)]
    pub fn current_apps_capacity(&self) -> usize {
        self.current_apps.capacity()
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn last_status(&self) -> Option<&str> {
        self.last_status.as_deref()
    }

    pub fn last_query_text(&self) -> &str {
        &self.last_query_text
    }

    pub fn history(&self) -> &HistoryState {
        &self.history
    }

    /// Applies the configured history policy when the popup is shown.
    /// The display limit resets to `search.max_results` (M6/D1).
    pub fn on_popup_show(&mut self) -> PopupInput {
        let policy = self.controller.config().history.last_query;
        let input = self.history.begin_popup(policy);
        self.last_query_text = input.text.clone();
        self.selected = 0;
        self.limit = self.initial_limit();
        self.expansion_prefix.clear(); // M9/E4: a fresh summon is a fresh order
        input
    }

    fn initial_limit(&self) -> usize {
        self.controller.config().search.max_results.max(1)
    }

    /// Files provider budget: keep `everything.max_results` while the display
    /// limit sits at its initial value; on expansion re-queries take the
    /// larger of the two (M6/D1, clamped by the controller to the hard cap).
    fn files_limit(&self) -> usize {
        let configured = self.controller.config().everything.max_results;
        if self.limit > self.initial_limit() {
            self.limit.max(configured)
        } else {
            configured
        }
    }

    /// Processes new input: routes, builds rows and (synchronously in M2)
    /// applies file results guarded by the request generation.
    pub fn on_input(&mut self, input: &str) {
        self.history.record(input);
        self.last_query_text = input.to_string();
        self.last_status = None;
        self.selected = 0;
        self.limit = self.initial_limit();
        self.generation = self.generation.wrapping_add(1);
        self.pending_files = None;
        self.take_async_result();
        self.current_search = None;
        self.current_files.clear();
        self.expansion_prefix.clear(); // M9/E4
        let generation = self.generation;
        let route = self.controller.route(input);
        logging::debug("route", &format!("input={input:?} => {route:?}"));
        match route {
            Route::Empty => {
                self.clear_rows();
                self.current_apps.clear();
            }
            Route::CommandHint => {
                self.current_apps.clear();
                let title = self.i18n.t("hints.command_empty");
                self.set_single_hint(title, "", ItemSource::Command);
            }
            Route::Command { script } => {
                self.current_apps.clear();
                self.build_command_row(&script);
            }
            Route::OpenPath { path, display } => {
                self.current_apps.clear();
                let item = ResultItem {
                    title: display,
                    subtitle: self.i18n.t("hints.path_open"),
                    source: ItemSource::Path,
                    action: Action::OpenPath { path },
                };
                self.set_rows(vec![RankedRow {
                    item,
                    highlights: Vec::new(),
                    pinned: false,
                }]);
            }
            Route::Calc {
                expr: expression,
                value,
            } => {
                self.current_apps.clear();
                // M12/G2: the calc row's second line explains the Enter
                // action (Wox-style two-line layout reuses `hints.calc_copy`
                // instead of echoing the expression back).
                let mut item = expr::calc_result(&expression, value);
                item.subtitle = self.i18n.t("hints.calc_copy").to_string();
                self.set_rows(vec![RankedRow {
                    item,
                    highlights: Vec::new(),
                    pinned: false,
                }]);
            }
            Route::Web { url, display } => {
                // M30 + 追加令③: the row TITLE states the action and target
                // (i18n `{target}` template, single replace site — same shape
                // as about.version), the SUBTITLE carries the FULL open
                // target (bare domains show the completed https://… form), so
                // a user can never mistake the row for a local file open.
                // Row menu stays on the generic rules (Url rows have no
                // action_path → delete / copy-path / pin / reveal gray out).
                self.current_apps.clear();
                let is_mail = url.to_ascii_lowercase().starts_with("mailto:");
                let key = if is_mail {
                    "hints.url_open_mail"
                } else {
                    "hints.url_open_browser"
                };
                let title = self.i18n.t(key).replace("{target}", &display);
                let item = ResultItem {
                    title,
                    subtitle: url.clone(),
                    source: ItemSource::Url,
                    action: Action::OpenUrl { url },
                };
                self.set_rows(vec![RankedRow {
                    item,
                    highlights: Vec::new(),
                    pinned: false,
                }]);
            }
            Route::Search { query } => {
                let apps = self.controller.search_apps(&query, self.limit);
                self.current_apps = apps;
                self.current_search = Some((generation, query.clone()));
                self.start_file_search(&query, generation);
                self.log_missing_pins();
            }
        }
    }

    /// Re-runs the active search after the lazy app index finishes scanning
    /// (`WM_APP_INDEX_READY`). Guarded by the input generation; ignored when
    /// the popup was hidden or the input has moved to a non-search route.
    /// Returns `true` when rows were rebuilt.
    pub fn on_index_ready(&mut self) -> bool {
        let Some((generation, query)) = self.current_search.clone() else {
            return false;
        };
        if generation != self.generation || !self.controller.index().is_ready() {
            return false;
        }
        let apps = self.controller.search_apps(&query, self.limit);
        if generation != self.generation {
            return false;
        }
        self.current_apps = apps;
        let files = self.current_files.clone();
        self.rebuild_search_rows(&query, &files);
        logging::debug(
            "search",
            &format!(
                "index ready rerun query={query:?} gen={generation} apps={} rows={}",
                self.current_apps.len(),
                self.rows.len()
            ),
        );
        true
    }

    fn rebuild_search_rows(&mut self, query: &str, paths: &[PathBuf]) {
        let mut rows =
            self.controller
                .merge_rows(query, self.current_apps.clone(), paths, self.limit);
        if rows.is_empty() {
            let item = ResultItem::hint(self.i18n.t("hints.no_results"), "", ItemSource::App);
            rows.push(RankedRow {
                item,
                highlights: Vec::new(),
                pinned: false,
            });
            self.set_rows(rows);
            return;
        }
        stable_order(&mut rows, &self.expansion_prefix);
        self.append_expansion_rows(&mut rows);
        self.set_rows(rows);
    }

    /// Appends the M6/D1 virtual rows once the cap is hit: `[显示更多]` always
    /// (limit doubles), `[显示全部]` only while more budget remains beyond the
    /// doubled limit (hard cap = `RESULT_HARD_CAP`).
    fn append_expansion_rows(&mut self, rows: &mut Vec<RankedRow>) {
        if rows.len() < self.limit || self.limit >= RESULT_HARD_CAP {
            return;
        }
        let next = next_expanded_limit(self.limit);
        rows.push(RankedRow {
            item: ResultItem {
                title: self.i18n.t("row.show_more"),
                subtitle: String::new(),
                source: ItemSource::Expansion,
                action: Action::ShowMore { next_limit: next },
            },
            highlights: Vec::new(),
            pinned: false,
        });
        if next < RESULT_HARD_CAP {
            rows.push(RankedRow {
                item: ResultItem {
                    title: self.i18n.t("row.show_all"),
                    subtitle: String::new(),
                    source: ItemSource::Expansion,
                    action: Action::ShowAll,
                },
                highlights: Vec::new(),
                pinned: false,
            });
        }
    }

    /// Expands the current search to `new_limit` (M6/D1): re-queries apps
    /// locally with the bigger limit, re-runs the file query through the
    /// existing async chain (generation-guarded) and rebuilds rows.
    pub fn expand_to(&mut self, new_limit: usize) {
        let new_limit = new_limit.clamp(1, RESULT_HARD_CAP);
        let Some((_, query)) = self.current_search.clone() else {
            return;
        };
        if new_limit <= self.limit {
            return;
        }
        // M9/E4: freeze the current BATCH (non-virtual rows) before any
        // rebuild so both rebuild stages keep old indices.
        self.expansion_prefix = self
            .rows
            .iter()
            .filter(|row| row.item.source != ItemSource::Expansion)
            .map(row_identity)
            .collect();
        self.limit = new_limit;
        let apps = self.controller.search_apps(&query, self.limit);
        self.current_apps = apps;
        let files = self.current_files.clone();
        self.rebuild_search_rows(&query, &files);
        // Invalidate older in-flight file responses, then re-query with the
        // bigger limit through the same async mailbox path.
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.pending_files = None;
        self.take_async_result();
        self.current_search = Some((generation, query.clone()));
        self.start_file_search(&query, generation);
        logging::debug(
            "search",
            &format!(
                "expand query={query:?} limit={new_limit} rows={}",
                self.rows.len()
            ),
        );
        self.log_missing_pins();
    }

    /// Current display limit (assertion surface for tests).
    pub fn display_limit(&self) -> usize {
        self.limit
    }

    fn start_file_search(&mut self, query: &str, generation: u64) {
        let started = Instant::now();
        let Some(rx) = self
            .controller
            .search_files_async(query, generation, self.files_limit())
        else {
            self.apply_file_results(generation, Ok(Vec::new()));
            return;
        };
        match rx.try_recv() {
            Ok(result) => {
                let applied = self.apply_file_results(generation, result);
                if applied {
                    logging::debug(
                        "search",
                        &format!(
                            "files applied gen={generation} rows={} elapsed={}ms",
                            self.rows.len(),
                            started.elapsed().as_millis()
                        ),
                    );
                }
            }
            Err(TryRecvError::Empty) => {
                if let Some(wake) = self.async_wake.clone() {
                    if self.waiter_tx.is_none() {
                        let (tx, job_rx) = mpsc::channel::<WaitJob>();
                        let slot = Arc::clone(&self.async_result);
                        let spawn = std::thread::Builder::new()
                            .name("zerolaunch-search-wait".to_string())
                            .spawn(move || {
                                while let Ok((generation, rx, started)) = job_rx.recv() {
                                    let result =
                                        rx.recv().unwrap_or(Err(FileSearchError::Unavailable));
                                    if !publish_async_result(
                                        &slot, generation, result, started,
                                    ) {
                                        logging::debug(
                                            "search",
                                            &format!(
                                                "mailbox kept newer generation; dropped gen={generation}"
                                            ),
                                        );
                                    }
                                    wake();
                                }
                            });
                        if spawn.is_ok() {
                            #[cfg(test)]
                            WAITER_SPAWNS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            self.waiter_tx = Some(tx);
                        } else {
                            logging::warn(
                                "search",
                                "failed to spawn search waiter; using apps only",
                            );
                        }
                    }
                    let sent = match self.waiter_tx.as_ref() {
                        Some(tx) => tx.send((generation, rx, started)).is_ok(),
                        None => false,
                    };
                    if !sent {
                        self.waiter_tx = None;
                        logging::warn("search", "search waiter unavailable; using apps only");
                        self.apply_file_results(generation, Err(FileSearchError::Unavailable));
                    }
                } else {
                    self.pending_files = Some(PendingFiles {
                        generation,
                        rx,
                        started,
                    });
                }
            }
            Err(TryRecvError::Disconnected) => {
                self.apply_file_results(generation, Err(FileSearchError::Unavailable));
            }
        }
    }

    fn take_async_result(&mut self) -> AsyncFileResult {
        self.async_result
            .lock()
            .ok()
            .and_then(|mut guard| guard.take())
    }

    /// Consumes a completed asynchronous file search (if any) and updates the
    /// rows. Returns `true` when the visible row list changed.
    pub fn poll_async_files(&mut self) -> bool {
        if let Some((generation, result, started)) = self.take_async_result() {
            let changed = self.apply_file_results(generation, result);
            if changed {
                logging::debug(
                    "search",
                    &format!(
                        "async files applied gen={generation} rows={} elapsed={}ms",
                        self.rows.len(),
                        started.elapsed().as_millis()
                    ),
                );
            }
            return changed;
        }
        let Some(pending) = self.pending_files.as_mut() else {
            return false;
        };
        match pending.rx.try_recv() {
            Ok(result) => {
                let generation = pending.generation;
                let started = pending.started;
                self.pending_files = None;
                let changed = self.apply_file_results(generation, result);
                if changed {
                    logging::debug(
                        "search",
                        &format!(
                            "async files applied gen={generation} rows={} elapsed={}ms",
                            self.rows.len(),
                            started.elapsed().as_millis()
                        ),
                    );
                }
                changed
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                let generation = pending.generation;
                self.pending_files = None;
                self.apply_file_results(generation, Err(FileSearchError::Unavailable))
            }
        }
    }

    /// `true` while an async file result is still outstanding (UI may keep a
    /// short poll timer while visible).
    pub fn has_pending_files(&self) -> bool {
        self.pending_files.is_some()
    }

    /// Applies file search results only when `generation` matches the current
    /// input generation; stale responses are dropped.
    pub fn apply_file_results(
        &mut self,
        generation: u64,
        result: Result<Vec<PathBuf>, FileSearchError>,
    ) -> bool {
        if generation != self.generation {
            logging::debug(
                "search",
                &format!(
                    "dropping stale file results generation={generation} current={}",
                    self.generation
                ),
            );
            return false;
        }
        let paths = match result {
            Ok(paths) => paths,
            Err(FileSearchError::Unavailable) => Vec::new(),
            Err(FileSearchError::Query(msg)) => {
                logging::debug("search", &format!("file query rejected: {msg}"));
                Vec::new()
            }
        };
        self.current_files = paths.clone();
        let Some((_, query)) = self.current_search.clone() else {
            return false;
        };
        self.rebuild_search_rows(&query, &paths);
        true
    }

    pub fn set_selected(&mut self, index: usize) {
        if index < self.rows.len() {
            self.selected = index;
        }
    }

    /// Activates the selected row (Enter).
    pub fn activate_selected(&mut self) -> Result<(), String> {
        self.activate_selected_with_hide().result
    }

    /// Activates the selected row (or `index` from the UI), also reporting
    /// whether the popup should hide afterwards.
    pub fn activate_index(&mut self, index: usize) -> ActivationOutcome {
        self.set_selected(index);
        self.activate_selected_with_hide()
    }

    pub fn activate_selected_with_hide(&mut self) -> ActivationOutcome {
        let Some(row) = self.rows.get(self.selected) else {
            return ActivationOutcome {
                result: Ok(()),
                hide: false,
            };
        };
        let action = row.item.action.clone();
        // M6/D1: virtual expansion rows re-run the active search with a bigger
        // limit; the popup stays open and the input is untouched.
        match action {
            Action::ShowMore { next_limit } => {
                self.expand_to(next_limit.max(self.limit));
                return ActivationOutcome {
                    result: Ok(()),
                    hide: false,
                };
            }
            Action::ShowAll => {
                self.expand_to(RESULT_HARD_CAP);
                return ActivationOutcome {
                    result: Ok(()),
                    hide: false,
                };
            }
            _ => {}
        }
        if matches!(action, Action::None) {
            return ActivationOutcome {
                result: Ok(()),
                hide: false,
            };
        }
        logging::debug("action", &format!("activate {action:?}"));
        let result = self.controller.execute(&action);
        let mut hide = false;
        match &result {
            Ok(()) => match &action {
                Action::CopyText(_) => {
                    self.last_status = Some(self.i18n.t("status.copied"));
                }
                Action::LaunchApp { .. }
                | Action::OpenPath { .. }
                | Action::OpenFile { .. }
                | Action::OpenUrl { .. }
                | Action::RunCommand { .. } => hide = true,
                Action::None | Action::ShowMore { .. } | Action::ShowAll => {}
            },
            Err(err) => {
                self.last_status = Some(match action {
                    Action::RunCommand { .. } => self.i18n.t("status.run_failed"),
                    _ => self.i18n.t("status.open_failed"),
                });
                logging::warn("action", &format!("action failed: {err}"));
            }
        }
        ActivationOutcome { result, hide }
    }

    /// Stable identity snapshot for row `index` (`source` + `path` + `title`),
    /// used by modal row menus/dialogs so later actions can re-resolve the row
    /// after an async refresh changed row indexes. Virtual expansion rows
    /// (M6/D1) have **no** target: right-click menus never open on them.
    pub fn row_target(&self, index: usize) -> Option<RowTarget> {
        let row = self.rows.get(index)?;
        if row.item.source == ItemSource::Expansion {
            return None;
        }
        Some(RowTarget {
            source: row.item.source,
            path: action_path(&row.item.action).map(Path::to_path_buf),
            title: row.item.title.clone(),
        })
    }

    /// Finds the current row index matching a previously captured target.
    /// Returns `None` when the target disappeared or changed identity.
    pub fn resolve_row_target(&self, target: &RowTarget) -> Option<usize> {
        self.rows.iter().position(|row| {
            row.item.source == target.source
                && action_path(&row.item.action) == target.path.as_deref()
                && row.item.title == target.title
        })
    }

    /// Context-menu availability and paths for row `index`.
    pub fn row_context(&self, index: usize) -> Option<RowContext> {
        let row = self.rows.get(index)?;
        let path: Option<PathBuf> = action_path(&row.item.action).map(Path::to_path_buf);
        // M9/E1 (user decision, supersedes P3-9): EVERY row that points at an
        // existing path can be recycled — App rows delete the resolved exe
        // (same path reveal uses), not the .lnk. Protected paths (WindowsApps
        // etc.) fail through the existing status.delete_failed chain; a failed
        // recycle leaves the row untouched and never crashes. Rows without a
        // path (calc/command/hint/virtual) stay grayed — nothing to delete.
        let can_delete = path.as_ref().is_some_and(|p| p.exists());
        let can_copy = !row.item.title.is_empty();
        let can_copy_path = path.is_some();
        // M6/D3: apps, files and explicit path rows can be pinned.
        let can_pin = matches!(
            row.item.source,
            ItemSource::App | ItemSource::File | ItemSource::Path
        ) && path.is_some();
        let is_pinned = can_pin
            && path
                .as_ref()
                .is_some_and(|p| self.controller.pins().is_pinned(p));
        // M8/A2: app rows join File|Path — the indexed target is the RESOLVED
        // exe path (app_index::resolve_lnk output), so revealing an app row
        // opens the folder of the real executable, never the Start Menu .lnk.
        // Rows whose path no longer exists stay grayed out.
        // DELETE keeps its File|Path-only contract (design decision, M7).
        let can_reveal = matches!(
            row.item.source,
            ItemSource::App | ItemSource::File | ItemSource::Path
        ) && path.as_ref().is_some_and(|p| p.exists());
        // M12/G5: only real files open in the editor — directories and app
        // rows are grayed (apps would edit the exe binary, not a document).
        let can_edit = matches!(row.item.source, ItemSource::File | ItemSource::Path)
            && path.as_ref().is_some_and(|p| p.is_file());
        Some(RowContext {
            title: row.item.title.clone(),
            path,
            can_copy,
            can_copy_path,
            can_delete,
            can_pin,
            is_pinned,
            can_reveal,
            can_edit,
        })
    }

    /// Toggles the pin of the row behind `target` (M6/D3): the store updates
    /// in memory immediately, the file is written synchronously (write failure
    /// only logs a warning) and the current rows are re-ranked without
    /// re-querying providers.
    pub fn toggle_pin_target(&mut self, target: &RowTarget) -> Result<(), String> {
        let Some(index) = self.resolve_row_target(target) else {
            self.last_status = Some(self.i18n.t("status.target_changed"));
            logging::debug(
                "pins",
                &format!(
                    "pin skipped: target no longer present source={:?} path={:?}",
                    target.source, target.path
                ),
            );
            return Ok(());
        };
        let Some(ctx) = self.row_context(index) else {
            return Ok(());
        };
        if !ctx.can_pin {
            logging::debug("pins", &format!("pin skipped: row={index} not pinnable"));
            return Ok(());
        }
        let Some(path) = ctx.path else {
            return Ok(());
        };
        let now_pinned = self.controller.pins_mut().toggle(&path);
        self.controller.save_pins();
        logging::debug(
            "pins",
            &format!(
                "pin toggled path={} pinned={now_pinned} file={}",
                path.display(),
                self.controller.pins_path().display()
            ),
        );
        if let Some((_, query)) = self.current_search.clone() {
            let files = self.current_files.clone();
            self.rebuild_search_rows(&query, &files);
            // M6 review tail P3-4b: re-ranking moved the toggled row; keep the
            // selection following the RowTarget instead of the reset index.
            if let Some(new_index) = self.resolve_row_target(target) {
                self.set_selected(new_index);
            }
        }
        Ok(())
    }

    /// Copies the row title to the clipboard (row menu).
    pub fn copy_row_title(&mut self, index: usize) -> Result<(), String> {
        let Some(ctx) = self.row_context(index) else {
            return Ok(());
        };
        match self.controller.copy_text(&ctx.title) {
            Ok(()) => {
                self.last_status = Some(self.i18n.t("status.copied"));
                Ok(())
            }
            Err(err) => {
                self.last_status = Some(self.i18n.t("status.open_failed"));
                logging::warn("action", &format!("copy title failed: {err}"));
                Err(err)
            }
        }
    }

    /// Copies the row path to the clipboard (row menu).
    pub fn copy_row_path(&mut self, index: usize) -> Result<(), String> {
        let Some(ctx) = self.row_context(index) else {
            return Ok(());
        };
        let Some(path) = ctx.path else {
            return Ok(());
        };
        match self.controller.copy_text(&path.to_string_lossy()) {
            Ok(()) => {
                self.last_status = Some(self.i18n.t("status.copied_path"));
                Ok(())
            }
            Err(err) => {
                self.last_status = Some(self.i18n.t("status.open_failed"));
                logging::warn("action", &format!("copy path failed: {err}"));
                Err(err)
            }
        }
    }

    /// Copies a row title/path selected by stable target. If the target is no
    /// longer present after a modal refresh, skips the action and reports
    /// `status.target_changed`.
    pub fn copy_row_target(&mut self, target: &RowTarget, copy_path: bool) -> Result<(), String> {
        let Some(index) = self.resolve_row_target(target) else {
            self.last_status = Some(self.i18n.t("status.target_changed"));
            logging::debug(
                "action",
                &format!(
                    "copy skipped: target no longer present source={:?} path={:?}",
                    target.source, target.path
                ),
            );
            return Ok(());
        };
        if copy_path {
            self.copy_row_path(index)
        } else {
            self.copy_row_title(index)
        }
    }

    /// Reveals the row behind `target` in Explorer (M7/T2). Non-revealable
    /// rows (apps, calc/command/expansion) are skipped with a debug line;
    /// missing targets report `status.target_changed` like the other
    /// target-based actions.
    pub fn reveal_row_target(&mut self, target: &RowTarget) -> Result<(), String> {
        let Some(index) = self.resolve_row_target(target) else {
            self.last_status = Some(self.i18n.t("status.target_changed"));
            logging::debug(
                "action",
                &format!(
                    "reveal skipped: target no longer present source={:?} path={:?}",
                    target.source, target.path
                ),
            );
            return Ok(());
        };
        let Some(ctx) = self.row_context(index) else {
            return Ok(());
        };
        if !ctx.can_reveal {
            logging::debug(
                "action",
                &format!("reveal skipped: row={index} source={:?}", target.source),
            );
            return Ok(());
        }
        let Some(path) = ctx.path else {
            return Ok(());
        };
        logging::debug(
            "action",
            &format!("reveal row={index} path={}", path.display()),
        );
        match self.controller.reveal_path(&path) {
            Ok(()) => Ok(()),
            Err(err) => {
                self.last_status = Some(self.i18n.t("status.open_failed"));
                Err(err)
            }
        }
    }

    /// M12/G5: opens the file behind `target` with `general.editor_path`.
    /// Non-editable rows (dirs, apps, calc/command/expansion) are skipped with
    /// a debug line; missing targets report `status.target_changed` like the
    /// other target-based actions; shell failures surface `status.open_failed`.
    pub fn edit_row_target(&mut self, target: &RowTarget) -> Result<(), String> {
        let Some(index) = self.resolve_row_target(target) else {
            self.last_status = Some(self.i18n.t("status.target_changed"));
            logging::debug(
                "action",
                &format!(
                    "edit skipped: target no longer present source={:?} path={:?}",
                    target.source, target.path
                ),
            );
            return Ok(());
        };
        let Some(ctx) = self.row_context(index) else {
            return Ok(());
        };
        if !ctx.can_edit {
            logging::debug(
                "action",
                &format!("edit skipped: row={index} source={:?}", target.source),
            );
            return Ok(());
        }
        let Some(path) = ctx.path else {
            return Ok(());
        };
        logging::debug(
            "action",
            &format!("edit row={index} path={}", path.display()),
        );
        match self.controller.edit_file(&path) {
            Ok(()) => Ok(()),
            Err(err) => {
                self.last_status = Some(self.i18n.t("status.open_failed"));
                Err(err)
            }
        }
    }

    /// Deletes the row identified by stable target (re-resolving its current
    /// index after any modal refresh). Missing targets are never deleted and
    /// surface a localized status instead.
    pub fn delete_row_target(&mut self, target: &RowTarget, confirmed: bool) -> Result<(), String> {
        if !confirmed {
            logging::debug(
                "action",
                &format!("delete canceled target={:?}", target.path),
            );
            return Ok(());
        }
        let Some(index) = self.resolve_row_target(target) else {
            self.last_status = Some(self.i18n.t("status.target_changed"));
            logging::debug(
                "action",
                &format!(
                    "delete skipped: target no longer present source={:?} path={:?}",
                    target.source, target.path
                ),
            );
            return Ok(());
        };
        self.delete_row(index, true)
    }

    /// Deletes a row's target to the Recycle Bin. `confirmed == false`
    /// (dialog cancelled) is a no-op and never touches the file.
    /// M9/E1: `can_delete` is true for ANY row whose target path exists
    /// (File, Path and App rows alike — the App target is the resolved exe);
    /// all are recycled the same way. Protected targets fail with
    /// `status.delete_failed` and keep the row.
    pub fn delete_row(&mut self, index: usize, confirmed: bool) -> Result<(), String> {
        if !confirmed {
            logging::debug("action", &format!("delete canceled row={index}"));
            return Ok(());
        }
        let Some(ctx) = self.row_context(index) else {
            return Ok(());
        };
        if !ctx.can_delete {
            return Ok(());
        }
        let Some(path) = ctx.path else {
            return Ok(());
        };
        match self.controller.recycle_path(&path) {
            Ok(()) => {
                self.last_status = Some(self.i18n.t("status.deleted"));
                // M6/D3: deleting a pinned row drops its pin record (the store
                // never silently keeps a pin for a recycled target).
                if self.controller.pins_mut().unpin(&path) {
                    logging::debug("pins", &format!("unpinned deleted row {}", path.display()));
                    self.controller.save_pins();
                }
                if index < self.rows.len() {
                    self.rows.remove(index);
                }
                // M6 review tail P3-4a: removing a real row below the cap must
                // not leave stale `[显示更多]`/`[显示全部]` virtual rows. Strip
                // them and re-run the same append guard (no re-query) so the
                // tail reflects the new real-row count immediately.
                let mut rows = std::mem::take(&mut self.rows);
                rows.retain(|row| row.item.source != ItemSource::Expansion);
                self.append_expansion_rows(&mut rows);
                self.rows = rows;
                if self.selected >= self.rows.len() {
                    self.selected = self.rows.len().saturating_sub(1);
                }
                logging::debug(
                    "action",
                    &format!("recycled '{}' row={index}", path.display()),
                );
                Ok(())
            }
            Err(err) => {
                self.last_status = Some(self.i18n.t("status.delete_failed"));
                logging::warn("action", &format!("delete failed: {err}"));
                Err(err)
            }
        }
    }

    /// Releases result rows and cached app matches when the popup hides.
    pub fn on_hide(&mut self) {
        self.clear_rows();
        self.rows.shrink_to_fit();
        self.current_apps.clear();
        self.current_apps.shrink_to_fit();
        self.current_search = None;
        self.current_files.clear();
        self.current_files.shrink_to_fit();
        self.expansion_prefix.clear(); // M9/E4
        self.selected = 0;
        self.last_status = None;
        self.pending_files = None;
        self.take_async_result();
        // M6/D1: next show starts at the configured initial limit again.
        self.limit = self.initial_limit();
        // Invalidate any in-flight file results for the hidden session.
        self.generation = self.generation.wrapping_add(1);
    }

    /// Logs pinned paths whose target no longer exists (M6/D3: they naturally
    /// never appear in results; the record itself is kept for re-pinning and
    /// file recovery). One debug line per path, only when the missing set
    /// changes.
    fn log_missing_pins(&mut self) {
        let missing: Vec<PathBuf> = self
            .controller
            .pins()
            .paths()
            .filter(|p| !p.exists())
            .cloned()
            .collect();
        if missing != self.last_missing_pins {
            for path in &missing {
                logging::debug("pins", &format!("pinned path missing: {}", path.display()));
            }
            self.last_missing_pins = missing;
        }
    }

    fn build_command_row(&mut self, script: &str) {
        let multiline = cmd::is_multiline(script);
        let allow_multiline = self.controller.config().cmd.allow_multiline;
        let item = if multiline && !allow_multiline {
            ResultItem::hint(
                self.i18n.t("hints.command_disabled_multiline"),
                script,
                ItemSource::Command,
            )
        } else {
            let title_key = if multiline {
                "hints.command_multiline"
            } else {
                "hints.command_run"
            };
            ResultItem {
                title: self.i18n.t(title_key),
                subtitle: script.to_string(),
                source: ItemSource::Command,
                action: Action::RunCommand {
                    script: script.to_string(),
                },
            }
        };
        self.set_rows(vec![RankedRow {
            item,
            highlights: Vec::new(),
            pinned: false,
        }]);
    }

    fn set_single_hint(&mut self, title: String, subtitle: &str, source: ItemSource) {
        self.set_rows(vec![RankedRow {
            item: ResultItem::hint(title, subtitle, source),
            highlights: Vec::new(),
            pinned: false,
        }]);
    }

    fn set_rows(&mut self, rows: Vec<RankedRow>) {
        self.rows = rows;
        self.selected = 0;
    }

    fn clear_rows(&mut self) {
        self.rows.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};
    use zr_core::config::Config;
    use zr_core::history::SelectionBehavior;
    use zr_core::platform::AppRecord;
    use zr_core::provider::apps::AppEntry;

    use crate::controller::{AppIndex, app_entries_from_records};

    struct TestShell {
        opened: Vec<PathBuf>,
        urls: Vec<String>,
        commands: Vec<(String, Vec<String>, PathBuf, bool)>,
        temp_scripts: Vec<Option<PathBuf>>,
        recycled: Vec<PathBuf>,
        fail: bool,
    }

    impl ShellService for TestShell {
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
            if self.fail {
                return Err("recycle failed".to_string());
            }
            self.recycled.push(path.to_path_buf());
            Ok(())
        }
        fn edit(&mut self, file: &Path, editor: &Path) -> Result<(), String> {
            if self.fail {
                return Err("edit failed".to_string());
            }
            // M12/G5: recorded like a command (program=editor, args=[file]) so
            // tests can assert BOTH the configured editor and the opened file.
            self.commands.push((
                editor.to_string_lossy().into_owned(),
                vec![file.to_string_lossy().into_owned()],
                PathBuf::new(),
                false,
            ));
            Ok(())
        }
    }

    struct TestClipboard {
        text: Option<String>,
    }

    impl ClipboardService for TestClipboard {
        fn read_text(&mut self) -> Result<String, String> {
            self.text.clone().ok_or_else(|| "empty".to_string())
        }
        fn write_text(&mut self, text: &str) -> Result<(), String> {
            self.text = Some(text.to_string());
            Ok(())
        }
    }

    struct TestEnv {
        vars: HashMap<String, String>,
        temp: PathBuf,
        pid: u32,
    }

    impl Env for TestEnv {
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

    struct TestClock;

    impl Clock for TestClock {
        fn now_unix_millis(&self) -> u64 {
            1_700_000_000_000
        }
    }

    struct TestFiles {
        paths: Vec<PathBuf>,
        unavailable: bool,
    }

    impl FileSearchService for TestFiles {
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
            Ok(self.paths.iter().take(max_results).cloned().collect())
        }
    }

    type TestCore = AppCore<TestShell, TestClipboard, TestEnv, TestClock, TestFiles>;

    fn temp_root(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "zerolaunch-app-{name}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp root");
        dir
    }

    fn test_env(root: &Path) -> TestEnv {
        let mut vars = HashMap::new();
        vars.insert("USERPROFILE".to_string(), r"C:\Users\tester".to_string());
        TestEnv {
            vars,
            temp: root.join("temp"),
            pid: 777,
        }
    }

    fn make_core_with(
        root: &Path,
        config: Config,
        entries: Vec<AppEntry>,
        files: TestFiles,
        fail_shell: bool,
    ) -> TestCore {
        make_core_with_index(
            root,
            config,
            AppIndex::preloaded(entries),
            files,
            fail_shell,
        )
    }

    fn make_core_with_index(
        root: &Path,
        config: Config,
        index: AppIndex,
        files: TestFiles,
        fail_shell: bool,
    ) -> TestCore {
        let shell = TestShell {
            opened: Vec::new(),
            urls: Vec::new(),
            commands: Vec::new(),
            temp_scripts: Vec::new(),
            recycled: Vec::new(),
            fail: fail_shell,
        };
        let clipboard = TestClipboard { text: None };
        let controller = Controller::new(
            shell,
            clipboard,
            test_env(root),
            TestClock,
            config,
            index,
            Some(files),
        )
        .with_pins(zr_core::pins::PinStore::new(), root.join("pinned.toml"));
        AppCore::new(controller, I18n::new("zh-CN", "zh-CN"))
    }

    fn make_core(root: &Path) -> TestCore {
        make_core_with(
            root,
            Config::default(),
            Vec::new(),
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            false,
        )
    }

    #[test]
    fn empty_input_clears_rows() {
        let root = temp_root("empty");
        let mut core = make_core(&root);
        core.on_input(">echo hi");
        assert!(!core.rows().is_empty());
        core.on_input("   ");
        assert!(core.rows().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn command_hint_does_not_execute() {
        let root = temp_root("hint");
        let mut core = make_core(&root);
        core.on_input(">");
        assert_eq!(core.rows().len(), 1);
        assert_eq!(
            core.rows()[0].item.title,
            core.i18n().t("hints.command_empty")
        );
        assert_eq!(core.rows()[0].item.action, Action::None);
        core.activate_selected().expect("no-op");
        assert!(core.controller().shell().commands.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn single_line_command_executes_on_enter() {
        let root = temp_root("single");
        let mut core = make_core(&root);
        core.on_input(">echo hi");
        assert_eq!(core.rows().len(), 1);
        assert_eq!(
            core.rows()[0].item.title,
            core.i18n().t("hints.command_run")
        );
        core.activate_selected().expect("execute");
        let commands = &core.controller().shell().commands;
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].0, "cmd.exe");
        assert_eq!(commands[0].1, vec!["/c".to_string(), "echo hi".to_string()]);
        assert_eq!(commands[0].2, PathBuf::from(r"C:\Users\tester"));
        assert!(commands[0].3);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn multiline_command_allowed_and_disabled() {
        let root = temp_root("multi");
        let mut core = make_core(&root);
        core.on_input(">echo a\necho b");
        assert_eq!(
            core.rows()[0].item.title,
            core.i18n().t("hints.command_multiline")
        );
        assert!(matches!(
            core.rows()[0].item.action,
            Action::RunCommand { .. }
        ));
        core.activate_selected().expect("execute");
        assert_eq!(core.controller().shell().commands.len(), 1);
        assert!(
            root.join("temp")
                .join("ZeroLaunch")
                .join("cmd-777-1.cmd")
                .exists()
        );

        let mut config = Config::default();
        config.cmd.allow_multiline = false;
        let mut core = make_core_with(
            &root,
            config,
            Vec::new(),
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            false,
        );
        core.on_input(">echo a\necho b");
        assert_eq!(
            core.rows()[0].item.title,
            core.i18n().t("hints.command_disabled_multiline")
        );
        assert_eq!(core.rows()[0].item.action, Action::None);
        core.activate_selected().expect("no-op");
        assert!(core.controller().shell().commands.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn path_open_strips_quotes_and_keeps_spaces() {
        let root = temp_root("path");
        let spaced = root.join("a b");
        std::fs::create_dir_all(&spaced).expect("mkdir");
        let file = spaced.join("x.txt");
        std::fs::write(&file, b"hi").expect("write");
        let input = format!("\"{}\"", file.display());
        let mut core = make_core(&root);
        core.on_input(&input);
        assert_eq!(core.rows().len(), 1);
        assert_eq!(core.rows()[0].item.source, ItemSource::Path);
        assert_eq!(core.rows()[0].item.title, file.display().to_string());
        core.activate_selected().expect("open");
        assert_eq!(core.controller().shell().opened, vec![file]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m30_web_row_shape_and_activation_open_url() {
        let root = temp_root("m30web");
        let mut core = make_core(&root);
        // 追加令③：标题自带动作+主体，副标题=实际打开的完整目标。
        let site_title = core
            .i18n()
            .t("hints.url_open_browser")
            .replace("{target}", "baidu.com");
        let mail_title = core
            .i18n()
            .t("hints.url_open_mail")
            .replace("{target}", "user@example.com");
        core.on_input("baidu.com");
        assert_eq!(core.rows().len(), 1);
        {
            let item = &core.rows()[0].item;
            assert_eq!(item.source, ItemSource::Url);
            assert_eq!(item.title, site_title);
            assert_ne!(item.title, "baidu.com", "title must carry the action");
            assert!(item.title.contains("baidu.com"));
            assert_eq!(item.subtitle, "https://baidu.com");
            assert_eq!(
                item.action,
                Action::OpenUrl {
                    url: "https://baidu.com".to_string()
                }
            );
        }
        let out = core.activate_selected_with_hide();
        out.result.expect("mock open_url");
        assert!(out.hide, "a launched URL hides the popup like opens do");
        assert_eq!(
            core.controller().shell().urls,
            vec!["https://baidu.com".to_string()]
        );
        // Row menu rides the EXISTING context rules: no action_path, so
        // delete / copy-path / pin / reveal all gray; copy (title) stays.
        let ctx = core.row_context(0).expect("row context");
        assert!(!ctx.can_delete);
        assert!(!ctx.can_copy_path);
        assert!(!ctx.can_pin);
        assert!(!ctx.can_reveal);
        assert!(ctx.can_copy);
        // Mail branch: same title rule on the mailto template.
        core.on_input("user@example.com");
        let item = &core.rows()[0].item;
        assert_eq!(item.title, mail_title);
        assert!(item.title.contains("user@example.com"));
        assert_eq!(item.subtitle, "mailto:user@example.com");
        assert_eq!(
            item.action,
            Action::OpenUrl {
                url: "mailto:user@example.com".to_string()
            }
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn calc_result_is_copied_on_enter() {
        let root = temp_root("calc");
        let mut core = make_core(&root);
        core.on_input("1+2*3");
        assert_eq!(core.rows().len(), 1);
        assert_eq!(core.rows()[0].item.title, "7");
        // M12/G2: the calc row's second line is the copy hint, not the
        // echoed expression (Wox-style two-line layout, reused key hints.calc_copy).
        assert_eq!(
            core.rows()[0].item.subtitle,
            core.i18n().t("hints.calc_copy").as_str()
        );
        assert_eq!(
            core.rows()[0].item.action,
            Action::CopyText("7".to_string())
        );
        core.activate_selected().expect("copy");
        assert_eq!(core.controller().clipboard().text.as_deref(), Some("7"));
        assert_eq!(
            core.last_status(),
            Some(core.i18n().t("status.copied").as_str())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn search_merges_apps_and_files_and_opens_selected() {
        let root = temp_root("search");
        let entries = vec![AppEntry::new("Notepad", r"C:\Windows\notepad.exe", true)];
        let files = TestFiles {
            paths: vec![PathBuf::from(r"C:\tmp\report.txt")],
            unavailable: false,
        };
        let mut core = make_core_with(&root, Config::default(), entries, files, false);
        core.on_input("note");
        let titles: Vec<_> = core.rows().iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(titles, vec!["Notepad", "report.txt"]);
        assert_eq!(
            core.rows()[0].item.action,
            Action::LaunchApp {
                path: PathBuf::from(r"C:\Windows\notepad.exe")
            }
        );
        core.activate_selected().expect("open app");
        assert_eq!(
            core.controller().shell().opened,
            vec![PathBuf::from(r"C:\Windows\notepad.exe")]
        );
        core.set_selected(1);
        core.activate_selected().expect("open file");
        assert_eq!(
            core.controller().shell().opened.last(),
            Some(&PathBuf::from(r"C:\tmp\report.txt"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn search_no_results_shows_hint_and_does_nothing_on_enter() {
        let root = temp_root("noresults");
        let mut core = make_core(&root);
        core.on_input("zzzz");
        assert_eq!(core.rows().len(), 1);
        assert_eq!(core.rows()[0].item.title, core.i18n().t("hints.no_results"));
        assert_eq!(core.rows()[0].item.action, Action::None);
        core.activate_selected().expect("no-op");
        assert!(core.controller().shell().opened.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m6d1_cap_hit_appends_expansion_rows() {
        // Baseline (M5, red evidence recorded before implementation): results
        // were silently truncated at search.max_results (7 apps, limit 5 -> 5
        // rows, no way to see the rest).
        let root = temp_root("expansion-red");
        let entries: Vec<AppEntry> = (0..7)
            .map(|i| {
                AppEntry::new(
                    format!("alpha-{i}"),
                    format!(r"C:\Apps\alpha-{i}.exe"),
                    false,
                )
            })
            .collect();
        let mut config = Config::default();
        config.search.max_results = 5;
        let mut core = make_core_with(
            &root,
            config,
            entries,
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            false,
        );
        core.on_input("alpha");
        let more = core.i18n().t("row.show_more");
        let all = core.i18n().t("row.show_all");
        let titles: Vec<&str> = core.rows().iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(titles.len(), 7, "5 app rows + 2 virtual rows");
        assert_eq!(titles[5], more);
        assert_eq!(titles[6], all);
        let srcs: Vec<ItemSource> = core.rows().iter().map(|r| r.item.source).collect();
        assert_eq!(srcs[5], ItemSource::Expansion);
        // Virtual rows never open the row context menu (no stable target).
        assert!(core.row_target(5).is_none());
        assert!(core.row_target(6).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m6d1_show_more_doubles_limit_and_show_all_hits_hard_cap() {
        let root = temp_root("expansion-chain");
        let entries: Vec<AppEntry> = (0..25)
            .map(|i| {
                AppEntry::new(
                    format!("beta-{i:02}"),
                    format!(r"C:\Apps\beta-{i}.exe"),
                    false,
                )
            })
            .collect();
        let mut config = Config::default();
        config.search.max_results = 5;
        let mut core = make_core_with(
            &root,
            config,
            entries,
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            false,
        );
        core.on_input("beta");
        assert_eq!(core.rows().len(), 7); // 5 + 2 virtual
        // Enter on 显示更多: limit 5 -> 10, popup stays open.
        core.set_selected(5);
        let outcome = core.activate_selected_with_hide();
        assert!(outcome.result.is_ok());
        assert!(!outcome.hide);
        assert_eq!(core.display_limit(), 10);
        assert_eq!(core.rows().len(), 12); // 10 + 2 virtual
        // Enter on 显示全部: jumps straight to the hard cap (25 matches < cap,
        // so no virtual rows remain).
        core.set_selected(11);
        let outcome = core.activate_selected_with_hide();
        assert!(outcome.result.is_ok());
        assert!(!outcome.hide);
        assert_eq!(core.rows().len(), 25);
        assert!(
            core.rows()
                .iter()
                .all(|r| r.item.source != ItemSource::Expansion)
        );
        // New input resets the limit back to the configured initial value.
        core.on_input("beta");
        assert_eq!(core.display_limit(), 5);
        assert_eq!(core.rows().len(), 7);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m6d1_hard_cap_row_count_is_stable_at_limit() {
        let root = temp_root("expansion-cap");
        let entries: Vec<AppEntry> = (0..1100)
            .map(|i| AppEntry::new(format!("gamma-{i:04}"), format!(r"C:\Apps\g{i}.exe"), false))
            .collect();
        let mut config = Config::default();
        config.search.max_results = 5;
        let mut core = make_core_with(
            &root,
            config,
            entries,
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            false,
        );
        core.on_input("gamma");
        core.expand_to(zr_core::config::RESULT_HARD_CAP);
        assert_eq!(core.rows().len(), zr_core::config::RESULT_HARD_CAP);
        assert!(
            core.rows()
                .iter()
                .all(|r| r.item.source != ItemSource::Expansion)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m6d3_pin_reorders_and_persists_to_toml() {
        let root = temp_root("pin-persist");
        let entries: Vec<AppEntry> = (0..4)
            .map(|i| AppEntry::new(format!("delta-{i}"), format!(r"C:\Apps\d{i}.exe"), false))
            .collect();
        let mut core = make_core_with(
            &root,
            Config::default(),
            entries,
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            false,
        );
        core.on_input("delta");
        let target = core.row_target(3).expect("row target");
        let ctx = core.row_context(3).expect("ctx");
        assert!(ctx.can_pin);
        assert!(!ctx.is_pinned);
        core.toggle_pin_target(&target).expect("toggle");
        assert_eq!(
            core.rows().first().map(|r| r.item.title.as_str()),
            Some("delta-3"),
            "pinned row floats to the top of the block"
        );
        let ctx = core.row_context(0).expect("ctx after pin");
        assert!(ctx.is_pinned);
        let saved = std::fs::read_to_string(root.join("pinned.toml")).expect("pin file written");
        assert!(saved.contains("d3.exe"), "got {saved}");
        // Re-load from disk: state survives a restart (hot-reload contract).
        let (again, warnings) = zr_core::pins::PinStore::load(&root.join("pinned.toml"));
        assert!(warnings.is_empty());
        assert!(again.is_pinned(Path::new(r"C:\Apps\d3.exe")));
        // Toggle again removes the pin and the row re-ranks by tier.
        core.toggle_pin_target(&target).expect("untoggle");
        assert_eq!(
            core.rows().first().map(|r| r.item.title.as_str()),
            Some("delta-0")
        );
        let (again, _) = zr_core::pins::PinStore::load(&root.join("pinned.toml"));
        assert!(!again.is_pinned(Path::new(r"C:\Apps\d3.exe")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m6d3_delete_of_pinned_row_drops_the_pin_record() {
        let root = temp_root("pin-delete");
        let victim = root.join("pinned-victim.txt");
        std::fs::write(&victim, b"data").expect("write");
        let files = TestFiles {
            paths: vec![victim.clone()],
            unavailable: false,
        };
        let mut core = make_core_with(&root, Config::default(), Vec::new(), files, false);
        core.on_input("pinned-victim");
        let target = core.row_target(0).expect("target");
        core.toggle_pin_target(&target).expect("pin");
        assert!(core.controller().pins().is_pinned(&victim));
        core.delete_row(0, true).expect("recycle");
        assert!(
            !core.controller().pins().is_pinned(&victim),
            "deleting a pinned row must drop its pin record"
        );
        let (stored, _) = zr_core::pins::PinStore::load(&root.join("pinned.toml"));
        assert!(!stored.is_pinned(&victim), "persisted file updated too");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m6d3_missing_pin_paths_are_not_injected_but_kept_in_store() {
        let root = temp_root("pin-missing");
        let ghost = root.join("gone.txt");
        let mut core = make_core_with(
            &root,
            Config::default(),
            Vec::new(),
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            false,
        );
        core.controller_mut().pins_mut().toggle(&ghost);
        core.controller_mut().save_pins();
        core.on_input("nomatch-term");
        assert_eq!(
            core.rows()[0].item.title,
            core.i18n().t("hints.no_results").to_string(),
            "missing pin must not inject a row"
        );
        let (stored, _) = zr_core::pins::PinStore::load(&root.join("pinned.toml"));
        assert!(
            stored.is_pinned(&ghost),
            "records stay so a restored file keeps working"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// P3-4a (M6 review tail): deleting a real row in cap-hit state drops the
    /// visible count below the limit, so the trailing virtual rows must be
    /// removed immediately (no re-query). Old code removed only the row and
    /// left `[显示更多]`/`[显示全部]` stale at the tail.
    #[test]
    fn m6p34_delete_below_cap_drops_stale_virtual_rows() {
        let root = temp_root("del-stale-virtual");
        let files: Vec<PathBuf> = (0..6)
            .map(|i| {
                let p = root.join(format!("stale-del-{i}.txt"));
                std::fs::write(&p, b"x").expect("write");
                p
            })
            .collect();
        let mut config = Config::default();
        config.search.max_results = 5;
        let mut core = make_core_with(
            &root,
            config,
            Vec::new(),
            TestFiles {
                paths: files,
                unavailable: false,
            },
            false,
        );
        core.on_input("stale-del");
        assert_eq!(core.rows().len(), 7, "5 real rows + 2 virtual rows");
        core.delete_row(0, true).expect("recycle");
        assert_eq!(
            core.rows().len(),
            4,
            "4 real rows below the cap, virtual rows must be gone (M6 P3-4a red here)"
        );
        assert!(
            core.rows()
                .iter()
                .all(|r| r.item.source != ItemSource::Expansion),
            "no stale expansion rows may remain"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// P3-4b (M6 review tail): after `toggle_pin_target` re-ranks the rows, the
    /// selection must follow the pinned/unpinned **target** (re-resolved via
    /// `RowTarget`), not a blind reset to the old/zero index.
    #[test]
    fn m6p34_unpin_keeps_selection_following_the_target() {
        let root = temp_root("pin-selection");
        let entries: Vec<AppEntry> = (0..4)
            .map(|i| AppEntry::new(format!("delta-{i}"), format!(r"C:\Apps\d{i}.exe"), false))
            .collect();
        let mut core = make_core_with(
            &root,
            Config::default(),
            entries,
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            false,
        );
        core.on_input("delta");
        // Pin delta-1, then pin delta-3 (newest first inside the block).
        let t1 = core.row_target(1).expect("t1 delta-1");
        core.toggle_pin_target(&t1).expect("pin delta-1");
        let t3 = core.row_target(3).expect("t3 delta-3");
        core.set_selected(2); // selection starts elsewhere
        core.toggle_pin_target(&t3).expect("pin delta-3");
        assert_eq!(
            core.resolve_row_target(&t3),
            Some(core.selected()),
            "after pin the selection must sit on the target row (M6 P3-4b)"
        );
        // Unpin: the target falls back into the tier block at a non-zero index.
        core.toggle_pin_target(&t3).expect("unpin delta-3");
        let idx = core
            .resolve_row_target(&t3)
            .expect("target still present after unpin");
        assert!(
            idx > 0,
            "test premise: unpin must move the target off index 0"
        );
        assert_eq!(
            core.selected(),
            idx,
            "after unpin the selection must follow the target, not index 0 (M6 P3-4b red here)"
        );
        assert_eq!(core.rows()[core.selected()].item.title, "delta-3");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unavailable_files_still_show_apps() {
        let root = temp_root("unavail");
        let entries = vec![AppEntry::new("Notepad", r"C:\Windows\notepad.exe", true)];
        let files = TestFiles {
            paths: Vec::new(),
            unavailable: true,
        };
        let mut core = make_core_with(&root, Config::default(), entries, files, false);
        core.on_input("note");
        assert_eq!(core.rows().len(), 1);
        assert_eq!(core.rows()[0].item.title, "Notepad");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m9e4_stable_order_pure_function_places_new_results_behind_prefix() {
        let file = |name: &str, full: &str| RankedRow {
            item: zr_core::model::ResultItem {
                title: name.to_string(),
                subtitle: full.to_string(),
                source: ItemSource::File,
                action: zr_core::model::Action::OpenFile {
                    path: PathBuf::from(full),
                },
            },
            highlights: Vec::new(),
            pinned: false,
        };
        let app = |name: &str| RankedRow {
            item: zr_core::model::ResultItem {
                title: name.to_string(),
                subtitle: String::new(),
                source: ItemSource::App,
                action: zr_core::model::Action::LaunchApp {
                    path: PathBuf::from(name),
                },
            },
            highlights: Vec::new(),
            pinned: false,
        };
        let prefix: Vec<RowIdentity> = vec![row_identity(&app("R0")), row_identity(&app("R1"))];
        let mut rows = vec![file("report", r"C:\tmp\report"), app("R0"), app("R1")];
        stable_order(&mut rows, &prefix);
        let titles: Vec<&str> = rows.iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(
            titles,
            vec!["R0", "R1", "report"],
            "prefix holds old indices"
        );
        // Gone identities are skipped without disturbing the rest.
        let prefix2: Vec<RowIdentity> =
            vec![(ItemSource::App, "vanished".to_string(), String::new())];
        let mut rows2 = vec![file("x", r"C:\tmp\x")];
        stable_order(&mut rows2, &prefix2);
        assert_eq!(rows2[0].item.title, "x");
        // Empty prefix: no-op (non-expansion rebuilds never reorder).
        let mut rows3 = vec![app("A"), file("b", r"C:\tmp\b")];
        stable_order(&mut rows3, &[]);
        assert_eq!(rows3[0].item.title, "A");
    }

    #[test]
    fn m9e4_expansion_keeps_old_batch_indices_across_staged_file_batches() {
        let root = temp_root("e4-stage");
        let entries: Vec<AppEntry> = (0..10)
            .map(|i| {
                AppEntry::new(
                    format!("Report {i}"),
                    format!("C:\\Apps\\report{i}.exe"),
                    false,
                )
            })
            .collect();
        let mut config = Config::default();
        config.search.max_results = 4;
        let mut core = make_core_with(
            &root,
            config,
            entries,
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            false,
        );
        core.on_input("report");
        assert_eq!(core.rows().len(), 6, "4 apps + 2 virtual");
        // Enter on [显示更多]: limit 4 -> 8 (rebuild stage one).
        core.activate_index(4);
        assert_eq!(core.display_limit(), 8);
        let idx = core
            .rows()
            .iter()
            .position(|r| r.item.title == "Report 3")
            .expect("old last content row present");
        assert_eq!(idx, 3, "stage one keeps the old batch on top");
        // Stage two: Everything returns MORE matches, including an EXACT
        // match that ranks above every contains-tier app — the round-4 jump.
        let generation_id = core.generation();
        let applied = core.apply_file_results(
            generation_id,
            Ok(vec![
                PathBuf::from(r"C:\tmp\report"),
                PathBuf::from(r"C:\tmp\reportlog.txt"),
            ]),
        );
        assert!(applied);
        let idx_after = core
            .rows()
            .iter()
            .position(|r| r.item.title == "Report 3")
            .expect("old last row still listed");
        assert_eq!(
            idx_after, 3,
            "M9/E4: staged exact-match results must not shift the frozen batch"
        );
        let tail: Vec<ItemSource> = core
            .rows()
            .iter()
            .rev()
            .take(2)
            .map(|r| r.item.source)
            .collect();
        assert_eq!(
            tail,
            vec![ItemSource::Expansion, ItemSource::Expansion],
            "virtual rows stay at the tail"
        );
        // Fresh input clears the prefix: full ranked order returns once the
        // new file batch lands (no frozen identities anymore).
        core.on_input("report");
        let gen2 = core.generation();
        core.apply_file_results(
            gen2,
            Ok(vec![
                PathBuf::from(r"C:\tmp\report"),
                PathBuf::from(r"C:\tmp\reportlog.txt"),
            ]),
        );
        assert_eq!(
            core.rows()[0].item.title,
            "report",
            "new input re-sorts (exact file first)"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m9e1_delete_failure_keeps_row_and_reports_status() {
        // WindowsApps-style protected targets: the shell service fails; the
        // row must survive, the status must read delete_failed, no panic.
        let root = temp_root("e1-fail");
        let entries = vec![AppEntry::new("Notepad", r"C:\Windows\notepad.exe", true)];
        let mut core = make_core_with(
            &root,
            Config::default(),
            entries,
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            true,
        );
        core.on_input("note");
        assert_eq!(core.rows().len(), 1);
        assert!(
            core.row_context(0).expect("app ctx").can_delete,
            "M9/E1: app rows are deletable by contract"
        );
        let target = core.row_target(0).expect("app target");
        let err = core
            .delete_row_target(&target, true)
            .expect_err("protected delete must surface the error");
        assert_eq!(err, "recycle failed");
        assert_eq!(
            core.last_status(),
            Some(core.i18n().t("status.delete_failed").as_str())
        );
        assert_eq!(core.rows().len(), 1, "row survives a failed delete");
        assert!(core.controller().shell().recycled.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_file_results_are_dropped() {
        let root = temp_root("stale");
        let entries = vec![AppEntry::new("Notepad", r"C:\Windows\notepad.exe", true)];
        let files = TestFiles {
            paths: vec![PathBuf::from(r"C:\tmp\report.txt")],
            unavailable: false,
        };
        let mut core = make_core_with(&root, Config::default(), entries, files, false);
        core.on_input("note");
        let generation = core.generation();
        let before: Vec<String> = core.rows().iter().map(|r| r.item.title.clone()).collect();

        // Old generation response is ignored.
        let applied = core.apply_file_results(
            generation.wrapping_sub(1),
            Ok(vec![PathBuf::from(r"C:\tmp\stale.txt")]),
        );
        assert!(!applied);
        let after: Vec<String> = core.rows().iter().map(|r| r.item.title.clone()).collect();
        assert_eq!(before, after);
        assert!(!after.iter().any(|t| t == "stale.txt"));

        // Current generation replaces the file results.
        let applied =
            core.apply_file_results(generation, Ok(vec![PathBuf::from(r"C:\tmp\fresh.txt")]));
        assert!(applied);
        let titles: Vec<_> = core.rows().iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(titles, vec!["Notepad", "fresh.txt"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn index_ready_reruns_active_search_and_keeps_file_results() {
        let root = temp_root("indexready");
        let index = AppIndex::pending_scan();
        let files = TestFiles {
            paths: vec![PathBuf::from(r"C:\tmp\report.txt")],
            unavailable: false,
        };
        let mut core = make_core_with_index(&root, Config::default(), index.clone(), files, false);
        core.on_input("note");
        let titles: Vec<_> = core.rows().iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(titles, vec!["report.txt"], "scan still pending: files only");
        assert!(
            !core.on_index_ready(),
            "index not ready yet must be ignored"
        );
        let titles: Vec<_> = core.rows().iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(titles, vec!["report.txt"]);

        index.finish_scan(vec![AppEntry::new(
            "Notepad",
            r"C:\Windows\notepad.exe",
            true,
        )]);
        assert!(core.on_index_ready());
        let titles: Vec<_> = core.rows().iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(titles, vec!["Notepad", "report.txt"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn index_ready_is_ignored_after_hide_or_route_change() {
        let root = temp_root("indexguard");
        let index = AppIndex::pending_scan();
        let mut core = make_core_with_index(
            &root,
            Config::default(),
            index.clone(),
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            false,
        );
        index.finish_scan(vec![AppEntry::new(
            "Notepad",
            r"C:\Windows\notepad.exe",
            true,
        )]);

        core.on_input("note");
        core.on_hide();
        assert!(!core.on_index_ready(), "hidden popup must not rerun");
        assert!(core.rows().is_empty());

        core.on_input("note");
        let generation = core.generation();
        core.on_input(">echo hi");
        assert!(!core.on_index_ready(), "non-search route must not rerun");
        assert_eq!(
            core.rows()[0].item.action,
            Action::RunCommand {
                script: "echo hi".to_string()
            }
        );
        core.activate_selected().expect("run command");
        assert_eq!(core.generation(), generation.wrapping_add(1));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn index_ready_uses_latest_query_after_input_changed() {
        let root = temp_root("indexlatest");
        let index = AppIndex::pending_scan();
        let mut core = make_core_with_index(
            &root,
            Config::default(),
            index.clone(),
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            false,
        );
        core.on_input("note");
        core.on_input("pad");
        index.finish_scan(vec![
            AppEntry::new("Notepad", r"C:\Windows\notepad.exe", true),
            AppEntry::new("Notepad++", r"C:\Apps\npp.exe", true),
        ]);
        assert!(core.on_index_ready());
        let titles: Vec<_> = core.rows().iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(titles.len(), 2);
        assert!(titles.contains(&"Notepad"));
        assert!(titles.contains(&"Notepad++"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hide_clears_rows_and_releases_capacity() {
        let root = temp_root("hide");
        let entries = vec![AppEntry::new("Notepad", r"C:\Windows\notepad.exe", true)];
        let files = TestFiles {
            paths: vec![PathBuf::from(r"C:\tmp\report.txt")],
            unavailable: false,
        };
        let mut core = make_core_with(&root, Config::default(), entries, files, false);
        core.on_input("note");
        assert_eq!(core.rows().len(), 2);
        let old_generation = core.generation();
        core.on_hide();
        assert!(core.rows().is_empty());
        assert_eq!(core.rows_capacity(), 0);
        assert_eq!(core.current_apps_capacity(), 0);
        assert_eq!(core.generation(), old_generation.wrapping_add(1));
        assert_eq!(core.history().last_query(), "note");
        let applied = core.apply_file_results(old_generation, Ok(vec![PathBuf::from("x")]));
        assert!(!applied);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pinyin_full_initials_mixed_direct_and_case_matching() {
        let root = temp_root("pinyin");
        let records = vec![
            AppRecord {
                name: "记事本".to_string(),
                path: PathBuf::from(r"C:\Windows\notepad.exe"),
                icon_source: None,
            },
            AppRecord {
                name: "微信".to_string(),
                path: PathBuf::from(r"C:\Apps\WeChat.exe"),
                icon_source: None,
            },
        ];
        let entries = app_entries_from_records(&records, true);
        let mut core = make_core_with(
            &root,
            Config::default(),
            entries,
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            false,
        );
        for query in ["jishiben", "jsb", "JiShiBen", "记事本"] {
            core.on_input(query);
            assert_eq!(
                core.rows().first().map(|r| r.item.title.as_str()),
                Some("记事本"),
                "query {query} should match 记事本"
            );
        }
        for query in ["weixin", "wx", "WeiXin", "微信"] {
            core.on_input(query);
            assert_eq!(
                core.rows().first().map(|r| r.item.title.as_str()),
                Some("微信"),
                "query {query} should match 微信"
            );
        }
        // Case-insensitive direct match.
        let latin = vec![AppEntry::new("Notepad", r"C:\Windows\notepad.exe", true)];
        let mut core = make_core_with(
            &root,
            Config::default(),
            latin,
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            false,
        );
        core.on_input("NOTE");
        assert_eq!(core.rows()[0].item.title, "Notepad");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn open_failure_sets_localized_status() {
        let root = temp_root("fail");
        let mut core = make_core_with(
            &root,
            Config::default(),
            Vec::new(),
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            true,
        );
        let file = root.join("x.txt");
        std::fs::write(&file, b"x").expect("write");
        core.on_input(&file.display().to_string());
        let err = core.activate_selected().expect_err("open fails");
        assert!(err.contains("open failed"));
        assert_eq!(
            core.last_status(),
            Some(core.i18n().t("status.open_failed").as_str())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn popup_history_policies_are_applied() {
        let root = temp_root("history");
        let mut config = Config::default();
        config.history.last_query = zr_core::history::LastQueryPolicy::SelectAll;
        let mut core = make_core_with(
            &root,
            config,
            Vec::new(),
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            false,
        );
        core.on_input("abc");
        let input = core.on_popup_show();
        assert_eq!(input.text, "abc");
        assert_eq!(input.selection, SelectionBehavior::SelectAll);

        let mut config = Config::default();
        config.history.last_query = zr_core::history::LastQueryPolicy::Clear;
        let mut core = make_core_with(
            &root,
            config,
            Vec::new(),
            TestFiles {
                paths: Vec::new(),
                unavailable: false,
            },
            false,
        );
        core.on_input("abc");
        let input = core.on_popup_show();
        assert_eq!(input.text, "");
        assert_eq!(core.history().last_query(), "");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn row_context_flags_match_row_source_and_file_existence() {
        let root = temp_root("rowctx");
        let existing = root.join("report.txt");
        std::fs::write(&existing, b"data").expect("write file");
        let entries = vec![AppEntry::new("Notepad", r"C:\Windows\notepad.exe", true)];
        let files = TestFiles {
            paths: vec![existing.clone()],
            unavailable: false,
        };
        let mut core = make_core_with(&root, Config::default(), entries, files, false);
        core.on_input("note");
        assert_eq!(core.rows().len(), 2);

        let app = core.row_context(0).expect("app context");
        assert_eq!(app.title, "Notepad");
        assert_eq!(app.path, Some(PathBuf::from(r"C:\Windows\notepad.exe")));
        assert!(app.can_copy);
        assert!(app.can_copy_path);
        // M9/E1 (user decision): app rows are deletable — the recycled target
        // is the resolved exe path, never the Start Menu .lnk.
        assert!(app.can_delete, "M9/E1: app rows can be recycled");
        // M12/G5: app rows edit the exe binary, not a document — grayed out.
        assert!(!app.can_edit, "M12/G5: app rows stay grayed for edit");

        let file = core.row_context(1).expect("file context");
        assert_eq!(file.path, Some(existing.clone()));
        assert!(file.can_copy);
        assert!(file.can_copy_path);
        assert!(file.can_delete, "existing file row can be recycled");
        assert!(file.can_edit, "M12/G5: existing file rows open in editor");
        let app_target = core.row_target(0).expect("app target");
        core.delete_row_target(&app_target, true)
            .expect("app delete ok");
        assert_eq!(
            core.controller().shell().recycled,
            vec![PathBuf::from(r"C:\Windows\notepad.exe")],
            "the exe path (not a .lnk) goes to the recycle service"
        );
        assert!(core.row_context(99).is_none());

        core.on_input(">echo hi");
        let command = core.row_context(0).expect("command context");
        assert!(!command.can_copy_path);
        assert!(!command.can_delete, "path-less rows stay grayed (M9/E1)");
        assert!(!command.can_edit, "M12/G5: path-less rows stay grayed");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m12g5_edit_targets_existing_files_and_uses_configured_editor() {
        let root = temp_root("edit-g5");
        let file = root.join("note.txt");
        std::fs::write(&file, b"hello").expect("write file");
        let dir = root.join("folder");
        std::fs::create_dir(&dir).expect("mkdir");
        let ghost = root.join("gone.txt");

        let mut config = Config::default();
        config.general.editor_path = r"C:\Tools\myeditor.exe".to_string();
        let entries = vec![AppEntry::new("Notepad", r"C:\Windows\notepad.exe", true)];
        let files = TestFiles {
            paths: vec![file.clone(), ghost.clone()],
            unavailable: false,
        };
        let mut core = make_core_with(&root, config, entries, files, false);

        // File rows: existing file editable, missing file grayed.
        core.on_input("note");
        let fi = core
            .rows()
            .iter()
            .position(|r| r.item.title == "note.txt")
            .expect("file row");
        let ai = core
            .rows()
            .iter()
            .position(|r| r.item.title == "Notepad")
            .expect("app row");
        let gi = core
            .rows()
            .iter()
            .position(|r| r.item.title == "gone.txt")
            .expect("ghost row");
        assert!(core.row_context(fi).expect("fctx").can_edit);
        assert!(!core.row_context(ai).expect("actx").can_edit);
        assert!(
            !core.row_context(gi).expect("gctx").can_edit,
            "M12/G5: missing file stays grayed"
        );
        let ftarget = core.row_target(fi).expect("ftarget");
        core.edit_row_target(&ftarget).expect("edit file row ok");
        let shell = core.controller().shell();
        assert_eq!(shell.commands.len(), 1, "only the edit call reached shell");
        assert_eq!(shell.commands[0].0, r"C:\Tools\myeditor.exe");
        assert_eq!(shell.commands[0].1, vec![file.to_string_lossy()]);

        // App row target is skipped silently (menu would be grayed anyway).
        let atarget = core.row_target(ai).expect("atarget");
        core.edit_row_target(&atarget).expect("app edit is a skip");
        assert_eq!(core.controller().shell().commands.len(), 1);

        // Path rows: existing FILE editable, DIRECTORY grayed.
        let dir_text = dir.display().to_string();
        core.on_input(&dir_text);
        assert_eq!(core.rows().len(), 1);
        assert!(
            !core.row_context(0).expect("dctx").can_edit,
            "M12/G5: directory path rows stay grayed"
        );
        let file_text = file.display().to_string();
        core.on_input(&file_text);
        assert!(core.row_context(0).expect("pctx").can_edit);
        let ptarget = core.row_target(0).expect("ptarget");
        core.edit_row_target(&ptarget).expect("edit path row ok");
        assert_eq!(core.controller().shell().commands.len(), 2);
        assert_eq!(core.controller().shell().commands[1].1, vec![file_text]);

        // Stale target: reports target_changed, never touches the shell.
        let mut stale = ptarget.clone();
        stale.title = "vanished".to_string();
        core.edit_row_target(&stale).expect("stale is Ok");
        assert_eq!(core.controller().shell().commands.len(), 2);
        assert_eq!(
            core.last_status(),
            Some(core.i18n().t("status.target_changed").as_str())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m8a2_reveal_targets_app_file_and_path_rows_with_existing_paths() {
        let root = temp_root("reveal");
        let existing = root.join("report.txt");
        std::fs::write(&existing, b"data").expect("write file");
        let entries = vec![
            AppEntry::new("Notepad", r"C:\Windows\notepad.exe", true),
            // M8/A2: an indexed app whose target is gone (moved install).
            AppEntry::new("Ghostapp", r"Z:\gone\ghost.exe", true),
        ];
        let files = TestFiles {
            paths: vec![existing.clone()],
            unavailable: false,
        };
        let mut core = make_core_with(&root, Config::default(), entries, files, false);
        core.on_input("note");
        assert_eq!(core.rows().len(), 2);

        // M8/A2: the app row now reveals its resolved exe target.
        let app = core.row_context(0).expect("app context");
        assert!(app.can_reveal, "M8/A2: app rows reveal the resolved exe");
        let file = core.row_context(1).expect("file context");
        assert!(file.can_reveal, "file rows can be revealed");

        let target = core.row_target(1).expect("file target");
        core.reveal_row_target(&target).expect("reveal ok");
        assert_eq!(
            core.controller().shell().opened.last(),
            Some(&existing),
            "the row path itself goes to the shell (dir/file choice lives there)"
        );

        // M8/A2: revealing the app row targets the resolved exe path itself
        // (dir-vs-file handling lives in the shell layer; the .lnk never
        // surfaces because the index stores the resolved target).
        let app_target = core.row_target(0).expect("app target");
        core.reveal_row_target(&app_target).expect("app reveal ok");
        assert_eq!(
            core.controller().shell().opened.last(),
            Some(&std::path::PathBuf::from(r"C:\Windows\notepad.exe")),
            "app reveal sends the exe target path"
        );
        // A nonexistent target stays grayed and never reaches the shell.
        core.on_input("ghost");
        let gi = core
            .rows()
            .iter()
            .position(|r| r.item.title == "Ghostapp")
            .expect("ghost app row present");
        let ghost = core.row_context(gi).expect("ghost context");
        assert!(!ghost.can_reveal, "M8/A2: missing path stays grayed");
        let ghost_target = core.row_target(gi).expect("ghost target");
        core.reveal_row_target(&ghost_target)
            .expect("ghost reveal is a skip");
        assert_eq!(core.controller().shell().opened.len(), 2);

        // A stale target reports target_changed and never calls the shell.
        let mut stale = target.clone();
        stale.title = "vanished".to_string();
        core.reveal_row_target(&stale).expect("stale is Ok");
        // M8/A2: two shell calls so far (file row + app exe), stale adds none.
        assert_eq!(core.controller().shell().opened.len(), 2);
        assert_eq!(
            core.last_status(),
            Some(core.i18n().t("status.target_changed").as_str())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_cancel_is_noop_and_confirm_recycles_and_removes_row() {
        let root = temp_root("delete");
        let existing = root.join("victim.txt");
        std::fs::write(&existing, b"data").expect("write file");
        let files = TestFiles {
            paths: vec![existing.clone()],
            unavailable: false,
        };
        let mut core = make_core_with(&root, Config::default(), Vec::new(), files, false);
        core.on_input("victim");
        assert_eq!(core.rows().len(), 1);
        assert_eq!(
            core.rows()[0].item.action,
            Action::OpenFile {
                path: existing.clone()
            }
        );

        core.delete_row(0, false).expect("cancel no-op");
        assert!(core.controller().shell().recycled.is_empty());
        assert_eq!(core.rows().len(), 1);
        assert!(existing.exists());
        assert_eq!(core.last_status(), None);

        core.delete_row(0, true).expect("confirmed delete");
        assert_eq!(core.controller().shell().recycled, vec![existing.clone()]);
        assert!(core.rows().is_empty());
        assert_eq!(
            core.last_status(),
            Some(core.i18n().t("status.deleted").as_str())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn activation_reports_hide_for_launches_and_stays_for_copy_or_failure() {
        let root = temp_root("outcome");
        let existing = root.join("open.txt");
        std::fs::write(&existing, b"data").expect("write file");
        let files = TestFiles {
            paths: vec![existing.clone()],
            unavailable: false,
        };
        let mut core = make_core_with(&root, Config::default(), Vec::new(), files, false);
        core.on_input("open");
        let outcome = core.activate_index(0);
        assert!(outcome.result.is_ok());
        assert!(outcome.hide);
        assert_eq!(core.controller().shell().opened, vec![existing]);

        core.on_input("1+1");
        let outcome = core.activate_index(0);
        assert!(outcome.result.is_ok());
        assert!(!outcome.hide);
        assert_eq!(core.controller().clipboard().text.as_deref(), Some("2"));
        assert_eq!(
            core.last_status(),
            Some(core.i18n().t("status.copied").as_str())
        );

        let mut failing = make_core_with(
            &root,
            Config::default(),
            Vec::new(),
            TestFiles {
                paths: vec![root.join("open.txt")],
                unavailable: false,
            },
            true,
        );
        failing.on_input("open");
        let outcome = failing.activate_index(0);
        assert!(outcome.result.is_err());
        assert!(!outcome.hide);
        assert_eq!(
            failing.last_status(),
            Some(failing.i18n().t("status.open_failed").as_str())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn row_copy_title_and_path_use_clipboard_and_localized_status() {
        let root = temp_root("rowcopy");
        let existing = root.join("report.txt");
        std::fs::write(&existing, b"data").expect("write file");
        let entries = vec![AppEntry::new("Notepad", r"C:\Windows\notepad.exe", true)];
        let files = TestFiles {
            paths: vec![existing.clone()],
            unavailable: false,
        };
        let mut core = make_core_with(&root, Config::default(), entries, files, false);
        core.on_input("note");
        core.copy_row_title(0).expect("copy title");
        assert_eq!(
            core.controller().clipboard().text.as_deref(),
            Some("Notepad")
        );
        assert_eq!(
            core.last_status(),
            Some(core.i18n().t("status.copied").as_str())
        );

        core.copy_row_path(1).expect("copy path");
        assert_eq!(
            core.controller().clipboard().text.as_deref(),
            Some(existing.to_string_lossy().as_ref())
        );
        assert_eq!(
            core.last_status(),
            Some(core.i18n().t("status.copied_path").as_str())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn modal_refresh_delete_still_targets_original_row() {
        let root = temp_root("modal-delete");
        let original = root.join("original-victim.txt");
        let replacement = root.join("replacement.txt");
        std::fs::write(&original, b"a").expect("write original");
        std::fs::write(&replacement, b"b").expect("write replacement");
        let files = TestFiles {
            paths: vec![original.clone(), replacement.clone()],
            unavailable: false,
        };
        let mut core = make_core_with(&root, Config::default(), Vec::new(), files, false);
        core.on_input("txt");
        assert_eq!(core.rows().len(), 2);
        let target = core.row_target(0).expect("target snapshot");
        assert_eq!(target.path.as_deref(), Some(original.as_path()));
        assert_eq!(target.source, ItemSource::File);

        // Async refresh arrives while the row confirm dialog is open: row 0 is
        // now a different file, while the original target moved to row 1.
        let generation = core.generation();
        assert!(
            core.apply_file_results(generation, Ok(vec![replacement.clone(), original.clone()]))
        );
        assert_eq!(core.rows()[0].item.title, "replacement.txt");
        assert_eq!(core.resolve_row_target(&target), Some(1));

        core.delete_row_target(&target, true)
            .expect("delete resolved target");
        assert_eq!(
            core.controller().shell().recycled,
            vec![original],
            "must recycle the original target, not the row now at the old index"
        );
        let titles: Vec<_> = core.rows().iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(titles, vec!["replacement.txt"]);
        assert_eq!(
            core.last_status(),
            Some(core.i18n().t("status.deleted").as_str())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_target_is_not_deleted_and_sets_target_changed_status() {
        let root = temp_root("missing-target");
        let victim = root.join("victim.txt");
        let other = root.join("other.txt");
        std::fs::write(&victim, b"a").expect("write victim");
        std::fs::write(&other, b"b").expect("write other");
        let files = TestFiles {
            paths: vec![victim.clone()],
            unavailable: false,
        };
        let mut core = make_core_with(&root, Config::default(), Vec::new(), files, false);
        core.on_input("victim");
        let target = core.row_target(0).expect("target snapshot");
        assert_eq!(target.path.as_deref(), Some(victim.as_path()));

        // Refresh removes the target while the confirmation dialog is open.
        let generation = core.generation();
        assert!(core.apply_file_results(generation, Ok(vec![other.clone()])));
        assert_eq!(core.resolve_row_target(&target), None);

        core.delete_row_target(&target, true)
            .expect("missing target is a safe no-op");
        assert!(
            core.controller().shell().recycled.is_empty(),
            "missing target must never be recycled"
        );
        let titles: Vec<_> = core.rows().iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(titles, vec!["other.txt"]);
        assert_eq!(
            core.last_status(),
            Some(core.i18n().t("status.target_changed").as_str())
        );

        // Copy by target also skips and reports status instead of copying a
        // different row.
        core.copy_row_target(&target, false)
            .expect("missing copy target no-op");
        assert_eq!(core.controller().clipboard().text, None);
        assert_eq!(
            core.last_status(),
            Some(core.i18n().t("status.target_changed").as_str())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn explicit_path_row_can_be_moved_to_recycle_bin_like_file_row() {
        let root = temp_root("path-delete");
        let target_file = root.join("explicit path.txt");
        std::fs::write(&target_file, b"a").expect("write file");
        let mut core = make_core(&root);
        core.on_input(&target_file.display().to_string());
        assert_eq!(core.rows().len(), 1);
        assert_eq!(core.rows()[0].item.source, ItemSource::Path);
        assert!(core.row_context(0).expect("path context").can_delete);
        let target = core.row_target(0).expect("path target");
        core.delete_row_target(&target, true)
            .expect("explicit path delete");
        assert_eq!(core.controller().shell().recycled, vec![target_file]);
        assert_eq!(
            core.last_status(),
            Some(core.i18n().t("status.deleted").as_str())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mailbox_generation_guard_keeps_newer_result_on_out_of_order_publish() {
        let slot: Arc<Mutex<AsyncFileResult>> = Arc::new(Mutex::new(None));
        let now = Instant::now();
        assert!(publish_async_result(
            &slot,
            7,
            Ok(vec![PathBuf::from(r"C:\tmp\new.txt")]),
            now
        ));
        // Older generation arriving late must not overwrite the mailbox.
        assert!(!publish_async_result(
            &slot,
            6,
            Ok(vec![PathBuf::from(r"C:\tmp\old.txt")]),
            now
        ));
        let (generation, result, _) = slot.lock().unwrap().take().expect("mailbox entry");
        assert_eq!(generation, 7);
        assert_eq!(result, Ok(vec![PathBuf::from(r"C:\tmp\new.txt")]));

        // Positive control: a newer generation replaces the previous slot.
        assert!(publish_async_result(
            &slot,
            8,
            Ok(vec![PathBuf::from(r"C:\tmp\v8.txt")]),
            now
        ));
        assert!(publish_async_result(
            &slot,
            9,
            Ok(vec![PathBuf::from(r"C:\tmp\v9.txt")]),
            now
        ));
        let (generation, result, _) = slot.lock().unwrap().take().expect("mailbox entry");
        assert_eq!(generation, 9);
        assert_eq!(result, Ok(vec![PathBuf::from(r"C:\tmp\v9.txt")]));
    }

    type SearchReplySender = Sender<Result<Vec<PathBuf>, FileSearchError>>;

    struct ManualFiles {
        pending: Arc<Mutex<Vec<SearchReplySender>>>,
    }

    impl FileSearchService for ManualFiles {
        fn probe(&mut self) -> bool {
            true
        }

        fn search(
            &mut self,
            _query: &str,
            _max_results: usize,
        ) -> Result<Vec<PathBuf>, FileSearchError> {
            Ok(Vec::new())
        }

        fn search_async(
            &mut self,
            _query: &str,
            _max_results: usize,
        ) -> Receiver<Result<Vec<PathBuf>, FileSearchError>> {
            let (tx, rx) = mpsc::channel();
            self.pending.lock().expect("pending lock").push(tx);
            rx
        }
    }

    #[test]
    fn waiter_thread_is_reused_across_queries_and_newest_result_applies() {
        let root = temp_root("waiter-reuse");
        let pending: Arc<Mutex<Vec<SearchReplySender>>> = Arc::new(Mutex::new(Vec::new()));
        let files = ManualFiles {
            pending: Arc::clone(&pending),
        };
        let controller = Controller::new(
            TestShell {
                opened: Vec::new(),
                urls: Vec::new(),
                commands: Vec::new(),
                temp_scripts: Vec::new(),
                recycled: Vec::new(),
                fail: false,
            },
            TestClipboard { text: None },
            test_env(&root),
            TestClock,
            Config::default(),
            AppIndex::preloaded(Vec::new()),
            Some(files),
        )
        .with_pins(zr_core::pins::PinStore::new(), root.join("pinned.toml"));
        let mut core = AppCore::new(controller, I18n::new("zh-CN", "zh-CN"));
        let (wake_tx, wake_rx) = mpsc::channel();
        core.set_async_wake(Arc::new(move || {
            let _ = wake_tx.send(());
        }));

        let spawns_before = WAITER_SPAWNS.load(std::sync::atomic::Ordering::SeqCst);
        core.on_input("a");
        core.on_input("b");
        core.on_input("c");
        let senders: Vec<_> = pending.lock().expect("pending lock").clone();
        assert_eq!(senders.len(), 3);
        senders[0]
            .send(Ok(vec![PathBuf::from(r"C:\tmp\a.txt")]))
            .expect("send a");
        wake_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("wake a");
        senders[1]
            .send(Ok(vec![PathBuf::from(r"C:\tmp\b.txt")]))
            .expect("send b");
        wake_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("wake b");
        senders[2]
            .send(Ok(vec![PathBuf::from(r"C:\tmp\c.txt")]))
            .expect("send c");
        wake_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("wake c");

        assert_eq!(
            WAITER_SPAWNS.load(std::sync::atomic::Ordering::SeqCst),
            spawns_before + 1,
            "one reusable waiter thread serves all three queries"
        );
        assert!(core.poll_async_files(), "newest result should apply");
        let titles: Vec<_> = core.rows().iter().map(|r| r.item.title.as_str()).collect();
        assert_eq!(titles, vec!["c.txt"]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
