// 管理画面の各画面（GET は表示、POST は ops 経由の変更）。
//
// 共通の流れ（設定を変える POST）は `apply_change` に集める:
//   ① hidden の版（revision）を必須にし、現在の版と違えば 409（再読み込みを案内）
//   ② 壊れた設定は書き換えない（409 と理由の先頭行）
//   ③ 変更を設定の写しに当てて検証（通らなければ 400 と理由）
//   ④ `confirm::dangers(before, after)` ＋固定の危険操作があれば二段階確認（1 回目は書き込まない）
//   ⑤ ops の関数を spawn_blocking で呼ぶ（ロック・版の照合・変更履歴・アトミック保存は ops／config 側）
// 閲覧（GET）は副作用なし: 設定・状態 DB は読むだけで、無いものを作らない（旧形式の設定も保存し直さない）。
use std::{
    collections::BTreeMap,
    path::Path as FsPath,
    sync::Mutex,
    time::{Duration, Instant},
};

use askama::Template;
use axum::{
    Extension,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
};
use serde::Deserialize;

use super::{
    AppState,
    confirm::{self, dangers},
    extract::{Path, Query},
    guard::{self, FormData},
    models, read,
    views::{self, *},
};
use crate::{
    app,
    config::{
        self, Backfill, ChangelogFormat, ChangelogSettings, Config, Document, KindSettings,
        LegacyNotice, Loaded, OnRelease, Permission, Revision, Store, TIMEOUT_RANGE, Timing,
        UpdateError, When, normalize_root,
    },
    doctor, kinds,
    ops::{self, RunNow},
};

// ---------------------------------------------------------------------------
// 共通
// ---------------------------------------------------------------------------

/// 表示言語を引き継いで spawn_blocking する（task-local の言語はブロッキングスレッドへ渡らないため、
/// 呼び出し時点の言語を `locale::scoped` で明示する）。ops・エンジン由来の文言も画面と同じ言語になる。
fn blocking<F, R>(f: F) -> tokio::task::JoinHandle<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let language = crate::locale::current();
    let csrf = guard::captured_csrf();
    let page = super::locale::current_page();
    let theme = super::locale::current_theme();
    tokio::task::spawn_blocking(move || {
        super::locale::scoped_theme(theme, || {
            super::locale::scoped_page(page, || {
                guard::scoped_csrf(csrf, || crate::locale::scoped(language, f))
            })
        })
    })
}

#[derive(Deserialize, Default)]
pub struct Msg {
    msg: Option<String>,
}

/// 設定 › 文書のクエリ。`tab` は `common`（既定）か `kinds`。ほかの値は既定のタブとして扱う。
#[derive(Deserialize, Default)]
pub struct DocumentsQuery {
    msg: Option<String>,
    tab: Option<String>,
    /// 「詳細設定」を開いて描く行の種類 id（`new` は追加の行）。表にない値は無視する。
    open: Option<String>,
}

/// 設定 › 文書の「すべての文書に共通の設定」タブ。
const DOCUMENTS_COMMON_TAB: &str = "/settings/documents?tab=common";
/// 設定 › 文書の「文書の種類」タブ（種類の追加・テンプレートの保存・削除・一覧の保存の戻り先）。
const DOCUMENTS_KINDS_TAB: &str = "/settings/documents?tab=kinds";
/// 一覧の追加の行の欄名の接頭辞に使う id（予約語なので、既存の種類の id とは重ならない）。
const NEW_KIND_ROW: &str = "new";

/// 現在の設定（表示用）。壊れているときは既定値を示し、`broken` に理由の先頭行を入れる。
struct Current {
    revision: Revision,
    config: Config,
    broken: Option<String>,
    missing: bool,
    /// 旧形式から変換して読んだときの要約（ファイルは保存し直されるまで旧形式のまま）。
    legacy: Option<LegacyNotice>,
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or("").trim().to_string()
}

fn current(state: &AppState) -> Current {
    let snap = config::read_at(&state.store.config_file);
    let (config, broken, missing) = match snap.loaded {
        Loaded::Ok(c) => (c, None, false),
        Loaded::Missing => (Config::initial(), None, true),
        // 理由は先頭行だけ、資格情報らしい部分は伏せる（TOML のエラーは該当行を抜粋するため）。
        Loaded::Invalid(reason) => (
            Config::default(),
            Some(views::redact(&first_line(&reason))),
            false,
        ),
    };
    Current {
        revision: snap.revision,
        config,
        broken,
        missing,
        legacy: snap.legacy,
    }
}

fn layout(
    state: &AppState,
    title: impl Into<String>,
    nav: &'static str,
    msg: Option<&str>,
    broken: Option<String>,
) -> Layout {
    Layout {
        title: title.into(),
        nav,
        csrf: guard::request_csrf(state),
        flash: views::flash(msg),
        broken,
        resident: state.is_resident(),
    }
}

fn html<T: Template>(page: T) -> Response {
    match page.render() {
        Ok(body) => Html(body).into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            views::bare_page(
                crate::t!("ui.error.render_title"),
                crate::t!("ui.error.render"),
            ),
        )
            .into_response(),
    }
}

pub(super) fn error_page(
    state: &AppState,
    status: StatusCode,
    message: impl Into<String>,
    back: impl Into<String>,
) -> Response {
    let page = ErrorPage {
        layout: layout(state, crate::t!("ui.title.error"), "", None, None),
        status: status.as_u16(),
        message: message.into(),
        back: back.into(),
    };
    let mut response = html(page);
    *response.status_mut() = status;
    response
}

/// ops の失敗を画面の応答にする。Conflict は 409（再読み込みを案内）、壊れた設定も 409。
fn update_error(state: &AppState, e: UpdateError, back: &str) -> Response {
    let status = match &e {
        UpdateError::Conflict { .. } | UpdateError::Broken { .. } => StatusCode::CONFLICT,
        UpdateError::Rejected(_) | UpdateError::Invalid(_) => StatusCode::BAD_REQUEST,
        UpdateError::Busy => StatusCode::SERVICE_UNAVAILABLE,
        UpdateError::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let message = match &e {
        UpdateError::Conflict { .. } => crate::t!("ui.error.conflict").to_string(),
        // Display は先頭行だけを使う（設定ファイルの内容を写さない）。
        other => views::redact(&other.to_string()),
    };
    error_page(state, status, message, back)
}

/// spawn_blocking の失敗（panic など）。
fn internal(state: &AppState, back: &str) -> Response {
    error_page(
        state,
        StatusCode::INTERNAL_SERVER_ERROR,
        crate::t!("ui.error.internal"),
        back,
    )
}

/// 同期 I/O（設定・状態 DB・ファイルの読み取りなど）を tokio のワーカーから外して実行する（`blocking` と同じ
/// 言語・CSRF・画面・テーマの引き継ぎ）。panic したときは `internal` の応答を `Err` で返す
/// （`Response` は大きいので箱に入れる）。
/// 注意: `html`・`error_page`・`internal` は `f` の中で呼ばない（描画が読む言語の選択
/// `ui::locale::CURRENT` は `blocking` が引き継がないため、明示の言語選択が「自動」として描かれる）。
async fn off_thread<T: Send + 'static>(
    state: &AppState,
    back: &str,
    f: impl FnOnce(&AppState) -> T + Send + 'static,
) -> Result<T, Box<Response>> {
    let s = state.clone();
    blocking(move || f(&s))
        .await
        .map_err(|_| Box::new(internal(state, back)))
}

/// 画面（Page 構造体）を `off_thread` の中で組み、描画は呼び出し側（言語が揃った async 側）で行う。
async fn render_off<T: Template + Send + 'static>(
    state: &AppState,
    back: &str,
    f: impl FnOnce(&AppState) -> T + Send + 'static,
) -> Response {
    match off_thread(state, back, f).await {
        Ok(page) => html(page),
        Err(response) => *response,
    }
}

/// 改行区切りの一覧（空行を除き、前後の空白を除く）。
fn lines_of(text: Option<&str>) -> Vec<String> {
    text.unwrap_or("")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// カンマ区切りの一覧。
fn comma_list(text: Option<&str>) -> Vec<String> {
    text.unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// 選べる文書の種類（組み込み 4 種＋定義済みのカスタム）。
fn all_documents(config: &Config) -> Vec<Document> {
    let mut docs = Document::BUILTIN.to_vec();
    docs.extend(
        config
            .kinds
            .keys()
            .filter(|id| !kinds::is_builtin_id(id))
            .map(|id| Document::Custom(id.clone())),
    );
    docs
}

fn document_choices(config: &Config, selected: &[Document]) -> Vec<Choice> {
    all_documents(config)
        .into_iter()
        .map(|d| {
            let label = if d.is_builtin() {
                d.name().to_string()
            } else {
                crate::t!("ui.document.custom", name = d.name())
            };
            Choice::new(d.name(), label, selected.contains(&d))
        })
        .collect()
}

fn parse_documents(values: Vec<&str>) -> Result<Vec<Document>, String> {
    let mut out = Vec::new();
    for v in values {
        let doc = Document::try_from(v.to_string())?;
        if !out.contains(&doc) {
            out.push(doc);
        }
    }
    Ok(out)
}

/// 既知のリポジトリ（状態 DB にある）の、監視範囲での状態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    /// 監視フォルダーの配下で、除外されていない。
    Watched,
    /// 監視フォルダーの配下だが、除外されている（一時停止の代わり）。
    Excluded,
}

/// 状態 DB にあり、監視範囲内（除外を含む）のリポジトリ。ルートは DB のキーのまま持つ（再解決しない）。
/// 読み取りだけ（状態 DB が無ければ空）。監視フォルダーが空なら DB も開かない。
fn known_in_range(config: &Config) -> Vec<(String, Scope)> {
    if config.watch.folders.is_empty() {
        return Vec::new();
    }
    let roots = crate::maintenance::known_roots();
    if roots.is_empty() {
        return Vec::new();
    }
    let canonical = config.with_canonical_watch();
    // 範囲内かどうかだけを見るので、ブランチは実効の先頭を渡す（`DocsOverview.watched` と同じ）。
    let branch = canonical
        .watch
        .effective_branches()
        .into_iter()
        .next()
        .unwrap_or_default();
    roots
        .into_iter()
        .filter_map(|root| {
            // 範囲の判定だけが要るので、種類の解決（テンプレートの読み込み）まで行う `config::resolve` は使わない。
            let scope = match canonical.watch.skip_reason(&root, &branch, cfg!(windows)) {
                Some(config::SkipReason::NotWatched) => return None,
                Some(config::SkipReason::Excluded) => Scope::Excluded,
                _ => Scope::Watched,
            };
            Some((root.to_string_lossy().into_owned(), scope))
        })
        .collect()
}

/// フォームや URL の値から既知のリポジトリを引く（照合にだけ使い、以降は DB のキーを使う）。
fn find_known<'a>(known: &'a [(String, Scope)], raw: &str) -> Option<&'a (String, Scope)> {
    let wanted = normalize_root(raw.trim(), cfg!(windows));
    known
        .iter()
        .find(|(root, _)| normalize_root(root, cfg!(windows)) == wanted)
}

/// リポジトリの詳細（`/repos/view?root=…`）の URL。root は URL エンコードする。
fn view_href(root: &str) -> String {
    format!(
        "/repos/view?{}",
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair("root", root)
            .finish()
    )
}

/// 保守の記録・待ち列の root（キー、または実体パス）に対する詳細へのリンク。既知で範囲内のときだけ。
fn known_href(known: &[(String, Scope)], raw: &str) -> Option<String> {
    find_known(known, raw)
        .or_else(|| {
            crate::timing::repo_key(FsPath::new(raw)).and_then(|key| find_known(known, &key))
        })
        .map(|(root, _)| view_href(root))
}

/// 既知のリポジトリ 1 件の要約（最近の保守は呼び出し側が `repo_rows` でまとめて添える）。
fn repo_row(entry: &(String, Scope)) -> RepoRow {
    let (root, scope) = entry;
    let excluded = *scope == Scope::Excluded;
    let (status_label, status_class) = if excluded {
        (crate::t!("ui.status.excluded"), "")
    } else {
        (crate::t!("ui.status.active"), "status-ok")
    };
    RepoRow {
        root: root.clone(),
        name: views::folder_name(root),
        href: view_href(root),
        excluded,
        status_label: status_label.to_string(),
        status_class,
        last: None,
    }
}

fn repo_rows(known: &[(String, Scope)], with_last: bool) -> Vec<RepoRow> {
    // 最近の保守は、状態 DB を 1 回だけ開いてまとめて読む（リポジトリごとに開き直すと件数に比例して遅い）。
    let pages = if with_last {
        let roots: Vec<&str> = known.iter().map(|(root, _)| root.as_str()).collect();
        crate::runlog::load_each(&roots, 1)
    } else {
        Vec::new()
    };
    known
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let mut row = repo_row(entry);
            if let Some(page) = pages.get(i) {
                row.last = run_views_with(known, page).into_iter().next();
            }
            row
        })
        .collect()
}

/// 設定を変える POST の共通処理（冒頭のコメント参照）。
/// `preview` は表示用の写しに変更を当てる純粋関数（危険な変更の判定と事前検証に使う）。
/// `exec` は実際の書き込み（ops を呼ぶ）。成功時は移動先の URL を返す。
async fn apply_change<P, E>(
    state: &AppState,
    action: &str,
    form: &FormData,
    back: &str,
    extra_dangers: Vec<String>,
    preview: P,
    exec: E,
) -> Response
where
    P: FnOnce(&mut Config) -> Result<(), String> + Send + 'static,
    E: FnOnce(&AppState, &Revision) -> Result<String, UpdateError> + Send + 'static,
{
    let Some(expected) = form.get("revision").and_then(Revision::parse) else {
        return error_page(
            state,
            StatusCode::BAD_REQUEST,
            crate::t!("ui.error.no_revision"),
            back,
        );
    };
    // 設定の読み取りと、変更の当て込み（フォルダーの存在確認などを含む）は、切断中のネットワークパスで
    // 止まりうるので、tokio のワーカーから外す。
    let seen = expected.clone();
    let checked =
        match off_thread(state, back, move |s| check_change(&s.store, seen, preview)).await {
            Ok(checked) => checked,
            Err(response) => return *response,
        };
    let mut list = extra_dangers;
    match checked {
        Ok(found) => list.extend(found),
        Err(Refused::Update(e)) => return update_error(state, *e, back),
        // 検証の文言は設定の値（remote の生値など）を含みうるので伏せてから出す。
        Err(Refused::Invalid(message)) => {
            return error_page(
                state,
                StatusCode::BAD_REQUEST,
                views::redact(&message),
                back,
            );
        }
    }
    if let Some(response) = gate(state, action, form, &list, back) {
        return response;
    }
    let worker = state.clone();
    match blocking(move || exec(&worker, &expected)).await {
        Ok(Ok(url)) => Redirect::to(&url).into_response(),
        Ok(Err(e)) => update_error(state, e, back),
        Err(_) => internal(state, back),
    }
}

/// 保存の前の確認で断る理由。
enum Refused {
    Update(Box<UpdateError>),
    Invalid(String),
}

/// 版の照合 → 変更を当てて検証 → 危険な変更の一覧（保存はしない）。
fn check_change(
    store: &Store,
    expected: Revision,
    preview: impl FnOnce(&mut Config) -> Result<(), String>,
) -> Result<Vec<String>, Refused> {
    let snap = config::read_at(&store.config_file);
    if snap.revision != expected {
        return Err(Refused::Update(Box::new(UpdateError::Conflict {
            expected,
            actual: snap.revision,
        })));
    }
    let before = match snap.loaded {
        Loaded::Ok(c) => c,
        Loaded::Missing => Config::initial(),
        Loaded::Invalid(reason) => {
            return Err(Refused::Update(Box::new(UpdateError::Broken {
                path: store.config_file.clone(),
                reason,
            })));
        }
    };
    let mut after = before.clone();
    preview(&mut after)
        .and_then(|_| after.validate())
        .map_err(Refused::Invalid)?;
    Ok(dangers(&before, &after))
}

/// 二段階確認。危険な変更が無ければ None（そのまま実行）。有効な nonce 付きなら None。
/// それ以外は確認画面（1 回目）か、無効な確認の拒否を返す。
fn gate(
    state: &AppState,
    action: &str,
    form: &FormData,
    list: &[String],
    back: &str,
) -> Option<Response> {
    if list.is_empty() {
        return None;
    }
    let carried = form.carried();
    let digest = confirm::form_digest(action, &carried);
    if let Some(nonce) = form.get("confirm") {
        if state.consume_nonce(nonce, &digest) {
            return None;
        }
        return Some(error_page(
            state,
            StatusCode::CONFLICT,
            crate::t!("ui.error.nonce"),
            back,
        ));
    }
    let nonce = state.issue_nonce(digest);
    Some(html(ConfirmPage {
        layout: layout(state, crate::t!("ui.title.confirm"), "", None, None),
        action: action.to_string(),
        dangers: list.iter().map(|d| views::DangerLine::new(d)).collect(),
        fields: carried
            .into_iter()
            .map(|(name, value)| Field { name, value })
            .collect(),
        nonce,
        back: back.to_string(),
    }))
}

