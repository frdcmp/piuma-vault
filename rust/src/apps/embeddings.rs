use std::sync::OnceLock;

use log::{error, info};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use crate::db::db::DbPool;

/// OpenAI embeddings API request body
#[derive(Serialize)]
struct EmbeddingRequest<'a> {
    input: &'a [String],
    model: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    dimensions: Option<u32>,
}

#[derive(Deserialize, Debug)]
struct EmbeddingResponse {
    data: Vec<EmbeddingData>,
    #[serde(default)]
    usage: Option<EmbeddingUsage>,
}

#[derive(Deserialize, Debug)]
struct EmbeddingData {
    #[serde(default)]
    index: usize,
    embedding: Vec<f32>,
}

#[derive(Deserialize, Debug, Default)]
struct EmbeddingUsage {
    #[serde(default)]
    prompt_tokens: i64,
}

/// The model used for all embeddings, asked of the endpoint by this name and
/// logged as the `model` in the token-usage ledger. Every stored vector comes
/// from it: a different model means re-embedding everything.
pub const EMBED_MODEL: &str = "text-embedding-3-large";

/// The vectors one vault may ask for in a calendar month, in tokens (`VAULT_EMBED_MONTHLY_TOKENS`):
/// they are on the server's key, not the person's.
const MONTHLY_TOKENS: i64 = 20_000_000;

/// The gateway and the server's own key on it (`AI_URL`, `AI_KEY`): one key for every vault, so a
/// person's budget never stops their search.
fn server() -> Result<&'static (String, String), String> {
    static S: OnceLock<Option<(String, String)>> = OnceLock::new();
    let var = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    S.get_or_init(|| Some((format!("{}/embeddings", var("AI_URL")?.trim_end_matches('/')), var("AI_KEY")?)))
        .as_ref()
        .ok_or_else(|| "Embeddings aren't set up on this server (AI_URL, AI_KEY)".to_string())
}

fn monthly_tokens() -> i64 {
    static N: OnceLock<i64> = OnceLock::new();
    *N.get_or_init(|| std::env::var("VAULT_EMBED_MONTHLY_TOKENS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(MONTHLY_TOKENS))
}

/// One text's vector. `source` names the call site in the usage ledger (`embedding:notes`,
/// `embedding:search`…).
pub async fn embed(pool: &DbPool, text: &str, dimensions: u32, source: &str) -> Result<Vec<f32>, String> {
    let mut v = embed_all(pool, &[text.to_string()], dimensions, source).await?;
    v.pop().ok_or_else(|| "No embedding in response".to_string())
}

/// The vectors of several texts, in their order, in one request; the tokens go to the ledger.
pub async fn embed_all(pool: &DbPool, texts: &[String], dimensions: u32, source: &str) -> Result<Vec<Vec<f32>>, String> {
    let (url, api_key) = server()?;
    let used: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(tokens_input), 0)::bigint FROM db_token_usage WHERE kind = 'embedding' AND created_at >= date_trunc('month', NOW())",
    )
    .fetch_one(pool)
    .await
    .map_err(|e| format!("the usage ledger: {e}"))?;
    if used >= monthly_tokens() {
        return Err(format!("this vault used its embeddings for the month ({used} tokens)"));
    }
    let (vectors, tokens) = request(texts, dimensions, url, api_key).await?;
    if vectors.len() != texts.len() {
        return Err(format!("{} vectors for {} texts", vectors.len(), texts.len()));
    }
    if tokens > 0 {
        let _ = sqlx::query("INSERT INTO db_token_usage (kind, source, provider_kind, model, tokens_input) VALUES ('embedding', $1, $2, $3, $4)")
            .bind(source)
            .bind(crate::apps::ai::KIND)
            .bind(EMBED_MODEL)
            .bind(tokens as i32)
            .execute(pool)
            .await;
    }
    Ok(vectors)
}

async fn request(texts: &[String], dimensions: u32, url: &str, api_key: &str) -> Result<(Vec<Vec<f32>>, i64), String> {
    let body = EmbeddingRequest {
        input: texts,
        model: EMBED_MODEL,
        dimensions: Some(dimensions),
    };

    info!("[embedding] {} text(s), {} chars", texts.len(), texts.iter().map(String::len).sum::<usize>());

    static CLIENT: OnceLock<Client> = OnceLock::new();
    let client = CLIENT.get_or_init(|| Client::builder().timeout(std::time::Duration::from_secs(60)).build().expect("an HTTP client"));
    let res = client
        .post(url)
        .bearer_auth(api_key)
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            error!("[embedding] connection error: {}", e);
            format!("Connection error: {}", e)
        })?;

    let status = res.status();
    if !status.is_success() {
        let text = res.text().await.unwrap_or_else(|_| "unknown".to_string());
        error!("[embedding] API error ({}): {}", status, text);
        return Err(format!("API error: {}", text));
    }

    let parsed: EmbeddingResponse = res
        .json()
        .await
        .map_err(|e| format!("Failed to parse embedding response: {}", e))?;

    let tokens = parsed.usage.map(|u| u.prompt_tokens).unwrap_or(0);
    let mut data = parsed.data;
    data.sort_by_key(|d| d.index);
    Ok((data.into_iter().map(|d| d.embedding).collect(), tokens))
}
