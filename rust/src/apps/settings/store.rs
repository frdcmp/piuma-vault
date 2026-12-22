//! Read/write for the single-tenant `app_settings` key-value table, plus
//! typed resolvers for the services whose config lives in the DB (
//! S3 storage, web search). Config is sourced exclusively from the
//! DB — set it in the Services dashboard.

use crate::db::db::DbPool;

// Setting keys (single source of truth, shared by handlers + resolvers).
// Generic S3 / AWS object storage (works with AWS S3, Bunny, R2, MinIO, …).
pub const S3_ENDPOINT: &str = "s3_endpoint";
pub const S3_REGION: &str = "s3_region";
pub const S3_BUCKET: &str = "s3_bucket";
pub const S3_ACCESS_KEY_ID: &str = "s3_access_key_id";
pub const S3_SECRET_ACCESS_KEY: &str = "s3_secret_access_key";
pub const S3_CDN_URL: &str = "s3_cdn_url";
pub const S3_CDN_TOKEN_KEY: &str = "s3_cdn_token_key";
// Web search — pick a provider, set its key. See `apps::web_search`.
pub const WEBSEARCH_PROVIDER: &str = "websearch_provider";
pub const WEBSEARCH_BRAVE_API_KEY: &str = "websearch_brave_api_key";
pub const WEBSEARCH_TAVILY_API_KEY: &str = "websearch_tavily_api_key";
pub const WEBSEARCH_SERPAPI_API_KEY: &str = "websearch_serpapi_api_key";
pub const WEBSEARCH_EXA_API_KEY: &str = "websearch_exa_api_key";
// Transcription — pick a provider, set its key. See `apps::transcription`. The
// active provider is `transcription_provider`; each provider's key is its own
// `transcription_<provider>_api_key` setting.
pub const TRANSCRIPTION_PROVIDER: &str = "transcription_provider";
pub const TRANSCRIPTION_SPEECHMATICS_API_KEY: &str = "transcription_speechmatics_api_key";
pub const TRANSCRIPTION_ASSEMBLYAI_API_KEY: &str = "transcription_assemblyai_api_key";
pub const TRANSCRIPTION_DEEPGRAM_API_KEY: &str = "transcription_deepgram_api_key";
// GitHub — a personal access token used by the agent's `github_*` tools. An
// optional API base lets the same tools target a GitHub Enterprise host.
pub const GITHUB_TOKEN: &str = "github_token";
pub const GITHUB_API_BASE: &str = "github_api_base";
// Image generation — pick a provider, set its key (+ optional model/base). See
// `apps::image_gen`. The active provider is `imagegen_provider`; each provider's
// key/model lives in its own `imagegen_<provider>_*` setting.
pub const IMAGEGEN_PROVIDER: &str = "imagegen_provider";
pub const IMAGEGEN_OPENAI_API_KEY: &str = "imagegen_openai_api_key";
pub const IMAGEGEN_OPENAI_MODEL: &str = "imagegen_openai_model";
pub const IMAGEGEN_OPENAI_BASE: &str = "imagegen_openai_base";
pub const IMAGEGEN_GEMINI_API_KEY: &str = "imagegen_gemini_api_key";
pub const IMAGEGEN_GEMINI_MODEL: &str = "imagegen_gemini_model";
pub const IMAGEGEN_STABILITY_API_KEY: &str = "imagegen_stability_api_key";
// Voice agent (speech-to-speech) — pick a provider, set its key (+ optional
// model/voice). See `apps::voice`. The active provider is `voice_provider`; each
// provider's settings live in their own `voice_<provider>_*` keys.
pub const VOICE_PROVIDER: &str = "voice_provider";
pub const VOICE_GEMINI_API_KEY: &str = "voice_gemini_api_key";
pub const VOICE_GEMINI_MODEL: &str = "voice_gemini_model";
pub const VOICE_GEMINI_VOICE: &str = "voice_gemini_voice";
// Voice pricing, USD per 1M tokens (Live models bill audio and text apart;
// thinking counts as text output). Costs voice rows on the Token Usage page.
pub const VOICE_GEMINI_PRICE_TEXT_INPUT: &str = "voice_gemini_price_text_input";
pub const VOICE_GEMINI_PRICE_TEXT_OUTPUT: &str = "voice_gemini_price_text_output";
pub const VOICE_GEMINI_PRICE_AUDIO_INPUT: &str = "voice_gemini_price_audio_input";
pub const VOICE_GEMINI_PRICE_AUDIO_OUTPUT: &str = "voice_gemini_price_audio_output";
// Screen lock — idle PIN lock for the web app. Config is global (single-tenant).
// The PIN is stored only as an argon2 hash; it is never returned to the client.
pub const SCREEN_LOCK_ENABLED: &str = "screen_lock_enabled"; // "true" / "false"
pub const SCREEN_LOCK_TIMEOUT_SECONDS: &str = "screen_lock_timeout_seconds"; // e.g. "300"
pub const SCREEN_LOCK_PIN_HASH: &str = "screen_lock_pin_hash"; // argon2 PHC string (secret)
// Appearance — the active UI theme id, one of the themes in the frontend's
// src/theme/tokens.json (global, single-tenant). Unset = the default theme.
pub const UI_THEME: &str = "ui_theme";

