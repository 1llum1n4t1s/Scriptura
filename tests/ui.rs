//! 管理画面（src/ui/）の契約テスト。
//!
//! 方式: axum の Router をそのまま `tower::ServiceExt::oneshot` で呼ぶ（実バインドは 1 本だけ、子プロセスで確認）。
//! 隔離: 画面の一部（状態 DB・doctor・settings.json）は環境変数で場所を決めるため、テストごとに
//! `SCRIPTURA_HOME` / `SCRIPTURA_CONFIG` / `SCRIPTURA_DB` / `CLAUDE_CONFIG_DIR` / `LOCALAPPDATA` / `PATH`
//! （先頭にスタブの claude）を一時フォルダーへ向ける。環境変数はプロセス全体の値なので、グローバルな Mutex で
//! テストを直列化する（nextest はテストごとに別プロセスなので効かないが、`cargo test` でも安全なよう残す）。実環境の設定・状態は読み書きしない。
//! fixture の置き場は `SCRIPTURA_TEST_BASE`（未指定なら既存テストと同じ `validation/`）。
//! 作業フォルダーはテストの終わりに消す（残すときは `SCRIPTURA_KEEP_TEST_DIRS`。`tests/common/mod.rs`）。
#![cfg(all(feature = "test-support", feature = "ui"))]
mod common;
use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Request, StatusCode, header},
};
use common::Scratch;
use http_body_util::BodyExt;
use regex::Regex;
use scriptura::{
    config::{self, Config, Loaded, Permission, Store},
    ui::{self, AppState},
};
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tower::ServiceExt;

static LOCK: Mutex<()> = Mutex::new(());
static COUNTER: AtomicUsize = AtomicUsize::new(0);
const PORT: u16 = 7468;
const HOST: &str = "127.0.0.1:7468";
const ORIGIN: &str = "http://127.0.0.1:7468";

