# Setup installer (Velopack)

一般向けは Velopack の Setup（ユーザー単位・管理者不要・Certum 署名、R2 から自動更新・既定 ON）。共通仕様は `D:\Dev\APP-DISTRIBUTION.md`、参考実装は Remnifold。

- 恒久の契約（初回配信後に変えない）: packId `ScripturaApp`、フィード `https://scriptura-updates.kagayoi.com`、Velopack CLI 1.2.161 と crate `velopack = "=1.2.161"`（`default-features = false`）、主実行ファイル `scriptura(.exe)`。
- **多プロセス型**: Windows の適用は導入先の他プロセスを強制終了するため、適用はログオン時とパネルのインストールだけ。`main()` の最初で `app_update::startup()` が自動適用を切り、フック引数を処理して終了コード 0 で終わる。
- 確認・取得は `hook` の本処理の後に同期で 1 回（`app_update::after_hook`）。条件は Velopack 管理下・`SCRIPTURA_WORKER` != 1・`auto_update` ON・成功／失敗時刻とも 24 時間経過・`app-update.lock` の try-lock。stdout へは書かず `app-update.log` に出す。`update --check` は間引かない。
- `update-apply`（ログオン時）: 登録確認 → `auto_update` → 確認・取得（失敗しても取得済みの分は適用）→ `app-update.lock` を適用の依頼まで持つ（取れなければ `busy`）→ 保留の有無 → 適用中の印（他プロセスの印があれば `busy`）→ 適用中の印を書く → 他プロセス（あれば `busy`。強制終了しない）→ 署名者検証 → 再起動なしで適用。署名者検証は、Windows は全 PE が CN `Open Source Developer Yuichiro Shinozaki` の有効な Authenticode（主実行ファイルと updater が 1 つずつ）、macOS は codesign + spctl、Linux は所有者・権限と AppImage 1 つ。不一致は `untrusted`・終了コード 2。
- ログオンエントリ: Windows HKCU Run `<packId> Update`、macOS LaunchAgent・Linux autostart は `com.kagayoi.<packId>.update`（Linux は `X-Scriptura-Executable=` で所有判定）。別の導入先を指す同名は上書き・削除しない。
- settings.json への登録（`app_update/registration.rs`・`connect`）: **Scriptura 自身の hook だけ**を置き換える。**プラグインが有効**（`enabledPlugins` の `scriptura@*` が true）なら登録せず `plugin` を記録し、起動・ログオン時に再確認する。自分の hook が残っていれば `register_for_setup` / `refresh_for_setup` がそれだけを外す（他ツールの hook は残す）。`registered` でパスと版が同じなら、プラグイン無効のあいだは何もしない（`--remove` を戻さない）。アンインストールは完全パス一致の hook だけ外す。登録する hook の形は OS で分ける。Windows は exec form（`command` は `/` 区切りの絶対パス、`args: ["hook"]`。Claude Code 2.1.139 以上が必要）で、旧 shell form の登録は更新時の `refresh_for_setup` が置き換える。macOS・Linux は shell form（`"<パス>" hook`）のままで、書き換えない（[configuration.md](configuration.md)）。
- **パネルのインストール**（`app-update.lock` で直列化）: 確認は取得しない。インストールは取得 → `apply_pending`（他プロセスの印 → 自分の印を書く → 他プロセス → 署名者検証 → `WaitPid(自分)`。省略しない）で、run-now 中・他プロセスあり・他の適用の印ありは見送る（印は busy）。依頼後はサーバーを終え、常駐なら `resident_args` で再起動する（`--session-only` を引き継ぐ）。応答は失敗種別のみ。進行中のインストールがあるときの二重の要求は busy で断る。常駐の再起動では、適用の依頼の直前に引き継ぎ鍵を発行し、新しい版の画面が `/auth` で自動的に入り直す（[security.md](security.md)）。鍵が無いときは従来どおりトレイから開き直す。
- **ログオン時の常駐**（Setup 版だけ。既定 ON、明示的な false だけ OFF）: 設定は `app-update.json` の `tray_autostart`（`ui --autostart on|off`）。`update-apply` が適用を依頼しなかったときだけ後から常駐を起動する（適用時は更新器の再起動引数）。stdout の JSON 1 行は変えない。
- **更新適用中の印**（`app-update-applying.json`。状態フォルダー直下）: 中身は `pid`・`root`（導入先。Linux は AppImage）・`from`・`to`・`created_at`（未知キー拒否、4096 バイト以下）。有効は `created_at` から 600 秒未満で、root が一致（区切りを揃え、Windows は大小無視）し、`to` が実行中の版と異なるあいだ。
  - 書く場所: `apply_pending` が `app-update.lock` の下で、他プロセス確認の前に書く。書けなければ適用しない。消す場所: 適用を取りやめた失敗（他プロセスあり・パッケージ無し・署名者検証・適用の依頼の失敗）では書いた本人（pid と `to` が一致するときだけ）、成功時は残し、Windows の新しい版の after-update（ロックが取れ、`to` が自分の版のとき）と次の適用での上書きで消える。**見る側は消さない**（新しい印を消す競合になる）。
  - 見る場所: `hook` の入口（`maintenance::run`。何も出力せず終了）、`run-now`（`ops.update_applying` で拒否）、自動の確認・取得（`background_cycle`）。管理外のビルドでは何もせず、状態フォルダーも作らない。
  - 理由: Velopack 1.2.161 の更新器は、`WaitPid` の待機を 60 秒で打ち切って続行し、Windows は導入先のプロセスを `force_stop_package` で終了する。適用が終わるまで新しい保守を始めないための印である。
- 状態は `paths::state_dir()` 配下（`app-update.json`・`setup-registration.json` など）で、`current\` には置かない。単独 `install` の記録は `install.json`（旧 `current.json` は読み取りだけ）。status の既存キーは改名せず `setup`・`installForm` を足す。
- **管理外のビルド（開発・プラグイン同梱・単独 install）では何もしない**。管理下と分かる前は状態フォルダーに触れない（正本は `tests/cli.rs` の `setup_features_do_nothing_in_a_non_velopack_build`）。
- `SCRIPTURA_UPDATE_FEED_DIR` と `SCRIPTURA_UPDATE_ALLOW_UNSIGNED=1` は `update-feed-test` feature（本番に入れない）だけが読む。省けるのは署名検証だけ（Linux は不可）。
- 検証の隔離は [testing.md](testing.md)。
- 配信 CI（`.github/workflows/release-velopack.yml`）の起動・やり直しは [release-process.md](release-process.md)。
