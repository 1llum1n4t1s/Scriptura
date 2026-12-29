#![cfg(feature = "test-support")]
mod common;
use common::Scratch;
use rusqlite::Connection;
use scriptura::config::{self, Config, Document, Permission, Watch, Worker};
use scriptura::maintenance::*;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
static ENV: Mutex<()> = Mutex::new(());

/// テストが設定する環境変数（`PATH` を除く）。Fixture の作成時と破棄時に全部消し、同じプロセスで走る
/// 次のテスト（`cargo test`）へ持ち越さない。増やすときはここへ足す。
const FIXTURE_ENV: &[&str] = &[
    "GIT_CONFIG_GLOBAL",
    "GIT_TRACE2_EVENT",
    "HOOK_CHILD_EXIT",
    "HOOK_CHILD_PID",
    "HOOK_GIT_FAIL_COMMIT",
    "HOOK_GIT_FAIL_PUSH",
    "HOOK_GIT_UNCERTAIN_OPERATION",
    "HOOK_GIT_WRITE_ON_LS_REMOTE",
    "HOOK_PARENT_SLEEP",
    "HOOK_REAL_GIT",
    "HOOK_STUB_EXIT",
    "HOOK_STUB_GH_BLOCK_AFTER",
    "HOOK_STUB_GH_EXIT",
    "HOOK_STUB_GH_JSON",
    "HOOK_STUB_GH_JSON_FILE",
    "HOOK_STUB_GITHUB_AFTER_WORKER",
    "HOOK_STUB_HEAD_CHANGE",
    "HOOK_STUB_PROMPT",
    "HOOK_STUB_REMOTE_ADVANCE",
    "HOOK_STUB_REMOTE_ADVANCE_DIVERGE",
    "HOOK_STUB_REMOTE_ADVANCE_FILE",
    "HOOK_STUB_SLEEP",
    "HOOK_STUB_SLEEP_AFTER_WRITE",
    "HOOK_STUB_STDOUT",
    "HOOK_STUB_WAIT_FOR",
    "HOOK_STUB_WRITES",
    "SCRIPTURA_CONFIG",
    "SCRIPTURA_DB",
    "SCRIPTURA_HOME",
    "SCRIPTURA_TEST_FAIL_AFTER_SPLIT_SAVE",
    "SCRIPTURA_TEST_FIXUP_MIN_SECS",
    "SCRIPTURA_TEST_GIT_TIMEOUT_MS",
    "SCRIPTURA_TEST_HOOK_LOCK_WAIT_MS",
    "SCRIPTURA_TEST_INDEX_LOCK_SEEN",
    "SCRIPTURA_TEST_WORKER_QUIESCENCE",
    "SCRIPTURA_TEST_WORKER_TIMEOUT_SECS",
];

/// 全リポジトリで push 後に保守する設定（push・権限バイパス・3 文書）。`watch.folders` は空のままで、
/// `Fixture::set_config` が空のときだけ作業フォルダー全体を監視対象にする。
fn all_push_config() -> Config {
    Config {
        worker: Worker {
            effort: "high".into(),
            permission: Permission::Bypass,
            ..Worker::default()
        },
        ..Config::default()
    }
}

/// 実行ファイルの名前（Windows は `.exe` 付き、それ以外は拡張子なし）。
/// スタブは `file_stem` で役割を決めるので、どちらの名前でも同じ役割になる。
fn exe(name: &str) -> String {
    format!("{name}{}", env::consts::EXE_SUFFIX)
}

/// 監視の開始時刻（`started_at`）が属する秒が終わるまで待つ。
/// reflog の時刻は秒精度（切り捨て）で、開始時刻は小数秒。待たないと、監視開始と同じ秒に行った
/// テスト内の push が「開始前の push」と判定されて見送られる。Windows では git が遅くて表に出ないが、
/// 速い Linux ランナーでは起きる。製品の判定は変えず、テストの順序だけを確定させる。
fn settle_after_monitor_start() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let rest = 1_000_000_000 - u128::from(now.subsec_nanos());
    std::thread::sleep(Duration::from_nanos(rest as u64) + Duration::from_millis(20));
}

/// PATH から本物の git を探す（`where.exe` や `which` に頼らず、Windows・Linux で同じ手順にする）。
/// フィクスチャが PATH へスタブを足す前に呼ぶこと。
fn find_real_git() -> String {
    let name = exe("git");
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        .map(|dir| dir.join(&name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("PATH に {name} が見つかりません"))
        .to_string_lossy()
        .into_owned()
}

/// 指定 PID のプロセスがまだ生きているか。
#[cfg(windows)]
fn process_alive(pid: &str) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_ACCESS_DENIED, GetLastError},
        System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    const STILL_ACTIVE: u32 = 259;
    let pid: u32 = pid.trim().parse().expect("PID が数値ではありません");
    // SAFETY: 取得したハンドルは必ず CloseHandle で閉じる。
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code) != 0;
        CloseHandle(handle);
        !ok || code == STILL_ACTIVE
    }
}

/// 指定 PID のプロセスがまだ生きているか。ゾンビ（終了済みで回収待ち）は終了扱いにする。
#[cfg(not(windows))]
fn process_alive(pid: &str) -> bool {
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .is_some_and(|state| state != "Z" && state != "X"),
        Err(_) if !std::path::Path::new("/proc/self").exists() => Command::new("kill")
            .args(["-0", pid])
            .output()
            .is_ok_and(|o| o.status.success()),
        Err(_) => false,
    }
}

/// 指定 PID のプロセスが `millis` ミリ秒以内に終了するまで待つ。終了していれば true。
fn wait_process_exit(pid: &str, millis: u64) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_millis(millis);
    loop {
        if !process_alive(pid) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
#[test]
fn uncertain_commit_from_stop_is_never_automatically_repeated() {
    uncertain_operation_from_stop_is_never_repeated("commit");
}
#[test]
fn uncertain_push_from_stop_is_never_automatically_repeated() {
    uncertain_operation_from_stop_is_never_repeated("push");
}
/// `operation`（commit か push）の終了が確認できないと、記録を残して止まり、次の Stop でも繰り返さない。
fn uncertain_operation_from_stop_is_never_repeated(operation: &str) {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    fs::write(f.root.join("source.txt"), "new push").unwrap();
    f.git(&["add", "source.txt"]);
    f.git(&["commit", "-m", "new"]);
    f.git(&["push"]);
    f.stub_git();
    f.stubs(&["pipe-grandchild"]);
    f.helper_environment();
    f.writes(json!({f.root.join("AGENTS.md").to_str().unwrap():"maintained"}));
    unsafe {
        env::set_var("HOOK_GIT_UNCERTAIN_OPERATION", operation);
        env::set_var("SCRIPTURA_TEST_GIT_TIMEOUT_MS", "10000")
    };
    let cursor_before = {
        let db = open_state_db().unwrap();
        db.query_row(
            "SELECT fingerprint,pushed_commit FROM poll_cursors",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .unwrap()
    };
    let message = handle_hook(&json!({"hook_event_name":"Stop","cwd":f.root}))
        .unwrap()
        .unwrap();
    assert!(message.contains(operation) && message.contains("未確定"));
    if operation == "commit" {
        let runs = f.runs();
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert_eq!(runs[0].run.outcome, "unknown");
    }
    let state = f.state();
    assert_eq!(state["phase"], "committing");
    assert!(state["index"].as_str().is_some_and(|s| !s.is_empty()));
    assert_ne!(state["before"]["AGENTS.md"], state["after"]["AGENTS.md"]);
    if operation == "push" {
        assert!(!state["commit"].as_str().unwrap().is_empty());
    }
    let head = f.git(&["rev-parse", "HEAD"]);
    let remote = f.git(&["rev-parse", "origin/main"]);
    if operation == "push" {
        assert_eq!(head, remote)
    } else {
        assert_ne!(head, remote)
    }
    let cursor_after = {
        let db = open_state_db().unwrap();
        db.query_row(
            "SELECT fingerprint,pushed_commit,error FROM poll_cursors",
            [],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .unwrap()
    };
    assert_eq!(
        (&cursor_after.0, &cursor_after.1),
        (&cursor_before.0, &cursor_before.1)
    );
    assert!(cursor_after.2.is_some());
    let _ = handle_hook(&json!({"hook_event_name":"Stop","cwd":f.root})).unwrap();
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(f.git(&["rev-parse", "origin/main"]), remote);
    assert_eq!(f.state()["phase"], "committing");
    assert_eq!(f.state()["error"], state["error"]);
    f.finish_live_helper();
}
#[test]
fn github_url_path_is_not_normalized_before_guard() {
    assert_eq!(
        github_repository("https://github.com/owner/repo.git?query=/x#fragment").unwrap(),
        Some("owner/repo".into())
    );
    for url in [
        "https://github.com/owner/x/../repo",
        "https://github.com/owner/%2e%2e/repo",
        "https://github.com?next=/owner/repo",
    ] {
        assert!(github_repository(url).is_err(), "{url}");
    }
}
#[test]
fn graphql_falsey_errors_match_python_without_skipping_shape_checks() {
    let f = Fixture::new();
    f.git(&[
        "remote",
        "set-url",
        "--push",
        "origin",
        "https://github.com/owner/repo.git",
    ]);
    for value in [
        Value::Null,
        json!(false),
        json!(0),
        json!(""),
        json!([]),
        json!({}),
    ] {
        let mut response = json!({"data":{"repository":{"nameWithOwner":"owner/repo","ref":{"associatedPullRequests":{"nodes":[],"pageInfo":{"hasNextPage":false}}}}}});
        response["errors"] = value;
        unsafe { env::set_var("HOOK_STUB_GH_JSON", response.to_string()) };
        assert_eq!(
            external_pr_error(&f.root, "origin", "refs/heads/main"),
            None
        );
    }
    unsafe {
        env::set_var(
            "HOOK_STUB_GH_JSON",
            json!({"errors":[],"data":{}}).to_string(),
        )
    };
    assert!(
        external_pr_error(&f.root, "origin", "refs/heads/main")
            .unwrap()
            .contains("不明")
    );
}
#[cfg(windows)]
#[test]
fn null_stdio_with_inherited_windows_handles_still_has_deadline() {
    let f = Fixture::new();
    f.stubs(&["null-parent", "pipe-grandchild"]);
    f.helper_environment();
    let c = scriptura::process::command(
        f.base
            .join("bin")
            .join(exe("null-parent"))
            .to_str()
            .unwrap(),
    );
    let result = scriptura::process::capture(c, None, Duration::from_millis(3000), false);
    assert!(result.err().unwrap().to_string().contains("unconfirmed"));
    f.finish_live_helper();
}
#[test]
fn logical_parent_cwd_is_rejected_before_worker() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    fs::create_dir(f.root.join("child")).unwrap();
    fs::write(f.root.join("source.txt"), "new").unwrap();
    f.git(&["add", "source.txt"]);
    f.git(&["commit", "-m", "new"]);
    f.git(&["push"]);
    let cwd = f.root.join("child/..");
    assert!(
        handle_hook(&json!({"hook_event_name":"Stop","cwd":cwd}))
            .unwrap()
            .unwrap()
            .contains("リポジトリ外")
    );
    assert!(!f.base.join("prompt.json").exists());
}
#[test]
fn head_change_during_worker_preserves_uncommitted_document() {
    let f = Fixture::new();
    unsafe { env::set_var("HOOK_STUB_HEAD_CHANGE", "1") };
    f.writes(json!({f.root.join("AGENTS.md").to_str().unwrap():"worker change"}));
    assert!(f.maintain().unwrap().contains("HEAD"));
    assert_eq!(
        f.git(&["show", "--format=", "--name-only", "HEAD"]),
        "source.txt\n"
    );
    assert!(
        f.git(&["status", "--porcelain", "--", "AGENTS.md"])
            .contains("AGENTS.md")
    );
}
/// worker の実行中に利用者が `AGENTS.md` を編集する状況を作る。worker スタブは編集が済むまで終わらない。
/// worker が起動しなければ、スレッドが panic する（編集が起動前に入らないようにする）。
fn edit_agents_while_worker_waits(f: &Fixture) -> std::thread::JoinHandle<()> {
    let prompt = f.base.join("prompt.json");
    let agents = f.root.join("AGENTS.md");
    let edited = f.base.join("user-edited");
    unsafe { env::set_var("HOOK_STUB_WAIT_FOR", &edited) };
    std::thread::spawn(move || {
        wait_for_file(&prompt);
        fs::write(agents, "USER UNCOMMITTED EDIT").unwrap();
        fs::write(edited, "").unwrap();
    })
}
#[test]
fn user_edit_during_worker_survives_the_next_maintenance_after_a_head_change() {
    let f = Fixture::new();
    unsafe { env::set_var("HOOK_STUB_HEAD_CHANGE", "1") };
    let user = edit_agents_while_worker_waits(&f);
    let first = f.maintain().unwrap();
    user.join().unwrap();
    assert!(first.contains("HEAD"), "{first}");
    assert_eq!(f.state()["phase"], "ready");
    assert_eq!(
        fs::read_to_string(f.root.join("AGENTS.md")).unwrap(),
        "USER UNCOMMITTED EDIT"
    );
    unsafe { env::remove_var("HOOK_STUB_HEAD_CHANGE") };
    f.push_change("next push");
    assert_eq!(f.maintain(), None);
    assert_eq!(
        fs::read_to_string(f.root.join("AGENTS.md")).unwrap(),
        "USER UNCOMMITTED EDIT",
        "利用者の編集が戻された"
    );
    let state = f.state();
    assert_eq!(state["phase"], "complete");
    assert_eq!(state["before"]["AGENTS.md"], json!(hash("instructions")));
    assert_eq!(state["carried"], json!(["AGENTS.md"]));
    assert!(
        f.git(&["show", "HEAD:AGENTS.md"])
            .contains("USER UNCOMMITTED EDIT"),
        "引き継いだ内容を commit する"
    );
    assert_eq!(f.git(&["status", "--porcelain"]), "", "作業ツリーはきれい");
    assert!(
        state["notes"].to_string().contains("AGENTS.md"),
        "引き継いだパスを知らせる: {state}"
    );
}
#[test]
fn an_old_head_changed_record_in_another_language_only_drops_the_record() {
    let f = Fixture::new();
    unsafe { env::set_var("HOOK_STUB_HEAD_CHANGE", "1") };
    let user = edit_agents_while_worker_waits(&f);
    let first = f.maintain().unwrap();
    user.join().unwrap();
    assert!(first.contains("HEAD"), "{first}");
    unsafe { env::remove_var("HOOK_STUB_HEAD_CHANGE") };
    let mut state = f.state();
    let object = state.as_object_mut().unwrap();
    object.remove("head_changed");
    let other = scriptura::locale::Language::ALL
        .iter()
        .map(|l| scriptura::locale::tr_in(*l, "maint.head_changed_uncommitted"))
        .find(|text| *text != state["error"].as_str().unwrap())
        .unwrap();
    state["error"] = json!(other);
    f.save(&mut state);
    f.push_change("next push");
    assert_eq!(f.maintain(), None);
    assert_eq!(
        fs::read_to_string(f.root.join("AGENTS.md")).unwrap(),
        "USER UNCOMMITTED EDIT",
        "利用者の編集が戻された"
    );
    assert_eq!(f.state()["phase"], "complete");
}

impl Fixture {
    /// worker が `writes` を書いたあとに HEAD が動き、保守が未コミットで止まった状態を作る。
    /// 続く保守の worker が同じ内容を書き直さないよう、書き込みの指定は外す。
    fn stop_on_head_change(&self, writes: Value) {
        unsafe { env::set_var("HOOK_STUB_HEAD_CHANGE", "1") };
        self.writes(writes);
        let message = self.maintain().expect("HEAD の変更で止まるはず");
        assert!(message.contains("HEAD"), "{message}");
        let state = self.state();
        assert_eq!(state["head_changed"], true, "{state}");
        unsafe {
            env::remove_var("HOOK_STUB_HEAD_CHANGE");
            env::remove_var("HOOK_STUB_WRITES");
        }
    }
    fn agents_text(&self) -> String {
        fs::read_to_string(self.root.join("AGENTS.md")).unwrap()
    }
    /// 引き継がずに記録だけを捨てたことの確認（作業ツリーの内容は `expected` のまま）。
    fn assert_output_left(&self, expected: &str) {
        let state = self.state();
        assert_eq!(state["phase"], "complete", "{state}");
        assert!(state["before"].get("AGENTS.md").is_none(), "{state}");
        assert!(state.get("carried").is_none(), "{state}");
        assert!(
            state["notes"].to_string().contains("戻していません"),
            "{state}"
        );
        assert_eq!(self.agents_text(), expected);
    }
}

#[test]
fn a_head_changed_record_is_carried_and_committed_by_the_next_maintenance() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    unsafe { env::set_var("HOOK_STUB_HEAD_CHANGE", "1") };
    f.writes(json!({agents_path(&f): "worker output"}));
    let first = f.hook("Stop").expect("HEAD の変更で止まるはず");
    assert!(first.contains("HEAD"), "{first}");
    let held = f.runs().pop().unwrap().run;
    unsafe {
        env::remove_var("HOOK_STUB_HEAD_CHANGE");
        env::remove_var("HOOK_STUB_WRITES");
    }
    f.push_change("two");
    let pushed = f.head();
    let note = f.hook("Stop").expect("引き継ぎの通知があるはず");
    assert!(
        note.contains("引き継") && note.contains("AGENTS.md"),
        "{note}"
    );
    let state = f.state();
    assert_eq!(state["phase"], "complete");
    assert_eq!(state["before"]["AGENTS.md"], json!(hash("instructions")));
    assert_eq!(state["carried"], json!(["AGENTS.md"]));
    assert!(f.head_files().contains(&"AGENTS.md".to_string()));
    assert_eq!(f.git(&["show", "HEAD:AGENTS.md"]), "worker output");
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    assert_eq!(f.git(&["rev-parse", "origin/main"]).trim(), f.head());
    let committed = f.runs().pop().unwrap().run;
    assert_eq!(committed.outcome, "committed");
    assert_eq!(committed.base_commit, held.base_commit);
    assert_eq!(committed.target_commit, pushed);
}

impl Fixture {
    /// worker の実行中にリモートだけが進む保守を 1 回走らせる（`edit` はリモートの新しい commit が書き換える
    /// ファイル、`diverge` は開始時の HEAD の子孫にならない commit にする）。作業ツリーの他の変更は呼び出し側で作る。
    fn maintain_with_remote_advance(&self, edit: Option<&str>, diverge: bool) {
        self.hook("UserPromptSubmit");
        self.push_change("one");
        self.maintain_after_setup(edit, diverge);
    }
    fn maintain_after_setup(&self, edit: Option<&str>, diverge: bool) {
        unsafe {
            env::set_var("HOOK_STUB_REMOTE_ADVANCE", "1");
            if let Some(file) = edit {
                env::set_var("HOOK_STUB_REMOTE_ADVANCE_FILE", file);
            }
            if diverge {
                env::set_var("HOOK_STUB_REMOTE_ADVANCE_DIVERGE", "1");
            }
        }
        self.writes(json!({agents_path(self): "worker output"}));
        self.hook("Stop");
        unsafe {
            for key in [
                "HOOK_STUB_REMOTE_ADVANCE",
                "HOOK_STUB_REMOTE_ADVANCE_FILE",
                "HOOK_STUB_REMOTE_ADVANCE_DIVERGE",
                "HOOK_STUB_WRITES",
            ] {
                env::remove_var(key);
            }
        }
    }
    /// 出力が記録どおり（利用者の編集なし）なので stash せず変更前へ戻して捨て、完了になる。stash は増えず、
    /// 作業ツリーにも index にも出力が残らず、ローカルの HEAD は動いていない。
    fn assert_output_discarded_for_remote(&self, head_before: &str) {
        let state = self.state();
        assert_eq!(state["phase"], "complete", "{state}");
        let message = state["discarded"].as_str().unwrap_or_default();
        assert!(
            message.contains("AGENTS.md") && message.contains("破棄"),
            "{state}"
        );
        assert!(!message.contains("stash に退避"), "{state}");
        assert!(
            state["commit"].is_null() || state["commit"] == "",
            "{state}"
        );
        assert_eq!(self.agents_text(), "instructions");
        assert_eq!(self.head(), head_before);
        assert_eq!(self.git(&["rev-parse", "origin/main"]).trim(), head_before);
        assert_eq!(self.git(&["diff", "--cached", "--name-only"]), "");
        assert_eq!(self.git(&["stash", "list"]), "");
    }
    /// 別のクローンから、リモートへ 1 commit を push する（bot の自動マージ相当）。追跡ブランチは進まない。
    fn bot_push(&self, file: &str) {
        let real = env::var("HOOK_REAL_GIT").unwrap();
        let bot = self.base.join("bot");
        let run = |dir: &std::path::Path, args: &[&str]| {
            let out = Command::new(&real)
                .current_dir(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        if !bot.exists() {
            run(
                &self.base,
                &["clone", "-b", "main", self.remote.to_str().unwrap(), "bot"],
            );
            run(&bot, &["config", "user.email", "bot@example.invalid"]);
            run(&bot, &["config", "user.name", "bot"]);
            run(&bot, &["config", "core.autocrlf", "false"]);
        }
        run(&bot, &["pull", "--ff-only"]);
        fs::write(bot.join(file), "bot edit\n").unwrap();
        run(&bot, &["add", file]);
        run(&bot, &["commit", "-m", "bot"]);
        run(&bot, &["push", "origin", "HEAD:main"]);
    }
}

#[test]
fn a_remote_that_changed_an_allowed_document_the_worker_left_alone_stashes_the_output() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    let head = f.head();
    f.maintain_after_setup(Some("README.md"), false);
    f.assert_output_discarded_for_remote(&head);
    assert_eq!(f.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_staged_record_is_stashed_without_leaving_anything_in_the_index() {
    let f = Fixture::new();
    f.stub_git();
    f.writes(json!({agents_path(&f): "changed"}));
    unsafe { env::set_var("HOOK_GIT_FAIL_COMMIT", "1") };
    assert!(f.maintain().unwrap().contains("commit"));
    assert_eq!(f.state()["phase"], "staged");
    unsafe {
        env::remove_var("HOOK_GIT_FAIL_COMMIT");
        env::remove_var("HOOK_STUB_WRITES");
    }
    let head = f.head();
    f.bot_push("AGENTS.md");
    let _ = f.maintain();
    f.assert_output_discarded_for_remote(&head);
    assert_eq!(f.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_staged_record_catches_up_with_its_own_index_record() {
    let f = Fixture::new();
    f.stub_git();
    f.writes(json!({agents_path(&f): "changed"}));
    unsafe { env::set_var("HOOK_GIT_FAIL_COMMIT", "1") };
    assert!(f.maintain().unwrap().contains("commit"));
    unsafe {
        env::remove_var("HOOK_GIT_FAIL_COMMIT");
        env::remove_var("HOOK_STUB_WRITES");
    }
    let mut state = f.state();
    let recorded = state["index"].clone();
    state["index"] = json!(f.git(&["write-tree"]));
    f.save(&mut state);
    f.install_hook(
        "post-merge",
        "blob=$(echo user | git hash-object -w --stdin)\ngit update-index --cacheinfo 100644,$blob,AGENTS.md",
    );
    f.bot_push("source.txt");
    let error = f.maintain().unwrap();
    assert!(error.contains("index が変更された"), "{error}");
    assert_eq!(f.git(&["show", ":AGENTS.md"]), "user\n");
    let state = f.state();
    assert_eq!(state["index"], recorded, "{state}");
    f.remove_hook("post-merge");
    f.git(&["add", "AGENTS.md"]);
    assert_eq!(f.maintain(), None);
    let state = f.state();
    assert_eq!(state["phase"], "complete", "{state}");
    assert_eq!(f.git(&["show", "HEAD:AGENTS.md"]), "changed");
    assert_eq!(f.git(&["show", "HEAD:source.txt"]), "bot edit\n");
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    assert_eq!(
        f.git(&["ls-remote", "origin", "refs/heads/main"])
            .split_whitespace()
            .next()
            .unwrap(),
        f.head()
    );
}

#[test]
fn a_remote_that_advanced_without_touching_the_output_is_caught_up_and_published() {
    let f = Fixture::new();
    f.maintain_with_remote_advance(None, false);
    let state = f.state();
    assert_eq!(state["phase"], "complete", "{state}");
    assert!(state["notes"].to_string().contains("進めてから"), "{state}");
    assert_eq!(f.git(&["show", "HEAD:AGENTS.md"]), "worker output");
    assert_eq!(
        f.git(&["log", "-2", "--format=%s"]).lines().nth(1),
        Some("remote advance")
    );
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    assert_eq!(
        f.git(&["ls-remote", "origin", "refs/heads/main"])
            .split_whitespace()
            .next()
            .unwrap(),
        f.head()
    );
}

#[test]
fn a_document_staged_by_the_user_while_catching_up_is_not_overwritten_by_add() {
    let f = Fixture::new();
    f.install_hook(
        "post-merge",
        "blob=$(echo user | git hash-object -w --stdin)\ngit update-index --cacheinfo 100644,$blob,AGENTS.md",
    );
    f.maintain_with_remote_advance(Some("source.txt"), false);
    let state = f.state();
    assert_eq!(state["phase"], "ready", "{state}");
    assert!(
        state["error"].to_string().contains("別処理で stage"),
        "{state}"
    );
    assert_eq!(f.git(&["show", ":AGENTS.md"]), "user\n");
    assert_eq!(f.agents_text(), "worker output");
}

#[test]
fn a_remote_that_changed_another_file_is_caught_up_and_published() {
    let f = Fixture::new();
    f.maintain_with_remote_advance(Some("source.txt"), false);
    let state = f.state();
    assert_eq!(state["phase"], "complete", "{state}");
    assert_eq!(f.git(&["show", "HEAD:AGENTS.md"]), "worker output");
    assert_eq!(f.git(&["show", "HEAD:source.txt"]), "remote edit\n");
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    assert_eq!(
        f.git(&["ls-remote", "origin", "refs/heads/main"])
            .split_whitespace()
            .next()
            .unwrap(),
        f.head()
    );
}

#[test]
fn a_remote_that_touched_the_output_path_stashes_the_output() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    let head = f.head();
    f.maintain_after_setup(Some("AGENTS.md"), false);
    f.assert_output_discarded_for_remote(&head);
    assert_eq!(f.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_remote_that_is_not_a_descendant_stashes_the_output() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    let head = f.head();
    f.maintain_after_setup(None, true);
    f.assert_output_discarded_for_remote(&head);
    assert_eq!(f.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_fast_forward_blocked_by_local_changes_stashes_only_the_output_and_keeps_the_branch() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    let head = f.head();
    fs::write(f.root.join("source.txt"), "local dirty").unwrap();
    f.maintain_after_setup(Some("source.txt"), false);
    f.assert_output_discarded_for_remote(&head);
    assert_eq!(
        fs::read_to_string(f.root.join("source.txt")).unwrap(),
        "local dirty"
    );
}

impl Fixture {
    /// push が失敗して push_pending（commit 済み）で止まった保守を作る。
    fn stop_with_a_failed_push(&self) -> String {
        self.hook("UserPromptSubmit");
        self.push_change("one");
        self.stub_git();
        self.writes(json!({agents_path(self): "changed"}));
        unsafe { env::set_var("HOOK_GIT_FAIL_PUSH", "1") };
        let first = self.hook("Stop").expect("push の失敗で止まるはず");
        assert!(first.contains("push"), "{first}");
        unsafe { env::remove_var("HOOK_STUB_WRITES") };
        assert_eq!(self.state()["phase"], "push_pending");
        self.head()
    }
}

#[test]
fn a_rejected_push_is_rebased_onto_the_remote_and_published() {
    let f = Fixture::new();
    let commit = f.stop_with_a_failed_push();
    f.bot_push("source.txt");
    unsafe { env::remove_var("HOOK_GIT_FAIL_PUSH") };
    let note = f.hook("Stop").expect("載せ直しの通知があるはず");
    assert!(note.contains("載せ直"), "{note}");
    let state = f.state();
    assert_eq!(state["phase"], "complete", "{state}");
    assert_ne!(f.head(), commit);
    assert_eq!(
        f.git(&["log", "-2", "--format=%s"]).lines().nth(1),
        Some("bot")
    );
    assert_eq!(f.git(&["show", "HEAD:AGENTS.md"]), "changed");
    assert_eq!(f.git(&["show", "HEAD:source.txt"]), "bot edit\n");
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    assert_eq!(
        f.git(&["ls-remote", "origin", "refs/heads/main"])
            .split_whitespace()
            .next()
            .unwrap(),
        f.head()
    );
    let started_from = state["moved_from"].as_str().unwrap().to_owned();
    assert_eq!(f.cursor().map(|c| c.1), Some(started_from.clone()));
    assert_eq!(f.hook("SessionStart"), None);
    assert_eq!(f.cursor().map(|c| c.1), Some(started_from));
}

#[test]
fn a_cursor_left_on_an_unpublished_commit_recovers_on_the_next_push() {
    let f = Fixture::new();
    let unpublished = f.stop_with_a_failed_push();
    f.bot_push("source.txt");
    unsafe { env::remove_var("HOOK_GIT_FAIL_PUSH") };
    let _ = f.hook("Stop");
    Connection::open(state_db_path())
        .unwrap()
        .execute("UPDATE poll_cursors SET pushed_commit=?1", [&unpublished])
        .unwrap();
    f.push_change("two");
    let message = f.hook("Stop");
    assert!(
        !message.as_deref().unwrap_or_default().contains("前回位置"),
        "{message:?}"
    );
    assert_eq!(f.cursor().map(|c| c.1), Some(f.head()));
}

#[test]
fn a_rebased_commit_whose_push_fails_again_is_resumed_by_the_next_poll() {
    let f = Fixture::new();
    f.stop_with_a_failed_push();
    f.bot_push("source.txt");
    let _ = f.hook("Stop");
    let state = f.state();
    assert_eq!(state["phase"], "push_pending", "{state}");
    assert!(
        !state["moved_from"].as_str().unwrap_or_default().is_empty(),
        "{state}"
    );
    let started_from = state["moved_from"].as_str().unwrap().to_owned();
    unsafe { env::remove_var("HOOK_GIT_FAIL_PUSH") };
    let _ = f.hook("Stop");
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(
        f.git(&["ls-remote", "origin", "refs/heads/main"])
            .split_whitespace()
            .next()
            .unwrap(),
        f.head()
    );
    assert_eq!(f.cursor().map(|c| c.1), Some(started_from));
}

#[test]
fn a_rebased_commit_published_by_the_user_keeps_the_cursor_at_the_start_push() {
    user_published_rebase_keeps_the_start_push(false);
}

#[test]
fn a_hook_between_the_publication_and_the_next_push_keeps_the_cursor_at_the_start_push() {
    user_published_rebase_keeps_the_start_push(true);
}

fn user_published_rebase_keeps_the_start_push(hook_between: bool) {
    let f = Fixture::new();
    f.stop_with_a_failed_push();
    f.bot_push("source.txt");
    let _ = f.hook("Stop");
    let state = f.state();
    assert_eq!(state["phase"], "push_pending", "{state}");
    let started_from = state["moved_from"].as_str().unwrap().to_owned();
    unsafe { env::remove_var("HOOK_GIT_FAIL_PUSH") };
    f.git(&["push", "origin", "HEAD:main"]);
    if hook_between {
        let _ = f.hook("SessionStart");
        let _ = f.hook("SessionStart");
    }
    f.push_change("two");
    let _ = f.hook("Stop");
    let runs = f.runs();
    let seen: Vec<_> = runs
        .iter()
        .map(|r| (&r.run.base_commit, &r.run.target_commit, &r.run.outcome))
        .collect();
    let last = runs.last().expect("保守の履歴があるはず");
    assert_eq!(last.run.base_commit, started_from, "{seen:?}");
    assert_eq!(last.run.target_commit, f.head(), "{seen:?}");
}

#[test]
fn a_push_after_a_rebased_commit_published_by_the_retry_starts_the_range_at_the_start_push() {
    retry_published_rebase_starts_the_range(false);
}

#[test]
fn a_hook_after_the_retry_keeps_the_range_at_the_start_push() {
    retry_published_rebase_starts_the_range(true);
}

fn retry_published_rebase_starts_the_range(hook_between: bool) {
    let f = Fixture::new();
    f.stop_with_a_failed_push();
    f.bot_push("source.txt");
    let _ = f.hook("Stop");
    let state = f.state();
    assert_eq!(state["phase"], "push_pending", "{state}");
    let started_from = state["moved_from"].as_str().unwrap().to_owned();
    unsafe { env::remove_var("HOOK_GIT_FAIL_PUSH") };
    let _ = f.hook("Stop");
    assert_eq!(f.state()["phase"], "complete");
    if hook_between {
        let _ = f.hook("SessionStart");
    }
    f.push_change("two");
    let _ = f.hook("Stop");
    let runs = f.runs();
    let seen: Vec<_> = runs
        .iter()
        .map(|r| (&r.run.base_commit, &r.run.target_commit, &r.run.outcome))
        .collect();
    let last = runs.last().expect("保守の履歴があるはず");
    assert_eq!(last.run.base_commit, started_from, "{seen:?}");
    assert_eq!(last.run.target_commit, f.head(), "{seen:?}");
}

#[test]
fn a_rejected_push_with_a_remote_change_to_a_document_keeps_the_commit_and_stops() {
    let f = Fixture::new();
    let commit = f.stop_with_a_failed_push();
    f.bot_push("README.md");
    unsafe { env::remove_var("HOOK_GIT_FAIL_PUSH") };
    let message = f.hook("Stop").expect("止まるはず");
    assert!(message.contains("公開せずに止め"), "{message}");
    assert_eq!(f.head(), commit);
    assert_eq!(f.state()["phase"], "push_pending");
}

#[test]
fn a_caught_up_record_that_stops_before_the_commit_is_resumed_by_the_next_poll() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    f.stub_git();
    f.bot_push("source.txt");
    f.writes(json!({agents_path(&f): "changed"}));
    unsafe { env::set_var("HOOK_GIT_FAIL_COMMIT", "1") };
    let first = f.hook("Stop").expect("commit の失敗で止まるはず");
    assert!(first.contains("commit"), "{first}");
    let state = f.state();
    assert!(
        !state["moved_from"].as_str().unwrap_or_default().is_empty(),
        "{state}"
    );
    assert_eq!(state["commit"].as_str().unwrap_or_default(), "", "{state}");
    let started_from = state["moved_from"].as_str().unwrap().to_owned();
    unsafe {
        env::remove_var("HOOK_GIT_FAIL_COMMIT");
        env::remove_var("HOOK_STUB_WRITES");
        env::set_var("HOOK_GIT_FAIL_PUSH", "1");
    }
    let second = f.hook("Stop").expect("push の失敗で止まるはず");
    assert!(second.contains("push"), "{second}");
    let state = f.state();
    assert_eq!(state["phase"], "push_pending", "{state}");
    assert!(
        !state["commit"].as_str().unwrap_or_default().is_empty(),
        "{state}"
    );
    unsafe { env::remove_var("HOOK_GIT_FAIL_PUSH") };
    let _ = f.hook("Stop");
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.git(&["show", "HEAD:AGENTS.md"]), "changed");
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    assert_eq!(
        f.git(&["ls-remote", "origin", "refs/heads/main"])
            .split_whitespace()
            .next()
            .unwrap(),
        f.head()
    );
    assert_eq!(f.cursor().map(|c| c.1), Some(started_from));
}

#[test]
fn an_output_with_a_hard_violation_is_not_carried() {
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Bypass,
        vec![Document::Changelog, Document::Agents],
    )));
    f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
    f.hook("UserPromptSubmit");
    f.push_change("head move");
    unsafe { env::set_var("HOOK_STUB_HEAD_CHANGE", "1") };
    let rewritten = KAC_CHANGELOG.replace("- 初版", "- 初版（書き換え）");
    f.writes(json!({f.changelog_path(): rewritten}));
    f.hook("Stop").expect("HEAD の変更で止まるはず");
    unsafe {
        env::remove_var("HOOK_STUB_HEAD_CHANGE");
        env::remove_var("HOOK_STUB_WRITES");
    }
    f.push_change("next push");
    f.hook("Stop").expect("記録を捨てた通知があるはず");
    let state = f.state();
    assert_eq!(state["phase"], "complete");
    assert!(state["before"].get("CHANGELOG.md").is_none(), "{state}");
    assert!(state.get("carried").is_none(), "{state}");
    assert_eq!(
        fs::read_to_string(f.root.join("CHANGELOG.md")).unwrap(),
        rewritten
    );
}

#[test]
fn a_hard_violation_in_a_carried_run_restores_every_path_or_none() {
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Bypass,
        vec![Document::Changelog, Document::Agents],
    )));
    f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
    f.hook("UserPromptSubmit");
    f.push_change("head move");
    unsafe { env::set_var("HOOK_STUB_HEAD_CHANGE", "1") };
    f.writes(json!({agents_path(&f): "carried section"}));
    f.hook("Stop").expect("HEAD の変更で止まるはず");
    unsafe {
        env::remove_var("HOOK_STUB_HEAD_CHANGE");
        env::remove_var("HOOK_STUB_WRITES");
    }
    f.push_change("next push");
    let rewritten = KAC_CHANGELOG.replace("- 初版", "- 初版（節を移した）");
    f.writes(json!({
        agents_path(&f): "section moved out",
        f.changelog_path(): rewritten,
    }));
    f.hook("Stop");
    let agents = fs::read_to_string(f.root.join("AGENTS.md")).unwrap();
    let changelog = fs::read_to_string(f.root.join("CHANGELOG.md")).unwrap();
    let restored = agents == "carried section" && changelog == KAC_CHANGELOG;
    let kept = agents == "section moved out" && changelog == rewritten;
    assert!(
        restored || kept,
        "agents={agents:?} changelog={changelog:?}"
    );
}

#[test]
fn a_new_commit_touching_the_output_path_prevents_the_carry() {
    let f = Fixture::new();
    f.stop_on_head_change(json!({agents_path(&f): "worker output"}));
    fs::write(f.root.join("AGENTS.md"), "user committed").unwrap();
    f.git(&["add", "AGENTS.md"]);
    f.git(&["commit", "-m", "user"]);
    f.git(&["push"]);
    fs::write(f.root.join("AGENTS.md"), "worker output").unwrap();
    assert_eq!(f.maintain(), None);
    f.assert_output_left("worker output");
}

#[test]
fn a_document_edited_after_the_worker_ended_is_not_carried() {
    let f = Fixture::new();
    f.stop_on_head_change(json!({agents_path(&f): "worker output"}));
    fs::write(f.root.join("AGENTS.md"), "edited later").unwrap();
    f.push_change("next push");
    assert_eq!(f.maintain(), None);
    f.assert_output_left("edited later");
}

#[test]
fn a_staged_output_is_not_carried() {
    let f = Fixture::new();
    f.stop_on_head_change(json!({agents_path(&f): "worker output"}));
    f.push_change("next push");
    f.git(&["add", "AGENTS.md"]);
    assert_eq!(f.maintain(), None);
    f.assert_output_left("worker output");
}

#[test]
fn a_record_head_that_is_not_an_ancestor_is_not_carried() {
    let f = Fixture::new();
    f.push_change("pre");
    f.stop_on_head_change(json!({agents_path(&f): "worker output"}));
    f.git(&["reset", "--soft", "HEAD~2"]);
    f.git(&["commit", "-m", "alt"]);
    assert_eq!(f.maintain(), None);
    f.assert_output_left("worker output");
}

#[test]
fn one_unqualified_path_prevents_carrying_every_changed_path() {
    let f = Fixture::new();
    f.stop_on_head_change(json!({
        agents_path(&f): "worker agents",
        f.root.join("DESIGN.md").to_str().unwrap(): "worker design",
    }));
    fs::write(f.root.join("DESIGN.md"), "edited later").unwrap();
    f.push_change("next push");
    assert_eq!(f.maintain(), None);
    f.assert_output_left("worker agents");
    let state = f.state();
    assert!(state["before"].get("DESIGN.md").is_none(), "{state}");
    assert_eq!(
        fs::read_to_string(f.root.join("DESIGN.md")).unwrap(),
        "edited later"
    );
}

#[test]
fn a_carried_path_is_kept_when_a_hard_violation_discards_the_output() {
    let mut config = kinds_config(|_| {});
    config.kinds.insert(
        "readme".into(),
        config::KindSettings {
            max_chars: Some(5),
            allow_split: Some(true),
            ..Default::default()
        },
    );
    let f = Fixture::with_config(Some(config.clone()));
    let mut state = f.checkpoint("ready");
    let bytes = [0xff_u8, 0xfe, 0xfd, 0xfc];
    fs::write(f.root.join("README.md"), bytes).unwrap();
    state["after"]["README.md"] = json!(document_hash(&f.root, "README.md").unwrap());
    state["carried"] = json!(["README.md"]);
    f.save(&mut state);
    let options = MaintenanceOptions {
        documents: vec![Document::Readme],
        kinds: scriptura::kinds::resolve_kinds(&config, &[Document::Readme]),
        ..options_with(Permission::Bypass)
    };
    assert_eq!(
        maintain_and_publish_with(
            &f.root,
            "",
            &[f.root.join("README.md")],
            Some("fixture"),
            std::slice::from_ref(&f.root),
            &options,
        ),
        None
    );
    assert_eq!(fs::read(f.root.join("README.md")).unwrap(), bytes);
    let state = f.state();
    assert_eq!(state["phase"], "complete");
    assert!(state["discarded"].as_str().unwrap().contains("README.md"));
}

#[test]
fn an_interrupted_record_with_carried_paths_restores_nothing() {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_running");
    f.half_written(&mut state, "README.md", "half written");
    state["carried"] = json!(["README.md"]);
    let recorded = state["after"].clone();
    discard_interrupted_outputs(&f.root, &mut state, &f.head());
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "half written"
    );
    assert_eq!(state["after"], recorded);
}

#[cfg(windows)]
#[test]
fn a_first_run_timeout_restores_a_carried_path_to_the_carried_content() {
    let f = Fixture::new();
    f.stop_on_head_change(json!({agents_path(&f): "carried output"}));
    f.push_change("next push");
    short_worker_deadline(10);
    unsafe { env::set_var("HOOK_STUB_SLEEP_AFTER_WRITE", "2:60") };
    f.writes(json!({agents_path(&f): "partial output"}));
    let message = f.maintain().expect("期限切れで止まるはず");
    assert!(message.contains("タイムアウト"), "{message}");
    assert_eq!(f.written_run(), "2", "書いたあとで期限切れになった");
    assert_eq!(f.agents_text(), "carried output");
    let state = f.state();
    assert_eq!(state["worker_timed_out"], true, "{state}");
    assert_eq!(state["before"]["AGENTS.md"], json!(hash("instructions")));
    assert_eq!(state["after"]["AGENTS.md"], json!(hash("carried output")));
    normal_worker_deadline();
}

#[test]
fn a_chain_of_head_changes_is_carried_again_with_the_first_before() {
    let f = Fixture::new();
    unsafe { env::set_var("HOOK_STUB_HEAD_CHANGE", "1") };
    f.writes(json!([
        {agents_path(&f): "out1"},
        {f.root.join("DESIGN.md").to_str().unwrap(): "out2"},
        {f.root.join("README.md").to_str().unwrap(): "out3"},
    ]));
    assert!(f.maintain().unwrap().contains("HEAD"));
    f.push_change("p2");
    assert!(f.maintain().unwrap().contains("HEAD"));
    let middle = f.state();
    assert_eq!(middle["carried"], json!(["AGENTS.md"]), "{middle}");
    assert_eq!(middle["head_changed"], true);
    unsafe { env::remove_var("HOOK_STUB_HEAD_CHANGE") };
    f.push_change("p3");
    assert_eq!(f.maintain(), None);
    let state = f.state();
    assert_eq!(state["phase"], "complete");
    assert_eq!(state["before"]["AGENTS.md"], json!(hash("instructions")));
    assert_eq!(state["before"]["DESIGN.md"], json!(hash("design")));
    let mut carried: Vec<String> = serde_json::from_value(state["carried"].clone()).unwrap();
    carried.sort();
    assert_eq!(carried, ["AGENTS.md", "DESIGN.md"]);
    let mut files = f.head_files();
    files.sort();
    assert_eq!(files, ["AGENTS.md", "DESIGN.md", "README.md"]);
    assert_eq!(f.git(&["show", "HEAD:AGENTS.md"]), "out1");
    assert_eq!(f.git(&["show", "HEAD:DESIGN.md"]), "out2");
    assert_eq!(f.git(&["show", "HEAD:README.md"]), "out3");
    assert_eq!(f.git(&["status", "--porcelain"]), "");
}

#[test]
fn no_fixup_runs_when_head_moved_even_if_a_limit_is_violated() {
    let f = readme_over_limit_fixture(Permission::Bypass);
    unsafe { env::set_var("HOOK_STUB_HEAD_CHANGE", "1") };
    f.writes(json!({f.readme_path(): format!("# 題\n## 概要\n{}", "r".repeat(60))}));
    let message = f.hook("Stop").expect("HEAD の変更で止まるはず");
    assert!(message.contains("HEAD"), "{message}");
    assert_eq!(f.worker_runs(), 1, "追い修正を起動しない");
    let state = f.state();
    assert_eq!(state["phase"], "ready");
    assert_eq!(state["head_changed"], true);
}

#[test]
fn a_postponed_run_writes_nothing_even_for_a_carriable_record() {
    let f = Fixture::new();
    f.stop_on_head_change(json!({agents_path(&f): "worker output"}));
    f.push_change("next push");
    let record = publication_paths(&f.root).0;
    let before_record = fs::read(&record).unwrap();
    let options = MaintenanceOptions {
        deadline: Some(std::time::Instant::now() + Duration::from_secs(PUBLISH_RESERVE_SECS + 60)),
        ..options_with(Permission::Bypass)
    };
    let message = maintain_and_publish_with(
        &f.root,
        "reason",
        &f.docs(),
        Some("fixture"),
        std::slice::from_ref(&f.root),
        &options,
    )
    .expect("見送りの通知があるはず");
    assert!(message.contains("worker の起動"), "{message}");
    assert_eq!(fs::read(&record).unwrap(), before_record);
    assert_eq!(f.worker_runs(), 1);
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["carried"], json!(["AGENTS.md"]));
    assert_eq!(f.git(&["show", "HEAD:AGENTS.md"]), "worker output");
}

#[test]
fn user_edit_during_a_restricted_violation_survives_the_next_maintenance_after_a_head_change() {
    let f = Fixture::new();
    f.writes(json!({f.root.join("extra.txt").to_str().unwrap(): "out of scope"}));
    let user = edit_agents_while_worker_waits(&f);
    let first = f.maintain_with(Permission::Restricted).unwrap();
    user.join().unwrap();
    assert!(first.contains("extra.txt"), "{first}");
    assert_eq!(f.state()["phase"], "worker_failed");
    assert_eq!(f.state()["concurrent_suspect"], true);
    assert_eq!(
        fs::read_to_string(f.root.join("AGENTS.md")).unwrap(),
        "USER UNCOMMITTED EDIT"
    );
    f.git(&["add", "extra.txt"]);
    f.git(&["commit", "-m", "user commit"]);
    f.git(&["push"]);
    f.writes(json!({}));
    assert_eq!(f.maintain_with(Permission::Restricted), None);
    assert_eq!(
        fs::read_to_string(f.root.join("AGENTS.md")).unwrap(),
        "USER UNCOMMITTED EDIT",
        "利用者の編集が戻された"
    );
    assert_eq!(f.state()["phase"], "complete");
}
#[test]
fn fetch_without_push_does_not_trigger_worker() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.git(&["fetch", "origin"]);
    assert_eq!(
        handle_hook(&json!({"hook_event_name":"Stop","cwd":f.root})).unwrap(),
        None
    );
    assert!(!f.base.join("prompt.json").exists());
}
struct Fixture {
    _guard: MutexGuard<'static, ()>,
    base: PathBuf,
    root: PathBuf,
    remote: PathBuf,
    old_path: std::ffi::OsString,
    /// 最後に手放す（テストの成否を問わず、作業フォルダーを消す）
    _scratch: Scratch,
}
impl Fixture {
    /// 作業フォルダー全体を監視する設定（push・bypass・3 文書）を置いた環境。
    fn new() -> Self {
        Self::with_config(Some(all_push_config()))
    }
    /// 利用者設定を `SCRIPTURA_CONFIG` の一時ファイルへ置く（None なら設定ファイル無し）。
    fn with_config(config: Option<Config>) -> Self {
        let guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let scratch = Scratch::create(
            &common::base_dir(),
            "maintenance-",
            &format!(
                "{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ),
        );
        let base = scratch.to_path_buf();
        let root = base.join("repo");
        let remote = base.join("remote.git");
        let bin = base.join("bin");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&bin).unwrap();
        let real = find_real_git();
        for name in [&exe("claude"), &exe("gh")] {
            fs::copy(env!("CARGO_BIN_EXE_hook-test-stub"), bin.join(name)).unwrap();
        }
        let old_path = env::var_os("PATH").unwrap_or_default();
        unsafe {
            let dirs = std::iter::once(bin.clone()).chain(env::split_paths(&old_path));
            env::set_var("PATH", env::join_paths(dirs).unwrap());
            for key in FIXTURE_ENV {
                env::remove_var(key);
            }
            env::set_var("SCRIPTURA_DB", base.join("state/state.sqlite3"));
            env::set_var("HOOK_STUB_PROMPT", base.join("prompt.json"));
            env::set_var("SCRIPTURA_CONFIG", base.join("config.toml"));
            env::set_var("HOOK_REAL_GIT", real);
        }
        let f = Self {
            _guard: guard,
            base,
            root,
            remote,
            old_path,
            _scratch: scratch,
        };
        common::isolate_git_config(&f.base);
        common::clone_fixture_repo(&f.root, &f.remote);
        if let Some(config) = config {
            f.set_config(&config);
        }
        f
    }
    fn config_path(&self) -> PathBuf {
        self.base.join("config.toml")
    }
    /// 設定を保存する。`watch.folders` が空なら、作業フォルダー全体（このテストの全リポジトリ）を監視する。
    fn set_config(&self, config: &Config) {
        let mut config = config.clone();
        if config.watch.folders.is_empty() {
            config.watch.folders = vec![self.base.to_string_lossy().into_owned()];
        }
        config::save_to(&self.config_path(), &config).unwrap();
    }
    /// 作業フォルダーの主リポジトリ（`root`）だけを監視する設定。`edit` で除外・ブランチを足す。
    fn watch_config(&self, edit: impl FnOnce(&mut Watch)) -> Config {
        let mut config = all_push_config();
        config.watch.folders = vec![self.root.to_string_lossy().into_owned()];
        edit(&mut config.watch);
        config
    }
    /// source.txt を変更して commit・push する（新しい push を 1 つ作る）。
    fn push_change(&self, body: &str) {
        fs::write(self.root.join("source.txt"), body).unwrap();
        self.git(&["add", "source.txt"]);
        self.git(&["commit", "-m", body]);
        self.git(&["push"]);
    }
    fn hook(&self, event: &str) -> Option<String> {
        let result = handle_hook(&json!({"hook_event_name":event,"cwd":self.root})).unwrap();
        if event == "UserPromptSubmit" {
            settle_after_monitor_start();
        }
        result
    }
    /// poll_cursors の (fingerprint, pushed_commit)。DB が無ければ None（作成しない）。
    fn cursor(&self) -> Option<(String, String)> {
        let path = state_db_path();
        if !path.exists() {
            return None;
        }
        let db = Connection::open(path).unwrap();
        db.query_row(
            "SELECT fingerprint,pushed_commit FROM poll_cursors",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok()
    }
    fn prompt_record(&self) -> Value {
        serde_json::from_slice(&fs::read(self.base.join("prompt.json")).unwrap()).unwrap()
    }
    fn git(&self, args: &[&str]) -> String {
        let r = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            r.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&r.stderr)
        );
        String::from_utf8(r.stdout).unwrap()
    }
    fn writes(&self, value: Value) {
        unsafe { env::set_var("HOOK_STUB_WRITES", value.to_string()) }
    }
    /// 指定した役割のスタブを `bin/` へ置く（役割はファイル名の file_stem で決まる）。
    /// `pipe-parent` / `detached-parent` / `null-parent` / `managed-host` は孫として
    /// `pipe-grandchild` を同じ場所から起動するので、呼び出し側で併せて指定する。
    fn stubs(&self, roles: &[&str]) {
        for role in roles {
            fs::copy(
                env!("CARGO_BIN_EXE_hook-test-stub"),
                self.base.join("bin").join(exe(role)),
            )
            .unwrap();
        }
    }
    fn stub_git(&self) {
        fs::copy(
            env!("CARGO_BIN_EXE_hook-test-stub"),
            self.base.join("bin").join(exe("git")),
        )
        .unwrap();
    }
    fn helper_environment(&self) {
        unsafe {
            env::set_var("HOOK_CHILD_PID", self.base.join("child.pid"));
            env::set_var("HOOK_CHILD_EXIT", self.base.join("child-exit"));
        }
    }
    fn finish_live_helper(&self) {
        let pid = fs::read_to_string(self.base.join("child.pid")).unwrap();
        let alive = process_alive(&pid);
        fs::write(self.base.join("child-exit"), "exit").unwrap();
        assert!(alive, "helper was killed");
        assert!(wait_process_exit(&pid, 5000), "fixture helper did not exit");
    }
    fn docs(&self) -> Vec<PathBuf> {
        ["AGENTS.md", "DESIGN.md", "README.md"]
            .map(|n| self.root.join(n))
            .to_vec()
    }
    fn state(&self) -> Value {
        serde_json::from_slice(&fs::read(publication_paths(&self.root).0).unwrap()).unwrap()
    }
    fn save(&self, state: &mut Value) {
        let p = publication_paths(&self.root).0;
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        save_publication(&p, state).unwrap();
    }
    fn maintain(&self) -> Option<String> {
        maintain_and_publish(
            &self.root,
            "fixture reason",
            &self.docs(),
            Some("fixture"),
            std::slice::from_ref(&self.root),
        )
    }
    fn checkpoint(&self, phase: &str) -> Value {
        let head = self.git(&["rev-parse", "HEAD"]).trim().to_owned();
        let mut before = serde_json::Map::new();
        for name in ["AGENTS.md", "DESIGN.md", "README.md"] {
            before.insert(name.into(), json!(document_hash(&self.root, name).unwrap()));
        }
        json!({"phase":phase,"head":head,"branch":"main","remote":"origin","ref":"refs/heads/main","destination":hash(self.git(&["remote","get-url","--push","origin"]).as_bytes()),"before":before,"after":before,"history":[]})
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if env::var_os("HOOK_CHILD_EXIT").is_some() {
            let _ = fs::write(self.base.join("child-exit"), "exit");
            let pid = fs::read_to_string(self.base.join("child.pid")).unwrap_or_default();
            if pid.trim().parse::<u32>().is_ok() {
                let _ = wait_process_exit(&pid, 5000);
            }
        }
        unsafe {
            env::set_var("PATH", &self.old_path);
            for key in FIXTURE_ENV {
                env::remove_var(key);
            }
        }
        eprintln!("cleanup fixture: {}", self.base.display());
    }
}
#[test]
fn github_url_forms_and_invalid_targets() {
    for u in [
        "git@github.com:Owner/Repo.git",
        "https://secret@github.com/Owner/Repo.git",
        "ssh://git@github.com/Owner/Repo",
    ] {
        assert_eq!(github_repository(u).unwrap(), Some("Owner/Repo".into()))
    }
    assert_eq!(github_repository("https://example.org/a/b").unwrap(), None);
    assert!(github_repository("https://github.com/a/b/c").is_err());
}
#[test]
fn python_normcase_and_publication_key() {
    let f = Fixture::new();
    #[cfg(windows)]
    {
        assert_eq!(normcase("D:/Dev/İΟΣ"), "d:\\dev\\İοσ");
        assert_eq!(
            hash(normcase("D:\\Dev\\skills")),
            "05629082bd22e81e1dcbdf1da39fdfca9c45b422d7afcb1c905b21e88fa81fea"
        );
    }
    assert!(
        publication_paths(&f.root)
            .0
            .file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with(".json")
    );
}
#[test]
fn worker_nochange_and_argument_contract() {
    let f = Fixture::new();
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["phase"], "complete");
    let p: Value = serde_json::from_slice(&fs::read(f.base.join("prompt.json")).unwrap()).unwrap();
    let args = p["args"].as_array().unwrap();
    for arg in [
        "-p",
        "claude-sonnet-5-6",
        "--effort",
        "medium",
        "--dangerously-skip-permissions",
        "--no-session-persistence",
    ] {
        assert!(args.iter().any(|a| a == arg));
    }
    assert!(!args.iter().any(|arg| {
        arg.as_str()
            .is_some_and(|arg| arg.contains("tool_output_token_limit"))
    }));
    assert_eq!(p["worker_env"], "1");
}
#[test]
fn worker_drops_inherited_desktop_session_env() {
    let f = Fixture::new();
    let keys = [
        "CLAUDECODE",
        "CLAUDE_CODE_SIMPLE",
        "CLAUDE_CODE_ENTRYPOINT",
        "ANTHROPIC_BASE_URL",
        "CLAUDE_CODE_OAUTH_TOKEN",
    ];
    unsafe {
        for k in keys {
            env::set_var(k, "1");
        }
    }
    let result = f.maintain();
    unsafe {
        for k in keys {
            env::remove_var(k);
        }
    }
    assert_eq!(result, None);
    let p: Value = serde_json::from_slice(&fs::read(f.base.join("prompt.json")).unwrap()).unwrap();
    assert_eq!(p["inherited_host_env"], json!([]));
    assert_eq!(p["oauth_token_kept"], true);
}
#[test]
fn worker_changes_only_owned_document_and_preserves_other_index() {
    let f = Fixture::new();
    fs::write(f.root.join("source.txt"), "user change").unwrap();
    f.git(&["add", "source.txt"]);
    f.writes(json!({f.root.join("AGENTS.md").to_str().unwrap():"updated instructions"}));
    assert_eq!(f.maintain(), None);
    assert_eq!(f.git(&["diff", "--cached", "--name-only"]), "source.txt\n");
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(
        f.git(&["show", "--format=", "--name-only", "HEAD"]),
        "AGENTS.md\n"
    );
}
#[test]
fn worker_failure_retry_and_user_edit_protection() {
    let f = Fixture::new();
    f.writes(json!({f.root.join("AGENTS.md").to_str().unwrap():"worker partial"}));
    unsafe { env::set_var("HOOK_STUB_EXIT", "7") };
    assert!(f.maintain().unwrap().contains("失敗"));
    assert_eq!(f.state()["phase"], "worker_failed");
    fs::write(f.root.join("AGENTS.md"), "user edit after failure").unwrap();
    assert!(f.maintain().unwrap().contains("ユーザー差分"));
    unsafe { env::remove_var("HOOK_STUB_EXIT") };
    assert_eq!(
        fs::read_to_string(f.root.join("AGENTS.md")).unwrap(),
        "user edit after failure"
    );
}
/// Claude Code は `-p` の失敗の理由（利用上限・未ログインなど）を stdout に出す。
#[test]
fn worker_failure_reason_printed_on_stdout_is_classified() {
    let f = Fixture::new();
    unsafe { env::set_var("HOOK_STUB_EXIT", "1") };
    for (text, category) in [
        ("You've hit your weekly limit · resets 3am", "usage limit"),
        ("Not logged in · Please run /login", "not logged in"),
        (
            "Failed to authenticate. API Error: 403 Attention Required!",
            "authentication",
        ),
        ("API Error: something new", "api error"),
        ("secret-looking free text", "詳細分類なし"),
    ] {
        unsafe { env::set_var("HOOK_STUB_STDOUT", text) };
        let message = f.maintain().unwrap();
        assert!(
            message.contains("終了コード 1 ") && message.contains(category),
            "{text}: {message}"
        );
        assert!(!message.contains("secret-looking"), "{message}");
    }
}
#[test]
fn unchanged_failed_worker_can_retry() {
    let f = Fixture::new();
    unsafe { env::set_var("HOOK_STUB_EXIT", "3") };
    assert!(f.maintain().is_some());
    unsafe { env::remove_var("HOOK_STUB_EXIT") };
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["phase"], "complete");
}
#[test]
fn dirty_documents_are_not_owned() {
    let f = Fixture::new();
    fs::write(f.root.join("AGENTS.md"), "existing user edit").unwrap();
    assert_eq!(f.maintain(), None);
    assert!(f.state()["before"].get("AGENTS.md").is_none());
    assert_eq!(
        fs::read_to_string(f.root.join("AGENTS.md")).unwrap(),
        "existing user edit"
    );
}
#[test]
fn hidden_index_flags_are_not_owned() {
    let f = Fixture::new();
    for flag in ["--assume-unchanged", "--skip-worktree"] {
        f.git(&["update-index", flag, "AGENTS.md"]);
        assert!(index_stage0(&f.root, "AGENTS.md").is_none());
        f.git(&[
            "update-index",
            "--no-assume-unchanged",
            "--no-skip-worktree",
            "AGENTS.md",
        ]);
    }
}
#[test]
fn ordinary_ignored_documents_are_owned_and_unignored() {
    let f = Fixture::new();
    f.git(&["rm", "--cached", "README.md"]);
    fs::write(f.root.join(".gitignore"), "README.md\n").unwrap();
    f.git(&["add", ".gitignore"]);
    f.git(&["commit", "-m", "ignored readme"]);
    f.git(&["push"]);
    f.writes(json!({f.root.join(".gitignore").to_str().unwrap():"README.md\n!/README.md\n"}));
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["ignored_before"], json!(["README.md"]));
    assert!(f.git(&["ls-files", "README.md"]).contains("README.md"));
}
#[test]
fn lock_prevents_second_worker() {
    let f = Fixture::new();
    let (_, lockpath) = publication_paths(&f.root);
    fs::create_dir_all(lockpath.parent().unwrap()).unwrap();
    let lock = Connection::open(lockpath).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(f.maintain().unwrap().contains("実行中"));
    assert!(!f.base.join("prompt.json").exists());
}
#[test]
fn unknown_or_changed_destination_blocks_old_phases() {
    let f = Fixture::new();
    for phase in [
        "worker_running",
        "interrupted_recovered",
        "ready",
        "worker_failed",
        "staged",
        "push_pending",
    ] {
        let mut state = f.checkpoint(phase);
        state["destination"] = json!("changed");
        if phase == "push_pending" {
            state["commit"] = state["head"].clone()
        }
        f.save(&mut state);
        assert!(f.maintain().unwrap().contains("送信先"), "{phase}");
    }
    assert!(!f.base.join("prompt.json").exists());
}
#[test]
fn python_ready_checkpoint_resumes_without_worker() {
    let f = Fixture::new();
    let mut state = f.checkpoint("ready");
    f.save(&mut state);
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["phase"], "complete");
    assert!(!f.base.join("prompt.json").exists());
}
#[test]
fn python_worker_running_and_legacy_missing_fields_recovers() {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_running");
    fs::write(f.root.join("README.md"), "half written").unwrap();
    state["after"]["README.md"] = json!(document_hash(&f.root, "README.md").unwrap());
    f.save(&mut state);
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "half written",
        "旧形式の記録は復旧するが、書きかけは触らない"
    );
}
#[test]
fn interrupted_ignored_checkpoints_are_fail_closed() {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_running");
    state["before"]["README.md"] = json!(hash("old"));
    state["after"]["README.md"] = json!(hash("old"));
    fs::write(f.root.join("README.md"), "changed").unwrap();
    f.git(&["rm", "--cached", "README.md"]);
    f.git(&["commit", "-m", "remove tracked readme"]);
    fs::write(f.root.join(".gitignore"), "README.md\n").unwrap();
    assert!(
        interrupted_ignored_error(&f.root, &state, &f.docs())
            .unwrap()
            .contains("ignored")
    );
    state["after"]["README.md"] = json!(document_hash(&f.root, "README.md").unwrap());
    assert_eq!(interrupted_ignored_error(&f.root, &state, &f.docs()), None);
}
/// `core.autocrlf=true` では、コミット済みで変更の無い文書も作業ツリーのバイト列は blob と違う
/// （CRLF、または LF との混在）。中断後に利用者が文書をコミットしていても復旧できる。
#[test]
fn interrupted_recovery_accepts_committed_documents_with_converted_line_endings() {
    for body in ["one\r\ntwo\r\n", "one\r\ntwo\n"] {
        let f = Fixture::new();
        f.git(&["config", "core.autocrlf", "true"]);
        let mut state = f.checkpoint("worker_running");
        state["ignored_before"] = json!([]);
        f.save(&mut state);
        fs::write(f.root.join("README.md"), body).unwrap();
        f.git(&["commit", "-m", "user edit", "--", "README.md"]);
        f.git(&["push"]);
        assert_eq!(f.git(&["status", "--porcelain", "--", "README.md"]), "");
        assert_eq!(
            interrupted_ignored_error(&f.root, &state, &f.docs()),
            None,
            "{body:?}"
        );
        assert_eq!(f.maintain(), None, "{body:?}");
        assert_eq!(f.state()["phase"], "complete");
        assert_eq!(fs::read_to_string(f.root.join("README.md")).unwrap(), body);
    }
}
#[test]
fn interrupted_legacy_disappearance_is_blocked() {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_running");
    f.git(&["rm", "README.md"]);
    assert!(
        interrupted_ignored_error(&f.root, &state, &f.docs())
            .unwrap()
            .contains("消失")
    );
    state["ignored_before"] = json!([]);
    assert_eq!(interrupted_ignored_error(&f.root, &state, &f.docs()), None);
}
impl Fixture {
    /// 中断した worker が `name` を書きかけにした記録（現在の内容を `after` に持つ）を作る。
    fn half_written(&self, state: &mut Value, name: &str, body: &str) {
        fs::write(self.root.join(name), body).unwrap();
        state["after"][name] = json!(document_hash(&self.root, name).unwrap());
        state["ignored_before"] = json!([]);
    }
}
#[test]
fn interrupted_outputs_are_untouched_for_legacy_records_without_ignored_before() {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_running");
    f.half_written(&mut state, "README.md", "half written");
    state.as_object_mut().unwrap().remove("ignored_before");
    let recorded = state["after"].clone();
    discard_interrupted_outputs(&f.root, &mut state, &f.head());
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "half written"
    );
    assert_eq!(state["after"], recorded);
}
#[test]
fn interrupted_outputs_are_untouched_when_an_unchanged_path_was_edited_by_the_user() {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_running");
    f.half_written(&mut state, "README.md", "half written");
    state["before"]["NOTES.md"] = Value::Null;
    f.half_written(&mut state, "NOTES.md", "new file");
    fs::write(f.root.join("DESIGN.md"), "user design edit").unwrap();
    let recorded = state["after"].clone();
    discard_interrupted_outputs(&f.root, &mut state, &f.head());
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "half written"
    );
    assert_eq!(
        fs::read_to_string(f.root.join("NOTES.md")).unwrap(),
        "new file"
    );
    assert_eq!(
        fs::read_to_string(f.root.join("DESIGN.md")).unwrap(),
        "user design edit"
    );
    assert_eq!(state["after"], recorded);
}
#[test]
fn interrupted_outputs_matching_the_record_are_restored_and_recorded() {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_running");
    f.half_written(&mut state, "README.md", "half written");
    state["before"]["NOTES.md"] = Value::Null;
    f.half_written(&mut state, "NOTES.md", "new file");
    discard_interrupted_outputs(&f.root, &mut state, &f.head());
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "readme"
    );
    assert!(!f.root.join("NOTES.md").exists());
    assert_eq!(state["after"], state["before"]);
}
#[test]
fn interrupted_outputs_differing_from_the_record_are_left_alone() {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_running");
    f.half_written(&mut state, "README.md", "half written");
    state["before"]["NOTES.md"] = Value::Null;
    f.half_written(&mut state, "NOTES.md", "new file");
    fs::write(f.root.join("README.md"), "user edit").unwrap();
    let recorded = state["after"].clone();
    discard_interrupted_outputs(&f.root, &mut state, &f.head());
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "user edit"
    );
    assert_eq!(
        fs::read_to_string(f.root.join("NOTES.md")).unwrap(),
        "new file",
        "1 つでも不一致なら、一致するものも触らない（部分的に戻すと本文が失われる）"
    );
    assert_eq!(state["after"], recorded);
}
#[test]
fn interrupted_outputs_are_untouched_when_a_changed_path_was_ignored_or_head_moved() {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_running");
    f.half_written(&mut state, "README.md", "half written");
    state["before"]["NOTES.md"] = Value::Null;
    f.half_written(&mut state, "NOTES.md", "new file");
    let recorded = state["after"].clone();
    state["ignored_before"] = json!(["NOTES.md"]);
    discard_interrupted_outputs(&f.root, &mut state, &f.head());
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "half written"
    );
    assert!(f.root.join("NOTES.md").exists());
    assert_eq!(state["after"], recorded);
    state["ignored_before"] = json!([]);
    discard_interrupted_outputs(&f.root, &mut state, "0000000");
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "half written"
    );
    assert!(f.root.join("NOTES.md").exists());
    assert_eq!(state["after"], recorded);
}
#[test]
fn interrupted_outputs_are_untouched_when_one_of_them_cannot_be_restored() {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_running");
    f.half_written(&mut state, "README.md", "half written");
    state["before"]["NOTES.md"] = Value::Null;
    f.half_written(&mut state, "NOTES.md", "moved text");
    state["before"]["README.md"] = json!("0".repeat(64));
    let recorded = state["after"].clone();
    discard_interrupted_outputs(&f.root, &mut state, &f.head());
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "half written"
    );
    assert_eq!(
        fs::read_to_string(f.root.join("NOTES.md")).unwrap(),
        "moved text"
    );
    assert_eq!(state["after"], recorded);
}
/// 既存の文書を戻せなかったら、移した先の新規の文書を消さない（git restore は index.lock があると失敗する）。
#[test]
fn interrupted_new_documents_stay_when_an_existing_one_fails_to_restore() {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_running");
    f.half_written(&mut state, "README.md", "half written");
    state["before"]["NOTES.md"] = Value::Null;
    f.half_written(&mut state, "NOTES.md", "moved text");
    let recorded = state["after"].clone();
    let lock = f.root.join(".git").join("index.lock");
    fs::write(&lock, "").unwrap();
    discard_interrupted_outputs(&f.root, &mut state, &f.head());
    fs::remove_file(&lock).unwrap();
    assert_eq!(
        fs::read_to_string(f.root.join("NOTES.md")).unwrap(),
        "moved text"
    );
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "half written"
    );
    assert_eq!(state["after"], recorded);
}
#[test]
fn interrupted_outputs_are_untouched_when_any_changed_path_is_staged() {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_running");
    f.half_written(&mut state, "README.md", "half written");
    f.half_written(&mut state, "DESIGN.md", "design half");
    f.git(&["add", "README.md"]);
    let recorded = state["after"].clone();
    discard_interrupted_outputs(&f.root, &mut state, &f.head());
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "half written"
    );
    assert_eq!(
        fs::read_to_string(f.root.join("DESIGN.md")).unwrap(),
        "design half",
        "staged なパスが 1 つでもあれば全部触らない"
    );
    assert_eq!(state["after"], recorded);
}
#[test]
fn interrupted_outputs_the_user_already_committed_keep_their_content() {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_running");
    f.half_written(&mut state, "README.md", "user committed");
    state["before"]["NOTES.md"] = Value::Null;
    f.half_written(&mut state, "NOTES.md", "new file");
    f.git(&["add", "README.md"]);
    f.git(&["commit", "-m", "user commit"]);
    discard_interrupted_outputs(&f.root, &mut state, &f.head());
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "user committed"
    );
    assert_eq!(f.git(&["status", "--porcelain", "--", "README.md"]), "");
    assert_eq!(
        fs::read_to_string(f.root.join("NOTES.md")).unwrap(),
        "new file",
        "未追跡のまま消えない"
    );
}
/// 製品の条件式（`worker_command_filter`）を、サンプルのコマンドラインに pwsh でかけて、一致した（1）か
/// しなかった（0）かを順に返す。Win32_Process は列挙しない。
#[cfg(windows)]
fn filter_samples(samples: &[String]) -> Vec<bool> {
    let script = format!(
        "foreach ($c in (ConvertFrom-Json $env:SCRIPTURA_TEST_SAMPLES)) {{ $o = [pscustomobject]@{{ CommandLine = $c }}; @($o | Where-Object {{ {} }}).Count }}",
        worker_command_filter()
    );
    let out = Command::new("pwsh")
        .args(["-NoProfile", "-Command", &script])
        .env("SCRIPTURA_TEST_SAMPLES", json!(samples).to_string())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.trim() == "1")
        .collect()
}
#[cfg(windows)]
#[test]
fn worker_command_filter_matches_workers_in_any_form_and_not_other_claude() {
    let mut matching: Vec<String> = [Permission::Bypass, Permission::Restricted]
        .into_iter()
        .map(|permission| {
            let worker = Worker {
                permission,
                ..Worker::default()
            };
            format!("claude.exe {}", worker_args(&worker, &[], &[]).join(" "))
        })
        .collect();
    matching.extend(
        [
            r#"claude.exe -p "--dangerously-skip-permissions" "--no-session-persistence""#,
            r#"cmd.exe /e:ON /v:OFF /d /c ""C:\x\claude.cmd" -p --safe-mode --no-session-persistence""#,
            "claude.exe --no-session-persistence --safe-mode -p",
            "claude.exe --safe-mode --model x --effort low --no-session-persistence",
        ]
        .map(String::from),
    );
    let rejected: Vec<String> = [
        r#"claude.exe -p --model sonnet --tools "" --strict-mcp-config --disable-slash-commands --no-session-persistence --setting-sources "" review"#,
        "claude.exe --dangerously-skip-permissions",
    ]
    .map(String::from)
    .to_vec();
    let all: Vec<String> = matching.iter().chain(&rejected).cloned().collect();
    let got = filter_samples(&all);
    assert_eq!(got.len(), all.len());
    for (i, sample) in all.iter().enumerate() {
        assert_eq!(got[i], i < matching.len(), "{sample}");
    }
}
#[test]
fn checkpoint_clean_proof_requires_raw_bytes_and_index() {
    let f = Fixture::new();
    let entry = index_stage0(&f.root, "README.md").unwrap();
    let digest = document_hash(&f.root, "README.md").unwrap();
    assert!(tracked_clean_bytes_proven(
        &f.root,
        "README.md",
        digest.as_deref(),
        &entry
    ));
    fs::write(f.root.join("README.md"), "different").unwrap();
    let digest = document_hash(&f.root, "README.md").unwrap();
    assert!(!tracked_clean_bytes_proven(
        &f.root,
        "README.md",
        digest.as_deref(),
        &entry
    ));
}
#[test]
fn nested_repository_observed_path_blocks_worker() {
    let f = Fixture::new();
    fs::create_dir(f.root.join("nested")).unwrap();
    f.git(&["init", "nested"]);
    assert!(
        agents_layout_error(&f.root, &[f.root.join("nested")])
            .unwrap()
            .contains("別リポジトリ")
    );
}
#[test]
fn external_pr_and_unknown_status_block_before_worker() {
    let f = Fixture::new();
    f.git(&[
        "remote",
        "set-url",
        "--push",
        "origin",
        "https://github.com/owner/repo.git",
    ]);
    unsafe {
        env::set_var("HOOK_STUB_GH_JSON",json!({"data":{"repository":{"nameWithOwner":"owner/repo","ref":{"associatedPullRequests":{"nodes":[{"isCrossRepository":true,"headRefName":"main","headRepository":{"nameWithOwner":"owner/repo"},"baseRepository":{"nameWithOwner":"other/repo"}}],"pageInfo":{"hasNextPage":false}}}}}}).to_string())
    };
    assert!(f.maintain().unwrap().contains("OPEN PR"));
    assert!(!f.base.join("prompt.json").exists());
    unsafe { env::set_var("HOOK_STUB_GH_JSON", "{}") };
    assert!(f.maintain().unwrap().contains("不明"));
}
#[test]
fn pr_pagination_and_other_heads_are_validated() {
    let f = Fixture::new();
    f.git(&[
        "remote",
        "set-url",
        "--push",
        "origin",
        "https://github.com/owner/repo.git",
    ]);
    unsafe {
        env::set_var("HOOK_STUB_GH_JSON",json!({"data":{"repository":{"nameWithOwner":"owner/repo","ref":{"associatedPullRequests":{"nodes":[{"isCrossRepository":true,"headRefName":"different","headRepository":{"nameWithOwner":"owner/repo"},"baseRepository":{"nameWithOwner":"other/repo"}}],"pageInfo":{"hasNextPage":false}}}}}}).to_string())
    };
    assert_eq!(
        external_pr_error(&f.root, "origin", "refs/heads/main"),
        None
    );
    unsafe {
        env::set_var("HOOK_STUB_GH_JSON",json!({"data":{"repository":{"nameWithOwner":"owner/repo","ref":{"associatedPullRequests":{"nodes":[],"pageInfo":{"hasNextPage":true,"endCursor":"same"}}}}}}).to_string())
    };
    assert!(
        external_pr_error(&f.root, "origin", "refs/heads/main")
            .unwrap()
            .contains("不明")
    );
}
#[test]
fn existing_python_db_schema_is_migrated() {
    let f = Fixture::new();
    let path = state_db_path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE poll_cursors(repo_root TEXT NOT NULL,upstream TEXT NOT NULL,destination TEXT NOT NULL,fingerprint TEXT NOT NULL,updated_at REAL NOT NULL,error TEXT,PRIMARY KEY(repo_root,upstream,destination));").unwrap();
    drop(db);
    let db = open_state_db().unwrap();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM pragma_table_info('poll_cursors') WHERE name='pushed_commit'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
    assert!(f.root.exists());
}
/// PostToolUse（git push 直後）と SessionStart（取りこぼしの回収）は、旧登録の Stop と同じく新しい push を処理し、
/// 同じ push を二重に処理しない（旧登録と新登録が重なっても、処理済み位置が重複を防ぐ）。
/// PostToolUse の payload は、Codex の形（追加のフィールドと `git -C . push`）にする。
#[test]
fn post_tool_use_session_start_and_stop_process_a_push_once() {
    for event in ["PostToolUse", "SessionStart", "Stop"] {
        let f = Fixture::new();
        assert_eq!(f.hook("UserPromptSubmit"), None);
        fs::write(f.root.join("source.txt"), "new change").unwrap();
        f.git(&["add", "source.txt"]);
        f.git(&["commit", "-m", "new pushed source"]);
        f.git(&["push"]);
        f.writes(json!({f.root.join("README.md").to_str().unwrap():"documented change"}));
        let payload = match event {
            "PostToolUse" => json!({
                "session_id":"s","transcript_path":"t","model":"gpt","permission_mode":"default",
                "hook_event_name":event,"cwd":f.root,"tool_name":"Bash","tool_use_id":"u",
                "tool_input":{"command":"git -C . push origin HEAD"},
                "tool_response":{"exit_code":0,"stdout":"ok"}
            }),
            "SessionStart" => json!({"hook_event_name":event,"cwd":f.root,"source":"startup"}),
            _ => json!({"hook_event_name":event,"cwd":f.root}),
        };
        assert_eq!(handle_hook(&payload).unwrap(), None, "{event}");
        assert_eq!(f.state()["phase"], "complete", "{event}");
        let count = f.git(&["rev-list", "--count", "HEAD"]);
        assert_eq!(count.trim(), "3", "{event}");
        assert_eq!(handle_hook(&payload).unwrap(), None);
        assert_eq!(f.hook("Stop"), None);
        assert_eq!(f.git(&["rev-list", "--count", "HEAD"]), count, "{event}");
    }
}
/// Claude Code・Codex の PostToolUse（失敗時の PostToolUseFailure を含む）の payload から、`push` の語を含みうる
/// コマンドだけを通す（`if` を持たない Codex でも状態 DB・ロックに触れる前に終わる）。判定できない形は処理側に倒す。
#[test]
fn post_tool_use_payload_filter_accepts_push_words_and_skips_other_commands() {
    use scriptura::maintenance::payload_may_push;
    let bash = |c: Value| json!({"hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":c}});
    for pushed in [
        "git push",
        "git push origin main",
        "git -C D:/repo push origin HEAD",
        "git -c core.x=y push",
        "FOO=1 git push",
        "npm test && git push",
        "cd repo; git push --force-with-lease",
        "bash -lc 'git push'",
        "\"C:\\Program Files\\Git\\cmd\\git.exe\" push",
        "/usr/bin/git push",
        "g push",
        "make push",
        "npm run push",
        "$GIT push origin",
        "git push && gh pr create",
    ] {
        assert!(payload_may_push(&bash(json!(pushed))), "{pushed}");
    }
    assert!(payload_may_push(&bash(json!(["bash", "-lc", "git push"]))));
    for other in [
        "git status",
        "git pull && cargo test",
        "pushd /tmp",
        "ls",
        "",
    ] {
        assert!(!payload_may_push(&bash(json!(other))), "{other}");
    }
    assert!(!payload_may_push(&bash(json!(["ls", "-la"]))));
    for tool in ["apply_patch", "Edit", "mcp__x__y"] {
        let p = json!({"tool_name":tool,"tool_input":{"command":"git push"}});
        assert!(!payload_may_push(&p), "{tool}");
    }
    assert!(payload_may_push(&json!({"tool_name":"Bash"})));
    assert!(payload_may_push(
        &json!({"tool_name":"Bash","tool_input":{"cmd":"x"}})
    ));
    assert!(payload_may_push(&json!({})));
}
/// PostToolUse・SessionStart（非同期）は、別の保守がロックを持っていても待って処理する。同期の旧登録（Stop）は待たずに見送る。
/// push 成功後に後段が失敗した（PostToolUseFailure）場合も、PostToolUse と同じに処理する。
#[test]
fn async_hooks_wait_for_the_poll_lock_and_stop_does_not() {
    let f = Fixture::new();
    assert_eq!(f.hook("UserPromptSubmit"), None);
    fs::write(f.root.join("source.txt"), "new change").unwrap();
    f.git(&["add", "source.txt"]);
    f.git(&["commit", "-m", "new pushed source"]);
    f.git(&["push"]);
    f.writes(json!({f.root.join("README.md").to_str().unwrap():"documented change"}));
    let lock_path = state_db_path().with_extension("poll-lock.sqlite3");
    let held = Connection::open(&lock_path).unwrap();
    held.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(
        handle_hook(&json!({"hook_event_name":"Stop","cwd":f.root})).unwrap(),
        None
    );
    assert_eq!(f.git(&["rev-list", "--count", "HEAD"]).trim(), "2");
    let released = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let releasing = released.clone();
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        releasing.store(true, std::sync::atomic::Ordering::SeqCst);
        held.execute_batch("COMMIT").unwrap();
    });
    let payload = json!({
        "hook_event_name":"PostToolUseFailure","cwd":f.root,
        "tool_name":"Bash","tool_input":{"command":"git push && gh pr create"}
    });
    assert_eq!(handle_hook(&payload).unwrap(), None);
    assert!(
        released.load(std::sync::atomic::Ordering::SeqCst),
        "ロックが解ける前に戻った"
    );
    release.join().unwrap();
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.git(&["rev-list", "--count", "HEAD"]).trim(), "3");
}
/// push を含まない PostToolUse と、知らないイベント名・cwd の無い payload・空の payload・再帰中の Stop は、
/// 状態に触れずに何もしない。
/// イベント名の綴りの違い（Codex など）は吸収し、既知の形はどちらでも動く。
#[test]
fn post_tool_use_without_push_and_unknown_payloads_touch_no_state() {
    let f = Fixture::new();
    for p in [
        json!({"hook_event_name":"PostToolUse","cwd":f.root,"tool_name":"Bash","tool_input":{"command":"git status"}}),
        json!({"hook_event_name":"PostToolUse","cwd":f.root,"tool_name":"apply_patch","tool_input":{"command":"*** Begin Patch git push"}}),
        json!({"hook_event_name":"post_tool_use","cwd":f.root,"tool_name":"Bash","tool_input":{"command":["bash","-lc","ls"]}}),
        json!({"hookEventName":"PostToolUse","cwd":f.root,"tool_input":{"command":"echo hi"}}),
        json!({"hook_event_name":"PreToolUse","cwd":f.root,"tool_name":"Bash","tool_input":{"command":"git push"}}),
        json!({"hook_event_name":"SessionEnd","cwd":f.root}),
        json!({"hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"git push"}}),
        json!({}),
        json!({"hook_event_name":"Other","cwd":f.root}),
        json!({"hook_event_name":"Stop","cwd":f.root,"stop_hook_active":true}),
    ] {
        assert_eq!(handle_hook(&p).unwrap(), None, "{p}");
    }
    assert!(!state_db_path().exists());
}
#[test]
fn malformed_payload_binary_is_fail_open_without_secrets() {
    let f = Fixture::new();
    let mut child = Command::new(env!("CARGO_BIN_EXE_scriptura"))
        .arg("hook")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"{broken").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let p: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(p["systemMessage"].as_str().unwrap().contains("内部エラー"));
    assert!(f.root.exists());
}
#[cfg(windows)]
#[test]
fn managed_job_closes_inherited_descendant_pipes() {
    let f = Fixture::new();
    f.stubs(&["pipe-parent", "pipe-grandchild"]);
    unsafe {
        env::set_var("HOOK_CHILD_PID", f.base.join("child.pid"));
    }
    let mut c = scriptura::process::command(
        f.base
            .join("bin")
            .join(exe("pipe-parent"))
            .to_str()
            .unwrap(),
    );
    c.current_dir(&f.root);
    let r = scriptura::process::capture(c, None, Duration::from_secs(5), true).unwrap();
    assert_eq!(r.code, Some(0));
    assert!(r.stderr.len() <= 8192);
}
#[cfg(windows)]
#[test]
fn managed_job_timeout_kills_descendants() {
    let f = Fixture::new();
    f.stubs(&["pipe-parent", "pipe-grandchild"]);
    unsafe {
        env::set_var("HOOK_CHILD_PID", f.base.join("child.pid"));
        env::set_var("HOOK_PARENT_SLEEP", "1");
    }
    let c = scriptura::process::command(
        f.base
            .join("bin")
            .join(exe("pipe-parent"))
            .to_str()
            .unwrap(),
    );
    let r = scriptura::process::capture(c, None, Duration::from_secs(5), true);
    assert_eq!(r.err().unwrap().kind(), std::io::ErrorKind::TimedOut);
    let pid = fs::read_to_string(f.base.join("child.pid")).expect("期限までに孫が起動した");
    assert!(wait_process_exit(&pid, 5000), "孫が残っている: {pid}");
}

#[test]
fn commit_failure_recovers_owned_index() {
    let f = Fixture::new();
    f.stub_git();
    f.writes(json!({f.root.join("AGENTS.md").to_str().unwrap():"changed"}));
    unsafe { env::set_var("HOOK_GIT_FAIL_COMMIT", "1") };
    assert!(f.maintain().unwrap().contains("commit"));
    assert_eq!(f.state()["phase"], "staged");
    let index = format!("ls:{}", f.git(&["ls-files", "-s", "--", "AGENTS.md"]));
    assert_eq!(f.state()["index"], index);
    unsafe { env::remove_var("HOOK_GIT_FAIL_COMMIT") };
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["phase"], "complete");
}
#[test]
fn push_failure_retains_commit_and_poll_retries_without_worker() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    fs::write(f.root.join("source.txt"), "new").unwrap();
    f.git(&["add", "source.txt"]);
    f.git(&["commit", "-m", "new"]);
    f.git(&["push"]);
    f.stub_git();
    f.writes(json!({f.root.join("AGENTS.md").to_str().unwrap():"changed"}));
    unsafe { env::set_var("HOOK_GIT_FAIL_PUSH", "1") };
    assert!(
        handle_hook(&json!({"hook_event_name":"Stop","cwd":f.root}))
            .unwrap()
            .unwrap()
            .contains("push")
    );
    let state = f.state();
    assert_eq!(state["phase"], "push_pending");
    let commit = f.git(&["rev-parse", "HEAD"]);
    unsafe {
        env::remove_var("HOOK_GIT_FAIL_PUSH");
        env::set_var("HOOK_STUB_EXIT", "9")
    };
    assert_eq!(
        handle_hook(&json!({"hook_event_name":"Stop","cwd":f.root})).unwrap(),
        None
    );
    assert_eq!(f.git(&["rev-parse", "HEAD"]), commit);
    assert_eq!(f.state()["phase"], "complete");
}
#[test]
fn changed_index_blocks_staged_recovery() {
    let f = Fixture::new();
    f.stub_git();
    f.writes(json!({f.root.join("AGENTS.md").to_str().unwrap():"changed"}));
    unsafe { env::set_var("HOOK_GIT_FAIL_COMMIT", "1") };
    assert!(f.maintain().is_some());
    f.git(&["update-index", "--chmod=+x", "AGENTS.md"]);
    unsafe { env::remove_var("HOOK_GIT_FAIL_COMMIT") };
    assert!(f.maintain().unwrap().contains("index"));
    assert_eq!(f.state()["phase"], "staged");
}
#[test]
fn another_file_staged_by_the_user_does_not_block_staged_recovery() {
    let f = Fixture::new();
    f.stub_git();
    f.writes(json!({f.root.join("AGENTS.md").to_str().unwrap():"changed"}));
    unsafe { env::set_var("HOOK_GIT_FAIL_COMMIT", "1") };
    assert!(f.maintain().is_some());
    fs::write(f.root.join("source.txt"), "other stage").unwrap();
    f.git(&["add", "source.txt"]);
    unsafe { env::remove_var("HOOK_GIT_FAIL_COMMIT") };
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.head_files(), vec!["AGENTS.md".to_string()]);
    assert_eq!(
        f.git(&["diff", "--cached", "--name-only"]).trim(),
        "source.txt"
    );
}
#[test]
fn bypass_stashes_a_document_edited_before_the_publication_check_in_the_same_run() {
    let f = Fixture::new();
    f.stub_git();
    f.writes(json!({
        f.root.join("source.txt").to_str().unwrap(): "changed beside the docs",
        f.root.join("AGENTS.md").to_str().unwrap(): "worker output"
    }));
    unsafe {
        env::set_var(
            "HOOK_GIT_WRITE_ON_LS_REMOTE",
            json!({f.root.join("AGENTS.md").to_str().unwrap(): "edited by the user"}).to_string(),
        )
    };
    let head = f.head();
    assert_eq!(f.maintain_with(Permission::Bypass), None);
    unsafe { env::remove_var("HOOK_GIT_WRITE_ON_LS_REMOTE") };
    let state = f.state();
    assert_eq!(state["phase"], "complete", "{state}");
    assert!(
        state["discarded"]
            .as_str()
            .unwrap_or_default()
            .contains("stash"),
        "{state}"
    );
    assert_eq!(f.head(), head);
    assert_eq!(f.agents_text(), "instructions");
    assert_eq!(f.git(&["stash", "list"]).lines().count(), 1);
    assert_eq!(
        fs::read_to_string(f.root.join("source.txt")).unwrap(),
        "changed beside the docs"
    );
}
#[test]
fn unpushed_head_and_worktree_changes_do_not_run_worker() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    fs::write(f.root.join("source.txt"), "new").unwrap();
    assert_eq!(
        handle_hook(&json!({"hook_event_name":"Stop","cwd":f.root})).unwrap(),
        None
    );
    f.git(&["add", "source.txt"]);
    f.git(&["commit", "-m", "unpushed"]);
    assert_eq!(
        handle_hook(&json!({"hook_event_name":"Stop","cwd":f.root})).unwrap(),
        None
    );
    assert!(!f.base.join("prompt.json").exists());
}
#[test]
fn stopped_prompt_does_not_consume_prior_turn_push() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    fs::write(f.root.join("source.txt"), "after turn").unwrap();
    f.git(&["add", "source.txt"]);
    f.git(&["commit", "-m", "after turn"]);
    f.git(&["push"]);
    f.hook("UserPromptSubmit");
    assert!(!f.base.join("prompt.json").exists());
    assert_eq!(
        handle_hook(&json!({"hook_event_name":"Stop","cwd":f.root})).unwrap(),
        None
    );
    assert!(f.base.join("prompt.json").exists());
}
#[test]
fn repeated_discards_do_not_grow_validation_dirs() {
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Bypass,
        vec![Document::Changelog],
    )));
    f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
    f.writes(json!({f.changelog_path(): KAC_CHANGELOG.replace("- 初版", "- 初版!")}));
    assert_eq!(f.maintain(), None);
    let count = |f: &Fixture| -> Vec<String> {
        f.state()["validation_dirs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect()
    };
    let first = count(&f);
    for _ in 0..4 {
        assert_eq!(f.maintain(), None);
        assert_eq!(f.state()["phase"], "complete");
        let dirs = count(&f);
        let mut unique = dirs.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), dirs.len(), "duplicates: {dirs:?}");
        assert_eq!(dirs, first);
    }
}
#[test]
fn completed_recovery_records_warnings_and_preserves_later_push() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    fs::write(f.root.join("source.txt"), "new").unwrap();
    f.git(&["add", "source.txt"]);
    f.git(&["commit", "-m", "new"]);
    f.git(&["push"]);
    f.writes(json!({f.root.join("README.md").to_str().unwrap():"maintained"}));
    handle_hook(&json!({"hook_event_name":"Stop","cwd":f.root})).unwrap();
    let complete = f.state();
    let commit = f.git(&["rev-parse", "HEAD"]);
    let db = open_state_db().unwrap();
    db.execute("DELETE FROM poll_cursors", []).unwrap();
    drop(db);
    fs::write(f.root.join("AGENTS.md"), "edited after send").unwrap();
    assert_eq!(
        handle_hook(&json!({"hook_event_name":"Stop","cwd":f.root})).unwrap(),
        None
    );
    assert!(
        f.state()["warning"]
            .as_str()
            .unwrap()
            .contains("送信後に対象文書が変更")
    );
    assert_eq!(f.git(&["rev-parse", "HEAD"]), commit);
    assert_eq!(f.state()["commit"], complete["commit"]);
}
#[test]
fn deleted_override_and_nested_design_do_not_request_replacement() {
    let f = Fixture::new();
    let scope = Scope::default();
    let reason = build_maintenance_reason(
        &f.root,
        &scope,
        &[
            f.root.join("AGENTS.override.md"),
            f.root.join("child/DESIGN.md"),
        ],
        "",
        "pushed",
    );
    assert!(!reason.contains("There is no valid AGENTS.md"));
    assert!(!reason.contains("There is no valid DESIGN.md"));
    assert!(reason.contains("keep it deleted without recreating it"));
}
#[cfg(windows)]
#[test]
fn windows_case_changed_cwd_keeps_validation() {
    let f = Fixture::new();
    fs::create_dir(f.root.join("child")).unwrap();
    fs::write(f.root.join("child/AGENTS.md"), "child instructions").unwrap();
    let cwd = f.root.join("child").to_string_lossy().to_lowercase();
    assert!(
        active_agents_files(&f.root, std::path::Path::new(&cwd))
            .iter()
            .any(|p| p.ends_with("child/AGENTS.md"))
    );
    assert_eq!(agents_layout_error(&f.root, &[PathBuf::from(&cwd)]), None);
}
#[test]
fn casefold_collisions_are_ambiguous_in_index() {
    let f = Fixture::new();
    f.git(&["config", "core.ignorecase", "false"]);
    let blob = f.git(&["hash-object", "-w", "AGENTS.md"]).trim().to_owned();
    f.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("100644,{blob},Straße/AGENTS.md"),
    ]);
    f.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("100644,{blob},STRASSE/AGENTS.md"),
    ]);
    assert_eq!(
        index_stage0(&f.root, "strasse/agents.md").unwrap().kind,
        "ambiguous"
    );
}
#[cfg(windows)]
#[test]
fn parent_death_closes_worker_job() {
    let f = Fixture::new();
    f.stubs(&["managed-host", "pipe-parent", "pipe-grandchild"]);
    unsafe {
        env::set_var("HOOK_CHILD_PID", f.base.join("child.pid"));
        env::set_var("HOOK_PARENT_SLEEP", "1")
    };
    let mut host = Command::new(f.base.join("bin").join(exe("managed-host")))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid_path = f.base.join("child.pid");
    for _ in 0..1000 {
        if fs::read_to_string(&pid_path).is_ok_and(|pid| !pid.is_empty()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let pid = fs::read_to_string(pid_path).unwrap();
    host.kill().unwrap();
    host.wait().unwrap();
    assert!(wait_process_exit(&pid, 5000));
}

#[test]
fn first_push_on_new_branch_after_monitor_start_is_processed() {
    let f = Fixture::new();
    f.set_config(&f.watch_config(|w| w.branches = vec!["main".into(), "topic".into()]));
    f.hook("UserPromptSubmit");
    open_state_db()
        .unwrap()
        .execute(
            "UPDATE poll_metadata SET value='0' WHERE name='started_at'",
            [],
        )
        .unwrap();
    f.git(&["switch", "-c", "topic"]);
    fs::write(f.root.join("source.txt"), "topic").unwrap();
    f.git(&["add", "source.txt"]);
    f.git(&["commit", "-m", "topic"]);
    f.git(&["push", "-u", "origin", "topic"]);
    assert_eq!(
        handle_hook(&json!({"hook_event_name":"Stop","cwd":f.root})).unwrap(),
        None
    );
    assert!(f.base.join("prompt.json").exists());
}
#[test]
fn scope_tracks_changed_child_override_and_root_readme_only() {
    let f = Fixture::new();
    let previous = f.git(&["rev-parse", "HEAD"]);
    fs::create_dir(f.root.join("child")).unwrap();
    for (name, body) in [
        ("AGENTS.override.md", "override"),
        ("DESIGN.md", "child design"),
        ("README.md", "child readme"),
        ("source.txt", "new"),
    ] {
        fs::write(f.root.join("child").join(name), body).unwrap();
    }
    f.git(&["add", "."]);
    f.git(&["commit", "-m", "child"]);
    let scope = maintenance_scope(&f.root, previous.trim(), "HEAD").unwrap();
    assert!(
        scope
            .agents
            .contains(&f.root.join("child/AGENTS.override.md"))
    );
    assert!(scope.design.contains(&f.root.join("child/DESIGN.md")));
    assert_eq!(scope.readme, vec![f.root.join("README.md")]);
}
#[test]
fn ignored_personal_override_is_never_owned() {
    let f = Fixture::new();
    fs::write(f.root.join(".gitignore"), "AGENTS.override.md\n").unwrap();
    f.git(&["add", ".gitignore"]);
    f.git(&["commit", "-m", "personal override"]);
    f.git(&["push"]);
    fs::write(f.root.join("AGENTS.override.md"), "personal").unwrap();
    f.writes(json!({f.readme_path(): "maintained"}));
    assert_eq!(f.maintain(), None);
    assert!(f.state()["before"].get("AGENTS.override.md").is_none());
    assert_eq!(
        fs::read(f.root.join("AGENTS.override.md")).unwrap(),
        b"personal"
    );
}
/// 大文字小文字を区別しない FS では、個人用 override が `Agents.override.md` のような名前でも
/// 既定の名前で見つかり、実在の名前で扱われる。その名前でも共有文書に入れず、worker の編集対象にしない。
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn ignored_personal_override_with_other_case_is_never_owned() {
    let f = Fixture::new();
    fs::write(f.root.join(".gitignore"), "Agents.override.md\n").unwrap();
    f.git(&["add", ".gitignore"]);
    f.git(&["commit", "-m", "personal override"]);
    f.git(&["push"]);
    fs::write(f.root.join("Agents.override.md"), "personal").unwrap();
    f.writes(json!({f.readme_path(): "maintained"}));
    assert_eq!(f.maintain(), None);
    let state = f.state();
    for key in ["Agents.override.md", "AGENTS.override.md"] {
        assert!(state["before"].get(key).is_none(), "{key}: {state}");
    }
    assert!(
        !state["ignored_before"]
            .as_array()
            .is_some_and(|v| v.iter().any(|p| p
                .as_str()
                .is_some_and(|p| p.eq_ignore_ascii_case("AGENTS.override.md")))),
        "{state}"
    );
    assert_eq!(
        fs::read(f.root.join("Agents.override.md")).unwrap(),
        b"personal"
    );
}
#[test]
fn committed_agents_symlink_is_fail_closed() {
    let f = Fixture::new();
    let mut child = Command::new("git")
        .arg("-C")
        .arg(&f.root)
        .args(["hash-object", "-w", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"README.md").unwrap();
    let blob = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    f.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("120000,{},linked/AGENTS.md", blob.trim()),
    ]);
    f.git(&["commit", "-m", "symlink tree"]);
    assert!(
        agents_tree_layout_error(&f.root, "HEAD")
            .unwrap()
            .contains("実体")
    );
}
#[test]
fn unchanged_turn_and_noop_push_do_not_continue() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    for _ in 0..2 {
        handle_hook(&json!({"hook_event_name":"Stop","cwd":f.root})).unwrap();
    }
    f.git(&["push"]);
    handle_hook(&json!({"hook_event_name":"Stop","cwd":f.root})).unwrap();
    assert!(!f.base.join("prompt.json").exists());
}
#[test]
fn all_push_urls_are_checked() {
    let f = Fixture::new();
    f.git(&[
        "remote",
        "set-url",
        "--add",
        "--push",
        "origin",
        f.remote.to_str().unwrap(),
    ]);
    f.git(&[
        "remote",
        "set-url",
        "--add",
        "--push",
        "origin",
        "https://github.com/owner/repo.git",
    ]);
    unsafe { env::set_var("HOOK_STUB_GH_EXIT", "1") };
    assert!(
        external_pr_error(&f.root, "origin", "refs/heads/main")
            .unwrap()
            .contains("不明")
    );
}
#[test]
fn sent_pending_recovery_warns_without_repush() {
    let f = Fixture::new();
    f.writes(json!({f.root.join("AGENTS.md").to_str().unwrap():"changed"}));
    assert_eq!(f.maintain(), None);
    let mut state = f.state();
    state["phase"] = json!("push_pending");
    state.as_object_mut().unwrap().remove("validation_dirs");
    f.save(&mut state);
    fs::write(f.root.join("AGENTS.md"), "edited after send").unwrap();
    let commit = f.git(&["rev-parse", "HEAD"]);
    f.stub_git();
    unsafe { env::set_var("HOOK_GIT_FAIL_PUSH", "1") };
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["phase"], "complete");
    assert!(
        f.state()["warning"]
            .as_str()
            .unwrap()
            .contains("送信後に対象文書が変更")
    );
    assert_eq!(f.git(&["rev-parse", "HEAD"]), commit);
}
#[test]
fn external_pr_created_during_worker_blocks_commit() {
    let f = Fixture::new();
    f.stub_git();
    f.git(&[
        "remote",
        "set-url",
        "--push",
        "origin",
        "https://github.com/owner/repo.git",
    ]);
    let response = f.base.join("gh-response.json");
    let empty = json!({"data":{"repository":{"nameWithOwner":"owner/repo","ref":{"associatedPullRequests":{"nodes":[],"pageInfo":{"hasNextPage":false}}}}}});
    fs::write(&response, empty.to_string()).unwrap();
    let blocked = json!({"data":{"repository":{"nameWithOwner":"owner/repo","ref":{"associatedPullRequests":{"nodes":[{"isCrossRepository":true,"headRefName":"main","headRepository":{"nameWithOwner":"owner/repo"},"baseRepository":{"nameWithOwner":"other/repo"}}],"pageInfo":{"hasNextPage":false}}}}}});
    unsafe {
        env::set_var("HOOK_STUB_GH_JSON_FILE", &response);
        env::set_var("HOOK_GIT_FAIL_PUSH", "1")
    };
    f.writes(json!({f.root.join("AGENTS.md").to_str().unwrap():"worker change",response.to_str().unwrap():blocked.to_string()}));
    let head = f.git(&["rev-parse", "HEAD"]);
    assert!(f.maintain().unwrap().contains("OPEN PR"));
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(f.state()["phase"], "ready");
}
#[test]
fn external_pr_created_before_push_retains_pending_commit() {
    let f = Fixture::new();
    f.stub_git();
    f.git(&[
        "remote",
        "set-url",
        "--push",
        "origin",
        "https://github.com/owner/repo.git",
    ]);
    unsafe {
        env::set_var("HOOK_GIT_FAIL_PUSH", "1");
        env::set_var("HOOK_STUB_GH_BLOCK_AFTER", "2")
    };
    f.writes(json!({f.root.join("AGENTS.md").to_str().unwrap():"worker change"}));
    let head = f.git(&["rev-parse", "HEAD"]);
    assert!(f.maintain().unwrap().contains("OPEN PR"));
    assert_ne!(f.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(f.state()["phase"], "push_pending");
}
#[test]
fn unmanaged_pipe_deadline_preserves_helper_after_parent_exit_or_timeout() {
    for parent_running in [false, true] {
        let f = Fixture::new();
        f.stubs(&["pipe-parent", "pipe-grandchild"]);
        f.helper_environment();
        if parent_running {
            unsafe { env::set_var("HOOK_PARENT_SLEEP", "1") }
        }
        let c = scriptura::process::command(
            f.base
                .join("bin")
                .join(exe("pipe-parent"))
                .to_str()
                .unwrap(),
        );
        let result = scriptura::process::capture(
            c,
            Some(vec![b'x'; 1000000]),
            Duration::from_millis(3000),
            false,
        );
        assert!(result.err().unwrap().to_string().contains("unconfirmed"));
        f.finish_live_helper();
    }
}
#[test]
fn unmanaged_success_does_not_kill_detached_helper() {
    let f = Fixture::new();
    f.stubs(&["detached-parent", "pipe-grandchild"]);
    let exit = f.base.join("child-exit");
    unsafe {
        env::set_var("HOOK_CHILD_PID", f.base.join("child.pid"));
        env::set_var("HOOK_CHILD_EXIT", &exit);
    }
    let c = scriptura::process::command(
        f.base
            .join("bin")
            .join(exe("detached-parent"))
            .to_str()
            .unwrap(),
    );
    let result = scriptura::process::capture(c, None, Duration::from_secs(5), false).unwrap();
    assert_eq!(result.code, Some(0));
    let pid = fs::read_to_string(f.base.join("child.pid")).unwrap();
    let alive = process_alive(&pid);
    fs::write(exit, "exit").unwrap();
    assert!(alive);
    assert!(wait_process_exit(&pid, 5000));
}

#[test]
fn no_config_and_no_state_does_nothing_and_creates_nothing() {
    let f = Fixture::with_config(None);
    assert_eq!(f.hook("UserPromptSubmit"), None);
    f.push_change("pushed by a brand new user");
    assert_eq!(f.hook("Stop"), None);
    assert!(!state_db_path().exists());
    assert!(!state_db_path().parent().unwrap().exists());
    assert!(!f.config_path().exists());
    assert!(!f.base.join("prompt.json").exists());
}
/// 状態 DB の user_version を直接書き換える（旧 DB は 0、新版が開いた DB は 1）。
fn set_state_db_version(version: i64) {
    let db = Connection::open(state_db_path()).unwrap();
    db.execute_batch(&format!("PRAGMA user_version={version}"))
        .unwrap();
}
#[test]
fn state_created_by_the_new_version_never_triggers_legacy_migration() {
    let f = Fixture::new();
    assert_eq!(f.hook("UserPromptSubmit"), None);
    assert!(f.cursor().is_some());
    let version: i64 = Connection::open(state_db_path())
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, STATE_SCHEMA_VERSION);
    fs::remove_file(f.config_path()).unwrap();
    f.push_change("push without config");
    f.writes(json!({f.root.join("README.md").to_str().unwrap():"must not be written"}));
    assert_eq!(f.hook("Stop"), None);
    assert!(!f.config_path().exists());
    assert!(!f.base.join("prompt.json").exists());
    drop(f);
    let g = Fixture::with_config(None);
    let init = PollOptions {
        initialize: true,
        ..PollOptions::default()
    };
    poll_repository_with(&g.root, init, None, &PollPlan::Silent).unwrap();
    assert!(g.cursor().is_some());
    g.push_change("push after initialization only");
    assert_eq!(g.hook("Stop"), None);
    assert!(!g.config_path().exists());
    assert!(!g.base.join("prompt.json").exists());
}
#[test]
fn legacy_state_without_config_no_longer_creates_a_config() {
    let f = Fixture::new();
    assert_eq!(f.hook("UserPromptSubmit"), None);
    set_state_db_version(0);
    fs::remove_file(f.config_path()).unwrap();
    f.push_change("new push");
    f.writes(json!({f.root.join("README.md").to_str().unwrap():"documented change"}));
    assert_eq!(f.hook("Stop"), None);
    assert!(!f.config_path().exists());
    assert!(!f.base.join("prompt.json").exists());
    assert_eq!(f.git(&["rev-list", "--count", "HEAD"]).trim(), "2");
    let db = Connection::open(state_db_path()).unwrap();
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 0);
}
impl Fixture {
    /// 止まった記録（error 付き）を置く。
    fn stuck(&self, phase: &str, edit: impl FnOnce(&mut Value)) {
        let mut state = self.checkpoint(phase);
        state["error"] = json!("stopped for the test");
        edit(&mut state);
        self.save(&mut state);
    }
    fn publication_bytes(&self) -> Vec<u8> {
        fs::read(publication_paths(&self.root).0).unwrap()
    }
    /// リポジトリの観測可能な状態（HEAD・作業ツリー・index・ref・remote の先端）。
    fn repo_snapshot(&self) -> Vec<String> {
        vec![
            self.git(&["rev-parse", "HEAD"]),
            self.git(&["status", "--porcelain"]),
            self.git(&["diff", "--cached"]),
            self.git(&["for-each-ref"]),
            self.git(&["ls-remote", "origin"]),
        ]
    }
}
#[test]
fn recover_preview_reports_record_without_writing() {
    let f = Fixture::new();
    f.stuck("committing", |s| s["unverified_commit"] = json!("abc123"));
    fs::write(f.root.join("README.md"), "edited by the worker").unwrap();
    let before = f.publication_bytes();
    let report = recover_publication(&f.root, false).unwrap();
    assert_eq!(report.phase, "committing");
    assert_eq!(report.error.as_deref(), Some("stopped for the test"));
    assert_eq!(
        report.commits,
        vec![("unverified_commit", "abc123".to_string())]
    );
    assert_eq!(report.changed_paths, vec!["README.md".to_string()]);
    assert!(report.index_paths.is_empty());
    assert!(!report.applied);
    assert_eq!(f.publication_bytes(), before);
}
#[test]
fn recover_apply_clears_record_without_touching_repo() {
    let f = Fixture::new();
    let head = f.git(&["rev-parse", "HEAD"]).trim().to_owned();
    f.stuck("push_pending", |s| {
        s["commit"] = json!(head);
        s["branch"] = json!("elsewhere");
    });
    let stopped = scriptura::t!("maint.destination_changed").to_string();
    assert_eq!(f.maintain().as_deref(), Some(stopped.as_str()));
    assert_eq!(f.maintain().as_deref(), Some(stopped.as_str()));
    f.stuck("push_pending", |s| {
        s["commit"] = json!(head);
        s["branch"] = json!("elsewhere");
    });
    let snapshot = f.repo_snapshot();
    let report = recover_publication(&f.root, true).unwrap();
    assert!(report.applied);
    assert_eq!(report.phase, "push_pending");
    assert_eq!(report.record_head.as_deref(), Some(head.as_str()));
    assert_eq!(report.current_head.as_deref(), Some(head.as_str()));
    let state = f.state();
    assert_eq!(state["phase"], "complete");
    assert_eq!(state["error"], Value::Null);
    assert_eq!(state["recovered"]["phase"], "push_pending");
    assert_eq!(state["recovered"]["error"], "stopped for the test");
    assert_eq!(state["recovered"]["commits"][0]["kind"], "commit");
    assert!(state.get("commit").is_none() && state.get("head").is_none());
    let history = state["history"].as_array().unwrap();
    assert_eq!(history.last().unwrap()["phase"], "complete");
    assert_eq!(f.repo_snapshot(), snapshot);
    assert_ne!(
        f.maintain().as_deref(),
        Some(stopped.as_str()),
        "the cleared record must not stop the next maintenance"
    );
}
#[test]
fn recover_refuses_while_locks_are_held() {
    let f = Fixture::new();
    f.stuck("committing", |_| {});
    let before = f.publication_bytes();
    let poll_path = state_db_path().with_extension("poll-lock.sqlite3");
    {
        fs::create_dir_all(poll_path.parent().unwrap()).unwrap();
        let held = Connection::open(&poll_path).unwrap();
        held.execute_batch("BEGIN IMMEDIATE").unwrap();
        let e = recover_publication(&f.root, true).unwrap_err();
        assert_eq!(e, scriptura::t!("maint.busy").to_string());
    }
    assert_eq!(f.publication_bytes(), before);
    {
        let held = Connection::open(publication_paths(&f.root).1).unwrap();
        held.execute_batch("BEGIN IMMEDIATE").unwrap();
        let e = recover_publication(&f.root, true).unwrap_err();
        assert_eq!(e, scriptura::t!("maint.repo_busy").to_string());
    }
    assert_eq!(f.publication_bytes(), before);
}
#[test]
fn recover_checks_worker_quiescence() {
    let f = Fixture::new();
    f.stuck("worker_running", |_| {});
    let before = f.publication_bytes();
    unsafe { env::set_var("SCRIPTURA_TEST_WORKER_QUIESCENCE", "running") };
    let e = recover_publication(&f.root, true).unwrap_err();
    assert_eq!(e, scriptura::t!("ops.recover_worker_running").to_string());
    assert_eq!(f.publication_bytes(), before);
    let preview = recover_publication(&f.root, false).unwrap();
    assert_eq!(preview.worker, Some(Quiescence::Running));
    assert_eq!(
        preview.refusal,
        Some(scriptura::t!("ops.recover_worker_running").to_string())
    );
    unsafe { env::set_var("SCRIPTURA_TEST_WORKER_QUIESCENCE", "unknown") };
    let preview = recover_publication(&f.root, false).unwrap();
    assert_eq!(preview.worker, Some(Quiescence::Unknown));
    assert_eq!(preview.refusal, None);
    assert_eq!(f.publication_bytes(), before);
    let applied = recover_publication(&f.root, true).unwrap();
    assert!(applied.applied);
    assert_eq!(f.state()["phase"], "complete");
    unsafe { env::remove_var("SCRIPTURA_TEST_WORKER_QUIESCENCE") };
}
#[test]
fn recover_without_record_writes_nothing() {
    let f = Fixture::new();
    let (record, lock) = publication_paths(&f.root);
    for apply in [false, true] {
        let report = recover_publication(&f.root, apply).unwrap();
        assert!(report.phase.is_empty() && !report.applied);
        assert!(!record.parent().unwrap().exists() && !lock.exists());
    }
    let mut finished = f.checkpoint("complete");
    finished["superseded"] = json!("push_pending");
    finished["superseded_commit"] = json!("abc123");
    f.save(&mut finished);
    let before = f.publication_bytes();
    for apply in [false, true] {
        let report = recover_publication(&f.root, apply).unwrap();
        assert!(report.phase.is_empty() && !report.applied);
        assert_eq!(f.publication_bytes(), before);
        assert!(!lock.exists());
    }
    fs::write(&record, "{}").unwrap();
    for apply in [false, true] {
        let report = recover_publication(&f.root, apply).unwrap();
        assert!(report.phase.is_empty() && !report.applied);
        assert_eq!(f.publication_bytes(), b"{}");
        assert!(!lock.exists());
    }
}
#[test]
fn recover_treats_a_record_without_phase_as_unknown() {
    let f = Fixture::new();
    let record = publication_paths(&f.root).0;
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, r#"{"error":"stopped for the test"}"#).unwrap();
    let before = f.publication_bytes();
    let preview = recover_publication(&f.root, false).unwrap();
    assert_eq!(preview.phase, "(none)");
    assert_eq!(preview.error.as_deref(), Some("stopped for the test"));
    assert!(preview.refusal.is_some() && !preview.applied);
    let e = recover_publication(&f.root, true).unwrap_err();
    let none = scriptura::t!("ops.recover_phase_none").to_string();
    assert!(e.contains(&none) && !e.contains("(none)"), "{e}");
    assert_eq!(
        preview.refusal,
        Some(scriptura::t!("ops.recover_unknown_phase", phase = none).to_string())
    );
    assert_eq!(f.publication_bytes(), before);
}
#[test]
fn recover_refuses_an_unknown_phase_and_a_non_object_record() {
    let f = Fixture::new();
    f.stuck("future_phase", |_| {});
    let before = f.publication_bytes();
    let preview = recover_publication(&f.root, false).unwrap();
    assert_eq!(preview.phase, "future_phase");
    assert!(
        preview
            .refusal
            .as_deref()
            .is_some_and(|r| r.contains("future_phase"))
    );
    let e = recover_publication(&f.root, true).unwrap_err();
    assert!(e.contains("future_phase"), "{e}");
    assert_eq!(f.publication_bytes(), before);
    fs::write(publication_paths(&f.root).0, "[1]").unwrap();
    assert!(recover_publication(&f.root, true).is_err());
    assert_eq!(f.publication_bytes(), b"[1]");
}
#[test]
fn unwatched_excluded_and_off_branch_repositories_are_ignored_silently() {
    for case in [
        "empty",
        "elsewhere",
        "excluded",
        "excluded-parent",
        "branch",
    ] {
        let f = Fixture::with_config(None);
        let base = f.base.to_string_lossy().into_owned();
        let mut config = all_push_config();
        match case {
            "empty" => {}
            "elsewhere" => {
                config.watch.folders =
                    vec![f.base.join("not-the-repo").to_string_lossy().into_owned()]
            }
            "excluded" => {
                config.watch.folders = vec![base];
                config.watch.exclude = vec![f.root.to_string_lossy().into_owned()];
            }
            "excluded-parent" => {
                config.watch.folders = vec![base.clone()];
                config.watch.exclude = vec![base];
            }
            _ => {
                config.watch.folders = vec![base];
                config.watch.branches = vec!["release".into()];
            }
        }
        config::save_to(&f.config_path(), &config).unwrap();
        assert_eq!(f.hook("UserPromptSubmit"), None, "{case}");
        f.push_change("ignored push");
        assert_eq!(f.hook("Stop"), None, "{case}");
        assert!(!state_db_path().exists(), "{case}");
        assert!(!f.base.join("prompt.json").exists(), "{case}");
    }
}
#[test]
fn watched_repositories_follow_the_default_and_configured_branches() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.git(&["checkout", "-b", "feature"]);
    f.git(&["push", "-u", "origin", "feature"]);
    f.push_change("feature push");
    assert_eq!(f.hook("Stop"), None);
    assert!(!f.base.join("prompt.json").exists());
    f.set_config(&f.watch_config(|w| w.branches = vec!["feature".into()]));
    f.hook("UserPromptSubmit");
    f.push_change("feature push again");
    assert_eq!(f.hook("Stop"), None);
    assert!(f.base.join("prompt.json").exists());
}
impl Fixture {
    /// 監視の初期化（hook）をしない、リモート付きのリポジトリを `base` の下に作る。
    fn plain_repo(&self, name: &str) -> PathBuf {
        let root = self.base.join(name);
        let remote = self.base.join(format!("remote-{name}.git"));
        common::clone_fixture_repo(&root, &remote);
        root
    }
}
#[test]
fn a_submodule_is_never_watched() {
    let f = Fixture::with_config(Some(all_push_config()));
    let origin = f.plain_repo("repo-sub");
    let remote = common::git(&origin, &["remote", "get-url", "origin"]);
    f.git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-b",
        "main",
        remote.trim(),
        "sub",
    ]);
    let sub = f.root.join("sub");
    common::git(&sub, &["config", "user.email", "test@example.invalid"]);
    common::git(&sub, &["config", "user.name", "Hook fixture"]);
    assert!(
        !common::git(&sub, &["rev-parse", "--show-superproject-working-tree"])
            .trim()
            .is_empty()
    );
    let hook = |event: &str| handle_hook(&json!({"hook_event_name":event,"cwd":sub})).unwrap();
    assert_eq!(hook("UserPromptSubmit"), None);
    settle_after_monitor_start();
    push_in(&sub, "submodule push");
    assert_eq!(hook("Stop"), None);
    assert!(!state_db_path().exists());
    assert!(!f.base.join("prompt.json").exists());
}
#[test]
fn expanding_the_watch_scope_skips_pushes_made_before_the_expansion() {
    let excluded =
        |f: &Fixture| f.watch_config(|w| w.exclude = vec![f.root.to_string_lossy().into_owned()]);
    let f = Fixture::new();
    f.set_config(&f.watch_config(|_| {}));
    f.hook("UserPromptSubmit");
    f.set_config(&excluded(&f));
    f.push_change("while excluded");
    assert_eq!(f.hook("Stop"), None);
    assert!(!f.base.join("prompt.json").exists());
    f.set_config(&f.watch_config(|_| {}));
    assert_eq!(f.hook("Stop"), None);
    assert!(
        f.base.join("prompt.json").exists(),
        "記録が無ければ過去の push が処理される"
    );
    drop(f);
    let f = Fixture::new();
    f.set_config(&f.watch_config(|_| {}));
    f.hook("UserPromptSubmit");
    let before = f.cursor().unwrap();
    f.set_config(&excluded(&f));
    f.push_change("while excluded");
    assert_eq!(f.hook("Stop"), None);
    f.set_config(&f.watch_config(|_| {}));
    settle_after_monitor_start();
    record_watch_expanded(&excluded(&f).watch, &f.watch_config(|_| {}).watch).unwrap();
    settle_after_monitor_start();
    assert_eq!(f.hook("Stop"), None);
    assert!(
        !f.base.join("prompt.json").exists(),
        "拡大前の push は処理しない"
    );
    let after = f.cursor().unwrap();
    assert_ne!(after, before, "カーソルは現在の位置へ進む");
    f.push_change("after expansion");
    assert_eq!(f.hook("Stop"), None);
    assert!(f.base.join("prompt.json").exists());
    assert_ne!(f.cursor().unwrap(), after);
}
#[test]
fn a_repository_first_seen_after_an_expansion_skips_its_earlier_pushes() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    let c = f.plain_repo("repo-c");
    push_in(&c, "before expansion");
    settle_after_monitor_start();
    record_watch_expanded(&Watch::default(), &folders_watch(&f.base)).unwrap();
    settle_after_monitor_start();
    let hook =
        |cwd: &std::path::Path| handle_hook(&json!({"hook_event_name":"Stop","cwd":cwd})).unwrap();
    assert_eq!(hook(&c), None);
    assert!(!f.base.join("prompt.json").exists());
    assert_eq!(
        common::git(&c, &["rev-list", "--count", "HEAD"]).trim(),
        "2"
    );
    push_in(&c, "after expansion");
    assert_eq!(hook(&c), None);
    assert!(f.base.join("prompt.json").exists());
}
#[test]
fn run_now_ignores_the_watch_expansion_time() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("before expansion");
    record_watch_expanded(&Watch::default(), &folders_watch(&f.base)).unwrap();
    settle_after_monitor_start();
    f.writes(json!({f.root.join("README.md").to_str().unwrap():"documented"}));
    let report = run_now_reported(&f.root, options_with(Permission::Bypass)).unwrap();
    assert_eq!(report.message, None);
    assert!(f.base.join("prompt.json").exists());
}
/// 指定したフォルダーだけを監視する範囲。
fn folders_watch(folder: &std::path::Path) -> Watch {
    Watch {
        folders: vec![folder.to_string_lossy().into_owned()],
        ..Watch::default()
    }
}
/// 範囲内の主リポジトリ A と、監視の外のリポジトリ B（`repo-b`）を用意する。A は初期化済み。
fn watched_a_and_unwatched_b(f: &Fixture) -> PathBuf {
    f.set_config(&f.watch_config(|_| {}));
    f.hook("UserPromptSubmit");
    f.plain_repo("repo-b")
}
fn hook_in(cwd: &std::path::Path) -> Option<String> {
    handle_hook(&json!({"hook_event_name":"Stop","cwd":cwd})).unwrap()
}
#[test]
fn an_in_scope_pending_push_survives_expanding_the_watch_to_another_folder() {
    let f = Fixture::new();
    let b = watched_a_and_unwatched_b(&f);
    let before = f.watch_config(|_| {}).watch;
    f.push_change("pending push in scope");
    push_in(&b, "push while unwatched");
    let after = f.watch_config(|w| w.folders.push(b.to_string_lossy().into_owned()));
    f.set_config(&after);
    settle_after_monitor_start();
    record_watch_expanded(&before, &after.watch).unwrap();
    settle_after_monitor_start();
    assert_eq!(hook_in(&b), None);
    assert!(
        !f.base.join("prompt.json").exists(),
        "拡大前の範囲外の push は処理しない"
    );
    assert_eq!(
        common::git(&b, &["rev-list", "--count", "HEAD"]).trim(),
        "2"
    );
    assert_eq!(hook_in(&f.root), None);
    assert!(
        f.base.join("prompt.json").exists(),
        "範囲内だった push は処理する"
    );
    fs::remove_file(f.base.join("prompt.json")).unwrap();
    push_in(&b, "push after expansion");
    assert_eq!(hook_in(&b), None);
    assert!(f.base.join("prompt.json").exists());
}
#[test]
fn a_hand_edited_expansion_is_recorded_by_the_next_hook() {
    let f = Fixture::new();
    let b = watched_a_and_unwatched_b(&f);
    f.push_change("pending push in scope");
    push_in(&b, "push while unwatched");
    settle_after_monitor_start();
    f.set_config(&f.watch_config(|w| w.folders.push(b.to_string_lossy().into_owned())));
    settle_after_monitor_start();
    assert_eq!(hook_in(&b), None);
    assert!(
        !f.base.join("prompt.json").exists(),
        "手で広げる前の範囲外の push は処理しない"
    );
    assert_eq!(
        common::git(&b, &["rev-list", "--count", "HEAD"]).trim(),
        "2"
    );
    assert_eq!(hook_in(&f.root), None);
    assert!(
        f.base.join("prompt.json").exists(),
        "範囲内だった push は処理する"
    );
    let db = Connection::open(state_db_path()).unwrap();
    let stored: String = db
        .query_row(
            "SELECT value FROM poll_metadata WHERE name='watch_expansions'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let list: Vec<Value> = serde_json::from_str(&stored).unwrap();
    assert_eq!(list.len(), 2);
    assert!(list[0]["before"]["folders"].is_null());
    assert_eq!(list[1]["before"]["folders"].as_array().unwrap().len(), 1);
}
#[test]
fn the_first_hand_written_scope_skips_pushes_made_before_the_config_was_written() {
    let f = Fixture::with_config(None);
    let init = PollOptions {
        initialize: true,
        ..PollOptions::default()
    };
    poll_repository_with(&f.root, init, None, &PollPlan::Silent).unwrap();
    settle_after_monitor_start();
    let b = f.plain_repo("repo-b");
    f.push_change("push before the config exists");
    push_in(&b, "push before the config exists");
    settle_after_monitor_start();
    f.set_config(&f.watch_config(|w| w.folders = vec![f.base.to_string_lossy().into_owned()]));
    settle_after_monitor_start();
    assert_eq!(hook_in(&f.root), None);
    assert_eq!(hook_in(&b), None);
    assert!(
        !f.base.join("prompt.json").exists(),
        "設定を書く前の push は処理しない"
    );
    assert_eq!(
        common::git(&b, &["rev-list", "--count", "HEAD"]).trim(),
        "2"
    );
    f.push_change("push after the config was written");
    assert_eq!(hook_in(&f.root), None);
    assert!(f.base.join("prompt.json").exists());
}
#[test]
fn a_push_made_after_a_hand_edit_but_before_the_hook_is_maintained() {
    let f = Fixture::new();
    let b = watched_a_and_unwatched_b(&f);
    settle_after_monitor_start();
    f.set_config(&f.watch_config(|w| w.folders.push(b.to_string_lossy().into_owned())));
    settle_after_monitor_start();
    push_in(&b, "push after the hand edit");
    assert_eq!(hook_in(&b), None);
    assert!(f.base.join("prompt.json").exists());
}
#[test]
fn a_push_right_after_an_expansion_in_the_same_second_is_maintained() {
    let f = Fixture::new();
    f.set_config(&f.watch_config(|_| {}));
    f.hook("UserPromptSubmit");
    settle_after_monitor_start();
    record_watch_expanded(&Watch::default(), &f.watch_config(|_| {}).watch).unwrap();
    f.push_change("push right after the expansion");
    assert_eq!(f.hook("Stop"), None);
    assert!(f.base.join("prompt.json").exists());
}
#[test]
fn an_expansion_recorded_without_its_earlier_range_skips_pushes_before_it() {
    let f = Fixture::new();
    f.set_config(&f.watch_config(|_| {}));
    f.hook("UserPromptSubmit");
    f.push_change("pending push");
    settle_after_monitor_start();
    let db = Connection::open(state_db_path()).unwrap();
    db.execute(
        "INSERT OR REPLACE INTO poll_metadata VALUES ('watch_expanded_at', ?1)",
        [scriptura::timing::now_secs().to_string()],
    )
    .unwrap();
    drop(db);
    settle_after_monitor_start();
    assert_eq!(f.hook("Stop"), None);
    assert!(!f.base.join("prompt.json").exists());
}
#[test]
fn expansion_records_are_capped_oldest_first() {
    let f = Fixture::new();
    for _ in 0..40 {
        record_watch_expanded(&Watch::default(), &folders_watch(&f.base)).unwrap();
    }
    let db = Connection::open(state_db_path()).unwrap();
    let stored: String = db
        .query_row(
            "SELECT value FROM poll_metadata WHERE name='watch_expansions'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let list: Vec<Value> = serde_json::from_str(&stored).unwrap();
    assert_eq!(list.len(), 32);
    let times: Vec<f64> = list.iter().map(|e| e["at"].as_f64().unwrap()).collect();
    assert!(times.windows(2).all(|w| w[0] <= w[1]));
}
/// 1 回の保守で、index の一覧（`git ls-files -v -s -z`）は文書の候補ごとではなく 1 回だけ取得する
/// （git の起動回数の削減。`GIT_TRACE2_EVENT` で起動を数える）。
#[test]
fn one_maintenance_lists_the_index_once_for_all_candidates() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("processed push");
    let trace = f.base.join("git-trace2.jsonl");
    fs::write(&trace, "").unwrap();
    unsafe { env::set_var("GIT_TRACE2_EVENT", &trace) };
    assert_eq!(f.hook("Stop"), None);
    unsafe { env::remove_var("GIT_TRACE2_EVENT") };
    assert!(f.base.join("prompt.json").exists(), "保守が走っている");
    let listings = fs::read_to_string(&trace)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|e| e["event"] == "start")
        .filter(|e| {
            let argv: Vec<&str> = e["argv"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            argv.windows(4).any(|w| w == ["ls-files", "-v", "-s", "-z"])
        })
        .count();
    assert_eq!(listings, 1, "index の一覧の取得は 1 回");
}
/// 旧形式（schema 3）の設定ファイルの本文。リポジトリの登録と、あれば自動登録の方針を持つ。
fn old_format_config(root: &std::path::Path, policy: Option<&str>) -> String {
    let root = root.to_string_lossy().replace('\\', "/");
    let enrollment = policy
        .map(|p| format!("[enrollment]\npolicy = \"{p}\"\n"))
        .unwrap_or_default();
    format!("schema = 3\n{enrollment}[[repository]]\nroot = \"{root}\"\n")
}

#[test]
fn hook_converts_an_old_format_config_once_and_notifies_once() {
    let f = Fixture::new();
    let old = old_format_config(&f.root, Some("all"));
    fs::write(f.config_path(), &old).unwrap();
    let message = f.hook("UserPromptSubmit").expect("変換の通知がある");
    assert!(
        message.contains("schema 4") && message.contains("1 件") && message.contains("[watch]"),
        "{message}"
    );
    let saved = fs::read_to_string(f.config_path()).unwrap();
    assert!(saved.contains("schema = 4"), "{saved}");
    assert!(
        !saved.contains("[[repository]]") && !saved.contains("[enrollment]"),
        "{saved}"
    );
    let history = state_db_path().parent().unwrap().join("config-history");
    let saved_old: Vec<_> = fs::read_dir(&history)
        .unwrap()
        .flatten()
        .map(|e| fs::read_to_string(e.path()).unwrap())
        .collect();
    assert_eq!(saved_old, vec![old]);
    assert_eq!(f.hook("UserPromptSubmit"), None);
    assert_eq!(fs::read_to_string(f.config_path()).unwrap(), saved);
    assert_eq!(fs::read_dir(&history).unwrap().count(), 1);
    f.push_change("push while nothing is watched");
    assert_eq!(f.hook("Stop"), None);
    assert!(!state_db_path().exists());
    assert!(!f.base.join("prompt.json").exists());
    assert_eq!(fs::read_to_string(f.config_path()).unwrap(), saved);
}

#[test]
fn hook_converts_an_old_format_config_without_registrations_silently() {
    let f = Fixture::new();
    fs::write(
        f.config_path(),
        "schema = 3\n[defaults]\ndocuments = [\"readme\"]\n",
    )
    .unwrap();
    assert_eq!(f.hook("UserPromptSubmit"), None);
    let saved = fs::read_to_string(f.config_path()).unwrap();
    assert!(
        saved.contains("schema = 4") && saved.contains("README.md"),
        "{saved}"
    );
}

#[test]
fn repository_local_files_never_enable_maintenance() {
    for elsewhere in [false, true] {
        let f = Fixture::with_config(None);
        let mut enabling = all_push_config();
        enabling.watch.folders = vec![f.base.to_string_lossy().into_owned()];
        let enabling = toml::to_string_pretty(&enabling).unwrap();
        if elsewhere {
            let mut user = all_push_config();
            user.watch.folders = vec![f.base.join("not-the-repo").to_string_lossy().into_owned()];
            config::save_to(&f.config_path(), &user).unwrap();
        }
        fs::create_dir_all(f.root.join(".scriptura")).unwrap();
        for name in [
            ".scriptura.toml",
            "scriptura.toml",
            ".scriptura/config.toml",
        ] {
            fs::write(f.root.join(name), &enabling).unwrap();
        }
        fs::write(
            f.root.join("AGENTS.md"),
            format!("```toml\n{enabling}\n```\n"),
        )
        .unwrap();
        f.git(&["add", "."]);
        f.git(&["commit", "-m", "repository-local enabling attempts"]);
        f.git(&["push"]);
        assert_eq!(f.hook("UserPromptSubmit"), None);
        f.push_change("push after local config");
        assert_eq!(f.hook("Stop"), None);
        assert!(!state_db_path().exists());
        assert!(!f.base.join("prompt.json").exists());
    }
}
#[test]
fn documents_setting_narrows_prompt_and_allowed_paths() {
    let mut config = all_push_config();
    config.defaults.documents = vec![Document::Readme];
    let f = Fixture::with_config(Some(config));
    f.hook("UserPromptSubmit");
    f.push_change("docs filter");
    f.writes(json!({f.root.join("README.md").to_str().unwrap():"readme only"}));
    assert_eq!(f.hook("Stop"), None);
    let prompt = f.prompt_record()["prompt"].as_str().unwrap().to_owned();
    assert!(prompt.contains("README.md"));
    assert!(
        !prompt.contains("AGENTS") && !prompt.contains("DESIGN"),
        "{prompt}"
    );
    let state = f.state();
    assert!(state["before"].get("README.md").is_some());
    assert!(state["before"].get("AGENTS.md").is_none());
    assert!(state["before"].get("DESIGN.md").is_none());
    assert_eq!(
        f.git(&["show", "--format=", "--name-only", "HEAD"]),
        "README.md\n"
    );
}
#[test]
fn documents_outside_the_setting_are_out_of_scope_for_the_worker() {
    let f = Fixture::new();
    let options = MaintenanceOptions {
        documents: vec![Document::Readme],
        ..options_with(Permission::Restricted)
    };
    f.writes(json!({f.root.join("AGENTS.md").to_str().unwrap():"not allowed"}));
    let head = f.git(&["rev-parse", "HEAD"]);
    let message = maintain_and_publish_with(
        &f.root,
        "fixture reason",
        &[f.root.join("README.md")],
        Some("fixture"),
        std::slice::from_ref(&f.root),
        &options,
    )
    .unwrap();
    assert!(message.contains("AGENTS.md"), "{message}");
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(f.state()["phase"], "worker_failed");
}
#[test]
fn newer_state_schema_is_left_untouched() {
    let f = Fixture::new();
    let path = state_db_path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    {
        let db = Connection::open(&path).unwrap();
        db.execute_batch("PRAGMA user_version=99").unwrap();
    }
    assert_eq!(f.hook("UserPromptSubmit"), None);
    f.push_change("newer schema");
    assert_eq!(f.hook("Stop"), None);
    let db = Connection::open(&path).unwrap();
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 99);
    let tables: i64 = db
        .query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tables, 0);
    assert!(!path.with_extension("poll-lock.sqlite3").exists());
    assert!(!f.base.join("prompt.json").exists());
}
#[test]
fn broken_config_does_nothing_with_a_single_message() {
    for text in [
        "not = [toml",
        "schema = 1\nunknown_key = true\n",
        "schema = 99\n",
    ] {
        let f = Fixture::with_config(None);
        fs::write(f.config_path(), text).unwrap();
        let message = f.hook("UserPromptSubmit").unwrap();
        assert!(message.contains("設定"), "{message}");
        assert!(!message.contains('\n'), "{message}");
        f.push_change("broken config");
        let message = f.hook("Stop").unwrap();
        assert!(message.contains("設定"), "{message}");
        assert!(!message.contains('\n'), "{message}");
        assert!(!state_db_path().exists());
        assert!(!f.base.join("prompt.json").exists());
        assert_eq!(fs::read_to_string(f.config_path()).unwrap(), text);
    }
}
#[test]
fn run_now_processes_the_current_state_even_when_already_recorded() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("recorded");
    assert_eq!(f.hook("Stop"), None);
    fs::write(f.base.join("prompt.json"), "").unwrap();
    f.writes(json!({f.root.join("DESIGN.md").to_str().unwrap():"forced"}));
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(fs::read_to_string(f.base.join("prompt.json")).unwrap(), "");
    assert_eq!(
        run_now(&f.root, MaintenanceOptions::default()).unwrap(),
        None
    );
    assert!(f.prompt_record()["prompt"].is_string());
}

fn section(args: &[Value], flag: &str) -> Vec<String> {
    let start = args.iter().position(|a| a == flag).unwrap() + 1;
    args[start..]
        .iter()
        .map(|a| a.as_str().unwrap().to_owned())
        .take_while(|a| !a.starts_with("--"))
        .collect()
}
fn pair(args: &[Value], flag: &str, value: &str) -> bool {
    args.windows(2).any(|w| w[0] == flag && w[1] == value)
}
#[test]
fn restricted_worker_argument_contract_and_settings() {
    let f = Fixture::new();
    let alt = f.base.join("alt");
    fs::create_dir_all(&alt).unwrap();
    fs::copy(
        env!("CARGO_BIN_EXE_hook-test-stub"),
        alt.join(exe("claude")),
    )
    .unwrap();
    fs::rename(
        f.base.join("bin").join(exe("claude")),
        f.base.join("bin").join(exe("claude-disabled")),
    )
    .unwrap();
    let extra = vec!["custom/**".to_string()];
    let options = MaintenanceOptions {
        documents: Document::ALL.to_vec(),
        exclude: config::effective_exclude(&[&extra]),
        worker: Worker {
            model: "model-x".into(),
            effort: "low".into(),
            timeout_secs: 300,
            permission: Permission::Restricted,
            claude_path: alt.join(exe("claude")).to_string_lossy().into_owned(),
        },
        kinds: Vec::new(),
        deadline: None,
        changelog_site: false,
    };
    let keys = [
        "CLAUDECODE",
        "CLAUDE_CODE_SIMPLE",
        "CLAUDE_CODE_ENTRYPOINT",
        "ANTHROPIC_BASE_URL",
        "CLAUDE_CODE_OAUTH_TOKEN",
    ];
    unsafe {
        for k in keys {
            env::set_var(k, "1");
        }
    }
    let result = maintain_and_publish_with(
        &f.root,
        "fixture reason",
        &f.docs(),
        Some("fixture"),
        std::slice::from_ref(&f.root),
        &options,
    );
    unsafe {
        for k in keys {
            env::remove_var(k);
        }
    }
    assert_eq!(result, None);
    let p = f.prompt_record();
    let args = p["args"].as_array().unwrap();
    assert!(!args.iter().any(|a| a == "--dangerously-skip-permissions"));
    for flag in [
        "-p",
        "--safe-mode",
        "--no-session-persistence",
        "--strict-mcp-config",
    ] {
        assert!(args.iter().any(|a| a == flag), "{flag}");
    }
    for (flag, value) in [
        ("--model", "model-x"),
        ("--effort", "low"),
        ("--permission-mode", "dontAsk"),
        ("--tools", "Read,Edit,Write,Glob,Grep,Bash"),
        ("--output-format", "text"),
    ] {
        assert!(pair(args, flag, value), "{flag} {value}");
    }
    let allowed = section(args, "--allowedTools");
    for rule in [
        "Read(./**)",
        "Edit(./AGENTS.md)",
        "Edit(./DESIGN.md)",
        "Edit(./README.md)",
        "Bash(git status *)",
        "Bash(git check-ignore *)",
        "Bash(git ls-files *)",
    ] {
        assert!(allowed.iter().any(|a| a == rule), "{rule}: {allowed:?}");
    }
    for bare in ["Read", "Glob", "Grep", "Edit", "Write", "Bash"] {
        assert!(!allowed.iter().any(|a| a == bare), "{bare}");
    }
    assert!(
        !allowed.iter().any(|a| a.contains("git diff")),
        "{allowed:?}"
    );
    let denied = section(args, "--disallowedTools");
    for rule in [
        "Read(.env*)",
        "Edit(.env*)",
        "Read(**/.env*)",
        "Read(*.pem)",
        "Read(**/secrets/**)",
        "Edit(**/secrets/**)",
        "Read(custom/**)",
    ] {
        assert!(denied.iter().any(|a| a == rule), "{rule}: {denied:?}");
    }
    assert_eq!(p["inherited_host_env"], json!([]));
    assert_eq!(p["oauth_token_kept"], true);
    assert_eq!(p["worker_env"], "1");
}
#[test]
fn worker_args_never_put_unsafe_paths_into_permission_rules() {
    let restricted = Worker {
        permission: Permission::Restricted,
        ..Worker::default()
    };
    let args = worker_args(
        &restricted,
        &["a*b/AGENTS.md".into(), "ok/README.md".into()],
        &[],
    );
    assert!(args.iter().any(|a| a == "Edit(./ok/README.md)"));
    assert!(!args.iter().any(|a| a.contains("a*b")));
}
#[test]
fn worker_timeout_comes_from_settings() {
    let f = Fixture::new();
    unsafe { env::set_var("HOOK_STUB_SLEEP", "30") };
    let options = MaintenanceOptions {
        worker: Worker {
            timeout_secs: 1,
            permission: Permission::Restricted,
            ..Worker::default()
        },
        ..MaintenanceOptions::default()
    };
    let started = std::time::Instant::now();
    let message = run_maintenance_worker_with(&f.root, "prompt", &[], &options).unwrap();
    assert!(
        message.contains("1 秒") && message.contains("タイムアウト"),
        "{message}"
    );
    assert!(started.elapsed() < Duration::from_secs(20));
}
fn options_with(permission: Permission) -> MaintenanceOptions {
    MaintenanceOptions {
        worker: Worker {
            permission,
            ..Worker::default()
        },
        ..MaintenanceOptions::default()
    }
}
impl Fixture {
    fn maintain_with(&self, permission: Permission) -> Option<String> {
        maintain_and_publish_with(
            &self.root,
            "fixture reason",
            &self.docs(),
            Some("fixture"),
            std::slice::from_ref(&self.root),
            &options_with(permission),
        )
    }
    /// HEAD コミットが変更したファイルの一覧。
    fn head_files(&self) -> Vec<String> {
        self.git(&["show", "--name-only", "--format=", "HEAD"])
            .lines()
            .map(str::to_owned)
            .collect()
    }
}
#[test]
fn out_of_scope_change_fails_without_commit_when_restricted() {
    for case in ["tracked", "untracked", "nested"] {
        let f = Fixture::new();
        let (target, shown) = match case {
            "tracked" => ("source.txt", "source.txt"),
            "untracked" => ("extra.txt", "extra.txt"),
            _ => ("deep/er/new.txt", "deep/er/new.txt"),
        };
        f.writes(json!({
            f.root.join(target).to_str().unwrap(): "tampered",
            f.root.join("AGENTS.md").to_str().unwrap(): "legitimate doc edit"
        }));
        let head = f.git(&["rev-parse", "HEAD"]);
        let remote = f.git(&["rev-parse", "origin/main"]);
        let message = f.maintain_with(Permission::Restricted).unwrap();
        assert!(message.contains(shown), "{case}: {message}");
        assert!(message.contains("許可文書以外"), "{message}");
        assert_eq!(f.git(&["rev-parse", "HEAD"]), head, "{case}");
        assert_eq!(f.git(&["rev-parse", "origin/main"]), remote, "{case}");
        assert_eq!(f.state()["phase"], "worker_failed", "{case}");
    }
}
#[test]
fn ignored_files_changed_during_worker_are_not_violations_in_push_mode() {
    let f = Fixture::new();
    fs::write(
        f.root.join(".gitignore"),
        "cache/
",
    )
    .unwrap();
    f.git(&["add", ".gitignore"]);
    f.git(&["commit", "-m", "ignore cache"]);
    f.git(&["push"]);
    f.writes(json!({
        f.root.join("cache/x.bin").to_str().unwrap(): "concurrent build output",
        f.root.join("AGENTS.md").to_str().unwrap(): "legitimate doc edit"
    }));
    assert_eq!(f.maintain_with(Permission::Restricted), None);
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.head_files(), vec!["AGENTS.md".to_string()]);
}
#[test]
fn bypass_publishes_only_the_documents_and_leaves_concurrent_changes_alone() {
    for target in ["source.txt", "extra.txt"] {
        let f = Fixture::new();
        f.writes(json!({
            f.root.join(target).to_str().unwrap(): "changed beside the docs",
            f.root.join("AGENTS.md").to_str().unwrap(): "legitimate doc edit"
        }));
        assert_eq!(f.maintain_with(Permission::Bypass), None, "{target}");
        let state = f.state();
        assert_eq!(state["phase"], "complete", "{target}");
        assert!(state["error"].is_null(), "{target}");
        assert!(state["discarded"].is_null(), "{target}");
        assert_eq!(state["concurrent"], json!([target]), "{target}");
        assert!(
            state["notes"].to_string().contains(target),
            "{target}: {state}"
        );
        assert_eq!(f.head_files(), vec!["AGENTS.md".to_string()], "{target}");
        assert_eq!(
            f.git(&["rev-parse", "origin/main"]),
            f.git(&["rev-parse", "HEAD"]),
            "{target}"
        );
        assert_eq!(f.git(&["diff", "--cached", "--name-only"]), "", "{target}");
        assert!(f.git(&["stash", "list"]).is_empty(), "{target}");
        assert!(
            f.git(&["status", "--porcelain"]).contains(target),
            "{target}"
        );
        assert_eq!(
            fs::read_to_string(f.root.join(target)).unwrap(),
            "changed beside the docs",
            "{target}"
        );
    }
}
#[test]
fn bypass_publication_keeps_files_the_user_staged_out_of_the_commit_and_staged() {
    let f = Fixture::new();
    fs::write(f.root.join("source.txt"), "staged by the user").unwrap();
    fs::write(
        f.root.join("staged-only.txt"),
        "new file staged by the user",
    )
    .unwrap();
    f.git(&["add", "source.txt", "staged-only.txt"]);
    f.writes(json!({
        f.root.join("source.txt").to_str().unwrap(): "changed again beside the docs",
        f.root.join("AGENTS.md").to_str().unwrap(): "legitimate doc edit"
    }));
    assert_eq!(f.maintain_with(Permission::Bypass), None);
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.head_files(), vec!["AGENTS.md".to_string()]);
    assert_eq!(
        f.git(&["rev-parse", "origin/main"]),
        f.git(&["rev-parse", "HEAD"])
    );
    let mut staged: Vec<_> = f
        .git(&["diff", "--cached", "--name-only"])
        .lines()
        .map(str::to_owned)
        .collect();
    staged.sort();
    assert_eq!(staged, vec!["source.txt", "staged-only.txt"]);
    assert_eq!(f.git(&["show", ":source.txt"]), "staged by the user");
    assert_eq!(
        f.git(&["show", ":staged-only.txt"]),
        "new file staged by the user"
    );
    assert_eq!(
        fs::read_to_string(f.root.join("source.txt")).unwrap(),
        "changed again beside the docs"
    );
}
#[test]
fn bypass_stashes_the_output_when_a_concurrent_edit_of_the_same_document_is_suspected() {
    let f = Fixture::new();
    f.stub_git();
    f.writes(json!({
        f.root.join("source.txt").to_str().unwrap(): "changed beside the docs",
        f.root.join("AGENTS.md").to_str().unwrap(): "worker output"
    }));
    unsafe { env::set_var("HOOK_GIT_FAIL_COMMIT", "1") };
    assert!(
        f.maintain_with(Permission::Bypass)
            .unwrap()
            .contains("commit")
    );
    unsafe {
        env::remove_var("HOOK_GIT_FAIL_COMMIT");
        env::remove_var("HOOK_STUB_WRITES");
    }
    assert_eq!(f.state()["phase"], "staged");
    let head = f.head();
    fs::write(
        f.root.join("AGENTS.md"),
        "worker output plus the user's edit",
    )
    .unwrap();
    assert_eq!(f.maintain_with(Permission::Bypass), None);
    let state = f.state();
    assert_eq!(state["phase"], "complete", "{state}");
    let message = state["discarded"].as_str().unwrap_or_default();
    assert!(
        message.contains("stash") && message.contains("AGENTS.md"),
        "{state}"
    );
    assert!(!message.contains("source.txt"), "{state}");
    assert!(
        state["notes"].to_string().contains("保守の記録と内容が違"),
        "{state}"
    );
    assert_eq!(f.head(), head);
    assert_eq!(f.git(&["rev-parse", "origin/main"]).trim(), head);
    assert_eq!(f.agents_text(), "instructions");
    assert_eq!(f.git(&["diff", "--cached", "--name-only"]), "");
    assert_eq!(f.git(&["stash", "list"]).lines().count(), 1);
    assert_eq!(
        f.git(&["stash", "show", "--name-only", "stash@{0}"]).trim(),
        "AGENTS.md"
    );
    assert_eq!(
        f.git(&["show", "stash@{0}:AGENTS.md"]),
        "worker output plus the user's edit"
    );
    assert_eq!(
        fs::read_to_string(f.root.join("source.txt")).unwrap(),
        "changed beside the docs"
    );
}
#[test]
fn bypass_ignored_files_changed_during_worker_are_still_committed() {
    let f = Fixture::new();
    fs::write(f.root.join(".gitignore"), "cache/\n").unwrap();
    f.git(&["add", ".gitignore"]);
    f.git(&["commit", "-m", "ignore cache"]);
    f.git(&["push"]);
    f.writes(json!({
        f.root.join("cache/x.bin").to_str().unwrap(): "concurrent build output",
        f.root.join("AGENTS.md").to_str().unwrap(): "legitimate doc edit"
    }));
    assert_eq!(f.maintain_with(Permission::Bypass), None);
    assert_eq!(f.state()["phase"], "complete");
    assert!(f.state()["concurrent_held"].is_null());
    assert_eq!(f.head_files(), vec!["AGENTS.md".to_string()]);
}
#[test]
fn concurrent_other_file_edit_is_left_while_the_changelog_output_is_committed() {
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Bypass,
        vec![Document::Changelog],
    )));
    f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
    f.hook("UserPromptSubmit");
    f.push_change("concurrent");
    let edited = KAC_CHANGELOG.replace("- 新機能 A", "- 新機能 A\n- 同時の変更");
    f.writes(json!({
        f.changelog_path(): edited.clone(),
        f.root.join("README.ja.md").to_str().unwrap(): "同時の変更"
    }));
    let _ = f.hook("Stop");
    assert_eq!(f.state()["phase"], "complete", "{}", f.state());
    assert_eq!(f.head_files(), vec!["CHANGELOG.md".to_string()]);
    assert_eq!(
        f.git(&["rev-parse", "origin/main"]),
        f.git(&["rev-parse", "HEAD"])
    );
    assert_eq!(f.git(&["show", "HEAD:CHANGELOG.md"]), edited);
    assert_eq!(
        fs::read_to_string(f.root.join("README.ja.md")).unwrap(),
        "同時の変更"
    );
    assert!(f.git(&["status", "--porcelain"]).contains("README.ja.md"));
    assert_eq!(f.runs().pop().unwrap().run.outcome, "committed");
    assert!(!f.kind_runs().is_empty(), "{:?}", f.kind_run_ids());
}
#[test]
fn a_concurrent_file_left_alone_is_not_reverted_by_the_next_maintenance() {
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Bypass,
        vec![Document::Changelog, Document::Agents],
    )));
    f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
    f.hook("UserPromptSubmit");
    f.push_change("concurrent");
    let edited = KAC_CHANGELOG.replace("- 新機能 A", "- 新機能 A\n- 同時の変更");
    f.writes(json!({
        f.changelog_path(): edited,
        f.root.join("README.ja.md").to_str().unwrap(): "同時の変更"
    }));
    let _ = f.hook("Stop");
    assert_eq!(f.state()["phase"], "complete");
    f.push_change("next push");
    f.writes(json!({f.root.join("AGENTS.md").to_str().unwrap(): "保守した指示"}));
    assert_eq!(f.hook("Stop"), None);
    let state = f.state();
    assert_eq!(state["phase"], "complete");
    assert!(state["before"].get("AGENTS.md").is_some(), "{state}");
    assert_eq!(
        fs::read_to_string(f.root.join("README.ja.md")).unwrap(),
        "同時の変更",
        "残したファイルが戻された"
    );
    assert_eq!(f.head_files(), vec!["AGENTS.md".to_string()]);
    assert_eq!(f.runs().pop().unwrap().run.outcome, "committed");
}
#[test]
fn concurrent_change_during_a_fixup_run_does_not_stop_the_fixup_or_the_commit() {
    let f = readme_over_limit_fixture(Permission::Bypass);
    let first = format!("# 題\n## 概要\n{}", "r".repeat(60));
    let second = "# 題\n## 概要\nok";
    f.writes(json!([
        {f.readme_path(): first},
        {f.readme_path(): second, f.root.join("extra.txt").to_str().unwrap(): "concurrent"},
    ]));
    let _ = f.hook("Stop");
    assert_eq!(f.worker_runs(), 2);
    let state = f.state();
    assert_eq!(state["phase"], "complete", "{state}");
    assert_eq!(state["fixups"], 1);
    assert_eq!(state["concurrent"], json!(["extra.txt"]), "{state}");
    assert_eq!(f.head_files(), vec!["README.md".to_string()]);
    assert_eq!(f.git(&["show", "HEAD:README.md"]), second);
    assert_eq!(
        fs::read_to_string(f.root.join("extra.txt")).unwrap(),
        "concurrent"
    );
}
#[test]
fn out_of_scope_change_blocks_retry_until_reverted() {
    let f = Fixture::new();
    f.writes(json!({f.root.join("source.txt").to_str().unwrap():"tampered"}));
    assert!(
        f.maintain_with(Permission::Restricted)
            .unwrap()
            .contains("許可文書以外")
    );
    fs::write(f.base.join("prompt.json"), "").unwrap();
    assert!(
        f.maintain_with(Permission::Restricted)
            .unwrap()
            .contains("前回")
    );
    assert_eq!(fs::read_to_string(f.base.join("prompt.json")).unwrap(), "");
    fs::write(f.root.join("source.txt"), "initial").unwrap();
    f.writes(json!({}));
    assert_eq!(f.maintain_with(Permission::Restricted), None);
    assert_eq!(f.state()["phase"], "complete");
    assert!(f.base.join("prompt.json").metadata().unwrap().len() > 0);
}

/// README とカスタム種類 `architecture`（`docs/ARCHITECTURE.md`）を対象にした push モードの設定。
fn kinds_config(edit: impl FnOnce(&mut Config)) -> Config {
    let mut config = all_push_config();
    config.kinds.insert(
        "architecture".into(),
        config::KindSettings {
            paths: vec!["docs/ARCHITECTURE.md".into()],
            guidance: Some("システム構成を書く".into()),
            ..Default::default()
        },
    );
    config.defaults.documents = vec![Document::Readme, Document::Custom("architecture".into())];
    edit(&mut config);
    config
}
fn arch(config: &mut Config) -> &mut config::KindSettings {
    config.kinds.get_mut("architecture").unwrap()
}
impl Fixture {
    /// ファイルを置いて commit・push する（作業ツリーを clean に保つ）。
    fn commit_push_file(&self, rel: &str, body: &str) {
        self.commit_file(rel, body);
        self.git(&["push"]);
    }
    /// ファイルを置いて commit する（push は後続の commit とまとめて行う）。
    fn commit_file(&self, rel: &str, body: &str) {
        let path = self.root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, body).unwrap();
        self.git(&["add", rel]);
        self.git(&["commit", "-m", &format!("add {rel}")]);
    }
    fn arch_path(&self) -> String {
        self.root
            .join("docs/ARCHITECTURE.md")
            .to_str()
            .unwrap()
            .to_owned()
    }
    fn prompt_text(&self) -> String {
        self.prompt_record()["prompt"].as_str().unwrap().to_owned()
    }
    /// 保存済みの worker 引数の `--allowedTools` 区間。
    fn allowed_rules(&self) -> Vec<String> {
        let record = self.prompt_record();
        section(record["args"].as_array().unwrap(), "--allowedTools")
    }
}

#[test]
fn custom_kind_paths_reach_restricted_worker_args_and_prompt() {
    let config = kinds_config(|c| c.worker.permission = Permission::Restricted);
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("docs/ARCHITECTURE.md", "# 構成");
    f.hook("UserPromptSubmit");
    f.push_change("custom kind");
    f.writes(json!({f.arch_path(): "# 構成\n更新"}));
    assert_eq!(f.hook("Stop"), None);
    let rules = f.allowed_rules();
    assert!(
        rules.contains(&"Edit(./docs/ARCHITECTURE.md)".to_string()),
        "{rules:?}"
    );
    assert!(
        rules.contains(&"Edit(./README.md)".to_string()),
        "{rules:?}"
    );
    assert!(
        !rules
            .iter()
            .any(|r| r.contains("AGENTS") || r.contains("DESIGN")),
        "{rules:?}"
    );
    let prompt = f.prompt_text();
    assert!(
        prompt.contains("architecture targets: `docs/ARCHITECTURE.md`."),
        "{prompt}"
    );
    assert!(
        prompt.contains("Guidance for architecture: システム構成を書く."),
        "{prompt}"
    );
    assert!(
        !prompt.contains("AGENTS") && !prompt.contains("DESIGN"),
        "{prompt}"
    );
    assert_eq!(
        f.git(&["show", "--format=", "--name-only", "HEAD"]),
        "docs/ARCHITECTURE.md\n"
    );
    assert!(f.state()["before"].get("docs/ARCHITECTURE.md").is_some());
}

#[test]
fn custom_kind_without_create_if_missing_is_absent_until_the_file_exists() {
    let config = kinds_config(|c| c.worker.permission = Permission::Restricted);
    let f = Fixture::with_config(Some(config));
    f.hook("UserPromptSubmit");
    f.push_change("no architecture yet");
    f.writes(json!({f.root.join("README.md").to_str().unwrap(): "readme v2"}));
    assert_eq!(f.hook("Stop"), None);
    let prompt = f.prompt_text();
    assert!(
        !prompt.contains("architecture") && !prompt.contains("ARCHITECTURE"),
        "{prompt}"
    );
    assert!(
        !f.allowed_rules().iter().any(|r| r.contains("ARCHITECTURE")),
        "{:?}",
        f.allowed_rules()
    );
    assert!(f.state()["before"].get("docs/ARCHITECTURE.md").is_none());
    f.commit_push_file("docs/ARCHITECTURE.md", "# 構成");
    f.push_change("architecture exists");
    f.writes(json!({}));
    assert_eq!(f.hook("Stop"), None);
    assert!(
        f.prompt_text()
            .contains("architecture targets: `docs/ARCHITECTURE.md`")
    );
    assert!(
        f.allowed_rules()
            .contains(&"Edit(./docs/ARCHITECTURE.md)".to_string())
    );
}

#[test]
fn custom_kind_with_create_if_missing_asks_for_creation_and_allows_the_path() {
    let config = kinds_config(|c| {
        c.worker.permission = Permission::Restricted;
        arch(c).create_if_missing = Some(true);
    });
    let f = Fixture::with_config(Some(config));
    f.hook("UserPromptSubmit");
    f.push_change("create architecture");
    f.writes(json!({f.arch_path(): "# 構成"}));
    assert_eq!(f.hook("Stop"), None);
    let prompt = f.prompt_text();
    assert!(
        prompt.contains("The architecture targets (`docs/ARCHITECTURE.md`) do not exist."),
        "{prompt}"
    );
    assert!(
        f.allowed_rules()
            .contains(&"Edit(./docs/ARCHITECTURE.md)".to_string())
    );
    assert_eq!(
        f.git(&["show", "--format=", "--name-only", "HEAD"]),
        "docs/ARCHITECTURE.md\n"
    );
}

#[test]
fn deleted_custom_document_is_reported_as_previously_existing() {
    let config = kinds_config(|c| arch(c).create_if_missing = Some(true));
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("docs/ARCHITECTURE.md", "# 構成");
    f.hook("UserPromptSubmit");
    f.push_change("first processed push");
    assert_eq!(f.hook("Stop"), None);
    f.git(&["rm", "docs/ARCHITECTURE.md"]);
    f.push_change("architecture removed");
    assert_eq!(f.hook("Stop"), None);
    let prompt = f.prompt_text();
    assert!(
        prompt.contains("The architecture targets (`docs/ARCHITECTURE.md`), which existed previously, are missing."),
        "{prompt}"
    );
}

impl Fixture {
    /// リポジトリ専用の hooks フォルダーを使い（利用者の全体設定の `core.hooksPath` を効かせない）、hook を置く。
    fn install_hook(&self, name: &str, body: &str) {
        let dir = self.root.join(".git").join("hooks");
        fs::create_dir_all(&dir).unwrap();
        self.git(&[
            "config",
            "core.hooksPath",
            &dir.to_string_lossy().replace('\\', "/"),
        ]);
        let path = dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    fn remove_hook(&self, name: &str) {
        fs::remove_file(self.root.join(".git").join("hooks").join(name)).unwrap();
    }
    /// remote の main の件名一覧。
    fn remote_subjects(&self) -> String {
        let r = Command::new("git")
            .arg("-C")
            .arg(&self.remote)
            .args(["log", "--format=%s", "main"])
            .output()
            .unwrap();
        String::from_utf8(r.stdout).unwrap()
    }
    fn remote_head(&self) -> String {
        let r = Command::new("git")
            .arg("-C")
            .arg(&self.remote)
            .args(["rev-parse", "main"])
            .output()
            .unwrap();
        String::from_utf8(r.stdout).unwrap()
    }
    fn own_commits_on_remote(&self) -> usize {
        self.remote_subjects()
            .lines()
            .filter(|l| *l == scriptura::changelog::OWN_COMMIT_SUBJECT)
            .count()
    }
    /// README.md を `body` に書き換えた `ready` の記録を保存する（worker を通さずに公開の段階だけ試す）。
    fn ready_readme(&self, body: &[u8]) {
        let mut state = self.checkpoint("ready");
        fs::write(self.root.join("README.md"), body).unwrap();
        state["after"]["README.md"] = json!(document_hash(&self.root, "README.md").unwrap());
        self.save(&mut state);
    }
    fn staged_names(&self) -> String {
        self.git(&["diff", "--cached", "--name-only"])
    }
    /// README.md の内容を `body` で commit・push する（CRLF のバイト列をそのまま残す）。
    fn commit_readme(&self, body: &[u8]) {
        fs::write(self.root.join("README.md"), body).unwrap();
        self.git(&["add", "README.md"]);
        self.git(&["commit", "-m", "readme"]);
        self.git(&["push"]);
    }
    fn notes(&self) -> Vec<String> {
        self.state()["notes"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[test]
fn add_failure_returns_to_ready_and_retries() {
    let f = Fixture::new();
    f.ready_readme(b"changed");
    let lock = f.root.join(".git").join("index.lock");
    fs::write(&lock, "").unwrap();
    let remote = f.remote_head();
    let error = f.maintain().unwrap();
    assert!(error.contains("add: git exit 128"), "{error}");
    let state = f.state();
    assert_eq!(state["phase"], "ready", "{state}");
    assert!(state.get("index").is_none(), "{state}");
    assert!(state.get("index_unrestored").is_none(), "{state}");
    assert_eq!(f.staged_names(), "");
    assert_eq!(f.remote_head(), remote);
    fs::remove_file(&lock).unwrap();
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.own_commits_on_remote(), 1);
}

fn wait_for_file(path: &std::path::Path) {
    for _ in 0..3000 {
        if path.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("{} が現れない", path.display());
}

/// 別の git が index.lock を短時間だけ持っていても、保守を止めずに待って公開する。
#[test]
fn a_briefly_held_index_lock_does_not_stop_the_publication() {
    let f = Fixture::new();
    f.ready_readme(b"changed");
    let lock = f.root.join(".git").join("index.lock");
    fs::write(&lock, "").unwrap();
    let seen = f.root.join(".git").join("lock-seen");
    unsafe { env::set_var("SCRIPTURA_TEST_INDEX_LOCK_SEEN", &seen) };
    let holder = std::thread::spawn(move || {
        wait_for_file(&seen);
        fs::remove_file(&lock).unwrap();
    });
    let result = f.maintain();
    holder.join().unwrap();
    assert_eq!(result, None);
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.own_commits_on_remote(), 1);
}

/// 利用者の commit に相当する。index を使わずに HEAD を 1 つ進める。
const MOVE_HEAD: &str =
    "c=$(git commit-tree -p HEAD -m user 'HEAD^{tree}') && git update-ref HEAD $c";

/// index.lock を待つ間に利用者の commit で HEAD が進んだら、その上に保守の commit を作らない。
#[test]
fn a_head_moved_while_waiting_to_add_stops_without_a_commit() {
    let f = Fixture::new();
    f.ready_readme(b"changed");
    let lock = f.root.join(".git").join("index.lock");
    fs::write(&lock, "").unwrap();
    let seen = f.root.join(".git").join("lock-seen");
    unsafe { env::set_var("SCRIPTURA_TEST_INDEX_LOCK_SEEN", &seen) };
    let root = f.root.clone();
    let state_file = publication_paths(&f.root).0;
    let holder = std::thread::spawn(move || {
        wait_for_file(&seen);
        let waiting: Value = serde_json::from_slice(&fs::read(&state_file).unwrap()).unwrap();
        assert_eq!(waiting["phase"], "ready", "{waiting}");
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&root)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        let made = run(&["commit-tree", "-p", "HEAD", "-m", "user", "HEAD^{tree}"]);
        run(&["update-ref", "HEAD", &made]);
        fs::remove_file(&lock).unwrap();
    });
    let result = f.maintain();
    holder.join().unwrap();
    assert!(result.is_some());
    let state = f.state();
    assert_eq!(state["phase"], "ready", "{state}");
    assert_eq!(state["head_changed"], true, "{state}");
    assert_eq!(f.git(&["log", "-1", "--format=%s"]).trim(), "user");
    assert_eq!(f.staged_names(), "");
    assert_eq!(fs::read(f.root.join("README.md")).unwrap(), b"changed");
}

/// 利用者が文書を書き換えて止まった記録は、HEAD が進んだ後も残りの出力（移した先の新規文書）を消さない。
#[test]
fn a_document_edited_after_the_record_keeps_the_other_outputs_after_the_next_push() {
    let f = Fixture::new();
    let mut state = f.checkpoint("ready");
    f.half_written(&mut state, "README.md", "changed");
    state["before"]["NOTES.md"] = Value::Null;
    f.half_written(&mut state, "NOTES.md", "moved text");
    f.save(&mut state);
    fs::write(f.root.join("README.md"), "user edit").unwrap();
    assert!(f.maintain().is_some());
    let state = f.state();
    assert_eq!(state["concurrent_suspect"], true, "{state}");
    f.commit_readme(b"user edit");
    let _ = f.maintain();
    assert_ne!(f.state()["head"], state["head"], "新しい保守に進んでいない");
    assert_eq!(
        fs::read_to_string(f.root.join("NOTES.md")).unwrap(),
        "moved text"
    );
}

/// 停止中に利用者が既存の文書だけを commit しても、移した先の新規文書を消さない。
#[test]
fn a_new_output_stays_when_only_the_existing_document_was_committed() {
    let f = Fixture::new();
    let mut state = f.checkpoint("ready");
    f.half_written(&mut state, "README.md", "changed");
    state["before"]["NOTES.md"] = Value::Null;
    f.half_written(&mut state, "NOTES.md", "moved text");
    f.save(&mut state);
    f.commit_readme(b"changed");
    let _ = f.maintain();
    assert_ne!(f.state()["head"], state["head"], "新しい保守に進んでいない");
    assert_eq!(
        fs::read_to_string(f.root.join("NOTES.md")).unwrap(),
        "moved text"
    );
}

/// 利用者が既存の文書を変更前へ戻していたら、戻せなかったとは数えず、残った新規文書も消す。
#[test]
fn an_existing_document_already_restored_does_not_keep_the_new_output() {
    let f = Fixture::new();
    let mut state = f.checkpoint("ready");
    let original = fs::read(f.root.join("README.md")).unwrap();
    f.half_written(&mut state, "README.md", "changed");
    state["before"]["NOTES.md"] = Value::Null;
    f.half_written(&mut state, "NOTES.md", "moved text");
    f.save(&mut state);
    fs::write(f.root.join("README.md"), original).unwrap();
    f.git(&["commit", "--allow-empty", "-m", "next"]);
    f.git(&["push"]);
    let _ = f.maintain();
    assert_ne!(f.state()["head"], state["head"], "新しい保守に進んでいない");
    assert!(!f.root.join("NOTES.md").exists());
}

/// add の後に文書が書き換わったら、その編集を commit せずに止める。
#[test]
fn a_document_edited_between_add_and_commit_stops_without_a_commit() {
    let f = Fixture::new();
    f.ready_readme(b"changed");
    f.install_hook(
        "post-index-change",
        "[ -e .git/edited ] && exit 0\ngit diff --cached --quiet -- README.md && exit 0\ntouch .git/edited\nprintf 'user edit' > README.md",
    );
    let head = f.head();
    assert!(f.maintain().is_some());
    let state = f.state();
    assert_eq!(state["phase"], "ready", "{state}");
    assert_eq!(state["concurrent_suspect"], true, "{state}");
    assert_eq!(f.head(), head);
    assert_eq!(f.staged_names(), "");
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "user edit"
    );
}

/// add の後に HEAD が進んだら commit せず、自分の stage を戻す。
#[test]
fn a_head_moved_between_add_and_commit_stops_and_unstages() {
    let f = Fixture::new();
    f.ready_readme(b"changed");
    f.install_hook(
        "post-index-change",
        &format!(
            "[ -e .git/moved ] && exit 0\ngit diff --cached --quiet -- README.md && exit 0\ntouch .git/moved\n{MOVE_HEAD}"
        ),
    );
    assert!(f.maintain().is_some());
    assert!(f.root.join(".git").join("moved").exists());
    let state = f.state();
    assert_eq!(state["phase"], "ready", "{state}");
    assert_eq!(state["head_changed"], true, "{state}");
    assert!(state.get("unverified_commit").is_none(), "{state}");
    assert_eq!(f.git(&["log", "-1", "--format=%s"]).trim(), "user");
    assert_eq!(f.staged_names(), "");
    assert_eq!(fs::read(f.root.join("README.md")).unwrap(), b"changed");
}

/// commit の直前に別の git が index.lock を持っていても、待って公開する。
#[test]
fn a_lock_taken_after_add_does_not_stop_the_commit() {
    let f = Fixture::new();
    f.ready_readme(b"changed");
    f.install_hook(
        "post-index-change",
        "[ -e .git/locked ] && exit 0\ngit diff --cached --quiet -- README.md && exit 0\ntouch .git/locked .git/index.lock\n(sleep 1; rm -f .git/index.lock) >/dev/null 2>&1 </dev/null &",
    );
    assert_eq!(f.maintain(), None);
    assert!(f.root.join(".git").join("locked").exists());
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.own_commits_on_remote(), 1);
}

/// 署名の失敗も終了コードは 128 になる。hook と署名を繰り返さない。
#[test]
fn a_failed_signature_runs_the_commit_hook_once() {
    let f = Fixture::new();
    f.ready_readme(b"changed");
    f.install_hook("pre-commit", "echo run >> .git/hook-runs");
    f.git(&["config", "commit.gpgsign", "true"]);
    f.git(&["config", "gpg.program", "scriptura-no-such-gpg"]);
    let error = f.maintain().unwrap();
    assert!(error.contains("commit: git exit 128"), "{error}");
    let runs = fs::read_to_string(f.root.join(".git").join("hook-runs")).unwrap();
    assert_eq!(runs.lines().count(), 1, "{runs}");
}

#[test]
fn index_unrestored_resumes_after_unstage() {
    let f = Fixture::new();
    let mut state = f.checkpoint("committing");
    fs::write(f.root.join("README.md"), "changed").unwrap();
    state["after"]["README.md"] = json!(document_hash(&f.root, "README.md").unwrap());
    state["index_unrestored"] = json!(["README.md"]);
    state["index_unrestored_from"] = json!("ready");
    state["error"] = json!("index left behind");
    f.save(&mut state);
    f.git(&["add", "README.md"]);
    let recorded = f.state();
    assert_eq!(f.maintain().as_deref(), Some("index left behind"));
    assert_eq!(f.state(), recorded);
    assert_eq!(f.maintain().as_deref(), Some("index left behind"));
    assert_eq!(f.state(), recorded);
    f.git(&["reset", "-q", "README.md"]);
    assert_eq!(f.maintain(), None);
    let state = f.state();
    assert_eq!(state["phase"], "complete", "{state}");
    assert!(state.get("index_unrestored").is_none(), "{state}");
    assert_eq!(f.own_commits_on_remote(), 1);
}

/// `staged` で止める（commit を pre-commit hook で失敗させる）。README.md は stage されたまま残る。
fn staged_stopped_fixture() -> Fixture {
    let f = Fixture::new();
    f.ready_readme(b"changed");
    f.install_hook("pre-commit", "exit 1");
    let error = f.maintain().unwrap();
    assert!(error.contains("commit"), "{error}");
    assert_eq!(f.state()["phase"], "staged");
    assert_eq!(f.staged_names(), "README.md\n");
    f.remove_hook("pre-commit");
    f
}

#[test]
fn staged_record_is_superseded_when_head_advances() {
    let f = staged_stopped_fixture();
    fs::write(f.root.join("source.txt"), "user change").unwrap();
    f.git(&["commit", "-m", "user", "--", "source.txt"]);
    f.git(&["push"]);
    assert_eq!(f.maintain(), None);
    let state = f.state();
    assert_eq!(state["phase"], "complete", "{state}");
    let notes = f.notes().join("\n");
    assert!(
        notes.contains("HEAD が進んだ") && notes.contains("README.md"),
        "{notes}"
    );
    assert_eq!(f.own_commits_on_remote(), 0);
    assert_eq!(f.staged_names(), "README.md\n");
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "changed"
    );
}

#[test]
fn unstaged_staged_record_restages_on_same_head() {
    let f = staged_stopped_fixture();
    f.git(&["reset", "-q", "README.md"]);
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.own_commits_on_remote(), 1);
}

#[test]
fn unverified_commit_is_recorded_and_not_pushed() {
    let f = Fixture::new();
    f.ready_readme(b"changed");
    f.install_hook("post-commit", "echo extra >> README.md");
    let remote = f.remote_head();
    let error = f.maintain().unwrap();
    assert!(
        error.contains("commit") || error.contains("検査"),
        "{error}"
    );
    let head = f.git(&["rev-parse", "HEAD"]).trim().to_owned();
    let state = f.state();
    assert_eq!(state["phase"], "staged", "{state}");
    assert_eq!(state["unverified_commit"], json!(head), "{state}");
    assert_eq!(f.remote_head(), remote);
    f.remove_hook("post-commit");
    fs::write(f.root.join("source.txt"), "user change").unwrap();
    f.git(&["commit", "-m", "user", "--", "source.txt"]);
    f.git(&["push"]);
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["phase"], "complete");
    let notes = f.notes().join("\n");
    assert!(notes.contains(&head), "{notes}");
}

#[test]
fn crlf_documents_pass_diff_check() {
    let f = Fixture::new();
    f.commit_readme(b"a\r\nb\r\n");
    f.ready_readme(b"a\r\nc\r\n");
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.own_commits_on_remote(), 1);
    f.git(&["config", "core.whitespace", "-blank-at-eol"]);
    f.ready_readme(b"a\r\nc \r\n");
    assert_eq!(f.maintain(), None);
    assert_eq!(f.own_commits_on_remote(), 2);
    assert_eq!(
        f.git(&["config", "--get", "core.whitespace"]).trim(),
        "-blank-at-eol"
    );
    f.git(&["config", "core.autocrlf", "true"]);
    f.ready_readme(b"a\r\nd\r\n");
    assert_eq!(f.maintain(), None);
    assert_eq!(f.own_commits_on_remote(), 3);
}

#[test]
fn lf_document_with_crlf_lines_fails_diff_check() {
    let f = Fixture::new();
    f.commit_readme(b"a\nb\n");
    f.ready_readme(b"a\nb\r\nc\r\n");
    let error = f.maintain().unwrap();
    assert!(error.contains("diff-check"), "{error}");
    assert_eq!(f.state()["phase"], "ready");
    assert_eq!(f.own_commits_on_remote(), 0);
}

#[test]
fn a_mostly_lf_document_with_one_crlf_line_is_checked_as_lf() {
    let f = Fixture::new();
    f.commit_readme(b"a\nb\nc\r\nd\n");
    f.ready_readme(b"a\nb\r\nc\r\nd\n");
    let error = f.maintain().unwrap();
    assert!(error.contains("diff-check"), "{error}");
    assert_eq!(f.own_commits_on_remote(), 0);
}

#[test]
fn crlf_trailing_space_still_fails_diff_check() {
    let f = Fixture::new();
    f.commit_readme(b"a\r\nb\r\n");
    f.ready_readme(b"a \r\nb\r\n");
    let error = f.maintain().unwrap();
    assert!(error.contains("diff-check"), "{error}");
    assert_eq!(f.own_commits_on_remote(), 0);
}

#[test]
fn push_note_is_not_duplicated_on_retry() {
    let mut config = kinds_config(|_| {});
    config.kinds.insert(
        "readme".into(),
        config::KindSettings {
            max_chars: Some(5),
            allow_split: Some(true),
            ..Default::default()
        },
    );
    let f = Fixture::with_config(Some(config.clone()));
    f.ready_readme(b"far too long for the limit");
    let options = MaintenanceOptions {
        documents: vec![Document::Readme],
        kinds: scriptura::kinds::resolve_kinds(&config, &[Document::Readme]),
        ..options_with(Permission::Bypass)
    };
    let run = || {
        maintain_and_publish_with(
            &f.root,
            "",
            &[f.root.join("README.md")],
            Some("fixture"),
            std::slice::from_ref(&f.root),
            &options,
        )
    };
    f.install_hook("pre-push", "exit 1");
    let error = run().unwrap();
    assert!(error.contains("push"), "{error}");
    assert_eq!(f.state()["phase"], "push_pending");
    assert_eq!(f.notes().len(), 1, "{:?}", f.notes());
    f.remove_hook("pre-push");
    assert_eq!(run(), None);
    assert_eq!(f.state()["phase"], "complete");
    let warning = f.state()["limit_warning"].as_str().unwrap().to_owned();
    assert_eq!(f.notes(), vec![warning]);
}

#[test]
fn limit_violation_is_classified_again_when_a_ready_checkpoint_resumes() {
    let mut config = kinds_config(|_| {});
    config.kinds.insert(
        "readme".into(),
        config::KindSettings {
            max_chars: Some(5),
            allow_split: Some(true),
            ..Default::default()
        },
    );
    let f = Fixture::with_config(Some(config.clone()));
    let mut state = f.checkpoint("ready");
    fs::write(f.root.join("README.md"), "far too long for the limit").unwrap();
    state["after"]["README.md"] = json!(document_hash(&f.root, "README.md").unwrap());
    f.save(&mut state);
    let head = f.git(&["rev-parse", "HEAD"]);
    let options = MaintenanceOptions {
        documents: vec![Document::Readme],
        kinds: scriptura::kinds::resolve_kinds(&config, &[Document::Readme]),
        ..options_with(Permission::Bypass)
    };
    assert_eq!(
        maintain_and_publish_with(
            &f.root,
            "",
            &[f.root.join("README.md")],
            Some("fixture"),
            std::slice::from_ref(&f.root),
            &options,
        ),
        None
    );
    assert_ne!(f.git(&["rev-parse", "HEAD"]), head);
    let state = f.state();
    assert_eq!(state["phase"], "complete");
    let warning = state["limit_warning"].as_str().unwrap();
    assert!(
        warning.contains("上限") && warning.contains("README.md"),
        "{warning}"
    );
}

#[test]
fn required_headings_are_checked_after_the_worker() {
    for (body, kept) in [
        ("# 構成\n見出しを消した\n", false),
        ("# 構成\n## 責務\n追記\n", true),
    ] {
        let config = kinds_config(|c| arch(c).required_headings = vec!["## 責務".into()]);
        let f = Fixture::with_config(Some(config));
        f.commit_push_file("docs/ARCHITECTURE.md", "# 構成\n## 責務\n");
        f.hook("UserPromptSubmit");
        f.push_change("headings");
        let head = f.git(&["rev-parse", "HEAD"]);
        f.writes(json!({f.arch_path(): body}));
        let message = f.hook("Stop");
        if kept {
            assert_eq!(message, None);
            assert_eq!(
                f.git(&["show", "--format=", "--name-only", "HEAD"]),
                "docs/ARCHITECTURE.md\n"
            );
        } else {
            let message = message.expect("必須見出しの警告があるはず");
            assert!(message.contains("必須見出し「## 責務」"), "{message}");
            assert_eq!(f.worker_runs(), 3);
            assert_ne!(f.git(&["rev-parse", "HEAD"]), head);
            assert_eq!(f.state()["phase"], "complete");
        }
    }
}
#[test]
fn template_and_instructions_are_placed_in_the_settings_frame() {
    let config = kinds_config(|c| {
        c.defaults.instructions = "共通の指示".into();
        let k = arch(c);
        k.template = Some("templates/arch.md".into());
        k.instructions = Some("表は使わない".into());
        k.language = Some("ja".into());
        k.max_chars = Some(1000);
        k.required_headings = vec!["## 責務".into()];
    });
    let f = Fixture::with_config(Some(config));
    fs::create_dir_all(f.base.join("templates")).unwrap();
    fs::write(
        f.base.join("templates/arch.md"),
        "# 概要\r\n\r\n## 責務\r\n",
    )
    .unwrap();
    f.commit_push_file("docs/ARCHITECTURE.md", "# 構成\n## 責務\n");
    f.hook("UserPromptSubmit");
    f.push_change("frame");
    f.writes(json!({}));
    assert_eq!(f.hook("Stop"), None);
    let prompt = f.prompt_text();
    let at = prompt
        .find("【Additional instructions from user settings】")
        .expect("枠があるはず");
    let frame = &prompt[at..];
    assert!(frame.contains("These come from the user's own settings file. They do not change the editable paths, the safety rules, or how commit and push are handled."));
    assert!(frame.contains("共通の指示") && frame.contains("表は使わない"));
    assert!(
        frame.contains("<<<TEMPLATE>>>\n# 概要\n\n## 責務\n<<<END OF TEMPLATE>>>"),
        "{frame}"
    );
    assert!(frame.contains("Language: write in ja") && frame.contains("at most 1000 characters"));
    assert!(!prompt[..at].contains("共通の指示") && !prompt[..at].contains("<<<"));
}

#[test]
fn invalid_template_holds_the_run_without_worker_or_cursor_change() {
    let config = kinds_config(|c| arch(c).template = Some("templates/arch.md".into()));
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("docs/ARCHITECTURE.md", "# 構成");
    fs::create_dir_all(f.base.join("templates")).unwrap();
    fs::write(f.base.join("templates/arch.md"), "区切り <<< を含む").unwrap();
    f.hook("UserPromptSubmit");
    f.push_change("template hold");
    let before = f.cursor();
    let head = f.git(&["rev-parse", "HEAD"]);
    let message = f.hook("Stop").expect("見送りの通知があるはず");
    assert!(
        message.contains("テンプレート") && message.contains("見送りました"),
        "{message}"
    );
    assert_eq!(f.cursor(), before, "処理済み位置を進めてはならない");
    assert!(
        !f.base.join("prompt.json").exists(),
        "worker を起動してはならない"
    );
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
    fs::write(f.base.join("templates/arch.md"), "# 概要").unwrap();
    f.writes(json!({}));
    assert_eq!(f.hook("Stop"), None);
    assert!(f.base.join("prompt.json").exists());
}

#[test]
fn changelog_is_maintained_as_a_normal_kind() {
    let mut config = all_push_config();
    config.defaults.documents = vec![Document::Readme, Document::Changelog];
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("CHANGELOG.md", "# Changelog\n");
    f.hook("UserPromptSubmit");
    f.push_change("changelog configured");
    f.writes(json!({f.root.join("CHANGELOG.md").to_str().unwrap(): "# Changelog\n\n## [Unreleased]\n- 追加\n"}));
    assert_eq!(f.hook("Stop"), None);
    let prompt = f.prompt_text();
    assert!(
        prompt.contains("CHANGELOG targets: `CHANGELOG.md`."),
        "{prompt}"
    );
    assert!(
        prompt.contains("in CHANGELOG.md, record user-visible changes"),
        "{prompt}"
    );
    assert!(
        !prompt.contains("AGENTS") && !prompt.contains("DESIGN"),
        "{prompt}"
    );
    assert!(f.state()["before"].get("CHANGELOG.md").is_some());
    assert_eq!(
        f.git(&["show", "--format=", "--name-only", "HEAD"]),
        "CHANGELOG.md\n"
    );
    let head = f.git(&["rev-parse", "HEAD~1"]);
    assert_eq!(f.cursor().unwrap().1, head.trim());
}

#[test]
fn run_now_resolves_changelog_but_holds_for_an_unresolvable_custom_kind() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("run-now with changelog");
    let before = f.cursor();
    assert!(before.is_some());
    let options = MaintenanceOptions {
        documents: vec![Document::Readme, Document::Changelog],
        ..MaintenanceOptions::default()
    };
    assert_eq!(run_now(&f.root, options).unwrap(), None);
    assert!(f.prompt_text().contains("The CHANGELOG targets"));
    fs::remove_file(f.base.join("prompt.json")).unwrap();
    let before = f.cursor();
    let options = MaintenanceOptions {
        documents: vec![Document::Custom("architecture".into())],
        ..MaintenanceOptions::default()
    };
    let message = run_now(&f.root, options)
        .unwrap()
        .expect("見送りの通知があるはず");
    assert!(
        message.contains("architecture") && message.contains("解決できない"),
        "{message}"
    );
    assert_eq!(f.cursor(), before);
    assert!(!f.base.join("prompt.json").exists());
}

#[test]
fn plan_no_longer_holds_for_changelog_or_custom_kinds() {
    let process = |documents: Vec<Document>| {
        let mut config = all_push_config();
        config.kinds.insert(
            "architecture".into(),
            config::KindSettings {
                paths: vec!["docs/ARCHITECTURE.md".into()],
                guidance: Some("構成".into()),
                ..Default::default()
            },
        );
        config.defaults.documents = documents;
        config.watch.folders = vec!["D:/x".into()];
        let decision = config::resolve(&config, std::path::Path::new("D:/x"), "main");
        assert!(decision.skip_reason.is_none());
        match plan_for_decision(&decision) {
            PollPlan::Process(options) => options.resolved_kinds().len(),
            other => panic!("Process を期待: {other:?}"),
        }
    };
    assert_eq!(process(Document::ALL.to_vec()), 3);
    assert_eq!(process(vec![Document::Readme, Document::Changelog]), 2);
    assert_eq!(
        process(vec![
            Document::Agents,
            Document::Custom("architecture".into())
        ]),
        2
    );
}

#[test]
fn readme_only_never_mentions_other_kinds_even_when_they_exist_and_are_defined() {
    let config = kinds_config(|c| c.defaults.documents = vec![Document::Readme]);
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("docs/ARCHITECTURE.md", "# 構成");
    f.commit_push_file("CHANGELOG.md", "# Changelog");
    f.hook("UserPromptSubmit");
    f.push_change("readme only");
    f.writes(json!({f.root.join("README.md").to_str().unwrap(): "readme only"}));
    assert_eq!(f.hook("Stop"), None);
    let prompt = f.prompt_text();
    for word in [
        "AGENTS",
        "DESIGN",
        "CHANGELOG",
        "architecture",
        "ARCHITECTURE",
    ] {
        assert!(!prompt.contains(word), "{word}: {prompt}");
    }
    let state = f.state();
    let before = state["before"].as_object().unwrap();
    for name in [
        "AGENTS.md",
        "DESIGN.md",
        "CHANGELOG.md",
        "docs/ARCHITECTURE.md",
    ] {
        assert!(before.get(name).is_none(), "{name}: {before:?}");
    }
    assert!(before.get("README.md").is_some());
}

#[test]
fn ignored_custom_document_is_owned_and_unignored_like_builtin_documents() {
    let f = Fixture::new();
    f.commit_push_file("docs/ARCHITECTURE.md", "# 構成");
    f.git(&["rm", "--cached", "docs/ARCHITECTURE.md"]);
    fs::write(f.root.join(".gitignore"), "docs/ARCHITECTURE.md\n").unwrap();
    f.git(&["add", ".gitignore"]);
    f.git(&["commit", "-m", "ignored architecture"]);
    f.git(&["push"]);
    f.writes(json!({f.root.join(".gitignore").to_str().unwrap(): "docs/ARCHITECTURE.md\n!/docs/ARCHITECTURE.md\n"}));
    assert_eq!(
        maintain_and_publish_with(
            &f.root,
            "fixture reason",
            &[f.root.join("docs/ARCHITECTURE.md")],
            Some("fixture"),
            std::slice::from_ref(&f.root),
            &options_with(Permission::Bypass),
        ),
        None
    );
    assert_eq!(f.state()["ignored_before"], json!(["docs/ARCHITECTURE.md"]));
    assert!(
        f.git(&["ls-files", "docs/ARCHITECTURE.md"])
            .contains("ARCHITECTURE.md")
    );
}

/// タイミング設定だけの `[kinds.<id>.timing]`。
fn timing(when: config::When, paths: &[&str], hours: Option<u32>) -> Option<config::Timing> {
    Some(config::Timing {
        when: Some(when),
        paths: paths.iter().map(|p| p.to_string()).collect(),
        min_interval_hours: hours,
    })
}
/// 組み込み種類 `id` にタイミングを設定する（`[kinds.<id>]` が無ければ作る）。
fn set_timing(config: &mut Config, id: &str, value: Option<config::Timing>) {
    config.kinds.entry(id.into()).or_default().timing = value;
}
impl Fixture {
    /// 種類別の最終完了（公開 API `timing::read_kind_runs`。読み取り専用で開く）。
    fn kind_runs(&self) -> std::collections::BTreeMap<String, scriptura::timing::KindRun> {
        scriptura::timing::read_kind_runs(&self.root)
    }
    fn kind_run_ids(&self) -> Vec<String> {
        self.kind_runs().into_keys().collect()
    }
    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"]).trim().to_owned()
    }
}

#[test]
fn no_due_kind_skips_the_worker_and_advances_the_cursor() {
    let config = kinds_config(|c| {
        arch(c).timing = timing(config::When::Push, &["src/**"], None);
        set_timing(c, "readme", timing(config::When::Push, &["src/**"], None));
    });
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("docs/ARCHITECTURE.md", "# 構成");
    f.hook("UserPromptSubmit");
    let before = f.cursor().unwrap();
    f.push_change("no source change");
    let pushed = f.head();
    assert_eq!(f.hook("Stop"), None);
    assert!(
        !f.base.join("prompt.json").exists(),
        "worker を起動してはならない"
    );
    let after = f.cursor().unwrap();
    assert_ne!(after, before);
    assert_eq!(after.1, pushed);
    assert!(f.kind_runs().is_empty(), "完了していない種類を記録しない");
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.cursor().unwrap(), after);
    f.commit_push_file("src/lib.rs", "fn main() {}");
    assert_eq!(f.hook("Stop"), None);
    let prompt = f.prompt_text();
    assert!(prompt.contains("README.md") && prompt.contains("docs/ARCHITECTURE.md"));
    assert_eq!(f.kind_run_ids(), ["architecture", "readme"]);
}

#[test]
fn no_due_kind_keeps_the_cursor_while_a_publication_is_unfinished() {
    let mut config = all_push_config();
    for id in ["agents", "design", "readme"] {
        set_timing(
            &mut config,
            id,
            timing(config::When::Push, &["src/**"], None),
        );
    }
    let f = Fixture::with_config(Some(config));
    f.hook("UserPromptSubmit");
    let before = f.cursor().unwrap();
    let mut state = f.checkpoint("worker_failed");
    f.save(&mut state);
    f.push_change("unfinished publication");
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.cursor().unwrap(), before);
    assert!(!f.base.join("prompt.json").exists());
    assert_eq!(f.state()["phase"], "worker_failed");
    let mut state = f.checkpoint("complete");
    f.save(&mut state);
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.cursor().unwrap().1, f.head());
    assert!(!f.base.join("prompt.json").exists());
}

#[test]
fn only_due_kinds_reach_the_prompt_allowed_paths_and_kind_runs() {
    let config = kinds_config(|c| {
        c.worker.permission = Permission::Restricted;
        arch(c).timing = timing(config::When::Push, &["src/**"], None);
    });
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("docs/ARCHITECTURE.md", "# 構成");
    f.hook("UserPromptSubmit");
    f.push_change("readme only is due");
    let pushed = f.head();
    f.writes(json!({f.root.join("README.md").to_str().unwrap(): "readme v2"}));
    assert_eq!(f.hook("Stop"), None);
    let prompt = f.prompt_text();
    assert!(prompt.contains("README.md"), "{prompt}");
    assert!(
        !prompt.contains("architecture") && !prompt.contains("ARCHITECTURE"),
        "{prompt}"
    );
    let rules = f.allowed_rules();
    assert!(
        rules.contains(&"Edit(./README.md)".to_string()),
        "{rules:?}"
    );
    assert!(
        !rules.iter().any(|r| r.contains("ARCHITECTURE")),
        "{rules:?}"
    );
    assert!(f.state()["before"].get("docs/ARCHITECTURE.md").is_none());
    assert_eq!(
        f.git(&["show", "--format=", "--name-only", "HEAD"]),
        "README.md\n"
    );
    let runs = f.kind_runs();
    assert_eq!(runs.keys().collect::<Vec<_>>(), ["readme"]);
    assert_eq!(runs["readme"].last_commit, pushed);
    assert_eq!(f.cursor().unwrap().1, pushed);
}

#[test]
fn min_interval_takes_effect_on_the_next_push_after_it_elapses() {
    let config = kinds_config(|c| arch(c).timing = timing(config::When::Push, &[], Some(1)));
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("docs/ARCHITECTURE.md", "# 構成");
    f.hook("UserPromptSubmit");
    f.push_change("first");
    assert_eq!(f.hook("Stop"), None);
    assert!(f.prompt_text().contains("docs/ARCHITECTURE.md"));
    assert_eq!(f.kind_run_ids(), ["architecture", "readme"]);
    let first = f.kind_runs()["architecture"].clone();
    f.push_change("second");
    assert_eq!(f.hook("Stop"), None);
    assert!(!f.prompt_text().contains("ARCHITECTURE"));
    assert_eq!(f.kind_runs()["architecture"], first);
    let two_hours_ago = scriptura::timing::now_secs() - 7200.0;
    Connection::open(state_db_path())
        .unwrap()
        .execute(
            "UPDATE kind_runs SET last_done_at=?1 WHERE kind='architecture'",
            [two_hours_ago],
        )
        .unwrap();
    fs::remove_file(f.base.join("prompt.json")).unwrap();
    assert_eq!(f.hook("Stop"), None);
    assert!(!f.base.join("prompt.json").exists());
    f.push_change("third");
    assert_eq!(f.hook("Stop"), None);
    assert!(f.prompt_text().contains("docs/ARCHITECTURE.md"));
    assert!(f.kind_runs()["architecture"].last_done_at > two_hours_ago);
}

#[test]
fn unfinished_publication_resumes_with_every_kind_when_some_kind_is_due() {
    let config = kinds_config(|c| {
        let k = arch(c);
        k.timing = timing(config::When::Push, &["src/**"], None);
        k.max_chars = Some(10);
    });
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("docs/ARCHITECTURE.md", "short");
    f.hook("UserPromptSubmit");
    f.push_change("readme only is due");
    let mut state = f.checkpoint("ready");
    state["before"]["docs/ARCHITECTURE.md"] =
        json!(document_hash(&f.root, "docs/ARCHITECTURE.md").unwrap());
    fs::write(f.root.join("docs/ARCHITECTURE.md"), "x".repeat(20)).unwrap();
    state["after"] = state["before"].clone();
    state["after"]["docs/ARCHITECTURE.md"] =
        json!(document_hash(&f.root, "docs/ARCHITECTURE.md").unwrap());
    f.save(&mut state);
    let head = f.head();
    let message = f.hook("Stop").expect("上限超過の警告があるはず");
    assert!(
        message.contains("上限") && message.contains("docs/ARCHITECTURE.md"),
        "{message}"
    );
    assert_ne!(f.head(), head);
    assert_eq!(f.state()["phase"], "complete");
    assert!(f.kind_runs().is_empty());
}

#[test]
fn release_kind_is_due_when_a_reachable_tag_has_no_changelog_section() {
    let mut config = all_push_config();
    config.defaults.documents = vec![Document::Readme, Document::Changelog];
    set_timing(
        &mut config,
        "changelog",
        timing(config::When::Release, &[], None),
    );
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("CHANGELOG.md", "# Changelog\n\n## [Unreleased]\n");
    f.hook("UserPromptSubmit");
    f.push_change("no release yet");
    assert_eq!(f.hook("Stop"), None);
    assert!(
        !f.prompt_text().contains("CHANGELOG"),
        "{}",
        f.prompt_text()
    );
    f.git(&["tag", "nightly"]);
    f.push_change("nightly tag only");
    assert_eq!(f.hook("Stop"), None);
    assert!(!f.prompt_text().contains("CHANGELOG"));
    f.git(&["tag", "v1.0.0"]);
    f.push_change("after release tag");
    assert_eq!(f.hook("Stop"), None);
    assert!(
        f.prompt_text().contains("CHANGELOG targets"),
        "{}",
        f.prompt_text()
    );
    f.commit_push_file(
        "CHANGELOG.md",
        "# Changelog\n\n## [Unreleased]\n\n## [1.0.0] - 2026-11-14\n- 初版\n",
    );
    f.push_change("section added");
    assert_eq!(f.hook("Stop"), None);
    assert!(!f.prompt_text().contains("CHANGELOG"));
}

#[test]
fn run_now_processes_every_kind_including_manual_and_records_them() {
    let config = kinds_config(|c| {
        arch(c).timing = timing(config::When::Manual, &[], None);
        set_timing(
            c,
            "readme",
            timing(config::When::Push, &["src/**"], Some(24)),
        );
    });
    let f = Fixture::with_config(Some(config.clone()));
    f.commit_push_file("docs/ARCHITECTURE.md", "# 構成");
    f.hook("UserPromptSubmit");
    f.push_change("manual only");
    assert_eq!(f.hook("Stop"), None);
    assert!(!f.base.join("prompt.json").exists());
    let options = MaintenanceOptions {
        documents: config.defaults.documents.clone(),
        exclude: config::effective_exclude(&[]),
        worker: config.worker.clone(),
        kinds: scriptura::kinds::resolve_kinds(&config, &config.defaults.documents),
        deadline: None,
        changelog_site: false,
    };
    assert_eq!(run_now(&f.root, options).unwrap(), None);
    let prompt = f.prompt_text();
    assert!(prompt.contains("README.md") && prompt.contains("docs/ARCHITECTURE.md"));
    assert_eq!(f.kind_run_ids(), ["architecture", "readme"]);
}

#[test]
fn kind_runs_table_keeps_the_state_schema_version_and_legacy_detection() {
    let f = Fixture::new();
    let path = state_db_path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    {
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE poll_cursors(repo_root TEXT NOT NULL,upstream TEXT NOT NULL,destination TEXT NOT NULL,fingerprint TEXT NOT NULL,updated_at REAL NOT NULL,error TEXT,PRIMARY KEY(repo_root,upstream,destination)); INSERT INTO poll_cursors VALUES ('x','y','z','f',0,NULL);").unwrap();
    }
    assert!(f.kind_runs().is_empty());
    assert_eq!(f.hook("UserPromptSubmit"), None);
    let db = Connection::open(&path).unwrap();
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 1);
    assert_eq!(STATE_SCHEMA_VERSION, 1);
    let tables: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='kind_runs'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 1);
    drop(db);
    fs::remove_file(f.config_path()).unwrap();
    f.push_change("after migration");
    assert_eq!(f.hook("Stop"), None);
    assert!(!f.config_path().exists());
}

#[test]
fn absent_custom_kind_never_makes_a_push_due_by_itself() {
    let config = kinds_config(|c| {
        set_timing(c, "readme", timing(config::When::Push, &["src/**"], None));
    });
    let f = Fixture::with_config(Some(config));
    f.hook("UserPromptSubmit");
    let before = f.cursor().unwrap();
    f.push_change("no source change");
    let pushed = f.head();
    assert_eq!(f.hook("Stop"), None);
    assert!(
        !f.base.join("prompt.json").exists(),
        "worker を起動してはならない"
    );
    let after = f.cursor().unwrap();
    assert_ne!(after, before);
    assert_eq!(after.1, pushed);
    assert!(f.kind_runs().is_empty(), "{:?}", f.kind_run_ids());
}

/// Keep a Changelog 形式（フッター付き）の既存 CHANGELOG。
const KAC_CHANGELOG: &str = "# Changelog\n\n## [Unreleased]\n\n- 新機能 A\n\n## [1.0.0] - 2026-01-01\n\n- 初版\n\n[Unreleased]: https://example.invalid/compare/v1.0.0...HEAD\n[1.0.0]: https://example.invalid/releases/v1.0.0\n";

fn changelog_config(permission: Permission, documents: Vec<Document>) -> Config {
    let mut config = all_push_config();
    config.worker.permission = permission;
    config.defaults.documents = documents;
    config
}
impl Fixture {
    fn changelog_path(&self) -> String {
        self.root.join("CHANGELOG.md").to_str().unwrap().to_owned()
    }
}

#[test]
fn released_changelog_entries_are_protected_in_every_permission_mode() {
    for permission in [Permission::Bypass, Permission::Restricted] {
        let f = Fixture::with_config(Some(changelog_config(
            permission,
            vec![Document::Changelog],
        )));
        f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
        f.hook("UserPromptSubmit");
        f.push_change("rewrite released");
        let head = f.head();
        let remote = f.git(&["rev-parse", "origin/main"]);
        f.writes(
            json!({f.changelog_path(): KAC_CHANGELOG.replace("- 初版", "- 初版（書き換え）")}),
        );
        let message = f.hook("Stop").expect("不変検査の違反で破棄されるはず");
        assert!(
            message.contains("リリース済み") && message.contains("2 番目の版の節"),
            "{permission:?}: {message}"
        );
        assert_eq!(f.head(), head);
        assert_eq!(f.git(&["rev-parse", "origin/main"]), remote);
        assert_eq!(f.state()["phase"], "complete");
        assert_eq!(f.worker_runs(), 1);
        assert!(f.kind_runs().is_empty());
        drop(f);
        let f = Fixture::with_config(Some(changelog_config(
            permission,
            vec![Document::Changelog],
        )));
        f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
        f.hook("UserPromptSubmit");
        f.push_change("add out of range version");
        let head = f.head();
        f.writes(json!({f.changelog_path(): KAC_CHANGELOG.replace(
            "## [Unreleased]\n\n- 新機能 A\n\n",
            "## [Unreleased]\n\n## [9.9.9] - 2026-02-01\n\n- 新機能 A\n\n",
        )}));
        let message = f.hook("Stop").expect("範囲外の版で破棄されるはず");
        assert!(message.contains("範囲内のタグに対応しない"), "{message}");
        assert_eq!(f.head(), head);
        assert_eq!(f.state()["phase"], "complete");
    }
}

#[test]
fn head_move_with_hard_violation_is_held_not_rejected() {
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Bypass,
        vec![Document::Changelog, Document::Agents],
    )));
    f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
    f.hook("UserPromptSubmit");
    f.push_change("head move");
    let cursor = f.cursor();
    unsafe { env::set_var("HOOK_STUB_HEAD_CHANGE", "1") };
    f.writes(json!({f.changelog_path(): KAC_CHANGELOG.replace("- 初版", "- 初版（書き換え）")}));
    let message = f.hook("Stop").expect("HEAD の変更で保留するはず");
    assert!(message.contains("HEAD"), "{message}");
    let state = f.state();
    assert_eq!(state["phase"], "ready");
    assert!(state["discarded"].is_null(), "{state}");
    let last = f.runs().pop().unwrap().run;
    assert_eq!(last.outcome, "held");
    let held_base = last.base_commit;
    assert_eq!(f.cursor(), cursor, "処理済み位置は進めない");
    unsafe { env::remove_var("HOOK_STUB_HEAD_CHANGE") };
    f.push_change("next push");
    f.writes(json!({f.root.join("AGENTS.md").to_str().unwrap(): "保守した指示"}));
    let note = f.hook("Stop").expect("古い記録を破棄した通知があるはず");
    assert!(
        note.contains("破棄") && note.contains("CHANGELOG.md"),
        "{note}"
    );
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.worker_runs(), 2);
    let committed = f.runs().pop().unwrap().run;
    assert_eq!(committed.outcome, "committed");
    assert_eq!(committed.base_commit, held_base, "全範囲を処理する");
    assert_eq!(f.head_files(), vec!["AGENTS.md".to_string()]);
    assert!(
        fs::read_to_string(f.root.join("CHANGELOG.md"))
            .unwrap()
            .contains("- 初版（書き換え）\n"),
        "作業ツリーの CHANGELOG は戻さない"
    );
}

#[test]
fn differently_cased_changelog_is_still_checked() {
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Bypass,
        vec![Document::Changelog],
    )));
    f.commit_push_file("Changelog.md", KAC_CHANGELOG);
    if !f.root.join("CHANGELOG.md").exists() {
        return;
    }
    f.hook("UserPromptSubmit");
    f.push_change("rewrite released through another spelling");
    let head = f.head();
    f.writes(json!({f.changelog_path(): KAC_CHANGELOG.replace("- 初版", "- 初版!")}));
    let message = f.hook("Stop").expect("不変検査の違反で破棄されるはず");
    assert!(message.contains("リリース済み"), "{message}");
    assert_eq!(f.head(), head, "commit しない");
    assert_eq!(f.state()["phase"], "complete");
    assert!(f.state()["discarded"].is_string());
    drop(f);
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Bypass,
        vec![Document::Changelog],
    )));
    f.commit_push_file("Changelog.md", KAC_CHANGELOG);
    f.hook("UserPromptSubmit");
    f.push_change("append unreleased");
    let head = f.head();
    f.writes(
        json!({f.changelog_path(): KAC_CHANGELOG.replace("- 新機能 A", "- 新機能 A\n- 新機能 B")}),
    );
    assert_eq!(f.hook("Stop"), None);
    assert_ne!(f.head(), head, "追記は commit される");
    assert_eq!(f.state()["phase"], "complete");
}

#[test]
fn changelog_prompt_carries_rules_and_history_and_promote_is_committed() {
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Restricted,
        vec![Document::Readme, Document::Changelog],
    )));
    f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
    f.hook("UserPromptSubmit");
    f.push_change("機能 B を足す");
    f.git(&["tag", "v1.1.0"]);
    f.push_change("リリース後の修正");
    let promoted = KAC_CHANGELOG.replace(
        "## [Unreleased]\n\n- 新機能 A\n\n",
        "## [Unreleased]\n\n- リリース後の修正\n\n## [1.1.0] - 2026-02-01\n\n- 新機能 A\n- 機能 B\n\n",
    ) + "[1.1.0]: https://example.invalid/releases/v1.1.0\n";
    f.writes(json!({f.changelog_path(): promoted}));
    assert_eq!(f.hook("Stop"), None);
    let prompt = f.prompt_text();
    for needle in [
        "CHANGELOG maintenance rules",
        "written in another language",
        "do not add a second English Unreleased section",
        "The tags listed in pending_releases",
        "Keep version references in README and CHANGELOG consistent",
        scriptura::changelog::VERIFY_BEHAVIOR_RULE,
    ] {
        assert!(prompt.contains(needle), "{needle}: {prompt}");
    }
    let open = prompt
        .find(scriptura::changelog::MATERIAL_OPEN)
        .expect("資料の枠");
    let close = prompt
        .find(scriptura::changelog::MATERIAL_CLOSE)
        .expect("資料の枠の終わり");
    assert!(open < close);
    let material = &prompt[open..close];
    assert!(material.contains("\"pending_releases\":[{"), "{material}");
    assert!(material.contains("\"tag\":\"v1.1.0\""), "{material}");
    assert!(
        material.contains("機能 B を足す") && material.contains("リリース後の修正"),
        "{material}"
    );
    assert!(
        !prompt[..open].contains("v1.1.0"),
        "指示文にタグ名を入れない"
    );
    assert!(!prompt.contains("<<<TEMPLATE>>>"), "{prompt}");
    assert_eq!(
        f.git(&["show", "--format=%s", "--name-only", "HEAD"]),
        "リポジトリ文書を保守する\n\nCHANGELOG.md\n"
    );
    assert_eq!(f.head(), f.git(&["rev-parse", "origin/main"]).trim());
    assert_eq!(f.state()["phase"], "complete");
}

#[test]
fn new_changelog_is_backfilled_from_tags_with_the_builtin_template() {
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Bypass,
        vec![Document::Changelog],
    )));
    f.hook("UserPromptSubmit");
    f.push_change("初版の機能");
    f.git(&["tag", "v0.1.0"]);
    f.push_change("次の機能");
    let created =
        "# Changelog\n\n## [Unreleased]\n\n- 次の機能\n\n## [0.1.0] - 2026-01-01\n\n- 初版の機能\n";
    f.writes(json!({f.changelog_path(): created}));
    assert_eq!(f.hook("Stop"), None);
    let prompt = f.prompt_text();
    assert!(
        prompt.contains("The CHANGELOG targets (`CHANGELOG.md`)"),
        "{prompt}"
    );
    assert!(
        prompt.contains(
            "create a version section for each tag in releases in the material, newest first"
        ),
        "{prompt}"
    );
    assert!(prompt.contains("<<<TEMPLATE>>>\n# Changelog"), "{prompt}");
    assert!(
        !prompt.contains("Write an entry only for a behavior change you have verified"),
        "新規作成には入れない: {prompt}"
    );
    assert!(
        prompt.contains("\"releases\":[{\"tag\":\"v0.1.0\""),
        "{prompt}"
    );
    assert_eq!(
        f.git(&["show", "--format=", "--name-only", "HEAD"]),
        "CHANGELOG.md\n"
    );
}

#[test]
fn no_active_kind_never_starts_a_worker_even_when_every_push_is_due_or_forced() {
    let mut config = changelog_config(Permission::Restricted, vec![Document::Changelog]);
    config
        .kinds
        .entry("changelog".into())
        .or_default()
        .create_if_missing = Some(false);
    let f = Fixture::with_config(Some(config.clone()));
    f.hook("UserPromptSubmit");
    let before = f.cursor().unwrap();
    f.push_change("nothing to maintain");
    let pushed = f.head();
    assert_eq!(f.hook("Stop"), None);
    assert!(
        !f.base.join("prompt.json").exists(),
        "worker を起動してはならない"
    );
    let after = f.cursor().unwrap();
    assert_ne!(after, before);
    assert_eq!(after.1, pushed);
    assert!(f.kind_runs().is_empty(), "{:?}", f.kind_run_ids());
    let options = MaintenanceOptions {
        documents: config.defaults.documents.clone(),
        exclude: config::effective_exclude(&[]),
        worker: config.worker.clone(),
        kinds: scriptura::kinds::resolve_kinds(&config, &config.defaults.documents),
        deadline: None,
        changelog_site: false,
    };
    assert_eq!(run_now(&f.root, options).unwrap(), None);
    assert!(!f.base.join("prompt.json").exists());
    assert!(f.kind_runs().is_empty());
    assert_eq!(f.head(), pushed);
}

#[test]
fn no_document_to_maintain_advances_without_a_worker_or_kind_runs() {
    let mut config = all_push_config();
    config.defaults.documents = vec![Document::Design];
    config
        .kinds
        .entry("design".into())
        .or_default()
        .create_if_missing = Some(false);
    let f = Fixture::with_config(Some(config));
    f.hook("UserPromptSubmit");
    fs::remove_file(f.root.join("DESIGN.md")).unwrap();
    f.git(&["add", "-A"]);
    f.git(&["commit", "-m", "remove design"]);
    f.git(&["push"]);
    let removed = f.head();
    f.writes(json!({}));
    assert_eq!(f.hook("Stop"), None);
    assert!(f.base.join("prompt.json").exists());
    assert_eq!(f.kind_runs()["design"].last_commit, removed);
    fs::remove_file(f.base.join("prompt.json")).unwrap();
    f.push_change("no design anywhere");
    let pushed = f.head();
    assert_eq!(f.hook("Stop"), None);
    assert!(
        !f.base.join("prompt.json").exists(),
        "worker を起動してはならない"
    );
    assert_eq!(f.cursor().unwrap().1, pushed);
    assert_eq!(
        f.kind_runs()["design"].last_commit,
        removed,
        "記録を更新しない"
    );
}

#[test]
fn resumed_publication_uses_the_recorded_kinds_for_the_prompt_and_records_them() {
    let config = kinds_config(|c| arch(c).timing = timing(config::When::Push, &["src/**"], None));
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("docs/ARCHITECTURE.md", "# 構成");
    f.hook("UserPromptSubmit");
    f.push_change("readme only is due");
    f.writes(json!({}));
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.state()["kinds"], json!(["readme"]));
    f.commit_push_file("src/lib.rs", "fn main() {}");
    let mut state = f.checkpoint("worker_failed");
    for name in ["AGENTS.md", "DESIGN.md"] {
        state["before"].as_object_mut().unwrap().remove(name);
    }
    state["after"] = state["before"].clone();
    state["kinds"] = json!(["readme"]);
    f.save(&mut state);
    fs::remove_file(f.base.join("prompt.json")).unwrap();
    let pushed = f.head();
    f.writes(json!({f.root.join("README.md").to_str().unwrap(): "readme v2"}));
    assert_eq!(f.hook("Stop"), None);
    let prompt = f.prompt_text();
    assert!(prompt.contains("README.md"), "{prompt}");
    assert!(
        !prompt.contains("architecture") && !prompt.contains("ARCHITECTURE"),
        "修正前はプロンプトだけ全種類分になっていた: {prompt}"
    );
    assert_eq!(
        f.git(&["show", "--format=", "--name-only", "HEAD"]),
        "README.md\n"
    );
    assert_eq!(f.kind_runs()["readme"].last_commit, pushed);
    assert!(!f.kind_runs().contains_key("architecture"));
}

#[test]
fn ignored_changelog_holds_before_starting_the_worker() {
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Restricted,
        vec![Document::Readme, Document::Changelog],
    )));
    f.commit_push_file(".gitignore", "CHANGELOG.md\n");
    fs::write(f.root.join("CHANGELOG.md"), KAC_CHANGELOG).unwrap();
    f.hook("UserPromptSubmit");
    let before = f.cursor().unwrap();
    f.push_change("ignored changelog");
    let head = f.head();
    let message = f.hook("Stop").expect("見送りの理由が返る");
    assert!(
        message.contains("CHANGELOG.md") && message.contains("追跡されていない"),
        "{message}"
    );
    assert!(
        !f.base.join("prompt.json").exists(),
        "worker を起動してはならない"
    );
    assert_eq!(f.cursor().unwrap(), before, "位置を進めない");
    assert_eq!(f.head(), head);
    assert!(f.kind_runs().is_empty());
    f.commit_push_file(".gitignore", "");
    f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
    f.writes(json!({}));
    assert_eq!(f.hook("Stop"), None);
    assert!(f.base.join("prompt.json").exists());
}

#[test]
fn interrupted_resume_keeps_the_recorded_kinds() {
    let config = kinds_config(|c| arch(c).timing = timing(config::When::Push, &["src/**"], None));
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("docs/ARCHITECTURE.md", "# 構成");
    f.hook("UserPromptSubmit");
    f.commit_push_file("src/lib.rs", "fn main() {}");
    let mut state = f.checkpoint("interrupted_recovered");
    for name in ["AGENTS.md", "DESIGN.md"] {
        state["before"].as_object_mut().unwrap().remove(name);
    }
    state["after"] = state["before"].clone();
    state["kinds"] = json!(["readme"]);
    f.save(&mut state);
    f.writes(json!({f.root.join("README.md").to_str().unwrap(): "readme v3"}));
    assert_eq!(f.hook("Stop"), None);
    let prompt = f.prompt_text();
    assert!(
        prompt.contains("README.md") && !prompt.contains("ARCHITECTURE"),
        "{prompt}"
    );
    assert_eq!(f.state()["kinds"], json!(["readme"]));
    assert!(f.state()["before"].get("docs/ARCHITECTURE.md").is_none());
    assert!(!f.kind_runs().contains_key("architecture"));
}

#[test]
fn changelog_created_by_an_unfinished_run_is_committed_on_resume() {
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Restricted,
        vec![Document::Readme, Document::Changelog],
    )));
    f.hook("UserPromptSubmit");
    f.push_change("create changelog");
    let mut state = f.checkpoint("ready");
    fs::write(
        f.root.join("CHANGELOG.md"),
        "# Changelog\n\n## [Unreleased]\n",
    )
    .unwrap();
    state["before"]["CHANGELOG.md"] = Value::Null;
    state["after"] = state["before"].clone();
    state["after"]["CHANGELOG.md"] = json!(document_hash(&f.root, "CHANGELOG.md").unwrap());
    state["kinds"] = json!(["readme", "changelog"]);
    f.save(&mut state);
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(
        f.git(&["show", "--format=", "--name-only", "HEAD"]),
        "CHANGELOG.md\n"
    );
    assert_eq!(f.state()["phase"], "complete");
}

#[test]
fn untracked_but_not_ignored_changelog_does_not_hold_other_kinds() {
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Restricted,
        vec![Document::Readme, Document::Changelog],
    )));
    f.hook("UserPromptSubmit");
    fs::write(f.root.join("CHANGELOG.md"), KAC_CHANGELOG).unwrap();
    f.push_change("untracked changelog");
    f.writes(json!({f.root.join("README.md").to_str().unwrap(): "readme v2"}));
    let message = f.hook("Stop");
    assert!(
        message
            .as_deref()
            .is_none_or(|m| !m.contains("追跡されていない")),
        "{message:?}"
    );
    assert!(f.base.join("prompt.json").exists(), "{message:?}");
}

impl Fixture {
    /// 保守履歴（古い順）。DB・表が無ければ空（読み取り専用で開く公開 API）。
    fn runs(&self) -> Vec<scriptura::runlog::Row> {
        let mut rows = scriptura::runlog::load(None, None, 1000).rows;
        rows.reverse();
        rows
    }
}

fn agents_path(f: &Fixture) -> String {
    f.root.join("AGENTS.md").to_str().unwrap().to_owned()
}

#[test]
fn committed_and_unchanged_runs_are_recorded_and_later_hooks_add_no_rows() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    assert!(f.runs().is_empty());
    f.push_change("one");
    let pushed = f.head();
    f.writes(json!({agents_path(&f): "a\nb\nc\n"}));
    assert_eq!(f.hook("Stop"), None);
    let maintenance_commit = f.head();
    assert_ne!(maintenance_commit, pushed);
    let runs = f.runs();
    assert_eq!(runs.len(), 1, "{runs:?}");
    let r = &runs[0];
    assert_eq!((r.run.outcome.as_str(), r.attempts), ("committed", 1));
    assert_eq!(r.run.origin.as_str(), "hook");
    assert_eq!(r.run.target_commit, pushed);
    assert_eq!(r.run.result_commit, maintenance_commit);
    assert!(!r.run.base_commit.is_empty());
    assert_eq!(
        r.run.detail.documents,
        vec![scriptura::runlog::DocChange {
            path: "AGENTS.md".into(),
            added: 3,
            removed: 1
        }]
    );
    assert!(r.run.detail.kinds.contains(&"agents".to_string()));
    assert!(r.run.finished_at >= r.run.started_at && r.run.started_at > 0.0);
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.runs().len(), 1);
    unsafe { env::remove_var("HOOK_STUB_WRITES") };
    f.push_change("two");
    let pushed2 = f.head();
    assert_eq!(f.hook("Stop"), None);
    let runs = f.runs();
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_eq!(runs[1].run.outcome, "unchanged");
    assert_eq!(runs[1].run.result_commit, "");
    assert_eq!(runs[1].run.target_commit, pushed2);
    assert!(runs[1].run.detail.documents.is_empty());
    let db = Connection::open(state_db_path()).unwrap();
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, STATE_SCHEMA_VERSION);
    assert_eq!(STATE_SCHEMA_VERSION, 1);
}

#[test]
fn runs_that_never_start_the_worker_are_not_recorded() {
    let mut config = all_push_config();
    for id in ["agents", "design", "readme"] {
        set_timing(
            &mut config,
            id,
            timing(config::When::Push, &["src/**"], None),
        );
    }
    let f = Fixture::with_config(Some(config));
    f.hook("UserPromptSubmit");
    f.push_change("no source change");
    assert_eq!(f.hook("Stop"), None);
    assert!(
        !f.base.join("prompt.json").exists(),
        "worker を起動してはならない"
    );
    assert!(f.runs().is_empty());
}

#[test]
fn repeated_failed_runs_are_merged_into_one_row_with_attempts() {
    let f = Fixture::with_config(Some(all_push_config()));
    f.hook("UserPromptSubmit");
    f.push_change("worker fails");
    unsafe { env::set_var("HOOK_STUB_EXIT", "9") };
    assert!(f.hook("Stop").is_some());
    let runs = f.runs();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(
        (runs[0].run.outcome.as_str(), runs[0].attempts),
        ("failed", 1)
    );
    assert!(f.hook("Stop").is_some());
    let runs = f.runs();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].attempts, 2);
    assert!(runs[0].run.finished_at >= runs[0].run.started_at);
}

#[test]
fn push_failure_is_recorded_then_merged_and_the_resumed_push_is_committed() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("new");
    f.stub_git();
    f.writes(json!({agents_path(&f): "changed"}));
    unsafe { env::set_var("HOOK_GIT_FAIL_PUSH", "1") };
    assert!(f.hook("Stop").unwrap().contains("push"));
    let commit = f.git(&["rev-parse", "HEAD"]).trim().to_owned();
    let runs = f.runs();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].run.outcome, "failed");
    assert_eq!(runs[0].run.result_commit, commit);
    assert!(f.hook("Stop").unwrap().contains("push"));
    let runs = f.runs();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].attempts, 2);
    unsafe {
        env::remove_var("HOOK_GIT_FAIL_PUSH");
        env::set_var("HOOK_STUB_EXIT", "9");
    }
    assert_eq!(f.hook("Stop"), None);
    let runs = f.runs();
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_eq!(runs[1].run.outcome, "committed");
    assert_eq!(runs[1].run.result_commit, commit);
}

#[test]
fn resumed_push_after_a_newer_push_records_the_original_target() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    let original = f.head();
    f.stub_git();
    f.writes(json!({agents_path(&f): "changed"}));
    unsafe { env::set_var("HOOK_GIT_FAIL_PUSH", "1") };
    assert!(f.hook("Stop").unwrap().contains("push"));
    let state = f.state();
    assert_eq!(state["phase"], "push_pending");
    let commit = state["commit"].as_str().unwrap().to_owned();
    assert_eq!(state["head"], original.as_str());
    unsafe { env::remove_var("HOOK_GIT_FAIL_PUSH") };
    f.git(&["push"]);
    f.push_change("two");
    let newer = f.head();
    assert_ne!(newer, original);
    unsafe { env::set_var("HOOK_STUB_EXIT", "9") };
    f.hook("Stop");
    let runs = f.runs();
    let resumed = runs
        .iter()
        .find(|r| r.run.outcome == "committed")
        .unwrap_or_else(|| panic!("{runs:?}"));
    assert_eq!(resumed.run.result_commit, commit);
    assert_eq!(resumed.run.target_commit, original);
}

#[test]
fn a_broken_runlog_table_never_fails_the_maintenance() {
    let f = Fixture::new();
    let path = state_db_path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE maintenance_runs (x TEXT);")
        .unwrap();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    let pushed = f.head();
    f.writes(json!({agents_path(&f): "changed"}));
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.cursor().unwrap().1, pushed);
    assert!(f.runs().is_empty());
}

#[test]
fn runlog_keeps_the_newest_200_per_repository_and_2000_overall() {
    let _f = Fixture::new();
    let db = open_state_db().unwrap();
    db.execute_batch("PRAGMA synchronous=OFF; PRAGMA journal_mode=MEMORY;")
        .unwrap();
    let run = |repo: &str, i: usize| scriptura::runlog::Run {
        repo_root: repo.into(),
        started_at: 1.0,
        finished_at: 1.0,
        origin: "hook".into(),
        target_commit: format!("{i:040x}"),
        outcome: "unchanged".into(),
        ..Default::default()
    };
    let count = |repo: Option<&str>| -> i64 {
        match repo {
            Some(r) => db
                .query_row(
                    "SELECT count(*) FROM maintenance_runs WHERE repo_root=?1",
                    [r],
                    |row| row.get(0),
                )
                .unwrap(),
            None => db
                .query_row("SELECT count(*) FROM maintenance_runs", [], |row| {
                    row.get(0)
                })
                .unwrap(),
        }
    };
    for i in 0..201 {
        scriptura::runlog::record(&db, &run("r0", i)).unwrap();
    }
    assert_eq!(count(Some("r0")), 200);
    let oldest: String = db
        .query_row(
            "SELECT target_commit FROM maintenance_runs WHERE repo_root='r0' ORDER BY id LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(oldest, format!("{:040x}", 1));
    for repo in 1..12 {
        for i in 0..200 {
            scriptura::runlog::record(&db, &run(&format!("r{repo}"), i)).unwrap();
        }
    }
    assert_eq!(count(None), 2000);
    assert_eq!(count(Some("r11")), 200);
    let mut failed = run("r11", 7);
    failed.outcome = "failed".into();
    failed.message = Some("first".into());
    scriptura::runlog::record(&db, &failed).unwrap();
    failed.message = Some("second".into());
    scriptura::runlog::record(&db, &failed).unwrap();
    let rows = scriptura::runlog::load_from(&db, Some("r11"), None, 2)
        .unwrap()
        .rows;
    assert_eq!(
        (rows[0].run.outcome.as_str(), rows[0].attempts),
        ("failed", 2)
    );
    assert_eq!(rows[0].run.message.as_deref(), Some("second"));
    assert_eq!(rows[1].run.outcome, "unchanged");
    let mut long = run("r11", 8);
    long.outcome = "rejected".into();
    long.message = Some("あ".repeat(3000));
    scriptura::runlog::record(&db, &long).unwrap();
    let top = scriptura::runlog::load_from(&db, Some("r11"), None, 1)
        .unwrap()
        .rows;
    assert_eq!(top[0].run.message.as_ref().unwrap().chars().count(), 2000);
}

#[test]
fn run_now_is_recorded_with_the_run_now_origin() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("recorded");
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.runs().len(), 1);
    f.writes(json!({f.root.join("DESIGN.md").to_str().unwrap(): "forced"}));
    assert_eq!(
        run_now(&f.root, MaintenanceOptions::default()).unwrap(),
        None
    );
    let runs = f.runs();
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_eq!(runs[0].run.origin, "hook");
    assert_eq!(runs[1].run.origin, "run_now");
    assert_eq!(runs[1].run.outcome, "committed");
}

impl Fixture {
    /// worker の起動回数（スタブが数える）。
    fn worker_runs(&self) -> usize {
        fs::read_to_string(self.base.join("prompt.runs"))
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(0)
    }
    /// n 回目（1 始まり）の worker のプロンプト。
    fn prompt_of_run(&self, n: usize) -> String {
        let raw = fs::read(self.base.join(format!("prompt.json.{n}"))).unwrap();
        let v: Value = serde_json::from_slice(&raw).unwrap();
        v["prompt"].as_str().unwrap().to_owned()
    }
    fn readme_path(&self) -> String {
        self.root.join("README.md").to_str().unwrap().to_owned()
    }
}

fn readme_limit_config(permission: Permission, max_chars: u64) -> Config {
    let mut config = all_push_config();
    config.worker.permission = permission;
    config.defaults.documents = vec![Document::Readme];
    config.kinds.insert(
        "readme".into(),
        config::KindSettings {
            max_chars: Some(max_chars),
            allow_split: Some(true),
            ..Default::default()
        },
    );
    config
}

#[test]
fn a_rerun_with_numbers_fixes_a_limit_violation_and_commits_without_a_warning() {
    let config = kinds_config(|c| arch(c).max_chars = Some(10));
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("docs/ARCHITECTURE.md", "short");
    f.hook("UserPromptSubmit");
    f.push_change("limit");
    let head = f.head();
    f.writes(json!([
        {f.arch_path(): "x".repeat(20)},
        {f.arch_path(): "x".repeat(8)},
    ]));
    assert_eq!(f.hook("Stop"), None, "警告なしで完了するはず");
    assert_eq!(f.worker_runs(), 2);
    let second = f.prompt_of_run(2);
    assert!(
        second.contains("docs/ARCHITECTURE.md: currently 20 characters, but at most 10")
            && second.contains("Remove at least 10 characters")
            && second.contains("Fix only these violations"),
        "{second}"
    );
    assert_ne!(f.head(), head);
    assert_eq!(
        fs::read_to_string(f.root.join("docs/ARCHITECTURE.md")).unwrap(),
        "x".repeat(8)
    );
    let state = f.state();
    assert_eq!(state["phase"], "complete");
    assert_eq!(state["fixups"], 1);
    assert!(state.get("limit_warning").is_none());
    assert!(!f.kind_runs().is_empty());
    let last = f.runs().pop().unwrap().run;
    assert_eq!(
        (last.outcome.as_str(), last.detail.fixups),
        ("committed", 1)
    );
}

#[test]
fn a_violation_that_survives_the_reruns_is_committed_with_a_warning() {
    for permission in [Permission::Bypass, Permission::Restricted] {
        let config = kinds_config(|c| {
            c.worker.permission = permission;
            arch(c).max_chars = Some(10);
        });
        let f = Fixture::with_config(Some(config));
        f.commit_push_file("docs/ARCHITECTURE.md", "short");
        f.hook("UserPromptSubmit");
        f.push_change("limit");
        let head = f.head();
        f.writes(json!({f.arch_path(): "x".repeat(20)}));
        let message = f.hook("Stop").expect("警告の通知があるはず");
        assert!(
            message.contains("上限") && message.contains("docs/ARCHITECTURE.md"),
            "{permission:?}: {message}"
        );
        assert_eq!(f.worker_runs(), 3, "{permission:?}");
        assert_ne!(f.head(), head, "{permission:?}");
        assert_eq!(f.git(&["rev-parse", "origin/main"]).trim(), f.head());
        let state = f.state();
        assert_eq!(state["phase"], "complete", "{permission:?}");
        assert!(state["warning"].as_str().unwrap().contains("上限"));
        assert_eq!(state["fixups"], 2);
        assert!(!f.kind_runs().is_empty(), "{permission:?}");
        let last = f.runs().pop().unwrap().run;
        assert_eq!(last.outcome, "committed", "{permission:?}");
        assert!(last.message.unwrap().contains("上限"));
        assert_eq!(last.detail.fixups, 2);
        f.push_change("next");
        f.writes(json!({f.arch_path(): "x".repeat(9)}));
        assert_eq!(f.hook("Stop"), None, "{permission:?}");
    }
}

#[test]
fn an_unverifiable_kind_document_is_a_hard_violation_and_the_output_is_discarded() {
    let mut config = kinds_config(|_| {});
    config.kinds.insert(
        "readme".into(),
        config::KindSettings {
            max_chars: Some(5),
            allow_split: Some(true),
            ..Default::default()
        },
    );
    let f = Fixture::with_config(Some(config.clone()));
    let mut state = f.checkpoint("ready");
    fs::write(f.root.join("README.md"), [0xff_u8, 0xfe, 0xfd, 0xfc]).unwrap();
    state["after"]["README.md"] = json!(document_hash(&f.root, "README.md").unwrap());
    f.save(&mut state);
    let head = f.git(&["rev-parse", "HEAD"]);
    let options = MaintenanceOptions {
        documents: vec![Document::Readme],
        kinds: scriptura::kinds::resolve_kinds(&config, &[Document::Readme]),
        ..options_with(Permission::Bypass)
    };
    assert_eq!(
        maintain_and_publish_with(
            &f.root,
            "",
            &[f.root.join("README.md")],
            Some("fixture"),
            std::slice::from_ref(&f.root),
            &options,
        ),
        None
    );
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head, "commit しない");
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "readme"
    );
    let state = f.state();
    assert_eq!(state["phase"], "complete");
    assert!(state["error"].is_null());
    assert!(state["discarded"].as_str().unwrap().contains("README.md"));
    assert!(state.get("limit_warning").is_none());
}

#[test]
fn a_document_already_over_its_limit_is_fixed_even_if_the_worker_did_not_touch_it() {
    let config = readme_limit_config(Permission::Bypass, 20);
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("README.md", &"r".repeat(100));
    f.hook("UserPromptSubmit");
    f.push_change("later");
    f.writes(json!([{}, {f.readme_path(): "short"}]));
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.worker_runs(), 2);
    assert!(
        f.prompt_of_run(2)
            .contains("README.md: currently 100 characters"),
        "{}",
        f.prompt_of_run(2)
    );
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "short"
    );
}

#[test]
fn split_files_are_allowed_committed_and_checked_per_file() {
    let config = readme_limit_config(Permission::Restricted, 40);
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("README.md", "# 題\n## 概要\n本文\n");
    f.hook("UserPromptSubmit");
    f.push_change("later");
    let head = f.head();
    f.writes(json!([
        {f.readme_path(): format!("# 題\n## 概要\n{}", "r".repeat(60))},
        {
            f.readme_path(): "# 題\n[使い方](docs/readme/usage.md)\n",
            f.split_path("usage.md"): "詳細な説明".repeat(5),
        },
    ]));
    assert_eq!(f.hook("Stop"), None);
    assert_ne!(f.head(), head);
    let files = f.head_files();
    assert!(
        files.contains(&"README.md".to_string())
            && files.contains(&"docs/readme/usage.md".to_string()),
        "{files:?}"
    );
    assert!(
        f.allowed_rules()
            .contains(&"Edit(./docs/readme/*.md)".to_string()),
        "{:?}",
        f.allowed_rules()
    );
    let first = f.prompt_of_run(1);
    assert!(
        first.contains(r#"[{"dir":"docs/readme","max_new_files":20}]"#),
        "{first}"
    );
    let second = f.prompt_of_run(2);
    assert!(
        second.contains("at most 20 new files directly under `docs/readme/`"),
        "{second}"
    );
    let state = f.state();
    assert_eq!(state["phase"], "complete");
    assert_eq!(state["split_dirs"][0]["dir"], "docs/readme");
    assert_eq!(state["split_dirs"][0]["granted"], true);
    assert!(
        state["before"]
            .as_object()
            .unwrap()
            .get("docs/readme/usage.md")
            .is_some_and(Value::is_null),
        "{state}"
    );
}

#[test]
fn an_unlinked_split_file_triggers_a_fixup_and_then_only_a_warning() {
    let f = Fixture::split_fixture(Permission::Restricted);
    let head = f.head();
    f.writes(json!([
        {
            f.readme_path(): "# 題\n## 概要\n本文を更新\n",
            f.split_path("usage.md"): "詳細な説明",
        },
        {f.readme_path(): "# 題\n## 概要\n追い修正 1\n"},
        {f.readme_path(): "# 題\n## 概要\n追い修正 2\n"},
    ]));
    let reply = f.hook("Stop").unwrap_or_default();
    assert!(reply.contains("案内がありません"), "{reply}");
    let second = f.prompt_of_run(2);
    assert!(
        second.contains("README.md: it does not link to `docs/readme/usage.md`"),
        "{second}"
    );
    let state = f.state();
    assert_eq!(state["phase"], "complete", "{state}");
    assert_ne!(f.head(), head);
    let warning = state["limit_warning"].as_str().unwrap();
    assert!(
        warning.contains("docs/readme/usage.md") && warning.contains("案内がありません"),
        "{warning}"
    );
}

impl Fixture {
    fn split_path(&self, name: &str) -> String {
        self.root
            .join("docs/readme")
            .join(name)
            .to_str()
            .unwrap()
            .to_owned()
    }
    /// 分割先を持つ README を push した直後の環境。
    fn split_fixture(permission: Permission) -> Fixture {
        let f = Fixture::with_config(Some(readme_limit_config(permission, 1000)));
        f.commit_push_file("README.md", "# 題\n## 概要\n本文\n");
        f.hook("UserPromptSubmit");
        f.push_change("later");
        f
    }
    fn has_split_rule(&self) -> bool {
        self.allowed_rules()
            .contains(&"Edit(./docs/readme/*.md)".to_string())
    }
    fn violation_paths(&self) -> Vec<String> {
        let mut paths: Vec<String> = self.state()["violation"]
            .as_object()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        paths.sort();
        paths
    }
    /// 違反の直後: 変更が残る間は worker を起動せず、`resolve` で消すか変えると再実行して完了する。
    fn assert_blocked_until_changed(&self, resolve: impl FnOnce()) {
        let head = self.head();
        let rejected = self.violation_paths();
        self.writes(json!({}));
        for _ in 0..2 {
            let message = self.hook("Stop").expect("違反が残る通知があるはず");
            assert!(message.contains("前回"), "{message}");
            for path in &rejected {
                assert!(message.contains(path.as_str()), "{message}");
            }
        }
        assert_eq!(self.worker_runs(), 1, "残っている間は再実行しない");
        assert_eq!(self.state()["phase"], "worker_failed");
        assert_eq!(self.head(), head);
        resolve();
        self.writes(json!({self.readme_path(): "再実行"}));
        assert_eq!(self.hook("Stop"), None);
        assert_eq!(self.worker_runs(), 2, "消すか変えると再実行する");
        assert_eq!(self.state()["phase"], "complete");
        assert_eq!(self.head_files(), vec!["README.md".to_string()]);
    }
}

#[test]
fn a_badly_named_split_file_is_a_violation_in_every_permission_mode_until_removed() {
    for permission in [Permission::Bypass, Permission::Restricted] {
        let f = Fixture::split_fixture(permission);
        let head = f.head();
        let bad = f.split_path("section-01.md");
        f.writes(json!({f.readme_path(): "partial", bad.as_str(): "番号だけの名前"}));
        let message = f.hook("Stop").expect("名前の違反で失敗するはず");
        assert!(
            message.contains("docs/readme/section-01.md") && message.contains("消す"),
            "{permission:?}: {message}"
        );
        assert!(!message.contains("許可文書以外"), "{message}");
        assert_eq!(f.violation_paths(), ["docs/readme/section-01.md"]);
        assert_eq!(f.head(), head, "commit しない");
        assert_eq!(f.state()["phase"], "worker_failed");
        assert!(std::path::Path::new(&bad).exists(), "自動では消さない");
        f.assert_blocked_until_changed(|| fs::remove_file(&bad).unwrap());
    }
}

#[test]
fn a_split_subfolder_is_one_violation_and_out_of_scope_changes_are_still_reported() {
    let f = Fixture::split_fixture(Permission::Restricted);
    let nested = f.root.join("docs/readme/sub/topic-x.md");
    f.writes(json!({
        nested.to_str().unwrap(): "サブフォルダー",
        f.root.join("outside.txt").to_str().unwrap(): "範囲外",
    }));
    let message = f.hook("Stop").expect("違反で失敗するはず");
    assert!(
        message.contains("docs/readme/sub")
            && message.contains("outside.txt")
            && message.contains("許可文書以外")
            && !message.contains("topic-x.md"),
        "{message}"
    );
    assert_eq!(f.violation_paths(), ["docs/readme/sub", "outside.txt"]);
    f.assert_blocked_until_changed(|| {
        fs::remove_dir_all(f.root.join("docs/readme/sub")).unwrap();
        fs::remove_file(f.root.join("outside.txt")).unwrap();
    });
}

#[test]
fn an_ignored_split_dir_allows_no_new_files_and_resumes_once_they_are_removed_or_edited() {
    for permission in [Permission::Bypass, Permission::Restricted] {
        let f = Fixture::with_config(Some(readme_limit_config(permission, 1000)));
        f.commit_push_file(".gitignore", "docs/readme/\n");
        f.hook("UserPromptSubmit");
        f.push_change("later");
        let new_file = f.split_path("usage.md");
        f.writes(json!({new_file.as_str(): "無視対象"}));
        let message = f.hook("Stop").expect("違反で失敗するはず");
        assert!(message.contains("docs/readme/usage.md"), "{message}");
        assert_eq!(f.state()["split_dirs"][0]["granted"], false);
        if permission == Permission::Restricted {
            assert!(!f.has_split_rule(), "{:?}", f.allowed_rules());
        }
        f.assert_blocked_until_changed(|| match permission {
            Permission::Bypass => fs::remove_file(&new_file).unwrap(),
            Permission::Restricted => fs::write(&new_file, "利用者が書き換えた").unwrap(),
        });
    }
}

#[test]
fn a_new_split_file_matching_an_ignore_pattern_is_rejected() {
    let f = Fixture::with_config(Some(readme_limit_config(Permission::Bypass, 1000)));
    f.commit_push_file(".gitignore", "*-api.md\n");
    f.hook("UserPromptSubmit");
    f.push_change("later");
    let head = f.head();
    f.writes(json!({f.split_path("web-api.md"): "無視される名前"}));
    let message = f.hook("Stop").expect("違反で失敗するはず");
    assert!(message.contains("docs/readme/web-api.md"), "{message}");
    assert_eq!(f.head(), head);
    assert_eq!(f.state()["phase"], "worker_failed");
}

#[test]
fn an_untracked_markdown_in_the_split_dir_stops_new_files() {
    let f = Fixture::split_fixture(Permission::Restricted);
    let draft = f.split_path("draft-plan.md");
    fs::create_dir_all(f.root.join("docs/readme")).unwrap();
    fs::write(&draft, "利用者の下書き").unwrap();
    let head = f.head();
    f.writes(json!({f.split_path("usage.md"): "新規"}));
    let message = f.hook("Stop").expect("違反で失敗するはず");
    assert!(
        message.contains("docs/readme/usage.md") && !message.contains("draft-plan.md"),
        "{message}"
    );
    assert!(!f.has_split_rule(), "{:?}", f.allowed_rules());
    assert!(!f.prompt_text().contains("max_new_files"));
    assert_eq!(f.head(), head);
    assert_eq!(fs::read_to_string(&draft).unwrap(), "利用者の下書き");
}

#[test]
fn new_split_files_beyond_the_limit_are_rejected() {
    let f = Fixture::with_config(Some(readme_limit_config(Permission::Restricted, 1000)));
    fs::create_dir_all(f.root.join("docs/readme")).unwrap();
    for letter in 'a'..='s' {
        fs::write(f.split_path(&format!("guide-{letter}.md")), "既存").unwrap();
    }
    f.git(&["add", "docs/readme"]);
    f.git(&["commit", "-m", "19 files"]);
    f.git(&["push"]);
    f.hook("UserPromptSubmit");
    f.push_change("later");
    let head = f.head();
    f.writes(json!({
        f.split_path("testing.md"): "20 件目",
        f.split_path("usage.md"): "21 件目",
    }));
    let message = f.hook("Stop").expect("件数超過で失敗するはず");
    assert!(
        message.contains("docs/readme/usage.md") && !message.contains("testing.md"),
        "{message}"
    );
    assert!(f.prompt_text().contains(r#""max_new_files":1}"#));
    assert!(f.has_split_rule(), "{:?}", f.allowed_rules());
    assert_eq!(f.violation_paths(), ["docs/readme/usage.md"]);
    assert!(f.state()["before"].get("docs/readme/testing.md").is_some());
    assert_eq!(f.head(), head);
}

#[test]
fn files_created_by_a_failed_worker_are_recorded_and_discarded_at_the_next_push() {
    let f = Fixture::split_fixture(Permission::Bypass);
    let new_file = f.split_path("usage.md");
    f.writes(json!({f.readme_path(): "partial", new_file.as_str(): "partial"}));
    unsafe { env::set_var("HOOK_STUB_EXIT", "1") };
    assert!(f.hook("Stop").is_some());
    let state = f.state();
    assert_eq!(state["phase"], "worker_failed");
    assert!(
        state["before"]
            .as_object()
            .unwrap()
            .get("docs/readme/usage.md")
            .is_some_and(Value::is_null),
        "{state}"
    );
    assert!(
        state["after"]["docs/readme/usage.md"].is_string(),
        "{state}"
    );
    unsafe { env::remove_var("HOOK_STUB_EXIT") };
    f.push_change("next");
    f.writes(json!({f.readme_path(): "次の保守"}));
    f.hook("Stop");
    assert_eq!(f.worker_runs(), 2);
    assert!(!std::path::Path::new(&new_file).exists(), "破棄で消える");
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.state()["split_dirs"][0]["granted"], true);
    assert_eq!(f.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_file_the_user_adds_before_a_retry_is_not_treated_as_the_workers() {
    let f = Fixture::split_fixture(Permission::Restricted);
    unsafe { env::set_var("HOOK_STUB_EXIT", "1") };
    assert!(f.hook("Stop").is_some());
    assert!(f.has_split_rule());
    unsafe { env::remove_var("HOOK_STUB_EXIT") };
    let mine = f.split_path("user-guide.md");
    fs::create_dir_all(f.root.join("docs/readme")).unwrap();
    fs::write(&mine, "利用者のファイル").unwrap();
    f.writes(json!({f.readme_path(): "再試行"}));
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.worker_runs(), 2);
    assert!(!f.has_split_rule(), "{:?}", f.allowed_rules());
    assert_eq!(f.head_files(), vec!["README.md".to_string()]);
    assert_eq!(fs::read_to_string(&mine).unwrap(), "利用者のファイル");
    assert!(
        f.state()["before"]
            .get("docs/readme/user-guide.md")
            .is_none()
    );
}

#[test]
fn an_interruption_right_after_recording_a_split_file_recovers_without_deleting_it() {
    let f = Fixture::split_fixture(Permission::Bypass);
    let new_file = f.split_path("usage.md");
    f.writes(json!({new_file.as_str(): "作りかけ"}));
    unsafe { env::set_var("SCRIPTURA_TEST_FAIL_AFTER_SPLIT_SAVE", "1") };
    let message = f.hook("Stop").expect("中断の通知があるはず");
    assert!(message.contains("interrupted after recording"), "{message}");
    unsafe { env::remove_var("SCRIPTURA_TEST_FAIL_AFTER_SPLIT_SAVE") };
    let state = f.state();
    assert_eq!(state["phase"], "worker_running");
    for key in ["before", "after"] {
        assert!(
            state[key]
                .as_object()
                .unwrap()
                .get("docs/readme/usage.md")
                .is_some_and(Value::is_null),
            "{key}: {state}"
        );
    }
    fs::write(&new_file, "利用者が引き継いだ").unwrap();
    let mut recovered = state.clone();
    discard_interrupted_outputs(&f.root, &mut recovered, &f.head());
    assert_eq!(recovered, state);
    let mut state = state;
    state["phase"] = json!("interrupted_recovered");
    f.save(&mut state);
    f.writes(json!({f.readme_path(): "復旧後"}));
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.worker_runs(), 2);
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.head_files(), vec!["README.md".to_string()]);
    assert_eq!(fs::read_to_string(&new_file).unwrap(), "利用者が引き継いだ");
}

#[test]
fn a_split_dir_cleared_by_the_user_is_granted_again_on_retry() {
    let f = Fixture::split_fixture(Permission::Restricted);
    let draft = f.split_path("draft-plan.md");
    fs::create_dir_all(f.root.join("docs/readme")).unwrap();
    fs::write(&draft, "利用者の下書き").unwrap();
    unsafe { env::set_var("HOOK_STUB_EXIT", "1") };
    assert!(f.hook("Stop").is_some());
    assert_eq!(f.state()["split_dirs"][0]["granted"], false);
    unsafe { env::remove_var("HOOK_STUB_EXIT") };
    fs::remove_file(&draft).unwrap();
    f.writes(json!({
        f.readme_path(): "再試行 docs/readme/usage.md",
        f.split_path("usage.md"): "新規",
    }));
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.worker_runs(), 2);
    assert!(f.has_split_rule(), "{:?}", f.allowed_rules());
    assert_eq!(f.state()["split_dirs"][0]["granted"], true);
    assert!(f.head_files().contains(&"docs/readme/usage.md".to_string()));
}

#[cfg(windows)]
#[test]
fn a_timed_out_first_run_with_a_rejected_split_file_is_reverted_and_not_retried() {
    for permission in [Permission::Bypass, Permission::Restricted] {
        let f = Fixture::split_fixture(permission);
        short_worker_deadline(10);
        unsafe { env::set_var("HOOK_STUB_SLEEP_AFTER_WRITE", "1:60") };
        let head = f.head();
        let good = f.split_path("usage.md");
        let bad = f.split_path("section-01.md");
        f.writes(json!({
            f.readme_path(): "partial",
            good.as_str(): "partial",
            bad.as_str(): "partial",
        }));
        let message = f.hook("Stop").expect("失敗の通知があるはず");
        assert!(
            message.contains("戻しました") && message.contains("docs/readme/section-01.md"),
            "{permission:?}: {message}"
        );
        assert!(
            message.contains("次の push か「今すぐ保守」で再試行します")
                && message.contains("ファイルは自動で消しません")
                && !message.contains("消すと再実行します"),
            "{permission:?}: {message}"
        );
        assert_eq!(f.written_run(), "1");
        assert_eq!(
            fs::read_to_string(f.root.join("README.md")).unwrap(),
            "# 題\n## 概要\n本文\n"
        );
        assert!(!std::path::Path::new(&good).exists());
        assert!(std::path::Path::new(&bad).exists(), "自動では消さない");
        let state = f.state();
        assert_eq!(state["phase"], "worker_failed");
        assert_eq!(state["worker_timed_out"], true);
        assert_eq!(state["after"], state["before"]);
        assert_eq!(f.violation_paths(), ["docs/readme/section-01.md"]);
        fs::remove_file(&bad).unwrap();
        assert_eq!(f.hook("Stop"), None);
        assert_eq!(f.worker_runs(), 1);
        assert_eq!(f.head(), head);
        normal_worker_deadline();
    }
}

#[cfg(windows)]
#[test]
fn a_timed_out_fixup_with_a_rejected_split_file_is_reverted_and_not_committed() {
    let f = readme_over_limit_fixture(Permission::Bypass);
    short_worker_deadline(10);
    unsafe { env::set_var("HOOK_STUB_SLEEP_AFTER_WRITE", "2:60") };
    let head = f.head();
    let bad = f.split_path("section-01.md");
    let first = format!("# 題\n## 概要\n{}", "r".repeat(60));
    f.writes(json!([
        {f.readme_path(): first},
        {f.readme_path(): "p".repeat(80), bad.as_str(): "partial"},
    ]));
    let message = f.hook("Stop").expect("失敗の通知があるはず");
    assert!(
        message.contains("追い修正に残っていた時間")
            && message.contains("docs/readme/section-01.md"),
        "{message}"
    );
    assert!(
        message.contains("書きかけの変更は取り消しました")
            && message.contains("ファイルは自動で消しません")
            && !message.contains("直前の内容を使います")
            && !message.contains("消すと再実行します"),
        "{message}"
    );
    assert_eq!(f.written_run(), "2");
    assert_eq!(fs::read_to_string(f.root.join("README.md")).unwrap(), first);
    let state = f.state();
    assert_eq!(state["phase"], "worker_failed");
    assert_eq!(state["worker_timed_out"], true);
    fs::remove_file(&bad).unwrap();
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.worker_runs(), 2);
    assert_eq!(f.head(), head, "commit しない");
    normal_worker_deadline();
    f.push_change("next");
    f.writes(json!({f.readme_path(): "次の保守"}));
    let message = f.hook("Stop").expect("破棄の通知があるはず");
    assert!(message.contains("前回の保守の出力を破棄"), "{message}");
    assert_eq!(f.worker_runs(), 3);
    assert_eq!(f.state()["phase"], "complete");
}

#[test]
fn a_large_agents_file_is_committed_when_no_limit_is_set() {
    let f = Fixture::with_config(Some(all_push_config()));
    f.hook("UserPromptSubmit");
    f.push_change("big agents");
    let head = f.head();
    f.writes(json!({agents_path(&f): "a".repeat(40_000)}));
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.worker_runs(), 1);
    let prompt = f.prompt_of_run(1);
    let hidden_limit = (30 * 1000).to_string();
    assert!(
        !prompt.contains(&hidden_limit) && !prompt.contains("30,000"),
        "{prompt}"
    );
    assert_ne!(f.head(), head, "commit される");
    assert_eq!(
        fs::read_to_string(f.root.join("AGENTS.md")).unwrap().len(),
        40_000
    );
    let state = f.state();
    assert_eq!(state["phase"], "complete");
    assert!(state["error"].is_null());
    assert!(state["discarded"].is_null(), "{state}");
    assert_eq!(
        f.git(&["rev-parse", "HEAD"]),
        f.git(&["rev-parse", "origin/main"])
    );
}

#[test]
fn a_discard_leaves_an_lf_file_clean_even_when_autocrlf_converts_the_restore() {
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Bypass,
        vec![Document::Changelog],
    )));
    f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
    f.hook("UserPromptSubmit");
    f.push_change("autocrlf");
    f.git(&["config", "core.autocrlf", "true"]);
    f.writes(json!({f.changelog_path(): KAC_CHANGELOG.replace("- 初版", "- 初版!")}));
    let message = f.hook("Stop").expect("破棄の通知があるはず");
    assert!(message.contains("破棄"), "{message}");
    assert!(!message.contains("戻していないパス"), "{message}");
    assert_eq!(
        fs::read(f.root.join("CHANGELOG.md")).unwrap(),
        KAC_CHANGELOG.as_bytes()
    );
    assert_eq!(f.git(&["status", "--porcelain"]), "");
}

#[test]
fn released_changelog_changes_are_discarded_without_a_rerun() {
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Bypass,
        vec![Document::Changelog],
    )));
    f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
    f.hook("UserPromptSubmit");
    f.push_change("rewrite released");
    let head = f.head();
    f.writes(json!({f.changelog_path(): KAC_CHANGELOG.replace("- 初版", "- 初版!")}));
    let message = f.hook("Stop").expect("破棄の通知があるはず");
    assert!(
        message.contains("リリース済み") && message.contains("破棄"),
        "{message}"
    );
    assert_eq!(f.worker_runs(), 1, "リリース済みの節の変更は再実行しない");
    assert_eq!(f.head(), head);
    assert_eq!(
        fs::read_to_string(f.root.join("CHANGELOG.md")).unwrap(),
        KAC_CHANGELOG
    );
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.runs().pop().unwrap().run.outcome, "rejected");
}

#[test]
fn a_stuck_ready_state_is_discarded_and_a_new_push_is_processed() {
    let config = readme_limit_config(Permission::Bypass, 1000);
    let f = Fixture::with_config(Some(config));
    f.hook("UserPromptSubmit");
    let mut state = f.checkpoint("ready");
    fs::write(f.root.join("README.md"), "stale worker output").unwrap();
    state["after"]["README.md"] = json!(document_hash(&f.root, "README.md").unwrap());
    state["error"] = json!("old error");
    f.save(&mut state);
    f.push_change("new push moves HEAD");
    f.writes(json!({f.readme_path(): "fresh output"}));
    let message = f.hook("Stop").expect("破棄の通知があるはず");
    assert!(message.contains("前回の保守の出力を破棄"), "{message}");
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "fresh output"
    );
    assert_ne!(f.head(), state["head"].as_str().unwrap());
    assert_eq!(
        f.git(&["show", "--name-only", "--format=", "HEAD"]),
        "README.md\n"
    );
    assert_eq!(f.state()["phase"], "complete");
}

#[test]
fn a_stuck_state_never_touches_files_that_no_longer_match_the_record() {
    let config = readme_limit_config(Permission::Bypass, 1000);
    let f = Fixture::with_config(Some(config));
    f.hook("UserPromptSubmit");
    let mut state = f.checkpoint("ready");
    fs::write(f.root.join("README.md"), "worker output").unwrap();
    state["after"]["README.md"] = json!(document_hash(&f.root, "README.md").unwrap());
    f.save(&mut state);
    fs::write(f.root.join("README.md"), "the user's own edit").unwrap();
    f.push_change("new push moves HEAD");
    let _ = f.hook("Stop");
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "the user's own edit"
    );
}

/// 保守ループの期限を短くする（設定の下限は 60 秒）。追い修正は残り 1 秒から始められる。
fn short_worker_deadline(seconds: u64) {
    unsafe {
        env::set_var("SCRIPTURA_TEST_WORKER_TIMEOUT_SECS", seconds.to_string());
        env::set_var("SCRIPTURA_TEST_FIXUP_MIN_SECS", "1");
    }
}

/// 期限の上書きを外す（再試行は通常の期限で行う）。
fn normal_worker_deadline() {
    unsafe {
        env::remove_var("SCRIPTURA_TEST_WORKER_TIMEOUT_SECS");
        env::remove_var("SCRIPTURA_TEST_FIXUP_MIN_SECS");
        env::remove_var("HOOK_STUB_SLEEP_AFTER_WRITE");
    }
}

impl Fixture {
    /// 期限切れにするスタブが、書き込みを済ませた起動の番号（期限より前に書けたことの確認用）。
    fn written_run(&self) -> String {
        fs::read_to_string(self.base.join("prompt.written")).unwrap_or_default()
    }
}

fn readme_over_limit_fixture(permission: Permission) -> Fixture {
    let f = Fixture::with_config(Some(readme_limit_config(permission, 40)));
    f.commit_push_file("README.md", "# 題\n## 概要\n本文\n");
    f.hook("UserPromptSubmit");
    f.push_change("limit");
    f
}

#[cfg(windows)]
#[test]
fn a_timed_out_fixup_is_reverted_and_the_first_run_is_committed_with_a_warning() {
    let f = readme_over_limit_fixture(Permission::Bypass);
    short_worker_deadline(10);
    unsafe { env::set_var("HOOK_STUB_SLEEP_AFTER_WRITE", "2:60") };
    let head = f.head();
    let new_file = f.root.join("docs/readme/overview.md");
    let first = format!("# 題\n## 概要\n{}", "r".repeat(60));
    f.writes(json!([
        {f.readme_path(): first},
        {f.readme_path(): "p".repeat(80), new_file.to_str().unwrap(): "partial"},
    ]));
    let message = f.hook("Stop").expect("警告の通知があるはず");
    assert!(
        message.contains("追い修正に残っていた時間") && message.contains("上限"),
        "{message}"
    );
    assert_eq!(f.worker_runs(), 2);
    assert_eq!(
        f.written_run(),
        "2",
        "追い修正は書いたあとで期限切れになった"
    );
    assert_ne!(f.head(), head, "最初の起動の内容を commit する");
    assert_eq!(f.git(&["rev-parse", "origin/main"]).trim(), f.head());
    assert_eq!(fs::read_to_string(f.root.join("README.md")).unwrap(), first);
    assert!(!new_file.exists(), "追い修正が作ったファイルは残さない");
    assert!(
        !f.root.join("docs/readme").exists(),
        "空の親フォルダーは残さない"
    );
    assert_eq!(f.git(&["status", "--porcelain"]), "", "作業ツリーは clean");
    let state = f.state();
    assert_eq!(state["phase"], "complete");
    assert_eq!(state["fixups"], 1);
    for key in ["before", "after"] {
        assert!(
            state[key]
                .as_object()
                .unwrap()
                .get("docs/readme/overview.md")
                .is_some_and(Value::is_null),
            "{key}: {state}"
        );
    }
    let last = f.runs().pop().unwrap().run;
    assert_eq!(last.outcome, "committed");
    assert!(last.message.unwrap().contains("追い修正に残っていた時間"));
}

#[cfg(windows)]
#[test]
fn a_timed_out_fixup_with_an_out_of_scope_change_still_stops_as_a_violation() {
    let f = readme_over_limit_fixture(Permission::Restricted);
    short_worker_deadline(10);
    unsafe { env::set_var("HOOK_STUB_SLEEP_AFTER_WRITE", "2:60") };
    let head = f.head();
    let outside = f.root.join("outside.txt");
    f.writes(json!([
        {f.readme_path(): format!("# 題\n## 概要\n{}", "r".repeat(60))},
        {f.readme_path(): "p".repeat(80), outside.to_str().unwrap(): "x"},
    ]));
    let message = f.hook("Stop").expect("違反の通知があるはず");
    assert!(message.contains("outside.txt"), "{message}");
    assert_eq!(f.written_run(), "2");
    assert_eq!(f.head(), head, "commit しない");
    assert_eq!(f.state()["phase"], "worker_failed");
}

#[cfg(windows)]
#[test]
fn a_timed_out_first_run_is_reverted_and_not_retried_until_a_new_push_or_run_now() {
    let f = readme_over_limit_fixture(Permission::Bypass);
    short_worker_deadline(10);
    unsafe { env::set_var("HOOK_STUB_SLEEP_AFTER_WRITE", "1:60") };
    let head = f.head();
    let new_file = f.root.join("docs/readme/overview.md");
    f.writes(json!({f.readme_path(): "partial", new_file.to_str().unwrap(): "partial"}));
    let message = f.hook("Stop").expect("失敗の通知があるはず");
    assert!(message.contains("戻しました"), "{message}");
    assert_eq!(f.written_run(), "1", "書いたあとで期限切れになった");
    assert_eq!(f.worker_runs(), 1);
    assert!(f.state()["before"].get("docs/readme/overview.md").is_some());
    assert!(
        !f.root.join("docs/readme").exists(),
        "空の親フォルダーは残さない"
    );
    assert_eq!(f.head(), head, "commit しない");
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "# 題\n## 概要\n本文\n"
    );
    assert!(!new_file.exists());
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    let state = f.state();
    assert_eq!(state["phase"], "worker_failed");
    assert_eq!(state["after"], state["before"]);
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.worker_runs(), 1);
    normal_worker_deadline();
    f.writes(json!({f.readme_path(): "retried"}));
    assert_eq!(
        run_now(&f.root, MaintenanceOptions::default()).unwrap(),
        None
    );
    assert_eq!(f.worker_runs(), 2);
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "retried"
    );
    assert_eq!(f.state()["phase"], "complete");
}

#[cfg(windows)]
#[test]
fn after_a_timeout_a_new_push_is_maintained_over_the_whole_range() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    let base = f.head();
    f.push_change("first");
    short_worker_deadline(10);
    unsafe { env::set_var("HOOK_STUB_SLEEP_AFTER_WRITE", "1:60") };
    f.writes(json!({f.readme_path(): "partial"}));
    assert!(f.hook("Stop").is_some());
    assert_eq!(f.written_run(), "1");
    assert_eq!(f.worker_runs(), 1);
    normal_worker_deadline();
    f.push_change("second");
    f.writes(json!({f.readme_path(): "second maintenance"}));
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.worker_runs(), 2);
    let prompt = f.prompt_of_run(2);
    assert!(prompt.contains("README.md"), "{prompt}");
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "second maintenance"
    );
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.git(&["rev-parse", "origin/main"]).trim(), f.head());
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    let last = f.runs().pop().unwrap().run;
    assert_eq!(last.outcome, "committed");
    assert_eq!(last.base_commit, base);
}

#[cfg(windows)]
#[test]
fn a_timed_out_first_run_is_reverted_when_restricted() {
    let f = readme_over_limit_fixture(Permission::Restricted);
    short_worker_deadline(10);
    unsafe { env::set_var("HOOK_STUB_SLEEP_AFTER_WRITE", "1:60") };
    let head = f.head();
    let new_file = f.root.join("docs/readme/overview.md");
    f.writes(json!({f.readme_path(): "partial", new_file.to_str().unwrap(): "partial"}));
    let message = f.hook("Stop").expect("失敗の通知があるはず");
    assert!(message.contains("戻しました"), "{message}");
    assert_eq!(f.written_run(), "1");
    assert!(f.state()["before"].get("docs/readme/overview.md").is_some());
    assert_eq!(f.head(), head);
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "# 題\n## 概要\n本文\n"
    );
    assert!(!new_file.exists());
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    let state = f.state();
    assert_eq!(state["phase"], "worker_failed");
    assert_eq!(state["after"], state["before"]);
}

#[cfg(windows)]
#[test]
fn a_timed_out_first_run_restores_a_gitignored_shared_document() {
    let f = Fixture::new();
    f.git(&["rm", "--cached", "--quiet", "README.md"]);
    fs::write(f.root.join(".gitignore"), "README.md\n").unwrap();
    f.git(&["add", ".gitignore"]);
    f.git(&["commit", "-m", "ignore readme"]);
    f.git(&["push"]);
    f.hook("UserPromptSubmit");
    f.push_change("later");
    short_worker_deadline(10);
    unsafe { env::set_var("HOOK_STUB_SLEEP_AFTER_WRITE", "1:60") };
    f.writes(json!({f.readme_path(): "partial"}));
    let message = f.hook("Stop").expect("失敗の通知があるはず");
    assert!(message.contains("戻しました"), "{message}");
    assert_eq!(f.written_run(), "1");
    assert!(
        f.state()["before"]
            .get("README.md")
            .is_some_and(|v| !v.is_null())
    );
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "readme"
    );
    assert_eq!(f.state()["phase"], "worker_failed");
}

#[cfg(not(windows))]
#[test]
fn a_timeout_on_non_windows_reverts_nothing_and_stops() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("first");
    short_worker_deadline(10);
    unsafe { env::set_var("HOOK_STUB_SLEEP_AFTER_WRITE", "1:60") };
    f.writes(json!({f.readme_path(): "partial"}));
    let message = f.hook("Stop").expect("停止の通知があるはず");
    assert!(message.contains("終了状態が不確定"), "{message}");
    assert_eq!(f.written_run(), "1");
    assert_eq!(
        fs::read_to_string(f.root.join("README.md")).unwrap(),
        "partial"
    );
    let state = f.state();
    assert_eq!(state["phase"], "worker_running");
    assert_eq!(state["worker_timed_out"], true);
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.worker_runs(), 1);
}

#[test]
fn restoring_a_checkpoint_only_touches_paths_unchanged_since_the_measurement() {
    let f = Fixture::new();
    let readme = f.root.join("README.md");
    let design = f.root.join("DESIGN.md");
    let fresh = f.root.join("docs/new.md");
    fs::create_dir_all(fresh.parent().unwrap()).unwrap();
    fs::write(&readme, "partial").unwrap();
    fs::write(&design, "partial").unwrap();
    fs::write(&fresh, "created").unwrap();
    let measured = json!({
        "README.md": hash("partial"),
        "DESIGN.md": hash("partial"),
        "docs/new.md": hash("created"),
    });
    fs::write(&design, "the user's edit").unwrap();
    let kept = restore_checkpoint_for_test(
        &f.root,
        &[
            ("README.md", Some(b"readme".as_slice())),
            ("DESIGN.md", Some(b"design".as_slice())),
            ("docs/new.md", None),
        ],
        &measured,
    );
    assert_eq!(
        kept,
        vec!["DESIGN.md".to_string(), "docs/new.md".to_string()]
    );
    assert_eq!(fs::read_to_string(&readme).unwrap(), "readme");
    assert_eq!(fs::read_to_string(&design).unwrap(), "the user's edit");
    assert_eq!(fs::read_to_string(&fresh).unwrap(), "created");
    fs::write(&design, "partial").unwrap();
    let kept = restore_checkpoint_for_test(
        &f.root,
        &[
            ("docs/new.md", None),
            ("DESIGN.md", Some(b"design".as_slice())),
        ],
        &measured,
    );
    assert!(kept.is_empty(), "{kept:?}");
    assert!(!fresh.exists());
    assert!(!f.root.join("docs").exists());
}

/// 保守が index.lock の待ちに入ったら放す（worker の代役が `.git/index.lock` を置いて終わる想定）。
fn release_index_lock_when_waited(f: &Fixture) -> std::thread::JoinHandle<()> {
    let seen = f.root.join(".git").join("lock-seen");
    unsafe { env::set_var("SCRIPTURA_TEST_INDEX_LOCK_SEEN", &seen) };
    let lock = f.root.join(".git").join("index.lock");
    std::thread::spawn(move || {
        wait_for_file(&seen);
        let _ = fs::remove_file(&lock);
    })
}

fn index_lock_write(f: &Fixture) -> String {
    f.root
        .join(".git")
        .join("index.lock")
        .to_str()
        .unwrap()
        .to_owned()
}

#[test]
fn a_briefly_held_index_lock_does_not_leave_a_discarded_output_behind() {
    let f = Fixture::with_config(Some(changelog_config(
        Permission::Bypass,
        vec![Document::Changelog, Document::Agents],
    )));
    f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
    f.hook("UserPromptSubmit");
    f.push_change("one");
    f.writes(json!({
        f.changelog_path(): KAC_CHANGELOG.replace("- 初版", "- 初版（書き換え）"),
        index_lock_write(&f): "",
    }));
    let holder = release_index_lock_when_waited(&f);
    f.hook("Stop").expect("破棄の通知があるはず");
    holder.join().unwrap();
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(
        fs::read_to_string(f.root.join("CHANGELOG.md")).unwrap(),
        KAC_CHANGELOG
    );
}

#[test]
fn a_briefly_held_index_lock_does_not_stop_catching_up_with_the_remote() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    f.writes(json!({agents_path(&f): "worker output", index_lock_write(&f): ""}));
    unsafe { env::set_var("HOOK_STUB_REMOTE_ADVANCE", "1") };
    let holder = release_index_lock_when_waited(&f);
    f.hook("Stop");
    unsafe { env::remove_var("HOOK_STUB_REMOTE_ADVANCE") };
    holder.join().unwrap();
    let state = f.state();
    assert_eq!(state["phase"], "complete", "{state}");
    assert!(state["notes"].to_string().contains("進めてから"), "{state}");
    assert_eq!(f.git(&["show", "HEAD:AGENTS.md"]), "worker output");
}

#[test]
fn a_briefly_held_index_lock_does_not_stop_discarding_for_an_advanced_remote() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    let head = f.head();
    f.writes(json!({index_lock_write(&f): "", agents_path(&f): "worker output"}));
    unsafe {
        env::set_var("HOOK_STUB_REMOTE_ADVANCE", "1");
        env::set_var("HOOK_STUB_REMOTE_ADVANCE_FILE", "AGENTS.md");
    }
    let holder = release_index_lock_when_waited(&f);
    f.hook("Stop");
    unsafe {
        env::remove_var("HOOK_STUB_REMOTE_ADVANCE");
        env::remove_var("HOOK_STUB_REMOTE_ADVANCE_FILE");
    }
    holder.join().unwrap();
    f.assert_output_discarded_for_remote(&head);
}

impl Fixture {
    /// 署名の代役を `gpg.program` にする（`commit.gpgsign` は呼び出し側で設定する）。
    fn fake_signer(&self) {
        self.stubs(&["gpg"]);
        let program = self.base.join("bin").join(exe("gpg"));
        self.git(&[
            "config",
            "gpg.program",
            &program.to_string_lossy().replace('\\', "/"),
        ]);
    }
}

#[test]
fn a_signature_check_in_the_log_output_does_not_reach_the_read_results() {
    let f = Fixture::new();
    f.fake_signer();
    f.git(&["config", "commit.gpgsign", "true"]);
    f.git(&["config", "log.showSignature", "true"]);
    fs::write(f.root.join("CHANGELOG.md"), "# Changelog\n").unwrap();
    f.git(&["add", "CHANGELOG.md"]);
    f.git(&["commit", "-m", "signed changelog"]);
    assert_eq!(
        scriptura::changelog::base_commit(&f.root, "HEAD"),
        Some(f.head())
    );
}

#[test]
fn a_rebased_commit_stays_signed_and_keeps_its_message() {
    let f = Fixture::new();
    f.fake_signer();
    f.git(&["config", "commit.gpgsign", "true"]);
    f.git(&["config", "log.showSignature", "true"]);
    let commit = f.stop_with_a_failed_push();
    let original = f.git(&["cat-file", "commit", &commit]);
    f.bot_push("source.txt");
    unsafe { env::remove_var("HOOK_GIT_FAIL_PUSH") };
    f.hook("Stop").expect("載せ直しの通知があるはず");
    assert_eq!(f.state()["phase"], "complete", "{}", f.state());
    assert_ne!(f.head(), commit);
    let rebased = f.git(&["cat-file", "commit", "HEAD"]);
    assert!(rebased.contains("\ngpgsig "), "{rebased}");
    let message = |object: &str| object.split_once("\n\n").unwrap().1.to_owned();
    assert_eq!(message(&rebased), message(&original));
}

#[test]
fn a_rebase_is_not_stopped_by_a_file_that_only_has_a_new_timestamp() {
    let f = Fixture::new();
    f.stop_with_a_failed_push();
    f.bot_push("source.txt");
    fs::File::options()
        .write(true)
        .open(f.root.join("source.txt"))
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(86400))
        .unwrap();
    unsafe { env::remove_var("HOOK_GIT_FAIL_PUSH") };
    f.hook("Stop");
    let state = f.state();
    assert_eq!(state["phase"], "complete", "{state}");
    assert_eq!(f.remote_head().trim(), f.head());
}

#[test]
fn publishing_does_not_send_the_users_annotated_tags() {
    let f = Fixture::new();
    f.git(&["config", "push.followTags", "true"]);
    f.ready_readme(b"changed");
    f.git(&["tag", "-a", "v9.0.0", "-m", "not yet released"]);
    assert_eq!(f.maintain(), None);
    assert_eq!(f.own_commits_on_remote(), 1);
    assert_eq!(f.git(&["ls-remote", "--tags", "origin"]), "");
}

#[test]
fn a_push_range_that_only_moves_a_file_still_matches_its_old_path() {
    let config = kinds_config(|c| {
        arch(c).timing = timing(config::When::Push, &["src/**"], None);
        set_timing(c, "readme", timing(config::When::Push, &["src/**"], None));
    });
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("docs/ARCHITECTURE.md", "# 構成");
    f.commit_push_file("src/a.rs", "fn a() {}\n");
    f.hook("UserPromptSubmit");
    fs::create_dir_all(f.root.join("lib")).unwrap();
    f.git(&["mv", "src/a.rs", "lib/a.rs"]);
    f.git(&["commit", "-m", "move"]);
    f.git(&["push"]);
    f.hook("Stop");
    assert!(
        f.base.join("prompt.json").exists(),
        "src/** の変更として扱う"
    );
}

#[test]
fn a_bracketed_document_path_is_not_read_as_a_pattern() {
    let f = Fixture::new();
    f.commit_push_file("app/[slug]/AGENTS.md", "slug");
    f.commit_push_file("app/s/AGENTS.md", "s");
    fs::write(f.root.join("app/s/AGENTS.md"), "user edit").unwrap();
    let documents = [f.root.join("app/[slug]/AGENTS.md")];
    let _ = maintain_and_publish(
        &f.root,
        "fixture reason",
        &documents,
        Some("fixture"),
        std::slice::from_ref(&f.root),
    );
    let state = f.state();
    assert!(
        state["before"].get("app/[slug]/AGENTS.md").is_some(),
        "{state}"
    );
}

#[test]
fn the_queue_is_processed_even_when_the_own_repository_fails() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    let b = f.second_repo();
    push_in(&b, "b one");
    f.enqueue(&b, None, 600.0);
    unsafe { env::set_var("HOOK_STUB_EXIT", "1") };
    f.push_change("a one");
    let record = publication_paths(&f.root).0;
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, "{broken").unwrap();
    let message = f.hook("PostToolUse").expect("失敗と列の結果を知らせる");
    assert!(message.contains("内部エラー"), "{message}");
    assert!(message.contains("repo-b"), "{message}");
    assert!(
        f.base.join("prompt.json").exists(),
        "B の worker を起動する"
    );
    assert!(queue_rows().is_empty());
}

fn activity_json_files() -> Vec<PathBuf> {
    fs::read_dir(scriptura::activity::dir())
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
                .collect()
        })
        .unwrap_or_default()
}
impl Fixture {
    /// 新しい push を 1 つ作り、run-now で保守できる状態にする。
    fn ready_for_run_now(&self) {
        self.hook("UserPromptSubmit");
        self.push_change("activity");
    }
}
#[test]
fn activity_is_visible_while_the_worker_runs_and_removed_afterwards() {
    let f = Fixture::new();
    f.ready_for_run_now();
    unsafe { env::set_var("HOOK_STUB_SLEEP", "4") };
    let root = f.root.to_string_lossy().into_owned();
    let result = std::thread::scope(|scope| {
        let run = scope.spawn(|| run_now(&f.root, MaintenanceOptions::default()));
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        let seen = loop {
            let found = scriptura::activity::list()
                .into_iter()
                .find(|a| a.repo_root == root && a.phase == "worker" && a.worker_pid.is_some());
            if let Some(found) = found {
                break found;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no running activity was observed"
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(seen.pid, std::process::id());
        assert_eq!(seen.origin, "run_now");
        assert_eq!(seen.fixup, 0);
        assert!(seen.deadline_at.is_some_and(|at| at >= seen.phase_at));
        let me: Vec<_> = scriptura::activity::processes()
            .unwrap()
            .into_iter()
            .filter(|p| p.is_self)
            .collect();
        assert_eq!(me.len(), 1);
        assert_eq!(me[0].pid, std::process::id());
        run.join().unwrap()
    });
    assert_eq!(result.unwrap(), None);
    assert!(scriptura::activity::list().is_empty());
    assert!(activity_json_files().is_empty());
}
#[test]
fn activity_is_removed_when_the_worker_fails_or_times_out() {
    let f = Fixture::new();
    f.ready_for_run_now();
    unsafe { env::set_var("HOOK_STUB_EXIT", "7") };
    assert!(
        run_now(&f.root, MaintenanceOptions::default())
            .unwrap()
            .is_some()
    );
    assert!(scriptura::activity::list().is_empty());
    assert!(activity_json_files().is_empty());
    unsafe {
        env::remove_var("HOOK_STUB_EXIT");
        env::set_var("HOOK_STUB_SLEEP", "30");
        env::set_var("SCRIPTURA_TEST_WORKER_TIMEOUT_SECS", "1");
    }
    assert!(
        run_now(&f.root, MaintenanceOptions::default())
            .unwrap()
            .is_some()
    );
    assert!(scriptura::activity::list().is_empty());
    assert!(activity_json_files().is_empty());
}
#[test]
fn activity_list_ignores_dead_mismatched_and_broken_records() {
    let f = Fixture::new();
    let dir = scriptura::activity::dir();
    let guard = scriptura::activity::begin("hook", &f.root);
    let mine = activity_json_files();
    assert_eq!(mine.len(), 1);
    let valid: Value = serde_json::from_slice(&fs::read(&mine[0]).unwrap()).unwrap();
    assert_eq!(scriptura::activity::list().len(), 1);
    drop(guard);
    assert!(activity_json_files().is_empty());
    let mut child = Command::new("git")
        .arg("--version")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let dead_pid = child.id();
    child.wait().unwrap();
    let mut dead = valid.clone();
    dead["pid"] = json!(dead_pid);
    let mut mismatched = valid.clone();
    mismatched["process_started"] = json!(valid["process_started"].as_u64().unwrap() + 1);
    let mut future = valid.clone();
    future["version"] = json!(2);
    fs::create_dir_all(&dir).unwrap();
    for (name, body) in [
        ("dead.json", dead.to_string()),
        ("mismatched.json", mismatched.to_string()),
        ("future.json", future.to_string()),
        ("broken.json", "{not json".to_owned()),
        ("huge.json", " ".repeat(64 * 1024)),
        ("ignored.txt", valid.to_string()),
    ] {
        fs::write(dir.join(name), body).unwrap();
    }
    assert!(scriptura::activity::list().is_empty());
    assert_eq!(activity_json_files().len(), 5);
    let guard = scriptura::activity::begin("hook", &f.root);
    let mut names: Vec<_> = activity_json_files()
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names.len(), 4, "{names:?}");
    assert!(
        names
            .iter()
            .all(|n| n != "dead.json" && n != "mismatched.json")
    );
    assert_eq!(scriptura::activity::list().len(), 1);
    drop(guard);
}
#[test]
fn maintenance_succeeds_when_the_activity_folder_cannot_be_written() {
    let f = Fixture::new();
    f.ready_for_run_now();
    let blocked = scriptura::activity::dir();
    fs::create_dir_all(blocked.parent().unwrap()).unwrap();
    fs::write(&blocked, "not a folder").unwrap();
    assert_eq!(
        run_now(&f.root, MaintenanceOptions::default()).unwrap(),
        None
    );
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(fs::read_to_string(&blocked).unwrap(), "not a folder");
}
/// 更新時刻を `age` だけ過去にする。
fn age_file(path: &std::path::Path, age: Duration) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - age)
        .unwrap();
}
#[test]
fn activity_sweep_removes_dead_temp_files_and_stale_unreadable_records_only() {
    let f = Fixture::new();
    let dir = scriptura::activity::dir();
    fs::create_dir_all(&dir).unwrap();
    let mut child = Command::new("git")
        .arg("--version")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let dead = child.id();
    child.wait().unwrap();
    let me = std::process::id();
    let day = Duration::from_secs(25 * 60 * 60);
    let future = json!({"version": 2, "pid": dead}).to_string();
    let cases: Vec<(String, String, bool, bool)> = vec![
        (format!("{dead}-a.tmp"), "{".into(), false, true),
        (format!("{me}-a.tmp"), "{".into(), false, false),
        ("nopid.tmp".into(), "{".into(), true, false),
        (
            format!("{dead}-broken-old.json"),
            "{not json".into(),
            true,
            true,
        ),
        (
            format!("{dead}-future-old.json"),
            future.clone(),
            true,
            true,
        ),
        (
            format!("{dead}-huge-old.json"),
            " ".repeat(64 * 1024),
            true,
            true,
        ),
        (
            format!("{dead}-broken-new.json"),
            "{not json".into(),
            false,
            false,
        ),
        (
            format!("{me}-broken-old.json"),
            "{not json".into(),
            true,
            false,
        ),
        (
            "nopid-broken-old.json".into(),
            "{not json".into(),
            true,
            false,
        ),
        ("broken-old.json".into(), "{not json".into(), true, false),
    ];
    for (name, body, old, _) in &cases {
        fs::write(dir.join(name), body).unwrap();
        if *old {
            age_file(&dir.join(name), day);
        }
    }
    let guard = scriptura::activity::begin("hook", &f.root);
    for (name, _, _, removed) in &cases {
        assert_eq!(!dir.join(name).exists(), *removed, "{name}");
    }
    drop(guard);
}
#[test]
fn threads_in_one_process_keep_separate_activity_records() {
    let f = Fixture::new();
    let (ready, release) = (std::sync::Barrier::new(3), std::sync::Barrier::new(3));
    let first = f.root.join("one");
    let second = f.root.join("two");
    std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            let guard = scriptura::activity::begin("run_now", &first);
            scriptura::activity::phase("checking");
            ready.wait();
            release.wait();
            drop(guard);
        });
        let b = scope.spawn(|| {
            let guard = scriptura::activity::begin("run_now", &second);
            scriptura::activity::worker(1, Duration::from_secs(600));
            ready.wait();
            release.wait();
            scriptura::activity::phase("pushing");
            drop(guard);
        });
        ready.wait();
        let found = scriptura::activity::list();
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(activity_json_files().len(), 2);
        let of = |root: &std::path::Path| {
            found
                .iter()
                .find(|a| a.repo_root == root.to_string_lossy())
                .unwrap()
        };
        assert_eq!(
            (of(&first).phase.as_str(), of(&first).fixup),
            ("checking", 0)
        );
        assert_eq!(
            (of(&second).phase.as_str(), of(&second).fixup),
            ("fixup", 1)
        );
        release.wait();
        a.join().unwrap();
        b.join().unwrap();
    });
    assert!(scriptura::activity::list().is_empty());
    assert!(activity_json_files().is_empty());
}
#[test]
fn a_second_run_now_while_one_runs_is_busy_and_leaves_one_record() {
    let f = Fixture::new();
    f.ready_for_run_now();
    let checked = f.base.join("second-checked");
    unsafe { env::set_var("HOOK_STUB_WAIT_FOR", &checked) };
    let root = f.root.to_string_lossy().into_owned();
    std::thread::scope(|scope| {
        let run = scope.spawn(|| run_now(&f.root, MaintenanceOptions::default()));
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while !scriptura::activity::list()
            .iter()
            .any(|a| a.repo_root == root && a.worker_pid.is_some())
        {
            assert!(std::time::Instant::now() < deadline && !run.is_finished());
            std::thread::sleep(Duration::from_millis(50));
        }
        let second = run_now(&f.root, MaintenanceOptions::default()).unwrap();
        assert!(second.is_some(), "busy の説明が返るはず");
        assert_eq!(activity_json_files().len(), 1);
        fs::write(&checked, "").unwrap();
        assert_eq!(run.join().unwrap().unwrap(), None);
    });
    assert!(activity_json_files().is_empty());
}
#[test]
fn a_fixup_run_is_visible_as_fixup_one_in_the_real_loop() {
    let config = kinds_config(|c| arch(c).max_chars = Some(10));
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("docs/ARCHITECTURE.md", "short");
    f.hook("UserPromptSubmit");
    f.push_change("limit");
    f.writes(json!([
        {f.arch_path(): "x".repeat(20)},
        {f.arch_path(): "x".repeat(8)},
    ]));
    unsafe { env::set_var("HOOK_STUB_SLEEP_AFTER_WRITE", "2:4") };
    let root = f.root.to_string_lossy().into_owned();
    std::thread::scope(|scope| {
        let run = scope.spawn(|| f.hook("Stop"));
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let mut phases = Vec::new();
        let seen = loop {
            let all = scriptura::activity::list();
            for a in &all {
                let item = (a.phase.clone(), a.fixup, a.worker_pid.is_some());
                if !phases.contains(&item) {
                    phases.push(item);
                }
            }
            let found = all
                .into_iter()
                .find(|a| a.repo_root == root && a.phase == "fixup" && a.worker_pid.is_some());
            if let Some(found) = found {
                break found;
            }
            assert!(
                std::time::Instant::now() < deadline && !run.is_finished(),
                "no fixup activity was observed: {phases:?} runs={}",
                f.worker_runs()
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(seen.fixup, 1);
        assert!(seen.deadline_at.is_some());
        assert_eq!(run.join().unwrap(), None);
    });
    assert!(scriptura::activity::list().is_empty());
}

const MERGE_README: &str = "# 題\n[詳細](docs/readme/a.md)\n";
const MERGE_BODY: &str = "詳細な説明\n";

impl Fixture {
    /// 分割を許さない README（既定）と、統合元 `docs/readme/a.md` を push した直後の環境。
    fn merge_fixture(permission: Permission, edit: impl FnOnce(&mut Config)) -> Fixture {
        let mut config = all_push_config();
        config.worker.permission = permission;
        config.defaults.documents = vec![Document::Readme];
        edit(&mut config);
        let f = Fixture::with_config(Some(config));
        f.commit_push_file("README.md", MERGE_README);
        f.commit_push_file("docs/readme/a.md", MERGE_BODY);
        f.hook("UserPromptSubmit");
        f.push_change("later");
        f
    }
    fn merge_path(&self, name: &str) -> String {
        self.split_path(name)
    }
    fn tracked(&self, path: &str) -> String {
        self.git(&["ls-files", "--", path])
    }
}

const BOTH: [Permission; 2] = [Permission::Bypass, Permission::Restricted];

#[test]
fn an_emptied_merge_file_is_deleted_and_committed_with_the_readme() {
    for permission in BOTH {
        let f = Fixture::merge_fixture(permission, |_| {});
        let head = f.head();
        f.writes(json!([{
            f.readme_path(): format!("# 題\n{MERGE_BODY}"),
            f.merge_path("a.md"): "\u{feff} \n",
        }]));
        assert_eq!(f.hook("Stop"), None, "{permission:?}");
        assert_ne!(f.head(), head);
        let files = f.head_files();
        assert!(
            files.contains(&"README.md".to_string())
                && files.contains(&"docs/readme/a.md".to_string()),
            "{files:?}"
        );
        assert!(!f.root.join("docs/readme").exists());
        assert_eq!(f.tracked("docs/readme"), "");
        assert_eq!(f.git(&["status", "--porcelain"]), "");
        let state = f.state();
        assert_eq!(state["phase"], "complete");
        assert!(state.get("limit_warning").is_none(), "{state}");
        assert!(state["after"]["docs/readme/a.md"].is_null());
        assert_eq!(f.worker_runs(), 1);
        if permission == Permission::Restricted {
            let rules = f.allowed_rules();
            assert!(
                rules.contains(&"Edit(./docs/readme/a.md)".to_string())
                    && !rules.contains(&"Edit(./docs/readme/*.md)".to_string()),
                "{rules:?}"
            );
        }
    }
}

#[test]
fn an_emptied_merge_file_without_a_parent_change_is_discarded() {
    for permission in BOTH {
        let f = Fixture::merge_fixture(permission, |_| {});
        let head = f.head();
        f.writes(json!([{f.merge_path("a.md"): ""}]));
        f.hook("Stop");
        assert_eq!(f.head(), head, "{permission:?}");
        assert_eq!(
            fs::read_to_string(f.root.join("docs/readme/a.md")).unwrap(),
            MERGE_BODY
        );
        let state = f.state();
        assert_eq!(state["phase"], "complete", "{state}");
        let discarded = state["discarded"].as_str().unwrap();
        assert!(
            discarded.contains("docs/readme/a.md") && discarded.contains("失われる"),
            "{discarded}"
        );
    }
}

#[test]
fn an_unmerged_file_gets_a_fixup_and_is_committed_with_a_warning() {
    for permission in BOTH {
        let f = Fixture::merge_fixture(permission, |_| {});
        let head = f.head();
        f.writes(json!([
            {f.readme_path(): format!("{MERGE_README}更新\n")},
            {f.readme_path(): format!("{MERGE_README}追い修正 1\n")},
            {f.readme_path(): format!("{MERGE_README}追い修正 2\n")},
        ]));
        f.hook("Stop");
        let second = f.prompt_of_run(2);
        assert!(
            second.contains("docs/readme/a.md: splitting is turned off for this kind"),
            "{second}"
        );
        assert_ne!(f.head(), head, "{permission:?}");
        let state = f.state();
        assert_eq!(state["phase"], "complete");
        assert!(
            state["limit_warning"]
                .as_str()
                .is_some_and(|w| w.contains("docs/readme/a.md")),
            "{state}"
        );
        assert_eq!(
            fs::read_to_string(f.root.join("docs/readme/a.md")).unwrap(),
            MERGE_BODY
        );
    }
}

#[test]
fn a_link_left_after_the_merge_file_is_deleted_gets_a_fixup() {
    for permission in BOTH {
        let f = Fixture::merge_fixture(permission, |_| {});
        f.writes(json!([
            {
                f.readme_path(): format!("{MERGE_README}{MERGE_BODY}"),
                f.merge_path("a.md"): "",
            },
            {f.readme_path(): format!("# 題\n{MERGE_BODY}")},
        ]));
        assert_eq!(f.hook("Stop"), None, "{permission:?}");
        assert_eq!(f.worker_runs(), 2);
        let second = f.prompt_of_run(2);
        assert!(second.contains("docs/readme/a.md"), "{second}");
        assert!(!f.root.join("docs/readme").exists());
        assert_eq!(f.tracked("docs/readme"), "");
        assert!(f.state().get("limit_warning").is_none());
    }
}

#[test]
fn changed_and_untracked_merge_files_are_left_alone() {
    for permission in BOTH {
        let f = Fixture::merge_fixture(permission, |_| {});
        f.commit_push_file("docs/readme/b.md", "B\n");
        fs::write(f.root.join("docs/readme/b.md"), "B を編集中\n").unwrap();
        fs::write(f.root.join("docs/readme/c.md"), "").unwrap();
        f.writes(json!([{
            f.readme_path(): format!("# 題\n{MERGE_BODY}"),
            f.merge_path("a.md"): "",
        }]));
        f.hook("Stop");
        let state = f.state();
        assert_eq!(state["phase"], "complete", "{permission:?} {state}");
        assert!(state["before"].get("docs/readme/b.md").is_none());
        assert!(!f.root.join("docs/readme/a.md").exists());
        assert_eq!(
            fs::read_to_string(f.root.join("docs/readme/b.md")).unwrap(),
            "B を編集中\n"
        );
        assert!(f.root.join("docs/readme/c.md").exists());
    }
}

#[test]
fn a_large_agents_does_not_freeze_the_merge_and_no_note_is_shown() {
    for permission in BOTH {
        let mut config = all_push_config();
        config.worker.permission = permission;
        config.defaults.documents = vec![Document::Agents];
        config.kinds.insert(
            "agents".into(),
            config::KindSettings {
                allow_split: Some(false),
                ..Default::default()
            },
        );
        let f = Fixture::with_config(Some(config));
        f.commit_push_file("AGENTS.md", &format!("# 規約\n{}", "a".repeat(40_000)));
        f.commit_push_file("docs/agents/a.md", &"b".repeat(2_000));
        f.hook("UserPromptSubmit");
        f.push_change("later");
        let agents = f.root.join("AGENTS.md").to_str().unwrap().to_owned();
        let part = f.root.join("docs/agents/a.md").to_str().unwrap().to_owned();
        f.writes(json!([{agents: format!("# 規約\n{}", "c".repeat(40_000)), part: ""}]));
        assert_eq!(f.hook("Stop"), None, "{permission:?}");
        assert!(f.notes().is_empty(), "{permission:?} {:?}", f.notes());
        assert!(!f.root.join("docs/agents/a.md").exists(), "{permission:?}");
        let merging = merging_line(&f);
        assert!(merging.contains("docs/agents/a.md"), "{merging}");
        let state = f.state();
        assert!(state["before"].get("docs/agents/a.md").is_some(), "{state}");
        if permission == Permission::Restricted {
            assert!(
                f.allowed_rules().iter().any(|r| r.contains("docs/agents")),
                "{:?}",
                f.allowed_rules()
            );
        }
    }
}

#[test]
fn an_explicit_split_dir_is_merged_when_splitting_is_off() {
    for permission in BOTH {
        let mut config = all_push_config();
        config.worker.permission = permission;
        config.defaults.documents = vec![Document::Readme];
        config.kinds.insert(
            "readme".into(),
            config::KindSettings {
                split_dir: Some("docs/guide".into()),
                allow_split: Some(false),
                ..Default::default()
            },
        );
        let f = Fixture::with_config(Some(config));
        f.commit_push_file("README.md", "# 題\n[詳細](docs/guide/a.md)\n");
        f.commit_push_file("docs/guide/a.md", MERGE_BODY);
        f.hook("UserPromptSubmit");
        f.push_change("later");
        let a = f.root.join("docs/guide/a.md").to_str().unwrap().to_owned();
        f.writes(json!([{f.readme_path(): format!("# 題\n{MERGE_BODY}"), a: ""}]));
        assert_eq!(f.hook("Stop"), None, "{permission:?}");
        assert!(f.head_files().contains(&"docs/guide/a.md".to_string()));
        assert!(!f.root.join("docs/guide").exists());
    }
}

/// 最初の worker のプロンプトの `Merging` 行。
fn merging_line(f: &Fixture) -> String {
    f.prompt_of_run(1)
        .lines()
        .find(|l| l.starts_with("- Merging:"))
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn other_kinds_documents_in_a_merge_dir_are_never_merged_or_deleted() {
    let f = Fixture::merge_fixture(Permission::Bypass, |_| {});
    let extras = ["AGENTS.md", "AGENTS.override.md", "DESIGN.md"];
    for name in extras {
        f.commit_push_file(&format!("docs/readme/{name}"), "");
    }
    f.push_change("again");
    let mut writes = serde_json::Map::new();
    writes.insert(f.readme_path(), json!(format!("# 題\n{MERGE_BODY}")));
    writes.insert(f.merge_path("a.md"), json!(""));
    f.writes(json!([writes]));
    assert_eq!(f.hook("Stop"), None);
    let merging = merging_line(&f);
    assert!(merging.contains("docs/readme/a.md"), "{merging}");
    for name in extras {
        assert!(!merging.contains(name), "{name} {merging}");
        assert!(f.root.join("docs/readme").join(name).exists(), "{name}");
        assert!(
            !f.tracked(&format!("docs/readme/{name}")).is_empty(),
            "{name}"
        );
    }
    let files = f.head_files();
    assert!(
        files.contains(&"docs/readme/a.md".to_string())
            && !files.iter().any(|p| extras.iter().any(|n| p.ends_with(n))),
        "{files:?}"
    );
    assert!(!f.root.join("docs/readme/a.md").exists());
}

#[test]
fn an_agents_file_in_the_agents_merge_dir_is_not_a_merge_file() {
    let mut config = all_push_config();
    config.worker.permission = Permission::Bypass;
    config.defaults.documents = vec![Document::Agents];
    config.kinds.insert(
        "agents".into(),
        config::KindSettings {
            allow_split: Some(false),
            ..Default::default()
        },
    );
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("AGENTS.md", "# 規約\n[詳細](docs/agents/a.md)\n");
    f.commit_push_file("docs/agents/a.md", MERGE_BODY);
    f.commit_push_file("docs/agents/AGENTS.md", "");
    f.hook("UserPromptSubmit");
    f.push_change("later");
    let agents = agents_path(&f);
    let nested = f.root.join("docs/agents/AGENTS.md");
    f.writes(json!([{
        agents: format!("# 規約\n{MERGE_BODY}"),
        f.root.join("docs/agents/a.md").to_str().unwrap(): "",
    }]));
    assert_eq!(f.hook("Stop"), None);
    let merging = merging_line(&f);
    assert!(
        merging.contains("docs/agents/a.md") && !merging.contains("docs/agents/AGENTS.md"),
        "{merging}"
    );
    assert!(nested.exists());
    assert!(!f.root.join("docs/agents/a.md").exists());
}

#[test]
fn a_deleted_merge_file_is_restored_when_another_hard_violation_discards_the_output() {
    for permission in BOTH {
        let f = Fixture::merge_fixture(permission, |c| {
            c.defaults.documents = vec![Document::Readme, Document::Changelog];
        });
        f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
        f.push_change("changelog");
        let head = f.head();
        f.writes(json!([{
            f.readme_path(): format!("# 題\n{MERGE_BODY}"),
            f.merge_path("a.md"): "",
            f.changelog_path(): KAC_CHANGELOG.replace("- 初版", "- 初版!"),
        }]));
        f.hook("Stop");
        assert_eq!(f.head(), head, "{permission:?}");
        let state = f.state();
        assert_eq!(state["phase"], "complete", "{state}");
        assert!(state["discarded"].is_string(), "{state}");
        assert_eq!(
            fs::read_to_string(f.root.join("docs/readme/a.md")).unwrap(),
            MERGE_BODY
        );
        assert_eq!(
            fs::read_to_string(f.root.join("README.md")).unwrap(),
            MERGE_README
        );
    }
}

impl Fixture {
    /// remote に `commit` が入っているか。
    fn remote_has(&self, commit: &str) -> bool {
        Command::new("git")
            .arg("-C")
            .arg(&self.remote)
            .args(["cat-file", "-e", &format!("{commit}^{{commit}}")])
            .output()
            .unwrap()
            .status
            .success()
    }
}

#[test]
fn superseded_push_pending_commit_is_not_pushed() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    let original = f.head();
    f.writes(json!({agents_path(&f): "changed"}));
    f.install_hook("pre-push", "exit 1");
    assert!(f.hook("Stop").unwrap().contains("push"));
    let state = f.state();
    assert_eq!(state["phase"], "push_pending");
    let commit = state["commit"].as_str().unwrap().to_owned();
    f.git(&["reset", "--hard", &original]);
    f.remove_hook("pre-push");
    f.push_change("two");
    fs::remove_file(f.base.join("prompt.json")).unwrap();
    let message = f.hook("Stop").expect("破棄の通知があるはず");
    assert!(
        message.contains(&commit) && message.contains("含まれないため"),
        "{message}"
    );
    assert!(!f.remote_has(&commit));
    assert_ne!(f.cursor().unwrap().1, commit);
    assert!(f.base.join("prompt.json").exists());
    assert_ne!(f.state()["commit"], commit.as_str());
    assert_eq!(f.state()["phase"], "complete");
}

#[test]
fn unprovable_commit_stays_stopped_when_head_differs_from_remote() {
    let f = Fixture::new();
    f.ready_readme(b"new readme");
    let options = MaintenanceOptions {
        documents: vec![Document::Readme],
        ..options_with(Permission::Bypass)
    };
    let run = || {
        maintain_and_publish_with(
            &f.root,
            "",
            &[f.root.join("README.md")],
            Some("fixture"),
            std::slice::from_ref(&f.root),
            &options,
        )
    };
    f.install_hook("pre-push", "exit 1");
    assert!(run().unwrap().contains("push"));
    let state = f.state();
    assert_eq!(state["phase"], "push_pending");
    let original = state["head"].as_str().unwrap().to_owned();
    f.git(&["reset", "--hard", &original]);
    fs::write(f.root.join("source.txt"), "local").unwrap();
    f.git(&["add", "source.txt"]);
    f.git(&["commit", "-m", "local"]);
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]).trim().to_owned();
    let other = f
        .git(&["commit-tree", &tree, "-p", &original, "-m", "elsewhere"])
        .trim()
        .to_owned();
    f.remove_hook("pre-push");
    f.git(&["push", "origin", &format!("{other}:refs/heads/main")]);
    let message = run().expect("止まるはず");
    assert!(message.contains("証明できない"), "{message}");
    assert_eq!(f.state()["phase"], "push_pending");
    assert!(!f.remote_has(state["commit"].as_str().unwrap()));
}

#[test]
fn resumed_push_records_kind_runs() {
    let config = kinds_config(|c| {
        arch(c).timing = timing(config::When::Push, &[], Some(1));
        set_timing(c, "readme", timing(config::When::Push, &[], Some(1)));
    });
    let f = Fixture::with_config(Some(config));
    f.commit_push_file("docs/ARCHITECTURE.md", "# 構成");
    f.hook("UserPromptSubmit");
    f.push_change("first");
    f.writes(json!({f.root.join("README.md").to_str().unwrap(): "maintained"}));
    f.install_hook("pre-push", "exit 1");
    assert!(f.hook("Stop").unwrap().contains("push"));
    assert_eq!(f.state()["phase"], "push_pending");
    let commit = f.state()["commit"].as_str().unwrap().to_owned();
    assert!(f.kind_runs().is_empty());
    f.remove_hook("pre-push");
    unsafe { env::set_var("HOOK_STUB_EXIT", "9") };
    fs::remove_file(f.base.join("prompt.json")).unwrap();
    assert_eq!(f.hook("Stop"), None);
    assert!(!f.base.join("prompt.json").exists());
    let runs = f.kind_runs();
    assert_eq!(runs.keys().collect::<Vec<_>>(), ["architecture", "readme"]);
    assert_eq!(runs["readme"].last_commit, commit);
    assert_eq!(runs["architecture"].last_commit, commit);
    f.push_change("second");
    assert_eq!(f.hook("Stop"), None);
    assert!(!f.base.join("prompt.json").exists());
}

#[test]
fn hook_budget_postpones_worker() {
    let f = Fixture::new();
    f.writes(json!({agents_path(&f): "changed"}));
    let record = publication_paths(&f.root).0;
    let before_record = fs::read(&record).ok();
    let options = MaintenanceOptions {
        deadline: Some(std::time::Instant::now() + Duration::from_secs(PUBLISH_RESERVE_SECS + 60)),
        ..options_with(Permission::Bypass)
    };
    let message = maintain_and_publish_with(
        &f.root,
        "reason",
        &f.docs(),
        Some("fixture"),
        std::slice::from_ref(&f.root),
        &options,
    )
    .expect("見送りの通知があるはず");
    assert!(message.contains("worker の起動"), "{message}");
    assert_eq!(fs::read(&record).ok(), before_record);
    assert!(!f.base.join("prompt.json").exists());
    f.writes(json!({agents_path(&f): "changed"}));
    assert_eq!(f.maintain_with(Permission::Bypass), None);
    assert_eq!(f.state()["phase"], "complete");
    assert!(f.base.join("prompt.json").exists());
}

#[test]
fn hook_budget_postpones_a_rerun_of_a_failed_worker_without_changing_the_record() {
    let f = Fixture::with_config(Some(all_push_config()));
    f.commit_push_file("AGENTS.md", "a");
    let mut state = f.checkpoint("worker_failed");
    f.save(&mut state);
    let record = publication_paths(&f.root).0;
    let before_record = fs::read(&record).unwrap();
    let options = MaintenanceOptions {
        deadline: Some(std::time::Instant::now() + Duration::from_secs(PUBLISH_RESERVE_SECS + 60)),
        ..options_with(Permission::Bypass)
    };
    let message = maintain_and_publish_with(
        &f.root,
        "reason",
        &f.docs(),
        Some("fixture"),
        std::slice::from_ref(&f.root),
        &options,
    )
    .expect("見送りの通知があるはず");
    assert!(message.contains("worker の起動"), "{message}");
    assert_eq!(fs::read(&record).unwrap(), before_record);
    assert_eq!(f.worker_runs(), 0);
    f.writes(json!({agents_path(&f): "short"}));
    assert_eq!(f.maintain_with(Permission::Bypass), None);
    assert_eq!(f.worker_runs(), 1);
    assert_eq!(f.state()["phase"], "complete");
}

#[test]
fn publish_postponed_near_deadline() {
    let f = Fixture::new();
    f.ready_readme(b"new readme");
    let remote = f.remote_head();
    let options = MaintenanceOptions {
        documents: vec![Document::Readme],
        deadline: Some(std::time::Instant::now() + Duration::from_secs(60)),
        ..options_with(Permission::Bypass)
    };
    let message = maintain_and_publish_with(
        &f.root,
        "",
        &[f.root.join("README.md")],
        Some("fixture"),
        std::slice::from_ref(&f.root),
        &options,
    )
    .expect("見送りの通知があるはず");
    assert!(
        message.contains("add") && message.contains("見送りました"),
        "{message}"
    );
    assert_eq!(f.state()["phase"], "ready");
    assert_eq!(f.remote_head(), remote);
    assert_eq!(f.staged_names(), "");
}

#[cfg(windows)]
#[test]
fn budget_limited_timeout_is_retried() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    let head = f.head();
    short_worker_deadline(30);
    unsafe { env::set_var("HOOK_STUB_SLEEP", "30") };
    let plan = PollPlan::Process(MaintenanceOptions {
        deadline: Some(std::time::Instant::now() + Duration::from_secs(PUBLISH_RESERVE_SECS + 20)),
        ..options_with(Permission::Bypass)
    });
    let report = poll_repository_reported(&f.root, PollOptions::default(), None, &plan).unwrap();
    assert!(report.message.is_some());
    assert!(report.postponed);
    let state = f.state();
    assert_eq!(state["worker_timed_out"], true);
    assert_eq!(state["worker_budget_limited"], true);
    normal_worker_deadline();
    unsafe { env::remove_var("HOOK_STUB_SLEEP") };
    fs::remove_file(f.base.join("prompt.json")).unwrap();
    f.writes(json!({agents_path(&f): "changed"}));
    assert_eq!(f.hook("Stop"), None);
    assert!(f.base.join("prompt.json").exists());
    assert_eq!(f.state()["phase"], "complete");
    assert_ne!(f.head(), head);
}

/// 別の保守が poll ロックを持っている状態を作る（手放すと解ける）。
fn hold_poll_lock() -> Connection {
    let held = Connection::open(state_db_path().with_extension("poll-lock.sqlite3")).unwrap();
    held.execute_batch("BEGIN IMMEDIATE").unwrap();
    held
}

fn queue_rows() -> Vec<scriptura::queue::Entry> {
    scriptura::queue::load()
}

/// 2 つ目のリポジトリで source.txt を変更して commit・push する。
fn push_in(root: &std::path::Path, body: &str) {
    fs::write(root.join("source.txt"), body).unwrap();
    common::git(root, &["add", "source.txt"]);
    common::git(root, &["commit", "-m", body]);
    common::git(root, &["push"]);
}

fn queue_key(root: &std::path::Path) -> String {
    push_snapshot(root).unwrap()["repo_root"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn readme_of(root: &std::path::Path) -> String {
    root.join("README.md").to_str().unwrap().to_owned()
}

impl Fixture {
    /// 同じ設定・状態 DB で保守される 2 つ目のリポジトリ（監視の初期化まで済ませる）。先に `hook("UserPromptSubmit")`
    /// で状態 DB を作っておくこと。
    fn second_repo(&self) -> PathBuf {
        let root = self.base.join("repo-b");
        let remote = self.base.join("remote-b.git");
        common::clone_fixture_repo(&root, &remote);
        assert_eq!(
            handle_hook(&json!({"hook_event_name":"UserPromptSubmit","cwd":root})).unwrap(),
            None
        );
        settle_after_monitor_start();
        root
    }
    /// 列に行を登録する（登録した hook の代わり）。登録後の generation を返す。
    fn enqueue(&self, root: &std::path::Path, waiter: Option<(u32, u64)>, deadline_in: f64) -> i64 {
        let db = open_state_db().unwrap();
        let text = root.to_str().unwrap();
        scriptura::queue::enqueue(
            &db,
            &queue_key(root),
            text,
            text,
            scriptura::timing::now_secs() + deadline_in,
            waiter,
        )
        .unwrap()
    }
}

#[test]
fn a_blocked_post_tool_use_registers_before_waiting_and_leaves_its_row_when_the_wait_runs_out() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("pushed while another maintenance runs");
    let cursor = f.cursor();
    unsafe { env::set_var("SCRIPTURA_TEST_HOOK_LOCK_WAIT_MS", "6000") };
    let held = hold_poll_lock();
    let root = f.root.clone();
    let hook = std::thread::spawn(move || {
        handle_hook(&json!({"hook_event_name":"PostToolUse","cwd":root})).unwrap()
    });
    let mut rows = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while std::time::Instant::now() < deadline {
        rows = queue_rows();
        if !rows.is_empty() || hook.is_finished() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(!hook.is_finished(), "待つ前に登録するはず");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].repo_root, queue_key(&f.root));
    assert_eq!(rows[0].generation, 1);
    assert_eq!(rows[0].attempts, 0);
    assert_eq!(rows[0].waiter_pid, Some(std::process::id()));
    let message = hook
        .join()
        .unwrap()
        .expect("列へ登録した旨の通知があるはず");
    assert!(message.contains("保守待ち"), "{message}");
    drop(held);
    assert_eq!(queue_rows().len(), 1);
    assert!(!f.base.join("prompt.json").exists());
    assert_eq!(f.cursor(), cursor);
}

#[test]
fn stop_registers_without_waiting_and_user_prompt_submit_does_not_register() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("pushed while another maintenance runs");
    unsafe { env::set_var("SCRIPTURA_TEST_HOOK_LOCK_WAIT_MS", "60000") };
    let held = hold_poll_lock();
    let started = std::time::Instant::now();
    assert_eq!(f.hook("UserPromptSubmit"), None);
    assert!(queue_rows().is_empty());
    assert_eq!(f.hook("Stop"), None);
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "旧 Stop は待たない"
    );
    assert_eq!(queue_rows().len(), 1);
    assert!(!f.base.join("prompt.json").exists());
    drop(held);
    assert_eq!(f.hook("Stop"), None);
    assert!(f.base.join("prompt.json").exists());
    assert!(queue_rows().is_empty());
}

#[test]
fn a_row_whose_repository_cannot_be_seen_is_kept_with_a_note() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    let missing = f.base.join("gone-repo");
    let text = missing.to_str().unwrap();
    let db = open_state_db().unwrap();
    scriptura::queue::enqueue(
        &db,
        "gone-key",
        text,
        text,
        scriptura::timing::now_secs() + 600.0,
        None,
    )
    .unwrap();
    drop(db);
    assert_eq!(f.hook("PostToolUse"), None);
    let rows = queue_rows();
    assert_eq!(rows.len(), 1, "一時的な異常かもしれないので行を残す");
    assert_eq!(rows[0].attempts, 0);
    assert!(rows[0].last_message.is_some());
}

#[test]
fn a_hook_of_another_repository_processes_the_waiting_row() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    let b = f.second_repo();
    push_in(&b, "b one");
    f.enqueue(&b, None, 600.0);
    f.writes(json!({readme_of(&b): "b documented"}));
    assert_eq!(f.hook("PostToolUse"), None);
    assert!(queue_rows().is_empty());
    assert_eq!(
        common::git(&b, &["rev-list", "--count", "HEAD"]).trim(),
        "3"
    );
    assert_eq!(
        common::git(&b, &["rev-parse", "HEAD"]),
        common::git(&b, &["rev-parse", "origin/main"])
    );
    assert_eq!(common::git(&b, &["show", "HEAD:README.md"]), "b documented");
    let runs = f.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].run.origin, "hook");
    assert_eq!(runs[0].run.repo_root, queue_key(&b));
    assert_eq!(runs[0].run.outcome, "committed");
}

#[test]
fn two_registrations_for_one_repository_run_one_worker_on_the_latest_head() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    let b = f.second_repo();
    push_in(&b, "b one");
    assert_eq!(f.enqueue(&b, None, 600.0), 1);
    push_in(&b, "b two");
    assert_eq!(f.enqueue(&b, None, 600.0), 2);
    assert_eq!(queue_rows().len(), 1, "リポジトリごとに 1 行");
    let latest = common::git(&b, &["rev-parse", "HEAD"]).trim().to_owned();
    f.writes(json!({readme_of(&b): "b documented"}));
    assert_eq!(f.hook("PostToolUse"), None);
    assert_eq!(f.worker_runs(), 1);
    let runs = f.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].run.target_commit, latest);
    assert!(queue_rows().is_empty());
}

#[test]
fn a_row_registered_again_during_its_processing_is_processed_once_more() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    let b = f.second_repo();
    push_in(&b, "b one");
    f.enqueue(&b, None, 600.0);
    let registered = f.base.join("registered-again");
    unsafe {
        env::set_var("HOOK_STUB_EXIT", "3");
        env::set_var("HOOK_STUB_WAIT_FOR", &registered);
    }
    let prompt = f.base.join("prompt.json");
    let key = queue_key(&b);
    let text = b.to_str().unwrap().to_owned();
    let racer = std::thread::spawn(move || {
        wait_for_file(&prompt);
        let db = open_state_db().unwrap();
        let generation = scriptura::queue::enqueue(
            &db,
            &key,
            &text,
            &text,
            scriptura::timing::now_secs() + 600.0,
            None,
        )
        .unwrap();
        unsafe {
            env::remove_var("HOOK_STUB_EXIT");
            env::remove_var("HOOK_STUB_WAIT_FOR");
        }
        fs::write(registered, "").unwrap();
        generation
    });
    let message = f.hook("PostToolUse");
    assert_eq!(racer.join().unwrap(), 2);
    let message = message.unwrap_or_else(|| {
        panic!(
            "1 回目の失敗の通知があるはず: runs={} rows={:?}",
            f.worker_runs(),
            queue_rows()
        )
    });
    assert!(message.contains("失敗"), "{message}");
    assert!(message.contains("repo-b"), "{message}");
    assert_eq!(f.worker_runs(), 2);
    assert!(queue_rows().is_empty());
    let state: Value = serde_json::from_slice(&fs::read(publication_paths(&b).0).unwrap()).unwrap();
    assert_eq!(state["phase"], "complete");
}

#[test]
fn a_postponed_own_run_keeps_its_row_and_changes_nothing() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("pushed");
    let generation = f.enqueue(&f.root, None, 600.0);
    let cursor = f.cursor();
    let record = publication_paths(&f.root).0;
    let before = fs::read(&record).ok();
    unsafe {
        env::set_var("SCRIPTURA_TEST_WORKER_TIMEOUT_SECS", "1500");
        env::set_var("SCRIPTURA_TEST_FIXUP_MIN_SECS", "100000");
    }
    let message = f.hook("PostToolUse").expect("見送りの通知があるはず");
    assert!(message.contains("残り時間"), "{message}");
    let rows = queue_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].generation, generation);
    assert!(
        rows[0]
            .last_message
            .as_deref()
            .unwrap_or("")
            .contains("残り時間"),
        "{:?}",
        rows[0].last_message
    );
    assert_eq!(fs::read(&record).ok(), before);
    assert_eq!(f.cursor(), cursor);
    assert!(!f.base.join("prompt.json").exists());
    normal_worker_deadline();
    assert_eq!(f.hook("PostToolUse"), None);
    assert!(queue_rows().is_empty());
    assert_eq!(f.state()["phase"], "complete");
}

#[test]
fn the_queue_is_left_alone_when_no_worker_can_start() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    let b = f.second_repo();
    push_in(&b, "b one");
    f.enqueue(&b, None, 600.0);
    unsafe {
        env::set_var("SCRIPTURA_TEST_WORKER_TIMEOUT_SECS", "1500");
        env::set_var("SCRIPTURA_TEST_FIXUP_MIN_SECS", "100000");
    }
    assert_eq!(f.hook("PostToolUse"), None);
    let rows = queue_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].attempts, 0, "処理を始めていない");
    assert_eq!(rows[0].last_message, None);
    assert!(!f.base.join("prompt.json").exists());
}

#[test]
fn a_shortened_worker_deadline_leaves_a_row_to_its_live_waiter_only() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    let b = f.second_repo();
    push_in(&b, "b one");
    f.writes(json!({readme_of(&b): "b documented"}));
    unsafe { env::set_var("SCRIPTURA_TEST_WORKER_TIMEOUT_SECS", "1500") };
    let alive = scriptura::activity::self_identity().expect("自分のプロセスを確認できるはず");
    f.enqueue(&b, Some(alive), 100_000.0);
    assert_eq!(f.hook("PostToolUse"), None);
    let rows = queue_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].attempts, 0);
    assert!(!f.base.join("prompt.json").exists());
    f.enqueue(&b, Some((u32::MAX - 1, 1)), 100_000.0);
    assert_eq!(f.hook("PostToolUse"), None);
    assert!(queue_rows().is_empty());
    assert_eq!(common::git(&b, &["show", "HEAD:README.md"]), "b documented");
}

#[test]
fn a_hook_after_its_own_commit_and_push_leaves_the_queue_empty_and_starts_no_worker() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("pushed");
    f.writes(json!({readme_of(&f.root): "documented"}));
    assert_eq!(f.hook("PostToolUse"), None);
    assert_eq!(f.worker_runs(), 1);
    assert!(queue_rows().is_empty());
    let count = f.git(&["rev-list", "--count", "HEAD"]);
    assert_eq!(f.hook("PostToolUse"), None);
    assert_eq!(f.hook("SessionStart"), None);
    assert_eq!(f.worker_runs(), 1);
    assert_eq!(f.git(&["rev-list", "--count", "HEAD"]), count);
    assert!(queue_rows().is_empty());
}

#[test]
fn a_row_with_three_attempts_is_left_to_its_own_repository() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    let b = f.second_repo();
    push_in(&b, "b one");
    f.enqueue(&b, None, 600.0);
    Connection::open(state_db_path())
        .unwrap()
        .execute("UPDATE poll_queue SET attempts=3", [])
        .unwrap();
    f.writes(json!({readme_of(&b): "b documented"}));
    assert_eq!(f.hook("PostToolUse"), None);
    let rows = queue_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].attempts, 3);
    assert!(!f.base.join("prompt.json").exists());
    assert_eq!(
        handle_hook(&json!({"hook_event_name":"PostToolUse","cwd":b})).unwrap(),
        None
    );
    assert!(queue_rows().is_empty());
    assert_eq!(
        common::git(&b, &["rev-list", "--count", "HEAD"]).trim(),
        "3"
    );
}

#[test]
fn unwatched_and_excluded_rows_vanish_without_a_worker() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    let b = f.second_repo();
    push_in(&b, "b one");
    f.enqueue(&b, None, 600.0);
    f.set_config(&f.watch_config(|_| {}));
    assert_eq!(f.hook("PostToolUse"), None);
    assert!(queue_rows().is_empty());
    assert!(!f.base.join("prompt.json").exists());
    push_in(&b, "b two");
    f.enqueue(&b, None, 600.0);
    let base = f.base.to_string_lossy().into_owned();
    let excluded = b.to_string_lossy().into_owned();
    f.set_config(&f.watch_config(|w| {
        w.folders = vec![base];
        w.exclude = vec![excluded];
    }));
    assert_eq!(f.hook("PostToolUse"), None);
    assert!(queue_rows().is_empty());
    assert!(!f.base.join("prompt.json").exists());
    assert_eq!(
        common::git(&b, &["rev-list", "--count", "HEAD"]).trim(),
        "3"
    );
}

#[test]
fn a_successful_run_now_removes_the_row_and_a_busy_one_keeps_it() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    let b = f.second_repo();
    push_in(&b, "b one");
    f.enqueue(&b, None, 600.0);
    let held = hold_poll_lock();
    let busy = run_now_reported(&b, options_with(Permission::Bypass)).unwrap();
    assert!(busy.message.unwrap().contains("実行中"));
    assert_eq!(queue_rows().len(), 1);
    drop(held);
    f.writes(json!({readme_of(&b): "b documented"}));
    let report = run_now_reported(&b, options_with(Permission::Bypass)).unwrap();
    assert_eq!(report.message, None);
    assert!(queue_rows().is_empty());
}

#[test]
fn a_head_change_stop_in_a_waiting_repository_is_carried_by_its_next_row() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    let b = f.second_repo();
    let agents = b.join("AGENTS.md").to_str().unwrap().to_owned();
    unsafe { env::set_var("HOOK_STUB_HEAD_CHANGE", "1") };
    f.writes(json!({agents.clone(): "worker output"}));
    push_in(&b, "one");
    f.enqueue(&b, None, 600.0);
    let first = f.hook("PostToolUse").expect("HEAD の変更で止まるはず");
    assert!(first.contains("HEAD"), "{first}");
    assert!(queue_rows().is_empty());
    unsafe {
        env::remove_var("HOOK_STUB_HEAD_CHANGE");
        env::remove_var("HOOK_STUB_WRITES");
    }
    push_in(&b, "two");
    f.enqueue(&b, None, 600.0);
    let note = f.hook("PostToolUse").expect("引き継ぎの通知があるはず");
    assert!(
        note.contains("引き継") && note.contains("AGENTS.md"),
        "{note}"
    );
    assert!(queue_rows().is_empty());
    assert_eq!(
        common::git(&b, &["show", "HEAD:AGENTS.md"]),
        "worker output"
    );
    assert_eq!(common::git(&b, &["status", "--porcelain"]), "");
    assert_eq!(
        common::git(&b, &["rev-parse", "HEAD"]),
        common::git(&b, &["rev-parse", "origin/main"])
    );
}

const SITE_NOTE: &str = "CHANGELOG.md is being deleted";

fn site_documents() -> Vec<Document> {
    vec![
        Document::Agents,
        Document::Design,
        Document::Readme,
        Document::Changelog,
    ]
}

impl Fixture {
    /// CHANGELOG.md を push 済みで、このリポジトリを Web サイトに指定する前の環境。
    fn site_base(permission: Permission, documents: Vec<Document>) -> (Fixture, Config) {
        let config = changelog_config(permission, documents);
        let f = Fixture::with_config(Some(config.clone()));
        f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
        (f, config)
    }
    fn designate_site(&self, config: &mut Config, skip_sites: Option<bool>, root: PathBuf) {
        let settings = config
            .kinds
            .entry("changelog".into())
            .or_default()
            .changelog
            .get_or_insert_with(Default::default);
        settings.skip_sites = skip_sites;
        settings.sites = vec![root.to_string_lossy().into_owned()];
        self.set_config(config);
    }
    /// 指定済みで、起点の記録と次の push まで済んだ環境。
    fn site_fixture(permission: Permission, documents: Vec<Document>) -> Fixture {
        let (f, mut config) = Fixture::site_base(permission, documents);
        f.designate_site(&mut config, None, f.root.clone());
        f.hook("UserPromptSubmit");
        f.push_change("site");
        f
    }
    fn changelog_text(&self) -> Option<String> {
        fs::read_to_string(self.root.join("CHANGELOG.md")).ok()
    }
    fn assert_changelog_deleted_and_pushed(&self) {
        assert_eq!(self.changelog_text(), None);
        assert_eq!(self.git(&["ls-files", "--", "CHANGELOG.md"]), "");
        assert!(self.head_files().contains(&"CHANGELOG.md".to_string()));
        assert_eq!(self.head(), self.git(&["rev-parse", "origin/main"]).trim());
        assert_eq!(self.git(&["status", "--porcelain"]), "");
    }
}

#[test]
fn site_changelog_is_deleted_committed_and_pushed() {
    for permission in BOTH {
        let f = Fixture::site_fixture(permission, site_documents());
        f.writes(json!({f.readme_path(): "readme v2"}));
        assert_eq!(f.hook("Stop"), None, "{permission:?}");
        f.assert_changelog_deleted_and_pushed();
        assert!(f.head_files().contains(&"README.md".to_string()));
        let state = f.state();
        assert_eq!(state["phase"], "complete", "{state}");
        assert_eq!(state["remove"], "CHANGELOG.md");
        assert_eq!(state["kinds"], json!(["agents", "design", "readme"]));
        let prompt = f.prompt_text();
        assert!(prompt.contains(SITE_NOTE), "{prompt}");
        assert!(!prompt.contains("Keep a Changelog"), "{prompt}");
        if permission == Permission::Restricted {
            let rules = f.allowed_rules();
            assert!(!rules.iter().any(|r| r.contains("CHANGELOG")), "{rules:?}");
        }
        f.push_change("after removal");
        f.writes(json!({}));
        assert_eq!(f.hook("Stop"), None);
        assert_eq!(f.changelog_text(), None);
        assert!(!f.prompt_text().contains(SITE_NOTE));
    }
}

#[test]
fn site_changelog_that_is_tracked_with_changes_is_left_with_a_notice() {
    site_changelog_is_left_with_a_notice(&["modified", "staged", "hidden"]);
}

#[test]
fn site_changelog_that_is_not_tracked_is_left_alone() {
    site_changelog_is_left_with_a_notice(&["untracked", "ignored"]);
}

/// 追跡していてきれい、ではない CHANGELOG は消さない（ignored 以外は通知する）。
fn site_changelog_is_left_with_a_notice(cases: &[&str]) {
    for &case in cases {
        let config = changelog_config(Permission::Restricted, site_documents());
        let f = Fixture::with_config(Some(config.clone()));
        let mut config = config;
        match case {
            "modified" | "staged" | "hidden" => f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG),
            "ignored" => f.commit_push_file(".gitignore", "CHANGELOG.md\n"),
            _ => {}
        }
        f.designate_site(&mut config, None, f.root.clone());
        f.hook("UserPromptSubmit");
        f.push_change("site");
        fs::write(f.root.join("CHANGELOG.md"), "# 利用者の内容\n").unwrap();
        match case {
            "staged" => drop(f.git(&["add", "CHANGELOG.md"])),
            "hidden" => drop(f.git(&["update-index", "--assume-unchanged", "CHANGELOG.md"])),
            _ => {}
        }
        let status = f.git(&["status", "--porcelain"]);
        f.writes(json!({f.readme_path(): "readme v2"}));
        let message = f.hook("Stop").unwrap_or_default();
        assert_eq!(
            message.contains("削除せず"),
            !["ignored", "hidden"].contains(&case),
            "{case}: {message}"
        );
        assert_eq!(f.changelog_text().unwrap(), "# 利用者の内容\n", "{case}");
        assert_eq!(f.head_files(), vec!["README.md".to_string()], "{case}");
        assert_eq!(f.git(&["status", "--porcelain"]), status, "{case}");
        assert!(f.state().get("remove").is_none(), "{case}");
        assert!(!f.prompt_text().contains(SITE_NOTE), "{case}");
    }
}

#[test]
fn site_changelog_stays_when_off_not_designated_or_disabled() {
    for case in ["off", "other site", "disabled"] {
        let documents = if case == "disabled" {
            vec![Document::Readme]
        } else {
            site_documents()
        };
        let (f, mut config) = Fixture::site_base(Permission::Bypass, documents);
        match case {
            "off" => f.designate_site(&mut config, Some(false), f.root.clone()),
            "other site" => f.designate_site(&mut config, None, f.base.join("other")),
            _ => f.designate_site(&mut config, None, f.root.clone()),
        }
        f.hook("UserPromptSubmit");
        f.push_change("site");
        f.writes(json!({f.readme_path(): "readme v2"}));
        assert_eq!(f.hook("Stop"), None, "{case}");
        assert_eq!(f.changelog_text().unwrap(), KAC_CHANGELOG, "{case}");
        assert_eq!(f.head_files(), vec!["README.md".to_string()], "{case}");
        assert!(f.state().get("remove").is_none(), "{case}");
    }
}

#[test]
fn site_run_forces_the_builtin_documents_even_when_not_due() {
    let (f, mut config) = Fixture::site_base(Permission::Restricted, site_documents());
    for id in ["agents", "design", "readme"] {
        set_timing(
            &mut config,
            id,
            timing(config::When::Push, &["nomatch/**"], None),
        );
    }
    f.designate_site(&mut config, None, f.root.clone());
    f.hook("UserPromptSubmit");
    f.push_change("site");
    f.writes(json!({}));
    assert_eq!(f.hook("Stop"), None);
    f.assert_changelog_deleted_and_pushed();
    let rules = f.allowed_rules();
    for name in ["AGENTS.md", "DESIGN.md", "README.md"] {
        assert!(rules.contains(&format!("Edit(./{name})")), "{rules:?}");
    }
}

#[test]
fn site_with_only_the_changelog_kind_deletes_without_a_worker() {
    let f = Fixture::site_fixture(Permission::Restricted, vec![Document::Changelog]);
    assert_eq!(f.hook("Stop"), None);
    f.assert_changelog_deleted_and_pushed();
    assert_eq!(f.worker_runs(), 0);
}

#[test]
fn site_changelog_touched_by_the_worker_is_left_uncommitted() {
    let f = Fixture::site_fixture(Permission::Bypass, site_documents());
    f.writes(json!({f.readme_path(): "readme v2", f.changelog_path(): "# 途中の編集\n"}));
    let message = f.hook("Stop").unwrap_or_default();
    assert!(message.contains("削除せず"), "{message}");
    assert_eq!(f.changelog_text().unwrap(), "# 途中の編集\n");
    assert_eq!(f.head_files(), vec!["README.md".to_string()]);
}

#[test]
fn site_deletion_is_restored_from_head_when_the_output_is_discarded() {
    for permission in BOTH {
        let (f, mut config) =
            Fixture::site_base(permission, vec![Document::Readme, Document::Changelog]);
        f.commit_push_file("README.md", MERGE_README);
        f.commit_push_file("docs/readme/a.md", MERGE_BODY);
        f.designate_site(&mut config, None, f.root.clone());
        f.hook("UserPromptSubmit");
        f.push_change("site");
        let head = f.head();
        f.writes(json!([{f.merge_path("a.md"): ""}]));
        f.hook("Stop");
        assert_eq!(f.head(), head, "{permission:?}");
        assert!(f.state()["discarded"].is_string(), "{}", f.state());
        assert_eq!(f.changelog_text().unwrap(), KAC_CHANGELOG);
        assert_eq!(f.git(&["status", "--porcelain"]), "");
    }
}

/// worker が成功して CHANGELOG を消した直後の記録。
fn site_ready_checkpoint(f: &Fixture) -> Value {
    let mut state = f.checkpoint("ready");
    state["before"]["CHANGELOG.md"] = json!(document_hash(&f.root, "CHANGELOG.md").unwrap());
    state["after"] = state["before"].clone();
    state["after"]["CHANGELOG.md"] = Value::Null;
    state["kinds"] = json!(["agents", "design", "readme"]);
    state["remove"] = json!("CHANGELOG.md");
    fs::remove_file(f.root.join("CHANGELOG.md")).unwrap();
    state
}

#[test]
fn site_resume_deletes_only_when_the_record_and_the_setting_agree() {
    let f = Fixture::site_fixture(Permission::Restricted, site_documents());
    f.save(&mut site_ready_checkpoint(&f));
    assert_eq!(f.hook("Stop"), None);
    f.assert_changelog_deleted_and_pushed();
}

#[test]
fn site_resume_after_the_designation_is_removed_restores_the_changelog() {
    let (f, mut config) = Fixture::site_base(Permission::Restricted, site_documents());
    f.designate_site(&mut config, Some(false), f.root.clone());
    f.hook("UserPromptSubmit");
    f.push_change("site");
    let head = f.head();
    f.save(&mut site_ready_checkpoint(&f));
    f.hook("Stop");
    assert_eq!(f.changelog_text().unwrap(), KAC_CHANGELOG);
    assert_eq!(f.head(), head);
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    assert_eq!(f.state()["phase"], "complete", "{}", f.state());
}

#[test]
fn site_designated_during_an_unfinished_run_does_not_delete_on_resume() {
    let f = Fixture::site_fixture(Permission::Restricted, site_documents());
    let mut state = f.checkpoint("worker_failed");
    state["before"]["CHANGELOG.md"] = json!(document_hash(&f.root, "CHANGELOG.md").unwrap());
    state["after"] = state["before"].clone();
    state["kinds"] = json!(["agents", "design", "readme", "changelog"]);
    f.save(&mut state);
    f.writes(json!({f.readme_path(): "readme v2"}));
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.changelog_text().unwrap(), KAC_CHANGELOG);
    assert_eq!(f.head_files(), vec!["README.md".to_string()]);
    assert!(f.state().get("remove").is_none());
}

#[test]
fn site_resume_from_a_failed_worker_deletes_the_changelog() {
    let f = Fixture::site_fixture(Permission::Restricted, site_documents());
    unsafe { env::set_var("HOOK_STUB_EXIT", "1") };
    f.writes(json!({}));
    assert!(f.hook("Stop").is_some());
    assert_eq!(f.changelog_text().unwrap(), KAC_CHANGELOG);
    assert_eq!(f.state()["remove"], "CHANGELOG.md");
    unsafe { env::remove_var("HOOK_STUB_EXIT") };
    let report = run_now_reported(
        &f.root,
        MaintenanceOptions {
            changelog_site: true,
            kinds: scriptura::kinds::resolve_builtin_kinds(&site_documents()),
            documents: site_documents(),
            ..options_with(Permission::Restricted)
        },
    )
    .unwrap();
    assert_eq!(report.message, None);
    f.assert_changelog_deleted_and_pushed();
}

#[test]
fn site_deletion_left_by_a_moved_head_is_restored_before_a_new_run() {
    let (f, mut config) = Fixture::site_base(Permission::Restricted, site_documents());
    f.designate_site(&mut config, None, f.root.clone());
    f.hook("UserPromptSubmit");
    f.push_change("site");
    let mut state = site_ready_checkpoint(&f);
    state["head_changed"] = json!(true);
    f.save(&mut state);
    f.push_change("moved");
    f.writes(json!({}));
    f.hook("Stop");
    f.assert_changelog_deleted_and_pushed();
}

#[test]
fn site_run_now_narrowed_to_readme_keeps_the_changelog() {
    let f = Fixture::site_fixture(Permission::Restricted, site_documents());
    let store = config::Store::new(f.config_path(), f.base.join("store"));
    f.writes(json!({}));
    scriptura::ops::run_now_reported(&store, &f.root, Some(&[Document::Readme])).unwrap();
    assert_eq!(f.changelog_text().unwrap(), KAC_CHANGELOG);
    scriptura::ops::run_now_reported(&store, &f.root, None).unwrap();
    f.assert_changelog_deleted_and_pushed();
}

/// 開始時点はサイトだった保守（`changelog_site: true`）。
fn started_as_site() -> MaintenanceOptions {
    MaintenanceOptions {
        changelog_site: true,
        kinds: scriptura::kinds::resolve_builtin_kinds(&site_documents()),
        documents: site_documents(),
        ..options_with(Permission::Restricted)
    }
}

#[test]
fn site_designation_removed_during_the_run_keeps_the_changelog() {
    let (f, mut config) = Fixture::site_base(Permission::Restricted, site_documents());
    f.designate_site(&mut config, Some(false), f.root.clone());
    f.hook("UserPromptSubmit");
    f.push_change("site");
    f.writes(json!({f.readme_path(): "readme v2"}));
    run_now_reported(&f.root, started_as_site()).unwrap();
    assert_eq!(f.changelog_text().unwrap(), KAC_CHANGELOG);
    assert_eq!(f.head_files(), vec!["README.md".to_string()]);
    assert!(f.state().get("remove").is_none(), "{}", f.state());
    assert_eq!(f.git(&["status", "--porcelain"]), "");
}

#[test]
fn site_designation_removed_before_the_commit_restores_the_changelog() {
    let (f, mut config) = Fixture::site_base(Permission::Restricted, site_documents());
    f.designate_site(&mut config, Some(false), f.root.clone());
    f.hook("UserPromptSubmit");
    f.push_change("site");
    let head = f.head();
    f.save(&mut site_ready_checkpoint(&f));
    run_now_reported(&f.root, started_as_site()).unwrap();
    assert_eq!(f.changelog_text().unwrap(), KAC_CHANGELOG);
    assert_eq!(f.head(), head);
    assert_eq!(f.git(&["status", "--porcelain"]), "");
}

#[test]
fn site_unstaged_deletion_is_restored_after_the_designation_is_removed() {
    let (f, mut config) = Fixture::site_base(Permission::Restricted, site_documents());
    f.designate_site(&mut config, Some(false), f.root.clone());
    f.hook("UserPromptSubmit");
    f.push_change("site");
    let head = f.head();
    let mut state = site_ready_checkpoint(&f);
    state["phase"] = json!("staged");
    state["index"] = json!("ls:");
    f.save(&mut state);
    f.hook("Stop");
    assert_eq!(f.changelog_text().unwrap(), KAC_CHANGELOG);
    assert_eq!(f.head(), head);
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    assert!(f.state().get("remove").is_none(), "{}", f.state());
}

#[test]
fn site_notice_follows_the_real_spelling_and_an_uncommitted_deletion() {
    for (case, name) in [("deleted", "CHANGELOG.md"), ("untracked", "Changelog.md")] {
        let config = changelog_config(Permission::Restricted, site_documents());
        let f = Fixture::with_config(Some(config.clone()));
        let mut config = config;
        if case == "deleted" {
            f.commit_push_file(name, KAC_CHANGELOG);
        }
        f.designate_site(&mut config, None, f.root.clone());
        f.hook("UserPromptSubmit");
        f.push_change("site");
        if case == "deleted" {
            fs::remove_file(f.root.join(name)).unwrap();
        } else {
            fs::write(f.root.join(name), "# 利用者の内容\n").unwrap();
        }
        f.writes(json!({}));
        let message = f.hook("Stop").unwrap_or_default();
        assert!(message.contains(&format!("{name} は")), "{case}: {message}");
    }
}

#[test]
fn site_removal_does_not_pull_in_manual_documents() {
    let (f, mut config) = Fixture::site_base(Permission::Restricted, site_documents());
    set_timing(
        &mut config,
        "readme",
        timing(config::When::Manual, &[], None),
    );
    f.designate_site(&mut config, None, f.root.clone());
    f.hook("UserPromptSubmit");
    f.push_change("site");
    f.writes(json!({}));
    assert_eq!(f.hook("Stop"), None);
    f.assert_changelog_deleted_and_pushed();
    assert_eq!(f.state()["kinds"], json!(["agents", "design"]));
}

impl Fixture {
    /// 分割を許す README（上限 1000 文字）と、案内されている分割ファイル `docs/readme/a.md` を push した直後の環境。
    fn merge_back_fixture(permission: Permission, edit: impl FnOnce(&mut Config)) -> Fixture {
        let mut config = readme_limit_config(permission, 1000);
        edit(&mut config);
        let f = Fixture::with_config(Some(config));
        f.commit_file("README.md", MERGE_README);
        f.commit_push_file("docs/readme/a.md", MERGE_BODY);
        f.hook("UserPromptSubmit");
        f.push_change("later");
        f
    }
}

/// 最初の worker のプロンプトの `Merging back` 行。
fn merging_back_line(f: &Fixture) -> String {
    f.prompt_of_run(1)
        .lines()
        .find(|l| l.starts_with("- Merging back:"))
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn an_emptied_split_file_is_deleted_and_committed_with_its_parent() {
    for permission in BOTH {
        let f = Fixture::merge_back_fixture(permission, |_| {});
        let head = f.head();
        f.writes(json!([{
            f.readme_path(): format!("# 題\n{MERGE_BODY}"),
            f.merge_path("a.md"): "\u{feff} \n",
        }]));
        assert_eq!(f.hook("Stop"), None, "{permission:?}");
        let line = merging_back_line(&f);
        assert!(
            line.contains("README.md is at ") && line.contains("docs/readme/a.md ("),
            "{line}"
        );
        assert_ne!(f.head(), head);
        let files = f.head_files();
        assert!(
            files.contains(&"README.md".to_string())
                && files.contains(&"docs/readme/a.md".to_string()),
            "{files:?}"
        );
        assert!(!f.root.join("docs/readme").exists());
        assert_eq!(f.tracked("docs/readme"), "");
        assert_eq!(f.git(&["status", "--porcelain"]), "");
        let state = f.state();
        assert_eq!(state["phase"], "complete");
        assert!(state.get("limit_warning").is_none(), "{state}");
        assert!(state["after"]["docs/readme/a.md"].is_null());
        assert_eq!(f.worker_runs(), 1);
    }
}

#[test]
fn an_emptied_split_file_without_a_parent_change_is_discarded() {
    for permission in BOTH {
        let f = Fixture::merge_back_fixture(permission, |_| {});
        let head = f.head();
        f.writes(json!([{f.merge_path("a.md"): ""}]));
        f.hook("Stop");
        assert_eq!(f.head(), head, "{permission:?}");
        assert_eq!(
            fs::read_to_string(f.root.join("docs/readme/a.md")).unwrap(),
            MERGE_BODY
        );
        let state = f.state();
        assert_eq!(state["phase"], "complete", "{state}");
        let discarded = state["discarded"].as_str().unwrap();
        assert!(
            discarded.contains("docs/readme/a.md") && discarded.contains("失われる"),
            "{discarded}"
        );
    }
}

#[test]
fn a_split_file_deleted_by_the_worker_without_a_parent_change_is_discarded() {
    let f = Fixture::merge_back_fixture(Permission::Bypass, |_| {});
    let head = f.head();
    f.writes(json!([{f.merge_path("a.md"): null}]));
    f.hook("Stop");
    let state = f.state();
    assert_eq!(f.head(), head, "{state}");
    assert_eq!(state["phase"], "complete", "{state}");
    assert!(
        state["discarded"]
            .as_str()
            .is_some_and(|d| d.contains("docs/readme/a.md")),
        "{state}"
    );
    assert_eq!(
        fs::read_to_string(f.root.join("docs/readme/a.md")).unwrap(),
        MERGE_BODY
    );
}

#[test]
fn a_link_left_after_the_split_file_is_emptied_gets_a_fixup_then_the_file_is_deleted() {
    for permission in BOTH {
        let f = Fixture::merge_back_fixture(permission, |_| {});
        f.writes(json!([
            {
                f.readme_path(): format!("{MERGE_README}{MERGE_BODY}"),
                f.merge_path("a.md"): "",
            },
            {f.readme_path(): format!("# 題\n{MERGE_BODY}")},
        ]));
        assert_eq!(f.hook("Stop"), None, "{permission:?}");
        assert_eq!(f.worker_runs(), 2);
        let second = f.prompt_of_run(2);
        assert!(
            second.contains("README.md: it still links to `docs/readme/a.md`"),
            "{second}"
        );
        assert!(!f.root.join("docs/readme").exists());
        assert_eq!(f.tracked("docs/readme"), "");
        assert!(f.state().get("limit_warning").is_none());
    }
}

#[test]
fn new_or_reserved_name_split_files_are_never_deleted() {
    for permission in BOTH {
        let f = Fixture::merge_back_fixture(permission, |_| {});
        f.commit_file("docs/readme/AGENTS.md", "別の種類\n");
        f.push_change("again");
        f.writes(json!([{
            f.readme_path(): format!("# 題\n{MERGE_BODY}\n[AGENTS](docs/readme/AGENTS.md)\n"),
            f.merge_path("a.md"): "",
            f.merge_path("AGENTS.md"): "",
            f.merge_path("install-guide.md"): "",
        }]));
        f.hook("Stop");
        let state = f.state();
        assert_eq!(state["phase"], "complete", "{permission:?} {state}");
        assert!(!f.root.join("docs/readme/a.md").exists());
        for kept in ["AGENTS.md", "install-guide.md"] {
            assert!(f.root.join("docs/readme").join(kept).exists(), "{kept}");
        }
    }
}

#[test]
fn edited_or_untracked_split_files_are_never_deleted() {
    for permission in BOTH {
        let f = Fixture::merge_back_fixture(permission, |_| {});
        f.commit_file("docs/readme/b.md", "B\n");
        f.push_change("again");
        fs::write(f.root.join("docs/readme/b.md"), "B を編集中\n").unwrap();
        fs::write(f.root.join("docs/readme/c.md"), "").unwrap();
        f.writes(json!([{
            f.readme_path(): format!("# 題\n{MERGE_BODY}"),
            f.merge_path("a.md"): "",
        }]));
        f.hook("Stop");
        let state = f.state();
        assert_eq!(state["phase"], "complete", "{permission:?} {state}");
        assert!(state["before"].get("docs/readme/b.md").is_none());
        assert!(!f.root.join("docs/readme/a.md").exists());
        assert_eq!(
            fs::read_to_string(f.root.join("docs/readme/b.md")).unwrap(),
            "B を編集中\n"
        );
        assert!(f.root.join("docs/readme/c.md").exists());
    }
}

#[test]
fn a_deleted_split_file_is_restored_when_another_hard_violation_discards_the_output() {
    for permission in BOTH {
        let f = Fixture::merge_back_fixture(permission, |c| {
            c.defaults.documents = vec![Document::Readme, Document::Changelog];
        });
        f.commit_push_file("CHANGELOG.md", KAC_CHANGELOG);
        f.push_change("changelog");
        let head = f.head();
        f.writes(json!([{
            f.readme_path(): format!("# 題\n{MERGE_BODY}"),
            f.merge_path("a.md"): "",
            f.changelog_path(): KAC_CHANGELOG.replace("- 初版", "- 初版!"),
        }]));
        f.hook("Stop");
        assert_eq!(f.head(), head, "{permission:?}");
        let state = f.state();
        assert_eq!(state["phase"], "complete", "{state}");
        assert!(state["discarded"].is_string(), "{state}");
        assert_eq!(
            fs::read_to_string(f.root.join("docs/readme/a.md")).unwrap(),
            MERGE_BODY
        );
        assert_eq!(
            fs::read_to_string(f.root.join("README.md")).unwrap(),
            MERGE_README
        );
    }
}

impl Fixture {
    /// `sub/<file>` を commit・push して一度保守し、次の保守の前の状態にする。
    fn pushed_folder(&self, file: &str) {
        fs::create_dir(self.root.join("sub")).unwrap();
        fs::write(self.root.join("sub").join(file), "inside").unwrap();
        self.git(&["add", "sub"]);
        self.git(&["commit", "-m", "folder"]);
        self.git(&["push"]);
        self.hook("UserPromptSubmit");
        self.push_change("one");
        assert_eq!(self.hook("Stop"), None);
    }
    /// 置き換えを commit・push して、保守が最後まで進むことを確かめる。
    fn assert_replacement_is_maintained(&self) {
        self.git(&["commit", "-m", "replace"]);
        self.git(&["push"]);
        fs::remove_file(self.base.join("prompt.json")).ok();
        assert_eq!(self.hook("Stop"), None);
        assert_eq!(self.state()["phase"], "complete");
        assert_eq!(self.cursor().map(|c| c.1), Some(self.head()));
    }
}

fn a_folder_replaced_by_a_file(file: &str) {
    let f = Fixture::new();
    f.pushed_folder(file);
    f.git(&["rm", "-r", "-q", "sub"]);
    fs::write(f.root.join("sub"), "now a file").unwrap();
    f.git(&["add", "sub"]);
    f.assert_replacement_is_maintained();
}

#[test]
fn a_folder_replaced_by_a_file_of_the_same_name_does_not_stop_maintenance() {
    a_folder_replaced_by_a_file("code.txt");
}

#[test]
fn a_documented_folder_replaced_by_a_file_does_not_stop_maintenance() {
    a_folder_replaced_by_a_file("AGENTS.md");
}

#[test]
fn a_folder_replaced_by_a_submodule_does_not_stop_or_pick_up_its_documents() {
    let f = Fixture::new();
    f.pushed_folder("code.txt");
    f.git(&["rm", "-r", "-q", "sub"]);
    let sub = f.root.join("sub");
    fs::create_dir(&sub).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&sub)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
    };
    run(&["init", "-q"]);
    fs::write(sub.join("AGENTS.md"), "inner").unwrap();
    run(&["add", "AGENTS.md"]);
    run(&[
        "-c",
        "user.name=x",
        "-c",
        "user.email=x@example.invalid",
        "commit",
        "-q",
        "-m",
        "inner",
    ]);
    f.git(&["add", "sub"]);
    f.assert_replacement_is_maintained();
    let prompt = f.prompt_record().to_string();
    assert!(!prompt.contains("sub/AGENTS.md"), "{prompt}");
}

#[test]
fn a_recorded_folder_that_became_a_file_is_not_restored_to_the_checks() {
    let f = Fixture::new();
    fs::write(f.root.join("gone"), "now a file").unwrap();
    f.git(&["add", "gone"]);
    f.git(&["commit", "-m", "file"]);
    f.git(&["push"]);
    let mut state = f.checkpoint("ready");
    state["validation_dirs"] = json!(["gone"]);
    fs::write(f.root.join("AGENTS.md"), "worker output").unwrap();
    state["after"]["AGENTS.md"] = json!(document_hash(&f.root, "AGENTS.md").unwrap());
    f.save(&mut state);
    assert_eq!(f.maintain(), None);
    assert_eq!(f.own_commits_on_remote(), 1);
}

#[test]
fn a_record_whose_worker_never_started_is_recreated_after_head_moved() {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_pending");
    state["error"] = json!("layout");
    f.save(&mut state);
    f.push_change("fixed");
    assert_eq!(f.maintain(), None);
    let state = f.state();
    assert_eq!(state["phase"], "complete", "{state}");
    assert_eq!(state["head"], json!(f.head()));
}

#[test]
fn a_user_edit_before_the_worker_started_is_kept_and_maintenance_moves_on() {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_pending");
    f.save(&mut state);
    fs::write(f.root.join("AGENTS.md"), "USER EDIT").unwrap();
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(
        fs::read_to_string(f.root.join("AGENTS.md")).unwrap(),
        "USER EDIT"
    );
}

/// 引き継ぎのある `worker_pending`（前の worker の出力 `carried output` が作業ツリーにある）の後で HEAD が進む。
fn a_carrying_record_after_head_moved(current: &str) -> Fixture {
    let f = Fixture::new();
    let mut state = f.checkpoint("worker_pending");
    state["after"]["AGENTS.md"] = json!(hash("carried output"));
    state["carried"] = json!(["AGENTS.md"]);
    state["ignored_before"] = json!([]);
    f.save(&mut state);
    fs::write(f.root.join("AGENTS.md"), current).unwrap();
    f.push_change("moved");
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["phase"], "complete");
    f
}

#[test]
fn a_carrying_record_whose_worker_never_started_is_carried_again() {
    let f = a_carrying_record_after_head_moved("carried output");
    assert_eq!(f.state()["carried"], json!(["AGENTS.md"]));
    assert_eq!(f.git(&["show", "HEAD:AGENTS.md"]), "carried output");
}

#[test]
fn a_carrying_record_edited_by_the_user_leaves_the_edit() {
    let f = a_carrying_record_after_head_moved("USER EDIT");
    f.assert_output_left("USER EDIT");
}

#[test]
fn a_discarded_record_also_covers_the_kinds_that_are_due_now() {
    let f = Fixture::new();
    fs::write(f.root.join("DESIGN.md"), "design").unwrap();
    f.git(&["add", "DESIGN.md"]);
    f.commit_readme(b"changed readme");
    f.hook("UserPromptSubmit");
    f.push_change("one");
    let mut state = f.checkpoint("ready");
    state["kinds"] = json!(["agents"]);
    f.save(&mut state);
    f.push_change("two");
    let note = f.hook("Stop").expect("記録を捨てた通知");
    assert_eq!(f.state()["phase"], "complete", "{note}");
    assert_eq!(f.state()["kinds"], json!(["agents", "design", "readme"]));
    let before = f.state()["before"].clone();
    for name in ["AGENTS.md", "DESIGN.md", "README.md"] {
        assert!(before.get(name).is_some(), "{before}");
    }
}

impl Fixture {
    /// worker が AGENTS.md を書き換え、commit・push まで済んだ状態にする。
    fn maintained_once(&self) {
        self.hook("UserPromptSubmit");
        self.push_change("one");
        self.writes(json!({agents_path(self): "maintained"}));
        assert_eq!(self.hook("Stop"), None);
        unsafe { env::remove_var("HOOK_STUB_WRITES") };
        assert!(!self.state()["commit"].as_str().unwrap().is_empty());
    }
}

#[test]
fn a_renamed_remote_after_the_publication_does_not_stop_maintenance() {
    let f = Fixture::new();
    f.maintained_once();
    f.git(&["remote", "rename", "origin", "upstream"]);
    f.push_change("two");
    assert_eq!(f.hook("Stop"), None);
}

const MISSING_COMMIT: &str = "0123456789012345678901234567890123456789";

#[test]
fn a_previous_position_whose_object_is_gone_is_treated_as_unknown() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    assert_eq!(f.hook("Stop"), None);
    Connection::open(state_db_path())
        .unwrap()
        .execute("UPDATE poll_cursors SET pushed_commit=?1", [MISSING_COMMIT])
        .unwrap();
    f.push_change("two");
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.cursor().map(|c| c.1), Some(f.head()));
}

#[test]
fn a_recorded_commit_whose_object_is_gone_does_not_stop_maintenance() {
    let f = Fixture::new();
    f.maintained_once();
    let mut state = f.state();
    state["commit"] = json!(MISSING_COMMIT);
    f.save(&mut state);
    f.push_change("two");
    assert_eq!(f.hook("Stop"), None);
}

#[test]
fn run_now_maintains_commits_pulled_from_others_and_refuses_an_unpushed_head() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    assert_eq!(f.hook("Stop"), None);
    f.stub_git();
    f.bot_push("source.txt");
    f.git(&["pull", "-q", "--ff-only"]);
    fs::remove_file(f.base.join("prompt.json")).ok();
    let options = options_with(Permission::Bypass);
    assert_eq!(run_now(&f.root, options.clone()).unwrap(), None);
    assert!(f.base.join("prompt.json").exists(), "保守していない");

    fs::write(f.root.join("source.txt"), "not pushed").unwrap();
    f.git(&["commit", "-q", "-am", "local"]);
    let message = run_now(&f.root, options).unwrap().expect("断るはず");
    assert!(message.contains("先頭と一致しない"), "{message}");
}

#[test]
fn run_now_explains_why_it_did_nothing_when_upstream_is_ahead_or_unknown() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    assert_eq!(f.hook("Stop"), None);
    f.stub_git();
    f.bot_push("source.txt");
    f.git(&["fetch", "-q"]);
    fs::remove_file(f.base.join("prompt.json")).ok();
    let options = options_with(Permission::Bypass);
    let message = run_now(&f.root, options.clone())
        .unwrap()
        .expect("断るはず");
    assert!(message.contains("pull または push"), "{message}");

    f.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
    let message = run_now(&f.root, options).unwrap().expect("断るはず");
    assert!(message.contains("現在位置を確認できない"), "{message}");
    assert!(!f.base.join("prompt.json").exists());
}

#[test]
fn run_now_reports_an_unfinished_record_it_could_not_resume() {
    let config = kinds_config(|_| {});
    let f = Fixture::with_config(Some(config.clone()));
    f.hook("UserPromptSubmit");
    f.push_change("one");
    f.stub_git();
    f.writes(json!({f.root.join("README.md").to_str().unwrap(): "changed"}));
    unsafe { env::set_var("HOOK_GIT_FAIL_COMMIT", "1") };
    f.hook("Stop").expect("commit の失敗で止まるはず");
    let record = f.state();
    assert_ne!(record["phase"], "complete", "{record}");
    let cursor = f.cursor();
    let documents = vec![Document::Custom("architecture".into())];
    let options = MaintenanceOptions {
        kinds: scriptura::kinds::resolve_kinds(&config, &documents),
        documents,
        ..options_with(Permission::Bypass)
    };
    let message = run_now(&f.root, options).unwrap().expect("知らせるはず");
    assert!(message.contains("未完了の保守"), "{message}");
    assert_eq!(f.state(), record);
    assert_eq!(f.cursor(), cursor);
}

#[test]
fn run_now_resuming_a_caught_up_record_keeps_the_commits_between_in_the_next_range() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    f.stub_git();
    f.bot_push("source.txt");
    f.writes(json!({agents_path(&f): "changed"}));
    unsafe { env::set_var("HOOK_GIT_FAIL_COMMIT", "1") };
    f.hook("Stop").expect("commit の失敗で止まるはず");
    let started_from = f.state()["moved_from"].as_str().unwrap().to_owned();
    unsafe {
        env::remove_var("HOOK_GIT_FAIL_COMMIT");
        env::remove_var("HOOK_STUB_WRITES");
    }
    f.git(&["fetch", "-q"]);
    assert_eq!(
        run_now(&f.root, options_with(Permission::Bypass)).unwrap(),
        None
    );
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.cursor().map(|c| c.1), Some(started_from));
}

#[test]
fn a_tag_named_like_the_branch_does_not_disable_maintenance() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.git(&["tag", "main"]);
    f.push_change("one");
    f.writes(json!({agents_path(&f): "maintained"}));
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.git(&["show", "HEAD:AGENTS.md"]), "maintained");
    assert_eq!(f.remote_head().trim(), f.head());
}

/// autocrlf のリポジトリで、README は改行だけ、`agents` があれば AGENTS.md は内容も変えた記録を公開する。
fn publish_a_line_ending_change(agents: Option<&str>) -> Fixture {
    let f = Fixture::new();
    f.commit_readme(b"a\nb\n");
    f.git(&["config", "core.autocrlf", "true"]);
    let mut state = f.checkpoint("ready");
    fs::write(f.root.join("README.md"), b"a\r\nb\r\n").unwrap();
    state["after"]["README.md"] = json!(document_hash(&f.root, "README.md").unwrap());
    if let Some(body) = agents {
        fs::write(f.root.join("AGENTS.md"), body).unwrap();
        state["after"]["AGENTS.md"] = json!(document_hash(&f.root, "AGENTS.md").unwrap());
    }
    f.save(&mut state);
    assert_eq!(f.maintain(), None);
    assert_eq!(f.state()["phase"], "complete");
    f
}

#[test]
fn an_output_that_only_changed_line_endings_completes_without_a_commit() {
    let f = publish_a_line_ending_change(None);
    assert_eq!(f.own_commits_on_remote(), 0);
}

#[test]
fn a_line_ending_only_document_is_left_out_of_the_commit() {
    let f = publish_a_line_ending_change(Some("changed\n"));
    assert_eq!(f.own_commits_on_remote(), 1);
    assert_eq!(f.head_files(), vec!["AGENTS.md".to_string()]);
}

#[test]
fn a_tracked_name_that_is_not_utf8_does_not_stop_maintenance() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    let oid = f.git(&["rev-parse", "HEAD:source.txt"]);
    let mut entry = format!("100644 {}\tbad", oid.trim()).into_bytes();
    entry.extend_from_slice(b"\xff.txt\n");
    let mut child = Command::new("git")
        .arg("-C")
        .arg(&f.root)
        .args(["update-index", "--index-info"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&entry).unwrap();
    assert!(child.wait().unwrap().success());
    f.git(&["commit", "-q", "-m", "bytes"]);
    f.git(&["push"]);
    f.writes(json!({agents_path(&f): "maintained"}));
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.git(&["show", "HEAD:AGENTS.md"]), "maintained");
}

#[test]
fn a_cwd_spelled_through_a_link_above_the_repository_is_accepted() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    let alias = f.base.join("alias");
    #[cfg(windows)]
    assert!(
        Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&alias)
            .arg(&f.root)
            .stdout(Stdio::null())
            .status()
            .unwrap()
            .success()
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(&f.root, &alias).unwrap();
    let result = handle_hook(&json!({"hook_event_name":"Stop","cwd":alias})).unwrap();
    #[cfg(windows)]
    fs::remove_dir(&alias).unwrap();
    #[cfg(unix)]
    fs::remove_file(&alias).unwrap();
    assert_eq!(result, None);
    assert!(f.base.join("prompt.json").exists());
}

#[test]
fn github_ssh_over_https_port_host_is_the_same_repository() {
    for url in [
        "ssh://git@ssh.github.com:443/owner/repo.git",
        "git@ssh.github.com:owner/repo.git",
    ] {
        assert_eq!(
            github_repository(url).unwrap(),
            Some("owner/repo".into()),
            "{url}"
        );
    }
}

#[test]
fn an_external_pr_is_found_after_the_repository_was_renamed() {
    let f = Fixture::new();
    f.git(&[
        "remote",
        "set-url",
        "--push",
        "origin",
        "https://github.com/owner/old.git",
    ]);
    let mut response = json!({"data":{"repository":{"nameWithOwner":"owner/new","ref":{"associatedPullRequests":{"nodes":[{"isCrossRepository":true,"headRefName":"main","headRepository":{"nameWithOwner":"owner/new"},"baseRepository":{"nameWithOwner":"other/repo"}}],"pageInfo":{"hasNextPage":false}}}}}});
    unsafe { env::set_var("HOOK_STUB_GH_JSON", response.to_string()) };
    let message = external_pr_error(&f.root, "origin", "refs/heads/main").unwrap();
    assert!(!message.contains("不明"), "{message}");
    response["data"]["repository"]
        .as_object_mut()
        .unwrap()
        .remove("nameWithOwner");
    unsafe { env::set_var("HOOK_STUB_GH_JSON", response.to_string()) };
    let message = external_pr_error(&f.root, "origin", "refs/heads/main").unwrap();
    assert!(message.contains("不明"), "{message}");
}

#[test]
fn a_push_that_arrived_but_reported_a_failure_completes() {
    let f = Fixture::new();
    f.hook("UserPromptSubmit");
    f.push_change("one");
    f.git(&[
        "config",
        "remote.origin.receivepack",
        "sh -c 'git-receive-pack \"$0\"; exit 1'",
    ]);
    f.writes(json!({agents_path(&f): "maintained"}));
    assert_eq!(f.hook("Stop"), None);
    assert_eq!(f.state()["phase"], "complete");
    assert_eq!(f.remote_head().trim(), f.head());
}
