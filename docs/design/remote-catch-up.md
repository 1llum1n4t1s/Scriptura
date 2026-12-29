# リモートが先に進んだときの追いつきと退避

公開の確認（commit 前）で `ls-remote` の先頭が開始時の `head` と違う場合は、`head_changed` の印を付けて次回へ回さず、同じ保守の中で追いつくか退避するかで終わらせる（ローカルの HEAD は動かないので、次回へ回すとリモートが進み続ける限り出力が作業ツリーに残り続けるため）。

## 追いつく

- 条件: HEAD とブランチが開始時のまま、`head` がリモート先頭の祖先、`git diff --no-renames --name-only <head> <リモート先頭>` が記録（`before`）の許可文書の全パスと重ならない（worker が変えていない許可文書も含む。追いついた後の確認で「文書が変わった」になるため）。
- `git fetch --no-tags --refmap= <remote> <ref>` のあと `git merge --ff-only --no-autostash` で進め、記録の `head` と HEAD の期待値を取り直して commit・push へ進む（`maint.remote_caught_up`）。staged の `index` は取り直さない（追いつきは出力のパスに触れず、取り直すと間に入った利用者の stage を自分のものとして記録するため）。旧形式（木の sha）の記録は、追いつく前の照合の直後に `ls:` 形式へ替える。
  - `--refmap=` は追跡ブランチを動かさない（動かすと、後で失敗したとき poll が再開しなくなる）。`--no-autostash` は `merge.autoStash` で未コミットの編集が混ざるのを防ぐ。
  - merge は期限 120 秒の `git()` で、結果は HEAD で確かめる（post-merge の hook で期限を超えても HEAD だけ進んだ状態を見落とさない）。`read-tree -m -u` ＋ `update-ref` は、`merge --ff-only` の「衝突したら何も動かさない」を失うため採らない。
- 進めた後にまたリモートが進んでいたら繰り返す（最大 `REMOTE_CATCH_UP_MAX` = 2 回）。各 git の前に残り時間を見て、足りなければ見送る（出力は次の再開で公開まで進む）。
- HEAD かブランチが動いていたら、追いつかず戻さず `head_changed_checking` で止める（`CatchUp::Moved`）。

## 退避（出力は消さない）

- 対象: 分岐・未送信の commit、許可文書に触れる、`merge --ff-only` が作業ツリーの変更と衝突する、上限超え。
- 出力のパスだけを `git stash push --include-untracked -m "Scriptura: maintenance output (<head 12 桁>)" --literal-pathspecs -- <パス>` で退避する。対象は `git status --porcelain -z` で実在する変更に絞り、前後の `refs/stash` を比べて新しい記録を確かめる。対象が空なら stash せず完了（`maint.remote_advanced_no_changes`）。
- 同じ文書への利用者の編集は入る（他のファイルは入らない）。現在の内容が `after` と違うパスは `maint.remote_advanced_stashed_edited` で分けて知らせる。staged も index ごと退避する。
- 確かめられたら（パスの `git status` が空）`discarded` つきの完了にし、`maint.remote_advanced_stashed`（stash の名前・sha・パス）で知らせる。履歴は `rejected`、位置は進む。
- stash が失敗したら完了にせず `maint.publish_failed`（operation=`stash`）。記録だけできていれば `maint.stash_incomplete` で sha を知らせる。
- `merge` が期限切れ・起動失敗なら結果が分からないので、stash せず `maint.git_stuck`（`.git/index.lock` の有無つき）で止める。
- 記録と一致すれば stash せず捨てる: 退避する全パスの現在の内容が `after` と一致し（`maint.remote_advanced_stashed_edited` を出す比較と同じ。読めなければ不一致）、index が HEAD のままか作業ツリーと同じ（staged で変更なし）で、HEAD の内容（改行の変換後でもよい）が `before` と同じなら、次の push で作り直すので使われない stash を溜めないよう、出力のパスだけを変更前へ戻す（追跡済みは `git restore --source=HEAD --staged --worktree` を literal pathspec で。改行の変換で合わなければ HEAD の blob をそのまま書く。変更前に無い新規は index と実体を消す。`index_consistent_with_worktree` / `head_matches_before` / `discard_recorded_output`）。実行中の同時編集は記録との一致だけでは区別できないので「利用者の編集が無い」とは断定せず、`maint.remote_advanced_discarded` は「記録と一致した」と知らせる。パスの `git status` が空になったら `discarded` つきの完了にする（履歴は `rejected`、位置は進む）。戻せなければ完了にせず `maint.publish_failed`（operation=`restore`）。次のどれかなら常に stash のまま: 1 パスでも記録と違う・判定できない、同時編集の疑い（`concurrent`、記録の `concurrent` / `concurrent_suspect`。[concurrent-bypass-changes.md](concurrent-bypass-changes.md)）、引き継ぎのある回（`carried`。[head-change-carry-over.md](head-change-carry-over.md) の「引き継いだパスは HEAD の内容へ戻さない」）、HEAD の内容が `before` と違う。
- `discard_outputs` は使わない（ハード違反の戻しだけが使う）。

commit 後に push が拒否された場合は [own-commit-rebase.md](own-commit-rebase.md)。