/// 応答（状態・ヘッダー・本文）。
struct Resp {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Resp {
    fn location(&self) -> String {
        self.headers
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    }
}

/// askama がエスケープした属性値を戻す（確認画面の hidden を送り直すため）。
fn unescape(text: &str) -> String {
    // askama は数値参照（&#60; など）で出力する。名前付きの参照も念のため戻す。
    text.replace("&#34;", "\"")
        .replace("&#39;", "'")
        .replace("&#60;", "<")
        .replace("&#62;", ">")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#38;", "&")
        .replace("&amp;", "&")
}

struct Fx {
    _guard: MutexGuard<'static, ()>,
    base: PathBuf,
    repo: PathBuf,
    store: Store,
    app: Router,
    cookie: String,
    csrf: String,
    /// 最後に手放す（テストの成否を問わず、作業フォルダーを消す）
    _scratch: Scratch,
}

impl Fx {
    /// 空の一時環境と、push 済みの Git リポジトリ（main が upstream を持つ）を作り、画面へログインする。
    async fn new() -> Self {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let scratch = Scratch::create(
            &common::base_dir(),
            "ui-",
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
        // 状態フォルダー（state）は作らない（閲覧で作られないことを確かめるため）。
        for dir in ["bin", "home", "claude", "localappdata"] {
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
        let path = env::join_paths(
            std::iter::once(base.join("bin"))
                .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
        )
        .unwrap();
        // SAFETY: テストは LOCK で直列化しており、環境変数を同時に読み書きするスレッドは無い。
        unsafe {
            env::set_var("SCRIPTURA_HOME", base.join("home"));
            env::set_var("SCRIPTURA_CONFIG", base.join("config.toml"));
            env::set_var("SCRIPTURA_DB", base.join("state").join("state.sqlite3"));
            env::set_var("CLAUDE_CONFIG_DIR", base.join("claude"));
            env::set_var("LOCALAPPDATA", base.join("localappdata"));
            env::set_var("HOOK_STUB_PROMPT", base.join("prompt.json"));
            env::set_var("PATH", path);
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
                "HOOK_STUB_SLEEP",
                // モデル一覧の取得に使う環境変数のキー。実在の API へ繋がないよう、既定では無い状態にする。
                "ANTHROPIC_API_KEY",
                // 更新のインストールの結果の差し替え口（各テストが必要なときだけ設定する）。
                "SCRIPTURA_TEST_PANEL_INSTALL",
                "SCRIPTURA_TEST_PANEL_INSTALL_HOLD",
            ] {
                env::remove_var(key);
            }
        }
        ui::models::set_endpoint_for_tests(None);
        ui::models::reset_cache_for_tests();
        let repo = base.join("repo");
        make_repo(&repo);
        let bare = base.join("remote.git");
        let r = Command::new("git")
            .args(["init", "--bare", "-b", "main", bare.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(r.status.success());
        common::git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
        common::git(&repo, &["push", "-u", "origin", "main"]);
        let store = Store::current();
        assert_eq!(store.config_file, base.join("config.toml"));
        let (state, key) = AppState::new(store.clone(), PORT);
        let app = ui::router(state);
        let mut fx = Self {
            _guard: guard,
            base,
            repo,
            store,
            app,
            cookie: String::new(),
            csrf: String::new(),
            _scratch: scratch,
        };
        let r = fx.raw(get(&format!("/auth?key={key}"))).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
        let set = r.headers[header::SET_COOKIE].to_str().unwrap().to_string();
        fx.cookie = set.split(';').next().unwrap().to_string();
        let page = fx.get("/").await;
        assert_eq!(page.status, StatusCode::OK, "{}", page.body);
        fx.csrf = Regex::new(r#"name="csrf" value="([0-9a-f]{64})""#)
            .unwrap()
            .captures(&page.body)
            .unwrap()[1]
            .to_string();
        fx
    }

    async fn raw(&self, mut req: Request<Body>) -> Resp {
        // 既存の期待は日本語の画面文言なので、既定では Accept-Language: ja で要求する
        // （画面の言語は Cookie → Accept-Language → 英語。言語そのものの検査は tests/localization.rs）。
        req.headers_mut()
            .entry(header::ACCEPT_LANGUAGE)
            .or_insert(header::HeaderValue::from_static("ja"));
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        Resp {
            status,
            headers,
            body: String::from_utf8_lossy(&bytes).into_owned(),
        }
    }

    async fn get(&self, path: &str) -> Resp {
        let mut req = get(path);
        req.headers_mut()
            .insert(header::COOKIE, self.cookie.parse().unwrap());
        self.raw(req).await
    }

    /// CSRF・Origin・Cookie 付きの POST（`pairs` に csrf を足して送る）。
    async fn post(&self, path: &str, pairs: &[(&str, &str)]) -> Resp {
        let mut all: Vec<(String, String)> = vec![("csrf".into(), self.csrf.clone())];
        all.extend(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        self.post_exact(path, &all).await
    }

    async fn post_exact(&self, path: &str, pairs: &[(String, String)]) -> Resp {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        let req = Request::post(path)
            .header(header::HOST, HOST)
            .header(header::ORIGIN, ORIGIN)
            .header(header::COOKIE, &self.cookie)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap();
        self.raw(req).await
    }

    /// 二段階確認つきの POST。1 回目は確認画面（書き込まない）を返し、その hidden をそのまま送り直す。
    async fn post_confirmed(&self, path: &str, pairs: &[(&str, &str)]) -> Resp {
        let first = self.post(path, pairs).await;
        assert_eq!(first.status, StatusCode::OK, "{}", first.body);
        assert!(first.body.contains("確認してください"), "{}", first.body);
        self.post_exact(path, &hidden_fields(&first.body)).await
    }

    /// 画面（`body`）の `action` のフォームを、表示された値のまま送信する（利用者が何も変えずに保存する操作）。
    async fn submit(&self, body: &str, action: &str) -> Resp {
        self.post_exact(action, &form_pairs(body, action)).await
    }

    fn revision(&self) -> String {
        config::read_at(&self.store.config_file)
            .revision
            .to_string()
    }

    fn config(&self) -> Config {
        match config::load_from(&self.store.config_file) {
            Loaded::Ok(c) => c,
            other => panic!("設定を読めません: {other:?}"),
        }
    }

    /// 画面から `repo` の親フォルダーを監視フォルダーに足し（範囲が広がるので確認画面を挟む）、
    /// 現在の push を処理済みにして状態 DB へ記録する。状態 DB のキー（正規化した root）を返す。
    async fn enable(&self, repo: &Path) -> String {
        let folder = repo.parent().unwrap().to_string_lossy().into_owned();
        let watched =
            match config::load_from(&self.store.config_file) {
                Loaded::Ok(c) => c.watch.folders.iter().any(|f| {
                    f.trim_end_matches(['/', '\\']) == folder.trim_end_matches(['/', '\\'])
                }),
                _ => false,
            };
        if !watched {
            let rev = self.revision();
            let r = self
                .post_confirmed(
                    "/repos/watch/add",
                    &[("revision", rev.as_str()), ("path", folder.as_str())],
                )
                .await;
            assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
        }
        // 現在の push を処理済み位置として状態 DB に記録する（保守はしない）。
        let init = scriptura::maintenance::PollOptions {
            initialize: true,
            ..Default::default()
        };
        scriptura::maintenance::poll_repository_with(
            repo,
            init,
            None,
            &scriptura::maintenance::PollPlan::Silent,
        )
        .unwrap();
        scriptura::timing::repo_key(repo).expect("状態 DB のキー")
    }
}

/// 次の秒の頭まで待つ（reflog の時刻は整数秒なので、前後の操作を別の秒に分ける）。
fn next_second() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    let rest = 1_000_000_000 - u64::from(now.subsec_nanos());
    std::thread::sleep(std::time::Duration::from_nanos(rest + 20_000_000));
}

fn make_repo(path: &Path) {
    fs::create_dir_all(path).unwrap();
    let g = |args: &[&str]| common::git(path, args);
    g(&["init", "-b", "main"]);
    g(&["config", "user.email", "test@example.invalid"]);
    g(&["config", "user.name", "UI fixture"]);
    g(&["config", "core.autocrlf", "false"]);
    fs::write(path.join("source.txt"), "initial").unwrap();
    fs::write(path.join("README.md"), "readme\n").unwrap();
    g(&["add", "."]);
    g(&["commit", "-m", "initial"]);
}

fn get(path: &str) -> Request<Body> {
    Request::get(path)
        .header(header::HOST, HOST)
        .body(Body::empty())
        .unwrap()
}

/// 確認画面のフォームの hidden（csrf・confirm・引き継いだ値）を取り出す。
fn hidden_fields(body: &str) -> Vec<(String, String)> {
    Regex::new(r#"<input type="hidden" name="([^"]+)" value="([^"]*)">"#)
        .unwrap()
        .captures_iter(body)
        .map(|c| (unescape(&c[1]), unescape(&c[2])))
        .collect()
}

/// 画面のフォーム（`action` が一致するもの）を、ブラウザーが送るのと同じ値の組にする
/// （input は値、チェックボックスはチェック済みだけ、textarea は本文、select は選択中の option）。
fn form_pairs(body: &str, action: &str) -> Vec<(String, String)> {
    let marker = format!("action=\"{action}\"");
    let at = body.find(&marker).unwrap_or_else(|| panic!("{action}"));
    let start = body[..at].rfind("<form").unwrap();
    let form = &body[start..start + body[start..].find("</form>").unwrap()];
    let attr = |tag: &str, name: &str| -> Option<String> {
        Regex::new(&format!(r#"\s{name}="([^"]*)""#))
            .unwrap()
            .captures(tag)
            .map(|c| unescape(&c[1]))
    };
    let controls = Regex::new(
        r"(?s)<input\b[^>]*>|<textarea\b[^>]*>.*?</textarea>|<select\b[^>]*>.*?</select>",
    )
    .unwrap();
    let options = Regex::new(r#"<option value="([^"]*)"( selected)?>"#).unwrap();
    let checked = Regex::new(r"\schecked[\s>]").unwrap();
    let mut out = Vec::new();
    for m in controls.find_iter(form) {
        let text = m.as_str();
        let head = &text[..text.find('>').unwrap() + 1];
        let Some(name) = attr(head, "name") else {
            continue;
        };
        // `form="..."` で別のフォームに結んだ欄は、ブラウザーもこのフォームには送らない。
        if attr(head, "form").is_some() {
            continue;
        }
        if text.starts_with("<textarea") {
            let inner = &text[head.len()..text.len() - "</textarea>".len()];
            out.push((name, unescape(inner)));
        } else if text.starts_with("<select") {
            let all: Vec<_> = options.captures_iter(text).collect();
            let chosen = all.iter().find(|c| c.get(2).is_some()).or(all.first());
            if let Some(c) = chosen {
                out.push((name, unescape(&c[1])));
            }
        } else {
            let kind = attr(head, "type").unwrap_or_else(|| "text".into());
            if matches!(kind.as_str(), "submit" | "button") {
                continue;
            }
            if kind == "checkbox" && !checked.is_match(head) {
                continue;
            }
            out.push((name, attr(head, "value").unwrap_or_default()));
        }
    }
    out
}

fn set_hidden(fields: &mut [(String, String)], name: &str, value: &str) {
    for (k, v) in fields.iter_mut() {
        if k == name {
            *v = value.to_string();
        }
    }
}

// ---------------------------------------------------------------------------
// 保護（Host・Origin・Cookie・使い捨て鍵・CSRF・応答ヘッダー）
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_origin_cookie_and_one_time_key_are_enforced() {
    let fx = Fx::new().await;
    // Host が違えば 403（DNS rebinding 対策）。Cookie があっても同じ。
    let mut req = Request::get("/")
        .header(header::HOST, "evil.example:7468")
        .header(header::COOKIE, &fx.cookie)
        .body(Body::empty())
        .unwrap();
    assert_eq!(fx.raw(req).await.status, StatusCode::FORBIDDEN);
    req = Request::get("/")
        .header(header::HOST, "127.0.0.1:9999")
        .header(header::COOKIE, &fx.cookie)
        .body(Body::empty())
        .unwrap();
    assert_eq!(fx.raw(req).await.status, StatusCode::FORBIDDEN);
    // localhost は受け付ける。
    req = Request::get("/")
        .header(header::HOST, "localhost:7468")
        .header(header::COOKIE, &fx.cookie)
        .body(Body::empty())
        .unwrap();
    assert_eq!(fx.raw(req).await.status, StatusCode::OK);
    // Origin が別サイトなら 403。
    req = Request::get("/")
        .header(header::HOST, HOST)
        .header(header::ORIGIN, "http://evil.example")
        .header(header::COOKIE, &fx.cookie)
        .body(Body::empty())
        .unwrap();
    let r = fx.raw(req).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    // 拒否の応答にも保護ヘッダーが付く。
    let csp = r.headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(csp.contains("default-src 'self'") && csp.contains("frame-ancestors 'none'"));
    assert!(csp.contains("form-action 'self'"));
    assert_eq!(r.headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(r.headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(r.headers[header::REFERRER_POLICY], "same-origin");
    // Cookie が無ければ 401（scriptura ui から開くよう案内）。
    let r = fx.raw(get("/repos")).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(r.body.contains("scriptura ui"));
    assert!(r.headers.contains_key(header::CONTENT_SECURITY_POLICY));
    // 偽の Cookie も 401。
    req = Request::get("/")
        .header(header::HOST, HOST)
        .header(
            header::COOKIE,
            format!("{}=deadbeef", ui::session_cookie_name(7468)),
        )
        .body(Body::empty())
        .unwrap();
    assert_eq!(fx.raw(req).await.status, StatusCode::UNAUTHORIZED);
    // Cookie なしで開けるのは /auth と同梱の静的ファイルだけ。存在しない /assets/* は 401 で、
    // 画面の枠（CSRF トークンを含む）を返さない。
    let r = fx.raw(get("/assets/nope")).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(!r.body.contains(&fx.csrf));
    assert!(!Regex::new("[0-9a-f]{64}").unwrap().is_match(&r.body));
    let css = fx.raw(get("/assets/app.css")).await;
    assert_eq!(css.status, StatusCode::OK);
    assert_eq!(css.headers[header::CACHE_CONTROL], "no-store");
    // フォントは版入りの URL で長期間キャッシュさせる。CSS と先読みの URL は配信するものと一致する。
    let login = fx.raw(get("/")).await;
    let home = fx.get("/").await;
    for weight in ["regular", "semibold"] {
        let url = format!("/assets/fonts/ibm-plex-sans-jp-3.0.0-{weight}.woff2");
        let font = fx.raw(get(&url)).await;
        assert_eq!(font.status, StatusCode::OK, "{url}");
        assert_eq!(font.headers[header::CONTENT_TYPE], "font/woff2");
        assert_eq!(
            font.headers[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        assert!(font.body.starts_with("wOF2"), "{url}");
        assert!(css.body.contains(&url), "{url}");
        assert!(
            login.body.contains(&url) && home.body.contains(&url),
            "{url}"
        );
    }
    // 使い捨て鍵は一度だけ（Fx::new で使用済み）。違う鍵も 401。
    let r = fx.raw(get("/auth?key=0000")).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(!r.headers.contains_key(header::SET_COOKIE));
}

// LOCK はテストの終わりまで持つ（Fx の `_guard` と同じ。環境変数を使うほかのテストと並行させない）。
#[allow(clippy::await_holding_lock)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_cookie_is_http_only_strict_and_key_is_single_use() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 鍵の交換だけを見るので、設定・状態の場所は存在しないパスでよい（何も書かれない）。
    let unused = common::base_dir().join("ui-unused");
    let store = Store::new(unused.join("config.toml"), unused.join("state"));
    let (state, key) = AppState::new(store, PORT);
    let app = ui::router(state);
    let res = app
        .clone()
        .oneshot(get(&format!("/auth?key={key}")))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(res.headers()[header::LOCATION], "/");
    let cookie = res.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.starts_with(&format!("{}=", ui::session_cookie_name(7468))));
    assert!(cookie.contains("HttpOnly"));
    assert!(cookie.contains("SameSite=Strict"));
    assert!(cookie.contains("Path=/"));
    // 2 回目は無効。
    let again = app.oneshot(get(&format!("/auth?key={key}"))).await.unwrap();
    assert_eq!(again.status(), StatusCode::UNAUTHORIZED);
    assert!(!again.headers().contains_key(header::SET_COOKIE));
}

/// 常駐（`--tray`）のための鍵の発行し直しとセッションの失効。
// LOCK はテストの終わりまで持つ（Fx の `_guard` と同じ。環境変数を使うほかのテストと並行させない）。
#[allow(clippy::await_holding_lock)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reissued_keys_replace_old_ones_and_expired_sessions_are_refused() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 鍵と Cookie だけを見るので、設定・状態の場所は存在しないパスでよい（何も書かれない）。
    let unused = common::base_dir().join("ui-unused");
    let store = Store::new(unused.join("config.toml"), unused.join("state"));
    let (state, first) = AppState::new(store, PORT);
    let app = ui::router(state.clone());
    let auth = |key: String| {
        let app = app.clone();
        async move { app.oneshot(get(&format!("/auth?key={key}"))).await.unwrap() }
    };
    let with_cookie = |cookie: String| {
        let app = app.clone();
        async move {
            let mut req = get("/no-such-page");
            req.headers_mut()
                .insert(header::COOKIE, cookie.parse().unwrap());
            app.oneshot(req).await.unwrap().status()
        }
    };
    let cookie_of = |res: &axum::response::Response| {
        res.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string()
    };

    // 発行し直すと、使われなかった前の鍵は無効になる（起動時の鍵も、その次の鍵も）。
    let second = state.issue_key();
    assert_eq!(auth(first).await.status(), StatusCode::UNAUTHORIZED);
    let third = state.issue_key();
    assert_ne!(second, third);
    assert_eq!(auth(second).await.status(), StatusCode::UNAUTHORIZED);
    // 新しい鍵は一度だけ使える。
    let res = auth(third.clone()).await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    let cookie = cookie_of(&res);
    assert_eq!(auth(third).await.status(), StatusCode::UNAUTHORIZED);
    // 期限の切れた鍵は使えない。
    let stale = state.issue_key_for(std::time::Duration::ZERO);
    let res = auth(stale).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(!res.headers().contains_key(header::SET_COOKIE));

    // セッションが有効なあいだは画面に入れる（存在しないページは 404）。
    assert_eq!(with_cookie(cookie.clone()).await, StatusCode::NOT_FOUND);
    // 鍵を発行し直しても、すでに入っているセッションは切れない（開いたままのタブのログインが保たれる）。
    // 未使用の古い鍵だけが無効になる。Cookie 名はポートごと（同じホストの別ポートの起動と上書きし合わない）。
    let unused_key = state.issue_key();
    let again = state.issue_key();
    assert_eq!(auth(unused_key).await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(with_cookie(cookie.clone()).await, StatusCode::NOT_FOUND);
    let res = auth(again).await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(with_cookie(cookie_of(&res)).await, StatusCode::NOT_FOUND);
    assert_eq!(with_cookie(cookie).await, StatusCode::NOT_FOUND);
}

/// 常駐（`--tray`）では、ログインが切れた画面とフッターが常駐の事実に合う文言になる
/// （コンソールの URL は無く、無操作でも終了しない）。通常起動は従来の文言のまま。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resident_screens_explain_reopening_from_the_tray() {
    let fx = Fx::new().await;
    let ja = |path: &str, cookie: Option<&str>| {
        let mut req = get(path);
        req.headers_mut()
            .insert(header::ACCEPT_LANGUAGE, "ja".parse().unwrap());
        if let Some(cookie) = cookie {
            req.headers_mut()
                .insert(header::COOKIE, cookie.parse().unwrap());
        }
        req
    };
    let body_of = |res: axum::response::Response| async move {
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    };

    // 通常起動: 従来の 401 とフッター。
    let normal = AppState::new(fx.store.clone(), PORT).0;
    let app = ui::router(normal);
    let (status, body) = body_of(app.oneshot(ja("/", None)).await.unwrap()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("が表示した URL"), "{body}");
    assert!(!body.contains("タスクトレイ"), "{body}");
    let page = fx.get("/").await;
    assert!(page.body.contains("60 分操作が無いと終了します"));
    assert!(page.body.contains("action=\"/shutdown\""));
    assert!(!page.body.contains("常駐中"));

    // 常駐: トレイのアイコンから開き直す案内と、ログインが切れるというフッター。
    let (resident, key) = AppState::new(fx.store.clone(), PORT);
    resident.set_resident();
    let app = ui::router(resident);
    let (status, body) = body_of(app.clone().oneshot(ja("/", None)).await.unwrap()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("タスクトレイ（メニューバー）"), "{body}");
    assert!(!body.contains("が表示した URL"), "{body}");
    // 鍵の拒否画面も、常駐では起動し直す案内でなくアイコンから開き直す案内にする（通常起動は従来のまま）。
    let (status, body) = body_of(
        app.clone()
            .oneshot(ja("/auth?key=wrong", None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("タスクトレイ（メニューバー）"), "{body}");
    assert!(!body.contains("起動し直して"), "{body}");
    let normal = AppState::new(fx.store.clone(), PORT).0;
    let (status, body) = body_of(
        ui::router(normal)
            .oneshot(ja("/auth?key=wrong", None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("起動し直して"), "{body}");
    assert!(!body.contains("タスクトレイ"), "{body}");
    let res = app
        .clone()
        .oneshot(ja(&format!("/auth?key={key}"), None))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    let cookie = res.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let (status, body) = body_of(app.oneshot(ja("/", Some(&cookie))).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("（常駐中）"), "{body}");
    assert!(!body.contains("60 分操作が無いと終了します"), "{body}");
    // 常駐ではトレイの「終了」があるので、画面の「終了」ボタン（サーバーを止める）は出さない。
    assert!(!body.contains("action=\"/shutdown\""), "{body}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn posts_require_csrf_and_same_origin() {
    let fx = Fx::new().await;
    let rev = fx.revision();
    let pairs = [
        ("revision", rev.as_str()),
        ("model", "claude-sonnet-5-6"),
        ("effort", "high"),
        ("timeout_secs", "1200"),
        ("permission", "restricted"),
        ("claude_path", ""),
    ];
    // CSRF が違えば 403 で何も書かない。
    let mut bad: Vec<(String, String)> = vec![("csrf".into(), "0".repeat(64))];
    bad.extend(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let r = fx.post_exact("/settings/worker", &bad).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(!fx.store.config_file.exists());
    // CSRF が無くても 403。
    let r = fx.post_exact("/settings/worker", &bad[1..]).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    // Origin も Sec-Fetch-Site も無い POST は 403（正しい CSRF でも）。
    let mut good: Vec<(String, String)> = vec![("csrf".into(), fx.csrf.clone())];
    good.extend(bad[1..].iter().cloned());
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(&good)
        .finish();
    let req = Request::post("/settings/worker")
        .header(header::HOST, HOST)
        .header(header::COOKIE, &fx.cookie)
        .body(Body::from(body.clone()))
        .unwrap();
    assert_eq!(fx.raw(req).await.status, StatusCode::FORBIDDEN);
    assert!(!fx.store.config_file.exists());
    // Sec-Fetch-Site: same-origin なら Origin が無くても通る。
    let req = Request::post("/settings/worker")
        .header(header::HOST, HOST)
        .header(header::COOKIE, &fx.cookie)
        .header("sec-fetch-site", "same-origin")
        .body(Body::from(body))
        .unwrap();
    let r = fx.raw(req).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().worker.timeout_secs, 1200);
}

// ---------------------------------------------------------------------------
// 閲覧は副作用なし・主要画面の表示
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn get_pages_render_without_creating_state_or_config() {
    let fx = Fx::new().await;
    for path in [
        "/",
        "/repos",
        "/watch",
        "/settings/documents",
        "/settings/documents?tab=kinds",
        "/settings/documents?tab=kinds&open=agents",
        "/settings/documents?tab=kinds&open=new",
        "/settings/worker",
        "/settings/app",
        "/history",
        "/settings/history",
        "/doctor",
        "/assets/app.css",
        "/assets/app.js",
        "/assets/icon.png",
    ] {
        let r = fx.get(path).await;
        assert_eq!(r.status, StatusCode::OK, "{path}: {}", r.body);
    }
    // 存在しない画面・種類・履歴は 404。
    assert_eq!(fx.get("/nope").await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        fx.get("/settings/documents/Unknown_Kind").await.status,
        StatusCode::NOT_FOUND
    );
    // 廃止した画面の URL は転送せずに 404（同意・更新案・旧「文書の種類」）。
    for old in [
        "/kinds",
        "/kinds/agents",
        "/kinds/new",
        "/proposals",
        "/proposals/0/abc",
        "/consent",
        "/settings/general",
    ] {
        assert_eq!(fx.get(old).await.status, StatusCode::NOT_FOUND, "{old}");
    }
    // 旧「全般」の保存も無い（項目は文書・リポジトリへ移った）。
    let r = fx
        .post("/settings/general", &[("revision", "x"), ("policy", "all")])
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.body);
    assert_eq!(fx.get("/repos/0").await.status, StatusCode::SEE_OTHER);
    assert_eq!(
        fx.get("/settings/history/..%2Fconfig.toml").await.status,
        StatusCode::NOT_FOUND
    );
    // 閲覧だけでは設定ファイルも状態フォルダー（DB・ロック・履歴）も作られない。
    assert!(!fx.store.config_file.exists());
    assert!(!fx.base.join("state").exists());
    // 診断はスタブの claude で動く（本物の Claude は呼ばない）。
    let r = fx.get("/doctor").await;
    assert!(r.body.contains("claude"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn broken_config_is_shown_but_never_rewritten() {
    let fx = Fx::new().await;
    fs::write(&fx.store.config_file, "schema = [broken\nsecret_line = 1\n").unwrap();
    let before = fs::read(&fx.store.config_file).unwrap();
    let r = fx.get("/").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("壊れて"));
    // TOML のエラーの抜粋（設定ファイルの該当行）を写さない。
    assert!(!r.body.contains("secret_line"));
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/worker",
            &[
                ("revision", rev.as_str()),
                ("model", "opus"),
                ("effort", "high"),
                ("timeout_secs", "1200"),
                ("permission", "restricted"),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(fs::read(&fx.store.config_file).unwrap(), before);
}

// ---------------------------------------------------------------------------
// 版の衝突・二段階確認
// ---------------------------------------------------------------------------

fn worker_pairs<'a>(rev: &'a str, model: &'a str, permission: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("revision", rev),
        ("model", model),
        ("effort", "high"),
        ("timeout_secs", "1200"),
        ("permission", permission),
        ("claude_path", ""),
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_revision_is_rejected_with_409_and_file_untouched() {
    let fx = Fx::new().await;
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/worker",
            &worker_pairs(&rev, "sonnet", "restricted"),
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    // 画面を開いた後に、外部（CLI・手編集）で設定が変わった。
    let opened = fx.revision();
    let mut c = fx.config();
    c.worker.model = "model-external".into();
    config::save_to(&fx.store.config_file, &c).unwrap();
    let external = fs::read(&fx.store.config_file).unwrap();
    let r = fx
        .post(
            "/settings/worker",
            &worker_pairs(&opened, "haiku", "restricted"),
        )
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert!(r.body.contains("読み込み直して"));
    assert_eq!(fs::read(&fx.store.config_file).unwrap(), external);
    // 版が無い・不正な POST は 400。
    let r = fx
        .post(
            "/settings/worker",
            &worker_pairs("nope", "haiku", "restricted"),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dangerous_change_needs_a_one_time_nonce_bound_to_the_content() {
    let fx = Fx::new().await;
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/worker",
            &worker_pairs(&rev, "opus", "restricted"),
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let rev = fx.revision();
    // 1 回目: bypass 化は確認画面を返し、書き込まない。
    let first = fx
        .post("/settings/worker", &worker_pairs(&rev, "opus", "bypass"))
        .await;
    assert_eq!(first.status, StatusCode::OK);
    assert!(first.body.contains("bypass"));
    assert_eq!(fx.revision(), rev);
    let fields = hidden_fields(&first.body);
    assert!(fields.iter().any(|(k, _)| k == "confirm"));
    // 内容を改変した 2 回目は拒否（nonce は使い捨てなので消費される）。
    let mut tampered = fields.clone();
    set_hidden(&mut tampered, "model", "haiku");
    let r = fx.post_exact("/settings/worker", &tampered).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(fx.revision(), rev);
    // 同じ nonce の使い回しも拒否。
    let r = fx.post_exact("/settings/worker", &fields).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(fx.config().worker.permission, Permission::Restricted);
    // 偽の nonce も拒否。
    let mut forged = fields.clone();
    set_hidden(&mut forged, "confirm", &"a".repeat(64));
    assert_eq!(
        fx.post_exact("/settings/worker", &forged).await.status,
        StatusCode::CONFLICT
    );
    // 正しい手順（確認画面 → 同内容で送信）なら書き込む。
    let r = fx
        .post_confirmed("/settings/worker", &worker_pairs(&rev, "opus", "bypass"))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let c = fx.config();
    assert_eq!(c.worker.permission, Permission::Bypass);
    // 危険でない変更（モデル名だけ）は確認なしで通る。
    let rev = fx.revision();
    let r = fx
        .post("/settings/worker", &worker_pairs(&rev, "haiku", "bypass"))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(fx.config().worker.model, "haiku");
}

#[test]
fn dangers_cover_the_listed_changes() {
    let mut before = Config::default();
    before.watch.folders.push("D:/w1".into());
    before.watch.exclude.push("D:/w1/skip".into());
    assert!(ui::dangers(&before, &before).is_empty());
    let check = |f: &dyn Fn(&mut Config), needle: &str| {
        let mut after = before.clone();
        f(&mut after);
        let list = ui::dangers(&before, &after);
        assert!(
            list.iter().any(|d| d.contains(needle)),
            "{needle}: {list:?}"
        );
        // 範囲が広がる変更は、ops が記録を要する変更と一致する。
        assert!(
            scriptura::ops::watch_expands(&before.watch, &after.watch)
                || needle == "bypass"
                || needle == "docs/ARCH.md"
        );
    };
    check(&|c| c.worker.permission = Permission::Bypass, "bypass");
    check(
        &|c| {
            c.kinds.insert(
                "arch".into(),
                config::KindSettings {
                    guidance: Some("g".into()),
                    paths: vec!["docs/ARCH.md".into()],
                    ..Default::default()
                },
            );
        },
        "docs/ARCH.md",
    );
    // 範囲が広がる 3 つの変更（フォルダーの追加・除外の解除・ブランチの追加）は確認を挟む。
    check(&|c| c.watch.folders.push("D:/w2".into()), "D:/w2");
    check(&|c| c.watch.exclude.clear(), "D:/w1/skip");
    check(&|c| c.watch.branches = vec!["release".into()], "release");
    // 書き方の違いだけなら同じフォルダーなので、確認は要らない。Windows は区切り・大文字小文字・末尾の区切りを同一視し、
    // それ以外の OS は大文字小文字と `\` を区別するため、末尾の区切りだけが違う書き方を使う。
    let spelled = if cfg!(windows) { "d:\\w1\\" } else { "D:/w1/" };
    let mut same = before.clone();
    same.watch.folders = vec![spelled.into()];
    assert!(ui::dangers(&before, &same).is_empty());
    assert!(!scriptura::ops::watch_expands(&before.watch, &same.watch));
    // Windows 以外では大文字小文字が違えば別フォルダーなので、確認を挟む。
    #[cfg(not(windows))]
    {
        let mut other = before.clone();
        other.watch.folders = vec!["d:/w1".into()];
        assert!(!ui::dangers(&before, &other).is_empty());
    }
    // 範囲が狭まる変更（フォルダーを外す・除外を足す・ブランチを減らす）は危険ではない。
    let mut wide = before.clone();
    wide.watch.branches = vec!["main".into(), "master".into(), "release".into()];
    let mut narrow = before.clone();
    narrow.watch.folders.clear();
    narrow.watch.exclude.push("D:/w1/more".into());
    assert!(ui::dangers(&before, &narrow).is_empty());
    assert!(!scriptura::ops::watch_expands(&before.watch, &narrow.watch));
    assert!(ui::dangers(&wide, &before).is_empty());
    // bypass から restricted へ戻す変更は危険ではない。
    let mut a = before.clone();
    a.worker.permission = Permission::Bypass;
    let mut b = a.clone();
    b.worker.permission = Permission::Restricted;
    assert!(ui::dangers(&a, &b).is_empty());
}

// ---------------------------------------------------------------------------
// 監視の範囲: フォルダー・除外・ブランチ・run-now
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn widening_the_watch_range_always_confirms_and_saves_schema_4() {
    let fx = Fx::new().await;
    let folder = fx.base.to_string_lossy().into_owned();
    // 1 つも無いうちの一覧は案内を出し、登録の欄（有効化・取り込み方針）は無い。
    let page = fx.get("/watch").await;
    for gone in ["action=\"/repos/enable\"", "action=\"/repos/enrollment\""] {
        assert!(!page.body.contains(gone), "{gone}");
    }
    for part in [
        "watch-folders",
        "watch-exclude",
        "watch-branches",
        "watch-sites",
    ] {
        assert!(page.body.contains(&format!("id=\"{part}\"")), "{part}");
    }
    assert!(fx.get("/repos").await.body.contains("id=\"known-repos\""));
    // 書き方の違う同じフォルダー（".." を含む）でも、広がる操作は確認画面を挟み、確認前は書かない。
    let rev = fx.revision();
    let spelled = format!("{}/repo/..", folder.replace('\\', "/"));
    let first = fx
        .post(
            "/repos/watch/add",
            &[("revision", rev.as_str()), ("path", spelled.as_str())],
        )
        .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert!(first.body.contains("確認してください"), "{}", first.body);
    assert!(first.body.contains("監視フォルダーに"), "{}", first.body);
    assert!(!fx.store.config_file.exists());
    let r = fx
        .post_exact("/repos/watch/add", &hidden_fields(&first.body))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(r.location(), "/watch?msg=saved");
    let c = fx.config();
    assert_eq!(c.schema, 4);
    assert_eq!(c.watch.folders.len(), 1);
    assert!(!c.watch.folders[0].contains(".."), "{:?}", c.watch.folders);
    // 同じフォルダーをもう一度足しても変わらず、確認も要らない。
    let rev = fx.revision();
    let r = fx
        .post(
            "/repos/watch/add",
            &[("revision", rev.as_str()), ("path", folder.as_str())],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(r.location(), "/watch?msg=unchanged");
    // 絶対パスでない・空の入力は 400（書かない）。
    for bad in ["relative/dir", "  "] {
        let rev = fx.revision();
        let r = fx
            .post(
                "/repos/watch/add",
                &[("revision", rev.as_str()), ("path", bad)],
            )
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}: {}", r.body);
    }
    // 画面には追加したフォルダーが出る。
    assert!(
        fx.get("/watch")
            .await
            .body
            .contains("action=\"/repos/watch/remove\"")
    );
    // 変更履歴は ops 経由の保存なので、初回作成では退避なし。
    assert!(
        fx.get("/settings/history")
            .await
            .body
            .contains("変更履歴はまだありません")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exclusions_and_branches_confirm_only_when_they_widen_the_range() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    let skip = fx.repo.to_string_lossy().into_owned();
    // 除外を足すのは範囲が狭まるので確認なし。
    let rev = fx.revision();
    let r = fx
        .post(
            "/repos/exclude/add",
            &[("revision", rev.as_str()), ("path", skip.as_str())],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().watch.exclude.len(), 1);
    // 除外の中のリポジトリも一覧と詳細に残り、「除外中」と再開の入口が出る。
    let list = fx.get("/repos").await.body;
    assert!(list.contains("除外中"), "{list}");
    let detail = fx.get(&view_path(&root)).await;
    assert_eq!(detail.status, StatusCode::OK, "{}", detail.body);
    assert!(detail.body.contains("action=\"/repos/exclude/remove\""));
    // 除外を外す（再開）は範囲が広がるので確認を挟む。詳細から押したら詳細へ戻る。
    let rev = fx.revision();
    let r = fx
        .post_confirmed(
            "/repos/exclude/remove",
            &[
                ("revision", rev.as_str()),
                ("path", skip.as_str()),
                ("from", "view"),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert!(
        r.location().starts_with("/repos/view?root="),
        "{}",
        r.location()
    );
    assert!(fx.config().watch.exclude.is_empty());
    // ブランチ: 既定（main・master）への追加は確認、減らすのは確認なし、空は既定へ戻す。
    let rev = fx.revision();
    let r = fx
        .post_confirmed(
            "/repos/branches",
            &[("revision", rev.as_str()), ("branches", "main, release")],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().watch.branches, vec!["main", "release"]);
    let rev = fx.revision();
    let r = fx
        .post(
            "/repos/branches",
            &[("revision", rev.as_str()), ("branches", "main")],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().watch.branches, vec!["main"]);
    let rev = fx.revision();
    // main だけの状態から既定（main・master）へ戻すと master が増えるので、確認を挟む。
    let r = fx
        .post_confirmed(
            "/repos/branches",
            &[("revision", rev.as_str()), ("branches", "")],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert!(fx.config().watch.branches.is_empty());
    // フォルダーを外すのは確認なし。
    let folder = fx.config().watch.folders[0].clone();
    let rev = fx.revision();
    let r = fx
        .post(
            "/repos/watch/remove",
            &[("revision", rev.as_str()), ("path", folder.as_str())],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert!(fx.config().watch.folders.is_empty());
    // 範囲の外になった既知のリポジトリは詳細も 404（一覧にも出ない）。
    assert_eq!(
        fx.get(&view_path(&root)).await.status,
        StatusCode::NOT_FOUND
    );
    // 変更のたびに直前の版が履歴へ退避されている。
    let history = scriptura::ops::history(&fx.store).unwrap();
    assert!(history.len() >= 5, "{}", history.len());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_is_refused_and_not_offered_when_a_parent_folder_is_excluded() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    // enable は base を監視する。さらに上のフォルダーを監視し、base を対象外にする（リポジトリは親の除外の配下）。
    let outer = fx.base.parent().unwrap().to_string_lossy().into_owned();
    let rev = fx.revision();
    let r = fx
        .post_confirmed(
            "/repos/watch/add",
            &[("revision", rev.as_str()), ("path", outer.as_str())],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let parent = fx.base.to_string_lossy().into_owned();
    let rev = fx.revision();
    let r = fx
        .post(
            "/repos/exclude/add",
            &[("revision", rev.as_str()), ("path", parent.as_str())],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    // 詳細は、再開の代わりに親の除外が理由であることを示す。
    let detail = fx.get(&view_path(&root)).await;
    assert_eq!(detail.status, StatusCode::OK, "{}", detail.body);
    assert!(
        detail.body.contains("親フォルダーが除外されている"),
        "{}",
        detail.body
    );
    assert!(!detail.body.contains("action=\"/repos/exclude/remove\""));
    // 古い画面などから再開を送っても、何も変えずに断る。
    let before = fx.config();
    let rev = fx.revision();
    let repo_path = fx.repo.to_string_lossy().into_owned();
    let r = fx
        .post(
            "/repos/exclude/remove",
            &[
                ("revision", rev.as_str()),
                ("path", repo_path.as_str()),
                ("from", "view"),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert!(r.body.contains("watch exclude remove"), "{}", r.body);
    assert_eq!(fx.config(), before);
    // 一覧画面の除外の解除（`from` なし）は再開ではないので、親の除外があっても、その項目だけを外す。
    let rev = fx.revision();
    let r = fx
        .post(
            "/repos/exclude/add",
            &[("revision", rev.as_str()), ("path", repo_path.as_str())],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().watch.exclude.len(), 2);
    let rev = fx.revision();
    let r = fx
        .post_confirmed(
            "/repos/exclude/remove",
            &[("revision", rev.as_str()), ("path", repo_path.as_str())],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(
        fx.config().watch.exclude,
        before.watch.exclude,
        "子の項目だけが外れ、親の除外は残る"
    );
}

/// クエリの値として符号化する。
fn enc(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// 既知のリポジトリの詳細画面の URL。
fn view_path(root: &str) -> String {
    format!(
        "/repos/view?{}",
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair("root", root)
            .finish()
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removed_registration_urls_are_stale_and_unknown_roots_are_404() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    // 旧い登録・取り込み方針・停止・対象文書・解除の POST は 400 で、設定を変えない。
    let rev = fx.revision();
    for old in [
        "/repos/enable",
        "/repos/enrollment",
        "/repos/pause",
        "/repos/resume",
        "/repos/documents",
        "/repos/disable",
    ] {
        let r = fx
            .post(old, &[("revision", rev.as_str()), ("root", root.as_str())])
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{old}: {}", r.body);
        assert!(r.body.contains("読み込み直"), "{old}: {}", r.body);
    }
    assert_eq!(fx.revision(), rev);
    // 旧い /repos/{n} は一覧へ転送する。
    let r = fx.get("/repos/0").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/repos");
    // 詳細は、既知で範囲の中のルートだけ。
    assert_eq!(fx.get(&view_path(&root)).await.status, StatusCode::OK);
    for unknown in ["D:/not/known", "", ".."] {
        let r = fx.get(&view_path(unknown)).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{unknown}");
    }
    assert_eq!(fx.get("/repos/view").await.status, StatusCode::NOT_FOUND);
}

/// 失敗した段階は、画面が途中の状態を一度も取りに来なくても正しく出す。
#[tokio::test]
async fn a_failed_job_shows_the_stage_it_stopped_at_without_polling() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    unsafe { env::set_var("HOOK_STUB_EXIT", "1") };
    let rev = fx.revision();
    let confirm = fx
        .post("/repos/run-now", &[("revision", &rev), ("root", &root)])
        .await;
    let started = fx
        .post_exact("/repos/run-now", &hidden_fields(&confirm.body))
        .await;
    assert_eq!(started.status, StatusCode::SEE_OTHER, "{}", started.body);
    // 保守の履歴ができ、実行中の記録が消えるまで、実行状況の画面は開かない。
    let mut over = false;
    for _ in 0..300 {
        over = !scriptura::runlog::load(Some(&root), None, 1)
            .rows
            .is_empty()
            && scriptura::activity::list().is_empty();
        if over {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(over, "保守が終わらない");
    let mut body = String::new();
    for _ in 0..100 {
        body = fx.get(&format!("{}/status", started.location())).await.body;
        if body.contains(r#"data-running="false""#) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let states: Vec<&str> = body
        .split(r#"<li class="job-step "#)
        .skip(1)
        .map(|step| step.split(['"', ' ']).next().unwrap())
        .collect();
    assert_eq!(
        states,
        ["done", "failed", "pending", "pending", "pending"],
        "{body}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_now_always_confirms_and_runs_as_a_background_job() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    // run-now は commit と push をするので、常に確認画面を挟み、確認前はジョブを作らない。
    let rev = fx.revision();
    let first = fx
        .post("/repos/run-now", &[("revision", &rev), ("root", &root)])
        .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert!(first.body.contains("保守をいま実行"), "{}", first.body);
    assert_eq!(fx.get("/jobs/1").await.status, StatusCode::NOT_FOUND);
    // 確認後はバックグラウンドのジョブになる（スタブの claude。本物の worker は起動しない）。
    let r = fx
        .post_exact("/repos/run-now", &hidden_fields(&first.body))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let job = r.location();
    assert!(job.starts_with("/jobs/"), "{job}");
    let mut body = String::new();
    for _ in 0..300 {
        let page = fx.get(&job).await;
        assert_eq!(page.status, StatusCode::OK);
        body = page.body;
        if !body.contains("実行中です") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!body.contains("実行中です"), "{body}");
    // 実行状況の画面は、上の帯の「保守履歴」を強調する（強調は 1 つだけ）。
    assert!(
        body.contains(r#"href="/history" aria-current="page""#),
        "{body}"
    );
    assert_nav(&job, &body, Some("/history"));
    // 実行状況は、全体の再読み込み（meta refresh）ではなく断片の差し替えで更新する。完了後は段階を描く。
    assert!(
        body.contains("data-job=") && !body.contains(r#"http-equiv="refresh""#),
        "{body}"
    );
    let status = fx.get(&format!("{job}/status")).await;
    assert_eq!(status.status, StatusCode::OK, "{}", status.body);
    assert!(
        status.body.contains(r#"data-running="false""#)
            && status.body.matches(r#"<li class="job-step "#).count() == 5,
        "{}",
        status.body
    );
    // 成功でも commit・push に届かなかった段階は「なし」になる。強調（pushed）は全段階が済みのときだけ。
    let done = status.body.matches(r#"<li class="job-step done"#).count();
    let none = status.body.matches(r#"<li class="job-step none"#).count();
    assert_eq!(done + none, 5, "{}", status.body);
    assert!(
        !status.body.contains(" pushed") || none == 0,
        "{}",
        status.body
    );
    assert_eq!(
        fx.get("/jobs/9999/status").await.status,
        StatusCode::NOT_FOUND
    );
    // 更新案へのリンクは無い。
    assert!(!body.contains("/proposals"), "{body}");
    // 見出しは利用者向けの言葉（内部の呼び名 run-now を出さない）。
    assert!(
        !body.contains("run-now #") && body.contains("今すぐ保守"),
        "{body}"
    );
}

// ---------------------------------------------------------------------------
// 文書の種類・テンプレート
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kind_form_shows_builtin_defaults_as_placeholders_without_saving_them() {
    let fx = Fx::new().await;
    // 設定ファイルが無いときの表は、新しく書く設定（AGENTS・DESIGN は 3000 文字）を見せる。
    // CHANGELOG の行には上限の欄が無い。
    let table = fx.get(KINDS_TAB).await;
    assert_eq!(table.status, StatusCode::OK);
    let agents = kind_row(&table.body, "agents");
    assert!(
        agents.contains(r#"name="k.agents.max_chars" inputmode="numeric" value="3000""#),
        "{agents}"
    );
    assert!(
        agents.contains(
            r#"name="k.agents.max_bytes" inputmode="numeric" value="" placeholder="上限なし""#
        ),
        "{agents}"
    );
    let design = kind_row(&table.body, "design");
    assert!(
        design.contains(r#"name="k.design.max_chars" inputmode="numeric" value="3000""#),
        "{design}"
    );
    let readme = kind_row(&table.body, "readme");
    assert!(
        readme.contains(
            r#"name="k.readme.max_chars" inputmode="numeric" value="" placeholder="上限なし""#
        ),
        "{readme}"
    );
    let log = kind_row(&table.body, "changelog");
    assert!(!log.contains(r#"name="k.changelog.max_chars""#), "{log}");
    let common = fx.get("/settings/documents").await;
    assert!(
        !common.body.contains(r#"name="max_bytes""#),
        "{}",
        common.body
    );
    assert!(design.contains(r#"placeholder="0（既定）""#));
    assert!(design.contains(r#"placeholder="例: architecture.md""#));
    // 選択欄は「既定（…）」ではなく、実際に効く値を選択済みで出す。
    assert_eq!(
        option_values(design, "k.design.create_if_missing"),
        vec![("true".to_string(), true), ("false".to_string(), false)]
    );
    assert_eq!(
        option_values(design, "k.design.timing_when"),
        vec![
            ("push".to_string(), true),
            ("release".to_string(), false),
            ("manual".to_string(), false)
        ]
    );
    assert!(!design.contains(r#"value="default""#));
    let changelog = kind_row(&table.body, "changelog");
    for (name, selected) in [
        ("cl_format", "existing"),
        ("cl_on_release", "promote"),
        ("cl_backfill", "tags"),
    ] {
        let chosen: Vec<_> = option_values(changelog, &format!("k.changelog.{name}"))
            .into_iter()
            .filter(|(_, on)| *on)
            .collect();
        assert_eq!(chosen, vec![(selected.to_string(), true)], "{name}");
    }
    // 空欄の数値・タグには、実際の既定値を placeholder で出す。
    for needle in [
        r#"name="k.changelog.cl_release_tag" value="" placeholder="v*（既定）""#,
        r#"name="k.changelog.cl_backfill_max_releases" inputmode="numeric" value="" placeholder="20（既定）""#,
        r#"name="k.changelog.cl_backfill_max_commits" inputmode="numeric" value="" placeholder="300（既定）""#,
    ] {
        assert!(changelog.contains(needle), "{needle}");
    }
    // 既定と同じ値は未設定として保存する: 既定のまま保存しても設定には何も書かれない。
    let r = save_kind_fields(&fx, &[("k.agents.max_chars", "")]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    // 上限の欄を空にした AGENTS は定義ごと消える（上限なし）。DESIGN の 3000 は初期の設定として残る。
    let only_design = |fx: &Fx| {
        let kinds = fx.config().kinds;
        assert_eq!(kinds.keys().collect::<Vec<_>>(), ["design"]);
        assert_eq!(kinds["design"].max_chars, Some(3000));
    };
    only_design(&fx);
    // 表を開き直してそのまま保存しても、既定と同じ値は設定として残らない。
    let table = fx.get(KINDS_TAB).await;
    let r = fx.submit(&table.body, KINDS_ACTION).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    only_design(&fx);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_are_edited_and_user_text_is_escaped() {
    let fx = Fx::new().await;
    // 組み込みの種類に追加指示と上限（利用者の文面に <script> を入れても文字として表示される）。
    let r = save_kind_fields(
        &fx,
        &[
            ("k.agents.instructions", "<script>alert(1)</script>"),
            ("k.agents.required_headings", "## 概要\r\n## 構成"),
        ],
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let k = fx.config().kinds["agents"].clone();
    assert_eq!(k.required_headings, vec!["## 概要", "## 構成"]);
    // 変更済みの種類だけ、一覧の名前の横にタグが付く。
    let list = fx.get(KINDS_TAB).await.body;
    // 初期の設定の DESIGN（3000 文字）にも付く。
    assert_eq!(list.matches("変更あり").count(), 2, "{list}");
    assert!(!list.contains("<script>alert"));
    // askama の自動エスケープ（数値参照）を通っている。
    assert!(list.contains("&#60;script&#62;alert(1)&#60;/script&#62;"));
    // 全項目を空にすると定義ごと消える（上限の空欄は上限なし）。DESIGN の 3000 は残る。
    let r = save_kind_fields(
        &fx,
        &[
            ("k.agents.max_chars", ""),
            ("k.agents.instructions", ""),
            ("k.agents.required_headings", ""),
        ],
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert!(!fx.config().kinds.contains_key("agents"));
    assert_eq!(fx.config().kinds["design"].max_chars, Some(3000));
}

/// 追加の行（`k.new.*`）の欄を埋めた、種類の表の送信内容。
async fn new_kind_pairs(fx: &Fx, fields: &[(&str, &str)]) -> Vec<(String, String)> {
    let page = fx.get(KINDS_TAB).await;
    let mut pairs = form_pairs(&page.body, KINDS_ACTION);
    for (name, value) in fields {
        set_pair(&mut pairs, name, value);
    }
    pairs
}

/// 一覧の末尾の行から、カスタム種類を追加できる（対象のパスの追加なので二段階確認）。
/// 旧: `kinds_are_edited_and_user_text_is_escaped` の追加・拒否の部分。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_adds_a_custom_kind_from_the_new_row() {
    let fx = Fx::new().await;
    let pairs = new_kind_pairs(
        &fx,
        &[
            ("k.new.id", "architecture"),
            ("k.new.guidance", "構成を書く"),
            ("k.new.paths", "docs/ARCHITECTURE.md"),
            ("k.new.template_file", "architecture.md"),
        ],
    )
    .await;
    let first = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert!(first.body.contains("docs/ARCHITECTURE.md"));
    assert!(!fx.store.config_file.exists());
    let r = fx
        .post_exact(KINDS_ACTION, &hidden_fields(&first.body))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(
        r.location(),
        "/settings/documents?tab=kinds&msg=created&open=architecture"
    );
    let c = fx.config();
    let k = c.kinds["architecture"].clone();
    assert_eq!(k.paths, vec!["docs/ARCHITECTURE.md"]);
    assert_eq!(k.guidance.as_deref(), Some("構成を書く"));
    assert_eq!(k.template.as_deref(), Some("templates/architecture.md"));
    // 初期値の 3000 文字は、新しい種類の設定として書かれる。
    assert_eq!(k.max_chars, Some(3000));
    // 追加した種類は、その行を開いた表に出る（追加の行は残る）。
    let page = fx.get(&r.location()).await;
    assert!(
        page.body
            .contains(r#"<details class="kind-details" id="kind-architecture" open>"#),
        "{}",
        page.body
    );
    assert!(page.body.contains(r#"name="k.new.id""#));
}

/// id が空で自由入力の欄も空なら、追加の行にほかの欄（初期値の上限など）があっても追加しない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_ignores_the_new_row_when_the_id_is_empty() {
    let fx = Fx::new().await;
    let pairs = new_kind_pairs(
        &fx,
        &[
            ("k.new.id", "  "),
            ("k.new.guidance", " "),
            ("k.new.paths", ""),
            ("k.new.max_chars", "abc"),
        ],
    )
    .await;
    let r = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().kinds, Config::initial().kinds);
    // 何も変えずに表を保存しても、追加の行の初期値は設定に書かれない。
    let page = fx.get(KINDS_TAB).await;
    let r = fx.submit(&page.body, KINDS_ACTION).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().kinds, Config::initial().kinds);
}

/// id が空でも自由入力の欄に入力があれば、黙って捨てず 400 で断り、設定はバイト単位で不変。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_rejects_the_new_row_with_input_but_no_id() {
    let fx = Fx::new().await;
    config::save_to(&fx.store.config_file, &kind_rows_config()).unwrap();
    let before = fs::read(&fx.store.config_file).unwrap();
    for field in [
        "guidance",
        "paths",
        "instructions",
        "required_headings",
        "split_dir",
    ] {
        let key = format!("k.new.{field}");
        let pairs = new_kind_pairs(&fx, &[("k.new.id", " "), (key.as_str(), "docs/NEW.md")]).await;
        let r = fx.post_exact(KINDS_ACTION, &pairs).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{field}: {}", r.body);
        assert!(r.body.contains("新しい種類"), "{field}: {}", r.body);
        assert!(
            r.body.contains("id を入力してください"),
            "{field}: {}",
            r.body
        );
        assert_eq!(fs::read(&fx.store.config_file).unwrap(), before, "{field}");
    }
}

/// 追加の行が不正なら 400 で何も保存せず（設定はバイト単位で不変）、新しい行の問題だと分かる。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_rejects_an_invalid_new_row_without_saving_anything() {
    let fx = Fx::new().await;
    config::save_to(&fx.store.config_file, &kind_rows_config()).unwrap();
    let before = fs::read(&fx.store.config_file).unwrap();
    let valid = [("k.new.guidance", "x"), ("k.new.paths", "docs/NEW.md")];
    for (fields, expect) in [
        // 組み込みの名前・予約語・形式の誤り・既存の id。
        (vec![("k.new.id", "readme")], "readme"),
        (vec![("k.new.id", "new")], "new"),
        (vec![("k.new.id", "Bad_Id")], "Bad_Id"),
        (vec![("k.new.id", "architecture")], "architecture"),
        // 値の形式の誤り・パスが無い（設定の検査）。
        (
            vec![("k.new.id", "extra"), ("k.new.max_chars", "0")],
            "1 以上の整数",
        ),
        (
            vec![("k.new.id", "extra"), ("k.new.split_hint_percent", "55")],
            "55",
        ),
        (vec![("k.new.id", "extra"), ("k.new.paths", "")], "extra"),
    ] {
        let mut all: Vec<(&str, &str)> = valid.to_vec();
        all.extend(fields);
        // 既存の行の変更が正しくても、追加の行が不正なら何も保存しない。
        all.push(("k.agents.max_chars", "1000"));
        let pairs = new_kind_pairs(&fx, &all).await;
        let r = fx.post_exact(KINDS_ACTION, &pairs).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{all:?}: {}", r.body);
        assert!(r.body.contains("新しい種類"), "{all:?}: {}", r.body);
        assert!(r.body.contains(expect), "{all:?}: {}", r.body);
        assert_eq!(fs::read(&fx.store.config_file).unwrap(), before, "{all:?}");
    }
}

/// 既存の行の変更と追加は、同じ 1 回の書き込み（版が 1 つ進む）で保存する。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_saves_row_changes_and_the_new_row_in_one_write() {
    let fx = Fx::new().await;
    config::save_to(&fx.store.config_file, &kind_rows_config()).unwrap();
    let pairs = new_kind_pairs(
        &fx,
        &[
            ("k.new.id", "notes"),
            ("k.new.guidance", "メモを書く"),
            ("k.new.paths", "docs/NOTES.md"),
            ("k.readme.max_chars", "2222"),
        ],
    )
    .await;
    let first = fx.post_exact(KINDS_ACTION, &pairs).await;
    let r = fx
        .post_exact(KINDS_ACTION, &hidden_fields(&first.body))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let c = fx.config();
    assert_eq!(c.kinds["readme"].max_chars, Some(2222));
    assert_eq!(c.kinds["notes"].paths, vec!["docs/NOTES.md"]);
    // 履歴には、変更前の 1 つだけが退避される（2 回に分けて書いていない）。
    assert_eq!(scriptura::ops::history(&fx.store).unwrap().len(), 1);
}

/// カスタム種類が上限（20）に達していれば、追加の行を出さない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_hides_the_new_row_at_the_custom_kind_limit() {
    let fx = Fx::new().await;
    let mut c = Config::initial();
    for i in 0..19 {
        c.kinds.insert(
            format!("extra-{i}"),
            config::KindSettings {
                guidance: Some("x".into()),
                paths: vec![format!("docs/EXTRA{i}.md")],
                ..Default::default()
            },
        );
    }
    config::save_to(&fx.store.config_file, &c).unwrap();
    let page = fx.get(KINDS_TAB).await;
    assert!(
        page.body.contains(r#"name="k.new.id""#),
        "19 件ならまだ追加できる"
    );
    c.kinds.insert(
        "extra-19".into(),
        config::KindSettings {
            guidance: Some("x".into()),
            paths: vec!["docs/EXTRA19.md".into()],
            ..Default::default()
        },
    );
    config::save_to(&fx.store.config_file, &c).unwrap();
    let page = fx.get(KINDS_TAB).await;
    assert!(!page.body.contains("k.new."), "{}", page.body);
    assert!(!page.body.contains(r#"name="k.new.row""#));
    // 上限を超える追加の送信は、設定の検査で断る。
    let mut pairs = form_pairs(&page.body, KINDS_ACTION);
    for (name, value) in [
        ("k.new.row", "1"),
        ("k.new.id", "one-more"),
        ("k.new.guidance", "x"),
        ("k.new.paths", "docs/MORE.md"),
        ("k.new.timing_when", "push"),
        ("k.new.detail_field", "1"),
    ] {
        set_pair(&mut pairs, name, value);
    }
    let before = fs::read(&fx.store.config_file).unwrap();
    let r = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert_eq!(fs::read(&fx.store.config_file).unwrap(), before);
}

/// 一覧の詳細設定の中のテンプレート編集（別のフォームで保存する）。検査に通らない内容・名前は拒否。
/// 旧: `kinds_are_edited_and_user_text_is_escaped` のテンプレート保存と、種類ごとの画面のテンプレート編集欄。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn template_is_edited_from_the_kinds_table() {
    let fx = Fx::new().await;
    config::save_to(&fx.store.config_file, &kind_rows_full_config()).unwrap();
    let r = fx
        .post(
            "/templates/save",
            &[
                ("kind", "architecture"),
                ("name", "architecture.md"),
                ("content", "# 構成\r\n\r\n## 概要\r\n"),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(
        r.location(),
        "/settings/documents?tab=kinds&msg=template&open=architecture"
    );
    let saved = fx.base.join("templates").join("architecture.md");
    // CRLF は LF に揃え、本文（末尾の改行を含む）はそのまま保存する。
    assert_eq!(fs::read_to_string(&saved).unwrap(), "# 構成\n\n## 概要\n");
    for (name, content, body_size) in [
        ("architecture.md", "a <<< b", 0),
        ("../evil.md", "x", 0),
        ("architecture.md", "a", 17 * 1024),
    ] {
        let big = "a".repeat(body_size);
        let content = if body_size > 0 { big.as_str() } else { content };
        let r = fx
            .post(
                "/templates/save",
                &[
                    ("kind", "architecture"),
                    ("name", name),
                    ("content", content),
                ],
            )
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{name}");
        assert!(r.body.contains(r#"href="/settings/documents?tab=kinds""#));
    }
    assert!(!fx.base.join("evil.md").exists());
    assert_eq!(fs::read_to_string(&saved).unwrap(), "# 構成\n\n## 概要\n");
    // 詳細設定の中に、テンプレートの内容と保存ボタンが出る。別のフォームに `form=` で結ぶ（入れ子の form にしない）。
    let page = fx
        .get("/settings/documents?tab=kinds&open=architecture")
        .await;
    let row = kind_row(&page.body, "architecture");
    assert!(row.contains("## 概要"), "{row}");
    assert!(row.contains(r#"<h3 id="template-title-architecture">"#));
    assert!(row.contains(r#"aria-labelledby="template-title-architecture""#));
    assert!(row.contains(r#"name="content" form="kind-template_architecture""#));
    assert!(row.contains(r#"type="submit" form="kind-template_architecture""#));
    let form = r#"<form method="post" action="/templates/save" id="kind-template_architecture">"#;
    let at_form = at(&page.body, form);
    let end = at_form + page.body[at_form..].find("</form>").unwrap();
    // 別のフォームの hidden は、旧画面と同じ csrf・kind・name。
    let hidden = hidden_fields(&page.body[at_form..end]);
    assert_eq!(
        hidden,
        vec![
            ("csrf".to_string(), fx.csrf.clone()),
            ("kind".to_string(), "architecture".to_string()),
            ("name".to_string(), "architecture.md".to_string()),
        ]
    );
    // 表のフォームの外にある（入れ子にならない）。
    let list = at(&page.body, r#"action="/settings/document-kinds""#);
    let list_end = list + page.body[list..].find("</form>").unwrap();
    assert!(
        at_form > list_end,
        "テンプレートのフォームが表のフォームの中にある"
    );
    // 表の保存とは別のボタンだと、ボタンの近くで伝える。
    assert!(row.contains("表の未保存の変更は送りません"), "{row}");
    // 保存したテンプレートの中身は、開き直した表にも出る。テンプレートを使わない種類（組み込みの AGENTS）には編集欄が無い。
    assert!(!kind_row(&page.body, "agents").contains("kind-template_agents"));
    assert!(!page.body.contains("kind-template_agents"));
    // ファイルを指さない（none）CHANGELOG にも編集欄は無い。
    assert!(!page.body.contains("kind-template_changelog"));
}

/// カスタム種類は、詳細設定の中のボタンから、表とは別のフォームで削除する（組み込みには出さない）。
/// 旧: `kinds_are_edited_and_user_text_is_escaped` の削除と、種類ごとの画面の削除欄。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn custom_kind_is_deleted_from_the_kinds_table() {
    let fx = Fx::new().await;
    config::save_to(&fx.store.config_file, &kind_rows_config()).unwrap();
    let page = fx.get(KINDS_TAB).await;
    assert!(
        page.body
            .contains(r#"action="/settings/documents/architecture/delete""#)
    );
    for builtin in ["agents", "design", "readme", "changelog", "new"] {
        assert!(
            !page.body.contains(&format!("kind-delete_{builtin}")),
            "{builtin}"
        );
    }
    let row = kind_row(&page.body, "architecture");
    assert!(row.contains(r#"class="destructive" type="submit" form="kind-delete_architecture""#));
    assert!(row.contains("表の未保存の変更は送りません"), "{row}");
    let form = at(&page.body, r#"id="kind-delete_architecture""#);
    let form = &page.body[form..form + page.body[form..].find("</form>").unwrap()];
    let hidden = hidden_fields(form);
    assert_eq!(hidden.len(), 2, "{hidden:?}");
    assert_eq!(hidden[0], ("csrf".to_string(), fx.csrf.clone()));
    assert_eq!(hidden[1], ("revision".to_string(), fx.revision()));
    let r = fx
        .post_exact("/settings/documents/architecture/delete", &hidden)
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(r.location(), "/settings/documents?tab=kinds&msg=deleted");
    assert!(!fx.config().kinds.contains_key("architecture"));
    // 組み込みは削除できない。
    let rev = fx.revision();
    let r = fx
        .post("/settings/documents/agents/delete", &[("revision", &rev)])
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert!(r.body.contains(r#"href="/settings/documents?tab=kinds""#));
}

/// `?open=<id>` はその行の詳細設定を開いて描く。表にない値は無視し、`new` は追加の行。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_query_opens_only_the_named_row() {
    let fx = Fx::new().await;
    config::save_to(&fx.store.config_file, &kind_rows_config()).unwrap();
    let opened = |body: &str| body.matches(r#" open><summary>"#).count();
    let page = fx.get(KINDS_TAB).await;
    assert_eq!(opened(&page.body), 0);
    for id in ["agents", "architecture", "new"] {
        let page = fx.get(&format!("{KINDS_TAB}&open={id}")).await;
        assert_eq!(page.status, StatusCode::OK);
        assert_eq!(opened(&page.body), 1, "{id}");
        assert!(
            page.body.contains(&format!(
                r#"<details class="kind-details" id="kind-{id}" open>"#
            )),
            "{id}"
        );
    }
    // 無効な値・表にない値は無視する（400 にも 404 にもしない）。
    for query in ["nope", "../x", "AGENTS", ""] {
        let page = fx.get(&format!("{KINDS_TAB}&open={query}")).await;
        assert_eq!(opened(&page.body), 0, "{query}");
    }
}

/// 旧「種類ごとの画面」の GET は種類の表へ 303 で転送し、POST は 400 で断る（何も保存しない）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_kind_screens_redirect_and_old_posts_are_refused() {
    let fx = Fx::new().await;
    for (old, to) in [
        (
            "/settings/documents/agents",
            "/settings/documents?tab=kinds&open=agents",
        ),
        (
            "/settings/documents/changelog",
            "/settings/documents?tab=kinds&open=changelog",
        ),
        (
            "/settings/documents/architecture",
            "/settings/documents?tab=kinds&open=architecture",
        ),
        (
            "/settings/documents/new",
            "/settings/documents?tab=kinds&open=new",
        ),
    ] {
        let r = fx.get(old).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{old}");
        assert_eq!(r.location(), to, "{old}");
    }
    // 形式が正しくない id は 404（種類のタブへの戻りつき）。
    let r = fx.get("/settings/documents/Bad_Kind").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(r.body.contains(r#"href="/settings/documents?tab=kinds""#));
    // 旧画面からの送信は、何も保存せずに 400。戻り先は種類のタブ。
    let before = fx.revision();
    for old in [
        "/settings/documents/agents",
        "/settings/documents/architecture",
        "/settings/documents/new",
    ] {
        let rev = fx.revision();
        let r = fx
            .post(
                old,
                &[
                    ("revision", rev.as_str()),
                    ("id", "x"),
                    ("instructions", "保存されない"),
                ],
            )
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{old}: {}", r.body);
        assert!(r.body.contains("画面が古い"), "{old}: {}", r.body);
        assert!(r.body.contains(r#"href="/settings/documents?tab=kinds""#));
    }
    assert_eq!(fx.revision(), before);
    assert!(!fx.store.config_file.exists());
}

// ---------------------------------------------------------------------------
// 全般設定・文書タブ・履歴の復元
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_range_lives_on_watch_and_is_saved_apart_from_documents() {
    let fx = Fx::new().await;
    // 監視の範囲は「監視の範囲」画面にあり、リポジトリ・文書の画面には無い。
    let page = fx.get("/watch").await;
    for form in ["watch/add", "exclude/add", "branches", "site/add"] {
        assert!(
            page.body.contains(&format!("action=\"/repos/{form}\"")),
            "{form}"
        );
    }
    let repos = fx.get("/repos").await;
    for form in ["watch/add", "exclude/add", "branches", "site/add"] {
        assert!(
            !repos.body.contains(&format!("action=\"/repos/{form}\"")),
            "{form}"
        );
    }
    let docs = fx.get("/settings/documents").await;
    for gone in ["name=\"policy\"", "name=\"owners\"", "name=\"folders\""] {
        assert!(!docs.body.contains(gone), "{gone}");
    }
    // 共通の指示は文書の画面から先に保存する。
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/documents",
            &[
                ("revision", rev.as_str()),
                ("documents", "AGENTS.md"),
                ("instructions", "日本語で書く"),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    // 範囲の保存は、文書の共通設定を消さない。
    let folder = fx.base.to_string_lossy().into_owned();
    let rev = fx.revision();
    let r = fx
        .post_confirmed(
            "/repos/watch/add",
            &[("revision", rev.as_str()), ("path", folder.as_str())],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let c = fx.config();
    assert_eq!(c.watch.folders.len(), 1);
    assert_eq!(c.defaults.instructions, "日本語で書く");
    assert_eq!(c.defaults.documents, vec![config::Document::Agents]);
    // 逆に、文書の共通設定の保存は範囲を消さない。
    let docs = fx.get("/settings/documents").await;
    let r = fx.submit(&docs.body, "/settings/documents").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().watch.folders.len(), 1);
    // 警告は、自動で commit・push することを伝える（概要に出る）。
    let overview = fx.get("/").await;
    assert!(
        overview.body.contains("自動で commit・push"),
        "{}",
        overview.body
    );
}

/// 受入条件: 各フォームを開いて、表示された値のまま保存しても何も変わらない（設定ファイルはバイト単位で同じ）。
/// 既定と違う値が明示されているときも、その値は保たれる。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saving_every_form_unchanged_keeps_config_bytes() {
    let fx = Fx::new().await;
    let mut c = Config::default();
    c.defaults.documents = vec![config::Document::Agents, config::Document::Changelog];
    c.defaults.exclude = vec!["secret/**".into(), "*.pem".into()];
    c.defaults.instructions = "日本語で書く".into();
    c.defaults.language = Some("en".into());
    c.watch.folders = vec![fx.base.to_string_lossy().into_owned()];
    c.watch.exclude = vec![fx.base.join("skip").to_string_lossy().into_owned()];
    c.watch.branches = vec!["main".into(), "release".into()];
    c.kinds.insert(
        "agents".into(),
        config::KindSettings {
            create_if_missing: Some(false),
            instructions: Some("短く".into()),
            // 画面に欄が無い値も、保存で失わない。
            max_chars: Some(2500),
            max_bytes: Some(9000),
            language: Some("ja".into()),
            timing: Some(config::Timing {
                when: Some(config::When::Release),
                min_interval_hours: Some(12),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    c.kinds.insert(
        "changelog".into(),
        config::KindSettings {
            template: Some("none".into()),
            changelog: Some(config::ChangelogSettings {
                format: Some(config::ChangelogFormat::KeepAChangelog),
                release_tag: Some("rel-*".into()),
                on_release: Some(config::OnRelease::Ignore),
                backfill: Some(config::Backfill::Off),
                backfill_max_releases: Some(5),
                backfill_max_commits: Some(100),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    c.kinds.insert(
        "architecture".into(),
        config::KindSettings {
            guidance: Some("構成を書く".into()),
            paths: vec!["docs/ARCHITECTURE.md".into()],
            create_if_missing: Some(true),
            timing: Some(config::Timing {
                paths: vec!["src/**".into()],
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    config::save_to(&fx.store.config_file, &c).unwrap();
    let before = fs::read(&fx.store.config_file).unwrap();
    for (screen, action) in [
        ("/settings/documents?tab=common", "/settings/documents"),
        (KINDS_TAB, KINDS_ACTION),
        ("/watch", "/repos/branches"),
    ] {
        let page = fx.get(screen).await;
        assert_eq!(page.status, StatusCode::OK, "{screen}");
        let r = fx.submit(&page.body, action).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{action}: {}", r.body);
        assert_eq!(
            r.location(),
            format!(
                "{screen}{}msg=unchanged",
                if screen.contains('?') { '&' } else { '?' }
            ),
            "{action}"
        );
        assert_eq!(fs::read(&fx.store.config_file).unwrap(), before, "{action}");
    }
}

const KINDS_ACTION: &str = "/settings/document-kinds";
/// 設定 › 文書の「文書の種類」タブ（種類の表はこのタブにだけある）。
const KINDS_TAB: &str = "/settings/documents?tab=kinds";

/// フォームの組の値を置き換える（無ければ足す）。
fn set_pair(pairs: &mut Vec<(String, String)>, name: &str, value: &str) {
    pairs.retain(|(k, _)| k != name);
    pairs.push((name.to_string(), value.to_string()));
}

/// 種類の表を開き、表示された値のまま、指定した欄（`k.<id>.<欄>`）だけを変えて保存する。
async fn save_kind_fields(fx: &Fx, fields: &[(&str, &str)]) -> Resp {
    let page = fx.get(KINDS_TAB).await;
    let mut pairs = form_pairs(&page.body, KINDS_ACTION);
    for (name, value) in fields {
        set_pair(&mut pairs, name, value);
    }
    fx.post_exact(KINDS_ACTION, &pairs).await
}

/// 種類の表のうち 1 種類ぶん（本体の行から、その詳細設定の終わりまで）。
fn kind_row<'a>(body: &'a str, id: &str) -> &'a str {
    let start = at(body, &format!(r#"name="k.{id}.row""#));
    let end = start + body[start..].find("</details>").expect("</details>");
    &body[start..end]
}

fn kind_rows_config() -> Config {
    let mut c = Config::initial();
    c.kinds.insert(
        "agents".into(),
        config::KindSettings {
            instructions: Some("短く".into()),
            language: Some("ja".into()),
            required_headings: vec!["## 概要".into()],
            max_chars: Some(2500),
            timing: Some(config::Timing {
                paths: vec!["src/**".into()],
                min_interval_hours: Some(12),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    c.kinds.insert(
        "changelog".into(),
        config::KindSettings {
            template: Some("none".into()),
            changelog: Some(config::ChangelogSettings {
                format: Some(config::ChangelogFormat::KeepAChangelog),
                release_tag: Some("rel-*".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    c.kinds.insert(
        "architecture".into(),
        config::KindSettings {
            guidance: Some("構成を書く".into()),
            paths: vec!["docs/ARCHITECTURE.md".into()],
            create_if_missing: Some(true),
            ..Default::default()
        },
    );
    c
}

/// 種類の一覧から上限・タイミング・分割を変えて保存でき、一覧にない項目は保たれる。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_saves_limits_timing_and_splitting_and_keeps_the_rest() {
    let fx = Fx::new().await;
    let before = kind_rows_config();
    config::save_to(&fx.store.config_file, &before).unwrap();
    let page = fx.get(KINDS_TAB).await;
    // CHANGELOG の行には上限・分割の欄を出さない。
    assert!(!page.body.contains("k.changelog.max_chars"));
    assert!(!page.body.contains("k.changelog.split_hint"));
    assert!(page.body.contains("k.changelog.timing_when"));
    let mut pairs = form_pairs(&page.body, KINDS_ACTION);
    set_pair(&mut pairs, "k.agents.max_chars", "");
    set_pair(&mut pairs, "k.agents.max_bytes", "9000");
    set_pair(&mut pairs, "k.agents.timing_when", "release");
    pairs.retain(|(k, _)| k != "k.agents.allow_split");
    set_pair(&mut pairs, "k.agents.split_hint_percent", "70");
    set_pair(&mut pairs, "k.readme.allow_split", "1");
    set_pair(&mut pairs, "k.readme.split_hint_percent", "0");
    set_pair(&mut pairs, "k.architecture.max_chars", "1200");
    set_pair(&mut pairs, "k.architecture.timing_when", "manual");
    set_pair(&mut pairs, "k.changelog.timing_when", "release");
    let r = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(r.location(), "/settings/documents?tab=kinds&msg=saved");
    let c = fx.config();
    let agents = &c.kinds["agents"];
    assert_eq!(agents.max_chars, None);
    assert_eq!(agents.max_bytes, Some(9000));
    assert_eq!(agents.allow_split, Some(false));
    assert_eq!(agents.split_hint_percent, Some(70));
    let timing = agents.timing.clone().unwrap();
    assert_eq!(timing.when, Some(config::When::Release));
    assert_eq!(timing.paths, vec!["src/**"]);
    assert_eq!(timing.min_interval_hours, Some(12));
    assert_eq!(agents.instructions.as_deref(), Some("短く"));
    assert_eq!(agents.language.as_deref(), Some("ja"));
    assert_eq!(agents.required_headings, vec!["## 概要"]);
    let readme = &c.kinds["readme"];
    assert_eq!(readme.allow_split, Some(true));
    assert_eq!(readme.split_hint_percent, Some(0));
    let architecture = &c.kinds["architecture"];
    assert_eq!(architecture.max_chars, Some(1200));
    assert_eq!(architecture.guidance.as_deref(), Some("構成を書く"));
    assert_eq!(architecture.paths, vec!["docs/ARCHITECTURE.md"]);
    assert_eq!(
        architecture.timing.clone().unwrap().when,
        Some(config::When::Manual)
    );
    // CHANGELOG はタイミング以外（上限・分割・形式・テンプレート）を保つ。
    let mut expected = before.kinds["changelog"].clone();
    expected.timing = Some(config::Timing {
        when: Some(config::When::Release),
        ..Default::default()
    });
    assert_eq!(c.kinds["changelog"], expected);
    assert_eq!(c.kinds["design"], before.kinds["design"]);
    // 何も変えずに保存し直しても書き換えない。
    let bytes = fs::read(&fx.store.config_file).unwrap();
    let page = fx.get(KINDS_TAB).await;
    let r = fx.submit(&page.body, KINDS_ACTION).await;
    assert_eq!(r.location(), "/settings/documents?tab=kinds&msg=unchanged");
    assert_eq!(fs::read(&fx.store.config_file).unwrap(), bytes);
    // 組み込みの種類が全項目とも既定に戻ると、定義ごと消える。
    let mut pairs = form_pairs(&page.body, KINDS_ACTION);
    pairs.retain(|(k, _)| k != "k.readme.allow_split");
    set_pair(&mut pairs, "k.readme.split_hint_percent", "");
    let r = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert!(!fx.config().kinds.contains_key("readme"));
}

/// 1 行でも不正なら 400 で何も書かず、どの種類か分かる。CSRF・版の不一致も断る。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_rejects_invalid_rows_and_stale_requests() {
    let fx = Fx::new().await;
    config::save_to(&fx.store.config_file, &kind_rows_config()).unwrap();
    let before = fs::read(&fx.store.config_file).unwrap();
    let page = fx.get(KINDS_TAB).await;
    let good = form_pairs(&page.body, KINDS_ACTION);
    for (name, value, who) in [
        ("k.design.max_chars", "abc", "DESIGN.md"),
        ("k.agents.max_bytes", "-1", "AGENTS.md"),
        ("k.architecture.split_hint_percent", "55", "architecture"),
        ("k.readme.max_chars", "0", "README.md"),
    ] {
        let mut pairs = good.clone();
        // 先頭の行が正しくても、後の行が不正なら何も保存しない。
        set_pair(&mut pairs, "k.agents.max_chars", "1000");
        set_pair(&mut pairs, name, value);
        let r = fx.post_exact(KINDS_ACTION, &pairs).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{name}");
        assert!(r.body.contains(who), "{name}: {}", r.body);
        // 上限の欄は、数でない値も 0 も同じ「1 以上の整数」で断る（空欄が上限なし）。
        if name.contains(".max_") {
            assert!(r.body.contains("1 以上の整数"), "{name}: {}", r.body);
            assert!(!r.body.contains("0 以上"), "{name}: {}", r.body);
        }
        assert_eq!(fs::read(&fx.store.config_file).unwrap(), before, "{name}");
    }
    // 画面を開いた後に設定が変わっていたら 409 で、後の変更を上書きしない。
    let mut newer = kind_rows_config();
    newer.kinds.get_mut("agents").unwrap().max_chars = Some(2600);
    config::save_to(&fx.store.config_file, &newer).unwrap();
    let changed = fs::read(&fx.store.config_file).unwrap();
    let mut stale = good.clone();
    set_pair(&mut stale, "k.agents.max_chars", "1000");
    let r = fx.post_exact(KINDS_ACTION, &stale).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(fs::read(&fx.store.config_file).unwrap(), changed);
    let mut bad_csrf = good.clone();
    set_pair(&mut bad_csrf, "csrf", &"0".repeat(64));
    set_pair(&mut bad_csrf, "k.agents.max_chars", "1000");
    let r = fx.post_exact(KINDS_ACTION, &bad_csrf).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(fs::read(&fx.store.config_file).unwrap(), changed);
}

/// 表でも種類の画面と同じく、手書きの既定値（分割の割合 80・既定と同じタイミング）は保存で消える。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_drops_hand_written_default_values() {
    let fx = Fx::new().await;
    let mut c = Config::initial();
    c.kinds.insert(
        "agents".into(),
        config::KindSettings {
            split_hint_percent: Some(80),
            allow_split: Some(true),
            timing: Some(config::Timing {
                when: Some(config::When::Push),
                ..Default::default()
            }),
            max_bytes: Some(9000),
            ..Default::default()
        },
    );
    c.kinds.insert(
        "readme".into(),
        config::KindSettings {
            allow_split: Some(false),
            ..Default::default()
        },
    );
    config::save_to(&fx.store.config_file, &c).unwrap();
    let page = fx.get(KINDS_TAB).await;
    let r = fx.submit(&page.body, KINDS_ACTION).await;
    assert_eq!(
        r.location(),
        "/settings/documents?tab=kinds&msg=saved",
        "{}",
        r.body
    );
    let agents = fx.config().kinds["agents"].clone();
    assert_eq!(agents.split_hint_percent, None);
    assert_eq!(agents.allow_split, None);
    assert_eq!(agents.timing, None);
    assert_eq!(agents.max_bytes, Some(9000));
    assert!(!fx.config().kinds.contains_key("readme"));
}

/// 想定外のタイミングの値は 1 行の不正として 400 にし、何も保存しない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_rejects_an_unknown_timing_value() {
    let fx = Fx::new().await;
    config::save_to(&fx.store.config_file, &kind_rows_config()).unwrap();
    let before = fs::read(&fx.store.config_file).unwrap();
    let page = fx.get(KINDS_TAB).await;
    let mut pairs = form_pairs(&page.body, KINDS_ACTION);
    set_pair(&mut pairs, "k.agents.max_chars", "1000");
    set_pair(&mut pairs, "k.design.timing_when", "nightly");
    let r = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert!(r.body.contains("DESIGN.md"), "{}", r.body);
    // 選択肢の値なので、数の文言ではなく値が不正だと知らせる。
    assert!(r.body.contains("nightly"), "{}", r.body);
    assert!(!r.body.contains("整数"), "{}", r.body);
    assert_eq!(fs::read(&fx.store.config_file).unwrap(), before);
}

/// 詳細の欄まで全部そろった設定（往復・引き継ぎ・不正値のテストの土台）。
fn kind_rows_full_config() -> Config {
    let mut c = Config::initial();
    c.kinds.insert(
        "agents".into(),
        config::KindSettings {
            template: Some("builtin".into()),
            instructions: Some("短く".into()),
            language: Some("ja".into()),
            required_headings: vec!["## 概要".into()],
            max_chars: Some(2500),
            timing: Some(config::Timing {
                paths: vec!["src/**".into()],
                min_interval_hours: Some(12),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    c.kinds.insert(
        "changelog".into(),
        config::KindSettings {
            template: Some("none".into()),
            language: Some("en".into()),
            changelog: Some(config::ChangelogSettings {
                format: Some(config::ChangelogFormat::KeepAChangelog),
                release_tag: Some("rel-*".into()),
                on_release: Some(config::OnRelease::Ignore),
                backfill: Some(config::Backfill::Off),
                backfill_max_releases: Some(5),
                backfill_max_commits: Some(50),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    c.kinds.insert(
        "architecture".into(),
        config::KindSettings {
            guidance: Some("構成を書く".into()),
            paths: vec!["docs/ARCHITECTURE.md".into()],
            create_if_missing: Some(true),
            template: Some("templates/architecture.md".into()),
            max_chars: Some(4000),
            max_bytes: Some(20000),
            instructions: Some("図は書かない".into()),
            language: Some("ja".into()),
            required_headings: vec!["## 概要".into(), "## 構成".into()],
            split_dir: Some("docs/arch-parts".into()),
            split_hint_percent: Some(70),
            timing: Some(config::Timing {
                when: Some(config::When::Manual),
                paths: vec!["src/**".into()],
                min_interval_hours: Some(6),
            }),
            ..Default::default()
        },
    );
    c
}

/// 一覧の詳細の欄まで往復し、変えた値がすべて設定へ届く。何も変えなければ書き換えない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_edits_every_field_of_a_kind() {
    let fx = Fx::new().await;
    config::save_to(&fx.store.config_file, &kind_rows_full_config()).unwrap();
    let bytes = fs::read(&fx.store.config_file).unwrap();
    let page = fx.get(KINDS_TAB).await;
    let r = fx.submit(&page.body, KINDS_ACTION).await;
    assert_eq!(
        r.location(),
        "/settings/documents?tab=kinds&msg=unchanged",
        "{}",
        r.body
    );
    assert_eq!(fs::read(&fx.store.config_file).unwrap(), bytes);
    // 閉じた詳細の中の欄に required は付けない（ブラウザーが黙って送信を止める）。
    assert!(!page.body.contains(" required"), "{}", page.body);

    let mut pairs = form_pairs(&page.body, KINDS_ACTION);
    for (name, value) in [
        ("k.architecture.guidance", "新しい説明"),
        ("k.architecture.paths", "docs/A.md\ndocs/B.md"),
        ("k.architecture.create_if_missing", "false"),
        ("k.architecture.template_file", "other.md"),
        ("k.architecture.instructions", "指示を変える"),
        ("k.architecture.required_headings", "## A\n## B\n## C"),
        ("k.architecture.language", "en"),
        ("k.architecture.split_dir", "docs/parts"),
        ("k.architecture.timing_min_interval", "3"),
        ("k.architecture.timing_paths", "lib/**\nsrc/**"),
        ("k.changelog.language", "de"),
        ("k.changelog.template_file", "log.md"),
        ("k.changelog.cl_format", "existing"),
        ("k.changelog.cl_release_tag", "r-*"),
        ("k.changelog.cl_on_release", "promote"),
        ("k.changelog.cl_backfill", "tags"),
        ("k.changelog.cl_backfill_max_releases", "7"),
        ("k.changelog.cl_backfill_max_commits", "70"),
        ("k.agents.language", ""),
        ("k.agents.instructions", ""),
        ("k.agents.required_headings", ""),
        ("k.agents.timing_paths", ""),
        ("k.agents.timing_min_interval", ""),
    ] {
        set_pair(&mut pairs, name, value);
    }
    // 対象のパスが変わるので、確認画面を挟む。
    let first = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let r = fx
        .post_exact(KINDS_ACTION, &hidden_fields(&first.body))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let c = fx.config();
    let a = &c.kinds["architecture"];
    assert_eq!(a.guidance.as_deref(), Some("新しい説明"));
    assert_eq!(a.paths, vec!["docs/A.md", "docs/B.md"]);
    assert_eq!(a.create_if_missing, None);
    assert_eq!(a.template.as_deref(), Some("templates/other.md"));
    assert_eq!(a.instructions.as_deref(), Some("指示を変える"));
    assert_eq!(a.required_headings, vec!["## A", "## B", "## C"]);
    assert_eq!(a.language.as_deref(), Some("en"));
    assert_eq!(a.split_dir.as_deref(), Some("docs/parts"));
    let t = a.timing.clone().unwrap();
    assert_eq!(t.when, Some(config::When::Manual));
    assert_eq!(t.paths, vec!["lib/**", "src/**"]);
    assert_eq!(t.min_interval_hours, Some(3));
    // 一覧にある上限・分割は触っていないので残る。
    assert_eq!(a.max_chars, Some(4000));
    assert_eq!(a.split_hint_percent, Some(70));
    let log = &c.kinds["changelog"];
    assert_eq!(log.language.as_deref(), Some("de"));
    assert_eq!(log.template.as_deref(), Some("templates/log.md"));
    // 既定と同じ値（形式 existing・昇格・タグ）は設定として残さない。
    assert_eq!(
        log.changelog,
        Some(config::ChangelogSettings {
            release_tag: Some("r-*".into()),
            backfill_max_releases: Some(7),
            backfill_max_commits: Some(70),
            ..Default::default()
        })
    );
    // 空にした AGENTS の詳細は消え、特殊なテンプレート指定（builtin）は保たれる。
    let agents = &c.kinds["agents"];
    assert_eq!(agents.language, None);
    assert_eq!(agents.instructions, None);
    assert!(agents.required_headings.is_empty());
    assert_eq!(agents.timing, None);
    assert_eq!(agents.template.as_deref(), Some("builtin"));
    assert_eq!(agents.max_chars, Some(2500));
}

/// 一覧を保存しても、画面に欄が無い言語・特殊なテンプレート指定・CHANGELOG の上限周りは失われない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_keeps_language_and_special_templates() {
    let fx = Fx::new().await;
    let before = kind_rows_full_config();
    config::save_to(&fx.store.config_file, &before).unwrap();
    let page = fx.get(KINDS_TAB).await;
    let mut pairs = form_pairs(&page.body, KINDS_ACTION);
    set_pair(&mut pairs, "k.agents.max_chars", "2600");
    set_pair(&mut pairs, "k.design.max_chars", "3100");
    let r = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let c = fx.config();
    assert_eq!(c.kinds["agents"].language.as_deref(), Some("ja"));
    assert_eq!(c.kinds["agents"].template.as_deref(), Some("builtin"));
    assert_eq!(c.kinds["agents"].max_chars, Some(2600));
    assert_eq!(c.kinds["changelog"], before.kinds["changelog"]);
    assert_eq!(c.kinds["architecture"], before.kinds["architecture"]);
}

/// 組み込みの種類は paths・guidance を受けず、CHANGELOG は上限・分割・分割先の欄を持たない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_applies_the_per_kind_field_rules() {
    let fx = Fx::new().await;
    let before = kind_rows_full_config();
    config::save_to(&fx.store.config_file, &before).unwrap();
    let page = fx.get(KINDS_TAB).await;
    for name in ["guidance", "paths"] {
        assert!(!page.body.contains(&format!(r#"name="k.agents.{name}""#)));
        assert!(
            page.body
                .contains(&format!(r#"name="k.architecture.{name}""#))
        );
    }
    for name in [
        "max_chars",
        "max_bytes",
        "allow_split",
        "allow_split_field",
        "split_hint_percent",
        "split_hint_field",
        "limits_field",
        "split_dir",
    ] {
        assert!(
            !page.body.contains(&format!(r#"name="k.changelog.{name}""#)),
            "{name}"
        );
        assert!(
            page.body.contains(&format!(r#"name="k.design.{name}""#)),
            "{name}"
        );
    }
    // 送られても、組み込みの paths・guidance と CHANGELOG の上限・分割は無視する。
    let mut pairs = form_pairs(&page.body, KINDS_ACTION);
    for (name, value) in [
        ("k.agents.paths", "docs/x.md"),
        ("k.agents.guidance", "何か"),
        ("k.changelog.max_chars", "100"),
        ("k.changelog.limits_field", "1"),
        ("k.changelog.split_dir", "docs/changelog-parts"),
        ("k.changelog.allow_split_field", "1"),
        ("k.changelog.allow_split", "1"),
        ("k.changelog.split_hint_field", "1"),
        ("k.changelog.split_hint_percent", "50"),
    ] {
        set_pair(&mut pairs, name, value);
    }
    let r = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let c = fx.config();
    assert!(c.kinds["agents"].paths.is_empty());
    assert_eq!(c.kinds["agents"].guidance, None);
    assert_eq!(c.kinds["changelog"], before.kinds["changelog"]);
}

/// 行ごとの目印（detail_field など）が無い送信は、その欄の組を既存の値のまま保つ（更新前の画面の送信など）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_keeps_values_without_row_markers() {
    let fx = Fx::new().await;
    let before = kind_rows_full_config();
    config::save_to(&fx.store.config_file, &before).unwrap();
    let page = fx.get(KINDS_TAB).await;
    let mut pairs = form_pairs(&page.body, KINDS_ACTION);
    // 目印と、その組の欄を外す（詳細・言語・上限・分割。タイミングの when は残す）。
    pairs.retain(|(k, _)| {
        let Some(rest) = k.strip_prefix("k.architecture.") else {
            return true;
        };
        matches!(rest, "row" | "timing_when")
    });
    // 欄があっても目印が無ければ読まない（別の値を送っても変わらない）。
    set_pair(&mut pairs, "k.agents.instructions", "目印が無いので無視");
    set_pair(&mut pairs, "k.agents.max_chars", "9");
    pairs.retain(|(k, _)| k != "k.agents.detail_field" && k != "k.agents.limits_field");
    pairs.retain(|(k, _)| k != "k.agents.language");
    let r = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(r.location(), "/settings/documents?tab=kinds&msg=unchanged");
    let c = fx.config();
    assert_eq!(c.kinds["architecture"], before.kinds["architecture"]);
    assert_eq!(c.kinds["agents"], before.kinds["agents"]);
}

/// 詳細の欄が 1 行でも不正なら 400 で何も保存せず、どの種類の行か分かる。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_rejects_invalid_detail_fields_naming_the_kind() {
    let fx = Fx::new().await;
    config::save_to(&fx.store.config_file, &kind_rows_full_config()).unwrap();
    let before = fs::read(&fx.store.config_file).unwrap();
    let page = fx.get(KINDS_TAB).await;
    let good = form_pairs(&page.body, KINDS_ACTION);
    let too_long = "あ".repeat(2001);
    for (name, value, who) in [
        ("k.architecture.timing_min_interval", "abc", "architecture"),
        ("k.changelog.cl_backfill_max_commits", "x", "CHANGELOG.md"),
        ("k.agents.create_if_missing", "maybe", "AGENTS.md"),
        ("k.changelog.cl_format", "markdown", "CHANGELOG.md"),
        ("k.design.instructions", too_long.as_str(), "design"),
        ("k.architecture.language", "not a tag!", "architecture"),
        ("k.architecture.split_dir", "../escape", "architecture"),
    ] {
        let mut pairs = good.clone();
        // 先頭の行が正しくても、後の行が不正なら何も保存しない。
        set_pair(&mut pairs, "k.agents.instructions", "保存されない");
        set_pair(&mut pairs, name, value);
        let r = fx.post_exact(KINDS_ACTION, &pairs).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{name}: {}", r.body);
        assert!(r.body.contains(who), "{name}: {}", r.body);
        assert_eq!(fs::read(&fx.store.config_file).unwrap(), before, "{name}");
    }
}

/// 表の詳細設定で言語を選べ、欄が無い送信は言語を保つ。
/// 旧: `kind_page_edits_the_language`（種類ごとの画面）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_edits_the_language() {
    let fx = Fx::new().await;
    config::save_to(&fx.store.config_file, &kind_rows_full_config()).unwrap();
    let page = fx.get(KINDS_TAB).await;
    assert!(page.body.contains(r#"name="k.agents.language""#));
    let r = fx.submit(&page.body, KINDS_ACTION).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().kinds["agents"].language.as_deref(), Some("ja"));
    let r = save_kind_fields(&fx, &[("k.agents.language", "ko")]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().kinds["agents"].language.as_deref(), Some("ko"));
    let page = fx.get(KINDS_TAB).await;
    let mut pairs = form_pairs(&page.body, KINDS_ACTION);
    pairs.retain(|(k, _)| k != "k.agents.language");
    let r = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().kinds["agents"].language.as_deref(), Some("ko"));
}

/// 表の選択欄に選択肢外の値を送ると 400 で、設定ファイルはバイト単位で変わらない。
/// 旧: `kind_page_rejects_values_outside_the_choices`（種類ごとの画面）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_rejects_values_outside_the_choices() {
    let fx = Fx::new().await;
    config::save_to(&fx.store.config_file, &kind_rows_full_config()).unwrap();
    let before = fs::read(&fx.store.config_file).unwrap();
    let page = fx.get(KINDS_TAB).await;
    let good = form_pairs(&page.body, KINDS_ACTION);
    for name in [
        "k.agents.create_if_missing",
        "k.agents.timing_when",
        "k.new.timing_when",
    ] {
        let mut pairs = good.clone();
        set_pair(&mut pairs, "k.agents.instructions", "保存されない");
        // 追加の行は、id があるときだけ読む。
        set_pair(&mut pairs, "k.new.id", "extra");
        set_pair(&mut pairs, "k.new.paths", "docs/EXTRA.md");
        set_pair(&mut pairs, name, "sometimes");
        let r = fx.post_exact(KINDS_ACTION, &pairs).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{name}: {}", r.body);
        assert_eq!(fs::read(&fx.store.config_file).unwrap(), before, "{name}");
    }
}

/// 更新前の一覧の画面からの送信（`timing_when` が無い、または旧欄名がある）は 400 で断り、何も保存しない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_rejects_a_submission_from_a_stale_page() {
    let fx = Fx::new().await;
    config::save_to(&fx.store.config_file, &kind_rows_full_config()).unwrap();
    let before = fs::read(&fx.store.config_file).unwrap();
    let page = fx.get(KINDS_TAB).await;
    let good = form_pairs(&page.body, KINDS_ACTION);
    for case in ["no_timing_when", "old_when", "old_split_hint"] {
        let mut pairs = good.clone();
        set_pair(&mut pairs, "k.agents.instructions", "保存されない");
        match case {
            "no_timing_when" => pairs.retain(|(k, _)| k != "k.design.timing_when"),
            "old_when" => set_pair(&mut pairs, "k.design.when", "push"),
            _ => set_pair(&mut pairs, "k.design.split_hint", "50"),
        }
        let r = fx.post_exact(KINDS_ACTION, &pairs).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{case}: {}", r.body);
        assert_eq!(fs::read(&fx.store.config_file).unwrap(), before, "{case}");
    }
}

/// 全体の言語を設定したときだけ、言語欄に「全体の言語が優先」の注記を出す（表の詳細設定。追加の行を含む）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn language_note_appears_only_with_a_global_language() {
    let fx = Fx::new().await;
    let mut c = Config::initial();
    config::save_to(&fx.store.config_file, &c).unwrap();
    assert!(!fx.get(KINDS_TAB).await.body.contains("language-note"));
    c.defaults.language = Some("ja".to_string());
    config::save_to(&fx.store.config_file, &c).unwrap();
    let body = fx.get(KINDS_TAB).await.body;
    // 組み込み 4 種と追加の行に 1 つずつ。
    assert_eq!(body.matches("language-note").count(), 5, "{body}");
    assert!(kind_row(&body, "agents").contains("language-note"));
    assert!(kind_row(&body, "new").contains("language-note"));
}

/// 廃止した全体の上限（`[defaults]`）が設定ファイルに残っていても、種類の表は種類ごとの値だけを見せる。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_ignores_retired_global_limits() {
    let fx = Fx::new().await;
    let mut c = Config::initial();
    c.defaults.max_chars = Some(4321);
    config::save_to(&fx.store.config_file, &c).unwrap();
    let page = fx.get(KINDS_TAB).await;
    let table = page.body.split("kinds-table").nth(1).unwrap();
    assert!(!table.contains("kind-effective"), "{table}");
    assert!(!table.contains("4321"), "{table}");
    assert!(table.contains(r#"name="k.agents.max_chars""#), "{table}");
}

/// 設定ファイルが無い（未作成）ときに、既定のまま保存しても、既定と同じ値は設定として残らない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saving_defaults_without_a_config_file_records_no_overrides() {
    let fx = Fx::new().await;
    for (screen, action) in [
        ("/settings/documents?tab=common", "/settings/documents"),
        (KINDS_TAB, KINDS_ACTION),
        ("/watch", "/repos/branches"),
    ] {
        let page = fx.get(screen).await;
        let r = fx.submit(&page.body, action).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{action}: {}", r.body);
    }
    let c = fx.config();
    let defaults = Config::default();
    // 新しく作る設定には AGENTS・DESIGN の 3000 文字だけが入る（README・CHANGELOG には書かない）。
    assert_eq!(c.kinds, Config::initial().kinds);
    assert_eq!(c.defaults, defaults.defaults);
    assert!(c.watch.folders.is_empty() && c.watch.exclude.is_empty());
    assert!(c.watch.branches.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn documents_tab_saves_default_targets_with_revision_check() {
    let fx = Fx::new().await;
    let page = fx.get("/settings/documents").await;
    assert_eq!(page.status, StatusCode::OK);
    // 上段: 既定の対象の文書（チェックボックス）。下段: 種類の一覧と追加の入口。「既定で対象」の列は無い。
    assert!(
        page.body
            .contains(r#"name="documents" value="AGENTS.md" checked"#)
    );
    // 既定のタブは共通の設定だけ。種類の一覧は別のタブにある。
    assert!(!page.body.contains(r#"name="k.agents.row""#));
    // 種類のタブは、種類ごとの画面へのリンクを持たず、追加も表の末尾の行で行う。
    let kinds_page = fx.get(KINDS_TAB).await;
    assert!(kinds_page.body.contains(r#"name="k.agents.row""#));
    assert!(kinds_page.body.contains(r#"name="k.new.id""#));
    for old in [
        r#"href="/settings/documents/agents""#,
        r#"href="/settings/documents/new""#,
    ] {
        assert!(!kinds_page.body.contains(old), "{old}");
    }
    assert!(page.body.contains(r#"action="/settings/documents""#));
    assert!(!page.body.contains("既定で対象"));
    // 「すべての文書に共通の設定」は 1 つのフォーム・1 つの保存ボタン。並びは 対象文書 → 言語 → 共通指示 → 除外（上限の欄は無い）。
    // 本文の中だけを見る（下の帯の言語の選択欄 name="language" を数えない）。
    let main = page.body.find("<main").unwrap();
    let at = |needle: &str| {
        main + page.body[main..]
            .find(needle)
            .unwrap_or_else(|| panic!("{needle}"))
    };
    let order = [
        r#"name="documents""#,
        r#"name="language""#,
        r#"name="instructions""#,
        r#"name="exclude""#,
    ];
    for pair in order.windows(2) {
        assert!(at(pair[0]) < at(pair[1]), "{} < {}", pair[0], pair[1]);
    }
    let form = &page.body[at(r#"action="/settings/documents""#)..];
    let form = &form[..form.find("</form>").unwrap()];
    for name in ["documents", "language", "instructions", "exclude"] {
        assert!(form.contains(&format!("name=\"{name}\"")), "{name}");
    }
    assert_eq!(form.matches(r#"type="submit""#).count(), 1);
    // 種類の一覧に「設定」の列は無い。変更済みの種類だけ、名前の横にタグが付く。
    assert!(!kinds_page.body.contains("<th>設定</th>"));
    // 設定ファイルが無いときは、新しく書く 3000 文字の上限を持つ AGENTS・DESIGN だけに付く。
    assert_eq!(
        kinds_page.body.matches("変更あり").count(),
        2,
        "{}",
        kinds_page.body
    );
    // 保存（版の照合つき）。CHANGELOG はオプトインで、ここで既定の対象にできる。
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/documents",
            &[
                ("revision", &rev),
                ("documents", "AGENTS.md"),
                ("documents", "CHANGELOG.md"),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(r.location(), "/settings/documents?tab=common&msg=saved");
    assert_eq!(
        fx.config().defaults.documents,
        vec![config::Document::Agents, config::Document::Changelog]
    );
    // 古い版は 409 で、設定を書き換えない。
    let stale = rev;
    let before = fs::read(&fx.store.config_file).unwrap();
    let r = fx
        .post(
            "/settings/documents",
            &[("revision", &stale), ("documents", "README.md")],
        )
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(fs::read(&fx.store.config_file).unwrap(), before);
    // 1 つも選ばない・不正な値は 400。
    let rev = fx.revision();
    let r = fx.post("/settings/documents", &[("revision", &rev)]).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    let r = fx
        .post(
            "/settings/documents",
            &[("revision", &rev), ("documents", "../evil.md")],
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert_eq!(fs::read(&fx.store.config_file).unwrap(), before);
    // 保存後の画面にチェックが反映される。
    let page = fx.get("/settings/documents").await;
    assert!(page.body.contains(r#"value="CHANGELOG.md" checked"#));
    assert!(!page.body.contains(r#"value="README.md" checked"#));
    // CSRF の無い POST は拒否（保護は guard の 1 か所）。
    let rev = fx.revision();
    let r = fx
        .post_exact(
            "/settings/documents",
            &[
                ("revision".into(), rev),
                ("documents".into(), "README.md".into()),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(fs::read(&fx.store.config_file).unwrap(), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_config_is_shown_as_converted_without_being_rewritten() {
    let fx = Fx::new().await;
    let text = format!(
        "schema = 3\n[[repository]]\nroot = '{}'\n[enrollment]\npolicy = 'all'\n",
        fx.repo.to_string_lossy()
    );
    fs::write(&fx.store.config_file, &text).unwrap();
    // 閲覧は旧形式のまま変換して表示するだけで、ファイルを書き換えない。登録は引き継がない。
    let r = fx.get("/").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("旧形式"), "{}", r.body);
    assert!(r.body.contains("停止した登録: 1 件"), "{}", r.body);
    assert!(
        r.body.contains("監視フォルダーを追加してください"),
        "{}",
        r.body
    );
    assert_eq!(fs::read_to_string(&fx.store.config_file).unwrap(), text);
    for path in ["/repos", "/watch", "/settings/documents", "/settings/app"] {
        assert_eq!(fx.get(path).await.status, StatusCode::OK, "{path}");
    }
    assert_eq!(fs::read_to_string(&fx.store.config_file).unwrap(), text);
    // 設定を変えると新形式（schema 4）で保存され、直前の旧形式が変更履歴へ残る。登録は残らない。
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/worker",
            &worker_pairs(&rev, "opus", "restricted"),
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let saved = fs::read_to_string(&fx.store.config_file).unwrap();
    assert!(saved.contains("schema = 4"), "{saved}");
    assert!(
        !saved.contains("repository") && !saved.contains("enrollment"),
        "{saved}"
    );
    assert_eq!(scriptura::ops::history(&fx.store).unwrap().len(), 1);
    assert!(!fx.get("/").await.body.contains("旧形式"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_lists_backups_and_restore_is_confirmed_when_dangerous() {
    let fx = Fx::new().await;
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/worker",
            &worker_pairs(&rev, "opus", "restricted"),
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/worker",
            &worker_pairs(&rev, "sonnet", "restricted"),
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    // opus の版が履歴にある。
    let history = scriptura::ops::history(&fx.store).unwrap();
    assert_eq!(history.len(), 1);
    let id = history[0].id.clone();
    let page = fx.get("/settings/history").await;
    assert!(page.body.contains(&id));
    let page = fx.get(&format!("/settings/history/{id}")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("opus"));
    // 危険を含まない復元はそのまま。
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/history/restore",
            &[("revision", &rev), ("id", &id)],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().worker.model, "opus");
    // bypass の版を作ってから restricted に戻し、bypass の版への復元は確認を挟む。
    let rev = fx.revision();
    let r = fx
        .post_confirmed("/settings/worker", &worker_pairs(&rev, "haiku", "bypass"))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/worker",
            &worker_pairs(&rev, "fable", "restricted"),
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let bypass_id = scriptura::ops::history(&fx.store).unwrap()[0].id.clone();
    let rev = fx.revision();
    let first = fx
        .post(
            "/settings/history/restore",
            &[("revision", &rev), ("id", &bypass_id)],
        )
        .await;
    assert_eq!(first.status, StatusCode::OK);
    assert!(first.body.contains("bypass"));
    assert_eq!(fx.config().worker.permission, Permission::Restricted);
    let r = fx
        .post_exact("/settings/history/restore", &hidden_fields(&first.body))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(fx.config().worker.permission, Permission::Bypass);
    // 形式外の id は拒否。
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/history/restore",
            &[("revision", &rev), ("id", "../config.toml")],
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

// ---------------------------------------------------------------------------
// 秘密値を出さない
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn secrets_never_appear_in_pages() {
    let fx = Fx::new().await;
    // 環境変数の番兵。
    unsafe {
        env::set_var("ANTHROPIC_API_KEY", "sk-ant-SENTINELAPIKEY000");
        env::set_var("GH_TOKEN", "ghp_SENTINELGHTOKEN000000000");
    }
    let root = fx.enable(&fx.repo).await;
    // 処理済み位置のエラーと publication に資格情報入りの URL を仕込む。
    let db = scriptura::maintenance::open_state_db().unwrap();
    let key = scriptura::timing::repo_key(Path::new(&root)).unwrap();
    db.execute(
        "INSERT OR REPLACE INTO poll_cursors (repo_root, upstream, destination, fingerprint, updated_at, error, pushed_commit) VALUES (?1, 'refs/remotes/origin/main', 'd', 'f', 1.0, ?2, '')",
        rusqlite::params![key, "push に失敗: https://x:SENTINELCURSOR@github.com/acme/repo.git"],
    )
    .unwrap();
    scriptura::runlog::record(
        &db,
        &sample_run(
            &key,
            "failed",
            Some("run failed: https://y:SENTINELRUN@github.com/acme/repo.git"),
        ),
    )
    .unwrap();
    drop(db);
    let (publication, _) = scriptura::maintenance::publication_paths(Path::new(&root));
    fs::create_dir_all(publication.parent().unwrap()).unwrap();
    fs::write(
        &publication,
        serde_json::json!({
            "phase": "ready",
            "error": "https://u:SENTINELPUB@example.com/a/b",
            "history": [{"phase": "ready", "error": "token ghp_SENTINELHISTORY0000000000", "at": 1.0}],
        })
        .to_string(),
    )
    .unwrap();
    // 番兵入りの設定を画面から 1 回変更し、番兵入りの版を変更履歴へ退避させる。
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/worker",
            &worker_pairs(&rev, "claude-opus-5-6", "restricted"),
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let history_id = scriptura::ops::history(&fx.store).unwrap()[0].id.clone();
    let history_page = format!("/settings/history/{history_id}");
    // 検証エラーの文言（設定の値を含みうる）にも出さない。
    let rev = fx.revision();
    let r = fx
        .post("/settings/worker", &worker_pairs(&rev, "", "restricted"))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let mut seen = r.body;
    let detail = view_path(&root);
    for path in [
        "/",
        "/repos",
        "/watch",
        detail.as_str(),
        "/settings/documents",
        "/settings/documents?tab=kinds",
        "/settings/worker",
        "/settings/app",
        "/settings/history",
        "/history",
        history_page.as_str(),
        "/doctor",
    ] {
        let r = fx.get(path).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
        seen.push_str(&r.body);
    }
    for sentinel in [
        "SENTINELAPIKEY",
        "SENTINELGHTOKEN",
        "SENTINELCURSOR",
        "SENTINELPUB",
        "SENTINELHISTORY",
        "SENTINELRUN",
    ] {
        assert!(!seen.contains(sentinel), "{sentinel} が画面に出ています");
    }
    // 正規化した remote と、伏せたエラーは出る。
    assert!(seen.contains("github.com/acme/repo"));
    assert!(seen.contains("***@github.com"));
    unsafe {
        env::remove_var("ANTHROPIC_API_KEY");
        env::remove_var("GH_TOKEN");
    }
}

// ---------------------------------------------------------------------------
// 実バインド（`scriptura ui --port 0 --no-open`）1 本
// ---------------------------------------------------------------------------

/// HTTP/1.1 の要求を 1 本送り、（状態行, ヘッダー, 本文）を返す。
fn http(port: u16, request: &str) -> (String, String, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(request.as_bytes()).unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap();
    let text = String::from_utf8_lossy(&out).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let (status, headers) = head.split_once("\r\n").unwrap_or((head, ""));
    (status.to_string(), headers.to_string(), body.to_string())
}

/// 手放すときに子プロセスを止めて待つ（終了済みなら何もしない）
struct KillOnDrop(std::process::Child);

impl std::ops::Deref for KillOnDrop {
    type Target = std::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for KillOnDrop {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn real_server_binds_loopback_on_port_zero_and_shuts_down_from_the_page() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let base = Scratch::create(
        &common::base_dir(),
        "ui-bind-",
        &format!(
            "{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ),
    );
    fs::create_dir_all(base.join("claude")).unwrap();
    // `base` より後に宣言する（panic しても、子プロセスを止めてから作業フォルダーを消す）
    let mut child = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_scriptura"))
            .args(["ui", "--port", "0", "--no-open"])
            .env("SCRIPTURA_HOME", base.join("home"))
            .env("SCRIPTURA_CONFIG", base.join("config.toml"))
            .env("SCRIPTURA_DB", base.join("state").join("state.sqlite3"))
            .env("CLAUDE_CONFIG_DIR", base.join("claude"))
            .env("LOCALAPPDATA", base.join("localappdata"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let first = lines.next().unwrap().unwrap();
    let url = first.split_whitespace().last().unwrap().to_string();
    let rest = url.strip_prefix("http://127.0.0.1:").expect(&first);
    let (port, path) = rest.split_once('/').unwrap();
    let port: u16 = port.parse().unwrap();
    assert_ne!(port, 0);
    let host = format!("127.0.0.1:{port}");
    let (status, headers, _) = http(
        port,
        &format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"),
    );
    assert!(status.contains("303"), "{status}");
    let cookie = headers
        .lines()
        .find_map(|l| {
            l.strip_prefix("set-cookie: ")
                .or_else(|| l.strip_prefix("Set-Cookie: "))
        })
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let (status, _, body) = http(
        port,
        &format!("GET / HTTP/1.1\r\nHost: {host}\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"),
    );
    assert!(status.contains("200"), "{status}");
    let csrf = Regex::new(r#"name="csrf" value="([0-9a-f]{64})""#)
        .unwrap()
        .captures(&body)
        .unwrap()[1]
        .to_string();
    let form = format!("csrf={csrf}");
    let (status, _, _) = http(
        port,
        &format!(
            "POST /shutdown HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nCookie: {cookie}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{form}",
            form.len()
        ),
    );
    assert!(status.contains("200"), "{status}");
    // 終了画面の CSS は、終了の応答の後にブラウザーが取りに来る。
    std::thread::sleep(Duration::from_millis(200));
    let (status, _, _) = http(
        port,
        &format!(
            "GET /assets/app.css HTTP/1.1\r\nHost: {host}\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(status.contains("200"), "{status}");
    // 画面の「終了」でプロセスが正常終了する。
    let mut code = None;
    for _ in 0..100 {
        if let Some(s) = child.try_wait().unwrap() {
            code = s.code();
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if code.is_none() {
        let _ = child.kill();
    }
    assert_eq!(code, Some(0));
    // 閲覧と終了だけでは設定も状態フォルダーも作られない。
    assert!(!base.join("config.toml").exists());
    assert!(!base.join("state").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restoring_a_removed_watch_folder_confirms_and_records_the_expansion() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    let folder = fx.config().watch.folders[0].clone();
    // フォルダーを外し（直前の内容 = フォルダーありの版が履歴に残る）、外している間に push する。
    let rev = fx.revision();
    let r = fx
        .post(
            "/repos/watch/remove",
            &[("revision", rev.as_str()), ("path", folder.as_str())],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let id = scriptura::ops::history(&fx.store).unwrap()[0].id.clone();
    fs::write(fx.repo.join("source.txt"), "pushed while removed").unwrap();
    common::git(&fx.repo, &["commit", "-am", "while removed"]);
    common::git(&fx.repo, &["push"]);
    // reflog の時刻は整数秒で、拡大と同じ秒の push は拡大の後とみなす。復元（拡大の記録）を次の秒にする。
    next_second();
    // 範囲が広がる復元は確認を挟み、確認前は書かない。
    let rev = fx.revision();
    let first = fx
        .post(
            "/settings/history/restore",
            &[("revision", rev.as_str()), ("id", id.as_str())],
        )
        .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert!(first.body.contains("確認してください"), "{}", first.body);
    assert!(fx.config().watch.folders.is_empty());
    let r = fx
        .post_exact("/settings/history/restore", &hidden_fields(&first.body))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().watch.folders, vec![folder]);
    // 復元時に起点を記録したので、戻した後でも外している間の push は処理しない（worker を起動しない）。
    let message = scriptura::maintenance::handle_hook(
        &serde_json::json!({"hook_event_name": "Stop", "cwd": fx.repo}),
    )
    .unwrap();
    assert_eq!(message, None);
    assert!(
        !fx.base.join("prompt.json").exists(),
        "範囲の外にいた間の push で worker を起動してはならない"
    );
    // 戻した後の新しい push は通常どおり処理する。
    next_second();
    fs::write(fx.repo.join("source.txt"), "after restore").unwrap();
    common::git(&fx.repo, &["commit", "-am", "after restore"]);
    common::git(&fx.repo, &["push"]);
    scriptura::maintenance::handle_hook(
        &serde_json::json!({"hook_event_name": "Stop", "cwd": fx.repo}),
    )
    .unwrap();
    assert!(fx.base.join("prompt.json").exists());
    assert!(scriptura::timing::repo_key(&fx.repo).is_some_and(|k| k == root));
}

// 画面の言語: Cookie（明示の選択）→ Accept-Language → 英語。選択欄は POST /language（CSRF 必須）で、
// GET は Cookie を書かない。<html lang> は表示言語に合わせる。
#[tokio::test]
async fn display_language_follows_cookie_then_accept_language_then_english() {
    let fx = Fx::new().await;
    let lang_of = |body: &str| {
        Regex::new(r#"<html lang="([^"]+)""#)
            .unwrap()
            .captures(body)
            .map(|c| c[1].to_string())
    };
    // Accept-Language なし → 英語（Fx::raw は既定で ja を付けるので、ここは直接 Router を呼ぶ）。
    let plain = |extra: Option<(&'static str, String)>| {
        let mut req = get("/");
        req.headers_mut()
            .insert(header::COOKIE, fx.cookie.parse().unwrap());
        if let Some((name, value)) = extra {
            req.headers_mut().insert(
                header::HeaderName::from_static(name),
                value.parse().unwrap(),
            );
        }
        req
    };
    let body_of = |res: axum::response::Response| async move {
        String::from_utf8_lossy(&res.into_body().collect().await.unwrap().to_bytes()).into_owned()
    };
    let en = body_of(fx.app.clone().oneshot(plain(None)).await.unwrap()).await;
    assert_eq!(lang_of(&en).as_deref(), Some("en"), "{en}");
    assert!(en.contains("Home"), "英語の画面");
    // Accept-Language（q 値つき）の最良一致。
    let fr = body_of(
        fx.app
            .clone()
            .oneshot(plain(Some((
                "accept-language",
                "it;q=0.9, fr;q=0.8".into(),
            ))))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(lang_of(&fr).as_deref(), Some("fr"), "{fr}");
    // 選択欄は全言語と「自動」を持ち、GET は Set-Cookie を出さない。
    assert!(
        fr.contains("data-language-selector")
            && fr.contains("日本語")
            && fr.contains("Português (Brasil)")
    );
    // POST /language は CSRF が要り、Cookie を書いて元の画面へ戻す。
    let bad = fx
        .post_exact("/language", &[("language".into(), "de".into())])
        .await;
    assert_eq!(bad.status, StatusCode::FORBIDDEN);
    let set = fx.post("/language", &[("language", "de")]).await;
    assert_eq!(set.status, StatusCode::SEE_OTHER);
    let cookie = set
        .headers
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(
        cookie.starts_with("scriptura-language-7468=de;") && cookie.contains("SameSite=Strict"),
        "{cookie}"
    );
    assert_eq!(set.location(), "/");
    // 戻り先はフォームの hidden `back`。安全なパス以外は概要へ戻す。
    let back_of = |back: &'static str| {
        let fx = &fx;
        async move {
            fx.post("/language", &[("language", "de"), ("back", back)])
                .await
        }
    };
    let repos = back_of("/repos").await;
    assert_eq!(repos.status, StatusCode::SEE_OTHER);
    assert_eq!(repos.location(), "/repos");
    assert_eq!(back_of("/repos?x=1").await.location(), "/repos?x=1");
    for evil in ["//evil.example", "/\\x", "https://evil.example/", "/a\nb"] {
        assert_eq!(back_of(evil).await.location(), "/", "{evil:?}");
    }
    // Referer は戻り先に使わない（POST 専用の経路の Referer でも概要へ戻す）。
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs([("csrf", fx.csrf.as_str()), ("language", "de")])
        .finish();
    let with_referer = fx
        .raw(
            Request::post("/language")
                .header(header::HOST, HOST)
                .header(header::ORIGIN, ORIGIN)
                .header(header::COOKIE, &fx.cookie)
                .header(header::REFERER, "http://127.0.0.1:7468/updates/install")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .unwrap(),
        )
        .await;
    assert_eq!(with_referer.location(), "/");
    // GET 画面の選択欄は、その画面のパスとクエリを hidden `back` に持つ。`/auth` の鍵は載せない。
    let page = fx.get("/repos?x=1").await;
    assert!(
        page.body.contains(r#"name="back" value="/repos?x=1""#),
        "{}",
        page.body
    );
    let key = fx.get("/auth?key=0000").await;
    assert!(!key.body.contains("name=\"back\""), "{}", key.body);
    assert!(!key.body.contains("key=0000"), "{}", key.body);
    // 未対応の値は拒否する。
    assert_eq!(
        fx.post("/language", &[("language", "xx")]).await.status,
        StatusCode::BAD_REQUEST
    );
    // 明示の選択は Accept-Language より優先される。
    let chosen = format!("{}; scriptura-language-7468=de", fx.cookie);
    let mut req = get("/");
    req.headers_mut()
        .insert(header::COOKIE, chosen.parse().unwrap());
    req.headers_mut()
        .insert(header::ACCEPT_LANGUAGE, "ja".parse().unwrap());
    let de = body_of(fx.app.clone().oneshot(req).await.unwrap()).await;
    assert_eq!(lang_of(&de).as_deref(), Some("de"), "{de}");
    // 「自動」で Cookie を消す（Max-Age=0）。
    let auto = fx.post("/language", &[("language", "auto")]).await;
    let cleared = auto
        .headers
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    assert!(cleared.contains("Max-Age=0"), "{cleared}");
}

// 画面のテーマ: 既定は自動（ブラウザーの設定）。POST /theme（CSRF 必須）で明示の選択を Cookie に保存し、
// `<html data-theme>` で描く。切り替えは下の帯のボタン（現在の選択は aria-pressed）。
#[tokio::test]
async fn theme_follows_explicit_choice_cookie() {
    let fx = Fx::new().await;
    let auto = fx.get("/").await;
    assert!(!auto.body.contains("data-theme="), "{}", auto.body);
    assert!(auto.body.contains("action=\"/theme\""), "{}", auto.body);
    for value in ["auto", "light", "dark"] {
        assert!(
            auto.body
                .contains(&format!("name=\"theme\" value=\"{value}\"")),
            "{value}"
        );
    }
    assert!(
        auto.body
            .contains(r#"name="theme" value="auto" aria-pressed="true""#),
        "{}",
        auto.body
    );
    let bad = fx
        .post_exact("/theme", &[("theme".into(), "dark".into())])
        .await;
    assert_eq!(bad.status, StatusCode::FORBIDDEN);
    let set = fx
        .post("/theme", &[("theme", "dark"), ("back", "/watch")])
        .await;
    assert_eq!(set.status, StatusCode::SEE_OTHER);
    assert_eq!(set.location(), "/watch");
    let cookie = set
        .headers
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(
        cookie.starts_with("scriptura-theme-7468=dark;") && cookie.contains("SameSite=Strict"),
        "{cookie}"
    );
    assert_eq!(
        fx.post("/theme", &[("theme", "dark"), ("back", "//evil.example")])
            .await
            .location(),
        "/"
    );
    for (value, attr) in [
        ("dark", "data-theme=\"dark\""),
        ("light", "data-theme=\"light\""),
    ] {
        let mut req = get("/");
        req.headers_mut().insert(
            header::COOKIE,
            format!("{}; scriptura-theme-7468={value}", fx.cookie)
                .parse()
                .unwrap(),
        );
        let body = fx.raw(req).await.body;
        assert!(body.contains(attr), "{body}");
        assert!(
            body.contains(&format!(
                r#"name="theme" value="{value}" aria-pressed="true""#
            )),
            "{body}"
        );
    }
    // 未対応の値は拒否し、「自動」は Cookie を消す。
    assert_eq!(
        fx.post("/theme", &[("theme", "sepia")]).await.status,
        StatusCode::BAD_REQUEST
    );
    let cleared = fx.post("/theme", &[("theme", "auto")]).await;
    let cleared = cleared
        .headers
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    assert!(cleared.contains("Max-Age=0"), "{cleared}");
    // スタイルは明示の選択をブラウザーの設定より優先する。
    let css = fx.get("/assets/app.css").await.body;
    assert!(css.contains(r#":root[data-theme="dark"]"#), "dark");
    assert!(css.contains(r#":root:not([data-theme="light"])"#), "light");
}

// ---------------------------------------------------------------------------
// 導入の形・時刻の表示・ヘッダーのメニュー・worker 設定の選択肢
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn app_screen_does_not_claim_not_installed_for_non_standalone_builds() {
    let fx = Fx::new().await;
    let r = fx.get("/settings/app").await;
    assert_eq!(r.status, StatusCode::OK);
    // 開発ビルド・プラグイン同梱は「未導入」ではなく中立の表現にし、単独導入の案内は補足にとどめる。
    assert!(!r.body.contains("未導入"), "{}", r.body);
    assert!(r.body.contains("プラグイン／開発ビルド"), "{}", r.body);
    assert!(r.body.contains("単独で導入する場合"), "{}", r.body);
    assert!(r.body.contains("<code>scriptura install</code>"));
}

/// `<time datetime="…">表示</time>` を全部取り出す。
fn time_tags(body: &str) -> Vec<(String, String)> {
    Regex::new(r#"<time datetime="([^"]*)">([^<]*)</time>"#)
        .unwrap()
        .captures_iter(body)
        .map(|c| (c[1].to_string(), c[2].to_string()))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn times_are_shown_in_local_time_without_fractions() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    let key = scriptura::timing::repo_key(Path::new(&root)).unwrap();
    let db = scriptura::maintenance::open_state_db().unwrap();
    scriptura::runlog::record(&db, &sample_run(&key, "unchanged", None)).unwrap();
    drop(db);
    let raw_nanos = Regex::new(r"\d{2}:\d{2}:\d{2}\.\d+").unwrap();
    let pretty = Regex::new(r"\d{4}-\d{2}-\d{2} \d{2}:\d{2}").unwrap();
    // 保守履歴の時刻は整形済みで、ナノ秒つきの UTC をそのまま出さない。
    for path in ["/history"] {
        let r = fx.get(path).await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(!raw_nanos.is_match(&r.body), "{path}: {}", r.body);
        assert!(!r.body.contains("+00:00"), "{path}");
        assert!(pretty.is_match(&r.body), "{path}: {}", r.body);
    }
    // 設定を 1 回変えると履歴ができる。表は秒つきのローカル時刻で、元の値は datetime に残る。
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/worker",
            &worker_pairs(&rev, "opus", "restricted"),
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let page = fx.get("/settings/history").await;
    let tags = time_tags(&page.body);
    assert_eq!(tags.len(), 1, "{}", page.body);
    let (raw, shown) = &tags[0];
    let local = jiff::tz::TimeZone::system()
        .to_datetime(raw.parse::<jiff::Timestamp>().unwrap())
        .strftime("%Y-%m-%d %H:%M:%S")
        .to_string();
    assert_eq!(shown, &local);
    assert!(!page.body.contains(&format!(">{raw}<")));
}

/// 上の帯の 9 項目（この順）。`/watch` の名前は「監視の範囲」。保守履歴の名前は、設定の変更履歴と紛れない。
const NAV: [(&str, &str); 9] = [
    ("/", "ホーム"),
    ("/repos", "リポジトリ"),
    ("/history", "保守履歴"),
    ("/watch", "監視の範囲"),
    ("/settings/documents", "文書"),
    ("/settings/worker", "保守の実行"),
    ("/settings/app", "アプリと更新"),
    ("/doctor", "診断"),
    ("/settings/history", "設定の変更履歴"),
];

/// 上の帯の項目 `(href, 強調されているか)` を並び順のまま取り出す。
fn nav_items(body: &str) -> Vec<(String, bool)> {
    let start = body.find("<nav class=\"main-nav\"").expect("上の帯が無い");
    let nav = &body[start..start + body[start..].find("</nav>").unwrap()];
    Regex::new(r#"<li><a href="([^"]+)" aria-current="(page|false)" title="[^"]+">"#)
        .unwrap()
        .captures_iter(nav)
        .map(|c| (c[1].to_string(), &c[2] == "page"))
        .collect()
}

/// 上の帯が 9 項目をこの順に出し、強調が `current`（無ければ 0 件）だけであること。
fn assert_nav(path: &str, body: &str, current: Option<&str>) {
    let items = nav_items(body);
    let hrefs: Vec<&str> = items.iter().map(|(h, _)| h.as_str()).collect();
    let want: Vec<&str> = NAV.iter().map(|(h, _)| *h).collect();
    assert_eq!(hrefs, want, "{path}");
    // 強調は上の帯の中で 1 つだけ（文書のタブなど、本文の `aria-current` は数えない）。
    if current.is_none() {
        assert_eq!(body.matches("aria-current=\"page\"").count(), 0, "{path}");
    }
    let marked: Vec<&str> = items
        .iter()
        .filter(|(_, on)| *on)
        .map(|(h, _)| h.as_str())
        .collect();
    assert_eq!(marked, current.into_iter().collect::<Vec<_>>(), "{path}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn top_bar_lists_every_destination_and_marks_only_the_current_one() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    let detail = view_path(&root);
    // 名前と並び（見る → 設定 → 点検）。
    let home = fx.get("/").await;
    let nav = &home.body[home.body.find("<nav class=\"main-nav\"").unwrap()..];
    let nav = &nav[..nav.find("</nav>").unwrap()];
    let mut last = 0;
    for (href, name) in NAV {
        let at = nav
            .find(&format!("<a href=\"{href}\" aria-current"))
            .unwrap_or_else(|| panic!("{href}: {nav}"));
        assert!(at >= last, "{href} の並び");
        last = at;
        assert!(
            nav[at..]
                .split("</a>")
                .next()
                .unwrap()
                .ends_with(&format!(">{name}")),
            "{name}"
        );
    }
    // 区分の見出しは一覧の名前として結び付ける。
    for (id, heading) in [
        ("nav-view", "見る"),
        ("nav-settings", "設定"),
        ("nav-check", "点検"),
    ] {
        assert!(
            nav.contains(&format!(
                "<p class=\"nav-heading\" id=\"{id}\">{heading}</p>"
            )),
            "{heading}"
        );
        assert!(
            nav.contains(&format!("<ul class=\"nav-list\" aria-labelledby=\"{id}\">")),
            "{heading}"
        );
    }
    // 上の帯は JS の対象（実行中の更新・View Transitions・更新の入口）にしない。
    for js in ["data-activity", "data-vt", "id=\"updates\""] {
        assert!(!nav.contains(js), "{js}");
    }
    for gone in ["/kinds", "/proposals", "/consent", "/settings/general"] {
        assert!(!nav.contains(gone), "{gone}");
    }
    // 現在地: どの GET 画面でも 9 項目がこの順で、強調は正しい行き先の 1 つだけ。
    let id = {
        for model in ["opus", "haiku"] {
            let rev = fx.revision();
            let r = fx
                .post("/settings/worker", &worker_pairs(&rev, model, "restricted"))
                .await;
            assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
        }
        scriptura::ops::history(&fx.store).unwrap()[0].id.clone()
    };
    let history_entry = format!("/settings/history/{id}");
    for (path, current) in [
        ("/", "/"),
        ("/repos", "/repos"),
        (detail.as_str(), "/repos"),
        ("/history", "/history"),
        ("/watch", "/watch"),
        ("/settings/documents", "/settings/documents"),
        ("/settings/documents?tab=kinds", "/settings/documents"),
        (
            "/settings/documents?tab=kinds&open=agents",
            "/settings/documents",
        ),
        (
            "/settings/documents?tab=kinds&open=new",
            "/settings/documents",
        ),
        ("/settings/worker", "/settings/worker"),
        ("/settings/app", "/settings/app"),
        ("/doctor", "/doctor"),
        ("/settings/history", "/settings/history"),
        (history_entry.as_str(), "/settings/history"),
    ] {
        let r = fx.get(path).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
        assert_nav(path, &r.body, Some(current));
        // 言語の切り替えと、常駐でないときの「終了」は本文の後ろの下の帯にあり、左の列・サブナビは無い。
        let foot = &r.body[r.body.find("<footer class=\"app-foot\"").expect(path)..];
        let foot = &foot[..foot.find("</footer>").unwrap()];
        assert!(foot.contains("data-language-selector"), "{path}");
        assert!(foot.contains("action=\"/language\""), "{path}");
        assert!(foot.contains("action=\"/shutdown\""), "{path}");
        assert!(!foot.contains("data-autosubmit"), "{path}");
        for gone in ["class=\"subnav\"", "class=\"rail"] {
            assert!(!r.body.contains(gone), "{path}: {gone}");
        }
        // 読む順は 上の帯 → 本文 → 下の帯。
        let at = |s: &str| r.body.find(s).unwrap_or_else(|| panic!("{path}: {s}"));
        assert!(at("<header class=\"topbar\"") < at("<main"), "{path}");
        assert!(at("</main>") < at("<footer class=\"app-foot\""), "{path}");
        // 言語の選択欄は 1 つだけ（`formsChanged()` が全フォームを見る）。
        assert_eq!(
            r.body.matches("data-language-selector").count(),
            1,
            "{path}"
        );
    }
    // 保守の実行の確認画面（POST の応答）と、エラー画面は、どの項目も強調しない。
    let r = fx.get("/nope").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_nav("/nope", &r.body, None);
    // 親フォルダーを足すと範囲が広がるので確認画面になる。
    let folder = fx.base.parent().unwrap().to_string_lossy().into_owned();
    let rev = fx.revision();
    let confirm = fx
        .post(
            "/repos/watch/add",
            &[("revision", rev.as_str()), ("path", folder.as_str())],
        )
        .await;
    assert_eq!(confirm.status, StatusCode::OK, "{}", confirm.body);
    assert!(confirm.body.contains("確認してください"));
    assert_nav("confirm", &confirm.body, None);
}

/// 「監視の範囲」は 4 節（フォルダー・除外・ブランチ・Web サイト）で、リポジトリ画面には範囲のフォームが無い。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_screen_has_four_sections_and_repos_only_lists_repositories() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    scriptura::ops::set_excluded(&fx.store, &fx.repo.to_string_lossy(), true, None).unwrap();
    scriptura::ops::set_site(&fx.store, &root, true, None).unwrap();
    let watch = fx.get("/watch").await.body;
    let main = &watch[watch.find("<main").unwrap()..];
    let sections = Regex::new(r#"<section class="panel" id="(watch-[a-z]+)""#).unwrap();
    let ids: Vec<&str> = sections
        .captures_iter(main)
        .map(|c| c.get(1).unwrap().as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "watch-folders",
            "watch-exclude",
            "watch-branches",
            "watch-sites"
        ]
    );
    // 追加・解除のフォームがそろい、どれにも csrf と revision の hidden がある。
    let forms = Regex::new(r#"(?s)<form[^>]*action="(/repos/[^"]+)"[^>]*>(.*?)</form>"#).unwrap();
    let mut actions = Vec::new();
    for c in forms.captures_iter(main) {
        let (action, inner) = (&c[1], &c[2]);
        assert!(inner.contains(r#"name="csrf""#), "{action}");
        assert!(inner.contains(r#"name="revision""#), "{action}");
        actions.push(action.to_string());
    }
    for want in [
        "/repos/watch/add",
        "/repos/watch/remove",
        "/repos/exclude/add",
        "/repos/exclude/remove",
        "/repos/branches",
        "/repos/site/add",
        "/repos/site/remove",
    ] {
        assert!(actions.iter().any(|a| a == want), "{want}: {actions:?}");
    }
    // Web サイトの指定は一覧と、パスを入れて足すフォーム（`from=watch` で戻り先を `/watch` にする）。
    let sites = &watch[at(&watch, r#"id="watch-sites""#)..];
    assert!(sites.contains("<code>"), "{sites}");
    assert_eq!(
        sites.matches(r#"name="from" value="watch""#).count(),
        2,
        "{sites}"
    );
    // リポジトリ画面は一覧だけで、範囲のフォームは無く、「監視の範囲」へのリンクがある。
    let repos = fx.get("/repos").await.body;
    for gone in [
        "/repos/watch/add",
        "/repos/watch/remove",
        "/repos/exclude/add",
        "/repos/exclude/remove",
        "/repos/branches",
        "/repos/site/add",
    ] {
        assert!(!repos.contains(&format!("action=\"{gone}\"")), "{gone}");
    }
    for part in [
        "watch-folders",
        "watch-exclude",
        "watch-branches",
        "watch-sites",
    ] {
        assert!(!repos.contains(&format!("id=\"{part}\"")), "{part}");
    }
    assert!(
        repos.contains(r##"href="/watch#watch-folders""##),
        "{repos}"
    );
    assert!(repos.contains(r#"id="known-repos""#));
}

/// 範囲の操作の戻り先: 既定は `/watch`、詳細から押したら詳細、Web サイトは `from=watch` のときだけ `/watch`。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_changes_return_to_the_watch_screen_unless_pressed_from_the_detail() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    let rev = fx.revision();
    let r = fx
        .post(
            "/repos/branches",
            &[("revision", rev.as_str()), ("branches", "main")],
        )
        .await;
    assert_eq!(r.location(), "/watch?msg=saved", "{}", r.body);
    let rev = fx.revision();
    let r = fx
        .post(
            "/repos/branches",
            &[("revision", rev.as_str()), ("branches", "main")],
        )
        .await;
    assert_eq!(r.location(), "/watch?msg=unchanged", "{}", r.body);
    // 詳細から押した除外は詳細へ戻る。
    let skip = fx.repo.to_string_lossy().into_owned();
    let rev = fx.revision();
    let r = fx
        .post(
            "/repos/exclude/add",
            &[
                ("revision", rev.as_str()),
                ("path", skip.as_str()),
                ("from", "view"),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert!(
        r.location().starts_with("/repos/view?root="),
        "{}",
        r.location()
    );
    // 一覧側（from なし）の除外の解除は確認を挟み、`/watch` へ戻る。
    let rev = fx.revision();
    let r = fx
        .post_confirmed(
            "/repos/exclude/remove",
            &[("revision", rev.as_str()), ("path", skip.as_str())],
        )
        .await;
    assert_eq!(r.location(), "/watch?msg=saved", "{}", r.body);
    // Web サイト: from=watch は /watch、無ければ従来どおり詳細。
    let rev = fx.revision();
    let r = fx
        .post(
            "/repos/site/add",
            &[
                ("revision", rev.as_str()),
                ("path", root.as_str()),
                ("from", "watch"),
            ],
        )
        .await;
    assert_eq!(r.location(), "/watch?msg=saved", "{}", r.body);
    let rev = fx.revision();
    let r = fx
        .post(
            "/repos/site/add",
            &[
                ("revision", rev.as_str()),
                ("path", root.as_str()),
                ("from", "watch"),
            ],
        )
        .await;
    assert_eq!(r.location(), "/watch?msg=unchanged", "{}", r.body);
    assert!(
        fx.get("/watch")
            .await
            .body
            .contains("action=\"/repos/site/remove\"")
    );
    let rev = fx.revision();
    let r = fx
        .post(
            "/repos/site/remove",
            &[
                ("revision", rev.as_str()),
                ("path", root.as_str()),
                ("from", "watch"),
            ],
        )
        .await;
    assert_eq!(r.location(), "/watch?msg=saved", "{}", r.body);
    let rev = fx.revision();
    let r = fx
        .post(
            "/repos/site/add",
            &[("revision", rev.as_str()), ("path", root.as_str())],
        )
        .await;
    assert!(
        r.location().starts_with("/repos/view?root="),
        "{}",
        r.location()
    );
    // 入力が無いときは 400 で何も書かない（エラー画面からも戻れる）。
    let rev = fx.revision();
    let before = fs::read(&fx.store.config_file).unwrap();
    let r = fx
        .post(
            "/repos/site/add",
            &[("revision", rev.as_str()), ("path", " "), ("from", "watch")],
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert_eq!(fs::read(&fx.store.config_file).unwrap(), before);
}

/// 9 つの行き先は見出しの直後に「ここでできること」を 1 行だけ出す。下位ページ・エラーには出さない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_destination_shows_exactly_one_page_lead() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    for (path, lead) in [
        ("/", "いまの状態を確認し、次にやることへ進みます。"),
        (
            "/repos",
            "監視の範囲にあるリポジトリの状態を確認し、今すぐ保守できます。",
        ),
        ("/history", "保守の結果を日時順に確認します。"),
        (
            "/watch",
            "保守の対象にするフォルダー・除外・ブランチ・Web サイト指定を決めます。",
        ),
        (
            "/settings/documents",
            "保守する文書の種類と、共通の設定を決めます。",
        ),
        (
            "/settings/worker",
            "保守に使うモデル・思考の深さ・期限・権限を決めます。",
        ),
        (
            "/settings/app",
            "版・自動更新・トレイの自動起動を確認します。",
        ),
        ("/doctor", "導入と設定が正しいかを点検します。"),
        ("/settings/history", "過去の設定を確認して、戻します。"),
    ] {
        let body = fx.get(path).await.body;
        assert_eq!(body.matches("class=\"page-lead\"").count(), 1, "{path}");
        assert!(
            body.contains(&format!("<p class=\"page-lead\">{lead}</p>")),
            "{path}"
        );
        // 見出し（h1 を含む .heading）の後ろにある。
        assert!(
            at(&body, "</h1>") < at(&body, "class=\"page-lead\""),
            "{path}"
        );
    }
    let detail = fx.get(&view_path(&root)).await.body;
    assert_eq!(detail.matches("class=\"page-lead\"").count(), 0);
    assert_eq!(
        fx.get("/nope")
            .await
            .body
            .matches("class=\"page-lead\"")
            .count(),
        0
    );
}

/// ホームの「次にやること」: 条件ごとの項目とリンク先。診断は常設リンクだけで、診断そのものは走らせない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn home_next_actions_follow_the_state_and_link_to_the_fix() {
    let fx = Fx::new().await;
    let next = |body: &str| -> String {
        let from = at(body, r#"id="home-next""#);
        body[from..from + body[from..].find("</section>").unwrap()].to_string()
    };
    // 監視フォルダーが 0 件。
    let n = next(&fx.get("/").await.body);
    assert!(n.contains("data-next-status"), "{n}");
    assert!(
        n.contains(r#"<li><a href="/watch">監視フォルダーを追加する"#),
        "{n}"
    );
    assert!(!n.contains("対応が必要なことはありません"), "{n}");
    assert!(n.contains(r#"href="/doctor""#), "{n}");
    // 問題が無い。
    let root = fx.enable(&fx.repo).await;
    let n = next(&fx.get("/").await.body);
    assert!(n.contains("対応が必要なことはありません"), "{n}");
    // 診断の失敗は、表示の後に JS が /doctor の結果（data-doctor-ok）を見て足す。
    assert!(n.contains("data-doctor-check"), "{n}");
    assert!(n.contains("data-next-none"), "{n}");
    // 診断の失敗の読み上げは、項目の有無に関係なく最初からある空の live region が受ける。
    let live = r#"<p class="visually-hidden" role="status" data-next-status></p>"#;
    assert!(n.contains(live), "{n}");
    assert!(!n.contains(r#"role="status" data-next-none"#), "{n}");
    let js = fx.get("/assets/app.js").await.body;
    assert!(js.contains("[data-next-status]"));
    let doctor = fx.get("/doctor").await.body;
    assert!(doctor.contains(r#"data-doctor-ok="true""#), "{doctor}");
    // SAFETY: Fx が LOCK を持つ間だけ環境変数を変える（Fx::new が毎回消す）。
    unsafe { env::set_var("HOOK_STUB_AUTH_EXIT", "1") };
    let doctor = fx.get("/doctor").await.body;
    unsafe { env::remove_var("HOOK_STUB_AUTH_EXIT") };
    assert!(doctor.contains(r#"data-doctor-ok="false""#), "{doctor}");
    assert!(!n.contains("<ol"), "{n}");
    assert!(n.contains(r#"href="/doctor""#), "{n}");
    // 最新の保守が失敗したリポジトリは、その詳細へ。
    let key = scriptura::timing::repo_key(Path::new(&root)).unwrap();
    let db = scriptura::maintenance::open_state_db().unwrap();
    scriptura::runlog::record(
        &db,
        &sample_run(&key, "failed", Some("理由: push が拒否されました")),
    )
    .unwrap();
    drop(db);
    let n = next(&fx.get("/").await.body);
    assert!(n.contains(r#"<li><a href="/repos/view?root="#), "{n}");
    assert!(n.contains("の最新の保守が失敗しました"), "{n}");
    assert!(!n.contains("対応が必要なことはありません"), "{n}");
    // 見つからない監視フォルダー。
    let missing = fx
        .base
        .join("missing-folder")
        .to_string_lossy()
        .into_owned();
    scriptura::ops::edit(&fx.store, None, |c| {
        c.watch.folders.push(missing.clone());
        Ok(())
    })
    .unwrap();
    let n = next(&fx.get("/").await.body);
    assert!(
        n.contains(r##"<li><a href="/watch#watch-folders">監視フォルダーが見つかりません"##),
        "{n}"
    );
    // bypass の警告は「保守の実行」へ。
    scriptura::ops::edit(&fx.store, None, |c| {
        c.worker.permission = config::Permission::Bypass;
        Ok(())
    })
    .unwrap();
    let n = next(&fx.get("/").await.body);
    assert!(n.contains(r#"<li><a href="/settings/worker">"#), "{n}");
    // 壊れた設定は変更履歴へ（ほかの項目は出さない）。
    fs::write(&fx.store.config_file, "this is = not [valid toml").unwrap();
    let n = next(&fx.get("/").await.body);
    assert!(n.contains(r#"<li><a href="/settings/history">"#), "{n}");
    assert_eq!(n.matches("<li>").count(), 1, "{n}");
    assert!(!n.contains("data-doctor-check"), "{n}");
    // 旧形式は設定の保存で新形式になる。
    let legacy = format!(
        "schema = 3\n[[repository]]\nroot = '{}'\n[enrollment]\npolicy = 'all'\n",
        fx.repo.to_string_lossy()
    );
    fs::write(&fx.store.config_file, legacy).unwrap();
    let n = next(&fx.get("/").await.body);
    assert!(n.contains(r#"<li><a href="/settings/documents">"#), "{n}");
}

/// ホームだけが実行中の部品を持ち、`/activity` の断片に上の帯は入らない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn home_keeps_the_activity_hooks_and_the_fragment_has_no_nav() {
    let fx = Fx::new().await;
    let home = fx.get("/").await.body;
    for hook in ["data-activity", "data-activity-body", "data-activity-runs"] {
        assert!(home.contains(hook), "{hook}");
    }
    let nav = &home[home.find("<nav class=\"main-nav\"").unwrap()..];
    let nav = &nav[..nav.find("</nav>").unwrap()];
    assert!(!nav.contains("data-activity"), "{nav}");
    for url in ["/activity", "/activity?runs=1"] {
        let r = fx.get(url).await;
        assert_eq!(r.status, StatusCode::OK, "{url}");
        for gone in [
            "class=\"topbar",
            "<nav",
            "<footer",
            "data-language-selector",
            "page-lead",
        ] {
            assert!(!r.body.contains(gone), "{url}: {gone}");
        }
    }
}

fn option_values(body: &str, name: &str) -> Vec<(String, bool)> {
    let start = body.find(&format!("<select name=\"{name}\"")).unwrap();
    let block = &body[start..start + body[start..].find("</select>").unwrap()];
    Regex::new(r#"<option value="([^"]*)"( selected)?>"#)
        .unwrap()
        .captures_iter(block)
        .map(|c| (c[1].to_string(), c.get(2).is_some()))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_model_and_effort_are_selects_with_server_side_checks() {
    let fx = Fx::new().await;
    let page = fx.get("/settings/worker").await;
    assert!(!page.body.contains("<input name=\"model\""));
    assert!(!page.body.contains("<input name=\"effort\""));
    let models = option_values(&page.body, "model");
    let ids: Vec<&str> = models.iter().map(|(v, _)| v.as_str()).collect();
    assert_eq!(
        ids,
        [
            "opus",
            "sonnet",
            "haiku",
            "fable",
            "claude-opus-5-6",
            "claude-sonnet-5-6",
            "claude-haiku-5-5",
            "claude-fable-5-2"
        ]
    );
    assert_eq!(models.iter().filter(|(_, s)| *s).count(), 1);
    assert!(models.iter().any(|(v, s)| v == "claude-sonnet-5-6" && *s));
    let efforts = option_values(&page.body, "effort");
    let ids: Vec<&str> = efforts.iter().map(|(v, _)| v.as_str()).collect();
    assert_eq!(ids, ["low", "medium", "high", "xhigh", "max"]);
    assert!(efforts.iter().any(|(v, s)| v == "medium" && *s));
    // 一覧にない値は、新たには保存できない（1 文字違い・改ざん）。設定は変わらない。
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/worker",
            &worker_pairs(&rev, "claude-sonnet-5-4", "restricted"),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert!(r.body.contains("モデルは一覧から選んでください"));
    let mut pairs = worker_pairs(&rev, "claude-sonnet-5-6", "restricted");
    pairs.iter_mut().for_each(|(k, v)| {
        if *k == "effort" {
            *v = "hgih";
        }
    });
    let r = fx.post("/settings/worker", &pairs).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert!(r.body.contains("effort は一覧から選んでください"));
    assert!(!fx.store.config_file.exists());
    // 表の値は保存できる。
    pairs.iter_mut().for_each(|(k, v)| {
        if *k == "effort" {
            *v = "xhigh";
        }
    });
    let r = fx.post("/settings/worker", &pairs).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().worker.effort, "xhigh");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_values_outside_the_lists_are_kept_not_rejected() {
    let fx = Fx::new().await;
    // 設定ファイルへ直接、一覧にない値を置く（旧版・手編集で入った値）。
    let mut c = Config::default();
    c.worker.model = "my-custom-model".into();
    c.worker.effort = "ultra".into();
    config::save_to(&fx.store.config_file, &c).unwrap();
    let page = fx.get("/settings/worker").await;
    assert_eq!(page.status, StatusCode::OK);
    let models = option_values(&page.body, "model");
    assert_eq!(
        models.last().unwrap(),
        &("my-custom-model".to_string(), true)
    );
    assert!(page.body.contains("my-custom-model（一覧にない値）"));
    let efforts = option_values(&page.body, "effort");
    assert_eq!(efforts.last().unwrap(), &("ultra".to_string(), true));
    assert!(page.body.contains("ultra（一覧にない値）"));
    // 画面のまま（現在値を選んだまま）保存しても拒否されず、値は壊れない。別の項目だけ変えられる。
    let rev = fx.revision();
    let mut pairs = vec![
        ("revision", rev.as_str()),
        ("model", "my-custom-model"),
        ("effort", "ultra"),
        ("timeout_secs", "900"),
        ("permission", "restricted"),
        ("claude_path", ""),
    ];
    let r = fx.post("/settings/worker", &pairs).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let w = fx.config().worker;
    assert_eq!(
        (w.model.as_str(), w.effort.as_str(), w.timeout_secs),
        ("my-custom-model", "ultra", 900)
    );
    // ほかの未知の値への変更は拒否する。
    let rev = fx.revision();
    pairs[0].1 = rev.as_str();
    pairs[1].1 = "my-custom-model2";
    assert_eq!(
        fx.post("/settings/worker", &pairs).await.status,
        StatusCode::BAD_REQUEST
    );
}

/// 1 回だけ応答するローカルのスタブ（実在の API には繋がない）。受け取った要求を返す。
fn models_stub(status: &str, payload: String) -> (String, std::thread::JoinHandle<String>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://{}/v1/models?limit=100",
        listener.local_addr().unwrap()
    );
    let status = status.to_string();
    let handle = std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().unwrap();
        let mut buf = vec![0u8; 4096];
        let n = conn.read(&mut buf).unwrap();
        let request = String::from_utf8_lossy(&buf[..n]).into_owned();
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        conn.write_all(response.as_bytes()).unwrap();
        request
    });
    (url, handle)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_list_refresh_is_explicit_keyed_by_environment_and_never_shows_the_key() {
    let fx = Fx::new().await;
    const KEY: &str = "sk-ant-SENTINELREFRESHKEY0001";
    // 画面を開いても通信しない・状態フォルダーも作らない（キーが無い状態）。
    let page = fx.get("/settings/worker").await;
    assert!(
        page.body.contains("ANTHROPIC_API_KEY が無い"),
        "{}",
        page.body
    );
    assert!(page.body.contains("form=\"models-refresh\" disabled>"));
    assert!(!fx.base.join("state").exists());
    // キーが無いと、更新は通信せず理由だけを返す。
    let r = fx.post("/settings/worker/models", &[]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/settings/worker?msg=models_nokey");
    let page = fx.get(&r.location()).await;
    assert!(page.body.contains("一覧は取得しませんでした"));
    // CSRF の無い更新は拒否される（他の POST と同じ保護）。
    let r = fx.post_exact("/settings/worker/models", &[]).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    // キーがあるとボタンが有効になる（値は表示しない）。取得はスタブへ。
    unsafe { env::set_var("ANTHROPIC_API_KEY", KEY) };
    let (url, handle) = models_stub(
        "200 OK",
        serde_json::json!({"data": [
            {"id": "claude-zeta-9", "display_name": "Zeta <b>9</b>", "created_at": "2026-05-01T00:00:00Z"},
            {"id": "claude-alpha-1", "display_name": "Alpha 1", "created_at": "2026-01-01T00:00:00Z"},
            {"id": "claude-embed-3", "display_name": "E", "created_at": "2026-06-01T00:00:00Z"},
            {"id": "claude-opus-latest", "display_name": "L", "created_at": "2026-06-02T00:00:00Z"},
            {"id": "gpt-5", "display_name": "G", "created_at": "2026-06-03T00:00:00Z"}
        ]})
        .to_string(),
    );
    ui::models::set_endpoint_for_tests(Some(url));
    let page = fx.get("/settings/worker").await;
    assert!(page.body.contains("ANTHROPIC_API_KEY があるため"));
    assert!(!page.body.contains("form=\"models-refresh\" disabled>"));
    assert!(!page.body.contains(KEY));
    let r = fx.post("/settings/worker/models", &[]).await;
    assert_eq!(
        r.location(),
        "/settings/worker?msg=models_updated",
        "{}",
        r.body
    );
    let request = handle.join().unwrap().to_ascii_lowercase();
    assert!(request.contains(&format!("x-api-key: {}", KEY.to_ascii_lowercase())));
    assert!(request.contains("anthropic-version: 2023-06-01"));
    let page = fx.get(&r.location()).await;
    assert!(page.body.contains("モデル一覧を更新しました"));
    let models = option_values(&page.body, "model");
    let ids: Vec<&str> = models.iter().map(|(v, _)| v.as_str()).collect();
    // 固定の一覧の後に、絞り込み・新しい順の取得結果（表示名は併記し、HTML はエスケープされる）。
    assert_eq!(ids[8..], ["claude-zeta-9", "claude-alpha-1"], "{ids:?}");
    assert!(page.body.contains("claude-zeta-9 (Zeta "));
    assert!(!page.body.contains("<b>9</b>"));
    assert!(!page.body.contains(KEY));
    // 取得した ID は保存できる（キャッシュ + 固定表に照らす）。
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/worker",
            &worker_pairs(&rev, "claude-zeta-9", "restricted"),
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().worker.model, "claude-zeta-9");
    // 失敗（HTTP 401）では、取得済みの一覧を保ち、キーも本文も出さない。
    let (url, handle) = models_stub("401 Unauthorized", "{\"error\":\"bad\"}".into());
    ui::models::set_endpoint_for_tests(Some(url));
    let r = fx.post("/settings/worker/models", &[]).await;
    assert_eq!(r.location(), "/settings/worker?msg=models_failed");
    handle.join().unwrap();
    let page = fx.get(&r.location()).await;
    assert!(page.body.contains("取得できませんでした"));
    assert!(!page.body.contains(KEY));
    assert!(
        option_values(&page.body, "model")
            .iter()
            .any(|(v, _)| v == "claude-alpha-1")
    );
    ui::models::set_endpoint_for_tests(None);
    unsafe { env::remove_var("ANTHROPIC_API_KEY") };
}

// ---------------------------------------------------------------------------
// アプリの更新パネル・トレイの「更新を確認」の移動先
// ---------------------------------------------------------------------------

/// `/auth?next=` は許可リストの名前だけを受け付け、URL・パスは受け取らない（オープンリダイレクトを作らない）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auth_next_is_an_allow_list_of_names_not_urls() {
    let fx = Fx::new().await;
    let state = AppState::new(fx.store.clone(), PORT).0;
    let app = ui::router(state.clone());
    for (next, expected) in [
        ("&next=updates", "/settings/app?check_updates=1#updates"),
        ("&next=updated", "/settings/app#updates"),
        ("&next=Updated", "/"),
        ("", "/"),
        ("&next=unknown", "/"),
        ("&next=https%3A%2F%2Fevil.example%2F", "/"),
        ("&next=%2F%2Fevil.example", "/"),
        ("&next=%2Frepos", "/"),
        ("&next=Updates", "/"),
    ] {
        let key = state.issue_key();
        let res = app
            .clone()
            .oneshot(get(&format!("/auth?key={key}{next}")))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::SEE_OTHER, "{next}");
        assert_eq!(res.headers()[header::LOCATION], expected, "{next}");
        assert!(res.headers().contains_key(header::SET_COOKIE), "{next}");
    }
}

/// 更新の確認・インストール・設定の POST は、他の POST と同じ保護（Host・Origin・Cookie・CSRF）を通る。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_posts_go_through_the_guard() {
    let fx = Fx::new().await;
    for path in ["/updates/check", "/updates/install", "/updates/settings"] {
        let form = |csrf: &str| {
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("csrf", csrf)
                .finish()
        };
        let post = |host: &str, origin: Option<&str>, cookie: Option<&str>, csrf: &str| {
            let mut b = Request::post(path)
                .header(header::HOST, host)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
            if let Some(origin) = origin {
                b = b.header(header::ORIGIN, origin);
            }
            if let Some(cookie) = cookie {
                b = b.header(header::COOKIE, cookie);
            }
            b.body(Body::from(form(csrf))).unwrap()
        };
        let good_csrf = fx.csrf.clone();
        let cases = [
            // Cookie なし・CSRF 違い・Origin 違い・Host 違い・Origin なし（Sec-Fetch-Site もなし）。
            (post(HOST, Some(ORIGIN), None, &good_csrf), 401),
            (
                post(HOST, Some(ORIGIN), Some(&fx.cookie), &"0".repeat(64)),
                403,
            ),
            (
                post(
                    HOST,
                    Some("http://evil.example"),
                    Some(&fx.cookie),
                    &good_csrf,
                ),
                403,
            ),
            (
                post(
                    "evil.example:7468",
                    Some(ORIGIN),
                    Some(&fx.cookie),
                    &good_csrf,
                ),
                403,
            ),
            (post(HOST, None, Some(&fx.cookie), &good_csrf), 403),
        ];
        for (req, expected) in cases {
            let r = fx.raw(req).await;
            assert_eq!(r.status.as_u16(), expected, "{path}: {}", r.body);
        }
        // GET は経路が無い（POST 専用）。
        assert_eq!(
            fx.get(path).await.status,
            StatusCode::METHOD_NOT_ALLOWED,
            "{path}"
        );
    }
    // 拒否では何も作られない。
    assert!(!fx.base.join("state").exists());
}

/// Setup 版ではない（このテストの実行ファイルは Velopack 管理外）とき、「アプリ」画面は注意の文だけを出し、確認・
/// インストール・設定は何もせずに `supported: false` を返す（状態フォルダーにも触れない）。更新パネルは概要には無い。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_panel_is_unsupported_outside_setup_and_touches_no_state() {
    let fx = Fx::new().await;
    let overview = fx.get("/").await;
    assert_eq!(overview.status, StatusCode::OK);
    for gone in ["id=\"updates\"", "data-updates", "設定の状態"] {
        assert!(!overview.body.contains(gone), "{gone}");
    }
    let page = fx.get("/settings/app").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains(r#"id="updates""#), "{}", page.body);
    assert!(
        page.body.contains("Setup 版でのみ使えます"),
        "{}",
        page.body
    );
    for absent in ["data-update-check", "data-update-install", "tray_autostart"] {
        assert!(!page.body.contains(absent), "{absent}");
    }
    // 概要の閲覧は状態フォルダーを作らない（JS・CSS は同梱の静的ファイルだけ）。
    assert!(!fx.base.join("state").exists());
    let js = fx.get("/assets/app.js").await.body;
    assert!(js.contains("data-updates"));
    // 更新のインストールの確認は、ブラウザー標準の確認ではなく画面の中のダイアログで行う。
    assert!(!js.contains("window.confirm"), "native confirm is not used");
    assert!(js.contains("showModal"));

    let json_post = |path: &'static str| {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("csrf", &fx.csrf)
            .finish();
        Request::post(path)
            .header(header::HOST, HOST)
            .header(header::ORIGIN, ORIGIN)
            .header(header::COOKIE, &fx.cookie)
            .header(header::ACCEPT, "application/json")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };
    for path in ["/updates/check", "/updates/install"] {
        let r = fx.raw(json_post(path)).await;
        assert_eq!(r.status, StatusCode::OK, "{path}: {}", r.body);
        assert!(
            r.headers[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("application/json")
        );
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["status"], "unsupported", "{path}");
        if path == "/updates/check" {
            assert_eq!(v["supported"], false);
            assert_eq!(v["available"], false);
        }
        assert!(
            v["message"].as_str().unwrap().contains("Setup 版"),
            "{path}"
        );
        // 内部の情報（更新元・パス・環境）を出さない。
        for forbidden in ["http", "state", "\\", "SCRIPTURA"] {
            assert!(!r.body.contains(forbidden), "{path}: {forbidden}");
        }
    }
    // JavaScript が無い環境のフォーム送信は、同じ結果を HTML の画面で返す。
    let r = fx.post("/updates/check", &[]).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("Setup 版でのみ使えます"), "{}", r.body);
    assert!(r.body.contains(r#"href="/settings/app#updates""#));
    let r = fx.post("/updates/install", &[]).await;
    assert_eq!(r.status, StatusCode::OK);
    // 設定の保存は拒否する（Setup 版の設定だけ）。
    let r = fx.post("/updates/settings", &[("auto_update", "1")]).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert!(
        r.body.contains(r#"href="/settings/app#updates""#),
        "{}",
        r.body
    );
    assert!(!fx.base.join("state").exists());
    // インストールの要求は、サーバーを止めない（非対応のときは shutdown を通知しない）。
    assert_eq!(fx.get("/").await.status, StatusCode::OK);
}

// ---------------------------------------------------------------------------
// 更新のインストール後の自動ログイン（引き継ぎ鍵）
// ---------------------------------------------------------------------------

fn handoff_file(fx: &Fx) -> PathBuf {
    fx.store.state_dir.join("ui-handoff.json")
}

/// 鍵の SHA-256（16 進小文字）。引き継ぎのファイルに載る値。
fn key_digest(key: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(key.as_bytes());
    scriptura::maintenance::hex_lower(&h.finalize())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// 常駐の状態で画面へ入り、`fx` の画面をそれに差し替える（`update_install` が常駐で再起動する経路を通すため）。
async fn login_as_resident(fx: &mut Fx) -> AppState {
    let (state, key) = AppState::new(fx.store.clone(), PORT);
    state.set_resident();
    fx.app = ui::router(state.clone());
    let r = fx.raw(get(&format!("/auth?key={key}"))).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    fx.cookie = r.headers[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let page = fx.get("/").await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    fx.csrf = Regex::new(r#"name="csrf" value="([0-9a-f]{64})""#)
        .unwrap()
        .captures(&page.body)
        .unwrap()[1]
        .to_string();
    state
}

/// JSON（fetch と同じ Accept）で「更新をインストール」を送る。更新器へは触れず、結果は環境変数の差し替え口で決める。
async fn install_json(fx: &Fx, outcome: &str) -> (Resp, serde_json::Value) {
    // SAFETY: テストは LOCK で直列化している。
    unsafe { env::set_var("SCRIPTURA_TEST_PANEL_INSTALL", outcome) };
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("csrf", &fx.csrf)
        .finish();
    let req = Request::post("/updates/install")
        .header(header::HOST, HOST)
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, &fx.cookie)
        .header(header::ACCEPT, "application/json")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(body))
        .unwrap();
    let r = fx.raw(req).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let v = serde_json::from_str(&r.body).unwrap();
    (r, v)
}

/// 新しい版の常駐（同じ状態フォルダー）。起動時に引き継ぎのファイルを読む。
fn restarted(fx: &Fx) -> (AppState, Router) {
    let (state, _startup_key) = AppState::new(fx.store.clone(), PORT);
    state.set_resident();
    state.adopt_handoff();
    let app = ui::router(state.clone());
    (state, app)
}

async fn auth_status(app: &Router, query: &str) -> (StatusCode, String) {
    let res = app
        .clone()
        .oneshot(get(&format!("/auth?{query}")))
        .await
        .unwrap();
    let location = res
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    (res.status(), location)
}

/// 常駐で適用に進んだときだけ引き継ぎ鍵を返し、新しい版が起動時に引き継いで一度だけ画面へ入れる。
/// ディスクにあるのは鍵のハッシュだけで、起動時に読んだら消え、トレイの鍵とは互いに無効化しない。
#[cfg(any(windows, target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_install_hands_a_one_time_key_to_the_restarted_version() {
    let mut fx = Fx::new().await;
    fs::create_dir_all(&fx.store.state_dir).unwrap();
    login_as_resident(&mut fx).await;
    let (r, v) = install_json(&fx, "applying").await;
    assert_eq!(v["status"], "applying");
    assert_eq!(v["restarts"], true);
    assert_eq!(r.headers[header::CACHE_CONTROL], "no-store");
    let key = v["handoff_key"].as_str().unwrap().to_string();
    assert!(key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()));
    // ディスクにあるのはハッシュ・ポート・期限だけ。鍵・セッション・CSRF は載らない。
    let text = fs::read_to_string(handoff_file(&fx)).unwrap();
    assert!(!text.contains(&key), "{text}");
    assert!(
        !text.contains(&fx.csrf) && !text.contains(&fx.cookie),
        "{text}"
    );
    let file: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(file["sha256"], key_digest(&key));
    assert_eq!(file["port"], PORT);
    assert_eq!(
        file["expires_at"].as_u64().unwrap() - file["issued_at"].as_u64().unwrap(),
        600
    );
    // 状態フォルダーにはほかに何も残さない（一時ファイルなど）。
    let names: Vec<_> = fs::read_dir(&fx.store.state_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["ui-handoff.json"]);

    // 新しい版の起動: ファイルは読んだ時点で消える。
    let (state, app) = restarted(&fx);
    assert!(!handoff_file(&fx).exists());
    // トレイの鍵（別の枠）を先に発行しても、引き継ぎは無効にならない。
    let tray_key = state.issue_key();
    // 違う鍵は拒否され、引き継ぎを消費しない。
    let (status, _) = auth_status(&app, &format!("key={}", "0".repeat(64))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, location) = auth_status(&app, &format!("key={key}&next=updated")).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(location, "/settings/app#updates");
    // 一度だけ。
    let (status, _) = auth_status(&app, &format!("key={key}&next=updated")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // 引き継ぎの交換は、トレイの鍵を消費しない。
    let (status, location) = auth_status(&app, &format!("key={tray_key}")).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(location, "/");
}

/// 引き継ぎのファイルが無効なら使えない。どの場合も、起動時に読んだ時点でファイルは消える。
#[cfg(any(windows, target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_handoff_files_are_deleted_and_never_log_in() {
    let fx = Fx::new().await;
    fs::create_dir_all(&fx.store.state_dir).unwrap();
    let key = "ab".repeat(32);
    let now = unix_now();
    let record = |sha: &str, port: u16, issued: u64, expires: u64| {
        serde_json::json!({"sha256": sha, "port": port, "issued_at": issued, "expires_at": expires})
            .to_string()
    };
    let sha = key_digest(&key);
    let cases = [
        ("expired", record(&sha, PORT, now - 700, now - 100)),
        ("port mismatch", record(&sha, PORT + 1, now, now + 600)),
        (
            "issued in the future",
            record(&sha, PORT, now + 1000, now + 1600),
        ),
        ("window too long", record(&sha, PORT, now, now + 3600)),
        ("not a digest", record("zz", PORT, now, now + 600)),
        ("broken", "{".to_string()),
        (
            "unknown field",
            format!(
                r#"{{"sha256":"{sha}","port":{PORT},"issued_at":{now},"expires_at":{},"extra":1}}"#,
                now + 600
            ),
        ),
    ];
    for (label, content) in cases {
        fs::write(handoff_file(&fx), content).unwrap();
        let (_, app) = restarted(&fx);
        assert!(!handoff_file(&fx).exists(), "{label}: file must be deleted");
        let (status, _) = auth_status(&app, &format!("key={key}&next=updated")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{label}");
    }
    // 対照: 有効なファイルなら入れる。
    fs::write(handoff_file(&fx), record(&sha, PORT, now, now + 600)).unwrap();
    let (_, app) = restarted(&fx);
    let (status, _) = auth_status(&app, &format!("key={key}")).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    // 起動後に期限が過ぎたら使えない（残り 1 秒のファイルを、期限の後に使う）。
    let soon = unix_now();
    fs::write(handoff_file(&fx), record(&sha, PORT, soon - 599, soon + 1)).unwrap();
    let (_, app) = restarted(&fx);
    tokio::time::sleep(Duration::from_millis(2200)).await;
    let (status, _) = auth_status(&app, &format!("key={key}")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// 適用に進まなかったとき（busy・失敗・署名の不一致）は、鍵もファイルも残さない。HTML のフォーム送信（JSON でない）、
/// 状態フォルダーが無い（書けない）ときも鍵を返さない。
#[cfg(any(windows, target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_install_leaves_no_handoff_unless_it_applies() {
    let mut fx = Fx::new().await;
    fs::create_dir_all(&fx.store.state_dir).unwrap();
    login_as_resident(&mut fx).await;
    for outcome in ["busy", "failed", "untrusted"] {
        let (_, v) = install_json(&fx, outcome).await;
        assert_ne!(v["status"], "applying", "{outcome}");
        assert_eq!(v["restarts"], false, "{outcome}");
        assert!(v.get("handoff_key").is_none(), "{outcome}: {v}");
        assert!(!handoff_file(&fx).exists(), "{outcome}");
    }
    // JSON でない送信（JavaScript が無い環境）は、鍵を受け取る側が無いので書かない。
    // SAFETY: テストは LOCK で直列化している。
    unsafe { env::set_var("SCRIPTURA_TEST_PANEL_INSTALL", "applying") };
    let r = fx.post("/updates/install", &[]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(!handoff_file(&fx).exists());
    // 状態フォルダーが無ければ作らず、鍵も返さない（従来のトレイから開き直す案内）。
    // （上の適用で前の画面の排他は下りないので、新しい画面の状態で送る。）
    fs::remove_dir_all(&fx.store.state_dir).unwrap();
    login_as_resident(&mut fx).await;
    let (_, v) = install_json(&fx, "applying").await;
    assert_eq!(v["status"], "applying");
    assert_eq!(v["restarts"], true);
    assert!(v.get("handoff_key").is_none(), "{v}");
    assert!(!fx.store.state_dir.exists());
}

/// 並行の要求を作るため、画面（Router の複製）から JSON で「更新をインストール」を送る。
async fn install_request(app: Router, cookie: String, csrf: String) -> serde_json::Value {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("csrf", &csrf)
        .finish();
    let req = Request::post("/updates/install")
        .header(header::HOST, HOST)
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, cookie)
        .header(header::ACCEPT, "application/json")
        .header(header::ACCEPT_LANGUAGE, "ja")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(body))
        .unwrap();
    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

/// 保持の印（`SCRIPTURA_TEST_PANEL_INSTALL_HOLD`）のファイルができるまで、差し替えの更新器は結果を返さない。
fn hold_install(outcome: &str, hold: &Path) {
    // SAFETY: テストは LOCK で直列化している。
    unsafe {
        env::set_var("SCRIPTURA_TEST_PANEL_INSTALL", outcome);
        env::set_var("SCRIPTURA_TEST_PANEL_INSTALL_HOLD", hold);
    }
}

/// 差し替えの更新器が保持の入口に着いた印。固定の待ち時間ではなく、これで「進行中」を知る。
fn reached(hold: &Path) -> PathBuf {
    let mut name = hold.as_os_str().to_owned();
    name.push(".reached");
    PathBuf::from(name)
}

/// `path` ができる（または消える）まで待つ。
async fn wait_for(path: &Path, exists: bool) {
    // 負荷が高いときでも誤って落ちないよう、30 秒まで待つ。
    for _ in 0..1500 {
        if path.exists() == exists {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{} が {exists} にならない", path.display());
}

/// 二重のインストール: 進行中の間に来た後の要求は鍵を発行せず busy を返し、先の引き継ぎのファイルを上書き・削除しない。
/// 先の要求が適用に進めば、排他は再起動まで下ろさない。
#[cfg(any(windows, target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_install_does_not_touch_the_first_installs_handoff() {
    let mut fx = Fx::new().await;
    fs::create_dir_all(&fx.store.state_dir).unwrap();
    login_as_resident(&mut fx).await;
    let hold = fx.base.join("hold-first");
    hold_install("applying", &hold);
    let first = tokio::spawn(install_request(
        fx.app.clone(),
        fx.cookie.clone(),
        fx.csrf.clone(),
    ));
    wait_for(&handoff_file(&fx), true).await;
    let written = fs::read_to_string(handoff_file(&fx)).unwrap();
    // 先の要求が進行中のところへ、後の要求が来る。
    let second = install_request(fx.app.clone(), fx.cookie.clone(), fx.csrf.clone()).await;
    assert_eq!(second["status"], "busy", "{second}");
    assert!(second.get("handoff_key").is_none(), "{second}");
    assert_eq!(
        fs::read_to_string(handoff_file(&fx)).unwrap(),
        written,
        "後の要求が先のファイルを書き換えた"
    );
    // 先の要求が終わる。鍵は、残っているファイルのハッシュと一致する。
    fs::write(&hold, "").unwrap();
    let first = first.await.unwrap();
    assert_eq!(first["status"], "applying", "{first}");
    let key = first["handoff_key"].as_str().unwrap();
    let file: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(handoff_file(&fx)).unwrap()).unwrap();
    assert_eq!(file["sha256"], key_digest(key));
    // 適用に進んだ後は、再起動まで排他を下ろさない（別の要求は busy。非適用の結果での解放は別のテストが確かめる）。
    let third = install_request(fx.app.clone(), fx.cookie.clone(), fx.csrf.clone()).await;
    assert_eq!(third["status"], "busy", "{third}");
}

/// 更新のインストール中は「今すぐ保守」を受け付けない。適用に進んだ後（再起動待ち）も印は下りない。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn install_in_progress_blocks_run_now_even_after_applying() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    let hold = fx.base.join("hold-run-now");
    hold_install("applying", &hold);
    let install = tokio::spawn(install_request(
        fx.app.clone(),
        fx.cookie.clone(),
        fx.csrf.clone(),
    ));
    wait_for(&reached(&hold), true).await;
    // インストールの進行中。
    run_now_is_refused_while_installing(&fx, &root).await;
    // 適用に進んだ後も、再起動までは受け付けない。
    fs::write(&hold, "").unwrap();
    let done = install.await.unwrap();
    assert_eq!(done["status"], "applying", "{done}");
    run_now_is_refused_while_installing(&fx, &root).await;
}

/// 適用の依頼の最中に接続が切れて（応答の future が捨てられて）も、適用に進んだ時点で終了の通知は出ている。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_is_requested_even_if_the_install_request_is_dropped_while_applying() {
    let mut fx = Fx::new().await;
    let state = login_as_resident(&mut fx).await;
    let hold = fx.base.join("hold-dropped");
    hold_install("applying", &hold);
    let request = tokio::spawn(install_request(
        fx.app.clone(),
        fx.cookie.clone(),
        fx.csrf.clone(),
    ));
    wait_for(&reached(&hold), true).await;
    // 適用の依頼の最中に接続が切れる。
    request.abort();
    let _ = request.await;
    fs::write(&hold, "").unwrap();
    tokio::time::timeout(Duration::from_secs(10), state.shutdown_requested())
        .await
        .expect("接続が切れた後でも、適用に進んだら終了の通知が出る");
}

/// 実行中のジョブがあるときは、インストールを始めず jobs を返す（印も立てない）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn install_is_refused_while_a_job_is_running() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    // SAFETY: テストは LOCK で直列化している（Fx::new が掃除する）。
    unsafe { env::set_var("HOOK_STUB_SLEEP", "3") };
    let rev = fx.revision();
    let first = fx
        .post("/repos/run-now", &[("revision", &rev), ("root", &root)])
        .await;
    let r = fx
        .post_exact("/repos/run-now", &hidden_fields(&first.body))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    // ジョブは転送の応答より前に登録されているので、待たずに送れる。
    let job = r.location();
    let (_, v) = install_json(&fx, "applying").await;
    assert_eq!(v["status"], "jobs", "{v}");
    // ジョブが終わるまで待つ（作業フォルダーの片付けと重ならないように）。
    for _ in 0..300 {
        if !fx.get(&job).await.body.contains("実行中です") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// 二段階確認まで送った「今すぐ保守」が、更新のインストール中の文言で断られ、ジョブができないこと。
async fn run_now_is_refused_while_installing(fx: &Fx, root: &str) {
    let rev = fx.revision();
    let first = fx
        .post("/repos/run-now", &[("revision", &rev), ("root", root)])
        .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let r = fx
        .post_exact("/repos/run-now", &hidden_fields(&first.body))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert!(
        r.body
            .contains("アプリの更新をインストール中のため、「今すぐ保守」を始められません。"),
        "{}",
        r.body
    );
    assert_eq!(fx.get("/jobs/1").await.status, StatusCode::NOT_FOUND);
}

/// 引き継ぎのファイルは、取得・検証が済んで適用を依頼する直前にだけ書かれる。適用に進まない結果（busy・失敗・署名の
/// 不一致）では、結果が返る前の途中でも一度も書かれない。適用の依頼が失敗したら撤回するが、撤回は自分が書いたものだけ。
#[cfg(any(windows, target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_handoff_is_written_just_before_applying_and_only_withdrawn_by_its_owner() {
    let mut fx = Fx::new().await;
    fs::create_dir_all(&fx.store.state_dir).unwrap();
    login_as_resident(&mut fx).await;
    let send = |fx: &Fx| {
        tokio::spawn(install_request(
            fx.app.clone(),
            fx.cookie.clone(),
            fx.csrf.clone(),
        ))
    };
    // 適用に進まない結果は、返る前（保持の間）にもファイルが無い。
    for outcome in ["busy", "failed", "untrusted"] {
        let hold = fx.base.join(format!("hold-{outcome}"));
        hold_install(outcome, &hold);
        let task = send(&fx);
        wait_for(&reached(&hold), true).await;
        assert!(!handoff_file(&fx).exists(), "{outcome}: 書かれている");
        fs::write(&hold, "").unwrap();
        let v = task.await.unwrap();
        assert!(v.get("handoff_key").is_none(), "{outcome}: {v}");
        assert!(!handoff_file(&fx).exists(), "{outcome}");
    }
    // 適用の依頼の失敗: 保持の間はファイルがあり（依頼の前に書かれている）、失敗すると撤回される。
    let hold = fx.base.join("hold-apply-failed");
    hold_install("apply_failed", &hold);
    let task = send(&fx);
    wait_for(&handoff_file(&fx), true).await;
    fs::write(&hold, "").unwrap();
    let v = task.await.unwrap();
    assert_eq!(v["status"], "failed", "{v}");
    assert!(v.get("handoff_key").is_none(), "{v}");
    assert!(!handoff_file(&fx).exists(), "失敗したのに撤回されない");
    // 撤回は自分のファイルだけ: 保持の間に別のものに置き換わっていたら、消さない。
    let hold = fx.base.join("hold-foreign");
    hold_install("apply_failed", &hold);
    let task = send(&fx);
    wait_for(&handoff_file(&fx), true).await;
    let now = unix_now();
    let foreign = serde_json::json!({
        "sha256": key_digest("another"), "port": PORT, "issued_at": now, "expires_at": now + 600
    })
    .to_string();
    fs::write(handoff_file(&fx), &foreign).unwrap();
    fs::write(&hold, "").unwrap();
    task.await.unwrap();
    assert_eq!(fs::read_to_string(handoff_file(&fx)).unwrap(), foreign);
}

/// 常駐でない起動（再起動しない）は、適用に進んでも鍵を作らず、ファイルも書かない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_resident_update_install_creates_no_handoff() {
    let fx = Fx::new().await;
    fs::create_dir_all(&fx.store.state_dir).unwrap();
    let (_, v) = install_json(&fx, "applying").await;
    assert_eq!(v["status"], "applying");
    assert_eq!(v["restarts"], false);
    assert!(v.get("handoff_key").is_none(), "{v}");
    assert!(!handoff_file(&fx).exists());
}

/// 「アプリ」画面と監視の範囲の保存は、他の画面と同じ保護を通り、利用者の文面はエスケープされ、秘密値を出さない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn app_screen_and_watch_post_are_guarded_escaped_and_secret_free() {
    let fx = Fx::new().await;
    unsafe {
        env::set_var("ANTHROPIC_API_KEY", "sk-ant-SENTINELAPPKEY0000");
    }
    // Cookie 無しの閲覧は 401（本文に画面の中身を出さない）。
    let r = fx.raw(get("/settings/app")).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(!r.body.contains("アプリの更新"), "{}", r.body);
    // 監視フォルダーの POST: Cookie 無し 401・CSRF 違い 403・Origin 違い 403・Origin 無し 403。書き込みはしない。
    let rev = fx.revision();
    let folder = fx.base.to_string_lossy().into_owned();
    let body = |csrf: &str| {
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair("csrf", csrf)
            .append_pair("revision", &rev)
            .append_pair("path", &folder)
            .finish()
    };
    let post = |origin: Option<&str>, cookie: Option<&str>, csrf: &str| {
        let mut b = Request::post("/repos/watch/add")
            .header(header::HOST, HOST)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        if let Some(origin) = origin {
            b = b.header(header::ORIGIN, origin);
        }
        if let Some(cookie) = cookie {
            b = b.header(header::COOKIE, cookie);
        }
        b.body(Body::from(body(csrf))).unwrap()
    };
    for (req, expected) in [
        (post(Some(ORIGIN), None, &fx.csrf), 401),
        (post(Some(ORIGIN), Some(&fx.cookie), &"0".repeat(64)), 403),
        (
            post(Some("http://evil.example"), Some(&fx.cookie), &fx.csrf),
            403,
        ),
        (post(None, Some(&fx.cookie), &fx.csrf), 403),
    ] {
        assert_eq!(fx.raw(req).await.status.as_u16(), expected);
    }
    assert_eq!(
        fx.get("/repos/watch/add").await.status,
        StatusCode::METHOD_NOT_ALLOWED
    );
    assert!(!fx.store.config_file.exists());
    assert!(!fx.base.join("state").exists());
    // 不正なパスは 400。入力した文字列はエスケープされて出る（そのままの HTML としては出ない）。
    let r = fx
        .post(
            "/repos/watch/add",
            &[("revision", rev.as_str()), ("path", "<script>alert(1)")],
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert!(!r.body.contains("<script>alert"), "{}", r.body);
    assert!(!fx.store.config_file.exists());
    // 「アプリ」画面は設定ファイルの場所と状態だけを出し、環境変数・秘密値は出さない。
    let page = fx.get("/settings/app").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("まだありません"), "{}", page.body);
    assert!(page.body.contains("config.toml"), "{}", page.body);
    for forbidden in ["SENTINELAPPKEY", "ANTHROPIC_API_KEY", "SCRIPTURA_CONFIG"] {
        assert!(!page.body.contains(forbidden), "{forbidden}");
    }
    unsafe {
        env::remove_var("ANTHROPIC_API_KEY");
    }
}

/// 概要は「警告 → 最近の保守 5 件 + リポジトリ一覧」。更新・版・設定ファイルは「アプリ」へ移った。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overview_shows_the_five_latest_runs_and_the_repository_list_only() {
    let fx = Fx::new().await;
    // 記録が無い間は空の案内。DB を作らない。
    let r = fx.get("/").await;
    assert!(r.body.contains("保守の記録はまだありません"), "{}", r.body);
    assert!(!fx.base.join("state").exists());
    let root = fx.enable(&fx.repo).await;
    let key = scriptura::timing::repo_key(Path::new(&root)).unwrap();
    let db = scriptura::maintenance::open_state_db().unwrap();
    for n in 0..7 {
        let mut run = sample_run(&key, "unchanged", None);
        run.started_at += f64::from(n) * 100.0;
        run.finished_at += f64::from(n) * 100.0;
        run.detail.documents[0].path = format!("DOC{n}.md");
        scriptura::runlog::record(&db, &run).unwrap();
    }
    drop(db);
    let r = fx.get("/").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let shown = (0..7)
        .filter(|n| r.body.contains(&format!("DOC{n}.md")))
        .count();
    assert_eq!(shown, 5, "{}", r.body);
    assert!(r.body.contains("DOC6.md") && !r.body.contains("DOC0.md"));
    assert!(r.body.contains(r#"href="/history""#));
    assert!(r.body.contains("保守履歴をすべて見る"), "{}", r.body);
    assert!(
        r.body.contains(&format!(
            "href=\"{}\"",
            view_path(&root).replace('&', "&#38;")
        )),
        "{}",
        r.body
    );
    for gone in ["id=\"updates\"", "設定ファイル", "設定の状態", "導入と設定"] {
        assert!(!r.body.contains(gone), "{gone}");
    }
}

// ---------------------------------------------------------------------------
// 保守履歴（/history）
// ---------------------------------------------------------------------------

fn sample_run(root: &str, outcome: &str, message: Option<&str>) -> scriptura::runlog::Run {
    scriptura::runlog::Run {
        repo_root: root.to_string(),
        started_at: 1_700_000_000.0,
        finished_at: 1_700_000_005.0,
        origin: "hook".into(),
        base_commit: "a".repeat(40),
        target_commit: "b".repeat(40),
        outcome: outcome.into(),
        result_commit: String::new(),
        detail: scriptura::runlog::Detail {
            kinds: vec!["agents".into()],
            documents: vec![scriptura::runlog::DocChange {
                path: "AGENTS.md".into(),
                added: 3,
                removed: 1,
            }],
            ..Default::default()
        },
        message: message.map(str::to_string),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runs_page_lists_maintenance_runs_and_does_not_create_state() {
    let fx = Fx::new().await;
    // DB が無いときの閲覧は、空の案内を出すだけで状態フォルダー・DB を作らない。
    let r = fx.get("/history").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("保守の記録はまだありません"), "{}", r.body);
    assert!(!fx.base.join("state").exists());
    // 登録した後、記録を直接入れる（失敗の理由に <script> と資格情報入り URL）。
    let root = fx.enable(&fx.repo).await;
    let key = scriptura::timing::repo_key(Path::new(&root)).unwrap();
    let db = scriptura::maintenance::open_state_db().unwrap();
    scriptura::runlog::record(&db, &sample_run(&key, "proposed", None)).unwrap();
    // 未知の結果は失敗扱いにせず、元の文字列を中立の見た目で出す（伏せ字処理は通す）。
    scriptura::runlog::record(
        &db,
        &sample_run(&key, "future_outcome https://u:tok2@example.com/y", None),
    )
    .unwrap();
    scriptura::runlog::record(
        &db,
        &sample_run(
            &key,
            "failed",
            Some("<script>alert(1)</script> https://u:tok@example.com/x"),
        ),
    )
    .unwrap();
    drop(db);
    let r = fx.get("/history").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("AGENTS.md +3 \u{2212}1"), "{}", r.body);
    // 旧版が残した行（proposed）も読める。更新案はもう無いのでリンクにしない。モードの列も無い。
    assert!(r.body.contains("更新案を作成"));
    // 状態のクラスは status-ok / status-warn / status-fail の 1 系統だけ（旧 published / warning は使わない）。
    assert!(
        r.body
            .contains(r#"class="state-quiet status-ok">更新案を作成"#),
        "{}",
        r.body
    );
    assert!(
        r.body.contains(r#"class="badge status-fail">失敗"#),
        "{}",
        r.body
    );
    assert!(!r.body.contains("badge published") && !r.body.contains("badge warning"));
    assert!(!r.body.contains("/proposals"));
    assert!(!r.body.contains("<th>モード</th>"));
    assert!(r.body.contains("失敗"));
    assert!(r.body.contains("href=\"/repos/view?root="), "{}", r.body);
    assert!(!r.body.contains("<script>alert(1)"));
    assert!(r.body.contains("&#60;script&#62;alert(1)"), "{}", r.body);
    assert!(!r.body.contains("u:tok@") && !r.body.contains("u:tok2@"));
    assert!(r.body.contains("future_outcome"), "{}", r.body);
    assert!(
        !Regex::new(r#"status-fail">future_outcome"#)
            .unwrap()
            .is_match(&r.body)
    );
    assert!(r.body.contains("https://***@example.com/x"));
    // 上の帯の「保守履歴」だけが強調され、設定のサブナビは出ない。
    assert!(r.body.contains("href=\"/history\" aria-current=\"page\""));
    assert_eq!(r.body.matches("aria-current=\"page\"").count(), 1);
    assert!(!r.body.contains("class=\"subnav\""));
    // 絞り込み: 既知のリポジトリ（ルートで指定）・全体・知らないルート・不正値。
    let by_root = format!("/history?repo={}", enc(&root));
    assert_eq!(fx.get(&by_root).await.status, StatusCode::OK);
    assert!(fx.get(&by_root).await.body.contains("AGENTS.md"));
    assert_eq!(fx.get("/history?repo=").await.status, StatusCode::OK);
    for bad in [
        "/history?repo=9",
        "/history?repo=D%3A%2Fnot%2Fknown",
        "/history?before=0",
        "/history?before=x",
    ] {
        assert_eq!(fx.get(bad).await.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    // 詳細に最近の保守が出る。
    let page = fx.get(&view_path(&root)).await;
    assert!(page.body.contains("/history?repo="), "{}", page.body);
    assert!(page.body.contains("AGENTS.md +3"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runs_page_filters_by_repository_and_pages_with_before() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    let key = scriptura::timing::repo_key(Path::new(&root)).unwrap();
    let db = scriptura::maintenance::open_state_db().unwrap();
    // 別のリポジトリ（登録なし）の行と、登録済みの行 60 件。
    for i in 0..60 {
        let mut run = sample_run(&key, "unchanged", None);
        run.target_commit = format!("{i:040x}");
        scriptura::runlog::record(&db, &run).unwrap();
    }
    scriptura::runlog::record(&db, &sample_run("D:/unregistered/repo", "unchanged", None)).unwrap();
    drop(db);
    let all = fx.get("/history").await;
    assert!(all.body.contains("D:/unregistered/repo"), "{}", all.body);
    // 既知でない（範囲の外・記録だけ残る）リポジトリはリンクにならず、パスだけが出る。
    assert!(all.body.contains("href=\"/repos/view?"), "{}", all.body);
    assert!(
        !all.body.contains("root=D%3A%2Funregistered"),
        "{}",
        all.body
    );
    // 50 件で区切られ、古い方へのリンクが出る。
    let next = Regex::new(r#"href="(/history\?before=\d+)""#)
        .unwrap()
        .captures(&all.body)
        .expect("古い方へのリンク")[1]
        .to_string();
    assert_eq!(all.body.matches("<tr>").count(), 51, "ヘッダー 1 + 50 行");
    let second = fx.get(&next).await;
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(second.body.matches("<tr>").count(), 1 + 11);
    assert!(!second.body.contains("D:/unregistered/repo"));
    assert!(!second.body.contains("古い記録を表示"));
    // リポジトリで絞ると、別のリポジトリの行は出ない。次のページのリンクも絞り込みを引き継ぐ。
    let one = fx.get(&format!("/history?repo={}", enc(&root))).await;
    assert!(!one.body.contains("D:/unregistered/repo"));
    assert!(
        one.body.contains(&format!(
            "repo={}&#38;before=",
            enc(&root).replace('&', "&#38;")
        )),
        "{}",
        one.body
    );
}

/// 保守履歴は「要対応だけ」（失敗・保留・却下・不明）に絞れる。次のページのリンクも絞り込みを引き継ぐ。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runs_page_filters_to_runs_that_need_attention() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    let none = fx.get("/history?attention=1").await.body;
    assert!(
        none.contains("要対応の保守はありません。")
            && !none.contains("保守の記録はまだありません。"),
        "{none}"
    );
    assert!(
        fx.get("/history")
            .await
            .body
            .contains("保守の記録はまだありません。")
    );
    let key = scriptura::timing::repo_key(Path::new(&root)).unwrap();
    let db = scriptura::maintenance::open_state_db().unwrap();
    for i in 0..55 {
        let mut run = sample_run(&key, "failed", Some("理由: 要対応の行"));
        run.target_commit = format!("{i:040x}");
        scriptura::runlog::record(&db, &run).unwrap();
    }
    for outcome in ["committed", "unchanged", "held", "rejected", "unknown"] {
        scriptura::runlog::record(&db, &sample_run(&key, outcome, None)).unwrap();
    }
    drop(db);
    let all = fx.get("/history").await;
    assert!(all.body.contains(r#"name="attention""#), "{}", all.body);
    let only = fx.get("/history?attention=1").await;
    assert_eq!(only.status, StatusCode::OK);
    assert!(all.body.contains(">変更なし<"), "{}", all.body);
    assert!(
        !only.body.contains(">反映済み（commit・push）<") && !only.body.contains(">変更なし<"),
        "{}",
        only.body
    );
    assert!(
        only.body.contains(">保留（commit 前に停止）<")
            && only.body.contains(">棄却<")
            && only.body.contains(">結果不明<"),
        "{}",
        only.body
    );
    assert!(
        only.body.contains(r#"name="attention" value="1" checked"#),
        "{}",
        only.body
    );
    let next = Regex::new(r#"href="(/history\?attention=1&#38;before=\d+)""#)
        .unwrap()
        .captures(&only.body)
        .expect("絞り込みを引き継ぐ古い方へのリンク")[1]
        .replace("&#38;", "&");
    let second = fx.get(&next).await;
    assert_eq!(second.status, StatusCode::OK);
    assert!(
        second.body.contains(">失敗<") && !second.body.contains(">変更なし<"),
        "{}",
        second.body
    );
    assert_eq!(
        fx.get("/history?attention=x").await.status,
        StatusCode::BAD_REQUEST
    );
    // リポジトリと組み合わせても、次のページのリンクが両方を引き継ぐ。
    let both = fx
        .get(&format!("/history?repo={}&attention=1", enc(&root)))
        .await;
    assert!(
        both.body.contains(&format!(
            "repo={}&#38;attention=1&#38;before=",
            enc(&root).replace('&', "&#38;")
        )),
        "{}",
        both.body
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_history_moved_under_settings_and_old_urls_are_not_it() {
    let fx = Fx::new().await;
    for model in ["opus", "haiku"] {
        let rev = fx.revision();
        let r = fx
            .post("/settings/worker", &worker_pairs(&rev, model, "restricted"))
            .await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    }
    let rev = fx.revision();
    let id = scriptura::ops::history(&fx.store).unwrap()[0].id.clone();
    // 設定の変更履歴は /settings/history（サブナビ内）。戻り先・復元フォームの action も移っている。
    let page = fx.get("/settings/history").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains(&format!("/settings/history/{id}")));
    assert!(page.body.contains("設定の変更履歴"));
    let entry = fx.get(&format!("/settings/history/{id}")).await;
    assert!(entry.body.contains("action=\"/settings/history/restore\""));
    assert!(entry.body.contains("href=\"/settings/history\""));
    // 旧 URL の個別画面・復元は無い。
    assert_eq!(
        fx.get(&format!("/history/{id}")).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        fx.post("/history/restore", &[("revision", &rev), ("id", &id)])
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        fx.get("/settings/history/..%2Fconfig.toml").await.status,
        StatusCode::NOT_FOUND
    );
    // 復元後は設定の変更履歴へ戻る。
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/history/restore",
            &[("revision", &rev), ("id", &id)],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert!(
        r.location().starts_with("/settings/history?msg="),
        "{}",
        r.location()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn split_dir_field_is_saved_validated_and_hidden_for_changelog() {
    let fx = Fx::new().await;
    // 既定は値ではなくプレースホルダーで示す（空のまま保存しても設定には何も書かれない）。
    let table = fx.get(KINDS_TAB).await;
    let design = kind_row(&table.body, "design");
    assert!(
        design.contains(r#"name="k.design.split_dir" value="" placeholder="docs/design（既定）""#),
        "{design}"
    );
    // CHANGELOG は分割しないので欄を出さない。
    assert!(!kind_row(&table.body, "changelog").contains(r#"name="k.changelog.split_dir""#));
    // 分割先を保存すると、フォームにそのまま値として出る（旧設定の値が消えて見えない回帰の防止）。
    let r = save_kind_fields(&fx, &[("k.readme.split_dir", "guide/parts")]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let k = fx.config().kinds["readme"].clone();
    assert_eq!(k.split_dir.as_deref(), Some("guide/parts"));
    let page = fx.get(KINDS_TAB).await;
    let needle = r#"name="k.readme.split_dir" value="guide/parts""#;
    assert!(page.body.contains(needle), "{needle}\n{}", page.body);
    // 検証に通らない分割先（.. を含む・他の種類の分割先と重なる）は 400 で書かない。
    let rev = fx.revision();
    let r = save_kind_fields(&fx, &[("k.readme.split_dir", "../outside")]).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(fx.revision(), rev);
    // 利用者の文字列は自動エスケープを通る。
    let r = save_kind_fields(&fx, &[("k.readme.split_dir", "<b>x</b>")]).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(!r.body.contains("<b>x</b>"), "{}", r.body);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn allow_split_checkbox_saves_only_non_defaults_and_keeps_value_without_marker() {
    let fx = Fx::new().await;
    const BOX_DESIGN: &str = r#"<input type="checkbox" name="k.design.allow_split" value="1" aria-labelledby="kind_name_design kind-design-allow_split""#;
    const BOX_README: &str = r#"<input type="checkbox" name="k.readme.allow_split" value="1" aria-labelledby="kind_name_readme kind-readme-allow_split""#;
    // 既定の表示: DESIGN はチェック済み、README は外れている。CHANGELOG には欄が無い。
    let table = fx.get(KINDS_TAB).await.body;
    let design = kind_row(&table, "design");
    assert!(
        design.contains(&format!("{BOX_DESIGN} checked>")),
        "{design}"
    );
    assert!(design.contains(r#"name="k.design.allow_split_field" value="1""#));
    assert!(design.contains("分割を許可"), "{design}");
    let readme = kind_row(&table, "readme");
    assert!(readme.contains(&format!("{BOX_README}>")), "{readme}");
    let changelog = kind_row(&table, "changelog");
    assert!(!changelog.contains("allow_split"), "{changelog}");
    // 実際に効く値に分割の可否が出る（CHANGELOG には出ない）。
    assert!(design.contains("<dt>分割</dt><dd>する</dd>"), "{design}");
    assert!(readme.contains("<dt>分割</dt><dd>しない</dd>"), "{readme}");
    assert!(!changelog.contains("<dt>分割</dt>"), "{changelog}");

    // DESIGN でチェックを外すと false が書かれ、付け直すと未設定に戻る。
    let page = fx.get(KINDS_TAB).await;
    let mut pairs = form_pairs(&page.body, KINDS_ACTION);
    pairs.retain(|(k, _)| k != "k.design.allow_split");
    let r = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().kinds["design"].allow_split, Some(false));
    assert!(
        fs::read_to_string(&fx.store.config_file)
            .unwrap()
            .contains("allow_split = false")
    );
    let page = fx.get(KINDS_TAB).await.body;
    assert!(
        kind_row(&page, "design").contains("<dt>分割</dt><dd>しない</dd>"),
        "{page}"
    );
    // 目印の無い送信（欄を送らない）は既存の値を保つ。
    let mut pairs = form_pairs(&page, KINDS_ACTION);
    pairs.retain(|(k, _)| k != "k.design.allow_split" && k != "k.design.allow_split_field");
    let r = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().kinds["design"].allow_split, Some(false));
    let r = save_kind_fields(&fx, &[("k.design.allow_split", "1")]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert!(
        fx.config()
            .kinds
            .get("design")
            .is_none_or(|k| k.allow_split.is_none())
    );

    // README はチェックを外したまま保存しても未設定、付けると true が書かれる。
    let page = fx.get(KINDS_TAB).await;
    let r = fx.submit(&page.body, KINDS_ACTION).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert!(
        fx.config()
            .kinds
            .get("readme")
            .is_none_or(|k| k.allow_split.is_none())
    );
    let r = save_kind_fields(&fx, &[("k.readme.allow_split", "1")]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().kinds["readme"].allow_split, Some(true));
    assert!(
        fs::read_to_string(&fx.store.config_file)
            .unwrap()
            .contains("allow_split = true")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn template_has_no_dropdown_and_icon_is_served() {
    let fx = Fx::new().await;
    let table = fx.get(KINDS_TAB).await.body;
    for kind in ["changelog", "agents"] {
        let row = kind_row(&table, kind);
        assert!(
            !row.contains(&format!("name=\"k.{kind}.template\"")),
            "{row}"
        );
        assert!(
            row.contains(&format!("name=\"k.{kind}.template_file\"")),
            "{row}"
        );
    }
    let page = fx.get("/").await.body;
    assert!(page.contains("rel=\"icon\"") && page.contains("class=\"brand\""));
    assert_eq!(fx.raw(get("/assets/icon.png")).await.status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn document_language_is_a_global_dropdown_and_not_a_per_kind_field() {
    let fx = Fx::new().await;
    let general = fx.get("/settings/documents").await.body;
    assert!(general.contains("<select name=\"language\">"), "{general}");
    assert!(general.contains("<option value=\"ja\">"), "{general}");
    let table = fx.get(KINDS_TAB).await.body;
    assert!(!table.contains("ja・en-US"), "{table}");
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/documents",
            &[
                ("revision", rev.as_str()),
                ("documents", "AGENTS.md"),
                ("language", "en"),
            ],
        )
        .await;
    assert!(
        r.status.is_redirection() || r.status.is_success(),
        "{}",
        r.body
    );
    assert_eq!(fx.config().defaults.language.as_deref(), Some("en"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn common_settings_have_no_limits_and_saving_clears_retired_global_limits() {
    let fx = Fx::new().await;
    let mut c = Config::initial();
    c.defaults.max_chars = Some(3000);
    c.defaults.max_bytes = Some(40000);
    config::save_to(&fx.store.config_file, &c).unwrap();
    // 共通の設定に上限の欄は無い。
    let page = fx.get("/settings/documents?tab=common").await;
    assert!(!page.body.contains(r#"name="max_chars""#), "{}", page.body);
    assert!(!page.body.contains(r#"name="max_bytes""#), "{}", page.body);
    // 残っている全体の上限は使わない（種類ごとの値だけが効く）。
    let resolve = |config: &Config, id: &str| {
        scriptura::kinds::resolve_kind(
            config,
            &scriptura::config::Document::try_from(id.to_string()).unwrap(),
        )
        .unwrap()
    };
    let before = fx.config();
    assert_eq!(resolve(&before, "readme").max_chars, None);
    assert_eq!(resolve(&before, "design").max_bytes, None);
    assert_eq!(resolve(&before, "agents").max_chars, Some(3000));
    // 送られてきた上限の値は無視し、保存で残っていた全体の上限を消す。
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/documents",
            &[
                ("revision", rev.as_str()),
                ("documents", "AGENTS.md"),
                ("max_chars", "1234"),
                ("max_bytes", "5678"),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let after = fx.config();
    assert_eq!(after.defaults.max_chars, None);
    assert_eq!(after.defaults.max_bytes, None);
    assert_eq!(after.kinds, Config::initial().kinds);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kind_limits_are_saved_cleared_and_new_kinds_start_at_3000() {
    let fx = Fx::new().await;
    // 新しいカスタム種類の入力欄は 3000 文字から始まる（追加の行。開いていなくても出す）。
    for path in [KINDS_TAB, "/settings/documents?tab=kinds&open=new"] {
        let page = fx.get(path).await;
        assert!(
            kind_row(&page.body, "new")
                .contains(r#"name="k.new.max_chars" inputmode="numeric" value="3000""#),
            "{path}"
        );
    }
    let r = save_kind_fields(
        &fx,
        &[
            ("k.readme.max_chars", "2000"),
            ("k.readme.max_bytes", "50000"),
        ],
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let k = fx.config().kinds["readme"].clone();
    assert_eq!((k.max_chars, k.max_bytes), (Some(2000), Some(50000)));
    // 不正な値は保存しない。
    let rev = fx.revision();
    let r = save_kind_fields(&fx, &[("k.readme.max_chars", "abc")]).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert!(r.body.contains("1 以上の整数"), "{}", r.body);
    assert_eq!(fx.revision(), rev);
    // 目印の無い送信（古い画面など）は既存の上限を保つ。
    let page = fx.get(KINDS_TAB).await;
    let mut pairs = form_pairs(&page.body, KINDS_ACTION);
    pairs.retain(|(k, _)| !k.starts_with("k.readme.max_") && k != "k.readme.limits_field");
    let r = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let k = fx.config().kinds["readme"].clone();
    assert_eq!((k.max_chars, k.max_bytes), (Some(2000), Some(50000)));
    // 目印つきの空欄で保存すると上限なしに戻る（古い値を引き継がない）。
    let r = save_kind_fields(
        &fx,
        &[("k.readme.max_chars", ""), ("k.readme.max_bytes", "")],
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert!(!fx.config().kinds.contains_key("readme"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn split_hint_percent_is_chosen_cleared_kept_and_rejected_when_invalid() {
    let fx = Fx::new().await;
    // 選択欄は CHANGELOG 以外にだけあり、既定が選択済み。
    let table = fx.get(KINDS_TAB).await.body;
    let row = kind_row(&table, "readme");
    assert!(
        row.contains(r#"name="k.readme.split_hint_percent""#)
            && row.contains(r#"<option value="" selected>"#),
        "{row}"
    );
    assert!(!kind_row(&table, "changelog").contains("split_hint_percent"));
    let hint = || fx.config().kinds["readme"].split_hint_percent;
    for (value, want) in [("70", Some(70)), ("0", Some(0)), ("90", Some(90))] {
        let r = save_kind_fields(&fx, &[("k.readme.split_hint_percent", value)]).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
        assert_eq!(hint(), want);
    }
    // 保存した値が選択済みで表示される。既定と同じ 80% は選択肢に無い。
    let body = fx.get(KINDS_TAB).await.body;
    let row = kind_row(&body, "readme");
    assert!(row.contains(r#"<option value="90" selected>"#), "{row}");
    assert!(!row.contains(r#"<option value="80""#), "{row}");
    // 目印の無い送信は既存の値を保つ。
    let mut pairs = form_pairs(&body, KINDS_ACTION);
    pairs.retain(|(k, _)| !k.starts_with("k.readme.split_hint"));
    let r = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(hint(), Some(90));
    // 不正な値は 400（形式の誤りも、選べない値も）で、保存しない。
    let rev = fx.revision();
    for bad in ["abc", "55"] {
        let r = save_kind_fields(&fx, &[("k.readme.split_hint_percent", bad)]).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}: {}", r.body);
        assert_eq!(fx.revision(), rev);
    }
    // 目印つきの空欄（既定）はキーを消す。
    let r = save_kind_fields(&fx, &[("k.readme.split_hint_percent", "")]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert!(!fx.config().kinds.contains_key("readme"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changelog_limits_survive_saving_from_the_screen() {
    let fx = Fx::new().await;
    let rev = fx.revision();
    let r = fx
        .post(
            "/settings/documents",
            &[("revision", rev.as_str()), ("documents", "AGENTS.md")],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    // 設定ファイルに手で書かれた CHANGELOG の上限は、画面からの保存で消えない。
    let mut text = fs::read_to_string(&fx.store.config_file).unwrap();
    text.push_str("\n[kinds.changelog]\nmax_chars = 9000\n");
    fs::write(&fx.store.config_file, text).unwrap();
    assert_eq!(fx.config().kinds["changelog"].max_chars, Some(9000));
    // 種類の表をそのまま保存しても残る。
    let r = save_kind_fields(&fx, &[]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(fx.config().kinds["changelog"].max_chars, Some(9000));
}

fn changelog_settings(fx: &Fx) -> config::ChangelogSettings {
    fx.config()
        .kinds
        .get("changelog")
        .and_then(|k| k.changelog.clone())
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn site_designation_and_its_removals_are_confirmed_and_kept() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    let view = format!(
        "/repos/view?{}",
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair("root", &root)
            .finish()
    );
    let page = fx.get(&view).await.body;
    assert!(page.contains(r#"action="/repos/site/add""#), "{page}");
    assert!(page.contains(">Web サイトとして扱う</button>"), "{page}");
    // 版が無い送信は何もしない。
    let r = fx.post("/repos/site/add", &[("path", root.as_str())]).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    // CHANGELOG が対象でなければ何も削除されないので、確認は挟まない。
    for action in ["/repos/site/add", "/repos/site/remove"] {
        let rev = fx.revision();
        let r = fx
            .post(
                action,
                &[("revision", rev.as_str()), ("path", root.as_str())],
            )
            .await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    }
    assert!(changelog_settings(&fx).sites.is_empty());
    scriptura::ops::edit(&fx.store, None, |c| {
        c.defaults.documents.push(config::Document::Changelog);
        Ok(())
    })
    .unwrap();

    // 指定は削除を伴うので二段階確認。
    let rev = fx.revision();
    let pairs = [("revision", rev.as_str()), ("path", root.as_str())];
    let first = fx.post("/repos/site/add", &pairs).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert!(first.body.contains("CHANGELOG.md"), "{}", first.body);
    assert!(changelog_settings(&fx).sites.is_empty());
    let r = fx
        .post_exact("/repos/site/add", &hidden_fields(&first.body))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert!(r.location().starts_with("/repos/view?root="));
    assert_eq!(changelog_settings(&fx).sites.len(), 1);
    let page = fx.get(&view).await.body;
    assert!(page.contains(r#"action="/repos/site/remove""#), "{page}");
    assert!(
        page.contains(">Web サイトの扱いをやめる</button>"),
        "{page}"
    );
    assert!(page.contains("Web サイトのため作りません"), "{page}");

    // OFF にする保存はそのまま。種類の表を保存しても sites は消えない。
    let r = save_kind_fields(&fx, &[("k.changelog.cl_skip_sites", "false")]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(changelog_settings(&fx).skip_sites, Some(false));
    assert_eq!(changelog_settings(&fx).sites.len(), 1);
    // OFF から ON は確認する。
    let first = save_kind_fields(&fx, &[("k.changelog.cl_skip_sites", "true")]).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert!(first.body.contains("確認してください"), "{}", first.body);
    assert_eq!(changelog_settings(&fx).skip_sites, Some(false));
    let r = fx
        .post_exact(KINDS_ACTION, &hidden_fields(&first.body))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(changelog_settings(&fx).skip_sites, None);
    assert_eq!(changelog_settings(&fx).sites.len(), 1);

    // 解除はそのまま。指定がある版への復元は確認する。
    let rev = fx.revision();
    let r = fx
        .post(
            "/repos/site/remove",
            &[("revision", rev.as_str()), ("path", root.as_str())],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert!(changelog_settings(&fx).sites.is_empty());
    let id = scriptura::ops::history(&fx.store).unwrap()[0].id.clone();
    let rev = fx.revision();
    let r = fx
        .post_confirmed(
            "/settings/history/restore",
            &[("revision", rev.as_str()), ("id", id.as_str())],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(changelog_settings(&fx).sites.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn returning_changelog_to_documents_with_sites_is_confirmed() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    // CHANGELOG が対象外のうちに指定しておく。
    scriptura::ops::set_site(&fx.store, &root, true, None).unwrap();
    assert!(
        !fx.config()
            .defaults
            .documents
            .contains(&config::Document::Changelog)
    );

    let rev = fx.revision();
    let first = fx
        .post(
            "/settings/documents",
            &[
                ("revision", rev.as_str()),
                ("documents", "AGENTS.md"),
                ("documents", "CHANGELOG.md"),
            ],
        )
        .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert!(first.body.contains("確認してください"), "{}", first.body);
    assert!(
        first.body.contains("Web サイトの指定が適用されます"),
        "{}",
        first.body
    );
    assert_eq!(fx.revision(), rev);
    let r = fx
        .post_exact("/settings/documents", &hidden_fields(&first.body))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert!(
        fx.config()
            .defaults
            .documents
            .contains(&config::Document::Changelog)
    );
}

// ---------------------------------------------------------------------------
// 画面レイアウトの契約（各画面の中の並び・折りたたみ・列）
// ---------------------------------------------------------------------------

/// 本文の中の位置。無ければ本文つきで失敗させる。
fn at(body: &str, needle: &str) -> usize {
    body.find(needle)
        .unwrap_or_else(|| panic!("{needle} が無い\n{body}"))
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overview_leads_with_repository_state_and_recent_runs_side_by_side() {
    let fx = Fx::new().await;
    // 監視フォルダーが 0 件のときは、追加を促す案内と、範囲の画面へ進む主ボタンを 1 つの枠にまとめて出す（見出しの横には重ねない）。
    let empty = fx.get("/").await;
    assert!(
        empty
            .body
            .contains(r#"<a class="button primary" href="/watch">監視フォルダーを追加</a>"#),
        "{}",
        empty.body
    );
    assert!(
        empty.body.contains("監視フォルダーを追加してください"),
        "{}",
        empty.body
    );
    assert!(empty.body.contains(r#"id="watch-empty""#), "{}", empty.body);
    let notice = &empty.body[at(&empty.body, r#"id="watch-empty""#)..];
    let notice = &notice[..notice.find("</div>").unwrap()];
    assert!(notice.contains(r#"href="/watch""#), "{notice}");
    assert_eq!(empty.body.matches(">監視フォルダーを追加</a>").count(), 1);
    let root = fx.enable(&fx.repo).await;
    let key = scriptura::timing::repo_key(Path::new(&root)).unwrap();
    let db = scriptura::maintenance::open_state_db().unwrap();
    scriptura::runlog::record(
        &db,
        &sample_run(&key, "failed", Some("理由: push が拒否されました")),
    )
    .unwrap();
    drop(db);
    let r = fx.get("/").await;
    let b = &r.body;
    // 一覧と最近の保守を並べる枠（狭い幅では縦）。一覧が先、状態のバッジつき。
    assert!(b.contains(r#"class="overview-grid""#), "{b}");
    assert!(at(b, r#"id="overview-repos""#) < at(b, r#"id="overview-runs""#));
    // ホームの一覧は要対応（失敗など）と除外中だけ。正常な「稼働中」は出さず、全件はリポジトリの画面へ。
    assert!(!b.contains("稼働中"), "{b}");
    assert!(b.contains(r#"href="/repos">すべてのリポジトリ</a>"#), "{b}");
    assert!(!b.contains(r#"id="watch-empty""#), "{b}");
    // 自動で commit・push する注意は、警告ではなく一覧の下の補足として残す。
    assert!(
        b.contains(r#"<p class="note">監視フォルダーが 1 件"#),
        "{b}"
    );
    assert!(
        !b.contains(">監視フォルダーを追加</a>"),
        "追加済みなら主ボタンは出さない"
    );
    // 保守の行はフォルダー名で出し、フルパスは title と下段の小字に置く。失敗の理由も読める。
    let folder = fx.repo.file_name().unwrap().to_string_lossy().into_owned();
    assert!(b.contains(&format!(">{folder}</a>")), "{b}");
    assert!(b.contains(&format!(r#"title="{root}""#)), "{b}");
    assert!(b.contains("理由: push が拒否されました"), "{b}");
    assert!(b.contains("href=\"/repos/view?root="), "{b}");
    // 除外中のバッジ。
    scriptura::ops::set_excluded(&fx.store, &root, true, None).unwrap();
    assert!(fx.get("/").await.body.contains("除外中"));
    assert!(fx.get("/repos").await.body.contains("除外中"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repo_detail_orders_status_runs_documents_and_internals() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    let page = fx.get(&view_path(&root)).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let b = &page.body;
    let order = [
        r#"repo-head""#,
        r#"action="/repos/run-now""#,
        r#"action="/repos/exclude/add""#,
        r#"id="repo-runs""#,
        r#"id="repo-documents""#,
        r#"id="repo-internal""#,
    ];
    let positions: Vec<usize> = order.iter().map(|n| at(b, n)).collect();
    assert!(
        positions.windows(2).all(|w| w[0] < w[1]),
        "{positions:?}\n{b}"
    );
    // 登録・解除・文書の個別設定の欄は無い。
    for gone in [
        r#"id="repo-manage""#,
        r#"action="/repos/enable""#,
        r#"action="/repos/disable""#,
        r#"action="/repos/documents""#,
        r#"action="/repos/pause""#,
    ] {
        assert!(!b.contains(gone), "{gone}");
    }
    // 今すぐ保守は主ボタン。
    assert!(
        Regex::new(r#"class="primary"[^>]*>今すぐ保守<"#)
            .unwrap()
            .is_match(b)
    );
    // 今すぐ保守の近くに、利用料金と自動 commit・push の告知を置き、ボタンから参照する。
    assert!(
        b.contains(r#"aria-describedby="run-now-note""#)
            && b.contains(r#"id="run-now-note""#)
            && b.contains("利用料金が発生します")
            && b.contains("自動で commit して push"),
        "{b}"
    );
    // 一覧から詳細・ボタンから確認画面への View Transitions の対応づけ（名前は JS が遷移の間だけ付ける）。
    assert!(
        b.contains(r#"data-vt-target="repo-title""#) && b.contains(r#"data-vt="confirm-panel""#),
        "{b}"
    );
    // 内部情報（cursor と publication）は 1 つの折りたたみで、問題が無ければ閉じている。
    let internal = Regex::new(r#"<details class="panel" id="repo-internal"([^>]*)>"#).unwrap();
    assert!(!internal.captures(b).unwrap()[1].contains("open"), "{b}");
    // 種類表の「有効」は記号と読み上げ用の文言で分かる。
    assert!(
        b.contains(r#"<span aria-hidden="true">✓</span><span class="visually-hidden">有効</span>"#),
        "{b}"
    );
    // 除外中は、今すぐ保守の代わりに再開の入口と案内を出す。
    scriptura::ops::set_excluded(&fx.store, &root, true, None).unwrap();
    let m = fx.get(&view_path(&root)).await.body;
    assert!(!m.contains(r#"action="/repos/run-now""#), "{m}");
    assert!(m.contains(r#"action="/repos/exclude/remove""#), "{m}");
    assert!(m.contains("除外されています"), "{m}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_rows_have_four_columns_and_fold_the_rest() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    let key = scriptura::timing::repo_key(Path::new(&root)).unwrap();
    let db = scriptura::maintenance::open_state_db().unwrap();
    scriptura::runlog::record(&db, &sample_run(&key, "failed", Some("拒否された理由"))).unwrap();
    scriptura::runlog::record(&db, &sample_run(&key, "unchanged", None)).unwrap();
    drop(db);
    let b = fx.get("/history").await.body;
    assert_eq!(b.matches("<th>").count(), 4, "{b}");
    assert_eq!(
        b.matches(r#"<details class="run-details""#).count(),
        2,
        "{b}"
    );
    // 理由は結果のバッジの下、起点などは詳細の中。
    let reason = at(&b, "拒否された理由");
    assert!(at(&b, "失敗") < reason);
    let details = reason + at(&b[reason..], r#"<details class="run-details""#);
    assert!(b[details..].contains("push 後の自動実行"));
    let row_start = b[..reason].rfind("<tr>").unwrap();
    assert!(
        !b[row_start..reason].contains("run-details"),
        "理由は詳細の外"
    );
    // 詳細は文書の列に押し込まず、行の下に表の全幅で開く。
    assert_eq!(
        b.matches(r#"<tr class="run-detail-row"><td colspan="4"><details class="run-details">"#)
            .count(),
        2,
        "{b}"
    );
    // 絞り込みは選ぶと反映（JS が無ければ適用ボタン）。
    assert!(
        Regex::new(r#"<select name="repo"[^>]*data-autosubmit"#)
            .unwrap()
            .is_match(&b),
        "{b}"
    );
    assert!(
        Regex::new(r#"<button[^>]*data-autosubmit-fallback"#)
            .unwrap()
            .is_match(&b),
        "{b}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kind_details_hold_effective_values_template_editor_and_delete_outside_the_table_form() {
    let fx = Fx::new().await;
    let b = fx.get(KINDS_TAB).await.body;
    // 一覧の form は 1 つの保存ボタンだけを持つ（テンプレート・削除は form 属性で別の form へ結ぶ）。
    let start = at(&b, &format!(r#"action="{KINDS_ACTION}""#));
    let end = start + b[start..].find("</form>").unwrap();
    assert_eq!(
        b[start..end].matches(r#"type="submit""#).count()
            - b[start..end].matches(r#"form="kind-"#).count(),
        1
    );
    // 各行の詳細設定に、実際に効く値（読み取り専用）がある。
    let changelog = kind_row(&b, "changelog");
    assert!(changelog.contains("kind-resolved"), "{changelog}");
    assert!(changelog.contains("CHANGELOG"), "{changelog}");
    // 組み込み種類には削除が無く、templates/ のファイルを指さない種類にはテンプレートの編集も無い。
    let agents = kind_row(&b, "agents");
    assert!(!agents.contains("kind-delete_agents"), "{agents}");
    assert!(!agents.contains("kind-template_agents"), "{agents}");
    assert!(!b.contains(r#"id="kind-delete_"#), "{b}");
}

/// タブはリンクで、選んでいる側だけ `aria-current="page"`。選んだ節だけを表示し、無効な値は既定（共通）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn documents_tabs_switch_by_the_tab_query() {
    let fx = Fx::new().await;
    let common_link = r#"<a href="/settings/documents?tab=common" aria-current="#;
    let kinds_link = r#"<a href="/settings/documents?tab=kinds" aria-current="#;
    for (path, kinds_selected) in [
        ("/settings/documents", false),
        ("/settings/documents?tab=common", false),
        ("/settings/documents?tab=kinds", true),
        ("/settings/documents?tab=bogus", false),
        ("/settings/documents?tab=", false),
        ("/settings/documents?tab=KINDS", false),
        ("/settings/documents?tab=kinds&msg=saved", true),
    ] {
        let page = fx.get(path).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        let b = &page.body;
        assert_eq!(b.contains(r#"id="kinds""#), kinds_selected, "{path}");
        assert_eq!(b.contains(r#"id="common""#), !kinds_selected, "{path}");
        if !kinds_selected {
            assert!(b.contains(r#"class="check-grid""#), "{path}");
        }
        let (on, off) = if kinds_selected {
            (kinds_link, common_link)
        } else {
            (common_link, kinds_link)
        };
        assert!(b.contains(&format!(r#"{on}"page""#)), "{path}");
        assert!(b.contains(&format!(r#"{off}"false""#)), "{path}");
        // 旧「種類の一覧へ」のページ内リンクは無い。
        assert!(!b.contains(r##"href="#kinds""##), "{path}");
    }
    // 保存後のメッセージは、戻り先のタブで見える。
    let b = fx.get("/settings/documents?tab=kinds&msg=saved").await.body;
    assert!(b.contains(r#"id="kinds""#) && b.contains("notice"), "{b}");
}

/// 400 のエラー画面の戻り先と、種類の画面・削除の戻り先はタブつき。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn documents_errors_and_kind_screens_return_to_their_tab() {
    let fx = Fx::new().await;
    // 共通の設定の入力エラー（対象の文書が空）は共通のタブへ戻す。
    let rev = fx.revision();
    let r = fx
        .post("/settings/documents", &[("revision", rev.as_str())])
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert!(
        r.body.contains(r#"href="/settings/documents?tab=common""#),
        "{}",
        r.body
    );
    // 種類の表の入力エラー（版の欠落）は種類のタブへ戻す。
    let r = fx.post(KINDS_ACTION, &[]).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert!(r.body.contains(r#"href="/settings/documents?tab=kinds""#));
    // 形式が正しくない種類のエラーも種類のタブへ戻す。
    let page = fx.get("/settings/documents/Bad_Kind").await;
    assert_eq!(page.status, StatusCode::NOT_FOUND);
    assert!(
        page.body
            .contains(r#"href="/settings/documents?tab=kinds""#)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_refresh_button_sits_by_the_model_and_claude_path_is_folded() {
    let fx = Fx::new().await;
    let b = fx.get("/settings/worker").await.body;
    // 別の form のボタンは form 属性で結ぶ（入れ子の form にしない）。モデル欄の次に置く。
    assert!(
        b.contains(r#"<form method="post" action="/settings/worker/models" id="models-refresh""#),
        "{b}"
    );
    assert!(at(&b, r#"name="model""#) < at(&b, r#"form="models-refresh""#));
    assert!(at(&b, r#"form="models-refresh""#) < at(&b, r#"name="effort""#));
    // 実行ファイルの場所は「詳細」。見つかる・PATH 任せのときは閉じる。
    let fold = Regex::new(r#"<details class="fold" id="claude-details"([^>]*)>"#).unwrap();
    assert!(!fold.captures(&b).unwrap()[1].contains("open"), "{b}");
    assert!(at(&b, "claude-details") < at(&b, r#"name="claude_path""#));
    // 見つからないと開く。
    let missing = fx.base.join("no-such-claude");
    let missing = missing.to_string_lossy().into_owned();
    scriptura::ops::edit(&fx.store, None, |c| {
        c.worker.claude_path = missing.clone();
        Ok(())
    })
    .unwrap();
    let b = fx.get("/settings/worker").await.body;
    assert!(fold.captures(&b).unwrap()[1].contains("open"), "{b}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn doctor_orders_problems_first_and_localizes_status_words() {
    let fx = Fx::new().await;
    // 失敗の行: ログインしていない。警告の行: 見つからない監視フォルダー。
    // SAFETY: Fx が LOCK を持っており、環境変数を同時に読み書きするスレッドは無い（次の Fx::new が消す）。
    unsafe {
        env::set_var("HOOK_STUB_AUTH_EXIT", "1");
        env::set_var("HOOK_STUB_AUTH_JSON", r#"{"loggedIn":false}"#);
    }
    let missing = fx
        .base
        .join("missing-folder")
        .to_string_lossy()
        .into_owned();
    scriptura::ops::edit(&fx.store, None, |c| {
        c.watch.folders.push(missing.clone());
        Ok(())
    })
    .unwrap();
    let b = fx.get("/doctor").await.body;
    for raw in [">ok<", ">warn<", ">fail<"] {
        assert!(!b.contains(raw), "状態は表示言語の文言にする: {raw}\n{b}");
    }
    // 失敗 → 警告 → 正常の順。正常は折りたたみにまとめる。
    let first = |class: &str| {
        b.find(class)
            .unwrap_or_else(|| panic!("{class} の行がありません\n{b}"))
    };
    let (fail, warn, ok) = (
        first("status-fail"),
        first("status-warn"),
        first("status-ok"),
    );
    assert!(fail < warn && warn < ok, "{fail} {warn} {ok}\n{b}");
    // 枠付きのバッジは警告・失敗だけ。正常・情報は枠なしの文字。
    assert!(!b.contains("badge status-ok"), "{b}");
    assert!(!b.contains("status-info"), "{b}");
    assert!(b.contains(r#"<span class="state-quiet status-ok">"#), "{b}");
    assert!(
        b.contains(r#"<details class="fold" id="doctor-passed""#),
        "{b}"
    );
}

#[test]
fn stylesheet_keeps_layout_rules() {
    let css = include_str!("../assets/ui/app.css");
    for needle in [
        "max-width: 760px",
        "form.stack.kinds-form { max-width: none; }",
        "details.panel > summary:focus-visible",
        ".overview-grid",
        ".topbar {",
        ".main-nav {",
        ".nav-group",
        ".nav-list",
        ".app-foot",
        ".page-lead",
        ".next-list",
        "@media (max-width: 640px)",
        "--radius-panel:",
        ".notice.lead",
        ".badge.status-ok, .badge.status-warn, .badge.status-fail",
        // 朱は失敗だけ。理由が付いた成功・棄却・保留は墨にする。
        ".badge.status-warn + .error-text, .state-quiet + .error-text { color: var(--ink); }",
    ] {
        assert!(css.contains(needle), "{needle}");
    }
    // 状態は status-ok / status-warn / status-fail の 1 系統だけ。旧い名前のセレクターを戻さない。
    for old in [
        ".badge.published",
        ".badge.warning",
        ".notice.warning",
        ".notice.job-",
        // 左の列（上の帯）・設定のサブナビは上の帯に置き換えた。
        ".rail",
        ".subnav",
    ] {
        assert!(!css.contains(old), "{old}");
    }
}

// ---------------------------------------------------------------------------
// 概要の「実行中」（GET /activity）
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn activity_fragment_needs_the_cookie_and_follows_the_records() {
    let fx = Fx::new().await;
    // Cookie なしは 401（no-store）。
    let r = fx.raw(get("/activity")).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
    assert_eq!(r.headers[header::CACHE_CONTROL], "no-store");
    // 記録が無ければ「実行中の保守はありません」。閲覧は状態フォルダーを作らない。
    let r = fx.get("/activity").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CACHE_CONTROL], "no-store");
    assert!(
        r.body.contains("実行中・待機中の保守はありません"),
        "{}",
        r.body
    );
    assert!(r.body.contains("data-activity-body"), "{}", r.body);
    assert!(!r.body.contains("<html"), "断片に枠を含めない");
    assert!(!r.body.contains("data-activity-runs"), "{}", r.body);
    assert!(!fx.base.join("state").exists());
    assert!(!fx.store.config_file.exists());
    // 概要は同じ部品を使い、JS が無い環境向けの案内を持つ。自動の読み込み直しは使わない。
    let page = fx.get("/").await;
    assert!(page.body.contains("data-activity-body"), "{}", page.body);
    assert!(page.body.contains("<noscript>"), "{}", page.body);
    assert!(!page.body.to_lowercase().contains("http-equiv=\"refresh\""));
    assert!(!fx.base.join("state").exists());

    // 生きている自プロセスの PID で記録を作る。リポジトリ名は特殊文字を含め、エスケープを確かめる。
    let nasty = fx.base.join("<b>x&y'z\"");
    let guard = scriptura::activity::begin("run_now", &nasty);
    let r = fx.get("/activity").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(!r.body.contains("実行中の保守はありません"), "{}", r.body);
    assert!(r.body.contains(&std::process::id().to_string()));
    assert!(r.body.contains("今すぐ保守"), "{}", r.body);
    assert!(r.body.contains("準備中"), "{}", r.body);
    assert!(r.body.contains("data-since="), "{}", r.body);
    assert!(!r.body.contains("<b>x"), "{}", r.body);
    assert!(
        r.body.contains("&lt;b&gt;x&amp;y&#39;z&quot;")
            || r.body.contains("&#60;b&#62;x&#38;y&#39;z&#34;"),
        "{}",
        r.body
    );
    // 自分自身のプロセスは「この管理画面」として並ぶ（保守の PID とも一致するが、自分を優先する）。
    assert!(r.body.contains("この管理画面"), "{}", r.body);
    // 秘密・セッション・コマンド行らしいものは出さない。
    let session = fx.cookie.split_once('=').unwrap().1.to_string();
    for secret in [
        fx.csrf.as_str(),
        session.as_str(),
        "remote.git",
        "ANTHROPIC",
        "--",
    ] {
        assert!(!r.body.contains(secret), "{secret}");
    }
    // 未知の段階・起動元は汎用の文言になり、記録の文字列を出さない。
    scriptura::activity::phase("bogus<phase>");
    let r = fx.get("/activity").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("処理中"), "{}", r.body);
    assert!(!r.body.contains("bogus"), "{}", r.body);
    // worker と追い修正: 番号つきの段階と、期限までの残り。
    scriptura::activity::worker(2, Duration::from_secs(600));
    let r = fx.get("/activity").await;
    assert!(r.body.contains("追い修正 2"), "{}", r.body);
    assert!(r.body.contains("worker の期限まで"), "{}", r.body);
    assert!(r.body.contains("data-until="), "{}", r.body);
    // `?runs=1` は「最近の保守」も返す。
    let r = fx.get("/activity?runs=1").await;
    assert!(r.body.contains("data-activity-runs"), "{}", r.body);
    // 終われば消える。
    drop(guard);
    let r = fx.get("/activity").await;
    assert!(
        r.body.contains("実行中・待機中の保守はありません"),
        "{}",
        r.body
    );
    assert!(!r.body.contains("追い修正"), "{}", r.body);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn activity_fragment_lists_the_waiting_queue_read_only_and_escaped() {
    let fx = Fx::new().await;
    // 状態 DB が無ければ「待機中」は空の表示で、閲覧は DB も状態フォルダーも作らない。
    for path in ["/activity", "/"] {
        let r = fx.get(path).await;
        assert!(
            r.body.contains("実行中・待機中の保守はありません"),
            "{}",
            r.body
        );
        assert!(!r.body.contains("data-activity-queue"), "{}", r.body);
    }
    assert!(!fx.base.join("state").exists());
    assert!(!scriptura::maintenance::state_db_path().exists());

    // 行があれば、リポジトリ・試行回数・メッセージを出す（メッセージはエスケープする）。
    let db = scriptura::maintenance::open_state_db().unwrap();
    let repo = fx.base.join("queued-repo").to_string_lossy().into_owned();
    scriptura::queue::enqueue(&db, &repo, &repo, &repo, 0.0, None).unwrap();
    scriptura::queue::begin_attempt(&db, &repo);
    scriptura::queue::begin_attempt(&db, &repo);
    scriptura::queue::note(
        &db,
        &repo,
        "<i>lock</i> & 'busy' https://u:SENTINELQUEUE@example.com/a",
    );
    for path in ["/activity", "/"] {
        let r = fx.get(path).await;
        assert!(r.body.contains("待機中"), "{}", r.body);
        assert!(r.body.contains("data-activity-queue"), "{}", r.body);
        assert!(!r.body.contains("待機中の保守はありません"), "{}", r.body);
        assert!(r.body.contains("queued-repo"), "{}", r.body);
        assert!(r.body.contains("<dt>試行回数</dt><dd>2</dd>"), "{}", r.body);
        assert!(
            r.body.contains("<dt>待っている hook</dt><dd>なし</dd>"),
            "{}",
            r.body
        );
        assert!(!r.body.contains("<i>lock"), "{}", r.body);
        assert!(!r.body.contains("SENTINELQUEUE"), "{}", r.body);
        assert!(r.body.contains("lock"), "{}", r.body);
        assert!(
            r.body.contains("&lt;i&gt;lock") || r.body.contains("&#60;i&#62;lock"),
            "{}",
            r.body
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_origin_is_generic_and_activity_polling_keeps_the_idle_clock() {
    let mut fx = Fx::new().await;
    let state = login_as_resident(&mut fx).await;
    let guard = scriptura::activity::begin("weird<origin>", &fx.repo);
    let r = fx.get("/activity").await;
    assert!(r.body.contains("不明"), "{}", r.body);
    assert!(!r.body.contains("weird"), "{}", r.body);
    drop(guard);
    // /activity（GET の完全一致）は無操作の時間を延ばさず、ほかの GET は延ばす。
    // 待たずに最後の操作を 1 時間前へ動かし、「触れたか」を大きな差で比べる（負荷が高くても揺れない）。
    let old = Duration::from_secs(3600);
    let touched = Duration::from_secs(1800);
    state.set_idle_for_tests(old);
    assert!(state.idle_for() >= old);
    for path in ["/activity", "/activity?runs=1"] {
        let r = fx.get(path).await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(state.idle_for() >= old, "{path} が操作として数えられた");
        assert!(!r.headers.contains_key(header::SET_COOKIE), "{path}");
    }
    // 実行状況の自動更新（/jobs/{数字}/status、クエリ付きを含む）も同じ。存在しない job でも 404 のまま数えない。
    for path in ["/jobs/1/status", "/jobs/1/status?x=1"] {
        let r = fx.get(path).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{path}");
        assert!(state.idle_for() >= old, "{path} が操作として数えられた");
        assert!(!r.headers.contains_key(header::SET_COOKIE), "{path}");
    }
    // 除外は完全一致だけ。ページ本体・末尾のスラッシュ・エンコードされた数字は操作として数える。
    for path in ["/jobs/1", "/jobs/1/status/", "/jobs/%31/status"] {
        state.set_idle_for_tests(old);
        let _ = fx.get(path).await;
        assert!(state.idle_for() < touched, "{path} は操作として数える");
    }
    state.set_idle_for_tests(old);
    // Cookie なしの要求は操作ではない（従来どおり）。
    assert_eq!(
        fx.raw(get("/activity")).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert!(state.idle_for() >= old);
    assert_eq!(fx.get("/history").await.status, StatusCode::OK);
    assert!(state.idle_for() < touched, "ほかの GET は操作として数える");
    state.set_idle_for_tests(old);
    assert_eq!(fx.get("/activity/").await.status, StatusCode::NOT_FOUND);
    assert!(state.idle_for() < touched, "完全一致以外は除外しない");
}

/// `data-runs-latest` は、最新の保守履歴が変わると変わる（読み取り専用で、履歴が無ければ空）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn activity_fragment_marks_the_latest_run_so_the_page_can_refresh_history() {
    let fx = Fx::new().await;
    let latest = |body: &str| {
        Regex::new(r#"data-runs-latest="([^"]*)""#)
            .unwrap()
            .captures(body)
            .unwrap_or_else(|| panic!("data-runs-latest が無い: {body}"))[1]
            .to_string()
    };
    let r = fx.get("/activity").await;
    assert_eq!(latest(&r.body), "");
    assert!(!fx.base.join("state").exists(), "閲覧は DB を作らない");
    let page = fx.get("/").await;
    assert_eq!(latest(&page.body), "");

    // 履歴が付くと値が入り、新しい履歴が付くたびに変わる。概要の初期表示も同じ値。
    let db = scriptura::maintenance::open_state_db().unwrap();
    scriptura::runlog::record(&db, &sample_run("D:/any/repo", "unchanged", None)).unwrap();
    let first = latest(&fx.get("/activity").await.body);
    assert!(!first.is_empty());
    assert_eq!(latest(&fx.get("/").await.body), first);
    let with_runs = fx.get("/activity?runs=1").await.body;
    assert_eq!(latest(&with_runs), first);
    let parts: Vec<&str> = first.splitn(3, '-').collect();
    assert!(
        parts.len() == 3 && parts[0].parse::<i64>().is_ok() && parts[1] == "1",
        "id-attempts-finished_at: {first}"
    );
    scriptura::runlog::record(&db, &sample_run("D:/any/repo", "proposed", None)).unwrap();
    let second = latest(&fx.get("/activity").await.body);
    assert!(!second.is_empty() && second != first, "{first} {second}");
    // 同じ失敗が繰り返されて試行が増えるだけでも変わる。
    scriptura::runlog::record(&db, &sample_run("D:/any/repo", "failed", Some("x"))).unwrap();
    let third = latest(&fx.get("/activity").await.body);
    scriptura::runlog::record(&db, &sample_run("D:/any/repo", "failed", Some("x"))).unwrap();
    let fourth = latest(&fx.get("/activity").await.body);
    assert_ne!(third, fourth, "試行の増加で変わる");
}

// ---------------------------------------------------------------------------
// 常駐のログインの保存（`ui-sessions-<port>.json`）
// ---------------------------------------------------------------------------

fn sessions_file(fx: &Fx) -> PathBuf {
    fx.store.state_dir.join("ui-sessions-7468.json")
}

/// `name=value; ...` の組の値（トークン）。
fn cookie_token(cookie: &str) -> String {
    cookie
        .split(';')
        .next()
        .unwrap()
        .split_once('=')
        .unwrap()
        .1
        .to_string()
}

fn set_cookies(r: &Resp) -> Vec<String> {
    r.headers
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect()
}

/// 常駐でログインを保存する状態（再起動を表すときは、同じ状態フォルダーで作り直す）。画面を `fx` へ差し替える。
fn persistent_state(fx: &mut Fx) -> (AppState, String) {
    let (state, key) = AppState::new(fx.store.clone(), PORT);
    state.set_resident();
    state.adopt_sessions();
    fx.app = ui::router(state.clone());
    (state, key)
}

/// `/auth` を（任意の Cookie つきで）呼ぶ。
async fn auth_with(fx: &Fx, key: &str, cookie: Option<&str>) -> Resp {
    let mut req = get(&format!("/auth?key={key}"));
    if let Some(c) = cookie {
        req.headers_mut().insert(header::COOKIE, c.parse().unwrap());
    }
    fx.raw(req).await
}

fn csrf_values(body: &str) -> Vec<String> {
    Regex::new(r#"name="csrf" value="([^"]*)""#)
        .unwrap()
        .captures_iter(body)
        .map(|c| c[1].to_string())
        .collect()
}

fn derived_csrf(token: &str) -> String {
    key_digest(&format!("scriptura-csrf\0{token}"))
}

fn stored_hashes(fx: &Fx) -> Vec<String> {
    let v: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(sessions_file(fx)).unwrap()).unwrap();
    v["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h.as_str().unwrap().to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resident_login_survives_a_restart_with_the_same_cookie_and_csrf() {
    let mut fx = Fx::new().await;
    fs::create_dir_all(&fx.store.state_dir).unwrap();
    let (_state, key) = persistent_state(&mut fx);
    let r = auth_with(&fx, &key, None).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let cookies = set_cookies(&r);
    assert_eq!(cookies.len(), 1);
    let token = cookie_token(&cookies[0]);
    assert_eq!(token.len(), 64);
    assert_eq!(
        cookies[0],
        format!(
            "scriptura_resident_7468={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age=34560000"
        )
    );
    assert_eq!(ui::resident_cookie_name(PORT), "scriptura_resident_7468");
    let cookie = format!("scriptura_resident_7468={token}");
    fx.cookie = cookie.clone();
    let page = fx.get("/").await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let csrf = derived_csrf(&token);
    assert!(!csrf_values(&page.body).is_empty());
    assert!(csrf_values(&page.body).iter().all(|c| *c == csrf));
    fx.csrf = csrf.clone();
    // 画面の POST が通る。
    assert_eq!(
        fx.post("/language", &[("language", "ja")]).await.status,
        StatusCode::SEE_OTHER
    );

    // ファイルにはハッシュだけ（生のトークン・CSRF は載らない）。
    let text = fs::read_to_string(sessions_file(&fx)).unwrap();
    assert!(!text.contains(&token) && !text.contains(&csrf), "{text}");
    assert_eq!(stored_hashes(&fx), vec![key_digest(&token)]);

    // 再起動（同じ状態フォルダーで作り直す）: 同じ Cookie の GET が 200、再起動前のページの csrf の POST も通る。
    let (_state, _key) = persistent_state(&mut fx);
    let again = fx.get("/").await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
    assert!(csrf_values(&again.body).iter().all(|c| *c == csrf));
    assert_eq!(
        fx.post("/language", &[("language", "en")]).await.status,
        StatusCode::SEE_OTHER
    );

    // 別の Cookie は拒否される。別セッションの csrf も拒否される。
    let mut req = get("/");
    req.headers_mut().insert(
        header::COOKIE,
        format!("scriptura_resident_7468={}", "0".repeat(64))
            .parse()
            .unwrap(),
    );
    assert_eq!(fx.raw(req).await.status, StatusCode::UNAUTHORIZED);
    let (state, _) = persistent_state(&mut fx);
    let second = auth_with(&fx, &state.issue_key(), None).await;
    let token2 = cookie_token(&set_cookies(&second)[0]);
    assert_ne!(token2, token);
    assert_eq!(stored_hashes(&fx).len(), 2);
    let req = Request::post("/language")
        .header(header::HOST, HOST)
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!(
            "csrf={}&language=ja",
            derived_csrf(&token2)
        )))
        .unwrap();
    assert_eq!(fx.raw(req).await.status, StatusCode::FORBIDDEN);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resident_cookie_is_renewed_on_screens_but_not_on_activity_or_posts() {
    let mut fx = Fx::new().await;
    fs::create_dir_all(&fx.store.state_dir).unwrap();
    let (_state, key) = persistent_state(&mut fx);
    let token = cookie_token(&set_cookies(&auth_with(&fx, &key, None).await)[0]);
    fx.cookie = format!("scriptura_resident_7468={token}");
    fx.csrf = derived_csrf(&token);
    let before = fs::read(sessions_file(&fx)).unwrap();
    let renewed = format!(
        "scriptura_resident_7468={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age=34560000"
    );
    for path in ["/", "/repos", "/settings/app", "/missing"] {
        let r = fx.get(path).await;
        assert_eq!(set_cookies(&r), vec![renewed.clone()], "{path}");
    }
    // 概要の自動更新は付け直さない。GET はファイルを書かない。
    assert!(set_cookies(&fx.get("/activity").await).is_empty());
    assert_eq!(fs::read(sessions_file(&fx)).unwrap(), before);
    // 言語の Cookie と併存する（言語の選択の応答は言語の Cookie だけ。付け直しは GET だけ）。
    let post = fx.post("/language", &[("language", "ja")]).await;
    let cookies = set_cookies(&post);
    assert_eq!(cookies.len(), 1);
    assert!(
        cookies[0].starts_with("scriptura-language-7468=ja"),
        "{cookies:?}"
    );
    fx.cookie = format!("{}; scriptura-language-7468=en", fx.cookie);
    let page = fx.get("/").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("lang=\"en\""), "{}", page.body);
    assert_eq!(set_cookies(&page), vec![renewed]);
    // 同名の Cookie が複数あっても、どれかが一致すればよい。
    fx.cookie = format!(
        "scriptura_resident_7468={}; scriptura_resident_7468={token}",
        "1".repeat(64)
    );
    assert_eq!(fx.get("/").await.status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_screen_embeds_the_csrf_of_its_own_request() {
    let mut fx = Fx::new().await;
    fs::create_dir_all(&fx.store.state_dir).unwrap();
    let (state, key) = persistent_state(&mut fx);
    let token_a = cookie_token(&set_cookies(&auth_with(&fx, &key, None).await)[0]);
    let token_b = cookie_token(&set_cookies(&auth_with(&fx, &state.issue_key(), None).await)[0]);
    for token in [&token_a, &token_b] {
        fx.cookie = format!("scriptura_resident_7468={token}");
        fx.csrf = derived_csrf(token);
        for path in [
            "/",
            "/repos",
            "/settings/documents",
            "/settings/documents?tab=kinds&open=new",
            "/settings/worker",
            "/settings/app",
            "/settings/history",
            "/history",
            "/doctor",
            "/no-such-page",
        ] {
            let r = fx.get(path).await;
            let found = csrf_values(&r.body);
            assert!(!found.is_empty(), "{path}");
            assert!(found.iter().all(|c| *c == fx.csrf), "{path}: {found:?}");
        }
    }
    // 二段階確認の画面（spawn_blocking をまたぐ経路を含む）と、確認後の保存も同じ値で通る。
    let repo = fx.repo.clone();
    fx.enable(&repo).await;
    let rev = fx.revision();
    let other = fx.base.join("other");
    fs::create_dir_all(&other).unwrap();
    let other = other.to_string_lossy().into_owned();
    let r = fx
        .post(
            "/repos/watch/add",
            &[("revision", rev.as_str()), ("path", other.as_str())],
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let found = csrf_values(&r.body);
    assert!(
        !found.is_empty() && found.iter().all(|c| *c == fx.csrf),
        "{}",
        r.body
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_existing_valid_cookie_is_continued_and_the_list_is_capped_at_sixteen() {
    let mut fx = Fx::new().await;
    fs::create_dir_all(&fx.store.state_dir).unwrap();
    let (state, key) = persistent_state(&mut fx);
    let first = set_cookies(&auth_with(&fx, &key, None).await)[0].clone();
    let token = cookie_token(&first);
    let cookie = format!("scriptura_resident_7468={token}");
    // 有効な Cookie を持つ /auth は、同じトークンを継続して、増やさない。
    let again = auth_with(&fx, &state.issue_key(), Some(&cookie)).await;
    assert_eq!(set_cookies(&again), vec![first]);
    assert_eq!(stored_hashes(&fx).len(), 1);
    // 無効な Cookie を持つ /auth は、新しく発行する。
    let stale = format!("scriptura_resident_7468={}", "2".repeat(64));
    auth_with(&fx, &state.issue_key(), Some(&stale)).await;
    assert_eq!(stored_hashes(&fx).len(), 2);
    // 上限 16 件。超えたら最も古いものから捨てる。
    for _ in 0..20 {
        auth_with(&fx, &state.issue_key(), None).await;
    }
    let hashes = stored_hashes(&fx);
    assert_eq!(hashes.len(), 16);
    assert!(!hashes.contains(&key_digest(&token)));
    fx.cookie = cookie;
    assert_eq!(fx.get("/").await.status, StatusCode::UNAUTHORIZED);
    // 再起動しても 16 件のまま読める。
    let (_state, _key) = persistent_state(&mut fx);
    assert_eq!(stored_hashes(&fx), hashes);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_session_files_count_as_none_are_not_rewritten_at_startup_and_are_remade_on_login()
{
    let mut fx = Fx::new().await;
    fs::create_dir_all(&fx.store.state_dir).unwrap();
    let hash = key_digest("x");
    let valid = |port: u16, hashes: &[String]| {
        serde_json::json!({"port": port, "sessions": hashes}).to_string()
    };
    let token = "3".repeat(64);
    let good = key_digest(&token);
    let bad_files = [
        "not json".to_string(),
        valid(7469, std::slice::from_ref(&good)),
        valid(PORT, &[good.to_uppercase()]),
        valid(PORT, &["abc".to_string()]),
        valid(PORT, &vec![good.clone(); 17]),
        format!(r#"{{"port":{PORT},"sessions":["{good}"],"extra":1}}"#),
        format!(r#"{{"port":{PORT},"sessions":["{}"]}}"#, "a".repeat(5000)),
    ];
    assert_ne!(hash, good);
    for text in bad_files {
        fs::write(sessions_file(&fx), &text).unwrap();
        let (state, _key) = persistent_state(&mut fx);
        fx.cookie = format!("scriptura_resident_7468={token}");
        assert_eq!(fx.get("/").await.status, StatusCode::UNAUTHORIZED, "{text}");
        assert_eq!(fs::read_to_string(sessions_file(&fx)).unwrap(), text);
        // 次のログインで作り直す。
        let r = auth_with(&fx, &state.issue_key(), None).await;
        let new = cookie_token(&set_cookies(&r)[0]);
        assert_eq!(stored_hashes(&fx), vec![key_digest(&new)], "{text}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_are_not_stored_without_a_state_folder_and_the_login_still_works_in_memory() {
    let mut fx = Fx::new().await;
    assert!(!fx.store.state_dir.exists());
    let (_state, key) = persistent_state(&mut fx);
    let r = auth_with(&fx, &key, None).await;
    let token = cookie_token(&set_cookies(&r)[0]);
    fx.cookie = format!("scriptura_resident_7468={token}");
    assert_eq!(fx.get("/").await.status, StatusCode::OK);
    assert!(!fx.store.state_dir.exists(), "状態フォルダーを作らない");
    // 保存されていないので、再起動すると失効する。
    let (_state, _key) = persistent_state(&mut fx);
    assert_eq!(fx.get("/").await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_and_unsaved_resident_starts_keep_the_per_process_login() {
    let mut fx = Fx::new().await;
    fs::create_dir_all(&fx.store.state_dir).unwrap();
    // 通常起動（`Fx::new` のログイン）: 従来の名前で、Max-Age なし、付け直しなし、ファイルなし。
    assert!(fx.cookie.starts_with("scriptura_session_7468="));
    let page = fx.get("/").await;
    assert!(set_cookies(&page).is_empty());
    assert!(!sessions_file(&fx).exists());
    let (state, key) = AppState::new(fx.store.clone(), PORT);
    fx.app = ui::router(state.clone());
    let r = auth_with(&fx, &key, None).await;
    let cookie = set_cookies(&r)[0].clone();
    assert!(!cookie.contains("Max-Age"), "{cookie}");
    assert!(cookie.starts_with("scriptura_session_7468="));
    // 常駐でも `adopt_sessions` を呼ばなければ（`--port 0` の起動）従来どおり。
    let (state, key) = AppState::new(fx.store.clone(), PORT);
    state.set_resident();
    fx.app = ui::router(state.clone());
    let cookie = set_cookies(&auth_with(&fx, &key, None).await)[0].clone();
    assert!(!cookie.contains("Max-Age"), "{cookie}");
    assert!(cookie.starts_with("scriptura_session_7468="));
    // 常駐でなければ `adopt_sessions` は何もしない。
    let (state, key) = AppState::new(fx.store.clone(), PORT);
    state.adopt_sessions();
    fx.app = ui::router(state.clone());
    let cookie = set_cookies(&auth_with(&fx, &key, None).await)[0].clone();
    assert!(cookie.starts_with("scriptura_session_7468="));
    assert!(!sessions_file(&fx).exists());
    // 保存する常駐は、通常起動の Cookie を受け付けない（名前が違う）。
    let (_state, _key) = persistent_state(&mut fx);
    fx.cookie = cookie.split(';').next().unwrap().to_string();
    assert_eq!(fx.get("/").await.status, StatusCode::UNAUTHORIZED);
}

fn instance_of(r: &Resp) -> Option<String> {
    r.headers
        .get("x-scriptura-instance")
        .map(|v| v.to_str().unwrap().to_string())
}

/// 認証済みの応答だけがプロセスの識別子を返す（再起動で変わる）。未認証の応答には付かない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authenticated_responses_carry_a_per_process_instance_id() {
    let mut fx = Fx::new().await;
    fs::create_dir_all(&fx.store.state_dir).unwrap();
    let (_state, key) = persistent_state(&mut fx);
    let auth = auth_with(&fx, &key, None).await;
    assert_eq!(instance_of(&auth), None, "/auth の応答には付けない");
    let token = cookie_token(&set_cookies(&auth)[0]);
    fx.cookie = format!("scriptura_resident_7468={token}");
    fx.csrf = derived_csrf(&token);
    let first = instance_of(&fx.get("/").await).expect("認証済みの GET");
    assert_eq!(first.len(), 64);
    assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(!first.contains(&token) && first != fx.csrf);
    assert_eq!(instance_of(&fx.get("/activity").await), Some(first.clone()));
    assert_eq!(
        instance_of(&fx.post("/language", &[("language", "ja")]).await),
        Some(first.clone())
    );
    assert_eq!(instance_of(&fx.get("/assets/app.css").await), None);
    let mut anon = get("/");
    anon.headers_mut()
        .insert(header::ACCEPT_LANGUAGE, "ja".parse().unwrap());
    let denied = fx.raw(anon).await;
    assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
    assert_eq!(instance_of(&denied), None);
    // 再起動すると、同じ Cookie のまま識別子だけが変わる。
    let (_state, _key) = persistent_state(&mut fx);
    let page = fx.get("/").await;
    assert_eq!(page.status, StatusCode::OK);
    let second = instance_of(&page).unwrap();
    assert_ne!(first, second);
}

/// 保存の読み取りが NotFound 以外で失敗したときは、その起動では保存を使わず（上書きせず）、メモリーだけで続ける。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_sessions_file_disables_saving_for_that_start() {
    let mut fx = Fx::new().await;
    fs::create_dir_all(&fx.store.state_dir).unwrap();
    // ファイルの場所にフォルダーがある（読み取りは NotFound 以外のエラーになる）。
    fs::create_dir(sessions_file(&fx)).unwrap();
    let (_state, key) = persistent_state(&mut fx);
    let r = auth_with(&fx, &key, None).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    fx.cookie = format!(
        "scriptura_resident_7468={}",
        cookie_token(&set_cookies(&r)[0])
    );
    assert_eq!(fx.get("/").await.status, StatusCode::OK);
    assert!(sessions_file(&fx).is_dir(), "置き換えない");
    let names: Vec<_> = fs::read_dir(&fx.store.state_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["ui-sessions-7468.json"], "一時ファイルも残さない");
}

/// 画面の JS の契約（実行はしない）: 401 の後の復帰で再読み込み・入力中は注記・再起動の識別子による検知。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn script_recovers_after_unauthorized_and_detects_restarts_by_instance_id() {
    let fx = Fx::new().await;
    let js = fx.get("/assets/app.js").await.body;
    for needle in [
        "location.reload()",
        "wasUnauthorized",
        "formsChanged",
        "x-scriptura-instance",
    ] {
        assert!(js.contains(needle), "{needle}");
    }
    assert!(!js.contains("stopped = true"));
    // すべての fetch は期限を持つ（応答が返らないと画面が止まったままになる）。
    let calls: Vec<&str> = js.split("await fetch(").skip(1).collect();
    assert_eq!(calls.len(), js.matches("fetch(").count());
    for call in calls {
        let call = &call[..call.find(");").unwrap()];
        assert!(call.contains("signal: AbortSignal.timeout("), "{call}");
    }
    // 期限切れは「サーバーが落ちた」とは扱わない（遅い旧サーバーを再起動済みと誤認しないため）。
    assert!(js.contains(r#"error.name !== "TimeoutError""#), "{js}");
    let page = fx.get("/").await;
    assert!(page.body.contains("data-reload=\""), "{}", page.body);
}

/// 種類の上限まで書いた表は保存できる。本文の上限（4 MiB）を超える送信は 413。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_at_the_kind_limits_is_saved_and_oversized_bodies_are_rejected() {
    let fx = Fx::new().await;
    let mut c = Config::initial();
    for i in 0..20 {
        c.kinds.insert(
            format!("extra-{i}"),
            config::KindSettings {
                guidance: Some("あ".repeat(1000)),
                instructions: Some("い".repeat(2000)),
                required_headings: (0..20)
                    .map(|j| format!("## {}{j:02}", "う".repeat(190)))
                    .collect(),
                paths: vec![format!("docs/EXTRA{i}.md")],
                ..Default::default()
            },
        );
    }
    config::save_to(&fx.store.config_file, &c).unwrap();
    let page = fx.get(KINDS_TAB).await;
    let mut pairs = form_pairs(&page.body, KINDS_ACTION);
    set_pair(&mut pairs, "k.extra-0.instructions", "短くした");
    let r = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(
        fx.config().kinds["extra-0"].instructions.as_deref(),
        Some("短くした")
    );
    set_pair(&mut pairs, "padding", &"a".repeat(4 * 1024 * 1024));
    let r = fx.post_exact(KINDS_ACTION, &pairs).await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
}

/// 手で入力した不正な URL・表示の選択の値にも、辞書の文言の画面で答える。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_urls_and_preferences_are_answered_with_dictionary_pages() {
    let fx = Fx::new().await;
    for path in ["/jobs/abc", "/jobs/abc/status"] {
        let r = fx.get(path).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{path}");
        assert!(r.body.contains("ページが見つかりません。"), "{}", r.body);
    }
    for path in [
        "/?msg=a&msg=b",
        "/repos?msg=a&msg=b",
        "/settings/documents?tab=a&tab=b",
        "/history?repo=a&repo=b",
        "/activity?runs=1&runs=1",
    ] {
        let r = fx.get(path).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{path}: {}", r.body);
        assert!(
            r.body.contains("URL の指定が正しくありません。"),
            "{}",
            r.body
        );
    }
    // ログイン前の /auth は、CSRF を含まない素の画面で答える。
    let r = fx.raw(get("/auth?key=a&key=b")).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(
        r.body.contains("URL の指定が正しくありません。"),
        "{}",
        r.body
    );
    assert!(!r.body.contains(&fx.csrf), "{}", r.body);
    for (path, name) in [("/language", "language"), ("/theme", "theme")] {
        let r = fx.post(path, &[(name, "xx")]).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{path}");
        assert!(
            r.body
                .contains("指定された表示言語またはテーマは使えません。"),
            "{}",
            r.body
        );
    }
}

/// 文字数・バイト数の目安は、欄の id で結び付ける（1 画面に同じ名前の欄が複数あっても取り違えない）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn text_limits_have_counters_bound_by_id() {
    let fx = Fx::new().await;
    config::save_to(&fx.store.config_file, &kind_rows_full_config()).unwrap();
    let common = fx.get("/settings/documents").await.body;
    let kinds = fx.get(KINDS_TAB).await.body;
    for (body, id) in [
        (&common, "common-instructions"),
        (&kinds, "k-architecture-guidance"),
        (&kinds, "k-architecture-instructions"),
        (&kinds, "k-agents-instructions"),
        (&kinds, "template_architecture"),
    ] {
        let separator = if id.starts_with("template_") {
            '_'
        } else {
            '-'
        };
        let count = format!("{id}{separator}count");
        assert!(body.contains(&format!(r#" id="{id}""#)), "{id}\n{body}");
        assert!(
            body.contains(&format!(r#"aria-describedby="{count}""#)),
            "{id}\n{body}"
        );
        // 1 文字ごとの読み上げを鳴らさない（欄の説明としてだけ読む）。
        assert!(
            body.contains(&format!(
                r#"<span class="counter" id="{count}" data-for="{id}" aria-hidden="true">"#
            )),
            "{id}\n{body}"
        );
    }
    let js = fx.get("/assets/app.js").await.body;
    assert!(js.contains("getElementById(counter.dataset.for)"), "{js}");
}

/// 種類の表の欄は、種類名と欄名の両方を名前に持つ。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_table_fields_are_named_by_kind_and_column() {
    let fx = Fx::new().await;
    let body = fx.get(KINDS_TAB).await.body;
    let ids: Vec<&str> = body
        .split(" id=\"")
        .skip(1)
        .map(|s| &s[..s.find('"').unwrap()])
        .collect();
    let labelled = Regex::new(r#"<(?:input|select)[^>]*name="(k\.([a-z]+)\.(max_chars|max_bytes|timing_when|allow_split|split_hint_percent))"[^>]*>"#)
        .unwrap();
    let by = Regex::new(r#"aria-labelledby="([^"]+)""#).unwrap();
    let mut seen = 0;
    for c in labelled.captures_iter(&body) {
        let refs = by.captures(&c[0]).unwrap_or_else(|| panic!("{}", &c[0]));
        let refs: Vec<&str> = refs[1].split(' ').collect();
        assert_eq!(refs.len(), 2, "{}", &c[0]);
        assert_eq!(refs[0], format!("kind_name_{}", &c[2]), "{}", &c[0]);
        for id in refs {
            assert_eq!(ids.iter().filter(|x| **x == id).count(), 1, "{id}");
        }
        seen += 1;
    }
    assert!(seen >= 10, "{seen}");
}

/// 内部情報の公開の段階は辞書の文言にし、生の値も添える。知らない値は生の値のまま出す。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publication_phases_are_translated_with_the_raw_value_kept() {
    let fx = Fx::new().await;
    let root = fx.enable(&fx.repo).await;
    let (publication, _) = scriptura::maintenance::publication_paths(Path::new(&root));
    fs::create_dir_all(publication.parent().unwrap()).unwrap();
    fs::write(
        &publication,
        serde_json::json!({
            "phase": "push_pending",
            "history": [{"phase": "from_the_future", "at": 1.0}],
        })
        .to_string(),
    )
    .unwrap();
    let body = fx.get(&view_path(&root)).await.body;
    assert!(
        body.contains("<strong>push 待ち</strong> <code>push_pending</code>"),
        "{body}"
    );
    assert!(body.contains("<code>from_the_future</code>"), "{body}");
}

/// フォルダーの入力例は OS の書式にする。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_path_examples_follow_the_os() {
    let fx = Fx::new().await;
    let body = fx.get("/watch").await.body;
    let base = if cfg!(windows) {
        r"D:\Dev"
    } else if cfg!(target_os = "macos") {
        "/Users/you/Dev"
    } else {
        "/home/you/Dev"
    };
    assert!(body.contains(&format!(r#"placeholder="{base}""#)), "{body}");
    assert_eq!(body.matches(&format!(r#"placeholder="{base}"#)).count(), 3);
}

/// 種類の id から作る要素の id は、紛らわしい id の種類が並んでも重ならない（id は `_` を使えないので区切りにする）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kinds_tab_element_ids_stay_unique_for_confusable_kind_ids() {
    let fx = Fx::new().await;
    let mut c = Config::initial();
    for id in ["foo", "foo-count", "title-foo", "name-foo", "col-timing"] {
        c.kinds.insert(
            id.into(),
            config::KindSettings {
                guidance: Some("x".into()),
                paths: vec![format!("docs/{id}.md")],
                template: Some(format!("templates/{id}.md")),
                ..Default::default()
            },
        );
    }
    config::save_to(&fx.store.config_file, &c).unwrap();
    let body = fx.get(KINDS_TAB).await.body;
    assert!(body.contains(r#"form="kind-template_title-foo""#), "{body}");
    let mut seen = std::collections::BTreeSet::new();
    let repeated: Vec<&str> = body
        .split(" id=\"")
        .skip(1)
        .map(|s| &s[..s.find('"').unwrap()])
        .filter(|id| !seen.insert(*id))
        .collect();
    assert!(repeated.is_empty(), "{repeated:?}");
}
