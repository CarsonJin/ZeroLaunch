//! Start Menu `.lnk` enumeration and `IShellLinkW` resolution.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{Interface, PCWSTR};
use zr_core::platform::{AppIndexSource, AppRecord};

/// Statistics from one Start Menu scan (logged by `zr-app`).
#[derive(Debug, Default, Clone)]
pub struct ScanStats {
    /// Number of `.lnk` files discovered.
    pub lnk_files: usize,
    /// Number of valid, non-uninstall shortcuts resolved to records.
    pub parsed: usize,
    /// Shortcuts whose target could not be resolved or does not exist.
    pub invalid: usize,
    /// Shortcuts skipped as uninstall entries.
    pub skipped_uninstall: usize,
    /// Shortcuts skipped as duplicates of an earlier target path.
    pub duplicates: usize,
    /// Final records (deduplicated).
    pub records: Vec<AppRecord>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) struct ComGuard {
    initialized: bool,
}

impl ComGuard {
    pub(crate) fn init() -> Result<Self, String> {
        // SAFETY: standard COM initialization on the calling thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if hr.is_ok() {
            Ok(ComGuard { initialized: true })
        } else if hr == RPC_E_CHANGED_MODE {
            // Already initialized with a different threading model: usable.
            Ok(ComGuard { initialized: false })
        } else {
            Err(format!("CoInitializeEx failed: {hr:?}"))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: balances the successful CoInitializeEx in init().
            unsafe { CoUninitialize() };
        }
    }
}

/// User and common Start Menu `Programs` directories from the environment.
pub fn start_menu_dirs() -> (Option<PathBuf>, Option<PathBuf>) {
    let user = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .map(|p| p.join(r"Microsoft\Windows\Start Menu\Programs"))
        .filter(|p| p.is_dir());
    let common = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .map(|p| p.join(r"Microsoft\Windows\Start Menu\Programs"))
        .filter(|p| p.is_dir());
    (user, common)
}

/// Recursively collects `.lnk` files below `dir` (sorted, deterministic).
pub fn collect_lnk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_lnk_files(&path, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        {
            out.push(path);
        }
    }
}

/// Whether the shortcut should be skipped as an uninstall entry.
pub fn is_uninstall_entry(name: &str, target: Option<&Path>) -> bool {
    let lower_name = name.to_lowercase();
    if lower_name.contains("uninstall") || lower_name.contains("卸载") {
        return true;
    }
    if let Some(target) = target {
        let file = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_lowercase();
        if file.starts_with("unins") || file == "uninst.exe" || file == "uninstall.exe" {
            return true;
        }
    }
    false
}

fn dedupe_key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// Resolves one `.lnk` file to its target path via `IShellLinkW`.
fn resolve_lnk(lnk_path: &Path) -> Result<PathBuf, String> {
    let lnk_w = wide(&lnk_path.to_string_lossy());
    // SAFETY: COM is initialized on this thread; `ShellLink` is the standard
    // ShellLink coclass and `IPersistFile::Load` reads the shortcut file.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("CoCreateInstance(ShellLink) failed: {e}"))?;
        let persist: IPersistFile = link
            .cast()
            .map_err(|e| format!("cast to IPersistFile failed: {e}"))?;
        persist
            .Load(PCWSTR(lnk_w.as_ptr()), STGM_READ)
            .map_err(|e| format!("IPersistFile::Load failed: {e}"))?;
        let mut buffer = [0u16; 1024];
        // SLGP flags = 0: resolved path (environment variables expanded).
        link.GetPath(&mut buffer, std::ptr::null_mut(), 0)
            .map_err(|e| format!("IShellLinkW::GetPath failed: {e}"))?;
        let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        if end == 0 {
            return Err("shortcut resolved to an empty path".to_string());
        }
        Ok(PathBuf::from(String::from_utf16_lossy(&buffer[..end])))
    }
}

fn display_name(lnk_path: &Path) -> String {
    lnk_path
        .file_stem()
        .map(|s| s.to_string_lossy().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| lnk_path.to_string_lossy().into_owned())
}