// ---------------------------------------------------------------------------
// 認証・静的ファイル・終了
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct AuthQuery {
    key: Option<String>,
    /// 交換の後の移動先の名前（許可リストの語だけ。URL は受け取らない）。
    next: Option<String>,
}

/// `/auth?next=` の名前から移動先を決める。固定の安全なパスだけで、任意の URL へは飛ばさない
/// （知らない語は既定の `/`）。
fn auth_destination(next: Option<&str>) -> &'static str {
    match next {
        Some("updates") => "/settings/app?check_updates=1#updates",
        // 更新のインストールの後に、画面が自動で入り直した先（自動で確認は始めない）。
        Some("updated") => "/settings/app#updates",
        _ => "/",
    }
}

/// 使い捨て鍵をセッション Cookie に交換する。一度だけ有効（二度目は 401）。
pub async fn auth(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<AuthQuery>,
) -> Response {
    let accepted = q
        .key
        .as_deref()
        .is_some_and(|given| state.redeem_key(given) || state.redeem_handoff(given));
    if !accepted {
        // 常駐（`--tray`）にはコンソールに表示された URL が無く、鍵は「開く」のたびに置き換わって 5 分で失効する。
        // 起動し直す案内ではなく、アイコンから開き直す案内にする。
        let message = if state.is_resident() {
            crate::t!("ui.deny.key_resident")
        } else {
            crate::t!("ui.deny.key")
        };
        return (
            StatusCode::UNAUTHORIZED,
            views::bare_page(crate::t!("ui.deny.key_title"), message),
        )
            .into_response();
    }
    state.touch();
    // 常駐のログインは保存ファイルへ書くので、tokio のワーカーから外す。
    let s = state.clone();
    let Ok(issued) = blocking(move || s.login_cookie(&headers)).await else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            views::bare_page(crate::t!("ui.title.error"), crate::t!("ui.error.internal")),
        )
            .into_response();
    };
    let mut response = Redirect::to(auth_destination(q.next.as_deref())).into_response();
    if let Ok(cookie) = HeaderValue::from_str(&issued) {
        response.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    response
}

pub async fn asset_css() -> Response {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../../assets/ui/app.css"),
    )
        .into_response()
}

pub async fn asset_js() -> Response {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../assets/ui/app.js"),
    )
        .into_response()
}

/// 画面のフォント（IBM Plex Sans JP。実行ファイルへ埋め込み）。URL に版が入っていて中身が変わらないので、
/// 移動のたびに読み直さないよう長期間キャッシュさせる。
fn asset_font(bytes: &'static [u8]) -> Response {
    (
        [
            (header::CONTENT_TYPE, "font/woff2"),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        bytes,
    )
        .into_response()
}

pub async fn asset_font_regular() -> Response {
    asset_font(include_bytes!(
        "../../assets/ui/fonts/IBMPlexSansJP-Regular.woff2"
    ))
}

pub async fn asset_font_semibold() -> Response {
    asset_font(include_bytes!(
        "../../assets/ui/fonts/IBMPlexSansJP-SemiBold.woff2"
    ))
}

/// ファビコンとヘッダーのアイコン（実行ファイルへ埋め込み。CDN は使わない）。
pub async fn asset_icon() -> Response {
    (
        [(header::CONTENT_TYPE, "image/png")],
        include_bytes!("../../assets/icons/icon-64.png").as_slice(),
    )
        .into_response()
}

pub async fn not_found(State(state): State<AppState>) -> Response {
    error_page(
        &state,
        StatusCode::NOT_FOUND,
        crate::t!("ui.error.not_found"),
        "/",
    )
}

/// 画面の「終了」。サーバーを止める（実行中の run-now は完了を待つ）。
pub async fn shutdown(State(state): State<AppState>) -> Response {
    state.request_page_shutdown();
    html(DonePage {
        layout: layout(&state, crate::t!("ui.title.done"), "", None, None),
    })
}

// ---------------------------------------------------------------------------
// ホーム
// ---------------------------------------------------------------------------

/// 注意すべき設定（ホームに出す）。旧形式は、設定を保存し直すまで残る変換だけを示す。
fn warnings(c: &Config, legacy: Option<&LegacyNotice>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(l) = legacy {
        out.push(crate::t!("ui.warn.legacy", stopped = l.stopped));
    }
    if c.worker.permission == Permission::Bypass {
        out.push(crate::t!("ui.warn.bypass").into());
    }
    out
}

/// ホームの「次にやること」。既存のデータ（設定・既知のリポジトリの最新の保守）だけから作り、
/// 外部のプロセス（診断など）は起動しない。優先順に並べる。診断の失敗は、表示の後に app.js の `checkDoctor` が足す。
fn next_actions(cur: &Current, repos: &[RepoRow], watch_empty: bool) -> Vec<NextAction> {
    let mut out = Vec::new();
    if cur.broken.is_some() {
        out.push(NextAction {
            label: crate::t!("ui.next.broken").into(),
            href: "/settings/history".into(),
        });
        // 壊れた設定は読めないので、範囲・警告は見ない。
        return out;
    }
    if watch_empty {
        out.push(NextAction {
            label: crate::t!("ui.next.watch_empty").into(),
            href: "/watch".into(),
        });
    }
    for path in &cur.config.watch.folders {
        if !FsPath::new(path).is_dir() {
            out.push(NextAction {
                label: crate::t!("ui.next.folder_missing", path = path),
                href: "/watch#watch-folders".into(),
            });
        }
    }
    for r in repos {
        if r.last
            .as_ref()
            .is_some_and(|l| l.outcome_class == "status-fail")
        {
            out.push(NextAction {
                label: crate::t!("ui.next.failed", name = r.name),
                href: r.href.clone(),
            });
        }
    }
    if cur.legacy.is_some() {
        out.push(NextAction {
            label: crate::t!("ui.next.legacy").into(),
            href: "/settings/documents".into(),
        });
    }
    if cur.config.worker.permission == Permission::Bypass {
        out.push(NextAction {
            label: crate::t!("ui.next.bypass").into(),
            href: "/settings/worker".into(),
        });
    }
    out
}

/// ホームの「最近の保守」の件数。
const OVERVIEW_RUNS: usize = 5;

/// ホーム: 警告 → 最近の保守 + リポジトリ一覧。更新・版・設定ファイルは「アプリ」（`/settings/app`）にある。
pub async fn overview(State(state): State<AppState>, Query(q): Query<Msg>) -> Response {
    let msg = q.msg;
    render_off(&state, "/", move |s| {
        let cur = current(s);
        let repos = repo_rows(&known_in_range(&cur.config), true);
        let folders = cur.config.watch.folders.len();
        let active_note = if folders > 0 {
            crate::t!("ui.warn.push_count", count = folders)
        } else {
            String::new()
        };
        let watch_empty = cur.broken.is_none() && folders == 0;
        let warnings = if cur.broken.is_some() {
            Vec::new()
        } else {
            warnings(&cur.config, cur.legacy.as_ref())
        };
        let page = crate::runlog::load(None, None, OVERVIEW_RUNS);
        let activity = activity_view(&cur.config, runs_latest(&page));
        let recent_runs = run_views(&cur.config, &page);
        let next = next_actions(&cur, &repos, watch_empty);
        OverviewPage {
            layout: layout(
                s,
                crate::t!("ui.nav.overview"),
                "overview",
                msg.as_deref(),
                cur.broken,
            ),
            repos,
            watch_empty,
            warnings,
            active_note,
            recent_runs,
            activity,
            next,
        }
    })
    .await
}

/// 「実行中」の段階の表示名。知らない段階は汎用の文言にする（記録の文字列は画面に出さない）。
fn activity_phase_label(phase: &str, fixup: u32) -> String {
    match phase {
        "preparing" => crate::t!("ui.activity.phase.preparing").into(),
        "worker" => crate::t!("ui.activity.phase.worker").into(),
        "fixup" => crate::t!("ui.activity.phase.fixup", n = fixup),
        "checking" => crate::t!("ui.activity.phase.checking").into(),
        "committing" => crate::t!("ui.activity.phase.committing").into(),
        "pushing" => crate::t!("ui.activity.phase.pushing").into(),
        _ => crate::t!("ui.activity.phase.unknown").into(),
    }
}

/// 「実行中」パネルの内容（読み取りだけ。状態フォルダー・DB・ロックを作らない）。
fn activity_view(config: &Config, runs_latest: String) -> ActivityView {
    let now = crate::timing::now_secs() as u64;
    let records = crate::activity::list();
    let waiting = crate::queue::load();
    // 既知のリポジトリの解決（DB の読み取りとパスの正規化）は、記録か待ちがあるときだけ行う
    // （2 秒ごとのポーリングで毎回引かない）。
    let known = if records.is_empty() && waiting.is_empty() {
        Vec::new()
    } else {
        known_in_range(config)
    };
    let items = records
        .iter()
        .map(|a| ActivityItem {
            repo_name: views::folder_name(&a.repo_root),
            repo_root: a.repo_root.clone(),
            repo_href: known_href(&known, &a.repo_root),
            origin: match a.origin.as_str() {
                "hook" => crate::t!("ui.runs.origin.hook").into(),
                "run_now" => crate::t!("ui.runs.origin.run_now").into(),
                _ => crate::t!("ui.activity.origin_unknown").into(),
            },
            phase: activity_phase_label(&a.phase, a.fixup),
            started_at: a.started_at,
            deadline_at: a.deadline_at,
            elapsed: views::clock(now.saturating_sub(a.started_at)),
            remaining: views::clock(a.deadline_at.unwrap_or(0).saturating_sub(now)),
            pid: a.pid,
            worker_pid: a.worker_pid,
        })
        .collect();
    let (processes, process_error) = match cached_processes() {
        Ok(found) => (
            found
                .iter()
                .map(|p| ProcItem {
                    pid: p.pid,
                    started: read::unix_text(p.started_at as f64),
                    kind: if p.is_self {
                        crate::t!("ui.activity.kind.ui").into()
                    } else if records.iter().any(|a| a.pid == p.pid) {
                        crate::t!("ui.activity.kind.maintenance").into()
                    } else {
                        crate::t!("ui.activity.kind.other").into()
                    },
                })
                .collect(),
            false,
        ),
        Err(_) => (Vec::new(), true),
    };
    let queue = waiting
        .iter()
        .map(|e| QueueItem {
            repo_name: views::folder_name(&e.repo_root),
            repo_root: e.repo_root.clone(),
            repo_href: known_href(&known, &e.repo_root),
            enqueued: read::unix_text(e.enqueued_at),
            waiter_alive: matches!(
                (e.waiter_pid, e.waiter_started),
                (Some(p), Some(s)) if crate::activity::is_running(p, s)
            ),
            attempts: e.attempts,
            last_message: e
                .last_message
                .as_deref()
                .filter(|m| !m.is_empty())
                .map(views::redact),
        })
        .collect();
    ActivityView {
        now,
        queue,
        items,
        processes,
        process_error,
        runs_latest,
    }
}

/// プロセス一覧を使い回す時間（複数タブのポーリングで OS の列挙を繰り返さない）。
const PROCESS_CACHE: Duration = Duration::from_secs(2);

type ProcessSnapshot = Option<(Instant, Result<Vec<crate::activity::ProcInfo>, ()>)>;

/// プロセス一覧。直近 [`PROCESS_CACHE`] 以内に列挙した結果があれば、それを返す（プロセス全体で共有）。
fn cached_processes() -> Result<Vec<crate::activity::ProcInfo>, ()> {
    static CACHE: Mutex<ProcessSnapshot> = Mutex::new(None);
    let mut slot = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((at, found)) = slot.as_ref()
        && at.elapsed() < PROCESS_CACHE
    {
        return found.clone();
    }
    let found = crate::activity::processes().map_err(|_| ());
    *slot = Some((Instant::now(), found.clone()));
    found
}

/// 最新の保守履歴の識別値（新しい履歴が付くか、同じ履歴の試行が増えれば変わる。無ければ空）。
/// 画面に出す一覧と同じ読み取りの先頭行から作る（別々に読むと、間に終わった保守の分だけ識別値が先へ進み、
/// 一覧が取り直されなくなる）。
fn runs_latest(page: &crate::runlog::Page) -> String {
    page.rows
        .first()
        .map(|row| format!("{}-{}-{}", row.id, row.attempts, row.run.finished_at))
        .unwrap_or_default()
}

/// `?runs=1` で「最近の保守」も返す（保守が終わったときに JS が取り直す）。
#[derive(Deserialize, Default)]
pub struct ActivityQuery {
    runs: Option<String>,
}

/// ホームの「実行中」パネルの断片。ポーリング用で、無操作の自動終了の時間を延ばさない（guard.rs）。
pub async fn activity(State(state): State<AppState>, Query(q): Query<ActivityQuery>) -> Response {
    let show_runs = q.runs.as_deref() == Some("1");
    render_off(&state, "/", move |s| {
        let cur = current(s);
        // 識別値と「最近の保守」は同じ読み取りから作る（`runs_latest`）。
        let page = crate::runlog::load(None, None, OVERVIEW_RUNS);
        let activity = activity_view(&cur.config, runs_latest(&page));
        let recent_runs = if show_runs {
            run_views(&cur.config, &page)
        } else {
            Vec::new()
        };
        ActivityFragment {
            activity,
            show_runs,
            recent_runs,
        }
    })
    .await
}

/// 設定 › アプリ: アプリの更新・版と導入の形・設定ファイルの場所と状態。
pub async fn app_screen(State(state): State<AppState>, Query(q): Query<Msg>) -> Response {
    let msg = q.msg;
    render_off(&state, "/settings/app", move |s| {
        let cur = current(s);
        let status = app::status();
        let config_state = match (&cur.broken, cur.missing) {
            (Some(reason), _) => crate::t!("ui.app.config_broken", reason = reason),
            (None, true) => crate::t!("ui.app.config_missing").into(),
            (None, false) => crate::t!("ui.app.config_ok").into(),
        };
        let updates = UpdatePanel {
            managed: status["installForm"].as_str() == Some("setup"),
            auto_update: status["setup"]["autoUpdate"].as_bool().unwrap_or(true),
            tray_supported: cfg!(any(windows, target_os = "macos")),
            tray_autostart: status["setup"]["trayAutostart"].as_bool().unwrap_or(false),
        };
        AppPage {
            layout: layout(
                s,
                crate::t!("ui.title.app"),
                "app",
                msg.as_deref(),
                cur.broken,
            ),
            version: app::VERSION.to_string(),
            install_label: match status["installForm"].as_str() {
                Some("setup") => crate::t!("ui.app.form_setup"),
                Some("standalone") => crate::t!("ui.app.installed"),
                _ => crate::t!("ui.app.form_other"),
            },
            install_hint: status["installForm"].as_str() == Some("other"),
            config_path: s.store.config_file.display().to_string(),
            config_state,
            updates,
        }
    })
    .await
}

// ---------------------------------------------------------------------------
// アプリの更新（「アプリ」画面のパネル）
//
// 確認・インストールは POST（`guard` が Cookie・Origin・CSRF を検査）。JavaScript は `Accept: application/json` で
// 呼んで状態表示を更新し、JavaScript が無いときのフォーム送信は同じ処理を HTML の結果画面で返す。
// 外部通信の失敗は種別の文言だけを返す（更新元の URL・応答の中身は出さない。詳細は `app-update.log`）。
// ---------------------------------------------------------------------------

/// fetch（JavaScript）からの呼び出しか。
fn wants_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("application/json"))
}

