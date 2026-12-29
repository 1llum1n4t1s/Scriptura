// 管理画面（`scriptura ui`）。
//
// 方式: axum + askama の SSR。静的な CSS・フォントと少量の JS は実行ファイルへ埋め込み、CDN は使わない。
// 既定は常駐しない: `scriptura ui` で起動し、Ctrl+C／画面の「終了」（POST + CSRF）／60 分無操作で終わる。
// `--tray` を付けると、タスクトレイ（Windows）・メニューバー（macOS）に常駐する（`tray`）。常駐は無操作で
// 終了せず、セッションも失効させない（開いたままのタブのログインが切れない）。アイコンの「開く」のたびに使い捨て鍵を発行し直す。
// 更新のインストールで常駐が再起動するときは、`handoff` の引き継ぎ鍵（ハッシュだけをファイルに置く）で新しい版へ自動で入り直す。
// 常駐でポートの引数が 0 でないときは、さらに `sessions` が、ログインを再起動・PC の再起動・ブラウザーの終了をまたいで保つ
// （専用の Cookie `scriptura_resident_<port>`（400 日）のトークンの SHA-256 だけを状態フォルダーへ最大 16 件置き、CSRF はトークンから導く。
// ピン止めしたタブのため）。通常起動は従来どおりプロセスごとのログイン（Max-Age なし）。
//
// 設計上の要点:
// - hook の経路とは独立。hook は画面の有無を一切見ない。画面が触るのは設定ファイル（ops 経由の書き込み）、
//   状態 DB の読み取り（読み取り専用で開く）、doctor の診断だけ。
// - tokio ランタイムは `run` の中でだけ作る（hook・CLI の経路では初期化しない）。
// - 保護はすべて `guard` の 1 か所に集める（Host → Origin／Sec-Fetch-Site → Cookie → CSRF）。
//   ハンドラ個別の検査にすると、新しい POST を足したときに漏れるため。
// - 危険な変更の二段階確認は `confirm` の純粋関数 `dangers(before, after)` で設定の差分から判定する
//   （フォームごとのフラグにしない）。設定を変えない危険操作（run-now の push）は固定で足す。
// - 閲覧（GET）は副作用なし。状態フォルダー・DB・ロックを作らない。
// - 応答に秘密値を出さない。remote URL は正規化済み（host/owner/repo）だけ、エンジン由来の自由文は
//   資格情報らしい部分を伏せてから出す（`views::redact`）。
use std::{
    collections::HashMap,
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Router, middleware,
    routing::{get, post},
};

use crate::config::Store;

mod confirm;
mod extract;
mod guard;
mod handlers;
mod handoff;
pub mod locale;
pub mod models;
mod read;
mod sessions;
#[cfg(any(windows, target_os = "macos"))]
mod tray;
mod views;

pub use confirm::{dangers, line_diff};
pub use guard::{SESSION_COOKIE, session_cookie_name};
pub use sessions::resident_cookie_name;

/// 既定のポート（Skilvella の 7465 と重ならない値）。
pub const DEFAULT_PORT: u16 = 7468;
/// 無操作でこの時間が過ぎたら終了する。
pub const IDLE_LIMIT: Duration = Duration::from_secs(60 * 60);
/// 常駐中に発行し直す使い捨て鍵の有効期間（ブラウザーが開くまでの猶予）。
pub const KEY_TTL: Duration = Duration::from_secs(5 * 60);
/// 二段階確認の nonce の有効期間。
pub const NONCE_TTL: Duration = Duration::from_secs(10 * 60);

/// 画面全体で共有する状態。`Clone` は Arc の複製だけ。
#[derive(Clone)]
pub struct AppState(Arc<Inner>);

