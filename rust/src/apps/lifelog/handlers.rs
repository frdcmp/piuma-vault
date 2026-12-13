//! The lifelog's REST surface: a clip uploaded from the phone, the days, a day's clips, a
//! clip's audio (a link to fetch it from) and a clip deleted.

use actix_web::{http::header, web, HttpRequest, HttpResponse};
use aws_sdk_s3::primitives::ByteStream;
use chrono::{Duration, Utc};
use chrono_tz::Tz;
use serde_json::json;
use uuid::Uuid;

use crate::apps::auth::middleware::check_permission;
use crate::apps::auth::models::AuthenticatedUser;
use crate::apps::storage::handlers::{download_url, s3_client};
use crate::db::db::DbPool;

use crate::apps::telemetry::{Event, Severity};

use super::models::{Clip, ClipsQuery, Day, DaysQuery, EventBatch, PutClipQuery};

pub(super) const READ: &str = "recorder.read";
pub(super) const WRITE: &str = "recorder.write";

/// The phone's own clips are ten minutes at most (about 2.4 MB); a file from a folder, a call
/// recording, can be hours.
pub const MAX_CLIP_BYTES: usize = 100 * 1024 * 1024;
/// The audio taken, with the extension it's stored under: the lifelog records AAC in MP4; a
/// file from a folder is whatever the app that made it wrote.
const FORMATS: &[(&str, &str)] = &[
    ("audio/mp4", "m4a"),
    ("audio/aac", "aac"),
    ("audio/mpeg", "mp3"),
    ("audio/ogg", "ogg"),
    ("audio/opus", "opus"),
    ("audio/wav", "wav"),
    ("audio/x-wav", "wav"),
    ("audio/webm", "webm"),
    ("audio/amr", "amr"),
    ("audio/3gpp", "3gp"),
    ("audio/flac", "flac"),
];
/// The longest folder or file name kept.
const MAX_NAME: usize = 255;
/// How long a clip's audio link holds.
const AUDIO_LINK_SECS: i64 = 3600;

/// Engine events taken in one batch.
const MAX_EVENTS: usize = 1000;

pub(super) const FIELDS: &str =
    "id, started_at, duration_ms, bytes, mime, source, folder, name, created_at, transcript_status, transcript, audio_deleted_at";

pub(super) fn forbidden(scope: &str) -> HttpResponse {
    HttpResponse::Forbidden().json(json!({ "error": format!("{scope} permission required") }))
}

pub(super) fn bad(msg: impl Into<String>) -> HttpResponse {
    HttpResponse::BadRequest().json(json!({ "error": msg.into() }))
}

pub(super) fn failed(msg: impl std::fmt::Display) -> HttpResponse {
    log::error!("lifelog: {msg}");
    HttpResponse::InternalServerError().json(json!({ "error": msg.to_string() }))
}

pub(super) fn zone(tz: Option<&str>) -> Result<Tz, HttpResponse> {
    match tz {
        None => Ok(Tz::UTC),
        Some(name) => name.parse().map_err(|_| bad(format!("unknown time zone: {name}"))),
    }
}

