<div align="center">

<img src="assets/icons/fastcsv-512.png" width="96" height="96" alt="Fast CSV logo" />

# Fast CSV

**A lightweight, native CSV editor built for speed.**

[![Latest Release](https://img.shields.io/github/v/release/mochi-cut/fastcsv?sort=semver)](https://github.com/mochi-cut/fastcsv/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/mochi-cut/fastcsv/ci.yml?branch=main&label=CI)](https://github.com/mochi-cut/fastcsv/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](Cargo.toml)
[![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-lightgrey)](#download--install)

**English** | [日本語](README.ja.md)

[Download](#download--install) · [Why Fast CSV?](#why-fast-csv) · [CLI](#cli-usage) · [Features](#features) · [Shortcuts](#keyboard-shortcuts) · [Configuration](#configuration) · [Architecture](docs/ARCHITECTURE.md)

<img src="assets/screenshots/screenshot-en.png" alt="Fast CSV in the light theme (left) and the dark theme (right)" />

</div>

---

## Why Fast CSV?

| | |
| --- | --- |
| **Instant on Huge Files** | Keeps the original file as an immutable byte buffer with an edit overlay and incremental background row indexing (1M rows / 88 MB indexed in ~1.5 s). A custom 2D-virtualized GPUI grid paints only visible cells smoothly. |
| **Lossless Minimal-Diff Saves** | Unmodified rows and fields are copied straight from the original raw bytes—preserving quoting style, delimiters, line endings (`LF`/`CRLF`), and encodings (`UTF-8`, `UTF-8 BOM`, `Shift_JIS`) for clean Git diffs. |
| **Spreadsheet-Native UX** | Excel & Google Sheets keyboard shortcuts, full Japanese IME input, drag-to-reorder rows and columns, multi-tab workspace, Excel-compatible TSV clipboard, live selection stats, and undo history preserved across saves. |
| **Editor & Git Friendly** | Files under 128 MB load into RAM so VS Code and Git never hit file locks on Windows. Clean tabs auto-reload on external disk changes; modified tabs show a non-destructive reload banner. |

---

## Download & Install

Grab the latest prebuilt release from [**GitHub Releases**](https://github.com/mochi-cut/fastcsv/releases/latest) (`x86_64` and `aarch64` / ARM64 builds for both Windows and Linux):

| Platform | Format | Arch | Download & Install |
| --- | --- | --- | --- |
| **Windows** | **Installer** (`.exe`) | `x86_64` / `aarch64` | Download `fastcsv-*-<arch>-windows-setup.exe` from [Releases](https://github.com/mochi-cut/fastcsv/releases/latest). Per-user install (no admin needed), optional `PATH` setup, Start Menu shortcut, and `.csv`/`.tsv`/`.tab` **Open with** registration. |
| **Linux** (Debian / Ubuntu) | **`.deb`** | `x86_64` / `aarch64` | `sudo apt install ./fastcsv-*-<arch>-linux.deb` |
| **Linux** (Fedora / RHEL) | **`.rpm`** | `x86_64` / `aarch64` | `sudo dnf install ./fastcsv-*-<arch>-linux.rpm` |
| **Linux** (Universal) | **`AppImage`** | `x86_64` / `aarch64` | `chmod +x fastcsv-*-<arch>.AppImage && ./fastcsv-*-<arch>.AppImage` |

Every release includes `SHA256SUMS.txt` so you can verify downloads with `sha256sum -c SHA256SUMS.txt` (Linux) or `Get-FileHash` (Windows).

<details>
<summary><strong>Build from source</strong> (Rust stable, edition 2024)</summary>

On Linux, install the native build dependencies first:

```sh
# Debian / Ubuntu
sudo apt-get install -y pkg-config build-essential \
  libfontconfig1-dev libfreetype-dev libxcb1-dev \
  libxkbcommon-dev libxkbcommon-x11-dev

# Fedora
sudo dnf install -y pkg-config gcc gcc-c++ \
  fontconfig-devel freetype-devel libxcb-devel \
  libxkbcommon-devel libxkbcommon-x11-dev
```

Then build and test (first build takes ~5–6 minutes to compile GPUI):

```sh
cargo build --release -p fastcsv      # target/release/fastcsv[.exe]
cargo test --workspace                # run core + app + CLI tests
```

</details>

---

## CLI Usage

Launch `fastcsv` with zero, one, or any number of CSV/TSV files (each opens in its own tab):

```sh
fastcsv                               # open empty window (Ctrl+O or drag & drop files)
fastcsv data.csv                      # open a single file in a new window
fastcsv sales.csv items.tsv log.tab   # open multiple files in tabs
fastcsv --reuse-window data.csv       # open as a tab in an existing window if running
fastcsv ./-leading-dash.csv           # a filename starting with '-' needs a path prefix
fastcsv --help                        # show CLI usage (or -h)
fastcsv --version                     # print version (or -v)
```

---

## Features

- **Automatic Dialect & Encoding Detection**: Detects delimiter (`,`, `\t`, `;`, `|`), quoting, header row, line ending (`LF` / `CRLF`), and encoding (`UTF-8`, `UTF-8 BOM`, `Shift_JIS`).
- **Focused Grid Editing**:
  - Real file line numbers (header = line 1), matching external compiler/tool `file:line` diagnostics.
  - Cell preview bar that works like a spreadsheet formula bar: expand it to read the full text, or click it to edit the active cell there, including multi-line values. Long text overflows into empty adjacent cells just like Excel.
  - Drag row numbers or column headers to reorder rows/columns; double-click column headers to rename or column borders to auto-fit.
  - Unsaved cells are tinted cleanly so changes stand out; undo/redo continues working even after saving.
  - Native OS Open / Save As dialogs with CSV/TSV (`.csv`, `.tsv`, `.tab`) extension filters and All Files fallback.
- **Fast Background Search & Replace**: Case-sensitive, whole-cell, and regular-expression search across large files with live highlighting, single replace, transactional Replace All (single undo), and Go to Line (`12` or `12:3`).
- **Customizable View & Themes**:
  - Grid-only zoom (`50%`–`300%`) anchored to cursor or active cell, with one-click reset in the status bar.
  - Automatic OS Light / Dark theme sync with a cool slate-charcoal + mint dark theme (`crates/fastcsv-app/themes/dark.json`).
  - Built-in **English** and **Japanese** UI following your OS language (switchable anytime under **View → Language**).
  - Native Windows and Linux (X11 + Wayland, including GNOME CSD) support.

---

## Keyboard Shortcuts

### Essential Shortcuts

| Action | Shortcut |
| --- | --- |
| Open / Save / Save As | `Ctrl+O` / `Ctrl+S` / `Ctrl+Shift+S` |
| Close Tab / Switch Tabs | `Ctrl+W` / `Ctrl+Tab`, `Ctrl+Shift+Tab` |
| Edit Cell / Cancel | `F2` (or start typing / double-click) / `Esc` |
| Commit & Move | `Enter` (down) / `Shift+Enter` (up) / `Tab` (right) / `Shift+Tab` (left) |
| Undo / Redo | `Ctrl+Z` / `Ctrl+Y`, `Ctrl+Shift+Z` |
| Copy / Cut / Paste (Excel TSV) | `Ctrl+C` / `Ctrl+X` / `Ctrl+V` |
| Find / Replace / Next / Prev | `Ctrl+F` / `Ctrl+H` / `F3` / `Shift+F3` |
| Go to Line (`12` or `12:3`) | `Ctrl+G` |
| Insert / Delete Row or Column | `Ctrl+Alt+=` / `Ctrl+Alt+-` |
| Move Rows / Move Columns | `Alt+Up` / `Alt+Down`, `Alt+Left` / `Alt+Right` |
| Zoom In / Out / Reset | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` (or `Ctrl+Scroll`) |
| Toggle Header Row | `Ctrl+Shift+H` |

<details>
<summary><strong>Full keyboard shortcut reference</strong> (Excel & Google Sheets conventions)</summary>

| Action | Shortcut |
| --- | --- |
| Move / Extend Selection | `Arrow` / `Shift+Arrow` |
| Jump to Edge / Select to Edge | `Ctrl+Arrow` / `Ctrl+Shift+Arrow` |
| Row Start / Document Start / End | `Home` / `Ctrl+Home` / `Ctrl+End` |
| Page Up / Page Down | `PageUp` / `PageDown` (with `Shift` to select) |
| Select All / Select Rows / Select Columns | `Ctrl+A` / `Shift+Space` / `Ctrl+Space` |
| Clear Cell Contents | `Delete` |
| Clear & Start Editing | `Backspace` |
| Insert Row Below / Above | `Ctrl+Enter` / `Ctrl+Shift+Enter` |
| Delete Rows | `Ctrl+Shift+K` |
| Rename Column | Double-click column header |
| Resize / Auto-fit Column | Drag / double-click column border |
| Toggle Full Cell Preview | `Ctrl+Shift+U` |
| Edit in Cell Preview Bar / Line Break There | Click the bar (`F2` on a multi-line cell) / `Alt+Enter` |
| Search Options (Case / Whole Cell / Regex) | `Alt+C` / `Alt+W` / `Alt+R` |
| Replace Next / Replace All | `Enter` / `Ctrl+Alt+Enter` (in Replace bar) |

</details>

---

## Configuration

User preferences (theme, language, zoom) are stored automatically as JSON:

- **Windows**: `%APPDATA%\fastcsv\settings.json`
- **Linux**: `~/.config/fastcsv/settings.json`
- **Custom override**: Set `FASTCSV_CONFIG_DIR` to point to an alternate folder.

Dark-theme color overrides live in `crates/fastcsv-app/themes/dark.json` and UI strings live in `crates/fastcsv-app/locales/app.yml` (verified for completeness by `cargo test`).

---

## Architecture & Project Layout

| Path | Description |
| --- | --- |
| `crates/fastcsv-core` | UI-independent CSV engine: immutable source / mmap, incremental row index, dialect sniffer, edit overlay, transactional undo/redo, regex search, and minimal-diff writer |
| `crates/fastcsv-app` | GPUI desktop application (`gpui-kit`): CLI, workspace, custom menu bar, 2D virtualized grid, search/replace bar, native file dialogs, themes & i18n |
| `packaging/` | Windows Inno Setup installer (`fastcsv.iss`) and Linux Desktop / AppStream / AppImage assets |
| `docs/ARCHITECTURE.md` | Detailed architecture notes and roadmap |
| `GDD.md` | Spreadsheet & CSV editor interaction research |

### Known Limitations

- Multi-line cells are edited in the cell preview bar rather than in the grid, where they show collapsed on one line with `↵`.
- Line numbers count CSV records rather than embedded newlines inside quoted cells.
- Sorting, filtering, and Command Palette are planned for future releases.

---

## License

Dual-licensed under **MIT** or **Apache-2.0**, at your option.
