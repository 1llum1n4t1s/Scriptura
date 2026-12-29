**日本語** | [English](README.md) | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md) | [한국어](README.ko.md) | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md) | [Português (Brasil)](README.pt-BR.md)

# Scriptura

自分のリポジトリへ push したあとに、`AGENTS.md` / `DESIGN.md` / `README.md`（と、オプトインで `CHANGELOG.md`（Web サイトに指定したリポジトリを除く）や利用者が定義したカスタムの文書）をバックグラウンドで保守するツールです。Claude Code の hook（Bash・PowerShell ツールでの `git push` の直後と、取りこぼしを回収するセッション開始時）から起動し、保守の worker には Claude Code CLI（既定は `claude -p --model claude-sonnet-5-6 --effort medium`）を使います。

- **既定は安全側**です。監視フォルダー（`scriptura watch add --path <フォルダー>` か管理画面）を指定するまで何も動かず、指定したフォルダーの配下にあるリポジトリへの push だけが対象です。確認の手順はなく、push のたびに worker が対象の文書を更新し、Scriptura が自動で commit と push をします。保守後の検査で、対象の文書以外が変わっていれば commit しません。リポジトリの登録（`enable` / `disable`）、同意の記録、以前の `propose` モード（更新案）は廃止しました（「旧設定の移行」を参照）。
- 設定は利用者のホーム配下の 1 ファイル（`config.toml`）と、同じフォルダーの `templates/` だけから読みます。リポジトリ内のファイルからの有効化・設定は読みません（他人のリポジトリを clone しただけで自動動作が始まる経路を作らないため）。
- 設定は `scriptura ui`（ブラウザーの管理画面）でも編集できます（後述）。

## 導入

### プラグイン方式（推奨）

Claude Code のプラグインとして入れると、hook と操作用のスキル（`/scriptura:setup` など）が一緒に入ります。`scriptura` の本体はプラグインに同梱されます（Windows は `bin/scriptura.exe`、macOS / Linux は `bin/scriptura` ランチャーが `libexec/` の本体を選びます。Windows でも hook が Git Bash の sh を経由する場合は、同じランチャーが `bin/scriptura.exe` へ渡します）。配布物の作り方は `xtask/`（`cargo run --manifest-path xtask/Cargo.toml --locked -- package`）を参照してください。

### Setup 版（自動更新）

Windows は `ScripturaApp-win-Setup.exe`、macOS は `ScripturaApp-osx-Setup.pkg`、Linux（x64 / arm64）は AppImage の `ScripturaApp-linux-x64.AppImage` / `ScripturaApp-linux-arm64.AppImage` を実行すると、管理者権限なしで利用者ごとに導入されます（Windows の導入先は `%LOCALAPPDATA%\ScripturaApp\current\scriptura.exe`）。配信元は `https://scriptura-updates.kagayoi.com`（Velopack のフィード `releases.<channel>.json`、チャネルは `win` / `osx` / `linux-x64` / `linux-arm64`）です。Windows の配布物は Certum の署名付き、macOS の配布物は Developer ID で署名して公証済みです。動作要件は、macOS が 11 以降の Apple Silicon（Intel は非対応）、Linux が glibc 2.39 以降です。

- **登録は自動**: 導入時（Windows はインストールのフック、macOS・Linux は導入後の引数なしの起動）に、Claude Code の `settings.json` の hook を Setup 版の実行ファイルへ向けます。置き換えるのは Scriptura 自身の hook だけです（旧単独導入 `%LOCALAPPDATA%\Programs\Scriptura\bin\scriptura.exe` を指す hook は Setup 版へ置き換わり、旧ファイルは消しません）。Windows では hook を exec form（`command` は `/` 区切りの絶対パス、`args` は `["hook"]`）で登録するので、Git Bash が無くても起動できます（Claude Code 2.1.139 以上が必要）。Windows の旧形式の登録は、更新のときに自動で置き換わります。macOS・Linux では hook をシェルのコマンド（`"<パス>" hook`）のまま登録します。Claude Code の版を問わず動き、既存の登録は書き換えません。
- **プラグインとの重複を避ける**: `settings.json` の `enabledPlugins` で `scriptura@*` が有効なら、Setup 版は `settings.json` へ登録しません（二重に保守が動くため）。プラグインを使い続けるか、プラグインを無効にして Setup 版へ切り替えるかを選んでください。無効にした後は、引数なしの起動か次回ログオンで自動的に登録します。
- **自動更新（既定 ON）**: hook の保守が終わった後に、1 日 1 回まで（成功・失敗とも 24 時間の間引き）新しい版を確認して取得だけします。**適用はログオン時だけ**で、ログオン時に起動する `scriptura update-apply`（Windows は HKCU の Run 値 `<packId> Update`、macOS は LaunchAgent `com.kagayoi.<packId>.update`、Linux は XDG autostart の `com.kagayoi.<packId>.update.desktop`）が、Scriptura の hook や管理画面が動いていないことと署名者を確かめてから適用します（再起動はしません。ただし、ログオン時の常駐を ON にしている Windows・macOS では、入れ替えの後に更新器が新しい版の常駐を起動します）。動いているものがあれば何もせず次のログオンに回します（保守中の hook を強制終了しないため）。 管理画面の「更新をインストール」（下）で、必要なときに手動で適用することもできます。更新を適用している間は、hook の保守・`run-now`・自動の更新確認を始めません。
- 状態は状態フォルダー（後述）の `app-update.json`（`auto_update`・前回の確認／失敗時刻）、`app-update.log`（診断用）、`setup-registration.json`（登録の結果）に置きます。

```powershell
scriptura update                 # 自動更新の設定・前回の確認・取得済みの版を表示する
scriptura update --check         # 間引きを無視して今すぐ確認・取得する（適用は次回ログオン、または手動の update-apply）
scriptura update --auto off      # 自動更新を切る（on で戻す）
scriptura update-apply           # 取得済みの更新を適用する（通常はログオン時に自動で動く）
scriptura uninstall-setup        # Setup 版の登録（hook・ログオン時の適用）を外す内容のプレビュー
scriptura uninstall-setup --apply
```

macOS と Linux にはアンインストーラーが無いため、`.app` をゴミ箱へ移す（AppImage を消す）前に `scriptura uninstall-setup --apply` を実行してください。Windows は「設定 > アプリ」からのアンインストールで同じ解除が自動で行われます。どちらも自分を指す（完全パス一致の）hook とログオン時の登録だけを外し、`config.toml` と状態フォルダーは残します。

### 単独の `install` / `connect`（上級者向け）

```powershell
Set-Location D:\Dev\Scriptura
cargo build --release
.\target\release\scriptura.exe install                       # 利用者ごとの導入先へ固定パスで置く
& "$env:LOCALAPPDATA\Programs\Scriptura\bin\scriptura.exe" connect claude-code          # 登録内容のプレビュー
& "$env:LOCALAPPDATA\Programs\Scriptura\bin\scriptura.exe" connect claude-code --apply  # settings.json へ登録
```

