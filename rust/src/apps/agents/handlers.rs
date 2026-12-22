//! HTTP handlers for the agents module: agent listing, provider/model catalog,
//! agent-config (its profile), and conversation CRUD. The streaming chat
//! turn lives in `chat.rs`.

use crate::tenancy::{Db, Local};
use actix_web::{web, HttpResponse, Responder};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::db::db::DbPool;

use super::access::{AgentAdmin, AgentChat};
use super::control::TurnControl;
use super::models::*;
use super::registry;
use super::title;

fn fallback_agent() -> String {
    registry::all()
        .first()
        .map(|a| a.kind.to_string())
        .unwrap_or_else(|| "vault_agent".to_string())
}

fn db_err(e: sqlx::Error) -> HttpResponse {
    log::error!("agents db error: {e}");
    HttpResponse::InternalServerError().json(ApiError::new("database error"))
}

// ── Agents ───────────────────────────────────────────────────────────────────

pub async fn list_agents(_user: AgentChat, pool: Db) -> impl Responder {
    let mut out: Vec<AgentInfo> = Vec::new();
    for def in registry::all() {
        let row: Option<(String, serde_json::Value)> =
            sqlx::query_as("SELECT display_name, commands FROM db_agent_profiles WHERE agent = $1")
                .bind(def.kind)
                .fetch_optional(pool.get_ref())
                .await
                .ok()
                .flatten();
        let (display_name, commands) = match row {
            Some((dn, cmds)) => (
                if dn.trim().is_empty() { def.display_name.to_string() } else { dn },
                cmds,
            ),
            None => (def.display_name.to_string(), json!([])),
        };
        out.push(AgentInfo {
            kind: def.kind.to_string(),
            display_name,
            tool_count: def.tools.len(),
            commands,
        });
    }
    HttpResponse::Ok().json(out)
}

// ── The agent (new conversations start with it: the vault has one) ───────────

pub async fn get_default_agent(_user: AgentChat) -> impl Responder {
    HttpResponse::Ok().json(json!({ "agent": fallback_agent() }))
}

// ── Models ───────────────────────────────────────────────────────────────────

/// Whether the person has an AI to work with, and why not.
pub async fn ai_status(_user: AgentChat, pool: Db) -> impl Responder {
    match crate::apps::ai::of(pool.get_ref()).await {
        Ok(ai) => HttpResponse::Ok().json(json!({ "ok": true, "jev": ai.jev().is_some(), "why": null })),
        Err(e) => HttpResponse::Ok().json(json!({ "ok": false, "jev": false, "why": e.to_string() })),
    }
}

/// The models of the person's AI key (`apps::ai`), the default first; none when they have no AI.
pub async fn list_all_models(_user: AgentChat, pool: Db) -> impl Responder {
    let pool = pool.get_ref();
    if crate::apps::ai::of(pool).await.is_err() {
        return HttpResponse::Ok().json(json!([]));
    }
    match sqlx::query_as::<_, ModelRow>("SELECT * FROM db_llm_models ORDER BY is_default DESC, display_name").fetch_all(pool).await {
        Ok(models) => HttpResponse::Ok().json(models),
        Err(e) => db_err(e),
    }
}

