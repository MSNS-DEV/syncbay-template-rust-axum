//! JSON API and the raw endpoint.

use std::net::SocketAddr;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use super::{AppError, AppState, open_paste};
use crate::paste::{self, CreateInput};
use crate::store::{self, DeleteOutcome};

pub const PASSWORD_HEADER: &str = "x-paste-password";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateRequest {
    pub content: String,
    pub title: Option<String>,
    pub language: Option<String>,
    pub expires_in: Option<String>,
    #[serde(default)]
    pub burn_after_read: bool,
    pub password: Option<String>,
    pub visibility: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CreatedResponse {
    pub id: String,
    pub url: String,
    pub raw_url: String,
    pub api_url: String,
    pub delete_token: String,
    pub title: String,
    pub language: String,
    pub visibility: &'static str,
    pub burn_after_read: bool,
    pub password_protected: bool,
    pub size_bytes: usize,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,
}

#[derive(Debug, Serialize)]
pub struct PasteResponse {
    pub id: String,
    pub title: String,
    pub language: String,
    pub visibility: String,
    pub content: String,
    pub size_bytes: i32,
    pub burn_after_read: bool,
    /// True when this read destroyed a burn-after-read paste.
    pub burned: bool,
    pub password_protected: bool,
    pub views: i64,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,
}

/// Validates, hashes the password if any, stores. Shared by the API and the HTML form.
pub(crate) async fn create_paste(
    state: &AppState,
    input: CreateInput,
    ip: std::net::IpAddr,
) -> Result<(paste::NewPaste, store::Created), AppError> {
    state
        .limiters
        .check_create(ip)
        .map_err(AppError::RateLimited)?;
    let new = paste::validate(input)?;
    let hash = match &new.password {
        Some(pw) => Some(
            crate::password::hash_async(pw.clone())
                .await
                .map_err(AppError::Internal)?,
        ),
        None => None,
    };
    let created = store::insert(&state.pool, &new, hash.as_deref()).await?;
    tracing::info!(
        id = %created.id,
        size_bytes = new.content.len(),
        burn_after_read = new.burn_after_read,
        password_protected = new.password.is_some(),
        expires_in = new.expiry.code(),
        "paste created"
    );
    Ok((new, created))
}

pub async fn create(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Result<Json<CreateRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let ip = state.client_ip(&headers, peer);
    let Json(req) = body.map_err(|rej| {
        if rej.status() == StatusCode::PAYLOAD_TOO_LARGE {
            AppError::TooLarge(format!(
                "Request body is larger than {} bytes",
                super::BODY_LIMIT_BYTES
            ))
        } else {
            AppError::Validation {
                field: "body",
                message: rej.body_text(),
            }
        }
    })?;
    let input = CreateInput {
        content: req.content,
        title: req.title,
        language: req.language,
        expires_in: req.expires_in,
        burn_after_read: req.burn_after_read,
        password: req.password,
        visibility: req.visibility,
    };
    let (new, created) = create_paste(&state, input, ip).await?;
    let base = state.base_url(&headers);
    let body = CreatedResponse {
        url: format!("{base}/p/{}", created.id),
        raw_url: format!("{base}/raw/{}", created.id),
        api_url: format!("{base}/api/pastes/{}", created.id),
        id: created.id.clone(),
        delete_token: created.delete_token,
        title: new.title,
        language: new.language,
        visibility: new.visibility.as_str(),
        burn_after_read: new.burn_after_read,
        password_protected: new.password.is_some(),
        size_bytes: new.content.len(),
        created_at: created.created_at,
        expires_at: created.expires_at,
    };
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, format!("/api/pastes/{}", created.id))],
        Json(body),
    )
        .into_response())
}

fn password_from(headers: &HeaderMap) -> Option<String> {
    headers
        .get(PASSWORD_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

pub async fn get(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<PasteResponse>, AppError> {
    let ip = state.client_ip(&headers, peer);
    let o = open_paste(&state, &id, password_from(&headers), ip).await?;
    Ok(Json(PasteResponse {
        password_protected: o.row.password_hash.is_some(),
        views: o.row.views + 1,
        id: o.row.id,
        title: o.row.title,
        language: o.row.language,
        visibility: o.row.visibility,
        content: o.content,
        size_bytes: o.row.size_bytes,
        burn_after_read: o.row.burn_after_read,
        burned: o.burned_now,
        created_at: o.row.created_at,
        expires_at: o.row.expires_at,
    }))
}

pub async fn raw(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let ip = state.client_ip(&headers, peer);
    let o = open_paste(&state, &id, password_from(&headers), ip).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; sandbox",
            ),
            (header::HeaderName::from_static("x-robots-tag"), "noindex"),
        ],
        o.content,
    )
        .into_response())
}

pub async fn delete(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let ip = state.client_ip(&headers, peer);
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or(AppError::Unauthorized(
            "Send the delete token as Authorization: Bearer <token>",
        ))?;
    state
        .limiters
        .check_sensitive(ip)
        .map_err(AppError::RateLimited)?;
    delete_paste(&state, &id, token).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub(crate) async fn delete_paste(state: &AppState, id: &str, token: &str) -> Result<(), AppError> {
    if !crate::id::is_valid_id(id) {
        return Err(AppError::NotFound);
    }
    match store::delete(&state.pool, id, token).await? {
        DeleteOutcome::Deleted => {
            tracing::info!(id = %id, "paste deleted");
            Ok(())
        }
        DeleteOutcome::WrongToken => Err(AppError::Forbidden("The delete token is not valid")),
        DeleteOutcome::NotFound => Err(AppError::NotFound),
    }
}
