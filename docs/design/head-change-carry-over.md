# HEAD 変更と出力の引き継ぎ

- worker の実行中に HEAD かブランチが動いていたら、ハード違反でも出力を破棄せず `maint.head_changed_uncommitted` で止める（ready・held・位置は進めない）。`head_changed_checking`（確認中に HEAD が動いた）も `head_changed` の印を立てる。
- 公開の確認（commit 前）で `ls-remote` の先頭が開始時の `head` と違う場合は、`head_changed` の印を付けて次回へ回さず、同じ保守の中で次のどちらかに終わらせる（ローカルの HEAD が動かないので次回に回すと、リモートが進み続ける限り出力が作業ツリーに残り続けるため）。
  - 追いつく（A）: HEAD とブランチが開始時のまま、`head` がリモート先頭の祖先、`git diff --no-renames --name-only <head> <リモート先頭>` が記録（`before`）に載る許可文書の全パスと重ならないときだけ（worker が変えたパスだけでなく、変えていない許可文書も。追いついたあとの確認で「文書が変わった」になるため）、`git fetch --no-tags --refmap= <remote> <ref>` のあと `git merge --ff-only --no-autostash` でローカルを進め、記録の `head` と HEAD の期待値を新しい HEAD に直して（staged なら `index` も `write-tree` で取り直して）commit・push へ進む（`maint.remote_caught_up`）。`--refmap=` は追跡ブランチ（`origin/<branch>`）を動かさないため（動かすと、あとで失敗したときに poll が「upstream が処理対象の push と違う」と見て再開しなくなる）。`--no-autostash` は利用者の設定（`merge.autoStash`）で未コミットの編集が混ざらないため。merge は期限 120 秒の `git()` で、結果は HEAD で確かめる（post-merge の hook などで期限を超えても HEAD だけ進んだ状態を見落とさない）。hook を避ける `read-tree -m -u` ＋ `update-ref` は、衝突の判定を自前にする必要があり、`merge --ff-only` の「作業ツリーの変更と衝突したら何も動かさない」を失うため採らない。進めたあとにまたリモートが進んでいたら繰り返す（最大 `REMOTE_CATCH_UP_MAX` = 2 回）。各 git の前に残り時間を見る（足りなければ見送る。見送りでも出力は次の再開で公開まで進む）。
  - HEAD かブランチが動いていたら、追いつかず戻さずに `head_changed_checking` で止める（`CatchUp::Moved`。上の HEAD 変更の記録として扱う）。
  - 退避（出力は消さない）: 子孫でない（分岐・未送信の commit）、許可文書に触れる、`merge --ff-only` が作業ツリーの変更と衝突して通らない（ブランチは動かない）、上限を超えた、のいずれかなら、出力のパス（変わったパス）だけを `git stash push --include-untracked -m "Scriptura: maintenance output (<head 12 桁>)" -- <パス>` で退避する（対象は `git status --porcelain -z` で実在する変更に絞り、`--literal-pathspecs` で渡す（存在しないパス・glob に見えるパスを巻き込まない）。前後の `refs/stash` を比べて新しい記録を確かめ、対象が空なら stash せず完了にする（`maint.remote_advanced_no_changes`）。利用者の他のファイルの未コミットの編集は入らないが、同じ文書への編集は入る。現在の内容が記録の `after` と違うパスは `maint.remote_advanced_stashed_edited` で分けて知らせる。失敗したとき記録だけできていれば `maint.stash_incomplete` でその sha を知らせる。`staged` の記録も stash が index ごと退避する）。退避を確かめられたら（パスの `git status` が空）、記録を `discarded` つきの完了にして `maint.remote_advanced_stashed`（stash の名前と sha、パス）で知らせる（履歴は `rejected`、位置は進む）。stash が失敗したら完了にせず `maint.publish_failed`（operation=`stash`）で止める。追いつきの `merge` と載せ直しの `read-tree` が期限切れ・起動失敗（git の終了コードでない失敗）になったときは、結果が分からないので stash も載せ直しの断念もせず `maint.git_stuck`（`.git/index.lock` の有無つき）で止める（hook は止めない）。`update-ref` の失敗後に `read-tree` での戻しも失敗したときは、`diff --name-only` のパスを載せた `maint.rebase_rollback_failed` で止める。push 拒否後に `ls-remote` が失敗したときは、元の push のエラーを返す。追いつき・載せ直しをした回（`moved_from` あり）の処理済み位置は、再開しても開始時の push のままにする（間の bot の commit も次の保守の範囲に入る）。出力を戻して捨てる処理（`discard_outputs` など）は使わない（ハード違反の戻しだけが使う）。
  - commit のあとにリモートが進んでいた場合（push の拒否、または再開時の確認）は、保守の commit だけを載せ直す（`rebase_own_commit`）。条件は、HEAD が記録の `commit` でブランチも同じ、`commit` の親が記録の `head`、記録の `head` がリモート先頭の祖先、間の commit が許可文書に触れないこと。`git fetch --refmap=` のあと、`git merge-tree --write-tree <commit> <リモート先頭>`（git 2.38 以上。作業ツリーに触れずに木を作る）→ `commit-tree`（親はリモート先頭、メッセージは元の commit と同じ）→ `read-tree -m -u <旧 commit> <新 commit>`（作業ツリーと index を合わせる。利用者の他の編集は残り、衝突すれば何も動かさない）→ `update-ref <ブランチ> <新> <旧>`（古い commit との比較付き。失敗したら作業ツリーを戻す）。成功したら記録の `head` をリモート先頭、`commit` を新しい commit に更新し（`maint.remote_rebased`）、push を再試行する（`REMOTE_CATCH_UP_MAX` 回まで）。条件を満たさない・上限超え・`merge-tree` が使えない（古い git）ときは、commit を消さずに `maint.upstream_differs` で止める。
  - 再開: 記録の `head` はリモート先頭へ移るので、移る前の `head`（処理対象の push）を `moved_from` に残す。poll は、`push_pending` の再開（`own_pending`）を `head` か `moved_from` が処理対象の push と一致すれば許可し、追いついたあと commit 前に止まった記録（`head` がローカルの HEAD、`moved_from` が処理対象の push）も再開する。これがないと、追いついたあとの失敗で出力が作業ツリーに残り続ける。
