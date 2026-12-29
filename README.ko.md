[日本語](README.ja.md) | [English](README.md) | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md) | **한국어** | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md) | [Português (Brasil)](README.pt-BR.md)

# Scriptura

Scriptura는 본인 저장소에 push한 뒤 백그라운드에서 `AGENTS.md` / `DESIGN.md` / `README.md`(그리고 옵트인으로 `CHANGELOG.md`(웹사이트로 지정한 저장소는 제외)와 사용자 정의 커스텀 문서)를 유지 관리합니다. Claude Code의 hook(Bash 또는 PowerShell 도구로 `git push`를 실행한 직후와, 놓친 push를 처리하는 세션 시작 시)에서 실행되며, 유지 관리 worker는 Claude Code CLI(기본값은 `claude -p --model claude-sonnet-5-6 --effort medium`)입니다.

- **기본값이 안전합니다.** `scriptura watch add --path <폴더>`(또는 관리 화면)로 감시 폴더를 지정하기 전에는 아무것도 실행되지 않으며, 그 폴더 아래에 있는 저장소로의 push만 처리 대상입니다. 검토 단계는 없습니다. push할 때마다 worker가 대상 문서를 업데이트하고 Scriptura가 자동으로 commit과 push를 하며, 유지 관리 후 검사에서 대상 문서 외의 변경이 발견되면 commit하지 않습니다. 저장소 등록(`enable` / `disable`), 동의 기록과 이전의 `propose` 모드(업데이트 제안)는 제거되었습니다(「이전 설정의 마이그레이션」 참조).
- 설정은 사용자 홈 디렉터리 아래의 파일 하나(`config.toml`)와 그 옆의 `templates/` 폴더에서만 읽습니다. 저장소 안의 파일을 통한 활성화나 설정은 읽지 않습니다(다른 사람의 저장소를 clone하기만 해도 자동 동작이 시작되는 일이 없도록 하기 위해서입니다).
- 설정은 `scriptura ui`(브라우저 기반 관리 화면, 아래에서 설명)에서도 편집할 수 있습니다.

## 설치

### 플러그인(권장)

Claude Code 플러그인으로 설치하면 hook과 운영용 스킬(`/scriptura:setup` 등)이 함께 설치됩니다. `scriptura` 바이너리는 플러그인에 포함되어 있습니다(Windows에서는 `bin/scriptura.exe`이며, macOS / Linux에서는 `bin/scriptura` 런처가 `libexec/` 아래의 바이너리를 선택합니다. Windows에서도 hook이 Git Bash의 sh를 거치는 경우 같은 런처가 `bin/scriptura.exe`로 넘깁니다). 배포물을 빌드하는 방법은 `xtask/`(`cargo run --manifest-path xtask/Cargo.toml --locked -- package`)를 참조하십시오.

### Setup 판(자동 업데이트)

`ScripturaApp-win-Setup.exe`(Windows), `ScripturaApp-osx-Setup.pkg`(macOS) 또는 AppImage `ScripturaApp-linux-x64.AppImage` / `ScripturaApp-linux-arm64.AppImage`(Linux x64 / arm64)를 실행하면 관리자 권한 없이 사용자 단위로 설치됩니다(Windows의 설치 위치는 `%LOCALAPPDATA%\ScripturaApp\current\scriptura.exe`입니다). 업데이트는 `https://scriptura-updates.kagayoi.com`에서 제공되며(`releases.<channel>.json`이라는 이름의 Velopack 피드이고 채널은 `win` / `osx` / `linux-x64` / `linux-arm64`), Windows 배포물은 Certum 인증서로 서명되어 있고 macOS 배포물은 Developer ID로 서명되어 공증을 마쳤습니다. 요구 사항: Apple Silicon의 macOS 11 이상(Intel은 지원하지 않음), glibc 2.39 이상의 Linux.

- **등록은 자동입니다**: 설치 시점(Windows에서는 install hook, macOS와 Linux에서는 설치 후 인수 없이 처음 실행할 때)에 Claude Code `settings.json`의 hook이 Setup 판의 실행 파일을 가리키도록 설정됩니다. Scriptura 자신의 hook만 교체합니다(이전 단독 설치 `%LOCALAPPDATA%\Programs\Scriptura\bin\scriptura.exe`를 가리키는 hook은 Setup 판의 것으로 교체되며, 이전 파일은 삭제하지 않습니다). Windows에서는 hook이 exec form(`command`는 `/` 구분자의 절대 경로, `args`는 `["hook"]`)으로 등록되므로 Git Bash가 없어도 시작됩니다(Claude Code 2.1.139 이상 필요). Windows의 이전 형식 등록은 업데이트 때 자동으로 교체됩니다. macOS와 Linux에서는 hook이 셸 명령(`"<경로>" hook`) 그대로 유지되어 Claude Code 버전과 관계없이 동작하며, 기존 등록은 다시 쓰지 않습니다.
- **플러그인과의 중복 방지**: `settings.json`의 `enabledPlugins`에서 `scriptura@*`가 활성화되어 있으면 Setup 판은 `settings.json`에 등록하지 않습니다(등록하면 유지 관리가 두 번 실행되기 때문입니다). 플러그인을 계속 사용하거나, 플러그인을 비활성화하고 Setup 판으로 전환하는 것 중 하나를 선택하십시오. 비활성화한 뒤에는 인수 없는 실행 또는 다음 로그온 시 자동으로 등록됩니다.
- **자동 업데이트(기본값 ON)**: hook의 유지 관리가 끝난 뒤 하루에 최대 한 번(성공과 실패 모두 24시간으로 제한) 새 버전을 확인하고 내려받기만 합니다. **적용은 로그온 시에만 이루어집니다**. 로그온 시 실행되는 `scriptura update-apply`(Windows에서는 HKCU Run 값 `<packId> Update`, macOS에서는 LaunchAgent `com.kagayoi.<packId>.update`, Linux에서는 XDG autostart 항목 `com.kagayoi.<packId>.update.desktop`)가 Scriptura의 hook이나 관리 화면이 실행 중이지 않은지 확인하고 서명자를 검증한 뒤 업데이트를 적용합니다(재시작은 하지 않습니다. 다만 로그온 시 상주를 켜 둔 Windows·macOS에서는 교체 후 업데이터가 새 버전의 상주 관리 화면을 시작합니다). 실행 중인 것이 하나라도 있으면 아무것도 하지 않고 다음 로그온으로 넘깁니다(따라서 유지 관리 중인 hook이 강제 종료되는 일은 없습니다). 필요하면 관리 화면의 "업데이트 설치"(아래)로 직접 적용할 수도 있습니다. 업데이트를 적용하는 동안에는 hook의 유지 관리, `run-now`, 자동 업데이트 확인을 시작하지 않습니다.
- 상태는 상태 폴더(아래에서 설명)에 저장됩니다. `app-update.json`(`auto_update`와 마지막 확인 / 실패 시각), `app-update.log`(진단용), `setup-registration.json`(등록 결과)입니다.

```powershell
scriptura update                 # 자동 업데이트 설정, 마지막 확인, 내려받은 버전을 표시
scriptura update --check         # 제한을 무시하고 지금 확인/내려받기 (다음 로그온 시 또는 update-apply를 수동 실행할 때 적용)
scriptura update --auto off      # 자동 업데이트를 끔 (on으로 다시 켬)
scriptura update-apply           # 내려받은 업데이트를 적용 (보통은 로그온 시 자동 실행)
scriptura uninstall-setup        # Setup 판의 등록(hook과 로그온 적용) 제거를 미리 보기
scriptura uninstall-setup --apply
```

macOS와 Linux에는 제거 프로그램이 없으므로, `.app`을 휴지통으로 옮기기(또는 AppImage를 삭제하기) 전에 `scriptura uninstall-setup --apply`를 실행하십시오. Windows에서는 "설정 > 앱"에서 제거하면 같은 제거가 자동으로 수행됩니다. 어느 경우든 자기 자신을 가리키는 hook(전체 경로가 정확히 일치하는 것)과 로그온 등록만 제거되며, `config.toml`과 상태 폴더는 그대로 남습니다.

### 단독 `install` / `connect`(고급)

```powershell
Set-Location D:\Dev\Scriptura
cargo build --release
.\target\release\scriptura.exe install                       # 사용자별 고정 경로에 배치
& "$env:LOCALAPPDATA\Programs\Scriptura\bin\scriptura.exe" connect claude-code          # 등록 미리 보기
& "$env:LOCALAPPDATA\Programs\Scriptura\bin\scriptura.exe" connect claude-code --apply  # settings.json에 등록
```

