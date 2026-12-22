//! What Pigeon's handlers, workers and connectors share: the pool, the settings, the
//! connectors. One per tenant's database in each process (`shared`): the backend's, or the
//! pigeon-worker's.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use super::ai::jev::Jev;
use super::config::Config;
use super::connectors::{self, Connector};
use crate::db::db::DbPool;

pub struct State {
    pub pool: DbPool,
    pub cfg: Config,
    pub connectors: Vec<Arc<dyn Connector>>,
}

pub type AppState = Arc<State>;

static SHARED: OnceLock<Mutex<HashMap<String, AppState>>> = OnceLock::new();

/// The state for a tenant's database, made on first use from the environment: one per database
/// in this process, so each tenant's connectors and pool are its own.
pub fn shared(pool: &DbPool) -> AppState {
    let db = pool.connect_options().get_database().unwrap_or_default().to_string();
    SHARED
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap()
        .entry(db)
        .or_insert_with(|| {
            let cfg = Config::from_env();
            Arc::new(State { connectors: connectors::all(), pool: pool.clone(), cfg })
        })
        .clone()
}

impl State {
    /// The person's Jev (`ai::jev::Jev::of`).
    pub async fn jev(&self) -> anyhow::Result<Option<Jev>> {
        Jev::of(&self.pool).await
    }

    /// Whose vault: the tenant its database is (`vault_<tenant id>`).
    pub fn tenant(&self) -> crate::tenancy::TenantId {
        crate::tenancy::of_pool(&self.pool).expect("a tenant's pool")
    }
}

impl crate::tenancy::TenantLocal for AppState {
    fn make(t: &Arc<crate::tenancy::Tenant>) -> Self {
        shared(&t.pool)
    }
}
