# hook と保守の起動・期限切れ

- 登録するのは PostToolUse（git push 直後。push のあとに後段が失敗したコマンドは PostToolUseFailure）と SessionStart（`startup|resume`。取りこぼしの回収）。PostToolUse・PostToolUseFailure は Bash・PowerShell ごとの項目に、`if` を 1 つ持つ hook（`Bash(* push*)`・`PowerShell(* push*)`）として置く。hook は Windows では exec form（`command` + `args: ["hook"]`）、macOS・Linux では shell form（`"<パス>" hook`）で置く。正本は `connect::desired_groups`（`REGISTERED_FORM`）・`connect::PUSH_RULES`、`hooks.json` との一致は `tests/plugin_layout.rs` が検査する。
- `handle_hook` は PostToolUse・PostToolUseFailure（同じ扱い）と SessionStart を処理する。旧登録の互換で Stop と UserPromptSubmit も受け付け、知らないイベント名は何もしない。Stop は新規登録せず、旧登録の検出・移行・解除のためだけに読む。
- PostToolUse は `payload_may_push` で、`push` の語を含まないコマンドを状態 DB・ロックに触れず終える。判定できない形は処理側に倒す（誤発火は無害）。
- hook はまず待たずに poll ロックを取る。取れなければ保守待ちの列へ登録してから、PostToolUse・PostToolUseFailure・SessionStart は `HOOK_LOCK_WAIT`（25 分）までロックを待つ。待っても取れなければ、行を残したまま `maint.queued_waiting` を 1 回知らせて返す。旧 Stop は登録だけして待たずに返し、UserPromptSubmit は登録も待ちもしない。
- hook の締め切り（`HOOK_TIMEOUT_SECS`）から公開の余裕（`PUBLISH_RESERVE_SECS`、300 秒）を引いた残りで worker の期限を抑える（`worker_budget`。ロックを待った時間も差し引く）。残りが 120 秒未満なら worker を起動せず次の hook へ見送る（新しい保守の記録・違反だけを直す再実行の記録・古い記録の破棄は、この判定のあとに行い、見送るときは記録を書かず作業ツリーも変えない。判定した値は worker の起動でそのまま使う）。期限を短くした回の期限切れ（`worker_budget_limited`）は、同じ HEAD でも次の hook で再試行する。公開の各 git（fetch・merge・rebase（載せ直し）・add・commit・push）の前にも 120 秒の残りを確かめ、足りなければ段階を変えずに見送る。run-now と管理画面は締め切りを持たない。
- **タイミング**: 種類ごとに `when`（`push` / `release` / `manual`）・`paths`・`min_interval_hours`（AND）。期限が来た種類だけを 1 回の worker で処理し、どれも期限前なら worker を起動せず処理済み位置だけを進める。絞った種類は publication 状態の `kinds` に記録し、再開はその集合で行う。種類ごとの状態は最終完了時刻（`kind_runs`）だけで、成功時（棄却は数えない）にだけ更新する。処理済み位置はリポジトリに 1 つで、最小間隔は「間隔が過ぎたあとの次の push」で評価する。`run-now` はタイミングを無視し、`--documents` で絞っても位置は進む。
- **更新適用中の印**（Setup 版の `app-update-applying.json`）: 適用中は hook・`run-now`・自動の確認を止める。書く・消す・見る規則は [update-applying-marker.md](../design/update-applying-marker.md)。
- **保守待ちの列**（`src/queue.rs`、`poll_queue` 表）: ロックを取れなかった push を、次にロックを取った hook が続けて処理する。行の更新・処理順・停止条件は [poll-queue.md](../design/poll-queue.md)。
- **期限切れ・中断・HEAD 変更**: 終了を確認できたタイムアウトと中断では、安全に戻せる出力だけを戻し、判定できないときや実行中に HEAD が動いたときは触らずに止める。詳細は [troubleshooting.md](troubleshooting.md)。
