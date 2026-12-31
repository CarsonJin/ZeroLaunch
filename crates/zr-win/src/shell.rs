//! Shell integration: `ShellExecuteW`, `CreateProcessW`, clipboard and
//! Recycle Bin deletion (`SHFileOperationW`). Reveal uses the shell PIDL API
//! (`SHOpenFolderAndSelectItems`), never a spawned process (M10/F1).

use std::ffi::OsStr;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::Globalization::{
    GetOEMCP, MultiByteToWideChar, WC_NO_BEST_FIT_CHARS, WideCharToMultiByte,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Threading::{
    CREATE_NEW_CONSOLE, CREATE_NO_WINDOW, CreateProcessW, INFINITE, PROCESS_INFORMATION,
    STARTUPINFOW, WaitForSingleObject,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, ILClone,
    ILCreateFromPathW, ILFree, ILGetSize, ILRemoveLastID, SHFILEINFOW, SHFILEOPSTRUCTW,
    SHFileOperationW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW,
    SHOpenFolderAndSelectItems, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{CopyIcon, DestroyIcon, HICON, SW_SHOWNORMAL};
use windows::core::{BOOL, PCSTR, PCWSTR, PWSTR, w};
use zr_core::platform::{ClipboardService, ShellService};

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Quotes `program` for `CreateProcessW` when it contains spaces and is not
/// already quoted.
pub fn quote_program(program: &str) -> String {
    let trimmed = program.trim();
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        trimmed.to_string()
    } else if trimmed.contains(' ') || trimmed.contains('\t') {
        format!("\"{trimmed}\"")
    } else {
        trimmed.to_string()
    }
}

/// Builds the `lpCommandLine` string. Arguments are treated as pre-formatted
/// command-line fragments (core `provider::cmd::build_args` already applies
/// cmd.exe's `/c` quoting rules), so they are joined verbatim.
pub fn build_command_line(program: &str, args: &[String]) -> String {
    let mut line = quote_program(program);
    for arg in args {
        line.push(' ');
        line.push_str(arg);
    }
    line
}

/// Creation flags for cmd execution: visible new console or no window.
pub fn creation_flags(show_console: bool) -> u32 {
    if show_console {
        CREATE_NEW_CONSOLE.0
    } else {
        CREATE_NO_WINDOW.0
    }
}

/// Deletes stale `cmd-*.cmd` files from `<temp>/ZeroLaunch` (e.g. left over
/// after a crash).
pub fn cleanup_stale_temp_scripts(temp_dir: &Path) -> usize {
    let dir = temp_dir.join("ZeroLaunch");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if name.starts_with("cmd-") && name.ends_with(".cmd") && std::fs::remove_file(&path).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// Opens a directory in Explorer or a file with its default program.
pub fn open_path(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err("cannot open an empty path".to_string());
    }
    let target = wide_path(path);
    // SAFETY: `target` is a valid NUL-terminated wide string for the call.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = result.0 as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(format!(
            "ShellExecuteW failed for '{}' (code {code})",
            path.display()
        ))
    }
}

/// M30: opens a web target (`http(s)://…` / `mailto:…`) with the system
/// default handler. Same ShellExecuteW safety discipline as `open_path`:
/// own the NUL-terminated wide buffer, refuse empty strings and embedded
/// NULs (windows-rs empty-slice/str pitfalls, M24f case). Failures return
/// the error string for the status line — never a dialog, never a crash.
pub fn open_url(url: &str) -> Result<(), String> {
    if url.is_empty() {
        return Err("cannot open an empty url".to_string());
    }
    if url.contains('\0') {
        return Err("url contains a NUL character".to_string());
    }
    let target = wide(url);
    // SAFETY: `target` is a valid NUL-terminated wide string for the call.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = result.0 as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(format!(
            "ShellExecuteW failed for '{}' (code {code})",
            url.chars().take(120).collect::<String>()
        ))
    }
}

/// M10/F1: pure decision of how `reveal_path` transports a reveal, split out
/// so the routing matrix is unit-testable without touching Explorer. The
/// process-spawn route (`explorer.exe /select` via CreateProcessW) and its
/// helpers are DELETED — two rounds of CREATE_NO_WINDOW still flashed a
/// window for the user, and the official shell API cannot flash because no
/// child process is ever created.
#[derive(Debug, PartialEq, Eq)]
pub enum RevealPlan {
    /// Existing directory: open the folder itself
    /// (`SHOpenFolderAndSelectItems` with no child items).
    OpenFolder,
    /// Existing file: open the parent folder with the file selected.
    SelectInParent,
    /// Path no longer exists: fall back to `open_path` on the path itself;
    /// that failing too is surfaced to the caller as an error (status line
    /// only — no dialog, no crash, no second fallback process).
    FallbackOpen,
}