/// 更新の操作の応答。JSON（fetch）か HTML の結果画面。`fields` は JSON だけに足す値。
fn update_reply(
    state: &AppState,
    headers: &HeaderMap,
    status: &str,
    message: String,
    fields: serde_json::Value,
) -> Response {
    if !wants_json(headers) {
        return html(UpdateResultPage {
            layout: layout(state, crate::t!("ui.updates.title"), "app", None, None),
            message,
        });
    }
    let mut body = serde_json::json!({ "status": status, "message": message });
    if let (Some(target), Some(extra)) = (body.as_object_mut(), fields.as_object()) {
        target.extend(extra.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    (
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        body.to_string(),
    )
        .into_response()
}

/// 「更新を確認」。間引きを無視して更新の有無だけを確認する（取得はインストールで行う）。
pub async fn update_check(State(state): State<AppState>, headers: HeaderMap) -> Response {
    use crate::app_update::PanelCheck;
    let outcome = match off_thread(&state, "/settings/app", |_| {
        crate::app_update::panel_check()
    })
    .await
    {
        Ok(outcome) => outcome,
        Err(response) => return *response,
    };
    let (status, message, latest) = match outcome {
        PanelCheck::Unmanaged => (
            "unsupported",
            crate::t!("ui.updates.unmanaged").to_string(),
            None,
        ),
        PanelCheck::Busy => ("busy", crate::t!("ui.updates.busy").to_string(), None),
        PanelCheck::Failed => (
            "failed",
            crate::t!("ui.updates.check_failed").to_string(),
            None,
        ),
        PanelCheck::UpToDate => (
            "upToDate",
            crate::t!("ui.updates.up_to_date").to_string(),
            None,
        ),
        PanelCheck::Available(version) => (
            "available",
            crate::t!("ui.updates.available", version = version),
            Some(version),
        ),
    };
    let fields = serde_json::json!({
        "available": latest.is_some(),
        "supported": status != "unsupported",
        "latest_version": latest,
        "current_version": app::VERSION,
    });
    update_reply(&state, &headers, status, message, fields)
}

/// 常駐のとき、更新の適用の後に更新器が新しい版の常駐を起動する引数。常駐でなければ None（適用だけで再起動しない）。
fn restart_args(state: &AppState) -> Option<Vec<String>> {
    #[cfg(any(windows, target_os = "macos"))]
    if state.is_resident() {
        let port = state.port();
        return Some(super::resident_args(
            (port != super::DEFAULT_PORT).then_some(port),
            false,
            !state.saves_logins(),
        ));
    }
    let _ = state;
    None
}

/// パネルのインストール本体。テスト用の機能（`test-support`）では、環境変数 `SCRIPTURA_TEST_PANEL_INSTALL`
/// （`applying` / `busy` / `failed` / `untrusted`）で結果を差し替えられる（実環境の更新器に触れずに応答を確かめるため）。
///
/// 差し替えでも本物と同じ順序で適用の前後の処理（`hooks`）を呼ぶ。`applying` は適用の直前に `before` を呼び、
/// `apply_failed` は `before` の後に依頼が失敗した形（`failed` を呼んで `Failed`）。環境変数
/// `SCRIPTURA_TEST_PANEL_INSTALL_HOLD` にファイルのパスがあれば、結果を返す直前に、そのファイルができるまで待つ
/// （最大 10 秒。進行中の状態を外から確かめるため）。
#[cfg(feature = "test-support")]
fn run_panel_install(
    restart: Option<Vec<String>>,
    hooks: Option<&crate::app_update::ApplyHooks>,
) -> crate::app_update::PanelInstall {
    use crate::app_update::PanelInstall;
    let before = || hooks.iter().for_each(|h| (h.before)());
    let hold = || {
        if let Some(path) = std::env::var_os("SCRIPTURA_TEST_PANEL_INSTALL_HOLD") {
            // 入口に着いた印（テストが固定の待ち時間なしで「進行中」を知るため）。
            let mut reached = path.clone();
            reached.push(".reached");
            let _ = std::fs::write(reached, "");
            let until = Instant::now() + Duration::from_secs(10);
            while !FsPath::new(&path).exists() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };
    let simulated = match std::env::var("SCRIPTURA_TEST_PANEL_INSTALL").as_deref() {
        Ok("applying") => {
            before();
            PanelInstall::Applying("9.9.9".into())
        }
        Ok("apply_failed") => {
            before();
            hold();
            hooks.iter().for_each(|h| (h.failed)());
            return PanelInstall::Failed;
        }
        Ok("busy") => PanelInstall::Busy,
        Ok("failed") => PanelInstall::Failed,
        Ok("untrusted") => PanelInstall::Untrusted,
        _ => return crate::app_update::panel_install(restart, hooks),
    };
    hold();
    simulated
}

#[cfg(not(feature = "test-support"))]
fn run_panel_install(
    restart: Option<Vec<String>>,
    hooks: Option<&crate::app_update::ApplyHooks>,
) -> crate::app_update::PanelInstall {
    crate::app_update::panel_install(restart, hooks)
}

/// 「更新をインストール」。確認 → 取得 → 署名者の検証 → 導入先の他プロセスの確認 → 適用の依頼。他のプロセスが動いて
/// いるときと保守の実行中は適用せずに見送る（強制終了しない）。適用を依頼できたら、応答を返した後にこのサーバーを
/// 終える（更新器はこのプロセスの終了を待って入れ替える）。常駐なら更新器が新しい版を起動する。
pub async fn update_install(State(state): State<AppState>, headers: HeaderMap) -> Response {
    use crate::app_update::PanelInstall;
    // 二重のインストールは受けない（後の要求が、先の引き継ぎのファイルを上書き・削除しないため）。
    let install = match state.begin_install() {
        super::InstallStart::Started(install) => install,
        super::InstallStart::Busy => {
            return update_reply(
                &state,
                &headers,
                "busy",
                crate::t!("ui.updates.busy").to_string(),
                serde_json::json!({}),
            );
        }
        super::InstallStart::Jobs => {
            return update_reply(
                &state,
                &headers,
                "jobs",
                crate::t!("ui.updates.jobs").to_string(),
                serde_json::json!({}),
            );
        }
    };
    let restart = restart_args(&state);
    let restarts = restart.is_some();
    // 常駐で再起動するときだけ、適用の依頼の直前（取得・検証の後）に引き継ぎ鍵を発行する（JSON 応答にだけ載せる）。
    let wants_handoff = restarts && wants_json(&headers);
    let issued: std::sync::Arc<Mutex<Option<String>>> = std::sync::Arc::default();
    let (worker_state, worker_issued) = (state.clone(), issued.clone());
    let outcome = blocking(move || {
        let issue = || {
            *worker_issued.lock().unwrap_or_else(|p| p.into_inner()) = worker_state.issue_handoff();
        };
        let withdraw = || {
            if let Some(key) = worker_issued
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take()
            {
                worker_state.withdraw_handoff(&key);
            }
        };
        let hooks = crate::app_update::ApplyHooks {
            before: &issue,
            failed: &withdraw,
        };
        // 排他は、このクロージャが終わる（失敗・panic の巻き戻しを含む）と下ろす。適用に進んだときだけ、
        // 再起動まで下ろさない（その間に「今すぐ保守」を始めさせない）。
        let result = run_panel_install(restart, wants_handoff.then_some(&hooks));
        if matches!(result, PanelInstall::Applying(_)) {
            install.keep();
            // 依頼している間に接続が切れて future が捨てられても、印だけが残らないよう、終了の通知もここで出す
            // （`.await` の後の通知と重なっても `notify_one` は許可を 1 つ貯めるだけ。graceful shutdown は処理中の応答を待つ）。
            worker_state.request_page_shutdown();
        }
        result
    })
    .await;
    let mut handoff_key = issued.lock().unwrap_or_else(|p| p.into_inner()).take();
    let applying = matches!(outcome, Ok(PanelInstall::Applying(_)));
    if !applying && let Some(key) = handoff_key.take() {
        // 適用に進まなかった（失敗・panic を含む）。自分が書いたファイルだけを消し、鍵も返さない。
        state.withdraw_handoff(&key);
    }
    let Ok(outcome) = outcome else {
        return internal(&state, "/settings/app");
    };
    let (status, message) = match outcome {
        PanelInstall::Unmanaged => ("unsupported", crate::t!("ui.updates.unmanaged").to_string()),
        PanelInstall::Busy => ("busy", crate::t!("ui.updates.busy").to_string()),
        PanelInstall::Failed => ("failed", crate::t!("ui.updates.install_failed").to_string()),
        PanelInstall::UpToDate => ("upToDate", crate::t!("ui.updates.up_to_date").to_string()),
        PanelInstall::OthersRunning => ("others", crate::t!("ui.updates.others").to_string()),
        PanelInstall::Untrusted => ("untrusted", crate::t!("ui.updates.untrusted").to_string()),
        PanelInstall::Applying(_) => {
            // 応答を返した後にサーバーを終える（`/shutdown` と同じ経路。実行中の run-now は完了を待つ）。
            state.request_page_shutdown();
            (
                "applying",
                if handoff_key.is_some() {
                    crate::t!("ui.updates.applied_handoff").to_string()
                } else if restarts {
                    crate::t!("ui.updates.applied_resident").to_string()
                } else {
                    crate::t!("ui.updates.applied_once").to_string()
                },
            )
        }
    };
    let mut fields = serde_json::json!({ "restarts": restarts && status == "applying" });
    if let (Some(key), Some(map)) = (handoff_key, fields.as_object_mut()) {
        map.insert("handoff_key".into(), serde_json::Value::String(key));
    }
    update_reply(&state, &headers, status, message, fields)
}

/// 更新の設定（自動更新・ログオン時の常駐）の保存。Setup 版だけ。値は `app_update` の関数が状態フォルダーへ書く
/// （CLI の `update --auto`・`ui --autostart` と同じ経路）。
pub async fn update_settings(
    State(state): State<AppState>,
    Extension(form): Extension<FormData>,
) -> Response {
    let auto = form.checked("auto_update");
    let tray = form.checked("tray_autostart");
    let has_tray = form.get("has_tray") == Some("1") && cfg!(any(windows, target_os = "macos"));
    let result = match off_thread(&state, "/settings/app", move |_| {
        if !crate::app_update::is_managed() {
            return Err(crate::t!("ui.updates.unmanaged").to_string());
        }
        crate::app_update::update_command(crate::app_update::UpdateAction::SetAuto(auto))?;
        if has_tray {
            crate::app_update::set_tray_autostart(tray)?;
        }
        Ok(())
    })
    .await
    {
        Ok(result) => result,
        Err(response) => return *response,
    };
    match result {
        Ok(()) => Redirect::to("/settings/app?msg=update_settings#updates").into_response(),
        Err(message) => error_page(
            &state,
            StatusCode::BAD_REQUEST,
            views::redact(&message),
            "/settings/app#updates",
        ),
    }
}

// ---------------------------------------------------------------------------
// リポジトリ
// ---------------------------------------------------------------------------

/// 状態 DB にある既知のリポジトリの一覧（監視の範囲の編集は `/watch`）。
pub async fn repos(State(state): State<AppState>, Query(q): Query<Msg>) -> Response {
    let msg = q.msg;
    render_off(&state, "/", move |s| {
        let cur = current(s);
        let repos = repo_rows(&known_in_range(&cur.config), true);
        ReposPage {
            layout: layout(
                s,
                crate::t!("ui.nav.repos"),
                "repos",
                msg.as_deref(),
                cur.broken,
            ),
            repos,
        }
    })
    .await
}

/// 監視の範囲: 監視フォルダー・除外・対象ブランチ・Web サイトの指定。
pub async fn watch(State(state): State<AppState>, Query(q): Query<Msg>) -> Response {
    let msg = q.msg;
    render_off(&state, "/", move |s| {
        let cur = current(s);
        let watch = &cur.config.watch;
        WatchPage {
            layout: layout(
                s,
                crate::t!("ui.nav.watch"),
                "watch",
                msg.as_deref(),
                cur.broken.clone(),
            ),
            revision: cur.revision.to_string(),
            folders: watch
                .folders
                .iter()
                .map(|path| WatchFolder {
                    path: path.clone(),
                    missing: !FsPath::new(path).is_dir(),
                })
                .collect(),
            exclude: watch.exclude.clone(),
            branches: watch.branches.join(", "),
            effective_branches: watch.effective_branches().join(", "),
            sites: cur
                .config
                .kinds
                .get(Document::Changelog.id())
                .and_then(|k| k.changelog.as_ref())
                .map_or_else(Vec::new, |c| c.sites.clone()),
        }
    })
    .await
}

/// 監視の範囲への操作の種類。
#[derive(Clone, Copy, PartialEq, Eq)]
enum WatchOp {
    AddFolder,
    RemoveFolder,
    Exclude,
    Include,
    Branches,
}

/// 対象外・監視フォルダーの一覧から、`path` と同じ場所の項目を取り除く（ops と同じ照合: 入力そのものと
/// `watch_path` で正規化した後の両方）。
fn without_path(list: &mut Vec<String>, path: &str) {
    let mut keys = vec![normalize_root(path, cfg!(windows))];
    if let Ok(stored) = ops::watch_path(path) {
        keys.push(normalize_root(&stored, cfg!(windows)));
    }
    list.retain(|p| !keys.contains(&normalize_root(p, cfg!(windows))));
}

/// 確認の判定のため、操作を設定の写しへ当てる。範囲が狭まる操作は何も変えない（確認が要らないため）。
/// 範囲が広がる操作は、ops と同じ結果になるよう同じ照合で当てる（当てないと確認が素通りする）。
fn preview_watch(
    c: &mut Config,
    op: WatchOp,
    path: &str,
    branches: &[String],
) -> Result<(), String> {
    match op {
        WatchOp::AddFolder => {
            let stored = ops::watch_path(path)?;
            if !FsPath::new(&stored).is_dir() {
                return Err(crate::t!("ops.watch_missing_folder", path = stored));
            }
            let key = normalize_root(&stored, cfg!(windows));
            if !c
                .watch
                .folders
                .iter()
                .any(|p| normalize_root(p, cfg!(windows)) == key)
            {
                c.watch.folders.push(stored);
            }
        }
        WatchOp::Include => without_path(&mut c.watch.exclude, path),
        WatchOp::Branches => {
            let mut list: Vec<String> = Vec::new();
            for branch in branches.iter().map(|b| b.trim().to_string()) {
                if !list.contains(&branch) {
                    list.push(branch);
                }
            }
            c.watch.branches = list;
        }
        WatchOp::RemoveFolder | WatchOp::Exclude => {}
    }
    Ok(())
}

/// 監視の範囲の変更 POST の共通処理。版の照合・変更履歴・保存は他の設定と同じ `apply_change` と ops を通り、
/// 範囲が広がる操作（フォルダーの追加・除外の解除・ブランチの追加）だけが二段階確認を挟む。
async fn watch_change(
    state: AppState,
    form: FormData,
    action: &'static str,
    op: WatchOp,
) -> Response {
    let from_view = form.get("from") == Some("view");
    let path = if op == WatchOp::Branches {
        String::new()
    } else {
        let Some(path) = form.text("path") else {
            return error_page(
                &state,
                StatusCode::BAD_REQUEST,
                crate::t!("ui.error.watch_path"),
                "/watch",
            );
        };
        path
    };
    let branches = comma_list(form.get("branches"));
    // 詳細の画面から押した操作は、その詳細へ戻す（無ければ「監視の範囲」）。
    let back = if from_view {
        view_href(&path)
    } else {
        "/watch".to_string()
    };
    let (preview_path, preview_branches) = (path.clone(), branches.clone());
    let done_back = back.clone();
    apply_change(
        &state,
        action,
        &form,
        &back,
        Vec::new(),
        move |c| preview_watch(c, op, &preview_path, &preview_branches),
        move |s, rev| {
            let done = match op {
                WatchOp::AddFolder => ops::watch_add(&s.store, &path, Some(rev)),
                WatchOp::RemoveFolder => ops::watch_remove(&s.store, &path, Some(rev)),
                WatchOp::Exclude => ops::set_excluded(&s.store, &path, true, Some(rev)),
                // 詳細画面の「再開」だけ、親の除外の配下なら断る。一覧の除外の解除は、その項目を外すだけ。
                WatchOp::Include if from_view => ops::resume(&s.store, &path, Some(rev)),
                WatchOp::Include => ops::set_excluded(&s.store, &path, false, Some(rev)),
                WatchOp::Branches => ops::set_branches(&s.store, branches, Some(rev)),
            }?;
            let msg = if done.changed { "saved" } else { "unchanged" };
            let sep = if done_back.contains('?') { '&' } else { '?' };
            Ok(format!("{done_back}{sep}msg={msg}"))
        },
    )
    .await
}

pub async fn repos_watch_add(
    State(state): State<AppState>,
    Extension(form): Extension<FormData>,
) -> Response {
    watch_change(state, form, "/repos/watch/add", WatchOp::AddFolder).await
}

pub async fn repos_watch_remove(
    State(state): State<AppState>,
    Extension(form): Extension<FormData>,
) -> Response {
    watch_change(state, form, "/repos/watch/remove", WatchOp::RemoveFolder).await
}

pub async fn repos_exclude_add(
    State(state): State<AppState>,
    Extension(form): Extension<FormData>,
) -> Response {
    watch_change(state, form, "/repos/exclude/add", WatchOp::Exclude).await
}

pub async fn repos_exclude_remove(
    State(state): State<AppState>,
    Extension(form): Extension<FormData>,
) -> Response {
    watch_change(state, form, "/repos/exclude/remove", WatchOp::Include).await
}

pub async fn repos_branches(
    State(state): State<AppState>,
    Extension(form): Extension<FormData>,
) -> Response {
    watch_change(state, form, "/repos/branches", WatchOp::Branches).await
}

/// Web サイトの指定・解除（詳細画面のボタン）。削除が起きる指定は `dangers` が二段階確認を挟む。
async fn site_change(
    state: AppState,
    form: FormData,
    action: &'static str,
    site: bool,
) -> Response {
    // 「監視の範囲」から押した操作は `/watch` へ、詳細から押した操作は従来どおり詳細へ戻す。
    let from_watch = form.get("from") == Some("watch");
    let Some(path) = form.text("path") else {
        return error_page(
            &state,
            StatusCode::BAD_REQUEST,
            crate::t!("ui.error.watch_path"),
            "/watch",
        );
    };
    let back = if from_watch {
        "/watch".to_string()
    } else {
        view_href(&path)
    };
    let preview_path = path.clone();
    let done_back = back.clone();
    apply_change(
        &state,
        action,
        &form,
        &back,
        Vec::new(),
        move |c| {
            ops::apply_site(c, &ops::site_path(&preview_path, site)?, site);
            Ok(())
        },
        move |s, rev| {
            let done = ops::set_site(&s.store, &path, site, Some(rev))?;
            let msg = if done.changed { "saved" } else { "unchanged" };
            let sep = if done_back.contains('?') { '&' } else { '?' };
            Ok(format!("{done_back}{sep}msg={msg}"))
        },
    )
    .await
}

pub async fn repos_site_add(
    State(state): State<AppState>,
    Extension(form): Extension<FormData>,
) -> Response {
    site_change(state, form, "/repos/site/add", true).await
}

pub async fn repos_site_remove(
    State(state): State<AppState>,
    Extension(form): Extension<FormData>,
) -> Response {
    site_change(state, form, "/repos/site/remove", false).await
}

/// 旧 `POST /repos/{enable,enrollment,pause,resume,documents,disable}`。リポジトリの登録は廃止したので、
/// 古い画面からの送信は何も変えず断る。
pub async fn repos_stale(State(state): State<AppState>) -> Response {
    error_page(
        &state,
        StatusCode::BAD_REQUEST,
        crate::t!("ui.error.repos_stale"),
        "/watch",
    )
}

/// 旧 `GET /repos/{n}`（番号によるリポジトリの詳細）。一覧へ転送する。
pub async fn repo_moved() -> Response {
    Redirect::to("/repos").into_response()
}

#[derive(Deserialize, Default)]
pub struct ViewQuery {
    root: Option<String>,
    msg: Option<String>,
}

/// リポジトリの詳細。状態 DB にあるルートで、監視範囲内のときだけ表示する（それ以外は 404）。
pub async fn repo_detail(State(state): State<AppState>, Query(q): Query<ViewQuery>) -> Response {
    let raw = q.root.unwrap_or_default();
    let msg = q.msg;
    let built = match off_thread(&state, "/repos", move |s| {
        let cur = current(s);
        let known = known_in_range(&cur.config);
        let entry = find_known(&known, &raw)?.clone();
        let row = repo_row(&entry);
        let root = FsPath::new(&entry.0);
        let (kinds, kinds_error) = match ops::docs_overview(&s.store, root) {
            Ok(o) => (
                o.kinds
                    .iter()
                    .map(|k| KindStatus {
                        id: k.kind.id().to_string(),
                        name: k.kind.document.name().to_string(),
                        enabled: k.enabled,
                        site: k.site,
                        files: k
                            .files
                            .iter()
                            .map(|f| match (f.exists, f.chars) {
                                (true, Some(c)) => {
                                    crate::t!("ui.repo.file_chars", path = f.path, count = c)
                                }
                                (true, None) => crate::t!("ui.repo.file_exists", path = f.path),
                                (false, _) => crate::t!("ui.repo.file_missing", path = f.path),
                            })
                            .collect(),
                        template: match &k.template {
                            ops::TemplateState::None => "-".to_string(),
                            ops::TemplateState::Builtin => crate::t!("ui.template.builtin").into(),
                            ops::TemplateState::Ok { bytes } => crate::t!(
                                "ui.template.bytes",
                                spec = k.template_spec,
                                bytes = bytes
                            ),
                            ops::TemplateState::Error(e) => crate::t!(
                                "cli.docs.template_error",
                                spec = k.template_spec,
                                error = e
                            ),
                        },
                        last_done: k
                            .last_done
                            .as_ref()
                            .map(|r| {
                                crate::t!(
                                    "ui.repo.last_done_at",
                                    time = views::local_time(&read::unix_text(r.last_done_at)),
                                    commit = views::short_sha(&r.last_commit)
                                )
                            })
                            .unwrap_or_else(|| crate::t!("ui.repo.no_record").into()),
                    })
                    .collect(),
                String::new(),
            ),
            Err(e) => (Vec::new(), views::redact(&e)),
        };
        let cursors: Vec<CursorRow> = read::cursors(root)
            .into_iter()
            .map(|c| CursorRow {
                upstream: c.upstream,
                updated_at: c.updated_at,
                pushed_commit: views::short_sha(&c.pushed_commit),
                error: c.error.map(|e| views::redact(&e)).unwrap_or_default(),
            })
            .collect();
        let event =
            |phase: String, at: String, error: Option<String>, warning: Option<String>| EventRow {
                phase_label: publication_phase_label(&phase),
                at,
                phase,
                error: error.map(|e| views::redact(&e)).unwrap_or_default(),
                warning: warning.map(|w| views::redact(&w)).unwrap_or_default(),
            };
        let (publication, events) = match read::publication(root) {
            Some(p) => (
                Some(event(p.phase, p.updated_at, p.error, p.warning)),
                p.history
                    .into_iter()
                    .map(|e| event(e.phase, e.at, e.error, e.warning))
                    .collect(),
            ),
            None => (None, Vec::new()),
        };
        Some(RepoPage {
            layout: layout(
                s,
                crate::t!("ui.title.repo"),
                "repos",
                msg.as_deref(),
                cur.broken.clone(),
            ),
            revision: cur.revision.to_string(),
            // 指定の一覧にあるか（外す操作が設定を変えるか）。効いているかは種類の `site`。
            site_listed: {
                let mut without = cur.config.clone();
                ops::apply_site(&mut without, &entry.0, false);
                without != cur.config
            },
            effective_branches: cur.config.watch.effective_branches().join(", "),
            excluded_by: if row.excluded {
                ops::excluded_by_parent(&cur.config.watch, &entry.0).unwrap_or_default()
            } else {
                String::new()
            },
            runs_href: format!(
                "/history?{}",
                url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("repo", &entry.0)
                    .finish()
            ),
            recent_runs: run_views_with(&known, &crate::runlog::load(Some(&entry.0), None, 5)),
            internal_open: cursors.iter().any(|c| !c.error.is_empty())
                || publication
                    .iter()
                    .chain(events.iter())
                    .any(|e| !e.error.is_empty() || !e.warning.is_empty()),
            repo: row,
            kinds,
            kinds_error,
            cursors,
            publication,
            events,
        })
    })
    .await
    {
        Ok(built) => built,
        Err(response) => return *response,
    };
    match built {
        Some(page) => html(page),
        None => error_page(
            &state,
            StatusCode::NOT_FOUND,
            crate::t!("ui.error.repo_unknown"),
            "/repos",
        ),
    }
}

/// フォームの root から、状態 DB にあり監視範囲内のリポジトリを引く（DB のキーと詳細へのリンクを返す）。
/// 無ければ 404 の応答。フォームの値は照合にだけ使う。
async fn require_repo(
    state: &AppState,
    form: &FormData,
) -> Result<(String, String), Box<Response>> {
    let raw = form.get("root").map(str::to_string);
    let found = off_thread(state, "/repos", move |s| {
        let cur = current(s);
        let known = known_in_range(&cur.config);
        raw.and_then(|raw| {
            find_known(&known, &raw).map(|(root, _)| (root.clone(), view_href(root)))
        })
    })
    .await?;
    found.ok_or_else(|| {
        Box::new(error_page(
            state,
            StatusCode::NOT_FOUND,
            crate::t!("ui.error.repo_unknown"),
            "/repos",
        ))
    })
}

// ---------------------------------------------------------------------------
// run-now（バックグラウンドジョブ）
// ---------------------------------------------------------------------------

/// run-now のジョブ 1 件。
#[derive(Clone)]
pub struct Job {
    root: String,
    /// 戻り先（リポジトリの詳細）。
    back: String,
    started: String,
    /// 開始（UNIX 秒）。
    started_at: u64,
    /// 完了（UNIX 秒）。完了後の所要時間の固定に使う。
    finished_at: Option<u64>,
    /// 実行中は画面の更新で最後に見えた段階、完了後は保守が終わったときの段階（`JOB_STEPS` の添字）。
    /// 失敗した段階の表示に使う。
    reached: Option<usize>,
    /// 完了した保守の記録の結果（`runlog` の outcome）。記録が無ければ None。
    /// commit・push に届いたかは `committed` のときだけ数える。
    outcome: Option<String>,
    result: Option<JobResult>,
}

/// 実行状況の段階（`activity` の段階 id のうち、追い修正は worker にまとめる）。
const JOB_STEPS: [&str; 5] = ["preparing", "worker", "checking", "committing", "pushing"];

/// 公開の進行（publication）の段階の表示名。知らない値は空（画面は生の値だけを出す）。
fn publication_phase_label(phase: &str) -> String {
    match phase {
        "worker_pending" => crate::t!("ui.repo.phase_name.worker_pending"),
        "worker_running" => crate::t!("ui.repo.phase_name.worker_running"),
        "ready" => crate::t!("ui.repo.phase_name.ready"),
        "worker_failed" => crate::t!("ui.repo.phase_name.worker_failed"),
        "interrupted_recovered" => crate::t!("ui.repo.phase_name.interrupted_recovered"),
        "committing" => crate::t!("ui.repo.phase_name.committing"),
        "staged" => crate::t!("ui.repo.phase_name.staged"),
        "push_pending" => crate::t!("ui.repo.phase_name.push_pending"),
        "complete" => crate::t!("ui.repo.phase_name.complete"),
        _ => "",
    }
    .into()
}

fn job_step_index(phase: &str) -> Option<usize> {
    match phase {
        "preparing" => Some(0),
        "worker" | "fixup" => Some(1),
        "checking" => Some(2),
        "committing" => Some(3),
        "pushing" => Some(4),
        _ => None,
    }
}

fn job_step_label(index: usize) -> String {
    match index {
        0 => crate::t!("ui.job.step.preparing").into(),
        1 => crate::t!("ui.job.step.worker").into(),
        2 => crate::t!("ui.job.step.checking").into(),
        3 => crate::t!("ui.job.step.committing").into(),
        _ => crate::t!("ui.job.step.pushing").into(),
    }
}

/// 段階 `i` の状態（`done` / `current` / `pending` / `failed` / `none`）。
/// `published` は成功かつ保守の記録が `committed`（commit・push まで届いた）のとき。
fn job_step_state(
    i: usize,
    running: bool,
    ok: bool,
    published: bool,
    reached: Option<usize>,
) -> &'static str {
    use std::cmp::Ordering;
    if running {
        return match i.cmp(&reached.unwrap_or(0)) {
            Ordering::Less => "done",
            Ordering::Equal => "current",
            Ordering::Greater => "pending",
        };
    }
    if published {
        return "done";
    }
    if ok {
        // 届かなかった段階は「なし」。見えた段階（検査まで）だけを済みにする。
        return if i <= reached.unwrap_or(0).min(2) {
            "done"
        } else {
            "none"
        };
    }
    match reached.map(|r| i.cmp(&r)) {
        Some(Ordering::Less) => "done",
        Some(Ordering::Equal) => "failed",
        _ => "pending",
    }
}

/// ジョブの表示用の状態。`record` は実行中の保守の記録（無ければ直前に見えた段階を使う）。
fn job_status(job: &mut Job, record: Option<&crate::activity::Activity>, now: u64) -> JobStatus {
    let running = job.result.is_none();
    if let Some(i) = record.and_then(|a| job_step_index(&a.phase)) {
        job.reached = Some(i);
    }
    let current = job.reached.unwrap_or(0);
    let ok = job.result.as_ref().is_some_and(|r| r.ok);
    // 成功でも commit・push まで届いたとは限らない（変更なし・却下・再開など）。
    let published = ok && job.outcome.as_deref() == Some("committed");
    let steps = (0..JOB_STEPS.len())
        .map(|i| {
            let state = job_step_state(i, running, ok, published, job.reached);
            JobStep {
                label: job_step_label(i),
                state,
                state_label: match state {
                    "done" => crate::t!("ui.job.state.done").into(),
                    "current" => crate::t!("ui.job.state.current").into(),
                    "failed" => crate::t!("ui.job.state.failed").into(),
                    "none" => crate::t!("ui.job.state.none").into(),
                    _ => crate::t!("ui.job.state.pending").into(),
                },
                pushed: published && i == JOB_STEPS.len() - 1 && job.reached == Some(i),
            }
        })
        .collect();
    let end = job.finished_at.unwrap_or(now);
    let stage_at = record.filter(|_| running).map(|a| a.phase_at);
    let (stage_key, announce) = if running {
        let label = record.map_or_else(
            || job_step_label(current),
            |a| activity_phase_label(&a.phase, a.fixup),
        );
        (
            record.map_or_else(
                || JOB_STEPS[current].to_string(),
                |a| format!("{}:{}", a.phase, a.fixup),
            ),
            crate::t!("ui.job.stage", phase = label),
        )
    } else {
        (
            if ok { "done" } else { "failed" }.to_string(),
            job.result
                .as_ref()
                .map(|r| r.message.clone())
                .unwrap_or_default(),
        )
    };
    JobStatus {
        running,
        ok,
        message: job
            .result
            .as_ref()
            .map(|r| r.message.clone())
            .unwrap_or_default(),
        now,
        started_at: job.started_at,
        stage_at,
        elapsed: views::clock(end.saturating_sub(job.started_at)),
        stage_elapsed: stage_at
            .map(|at| views::clock(now.saturating_sub(at)))
            .unwrap_or_default(),
        stage_key,
        announce,
        steps,
    }
}

/// 実行中の保守の記録のうち、このジョブのもの（root の表記ゆれは大文字小文字だけ吸収する）。
fn job_record(job: &Job) -> Option<crate::activity::Activity> {
    if job.result.is_some() {
        return None;
    }
    let want = crate::maintenance::normcase(&job.root);
    crate::activity::list()
        .into_iter()
        .find(|a| a.origin == "run_now" && crate::maintenance::normcase(&a.repo_root) == want)
}

#[derive(Clone)]
struct JobResult {
    ok: bool,
    message: String,
}

/// ジョブ履歴の上限（完了済みだけを古い順に追い出す。実行中は消さない）。
const JOB_HISTORY_LIMIT: usize = 20;

/// run-now のジョブ一覧（完了済みは新しい 20 件だけ保つ）と、更新のインストール中の印
/// （run-now の受付と同じロックの下で読み書きし、すれ違いを防ぐ）。
#[derive(Default)]
pub struct Jobs {
    next: u64,
    list: BTreeMap<u64, Job>,
    installing: bool,
}

impl Jobs {
    /// 更新のインストール中か。
    pub(crate) fn installing(&self) -> bool {
        self.installing
    }

    pub(crate) fn set_installing(&mut self, on: bool) {
        self.installing = on;
    }

    /// 件数が `limit` を超える間、完了済みのうち最も古いものを消す（完了済みが無ければ止める）。
    pub(crate) fn evict_completed(&mut self, limit: usize) {
        while self.list.len() > limit {
            let Some(oldest) = self
                .list
                .iter()
                .find(|(_, j)| j.result.is_some())
                .map(|(k, _)| *k)
            else {
                break;
            };
            self.list.remove(&oldest);
        }
    }

    /// 実行中の件数。
    pub fn running(&self) -> usize {
        self.list.values().filter(|j| j.result.is_none()).count()
    }
}

fn run_now_result(result: Result<RunNow, String>) -> JobResult {
    match result {
        Ok(RunNow::Completed) => JobResult {
            ok: true,
            message: crate::t!("ui.job.completed").into(),
        },
        Err(e) => JobResult {
            ok: false,
            message: views::redact(&e),
        },
    }
}

/// ジョブの完了を必ず書く。保守が panic して巻き戻るときも、失敗として終わらせる（実行中のままだと、
/// 同じリポジトリの再実行・更新のインストール・無操作の終了がプロセスの終了まで止まる）。
struct JobFinisher<'a> {
    jobs: &'a Mutex<Jobs>,
    id: u64,
    /// 保守の記録の結果と、画面に出す結果。None のまま手放すと失敗にする。
    done: Option<(Option<String>, JobResult)>,
}

impl Drop for JobFinisher<'_> {
    fn drop(&mut self) {
        let (outcome, result) = self.done.take().unwrap_or_else(|| {
            (
                None,
                JobResult {
                    ok: false,
                    message: crate::t!("ui.error.internal").into(),
                },
            )
        });
        // 画面の更新は途中の段階を見落とすので、終わったときの段階は保守の記録から取る。
        let last = crate::activity::take_last_phase().and_then(|phase| job_step_index(&phase));
        let mut jobs = self.jobs.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(job) = jobs.list.get_mut(&self.id) {
            job.reached = last.or(job.reached);
            job.finished_at = Some(crate::timing::now_secs() as u64);
            job.outcome = outcome;
            job.result = Some(result);
        }
    }
}

