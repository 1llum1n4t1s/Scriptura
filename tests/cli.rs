//! 利用者向け CLI（src/cli.rs・src/doctor.rs・connect の --remove）の契約テスト。
//!
//! 隔離: すべてのコマンドは子プロセスとして実行し、環境変数 `SCRIPTURA_HOME` / `SCRIPTURA_CONFIG` /
//! `SCRIPTURA_DB` / `CLAUDE_CONFIG_DIR` / `LOCALAPPDATA` を一時フォルダーへ向ける。実環境の設定・状態・
//! `~/.claude` は読み書きしない。`claude` / `gh` は既存のスタブ（本物の Claude は呼ばない）。
//! 環境変数は各子プロセスにだけ渡すので、テスト同士は干渉しない。例外は `GIT_CONFIG_GLOBAL`
//! （`Fx::new` が利用者のグローバル git 設定を隔離する。nextest はテストごとに別プロセス）。
//! fixture の置き場は `SCRIPTURA_TEST_BASE`（未指定なら既存テストと同じ `validation/`）。
//! 作業フォルダーはテストの終わりに消す（残すときは `SCRIPTURA_KEEP_TEST_DIRS`。`tests/common/mod.rs`）。
#![cfg(feature = "test-support")]
mod common;
use common::Scratch;
use scriptura::config::{self, Config, Loaded};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static COUNTER: AtomicUsize = AtomicUsize::new(0);
const EXE: &str = env!("CARGO_BIN_EXE_scriptura");

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Out {
    fn json(&self) -> Value {
        serde_json::from_str(&self.stdout).unwrap_or_else(|e| {
            panic!(
                "JSON ではありません（{e}）:\n{}\n{}",
                self.stdout, self.stderr
            )
        })
    }
}

struct Fx {
    base: PathBuf,
    repo: PathBuf,
    /// 最後に手放す（テストの成否を問わず、作業フォルダーを消す）
    _scratch: Scratch,
}

fn same_path(a: impl AsRef<Path>, b: impl AsRef<Path>) -> bool {
    fs::canonicalize(a).unwrap() == fs::canonicalize(b).unwrap()
}

impl Fx {
    /// 空の一時環境と、push 済みの Git リポジトリ（main が upstream を持つ）を作る。
    fn new() -> Self {
        let scratch = Scratch::create(
            &common::base_dir(),
            "cli-",
            &format!(
                "{}-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::SeqCst),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ),
        );
        let base = scratch.to_path_buf();
        common::isolate_git_config(&base);
        for dir in ["bin", "home", "claude", "localappdata", "state"] {
            fs::create_dir_all(base.join(dir)).unwrap();
        }
        let stub = if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        };
        fs::copy(
            env!("CARGO_BIN_EXE_hook-test-stub"),
            base.join("bin").join(stub),
        )
        .unwrap();
        let repo = base.join("repo");
        let fx = Self {
            base,
            repo,
            _scratch: scratch,
        };
        let bare = fx.base.join("remote.git");
        fx.make_repo(&fx.repo);
        git_global(&["init", "--bare", "-b", "main", bare.to_str().unwrap()]);
        fx.git(&["remote", "add", "origin", bare.to_str().unwrap()]);
        fx.git(&["push", "-u", "origin", "main"]);
        fx
    }

    /// remote の無い Git リポジトリ（1 コミット）を作る。
    fn make_repo(&self, path: &Path) {
        fs::create_dir_all(path).unwrap();
        let g = |args: &[&str]| common::git(path, args);
        g(&["init", "-b", "main"]);
        g(&["config", "user.email", "test@example.invalid"]);
        g(&["config", "user.name", "CLI fixture"]);
        g(&["config", "core.autocrlf", "false"]);
        fs::write(path.join("source.txt"), "initial").unwrap();
        fs::write(path.join("README.md"), "readme").unwrap();
        g(&["add", "."]);
        g(&["commit", "-m", "initial"]);
    }

    /// 専用の bare remote を持ち、main が upstream を持つ Git リポジトリ（enable できる状態）を作る。
    fn make_pushed_repo(&self, path: &Path) {
        self.make_repo(path);
        let bare = path.with_extension("remote.git");
        git_global(&["init", "--bare", "-b", "main", bare.to_str().unwrap()]);
        common::git(path, &["remote", "add", "origin", bare.to_str().unwrap()]);
        common::git(path, &["push", "-u", "origin", "main"]);
    }

    fn git(&self, args: &[&str]) -> String {
        common::git(&self.repo, args)
    }

    fn config_path(&self) -> PathBuf {
        self.base.join("config.toml")
    }

    fn settings_path(&self) -> PathBuf {
        self.base.join("claude").join("settings.json")
    }

    fn state_db(&self) -> PathBuf {
        self.base.join("state").join("state.sqlite3")
    }

    /// 子プロセスとして scriptura を実行する。
    fn exec(
        &self,
        args: &[&str],
        extra: &[(&str, &str)],
        stdin: Option<&str>,
        cwd: Option<&Path>,
    ) -> Out {
        self.exec_program(Path::new(EXE), args, extra, stdin, cwd)
    }

    /// 任意の実行ファイルを、exec と同じ隔離環境（PATH・LOCALAPPDATA・設定・状態）で実行する。
    fn exec_program(
        &self,
        program: &Path,
        args: &[&str],
        extra: &[(&str, &str)],
        stdin: Option<&str>,
        cwd: Option<&Path>,
    ) -> Out {
        let mut c = Command::new(program);
        c.args(args)
            .current_dir(cwd.unwrap_or(&self.base))
            .env("SCRIPTURA_HOME", self.base.join("home"))
            .env("SCRIPTURA_CONFIG", self.config_path())
            .env("SCRIPTURA_DB", self.state_db())
            .env("CLAUDE_CONFIG_DIR", self.base.join("claude"))
            .env("LOCALAPPDATA", self.base.join("localappdata"))
            .env("HOOK_STUB_PROMPT", self.base.join("prompt.json"))
            .env(
                "PATH",
                env::join_paths(
                    std::iter::once(self.base.join("bin"))
                        .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
                )
                .unwrap(),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for key in [
            "CLAUDECODE",
            "CLAUDE_CODE_ENTRYPOINT",
            "CLAUDE_CODE_SIMPLE",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "HOOK_STUB_WRITES",
            "HOOK_STUB_EXIT",
            "HOOK_STUB_AUTH_JSON",
            "HOOK_STUB_AUTH_EXIT",
            "HOOK_STUB_AUTH_STDERR",
            "HOOK_STUB_AUTH_LOG",
        ] {
            c.env_remove(key);
        }
        for (k, v) in extra {
            c.env(k, v);
        }
        let mut child = c.spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        if let Some(text) = stdin {
            input.write_all(text.as_bytes()).unwrap();
        }
        drop(input);
        let out = child.wait_with_output().unwrap();
        Out {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    fn run(&self, args: &[&str]) -> Out {
        self.exec(args, &[], None, None)
    }

    /// 既定のリポジトリを監視フォルダーに足す（JSON 出力）。
    fn watch_repo(&self) -> Out {
        self.watch_add(&self.repo)
    }

    fn watch_add(&self, folder: &Path) -> Out {
        self.run(&["watch", "add", "--path", folder.to_str().unwrap(), "--json"])
    }

    /// 設定の対象の文書（`defaults.documents`）を置き換える。設定が無ければ作る。
    fn set_documents(&self, documents: Vec<config::Document>) {
        let mut config = match config::load_from(&self.config_path()) {
            Loaded::Ok(c) => c,
            _ => Config::default(),
        };
        config.defaults.documents = documents;
        config::save_to(&self.config_path(), &config).unwrap();
    }

    fn config(&self) -> Config {
        match config::load_from(&self.config_path()) {
            Loaded::Ok(c) => c,
            other => panic!("設定を読めません: {other:?}"),
        }
    }

    /// source.txt を変更して commit・push する。
    fn push_change(&self, body: &str) {
        fs::write(self.repo.join("source.txt"), body).unwrap();
        self.git(&["add", "source.txt"]);
        self.git(&["commit", "-m", body]);
        self.git(&["push"]);
    }

    fn hook(&self, extra: &[(&str, &str)]) -> Out {
        let payload = json!({"hook_event_name": "Stop", "cwd": self.repo}).to_string();
        self.exec(&["hook"], extra, Some(&payload), None)
    }

    fn write_settings(&self, value: &Value) {
        fs::write(
            self.settings_path(),
            serde_json::to_vec_pretty(value).unwrap(),
        )
        .unwrap();
    }
}

fn git_global(args: &[&str]) {
    let r = Command::new("git").args(args).output().unwrap();
    assert!(
        r.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&r.stderr)
    );
}

fn item<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == id)
        .unwrap_or_else(|| panic!("診断項目 {id} がありません: {report}"))
}

#[test]
fn removed_registration_commands_are_refused_with_a_dedicated_error() {
    let fx = Fx::new();
    let repo = fx.repo.to_str().unwrap();
    for command in ["enable", "disable"] {
        for extra in [
            vec![],
            vec!["--repo", repo],
            vec!["--mode", "push"],
            vec!["--accept-consent=1"],
            vec!["--bogus", "x"],
        ] {
            let mut args = vec![command, "--json"];
            args.extend(extra.iter());
            let out = fx.run(&args);
            assert_eq!(out.code, 1, "{command} {extra:?}");
            let message = out.json()["error"].as_str().unwrap().to_string();
            assert!(
                message.contains("廃止")
                    && message.contains(command)
                    && message.contains("scriptura watch add"),
                "{message}"
            );
            assert!(!message.contains("不明なオプション"), "{message}");
        }
    }
    let out = fx.run(&["enable", "--repo", repo]);
    assert_eq!(out.code, 1);
    assert!(out.stdout.is_empty() && out.stderr.contains("廃止"));
    for command in ["review", "apply", "discard"] {
        for extra in [vec![], vec!["--repo", repo], vec!["latest", "x"]] {
            let mut args = vec![command, "--json"];
            args.extend(extra.iter());
            let out = fx.run(&args);
            assert_eq!(out.code, 1, "{command} {extra:?}");
            let message = out.json()["error"].as_str().unwrap().to_string();
            assert!(
                message.contains("廃止")
                    && message.contains("git apply")
                    && message.contains(command),
                "{message}"
            );
        }
    }
    assert!(!fx.config_path().exists());
    assert!(!fx.state_db().exists());
    let out = fx.run(&["watch", "add", "--bogus", "x", "--json"]);
    assert!(
        out.json()["error"]
            .as_str()
            .unwrap()
            .contains("不明なオプション")
    );
}

