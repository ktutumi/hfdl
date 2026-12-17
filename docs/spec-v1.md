# hfdl 仕様書 v1

Hugging Face の `hf download` をより便利にする Rust 製 TUI ツール。
作成日: 2026-12-17 / 状態: v0.1 仕様確定（実装前）

## 目的

- リポジトリ全体を無条件に落とさず、必要な量子化形式だけを選んで落とす
- 保存先ディレクトリをパターンで統一する
- マルチモーダル用ファイル（mmproj 等）と MTP サイドカーの落とし忘れを防ぐ
- ダウンロード時のメモリ使用量を MB 単位で制限できるようにする

## 技術構成

| 項目 | 選定 | 理由 |
|---|---|---|
| 言語 | Rust | バイナリ配布しやすく、クロスプラットフォーム |
| TUI | ratatui + crossterm | 事実上の標準、macOS / Linux / Windows 対応 |
| 非同期 | tokio | ダウンロードと描画の並行 |
| HF API | reqwest（rustls, stream）で直接 | ファイル単位の選択・進捗・グループ化を自前で制御するため。hf-hub crate は使わない |
| 設定 | serde + toml | `~/.config/hfdl/config.toml` |
| ダウンロード | 自前ストリーミング + Range レジューム | メモリ上限を自分で制御するため。`.part` に書き、完了時にリネーム |

モジュール構成案: `main.rs` / `app.rs`（状態・画面遷移）/ `ui.rs`（描画）/
`config.rs` / `hf_api.rs` / `classify.rs`（量子化グループ化）/ `download.rs`

## v0.1 スコープ

### 含む

- TUI 専用（非対話 CLI モードは v0.2 以降）
- revision は `main` 固定。内部 API 層は revision を引数で受けられる形にし、
  UI を足すだけで v0.2 でブランチ選択に対応できるようにする
  （EXL3 の bpw ブランチ対応は v0.2 の筆頭候補）
- 1 リポジトリずつのダウンロード（複数 repo キューは v0.2 以降）

### 画面フロー

1. リポジトリ入力: `account/model` または HF の URL を貼る。保存先パターンを選択
2. 量子化の選択: API でファイル一覧を取得し、グループ化してチェックボックス表示（複数選択可）
3. 確認: 解決済み保存先パス、合計サイズ、対象ファイル一覧
4. ダウンロード: ファイル別バー + 全体進捗、速度、ETA、キャンセル / 再開

## 保存先パターン

```toml
base_dir = "~/models"
patterns = ["{account}/{model}", "{account}--{model}", "{account}/{model}/{quant}"]
default_pattern = "{account}/{model}"
```

- 変数: `{account}` `{model}` `{repo}` `{quant}` `{revision}`
  （`{revision}` は v0.1 では常に `main`）
- パターンは設定ファイルへの登録に加え、TUI の設定画面からも追加できる
- 量子化を複数選択し、パターンに `{quant}` が含まれない場合:
  safetensors 系はシャード同士が混ざるため、自動で量子化別サブフォルダに分離する。
  GGUF 単体ファイルのみの場合は同居可

## ファイル分類と量子化グループ化

リポジトリ内のファイルを以下のカテゴリに自動分類する。

### 常時ダウンロード

`config.json`、`generation_config.json`、`tokenizer*`、`chat_template*`、
`special_tokens_map.json` など、量子化に依存しない設定ファイル。

### 量子化グループ（複数選択可）

- GGUF: ファイル名の量子化タグ（`Q4_K_M`、`Q5_K_M`、`Q8_0`、`IQ4_XS`、
  unsloth の `UD-*` など）単位でグループ化
- safetensors: フォルダ単位（EXL3 の bpw フォルダ、FP8 / NVFP4 判定含む）。
  シャード一式を 1 グループにする。AWQ / GPTQ は safetensors 扱いで自動的に含まれる
- MLX: `4bit` / `8bit` / `bf16` 判定
- 本家 safetensors repo（DeepSeek / Qwen 公式など）では量子化は repo 自体が
  決めているため、全シャード必須の 1 グループとして扱う

### 自動追加

- マルチモーダル: `mmproj*.gguf`（本体の量子化に一番近い精度を優先）、
  `preprocessor_config.json`、`processor_config.json`、`*vision*`、
  `*projector*`、clip 系ファイル
  - 本体シャードに vision tower が混ざっているモデル（VL 系 safetensors）は
    分離不能なため、全シャードダウンロードが正解として扱う
- MTP: 選んだ量子化に対応する `mtp-*.gguf` があれば自動追加。
  対応する量子化がない精度しかない場合（例: MTP は Q8_0 のみ）は、
  その旨を表示したうえで含める
- 分割ファイル: `-00001-of-00002` 形式は名前に依らず全パート必須
  （unsloth 版のように第 2 部が実質 Engram 本体の構成を含む）

### デフォルト除外・任意選択

- imatrix など推論に不要なファイルは「その他」グループで任意選択
- 分類できなかったファイルは「未分類」グループとして個別チェックボックスで
  表示し、デフォルト OFF・サイズ表示ありとする（黙って落とす / 落とさない事故の防止）

## メモリ使用制限

```toml
[memory]
limit_enabled = true
limit_mb = 512
```

- 制限は ON/OFF + MB 単位の数値指定。デフォルト 512MB、OFF のときは無制限
- 上限は「ツールが自分で確保するバッファのソフト上限」。
  プロセス全体の RSS（OS ページキャッシュ、ランタイム分を含む）は対象外
- 対象バッファ: ダウンロード用バッファ + 並列チャンク保持分 + SHA-256 検証用バッファ
- ファイル全体はメモリに載せず、Range リクエストで分割してディスクへ直接書き込む。
  バッファ合計が `limit_mb` を超えないよう並列数を自動調整する
- 見積もり: 1 接続あたり約 4MiB（読み書きバッファ 1MiB + reqwest/TLS 接続まわり +
  検証用バッファの余裕分）
  - `同時接続数 = clamp(floor(limit_mb / 4), 1, 32)`
- TUI 設定画面では、入力した MB から予測される実効並列数
  （ファイル数 × チャンク数）を表示する
- ハッシュ検証も同じ予算内で逐次実行する

## 検証とレジューム

- LFS ファイルの SHA-256 照合はデフォルト ON（設定で OFF 可）
- 検証中も進捗を表示する
- 既存ファイルは「サイズ一致 + ハッシュ一致」でスキップ。
  どちらか違えば再ダウンロード / レジューム対象
- 中断時は `.part` を残し、Range で再開できる

## 認証

- `HF_TOKEN` 環境変数と `~/.cache/huggingface/token` を読む（gated repo 用）
- トークンをツール独自には保存しない

## v0.2 以降の候補

- revision / ブランチ選択（EXL3 の bpw ブランチ対応）
- 非対話 CLI モード（`hfdl get <repo> --quant Q4_K_M,Q8_0` など、スクリプト連携用）
- 複数 repo のダウンロードキュー
- HF 検索 API からの候補表示
