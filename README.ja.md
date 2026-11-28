<div align="center">

<img src="assets/icons/fastcsv-512.png" width="96" height="96" alt="Fast CSV ロゴ" />

# Fast CSV

**軽量で、高速な、Rust製ネイティブCSVエディター**

[![Latest Release](https://img.shields.io/github/v/release/mochi-cut/fastcsv?sort=semver)](https://github.com/mochi-cut/fastcsv/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/mochi-cut/fastcsv/ci.yml?branch=main&label=CI)](https://github.com/mochi-cut/fastcsv/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#ライセンス)
[![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-lightgrey)](#ダウンロード)

[English](README.md) | **日本語**

[ダウンロード](#ダウンロード) · [特徴](#特徴) · [CLI](#cli-からの起動) · [主な機能](#主な機能) · [パフォーマンス](#パフォーマンスと設計) · [設定](#設定)

<img src="assets/screenshots/screenshot-ja.png" alt="Fast CSV の画面（左: ライトテーマ、右: ダークテーマ）" />

</div>

---

## 特徴

| | |
| --- | --- |
| **巨大ファイルでも一瞬で開く** | 100 万行クラス（約 88 MB）の CSV でも待たずに開き、そのまま滑らかにスクロール・編集できます。 |
| **最小差分のロスレス保存** | 編集した箇所だけを書き換えるため、引用符・区切り文字・改行コード（`LF` / `CRLF`）・文字コード（`UTF-8` / `UTF-8 BOM` / `Shift_JIS`）を壊さず、Git の差分も最小限に抑えます。 |
| **スプレッドシート準拠の操作感** | Excel / Google スプレッドシートに近いキー操作、日本語 IME 入力、行・列のドラッグ移動、マルチタブ、Excel 互換の TSV コピペ、保存後も効く Undo / Redo に対応しています。 |
| **軽量で他のツールとも併用しやすい** | 約 16 MB のネイティブアプリで起動・動作が軽く、Windows でも 128 MB 未満のファイルはロックせずに開けるため VS Code や Git と競合しません。外部で変更された場合も、未編集なら自動更新し、編集中なら上書きせずに読み込み直しを案内します。 |

---

## ダウンロード

### Windows

インストーラーから導入できます。管理者権限は不要で、インストール時に `PATH` への追加や `.csv` / `.tsv` / `.tab` の既定のアプリへの設定も選べます。

- [x86_64 インストーラー (`fastcsv-x86_64-windows-setup.exe`)](https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-x86_64-windows-setup.exe)
- [aarch64 (ARM64) インストーラー (`fastcsv-aarch64-windows-setup.exe`)](https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-aarch64-windows-setup.exe)

### Linux（Debian / Ubuntu）

```sh
curl -fLO "https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-$(uname -m)-linux.deb" && \
  sudo apt install "./fastcsv-$(uname -m)-linux.deb"
```

### Linux（Fedora / RHEL）

```sh
curl -fLO "https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-$(uname -m)-linux.rpm" && \
  sudo dnf install "./fastcsv-$(uname -m)-linux.rpm"
```

### Linux（AppImage）

```sh
curl -fLO "https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-$(uname -m).AppImage" && \
  chmod +x "fastcsv-$(uname -m).AppImage" && \
  "./fastcsv-$(uname -m).AppImage"
```

[GitHub Releases](https://github.com/mochi-cut/fastcsv/releases/latest) には検証用の `SHA256SUMS.txt` も公開しています（Linux は `sha256sum -c SHA256SUMS.txt`、Windows は `Get-FileHash` で確認できます）。

<details>
<summary><strong>ソースからビルドする</strong>（Rust stable / edition 2024）</summary>

Linux では先にビルド用のシステムライブラリをインストールしてください。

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

その後、ビルドとテストを実行します。

```sh
cargo build --release -p fastcsv      # target/release/fastcsv[.exe]
cargo test --workspace                # コア・アプリ・CLI テストを実行
```

</details>

---

## CLI からの起動

`fastcsv` はコマンドラインからも起動できます。複数のファイルを指定すると、それぞれタブで開きます。

```sh
fastcsv                               # 空のウィンドウで起動
fastcsv data.csv                      # 新しいウィンドウでファイルを開く
fastcsv sales.csv items.tsv log.tab   # 複数ファイルをタブで開く
fastcsv --reuse-window data.csv       # 起動中のウィンドウがあればタブとして開く
fastcsv ./-leading-dash.csv           # 先頭が '-' のファイルはパス付きで指定
fastcsv --help                        # ヘルプを表示（-h でも可能）
fastcsv --version                     # バージョンを表示（-v でも可能）
```

---

## 主な機能

- **形式・文字コードの自動判別**: 区切り文字（`,` / `\t` / `;` / `|`）、引用符、ヘッダ行、改行コード（`LF` / `CRLF`）、文字コード（`UTF-8` / `UTF-8 BOM` / `Shift_JIS`）を自動で認識します。
- **グリッド編集**: セルの直接編集、セル内容バーでの全文確認・複数行編集、行・列の挿入・削除・ドラッグ並べ替え、列名の変更や幅の自動調整、保存後も効く Undo / Redo に対応しています。
- **検索・置換・移動**: 大文字・小文字の区別、セル全体一致、正規表現検索に加え、1 件ずつ・一括での置換やセル・行番号ジャンプ（`B2`、`12`、`12:3`）が使えます。
- **選択範囲の統計**: 選択中セルの件数・合計・平均・最小・最大をステータスバーに表示します。
- **表示と環境**: グリッドの拡大・縮小（`50%`〜`300%`）、OS テーマへの追従（ライト / ダーク）、日本語・英語 UI（**表示 → 言語**から切替）に対応しており、Windows / Linux（X11・Wayland）でネイティブ動作します。

<details>
<summary><strong>キーボードショートカット一覧</strong>（Excel / Google スプレッドシート準拠）</summary>

### 基本操作

| 操作 | キー |
| --- | --- |
| 開く / 保存 / 名前を付けて保存 | `Ctrl+O` / `Ctrl+S` / `Ctrl+Shift+S` |
| タブを閉じる / 切り替え | `Ctrl+W` / `Ctrl+Tab`, `Ctrl+Shift+Tab` |
| セル編集開始 / キャンセル | `F2`（または直接入力・ダブルクリック）/ `Esc` |
| 確定して移動 | `Enter`（下）/ `Shift+Enter`（上）/ `Tab`（右）/ `Shift+Tab`（左） |
| 元に戻す / やり直し | `Ctrl+Z` / `Ctrl+Y`, `Ctrl+Shift+Z` |
| コピー / 切り取り / 貼り付け（Excel 互換 TSV） | `Ctrl+C` / `Ctrl+X` / `Ctrl+V` |
| 検索 / 置換 / 次 / 前 | `Ctrl+F` / `Ctrl+H` / `F3` / `Shift+F3` |
| セル / 行へ移動（`B2`、`12`、`12:3`） | `Ctrl+G` |
| 行・列の挿入 / 削除 | `Ctrl+Alt+=` / `Ctrl+Alt+-` |
| 行の移動 / 列の移動 | `Alt+↑` / `Alt+↓`, `Alt+←` / `Alt+→` |
| 拡大 / 縮小 / 100% に戻す | `Ctrl+=` / `Ctrl+-` / `Ctrl+0`（または `Ctrl+ホイール`） |
| 1 行目のヘッダ扱いを切り替え | `Ctrl+Shift+H` |

### 移動・編集・検索の詳細

| 操作 | キー |
| --- | --- |
| 移動 / 選択範囲の拡張 | `矢印キー` / `Shift+矢印キー` |
| データの端へ移動 / 端まで選択 | `Ctrl+矢印キー` / `Ctrl+Shift+矢印キー` |
| 行頭 / 先頭 / 末尾へ移動 | `Home` / `Ctrl+Home` / `Ctrl+End` |
| ページ単位で上下移動 | `PageUp` / `PageDown`（`Shift` 併用で選択） |
| すべて選択 / 行選択 / 列選択 | `Ctrl+A` / `Shift+Space` / `Ctrl+Space` |
| セルの内容を消去 | `Delete` |
| 消去して編集開始 | `Backspace` |
| 下に行を挿入 / 上に行を挿入 | `Ctrl+Enter` / `Ctrl+Shift+Enter` |
| 行を削除 | `Ctrl+Shift+K` |
| 列名を変更 | 列見出しをダブルクリック |
| 列幅を調整 / 自動調整 | 列境界をドラッグ / ダブルクリック |
| セル内容バーの展開・折りたたみ | `Ctrl+Shift+U` |
| セル内容バーで編集 / セル内改行 | バーをクリック（複数行セルでは `F2`）/ `Alt+Enter` |
| 検索オプション（大文字・小文字 / セル全体 / 正規表現） | `Alt+C` / `Alt+W` / `Alt+R` |
| 置換 / すべて置換 | `Enter` / `Ctrl+Alt+Enter`（置換バー内） |

</details>

---

## パフォーマンスと設計

Rust + GPUI のネイティブ実装により、大きなファイルでも素早く開いて少ないメモリで扱えるよう設計しています。

- 読み込みと行インデックスの構築をバックグラウンドで進めるため、大きなファイルでも完了を待たずにすぐ閲覧・操作を始められます。
- 128 MB 未満のファイルはメモリに読み込み、128 MB 以上はメモリマップで開きます。巨大なファイルでもファイルサイズに比例してメモリを消費せず、主に増えるのは行インデックス（1 行あたり 8 バイト）のみです。

### メモリ使用量の目安

| 状態 | メモリ（参考値） |
| --- | --- |
| 起動直後（ファイルなし） | 約 17 MB |
| 1,000 行の CSV | 約 20 MB |
| 100 万行（約 88 MB）の CSV | 約 117 MB |
| 1,000 万行（約 850 MB）の CSV | 約 96 MB |

<sub>Windows 11 のリリースビルドで計測した参考値（プライベート ワーキング セット）です。環境やファイルの内容によって前後します。</sub>

---

## 設定

テーマ・言語・ズーム倍率などの設定は JSON ファイルとして自動保存されます。

- **Windows**: `%APPDATA%\fastcsv\settings.json`
- **Linux**: `~/.config/fastcsv/settings.json`
- **保存先の変更**: 環境変数 `FASTCSV_CONFIG_DIR` に任意のディレクトリを指定

---

## ライセンス

[MIT](LICENSE-MIT) または [Apache-2.0](LICENSE-APACHE)