`connect claude-code --apply` は Claude Code の `settings.json`（`CLAUDE_CONFIG_DIR` または `~/.claude`）の hook に、導入先の固定パスを登録します。Scriptura の古い hook だけを hook 単位で置き換え（同じ項目に同居する別の hook は残し）、ほかの設定は保ちます。Windows では登録する hook を exec form（`command` は `/` 区切りの実行ファイルの絶対パス、`args` は `["hook"]`）にし、シェルを通さないので Git Bash は要りません（Claude Code 2.1.139 以上が必要）。Windows の旧形式（`"<パス>" hook` の 1 文字列）の登録は、`--apply` の再実行で置き換わります。macOS・Linux では従来どおりシェルのコマンド（`"<パス>" hook`）で登録します。`--json` の出力の `args` は Windows でだけ出ます。Scriptura の hook と見なすのは、実行ファイル名が `scriptura(.exe)` で、exec form（`args` がちょうど `["hook"]`）か旧形式のコマンド（`<実行ファイル> hook`）のものだけで、パスに scriptura を含むだけの別ツールは対象外です。`settings.json` がシンボリックリンクなら、実体を書き換えてリンクを保ちます。書き込みの途中で他から変更されたときは、書かずにエラーにします（もう一度実行してください）。最初の変更前に `settings.json.scriptura-backup` を作り、壊れた JSON は書き換えません。

従来の登録は毎ターン発火する Stop hook でした。`--apply` と Setup 版の登録は、Scriptura の古い Stop hook を外して 3 種類の hook へ置き換えます。Bash・PowerShell ツールの `push` を含むコマンドへの PostToolUse と PostToolUseFailure（`git push && gh pr create` のように push のあとで失敗したときに発火します）、および `startup` / `resume` の SessionStart です。`--remove` は新旧どちらの hook も外します。コマンド後の hook は、ツールごとに 1 つの権限ルール `Bash(* push*)`（`PowerShell(* push*)` も同様）で絞るので、`git push`・`git -C <path> push`・`FOO=1 git push`・`bash -lc 'git push'`・`make push` のどれも拾います。`echo push x` のような余分な一致は、新しい push が見つからず何もせずに終わります。これらの hook は非同期で、別の保守が動いているときは、先にそのリポジトリを状態 DB に「保守待ち」として登録してから、終わるまで最長 25 分待ちます。実行中の保守が終わると、その hook が自分の処理のあとに待ちの列を古い順に処理するので、待ちきれなかった push や締め切りで見送った push もあとで処理されます。同じリポジトリへの連続した push は、最新の HEAD での 1 回の保守にまとめます。保守の途中で次の commit・push が来て止まったときの残りの文書は、新しい commit がその文書に触れていない・終了後に編集されていない・staged が無い・ハード検査に違反しない、のすべてを満たせば、次の保守が引き継いで commit します（worker の実行中に書いた未コミットの編集も含みます）。`run-now` は従来どおり、別の保守が実行中ならすぐ拒否します。Claude Code の外での push や、セッションの作業フォルダー以外のリポジトリへの push（`git -C <別のパス> push`）は、そのリポジトリで次にセッションを始めたときに回収されます。旧登録の Stop hook も（待たずに）引き続き受け付け、それで呼ばれたときは、ユーザー単位の settings.json の旧登録を新しい hook へ自動で 1 回だけ移行して、メッセージで知らせます（元の内容は `settings.json.scriptura-migration-backup[-N]` に退避し、プロジェクトの `.claude/settings*.json` には触れず、`--remove` した登録は戻しません）。scriptura プラグインが有効なときは、新しい hook を足さず旧 hook を外すだけです。Setup 版は自身の登録の経路で移行します。

プラグインへ移るときは、二重に動かないよう単独登録を外します（Scriptura の項目だけを取り除き、ほかの設定には触れません）。

```powershell
scriptura connect claude-code --remove           # プレビュー
scriptura connect claude-code --remove --apply   # 書き込み
```

worker はデスクトップセッションの中継設定を引き継がないため、事前に単体 CLI で `claude auth login` を済ませてください。CLI は設定の `worker.claude_path`、なければ PATH 上の `claude`（Windows は `claude.exe`）、さらに Windows では Claude デスクトップ同梱の `%LOCALAPPDATA%\Claude-Data\claude_*\claude-code\<版>\<ハッシュ>\claude.exe` の最新を使います。

## 初回セットアップ

保守したいリポジトリを含むフォルダー（リポジトリを置いている親フォルダー、または 1 つのリポジトリ）を、監視フォルダーとして指定します。リポジトリを 1 つずつ登録する必要はありません。次のどちらかを行います。

- プラグインを導入している場合: Claude Code で `/scriptura:setup` を実行します（文書が自動で commit・push されることをチャットで確認してから `scriptura watch add` を実行します）。
- コマンドで直接:

```powershell
scriptura watch add --path D:\Dev
```

`--path` は存在するフォルダーの絶対パスです。hook が受け取ったリポジトリのルートがこのフォルダーの配下（一致を含む。区切り単位で、Windows は大文字小文字を区別しない）にあり、除外（`watch exclude add --path <フォルダー>`。配下を含む。`pause` も同じ）の配下でなく、現在のブランチが対象のとき（既定は `main` と `master`。`watch branches set <ブランチ>...` で変えられます）だけ保守します。フォルダーの走査はせず、サブモジュールは対象外です。範囲が広がる操作（フォルダーの追加・除外の解除・ブランチの追加・履歴の復元）をした時刻を状態 DB に記録し、それより前の push はあとから処理されません（`run-now` は影響されません）。以後は対象の push のたびに文書が自動で commit・push されます（「費用とデータ送信」を参照）。以前の `scriptura enable` / `disable`、`--mode`、`--accept-consent` は廃止し、指定するとエラーで拒否します。

## 設定ファイル

| OS | 場所 |
| --- | --- |
| Windows | `%LOCALAPPDATA%\Scriptura\config.toml` |
| macOS | `~/Library/Application Support/Scriptura/config.toml` |
| Linux | `$XDG_CONFIG_HOME/scriptura/config.toml`（既定 `~/.config/scriptura/config.toml`） |

`SCRIPTURA_CONFIG`（絶対パスのファイル）または `SCRIPTURA_HOME`（`<SCRIPTURA_HOME>/config.toml`）で上書きできます。通常は `watch` / `pause` / `resume` と管理画面が書き換えるので、手で編集する必要はありません。壊れた設定・未知のキー・新しすぎる `schema` は「何もしない」に倒れ、`watch add` なども書き換えずに失敗します。

保存は常に `schema = 4` です。`schema` が 1〜3・省略（以前の Scriptura が書いたもの）の設定は旧形式として読み込み時に変換します（リポジトリの登録は引き継ぎません。「旧設定の移行」を参照）。4 より新しい schema は「何もしない」に倒します。旧版の Scriptura も schema 4 の設定を読むと何もしないので、プラグイン版と Setup 版を併用している場合は両方を更新してください。

```toml
schema = 4

[watch]
folders = ["D:/Dev"]                            # 監視するフォルダー（絶対パス。空・省略なら何もしない。最大 64 件）
exclude = ["D:/Dev/Scratch"]                    # 配下を含めて対象外にする（一時停止の代わり。最大 64 件）
branches = ["main", "master"]                   # 対象ブランチ（省略時は main と master）

[defaults]
documents = ["AGENTS.md", "DESIGN.md", "README.md"]
exclude = ["private/**"]                        # 既定の機密パターンに「加算」される（`)`・空白・制御文字を含むパターンは不可）

[worker]
model = "claude-sonnet-5-6"
effort = "medium"
timeout_secs = 1200                             # 60..=1500（hook の 1800 秒より短く）
permission = "restricted"                       # restricted / bypass
claude_path = ""                                # 空なら PATH から探す（指定は絶対パス）
```

