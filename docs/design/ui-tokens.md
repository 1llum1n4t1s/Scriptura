# 管理画面の token と部品の使い分け

`assets/ui/app.css`・`templates/ui/` の共通部分です。値を直書きせず、ここの token と部品を使います。世界観は「漆と金粉」（ダークは黒漆、ライトは和紙と墨）。色は `:root` の色変数だけを使い、ダークの値は `:root[data-theme="dark"]` と `prefers-color-scheme: dark`（`data-theme="light"` 以外）の 2 か所に同じ値で書きます。金（`--gold`）は上の帯の現在地（2px の枠と `--bar-current` の面）と実行中のパネル・点だけで、選択・フォーカス・ボタンには使いません。リンク・チェック・フォーカス・進行の印は藍（`--accent`）で、警告の琥珀・失敗の朱・金と色相を分けます。影・光彩も使いません。書体は見出し・本文とも `--font-sans`（同梱の IBM Plex Sans JP。太さは 400 と 600 の 2 つだけで、500 は 400、700 は 600 で表示される）。帯と表の作りは [components-and-responsibilities.md](components-and-responsibilities.md)。

## token（`:root`）

| token | 使いどころ |
| --- | --- |
| `--radius-chip` / `-field` / `-control` / `-panel` / `-feature`（すべて 2px） | 印 / 入力欄・器 / 押せるもの / 面 / ダイアログ・実行中のパネル |
| `--radius-round` (50%) | 点・丸い印 |
| `--shadow-low`（なし） | 面の浮き。区切りは罫線だけ |
| `--font-sans` | 見出し・本文・部品のすべて（IBM Plex Sans JP。無い文字は OS の書体で補う） |
| `--font-mono` | コード・パス・数値の等幅（ほかの指定を書かない。中の和文は IBM Plex Sans JP） |
| `--ease-out` / `--pulse` | 遷移・完了の減速 / 実行中の点滅 |
| `--text-caption` / `-small` (12px)・`-label` (13px)・`-lead` (18px) | 補足 / 小さな値 / ナビ・ラベル / 山場の文字 |

640px のメディアクエリは直書きです。

## 面・枠・文字の色

| token | 使いどころ |
| --- | --- |
| `--bg` < `--paper` | ページの地 / パネル。地とパネルは明るさの比を 1.2 以上離す |
| `--input` / `--raised` / `--head` | 入力欄 / ボタン / 表の見出し・件数・タグ |
| `--line` | パネルと表の罫線（区切り） |
| `--control-line` | 入力欄・ボタン・タブの枠。隣の面と 3:1 以上にし、`--line` で代用しない |
| `--muted` | 補足・入力例・表の見出し。どの面の上でも 7:1 以上 |
| `--backdrop` | ダイアログの背景幕 |

色を変えるときは、文字 4.5:1・操作部品の枠 3:1 を両方の配色で確かめます。使えないボタンは破線の枠と `--muted` の文字です。

## 状態は 1 系統

状態クラスは `status-ok`・`status-warn`・`status-fail` だけで、`--state-ink` / `--state-bg` / `--state-line` を決めます。中立の値には付けません。操作の結果の通知は、成功が `status-ok`、できなかったときが `status-warn`、変更なしが中立です（`views::flash`）。理由の文字（`.error-text`）の朱は失敗だけで、棄却・保留・成功に付いた理由は墨です。Rust の `status_class` / `outcome_class` もこの名前を返します。

## 部品

- **notice**: `.notice`（中立は `--soft` 地に墨）＋状態クラス。強調は `lead`（2px の枠・大きな文字）、箇条書きは `dangers`。片側だけの線は使わない。
- **バッジ / タグ**: `.badge` は状態・結果、`.tag` は分類の中立の印で、統合しない。
- **ここでできること**: `p.page-lead`（`page_lead.html`、文言は `ui.lead.<nav>`）。**次にやること**: `#home-next` の `ol.next-list`。
- **戻る**: `class="back button small"`。**名前のリンク**: 表のリポジトリ名・種類名は `a.name-link`（藍の太字と下線）。ボタンの形は操作と単独の入口だけ。
- **確認**: 取り消しは `.confirm-cancel`、確定は `.primary` か `.confirm-run`。
- **別に動く面**: 種類の表の `.kind-template`・`.kind-delete` は枠と `--soft` 地で区切り、ボタン名に範囲を書く。
- **フォーカス**: `outline: 2px solid var(--accent)`（offset 3px）の 1 規則。アニメーションは `prefers-reduced-motion` で止める。

## 共通の include

askama の include は呼び出し側の変数を見るので、`{% let 名前 = 値 %}` で渡します。

| テンプレート | 渡す変数 |
| --- | --- |
| `status_badge.html` | `badge_class`、`badge_label`。枠付きの `.badge` は `status-warn` / `status-fail` だけで、正常・中立は `.state-quiet`（枠なしの文字。`status-ok` は緑の文字） |
| `error_badge.html` | `badge_label`（長いエラー文。折り返す） |
| `repo_link.html` | `link_href`（`Option`）、`link_title`、`link_name` |
| `run_row.html` | `r`、`show_repo` |
| `page_lead.html` | なし（`layout.lead()` が選ぶ） |
