//! The model calls: the person's AI key (`apps::ai::Access`) on frdcmp's OpenAI-style gateway.
//! `openai` is the wire format; here are the images inlined, the tool names made safe, and the
//! types the chat loop reads (`CallResult`, `ToolCall`, `SseSender`).

pub mod openai;

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use bytes::Bytes;
use futures::channel::mpsc::UnboundedSender;
use serde_json::{json, Value};

use crate::apps::ai::Access;

pub type SseSender = UnboundedSender<Result<Bytes, actix_web::Error>>;

/// Stand-in for an image we could not inline, replacing the block entirely.
///
/// Dropping an image that can't be fetched costs one picture; keeping its URL costs the
/// conversation: every later round would fail on it.
fn image_unavailable(url: &str) -> Value {
    let name = url
        .split('?')
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("image");
    json!({ "type": "text", "text": format!("[attached image unavailable: {name}]") })
}

/// Rewrites every `{type:"image", url: "http(s)://…"}` block's `url` to a base64 data URL by
/// fetching the bytes. Data URLs pass through; an image that can't be fetched becomes an
/// `image_unavailable` text block, so the turn still completes.
async fn inline_images(messages: &[Value]) -> Vec<Value> {
    // SSRF guard: the image URL is model/content-controlled, so reject any
    // private/loopback/metadata target and never follow redirects (a 3xx could
    // bounce to an internal host after the check).
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let mut out = Vec::with_capacity(messages.len());
    for m in messages {
        let mut m = m.clone();
        if let Some(blocks) = m.get_mut("content").and_then(|c| c.as_array_mut()) {
            for b in blocks.iter_mut() {
                if b.get("type").and_then(|t| t.as_str()) != Some("image") {
                    continue;
                }
                // Owned: every failure path below replaces the whole block,
                // which a live borrow into it would forbid.
                let Some(url) = b.get("url").and_then(|u| u.as_str()).map(str::to_string) else {
                    continue;
                };
                let url = url.as_str();
                if !url.starts_with("http://") && !url.starts_with("https://") {
                    continue; // already a data URL (or inline) — leave it
                }
                // SSRF guard before fetching the (content-controlled) URL.
                let parsed = match reqwest::Url::parse(url) {
                    Ok(u) => u,
                    Err(e) => {
                        log::warn!("inline_images: bad url {url}: {e}");
                        *b = image_unavailable(url);
                        continue;
                    }
                };
                if let Err(e) = crate::apps::web_page::guard_public_url(&parsed).await {
                    log::warn!("inline_images: refusing {url}: {e}");
                    *b = image_unavailable(url);
                    continue;
                }
                match client.get(url).send().await.and_then(|r| r.error_for_status()) {
                    Ok(resp) => {
                        // Prefer the block's declared media type, else the
                        // response content-type, else a safe default.
                        let mime = b
                            .get("media_type")
                            .and_then(|m| m.as_str())
                            .map(str::to_string)
                            .or_else(|| {
                                resp.headers()
                                    .get(reqwest::header::CONTENT_TYPE)
                                    .and_then(|v| v.to_str().ok())
                                    .map(|s| s.split(';').next().unwrap_or(s).trim().to_string())
                            })
                            .unwrap_or_else(|| "image/png".to_string());
                        match resp.bytes().await {
                            Ok(bytes) => {
                                let data = B64.encode(&bytes);
                                b["url"] = json!(format!("data:{mime};base64,{data}"));
                            }
                            Err(e) => {
                                log::warn!("inline_images: read body failed for {url}: {e}");
                                *b = image_unavailable(url);
                            }
                        }
                    }
                    Err(e) => {
                        log::warn!("inline_images: fetch failed for {url}: {e}");
                        *b = image_unavailable(url);
                    }
                }
            }
        }
        out.push(m);
    }
    out
}

#[derive(Debug, Clone, Default)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// One model round's accumulated output, normalised across providers.
#[derive(Default)]
pub struct CallResult {
    pub text: String,
    pub thinking: String,
    pub tool_calls: Vec<ToolCall>,
    pub finish: String,
    pub tokens_in: i32,
    pub tokens_out: i32,
    /// Cache-read input tokens (served from prompt cache, billed cheaply).
    pub tokens_cached: i32,
    /// Cache-creation input tokens (Anthropic only; billed ~1.25x). Other
    /// providers don't surface a separate write count, so this stays 0.
    pub tokens_cache_write: i32,
}

/// One non-streaming completion (utility calls: titles, dialectic, NLI).
pub async fn complete(ai: &Access, model: &str, messages: &[Value], max_tokens: u32) -> Result<String, String> {
    complete_usage(ai, model, messages, max_tokens).await.map(|(text, _, _)| text)
}

/// Like `complete`, with `(tokens_in, tokens_out)` for the usage ledger.
pub async fn complete_usage(ai: &Access, model: &str, messages: &[Value], max_tokens: u32) -> Result<(String, i32, i32), String> {
    openai::complete_usage(ai, model, &to_openai_messages(messages), max_tokens).await
}