- この記録（`head_changed` の印か、error が 9 言語いずれかの `maint.head_changed_uncommitted`）と、restricted で対象外の変更による違反の記録（`concurrent_suspect` の印）は、HEAD が進んだ次の保守で `discard_outputs` を呼ばず記録だけを捨てる（`maint.stale_head_changed_left`）。`after` には実行中の利用者の編集も入り、戻すと消えるため。ハード違反の破棄など他の記録は従来どおり戻す。

## 引き継ぎ（`carry_plan`）

次の保守は、期限の判定の後で、変わったパス全体について次をすべて満たすときだけ出力を引き継ぐ。欠ければ上の「記録だけを捨てる」になる。

1. 記録に `head_changed` の印がある（`concurrent_suspect` と旧記録は対象外）。
2. ブランチと送信先が同じで、記録の `head` が今の HEAD の祖先。
3. `git diff --no-renames` で、記録の `head` から今の HEAD までの commit が変わったパスに触れていない。
4. 変わったパスが `ignored_before` に無く、今のハッシュが記録の `after` と同じで、staged が無く、文書の候補に入っている。
5. 保守後と同じハード検査（`carry_passes_hard_check`。基点は今の HEAD）に違反しない（判定できなければ引き継がない）。

- 引き継いだ回は、`before` を前の記録の値、`after` を今のハッシュにし、publication 記録に `carried`（パスの配列）を足して `maint.head_changed_carried` で知らせる。2 回分の push の範囲と出力を 1 つの commit にまとめ、実行中に利用者が対象文書へ書いた未コミットの編集も入る（本人の承認済み）。
- 引き継いだパスは HEAD の内容へ戻さない。ハード違反と最初の起動の期限切れは、全パスを起動前の内容へ戻すか何も戻さないかのどちらか（`restore_all_or_none`。全パスで現在の内容が記録と一致し読めることを確かめ、欠けや書き込み失敗があれば全部残す。一部だけ戻すと節を移した本文を失うため）。`discard_outputs` は `carried` のある記録では何も戻さず変わったパスを返し、`discard_interrupted_outputs` も何もしない。
- 引き継いだ回でまた HEAD が動けば同じ条件で再び引き継ぐ。追い修正の前にも HEAD を確かめ、動いていれば止まる。実行中に HEAD を見て worker を強制終了はしない。
