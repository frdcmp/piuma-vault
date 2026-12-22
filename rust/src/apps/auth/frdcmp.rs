//! Signing in with frdcmp: the suite's admin is the only way into the vault. Its session cookie
//! (`__Secure-frdcmp_session`, on the suite's domain, so the vault's host gets it too) is checked
//! with the admin's keys (its JWKS), then the admin is asked whether the person may have a vault
//! (`vault.app.access`, through its internal API with the vault's service key, cached a minute).
//! Their tenant is theirs by the admin account's id: made on their first visit, suspended when the
//! permission goes, resumed when it comes back. The vault then gives its own tokens, carrying the
//! tenant (`tid`), as before.
//!
//!   POST /auth/frdcmp/session    the cookie → the vault's tokens (the web app, after the admin's
//!                                login page sent the person back); 401 with where to sign in
//!   GET  /auth/frdcmp/app        the phone app's sign-in, in the system browser: back to the app
//!                                with a one-time code (PKCE), `POST /auth/frdcmp/app/token` swaps it
//!   GET  /auth/frdcmp            where the login is (the admin's page, coming back to the vault)
//!                                and the sign-out (the admin's, for every app at once)
//!
//! Settings: `FRDCMP_ADMIN_ORIGIN` (the admin's public origin: its tokens' `iss`, its login page),
//! `FRDCMP_ADMIN_URL` (where the vault reaches it: its JWKS and `/internal`, default the origin),
//! `FRDCMP_SERVICE_KEY` (the vault app's service key, `fsk_…`), `VAULT_PUBLIC_URL` (where the
//! admin sends people back), `FRDCMP_SESSION_COOKIE` (default `__Secure-frdcmp_session`).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use actix_web::{web, HttpRequest, HttpResponse};
use jsonwebtoken::{decode, decode_header, Algorithm, Validation};
use serde::Deserialize;
use serde_json::json;

use super::handlers::{fetch_user_full, generate_tokens};
use super::models::{AuthResponse, User};
use crate::apps::pigeon::oauth::{issuer_key, Refused};
use crate::apps::telemetry::{Event, Severity};
use crate::tenancy::{TenantId, TenantRow, Tenants};

/// The permission that gives a person a vault.
pub const ACCESS: &str = "vault.app.access";
/// How long the admin's answer is used before it's asked again…
const PERMS_TTL: Duration = Duration::from_secs(60);
/// …and how long an old answer still counts while the admin can't be asked.
const PERMS_STALE: Duration = Duration::from_secs(30 * 60);

struct Suite {
    origin: String,
    url: String,
    service_key: String,
    public_url: String,
    cookie: String,
}

fn var(k: &str) -> Option<String> {
    std::env::var(k).ok().map(|v| v.trim().trim_end_matches('/').to_string()).filter(|v| !v.is_empty())
}

fn suite() -> Option<&'static Suite> {
    static S: OnceLock<Option<Suite>> = OnceLock::new();
    S.get_or_init(|| {
        let origin = var("FRDCMP_ADMIN_ORIGIN")?;
        let s = Suite {
            url: var("FRDCMP_ADMIN_URL").unwrap_or_else(|| origin.clone()),
            service_key: var("FRDCMP_SERVICE_KEY")?,
            public_url: var("VAULT_PUBLIC_URL")?,
            cookie: var("FRDCMP_SESSION_COOKIE").unwrap_or_else(|| "__Secure-frdcmp_session".into()),
            origin,
        };
        Some(s)
    })
    .as_ref()
}

fn not_set_up() -> HttpResponse {
    log::error!("frdcmp sign-in: FRDCMP_ADMIN_ORIGIN, FRDCMP_SERVICE_KEY and VAULT_PUBLIC_URL must be set");
    HttpResponse::ServiceUnavailable().json(json!({ "error": "Signing in isn't set up on this vault" }))
}

