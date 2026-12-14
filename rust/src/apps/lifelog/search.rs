//! `GET /lifelog/search`: the lifelog in one list, newest or oldest first, found by words (in
//! what a clip said, what a photo shows, a file's or a chat's name), by kind and by dates.
//!
//! Each kind is read up to `offset + limit + 1` rows, the three are merged by time and the page
//! cut from them: a person's lifelog is thousands of rows, not millions, so a plain `ILIKE` on
//! every word does (each word must appear, in any order).

use actix_web::{web, HttpResponse};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::apps::auth::middleware::check_permission;
use crate::apps::auth::models::AuthenticatedUser;
use crate::db::db::DbPool;

use super::handlers::{bad, failed, forbidden, zone, CHAT_PHOTOS_FROM, CHAT_PHOTOS_WHERE, FIELDS, READ};
use super::models::Clip;
use super::photos::{link, ChatPhoto, Photo};

const MAX_LIMIT: i64 = 200;
const MAX_OFFSET: i64 = 5000;
const MAX_WORDS: usize = 8;

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    /// Words, each of which must appear; none: everything.
    pub q: Option<String>,
    /// `all` (the default), `sound`, `photos` (the phone's) or `chats` (the Inbox's photos).
    pub kind: Option<String>,
    /// The first and the last day, in `tz`; either can be left out.
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    pub tz: Option<String>,
    /// `new` (the default) or `old`.
    pub sort: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

/// One thing found, with its kind beside its own fields.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Hit {
    Clip(Clip),
    Photo(Photo),
    ChatPhoto(ChatPhoto),
}

impl Hit {
    fn at(&self) -> DateTime<Utc> {
        match self {
            Hit::Clip(c) => c.started_at,
            Hit::Photo(p) => p.taken_at,
            Hit::ChatPhoto(p) => p.at,
        }
    }
}

