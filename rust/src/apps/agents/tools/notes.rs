//! Notes tools — read (search / read / folders / tags) and write (create /
//! update / append).

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use super::*;
use crate::apps::notes::{ask, links, search, text};
use crate::db::db::DbPool;

pub fn defs() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "search_notes",
            "Search the user's notes by meaning and keywords (hybrid: vector similarity + full-text + fuzzy title). Returns id, title, folder, tags, the section it was found in and a snippet for each hit. Use this FIRST for anything that might be written down; one good query usually suffices — re-phrasing rarely surfaces new notes.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "keywords to search for" },
                    "limit": { "type": "integer", "description": "max results (default 8, max 25)" }
                },
                "required": ["query"]
            }),
        ),
        (
            "read_note",
            "Read a note by its id (get the id from search_notes first): whole, or only one `section` of a long one.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "string", "description": "note UUID — must come from a prior search_notes / read_note / browse_folder result; never invent or guess it" }, "section": { "type": "string", "description": "only this heading's section, the ones below it included (search_notes' `section`)" } },
                "required": ["id"]
            }),
        ),
        (
            "list_folders",
            "List all of the user's note folders.",
            json!({ "type": "object", "properties": {} }),
        ),
        (
            "browse_folder",
            "List the notes and immediate subfolders inside a folder path.",
            json!({
                "type": "object",
                "properties": { "path": { "type": "string", "description": "folder path, e.g. /projects/example" } },
                "required": ["path"]
            }),
        ),
        (
            "search_folders",
            "Find folders whose path matches a query, with the note count in each.",
            json!({
                "type": "object",
                "properties": { "query": { "type": "string", "description": "folder name fragment" } },
                "required": ["query"]
            }),
        ),
        (
            "list_notes_updated_on",
            "List the notes updated on one local day (day YYYY-MM-DD, IANA timezone, default UTC), with an excerpt each. Use to see what work or notes were touched that day, e.g. for the diary.",
            json!({
                "type": "object",
                "properties": {
                    "day": { "type": "string", "description": "local date, YYYY-MM-DD" },
                    "tz": { "type": "string", "description": "IANA timezone, e.g. Asia/Bangkok (default UTC)" }
                },
                "required": ["day"]
            }),
        ),
        (
            "list_tags",
            "List all distinct tags used across the user's notes.",
            json!({ "type": "object", "properties": {} }),
        ),
        (
            "create_note",
            "Create a new note. Returns the new note id. Write tags inline in `content` as `#tag` (e.g. `#k8s`); the `tags` field is metadata only.",
            json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "content": { "type": "string", "description": "markdown body. Tags go inline here as `#tag` (e.g. `#k8s`, `#infra/nodes`)." },
                    "folder": { "type": "string", "description": "folder path (default '/'). Verify the path against search_folders/list_folders first; reuse an existing folder and match it verbatim rather than creating a near-duplicate." },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "METADATA labels stored on the note and shown separately from the body. Usually leave this unset — to tag the note visibly, write `#tag` inline in `content` instead." }
                },
                "required": ["title", "content"]
            }),
        ),
        (
            "update_note",
            "Update an existing note. Only the provided fields change; content fully replaces the body (use edit_note to change part of it, append_to_note to add). Tags are inline `#tag`s in the body; the `tags` field is metadata only.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "note UUID — must come from a prior search_notes / read_note / browse_folder result; never invent or guess it" },
                    "title": { "type": "string" },
                    "content": { "type": "string", "description": "markdown body; tags go inline as `#tag`." },
                    "folder": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "METADATA labels stored on the note and shown separately from the body. Usually leave this unset — to tag the note visibly, write `#tag` inline in `content` instead." }
                },
                "required": ["id"]
            }),
        ),
        (
            "append_to_note",
            "Append text to the end of a note's body (adds a blank line first).",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "note UUID — must come from a prior search_notes / read_note / browse_folder result; never invent or guess it" },
                    "text": { "type": "string", "description": "markdown to append; write tags inline as `#tag`." }
                },
                "required": ["id", "text"]
            }),
        ),
        (
            "edit_note",
            "Replace one exact passage of a note's body, leaving the rest untouched. Call read_note first and copy `old_text` verbatim from it; it must occur exactly once (include more surrounding text if it is ambiguous). An empty `new_text` removes the passage.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "note UUID — must come from a prior search_notes / read_note / browse_folder result; never invent or guess it" },
                    "old_text": { "type": "string", "description": "the exact passage to replace, copied verbatim from the current body" },
                    "new_text": { "type": "string", "description": "the replacement markdown (empty string removes the passage)" }
                },
                "required": ["id", "old_text", "new_text"]
            }),
        ),
        (
            "delete_note",
            "Move a note to the trash (soft delete — recoverable). Confirm with the user before deleting.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "string", "description": "note UUID — must come from a prior search_notes / read_note / browse_folder result; never invent or guess it" } },
                "required": ["id"]
            }),
        ),
    ]
}