/// The admin's login page, coming back to `back` (a path of the vault's web app).
fn login_url(s: &Suite, back: &str) -> String {
    let back = if back.starts_with('/') && !back.starts_with("//") { back } else { "/" };
    let to = format!("{}/auth/frdcmp?next={}", s.public_url, urlencoding::encode(back));
    format!("{}/login?redirectTo={}", s.origin, urlencoding::encode(&to))
}

#[derive(Deserialize)]
pub struct Next {
    next: Option<String>,
}

/// The admin's sign-out (every app of the suite at once), then its login page coming back here.
fn logout_url(s: &Suite) -> String {
    format!("{}/logout?redirectTo={}", s.origin, urlencoding::encode(&format!("{}/settings/login", s.public_url)))
}

/// `GET /auth/frdcmp?next=/notes`: where to sign in and out, for the web and the phone.
pub async fn login(q: web::Query<Next>) -> HttpResponse {
    let Some(s) = suite() else { return not_set_up() };
    HttpResponse::Ok().json(json!({ "login_url": login_url(s, q.next.as_deref().unwrap_or("/")), "logout_url": logout_url(s) }))
}

/// The admin's session token, as the vault needs it.
#[derive(Debug, Deserialize)]
struct Session {
    sub: String,
    email: Option<String>,
    name: Option<String>,
    token_type: String,
}

async fn session_of(s: &Suite, token: &str) -> Result<Session, Refused> {
    let header = decode_header(token).map_err(|e| Refused::Invalid(e.to_string()))?;
    if header.alg != Algorithm::RS256 {
        return Err(Refused::Invalid("not RS256".into()));
    }
    let kid = header.kid.ok_or_else(|| Refused::Invalid("no kid".into()))?;
    let key = issuer_key(&s.origin, &s.url, &kid).await?;
    let mut v = Validation::new(Algorithm::RS256);
    v.leeway = 5;
    v.set_issuer(&[&s.origin]);
    v.set_required_spec_claims(&["exp", "iss", "sub"]);
    let session = decode::<Session>(token, &key, &v).map_err(|e| Refused::Invalid(e.to_string()))?.claims;
    if session.token_type != "access" {
        return Err(Refused::Invalid(format!("token_type {}", session.token_type)));
    }
    Ok(session)
}

/// Whether the admin says this account may have a vault: asked once a minute; while it can't be
/// asked, its last answer for half an hour.
pub async fn may_have_vault(admin_user_id: &str) -> Result<bool, String> {
    let s = suite().ok_or("signing in isn't set up")?;
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, bool)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let cached = cache.lock().unwrap().get(admin_user_id).copied();
    if let Some((at, yes)) = cached {
        if at.elapsed() < PERMS_TTL {
            return Ok(yes);
        }
    }
    match ask_admin(s, admin_user_id).await {
        Ok(yes) => {
            cache.lock().unwrap().insert(admin_user_id.to_string(), (Instant::now(), yes));
            Ok(yes)
        }
        Err(e) => match cached {
            Some((at, yes)) if at.elapsed() < PERMS_STALE => {
                log::warn!("frdcmp sign-in: the admin can't be asked ({e}); its answer from {}s ago stands", at.elapsed().as_secs());
                Ok(yes)
            }
            _ => Err(e),
        },
    }
}

async fn ask_admin(s: &Suite, admin_user_id: &str) -> Result<bool, String> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    let client = CLIENT.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(10)).build().expect("an HTTP client"));
    let res = client
        .get(format!("{}/internal/users/{}/permissions", s.url, urlencoding::encode(admin_user_id)))
        .query(&[("app", "vault")])
        .bearer_auth(&s.service_key)
        .send()
        .await
        .map_err(|e| format!("admin: {e}"))?;
    if res.status().as_u16() == 404 {
        return Ok(false);
    }
    if !res.status().is_success() {
        return Err(format!("admin: {}", res.status()));
    }
    let v: serde_json::Value = res.json().await.map_err(|e| format!("admin: {e}"))?;
    Ok(v["status"] == "active" && v["permissions"].as_array().is_some_and(|a| a.iter().any(|p| p == ACCESS)))
}

