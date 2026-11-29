# 中断・期限切れからの復旧

- **worker の期限切れ**: `process::capture` の `ErrorKind::TimedOut` は、終了・回収・pipe の読み切り・job の空きをすべて確認できたときだけで、これを確認できたタイムアウト（`WorkerFailure.confirmed`）とする（非 Windows の managed 実行は確認できたと扱わない）。
  - 最初の起動: 範囲外検査と `after` の記録のあと、変更前の生バイト列を `restore_checkpoint` で戻す（持てなければ `discard_outputs`）。戻せたパスだけ `after` を `before` に揃え、戻せなかったパスは `maint.timeout_restored_kept` に挙げる（利用者の変更として扱い、編集されていれば run-now は `changed_after_record` で止まる）。`worker_failed`（`worker_timed_out`）にする。
  - 確認できないタイムアウト: 何も戻さず `maint.timeout_stopped`。phase は `worker_running` のまま `worker_timed_out` だけ保存し、次は `worker_quiescence_error` を通ってから中断復旧する。
  - 同じ HEAD では hook は再起動せず、新しい push か run-now（force）で再試行する。
- **中断の書きかけ**: hook が kill されると publication が `worker_running` で残る。次の SessionStart・push で `worker_quiescence_error` が worker の残りを 15 秒の期限で数え（Windows は `pwsh`、無ければ Windows PowerShell の Win32_Process、非 Windows は `ps -A -ww -o args=` を `is_worker_command_line` で。条件式は `worker_command_filter()`。stop-review の `claude -p` は数えない）、判定できなければ `maint.quiescence_unknown` で見送る。そのあと `discard_interrupted_outputs` は、追い修正が書き始める前の中断に限り、(a) 記録の `head` が現在と同じ、(b) `before` の全キーで現在のハッシュが `after` と一致、(c) 変わったパスが `ignored_before`（配列）に無い、(d) 変わったパスに staged が無い、をすべて満たすときだけ `discard_outputs` で戻す（部分的に戻すと本文を失うため）。最初の起動中や追い修正が書き始めた後の出力は利用者の変更として残す。
- **公開の途中で止まった記録**（`publish_locked_with`）: commit・push の方向へは倒さず、触らずに知らせる。
  - `add`／`write-tree` の確定した失敗は `unstage_paths` で対象だけ HEAD へ戻し、`diff --cached` が空なら `ready` へ戻す。戻せなければ `committing` で `index_unrestored`（・`_from`）を記録し `maint.index_unrestored` で止め、利用者が unstage し HEAD も同じときだけ再開する。結果不明（`unconfirmed`）は `outcome_unknown` で再実行しない。
  - `staged` のまま HEAD が進んだら記録を破棄（`maint.stale_staged_left`。index・作業ツリー・ref に触れない）。HEAD が同じで unstage 済みなら `ready` から続け、stage が変わっていれば `maint.index_changed`。
  - commit 直後は `unverified_commit` を保存し、親・対象パス・内容の検査を通るまで `commit` を設定せず push しない（破棄時は `maint.stale_unverified_commit`）。
  - `push_pending` で commit を履歴で確かめられなければ `maint.sent_unprovable` で止める。HEAD が remote の先端と同じで commit を含まないと確かめられたときだけ諦め（`superseded`、`maint.pending_commit_superseded`）、処理済み位置を進めず新しい保守へ進む。
- **HEAD 変更を先に見る**: worker の実行中に HEAD かブランチが動いていたら、ハード違反でも出力を破棄せず `maint.head_changed_uncommitted` で止める（ready・held・位置は進めない）。
  - この記録（`head_changed` の印か、error が 9 言語いずれかの `maint.head_changed_uncommitted`）と、restricted で対象外の変更による違反の記録（`concurrent_suspect` の印）は、HEAD が進んだ次の保守で `discard_outputs` を呼ばず記録だけを捨てる（`maint.stale_head_changed_left`）。`after` には worker の実行中の利用者の編集も入り、戻すと消えるため。文書は作業ツリーに残り、新しい保守では編集対象から外れる。ハード違反の破棄など他の記録は従来どおり戻す。
- **許可文書以外の同時変更（bypass）**: worker の前後の作業ツリー比較（追い修正の回を含む）で許可文書以外が変わったら、利用者の同時作業とみなして保留する（`hold_concurrent_change`）。作業ツリー・index・HEAD に触れず、commit も破棄もしない。phase は `complete`、通知は `maint.concurrent_change_held`、履歴は `rejected`、種類の最終完了は記録しない。`worker_failed` や `ready`＋error にしない（再実行や次の破棄が利用者の編集を巻き込むため）。限界: 対象文書だけの同時変更は worker の出力と区別できない。
- 自動で抜けられない記録は、利用者が確かめて `scriptura recover` で消す（[manual-recovery.md](manual-recovery.md)）。