`connect claude-code --apply`는 고정된 설치 경로를 Claude Code `settings.json`(`CLAUDE_CONFIG_DIR` 또는 `~/.claude`)의 hook에 등록합니다. 옛 Scriptura hook을 호출하는 hook만 hook 단위로 교체하며(같은 항목을 공유하는 다른 hook은 유지됩니다), 그 밖의 설정은 건드리지 않습니다. Windows에서는 hook이 exec form(`command`는 `/` 구분자의 실행 파일 절대 경로, `args`는 `["hook"]`)으로 등록되며, 셸을 거치지 않으므로 Git Bash가 필요 없습니다(Claude Code 2.1.139 이상 필요). Windows의 이전 형식(`"<경로>" hook` 한 문자열) 등록은 `--apply`를 다시 실행하면 교체됩니다. macOS와 Linux에서는 이전과 같이 셸 명령(`"<경로>" hook`)으로 등록됩니다. `--json` 출력의 `args`는 Windows에서만 나옵니다. `settings.json`이 심볼릭 링크이면 실체를 다시 쓰고 링크는 유지합니다. 쓰는 도중에 다른 곳에서 변경되면 쓰지 않고 오류로 처리합니다(다시 실행하십시오). 실행 파일 이름이 `scriptura(.exe)`이고 exec form(`args`가 정확히 `["hook"]`) 또는 이전 형식(`<executable> hook`)인 경우에만 Scriptura의 hook으로 간주하므로, 경로에 scriptura가 포함되어 있을 뿐인 다른 도구는 영향을 받지 않습니다. 첫 변경 전에 `settings.json.scriptura-backup`을 만들며, 손상된 JSON은 다시 쓰지 않습니다.

이전 등록은 매 턴마다 실행되는 Stop hook을 사용했습니다. `--apply`와 Setup 판의 등록은 Scriptura의 옛 Stop hook을 제거하고 세 가지 hook으로 대체합니다. Bash·PowerShell 도구에서 `push`를 포함한 명령 뒤의 PostToolUse와 PostToolUseFailure(`git push && gh pr create`처럼 push 뒤에 실패했을 때 실행됨), 그리고 `startup` / `resume` 시의 SessionStart입니다. `--remove`는 새 hook과 옛 hook을 모두 제거합니다. 명령 뒤의 hook은 도구마다 권한 규칙 하나 `Bash(* push*)`(`PowerShell(* push*)`도 동일)로 좁히므로 `git push`, `git -C <path> push`, `FOO=1 git push`, `bash -lc 'git push'`, `make push`가 모두 해당합니다. `echo push x` 같은 불필요한 일치는 새 push를 찾지 못해 아무 일도 하지 않고 끝납니다. 이 hook은 비동기이며, 다른 유지 관리가 실행 중이면 먼저 해당 저장소를 상태 DB에 "유지 관리 대기"로 등록한 뒤 끝날 때까지 최대 25분 기다립니다. 실행 중이던 유지 관리가 끝나면 그 hook이 자신의 처리 뒤에 대기 목록을 오래된 순으로 처리하므로, 끝까지 기다리지 못한 push나 기한 때문에 건너뛴 push도 나중에 처리됩니다. 같은 저장소로의 연속된 push는 최신 HEAD 기준의 한 번의 유지 관리로 합칩니다. 유지 관리 도중에 다음 commit·push가 와서 멈춘 경우 남은 문서는, 새 commit이 그 문서를 건드리지 않았고, 종료 후 편집되지 않았으며, staged가 없고, 하드 검사를 위반하지 않는 조건을 모두 만족하면 다음 유지 관리가 이어받아 commit합니다(worker 실행 중에 사용자가 쓴 커밋되지 않은 편집도 포함됩니다). `run-now`는 이전과 같이, 다른 유지 관리가 실행 중이면 즉시 거부합니다. Claude Code 밖에서 한 push나 세션의 작업 폴더가 아닌 저장소로의 push(`git -C <다른 경로> push`)는 해당 저장소에서 다음에 세션을 시작할 때 처리됩니다. 옛 Stop hook도 (기다리지 않고) 계속 받아들이며, 그것으로 호출되면 사용자 수준 settings.json의 옛 등록을 새 hook으로 자동으로 한 번만 이전하고 메시지로 알립니다(원래 내용은 `settings.json.scriptura-migration-backup[-N]`에 백업하며, 프로젝트의 `.claude/settings*.json`은 건드리지 않고, `--remove`한 등록은 되돌리지 않습니다). scriptura 플러그인이 활성화되어 있으면 새 hook을 추가하지 않고 옛 hook만 제거합니다. Setup 판은 자체 등록 경로로 이전합니다.

플러그인으로 옮길 때는 유지 관리가 두 번 실행되지 않도록 단독 등록을 제거하십시오(Scriptura의 항목만 제거하며 다른 설정은 건드리지 않습니다).

```powershell
scriptura connect claude-code --remove           # 미리 보기
scriptura connect claude-code --remove --apply   # 쓰기
```

worker는 데스크톱 세션의 중계 설정을 상속하지 않으므로, 사전에 단독 CLI에서 `claude auth login`을 실행해 두십시오. 사용하는 CLI는 `worker.claude_path` 설정이며, 없으면 PATH 상의 `claude`(Windows에서는 `claude.exe`)입니다. Windows에서는 추가로 Claude 데스크톱 앱에 포함된 가장 새로운 `%LOCALAPPDATA%\Claude-Data\claude_*\claude-code\<version>\<hash>\claude.exe`도 사용합니다.

## 처음 설정

유지 관리하려는 저장소가 들어 있는 폴더(저장소들을 모아 둔 상위 폴더 또는 저장소 하나)를 감시 폴더로 지정하십시오. 저장소를 하나씩 등록할 필요는 없습니다. 다음 중 하나를 수행하십시오.

- 플러그인을 설치한 경우: Claude Code에서 `/scriptura:setup`을 실행합니다(문서가 자동으로 commit·push된다는 점을 채팅으로 확인한 뒤 `scriptura watch add`를 실행합니다).
- 명령줄에서 직접 실행:

```powershell
scriptura watch add --path D:\Dev
```

`--path`는 존재하는 폴더의 절대 경로입니다. hook이 받은 저장소의 루트가 이 폴더 아래(일치 포함. 경로 구성 요소 단위로 비교하며 Windows에서는 대소문자를 구분하지 않음)에 있고, 제외(`watch exclude add --path <폴더>`. 하위 포함. `pause`도 같음) 아래에 있지 않으며, 현재 브랜치가 대상 브랜치(기본값은 `main`과 `master`. `watch branches set <브랜치>...`로 변경)일 때만 유지 관리합니다. 폴더를 탐색하지 않으며 서브모듈은 대상이 아닙니다. 범위가 넓어지는 작업(폴더 추가, 제외 해제, 브랜치 추가, 이력 복원)을 한 시각을 상태 DB에 기록하며, 그 이전의 push는 나중에 처리되지 않습니다(`run-now`는 영향을 받지 않음). 이후 대상 push가 있을 때마다 문서가 자동으로 commit·push됩니다(「비용과 데이터 전송」 참조). 이전의 `scriptura enable` / `disable`과 `--mode`, `--accept-consent` 옵션은 제거되었으며, 지정하면 오류로 거부됩니다.

## 설정 파일

| OS | 위치 |
| --- | --- |
| Windows | `%LOCALAPPDATA%\Scriptura\config.toml` |
| macOS | `~/Library/Application Support/Scriptura/config.toml` |
| Linux | `$XDG_CONFIG_HOME/scriptura/config.toml`(기본값 `~/.config/scriptura/config.toml`) |

`SCRIPTURA_CONFIG`(파일의 절대 경로) 또는 `SCRIPTURA_HOME`(`<SCRIPTURA_HOME>/config.toml`)으로 재정의할 수 있습니다. 보통은 `watch` / `pause` / `resume`과 관리 화면이 다시 쓰므로 직접 편집할 필요가 없습니다. 손상된 설정, 알 수 없는 키, 너무 새로운 `schema`는 "아무것도 하지 않음"으로 되돌아가며, `watch add` 같은 명령은 설정을 다시 쓰지 않고 실패합니다.

저장은 항상 `schema = 4`로 합니다. `schema`가 1~3이거나 생략된 파일(이전 Scriptura가 쓴 것)은 이전 형식으로 읽어 들일 때 변환합니다(저장소 등록은 이어받지 않습니다. 「이전 설정의 마이그레이션」 참조). 4보다 새로운 schema는 "아무것도 하지 않음"으로 처리합니다. 이전 버전의 Scriptura도 schema 4 파일을 읽으면 아무것도 하지 않으므로, 플러그인 판과 Setup 판을 함께 쓰는 경우에는 둘 다 업데이트하십시오.

```toml
schema = 4

[watch]
folders = ["D:/Dev"]                            # 감시 폴더(절대 경로. 비어 있거나 생략하면 아무것도 하지 않음. 최대 64개)
exclude = ["D:/Dev/Scratch"]                    # 하위 포함 제외(일시 중지 대신. 최대 64개)
branches = ["main", "master"]                   # 대상 브랜치(생략하면 main과 master)

[defaults]
documents = ["AGENTS.md", "DESIGN.md", "README.md"]
exclude = ["private/**"]                        # 기본 민감 패턴에 추가됨 (`)`, 공백, 제어 문자를 포함하는 패턴은 허용되지 않음)

[worker]
model = "claude-sonnet-5-6"
effort = "medium"
timeout_secs = 1200                             # 60..=1500 (hook의 1800초보다 짧게)
permission = "restricted"                       # restricted / bypass
claude_path = ""                                # 비어 있으면 PATH를 검색 (지정하면 절대 경로)
```

`folders`와 `exclude`는 절대 경로이며, 상대 경로·빈 항목·(정규화 후) 중복이 있으면 설정 전체가 유효하지 않게 되어 아무것도 실행되지 않습니다. `defaults.documents`, `[kinds.*]`, `[worker]`는 감시 대상의 모든 저장소에 공통이며 저장소별로 바꿀 수 없습니다.

