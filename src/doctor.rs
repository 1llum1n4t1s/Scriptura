// `scriptura doctor`: 設定・環境の診断。
//
// 設計上の要点:
// - 項目ごとに {id, status: ok|warn|fail|info, detail} を返す。status は「利用者が次に何をすべきか」で決める
//   （fail = このままでは動かない、warn = 動くが要確認、info = 参考）。
// - 診断は読み取り中心。設定・settings.json は書き換えない。状態フォルダーは、まだ無いときに作らない
//   （登録前に状態を残さない契約）ため、既存の最寄りの親フォルダーへ書込み試験をする。
// - **秘密値を出力しない**。`claude auth status` は worker と同じ環境変数除去（`scrub_host_env`）をかけて
//   実行し、終了コードと `authMethod`（定型の語だけ許可）しか読まない。トークン・メール等は読み捨てる。
//   detail に入れるのはパス・固定文言・定型の語だけで、環境変数の値や設定ファイルの内容は載せない。
// - `--verify` はプラグイン同梱の SHA256SUMS に載る本体（bin/scriptura.exe・libexec/scriptura-*）だけを照合する
//   （配布物の改変・取り違え検知）。ランチャー（bin/scriptura）・hooks・skills は照合の対象外。
use crate::{
    config::{self, Loaded, Worker},
    connect, maintenance,
    process::{capture, command},
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

/// 外部コマンド（claude / gh の認証確認）の期限。ネットワーク待ちで診断全体が固まらないようにする。
const AUTH_TIMEOUT: Duration = Duration::from_secs(20);

fn item(id: &str, status: &str, detail: impl Into<String>) -> Value {
    json!({"id": id, "status": status, "detail": detail.into()})
}

/// 診断を実行する。結果の `ok` は fail が 1 つも無いとき true。
pub fn run(verify: bool) -> Value {
    let snapshot = config::read();
    let valid = match &snapshot.loaded {
        Loaded::Ok(c) => Some(c),
        _ => None,
    };
    let worker = valid.map(|c| c.worker.clone()).unwrap_or_default();
    let mut items = vec![platform(), git()];
    let claude = claude_path(&worker);
    items.push(match &claude {
        Some(p) => item("claude", "ok", format!("{}", p.display())),
        None => item("claude", "fail", crate::t!("doctor.claude_missing")),
    });
    // 外部コマンド（claude auth status・gh auth status）は互いに独立なので同時に走らせ、待ち時間を重ねない。
    // 項目の並びは従来どおり（claudeAuth → gh）。
    let roots = valid.map(watched_roots).unwrap_or_default();
    let (claude_item, gh_item) = std::thread::scope(|s| {
        let claude_job = claude.as_deref().map(|p| s.spawn(move || claude_auth(p)));
        // 監視の範囲にある既知のリポジトリ（状態 DB に記録のあるルート。フォルダーは走査しない）。
        let gh_item = github_push_watched(&roots).then(gh_auth);
        let claude_item = claude_job.map(|j| {
            j.join().unwrap_or_else(|_| {
                item(
                    "claudeAuth",
                    "warn",
                    crate::t!("doctor.claude_auth_unknown"),
                )
            })
        });
        (claude_item, gh_item)
    });
    items.extend(claude_item);
    items.extend(gh_item);
    items.extend(config_items(&snapshot));
    items.extend(legacy_proposals_item());
    items.extend(kinds_items(valid, &roots));
    items.push(state_dir());
    items.extend(settings_items());
    if verify {
        items.push(verify_bundle());
    }
    let ok = !items.iter().any(|i| i["status"] == "fail");
    json!({"ok": ok, "items": items})
}

fn platform() -> Value {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let label = format!("{os}/{arch}");
    match (os, arch) {
        ("windows", _) => item("platform", "ok", label),
        // macOS / Linux は実装済みだが実機での通し確認が済んでいない。
        ("macos", "aarch64") | ("linux", "x86_64") | ("linux", "aarch64") => item(
            "platform",
            "warn",
            crate::t!("doctor.platform_unverified", platform = label),
        ),
        _ => item(
            "platform",
            "fail",
            crate::t!("doctor.platform_unsupported", platform = label),
        ),
    }
}

fn git() -> Value {
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    match maintenance::find_in_path(name, std::env::var_os("PATH")) {
        Some(p) => item("git", "ok", p.display().to_string()),
        None => item("git", "fail", crate::t!("doctor.git_missing")),
    }
}

/// worker と同じ解決（claude_path → PATH → 既知の導入先）。素の名前のままなら未発見。
fn claude_path(worker: &Worker) -> Option<PathBuf> {
    let p = maintenance::claude_executable(worker);
    (p.components().count() > 1 && p.is_file()).then_some(p)
}

/// `claude auth status` を worker と同じ環境で実行し、終了コードと authMethod だけを見る。
fn claude_auth(claude: &Path) -> Value {
    let mut c = command(&claude.to_string_lossy());
    c.args(["auth", "status"]);
    maintenance::scrub_host_env(&mut c);
    match capture(c, None, AUTH_TIMEOUT, false) {
        Ok(r) if r.code == Some(0) => {
            let method = serde_json::from_slice::<Value>(&r.stdout)
                .ok()
                .and_then(|v| v["authMethod"].as_str().map(str::to_string))
                // 定型の語（claude.ai / api_key など）だけ通す。想定外の文字列は載せない。
                .filter(|m| {
                    !m.is_empty()
                        && m.len() <= 40
                        && m.chars()
                            .all(|ch| ch.is_ascii_alphanumeric() || "._-".contains(ch))
                });
            match method {
                Some(m) => item(
                    "claudeAuth",
                    "ok",
                    crate::t!("doctor.claude_auth_method", method = m),
                ),
                None => item("claudeAuth", "ok", crate::t!("doctor.logged_in")),
            }
        }
        Ok(_) => item(
            "claudeAuth",
            "fail",
            crate::t!("doctor.claude_not_logged_in"),
        ),
        Err(_) => item(
            "claudeAuth",
            "warn",
            crate::t!("doctor.claude_auth_unknown"),
        ),
    }
}

/// 状態 DB に記録のあるリポジトリのうち、監視フォルダーの配下で除外されておらず、今も在るものの root。
/// 状態 DB の記録を読むだけで、フォルダーは走査しない（ブランチは問わない）。
fn watched_roots(config: &config::Config) -> Vec<PathBuf> {
    if config.watch.folders.is_empty() {
        return Vec::new();
    }
    let canonical = config.with_canonical_watch();
    let branch = config
        .watch
        .effective_branches()
        .into_iter()
        .next()
        .unwrap_or_default();
    maintenance::known_roots()
        .into_iter()
        .filter(|root| root.is_dir())
        .filter(|root| {
            // 範囲の判定だけが要るので、種類の解決まで行う `config::resolve` は使わない。
            !matches!(
                canonical.watch.skip_reason(root, &branch, cfg!(windows)),
                Some(config::SkipReason::NotWatched | config::SkipReason::Excluded)
            )
        })
        .collect()
}

/// 監視中の既知のリポジトリに GitHub の push 先があるか（gh が必要になる条件）。
fn github_push_watched(roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| {
        maintenance::push_target(root).is_some_and(|(_, urls)| {
            urls.iter()
                .filter_map(|u| config::normalize_remote(u))
                .any(|n| n.starts_with("github.com/"))
        })
    })
}