`folders` と `exclude` は絶対パスで、相対パス・空の項目・重複（正規化後）があると設定全体が不正になり、何もしません。`defaults.documents`・`[kinds.*]`・`[worker]` は監視対象のすべてのリポジトリに共通で、リポジトリごとには変えられません。

## 文書の種類

保守する文書は「種類」で管理します。

管理画面では、同じ設定を「設定」の「文書」タブで編集できます（既定の対象の文書 `defaults.documents` もここで決めます）。種類の一覧の表では、上限（`max_chars` / `max_bytes`）・タイミング（`timing.when`）・分割（`allow_split`・`split_hint_percent`）をその場でまとめて変えられ、そのほかの項目も、各行の「詳細設定」を開けば一覧からまとめて保存できます（リポジトリの画面の種類名のリンクは `?tab=kinds&open=<id>` で、その行の詳細設定を開きます。テンプレートの中身の編集と、カスタム種類の削除も詳細設定にあり、新しい種類は表の末尾の行から追加します）。

| 種類 | 対象 | 既定 |
| --- | --- | --- |
| `agents` / `design` / `readme` | 従来どおり（`AGENTS.md` と個人 override、スコープ付きの `AGENTS.md` / `DESIGN.md`、ルートの `README.md`） | 有効（`defaults.documents` の既定は、この 3 種のまま） |
| `changelog` | ルートの `CHANGELOG.md` | **オプトイン**（`documents` に `CHANGELOG.md` を挙げたときだけ） |
| カスタム（`[kinds.<id>]`） | `paths` に固定パスで挙げた文書（最大 20 種。id は英小文字で始まる英小文字・数字・ハイフンの 32 文字以内） | `documents` に id を挙げたときだけ |

対象の種類は `defaults.documents` に、文書名（`"CHANGELOG.md"`）か id（`"changelog"`、カスタムは id）で挙げます。従来の 3 種だけの構成は、種類ごとの設定を何も書かなければ従来と同じ動作（worker へ渡すプロンプトも同一）です。

### 種類ごとの設定（`[kinds.<id>]`）

利用者の `config.toml` だけから読みます。全項目が省略可で、組み込みの種類は固定の既定に重ねます。未知のキーは拒否されます。

| キー | 内容 |
| --- | --- |
| （種類の id） | カスタム種類の id は英小文字で始まり、英小文字・数字・`-` だけの 32 文字以内。予約語 `new` は使えません（管理画面の URL と衝突するため）。 |
| `paths` | カスタムの対象パス（1〜10 件・必須）。組み込みには書けません。ASCII の英数字と `. _ / -` だけ・相対パス・拡張子は `md` / `markdown` / `mdx` / `txt` / `rst` / `adoc`。`.git` 配下、組み込みの対象と同じ文書（`AGENTS.md` など）、機密パターンや `exclude` に一致するパス、種類間の重複は拒否します。 |
| `guidance` | 何を書く文書か（カスタムは必須・1000 字以内）。組み込みには書けません。 |
| `create_if_missing` | 対象が無いとき新規作成してよいか（組み込みは true、カスタムは false）。false なら、対象が無い間は許可パスにもプロンプトにも出しません。 |
| `template` | `"builtin"` / `"none"` / `"templates/<名前>.md"`。後述。 |
| `max_chars` / `max_bytes` | 文書の上限（文字数・バイト数）。両方書けば両方適用します。キーが無ければ上限なしで、AGENTS も同じです。新しく作る `config.toml` には `[kinds.agents]`・`[kinds.design]` に `max_chars = 3000` を書き、管理画面の種類の表の末尾で新しく追加するカスタム種類の初期値も 3000 です（既存の設定は書かれている値のまま）。 上限は種類ごとにだけ設定します（`[defaults]` の `max_chars` / `max_bytes` は廃止し、残っていても使わず、次の保存で消します）。管理画面の種類の表には、CHANGELOG 以外の種類に最大文字数・最大バイト数の欄があり、空欄で保存するとキーを消して上限なしになります。 |
| `allow_split` | 親文書から詳細を分割先へ移すことを許すか。既定は `readme` だけ OFF、`agents`・`design`・カスタム種類は ON です。`changelog` には使えません。このキーを書いた設定は 1.0.21 以前では読めません。 |
| `split_dir` | 上限を超える詳細を移してよいフォルダー（既定は `docs/<id>`。`allow_split` が ON で、`max_chars` / `max_bytes` を設定した種類だけ。`changelog` には使えません）。1 ファイル 1 話題で 20 件までです。 |
| `split_hint_percent` | 上限（`max_chars` / `max_bytes` のどちらか）のこの割合を超え、上限未満の文書に、上限に達する前の分割を提案する割合（違反ではありません）。値は 50・60・70・80・90 と 0（提案しない）で、キーが無ければ 80、ほかの値は設定の誤りです。上限の無い種類、`allow_split` が OFF の種類、`changelog` には関係しません。管理画面の種類の表（CHANGELOG 以外）にドロップダウンがあります。このキーを書いた設定は 1.0.22 以前では読めません。 分割が ON の種類では、親文書が上限のこの割合より 30 ポイント以上低いときに分割ファイルの中身を親文書へ寄せ戻す基準にもなります（0 のときは 80 とみなします）。 |
| `instructions` | 追加の編集指示（2000 字以内）。`[defaults] instructions`（全種類共通）と 2 段で、プロンプト末尾の「利用者設定由来」の枠にだけ入ります。対象パス・安全規則・commit と push の扱いは変えられません。 |
| `language` | 文書の言語（`ja` / `en-US` など）。省略時は既存の文書に従います。画面・出力の言語とは別で、worker へのプロンプトは英語ですが、この設定の挙動は変わりません。 `[defaults]` の `language`（「文書」の共通設定のドロップダウン）を設定すると、すべての文書に 1 つの言語が適用され、この種類ごとの値より優先します。種類ごとの値は、種類の一覧の「詳細設定」で選べます。 |
| `required_headings` | 保守後に存在を検査する見出し（20 件以内）。 |
| `timing` | 実行タイミング。後述。 |
| `changelog` | CHANGELOG の設定（`changelog` 種類だけ）。後述。 |

`allow_split` が OFF の種類で、すでに分割ファイル（明示した `split_dir`、無ければ `docs/<id>` 直下の追跡済みの `*.md`）があれば、次の保守で親文書へ統合して分割ファイルを削除します。AGENTS も、大きくても統合します。README は既定で分割しないため、`docs/readme` へ分割済みの README は次の保守で統合されます。分割を続けるときは `[kinds.readme]` に `allow_split = true` を書いてください。管理画面の種類の表には「分割を許可」のチェックがあり、`docs list --json` / `docs show --json` は `allowSplit` を出します。 分割が ON で上限（`max_chars` / `max_bytes`）がある種類でも、親文書に余裕がある（上限に対して `split_hint_percent` より 30 ポイント以上低い。0 は 80）ときは、worker に分割ファイルの中身を親文書へ寄せ戻すよう伝えます（戻した後は 10 ポイント低い値までが目安）。空にされた分割ファイルは次の commit で削除します。親文書を変えずに分割ファイルを空にする・消すと、その保守の出力は破棄されます。

**テンプレート**は設定フォルダー配下の `templates/<名前>.md` だけを指定できます（リポジトリ内のファイルや任意の絶対パスは不可。CHANGELOG の `builtin` は Keep a Changelog 形式の埋め込みテンプレート）。実行時に、リンクでない通常ファイル・16 KiB 以内・UTF-8・改行とタブ以外の制御文字なし・`<<<` を含まない・リポジトリの外、を検査し、1 つでも満たさなければ worker を起動せず、処理済み位置も進めずに見送ります（ファイルを直すと次回処理します）。テンプレートは新規作成のときの構成として使い、既存の文書では既存の構成を優先します。