/// Resolved S3 connection config (all required fields present).
#[derive(Debug, Clone)]
pub struct S3Config {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub access_key_id: String,
    pub secret_access_key: String,
}

/// Per-field overrides for resolving an S3 config. A non-empty value wins;
/// `None`/empty falls back to the saved setting. Used by "try now" so admins
/// can test unsaved form values without persisting them first.
#[derive(Debug, Default)]
pub struct S3Override {
    pub endpoint: Option<String>,
    pub region: Option<String>,
    pub bucket: Option<String>,
    pub access_key_id: Option<String>,
    pub secret_access_key: Option<String>,
}

/// Fetch a single setting. Returns `None` for missing or empty values.
pub async fn get(pool: &DbPool, key: &str) -> Option<String> {
    sqlx::query_scalar::<_, String>("SELECT value FROM app_settings WHERE key = $1")
        .bind(key)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .filter(|v| !v.trim().is_empty())
}

/// Upsert a single setting.
pub async fn set(pool: &DbPool, key: &str, value: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO app_settings (key, value, updated_at) VALUES ($1, $2, NOW())
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await?;
    Ok(())
}

/// Resolve the GitHub personal access token. Errors if unset.
pub async fn github_token(pool: &DbPool) -> Result<String, String> {
    get(pool, GITHUB_TOKEN)
        .await
        .ok_or_else(|| "GitHub token not set — add it in admin → Services".to_string())
}

/// Resolve the GitHub REST API base (no trailing slash). Defaults to the public
/// `https://api.github.com`; override for GitHub Enterprise.
pub async fn github_api_base(pool: &DbPool) -> String {
    get(pool, GITHUB_API_BASE)
        .await
        .map(|v| v.trim_end_matches('/').to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "https://api.github.com".to_string())
}

/// Resolve the S3 connection config from saved settings. Errors if any required
/// field is unset.
pub async fn s3_config(pool: &DbPool) -> Result<S3Config, String> {
    s3_config_with(pool, S3Override::default()).await
}

/// Pick an override value (trimmed, non-empty) or fall back to the saved setting.
async fn resolve(pool: &DbPool, ov: Option<String>, key: &str) -> Option<String> {
    match ov {
        Some(v) if !v.trim().is_empty() => Some(v.trim().to_string()),
        _ => get(pool, key).await,
    }
}

/// How long the admin's answer for a person's own bucket is used before it's asked again.
const OWN_BUCKET_TTL: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// A vault that set no storage of its own (no endpoint, no bucket) keeps its files in its person's
/// own bucket on frdcmp's S3, which the admin gives (`frdcmp::bucket_of`). Its key is kept in memory
/// for a while, never in the database. `None`: not a vault of the suite.
pub async fn own_bucket(pool: &DbPool) -> Result<Option<S3Config>, String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, S3Config)>>> = OnceLock::new();
    let Some(tenant) = crate::tenancy::of_pool(pool) else { return Ok(None) };
    let cache = CACHE.get_or_init(Default::default);
    if let Some((at, c)) = cache.lock().unwrap().get(tenant.as_str()) {
        if at.elapsed() < OWN_BUCKET_TTL {
            return Ok(Some(c.clone()));
        }
    }
    let got = crate::apps::auth::frdcmp::bucket_of(&tenant).await.map_err(|e| format!("Your frdcmp bucket: {e}"))?;
    if let Some(c) = &got {
        cache.lock().unwrap().insert(tenant.as_str().to_string(), (Instant::now(), c.clone()));
    }
    Ok(got)
}

/// Resolve the S3 connection config, letting `ov` override individual fields.
/// Errors if any required field is unset. Region falls back to `us-east-1`
/// (ignored by most S3-compatible gateways).
pub async fn s3_config_with(pool: &DbPool, ov: S3Override) -> Result<S3Config, String> {
    let set = |v: &Option<String>| v.as_deref().is_some_and(|v| !v.trim().is_empty());
    if !set(&ov.endpoint) && !set(&ov.bucket) && get(pool, S3_ENDPOINT).await.is_none() && get(pool, S3_BUCKET).await.is_none() {
        if let Some(own) = own_bucket(pool).await? {
            return Ok(own);
        }
    }
    let missing = |what: &str| format!("S3 {what} not configured (set it in Services settings)");
    let endpoint = resolve(pool, ov.endpoint, S3_ENDPOINT)
        .await
        .ok_or_else(|| missing("endpoint"))?;
    let bucket = resolve(pool, ov.bucket, S3_BUCKET)
        .await
        .ok_or_else(|| missing("bucket"))?;
    let access_key_id = resolve(pool, ov.access_key_id, S3_ACCESS_KEY_ID)
        .await
        .ok_or_else(|| missing("access key ID"))?;
    let secret_access_key = resolve(pool, ov.secret_access_key, S3_SECRET_ACCESS_KEY)
        .await
        .ok_or_else(|| missing("secret access key"))?;
    let region = resolve(pool, ov.region, S3_REGION)
        .await
        .unwrap_or_else(|| "us-east-1".to_string());
    Ok(S3Config {
        endpoint,
        region,
        bucket,
        access_key_id,
        secret_access_key,
    })
}