fn gh_auth() -> Value {
    let name = if cfg!(windows) { "gh.exe" } else { "gh" };
    let Some(gh) = maintenance::find_in_path(name, std::env::var_os("PATH")) else {
        return item("gh", "fail", crate::t!("doctor.gh_missing"));
    };
    let mut c = command(&gh.to_string_lossy());
    c.args(["auth", "status"]);
    match capture(c, None, AUTH_TIMEOUT, false) {
        Ok(r) if r.code == Some(0) => item("gh", "ok", crate::t!("doctor.gh_logged_in")),
        Ok(_) => item("gh", "fail", crate::t!("doctor.gh_not_logged_in")),
        Err(_) => item("gh", "warn", crate::t!("doctor.gh_auth_unknown")),
    }
}

fn config_items(snapshot: &config::Snapshot) -> Vec<Value> {
    let path = config::config_path();
    match &snapshot.loaded {
        Loaded::Missing => vec![item(
            "config",
            "warn",
            crate::t!("doctor.config_missing", path = path.display()),
        )],
        Loaded::Invalid(reason) => vec![item(
            "config",
            "fail",
            crate::t!(
                "doctor.config_invalid",
                path = path.display(),
                reason = config::first_line(reason)
            ),
        )],
        Loaded::Ok(c) => {
            let mut items = vec![item(
                "config",
                "ok",
                crate::t!(
                    "doctor.config_ok",
                    path = path.display(),
                    count = c.watch.folders.len()
                ),
            )];
            // 旧形式（schema 1〜3）のまま。変換して扱っており（リポジトリの登録は引き継がない）、
            // 次の hook か設定の変更で保存し直される。
            if let Some(legacy) = &snapshot.legacy {
                items.push(item(
                    "configLegacy",
                    "warn",
                    crate::t!(
                        "doctor.config_legacy",
                        schema = legacy.from_schema,
                        stopped = legacy.stopped
                    ),
                ));
            }
            // 監視フォルダーが無ければ何もしない。存在しないフォルダーは対象にならない（走査はしない）。
            if c.watch.folders.is_empty() {
                items.push(item("watch", "warn", crate::t!("doctor.watch_empty")));
            } else {
                let missing: Vec<&str> = c
                    .watch
                    .folders
                    .iter()
                    .map(String::as_str)
                    .filter(|p| !Path::new(p).is_dir())
                    .collect();
                if !missing.is_empty() {
                    items.push(item(
                        "watch",
                        "warn",
                        crate::t!("doctor.watch_missing", folders = missing.join(", ")),
                    ));
                }
            }
            items
        }
    }
}

