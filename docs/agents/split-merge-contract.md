# 分割の許可が OFF の種類の統合

- 統合元（`ResolvedKind.merge_dir`）: CHANGELOG 以外で `allow_split` が false の種類だけが、上限の有無に関係なく持つ。明示の `split_dir`、無ければ `docs/<id>`（既定が機密パターン・他の種類の対象や分割先と重なるときは持たない。設定の無い README（`builtin_kind`）は機密パターンだけで判定する）。
- 候補: 統合元直下の追跡済みで安全な名前の `*.md`（`split_candidates` と同じ条件・件数）。組み込みの対象名 AGENTS・AGENTS.override・DESIGN・README・CHANGELOG（大小無視）は別の種類の文書なので除く。`kinds::is_merge_child` を候補・`Merging` 行・検査・削除で共通に使う。変更前（`before`）に同じ種類の親文書が 1 つも無い統合元は、中身を失わないよう許可パスから外す。
- 指示: `settings_frame` の `Merging` 行で、指す親文書（無ければルートに最も近い親文書）のその位置へ中身を移し、相対リンクを直し、案内を消し、ファイルを 0 バイトにするよう伝える（削除・改名・作成はさせない）。上限を超えそうなら分割せず文書内で縮めさせる（`Limits` 行と追い修正の文も同じ）。
- 削除: worker（追い修正を含む）が誤りなく終わり分割先の拒否も無いときだけ、Rust が許可パスの統合元（分割 ON の種類は分割先の直下。`kinds::is_removable_child`。次節）のうち、変更前に通常ファイルとしてあり、中身が空白だけ（先頭の BOM 1 つを除く。`kinds::is_blank` を検査と共通）になり、同じ種類の親文書のどれかが変わったものを削除し（空になった親フォルダーも消す）、同じ commit に入れる。
- 検査（`check_documents`）: 統合元に中身が残れば `UnmergedSplitFile`（宛先は許可パスで最も浅い同じ種類の親文書。`AGENTS.override.md` は宛先にしない。親が無ければ検査しない。読めないものは残りとみなす）、消えた・空の統合元への案内が残れば `StaleMergeLink`。どちらもソフト違反。統合元が消えたか空になったのに同じ種類の親文書がどれも変わっていなければハード違反（`maint.merge_parent_unchanged`、出力を破棄）。

## 分割 ON の種類の寄せ戻し

- 目的: 上限を上げたときなど、本体（親文書）に寄せた方がいい分割ファイルの中身を親へ戻す。任意で、戻さなくても違反にしない。上限の無い種類は対象外。
- 基準 `b` は `split_hint_percent`（0 のときは `DEFAULT_SPLIT_HINT_PERCENT` = 80。キーは足さない）。`kinds::merge_back_room` は、設定のあるすべての上限（`max_chars` / `max_bytes`）で `n * 100 <= 上限 * (b - 30)`（u128）のときだけ余裕を返す。天井は `b - 10` %。上限ごとの増やせる量は `floor(上限 * (b - 10) / 100) - n`（絶対値）。状態は持たない（開始が基準 - 30、天井が基準 - 10。早めの分割とは同時に出ない）。
- 指示: `settings_frame` の `Merging back` 行を、余裕のある親文書ごとに 1 行（`AGENTS.override.md` は対象外）。各分割ファイルの宛先は、それを案内する最も浅い親文書（`links_to_split_file`）、どれも案内しなければ最も浅い親文書（`merge_problems` の宛先と同じ規則）。宛先が余裕のある親のときだけ入れ、入れる分割ファイルが無ければ行を出さない。丸ごと戻せる候補（全上限で大きさが増やせる量以下）は大きさ付きで列挙する。戻した後に天井を超えても Rust は強制しない。
- 戻し方: 中身を案内の位置へ移し、相対リンクを直し、案内を消し、ファイルを 0 バイトにさせる（削除・改名はさせない）。`Split directory links` 行にも、空にして畳む手順を書く。
- 削除・検査: 統合の削除（`remove_merged_files`）と `maint.merge_parent_unchanged`（`merge_parent_unchanged`）は、統合元に加えて分割 ON の種類の分割先の直下（予約名を除く。`removable_kind_of`）も対象にする。親文書の判定から分割先の直下を除く。空・消えた分割ファイルへの案内が残れば `StaleMergeLink`、空の分割ファイルは `MissingSplitLink` にしない（[split-link-check.md](split-link-check.md)）。中身のある分割ファイルは `UnmergedSplitFile` にならない（統合元を持つ種類だけ）。
- 挙動の変更: 親文書を変えずに分割ファイルを空化・直接削除すると、中身が失われるためハード違反（`maint.merge_parent_unchanged`、出力を破棄）になる。以前は分割先の削除は検査されなかった。もとから空で案内が残っている分割ファイルも、`StaleMergeLink` の追い修正と削除の対象になる（挙動は変えない。失う中身は無い）。新規に作って空にしたファイル・利用者が変更中・未追跡・予約名のファイルは消さない。

## 大文字小文字の整列

- 保守の開始時（`poll_repository_reported`）に、git の `core.ignorecase` が true なら分割先・統合元を実在するフォルダーの大文字小文字へそろえる（`kinds::align_dir_cases`。正本は index のフォルダー名、index に無い階層は FS で補う。各階層で同名が無く大小違いがちょうど 1 つのときだけ置き換える）。既存の `Docs/` に `docs/<id>` で書くと git が `Docs/<id>` として登録し、`--literal-pathspecs` の commit が失敗するため。
- カスタム種類の `paths` も同じ開始時に揃える（`core.ignorecase` が true の場合だけ）。index にあるファイル（作業ツリーに無いものを含む）は index の綴り、無いファイルはフォルダー部分を index 正本、ファイル名を FS の実在の名前にする。CHANGELOG・カスタムの既存の文書（`kinds::other_scope`）も、同じ条件では index の綴りを対象のパスにする。
- 既定の名前（`README.md` など、CHANGELOG・カスタムの固定パス）で見つけた文書も実在の名前（`Readme.md` など）を対象のパスにする（`kinds::actual_file_path` / `align_path_case`）。同じ理由で status・add・commit が空振りするため。
