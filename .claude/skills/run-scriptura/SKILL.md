---
name: run-scriptura
description: Scriptura（push 後の文書保守ツール。CLI と管理画面）をビルド・起動・実行し、管理画面の操作やスクリーンショット撮影、CLI の動作確認、テストを行う。
---

Rust 製。`driver.mjs` が隔離した `SCRIPTURA_HOME` で管理画面を起動し、headless Chrome（CDP）で監視フォルダーを追加して CLI で読み戻す。
前提は Windows、Rust、Git、Bun、インストール済みの Chrome（別の場所なら `CHROME_PATH`）。テストには cargo-nextest。

## 起動して操作（まずこれ）

```powershell
cargo build --locked
bun --no-env-file .claude/skills/run-scriptura/driver.mjs
```

最後に `OK` が出れば成功。画面は `%TEMP%\run-scriptura\scriptura.png`（引数で出力先フォルダーを変更）。
driver は `ui --port 0 --no-open` で起動し、終了時に自分の PID だけ止めて作業データを消す。

## CLI だけ確かめる

```powershell
$env:SCRIPTURA_HOME = Join-Path $env:TEMP 'run-scriptura\cli-home'
.\target\debug\scriptura.exe --help
.\target\debug\scriptura.exe watch list --json
```

## テスト

```powershell
cargo nextest run --locked --features test-support --test kinds
```

全件は `AGENTS.md` の「検証」。

## 落とし穴

- `SCRIPTURA_HOME` を省くと常用の設定と状態を読み書きする。`connect --apply`・`install`・`run-now`・`ui --autostart` は実環境や AI の実行に及ぶので使わない。
- 監視フォルダーの追加は確認画面の「実行する」まで押して保存される。
- 起動時の `/auth?key=…` の URL は一度だけ使える。
