//! HTTP layer: router, shared state, errors, middleware stack.

mod api;
mod pages;
mod views;

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceBuilder;
use tower_http::compression::CompressionLayer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;
use tracing::Span;

use crate::config::Config;
use crate::paste::{PasteState, state_at};
use crate::ratelimit::{self, Limiters};
use crate::store::{self, PasteRow};
use crate::{id, password};

/// Request bodies above this are refused with 413 before a handler runs. Form encoding can
/// triple the size of 512 KiB of content, so this is well above the content limit.
pub const BODY_LIMIT_BYTES: usize = 2 * 1024 * 1024;
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
     img-src 'self' https: data:; connect-src 'self'; form-action 'self'; base-uri 'none'; \
     frame-ancestors 'none'";

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub cfg: Arc<Config>,
    pub limiters: Arc<Limiters>,
    brand_css: Arc<str>,
}

impl AppState {
    pub fn new(pool: PgPool, cfg: Config, limiters: Arc<Limiters>) -> Self {
        let brand_css = cfg.brand.css().into();
        AppState {
            pool,
            cfg: Arc::new(cfg),
            limiters,
            brand_css,
        }
    }

    fn client_ip(&self, headers: &HeaderMap, peer: SocketAddr) -> IpAddr {
        ratelimit::client_ip(headers, peer, self.cfg.proxy_header.as_deref())
    }

    /// Public origin for absolute links: `BASE_URL`, else derived from the request.
    fn base_url(&self, headers: &HeaderMap) -> String {
        if let Some(b) = &self.cfg.base_url {
            return b.clone();
        }
        let host = headers
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .filter(|h| {
                !h.is_empty()
                    && h.len() <= 255
                    && h.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
            })
            .unwrap_or("localhost");
        let https = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("https"));
        format!("{}://{host}", if https { "https" } else { "http" })
    }
}

pub fn router(state: AppState) -> Router {
    let middleware = ServiceBuilder::new()
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(|req: &Request<Body>| {
                    tracing::info_span!("request", method = %req.method(), path = %req.uri().path())
                })
                .on_request(())
                .on_response(|res: &axum::http::Response<_>, latency: Duration, _span: &Span| {
                    let ms = (latency.as_secs_f64() * 100_000.0).round() / 100.0;
                    tracing::info!(status = res.status().as_u16(), duration_ms = ms, "request");
                }),
        )
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CSP),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::HeaderName::from_static("permissions-policy"),
            HeaderValue::from_static("camera=(), microphone=(), geolocation=(), interest-cohort=()"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::HeaderName::from_static("cross-origin-opener-policy"),
            HeaderValue::from_static("same-origin"),
        ))
        // Pastes are private by default and can burn: nothing is cacheable unless a handler says so.
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
        .layer(CompressionLayer::new())
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            REQUEST_TIMEOUT,
        ))
        .layer(RequestBodyLimitLayer::new(BODY_LIMIT_BYTES));

    Router::new()
        .route("/", get(pages::home).post(pages::create))
        .route("/p/{id}", get(pages::view).post(pages::unlock))
        .route("/p/{id}/delete", post(pages::delete))
        .route("/raw/{id}", get(api::raw))
        .route("/api/pastes", post(api::create))
        .route("/api/pastes/{id}", get(api::get).delete(api::delete))
        .route("/health", get(health))
        .route("/brand.css", get(brand_css))
        .route("/static/app.css", get(app_css))
        .route("/static/app.js", get(app_js))
        .route("/static/theme.js", get(theme_js))
        .fallback(fallback)
        // tower-http's RequestBodyLimitLayer enforces the limit; axum's own 2 MB default is off.
        .layer(DefaultBodyLimit::disable())
        .layer(middleware)
        .with_state(state)
}

// ---------- errors ----------

