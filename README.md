<div align="center">

<img src="assets/icons/fastcsv-512.png" width="96" height="96" alt="Fast CSV logo" />

# Fast CSV

**A lightweight, native CSV editor built in Rust for speed.**

[![Latest Release](https://img.shields.io/github/v/release/mochi-cut/fastcsv?sort=semver)](https://github.com/mochi-cut/fastcsv/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/mochi-cut/fastcsv/ci.yml?branch=main&label=CI)](https://github.com/mochi-cut/fastcsv/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)
[![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-lightgrey)](#download--install)

**English** | [日本語](README.ja.md)

[Download](#download--install) · [Why Fast CSV?](#why-fast-csv) · [CLI](#cli-usage) · [Features](#features) · [Performance](#performance--design) · [Configuration](#configuration)

<img src="assets/screenshots/screenshot-en.png" alt="Fast CSV in light theme (left) and dark theme (right)" />

</div>

---

## Why Fast CSV?

| | |
| --- | --- |
| **Instant on Huge Files** | Opens million-row CSVs (~88 MB) without waiting, letting you scroll and edit smoothly right away. |
| **Lossless Minimal-Diff Saves** | Rewrites only what you changed—preserving quoting style, delimiters, line endings (`LF` / `CRLF`), and encodings (`UTF-8` / `UTF-8 BOM` / `Shift_JIS`) so Git diffs stay minimal. |
| **Spreadsheet-Native Feel** | Familiar Excel & Google Sheets shortcuts, full Japanese IME input, drag-to-reorder rows and columns, multi-tab workspace, Excel-compatible TSV copy/paste, and undo history preserved across saves. |
| **Lightweight & Tool-Friendly** | A ~16 MB native app with fast startup. Files under 128 MB load into RAM so Windows never locks them against VS Code or Git. External disk changes auto-reload clean tabs and show a non-destructive reload banner on modified ones. |

---

## Download & Install

### Windows

Install via the setup wizard—no admin rights required, with optional `PATH` registration and setting Fast CSV as the default application for `.csv`, `.tsv`, and `.tab` files.

- [x86_64 Installer (`fastcsv-x86_64-windows-setup.exe`)](https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-x86_64-windows-setup.exe)
- [aarch64 (ARM64) Installer (`fastcsv-aarch64-windows-setup.exe`)](https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-aarch64-windows-setup.exe)

### Linux (Debian / Ubuntu)

```sh
curl -fLO "https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-$(uname -m)-linux.deb" && \
  sudo apt install "./fastcsv-$(uname -m)-linux.deb"
```

### Linux (Fedora / RHEL)

```sh
curl -fLO "https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-$(uname -m)-linux.rpm" && \
  sudo dnf install "./fastcsv-$(uname -m)-linux.rpm"
```

### Linux (AppImage)

```sh
curl -fLO "https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-$(uname -m).AppImage" && \
  chmod +x "fastcsv-$(uname -m).AppImage" && \
  "./fastcsv-$(uname -m).AppImage"
```

`SHA256SUMS.txt` is also published on [GitHub Releases](https://github.com/mochi-cut/fastcsv/releases/latest) so you can verify downloads with `sha256sum -c SHA256SUMS.txt` (Linux) or `Get-FileHash` (Windows).

<details>
<summary><strong>Build from source</strong> (Rust stable / edition 2024)</summary>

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

Then build and test:

```sh
cargo build --release -p fastcsv      # target/release/fastcsv[.exe]
cargo test --workspace                # run core + app + CLI tests
```

</details>

---

## CLI Usage

Launch `fastcsv` from the terminal. Passing multiple files opens each in its own tab:

```sh
fastcsv                               # open an empty window
fastcsv data.csv                      # open a file in a new window
fastcsv sales.csv items.tsv log.tab   # open multiple files in tabs
fastcsv --reuse-window data.csv       # open as a tab in an existing window if running
fastcsv ./-leading-dash.csv           # prefix filenames starting with '-' with a path
fastcsv --help                        # show help (or -h)
fastcsv --version                     # print version (or -v)
```

---

## Features

- **Automatic Dialect & Encoding Detection**: Detects delimiter (`,`, `\t`, `;`, `|`), quoting, header row, line ending (`LF` / `CRLF`), and encoding (`UTF-8`, `UTF-8 BOM`, `Shift_JIS`).
- **Grid Editing**: Direct cell editing, formula-style cell preview bar for reading full text and editing multi-line values, insert/delete/drag-to-reorder rows and columns, column renaming and auto-fit widths, and undo/redo preserved across saves.
- **Search, Replace & Navigation**: Case-sensitive, whole-cell, and regular-expression search; single or transactional Replace All; and Go to Cell / Line (`B2`, `12`, or `12:3`).
- **Selection Statistics**: Shows count, sum, average, min, and max of selected numeric cells in the status bar.
- **View & Platform Support**: Grid zoom (`50%`–`300%`), OS light/dark theme sync, built-in English and Japanese UI (switchable under **View → Language**), and native Windows and Linux (X11 / Wayland) support.

<details>
<summary><strong>Keyboard Shortcuts</strong> (Excel & Google Sheets conventions)</summary>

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
| Go to Cell / Line (`B2`, `12`, `12:3`) | `Ctrl+G` |
| Insert / Delete Row or Column | `Ctrl+Alt+=` / `Ctrl+Alt+-` |
| Move Rows / Move Columns | `Alt+Up` / `Alt+Down`, `Alt+Left` / `Alt+Right` |
| Zoom In / Out / Reset | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` (or `Ctrl+Scroll`) |
| Toggle Header Row | `Ctrl+Shift+H` |

### Navigation, Editing & Search Details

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
| Expand / Collapse Cell Preview Bar | `Ctrl+Shift+U` |
| Edit in Cell Preview Bar / Line Break | Click the bar (`F2` on a multi-line cell) / `Alt+Enter` |
| Search Options (Case / Whole Cell / Regex) | `Alt+C` / `Alt+W` / `Alt+R` |
| Replace / Replace All | `Enter` / `Ctrl+Alt+Enter` (in Replace bar) |

</details>

---

## Performance & Design

Built natively with Rust and GPUI so large files open quickly and stay light on memory.

- File loading and row indexing run in the background, so you can start viewing and editing large files without waiting for indexing to finish.
- Files under 128 MB load into RAM, while files 128 MB and larger are memory-mapped. Memory usage does not grow linearly with file size—overhead is primarily the row index (8 bytes per row).

### Typical Memory Usage

| State | Memory (Reference) |
| --- | --- |
| Startup (no file) | ~17 MB |
| 1,000-row CSV | ~20 MB |
| 1M-row CSV (~88 MB) | ~117 MB |
| 10M-row CSV (~850 MB) | ~96 MB |

<sub>Reference measurements from a Windows 11 release build (Private Working Set). Actual usage varies by system and file structure.</sub>

---

## Configuration

User preferences (theme, language, zoom) are saved automatically as JSON:

- **Windows**: `%APPDATA%\fastcsv\settings.json`
- **Linux**: `~/.config/fastcsv/settings.json`
- **Custom location**: Set `FASTCSV_CONFIG_DIR` to use an alternate directory

---

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