/// 廃止した更新案（propose）が状態フォルダーに残していたパッチ。読みも消しもせず、場所と件数だけを知らせる
/// （未適用のパッチは `git apply` で当てられ、不要なら手で削除できる）。フォルダーが無ければ項目を出さない。
fn legacy_proposals_item() -> Option<Value> {
    let dir = maintenance::state_db_path().parent()?.join("proposals");
    if !dir.is_dir() {
        return None;
    }
    let patches = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .flat_map(|e| fs::read_dir(e.path()).into_iter().flatten().flatten())
        .filter(|e| e.path().extension().is_some_and(|x| x == "patch"))
        .count();
    Some(item(
        "legacyProposals",
        "info",
        crate::t!(
            "doctor.legacy_proposals",
            path = dir.display(),
            count = patches
        ),
    ))
}

/// 文書の種類（`[kinds.<id>]`）の診断。設定が読めているときだけ出す（読めない設定は `config` 項目が fail にする。
/// 種類の設定の検証は設定の読み込み時に行われるので、ここでは「読めた設定」の実行時の状態を見る）。
/// - `kinds`: 種類の数と、`templates/` のテンプレートが読めるか。読めない種類が対象の文書（`defaults.documents`）
///   にあり監視フォルダーもあるなら fail（保守が見送られ続ける）、そうでなければ warn。
/// - `kindsLimits`（info）: 上限が既存文書の現在の大きさより小さい（次の保守は棄却されうる）。
/// - `kindsChangelog`（info）: CHANGELOG を保守する対象がある（リリース作業との競合の注意）。
///
/// リポジトリは `known`（状態 DB に記録のある、監視中のルート）だけを見る。フォルダーは走査しない。
///
/// 出力はパス・数・定型の語だけ（設定ファイルや文書の内容は載せない）。読み取りだけで何も書かない。
fn kinds_items(config: Option<&config::Config>, known: &[PathBuf]) -> Vec<Value> {
    use config::Document;
    let Some(config) = config else {
        return Vec::new();
    };
    let settings_dir = config::config_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let documents = &config.defaults.documents;
    let custom: Vec<&str> = config
        .kinds
        .keys()
        .map(String::as_str)
        .filter(|id| !crate::kinds::is_builtin_id(id))
        .collect();

    // テンプレート: 種類ごとに実行時と同じ検査をする。リポジトリ内のファイルでないことの確認には、
    // 監視中の既知のリポジトリの各ルートを使う（無ければ存在しない場所を使う）。
    let mut roots: Vec<PathBuf> = known.to_vec();
    if roots.is_empty() {
        roots.push(std::env::temp_dir().join("scriptura-doctor-no-repository"));
    }
    let mut problems: Vec<String> = Vec::new();
    let mut blocking = false;
    let mut readable = 0usize;
    let defined = Document::BUILTIN
        .iter()
        .cloned()
        .chain(custom.iter().map(|id| Document::Custom((*id).to_string())));
    for doc in defined {
        let Some(kind) = crate::kinds::resolve_kind(config, &doc) else {
            continue;
        };
        if !matches!(kind.template, crate::kinds::TemplateSpec::File(_)) {
            continue;
        }
        let failure = roots.iter().find_map(|root| {
            crate::kinds::load_templates(std::slice::from_ref(&kind), &settings_dir, root).err()
        });
        match failure {
            None => readable += 1,
            Some(message) => {
                blocking |= !config.watch.folders.is_empty() && documents.contains(&doc);
                problems.push(config::first_line(&message).to_string());
            }
        }
    }
    let summary = crate::t!(
        "doctor.kinds_summary",
        custom = custom.len(),
        ids = if custom.is_empty() {
            String::new()
        } else {
            crate::t!("doctor.kinds_ids", ids = custom.join(", "))
        },
        readable = readable
    );
    let mut items = vec![if problems.is_empty() {
        item("kinds", "ok", summary)
    } else {
        item(
            "kinds",
            if blocking { "fail" } else { "warn" },
            crate::t!(
                "doctor.kinds_problems",
                summary = summary,
                problems = problems.join(" / ")
            ),
        )
    }];
    // 廃止した全体の上限が残っていれば、使っていないことと種類ごとの設定を案内する。
    let retired: Vec<&str> = [
        ("defaults.max_chars", config.defaults.max_chars),
        ("defaults.max_bytes", config.defaults.max_bytes),
    ]
    .into_iter()
    .filter_map(|(name, value)| value.map(|_| name))
    .collect();
    if !retired.is_empty() {
        items.push(item(
            "defaultsLimits",
            "info",
            crate::t!(
                "doctor.defaults_limits_ignored",
                fields = retired.join(", ")
            ),
        ));
    }

    // 上限と現在の大きさ、CHANGELOG の保守とリリース作業の併用。
    let mut over: Vec<String> = Vec::new();
    let mut push_changelog: Vec<String> = Vec::new();
    // サイトの指定はフォルダーの一致だけを見るので、ブランチは実効の先頭を渡す。
    let canonical = config.with_canonical_watch();
    let branch = config
        .watch
        .effective_branches()
        .into_iter()
        .next()
        .unwrap_or_default();
    let resolved = crate::kinds::resolve_kinds(config, documents);
    for root in known {
        if documents.contains(&Document::Changelog)
            && !config::resolve(&canonical, root, &branch).changelog_site
        {
            push_changelog.push(root.display().to_string());
        }
        for kind in &resolved {
            if kind.max_chars.is_none() && kind.max_bytes.is_none() {
                continue;
            }
            for rel in crate::kinds::default_paths(kind) {
                let path = root.join(&rel);
                let Ok(meta) = fs::metadata(&path) else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let bytes = meta.len();
                let chars = (kind.max_chars.is_some() && bytes <= 4 * 1024 * 1024)
                    .then(|| fs::read(&path).ok())
                    .flatten()
                    .map(|b| String::from_utf8_lossy(&b).chars().count() as u64);
                let too_many_chars = matches!((kind.max_chars, chars), (Some(m), Some(c)) if c > m);
                let too_many_bytes = kind.max_bytes.is_some_and(|m| bytes > m);
                if too_many_chars || too_many_bytes {
                    over.push(crate::t!(
                        "doctor.limit_over_item",
                        path = rel,
                        id = kind.id(),
                        repo = root.display()
                    ));
                }
            }
        }
    }
    if !over.is_empty() {
        items.push(item(
            "kindsLimits",
            "info",
            crate::t!("doctor.limit_over", items = over.join(", ")),
        ));
    }
    if !push_changelog.is_empty() {
        items.push(item(
            "kindsChangelog",
            "info",
            crate::t!("doctor.changelog_push", repos = push_changelog.join(", ")),
        ));
    }
    items
}

