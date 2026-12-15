//! Lifelog read tools — one day's evidence for the agent: recordings (clips with their
//! transcripts), photos from the phone's folders (with what they show), when the user keeps
//! them in the Inbox's photos (with what they show), and the Inbox's emails and chat messages
//! of the day (with their text and files).

use std::collections::HashMap;

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{json, Value};
use sqlx::FromRow;
use uuid::Uuid;

use super::*;
use crate::db::db::DbPool;

/// The most rows read for one kind of Pigeon item in a day, so a runaway import can't blow
/// up the tool's result. A normal day is far below this.
const MAX_PIGEON_ITEMS: i64 = 1000;
const EMAIL_EXCERPT_CHARS: usize = 600;
const CHAT_EXCERPT_CHARS: usize = 500;
const FILE_TEXT_CHARS: usize = 300;

pub fn defs() -> Vec<(&'static str, &'static str, Value)> {
    vec![(
        "lifelog_day",
        "Read one day's lifelog evidence: the sound recorded through the day (clips with their transcripts), the photos from the phone's folders (with what each shows and, when known, the place it was taken), the Inbox's chat photos (with what each shows) when enabled, and the Inbox's Gmail emails and other chat messages for the day (sender, subject or text, files with their transcripts or descriptions). Use this to reconstruct a day for the diary; pass the day and the user's IANA timezone.",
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

#[derive(FromRow)]
struct PigeonEmailRow {
    at: DateTime<Utc>,
    direction: String,
    sender: Option<String>,
    sender_name: Option<String>,
    contact_name: Option<String>,
    subject: Option<String>,
    body: String,
    media: Value,
    kind: Option<String>,
}

#[derive(FromRow)]
struct PigeonChatRow {
    conversation_id: Uuid,
    connector: String,
    chat: Option<String>,
    title: Option<String>,
    kind: Option<String>,
    at: DateTime<Utc>,
    direction: String,
    sender: Option<String>,
    sender_name: Option<String>,
    body: String,
    media: Value,
}

struct ChatGroup {
    connector: String,
    with: String,
    title: Option<String>,
    kind: Option<String>,
    messages: Vec<Value>,
}

fn clip_words(text: &str, max: usize) -> String {
    let squeezed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if squeezed.chars().count() <= max {
        squeezed
    } else {
        format!("{}…", squeezed.chars().take(max).collect::<String>())
    }
}

/// A message's files, just what tells the diary something: kind, name, a voice note's
/// transcript and an image's description. Ephemeral entries have no kind and are left out.
fn file_summaries(media: &Value) -> Vec<Value> {
    let Some(list) = media.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|m| {
            let kind = m.get("kind").and_then(Value::as_str)?;
            let mut f = serde_json::Map::new();
            f.insert("kind".into(), json!(kind));
            if let Some(name) = m
                .get("name")
                .and_then(Value::as_str)
                .or_else(|| m.get("label").and_then(Value::as_str))
            {
                f.insert("name".into(), json!(name));
            }
            for key in ["transcript", "seen"] {
                if let Some(text) = m.get(key).and_then(Value::as_str) {
                    let text = clip_words(text, FILE_TEXT_CHARS);
                    if !text.is_empty() {
                        f.insert(key.into(), json!(text));
                    }
                }
            }
            Some(Value::Object(f))
        })
        .collect()
}

fn message_from(direction: &str, sender_name: Option<&str>, sender: Option<&str>) -> String {
    if direction == "out" {
        "me".to_string()
    } else {
        sender_name
            .or(sender)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("them")
            .to_string()
    }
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

    let chat_on: bool = sqlx::query_scalar::<_, bool>(
        "SELECT chat_photos FROM db_lifelog_settings WHERE user_id = $1",
    )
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

    let mut email_rows: Vec<PigeonEmailRow> = sqlx::query_as(
        "SELECT i.at, i.direction, i.sender, i.sender_name, ct.name AS contact_name, \
                i.subject, i.body, i.media, c.kind \
         FROM db_pigeon_items i \
         JOIN db_pigeon_conversations c ON c.id = i.conversation_id \
         LEFT JOIN db_pigeon_contacts ct ON ct.id = c.contact_id \
         WHERE c.user_id = $1 AND c.connector = 'gmail' \
           AND (i.at AT TIME ZONE $2)::date = $3 \
         ORDER BY i.at LIMIT $4",
    )
    .bind(user_id)
    .bind(&tz)
    .bind(day)
    .bind(MAX_PIGEON_ITEMS + 1)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("lifelog emails failed: {e}"))?;

    let mut chat_rows: Vec<PigeonChatRow> = sqlx::query_as(
        "SELECT i.conversation_id, c.connector, \
                COALESCE(ct.name, c.title, i.sender_name) AS chat, c.title, c.kind, \
                i.at, i.direction, i.sender, i.sender_name, i.body, i.media \
         FROM db_pigeon_items i \
         JOIN db_pigeon_conversations c ON c.id = i.conversation_id \
         LEFT JOIN db_pigeon_contacts ct ON ct.id = c.contact_id \
         WHERE c.user_id = $1 AND c.connector <> 'gmail' \
           AND (i.at AT TIME ZONE $2)::date = $3 \
         ORDER BY i.at LIMIT $4",
    )
    .bind(user_id)
    .bind(&tz)
    .bind(day)
    .bind(MAX_PIGEON_ITEMS + 1)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("lifelog chat messages failed: {e}"))?;

    let mut pigeon_truncated = false;
    if email_rows.len() as i64 > MAX_PIGEON_ITEMS {
        email_rows.truncate(MAX_PIGEON_ITEMS as usize);
        pigeon_truncated = true;
    }
    if chat_rows.len() as i64 > MAX_PIGEON_ITEMS {
        chat_rows.truncate(MAX_PIGEON_ITEMS as usize);
        pigeon_truncated = true;
    }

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

    let email_count = email_rows.len();
    let emails: Vec<Value> = email_rows
        .into_iter()
        .map(
            |PigeonEmailRow {
                 at,
                 direction,
                 sender,
                 sender_name,
                 contact_name,
                 subject,
                 body,
                 media,
                 kind,
             }| {
                let from = message_from(
                    &direction,
                    sender_name.as_deref().or(contact_name.as_deref()),
                    sender.as_deref(),
                );
                let files = file_summaries(&media);
                let mut email = json!({
                    "at": at,
                    "direction": direction,
                    "from": from,
                    "subject": subject,
                    "excerpt": clip_words(&body, EMAIL_EXCERPT_CHARS),
                });
                if let Some(kind) = kind.filter(|k| !k.trim().is_empty()) {
                    email["kind"] = json!(kind);
                }
                if !files.is_empty() {
                    email["files"] = json!(files);
                }
                email
            },
        )
        .collect();

    let mut groups: Vec<ChatGroup> = Vec::new();
    let mut group_index: HashMap<Uuid, usize> = HashMap::new();
    let mut chat_message_count = 0usize;
    for row in chat_rows {
        let PigeonChatRow {
            conversation_id,
            connector,
            chat,
            title,
            kind,
            at,
            direction,
            sender,
            sender_name,
            body,
            media,
        } = row;
        let pos = *group_index.entry(conversation_id).or_insert_with(|| {
            let with = chat
                .filter(|s| !s.trim().is_empty())
                .or_else(|| title.clone().filter(|s| !s.trim().is_empty()))
                .unwrap_or_else(|| "chat".to_string());
            groups.push(ChatGroup {
                connector,
                with,
                title,
                kind,
                messages: Vec::new(),
            });
            groups.len() - 1
        });
        let from = message_from(&direction, sender_name.as_deref(), sender.as_deref());
        let files = file_summaries(&media);
        let mut message = json!({
            "at": at,
            "direction": direction,
            "from": from,
            "text": clip_words(&body, CHAT_EXCERPT_CHARS),
        });
        if !files.is_empty() {
            message["files"] = json!(files);
        }
        groups[pos].messages.push(message);
        chat_message_count += 1;
    }
    let chat_conversation_count = groups.len();
    let chat_conversations: Vec<Value> = groups
        .into_iter()
        .map(
            |ChatGroup {
                 connector,
                 with,
                 title,
                 kind,
                 messages,
             }| {
                let title = title.filter(|t| !t.trim().is_empty() && t != &with);
                let kind = kind.filter(|k| !k.trim().is_empty());
                let mut conversation = json!({
                    "connector": connector,
                    "with": with,
                    "messages": messages,
                });
                if let Some(title) = title {
                    conversation["title"] = json!(title);
                }
                if let Some(kind) = kind {
                    conversation["kind"] = json!(kind);
                }
                conversation
            },
        )
        .collect();

    let pigeon = json!({
        "emails": emails,
        "chat_conversations": chat_conversations,
        "counts": {
            "emails": email_count,
            "chat_conversations": chat_conversation_count,
            "chat_messages": chat_message_count,
        },
        "truncated": pigeon_truncated,
    });

    Ok(json!({
        "day": day,
        "timezone": tz,
        "clips": clips,
        "photos": photos,
        "chat_photos_enabled": chat_on,
        "chat_photos": chat_photos,
        "pigeon": pigeon,
        "counts": {
            "clips": clip_count,
            "photos": photo_count,
            "chat_photos": chat_count,
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_words_squeezes_and_cuts() {
        assert_eq!(clip_words("  hello\n  world  ", 20), "hello world");
        assert_eq!(clip_words("hello world", 5), "hello…");
    }

    #[test]
    fn file_summaries_keep_useful_text_and_skip_ephemeral() {
        let media = json!([
            {"type": "ephemeral"},
            {"kind": "document", "name": "report.pdf"},
            {"kind": "voice", "transcript": "  call me\n tomorrow  "},
            {"kind": "image", "seen": "A photo of a cat"}
        ]);
        let files = file_summaries(&media);
        assert_eq!(files.len(), 3);
        assert_eq!(files[0], json!({"kind": "document", "name": "report.pdf"}));
        assert_eq!(
            files[1],
            json!({"kind": "voice", "transcript": "call me tomorrow"})
        );
        assert_eq!(
            files[2],
            json!({"kind": "image", "seen": "A photo of a cat"})
        );
    }
}
