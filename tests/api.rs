//! Integration tests against a real PostgreSQL. They run only when `TEST_DATABASE_URL` is set
//! (otherwise each test returns early and says so), e.g.
//! `TEST_DATABASE_URL=postgres://paste:paste@localhost:15301/paste cargo test`.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use pastebin::ratelimit::Limiters;
use pastebin::{AppState, Config, router, store};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

async fn setup_with(rate: u32) -> Option<(Router, PgPool)> {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("TEST_DATABASE_URL not set: skipping integration test");
        return None;
    };
    let cfg = Config::from_lookup(|k| match k {
        "DATABASE_URL" => Some(url.clone()),
        "RATE_LIMIT_PER_MINUTE" => Some(rate.to_string()),
        "BASE_URL" => Some("https://paste.test".into()),
        _ => None,
    })
    .expect("config");
    let pool = store::connect(&cfg.database_url, 5).await.expect("connect");
    store::migrate(&pool).await.expect("migrate");
    let limiters = Arc::new(Limiters::new(cfg.rate_limit_per_minute));
    let app = router(AppState::new(pool.clone(), cfg, limiters))
        .layer(MockConnectInfo(SocketAddr::from(([10, 1, 2, 3], 4000))));
    Some((app, pool))
}

async fn setup() -> Option<(Router, PgPool)> {
    setup_with(1000).await
}

struct Res {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: String,
}

impl Res {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("not JSON: {}", self.body))
    }
}

