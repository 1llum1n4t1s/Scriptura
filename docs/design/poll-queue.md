# 保守待ちの列（`poll_queue`）

`src/queue.rs`、状態 DB の `poll_queue` 表。ロックを取れなかった push を、次にロックを取った hook が続けて処理するための印。`CREATE TABLE IF NOT EXISTS` で足し、表を作れなくても保守は止めない。

- 行はリポジトリごとに 1 つ（鍵は正規化した `repo_root`）。登録のたびに上書きして `generation` を 1 増やし、`enqueued_at` と `attempts` は保つ。ほかの列は `waiter_pid`・`waiter_started`・`deadline_at`・`updated_at`・`last_message`。待つ登録は待ち手（PID と開始時刻）と締め切りを差し替え、待たない登録（旧 Stop）と識別値が取れないときは既存の値を保つ。
- ロックを持った hook は自分のリポジトリを先に処理し、保守を始めた時点の `generation` 以下の自分の行を消す。そのあと列を古い順に処理する（`drain_queue`）。行ごとに `attempts` を 1 増やし、設定を読み直して処理し、結果を `maint.queued_result` で知らせる。締め切りは自分のものを使い、延ばさない。自分の処理が失敗（Err）しても列は処理し、列の通知があれば `maint.hook_internal_error` と一緒に知らせる（通知が無ければ Err のまま返す）。
- 行を消すのは `generation` が取り出した時と同じときだけ。同じ（リポジトリ, `generation`）は 1 プロセスで 1 回だけ処理する。
- 列の処理をやめる: `worker_budget` の残りが足りない。worker の期限が縮む状況で、生きている待ち手の締め切りが自分より後なら、その行だけ飛ばして任せる。
- 見送った回（`PollReport.postponed`。`hook_budget_postponed`・公開の見送り・期限を縮めた worker の期限切れ）は行を残し `last_message` だけ更新する。
- 設定が壊れている・フォルダーが無い行は残して `maint.queue_row_kept` を記録する。設定が無い・監視外・除外・対象外のブランチ・サブモジュール（と判定できない）行は消す。`attempts` が 3（`MAX_ATTEMPTS`）以上の行は他のリポジトリの hook では処理しない。24 時間（`STALE_SECS`）より古い行は掃除する。
- `run-now` はロックが取れなければ `maint.busy` で拒否し、登録しない。成功したら開始前に読んだ `generation` 以下の自分の行を消し、他のリポジトリの行は処理しない。
- 常駐の管理画面は `queue::load` で読むだけ（DB・表が無ければ作らない）。
- 無限に続かない: 自分の push では hook は起きず、worker の中の hook は `WORKER_ENV` で止まる。同じ世代は 1 回だけ処理し、締め切りでも止まる。
