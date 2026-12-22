//! The registry's tables (`vault_registry`): the tenants, and the lookups that find one before
//! it's known. Its own schema of record: created here if missing, like `db_init` for a tenant.

use serde::Serialize;
use sqlx::FromRow;

use super::TenantId;
use crate::db::db::DbPool;

const TABLES: &[&str] = &[
    r#"CREATE TABLE IF NOT EXISTS tenants (
        id TEXT PRIMARY KEY,
        admin_user_id TEXT UNIQUE NOT NULL,
        vault_user_id TEXT NOT NULL,
        email TEXT NOT NULL,
        name TEXT,
        db_name TEXT UNIQUE NOT NULL,
        status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'suspended', 'deleted')),
        switches JSONB NOT NULL DEFAULT '{}'::jsonb,
        created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
        status_at TIMESTAMPTZ
    )"#,
    // kind: `key` (an API key's hash), `share` (a public share's slug), `account:<channel>` (a
    // channel's account id, for its webhooks)
    r#"CREATE TABLE IF NOT EXISTS tenant_lookups (
        kind TEXT NOT NULL,
        value TEXT NOT NULL,
        tenant_id TEXT NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
        created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
        PRIMARY KEY (kind, value)
    )"#,
    "CREATE INDEX IF NOT EXISTS idx_tenant_lookups_tenant ON tenant_lookups (tenant_id)",
    // the phone app's one-time sign-in codes (`auth::frdcmp`): their hash, for two minutes
    r#"CREATE TABLE IF NOT EXISTS app_codes (
        code_sha TEXT PRIMARY KEY,
        tenant_id TEXT NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
        vault_user_id TEXT NOT NULL,
        challenge TEXT NOT NULL,
        expires_at TIMESTAMPTZ NOT NULL
    )"#,
];

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct TenantRow {
    pub id: String,
    pub admin_user_id: String,
    pub vault_user_id: String,
    pub email: String,
    pub name: Option<String>,
    pub db_name: String,
    pub status: String,
    pub switches: serde_json::Value,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

const FIELDS: &str = "id, admin_user_id, vault_user_id, email, name, db_name, status, switches, created_at";

pub async fn init(pool: &DbPool) -> Result<(), sqlx::Error> {
    for sql in TABLES {
        sqlx::query(sql).execute(pool).await?;
    }
    Ok(())
}

pub async fn get(pool: &DbPool, id: &TenantId) -> Result<Option<TenantRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {FIELDS} FROM tenants WHERE id = $1")).bind(id.as_str()).fetch_optional(pool).await
}

pub async fn by_admin_user(pool: &DbPool, admin_user_id: &str) -> Result<Option<TenantRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {FIELDS} FROM tenants WHERE admin_user_id = $1")).bind(admin_user_id).fetch_optional(pool).await
}

pub async fn active(pool: &DbPool) -> Result<Vec<TenantRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {FIELDS} FROM tenants WHERE status = 'active' ORDER BY created_at")).fetch_all(pool).await
}

pub async fn insert(
    pool: &DbPool,
    id: &TenantId,
    admin_user_id: &str,
    vault_user_id: &str,
    email: &str,
    name: Option<&str>,
) -> Result<TenantRow, sqlx::Error> {
    sqlx::query_as(&format!(
        "INSERT INTO tenants (id, admin_user_id, vault_user_id, email, name, db_name) VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (id) DO UPDATE SET email = EXCLUDED.email, name = EXCLUDED.name RETURNING {FIELDS}"
    ))
    .bind(id.as_str())
    .bind(admin_user_id)
    .bind(vault_user_id)
    .bind(email)
    .bind(name)
    .bind(id.db_name())
    .fetch_one(pool)
    .await
}

pub async fn set_status(pool: &DbPool, id: &TenantId, status: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE tenants SET status = $2, status_at = NOW() WHERE id = $1").bind(id.as_str()).bind(status).execute(pool).await?;
    Ok(())
}

pub async fn lookup(pool: &DbPool, kind: &str, value: &str) -> Result<Option<TenantId>, sqlx::Error> {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT tenant_id FROM tenant_lookups WHERE kind = $1 AND value = $2").bind(kind).bind(value).fetch_optional(pool).await?;
    Ok(row.and_then(|(id,)| TenantId::parse(&id)))
}

/// A value names one tenant: adding it again for another is refused (the primary key).
pub async fn add_lookup(pool: &DbPool, kind: &str, value: &str, id: &TenantId) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO tenant_lookups (kind, value, tenant_id) VALUES ($1, $2, $3) ON CONFLICT (kind, value) DO NOTHING")
        .bind(kind)
        .bind(value)
        .bind(id.as_str())
        .execute(pool)
        .await?;
    let owner = lookup(pool, kind, value).await?;
    if owner.as_ref() != Some(id) {
        return Err(sqlx::Error::Protocol(format!("{kind} already belongs to another vault")));
    }
    Ok(())
}

pub async fn forget_lookup(pool: &DbPool, kind: &str, value: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM tenant_lookups WHERE kind = $1 AND value = $2").bind(kind).bind(value).execute(pool).await?;
    Ok(())
}

pub async fn forget_lookups(pool: &DbPool, id: &TenantId) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM tenant_lookups WHERE tenant_id = $1").bind(id.as_str()).execute(pool).await?;
    Ok(())
}

/// A one-time code for the phone app, two minutes; the expired ones go at the same time.
pub async fn put_app_code(pool: &DbPool, code_sha: &str, id: &TenantId, vault_user_id: &str, challenge: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM app_codes WHERE expires_at < NOW()").execute(pool).await?;
    sqlx::query("INSERT INTO app_codes (code_sha, tenant_id, vault_user_id, challenge, expires_at) VALUES ($1, $2, $3, $4, NOW() + INTERVAL '2 minutes')")
        .bind(code_sha)
        .bind(id.as_str())
        .bind(vault_user_id)
        .bind(challenge)
        .execute(pool)
        .await?;
    Ok(())
}

/// A live code, used up: its tenant, its user and its challenge.
pub async fn take_app_code(pool: &DbPool, code_sha: &str) -> Result<Option<(String, String, String)>, sqlx::Error> {
    sqlx::query_as("DELETE FROM app_codes WHERE code_sha = $1 AND expires_at > NOW() RETURNING tenant_id, vault_user_id, challenge")
        .bind(code_sha)
        .fetch_optional(pool)
        .await
}