### 保守後の検査

上限（`max_chars` / `max_bytes`）・`required_headings`・リリース済みの CHANGELOG エントリの不変は、worker の権限モード（`restricted` / `bypass`）に関係なく Rust が検査します。上限・必須見出しが残って違反しているときは、同じ hook の中で違反だけを直す worker の再実行を最大 2 回行い、それでも残れば警告つきで commit・push します（警告は hook の通知、`run-now --json` の `warnings`、履歴に出ます）。リリース済みの CHANGELOG エントリを変えたときは、worker の出力を破棄して commit せずに完了します。

### タイミング（`[kinds.<id>.timing]`）

| キー | 内容 |
| --- | --- |
| `when` | `push`（既定。push のたび）/ `release`（リリースのタグが出たとき）/ `manual`（`run-now` のときだけ） |
| `paths` | glob の配列。今回の push 範囲の変更パスのどれかに一致したときだけ対象（省略時は条件なし） |
| `min_interval_hours` | 前回完了からの最小間隔（0〜720 時間） |

対象が存在せず新規作成も許されない CHANGELOG・カスタム種類は判定に入れず、処理する文書が 1 つも無ければ worker を起動せずに処理済み位置だけを進めます（`kind_runs` も記録しません）。worker の失敗などで保守を再開するときは、最初に期限が来た種類（状態に記録）だけで再開します。

条件はすべて AND で評価します。`release` は、`release_tag`（CHANGELOG 以外の種類は `v*`）に合うタグが push 位置から到達でき、そのタグに対応する節がまだ `CHANGELOG.md` に無いときです（CHANGELOG 以外の種類も同じ基準なので、リリース手順がタグを打つ前に版の節を書く運用では、それらの種類の `release` は来ません）。期限が来た種類だけを 1 回の worker でまとめて処理し、どの種類も期限前なら worker を起動せず処理済み位置だけを進めます。最終完了時刻は状態 DB の `kind_runs` 表に種類ごとに持ち、保守待ちのリポジトリは `poll_queue` 表に持ちます（状態 DB の版は変わりません）。

評価するのは新しい push を検知したときと `run-now` のときだけです。そのため最小間隔は「間隔が過ぎたあとの**次の push** で実行する」の意味で、時間が経っただけでは動きません。期限前の push の変更は次回へ持ち越されませんが、worker は push 範囲の差分全体を見て文書を更新します。`run-now` はタイミングを無視して有効な種類をすべて処理します。

### CHANGELOG の保守（`[kinds.changelog.changelog]`）

- 既存の形式を踏襲します（新規作成のときだけ Keep a Changelog の組み込みテンプレート）。1 回の push ごとの更新は `Unreleased` 節だけで、worker はリリース済みの節を変更できません。Rust が保守の前後を比べ、リリース済みの節が 1 バイトでも変わっている・消えている・順序が入れ替わっている、リンク参照定義が失われている場合は上の検査に違反として扱います（commit しません）。
- 履歴は `CHANGELOG.md` を最後に変更したコミットから今回の push までを、Rust が集めて**信頼できないデータ**としてプロンプトに渡します（コミット件名・変更パス・範囲内のタグ。全体 48 KiB まで）。restricted の worker は `git log` を実行できないためです。Scriptura 自身の保守コミットは除きます。
- `on_release = "promote"`（既定）: 範囲内のタグに対応する版の節がまだ無ければ、`Unreleased` の内容をその版の節へ移します。節が既にあれば何もしません（リリース手順が先に書いていても同じ結果になります）。`ignore` は版の節を作りません。
- `backfill = "tags"`（既定）: `CHANGELOG.md` が無いとき、到達できるタグを新しい順に `backfill_max_releases`（1〜50、既定 20）件まで、隣り合うタグ間のコミットを合計 `backfill_max_commits`（1〜1000、既定 300）件まで遡って版ごとの節を作ります。`none` は遡りません。`format`（`existing` / `keep-a-changelog`）、`release_tag`（既定 `v*`）も指定できます。
- ファイル名は Git 上の綴りを大文字小文字を区別せずに解決します（`Changelog.md` なども対象）。綴りを 1 つに決められないとき、編集前の内容を Git から読めないときは、検査不能として違反扱いにします。`CHANGELOG.md` が Git に無視（ignore）されている場合は、worker を起動せずに新しい保守を見送ります。
- 版とタグの照合は、`release_tag` の固定接頭辞（`v*` の `v`、`release-*` の `release-` など）を除いた版名（`## [1.2.0]`）でも一致とみなします。`## Version 1.2.0`・`## 2026-01-01 (v1.2.0)`・`## [v1.2.0]` のような見出しも、タグ `1.2.0` に対応します。BOM で始まる文書の 1 行目の見出しも認識します。違反の理由は見出しの文字列を出さず、「n 番目の版の節」のように番号で示します。リリース済みの節のリンク参照定義は、内容と順序が保たれ、既存のラベルが再定義されていないことも検査します。
- 限界: タグだけの push（`git push --tags`）は検知できません。次のブランチの push か `--follow-tags` で反映されます。`CHANGELOG.md` を保守する場合、リリース手順が同じファイルを更新すると競合することがあります（`doctor` が注意を出します）。
- **Web サイトには CHANGELOG.md を作らない**（`skip_sites`。キーが無ければ ON、と `sites`）: サイトは自動判定しません。管理画面のリポジトリ詳細のボタン「Web サイトとして扱う」で指定し（「Web サイトの扱いをやめる」で解除）、または `sites` にリポジトリのルートを書きます（絶対パス、最大 64 件。監視フォルダーの真の祖先は不正で、同じパスは可）。CLI コマンドはありません。手で編集した場合は、確認なしで次の保守から効きます。働くのは、`changelog` 種類が有効で、`skip_sites` が ON で、リポジトリが指定済みかつ監視範囲内（サブモジュールを除く）のときだけです。そのリポジトリでは CHANGELOG の生成も追記もせず、ルート直下の追跡済み `CHANGELOG.md` を通常の保守の commit・push で削除します。追跡済みで未コミットや stage 済みの変更があるもの、ignore されていない未追跡のものは消さず、push のたびに通知します。ignore されたものは残ります。保守が失敗した場合は HEAD から戻ります（次の保守で戻る場合があります）。`packages/*/CHANGELOG.md` などは対象外です。削除する回は、有効な AGENTS・README・DESIGN（`when = manual` を除く）もタイミングに関係なく処理し、CHANGELOG へのリンクや記録を求める規則を外します。`skip_sites` か `sites` を書いた設定は 1.2.5 以前では読めません。

### 設定例（schema 4）

```toml
schema = 4

[watch]
folders = ["D:/Dev"]

[defaults]
documents = ["AGENTS.md", "DESIGN.md", "README.md", "CHANGELOG.md", "architecture"]
instructions = "文体は常体で、推測を書かない"      # 全種類共通の追加指示

[kinds.agents]
max_bytes = 20000

[kinds.changelog]
max_chars = 40000
instructions = "利用者に見える変更だけを書く"
[kinds.changelog.timing]
when = "push"
[kinds.changelog.changelog]
on_release = "promote"
backfill = "tags"

[kinds.architecture]                              # カスタム種類
guidance = "システム構成・責務・データフローを記載する"
paths = ["docs/ARCHITECTURE.md"]
create_if_missing = false
template = "templates/architecture.md"            # 設定フォルダー配下
max_chars = 15000
required_headings = ["概要"]
[kinds.architecture.timing]
paths = ["src/**", "Cargo.toml"]
min_interval_hours = 24
```

