//! The lifelog's photos: the ones from the phone's folders (`put_photo`: made smaller on the
//! phone, stored, then described by the model that sees images, Pigeon's eyes, `llm::look`), and
//! the Inbox's (`chat_photos`: sent and received in the chats, already described by Pigeon), the
//! latter only while the user keeps them in (`settings`).

use std::sync::LazyLock;

use actix_web::{http::header, web, HttpRequest, HttpResponse};
use aws_sdk_s3::primitives::ByteStream;
use base64::Engine;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;
use uuid::Uuid;

use crate::apps::auth::middleware::check_permission;
use crate::apps::auth::models::AuthenticatedUser;
use crate::apps::pigeon::ai::llm;
use crate::apps::storage::handlers::{download_url, s3_client};
use crate::db::db::DbPool;

use super::handlers::{bad, failed, forbidden, zone, CHAT_PHOTOS_FROM, CHAT_PHOTOS_WHERE, READ, WRITE};

/// The phone sends a photo at most 1280 px a side as a JPEG: a few hundred KB.
pub const MAX_PHOTO_BYTES: usize = 10 * 1024 * 1024;
const MIME: &str = "image/jpeg";
/// How long a photo's link holds.
const LINK_SECS: i64 = 3600;
/// The most of a description kept.
const SEEN_CHARS: usize = 900;
/// How many photos are described at once.
static LOOKING: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(2));

const PROMPT: &str = "A photo from someone's phone, for the diary of their day. Describe it in English, in one to \
three short sentences: what kind it is (a photo, a selfie, a screenshot of a chat or an app, a document, a receipt), \
where it seems to be and what is going on, what matters for remembering the day. Copy any words written in it as \
they are, in their language (the main ones, a few lines at most: a sign, a receipt's shop and total, a ticket). \
Never say who a person is from their face: \"a man\", \"two women\". No preamble, nothing about yourself.";

