//! Lifelog read tools — one day's evidence for the agent: recordings (clips with their
//! transcripts), photos from the phone's folders (with what they show) and, when the user
//! keeps them in, the Inbox's photos (with what they show).

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{json, Value};
use sqlx::FromRow;
use uuid::Uuid;

use super::*;
use crate::db::db::DbPool;

pub fn defs() -> Vec<(&'static str, &'static str, Value)> {
    vec![(
        "lifelog_day",
        "Read one day's lifelog evidence: the sound recorded through the day (clips with their transcripts), the photos from the phone's folders (with what each shows and, when known, the place it was taken), and the Inbox's chat photos (with what each shows) when enabled. Use this to reconstruct a day for the diary; pass the day and the user's IANA timezone.",
        json!({
            "type": "object",
            "properties": {
                "day": { "type": "string", "description": "local date, YYYY-MM-DD" },
                "tz": { "type": "string", "description": "IANA timezone, e.g. Asia/Bangkok (default UTC)" }
            },
            "required": ["day"]
        }),
    )]
}

#[derive(FromRow)]
struct ClipRow {
    id: Uuid,
    started_at: DateTime<Utc>,
    duration_ms: i32,
    source: String,
    folder: Option<String>,
    name: Option<String>,
    transcript_status: String,
    transcript: Option<Value>,
    audio_deleted_at: Option<DateTime<Utc>>,
}

#[derive(FromRow)]
struct PhotoRow {
    id: Uuid,
    taken_at: DateTime<Utc>,
    folder: Option<String>,
    name: Option<String>,
    seen: Option<String>,
    seen_status: String,
    image_deleted_at: Option<DateTime<Utc>>,
    lat: Option<f64>,
    lon: Option<f64>,
    place: Option<String>,
}

#[derive(FromRow)]
struct ChatPhotoRow {
    at: DateTime<Utc>,
    direction: String,
    connector: String,
    chat: Option<String>,
    seen: Option<String>,
}

fn transcript_text(transcript: Option<&Value>) -> Option<String> {
    let transcript = transcript?;
    if let Some(segments) = transcript
        .get("segments")
        .and_then(|v| v.as_array())
        .filter(|s| !s.is_empty())
    {
        let lines: Vec<String> = segments
            .iter()
            .filter_map(|s| {
                let text = s.get("text").and_then(|v| v.as_str()).unwrap_or("").trim();
                if text.is_empty() {
                    return None;
                }
                Some(match s.get("speaker").and_then(|v| v.as_str()) {
                    Some(who) => format!("{who}: {text}"),
                    None => text.to_string(),
                })
            })
            .collect();
        if !lines.is_empty() {
            return Some(lines.join("\n"));
        }
    }
    transcript
        .get("text")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn day_and_tz(args: &Value) -> Result<(NaiveDate, String), String> {
    let day = req_str(args, "day")?;
    let day = NaiveDate::parse_from_str(&day, "%Y-%m-%d")
        .map_err(|_| "`day` must be YYYY-MM-DD".to_string())?;
    let tz = opt_string(args, "tz").unwrap_or_else(|| "UTC".to_string());
    let tz = tz.trim().to_string();
    if tz.parse::<chrono_tz::Tz>().is_err() {
        return Err(format!("unknown time zone: {tz}"));
    }
    Ok((day, tz))
}

pub async fn lifelog_day(pool: &DbPool, user_id: &str, args: &Value) -> Result<Value, String> {
    let (day, tz) = day_and_tz(args)?;

    let clips: Vec<ClipRow> = sqlx::query_as(
        "SELECT id, started_at, duration_ms, source, folder, name, transcript_status, transcript, audio_deleted_at \
         FROM db_lifelog_clips WHERE user_id = $1 AND (started_at AT TIME ZONE $2)::date = $3 \
         ORDER BY started_at",
    )
    .bind(user_id)
    .bind(&tz)
    .bind(day)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("lifelog clips failed: {e}"))?;

    let photos: Vec<PhotoRow> = sqlx::query_as(
        "SELECT id, taken_at, folder, name, seen, seen_status, image_deleted_at, lat, lon, place \
         FROM db_lifelog_photos WHERE user_id = $1 AND (taken_at AT TIME ZONE $2)::date = $3 \
         ORDER BY taken_at",
    )
    .bind(user_id)
    .bind(&tz)
    .bind(day)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("lifelog photos failed: {e}"))?;

    let chat_on: bool =
        sqlx::query_scalar::<_, bool>("SELECT chat_photos FROM db_lifelog_settings WHERE user_id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| format!("lifelog settings failed: {e}"))?
            .unwrap_or(false);

    let chat_photos: Vec<ChatPhotoRow> = if chat_on {
        sqlx::query_as(
            "SELECT i.at, i.direction, c.connector, \
                    COALESCE(ct.name, c.title, i.sender_name) AS chat, m->>'seen' AS seen \
             FROM db_pigeon_items i \
             JOIN db_pigeon_conversations c ON c.id = i.conversation_id \
             LEFT JOIN db_pigeon_contacts ct ON ct.id = c.contact_id \
             CROSS JOIN LATERAL jsonb_array_elements(i.media) m \
             WHERE c.user_id = $1 AND c.connector <> 'gmail' \
               AND m->>'kind' = 'image' AND m->>'status' = 'stored' \
               AND (i.at AT TIME ZONE $2)::date = $3 \
             ORDER BY i.at",
        )
        .bind(user_id)
        .bind(&tz)
        .bind(day)
        .fetch_all(pool)
        .await
        .map_err(|e| format!("lifelog chat photos failed: {e}"))?
    } else {
        Vec::new()
    };

    let clip_count = clips.len();
    let photo_count = photos.len();
    let chat_count = chat_photos.len();

    let clips: Vec<Value> = clips
        .into_iter()
        .map(|c| {
            json!({
                "id": c.id,
                "started_at": c.started_at,
                "duration_ms": c.duration_ms,
                "source": c.source,
                "folder": c.folder,
                "name": c.name,
                "transcript_status": c.transcript_status,
                "text": transcript_text(c.transcript.as_ref()),
                "audio_deleted": c.audio_deleted_at.is_some(),
            })
        })
        .collect();

    let photos: Vec<Value> = photos
        .into_iter()
        .map(|p| {
            json!({
                "id": p.id,
                "taken_at": p.taken_at,
                "folder": p.folder,
                "name": p.name,
                "seen": p.seen,
                "seen_status": p.seen_status,
                "image_deleted": p.image_deleted_at.is_some(),
                "lat": p.lat,
                "lon": p.lon,
                "place": p.place,
            })
        })
        .collect();

    let chat_photos: Vec<Value> = chat_photos
        .into_iter()
        .map(|p| {
            json!({
                "at": p.at,
                "direction": p.direction,
                "connector": p.connector,
                "chat": p.chat,
                "seen": p.seen,
            })
        })
        .collect();

    Ok(json!({
        "day": day,
        "timezone": tz,
        "clips": clips,
        "photos": photos,
        "chat_photos_enabled": chat_on,
        "chat_photos": chat_photos,
        "counts": {
            "clips": clip_count,
            "photos": photo_count,
            "chat_photos": chat_count,
        },
    }))
}