## 設定の書き込みと変更履歴

設定の書き込みは、CLI・管理画面のどちらも同じ経路（`src/ops.rs` と `config::update_in`）を通ります。状態フォルダーの `config-lock.sqlite3` で書き手を直列化し、管理画面は表示時の版（ファイルの SHA-256。ファイルが無ければ `missing`）を照合して、他で変更されていれば保存せずに再読み込みを案内します（CLI は版を照合しません）。保存の直前に、変更前の内容を状態フォルダーの `config-history/` へ退避し（50 件保持）、保存はアトミックです。壊れた設定は書き換えません。内容が変わらない操作は保存も退避もしません。履歴は管理画面の「設定の変更履歴」から差分の確認と復元ができ、復元前の内容も履歴に残ります。復元で監視の範囲が広がる場合（フォルダーの追加・除外の解除・ブランチの追加）は、範囲が広がる前の push をあとから処理しないよう、保存の前にその時刻を記録します。

## 管理画面（`scriptura ui`）

```powershell
scriptura ui [--port <n>] [--no-open] [--tray]
scriptura ui --autostart on|off
```

リポジトリ・履歴・設定（文書を含む）・診断をブラウザーで扱う画面です（9 言語。フッターの言語の選択欄（Cookie に保存）→ ブラウザーの `Accept-Language` → 英語の順で表示言語が決まります）。既定では常駐せず、起動したコマンドが画面の「終了」・Ctrl+C・60 分の無操作のいずれかで終わります（`--tray` を付けると常駐します。下記）。hook は画面の有無を見ません。cargo feature `ui`（既定で有効）で、`--no-default-features` でビルドすると含まれません（`scriptura ui` は拒否して終了します）。

- **待ち受け**: `127.0.0.1` だけ（既定のポートは 7468、`--port 0` で空きポート）。ポートが使用中なら終了します。
- **常駐（`--tray`）**: Windows はタスクトレイ、macOS はメニューバーにアイコンを置いて常駐します（Linux は未対応で、`--tray` は拒否して終了します）。アイコンのクリックで管理画面を開き、右クリックのメニューから「管理画面を開く」「更新を確認」（Setup 版のみ。「アプリと更新」の「アプリの更新」パネルを開き、自動で確認を始めます）「終了」を選べます。常駐中は無操作でも終了しません。セッションも失効しません（開いたままのタブはログインしたままです）。アイコンから開くたびに使い捨て鍵を発行し直します（発行し直した鍵は 5 分で失効し、使われなかった前の鍵は無効になります）。ポートが 0 でないときは、アプリ・PC・ブラウザーを再起動してもログインが保たれ、ピン止めしたタブもログインしたままです（Cookie `scriptura_resident_<port>`（`HttpOnly; SameSite=Strict; Path=/`、有効期間 400 日。画面を開くたびに延長）を、状態フォルダーの `ui-sessions-<port>.json` に保存した最大 16 件のセッションの SHA-256 と照合します）。「終了」ではログアウトしません。すべてのログインを無効にするには、終了してからこのファイルを削除します（サーバー側ではログインは期限切れにならず、17 件目の追い出しかこの削除まで有効です。実行中に消しても効きません）。Windows では、既定のポートで常駐中にもう一度 `scriptura ui --tray` を実行すると、2 つ目は起動せず、常駐中の側がブラウザーを開きます。端末以外（スタートメニューなど）から起動されたときは、コンソール窓を持たないプロセスとして起動し直します。
- **ログオン時の常駐（Setup 版のみ・既定は ON）**: `scriptura ui --autostart off` か、「アプリと更新」のチェックボックスで OFF にしない限り常駐します（状態フォルダーの `app-update.json` の `tray_autostart`。以前に保存した明示的な OFF は保たれ、値が無い・読めないときは ON として扱います）。ログオンエントリは増やさず、ログオン時の `update-apply` が終わったあとに常駐を起動します（常駐が先に起動すると、導入先で他のプロセスが動いている扱いになり、更新が適用されないためです）。更新を適用したログオンでは、入れ替えのあとに更新器が新しい版の常駐を起動します。Setup 版のスタートメニュー（引数なしの起動）は、案内を表示したあと、管理画面を常駐させてブラウザーで開きます。常駐中は Scriptura が導入先で動き続けるため、取得済みの更新が適用されるのは次のログオンか、「アプリの更新」パネルの「更新をインストール」を押したときです（下）。プラグイン同梱・単独 `install` の実行ファイルでは `--autostart` は使えません（`ui --tray` での常駐はできます）。
- **「アプリの更新」パネル（Setup 版のみ）**: 「アプリと更新」（`/settings/app#updates`）の「アプリの更新」パネルに、現在の版、自動更新とログオン時の常駐のチェックボックス、「更新を確認」ボタン、「更新をインストール」ボタン（新しい版があるときに表示）があります。確認は 24 時間の間引きを無視し、取得はしません。インストールは取得と署名者の検証をしたうえで、導入先から他の Scriptura のプロセス（hook・worker・別の管理画面）が動いておらず、run-now の実行中でもなければ、更新器に適用を依頼して管理画面を終えます（そうでなければ何もせず、あとでもう一度試すよう案内します。強制終了はしません）。常駐しているときは更新器が新しい版を起動し、開いているタブは再起動が終わると自動でログインし直します（戻らないときは、トレイ（メニューバー）のアイコンから管理画面を開き直してください）。端末から起動した管理画面は終了するだけです。トレイのメニューの「更新を確認」は `/settings/app?check_updates=1#updates` を開き、自動で確認を始めます。JavaScript が無くても同じボタンで操作でき、結果は別の画面に表示されます。Setup 版以外では、パネルは「Setup 版でのみ使えます」と表示するだけです。
- **保護**: 起動ごとの使い捨て鍵の URL（`/auth?key=…`）を一度だけ使えるセッション Cookie（`HttpOnly; SameSite=Strict`）へ交換します（Cookie が無ければ 401）。Host は `127.0.0.1:<port>` か `localhost:<port>` だけ、Origin があれば同一オリジンだけ、POST は同一オリジン（`Origin` か `Sec-Fetch-Site`）に加えて CSRF トークンが必須です。CSP・`nosniff`・`no-store` などの応答ヘッダーを付け、秘密値は表示しません。Cookie はブラウザーの仕様上ポートで分離されないため、同じ PC の 127.0.0.1 の別ポートで動くサービスにも送られます（同じ利用者のプロセスは元々設定ファイルを触れるので、問題になるのは権限の違うローカルサービスだけです）。
- **競合**: 保存は表示時の版を照合し、他で変更されていれば再読み込みを案内します。
- **確認画面**: 監視範囲が広がる操作（フォルダーの追加・除外の解除・ブランチの追加。配下のリポジトリの文書が自動で commit・push されます）、権限の `bypass` への変更、カスタム種類の対象パスの追加、`run-now`（およびこれらを含む版への履歴の復元）は、最初の送信では書き込まず、変更点の一覧を示して 1 回限りの確認（10 分間有効）を求めます。ファイルの削除が起きる Web サイトの指定、`skip_sites` の OFF から ON への変更、CHANGELOG 種類を保守対象へ戻す保存、`sites` が増える履歴の復元や CHANGELOG・`skip_sites` を再び有効にする履歴の復元も同じです。
- **画面**: 画面の上の帯に全行き先を常に表示します（テーマ・表示言語の選択欄と「終了」は画面の下の帯）。【見る】ホーム（警告・次にやること・実行中・待機中の保守とプロセスのリアルタイム表示・最近の保守・リポジトリの状態。監視フォルダーが空なら追加を案内します）/ リポジトリ（状態 DB に記録のあるリポジトリの一覧と状態。詳細画面（`/repos/view?root=…`）は操作（`run-now`・一時停止＝除外に追加／再開＝除外を解除）を見出しに置き、内部情報は折りたたみます。リポジトリの登録・有効化・解除の画面と、古い画面からの送信は廃止し、何も保存せず読み込み直しを案内します）/ 保守履歴（結果・コミット・理由）。【設定】監視の範囲（`/watch`。監視フォルダー・除外・対象ブランチ・Web サイト指定の編集）/ 文書（既定の対象・言語・上限・共通の指示・除外を 1 つのフォームで保存します。「文書の種類」は別のタブ（`?tab=common` / `?tab=kinds`）で、種類の追加・編集・削除と `templates/` のテンプレート編集を行います。各行の詳細設定は実際に効く値を（読み取り専用で）表示し、既定と同じ値は未設定として保存します）/ 保守の実行 / アプリと更新（更新・ログオン時の常駐・版・設定ファイル。`/settings/app`）。【点検】診断 / 設定の変更履歴（変更履歴・差分・復元）。各画面は見出しの直後に「ここでできること」を 1 行で示します。以前の「全般」（`/settings/general`）・「文書の種類」「更新案」「同意」の画面は廃止しました（古い URL は 404 を返します）。「保守の実行」画面のモデルと effort は入力ではなく一覧から選びます。モデルの一覧は固定の一覧で、環境変数 `ANTHROPIC_API_KEY` が既にあるときは「モデル一覧を更新」ボタンで Anthropic API から最新のモデルをメモリへ取得します（キーは保存も表示もせず、画面を開いただけでは通信せず、一覧にない保存済みの値は「一覧にない値」として残します）。時刻は画面を動かす PC のローカルタイムゾーン（`YYYY-MM-DD HH:MM`）で表示し、保存形式と CLI の JSON は変えません。`run-now` は時間がかかるためバックグラウンドで実行し、画面で状態を確認できます。
- **保守履歴**: worker を起動した保守と、保守を試みて失敗した回（hook と `run-now`）を 1 回ずつ状態 DB（`maintenance_runs`）に記録し、「保守履歴」に表示します（リポジトリで絞り込み、50 件ずつ）。契機・種類・結果（反映済み / 変更なし / 棄却 / 保留 / 失敗 / 結果不明）・文書の追加・削除行数・範囲と結果のコミット・理由を載せます。文書の本文や差分は保存しません。リポジトリごとに新しい順で最大 200 件、全体で 2,000 件を残し、同じ失敗の繰り返しは 1 行にまとめて「×回数」で示します。worker を起動せず失敗もしなかった回（期限が来た種類が無いときなど）は記録しません。