/// PUT /lifelog/clips/{id}?started_at=…&duration_ms=…[&folder=…&name=…] — one clip, the audio
/// as the body (`Content-Type` one of `FORMATS`). With `folder` it's a file from one of the
/// user's folders (`source` file), else the lifelog's own recording. The id is the phone's:
/// sent again, the clip is already here and nothing changes.
pub async fn put_clip(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    req: HttpRequest,
    path: web::Path<Uuid>,
    query: web::Query<PutClipQuery>,
    body: web::Bytes,
) -> HttpResponse {
    if !check_permission(&user, WRITE) {
        return forbidden(WRITE);
    }
    let pool = pool.get_ref();
    let id = path.into_inner();
    let PutClipQuery { started_at, duration_ms, folder, name } = query.into_inner();

    let mime = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let Some(&(mime, ext)) = FORMATS.iter().find(|(m, _)| *m == mime) else {
        return bad(format!("not an audio format taken here: {mime:?}"));
    };
    let folder = folder.map(|f| f.trim().to_string()).filter(|f| !f.is_empty());
    let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
    if folder.as_ref().is_some_and(|f| f.chars().count() > MAX_NAME)
        || name.as_ref().is_some_and(|n| n.chars().count() > MAX_NAME)
    {
        return bad(format!("folder and name are {MAX_NAME} characters at most"));
    }
    let source = if folder.is_some() { "file" } else { "mic" };
    if body.is_empty() {
        return bad("the audio is empty");
    }
    if duration_ms <= 0 {
        return bad("duration_ms must be more than 0");
    }
    if started_at > Utc::now() + Duration::minutes(5) {
        return bad("started_at is in the future");
    }

    let owner: Option<String> =
        match sqlx::query_scalar("SELECT user_id FROM db_lifelog_clips WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await
        {
            Ok(v) => v,
            Err(e) => return failed(e),
        };
    match owner {
        Some(o) if o == user.user_id => {
            return HttpResponse::Ok().json(json!({ "id": id, "stored": false }));
        }
        Some(_) => {
            return HttpResponse::Conflict().json(json!({ "error": "this clip id is taken" }));
        }
        None => {}
    }

    let key = format!(
        "lifelog/{}/{}/{id}.{ext}",
        user.user_id,
        started_at.format("%Y-%m-%d")
    );
    let bytes = body.len() as i32;
    let (client, bucket) = match s3_client(pool).await {
        Ok(v) => v,
        Err(e) => return failed(e),
    };
    if let Err(e) = client
        .put_object()
        .bucket(&bucket)
        .key(&key)
        .body(ByteStream::from(body.to_vec()))
        .content_type(mime)
        .send()
        .await
    {
        return failed(format!("clip upload failed: {e}"));
    }

    if let Err(e) = sqlx::query(
        "INSERT INTO db_lifelog_clips \
         (id, user_id, started_at, duration_ms, bytes, mime, storage_key, source, folder, name) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) ON CONFLICT (id) DO NOTHING",
    )
    .bind(id)
    .bind(&user.user_id)
    .bind(started_at)
    .bind(duration_ms)
    .bind(bytes)
    .bind(mime)
    .bind(&key)
    .bind(source)
    .bind(&folder)
    .bind(&name)
    .execute(pool)
    .await
    {
        return failed(e);
    }
    HttpResponse::Created().json(json!({ "id": id, "stored": true }))
}

/// GET /lifelog/days?tz=Asia/Bangkok&limit=60 — the days with something in them, newest first:
/// the clips (how many, how long in all), the photos from the phone's folders, and (when the user
/// keeps them in, `db_lifelog_settings.chat_photos`) the Inbox's photos; the first and the last.
pub async fn days(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    query: web::Query<DaysQuery>,
) -> HttpResponse {
    if !check_permission(&user, READ) {
        return forbidden(READ);
    }
    let tz = match zone(query.tz.as_deref()) {
        Ok(tz) => tz,
        Err(r) => return r,
    };
    let limit = query.limit.unwrap_or(60).clamp(1, 366);
    match sqlx::query_as::<_, Day>(&format!(
        "WITH chat AS (SELECT COALESCE((SELECT chat_photos FROM db_lifelog_settings WHERE user_id = $1), FALSE) AS shown), \
         ev AS ( \
           SELECT started_at AS at, 1 AS clip, duration_ms::bigint AS ms, bytes::bigint AS bytes, 0 AS photo, 0 AS chat \
             FROM db_lifelog_clips WHERE user_id = $1 \
           UNION ALL SELECT taken_at, 0, 0, bytes, 1, 0 FROM db_lifelog_photos WHERE user_id = $1 \
           UNION ALL SELECT i.at, 0, 0, 0, 0, 1 FROM {CHAT_PHOTOS_FROM} CROSS JOIN chat WHERE chat.shown AND {CHAT_PHOTOS_WHERE} \
         ) \
         SELECT (at AT TIME ZONE $2)::date AS day, SUM(clip)::bigint AS clips, SUM(ms)::bigint AS duration_ms, \
                SUM(bytes)::bigint AS bytes, SUM(photo)::bigint AS photos, SUM(chat)::bigint AS chat_photos, \
                MIN(at) AS first_at, MAX(at) AS last_at \
         FROM ev GROUP BY 1 ORDER BY 1 DESC LIMIT $3"
    ))
    .bind(&user.user_id)
    .bind(tz.name())
    .bind(limit)
    .fetch_all(pool.get_ref())
    .await
    {
        Ok(rows) => HttpResponse::Ok().json(rows),
        Err(e) => failed(e),
    }
}

/// The Inbox's photos of user `$1` (sent and received, not Gmail's: a mail's pictures are mostly
/// logos), one row each: `i` the message, `c` its chat, `m` the photo's entry in its `media`.
pub(super) const CHAT_PHOTOS_FROM: &str = "db_pigeon_items i \
    JOIN db_pigeon_conversations c ON c.id = i.conversation_id \
    CROSS JOIN LATERAL jsonb_array_elements(i.media) m";
pub(super) const CHAT_PHOTOS_WHERE: &str =
    "c.user_id = $1 AND c.connector <> 'gmail' AND m->>'kind' = 'image' AND m->>'status' = 'stored'";

/// GET /lifelog/clips?day=2026-12-12&tz=Asia/Bangkok — one day's clips, in the order they
/// were recorded.
pub async fn clips(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    query: web::Query<ClipsQuery>,
) -> HttpResponse {
    if !check_permission(&user, READ) {
        return forbidden(READ);
    }
    let tz = match zone(query.tz.as_deref()) {
        Ok(tz) => tz,
        Err(r) => return r,
    };
    match sqlx::query_as::<_, Clip>(&format!(
        "SELECT {FIELDS} FROM db_lifelog_clips \
         WHERE user_id = $1 AND (started_at AT TIME ZONE $2)::date = $3 \
         ORDER BY started_at"
    ))
    .bind(&user.user_id)
    .bind(tz.name())
    .bind(query.day)
    .fetch_all(pool.get_ref())
    .await
    {
        Ok(rows) => HttpResponse::Ok().json(rows),
        Err(e) => failed(e),
    }
}

async fn key_of(pool: &DbPool, user: &AuthenticatedUser, id: Uuid) -> Result<String, HttpResponse> {
    match sqlx::query_scalar::<_, String>(
        "SELECT storage_key FROM db_lifelog_clips WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(&user.user_id)
    .fetch_optional(pool)
    .await
    {
        Ok(Some(key)) => Ok(key),
        Ok(None) => Err(HttpResponse::NotFound().json(json!({ "error": "no such clip" }))),
        Err(e) => Err(failed(e)),
    }
}

/// GET /lifelog/clips/{id}/audio — a link to the clip's audio, good for an hour.
pub async fn audio_url(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    path: web::Path<Uuid>,
) -> HttpResponse {
    if !check_permission(&user, READ) {
        return forbidden(READ);
    }
    let pool = pool.get_ref();
    let id = path.into_inner();
    let key = match key_of(pool, &user, id).await {
        Ok(k) => k,
        Err(r) => return r,
    };
    match sqlx::query_scalar::<_, bool>("SELECT audio_deleted_at IS NOT NULL FROM db_lifelog_clips WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
    {
        Ok(true) => return HttpResponse::Gone().json(json!({ "error": "audio deleted" })),
        Ok(false) => {}
        Err(e) => return failed(e),
    }
    let (client, bucket) = match s3_client(pool).await {
        Ok(v) => v,
        Err(e) => return failed(e),
    };
    match download_url(pool, &client, &bucket, &key, AUDIO_LINK_SECS).await {
        Ok((url, expires_at)) => HttpResponse::Ok().json(json!({ "url": url, "expires_at": expires_at })),
        Err(e) => failed(e),
    }
}

/// DELETE /lifelog/clips/{id} — the clip and its audio, for good.
pub async fn delete_clip(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    path: web::Path<Uuid>,
) -> HttpResponse {
    if !check_permission(&user, WRITE) {
        return forbidden(WRITE);
    }
    let pool = pool.get_ref();
    let id = path.into_inner();
    let key = match key_of(pool, &user, id).await {
        Ok(k) => k,
        Err(r) => return r,
    };
    let (client, bucket) = match s3_client(pool).await {
        Ok(v) => v,
        Err(e) => return failed(e),
    };
    if let Err(e) = client.delete_object().bucket(&bucket).key(&key).send().await {
        return failed(format!("clip delete failed: {e}"));
    }
    match sqlx::query("DELETE FROM db_lifelog_clips WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(&user.user_id)
        .execute(pool)
        .await
    {
        Ok(_) => HttpResponse::NoContent().finish(),
        Err(e) => failed(e),
    }
}

/// POST /lifelog/events — the phone's engine log: each event (a clip opened or closed, rest
/// entered or left and why, a minute's loudness and noise floor, the phone moved, the screen…)
/// goes to clicklog, category `lifelog`, its fields in the attributes. Nothing is stored here.
pub async fn events(user: AuthenticatedUser, body: web::Json<EventBatch>) -> HttpResponse {
    if !check_permission(&user, WRITE) {
        return forbidden(WRITE);
    }
    let EventBatch { app_version, events } = body.into_inner();
    if events.len() > MAX_EVENTS {
        return bad(format!("{MAX_EVENTS} events at most in a batch"));
    }
    let n = events.len();
    for ev in events {
        let Some(at) = chrono::DateTime::from_timestamp_millis(ev.ts) else {
            continue;
        };
        let mut event = Event::new("lifelog", &ev.kind.chars().take(64).collect::<String>(), Severity::Info)
            .source("mobile")
            .user(&user)
            .attrs(serde_json::Value::Object(ev.attrs));
        event.ts = at.format("%Y-%m-%d %H:%M:%S%.3f").to_string();
        if !app_version.is_empty() {
            event.app_version = app_version.chars().take(32).collect();
        }
        event.emit();
    }
    HttpResponse::Ok().json(json!({ "taken": n }))
}