/// 状態 DB に記録された「監視の範囲が広がった時刻」。記録が無ければ None（状態 DB は作らない）。
fn expanded_at(fx: &Fx) -> Option<f64> {
    if !fx.state_db().exists() {
        return None;
    }
    let db = rusqlite::Connection::open(fx.state_db()).ok()?;
    db.query_row(
        "SELECT CAST(value AS REAL) FROM poll_metadata WHERE name='watch_expanded_at'",
        [],
        |r| r.get::<_, f64>(0),
    )
    .ok()
}

#[test]
fn watch_add_creates_a_schema_4_config_and_records_the_expansion() {
    let fx = Fx::new();
    assert!(expanded_at(&fx).is_none());
    let out = fx.watch_repo();
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let v = out.json();
    assert_eq!(v["ok"], true);
    assert_eq!(v["action"], "add");
    assert_eq!(v["changed"], true);
    assert!(same_path(v["path"].as_str().unwrap(), &fx.repo));
    assert!(same_path(
        v["configPath"].as_str().unwrap(),
        fx.config_path()
    ));
    assert_eq!(v["watch"]["folders"].as_array().unwrap().len(), 1);
    assert!(same_path(
        v["watch"]["folders"][0].as_str().unwrap(),
        &fx.repo
    ));
    assert_eq!(v["watch"]["exclude"], json!([]));
    assert_eq!(v["watch"]["branches"], json!([]));
    assert_eq!(v["watch"]["effectiveBranches"], json!(["main", "master"]));
    let config = fx.config();
    assert_eq!(config.schema, 4);
    assert!(
        fs::read_to_string(fx.config_path())
            .unwrap()
            .contains("schema = 4")
    );
    assert_eq!(config.watch.folders.len(), 1);
    let first = expanded_at(&fx).expect("範囲の拡大が記録されていません");
    assert!(first > 0.0);
    let again = fx.watch_repo().json();
    assert_eq!(again["changed"], false);
    assert_eq!(fx.config().watch.folders.len(), 1);
    assert_eq!(expanded_at(&fx), Some(first));
    let human = fx.run(&["watch", "add", "--path", fx.repo.to_str().unwrap()]);
    assert_eq!(human.code, 0, "{}", human.stderr);
    assert!(
        human.stdout.contains("監視フォルダーを追加しました")
            && human.stdout.contains("変更なし")
            && human.stdout.contains("監視フォルダー:")
            && human.stdout.contains("対象ブランチ:"),
        "{}",
        human.stdout
    );
    let out = fx.exec(
        &["watch", "add", "--path", ".", "--json"],
        &[],
        None,
        Some(&fx.repo),
    );
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.json()["changed"], false);
    let other = fx.base.join("other-folder");
    fs::create_dir_all(&other).unwrap();
    let v = fx.watch_add(&other).json();
    assert_eq!(v["changed"], true);
    assert_eq!(fx.config().watch.folders.len(), 2);
    assert!(expanded_at(&fx).unwrap() >= first);
    let leftovers: Vec<_> = fs::read_dir(&fx.base)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn invalid_watch_requests_are_refused_without_creating_anything() {
    let fx = Fx::new();
    let missing = fx.base.join("nowhere");
    let out = fx.watch_add(&missing);
    assert_eq!(out.code, 1);
    assert!(
        out.json()["error"]
            .as_str()
            .unwrap()
            .contains("フォルダーが存在しない")
    );
    let out = fx.watch_add(&fx.repo.join("source.txt"));
    assert_eq!(out.code, 1);
    let out = fx.run(&["watch", "add", "--json"]);
    assert_eq!(out.code, 1);
    assert!(out.json()["error"].as_str().unwrap().contains("--path"));
    for words in [vec!["watch", "--json"], vec!["watch", "bogus", "--json"]] {
        let out = fx.run(&words);
        assert_eq!(out.code, 1, "{words:?}");
        assert!(out.json()["error"].as_str().unwrap().contains("使い方"));
    }
    let out = fx.run(&["watch", "branches", "set", ",", "--json"]);
    assert_eq!(out.code, 1);
    let repo = fx.repo.to_str().unwrap();
    for words in [
        vec!["watch", "remove", "--path", repo, "--json"],
        vec!["watch", "exclude", "remove", "--path", repo, "--json"],
        vec!["watch", "list", "--json"],
    ] {
        let out = fx.run(&words);
        assert_eq!(out.code, 0, "{words:?}: {}", out.stderr);
    }
    assert!(!fx.config_path().exists(), "設定を作ってはいけない");
    assert!(!fx.state_db().exists(), "状態 DB を作ってはいけない");
}

#[test]
fn watch_list_remove_and_exclude_update_the_scope() {
    let fx = Fx::new();
    let repo = fx.repo.to_str().unwrap();
    let v = fx.run(&["watch", "list", "--json"]).json();
    assert_eq!(v["action"], "list");
    assert_eq!(v["watch"]["folders"], json!([]));
    assert_eq!(v["watch"]["effectiveBranches"], json!(["main", "master"]));
    assert_eq!(fx.watch_repo().code, 0);
    let human = fx.run(&["watch", "list"]);
    assert_eq!(human.code, 0, "{}", human.stderr);
    assert!(
        human.stdout.contains("監視フォルダー:") && human.stdout.contains("repo"),
        "{}",
        human.stdout
    );
    let before = expanded_at(&fx).unwrap();
    let v = fx
        .run(&["watch", "exclude", "add", "--path", repo, "--json"])
        .json();
    assert_eq!(v["action"], "exclude-add");
    assert_eq!(v["changed"], true);
    assert_eq!(v["watch"]["exclude"].as_array().unwrap().len(), 1);
    assert_eq!(
        fx.run(&["watch", "exclude", "add", "--path", repo, "--json"])
            .json()["changed"],
        false
    );
    assert_eq!(expanded_at(&fx), Some(before));
    let v = fx
        .run(&["watch", "exclude", "remove", "--path", repo, "--json"])
        .json();
    assert_eq!(v["action"], "exclude-remove");
    assert_eq!(v["changed"], true);
    assert_eq!(v["watch"]["exclude"], json!([]));
    assert!(expanded_at(&fx).unwrap() > before);
    let kept = expanded_at(&fx);
    let v = fx
        .run(&["watch", "remove", "--path", repo, "--json"])
        .json();
    assert_eq!(v["action"], "remove");
    assert_eq!(v["changed"], true);
    assert_eq!(v["watch"]["folders"], json!([]));
    assert!(fx.config().watch.folders.is_empty());
    assert_eq!(fx.config().schema, 4);
    assert_eq!(expanded_at(&fx), kept);
    assert_eq!(
        fx.run(&["watch", "remove", "--path", repo, "--json"])
            .json()["changed"],
        false
    );
}

#[test]
fn watch_branches_set_and_reset_change_the_target_branches() {
    let fx = Fx::new();
    assert_eq!(fx.watch_repo().code, 0);
    let first = expanded_at(&fx).unwrap();
    let v = fx
        .run(&[
            "watch",
            "branches",
            "set",
            "main,",
            "release/1",
            "main",
            "--json",
        ])
        .json();
    assert_eq!(v["action"], "branches");
    assert_eq!(v["changed"], true);
    assert_eq!(v["watch"]["branches"], json!(["main", "release/1"]));
    assert_eq!(
        v["watch"]["effectiveBranches"],
        json!(["main", "release/1"])
    );
    assert_eq!(fx.config().watch.branches, ["main", "release/1"]);
    let second = expanded_at(&fx).unwrap();
    assert!(second > first);
    let same = fx.run(&["watch", "branches", "set", "main", "release/1", "--json"]);
    assert_eq!(same.json()["changed"], false);
    let v = fx
        .run(&["watch", "branches", "set", "main", "--json"])
        .json();
    assert_eq!(v["changed"], true);
    assert_eq!(expanded_at(&fx), Some(second));
    let v = fx.run(&["watch", "branches", "reset", "--json"]).json();
    assert_eq!(v["watch"]["branches"], json!([]));
    assert_eq!(v["watch"]["effectiveBranches"], json!(["main", "master"]));
    assert!(expanded_at(&fx).unwrap() > second);
    let human = fx.run(&["watch", "branches", "set", "main"]);
    assert!(
        human.stdout.contains("対象ブランチを更新しました") && human.stdout.contains("main"),
        "{}",
        human.stdout
    );
}

#[test]
fn legacy_config_is_read_without_rewriting_and_saved_as_schema_4_on_change() {
    let fx = Fx::new();
    let repo = fx.repo.to_string_lossy().replace('\\', "/");
    let old = format!("[defaults]\nmode = \"propose\"\n[[repository]]\nroot = \"{repo}\"\n");
    fs::write(fx.config_path(), &old).unwrap();
    let before = fs::read(fx.config_path()).unwrap();
    let v = fx.run(&["status", "--json"]).json();
    assert_eq!(v["legacy"]["fromSchema"], 1);
    assert_eq!(v["legacy"]["stopped"], 1);
    assert_eq!(v["watch"]["folders"], json!([]));
    let human = fx.run(&["status"]).stdout;
    assert!(human.contains("旧形式"), "{human}");
    let listed = fx.run(&["watch", "list", "--json"]).json();
    assert_eq!(listed["watch"]["folders"], json!([]));
    assert_eq!(fs::read(fx.config_path()).unwrap(), before);
    let first = fx.watch_repo();
    assert_eq!(first.code, 0);
    assert_eq!(
        first.json()["legacyMigrated"]["stopped"],
        1,
        "{}",
        first.stdout
    );
    assert_eq!(first.json()["legacyMigrated"]["policyReset"], false);
    let config = fx.config();
    assert_eq!(config.schema, 4);
    assert_eq!(config.watch.folders.len(), 1);
    let history = fx.base.join("state").join("config-history");
    let saved: Vec<_> = fs::read_dir(&history)
        .unwrap()
        .flatten()
        .map(|e| fs::read(e.path()).unwrap())
        .collect();
    assert_eq!(saved, vec![old.into_bytes()]);
    let v = fx.run(&["status", "--json"]).json();
    assert_eq!(v["legacy"], Value::Null);
    let second = fx.run(&["watch", "exclude", "add", "--path", repo.as_str(), "--json"]);
    assert_eq!(second.code, 0);
    assert!(
        second.json().get("legacyMigrated").is_none(),
        "{}",
        second.stdout
    );
}

