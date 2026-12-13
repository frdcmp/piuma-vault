use actix_web::{web, HttpResponse, Responder};
use uuid::Uuid;

use crate::apps::auth::middleware::check_permission;
use crate::apps::auth::models::AuthenticatedUser;
use crate::apps::telemetry::{Event, Severity};
use crate::db::db::DbPool;

use super::events::{NoteAction, NotesEventBus};
use super::models::{
    CreateNoteRequest, ListNotesQuery, Note, NoteListItem, NoteListResponse, NotesApiError,
    RenameFolderRequest, UpdateNoteRequest,
};

const NOTE_FIELDS: &str =
    "id, user_id, title, content, tags, folder, created_at, updated_at";

const LIST_FIELDS: &str =
    "id, title, tags, folder, created_at, updated_at";

fn err(msg: impl Into<String>) -> NotesApiError {
    NotesApiError {
        error: msg.into(),
    }
}

fn require_read(user: &AuthenticatedUser) -> Option<HttpResponse> {
    if !check_permission(user, "notes.read") {
        Some(HttpResponse::Forbidden().json(err("Access denied: notes.read permission required")))
    } else {
        None
    }
}

fn require_write(user: &AuthenticatedUser) -> Option<HttpResponse> {
    if !check_permission(user, "notes.write") {
        Some(HttpResponse::Forbidden().json(err("Access denied: notes.write permission required")))
    } else {
        None
    }
}

// ── VALIDATION ────────────────────────────────────────────────────────────

// Tags are matched exactly in SQL ($n = ANY(tags)), so they are stored
// lowercase with hyphens instead of whitespace. Normalize instead of
// rejecting: "DR-5" → "dr-5", "Project Plans" → "project-plans". Empties
// are dropped and case/whitespace duplicates collapse.
pub fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(tags.len());
    for tag in tags {
        let normalized = tag
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-");
        if !normalized.is_empty() && !out.contains(&normalized) {
            out.push(normalized);
        }
    }
    out
}

fn validate_note(title: &str, content: &str, tags: &[String], folder: &str) -> Option<HttpResponse> {
    if title.trim().is_empty() {
        return Some(HttpResponse::BadRequest().json(err("Title is required")));
    }
    if title.len() > 500 {
        return Some(HttpResponse::BadRequest().json(err("Title must be 500 chars or fewer")));
    }
    if content.len() > 1_000_000 {
        return Some(HttpResponse::BadRequest().json(err("Content must be 1MB or fewer")));
    }
    if tags.len() > 20 {
        return Some(HttpResponse::BadRequest().json(err("Maximum 20 tags per note")));
    }
    for tag in tags {
        if tag.len() > 50 {
            return Some(HttpResponse::BadRequest().json(err(format!("Tag '{}' exceeds 50 characters", tag))));
        }
        if tag.chars().any(|c| c.is_uppercase() || c.is_whitespace()) {
            return Some(HttpResponse::BadRequest().json(err(format!("Tag '{}' must be lowercase with no spaces", tag))));
        }
    }
    if folder.len() > 255 {
        return Some(HttpResponse::BadRequest().json(err("Folder path must be 255 chars or fewer")));
    }
    if !folder.starts_with('/') {
        return Some(HttpResponse::BadRequest().json(err("Folder must start with /")));
    }
    None
}

// ── LIST NOTES ────────────────────────────────────────────────────────────

pub async fn list_notes(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    query: web::Query<ListNotesQuery>,
) -> impl Responder {
    if let Some(r) = require_read(&user) {
        return r;
    }

	let limit = query.limit.unwrap_or(50).clamp(1, 10000);
    let offset = query.offset.unwrap_or(0).max(0);

    // Count query (live notes only — trashed notes are excluded everywhere)
    let count_sql = "SELECT COUNT(*) FROM notes WHERE user_id = $1 AND deleted_at IS NULL";
    let total: (i64,) = match sqlx::query_as(count_sql)
        .bind(&user.user_id)
        .fetch_one(pool.get_ref())
        .await
    {
        Ok(c) => c,
        Err(e) => {
            log::error!("notes count failed: {e}");
            return HttpResponse::InternalServerError().json(err("Failed to count notes"));
        }
    };

    // Build data query with optional search, folder, tag filters
    if let Some(ref search) = query.search {
        if !search.trim().is_empty() {
            return list_with_search(&user, &pool, search, query.folder.as_deref(), query.tag.as_deref(), limit, offset).await;
        }
    }

    let mut where_clauses = vec!["user_id = $1".to_string(), "deleted_at IS NULL".to_string()];
    let mut params: Vec<String> = vec![];
    let mut idx = 2u32;

    if let Some(ref folder) = query.folder {
        params.push(folder.clone());
        where_clauses.push(format!("folder = ${}", idx));
        idx += 1;
    }
    if let Some(ref tag) = query.tag {
        params.push(tag.clone());
        where_clauses.push(format!("${} = ANY(tags)", idx));
        idx += 1;
    }

    let where_sql = where_clauses.join(" AND ");

    let data_sql = format!(
        "SELECT {} FROM notes WHERE {} ORDER BY updated_at DESC LIMIT ${} OFFSET ${}",
        LIST_FIELDS, where_sql, idx, idx + 1
    );

    let mut q = sqlx::query_as::<_, NoteListItem>(&data_sql).bind(&user.user_id);
    for p in &params {
        q = q.bind(p);
    }
    q = q.bind(limit).bind(offset);

    match q.fetch_all(pool.get_ref()).await {
        Ok(data) => {
            HttpResponse::Ok().json(NoteListResponse {
                data,
                total: total.0,
                limit,
                offset,
            })
        }
        Err(e) => {
            log::error!("notes list failed: {e}");
            HttpResponse::InternalServerError().json(err("Failed to fetch notes"))
        }
    }
}

