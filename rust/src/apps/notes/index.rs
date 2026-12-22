//! What search and the links read, kept in step with the notes: a note whose title or text changed
//! (the `trg_notes_version` trigger clears `indexed_at`, whoever wrote it) is cut again into its
//! sections (`text::sections`, `note_sections`) and its `[[links]]` (`note_links`). A section whose
//! words are the same keeps its vector; the others wait for one, and are found by their words
//! meanwhile. Nothing is dropped: a vector that can't be had now is asked for again later.
//!
//! The embedding worker runs it, one loop a vault.

use std::collections::HashMap;

use uuid::Uuid;

use super::text;
use crate::apps::embeddings;
use crate::db::db::DbPool;

pub const DIMS: u32 = 1536;
/// Notes cut in one go, sections embedded in one request, and how much text goes in it.
const NOTES: i64 = 20;
const SECTIONS: i64 = 64;
const REQUEST_CHARS: usize = 120_000;
/// A section that didn't get its vector this many times is asked for alone.
const ALONE: i32 = 3;

/// Cuts the notes that changed; how many.
pub async fn cut(pool: &DbPool) -> Result<usize, sqlx::Error> {
    let due: Vec<(Uuid, String, String)> =
        sqlx::query_as("SELECT id, title, content FROM notes WHERE indexed_at IS NULL AND deleted_at IS NULL ORDER BY updated_at DESC LIMIT $1")
            .bind(NOTES)
            .fetch_all(pool)
            .await?;
    for (id, title, content) in &due {
        cut_one(pool, *id, title, content).await?;
    }
    Ok(due.len())
}

async fn cut_one(pool: &DbPool, id: Uuid, title: &str, content: &str) -> Result<(), sqlx::Error> {
    let sections = text::sections(title, content);
    let links = text::links(content);
    let mut tx = pool.begin().await?;
    // changed again since it was read: the next round has it
    let same: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM notes WHERE id = $1 AND title = $2 AND content = $3 FOR UPDATE")
        .bind(id)
        .bind(title)
        .bind(content)
        .fetch_optional(&mut *tx)
        .await?;
    if same.is_none() {
        return Ok(());
    }
    let old: Vec<(String, Option<pgvector::Vector>)> =
        sqlx::query_as("DELETE FROM note_sections WHERE note_id = $1 RETURNING hash, embedding").bind(id).fetch_all(&mut *tx).await?;
    let old: HashMap<String, pgvector::Vector> = old.into_iter().filter_map(|(h, v)| Some((h, v?))).collect();
    for (ord, s) in sections.iter().enumerate() {
        sqlx::query("INSERT INTO note_sections (note_id, ord, heading_path, anchor, text, hash, embedding) VALUES ($1, $2, $3, $4, $5, $6, $7)")
            .bind(id)
            .bind(ord as i32)
            .bind(&s.heading_path)
            .bind(&s.anchor)
            .bind(&s.text)
            .bind(&s.hash)
            .bind(old.get(&s.hash))
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("DELETE FROM note_links WHERE from_note_id = $1").bind(id).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO note_links (from_note_id, title) SELECT $1, unnest($2::text[])").bind(id).bind(&links).execute(&mut *tx).await?;
    sqlx::query("UPDATE notes SET indexed_at = NOW() WHERE id = $1").bind(id).execute(&mut *tx).await?;
    tx.commit().await
}

/// Gives vectors to sections that wait for one; how many. The ones that failed before go last, so
/// one that can't be embedded never holds up the others.
pub async fn embed(pool: &DbPool) -> Result<usize, String> {
    let e = |e: sqlx::Error| e.to_string();
    let waiting: Vec<(Uuid, String, String, i32)> = sqlx::query_as(
        "SELECT s.id, s.heading_path, s.text, s.tries FROM note_sections s JOIN notes n ON n.id = s.note_id
          WHERE s.embedding IS NULL AND n.deleted_at IS NULL ORDER BY s.tries, n.updated_at DESC, s.ord LIMIT $1",
    )
    .bind(SECTIONS)
    .fetch_all(pool)
    .await
    .map_err(e)?;
    let (mut ids, mut texts, mut size) = (Vec::new(), Vec::new(), 0);
    for (id, path, text, tries) in waiting {
        size += text.len();
        if !ids.is_empty() && (size > REQUEST_CHARS || tries >= ALONE) {
            break;
        }
        ids.push(id);
        texts.push(format!("{path}\n\n{text}"));
    }
    if ids.is_empty() {
        return Ok(0);
    }
    // tried: counted first, so a crash on one of them counts too
    sqlx::query("UPDATE note_sections SET tries = tries + 1 WHERE id = ANY($1)").bind(&ids).execute(pool).await.map_err(e)?;
    let vectors = embeddings::embed_all(pool, &texts, DIMS, "embedding:notes").await?;
    for (id, v) in ids.iter().zip(vectors) {
        sqlx::query("UPDATE note_sections SET embedding = $2, tries = 0 WHERE id = $1").bind(id).bind(pgvector::Vector::from(v)).execute(pool).await.map_err(e)?;
    }
    Ok(ids.len())
}