/// Pure: classifies `path` for the reveal transport (no shell calls).
pub fn reveal_plan(path: &Path) -> RevealPlan {
    if !path.exists() {
        RevealPlan::FallbackOpen
    } else if path.is_dir() {
        RevealPlan::OpenFolder
    } else {
        RevealPlan::SelectInParent
    }
}

/// M11/H1: byte offset of the relative child PIDL inside the absolute child
/// buffer. Layout facts (MSDN ITEMIDLIST): an absolute PIDL is a sequence of
/// SHITEMIDs terminated by one NULL WORD; the parent's absolute buffer shares
/// the leading bytes of the child's, so the child's RELATIVE tail starts at
/// `ILGetSize(parent)` MINUS the 2-byte terminator the child buffer does not
/// contain. M10 used the full size — the pointer overshot into the tail
/// terminator, Explorer received an empty relative PIDL and opened the
/// parent folder WITHOUT selecting the file (round-6 user regression).
pub const PIDL_TERMINATOR_BYTES: usize = 2;

pub fn relative_child_offset(parent_ilsize: u32) -> usize {
    (parent_ilsize as usize).saturating_sub(PIDL_TERMINATOR_BYTES)
}

/// PIDL reveal via shell32: `ILCreateFromPathW` + (for files) parent via
/// `ILClone`+`ILRemoveLastID`, selection via the relative tail of the
/// absolute child PIDL (documented ILGetSize offset pattern). No process is
/// created at any point, so a console/toolkit flash window is physically
/// impossible. All PIDL buffers are freed on every exit path.
fn shell_reveal(path: &Path, select: bool) -> Result<(), String> {
    let display = path.display().to_string();
    let buffer = wide_path(path);
    // SAFETY: `buffer` is a valid NUL-terminated wide path for the call;
    // every returned PIDL is ILFree'd below; `rel` points inside the `abs`
    // buffer at the documented parent-size offset and is not freed itself.
    unsafe {
        let abs = ILCreateFromPathW(PCWSTR(buffer.as_ptr()));
        if abs.is_null() {
            return Err(format!("ILCreateFromPathW failed for '{display}'"));
        }
        let outcome = if select {
            let parent = ILClone(abs as *const ITEMIDLIST);
            if parent.is_null() {
                ILFree(Some(abs as *const ITEMIDLIST));
                return Err(format!("ILClone(parent) failed for '{display}'"));
            }
            if !ILRemoveLastID(Some(parent)).as_bool() {
                ILFree(Some(parent as *const ITEMIDLIST));
                ILFree(Some(abs as *const ITEMIDLIST));
                return Err(format!("ILRemoveLastID failed for '{display}'"));
            }
            let rel = (abs as *const u8).add(relative_child_offset(ILGetSize(Some(
                parent as *const ITEMIDLIST,
            )))) as *const ITEMIDLIST;
            let items = [rel];
            let r = SHOpenFolderAndSelectItems(parent as *const ITEMIDLIST, Some(&items), 0);
            ILFree(Some(parent as *const ITEMIDLIST));
            r
        } else {
            SHOpenFolderAndSelectItems(abs as *const ITEMIDLIST, None, 0)
        };
        ILFree(Some(abs as *const ITEMIDLIST));
        outcome.map_err(|e| format!("SHOpenFolderAndSelectItems failed for '{display}': {e}"))
    }
}

/// Reveals a path in Explorer (M10/F1 root fix): existing files are selected
/// in their parent folder and existing directories are opened directly via
/// `SHOpenFolderAndSelectItems` — NO child process is created on any branch,
/// so the round-3/4/5 flash cannot recur by construction. A vanished path
/// falls back to `open_path` once; its failure is only an `Err` for the
/// status line (no dialog, no crash, no further fallback spawn). File
/// ACTIVATION (Enter/double-click) keeps `open_path`/ShellExecute so user
/// file associations stay in charge — only reveal's transport changed.
pub fn reveal_path(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err("cannot reveal an empty path".to_string());
    }
    match reveal_plan(path) {
        RevealPlan::FallbackOpen => {
            open_path(path).map_err(|e| format!("reveal '{}' failed: {e}", path.display()))
        }
        RevealPlan::OpenFolder => shell_reveal(path, false),
        RevealPlan::SelectInParent => shell_reveal(path, true),
    }
}

