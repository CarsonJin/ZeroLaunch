//! Minimal self-written logger (plan §4.7): append to one file, rotate at
//! 1 MiB, default level warn/error, `--debug` enables info/debug.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Rotation threshold (plan §4.7: >1MB, keep 1 backup).
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;

/// Log severity ordered by verbosity (`Error` lowest, `Debug` highest).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
}

impl LogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            LogLevel::Error => "ERROR",
            LogLevel::Warn => "WARN",
            LogLevel::Info => "INFO",
            LogLevel::Debug => "DEBUG",
        }
    }
}

/// Formats Unix milliseconds as `YYYY-MM-DDTHH:MM:SS.mmmZ` (UTC).
pub fn format_timestamp(unix_millis: u64) -> String {
    let secs = unix_millis / 1000;
    let millis = unix_millis % 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Howard Hinnant's `civil_from_days` algorithm (days since 1970-01-01).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

/// File logger; a `None` path keeps the logger in memory-only mode.
pub struct Logger {
    path: Option<PathBuf>,
    max_level: LogLevel,
    max_bytes: u64,
    lock: Mutex<()>,
}

impl Logger {
    pub fn new(path: Option<PathBuf>, max_level: LogLevel) -> Self {
        Self {
            path,
            max_level,
            max_bytes: MAX_LOG_BYTES,
            lock: Mutex::new(()),
        }
    }

    #[cfg(test)]
    pub fn with_limits(path: PathBuf, max_level: LogLevel, max_bytes: u64) -> Self {
        Self {
            path: Some(path),
            max_level,
            max_bytes,
            lock: Mutex::new(()),
        }
    }

    pub fn enabled(&self, level: LogLevel) -> bool {
        level <= self.max_level
    }

    pub fn log(&self, level: LogLevel, target: &str, message: &str) {
        if !self.enabled(level) {
            return;
        }
        let Some(path) = &self.path else {
            return;
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let line = format!(
            "{} [{}] {}: {}\n",
            format_timestamp(now),
            level.as_str(),
            target,
            message
        );
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = std::fs::create_dir_all(parent);
        }
        rotate_if_needed(path, self.max_bytes, line.len() as u64);
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

fn rotate_if_needed(path: &Path, max_bytes: u64, incoming: u64) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    let size = meta.len();
    if size == 0 || (size <= max_bytes && size.saturating_add(incoming) <= max_bytes) {
        return;
    }
    let backup = path.with_file_name(format!(
        "{}.1",
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "zerolaunch.log".to_string())
    ));
    let _ = std::fs::remove_file(&backup);
    let _ = std::fs::rename(path, &backup);
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

/// Installs the process-wide logger (only the first call has an effect).
pub fn init(path: Option<PathBuf>, max_level: LogLevel) -> bool {
    LOGGER.set(Logger::new(path, max_level)).is_ok()
}

pub fn log_global(level: LogLevel, target: &str, message: &str) {
    if let Some(logger) = LOGGER.get() {
        logger.log(level, target, message);
    }
}

pub fn error(target: &str, message: &str) {
    log_global(LogLevel::Error, target, message);
}

pub fn warn(target: &str, message: &str) {
    log_global(LogLevel::Warn, target, message);
}

pub fn info(target: &str, message: &str) {
    log_global(LogLevel::Info, target, message);
}

pub fn debug(target: &str, message: &str) {
    log_global(LogLevel::Debug, target, message);
}

/// `%APPDATA%\ZeroLaunch\logs\zerolaunch.log` with exe-dir/temp fallbacks.
pub fn default_log_path() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
        return PathBuf::from(appdata)
            .join("ZeroLaunch")
            .join("logs")
            .join("zerolaunch.log");
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
    {
        return dir.join("logs").join("zerolaunch.log");
    }
    std::env::temp_dir()
        .join("ZeroLaunch")
        .join("logs")
        .join("zerolaunch.log")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_formats_utc_iso_millis() {
        assert_eq!(format_timestamp(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            format_timestamp(1_700_000_000_000),
            "2023-11-14T22:13:20.000Z"
        );
        assert_eq!(
            format_timestamp(1_700_000_000_123),
            "2023-11-14T22:13:20.123Z"
        );
    }

    #[test]
    fn default_level_filters_info_and_debug() {
        let logger = Logger::new(None, LogLevel::Warn);
        assert!(logger.enabled(LogLevel::Error));
        assert!(logger.enabled(LogLevel::Warn));
        assert!(!logger.enabled(LogLevel::Info));
        assert!(!logger.enabled(LogLevel::Debug));

        let debug_logger = Logger::new(None, LogLevel::Debug);
        assert!(debug_logger.enabled(LogLevel::Info));
        assert!(debug_logger.enabled(LogLevel::Debug));
    }

    #[test]
    fn rotates_when_file_exceeds_limit_and_keeps_one_backup() {
        let dir = std::env::temp_dir().join(format!("zerolaunch-log-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("zerolaunch.log");
        std::fs::write(&path, vec![b'x'; 101]).expect("seed log");

        let logger = Logger::with_limits(path.clone(), LogLevel::Debug, 100);
        logger.log(LogLevel::Info, "test", "line-1");
        let backup = dir.join("zerolaunch.log.1");
        assert!(backup.exists(), "old log should be rotated to .1");
        assert_eq!(std::fs::metadata(&backup).expect("backup meta").len(), 101);
        let current = std::fs::read_to_string(&path).expect("new log");
        assert!(current.contains("[INFO] test: line-1"));
        assert!(!current.contains("xxxx"));

        // Second rotation replaces `.1` (single backup).
        std::fs::write(&path, vec![b'y'; 105]).expect("grow log");
        logger.log(LogLevel::Warn, "test", "line-2");
        assert_eq!(std::fs::metadata(&backup).expect("backup meta").len(), 105);
        let current = std::fs::read_to_string(&path).expect("new log 2");
        assert!(current.contains("line-2"));
        assert!(!current.contains("line-1"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filtered_messages_are_not_written() {
        let dir =
            std::env::temp_dir().join(format!("zerolaunch-log-filter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("zerolaunch.log");
        let logger = Logger::new(Some(path.clone()), LogLevel::Warn);
        logger.log(LogLevel::Info, "test", "hidden");
        logger.log(LogLevel::Debug, "test", "hidden-debug");
        assert!(!path.exists() || std::fs::read_to_string(&path).expect("read").is_empty());
        logger.log(LogLevel::Warn, "test", "visible");
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(text.contains("[WARN] test: visible"));
        assert!(!text.contains("hidden"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn logger_never_panics_on_unwritable_path() {
        let path = PathBuf::from(r"Z:\definitely\missing\drive\zerolaunch.log");
        let logger = Logger::new(Some(path), LogLevel::Debug);
        logger.log(LogLevel::Error, "test", "should not panic");
    }
}