/// `%word%` for each word, with `ILIKE`'s own characters taken literally.
fn patterns(q: Option<&str>) -> Vec<String> {
    q.unwrap_or("")
        .split_whitespace()
        .take(MAX_WORDS)
        .map(|w| format!("%{}%", w.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")))
        .collect()
}

/// Every pattern in `$2` found in `hay` (true when there are none).
fn all_words(hay: &str) -> String {
    format!("(SELECT bool_and({hay} ILIKE p) FROM unnest($2::text[]) p) IS NOT FALSE")
}

/// Within the days `$3` to `$4` (in the zone `$5`), when they're given.
fn within(at: &str) -> String {
    format!(
        "($3::date IS NULL OR {at} >= ($3::date)::timestamp AT TIME ZONE $5) \
         AND ($4::date IS NULL OR {at} < ($4::date + 1)::timestamp AT TIME ZONE $5)"
    )
}

/// GET /lifelog/search?q=pizza&kind=all&from=2026-12-01&to=2026-12-14&tz=Asia/Bangkok&sort=new&limit=50&offset=0
/// — `{items: [{kind: clip|photo|chat_photo, …its fields}], more}`; photos with a link good for an hour.
pub async fn search(user: AuthenticatedUser, pool: web::Data<DbPool>, query: web::Query<SearchQuery>) -> HttpResponse {
    if !check_permission(&user, READ) {
        return forbidden(READ);
    }
    let tz = match zone(query.tz.as_deref()) {
        Ok(tz) => tz,
        Err(r) => return r,
    };
    let kind = query.kind.as_deref().unwrap_or("all");
    if !matches!(kind, "all" | "sound" | "photos" | "chats") {
        return bad("kind is all, sound, photos or chats");
    }
    let newest = match query.sort.as_deref().unwrap_or("new") {
        "new" => true,
        "old" => false,
        _ => return bad("sort is new or old"),
    };
    let order = if newest { "DESC" } else { "ASC" };
    let limit = query.limit.unwrap_or(50).clamp(1, MAX_LIMIT);
    let offset = query.offset.unwrap_or(0).clamp(0, MAX_OFFSET);
    let take = offset + limit + 1;
    let words = patterns(query.q.as_deref());
    let pool = pool.get_ref();
    let mut hits: Vec<Hit> = Vec::new();

    if matches!(kind, "all" | "sound") {
        let sql = format!(
            "SELECT {FIELDS} FROM db_lifelog_clips WHERE user_id = $1 AND {} AND {} \
             ORDER BY started_at {order} LIMIT $6",
            all_words("COALESCE(transcript->>'text', '') || ' ' || COALESCE(folder, '') || ' ' || COALESCE(name, '')"),
            within("started_at"),
        );
        match sqlx::query_as::<_, Clip>(&sql)
            .bind(&user.user_id)
            .bind(&words)
            .bind(query.from)
            .bind(query.to)
            .bind(tz.name())
            .bind(take)
            .fetch_all(pool)
            .await
        {
            Ok(rows) => hits.extend(rows.into_iter().map(Hit::Clip)),
            Err(e) => return failed(e),
        }
    }

    if matches!(kind, "all" | "photos") {
        let sql = format!(
            "SELECT id, taken_at, folder, name, width, height, lat, lon, place, seen, seen_status, image_deleted_at, storage_key \
             FROM db_lifelog_photos WHERE user_id = $1 AND {} AND {} ORDER BY taken_at {order} LIMIT $6",
            all_words("COALESCE(seen, '') || ' ' || COALESCE(folder, '') || ' ' || COALESCE(name, '')"),
            within("taken_at"),
        );
        match sqlx::query_as::<_, Photo>(&sql)
            .bind(&user.user_id)
            .bind(&words)
            .bind(query.from)
            .bind(query.to)
            .bind(tz.name())
            .bind(take)
            .fetch_all(pool)
            .await
        {
            Ok(rows) => hits.extend(rows.into_iter().map(Hit::Photo)),
            Err(e) => return failed(e),
        }
    }

    // The Inbox's photos only while the user keeps them in the lifelog.
    let chats_in = sqlx::query_scalar::<_, bool>("SELECT chat_photos FROM db_lifelog_settings WHERE user_id = $1")
        .bind(&user.user_id)
        .fetch_optional(pool)
        .await;
    let chats_in = match chats_in {
        Ok(v) => v.unwrap_or(false),
        Err(e) => return failed(e),
    };
    if chats_in && matches!(kind, "all" | "chats") {
        let sql = format!(
            "SELECT i.id AS item_id, m->>'id' AS media_id, i.at, i.direction, c.connector, \
                    COALESCE(ct.name, c.title, i.sender_name) AS chat, m->>'seen' AS seen, m->>'key' AS key \
             FROM {CHAT_PHOTOS_FROM} LEFT JOIN db_pigeon_contacts ct ON ct.id = c.contact_id \
             WHERE {CHAT_PHOTOS_WHERE} AND {} AND {} ORDER BY i.at {order} LIMIT $6",
            all_words("COALESCE(m->>'seen', '') || ' ' || COALESCE(ct.name, c.title, i.sender_name, '')"),
            within("i.at"),
        );
        match sqlx::query_as::<_, ChatPhoto>(&sql)
            .bind(&user.user_id)
            .bind(&words)
            .bind(query.from)
            .bind(query.to)
            .bind(tz.name())
            .bind(take)
            .fetch_all(pool)
            .await
        {
            Ok(rows) => hits.extend(rows.into_iter().map(Hit::ChatPhoto)),
            Err(e) => return failed(e),
        }
    }

    if newest {
        hits.sort_by_key(|h| std::cmp::Reverse(h.at()));
    } else {
        hits.sort_by_key(|h| h.at());
    }
    let more = hits.len() as i64 > offset + limit;
    let mut page: Vec<Hit> = hits.into_iter().skip(offset as usize).take(limit as usize).collect();
    for h in &mut page {
        match h {
            Hit::Photo(p) => {
                if p.image_deleted_at.is_none() {
                    p.url = link(pool, &p.storage_key).await;
                }
            }
            Hit::ChatPhoto(p) => {
                if let Some(key) = &p.key {
                    p.url = link(pool, key).await;
                }
            }
            Hit::Clip(_) => {}
        }
    }
    HttpResponse::Ok().json(json!({ "items": page, "more": more }))
}

#[cfg(test)]
mod tests {
    use super::patterns;

    #[test]
    fn words_become_literal_patterns() {
        assert_eq!(patterns(Some("  pizza 50%  a_b ")), vec!["%pizza%", "%50\\%%", "%a\\_b%"]);
        assert!(patterns(None).is_empty());
    }
}
