# プラグインのスキルとコマンド

- プラグインのスキルは CLI を呼ぶ薄い層。判断・検証・書き込みは `scriptura <cmd> --json` 側にある。CLI の引数・出力を変えたら `plugins/scriptura/skills/*/SKILL.md` と README を合わせて直す。
- 監視範囲の操作は `scriptura watch list` / `watch add|remove --path <p>` / `watch exclude add|remove --path <p>` / `watch branches set <b>...` / `watch branches reset`（いずれも `--json`）。`pause` / `resume [--repo <p>]` は除外の追加・解除（`resume` は親フォルダーの除外の配下にあるリポジトリを、その親の除外のパスを示して断り、終了コード 1）。旧形式（schema 2/3）の設定を書き込み系のコマンドが先に schema 4 で保存したときは、出力へ登録を捨てた旨を 1 回だけ載せる（JSON は `legacyMigrated`）。`run-now` は監視外・除外・対象外のブランチ・サブモジュールを理由を示して断る。リポジトリの登録コマンド `enable` / `disable` は廃止し、`cli.registration_removed` で拒否する（[watch-folders.md](../design/watch-folders.md)）。setup スキルの `allowed-tools` は `Bash(scriptura watch *)`。
- スキルの `allowed-tools` は、そのスキルが使うサブコマンドだけを `Bash(scriptura <sub> *)` の形で事前承認する（`tests/plugin_layout.rs` が検証）。
- ランチャー `plugins/scriptura/bin/scriptura` は Git Bash では `scriptura.exe` へ渡す。これはプラグイン同梱のランチャーの話で、settings.json へ登録する hook（`connect claude-code`・Setup 版）は Windows では exec form（`command` + `args: ["hook"]`）で Git Bash を要さず、macOS・Linux では shell form（`"<パス>" hook`）である（[configuration.md](configuration.md)）。
- `scriptura recover` はプラグインのスキルにしない。記録を消して保守を再開する操作は利用者本人の確認が要るので、スキルとして事前に承認させず、CLI だけで提供する（手順は [troubleshooting.md](troubleshooting.md)）。
