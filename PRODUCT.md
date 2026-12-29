# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

自分のリポジトリを持つ開発者。Scriptura をトレイに常駐させ、普段は管理画面を開かない。保守の失敗・警告に気づいたとき、設定（監視フォルダー・文書の種類・worker）を直すときに、ブラウザーで管理画面（`scriptura ui`）を開いてじっくり見る。他人に配る製品なので、初めて開く人にも「安全に動いている」ことが伝わる必要がある。

## Product Purpose

利用者が指定した監視フォルダー配下のリポジトリへの push 後に、`AGENTS.md` / `DESIGN.md` / `README.md`（オプトインで `CHANGELOG.md` とカスタム種類）を Claude Code の worker でバックグラウンド保守し、検査を通れば自動で commit と push をする。管理画面は、その状態の確認（ホーム・リポジトリ・保守履歴・診断）と設定（監視の範囲・文書・保守の実行・アプリ）の窓口。成功は、利用者が迷わず状態を読み、安全に設定を変えられること。

## Positioning

リポジトリの文書を push のたびに保つ、安全側（オプトイン・範囲外は何もしない・検査は Rust が行う）の常駐ツール。

## Operating Context

- ローカルで起動する管理画面（Rust・askama テンプレート・単一の `assets/ui/app.css` と `app.js`）。外部 CDN は使わず、フォントも同梱する。
- OS の配色設定に追従するライト・ダーク両対応。
- 9 言語の辞書（`src/locales/*.json`）。文言の長さは言語で大きく変わる。
- 画面: ホーム `/`、リポジトリ `/repos`、保守履歴 `/history`、監視の範囲 `/watch`、設定（文書・保守の実行・アプリ・設定の変更履歴）、診断 `/doctor`。表・フォーム・折りたたみ・状態バッジ・確認ダイアログ・実行中パネルがある。
- 幅 640px 以下では表をカードに積む。

## Capabilities and Constraints

- HTML のクラス名・構造・文言は `tests/ui.rs` が検査しているため、見た目の変更は主に `assets/ui/app.css` で行い、テンプレートの変更は最小限にする。
- 色・フォント・角丸などの token は `docs/design/ui-tokens.md` が使い分けを定めている。見た目を替えるときは同文書も更新する。
- フォントは同梱の IBM Plex Sans JP（`assets/ui/fonts/`。ユーザー指定）。等幅だけは OS の書体を使う。

## Brand Commitments

- 今回の依頼: 管理画面の全画面を「高級感のある」デザインに変える（ユーザー指定）。ライト・ダーク両対応は維持する（ユーザー指定）。
- 現行のロゴ（`assets/icons`）と名前「Scriptura」は維持する。

## Evidence on Hand

実データのスクリーンショットや利用者の声はない。管理画面は架空・隔離データで確認する。

## Product Principles

1. 既定は安全側。状態と危険は、隠さず明確に示す。
2. 読みやすさと操作のしやすさが装飾に優先する。
3. 設定の変更は意図が明確で、取り消しや確認の手段が見える。
4. 9 言語・ライト・ダーク・狭い幅でも崩れない。

## Accessibility & Inclusion

コントラストとフォーカス表示、`prefers-reduced-motion` への対応を維持する。
