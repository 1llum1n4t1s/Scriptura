# 文書の種類の一覧フォーム（`POST /settings/document-kinds`）

種類の表は、種類ごとの上限（`max_chars` / `max_bytes`）・タイミング・`allow_split`・`split_hint_percent` をその場で編集でき、各行の下の「詳細設定」（`<details>`）で種類ごとの画面と同じ全項目も編集できる。1 フォーム・1 保存。欄名はすべて `k.<id>.<項目>`。

- 目印（その組があるときだけ読み、無い送信ではその組を元の値のまま保つ）: 行 `row`（無い種類は読まない）、`detail_field`（詳細設定）、`limits_field`、`allow_split_field`、`split_hint_field`。
- 表の欄: `max_chars`・`max_bytes`・`timing_when`（旧 `when`）・`allow_split`・`split_hint_percent`（旧 `split_hint`）。CHANGELOG の表の欄はタイミングだけ。
- 詳細設定の欄: `guidance`・`paths`（カスタム種類だけ）、`instructions`、`required_headings`、`language`、`create_if_missing`、`template_file`、`split_dir`（CHANGELOG 以外）、`timing_min_interval`、`timing_paths`。CHANGELOG だけ `cl_format`・`cl_release_tag`・`cl_on_release`・`cl_backfill`・`cl_backfill_max_releases`・`cl_backfill_max_commits`。テンプレートの中身の編集は種類ごとの画面だけ。

## 保存の規則

- `kind_save` と同じ規則（`allow_split`・`timing_when` は既定と同じ値を未設定に戻し、`split_hint_percent` の「既定」は手書きの 80 も含めてキーを消す。組み込みで全項目が既定なら定義ごと削除）を `ops::edit` で 1 回に当て、結果が今と同じ種類は書かない。
- `[defaults]` の全体の上限があるときは、上限のセルに実効値と注記を添える。
- 選択肢外の値、または 1 行でも不正な値は、種類名つきの 400 で何も保存しない。更新前の画面の送信（`row` があるのに `timing_when` が無い、または旧欄名 `when`・`split_hint` がある）も「画面を読み込み直す」旨の 400 で断る。
- 変更の判定は正規化した値（前後の空白・末尾の改行・CRLF の整理、既定と同じ値の未設定化）で比べる。そのため変更していない行でも、手書きの空白・改行・既定と同じ値が正規化されて書き換わり、変更履歴が 1 件増えることがある（データの消失ではない）。
