// `Path`・`Query` の抽出子。axum の抽出子は読み取りに失敗すると辞書を通らない英語の平文で返すので、
// 代わりに画面（言語・テーマは他の画面と同じ）で答える。ハンドラはこちらを使う。
use axum::{
    extract::FromRequestParts,
    http::{StatusCode, request::Parts},
    response::{IntoResponse, Response},
};
use serde::de::DeserializeOwned;

use super::{AppState, handlers, views};

/// パスの値。読めなければ 404（そのような画面は無い）。
pub(crate) struct Path<T>(pub T);

impl<T: DeserializeOwned + Send> FromRequestParts<AppState> for Path<T> {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        match axum::extract::Path::<T>::from_request_parts(parts, state).await {
            Ok(path) => Ok(Self(path.0)),
            Err(_) => Err(handlers::error_page(
                state,
                StatusCode::NOT_FOUND,
                crate::t!("ui.error.not_found"),
                "/",
            )),
        }
    }
}

/// クエリの値。読めなければ 400。
pub(crate) struct Query<T>(pub T);

impl<T: DeserializeOwned> FromRequestParts<AppState> for Query<T> {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        match axum::extract::Query::<T>::try_from_uri(&parts.uri) {
            Ok(query) => Ok(Self(query.0)),
            // `/auth` はログイン前なので、CSRF トークンを含む枠を描かない。
            Err(_) if parts.uri.path() == "/auth" => Err((
                StatusCode::BAD_REQUEST,
                views::bare_page(
                    crate::t!("ui.title.error"),
                    crate::t!("ui.error.query_invalid"),
                ),
            )
                .into_response()),
            Err(_) => Err(handlers::error_page(
                state,
                StatusCode::BAD_REQUEST,
                crate::t!("ui.error.query_invalid"),
                "/",
            )),
        }
    }
}
