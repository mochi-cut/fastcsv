# fastcav

<div align="center">

<img src="assets/iconname.svg" width="360" alt="fastcsv" />

---
<br>

[![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-green)](#download)

**English** | [日本語](README.ja.md)

</div>

## Features

A lightweight CSV editor built in Rust.
It loads CSV files quickly and supports search, replace, drag-and-drop, multi-tab editing, and large files.

Smaller files open without locking, and memory usage stays low even when viewing huge files—opening a 10-million-row CSV takes around 100 MB of RAM (~20 MB at idle), keeping editing smooth.

<img src="assets/screenshots/screenshot-en.png" alt="fastcsv in light theme (left) and dark theme (right)" />

---

## Download

### Windows

Download and run the installer from the links below.

- [Windows x64 Installer](https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-x64-windows-setup.exe)
- [Windows ARM64 Installer](https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-arm64-windows-setup.exe)

### Linux (Debian / Ubuntu)

Run the following command in your terminal:

```sh
curl -fLO "https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-$(uname -m)-linux.deb" && \
  sudo apt install "./fastcsv-$(uname -m)-linux.deb"
```

### Linux (Fedora / RHEL)

Run the following command in your terminal:

```sh
curl -fLO "https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-$(uname -m)-linux.rpm" && \
  sudo dnf install "./fastcsv-$(uname -m)-linux.rpm"
```

### Linux (AppImage)

Run the following command in your terminal:

```sh
curl -fLO "https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-$(uname -m).AppImage" && \
  chmod +x "fastcsv-$(uname -m).AppImage" && \
  "./fastcsv-$(uname -m).AppImage"
```

You can also build this repository from source (requires the Rust toolchain).

---

## CLI Usage

Launch `fastcsv` from the command line. Pass CSV files as arguments to open them—multiple files open in tabs.

```sh
fastcsv                               # open an empty window
fastcsv data.csv                      # open a file in a new window
fastcsv sales.csv items.csv log.tsv   # open multiple files in tabs
fastcsv --reuse-window data.csv       # open as a tab in an existing window if running
fastcsv --help                        # show help (or -h)
fastcsv --version                     # print version (or -v)
```

---

## Configuration

Settings such as theme, language, and zoom level are saved in:

- **Windows**: `%APPDATA%\fastcsv\settings.json`
- **Linux**: `~/.config/fastcsv/settings.json`

To change where settings are stored, set the `FASTCSV_CONFIG_DIR` environment variable to your preferred directory.

---

<details>
<summary><strong>Keyboard Shortcuts</strong></summary>

Not all shortcuts are viewable inside the app yet, so they are listed here.

### File & Tabs

| Action | Shortcut |
| --- | --- |
| New file | `Ctrl+N` |
| New window | `Ctrl+Shift+N` |
| Open file | `Ctrl+O` |
| Save | `Ctrl+S` |
| Save As | `Ctrl+Shift+S` |
| Close tab | `Ctrl+W` |
| Close all tabs | `Ctrl+Shift+W` |
| Copy full path of active tab | `Alt+Shift+C` |
| Exit | `Ctrl+Q` |
| Next tab | `Ctrl+Tab` |
| Previous tab | `Ctrl+Shift+Tab` |

### Navigation & Selection

| Action | Shortcut |
| --- | --- |
| Move cell | `Arrow` |
| Move down / up | `Enter` / `Shift+Enter` |
| Move right / left | `Tab` / `Shift+Tab` |
| Extend selection | `Shift+Arrow` |
| Select a range with the mouse | `Shift+Click` |
| Add or remove a cell, row, or column | `Ctrl+Click` |
| Jump to data edge | `Ctrl+Arrow` |
| Select to data edge | `Ctrl+Shift+Arrow` |
| Move to row start | `Home` |
| Move to start | `Ctrl+Home` |
| Move to end | `Ctrl+End` |
| Page up / down | `PageUp` / `PageDown` |
| Select page up / down | `Shift+PageUp` / `Shift+PageDown` |
| Go to cell / line | `Ctrl+G` |
| Select all | `Ctrl+A` |
| Select rows | `Shift+Space` |
| Select columns | `Ctrl+Space` |

### Cell Editing & Clipboard

| Action | Shortcut |
| --- | --- |
| Start editing cell | `F2` (or start typing) |
| Commit and move down / up | `Enter` / `Shift+Enter` |
| Commit and move right / left | `Tab` / `Shift+Tab` |
| Cancel editing | `Esc` |
| Insert line break | `Alt+Enter` |
| Edit cell in the cell preview bar | `Shift+F2` |
| Insert line break (in cell preview bar) | `Shift+Enter` / `Alt+Enter` |
| Commit and return to the grid (in cell preview bar) | `Enter` / `Esc` |
| Clear cell contents | `Delete` |
| Clear and start editing | `Backspace` |
| Undo | `Ctrl+Z` |
| Redo | `Ctrl+Y` / `Ctrl+Shift+Z` |
| Copy | `Ctrl+C` |
| Cut | `Ctrl+X` |
| Paste | `Ctrl+V` |

### Rows & Columns

| Action | Shortcut |
| --- | --- |
| Insert row below | `Ctrl+Enter` |
| Insert row above | `Ctrl+Shift+Enter` |
| Delete rows | `Ctrl+Shift+K` |
| Insert column right | `Ctrl+Alt+Enter` |
| Insert column left | `Ctrl+Alt+Shift+Enter` |
| Delete columns | `Ctrl+Alt+Shift+K` |
| Move rows up / down | `Alt+Up` / `Alt+Down` |
| Move columns left / right | `Alt+Left` / `Alt+Right` |

### Search & Replace

| Action | Shortcut |
| --- | --- |
| Find | `Ctrl+F` |
| Replace | `Ctrl+H` |
| Find next | `F3` (or `Enter` in Find box) |
| Find previous | `Shift+F3` (or `Shift+Enter` in Find box) |
| Toggle case-sensitive (in Find/Replace bar) | `Alt+C` |
| Toggle whole-cell match (in Find/Replace bar) | `Alt+W` |
| Toggle regex (in Find/Replace bar) | `Alt+R` |
| Replace next (in Replace box) | `Enter` |
| Replace all (in Find/Replace bar) | `Ctrl+Alt+Enter` |
| Close Find / Replace / Go To bar | `Esc` |

### View

| Action | Shortcut |
| --- | --- |
| Zoom in | `Ctrl++` / `Ctrl+=` / `Ctrl+;` |
| Zoom out | `Ctrl+-` |
| Reset zoom to 100% | `Ctrl+0` |
| Toggle header row | `Ctrl+Shift+H` |
| Expand / collapse cell preview bar | `Ctrl+Shift+U` |

</details>

---

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE)