/// Where people reach this vault (`VAULT_PUBLIC_URL`), when it signs in with frdcmp.
pub fn public_url() -> Option<&'static str> {
    suite().map(|s| s.public_url.as_str())
}

/// The person's own bucket on frdcmp's S3, where a vault with no storage of its own keeps its files.
/// The admin makes it if missing and holds its key and size limit; it answers only while they hold
/// `vault.app.access`. `Ok(None)`: this server has no frdcmp sign-in, or no such vault.
pub async fn bucket_of(tenant: &TenantId) -> Result<Option<crate::apps::settings::store::S3Config>, String> {
    let (Some(s), Some(tenants)) = (suite(), crate::tenancy::global()) else { return Ok(None) };
    let Some(row) = crate::tenancy::registry::get(tenants.registry(), tenant).await.map_err(|e| format!("registry: {e}"))? else {
        return Ok(None);
    };
    let res = reqwest::Client::new()
        .post(format!("{}/internal/s3/credentials", s.url))
        .bearer_auth(&s.service_key)
        .json(&json!({ "user_id": row.admin_user_id }))
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| format!("admin: {e}"))?;
    if !res.status().is_success() {
        let status = res.status();
        let why = res.text().await.unwrap_or_default();
        return Err(format!("admin: {status} {}", why.trim_matches('"')));
    }
    let v: serde_json::Value = res.json().await.map_err(|e| format!("admin: {e}"))?;
    let field = |k: &str| v[k].as_str().map(str::to_string).filter(|x| !x.is_empty()).ok_or_else(|| format!("admin: no {k} in its answer"));
    Ok(Some(crate::apps::settings::store::S3Config {
        endpoint: field("endpoint")?,
        region: field("region")?,
        bucket: field("bucket")?,
        access_key_id: field("access_key_id")?,
        secret_access_key: field("secret_access_key")?,
    }))
}

/// The person's AI key for their vault and its models: the admin makes it on the first ask and
/// gives the same one after; it answers only while they hold `vault.app.access` and may use the AI.
pub async fn ai_key_of(tenant: &TenantId) -> Result<crate::apps::ai::Access, crate::apps::ai::NoAi> {
    use crate::apps::ai::{Access, NoAi};
    let (Some(s), Some(tenants)) = (suite(), crate::tenancy::global()) else {
        return Err(NoAi::Refused("this server has no frdcmp sign-in".into()));
    };
    let row = crate::tenancy::registry::get(tenants.registry(), tenant).await.map_err(|e| NoAi::Down(format!("registry: {e}")))?;
    let Some(row) = row else { return Err(NoAi::Refused("no such vault".into())) };
    let res = reqwest::Client::new()
        .post(format!("{}/internal/ai/vault-key", s.url))
        .bearer_auth(&s.service_key)
        .json(&json!({ "user_id": row.admin_user_id }))
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| NoAi::Down(format!("admin: {e}")))?;
    let status = res.status();
    if !status.is_success() {
        let why = format!("admin: {status} {}", res.text().await.unwrap_or_default().trim_matches('"'));
        // 403 no permission, 404 no such person, 409 their key is blocked: an answer, not an outage
        return Err(if matches!(status.as_u16(), 403 | 404 | 409) { NoAi::Refused(why) } else { NoAi::Down(why) });
    }
    let mut ai: Access = res.json().await.map_err(|e| NoAi::Down(format!("admin: {e}")))?;
    // on a dev stack the gateway is on the host, which a container reaches by another name
    ai.base_url = ai.base_url.trim_end_matches('/').replace("://localhost", "://host.docker.internal");
    Ok(ai)
}

/// Tells the admin what the vault's permissions are (at start).
pub async fn register_catalogue() {
    let Some(s) = suite() else { return };
    let body = json!([{ "name": ACCESS, "description": "Have a Piuma Vault: their own notes, tasks, calendar, Inbox and files" }]);
    let res = reqwest::Client::new()
        .post(format!("{}/internal/apps/vault/permissions", s.url))
        .bearer_auth(&s.service_key)
        .json(&body)
        .timeout(Duration::from_secs(10))
        .send()
        .await;
    match res {
        Ok(r) if r.status().is_success() => log::info!("frdcmp sign-in: the vault's permissions registered with the admin"),
        Ok(r) => log::error!("frdcmp sign-in: registering the permissions: {}", r.status()),
        Err(e) => log::error!("frdcmp sign-in: registering the permissions: {e}"),
    }
}