/// `AppState` の中身（フィールドは crate 内だけで使う）。
pub struct Inner {
    /// 設定ファイルと状態フォルダー（書き込みはすべて ops に渡す）。
    pub(crate) store: Store,
    /// 受け付ける Host（`127.0.0.1:<port>` / `localhost:<port>`）。
    pub(crate) hosts: [String; 2],
    /// 受け付ける Origin（`http://` + hosts）。
    pub(crate) origins: [String; 2],
    /// セッション Cookie の値と CSRF トークン。保存しない起動（通常起動・`--port 0` の常駐）では、起動から終了までの
    /// プロセスごとの値で、失効しない。ログインを保存する常駐（`sessions`）では使わない（Cookie と CSRF は一覧と提示された値から決まる）。
    creds: Mutex<Creds>,
    /// 使い捨て鍵。一度交換したら None になり、二度目は無効。常駐ではトレイの「開く」のたびに置き換える。
    auth_key: Mutex<Option<AuthKey>>,
    /// 更新のインストールの後、新しい版が起動時に引き継ぐ鍵（ハッシュだけ）。`auth_key` とは別の枠で、
    /// トレイの「開く」が発行する鍵と互いに無効化しない。一度交換したら None。
    handoff: Mutex<Option<Handoff>>,
    /// 常駐でログインを保存する設定のときの、有効なセッションの一覧（None は保存しない通常のログイン）。
    /// 読み・追加・ファイルへの書き込みはこの 1 つの Mutex の下で行う。
    sessions: Mutex<Option<sessions::Sessions>>,
    /// このプロセスの識別子（起動ごとの乱数。秘密ではない。認証済みの応答ヘッダーで返し、ページが再起動を検知する）。
    instance: String,
    /// 二段階確認の nonce（nonce → 結び付けた内容の SHA-256 と期限）。
    pub(crate) nonces: Mutex<HashMap<String, confirm::Pending>>,
    /// run-now のバックグラウンドジョブ。
    pub(crate) jobs: Mutex<handlers::Jobs>,
    /// 最後に操作された時刻（60 分無操作で終了する判定に使う）。
    pub(crate) last_activity: Mutex<Instant>,
    /// 画面の「終了」で通知する。
    pub(crate) shutdown: tokio::sync::Notify,
    /// 常駐（`--tray`）か。常駐は無操作でも終了せずログインも失効させないが、コンソールの URL が無いため、
    /// 401 画面とフッターの文言を常駐用に切り替える。通常起動では false のまま。
    resident: AtomicBool,
}

/// セッション Cookie の値と CSRF トークン（どちらも乱数。全フォームに CSRF を埋め込み、全 POST で定数時間比較する）。
struct Creds {
    session: String,
    csrf: String,
}

/// 使い捨て鍵と期限。起動時の鍵は期限なし（従来どおり、標準出力の URL を後から開ける）。
/// 常駐中に発行し直す鍵は [`KEY_TTL`] で失効する（開かれなかった鍵を残さない）。
struct AuthKey {
    value: String,
    expires: Option<Instant>,
}

/// 引き継ぎ鍵のハッシュ（SHA-256 の 16 進）と期限。
struct Handoff {
    sha256: String,
    expires: Instant,
}

/// 更新のインストールの排他（印はジョブ一覧のロックの下に持つ）。破棄すると解放される。
/// [`InstallGuard::keep`] で手放すと、印を下ろさない（適用に進んだ後は再起動まで下ろさない）。
pub(crate) struct InstallGuard {
    state: AppState,
    keep: bool,
}

impl InstallGuard {
    /// 印を下ろさずに手放す。
    pub(crate) fn keep(mut self) {
        self.keep = true;
    }
}

impl Drop for InstallGuard {
    fn drop(&mut self) {
        if !self.keep {
            self.state
                .jobs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .set_installing(false);
        }
    }
}

