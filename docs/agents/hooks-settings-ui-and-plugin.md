# hook・Claude Code 設定・管理画面・プラグイン

- **hook のイベントと保守の起動**（PostToolUse・PostToolUseFailure・SessionStart、旧 Stop の受け付け）は [workflow.md](workflow.md)。
- **監視範囲**（`[watch]`・`watch` コマンド・管理画面の `/watch`・プラグインのスキル）の契約は [watch-folders.md](../design/watch-folders.md)。リポジトリの登録は無い。
- **Claude Code の `settings.json`** の書き換え（登録・解除・旧 Stop 登録の移行・バックアップ）は [configuration.md](configuration.md)。
- **CLI の出力と管理画面の保護**（秘密値・Host・Origin・Cookie・CSRF・二段階確認）は [security.md](security.md)。
- **管理画面の画面とルート**は [api-reference.md](api-reference.md)、構成（`src/ui/`）は [modules-and-responsibilities.md](modules-and-responsibilities.md)。
- **プラグインのスキル**（CLI を呼ぶ薄い層・`allowed-tools`・ランチャー）は [commands.md](commands.md)。CLI の引数・出力を変えたら、スキルと README を合わせて直す。

## 管理画面: リポジトリ・監視の範囲・実行状況

- `/repos` は既知のリポジトリ（`poll_cursors` にあり範囲内。除外中も表示）の一覧と状態だけで、範囲の編集は `/watch#watch-folders` へ案内する。`GET /watch`（節 id: `watch-folders`・`watch-exclude`・`watch-branches`・`watch-sites`）が監視フォルダー・除外・対象ブランチ・Web サイト指定の一覧と追加のフォームを持つ。
- 範囲の POST（`guard`・`revision` 必須。`ops` だけを通る）は `/repos/watch/add`・`/remove`、`/repos/exclude/add`・`/remove`（`from=view` は詳細へ戻り `ops::resume`）、`/repos/branches`（カンマ区切り）、`/repos/site/add`・`/remove`（`from=watch` なら `/watch`、無ければ詳細へ）。戻り先は既定が `/watch?msg=`、`from=view` だけ詳細（エラー・確認も同じ）。
- 二段階確認（`ui.danger.watch_*` ほか）: 範囲が広がる操作、削除が起きる指定、`skip_sites` の OFF→ON、CHANGELOG 種類を保守対象へ戻す保存、`sites` が増える復元、CHANGELOG・`skip_sites` を再び有効にする復元。
- 詳細 `GET /repos/view?root=<キー>`（既知で範囲内以外は 404）は操作（今すぐ保守・一時停止／再開）・最近の保守・種類・内部情報の順。更新のインストール中は今すぐ保守を断り、親の除外で対象外なら再開の代わりに理由を出す。旧 `GET /repos/{n}` は 303 で `/repos`、旧 POST は 400。`/history?repo=` は既知のルートだけ。
- `GET /jobs/{id}` は段階（準備・AI 編集・検査・commit・push。`activity` の段階 id、追い修正は AI 編集）を横並びで出す。JS は実行中だけ `GET /jobs/{id}/status`（断片。`guard::is_poll_path` で無操作時間・Cookie に触れない）を 2 秒ごとに差し替え、`aria-live` は段階の変化と完了だけ。JS なしは `<noscript>` の meta refresh（3 秒）。outcome が `committed` のときだけ全段階を済み（push の強調も）にし、ほかは検査まで済み・残りを「なし」。失敗した段階は、終わったときの段階（`activity::take_last_phase`）で決める。404 なら取得を止めて読み直す。