pub async fn update_model(
    _user: AgentAdmin,
    pool: Db,
    path: web::Path<Uuid>,
    body: web::Json<UpdateModelReq>,
) -> impl Responder {
    let id = path.into_inner();
    let b = body.into_inner();
    if b.is_default == Some(true) {
        if let Err(e) =
            sqlx::query("UPDATE db_llm_models SET is_default = FALSE WHERE is_default AND id <> $1")
                .bind(id)
                .execute(pool.get_ref())
                .await
        {
            return db_err(e);
        }
    }
    match sqlx::query_as::<_, ModelRow>(
        "UPDATE db_llm_models SET \
            supports_thinking = COALESCE($2, supports_thinking), \
            supports_tools = COALESCE($3, supports_tools), \
            supports_vision = COALESCE($4, supports_vision), \
            context_window = COALESCE($5, context_window), \
            is_default = COALESCE($6, is_default), \
            updated_at = NOW() \
         WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(b.supports_thinking)
    .bind(b.supports_tools)
    .bind(b.supports_vision)
    .bind(b.context_window)
    .bind(b.is_default)
    .fetch_optional(pool.get_ref())
    .await
    {
        Ok(Some(row)) => HttpResponse::Ok().json(row),
        Ok(None) => HttpResponse::NotFound().json(ApiError::new("model not found")),
        Err(e) => db_err(e),
    }
}

// ── Agent profile ──────────────────────────────────────────────────────────

pub async fn get_profile(
    _user: AgentChat,
    pool: Db,
    path: web::Path<String>,
) -> impl Responder {
    match sqlx::query_as::<_, AgentProfileRow>("SELECT * FROM db_agent_profiles WHERE agent = $1")
        .bind(path.into_inner())
        .fetch_optional(pool.get_ref())
        .await
    {
        Ok(Some(row)) => HttpResponse::Ok().json(row),
        Ok(None) => HttpResponse::NotFound().json(ApiError::new("agent profile not found")),
        Err(e) => db_err(e),
    }
}

pub async fn patch_profile(
    _user: AgentAdmin,
    pool: Db,
    path: web::Path<String>,
    body: web::Json<UpdateProfileReq>,
) -> impl Responder {
    let agent = path.into_inner();
    let b = body.into_inner();
    // Upsert — PATCH also seeds the row if it doesn't exist yet.
    match sqlx::query_as::<_, AgentProfileRow>(
        "INSERT INTO db_agent_profiles (agent, display_name, instructions, user_context, personality, commands, updated_at) \
         VALUES ($1, COALESCE($2,''), COALESCE($3,''), COALESCE($4,''), COALESCE($5,''), COALESCE($6,'[]'::jsonb), NOW()) \
         ON CONFLICT (agent) DO UPDATE SET \
            display_name = COALESCE($2, db_agent_profiles.display_name), \
            instructions = COALESCE($3, db_agent_profiles.instructions), \
            user_context = COALESCE($4, db_agent_profiles.user_context), \
            personality = COALESCE($5, db_agent_profiles.personality), \
            commands = COALESCE($6, db_agent_profiles.commands), \
            updated_at = NOW() \
         RETURNING *",
    )
    .bind(&agent)
    .bind(&b.display_name)
    .bind(&b.instructions)
    .bind(&b.user_context)
    .bind(&b.personality)
    .bind(&b.commands)
    .fetch_one(pool.get_ref())
    .await
    {
        Ok(row) => HttpResponse::Ok().json(row),
        Err(e) => db_err(e),
    }
}

// ── Conversations ────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct ListConvQuery {
    pub agent: Option<String>,
    /// Free-text filter: matches conversation title or any message's text.
    pub q: Option<String>,
    /// Page size. Omitted → no limit (return everything, legacy behaviour).
    pub limit: Option<i64>,
    /// Rows to skip (for paging through the list). Omitted → 0.
    pub offset: Option<i64>,
}

pub async fn list_conversations(
    _user: AgentChat,
    pool: Db,
    q: web::Query<ListConvQuery>,
) -> impl Responder {
    // Optional filters: agent (exact) and free-text q (title or message text).
    // Both treat absent/blank as "no filter" via the `$n IS NULL` guards.
    let agent = q.agent.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let search = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty());
    // Pagination is opt-in: a NULL limit means "no LIMIT" so existing callers
    // (e.g. the chat dock's session picker) keep getting the full list. A limit
    // is clamped to a sane ceiling; offset defaults to 0.
    let limit = q.limit.map(|n| n.clamp(1, 200));
    let offset = q.offset.unwrap_or(0).max(0);
    let res = sqlx::query_as::<_, ConversationRow>(
        "SELECT * FROM db_chat_conversations c \
         WHERE c.archived_at IS NULL \
           AND c.metadata->>'incognito' IS DISTINCT FROM 'true' \
           AND ($1::text IS NULL OR c.agent = $1) \
           AND ($2::text IS NULL \
                OR c.title ILIKE '%' || $2 || '%' \
                OR EXISTS (SELECT 1 FROM db_chat_messages m \
                           WHERE m.conversation_id = c.id \
                             AND m.content::text ILIKE '%' || $2 || '%')) \
         ORDER BY c.updated_at DESC \
         LIMIT $3 OFFSET $4",
    )
    .bind(agent)
    .bind(search)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool.get_ref())
    .await;
    match res {
        Ok(rows) => HttpResponse::Ok().json(rows),
        Err(e) => db_err(e),
    }
}

