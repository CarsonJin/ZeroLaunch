//! Everything IPC file search: background worker thread owning the
//! `everything-ipc` client, silent degradation when Everything is absent or
//! not running, and a 60-second recovery probe while unavailable.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use everything_ipc::wm::{EverythingClient, IpcError, QueryList, RequestFlags, SearchFlags, Sort};
use zr_core::platform::{FileSearchError, FileSearchService};

/// Recovery probe interval while Everything is unavailable (plan §5.4).
pub const RECOVERY_PROBE_INTERVAL: Duration = Duration::from_secs(60);

/// Per-query IPC wait timeout.
pub const QUERY_TIMEOUT: Duration = Duration::from_secs(3);

/// Events emitted by the worker for logging (zr-app maps them to log levels).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EverythingEvent {
    /// Initial probe succeeded (Everything reachable).
    Available,
    /// Everything became unreachable (emitted once per transition).
    Unavailable,
    /// Everything became reachable again after being unavailable.
    Recovered,
    /// A query succeeded (debug-level timing/count record).
    QueryOk {
        query: String,
        elapsed_ms: u64,
        count: usize,
    },
    /// A query failed (debug-level; `Unavailable` transitions are separate).
    QueryError { query: String, error: String },
}

/// Backend abstraction so worker logic can be tested without Everything.
pub trait SearchBackend: Send + 'static {
    /// Cheap reachability check.
    fn probe(&mut self) -> bool;
    /// Runs one query; `regex` reflects the configured search mode.
    fn search(
        &mut self,
        query: &str,
        max_results: usize,
        regex: bool,
    ) -> Result<Vec<PathBuf>, FileSearchError>;
}

/// Production backend: lazily creates and owns the `EverythingClient` on the
/// worker thread (the crate's reply window must live on a consistent thread).
struct EverythingBackend {
    client: Option<EverythingClient>,
}

impl EverythingBackend {
    fn new() -> Self {
        Self { client: None }
    }

    fn request_flags() -> RequestFlags {
        // Plan §5.4: request only file name + full path.
        RequestFlags::FileName | RequestFlags::FullPathAndFileName
    }
}

/// Pure predicate for backend readiness (IPC reachable AND database loaded).
pub fn ipc_ready(ipc_available: bool, db_loaded: bool) -> bool {
    ipc_available && db_loaded
}

/// Search flags for the configured search mode (`in` = no Regex, `regex` = Regex).
pub fn search_flags_for(regex: bool) -> SearchFlags {
    if regex {
        SearchFlags::Regex
    } else {
        SearchFlags::empty()
    }
}

impl SearchBackend for EverythingBackend {
    fn probe(&mut self) -> bool {
        if let Some(client) = &self.client {
            if client.is_ipc_available() {
                // Require a loaded DB: a running Everything with no database
                // would accept queries but time out after 3s (M2 known issue 2).
                return ipc_ready(true, client.is_db_loaded());
            }
            // IPC window disappeared (Everything exited): drop the client.
            self.client = None;
            return false;
        }
        match EverythingClient::new() {
            Ok(client) => {
                let ipc = client.is_ipc_available();
                let ready = ipc_ready(ipc, ipc && client.is_db_loaded());
                if ipc {
                    self.client = Some(client);
                }
                ready
            }
            Err(_) => false,
        }
    }

    fn search(
        &mut self,
        query: &str,
        max_results: usize,
        regex: bool,
    ) -> Result<Vec<PathBuf>, FileSearchError> {
        let search_flags = search_flags_for(regex);
        let result = {
            let Some(client) = self.client.as_ref() else {
                return Err(FileSearchError::Unavailable);
            };
            client
                .query_wait(query)
                .search_flags(search_flags)
                .request_flags(Self::request_flags())
                .sort(Sort::NameAscending)
                .offset(0)
                .max_results(max_results as u32)
                .timeout(QUERY_TIMEOUT)
                .call()
        };
        match result {
            Ok(list) => Ok(extract_paths(&list, max_results)),
            Err(err) => {
                let mapped = map_ipc_error(err);
                if matches!(mapped, FileSearchError::Unavailable) {
                    // Drop the client on this worker thread; next probe rebuilds it.
                    self.client = None;
                }
                Err(mapped)
            }
        }
    }
}

/// Maps `everything-ipc` errors to the core error type.
pub fn map_ipc_error(err: IpcError) -> FileSearchError {
    match err {
        IpcError::Query(msg) => FileSearchError::Query(msg.to_string()),
        IpcError::NoIpcWindow
        | IpcError::CreateReplyWindow
        | IpcError::Send
        | IpcError::Timeout => FileSearchError::Unavailable,
    }
}

