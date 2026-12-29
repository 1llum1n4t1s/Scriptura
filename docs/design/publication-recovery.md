# 公開の途中で止まった記録の復旧

`publish_locked_with` は commit・push の方向へは倒さず、触らずに知らせる。

- `add` と `commit` の直前に、別の git が `index.lock` を持っていれば 0.5 秒おきに最大 6 回（約 3 秒）待つ（`wait_for_index_lock`）。待った後に HEAD・ブランチ・文書が記録のままかを確かめ（`moved_since_record`。続けて、add の前は出力のパスに stage が無いこと、commit の前は index が記録どおりであることも確かめ、違えば `maint.staged_elsewhere`／`maint.index_changed` で止める）、動いていれば commit せずに止める（自分が stage した内容のままなら stage を戻す。利用者が stage し直していれば触らない。文書が書き換わっていたら、再開時の `maint.changed_after_record` と同じく `concurrent_suspect` を付け、後の回が残りの出力を破棄しない）。index.lock を取るほかの git（出力の破棄の `restore`、追いつきの `merge`、退避の `stash`、記録どおりの出力を捨てる `restore`／`rm --cached`、載せ直しの `read-tree`、stage を戻す `reset`）の前も同じく待ち、待った後の状態（HEAD・ブランチ・対象パスの内容）を確かめてから操作する。失敗した git はやり直さない（commit の hook や署名を繰り返さないため）。終了コードの無い終了は結果不明として扱う。`maint.publish_failed` には操作名と git の終了コードを出す。
- `add`／`write-tree` の確定した失敗は `unstage_failed_add` で、自分が stage したパス（index が作業ツリーの出力と `git diff` で同じ）だけ HEAD へ戻し、`ready` へ戻す。作業ツリーが記録の出力でなければ触らない。利用者が同時に stage した内容は消さず、次の回に `maint.staged_elsewhere` で止まる。戻せなければ `committing` で `index_unrestored`（・`_from`）を記録し `maint.index_unrestored` で止め、利用者が unstage し HEAD も同じときだけ再開する。結果不明（`unconfirmed`）は `outcome_unknown` で再実行しない。
- `staged` のまま HEAD が進んだら記録を破棄（`maint.stale_staged_left`。index・作業ツリー・ref に触れない）。HEAD が同じで unstage 済みなら `ready` から続け、stage が変わっていれば `maint.index_changed`。
- commit 直後は `unverified_commit` を保存し、親・対象パス・内容の検査を通るまで `commit` を設定せず push しない（破棄時は `maint.stale_unverified_commit`）。
- `push_pending` で commit を履歴で確かめられなければ `maint.sent_unprovable` で止める。HEAD が remote の先端と同じで commit を含まないと確かめられたときだけ諦め（`superseded`、`maint.pending_commit_superseded`）、処理済み位置を進めず新しい保守へ進む。
- 改行の変換（autocrlf など）で git の差分に出ない追跡文書は commit の対象から外し、残りが無ければ commit せずに完了する。差分を取得できなければ外さない。
