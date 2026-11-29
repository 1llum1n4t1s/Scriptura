# 手動の復旧（`scriptura recover`）

`scriptura recover --repo <path> [--apply] [--json]` は、fail-closed で止まった記録（結果不明の commit・push、index を戻せなかった、中断の原因を特定できない、など）から、利用者が状態を確かめたうえで抜けるための CLI。管理画面のボタンとプラグインのスキルは無い。

- `--repo` は必須（preview も。省くと cwd にリポジトリがあっても exit 1。`disable` と同じ）。設定を読まないので、未登録・停止中のリポジトリにも使える。
- `--apply` なしは表示だけで何も書かない: 段階（phase）・エラー・関係するコミット・変わった文書・index に残ったパス・中断した worker の終了確認・記録の `head` といまの HEAD。`--apply` が拒否される条件のときは、その理由を表示する（exit 0）。記録が無い・空・完了済みなら「記録はありません」で exit 0（ロックファイルも作らない）。段階が無いのに他のキーがある記録は未知の段階とする（`--json` の `phase` は `(none)`、人向けは辞書の訳語）。
- `--apply` は記録だけを消す（`complete` にする）。作業ツリー・index・コミット・ref・remote・設定・カーソルは変えず、commit・add・push を再実行しない。残ったコミットや stage は利用者が先に片付ける。
- exit 1 で拒否し何も消さない: 中断した worker がまだ動いている、別の保守が実行中（ロック中）、更新の適用中、未知の段階の記録（新しい版が書いたもの）。
- worker の終了を確認できない環境（`pwsh`・`ps` が使えない）では、`--apply` を利用者の確認とみなして消し、表示時に注意を出す。
- 消した後は次の push か `run-now` から、同じ push を新しい保守として再開する。ただし Scriptura のコミットで HEAD が upstream より先に進んだまま止まった記録（`push_pending` の未送信、`committing` の結果不明、`staged` の `unverified_commit`）は、HEAD が upstream と違う間は保守が黙って何もしない。利用者が push するか戻してから再開する（`recordHead`・`currentHead` で確かめる）。
- `--json`: `ok`・`repo`・`phase`・`error`・`commits`（`kind`・`sha`）・`changedPaths`・`indexPaths`・`workerCheck`・`recordHead`・`currentHead`（取れなければ null）・`applied`・`message`。
