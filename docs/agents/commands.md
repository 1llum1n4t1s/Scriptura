# プラグインのスキルとコマンド

- プラグインのスキルは CLI を呼ぶ薄い層。判断・検証・書き込みは `scriptura <cmd> --json` 側にある。CLI の引数・出力を変えたら `plugins/scriptura/skills/*/SKILL.md` と README を合わせて直す。
- スキルの `allowed-tools` は、そのスキルが使うサブコマンドだけを `Bash(scriptura <sub> *)` の形で事前承認する（`tests/plugin_layout.rs` が検証）。
- ランチャー `plugins/scriptura/bin/scriptura` は Git Bash では `scriptura.exe` へ渡す。これはプラグイン同梱のランチャーの話で、settings.json へ登録する hook（`connect claude-code`・Setup 版）は Windows では exec form（`command` + `args: ["hook"]`）で Git Bash を要さず、macOS・Linux では shell form（`"<パス>" hook`）である（[configuration.md](configuration.md)）。
- `scriptura recover` はプラグインのスキルにしない。記録を消して保守を再開する操作は利用者本人の確認が要るので、スキルとして事前に承認させず、CLI だけで提供する（手順は [troubleshooting.md](troubleshooting.md)）。
