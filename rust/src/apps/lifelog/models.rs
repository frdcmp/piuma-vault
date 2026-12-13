use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::FromRow;
use uuid::Uuid;

#[derive(Debug, Serialize, FromRow)]
pub struct Clip {
    pub id: Uuid,
    pub started_at: DateTime<Utc>,
    pub duration_ms: i32,
    pub bytes: i32,
    pub mime: String,
    /// `mic`: the lifelog's own recording; `file`: a file from one of the user's folders.
    pub source: String,
    /// For a file: the name of the folder it came from, and its own.
    pub folder: Option<String>,
    pub name: Option<String>,
    pub created_at: DateTime<Utc>,
    /// `waiting`, `done`, `no_speech` or `failed` (see `transcribe`).
    pub transcript_status: String,
    /// What was said, as JSON (its format in `transcribe`); null until `done`.
    pub transcript: Option<Value>,
    /// When the audio was deleted from S3 (right after its transcript came in); null while it's there.
    pub audio_deleted_at: Option<DateTime<Utc>>,
}

/// One day of the lifelog, in the caller's time zone.
#[derive(Debug, Serialize, FromRow)]
pub struct Day {
    pub day: NaiveDate,
    pub clips: i64,
    pub duration_ms: i64,
    pub bytes: i64,
    pub photos: i64,
    pub chat_photos: i64,
    pub first_at: DateTime<Utc>,
    pub last_at: DateTime<Utc>,
}

/// `PUT /lifelog/clips/{id}`: when the clip began and how long it is, and for a file from one
/// of the user's folders that folder's name and its own; the body is the audio.
#[derive(Debug, Deserialize)]
pub struct PutClipQuery {
    pub started_at: DateTime<Utc>,
    pub duration_ms: i32,
    pub folder: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DaysQuery {
    /// An IANA zone (Asia/Bangkok) the days are counted in; UTC when left out.
    pub tz: Option<String>,
    /// How many days, newest first: 60 when left out, at most 366.
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct ClipsQuery {
    pub day: NaiveDate,
    pub tz: Option<String>,
}

/// `POST /lifelog/events`: what the phone's engine did and why, a batch at a time.
#[derive(Debug, Deserialize)]
pub struct EventBatch {
    /// The app's version, on every event of the batch.
    #[serde(default)]
    pub app_version: String,
    pub events: Vec<EngineEvent>,
}

/// One engine event: when (epoch ms) and what (`type`: clip_open, rest_enter, minute…), the
/// rest (the reason, loudness, the noise floor, battery…) kept as it came.
#[derive(Debug, Deserialize)]
pub struct EngineEvent {
    pub ts: i64,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(flatten)]
    pub attrs: Map<String, Value>,
}