/// Runs a command via `CreateProcessW`. When the caller passes `temp_script`
/// (multiline commands only; built by `zr-core::provider::cmd`), that exact
/// file is removed after the child exits. Nothing is ever inferred from
/// `args`, so a user command line shaped like a temp script path can never
/// cause a user file to be deleted.
pub fn run_command(
    program: &str,
    args: &[String],
    working_dir: &Path,
    show_console: bool,
    temp_script: Option<&Path>,
) -> Result<(), String> {
    if program.trim().is_empty() {
        return Err("program is empty".to_string());
    }
    let command_line = build_command_line(program, args);
    let mut cmdline = wide(&command_line);
    let cwd = wide_path(working_dir);
    let temp_script = temp_script.map(Path::to_path_buf);
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: buffers are mutable/valid for the duration of the call; `info`
    // is a valid out pointer.
    let spawned = unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(cmdline.as_mut_ptr())),
            None,
            None,
            false,
            windows::Win32::System::Threading::PROCESS_CREATION_FLAGS(creation_flags(show_console)),
            None,
            PCWSTR(cwd.as_ptr()),
            &startup,
            &mut info,
        )
    };
    if let Err(err) = spawned {
        if let Some(script) = temp_script {
            let _ = std::fs::remove_file(script);
        }
        return Err(format!(
            "CreateProcessW failed for '{command_line}' in '{}': {err}",
            working_dir.display()
        ));
    }
    // SAFETY: thread handle is owned by this process and no longer needed.
    let _ = unsafe { CloseHandle(info.hThread) };
    if let Some(script) = temp_script {
        // HANDLE is not Send; pass the raw pointer value across the thread.
        let process_raw = info.hProcess.0 as usize;
        let script_for_failure = script.clone();
        let spawned_waiter = std::thread::Builder::new()
            .name("zerolaunch-cmd-cleanup".to_string())
            .spawn(move || {
                let process = HANDLE(process_raw as *mut core::ffi::c_void);
                // SAFETY: `process` is a valid process handle owned by this
                // thread after the spawn call above; it is closed here.
                unsafe {
                    WaitForSingleObject(process, INFINITE);
                    let _ = CloseHandle(process);
                }
                let _ = std::fs::remove_file(&script);
            });
        if spawned_waiter.is_err() {
            // SAFETY: closing our copy because no waiter thread took ownership.
            let _ = unsafe { CloseHandle(info.hProcess) };
            let _ = std::fs::remove_file(script_for_failure);
        }
    } else {
        // SAFETY: process handle is no longer needed (fire-and-forget launch).
        let _ = unsafe { CloseHandle(info.hProcess) };
    }
    Ok(())
}

/// Active system OEM code page (e.g. 936 on Simplified Chinese Windows).
pub fn oem_codepage() -> u32 {
    // SAFETY: parameterless kernel32 query.
    unsafe { GetOEMCP() }
}

/// M12/G5: builds the editor command line (`"editor" "file"`, quoting via
/// `quote_program`). Pure function so the quoting matrix is unit-testable
/// without spawning anything.
pub fn editor_command_line(file: &Path, editor: &Path) -> String {
    build_command_line(
        &editor.to_string_lossy(),
        &[quote_program(&file.to_string_lossy())],
    )
}

/// Spawns `command_line` with `CREATE_NO_WINDOW`, fire-and-forget (both child
/// handles closed immediately). M12/G5 lesson carried from M10/F1: this path
/// is only used for GUI children (the editor) — a console subsystem program
/// would run invisibly, which is correct for reveal's old route but never
/// happens here because callers pass an editor exe.
fn spawn_detached_hidden(command_line: &str) -> Result<(), String> {
    let mut cmdline = wide(command_line);
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: `cmdline` is mutable and lives across the call; `info` is a
    // valid out pointer.
    let spawned = unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(cmdline.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NO_WINDOW,
            None,
            PCWSTR::null(),
            &startup,
            &mut info,
        )
    };
    if let Err(err) = spawned {
        return Err(format!("CreateProcessW failed for '{command_line}': {err}"));
    }
    // SAFETY: fire-and-forget; both returned handles are owned here.
    let _ = unsafe { CloseHandle(info.hThread) };
    // SAFETY: process handle closed immediately (child keeps its own ref).
    let _ = unsafe { CloseHandle(info.hProcess) };
    Ok(())
}

/// M12/G5: opens `file` in `editor` without ever flashing a console window
/// (no ShellExecute verb, direct CREATE_NO_WINDOW spawn).
pub fn edit_with_editor(file: &Path, editor: &Path) -> Result<(), String> {
    if file.as_os_str().is_empty() || editor.as_os_str().is_empty() {
        return Err("cannot edit with an empty file or editor path".to_string());
    }
    if !editor.is_file() {
        return Err(format!("editor not found: {}", editor.display()));
    }
    spawn_detached_hidden(&editor_command_line(file, editor))
}

