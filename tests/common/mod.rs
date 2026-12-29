//! テスト共通の補助（作業フォルダーの作成と後片付け）。
//!
//! 置き場の既定は `validation/`、`SCRIPTURA_TEST_BASE` で変えられる。
//! 作った作業フォルダーは、`Scratch` を手放すと（テストの成否・panic を問わず）中身ごと消える。
//! 失敗の調査用に残したいときは、環境変数 `SCRIPTURA_KEEP_TEST_DIRS` を何か設定してテストを流す
//! （削除も、古い兄弟フォルダーの掃除も行わない）。
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::time::Duration;

/// 作業フォルダーを残す環境変数
const KEEP_ENV: &str = "SCRIPTURA_KEEP_TEST_DIRS";
/// これより古い兄弟フォルダーだけを掃除する（並行して動く別の実行のフォルダーを消さない）
const STALE_AFTER: Duration = Duration::from_secs(3600);

fn keep_requested() -> bool {
    std::env::var_os(KEEP_ENV).is_some()
}

/// テストの作業フォルダーの置き場（`SCRIPTURA_TEST_BASE`。未指定なら `validation/`）
pub fn base_dir() -> PathBuf {
    std::env::var_os("SCRIPTURA_TEST_BASE")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("validation"))
}

/// `dir` にテスト用の git 設定を書き、`GIT_CONFIG_GLOBAL` をそこへ向ける（利用者のグローバル設定が
/// テストの結果や所要時間を左右しないように）。システム設定は残す（`core.symlinks` などの既定を変えない）。
/// プロセス全体の環境変数を書き換えるので、並列のスレッドがある場合は呼び出し側で直列化する。
pub fn isolate_git_config(dir: &Path) {
    let file = dir.join("gitconfig");
    std::fs::write(
        &file,
        "[user]\n\tname = Hook fixture\n\temail = test@example.invalid\n\
         [core]\n\tautocrlf = false\n\tlongpaths = true\n\
         [maintenance]\n\tauto = false\n\
         [gc]\n\tauto = 0\n\
         [receive]\n\tautogc = false\n",
    )
    .expect("テスト用の git 設定を書けません");
    // SAFETY: nextest はテストごとに別プロセス。同じプロセスで走る場合は呼び出し側がロックを持つ。
    unsafe { std::env::set_var("GIT_CONFIG_GLOBAL", file) };
}

