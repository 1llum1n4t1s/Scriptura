[日本語](README.ja.md) | [English](README.md) | [简体中文](README.zh-CN.md) | **繁體中文** | [한국어](README.ko.md) | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md) | [Português (Brasil)](README.pt-BR.md)

# Scriptura

Scriptura 會在你 push 到自己的儲存庫之後，於背景維護 `AGENTS.md` / `DESIGN.md` / `README.md`（以及可選擇啟用的 `CHANGELOG.md`（指定為網站的儲存庫除外）和使用者自訂文件）。它由 Claude Code 的 hook 啟動（在透過 Bash 或 PowerShell 工具執行 `git push` 之後，以及工作階段開始時補處理遺漏的 push），負責維護的 worker 是 Claude Code CLI（預設為 `claude -p --model claude-sonnet-5-6 --effort medium`）。

- **預設即安全。** 在你用 `scriptura watch add --path <資料夾>`（或在管理介面）指定監看資料夾之前，什麼都不會執行，而且只處理對這些資料夾下的儲存庫的 push。沒有審核步驟：每次 push 之後，worker 會更新目標文件，Scriptura 會自動 commit 並 push；維護後檢查發現目標文件以外有變更時，不會 commit。儲存庫註冊（`enable` / `disable`）、同意紀錄與先前的 `propose` 模式（更新提案）已被移除（請見「舊設定的遷移」）。
- 設定只會從使用者家目錄下的單一檔案（`config.toml`）及其旁邊的 `templates/` 資料夾讀取。儲存庫內的檔案一律不會被當作啟用或設定的來源（因此只是 clone 他人的儲存庫，也絕不會觸發自動行為）。
- 設定也可以在 `scriptura ui`（以瀏覽器操作的管理介面，詳見後文）中編輯。

## 安裝

### 外掛程式（建議）

以 Claude Code 外掛程式安裝，會一併加入 hook 與操作用的 skill（例如 `/scriptura:setup`）。`scriptura` 執行檔隨外掛程式一起提供（Windows 為 `bin/scriptura.exe`；macOS / Linux 則由 `bin/scriptura` 啟動器選擇 `libexec/` 下的執行檔。即使在 Windows 上，當 hook 經由 Git Bash 的 sh 執行時，同一個啟動器也會轉交給 `bin/scriptura.exe`）。發行套件的建置方式請見 `xtask/`（`cargo run --manifest-path xtask/Cargo.toml --locked -- package`）。

### Setup 版（自動更新）

執行 `ScripturaApp-win-Setup.exe`（Windows）、`ScripturaApp-osx-Setup.pkg`（macOS）或 AppImage `ScripturaApp-linux-x64.AppImage` / `ScripturaApp-linux-arm64.AppImage`（Linux x64 / arm64）即可以每位使用者為單位安裝，不需要系統管理員權限（在 Windows 上的安裝位置為 `%LOCALAPPDATA%\ScripturaApp\current\scriptura.exe`）。更新由 `https://scriptura-updates.kagayoi.com` 提供（Velopack 的摘要來源檔名為 `releases.<channel>.json`，頻道有 `win` / `osx` / `linux-x64` / `linux-arm64`）。Windows 版本以 Certum 憑證簽署，macOS 版本以 Developer ID 簽署並已公證。執行需求：macOS 11 以上的 Apple Silicon（不支援 Intel）；Linux 需要 glibc 2.39 以上。

- **自動註冊**：安裝時（Windows 為安裝 hook；macOS 與 Linux 為安裝後第一次不帶參數的啟動），Claude Code `settings.json` 中的 hook 會被指向 Setup 版的執行檔。只會取代 Scriptura 自己的 hook（指向舊版單機安裝 `%LOCALAPPDATA%\Programs\Scriptura\bin\scriptura.exe` 的 hook 會被換成 Setup 版的，舊檔案不會被刪除）。在 Windows 上，hook 以 exec 形式登錄（`command` 為以 `/` 分隔的絕對路徑，`args` 為 `["hook"]`），因此沒有 Git Bash 也能啟動（需要 Claude Code 2.1.139 或更新版本）；Windows 上舊形式的登錄會在更新時自動取代。在 macOS 與 Linux 上，hook 仍是 shell 指令（`"<路徑>" hook`），適用於任何版本的 Claude Code，既有的登錄不會被改寫。
- **避免與外掛程式重複**：若 `settings.json` 的 `enabledPlugins` 中啟用了 `scriptura@*`，Setup 版就不會註冊到 `settings.json`（否則維護會執行兩次）。請擇一：繼續使用外掛程式，或停用外掛程式並改用 Setup 版。停用之後，會在不帶參數的啟動或下一次登入時自動完成註冊。
- **自動更新（預設開啟）**：hook 的維護結束後，最多每天檢查一次是否有新版本（成功與失敗都以 24 小時為間隔節流），並且只下載。**只會在登入時套用**：登入時執行的 `scriptura update-apply`（Windows 為 HKCU Run 值 `<packId> Update`；macOS 為 LaunchAgent `com.kagayoi.<packId>.update`；Linux 為 XDG autostart 項目 `com.kagayoi.<packId>.update.desktop`）會確認沒有任何 Scriptura hook 或管理介面正在執行，並檢查簽署者，然後套用更新（不會重新啟動；但在 Windows 與 macOS 上，若開啟了登入時常駐，更新程式會在替換完成後啟動新版本的常駐介面）。只要有任何一個正在執行，它就什麼都不做，並把更新留到下次登入（因此維護進行中的 hook 絕不會被中止）。 也可以在需要時用管理介面中的「安裝更新」（見下文）手動套用。更新正在套用期間，不會開始 hook 的維護、`run-now` 與自動的更新檢查。
- 狀態存放於狀態資料夾（詳見後文）：`app-update.json`（`auto_update` 與最近的檢查／失敗時間）、`app-update.log`（診斷用）、`setup-registration.json`（註冊結果）。

```powershell
scriptura update                 # 顯示自動更新設定、最近一次檢查，以及已下載的版本
scriptura update --check         # 忽略節流，立即檢查並下載（於下次登入套用，或手動執行 update-apply）
scriptura update --auto off      # 關閉自動更新（on 則重新開啟）
scriptura update-apply           # 套用已下載的更新（通常會在登入時自動執行）
scriptura uninstall-setup        # 預覽移除 Setup 版的註冊（hook 與登入時套用）
scriptura uninstall-setup --apply
```

macOS 與 Linux 沒有解除安裝程式，因此在將 `.app` 移到垃圾桶（或刪除 AppImage）之前，請先執行 `scriptura uninstall-setup --apply`。在 Windows 上，從「設定 > 應用程式」解除安裝時會自動執行相同的移除。兩種情況下，都只會移除指向自己的 hook（完整路徑須完全相符）以及登入註冊；`config.toml` 與狀態資料夾會保留。

### 單機版 `install` / `connect`（進階）

```powershell
Set-Location D:\Dev\Scriptura
cargo build --release
.\target\release\scriptura.exe install                       # 放置到每位使用者的固定路徑
& "$env:LOCALAPPDATA\Programs\Scriptura\bin\scriptura.exe" connect claude-code          # 預覽註冊內容
& "$env:LOCALAPPDATA\Programs\Scriptura\bin\scriptura.exe" connect claude-code --apply  # 註冊到 settings.json
```

