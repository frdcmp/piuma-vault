//! A vault per person. One address serves everyone; each person who signs in has a **tenant**: their
//! own Postgres database, owned by their own role, on the same server. The tables inside are the
//! vault's usual ones (`db::db_init`), so the queries don't know about tenants: what changes is
//! which pool they're given.
//!
//! - **The registry** (`vault_registry`, [`registry`]): one row per tenant (its id, the admin
//!   account it belongs to, its status) and the lookups that come before a tenant is known: an API
//!   key, a public share's slug, a channel account (an Instagram account id) → its tenant.
//! - **Names**: a tenant id is `t_` + the first 12 hex digits of the admin account's id
//!   ([`TenantId::for_admin_user`]); its database and its role are both `vault_` + that id. Never a
//!   name or an email: they change, and they'd be personal data in backups and logs.
//! - **Isolation**: a tenant's pool connects as its own role, and only that role may connect to its
//!   database (`REVOKE ALL … FROM PUBLIC`): a bug can't read another person's vault, Postgres
//!   refuses. A role's password isn't stored anywhere: it's an HMAC of the tenant id under
//!   `VAULT_TENANT_SECRET`.
//! - **The rule**: every way in resolves to a tenant first (a sign-in's `tid`, an API key, an MCP
//!   sign-in, a share's slug, a webhook's account, a worker's loop) and refuses what it can't map.
//!   There is no default database.
//!
//! A request reaches its tenant through the extractors in [`extract`] ([`Db`] for the pool,
//! [`Local`] for what each tenant keeps in memory: the live-update buses, Pigeon's state); a
//! worker through [`workers::supervise`], which runs its loop once per active tenant.

pub mod extract;
mod locals;
pub mod registry;
pub mod workers;

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{Connection, Executor, PgConnection};
use tokio::sync::RwLock;

use crate::db::db::DbPool;
pub use extract::{Db, Local, TenantFrom, TenantLocal};
pub use registry::TenantRow;

/// How long a tenant's status is trusted before the registry is read again (a suspended person
/// stops within this).
const RECHECK: Duration = Duration::from_secs(60);

/// A tenant's id: `t_` + 12 lowercase hex digits.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TenantId(String);

impl TenantId {
    /// The tenant of an admin account: `t_` + the first 12 hex digits of its id (a UUID); an id
    /// that isn't one (the admin's dev people, `dev-owner`) by the first 12 of its SHA-256.
    pub fn for_admin_user(admin_user_id: &str) -> Option<TenantId> {
        if admin_user_id.trim().is_empty() {
            return None;
        }
        let hex: String = admin_user_id.chars().filter(|c| *c != '-').map(|c| c.to_ascii_lowercase()).collect();
        let hex = if uuid::Uuid::parse_str(admin_user_id).is_ok() {
            hex
        } else {
            use sha2::Digest;
            hex::encode(Sha256::digest(admin_user_id.as_bytes()))
        };
        Some(TenantId(format!("t_{}", &hex[..12])))
    }

    pub fn parse(s: &str) -> Option<TenantId> {
        let rest = s.strip_prefix("t_")?;
        (rest.len() == 12 && rest.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))).then(|| TenantId(s.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Its database, and its role: the same name.
    pub fn db_name(&self) -> String {
        format!("vault_{}", self.0)
    }
}

impl TryFrom<String> for TenantId {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        TenantId::parse(&s).ok_or_else(|| format!("not a tenant id: {s}"))
    }
}

impl From<TenantId> for String {
    fn from(t: TenantId) -> String {
        t.0
    }
}

impl std::fmt::Display for TenantId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug)]
pub enum TenantError {
    /// No tenant by that id.
    Unknown,
    /// Suspended or deleted.
    NotActive(String),
    Db(sqlx::Error),
    Other(String),
}

