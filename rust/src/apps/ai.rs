//! The person's own AI: a key of theirs on frdcmp's gateway (OpenAI-style), which the admin makes
//! for their vault and hands over (`frdcmp::ai_key_of`). The chat, the summaries, Pigeon and Jev
//! run on it, so what they cost is in the person's name and budget. The key is kept in memory for a
//! while, never in the database; nobody pastes one.
//!
//! The models are the key's: `db_llm_models` follows them (a new one appears, one taken away goes),
//! and holds what the person chose about each (the default, what it can do).
//!
//! Embeddings aren't here: every vault's vectors come from one model on the server's own key
//! (`embeddings`), so searching works whatever a person's budget says.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;
use uuid::Uuid;

use crate::apps::agents::models::ModelRow;
use crate::db::db::DbPool;

/// What the usage ledger calls the gateway (`provider_kind`).
pub const KIND: &str = "frdcmp";
/// How long the admin's answer is used before it's asked again…
const TTL: Duration = Duration::from_secs(10 * 60);
/// …and how long an old one still counts while the admin can't be asked.
const STALE: Duration = Duration::from_secs(6 * 60 * 60);

/// The key, where it works, and its models.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Access {
    pub key: String,
    pub base_url: String,
    pub models: Vec<Model>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Model {
    pub name: String,
    /// How it is called: `chat`, `systemone` (Jev), `embeddings`…
    pub api: String,
    pub label: Option<String>,
    /// Dollars per million tokens.
    pub price_in: Option<f64>,
    pub price_cached_in: Option<f64>,
    pub price_out: Option<f64>,
}

impl Access {
    /// The classifier on the key, if it has one.
    pub fn jev(&self) -> Option<&str> {
        self.models.iter().find(|m| m.api == "systemone").map(|m| m.name.as_str())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum NoAi {
    /// The admin says no: this person has no AI, or their key is blocked.
    Refused(String),
    /// It can't be asked now.
    Down(String),
}

impl std::fmt::Display for NoAi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoAi::Refused(_) => f.write_str("Your account has no AI yet: ask an admin of frdcmp for it"),
            NoAi::Down(why) => write!(f, "Your AI key can't be fetched now ({why})"),
        }
    }
}

impl std::error::Error for NoAi {}

type Cached = (Instant, Result<Arc<Access>, NoAi>);

/// The AI of the person whose vault this is.
pub async fn of(pool: &DbPool) -> Result<Arc<Access>, NoAi> {
    static CACHE: OnceLock<Mutex<HashMap<String, Cached>>> = OnceLock::new();
    let tenant = crate::tenancy::of_pool(pool).ok_or_else(|| NoAi::Refused("not a person's vault".into()))?;
    let cache = CACHE.get_or_init(Default::default);
    let cached = cache.lock().unwrap().get(tenant.as_str()).cloned();
    if let Some((at, answer)) = &cached {
        // a refusal is asked again sooner: someone given the AI shouldn't wait
        let ttl = if answer.is_ok() { TTL } else { Duration::from_secs(60) };
        if at.elapsed() < ttl {
            return answer.clone();
        }
    }
    let answer = match crate::apps::auth::frdcmp::ai_key_of(&tenant).await {
        Ok(a) => {
            sync_models(pool, &a).await.map_err(|e| NoAi::Down(format!("the models: {e}")))?;
            Ok(Arc::new(a))
        }
        Err(NoAi::Down(why)) => {
            return match cached {
                Some((at, Ok(a))) if at.elapsed() < STALE => {
                    log::warn!("ai: {tenant}'s key can't be asked for ({why}); the one from {}s ago stands", at.elapsed().as_secs());
                    Ok(a)
                }
                _ => Err(NoAi::Down(why)),
            };
        }
        Err(e) => {
            log::info!("ai: {tenant}: {e:?}");
            Err(e)
        }
    };
    cache.lock().unwrap().insert(tenant.as_str().to_string(), (Instant::now(), answer.clone()));
    answer
}

/// Makes `db_llm_models` the key's chat models: new ones in, gone ones out (their conversations
/// move to the default), names and prices as the admin has them. One is always the default.
async fn sync_models(pool: &DbPool, ai: &Access) -> Result<(), sqlx::Error> {
    let chat: Vec<&Model> = ai.models.iter().filter(|m| m.api == "chat").collect();
    let names: Vec<&str> = chat.iter().map(|m| m.name.as_str()).collect();
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM db_llm_models WHERE NOT (model_id = ANY($1))").bind(&names).execute(&mut *tx).await?;
    for m in &chat {
        sqlx::query(
            "INSERT INTO db_llm_models (model_id, display_name, price_input, price_cached, price_output) VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (model_id) DO UPDATE SET display_name = EXCLUDED.display_name, price_input = EXCLUDED.price_input,
                price_cached = EXCLUDED.price_cached, price_output = EXCLUDED.price_output, updated_at = NOW()
              WHERE (db_llm_models.display_name, db_llm_models.price_input, db_llm_models.price_cached, db_llm_models.price_output)
                 IS DISTINCT FROM (EXCLUDED.display_name, EXCLUDED.price_input, EXCLUDED.price_cached, EXCLUDED.price_output)",
        )
        .bind(&m.name)
        .bind(m.label.as_deref().unwrap_or(&m.name))
        .bind(m.price_in.unwrap_or(0.0))
        .bind(m.price_cached_in.unwrap_or(0.0))
        .bind(m.price_out.unwrap_or(0.0))
        .execute(&mut *tx)
        .await?;
    }
    if let Some(first) = names.first() {
        sqlx::query("UPDATE db_llm_models SET is_default = TRUE WHERE model_id = $1 AND NOT EXISTS (SELECT 1 FROM db_llm_models WHERE is_default)")
            .bind(first)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

/// A model to work with and the key it runs on: `pick` (a `db_llm_models` id) while it's there, else
/// the default.
pub async fn model(pool: &DbPool, pick: Option<Uuid>) -> Result<(ModelRow, Arc<Access>), String> {
    let ai = of(pool).await.map_err(|e| e.to_string())?;
    let row: Option<ModelRow> = sqlx::query_as("SELECT * FROM db_llm_models WHERE id = $1 OR is_default ORDER BY (id = $1) DESC NULLS LAST LIMIT 1")
        .bind(pick)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?;
    Ok((row.ok_or("Your AI key has no chat model: ask an admin of frdcmp for one")?, ai))
}