#[test]
fn pause_on_a_legacy_config_prints_the_dropped_registrations_in_the_human_output() {
    let fx = Fx::new();
    let repo = fx.repo.to_string_lossy().replace('\\', "/");
    let old = format!("schema = 3\n[[repository]]\nroot = \"{repo}\"\n");
    fs::write(fx.config_path(), old).unwrap();
    let human = fx.run(&["pause", "--repo", repo.as_str()]);
    assert_eq!(human.code, 0, "{}", human.stderr);
    assert!(
        human.stdout.contains("一時停止しました") && human.stdout.contains("引き継いでいません"),
        "{}",
        human.stdout
    );
    let again = fx.run(&["resume", "--repo", repo.as_str()]);
    assert!(
        !again.stdout.contains("引き継いでいません"),
        "{}",
        again.stdout
    );
}

#[test]
fn resume_is_refused_when_a_parent_folder_is_excluded() {
    let fx = Fx::new();
    let repo = fx.repo.to_str().unwrap();
    assert_eq!(fx.watch_add(&fx.base).code, 0);
    let parent = fx.base.to_str().unwrap();
    assert_eq!(
        fx.run(&["watch", "exclude", "add", "--path", parent, "--json"])
            .code,
        0
    );
    let before = fs::read(fx.config_path()).unwrap();
    let out = fx.run(&["resume", "--repo", repo, "--json"]);
    assert_eq!(out.code, 1, "{}", out.stdout);
    let v = out.json();
    assert_eq!(v["ok"], false);
    let message = v["error"].as_str().unwrap();
    assert!(
        message.contains("親フォルダー") && message.contains("watch exclude remove"),
        "{message}"
    );
    assert_eq!(
        fs::read(fx.config_path()).unwrap(),
        before,
        "断るときは書かない"
    );
    assert_eq!(
        fx.run(&["watch", "exclude", "remove", "--path", parent, "--json"])
            .code,
        0
    );
    assert!(fx.config().watch.exclude.is_empty());
}

#[test]
fn run_now_refuses_a_submodule_with_a_reason() {
    let fx = Fx::new();
    let child_source = fx.base.join("child");
    fx.make_pushed_repo(&child_source);
    fx.git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        child_source.to_str().unwrap(),
        "sub",
    ]);
    let sub = fx.repo.join("sub");
    common::git(&sub, &["checkout", "-B", "main"]);
    common::git(&sub, &["branch", "--set-upstream-to=origin/main", "main"]);
    assert_eq!(fx.watch_add(&fx.base).code, 0);
    let out = fx.exec(&["run-now", "--json"], &[], None, Some(&sub));
    assert_eq!(out.code, 1, "{}", out.stdout);
    assert!(
        out.json()["error"]
            .as_str()
            .unwrap()
            .contains("サブモジュール"),
        "{}",
        out.stdout
    );
    assert!(!fx.base.join("prompt.json").exists());
}

#[test]
fn watch_commands_refuse_to_rewrite_a_broken_config() {
    let fx = Fx::new();
    let repo = fx.repo.to_str().unwrap();
    let broken = "this = is = broken\n";
    fs::write(fx.config_path(), broken).unwrap();
    for words in [
        vec!["watch", "add", "--path", repo, "--json"],
        vec!["watch", "remove", "--path", repo, "--json"],
        vec!["watch", "exclude", "add", "--path", repo, "--json"],
        vec!["watch", "branches", "set", "main", "--json"],
        vec!["pause", "--repo", repo, "--json"],
        vec!["resume", "--repo", repo, "--json"],
    ] {
        let out = fx.run(&words);
        assert_eq!(out.code, 1, "{words:?}");
        assert!(
            out.json()["error"].as_str().unwrap().contains("壊れている"),
            "{words:?}: {}",
            out.stdout
        );
    }
    let out = fx.run(&["watch", "list", "--json"]);
    assert_eq!(out.code, 1);
    assert!(out.json()["error"].as_str().unwrap().contains("読めません"));
    assert_eq!(fs::read_to_string(fx.config_path()).unwrap(), broken);
    assert!(
        !fx.state_db().exists(),
        "壊れた設定のまま範囲の拡大を記録しない"
    );
}

#[test]
fn watch_add_skips_earlier_pushes_but_processes_later_ones() {
    let fx = Fx::new();
    fx.push_change("before watch");
    assert_eq!(fx.watch_repo().code, 0);
    let prompt = fx.base.join("prompt.json");
    let out = fx.hook(&[]);
    assert_eq!(out.code, 0);
    assert!(!prompt.exists(), "監視前の push を処理してはいけない");
    std::thread::sleep(std::time::Duration::from_millis(1500));
    fx.push_change("after watch");
    let out = fx.hook(&[]);
    assert_eq!(out.code, 0);
    assert!(
        prompt.exists(),
        "監視後の push は worker が呼ばれる: {}",
        out.stdout
    );
}

#[test]
fn pause_and_resume_exclude_and_include_the_repository() {
    let fx = Fx::new();
    let repo = fx.repo.to_str().unwrap();
    assert_eq!(fx.watch_repo().code, 0);
    let before = expanded_at(&fx).unwrap();
    let out = fx.run(&["pause", "--repo", repo, "--json"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let v = out.json();
    assert_eq!(v["paused"], true);
    assert_eq!(v["changed"], true);
    assert_eq!(fx.config().watch.exclude.len(), 1);
    assert_eq!(
        fx.run(&["pause", "--repo", repo, "--json"]).json()["changed"],
        false
    );
    assert_eq!(expanded_at(&fx), Some(before));
    let out = fx.exec(&["run-now", "--json"], &[], None, Some(&fx.repo));
    assert_eq!(out.code, 1);
    assert!(out.json()["error"].as_str().unwrap().contains("対象外"));
    let out = fx.exec(&["resume", "--json"], &[], None, Some(&fx.repo));
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.json()["paused"], false);
    assert_eq!(out.json()["changed"], true);
    assert!(fx.config().watch.exclude.is_empty());
    assert!(expanded_at(&fx).unwrap() > before);
    assert_eq!(
        fx.run(&["resume", "--repo", repo, "--json"]).json()["changed"],
        false
    );
    let human = fx.run(&["pause", "--repo", repo]);
    assert!(
        human.stdout.contains("一時停止しました"),
        "{}",
        human.stdout
    );
}

#[test]
fn status_json_reports_config_watch_and_worker_without_secrets() {
    let fx = Fx::new();
    let v = fx.run(&["status", "--json"]).json();
    assert_eq!(v["ok"], true);
    assert_eq!(v["config"]["state"], "missing");
    assert_eq!(v["watch"]["folders"], json!([]));
    assert_eq!(v["watch"]["effectiveBranches"], json!(["main", "master"]));
    assert!(
        v.get("consent").is_none()
            && v.get("proposals").is_none()
            && v.get("repositories").is_none()
            && v.get("policy").is_none(),
        "{v}"
    );
    assert_eq!(v["legacy"], Value::Null);
    assert!(v["version"].is_string() && v["installed"].is_boolean());
    assert_eq!(v["installForm"], "other");
    assert_eq!(v["installed"], false);
    let human = fx.run(&["status"]);
    assert!(!human.stdout.contains("未導入"), "{}", human.stdout);
    assert!(
        human.stdout.contains("プラグイン／開発ビルド"),
        "{}",
        human.stdout
    );

    assert_eq!(fx.watch_repo().code, 0);
    assert_eq!(
        fx.run(&["watch", "branches", "set", "main"]).code,
        0,
        "ブランチの指定"
    );
    let v = fx.run(&["status", "--json"]).json();
    assert_eq!(v["config"]["state"], "ok");
    assert!(same_path(
        v["config"]["path"].as_str().unwrap(),
        fx.config_path()
    ));
    assert!(v["defaults"].get("mode").is_none(), "{v}");
    assert_eq!(v["watch"]["folders"].as_array().unwrap().len(), 1);
    assert_eq!(v["watch"]["branches"], json!(["main"]));
    assert_eq!(v["watch"]["effectiveBranches"], json!(["main"]));
    for key in ["model", "effort", "timeoutSecs", "permission", "claudePath"] {
        assert!(v["worker"].get(key).is_some(), "worker.{key}");
    }
    assert_eq!(v["worker"]["permission"], "restricted");
    assert!(v["stateDb"].is_string());
    let human = fx.run(&["status"]).stdout;
    assert!(
        human.contains("監視フォルダー:") && human.contains("対象ブランチ:"),
        "{human}"
    );

    fs::write(fx.config_path(), "broken = = =").unwrap();
    let out = fx.run(&["status", "--json"]);
    assert_eq!(out.code, 0);
    let v = out.json();
    assert_eq!(v["config"]["state"], "invalid");
    assert!(v["config"]["error"].is_string());
    let text = fx.run(&["status"]).stdout;
    assert!(text.contains("Scriptura") && !text.trim_start().starts_with('{'));
}

#[test]
fn doctor_never_prints_secret_values_and_scrubs_host_env_for_auth_status() {
    let fx = Fx::new();
    assert_eq!(fx.watch_repo().code, 0);
    let log = fx.base.join("auth-log.json");
    let out = fx.exec(
        &["doctor", "--json"],
        &[
            (
                "HOOK_STUB_AUTH_JSON",
                r#"{"loggedIn":true,"authMethod":"claude.ai","token":"sk-ant-SECRETVALUE123","email":"secret.person@example.invalid"}"#,
            ),
            ("HOOK_STUB_AUTH_STDERR", "refresh token sk-ant-STDERRSECRET456"),
            ("CLAUDE_CODE_OAUTH_TOKEN", "sk-ant-oat-ENVSECRET789"),
            ("CLAUDECODE", "1"),
            ("CLAUDE_CODE_SIMPLE", "1"),
            ("CLAUDE_CODE_ENTRYPOINT", "desktop"),
            ("ANTHROPIC_BASE_URL", "https://relay.invalid"),
            ("HOOK_STUB_AUTH_LOG", log.to_str().unwrap()),
        ],
        None,
        None,
    );
    let all = format!("{}{}", out.stdout, out.stderr);
    for secret in [
        "SECRETVALUE123",
        "STDERRSECRET456",
        "ENVSECRET789",
        "secret.person",
        "relay.invalid",
    ] {
        assert!(
            !all.contains(secret),
            "{secret} が出力に含まれています:\n{all}"
        );
    }
    let v = out.json();
    let auth = item(&v, "claudeAuth");
    assert_eq!(auth["status"], "ok", "{v}");
    assert!(auth["detail"].as_str().unwrap().contains("claude.ai"));
    let seen: Value = serde_json::from_str(&fs::read_to_string(&log).unwrap()).unwrap();
    assert_eq!(
        seen["inherited_host_env"],
        json!([]),
        "ホスト由来の環境変数が claude へ漏れています"
    );
    for i in v["items"].as_array().unwrap() {
        assert!(i["id"].is_string() && i["detail"].is_string());
        assert!(["ok", "warn", "fail", "info"].contains(&i["status"].as_str().unwrap()));
    }
}

#[test]
fn doctor_detects_not_logged_in_and_missing_claude() {
    let fx = Fx::new();
    assert_eq!(fx.watch_repo().code, 0);
    let out = fx.exec(
        &["doctor", "--json"],
        &[
            ("HOOK_STUB_AUTH_EXIT", "1"),
            ("HOOK_STUB_AUTH_JSON", r#"{"loggedIn":false}"#),
        ],
        None,
        None,
    );
    assert_eq!(out.code, 1, "fail があれば終了コードは 1");
    let v = out.json();
    assert_eq!(v["ok"], false);
    let auth = item(&v, "claudeAuth");
    assert_eq!(auth["status"], "fail");
    assert!(
        auth["detail"]
            .as_str()
            .unwrap()
            .contains("claude auth login")
    );
    let v = fx.run(&["doctor", "--json"]).json();
    assert_eq!(item(&v, "claudeAuth")["status"], "ok");
    assert_eq!(item(&v, "claude")["status"], "ok");
    assert_eq!(item(&v, "config")["status"], "ok");
    assert!(
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["id"] != "consent")
    );
    assert!(
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["id"] != "configLegacy")
    );
    assert_eq!(item(&v, "stateDir")["status"], "ok");

    let mut config = fx.config();
    config.worker.claude_path = fx
        .base
        .join("nowhere")
        .join("claude.exe")
        .to_string_lossy()
        .into_owned();
    config::save_to(&fx.config_path(), &config).unwrap();
    let out = fx.run(&["doctor", "--json"]);
    assert_eq!(out.code, 1);
    let v = out.json();
    assert_eq!(item(&v, "claude")["status"], "fail");
    assert!(
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["id"] != "claudeAuth")
    );
}