## 出力の言語

CLI・hook・インストーラー案内の出力は 9 言語（ja・en・zh-CN・zh-TW・ko・es・fr・de・pt-BR）に対応します。言語は `SCRIPTURA_LANGUAGE` → `LC_ALL` → `LC_MESSAGES` → `LANG` → OS の表示言語 → 英語の順で決まります。管理画面は上記の独自の順で決まります。機械が読む JSON のキー・値（`status`・`outcome`・doctor の `id` など）は訳しません。

## コマンド

`ui` 以外のコマンドに `--json`（機械可読の JSON を 1 つ出力）を付けられます。成功は終了コード 0、利用者の誤り・拒否は 1 です。出力に秘密値は含まれません。

| コマンド | 内容 |
| --- | --- |
| `watch list` | 監視フォルダー・除外・対象ブランチ（省略時の main・master を含む実効の値）を表示する。 |
| `watch add --path <folder>` / `watch remove --path <folder>` | 監視フォルダーを追加 / 削除する（存在するフォルダーの絶対パス。最大 64 件）。追加は範囲が広がるので、それより前の push は処理されない。 |
| `watch exclude add --path <folder>` / `watch exclude remove --path <folder>` | 配下を含めて対象外にする / 除外を解除する（解除は範囲が広がる）。 |
| `watch branches set <branch>...` / `watch branches reset` | 対象ブランチを設定する / 既定（main・master）へ戻す（ブランチの追加は範囲が広がる）。 |
| `pause [--repo <path>]` / `resume [--repo <path>]` | そのリポジトリ（`--repo` 省略時は cwd のリポジトリ）を除外へ追加 / 除外から解除する。廃止した `enable` / `disable`（リポジトリの登録）と `--mode` / `--accept-consent`、`review` / `apply` / `discard` コマンドはエラーで拒否する（`<state>/proposals/` に残ったパッチは `git apply` で当てられる）。 |
| `status` | 導入状態・設定・監視の範囲（`watch`: `folders`・`exclude`・`branches`・`effectiveBranches`）・worker 設定・設定ファイルが旧形式のままか（`legacy`）と、Setup 版の情報（`setup`: 管理下か・packId・版・実行ファイル・自動更新・ログオン時の管理画面の常駐（`trayAutostart`）・前回の確認／失敗時刻・取得済みの版・登録の結果・旧単独導入の残存）を表示する。`installedVersion` は単独 `install` の記録（`install.json`、無ければ以前の版の `current.json`）。 `installForm` は実行中のバイナリの導入の形（`setup` = Setup 版、`standalone` = 単独 `install`、`other` = プラグイン同梱・開発ビルド）で、`installed` は単独 `install` の導入先に実行ファイルがあるかだけを表します。 |
| `doctor [--verify]` | 環境と設定を診断する（後述）。 |
| `run-now [--repo <path>] [--documents <id,...>]` | push を待たず、いま 1 回保守を実行する（監視フォルダーの配下で除外されておらず、現在のブランチが対象のリポジトリだけ。それ以外は理由を示して拒否する。タイミングは無視して有効な種類をすべて処理する）。文書は通常の実行と同じく commit・push される。`--documents` で処理する種類を絞れる（未定義・このリポジトリで無効な種類は worker を起動せず拒否）。**注意**: 絞った `run-now` も処理済み位置を進めるので、絞り込みの外の種類はその push について保守されない。成功すると `outcome` は `completed`。Web サイトに指定したリポジトリでは `--documents changelog` を断る。 |
| `recover --repo <path> [--apply] [--json]` | fail-closed で止まった保守の記録（結果不明の commit・push、index を戻せなかった、中断の原因を特定できない、など）から、利用者が自分で状態を確かめたうえで抜けるためのコマンド。`--apply` なしは記録（段階・エラー・関係するコミット・変わった文書・index に残ったパス・中断した worker の終了確認・記録の HEAD と現在の HEAD）を表示するだけで、何も書かない。`--apply` は記録だけを消して complete にし、作業ツリー・index・コミット・ref・remote・設定・カーソルは変えず、commit・add・push も再実行しない。消した後は次の push か `run-now` から保守を再開する（同じ push が新しい保守として扱われる）。HEAD が upstream より先に進んだまま止まった記録は、消した後も push するか元に戻すまで保守が再開しない。設定を読まないので、監視外・除外中のリポジトリの記録にも使える。中断した worker がまだ動いている・別の保守が実行中・更新の適用中・未知の段階の記録（新しい版が書いたもの）は exit 1 で拒否する。`--apply` が拒否される条件（中断した worker が動いている・未知の段階）のとき、`--apply` なしの表示は理由を示して exit 0 で終わる。worker の終了を確認できない環境（`pwsh`・`ps` が使えない）では、`--apply` を付けたことを利用者の確認とみなして消し、表示時に注意を出す。記録が無い・完了済みなら「記録はありません」で exit 0（何も書かない）。`--json` は `ok`・`repo`・`phase`・`error`・`commits`（`kind`・`sha`）・`changedPaths`・`indexPaths`・`workerCheck`・`recordHead`・`currentHead`（取れなければ null）・`applied`・`message` を出す。CLI だけで、管理画面のボタンとプラグインのスキルは無い。 |
| `docs list [--repo <path>]` / `docs show <id> [--repo <path>]` | 文書の種類（組み込み・カスタム）の一覧と 1 件の詳細を表示する（有効・無効、対象パスと存在、上限、タイミング、テンプレートの状態、最終完了時刻。`show` は設定した指針・追加指示の本文も出す。読み取り専用で、文書の内容は出さない）。 |
| `ui [--port <n>] [--no-open] [--tray]` / `ui --autostart on\|off` | 管理画面を起動する（前述。`--tray` で常駐）/ Setup 版のログオン時の常駐を切り替える。`--json` は使えない。 |
| `connect claude-code [--apply] [--executable <絶対パス>]` / `--remove [--apply]` | settings.json の hook を登録（Scriptura の古い hook は hook 単位で置換）/ Scriptura の hook だけ解除する。`--apply` を付けるまでプレビュー。 |
| `update [--check] [--auto on\|off]` | Setup 版の自動更新の状態を表示する / 今すぐ確認・取得する（適用はしない）/ 自動更新を切り替える。 |
| `update-apply` | 取得済みの更新を、Scriptura の他のプロセスが動いていないときだけ署名者を確かめて適用する（ログオン時に自動で起動。結果は JSON 1 行で `status` は `unmanaged` / `disabled` / `nothingPending` / `busy` / `untrusted`（終了コード 2）/ `applied` / `error`（終了コード 1））。 |
| `uninstall-setup [--apply]` | Setup 版の登録（自分を指す hook とログオン時の適用）を外す。`--apply` を付けるまでプレビュー。 |
| `install` / `hook` | 導入先へ置く（上級者向けの従来経路。記録は状態フォルダーの `install.json`）/ hook として動く（通常は直接呼ばない）。 |

