//! M12/G3 + M13/I1–I2: bounded, process-resident icon caches for result rows.
//!
//! Only App/File/Path/Calc/Command rows carry an icon (Expansion virtual rows
//! stay icon-less by design — G3 decision, lands in readme-theme). The index
//! thread resolves each `.lnk`; a background worker extracts 32x32 `HICON`s
//! via `SHGetFileInfoW` (shortcut `GetIconLocation` with exe fallback,
//! [依据·外部惯例]).
//!
//! M13/I2 (user round-8 feedback, replaces the M12 "release on hide" policy):
//! caches are kept for the PROCESS LIFETIME — hiding the popup no longer frees
//! them, so re-summons are instant ("秒开"). Two caches, separate bounds:
//! - [`AppIconCache`] — one handle per indexed app (bound = index size, 166 on
//!   the reference machine), keyed by lowercased target exe path.
//! - [`FileIconCache`] — one handle per EXTENSION KEY (`.txt`, `.rs`, …) plus
//!   reserved keys `:dir`/`:noext`/`:calc`/`:cmd`; the bound is
//!   [`FILE_ICON_CACHE_CAP`] and it never grows with the number of files.
//!   Extension lookups use `SHGFI_USEFILEATTRIBUTES` (no disk contact, so
//!   missing/locked targets still resolve the association glyph).
//!
//! Extraction always happens on a background thread; the UI thread only draws
//! handles that already exist and paints a theme-derived placeholder box for
//! rows whose icons are not ready yet (I2.3).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use windows::Win32::Graphics::Gdi::{FillRect, HBRUSH};
use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx, HICON};
use zr_core::layout::scale96;
use zr_core::model::ItemSource;
use zr_core::search::rank::RankedRow;

use crate::app_index::ComGuard;
use crate::paint::{IconProvider, LeadingSlot};
use crate::shell;

/// Icon box edge at 96 DPI (SHGetFileInfo LARGEICON is 32x32 system default).
pub const ICON_SIZE_96DPI: i32 = 32;
/// Gap between the icon box and the row text at 96 DPI.
pub const ICON_GAP_96DPI: i32 = 10;

/// M13/I2: reserved cache key for the generic folder glyph.
pub const DIR_KEY: &str = ":dir";
/// M13/I2: reserved key for extension-less files (generic document).
pub const NOEXT_KEY: &str = ":noext";
/// M13/I1: reserved key for the calculator row icon (extracted from the
/// system calc.exe at runtime — zero packaged assets).
pub const CALC_KEY: &str = ":calc";
/// M13/I1: reserved key for the command row icon (extracted from %ComSpec%).
pub const CMD_KEY: &str = ":cmd";
/// M13/I2: hard bound of the per-extension cache (keys, not files). M14/J1④:
/// beyond the cap the LEAST-RECENTLY-USED key is evicted (handle destroyed);
/// the cache never grows with the number of files.
pub const FILE_ICON_CACHE_CAP: usize = 256;

/// Total leading reservation (icon box + gap) in DPI-scaled pixels. M24c/C2:
/// the icon box follows the ROW pitch — the slot edge is the (capped) font-
/// derived knob value from `layout::icon_slot96_for_row`, so `row96` is an
/// explicit input and no size literal lives here beyond ICON_SIZE_96DPI (the
/// LARGEICON cap the slot must not exceed). The slot is reserved for EVERY
/// row (alignment), but only rows with a resolved handle draw into it —
/// Expansion rows and known-missing keys stay icon-less by design (task book
/// G3, lands in readme-theme).
pub fn leading_slot_width(row96: i32, dpi: u32) -> i32 {
    let edge = zr_core::layout::icon_slot96_for_row(row96).min(ICON_SIZE_96DPI);
    scale96(edge, dpi) + scale96(ICON_GAP_96DPI, dpi)
}

/// Cache of `HICON` handles keyed by lowercased target path (the same string
/// App rows carry in `item.subtitle`). Owning: dropping or `release()` calls
/// `DestroyIcon` for every handle exactly once. M13/I2: kept across
/// show/hide; released only on `WM_DESTROY`/process exit.
#[derive(Debug, Default)]
pub struct AppIconCache {
    map: HashMap<String, isize>,
}

impl AppIconCache {
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Replaces the cache contents, destroying the previous handles first.
    pub fn replace(&mut self, map: HashMap<String, isize>) {
        self.release();
        self.map = map;
    }

    /// Handle for `path` (`None` until the background build delivered it).
    pub fn get(&self, path: &Path) -> Option<isize> {
        self.map
            .get(&path.to_string_lossy().to_lowercase())
            .copied()
    }

    /// Destroys every cached icon handle (`WM_DESTROY` cleanup path; the
    /// M12 hide-time call site was removed by M13/I2).
    pub fn release(&mut self) {
        for handle in self.map.values() {
            shell::destroy_icon(*handle);
        }
        self.map.clear();
    }
}

impl Drop for AppIconCache {
    fn drop(&mut self) {
        self.release();
    }
}

/// M13/I2: per-extension icon cache with negative memoisation. Keys come from
/// [`icon_key_for_text`] (lowercased extension, or the reserved `:dir`/
/// `:noext`/`:calc`/`:cmd`). `missing` records keys whose extraction already
/// failed — they draw a blank (aligned) slot and are never re-requested.
///
/// M14/J1④: the bound is now an LRU. Over [`FILE_ICON_CACHE_CAP`] a new
/// insert EVICTS (and destroys) the least-recently-used handle; the snapshot
/// resolver touches every drawn key so live extensions survive. The M13
/// behaviour (reject the new key and poison it as missing) is retired.
#[derive(Debug, Default)]
pub struct FileIconCache {
    map: HashMap<String, (isize, u64)>,
    missing: HashSet<String>,
    clock: u64,
}

impl FileIconCache {
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// `true` when the key is fully resolved (handle or known-missing) — the
    /// scheduler must not request it again.
    pub fn contains(&self, key: &str) -> bool {
        self.map.contains_key(key) || self.missing.contains(key)
    }

    pub fn get(&self, key: &str) -> Option<isize> {
        // Read-only on purpose (paint borrows &self); recency is updated via
        // `touch`/`fetch_with` from the snapshot resolver (M14/J1).
        self.map.get(key).map(|entry| entry.0)
    }