pub async fn create_conversation(
    _user: AgentChat,
    pool: Db,
    body: web::Json<CreateConversationReq>,
) -> impl Responder {
    let b = body.into_inner();
    let Some(def) = registry::get(&b.agent) else {
        return HttpResponse::BadRequest().json(ApiError::new("unknown agent"));
    };
    // Pin a model: explicit, else the global default (may be None, resolved at
    // chat time).
    let model_id: Option<Uuid> = match b.model_id {
        Some(m) => Some(m),
        None => sqlx::query_scalar("SELECT id FROM db_llm_models WHERE is_default LIMIT 1")
            .fetch_optional(pool.get_ref())
            .await
            .ok()
            .flatten(),
    };
    // incognito ones a client left behind (the app killed before it deleted its own) go after a day
    if b.incognito {
        let _ = sqlx::query(
            "DELETE FROM db_chat_conversations WHERE metadata->>'incognito' = 'true' AND updated_at < NOW() - INTERVAL '1 day'",
        )
        .execute(pool.get_ref())
        .await;
    }
    match sqlx::query_as::<_, ConversationRow>(
        "INSERT INTO db_chat_conversations (agent, title, model_id, metadata) \
         VALUES ($1, $2, $3, $4) RETURNING *",
    )
    .bind(def.kind)
    .bind(&b.title)
    .bind(model_id)
    .bind(if b.incognito { json!({ "incognito": true }) } else { json!({}) })
    .fetch_one(pool.get_ref())
    .await
    {
        Ok(row) => HttpResponse::Ok().json(row),
        Err(e) => db_err(e),
    }
}

/// Branch metadata for one message: its 1-based position among its siblings
/// (children sharing the same parent), the sibling count, and their ids in order
/// — what the client needs to draw the `‹ n/n ›` switcher.
async fn branch_meta(
    pool: &DbPool,
    conv_id: Uuid,
    parent: Option<Uuid>,
    msg_id: Uuid,
) -> (i64, i64, Vec<Uuid>) {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM db_chat_messages \
         WHERE conversation_id = $1 AND parent_id IS NOT DISTINCT FROM $2 \
         ORDER BY created_at, id",
    )
    .bind(conv_id)
    .bind(parent)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let count = ids.len() as i64;
    let index = ids
        .iter()
        .position(|x| *x == msg_id)
        .map(|p| p as i64 + 1)
        .unwrap_or(1);
    (index, count, ids)
}

/// Build the `{ conversation, messages }` payload for a conversation's ACTIVE
/// branch — the root→active_leaf path through the message tree — annotating each
/// message with `branch_index` / `branch_count` / `sibling_ids` for the switcher.
async fn active_path_json(pool: &DbPool, conv: &ConversationRow) -> serde_json::Value {
    let msgs: Vec<MessageRow> = if let Some(leaf) = conv.active_leaf_id {
        sqlx::query_as::<_, MessageRow>(
            "WITH RECURSIVE path AS ( \
                 SELECT *, 0 AS depth FROM db_chat_messages WHERE id = $1 \
                 UNION ALL \
                 SELECT m.*, p.depth + 1 FROM db_chat_messages m JOIN path p ON m.id = p.parent_id \
             ) \
             SELECT id, conversation_id, parent_id, role, content, model_used, provider_kind, \
                    tokens_input, tokens_output, tokens_cached, stop_reason, metadata, created_at \
             FROM path ORDER BY depth DESC",
        )
        .bind(leaf)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
    } else {
        Vec::new()
    };

    let mut out = Vec::with_capacity(msgs.len());
    for m in &msgs {
        let (index, count, siblings) = branch_meta(pool, conv.id, m.parent_id, m.id).await;
        let mut v = serde_json::to_value(m).unwrap_or_else(|_| json!({}));
        if let Some(obj) = v.as_object_mut() {
            obj.insert("branch_index".into(), json!(index));
            obj.insert("branch_count".into(), json!(count));
            obj.insert("sibling_ids".into(), json!(siblings));
        }
        out.push(v);
    }
    json!({ "conversation": conv, "messages": out })
}

/// The active branch plus `turn_active`: whether a turn is still running. While
/// it is, the new user message is off-branch (the active leaf only advances once
/// the reply is saved), so a client recovering a dropped stream waits for false.
pub async fn get_conversation(
    _user: AgentChat,
    pool: Db,
    control: Local<TurnControl>,
    path: web::Path<Uuid>,
) -> impl Responder {
    let id = path.into_inner();
    let conv = match sqlx::query_as::<_, ConversationRow>(
        "SELECT * FROM db_chat_conversations WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool.get_ref())
    .await
    {
        Ok(Some(c)) => c,
        Ok(None) => return HttpResponse::NotFound().json(ApiError::new("conversation not found")),
        Err(e) => return db_err(e),
    };
    let mut body = active_path_json(pool.get_ref(), &conv).await;
    body["turn_active"] = json!(control.is_active(id));
    HttpResponse::Ok().json(body)
}

#[derive(Debug, Deserialize)]
pub struct SwitchBranchReq {
    /// The sibling message to switch to. The active leaf is moved to that
    /// sibling's subtree, descending the most-recent child at each fork.
    pub message_id: Uuid,
}

pub async fn switch_branch(
    _user: AgentChat,
    pool: Db,
    path: web::Path<Uuid>,
    body: web::Json<SwitchBranchReq>,
) -> impl Responder {
    let conv_id = path.into_inner();
    let target = body.into_inner().message_id;
    // Guard: the message must belong to this conversation.
    let belongs: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM db_chat_messages WHERE id = $1 AND conversation_id = $2",
    )
    .bind(target)
    .bind(conv_id)
    .fetch_optional(pool.get_ref())
    .await
    .ok()
    .flatten();
    if belongs.is_none() {
        return HttpResponse::NotFound().json(ApiError::new("message not found"));
    }
    // Descend to the leaf of the chosen branch (most-recent child each step).
    let mut cur = target;
    loop {
        let child: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM db_chat_messages WHERE parent_id = $1 \
             ORDER BY created_at DESC, id DESC LIMIT 1",
        )
        .bind(cur)
        .fetch_optional(pool.get_ref())
        .await
        .ok()
        .flatten();
        match child {
            Some(c) => cur = c,
            None => break,
        }
    }
    let conv = match sqlx::query_as::<_, ConversationRow>(
        "UPDATE db_chat_conversations SET active_leaf_id = $2, updated_at = updated_at \
         WHERE id = $1 RETURNING *",
    )
    .bind(conv_id)
    .bind(cur)
    .fetch_optional(pool.get_ref())
    .await
    {
        Ok(Some(c)) => c,
        Ok(None) => return HttpResponse::NotFound().json(ApiError::new("conversation not found")),
        Err(e) => return db_err(e),
    };
    HttpResponse::Ok().json(active_path_json(pool.get_ref(), &conv).await)
}

