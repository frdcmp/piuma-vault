//! The vault's account: its tokens (carrying its tenant), their refresh, `me` and the profile.
//! Signing in is frdcmp's (`frdcmp`): the vault has no passwords of its own.

use actix_web::{web, HttpResponse, Responder};
use chrono::{Duration, Utc};
use jsonwebtoken::{decode, encode, Algorithm, Header, Validation};

use super::access::AccountUser;
use super::keys;
use super::models::{AuthResponse, AuthenticatedUser, Claims, RefreshTokenRequest, UpdateProfileRequest, User};
use crate::db::db::DbPool;
use crate::tenancy::{Db, TenantError, TenantId, Tenants};

// ── JWT helpers using RS256 ──

pub(super) fn generate_tokens(user: &User, tenant: &TenantId) -> Result<(String, String), String> {
    let encoding_key = keys::encoding_key();

    let now = Utc::now();
    let iat = now.timestamp() as usize;

    // Access Token – 15 minutes
    let access_claims = Claims {
        sub: user.id.clone(),
        exp: (now + Duration::minutes(15)).timestamp() as usize,
        iat,
        token_type: "access".to_string(),
        email: Some(user.email.clone()),
        first_name: user.first_name.clone(),
        last_name: user.last_name.clone(),
        permissions: user.permissions.clone(),
        groups: user.groups.clone(),
        tid: Some(tenant.to_string()),
    };

    let mut header = Header::new(Algorithm::RS256);
    header.typ = Some("JWT".to_string());

    let access_token = encode(&header, &access_claims, encoding_key)
        .map_err(|e| format!("Failed to generate access token: {}", e))?;

    // Refresh Token – 7 days
    let refresh_claims = Claims {
        sub: user.id.clone(),
        exp: (now + Duration::days(7)).timestamp() as usize,
        iat,
        token_type: "refresh".to_string(),
        email: None,
        first_name: None,
        last_name: None,
        permissions: Vec::new(),
        groups: Vec::new(),
        tid: Some(tenant.to_string()),
    };

    let refresh_token = encode(&header, &refresh_claims, encoding_key)
        .map_err(|e| format!("Failed to generate refresh token: {}", e))?;

    Ok((access_token, refresh_token))
}

/// The vault has exactly one account and it is always the administrator, so
/// authorization is a constant rather than something to look up. The
/// group/permission tables would only ever hold these two fixed rows.
pub const ADMIN_GROUP: &str = "admin_group";
pub const ADMIN_PERMISSION: &str = "admin_access";

/// Helper: fetch a user with profile by a WHERE clause.
///
/// Groups and permissions aren't read from the DB — see [`ADMIN_GROUP`]. They're
/// stamped on here so the User model, the JWT claims and the frontend's
/// `admin_access` checks all keep seeing the values they expect.
pub(super) async fn fetch_user_full(pool: &DbPool, where_clause: &str, bind_val: &str) -> Result<Option<User>, sqlx::Error> {
    let query = format!(
        r#"
        SELECT
            u.id, u.email, u.password_hash, u.created_at, u.updated_at, u.is_verified,
            u.otp_secret, u.otp_enabled,
            p.first_name, p.last_name, p.phone, p.location, p.bio, p.birth_date,
            p.language, p.timezone, p.avatar_url
        FROM db_users u
        LEFT JOIN db_user_profiles p ON u.id = p.user_id
        WHERE {}
        "#,
        where_clause
    );

    let user = sqlx::query_as::<_, User>(&query)
        .bind(bind_val)
        .fetch_optional(pool)
        .await?;

    Ok(user.map(|mut u| {
        u.groups = vec![ADMIN_GROUP.to_string()];
        u.permissions = vec![ADMIN_PERMISSION.to_string()];
        u
    }))
}

// ── POST /auth/refresh ──
//
// A new pair for the same tenant, while its admin account still may have a vault (asked of the
// admin, cached a minute): a person whose permission went is out within the access token's life.