/// M12/G3: extracts the shell icon handle for `path` as a 32x32 `HICON`
/// (returned as `isize`). For `.lnk` inputs the shell resolves the shortcut's
/// own `GetIconLocation` with exe fallback [依据·外部惯例: SHGetFileInfo
/// shortcut handling]. Caller owns the handle and must `destroy_icon` it.
///
/// COM is initialized per call on the calling thread (balanced
/// init/uninitialize): `SHGetFileInfoW` needs apartment services for shell
/// objects, and without it concurrent first-calls intermittently returned
/// `None` (observed in the M12 icon probe tests before this fix).
pub fn file_icon(path: &Path) -> Option<isize> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let _com = crate::app_index::ComGuard::init().ok()?;
    let target = wide_path(path);
    let mut info = SHFILEINFOW::default();
    // SAFETY: `info` is a valid out pointer and cbSize matches the struct;
    // the returned HICON is process-owned and destroyed by the caller.
    let written = unsafe {
        SHGetFileInfoW(
            PCWSTR(target.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if written == 0 || info.hIcon.0.is_null() {
        return None;
    }
    Some(info.hIcon.0 as isize)
}

/// Releases an icon handle obtained from [`file_icon`] (`DestroyIcon`).
/// `0`/invalid handles are ignored so double-release is impossible.
pub fn destroy_icon(handle: isize) {
    if handle == 0 {
        return;
    }
    // SAFETY: handle came from SHGetFileInfoW and is destroyed exactly once
    // by the cache that owns it.
    let _ = unsafe { DestroyIcon(HICON(handle as *mut core::ffi::c_void)) };
}

/// M14/J7: `CopyIcon` clone of a cached template handle. The row-menu
/// ownership contract DESTROYS every entry icon when tracking returns, so the
/// resident template is never handed out directly — only fresh copies, which
/// the menu releases. `None` on copy failure (icon-less menu item, never a
/// block).
pub fn copy_icon(handle: isize) -> Option<isize> {
    if handle == 0 {
        return None;
    }
    // SAFETY: `handle` is a live HICON owned by the memo; CopyIcon returns a
    // NEW process-owned handle (destroyed by the menu consumer).
    let copied = unsafe { CopyIcon(HICON(handle as *mut core::ffi::c_void)) }.ok()?;
    (!copied.0.is_null()).then_some(copied.0 as isize)
}

/// M13/I2: association icon for an EXTENSION KEY without touching the disk.
/// `SHGetFileInfoW` with `SHGFI_USEFILEATTRIBUTES` resolves the registered
/// handler for the (synthetic) file name's extension — a missing or
/// permission-locked real file cannot fail the lookup, which is exactly what
/// the bounded per-extension cache needs. `is_dir` selects the generic
/// folder glyph. COM is initialized per call (same race fix as [`file_icon`]).
pub fn file_icon_attrs(path: &Path, is_dir: bool) -> Option<isize> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let _com = crate::app_index::ComGuard::init().ok()?;
    let target = wide_path(path);
    let attrs = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    let mut info = SHFILEINFOW::default();
    // SAFETY: `info` is a valid out pointer and cbSize matches the struct;
    // the returned HICON is process-owned and destroyed by the caller.
    let written = unsafe {
        SHGetFileInfoW(
            PCWSTR(target.as_ptr()),
            attrs,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
        )
    };
    if written == 0 || info.hIcon.0.is_null() {
        return None;
    }
    Some(info.hIcon.0 as isize)
}

/// Encodes `text` losslessly in the system OEM code page. Returns `None` when
/// any character cannot be represented (caller falls back to UTF-8 + chcp).
pub fn encode_oem_strict(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() {
        return Some(Vec::new());
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let cp = oem_codepage();
    let mut used_default = BOOL(0);
    // SAFETY: `wide` is valid for the duration of both calls; buffers match
    // the size reported by the first call.
    unsafe {
        let needed = WideCharToMultiByte(
            cp,
            WC_NO_BEST_FIT_CHARS,
            &wide,
            None,
            PCSTR::null(),
            Some(&mut used_default),
        );
        if needed <= 0 || used_default.as_bool() {
            return None;
        }
        let mut bytes = vec![0u8; needed as usize];
        let mut used = BOOL(0);
        let written = WideCharToMultiByte(
            cp,
            WC_NO_BEST_FIT_CHARS,
            &wide,
            Some(&mut bytes),
            PCSTR::null(),
            Some(&mut used),
        );
        if written <= 0 || used.as_bool() {
            return None;
        }
        bytes.truncate(written as usize);
        Some(bytes)
    }
}

/// Decodes OEM-code-page bytes back to UTF-16 (used for verification/tests).
pub fn decode_oem(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    let cp = oem_codepage();
    // SAFETY: buffers are matched to the size returned by the first call.
    unsafe {
        let needed = MultiByteToWideChar(
            cp,
            windows::Win32::Globalization::MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
            bytes,
            None,
        );
        if needed <= 0 {
            return None;
        }
        let mut wide = vec![0u16; needed as usize];
        let written = MultiByteToWideChar(
            cp,
            windows::Win32::Globalization::MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
            bytes,
            Some(&mut wide),
        );
        if written <= 0 {
            return None;
        }
        wide.truncate(written as usize);
        Some(String::from_utf16_lossy(&wide))
    }
}

/// Builds the bytes for a temporary `.cmd` script: OEM code page when the
/// whole script is representable, otherwise `@chcp 65001>nul` + UTF-8.
pub fn encode_cmd_script(script: &str) -> (Vec<u8>, bool) {
    let normalized = zr_core::provider::cmd::temp_script_content(script);
    match encode_oem_strict(&normalized) {
        Some(bytes) => (bytes, false),
        None => (
            zr_core::provider::cmd::utf8_fallback_script(script).into_bytes(),
            true,
        ),
    }
}

/// Moves a file or directory to the Recycle Bin (`FOF_ALLOWUNDO`).
pub fn move_to_recycle_bin(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err("cannot recycle an empty path".to_string());
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| format!("current_dir failed: {e}"))?
            .join(path)
    };
    if !absolute.exists() {
        return Err(format!("path does not exist: {}", absolute.display()));
    }
    let mut from: Vec<u16> = absolute.as_os_str().encode_wide().collect();
    from.push(0);
    from.push(0);
    let flags = (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_NOERRORUI.0 | FOF_SILENT.0) as u16;
    let mut op = SHFILEOPSTRUCTW {
        hwnd: HWND::default(),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        pTo: PCWSTR::null(),
        fFlags: flags,
        fAnyOperationsAborted: BOOL(0),
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: PCWSTR::null(),
    };
    // SAFETY: `from` is double-NUL terminated and lives across the call.
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 {
        return Err(format!(
            "SHFileOperationW failed for '{}' (code {code})",
            absolute.display()
        ));
    }
    if op.fAnyOperationsAborted.as_bool() {
        return Err(format!(
            "SHFileOperationW aborted for '{}'",
            absolute.display()
        ));
    }
    Ok(())
}

struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> Result<Self, String> {
        for attempt in 0..5 {
            // SAFETY: opening the clipboard with no owner window.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(ClipboardGuard);
            }
            if attempt < 4 {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        Err("OpenClipboard failed".to_string())
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: closes the clipboard opened by ClipboardGuard::open.
        let _ = unsafe { CloseClipboard() };
    }
}

/// Replaces the clipboard with plain text (`CF_UNICODETEXT`).
pub fn clipboard_write_text(text: &str) -> Result<(), String> {
    let wide_text: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide_text.len() * size_of::<u16>();
    let _guard = ClipboardGuard::open()?;
    // SAFETY: EmptyClipboard is called only while owning the clipboard.
    if let Err(err) = unsafe { EmptyClipboard() } {
        return Err(format!("EmptyClipboard failed: {err}"));
    }
    // SAFETY: allocating movable global memory sized for the UTF-16 text.
    let hglobal = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) }
        .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
    // SAFETY: `hglobal` is a valid allocation; lock returns its pointer.
    let ptr = unsafe { GlobalLock(hglobal) };
    if ptr.is_null() {
        // SAFETY: freeing our allocation after failure to lock.
        let _ = unsafe { GlobalFree(Some(hglobal)) };
        return Err("GlobalLock failed".to_string());
    }
    // SAFETY: buffer is `bytes` long and `ptr` is valid for writes.
    unsafe {
        std::ptr::copy_nonoverlapping(wide_text.as_ptr(), ptr.cast::<u16>(), wide_text.len());
        let _ = GlobalUnlock(hglobal);
    }
    // SAFETY: ownership of the global memory transfers to the clipboard.
    if let Err(err) = unsafe { SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hglobal.0))) }
    {
        // SAFETY: SetClipboardData failed, so we still own the memory.
        let _ = unsafe { GlobalFree(Some(hglobal)) };
        return Err(format!("SetClipboardData failed: {err}"));
    }
    Ok(())
}

