use axum::{
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use super::{AppState, sessions, views};

/// セッション Cookie 名の接頭辞。Cookie はポートで分けられないため、名前にポートを含めて、同じ 127.0.0.1 の
/// 別の起動（別ポート）の Cookie と上書きし合わないようにする（上書きされるとログインが切れる）。
pub const SESSION_COOKIE: &str = "scriptura_session";

/// ポートごとのセッション Cookie 名。
pub fn session_cookie_name(port: u16) -> String {
    format!("{SESSION_COOKIE}_{port}")
}
/// POST 本文の上限。最大は文書の種類の表で、全欄を毎回送る（カスタム 20 件が guidance・instructions・必須見出しを
/// 上限まで使うと、日本語は URL エンコードで約 1.3 MB）。件数の上限が無い欄（パスの一覧）の分も見込む。
/// 本文は Cookie の検査の後でだけ読む。
pub const BODY_LIMIT: usize = 4 * 1024 * 1024;

/// OS の乱数で 256 ビットのトークン（16 進 64 桁）を作る。乱数が取れないときは起動を続けない
/// （推測できる鍵で画面を開かない）。
pub fn random_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("OS の乱数を取得できません");
    crate::maintenance::hex_lower(&bytes)
}

/// 定数時間の比較（長さが違えば即 false。長さは秘密ではない）。
pub fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// 解析済みのフォーム（同じ名前の複数値を保つ。チェックボックスの複数選択に使う）。
#[derive(Clone, Debug, Default)]
pub struct FormData(pub Vec<(String, String)>);

impl FormData {
    pub fn parse(body: &[u8]) -> Self {
        Self(
            url::form_urlencoded::parse(body)
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect(),
        )
    }

    /// 最初の値。
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// 前後の空白を除いた値（空なら None）。
    pub fn text(&self, key: &str) -> Option<String> {
        self.get(key)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    }

    /// 同じ名前のすべての値。
    pub fn all(&self, key: &str) -> Vec<&str> {
        self.0
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .collect()
    }

    /// チェックボックスが付いているか。
    pub fn checked(&self, key: &str) -> bool {
        self.get(key).is_some_and(|v| !v.is_empty())
    }

    /// 二段階確認で引き継ぐ組（`csrf` と `confirm` を除く、送られた順）。
    pub fn carried(&self) -> Vec<(String, String)> {
        self.0
            .iter()
            .filter(|(k, _)| k != "csrf" && k != "confirm")
            .cloned()
            .collect()
    }
}

fn header_text(req: &Request, name: header::HeaderName) -> Option<&str> {
    req.headers().get(name).and_then(|v| v.to_str().ok())
}

/// 拒否の応答（固定文言だけ。要求の内容は写さない）。
fn deny(status: StatusCode, title: &str, message: &str) -> Response {
    (status, views::bare_page(title, message)).into_response()
}