## 문서 종류

유지 관리할 문서는 "종류"로 관리됩니다.

관리 화면에서는 같은 설정을 "설정"의 "문서" 탭에서 편집할 수 있습니다(기본 대상 문서 `defaults.documents`도 여기서 정합니다). 종류 표에서는 제한(`max_chars` / `max_bytes`), 시점(`timing.when`), 분할(`allow_split`, `split_hint_percent`)을 한꺼번에 바꿀 수 있고, 그 밖의 항목도 각 행의 "세부 설정"을 열면 목록에서 한꺼번에 저장할 수 있습니다(저장소 화면의 종류 이름 링크는 `?tab=kinds&open=<id>`이며 그 행의 세부 설정을 엽니다. 템플릿 내용의 편집과 사용자 정의 종류의 삭제도 세부 설정에 있고, 새 종류는 표의 마지막 행에서 추가합니다).

| 종류 | 대상 | 기본값 |
| --- | --- | --- |
| `agents` / `design` / `readme` | 기존과 같음(`AGENTS.md`와 개인용 override, 범위가 지정된 `AGENTS.md` / `DESIGN.md`, 루트 `README.md`) | 활성(`defaults.documents`의 기본값은 이 3종류 그대로) |
| `changelog` | 루트 `CHANGELOG.md` | **옵트인**(`documents`에 `CHANGELOG.md`를 나열했을 때만) |
| 커스텀(`[kinds.<id>]`) | `paths`에 고정 경로로 나열한 문서(최대 20종류. id는 소문자로 시작하며 소문자, 숫자, 하이픈으로 구성되고 최대 32자) | id를 `documents`에 나열했을 때만 |

대상 종류는 `defaults.documents`에 문서 이름(`"CHANGELOG.md"`) 또는 id(`"changelog"`. 커스텀 종류는 그 id)로 나열합니다. 처음 3종류만 사용하는 구성은 종류별 설정을 쓰지 않으면 이전과 완전히 동일하게 동작합니다(worker에 전달되는 프롬프트도 동일합니다).

### 종류별 설정(`[kinds.<id>]`)

사용자의 `config.toml`에서만 읽습니다. 모든 필드는 선택 사항이며, 내장 종류는 고정된 기본값 위에 덮어씌워집니다. 알 수 없는 키는 거부됩니다.

| 키 | 설명 |
| --- | --- |
| (종류의 id) | 커스텀 종류의 id는 소문자로 시작하며 소문자, 숫자, `-`만으로 구성되고 최대 32자입니다. 예약어 `new`는 사용할 수 없습니다(관리 화면의 URL과 충돌하기 때문입니다). |
| `paths` | 커스텀 종류의 대상 경로(1~10개, 필수). 내장 종류에는 쓸 수 없습니다. ASCII 영숫자와 `. _ / -`만, 상대 경로만, 확장자는 `md` / `markdown` / `mdx` / `txt` / `rst` / `adoc`만 허용됩니다. `.git` 아래의 경로, 내장 대상과 같은 문서(`AGENTS.md` 등), 민감 패턴이나 `exclude`에 일치하는 경로, 종류 사이에서 중복되는 경로는 거부됩니다. |
| `guidance` | 문서의 용도(커스텀 종류는 필수, 최대 1000자). 내장 종류에는 쓸 수 없습니다. |
| `create_if_missing` | 대상이 없을 때 생성해도 되는지 여부(내장 종류는 true, 커스텀 종류는 false). false이면 대상이 존재하지 않는 동안에는 허용 경로에도 프롬프트에도 나타나지 않습니다. |
| `template` | `"builtin"` / `"none"` / `"templates/<name>.md"`. 아래를 참조하십시오. |
| `max_chars` / `max_bytes` | 문서의 상한(문자 수와 바이트 수). 둘 다 지정하면 둘 다 적용됩니다. 키가 없으면 상한이 없으며 AGENTS도 같습니다. 새로 만드는 `config.toml`에는 `[kinds.agents]`와 `[kinds.design]`에 `max_chars = 3000`이 기록되고, 관리 화면에서 새로 만드는 사용자 지정 종류의 초기값도 3000입니다(기존 설정은 적힌 값 그대로). 상한은 종류별로만 설정합니다(`[defaults]`의 `max_chars` / `max_bytes`는 폐지되었으며, 남아 있어도 사용하지 않고 다음 저장 때 삭제합니다). 관리 화면의 종류 표에는 CHANGELOG 이외의 종류에 대해 최대 문자 수와 최대 바이트 수 입력란이 있으며, 비워 두고 저장하면 키가 삭제되어 상한이 없어집니다. |
| `allow_split` | 상위 문서의 세부 내용을 분할 폴더로 옮기는 것을 허용할지 여부. 기본값은 `readme`만 OFF, `agents`·`design`·사용자 지정 종류는 ON이며 `changelog`에는 사용할 수 없습니다. 이 키를 쓴 설정은 1.0.21 이하에서는 읽을 수 없습니다. |
| `split_dir` | 한도를 넘는 세부 내용을 옮길 수 있는 폴더(기본값 `docs/<id>`, `allow_split`이 ON이고 `max_chars` / `max_bytes`를 설정한 종류에서만 유효, `changelog`에는 사용할 수 없음). 파일 하나에 주제 하나, 최대 20개입니다. |
| `split_hint_percent` | 상한(`max_chars` / `max_bytes` 중 하나)의 이 비율을 넘고 상한 미만인 문서에 대해, 상한에 도달하기 전에 분할을 제안하는 비율(위반이 아닙니다). 값은 50·60·70·80·90 및 0(제안하지 않음)이며, 키가 없으면 80이고 그 밖의 값은 설정 오류입니다. 상한이 없는 종류, `allow_split`이 OFF인 종류, `changelog`에는 관련이 없습니다. 관리 화면의 종류 표(CHANGELOG 제외)에 드롭다운이 있습니다. 이 키를 쓴 설정은 1.0.22 이하에서는 읽을 수 없습니다. 분할이 ON인 종류에서는 분할 파일을 상위 문서로 되돌리는 기준도 됩니다. 상위 문서가 이 비율보다 30포인트 이상 낮으면 분할 파일의 내용을 문서로 되돌릴 수 있습니다(0이면 80으로 봅니다). |
| `instructions` | 추가 편집 지시(최대 2000자). `[defaults] instructions`(모든 종류가 공유)와 함께 2단계로 프롬프트 끝의 "사용자 설정에서 온" 부분에만 들어갑니다. 대상 경로, 안전 규칙, commit과 push의 처리 방식은 바꿀 수 없습니다. |
| `language` | 문서의 언어(`ja` / `en-US` 등). 생략하면 기존 문서의 언어를 따릅니다. 이는 생성되는 문서의 언어이며 화면과 출력의 언어와는 별개입니다(worker의 프롬프트는 영어이지만 `language`의 동작은 변하지 않습니다). `[defaults]`의 `language`(‘문서’ 화면의 ‘모든 문서에 공통인 설정’에 있는 드롭다운)를 설정하면 모든 문서에 하나의 언어가 적용되며 이 종류별 값보다 우선합니다. 종류별 값은 종류 목록의 "세부 설정"에서 고를 수 있습니다. |
| `required_headings` | 유지 관리 후에 존재 여부를 검사하는 제목(최대 20개). |
| `timing` | 실행 시점. 아래를 참조하십시오. |
| `changelog` | CHANGELOG 설정(`changelog` 종류에서만). 아래를 참조하십시오. |

`allow_split`이 OFF인 종류에 이미 분할 파일(지정한 `split_dir`, 없으면 `docs/<id>` 바로 아래의 추적 중인 `*.md`)이 있으면, 다음 유지 관리에서 상위 문서로 통합하고 분할 파일을 삭제합니다. AGENTS도 커도 통합합니다. README는 기본적으로 분할하지 않으므로, 이미 `docs/readme`로 분할된 README는 다음 유지 관리에서 통합됩니다. 계속 분할하려면 `[kinds.readme]`에 `allow_split = true`를 쓰십시오. 관리 화면의 종류 표에는 "분할 허용" 체크박스가 있고, `docs list --json` / `docs show --json`은 `allowSplit`을 출력합니다. 분할이 ON이고 상한(`max_chars` / `max_bytes`)이 있는 종류에서도 상위 문서에 여유가 있으면(`split_hint_percent`보다 30포인트 이상 낮을 때. 0은 80) worker에게 분할 파일의 내용을 상위 문서로 되돌리도록 안내합니다(되돌린 뒤에는 10포인트 낮은 값까지가 기준). 비워진 분할 파일은 다음 commit에서 삭제합니다. 상위 문서를 바꾸지 않고 분할 파일을 비우거나 삭제하면 그 유지 관리의 출력은 폐기됩니다.

**템플릿**은 설정 폴더 아래의 `templates/<name>.md`로만 지정할 수 있습니다(저장소 안의 파일과 임의의 절대 경로는 허용되지 않습니다. CHANGELOG의 `builtin`은 내장된 Keep a Changelog 템플릿입니다). 실행 시점에 파일이 일반 파일(링크가 아님)이고, 16 KiB 이하이며, UTF-8이고, 개행과 탭 이외의 제어 문자가 없고, `<<<`가 없으며, 저장소 밖에 있는지 검사하며, 하나라도 실패하면 worker를 시작하지 않고 처리 완료 위치도 진행하지 않은 채 실행을 건너뜁니다(파일을 고치면 다음에 처리됩니다). 템플릿은 새 문서를 만들 때의 구조로 사용되며, 기존 문서에서는 기존 구조가 우선합니다.

