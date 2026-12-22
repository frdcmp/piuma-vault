//! How a handler gets its tenant's things: [`Db`] in place of `web::Data<DbPool>`, [`Local<T>`]
//! in place of `web::Data<T>` for what each tenant keeps in memory. Both find the tenant from the
//! caller (its sign-in's `tid`, its API key's), once per request: the tenant is kept in the
//! request's extensions, as is the caller.

use std::future::Future;
use std::ops::Deref;
use std::pin::Pin;
use std::sync::Arc;

use actix_web::dev::Payload;
use actix_web::{web, FromRequest, HttpMessage, HttpRequest, HttpResponse};

use super::{Tenant, TenantError, Tenants};
use crate::apps::auth::models::AuthenticatedUser;
use crate::db::db::DbPool;

/// What one tenant keeps in this process (a bus, Pigeon's state): made from it on first use.
pub trait TenantLocal: Clone + Send + Sync + 'static {
    fn make(t: &Arc<Tenant>) -> Self;
}

type Fut<T> = Pin<Box<dyn Future<Output = Result<T, actix_web::Error>>>>;

/// The process's tenants, as the app was given them.
pub fn tenants(req: &HttpRequest) -> Result<Tenants, actix_web::Error> {
    req.app_data::<web::Data<Tenants>>().map(|t| t.get_ref().clone()).ok_or_else(|| refused(TenantError::Other("no tenants".into())))
}

/// A tenant that can't be had, as an answer: gone or off is 403, the database 503.
pub fn refused(e: TenantError) -> actix_web::Error {
    let (res, msg) = match &e {
        TenantError::Unknown | TenantError::NotActive(_) => (HttpResponse::Forbidden(), e.to_string()),
        TenantError::Db(_) | TenantError::Other(_) => {
            log::error!("tenancy: {e}");
            (HttpResponse::ServiceUnavailable(), "the vault can't be reached right now".to_string())
        }
    };
    let mut res = res;
    actix_web::error::InternalError::from_response(msg.clone(), res.json(serde_json::json!({ "error": msg }))).into()
}

