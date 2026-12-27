//! Pinned-result store (M6/D3): `%APPDATA%\ZeroLaunch\pinned.toml`.
//!
//! Independent of `config.toml` (user decision Q/M6): pinning must not pollute
//! the configuration file, and write failures only log a warning. The file
//! format is a list of tables:
//!
//! ```toml
//! [[pin]]
//! path = 'C:\Apps\calc.exe'
//! pinned_at = 1
//! ```
//!
//! `pinned_at` is a monotonically increasing sequence persisted with the
//! store; the ranking layer shows the most recently pinned row first inside
//! the pinned block. Rows whose pinned path no longer exists simply never
//! appear in results (the store intentionally keeps the record so restoring
//! the file or re-pinning keeps working).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use toml::Value;

/// In-memory pin registry (path -> pin sequence, higher = more recent).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PinStore {
    pins: BTreeMap<PathBuf, u64>,
    next: u64,
}

impl PinStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses the TOML document. Unknown or malformed entries are skipped and
    /// reported as warnings (one string per skipped entry) instead of
    /// rejecting the whole file.
    pub fn from_toml(text: &str) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let table: toml::Table = match text.parse() {
            Ok(table) => table,
            Err(err) => {
                warnings.push(format!("pins: invalid TOML: {err}"));
                return (Self::default(), warnings);
            }
        };
        let mut pins = BTreeMap::new();
        let mut next = 0u64;
        match table.get("pin") {
            Some(Value::Array(entries)) => {
                for entry in entries {
                    let Value::Table(item) = entry else {
                        warnings.push(format!("pins: skipped non-table entry {entry:?}"));
                        continue;
                    };
                    let Value::String(raw) = item
                        .get("path")
                        .cloned()
                        .unwrap_or(Value::String(String::new()))
                    else {
                        warnings.push("pins: skipped entry without string path".to_string());
                        continue;
                    };
                    if raw.trim().is_empty() {
                        warnings.push("pins: skipped entry with empty path".to_string());
                        continue;
                    }
                    let at = match item.get("pinned_at") {
                        Some(Value::Integer(n)) if *n >= 0 => *n as u64,
                        _ => 0,
                    };
                    pins.insert(PathBuf::from(raw), at);
                    next = next.max(at.saturating_add(1));
                }
            }
            Some(other) => warnings.push(format!("pins: `pin` must be an array, got {other:?}")),
            None => {}
        }
        (Self { pins, next }, warnings)
    }

    /// Serializes back to the TOML document (deterministic: path order, then
    /// embedded sequence). Uses basic strings with `\` and `"` escaped so any
    /// lossy path round-trips.
    pub fn to_toml(&self) -> String {
        let mut out = String::from(
            "# ZeroLaunch pinned results (managed by the app; safe to edit while not running)\n",
        );
        for (path, at) in &self.pins {
            let escaped = path
                .to_string_lossy()
                .replace('\\', "\\\\")
                .replace('"', "\\\"");
            out.push_str("[[pin]]\n");
            out.push_str(&format!("path = \"{escaped}\"\n"));
            out.push_str(&format!("pinned_at = {at}\n"));
        }
        out
    }

    /// Loads `path`; a missing file yields an empty store without warnings,
    /// parse problems fall back to empty plus warnings (never fatal).
    pub fn load(path: &Path) -> (Self, Vec<String>) {
        match fs::read_to_string(path) {
            Ok(text) => Self::from_toml(&text),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (Self::new(), Vec::new()),
            Err(err) => (
                Self::new(),
                vec![format!("pins: failed to read '{}': {err}", path.display())],
            ),
        }
    }

    /// Persists the store (creates the parent directory). Errors surface as
    /// `Err` so the caller can log a warning; nothing else reacts to failure.
    ///
    /// Atomic (M6 review tail P3-3): write `pinned.toml.tmp-<pid>` in the same
    /// directory, then `fs::rename` over the target; a failing rename retries
    /// once after removing the old file (defensive on platforms where rename
    /// refuses to replace). A failed temp write leaves the original file
    /// untouched, and no `.tmp-` residue survives a completed save. Pure
    /// `std`, no `cfg(windows)` — zr-core stays cross-platform.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create '{}': {err}", parent.display()))?;
        }
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "pinned.toml".to_string());
        let tmp = path.with_file_name(format!("{file_name}.tmp-{}", std::process::id()));
        if let Err(err) = fs::write(&tmp, self.to_toml()) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("failed to write '{}': {err}", tmp.display()));
        }
        if let Err(err) = fs::rename(&tmp, path) {
            // Some platforms refuse to rename over an existing file; drop the
            // old copy and retry once.
            let _ = fs::remove_file(path);
            if let Err(retry_err) = fs::rename(&tmp, path) {
                let _ = fs::remove_file(&tmp);
                return Err(format!(
                    "failed to replace '{}': {retry_err} (first error: {err})",
                    path.display()
                ));
            }
        }
        Ok(())
    }

    /// Toggles the pin for `path`; returns the new state (`true` = pinned).
    pub fn toggle(&mut self, path: &Path) -> bool {
        let key = path.to_path_buf();
        if self.pins.remove(&key).is_some() {
            return false;
        }
        self.pins.insert(key, self.next);
        self.next = self.next.saturating_add(1);
        true
    }

    /// Removes a pin if present; returns `true` when a record was removed.
    pub fn unpin(&mut self, path: &Path) -> bool {
        self.pins.remove(path).is_some()
    }

    pub fn is_pinned(&self, path: &Path) -> bool {
        self.pins.contains_key(path)
    }

    /// Pin sequence for `path` (higher = more recently pinned).
    pub fn rank(&self, path: &Path) -> Option<u64> {
        self.pins.get(path).copied()
    }

    pub fn len(&self) -> usize {
        self.pins.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pins.is_empty()
    }

    /// All recorded paths (sorted; includes paths that no longer exist).
    pub fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.pins.keys()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zerolaunch-pins-{name}-{}-{}",
            std::process::id(),
            std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir.join("pinned.toml")
    }

    #[test]
    fn toggle_and_rank_track_recency() {
        let mut store = PinStore::new();
        assert!(store.is_empty());
        assert!(store.toggle(Path::new(r"C:\Apps\a.exe")));
        assert!(store.toggle(Path::new(r"C:\Apps\b.exe")));
        assert!(
            !store.toggle(Path::new(r"C:\Apps\a.exe")),
            "second toggle unpins"
        );
        assert!(store.is_pinned(Path::new(r"C:\Apps\b.exe")));
        // b was pinned after a -> higher sequence -> shown first in the block.
        assert!(store.rank(Path::new(r"C:\Apps\b.exe")) > store.rank(Path::new(r"C:\Apps\a.exe")));
        assert_eq!(store.rank(Path::new(r"C:\Apps\a.exe")), None);
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn unpin_reports_removal() {
        let mut store = PinStore::new();
        store.toggle(Path::new(r"C:\x.txt"));
        assert!(store.unpin(Path::new(r"C:\x.txt")));
        assert!(!store.unpin(Path::new(r"C:\x.txt")));
    }

    #[test]
    fn toml_round_trip_preserves_paths_and_sequence() {
        let mut store = PinStore::new();
        store.toggle(Path::new(r"C:\Apps\calc.exe"));
        store.toggle(Path::new(r"D:\Docs\报告 final.md"));
        let text = store.to_toml();
        let (again, warnings) = PinStore::from_toml(&text);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert_eq!(again, store);
        assert_eq!(again.next, store.next, "sequence continues after reload");
    }

    #[test]
    fn parse_skips_malformed_entries_with_warnings() {
        let text = r#"[[pin]]
path = 'C:\ok.exe'
pinned_at = 7

[[pin]]
pinned_at = 9

[[pin]]
path = "   "
"#;
        let (store, warnings) = PinStore::from_toml(text);
        assert_eq!(store.len(), 1);
        assert_eq!(store.rank(Path::new(r"C:\ok.exe")), Some(7));
        assert_eq!(store.next, 8);
        assert_eq!(warnings.len(), 2, "got {warnings:?}");
    }

    #[test]
    fn load_missing_file_is_quiet_and_save_recreates() {
        let path = temp_path("load");
        let (store, warnings) = PinStore::load(&path);
        assert!(store.is_empty());
        assert!(warnings.is_empty(), "missing file must not warn");
        let mut store = store;
        store.toggle(Path::new(r"C:\Apps\weird 'name'.exe"));
        store.save(&path).expect("save");
        let (again, warnings) = PinStore::load(&path);
        assert!(warnings.is_empty(), "round trip warnings: {warnings:?}");
        assert!(again.is_pinned(Path::new(r"C:\Apps\weird 'name'.exe")));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn load_invalid_file_falls_back_with_warning() {
        let path = temp_path("invalid");
        fs::write(&path, "this is = not valid toml [[[").expect("write");
        let (store, warnings) = PinStore::load(&path);
        assert!(store.is_empty());
        assert_eq!(warnings.len(), 1, "got {warnings:?}");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    /// P3-3 (M6 review tail): save must be atomic — a failing write leaves the
    /// existing file byte-identical. Simulates tmp-write failure by placing a
    /// *directory* at the documented tmp path `pinned.toml.tmp-<pid>` (the
    /// tmp naming is part of the save contract). Old non-atomic code wrote the
    /// destination directly, clobbering it despite the blocked tmp path.
    #[test]
    fn save_write_failure_keeps_original_file_intact() {
        let path = temp_path("atomic-fail");
        fs::write(&path, "# original sentinel content").expect("seed");
        let file_name = path.file_name().unwrap().to_string_lossy().into_owned();
        let tmp = path.with_file_name(format!("{file_name}.tmp-{}", std::process::id()));
        fs::create_dir(&tmp).expect("block tmp path with a directory");
        let mut store = PinStore::new();
        store.toggle(Path::new(r"C:\Apps\x.exe"));
        let result = store.save(&path);
        assert!(
            result.is_err(),
            "save must report the blocked tmp write as Err (M6 P3-3 red here); got Ok"
        );
        let kept = fs::read_to_string(&path).expect("original still readable");
        assert_eq!(
            kept, "# original sentinel content",
            "failed save must not clobber"
        );
        let _ = fs::remove_dir(&tmp);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    /// P3-3: after a successful save the parent directory must hold no
    /// leftover `.tmp-` files (rename consumes the temp).
    #[test]
    fn save_leaves_no_temp_files_behind() {
        let path = temp_path("atomic-tmp");
        let mut store = PinStore::new();
        store.toggle(Path::new(r"C:\Apps\a.exe"));
        store.save(&path).expect("first save");
        store.toggle(Path::new(r"C:\Apps\b.exe"));
        store.save(&path).expect("second save replaces");
        let leftovers: Vec<String> = fs::read_dir(path.parent().unwrap())
            .expect("read dir")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "tmp leftovers: {leftovers:?}");
        let (again, warnings) = PinStore::load(&path);
        assert!(warnings.is_empty(), "round trip warnings: {warnings:?}");
        assert_eq!(again, store, "replace kept the newest state");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    /// P3-3: a save whose parent cannot be created must surface Err and never
    /// panic (warn-only contract at callers).
    #[test]
    fn save_into_uncreatable_parent_errors_without_panic() {
        let dir = std::env::temp_dir().join(format!(
            "zerolaunch-pins-blocked-{}",
            std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
        ));
        fs::write(&dir, "i am a file, not a directory").expect("seed file");
        let path = dir.join("pinned.toml");
        let store = PinStore::new();
        let result = store.save(&path);
        assert!(
            result.is_err(),
            "uncreatable parent must report Err, got Ok"
        );
        let _ = fs::remove_file(&dir);
    }
}