impl std::fmt::Display for TenantError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TenantError::Unknown => f.write_str("no such vault"),
            TenantError::NotActive(s) => write!(f, "this vault is {s}"),
            TenantError::Db(e) => write!(f, "the vault's database: {e}"),
            TenantError::Other(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for TenantError {}

impl From<sqlx::Error> for TenantError {
    fn from(e: sqlx::Error) -> Self {
        TenantError::Db(e)
    }
}

/// The Postgres server the tenants live on, and the account that makes them (it needs CREATEDB
/// and CREATEROLE, and creates the extensions, so in practice the server's superuser).
#[derive(Clone)]
struct Server {
    host: String,
    port: u16,
    user: String,
    password: String,
    registry_db: String,
    secret: Vec<u8>,
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

impl Server {
    fn from_env() -> Result<Server, TenantError> {
        let need = |k: &str| env(k).ok_or_else(|| TenantError::Other(format!("{k} is not set")));
        let secret = need("VAULT_TENANT_SECRET")?;
        if secret.len() < 32 {
            return Err(TenantError::Other("VAULT_TENANT_SECRET: at least 32 characters".into()));
        }
        Ok(Server {
            host: need("DB_HOST")?,
            port: need("DB_PORT")?.parse().map_err(|_| TenantError::Other("DB_PORT: not a port".into()))?,
            user: need("DB_USER")?,
            password: need("DB_PASSWORD")?,
            registry_db: env("VAULT_REGISTRY_DB").unwrap_or_else(|| "vault_registry".into()),
            secret: secret.into_bytes(),
        })
    }

    /// As the server's own account, on a database.
    fn admin(&self, db: &str) -> PgConnectOptions {
        PgConnectOptions::new().host(&self.host).port(self.port).username(&self.user).password(&self.password).database(db)
    }

    /// As a tenant's role, on its database.
    fn tenant(&self, id: &TenantId) -> PgConnectOptions {
        let name = id.db_name();
        PgConnectOptions::new().host(&self.host).port(self.port).username(&name).password(&self.role_password(id)).database(&name)
    }

    /// A tenant role's password: never stored, made again from the secret when needed.
    fn role_password(&self, id: &TenantId) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret).expect("hmac takes any key");
        mac.update(b"vault-tenant-role:");
        mac.update(id.as_str().as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }
}

/// The tenant a pool is for: its database is `vault_<tenant id>`. What code that has only a pool
/// (Pigeon, the agents) says when it tells another process whose work it is.
pub fn of_pool(pool: &DbPool) -> Option<TenantId> {
    let db = pool.connect_options().get_database().unwrap_or_default().to_string();
    TenantId::parse(db.strip_prefix("vault_")?)
}

/// The header that says which vault a call between the vault's own processes is for.
pub const HEADER: &str = "x-vault-tenant";

/// A tenant whose database is open: its pool, and what this process keeps for it in memory.
pub struct Tenant {
    pub id: TenantId,
    /// The vault's own user id inside its database (`db_users.id`): what every row's `user_id` is.
    pub vault_user_id: String,
    pub pool: DbPool,
    locals: Mutex<HashMap<TypeId, Box<dyn Any + Send + Sync>>>,
    checked: Mutex<Instant>,
}

impl Tenant {
    /// What this tenant keeps of `T` in this process, made the first time it's asked for.
    pub fn local<T: TenantLocal>(self: &Arc<Self>) -> T {
        if let Some(v) = self.locals.lock().unwrap().get(&TypeId::of::<T>()) {
            return v.downcast_ref::<T>().expect("keyed by its type").clone();
        }
        // made outside the lock: making one may ask for another
        let made = T::make(self);
        self.locals.lock().unwrap().entry(TypeId::of::<T>()).or_insert_with(|| Box::new(made)).downcast_ref::<T>().expect("keyed by its type").clone()
    }
}

static GLOBAL: std::sync::OnceLock<Tenants> = std::sync::OnceLock::new();

/// This process's tenants, for code that has a tenant's state but not the request (a connector
/// claiming its account in the registry). Set when they're opened.
pub fn global() -> Option<&'static Tenants> {
    GLOBAL.get()
}

/// Every tenant: the registry, and the databases open in this process. Cheap to clone.
#[derive(Clone)]
pub struct Tenants(Arc<Inner>);