/// The person's tenant, as the admin's answer makes it: made on a first visit, suspended when the
/// permission went, resumed when it's back. `None`: no vault for them.
async fn tenant_for(tenants: &Tenants, session: &Session, allowed: bool) -> Result<Option<TenantRow>, String> {
    let email = session.email.as_deref().unwrap_or_default();
    let row = tenants.by_admin_user(&session.sub).await.map_err(|e| e.to_string())?;
    match (row, allowed) {
        (None, false) => Ok(None),
        (None, true) => {
            let row = tenants.create(&session.sub, email, session.name.as_deref(), &session.sub).await.map_err(|e| e.to_string())?;
            Event::new("auth", "vault_created", Severity::Info).user_id(&session.sub).user_email(email).emit();
            Ok(Some(row))
        }
        (Some(row), false) => {
            if row.status == "active" {
                let id = TenantId::parse(&row.id).ok_or("a bad tenant id")?;
                tenants.suspend(&id).await.map_err(|e| e.to_string())?;
                log::info!("frdcmp sign-in: {} suspended ({ACCESS} is gone)", row.id);
            }
            Ok(None)
        }
        (Some(row), true) if row.status == "suspended" => {
            let id = TenantId::parse(&row.id).ok_or("a bad tenant id")?;
            tenants.resume(&id).await.map_err(|e| e.to_string())?;
            log::info!("frdcmp sign-in: {} resumed", row.id);
            Ok(Some(TenantRow { status: "active".into(), ..row }))
        }
        (Some(row), true) if row.status == "active" => Ok(Some(row)),
        (Some(_), true) => Ok(None),
    }
}