/// Sentinels `ts_headline` wraps around matched terms. They must be plain
/// printable ASCII (Postgres silently drops control characters from the
/// StartSel/StopSel options) and improbable enough in real note text that a
/// collision is cosmetic rather than meaningful — the worst a note author can
/// smuggle through is an inert `<b>`.
const HL_START: &str = "@@PVHLS@@";
const HL_STOP: &str = "@@PVHLE@@";

/// Turn a raw `ts_headline` string into HTML that is safe to render.
///
/// Escape first (so any markup living in the note body becomes visible text),
/// then promote the sentinels to the `<b>` highlight the UI expects. Order
/// matters: escaping afterwards would neuter the tags we just added.
fn render_headline(raw: Option<String>) -> Option<String> {
    raw.map(|s| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&#x27;")
            .replace(HL_START, "<b>")
            .replace(HL_STOP, "</b>")
    })
}

async fn list_with_search(
    user: &AuthenticatedUser,
    pool: &web::Data<DbPool>,
    search: &str,
    folder: Option<&str>,
    tag: Option<&str>,
    limit: i64,
    offset: i64,
) -> HttpResponse {
    use crate::apps::embeddings as embedding;

    // Build a prefix-aware tsquery so "decalitr" matches indexed "decalitro".
    // Each whitespace-separated token is stripped of punctuation, escaped, and
    // suffixed with ":*" (lexeme prefix), then ANDed together. plainto_tsquery
    // only matches whole normalized lexemes, which is why partial queries
    // previously returned zero FTS hits (and empty ts_headline output).
    let tsquery_terms: Vec<String> = search
        .split_whitespace()
        .map(|tok| {
            tok.chars()
                .filter(|c| c.is_alphanumeric() || *c == '_')
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
        .map(|clean| format!("{}:*", clean.replace('\'', "''")))
        .collect();
    let tsquery = if tsquery_terms.is_empty() {
        // Fall back to plainto_tsquery on empty/punctuation-only input so the
        // query still parses; it'll just match nothing meaningful.
        format!("plainto_tsquery('english', '{}')", search.replace('\'', "''"))
    } else {
        format!("to_tsquery('english', '{}')", tsquery_terms.join(" & "))
    };
    // `ts_headline` echoes the note's own text back verbatim — it does NOT
    // HTML-escape it. Asking Postgres for `StartSel=<b>` and then interpolating
    // the result into the DOM is a stored-XSS hole (a note containing
    // `<img src=x onerror=…>` executes when it shows up in a search snippet).
    // So mark matches with inert sentinels here and let `render_headline`
    // escape the whole string before promoting them to real <b> tags.
    let headline_expr = format!(
        "ts_headline('english', content, {}, 'MaxWords=30, MinWords=15, StartSel={}, StopSel={}')",
        tsquery, HL_START, HL_STOP
    );

    // ── Build filter clauses ── (shared by the FTS/vector/trigram CTE pools)
    let mut filter_clauses = vec!["n.user_id = $1".to_string(), "n.deleted_at IS NULL".to_string()];

    if folder.is_some() {
        filter_clauses.push("n.folder = $2".to_string());
    }
    if tag.is_some() {
        let idx = if folder.is_some() { 3 } else { 2 };
        filter_clauses.push(format!("${} = ANY(n.tags)", idx));
    }
    let filter_sql = filter_clauses.join(" AND ");

    // ── Try to get a query embedding for hybrid search ──
    // Cache the query embedding in moka to avoid repeated API calls
    let query_embedding: Option<Vec<f32>> = {
        static EMBED_CACHE: std::sync::OnceLock<moka::future::Cache<String, Vec<f32>>> =
            std::sync::OnceLock::new();
        let cache = EMBED_CACHE.get_or_init(|| {
            moka::future::Cache::builder()
                .time_to_live(std::time::Duration::from_secs(86_400)) // 24h
                .max_capacity(10_000)
                .build()
        });

        let key = embedding::cache_key(search);
        if let Some(vec) = cache.get(&key).await {
            Some(vec)
        } else {
            match embedding::embed(pool.get_ref(), search, 1536, "embedding:search").await {
                Ok(vec) => {
                    cache.insert(key, vec.clone()).await;
                    Some(vec)
                }
                Err(e) => {
                    log::warn!("Embedding fetch failed for search, falling back to FTS-only: {e}");
                    None
                }
            }
        }
    };

    let data: Vec<NoteListItem>;
    let total: i64;

    if let Some(ref emb) = query_embedding {
        // ── Hybrid RRF: FTS + Vector + Trigram ──
        let pg_vec = pgvector::Vector::from(emb.clone());
        let vector_str = format!("[{}]", pg_vec.as_slice().iter()
            .map(|x| x.to_string())
            .collect::<Vec<_>>()
            .join(","));
        let k: f64 = 60.0; // RRF constant

        // Build the RRF SQL: three pools of 100 candidates each, combined and reranked
        let hybrid_sql = format!(
            r#"
            WITH
            fts_pool AS (
                SELECT n.id, n.title, n.tags, n.folder, n.created_at, n.updated_at,
                       ({headline}) AS headline,
                       ts_rank(n.content_tsv, {tsq}) AS score_fts,
                       ROW_NUMBER() OVER (ORDER BY ts_rank(n.content_tsv, {tsq}) DESC) AS rn_fts
                FROM notes n
                WHERE {filter} AND n.content_tsv @@ {tsq}
                ORDER BY score_fts DESC
                LIMIT 100
            ),
            vec_pool AS (
                SELECT n.id, n.title, n.tags, n.folder, n.created_at, n.updated_at,
                       NULL::TEXT AS headline,
                       (1.0 - (n.embedding <=> '{vec}'::vector)) AS score_vec,
                       ROW_NUMBER() OVER (ORDER BY (1.0 - (n.embedding <=> '{vec}'::vector)) DESC) AS rn_vec
                FROM notes n
                WHERE {filter} AND n.embedding IS NOT NULL
                ORDER BY score_vec DESC
                LIMIT 100
            ),
            tri_pool AS (
                SELECT n.id, n.title, n.tags, n.folder, n.created_at, n.updated_at,
                       NULL::TEXT AS headline,
                       similarity(n.title, '{search_esc}') AS score_tri,
                       ROW_NUMBER() OVER (ORDER BY similarity(n.title, '{search_esc}') DESC) AS rn_tri
                FROM notes n
                WHERE {filter} AND n.title % '{search_esc}'
                ORDER BY score_tri DESC
                LIMIT 100
            ),
            combined AS (
                SELECT id, title, tags, folder, created_at, updated_at, headline,
                       COALESCE(1.0 / ({k} + rn_fts), 0.0) AS rrf_fts,
                       0.0 AS rrf_vec, 0.0 AS rrf_tri
                FROM fts_pool
                UNION ALL
                SELECT id, title, tags, folder, created_at, updated_at, headline,
                       0.0 AS rrf_fts,
                       COALESCE(1.0 / ({k} + rn_vec), 0.0) AS rrf_vec,
                       0.0 AS rrf_tri
                FROM vec_pool
                UNION ALL
                SELECT id, title, tags, folder, created_at, updated_at, headline,
                       0.0 AS rrf_fts, 0.0 AS rrf_vec,
                       COALESCE(1.0 / ({k} + rn_tri), 0.0) AS rrf_tri
                FROM tri_pool
            )
            SELECT id, title, tags, folder, created_at, updated_at, headline, rrf_score,
                   COUNT(*) OVER() AS total_hits
            FROM (
                SELECT id, title, tags, folder, created_at, updated_at, MAX(headline) AS headline,
                       (SUM(rrf_fts) + SUM(rrf_vec) + SUM(rrf_tri))::FLOAT8 AS rrf_score
                FROM combined
                GROUP BY id, title, tags, folder, created_at, updated_at
                ORDER BY rrf_score DESC
                LIMIT {limit} OFFSET {offset}
            ) ranked
            "#,
            headline = headline_expr,
            tsq = tsquery,
            vec = vector_str,
            search_esc = search.replace('\'', "''"),
            filter = filter_sql,
            k = k,
            limit = limit,
            offset = offset,
        );

        // Build and run the hybrid data query
        let mut q = sqlx::query_as::<_, (Uuid, String, Vec<String>, Option<String>, Option<chrono::DateTime<chrono::Utc>>, Option<chrono::DateTime<chrono::Utc>>, Option<String>, f64, i64)>(&hybrid_sql)
            .bind(&user.user_id);
        if let Some(f) = folder { q = q.bind(f); }
        if let Some(t) = tag { q = q.bind(t); }

        match q.fetch_all(pool.get_ref()).await {
            Ok(rows) => {
                total = rows.first().map(|r| r.8).unwrap_or(0);
                data = rows.into_iter().map(|(id, title, tags, folder, created_at, updated_at, headline, score, _)| {
                    NoteListItem { id, title, tags, folder, created_at, updated_at, headline: render_headline(headline), score: Some(score), deleted_at: None }
                }).collect();
            }
            Err(e) => {
                log::error!("hybrid search failed: {e}");
                return HttpResponse::InternalServerError().json(err("Search failed"));
            }
        }
    } else {
        // ── Fallback: FTS-only (existing behavior) ──
        let mut where_clauses = vec![
            format!("user_id = $1"),
            "deleted_at IS NULL".to_string(),
            format!("content_tsv @@ {}", tsquery),
        ];
        let mut idx = 2u32;
        if folder.is_some() { where_clauses.push(format!("folder = ${}", idx)); idx += 1; }
        if tag.is_some() { where_clauses.push(format!("${} = ANY(tags)", idx)); idx += 1; }
        let where_sql = where_clauses.join(" AND ");

        let count_sql = format!("SELECT COUNT(*) FROM notes WHERE {}", where_sql);
        let mut count_q = sqlx::query_as::<_, (i64,)>(&count_sql).bind(&user.user_id);
        if let Some(f) = folder { count_q = count_q.bind(f); }
        if let Some(t) = tag { count_q = count_q.bind(t); }
        total = match count_q.fetch_one(pool.get_ref()).await {
            Ok(c) => c.0,
            Err(e) => {
                log::error!("search count failed: {e}");
                return HttpResponse::InternalServerError().json(err("Search failed"));
            }
        };

        let data_sql = format!(
            "SELECT id, title, tags, folder, created_at, updated_at, ({}) AS headline, \
             (ts_rank(content_tsv, {}))::FLOAT8 AS score \
             FROM notes WHERE {} \
             ORDER BY score DESC, updated_at DESC \
             LIMIT ${} OFFSET ${}",
            headline_expr, tsquery, where_sql, idx, idx + 1
        );

        let mut q = sqlx::query_as::<_, (Uuid, String, Vec<String>, Option<String>, Option<chrono::DateTime<chrono::Utc>>, Option<chrono::DateTime<chrono::Utc>>, Option<String>, f64)>(&data_sql)
            .bind(&user.user_id);
        if let Some(f) = folder { q = q.bind(f); }
        if let Some(t) = tag { q = q.bind(t); }
        q = q.bind(limit).bind(offset);

        match q.fetch_all(pool.get_ref()).await {
            Ok(rows) => {
                data = rows.into_iter().map(|(id, title, tags, folder, created_at, updated_at, headline, score)| {
                    NoteListItem { id, title, tags, folder, created_at, updated_at, headline: render_headline(headline), score: Some(score), deleted_at: None }
                }).collect();
            }
            Err(e) => {
                log::error!("search failed: {e}");
                return HttpResponse::InternalServerError().json(err("Search failed"));
            }
        }
    }

    HttpResponse::Ok().json(NoteListResponse {
        data,
        total,
        limit,
        offset,
    })
}

// ── GET SINGLE NOTE ──────────────────────────────────────────────────────

pub async fn get_note(
    user: AuthenticatedUser,
    path: web::Path<Uuid>,
    pool: web::Data<DbPool>,
) -> impl Responder {
    if let Some(r) = require_read(&user) {
        return r;
    }
    let id = path.into_inner();

    let sql = format!("SELECT {} FROM notes WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL", NOTE_FIELDS);
    match sqlx::query_as::<_, Note>(&sql)
        .bind(id)
        .bind(&user.user_id)
        .fetch_optional(pool.get_ref())
        .await
    {
        Ok(Some(note)) => HttpResponse::Ok().json(note),
        Ok(None) => HttpResponse::NotFound().json(err("Note not found")),
        Err(e) => {
            log::error!("notes get failed: {e}");
            HttpResponse::InternalServerError().json(err("Failed to fetch note"))
        }
    }
}

// ── RESOLVE A [[LINK]] ───────────────────────────────────────────────────

#[derive(Debug, serde::Deserialize)]
pub struct ResolveQuery {
    /// The title a `[[Title]]` link names.
    pub title: String,
    /// The note the link is in: among notes with the same title, one in its folder wins.
    pub from: Option<Uuid>,
}

/// The note a `[[Title]]` link in a note names: the title matched whole, case and
/// surrounding spaces aside. Several with that title: the one in the linking note's
/// folder, then the most recently updated. `{id, title, folder}`, or 404.
pub async fn resolve_note(user: AuthenticatedUser, q: web::Query<ResolveQuery>, pool: web::Data<DbPool>) -> impl Responder {
    if let Some(r) = require_read(&user) {
        return r;
    }
    let title = q.title.trim();
    if title.is_empty() {
        return HttpResponse::BadRequest().json(err("title is required"));
    }
    let found: Result<Option<(Uuid, String, String)>, _> = sqlx::query_as(
        "SELECT n.id, n.title, n.folder FROM notes n
          WHERE n.user_id = $1 AND n.deleted_at IS NULL AND lower(trim(n.title)) = lower($2)
          ORDER BY (n.folder = (SELECT f.folder FROM notes f WHERE f.id = $3 AND f.user_id = $1)) IS TRUE DESC, n.updated_at DESC
          LIMIT 1",
    )
    .bind(&user.user_id)
    .bind(title)
    .bind(q.from)
    .fetch_optional(pool.get_ref())
    .await;
    match found {
        Ok(Some((id, title, folder))) => HttpResponse::Ok().json(serde_json::json!({ "id": id, "title": title, "folder": folder })),
        Ok(None) => HttpResponse::NotFound().json(err("No note with that title")),
        Err(e) => {
            log::error!("notes resolve failed: {e}");
            HttpResponse::InternalServerError().json(err("Failed to resolve the link"))
        }
    }
}

// ── CREATE NOTE ──────────────────────────────────────────────────────────

pub async fn create_note(
    user: AuthenticatedUser,
    body: web::Json<CreateNoteRequest>,
    pool: web::Data<DbPool>,
    bus: web::Data<NotesEventBus>,
) -> impl Responder {
    if let Some(r) = require_write(&user) {
        return r;
    }

    let tags = normalize_tags(&body.tags);
    if let Some(r) = validate_note(&body.title, &body.content, &tags, &body.folder) {
        return r;
    }

    let sql = format!(
        "INSERT INTO notes (user_id, title, content, tags, folder) \
         VALUES ($1, $2, $3, $4, $5) \
         RETURNING {}",
        NOTE_FIELDS
    );

    match sqlx::query_as::<_, Note>(&sql)
        .bind(&user.user_id)
        .bind(&body.title)
        .bind(&body.content)
        .bind(&tags)
        .bind(&body.folder)
        .fetch_one(pool.get_ref())
        .await
    {
        Ok(note) => {
            // Enqueue embedding generation (non-blocking; fire-and-forget)
            let pool_clone = pool.get_ref().clone();
            let note_id = note.id;
            let content = note.content.clone();
            tokio::spawn(async move {
                if let Err(e) = sqlx::query(
                    "INSERT INTO embedding_jobs (note_id, content) VALUES ($1, $2)"
                )
                .bind(note_id)
                .bind(content)
                .execute(&pool_clone)
                .await
                {
                    log::error!("Failed to enqueue embedding job for note {note_id}: {e}");
                }
            });
            bus.publish(NoteAction::Created, note.id);
            Event::new("note", "created", Severity::Info)
                .user(&user)
                .entity("note", note.id)
                .emit();
            HttpResponse::Created().json(note)
        }
        Err(e) => {
            log::error!("notes create failed: {e}");
            HttpResponse::BadRequest().json(err("Failed to create note"))
        }
    }
}

// ── UPDATE NOTE ──────────────────────────────────────────────────────────

pub async fn update_note(
    user: AuthenticatedUser,
    path: web::Path<Uuid>,
    body: web::Json<UpdateNoteRequest>,
    pool: web::Data<DbPool>,
    bus: web::Data<NotesEventBus>,
) -> impl Responder {
    if let Some(r) = require_write(&user) {
        return r;
    }
    let id = path.into_inner();

    // Fetch existing
    let existing_sql = format!("SELECT {} FROM notes WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL", NOTE_FIELDS);
    let existing: Option<Note> = match sqlx::query_as::<_, Note>(&existing_sql)
        .bind(id)
        .bind(&user.user_id)
        .fetch_optional(pool.get_ref())
        .await
    {
        Ok(v) => v,
        Err(e) => {
            log::error!("notes update lookup failed: {e}");
            return HttpResponse::InternalServerError().json(err("Lookup failed"));
        }
    };

    let existing = match existing {
        Some(e) => e,
        None => return HttpResponse::NotFound().json(err("Note not found")),
    };

    let new_title = body.title.clone().unwrap_or(existing.title);
    let new_content = body.content.clone().unwrap_or(existing.content);
    let new_tags = normalize_tags(&body.tags.clone().unwrap_or(existing.tags));
    let new_folder = body.folder.clone().or(existing.folder);

    // Validate merged values
    if let Some(r) = validate_note(&new_title, &new_content, &new_tags, new_folder.as_deref().unwrap_or("/")) {
        return r;
    }

    // `updated_at`, `content_tsv` and the version snapshot are handled by the
    // `trg_notes_version` trigger; the transaction exists so the trigger can
    // read the change source (see versions::set_change_source).
    let sql = format!(
        "UPDATE notes SET title = $1, content = $2, tags = $3, folder = $4 \
         WHERE id = $5 AND user_id = $6 AND deleted_at IS NULL \
         RETURNING {}",
        NOTE_FIELDS
    );

    let update_res: Result<Note, sqlx::Error> = async {
        let mut tx = pool.get_ref().begin().await?;
        super::versions::set_change_source(&mut tx, "user").await?;
        let note = sqlx::query_as::<_, Note>(&sql)
            .bind(&new_title)
            .bind(&new_content)
            .bind(&new_tags)
            .bind(&new_folder)
            .bind(id)
            .bind(&user.user_id)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(note)
    }
    .await;

    match update_res {
        Ok(note) => {
            // Enqueue embedding regeneration (non-blocking; fire-and-forget)
            let pool_clone = pool.get_ref().clone();
            let note_id = note.id;
            let content = note.content.clone();
            tokio::spawn(async move {
                // Delete any pending jobs for this note (avoid duplicates)
                let _ = sqlx::query(
                    "DELETE FROM embedding_jobs WHERE note_id = $1"
                )
                .bind(note_id)
                .execute(&pool_clone)
                .await;
                if let Err(e) = sqlx::query(
                    "INSERT INTO embedding_jobs (note_id, content) VALUES ($1, $2)"
                )
                .bind(note_id)
                .bind(content)
                .execute(&pool_clone)
                .await
                {
                    log::error!("Failed to enqueue embedding job for note {note_id}: {e}");
                }
            });
            bus.publish(NoteAction::Updated, note.id);
            Event::new("note", "updated", Severity::Info)
                .user(&user)
                .entity("note", note.id)
                .emit();
            HttpResponse::Ok().json(note)
        }
        Err(e) => {
            log::error!("notes update failed: {e}");
            HttpResponse::BadRequest().json(err("Failed to update note"))
        }
    }
}

// ── DELETE NOTE (soft) ─────────────────────────────────────────────────────
//
// Default delete is a *soft* delete: stamp `deleted_at` so the note drops out of
// every live listing but keeps its content, folder path and attachments intact
// for restore from the Trash. Permanent removal is a separate endpoint.

pub async fn delete_note(
    user: AuthenticatedUser,
    path: web::Path<Uuid>,
    pool: web::Data<DbPool>,
    bus: web::Data<NotesEventBus>,
) -> impl Responder {
    if let Some(r) = require_write(&user) {
        return r;
    }
    let id = path.into_inner();

    match sqlx::query(
        "UPDATE notes SET deleted_at = NOW() WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL",
    )
    .bind(id)
    .bind(&user.user_id)
    .execute(pool.get_ref())
    .await
    {
        Ok(res) if res.rows_affected() > 0 => {
            // Listeners treat this like a removal — the note leaves live views.
            bus.publish(NoteAction::Deleted, id);
            Event::new("note", "deleted", Severity::Info)
                .user(&user)
                .entity("note", id)
                .emit();
            HttpResponse::Ok().json(serde_json::json!({ "deleted": true, "id": id }))
        }
        Ok(_) => HttpResponse::NotFound().json(err("Note not found")),
        Err(e) => {
            log::error!("notes soft-delete failed: {e}");
            HttpResponse::InternalServerError().json(err("Failed to delete note"))
        }
    }
}

// ── RESTORE NOTE ───────────────────────────────────────────────────────────
//
// PUT /admin/notes/{id}/restore — clear `deleted_at`, bringing a trashed note
// back to its original folder.

pub async fn restore_note(
    user: AuthenticatedUser,
    path: web::Path<Uuid>,
    pool: web::Data<DbPool>,
    bus: web::Data<NotesEventBus>,
) -> impl Responder {
    if let Some(r) = require_write(&user) {
        return r;
    }
    let id = path.into_inner();

    match sqlx::query(
        "UPDATE notes SET deleted_at = NULL WHERE id = $1 AND user_id = $2 AND deleted_at IS NOT NULL",
    )
    .bind(id)
    .bind(&user.user_id)
    .execute(pool.get_ref())
    .await
    {
        Ok(res) if res.rows_affected() > 0 => {
            // Reappears in live views — surface as a create so listeners re-add it.
            bus.publish(NoteAction::Created, id);
            HttpResponse::Ok().json(serde_json::json!({ "restored": true, "id": id }))
        }
        Ok(_) => HttpResponse::NotFound().json(err("Note not found in trash")),
        Err(e) => {
            log::error!("notes restore failed: {e}");
            HttpResponse::InternalServerError().json(err("Failed to restore note"))
        }
    }
}

// ── PERMANENTLY DELETE NOTE ────────────────────────────────────────────────
//
// DELETE /admin/notes/{id}/permanent — hard delete. The DB row goes (cascading
// its embedding jobs and shares), then we best-effort purge the note's uploaded
// attachments from S3 under `notes-attachments/{id}/`. The row is removed first:
// an orphaned object is less harmful than a note whose files vanished while it
// still exists.

pub async fn permanently_delete_note(
    user: AuthenticatedUser,
    path: web::Path<Uuid>,
    pool: web::Data<DbPool>,
    bus: web::Data<NotesEventBus>,
) -> impl Responder {
    if let Some(r) = require_write(&user) {
        return r;
    }
    let id = path.into_inner();

    match sqlx::query("DELETE FROM notes WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(&user.user_id)
        .execute(pool.get_ref())
        .await
    {
        Ok(res) if res.rows_affected() > 0 => {
            purge_note_attachments(pool.get_ref(), id).await;
            bus.publish(NoteAction::Deleted, id);
            HttpResponse::Ok().json(serde_json::json!({ "deleted": true, "permanent": true, "id": id }))
        }
        Ok(_) => HttpResponse::NotFound().json(err("Note not found")),
        Err(e) => {
            log::error!("notes permanent-delete failed: {e}");
            HttpResponse::InternalServerError().json(err("Failed to delete note"))
        }
    }
}

// Best-effort removal of a note's uploaded attachments from S3. Attachments live
// under the `notes-attachments/{note_id}/` prefix (see frontend `attachments.js`).
// Cleanup failures (e.g. store not configured) are logged, never fatal — the DB
// row is already gone by the time we get here.
async fn purge_note_attachments(pool: &DbPool, id: Uuid) {
    let prefix = format!("notes-attachments/{id}/");
    match crate::apps::storage::handlers::purge_prefix(pool, &prefix).await {
        Ok(n) if n > 0 => log::info!("purged {n} attachment object(s) for note {id}"),
        Ok(_) => {}
        Err(e) => log::warn!("attachment cleanup skipped for note {id}: {e}"),
    }
}

// ── LIST TRASH ──────────────────────────────────────────────────────────────
//
// GET /admin/notes/trash — soft-deleted notes, newest-trashed first. Returns the
// standard list shape, with `deleted_at` populated so the UI can show age.

pub async fn list_trash(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    query: web::Query<ListNotesQuery>,
) -> impl Responder {
    if let Some(r) = require_read(&user) {
        return r;
    }

    let limit = query.limit.unwrap_or(200).clamp(1, 10000);
    let offset = query.offset.unwrap_or(0).max(0);

    let total: (i64,) = match sqlx::query_as(
        "SELECT COUNT(*) FROM notes WHERE user_id = $1 AND deleted_at IS NOT NULL",
    )
    .bind(&user.user_id)
    .fetch_one(pool.get_ref())
    .await
    {
        Ok(c) => c,
        Err(e) => {
            log::error!("trash count failed: {e}");
            return HttpResponse::InternalServerError().json(err("Failed to count trash"));
        }
    };

    let sql = format!(
        "SELECT {}, deleted_at FROM notes \
         WHERE user_id = $1 AND deleted_at IS NOT NULL \
         ORDER BY deleted_at DESC LIMIT $2 OFFSET $3",
        LIST_FIELDS
    );

    match sqlx::query_as::<_, NoteListItem>(&sql)
        .bind(&user.user_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool.get_ref())
        .await
    {
        Ok(data) => HttpResponse::Ok().json(NoteListResponse {
            data,
            total: total.0,
            limit,
            offset,
        }),
        Err(e) => {
            log::error!("trash list failed: {e}");
            HttpResponse::InternalServerError().json(err("Failed to fetch trash"))
        }
    }
}

// ── RENAME FOLDER ─────────────────────────────────────────────────────────
//
// Folders are ephemeral (just the `folder` path on notes), so renaming/moving
// one is a bulk prefix-rewrite over every note at that path and any subfolder.
// e.g. from="/banking", to="/finance" turns "/banking" → "/finance" and
// "/banking/cards" → "/finance/cards".
pub async fn rename_folder(
    user: AuthenticatedUser,
    body: web::Json<RenameFolderRequest>,
    pool: web::Data<DbPool>,
    bus: web::Data<NotesEventBus>,
) -> impl Responder {
    if let Some(r) = require_write(&user) {
        return r;
    }

    let from = body.from.trim().to_string();
    let to = body.to.trim().to_string();

    // Validate both paths look like folders.
    for (label, p) in [("from", &from), ("to", &to)] {
        if p.is_empty() || p == "/" {
            return HttpResponse::BadRequest()
                .json(err(format!("'{label}' must be a non-root folder path")));
        }
        if !p.starts_with('/') {
            return HttpResponse::BadRequest()
                .json(err(format!("'{label}' must start with /")));
        }
        if p.len() > 255 {
            return HttpResponse::BadRequest()
                .json(err(format!("'{label}' must be 255 chars or fewer")));
        }
    }
    if from == to {
        return HttpResponse::BadRequest().json(err("Source and target folders are the same"));
    }
    // Refuse to move a folder into itself (would recurse the prefix).
    if to.starts_with(&format!("{from}/")) {
        return HttpResponse::BadRequest()
            .json(err("Cannot move a folder into one of its own subfolders"));
    }

    // Rewrite the prefix: an exact match becomes `to` (substring past the prefix
    // is empty), a subfolder keeps its tail (e.g. "/x/sub" → "/to/sub").
    let from_like = format!("{from}/%");
    let from_len = from.chars().count() as i32;
    let sql = "UPDATE notes \
         SET folder = $1 || substring(folder FROM $2) \
         WHERE user_id = $3 AND deleted_at IS NULL AND (folder = $4 OR folder LIKE $5) \
         RETURNING id";

    let rename_res: Result<Vec<(Uuid,)>, sqlx::Error> = async {
        let mut tx = pool.get_ref().begin().await?;
        super::versions::set_change_source(&mut tx, "user").await?;
        let rows = sqlx::query_as::<_, (Uuid,)>(sql)
            .bind(&to)
            .bind(from_len + 1)
            .bind(&user.user_id)
            .bind(&from)
            .bind(&from_like)
            .fetch_all(&mut *tx)
            .await?;
        // Pigeon's leave to tell people from a folder (`apps::pigeon::access`) follows the
        // folder: where the holder already has one on the new path, that one stays; and no
        // leave survives a move into /contacts, which is never told.
        sqlx::query(
            "DELETE FROM db_pigeon_grants g WHERE g.user_id = $3 AND (g.folder = $4 OR g.folder LIKE $5) AND EXISTS (
                 SELECT 1 FROM db_pigeon_grants k WHERE k.user_id = g.user_id AND k.id <> g.id AND k.permission IS NOT NULL
                    AND COALESCE(k.contact_id, k.conversation_id, k.group_id) = COALESCE(g.contact_id, g.conversation_id, g.group_id)
                    AND k.folder = $1 || substring(g.folder FROM $2))",
        )
        .bind(&to)
        .bind(from_len + 1)
        .bind(&user.user_id)
        .bind(&from)
        .bind(&from_like)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE db_pigeon_grants SET folder = $1 || substring(folder FROM $2) WHERE user_id = $3 AND (folder = $4 OR folder LIKE $5)")
            .bind(&to)
            .bind(from_len + 1)
            .bind(&user.user_id)
            .bind(&from)
            .bind(&from_like)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM db_pigeon_grants WHERE user_id = $1 AND (folder = '/contacts' OR folder LIKE '/contacts/%')").bind(&user.user_id).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(rows)
    }
    .await;

    match rename_res {
        Ok(rows) => {
            // Folder is metadata-only, so no embeddings change — just notify
            // listeners that these notes moved.
            for (id,) in &rows {
                bus.publish(NoteAction::Updated, *id);
            }
            HttpResponse::Ok().json(serde_json::json!({
                "from": from,
                "to": to,
                "updated": rows.len(),
            }))
        }
        Err(e) => {
            log::error!("notes folder rename failed: {e}");
            HttpResponse::InternalServerError().json(err("Failed to rename folder"))
        }
    }
}

// ── LIST TAGS ─────────────────────────────────────────────────────────────

pub async fn list_tags(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
) -> impl Responder {
    if let Some(r) = require_read(&user) {
        return r;
    }

    let sql = "SELECT DISTINCT UNNEST(tags) AS tag FROM notes WHERE user_id = $1 AND deleted_at IS NULL ORDER BY tag";
    match sqlx::query_as::<_, (String,)>(sql)
        .bind(&user.user_id)
        .fetch_all(pool.get_ref())
        .await
    {
        Ok(rows) => {
            let tags: Vec<String> = rows.into_iter().map(|(t,)| t).collect();
            HttpResponse::Ok().json(tags)
        }
        Err(e) => {
            log::error!("notes tags failed: {e}");
            HttpResponse::InternalServerError().json(err("Failed to fetch tags"))
        }
    }
}

// ── LIST FOLDERS ──────────────────────────────────────────────────────────

pub async fn list_folders(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
) -> impl Responder {
    if let Some(r) = require_read(&user) {
        return r;
    }

    let sql = "SELECT DISTINCT folder FROM notes WHERE user_id = $1 AND deleted_at IS NULL AND folder IS NOT NULL ORDER BY folder";
    match sqlx::query_as::<_, (String,)>(sql)
        .bind(&user.user_id)
        .fetch_all(pool.get_ref())
        .await
    {
        Ok(rows) => {
            let folders: Vec<String> = rows.into_iter().map(|(f,)| f).collect();
            HttpResponse::Ok().json(folders)
        }
        Err(e) => {
            log::error!("notes folders failed: {e}");
            HttpResponse::InternalServerError().json(err("Failed to fetch folders"))
        }
    }
}

// ── SEARCH FOLDERS ────────────────────────────────────────────────────────

pub async fn search_folders(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    query: web::Query<super::models::FolderSearchQuery>,
) -> impl Responder {
    use super::models::FolderMatch;
    use std::collections::HashMap;

    if let Some(r) = require_read(&user) {
        return r;
    }

    let needle = query.q.as_deref().unwrap_or("").trim().to_lowercase();
    let limit = query.limit.unwrap_or(20).clamp(1, 100) as usize;

    if needle.is_empty() {
        return HttpResponse::Ok().json(Vec::<FolderMatch>::new());
    }

    // Collect distinct folders with their direct file counts. We expand to
    // every ancestor path in Rust so that a folder like "/projects" surfaces
    // even when only "/projects/foo/bar/plan" exists in notes.folder.
    let sql = "SELECT folder, COUNT(*)::BIGINT FROM notes \
               WHERE user_id = $1 AND deleted_at IS NULL AND folder IS NOT NULL AND folder <> '' \
               GROUP BY folder";
    let rows: Vec<(String, i64)> = match sqlx::query_as(sql)
        .bind(&user.user_id)
        .fetch_all(pool.get_ref())
        .await
    {
        Ok(r) => r,
        Err(e) => {
            log::error!("folder search load failed: {e}");
            return HttpResponse::InternalServerError().json(err("Folder search failed"));
        }
    };

    let mut counts: HashMap<String, i64> = HashMap::new();
    for (folder, count) in rows {
        if folder == "/" {
            continue;
        }
        let mut cur = String::new();
        for seg in folder.split('/').filter(|s| !s.is_empty()) {
            cur.push('/');
            cur.push_str(seg);
            *counts.entry(cur.clone()).or_insert(0) += count;
        }
    }

    // Score: prefer leaf prefix > leaf substring > path substring; tiebreak by
    // shallower depth then alphabetical so parents sit above their children.
    let mut scored: Vec<(f64, FolderMatch)> = counts
        .into_iter()
        .filter_map(|(path, file_count)| {
            let leaf = path.rsplit('/').next().unwrap_or("").to_string();
            let leaf_lc = leaf.to_lowercase();
            let path_lc = path.to_lowercase();
            let leaf_hit = leaf_lc.contains(&needle);
            let path_hit = path_lc.contains(&needle);
            if !leaf_hit && !path_hit {
                return None;
            }
            let mut score = 0.0_f64;
            if leaf_lc == needle {
                score += 4.0;
            } else if leaf_lc.starts_with(&needle) {
                score += 3.0;
            } else if leaf_hit {
                score += 2.0;
            }
            if path_hit {
                score += 0.5;
            }
            score -= (path.matches('/').count() as f64) * 0.05;
            Some((score, FolderMatch { path, leaf, file_count }))
        })
        .collect();

    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.path.cmp(&b.1.path))
    });

    let out: Vec<FolderMatch> = scored.into_iter().take(limit).map(|(_, m)| m).collect();
    HttpResponse::Ok().json(out)
}