pub async fn refresh_token(tenants: web::Data<Tenants>, item: web::Json<RefreshTokenRequest>) -> impl Responder {
    let mut validation = Validation::new(Algorithm::RS256);
    validation.leeway = 5;

    let claims = match decode::<Claims>(&item.refresh_token, keys::decoding_key(), &validation) {
        Ok(d) => d.claims,
        Err(e) => {
            log::warn!("Refresh decode error: {}", e);
            return HttpResponse::Unauthorized().json("Invalid refresh token");
        }
    };
    if claims.token_type != "refresh" {
        return HttpResponse::Unauthorized().json("Invalid token type");
    }
    let Some(id) = claims.tid.as_deref().and_then(TenantId::parse) else {
        return HttpResponse::Unauthorized().json("Sign in again");
    };
    let t = match tenants.get(&id).await {
        Ok(t) => t,
        Err(TenantError::Unknown | TenantError::NotActive(_)) => return HttpResponse::Unauthorized().json("Sign in again"),
        Err(e) => {
            log::error!("refresh: {id}: {e}");
            return HttpResponse::ServiceUnavailable().finish();
        }
    };
    let row = match crate::tenancy::registry::get(tenants.registry(), &id).await {
        Ok(Some(row)) => row,
        Ok(None) => return HttpResponse::Unauthorized().json("Sign in again"),
        Err(e) => {
            log::error!("refresh: {id}: {e}");
            return HttpResponse::ServiceUnavailable().finish();
        }
    };
    match super::frdcmp::may_have_vault(&row.admin_user_id).await {
        Ok(true) => {}
        Ok(false) => {
            if let Err(e) = tenants.suspend(&id).await {
                log::error!("refresh: suspending {id}: {e}");
            }
            return HttpResponse::Unauthorized().json("Sign in again");
        }
        Err(e) => {
            log::error!("refresh: {id}: {e}");
            return HttpResponse::ServiceUnavailable().finish();
        }
    }

    let user = match fetch_user_full(&t.pool, "u.id = $1", &claims.sub).await {
        Ok(Some(u)) => u,
        Ok(None) => return HttpResponse::Unauthorized().json("User not found"),
        Err(e) => {
            log::error!("DB error: {}", e);
            return HttpResponse::InternalServerError().finish();
        }
    };

    match generate_tokens(&user, &id) {
        Ok((access_token, refresh_token)) => HttpResponse::Ok().json(AuthResponse { access_token, refresh_token, user }),
        Err(e) => HttpResponse::InternalServerError().json(e),
    }
}

// ── GET /auth/me ──

pub async fn get_me(
    pool: Db,
    user: AuthenticatedUser,
) -> impl Responder {
    match fetch_user_full(pool.get_ref(), "u.id = $1", &user.user_id).await {
        Ok(Some(u)) => HttpResponse::Ok().json(u),
        Ok(None) => HttpResponse::NotFound().json("User not found"),
        Err(e) => {
            log::error!("DB error: {}", e);
            HttpResponse::InternalServerError().finish()
        }
    }
}

// ── PUT /auth/profile ──

pub async fn update_profile(
    pool: Db,
    AccountUser(user): AccountUser,
    item: web::Json<UpdateProfileRequest>,
) -> impl Responder {
    let result = sqlx::query(
        r#"
        INSERT INTO db_user_profiles (user_id, first_name, last_name, phone, location, bio, birth_date, language, timezone)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        ON CONFLICT (user_id) DO UPDATE SET
            first_name = COALESCE(EXCLUDED.first_name, db_user_profiles.first_name),
            last_name = COALESCE(EXCLUDED.last_name, db_user_profiles.last_name),
            phone = COALESCE(EXCLUDED.phone, db_user_profiles.phone),
            location = COALESCE(EXCLUDED.location, db_user_profiles.location),
            bio = COALESCE(EXCLUDED.bio, db_user_profiles.bio),
            birth_date = COALESCE(EXCLUDED.birth_date, db_user_profiles.birth_date),
            language = COALESCE(EXCLUDED.language, db_user_profiles.language),
            timezone = COALESCE(EXCLUDED.timezone, db_user_profiles.timezone)
        "#
    )
    .bind(&user.user_id)
    .bind(&item.first_name)
    .bind(&item.last_name)
    .bind(&item.phone)
    .bind(&item.location)
    .bind(&item.bio)
    .bind(&item.birth_date)
    .bind(&item.language)
    .bind(&item.timezone)
    .execute(pool.get_ref())
    .await;

    match result {
        Ok(_) => {
            match fetch_user_full(pool.get_ref(), "u.id = $1", &user.user_id).await {
                Ok(Some(u)) => HttpResponse::Ok().json(u),
                _ => HttpResponse::Ok().json("Profile updated"),
            }
        }
        Err(e) => {
            log::error!("Profile update error: {}", e);
            HttpResponse::InternalServerError().finish()
        }
    }
}
