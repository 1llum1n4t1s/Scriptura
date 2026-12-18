# Repository guidance

Scriptura は、利用者が指定した監視フォルダーの配下のリポジトリへの push 後に `AGENTS.md` / `DESIGN.md` / `README.md`（オプトインで `CHANGELOG.md` とカスタム種類）を保守する単独アプリです。既定は安全側に倒します。

## 全作業に共通の規則

- 実装は Rust です。OS 連携の `windows-sys` 以外の依存を増やさず、Node.js・Python に戻しません。
- 設定は利用者側の `config.toml` と同じフォルダーの `templates/` だけから読みます。リポジトリ内のファイルで有効化・設定しません。
- 監視範囲（`[watch]`）の外・壊れた設定・範囲外の値は「何もしない」とし、設定の書き込みは `ops` / `config::update_in` だけを通します。schema は 4、状態 DB の版は 1 のままです。
- 範囲が広がる操作は poll ロックの下で拡大を記録してから保存し、保守の実行中は `maint.busy` で断ります（[監視フォルダー](docs/design/watch-folders.md)）。
- 種類の検査（上限・必須見出し・AGENTS の構造・CHANGELOG の不変）は、権限モードに関係なく Rust が行います。
- 秘密値を保存・ログ・コミット・CLI 出力に書きません。worker へはホスト由来の中継設定を除いた環境変数だけを渡します（`maintenance::scrub_host_env`）。テストは `SCRIPTURA_*` などで隔離し、実環境に触れません。
- 人が読む文言は辞書（`src/locales/*.json`）のキーで参照し、足したら 9 言語の辞書と `tests/localization.rs` を更新します。worker のプロンプトとプラグインの SKILL.md は英語に固定します。
- README.md を変えたら全言語版（`README.<タグ>.md`）を同時に直します。
- 契約を変えるときは、先に対応するテスト（`tests/` の同名ファイル）を更新します。
- リモートリポジトリの作成・push・リリースは、明示の依頼があるまで行いません。

## 詳細の所在

対象を変える前に、`docs/agents/` の該当ファイルを読みます。

- 構成と責務: [modules-and-responsibilities](docs/agents/modules-and-responsibilities.md)
- 設定・schema・保守の検査・保守履歴: [settings-and-maintenance-contracts](docs/agents/settings-and-maintenance-contracts.md)
- 分割: [split-dir-contract](docs/agents/split-dir-contract.md)・[split-merge-contract](docs/agents/split-merge-contract.md)・[split-link-check](docs/agents/split-link-check.md)
- CHANGELOG: [changelog-contract](docs/agents/changelog-contract.md)
- hook からの起動・保守待ちの列・期限切れ: [workflow](docs/agents/workflow.md)
- 復旧: [troubleshooting](docs/agents/troubleshooting.md)・[manual-recovery](docs/agents/manual-recovery.md)
- 実行中の保守の記録: [data-model](docs/agents/data-model.md)
- 管理画面: [api-reference](docs/agents/api-reference.md)・[resident-ui-sessions](docs/agents/resident-ui-sessions.md)
- 秘密値と保護: [security](docs/agents/security.md)
- Claude Code の `settings.json`: [configuration](docs/agents/configuration.md)・[hooks-settings-ui-and-plugin](docs/agents/hooks-settings-ui-and-plugin.md)
- プラグインのスキルとコマンド: [commands](docs/agents/commands.md)
- Setup 版（Velopack）: [setup-installer-velopack](docs/agents/setup-installer-velopack.md)・[testing](docs/agents/testing.md)
- 配信 CI: [release-process](docs/agents/release-process.md)
- ローカライズ: [localization](docs/agents/localization.md)

## 検証

```powershell
cargo nextest run --locked --features test-support
cargo nextest run --locked --features test-support --profile quiescence   # 他のテストと同時に動かせない 1 件
cargo build --release
cargo build --release --no-default-features
cargo build --release --features update-feed-test   # Setup 版の隔離 E2E 用（配布しない）
cargo test --locked --manifest-path xtask/Cargo.toml   # 配布用の同梱・zip 作成ツール
git diff --check
```

設定は `.config/nextest.toml`。`--no-default-features` は管理画面（feature `ui`）を外した構成の確認です。
