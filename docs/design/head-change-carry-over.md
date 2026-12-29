# HEAD 変更と出力の引き継ぎ

- worker の実行中に HEAD かブランチが動いていたら、ハード違反でも出力を破棄せず `maint.head_changed_uncommitted` で止める（ready・held・位置は進めない）。`head_changed_checking`（確認中に HEAD が動いた）も `head_changed` の印を立てる。
- 公開の確認でリモートだけが進んでいた場合は印を付けず、同じ保守の中で追いつくか退避する（[remote-catch-up.md](remote-catch-up.md)）。commit 後の push 拒否は保守の commit を載せ直す（[own-commit-rebase.md](own-commit-rebase.md)）。
- この記録（`head_changed` の印か、error が 9 言語いずれかの `maint.head_changed_uncommitted`）と、対象外の変更があった記録（restricted の違反、および bypass で同時作業として触れずに残した記録。どちらも `concurrent_suspect` の印が付く）、commit の前に対象文書が記録（`after`）から変わって止まった記録（同じ印が付く）は、HEAD が進んだ次の保守で `discard_outputs` を呼ばず記録だけを捨てる（`maint.stale_head_changed_left`）。`after` には実行中の利用者の編集も入り、戻すと消えるため。

## 引き継ぎ（`carry_plan`）

次の保守は、期限の判定の後で、変わったパス全体について次をすべて満たすときだけ出力を引き継ぐ。欠ければ記録だけを捨てる。

1. 記録に `head_changed` の印がある（`concurrent_suspect` と旧記録は対象外）。
2. ブランチと送信先が同じで、記録の `head` が今の HEAD の祖先。
3. `git diff --no-renames` で、記録の `head` から今の HEAD までの commit が変わったパスに触れていない。
4. 変わったパスが `ignored_before` に無く、今のハッシュが記録の `after` と同じで、staged が無く、文書の候補に入っている。
5. 保守後と同じハード検査（`carry_passes_hard_check`。基点は今の HEAD）に違反しない（判定できなければ引き継がない）。

- 引き継いだ回は、`before` を前の記録の値、`after` を今のハッシュにし、publication 記録に `carried`（パスの配列）を足して `maint.head_changed_carried` で知らせる。2 回分の push の範囲と出力を 1 つの commit にまとめ、実行中の利用者の未コミットの編集も入る（本人の承認済み）。
- 引き継いだパスは HEAD の内容へ戻さない。ハード違反と最初の起動の期限切れは、全パスを戻すか何も戻さないか（`restore_all_or_none`。一部だけ戻すと節を移した本文を失うため）。`discard_outputs` は `carried` のある記録では何も戻さず変わったパスを返し、`discard_interrupted_outputs` も何もしない。
- また HEAD が動けば同じ条件で再び引き継ぐ。追い修正の前にも HEAD を確かめ、動いていれば止まる。実行中に worker を強制終了はしない。

引き継ぎのある `worker_pending` の後で HEAD が進んだ回も、同じ条件で判定する。引き継ぎの無い記録を捨てる回（`staged`・`ready`・`worker_failed`・`worker_pending`）は、記録の種類と期限が来た種類の和で新しい保守を作る。