/// run-now を始める。文書を実際に commit・push するので、常に二段階確認を挟む。
pub async fn repo_run_now(
    State(state): State<AppState>,
    Extension(form): Extension<FormData>,
) -> Response {
    let (root, back) = match require_repo(&state, &form).await {
        Ok(x) => x,
        Err(response) => return *response,
    };
    let job_back = back.clone();
    let extra = vec![crate::t!("ui.danger.run_now_push", repo = root)];
    apply_change(
        &state,
        "/repos/run-now",
        &form,
        &back,
        extra,
        |_| Ok(()),
        move |s, rev| {
            // 確認（push かどうかの判定）の後に設定が変わっていれば始めない。run_now_for は設定を
            // 読み直すので、確認した版と同じ版で動くことをここで確かめる（以降の僅かな競合は残る）。
            let now = config::read_at(&s.store.config_file).revision;
            if now != *rev {
                return Err(UpdateError::Conflict {
                    expected: rev.clone(),
                    actual: now,
                });
            }
            let started_at = crate::timing::now_secs() as u64;
            let id = {
                let mut jobs = s.jobs.lock().unwrap_or_else(|p| p.into_inner());
                // 更新のインストール中（適用後の再起動待ちを含む）は始めない。
                if jobs.installing() {
                    return Err(UpdateError::Rejected(
                        crate::t!("ui.error.update_installing").into(),
                    ));
                }
                if jobs
                    .list
                    .values()
                    .any(|j| j.root == root && j.result.is_none())
                {
                    return Err(UpdateError::Rejected(
                        crate::t!("ui.error.job_running").into(),
                    ));
                }
                jobs.next += 1;
                let id = jobs.next;
                jobs.list.insert(
                    id,
                    Job {
                        root: root.clone(),
                        back: job_back,
                        started: read::unix_text(jiff::Timestamp::now().as_second() as f64),
                        started_at,
                        finished_at: None,
                        reached: None,
                        outcome: None,
                        result: None,
                    },
                );
                jobs.evict_completed(JOB_HISTORY_LIMIT);
                id
            };
            let worker = s.clone();
            // spawn_blocking はランタイムの破棄時に完了を待たれる（保守の途中で切らない）。
            // 結果の文言は、起動した画面の言語で作る（ブロッキングスレッドへ言語を明示して渡す）。
            let language = crate::locale::current();
            tokio::runtime::Handle::current().spawn_blocking(move || {
                crate::locale::scoped(language, || {
                    // 同じスレッドで前に終わった保守の段階を持ち越さない。
                    let _ = crate::activity::take_last_phase();
                    let mut finisher = JobFinisher {
                        jobs: &worker.jobs,
                        id,
                        done: None,
                    };
                    let result = ops::run_now_for(&worker.store, FsPath::new(&root), None);
                    let done = run_now_result(result);
                    // この実行の記録（開始以降に終わった run_now のもの）だけを結果として使う。
                    let started = started_at as f64 - 1.0;
                    let outcome = crate::runlog::load(Some(&root), None, 1)
                        .rows
                        .into_iter()
                        .next()
                        .filter(|r| r.run.origin == "run_now" && r.run.finished_at >= started)
                        .map(|r| r.run.outcome);
                    finisher.done = Some((outcome, done));
                })
            });
            Ok(format!("/jobs/{id}"))
        },
    )
    .await
}

