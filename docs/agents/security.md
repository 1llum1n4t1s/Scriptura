# セキュリティ（秘密値と管理画面の保護）

- CLI の出力（JSON・人が読む形式・doctor）に秘密値を入れない。パス・設定の要約・件数・定型の語だけにする。例外は `docs show` が返す利用者設定 `guidance` / `instructions` の本文。
- POST 本文の上限は 4 MiB（`guard::BODY_LIMIT`。文書の種類の表は全欄を毎回送るため）。超えたら 413。本文は Cookie の検査の後でだけ読む。
- `claude auth status` は `maintenance::scrub_host_env` をかけ、終了コードと `authMethod` だけを見る。
- 管理画面は `127.0.0.1` だけに bind する。保護（Host → Origin / `Sec-Fetch-Site` → セッション Cookie → CSRF）は `guard` の 1 か所に集める。使い捨て鍵は一度だけ有効。セッション Cookie 名はポートを含める（`session_cookie_name`）。
- 常駐で「更新をインストール」が適用に進むときだけ、取得・検証の後、適用を依頼する直前に 64 桁の乱数の引き継ぎ鍵を発行し、JSON 応答（`handoff_key`）にだけ載せる。状態フォルダーの `ui-handoff.json` には鍵の SHA-256・ポート・発行と失効の時刻（10 分）だけを、依頼の前に書く。適用に進まない・JSON でない送信・書けないときは鍵もファイルも残さない。二重インストールは busy で断り、撤回は自分が発行した鍵の分だけ。新しい常駐は起動時に読んで必ず削除し（不正・期限切れ・ポート違い・発行が未来でも）、有効なときだけ `AppState` の引き継ぎ枠（`auth_key` とは別。トレイの鍵と互いに無効化しない）にハッシュを持つ。`/auth` は定数時間で照合して一度だけ受け付け、不一致では何も消費せず、移動先は許可リストの `updated`（`/settings/app#updates`）。Cookie なしで通る経路は `/auth` のまま増やさない。
- 鍵・セッション・CSRF は保存・ログ・標準出力に出さない。
- 設定を変える POST は `handlers::apply_change` を通し、版の照合と `confirm::dangers(before, after)` による二段階確認を強制する（1 回目は書き込まず、nonce は 10 分で失効）。設定の書き込みと `run-now` は `ops` の関数だけを呼ぶ。
- GET は状態フォルダー・DB・ロックを作らない。秘密値・環境変数を表示しない（エンジン由来の自由文は `views::redact` を通す）。
- `GET /activity`（ホームの「実行中」の自動更新）と `GET /jobs/{数字}/status`（実行状況の自動更新）は `guard` を通る（Cookie 必須・no-store）が、無操作の時間を延ばさず Cookie も付け直さない（`guard::is_poll_path`。GET でパスが `/activity` または `/jobs/<数字>/status` に完全一致するときだけ。`/jobs/{id}` 本体・末尾のスラッシュ・エンコードされた数字は除外せず、ほかの判定は緩めない）。コマンド行・ヘッド・リモート・プロンプト・環境変数は出さない。
- 管理画面は 60 分無操作・Ctrl+C・画面の「終了」で終わる。`ui --tray`（Windows・macOS だけ）は常駐で、終了もセッションの失効もせず、アイコンの「開く」のたびに使い捨て鍵を発行し直す。
- 常駐でポートが 0 でないときは、ログインを再起動をまたいで保つ（Cookie・保存ファイル・CSRF の導き方・既知の性質は [resident-ui-sessions.md](resident-ui-sessions.md)）。
- 画面を足したら `tests/ui.rs` に保護・エスケープ・秘密値非出力の検査を足す。

## 更新パッケージの検証

- 署名者検証は、Windows は velopack の `extract_lib_contents_to_path` で私的な一時フォルダーへ全体を展開し、書き出された全ファイルのうち PE になり得る拡張子（`.exe`・`.dll`・`.sys`・`.ocx`・`.cpl`・`.scr` など）か先頭が `MZ` のもの、および展開では書き出されない `Squirrel.exe` と `*_ExecutionStub.exe` が CN `Open Source Developer Yuichiro Shinozaki` の有効な Authenticode（主実行ファイルと updater が 1 つずつ）、macOS は codesign + spctl、Linux は所有者・権限と AppImage 1 つ（パッケージ全体で 1 つ、`lib/app/` 直下）。
- 3 OS とも、項目名の一覧（件数・順序・内容）と合計サイズが検査（zip 9）と展開（velopack の zip 8）で一致しなければ拒否し、中身は velopack の読み手で取り出して調べる。
- 末尾が `.` か空白の要素、Windows の `.__symlink` 項目と `~` を含む名前（8.3 の別名になり得る）、macOS の ASCII 以外の名前も拒否する。Windows・macOS では、展開対象が `lib/app/` 配下でないか、除かれる `lib/<任意>/` が名前の途中にもある項目を拒否する（`evil.dlib/x/ll` は `evil.dll` として書かれるため）。
- `pack-windows.ps1`（署名は `-Sign` のときだけ）と `pack-macos.sh`・`pack-linux.sh` は、配信前に同じ規則を確かめる。検査の途中で velopack の読み手が panic しても拒否として扱い、一時フォルダーを消す（`in_private_folder`）。Windows・macOS では展開で同じ場所へ書かれる名前（`lib/<任意>/` を除いた後のパス。リンクは作るリンクのパス）を Unicode の大小同一視（caseless）で比べて重複を拒否する。
- Windows・macOS は署名の無い manifest も調べ、最初の `*.nuspec`（Windows は展開後に `sq.version` になる項目も）の `id` が導入済みの packId、`mainExe` が `scriptura.exe`（macOS は `scriptura`）でなければ拒否する。Windows はさらに `runtimeDependencies` が空、`title` が `Scriptura`（省略可）、`authors` が `Kagayoi`（省略可）、`shortcutLocations` が `StartMenuRoot`・`None`・省略、`shortcutAumid` が `velopack.<packId>`・省略であることを要求する（梱包の値を変えるときは、先に配布済みの版の検査を合わせる）。
- Windows・macOS は全体展開の前に、書き出す項目を 1 つずつ取り出して宣言サイズどおりか確かめる（合計は 1 GiB まで）。