// ── BROWSE FOLDER ─────────────────────────────────────────────────────────

pub async fn browse_folder(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
    query: web::Query<super::models::BrowseQuery>,
) -> impl Responder {
    use super::models::{BrowseResponse, NoteListItem};

    if let Some(r) = require_read(&user) {
        return r;
    }

    let path = query.path.as_deref().unwrap_or("/");

    // Validate path
    if !path.starts_with('/') {
        return HttpResponse::BadRequest().json(err("Path must start with /"));
    }

    // ── Files directly in this folder ──
    let files_sql = "SELECT id, title, tags, folder, created_at, updated_at \
                     FROM notes WHERE user_id = $1 AND deleted_at IS NULL AND folder = $2 \
                     ORDER BY updated_at DESC";

    let files: Vec<NoteListItem> = match sqlx::query_as::<_, NoteListItem>(files_sql)
        .bind(&user.user_id)
        .bind(path)
        .fetch_all(pool.get_ref())
        .await
    {
        Ok(f) => f,
        Err(e) => {
            log::error!("notes browse files failed: {e}");
            return HttpResponse::InternalServerError().json(err("Browse failed"));
        }
    };

    // ── Direct subfolders (one level deep) ──
    // The subfolder name is the first path segment after the prefix. Use plain
    // string functions with bound parameters — interpolating the path into a
    // regex breaks on folder names with metacharacters (e.g. "[Project Plans]").
    let prefix = format!("{}/", path.trim_end_matches('/'));
    let like_pattern = format!(
        "{}%",
        prefix
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );

    let subfolder_sql =
        "SELECT DISTINCT split_part(substr(folder, length($2) + 1), '/', 1) AS name \
         FROM notes WHERE user_id = $1 AND deleted_at IS NULL AND folder LIKE $3 \
         ORDER BY name";

    let subfolders: Vec<String> = match sqlx::query_as::<_, (Option<String>,)>(subfolder_sql)
        .bind(&user.user_id)
        .bind(&prefix)
        .bind(&like_pattern)
        .fetch_all(pool.get_ref())
        .await
    {
        Ok(rows) => rows
            .into_iter()
            .filter_map(|(s,)| s.filter(|n| !n.is_empty()))
            .collect(),
        Err(e) => {
            log::error!("notes browse subfolders failed: {e}");
            return HttpResponse::InternalServerError().json(err("Browse failed"));
        }
    };

    HttpResponse::Ok().json(BrowseResponse {
        path: path.to_string(),
        files,
        subfolders,
    })
}

