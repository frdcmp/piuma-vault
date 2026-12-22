//! What providers push: `/pigeon/webhooks/{connector}`, one address for every vault. A delivery
//! goes to the vaults it's for: a bridge's (WhatsApp, LINE) by its session, `<tenant>.<user>`
//! (`connectors::bridge_session`); Instagram's by the accounts its entries name, through the
//! registry (`account:instagram`, claimed when the account is connected). A delivery for no
//! vault is answered 200 and dropped. GET is the provider checking the endpoint
//! (the connector says what to echo back), POST a delivery (the connector checks its signature
//! and takes it in). A delivery is answered 200 at once, even when its content can't be used, so
//! the provider doesn't retry it forever; a bad signature is 403.

use std::collections::{BTreeSet, HashMap};
use std::sync::OnceLock;

use actix_web::{web, HttpRequest, HttpResponse};
use serde_json::Value as Json;

use crate::apps::pigeon::config::Config;
use crate::apps::pigeon::connectors;
use crate::apps::pigeon::state::AppState;
use crate::tenancy::{TenantId, Tenants};

fn config() -> &'static Config {
    static C: OnceLock<Config> = OnceLock::new();
    C.get_or_init(Config::from_env)
}

pub async fn verify(path: web::Path<String>, q: web::Query<HashMap<String, String>>) -> HttpResponse {
    let Some(c) = connectors::all().into_iter().find(|c| c.id() == path.as_str()) else { return HttpResponse::NotFound().finish() };
    match c.webhook_verify(config(), &q) {
        Some(challenge) => HttpResponse::Ok().content_type("text/plain").body(challenge),
        None => HttpResponse::Forbidden().finish(),
    }
}

/// The vaults a delivery is for. None: not a connector that takes deliveries.
async fn vaults_of(tenants: &Tenants, connector: &str, body: &[u8]) -> Option<BTreeSet<TenantId>> {
    let payload: Json = serde_json::from_slice(body).unwrap_or(Json::Null);
    let mut out = BTreeSet::new();
    match connector {
        "whatsapp" | "line" => {
            if let Some((tenant, _)) = payload["user"].as_str().and_then(connectors::bridge_user) {
                out.insert(tenant);
            }
        }
        "instagram" => {
            for entry in payload["entry"].as_array().into_iter().flatten() {
                let Some(account) = entry["id"].as_str().map(str::to_string).or_else(|| entry["id"].as_u64().map(|n| n.to_string())) else { continue };
                match tenants.by_account("instagram", &account).await {
                    Ok(Some(t)) => {
                        out.insert(t);
                    }
                    Ok(None) => log::info!("pigeon webhook instagram: account {account} is no vault's"),
                    Err(e) => log::warn!("pigeon webhook instagram: {e}"),
                }
            }
        }
        _ => return None,
    }
    Some(out)
}

pub async fn deliver(tenants: web::Data<Tenants>, path: web::Path<String>, req: HttpRequest, body: web::Bytes) -> HttpResponse {
    let connector = path.into_inner();
    let Some(vaults) = vaults_of(&tenants, &connector, &body).await else { return HttpResponse::NotFound().finish() };
    // Meta and pigeon-whatsapp sign the body
    let signature = req.headers().get("x-hub-signature-256").and_then(|v| v.to_str().ok());
    for id in vaults {
        let t = match tenants.get(&id).await {
            Ok(t) => t,
            Err(e) => {
                log::warn!("pigeon webhook {connector}: {id}: {e}");
                continue;
            }
        };
        let st: AppState = t.local();
        let Some(c) = connectors::find(&st, &connector) else { return HttpResponse::NotFound().finish() };
        // each vault takes only what is its own (Instagram: the entries of its accounts)
        match c.webhook(&st, signature, &body).await {
            Ok(true) => {}
            Ok(false) => {
                log::warn!("pigeon webhook {connector}: refused (signature)");
                return HttpResponse::Forbidden().finish();
            }
            Err(e) => log::warn!("pigeon webhook {connector}: {id}: {e:#}"),
        }
    }
    HttpResponse::Ok().body("ok")
}
