# 管理画面の token と部品の使い分け

管理画面（`assets/ui/app.css`、`templates/ui/`）の見た目の共通部分です。新しい値を直書きせず、ここにある token と部品を使います。色は `:root` の既存の色変数（ライト・ダーク）だけで、色・フォントは足しません。

## token（`:root`）

| 種類 | token | 使いどころ |
| --- | --- | --- |
| 角丸 | `--radius-chip` (3px) | 小さな印: バッジ・タグ・件数・notice・折りたたみの見出し |
| 角丸 | `--radius-field` (4px) | 入力欄・枠のある器: 表の器・差分・折りたたみ・実行中の行 |
| 角丸 | `--radius-control` (3px 9px 3px 9px) | 押せるもの: ボタン・タブ・ブランド・実行中の行の枠 |
| 角丸 | `--radius-panel` (3px 12px 3px 12px) | 面: パネル・強調した notice（`lead`） |
| 角丸 | `--radius-feature` (3px 14px 3px 14px) | 最前面・山場: ダイアログ・実行中のパネル |
| 角丸 | `--radius-round` (50%) | 点・丸い印 |
| 影 | `--shadow-low` | 面の浮き（トップバー・パネル） |
| 影 | `--shadow-high` | 前面（ダイアログ・実行中のパネル） |
| 書体 | `--font-mono` | コード・パス・数値の等幅。ほかの等幅の指定を書かない |
| 動き | `--ease-out` | ページ遷移・完了の演出の減速 |
| 動き | `--pulse` | 実行中の点滅（周期と間隔） |
| 文字 | `--text-label` (13px) | ナビ・タブ・段階の名前などの短い名前 |
| 文字 | `--text-lead` (16px) | 山場の文字（見出し h2・現在の段階・結果の帯） |

サブナビのタブの `3px 9px 0 0` は使う場所が 1 つだけなので token にしません。メディアクエリの 640px は変数にできないので直書きのままです。

## 状態は 1 系統

状態を示すクラスは `status-ok`（成功・有効）、`status-warn`（注意・保留）、`status-fail`（失敗）だけです。`.status-*` が `--state-ink` / `--state-bg` / `--state-line` を決め、バッジと notice が使います。状態のない（中立の）値には何も付けません。Rust は `status_class` / `outcome_class` にこの名前を返します（旧 `published` / `warning` は使いません）。

## 部品

- **notice**: `.notice`（基本。状態の指定なしは成功と同じ色）＋ `status-warn` / `status-fail` / `status-ok`。強調は `lead`（2px の全周の枠・大きく太い文字。実行結果の帯と確認画面の危険の一覧）。箇条書きは `dangers`。ブロックのエラー表示も `notice status-fail` にします。片側だけの線は使いません。
- **バッジ（`.badge`）**: 状態・結果を示す。`templates/ui/status_badge.html` を `badge_class` / `badge_label` を `let` で渡して include する。
- **タグ（`.tag`）**: 状態ではなく分類（例: 独自の種類）を示す中立の印。意図が違うのでバッジとは統合しません。
- **戻る**: `class="back button small"` のボタン型。
- **確認ダイアログ・確認画面**: 取り消しは `.confirm-cancel`（アクセント色の枠）、確定は `.primary` か警告色の `.confirm-run`（hover は塗りが一段濃くなる）。
- **表の行ごとの詳細**: `.run-detail-row` / `.kind-detail-row` と `.run-details` / `.kind-details` は同じ作り（CSS は 1 つの規則にまとめている）。
- **表（`table.cards`）**: 640px 以下では 1 行を 1 枚のカードに縦積みする。見出し行は隠し、各 `<td>` の `data-label`（辞書の見出し）をセルの上に出す。結果・状態の列には `class="cell-outcome"`（ラベルなし・先頭に出す）。入力欄を含む `.kinds-table`（文書の設定）だけはカードにせず、最小幅 760px で `.table-wrap` を横スクロールにする。
- **フォーカス**: 輪郭は 1 つの規則（`outline: 2px solid var(--accent)`、offset 3px）に集約する。
- **動き**: アニメーションは `prefers-reduced-motion` で止める。

## 共通の include

askama の include は呼び出し側の変数をそのまま見るので、`{% let 名前 = 値 %}` で渡してから include します。

| テンプレート | 渡す変数 |
| --- | --- |
| `status_badge.html` | `badge_class`（空なら中立）、`badge_label` |
| `error_badge.html` | `badge_label`（長いエラー文。失敗色で、枠の中で折り返す。短い状態語は `status_badge.html`（折り返さない）） |
| `repo_link.html` | `link_href`（`Option`）、`link_title`、`link_name` |
| `run_row.html` | `r`（保守履歴の行）、`show_repo`（リポジトリ列の有無） |