`connect claude-code --apply` 會將固定的安裝路徑註冊到 Claude Code `settings.json`（`CLAUDE_CONFIG_DIR` 或 `~/.claude`）的 hook。它只會逐個 hook 取代呼叫舊版 Scriptura 的 hook（同一項目中的其他 hook 會保留），其餘設定一律不動。在 Windows 上，hook 以 exec 形式登錄（`command` 為執行檔的絕對路徑，以 `/` 分隔，`args` 為 `["hook"]`），不經過 shell，因此不需要 Git Bash（需要 Claude Code 2.1.139 或更新版本）。Windows 上舊形式（`"<路徑>" hook` 這一整個字串）的登錄會在再次執行 `--apply` 時被取代。在 macOS 與 Linux 上，仍與以前一樣以 shell 指令（`"<路徑>" hook`）登錄。`--json` 輸出中的 `args` 只在 Windows 上出現。若 `settings.json` 是符號連結，會改寫其指向的實體並保留連結；若寫入過程中被其他程式修改，則不寫入並回報錯誤（請重新執行）。只有執行檔名稱為 `scriptura(.exe)`，且為 exec 形式（`args` 恰為 `["hook"]`）或舊形式（`<executable> hook`）的 hook 才會被視為 Scriptura 的 hook；僅僅是路徑中含有 scriptura 的其他工具不受影響。第一次變更之前，它會建立 `settings.json.scriptura-backup`，且不會改寫已損壞的 JSON。

舊的註冊使用每個回合都會觸發的 Stop hook。`--apply` 與 Setup 版的註冊會移除 Scriptura 舊的 Stop hook，改為註冊三種 hook：Bash、PowerShell 工具中含有 `push` 的指令之後的 PostToolUse 與 PostToolUseFailure（後者在 `git push && gh pr create` 這類指令於 push 之後失敗時觸發），以及 `startup` / `resume` 時的 SessionStart。`--remove` 會同時移除新舊 hook。指令之後的 hook 依每個工具一條權限規則 `Bash(* push*)`（`PowerShell(* push*)` 亦同）篩選，因此 `git push`、`git -C <path> push`、`FOO=1 git push`、`bash -lc 'git push'`、`make push` 都會命中；`echo push x` 之類多餘的命中只會因找不到新的 push 而不做任何事。這些 hook 是非同步的；另一次維護正在執行時，會先把該儲存庫在狀態 DB 中登記為「等待維護」，然後最多等待 25 分鐘。執行中的維護結束後，它的 hook 會在自己的處理之後，依由舊到新的順序處理等待佇列，因此沒能等到的 push 與因期限而跳過的 push 之後也會被處理。對同一儲存庫連續進行的 push，會合併為以最新 HEAD 進行的一次維護。維護中途因新的 commit 或 push 而停止時，剩餘的文件只要同時滿足以下條件，就會由下一次維護接手並 commit：新的 commit 沒有觸及該文件、結束之後沒有被編輯、沒有 staged 內容、沒有違反硬性檢查（也包括你在 worker 執行期間寫入的未提交編輯）。`run-now` 與以往一樣，另一次維護正在執行時會立即拒絕。在 Claude Code 之外進行的 push，或推送到工作階段工作目錄以外的儲存庫（`git -C <其他路徑> push`），會在該儲存庫下次開始工作階段時補處理。舊的 Stop hook 仍會被接受（不等待），被它呼叫時，Scriptura 會自動把使用者層級 settings.json 中的舊註冊遷移到新的 hook（僅一次），並以訊息告知（原內容備份為 `settings.json.scriptura-migration-backup[-N]`；不會更動專案的 `.claude/settings*.json`，也不會還原已用 `--remove` 移除的註冊）。啟用 scriptura 外掛程式時，只會移除舊 hook 而不新增新的。Setup 版透過它自己的註冊流程遷移。

改用外掛程式時，請移除單機版的註冊，以免維護執行兩次（這只會移除 Scriptura 的項目，不會動到其他設定）。

```powershell
scriptura connect claude-code --remove           # 預覽
scriptura connect claude-code --remove --apply   # 寫入
```

worker 不會繼承桌面工作階段的中繼設定，因此請事先在單機版 CLI 中執行 `claude auth login`。所使用的 CLI 為 `worker.claude_path` 設定；未設定時為 PATH 上的 `claude`（Windows 為 `claude.exe`），在 Windows 上還會再加上 Claude 桌面應用程式隨附的最新 `%LOCALAPPDATA%\Claude-Data\claude_*\claude-code\<version>\<hash>\claude.exe`。

## 首次設定

把包含你想要維護的儲存庫的資料夾（存放你的儲存庫的上層資料夾，或單一儲存庫）指定為監看資料夾。不需要逐一註冊儲存庫。執行下列其中一種做法。

- 若已安裝外掛程式：在 Claude Code 中執行 `/scriptura:setup`（它會先在對話中確認文件將被自動 commit 並 push，再執行 `scriptura watch add`）。
- 直接從命令列執行：

```powershell
scriptura watch add --path D:\Dev
```

`--path` 是已存在資料夾的絕對路徑。只有當 hook 收到的儲存庫根目錄位於該資料夾之下（包含完全相同；以路徑區段比較，Windows 上不區分大小寫），不在排除項（`watch exclude add --path <資料夾>`，包含其下的所有內容；`pause` 效果相同）之下，且目前的分支是目標分支（預設為 `main` 與 `master`；可用 `watch branches set <分支>...` 變更）時，才會進行維護。不會走訪資料夾，子模組不在對象之內。擴大範圍的操作（新增資料夾、解除排除、新增分支、還原歷史）會把該時刻記錄到狀態 DB，此前的 push 之後也不會被處理（`run-now` 不受影響）。此後，每次符合條件的 push 之後文件都會被自動 commit 並 push（請見「費用與資料傳送」）。先前的 `scriptura enable` / `disable` 以及 `--mode`、`--accept-consent` 選項已被移除，指定它們會報錯並被拒絕。

## 設定檔

| 作業系統 | 位置 |
| --- | --- |
| Windows | `%LOCALAPPDATA%\Scriptura\config.toml` |
| macOS | `~/Library/Application Support/Scriptura/config.toml` |
| Linux | `$XDG_CONFIG_HOME/scriptura/config.toml`（預設為 `~/.config/scriptura/config.toml`） |

你可以用 `SCRIPTURA_CONFIG`（檔案的絕對路徑）或 `SCRIPTURA_HOME`（`<SCRIPTURA_HOME>/config.toml`）覆寫它。它通常會由 `watch` / `pause` / `resume` 以及管理介面改寫，因此不需要手動編輯。設定檔損壞、出現未知的鍵，或 `schema` 過新時，都會退回「什麼都不做」，而 `watch add` 等指令會失敗且不會改寫該檔案。

儲存時一律寫入 `schema = 4`。`schema` 為 1 至 3 或省略（由舊版 Scriptura 寫入）的檔案會被視為舊格式，並在讀取時轉換（不會沿用儲存庫註冊；請見「舊設定的遷移」）；比 4 更新的 schema 會退回「什麼都不做」。舊版 Scriptura 讀取 schema 4 的檔案時同樣什麼都不做，因此同時使用外掛程式版與 Setup 版時，請兩者都更新。

```toml
schema = 4

[watch]
folders = ["D:/Dev"]                            # 監看資料夾（絕對路徑；空白或省略表示什麼都不做；最多 64 個）
exclude = ["D:/Dev/Scratch"]                    # 連同其下內容一起排除（取代暫停；最多 64 個）
branches = ["main", "master"]                   # 目標分支（省略時為 main 與 master）

[defaults]
documents = ["AGENTS.md", "DESIGN.md", "README.md"]
exclude = ["private/**"]                        # 會「追加」到預設的敏感樣式中（不允許含有 `)`、空白或控制字元的樣式）

[worker]
model = "claude-sonnet-5-6"
effort = "medium"
timeout_secs = 1200                             # 60..=1500（比 hook 的 1800 秒短）
permission = "restricted"                       # restricted / bypass
claude_path = ""                                # 空字串表示搜尋 PATH（若有指定則為絕對路徑）
```