    pub fn is_missing(&self, key: &str) -> bool {
        self.missing.contains(key)
    }

    /// Inserts a handle. Duplicate keys destroy the NEW handle (returns
    /// `false`). Over the [`FILE_ICON_CACHE_CAP`] the least-recently-used
    /// entry is evicted and its handle destroyed (M14/J1④); the new key
    /// always lands. Ownership: on `true` the cache owns the handle.
    pub fn insert(&mut self, key: &str, handle: isize) -> bool {
        if self.map.contains_key(key) {
            shell::destroy_icon(handle);
            return false;
        }
        if self.map.len() >= FILE_ICON_CACHE_CAP {
            let victim = self
                .map
                .iter()
                .min_by_key(|(_, (_, seen))| *seen)
                .map(|(k, (h, _))| (k.clone(), *h));
            if let Some((victim_key, victim_handle)) = victim {
                self.map.remove(&victim_key);
                shell::destroy_icon(victim_handle);
            }
        }
        self.clock = self.clock.wrapping_add(1);
        let stamp = self.clock;
        self.map.insert(key.to_string(), (handle, stamp));
        // A resolved handle supersedes any earlier negative memo.
        self.missing.remove(key);
        true
    }

    pub fn mark_missing(&mut self, key: &str) {
        self.missing.insert(key.to_string());
    }

    /// M14/J1④: mark `key` as recently used (the snapshot resolver calls it
    /// for every drawn key so live extensions survive eviction).
    pub fn touch(&mut self, key: &str) {
        if let Some(entry) = self.map.get_mut(key) {
            self.clock = self.clock.wrapping_add(1);
            entry.1 = self.clock;
        }
    }

    /// M14/J1 acceptance seam: resolve `key` through the cache, calling
    /// `extract` ONLY on a true miss (neither handle nor known-missing) —
    /// the "同扩展名二次取零调用" contract (J1③).
    pub fn fetch_with(
        &mut self,
        key: &str,
        extract: &mut dyn FnMut(&str) -> Option<isize>,
    ) -> Option<isize> {
        if let Some(handle) = self.get(key) {
            self.touch(key);
            return Some(handle);
        }
        if self.is_missing(key) {
            return None;
        }
        match extract(key) {
            Some(handle) => {
                self.insert(key, handle);
                Some(handle)
            }
            None => {
                self.mark_missing(key);
                None
            }
        }
    }

    /// Snapshot of resolved keys (for the scheduler to skip without cloning
    /// handles).
    pub fn known_keys(&self) -> HashSet<String> {
        self.map
            .keys()
            .chain(self.missing.iter())
            .cloned()
            .collect()
    }

    /// M15/K3: adopt a warm-up batch. Every handle lands exactly once: new
    /// keys go into the LRU (`adopted`), keys already cached (or duplicates)
    /// are handed to `destroy` (`dup`). Failures never enter the negative
    /// memo — the lazy path still records them properly.
    pub fn adopt_warm(
        &mut self,
        batch: WarmIconBatch,
        destroy: &mut dyn FnMut(isize),
    ) -> (usize, usize) {
        let mut adopted = 0usize;
        let mut dup = 0usize;
        for (key, handle) in batch {
            if self.insert(&key, handle) {
                adopted += 1;
            } else {
                destroy(handle);
                dup += 1;
            }
        }
        (adopted, dup)
    }

    /// Destroys every cached handle (process teardown / leak probes).
    pub fn release(&mut self) {
        for (handle, _) in self.map.values() {
            shell::destroy_icon(*handle);
        }
        self.map.clear();
        self.missing.clear();
    }
}

impl Drop for FileIconCache {
    fn drop(&mut self) {
        self.release();
    }
}

/// M13/I2: cache key for a target path with an EXPLICIT dir flag. Pure text
/// logic — no IO, safe on the UI thread.
/// M14/J1: production switched to [`icon_key_for_text`] (raw-text rules, no
/// `Path` parse, probe flag included); this variant stays for the m12/m13
/// structural-gate cases that pass `is_dir` explicitly.
pub fn icon_key_for(is_dir: bool, path: &Path) -> String {
    if is_dir {
        return DIR_KEY.to_string();
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match name.rfind('.') {
        // Leading dots (`.gitignore`) have no extension: whole name is the
        // document case -> generic key.
        Some(i) if i > 0 && i + 1 < name.len() => name[i..].to_string(),
        _ => NOEXT_KEY.to_string(),
    }
}

/// M14/J1 (round-9 re-route): cache key derived from the RAW PATH TEXT only —
/// no shell parse, no IO, works for super-long (MAX_PATH+) strings.
/// Returns `(key, needs_dir_probe)`; the probe (a cheap metadata call for
/// extension-less names only) decides `:dir` vs `:noext` in `crate::window`.
/// Text rules: trailing separator / drive root -> `:dir`; last dot segment
/// (`archive.tar.gz` -> `.gz`, case-normalised) -> extension key; leading-dot
/// files (`.gitignore`) and dot-less names -> `:noext` + probe.
pub fn icon_key_for_text(path: &str) -> (String, bool) {
    let bytes = path.as_bytes();
    if bytes.is_empty() {
        return (NOEXT_KEY.to_string(), false);
    }
    // Trailing separator (also the bare root `\`) -> directory, no probe.
    if matches!(bytes[bytes.len() - 1], b'\\' | b'/') {
        return (DIR_KEY.to_string(), false);
    }
    // Bare drive root without separator (`C:`).
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return (DIR_KEY.to_string(), false);
    }
    let unc = path.starts_with(r"\\");
    if unc {
        // `\\server\share` (exactly two components) is the share ROOT — a
        // directory; deeper UNC names key by text but never probe (metadata
        // would hit the network).
        if path[2..].split(['\\', '/']).count() == 2 {
            return (DIR_KEY.to_string(), false);
        }
    }
    let name = match path.rfind(['\\', '/']) {
        Some(i) => &path[i + 1..],
        None => path,
    };
    match name.rfind('.') {
        // Real trailing extension: `x.tar.gz` -> `.gz`, `.a.b` -> `.b`.
        Some(i) if i > 0 && i + 1 < name.len() => (name[i..].to_lowercase(), false),
        // Leading-dot file without a later extension (`.gitignore`) -> file.
        Some(0) if !name[1..].contains('.') => (NOEXT_KEY.to_string(), false),
        Some(0) => {
            // Dot-file WITH extension (`.env.local`): key on the extension.
            (name[name.rfind('.').unwrap_or(0)..].to_lowercase(), false)
        }
        // Dot-less name or trailing dot: file vs folder is undecidable in
        // text — the caller probes cheap metadata (never for UNC).
        _ => (NOEXT_KEY.to_string(), !unc),
    }
}

