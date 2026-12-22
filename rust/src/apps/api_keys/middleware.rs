use super::models::ApiKeyRow;
use crate::apps::auth::models::AuthenticatedUser;
use crate::db::db::DbPool;
use crate::tenancy::{self, TenantId};
use actix_web::{Error, HttpMessage, HttpRequest};
use sha2::{Digest, Sha256};

/// Compute SHA-256 hex digest of a raw API key string.
pub fn hash_api_key(raw_key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw_key.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Look up an API key by its hash in the database.
/// Returns the full row if found and active (and not expired).
pub async fn lookup_api_key(
    pool: &DbPool,
    key_hash: &str,
) -> Result<Option<ApiKeyRow>, Error> {
    let row = sqlx::query_as::<_, ApiKeyRow>(
        "SELECT id, name, key_prefix, key_hash, permissions, created_by, is_active, last_used_at, expires_at, created_at, updated_at \
         FROM api_keys WHERE key_hash = $1 AND is_active = TRUE"
    )
    .bind(key_hash)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        log::error!("Database error looking up API key: {:?}", e);
        actix_web::error::ErrorUnauthorized("Authentication error")
    })?;

    // Check expiration
    if let Some(ref row_data) = row {
        if let Some(expires) = row_data.expires_at {
            if expires < chrono::Utc::now() {
                return Ok(None); // Expired
            }
        }
    }

    Ok(row)
}

/// Update last_used_at for an API key (fire-and-forget).
pub async fn touch_api_key(pool: &DbPool, key_id: &uuid::Uuid) {
    let _ = sqlx::query("UPDATE api_keys SET last_used_at = NOW() WHERE id = $1")
        .bind(key_id)
        .execute(pool)
        .await;
}

/// Extractor that tries JWT Bearer auth first, then falls back to x-api-key header.
/// This allows all existing handlers to accept both auth methods transparently.
///
/// Either way the caller comes with its tenant: a token's `tid` (a token without one is refused),
/// or the tenant the registry has the key under, whose database then holds the key itself. The
/// caller, and for a key its tenant, are kept on the request, so a handler's other extractors
/// (`tenancy::Db`) don't look them up again.
impl actix_web::FromRequest for AuthenticatedUser {
    type Error = actix_web::Error;
    type Future = std::pin::Pin<Box<dyn std::future::Future<Output = Result<Self, Self::Error>>>>;

    fn from_request(req: &HttpRequest, _payload: &mut actix_web::dev::Payload) -> Self::Future {
        let req = req.clone();
        Box::pin(async move {
            if let Some(user) = req.extensions().get::<AuthenticatedUser>().cloned() {
                return Ok(user);
            }
            let user = authenticate(&req).await?;
            req.extensions_mut().insert(user.clone());
            Ok(user)
        })
    }
}

async fn authenticate(req: &HttpRequest) -> Result<AuthenticatedUser, Error> {
    // 1) Try JWT Bearer token first
    if let Some(token) = req
        .headers()
        .get("Authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")))
    {
        let claims = crate::apps::auth::middleware::Auth::validate_token(token)?;
        if claims.token_type != "access" {
            return Err(actix_web::error::ErrorUnauthorized("Invalid token type"));
        }
        let tenant = claims
            .tid
            .as_deref()
            .and_then(TenantId::parse)
            .ok_or_else(|| actix_web::error::ErrorUnauthorized("Sign in again"))?;
        return Ok(AuthenticatedUser {
            user_id: claims.sub,
            email: claims.email.unwrap_or_default(),
            first_name: claims.first_name,
            last_name: claims.last_name,
            permissions: claims.permissions,
            groups: claims.groups,
            via_api_key: false,
            tenant,
        });
    }

    // 2) No JWT — try x-api-key
    if let Some(raw_key) = req.headers().get("x-api-key").and_then(|v| v.to_str().ok()).filter(|k| !k.is_empty()) {
        let invalid = || actix_web::error::ErrorUnauthorized("Invalid or expired API key");
        let key_hash = hash_api_key(raw_key);
        let tenants = tenancy::extract::tenants(req)?;
        let tenant_id = tenants.by_key(&key_hash).await.map_err(tenancy::extract::refused)?.ok_or_else(invalid)?;
        let tenant = tenants.get(&tenant_id).await.map_err(tenancy::extract::refused)?;
        let row = lookup_api_key(&tenant.pool, &key_hash).await?.ok_or_else(invalid)?;
        let (touch_pool, touch_id) = (tenant.pool.clone(), row.id);
        tokio::spawn(async move {
            touch_api_key(&touch_pool, &touch_id).await;
        });
        tenancy::extract::set_tenant(req, tenant);
        return Ok(AuthenticatedUser {
            user_id: row.created_by.clone().unwrap_or_else(|| format!("api-key:{}", row.key_prefix)),
            email: format!("api-key:{}", row.key_prefix),
            first_name: Some("API Key".to_string()),
            last_name: Some(row.name.clone()),
            permissions: row.permissions,
            groups: vec!["api-key".to_string()],
            via_api_key: true,
            tenant: tenant_id,
        });
    }

    // 3) No auth at all
    Err(actix_web::error::ErrorUnauthorized("Authentication required"))
}