struct Inner {
    server: Server,
    registry: DbPool,
    open: RwLock<HashMap<TenantId, Arc<Tenant>>>,
    pool_max: u32,
}

impl Tenants {
    /// A media link's signature: whoever holds the link may fetch that file of that vault until
    /// `exp` (unix seconds). 16 bytes of an HMAC under the server's secret, in hex.
    pub fn media_sig(&self, id: &TenantId, key: &str, exp: i64) -> String {
        hex::encode(&self.media_mac(id, key, exp).finalize().into_bytes()[..16])
    }

    /// Whether `sig` is `media_sig`'s for that file and time (compared in constant time).
    pub fn media_sig_ok(&self, id: &TenantId, key: &str, exp: i64, sig: &str) -> bool {
        let Ok(sig) = hex::decode(sig) else { return false };
        sig.len() == 16 && self.media_mac(id, key, exp).verify_truncated_left(&sig).is_ok()
    }

    fn media_mac(&self, id: &TenantId, key: &str, exp: i64) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.0.server.secret).expect("hmac takes any key");
        mac.update(b"vault-media:");
        mac.update(id.as_str().as_bytes());
        mac.update(b"\n");
        mac.update(key.as_bytes());
        mac.update(b"\n");
        mac.update(exp.to_string().as_bytes());
        mac
    }

    /// The backend's: makes the registry's database and tables when they aren't there yet.
    pub async fn start() -> Result<Tenants, TenantError> {
        let server = Server::from_env()?;
        let mut conn = PgConnection::connect_with(&server.admin("postgres")).await?;
        let exists: Option<(i32,)> =
            sqlx::query_as("SELECT 1 FROM pg_database WHERE datname = $1").bind(&server.registry_db).fetch_optional(&mut conn).await?;
        if exists.is_none() {
            conn.execute(format!("CREATE DATABASE {}", quote_ident(&server.registry_db)?).as_str()).await?;
            log::info!("tenancy: made the registry, {}", server.registry_db);
        }
        // only the server's account opens the registry: never a tenant's role
        conn.execute(format!("REVOKE ALL ON DATABASE {} FROM PUBLIC", quote_ident(&server.registry_db)?).as_str()).await?;
        conn.close().await?;
        let t = Tenants::open(server, 10).await?;
        registry::init(&t.0.registry).await?;
        Ok(t)
    }

    /// A worker's: the registry must be there already (the backend makes it).
    pub async fn connect() -> Result<Tenants, TenantError> {
        Tenants::open(Server::from_env()?, 3).await
    }

    async fn open(server: Server, pool_max: u32) -> Result<Tenants, TenantError> {
        let registry = PgPoolOptions::new()
            .max_connections(5)
            .min_connections(1)
            .acquire_timeout(Duration::from_secs(30))
            .connect_with(server.admin(&server.registry_db))
            .await?;
        let t = Tenants(Arc::new(Inner { server, registry, open: RwLock::new(HashMap::new()), pool_max }));
        let _ = GLOBAL.set(t.clone());
        Ok(t)
    }

    pub fn registry(&self) -> &DbPool {
        &self.0.registry
    }

    /// An active tenant, its database open.
    pub async fn get(&self, id: &TenantId) -> Result<Arc<Tenant>, TenantError> {
        if let Some(t) = self.0.open.read().await.get(id).cloned() {
            if t.checked.lock().unwrap().elapsed() < RECHECK {
                return Ok(t);
            }
            match registry::get(&self.0.registry, id).await? {
                Some(row) if row.status == "active" => {
                    *t.checked.lock().unwrap() = Instant::now();
                    return Ok(t);
                }
                other => {
                    self.0.open.write().await.remove(id);
                    return Err(other.map(|r| TenantError::NotActive(r.status)).unwrap_or(TenantError::Unknown));
                }
            }
        }
        let row = registry::get(&self.0.registry, id).await?.ok_or(TenantError::Unknown)?;
        if row.status != "active" {
            return Err(TenantError::NotActive(row.status));
        }
        let mut open = self.0.open.write().await;
        if let Some(t) = open.get(id) {
            return Ok(t.clone());
        }
        let pool = PgPoolOptions::new()
            .max_connections(self.0.pool_max)
            .min_connections(0)
            .acquire_timeout(Duration::from_secs(30))
            .idle_timeout(Duration::from_secs(300))
            .max_lifetime(Duration::from_secs(1800))
            .connect_lazy_with(self.0.server.tenant(id));
        let t = Arc::new(Tenant {
            id: id.clone(),
            vault_user_id: row.vault_user_id,
            pool,
            locals: Mutex::new(HashMap::new()),
            checked: Mutex::new(Instant::now()),
        });
        open.insert(id.clone(), t.clone());
        Ok(t)
    }

    /// The tenants that are on, oldest first.
    pub async fn active(&self) -> Result<Vec<TenantRow>, TenantError> {
        Ok(registry::active(&self.0.registry).await?)
    }

    /// Makes a tenant: its row, its role, its database (closed to everyone else), the extensions,
    /// the tables, the vault's own user, the seeds. `vault_user_id` is the id its rows will carry
    /// (a new tenant's: its admin account's id).
    pub async fn create(&self, admin_user_id: &str, email: &str, name: Option<&str>, vault_user_id: &str) -> Result<TenantRow, TenantError> {
        let id = TenantId::for_admin_user(admin_user_id).ok_or_else(|| TenantError::Other(format!("not an account id: {admin_user_id}")))?;
        let db = id.db_name();
        let server = &self.0.server;
        let row = registry::insert(&self.0.registry, &id, admin_user_id, vault_user_id, email, name).await?;

        let mut conn = PgConnection::connect_with(&server.admin("postgres")).await?;
        let role = quote_ident(&db)?;
        let has_role: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM pg_roles WHERE rolname = $1").bind(&db).fetch_optional(&mut conn).await?;
        // the password is hex: nothing in it needs quoting
        let password = server.role_password(&id);
        if has_role.is_none() {
            conn.execute(format!("CREATE ROLE {role} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE PASSWORD '{password}'").as_str()).await?;
        } else {
            conn.execute(format!("ALTER ROLE {role} LOGIN PASSWORD '{password}'").as_str()).await?;
        }
        let has_db: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM pg_database WHERE datname = $1").bind(&db).fetch_optional(&mut conn).await?;
        if has_db.is_none() {
            conn.execute(format!("CREATE DATABASE {role} OWNER {role}").as_str()).await?;
        }
        conn.execute(format!("REVOKE ALL ON DATABASE {role} FROM PUBLIC").as_str()).await?;
        conn.execute(format!("GRANT CONNECT, TEMPORARY ON DATABASE {role} TO {role}").as_str()).await?;
        conn.close().await?;

        self.prepare(&row).await?;
        let t = self.get(&id).await?;
        add_vault_user(&t.pool, vault_user_id, email, name).await?;
        log::info!("tenancy: made {id}");
        Ok(row)
    }

    /// Brings a tenant's database up to the vault's schema: the extensions (as the server's
    /// account), then the tables and the seeds (as the tenant's role, which owns them). At its
    /// making and at every start of the backend.
    pub async fn prepare(&self, row: &TenantRow) -> Result<(), TenantError> {
        let id = TenantId::parse(&row.id).ok_or_else(|| TenantError::Other(format!("not a tenant id: {}", row.id)))?;
        let mut conn = PgConnection::connect_with(&self.0.server.admin(&id.db_name())).await?;
        for ext in ["\"uuid-ossp\"", "vector", "pg_trgm"] {
            conn.execute(format!("CREATE EXTENSION IF NOT EXISTS {ext}").as_str()).await?;
        }
        conn.close().await?;
        let t = self.get(&id).await?;
        crate::db::db_init::init_db(&t.pool).await?;
        crate::apps::agents::seed::seed_defaults(&t.pool).await;
        crate::apps::sprites::seed::seed_builtins(&t.pool).await;
        self.sync_lookups(&t).await?;
        Ok(())
    }

    /// The registry's lookups for what the tenant's database holds: its API keys, its share
    /// slugs, its Instagram accounts. Made as each one is; made again here so a database brought in whole (the move of
    /// a vault into its tenant) is found by them too.
    async fn sync_lookups(&self, t: &Tenant) -> Result<(), TenantError> {
        let sets: [(&str, &str); 4] = [
            ("key", "SELECT key_hash FROM api_keys"),
            ("share", "SELECT slug FROM note_shares"),
            (crate::apps::storage_shares::routes::KIND, "SELECT slug FROM db_folder_shares"),
            (
                "account:instagram",
                "SELECT settings->>'ig_user_id' FROM db_pigeon_connections WHERE connector = 'instagram' AND status <> 'disconnected' AND settings ? 'ig_user_id'",
            ),
        ];
        for (kind, sql) in sets {
            let values: Vec<(String,)> = sqlx::query_as(sql).fetch_all(&t.pool).await?;
            for (value,) in values {
                if let Err(e) = registry::add_lookup(&self.0.registry, kind, &value, &t.id).await {
                    log::error!("tenancy: {}'s {kind} not in the registry: {e}", t.id);
                }
            }
        }
        Ok(())
    }

    /// Nobody gets in (its database is kept): when the person loses the vault's permission.
    pub async fn suspend(&self, id: &TenantId) -> Result<(), TenantError> {
        registry::set_status(&self.0.registry, id, "suspended").await?;
        self.0.open.write().await.remove(id);
        Ok(())
    }

    pub async fn resume(&self, id: &TenantId) -> Result<(), TenantError> {
        registry::set_status(&self.0.registry, id, "active").await?;
        Ok(())
    }

    /// For good: its database and its role are dropped; the registry keeps the row, marked
    /// deleted, with the date.
    pub async fn delete(&self, id: &TenantId) -> Result<(), TenantError> {
        registry::set_status(&self.0.registry, id, "deleted").await?;
        if let Some(t) = self.0.open.write().await.remove(id) {
            t.pool.close().await;
        }
        let role = quote_ident(&id.db_name())?;
        let mut conn = PgConnection::connect_with(&self.0.server.admin("postgres")).await?;
        conn.execute(format!("DROP DATABASE IF EXISTS {role} WITH (FORCE)").as_str()).await?;
        conn.execute(format!("DROP ROLE IF EXISTS {role}").as_str()).await?;
        conn.close().await?;
        registry::forget_lookups(&self.0.registry, id).await?;
        log::info!("tenancy: deleted {id}");
        Ok(())
    }

    // ── the lookups that come before a tenant is known ──

    pub async fn by_admin_user(&self, admin_user_id: &str) -> Result<Option<TenantRow>, TenantError> {
        Ok(registry::by_admin_user(&self.0.registry, admin_user_id).await?)
    }

    pub async fn by_key(&self, key_hash: &str) -> Result<Option<TenantId>, TenantError> {
        Ok(registry::lookup(&self.0.registry, "key", key_hash).await?)
    }

    pub async fn by_lookup(&self, kind: &str, value: &str) -> Result<Option<TenantId>, TenantError> {
        Ok(registry::lookup(&self.0.registry, kind, value).await?)
    }

    pub async fn add_lookup(&self, id: &TenantId, kind: &str, value: &str) -> Result<(), TenantError> {
        Ok(registry::add_lookup(&self.0.registry, kind, value, id).await?)
    }

    pub async fn forget_lookup(&self, kind: &str, value: &str) -> Result<(), TenantError> {
        Ok(registry::forget_lookup(&self.0.registry, kind, value).await?)
    }

    pub async fn by_share(&self, slug: &str) -> Result<Option<TenantId>, TenantError> {
        Ok(registry::lookup(&self.0.registry, "share", slug).await?)
    }

    /// A channel's account (`instagram`, its account id) → the tenant that connected it.
    pub async fn by_account(&self, channel: &str, account: &str) -> Result<Option<TenantId>, TenantError> {
        Ok(registry::lookup(&self.0.registry, &format!("account:{channel}"), account).await?)
    }

    pub async fn add_key(&self, id: &TenantId, key_hash: &str) -> Result<(), TenantError> {
        Ok(registry::add_lookup(&self.0.registry, "key", key_hash, id).await?)
    }

    pub async fn forget_key(&self, key_hash: &str) -> Result<(), TenantError> {
        Ok(registry::forget_lookup(&self.0.registry, "key", key_hash).await?)
    }

    pub async fn add_share(&self, id: &TenantId, slug: &str) -> Result<(), TenantError> {
        Ok(registry::add_lookup(&self.0.registry, "share", slug, id).await?)
    }

    pub async fn forget_share(&self, slug: &str) -> Result<(), TenantError> {
        Ok(registry::forget_lookup(&self.0.registry, "share", slug).await?)
    }

    pub async fn add_account(&self, id: &TenantId, channel: &str, account: &str) -> Result<(), TenantError> {
        Ok(registry::add_lookup(&self.0.registry, &format!("account:{channel}"), account, id).await?)
    }
}