## 安全性

- **オプトイン**: 監視フォルダーを指定（`watch add` か管理画面）するまで何も動かず、状態フォルダーも作りません。範囲は利用者本人の設定ファイルにだけ保存します。
- **自動の commit と push**: worker は利用者の実作業ツリーで動き、Scriptura は対象の文書を確認なしに commit・push します。下の保守後の検査で問題が見つかれば commit しません。それが許容できるリポジトリだけが入るよう、監視フォルダーを選び、不要なものは `exclude` で外してください。以前の propose モード（更新案）はもうありません。
- **機密パターン**: `.env*` / `*.pem` / `*.key` / `*.p12` / `*.pfx` / `id_rsa*` / `id_ed25519*` / `**/secrets/**` / `.git/config` を、`restricted` のときの worker の Read / Edit 拒否規則（`--disallowedTools`）として適用します。`exclude` で加算はできますが、置き換えて外すことはできません。`bypass`（旧動作互換。権限確認を全て省略）ではこの規則は適用されません。
- **事後検査**: worker が対象の文書（と `.gitignore`）以外を変えた場合、その結果は採用しません。worker は利用者の実作業ツリーで動くため、権限モードに関係なく、worker の前後で作業ツリーの追跡ファイルと未追跡ファイルを比べます（`target/` のような無視ファイルは利用者の並行作業と区別できないため対象外）。対象外の変更が見つかると、`restricted` では worker の違反として失敗にし、`bypass` では利用者の同時作業とみなして、そのファイルには触れず（作業ツリーも index もそのまま。commit にも入れません）、文書の出力だけをパスを限定して commit・push します。公開の前に対象の文書が記録と違っていたときは、同時編集の疑いとして出力だけを stash に退避します。限界として、対象の文書だけが同時に書き換えられた場合は worker の出力と区別できず、commit に含まれることがあるため、保守の実行中は対象の文書を編集しないでください。commit と push の結果が不確実なときは再実行せず、状態 DB で整合させます。上限・必須見出し・リリース済みの CHANGELOG エントリの不変は、権限モードに関係なく検査します（上記）。
- **環境の衛生**: worker に渡す環境変数から、親セッション（デスクトップ等）由来の中継設定を取り除きます。

## 費用とデータ送信

保守の worker（既定は Sonnet）は、**あなた自身の Claude 認証**で動きます。worker が読んだリポジトリの内容は Anthropic へ送信され、実行ごとに Claude の利用料金（使用量）が発生します。push 1 回につき worker は通常 1 回動き、上限・必須見出しの違反が残れば、違反だけを直す再実行を最大 2 回行います。全部の実行の合計が `worker.timeout_secs` を上限にします。

## 診断（doctor）

`scriptura doctor [--verify] [--json]` は項目ごとに `{id, status, detail}`（status は `ok` / `warn` / `fail` / `info`）を返します。`fail` があると終了コードは 1 です。

対応プラットフォーム、`git`、`claude`（実行ファイルの解決）、`claude auth status`（worker と同じ環境で実行し、終了コードと `authMethod` だけを見ます）、`gh`（監視範囲に GitHub リポジトリがあるときだけ）、設定（旧形式の設定の `configLegacy`、廃止した更新案のパッチが残っているときの `legacyProposals` を含む）、監視フォルダー（`watch`。空のとき、存在しないフォルダーがあるときは警告し、状態 DB の既知のリポジトリのルートも診断します）、状態フォルダーへの書き込み可否、hook の二重登録、`allowManagedHooksOnly` / `disableAllHooks` を確認します。Setup 版では、プラグインと Setup 版の登録の重複（`setupPlugin`）、Setup 版の hook の有無（`setupHook`）、旧単独導入の残存（`legacyInstall`）、自動更新の状態（`autoUpdate`）も出します（Setup 版でなければ `setup` の `info` 1 項目だけ）。`kinds` 項目は、文書の種類のテンプレートが読めるか（場所とサイズ）を確認し、上限が既存の文書の現在の大きさより小さいとき（次の保守で違反が残れば、違反だけを直す再実行を最大 2 回行い、それでも残れば警告つきで commit・push します）と、`CHANGELOG.md` を保守するリポジトリがあるとき（リリース手順との競合）に `info` を出します。`--verify` はプラグイン同梱の `SHA256SUMS` に載る本体（`bin/scriptura.exe`・`libexec/scriptura-*`）の SHA-256 だけを照合します（ランチャー・hooks・skills は対象外。プラグイン外の実行ファイルも対象外）。

## 状態と保存場所

