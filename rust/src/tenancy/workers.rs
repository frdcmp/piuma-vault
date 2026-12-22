//! A worker's loop, once per tenant: [`supervise`] starts it for every active tenant, for a new
//! one within a round, and stops it for one suspended or deleted.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::task::{spawn_local, JoinHandle, LocalSet};

use super::{Tenant, TenantId, Tenants};

/// How often the registry is read for tenants that came or went.
const ROUND: Duration = Duration::from_secs(30);

/// Runs `run(tenant)` for each active tenant, on this thread (a `LocalSet`: Pigeon's and the
/// cron's work isn't `Send`). Never returns. A loop that ends is started again the next round.
pub async fn supervise<F, Fut>(tenants: Tenants, worker: &'static str, run: F)
where
    F: Fn(Arc<Tenant>) -> Fut + 'static,
    Fut: Future<Output = ()> + 'static,
{
    LocalSet::new()
        .run_until(async move {
            let mut running: HashMap<TenantId, JoinHandle<()>> = HashMap::new();
            loop {
                match tenants.active().await {
                    Ok(rows) => {
                        let ids: HashSet<TenantId> = rows.iter().filter_map(|r| TenantId::parse(&r.id)).collect();
                        running.retain(|id, h| {
                            if !ids.contains(id) {
                                h.abort();
                                log::info!("{worker}: {id} stopped (no longer active)");
                                false
                            } else if h.is_finished() {
                                log::warn!("{worker}: {id}'s loop ended; starting it again");
                                false
                            } else {
                                true
                            }
                        });
                        for id in ids {
                            if running.contains_key(&id) {
                                continue;
                            }
                            match tenants.get(&id).await {
                                Ok(t) => {
                                    log::info!("{worker}: {id} started");
                                    running.insert(id, spawn_local(run(t)));
                                }
                                Err(e) => log::warn!("{worker}: {id} not started: {e}"),
                            }
                        }
                    }
                    Err(e) => log::warn!("{worker}: the registry can't be read: {e}"),
                }
                tokio::time::sleep(ROUND).await;
            }
        })
        .await
}