/// 状態フォルダーへ書き込めるか。未作成なら作らず、最寄りの既存の親で試す。
fn state_dir() -> Value {
    let dir = maintenance::state_db_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let existing = dir.ancestors().find(|a| a.is_dir());
    let Some(base) = existing else {
        return item(
            "stateDir",
            "fail",
            crate::t!("doctor.state_no_parent", path = dir.display()),
        );
    };
    let probe = base.join(format!(
        ".scriptura-doctor-{}",
        uuid::Uuid::new_v4().simple()
    ));
    match fs::write(&probe, b"") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            if base == dir {
                item(
                    "stateDir",
                    "ok",
                    crate::t!("doctor.state_writable", path = dir.display()),
                )
            } else {
                item(
                    "stateDir",
                    "ok",
                    crate::t!("doctor.state_creatable", path = dir.display()),
                )
            }
        }
        Err(e) => item(
            "stateDir",
            "fail",
            crate::t!(
                "doctor.state_unwritable",
                path = base.display(),
                error = e.kind()
            ),
        ),
    }
}

/// Claude Code の settings.json 由来の項目（hook の二重登録・組織ポリシー・旧登録）。
fn settings_items() -> Vec<Value> {
    let path = connect::settings_path();
    let settings = match fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) => v,
            Err(_) => {
                return vec![item(
                    "settings",
                    "warn",
                    crate::t!("doctor.settings_invalid", path = path.display()),
                )];
            }
        },
        // 無ければ確認する登録が無いだけ。
        Err(_) => json!({}),
    };
    // Setup 版なら、その実行ファイルを完全パス一致で指す hook も Scriptura のものとして数える
    // （Linux で AppImage の名前を変えた場合も二重登録を見落とさないため）。
    let own = crate::app_update::setup_executable();
    let scan = connect::scan_settings(&settings, own.as_deref());
    let (scriptura_hook, plugin_enabled) = (scan.scriptura_hook, scan.plugin_enabled);
    let mut items = Vec::new();
    items.push(if scriptura_hook && plugin_enabled {
        item("hookDuplicate", "warn", crate::t!("doctor.hook_duplicate"))
    } else {
        item("hookDuplicate", "ok", crate::t!("doctor.hook_single"))
    });
    let mut policy = Vec::new();
    if settings["allowManagedHooksOnly"] == json!(true) {
        policy.push("allowManagedHooksOnly");
    }
    if settings["disableAllHooks"] == json!(true) {
        policy.push("disableAllHooks");
    }
    items.push(if policy.is_empty() {
        item("hookPolicy", "ok", crate::t!("doctor.hook_policy_ok"))
    } else {
        item(
            "hookPolicy",
            "warn",
            crate::t!("doctor.hook_policy_warn", settings = policy.join(" / ")),
        )
    });
    // 旧登録の Stop hook（毎ターン発火する）が残っている。プラグインとの重複は hookDuplicate が案内する。
    if scan.old_stop_hook && !plugin_enabled {
        items.push(item(
            "oldStopHook",
            "warn",
            crate::t!("doctor.old_stop_hook"),
        ));
    }
    // Setup（Velopack）版の項目（プラグインとの重複・登録・旧単独導入の残存・自動更新）。管理外なら 1 項目だけ。
    items.extend(crate::app_update::doctor_items(
        plugin_enabled,
        scan.own_hook,
    ));
    items
}

