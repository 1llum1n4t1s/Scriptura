# 主要コンポーネントと責務

| 部品 | 責務 |
|---|---|
| `config` / `kinds` / `timing` | 利用者設定の読み書き・検証・監視範囲の判定（`resolve` は I/O を持たない純粋関数。[watch-folders.md](watch-folders.md)）、文書の種類の解決と許可パス、種類ごとのタイミング |
| `maintenance` | 保守の本体。push 検知、状態 DB、publications、worker の起動、commit と push |
| `runlog` | 保守履歴。worker を起動した保守と、保守を試みて失敗した回を状態 DB の `maintenance_runs` へ 1 行ずつ記録し、管理画面の「保守履歴」が読む（feature `ui` に依存しない） |
| `activity` | 実行中の保守の記録（状態 DB の隣の `activity/` に 1 件 1 ファイル。終われば消す）と、生存を確かめた読み取り。管理画面の「実行中」が読む（feature `ui` に依存しない） |
| `changelog` | CHANGELOG 固有の処理（リリース済みエントリ不変の検査、資料の収集、`promote`） |
| `ops` | 設定を変える操作と読み取り操作の本体。CLI と管理画面が共有する |
| `cli` / `ui` | 利用者の入口。`cli` は薄い引数層、`ui` は `127.0.0.1` 限定の SSR 管理画面（feature `ui`）。`ui --tray` でタスクトレイ（Windows）・メニューバー（macOS）に常駐できる |
| `connect` / `app_update` | Claude Code の hook（git push 直後の PostToolUse とセッション開始時の SessionStart）の登録・解除と、Setup（Velopack）版の導入・自動更新 |
| `locale` | 9 言語の辞書と言語判定 |

## 管理画面の骨格と表（token は [ui-tokens.md](ui-tokens.md)）

- **左レール**: `templates/ui/base.html`。`.shell`（左の列 264px + 本文）の左に `div.rail-col`（sticky。ライトは和紙・ダークは黒漆の面）、中に `nav.rail` と `footer.rail-foot`。`.rail-group`（`p.rail-heading` + `ul.rail-list`）が【見る】【設定】【点検】で、各項目は `.rail-name` と `.rail-desc`。面は `--rail-bg` / `--rail-ink` / `--rail-muted` / `--rail-line`、hover は `--rail-hover`、現在地は `--rail-current` の面と左端の金粉（`--gold` の 1px の線と粒）。`footer.rail-foot` にテーマ（`.theme-switch`。選択中は `aria-pressed="true"` で墨の反転）・言語・終了・`.rail-note`。
- **640px 以下**: `.rail-col` を `display: contents` で解き、行き先を本文の上に折り返し（現在地は金の下線、`.rail-desc` は隠す）、`footer.rail-foot` を本文の後ろへ回す。押せる要素は 44px 以上。
- **表（`table.cards`）**: 640px 以下では 1 行を 1 枚のカードにし、見出し行を隠して各 `<td>` の `data-label` を出す。結果・状態の列は `cell-outcome`（ラベルなし・先頭）。`.kinds-table` だけはカードにせず最小幅 760px で `.table-wrap` を横スクロール。行ごとの詳細 `.run-detail-row` / `.kind-detail-row`・`.run-details` / `.kind-details` は 1 つの CSS 規則。
