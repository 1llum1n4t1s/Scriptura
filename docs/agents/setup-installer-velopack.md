# Setup installer (Velopack)

一般向けは Velopack の Setup（ユーザー単位・管理者不要・Certum 署名、R2 から自動更新・既定 ON）。共通仕様は `D:\Dev\APP-DISTRIBUTION.md`、参考実装は Remnifold。

- 恒久の契約（初回配信後に変えない）: packId `ScripturaApp`、フィード `https://scriptura-updates.kagayoi.com`、crate `velopack = "=1.2.161"`（`default-features = false`）、主実行ファイル `scriptura(.exe)`。
- **vpk CLI の版**: 固定しない。梱包スクリプト（`pack-windows.ps1`）と配信 CI が NuGet の最新安定版（プレリリース除く）を解決して入れる。crate の版と一致しなければ梱包を止める（`pack-macos.sh` / `pack-linux.sh` は Cargo.toml の crate の版と同じ vpk を要求し、CI が入れた最新安定版と食い違えば止まる）。止まったら crate を最新安定版へ更新して再実行する。`src/app_update/trust.rs` は vpk 1.2.161 の nupkg の形（Linux は `lib/app/` 直下に AppImage がちょうど 1 つ、macOS は nupkg 内の公証チケットなど）を前提にしているため、vpk（と crate）を最新安定版へ上げたときは、新しい nupkg の形が前提から変わっていないかを再確認する。
- **多プロセス型**: Windows の適用は導入先の他プロセスを強制終了するため、適用はログオン時とパネルのインストールだけ。`main()` の最初で `app_update::startup()` が自動適用を切り、フック引数を処理して終了コード 0 で終わる。
- 確認・取得は `hook` の本処理の後に同期で 1 回（`app_update::after_hook`）。条件は Velopack 管理下・`SCRIPTURA_WORKER` != 1・`auto_update` ON・成功／失敗時刻とも 24 時間経過・`app-update.lock` の try-lock。出力は `app-update.log` だけ。`update --check` は間引かない。
- `update-apply`（ログオン時）: 登録確認 → `auto_update` → 確認・取得（失敗しても取得済みの分は適用）→ `app-update.lock` を依頼まで持つ → 保留の有無 → 適用中の印 → 他プロセス確認（強制終了しない）→ 署名者検証 → 再起動なしで適用。ロック・印・他プロセスで進めなければ `busy`。署名者検証は、Windows は全 PE が CN `Open Source Developer Yuichiro Shinozaki` の有効な Authenticode（主実行ファイルと updater が 1 つずつ）、macOS は codesign + spctl、Linux は所有者・権限と AppImage 1 つ。不一致は `untrusted`・終了コード 2。
- ログオンエントリ: Windows HKCU Run `<packId> Update`、macOS LaunchAgent・Linux autostart は `com.kagayoi.<packId>.update`（Linux は `X-Scriptura-Executable=` で所有判定）。別の導入先を指す同名は上書き・削除しない。
- settings.json への登録は Scriptura 自身の hook だけを置き換え、プラグインが有効なら登録しない（[configuration.md](configuration.md)）。
- **パネルのインストール**（`app-update.lock` で直列化）: 確認は取得しない。インストールは取得 → `apply_pending`（`update-apply` と同じ印・他プロセス・署名者検証のあと `WaitPid(自分)`）。run-now 中・他プロセス・他の適用の印・二重の要求は busy。依頼後はサーバーを終え、常駐なら `resident_args` で再起動し（`--session-only` を引き継ぐ）、引き継ぎ鍵で新しい版の画面が `/auth` から入り直す（[security.md](security.md)。鍵が無ければトレイから開き直す）。応答は失敗種別のみ。
- **ログオン時の常駐**（Setup 版だけ。既定 ON、明示的な false だけ OFF）: `app-update.json` の `tray_autostart`（`ui --autostart on|off`）。`update-apply` が適用を依頼しなかったときだけ後から常駐を起動する。stdout の JSON 1 行は変えない。
- **更新適用中の印**（`app-update-applying.json`）: Velopack の更新器は `WaitPid` を 60 秒で打ち切り、Windows は導入先のプロセスを強制終了するので、適用が終わるまで新しい保守を始めないための印。中身・有効期間・書く/消す/見る場所は [workflow.md](workflow.md)。
- 状態は `paths::state_dir()` 配下（`app-update.json`・`setup-registration.json` など）で、`current\` には置かない。単独 `install` の記録は `install.json`（旧 `current.json` は読み取りだけ）。status の既存キーは改名せず `setup`・`installForm` を足す。
- **管理外のビルド（開発・プラグイン同梱・単独 install）では何もしない**。管理下と分かる前は状態フォルダーに触れない（正本は `tests/cli.rs` の `setup_features_do_nothing_in_a_non_velopack_build`）。
- `SCRIPTURA_UPDATE_FEED_DIR` と `SCRIPTURA_UPDATE_ALLOW_UNSIGNED=1` は `update-feed-test` feature（本番に入れない）だけが読む。省けるのは署名検証だけ（Linux は不可）。
- 検証の隔離は [testing.md](testing.md)、配信 CI（`.github/workflows/release-velopack.yml`）は [release-process.md](release-process.md)。
