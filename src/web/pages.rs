//! Server-rendered HTML pages.

use std::net::SocketAddr;

use axum::extract::rejection::FormRejection;
use axum::extract::{ConnectInfo, Form, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use time::OffsetDateTime;

use super::api::{create_paste, delete_paste};
use super::views::{self, FormValues};
use super::{AppError, AppState, lookup, open_paste};
use crate::paste::{self, CreateInput};
use crate::store;

const RECENT_LIMIT: i64 = 8;

fn html(status: StatusCode, markup: maud::Markup) -> Response {
    (status, markup).into_response()
}

pub(crate) fn error_page(state: &AppState, err: AppError) -> Response {
    if let AppError::Internal(detail) = &err {
        tracing::error!(error = %detail, "request failed");
    }
    let status = err.status();
    let title = match &err {
        AppError::NotFound => "Paste not found",
        AppError::Gone { burned: true } => "This paste was burned",
        AppError::Gone { burned: false } => "This paste has expired",
        AppError::Validation { .. } => "Invalid request",
        AppError::TooLarge(_) => "Too large",
        AppError::RateLimited(_) => "Slow down",
        AppError::Forbidden(_) | AppError::WrongPassword => "Not allowed",
        AppError::Unauthorized(_) | AppError::PasswordRequired => "Authentication required",
        AppError::Internal(_) => "Something went wrong",
    };
    let mut res = html(
        status,
        views::error(&state.cfg.brand, status.as_u16(), title, &err.message()),
    );
    if let AppError::RateLimited(d) = &err {
        res.headers_mut().insert(
            axum::http::header::RETRY_AFTER,
            axum::http::HeaderValue::from(d.as_secs().max(1)),
        );
    }
    res
}

async fn render_home(
    state: &AppState,
    status: StatusCode,
    values: &FormValues,
    error: Option<(&str, String)>,
    headers: &HeaderMap,
) -> Response {
    let recent = match store::recent_public(&state.pool, RECENT_LIMIT).await {
        Ok(r) => r,
        Err(e) => return error_page(state, e.into()),
    };
    html(
        status,
        views::home(
            &state.cfg.brand,
            values,
            error,
            &recent,
            OffsetDateTime::now_utc(),
            &state.base_url(headers),
        ),
    )
}

pub async fn home(State(state): State<AppState>, headers: HeaderMap) -> Response {
    render_home(
        &state,
        StatusCode::OK,
        &FormValues::default(),
        None,
        &headers,
    )
    .await
}

#[derive(Debug, Deserialize)]
pub struct CreateForm {
    #[serde(default)]
    content: String,
    title: Option<String>,
    language: Option<String>,
    expires_in: Option<String>,
    burn_after_read: Option<String>,
    password: Option<String>,
    visibility: Option<String>,
}

pub async fn create(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    form: Result<Form<CreateForm>, FormRejection>,
) -> Response {
    let Form(f) = match form {
        Ok(f) => f,
        Err(rej) if rej.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return error_page(
                &state,
                AppError::TooLarge("The submitted form is larger than 2 MiB".into()),
            );
        }
        Err(rej) => {
            return error_page(
                &state,
                AppError::Validation {
                    field: "body",
                    message: rej.body_text(),
                },
            );
        }
    };
    let content = paste::normalize_newlines(&f.content);
    let values = FormValues {
        title: f.title.clone().unwrap_or_default(),
        language: f.language.clone().unwrap_or_else(|| "text".into()),
        expires_in: f
            .expires_in
            .clone()
            .unwrap_or_else(|| paste::Expiry::DEFAULT.code().into()),
        visibility: f.visibility.clone().unwrap_or_else(|| "unlisted".into()),
        burn_after_read: f.burn_after_read.is_some(),
        // An oversize paste is not echoed back into the form.
        content: if content.len() <= paste::MAX_CONTENT_BYTES {
            content.clone()
        } else {
            String::new()
        },
    };
    let input = CreateInput {
        content,
        title: f.title,
        language: f.language,
        expires_in: f.expires_in,
        burn_after_read: values.burn_after_read,
        password: f.password,
        visibility: f.visibility,
    };
    let ip = state.client_ip(&headers, peer);
    match create_paste(&state, input, ip).await {
        Ok((new, created)) => html(
            StatusCode::CREATED,
            views::created(&state.cfg.brand, &state.base_url(&headers), &new, &created),
        ),
        Err(err @ (AppError::Validation { .. } | AppError::TooLarge(_))) => {
            let field = match &err {
                AppError::Validation { field, .. } => *field,
                _ => "content",
            };
            render_home(
                &state,
                err.status(),
                &values,
                Some((field, err.message())),
                &headers,
            )
            .await
        }
        Err(err) => error_page(&state, err),
    }
}

pub async fn view(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let row = match lookup(&state, &id).await {
        Ok(r) => r,
        Err(e) => return error_page(&state, e),
    };
    let brand = &state.cfg.brand;
    if row.password_hash.is_some() {
        return html(StatusCode::OK, views::password_form(brand, &row, None));
    }
    if row.burn_after_read {
        // An explicit click, so link previews and crawlers cannot burn the paste.
        return html(StatusCode::OK, views::burn_confirm(brand, &row));
    }
    if let Err(e) = store::record_view(&state.pool, &row.id).await {
        return error_page(&state, e.into());
    }
    let content = row.content.clone();
    html(
        StatusCode::OK,
        views::paste(brand, &row, &content, false, OffsetDateTime::now_utc()),
    )
}

#[derive(Debug, Deserialize)]
pub struct UnlockForm {
    password: Option<String>,
}

pub async fn unlock(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    headers: HeaderMap,
    form: Result<Form<UnlockForm>, FormRejection>,
) -> Response {
    let password = form.ok().and_then(|Form(f)| f.password);
    let ip = state.client_ip(&headers, peer);
    match open_paste(&state, &id, password, ip).await {
        Ok(o) => html(
            StatusCode::OK,
            views::paste(
                &state.cfg.brand,
                &o.row,
                &o.content,
                o.burned_now,
                OffsetDateTime::now_utc(),
            ),
        ),
        Err(err @ (AppError::PasswordRequired | AppError::WrongPassword)) => {
            match lookup(&state, &id).await {
                Ok(row) => html(
                    err.status(),
                    views::password_form(&state.cfg.brand, &row, Some(&err.message())),
                ),
                Err(e) => error_page(&state, e),
            }
        }
        Err(err) => error_page(&state, err),
    }
}

#[derive(Debug, Deserialize)]
pub struct DeleteForm {
    token: Option<String>,
}

pub async fn delete(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    headers: HeaderMap,
    form: Result<Form<DeleteForm>, FormRejection>,
) -> Response {
    let token = form
        .ok()
        .and_then(|Form(f)| f.token)
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    let Some(token) = token else {
        return error_page(
            &state,
            AppError::Unauthorized("Enter the delete token you got when the paste was created"),
        );
    };
    let ip = state.client_ip(&headers, peer);
    if let Err(d) = state.limiters.check_sensitive(ip) {
        return error_page(&state, AppError::RateLimited(d));
    }
    match delete_paste(&state, &id, &token).await {
        Ok(()) => html(StatusCode::OK, views::deleted(&state.cfg.brand, &id)),
        Err(e) => error_page(&state, e),
    }
}