/// M13/I2: synthetic (non-existent) source path + dir flag for an extension
/// key, used with `SHGFI_USEFILEATTRIBUTES`. Reserved special keys (`:calc`,
/// `:cmd`) resolve against REAL system files instead (`real` argument of
/// [`extract_icon_for_key`]); unknown shapes return `None`.
pub fn synthetic_source_for_key(key: &str) -> Option<(PathBuf, bool)> {
    match key {
        DIR_KEY => Some((PathBuf::from("z"), true)),
        NOEXT_KEY => Some((PathBuf::from("z"), false)),
        CALC_KEY | CMD_KEY => None,
        ext if ext.starts_with('.') && ext.len() > 1 && !ext[1..].contains('.') => {
            Some((PathBuf::from(format!("z{ext}")), false))
        }
        _ => None,
    }
}

/// M13/I1+I2: extract one icon for a cache key. `real` (when given) is the
/// system exe backing `:calc`/`:cmd` (I1: runtime extraction from system
/// files, no packaged assets); extension keys go through the attrs route.
pub fn extract_icon_for_key(key: &str, real: Option<&Path>) -> Option<isize> {
    if let Some(path) = real {
        return shell::file_icon(path);
    }
    let (synth, is_dir) = synthetic_source_for_key(key)?;
    shell::file_icon_attrs(&synth, is_dir)
}

/// M14/J1: batch-resolve extension keys on the CALLING thread under a single
/// COM apartment guard (the UI resolver's seam — nested per-call CoInit
/// measured 261ms/64 keys vs ~1ms/key batched). Returns
/// `(hits_before, fetches)`; unknown failures land in the negative memo.
pub fn resolve_keys_batch(cache: &mut FileIconCache, keys: &[String]) -> (usize, usize) {
    let _com = ComGuard::init().ok();
    let mut hits = 0usize;
    let mut fetches = 0usize;
    for key in keys {
        let known = cache.get(key).is_some() || cache.is_missing(key);
        let mut extractor = |k: &str| extract_icon_for_key(k, None);
        cache.fetch_with(key, &mut extractor);
        if known {
            hits += 1;
        } else {
            fetches += 1;
        }
    }
    (hits, fetches)
}

/// M15/K3: default cap for the startup warm-up set (the seed list below).
pub const ICON_WARM_DEFAULT_MAX: usize = 64;

/// M18/K3 (user round-13 定案, replaces the M17/N5 refusal): the SINGLE cap
/// constant for the FULL startup app-icon preload — the app index is claimed
/// ~1.5s after startup and the resident cache is bounded by this value
/// (166 apps on the reference machine; headroom for heavy Start Menu users).
/// Hard gate moved from PB<=8MB to runtime steady WS<=20MB (dev-notes).
pub const ICON_PRELOAD_MAX: usize = 3000;

/// M15/K3: one-shot startup warm-up set for the attribute-route cache —
/// common lowercase extension keys plus the reserved `:dir`/`:noext`, so the
/// FIRST search never pays the cold shell/COM cost (user round-10: icons
/// arrived 1–2s late because initialization only happened on first use).
///
/// Pure function: order-stable dedup, lowercase/dot-leading normalization,
/// cap `max.max(8)` (the core keys `.exe .txt .pdf .lnk .png .jpg :dir
/// :noext ...` must survive small caps), idempotent.
pub fn icon_warm_keys(max: usize) -> Vec<String> {
    const SEED: &[&str] = &[
        ".exe", ".lnk", ".txt", ".pdf", ".png", ".jpg", ".jpeg", ".gif", ".bmp", ".ico", ".zip",
        ".rar", ".7z", ".doc", ".docx", ".xls", ".xlsx", ".ppt", ".pptx", ".csv", ".md", ".json",
        ".xml", ".html", ".htm", ".js", ".ts", ".py", ".cs", ".go", ".rs", ".toml", ".yaml",
        ".yml", ".ini", ".cfg", ".log", ".mp3", ".mp4", ".mkv", ".avi", ".msi", ".dll", ".sys",
        ".ttf", ".otf", ".iso", ".url", ".bat", ".ps1",
    ];
    let cap = max.max(8);
    let mut out: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for raw in SEED
        .iter()
        .map(|k| (*k).to_string())
        .chain(std::iter::once(DIR_KEY.to_string()))
        .chain(std::iter::once(NOEXT_KEY.to_string()))
        .chain(SEED.iter().map(|k| k.to_uppercase()))
    // forces the dedup path
    {
        let key = raw.to_ascii_lowercase();
        if key.len() >= 2 && !key.contains("..") && seen.insert(key.clone()) {
            out.push(key);
            if out.len() >= cap {
                break;
            }
        }
    }
    out
}

/// One delivered warm-up entry: (attribute key, live handle). Failures are
/// simply absent (the lazy path still records them as missing later).
pub type WarmIconBatch = Vec<(String, isize)>;

/// Delivered by `zerolaunch-icon-warm` on `WM_APP_ICONS_WARM`; timings ride
/// along so the UI log carries the cold-start distribution without the
/// thread touching `UiContext`.
pub struct WarmIconDelivery {
    pub batch: WarmIconBatch,
    pub total_ms: u128,
    pub slowest_key_us: u128,
    pub attempted: usize,
}

