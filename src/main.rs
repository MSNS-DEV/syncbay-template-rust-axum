use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use pastebin::ratelimit::Limiters;
use pastebin::{AppState, Config, router, store, sweeper};
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

/// In-flight requests get this long to finish after SIGTERM/SIGINT.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(10);

fn main() -> ExitCode {
    if std::env::args().any(|a| a == "--healthcheck" || a == "-healthcheck") {
        return healthcheck();
    }
    let cfg = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("configuration error: {e}");
            return ExitCode::from(2);
        }
    };
    init_logging(&cfg.log_level);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");
    match rt.block_on(run(cfg)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "fatal");
            ExitCode::FAILURE
        }
    }
}

fn init_logging(level: &str) {
    let filter = EnvFilter::try_new(format!("{level},sqlx=warn,tower_http=warn"))
        .unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn,tower_http=warn"));
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(filter)
        .with_current_span(true)
        .with_span_list(false)
        .flatten_event(true)
        .with_target(false)
        .init();
}

async fn run(cfg: Config) -> Result<(), Box<dyn std::error::Error>> {
    let pool = store::connect_with_retry(&cfg.database_url, cfg.database_pool_size, 30).await?;
    store::migrate(&pool).await?;
    tracing::info!("migrations applied");
    if cfg.seed_demo_data {
        let n = store::seed_demo(&pool).await?;
        if n > 0 {
            tracing::info!(pastes = n, "seeded demo data");
        }
    }

    let limiters = Arc::new(Limiters::new(cfg.rate_limit_per_minute));
    let (stop_tx, stop_rx) = watch::channel(false);
    let sweeper = sweeper::spawn(
        pool.clone(),
        limiters.clone(),
        Duration::from_secs(cfg.sweep_interval_secs),
        stop_rx.clone(),
    );

    let addr = SocketAddr::from(([0, 0, 0, 0], cfg.port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "listening");
    let app = router(AppState::new(pool.clone(), cfg, limiters));

    let mut serve_rx = stop_rx.clone();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            let _ = serve_rx.changed().await;
        })
        .await
    });

    shutdown_signal().await;
    tracing::info!("shutdown requested, draining in-flight requests");
    let _ = stop_tx.send(true);
    match tokio::time::timeout(SHUTDOWN_GRACE, server).await {
        Ok(Ok(Ok(()))) => {}
        Ok(Ok(Err(e))) => tracing::error!(error = %e, "server error"),
        Ok(Err(e)) => tracing::error!(error = %e, "server task failed"),
        Err(_) => tracing::warn!("grace period elapsed, closing remaining connections"),
    }
    let _ = sweeper.await;
    pool.close().await;
    tracing::info!("shutdown complete");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

/// `server --healthcheck`: GET http://127.0.0.1:$PORT/health, exit 0 on 200. Used by the Docker
/// HEALTHCHECK, since the scratch image has no shell or wget.
fn healthcheck() -> ExitCode {
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let probe = || -> std::io::Result<bool> {
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(3))?;
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        s.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
        let mut buf = [0u8; 32];
        let n = s.read(&mut buf)?;
        Ok(buf[..n].starts_with(b"HTTP/1.1 200"))
    };
    match probe() {
        Ok(true) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}
