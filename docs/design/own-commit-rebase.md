# push 拒否後の保守の commit の載せ直し

commit のあとにリモートが進んでいた場合（push の拒否、または再開時の確認）は、保守の commit だけを載せ直す（`rebase_own_commit`）。

- 条件: HEAD が記録の `commit` でブランチも同じ、`commit` の親が記録の `head`、記録の `head` がリモート先頭の祖先、間の commit が許可文書に触れない。
- 手順: `git fetch --refmap=` → `git merge-tree --write-tree <commit> <リモート先頭>`（git 2.38 以上。作業ツリーに触れない）→ `commit-tree`（親はリモート先頭、メッセージは元と同じ。元の commit のヘッダーに `gpgsig` / `gpgsig-sha256` があれば `-S` で署名し直し、署名に失敗したら無署名で続けず `maint.upstream_differs` で止める）→ `update-index -q --refresh`（更新時刻だけが違うファイルで `read-tree` が止まらないように）→ `read-tree -m -u <旧> <新>`（利用者の他の編集は残り、衝突すれば何も動かさない）→ `update-ref <ブランチ> <新> <旧>`（失敗したら作業ツリーを戻す）。
- 成功したら記録の `head` をリモート先頭、`commit` を新しい commit にし（`maint.remote_rebased`）、push を再試行する（`REMOTE_CATCH_UP_MAX` 回まで）。
- 条件を満たさない・上限超え・`merge-tree` が使えないときは、commit を消さず `maint.upstream_differs` で止める。
- `read-tree` が期限切れ・起動失敗なら `maint.git_stuck`。`update-ref` 失敗後の戻しも失敗したら、`diff --name-only` のパスを載せた `maint.rebase_rollback_failed` で止める。push 拒否後に `ls-remote` が失敗したら元の push のエラーを返す。

## 再開

記録の `head` はリモート先頭へ移るので、処理対象の push を `moved_from` に残す。poll は `push_pending` の再開（`own_pending`）を `head` か `moved_from` が処理対象の push と一致すれば許可し、追いついた後 commit 前に止まった記録も再開する（ないと出力が作業ツリーに残り続ける）。`moved_from` のある回の処理済み位置は開始時の push のままにする（間の bot の commit も次の保守の範囲に入る）。再開の中で初めて載せ直した回、利用者が載せ直された commit を自分で公開した回、間に hook が挟まった回も同じ。

push が 0 以外で終わっても、remote の先頭が保守の commit で push 先の URL が 1 つなら、送信できたものとして完了する。
