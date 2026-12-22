use actix_web::http::header::AUTHORIZATION;
use actix_web::{web, HttpRequest, HttpResponse};
use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::notes;
use crate::apps::agents::tools;
use crate::db::db::DbPool;
use crate::tenancy::{TenantId, Tenants};

/// Why an ask isn't answered.
pub enum No {
    /// what was asked isn't there, or isn't right
    Asked(String),
    Failed(String),
}

impl From<sqlx::Error> for No {
    fn from(e: sqlx::Error) -> Self {
        No::Failed(e.to_string())
    }
}

/// Whether the call carries Pigeon's key (compared as hashes, so in the same time whatever it is).
fn is_pigeon(req: &HttpRequest) -> bool {
    let Some(key) = std::env::var("PIGEON_KEY").ok().filter(|k| !k.trim().is_empty()) else { return false };
    let given = req.headers().get(AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default();
    Sha256::digest(given.trim()) == Sha256::digest(key.trim())
}

pub async fn ask(req: HttpRequest, tenants: web::Data<Tenants>, op: web::Path<String>, body: web::Json<Value>) -> HttpResponse {
    if !is_pigeon(&req) {
        return HttpResponse::Unauthorized().json(json!({ "error": "not Pigeon" }));
    }
    let admin_user = body["user_id"].as_str().unwrap_or_default();
    let row = match tenants.by_admin_user(admin_user).await {
        Ok(Some(row)) if row.status == "active" => row,
        Ok(_) => return HttpResponse::NotFound().json(json!({ "no_vault": true })),
        Err(e) => return failed(&op, &e.to_string()),
    };
    let Some(id) = TenantId::parse(&row.id) else { return failed(&op, "a tenant's id that isn't one") };
    let vault = match tenants.get(&id).await {
        Ok(v) => v,
        Err(e) => return failed(&op, &e.to_string()),
    };
    match answer(&vault.pool, &vault.vault_user_id, &op, body.into_inner()).await {
        Ok(v) => HttpResponse::Ok().json(v),
        Err(No::Asked(why)) => HttpResponse::UnprocessableEntity().json(json!({ "error": why })),
        Err(No::Failed(why)) => failed(&op, &why),
    }
}

fn failed(op: &str, why: &str) -> HttpResponse {
    log::error!("pigeon's door: {op}: {why}");
    HttpResponse::InternalServerError().json(json!({ "error": "the vault failed" }))
}

#[derive(Deserialize)]
struct Tool {
    name: String,
    args: Value,
}

#[derive(Deserialize)]
struct Id {
    id: Uuid,
}

#[derive(Deserialize)]
struct Ids {
    ids: Vec<Uuid>,
}

#[derive(Deserialize)]
struct Folder {
    folder: String,
}

#[derive(Deserialize)]
struct Find {
    folder: String,
    title: String,
}

#[derive(Deserialize)]
struct Move {
    from: String,
    into: String,
}

#[derive(Deserialize)]
struct Coming {
    days: i32,
    limit: i64,
}

fn read<T: DeserializeOwned>(body: Value) -> Result<T, No> {
    serde_json::from_value(body).map_err(|e| No::Asked(e.to_string()))
}

async fn answer(pool: &DbPool, user: &str, op: &str, body: Value) -> Result<Value, No> {
    Ok(match op {
        "there" => json!({}),
        "tool" => {
            let t: Tool = read(body)?;
            let done = if tools::VAULT_READS.contains(&t.name.as_str()) {
                tools::vault_read(pool, user, &t.name, &t.args).await
            } else {
                tools::vault_write(pool, user, &t.name, &t.args).await
            };
            done.map_err(No::Asked)?
        }
        "places" => json!(notes::places(pool, user, &read::<Ids>(body)?.ids).await?),
        "shared" => json!(notes::shared(pool, user, &read(body)?).await?),
        "about" => json!(notes::about(pool, user, &read(body)?).await?),
        "holds" => json!(notes::holds(pool, user, &read::<Folder>(body)?.folder).await?),
        "find" => {
            let f: Find = read(body)?;
            json!(notes::find(pool, user, &f.folder, &f.title).await?)
        }
        "move-folder" => {
            let m: Move = read(body)?;
            json!(notes::move_folder(pool, user, &m.from, &m.into).await?)
        }
        "coming" => coming(pool, user, &read(body)?).await?,
        "event" => event(pool, user, read::<Id>(body)?.id).await?,
        other => return Err(No::Asked(format!("nothing called {other}"))),
    })
}

type Event = (String, DateTime<Utc>, Option<DateTime<Utc>>, bool);

fn event_json((title, starts_at, ends_at, all_day): Event) -> Value {
    json!({ "title": title, "starts_at": starts_at, "ends_at": ends_at, "all_day": all_day })
}

/// What's on from now; `repeats`: some events repeat, and their repeats aren't in the list (they are
/// stored, expanded nowhere).
async fn coming(pool: &DbPool, user: &str, c: &Coming) -> Result<Value, No> {
    let events: Vec<Event> = sqlx::query_as(
        "SELECT title, starts_at, ends_at, all_day FROM db_calendar_events
          WHERE user_id = $1 AND starts_at < NOW() + make_interval(days => $2)
            AND COALESCE(ends_at, starts_at + CASE WHEN all_day THEN INTERVAL '1 day' ELSE INTERVAL '1 hour' END) > NOW()
          ORDER BY starts_at LIMIT $3",
    )
    .bind(user)
    .bind(c.days)
    .bind(c.limit)
    .fetch_all(pool)
    .await?;
    let repeats: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM db_calendar_events WHERE user_id = $1 AND rrule IS NOT NULL AND rrule <> '')")
        .bind(user)
        .fetch_one(pool)
        .await?;
    Ok(json!({ "events": events.into_iter().map(event_json).collect::<Vec<_>>(), "repeats": repeats }))
}

async fn event(pool: &DbPool, user: &str, id: Uuid) -> Result<Value, No> {
    let row: Option<Event> = sqlx::query_as("SELECT title, starts_at, ends_at, all_day FROM db_calendar_events WHERE id = $1 AND user_id = $2").bind(id).bind(user).fetch_optional(pool).await?;
    Ok(json!(row.map(event_json)))
}