/// The notes a question finds (`notes::search`), each with its best section; for Piuma, Pigeon and
/// the assistants over MCP. `folder` (exactly that one) and `tag` narrow it.
pub async fn search_notes(pool: &DbPool, user_id: &str, args: &Value) -> Result<Value, String> {
    let q = req_str(args, "query")?;
    let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(8).clamp(1, 25);
    let set = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let within = search::Within { folder: set("folder"), tag: set("tag"), only: None };
    let hits = search::search(pool, user_id, &q, &within, limit, 0, false).await.map_err(|e| e.to_string())?;
    let results: Vec<Value> = hits
        .iter()
        .map(|h| {
            json!({
                "id": h.id, "title": h.title, "folder": h.folder.as_deref().unwrap_or("/"), "tags": h.tags,
                // where in the note: "Heading › Sub", for read_note's `section`; none: its beginning
                "section": h.heading_path.split_once(" › ").map(|(_, rest)| rest).filter(|_| h.anchor.is_some()),
                "snippet": search::plain(&h.snippet),
            })
        })
        .collect();
    Ok(json!({ "count": results.len(), "results": results }))
}

/// A question answered from the notes (`notes::ask`).
pub async fn ask_notes(pool: &DbPool, user_id: &str, args: &Value) -> Result<Value, String> {
    let set = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let within = search::Within { folder: set("folder"), tag: set("tag"), only: None };
    ask::ask(pool, user_id, &req_str(args, "question")?, &within).await
}

/// The notes that link to one, and the ones it links to.
pub async fn note_links(pool: &DbPool, user_id: &str, args: &Value) -> Result<Value, String> {
    let l = links::of(pool, user_id, uuid_arg(args, "id")?).await.map_err(|e| e.to_string())?;
    Ok(json!({ "linked_from": l.from, "links_to": l.to }))
}

pub async fn read_note(pool: &DbPool, user_id: &str, args: &Value) -> Result<Value, String> {
    let id = uuid_arg(args, "id")?;
    let row: Option<(String, String, String, Vec<String>)> = sqlx::query_as(
        "SELECT title, content, COALESCE(folder, '/'), tags FROM notes \
         WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL",
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| e.to_string())?;
    match row {
        Some((title, content, folder, tags)) => {
            let content = match args.get("section").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                // "Heading › Sub" as a search gives it: the last one names it
                Some(s) => text::under_heading(&content, s.rsplit(" › ").next().unwrap_or(s))
                    .ok_or_else(|| format!("no heading \"{s}\" in that note: read it whole (leave section out)"))?,
                None => content,
            };
            Ok(json!({ "title": title, "content": content, "folder": folder, "tags": tags }))
        }
        None => Err("note not found for that id — call search_notes to get the correct id, then retry".into()),
    }
}

pub async fn list_folders(pool: &DbPool, user_id: &str) -> Result<Value, String> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT DISTINCT COALESCE(folder, '/') FROM notes WHERE user_id = $1 AND deleted_at IS NULL ORDER BY 1",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(json!({ "folders": rows.into_iter().map(|(f,)| f).collect::<Vec<_>>() }))
}