/// ジョブの表示用の状態を作る（保守の記録の読み取りはロックの外）。無いジョブは None。
fn job_snapshot(state: &AppState, id: u64) -> Option<(Job, JobStatus)> {
    let snapshot = {
        let jobs = state.jobs.lock().unwrap_or_else(|p| p.into_inner());
        jobs.list.get(&id).cloned()
    };
    let mut copy = snapshot?;
    let record = job_record(&copy);
    let status = job_status(&mut copy, record.as_ref(), crate::timing::now_secs() as u64);
    // 見えた段階を覚える（失敗したときに、どの段階で止まったかを出すため）。
    // 同じロックの中で新しいときだけ上書きし、並行した更新で段階が戻らないようにする。
    let mut jobs = state.jobs.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(j) = jobs.list.get_mut(&id)
        && j.result.is_none()
        && copy.reached > j.reached
    {
        j.reached = copy.reached;
    }
    Some((copy, status))
}

pub async fn job(State(state): State<AppState>, Path(id): Path<u64>) -> Response {
    let s = state.clone();
    let snapshot = blocking(move || job_snapshot(&s, id)).await.ok().flatten();
    match snapshot {
        Some((j, status)) => html(JobPage {
            layout: layout(&state, crate::t!("ui.repo.run_now"), "history", None, None),
            id,
            root: j.root,
            back: j.back,
            started: j.started,
            status,
        }),
        None => error_page(
            &state,
            StatusCode::NOT_FOUND,
            crate::t!("ui.error.job_missing"),
            "/repos",
        ),
    }
}

/// 実行状況の更新される部分の断片。ポーリング用で、無操作の自動終了の時間を延ばさない（guard.rs）。
pub async fn job_status_fragment(State(state): State<AppState>, Path(id): Path<u64>) -> Response {
    let s = state.clone();
    let snapshot = blocking(move || job_snapshot(&s, id)).await.ok().flatten();
    match snapshot {
        Some((_, status)) => html(JobFragment { status }),
        None => error_page(
            &state,
            StatusCode::NOT_FOUND,
            crate::t!("ui.error.job_missing"),
            "/repos",
        ),
    }
}

// ---------------------------------------------------------------------------
// 設定 › 文書（既定の対象の文書と、文書の種類）
// ---------------------------------------------------------------------------

fn when_label(when: When) -> &'static str {
    match when {
        When::Push => crate::t!("ui.when.push"),
        When::Release => crate::t!("ui.when.release"),
        When::Manual => crate::t!("ui.when.manual"),
    }
}

fn template_text(spec: &kinds::TemplateSpec) -> String {
    match spec {
        kinds::TemplateSpec::Builtin => "builtin".into(),
        kinds::TemplateSpec::None => "none".into(),
        kinds::TemplateSpec::File(s) => s.clone(),
    }
}

fn limits_text(k: &kinds::ResolvedKind) -> String {
    let mut out = Vec::new();
    if let Some(n) = k.max_chars {
        out.push(crate::t!("cli.docs.chars", n = n));
    }
    if let Some(n) = k.max_bytes {
        out.push(crate::t!("cli.docs.bytes", n = n));
    }
    if out.is_empty() {
        crate::t!("cli.none").into()
    } else {
        out.join(" / ")
    }
}

/// 種類の表の行（組み込み・カスタムと、末尾の追加の行）。追加の行は、カスタム種類が上限に達していれば出さない。
fn kind_rows(state: &AppState, cur: &Current, open: Option<&str>) -> Vec<KindRow> {
    let global_language = cur.config.defaults.language.is_some();
    let mut rows: Vec<KindRow> = all_documents(&cur.config)
        .iter()
        .filter_map(|d| kinds::resolve_kind(&cur.config, d))
        .map(|k| {
            let settings = cur.config.kinds.get(k.id()).cloned().unwrap_or_default();
            let form = kind_form(k.id(), &settings);
            KindRow {
                id: k.id().to_string(),
                name: k.document.name().to_string(),
                builtin: k.document.is_builtin(),
                is_new: false,
                open: open == Some(k.id()),
                limits: limits_text(&k),
                global_language,
                template: template_text(&k.template),
                customized: cur.config.kinds.contains_key(k.id()),
                resolved: resolved_summary(&cur.config, k.id()),
                editor: template_editor(&state.store, settings.template.as_deref()),
                form,
            }
        })
        .collect();
    if rows.iter().filter(|r| !r.builtin).count() < kinds::MAX_CUSTOM_KINDS {
        // 新しいカスタム種類の初期値（上限 3000 文字）を見せる。追加するかどうかは id の欄だけで決まる。
        let initial = KindSettings {
            max_chars: Some(config::NEW_KIND_MAX_CHARS),
            ..KindSettings::default()
        };
        rows.push(KindRow {
            id: NEW_KIND_ROW.to_string(),
            name: crate::t!("ui.kinds.new_kind").to_string(),
            builtin: false,
            is_new: true,
            open: open == Some(NEW_KIND_ROW),
            limits: String::new(),
            global_language,
            template: "none".to_string(),
            customized: false,
            resolved: Vec::new(),
            editor: None,
            form: kind_form("", &initial),
        });
    }
    rows
}

/// 設定 › 文書。上段は「すべての文書に共通の設定」、下段は種類の一覧（追加・編集のすべてをここで行う）。
pub async fn documents(State(state): State<AppState>, Query(q): Query<DocumentsQuery>) -> Response {
    let kinds_tab = q.tab.as_deref() == Some("kinds");
    let (open, msg) = (q.open, q.msg);
    render_off(&state, "/", move |s| {
        let cur = current(s);
        let rows = if kinds_tab {
            kind_rows(s, &cur, open.as_deref())
        } else {
            Vec::new()
        };
        DocumentsPage {
            layout: layout(
                s,
                crate::t!("ui.nav.documents"),
                "documents",
                msg.as_deref(),
                cur.broken,
            ),
            revision: cur.revision.to_string(),
            documents: document_choices(&cur.config, &cur.config.defaults.documents),
            languages: document_language_choices(cur.config.defaults.language.as_deref()),
            ph_no_limit: crate::t!("ui.kind.ph.no_limit").to_string(),
            instructions: cur.config.defaults.instructions.clone(),
            instructions_max: kinds::INSTRUCTIONS_MAX_CHARS,
            guidance_max: kinds::GUIDANCE_MAX_CHARS,
            exclude: cur.config.defaults.exclude.join("\n"),
            kinds: rows,
            template_max: kinds::TEMPLATE_MAX_BYTES,
            kinds_tab,
            common_url: DOCUMENTS_COMMON_TAB,
            kinds_url: DOCUMENTS_KINDS_TAB,
        }
    })
    .await
}

/// 「すべての文書に共通の設定」（`[defaults]`）の値。ほかの設定は含まない。
#[derive(Clone)]
struct DocumentDefaults {
    documents: Vec<Document>,
    language: Option<String>,
    instructions: String,
    exclude: Vec<String>,
}

/// `[defaults]` の項目だけを書き換える（監視の範囲・種類には触れない）。
fn apply_document_defaults(c: &mut Config, v: DocumentDefaults) -> Result<(), String> {
    c.defaults.documents = v.documents;
    c.defaults.language = v.language;
    c.defaults.instructions = v.instructions;
    c.defaults.exclude = v.exclude;
    Ok(())
}

/// 文書の共通設定の保存（版の照合・変更履歴・危険確認は他の設定と同じ `apply_change` を通る）。
pub async fn documents_save(
    State(state): State<AppState>,
    Extension(form): Extension<FormData>,
) -> Response {
    let back = DOCUMENTS_COMMON_TAB;
    let documents = match parse_documents(form.all("documents")) {
        Ok(d) if d.is_empty() => {
            return error_page(
                &state,
                StatusCode::BAD_REQUEST,
                crate::t!("ui.error.default_documents"),
                back,
            );
        }
        Ok(d) => d,
        Err(e) => return error_page(&state, StatusCode::BAD_REQUEST, e, back),
    };
    let values = DocumentDefaults {
        documents,
        language: form.text("language"),
        instructions: normalized(&form, "instructions").unwrap_or_default(),
        exclude: lines_of(form.get("exclude")),
    };
    let preview = values.clone();
    apply_change(
        &state,
        "/settings/documents",
        &form,
        back,
        Vec::new(),
        move |c| apply_document_defaults(c, preview),
        move |s, rev| {
            let done = ops::edit(&s.store, Some(rev), |c| apply_document_defaults(c, values))?;
            Ok(format!(
                "{DOCUMENTS_COMMON_TAB}&msg={}",
                if done.saved { "saved" } else { "unchanged" }
            ))
        },
    )
    .await
}

/// 種類の設定の既定値（実効値を決める `kinds` の解決と同じ値）。画面に別の複写を持たない。
struct KindDefaults {
    create_if_missing: bool,
    /// 分割を許すか（README・CHANGELOG は false、それ以外は true）。
    allow_split: bool,
    when: When,
    changelog: kinds::ResolvedChangelog,
}

fn kind_defaults(id: &str) -> KindDefaults {
    let document =
        Document::try_from(id.to_string()).unwrap_or_else(|_| Document::Custom(id.to_string()));
    // 設定が空の種類を解決する（組み込みは組み込みの既定、カスタムは「対象が無ければ作らない」）。
    let mut empty = Config::default();
    empty.kinds.insert(id.to_string(), KindSettings::default());
    let resolved = kinds::resolve_kind(&empty, &document);
    KindDefaults {
        create_if_missing: resolved.as_ref().is_some_and(|k| k.create_if_missing),
        allow_split: resolved.as_ref().is_some_and(|k| k.allow_split),
        when: kinds::ResolvedTiming::default().when,
        changelog: kinds::ResolvedChangelog::default(),
    }
}

/// 選択肢の一覧。設定の値が無いときは既定の値を選択済みにする（「既定（…）」という選択肢は出さない）。
fn value_choices(selected: &str, options: &[(&str, &str)]) -> Vec<Choice> {
    options
        .iter()
        .map(|(v, l)| Choice::new(*v, *l, selected == *v))
        .collect()
}

fn when_name(when: When) -> &'static str {
    match when {
        When::Push => "push",
        When::Release => "release",
        When::Manual => "manual",
    }
}

fn format_name(format: ChangelogFormat) -> &'static str {
    match format {
        ChangelogFormat::Existing => "existing",
        ChangelogFormat::KeepAChangelog => "keep-a-changelog",
    }
}

fn on_release_name(on_release: OnRelease) -> &'static str {
    match on_release {
        OnRelease::Promote => "promote",
        OnRelease::Ignore => "ignore",
    }
}

fn backfill_name(backfill: Backfill) -> &'static str {
    match backfill {
        Backfill::Tags => "tags",
        Backfill::Off => "none",
    }
}

/// フォームの選択値が既定と同じなら未設定（None）に戻す。違う値だけを設定として残す。
fn unless_default<T: PartialEq>(value: Option<T>, default: T) -> Option<T> {
    value.filter(|v| *v != default)
}

fn num_text<T: ToString>(v: Option<T>) -> String {
    v.map(|x| x.to_string()).unwrap_or_default()
}

/// 早めの分割の割合の選択肢。先頭の「既定」は値が空でキーを消し、「提案しない」は 0。
/// 既定と同じ値は「既定」と重複するので並べない（手書きの既定値は「既定」の選択として表示する）。
fn split_hint_choices(current: Option<u32>) -> Vec<Choice> {
    let default = kinds::DEFAULT_SPLIT_HINT_PERCENT;
    let mut out = vec![Choice::new(
        "",
        crate::t!("ui.kind.split_hint_default", percent = default),
        current.is_none() || current == Some(default),
    )];
    for p in kinds::SPLIT_HINT_PERCENTS
        .iter()
        .filter(|p| **p > 0 && **p != default)
    {
        out.push(Choice::new(
            p.to_string(),
            format!("{p}%"),
            current == Some(*p),
        ));
    }
    out.push(Choice::new(
        "0",
        crate::t!("ui.kind.split_hint_off"),
        current == Some(0),
    ));
    out
}