#[derive(Debug)]
pub enum AppError {
    Validation {
        field: &'static str,
        message: String,
    },
    TooLarge(String),
    NotFound,
    Gone {
        burned: bool,
    },
    PasswordRequired,
    WrongPassword,
    Unauthorized(&'static str),
    Forbidden(&'static str),
    RateLimited(Duration),
    Internal(String),
}

impl AppError {
    pub fn status(&self) -> StatusCode {
        match self {
            AppError::Validation { .. } => StatusCode::BAD_REQUEST,
            AppError::TooLarge(_) => StatusCode::PAYLOAD_TOO_LARGE,
            AppError::NotFound => StatusCode::NOT_FOUND,
            AppError::Gone { .. } => StatusCode::GONE,
            AppError::PasswordRequired | AppError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            AppError::WrongPassword | AppError::Forbidden(_) => StatusCode::FORBIDDEN,
            AppError::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
            AppError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            AppError::Validation { .. } => "validation",
            AppError::TooLarge(_) => "payload_too_large",
            AppError::NotFound => "not_found",
            AppError::Gone { .. } => "gone",
            AppError::PasswordRequired => "password_required",
            AppError::WrongPassword => "wrong_password",
            AppError::Unauthorized(_) => "unauthorized",
            AppError::Forbidden(_) => "forbidden",
            AppError::RateLimited(_) => "rate_limited",
            AppError::Internal(_) => "internal",
        }
    }

    pub fn message(&self) -> String {
        match self {
            AppError::Validation { message, .. } | AppError::TooLarge(message) => message.clone(),
            AppError::NotFound => "No paste with this id exists (it may have been deleted)".into(),
            AppError::Gone { burned: true } => {
                "This paste was burned after reading and no longer exists".into()
            }
            AppError::Gone { burned: false } => "This paste has expired".into(),
            AppError::PasswordRequired => "This paste is password protected".into(),
            AppError::WrongPassword => "Wrong password".into(),
            AppError::Unauthorized(m) | AppError::Forbidden(m) => (*m).into(),
            AppError::RateLimited(d) => {
                format!("Too many requests; try again in {} s", d.as_secs().max(1))
            }
            AppError::Internal(_) => "Internal server error".into(),
        }
    }

    fn retry_after(&self) -> Option<u64> {
        match self {
            AppError::RateLimited(d) => Some(d.as_secs_f64().ceil().max(1.0) as u64),
            _ => None,
        }
    }
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        AppError::Internal(format!("database: {e}"))
    }
}

impl From<crate::paste::ValidationError> for AppError {
    fn from(e: crate::paste::ValidationError) -> Self {
        if e.too_large {
            AppError::TooLarge(e.message)
        } else {
            AppError::Validation {
                field: e.field,
                message: e.message,
            }
        }
    }
}

/// The JSON rendering (`{"error","message"}`), used by the API and the raw endpoint.
impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        if let AppError::Internal(detail) = &self {
            tracing::error!(error = %detail, "request failed");
        }
        let mut body = json!({ "error": self.code(), "message": self.message() });
        if let AppError::Validation { field, .. } = &self {
            body["field"] = json!(field);
        }
        let mut res = (self.status(), Json(body)).into_response();
        if let Some(secs) = self.retry_after() {
            res.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(secs));
        }
        if matches!(self, AppError::PasswordRequired) {
            res.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("X-Paste-Password"),
            );
        }
        res
    }
}

// ---------- shared read path ----------

pub(crate) struct Opened {
    pub row: PasteRow,
    pub content: String,
    /// This read burned the paste: it is gone for everyone else.
    pub burned_now: bool,
}

/// Looks a paste up and checks availability, without the password step or burning.
pub(crate) async fn lookup(state: &AppState, id: &str) -> Result<PasteRow, AppError> {
    if !id::is_valid_id(id) {
        return Err(AppError::NotFound);
    }
    let row = store::get(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)?;
    match state_at(
        row.expires_at,
        row.burned_at,
        time::OffsetDateTime::now_utc(),
    ) {
        PasteState::Available => Ok(row),
        PasteState::Expired => Err(AppError::Gone { burned: false }),
        PasteState::Burned => Err(AppError::Gone { burned: true }),
    }
}

/// The full read: lookup, password check (rate limited per IP), then burn or count the view.
pub(crate) async fn open_paste(
    state: &AppState,
    id: &str,
    supplied_password: Option<String>,
    ip: IpAddr,
) -> Result<Opened, AppError> {
    let row = lookup(state, id).await?;
    if let Some(hash) = &row.password_hash {
        let pw = supplied_password
            .filter(|p| !p.is_empty())
            .ok_or(AppError::PasswordRequired)?;
        state
            .limiters
            .check_sensitive(ip)
            .map_err(AppError::RateLimited)?;
        if !password::verify_async(pw, hash.clone()).await {
            return Err(AppError::WrongPassword);
        }
    }
    if row.burn_after_read {
        return match store::burn(&state.pool, &row.id).await? {
            Some(content) => Ok(Opened {
                row,
                content,
                burned_now: true,
            }),
            // Someone else's read won the race, or it expired in between.
            None => Err(AppError::Gone { burned: true }),
        };
    }
    store::record_view(&state.pool, &row.id).await?;
    let content = row.content.clone();
    Ok(Opened {
        row,
        content,
        burned_now: false,
    })
}

// ---------- small handlers ----------

async fn health(State(state): State<AppState>) -> Response {
    let db_ok = matches!(
        tokio::time::timeout(Duration::from_secs(2), store::ping(&state.pool)).await,
        Ok(Ok(()))
    );
    if db_ok {
        (
            StatusCode::OK,
            Json(json!({ "status": "ok", "checks": { "db": "ok" } })),
        )
            .into_response()
    } else {
        tracing::warn!("health check failed: database unreachable");
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "status": "error", "checks": { "db": "error" } })),
        )
            .into_response()
    }
}

fn asset(content_type: &'static str, body: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        body,
    )
        .into_response()
}

async fn brand_css(State(state): State<AppState>) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=300"),
        ],
        state.brand_css.to_string(),
    )
        .into_response()
}

async fn app_css() -> Response {
    asset(
        "text/css; charset=utf-8",
        include_str!("../../static/app.css"),
    )
}

async fn app_js() -> Response {
    asset(
        "text/javascript; charset=utf-8",
        include_str!("../../static/app.js"),
    )
}

async fn theme_js() -> Response {
    asset(
        "text/javascript; charset=utf-8",
        include_str!("../../static/theme.js"),
    )
}

async fn fallback(State(state): State<AppState>, uri: Uri) -> Response {
    if uri.path().starts_with("/api/") {
        AppError::NotFound.into_response()
    } else {
        pages::error_page(&state, AppError::NotFound)
    }
}