pub async fn browse_folder(pool: &DbPool, user_id: &str, args: &Value) -> Result<Value, String> {
    let path = req_str(args, "path")?;
    // Notes whose folder is exactly this path.
    let files: Vec<(Uuid, String, Vec<String>)> = sqlx::query_as(
        "SELECT id, title, tags FROM notes \
         WHERE user_id = $1 AND deleted_at IS NULL AND COALESCE(folder, '/') = $2 \
         ORDER BY updated_at DESC LIMIT 200",
    )
    .bind(user_id)
    .bind(&path)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;

    // Immediate subfolders: distinct folders that start with `path/`.
    let child_prefix = format!("{}/", path.trim_end_matches('/'));
    let like = format!("{child_prefix}%");
    let folder_rows: Vec<(String,)> = sqlx::query_as(
        "SELECT DISTINCT COALESCE(folder, '/') FROM notes \
         WHERE user_id = $1 AND deleted_at IS NULL AND COALESCE(folder, '/') LIKE $2",
    )
    .bind(user_id)
    .bind(&like)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;
    let mut subfolders: Vec<String> = folder_rows
        .into_iter()
        .filter_map(|(f,)| {
            f.strip_prefix(&child_prefix)
                .and_then(|rest| rest.split('/').next())
                .filter(|s| !s.is_empty())
                .map(|s| format!("{child_prefix}{s}"))
        })
        .collect();
    subfolders.sort();
    subfolders.dedup();

    let files: Vec<Value> = files
        .into_iter()
        .map(|(id, title, tags)| json!({ "id": id, "title": title, "tags": tags }))
        .collect();
    Ok(json!({ "path": path, "subfolders": subfolders, "notes": files }))
}

pub async fn search_folders(pool: &DbPool, user_id: &str, args: &Value) -> Result<Value, String> {
    let q = req_str(args, "query")?;
    let like = format!("%{q}%");
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT COALESCE(folder, '/'), COUNT(*)::BIGINT FROM notes \
         WHERE user_id = $1 AND deleted_at IS NULL AND COALESCE(folder, '/') ILIKE $2 \
         GROUP BY 1 ORDER BY 1 LIMIT 50",
    )
    .bind(user_id)
    .bind(&like)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;
    let folders: Vec<Value> = rows
        .into_iter()
        .map(|(folder, count)| json!({ "folder": folder, "note_count": count }))
        .collect();
    Ok(json!({ "folders": folders }))
}

pub async fn list_notes_updated_on(pool: &DbPool, user_id: &str, args: &Value) -> Result<Value, String> {
    let day_s = req_str(args, "day")?;
    let day = NaiveDate::parse_from_str(&day_s, "%Y-%m-%d")
        .map_err(|_| "`day` must be YYYY-MM-DD".to_string())?;
    let tz = opt_string(args, "tz").unwrap_or_else(|| "UTC".to_string());
    let tz = tz.trim().to_string();
    if tz.parse::<chrono_tz::Tz>().is_err() {
        return Err(format!("unknown time zone: {tz}"));
    }
    let rows: Vec<(Uuid, String, String, DateTime<Utc>, Option<String>)> = sqlx::query_as(
        "SELECT id, title, COALESCE(folder, '/'), updated_at, \
                left(regexp_replace(content, E'\\n', ' ', 'g'), 1500) \
         FROM notes \
         WHERE user_id = $1 AND deleted_at IS NULL AND (updated_at AT TIME ZONE $2)::date = $3 \
         ORDER BY updated_at",
    )
    .bind(user_id)
    .bind(&tz)
    .bind(day)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;
    let notes: Vec<Value> = rows
        .into_iter()
        .map(|(id, title, folder, updated_at, excerpt)| {
            json!({
                "id": id,
                "title": title,
                "folder": folder,
                "updated_at": updated_at,
                "excerpt": excerpt,
            })
        })
        .collect();
    Ok(json!({ "day": day, "timezone": tz, "notes": notes }))
}

pub async fn list_tags(pool: &DbPool, user_id: &str) -> Result<Value, String> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT DISTINCT UNNEST(tags) AS tag FROM notes WHERE user_id = $1 AND deleted_at IS NULL ORDER BY tag",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(json!({ "tags": rows.into_iter().map(|(t,)| t).collect::<Vec<_>>() }))
}

pub async fn create_note(pool: &DbPool, user_id: &str, args: &Value) -> Result<Value, String> {
    let title = req_str(args, "title")?;
    let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let folder = opt_string(args, "folder").unwrap_or_else(|| "/".to_string());
    let tags =
        crate::apps::notes::handlers::normalize_tags(&opt_str_array(args, "tags").unwrap_or_default());
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO notes (user_id, title, content, tags, folder, updated_by) VALUES ($1, $2, $3, $4, $5, 'agent') RETURNING id",
    )
    .bind(user_id)
    .bind(&title)
    .bind(&content)
    .bind(&tags)
    .bind(&folder)
    .fetch_one(pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(json!({ "id": id, "title": title, "folder": folder }))
}