### 유지 관리 후 검사

한도(`max_chars` / `max_bytes`), `required_headings`, 릴리스된 CHANGELOG 항목의 불변성은 worker의 권한 모드(`restricted` / `bypass`)와 관계없이 Rust가 검사합니다. 한도나 필수 제목이 계속 위반이면 같은 hook 안에서 그 위반만 고치도록 worker를 최대 2번 다시 실행하고, 그래도 남으면 경고와 함께 commit하고 push합니다(경고는 hook 알림, `run-now --json`의 `warnings`, 기록에 표시됩니다). 릴리스된 CHANGELOG 항목이 바뀌면 worker의 출력을 폐기하고 commit 없이 유지보수를 마칩니다.

### 시점(`[kinds.<id>.timing]`)

| 키 | 설명 |
| --- | --- |
| `when` | `push`(기본값. push할 때마다) / `release`(릴리스 태그가 나타났을 때) / `manual`(`run-now`일 때만) |
| `paths` | glob의 배열. 이번 push 범위에서 변경된 경로 중 하나가 일치할 때만 해당 종류가 대상이 됩니다(생략하면 조건 없음) |
| `min_interval_hours` | 마지막 완료 이후의 최소 간격(0~720시간) |

CHANGELOG와, 대상이 존재하지 않고 생성도 허용되지 않는 커스텀 종류는 판단에서 제외되며, 처리할 문서가 없으면 worker를 시작하지 않고 처리 완료 위치만 진행합니다(`kind_runs`도 기록하지 않습니다). worker 실패 등으로 유지 관리를 재개할 때는, 먼저 기한이 된 종류만으로 재개합니다(상태에 기록되어 있습니다).

모든 조건은 AND로 평가됩니다. `release`는 `release_tag`(CHANGELOG 이외의 종류는 `v*`)에 일치하는 태그가 push된 위치에서 도달 가능하고 그 태그의 절이 `CHANGELOG.md`에 아직 없을 때 적용됩니다(CHANGELOG 이외의 종류도 같은 기준을 사용하므로, 릴리스 절차가 태그를 붙이기 전에 버전 절을 작성한다면 그 종류의 `release`는 절대 발동하지 않습니다). 기한이 된 종류만 한 번의 worker 실행으로 함께 처리하며, 기한이 된 종류가 없으면 worker를 시작하지 않고 처리 완료 위치만 진행합니다. 마지막 완료 시각은 상태 DB의 `kind_runs` 테이블에 종류별로 보관되고, 유지 관리를 기다리는 저장소는 `poll_queue` 테이블에 보관됩니다(상태 DB의 버전은 변하지 않습니다).

평가는 새 push가 감지되었을 때와 `run-now`일 때만 이루어집니다. 따라서 최소 간격은 "간격이 지난 뒤의 **다음 push**에 실행한다"는 뜻이며, 시간이 지났다는 것만으로는 발동하지 않습니다. 너무 일렀던 push의 변경은 다음 실행으로 이월되지 않지만, worker는 문서를 업데이트할 때 push 범위 전체의 diff를 봅니다. `run-now`는 시점을 무시하고 활성화된 모든 종류를 처리합니다.

### CHANGELOG 유지 관리(`[kinds.changelog.changelog]`)

- 기존 형식을 따릅니다(Keep a Changelog 내장 템플릿은 파일을 만들 때만 사용합니다). push할 때마다 `Unreleased` 절만 업데이트하며, worker는 릴리스된 절을 변경할 수 없습니다. Rust가 유지 관리 전후를 비교해서 릴리스된 절이 1바이트라도 바뀌었거나, 절이 사라지거나 순서가 바뀌었거나, 링크 참조 정의가 사라졌다면 위의 검사 위반으로 처리합니다(commit하지 않습니다).
- 이력은 Rust가 `CHANGELOG.md`를 마지막으로 변경한 commit부터 이번 push까지의 모든 것을 모아 **신뢰할 수 없는 데이터**로 프롬프트에 전달합니다(범위 내의 commit 제목, 변경된 경로, 태그. 합계 최대 48 KiB). restricted worker는 `git log`를 실행할 수 없기 때문입니다. Scriptura 자신의 유지 관리 commit은 제외됩니다.
- `on_release = "promote"`(기본값): 범위 내의 태그에 해당하는 버전의 절이 아직 없으면 `Unreleased`의 내용을 그 버전의 절로 옮깁니다. 절이 이미 있으면 아무것도 하지 않습니다(릴리스 절차가 먼저 작성했더라도 결과는 같습니다). `ignore`는 버전 절을 만들지 않습니다.
- `backfill = "tags"`(기본값): `CHANGELOG.md`가 없을 때, 도달 가능한 태그를 최신 것부터 거슬러 올라가며 최대 `backfill_max_releases`(1~50, 기본값 20)개의 태그, 그리고 인접한 태그 사이의 commit을 합계 최대 `backfill_max_commits`(1~1000, 기본값 300)개까지 사용하여 버전별 절을 만듭니다. `none`은 거슬러 올라가지 않습니다. `format`(`existing` / `keep-a-changelog`)과 `release_tag`(기본값 `v*`)도 지정할 수 있습니다.
- 파일 이름은 Git에서의 표기를 대소문자 구분 없이 해석합니다(`Changelog.md` 등도 대상입니다). 표기를 하나로 정할 수 없거나 편집 전의 내용을 Git에서 읽을 수 없으면 검증 불가로 간주하여 위반으로 처리합니다. `CHANGELOG.md`가 Git에서 무시되고 있으면 worker를 시작하지 않고 새로운 유지 관리를 건너뜁니다.
- 버전과 태그를 대응시킬 때는 `release_tag`의 고정 접두사(`v*`의 `v`, `release-*`의 `release-` 등)를 제외한 버전 이름도 일치로 간주합니다(`## [1.2.0]`). `## Version 1.2.0`, `## 2026-01-01 (v1.2.0)`, `## [v1.2.0]` 같은 제목도 태그 `1.2.0`에 대응합니다. BOM으로 시작하는 문서의 첫 줄 제목도 인식합니다. 위반 사유에는 제목 텍스트를 출력하지 않고 "n번째 버전 절"과 같이 번호로 표시합니다. 릴리스된 절의 링크 참조 정의에 대해서도 내용과 순서가 보존되었는지, 기존 레이블이 다시 정의되지 않았는지 검사합니다.
- 제한 사항: 태그만 push하는 경우(`git push --tags`)는 감지할 수 없습니다. 다음 브랜치 push 또는 `--follow-tags`로 처리됩니다. `CHANGELOG.md`를 유지 관리할 때, 같은 파일을 업데이트하는 릴리스 절차와 충돌할 수 있습니다(`doctor`가 이를 지적합니다).
- **웹사이트에는 CHANGELOG.md를 만들지 않음**(`skip_sites`, 키가 없으면 ON. 그리고 `sites`): Scriptura는 사이트를 자동으로 판별하지 않습니다. 관리 화면의 저장소 상세 화면에서 저장소를 웹사이트로 지정하거나(해제도 그곳에서) `sites`에 저장소 루트를 적습니다(절대 경로, 최대 64개. 감시 폴더의 상위 폴더는 유효하지 않으며, 감시 폴더와 같은 경로는 가능). CLI 명령은 없습니다. 직접 편집하면 확인 없이 다음 유지 관리부터 적용됩니다. `changelog` 종류가 활성이고 `skip_sites`가 ON이며, 저장소가 지정되어 있고 감시 범위 안에 있을 때(서브모듈 제외)에만 동작합니다. 그 저장소에서는 CHANGELOG를 만들지도 덧붙이지도 않으며, 루트의 추적 중인 `CHANGELOG.md`를 일반 유지 관리의 commit·push로 삭제합니다. 추적 중이며 커밋되지 않았거나 stage된 변경이 있는 것, ignore되지 않은 미추적 파일은 삭제하지 않고 push할 때마다 알립니다. ignore된 것은 그대로 둡니다. 유지 관리가 실패하면 HEAD에서 복원됩니다(다음 유지 관리에서 복원되는 경우도 있습니다). `packages/*/CHANGELOG.md` 등은 대상이 아닙니다. 삭제하는 회차에는 활성화된 AGENTS·README·DESIGN(`when = manual` 제외)도 시점과 관계없이 처리하며, CHANGELOG로의 링크나 기록을 요구하는 규칙을 뺍니다. `skip_sites` 또는 `sites`를 적은 설정은 1.2.5 이하에서는 읽을 수 없습니다.

### 구성 예(schema 4)

```toml
schema = 4

[watch]
folders = ["D:/Dev"]

[defaults]
documents = ["AGENTS.md", "DESIGN.md", "README.md", "CHANGELOG.md", "architecture"]
instructions = "Write in a plain, declarative style and never speculate"      # 모든 종류가 공유하는 추가 지시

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

[kinds.architecture]                              # 커스텀 종류
guidance = "Describe the system structure, responsibilities, and data flow"
paths = ["docs/ARCHITECTURE.md"]
create_if_missing = false
template = "templates/architecture.md"            # 설정 폴더 아래
max_chars = 15000
required_headings = ["Overview"]
[kinds.architecture.timing]
paths = ["src/**", "Cargo.toml"]
min_interval_hours = 24
```

