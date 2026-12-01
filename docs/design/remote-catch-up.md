# リモートが先に進んだときの追いつきと退避

公開の確認（commit 前）で `ls-remote` の先頭が開始時の `head` と違う場合は、`head_changed` の印を付けて次回へ回さず、同じ保守の中で追いつくか退避するかで終わらせる（ローカルの HEAD は動かないので、次回へ回すとリモートが進み続ける限り出力が作業ツリーに残り続けるため）。

## 追いつく

- 条件: HEAD とブランチが開始時のまま、`head` がリモート先頭の祖先、`git diff --no-renames --name-only <head> <リモート先頭>` が記録（`before`）の許可文書の全パスと重ならない（worker が変えていない許可文書も含む。追いついた後の確認で「文書が変わった」になるため）。
- `git fetch --no-tags --refmap= <remote> <ref>` のあと `git merge --ff-only --no-autostash` で進め、記録の `head` と HEAD の期待値（staged なら `index` も `write-tree` で）を取り直して commit・push へ進む（`maint.remote_caught_up`）。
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
- `discard_outputs` は使わない（ハード違反の戻しだけが使う）。

commit 後に push が拒否された場合は [own-commit-rebase.md](own-commit-rebase.md)。