/// 自動更新（ポーリング）の GET か。`/activity` の完全一致と `/jobs/{数字}/status` だけ。
/// 操作ではないので無操作の時間を延ばさず、Cookie も付け直さない。
pub(crate) fn is_poll_path(path: &str) -> bool {
    path == "/activity"
        || path
            .strip_prefix("/jobs/")
            .and_then(|rest| rest.strip_suffix("/status"))
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

/// 保護のミドルウェア本体。
pub async fn guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let host_ok = header_text(&req, header::HOST).is_some_and(|host| {
        state
            .hosts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(host))
    });
    if !host_ok {
        return deny(
            StatusCode::FORBIDDEN,
            crate::t!("ui.deny.host_title"),
            crate::t!("ui.deny.host"),
        );
    }
    let origin = header_text(&req, header::ORIGIN);
    let origin_ok = origin.map(|o| state.origins.iter().any(|allowed| allowed == o));
    if origin_ok == Some(false) {
        return deny(
            StatusCode::FORBIDDEN,
            crate::t!("ui.deny.title"),
            crate::t!("ui.deny.origin"),
        );
    }
    let is_post = req.method() == Method::POST;
    if is_post {
        let same_site = req
            .headers()
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("same-origin"));
        if origin_ok != Some(true) && !same_site {
            return deny(
                StatusCode::FORBIDDEN,
                crate::t!("ui.deny.title"),
                crate::t!("ui.deny.same_site"),
            );
        }
    }
    let path = req.uri().path().to_string();
    let public = matches!(
        path.as_str(),
        "/auth"
            | "/assets/app.css"
            | "/assets/app.js"
            | "/assets/icon.png"
            | "/assets/fonts/ibm-plex-sans-jp-3.0.0-regular.woff2"
            | "/assets/fonts/ibm-plex-sans-jp-3.0.0-semibold.woff2"
    );
    let mut login = None;
    if !public {
        login = state.authenticate(req.headers());
        if login.is_none() {
            let message = if state.is_resident() {
                crate::t!("ui.deny.login_resident")
            } else {
                crate::t!("ui.deny.login")
            };
            return deny(
                StatusCode::UNAUTHORIZED,
                crate::t!("ui.deny.login_title"),
                message,
            );
        }
        if !(req.method() == Method::GET && is_poll_path(&path)) {
            state.touch();
        }
    }
    let csrf = login
        .as_ref()
        .map_or_else(|| state.csrf(), |l| l.csrf.clone());
    let authed = login.is_some();
    let renew = (req.method() == Method::GET && !is_poll_path(&path))
        .then(|| login.and_then(|l| l.token))
        .flatten();
    let mut response = if is_post {
        let (mut parts, body) = req.into_parts();
        let bytes = match axum::body::to_bytes(body, BODY_LIMIT).await {
            Ok(b) => b,
            Err(_) => {
                return deny(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    crate::t!("ui.deny.too_large_title"),
                    crate::t!("ui.deny.too_large"),
                );
            }
        };
        let form = FormData::parse(&bytes);
        if !form.get("csrf").is_some_and(|t| same(t, &csrf)) {
            return deny(
                StatusCode::FORBIDDEN,
                crate::t!("ui.deny.title"),
                crate::t!("ui.deny.csrf"),
            );
        }
        parts.extensions.insert(form);
        CSRF.scope(csrf, next.run(Request::from_parts(parts, Body::empty())))
            .await
    } else {
        CSRF.scope(csrf, next.run(req)).await
    };
    if let Some(token) = renew
        && let Ok(cookie) = HeaderValue::from_str(&sessions::cookie_header(state.port(), &token))
    {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    if authed && let Ok(id) = HeaderValue::from_str(state.instance()) {
        response.headers_mut().insert(INSTANCE_HEADER, id);
    }
    response
}

/// 認証済みの応答に付けるプロセス識別子のヘッダー名。
pub(crate) const INSTANCE_HEADER: &str = "x-scriptura-instance";

tokio::task_local! {
    /// 要求 1 件の CSRF トークン（画面のフォームへ埋め込む値）。
    static CSRF: String;
}

/// 現在の要求の CSRF トークン。要求の外（テスト・起動処理）ではプロセスの値。
pub(crate) fn request_csrf(state: &AppState) -> String {
    CSRF.try_with(String::clone)
        .unwrap_or_else(|_| state.csrf())
}

/// 要求の CSRF トークンを同期の処理へ引き継ぐ（spawn_blocking へは task-local が渡らないため）。
pub(crate) fn scoped_csrf<R>(value: Option<String>, f: impl FnOnce() -> R) -> R {
    match value {
        Some(v) => CSRF.sync_scope(v, f),
        None => f(),
    }
}

/// 呼び出し時点の要求の CSRF トークン（要求の外では None）。
pub(crate) fn captured_csrf() -> Option<String> {
    CSRF.try_with(String::clone).ok()
}

/// ヘッダーの Cookie のうち、名前が `name` のものの値すべて。
pub(crate) fn cookie_values<'a>(headers: &'a HeaderMap, name: &'a str) -> Vec<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .filter(|(n, _)| *n == name)
        .map(|(_, v)| v)
        .collect()
}

/// 認証済みの要求のログイン。
pub(crate) struct Login {
    /// この要求の CSRF トークン。
    pub csrf: String,
    /// 常駐で保存が有効なときに提示されたセッショントークン（Cookie の付け直しに使う）。
    pub token: Option<String>,
}

/// 応答ヘッダー。インラインの script・style は CSP で禁止する
/// （テンプレートに style 属性・on* 属性・インライン script を書かない）。
pub async fn security_headers(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'",
        ),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_hex_and_compared_exactly() {
        let a = random_token();
        let b = random_token();
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
        assert!(same(&a, &a.clone()));
        assert!(!same(&a, &b));
        assert!(!same(&a, &a[..63]));
    }
}