## 설정 쓰기와 변경 이력

설정 쓰기는 CLI와 관리 화면 모두 같은 경로(`src/ops.rs`와 `config::update_in`)를 거칩니다. 쓰는 쪽은 상태 폴더의 `config-lock.sqlite3`로 직렬화되며, 관리 화면은 표시한 버전(파일의 SHA-256, 파일이 없으면 `missing`)을 비교하여 파일이 다른 곳에서 변경되었으면 저장하지 않고 다시 불러오도록 안내합니다(CLI는 버전을 비교하지 않습니다). 저장 직전에 이전 내용을 상태 폴더의 `config-history/`에 따로 보관하며(50개까지 유지), 저장은 원자적으로 이루어집니다. 손상된 설정은 다시 쓰지 않습니다. 아무것도 바꾸지 않는 작업은 저장도 보관도 하지 않습니다. 관리 화면의 "설정 변경 기록"에서 diff를 확인하고 복원할 수 있으며, 복원하기 전의 내용도 이력에 남습니다. 복원으로 감시 범위가 넓어지는 경우(폴더 추가, 제외 해제, 브랜치 추가)에는, 범위가 넓어지기 전의 push를 나중에 처리하지 않도록 저장하기 전에 그 시각이 기록됩니다.

## 관리 화면(`scriptura ui`)

```powershell
scriptura ui [--port <n>] [--no-open] [--tray]
scriptura ui --autostart on|off
```

저장소, 기록, 설정(문서 포함), 진단을 다루는 브라우저 기반 화면입니다. 9개 언어(ja, en, zh-CN, zh-TW, ko, es, fr, de, pt-BR)로 제공됩니다. 언어는 화면 하단(푸터)의 언어 선택(쿠키에 저장됨) → 브라우저의 `Accept-Language` → 영어 순으로 선택됩니다. 기본적으로는 상주하지 않으며, 화면에서 "종료"를 선택하거나 Ctrl+C를 누르거나 60분 동안 조작이 없으면 실행한 명령이 종료됩니다(`--tray`를 붙이면 상주합니다. 아래 참조). hook은 화면이 열려 있는지 확인하지 않습니다. cargo feature `ui`(기본값으로 활성)로 제어되며, `--no-default-features`로 빌드하면 포함되지 않습니다(그 경우 `scriptura ui`는 거부하고 종료합니다).

- **수신 대기**: `127.0.0.1`에서만(기본 포트는 7468이며 `--port 0`은 비어 있는 포트를 고릅니다). 포트가 사용 중이면 종료합니다.
- **상주(`--tray`)**: Windows에서는 시스템 트레이, macOS에서는 메뉴 막대에 아이콘을 두고 상주합니다(Linux는 지원하지 않으며, `--tray`는 거부하고 종료합니다). 아이콘을 클릭하면 관리 화면이 열리고, 오른쪽 클릭 메뉴에서 "관리 화면 열기", "업데이트 확인"(Setup 판 전용, "앱 및 업데이트"의 "앱 업데이트" 패널을 열고 자동으로 확인을 시작합니다), "종료"를 고를 수 있습니다. 상주 중에는 조작이 없어도 종료되지 않습니다. 세션도 만료되지 않으며(열어 둔 탭은 로그인된 상태로 유지됩니다) 아이콘에서 화면을 열 때마다 일회용 키를 다시 발급합니다(다시 발급한 키는 5분 뒤에 만료되고, 사용되지 않은 이전 키는 무효가 됩니다). 포트가 0이 아니면 앱·PC·브라우저를 다시 시작해도 로그인이 유지되고 고정한 탭도 로그인된 상태로 남습니다(쿠키 `scriptura_resident_<port>`(`HttpOnly; SameSite=Strict; Path=/`, 유효 기간 400일, 화면을 열 때마다 연장)를 상태 폴더의 `ui-sessions-<port>.json`에 저장한 최대 16개 세션의 SHA-256과 대조합니다). "종료"로는 로그아웃되지 않습니다. 모든 로그인을 무효로 하려면 종료한 뒤 이 파일을 삭제하세요(서버 쪽에서 로그인은 만료되지 않으며, 17번째 로그인에 밀려나거나 이 파일을 삭제할 때까지 유효합니다. 실행 중에 삭제해도 효과가 없습니다). Windows에서는 기본 포트로 상주 중일 때 `scriptura ui --tray`를 다시 실행하면 두 번째는 시작하지 않고, 상주 중인 쪽이 브라우저를 엽니다. 터미널이 아닌 곳(시작 메뉴 등)에서 실행되면 콘솔 창이 없는 프로세스로 다시 실행합니다.
- **로그온 시 상주(Setup 판 전용, 기본값은 ON)**: `scriptura ui --autostart off` 또는 "앱 및 업데이트"의 체크박스로 끄지 않으면 상주합니다(상태 폴더의 `app-update.json`에 있는 `tray_autostart`. 이전에 저장한 명시적인 OFF는 유지되며, 값이 없거나 읽을 수 없으면 ON으로 취급합니다). 로그온 항목은 늘리지 않고, 로그온 시의 `update-apply`가 끝난 뒤에 상주를 시작합니다(상주가 먼저 시작되면 설치 폴더에서 다른 프로세스가 실행 중인 것으로 간주되어 업데이트가 적용되지 않기 때문입니다). 업데이트를 적용한 로그온에서는 교체가 끝난 뒤 업데이터가 새 버전의 상주를 시작합니다. Setup 판의 시작 메뉴(인수 없는 실행)는 안내를 표시한 뒤 관리 화면을 상주시키고 브라우저로 엽니다. 상주 중에는 Scriptura가 설치 폴더에서 계속 실행되므로, 내려받은 업데이트가 적용되는 것은 다음 로그온이거나 패널의 "업데이트 설치"를 눌렀을 때입니다(아래). 플러그인에 포함된 실행 파일과 단독 `install`의 실행 파일에서는 `--autostart`를 사용할 수 없습니다(`ui --tray`로 상주하는 것은 가능합니다).
- **"앱 업데이트" 패널(Setup 판 전용)**: "앱 및 업데이트"(`/settings/app#updates`)의 "앱 업데이트" 패널에는 현재 버전, 자동 업데이트와 로그온 시 상주의 체크박스, "업데이트 확인" 버튼, "업데이트 설치" 버튼(새 버전이 있을 때 표시)이 있습니다. 확인은 24시간 간격을 무시하며 내려받지 않습니다. 설치는 내려받아 서명자를 검증한 뒤, 설치 폴더에서 다른 Scriptura 프로세스(hook, worker, 다른 관리 화면)가 실행 중이 아니고 run-now도 진행 중이 아니면 업데이터에 적용을 요청하고 관리 화면을 종료합니다(그렇지 않으면 아무것도 하지 않고 나중에 다시 시도하라고 안내하며, 강제 종료는 하지 않습니다). 상주 중이면 업데이터가 새 버전을 시작하고, 열려 있던 탭은 다시 시작이 끝나면 자동으로 다시 로그인합니다(돌아오지 않으면 트레이(메뉴 막대) 아이콘에서 관리 화면을 다시 여세요). 터미널에서 시작한 관리 화면은 종료만 합니다. 트레이 메뉴의 "업데이트 확인"은 `/settings/app?check_updates=1#updates`를 열고 자동으로 확인을 시작합니다. JavaScript가 없어도 같은 버튼으로 조작할 수 있으며 결과는 별도 화면에 표시됩니다. Setup 판이 아니면 패널에는 "Setup 버전에서만 사용할 수 있습니다"라고만 표시됩니다.
- **보호**: 실행할 때마다 생성되는 일회용 키 URL(`/auth?key=…`)을 한 번 세션 쿠키(`HttpOnly; SameSite=Strict`)로 교환합니다(쿠키가 없으면 응답은 401입니다). Host는 `127.0.0.1:<port>` 또는 `localhost:<port>`뿐이어야 하고, Origin이 있으면 same-origin이어야 하며, POST에는 same-origin(`Origin` 또는 `Sec-Fetch-Site`)과 CSRF 토큰이 필요합니다. CSP, `nosniff`, `no-store` 같은 응답 헤더가 추가되며 비밀 값은 표시되지 않습니다. 브라우저는 쿠키를 포트별로 분리하지 않으므로, 쿠키는 같은 PC의 다른 127.0.0.1 포트에서 실행 중인 서비스에도 전송됩니다(같은 사용자의 프로세스는 이미 설정 파일을 만질 수 있으므로, 우려되는 것은 권한이 다른 로컬 서비스뿐입니다).
- **충돌**: 저장은 표시한 버전을 비교하며, 파일이 다른 곳에서 변경되었으면 다시 불러오도록 안내합니다.
- **확인 화면**: 감시 범위가 넓어지는 작업(폴더 추가, 제외 해제, 브랜치 추가. 그 아래 저장소의 문서가 자동으로 commit·push됩니다), 권한을 `bypass`로 바꾸기, 커스텀 종류의 대상 경로 추가, `run-now`(및 이들을 포함하는 버전으로의 이력 복원)는 처음 제출할 때 쓰지 않고, 변경 사항 목록을 보여 주며 1회용 확인(10분간 유효)을 요구합니다. 파일 삭제가 일어나는 웹사이트 지정, `skip_sites`를 OFF에서 ON으로 바꾸기, CHANGELOG 종류를 유지 관리 대상으로 되돌리는 저장, `sites`가 늘어나거나 CHANGELOG·`skip_sites`를 다시 활성화하는 이력 복원도 마찬가지입니다.
- **화면**: 상단 바에 모든 이동처를 항상 표시합니다(테마·언어 선택과 "종료"는 페이지 하단 바). [보기] 홈(경고, 다음에 할 일, 실행 중·대기 중인 유지보수와 프로세스의 실시간 표시, 최근 유지보수, 저장소 상태. 감시 폴더가 비어 있으면 추가를 안내합니다) / 저장소(상태 DB에 기록이 있는 저장소의 목록과 상태. 상세 화면(`/repos/view?root=…`)은 작업(`run-now`, 일시 중지 = 제외에 추가 / 재개 = 제외 해제)을 제목에 두고 내부 정보는 접어 둡니다. 저장소 등록·활성화·제거 화면은 없어졌으며, 이전 화면에서의 제출은 아무것도 저장하지 않고 다시 불러오도록 안내합니다) / 유지보수 기록(결과, 커밋, 사유). [설정] 감시 범위(`/watch`. 감시 폴더·제외·대상 브랜치·웹사이트 지정의 편집) / 문서(모든 문서에 공통인 설정(기본 대상 문서, 언어, 상한, 공통 지시, 제외 항목)을 하나의 폼으로 저장합니다. 두 번째 탭(`?tab=common` / `?tab=kinds`)에서 문서 종류의 추가·편집·삭제와 `templates/`의 템플릿 편집을 합니다. 각 행의 세부 설정은 실제로 적용되는 값을 표시하고, 기본값과 같은 값은 미설정으로 저장합니다) / 유지보수 실행 / 앱 및 업데이트(업데이트, 로그온 시 상주, 버전, 설정 파일. `/settings/app`). [점검] 진단 / 설정 변경 기록(변경 이력, diff, 복원). 각 화면은 제목 바로 아래에 "여기서 할 수 있는 일"을 한 줄로 보여 줍니다. 이전의 "일반"(`/settings/general`), "문서 종류", "업데이트 제안", "동의" 화면은 제거되었습니다(예전 URL은 404를 반환합니다). "유지보수 실행" 화면의 모델과 effort는 입력하지 않고 목록에서 선택합니다. 모델 목록은 기본 목록이며, 환경 변수 `ANTHROPIC_API_KEY`가 이미 설정되어 있으면 "모델 목록 새로 고침" 버튼으로 Anthropic API에서 최신 모델을 메모리로 가져옵니다(키는 저장하거나 표시하지 않고, 화면을 열기만 해서는 통신하지 않으며, 목록에 없는 저장된 값은 "목록에 없는 값"으로 남깁니다). 시각은 화면을 실행하는 PC의 로컬 시간대(`YYYY-MM-DD HH:MM`)로 표시하며, 저장 형식과 CLI의 JSON은 바뀌지 않습니다. `run-now`는 시간이 걸리므로 백그라운드에서 실행되며 화면에서 상태를 확인할 수 있습니다.
- **유지보수 기록**: worker를 시작한 유지보수 실행과 그 전에 실패한 시도(hook과 `run-now`)를 한 번씩 상태 DB(`maintenance_runs`)에 기록하고 "유지보수 기록"에 표시합니다(저장소별 필터, 페이지당 50건). 실행 계기, 종류, 결과(커밋·푸시 완료 / 변경 없음 / 거부됨 / 보류 / 실패 / 결과 불명), 문서별 추가·삭제 줄 수, 범위와 결과 커밋, 사유를 보여 줍니다. 문서 본문과 diff는 저장하지 않습니다. 저장소별 최신 200건, 전체 2,000건까지 보관하며, 같은 실패가 반복되면 한 줄로 합쳐 "×횟수"로 표시합니다. worker를 시작하지도 실패하지도 않은 실행(기한이 된 종류가 없는 경우 등)은 기록하지 않습니다.