/// A tenant's vault user: no password (signing in is through the admin), verified, with the
/// name the admin knows.
async fn add_vault_user(pool: &DbPool, id: &str, email: &str, name: Option<&str>) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO db_users (id, email, password_hash, is_verified) VALUES ($1, $2, '!', TRUE) ON CONFLICT (id) DO NOTHING")
        .bind(id)
        .bind(email)
        .execute(pool)
        .await?;
    let (first, last) = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => match n.split_once(' ') {
            Some((f, l)) => (Some(f.to_string()), Some(l.trim().to_string())),
            None => (Some(n.to_string()), None),
        },
        None => (None, None),
    };
    sqlx::query("INSERT INTO db_user_profiles (user_id, first_name, last_name) VALUES ($1, $2, $3) ON CONFLICT (user_id) DO NOTHING")
        .bind(id)
        .bind(first)
        .bind(last)
        .execute(pool)
        .await?;
    Ok(())
}

/// A database or role name, quoted for DDL (which takes no parameters). Only the names this
/// module makes are let through.
fn quote_ident(name: &str) -> Result<String, TenantError> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
        return Err(TenantError::Other(format!("not a name this vault makes: {name}")));
    }
    Ok(format!("\"{name}\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_from_admin_accounts() {
        let id = TenantId::for_admin_user("662B216A-8128-4c3e-9f00-000000000000").unwrap();
        assert_eq!(id.as_str(), "t_662b216a8128");
        assert_eq!(id.db_name(), "vault_t_662b216a8128");
        // not a UUID: by its hash, the same each time
        let dev = TenantId::for_admin_user("dev-owner").unwrap();
        assert_eq!(Some(dev.clone()), TenantId::for_admin_user("dev-owner"));
        assert!(TenantId::parse(dev.as_str()).is_some());
        assert_ne!(dev, TenantId::for_admin_user("dev-member").unwrap());
        assert!(TenantId::for_admin_user("").is_none());
    }

    #[test]
    fn ids_parsed_strictly() {
        assert!(TenantId::parse("t_662b216a8128").is_some());
        for bad in ["t_662B216A8128", "t_662b216a812", "t_662b216a81289", "662b216a8128", "t_662b216a812g", "t_; DROP"] {
            assert!(TenantId::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn names_quoted_only_when_ours() {
        assert_eq!(quote_ident("vault_t_662b216a8128").unwrap(), "\"vault_t_662b216a8128\"");
        assert!(quote_ident("x\"; DROP DATABASE y; --").is_err());
        assert!(quote_ident("Vault").is_err());
    }

    #[test]
    fn role_passwords_differ_per_tenant() {
        let s = Server {
            host: "h".into(),
            port: 5432,
            user: "u".into(),
            password: "p".into(),
            registry_db: "r".into(),
            secret: b"0123456789abcdef0123456789abcdef".to_vec(),
        };
        let a = s.role_password(&TenantId::parse("t_000000000001").unwrap());
        let b = s.role_password(&TenantId::parse("t_000000000002").unwrap());
        assert_ne!(a, b);
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