/// [`AppState::begin_install`] の結果。
pub(crate) enum InstallStart {
    Started(InstallGuard),
    /// 別のインストールが進行中。
    Busy,
    /// 「今すぐ保守」が実行中。
    Jobs,
}

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl AppState {
    /// 状態を作る。戻り値の 2 つ目は使い捨て鍵（`/auth?key=…` で一度だけ使える）。
    /// `port` は Host・Origin の検査に使う（`--port 0` のときは bind 後の実ポートを渡す）。
    pub fn new(store: Store, port: u16) -> (Self, String) {
        let key = guard::random_token();
        let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
        let origins = [
            format!("http://{}", hosts[0]),
            format!("http://{}", hosts[1]),
        ];
        let inner = Inner {
            store,
            hosts,
            origins,
            creds: Mutex::new(Creds {
                session: guard::random_token(),
                csrf: guard::random_token(),
            }),
            auth_key: Mutex::new(Some(AuthKey {
                value: key.clone(),
                expires: None,
            })),
            handoff: Mutex::new(None),
            sessions: Mutex::new(None),
            instance: guard::random_token(),
            nonces: Mutex::new(HashMap::new()),
            jobs: Mutex::new(handlers::Jobs::default()),
            last_activity: Mutex::new(Instant::now()),
            shutdown: tokio::sync::Notify::new(),
            resident: AtomicBool::new(false),
        };
        (Self(Arc::new(inner)), key)
    }

    /// 常駐として動いていることを記録する（`run_resident` が、サーバーを起動する前に呼ぶ）。
    pub fn set_resident(&self) {
        self.resident.store(true, Ordering::SeqCst);
    }

    /// 常駐として動いているか。
    pub(crate) fn is_resident(&self) -> bool {
        self.resident.load(Ordering::SeqCst)
    }

    /// 待ち受けのポート（Host の値から取る。言語の Cookie の名前に使う）。
    pub(crate) fn port(&self) -> u16 {
        self.hosts[0]
            .rsplit_once(':')
            .and_then(|(_, p)| p.parse().ok())
            .unwrap_or(0)
    }

    /// 今のセッション Cookie の値。
    pub(crate) fn session(&self) -> String {
        self.creds
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .session
            .clone()
    }

    /// 常駐のログインの保存を有効にする（`run_resident` が、サーバーを起動する前に、引数のポートが 0 でないときだけ呼ぶ）。
    /// 状態フォルダーの `ui-sessions-<port>.json` を読む（壊れていれば「保存なし」。書き換えない）。
    /// 常駐でない・ポートが 0 なら何もしない。
    pub fn adopt_sessions(&self) {
        if !self.is_resident() || self.port() == 0 {
            return;
        }
        *self.sessions.lock().unwrap_or_else(|p| p.into_inner()) =
            Some(sessions::Sessions::load(&self.store.state_dir, self.port()));
    }

    /// このプロセスの識別子。
    pub(crate) fn instance(&self) -> &str {
        &self.instance
    }

    /// 要求のログインを照合する。保存する設定では、同名の Cookie のどれかが一覧と一致すればよい。
    pub(crate) fn authenticate(&self, headers: &axum::http::HeaderMap) -> Option<guard::Login> {
        let slot = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(list) = slot.as_ref() {
            let name = sessions::resident_cookie_name(self.port());
            return guard::cookie_values(headers, &name)
                .into_iter()
                .find(|v| list.contains(v))
                .map(|token| guard::Login {
                    csrf: sessions::csrf_for(token),
                    token: Some(token.to_string()),
                });
        }
        drop(slot);
        let session = self.session();
        let name = guard::session_cookie_name(self.port());
        guard::cookie_values(headers, &name)
            .into_iter()
            .any(|v| guard::same(v, &session))
            .then(|| guard::Login {
                csrf: self.csrf(),
                token: None,
            })
    }

    /// `/auth` 成功時の Set-Cookie の値。保存する設定では、既に有効なセッションの Cookie を持つ要求はそれを継続し
    /// （増やさない）、無ければ新しいトークンを発行して一覧へ足す（読み・追加・書きは 1 つの Mutex の下）。
    pub(crate) fn login_cookie(&self, headers: &axum::http::HeaderMap) -> String {
        let mut slot = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let Some(list) = slot.as_mut() else {
            drop(slot);
            return format!(
                "{}={}; HttpOnly; SameSite=Strict; Path=/",
                guard::session_cookie_name(self.port()),
                self.session()
            );
        };
        let name = sessions::resident_cookie_name(self.port());
        let existing = guard::cookie_values(headers, &name)
            .into_iter()
            .find(|v| list.contains(v))
            .map(str::to_string);
        let token = existing.unwrap_or_else(|| list.issue());
        sessions::cookie_header(self.port(), &token)
    }

    /// 今の CSRF トークン。
    pub(crate) fn csrf(&self) -> String {
        self.creds
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .csrf
            .clone()
    }

    /// 使い捨て鍵を照合する。一致して期限内なら鍵を消して true（一度だけ有効）。
    /// 期限切れの鍵は、照合の成否にかかわらず消す。
    pub(crate) fn redeem_key(&self, given: &str) -> bool {
        let mut slot = self.auth_key.lock().unwrap_or_else(|p| p.into_inner());
        let Some(key) = slot.as_ref() else {
            return false;
        };
        if key.expires.is_some_and(|at| Instant::now() >= at) {
            *slot = None;
            return false;
        }
        if guard::same(&key.value, given) {
            *slot = None;
            return true;
        }
        false
    }

    /// 使い捨て鍵を発行し直す（常駐中のトレイの「開く」）。未使用の古い鍵は置き換わって無効になり、
    /// 新しい鍵も [`KEY_TTL`] で失効する。操作として記録する（発行直後に無操作の失効が鍵を消さないように）。
    pub fn issue_key(&self) -> String {
        self.issue_key_for(KEY_TTL)
    }

    /// [`AppState::issue_key`] の期限を指定する版（テストが期限切れを確かめるために使う）。
    pub fn issue_key_for(&self, ttl: Duration) -> String {
        let value = guard::random_token();
        *self.auth_key.lock().unwrap_or_else(|p| p.into_inner()) = Some(AuthKey {
            value: value.clone(),
            expires: Some(Instant::now() + ttl),
        });
        self.touch();
        value
    }

    /// 更新のインストールの前に、引き継ぎ鍵を作ってハッシュだけをファイルへ書く。鍵は呼び出し元が JSON 応答にだけ載せる。
    /// 書けなければ None（従来どおりトレイから開き直す）。
    pub(crate) fn issue_handoff(&self) -> Option<String> {
        let key = guard::random_token();
        handoff::write(
            &self.store.state_dir,
            &key,
            self.port(),
            crate::app_update::now_unix(),
        )
        .is_ok()
        .then_some(key)
    }

    /// 自分が書いた引き継ぎのファイルを消す（適用に進まなかったとき）。ハッシュが `key` と一致するものだけを消す。
    pub(crate) fn withdraw_handoff(&self, key: &str) {
        handoff::remove_owned(&self.store.state_dir, key);
    }

    /// 更新のインストールの排他を取る。進行中なら None（鍵もファイルも触らない）。戻り値を手放すと
    /// （失敗・panic の巻き戻しでも）解放される。
    pub(crate) fn begin_install(&self) -> InstallStart {
        let mut jobs = self.jobs.lock().unwrap_or_else(|p| p.into_inner());
        if jobs.installing() {
            InstallStart::Busy
        } else if jobs.running() > 0 {
            InstallStart::Jobs
        } else {
            jobs.set_installing(true);
            InstallStart::Started(InstallGuard {
                state: self.clone(),
                keep: false,
            })
        }
    }

    /// ログインを保存する常駐か（`sessions` が有効）。
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn saves_logins(&self) -> bool {
        self.sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
    }

    /// 常駐の起動時に、前の版が残した引き継ぎのファイルを読む。読んだ時点で必ず消し、期限内でポートが一致する
    /// ときだけ引き継ぎ枠に持つ。常駐でなければ何もしない。
    pub fn adopt_handoff(&self) {
        if !self.is_resident() {
            return;
        }
        let taken = handoff::take(
            &self.store.state_dir,
            self.port(),
            crate::app_update::now_unix(),
        );
        *self.handoff.lock().unwrap_or_else(|p| p.into_inner()) =
            taken.map(|(sha256, remaining)| Handoff {
                sha256,
                expires: Instant::now() + remaining,
            });
    }

    /// 引き継ぎ鍵を照合する。一致して期限内なら枠を空にして true（一度だけ有効）。不一致では何も消費しない
    /// （`auth_key` にも触れない）。期限切れの枠は消す。
    pub(crate) fn redeem_handoff(&self, given: &str) -> bool {
        let mut slot = self.handoff.lock().unwrap_or_else(|p| p.into_inner());
        let Some(held) = slot.as_ref() else {
            return false;
        };
        if Instant::now() >= held.expires {
            *slot = None;
            return false;
        }
        if guard::same(&held.sha256, &handoff::digest(given)) {
            *slot = None;
            return true;
        }
        false
    }

    /// 操作があったことを記録する。
    pub(crate) fn touch(&self) {
        if let Ok(mut at) = self.last_activity.lock() {
            *at = Instant::now();
        }
    }

    /// 最後の操作を `idle` だけ過去へ動かす（テストが、待たずに「無操作の時間が延びたか」を確かめるため）。
    #[cfg(feature = "test-support")]
    pub fn set_idle_for_tests(&self, idle: Duration) {
        if let Ok(mut at) = self.last_activity.lock() {
            *at = Instant::now()
                .checked_sub(idle)
                .unwrap_or_else(Instant::now);
        }
    }

    /// 最後の操作からの経過時間。
    pub fn idle_for(&self) -> Duration {
        self.last_activity
            .lock()
            .map(|at| at.elapsed())
            .unwrap_or_default()
    }

    /// 画面の「終了」が押されるまで待つ。
    pub async fn shutdown_requested(&self) {
        self.shutdown.notified().await;
    }

    /// 実行中の run-now ジョブがあるか（終了時の案内に使う）。
    pub fn has_running_jobs(&self) -> bool {
        self.jobs.lock().map(|j| j.running() > 0).unwrap_or(false)
    }
}