`folders` 與 `exclude` 是絕對路徑；相對路徑、空項目或（正規化後）重複的項目會使整個設定無效，什麼都不會執行。`defaults.documents`、`[kinds.*]` 與 `[worker]` 對所有被監看的儲存庫共用，不能依儲存庫變更。

## 文件種類

要維護的文件以「種類」來管理。

在管理介面中，同樣的設定可以在「設定」的「文件」分頁中編輯（預設的目標文件 `defaults.documents` 也在這裡設定）。在種類表中可一併變更上限（`max_chars` / `max_bytes`）、時機（`timing.when`）與拆分（`allow_split`、`split_hint_percent`）；其他項目也可展開每列的「詳細設定」，在列表中一併儲存（儲存庫頁面上的種類名稱連結指向 `?tab=kinds&open=<id>`，會開啟該列的詳細設定。範本內容的編輯與自訂種類的刪除也在詳細設定中，新種類從表格最後一列新增）。

| 種類 | 對象 | 預設 |
| --- | --- | --- |
| `agents` / `design` / `readme` | 與以往相同（`AGENTS.md` 與個人覆寫檔、限定範圍的 `AGENTS.md` / `DESIGN.md`、根目錄的 `README.md`） | 啟用（`defaults.documents` 的預設仍是這 3 種） |
| `changelog` | 根目錄的 `CHANGELOG.md` | **選擇啟用**（僅在 `documents` 中列出 `CHANGELOG.md` 時） |
| 自訂（`[kinds.<id>]`） | 在 `paths` 中以固定路徑列出的文件（最多 20 種；id 以小寫字母開頭，由小寫字母、數字與連字號組成，最長 32 個字元） | 僅在 `documents` 中列出該 id 時 |

目標種類列於 `defaults.documents`，可以用文件名稱（`"CHANGELOG.md"`）或 id（`"changelog"`；自訂種類則為其 id）來指定。若只有原本的 3 種，且沒有撰寫任何各種類設定，其行為與以往完全相同（傳給 worker 的提示詞也相同）。

### 各種類設定（`[kinds.<id>]`）

這些設定只會從使用者的 `config.toml` 讀取。所有欄位皆為選填，內建種類會疊加在固定的預設值之上。未知的鍵會被拒絕。

| 鍵 | 說明 |
| --- | --- |
| （種類的 id） | 自訂種類的 id 以小寫字母開頭，只由小寫字母、數字與 `-` 組成，最長 32 個字元。保留字 `new` 不可使用（它會與管理介面的 URL 衝突）。 |
| `paths` | 自訂種類的目標路徑（1 至 10 筆，必填）。內建種類不可撰寫。只允許 ASCII 英數字與 `. _ / -`、相對路徑，以及副檔名 `md` / `markdown` / `mdx` / `txt` / `rst` / `adoc`。位於 `.git` 之下的路徑、與內建目標相同的文件（例如 `AGENTS.md`）、符合敏感樣式或 `exclude` 的路徑，以及種類之間重複的路徑都會被拒絕。 |
| `guidance` | 該文件的用途（自訂種類必填，最多 1000 個字元）。內建種類不可撰寫。 |
| `create_if_missing` | 目標不存在時是否允許建立（內建種類為 true，自訂種類為 false）。為 false 時，目標不存在的期間，既不會出現在允許路徑中，也不會出現在提示詞中。 |
| `template` | `"builtin"` / `"none"` / `"templates/<name>.md"`。詳見後文。 |
| `max_chars` / `max_bytes` | 文件的上限（字元數與位元組數）。若兩者都指定，則兩者皆適用。沒有該鍵即不設上限，AGENTS 也一樣。新建的 `config.toml` 會在 `[kinds.agents]` 與 `[kinds.design]` 中寫入 `max_chars = 3000`，管理介面中新建的自訂類型初始值也是 3000（既有設定維持其寫明的值）。 上限只能依類型設定（`[defaults]` 中的 `max_chars` / `max_bytes` 已廢止，殘留時不使用，並在下次儲存時刪除）。管理介面的種類表中，除 CHANGELOG 外的類型有最大字元數與最大位元組數欄位，留空儲存會刪除該鍵，即不設上限。 |
| `allow_split` | 是否允許把父文件中的細節移入拆分目錄。預設僅 `readme` 為關，`agents`、`design` 與自訂類型為開；不能用於 `changelog`。寫了此鍵的設定無法被 1.0.21 及更早版本讀取。 |
| `split_dir` | 可將超出上限的細節移入的目錄（預設 `docs/<id>`；僅對 `allow_split` 為開且設定了 `max_chars` / `max_bytes` 的類型有效；不能用於 `changelog`）。每個檔案一個主題，最多 20 個。 |
| `split_hint_percent` | 對超過上限（`max_chars` / `max_bytes` 之一）的這一比例、但仍未達到上限的文件，在達到上限之前就建議拆分（不屬於違規）。值為 50、60、70、80、90 與 0（不建議）；沒有該鍵時為 80，其他值視為設定錯誤。與沒有上限的類型、`allow_split` 為關的類型以及 `changelog` 無關。管理介面的種類表（CHANGELOG 除外）有下拉選單。寫了此鍵的設定無法被 1.0.22 及更早版本讀取。 對啟用拆分的類型，它也是把拆分檔案內容併回父文件的依據：父文件比該比例低 30 個百分點以上時（0 以 80 計），可以把拆分檔案的內容併回文件。 |
| `instructions` | 額外的編輯指示（最多 2000 個字元）。它與 `[defaults] instructions`（所有種類共用）構成兩層，只會放進提示詞結尾的「來自使用者設定」區段。它們無法變更目標路徑、安全規則，或 commit 與 push 的處理方式。 |
| `language` | 文件的語言（`ja` / `en-US` 等）。省略時會沿用既有文件的語言。這是所產生文件的語言，與畫面和輸出的語言無關（worker 的提示詞為英文，但 `language` 的行為不變）。 設定 `[defaults]` 中的 `language`（「文件」畫面中「所有文件共用的設定」的下拉選單）後，所有文件使用同一種語言，並優先於此處依類型設定的值；依類型的值可在類型列表的「詳細設定」中選擇。 |
| `required_headings` | 維護後會檢查其是否存在的標題（最多 20 個）。 |
| `timing` | 執行的時機。詳見後文。 |
| `changelog` | CHANGELOG 設定（僅限 `changelog` 種類）。詳見後文。 |

對於 `allow_split` 為關的類型，若已存在拆分檔案（所設的 `split_dir`，否則為 `docs/<id>` 正下方已追蹤的 `*.md`），下次維護會把它們合併回父文件並刪除拆分檔案。AGENTS 即使合併後很大也會合併。README 預設不再拆分；已拆分到 `docs/readme` 的 README 會在下次維護時合併。若要繼續拆分，請在 `[kinds.readme]` 中寫 `allow_split = true`。管理介面的種類表中有「允許拆分」核取方塊，`docs list --json` / `docs show --json` 會輸出 `allowSplit`。 對啟用拆分且有上限（`max_chars` / `max_bytes`）的類型，若父文件還有餘裕（比 `split_hint_percent` 低 30 個百分點以上；0 以 80 計），會提示 worker 把拆分檔案的內容併回父文件（併回後以低 10 個百分點為限）。被清空的拆分檔案會在下一次 commit 中刪除。若不改變父文件就清空或刪除拆分檔案，該次維護的輸出會被丟棄。

**範本**只能指定為設定資料夾下的 `templates/<name>.md`（不允許儲存庫內的檔案與任意的絕對路徑；對 CHANGELOG 而言，`builtin` 是內嵌的 Keep a Changelog 範本）。執行時會檢查該檔案是否為一般檔案（不是連結）、不超過 16 KiB、為 UTF-8、不含換行與 tab 以外的控制字元、不含 `<<<`，且位於儲存庫之外；只要有任何一項檢查失敗，就不會啟動 worker、不會推進已處理位置，並略過該次執行（修正檔案後，會在下一次處理）。範本會在建立新文件時作為結構使用；對既有文件而言，則以既有的結構為優先。