// DELETE /admin/notes/trash — permanently remove every trashed note for the
// user. Collect the ids first so we can purge each note's S3 attachments after
// the rows (and their cascaded jobs/shares) are gone.
pub async fn empty_trash(
    user: AuthenticatedUser,
    pool: web::Data<DbPool>,
) -> impl Responder {
    if let Some(resp) = require_write(&user) {
        return resp;
    }

    let ids: Vec<(Uuid,)> = match sqlx::query_as(
        "SELECT id FROM notes WHERE user_id = $1 AND deleted_at IS NOT NULL",
    )
    .bind(&user.user_id)
    .fetch_all(pool.get_ref())
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            log::error!("empty trash lookup failed: {e}");
            return HttpResponse::InternalServerError().json(err("Failed to empty trash"));
        }
    };

    if ids.is_empty() {
        return HttpResponse::Ok().json(serde_json::json!({
            "message": "Trash already empty",
            "deleted_count": 0
        }));
    }

    let result = sqlx::query("DELETE FROM notes WHERE user_id = $1 AND deleted_at IS NOT NULL")
        .bind(&user.user_id)
        .execute(pool.get_ref())
        .await;

    match result {
        Ok(res) => {
            for (id,) in &ids {
                purge_note_attachments(pool.get_ref(), *id).await;
            }
            HttpResponse::Ok().json(serde_json::json!({
                "message": "Trash emptied successfully",
                "deleted_count": res.rows_affected()
            }))
        }
        Err(e) => {
            log::error!("empty trash failed: {e}");
            HttpResponse::InternalServerError().json(err("Failed to empty trash"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{render_headline, HL_START, HL_STOP};

    #[test]
    fn escapes_markup_from_the_note_body() {
        // `ts_headline` hands back the note's own text verbatim; the snippet is
        // interpolated into the DOM, so nothing but our own <b> may survive.
        let raw = format!("my bank {HL_START}secret{HL_STOP} <img src=x onerror=alert(1)>");
        let out = render_headline(Some(raw)).unwrap();
        assert_eq!(
            out,
            "my bank <b>secret</b> &lt;img src=x onerror=alert(1)&gt;"
        );
        assert!(!out.contains("<img"));
    }

    #[test]
    fn a_sentinel_typed_into_a_note_cannot_smuggle_anything_worse() {
        let raw = format!("{HL_START}<script>alert(1)</script>{HL_STOP}");
        let out = render_headline(Some(raw)).unwrap();
        assert_eq!(out, "<b>&lt;script&gt;alert(1)&lt;/script&gt;</b>");
    }

    #[test]
    fn passes_none_through() {
        assert!(render_headline(None).is_none());
    }
}