/// Normalise chat-loop messages into OpenAI `/chat/completions` shape. Only
/// touches messages whose `content` is a block array (our multimodal user
/// turns) — text-only messages (the common case) pass through unchanged.
/// Canonical `{type:"image", url}` blocks become OpenAI `{type:"image_url"}`.
pub(crate) fn to_openai_messages(messages: &[Value]) -> Vec<Value> {
    messages
        .iter()
        .map(|m| {
            if m.get("content").map(|c| c.is_array()).unwrap_or(false) {
                let mut m = m.clone();
                m["content"] = to_openai_content(&m["content"]);
                m
            } else {
                m.clone()
            }
        })
        .collect()
}

fn to_openai_content(content: &Value) -> Value {
    let Value::Array(blocks) = content else {
        return content.clone();
    };
    let mut out = Vec::with_capacity(blocks.len());
    for b in blocks {
        match b.get("type").and_then(|t| t.as_str()) {
            Some("text") => {
                let text = b.get("text").and_then(|t| t.as_str()).unwrap_or("");
                out.push(json!({ "type": "text", "text": text }));
            }
            Some("image") => {
                let url = b.get("url").and_then(|u| u.as_str()).unwrap_or("");
                out.push(json!({ "type": "image_url", "image_url": { "url": url } }));
            }
            _ => {}
        }
    }
    Value::Array(out)
}

/// Tool names every provider accepts: `[a-zA-Z0-9_-]`, ≤63 chars, leading
/// letter/underscore (the intersection of the OpenAI, Anthropic and Gemini
/// rules — Gemini alone allows dots, Anthropic alone is strict on length AND
/// charset, so we normalise to the strictest common form). Built-in tools
/// always comply; MCP tool names (`mcp__{server}__{tool}`) may not. The
/// rewrite is deterministic, so replayed history stays self-consistent across
/// rounds and turns; `call()` keeps a reverse map so the ToolCalls it returns
/// carry the REAL name for dispatch.
fn wire_name(name: &str) -> String {
    let mut safe: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if safe
        .chars()
        .next()
        .is_some_and(|c| !c.is_ascii_alphabetic() && c != '_')
    {
        safe.insert(0, '_');
    }
    if safe.len() <= 63 {
        return safe;
    }
    // Too long: keep a readable prefix, disambiguate with a hash of the full
    // original name. All chars are ASCII by now, so byte slicing is safe.
    use sha2::Digest;
    let hex = format!("{:x}", sha2::Sha256::digest(name.as_bytes()));
    format!("{}_{}", &safe[..50], &hex[..12])
}

/// One streaming model round. `messages`/`tools` are OpenAI-shaped JSON; the
/// Anthropic and Gemini adapters translate them internally.
///
/// Tool names are normalised to the provider-safe form on the way in
/// (declarations AND replayed assistant `tool_calls` in history) and mapped
/// back to their real names on the way out — callers and `tools::dispatch`
/// only ever see real names. Zero-cost when every name is already compliant,
/// i.e. whenever no MCP tools are in play.
pub async fn call(
    ai: &Access,
    model: &str,
    messages: &[Value],
    tools: &[Value],
    tx: &SseSender,
) -> Result<CallResult, String> {
    let renames: std::collections::HashMap<String, String> = tools
        .iter()
        .filter_map(|t| t.pointer("/function/name").and_then(|n| n.as_str()))
        .filter_map(|n| {
            let w = wire_name(n);
            (w != n).then(|| (n.to_string(), w))
        })
        .collect();
    // the vault's file links are signed and may not be reachable from the gateway: the bytes go along
    let messages = &inline_images(messages).await;
    if renames.is_empty() {
        return openai::call(ai, model, messages, tools, tx).await;
    }

    let tools: Vec<Value> = tools
        .iter()
        .map(|t| {
            let mut t = t.clone();
            if let Some(name) = t.pointer_mut("/function/name") {
                if let Some(w) = name.as_str().and_then(|n| renames.get(n)) {
                    *name = Value::String(w.clone());
                }
            }
            t
        })
        .collect();
    let messages: Vec<Value> = messages
        .iter()
        .map(|m| {
            let mut m = m.clone();
            if let Some(tcs) = m.get_mut("tool_calls").and_then(|v| v.as_array_mut()) {
                for tc in tcs {
                    if let Some(name) = tc.pointer_mut("/function/name") {
                        if let Some(w) = name.as_str().and_then(|n| renames.get(n)) {
                            *name = Value::String(w.clone());
                        }
                    }
                }
            }
            m
        })
        .collect();

    let real_names: std::collections::HashMap<&String, &String> =
        renames.iter().map(|(real, wire)| (wire, real)).collect();
    let mut res = openai::call(ai, model, &messages, &tools, tx).await?;
    for tc in &mut res.tool_calls {
        if let Some(real) = real_names.get(&tc.name) {
            tc.name = (*real).clone();
        }
    }
    Ok(res)
}
