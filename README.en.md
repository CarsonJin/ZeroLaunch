> git `e8269b8` · 2026-12-31 · v0.1.2 · ZeroLaunch — A lightweight quick launcher for Windows

[中文](README.md) | English — A lightweight, single-file quick launcher for Windows: native Win32 shell, no WebView.

# ZeroLaunch

Press a global hotkey to summon a centered search box: launch apps, open files, run commands, and evaluate math expressions from a single input field.
Single-file executable (~1.3 MB), no installation, no background service, no WebView.

## Why ZeroLaunch

- **Single file ≈1.3 MB**: download and run; copy it anywhere to migrate. All dependencies are statically linked — no VC runtime required.
- **Low memory footprint**: steady-state hidden working set is on the order of 2 MB; the project enforces WorkingSet ≤20 MB as a hard gate measured on every release.
- **Native shell**: pure Win32 + GDI owner-drawn list + native EDIT control (zero-cost IME support); no GUI framework.
- **Unified search**: Start Menu applications, path opening, command scripts, arithmetic expressions, URL/e-mail direct opening, and (optional) Everything file index.
- **Chinese-friendly**: full-pinyin and pinyin-initial matching for app names and Chinese file names (e.g. `jsq` → Calculator), built-in bilingual Chinese/English UI (follows system locale or manual switch).
- **Instant changes**: customizable global hotkey (with interactive recorder); appearance and search settings take effect immediately without restart.

## Quick Start

### Run directly

Download `zerolaunch.exe` from Releases and double-click to run. Press the default hotkey **Alt+E** to toggle the search box.
Configuration and pinned items live in `%APPDATA%\ZeroLaunch\` (a default `config.toml` is generated on first run).

### Build from source

Requires Windows 10/11 and a Rust toolchain (`rust-toolchain.toml` pins the stable channel):

```powershell
cargo build --release --locked
# Output: target\release\zerolaunch.exe (scripts\build-release.ps1 copies it to dist\)
```

## Basic Usage

Input is routed automatically (highest priority first):

| Input | Behavior |
| --- | --- |
| Starts with `>` | Command mode: runs a script via `cmd.exe /c …` (`>` alone shows usage hints) |
| Existing path (`~`, `%VAR%`, and paired quotes supported) | Opens the file/directory directly |
| Arithmetic expression (e.g. `2+3*sin(pi/4)`) | Evaluates and shows the result instantly |
| URL / e-mail (strict forms, see below) | A top row like "Open … in browser" / "Send email to …"; Enter goes straight there |
| Anything else | Search: applications (pinyin/fuzzy) + files (requires Everything running) |

Recognized URL/e-mail forms: starting with `http://` or `https://`; starting with `mailto:` or a standard
e-mail address; a full four-part IPv4 (optional port/path, e.g. `127.0.0.1`, `192.168.1.1:8080/x`); bare
domains with common suffixes. Not recognized (falls back to search): dotted numbers that are not four
octets (`1.2.3`, `10.0`), dotted words outside the suffix whitelist (`readme.txt`), and `ftp://`.
Full rules and the TLD list: [docs/usage.md](docs/usage.md).

Common keys in the search box:

| Key | Action |
| --- | --- |
| `Enter` | Open / launch the selected result |
| `↑` / `↓`, `Tab` / `Shift+Tab` | Move selection up/down (wraps around) |
| `PgUp` / `PgDn`, mouse wheel | Page through / scroll results |
| `Alt+Enter` | Insert a newline in command mode to build multi-line scripts |
| `Esc` | Hide the window (process stays running in the tray) |

Other entry points:

- **Right-click a result row**: copy name/path, open containing folder, pin, delete (files only; moves to Recycle Bin after confirmation), etc.
- **Tray icon**: Show, Open settings, About, Exit.
- **Settings window**: Appearance (theme/font size/scale), Language, Hotkey (click "Record" and press the new key combination), Command-line section, Everything toggle, etc. Changes are written back to the config and applied immediately.
- **Config file**: `%APPDATA%\ZeroLaunch\config.toml`. See [docs/usage.md](docs/usage.md) for the full key table and defaults; changes are hot-reloaded within about 1 second after saving.

## Project Structure

```
crates/
  zr-core/   Cross-platform core: routing, search/ranking, pinyin, config model, theme, i18n (zero Windows API)
  zr-win/    Windows shell: window / owner-drawn list / tray / hotkey / Everything IPC / icon cache
  zr-app/    Assembly layer: CLI entry, logging, single instance, wires core + win into the executable
assets/      Application icon resources
docs/        Usage and development docs
scripts/     Build / audit / gate scripts
```

## Known Limitations

- Only discovers applications from Start Menu shortcuts (`.lnk`); **UWP / Microsoft Store apps are not included** (planned).
- File search depends on a running local [Everything](https://www.voidtools.com/) instance (other features are unaffected when it is stopped or not installed).
- Main window geometry is computed once at startup; window position/size is not remembered and RTL layouts are not supported.
- No plugin system.
- The UI layer is Win32-specific (`zr-core` stays 100% cross-platform, so the shell can be replaced in the future).

## License & Boundaries

- This project is open source under the **MIT** License (see [LICENSE](LICENSE)).
- Third-party dependency notices are in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) (all dependencies are MIT-compatible; the only item to note is `nucleo-matcher`, MPL-2.0, used unmodified).
- Interaction style is inspired by [Wox](https://github.com/Wox-launcher/Wox), but Wox is licensed under GPL-3.0 — **this project contains zero code and zero assets ported from Wox**; the reference is limited to product concept.