/// 画面のルーター。テストはこれを `tower::ServiceExt::oneshot` で直接呼ぶ。
/// 層の順序: 応答ヘッダー（最外。401・403 にも付く）→ 保護（Host・Origin・Cookie・CSRF）→ 各画面。
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/auth", get(handlers::auth))
        .route("/assets/app.css", get(handlers::asset_css))
        .route("/assets/app.js", get(handlers::asset_js))
        .route("/assets/icon.png", get(handlers::asset_icon))
        .route(
            "/assets/fonts/ibm-plex-sans-jp-3.0.0-regular.woff2",
            get(handlers::asset_font_regular),
        )
        .route(
            "/assets/fonts/ibm-plex-sans-jp-3.0.0-semibold.woff2",
            get(handlers::asset_font_semibold),
        )
        .route("/", get(handlers::overview))
        .route("/activity", get(handlers::activity))
        .route("/repos", get(handlers::repos))
        .route("/watch", get(handlers::watch))
        .route("/repos/watch/add", post(handlers::repos_watch_add))
        .route("/repos/watch/remove", post(handlers::repos_watch_remove))
        .route("/repos/exclude/add", post(handlers::repos_exclude_add))
        .route(
            "/repos/exclude/remove",
            post(handlers::repos_exclude_remove),
        )
        .route("/repos/branches", post(handlers::repos_branches))
        .route("/repos/site/add", post(handlers::repos_site_add))
        .route("/repos/site/remove", post(handlers::repos_site_remove))
        .route("/repos/run-now", post(handlers::repo_run_now))
        .route("/repos/view", get(handlers::repo_detail))
        // リポジトリの登録は廃止した。旧画面の POST は断り、旧 `/repos/{n}` は一覧へ転送する。
        .route("/repos/enable", post(handlers::repos_stale))
        .route("/repos/enrollment", post(handlers::repos_stale))
        .route("/repos/pause", post(handlers::repos_stale))
        .route("/repos/resume", post(handlers::repos_stale))
        .route("/repos/documents", post(handlers::repos_stale))
        .route("/repos/disable", post(handlers::repos_stale))
        .route("/repos/{n}", get(handlers::repo_moved))
        .route("/jobs/{id}", get(handlers::job))
        .route("/jobs/{id}/status", get(handlers::job_status_fragment))
        .route(
            "/settings/documents",
            get(handlers::documents).post(handlers::documents_save),
        )
        .route("/settings/document-kinds", post(handlers::kinds_save))
        .route(
            "/settings/documents/new",
            get(handlers::kind_new_moved).post(handlers::kind_new_stale),
        )
        .route(
            "/settings/documents/{id}",
            get(handlers::kind_moved).post(handlers::kind_stale),
        )
        .route(
            "/settings/documents/{id}/delete",
            post(handlers::kind_delete),
        )
        .route("/templates/save", post(handlers::template_save))
        .route(
            "/settings/worker",
            get(handlers::worker).post(handlers::worker_save),
        )
        .route(
            "/settings/worker/models",
            post(handlers::worker_models_refresh),
        )
        .route("/settings/app", get(handlers::app_screen))
        .route("/doctor", get(handlers::doctor))
        .route("/history", get(handlers::runs))
        .route("/settings/history", get(handlers::history))
        .route("/settings/history/restore", post(handlers::history_restore))
        .route("/settings/history/{id}", get(handlers::history_detail))
        .route("/updates/check", post(handlers::update_check))
        .route("/updates/install", post(handlers::update_install))
        .route("/updates/settings", post(handlers::update_settings))
        .route("/shutdown", post(handlers::shutdown))
        .route("/language", post(locale::choose))
        .route("/theme", post(locale::choose_theme))
        .fallback(handlers::not_found)
        .layer(middleware::from_fn_with_state(state.clone(), guard::guard))
        // 表示言語は保護より外側で決める（拒否ページも同じ言語にする）。
        .layer(middleware::from_fn_with_state(
            state.clone(),
            locale::localize,
        ))
        .layer(middleware::from_fn(guard::security_headers))
        .with_state(state)
}