/// Scans the given Start Menu directories (user first, then common),
/// resolving `.lnk` targets via COM.
pub fn scan_start_menu(
    user_dir: Option<&Path>,
    common_dir: Option<&Path>,
) -> Result<ScanStats, String> {
    let mut lnk_files = Vec::new();
    if let Some(dir) = user_dir {
        collect_lnk_files(dir, &mut lnk_files);
    }
    if let Some(dir) = common_dir {
        collect_lnk_files(dir, &mut lnk_files);
    }
    if lnk_files.is_empty() {
        return Ok(ScanStats::default());
    }

    let _com = ComGuard::init()?;
    let mut stats = ScanStats {
        lnk_files: lnk_files.len(),
        ..Default::default()
    };
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for lnk in lnk_files {
        let name = display_name(&lnk);
        if is_uninstall_entry(&name, None) {
            stats.skipped_uninstall += 1;
            continue;
        }
        let target = match resolve_lnk(&lnk) {
            Ok(target) if target.exists() => target,
            Ok(_) | Err(_) => {
                stats.invalid += 1;
                continue;
            }
        };
        if is_uninstall_entry(&name, Some(&target)) {
            stats.skipped_uninstall += 1;
            continue;
        }
        let key = dedupe_key(&target);
        if !seen.insert(key) {
            stats.duplicates += 1;
            continue;
        }
        stats.parsed += 1;
        // M12/G3: remember the `.lnk` as the icon source (SHGetFileInfo on it
        // resolves the shortcut's own GetIconLocation with exe fallback).
        stats.records.push(AppRecord {
            name,
            path: target,
            icon_source: Some(lnk),
        });
    }
    Ok(stats)
}

/// Real Start Menu index source implementing `AppIndexSource`.
#[derive(Debug, Default)]
pub struct StartMenuIndex;

impl AppIndexSource for StartMenuIndex {
    fn enumerate(&self) -> Result<Vec<AppRecord>, String> {
        let (user, common) = start_menu_dirs();
        scan_start_menu(user.as_deref(), common.as_deref()).map(|s| s.records)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uninstall_detection_covers_name_and_target() {
        assert!(is_uninstall_entry("Uninstall Foo", None));
        assert!(is_uninstall_entry("卸载 Foo", None));
        assert!(is_uninstall_entry(
            "Foo",
            Some(Path::new(r"C:\App\unins000.exe"))
        ));
        assert!(is_uninstall_entry(
            "Foo",
            Some(Path::new(r"C:\App\uninstall.exe"))
        ));
        assert!(!is_uninstall_entry(
            "Notepad",
            Some(Path::new(r"C:\Windows\notepad.exe"))
        ));
    }

    #[test]
    fn collects_lnk_files_recursively_and_ignores_other_files() {
        let dir =
            std::env::temp_dir().join(format!("zerolaunch-appindex-test-{}", std::process::id()));
        let sub = dir.join("Sub Folder");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&sub).expect("create temp dir");
        std::fs::write(dir.join("A.lnk"), b"x").expect("write");
        std::fs::write(dir.join("B.LNK"), b"x").expect("write");
        std::fs::write(dir.join("notes.txt"), b"x").expect("write");
        std::fs::write(sub.join("C.lnk"), b"x").expect("write");

        let mut out = Vec::new();
        collect_lnk_files(&dir, &mut out);
        assert_eq!(out.len(), 3);
        assert!(out.iter().any(|p| p.ends_with("A.lnk")));
        assert!(out.iter().any(|p| p.ends_with("B.LNK")));
        assert!(out.iter().any(|p| p.ends_with("C.lnk")));
        assert!(!out.iter().any(|p| p.ends_with("notes.txt")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_missing_directories_is_empty_without_errors() {
        let stats = scan_start_menu(None, None).expect("no com needed for empty scan");
        assert_eq!(stats.lnk_files, 0);
        assert_eq!(stats.records.len(), 0);
    }
}
