# Scriptura 設計メモ

この文書は設計判断の記録です。利用者向けの説明は `README.md`、開発規約（契約・検証コマンド・テストの対応）は `AGENTS.md` を参照してください。

## 目的

利用者が監視フォルダーに指定した範囲の自分のリポジトリへの push 後に、`AGENTS.md` / `DESIGN.md` / `README.md`（オプトインで `CHANGELOG.md` と利用者定義のカスタム種類）を AI（Claude Code の worker）で保守する単独アプリです。他人に配る製品として、既定は安全側（オプトイン）に倒します。

## 主要コンポーネントと責務

設定・種類・タイミング、保守の本体、保守履歴、実行中の記録、CHANGELOG、`ops`、`cli` / `ui`、`connect` / `app_update`、`locale` の責務を表にまとめています。詳細は [docs/design/components-and-responsibilities.md](docs/design/components-and-responsibilities.md) を参照してください。

## データフロー

hook の起動から、期限判定、worker、保守後検査、commit と push までの流れです。詳細は [docs/design/data-flow.md](docs/design/data-flow.md) を参照してください。

worker の期限切れ・中断時の復元と再試行、実行中に HEAD が動いたときの扱いは [docs/design/workflow.md](docs/design/workflow.md) を参照してください。

- HEAD 変更と出力の引き継ぎ: [docs/design/head-change-carry-over.md](docs/design/head-change-carry-over.md)
- 自分の保守コミットの rebase: [docs/design/own-commit-rebase.md](docs/design/own-commit-rebase.md)
- リモートへの追い付き: [docs/design/remote-catch-up.md](docs/design/remote-catch-up.md)
- 保守待ちの列: [docs/design/poll-queue.md](docs/design/poll-queue.md)
- 公開の途中で止まった記録の復旧: [docs/design/publication-recovery.md](docs/design/publication-recovery.md)
- 更新適用中の印: [docs/design/update-applying-marker.md](docs/design/update-applying-marker.md)
- 許可文書以外の同時変更（bypass）: [docs/design/concurrent-bypass-changes.md](docs/design/concurrent-bypass-changes.md)

## 監視フォルダー

リポジトリの登録はなく、設定の `[watch]`（監視するフォルダー・除外・対象ブランチ）の範囲だけが保守の対象です。判定規則、範囲が広がる前の push の扱い、旧設定の移行方針、廃止した機能は [docs/design/watch-folders.md](docs/design/watch-folders.md) を参照してください。

## 重要な不変条件

設定の読み込み元、設定の書き込み経路、検査の主体、秘密値、状態 DB の版、Velopack 管理外での無作用を定めています。詳細は [docs/design/key-invariants.md](docs/design/key-invariants.md) を参照してください。

## 設計判断

同意と propose の廃止、登録の廃止と監視フォルダーへの変更、旧設定の変換、hook 経路で tokio を使わないこと、Setup 版の適用タイミング、上限違反の扱い、保守履歴、管理画面の常駐などを、理由とトレードオフとともに記録しています。詳細は [docs/design/design-decisions.md](docs/design/design-decisions.md) を参照してください。

上限違反の扱いの詳細は [docs/design/limit-violation-handling.md](docs/design/limit-violation-handling.md) を参照してください。

管理画面の更新後の再ログイン（引き継ぎ鍵）と「実行中」表示の判断は [docs/design/security.md](docs/design/security.md) を参照してください。

- 常駐（トレイ）の実装方針: [docs/design/resident-tray.md](docs/design/resident-tray.md)
- 分割先の新規ファイル名と検査: [docs/design/split-file-naming.md](docs/design/split-file-naming.md)
- ホームの「実行中」パネル: [docs/design/activity-panel.md](docs/design/activity-panel.md)
- 種類の一覧フォーム: [docs/design/document-kinds-form.md](docs/design/document-kinds-form.md)
- 管理画面の token と部品の使い分け: [docs/design/ui-tokens.md](docs/design/ui-tokens.md)

## ローカライズ

- 目的・言語の決め方: [docs/design/localization-purpose-and-language-choice.md](docs/design/localization-purpose-and-language-choice.md)
- 辞書・状態との互換: [docs/design/localization-dictionary-and-state-compatibility.md](docs/design/localization-dictionary-and-state-compatibility.md)