/// How a route finds its tenant when it has no caller of its own. Set on the route
/// (`.app_data(TenantFrom::Share("share"))`); a route without one takes its caller's.
#[derive(Clone, Copy, Debug)]
pub enum TenantFrom {
    /// The caller: a sign-in (header, or `?token=` for an EventSource or a WebSocket), an API key.
    Caller,
    /// A public share: its `{slug}` in the registry under this kind.
    Share(&'static str),
    /// A one-time link Pigeon made (`connect`): `{token}` in the path, or the OAuth `state`,
    /// starts with the tenant id.
    Link,
    /// The instance's owner (`VAULT_OWNER_TENANT`): what it serves to everyone, the phone apps'
    /// public updates from its storage.
    Owner,
}

type Cell = std::rc::Rc<tokio::sync::OnceCell<Arc<Tenant>>>;

/// This request's tenant, found once however many extractors ask (they run side by side): the
/// way its route says, else its caller's.
pub async fn tenant_of(req: &HttpRequest) -> Result<Arc<Tenant>, actix_web::Error> {
    if let Some(t) = req.extensions().get::<Arc<Tenant>>().cloned() {
        return Ok(t);
    }
    let existing = req.extensions().get::<Cell>().cloned();
    let cell = existing.unwrap_or_else(|| {
        let cell = Cell::default();
        req.extensions_mut().insert(cell.clone());
        cell
    });
    let t = cell.get_or_try_init(|| resolve(req)).await?.clone();
    req.extensions_mut().insert(t.clone());
    Ok(t)
}

async fn resolve(req: &HttpRequest) -> Result<Arc<Tenant>, actix_web::Error> {
    let tenants = tenants(req)?;
    let from = req.app_data::<TenantFrom>().copied().unwrap_or(TenantFrom::Caller);
    let id = match from {
        TenantFrom::Caller => match AuthenticatedUser::from_request(req, &mut Payload::None).await {
            Ok(user) => user.tenant,
            Err(e) => query_token(req).ok_or(e)?,
        },
        TenantFrom::Share(kind) => {
            let slug = req.match_info().get("slug").unwrap_or_default();
            let found = match kind {
                "share" => tenants.by_share(slug).await,
                other => tenants.by_lookup(other, slug).await,
            };
            found.map_err(refused)?.ok_or_else(|| not_found("This share doesn't exist"))?
        }
        TenantFrom::Link => {
            let token = req.match_info().get("token").map(str::to_string).or_else(|| {
                web::Query::<std::collections::HashMap<String, String>>::from_query(req.query_string()).ok().and_then(|q| q.get("state").cloned())
            });
            token.as_deref().and_then(link_tenant).ok_or_else(|| not_found("This link doesn't work"))?
        }
        TenantFrom::Owner => std::env::var("VAULT_OWNER_TENANT")
            .ok()
            .and_then(|v| super::TenantId::parse(v.trim()))
            .ok_or_else(|| refused(TenantError::Other("VAULT_OWNER_TENANT is not set".into())))?,
    };
    tenants.get(&id).await.map_err(refused)
}

/// The tenant of a signed-in `?token=` (an EventSource or a WebSocket can't send a header).
fn query_token(req: &HttpRequest) -> Option<super::TenantId> {
    let q = web::Query::<std::collections::HashMap<String, String>>::from_query(req.query_string()).ok()?;
    let claims = crate::apps::auth::middleware::Auth::validate_token(q.get("token")?).ok()?;
    (claims.token_type == "access").then_some(())?;
    super::TenantId::parse(claims.tid.as_deref()?)
}

/// A link token Pigeon made for a tenant: `<tenant id>.<secret>`.
pub fn link_token(tenant: &super::TenantId, secret: &str) -> String {
    format!("{tenant}.{secret}")
}

/// The tenant a link token is for, and its secret.
pub fn link_tenant(token: &str) -> Option<super::TenantId> {
    super::TenantId::parse(token.split_once('.')?.0)
}

fn not_found(msg: &str) -> actix_web::Error {
    actix_web::error::InternalError::from_response(msg.to_string(), HttpResponse::NotFound().json(serde_json::json!({ "error": msg }))).into()
}

/// Sets the tenant a request without a caller is for, found its own way.
pub fn set_tenant(req: &HttpRequest, t: Arc<Tenant>) {
    req.extensions_mut().insert(t);
}

/// The tenant's database. Derefs to its pool, as `web::Data<DbPool>` did.
#[derive(Clone)]
pub struct Db(Arc<Tenant>);

impl Db {
    pub fn of(t: &Arc<Tenant>) -> Db {
        Db(t.clone())
    }

    pub fn get_ref(&self) -> &DbPool {
        &self.0.pool
    }

    pub fn tenant(&self) -> &Arc<Tenant> {
        &self.0
    }
}

impl Deref for Db {
    type Target = DbPool;
    fn deref(&self) -> &DbPool {
        &self.0.pool
    }
}

impl FromRequest for Db {
    type Error = actix_web::Error;
    type Future = Fut<Self>;

    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
        let req = req.clone();
        Box::pin(async move { Ok(Db(tenant_of(&req).await?)) })
    }
}

/// The tenant's `T`. Derefs to it, as `web::Data<T>` did.
#[derive(Clone)]
pub struct Local<T: TenantLocal>(T);

impl<T: TenantLocal> Local<T> {
    pub fn of(t: &Arc<Tenant>) -> Local<T> {
        Local(t.local::<T>())
    }

    pub fn get_ref(&self) -> &T {
        &self.0
    }

    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T: TenantLocal> Deref for Local<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: TenantLocal> FromRequest for Local<T> {
    type Error = actix_web::Error;
    type Future = Fut<Self>;

    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
        let req = req.clone();
        Box::pin(async move { Ok(Local::of(&tenant_of(&req).await?)) })
    }
}