## 출력 언어

CLI, hook, 설치 프로그램의 안내 출력은 9개 언어(ja, en, zh-CN, zh-TW, ko, es, fr, de, pt-BR)로 제공됩니다. 언어는 `SCRIPTURA_LANGUAGE` → `LC_ALL` → `LC_MESSAGES` → `LANG` → OS 표시 언어 → 영어 순으로 선택됩니다. 관리 화면은 자체 선택 순서를 사용합니다(위에서 설명). JSON의 키와 기계용 값(`status`, `outcome`, `doctor`의 `id` 등)은 번역되지 않습니다.

## 명령

`ui`를 제외한 모든 명령은 `--json`(기계가 읽을 수 있는 JSON 객체 하나를 출력)을 받습니다. 성공은 종료 코드 0이고, 사용자 오류나 거부는 1입니다. 출력에는 비밀 값이 포함되지 않습니다.

| 명령 | 설명 |
| --- | --- |
| `watch list` | 감시 폴더, 제외, 대상 브랜치(생략 시의 main·master를 포함한 실효 값)를 표시합니다. |
| `watch add --path <folder>` / `watch remove --path <folder>` | 감시 폴더를 추가 / 삭제합니다(존재하는 폴더의 절대 경로. 최대 64개). 추가는 범위가 넓어지므로 그 이전의 push는 처리되지 않습니다. |
| `watch exclude add --path <folder>` / `watch exclude remove --path <folder>` | 하위를 포함해 제외 / 제외를 해제합니다(해제는 범위가 넓어집니다). |
| `watch branches set <branch>...` / `watch branches reset` | 대상 브랜치를 설정 / 기본값(main·master)으로 되돌립니다(브랜치 추가는 범위가 넓어집니다). |
| `pause [--repo <path>]` / `resume [--repo <path>]` | 해당 저장소(`--repo`를 생략하면 현재 작업 디렉터리의 저장소)를 제외에 추가 / 제외에서 해제합니다. 제거된 `enable` / `disable`(저장소 등록)과 `--mode` / `--accept-consent` 옵션, `review` / `apply` / `discard` 명령은 오류로 거부됩니다(`<state>/proposals/`에 남은 패치는 `git apply`로 적용할 수 있습니다). |
| `status` | 설치 상태, 설정, 감시 범위(`watch`: `folders`, `exclude`, `branches`, `effectiveBranches`), worker 설정, 설정 파일이 아직 이전 형식인지(`legacy`), Setup 판의 정보(`setup`: 관리 여부, packId, 버전, 실행 파일, 자동 업데이트, 로그온 시 관리 화면의 상주 여부(`trayAutostart`), 마지막 확인 / 실패 시각, 내려받은 버전, 등록 결과, 남아 있는 이전 단독 설치)를 표시합니다. `installedVersion`은 단독 `install`의 기록(`install.json`, 없으면 이전 버전의 `current.json`)에서 가져옵니다. `installForm`은 실행 중인 바이너리의 설치 형태(`setup` = Setup 버전, `standalone` = 단독 `install`, `other` = 플러그인 동봉 또는 개발 빌드)이고, `installed`는 단독 `install`의 설치 위치에 실행 파일이 있는지만 나타냅니다. |
| `doctor [--verify]` | 환경과 설정을 진단합니다(아래에서 설명). |
| `run-now [--repo <path>] [--documents <id,...>]` | push를 기다리지 않고 지금 바로 유지 관리를 한 번 실행합니다(감시 폴더 아래에 있고 제외되지 않았으며 현재 브랜치가 대상인 저장소에 한하고, 그 밖에는 이유를 알리며 거부합니다. 시점은 무시하고 활성화된 모든 종류를 처리합니다). 문서는 일반 실행과 똑같이 commit·push됩니다. `--documents`는 처리할 종류를 좁힙니다(정의되지 않은 종류나 해당 저장소에서 비활성화된 종류는 worker를 시작하지 않고 거부됩니다). **주의**: 좁힌 `run-now`도 처리 완료 위치를 진행하므로, 좁힌 범위 밖의 종류는 그 push에 대해 유지 관리되지 않습니다. 성공하면 `outcome`은 `completed`입니다. 웹사이트로 지정한 저장소에서는 `--documents changelog`를 거부합니다. |
| `recover --repo <path> [--apply] [--json]` | fail-closed로 멈춘 유지 관리 기록(결과를 알 수 없는 commit·push, index를 되돌리지 못함, 중단 원인을 특정할 수 없음 등)에서, 사용자가 직접 상태를 확인한 뒤 빠져나오기 위한 명령입니다. `--apply`가 없으면 기록(단계, 오류, 관련 커밋, 변경된 문서, index에 남은 경로, 중단된 worker의 종료 확인, 기록의 HEAD와 현재 HEAD)을 표시만 하고 아무것도 쓰지 않습니다. `--apply`는 기록만 삭제하여(complete로 만들어) 작업 트리, index, 커밋, ref, remote, 설정, 커서를 바꾸지 않으며 commit·add·push도 다시 실행하지 않습니다. 삭제한 뒤에는 다음 push 또는 `run-now`부터 유지 관리를 재개합니다(같은 push가 새로운 유지 관리로 취급됩니다). HEAD가 upstream보다 앞선 채 멈춘 기록은 삭제한 뒤에도 push하거나 되돌릴 때까지 유지 관리가 재개되지 않습니다. 설정을 읽지 않으므로 감시 범위 밖이거나 제외된 저장소의 기록에도 쓸 수 있습니다. 중단된 worker가 아직 실행 중이거나, 다른 유지 관리가 실행 중이거나, 업데이트를 적용하는 중이거나, 알 수 없는 단계의 기록(새 버전이 기록한 것)이면 exit 1로 거부합니다. `--apply`가 거부되는 조건(중단된 worker가 실행 중이거나 알 수 없는 단계)에서는 `--apply` 없는 표시가 이유를 보여 주고 exit 0으로 끝납니다. worker의 종료를 확인할 수 없는 환경(`pwsh`·`ps` 사용 불가)에서는 `--apply`를 붙인 것을 사용자의 확인으로 보고 삭제하며, 표시할 때 주의를 출력합니다. 기록이 없거나 완료된 경우 "기록이 없습니다"를 출력하고 exit 0으로 끝나며 아무것도 쓰지 않습니다. `--json`은 `ok`, `repo`, `phase`, `error`, `commits`(`kind`, `sha`), `changedPaths`, `indexPaths`, `workerCheck`, `recordHead`, `currentHead`(얻지 못하면 null), `applied`, `message`를 출력합니다. CLI 전용이며 관리 화면의 버튼과 플러그인 스킬은 없습니다. |
| `docs list [--repo <path>]` / `docs show <id> [--repo <path>]` | 문서 종류(내장과 커스텀)를 나열하고 하나의 상세(활성 또는 비활성, 대상 경로와 존재 여부, 상한, 시점, 템플릿 상태, 마지막 완료 시각. `show`는 설정된 guidance와 추가 지시도 출력합니다. 읽기 전용이며 문서 내용은 출력하지 않습니다)를 표시합니다. |
| `ui [--port <n>] [--no-open] [--tray]` / `ui --autostart on\|off` | 관리 화면을 실행합니다(위에서 설명. `--tray`로 상주) / Setup 판의 로그온 시 상주를 전환합니다. `--json`은 사용할 수 없습니다. |
| `connect claude-code [--apply] [--executable <absolute path>]` / `--remove [--apply]` | settings.json의 hook을 등록합니다(Scriptura의 이전 hook을 hook 단위로 교체) / Scriptura의 hook만 제거합니다. `--apply`를 지정하기 전까지는 미리 보기입니다. |
| `update [--check] [--auto on\|off]` | Setup 판의 자동 업데이트 상태를 표시 / 지금 확인하고 내려받기(적용하지 않음) / 자동 업데이트를 전환합니다. |
| `update-apply` | 서명자를 검증한 뒤, 다른 Scriptura 프로세스가 실행 중이지 않을 때만 내려받은 업데이트를 적용합니다(로그온 시 자동으로 시작됩니다. 결과는 `status`가 `unmanaged` / `disabled` / `nothingPending` / `busy` / `untrusted`(종료 코드 2) / `applied` / `error`(종료 코드 1) 중 하나인 JSON 한 줄입니다). |
| `uninstall-setup [--apply]` | Setup 판의 등록(자기 자신을 가리키는 hook과 로그온 적용)을 제거합니다. `--apply`를 지정하기 전까지는 미리 보기입니다. |
| `install` / `hook` | 설치 위치에 배치합니다(기존의 고급 경로. 상태 폴더의 `install.json`에 기록됨) / hook으로 실행합니다(보통 직접 호출하지 않습니다). |

