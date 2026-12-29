# 更新適用中の印

Setup 版の `app-update-applying.json`（状態フォルダー直下）。中身は `pid`・`root`（導入先。Linux は AppImage）・`from`・`to`・`created_at`（未知キー拒否、4096 バイト以下）。有効なのは `created_at` から 600 秒未満で、root が一致（区切りを揃え、Windows は大小無視した文字列が同じか、両方を `canonicalize` できて同じ実体）し、`to` が実行中の版と異なるあいだ。

- 書く: `apply_pending` が `app-update.lock` の下で、他プロセス確認の前に書く。書けなければ適用しない。
- 消す: 適用を取りやめた失敗（他プロセスあり・パッケージ無し・署名者検証・依頼の失敗）では書いた本人（pid と `to` が一致するときだけ）。成功時は残し、新しい版の after-update（Windows。ロックが取れ、`to` が自分の版のとき）か次の適用の上書きで消える。見る側は消さない（新しい印を消す競合になる）。
- 見る: `hook` の入口（`maintenance::run`。何も出力せず終了）、`run-now`（`ops.update_applying` で拒否）、自動の確認・取得（`background_cycle`）。管理外のビルドでは何もせず、状態フォルダーも作らない。
