//! Live updates for the Inbox: something changed in a conversation (a message, a card, its
//! switches), in the news, or Pigeon is typing to someone. Both the backend and the
//! pigeon-worker change things, so every change goes through Postgres (`NOTIFY pigeon_events`);
//! the backend listens and streams each user their own (`GET /admin/pigeon/events`, SSE). Only
//! `{kind, id}` rides the wire: the apps re-fetch through the normal routes.

use crate::tenancy::Local;
use std::time::Duration;

use actix_web::dev::Payload;
use actix_web::{web, FromRequest, HttpRequest, HttpResponse, Responder};
use futures::stream::unfold;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::apps::auth::middleware::Auth;
use crate::apps::auth::models::AuthenticatedUser;
use crate::db::db::DbPool;

const CHANNEL: &str = "pigeon_events";

/// The kinds of event besides the ones the apps re-fetch on.
pub mod kinds {
    /// A message from someone came in (`id`: the item): the worker pushes it to the phone.
    pub const MESSAGE_IN: &str = "message_in";
    /// Where Pigeon is with a conversation's newest messages (`id`; `data`: {stage, until?,
    /// outcome?}): reading · analysing · deciding · typing · done. The chat shows it.
    pub const WORKING: &str = "pigeon_working";
    /// The reply Pigeon wrote for the user's message box is ready (`id`: the conversation): the
    /// chat takes it (`composing::take`).
    pub const COMPOSED: &str = "pigeon_composed";
}
const HEARTBEAT_SECS: u64 = 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub user_id: String,
    /// conversation (its messages, cards or switches changed) · news · connections · message_in
    pub kind: String,
    pub id: Option<Uuid>,
    /// what some kinds carry (`WORKING`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

/// Tell the user's open apps that something changed. Best effort.
pub async fn publish(pool: &DbPool, user_id: &str, kind: &str, id: Option<Uuid>) {
    publish_with(pool, user_id, kind, id, None).await
}

/// The same, with what the event carries.
pub async fn publish_with(pool: &DbPool, user_id: &str, kind: &str, id: Option<Uuid>, data: Option<serde_json::Value>) {
    let ev = Event { user_id: user_id.to_string(), kind: kind.to_string(), id, data };
    let payload = serde_json::to_string(&ev).unwrap_or_default();
    if let Err(e) = sqlx::query("SELECT pg_notify($1, $2)").bind(CHANNEL).bind(payload).execute(pool).await {
        log::debug!("pigeon events: {e}");
    }
}

/// Where Pigeon is with a conversation's newest messages: the chat shows the step. `until`: when
/// the step ends, where known (the reply lands); `outcome` with "done". Kept (`db_pigeon_working`)
/// for a chat opened mid-way (`working_of`).
pub async fn working(pool: &DbPool, conversation: Uuid, stage: &str, until: Option<chrono::DateTime<chrono::Utc>>, outcome: Option<&str>) {
    let user: Option<String> = sqlx::query_scalar("SELECT user_id FROM db_pigeon_conversations WHERE id = $1")
        .bind(conversation)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();
    let Some(u) = user else { return };
    let at = chrono::Utc::now();
    let _ = sqlx::query(
        "INSERT INTO db_pigeon_working (conversation_id, stage, until_at, outcome, at) VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (conversation_id) DO UPDATE SET stage = $2, until_at = $3, outcome = $4, at = $5",
    )
    .bind(conversation)
    .bind(stage)
    .bind(until)
    .bind(outcome)
    .bind(at)
    .execute(pool)
    .await;
    let mut data = serde_json::json!({ "stage": stage, "at": at });
    if let Some(t) = until {
        data["until"] = serde_json::json!(t);
    }
    if let Some(o) = outcome {
        data["outcome"] = serde_json::json!(o);
    }
    publish_with(pool, &u, kinds::WORKING, Some(conversation), Some(data)).await;
}