### 維護後檢查

上限（`max_chars` / `max_bytes`）、`required_headings` 以及已發布 CHANGELOG 項目的不變性，無論 worker 的權限模式（`restricted` / `bypass`）為何，都由 Rust 檢查。上限或必要標題仍然違規時，會在同一次 hook 內重新執行 worker（最多 2 次）只修正這些違規；仍未解決則帶警告 commit 並 push（警告會出現在 hook 通知、`run-now --json` 的 `warnings` 與歷程中）。若已發布的 CHANGELOG 項目被更動，則捨棄 worker 的輸出並在不 commit 的情況下完成維護。

### 時機（`[kinds.<id>.timing]`）

| 鍵 | 說明 |
| --- | --- |
| `when` | `push`（預設；每次 push）/ `release`（出現 release 標籤時）/ `manual`（僅在 `run-now` 時） |
| `paths` | glob 的陣列。只有當此次 push 範圍內有任何變更的路徑符合時，該種類才會成為對象（省略時無條件） |
| `min_interval_hours` | 距離上次完成的最小間隔（0 至 720 小時） |

目標不存在且不允許建立的 CHANGELOG 與自訂種類，會被排除在判定之外；當沒有任何要處理的文件時，不會啟動 worker，只會推進已處理位置（也不會記錄 `kind_runs`）。在 worker 失敗等情況之後恢復維護時，會先只針對當時已到期的種類恢復（記錄於狀態中）。

所有條件都以 AND 評估。`release` 適用於：與 `release_tag`（CHANGELOG 以外的種類為 `v*`）相符的標籤可由被 push 的位置到達，且 `CHANGELOG.md` 中尚未存在該標籤的區段（CHANGELOG 以外的種類採用相同的判準，因此若你的發布流程是在打標籤之前就寫入該版本的區段，則這些種類的 `release` 永遠不會觸發）。只有已到期的種類會在一次 worker 執行中一併處理；若沒有任何種類到期，就不會啟動 worker，只會推進已處理位置。各種類的最後完成時間，會保存在狀態 DB 的 `kind_runs` 資料表中，等待維護的儲存庫則保存在 `poll_queue` 資料表中（狀態 DB 的版本不變）。

評估只會在偵測到新的 push 時以及 `run-now` 時進行。因此，最小間隔的意思是「間隔過後的**下一次 push** 才執行」；僅僅時間經過並不會觸發。過早的那次 push 所帶來的變更不會延續到下一次執行，但 worker 在更新文件時會查看該 push 範圍的整份差異。`run-now` 會忽略時機，並處理所有已啟用的種類。

### CHANGELOG 維護（`[kinds.changelog.changelog]`）

- 它會沿用既有的格式（Keep a Changelog 的內嵌範本只在建立檔案時使用）。每次 push 只會更新 `Unreleased` 區段，worker 不能更動已發布的區段。Rust 會比較維護前後，若已發布區段有任何一個位元組改變、區段消失或被重新排序，或連結參考定義遺失，就視為違反上述檢查（不會 commit）。
- 關於歷史，Rust 會蒐集從最後一次變更 `CHANGELOG.md` 的 commit 到本次 push 之間的全部內容，並作為**不受信任的資料**傳入提示詞（範圍內的 commit 主旨、變更的路徑與標籤，合計最多 48 KiB）。這是因為受限的 worker 無法執行 `git log`。Scriptura 自身的維護 commit 會被排除。
- `on_release = "promote"`（預設）：若範圍內某個標籤所對應的版本尚無區段，會將 `Unreleased` 的內容移入該版本的區段。若區段已存在，則什麼都不做（即使發布流程先行寫入，結果也相同）。`ignore` 不會建立版本區段。
- `backfill = "tags"`（預設）：當 `CHANGELOG.md` 不存在時，會由新到舊回溯可到達的標籤來建立各版本的區段，最多回溯 `backfill_max_releases`（1 至 50，預設 20）個標籤，且相鄰標籤之間合計最多 `backfill_max_commits`（1 至 1000，預設 300）個 commit。`none` 不回溯。也可以指定 `format`（`existing` / `keep-a-changelog`）與 `release_tag`（預設 `v*`）。
- 檔名會以不區分大小寫的方式，依其在 Git 中的拼寫來解析（`Changelog.md` 之類也屬於目標）。當拼寫無法確定為單一種，或無法從 Git 讀取編輯前的內容時，會視為無法驗證，並算作違反。若 `CHANGELOG.md` 被 Git 忽略，則不會啟動 worker，並略過新的維護。
- 將版本與標籤比對時，去掉 `release_tag` 固定前綴（`v*` 的 `v`、`release-*` 的 `release-` 等）後的版本名稱也視為相符（`## [1.2.0]`）。`## Version 1.2.0`、`## 2026-01-01 (v1.2.0)`、`## [v1.2.0]` 這樣的標題也對應標籤 `1.2.0`。以 BOM 開頭的文件，其第一行的標題也能辨識。違反的原因不會印出標題文字，而是以編號表示，例如「第 n 個版本區段」。對於已發布區段的連結參考定義，也會檢查其內容與順序是否保持不變，以及既有的標籤是否未被重新定義。
- 限制：僅含標籤的 push（`git push --tags`）無法被偵測。它會在下一次分支 push，或使用 `--follow-tags` 時被取得。維護 `CHANGELOG.md` 時，若發布流程會更新同一個檔案，可能會發生衝突（`doctor` 會指出這一點）。
- **網站不建立 CHANGELOG.md**（`skip_sites`，沒有該鍵即為開啟；以及 `sites`）：Scriptura 不會自動判斷網站。請在管理介面的儲存庫詳細頁把儲存庫指定為網站（也在那裡取消指定），或在 `sites` 中寫入儲存庫根目錄（絕對路徑，最多 64 個；監看資料夾的上層資料夾無效，與監看資料夾相同的路徑可以）。沒有 CLI 指令。手動編輯後，從下一次維護起生效，不會要求任何確認。只有當 `changelog` 種類已啟用、`skip_sites` 為開啟、儲存庫已指定且在監看範圍內（子模組除外）時才會作用。此時既不建立也不追加 CHANGELOG，根目錄下已追蹤的 `CHANGELOG.md` 會隨一般維護的 commit 與 push 刪除；已追蹤但有未提交或已 stage 的變更者，以及未追蹤且未被 ignore 者，不會刪除，每次 push 都會通知；被 ignore 者予以保留。維護失敗時從 HEAD 還原（有時要到下一次維護才還原）。`packages/*/CHANGELOG.md` 等不受影響。執行刪除的那次維護，也會不受時機限制地處理已啟用的 AGENTS、README 與 DESIGN（`when = manual` 者除外），並移除要求連結或記錄到 CHANGELOG 的規則。寫了 `skip_sites` 或 `sites` 的設定無法被 1.2.5 及更早版本讀取。

### 設定範例（schema 4）

```toml
schema = 4

[watch]
folders = ["D:/Dev"]

[defaults]
documents = ["AGENTS.md", "DESIGN.md", "README.md", "CHANGELOG.md", "architecture"]
instructions = "Write in a plain, declarative style and never speculate"      # 所有種類共用的額外指示

[kinds.agents]
max_bytes = 20000

[kinds.changelog]
max_chars = 40000
instructions = "Record only user-visible changes"
[kinds.changelog.timing]
when = "push"
[kinds.changelog.changelog]
on_release = "promote"
backfill = "tags"

[kinds.architecture]                              # 自訂種類
guidance = "Describe the system structure, responsibilities, and data flow"
paths = ["docs/ARCHITECTURE.md"]
create_if_missing = false
template = "templates/architecture.md"            # 位於設定資料夾之下
max_chars = 15000
required_headings = ["Overview"]
[kinds.architecture.timing]
paths = ["src/**", "Cargo.toml"]
min_interval_hours = 24
```

