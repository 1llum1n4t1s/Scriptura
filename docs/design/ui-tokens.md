# 管理画面の token と部品の使い分け

管理画面（`assets/ui/app.css`、`templates/ui/`）の見た目の共通部分です。新しい値を直書きせず、ここにある token と部品を使います。世界観は「漆と金粉」です（ダークは黒漆、ライトは和紙と墨）。色は `:root` の色変数（ライト・ダーク）だけを使います。ダークの値は `:root[data-theme="dark"]`（明示の選択）と、`data-theme="light"` でないときの `prefers-color-scheme: dark` の 2 か所に同じ値で書きます（変えるときは両方）。金（`--gold`）はレールの現在地と実行中のパネル・点だけに使い、ほかのボタンやリンクに使いません。金は選択範囲・フォーカス・選択中のボタンにも使いません（選択は墨の反転、レールのフォーカスは `--rail-ink` の輪）。影・光彩も使いません（段階の印の強調は outline）。見出し（h1・h2・h3・ブランド）は `--font-display`（システムの明朝）、本文と表は和文サンセリフです。

## token（`:root`）

| 種類 | token | 使いどころ |
| --- | --- | --- |
| 角丸 | `--radius-chip` (2px) | 小さな印: バッジ・タグ・件数・notice・折りたたみの見出し |
| 角丸 | `--radius-field` (2px) | 入力欄・枠のある器: 表の器・差分・折りたたみ・実行中の行 |
| 角丸 | `--radius-control` (2px) | 押せるもの: ボタン・タブ・ブランド・実行中の行の枠 |
| 角丸 | `--radius-panel` (2px) | 面: パネル・強調した notice（`lead`） |
| 角丸 | `--radius-feature` (2px) | 最前面・山場: ダイアログ・実行中のパネル |
| 角丸 | `--radius-round` (50%) | 点・丸い印 |
| 影 | `--shadow-low`（なし。区切りは罫線だけ） | 面の浮き（パネル） |
| 書体 | `--font-mono` | コード・パス・数値の等幅。ほかの等幅の指定を書かない |
| 動き | `--ease-out` | ページ遷移・完了の演出の減速 |
| 動き | `--pulse` | 実行中の点滅（周期と間隔） |
| 文字 | `--text-caption` (12px) | 補足: レールの見出し・説明、フッター、注記 |
| 文字 | `--text-small` (12px) | 小さな値: 件数・等幅の値・言語の選択欄 |
| 文字 | `--text-label` (13px) | ナビ・タブ・段階の名前・小さいボタン・入力欄のラベル |
| 文字 | `--text-lead` (18px) | 山場の文字（見出し h2・現在の段階・結果の帯） |

メディアクエリの 640px は変数にできないので直書きのままです。

## 状態は 1 系統

状態を示すクラスは `status-ok`（成功・有効）、`status-warn`（注意・保留）、`status-fail`（失敗）だけです。`.status-*` が `--state-ink` / `--state-bg` / `--state-line` を決め、バッジと notice が使います。状態のない（中立の）値には何も付けません。Rust は `status_class` / `outcome_class` にこの名前を返します（旧 `published` / `warning` は使いません）。

## 部品

- **notice**: `.notice`（基本。状態の指定なしは中立: `--soft` 地に墨。成功は `status-ok` を明示）＋ `status-warn` / `status-fail` / `status-ok`。強調は `lead`（2px の全周の枠・大きく太い文字。実行結果の帯と確認画面の危険の一覧）。箇条書きは `dangers`。ブロックのエラー表示も `notice status-fail` にします。片側だけの線は使いません。
- **バッジ（`.badge`）**: 状態・結果を示す。`templates/ui/status_badge.html` を `badge_class` / `badge_label` を `let` で渡して include する。
- **タグ（`.tag`）**: 状態ではなく分類（例: 独自の種類）を示す中立の印。意図が違うのでバッジとは統合しません。
- **左レール**: `templates/ui/base.html` の骨格。`.shell`（グリッド: 左の列 264px + 本文）の左に `div.rail-col`（sticky・縦スクロール。黒漆の面）があり、中に `nav.rail`（行き先）と `footer.rail-foot`（表示設定・終了・注記）を入れる。`.rail-group`（`p.rail-heading` + `ul.rail-list`）が【見る】【設定】【点検】の 3 つで、各項目は `.rail-name` と `.rail-desc`（1 行説明）。レールの面は `--rail-bg` / `--rail-ink` / `--rail-muted` / `--rail-line`（ライト・ダークとも黒漆）。hover は `--rail-hover`、現在地は `aria-current="page"` で `--rail-current` の面と、左端の金粉（`--gold` の 1px の線と粒）。最下部の `footer.rail-foot` にテーマの切り替え（`.theme-switch` の 3 つのボタン。選択中は `aria-pressed="true"` で墨の反転）・言語の選択欄・終了・フッター文言（`.rail-note`）。640px 以下は `.rail-col` を `display: contents` で解き、行き先だけを本文の上に折り返し（現在地は金の下線）、`footer.rail-foot` を本文の後ろへ回す（60 分で終了する注記も残す）。押せる要素は 44px 以上。`.rail-desc` を隠す（JS なし）。上部バー・サブナビは無い。
- **ここでできること**: 各行き先の見出しの直後の `p.page-lead`（`templates/ui/page_lead.html` を include。文言は辞書の `ui.lead.<nav>`）。notice の `lead` とは別の名前。
- **次にやること**: ホームの `#home-next` の `ol.next-list`（リンクの一覧）。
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
| `page_lead.html` | 渡す変数なし（`layout.lead()` が nav 名から文言を選ぶ。9 つの行き先の見出しの直後で include する） |
- **名前のリンク**: 表・一覧の中のリポジトリ名・種類名は `a.name-link`（墨の太字・hover で下線）。ボタンの形は操作と、単独の入口（「すべて見る」など）だけに使う。
- **別に動く面**: 文書の種類の表の中で、表の保存とは別に送る面（`.kind-template`・`.kind-delete`）は枠と `--soft` 地で区切り、ボタン名に範囲を書く（「このテンプレートだけ保存」）。
