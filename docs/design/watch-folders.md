# 監視フォルダー（`[watch]`）

リポジトリの登録は廃止した。保守の対象は、利用者の `config.toml` の `[watch]` が示すフォルダーの範囲で決まる。契約の正本は `src/config.rs`（`Watch`・`resolve`）と `tests/config.rs`・`tests/maintenance.rs`・`tests/ops.rs`。

## 設定

- `folders` … 監視するフォルダーの絶対パスの一覧。空・省略なら何もしない。
- `exclude` … 配下を含めて対象外にするフォルダー。一時停止の代わり（`pause` / `resume` は除外の追加・解除）。
- `branches` … 対象ブランチ。省略（空）なら `main` と `master`。
- `folders` と `exclude` は最大 64 件。相対パス・空の項目・正規化後の重複があれば設定全体を不正とし、何もしない（`config.watch_*`）。
- `defaults.documents`・`kinds`・`worker` は全リポジトリ共通で、リポジトリごとの文書・ブランチ・remote の一致確認・一時停止・`[enrollment]`（policy・owners）は持たない。

## 判定

- hook が受け取ったリポジトリのルート（canonicalize 済み）が、`folders` のどれかの配下（一致を含む）で、`exclude` のどれの配下でもなく、現在のブランチが対象ブランチのときだけ保守する。判定は `config::resolve`（I/O を持たない純粋関数）。`Config::with_canonical_watch` が `folders` / `exclude` を実在のパスへ正規化して渡す（存在しない項目は一致なし）。
- 配下の判定は区切り単位（`D:\Dev\a` は `D:\Dev\ab` を含まない）で、Windows は大文字小文字を区別しない。
- フォルダーを走査して Git リポジトリを探すことはしない。見るのは hook が受け取ったリポジトリだけ。サブモジュールは対象外（`maintenance::is_submodule` が親の作業ツリーの有無で判定する。hook と `run-now` が同じ関数を使う）。
- 監視外（`NotWatched`）・除外（`Excluded`）・対象外のブランチ（`BranchNotAllowed`）・サブモジュールは、通知も状態 DB の変更もなく見送る。`run-now` だけは理由を `ops.skip_*`（サブモジュールは `ops.skip_submodule`）で伝えて拒否する。

## 範囲の拡大の記録

- 範囲が広がる操作（フォルダーの追加・除外の解除・ブランチの追加・履歴の復元で範囲が広がるとき）は、保存の前に poll ロックの下で、拡大の記録 `{at, before}`（`at` は UNIX 秒、`before` は広がる前の範囲）を `poll_metadata.watch_expansions` へ足す（`maintenance::record_watch_expanded(before, after)`。`ops` の `record_expansion` が呼ぶ。ロックの順序は poll → 設定）。上限は 32 件で、古いものから捨てる。互換のため、最新の時刻を `watch_expanded_at` にも書く。範囲が狭まる操作・内容が変わらない操作は記録しない。
- hook の判定: push の時刻（reflog は整数秒）より後の最初の記録（`floor(at) > pushed_at`。拡大と同じ秒の中の push は拡大の後とみなす）を探し、その `before` で、そのリポジトリとブランチが範囲内だったかを見る（`Watch::skip_reason` は I/O を持たない純粋関数）。範囲外だった push と、範囲が不明な push だけを見送る（カーソルだけを現在の位置へ進める）。後の記録が無ければ通常どおり処理する。対象は、初見のリポジトリと、カーソルが拡大より前に最後に更新されたままでエラーの無い行だけ。単独の `watch_expanded_at`（`watch_expansions` の無い旧版が書いたもの）は「拡大前の範囲が不明」として、それより前の push を見送る。
- 手での設定編集: hook が最後に見た範囲を `poll_metadata.watch_seen` に保存する。次の hook で現在の範囲が広がっていて、それを覆う記録（最後に見た時刻より後の記録）が無ければ、(設定ファイルの更新時刻, 最後に見た範囲と現在の範囲の共通部分) を拡大として記録する。記録の時刻は、最後に見た時刻以上・現在時刻以下に収める（更新時刻が取れなければ現在時刻）。編集の後・hook より前の push を見送らないため。最後に見た範囲が無い初回は、範囲なし（`Watch::default()`）とみなして同じ比較をする（現在の範囲が空でなければ記録する）。`ops` 経由の記録も同じロックの下で `watch_seen` を更新する。
- ロックの中での読み直し: hook は poll ロックを取った後に設定を読み直し、方針（対象外・サブモジュール・ブランチ）・最後に見た範囲の照合・判定に、その読み直した範囲を使う（ロックを取る前に読んだ範囲は、他の操作が間に拡大を記録していて古いことがある）。読み直しが失敗・不正のときは、照合も保守もしない。読み直した範囲でこのリポジトリが対象外になったときは、自分の保守はしないが、ロックを持つ間に保守待ちの列は処理する。保守待ちの列の処理は、行ごとにロックの下で設定を読む。
- 既知の限界: 手編集で「除外してから戻す」は検知できない（除外中の push は戻した後に処理される）。記録が 32 件を超えると、古い記録より前の push は最古の記録の範囲で判定する。拡大かどうかはパスの文字列の比較なので、子フォルダーへの置き換えも拡大として記録される（見送る側に倒れる）。手編集の記録時刻は設定ファイルの更新時刻なので、手編集の後・hook より前に別の書き込み（範囲を狭める操作・worker 設定の保存など）で設定ファイルが更新されると記録が遅れ、その間の push を見送る。逆に、バックアップからの復元や同期ツールで更新時刻を古く保ったまま設定ファイルが置き換わると記録が早まり、最後に見た時刻（初回は下限なし）からその時刻までの範囲外の push を処理する。
- `run-now` は、利用者が今の状態で明示した操作なので、この判定をしない。
- 保守の実行中は poll ロックを待たずに取る（ロックを持つ間は worker が走るため）。範囲を広げる操作（フォルダーの追加・除外の解除・ブランチの追加・範囲が広がる復元）は、実行中だと `maint.busy` で断り、何も保存しない。保守が終わってからやり直す。範囲が狭まる操作はロックを使わないので、実行中でもできる。
- 状態 DB の版（1）は変えない。`poll_metadata` は既存の表で、キーを足すだけ。