// ---------------------------------------------------------------------------
// 起動（`scriptura ui [--port <n>] [--no-open] [--tray]` / `scriptura ui --autostart on|off`）
// ---------------------------------------------------------------------------

/// 引数の解釈結果。
#[derive(Debug, PartialEq, Eq)]
struct Args {
    port: u16,
    open: bool,
    /// タスクトレイ（Windows）・メニューバー（macOS）に常駐する。
    tray: bool,
    /// コンソールを持たない形で起動し直した後の常駐（内部用の `--detached`）。もう起動し直さない。
    detached: bool,
    /// ログインを保存しない常駐（内部用の `--session-only`。`--port 0` 由来の常駐を更新後に再起動するとき渡す）。
    session_only: bool,
    /// `--autostart on|off`。指定されたら設定だけを変えて終わる（サーバーは起動しない）。
    autostart: Option<bool>,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut out = Args {
        port: DEFAULT_PORT,
        open: true,
        tray: false,
        detached: false,
        session_only: false,
        autostart: None,
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--no-open" => out.open = false,
            "--tray" => out.tray = true,
            "--detached" => out.detached = true,
            "--session-only" => out.session_only = true,
            "--port" => {
                let raw = it.next().ok_or(crate::t!("ui.cli.port_required"))?;
                out.port = raw
                    .trim()
                    .parse::<u16>()
                    .map_err(|_| crate::t!("ui.cli.port_invalid", value = raw))?;
            }
            "--autostart" => {
                out.autostart = Some(match it.next().map(String::as_str) {
                    Some("on") => true,
                    Some("off") => false,
                    _ => return Err(crate::t!("ui.cli.autostart_value").to_string()),
                });
            }
            other => {
                return Err(crate::t!("ui.cli.unknown_arg", arg = other));
            }
        }
    }
    Ok(out)
}