/// Extracts full paths from a query result list.
pub fn extract_paths(list: &QueryList, max_results: usize) -> Vec<PathBuf> {
    list.iter()
        .filter_map(|item| item.get_string(RequestFlags::FullPathAndFileName))
        .filter(|s| !s.is_empty())
        .take(max_results)
        .map(PathBuf::from)
        .collect()
}

enum WorkerRequest {
    Search {
        query: String,
        max_results: usize,
        reply: Sender<Result<Vec<PathBuf>, FileSearchError>>,
    },
    ProbeNow {
        reply: Sender<bool>,
    },
    SetRegex {
        regex: bool,
    },
    Shutdown,
}

struct WorkerState {
    backend: Box<dyn SearchBackend>,
    regex: bool,
    probe_interval: Duration,
    available: Option<bool>,
    next_probe: Instant,
    on_event: Box<dyn Fn(EverythingEvent) + Send + 'static>,
}

impl WorkerState {
    fn emit(&self, event: EverythingEvent) {
        (self.on_event)(event);
    }

    fn apply_availability(&mut self, ok: bool) {
        let previous = self.available;
        match (previous, ok) {
            (Some(true), true) | (Some(false), false) => {}
            (None, true) => self.emit(EverythingEvent::Available),
            (None, false) | (Some(true), false) => self.emit(EverythingEvent::Unavailable),
            (Some(false), true) => self.emit(EverythingEvent::Recovered),
        }
        self.available = Some(ok);
        if !ok {
            self.next_probe = Instant::now() + self.probe_interval;
        }
    }

    fn probe_now(&mut self) -> bool {
        let ok = self.backend.probe();
        self.apply_availability(ok);
        ok
    }

    fn search(&mut self, query: &str, max_results: usize) -> Result<Vec<PathBuf>, FileSearchError> {
        if max_results == 0 {
            return Ok(Vec::new());
        }
        if self.available != Some(true) {
            let now = Instant::now();
            if self.available == Some(false) && now < self.next_probe {
                // Recovery re-probe is rate-limited to once per interval.
                self.emit(EverythingEvent::QueryError {
                    query: query.to_string(),
                    error: "unavailable".to_string(),
                });
                return Err(FileSearchError::Unavailable);
            }
            if !self.probe_now() {
                self.emit(EverythingEvent::QueryError {
                    query: query.to_string(),
                    error: "unavailable".to_string(),
                });
                return Err(FileSearchError::Unavailable);
            }
        } else if !self.backend.probe() {
            // Cheap readiness re-check before every query (IPC + DB loaded);
            // avoids blocking a query for the full timeout when Everything's
            // database was unloaded or the service stopped.
            self.apply_availability(false);
            self.emit(EverythingEvent::QueryError {
                query: query.to_string(),
                error: "unavailable".to_string(),
            });
            return Err(FileSearchError::Unavailable);
        }
        let started = Instant::now();
        match self.backend.search(query, max_results, self.regex) {
            Ok(paths) => {
                self.emit(EverythingEvent::QueryOk {
                    query: query.to_string(),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    count: paths.len(),
                });
                Ok(paths)
            }
            Err(FileSearchError::Unavailable) => {
                self.apply_availability(false);
                self.emit(EverythingEvent::QueryError {
                    query: query.to_string(),
                    error: "unavailable".to_string(),
                });
                Err(FileSearchError::Unavailable)
            }
            Err(FileSearchError::Query(msg)) => {
                self.emit(EverythingEvent::QueryError {
                    query: query.to_string(),
                    error: msg.clone(),
                });
                Err(FileSearchError::Query(msg))
            }
        }
    }
}

