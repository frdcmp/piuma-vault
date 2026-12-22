//! The notes Pigeon may read, and the one move it makes: two people merged, their folders too.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use uuid::Uuid;

use super::handlers::No;
use crate::apps::notes::search::{search, Within};
use crate::apps::notes::versions;
use crate::db::db::DbPool;

/// Where people's folders are.
const CONTACTS: &str = "/contacts";
/// At most this many of the user's notes on someone, the newest.
const ABOUT_MAX: i64 = 30;
/// At most this many notes for one question.
const SHARED_MAX: i64 = 50;

/// `folder LIKE` this: the folders under it.
fn under(folder: &str) -> String {
    format!("{}/%", folder.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"))
}

/// Whether a folder is one person's: inside `/contacts`, never `/contacts` itself.
fn someones(folder: &str) -> bool {
    folder.strip_prefix(CONTACTS).and_then(|f| f.strip_prefix('/')).is_some_and(|name| !name.trim_matches('/').is_empty())
}

#[derive(Serialize, FromRow)]
pub struct Place {
    id: Uuid,
    title: String,
    folder: String,
    trashed: bool,
}

/// Where these notes are, in the trash too.
pub async fn places(pool: &DbPool, user: &str, ids: &[Uuid]) -> Result<Vec<Place>, No> {
    Ok(sqlx::query_as("SELECT id, title, COALESCE(folder, '/') AS folder, deleted_at IS NOT NULL AS trashed FROM notes WHERE id = ANY($1) AND user_id = $2").bind(ids).bind(user).fetch_all(pool).await?)
}

#[derive(Deserialize)]
pub struct Given {
    ids: Vec<Uuid>,
    folders: Vec<String>,
    query: String,
    limit: i64,
}

#[derive(Serialize, FromRow, Clone)]
pub struct Shared {
    id: Uuid,
    title: String,
    content: String,
    folder: String,
}

/// Of the notes given, by id and by folder, those that may be told: the nearest to the question
/// first, all of them when they are few. Never one in the trash, never one of `/contacts`.
pub async fn shared(pool: &DbPool, user: &str, g: &Given) -> Result<Vec<Shared>, No> {
    let limit = g.limit.clamp(1, SHARED_MAX);
    let folders: Vec<&String> = g.folders.iter().filter(|f| f.starts_with('/') && f.as_str() != "/").collect();
    let within: Vec<String> = folders.iter().map(|f| under(f)).collect();
    let notes: Vec<Shared> = sqlx::query_as(
        "SELECT id, title, content, COALESCE(folder, '/') AS folder FROM notes
          WHERE user_id = $1 AND (id = ANY($2) OR folder = ANY($3) OR folder LIKE ANY($4))
            AND deleted_at IS NULL AND COALESCE(folder, '/') <> '/contacts' AND COALESCE(folder, '/') NOT LIKE '/contacts/%'
          ORDER BY updated_at DESC",
    )
    .bind(user)
    .bind(&g.ids)
    .bind(&folders)
    .bind(&within)
    .fetch_all(pool)
    .await?;
    if notes.len() as i64 <= limit {
        return Ok(notes);
    }
    let only = Within { only: Some(notes.iter().map(|n| n.id).collect()), ..Within::default() };
    let hits = search(pool, user, &g.query, &only, limit, 0, false).await?;
    Ok(hits.iter().filter_map(|h| notes.iter().find(|n| n.id == h.id).cloned()).collect())
}

#[derive(Deserialize)]
pub struct Whom {
    /// the note linked to them
    linked: Option<Uuid>,
    /// where their folder may be, best first
    folders: Vec<String>,
}

#[derive(Serialize, FromRow)]
pub struct Own {
    id: Uuid,
    title: String,
    updated_at: DateTime<Utc>,
    content: String,
}

#[derive(Serialize)]
pub struct About {
    folder: Option<String>,
    notes: Vec<Own>,
}

/// What the user wrote about someone, newest first: the notes in their folder (the linked note's
/// when it is one of `/contacts`, else the first that holds any) and the linked note, wherever it
/// is. Not the notes the Inbox here writes itself.
pub async fn about(pool: &DbPool, user: &str, w: &Whom) -> Result<About, No> {
    let mut folder = None;
    if let Some(id) = w.linked {
        let at: Option<Option<String>> = sqlx::query_scalar("SELECT folder FROM notes WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL").bind(id).bind(user).fetch_optional(pool).await?;
        folder = at.flatten().filter(|f| someones(f));
    }
    for f in w.folders.iter().filter(|f| someones(f)) {
        if folder.is_some() {
            break;
        }
        folder = holds(pool, user, f).await?.then(|| f.clone());
    }
    let notes = sqlx::query_as(
        "SELECT id, title, updated_at, content FROM notes n
          WHERE user_id = $1 AND deleted_at IS NULL AND length(trim(content)) > 0 AND (folder = $2 OR folder LIKE $3 OR id = $4)
            AND NOT EXISTS (SELECT 1 FROM db_pigeon_person_notes p WHERE p.note_id = n.id)
          ORDER BY updated_at DESC LIMIT $5",
    )
    .bind(user)
    .bind(&folder)
    .bind(folder.as_deref().map(under))
    .bind(w.linked)
    .bind(ABOUT_MAX)
    .fetch_all(pool)
    .await?;
    Ok(About { folder, notes })
}

/// Whether there are notes in or under a folder.
pub async fn holds(pool: &DbPool, user: &str, folder: &str) -> Result<bool, No> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM notes WHERE user_id = $1 AND deleted_at IS NULL AND (folder = $2 OR folder LIKE $3))").bind(user).bind(folder).bind(under(folder)).fetch_one(pool).await?)
}

/// A note by its title and folder, both exact; the last changed when there are more.
pub async fn find(pool: &DbPool, user: &str, folder: &str, title: &str) -> Result<Option<Uuid>, No> {
    Ok(sqlx::query_scalar("SELECT id FROM notes WHERE user_id = $1 AND title = $2 AND rtrim(COALESCE(folder, '/'), '/') = rtrim($3, '/') AND deleted_at IS NULL ORDER BY updated_at DESC LIMIT 1").bind(user).bind(title).bind(folder).fetch_optional(pool).await?)
}

/// What is in and under one person's folder goes to another's. How many notes.
pub async fn move_folder(pool: &DbPool, user: &str, from: &str, into: &str) -> Result<u64, No> {
    if !someones(from) || !someones(into) {
        return Err(No::Asked("only a person's folder, in /contacts, to another's".into()));
    }
    // into itself: nothing to move, and never a folder that nests forever
    if into == from || into.starts_with(&format!("{from}/")) {
        return Err(No::Asked(format!("{into} is {from}, or inside it")));
    }
    let mut tx = pool.begin().await?;
    versions::set_change_source(&mut tx, "pigeon").await?;
    let moved = sqlx::query("UPDATE notes SET folder = $1 || substring(folder FROM $2) WHERE user_id = $3 AND deleted_at IS NULL AND (folder = $4 OR folder LIKE $5)")
        .bind(into)
        .bind(from.chars().count() as i32 + 1)
        .bind(user)
        .bind(from)
        .bind(under(from))
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await?;
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_persons_folder() {
        assert!(someones("/contacts/elena-bruni") && someones("/contacts/elena-bruni/trips"));
        for f in ["/contacts", "/contacts/", "/", "/contactsheet/a", "/shared", "contacts/elena"] {
            assert!(!someones(f), "{f}");
        }
    }

    #[test]
    fn a_folders_name_is_no_pattern() {
        assert_eq!(under("/shared/50%_off"), "/shared/50\\%\\_off/%");
    }
}
