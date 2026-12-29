use serde_json::{Value, json};
use std::{
    env, fs,
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
};
fn main() {
    let role = env::current_exe()
        .unwrap()
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .to_lowercase();
    let args: Vec<String> = env::args().skip(1).collect();
    // 保守 worker（Claude Code CLI）のスタブ。
    if role == "claude" {
        // `claude auth status`（doctor の認証確認）。worker 用の記録・書込みはせず、応答だけ返す。
        if args.first().map(String::as_str) == Some("auth")
            && args.get(1).map(String::as_str) == Some("status")
        {
            // worker と同じ環境変数除去がかかっているかをテストで確認するため、漏れた変数名だけ記録する。
            if let Some(log) = env::var_os("HOOK_STUB_AUTH_LOG") {
                let inherited: Vec<&str> =
                    ["CLAUDECODE", "CLAUDE_CODE_SIMPLE", "ANTHROPIC_BASE_URL"]
                        .into_iter()
                        .filter(|k| env::var_os(k).is_some())
                        .collect();
                fs::write(log, json!({"inherited_host_env": inherited}).to_string()).unwrap();
            }
            // 秘密風の文字列を含む応答でも doctor が出力へ写さないことを確かめる（既定は未設定）。
            println!(
                "{}",
                env::var("HOOK_STUB_AUTH_JSON").unwrap_or_else(|_| {
                    json!({"loggedIn": true, "authMethod": "claude.ai"}).to_string()
                })
            );
            if let Ok(message) = env::var("HOOK_STUB_AUTH_STDERR") {
                eprintln!("{message}");
            }
            std::process::exit(
                env::var("HOOK_STUB_AUTH_EXIT")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
            );
        }
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input).unwrap();
        // デスクトップセッション由来の環境変数が worker へ漏れていないかをテストで確認するために記録する。
        let inherited: Vec<&str> = ["CLAUDECODE", "CLAUDE_CODE_SIMPLE", "ANTHROPIC_BASE_URL"]
            .into_iter()
            .filter(|k| env::var_os(k).is_some())
            .collect();
        let oauth_token_kept = env::var_os("CLAUDE_CODE_OAUTH_TOKEN").is_some();
        fs::write(env::var_os("HOOK_STUB_PROMPT").unwrap(),json!({"args":args,"prompt":input,"worker_env":env::var("SCRIPTURA_WORKER").ok(),"inherited_host_env":inherited,"oauth_token_kept":oauth_token_kept}).to_string()).unwrap();
        // timeout の順守を確かめるため、指定秒数だけ居座る（親が期限で強制終了する想定）。
        if let Ok(seconds) = env::var("HOOK_STUB_SLEEP") {
            std::thread::sleep(std::time::Duration::from_secs(seconds.parse().unwrap_or(0)));
        }
        // テストが指定のファイルを作るまで待つ（実行中の割り込みを、固定の時間に頼らず順序づける）。
        if let Some(path) = env::var_os("HOOK_STUB_WAIT_FOR") {
            let path = PathBuf::from(path);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
            while !path.exists() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "waited too long for {}",
                    path.display()
                );
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        // 起動回数を数え、各回のプロンプトを `<HOOK_STUB_PROMPT>.<n>` に残す（再実行のテスト用）。
        let prompt_path = PathBuf::from(env::var_os("HOOK_STUB_PROMPT").unwrap());
        let count_path = prompt_path.with_extension("runs");
        let run_number = fs::read_to_string(&count_path)
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(0)
            + 1;
        fs::write(&count_path, run_number.to_string()).unwrap();
        let mut numbered = prompt_path.clone().into_os_string();
        numbered.push(format!(".{run_number}"));
        fs::copy(&prompt_path, PathBuf::from(numbered)).unwrap();
        if let Ok(p) = env::var("HOOK_STUB_WRITES") {
            let parsed: Value = serde_json::from_str(&p).unwrap();
            // 配列なら n 回目の起動で n 番目（足りなければ最後）を書く。オブジェクトなら毎回同じ。
            let writes: Value = match parsed.as_array() {
                Some(list) => list[(run_number - 1).min(list.len() - 1)].clone(),
                None => parsed,
            };
            for (path, value) in writes.as_object().unwrap() {
                let target = PathBuf::from(path);
                // null は、そのファイルを worker が消した動作（空の親フォルダーは残す）。
                if value.is_null() {
                    let _ = fs::remove_file(target);
                    continue;
                }
                if let Some(p) = target.parent() {
                    fs::create_dir_all(p).unwrap();
                }
                fs::write(target, value.as_str().unwrap()).unwrap();
            }
        }
        // `<n>:<秒>` なら、n 回目の起動だけ、書いた後で指定秒数居座る（書きかけのまま期限切れにする）。
        if let Ok(spec) = env::var("HOOK_STUB_SLEEP_AFTER_WRITE")
            && let Some((run, seconds)) = spec.split_once(':')
            && run.parse::<usize>().ok() == Some(run_number)
        {
            // 書き込みが済んだ印（期限より前に書けたことを、テストが確かめられるようにする）。
            fs::write(
                prompt_path.with_extension("written"),
                run_number.to_string(),
            )
            .unwrap();
            std::thread::sleep(std::time::Duration::from_secs(seconds.parse().unwrap_or(0)));
        }
        if let Ok(remote) = env::var("HOOK_STUB_GITHUB_AFTER_WORKER") {
            Command::new(env::var_os("HOOK_REAL_GIT").unwrap())
                .args(["remote", "set-url", "--push", "origin", &remote])
                .status()
                .unwrap();
        }
        if env::var("HOOK_STUB_HEAD_CHANGE").is_ok() {
            let git = env::var_os("HOOK_REAL_GIT").unwrap();
            fs::write("source.txt", "concurrent commit").unwrap();
            assert!(
                Command::new(&git)
                    .args(["add", "source.txt"])
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(
                Command::new(git)
                    .args(["commit", "-m", "concurrent"])
                    .stdout(Stdio::null())
                    .status()
                    .unwrap()
                    .success()
            );
        }
        if env::var("HOOK_STUB_REMOTE_ADVANCE").is_ok() {
            // 別のセッションの push を模す。ローカルの HEAD は動かさず、リモートだけを 1 commit 進める。
            let git = env::var_os("HOOK_REAL_GIT").unwrap();
            let run = |args: &[&str], index: Option<&PathBuf>| {
                let mut command = Command::new(&git);
                command.args(args);
                if let Some(index) = index {
                    command.env("GIT_INDEX_FILE", index);
                }
                let out = command.output().unwrap();
                assert!(out.status.success(), "{args:?}");
                String::from_utf8(out.stdout).unwrap().trim().to_owned()
            };
            // `HOOK_STUB_REMOTE_ADVANCE_FILE` があれば、そのファイルを書き換えた木にする。
            let tree = match env::var("HOOK_STUB_REMOTE_ADVANCE_FILE") {
                Ok(file) => {
                    let scratch =
                        env::temp_dir().join(format!("remote-advance-{}", std::process::id()));
                    let index = scratch.with_extension("index");
                    fs::write(&scratch, "remote edit\n").unwrap();
                    let blob = run(&["hash-object", "-w", scratch.to_str().unwrap()], None);
                    run(&["read-tree", "HEAD"], Some(&index));
                    run(
                        &[
                            "update-index",
                            "--add",
                            "--cacheinfo",
                            &format!("100644,{blob},{file}"),
                        ],
                        Some(&index),
                    );
                    let tree = run(&["write-tree"], Some(&index));
                    let _ = fs::remove_file(&scratch);
                    let _ = fs::remove_file(&index);
                    tree
                }
                Err(_) => run(&["rev-parse", "HEAD^{tree}"], None),
            };
            // `HOOK_STUB_REMOTE_ADVANCE_DIVERGE` なら、開始時の HEAD の子孫にならない commit にする。
            let diverge = env::var("HOOK_STUB_REMOTE_ADVANCE_DIVERGE").is_ok();
            let parent = if diverge { "HEAD~1" } else { "HEAD" };
            let commit = run(
                &["commit-tree", &tree, "-p", parent, "-m", "remote advance"],
                None,
            );
            let target = format!("{commit}:refs/heads/main");
            // 別のクローンからの push と同じく、追跡ブランチ（origin/main）は進めない（push のあとで元に戻す）。
            let tracking = run(&["rev-parse", "refs/remotes/origin/main"], None);
            let mut push = vec!["push", "origin", target.as_str()];
            if diverge {
                push.insert(1, "--force");
            }
            assert!(
                Command::new(&git)
                    .args(&push)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .unwrap()
                    .success()
            );
            run(&["update-ref", "refs/remotes/origin/main", &tracking], None);
        }
        if let Ok(text) = env::var("HOOK_STUB_STDOUT") {
            println!("{text}");
        }
        std::process::exit(
            env::var("HOOK_STUB_EXIT")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
        );
    } else if role == "gh" {
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input).unwrap();
        if let Ok(path) = env::var("HOOK_STUB_GH_LOG") {
            let mut file = fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(path)
                .unwrap();
            writeln!(file, "{input}").unwrap();
        }
        let default=json!({"data":{"repository":{"ref":{"associatedPullRequests":{"nodes":[],"pageInfo":{"hasNextPage":false,"endCursor":null}}}}}}).to_string();
        let mut response = env::var("HOOK_STUB_GH_JSON_FILE")
            .ok()
            .map(|p| fs::read_to_string(p).unwrap())
            .or_else(|| env::var("HOOK_STUB_GH_JSON").ok())
            .unwrap_or(default);
        if let Ok(threshold) = env::var("HOOK_STUB_GH_BLOCK_AFTER") {
            let counter =
                PathBuf::from(env::var_os("HOOK_STUB_PROMPT").unwrap()).with_extension("gh-count");
            let n = fs::read_to_string(&counter)
                .ok()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0)
                + 1;
            fs::write(counter, n.to_string()).unwrap();
            if n > threshold.parse::<usize>().unwrap() {
                response=json!({"data":{"repository":{"ref":{"associatedPullRequests":{"nodes":[{"isCrossRepository":true,"headRefName":"main","headRepository":{"nameWithOwner":"owner/repo"},"baseRepository":{"nameWithOwner":"other/repo"}}],"pageInfo":{"hasNextPage":false}}}}}}).to_string();
            }
        }
        println!("{response}");
        std::process::exit(
            env::var("HOOK_STUB_GH_EXIT")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
        );
    } else if role == "pipe-parent" || role == "detached-parent" || role == "null-parent" {
        #[cfg(windows)]
        if role == "detached-parent" {
            unsafe {
                #[link(name = "kernel32")]
                unsafe extern "system" {
                    fn GetStdHandle(which: u32) -> *mut core::ffi::c_void;
                    fn SetHandleInformation(
                        handle: *mut core::ffi::c_void,
                        mask: u32,
                        flags: u32,
                    ) -> i32;
                }
                for id in [-10i32, -11, -12] {
                    let handle = GetStdHandle(id as u32);
                    if !handle.is_null() && handle as isize != -1 {
                        assert_ne!(SetHandleInformation(handle, 1, 0), 0);
                    }
                }
            }
        }
        let exe = env::current_exe()
            .unwrap()
            .with_file_name(format!("pipe-grandchild{}", env::consts::EXE_SUFFIX));
        // 親が孫を待たずに終わる状況そのものが試験の対象なので、wait しない。
        #[allow(clippy::zombie_processes)]
        let child = Command::new(exe)
            .stdin(if role != "pipe-parent" {
                Stdio::null()
            } else {
                Stdio::inherit()
            })
            .stdout(if role != "pipe-parent" {
                Stdio::null()
            } else {
                Stdio::inherit()
            })
            .stderr(if role != "pipe-parent" {
                Stdio::null()
            } else {
                Stdio::inherit()
            })
            .spawn()
            .unwrap();
        fs::write(
            env::var_os("HOOK_CHILD_PID").unwrap(),
            child.id().to_string(),
        )
        .unwrap();
        if env::var("HOOK_PARENT_SLEEP").is_ok() {
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
    } else if role == "pipe-grandchild" {
        eprintln!("diagnostic inherited");
        if let Some(path) = env::var_os("HOOK_CHILD_EXIT") {
            for _ in 0..600 {
                if PathBuf::from(&path).exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        } else {
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
    } else if role == "managed-host" {
        let exe = env::current_exe()
            .unwrap()
            .with_file_name(format!("pipe-parent{}", env::consts::EXE_SUFFIX));
        let c = scriptura::process::command(exe.to_str().unwrap());
        let _ = scriptura::process::capture(c, None, std::time::Duration::from_secs(60), true);
    } else if role == "gpg" {
        // `gpg.program` の代役。署名（`-bsau`）は固定の署名を返し、検証は固定文だけを出して成功する。
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input).unwrap();
        if args.iter().any(|a| a == "-bsau") {
            println!("-----BEGIN PGP SIGNATURE-----\n\nfake\n-----END PGP SIGNATURE-----");
            eprintln!("[GNUPG:] SIG_CREATED D 1 8 00 0 0000000000000000");
        } else {
            eprintln!("gpg: fake signature check");
        }
    } else if role == "git" {
        if args.iter().any(|a| a == "push") && env::var("HOOK_GIT_FAIL_PUSH").is_ok()
            || args.iter().any(|a| a == "commit") && env::var("HOOK_GIT_FAIL_COMMIT").is_ok()
        {
            std::process::exit(1)
        }
        // `HOOK_GIT_WRITE_ON_LS_REMOTE`（JSON の {パス: 内容}）: ls-remote のたびにそのファイルを書く
        // （worker の終了後、公開の確認の前に利用者が文書を編集した状況を作る）。
        if args.iter().any(|a| a == "ls-remote")
            && let Ok(spec) = env::var("HOOK_GIT_WRITE_ON_LS_REMOTE")
        {
            let writes: Value = serde_json::from_str(&spec).unwrap();
            for (path, value) in writes.as_object().unwrap() {
                fs::write(path, value.as_str().unwrap()).unwrap();
            }
        }
        let status = Command::new(env::var_os("HOOK_REAL_GIT").unwrap())
            .args(&args)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .unwrap();
        if status.success()
            && env::var("HOOK_GIT_UNCERTAIN_OPERATION")
                .is_ok_and(|operation| args.iter().any(|arg| arg == &operation))
        {
            // git が終わったあとも孫が残る状況そのものが試験の対象なので、wait しない。
            #[allow(clippy::zombie_processes)]
            let child = Command::new(
                env::current_exe()
                    .unwrap()
                    .with_file_name(format!("pipe-grandchild{}", env::consts::EXE_SUFFIX)),
            )
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
            fs::write(
                env::var_os("HOOK_CHILD_PID").unwrap(),
                child.id().to_string(),
            )
            .unwrap();
        }
        std::process::exit(status.code().unwrap_or(1));
    } else {
        eprintln!("unsupported fixture role {role}");
        std::process::exit(2)
    }
}