## 旧形式の移行

- schema 1〜3・省略は旧形式で、読み込み時に schema 4 へ変換する。`[[repository]]`・`[enrollment]`・`[consent]`・`defaults.mode` は引き継がず捨て、`defaults`・`kinds`・`worker` など登録と無関係な部分は保つ。結果の `watch.folders` は空なので、利用者が追加するまで何もしない。
- 登録を移行しないのは利用者の決定。更新後に、`scriptura watch add --path <フォルダー>` か管理画面でフォルダーを追加する必要がある。
- 次の hook（または設定の変更）が 1 回だけ schema 4 で保存し、変更前の内容を `config-history/` へ退避する。捨てた登録の件数を 1 回通知する。hook が保存したときは `maint.legacy_migrated`、CLI の書き込み（`watch add` など・`pause` / `resume`）が先に保存したときは、その出力に 1 回だけ載せる（`ops` の書き込み結果 `WatchChanged.legacy`。JSON は `legacyMigrated{stopped,policyReset}`、人向けは `cli.legacy_migrated`）。管理画面は保存の前に `ui.warn.legacy` で知らせる。閲覧・`status`・`doctor` は書かない（`status` の `legacy`・`doctor` の `configLegacy` で知らせる）。
- 旧版のバイナリは schema 4 を新しい schema（`config.schema_newer`）として読み、Invalid として扱う。保守も設定の書き込みもせず、hook のたびに `maint.config_invalid_path` を通知する。プラグイン版と Setup 版を併用しているときは両方を更新する。

## 廃止したもの

- リポジトリの登録（`enable` / `disable`。実行すると `cli.registration_removed` で拒否する）・管理画面の登録・有効化・再有効化・解除・自動登録の方針。
- リポジトリ別の対象文書・ブランチ・remote の一致確認・一時停止（`paused`・`migrated_from`）・`[enrollment]`。
- 有効化時の起点の記録（`maintenance::baseline`・`PollOptions.baseline`。削除済み）。代わりに範囲の拡大の記録（`watch_expansions`）を使う。`enable` の remote・ブランチ・upstream の事前確認もなくなった。フォルダーの追加ではリポジトリを調べず、remote と upstream を持たず push を検出できないリポジトリは、hook が見送る。
- 設定ファイルが無い旧利用者へ自動で設定を作る移行。
- `status --json` の `repositories`・`policy`。代わりに `watch{folders,exclude,branches,effectiveBranches}`。`docs list --json` は、リポジトリが監視範囲かどうかを `watched` で返す。

## 診断・画面

- `doctor` は監視フォルダーと状態 DB の既知のルートを診断する。フォルダーが空なら警告（`doctor.watch_empty`）、存在しないフォルダーも警告（`doctor.watch_missing`）。
- 管理画面 `/repos` は範囲の編集と、状態 DB の既知のリポジトリの一覧。範囲が広がる操作は二段階確認。契約は [api-reference.md](../agents/api-reference.md)。
- `resume`（CLI・詳細画面の再開ボタン＝`from=view` 付きの `POST /repos/exclude/remove`）は `ops::resume` を通る。一覧画面の除外の解除と `watch exclude remove` は、その項目を外すだけ（`ops::set_excluded`）で、親の除外があっても断らない。リポジトリ自身の除外項目を外した後も、親フォルダーの除外の配下に残るとき（自身と親の両方で除外されている場合を含む）は、外しても対象外のままなので、親の除外のパスを示して断る（CLI は終了コード 1・`ops.resume_parent_excluded`、管理画面は 400 のエラー表示。詳細画面は再開ボタンの代わりに理由と親の除外のパスを出す。`ui.repo.excluded_by_parent`）。親の除外は `watch exclude remove --path <親>` か、一覧の除外の解除で外す。
- 設定の書き込みは `ops::watch_add` / `watch_remove` / `set_excluded` / `resume` / `set_branches` と `config::update_in` だけを通る。
