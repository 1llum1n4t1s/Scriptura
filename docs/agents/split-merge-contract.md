# 分割の許可が OFF の種類の統合

- 統合元（`ResolvedKind.merge_dir`）: CHANGELOG 以外で `allow_split` が false の種類だけが、上限の有無に関係なく持つ。明示の `split_dir`、無ければ `docs/<id>`（既定が機密パターン・他の種類の対象や分割先と重なるときは持たない。設定の無い README（`builtin_kind`）は機密パターンだけで判定する）。
- 候補: 統合元直下の追跡済みで安全な名前の `*.md`（`split_candidates` と同じ条件・件数）。組み込みの対象名 AGENTS・AGENTS.override・DESIGN・README・CHANGELOG（大小無視）は別の種類の文書なので除く。`kinds::is_merge_child` を候補・`Merging` 行・検査・削除で共通に使う。変更前（`before`）に同じ種類の親文書が 1 つも無い統合元は、中身を失わないよう許可パスから外す。
- 指示: `settings_frame` の `Merging` 行で、指す親文書（無ければルートに最も近い親文書）のその位置へ中身を移し、相対リンクを直し、案内を消し、ファイルを 0 バイトにするよう伝える（削除・改名・作成はさせない）。上限を超えそうなら分割せず文書内で縮めさせる（`Limits` 行と追い修正の文も同じ）。
- 削除: worker（追い修正を含む）が誤りなく終わり分割先の拒否も無いときだけ、Rust が許可パスの統合元のうち、変更前に通常ファイルとしてあり、中身が空白だけ（先頭の BOM 1 つを除く。`kinds::is_blank` を検査と共通）になり、同じ種類の親文書のどれかが変わったものを削除し（空になった親フォルダーも消す）、同じ commit に入れる。
- 検査（`check_documents`）: 統合元に中身が残れば `UnmergedSplitFile`（宛先は許可パスで最も浅い同じ種類の親文書。`AGENTS.override.md` は宛先にしない。親が無ければ検査しない。読めないものは残りとみなす）、消えた・空の統合元への案内が残れば `StaleMergeLink`。どちらもソフト違反。統合元が消えたか空になったのに同じ種類の親文書がどれも変わっていなければハード違反（`maint.merge_parent_unchanged`、出力を破棄）。

## 大文字小文字の整列

- 保守の開始時（`poll_repository_reported`）に、git の `core.ignorecase` が true なら分割先・統合元を実在するフォルダーの大文字小文字へそろえる（`kinds::align_dir_cases`。正本は index のフォルダー名、index に無い階層は FS で補う。各階層で同名が無く大小違いがちょうど 1 つのときだけ置き換える）。既存の `Docs/` に `docs/<id>` で書くと git が `Docs/<id>` として登録し、`--literal-pathspecs` の commit が失敗するため。
- 既定の名前（`README.md` など、CHANGELOG・カスタムの固定パス）で見つけた文書も実在の名前（`Readme.md` など）を対象のパスにする（`kinds::actual_file_path` / `align_path_case`）。同じ理由で status・add・commit が空振りするため。