pub async fn update_note(pool: &DbPool, user_id: &str, args: &Value) -> Result<Value, String> {
    let id = uuid_arg(args, "id")?;
    let title = opt_string(args, "title");
    let content = opt_string(args, "content");
    let folder = opt_string(args, "folder");
    let tags = opt_str_array(args, "tags")
        .map(|t| crate::apps::notes::handlers::normalize_tags(&t));
    // Transaction so the versioning trigger records this change as 'agent'.
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    crate::apps::notes::versions::set_change_source(&mut tx, "agent")
        .await
        .map_err(|e| e.to_string())?;
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "UPDATE notes SET \
           title = COALESCE($3, title), \
           content = COALESCE($4, content), \
           folder = COALESCE($5, folder), \
           tags = COALESCE($6, tags), \
           updated_at = NOW() \
         WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL \
         RETURNING id, title",
    )
    .bind(id)
    .bind(user_id)
    .bind(&title)
    .bind(&content)
    .bind(&folder)
    .bind(&tags)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;
    match row {
        Some((id, title)) => {
            Ok(json!({ "id": id, "title": title, "updated": true }))
        }
        None => Err("note not found for that id — call search_notes to get the correct id, then retry".into()),
    }
}

pub async fn append_to_note(pool: &DbPool, user_id: &str, args: &Value) -> Result<Value, String> {
    let id = uuid_arg(args, "id")?;
    let text = req_str(args, "text")?;
    // Transaction so the versioning trigger records this change as 'agent'.
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    crate::apps::notes::versions::set_change_source(&mut tx, "agent")
        .await
        .map_err(|e| e.to_string())?;
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "UPDATE notes SET content = content || E'\\n\\n' || $3, updated_at = NOW() \
         WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL \
         RETURNING id, title",
    )
    .bind(id)
    .bind(user_id)
    .bind(&text)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;
    match row {
        Some((id, title)) => {
            Ok(json!({ "id": id, "title": title, "appended": true }))
        }
        None => Err("note not found for that id — call search_notes to get the correct id, then retry".into()),
    }
}

pub async fn edit_note(pool: &DbPool, user_id: &str, args: &Value) -> Result<Value, String> {
    let id = uuid_arg(args, "id")?;
    let old_text = args
        .get("old_text")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or("`old_text` is required")?;
    let new_text = args
        .get("new_text")
        .and_then(|v| v.as_str())
        .ok_or("`new_text` is required")?;
    // Transaction so the versioning trigger records this change as 'agent'.
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    crate::apps::notes::versions::set_change_source(&mut tx, "agent")
        .await
        .map_err(|e| e.to_string())?;
    let current: Option<(String,)> = sqlx::query_as(
        "SELECT content FROM notes WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;
    let Some((content,)) = current else {
        return Err("note not found for that id — call search_notes to get the correct id, then retry".into());
    };
    match content.matches(old_text).count() {
        0 => return Err("`old_text` not found in the note — call read_note and copy the passage verbatim".into()),
        1 => {}
        n => return Err(format!("`old_text` occurs {n} times — include more surrounding text so it matches once")),
    }
    let new_content = content.replacen(old_text, new_text, 1);
    let (title,): (String,) = sqlx::query_as(
        "UPDATE notes SET content = $3, updated_at = NOW() WHERE id = $1 AND user_id = $2 RETURNING title",
    )
    .bind(id)
    .bind(user_id)
    .bind(&new_content)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(json!({ "id": id, "title": title, "edited": true }))
}

pub async fn delete_note(pool: &DbPool, user_id: &str, args: &Value) -> Result<Value, String> {
    let id = uuid_arg(args, "id")?;
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "UPDATE notes SET deleted_at = NOW() \
         WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL RETURNING id, title",
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| e.to_string())?;
    match row {
        Some((id, title)) => {
            Ok(json!({ "id": id, "title": title, "trashed": true }))
        }
        None => Err("note not found for that id — call search_notes to get the correct id, then retry".into()),
    }
}