/// M15/K3: warm-thread seam — resolve attribute keys under ONE COM apartment
/// while timing each call. Returns `(successes, total_ms, slowest_key_us)`;
/// the caller owns every returned handle (adopt or destroy exactly once).
pub fn resolve_keys_timed(keys: &[String]) -> (Vec<(String, isize)>, u128, u128) {
    let _com = ComGuard::init().ok();
    let total = std::time::Instant::now();
    let mut out: Vec<(String, isize)> = Vec::with_capacity(keys.len());
    let mut slowest_us: u128 = 0;
    for key in keys {
        let one = std::time::Instant::now();
        if let Some(handle) = extract_icon_for_key(key, None) {
            out.push((key.clone(), handle));
        }
        slowest_us = slowest_us.max(one.elapsed().as_micros());
    }
    (out, total.elapsed().as_millis(), slowest_us)
}

/// Extracts app icons for `(lowercased exe path, .lnk source)` pairs. Runs on
/// a worker thread; COM is initialized once for the thread around the loop
/// (shell icon handlers may require it). Duplicate sources are skipped so the
/// cache stays bounded by the app index size (166 on the reference machine).
/// M18/K3: sources beyond [`ICON_PRELOAD_MAX`] are never extracted (single
/// cap site; index order = app-name order, so the cut is stable).
pub fn build_icon_map(sources: &[(String, PathBuf)]) -> HashMap<String, isize> {
    let mut map = HashMap::new();
    if sources.is_empty() {
        return map;
    }
    // A COM init failure means NO icons (degrade silently per G3 design),
    // never a hard error: the popup simply renders without app icons.
    if ComGuard::init().is_err() {
        return map;
    }
    for (key, source) in sources.iter().take(ICON_PRELOAD_MAX) {
        if map.contains_key(key.as_str()) {
            continue;
        }
        if let Some(handle) = shell::file_icon(source) {
            map.insert(key.clone(), handle);
        }
    }
    map
}

/// One delivered batch item: (lowercased row path, cache key, handle?).
/// `None` handle = extraction failed for this key (recorded as missing).
pub type FileIconBatch = Vec<(String, String, Option<isize>)>;

/// `IconProvider` borrowing the resident caches for one paint pass (M13).
/// `path_keys` is the per-snapshot path→key memo filled by the file-icon
/// worker (text-only, no GDI, cleared with the snapshot); `apps_ready`
/// distinguishes "app cache built, this app has no icon" (blank slot) from
/// "still building" (placeholder).
pub struct RowIcons<'a> {
    pub apps: &'a AppIconCache,
    pub files: &'a FileIconCache,
    pub path_keys: &'a HashMap<String, String>,
    pub apps_ready: bool,
    pub placeholder: HBRUSH,
    /// M24c/C2: the row pitch at 96 DPI (font-knob derived) feeding the
    /// leading slot — single source with `layout::row96_for_font`.
    pub row96: i32,
}

impl RowIcons<'_> {
    /// Resolve what the leading slot should show for one row.
    pub(crate) fn slot_state(&self, row: &RankedRow) -> SlotState {
        match row.item.source {
            ItemSource::App => match self.apps.get(Path::new(row.item.subtitle.as_str())) {
                Some(handle) => SlotState::Icon(handle),
                None if self.apps_ready => SlotState::Blank,
                None => SlotState::Placeholder,
            },
            ItemSource::Calc => self.special_state(CALC_KEY),
            ItemSource::Command => self.special_state(CMD_KEY),
            ItemSource::File | ItemSource::Path => {
                let key = self.path_keys.get(&row.item.subtitle.to_lowercase());
                match key {
                    None => SlotState::Placeholder,
                    Some(key) => match self.files.get(key) {
                        Some(handle) => SlotState::Icon(handle),
                        None if self.files.is_missing(key) => SlotState::Blank,
                        None => SlotState::Placeholder,
                    },
                }
            }
            // M30: URL rows ride the generic placeholder icon (no resource
            // added by design — the task book pins “图标用现有通用图标”).
            ItemSource::Url => SlotState::Placeholder,
            // Expansion virtual rows: no icon, no placeholder (design G3).
            ItemSource::Expansion => SlotState::None,
        }
    }

    fn special_state(&self, key: &str) -> SlotState {
        match self.files.get(key) {
            Some(handle) => SlotState::Icon(handle),
            None if self.files.is_missing(key) => SlotState::Blank,
            None => SlotState::Placeholder,
        }
    }
}

/// What the leading slot draws for one row (M13/I2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotState {
    /// Resolved handle (draw the icon).
    Icon(isize),
    /// Known-missing target: blank but the slot stays reserved (alignment).
    Blank,
    /// Not ready yet: theme-derived placeholder box (never an empty gap).
    Placeholder,
    /// This row kind never shows an icon (Expansion).
    None,
}