/// 設定ファイル上の値からフォームを作る（空欄は「既定に従う」）。
fn kind_form(id: &str, s: &KindSettings) -> KindForm {
    let timing = s.timing.clone().unwrap_or_default();
    let cl = s.changelog.clone().unwrap_or_default();
    let defaults = kind_defaults(id);
    let cl_defaults = &defaults.changelog;
    KindForm {
        is_changelog: id == "changelog",
        guidance: s.guidance.clone().unwrap_or_default(),
        paths: s.paths.join("\n"),
        create_if_missing: value_choices(
            if s.create_if_missing.unwrap_or(defaults.create_if_missing) {
                "true"
            } else {
                "false"
            },
            &[
                ("true", crate::t!("ui.kind.create_yes")),
                ("false", crate::t!("ui.kind.create_no")),
            ],
        ),
        template_file: s
            .template
            .as_deref()
            .and_then(|t| t.strip_prefix("templates/"))
            .unwrap_or("")
            .to_string(),
        instructions: s.instructions.clone().unwrap_or_default(),
        required_headings: s.required_headings.join("\n"),
        split_dir: s.split_dir.clone().unwrap_or_default(),
        language: document_language_choices(s.language.as_deref()),
        max_chars: num_text(s.max_chars),
        max_bytes: num_text(s.max_bytes),
        allow_split: s.allow_split.unwrap_or(defaults.allow_split),
        split_hint_percent: split_hint_choices(s.split_hint_percent),
        timing_when: value_choices(
            when_name(timing.when.unwrap_or(defaults.when)),
            &[
                ("push", when_label(When::Push)),
                ("release", when_label(When::Release)),
                ("manual", when_label(When::Manual)),
            ],
        ),
        timing_paths: timing.paths.join("\n"),
        timing_min_interval: num_text(timing.min_interval_hours),
        cl_format: value_choices(
            format_name(cl.format.unwrap_or(cl_defaults.format)),
            &[
                ("existing", crate::t!("ui.kind.format_existing")),
                ("keep-a-changelog", "keep-a-changelog"),
            ],
        ),
        cl_release_tag: cl.release_tag.clone().unwrap_or_default(),
        cl_on_release: value_choices(
            on_release_name(cl.on_release.unwrap_or(cl_defaults.on_release)),
            &[
                ("promote", crate::t!("ui.kind.on_release_promote")),
                ("ignore", crate::t!("ui.kind.on_release_ignore")),
            ],
        ),
        cl_backfill: value_choices(
            backfill_name(cl.backfill.unwrap_or(cl_defaults.backfill)),
            &[
                ("tags", crate::t!("ui.kind.backfill_tags")),
                ("none", crate::t!("ui.kind.backfill_none")),
            ],
        ),
        cl_backfill_max_releases: num_text(cl.backfill_max_releases),
        cl_backfill_max_commits: num_text(cl.backfill_max_commits),
        cl_skip_sites: value_choices(
            if cl.skip_sites.unwrap_or(true) {
                "true"
            } else {
                "false"
            },
            &[
                ("true", crate::t!("ui.kind.skip_sites_on")),
                ("false", crate::t!("ui.kind.skip_sites_off")),
            ],
        ),
        ph_none: crate::t!("ui.kind.ph.none").to_string(),
        ph_split_dir: crate::t!("ui.kind.ph.split_dir", value = kinds::default_split_dir(id)),
        ph_min_interval: crate::t!(
            "ui.kind.ph.value",
            value = kinds::ResolvedTiming::default().min_interval_hours
        ),
        ph_template_file: crate::t!("ui.kind.ph.template_example").to_string(),
        ph_release_tag: crate::t!("ui.kind.ph.value", value = cl_defaults.release_tag),
        ph_backfill_releases: crate::t!(
            "ui.kind.ph.value",
            value = cl_defaults.backfill_max_releases
        ),
        ph_backfill_commits: crate::t!(
            "ui.kind.ph.value",
            value = cl_defaults.backfill_max_commits
        ),
    }
}

fn parse_num<T: std::str::FromStr>(
    form: &FormData,
    key: &str,
    label: &str,
) -> Result<Option<T>, String> {
    match form.text(key) {
        None => Ok(None),
        Some(v) => v
            .parse::<T>()
            .map(Some)
            .map_err(|_| crate::t!("ui.kind.number_invalid", label = label, value = v)),
    }
}

/// 上限の欄を読む。空欄は上限なし（`None`）。数でない値も 0 も、同じ「1 以上の整数」の文言で断る。
fn parse_limit(form: &FormData, key: &str, label: &str) -> Result<Option<u64>, String> {
    match form.text(key) {
        None => Ok(None),
        Some(v) => match v.parse::<u64>() {
            Ok(n) if n > 0 => Ok(Some(n)),
            _ => Err(crate::t!("ui.kind.limit_invalid", label = label, value = v)),
        },
    }
}

fn normalized(form: &FormData, key: &str) -> Option<String> {
    form.get(key)
        .map(kinds::normalize_text)
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// 選択欄を読む。欄が無ければ None、選択肢にない値は断る（黙って既定へ戻さない）。
fn parse_choice<T: Copy>(
    form: &FormData,
    key: &str,
    label: &str,
    options: &[(&str, T)],
) -> Result<Option<T>, String> {
    match form.get(key) {
        None => Ok(None),
        Some(v) => options
            .iter()
            .find(|(name, _)| *name == v)
            .map(|(_, value)| Some(*value))
            .ok_or_else(|| crate::t!("ui.kind.choice_invalid", label = label, value = v)),
    }
}

/// 一覧の 1 行のどの欄の組を、送られた値から読むか。読まない組は、保存で既存の値を保つ
/// （`inherit_kind_fields`）。読む・保つの判定は、読み取りと引き継ぎで同じ値を使う。
#[derive(Clone, Copy, Debug)]
struct KindGroups {
    /// 指示・見出し・テンプレート・分割先・タイミングの詳細・CHANGELOG の欄・カスタムの定義。
    /// 行ごとの目印（`detail_field`）があるときだけ読む。
    detail: bool,
    limits: bool,
    allow_split: bool,
    split_hint: bool,
    /// タイミングの when（一覧は欄が無ければ読まない）。
    when: bool,
    /// 言語の選択欄（欄が無ければ読まない）。
    language: bool,
}

impl KindGroups {
    /// `prefix` は欄名の接頭辞（一覧の行は `k.<id>.`）。
    fn of(form: &FormData, id: &str, prefix: &str) -> Self {
        let has = |field: &str| form.get(&format!("{prefix}{field}")).is_some();
        let changelog = id == "changelog";
        Self {
            detail: has("detail_field"),
            limits: !changelog && has("limits_field"),
            allow_split: !changelog && has("allow_split_field"),
            split_hint: !changelog && has("split_hint_field"),
            when: has("timing_when"),
            language: has("language"),
        }
    }
}

/// フォームから種類の設定を作る（形式の誤りだけを見る。値の規則は Config::validate）。
/// `prefix` は欄名の接頭辞（一覧の行は `k.<id>.`）。読まなかった組は既定のまま返すので、
/// 保存する側が `inherit_kind_fields` で既存の値を戻す。
fn parse_kind_form(form: &FormData, id: &str, prefix: &str) -> Result<KindSettings, String> {
    let builtin = kinds::is_builtin_id(id);
    let changelog = id == "changelog";
    let key = |field: &str| format!("{prefix}{field}");
    let groups = KindGroups::of(form, id, prefix);
    // 選択欄は実際に効く値を出すので、既定と同じ値は未設定に戻す（既定を設定ファイルへ書き写さない）。
    let defaults = kind_defaults(id);
    let mut s = KindSettings::default();
    if groups.detail {
        if !builtin {
            s.guidance = normalized(form, &key("guidance"));
            s.paths = lines_of(form.get(&key("paths")));
        }
        s.create_if_missing = unless_default(
            parse_choice(
                form,
                &key("create_if_missing"),
                crate::t!("ui.kind.when_missing"),
                &[("true", true), ("false", false)],
            )?,
            defaults.create_if_missing,
        );
        // テンプレートは使うファイル名だけを設定する（空欄は未設定。CHANGELOG は組み込み、それ以外は使わない）。
        s.template = form
            .text(&key("template_file"))
            .map(|name| format!("{}/{name}", kinds::TEMPLATES_DIR));
        s.instructions = normalized(form, &key("instructions"));
        s.required_headings = lines_of(form.get(&key("required_headings")));
        s.split_dir = if changelog {
            None
        } else {
            form.text(&key("split_dir"))
        };
    }
    if groups.language {
        s.language = form.text(&key("language"));
    }
    // 上限・分割の可否・早めの分割の割合は、欄の目印（hidden）があるときだけ読む（空欄の上限はキー削除）。
    if groups.limits {
        s.max_chars = parse_limit(form, &key("max_chars"), crate::t!("ui.kind.max_chars"))?;
        s.max_bytes = parse_limit(form, &key("max_bytes"), crate::t!("ui.kind.max_bytes"))?;
    }
    if groups.allow_split {
        s.allow_split = unless_default(
            Some(form.get(&key("allow_split")).is_some()),
            defaults.allow_split,
        );
    }
    if groups.split_hint {
        s.split_hint_percent = parse_num(
            form,
            &key("split_hint_percent"),
            crate::t!("ui.kind.split_hint"),
        )?;
    }
    let timing = Timing {
        when: if groups.when {
            unless_default(
                parse_choice(
                    form,
                    &key("timing_when"),
                    crate::t!("ui.kind.summary_timing"),
                    &[
                        ("push", When::Push),
                        ("release", When::Release),
                        ("manual", When::Manual),
                    ],
                )?,
                defaults.when,
            )
        } else {
            None
        },
        paths: if groups.detail {
            lines_of(form.get(&key("timing_paths")))
        } else {
            Vec::new()
        },
        min_interval_hours: if groups.detail {
            parse_num(
                form,
                &key("timing_min_interval"),
                crate::t!("ui.kind.min_interval"),
            )?
        } else {
            None
        },
    };
    s.timing = (timing != Timing::default()).then_some(timing);
    if changelog && groups.detail {
        let cl_defaults = &defaults.changelog;
        let cl = ChangelogSettings {
            format: unless_default(
                parse_choice(
                    form,
                    &key("cl_format"),
                    crate::t!("ui.kind.cl_format"),
                    &[
                        ("existing", ChangelogFormat::Existing),
                        ("keep-a-changelog", ChangelogFormat::KeepAChangelog),
                    ],
                )?,
                cl_defaults.format,
            ),
            release_tag: form.text(&key("cl_release_tag")),
            on_release: unless_default(
                parse_choice(
                    form,
                    &key("cl_on_release"),
                    crate::t!("ui.kind.cl_on_release"),
                    &[
                        ("promote", OnRelease::Promote),
                        ("ignore", OnRelease::Ignore),
                    ],
                )?,
                cl_defaults.on_release,
            ),
            backfill: unless_default(
                parse_choice(
                    form,
                    &key("cl_backfill"),
                    crate::t!("ui.kind.cl_backfill"),
                    &[("tags", Backfill::Tags), ("none", Backfill::Off)],
                )?,
                cl_defaults.backfill,
            ),
            backfill_max_releases: parse_num(
                form,
                &key("cl_backfill_max_releases"),
                crate::t!("ui.kind.backfill_releases"),
            )?,
            backfill_max_commits: parse_num(
                form,
                &key("cl_backfill_max_commits"),
                crate::t!("ui.kind.backfill_commits"),
            )?,
            skip_sites: unless_default(
                parse_choice(
                    form,
                    &key("cl_skip_sites"),
                    crate::t!("ui.kind.cl_skip_sites"),
                    &[("true", true), ("false", false)],
                )?,
                true,
            ),
            // 一覧に欄が無い（指定はリポジトリの詳細で行う）ので、`inherit_kind_fields` が戻す。
            sites: Vec::new(),
        };
        s.changelog = (cl != ChangelogSettings::default()).then_some(cl);
    }
    Ok(s)
}

/// 画面から読まなかった値を、既存の設定（`old`）から引き継ぐ。
/// `KindSettings` の全欄を分解して並べるので、欄を足すと、ここで扱いを決めるまでコンパイルが通らない。
/// 一覧に欄がある値は `groups` の目印が無いときだけ、欄が無い値（`templates/` 以外の
/// テンプレート指定）は常に引き継ぐ。
fn inherit_kind_fields(s: &mut KindSettings, old: &KindSettings, groups: KindGroups) {
    let KindSettings {
        paths,
        guidance,
        create_if_missing,
        template,
        max_chars,
        max_bytes,
        instructions,
        language,
        required_headings,
        split_dir,
        allow_split,
        split_hint_percent,
        timing,
        changelog,
    } = old;
    if groups.detail {
        // ファイルではないテンプレートの指定（builtin・none など）は欄に出せないので保つ。
        if s.template.is_none() {
            let prefix = format!("{}/", kinds::TEMPLATES_DIR);
            s.template = template.clone().filter(|t| !t.starts_with(&prefix));
        }
        if let Some(old) = changelog
            && !old.sites.is_empty()
        {
            s.changelog.get_or_insert_default().sites = old.sites.clone();
        }
    } else {
        s.paths = paths.clone();
        s.guidance = guidance.clone();
        s.create_if_missing = *create_if_missing;
        s.template = template.clone();
        s.instructions = instructions.clone();
        s.required_headings = required_headings.clone();
        s.split_dir = split_dir.clone();
        s.changelog = changelog.clone();
    }
    if !groups.language {
        s.language = language.clone();
    }
    if !groups.limits {
        s.max_chars = *max_chars;
        s.max_bytes = *max_bytes;
    }
    if !groups.allow_split {
        s.allow_split = *allow_split;
    }
    if !groups.split_hint {
        s.split_hint_percent = *split_hint_percent;
    }
    let old_timing = timing.clone().unwrap_or_default();
    let mut t = s.timing.clone().unwrap_or_default();
    if !groups.when {
        t.when = old_timing.when;
    }
    if !groups.detail {
        t.paths = old_timing.paths;
        t.min_interval_hours = old_timing.min_interval_hours;
    }
    s.timing = (t != Timing::default()).then_some(t);
}

/// 設定フォルダー（config.toml のある場所）。テンプレートはこの下の `templates/` だけ。
fn settings_dir(store: &Store) -> std::path::PathBuf {
    store
        .config_file
        .parent()
        .map(FsPath::to_path_buf)
        .unwrap_or_default()
}

/// 画面で編集できるテンプレート名（`templates/` 直下の 1 段の名前だけ）。
fn template_name_ok(name: &str) -> bool {
    !name.contains('/')
        && kinds::validate_template_spec("template", &format!("{}/{name}", kinds::TEMPLATES_DIR))
            .is_ok()
}

/// テンプレート編集欄（指定が templates/ の 1 段のファイルのときだけ）。読むだけで作らない。
fn template_editor(store: &Store, spec: Option<&str>) -> Option<TemplateEditor> {
    let name = spec?.strip_prefix("templates/")?;
    if !template_name_ok(name) {
        return None;
    }
    let path = settings_dir(store).join(kinds::TEMPLATES_DIR).join(name);
    let (exists, content, problem) = match std::fs::symlink_metadata(&path) {
        Ok(meta) if crate::maintenance::linked(&meta) || !meta.is_file() => (
            true,
            String::new(),
            crate::t!("ui.template.not_regular").to_string(),
        ),
        Ok(meta) if meta.len() > kinds::TEMPLATE_MAX_BYTES * 4 => (
            true,
            String::new(),
            crate::t!("ui.template.too_large").to_string(),
        ),
        Ok(_) => match std::fs::read(&path).map(String::from_utf8) {
            Ok(Ok(text)) => (true, text, String::new()),
            _ => (
                true,
                String::new(),
                crate::t!("ui.template.not_utf8").to_string(),
            ),
        },
        Err(_) => (false, String::new(), String::new()),
    };
    Some(TemplateEditor {
        name: name.to_string(),
        path: path.display().to_string(),
        exists,
        content,
        problem,
    })
}

fn resolved_summary(config: &Config, id: &str) -> Vec<Field> {
    let Some(k) = Document::try_from(id.to_string())
        .ok()
        .and_then(|d| kinds::resolve_kind(config, &d))
    else {
        return Vec::new();
    };
    let f = |name: &str, value: String| Field {
        name: name.to_string(),
        value,
    };
    let mut out = vec![f(
        crate::t!("ui.kind.summary_create"),
        if k.create_if_missing {
            crate::t!("ui.kind.summary_yes")
        } else {
            crate::t!("ui.kind.summary_no")
        }
        .into(),
    )];
    if k.document != Document::Changelog {
        out.push(f(
            crate::t!("ui.kind.summary_split"),
            if k.allow_split {
                crate::t!("ui.kind.summary_yes")
            } else {
                crate::t!("ui.kind.summary_no")
            }
            .into(),
        ));
    }
    out.extend([
        f(
            crate::t!("ui.kind.summary_template"),
            template_text(&k.template),
        ),
        f(crate::t!("ui.kind.summary_limits"), limits_text(&k)),
        f(
            crate::t!("ui.kind.summary_language"),
            k.language
                .clone()
                .unwrap_or_else(|| crate::t!("ui.kind.language_existing").into()),
        ),
        f(
            crate::t!("ui.kind.summary_timing"),
            when_label(k.timing.when).into(),
        ),
        f(
            crate::t!("ui.kind.min_interval"),
            crate::t!("ui.kind.hours", hours = k.timing.min_interval_hours),
        ),
    ]);
    if !k.paths.is_empty() {
        out.push(f(crate::t!("ui.kind.summary_paths"), k.paths.join(", ")));
    }
    if let Some(cl) = &k.changelog {
        out.push(f(
            crate::t!("ui.kind.summary_release_tag"),
            cl.release_tag.clone(),
        ));
    }
    out
}

/// 旧「種類ごとの画面」の GET の移動先。種類の表のその行を開いた状態で描く。
fn kind_moved_to(id: &str) -> Response {
    Redirect::to(&format!("{DOCUMENTS_KINDS_TAB}&open={id}")).into_response()
}

/// 旧 `GET /settings/documents/{id}`。形式が正しい id は、種類の表（その行を開いた状態）へ転送する。
pub async fn kind_moved(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    if !config::is_valid_kind_id(&id) {
        return error_page(
            &state,
            StatusCode::NOT_FOUND,
            crate::t!("ui.error.kind_missing"),
            DOCUMENTS_KINDS_TAB,
        );
    }
    kind_moved_to(&id)
}

/// 旧 `GET /settings/documents/new`。追加の行を開いた状態の種類の表へ転送する。
pub async fn kind_new_moved() -> Response {
    kind_moved_to(NEW_KIND_ROW)
}

/// 旧「種類ごとの画面」からの POST は、編集を黙って捨てないよう断る（保存は種類の表だけ）。
fn kind_stale_post(state: &AppState, id: &str) -> Response {
    error_page(
        state,
        StatusCode::BAD_REQUEST,
        crate::t!("ui.kinds.stale_page", kind = id),
        DOCUMENTS_KINDS_TAB,
    )
}

/// 旧 `POST /settings/documents/{id}`。
pub async fn kind_stale(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    kind_stale_post(&state, &id)
}

/// 旧 `POST /settings/documents/new`。
pub async fn kind_new_stale(State(state): State<AppState>) -> Response {
    kind_stale_post(&state, NEW_KIND_ROW)
}

/// 一覧の 1 行から読んだ値（`parse_kind_form`、接頭辞 `k.<id>.`）。
#[derive(Clone)]
struct KindRowEdit {
    id: String,
    groups: KindGroups,
    settings: KindSettings,
}

/// 一覧の末尾の「新しい種類」の行から読んだ、追加するカスタム種類。
#[derive(Clone)]
struct KindAdd {
    id: String,
    settings: KindSettings,
}

/// 一覧の保存で読んだ値（既存の行の変更と、追加する 1 件）。
#[derive(Clone)]
struct KindRowsEdit {
    rows: Vec<KindRowEdit>,
    added: Option<KindAdd>,
}

/// 更新前の画面（`timing_when` が無い・旧欄名がある）の送信か。編集を黙って捨てないよう断るために使う。
fn row_is_stale(form: &FormData, prefix: &str) -> bool {
    form.get(&format!("{prefix}timing_when")).is_none()
        || ["when", "split_hint"]
            .iter()
            .any(|old| form.get(&format!("{prefix}{old}")).is_some())
}

/// 追加の行（`k.new.*`）を読む。追加するかどうかは id の欄だけで決め、空ならほかの欄は見ない。
/// 不正なら、新しい行の問題だと分かる文言で断る。
fn parse_new_kind_row(form: &FormData, config: &Config) -> Result<Option<KindAdd>, String> {
    let prefix = format!("k.{NEW_KIND_ROW}.");
    if form.get(&format!("{prefix}row")).is_none() {
        return Ok(None);
    }
    let label = crate::t!("ui.kinds.new_kind");
    let row_error =
        |message: String| crate::t!("ui.kinds.row_error", kind = label, message = message);
    let Some(id) = form.text(&format!("{prefix}id")) else {
        // id が空でも、自由入力の欄に入力があれば黙って捨てず断る（初期値のまま送られる欄は見ない）。
        let typed = [
            "guidance",
            "paths",
            "instructions",
            "required_headings",
            "template_file",
            "split_dir",
            "timing_paths",
        ]
        .iter()
        .any(|field| {
            form.get(&format!("{prefix}{field}"))
                .is_some_and(|v| !v.trim().is_empty())
        });
        return if typed {
            Err(row_error(crate::t!("ui.error.id_required").to_string()))
        } else {
            Ok(None)
        };
    };
    if row_is_stale(form, &prefix) {
        return Err(crate::t!("ui.kinds.stale_page", kind = label));
    }
    if !config::is_valid_kind_id(&id) || kinds::is_builtin_id(&id) {
        return Err(row_error(crate::t!("ui.error.id_invalid", id = id)));
    }
    if config.kinds.contains_key(&id) {
        return Err(row_error(crate::t!("ui.error.id_exists", id = id)));
    }
    let settings = parse_kind_form(form, &id, &prefix).map_err(row_error)?;
    Ok(Some(KindAdd { id, settings }))
}

/// 一覧のフォームを読む。行の目印（`k.<id>.row`）が無い種類は読まない。1 行でも不正なら、その種類名つきの文言で断る。
fn parse_kind_rows(form: &FormData, config: &Config) -> Result<KindRowsEdit, String> {
    let mut rows = Vec::new();
    for d in all_documents(config) {
        let id = d.id().to_string();
        let prefix = format!("k.{id}.");
        if form.get(&format!("{prefix}row")).is_none() {
            continue;
        }
        let name = d.name().to_string();
        if row_is_stale(form, &prefix) {
            return Err(crate::t!("ui.kinds.stale_page", kind = name));
        }
        let settings = parse_kind_form(form, &id, &prefix)
            .map_err(|e| crate::t!("ui.kinds.row_error", kind = name, message = e))?;
        rows.push(KindRowEdit {
            groups: KindGroups::of(form, &id, &prefix),
            settings,
            id,
        });
    }
    Ok(KindRowsEdit {
        rows,
        added: parse_new_kind_row(form, config)?,
    })
}

/// 一覧の値を設定へ当てる。読まなかった値は既存の設定から引き継ぎ（`inherit_kind_fields`）、
/// 変わらない種類は書き換えない。組み込みで全項目が既定に戻ったら定義ごと消す。追加の行はその後で足す。
fn apply_kind_rows(c: &mut Config, edit: &KindRowsEdit) -> Result<(), String> {
    for row in &edit.rows {
        let builtin = kinds::is_builtin_id(&row.id);
        let old = c.kinds.get(&row.id).cloned();
        if !builtin && old.is_none() {
            return Err(crate::t!("ui.error.kind_undefined").into());
        }
        let mut s = row.settings.clone();
        inherit_kind_fields(&mut s, &old.clone().unwrap_or_default(), row.groups);
        let new = if builtin && s == KindSettings::default() {
            None
        } else {
            Some(s)
        };
        if new == old {
            continue;
        }
        match new {
            Some(s) => {
                c.kinds.insert(row.id.clone(), s);
            }
            None => {
                c.kinds.remove(&row.id);
            }
        }
    }
    if let Some(add) = &edit.added {
        if c.kinds.contains_key(&add.id) {
            return Err(crate::t!("ui.error.id_exists", id = add.id));
        }
        c.kinds.insert(add.id.clone(), add.settings.clone());
    }
    Ok(())
}

/// 追加の行を足した設定が検証に通らないとき、追加の行が原因なら（足す前は通っていたなら）、
/// 新しい行の問題だと分かる文言にする。
fn explain_new_row_error(c: &Config, edit: &KindRowsEdit) -> Result<(), String> {
    let Some(add) = &edit.added else {
        return Ok(());
    };
    let mut without = c.clone();
    without.kinds.remove(&add.id);
    if without.validate().is_err() {
        return Ok(());
    }
    c.validate().map_err(|message| {
        crate::t!(
            "ui.kinds.row_error",
            kind = crate::t!("ui.kinds.new_kind"),
            message = message
        )
    })
}

/// 種類の一覧からの保存（全行をまとめて 1 回。版の照合・危険確認・書き込みは `apply_change` と `ops::edit`）。
/// 一覧の末尾の「新しい種類」の行に id があれば、同じ 1 回の書き込みでカスタム種類も追加する。
pub async fn kinds_save(
    State(state): State<AppState>,
    Extension(form): Extension<FormData>,
) -> Response {
    let back = DOCUMENTS_KINDS_TAB;
    let parsed = form.clone();
    let rows = match off_thread(&state, back, move |s| {
        parse_kind_rows(&parsed, &current(s).config)
    })
    .await
    {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => return error_page(&state, StatusCode::BAD_REQUEST, e, back),
        Err(response) => return *response,
    };
    let created = rows.added.as_ref().map(|a| a.id.clone());
    let preview = rows.clone();
    apply_change(
        &state,
        "/settings/document-kinds",
        &form,
        back,
        Vec::new(),
        move |c| {
            apply_kind_rows(c, &preview)?;
            explain_new_row_error(c, &preview)
        },
        move |s, rev| {
            let done = ops::edit(&s.store, Some(rev), |c| apply_kind_rows(c, &rows))?;
            Ok(match created {
                Some(id) => format!("{DOCUMENTS_KINDS_TAB}&msg=created&open={id}"),
                None => format!(
                    "{DOCUMENTS_KINDS_TAB}&msg={}",
                    if done.saved { "saved" } else { "unchanged" }
                ),
            })
        },
    )
    .await
}

/// カスタム種類の削除（削除後の設定が検証を通らなければ断る）。
/// 種類の表の詳細設定の中のボタンから、表とは別のフォームで送る（表の未保存の変更は送らない）。
pub async fn kind_delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(form): Extension<FormData>,
) -> Response {
    let back = DOCUMENTS_KINDS_TAB;
    if !config::is_valid_kind_id(&id) || kinds::is_builtin_id(&id) {
        return error_page(
            &state,
            StatusCode::BAD_REQUEST,
            crate::t!("ui.error.builtin_delete"),
            back,
        );
    }
    let pid = id.clone();
    apply_change(
        &state,
        &format!("/settings/documents/{id}/delete"),
        &form,
        back,
        Vec::new(),
        move |c| {
            c.kinds
                .remove(&pid)
                .map(|_| ())
                .ok_or_else(|| crate::t!("ui.error.kind_undefined").to_string())
        },
        move |s, rev| {
            ops::set_kind(&s.store, &id, None, Some(rev))?;
            Ok(format!("{DOCUMENTS_KINDS_TAB}&msg=deleted"))
        },
    )
    .await
}

