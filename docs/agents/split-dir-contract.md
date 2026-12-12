# 分割先（`split_dir`）の契約

- 分割の許可（`[kinds.<id>] allow_split`、`KindSettings.allow_split: Option<bool>`）: 省略時は README だけ false、AGENTS・DESIGN・カスタム種類は true。CHANGELOG に書くと拒否する（`kinds.allow_split_changelog`。分割先も統合元も持たない）。1.0.21 以前では未知キーとして何もしない。`ResolvedKind.split_dir` は `allow_split` が true で上限（`max_chars` / `max_bytes`）を持つ種類だけが持つ（明示の `split_dir`、無ければ `docs/<id>`）。
- OFF の種類は、既存の分割ファイルを親文書へ統合して削除する（[split-merge-contract.md](split-merge-contract.md)）。分割先・統合元・文書名の大文字小文字の扱いも同じファイルにある。
- 候補（`kinds::split_candidates`）: 分割先直下の追跡済みで安全な名前の `*.md` だけ（`section-NN.md` も編集でき、件数に数える）。新規ファイル名は worker が内容に合わせて付ける（理由は DESIGN.md）。
- 名前（`kinds::split_file_name_ok`）: 直下のみ、拡張子は小文字の `.md`、拡張子前は ASCII 小文字・数字・`-` の 3〜40 文字で先頭は英字、`-` は末尾・連続不可。`agents` / `design` / `readme` / `changelog`・Windows の予約名・`-` で区切った部分がすべて数字か仮置き語（`section`・`part`・`details`・`misc` など）の名前は不可。重複は大小無視で判定する。
- 新規作成の許可（`kinds::split_grant`）: 分割先がリンクでない安全なパスで、無視対象でなく、直下の `.md` がすべて編集を許した追跡済みの未変更ファイルで、件数が 1 種類 20 件（`MAX_SPLIT_FILES`、既存と新規の合計）未満のときだけ。
- 公開の状態の `split_dirs` に分割先・既存エントリ・許可を記録し、`restricted` は許可と残り件数がある分割先ごとに `Edit(./<dir>/*.md)` を足す。記録のない古い状態では新規作成を許さない。同じ HEAD の再試行では起動前に取り直し、条件を欠いた分割先（失敗した worker の受理済みファイルが未追跡で残る場合を含む）は新規作成不可にする。
- 検査（`kinds::new_split_entries`）は、worker が正常終了・終了を確認できた期限切れ・失敗で終わるたびに全体比較より前に行う（確認できない期限切れと中断では行わない）。受理した新規ファイルは許可パス・`before` / `after`（null）・checkpoint へ足してすぐ保存する。Git の無視対象（または確かめられない）新規ファイルは拒否する。
- 違反: 許可した分割先ではフォルダー・リンク・`.md` 以外・名前違反・件数超過、許可していない分割先では `.md`。権限モードに関係なく `worker_failed` にし、commit せず、ファイルは消さない。指紋は `path_fingerprint`（`split:` 印）。解除は内容の削除・変更だけ（`git add` では解除されない）で、同じ HEAD では解除まで再実行しない。新しい push では記録を作り直す。
- 期限切れと拒否が重なったら checkpoint へ戻し、通知に `maint.split_name_invalid_no_retry`、追い修正の通知は `maint.fixup_timeout_reverted` にし、`worker_failed`・`worker_timed_out` で止める（同じ HEAD では自動で再実行しない）。
- 読み込み: 編集できる既存の分割ファイルがあれば、`Splitting` 行で親文書の一部として扱うよう伝える（大きさに関係なく push に関係するものを読み、古い記述を直し、同じ記載指針を当てる）。直下の各 `.md` は親文書から相対パスで案内する（[split-link-check.md](split-link-check.md)）。
- 早めの分割（`kinds::size_stage`）: 割合は `[kinds.<id>] split_hint_percent`（50・60・70・80・90、0 は提案しない、省略は 80 の `DEFAULT_SPLIT_HINT_PERCENT`、ほかは `kinds.split_hint_percent` で拒否。CHANGELOG には効かない。1.0.22 以前では未知キー）。`max_chars` か `max_bytes` の一方でも割合を超え（`n * 100 > 上限 * 割合`、u128。`SizeStage::OverHint`）上限未満なら `Early split` 行で検討を伝える（違反ではない）。上限ちょうど（`AtLimit`）と超過は `Splitting` 行だけ。`split_dir` を持たない種類と分割先へ何も置けない状態では出さない。
- 寄せ戻し（`kinds::merge_back_room`）: 親文書が基準（`split_hint_percent`、0 は 80）の 30 ポイント以下なら、既存の分割ファイルの中身を親へ戻すよう `Merging back` 行で伝える（任意。式・天井・宛先・削除は [split-merge-contract.md](split-merge-contract.md)）。
- 起動前の一覧に無いファイルは worker 作と区別できないため、保守中は分割先へファイルを置かない。