#[test]
fn doctor_reports_config_problems_and_does_not_create_the_state_dir() {
    let fx = Fx::new();
    fs::remove_dir(fx.base.join("state")).unwrap();
    let v = fx.run(&["doctor", "--json"]).json();
    assert_eq!(item(&v, "config")["status"], "warn");
    assert_eq!(item(&v, "stateDir")["status"], "ok");
    assert!(
        item(&v, "stateDir")["detail"]
            .as_str()
            .unwrap()
            .contains("未作成")
    );
    assert!(!fx.base.join("state").exists());
    fs::write(fx.config_path(), "broken = = =").unwrap();
    let out = fx.run(&["doctor", "--json"]);
    assert_eq!(out.code, 1);
    assert_eq!(item(&out.json(), "config")["status"], "fail");
    let root = fx.repo.to_string_lossy().replace('\\', "/");
    let old = format!("[defaults]\nmode = \"propose\"\n[[repository]]\nroot = \"{root}\"\n");
    fs::write(fx.config_path(), &old).unwrap();
    let v = fx.run(&["doctor", "--json"]).json();
    assert_eq!(item(&v, "config")["status"], "ok");
    assert_eq!(item(&v, "configLegacy")["status"], "warn");
    assert_eq!(item(&v, "watch")["status"], "warn");
    assert!(
        item(&v, "watch")["detail"]
            .as_str()
            .unwrap()
            .contains("scriptura watch add")
    );
    assert_eq!(fs::read_to_string(fx.config_path()).unwrap(), old);
    assert_eq!(fx.watch_repo().code, 0);
    let v = fx.run(&["doctor", "--json"]).json();
    for id in ["configLegacy", "watch"] {
        assert!(
            v["items"].as_array().unwrap().iter().all(|i| i["id"] != id),
            "{id}"
        );
    }
    assert!(
        item(&v, "config")["detail"]
            .as_str()
            .unwrap()
            .contains("監視フォルダー 1 件")
    );
}

#[test]
fn doctor_warns_about_watch_folders_that_do_not_exist() {
    let fx = Fx::new();
    let gone = fx.base.join("gone");
    fs::create_dir_all(&gone).unwrap();
    assert_eq!(fx.watch_add(&gone).code, 0);
    assert_eq!(fx.watch_repo().code, 0);
    let v = fx.run(&["doctor", "--json"]).json();
    assert!(
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["id"] != "watch")
    );
    fs::remove_dir(&gone).unwrap();
    let v = fx.run(&["doctor", "--json"]).json();
    assert_eq!(item(&v, "watch")["status"], "warn");
    assert!(
        item(&v, "watch")["detail"]
            .as_str()
            .unwrap()
            .contains("gone")
    );
}

#[test]
fn doctor_reports_leftover_proposal_patches_without_touching_them() {
    let fx = Fx::new();
    let v = fx.run(&["doctor", "--json"]).json();
    assert!(
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["id"] != "legacyProposals")
    );
    let dir = fx.base.join("state").join("proposals").join("abcd");
    fs::create_dir_all(&dir).unwrap();
    for name in ["a.patch", "b.patch", "a.json"] {
        fs::write(dir.join(name), "x").unwrap();
    }
    let v = fx.run(&["doctor", "--json"]).json();
    let leftover = item(&v, "legacyProposals");
    assert_eq!(leftover["status"], "info");
    let detail = leftover["detail"].as_str().unwrap();
    assert!(
        detail.contains("2") && detail.contains("git apply") && detail.contains("proposals"),
        "{detail}"
    );
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
}

#[test]
fn doctor_warns_about_duplicate_registration_policy_and_old_stop_hooks() {
    let fx = Fx::new();
    fx.write_settings(&json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "\"C:/x/Scriptura/bin/scriptura.exe\" hook"}]}]}}));
    let v = fx.run(&["doctor", "--json"]).json();
    assert_eq!(item(&v, "hookDuplicate")["status"], "ok");
    let old = item(&v, "oldStopHook");
    assert_eq!(old["status"], "warn");
    assert!(
        old["detail"]
            .as_str()
            .unwrap()
            .contains("connect claude-code --apply")
    );
    fx.write_settings(&json!({"hooks": {"PostToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "\"C:/x/Scriptura/bin/scriptura.exe\" hook", "if": "Bash(* push*)"}]}]}}));
    let v = fx.run(&["doctor", "--json"]).json();
    assert!(
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["id"] != "oldStopHook")
    );
    fx.write_settings(&json!({"enabledPlugins": {"scriptura@scriptura": true}}));
    let v = fx.run(&["doctor", "--json"]).json();
    assert_eq!(item(&v, "hookDuplicate")["status"], "ok");
    fx.write_settings(&json!({
        "enabledPlugins": {"scriptura@scriptura": true},
        "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "\"C:/x/Scriptura/bin/scriptura.exe\" hook"}]}]}
    }));
    let v = fx.run(&["doctor", "--json"]).json();
    let dup = item(&v, "hookDuplicate");
    assert_eq!(dup["status"], "warn");
    assert!(
        dup["detail"]
            .as_str()
            .unwrap()
            .contains("connect claude-code --remove --apply")
    );
    fx.write_settings(&json!({
        "enabledPlugins": {"scriptura@scriptura": false},
        "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "\"C:/x/Scriptura/bin/scriptura.exe\" hook"}]}]}
    }));
    assert_eq!(
        item(&fx.run(&["doctor", "--json"]).json(), "hookDuplicate")["status"],
        "ok"
    );
    fx.write_settings(&json!({
        "disableAllHooks": true,
        "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "bun C:/h/other-tool.ts"}]}]}
    }));
    let v = fx.run(&["doctor", "--json"]).json();
    assert_eq!(item(&v, "hookPolicy")["status"], "warn");
    assert!(
        item(&v, "hookPolicy")["detail"]
            .as_str()
            .unwrap()
            .contains("disableAllHooks")
    );
}

