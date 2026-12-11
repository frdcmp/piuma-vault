use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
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
}

/// One day of the lifelog, in the caller's time zone.
#[derive(Debug, Serialize, FromRow)]
pub struct Day {
    pub day: NaiveDate,
    pub clips: i64,
    pub duration_ms: i64,
    pub bytes: i64,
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