/// テンプレートの内容の検査（保守の実行時と同じ規則: 16 KiB・UTF-8・改行とタブ以外の制御文字なし・`<<<` なし）。
fn check_template(content: &str) -> Result<(), String> {
    if content.len() as u64 > kinds::TEMPLATE_MAX_BYTES {
        return Err(crate::t!(
            "ui.template.max_bytes",
            max = kinds::TEMPLATE_MAX_BYTES,
            size = content.len()
        ));
    }
    if content
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err(crate::t!("ui.template.control").into());
    }
    if content.contains("<<<") {
        return Err(crate::t!("ui.template.delimiter").into());
    }
    Ok(())
}

/// テンプレートを設定フォルダーの `templates/` へアトミックに書く。リンク・通常でないファイルは拒否。
fn write_template(dir: &FsPath, name: &str, content: &str) -> Result<(), String> {
    let link_or_odd = |p: &FsPath, want_dir: bool| match std::fs::symlink_metadata(p) {
        Ok(m) => {
            crate::maintenance::linked(&m) || (if want_dir { !m.is_dir() } else { !m.is_file() })
        }
        Err(_) => false,
    };
    if link_or_odd(dir, true) {
        return Err(crate::t!("ui.template.dir_odd").into());
    }
    std::fs::create_dir_all(dir).map_err(|e| crate::t!("ui.template.dir_create", error = e))?;
    let target = dir.join(name);
    if link_or_odd(&target, false) {
        return Err(crate::t!("ui.template.target_odd").into());
    }
    crate::config::write_atomic(&target, content.as_bytes())
        .map_err(|e| crate::t!("ui.template.save_failed", error = e))
}

pub async fn template_save(
    State(state): State<AppState>,
    Extension(form): Extension<FormData>,
) -> Response {
    let kind = form.text("kind").unwrap_or_default();
    if !config::is_valid_kind_id(&kind) {
        return error_page(
            &state,
            StatusCode::BAD_REQUEST,
            crate::t!("ui.error.kind_invalid"),
            DOCUMENTS_KINDS_TAB,
        );
    }
    let back = DOCUMENTS_KINDS_TAB;
    let name = form.text("name").unwrap_or_default();
    if !template_name_ok(&name) {
        return error_page(
            &state,
            StatusCode::BAD_REQUEST,
            crate::t!("ui.error.template_name"),
            back,
        );
    }
    let content = kinds::normalize_text(form.get("content").unwrap_or(""));
    if let Err(e) = check_template(&content) {
        return error_page(&state, StatusCode::BAD_REQUEST, e, back);
    }
    let dir = settings_dir(&state.store).join(kinds::TEMPLATES_DIR);
    match off_thread(&state, back, move |_| write_template(&dir, &name, &content)).await {
        Ok(Ok(())) => Redirect::to(&format!("{back}&msg=template&open={kind}")).into_response(),
        Ok(Err(e)) => error_page(&state, StatusCode::BAD_REQUEST, e, back),
        Err(response) => *response,
    }
}

pub async fn worker(State(state): State<AppState>, Query(q): Query<Msg>) -> Response {
    let msg = q.msg;
    render_off(&state, "/", move |s| {
        let cur = current(s);
        let w = &cur.config.worker;
        // claude_path は存在確認だけ（実行はしない）。
        let claude_set = !w.claude_path.trim().is_empty();
        let claude_found = claude_set && FsPath::new(w.claude_path.trim()).is_file();
        let claude_state = if !claude_set {
            crate::t!("ui.worker.claude_empty").to_string()
        } else if claude_found {
            crate::t!("ui.worker.claude_found").to_string()
        } else {
            crate::t!("ui.worker.claude_missing").to_string()
        };
        WorkerPage {
            revision: cur.revision.to_string(),
            models: models::options(&w.model)
                .into_iter()
                .map(|o| {
                    let label = match &o.kind {
                        models::OptionKind::Alias => crate::t!("ui.worker.opt_alias", id = o.id),
                        models::OptionKind::Full => o.id.clone(),
                        models::OptionKind::Fetched(name) if !name.is_empty() => {
                            format!("{} ({name})", o.id)
                        }
                        models::OptionKind::Fetched(_) => o.id.clone(),
                        models::OptionKind::Unlisted => {
                            crate::t!("ui.worker.opt_unlisted", value = o.id)
                        }
                    };
                    Choice::new(o.id.clone(), label, o.id == w.model.trim())
                })
                .collect(),
            efforts: effort_choices(&w.effort),
            can_refresh: models::has_api_key(),
            models_note: models_note(),
            timeout_secs: w.timeout_secs.to_string(),
            timeout_min: *TIMEOUT_RANGE.start(),
            timeout_max: *TIMEOUT_RANGE.end(),
            permission: vec![
                Choice::new(
                    "restricted",
                    crate::t!("ui.worker.restricted"),
                    w.permission == Permission::Restricted,
                ),
                Choice::new(
                    "bypass",
                    crate::t!("ui.worker.bypass"),
                    w.permission == Permission::Bypass,
                ),
            ],
            claude_path: w.claude_path.clone(),
            claude_problem: claude_set && !claude_found,
            claude_state,
            layout: layout(
                s,
                crate::t!("ui.title.worker"),
                "worker",
                msg.as_deref(),
                cur.broken,
            ),
        }
    })
    .await
}

/// effort の選択肢（固定表 + 保存済みで表に無い値は「一覧にない値」として残す）。
fn effort_choices(current: &str) -> Vec<Choice> {
    let mut out: Vec<Choice> = config::EFFORT_LEVELS
        .iter()
        .map(|e| Choice::new(*e, *e, *e == current))
        .collect();
    if !current.is_empty() && !config::EFFORT_LEVELS.contains(&current) {
        out.push(Choice::new(
            current,
            crate::t!("ui.worker.opt_unlisted", value = current),
            true,
        ));
    }
    out
}

/// モデル一覧の出どころの説明（キーの有無と、取得済みかどうか。キーの値は出さない）。
fn models_note() -> String {
    let key = if models::has_api_key() {
        crate::t!("ui.worker.models_key_present")
    } else {
        crate::t!("ui.worker.models_key_absent")
    };
    let source = match models::cached_len() {
        Some(count) => crate::t!("ui.worker.models_cached", count = count),
        None => crate::t!("ui.worker.models_fixed").to_string(),
    };
    format!("{key} {source}")
}

/// モデル一覧の更新（明示の操作のときだけ通信する。結果は固定の文言で返す）。
pub async fn worker_models_refresh(State(state): State<AppState>) -> Response {
    let outcome = match off_thread(&state, "/settings/worker", |_| models::refresh()).await {
        Ok(r) => r,
        Err(response) => return *response,
    };
    let code = match outcome {
        Ok(_) => "models_updated",
        Err(models::RefreshError::NoKey) => "models_nokey",
        Err(models::RefreshError::Busy) => "models_busy",
        Err(_) => "models_failed",
    };
    Redirect::to(&format!("/settings/worker?msg={code}")).into_response()
}