/// `scriptura ui` の本体。終了コードを返す（0 = 正常終了）。
pub fn run(args: &[String]) -> i32 {
    let args = match parse_args(args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    if let Some(on) = args.autostart {
        return autostart_command(on);
    }
    if args.tray {
        // 常駐の前処理。対応外の OS は拒否し、Windows で専用のコンソール窓を持って起動されたとき
        // （スタートメニュー・Explorer・更新器からの起動）は、窓を持たない形で起動し直して終わる。
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            eprintln!("{}", crate::t!("ui.cli.tray_unsupported"));
            return 2;
        }
        #[cfg(windows)]
        if !args.detached && tray::owns_console_alone() {
            return if spawn_resident(Some(args.port), args.open, args.session_only) {
                0
            } else {
                eprintln!("{}", crate::t!("ui.cli.tray_relaunch_failed"));
                1
            };
        }
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{}", crate::t!("ui.cli.start_failed", error = e));
            return 1;
        }
    };
    #[cfg(any(windows, target_os = "macos"))]
    if args.tray {
        return run_resident(runtime, args);
    }
    let code = runtime.block_on(async {
        match bind(args.port).await {
            Ok((listener, port)) => {
                let (state, key) = AppState::new(Store::current(), port);
                announce(port, &key, args.open, false);
                serve(listener, state, false).await
            }
            Err(message) => {
                eprintln!("{message}");
                1
            }
        }
    });
    // spawn_blocking の run-now が残っていれば、ランタイムの破棄が完了を待つ（保守の途中で切らない）。
    drop(runtime);
    code
}