/// Extracts text from a bounded UTF-16 clipboard buffer: stops at the first
/// NUL or at the end of the allocation, whichever comes first.
fn utf16_text_units(units: &[u16]) -> String {
    let len = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..len])
}

/// Reads plain text (`CF_UNICODETEXT`) from the clipboard.
pub fn clipboard_read_text() -> Result<String, String> {
    let _guard = ClipboardGuard::open()?;
    // SAFETY: clipboard is open in this thread and CF_UNICODETEXT is queried.
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT.0 as u32) }
        .map_err(|e| format!("clipboard has no text: {e}"))?;
    let hglobal = HGLOBAL(handle.0);
    // SAFETY: handle came from GetClipboardData(CF_UNICODETEXT).
    let ptr = unsafe { GlobalLock(hglobal) };
    if ptr.is_null() {
        return Err("GlobalLock failed".to_string());
    }
    // SAFETY: the clipboard handle is locked and GlobalSize reports its
    // allocation size; scanning is bounded by GlobalSize/2 UTF-16 code units.
    let bytes = unsafe { GlobalSize(hglobal) };
    if bytes < size_of::<u16>() {
        // SAFETY: unlocking the handle we locked above.
        let _ = unsafe { GlobalUnlock(hglobal) };
        return Ok(String::new());
    }
    let max_units = bytes / size_of::<u16>();
    // SAFETY: `max_units` UTF-16 code units are readable at `ptr`.
    let text = unsafe {
        let slice = std::slice::from_raw_parts(ptr.cast::<u16>(), max_units);
        utf16_text_units(slice)
    };
    // SAFETY: unlocking the handle we locked above.
    let _ = unsafe { GlobalUnlock(hglobal) };
    Ok(text)
}

/// Windows implementation of `ShellService` + `ClipboardService`.
#[derive(Debug, Default)]
pub struct WinShell;

impl ShellService for WinShell {
    fn open(&mut self, path: &Path) -> Result<(), String> {
        open_path(path)
    }

    fn open_url(&mut self, url: &str) -> Result<(), String> {
        open_url(url)
    }

    fn reveal(&mut self, path: &Path) -> Result<(), String> {
        reveal_path(path)
    }

    fn run_command(
        &mut self,
        program: &str,
        args: &[String],
        working_dir: &Path,
        show_console: bool,
        temp_script: Option<&Path>,
    ) -> Result<(), String> {
        run_command(program, args, working_dir, show_console, temp_script)
    }

    fn move_to_recycle_bin(&mut self, path: &Path) -> Result<(), String> {
        move_to_recycle_bin(path)
    }

    fn edit(&mut self, file: &Path, editor: &Path) -> Result<(), String> {
        edit_with_editor(file, editor)
    }
}

impl ClipboardService for WinShell {
    fn read_text(&mut self) -> Result<String, String> {
        clipboard_read_text()
    }