| 場所 | Windows | macOS | Linux |
| --- | --- | --- | --- |
| 導入先（固定の実行ファイル `bin\scriptura(.exe)`） | `%LOCALAPPDATA%\Programs\Scriptura` | `~/Library/Application Support/Scriptura/app` | `$XDG_DATA_HOME/scriptura`（既定 `~/.local/share/scriptura`） |
| 状態（DB・ロック・publications・保守履歴（DB 内）・設定の変更履歴 `config-history/`・実行中の保守の記録 `activity/`（終わると消える）・更新のインストール後の自動ログイン用の `ui-handoff.json`（鍵のハッシュだけ。次の起動時に消える）・常駐のログインを保つ `ui-sessions-<port>.json`（セッションのハッシュだけ。終了しても残る）） | `%LOCALAPPDATA%\Scriptura\state` | `~/Library/Application Support/Scriptura/state` | `$XDG_STATE_HOME/scriptura`（既定 `~/.local/state/scriptura`） |

`SCRIPTURA_HOME` を絶対パスで設定すると、状態は `<SCRIPTURA_HOME>/state`、導入先は `<SCRIPTURA_HOME>/app`、設定は `<SCRIPTURA_HOME>/config.toml` になります。`SCRIPTURA_DB` で状態 DB だけを別の場所にもできます。テンプレートは設定ファイルと同じフォルダーの `templates/` に置きます。Claude Code のホームには書き込みません（`connect claude-code --apply` / `--remove` と、Setup 版の自動登録・`uninstall-setup --apply` が `settings.json` を書き換える場合を除く）。Setup 版の導入先（Windows `%LOCALAPPDATA%\ScripturaApp`）は Velopack が管理し、更新で入れ替わるため、状態や設定は置きません。

## 旧設定の移行（登録・同意・propose の廃止）

- 設定ファイルは常に `schema = 4` で保存します。`schema` が 1〜3・省略の設定は旧形式として読み込み時に変換し、次の hook（または設定の変更）が一度だけ schema 4 で保存して、前の内容を `config-history/` へ退避し、捨てた登録の件数を一度だけ通知します。
- **リポジトリの登録（`[[repository]]`）と自動登録の方針（`[enrollment]`）は移行しません。** 更新後は監視フォルダーが空なので、`scriptura watch add --path <フォルダー>` か管理画面でフォルダーを追加するまで何も保守されません。`defaults`・`[kinds.*]`・`[worker]` などの設定は保たれます。
- 旧 `consent` と `mode` のキーも捨てます。`status` は旧形式のままの設定を `legacy` で、`doctor` は `configLegacy` で知らせます。
- 設定ファイルが無い旧利用者へ、従来の動作（全リポジトリ・`push` モード・権限バイパス）の設定を自動で作る移行は廃止しました。
- `<state>/proposals/` に残ったパッチは読みも消しもしません。不要なら手で削除してください。未適用のパッチは `git apply` で当てられます。使い捨てクローン（`work-*`）の自動掃除もなくなりました。
- 旧版の Scriptura は schema 4 の設定を読むと何もしないので、プラグイン版と Setup 版を併用している場合は両方を更新してください。

## 未対応・未検証

- macOS・Linux の実機では、下記の一部しか検証していません（Windows で開発・検証しています）。GitHub 提供のランナー上の CI で、Linux（x64 / arm64）は Setup 版の隔離 E2E、macOS はビルド・テスト・署名・公証を確かめる構成にしています。macOS での更新の適用は未検証です。macOS Intel は対象外です。Setup 版の macOS・Linux 向けのコード（LaunchAgent・XDG autostart・プロセス検出・署名と置き場の検査）は Remnifold の実装を移植したもので、Windows 上ではコンパイルも確かめていません（CI でだけ確かめます）。
- Windows のログオン時の Run 値は `SCRIPTURA_HOME` を引き継ぎません（macOS の LaunchAgent と Linux の autostart は引き継ぎます）。
- worker 実行中に中断した保守は、worker の終了を確かめてから再開します（Windows は PowerShell 7、無ければ Windows PowerShell 5.1。非 Windows は `ps`）。確かめられないとき（`ps` が無い・失敗など）だけ見送ります。非 Windows の経路は実機では未確認です。
- branch + PR での公開は後続です。カスタム種類は固定パスのみ（glob・サブディレクトリの走査は後続）で、種類ごとのモデル・effort の上書き、監視フォルダーごとの種類設定、テンプレートの強制適用、CLI からの設定編集（`set`）も後続です。
- 管理画面の常駐（`ui --tray`）は Windows と macOS だけです（Linux は未対応）。アイコンは暫定の図柄です（Windows は実行時に描く図柄、macOS はシステムの記号）。macOS は、起動と Ctrl+C での終了を実機で確かめましたが、メニューバーのアイコンの表示・クリック・メニューは目視で未確認です。ログオン時の常駐と、更新の適用後の常駐の起動（Setup 版）は、実際の導入では未検証です。

## 検証

```powershell
Set-Location D:\Dev\Scriptura
cargo nextest run --locked --features test-support   # cargo install cargo-nextest --locked
cargo nextest run --locked --features test-support --profile quiescence
cargo build --release
cargo build --release --no-default-features   # 管理画面（ui feature）を含まないビルド
git diff --check
```

Setup 版（Velopack）の検証は、本物の導入・`~/.claude/settings.json`・HKCU の Run 値に触れないよう、次のように隔離します。

- テスト用の packId（例 `ScripturaVelopackTest`。`ScripturaApp` は使わない）と、外部の作業フォルダー配下の `--installto`。
- プロセス単位で `SCRIPTURA_HOME`・`CLAUDE_CONFIG_DIR`・`TEMP`/`TMP` を作業フォルダーへ向ける（macOS・Linux は `HOME`・`XDG_CONFIG_HOME` も）。
- 実行ファイルは `cargo build --release --features update-feed-test` で作る。この feature のビルドだけが `SCRIPTURA_UPDATE_FEED_DIR`（更新元をローカルフォルダーにする）と `SCRIPTURA_UPDATE_ALLOW_UNSIGNED=1`（未署名パッケージの適用を許す）を読む。本番ビルドには入れない。
- 終わったらテスト用の Run 値（`<テスト用 packId> Update`）・アンインストール情報・導入先を外す。
- レジストリの単体テストは実際の Run キーではなく、ファイルに閉じた専用のハイブ（`RegLoadAppKeyW`）を使います。

テストはローカルの隔離 Git リポジトリとネイティブスタブを使い、実際の Claude CLI や外部リポジトリを呼びません。例外として、claude が見つかるときだけ、隔離した設定フォルダーで `claude plugin validate` を実行します（`tests/plugin_layout.rs`）。各テストは作業フォルダーを `validation` フォルダー（または `SCRIPTURA_TEST_BASE` で指定した場所）の下に作り、テストの終わりに（失敗しても）消します。失敗の調査用に残すときは、環境変数 `SCRIPTURA_KEEP_TEST_DIRS` に何か値を設定してください（削除も掃除も行いません）。実行のたびに、取り残しのフォルダー（中断した実行のものや、`SCRIPTURA_KEEP_TEST_DIRS` で残したもので 1 時間を過ぎ、次に付けずに流した場合）も掃除します。掃除するのは、テストが置く印のファイル `.scriptura-scratch` があり、名前がテストの使う名前（例: `maintenance-`）で始まり、実体のディレクトリ（リンク・ジャンクションでない）で、更新から 1 時間より古いものだけです。1 時間より新しいもの（並行する別の実行のもの）と、印の無いフォルダーは消しません。`ops` テストの作業フォルダーは、既定では `validation` ではなく cargo の `target/tmp` に作り、同じ規則に従います。`compat-golden` は固定名で使い回すので増えません。`hook-test-stub` は `test-support` feature 専用で、配置しません。
