# 管理画面の画面とルート（`src/ui/`）

- ヘッダーは概要 `/`・リポジトリ `/repos`・保守履歴 `/history`・設定 `/settings/documents`。表示言語の選択欄は全ページのフッター。設定のサブナビは文書・保守の実行 `/settings/worker`・アプリ `/settings/app`・変更履歴 `/settings/history`・診断 `/doctor`。旧 `/settings/general` `/kinds` `/proposals` `/consent` は 404。
- 文書（`GET /settings/documents`）は JavaScript なしの 2 タブ。`?tab=common`（既定。無い・未知の値も）が共通の設定（既定の対象・言語・上限・共通の指示・除外を 1 フォームで `POST /settings/documents`）、`?tab=kinds` が種類の表（`POST /settings/document-kinds`）。選択側のタブに `aria-current="page"`。保存後は戻り先のタブへ `msg=` 付きで戻り、種類の追加・テンプレート保存後は `open=<id>` でその行の詳細設定を開く。
- 選択欄に選択肢外の値が来たら 400 で断る。言語は形式（`valid_language`）を検査し、全体の言語があれば注記を出す。既定と同じ値は未設定として保存する。表の欄名・目印・保存の規則は [文書の種類の一覧フォーム](../design/document-kinds-form.md)。
- 旧 `GET /settings/documents/{id}`・`/new` は 303 で `?tab=kinds&open=<id>`（形式不正の id は 404）、旧 POST は「読み込み直して」の 400 で何も保存しない。
- 概要は警告・「実行中」パネル（`GET /activity` を 2 秒ごと。[activity-panel.md](../design/activity-panel.md)）・最近の保守・リポジトリの状態（監視フォルダーが空なら案内）。更新・トレイ自動起動・版はアプリ画面（`/settings/app#updates`）。`POST /updates/*` は `guard` を通る。`POST /updates/install` は常駐で適用に進むと `handoff_key` を返し、`app.js` が再起動後に `/auth?key=…&next=updated` で入り直す（`next` は `updates`・`updated` だけ）。
- `/repos` は監視の範囲の編集と、既知のリポジトリ（`poll_cursors` にあり範囲内。除外中も表示）の一覧。範囲の POST（`guard`・`revision` 必須）は `/repos/watch/add`・`/remove`、`/repos/exclude/add`・`/remove`（`from=view` は詳細へ戻り `ops::resume`）、`/repos/branches`（カンマ区切り）で、`ops` だけを通る。範囲が広がる操作は同じ場所かを判定して二段階確認（`ui.danger.watch_*`）を挟む。
- 詳細は `GET /repos/view?root=<キー>`（既知で範囲内以外は 404）。操作（今すぐ保守・一時停止／再開）・最近の保守・種類・内部情報の順。更新のインストール中は「今すぐ保守」を断る。親の除外で対象外なら再開の代わりに理由を出す。旧 `GET /repos/{n}` は 303 で `/repos`、旧 POST は 400。`/history?repo=` は既知のルートだけ。
- `ui::models` は「モデル一覧を更新」の POST のときだけ一覧を取る。