#[derive(Debug, Deserialize)]
pub struct PutPhotoQuery {
    pub taken_at: DateTime<Utc>,
    pub folder: Option<String>,
    pub name: Option<String>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct DayQuery {
    pub day: NaiveDate,
    pub tz: Option<String>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct Photo {
    pub id: Uuid,
    pub taken_at: DateTime<Utc>,
    pub folder: Option<String>,
    pub name: Option<String>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// Where it was taken, in words, from OpenStreetMap (`lat`/`lon`); null until resolved.
    pub place: Option<String>,
    pub seen: Option<String>,
    pub seen_status: String,
    /// When the image was deleted from S3 after LIFELOG_DATA_KEEP_DAYS; null while it's there.
    pub image_deleted_at: Option<DateTime<Utc>>,
    #[serde(skip)]
    pub storage_key: String,
    /// A link to the image, good for an hour.
    #[sqlx(skip)]
    pub url: Option<String>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct ChatPhoto {
    /// The message, and the photo's id in it.
    pub item_id: Uuid,
    pub media_id: String,
    pub at: DateTime<Utc>,
    /// in (received) or out (sent).
    pub direction: String,
    pub connector: String,
    /// Who the chat is with: the person's name, else the chat's.
    pub chat: Option<String>,
    pub seen: Option<String>,
    #[serde(skip)]
    pub key: Option<String>,
    #[sqlx(skip)]
    pub url: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Settings {
    pub chat_photos: bool,
}

fn clip_chars(s: &str, n: usize) -> String {
    s.trim().chars().take(n).collect()
}

/// PUT /lifelog/photos/{id}?taken_at=…[&folder=…&name=…&width=…&height=…&lat=…&lon=…] — one
/// photo (`Content-Type: image/jpeg`), stored, then described in the background. The id is the
/// phone's: sent again, nothing changes.
pub async fn put_photo(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    req: HttpRequest,
    path: web::Path<Uuid>,
    query: web::Query<PutPhotoQuery>,
    body: web::Bytes,
) -> HttpResponse {
    if !check_permission(&user, WRITE) {
        return forbidden(WRITE);
    }
    let pool = pool.get_ref();
    let id = path.into_inner();
    let q = query.into_inner();
    let mime = req.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    if mime != MIME {
        return bad(format!("the photo must be {MIME}, not {mime:?}"));
    }
    if body.is_empty() {
        return bad("the photo is empty");
    }
    if q.taken_at > Utc::now() + Duration::days(1) {
        return bad("taken_at is in the future");
    }
    let place = match (q.lat, q.lon) {
        (Some(lat), Some(lon)) if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) => Some((lat, lon)),
        (None, None) => None,
        _ => return bad("lat and lon go together, as a place on Earth"),
    };

    let owner: Option<String> = match sqlx::query_scalar("SELECT user_id FROM db_lifelog_photos WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
    {
        Ok(v) => v,
        Err(e) => return failed(e),
    };
    match owner {
        Some(o) if o == user.user_id => return HttpResponse::Ok().json(json!({ "id": id, "stored": false })),
        Some(_) => return HttpResponse::Conflict().json(json!({ "error": "this photo id is taken" })),
        None => {}
    }

    let key = format!("lifelog/{}/{}/{id}.jpg", user.user_id, q.taken_at.format("%Y-%m-%d"));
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
        return failed(format!("photo upload failed: {e}"));
    }
    let name = |s: Option<String>| s.map(|v| clip_chars(&v, 255)).filter(|v| !v.is_empty());
    if let Err(e) = sqlx::query(
        "INSERT INTO db_lifelog_photos (id, user_id, taken_at, folder, name, width, height, bytes, storage_key, lat, lon) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) ON CONFLICT (id) DO NOTHING",
    )
    .bind(id)
    .bind(&user.user_id)
    .bind(q.taken_at)
    .bind(name(q.folder))
    .bind(name(q.name))
    .bind(q.width)
    .bind(q.height)
    .bind(body.len() as i32)
    .bind(&key)
    .bind(place.map(|p| p.0))
    .bind(place.map(|p| p.1))
    .execute(pool)
    .await
    {
        return failed(e);
    }

    let pool = pool.clone();
    let describe_pool = pool.clone();
    let bytes = body.to_vec();
    // On this worker's own thread: a model call can't go to another (see pigeon::see).
    actix_web::rt::spawn(async move { describe(&describe_pool, id, bytes).await });
    if let Some((lat, lon)) = place {
        let user_id = user.user_id.clone();
        actix_web::rt::spawn(async move {
            super::places::resolve_and_store(&pool, &user_id, id, lat, lon).await;
        });
    }
    HttpResponse::Created().json(json!({ "id": id, "stored": true }))
}

/// What the photo shows, in the model's words, kept on its row.
async fn describe(pool: &DbPool, id: Uuid, bytes: Vec<u8>) {
    if !llm::can_see(pool).await {
        let _ = sqlx::query("UPDATE db_lifelog_photos SET seen_status = 'skipped', seen_error = $2 WHERE id = $1")
            .bind(id)
            .bind("no model that sees images (Inbox settings → Pigeon's brain)")
            .execute(pool)
            .await;
        return;
    }
    let Ok(_turn) = LOOKING.acquire().await else { return };
    let url = format!("data:{MIME};base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes));
    let result = llm::look(pool, PROMPT, "A photo from the phone.", &url).await;
    let (status, seen, error) = match result {
        Ok(text) if !text.trim().is_empty() => ("done", Some(clip_chars(&text, SEEN_CHARS)), None),
        Ok(_) => ("failed", None, Some("the model said nothing".to_string())),
        Err(e) => ("failed", None, Some(format!("{e:#}"))),
    };
    if let Some(e) = &error {
        log::info!("lifelog photo {id}: {e}");
    }
    let _ = sqlx::query("UPDATE db_lifelog_photos SET seen_status = $2, seen = $3, seen_error = $4 WHERE id = $1")
        .bind(id)
        .bind(status)
        .bind(seen)
        .bind(error)
        .execute(pool)
        .await;
}

pub(super) async fn link(pool: &DbPool, key: &str) -> Option<String> {
    let (client, bucket) = s3_client(pool).await.ok()?;
    download_url(pool, &client, &bucket, key, LINK_SECS).await.ok().map(|(url, _)| url)
}

/// GET /lifelog/photos?day=2026-12-12&tz=Asia/Bangkok — one day's photos from the phone, in the
/// order they were taken, each with a link to it and what it shows.
pub async fn photos(user: AuthenticatedUser, pool: web::Data<DbPool>, query: web::Query<DayQuery>) -> HttpResponse {
    if !check_permission(&user, READ) {
        return forbidden(READ);
    }
    let tz = match zone(query.tz.as_deref()) {
        Ok(tz) => tz,
        Err(r) => return r,
    };
    let pool = pool.get_ref();
    let mut rows = match sqlx::query_as::<_, Photo>(
        "SELECT id, taken_at, folder, name, width, height, lat, lon, place, seen, seen_status, image_deleted_at, storage_key \
         FROM db_lifelog_photos WHERE user_id = $1 AND (taken_at AT TIME ZONE $2)::date = $3 ORDER BY taken_at",
    )
    .bind(&user.user_id)
    .bind(tz.name())
    .bind(query.day)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(e) => return failed(e),
    };
    for p in &mut rows {
        if p.image_deleted_at.is_none() {
            p.url = link(pool, &p.storage_key).await;
        }
    }
    HttpResponse::Ok().json(rows)
}

/// GET /lifelog/chat-photos?day=…&tz=… — one day's photos sent and received in the Inbox's
/// chats, as Pigeon saw them; none while the user keeps them out (`settings`).
pub async fn chat_photos(user: AuthenticatedUser, pool: web::Data<DbPool>, query: web::Query<DayQuery>) -> HttpResponse {
    if !check_permission(&user, READ) {
        return forbidden(READ);
    }
    let tz = match zone(query.tz.as_deref()) {
        Ok(tz) => tz,
        Err(r) => return r,
    };
    let pool = pool.get_ref();
    match read_settings(pool, &user.user_id).await {
        Ok(s) if s.chat_photos => {}
        Ok(_) => return HttpResponse::Ok().json(Vec::<ChatPhoto>::new()),
        Err(e) => return failed(e),
    }
    let mut rows = match sqlx::query_as::<_, ChatPhoto>(&format!(
        "SELECT i.id AS item_id, m->>'id' AS media_id, i.at, i.direction, c.connector, \
                COALESCE(ct.name, c.title, i.sender_name) AS chat, m->>'seen' AS seen, m->>'key' AS key \
         FROM {CHAT_PHOTOS_FROM} LEFT JOIN db_pigeon_contacts ct ON ct.id = c.contact_id \
         WHERE {CHAT_PHOTOS_WHERE} AND (i.at AT TIME ZONE $2)::date = $3 ORDER BY i.at"
    ))
    .bind(&user.user_id)
    .bind(tz.name())
    .bind(query.day)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(e) => return failed(e),
    };
    for p in &mut rows {
        if let Some(key) = &p.key {
            p.url = link(pool, key).await;
        }
    }
    HttpResponse::Ok().json(rows)
}

/// DELETE /lifelog/photos/{id} — the photo and its image, for good (the phone's own stays).
pub async fn delete_photo(user: AuthenticatedUser, pool: web::Data<DbPool>, path: web::Path<Uuid>) -> HttpResponse {
    if !check_permission(&user, WRITE) {
        return forbidden(WRITE);
    }
    let pool = pool.get_ref();
    let id = path.into_inner();
    let key: Option<String> =
        match sqlx::query_scalar("SELECT storage_key FROM db_lifelog_photos WHERE id = $1 AND user_id = $2")
            .bind(id)
            .bind(&user.user_id)
            .fetch_optional(pool)
            .await
        {
            Ok(k) => k,
            Err(e) => return failed(e),
        };
    let Some(key) = key else {
        return HttpResponse::NotFound().json(json!({ "error": "no such photo" }));
    };
    let (client, bucket) = match s3_client(pool).await {
        Ok(v) => v,
        Err(e) => return failed(e),
    };
    if let Err(e) = client.delete_object().bucket(&bucket).key(&key).send().await {
        return failed(format!("photo delete failed: {e}"));
    }
    match sqlx::query("DELETE FROM db_lifelog_photos WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(&user.user_id)
        .execute(pool)
        .await
    {
        Ok(_) => HttpResponse::NoContent().finish(),
        Err(e) => failed(e),
    }
}

async fn read_settings(pool: &DbPool, user: &str) -> Result<Settings, sqlx::Error> {
    let chat_photos: Option<bool> = sqlx::query_scalar("SELECT chat_photos FROM db_lifelog_settings WHERE user_id = $1")
        .bind(user)
        .fetch_optional(pool)
        .await?;
    Ok(Settings { chat_photos: chat_photos.unwrap_or(false) })
}

/// GET /lifelog/settings — the lifelog's choices kept in the vault.
pub async fn get_settings(user: AuthenticatedUser, pool: web::Data<DbPool>) -> HttpResponse {
    if !check_permission(&user, READ) {
        return forbidden(READ);
    }
    match read_settings(pool.get_ref(), &user.user_id).await {
        Ok(s) => HttpResponse::Ok().json(s),
        Err(e) => failed(e),
    }
}

/// PUT /lifelog/settings {chat_photos} — the Inbox's photos in the days, or not.
pub async fn put_settings(user: AuthenticatedUser, pool: web::Data<DbPool>, body: web::Json<Settings>) -> HttpResponse {
    if !check_permission(&user, WRITE) {
        return forbidden(WRITE);
    }
    match sqlx::query(
        "INSERT INTO db_lifelog_settings (user_id, chat_photos) VALUES ($1, $2) \
         ON CONFLICT (user_id) DO UPDATE SET chat_photos = $2, updated_at = NOW()",
    )
    .bind(&user.user_id)
    .bind(body.chat_photos)
    .execute(pool.get_ref())
    .await
    {
        Ok(_) => HttpResponse::Ok().json(body.into_inner()),
        Err(e) => failed(e),
    }
}