/// `scriptura ui --autostart on|off`。Setup 版のログオン時の常駐を切り替える。
/// Setup 版でなければ何も書かずに断る（判定と書き込みは `app_update` 側）。
fn autostart_command(on: bool) -> i32 {
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = on;
        eprintln!("{}", crate::t!("ui.cli.tray_unsupported"));
        2
    }
    #[cfg(any(windows, target_os = "macos"))]
    match crate::app_update::set_tray_autostart(on) {
        Ok(_) if on => {
            println!("{}", crate::t!("ui.cli.autostart_on"));
            0
        }
        Ok(_) => {
            println!("{}", crate::t!("ui.cli.autostart_off"));
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// 127.0.0.1 にだけ bind する。戻り値は待ち受けと実ポート（`--port 0` は空きポート）。
/// 失敗は表示用の文で返す。
async fn bind(port: u16) -> Result<(tokio::net::TcpListener, u16), String> {
    let listener = tokio::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
        .await
        .map_err(|e| crate::t!("ui.cli.bind_failed", port = port, error = e))?;
    let port = listener
        .local_addr()
        .map_err(|e| crate::t!("ui.cli.port_unknown", error = e))?
        .port();
    Ok((listener, port))
}

/// 入口の URL（使い捨て鍵つき）。
fn auth_url(port: u16, key: &str) -> String {
    format!("http://127.0.0.1:{port}/auth?key={key}")
}

/// 入口の URL（使い捨て鍵つき）で、交換の後に「アプリ」画面の更新パネル（`/settings/app?check_updates=1#updates`。
/// 画面が自動で確認を始める）へ移る。移動先は `handlers::auth_destination` の許可リストの名前（`updates`）で渡す。
#[cfg(any(windows, target_os = "macos"))]
fn auth_url_updates(port: u16, key: &str) -> String {
    format!("{}&next=updates", auth_url(port, key))
}

/// URL を標準出力へ出し、指定されていればブラウザーで開く。
fn announce(port: u16, key: &str, open: bool, resident: bool) {
    let url = auth_url(port, key);
    println!("{}", crate::t!("ui.cli.url", url = url));
    if resident {
        println!("{}", crate::t!("ui.cli.url_resident"));
    } else {
        println!("{}", crate::t!("ui.cli.url_once"));
    }
    if open && !open_browser(&url) {
        println!("{}", crate::t!("ui.cli.browser_failed"));
    }
}

/// サーバーの本体。`resident`（常駐）では 60 分無操作でも終了せず、セッションも失効させない。
async fn serve(listener: tokio::net::TcpListener, state: AppState, resident: bool) -> i32 {
    let app = router(state.clone());
    let waiter = state.clone();
    let shutdown = async move {
        let idle = async {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                // 常駐は終了もログアウトもしない（トレイの「開く」は使い捨て鍵を発行し直すだけ）。
                if !resident && waiter.idle_for() >= IDLE_LIMIT && !waiter.has_running_jobs() {
                    println!("{}", crate::t!("ui.cli.idle_exit"));
                    break;
                }
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => println!("{}", crate::t!("ui.cli.exit_ctrl_c")),
            _ = waiter.shutdown_requested() => println!("{}", crate::t!("ui.cli.exit_button")),
            _ = idle => {}
        }
        if waiter.has_running_jobs() {
            println!("{}", crate::t!("ui.cli.waiting_jobs"));
        }
    };
    match axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
    {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{}", crate::t!("ui.cli.server_failed", error = e));
            1
        }
    }
}

/// 常駐（`--tray`）の本体。サーバーはランタイムのワーカーで動かし、呼び出したスレッド（メインスレッド）は
/// トレイのイベントループに使う（macOS の AppKit はメインスレッドでしか動かせない）。
///
/// 終了の伝え方は双方向:
/// - トレイの「終了」→ `shutdown` の通知でサーバーが止まる。
/// - Ctrl+C・画面の「終了」・サーバーの異常終了 → 停止の印（サーバーのタスクが終わると必ず立つ）を
///   トレイのループが定期的に見て、アイコンを消して戻る。
#[cfg(any(windows, target_os = "macos"))]
fn run_resident(runtime: tokio::runtime::Runtime, args: Args) -> i32 {
    /// サーバーのタスクが終わったら（正常・異常・panic のどれでも）停止の印を立てる。
    struct StopOnDrop(Arc<AtomicBool>);
    impl Drop for StopOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let (listener, port) = match runtime.block_on(bind(args.port)) {
        Ok(bound) => bound,
        Err(message) => {
            // 既に常駐中なら、2 つ目は起動しない。ブラウザーを開く起動なら既存の常駐へ「開く」を頼む
            // （`--no-open` のログオン時の起動などは、黙って終わる）。
            if tray::notify_existing(args.open) {
                if args.open {
                    println!("{}", crate::t!("ui.cli.tray_already"));
                }
                return 0;
            }
            eprintln!("{message}");
            return 1;
        }
    };
    let (state, key) = AppState::new(Store::current(), port);
    state.set_resident();
    state.adopt_handoff();
    // `--port 0`（実ポートが毎回変わる）と、それを引き継ぐ `--session-only` ではログインを保存しない。
    if args.port != 0 && !args.session_only {
        state.adopt_sessions();
    }
    announce(port, &key, args.open, true);
    let stopped = Arc::new(AtomicBool::new(false));
    let guard = StopOnDrop(stopped.clone());
    let server = runtime.spawn({
        let state = state.clone();
        async move {
            let _guard = guard;
            serve(listener, state, true).await
        }
    });
    let control = tray::Control::new(state.clone(), port, stopped);
    let tray_failed = match tray::run(&control) {
        Ok(()) => false,
        Err(e) => {
            // アイコンを出せない常駐は、止める手段が画面の「終了」しか無くなる。常駐をやめて終わる。
            eprintln!("{}", crate::t!("ui.cli.tray_failed", error = e));
            true
        }
    };
    // トレイが終わったらサーバーも止める（サーバーが先に止まっていれば何も起きない）。
    state.shutdown.notify_one();
    let code = runtime.block_on(server).unwrap_or(1);
    // spawn_blocking の run-now が残っていれば、ランタイムの破棄が完了を待つ（保守の途中で切らない）。
    drop(runtime);
    if tray_failed { 1 } else { code }
}

/// 常駐を別プロセスとして起動する（コンソール窓を持たせない）。起動できれば true。
///
/// 呼び出し元: Windows で専用のコンソール窓を持って起動された常駐の起動し直し、Setup 版の引数なしの起動、
/// ログオン時の `update-apply` の後。子は `--detached` つきなので、もう起動し直さない。
/// Job Object には入れない（親が終わっても常駐を続けるため）。標準入出力は渡さない。
#[cfg(target_os = "macos")]
pub fn spawn_resident(port: Option<u16>, open: bool, session_only: bool) -> bool {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut c = Command::new(exe);
    c.args(resident_args(port, open, session_only))
        .arg("--detached");
    // 標準入出力は null に差し替える（呼び出し元のパイプを常駐が持ち続けないように）。Rust が開く他の
    // ファイル記述子は close-on-exec なので引き継がれない。
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // 端末の Ctrl+C を受けないよう、別のプロセスグループにする。
    c.process_group(0);
    c.spawn().is_ok()
}

/// Windows 版の [`spawn_resident`]（説明は macOS 版と同じ）。
///
/// `std::process::Command` は使わず `CreateProcessW` を直接呼ぶ。Command は子にハンドルを継承させる
/// （`bInheritHandles = TRUE`）ため、呼び出し元から継承した出力のパイプ（`update-apply` の JSON を読む側・
/// スキルの Bash など）を常駐が持ち続け、呼び出し元が常駐の終了まで戻らなくなる。ここでは継承を切り、
/// 標準入出力も渡さない（コンソールも無いので、常駐の出力は捨てられる）。
#[cfg(windows)]
pub fn spawn_resident(port: Option<u16>, open: bool, session_only: bool) -> bool {
    use std::ptr::null;
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CreateProcessW, PROCESS_INFORMATION,
            STARTUPINFOW,
        },
    };
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    // Windows のパスに `"` は含まれないので、実行ファイルを引用符で囲めば足りる。引数は空白を含まない定数と数字だけ。
    let mut line = format!("\"{}\"", exe.display());
    for arg in resident_args(port, open, session_only)
        .iter()
        .map(String::as_str)
        .chain(["--detached"])
    {
        line.push(' ');
        line.push_str(arg);
    }
    let mut line: Vec<u16> = line.encode_utf16().chain(Some(0)).collect();
    let application: Vec<u16> = exe.as_os_str().encode_wide_z();
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // 文字列は null 終端で、コマンドラインは書き換え可能なバッファ（CreateProcessW の要件）。環境と作業フォルダーは
    // 呼び出し元のものを引き継ぐ（SCRIPTURA_HOME などの隔離を保つ）。
    let ok = unsafe {
        CreateProcessW(
            application.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP,
            null(),
            null(),
            &startup,
            &mut info,
        )
    };
    if ok == 0 {
        return false;
    }
    // 子の終了は待たない。受け取ったハンドルだけを閉じる。
    unsafe {
        CloseHandle(info.hThread);
        CloseHandle(info.hProcess);
    }
    true
}

