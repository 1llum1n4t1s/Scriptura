# 設計判断

- **同意と `propose` を廃止し、保守は commit と push だけにする**: 確認の操作と二重で保守が溜まる原因だった。安全は「監視フォルダーに入れない限り動かない」「保守後検査に違反したら commit しない」で保つ。
- **リポジトリの登録をやめ、監視フォルダー（`[watch]`）で範囲を指定する**: リポジトリごとの登録・文書・ブランチ・remote の一致確認・一時停止は、操作が増えるだけで安全性に寄与しなかったため。範囲は利用者の設定だけで決め、走査はしない。範囲の拡大は二段階確認し、拡大前に範囲外だった push は処理しない。理由・規則・移行は [watch-folders.md](watch-folders.md)。
- **Web サイトには CHANGELOG.md を作らず、サイトは利用者がリポジトリごとに指定する**: 目印による自動判定は、見逃しと誤検出の両方が出るため。リポジトリごとの指定は登録の廃止に対する、削除を安全にするための例外。規則は [changelog-contract.md](../agents/changelog-contract.md)。
- **旧設定（schema 1〜3）は読み込み時に schema 4 へ変換し、登録は引き継がない**: 登録を勝手に監視フォルダーへ読み替えると、利用者が意図しない範囲に自動 commit が広がりうるため（利用者の決定）。保存は hook が 1 回だけ行い、閲覧・`status`・`doctor` は書かない。`<state>/proposals/` は触らない。
- **hook の経路で tokio を使わない**: hook・CLI は同期の Rust だけ。tokio は `ui::run` の中だけで、feature `ui` なしでは axum・askama・tokio をリンクしない。
- **Setup 版の適用はログオン時と管理画面の「更新をインストール」だけにする**: Velopack の適用が他プロセスを強制終了するため、日中は自動適用しない。ログオン時の常駐は `busy` で更新を止めないよう、適用しなかったときだけ後から起動する。詳細は [setup-installer-velopack.md](../agents/setup-installer-velopack.md)。
- **管理画面の終了は実行中の `run-now` ジョブを待つ**: worker を止めないため。
- **常駐は OS の API を直接使う**: crate を足さず、Linux は対応しない。API・セッションの失効・ログオン時の起動は [resident-tray.md](resident-tray.md)。
- **worker の `max_budget_usd` は持たない**: 使用量はタイムアウトとモデル・effort で調整する（既定は Sonnet の medium、1200 秒）。廃止したキーは未知キーと同じく拒否する。
- **worker のモデル名・effort は選択式にする**: 固定表から選ばせる。モデル一覧の取得は、`ANTHROPIC_API_KEY` が既にあるときだけ、明示の更新操作（POST）でだけ行い、結果はメモリだけに置く。保存済みの未知の値は残し、新しい値は固定表・取得結果・保存済みのどれにも一致しなければ拒否する。
- **上限・必須見出しの違反で保守を止めず、再実行・分割・警告つき commit で完了させる**: 止めると HEAD が進んで以後保守されなくなるため。詳細は [limit-violation-handling.md](limit-violation-handling.md)。
- **分割先の新規ファイル名は worker が内容に合わせて付け、Rust が形式と件数を検査する**: 固定の候補だと `section-NN.md` のような名前になるため。違反は権限モードに関係なく commit しない。詳細は [split-file-naming.md](split-file-naming.md)。
- **分割は種類ごとの許可制（`allow_split`）にし、README は既定で分割しない。OFF の種類が既に分割済みなら親文書へ統合する**: README は 1 ファイルで読まれる文書で、詳細を別ファイルへ移すと読み手に届かないため。他の種類は既定で許す。AGENTS も、大きくても統合する。詳細は [split-dir-contract.md](../agents/split-dir-contract.md) と [split-merge-contract.md](../agents/split-merge-contract.md)。
- **文書の上限は、利用者が書いた `max_chars` / `max_bytes` だけにする（隠れた上限を持たない）**: 上限を書いていない種類は、AGENTS も含めて上限なし。初期値と優先順位は [limit-violation-handling.md](limit-violation-handling.md)。
- **保守履歴は「worker を起動した保守」と「失敗した回」だけを、結果と範囲だけで残す**: worker を起動せず失敗もしない回は残さない（同条件の失敗は 1 行にまとめる）。本文・差分は複製せず、パス・行数・範囲・コミット・理由だけ持つ。書き込みはベストエフォートにする。上限はリポジトリごと 200 件・全体 2,000 件。状態 DB の版は上げず表だけ足す。
- **Git の読み取りの重複は、状態を変える操作を挟まない 1 つの連鎖の中だけで省く**: Windows の git 起動は約 40ms で、1 回の保守が数十回起動するため。共有は構造体・引数で明示し、グローバル・static のキャッシュは持たない。worker・commit・push・`restore`・fetch をまたぐ値と、安全確認の取り直しは省かない。失敗した取得は保持しない。
- **管理画面の時刻は表示だけ整える**: 保存形式（RFC 3339）と CLI の JSON は変えず、ローカル時刻で表示する。
- **プラグインのスキルは CLI を呼ぶ薄い層にする**: 判断・検証・書き込みは `scriptura <cmd> --json` に集める。