/// ひな形（`repo/` と `remote.git/`）を、今回の実行で 1 回だけ作って返す。
/// 一時名で作り終えてから rename するので、作りかけは他のプロセスに使われない。
/// 名前は `maintenance-` で始まるので、残ったひな形は後の実行の掃除（`sweep_stale`）で消える。
fn repo_template() -> &'static Path {
    static TEMPLATE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    TEMPLATE.get_or_init(|| {
        // `NEXTEST_RUN_ID` が無い（`cargo test`）ときは、プロセスごと（PID の再利用に備えて時刻も足す）。
        let run = std::env::var("NEXTEST_RUN_ID").unwrap_or_else(|_| {
            let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
            format!("{}-{now}", std::process::id())
        });
        let base = base_dir();
        let done = base.join(format!("maintenance-template-{run}"));
        if done.is_dir() {
            return done;
        }
        let building = base.join(format!(
            "maintenance-template-{run}.tmp{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&building).expect("ひな形のフォルダーを作れません");
        std::fs::write(building.join(MARKER), "").expect("印を書けません");
        build_template(&building);
        // 書いた直後はウイルス対策の検査で rename に失敗することがある。
        for _ in 0..20 {
            if std::fs::rename(&building, &done).is_ok() {
                return done;
            }
            if done.is_dir() {
                // 先に作り終えた側を使う。
                let _ = std::fs::remove_dir_all(&building);
                return done;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // rename できなくても、自分のひな形は作り終えている。
        building
    })
}

fn build_template(dir: &Path) {
    let root = dir.join("repo");
    let remote = dir.join("remote.git");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&remote).unwrap();
    git(&root, &["init", "-b", "main"]);
    git(&root, &["config", "user.email", "test@example.invalid"]);
    git(&root, &["config", "user.name", "Hook fixture"]);
    git(&root, &["config", "core.autocrlf", "false"]);
    for (name, body) in [
        ("source.txt", "initial"),
        ("AGENTS.md", "instructions"),
        ("DESIGN.md", "design"),
        ("README.md", "readme"),
    ] {
        std::fs::write(root.join(name), body).unwrap();
    }
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "initial"]);
    git(&remote, &["init", "--bare"]);
    git(&root, &["remote", "add", "origin", "../remote.git"]);
    git(&root, &["push", "-u", "origin", "main"]);
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// 初期コミットを push 済みのリポジトリ `root` と、そのリモート `remote`（bare）をひな形から作る。
/// 先に `isolate_git_config` を呼んでおくこと。
pub fn clone_fixture_repo(root: &Path, remote: &Path) {
    let template = repo_template();
    copy_tree(&template.join("repo"), root);
    copy_tree(&template.join("remote.git"), remote);
    git(
        root,
        &["remote", "set-url", "origin", remote.to_str().unwrap()],
    );
    // コピーで変わったファイルの stat 情報を index に取り込む（`git init` で作った場合と判定をそろえる）。
    git(root, &["update-index", "-q", "--refresh"]);
}

/// `git -C <path> <args>` を実行し、成功を確かめて標準出力を返す。
pub fn git(path: &Path, args: &[&str]) -> String {
    let r = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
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

/// `Scratch` が作業フォルダーに置く印。掃除は、この印のあるフォルダーだけを対象にする
const MARKER: &str = ".scriptura-scratch";

/// 値を手放すと中身ごと消す作業フォルダー
pub struct Scratch(PathBuf);

impl Scratch {
    /// `parent` の下に `<prefix><suffix>` を作る（親フォルダーも作る。親は消さない）。
    /// 作業フォルダーには印のファイルを置く。作る前に、`parent` の下にある `prefix` で始まり、
    /// 印があり、実体のディレクトリ（リンク・ジャンクションでない）で、更新から 1 時間より古い兄弟を掃除する
    pub fn create(parent: &Path, prefix: &str, suffix: &str) -> Scratch {
        let dir = parent.join(format!("{prefix}{suffix}"));
        std::fs::create_dir_all(&dir).expect("作業フォルダーを作れません");
        std::fs::write(dir.join(MARKER), "").expect("印を書けません");
        if !keep_requested() {
            sweep_stale(parent, prefix, &dir);
        }
        Scratch(dir)
    }
}

/// リンク・ジャンクションでない実体のディレクトリか
fn is_real_dir(entry: &std::fs::DirEntry) -> bool {
    let Ok(kind) = entry.file_type() else {
        return false;
    };
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT（ジャンクションも含む）
        entry
            .metadata()
            .map_or(true, |m| m.file_attributes() & 0x400 != 0)
    };
    #[cfg(not(windows))]
    let reparse = false;
    kind.is_dir() && !kind.is_symlink() && !reparse
}

fn is_stale(entry: &std::fs::DirEntry) -> bool {
    entry
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age > STALE_AFTER)
}

fn sweep_stale(parent: &Path, prefix: &str, own: &Path) {
    let entries = std::fs::read_dir(parent).into_iter().flatten().flatten();
    for old in entries {
        let path = old.path();
        let named = old
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with(prefix));
        if named
            && path != own
            && is_real_dir(&old)
            && path.join(MARKER).is_file()
            && is_stale(&old)
        {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

impl std::ops::Deref for Scratch {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if keep_requested() {
            return;
        }
        // 起動したプロセスの終了やウイルス対策の検査で、消せるまで少しかかることがある
        for _ in 0..10 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