## 寫入設定與變更歷史

所有設定的寫入，無論來自 CLI 或管理介面，都經由同一條路徑（`src/ops.rs` 與 `config::update_in`）。寫入者會透過狀態資料夾中的 `config-lock.sqlite3` 序列化；管理介面會比對它所顯示的版本（檔案的 SHA-256，檔案不存在時為 `missing`），若檔案已在其他地方被變更，就不會儲存，並提示你重新載入（CLI 不會比對版本）。儲存之前，先前的內容會被保存到狀態資料夾的 `config-history/` 中（保留 50 筆），而儲存本身是原子性的。已損壞的設定不會被改寫。沒有任何變更的操作既不會儲存，也不會保存備份。你可以從管理介面的「設定變更歷程」檢視差異並還原；還原前的內容也會保留在歷史中。當還原會擴大監看範圍（新增資料夾、解除排除、新增分支）時，會在儲存之前記錄該時刻，使範圍擴大之前的 push 之後不會被處理。

## 管理介面（`scriptura ui`）

```powershell
scriptura ui [--port <n>] [--no-open] [--tray]
scriptura ui --autostart on|off
```

這是一個以瀏覽器操作的畫面，用來處理儲存庫、歷程、設定（包含文件）與診斷。提供 9 種語言（ja、en、zh-CN、zh-TW、ko、es、fr、de、pt-BR）。語言依下列順序選擇：頁尾的語言選擇器（儲存在 cookie 中）→ 瀏覽器的 `Accept-Language` → 英文。預設不會常駐：當你在畫面上選擇「Quit」、按下 Ctrl+C，或閒置 60 分鐘後，啟動它的指令就會結束（加上 `--tray` 則會常駐，見下文）。hook 不會查看該畫面是否開啟。它由 cargo feature `ui` 控制（預設啟用），以 `--no-default-features` 建置時不會包含（此時 `scriptura ui` 會拒絕並結束）。

- **監聽**：僅限 `127.0.0.1`（預設連接埠為 7468；`--port 0` 會挑選一個空閒連接埠）。若連接埠已被占用，則結束。
- **常駐（`--tray`）**：在 Windows 以系統匣圖示、在 macOS 以選單列圖示的形式常駐（不支援 Linux；`--tray` 會拒絕並結束）。點擊圖示會開啟管理介面，右鍵選單提供「開啟管理畫面」「檢查更新」（僅限 Setup 版；開啟「應用程式與更新」中的「應用程式更新」面板並自動開始檢查）與「結束」。常駐期間不會因閒置而結束，工作階段也不會失效（一直開著的分頁維持登入），並且每次從圖示開啟畫面時都會重新核發一次性金鑰（重新核發的金鑰 5 分鐘後失效，先前未使用的金鑰會作廢）。連接埠不為 0 時，重新啟動應用程式、電腦或瀏覽器後登入仍會保持，固定的分頁也維持登入（Cookie `scriptura_resident_<port>`（`HttpOnly; SameSite=Strict; Path=/`，有效期 400 天，每次開啟畫面時延長）會與狀態資料夾中 `ui-sessions-<port>.json` 保存的最多 16 個工作階段的 SHA-256 比對）。「結束」不會登出。要讓所有登入失效，請先結束再刪除該檔案（伺服器端登入不會過期，直到被第 17 個擠掉或刪除該檔案為止都有效；執行中刪除無效）。在 Windows 上，若已在預設連接埠常駐，再次執行 `scriptura ui --tray` 不會啟動第二個，而是由常駐的那個開啟瀏覽器。若是從終端機以外（例如開始功能表）啟動，它會以沒有主控台視窗的處理程序重新啟動自己。
- **登入時常駐（僅限 Setup 版；預設為開啟）**：除非以 `scriptura ui --autostart off` 或「應用程式與更新」中的核取方塊關閉，否則會常駐（狀態資料夾中 `app-update.json` 的 `tray_autostart`；先前儲存的明確關閉設定會保留，缺少或無法讀取時視為開啟）。不會增加額外的登入項目；常駐介面會在登入時的 `update-apply` 結束後才啟動（若它先啟動，安裝資料夾會被視為有其他處理程序正在執行，更新就永遠不會被套用）。在套用了更新的那次登入中，更新程式會在替換完成後啟動新版本的常駐介面。Setup 版的開始功能表項目（不帶引數的啟動）會先顯示說明，接著讓管理介面常駐並在瀏覽器中開啟。由於常駐期間 Scriptura 會一直在安裝資料夾中執行，已下載的更新要到下一次登入，或按下面板中的「安裝更新」（見下文）時才會被套用。隨外掛程式封裝的執行檔與單機 `install` 的執行檔不能使用 `--autostart`（以 `ui --tray` 常駐仍然可行）。
- **「應用程式更新」面板（僅限 Setup 版）**：「應用程式與更新」（`/settings/app#updates`）中的「應用程式更新」面板顯示目前版本，提供自動更新與登入時常駐的核取方塊、「檢查更新」按鈕，以及「安裝更新」按鈕（有新版本時顯示）。檢查會忽略 24 小時的間隔，且不會下載。安裝會下載並驗證簽署者；若安裝資料夾中沒有其他 Scriptura 處理程序（hook、worker、另一個管理介面）在執行，也沒有進行中的 run-now，就請求更新程式套用並結束管理介面（否則不做任何事，並提示稍後再試；不會強制終止任何處理程序）。常駐時由更新程式啟動新版本，已開啟的分頁會在重新啟動完成後自動重新登入（若未恢復，請從系統匣（功能表列）圖示重新開啟管理畫面）。從終端機啟動的管理介面只會結束。系統匣選單中的「檢查更新」會開啟 `/settings/app?check_updates=1#updates` 並自動開始檢查。沒有 JavaScript 時，同樣的按鈕仍可使用，結果顯示在另一個畫面。在非 Setup 版中，面板只顯示「僅 Setup 版可用」。
- **保護**：每次啟動時產生的一次性金鑰 URL（`/auth?key=…`）會被換成一次性的工作階段 cookie（`HttpOnly; SameSite=Strict`）（沒有 cookie 時，回應為 401）。Host 必須只能是 `127.0.0.1:<port>` 或 `localhost:<port>`；若有 Origin，必須為同源；POST 需要同源（`Origin` 或 `Sec-Fetch-Site`）加上 CSRF 權杖。回應標頭如 CSP、`nosniff` 與 `no-store` 都會加上，且絕不顯示祕密值。由於瀏覽器不會依連接埠隔離 cookie，該 cookie 也會被送往同一台 PC 上其他 127.0.0.1 連接埠上執行的服務（同一位使用者的處理程序本來就能存取設定檔，因此唯一的疑慮是權限不同的本機服務）。
- **衝突**：儲存時會比對其所顯示的版本，若檔案已在其他地方被變更，會提示你重新載入。
- **確認畫面**：擴大監看範圍的操作（新增資料夾、解除排除、新增分支；其下儲存庫的文件會被自動 commit 並 push）、將權限切換為 `bypass`、新增自訂種類的目標路徑，以及 `run-now`（以及還原到包含這些內容的歷史版本），第一次送出時不會寫入，而是顯示變更清單並要求一次性確認（10 分鐘內有效）。會刪除檔案的網站指定、把 `skip_sites` 從關改為開、把 CHANGELOG 種類重新加入維護對象的儲存，以及使 `sites` 增加或重新啟用 CHANGELOG、`skip_sites` 的歷史還原，也同樣需要確認。
- **畫面**：頂端列一直顯示所有入口（主題、語言選擇器與「結束」在頁面底部列）。【檢視】首頁（警告、下一步、即時顯示執行中與等待中的維護與程序、最近的維護、儲存庫狀態；監看資料夾為空時提示新增）/ 儲存庫（狀態 DB 中已有紀錄的儲存庫清單與狀態；詳細頁（`/repos/view?root=…`）把操作（`run-now`、暫停 = 加入排除項／恢復 = 解除排除）放在標題處，內部資訊摺疊；儲存庫註冊、啟用、移除的畫面已移除，來自舊畫面的送出不會儲存任何內容並提示重新載入）/ 維護歷程（結果、提交、原因）。【設定】監視範圍（`/watch`；編輯監看資料夾、排除項、目標分支與網站指定）/ 文件（以一個表單儲存所有文件共用的設定：預設的目標文件、語言、上限、共用的指示、排除項目；在第二個分頁（`?tab=common` / `?tab=kinds`）新增、編輯與刪除文件種類和編輯 `templates/` 中的範本；每列的詳細設定顯示實際生效的值，與預設相同的值會以未設定儲存）/ 維護執行 / 應用程式與更新（更新、登入時常駐、版本、設定檔；`/settings/app`）。【檢查】診斷 / 設定變更歷程（變更歷史、差異、還原）。每個畫面的標題下方以一行說明「這裡可以做什麼」。先前的「一般」（`/settings/general`）、Document kinds、Update proposals 與 Consent 畫面已被移除（舊的 URL 會回傳 404）。「維護執行」畫面的模型與 effort 以清單選擇，而非手動輸入：模型清單為內建清單；若已設定環境變數 `ANTHROPIC_API_KEY`，按下「更新模型清單」按鈕會從 Anthropic API 將最新模型取得到記憶體中（Scriptura 不會儲存或顯示金鑰，僅開啟畫面不會連線，已儲存但不在清單中的值會以「不在清單中」保留）。時間依執行畫面的電腦的本地時區顯示（`YYYY-MM-DD HH:MM`），儲存格式與 CLI 的 JSON 不變。`run-now` 需要時間，因此會在背景執行，你可以在畫面上確認其狀態。
- **維護歷程**：每次啟動了 worker 的維護執行，以及在啟動前就失敗的嘗試（由 hook 或 `run-now` 觸發），都會記錄到狀態 DB（`maintenance_runs`），並顯示在「維護歷程」中（可依儲存庫篩選，每頁 50 筆）：觸發方式、種類、結果（已提交並推送 / 無變更 / 已駁回 / 已暫停 / 失敗 / 結果不明）、各文件新增與刪除的行數、範圍與結果提交，以及原因。不會儲存文件內容與差異。每個儲存庫最多保留最新 200 筆，總計 2,000 筆，重複發生的相同失敗會合併為一列，並以「×次數」顯示。既未啟動 worker 也未失敗的執行（例如沒有到期的種類）不會記錄。

