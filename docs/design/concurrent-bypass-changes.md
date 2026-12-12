# 許可文書以外の同時変更（bypass）

worker の前後の作業ツリー比較（追い修正の回を含む）で許可文書以外が変わったら、利用者の同時作業とみなし、そのファイルには作業ツリーでも index でも触れない。

- 記録の `concurrent` に残して `maint.concurrent_change_left` で知らせ、`concurrent_suspect` の印を付ける。`concurrent` は検出した時点で保存するので、その後の失敗・期限切れでも残る。
- 文書の出力は保留せず、通常の公開（上限・`diff --check`・HEAD 変更・リモート先行の追いつき）を通し、`git commit --only -- <文書のパス>` で commit・push する。`--only` は利用者が別のファイルを stage していても commit に入れず、その stage も残す。一時 index より git 標準の経路で、他の commit と同じ確認（`diff-tree` のパス・内容の照合）をそのまま使える。
- pathspec は `--literal-pathspecs` で文字どおりに扱う（`B[1].md` が `B1.md` を巻き込まない）。`staged` の記録 `index` は出力のパスだけの `ls-files -s`（接頭辞 `ls:`。旧記録の木の sha は `write-tree` で比べる）なので、利用者が別のファイルを stage しても再開は止まらない。
- 公開の最終確認（`agents_layout_error`）で止まるときは、出力の stage を外して `ready` に戻す（差分は作業ツリーに残す）。
- 公開の確認・再開時（`ready`・`staged`）に対象文書が記録（`after`）と違っていたら、利用者が同じ文書を編集した可能性を否定できないので、`maint.changed_after_record` で止めず、出力のパスだけを stash に退避して `maint.concurrent_edit_stashed`（空なら `maint.concurrent_edit_no_changes`）で知らせる（`stash_for_advanced_remote` の `concurrent`、手順は [remote-catch-up.md](remote-catch-up.md)）。履歴は `rejected`。この経路は記録と違うことが前提なので、記録どおりなら捨てる分岐（[remote-catch-up.md](remote-catch-up.md)）の対象外で、常に stash する。
- restricted では対象外の変更は従来どおり違反。
- 限界: worker の実行中だけの同じ文書の編集は記録と一致するので出力と区別できず、そのまま commit に入る。
