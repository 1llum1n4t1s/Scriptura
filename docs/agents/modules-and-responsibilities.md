# 構成

- `src/maintenance.rs` … 保守の本体（push 検知・状態 DB・publications・worker・commit と push）。範囲は `config::Watch::skip_reason` と拡大の記録（`record_watch_expanded`）で判定する。`is_submodule` は hook と `run-now` が共有。
- `src/config.rs` … `config.toml` の読み書き、`[watch]` の純粋な判定（`resolve`。[watch-folders.md](../design/watch-folders.md)）、種類の型、schema 4 と旧形式の変換、`Revision` 照合つきの `update_in`。
- `src/kinds.rs` … 種類の定数表・`ResolvedKind`・検証・許可パス（`plan_documents`）・テンプレート検査・保守後検査（`limit_error`）・プロンプト断片。
- `src/timing.rs` … タイミング（`due_kinds`）と `kind_runs` 表。
- `src/queue.rs` … 保守待ちの列（`poll_queue`）の読み書きだけ。処理は `maintenance` の hook（[workflow.md](workflow.md)）。
- `src/runlog.rs` … 保守履歴（`maintenance_runs`）。`src/changelog.rs` … CHANGELOG の不変検査と起点・コミット・タグの収集。
- `src/activity.rs` … 実行中の保守の記録（feature `ui` 非依存。`self_identity`・`is_running`。[data-model.md](data-model.md)）。
- `src/ops.rs` … 設定の変更・読み取りの本体（`watch_add`・`watch_remove`・`set_excluded`・`set_branches`・`resume`、種類・worker・復元・run-now・docs・recover）。CLI と管理画面が共有する。`src/cli.rs` … CLI（`--json` は 1 オブジェクト）。
- `src/ui/` と `templates/ui/` … 管理画面（feature `ui`、既定で有効。axum + askama の SSR）。`guard.rs`（Host・Origin・Cookie・CSRF）、`confirm.rs`（二段階確認）、`handoff.rs`（更新後の引き継ぎ鍵）、`sessions.rs`（[resident-ui-sessions.md](resident-ui-sessions.md)）、`extract.rs`（パス・クエリの読み取りと、失敗時の画面）、`handlers.rs`・`read.rs`・`views.rs`、`tray.rs` と `tray/`（Windows は `Shell_NotifyIconW`、macOS は `NSStatusItem`）。
- `assets/` … 埋め込む資材（`ui/app.css`・`app.js`（CDN なし）、`ui/fonts/`（IBM Plex Sans JP。改変しない。版を替えたら配信 URL の版も変える）、`templates/changelog.md`、`icons/`）。
- `src/doctor.rs` … 診断（`--verify` の同梱物照合を含む）。`src/connect.rs` … `settings.json` への hook（PostToolUse・PostToolUseFailure・SessionStart）の登録・解除（旧 Stop hook も外す）。
- `src/app.rs` / `src/paths.rs` / `src/process.rs` … 導入・保存場所・子プロセスの期限。`src/app_update.rs` と `src/app_update/` … Setup（Velopack）版の更新・登録・ログオン・プロセス検出・署名者検証。
- `src/locale.rs` と `src/locales/` … 表示言語と 9 言語の辞書。`src/ui/locale.rs` … 管理画面の言語。
- `plugins/scriptura/` と `.claude-plugin/` … プラグイン（hook とスキル）。`xtask/` … 配布物の梱包。

## 管理画面（`src/ui/`）の決まり

- hook から独立させ、tokio は `ui::run` の中だけで初期化する。feature `ui` なしのビルドが通ること。
- サーバーはワーカー側、OS のメッセージループはメインスレッド。トレイは `tray::Control` 越しにだけサーバーへ触れる。
- 画面とルートは [api-reference.md](api-reference.md)、保護は [security.md](security.md)。