fn worker_main(
    backend: Box<dyn SearchBackend>,
    regex: bool,
    probe_interval: Duration,
    on_event: Box<dyn Fn(EverythingEvent) + Send + 'static>,
    rx: Receiver<WorkerRequest>,
) {
    let mut state = WorkerState {
        backend,
        regex,
        probe_interval,
        available: None,
        next_probe: Instant::now(),
        on_event,
    };
    // Initial probe asynchronously on this worker thread.
    state.probe_now();
    let mut pending: VecDeque<WorkerRequest> = VecDeque::new();
    loop {
        let message = if let Some(msg) = pending.pop_front() {
            msg
        } else if state.available == Some(false) {
            let wait = state.next_probe.saturating_duration_since(Instant::now());
            match rx.recv_timeout(wait) {
                Ok(msg) => msg,
                Err(RecvTimeoutError::Timeout) => {
                    state.probe_now();
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(msg) => msg,
                Err(_) => break,
            }
        };
        match message {
            WorkerRequest::Search {
                query,
                max_results,
                reply,
            } => {
                // Coalesce queued searches: while one search runs, every key
                // press may enqueue another request. Drain the ready queue,
                // keep only the latest Search, and cancel superseded ones
                // immediately (no backend call, no event) so neither the
                // worker queue nor the waiter thread accumulates per-query
                // work. Non-search controls keep their arrival order.
                let mut latest = (query, max_results, reply);
                let mut controls: Vec<WorkerRequest> = Vec::new();
                while let Ok(next) = rx.try_recv() {
                    match next {
                        WorkerRequest::Search {
                            query,
                            max_results,
                            reply,
                        } => {
                            let (_, _, superseded) =
                                std::mem::replace(&mut latest, (query, max_results, reply));
                            let _ = superseded.send(Err(FileSearchError::Unavailable));
                        }
                        other => controls.push(other),
                    }
                }
                let (query, max_results, reply) = latest;
                let result = state.search(&query, max_results);
                let _ = reply.send(result);
                for control in controls.into_iter().rev() {
                    pending.push_front(control);
                }
            }
            WorkerRequest::ProbeNow { reply } => {
                let ok = state.probe_now();
                let _ = reply.send(ok);
            }
            WorkerRequest::SetRegex { regex } => {
                state.regex = regex;
            }
            WorkerRequest::Shutdown => break,
        }
    }
}

/// Handle to the Everything worker thread.
pub struct EverythingService {
    tx: Sender<WorkerRequest>,
    thread: Option<JoinHandle<()>>,
}

impl EverythingService {
    /// Starts the production worker (`everything-ipc` backend).
    pub fn start(
        regex: bool,
        probe_interval: Duration,
        on_event: impl Fn(EverythingEvent) + Send + 'static,
    ) -> Result<Self, String> {
        Self::start_with_backend(EverythingBackend::new(), regex, probe_interval, on_event)
    }

    /// Starts the worker with a custom backend (used by tests).
    pub fn start_with_backend(
        backend: impl SearchBackend,
        regex: bool,
        probe_interval: Duration,
        on_event: impl Fn(EverythingEvent) + Send + 'static,
    ) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("zerolaunch-everything".to_string())
            .spawn(move || {
                worker_main(
                    Box::new(backend),
                    regex,
                    probe_interval,
                    Box::new(on_event),
                    rx,
                )
            })
            .map_err(|e| format!("failed to spawn Everything worker: {e}"))?;
        Ok(Self {
            tx,
            thread: Some(thread),
        })
    }
}

impl FileSearchService for EverythingService {
    fn probe(&mut self) -> bool {
        let (reply_tx, reply_rx) = mpsc::channel();
        if self
            .tx
            .send(WorkerRequest::ProbeNow { reply: reply_tx })
            .is_err()
        {
            return false;
        }
        reply_rx.recv().unwrap_or(false)
    }

    fn search(&mut self, query: &str, max_results: usize) -> Result<Vec<PathBuf>, FileSearchError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(WorkerRequest::Search {
                query: query.to_string(),
                max_results,
                reply: reply_tx,
            })
            .map_err(|_| FileSearchError::Unavailable)?;
        reply_rx.recv().map_err(|_| FileSearchError::Unavailable)?
    }

    fn search_async(
        &mut self,
        query: &str,
        max_results: usize,
    ) -> Receiver<Result<Vec<PathBuf>, FileSearchError>> {
        let (reply_tx, reply_rx) = mpsc::channel();
        if self
            .tx
            .send(WorkerRequest::Search {
                query: query.to_string(),
                max_results,
                reply: reply_tx,
            })
            .is_err()
        {
            let (tx, rx) = mpsc::channel();
            let _ = tx.send(Err(FileSearchError::Unavailable));
            return rx;
        }
        reply_rx
    }

    fn set_regex(&mut self, regex: bool) {
        let _ = self.tx.send(WorkerRequest::SetRegex { regex });
    }
}