## 輸出語言

CLI、hook 與安裝程式的指引輸出提供 9 種語言（ja、en、zh-CN、zh-TW、ko、es、fr、de、pt-BR）。語言依下列順序選擇：`SCRIPTURA_LANGUAGE` → `LC_ALL` → `LC_MESSAGES` → `LANG` → 作業系統的顯示語言 → 英文。管理介面使用其專屬的選擇順序（見前文）。供機器使用的 JSON 鍵與值（例如 `status`、`outcome`，以及 `doctor` 的 `id`）不會被翻譯。

## 指令

除 `ui` 之外的所有指令都接受 `--json`（印出單一個可供機器讀取的 JSON 物件）。成功時結束碼為 0，使用者錯誤或拒絕時為 1。輸出中不含任何祕密值。

| 指令 | 說明 |
| --- | --- |
| `watch list` | 顯示監看資料夾、排除項與目標分支（包含生效的值，即未指定時的 main 與 master）。 |
| `watch add --path <folder>` / `watch remove --path <folder>` | 新增／移除監看資料夾（已存在資料夾的絕對路徑；最多 64 個）。新增會擴大範圍，因此此前的 push 不會被處理。 |
| `watch exclude add --path <folder>` / `watch exclude remove --path <folder>` | 連同其下內容一起排除／解除排除（解除會擴大範圍）。 |
| `watch branches set <branch>...` / `watch branches reset` | 設定目標分支／恢復預設（main、master）（新增分支會擴大範圍）。 |
| `pause [--repo <path>]` / `resume [--repo <path>]` | 把該儲存庫（省略 `--repo` 時為目前工作目錄所在的儲存庫）加入排除項／解除排除。已移除的 `enable` / `disable`（儲存庫註冊）、`--mode` / `--accept-consent` 選項與 `review` / `apply` / `discard` 指令會報錯並被拒絕（`<state>/proposals/` 中遺留的修補檔仍可用 `git apply` 套用）。 |
| `status` | 顯示安裝狀態、設定、監看範圍（`watch`：`folders`、`exclude`、`branches`、`effectiveBranches`）、worker 設定、設定檔是否仍為舊格式（`legacy`），以及 Setup 版的資訊（`setup`：是否受管理、packId、版本、執行檔、自動更新、登入時管理介面是否常駐（`trayAutostart`）、最近的檢查／失敗時間、已下載的版本、註冊結果，以及遺留的舊版單機安裝）。`installedVersion` 來自單機版 `install` 的記錄（`install.json`，若無則為更早版本的 `current.json`）。 `installForm` 表示執行中程式的安裝形式（`setup` = Setup 版，`standalone` = 單機版 `install`，`other` = 外掛內建或開發建置），而 `installed` 只表示單機版 `install` 的安裝位置是否有執行檔。 |
| `doctor [--verify]` | 診斷環境與設定（詳見後文）。 |
| `run-now [--repo <path>] [--documents <id,...>]` | 不等待 push，立即執行一次維護（僅限位於監看資料夾之下、未被排除且目前分支為目標分支的儲存庫，其他情況會說明原因並拒絕；忽略時機，並處理所有已啟用的種類）。文件會和一般執行一樣被 commit 並 push。`--documents` 可縮小要處理的種類（未定義的種類，或在該儲存庫中已停用的種類，會在不啟動 worker 的情況下被拒絕）。**注意**：縮小範圍的 `run-now` 同樣會推進已處理位置，因此縮小範圍之外的種類在該次 push 中不會被維護。成功時 `outcome` 為 `completed`。在指定為網站的儲存庫中，`--documents changelog` 會被拒絕。 |
| `recover --repo <path> [--apply] [--json]` | 用於在使用者自行確認狀態之後，從以 fail-closed 方式停止的維護記錄（結果不明的 commit / push、未能還原 index、無法確定中斷原因等）中脫離。不帶 `--apply` 時只顯示記錄（階段、錯誤、相關提交、已變更的文件、index 中殘留的路徑、被中斷 worker 的結束確認、記錄中的 HEAD 與目前 HEAD），不寫入任何內容。`--apply` 只刪除記錄（將其設為 complete），不改變工作樹、index、提交、ref、remote、設定與游標，也不會重新執行 commit、add、push。刪除之後，從下一次 push 或 `run-now` 起恢復維護（同一次 push 會被視為新的維護）。HEAD 領先於 upstream 時停止的記錄，刪除之後也要等到 push 或還原後才會恢復維護。它不讀取設定，因此也可用於未註冊或已暫停的儲存庫的記錄。被中斷的 worker 仍在執行、另一次維護正在執行、正在套用更新，或記錄處於未知階段（由較新版本寫入）時，會以 exit 1 拒絕。在 `--apply` 會被拒絕的情形（被中斷的 worker 仍在執行、未知階段）下，不帶 `--apply` 的顯示會給出原因並以 exit 0 結束。在無法確認 worker 是否已結束的環境（`pwsh`、`ps` 無法使用）中，附帶 `--apply` 即視為使用者的確認並刪除記錄，顯示時會給出提示。沒有記錄或記錄已完成時，輸出「沒有記錄」並以 exit 0 結束，不寫入任何內容。`--json` 輸出 `ok`、`repo`、`phase`、`error`、`commits`（`kind`、`sha`）、`changedPaths`、`indexPaths`、`workerCheck`、`recordHead`、`currentHead`（取不到時為 null）、`applied`、`message`。僅限 CLI，沒有管理介面按鈕，也沒有外掛技能。 |
| `docs list [--repo <path>]` / `docs show <id> [--repo <path>]` | 列出文件種類（內建與自訂），並顯示單一種類的詳細資訊（啟用或停用、目標路徑及其是否存在、上限、時機、範本狀態、最後完成時間；`show` 也會印出已設定的 guidance 與額外指示。唯讀，且不會印出文件內容）。 |
| `ui [--port <n>] [--no-open] [--tray]` / `ui --autostart on\|off` | 啟動管理介面（詳見前文；`--tray` 使其常駐）/ 切換 Setup 版的登入時常駐設定。不可使用 `--json`。 |
| `connect claude-code [--apply] [--executable <absolute path>]` / `--remove [--apply]` | 註冊 settings.json 的 hook（逐個 hook 取代Scriptura 的舊版 hook）／只移除 Scriptura 的 hook。在傳入 `--apply` 之前僅為預覽。 |
| `update [--check] [--auto on\|off]` | 顯示 Setup 版的自動更新狀態／立即檢查並下載（不套用）／切換自動更新。 |
| `update-apply` | 僅在沒有其他 Scriptura 處理程序正在執行時，才在驗證簽署者之後套用已下載的更新（登入時自動啟動。結果為一行 JSON，其 `status` 為 `unmanaged` / `disabled` / `nothingPending` / `busy` / `untrusted`（結束碼 2）/ `applied` / `error`（結束碼 1））。 |
| `uninstall-setup [--apply]` | 移除 Setup 版的註冊（指向自己的 hook 與登入時套用）。在傳入 `--apply` 之前僅為預覽。 |
| `install` / `hook` | 放置到安裝位置（傳統的進階做法；記錄於狀態資料夾的 `install.json`）／作為 hook 執行（通常不會直接呼叫）。 |