## 안전

- **옵트인**: 감시 폴더를 지정(`watch add` 또는 관리 화면)하기 전에는 아무것도 실행되지 않으며 상태 폴더도 만들지 않습니다. 범위는 사용자 본인의 설정 파일에만 보관됩니다.
- **자동 commit과 push**: worker는 사용자의 실제 작업 트리에서 실행되며, Scriptura는 대상 문서를 묻지 않고 commit·push합니다. 아래의 실행 후 검사에서 문제가 발견되면 commit하지 않습니다. 그래도 괜찮은 저장소만 들어 있도록 감시 폴더를 고르고, 나머지는 `exclude`로 제외하십시오. 이전의 propose 모드(업데이트 제안)는 더 이상 없습니다.
- **민감 패턴**: `.env*` / `*.pem` / `*.key` / `*.p12` / `*.pfx` / `id_rsa*` / `id_ed25519*` / `**/secrets/**` / `.git/config`는 `restricted`일 때 worker의 Read / Edit 거부 규칙(`--disallowedTools`)으로 적용됩니다. `exclude`로 추가할 수는 있지만, 교체하여 일부를 제거할 수는 없습니다. `bypass`(기존 호환. 모든 권한 프롬프트를 건너뜀)에서는 이 규칙이 적용되지 않습니다.
- **실행 후 검사**: worker가 대상 문서(와 `.gitignore`) 이외를 변경한 경우 그 결과는 채택하지 않습니다. worker는 사용자의 실제 작업 트리에서 실행되므로, 권한 모드와 관계없이 worker 전후로 작업 트리의 추적 파일과 미추적 파일을 비교합니다(`target/` 같은 무시된 파일은 사용자의 동시 작업과 구별할 수 없어 제외). 대상 외 변경이 발견되면 `restricted`에서는 worker의 위반으로 보고 실패 처리하고, `bypass`에서는 사용자의 동시 작업으로 간주해 건드리지 않고(작업 트리와 index는 그대로이며 commit에도 넣지 않습니다) 문서의 출력만 경로를 한정해 commit·push합니다. 공개 전에 대상 문서가 기록과 다르면 동시 편집 가능성이 있으므로 출력만 stash에 보관합니다. 한계로, 대상 문서만 동시에 수정된 경우에는 worker의 출력과 구별할 수 없어 commit에 포함될 수 있으므로 유지보수가 실행되는 동안에는 대상 문서를 편집하지 마십시오. commit과 push 결과가 불확실할 때는 다시 실행하지 않고 상태 DB로 정합성을 맞춥니다. 한도, 필수 제목, 릴리스된 CHANGELOG 항목의 불변성은 권한 모드와 관계없이 검사합니다(위 참조).
- **환경 위생**: worker에 전달되는 환경 변수에서 부모 세션(데스크톱 앱 등)에서 유래한 중계 설정을 제거합니다.

## 비용과 데이터 전송

유지 관리 worker(기본은 Sonnet)는 **사용자 본인의 Claude 인증**으로 실행됩니다. worker가 읽는 저장소의 내용은 Anthropic으로 전송되며, 실행할 때마다 Claude 사용 요금(소비)이 발생합니다. worker는 push당 보통 한 번 실행되며, 제한이나 필수 제목 위반이 남으면 위반만 고치는 재실행을 최대 2회 수행합니다. 모든 실행의 합계에 `worker.timeout_secs`가 상한으로 적용됩니다.

## 진단(doctor)

`scriptura doctor [--verify] [--json]`은 항목마다 `{id, status, detail}`을 반환합니다(status는 `ok` / `warn` / `fail` / `info`). `fail`이 하나라도 있으면 종료 코드는 1입니다.

지원 플랫폼, `git`, `claude`(실행 파일 해석), `claude auth status`(worker와 같은 환경에서 실행하며 종료 코드와 `authMethod`만 확인), `gh`(감시 범위에 GitHub 저장소가 있을 때만), 설정(이전 형식 설정을 알리는 `configLegacy`, 제거된 업데이트 제안의 패치가 남아 있음을 알리는 `legacyProposals` 포함), 감시 폴더(`watch`. 비어 있거나 존재하지 않는 폴더가 있으면 경고하며, 상태 DB에 알려진 저장소 루트도 진단), 상태 폴더에 쓸 수 있는지, hook의 중복 등록, `allowManagedHooksOnly` / `disableAllHooks`를 검사합니다. Setup 판에 대해서는 플러그인과 Setup 판의 중복 등록(`setupPlugin`), Setup 판의 hook 존재 여부(`setupHook`), 남아 있는 이전 단독 설치(`legacyInstall`), 자동 업데이트 상태(`autoUpdate`)도 보고합니다(Setup 판이 아닌 경우에는 `info` 항목 `setup` 하나뿐입니다). `kinds` 항목은 문서 종류의 템플릿을 읽을 수 있는지(위치와 크기)를 검사하고, 상한이 기존 문서의 현재 크기보다 작을 때(다음 유지 관리에서 위반이 남으면 위반만 고치는 재실행을 최대 2회 수행하고, 그래도 남으면 경고와 함께 commit·push합니다)와 `CHANGELOG.md`를 유지 관리하는 저장소가 있을 때(릴리스 절차와의 충돌)에 `info`를 보고합니다. `--verify`는 플러그인에 포함된 `SHA256SUMS`에 나열된 바이너리(`bin/scriptura.exe`와 `libexec/scriptura-*`)의 SHA-256만 검사합니다(런처, hook, 스킬은 대상이 아니며, 플러그인 밖의 실행 파일도 대상이 아닙니다).

## 상태와 저장 위치

