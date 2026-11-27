//! PostgreSQL access. Every query is parameterised and runtime-checked (`sqlx::query_as`), so the
//! build needs no database.

use std::time::Duration;

use sqlx::postgres::{PgPool, PgPoolOptions};
use time::OffsetDateTime;

use crate::id;
use crate::paste::{Expiry, NewPaste, TOMBSTONE_DAYS};

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub async fn connect(url: &str, max_connections: u32) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(max_connections)
        .min_connections(0)
        .acquire_timeout(Duration::from_secs(5))
        .idle_timeout(Duration::from_secs(300))
        .connect(url)
        .await
}

/// Waits for the database (up to `attempts` × 1 s), so the app survives starting before Postgres.
pub async fn connect_with_retry(
    url: &str,
    max_connections: u32,
    attempts: u32,
) -> Result<PgPool, sqlx::Error> {
    let mut last = None;
    for i in 0..attempts.max(1) {
        match connect(url, max_connections).await {
            Ok(p) => return Ok(p),
            Err(e) => {
                tracing::warn!(attempt = i + 1, error = %e, "database not reachable yet");
                last = Some(e);
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
    Err(last.expect("at least one attempt"))
}

pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    MIGRATOR.run(pool).await
}

pub async fn ping(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT 1").execute(pool).await.map(|_| ())
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct PasteRow {
    pub id: String,
    pub title: String,
    pub language: String,
    pub content: String,
    pub size_bytes: i32,
    pub visibility: String,
    pub burn_after_read: bool,
    pub password_hash: Option<String>,
    pub views: i64,
    pub created_at: OffsetDateTime,
    pub expires_at: Option<OffsetDateTime>,
    pub burned_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct PasteSummary {
    pub id: String,
    pub title: String,
    pub language: String,
    pub size_bytes: i32,
    pub created_at: OffsetDateTime,
    pub expires_at: Option<OffsetDateTime>,
}

/// What [`insert`] returns to the creator.
#[derive(Clone, Debug)]
pub struct Created {
    pub id: String,
    pub delete_token: String,
    pub created_at: OffsetDateTime,
    pub expires_at: Option<OffsetDateTime>,
}

/// Stores a validated paste. `password_hash` is the argon2id PHC string, if any.
pub async fn insert(
    pool: &PgPool,
    p: &NewPaste,
    password_hash: Option<&str>,
) -> Result<Created, sqlx::Error> {
    let delete_token = id::generate_delete_token();
    let token_hash = id::hash_token(&delete_token);
    let now = OffsetDateTime::now_utc();
    let expires_at = p.expiry.expires_at(now);
    // IDs carry ~59.5 bits of entropy; a collision is astronomically rare, but retry anyway.
    for _ in 0..5 {
        let id = id::generate_id();
        let res = sqlx::query(
            "INSERT INTO pastes (id, title, language, content, size_bytes, visibility, \
             burn_after_read, password_hash, delete_token_hash, created_at, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) ON CONFLICT (id) DO NOTHING",
        )
        .bind(&id)
        .bind(&p.title)
        .bind(&p.language)
        .bind(&p.content)
        .bind(p.content.len() as i32)
        .bind(p.visibility.as_str())
        .bind(p.burn_after_read)
        .bind(password_hash)
        .bind(&token_hash)
        .bind(now)
        .bind(expires_at)
        .execute(pool)
        .await?;
        if res.rows_affected() == 1 {
            return Ok(Created {
                id,
                delete_token,
                created_at: now,
                expires_at,
            });
        }
    }
    Err(sqlx::Error::Protocol(
        "could not allocate a unique paste id".into(),
    ))
}

pub async fn get(pool: &PgPool, id: &str) -> Result<Option<PasteRow>, sqlx::Error> {
    sqlx::query_as::<_, PasteRow>(
        "SELECT id, title, language, content, size_bytes, visibility, burn_after_read, \
         password_hash, views, created_at, expires_at, burned_at FROM pastes WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Atomically burns a burn-after-read paste. Exactly one caller gets `Some(content)`; the content
/// and password hash are cleared in the same statement.
pub async fn burn(pool: &PgPool, id: &str) -> Result<Option<String>, sqlx::Error> {
    // The CTE reads the content before the UPDATE clears it (both see the same snapshot).
    sqlx::query_scalar::<_, String>(
        "WITH old AS (SELECT id, content FROM pastes WHERE id = $1 FOR UPDATE) \
         UPDATE pastes p SET burned_at = now(), content = '', password_hash = NULL, \
         views = p.views + 1 FROM old \
         WHERE p.id = old.id AND p.burned_at IS NULL \
         AND (p.expires_at IS NULL OR p.expires_at > now()) \
         RETURNING old.content",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn record_view(pool: &PgPool, id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE pastes SET views = views + 1 WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .map(|_| ())
}

#[derive(Debug, PartialEq, Eq)]
pub enum DeleteOutcome {
    Deleted,
    WrongToken,
    NotFound,
}

pub async fn delete(pool: &PgPool, id: &str, token: &str) -> Result<DeleteOutcome, sqlx::Error> {
    let res = sqlx::query("DELETE FROM pastes WHERE id = $1 AND delete_token_hash = $2")
        .bind(id)
        .bind(id::hash_token(token))
        .execute(pool)
        .await?;
    if res.rows_affected() == 1 {
        return Ok(DeleteOutcome::Deleted);
    }
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pastes WHERE id = $1)")
        .bind(id)
        .fetch_one(pool)
        .await?;
    Ok(if exists {
        DeleteOutcome::WrongToken
    } else {
        DeleteOutcome::NotFound
    })
}

/// Public, readable pastes for the home page.
pub async fn recent_public(pool: &PgPool, limit: i64) -> Result<Vec<PasteSummary>, sqlx::Error> {
    sqlx::query_as::<_, PasteSummary>(
        "SELECT id, title, language, size_bytes, created_at, expires_at FROM pastes \
         WHERE visibility = 'public' AND burned_at IS NULL AND password_hash IS NULL \
         AND NOT burn_after_read AND (expires_at IS NULL OR expires_at > now()) \
         ORDER BY created_at DESC LIMIT $1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SweepStats {
    pub scrubbed: u64,
    pub deleted: u64,
}

/// Clears the content of expired pastes and deletes tombstones older than [`TOMBSTONE_DAYS`].
pub async fn sweep(pool: &PgPool) -> Result<SweepStats, sqlx::Error> {
    let scrubbed = sqlx::query(
        "UPDATE pastes SET content = '', password_hash = NULL \
         WHERE expires_at <= now() AND (content <> '' OR password_hash IS NOT NULL)",
    )
    .execute(pool)
    .await?
    .rows_affected();
    let deleted = sqlx::query(
        "DELETE FROM pastes WHERE expires_at <= now() - make_interval(days => $1) \
         OR burned_at <= now() - make_interval(days => $1)",
    )
    .bind(TOMBSTONE_DAYS as i32)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(SweepStats { scrubbed, deleted })
}

const DEMO: &[(&str, &str, &str)] = &[
    (
        "Graceful shutdown in Axum",
        "rust",
        r#"use tokio::signal;

async fn shutdown_signal() {
    let ctrl_c = async { signal::ctrl_c().await.expect("ctrl-c handler") };
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("SIGTERM handler")
            .recv()
            .await;
    };
    tokio::select! { _ = ctrl_c => {}, _ = terminate => {} }
}

#[tokio::main]
async fn main() {
    let app = axum::Router::new().route("/", axum::routing::get(|| async { "hello" }));
    let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await.unwrap();
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .unwrap();
}
"#,
    ),
    (
        "Pastes created per day",
        "sql",
        r#"SELECT date_trunc('day', created_at) AS day,
       count(*)                         AS pastes,
       pg_size_pretty(sum(size_bytes))  AS volume
FROM pastes
WHERE created_at > now() - interval '14 days'
GROUP BY 1
ORDER BY 1 DESC;
"#,
    ),
    (
        "Create a paste with curl",
        "bash",
        r#"# Create a paste that burns after the first read and expires in an hour
curl -s -X POST "$BASE_URL/api/pastes" \
  -H 'Content-Type: application/json' \
  -d '{"content":"hello from curl","expires_in":"1h","burn_after_read":true}'

# Read it (the second read answers 410 Gone)
curl -s "$BASE_URL/raw/<id>"

# Delete it with the token from the create response
curl -s -X DELETE "$BASE_URL/api/pastes/<id>" -H "Authorization: Bearer <delete_token>"
"#,
    ),
];

/// Inserts the demo pastes when the table is empty. Returns how many were inserted.
pub async fn seed_demo(pool: &PgPool) -> Result<usize, sqlx::Error> {
    let any: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pastes)")
        .fetch_one(pool)
        .await?;
    if any {
        return Ok(0);
    }
    for (title, language, content) in DEMO {
        let p = NewPaste {
            content: (*content).to_string(),
            title: (*title).to_string(),
            language: (*language).to_string(),
            expiry: Expiry::Never,
            burn_after_read: false,
            password: None,
            visibility: crate::paste::Visibility::Public,
        };
        insert(pool, &p, None).await?;
    }
    Ok(DEMO.len())
}
