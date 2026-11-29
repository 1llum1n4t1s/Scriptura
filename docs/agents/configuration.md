# Claude Code の settings.json

Scriptura が `settings.json` を書き換えるのは次の場合だけ。

- `connect claude-code --apply`（登録。旧 Stop 登録は外して置き換える）と `--remove --apply`（解除。Scriptura の項目だけを消す。新旧どちらの登録も外す）。
- Setup 版の自動登録・解除（`connect::register_for_setup` / `refresh_for_setup` / `unregister_for_setup`。登録時に旧 Stop 登録も外す。[setup-installer-velopack.md](setup-installer-velopack.md)）。実装は `app_update/registration.rs`。Scriptura 自身の hook だけを置き換え、プラグインが有効（`enabledPlugins` の `scriptura@*` が true）なら登録せず `plugin` を記録して起動・ログオン時に再確認し、自分の hook が残っていればそれだけを外す。`registered` でパスと版が同じなら、プラグイン無効のあいだは何もしない（`--remove` を戻さない）。アンインストールは完全パス一致の hook だけ外す。
- 旧 Stop 登録の自動移行。`hook` が Stop で呼ばれたとき `maintenance::run` が `connect::migrate_old_stop_registration` を呼ぶ。対象はユーザー単位の settings.json に自身の Stop hook があるときだけ（Setup 版は対象外。プラグイン有効時は外すだけで新登録しない）。実行中の本体を完全パス一致で指す Stop hook があるときだけ移行し、登録は実行中のパスで行う。
- 移行直前の内容は `settings.json.scriptura-migration-backup[-N]` へ必ず残す。rename の直前に再読込みし、変わっていたら次の Stop に任せる。移行できたときだけ 1 回通知し、状態フォルダー・DB には触れない。
- 登録する hook の形は OS で分ける（`connect::REGISTERED_FORM`）。Windows は exec form（`command` は `/` 区切りの実行ファイルの絶対パス、`args: ["hook"]`）。シェルを通さないので Git Bash は要らないが、Claude Code 2.1.139 以上が必要（Git Bash の無い環境で PowerShell の push を拾うのは 2.1.147 以上）。macOS・Linux は shell form（`"<パス>" hook` の 1 文字列。`/bin/sh` で動くので版を問わない）。`$` などを含むパスは登録しない。どちらの形も Scriptura の登録として検出・置き換え・解除の対象にし、登録・更新時はその OS の形へ揃える（Windows の旧 shell form は Setup 版の更新時に exec form へ置き換わる。macOS・Linux の shell form は書き換えない）。`connect claude-code --json` の `args` は Windows でだけ出る。
- settings.json がシンボリックリンクなら実体を書き換えてリンクを保つ。リンク先を解決できなければ書かない。rename の直前に実体を読み直し、読んだ時点から変わっていれば書かずにエラーにする。書き込みの一時ファイルは `config::write_atomic`（実体と同じフォルダー）を使う。`settings.json.scriptura-backup` の退避は、この読み直しで変わっていないと確かめた後・書く直前に作る（拒否のときは退避も作らない）。
- 別の設定を壊さない。壊れた JSON は書き換えず、最初の変更前に退避する。