#[test]
fn doctor_verify_checks_the_plugin_bundle_hashes() {
    let fx = Fx::new();
    let v = fx.run(&["doctor", "--json", "--verify"]).json();
    assert_eq!(item(&v, "verify")["status"], "info");
    assert!(
        fx.run(&["doctor", "--json"]).json()["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["id"] != "verify")
    );

    let plugin = fx.base.join("plugin");
    fs::create_dir_all(plugin.join("bin")).unwrap();
    fs::create_dir_all(plugin.join(".claude-plugin")).unwrap();
    fs::write(plugin.join(".claude-plugin").join("plugin.json"), "{}").unwrap();
    let name = if cfg!(windows) {
        "scriptura.exe"
    } else {
        "scriptura"
    };
    let bundled = plugin.join("bin").join(name);
    fs::copy(EXE, &bundled).unwrap();
    let hex: String = Sha256::digest(fs::read(&bundled).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let run_bundled = |fx: &Fx| -> Value {
        fx.exec_program(&bundled, &["doctor", "--json", "--verify"], &[], None, None)
            .json()
    };
    assert_eq!(item(&run_bundled(&fx), "verify")["status"], "fail");
    fs::write(plugin.join("SHA256SUMS"), format!("{hex}  bin/{name}\n")).unwrap();
    assert_eq!(item(&run_bundled(&fx), "verify")["status"], "ok");
    fs::write(
        plugin.join("SHA256SUMS"),
        format!("{}  bin/{name}\n", "0".repeat(64)),
    )
    .unwrap();
    assert_eq!(item(&run_bundled(&fx), "verify")["status"], "fail");
    fs::write(plugin.join("SHA256SUMS"), format!("{hex}  bin/other\n")).unwrap();
    assert_eq!(item(&run_bundled(&fx), "verify")["status"], "fail");
    fs::write(plugin.join("SHA256SUMS"), format!("{hex}  ../{name}\n")).unwrap();
    assert_eq!(item(&run_bundled(&fx), "verify")["status"], "fail");
    for bad in [format!("short  bin/{name}"), format!("{hex} bin/{name}")] {
        fs::write(
            plugin.join("SHA256SUMS"),
            format!("{hex}  bin/{name}\n{bad}\n"),
        )
        .unwrap();
        assert_eq!(item(&run_bundled(&fx), "verify")["status"], "fail", "{bad}");
    }
}

/// 呼び出し元が指定した表示言語（管理画面の要求）は、別スレッドで作る claudeAuth の診断にも使う。
/// 言語の指定はプロセス内でしか表せないので、隔離した環境の子プロセスとしてこのテスト自身を動かす。
#[test]
fn doctor_keeps_the_callers_language_on_every_item() {
    use scriptura::locale::{self, Language};
    if env::var_os("SCRIPTURA_DOCTOR_CHILD").is_some() {
        let v = locale::scoped(Language::German, || scriptura::doctor::run(false));
        assert_eq!(
            item(&v, "claudeAuth")["detail"].as_str().unwrap(),
            locale::tr_in(Language::German, "doctor.claude_not_logged_in"),
        );
        return;
    }
    let fx = Fx::new();
    let out = fx.exec_program(
        &env::current_exe().unwrap(),
        &["--exact", "doctor_keeps_the_callers_language_on_every_item"],
        &[
            ("SCRIPTURA_DOCTOR_CHILD", "1"),
            ("SCRIPTURA_LANGUAGE", "en"),
            ("HOOK_STUB_AUTH_EXIT", "1"),
        ],
        None,
        None,
    );
    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    assert!(out.stdout.contains("1 passed"), "{}", out.stdout);
}

/// 登録した hook（または `connect --json` の出力）が、その OS の形になっている。
/// Windows は exec form（`command` は `/` 区切りの実行ファイル、`args` は `["hook"]`）、
/// それ以外は shell form（`"<パス>" hook` の 1 文字列で `args` は無い）。
fn assert_registered(hook_or_output: &Value, exe: &str) {
    let path = exe.replace('\\', "/");
    if cfg!(windows) {
        assert_eq!(hook_or_output["command"], path);
        assert_eq!(hook_or_output["args"], json!(["hook"]));
    } else {
        assert_eq!(hook_or_output["command"], format!("\"{path}\" hook"));
        assert!(hook_or_output.get("args").is_none());
    }
}

/// `connect --apply` は旧登録の Stop hook を外して新しい登録（PostToolUse・PostToolUseFailure・SessionStart）へ置き換え、
/// JSON の `events` に登録するイベントを返す。`--remove` の `events` は新旧すべて。
#[test]
fn connect_apply_migrates_a_stop_registration_and_reports_events() {
    let fx = Fx::new();
    let own = format!("\"{}\" hook", EXE.replace('\\', "/"));
    fx.write_settings(&json!({"hooks": {"Stop": [
        {"hooks": [{"type": "command", "command": own}]},
        {"hooks": [{"type": "command", "command": "other-tool stop"}]}
    ]}}));
    let preview = fx.run(&["connect", "claude-code", "--executable", EXE, "--json"]);
    assert_eq!(preview.code, 0, "{}", preview.stderr);
    let v = preview.json();
    assert_eq!(
        v["events"],
        json!(["PostToolUse", "PostToolUseFailure", "SessionStart"])
    );
    assert_eq!(
        (v["applied"].clone(), v["changed"].clone()),
        (json!(false), json!(true))
    );
    assert_registered(&v, EXE);
    let out = fx.run(&["connect", "claude-code", "--executable", EXE, "--apply"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let after: Value = serde_json::from_slice(&fs::read(fx.settings_path()).unwrap()).unwrap();
    assert_eq!(after["hooks"]["Stop"].as_array().unwrap().len(), 1);
    assert_eq!(
        after["hooks"]["Stop"][0]["hooks"][0]["command"],
        "other-tool stop"
    );
    for event in ["PostToolUse", "PostToolUseFailure"] {
        let entries = after["hooks"][event].as_array().unwrap();
        assert_eq!(entries.len(), 2, "{event}");
        assert_eq!(entries[0]["matcher"], "Bash");
        assert_eq!(entries[0]["hooks"][0]["if"], "Bash(* push*)");
        assert_eq!(entries[1]["hooks"][0]["if"], "PowerShell(* push*)");
        assert_registered(&entries[0]["hooks"][0], EXE);
    }
    assert_eq!(
        after["hooks"]["SessionStart"][0]["matcher"],
        "startup|resume"
    );
    assert_registered(&after["hooks"]["SessionStart"][0]["hooks"][0], EXE);
    let again = fx
        .run(&["connect", "claude-code", "--executable", EXE, "--json"])
        .json();
    assert_eq!(again["changed"], false);
    let removed = fx
        .run(&["connect", "claude-code", "--remove", "--apply"])
        .json();
    assert_eq!(removed["removed"], 5);
    assert_eq!(
        removed["events"],
        json!(["Stop", "PostToolUse", "PostToolUseFailure", "SessionStart"])
    );
    let last: Value = serde_json::from_slice(&fs::read(fx.settings_path()).unwrap()).unwrap();
    assert_eq!(last["hooks"].as_object().unwrap().len(), 1);
}

/// Stop で呼ばれた hook は、ユーザー単位の settings.json の旧登録を新しい登録へ移行して 1 回だけ知らせる。
/// 設定も旧状態も無い新規利用者でも状態フォルダー・DB は作らず、2 回目は何もしない。
#[test]
fn stop_hook_migrates_the_old_registration_once_without_creating_state() {
    let fx = Fx::new();
    let own = format!("\"{}\" hook", EXE.replace('\\', "/"));
    let original = json!({"model": "keep", "hooks": {"Stop": [
        {"hooks": [{"type": "command", "command": "bun C:/h/other-tool.ts"}]},
        {"hooks": [{"type": "command", "command": own, "async": true, "timeout": 1800}]}
    ]}});
    fx.write_settings(&original);
    let out = fx.hook(&[]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let v = out.json();
    assert!(
        v["systemMessage"]
            .as_str()
            .unwrap()
            .contains("settings.json.scriptura-migration-backup")
    );
    let after: Value = serde_json::from_slice(&fs::read(fx.settings_path()).unwrap()).unwrap();
    assert_eq!(after["model"], "keep");
    assert_eq!(after["hooks"]["Stop"].as_array().unwrap().len(), 1);
    assert!(
        after["hooks"]["Stop"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains("other-tool")
    );
    assert_eq!(
        after["hooks"]["PostToolUse"][0]["hooks"][0]["if"],
        "Bash(* push*)"
    );
    assert_registered(&after["hooks"]["PostToolUse"][0]["hooks"][0], EXE);
    assert_eq!(
        after["hooks"]["PostToolUseFailure"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        after["hooks"]["SessionStart"][0]["matcher"],
        "startup|resume"
    );
    let backup = fx
        .base
        .join("claude")
        .join("settings.json.scriptura-migration-backup");
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(backup).unwrap()).unwrap(),
        original
    );
    assert!(!fx.state_db().exists());
    assert_eq!(fs::read_dir(fx.base.join("state")).unwrap().count(), 0);
    let written = fs::read(fx.settings_path()).unwrap();
    let again = fx.hook(&[]);
    assert_eq!(again.stdout.trim(), "");
    assert_eq!(fs::read(fx.settings_path()).unwrap(), written);
    fx.write_settings(&original);
    let payload = json!({"hook_event_name": "SessionStart", "cwd": fx.repo}).to_string();
    let other = fx.exec(&["hook"], &[], Some(&payload), None);
    assert_eq!(other.stdout.trim(), "");
    let untouched: Value = serde_json::from_slice(&fs::read(fx.settings_path()).unwrap()).unwrap();
    assert_eq!(untouched, original);
}

#[test]
fn connect_remove_drops_only_scriptura_entries_and_is_safe_and_idempotent() {
    let fx = Fx::new();
    let original = json!({
        "model": "keep-me",
        "enabledPlugins": {"scriptura@scriptura": true},
        "hooks": {
            "Stop": [
                {"hooks": [{"type": "command", "command": "\"C:/x/Scriptura/bin/scriptura.exe\" hook", "async": true}]},
                {"hooks": [{"type": "command", "command": "bun C:/h/other-tool.ts"}]},
                {"hooks": [{"type": "command", "command": "other-tool stop"}]}
            ],
            "PostToolUse": [
                {"matcher": "Bash", "hooks": [{"type": "command", "command": "\"C:/x/Scriptura/bin/scriptura.exe\" hook", "if": "Bash(* push *)"}]},
                {"matcher": "Edit", "hooks": [{"type": "command", "command": "fmt"}]}
            ],
            "SessionStart": [
                {"matcher": "startup|resume", "hooks": [{"type": "command", "command": "C:/x/Scriptura/bin/scriptura.exe", "args": ["hook"]}]}
            ],
            "Notification": [{"hooks": [{"type": "command", "command": "notify"}]}]
        }
    });
    fx.write_settings(&original);
    let before = fs::read(fx.settings_path()).unwrap();
    let out = fx.run(&["connect", "claude-code", "--remove", "--json"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let v = out.json();
    assert_eq!(v["ok"], true);
    assert_eq!(
        (
            v["applied"].clone(),
            v["changed"].clone(),
            v["removed"].clone()
        ),
        (json!(false), json!(true), json!(3))
    );
    assert_eq!(fs::read(fx.settings_path()).unwrap(), before);
    let out = fx.run(&["connect", "claude-code", "--remove", "--apply"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let backup = fx
        .base
        .join("claude")
        .join("settings.json.scriptura-backup");
    assert_eq!(
        fs::read(&backup).unwrap(),
        before,
        "最初の変更前の内容を退避する"
    );
    let after: Value = serde_json::from_slice(&fs::read(fx.settings_path()).unwrap()).unwrap();
    let stop = after["hooks"]["Stop"].as_array().unwrap();
    assert_eq!(stop.len(), 2);
    assert!(
        stop[0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains("other-tool")
    );
    assert_eq!(stop[1]["hooks"][0]["command"], "other-tool stop");
    assert_eq!(after["hooks"]["PostToolUse"].as_array().unwrap().len(), 1);
    assert_eq!(
        after["hooks"]["PostToolUse"][0]["hooks"][0]["command"],
        "fmt"
    );
    assert!(after["hooks"].get("SessionStart").is_none());
    assert_eq!(after["model"], "keep-me");
    assert_eq!(after["enabledPlugins"], original["enabledPlugins"]);
    assert_eq!(
        after["hooks"]["Notification"],
        original["hooks"]["Notification"]
    );
    let written = fs::read(fx.settings_path()).unwrap();
    let v = fx
        .run(&["connect", "claude-code", "--remove", "--apply"])
        .json();
    assert_eq!(
        (v["changed"].clone(), v["removed"].clone()),
        (json!(false), json!(0))
    );
    assert_eq!(fs::read(fx.settings_path()).unwrap(), written);
    assert_eq!(fs::read(&backup).unwrap(), before);
}

#[test]
fn connect_remove_does_not_rewrite_broken_settings_or_create_files_when_absent() {
    let fx = Fx::new();
    let out = fx.run(&["connect", "claude-code", "--remove", "--apply"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.json()["changed"], false);
    assert!(!fx.settings_path().exists());
    fs::write(fx.settings_path(), "{ not json").unwrap();
    let out = fx.run(&["connect", "claude-code", "--remove", "--apply"]);
    assert_eq!(out.code, 1);
    assert_eq!(
        fs::read_to_string(fx.settings_path()).unwrap(),
        "{ not json"
    );
    assert!(
        !fx.base
            .join("claude")
            .join("settings.json.scriptura-backup")
            .exists()
    );
    for (language, expected) in [
        (
            "ja",
            "Claude Code の settings が正しい JSON ではないため、変更しませんでした。",
        ),
        (
            "en",
            "Claude Code settings is not valid JSON; it was not changed.",
        ),
    ] {
        let out = fx.exec(
            &["connect", "claude-code", "--remove", "--apply"],
            &[("SCRIPTURA_LANGUAGE", language)],
            None,
            None,
        );
        assert_eq!(out.code, 1);
        assert!(out.stderr.contains(expected), "{language}: {}", out.stderr);
    }
    let out = fx.run(&["connect", "claude-code", "--remove", "--json"]);
    assert_eq!(out.code, 1);
    assert_eq!(out.json()["ok"], false);
    let out = fx.run(&[
        "connect",
        "claude-code",
        "--remove",
        "--executable",
        fx.base.join("x").to_str().unwrap(),
    ]);
    assert_eq!(out.code, 1);
}

/// 止まった publication の記録を、`fx` の隔離した状態フォルダーへ書く（このテストのプロセスの
/// `SCRIPTURA_DB` を一時的に合わせて、記録の場所を製品と同じ関数で求める）。
fn write_stuck_record(fx: &Fx, phase: &str) -> PathBuf {
    static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let previous = env::var_os("SCRIPTURA_DB");
    unsafe { env::set_var("SCRIPTURA_DB", fx.state_db()) };
    let (record, _) = scriptura::maintenance::publication_paths(&fx.repo);
    unsafe {
        match previous {
            Some(value) => env::set_var("SCRIPTURA_DB", value),
            None => env::remove_var("SCRIPTURA_DB"),
        }
    }
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    let state = json!({"phase": phase, "error": "stopped for the test", "commit": "abc123", "before": {}, "history": []});
    fs::write(&record, serde_json::to_vec(&state).unwrap()).unwrap();
    record
}

#[test]
fn recover_previews_then_clears_the_record_and_never_touches_settings() {
    let fx = Fx::new();
    let repo = fx.repo.to_str().unwrap().to_owned();
    let nothing = fx.run(&["recover", "--repo", &repo, "--json"]);
    assert_eq!(nothing.code, 0, "{}", nothing.stderr);
    let v = nothing.json();
    assert_eq!(v["ok"], json!(true));
    assert_eq!(v["phase"], json!(""));
    assert_eq!(v["applied"], json!(false));
    assert!(v["message"].as_str().unwrap().contains("記録はありません"));
    assert!(!fx.config_path().exists() && !fx.base.join("state/publications").exists());

    let record = write_stuck_record(&fx, "push_pending");
    let preview = fx.run(&["recover", "--repo", &repo, "--json"]);
    assert_eq!(preview.code, 0, "{}", preview.stderr);
    let v = preview.json();
    assert_eq!(v["phase"], json!("push_pending"));
    assert_eq!(v["applied"], json!(false));
    assert_eq!(v["error"], json!("stopped for the test"));
    assert_eq!(v["commits"], json!([{"kind": "commit", "sha": "abc123"}]));
    assert_eq!(v["workerCheck"], Value::Null);
    assert_eq!(v["recordHead"], Value::Null);
    assert!(v["currentHead"].as_str().is_some_and(|h| h.len() >= 40));
    let human = fx.run(&["recover", "--repo", &repo]);
    assert!(
        human.stdout.contains("stopped for the test"),
        "{}",
        human.stdout
    );

    let bytes = fs::read(&record).unwrap();
    for args in [
        &["recover", "--json"][..],
        &["recover", "--apply", "--json"][..],
    ] {
        let out = fx.exec(args, &[], None, Some(&fx.repo));
        assert_eq!(out.code, 1, "{}", out.stdout);
        assert_eq!(out.json()["ok"], json!(false));
        assert_eq!(fs::read(&record).unwrap(), bytes);
    }

    let applied = fx.run(&["recover", "--repo", &repo, "--apply", "--json"]);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    assert_eq!(applied.json()["applied"], json!(true));
    assert!(!fx.config_path().exists());
    let again = fx.run(&["recover", "--repo", &repo, "--json"]);
    assert_eq!(again.json()["phase"], json!(""));

    let help = fx.run(&["--help"]);
    assert!(help.stdout.contains("recover --repo <path> [--apply]"));
}

#[test]
fn run_now_refuses_unwatched_repositories_and_missing_config() {
    let fx = Fx::new();
    let out = fx.exec(&["run-now", "--json"], &[], None, Some(&fx.repo));
    assert_eq!(out.code, 1);
    assert_eq!(out.json()["ok"], false);
    assert!(
        out.json()["error"]
            .as_str()
            .unwrap()
            .contains("scriptura watch add")
    );
    let other = fx.base.join("other");
    fx.make_pushed_repo(&other);
    assert_eq!(fx.watch_add(&other).code, 0);
    let out = fx.exec(&["run-now", "--json"], &[], None, Some(&fx.repo));
    assert_eq!(out.code, 1);
    assert!(
        out.json()["error"]
            .as_str()
            .unwrap()
            .contains("監視フォルダーの配下にない")
    );
    assert!(!fx.base.join("prompt.json").exists());
    assert_eq!(fx.watch_add(&fx.base).code, 0);
    assert_eq!(fx.config().watch.folders.len(), 2);
    assert_eq!(
        fx.run(&["pause", "--repo", fx.repo.to_str().unwrap()]).code,
        0
    );
    let out = fx.exec(&["run-now", "--json"], &[], None, Some(&fx.repo));
    assert_eq!(out.code, 1);
    assert!(out.json()["error"].as_str().unwrap().contains("対象外"));
    assert_eq!(
        fx.run(&["resume", "--repo", fx.repo.to_str().unwrap()])
            .code,
        0
    );
    assert_eq!(fx.run(&["watch", "branches", "set", "release"]).code, 0);
    let out = fx.exec(&["run-now", "--json"], &[], None, Some(&fx.repo));
    assert_eq!(out.code, 1);
    assert!(
        out.json()["error"]
            .as_str()
            .unwrap()
            .contains("watch branches set")
    );
    assert!(!fx.base.join("prompt.json").exists());
}

#[test]
fn run_now_commits_and_pushes_the_documents() {
    let fx = Fx::new();
    assert_eq!(fx.watch_repo().code, 0);
    fx.push_change("a change worth documenting");
    let writes = json!({"README.md": "updated readme\n"}).to_string();
    let out = fx.exec(
        &["run-now", "--json"],
        &[("HOOK_STUB_WRITES", &writes)],
        None,
        Some(&fx.repo),
    );
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let v = out.json();
    assert_eq!(v["ok"], true);
    assert_eq!(v["outcome"], "completed");
    assert!(
        v.get("mode").is_none() && v.get("sha").is_none() && v.get("patchPath").is_none(),
        "{v}"
    );
    assert_eq!(
        fs::read_to_string(fx.repo.join("README.md"))
            .unwrap()
            .replace("\r\n", "\n"),
        "updated readme\n"
    );
    let head = fx.git(&["rev-parse", "HEAD"]).trim().to_string();
    assert_eq!(fx.git(&["rev-parse", "origin/main"]).trim(), head);
    assert!(fx.git(&["status", "--porcelain"]).trim().is_empty());
    assert!(!fx.base.join("state").join("proposals").exists());
    {
        let db = rusqlite::Connection::open(fx.state_db()).unwrap();
        let rows = scriptura::runlog::load_from(&db, None, None, 10)
            .unwrap()
            .rows;
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].run.origin, "run_now");
        assert_eq!(rows[0].run.outcome, "committed");
        assert_eq!(rows[0].run.result_commit, head);
    }
    fx.push_change("one more change");
    let writes = json!({"README.md": "updated readme again\n"}).to_string();
    let out = fx.exec(
        &["run-now"],
        &[("HOOK_STUB_WRITES", &writes)],
        None,
        Some(&fx.repo),
    );
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(out.stdout.contains("push"), "{}", out.stdout);
}

/// 設定（無ければ既定）へ種類の定義を書き足して保存する（保存は schema 2 になる）。
fn define_kinds(fx: &Fx, edit: impl FnOnce(&mut Config)) {
    let mut config = match config::load_from(&fx.config_path()) {
        Loaded::Ok(c) => c,
        Loaded::Missing => Config::default(),
        other => panic!("設定を読めません: {other:?}"),
    };
    edit(&mut config);
    config::save_to(&fx.config_path(), &config).unwrap();
}

/// カスタム種類 `architecture`（テンプレート・上限・タイミング・追加指示つき）の定義。
fn architecture_kind() -> config::KindSettings {
    config::KindSettings {
        paths: vec!["docs/ARCHITECTURE.md".into()],
        guidance: Some("システム構成と責務を書く".into()),
        template: Some("templates/architecture.md".into()),
        max_chars: Some(15000),
        instructions: Some("日本語で簡潔に".into()),
        timing: Some(config::Timing {
            when: Some(config::When::Push),
            paths: vec!["src/**".into()],
            min_interval_hours: Some(24),
        }),
        ..Default::default()
    }
}

fn write_architecture_template(fx: &Fx) {
    fs::create_dir_all(fx.base.join("templates")).unwrap();
    fs::write(
        fx.base.join("templates").join("architecture.md"),
        "# 構成\n\n## 責務\n",
    )
    .unwrap();
}

fn kind_of<'a>(v: &'a Value, id: &str) -> &'a Value {
    v["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["id"] == id)
        .unwrap_or_else(|| panic!("種類 {id} がありません: {v}"))
}

#[test]
fn docs_list_and_show_report_resolved_kinds_read_only() {
    let fx = Fx::new();
    write_architecture_template(&fx);
    define_kinds(&fx, |c| {
        c.kinds.insert("architecture".into(), architecture_kind());
        c.kinds.insert(
            "readme".into(),
            config::KindSettings {
                max_chars: Some(8000),
                language: Some("ja".into()),
                required_headings: vec!["## 概要".into()],
                ..Default::default()
            },
        );
    });
    fx.set_documents(vec![
        config::Document::Readme,
        config::Document::Custom("architecture".into()),
    ]);
    assert_eq!(fx.watch_repo().code, 0);
    let before = fs::read(fx.config_path()).unwrap();

    let out = fx.exec(&["docs", "list", "--json"], &[], None, Some(&fx.repo));
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let v = out.json();
    assert_eq!(v["ok"], true);
    assert_eq!(v["watched"], true);
    assert!(
        v.get("registered").is_none() && v.get("mode").is_none(),
        "{v}"
    );
    let ids: Vec<&str> = v["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["agents", "design", "readme", "changelog", "architecture"]
    );
    let readme = kind_of(&v, "readme");
    assert_eq!(readme["enabled"], true);
    assert_eq!(readme["builtin"], true);
    assert_eq!(readme["maxChars"], 8000);
    assert_eq!(readme["maxBytes"], Value::Null);
    assert_eq!(readme["allowSplit"], false);
    assert_eq!(readme["splitDir"], Value::Null);
    assert_eq!(kind_of(&v, "agents")["allowSplit"], true);
    assert_eq!(kind_of(&v, "agents")["splitDir"], Value::Null);
    assert_eq!(kind_of(&v, "changelog")["allowSplit"], false);
    assert_eq!(kind_of(&v, "changelog")["splitDir"], Value::Null);
    assert_eq!(
        readme["paths"],
        json!([{"path": "README.md", "exists": true}])
    );
    assert_eq!(readme["lastDoneAt"], Value::Null);
    assert_eq!(kind_of(&v, "changelog")["enabled"], false);
    assert_eq!(kind_of(&v, "changelog")["template"]["state"], "builtin");
    assert_eq!(kind_of(&v, "agents")["template"]["state"], "none");
    let arch = kind_of(&v, "architecture");
    assert_eq!(arch["enabled"], true);
    assert_eq!(arch["builtin"], false);
    assert_eq!(
        arch["paths"],
        json!([{"path": "docs/ARCHITECTURE.md", "exists": false}])
    );
    assert_eq!(arch["template"]["spec"], "templates/architecture.md");
    assert_eq!(arch["template"]["state"], "ok");
    assert_eq!(arch["maxChars"], 15000);
    assert_eq!(arch["allowSplit"], true);
    assert_eq!(arch["splitDir"], "docs/architecture");
    assert_eq!(
        arch["timing"],
        json!({"when": "push", "paths": ["src/**"], "minIntervalHours": 24})
    );
    assert_eq!(arch["hasInstructions"], true);
    assert!(arch.get("instructions").is_none() && arch.get("guidance").is_none());

    let v = fx
        .exec(
            &["docs", "show", "architecture", "--json"],
            &[],
            None,
            Some(&fx.repo),
        )
        .json();
    let k = &v["kind"];
    assert_eq!(k["guidance"], "システム構成と責務を書く");
    assert_eq!(k["instructions"], "日本語で簡潔に");
    assert_eq!(k["changelog"], Value::Null);
    let v = fx
        .exec(
            &["docs", "show", "readme.MD", "--json"],
            &[],
            None,
            Some(&fx.repo),
        )
        .json();
    assert_eq!(v["kind"]["id"], "readme");
    assert_eq!(v["kind"]["language"], "ja");
    assert_eq!(v["kind"]["requiredHeadings"], json!(["## 概要"]));
    assert_eq!(v["kind"]["paths"][0]["chars"], 6);
    assert_eq!(v["kind"]["paths"][0]["bytes"], 6);
    let v = fx
        .exec(
            &["docs", "show", "changelog", "--json"],
            &[],
            None,
            Some(&fx.repo),
        )
        .json();
    assert_eq!(v["kind"]["changelog"]["onRelease"], "promote");
    assert_eq!(v["kind"]["changelog"]["releaseTag"], "v*");
    assert_eq!(v["kind"]["changelog"]["backfillMaxReleases"], 20);
    let out = fx.exec(&["docs", "list"], &[], None, Some(&fx.repo));
    assert_eq!(out.code, 0);
    assert!(
        out.stdout.contains("- architecture [有効]"),
        "{}",
        out.stdout
    );
    let out = fx.exec(&["docs", "show", "architecture"], &[], None, Some(&fx.repo));
    assert!(
        out.stdout.contains("指針: システム構成と責務を書く"),
        "{}",
        out.stdout
    );

    fs::remove_file(fx.base.join("templates").join("architecture.md")).unwrap();
    let v = fx
        .exec(&["docs", "list", "--json"], &[], None, Some(&fx.repo))
        .json();
    let t = &kind_of(&v, "architecture")["template"];
    assert_eq!(t["state"], "error");
    assert!(t["error"].as_str().unwrap().contains("architecture"));

    for args in [
        vec!["docs", "show", "nosuch", "--json"],
        vec!["docs", "show", "--json"],
        vec!["docs", "--json"],
        vec!["docs", "list", "extra", "--json"],
    ] {
        let out = fx.exec(&args, &[], None, Some(&fx.repo));
        assert_eq!(out.code, 1, "{args:?}");
        assert_eq!(out.json()["ok"], false);
    }
    assert_eq!(fs::read(fx.config_path()).unwrap(), before);
}

/// `docs` の JSON に出る列挙値（when・format・onRelease・backfill）の文字列を固定する。
#[test]
fn docs_json_pins_enum_strings() {
    let fx = Fx::new();
    let custom = |when: config::When| config::KindSettings {
        paths: vec!["docs/NOTES.md".into()],
        guidance: Some("メモ".into()),
        timing: Some(config::Timing {
            when: Some(when),
            ..Default::default()
        }),
        ..Default::default()
    };
    let show = |id: &str| {
        fx.exec(&["docs", "show", id, "--json"], &[], None, Some(&fx.repo))
            .json()
    };
    let v = show("changelog");
    assert_eq!(v["kind"]["changelog"]["format"], "existing");
    assert_eq!(v["kind"]["changelog"]["onRelease"], "promote");
    assert_eq!(v["kind"]["changelog"]["backfill"], "tags");

    define_kinds(&fx, |c| {
        c.kinds
            .insert("onrelease".into(), custom(config::When::Release));
        c.kinds.insert("handbook".into(), {
            let mut k = custom(config::When::Manual);
            k.paths = vec!["docs/HANDBOOK.md".into()];
            k
        });
        c.kinds.insert(
            "changelog".into(),
            config::KindSettings {
                changelog: Some(config::ChangelogSettings {
                    format: Some(config::ChangelogFormat::KeepAChangelog),
                    on_release: Some(config::OnRelease::Ignore),
                    backfill: Some(config::Backfill::Off),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
    });
    let v = show("changelog");
    assert_eq!(v["kind"]["changelog"]["format"], "keep-a-changelog");
    assert_eq!(v["kind"]["changelog"]["onRelease"], "ignore");
    assert_eq!(v["kind"]["changelog"]["backfill"], "none");
    assert_eq!(show("onrelease")["kind"]["timing"]["when"], "release");
    assert_eq!(show("handbook")["kind"]["timing"]["when"], "manual");
    let v = fx
        .exec(&["docs", "list", "--json"], &[], None, Some(&fx.repo))
        .json();
    assert_eq!(kind_of(&v, "agents")["timing"]["when"], "push");
}

#[test]
fn docs_list_works_for_unwatched_repos_and_refuses_broken_config() {
    let fx = Fx::new();
    let v = fx
        .exec(&["docs", "list", "--json"], &[], None, Some(&fx.repo))
        .json();
    assert_eq!(v["configPresent"], false);
    assert_eq!(v["watched"], false);
    assert!(
        v["kinds"]
            .as_array()
            .unwrap()
            .iter()
            .all(|k| k["enabled"] == false)
    );
    assert_eq!(v["kinds"].as_array().unwrap().len(), 4);
    fs::write(fx.config_path(), "schema = [").unwrap();
    let out = fx.exec(&["docs", "list", "--json"], &[], None, Some(&fx.repo));
    assert_eq!(out.code, 1);
    assert!(out.json()["error"].as_str().unwrap().contains("読めません"));
    assert_eq!(fs::read_to_string(fx.config_path()).unwrap(), "schema = [");
}

#[test]
fn run_now_documents_narrows_the_kinds_and_refuses_unknown_or_disabled_ones() {
    let fx = Fx::new();
    fx.set_documents(vec![config::Document::Readme, config::Document::Design]);
    assert_eq!(fx.watch_repo().code, 0);
    fx.push_change("narrowing");
    let prompt = fx.base.join("prompt.json");
    let run = |args: &[&str]| fx.exec(args, &[], None, Some(&fx.repo));

    let out = run(&["run-now", "--documents", "nosuch", "--json"]);
    assert_eq!(out.code, 1);
    assert!(
        out.json()["error"]
            .as_str()
            .unwrap()
            .contains("定義されていません")
    );
    let out = run(&["run-now", "--documents", "FOO.md", "--json"]);
    assert_eq!(out.code, 1);
    assert!(out.json()["error"].as_str().unwrap().contains("未対応"));
    let out = run(&["run-now", "--documents", "CHANGELOG.md", "--json"]);
    assert_eq!(out.code, 1);
    assert!(
        out.json()["error"]
            .as_str()
            .unwrap()
            .contains("有効ではない")
    );
    assert!(!prompt.exists(), "拒否では worker を起動しない");

    let writes = json!({"README.md": "narrowed readme\n"}).to_string();
    let out = fx.exec(
        &["run-now", "--documents", "readme", "--json"],
        &[("HOOK_STUB_WRITES", &writes)],
        None,
        Some(&fx.repo),
    );
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let v = out.json();
    assert_eq!(v["outcome"], "completed");
    let sent = fs::read_to_string(&prompt).unwrap();
    assert!(sent.contains("README.md"));
    assert!(
        !sent.contains("DESIGN"),
        "絞り込んだ種類だけを worker へ渡す"
    );

    let control = Fx::new();
    control.set_documents(vec![config::Document::Readme, config::Document::Design]);
    assert_eq!(control.watch_repo().code, 0);
    control.push_change("narrowing");
    let out = control.exec(
        &["run-now", "--json"],
        &[("HOOK_STUB_WRITES", &writes)],
        None,
        Some(&control.repo),
    );
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(
        fs::read_to_string(control.base.join("prompt.json"))
            .unwrap()
            .contains("DESIGN")
    );

    let v = fx
        .exec(&["docs", "list", "--json"], &[], None, Some(&fx.repo))
        .json();
    assert!(kind_of(&v, "readme")["lastDoneAt"].is_string());
    assert_eq!(kind_of(&v, "design")["lastDoneAt"], Value::Null);
}

#[test]
fn run_now_commits_with_a_warning_when_the_limits_are_still_violated_after_reruns() {
    let fx = Fx::new();
    define_kinds(&fx, |c| {
        c.kinds.insert(
            "readme".into(),
            config::KindSettings {
                max_chars: Some(5),
                ..Default::default()
            },
        );
    });
    fx.set_documents(vec![config::Document::Readme]);
    assert_eq!(fx.watch_repo().code, 0);
    fx.push_change("rejected change");
    let head = fx.git(&["rev-parse", "HEAD"]).trim().to_string();
    let writes = json!({"README.md": "this readme is far too long
"})
    .to_string();
    let out = fx.exec(
        &["run-now", "--json"],
        &[("HOOK_STUB_WRITES", &writes)],
        None,
        Some(&fx.repo),
    );
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let v = out.json();
    assert_eq!(v["ok"], true);
    let warning = v["warnings"][0].as_str().unwrap();
    assert!(
        warning.contains("README.md") && warning.contains("上限"),
        "{v}"
    );
    let now = fx.git(&["rev-parse", "HEAD"]).trim().to_string();
    assert_ne!(now, head, "警告つきで commit する");
    assert_eq!(fx.git(&["rev-parse", "origin/main"]).trim(), now);
}

#[test]
fn a_website_repository_is_shown_in_docs_and_left_out_of_the_changelog_note() {
    let fx = Fx::new();
    fx.set_documents(vec![config::Document::Changelog]);
    assert_eq!(fx.watch_add(&fx.base).code, 0);
    assert_eq!(fx.hook(&[]).code, 0);
    let notes = |fx: &Fx| {
        fx.run(&["doctor", "--json"]).json()["items"]
            .to_string()
            .contains("kindsChangelog")
    };
    assert!(notes(&fx));
    let store = config::Store::new(fx.config_path(), fx.base.join("site-state"));
    scriptura::ops::set_site(&store, &fx.repo.to_string_lossy(), true, None).unwrap();
    assert!(!notes(&fx));
    let docs = |args: &[&str]| fx.exec(args, &[], None, Some(&fx.repo));
    let v = docs(&["docs", "list", "--json"]).json();
    assert_eq!(kind_of(&v, "changelog")["site"], true);
    assert_eq!(kind_of(&v, "changelog")["enabled"], false);
    assert_eq!(kind_of(&v, "readme")["site"], false);
    let out = docs(&["docs", "show", "changelog"]);
    assert!(
        out.stdout.contains("Web サイトのため作らない"),
        "{}",
        out.stdout
    );
    let out = docs(&["run-now", "--documents", "changelog", "--json"]);
    assert_eq!(out.code, 1);
    assert!(
        out.json()["error"].as_str().unwrap().contains("Web サイト"),
        "{}",
        out.stdout
    );
    assert!(!fx.base.join("prompt.json").exists());
}

#[test]
fn doctor_reports_kinds_templates_limits_and_changelog_notes() {
    let fx = Fx::new();
    assert_eq!(fx.watch_repo().code, 0);
    assert_eq!(fx.hook(&[]).code, 0);
    let v = fx.run(&["doctor", "--json"]).json();
    assert_eq!(item(&v, "kinds")["status"], "ok");
    assert!(
        item(&v, "kinds")["detail"]
            .as_str()
            .unwrap()
            .contains("カスタム 0 種")
    );

    write_architecture_template(&fx);
    define_kinds(&fx, |c| {
        c.kinds.insert("architecture".into(), architecture_kind());
        c.kinds.insert(
            "readme".into(),
            config::KindSettings {
                max_chars: Some(3),
                ..Default::default()
            },
        );
        c.defaults.documents = vec![
            config::Document::Readme,
            config::Document::Changelog,
            config::Document::Custom("architecture".into()),
        ];
        c.defaults.max_chars = Some(1);
    });
    let v = fx.run(&["doctor", "--json"]).json();
    assert_eq!(item(&v, "defaultsLimits")["status"], "info");
    assert!(
        item(&v, "defaultsLimits")["detail"]
            .as_str()
            .unwrap()
            .contains("defaults.max_chars")
    );
    let kinds = item(&v, "kinds");
    assert_eq!(kinds["status"], "ok");
    assert!(
        kinds["detail"]
            .as_str()
            .unwrap()
            .contains("カスタム 1 種（architecture）")
    );
    assert!(
        kinds["detail"]
            .as_str()
            .unwrap()
            .contains("読めるもの 1 件")
    );
    assert_eq!(item(&v, "kindsLimits")["status"], "info");
    assert!(
        item(&v, "kindsLimits")["detail"]
            .as_str()
            .unwrap()
            .contains("README.md")
    );
    assert_eq!(item(&v, "kindsChangelog")["status"], "info");

    fs::remove_file(fx.base.join("templates").join("architecture.md")).unwrap();
    let out = fx.run(&["doctor", "--json"]);
    assert_eq!(out.code, 1);
    let v = out.json();
    assert_eq!(item(&v, "kinds")["status"], "fail");
    assert!(
        item(&v, "kinds")["detail"]
            .as_str()
            .unwrap()
            .contains("architecture")
    );

    define_kinds(&fx, |c| {
        c.defaults.documents = vec![config::Document::Changelog];
    });
    let out = fx.run(&["doctor", "--json"]);
    let v = out.json();
    assert_eq!(item(&v, "kinds")["status"], "warn");
    assert_eq!(item(&v, "kindsChangelog")["status"], "info");
    assert!(!out.stdout.contains("責務"));
}

/// 状態フォルダー（SCRIPTURA_HOME/state）に、Setup 版の更新・登録のファイルがあるか。
fn setup_files(fx: &Fx) -> Vec<String> {
    let state = fx.base.join("home").join("state");
    fs::read_dir(&state)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("app-update") || n.starts_with("setup-registration"))
        .collect()
}

#[test]
fn setup_features_do_nothing_in_a_non_velopack_build() {
    let fx = Fx::new();
    let settings = json!({
        "enabledPlugins": {"other@x": true},
        "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "notify"}]}]}
    });
    fx.write_settings(&settings);
    let before = fs::read(fx.settings_path()).unwrap();

    let out = fx.run(&["update-apply"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.json(), json!({"status": "unmanaged"}));
    let v = fx.run(&["update", "--check", "--json"]).json();
    assert_eq!(v["status"], "unmanaged");
    assert_eq!(v["ok"], true);
    let v = fx.run(&["uninstall-setup", "--apply", "--json"]).json();
    assert_eq!(v["status"], "unmanaged");
    let out = fx.run(&["ui", "--autostart", "on"]);
    assert_ne!(out.code, 0, "{}", out.stdout);
    assert!(out.stdout.is_empty(), "{}", out.stdout);
    assert!(!out.stderr.is_empty());
    let out = fx.run(&[]);
    assert_eq!(out.code, 0);
    assert!(out.stdout.contains("使い方"), "{}", out.stdout);
    assert!(out.stdout.contains("update-apply"));
    let out = fx.hook(&[]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let v = fx.run(&["status", "--json"]).json();
    assert_eq!(v["setup"]["managed"], false);
    assert_eq!(v["setup"]["autoUpdate"], true);
    assert_eq!(v["setup"]["trayAutostart"], false);
    assert_eq!(v["setup"]["registration"], Value::Null);
    let v = fx.run(&["doctor", "--json"]).json();
    let setup = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == "setup")
        .expect("setup item");
    assert_eq!(setup["status"], "info");
    assert_eq!(fs::read(fx.settings_path()).unwrap(), before);
    assert!(setup_files(&fx).is_empty(), "{:?}", setup_files(&fx));
}

#[test]
fn update_auto_setting_is_saved_in_the_state_folder() {
    let fx = Fx::new();
    let v = fx.run(&["update", "--auto", "off", "--json"]).json();
    assert_eq!(v["ok"], true);
    assert_eq!(v["autoUpdate"], false);
    assert_eq!(v["changed"], true);
    let saved: Value = serde_json::from_slice(
        &fs::read(fx.base.join("home").join("state").join("app-update.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["auto_update"], false);
    let v = fx.run(&["update", "--json"]).json();
    assert_eq!(v["action"], "show");
    assert_eq!(v["autoUpdate"], false);
    assert_eq!(v["managed"], false);
    assert_eq!(
        fx.run(&["update", "--auto", "off", "--json"]).json()["changed"],
        false
    );
    assert_eq!(fx.run(&["update", "--auto", "--json"]).code, 1);
    assert_eq!(fx.run(&["update", "--auto", "maybe", "--json"]).code, 1);
    assert_eq!(
        fx.run(&["update", "--check", "--auto", "on", "--json"])
            .code,
        1
    );
    let text = fx.run(&["update", "--auto", "on"]).stdout;
    assert!(text.contains("自動更新を ON にしました"), "{text}");
}

#[test]
fn status_reads_install_json_and_falls_back_to_the_legacy_current_json() {
    let fx = Fx::new();
    let home = fx.base.join("home");
    assert_eq!(
        fx.run(&["status", "--json"]).json()["installedVersion"],
        Value::Null
    );
    fs::create_dir_all(home.join("app")).unwrap();
    fs::write(
        home.join("app").join("current.json"),
        br#"{"version":"0.0.9"}"#,
    )
    .unwrap();
    assert_eq!(
        fx.run(&["status", "--json"]).json()["installedVersion"],
        "0.0.9"
    );
    fs::create_dir_all(home.join("state")).unwrap();
    fs::write(
        home.join("state").join("install.json"),
        br#"{"version":"0.2.0"}"#,
    )
    .unwrap();
    assert_eq!(
        fx.run(&["status", "--json"]).json()["installedVersion"],
        "0.2.0"
    );
    let out = fx.run(&["install"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let record: Value =
        serde_json::from_slice(&fs::read(home.join("state").join("install.json")).unwrap())
            .unwrap();
    assert_eq!(record["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        fs::read(home.join("app").join("current.json")).unwrap(),
        br#"{"version":"0.0.9"}"#
    );
    assert_eq!(
        fx.run(&["status", "--json"]).json()["installedVersion"],
        env!("CARGO_PKG_VERSION")
    );
}
