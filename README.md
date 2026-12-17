# hfdl

Hugging Face の `hf download` をより便利にする Rust 製 TUI ツールです。
リポジトリ全体を無条件に落とさず、必要な量子化形式だけを選んでダウンロードできます。
仕様は [docs/spec-v1.md](docs/spec-v1.md) を参照してください。

## 特徴

- **量子化の複数選択**: GGUF の量子化タグ（`Q4_K_M`、`UD-Q4_K_M`、`IQ4_XS` など）、
  safetensors のフォルダ（EXL3 の bpw フォルダ等）、MLX（4bit/8bit/bf16）を自動で
  グループ化し、チェックボックスで複数選択できます
- **保存先ベースディレクトリ**: 複数登録してダウンロードごとに切り替え可能
  （デフォルトは `~/models`）。未作成のパスも登録でき、選択時に「未作成」と
  表示され、ダウンロード開始時に作成されます
- **保存先パターン**: `{account}/{model}`、`{account}--{model}`、
  `{account}/{model}/{quant}` などのパターンを登録して使い分けられます。
  量子化を複数選んでパターンに `{quant}` がない場合、safetensors 系は
  シャードが混ざらないよう自動で量子化別フォルダに分かれます
- **自動追加**: config / tokenizer 系、マルチモーダル用ファイル
  （mmproj は本体に一番近い精度を自動選択、processor 系）、
  対応する MTP サイドカーと DFlash ドラフトモデル
  （どちらも本体の量子化に一番近い精度を自動選択）、分割ファイルの全パート
- **メモリ使用制限**: ON/OFF + MB 単位の数値指定（デフォルト 512MB）。
  ダウンロード用バッファのソフト上限として並列数を自動調整します
  （プロセス全体の RSS 上限ではありません）
- **検証とレジューム**: LFS の SHA-256 照合（デフォルト ON）、
  `.part` ファイル + Range リクエストによる再開、
  既存ファイルはサイズ+ハッシュ一致時のみスキップ
- imatrix など推論に不要なファイルと未分類ファイルは任意選択（デフォルト OFF）。
  ただし `README.md` と `LICENSE` 系ファイルはデフォルト ON（個別に解除可能）

## ビルドと実行

```sh
cargo build --release
./target/release/hfdl
```

Rust ツールチェーン（stable）が必要です。macOS / Linux / Windows で動作します。

## 使い方

1. リポジトリ入力画面で `account/model` か Hugging Face の URL を入力し、
   Tab で項目を移動してベースディレクトリと保存先パターンを選び、Enter
   （ベースディレクトリの切替はその回のダウンロードだけに効き、
   保存済みデフォルトは変わりません）
2. 量子化選択画面で Space で量子化を選び、Enter
   （自動追加されるファイルと合計サイズが右側にプレビューされます）
3. 確認画面で保存先とファイル一覧を確認し、Enter で開始
4. ダウンロード画面で進捗・速度・ETA を表示。キャンセルしても
   `.part` が残り、`r` で再開できます

### キー操作

| 画面 | キー | 動作 |
|---|---|---|
| 入力 | Enter | ファイル一覧を取得 |
| 入力 | Tab | 項目移動 |
| 入力 | ←/→ | ベースディレクトリ / 保存先パターンの切替（フォーカス中の項目） |
| 入力 | F2 | 設定画面 |
| 入力 | Esc / Ctrl+C | 終了 |
| 選択 | ↑/↓ | 移動 |
| 選択 | Space | 選択切替 |
| 選択 | a / n | 全量子化を選択 / 全解除 |
| 選択 | Enter | 確認画面へ |
| 確認 | Enter | ダウンロード開始 |
| DL | c / Esc | キャンセル（.part 保持） |
| DL | r | 再開・再実行 |
| 設定 | ↑/↓ | 移動 |
| 設定 | Space | ON/OFF 切替 |
| 設定 | ←/→ | デフォルトベースディレクトリ / パターン等の選択 |
| 設定 | Enter | ベースディレクトリ / パターンを追加（追加行） |
| 設定 | d | 選択中ベースディレクトリ / パターンを削除（削除行） |
| 設定 | Ctrl+S | 設定を保存 |
| 設定 | Esc | 戻る |

## 設定

`~/.config/hfdl/config.toml`（TUI の設定画面からも編集できます）:

```toml
base_dirs = ["~/models", "/data/models"]
default_base_dir = "~/models"
patterns = ["{account}/{model}", "{account}--{model}", "{account}/{model}/{quant}"]
default_pattern = "{account}/{model}"
verify_hash = true

[memory]
limit_enabled = true
limit_mb = 512
```

旧形式の `base_dir = "~/models"` も読み込めます（唯一の登録先かつ
デフォルトとして扱われ、保存時に新形式へ移行します）。

パターンの変数: `{account}` `{model}` `{repo}`（`account--model`）
`{quant}` `{revision}`（v0.1 では常に `main`）。

メモリ上限からは並列数が決まります（1 接続あたり約 4MiB 換算、
同時接続数 = `clamp(limit_mb / 4, 1, 32)`）。設定画面に予測並列数が表示されます。

## 認証

gated repo 用に、`HF_TOKEN` 環境変数、または
`~/.cache/huggingface/token`（`hf auth login` の保存先）を読みます。
トークンを hfdl 独自に保存することはありません。

`HF_ENDPOINT` 環境変数でミラーエンドポイントも指定できます。

## v0.1 の制限

- revision は `main` 固定（ブランチ選択は v0.2 予定。EXL3 の bpw ブランチ対応含む）
- TUI 専用（非対話 CLI モードは v0.2 予定）
- 1 リポジトリずつのダウンロード（キューは v0.2 予定）

## テスト

```sh
cargo test              # ユニットテスト
cargo test -- --ignored # 実リポジトリへのスモークテスト（小さいファイルのみ取得）
```