impl IconProvider for RowIcons<'_> {
    fn leading_slot(&self, _row: &RankedRow, dpi: u32) -> LeadingSlot {
        LeadingSlot {
            width: leading_slot_width(self.row96, dpi),
        }
    }

    fn draw_leading(
        &self,
        hdc: windows::Win32::Graphics::Gdi::HDC,
        slot: windows::Win32::Foundation::RECT,
        row: &RankedRow,
        _selected: bool,
    ) {
        // Slot geometry shared by icon and placeholder (M12/G3 metrics).
        let slot_w = (slot.right - slot.left).max(0);
        let total = leading_slot_width(self.row96, 96).max(1);
        let dpi_x = slot_w * ICON_SIZE_96DPI / total;
        let size = dpi_x.max(1);
        let gap = (slot_w - size).max(0);
        let x = slot.left + gap / 2;
        let h = (slot.bottom - slot.top).max(size);
        let y = slot.top + (h - size) / 2;
        match self.slot_state(row) {
            SlotState::Icon(handle) => {
                // SAFETY: `handle` comes from SHGetFileInfoW and is owned by
                // the resident cache; hdc is the live back-buffer DC.
                unsafe {
                    let _ = DrawIconEx(
                        hdc,
                        x,
                        y,
                        HICON(handle as *mut core::ffi::c_void),
                        size,
                        size,
                        0,
                        None,
                        DI_NORMAL,
                    );
                }
            }
            SlotState::Placeholder => {
                // I2.3: non-blank "not ready" marker — an inset square from
                // the theme-derived placeholder brush (zero literals).
                let inset = (size / 4).max(1);
                let rect = windows::Win32::Foundation::RECT {
                    left: x + inset,
                    top: y + inset,
                    right: (x + size - inset).max(x + inset + 1),
                    bottom: (y + size - inset).max(y + inset + 1),
                };
                // SAFETY: `placeholder` is a live solid brush owned by the
                // paint resources; hdc is the back-buffer DC; rect is inside
                // the slot (clamped above).
                unsafe {
                    FillRect(hdc, &rect, self.placeholder);
                }
            }
            SlotState::Blank | SlotState::None => {}
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::mem::size_of;
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::{GR_GDIOBJECTS, GetCurrentProcess, GetGuiResources};
    use zr_core::model::{Action, ResultItem};

    /// Shell icon extraction touches process-wide apartment state; the M12-G3
    /// and M13-I2 tests serialize on this lock so parallel harness threads
    /// cannot starve each other's first COM/SHGetFileInfo call (observed
    /// flake).
    pub(crate) static ICON_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn hint_row(title: &str, subtitle: &str, source: ItemSource) -> RankedRow {
        RankedRow {
            item: ResultItem {
                title: title.to_string(),
                subtitle: subtitle.to_string(),
                source,
                action: Action::None,
            },
            highlights: Vec::new(),
            pinned: false,
        }
    }

    #[test]
    fn m12g3_slot_width_scales_and_cache_releases_handles() {
        let _serial = ICON_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(leading_slot_width(52, 96), 32 + 10);
        assert_eq!(leading_slot_width(52, 144), 48 + 15);
        assert!(leading_slot_width(52, 1) > 0, "never zero at absurd DPI");
        // M24c/C2: small rows shrink the slot; huge rows clamp at LARGEICON.
        assert_eq!(leading_slot_width(40, 96), 25 + 10, "row 40 -> slot 25");
        assert_eq!(leading_slot_width(80, 96), 32 + 10, "cap keeps 32");
        assert!(
            leading_slot_width(63, 96) > leading_slot_width(40, 96),
            "slot tracks the knob monotonically below the cap"
        );

        let mut cache = AppIconCache::default();
        assert!(cache.is_empty());
        assert!(cache.get(Path::new(r"C:\a.exe")).is_none());
        // Synthetic handles: 1 and 2 are never valid SHGetFileInfo icons, but
        // destroy_icon only guards `value == 0`; use a REAL pair instead.
        let exe = std::env::current_exe().expect("test exe");
        let icon = shell::file_icon(&exe).expect("icon for current_exe");
        let key = exe.to_string_lossy().to_lowercase();
        cache.replace(HashMap::from([(key.clone(), icon)]));
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get(&exe), Some(icon));
        // replace() must destroy the old map exactly once (replacing with an
        // empty map clears it; a second destroy of the same handle would be a
        // use-after-free we cannot assert directly — GDI probe test covers it).
        cache.replace(HashMap::new());
        assert!(cache.is_empty());
        assert_eq!(cache.get(&exe), None);
    }

    #[test]
    fn m12g3_row_icons_provider_only_app_rows_draw_and_slot_is_shared() {
        let apps = AppIconCache::default();
        let files = FileIconCache::default();
        let path_keys = HashMap::new();
        let provider = RowIcons {
            apps: &apps,
            files: &files,
            path_keys: &path_keys,
            apps_ready: true,
            placeholder: HBRUSH(std::ptr::null_mut()),
            row96: 52,
        };
        // Empty caches: slot still reserved for alignment, draw is a no-op
        // (placeholder fill with a null brush cannot crash FillRect's return
        // path being ignored; no window needed).
        assert_eq!(
            provider
                .leading_slot(&hint_row("a", "", ItemSource::File), 96)
                .width,
            42
        );
        let slot = windows::Win32::Foundation::RECT {
            left: 10,
            top: 0,
            right: 52,
            bottom: 52,
        };
        // Must not panic with no handle / wrong source (no window needed).
        provider.draw_leading(
            windows::Win32::Graphics::Gdi::HDC(std::ptr::null_mut()),
            slot,
            &hint_row("a", r"C:\x.txt", ItemSource::File),
            false,
        );
        provider.draw_leading(
            windows::Win32::Graphics::Gdi::HDC(std::ptr::null_mut()),
            slot,
            &hint_row("a", r"C:\x.exe", ItemSource::App),
            false,
        );
    }

    #[test]
    fn m13i2_icon_key_for_is_pure_text_and_case_insensitive() {
        assert_eq!(icon_key_for(true, Path::new(r"D:\any")), DIR_KEY);
        assert_eq!(icon_key_for(false, Path::new(r"C:\a\B.TXT")), ".txt");
        assert_eq!(icon_key_for(false, Path::new(r"C:\x\y.rs")), ".rs");
        assert_eq!(icon_key_for(false, Path::new(r"C:\x\README")), NOEXT_KEY);
        assert_eq!(
            icon_key_for(false, Path::new(r"C:\x\.gitignore")),
            NOEXT_KEY
        );
        assert_eq!(
            icon_key_for(false, Path::new(r"C:\x\archive.tar.gz")),
            ".gz"
        );
        assert_eq!(icon_key_for(false, Path::new("")), NOEXT_KEY);
    }

    #[test]
    fn m13i2_synthetic_source_matrix() {
        let (p, dir) = synthetic_source_for_key(".txt").expect("ext key");
        assert_eq!(p, PathBuf::from("z.txt"));
        assert!(!dir);
        let (p, dir) = synthetic_source_for_key(DIR_KEY).expect("dir key");
        assert!(dir);
        assert_eq!(p, PathBuf::from("z"));
        let (_, dir) = synthetic_source_for_key(NOEXT_KEY).expect("noext");
        assert!(!dir);
        // Specials need REAL files, never synthetic ones.
        assert_eq!(synthetic_source_for_key(CALC_KEY), None);
        assert_eq!(synthetic_source_for_key(CMD_KEY), None);
        assert_eq!(synthetic_source_for_key("txt"), None);
        assert_eq!(synthetic_source_for_key("."), None);
        assert_eq!(synthetic_source_for_key(".a.b"), None);
    }

    #[test]
    fn m13i2_file_cache_bounds_negative_memo_and_ownership() {
        let mut cache = FileIconCache::default();
        assert!(cache.is_empty());
        assert!(!cache.contains(".txt"));
        // 1 and 2 are never valid HICONs but insert() does not dereference;
        // only release()/cap-rejection destroy them, and destroy_icon ignores
        // invalid non-zero handles the same way the M12 probe did.
        assert!(cache.insert(".txt", 1));
        assert!(cache.contains(".txt"));
        assert_eq!(cache.get(".txt"), Some(1));
        // Duplicate key: the NEW handle is destroyed by insert (returns false)
        // and the old one stays owned.
        assert!(!cache.insert(".txt", 2));
        assert_eq!(cache.get(".txt"), Some(1));
        cache.mark_missing(".bad");
        assert!(cache.contains(".bad"));
        assert!(cache.is_missing(".bad"));
        assert_eq!(cache.get(".bad"), None);
        let known = cache.known_keys();
        assert_eq!(known.len(), 2);
        // Cap (M14/J1④ supersedes the M13 reject-at-cap): filling past the
        // bound EVICTS the least-recently-used entry instead of poisoning the
        // new key; the map never grows beyond the cap.
        let mut big = FileIconCache::default();
        for i in 0..FILE_ICON_CACHE_CAP {
            assert!(big.insert(&format!(".k{i}"), 0));
        }
        assert_eq!(big.len(), FILE_ICON_CACHE_CAP);
        assert!(big.insert(".overflow", 0));
        assert_eq!(big.len(), FILE_ICON_CACHE_CAP);
        assert_eq!(big.get(".k0"), None, "oldest entry evicted");
        assert!(big.get(".overflow").is_some(), "new entry lands");
        // release() clears both maps (handles here are all 0 = no-ops).
        big.release();
        assert!(big.is_empty());
        assert!(!big.contains(".overflow"));
    }

    #[test]
    fn m14j1_icon_key_for_text_matrix_no_io() {
        // M14/J1①+②: pure-text keying of the round-9 re-route — no `Path`
        // shell parse, no IO, safe for super-long strings.
        assert_eq!(
            icon_key_for_text(r"C:\x\dir\"),
            (DIR_KEY.to_string(), false)
        );
        assert_eq!(icon_key_for_text(r"C:\"), (DIR_KEY.to_string(), false));
        assert_eq!(icon_key_for_text("C:"), (DIR_KEY.to_string(), false));
        assert_eq!(
            icon_key_for_text(r"C:\x\B.TXT"),
            (".txt".to_string(), false)
        );
        assert_eq!(
            icon_key_for_text(r"C:\a\archive.tar.gz"),
            (".gz".to_string(), false)
        );
        assert_eq!(
            icon_key_for_text(r"C:\x\My Tools"),
            (NOEXT_KEY.to_string(), true)
        );
        assert_eq!(
            icon_key_for_text(r"C:\x\.gitignore"),
            (NOEXT_KEY.to_string(), false)
        );
        assert_eq!(icon_key_for_text(r"C:\x\y."), (NOEXT_KEY.to_string(), true));
        // MAX_PATH+ strings key fine (the old Path route was the reason for
        // the disk-parse slowness; text rules never touch the filesystem).
        let long = format!(r"C:\{}file.TXT", "a\\".repeat(300));
        assert_eq!(icon_key_for_text(&long), (".txt".to_string(), false));
        // UNC share root = directory glyph, decided purely in text (never
        // probed: metadata on `\\...` would hit the network). Deeper UNC files
        // key by extension; dot-less UNC names never probe either.
        assert_eq!(
            icon_key_for_text(r"\\server\share"),
            (DIR_KEY.to_string(), false)
        );
        assert_eq!(
            icon_key_for_text(r"\\server\share\readme"),
            (NOEXT_KEY.to_string(), false)
        );
        assert_eq!(
            icon_key_for_text(r"\\server\share\a.LOG"),
            (".log".to_string(), false)
        );
        // Degenerate input: no panic, keyable, no probe.
        assert_eq!(icon_key_for_text(""), (NOEXT_KEY.to_string(), false));
    }

    #[test]
    fn m14j1_fetch_zero_calls_and_lru_eviction() {
        // J1③: the same extension NEVER reaches the shell twice.
        let mut cache = FileIconCache::default();
        let calls = std::cell::Cell::new(0usize);
        let mut extract = |k: &str| {
            calls.set(calls.get() + 1);
            Some(1000 + k.chars().count() as isize)
        };
        assert_eq!(cache.fetch_with(".pdf", &mut extract), Some(1004));
        assert_eq!(calls.get(), 1);
        assert_eq!(cache.fetch_with(".pdf", &mut extract), Some(1004));
        assert_eq!(
            calls.get(),
            1,
            "same extension must never re-call the shell"
        );
        // Failures are negatively memoised (retry = zero calls).
        assert_eq!(cache.fetch_with(".zzz9", &mut |_: &str| None), None);
        assert!(cache.is_missing(".zzz9"));
        assert_eq!(cache.fetch_with(".zzz9", &mut extract), None);
        assert_eq!(calls.get(), 1);
        // J1④: over the cap the LEAST-RECENTLY-USED key is evicted (its
        // handle destroyed), the new key lands; touched keys survive; an
        // evicted key is fetchable again (LRU, not poisoned as missing).
        let mut big = FileIconCache::default();
        for i in 0..FILE_ICON_CACHE_CAP {
            assert!(big.insert(&format!(".k{i}"), 0));
        }
        big.touch(".k0");
        assert!(
            big.fetch_with(".overflow", &mut |k: &str| Some(
                k.chars().count() as isize + 100
            ))
            .is_some()
        );
        assert_eq!(big.len(), FILE_ICON_CACHE_CAP);
        assert!(big.get(".overflow").is_some());
        assert!(big.get(".k0").is_some(), "touched key survives eviction");
        assert!(
            !big.is_missing(".k1"),
            "eviction must not mark the victim missing"
        );
        assert_eq!(big.get(".k1"), None, "oldest untouched key was evicted");
        let refetch = std::cell::Cell::new(0usize);
        assert_eq!(
            big.fetch_with(".k1", &mut |_| {
                refetch.set(refetch.get() + 1);
                Some(5)
            }),
            Some(5)
        );
        assert_eq!(refetch.get(), 1, "evicted keys are re-fetchable");
    }

    #[test]
    fn m15k3_warm_keys_dedup_capped_and_idempotent() {
        let a = icon_warm_keys(ICON_WARM_DEFAULT_MAX);
        let b = icon_warm_keys(ICON_WARM_DEFAULT_MAX);
        assert_eq!(a, b, "idempotent");
        assert!(a.len() <= ICON_WARM_DEFAULT_MAX);
        assert_eq!(
            a.iter()
                .cloned()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            a.len(),
            "dedup (seed uppercase round trip must collapse)"
        );
        for key in &a {
            assert!(
                (key.starts_with('.') && key.len() > 2 && !key.contains(".."))
                    || key == DIR_KEY
                    || key == NOEXT_KEY,
                "bad warm key {key}"
            );
            assert_eq!(key.as_str(), key.to_ascii_lowercase().as_str());
        }
        for core in [".exe", ".txt", ".pdf", ".lnk", DIR_KEY] {
            assert!(a.iter().any(|k| k == core), "core key {core} missing");
        }
        let small = icon_warm_keys(3);
        assert_eq!(small.len(), 8, "floor 8 keeps the useful head");
        assert!(small.starts_with(&[".exe".to_string(), ".lnk".to_string(), ".txt".to_string()]));
        let capped = icon_warm_keys(20);
        assert_eq!(capped.len(), 20);
    }

    #[test]
    fn m15k3_adopt_warm_lands_every_handle_exactly_once() {
        use std::cell::Cell;
        let mut cache = FileIconCache::default();
        // pre-existing key: its warm duplicate must be destroyed, not leaked
        assert!(cache.insert(".txt", 11));
        let destroyed = Cell::new(0usize);
        let batch: WarmIconBatch = vec![
            (".txt".into(), 22),
            (".pdf".into(), 33),
            (".zip".into(), 44),
        ];
        let (adopted, dup) = cache.adopt_warm(batch, &mut |h| {
            assert_ne!(h, 11, "resident handle 11 must never be destroyed");
            assert_ne!(h, 33);
            assert_ne!(h, 44);
            destroyed.set(destroyed.get() + 1);
        });
        assert_eq!((adopted, dup), (2, 1));
        assert_eq!(destroyed.get(), 1);
        assert_eq!(cache.get(".txt"), Some(11), "first resident wins");
        assert_eq!(cache.get(".pdf"), Some(33));
        assert_eq!(cache.known_keys().len(), 3);
        cache.release();
    }

    #[test]
    fn m13i2_slot_state_matrix() {
        let mut apps = AppIconCache::default();
        apps.replace(HashMap::from([(r"c:\win\notepad.exe".to_string(), 7isize)]));
        let mut files = FileIconCache::default();
        files.insert(".txt", 9);
        files.mark_missing(".zzz");
        files.insert(CALC_KEY, 11);
        let mut path_keys = HashMap::new();
        path_keys.insert(r"c:\docs\a.txt".to_string(), ".txt".to_string());
        path_keys.insert(r"c:\docs\b.zzz".to_string(), ".zzz".to_string());
        path_keys.insert(r"c:\docs\new.md".to_string(), ".md".to_string());
        let provider = RowIcons {
            apps: &apps,
            files: &files,
            path_keys: &path_keys,
            apps_ready: true,
            placeholder: HBRUSH(std::ptr::null_mut()),
            row96: 52,
        };
        // App row with a cached handle.
        assert_eq!(
            provider.slot_state(&hint_row("n", r"C:\Win\notepad.exe", ItemSource::App)),
            SlotState::Icon(7)
        );
        // App row, cache ready, this app missing -> blank (no placeholder).
        assert_eq!(
            provider.slot_state(&hint_row("x", r"C:\win\ghost.exe", ItemSource::App)),
            SlotState::Blank
        );
        // File row with resolved extension.
        assert_eq!(
            provider.slot_state(&hint_row("a", r"C:\docs\a.txt", ItemSource::File)),
            SlotState::Icon(9)
        );
        // File row with known-missing extension -> blank.
        assert_eq!(
            provider.slot_state(&hint_row("b", r"C:\docs\b.zzz", ItemSource::File)),
            SlotState::Blank
        );
        // File row whose key is still in flight -> placeholder.
        assert_eq!(
            provider.slot_state(&hint_row("m", r"C:\docs\new.md", ItemSource::File)),
            SlotState::Placeholder
        );
        // Path row never scheduled -> placeholder (not blank, I2.3).
        assert_eq!(
            provider.slot_state(&hint_row("p", r"C:\other\q.rs", ItemSource::Path)),
            SlotState::Placeholder
        );
        // Specials.
        assert_eq!(
            provider.slot_state(&hint_row("=", "42", ItemSource::Calc)),
            SlotState::Icon(11)
        );
        assert_eq!(
            provider.slot_state(&hint_row("c", "dir", ItemSource::Command)),
            SlotState::Placeholder
        );
        // Expansion never draws.
        assert_eq!(
            provider.slot_state(&hint_row("more", "", ItemSource::Expansion)),
            SlotState::None
        );
        // Not-ready app cache flips App missing -> placeholder.
        let building = RowIcons {
            apps: &AppIconCache::default(),
            files: &files,
            path_keys: &path_keys,
            apps_ready: false,
            placeholder: HBRUSH(std::ptr::null_mut()),
            row96: 52,
        };
        assert_eq!(
            building.slot_state(&hint_row("x", r"C:\win\any.exe", ItemSource::App)),
            SlotState::Placeholder
        );
    }

    #[test]
    fn m13i2_extract_icon_for_key_handles_real_and_synth() {
        let _serial = ICON_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Synthetic extension key: resolves without any disk file (drive Z:
        // unmapped on the reference machine proves no-IO).
        let handle = extract_icon_for_key(".txt", None).expect(".txt association icon");
        assert_ne!(handle, 0);
        shell::destroy_icon(handle);
        // Real-file special: use the test exe as a stand-in "system exe".
        let exe = std::env::current_exe().expect("test exe");
        let handle = extract_icon_for_key(CMD_KEY, Some(&exe)).expect("real exe icon");
        assert_ne!(handle, 0);
        shell::destroy_icon(handle);
        // Unknown shape with no real override: refused, no shell call.
        assert_eq!(extract_icon_for_key("bogus", None), None);
    }

    #[test]
    fn m13i2_batch_delivery_reclaims_every_handle_once() {
        let _serial = ICON_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Simulate the worker contract: every batch item is either adopted by
        // the cache or destroyed (mirrors the WM_APP_FILE_ICONS handler).
        // Warm-up FIRST (same lesson as m12g3_icon_build): the cold process
        // pays a one-time shell32 icon-machine setup that DESTROYING our
        // handles does not return — measuring before it made the baseline
        // assert order-dependent (observed flake, batch close).
        if let Some(warm) = extract_icon_for_key(".ini", None) {
            shell::destroy_icon(warm);
        }
        let gdi_before = gdi_objects();
        let mut cache = FileIconCache::default();
        let mut path_keys: HashMap<String, String> = HashMap::new();
        let batch: FileIconBatch = vec![
            (
                r"c:\a\x.txt".to_string(),
                ".txt".to_string(),
                extract_icon_for_key(".txt", None),
            ),
            (
                r"c:\a\y.txt".to_string(),
                ".txt".to_string(),
                extract_icon_for_key(".txt", None),
            ),
            (r"c:\a\z.q".to_string(), ":bogus".to_string(), None),
        ];
        for (path, key, handle) in batch {
            path_keys.insert(path, key.clone());
            match handle {
                Some(h) => {
                    cache.insert(&key, h);
                }
                None => cache.mark_missing(&key),
            }
        }
        // Second ".txt" handle must have been destroyed by insert() (dup key).
        assert_eq!(cache.len(), 1);
        assert!(cache.contains(":bogus"));
        cache.release();
        let gdi_after = gdi_objects();
        assert!(
            gdi_after <= gdi_before + 2,
            "batch handles must return to baseline: {gdi_before} -> {gdi_after}"
        );
    }

    #[test]
    fn m12g3_icon_build_is_bounded_and_leak_free() {
        let _serial = ICON_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Headless resource probe (no window, no desktop contact): build icons
        // for a set of REAL system executables, assert bounded GDI/PrivateBytes
        // growth per icon, and that release() returns GDI to the baseline.
        let system_root = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
        let dir = system_root.join("System32");
        let mut candidates: Vec<std::path::PathBuf> = [
            "notepad.exe",
            "mspaint.exe",
            "calc.exe",
            "winver.exe",
            "charmap.exe",
            "snippingtool.exe",
            "write.exe",
            "clock.exe",
            "explorer.exe",
            "taskmgr.exe",
            "regedit.exe",
            "cmd.exe",
        ]
        .iter()
        .map(|name| dir.join(name))
        .filter(|p| p.exists())
        .collect();
        assert!(
            candidates.len() >= 6,
            "expected several system exes, got {}",
            candidates.len()
        );
        // Warm-up pass: the FIRST extraction pays a one-time setup (shell icon
        // cache, resource loader); the task book red lines are about the
        // per-icon steady state, so measure after warm-up. The measured
        // one-time cost is logged by the first M12 test run into
        // dev-notes ("每应用一 HICON 的增量必须落纸").
        for warm in candidates.drain(..3) {
            if let Some(handle) = shell::file_icon(&warm) {
                shell::destroy_icon(handle);
            }
        }

        let sources: Vec<(String, std::path::PathBuf)> = candidates
            .iter()
            .map(|p| (p.to_string_lossy().to_lowercase(), p.clone()))
            .collect();

        let gdi_before = gdi_objects();
        let private_before = private_bytes();
        let map = build_icon_map(&sources);
        let gdi_after = gdi_objects();
        let private_after = private_bytes();

        // Shell icon lookup can legitimately fail for stub executables on
        // some machines, so the map may be a subset — BOUNDS are the contract.
        assert!(!map.is_empty(), "icons built for real exes");
        assert!(
            map.len() <= sources.len(),
            "never more handles than sources"
        );
        let growth = (gdi_after - gdi_before).max(0);
        // ~10 GDI objects per 32x32 icon observed (color bitmap + mask + DIB
        // surfaces); gate linearly with generous slack, exact table lands in
        // dev-notes from this probe's run output.
        assert!(
            growth >= map.len() as i32 - 2 && growth <= map.len() as i32 * 16 + 8,
            "GDI growth {growth} outside bounds for {} icons",
            map.len()
        );
        let private_delta_kb = (private_after.saturating_sub(private_before)) / 1024;
        // Machine-readable probe line (run with --nocapture) feeding the
        // dev-notes「每应用一 HICON 增量」table — M12/G3 落纸要求.
        eprintln!(
            "M12G3PROBE sources={} icons={} gdi_growth={} private_delta_kb={}",
            sources.len(),
            map.len(),
            growth,
            private_delta_kb
        );
        assert!(
            private_delta_kb <= 64 * map.len() as u64 + 512,
            "PrivateBytes delta {}KB exceeds bound for {} icons",
            private_delta_kb,
            map.len()
        );

        // Release returns GDI to baseline (destroy == create, no leak).
        let mut cache = AppIconCache::default();
        cache.replace(map);
        cache.release();
        let gdi_released = gdi_objects();
        assert!(
            gdi_released <= gdi_before + 2,
            "GDI after release {gdi_released} vs baseline {gdi_before} (leak?)"
        );
    }

    fn gdi_objects() -> i32 {
        // SAFETY: GetCurrentProcess returns the current-process pseudo handle
        // (the documented "this process" value for GetGuiResources; a NULL
        // handle silently fails and returns 0 — first probe caught that).
        unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) as i32 }
    }

    fn private_bytes() -> u64 {
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        // SAFETY: current process pseudo-handle + correctly sized struct
        // (the API is declared for the base struct but accepts EX when cb
        // says so; the M5 probe already validated this layout — PageFaultCount
        // is a DWORD, PrivateUsage is the trailing usize).
        let ok = unsafe {
            GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut counters as *mut PROCESS_MEMORY_COUNTERS_EX
                    as *mut windows::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS,
                size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            )
        };
        if ok.is_ok() {
            counters.PrivateUsage as u64
        } else {
            0
        }
    }
}