pub async fn update_conversation(
    _user: AgentChat,
    pool: Db,
    path: web::Path<Uuid>,
    body: web::Json<UpdateConversationReq>,
) -> impl Responder {
    let id = path.into_inner();
    let b = body.into_inner();
    // archived: Some(true) → set NOW(), Some(false) → clear, None → leave.
    match sqlx::query_as::<_, ConversationRow>(
        "UPDATE db_chat_conversations SET \
            title = COALESCE($2, title), \
            model_id = COALESCE($3, model_id), \
            archived_at = CASE WHEN $4 IS NULL THEN archived_at \
                               WHEN $4 THEN NOW() ELSE NULL END, \
            updated_at = NOW() \
         WHERE id = $1 RETURNING *",
    )
    .bind(id)
    .bind(&b.title)
    .bind(b.model_id)
    .bind(b.archived)
    .fetch_optional(pool.get_ref())
    .await
    {
        Ok(Some(row)) => HttpResponse::Ok().json(row),
        Ok(None) => HttpResponse::NotFound().json(ApiError::new("conversation not found")),
        Err(e) => db_err(e),
    }
}

pub async fn delete_conversation(
    _user: AgentChat,
    pool: Db,
    path: web::Path<Uuid>,
) -> impl Responder {
    match sqlx::query("DELETE FROM db_chat_conversations WHERE id = $1")
        .bind(path.into_inner())
        .execute(pool.get_ref())
        .await
    {
        Ok(_) => HttpResponse::Ok().json(json!({ "ok": true })),
        Err(e) => db_err(e),
    }
}

/// Force an AI re-title of a conversation (the `/title → auto-rename` action).
/// Returns the new title, or 400 if there's nothing to summarize / no model.
pub async fn retitle_conversation(
    _user: AgentChat,
    pool: Db,
    path: web::Path<Uuid>,
) -> impl Responder {
    match title::regenerate(pool.get_ref(), path.into_inner()).await {
        Some(t) => HttpResponse::Ok().json(json!({ "title": t })),
        None => HttpResponse::BadRequest().json(ApiError::new(
            "could not generate a title (no messages yet, or no default model configured)",
        )),
    }
}

/// Clear a conversation in place: delete all its messages and reset the title
/// (and the `ai_titled` marker) so the next turn re-titles a fresh slate. The
/// conversation row and its id are preserved, so the thread keeps streaming to
/// the same session.
pub async fn clear_conversation(
    _user: AgentChat,
    pool: Db,
    path: web::Path<Uuid>,
) -> impl Responder {
    let id = path.into_inner();
    if let Err(e) = sqlx::query("DELETE FROM db_chat_messages WHERE conversation_id = $1")
        .bind(id)
        .execute(pool.get_ref())
        .await
    {
        return db_err(e);
    }
    match sqlx::query(
        "UPDATE db_chat_conversations \
         SET title = NULL, metadata = metadata - 'ai_titled', updated_at = NOW() \
         WHERE id = $1",
    )
    .bind(id)
    .execute(pool.get_ref())
    .await
    {
        Ok(r) if r.rows_affected() == 0 => {
            HttpResponse::NotFound().json(ApiError::new("conversation not found"))
        }
        Ok(_) => HttpResponse::Ok().json(json!({ "ok": true })),
        Err(e) => db_err(e),
    }
}