/// The last step told for each of these conversations (as the event's data), by conversation.
pub async fn working_of(pool: &DbPool, conversations: &[Uuid]) -> serde_json::Value {
    let rows: Vec<(Uuid, String, Option<chrono::DateTime<chrono::Utc>>, Option<String>, chrono::DateTime<chrono::Utc>)> =
        sqlx::query_as("SELECT conversation_id, stage, until_at, outcome, at FROM db_pigeon_working WHERE conversation_id = ANY($1)")
            .bind(conversations)
            .fetch_all(pool)
            .await
            .unwrap_or_default();
    let mut out = serde_json::Map::new();
    for (id, stage, until, outcome, at) in rows {
        let mut data = serde_json::json!({ "stage": stage, "at": at });
        if let Some(t) = until {
            data["until"] = serde_json::json!(t);
        }
        if let Some(o) = outcome {
            data["outcome"] = serde_json::json!(o);
        }
        out.insert(id.to_string(), data);
    }
    serde_json::Value::Object(out)
}

/// A conversation changed: its chat, and the list it's in.
pub async fn conversation(pool: &DbPool, conversation: Uuid) {
    let user: Option<String> = sqlx::query_scalar("SELECT user_id FROM db_pigeon_conversations WHERE id = $1")
        .bind(conversation)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();
    if let Some(u) = user {
        publish(pool, &u, "conversation", Some(conversation)).await;
    }
}

/// The backend's side: Postgres' notifications onto a broadcast every SSE stream reads.
#[derive(Clone)]
pub struct Bus {
    tx: broadcast::Sender<Event>,
}

impl Bus {
    /// Listens for as long as the backend runs (reconnecting when the connection drops).
    pub fn start(pool: DbPool) -> Bus {
        let (tx, _) = broadcast::channel(256);
        let bus = Bus { tx: tx.clone() };
        tokio::spawn(async move {
            loop {
                match sqlx::postgres::PgListener::connect_with(&pool).await {
                    Ok(mut l) => {
                        if let Err(e) = l.listen(CHANNEL).await {
                            log::warn!("pigeon events: listen: {e}");
                        } else {
                            while let Ok(n) = l.recv().await {
                                if let Ok(ev) = serde_json::from_str::<Event>(n.payload()) {
                                    let _ = tx.send(ev);
                                }
                            }
                        }
                    }
                    Err(e) => log::warn!("pigeon events: connect: {e}"),
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        });
        bus
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}

#[derive(Debug, Deserialize)]
pub struct SseAuth {
    token: Option<String>,
}

/// `GET /admin/pigeon/events`: this user's events, as `event: pigeon` frames, with a heartbeat.
/// A browser's EventSource can't send headers, so the JWT may ride in `?token=`.
pub async fn stream(req: HttpRequest, query: web::Query<SseAuth>, bus: Local<Bus>) -> impl Responder {
    let user = match AuthenticatedUser::from_request(&req, &mut Payload::None).await {
        Ok(u) => Some(u.user_id),
        Err(_) => query.token.as_deref().and_then(|t| Auth::validate_token(t).ok()).map(|c| c.sub),
    };
    let Some(user) = user else { return HttpResponse::Unauthorized().finish() };
    let rx = bus.tx.subscribe();
    let tick = tokio::time::interval(Duration::from_secs(HEARTBEAT_SECS));
    let body = unfold((rx, tick, user), |(mut rx, mut tick, user)| async move {
        loop {
            tokio::select! {
                ev = rx.recv() => match ev {
                    Ok(ev) if ev.user_id == user => {
                        let data = serde_json::json!({ "kind": ev.kind, "id": ev.id, "data": ev.data });
                        let frame = format!("event: pigeon\ndata: {data}\n\n");
                        return Some((Ok::<_, actix_web::Error>(web::Bytes::from(frame)), (rx, tick, user)));
                    }
                    Ok(_) => continue,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        // missed some: tell the app to re-fetch everything
                        let frame = "event: pigeon\ndata: {\"kind\":\"resync\",\"id\":null}\n\n".to_string();
                        return Some((Ok(web::Bytes::from(frame)), (rx, tick, user)));
                    }
                    Err(broadcast::error::RecvError::Closed) => return None,
                },
                // a heartbeat the apps can watch (its own event name: a client that doesn't know it
                // ignores it); a stream gone quiet is reopened
                _ = tick.tick() => return Some((Ok(web::Bytes::from_static(b"event: ping\ndata: {}\n\n")), (rx, tick, user))),
            }
        }
    });
    HttpResponse::Ok()
        .insert_header(("Content-Type", "text/event-stream"))
        .insert_header(("Cache-Control", "no-cache"))
        .insert_header(("X-Accel-Buffering", "no"))
        .streaming(body)
}
