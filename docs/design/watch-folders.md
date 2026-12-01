# 監視フォルダー（`[watch]`）

リポジトリの登録は廃止し、保守の対象は `config.toml` の `[watch]` の範囲で決まる。契約の正本は `src/config.rs`（`Watch`・`resolve`）と `tests/config.rs`・`tests/maintenance.rs`・`tests/ops.rs`。

## 設定と判定

- `folders`（監視する絶対パス。空なら何もしない）・`exclude`（配下ごと対象外。`pause` / `resume` は除外の追加・解除）・`branches`（空なら `main` と `master`）。`folders` / `exclude` は最大 64 件で、相対パス・空の項目・正規化後の重複があれば設定全体を不正とする。文書・種類・worker の設定は全リポジトリ共通。
- hook が受け取ったルートが `folders` の配下（一致を含む、区切り単位、Windows は大文字小文字を区別しない）で、`exclude` の配下でなく、対象ブランチのときだけ保守する。判定は純粋関数 `config::resolve`、正規化は `Config::with_canonical_watch`（存在しない項目は一致なし）。フォルダーは走査しない。サブモジュール（`maintenance::is_submodule`）は対象外。
- 対象外は通知も状態 DB の変更もなく見送る。`run-now` だけは `ops.skip_*` で理由を伝えて拒否する。

## 範囲の拡大の記録

- 範囲が広がる操作（追加・除外の解除・ブランチの追加・範囲が広がる復元）は、保存前に poll ロックの下で `{at, before}` を `poll_metadata.watch_expansions`（上限 32 件。最新の時刻は互換で `watch_expanded_at` にも）へ足す（`maintenance::record_watch_expanded`。ロックの順序は poll → 設定）。保守の実行中は `maint.busy` で断る。狭める操作はロックを使わない。
- hook は push の時刻より後の最初の記録（`floor(at) > pushed_at`）の `before` で範囲内だったかを見て、範囲外・不明の push だけをカーソルを進めて見送る（`Watch::skip_reason`）。旧版が書いた単独の `watch_expanded_at` は「不明」とみなす。`run-now` は判定しない。
- 手編集は、hook が最後に見た範囲（`poll_metadata.watch_seen`。初回は範囲なし）との差を、設定ファイルの更新時刻（最後に見た時刻以上・現在時刻以下）で記録して補う。
- hook はロックの中で設定を読み直して判定する（失敗・不正なら何もしない）。自分が対象外でも保守待ちの列は処理する。状態 DB の版は 1 のまま。
- 限界: 手編集の「除外して戻す」は検知できない。記録が 32 件を超えると古い push は最古の記録で判定する。更新時刻がずれると記録が早まる・遅れる。遅れると、その間の push を範囲外とみなして見送る。早まると、最後に見た時刻（初回は下限なし）からその時刻までの範囲外の push を処理する。

## 旧形式の移行

- schema 1〜3 は読み込み時に 4 へ変換し、登録（`[[repository]]`・`[enrollment]`・`[consent]`・`defaults.mode`）は捨てる（利用者の決定）。`watch.folders` は空なので、`scriptura watch add` か管理画面で追加するまで何もしない。
- 次の hook か CLI の書き込みが 1 回だけ保存し、捨てた件数を通知する（`maint.legacy_migrated`・`WatchChanged.legacy`・管理画面は `ui.warn.legacy`）。旧版のバイナリは schema 4 を `config.schema_newer` で Invalid とし、何もしない。
- `enable` / `disable` は `cli.registration_removed` で拒否する。`status --json` は `watch{folders,exclude,branches,effectiveBranches}` を返す。

## 再開と診断

- `resume`（CLI・詳細画面の再開）は `ops::resume` を通り、親フォルダーの除外の配下に残るなら親のパスを示して断る（`ops.resume_parent_excluded`・`ui.repo.excluded_by_parent`）。一覧の除外の解除は項目を外すだけ（`ops::set_excluded`）。
- `doctor` はフォルダーが空・存在しないときに警告する（`doctor.watch_empty`・`doctor.watch_missing`）。画面は [api-reference.md](../agents/api-reference.md)。