pub async fn worker_save(
    State(state): State<AppState>,
    Extension(form): Extension<FormData>,
) -> Response {
    let back = "/settings/worker";
    // 保存済みの値（壊れた設定・未設定なら空）。一覧に無くても、今の値のままなら保存を拒否しない。
    let saved = match off_thread(&state, back, |s| current(s).config.worker).await {
        Ok(saved) => saved,
        Err(response) => return *response,
    };
    let parsed = (|| -> Result<config::Worker, String> {
        let model = form.text("model").unwrap_or_default();
        if !models::is_allowed(&model, &saved.model) {
            return Err(crate::t!("ui.worker.model_invalid").into());
        }
        let effort = form.text("effort").unwrap_or_default();
        if !config::EFFORT_LEVELS.contains(&effort.as_str()) && effort != saved.effort {
            return Err(crate::t!("ui.worker.effort_invalid").into());
        }
        Ok(config::Worker {
            model,
            effort,
            timeout_secs: form
                .text("timeout_secs")
                .unwrap_or_default()
                .parse()
                .map_err(|_| crate::t!("ui.worker.timeout_invalid").to_string())?,
            permission: match form.get("permission") {
                Some("restricted") => Permission::Restricted,
                Some("bypass") => Permission::Bypass,
                _ => return Err(crate::t!("ui.worker.permission_invalid").into()),
            },
            claude_path: form.text("claude_path").unwrap_or_default(),
        })
    })();
    let worker = match parsed {
        Ok(w) => w,
        Err(e) => return error_page(&state, StatusCode::BAD_REQUEST, e, back),
    };
    let preview = worker.clone();
    apply_change(
        &state,
        back,
        &form,
        back,
        Vec::new(),
        |c| {
            c.worker = preview;
            Ok(())
        },
        move |s, rev| {
            let done = ops::set_worker(&s.store, worker, Some(rev))?;
            Ok(format!(
                "/settings/worker?msg={}",
                if done.saved { "saved" } else { "unchanged" }
            ))
        },
    )
    .await
}

/// 文書を書く言語の選択肢（先頭は「既存の文書に従う」。言語名はその言語自身の表記で、訳さない）。
/// 設定ファイルに一覧外の値があるときも、その値を選択肢に残す。
fn document_language_choices(current: Option<&str>) -> Vec<Choice> {
    let mut out = vec![Choice::new(
        "",
        crate::t!("ui.documents.language_auto"),
        current.is_none(),
    )];
    let mut known = false;
    for l in crate::locale::Language::ALL {
        known |= current == Some(l.tag());
        out.push(Choice::new(
            l.tag(),
            l.native_name(),
            current == Some(l.tag()),
        ));
    }
    if let (Some(c), false) = (current, known) {
        out.push(Choice::new(c, c, true));
    }
    out
}

// ---------------------------------------------------------------------------
// 診断・変更履歴
// ---------------------------------------------------------------------------

pub async fn doctor(State(state): State<AppState>) -> Response {
    let (result, broken) = match off_thread(&state, "/", |s| {
        let result = doctor::run(false);
        (result, current(s).broken)
    })
    .await
    {
        Ok(read) => read,
        Err(response) => return *response,
    };
    let mut rows: Vec<DoctorRow> = result["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| {
            let status = i["status"].as_str().unwrap_or("").to_string();
            let status_label = match status.as_str() {
                "ok" => crate::t!("ui.doctor.status.ok").to_string(),
                "warn" => crate::t!("ui.doctor.status.warn").to_string(),
                "fail" => crate::t!("ui.doctor.status.fail").to_string(),
                "info" => crate::t!("ui.doctor.status.info").to_string(),
                other => views::redact(other),
            };
            DoctorRow {
                id: i["id"].as_str().unwrap_or("").to_string(),
                status,
                status_label,
                detail: views::redact(i["detail"].as_str().unwrap_or("")),
            }
        })
        .collect();
    // 失敗 → 警告 → 正常の順（同じ状態の中は診断が返した順のまま）。正常な項目は折りたたむ。
    rows.sort_by_key(|r| match r.status.as_str() {
        "fail" => 0,
        "warn" => 1,
        "ok" => 2,
        _ => 3,
    });
    let ok = result["ok"].as_bool().unwrap_or(false);
    let overall = doctor_overall(&rows, ok);
    let (problems, passed): (Vec<DoctorRow>, Vec<DoctorRow>) = rows
        .into_iter()
        .partition(|r| matches!(r.status.as_str(), "fail" | "warn"));
    html(DoctorPage {
        layout: layout(&state, crate::t!("ui.nav.doctor"), "doctor", None, broken),
        ok,
        overall,
        problems,
        passed,
    })
}

/// 診断全体の見出しの状態クラス。失敗が 1 つでもあれば status-fail、警告だけなら status-warn。
/// 項目に失敗・警告が無いのに ok でないときは、失敗として扱う。
fn doctor_overall(rows: &[DoctorRow], ok: bool) -> &'static str {
    if rows.iter().any(|r| r.status == "fail") {
        "status-fail"
    } else if rows.iter().any(|r| r.status == "warn") {
        "status-warn"
    } else if ok {
        "status-ok"
    } else {
        "status-fail"
    }
}

/// 保守履歴の表示用の行。リンクは、状態 DB にあり監視範囲内のリポジトリ（記録のキーと同じルート）にだけ付ける。
fn run_views(config: &Config, page: &crate::runlog::Page) -> Vec<RunView> {
    // 既知のリポジトリの解決は、行があるときだけ行う。
    let known = if page.rows.is_empty() {
        Vec::new()
    } else {
        known_in_range(config)
    };
    run_views_with(&known, page)
}

/// `run_views` の本体（既知のリポジトリを呼び出し側が渡す）。
fn run_views_with(known: &[(String, Scope)], page: &crate::runlog::Page) -> Vec<RunView> {
    let short = views::short_sha;
    page.rows
        .iter()
        .map(|row| {
            let run = &row.run;
            let href = find_known(known, &run.repo_root).map(|(root, _)| view_href(root));
            // 旧版が残した行（proposed）も表示する。未知の結果は失敗扱いにせず、元の文字列を中立色で示す。
            let (outcome, outcome_class): (String, &'static str) = match run.outcome.as_str() {
                "committed" => (crate::t!("ui.runs.outcome.committed").into(), "status-ok"),
                "proposed" => (crate::t!("ui.runs.outcome.proposed").into(), "status-ok"),
                "unchanged" => (crate::t!("ui.runs.outcome.unchanged").into(), ""),
                "rejected" => (crate::t!("ui.runs.outcome.rejected").into(), "status-warn"),
                "held" => (crate::t!("ui.runs.outcome.held").into(), "status-warn"),
                "unknown" => (crate::t!("ui.runs.outcome.unknown").into(), "status-fail"),
                "failed" => (crate::t!("ui.runs.outcome.failed").into(), "status-fail"),
                other => (views::redact(other), ""),
            };
            let range = match (run.base_commit.is_empty(), run.target_commit.is_empty()) {
                (_, true) => String::new(),
                (true, false) => short(&run.target_commit),
                (false, false) => {
                    format!("{}..{}", short(&run.base_commit), short(&run.target_commit))
                }
            };
            RunView {
                time: read::unix_text(if row.attempts > 1 {
                    run.finished_at
                } else {
                    run.started_at
                }),
                attempts: row.attempts,
                repo_label: run.repo_root.clone(),
                repo_name: views::folder_name(&run.repo_root),
                repo_href: href,
                origin: if run.origin == "run_now" {
                    crate::t!("ui.runs.origin.run_now").to_string()
                } else {
                    crate::t!("ui.runs.origin.hook").to_string()
                },
                kinds: run.detail.kinds.join(crate::t!("list.separator")),
                outcome,
                outcome_class,
                documents: run
                    .detail
                    .documents
                    .iter()
                    .map(|d| format!("{} +{} \u{2212}{}", d.path, d.added, d.removed))
                    .collect(),
                range,
                result_short: short(&run.result_commit),
                message: run
                    .message
                    .as_deref()
                    .map(views::redact)
                    .unwrap_or_default(),
            }
        })
        .collect()
}

const RUNS_PAGE_SIZE: usize = 50;

#[derive(Deserialize, Default)]
pub struct RunsQuery {
    repo: Option<String>,
    before: Option<String>,
    /// `1` で要対応（失敗・保留・却下・不明）だけ。空・未指定は全件。
    attention: Option<String>,
}

/// 保守履歴（worker を起動した保守と失敗した回の記録）。閲覧だけで状態フォルダー・DB・ロックを作らない。
pub async fn runs(State(state): State<AppState>, Query(q): Query<RunsQuery>) -> Response {
    let invalid = || {
        error_page(
            &state,
            StatusCode::BAD_REQUEST,
            crate::t!("ui.error.runs_invalid"),
            "/history",
        )
    };
    // 絞り込みは、状態 DB にあり監視範囲内のリポジトリのルート（添字ではない）。
    let repo_filter = q.repo.clone().filter(|v| !v.is_empty());
    let before = match q.before.as_deref().filter(|v| !v.is_empty()) {
        None => None,
        Some(v) => match v.parse::<i64>() {
            Ok(n) if n > 0 => Some(n),
            _ => return invalid(),
        },
    };
    let attention = match q.attention.as_deref().filter(|v| !v.is_empty()) {
        None => false,
        Some("1") => true,
        Some(_) => return invalid(),
    };
    let built = match off_thread(&state, "/", move |s| {
        let cur = current(s);
        let known = known_in_range(&cur.config);
        // 既知でない・範囲外のルートは 400（絞り込まない全件を出さない）。
        let selected = match repo_filter.as_deref() {
            None => None,
            Some(raw) => Some(find_known(&known, raw)?.0.clone()),
        };
        let page =
            crate::runlog::load_filtered(selected.as_deref(), before, RUNS_PAGE_SIZE, attention);
        let repos = std::iter::once(Choice::new(
            "",
            crate::t!("ui.runs.all_repos"),
            selected.is_none(),
        ))
        .chain(known.iter().map(|(root, _)| {
            Choice::new(root.clone(), root.clone(), selected.as_ref() == Some(root))
        }))
        .collect();
        let next_href = page.next_before.map(|id| {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            if let Some(root) = &selected {
                query.append_pair("repo", root);
            }
            if attention {
                query.append_pair("attention", "1");
            }
            query.append_pair("before", &id.to_string());
            format!("/history?{}", query.finish())
        });
        Some(RunsPage {
            layout: layout(
                s,
                crate::t!("ui.title.runs"),
                "history",
                None,
                cur.broken.clone(),
            ),
            rows: run_views_with(&known, &page),
            repos,
            attention,
            next_href,
        })
    })
    .await
    {
        Ok(built) => built,
        Err(response) => return *response,
    };
    match built {
        Some(page) => html(page),
        None => invalid(),
    }
}

pub async fn history(State(state): State<AppState>, Query(q): Query<Msg>) -> Response {
    let msg = q.msg;
    render_off(&state, "/", move |s| {
        let cur = current(s);
        let (rows, error) = match ops::history(&s.store) {
            Ok(list) => (
                list.into_iter()
                    .map(|e| HistoryRow {
                        id: e.id,
                        saved_at: e.saved_at,
                        revision: e.revision_prefix,
                        size: e.size,
                    })
                    .collect(),
                String::new(),
            ),
            Err(e) => (Vec::new(), e.to_string()),
        };
        HistoryPage {
            layout: layout(
                s,
                crate::t!("ui.title.history"),
                "settings_history",
                msg.as_deref(),
                cur.broken,
            ),
            rows,
            error,
        }
    })
    .await
}

pub async fn history_detail(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    if !config::is_history_id(&id) {
        return error_page(
            &state,
            StatusCode::NOT_FOUND,
            crate::t!("ui.error.history_missing"),
            "/settings/history",
        );
    }
    let page = match off_thread(&state, "/settings/history", move |s| {
        let (bytes, loaded) = ops::read_history(&s.store, &id).ok()?;
        let cur = current(s);
        // 設定ファイルには資格情報入りの remote URL も書けるので、表示する内容・差分は伏せてから出す。
        // 伏せた後の文字列同士で差分を取る（伏せた部分だけの違いは差分に出ない）。
        let content = views::redact(&String::from_utf8_lossy(&bytes));
        let now = std::fs::read(&s.store.config_file)
            .map(|b| views::redact(&String::from_utf8_lossy(&b)))
            .unwrap_or_default();
        let diff = confirm::line_diff(&now, &content)
            .into_iter()
            .map(|(mark, text)| DiffLine {
                class: match mark {
                    '-' => "del",
                    '+' => "add",
                    _ => "same",
                },
                text: format!("{mark} {text}"),
            })
            .collect();
        let (state_text, restorable) = match &loaded {
            Loaded::Ok(_) => (crate::t!("ui.history.readable").to_string(), true),
            Loaded::Invalid(r) => (
                crate::t!(
                    "ui.history.unreadable",
                    reason = views::redact(&first_line(r))
                ),
                false,
            ),
            Loaded::Missing => (crate::t!("ui.history.empty").to_string(), false),
        };
        Some(HistoryEntryPage {
            layout: layout(
                s,
                crate::t!("ui.title.history_entry"),
                "settings_history",
                None,
                cur.broken,
            ),
            revision: cur.revision.to_string(),
            id,
            state: state_text,
            restorable,
            content,
            diff,
        })
    })
    .await
    {
        Ok(page) => page,
        Err(response) => return *response,
    };
    match page {
        Some(page) => html(page),
        None => error_page(
            &state,
            StatusCode::NOT_FOUND,
            crate::t!("ui.error.history_missing"),
            "/settings/history",
        ),
    }
}

/// 変更履歴の版へ戻す。復元後の設定が危険な変更を含めば二段階確認。
pub async fn history_restore(
    State(state): State<AppState>,
    Extension(form): Extension<FormData>,
) -> Response {
    let id = form.text("id").unwrap_or_default();
    if !config::is_history_id(&id) {
        return error_page(
            &state,
            StatusCode::BAD_REQUEST,
            crate::t!("ui.error.history_invalid"),
            "/settings/history",
        );
    }
    let back = format!("/settings/history/{id}");
    let read_id = id.clone();
    let read = match off_thread(&state, &back, move |s| {
        ops::read_history(&s.store, &read_id)
    })
    .await
    {
        Ok(read) => read,
        Err(response) => return *response,
    };
    let restored = match read {
        Ok((_, Loaded::Ok(c))) => c,
        Ok(_) => {
            return error_page(
                &state,
                StatusCode::BAD_REQUEST,
                crate::t!("ui.error.history_unrestorable"),
                back,
            );
        }
        Err(e) => return update_error(&state, e, &back),
    };
    apply_change(
        &state,
        "/settings/history/restore",
        &form,
        &back,
        Vec::new(),
        |c| {
            *c = restored;
            Ok(())
        },
        move |s, rev| {
            let done = ops::restore(&s.store, &id, Some(rev))?;
            Ok(format!(
                "/settings/history?msg={}",
                if done.saved { "restored" } else { "unchanged" }
            ))
        },
    )
    .await
}

#[cfg(test)]
mod job_step_tests {
    use super::job_step_state;

    /// `(running, ok, outcome が committed か, reached)` ごとの 5 段階の状態。
    fn states(
        running: bool,
        ok: bool,
        published: bool,
        reached: Option<usize>,
    ) -> Vec<&'static str> {
        (0..5)
            .map(|i| job_step_state(i, running, ok, published, reached))
            .collect()
    }

    /// 変更なし（unchanged）・出力破棄（rejected）は成功でも committed ではないので、
    /// commit・push は「なし」になる（push の強調は `published` のときだけ出す）。
    #[test]
    fn steps_follow_the_outcome_of_the_run() {
        // committed: 全段階が済み。
        assert_eq!(states(false, true, true, Some(4)), ["done"; 5]);
        // unchanged / rejected: 検査まで済み、commit・push は「なし」。
        let reached_checking = ["done", "done", "done", "none", "none"];
        assert_eq!(states(false, true, false, Some(2)), reached_checking);
        // 検査の段階が見えなかった（更新の間隔より短い）ときも、見えた所までだけ済み。
        assert_eq!(
            states(false, true, false, Some(1)),
            ["done", "done", "none", "none", "none"]
        );
        // 再開の経路（AI 編集に届かない）は、準備だけが済み。
        assert_eq!(
            states(false, true, false, None),
            ["done", "none", "none", "none", "none"]
        );
        // push の段階を見ていても、committed でなければ commit・push は済みにしない。
        assert_eq!(states(false, true, false, Some(4)), reached_checking);
        // 失敗: 止まった段階が failed、その前が済み、後ろは待機のまま。
        assert_eq!(
            states(false, false, false, Some(2)),
            ["done", "done", "failed", "pending", "pending"]
        );
        assert_eq!(states(false, false, false, None), ["pending"; 5]);
        // 実行中。
        assert_eq!(
            states(true, false, false, Some(1)),
            ["done", "current", "pending", "pending", "pending"]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 保守が panic しても、ジョブは失敗として終わり、実行中の数に残らない。
    #[test]
    fn a_panicking_job_is_finished_as_failed() {
        let jobs = Mutex::new(Jobs::default());
        jobs.lock().unwrap().list.insert(
            1,
            Job {
                root: "repo".into(),
                back: "/".into(),
                started: String::new(),
                started_at: 0,
                finished_at: None,
                reached: None,
                outcome: None,
                result: None,
            },
        );
        let unwound = std::panic::catch_unwind(|| {
            let _finisher = JobFinisher {
                jobs: &jobs,
                id: 1,
                done: None,
            };
            panic!("保守の途中の失敗");
        });
        assert!(unwound.is_err());
        let jobs = jobs.lock().unwrap_or_else(|p| p.into_inner());
        assert_eq!(jobs.running(), 0);
        assert!(jobs.list[&1].finished_at.is_some());
        assert!(!jobs.list[&1].result.as_ref().unwrap().ok);
    }
}
