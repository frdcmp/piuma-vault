//! A note's `[[links]]` both ways: the notes that name it, and the ones it names (some not written
//! yet). Kept by title (`note_links`, `index`) and resolved when read, so a rename, a move or a new
//! note is right at once.

use actix_web::{web, HttpResponse};
use serde::Serialize;
use sqlx::FromRow;
use uuid::Uuid;

use crate::apps::auth::middleware::check_permission;
use crate::apps::auth::models::AuthenticatedUser;
use crate::db::db::DbPool;
use crate::tenancy::Db;

/// The note a title names, from a note in `folder`: the title whole, case and outer spaces aside;
/// among several, the one in the same folder, then the last changed. SQL: `(user, title, folder)`.
pub fn resolve_sql(user: &str, title: &str, folder: &str) -> String {
    format!(
        "SELECT r.id, r.title, r.folder FROM notes r
          WHERE r.user_id = {user} AND r.deleted_at IS NULL AND lower(trim(r.title)) = lower(trim({title}))
          ORDER BY (r.folder = {folder}) IS TRUE DESC, r.updated_at DESC LIMIT 1"
    )
}

#[derive(Debug, Serialize, FromRow)]
pub struct From {
    pub id: Uuid,
    pub title: String,
    pub folder: Option<String>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct To {
    /// As it is written in the note.
    pub title: String,
    /// The note it names; none: not written yet.
    pub id: Option<Uuid>,
    pub folder: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Links {
    pub from: Vec<From>,
    pub to: Vec<To>,
}

pub async fn of(pool: &DbPool, user: &str, id: Uuid) -> Result<Links, sqlx::Error> {
    let from = sqlx::query_as(&format!(
        "SELECT f.id, f.title, f.folder FROM notes me
           JOIN note_links l ON lower(l.title) = lower(trim(me.title))
           JOIN notes f ON f.id = l.from_note_id AND f.user_id = $2 AND f.deleted_at IS NULL AND f.id <> me.id
           JOIN LATERAL ({}) r ON r.id = me.id
          WHERE me.id = $1 AND me.user_id = $2 ORDER BY f.updated_at DESC LIMIT 200",
        resolve_sql("$2", "l.title", "f.folder")
    ))
    .bind(id)
    .bind(user)
    .fetch_all(pool)
    .await?;
    let to = sqlx::query_as(&format!(
        "SELECT l.title, r.id, r.folder FROM notes me JOIN note_links l ON l.from_note_id = me.id LEFT JOIN LATERAL ({}) r ON TRUE
          WHERE me.id = $1 AND me.user_id = $2 ORDER BY (r.id IS NULL), lower(l.title)",
        resolve_sql("$2", "l.title", "me.folder")
    ))
    .bind(id)
    .bind(user)
    .fetch_all(pool)
    .await?;
    Ok(Links { from, to })
}

/// `GET /admin/notes/{id}/links`: `{from: [{id, title, folder}], to: [{title, id, folder}]}`.
pub async fn note_links(user: AuthenticatedUser, path: web::Path<Uuid>, pool: Db) -> HttpResponse {
    if !check_permission(&user, "notes.read") {
        return HttpResponse::Forbidden().json(serde_json::json!({ "error": "Access denied: notes.read permission required" }));
    }
    match of(pool.get_ref(), &user.user_id, path.into_inner()).await {
        Ok(l) => HttpResponse::Ok().json(l),
        Err(e) => {
            log::error!("note links: {e}");
            HttpResponse::InternalServerError().json(serde_json::json!({ "error": "Failed to read the links" }))
        }
    }
}
