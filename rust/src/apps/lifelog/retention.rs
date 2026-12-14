//! Lifelog data retention: raw media is deleted from S3 once it is older than
//! `LIFELOG_DATA_KEEP_DAYS` (10 by default), hourly by the cron-worker. The rows stay:
//! a clip keeps its transcript (`audio_deleted_at` says when its audio went), a photo
//! keeps what it showed (`image_deleted_at` says when its image went).

use uuid::Uuid;

use crate::apps::storage::handlers::s3_client;
use crate::db::db::DbPool;

/// How many rows of each kind are pruned in one hourly sweep.
const PER_SWEEP: i64 = 200;

/// What one sweep deleted.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Pruned {
    pub clips: usize,
    pub photos: usize,
}

/// Days kept before raw lifelog data is deleted (`LIFELOG_DATA_KEEP_DAYS`, 10 by default,
/// never less than 1).
pub fn keep_days() -> i64 {
    parse_keep_days(std::env::var("LIFELOG_DATA_KEEP_DAYS").ok().as_deref())
}

fn parse_keep_days(raw: Option<&str>) -> i64 {
    raw.and_then(|v| v.trim().parse::<i64>().ok()).filter(|d| *d >= 1).unwrap_or(10)
}

/// Deletes old raw lifelog media from S3 and marks the rows kept for the record.
pub async fn prune(pool: &DbPool) -> Pruned {
    let days = keep_days();
    let clips = prune_clips(pool, days).await;
    let photos = prune_photos(pool, days).await;
    Pruned { clips, photos }
}

/// Deletes the audio of transcribed clips older than `days`; the clip's row and its text
/// stay. A failed or waiting clip keeps its audio.
async fn prune_clips(pool: &DbPool, days: i64) -> usize {
    let rows: Vec<(Uuid, String)> = match sqlx::query_as(
        "SELECT id, storage_key FROM db_lifelog_clips WHERE transcript_status IN ('done', 'no_speech') \
         AND audio_deleted_at IS NULL AND started_at < NOW() - make_interval(days => $1::int) \
         ORDER BY started_at LIMIT $2",
    )
    .bind(days as i32)
    .bind(PER_SWEEP)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            log::error!("[lifelog] retention: listing the old clips: {e}");
            return 0;
        }
    };
    if rows.is_empty() {
        return 0;
    }
    let (s3, bucket) = match s3_client(pool).await {
        Ok(v) => v,
        Err(e) => {
            log::error!("[lifelog] retention: the bucket: {e}");
            return 0;
        }
    };
    let mut deleted = 0;
    for (id, key) in rows {
        if let Err(e) = s3.delete_object().bucket(&bucket).key(&key).send().await {
            log::warn!("[lifelog] {id}: deleting its audio: {e}");
            continue;
        }
        match sqlx::query("UPDATE db_lifelog_clips SET audio_deleted_at = NOW() WHERE id = $1")
            .bind(id)
            .execute(pool)
            .await
        {
            Ok(_) => deleted += 1,
            Err(e) => log::error!("[lifelog] {id}: marking its audio deleted: {e}"),
        }
    }
    deleted
}

/// Deletes the images of photos older than `days`; the photo's row and its description
/// stay.
async fn prune_photos(pool: &DbPool, days: i64) -> usize {
    let rows: Vec<(Uuid, String)> = match sqlx::query_as(
        "SELECT id, storage_key FROM db_lifelog_photos WHERE image_deleted_at IS NULL \
         AND taken_at < NOW() - make_interval(days => $1::int) \
         ORDER BY taken_at LIMIT $2",
    )
    .bind(days as i32)
    .bind(PER_SWEEP)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            log::error!("[lifelog] retention: listing the old photos: {e}");
            return 0;
        }
    };
    if rows.is_empty() {
        return 0;
    }
    let (s3, bucket) = match s3_client(pool).await {
        Ok(v) => v,
        Err(e) => {
            log::error!("[lifelog] retention: the bucket: {e}");
            return 0;
        }
    };
    let mut deleted = 0;
    for (id, key) in rows {
        if let Err(e) = s3.delete_object().bucket(&bucket).key(&key).send().await {
            log::warn!("[lifelog] photo {id}: deleting its image: {e}");
            continue;
        }
        match sqlx::query("UPDATE db_lifelog_photos SET image_deleted_at = NOW() WHERE id = $1")
            .bind(id)
            .execute(pool)
            .await
        {
            Ok(_) => deleted += 1,
            Err(e) => log::error!("[lifelog] photo {id}: marking its image deleted: {e}"),
        }
    }
    deleted
}

#[cfg(test)]
mod tests {
    use super::parse_keep_days;

    #[test]
    fn keep_days_defaults_to_ten_and_rejects_bad_values() {
        assert_eq!(parse_keep_days(None), 10);
        assert_eq!(parse_keep_days(Some("")), 10);
        assert_eq!(parse_keep_days(Some("0")), 10);
        assert_eq!(parse_keep_days(Some("-3")), 10);
        assert_eq!(parse_keep_days(Some("nope")), 10);
        assert_eq!(parse_keep_days(Some("7")), 7);
        assert_eq!(parse_keep_days(Some(" 30 ")), 30);
    }
}
