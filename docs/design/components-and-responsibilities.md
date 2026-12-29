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

- **上の帯・下の帯**: `templates/ui/base.html`。サイドペインは使わない。`.shell` は `header.topbar`・`main`・`footer.app-foot` の縦積みで、左右の端は `--gutter` で本文（最大 1240px）にそろえる。上の帯は `a.brand` と `nav.main-nav`。`.nav-group`（`p.nav-heading` + それを `aria-labelledby` で指す `ul.nav-list`）が【見る】【設定】【点検】で、各項目は枠付き、1 行説明は `title`。1 行に入らない言語・幅では行き先がブランドの下の段へ回る。幅 1100px 以上では sticky（高さは、帯が 1〜2 段の日本語・中国語・韓国語は 600px 以上、ほかの言語は 900px 以上）で、アンカーは `scroll-padding-top` で帯の下へ出す。面は `--bar-bg` / `--bar-ink` / `--bar-muted` / `--bar-line`、hover は `--bar-hover`、現在地は `--bar-current` の面と `--gold` の 1px の枠。下の帯にテーマ（`.theme-switch`。選択中は `aria-pressed="true"` で墨の反転）・言語・終了・`.foot-note`。
- **640px 以下**: 行き先はグループごとに段を分け、グループ名を左にそろえて折り返す。下の帯は縦に積む。押せる要素は 44px 以上。
- **表（`table.cards`）**: 640px 以下では 1 行を 1 枚のカードにし、見出し行を隠して各 `<td>` の `data-label` を出す。結果・状態の列は `cell-outcome`（ラベルなし・先頭）。`.kinds-table` だけはカードにせず最小幅 760px で `.table-wrap` を横スクロール。行ごとの詳細 `.run-detail-row` / `.kind-detail-row`・`.run-details` / `.kind-details` は 1 つの CSS 規則。
