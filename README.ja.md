<div align="center">

<img src="assets/icons/fastcsv-512.png" width="96" height="96" alt="Fast CSV ロゴ" />

# Fast CSV

**軽量で、高速な、Rust製ネイティブCSVエディター**

[![Latest Release](https://img.shields.io/github/v/release/mochi-cut/fastcsv?sort=semver)](https://github.com/mochi-cut/fastcsv/releases/latest)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#ライセンス)
[![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-lightgrey)](#ダウンロード)

[English](README.md) | **日本語**

[ダウンロード](#ダウンロード) · [特徴](#特徴) · [CLI](#cli-からの起動) · [機能](#主な機能) · [パフォーマンス](#パフォーマンス) 

<img src="assets/screenshots/screenshot-ja.png" alt="Fast CSV の画面（左: ライトテーマ、右: ダークテーマ）" />

</div>

## 特徴

| | |
| --- | --- |
| **巨大ファイルでも一瞬で開く** | 100 万行クラス（約 88 MB）の CSV でも待たずに開き、そのまま滑らかにスクロール・編集できます。 |
| **最小差分のロスレス保存** | 編集した箇所だけを書き換えるため、引用符・区切り文字・改行コード（`LF` / `CRLF`）・文字コード（`UTF-8` / `UTF-8 BOM` / `Shift_JIS`）を壊さず、差分を最小限に保ちます。 |
| **スプレッドシート準拠の操作感** | Excel / Google スプレッドシート準拠のキー操作、日本語 IME 入力、行・列のドラッグ移動、マルチタブ、Excel と相互運用できる TSV コピペ、Undo等に対応しています。 |

---

## ダウンロード

Windows・Linux ともに `x86_64` / `aarch64` 向けビルドを [**GitHub Releases**](https://github.com/mochi-cut/fastcsv/releases/latest) で配布しています。

| 環境 | インストール方法 |
| --- | --- |
| **Windows** | インストーラーを実行（[x86_64](https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-x86_64-windows-setup.exe) / [aarch64](https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-aarch64-windows-setup.exe)） |
| **Debian / Ubuntu** | `curl -fLO https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-$(uname -m)-linux.deb && sudo apt install ./fastcsv-$(uname -m)-linux.deb` |
| **Fedora / RHEL** | `curl -fLO https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-$(uname -m)-linux.rpm && sudo dnf install ./fastcsv-$(uname -m)-linux.rpm` |
| **Linux (AppImage)** | `curl -fLO https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-$(uname -m).AppImage && chmod +x fastcsv-$(uname -m).AppImage` |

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

`fastcsv` はコマンドラインからも起動できます。

```sh
fastcsv                               # 空のウィンドウで起動
fastcsv data.csv                      # 新しいウィンドウでファイルを開く
fastcsv sales.csv items.tsv log.tab   # 複数ファイルを開く
fastcsv --reuse-window data.csv       # 起動中のウィンドウがあればタブとして開く
fastcsv --help                        # ヘルプを表示（-h でも可能）
fastcsv --version                     # バージョンを表示（-v でも可能）
```

---

## 主な機能

- **グリッド編集**: セルの直接編集、行・列の挿入・削除・ドラッグ移動、セル内容バーでの複数行編集、保存後も効く Undo / Redo に対応
- **検索・置換**: 正規表現や行番号ジャンプに対応し、大きなファイルでも高速に検索・一括置換が可能
- **形式の自動判別**: CSV / TSV の区切り文字や文字コード（UTF-8 / Shift_JIS など）を自動で認識
- **選択範囲の統計**: 選択中セルの件数・合計・平均などをステータスバーに表示
- **表示と環境**: グリッドの拡大縮小、OS テーマ追従（ライト / ダーク）、日本語・英語 UI に対応

<details>
<summary><strong>キーボードショートカット</strong></summary>

| 操作 | キー |
| --- | --- |
| 開く / 保存 / 名前を付けて保存 | `Ctrl+O` / `Ctrl+S` / `Ctrl+Shift+S` |
| タブを閉じる / 切り替え | `Ctrl+W` / `Ctrl+Tab`, `Ctrl+Shift+Tab` |
| セル編集開始 / キャンセル | `F2`（または直接入力・ダブルクリック）/ `Esc` |
| 確定して移動 | `Enter`（下）/ `Shift+Enter`（上）/ `Tab`（右）/ `Shift+Tab`（左） |
| 元に戻す / やり直し | `Ctrl+Z` / `Ctrl+Y`, `Ctrl+Shift+Z` |
| コピー / 切り取り / 貼り付け（TSV） | `Ctrl+C` / `Ctrl+X` / `Ctrl+V` |
| 検索 / 置換 / 次 / 前 | `Ctrl+F` / `Ctrl+H` / `F3` / `Shift+F3` |
| 行へ移動（`12` または `12:3`） | `Ctrl+G` |
| 行・列の挿入 / 削除 | `Ctrl+Alt+=` / `Ctrl+Alt+-` |
| 行の移動 / 列の移動 | `Alt+↑` / `Alt+↓`, `Alt+←` / `Alt+→` |
| 拡大 / 縮小 / 100% に戻す | `Ctrl+=` / `Ctrl+-` / `Ctrl+0`（または `Ctrl+ホイール`） |
| 1 行目をヘッダとして扱う切り替え | `Ctrl+Shift+H` |
| セル内容バーの全文表示切り替え | `Ctrl+Shift+U` |

</details>

---

## パフォーマンス

Rust + GPUI のネイティブアプリとして設計しており、バイナリサイズと動作の軽さを重視しています。

| 指標 | 実測値 |
| --- | --- |
| バイナリサイズ | 約 16 MB（Windows `dist` ビルド） |
| 100 万行（約 88 MB）の読み込み | 約 1.5 秒以内（読み込み中も操作可能） |
| メモリ使用量  | 約 17 - 117 MB |
### メモリ使用量

ファイルを開いたあと、操作せずに置いておいたときの値です。

| 状態 | メモリ |
| --- | --- |
| 起動直後（ファイルなし） | 約 17 MB |
| 1,000 行の CSV | 約 20 MB |
| 100 万行（約 88 MB）の CSV | 約 117 MB |
| 1,000 万行（約 850 MB）の CSV | 約 96 MB |

- 128 MB 未満のファイルはメモリに読み込み、それより大きいファイルはメモリマップで開きます。そのため巨大なファイルでもメモリ使用量はファイルサイズに比例せず、増えるのはほぼ行の位置情報（1 行あたり 8 バイト）だけです。
- このほかに GPU メモリを約 30 MB 使います。
- 待機中の CPU 使用率は 1 コアあたり 1% 前後です。

<sub>測定環境: Windows 11、`dist` ビルド。タスクマネージャーの「メモリ」列と同じ値（プライベート ワーキング セット）を、読み込み完了後 30 秒間平均したものです。</sub>

---

## ライセンス

[MIT](https://opensource.org/licenses/MIT) or [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0)
