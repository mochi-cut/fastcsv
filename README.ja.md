# fastcav

<div align="center">

<img src="assets/iconname.svg" width="360" alt="fastcsv" />

---
<br>

[![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-green)](#ダウンロード)

[English](README.md) | **日本語**

</div>

---

## 特徴

軽量な Rust 製 CSV エディタです。
高速に CSV を読み込み、検索、置換、ドラッグ＆ドロップ、マルチタブ、大容量ファイルの編集に対応しています。

軽量なファイルの閲覧ではロックを起こさず、巨大ファイルの閲覧でも省メモリです。1,000 万行の CSV ファイルを開いても使用メモリは 100 MB 程度、アイドル時は 20 MB 程度に収まり、快適に編集作業を行えます。

<img src="assets/screenshots/screenshot-ja.png" alt="fastcsv の画面（左: ライトテーマ、右: ダークテーマ）" />

---

## ダウンロード

### Windows

下記リンクからインストーラーをダウンロードし、実行してください。

- [Windows x64 インストーラー](https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-x64-windows-setup.exe)
- [Windows ARM64 インストーラー](https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-arm64-windows-setup.exe)

### Linux（Debian / Ubuntu）

下記インストールコマンドをターミナルで実行してください。

```sh
curl -fLO "https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-$(uname -m)-linux.deb" && \
  sudo apt install "./fastcsv-$(uname -m)-linux.deb"
```

### Linux（Fedora / RHEL）

下記インストールコマンドをターミナルで実行してください。

```sh
curl -fLO "https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-$(uname -m)-linux.rpm" && \
  sudo dnf install "./fastcsv-$(uname -m)-linux.rpm"
```

### Linux（AppImage）

下記インストールコマンドをターミナルで実行してください。

```sh
curl -fLO "https://github.com/mochi-cut/fastcsv/releases/latest/download/fastcsv-$(uname -m).AppImage" && \
  chmod +x "fastcsv-$(uname -m).AppImage" && \
  "./fastcsv-$(uname -m).AppImage"
```

また本リポジトリを自分でビルドすることもできます（Rust ツールチェーンのインストールが必要です）。

---

## CLI からの起動

`fastcsv` はコマンドラインからも起動できます。また CSV ファイルを引数に指定することでファイルを開くことができます。複数のファイルも指定できます。

```sh
fastcsv                               # 空のウィンドウで起動
fastcsv data.csv                      # 新しいウィンドウでファイルを開く
fastcsv sales.csv items.csv log.tsv   # 複数ファイルをタブで開く
fastcsv --reuse-window data.csv       # 起動中のウィンドウがあればタブとして開く
fastcsv --help                        # ヘルプを表示（-h でも可）
fastcsv --version                     # バージョンを表示（-v でも可）
```

---

## 設定

テーマ・言語・ズーム倍率などの設定は以下のディレクトリに保存されます。

- **Windows**: `%APPDATA%\fastcsv\settings.json`
- **Linux**: `~/.config/fastcsv/settings.json`

保存先を変更する場合、環境変数 `FASTCSV_CONFIG_DIR` に任意のディレクトリを指定してください。

---

<details>
<summary><strong>キーボードショートカット一覧</strong></summary>

現在アプリ内からすべてのショートカットを閲覧できないため、ここに記述します。

### ファイル・タブ

| 操作 | キー |
| --- | --- |
| 新しいファイル | `Ctrl+N` |
| 新しいウィンドウ | `Ctrl+Shift+N` |
| ファイルを開く | `Ctrl+O` |
| 保存 | `Ctrl+S` |
| 名前を付けて保存 | `Ctrl+Shift+S` |
| タブを閉じる | `Ctrl+W` |
| すべてのタブを閉じる | `Ctrl+Shift+W` |
| 現在のタブのフルパスをコピー | `Alt+Shift+C` |
| 終了 | `Ctrl+Q` |
| 次のタブへ切り替え | `Ctrl+Tab` |
| 前のタブへ切り替え | `Ctrl+Shift+Tab` |

### 移動・選択

| 操作 | キー |
| --- | --- |
| セルを移動 | `矢印キー` |
| 下 / 上のセルへ移動 | `Enter` / `Shift+Enter` |
| 右 / 左のセルへ移動 | `Tab` / `Shift+Tab` |
| 選択範囲を拡張 | `Shift+矢印キー` |
| マウスで範囲を選択 | `Shift+クリック` |
| 選択にセル・行・列を追加または解除 | `Ctrl+クリック` |
| データの端へ移動 | `Ctrl+矢印キー` |
| データの端まで選択 | `Ctrl+Shift+矢印キー` |
| 行頭へ移動 | `Home` |
| 先頭へ移動 | `Ctrl+Home` |
| 末尾へ移動 | `Ctrl+End` |
| 1 ページ上 / 下へ移動 | `PageUp` / `PageDown` |
| 1 ページ上 / 下まで選択 | `Shift+PageUp` / `Shift+PageDown` |
| セル / 行へ移動 | `Ctrl+G` |
| すべて選択 | `Ctrl+A` |
| 行を選択 | `Shift+Space` |
| 列を選択 | `Ctrl+Space` |

### セル編集・クリップボード

| 操作 | キー |
| --- | --- |
| セル編集を開始 | `F2`（または直接入力） |
| 編集を確定して下 / 上へ移動 | `Enter` / `Shift+Enter` |
| 編集を確定して右 / 左へ移動 | `Tab` / `Shift+Tab` |
| 編集をキャンセル | `Esc` |
| セル内で改行 | `Alt+Enter` |
| セル内容バーでセルを編集 | `Shift+F2` |
| セル内で改行（セル内容バー編集中） | `Shift+Enter` / `Alt+Enter` |
| 編集を確定してグリッドに戻る（セル内容バー編集中） | `Enter` / `Esc` |
| セルの内容を消去 | `Delete` |
| 消去して編集開始 | `Backspace` |
| 元に戻す | `Ctrl+Z` |
| やり直し | `Ctrl+Y` / `Ctrl+Shift+Z` |
| コピー | `Ctrl+C` |
| 切り取り | `Ctrl+X` |
| 貼り付け | `Ctrl+V` |

### 行・列の操作

| 操作 | キー |
| --- | --- |
| 下に行を挿入 | `Ctrl+Enter` |
| 上に行を挿入 | `Ctrl+Shift+Enter` |
| 行を削除 | `Ctrl+Shift+K` |
| 右に列を挿入 | `Ctrl+Alt+Enter` |
| 左に列を挿入 | `Ctrl+Alt+Shift+Enter` |
| 列を削除 | `Ctrl+Alt+Shift+K` |
| 行を上下に移動 | `Alt+↑` / `Alt+↓` |
| 列を左右に移動 | `Alt+←` / `Alt+→` |

### 検索・置換

| 操作 | キー |
| --- | --- |
| 検索 | `Ctrl+F` |
| 置換 | `Ctrl+H` |
| 次へ | `F3`（検索バー内は `Enter` でも可） |
| 前へ | `Shift+F3`（検索バー内は `Shift+Enter` でも可） |
| 大文字・小文字を区別（検索・置換バー内） | `Alt+C` |
| セル全体に一致（検索・置換バー内） | `Alt+W` |
| 正規表現で検索（検索・置換バー内） | `Alt+R` |
| 置換を実行（置換入力欄内） | `Enter` |
| すべて置換（検索・置換バー内） | `Ctrl+Alt+Enter` |
| 検索・置換・移動バーを閉じる | `Esc` |

### 表示

| 操作 | キー |
| --- | --- |
| 拡大 | `Ctrl++` / `Ctrl+=` / `Ctrl+;` |
| 縮小 | `Ctrl+-` |
| 100% に戻す | `Ctrl+0` |
| 1 行目のヘッダ扱いを切り替え | `Ctrl+Shift+H` |
| セル内容バーの展開・折りたたみ | `Ctrl+Shift+U` |

</details>

---

## ライセンス

[MIT](LICENSE-MIT) または [Apache-2.0](LICENSE-APACHE)