async fn send(app: &Router, req: Request<Body>) -> Res {
    let res = app.clone().oneshot(req).await.expect("request");
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.expect("body").to_bytes();
    Res {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

async fn create(app: &Router, body: Value) -> Res {
    send(
        app,
        Request::post("/api/pastes")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await
}

async fn get(app: &Router, path: &str, password: Option<&str>) -> Res {
    let mut b = Request::get(path);
    if let Some(p) = password {
        b = b.header("x-paste-password", p);
    }
    send(app, b.body(Body::empty()).unwrap()).await
}

async fn delete(app: &Router, id: &str, auth: Option<&str>) -> Res {
    let mut b = Request::delete(format!("/api/pastes/{id}"));
    if let Some(a) = auth {
        b = b.header(header::AUTHORIZATION, a);
    }
    send(app, b.body(Body::empty()).unwrap()).await
}

fn form(path: &str, body: &str) -> Request<Body> {
    Request::post(path)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn health_reports_db() {
    let Some((app, _)) = setup().await else {
        return;
    };
    let r = get(&app, "/health", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json(), json!({"status": "ok", "checks": {"db": "ok"}}));
    assert_eq!(r.headers[header::CACHE_CONTROL], "no-store");
}

#[tokio::test]
async fn create_get_raw_delete() {
    let Some((app, _)) = setup().await else {
        return;
    };
    let r = create(
        &app,
        json!({"content": "fn main() {}\n", "title": "Hello", "language": "rust", "expires_in": "1h"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let c = r.json();
    let id = c["id"].as_str().unwrap().to_string();
    assert_eq!(id.len(), 10);
    assert_eq!(c["url"], format!("https://paste.test/p/{id}"));
    assert_eq!(c["raw_url"], format!("https://paste.test/raw/{id}"));
    assert_eq!(c["language"], "rust");
    assert_eq!(c["visibility"], "unlisted");
    assert!(c["expires_at"].is_string());
    let token = c["delete_token"].as_str().unwrap().to_string();
    assert_eq!(token.len(), 64);

    let g = get(&app, &format!("/api/pastes/{id}"), None).await;
    assert_eq!(g.status, StatusCode::OK);
    let p = g.json();
    assert_eq!(p["content"], "fn main() {}\n");
    assert_eq!(p["title"], "Hello");
    assert_eq!(p["burned"], false);
    assert_eq!(p["size_bytes"], 13);

    let raw = get(&app, &format!("/raw/{id}"), None).await;
    assert_eq!(raw.status, StatusCode::OK);
    assert_eq!(raw.body, "fn main() {}\n");
    assert_eq!(
        raw.headers[header::CONTENT_TYPE],
        "text/plain; charset=utf-8"
    );

    let html = get(&app, &format!("/p/{id}"), None).await;
    assert_eq!(html.status, StatusCode::OK);
    assert!(html.body.contains("fn main() {}"));
    assert!(
        html.headers[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'none'")
    );

    assert_eq!(
        delete(&app, &id, None).await.status,
        StatusCode::UNAUTHORIZED
    );
    let wrong = delete(&app, &id, Some(&format!("Bearer {}", "0".repeat(64)))).await;
    assert_eq!(wrong.status, StatusCode::FORBIDDEN);
    assert_eq!(wrong.json()["error"], "forbidden");
    let ok = delete(&app, &id, Some(&format!("Bearer {token}"))).await;
    assert_eq!(ok.status, StatusCode::NO_CONTENT);
    assert_eq!(
        get(&app, &format!("/api/pastes/{id}"), None).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        delete(&app, &id, Some(&format!("Bearer {token}")))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn burn_after_read_serves_once() {
    let Some((app, pool)) = setup().await else {
        return;
    };
    let c = create(&app, json!({"content": "secret", "burn_after_read": true}))
        .await
        .json();
    let id = c["id"].as_str().unwrap();
    let first = get(&app, &format!("/api/pastes/{id}"), None).await;
    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(first.json()["content"], "secret");
    assert_eq!(first.json()["burned"], true);
    let second = get(&app, &format!("/api/pastes/{id}"), None).await;
    assert_eq!(second.status, StatusCode::GONE);
    assert_eq!(second.json()["error"], "gone");
    assert_eq!(
        get(&app, &format!("/raw/{id}"), None).await.status,
        StatusCode::GONE
    );
    assert_eq!(
        get(&app, &format!("/p/{id}"), None).await.status,
        StatusCode::GONE
    );
    // The content is gone from the database, not just hidden.
    let stored: String = sqlx::query_scalar("SELECT content FROM pastes WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored, "");
}

#[tokio::test]
async fn burn_is_atomic_under_concurrency() {
    let Some((app, _)) = setup().await else {
        return;
    };
    let c = create(&app, json!({"content": "race", "burn_after_read": true}))
        .await
        .json();
    let path = format!("/raw/{}", c["id"].as_str().unwrap());
    let reads = (0..12).map(|_| {
        let app = app.clone();
        let path = path.clone();
        tokio::spawn(async move { get(&app, &path, None).await.status })
    });
    let mut ok = 0;
    for r in reads {
        match r.await.unwrap() {
            StatusCode::OK => ok += 1,
            StatusCode::GONE => {}
            s => panic!("unexpected status {s}"),
        }
    }
    assert_eq!(ok, 1);
}

#[tokio::test]
async fn burn_html_needs_a_click() {
    let Some((app, _)) = setup().await else {
        return;
    };
    let c = create(
        &app,
        json!({"content": "click me", "burn_after_read": true}),
    )
    .await
    .json();
    let id = c["id"].as_str().unwrap();
    let confirm = get(&app, &format!("/p/{id}"), None).await;
    assert_eq!(confirm.status, StatusCode::OK);
    assert!(confirm.body.contains("Show and destroy"));
    assert!(!confirm.body.contains("click me"));
    let shown = send(&app, form(&format!("/p/{id}"), "")).await;
    assert_eq!(shown.status, StatusCode::OK);
    assert!(shown.body.contains("click me"));
    assert!(shown.body.contains("burned-notice"));
    assert_eq!(
        get(&app, &format!("/p/{id}"), None).await.status,
        StatusCode::GONE
    );
}

#[tokio::test]
async fn password_protected() {
    let Some((app, _)) = setup().await else {
        return;
    };
    let c = create(
        &app,
        json!({"content": "hidden", "password": "hunter2", "visibility": "public"}),
    )
    .await
    .json();
    assert_eq!(c["password_protected"], true);
    let id = c["id"].as_str().unwrap();
    let api = format!("/api/pastes/{id}");
    let none = get(&app, &api, None).await;
    assert_eq!(none.status, StatusCode::UNAUTHORIZED);
    assert_eq!(none.json()["error"], "password_required");
    let wrong = get(&app, &api, Some("hunter3")).await;
    assert_eq!(wrong.status, StatusCode::FORBIDDEN);
    assert_eq!(wrong.json()["error"], "wrong_password");
    let right = get(&app, &api, Some("hunter2")).await;
    assert_eq!(right.status, StatusCode::OK);
    assert_eq!(right.json()["content"], "hidden");
    assert_eq!(
        get(&app, &format!("/raw/{id}"), Some("hunter2")).await.body,
        "hidden"
    );

    let page = get(&app, &format!("/p/{id}"), None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Password required"));
    assert!(!page.body.contains("hidden</span>"));
    let bad = send(&app, form(&format!("/p/{id}"), "password=nope")).await;
    assert_eq!(bad.status, StatusCode::FORBIDDEN);
    assert!(bad.body.contains("Wrong password"));
    let good = send(&app, form(&format!("/p/{id}"), "password=hunter2")).await;
    assert_eq!(good.status, StatusCode::OK);
    assert!(good.body.contains("hidden"));

    // Never listed, even though it asked to be public.
    let home = get(&app, "/", None).await;
    assert!(!home.body.contains(&format!("/p/{id}")));
}

#[tokio::test]
async fn validation_errors() {
    let Some((app, _)) = setup().await else {
        return;
    };
    let big = "a".repeat(512 * 1024 + 1);
    let r = create(&app, json!({"content": big})).await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(r.json()["error"], "payload_too_large");
    let exact = create(&app, json!({"content": "b".repeat(512 * 1024)})).await;
    assert_eq!(exact.status, StatusCode::CREATED);

    let r = create(&app, json!({"content": "x", "expires_in": "2d"})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json()["field"], "expires_in");
    let r = create(&app, json!({"content": "   "})).await;
    assert_eq!(r.json()["field"], "content");
    let r = create(&app, json!({"content": "x", "colour": "red"})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = send(
        &app,
        Request::post("/api/pastes")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{not json"))
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json()["error"], "validation");

    // Bodies over the 2 MiB transport limit are cut off before the handler.
    let huge = "c".repeat(3 * 1024 * 1024);
    let r = create(&app, json!({"content": huge})).await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);

    assert_eq!(
        get(&app, "/api/pastes/short", None).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&app, "/p/ZZZZZZZZZZ", None).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&app, "/api/nothing", None).await.json()["error"],
        "not_found"
    );
}

#[tokio::test]
async fn html_form_flow() {
    let Some((app, _)) = setup().await else {
        return;
    };
    let home = get(&app, "/", None).await;
    assert_eq!(home.status, StatusCode::OK);
    assert!(home.body.contains("Create paste"));

    let r = send(
        &app,
        form(
            "/",
            "title=Form+paste&language=python&expires_in=1w&visibility=public&content=print(1)%0D%0Aprint(2)",
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    assert!(r.body.contains("Paste created"));
    let id = r
        .body
        .split("/p/")
        .nth(1)
        .map(|s| s[..10].to_string())
        .expect("link in page");
    let raw = get(&app, &format!("/raw/{id}"), None).await;
    assert_eq!(raw.body, "print(1)\nprint(2)", "CRLF normalised");
    let home = get(&app, "/", None).await;
    assert!(
        home.body.contains(&format!("/p/{id}")),
        "public paste listed"
    );

    let bad = send(&app, form("/", "title=x&content=")).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert!(bad.body.contains("Content must not be empty"));
    assert!(bad.body.contains("value=\"x\""), "values are kept");

    let del = send(&app, form(&format!("/p/{id}/delete"), "token=wrong")).await;
    assert_eq!(del.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn expiry_and_sweeper() {
    let Some((app, pool)) = setup().await else {
        return;
    };
    let c = create(
        &app,
        json!({"content": "short lived", "expires_in": "10m", "password": "pw"}),
    )
    .await
    .json();
    let id = c["id"].as_str().unwrap();
    sqlx::query("UPDATE pastes SET expires_at = now() - interval '1 second' WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let r = get(&app, &format!("/api/pastes/{id}"), Some("pw")).await;
    assert_eq!(r.status, StatusCode::GONE);
    assert!(r.json()["message"].as_str().unwrap().contains("expired"));

    let stats = store::sweep(&pool).await.unwrap();
    assert!(stats.scrubbed >= 1);
    let (content, hash): (String, Option<String>) =
        sqlx::query_as("SELECT content, password_hash FROM pastes WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(content, "");
    assert_eq!(hash, None);
    assert_eq!(
        get(&app, &format!("/raw/{id}"), None).await.status,
        StatusCode::GONE
    );

    sqlx::query("UPDATE pastes SET expires_at = now() - interval '8 days' WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(store::sweep(&pool).await.unwrap().deleted >= 1);
    assert_eq!(
        get(&app, &format!("/raw/{id}"), None).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn creation_is_rate_limited() {
    let Some((app, _)) = setup_with(2).await else {
        return;
    };
    for _ in 0..2 {
        assert_eq!(
            create(&app, json!({"content": "x"})).await.status,
            StatusCode::CREATED
        );
    }
    let r = create(&app, json!({"content": "x"})).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(r.json()["error"], "rate_limited");
    let retry: u64 = r.headers[header::RETRY_AFTER]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=30).contains(&retry));
}

#[tokio::test]
async fn seed_only_into_empty_table() {
    let Some((_, pool)) = setup().await else {
        return;
    };
    // The shared test database already has rows from other tests (or from an earlier seed).
    create_one(&pool).await;
    assert_eq!(store::seed_demo(&pool).await.unwrap(), 0);
}

async fn create_one(pool: &PgPool) {
    let p = pastebin::paste::validate(pastebin::paste::CreateInput {
        content: "x".into(),
        ..Default::default()
    })
    .unwrap();
    store::insert(pool, &p, None).await.unwrap();
}