| 위치 | Windows | macOS | Linux |
| --- | --- | --- | --- |
| 설치 위치(고정 실행 파일 `bin\scriptura(.exe)`) | `%LOCALAPPDATA%\Programs\Scriptura` | `~/Library/Application Support/Scriptura/app` | `$XDG_DATA_HOME/scriptura`(기본값 `~/.local/share/scriptura`) |
| 상태(DB, 잠금, 게시,  유지보수 기록(DB 안), 설정 변경 이력 `config-history/`, 실행 중인 유지보수의 기록 `activity/`(끝나면 삭제), 업데이트 설치 후 자동 로그인용 `ui-handoff.json`(키의 해시만 저장. 다음 시작 때 삭제), 상주 로그인을 유지하는 `ui-sessions-<port>.json`(세션의 해시만 저장. 종료해도 남음)) | `%LOCALAPPDATA%\Scriptura\state` | `~/Library/Application Support/Scriptura/state` | `$XDG_STATE_HOME/scriptura`(기본값 `~/.local/state/scriptura`) |

`SCRIPTURA_HOME`을 절대 경로로 설정하면 상태는 `<SCRIPTURA_HOME>/state`, 설치 위치는 `<SCRIPTURA_HOME>/app`, 설정은 `<SCRIPTURA_HOME>/config.toml`에 놓입니다. `SCRIPTURA_DB`로 상태 DB만 다른 곳으로 옮길 수도 있습니다. 템플릿은 설정 파일과 같은 폴더의 `templates/`에 둡니다. Claude Code의 홈에는 아무것도 쓰지 않습니다(`connect claude-code --apply` / `--remove`, Setup 판의 자동 등록, `uninstall-setup --apply`가 `settings.json`을 다시 쓰는 경우는 예외입니다). Setup 판의 설치 위치(Windows `%LOCALAPPDATA%\ScripturaApp`)는 Velopack이 관리하며 업데이트할 때 교체되므로 상태나 설정은 거기에 보관하지 않습니다.

## 이전 설정의 마이그레이션(등록·동의·propose 제거)

- 설정 파일은 이제 항상 `schema = 4`로 저장됩니다. `schema`가 1~3이거나 생략된 파일은 이전 형식으로 읽어 들일 때 변환되며, 다음 hook(또는 설정 변경)이 한 번 schema 4로 저장하면서 이전 내용을 `config-history/`에 보관하고 버려진 등록의 수를 한 번 알립니다.
- **저장소 등록(`[[repository]]`)과 자동 등록 정책(`[enrollment]`)은 이어받지 않습니다.** 업데이트 후에는 감시 폴더가 비어 있으므로, `scriptura watch add --path <폴더>` 또는 관리 화면으로 폴더를 추가하기 전까지 아무것도 유지 관리되지 않습니다. `defaults`, `[kinds.*]`, `[worker]` 등의 설정은 유지됩니다.
- 이전의 `consent`와 `mode` 키도 버립니다. `status`는 이전 형식 그대로인 설정을 `legacy`로, `doctor`는 `configLegacy`로 알립니다.
- 설정 파일이 없는 기존 사용자에게 이전 동작(모든 저장소, `push` 모드, 권한 bypass)의 설정을 자동으로 만들던 마이그레이션은 없어졌습니다.
- `<state>/proposals/`에 남은 패치는 읽지도 삭제하지도 않습니다. 필요 없으면 직접 삭제하십시오. 적용하지 않은 패치는 `git apply`로 적용할 수 있습니다. 일회용 클론(`work-*`)의 자동 정리도 없어졌습니다.
- 이전 버전의 Scriptura는 schema 4 파일을 읽으면 아무것도 하지 않으므로, 플러그인 판과 Setup 판을 함께 쓰는 경우에는 둘 다 업데이트하십시오.

## 지원하지 않음 / 검증하지 않음

- macOS와 Linux의 실제 기기에서는 아래 내용 중 일부만 검증했습니다(개발과 검증은 Windows에서 수행합니다). GitHub 제공 러너의 CI에서 Linux(x64 / arm64)는 Setup 판의 격리 E2E로, macOS는 빌드·테스트·서명·공증으로 확인하도록 구성했습니다. macOS에서의 업데이트 적용은 검증하지 않았습니다. macOS Intel은 대상이 아닙니다. Setup 판의 macOS와 Linux용 코드(LaunchAgent, XDG autostart, 프로세스 감지, 서명 및 위치 검사)는 Remnifold 구현을 이식한 것이며 Windows에서 컴파일되는지조차 확인되지 않았습니다(CI에서만 확인합니다).
- Windows에서 로그온 Run 값은 `SCRIPTURA_HOME`을 상속하지 않습니다(macOS의 LaunchAgent와 Linux의 autostart 항목은 상속합니다).
- worker가 실행 중이던 도중에 중단된 유지 관리는 worker의 종료를 확인한 뒤에 재개합니다(Windows는 PowerShell 7, 없으면 Windows PowerShell 5.1, 그 밖의 플랫폼은 `ps`). 확인할 수 없을 때(`ps`가 없거나 실패 등)만 건너뜁니다. Windows 이외의 경로는 실제 기기에서 확인하지 않았습니다.
- 브랜치 + PR을 통한 게시는 나중에 예정되어 있습니다. 커스텀 종류는 고정 경로로 제한되어 있으며(glob과 하위 디렉터리 스캔은 나중에), 종류별 model과 effort의 재정의, 감시 폴더별 종류 설정, 템플릿의 강제 적용, CLI에서의 설정 편집(`set`)도 나중에 예정되어 있습니다.
- 관리 화면의 상주(`ui --tray`)는 Windows와 macOS에서만 사용할 수 있습니다(Linux는 지원하지 않습니다). 아이콘은 임시 디자인입니다(Windows는 실행 시에 그리는 도안, macOS는 시스템 기호). macOS에서는 시작과 Ctrl+C로의 종료를 실제 기기에서 확인했지만, 메뉴 막대 아이콘의 표시·클릭·메뉴는 눈으로 확인하지 못했습니다. 로그온 시 상주와 업데이트 적용 후의 상주 시작(Setup 판)은 실제 설치에서는 검증하지 않았습니다.

## 검증

```powershell
Set-Location D:\Dev\Scriptura
cargo nextest run --locked --features test-support   # cargo install cargo-nextest --locked
cargo nextest run --locked --features test-support --profile quiescence
cargo build --release
cargo build --release --no-default-features   # 관리 화면(ui feature)이 없는 빌드
git diff --check
```

Setup 판(Velopack)의 검증은 실제 설치, `~/.claude/settings.json`, HKCU Run 값을 절대 건드리지 않도록 다음과 같이 격리합니다.

- 테스트용 packId(예: `ScripturaVelopackTest`. `ScripturaApp`은 사용하지 않습니다)와 외부 작업 폴더 아래의 `--installto`를 사용합니다.
- `SCRIPTURA_HOME`, `CLAUDE_CONFIG_DIR`, `TEMP`/`TMP`를 프로세스 단위로 작업 폴더에 지정합니다(macOS와 Linux에서는 `HOME`과 `XDG_CONFIG_HOME`도).
- 실행 파일은 `cargo build --release --features update-feed-test`로 빌드합니다. 이 feature가 있는 빌드만 `SCRIPTURA_UPDATE_FEED_DIR`(업데이트 소스를 로컬 폴더로 함)과 `SCRIPTURA_UPDATE_ALLOW_UNSIGNED=1`(서명되지 않은 패키지의 적용을 허용)을 읽습니다. 프로덕션 빌드에는 절대 포함하지 마십시오.
- 끝나면 테스트용 Run 값(`<test packId> Update`), 제거 정보, 설치 위치를 제거합니다.
- 레지스트리 단위 테스트는 실제 Run 키가 아니라 파일에 가둔 전용 hive(`RegLoadAppKeyW`)를 사용합니다.

테스트는 로컬의 격리된 Git 저장소와 네이티브 스텁을 사용하며, 실제 Claude CLI나 외부 저장소를 호출하지 않습니다. 예외적으로 claude를 찾은 경우에만 격리한 설정 폴더에서 `claude plugin validate`를 실행합니다(`tests/plugin_layout.rs`). 각 테스트는 작업 폴더를 `validation` 폴더(또는 `SCRIPTURA_TEST_BASE`로 지정한 위치) 아래에 만들고, 테스트가 실패하더라도 테스트가 끝날 때 삭제합니다. 실패를 조사하기 위해 폴더를 남기려면 환경 변수 `SCRIPTURA_KEEP_TEST_DIRS`에 아무 값이나 설정하십시오(삭제도 정리도 하지 않습니다). 실행할 때마다 남은 폴더(중단된 실행의 것이나, `SCRIPTURA_KEEP_TEST_DIRS`로 남긴 것이 1시간이 지난 뒤 이 변수 없이 다음 실행을 한 경우)도 정리합니다. 정리 대상은 테스트가 두는 표식 파일 `.scriptura-scratch`가 있고, 이름이 테스트가 쓰는 이름(예: `maintenance-`)으로 시작하며, 실제 디렉터리(링크·정션이 아님)이고, 마지막 수정이 1시간보다 오래된 폴더뿐입니다. 1시간보다 새로운 것(동시에 실행 중인 다른 실행의 것일 수 있음)과 표식이 없는 폴더는 지우지 않습니다. `ops` 테스트의 작업 폴더는 기본적으로 `validation`이 아니라 cargo의 `target/tmp`에 만들어지며 같은 규칙을 따릅니다. `compat-golden`은 고정 이름으로 재사용하므로 늘어나지 않습니다. `hook-test-stub`은 `test-support` feature 전용이며 배포되지 않습니다.
