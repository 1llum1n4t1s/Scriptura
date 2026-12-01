# Repository guidance

Scriptura は、利用者が指定した監視フォルダーの配下のリポジトリへの push 後に `AGENTS.md` / `DESIGN.md` / `README.md`（オプトインで `CHANGELOG.md` とカスタム種類）を保守する単独アプリです。既定は安全側に倒します。

## 全作業に共通の規則

- 実装は Rust です。OS 連携の `windows-sys` 以外の依存を増やさず、Node.js・Python に戻しません。
- 設定は利用者側の `config.toml` と、同じフォルダーの `templates/` だけから読みます。リポジトリ内のファイルで有効化・設定しません。
- 監視範囲（`[watch]` の `folders`・`exclude`・`branches`）の外・壊れた設定・範囲外の値などは「何もしない」とし、設定の書き込みは `ops` / `config::update_in` だけを通します。リポジトリの登録（enable / disable）はありません。schema は 4、状態 DB の版は 1 のままです（詳細は [設定と保守の契約](docs/agents/settings-and-maintenance-contracts.md)）。
- 範囲が広がる操作は、poll ロックの下で拡大の記録（`poll_metadata.watch_expansions`・`watch_seen`）を残してから保存し、hook は拡大前に範囲外だった push だけを見送る（`Watch::skip_reason`）。保守の実行中は範囲を広げる操作を `maint.busy` で断る。`resume` は親フォルダーの除外の配下を断り、`run-now` はサブモジュールを断る（[監視フォルダー](docs/design/watch-folders.md)）。
- 種類の検査（上限・必須見出し・AGENTS の構造・CHANGELOG の不変）は、権限モードに関係なく Rust が行います。
- 秘密値を保存・ログ・コミット・CLI 出力に書きません。worker へはホスト由来の中継設定を除いた環境変数だけを渡します（`maintenance::scrub_host_env`）。テストは `SCRIPTURA_*` などで隔離し、実環境の設定と状態に触れません。
- 人が読む文言は辞書（`src/locales/*.json`）のキーで参照します。文言を足したら 9 言語の辞書と `tests/localization.rs` を更新します。worker のプロンプトとプラグインの SKILL.md は英語に固定します。
- README.md を変えたら、全言語版（`README.<タグ>.md`）を同時に直します。
- 契約を変えるときは、先に対応するテスト（`tests/` の同名ファイル）を更新します。
- リモートリポジトリの作成・push・リリースは、明示の依頼があるまで行いません。

## 詳細の所在

次の詳細は、対象を変える前に該当ファイルを読みます。

- モジュールの構成と責務（`src/`・`plugins/`・`xtask/`）: `docs/agents/modules-and-responsibilities.md`
- 設定の書き込み・schema・保守の検査・CHANGELOG・保守履歴: `docs/agents/settings-and-maintenance-contracts.md`
- 監視フォルダー（`[watch]`）の判定・範囲拡大の記録・旧形式の移行・廃止した機能: `docs/design/watch-folders.md`
- 分割先（`split_dir`）と `allow_split`: `docs/agents/split-dir-contract.md`
- `allow_split` が OFF のときの統合: `docs/agents/split-merge-contract.md`
- 分割先の案内の検査（`check_split_links`）: `docs/agents/split-link-check.md`
- CHANGELOG の編集範囲と不変: `docs/agents/changelog-contract.md`
- hook からの保守の起動・タイミング・保守待ちの列（`poll_queue`）・worker の期限切れ: `docs/agents/workflow.md`
- 中断・期限切れからの復旧: `docs/agents/troubleshooting.md`
- 手動の復旧（`scriptura recover`）: `docs/agents/manual-recovery.md`
- 実行中の保守の記録（`src/activity.rs`）: `docs/agents/data-model.md`
- 管理画面の画面とルート: `docs/agents/api-reference.md`
- 秘密値と管理画面の保護: `docs/agents/security.md`
- 常駐の管理画面のログイン保存（`ui-sessions-<port>.json`）: `docs/agents/resident-ui-sessions.md`
- Claude Code の `settings.json` の書き換え: `docs/agents/configuration.md`
- プラグインのスキルとコマンド: `docs/agents/commands.md`
- hook・Claude Code の `settings.json`・管理画面・プラグインのスキル: `docs/agents/hooks-settings-ui-and-plugin.md`
- Setup 版（Velopack）の配信・自動更新・登録: `docs/agents/setup-installer-velopack.md`
- Setup 版の検証の隔離: `docs/agents/testing.md`
- 配信 CI の起動・やり直し: `docs/agents/release-process.md`
- 9 言語の表示とローカライズの決め方: `docs/agents/localization.md`

## 検証

```powershell
cargo nextest run --locked --features test-support
cargo nextest run --locked --features test-support --profile quiescence   # 他のテストと同時に動かせない 1 件
cargo build --release
cargo build --release --no-default-features
cargo build --release --features update-feed-test   # Setup 版の隔離 E2E 用（配布しない）
git diff --check
```

テストは cargo-nextest で並列に走らせます（設定は `.config/nextest.toml`、doctest は 0 件）。`--no-default-features` は、管理画面（feature `ui`）の axum・askama・tokio をリンクしないことの確認です。