/// Why a vault couldn't be opened for a request's frdcmp session.
enum NotOpened {
    /// No session, or not a good one: frdcmp's login.
    SignIn,
    /// frdcmp knows them, but they hold no vault.
    NoVault,
    /// frdcmp or the vault can't be reached right now.
    Unavailable(&'static str),
    Internal,
}

/// The person behind the request's frdcmp session, their vault opened (made on a first visit),
/// and its account.
async fn open_vault(s: &Suite, tenants: &Tenants, req: &HttpRequest) -> Result<(TenantId, User), NotOpened> {
    let token = req.cookie(&s.cookie).map(|c| c.value().to_string()).ok_or(NotOpened::SignIn)?;
    let session = match session_of(s, &token).await {
        Ok(session) => session,
        Err(Refused::Unavailable(e)) => {
            log::error!("frdcmp sign-in: {e}");
            return Err(NotOpened::Unavailable("frdcmp can't be reached right now"));
        }
        Err(e) => {
            log::info!("frdcmp sign-in: a session refused: {e:?}");
            return Err(NotOpened::SignIn);
        }
    };
    let allowed = may_have_vault(&session.sub).await.map_err(|e| {
        log::error!("frdcmp sign-in: {e}");
        NotOpened::Unavailable("frdcmp can't be reached right now")
    })?;
    let row = match tenant_for(tenants, &session, allowed).await {
        Ok(Some(row)) => row,
        Ok(None) => return Err(NotOpened::NoVault),
        Err(e) => {
            log::error!("frdcmp sign-in: {}'s vault: {e}", session.sub);
            return Err(NotOpened::Unavailable("Your vault can't be opened right now"));
        }
    };
    let id = TenantId::parse(&row.id).ok_or(NotOpened::Internal)?;
    let t = tenants.get(&id).await.map_err(|e| {
        log::error!("frdcmp sign-in: {id}: {e}");
        NotOpened::Unavailable("Your vault can't be opened right now")
    })?;
    match fetch_user_full(&t.pool, "u.id = $1", &t.vault_user_id).await {
        Ok(Some(user)) => Ok((id, user)),
        Ok(None) => {
            log::error!("frdcmp sign-in: {id} has no account {}", t.vault_user_id);
            Err(NotOpened::Internal)
        }
        Err(e) => {
            log::error!("frdcmp sign-in: {e}");
            Err(NotOpened::Unavailable("Your vault can't be opened right now"))
        }
    }
}

/// The vault's tokens for its account, as every sign-in answers.
fn signed_in(id: &TenantId, user: User, method: &str) -> HttpResponse {
    Event::new("auth", "login", Severity::Info).user_id(&user.id).user_email(&user.email).attrs(json!({ "tenant": id.as_str(), "method": method })).emit();
    match generate_tokens(&user, id) {
        Ok((access_token, refresh_token)) => HttpResponse::Ok().json(AuthResponse { access_token, refresh_token, user }),
        Err(e) => {
            log::error!("frdcmp sign-in: {e}");
            HttpResponse::InternalServerError().finish()
        }
    }
}

/// `POST /auth/frdcmp/session`: the admin's session cookie for the vault's tokens.
pub async fn session(req: HttpRequest, tenants: web::Data<Tenants>) -> HttpResponse {
    let Some(s) = suite() else { return not_set_up() };
    match open_vault(s, &tenants, &req).await {
        Ok((id, user)) => signed_in(&id, user, "frdcmp"),
        Err(NotOpened::SignIn) => HttpResponse::Unauthorized().json(json!({ "error": "Sign in with frdcmp", "login_url": login_url(s, "/") })),
        Err(NotOpened::NoVault) => HttpResponse::Forbidden().json(json!({ "error": "No vault for you yet: ask an admin" })),
        Err(NotOpened::Unavailable(msg)) => HttpResponse::ServiceUnavailable().json(json!({ "error": msg })),
        Err(NotOpened::Internal) => HttpResponse::InternalServerError().finish(),
    }
}

// ── the phone app ──
//
// The app can't read frdcmp's cookie: it opens the system browser at `GET /auth/frdcmp/app`
// with a PKCE challenge, where the cookie is (or frdcmp's login puts it). The vault sends the
// browser back to the app with a one-time code (two minutes, its hash in the registry), which
// the app swaps for the vault's tokens with the verifier (`POST /auth/frdcmp/app/token`): an
// app that caught the redirect has no verifier.

/// Where the vault may send a code: the phone apps' own addresses, the vault's and Pigeon's.
fn app_redirect(app: Option<&str>) -> Option<&'static str> {
    match app {
        None => Some("piumavault://auth"),
        Some("pigeon") => Some("pigeon://auth"),
        Some(_) => None,
    }
}

#[derive(Deserialize)]
pub struct AppStart {
    challenge: Option<String>,
    /// Which app: none is the vault's, `pigeon` is Pigeon's.
    app: Option<String>,
}

fn back_to_app(redirect: &str, query: &str) -> HttpResponse {
    HttpResponse::Found()
        .insert_header(("location", format!("{redirect}?{query}")))
        .insert_header(("cache-control", "no-store"))
        .insert_header(("referrer-policy", "no-referrer"))
        .finish()
}