impl Drop for EverythingService {
    fn drop(&mut self) {
        let _ = self.tx.send(WorkerRequest::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct FakeBackend {
        available: Arc<AtomicBool>,
        probe_calls: Arc<AtomicUsize>,
        regex_seen: Arc<AtomicBool>,
        results: Vec<PathBuf>,
    }

    impl SearchBackend for FakeBackend {
        fn probe(&mut self) -> bool {
            self.probe_calls.fetch_add(1, Ordering::SeqCst);
            self.available.load(Ordering::SeqCst)
        }

        fn search(
            &mut self,
            query: &str,
            max_results: usize,
            regex: bool,
        ) -> Result<Vec<PathBuf>, FileSearchError> {
            self.regex_seen.store(regex, Ordering::SeqCst);
            if !self.available.load(Ordering::SeqCst) {
                return Err(FileSearchError::Unavailable);
            }
            if query == "bad" {
                return Err(FileSearchError::Query("invalid regex".to_string()));
            }
            Ok(self.results.iter().take(max_results).cloned().collect())
        }
    }

    fn wait_for(
        rx: &Receiver<EverythingEvent>,
        timeout: Duration,
        mut pred: impl FnMut(&EverythingEvent) -> bool,
    ) -> Option<EverythingEvent> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            match rx.recv_timeout(remaining) {
                Ok(event) if pred(&event) => return Some(event),
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
    }

    #[test]
    fn map_ipc_errors_split_query_from_unavailable() {
        assert_eq!(
            map_ipc_error(IpcError::NoIpcWindow),
            FileSearchError::Unavailable
        );
        assert_eq!(map_ipc_error(IpcError::Send), FileSearchError::Unavailable);
        assert_eq!(
            map_ipc_error(IpcError::Timeout),
            FileSearchError::Unavailable
        );
        assert_eq!(
            map_ipc_error(IpcError::Query("bad regex")),
            FileSearchError::Query("bad regex".to_string())
        );
    }

    #[test]
    fn ipc_ready_requires_ipc_and_database() {
        assert!(ipc_ready(true, true));
        assert!(!ipc_ready(true, false));
        assert!(!ipc_ready(false, true));
        assert!(!ipc_ready(false, false));
    }

    #[test]
    fn backend_uses_configured_flags() {
        assert_eq!(search_flags_for(false), SearchFlags::empty());
        assert_eq!(search_flags_for(true), SearchFlags::Regex);
        assert_eq!(
            EverythingBackend::request_flags(),
            RequestFlags::FileName | RequestFlags::FullPathAndFileName
        );
    }

    #[test]
    fn worker_degrades_silently_and_recovers_without_event_spam() {
        let available = Arc::new(AtomicBool::new(false));
        let probe_calls = Arc::new(AtomicUsize::new(0));
        let regex_seen = Arc::new(AtomicBool::new(false));
        let backend = FakeBackend {
            available: available.clone(),
            probe_calls: probe_calls.clone(),
            regex_seen: regex_seen.clone(),
            results: vec![
                PathBuf::from(r"C:\tmp\a.txt"),
                PathBuf::from(r"C:\tmp\b.txt"),
            ],
        };
        let (event_tx, event_rx) = mpsc::channel();
        let mut service = EverythingService::start_with_backend(
            backend,
            true,
            Duration::from_millis(40),
            move |event| {
                let _ = event_tx.send(event);
            },
        )
        .expect("worker starts");

        // Initial probe fails -> exactly one Unavailable event.
        assert_eq!(
            wait_for(&event_rx, Duration::from_secs(1), |e| matches!(
                e,
                EverythingEvent::Unavailable
            )),
            Some(EverythingEvent::Unavailable)
        );
        assert!(!service.probe());
        let results: Result<Vec<PathBuf>, _> = service.search("anything", 10);
        assert_eq!(results, Err(FileSearchError::Unavailable));

        // Wait across several recovery probe intervals; still only one
        // Unavailable event and probes keep happening (positive control).
        let calls_before = probe_calls.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(180));
        let calls_after = probe_calls.load(Ordering::SeqCst);
        assert!(
            calls_after > calls_before,
            "recovery probe should keep running while unavailable"
        );
        let mut extra_unavailable = 0;
        while let Ok(event) = event_rx.try_recv() {
            if event == EverythingEvent::Unavailable {
                extra_unavailable += 1;
            }
        }
        assert_eq!(extra_unavailable, 0);

        // Everything comes back: automatic recovery within the probe interval.
        available.store(true, Ordering::SeqCst);
        assert_eq!(
            wait_for(&event_rx, Duration::from_secs(1), |e| matches!(
                e,
                EverythingEvent::Recovered
            )),
            Some(EverythingEvent::Recovered)
        );
        assert!(service.probe());
        let paths = service
            .search("anything", 1)
            .expect("search after recovery");
        assert_eq!(paths.len(), 1);
        assert!(regex_seen.load(Ordering::SeqCst));

        // Query errors are reported distinctly and do not flip availability.
        let err = service.search("bad", 10);
        assert_eq!(
            err,
            Err(FileSearchError::Query("invalid regex".to_string()))
        );
        assert!(service.probe());

        drop(service);
        let events: Vec<_> = event_rx.try_iter().collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, EverythingEvent::QueryOk { count: 1, .. }))
        );
        assert!(events.iter().any(|e| matches!(
            e,
            EverythingEvent::QueryError { query, .. } if query == "bad"
        )));
    }

    #[test]
    fn async_search_returns_results_without_blocking_caller() {
        let available = Arc::new(AtomicBool::new(true));
        let backend = FakeBackend {
            available,
            probe_calls: Arc::new(AtomicUsize::new(0)),
            regex_seen: Arc::new(AtomicBool::new(false)),
            results: vec![PathBuf::from(r"C:\tmp\a.txt")],
        };
        let mut service =
            EverythingService::start_with_backend(backend, false, Duration::from_secs(60), |_| {})
                .expect("worker starts");
        let rx = service.search_async("a", 5);
        let got = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("async reply")
            .expect("search ok");
        assert_eq!(got, vec![PathBuf::from(r"C:\tmp\a.txt")]);
    }

    #[test]
    fn zero_max_results_returns_empty_without_backend_call() {
        let available = Arc::new(AtomicBool::new(true));
        let backend = FakeBackend {
            available,
            probe_calls: Arc::new(AtomicUsize::new(0)),
            regex_seen: Arc::new(AtomicBool::new(false)),
            results: vec![PathBuf::from(r"C:\tmp\a.txt")],
        };
        let mut service =
            EverythingService::start_with_backend(backend, false, Duration::from_secs(60), |_| {})
                .expect("worker starts");
        let paths = service.search("x", 0).expect("zero max results ok");
        assert!(paths.is_empty());
    }

    struct GatedBackend {
        executed: Arc<std::sync::Mutex<Vec<String>>>,
        started_tx: Sender<String>,
        release_rx: Receiver<()>,
    }

    impl SearchBackend for GatedBackend {
        fn probe(&mut self) -> bool {
            true
        }

        fn search(
            &mut self,
            query: &str,
            max_results: usize,
            _regex: bool,
        ) -> Result<Vec<PathBuf>, FileSearchError> {
            self.executed
                .lock()
                .expect("executed lock")
                .push(query.to_string());
            let _ = self.started_tx.send(query.to_string());
            if query == "q1" {
                let _ = self.release_rx.recv();
            }
            Ok(vec![PathBuf::from(format!(r"C:\tmp\{query}.txt"))]
                .into_iter()
                .take(max_results)
                .collect())
        }
    }

    #[test]
    fn worker_coalesces_queued_searches_and_cancels_superseded() {
        let executed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let backend = GatedBackend {
            executed: Arc::clone(&executed),
            started_tx,
            release_rx,
        };
        let mut service =
            EverythingService::start_with_backend(backend, false, Duration::from_secs(60), |_| {})
                .expect("worker starts");

        let rx1 = service.search_async("q1", 5);
        assert_eq!(
            started_rx.recv_timeout(Duration::from_secs(2)),
            Ok("q1".to_string()),
            "q1 should be running while we enqueue q2/q3"
        );
        let rx2 = service.search_async("q2", 5);
        let rx3 = service.search_async("q3", 5);
        release_tx.send(()).expect("release q1");

        let r1 = rx1
            .recv_timeout(Duration::from_secs(2))
            .expect("q1 reply")
            .expect("q1 ok");
        assert_eq!(r1, vec![PathBuf::from(r"C:\tmp\q1.txt")]);
        let r2 = rx2
            .recv_timeout(Duration::from_secs(2))
            .expect("q2 canceled reply");
        assert_eq!(r2, Err(FileSearchError::Unavailable));
        let r3 = rx3
            .recv_timeout(Duration::from_secs(2))
            .expect("q3 reply")
            .expect("q3 ok");
        assert_eq!(r3, vec![PathBuf::from(r"C:\tmp\q3.txt")]);
        assert_eq!(
            *executed.lock().expect("executed lock"),
            vec!["q1".to_string(), "q3".to_string()],
            "superseded q2 must never reach the backend"
        );
        assert_eq!(
            started_rx.recv_timeout(Duration::from_secs(2)),
            Ok("q3".to_string()),
            "only q3 should run after q1"
        );
        assert_eq!(
            started_rx.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout),
            "no extra backend search should be queued"
        );
    }
}
