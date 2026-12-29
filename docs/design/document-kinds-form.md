# 文書の種類の一覧フォーム（`POST /settings/document-kinds`）

種類の表は、種類ごとの上限（`max_chars` / `max_bytes`）・タイミング・`allow_split`・`split_hint_percent` をその場で編集でき、各行の下の「詳細設定」（`<details>`）で全項目も編集できる。表の末尾の新しい種類の行（欄名 `k.new.*`、目印 `k.new.row`）で追加もでき、`k.new.id` と自由入力の欄（guidance・paths・instructions・required_headings・template・split_dir・timing の paths）がすべて空なら追加せず、`k.new.id` が空で自由入力の欄に入力があれば `ui.error.id_required` の 400 で何も保存しない（初期値のまま送られる `max_chars` や選択欄は判定に使わない）。1 フォーム・1 保存（既存行の変更と追加は 1 回の書き込み）。欄名は既存の行が `k.<id>.<項目>`。

- 目印（その組があるときだけ読み、無い送信ではその組を元の値のまま保つ）: 行 `row`（無い種類は読まない）、`detail_field`（詳細設定）、`limits_field`、`allow_split_field`、`split_hint_field`。
- 表の欄: `max_chars`・`max_bytes`・`timing_when`（旧 `when`）・`allow_split`・`split_hint_percent`（旧 `split_hint`）。CHANGELOG の表の欄はタイミングだけ。
- 詳細設定の欄: `guidance`・`paths`（カスタム種類だけ）、`instructions`、`required_headings`、`language`、`create_if_missing`、`template_file`、`split_dir`（CHANGELOG 以外）、`timing_min_interval`、`timing_paths`。CHANGELOG だけ `cl_format`・`cl_release_tag`・`cl_on_release`・`cl_backfill`・`cl_backfill_max_releases`・`cl_backfill_max_commits`・`cl_skip_sites`（`skip_sites`。キー無し＝ON。OFF から ON は二段階確認）。詳細設定には、実際に効く値（読み取り専用）、テンプレートの中身の編集（`POST /templates/save`）、カスタム種類の削除（`POST /settings/documents/{id}/delete`）も置く。テンプレート保存と削除は別の form（`form=` 属性）で、表の未保存の変更は送らない。

## 目安と名前

- guidance・instructions・テンプレートの欄の文字数・バイト数の目安は、欄の `id` と `.counter[data-for]` で結び付ける（テンプレートの欄は別のフォームに属し、同じ `name` が行ごとにある）。目安は欄の説明（`aria-describedby`）として読み、1 文字ごとの通知はしない。検査はサーバーが行う。種類の id から作る要素の id は、種類の id に使えない `_` で区切る（`template_<id>`・`kind_name_<id>` など。`foo` と `foo-count` のような id でも重ならない）。
- 表の上限・タイミング・分割の欄は、`aria-labelledby` で種類名と欄名を結ぶ。

## 追加行

- `max_chars` の初期値は 3000。カスタム種類が 20 件（`kinds::MAX_CUSTOM_KINDS`）なら行を出さない。検査は旧追加画面と同じで、不正なら 400 で何も保存しない。

## 保存の規則

- 種類ごとの保存の規則（`allow_split`・`timing_when` は既定と同じ値を未設定に戻し、`split_hint_percent` の「既定」は手書きの 80 も含めてキーを消す。組み込みで全項目が既定なら定義ごと削除）を `ops::edit` で 1 回に当て、結果が今と同じ種類は書かない。
- 上限は種類ごとにだけ設定する（「すべての文書に共通の設定」に上限の欄は無い）。
- 選択肢外の値、または 1 行でも不正な値は、種類名つきの 400 で何も保存しない。更新前の画面の送信（`row` があるのに `timing_when` が無い、または旧欄名 `when`・`split_hint` がある）も「画面を読み込み直す」旨の 400 で断る。
- 変更の判定は正規化した値（前後の空白・末尾の改行・CRLF の整理、既定と同じ値の未設定化）で比べる。そのため変更していない行でも、手書きの空白・改行・既定と同じ値が正規化されて書き換わり、変更履歴が 1 件増えることがある（データの消失ではない）。