## 安全性

- **選擇啟用**：在指定監看資料夾（`watch add` 或管理介面）之前，什麼都不會執行，甚至不會建立狀態資料夾。範圍只保存在使用者自己的設定檔中。
- **自動 commit 並 push**：worker 在你真實的工作樹中執行，Scriptura 會不經詢問就 commit 並 push 目標文件；下面的執行後檢查發現問題時不會 commit。請選擇監看資料夾，使其中只包含可以接受這種做法的儲存庫，其餘的用 `exclude` 排除；先前的 propose 模式（更新提案）已不存在。
- **敏感樣式**：`.env*` / `*.pem` / `*.key` / `*.p12` / `*.pfx` / `id_rsa*` / `id_ed25519*` / `**/secrets/**` / `.git/config` 在 `restricted` 時，會被套用為 worker 的 Read / Edit 拒絕規則（`--disallowedTools`）。你可以用 `exclude` 追加，但無法取代它們而移除任何一項。使用 `bypass`（相容舊版；略過所有權限提示）時，這些規則不會被套用。
- **執行後檢查**：若 worker 變更了目標文件（與 `.gitignore`）以外的內容，其結果不會被採用。由於 worker 在使用者真實的工作樹中執行，無論權限模式為何，都會在 worker 前後比對工作樹中已追蹤與未追蹤的檔案（`target/` 等被忽略的檔案無法與使用者同時進行的工作區分，因此不在比對範圍內）。發現目標之外的變更時，`restricted` 視為 worker 違規並以失敗處理；`bypass` 則視為使用者同時進行的作業且不觸碰（工作樹與 index 維持原樣，也不納入 commit），只將文件的輸出限定路徑後 commit 與 push。公開之前若目標文件與記錄不一致，會因可能有同時編輯而將輸出存入 stash。限制：若只有目標文件被同時變更，則無法與 worker 的輸出區分，可能被一併 commit，因此維護執行期間請勿編輯目標文件。commit 與 push 的結果不確定時不會重新執行，而是透過狀態 DB 進行核對。上限、必要標題與已發布 CHANGELOG 項目的不變性，與權限模式無關，一律會被檢查（見上文）。
- **環境衛生**：源自父工作階段（例如桌面應用程式）的中繼設定，會從傳給 worker 的環境變數中移除。

## 費用與資料傳送

維護 worker（預設為 Sonnet）使用**你自己的 Claude 驗證**執行。worker 所讀取的儲存庫內容會被傳送到 Anthropic，且每次執行都會產生 Claude 的使用費用（消耗量）。每次 push 通常執行一次 worker；若仍有超出上限或缺少必要標題的違規，最多再執行兩次僅修正違規內容。所有執行的總時間以 `worker.timeout_secs` 作為上限。

## 診斷（doctor）

`scriptura doctor [--verify] [--json]` 會為每個項目回傳 `{id, status, detail}`（status 為 `ok` / `warn` / `fail` / `info`）。只要有任何 `fail`，結束碼就是 1。

它會檢查所支援的平台、`git`、`claude`（執行檔的解析）、`claude auth status`（在與 worker 相同的環境中執行，只查看結束碼與 `authMethod`）、`gh`（僅在監看範圍內有 GitHub 儲存庫時）、設定（包含代表舊格式設定的 `configLegacy` 以及代表已移除的更新提案遺留修補檔的 `legacyProposals`）、監看資料夾（`watch`；為空或有不存在的資料夾時給出警告，也會診斷狀態 DB 中已知的儲存庫根目錄）、狀態資料夾是否可寫入、重複的 hook 註冊，以及 `allowManagedHooksOnly` / `disableAllHooks`。對於 Setup 版，它還會回報外掛程式與 Setup 版之間的重複註冊（`setupPlugin`）、Setup 版的 hook 是否存在（`setupHook`）、遺留的舊版單機安裝（`legacyInstall`），以及自動更新狀態（`autoUpdate`）（非 Setup 版則只有單一個 `info` 項目 `setup`）。`kinds` 項目會檢查文件種類的範本是否可讀取（位置與大小），並在上限小於既有文件目前的大小時（下一次維護後若仍有違規，最多再執行兩次僅修正違規內容，仍有殘留時附上警告提交並推送），以及存在維護 `CHANGELOG.md` 的儲存庫時（與發布流程衝突），回報 `info`。`--verify` 只會檢查外掛程式隨附的 `SHA256SUMS` 中所列執行檔（`bin/scriptura.exe` 與 `libexec/scriptura-*`）的 SHA-256（啟動器、hook 與 skill 不在範圍內；外掛程式之外的執行檔也不在範圍內）。

## 狀態與儲存位置

| 位置 | Windows | macOS | Linux |
| --- | --- | --- | --- |
| 安裝位置（固定的執行檔 `bin\scriptura(.exe)`） | `%LOCALAPPDATA%\Programs\Scriptura` | `~/Library/Application Support/Scriptura/app` | `$XDG_DATA_HOME/scriptura`（預設為 `~/.local/share/scriptura`） |
| 狀態（DB、鎖、發布、維護歷程（在 DB 中）、設定變更歷史 `config-history/`、執行中的維護記錄 `activity/`（結束後刪除）、更新安裝後自動登入用的 `ui-handoff.json`（只含金鑰的雜湊，下次啟動時刪除）、用於保持常駐登入的 `ui-sessions-<port>.json`（只含工作階段的雜湊，結束後保留）） | `%LOCALAPPDATA%\Scriptura\state` | `~/Library/Application Support/Scriptura/state` | `$XDG_STATE_HOME/scriptura`（預設為 `~/.local/state/scriptura`） |