    fn write_text(&mut self, text: &str) -> Result<(), String> {
        clipboard_write_text(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m30_open_url_guards_empty_and_embedded_nul_before_any_execute() {
        // Both guards return Err WITHOUT touching ShellExecuteW (zero-desktop
        // discipline; the M24f empty-string dangling-pointer case).
        assert!(open_url("").is_err());
        assert!(open_url("https://exa\0mple.com").is_err());
        let e1 = open_url("").expect_err("empty must fail");
        let e2 = open_url("x\0y").expect_err("NUL must fail");
        assert_eq!(e1, "cannot open an empty url");
        assert_eq!(e2, "url contains a NUL character");
    }

    #[test]
    fn m10f1_reveal_plan_matrix_file_dir_missing_and_chinese_space_dir() {
        // Existing file -> select in parent. current_exe is guaranteed to
        // exist on every run and is a FILE path, so the assertion holds on
        // any machine without touching Explorer.
        let exe = std::env::current_exe().expect("test binary path");
        assert_eq!(reveal_plan(&exe), RevealPlan::SelectInParent);
        // Existing directory (drive root, always present on Windows)
        // -> open the folder itself.
        assert_eq!(reveal_plan(Path::new(r"C:\")), RevealPlan::OpenFolder);
        // Missing path on an absent drive -> single open_path fallback only.
        assert_eq!(
            reveal_plan(Path::new(r"Z:\missing\gone.txt")),
            RevealPlan::FallbackOpen
        );
        // Chinese + space directory: created -> OpenFolder; deleted ->
        // FallbackOpen (the same path flips purely on existence, which is
        // exactly the reveal transport contract).
        let dir = std::env::temp_dir().join("zl-m10f1-文档 空格 A");
        std::fs::create_dir_all(&dir).expect("temp dir with Chinese and spaces");
        assert_eq!(reveal_plan(&dir), RevealPlan::OpenFolder);
        std::fs::remove_dir_all(&dir).expect("cleanup");
        assert_eq!(reveal_plan(&dir), RevealPlan::FallbackOpen);
        // The empty-path guard precedes the plan branch entirely.
        assert!(reveal_path(Path::new("")).is_err());
    }

    #[test]
    fn m11h1_relative_child_offset_excludes_parent_terminator() {
        // Layout: parent absolute = [ids][NULL WORD] so ILGetSize(parent) is
        // ids+2, while the child absolute buffer continues [child][NULL]
        // DIRECTLY after ids — the relative tail starts at ids, i.e.
        // size-2. M10 passed the raw size (H1 regression).
        assert_eq!(relative_child_offset(12), 12 - PIDL_TERMINATOR_BYTES);
        assert_eq!(relative_child_offset(4), 2);
        // Degenerate inputs saturate instead of underflowing.
        assert_eq!(relative_child_offset(1), 0);
        assert_eq!(relative_child_offset(0), 0);
    }

    #[test]
    fn m10f1_reveal_chain_has_no_process_spawn_symbols() {
        // Grep-in-source self-proof: the reveal transport must not reference
        // the deleted spawn helpers any more (run_command still uses
        // CreateProcessW for USER commands — a different chain that
        // intentionally keeps its console behaviour).
        let src = crate::src_norm(include_str!("shell.rs"));
        let chain_start = src.find("pub fn reveal_plan").expect("reveal_plan");
        let chain_end = src
            .find("/// Runs a command via `CreateProcessW`")
            .expect("run_command docs");
        let reveal_chain = &src[chain_start..chain_end];
        for forbidden in ["CreateProcessW", "spawn_hidden", "explorer.exe", "cmd"] {
            assert!(
                !reveal_chain.contains(forbidden),
                "reveal chain must not contain {forbidden}"
            );
        }
        let production = &src[..src.find("#[cfg(test)]").expect("test module marker")];
        for gone in [
            "spawn_hidden",
            "explorer_select_line",
            "explorer_dir_line",
            "reveal_select_params",
        ] {
            assert!(!production.contains(gone), "{gone} must be deleted");
        }
    }

    #[test]
    fn reveal_path_rejects_empty() {
        assert!(reveal_path(Path::new("")).is_err());
    }

    #[test]
    fn quotes_program_with_spaces_only() {
        assert_eq!(quote_program("cmd.exe"), "cmd.exe");
        assert_eq!(
            quote_program(r"C:\Program Files\ZeroLaunch\zerolaunch.exe"),
            r#""C:\Program Files\ZeroLaunch\zerolaunch.exe""#
        );
        assert_eq!(
            quote_program(r#""C:\Program Files\x.exe""#),
            r#""C:\Program Files\x.exe""#
        );
        assert_eq!(
            quote_program(r#"D:\Programs\Rust\bin\cmd.exe"#),
            r#"D:\Programs\Rust\bin\cmd.exe"#
        );
    }

    #[test]
    fn joins_command_line_with_preformatted_args() {
        let args = vec!["/c".to_string(), "echo a && echo b".to_string()];
        assert_eq!(
            build_command_line("cmd.exe", &args),
            "cmd.exe /c echo a && echo b"
        );
        let args = vec![
            "/c".to_string(),
            r#"""C:\Temp\ZeroLaunch\cmd-1-1.cmd"""#.to_string(),
        ];
        assert_eq!(
            build_command_line("cmd.exe", &args),
            r#"cmd.exe /c ""C:\Temp\ZeroLaunch\cmd-1-1.cmd"""#
        );
        assert_eq!(build_command_line("notepad.exe", &[]), "notepad.exe");
    }

    #[test]
    fn creation_flags_switch_between_console_modes() {
        assert_eq!(creation_flags(true), CREATE_NEW_CONSOLE.0);
        assert_eq!(creation_flags(false), CREATE_NO_WINDOW.0);
        assert_ne!(creation_flags(true), creation_flags(false));
    }

    #[test]
    fn oem_encoding_round_trips_and_falls_back_for_unrepresentable() {
        assert_eq!(
            encode_oem_strict("echo a\r\n").as_deref(),
            Some(&b"echo a\r\n"[..])
        );
        let text = "echo 中文测试\r\n";
        let bytes = encode_oem_strict(text).expect("Chinese text representable on zh-CN OEM");
        assert_eq!(decode_oem(&bytes).as_deref(), Some(text));
        if oem_codepage() == 936 {
            assert_eq!(&bytes[5..7], &[0xD6, 0xD0]);
        }
        // A code point unrepresentable in any single-byte/OEM page exercises
        // the fallback path (emoji are not in CP936).
        let fallback = encode_cmd_script("echo \u{1F600}");
        assert!(fallback.1);
        assert!(fallback.0.starts_with(b"@chcp 65001>nul\r\n"));
        let normal = encode_cmd_script("echo 中文");
        assert!(!normal.1);
    }

    #[test]
    fn clipboard_utf16_scan_stops_at_nul_or_allocation_end() {
        assert_eq!(utf16_text_units(&[]), "");
        assert_eq!(utf16_text_units(&[0x41, 0x42]), "AB");
        assert_eq!(utf16_text_units(&[0x41, 0x42, 0, 0x43]), "AB");
        assert_eq!(utf16_text_units(&[0, 0x41]), "");
        assert_eq!(utf16_text_units(&[0x4E2D, 0x6587, 0]), "中文");
    }

    #[test]
    fn m12g5_editor_command_line_quotes_paths_with_spaces() {
        // Matrix: plain, spaced editor, spaced file, both spaced.
        assert_eq!(
            editor_command_line(Path::new(r"C:\tmp\a.txt"), Path::new(r"C:\e.exe")),
            r"C:\e.exe C:\tmp\a.txt"
        );
        assert_eq!(
            editor_command_line(
                Path::new(r"C:\tmp\my note.txt"),
                Path::new(r"C:\Program Files\code.exe")
            ),
            r#""C:\Program Files\code.exe" "C:\tmp\my note.txt""#
        );
        // Already-quoted inputs are not double-quoted (quote_program contract).
        assert_eq!(
            editor_command_line(Path::new(r"C:\tmp\a.txt"), Path::new("\"C:\\e.exe\"")),
            r#""C:\e.exe" C:\tmp\a.txt"#
        );
        // Chinese + spaces path stays quoted verbatim.
        assert_eq!(
            editor_command_line(Path::new(r"D:\文档 笔记\a.txt"), Path::new(r"C:\e.exe")),
            r#"C:\e.exe "D:\文档 笔记\a.txt""#
        );
    }

    #[test]
    fn m12g5_edit_rejects_empty_and_missing_editor_before_spawn() {
        // Empty paths never reach CreateProcessW.
        assert!(edit_with_editor(Path::new(""), Path::new("")).is_err());
        assert!(edit_with_editor(Path::new(r"C:\a.txt"), Path::new("")).is_err());
        // A missing editor is rejected up front (no child, no console flash).
        let err = edit_with_editor(
            Path::new(r"C:\Windows\notepad.exe"),
            Path::new(r"Z:\no\such\editor.exe"),
        )
        .expect_err("missing editor must fail");
        assert!(err.contains("editor not found"), "unexpected: {err}");
    }

    #[test]
    fn m12g3_file_icon_returns_destroyable_handle_for_existing_files() {
        // Serialized with the other SHGetFileInfo probes (icons.rs lock).
        let _serial = crate::icons::tests::ICON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // current_exe (test binary) always exists; notepad is present on every
        // Windows edition since long before this project targets.
        let exe = std::env::current_exe().expect("test exe path");
        let icon = file_icon(&exe).expect("icon for current_exe");
        assert_ne!(icon, 0);
        destroy_icon(icon);
        let notepad = file_icon(Path::new(r"C:\Windows\System32\notepad.exe"));
        if let Some(icon) = notepad {
            destroy_icon(icon);
        }
        // Empty path is refused without touching the shell.
        assert!(file_icon(Path::new("")).is_none());
        // destroy_icon(0) is a no-op (double-release impossible).
        destroy_icon(0);
    }

    #[test]
    fn m13i2_file_icon_attrs_resolves_without_disk_contact() {
        // Same serialization lock as the other SHGetFileInfo probes.
        let _serial = crate::icons::tests::ICON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Synthetic extension names: nothing on disk is consulted with
        // SHGFI_USEFILEATTRIBUTES, so these resolve even though the files
        // cannot exist (drive Z: is unmapped on the reference machine).
        let txt = file_icon_attrs(Path::new(r"Z:\nope.txt"), false);
        let icon = txt.expect("association icon for .txt without disk access");
        assert_ne!(icon, 0);
        destroy_icon(icon);
        let dir = file_icon_attrs(Path::new(r"Z:\nope"), true);
        let icon = dir.expect("generic folder glyph without disk access");
        assert_ne!(icon, 0);
        destroy_icon(icon);
        // Empty name is refused before any shell call.
        assert!(file_icon_attrs(Path::new(""), false).is_none());
    }
}