/// `OsStr` を null 終端の UTF-16 にする。
#[cfg(windows)]
trait EncodeWideZ {
    fn encode_wide_z(&self) -> Vec<u16>;
}

#[cfg(windows)]
impl EncodeWideZ for std::ffi::OsStr {
    fn encode_wide_z(&self) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        self.encode_wide().chain(Some(0)).collect()
    }
}

/// 常駐を起動する引数（`scriptura` の後ろ）。更新の適用後に更新器へ渡す再起動引数にも使う。
#[cfg(any(windows, target_os = "macos"))]
pub fn resident_args(port: Option<u16>, open: bool, session_only: bool) -> Vec<String> {
    let mut args = vec!["ui".to_string(), "--tray".to_string()];
    if let Some(port) = port {
        args.push("--port".into());
        args.push(port.to_string());
    }
    if !open {
        args.push("--no-open".into());
    }
    if session_only {
        args.push("--session-only".into());
    }
    args
}

/// 既定のブラウザーで URL を開く。開けなければ false（URL は標準出力に出してある）。
/// シェルを介さず、URL を 1 つの引数として渡す（`&` などがシェルに解釈されないように）。
fn open_browser(url: &str) -> bool {
    use std::process::{Command, Stdio};
    let mut c = if cfg!(windows) {
        let mut c = Command::new("rundll32.exe");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg(url);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    match c
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            // 常駐中は「開く」のたびに起動するため、終了を待つ者がいないと Unix ではゾンビが残る。
            // 短命のスレッドで回収する（待たずに戻る。スレッドを作れなければ回収は諦める）。
            let _ = std::thread::Builder::new()
                .name("open-browser-reaper".into())
                .spawn(move || {
                    let _ = child.wait();
                });
            true
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn args_are_parsed_strictly() {
        assert_eq!(
            parse_args(&[]).unwrap(),
            Args {
                port: DEFAULT_PORT,
                open: true,
                tray: false,
                detached: false,
                session_only: false,
                autostart: None,
            }
        );
        assert_eq!(
            parse_args(&s(&["--port", "0", "--no-open"])).unwrap(),
            Args {
                port: 0,
                open: false,
                tray: false,
                detached: false,
                session_only: false,
                autostart: None,
            }
        );
        assert!(parse_args(&s(&["--port"])).is_err());
        assert!(parse_args(&s(&["--port", "70000"])).is_err());
        assert!(parse_args(&s(&["--json"])).is_err());
        // 常駐と自動起動の引数。
        let tray = parse_args(&s(&["--tray", "--detached", "--no-open"])).unwrap();
        assert!(tray.tray && tray.detached && !tray.open);
        assert_eq!(
            parse_args(&s(&["--autostart", "on"])).unwrap().autostart,
            Some(true)
        );
        assert_eq!(
            parse_args(&s(&["--autostart", "off"])).unwrap().autostart,
            Some(false)
        );
        assert!(parse_args(&s(&["--autostart"])).is_err());
        assert!(parse_args(&s(&["--autostart", "maybe"])).is_err());
        // 常駐の起動引数（更新後の再起動にも使う）は、自分の引数の解釈で受け付けられる形になる。
        #[cfg(any(windows, target_os = "macos"))]
        {
            assert_eq!(
                resident_args(None, false, false),
                ["ui", "--tray", "--no-open"]
            );
            assert_eq!(
                resident_args(Some(0), true, false),
                ["ui", "--tray", "--port", "0"]
            );
            let parsed = parse_args(&resident_args(Some(0), false, false)[1..]).unwrap();
            assert!(parsed.tray && !parsed.open && parsed.port == 0 && !parsed.session_only);
            let parsed = parse_args(&resident_args(Some(7000), false, true)[1..]).unwrap();
            assert!(parsed.session_only && parsed.port == 7000);
        }
    }
}