將 `SCRIPTURA_HOME` 設為絕對路徑時，狀態會放在 `<SCRIPTURA_HOME>/state`，安裝位置為 `<SCRIPTURA_HOME>/app`，設定則為 `<SCRIPTURA_HOME>/config.toml`。`SCRIPTURA_DB` 也可以只把狀態 DB 移到別處。範本放在與設定檔相同資料夾的 `templates/` 中。不會寫入任何東西到 Claude Code 的家目錄（除了 `connect claude-code --apply` / `--remove`、Setup 版的自動註冊，以及 `uninstall-setup --apply` 會改寫 `settings.json` 之外）。Setup 版的安裝位置（Windows 為 `%LOCALAPPDATA%\ScripturaApp`）由 Velopack 管理，並會在更新時被取代，因此不會在那裡保存任何狀態或設定。

## 舊設定的遷移（移除註冊、同意與 propose）

- 設定檔現在一律以 `schema = 4` 儲存。`schema` 為 1 至 3 或省略的檔案會被視為舊格式，並在讀取時轉換；下一次 hook（或任何設定變更）會一次性以 schema 4 儲存，把先前的內容保存到 `config-history/`，並一次性通知被捨棄的註冊數量。
- **儲存庫註冊（`[[repository]]`）與自動註冊政策（`[enrollment]`）不會遷移。** 更新後監看資料夾為空，在你用 `scriptura watch add --path <資料夾>` 或管理介面新增資料夾之前，不會維護任何儲存庫。`defaults`、`[kinds.*]` 與 `[worker]` 等設定會保留。
- 舊的 `consent` 與 `mode` 鍵也會被捨棄。`status` 以 `legacy`、`doctor` 以 `configLegacy` 回報仍為舊格式的設定。
- 為沒有設定檔的舊版使用者自動建立與以往行為相同的設定檔（所有儲存庫、`push` 模式、權限 bypass）的遷移已被移除。
- `<state>/proposals/` 中遺留的修補檔既不會被讀取，也不會被刪除。不需要的話請手動刪除；尚未套用的修補檔可以用 `git apply` 套用。用完即丟的複製（`work-*`）也不再被自動清理。
- 舊版 Scriptura 讀取 schema 4 的檔案時什麼都不做，因此同時使用外掛程式版與 Setup 版時，請兩者都更新。

## 不支援／未驗證

- 在 macOS 與 Linux 的實機上，僅驗證了下述內容的一部分（開發與驗證都在 Windows 上進行）。已設定在 GitHub 提供的執行器上以 CI 檢查：Linux（x64 / arm64）執行 Setup 版的隔離 E2E，macOS 進行建置、測試、簽署與公證；在 macOS 上套用更新尚未驗證。macOS Intel 不在支援範圍內。Setup 版針對 macOS 與 Linux 的程式碼（LaunchAgent、XDG autostart、處理程序偵測，以及簽署與位置檢查）是 Remnifold 實作的移植，甚至還沒有在 Windows 上確認過是否能編譯（僅在 CI 中確認）。
- 在 Windows 上，登入時的 Run 值不會繼承 `SCRIPTURA_HOME`（macOS 的 LaunchAgent 與 Linux 的 autostart 項目則會）。
- 在 worker 執行中被中斷的維護，會在確認 worker 已結束後才恢復（Windows 用 PowerShell 7，沒有則用 Windows PowerShell 5.1；其他平台用 `ps`）。只有無法確認時（例如沒有 `ps` 或執行失敗）才會略過。非 Windows 的路徑尚未在實機上驗證。
- 透過分支 + PR 發布的功能預計於日後提供。自訂種類僅限於固定路徑（glob 與子目錄掃描之後才會支援），而各種類對 model 與 effort 的覆寫、依監看資料夾的種類設定、強制套用範本，以及從 CLI 編輯設定（`set`），也都預計於日後提供。
- 管理介面的常駐（`ui --tray`）僅支援 Windows 與 macOS（不支援 Linux）。圖示為暫定設計（Windows 上是執行時繪製的圖案，macOS 上是系統符號）。在 macOS 上，已在實機確認啟動以及以 Ctrl+C 結束，但選單列圖示的顯示、點擊與選單尚未以目視確認。登入時常駐，以及套用更新後啟動常駐介面（Setup 版），尚未在實際安裝中驗證。

## 驗證

```powershell
Set-Location D:\Dev\Scriptura
cargo nextest run --locked --features test-support   # cargo install cargo-nextest --locked
cargo nextest run --locked --features test-support --profile quiescence
cargo build --release
cargo build --release --no-default-features   # 不含管理介面（ui feature）的建置
git diff --check
```

Setup 版（Velopack）的驗證以下列方式隔離，以確保絕不會碰到真實的安裝、`~/.claude/settings.json` 或 HKCU Run 值。

- 使用測試用的 packId（例如 `ScripturaVelopackTest`；不要使用 `ScripturaApp`），以及位於外部工作資料夾下的 `--installto`。
- 以每個處理程序為單位，將 `SCRIPTURA_HOME`、`CLAUDE_CONFIG_DIR` 與 `TEMP`/`TMP` 指向該工作資料夾（在 macOS 與 Linux 上，還有 `HOME` 與 `XDG_CONFIG_HOME`）。
- 以 `cargo build --release --features update-feed-test` 建置執行檔。只有帶有此 feature 的建置才會讀取 `SCRIPTURA_UPDATE_FEED_DIR`（將更新來源設為本機資料夾）與 `SCRIPTURA_UPDATE_ALLOW_UNSIGNED=1`（允許套用未簽署的套件）。絕不可將其包含在正式版本的建置中。
- 完成後，移除測試用的 Run 值（`<test packId> Update`）、解除安裝資訊與安裝位置。
- 登錄的單元測試使用侷限於檔案內的專用 hive（`RegLoadAppKeyW`），而不是真實的 Run 機碼。

這些測試使用本機隔離的 Git 儲存庫與原生 stub，不會呼叫真實的 Claude CLI 或任何外部儲存庫。例外：僅在找到 claude 時，會使用隔離的設定資料夾執行 `claude plugin validate`（`tests/plugin_layout.rs`）。每個測試都會在 `validation` 資料夾（或 `SCRIPTURA_TEST_BASE` 所指定的位置）下建立自己的工作資料夾，並在測試結束時（即使失敗）將其刪除。若要為了調查失敗而保留這些資料夾，請將環境變數 `SCRIPTURA_KEEP_TEST_DIRS` 設為任意值（此時不會刪除，也不會清理）。每次執行還會清理遺留的資料夾（例如中斷的執行所留下的，或以 `SCRIPTURA_KEEP_TEST_DIRS` 保留、已超過 1 小時且下一次執行未設定該變數的）。只有同時符合以下條件的資料夾才會被清理：含有測試放置的標記檔 `.scriptura-scratch`，名稱以測試使用的名稱（例如 `maintenance-`）開頭，是真實目錄（不是連結或接合點），且最後修改時間超過 1 小時。未滿 1 小時的（可能屬於並行的另一次執行）以及沒有標記的資料夾不會被刪除。`ops` 測試的工作資料夾預設建立在 cargo 的 `target/tmp` 而非 `validation` 之下，並遵循相同規則。`compat-golden` 使用固定名稱並重複使用，因此不會增加。`hook-test-stub` 僅供 `test-support` feature 使用，不會被部署。
