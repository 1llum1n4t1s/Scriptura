# 配信 CI（Setup 版）

- **配信 CI**（`.github/workflows/release-velopack.yml`）は windows・macos・linux（x64・arm64）の 4 job が独立。main の軽量タグ `v<x.y.z>` の push だけで起動し（`git push --tags` は使わない）、試走は `dryrun/<任意>` を dispatch する（配信は publish のときだけ。タグの形・Cargo.toml の版・main の祖先を確かめ、配信済みは飛ばす）。やり直しは `gh workflow run release-velopack.yml --ref v<x.y.z>`。Linux は glibc 2.39 以下を検査。
- **依存更新の検証**（`.github/workflows/dependency-validation.yml`）は、テストを Linux、`cfg(windows)` を含むコンパイル確認（全ターゲットと `--no-default-features`）を windows-latest の job で行う。Dependabot の自動マージは workflow 全体の成功を条件にする。
- **R2 の旧版清掃**: `publish-r2.ps1` は配信の成功後に `R2Prune.ps1` を呼び、バケット直下の版付き成果物を最新 2 版（現行版と直前の 1 版）だけ残して消す（無料枠 10 GB のため）。固定名（Setup・AppImage・Portable zip・manifest）と、`releases.*.json`・`assets.*.json`・`RELEASES*` が参照するファイルは版にかかわらず残す。一覧は `GET /<bucket>`（1000 件まで。切り詰められたら清掃しない）。manifest を読めない・形式が不正・参照先が欠けている・今回の manifest が今回のファイルを指さないときは何も消さず、失敗は警告に留める。CI 用の R2 キーに削除権限が無いと警告が出るだけで清掃されない。
- **版を上げるとき**は `Cargo.toml`・`Cargo.lock`（scriptura の項目）・`plugins/scriptura/.claude-plugin/plugin.json` の `version` を同じ commit でそろえる。plugin.json がずれると `tests/plugin_layout.rs` の `plugin_version_matches_cargo` が配信 CI で落ち、全 OS の配信が止まる（v1.3.1 はこれで配信できなかった）。