/// A PKCE S256 challenge: 43 base64url characters.
fn is_challenge(c: &str) -> bool {
    c.len() == 43 && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `GET /auth/frdcmp/app?challenge=…[&app=pigeon]`: the app's sign-in, in the system browser.
pub async fn app(req: HttpRequest, tenants: web::Data<Tenants>, q: web::Query<AppStart>) -> HttpResponse {
    let Some(s) = suite() else { return not_set_up() };
    let Some(challenge) = q.challenge.as_deref().filter(|c| is_challenge(c)) else {
        return HttpResponse::BadRequest().json(json!({ "error": "a PKCE challenge is needed" }));
    };
    let Some(redirect) = app_redirect(q.app.as_deref()) else {
        return HttpResponse::BadRequest().json(json!({ "error": "no such app" }));
    };
    match open_vault(s, &tenants, &req).await {
        Ok((id, user)) => {
            let code = crate::apps::pigeon::sign::token();
            let hash = crate::apps::pigeon::sign::sha256(&code);
            match crate::tenancy::registry::put_app_code(tenants.registry(), &hash, &id, &user.id, challenge).await {
                Ok(()) => back_to_app(redirect, &format!("code={}", urlencoding::encode(&code))),
                Err(e) => {
                    log::error!("frdcmp sign-in: an app code: {e}");
                    back_to_app(redirect, "error=unavailable")
                }
            }
        }
        // frdcmp's login, coming back here with the same challenge
        Err(NotOpened::SignIn) => {
            let app = q.app.as_deref().map(|a| format!("&app={a}")).unwrap_or_default();
            let back = format!("{}/api/v1/auth/frdcmp/app?challenge={challenge}{app}", s.public_url);
            HttpResponse::Found()
                .insert_header(("location", format!("{}/login?redirectTo={}", s.origin, urlencoding::encode(&back))))
                .insert_header(("cache-control", "no-store"))
                .finish()
        }
        Err(NotOpened::NoVault) => back_to_app(redirect, "error=no_vault"),
        Err(NotOpened::Unavailable(_) | NotOpened::Internal) => back_to_app(redirect, "error=unavailable"),
    }
}

#[derive(Deserialize)]
pub struct AppToken {
    code: String,
    verifier: String,
}

/// `POST /auth/frdcmp/app/token {code, verifier}`: the app's code for the vault's tokens, once.
pub async fn app_token(tenants: web::Data<Tenants>, body: web::Json<AppToken>) -> HttpResponse {
    use base64::Engine;
    use sha2::Digest;
    let refused = || HttpResponse::Unauthorized().json(json!({ "error": "Sign in again" }));
    let hash = crate::apps::pigeon::sign::sha256(&body.code);
    let row = match crate::tenancy::registry::take_app_code(tenants.registry(), &hash).await {
        Ok(Some(row)) => row,
        Ok(None) => return refused(),
        Err(e) => {
            log::error!("frdcmp sign-in: an app code: {e}");
            return HttpResponse::ServiceUnavailable().finish();
        }
    };
    let (tenant, vault_user_id, challenge) = row;
    let made = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(body.verifier.as_bytes()));
    if made != challenge {
        log::warn!("frdcmp sign-in: an app code with the wrong verifier ({tenant})");
        return refused();
    }
    let Some(id) = TenantId::parse(&tenant) else { return refused() };
    let t = match tenants.get(&id).await {
        Ok(t) => t,
        Err(e) => return crate::tenancy::extract::refused(e).error_response(),
    };
    match fetch_user_full(&t.pool, "u.id = $1", &vault_user_id).await {
        Ok(Some(user)) => signed_in(&id, user, "frdcmp-app"),
        Ok(None) => refused(),
        Err(e) => {
            log::error!("frdcmp sign-in: {e}");
            HttpResponse::ServiceUnavailable().finish()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_go_only_to_our_apps() {
        assert_eq!(app_redirect(None), Some("piumavault://auth"));
        assert_eq!(app_redirect(Some("pigeon")), Some("pigeon://auth"));
        assert_eq!(app_redirect(Some("https://evil.example")), None);
    }

    fn s() -> Suite {
        Suite {
            origin: "https://admin.example.com".into(),
            url: "http://admin.internal".into(),
            service_key: "fsk".into(),
            public_url: "https://vault.example.com".into(),
            cookie: "c".into(),
        }
    }

    #[test]
    fn the_login_comes_back_to_the_vault_only() {
        assert_eq!(
            login_url(&s(), "/notes"),
            "https://admin.example.com/login?redirectTo=https%3A%2F%2Fvault.example.com%2Fauth%2Ffrdcmp%3Fnext%3D%252Fnotes"
        );
        // another site, or a path that is really a host, goes home instead
        assert!(login_url(&s(), "https://evil.example").ends_with("next%3D%252F"));
        assert!(login_url(&s(), "//evil.example").ends_with("next%3D%252F"));
    }
}
