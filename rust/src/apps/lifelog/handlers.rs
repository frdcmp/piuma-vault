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

use super::models::{Clip, ClipsQuery, Day, DaysQuery, PutClipQuery};

const READ: &str = "recorder.read";
const WRITE: &str = "recorder.write";

/// The phone closes a clip at ten minutes (about 2.4 MB at 32 kbps): room to spare.
pub const MAX_CLIP_BYTES: usize = 20 * 1024 * 1024;
/// The one format the phone records in: AAC in an MP4 container.
const MIME: &str = "audio/mp4";
/// How long a clip's audio link holds.
const AUDIO_LINK_SECS: i64 = 3600;

const FIELDS: &str = "id, started_at, duration_ms, bytes, mime, created_at";

fn forbidden(scope: &str) -> HttpResponse {
    HttpResponse::Forbidden().json(json!({ "error": format!("{scope} permission required") }))
}

fn bad(msg: impl Into<String>) -> HttpResponse {
    HttpResponse::BadRequest().json(json!({ "error": msg.into() }))
}

fn failed(msg: impl std::fmt::Display) -> HttpResponse {
    log::error!("lifelog: {msg}");
    HttpResponse::InternalServerError().json(json!({ "error": msg.to_string() }))
}

fn zone(tz: Option<&str>) -> Result<Tz, HttpResponse> {
    match tz {
        None => Ok(Tz::UTC),
        Some(name) => name.parse().map_err(|_| bad(format!("unknown time zone: {name}"))),
    }
}

/// PUT /lifelog/clips/{id}?started_at=…&duration_ms=… — one clip, the audio as the body
/// (`Content-Type: audio/mp4`). The id is the phone's: sent again, the clip is already here
/// and nothing changes.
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
    let PutClipQuery { started_at, duration_ms } = query.into_inner();

    let mime = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if mime != MIME {
        return bad(format!("the audio must be {MIME}, not {mime:?}"));
    }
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
        "lifelog/{}/{}/{id}.m4a",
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
        .content_type(MIME)
        .send()
        .await
    {
        return failed(format!("clip upload failed: {e}"));
    }

    if let Err(e) = sqlx::query(
        "INSERT INTO db_lifelog_clips (id, user_id, started_at, duration_ms, bytes, mime, storage_key) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (id) DO NOTHING",
    )
    .bind(id)
    .bind(&user.user_id)
    .bind(started_at)
    .bind(duration_ms)
    .bind(bytes)
    .bind(MIME)
    .bind(&key)
    .execute(pool)
    .await
    {
        return failed(e);
    }
    HttpResponse::Created().json(json!({ "id": id, "stored": true }))
}

/// GET /lifelog/days?tz=Asia/Bangkok&limit=60 — the days with clips, newest first: how many,
/// how long in all, the first and the last.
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
    match sqlx::query_as::<_, Day>(
        "SELECT (started_at AT TIME ZONE $2)::date AS day, COUNT(*) AS clips, \
                SUM(duration_ms)::bigint AS duration_ms, SUM(bytes)::bigint AS bytes, \
                MIN(started_at) AS first_at, MAX(started_at) AS last_at \
         FROM db_lifelog_clips WHERE user_id = $1 \
         GROUP BY 1 ORDER BY 1 DESC LIMIT $3",
    )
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
    let key = match key_of(pool, &user, path.into_inner()).await {
        Ok(k) => k,
        Err(r) => return r,
    };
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
