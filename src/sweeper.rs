//! Background expiry sweeper: a Tokio interval task that stops when the shutdown channel fires.

use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::ratelimit::Limiters;
use crate::store;

pub fn spawn(
    pool: PgPool,
    limiters: Arc<Limiters>,
    every: Duration,
    mut shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                _ = shutdown.changed() => break,
            }
            match store::sweep(&pool).await {
                Ok(s) if s.scrubbed > 0 || s.deleted > 0 => {
                    tracing::info!(scrubbed = s.scrubbed, deleted = s.deleted, "expiry sweep");
                }
                Ok(_) => {}
                Err(e) => tracing::error!(error = %e, "expiry sweep failed"),
            }
            limiters.prune();
        }
        tracing::info!("expiry sweeper stopped");
    })
}