/// SHA256SUMS の 1 行（`<hex>  <相対パス>`）を (hex, path) に分ける。
fn parse_sum_line(line: &str) -> Option<(&str, &str)> {
    let (hex, path) = line.split_once("  ")?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some((hex, path))
}

fn file_sha256(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    Some(crate::maintenance::hash(bytes))
}

/// 実行中の本体が `<plugin>/bin|libexec/` 配下なら、プラグインの SHA256SUMS と照合する。
fn verify_bundle() -> Value {
    let Ok(exe) = std::env::current_exe().and_then(fs::canonicalize) else {
        return item("verify", "info", crate::t!("doctor.verify_no_exe"));
    };
    verify_at(&exe)
}

/// `verify_bundle` の本体（実行ファイルのパスを引数にして単体で試せるようにしている）。
pub fn verify_at(exe: &Path) -> Value {
    let dir = exe.parent();
    let in_bundle = dir
        .and_then(Path::file_name)
        .is_some_and(|n| n == "bin" || n == "libexec");
    let root = dir.and_then(Path::parent);
    let (true, Some(root)) = (in_bundle, root) else {
        return item("verify", "info", crate::t!("doctor.verify_not_plugin"));
    };
    let sums = root.join("SHA256SUMS");
    let Ok(text) = fs::read_to_string(&sums) else {
        // プラグインの形（.claude-plugin/plugin.json）なのに SHA256SUMS が無いのは配布事故。
        return if root.join(".claude-plugin").join("plugin.json").is_file() {
            item("verify", "fail", crate::t!("doctor.verify_sums_missing"))
        } else {
            item("verify", "info", crate::t!("doctor.verify_no_sums"))
        };
    };
    let mut checked = 0;
    let mut listed_self = false;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Some((hex, rel)) = parse_sum_line(line.trim_end_matches('\r')) else {
            return item("verify", "fail", crate::t!("doctor.verify_bad_format"));
        };
        if rel.is_empty()
            || rel.starts_with('/')
            || rel.contains('\\')
            || rel.split('/').any(|s| s == ".." || s.is_empty())
        {
            return item("verify", "fail", crate::t!("doctor.verify_bad_path"));
        }
        let target = root.join(rel);
        let Some(actual) = file_sha256(&target) else {
            return item(
                "verify",
                "fail",
                crate::t!("doctor.verify_unreadable", path = rel),
            );
        };
        if !actual.eq_ignore_ascii_case(hex) {
            return item(
                "verify",
                "fail",
                crate::t!("doctor.verify_mismatch", path = rel),
            );
        }
        listed_self |= fs::canonicalize(&target).is_ok_and(|t| t == exe);
        checked += 1;
    }
    if !listed_self {
        return item("verify", "fail", crate::t!("doctor.verify_self_missing"));
    }
    item(
        "verify",
        "ok",
        crate::t!("doctor.verify_ok", count = checked),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sum_lines_are_parsed_strictly() {
        let hex = "a".repeat(64);
        assert_eq!(
            parse_sum_line(&format!("{hex}  bin/scriptura.exe")),
            Some((hex.as_str(), "bin/scriptura.exe"))
        );
        assert!(parse_sum_line("short  bin/x").is_none());
        assert!(parse_sum_line(&format!("{hex} bin/x")).is_none());
    }
}
