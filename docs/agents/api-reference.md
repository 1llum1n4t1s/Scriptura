# 管理画面の画面とルート（`src/ui/`）

- ヘッダーは概要 `/`・リポジトリ `/repos`・保守履歴 `/history`・設定 `/settings/documents` の 4 項目。表示言語の選択欄は全ページのフッター。
- 設定の下の共通サブナビ: 文書 `/settings/documents`・保守の実行 `/settings/worker`・アプリ `/settings/app`・設定の変更履歴 `/settings/history`・診断 `/doctor`。旧 `/settings/general` `/kinds` `/proposals` `/consent` は 404。
- 文書は、全文書に共通の設定（既定の対象・言語・上限・共通の指示・除外）を 1 フォーム・1 保存（`POST /settings/documents`）にし、種類一覧が続く。種類の画面は実際に効く値を選択済みで表示し、CHANGELOG 以外には早めの分割の割合（`split_hint_percent`。欄の目印 `split_hint_field` があるときだけ読み、既定の選択は空でキー削除、目印の無い POST は既存値を保つ）と上限（`max_chars` / `max_bytes`）の欄がある（空欄はキーなし＝上限なし。全体の上限が優先。新しいカスタム種類の初期値は 3000 文字）。言語（`language`）の選択欄もある。選択欄（タイミング・分割の割合・作成の可否など）に選択肢外の値が来たら、黙って既定に戻さず 400 で断る（種類の一覧も同じ）。言語は選択肢ではなく形式（`valid_language`）を検査する。全体の言語（`[defaults].language`）が設定されているときは、言語欄に「全体の言語が優先」の注記を出す。既定と同じ値は未設定として保存する。自動登録の方針はリポジトリ画面（`POST /repos/enrollment`）。
- 文書の種類の表（`POST /settings/document-kinds`）は、上限・タイミング・`allow_split`・`split_hint_percent` をその場で、全項目を各行の「詳細設定」で編集する 1 フォーム・1 保存。欄名・目印・保存の規則は [文書の種類の一覧フォーム](../design/document-kinds-form.md)。
- 概要は警告・実行中の保守とプロセス（`GET /activity` で 2 秒ごとに更新する「実行中」パネル）・最近の保守・リポジトリの状態だけ。更新・トレイ自動起動・版・設定ファイルはアプリ画面へ置く。「アプリの更新」パネルは `/settings/app#updates`、`POST /updates/*` は `guard` を通る。トレイの「更新を確認」は `/settings/app?check_updates=1#updates` を開く。`POST /updates/install` の JSON 応答は、常駐で適用に進んだときだけ `handoff_key`（一度きりの引き継ぎ鍵）を含み、`app.js` の `waitForRestart` が再起動を検知したら `/auth?key=…&next=updated` で入り直す（`next` の許可リストは `updates`・`updated`）。
- 概要の先頭（警告の下）の「実行中」パネルは、保守の記録と Scriptura のプロセスを読むだけで表示し、`app.js` が `GET /activity` を 2 秒ごとに取って更新する。詳細は [「実行中」パネル](../design/activity-panel.md)。
- リポジトリ詳細は、操作（今すぐ保守・一時停止/再開）を見出しに置き、内部情報は折りたたみ、再有効化・解除は最下部に置く（移行で止めた登録だけ再有効化を上に出す）。更新のインストール中（適用後の再起動待ちを含む）は「今すぐ保守」を受け付けない。
- `ui::models` は「モデル一覧を更新」の POST のときだけ一覧を取る（詳細は DESIGN.md）。
