//! The vault's one search over the notes: the web app's, Ctrl+K's, the assistants' over MCP, Piuma's
//! and Pigeon's (over the notes it was given). Hybrid, on sections: three pools ranked apart and
//! merged by reciprocal rank, words (each by how rare it is), meaning (the vectors) and titles
//! (their spelling). Each note comes once, with its best section.

use std::sync::OnceLock;
use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::FromRow;
use uuid::Uuid;

use super::index::DIMS;
use crate::apps::embeddings;
use crate::db::db::DbPool;

/// What each pool brings to the merge.
const POOL: i64 = 80;
/// The words of a question that are looked for, at most.
const WORDS: usize = 40;
/// With no vector for the question, the mean of this many best sections by words stands in for it.
const SEEDS: i32 = 5;

/// Which notes are looked in; all of the user's when nothing is set.
#[derive(Debug, Default, Clone)]
pub struct Within {
    /// Exactly this folder.
    pub folder: Option<String>,
    pub tag: Option<String>,
    /// These notes and no others.
    pub only: Option<Vec<Uuid>>,
}

#[derive(Debug, FromRow)]
pub struct Hit {
    pub id: Uuid,
    pub title: String,
    pub tags: Vec<String>,
    pub folder: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
    pub updated_by: Option<String>,
    pub heading_path: String,
    pub anchor: Option<String>,
    /// The section's words around the match, the matched ones between `HL_START` and `HL_STOP`.
    pub snippet: String,
    pub by_words: bool,
    pub by_meaning: bool,
    pub score: f64,
    pub total: i64,
}

/// A section whole, for an answer to be written from.
#[derive(Debug, Clone, FromRow)]
pub struct Passage {
    pub id: Uuid,
    pub title: String,
    pub heading_path: String,
    pub anchor: Option<String>,
    pub text: String,
}

/// Sentinels around the matched words. Plain ASCII (Postgres drops control characters from the
/// options), and nothing a note would hold: `ts_headline` doesn't escape the note's own text, so the
/// page's tags are only made after it is (`headline`).
pub const HL_START: &str = "@@PVHLS@@";
pub const HL_STOP: &str = "@@PVHLE@@";

/// A snippet as HTML that is safe to show: escaped, then the matched words in `<b>`.
pub fn headline(raw: &str) -> String {
    // the marks of Markdown say nothing in a line of text
    let raw = raw.replace("**", "").replace("[[", "").replace("]]", "").replace('`', "");
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
        .replace(HL_START, "<b>")
        .replace(HL_STOP, "</b>")
}

/// A snippet as plain words.
pub fn plain(raw: &str) -> String {
    raw.replace(HL_START, "").replace(HL_STOP, "")
}

/// The words looked for: lowercase, each once.
fn words(q: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in q.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).map(str::to_lowercase) {
        if !out.contains(&w) {
            out.push(w);
        }
    }
    out.truncate(WORDS);
    out
}

fn kept() -> &'static moka::future::Cache<String, String> {
    static C: OnceLock<moka::future::Cache<String, String>> = OnceLock::new();
    C.get_or_init(|| moka::future::Cache::builder().max_capacity(10_000).time_to_live(Duration::from_secs(86_400)).build())
}

/// The question's vector, as Postgres reads it. `quick`: only one kept from before (a page that
/// searches as one types would ask for each letter). None: its best sections by words stand in.
async fn vector(pool: &DbPool, q: &str, quick: bool) -> Option<String> {
    let key = q.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    if let Some(v) = kept().get(&key).await {
        return Some(v);
    }
    if quick {
        return None;
    }
    match embeddings::embed(pool, q, DIMS, "embedding:search").await {
        Ok(v) => {
            let v = format!("[{}]", v.iter().map(f32::to_string).collect::<Vec<_>>().join(","));
            kept().insert(key, v.clone()).await;
            Some(v)
        }
        Err(e) => {
            log::warn!("notes search: by words only: {e}");
            None
        }
    }
}

/// The sections ranked, before they are grouped by note: `$1` the user, `$2` the question, `$3` its
/// words, `$4` its vector, `$5` the folder, `$6` the tag, `$7` the only notes looked in.
fn ranked() -> String {
    format!(
        r#"
        live AS (
            SELECT n.id FROM notes n
             WHERE n.user_id = $1 AND n.deleted_at IS NULL AND ($5::text IS NULL OR n.folder = $5)
               AND ($6::text IS NULL OR $6 = ANY(n.tags)) AND ($7::uuid[] IS NULL OR n.id = ANY($7))
        ),
        -- each word, by its start as written or by its stem; the ones that say nothing ("the") only
        -- when there are no others
        said AS (SELECT w, to_tsvector('english', w) = ''::tsvector AS idle FROM unnest($3::text[]) w),
        term AS (
            SELECT w, (quote_literal(w) || CASE WHEN length(w) > 2 THEN ':*' ELSE '' END)::tsquery || to_tsquery('english', quote_literal(w)) AS q
              FROM said WHERE NOT idle OR NOT EXISTS (SELECT 1 FROM said WHERE NOT idle)
        ),
        -- weighed by how rare it is among the sections (BM25's idf)
        terms AS (
            SELECT t.w, t.q, ln((n.n - t.df + 0.5) / (t.df + 0.5) + 1.0) AS idf
              FROM (SELECT term.w, term.q, (SELECT count(*) FROM note_sections s WHERE s.tsv @@ term.q) AS df FROM term) t,
                   (SELECT count(*) AS n FROM note_sections) n
        ),
        any_term AS (SELECT string_agg(q::text, ' | ')::tsquery AS q FROM terms),
        words AS (
            SELECT id, row_number() OVER (ORDER BY sc DESC, id) AS rn FROM (
                -- in the section's text, again in the note's title and in the section's own heading;
                -- more of the words in one section beats one word many times
                SELECT s.id,
                       (sum(t.idf * ts_rank(s.tsv, t.q, 1)) * 3.0
                        + sum(t.idf * CASE WHEN to_tsvector('simple', n.title) || to_tsvector('english', n.title) @@ t.q THEN 1.0 ELSE 0.0 END)
                        + sum(t.idf * CASE WHEN to_tsvector('simple', coalesce(s.anchor, '')) || to_tsvector('english', coalesce(s.anchor, '')) @@ t.q THEN 0.8 ELSE 0.0 END))
                       * (1.0 + count(*)::float8 / greatest((SELECT count(*) FROM terms), 1)) AS sc
                  FROM note_sections s JOIN notes n ON n.id = s.note_id JOIN terms t ON s.tsv @@ t.q
                 WHERE s.note_id IN (SELECT id FROM live)
                 GROUP BY s.id
            ) x ORDER BY sc DESC, id LIMIT {POOL}
        ),
        asked AS (
            SELECT coalesce($4::vector, (SELECT avg(s.embedding) FROM words w JOIN note_sections s ON s.id = w.id WHERE w.rn <= {SEEDS})) AS v
        ),
        meaning AS (
            SELECT s.id, row_number() OVER (ORDER BY s.embedding <=> (SELECT v FROM asked)) AS rn
              FROM note_sections s
             WHERE (SELECT v FROM asked) IS NOT NULL AND s.embedding IS NOT NULL AND s.note_id IN (SELECT id FROM live)
             ORDER BY s.embedding <=> (SELECT v FROM asked) LIMIT {POOL}
        ),
        titles AS (
            SELECT s.id, row_number() OVER (ORDER BY (lower(n.title) = lower($2)) DESC, word_similarity($2, n.title) DESC, n.updated_at DESC) AS rn
              FROM notes n JOIN note_sections s ON s.note_id = n.id AND s.ord = 0
             WHERE n.id IN (SELECT id FROM live)
               AND (n.title % $2 OR word_similarity($2, n.title) > 0.6 OR strpos(lower(n.title), lower($2)) > 0)
             ORDER BY rn LIMIT {POOL}
        ),
        scored AS (
            -- `own`: what the section's words and meaning are worth, its note's title aside
            SELECT id, sum(s) AS score, coalesce(sum(s) FILTER (WHERE w OR m), 0) AS own, bool_or(w) AS by_words, bool_or(m) AS by_meaning FROM (
                SELECT id, 1.0 / (60 + rn) AS s, true AS w, false AS m FROM words
                UNION ALL SELECT id, 1.0 / (60 + rn), false, true FROM meaning
                UNION ALL SELECT id, 1.5 / (60 + rn), false, false FROM titles
            ) x GROUP BY id
        )"#
    )
}

/// The notes a question finds, best first, each with its best section. `quick` never waits for the
/// question's vector (for a page that searches as one types).
pub async fn search(pool: &DbPool, user: &str, q: &str, within: &Within, limit: i64, offset: i64, quick: bool) -> Result<Vec<Hit>, sqlx::Error> {
    let q = q.trim();
    let v = vector(pool, q, quick).await;
    let sql = format!(
        "WITH {},
         best AS (
            -- a note is as good as its best section and its title, a little better when more of it matches
            SELECT DISTINCT ON (s.note_id) s.note_id, s.id, sc.by_words, sc.by_meaning,
                   sc.own + sum(sc.score - sc.own) OVER note + 0.1 * (sum(sc.own) OVER note - sc.own) AS score
              FROM scored sc JOIN note_sections s ON s.id = sc.id WINDOW note AS (PARTITION BY s.note_id) ORDER BY s.note_id, sc.own DESC, s.ord
         ),
         page AS (SELECT *, count(*) OVER () AS total FROM best ORDER BY score DESC, note_id LIMIT $8 OFFSET $9)
         SELECT n.id, n.title, n.tags, n.folder, n.created_at, n.updated_at, n.updated_by, s.heading_path, s.anchor,
                CASE WHEN (SELECT q FROM any_term) IS NULL THEN left(s.text, 240)
                     ELSE ts_headline('english', s.text, (SELECT q FROM any_term), 'StartSel={HL_START}, StopSel={HL_STOP}, MaxWords=38, MinWords=16') END AS snippet,
                p.by_words, p.by_meaning, p.score::float8 AS score, p.total
           FROM page p JOIN notes n ON n.id = p.note_id JOIN note_sections s ON s.id = p.id ORDER BY p.score DESC, n.id",
        ranked()
    );
    sqlx::query_as(&sql)
        .bind(user)
        .bind(q)
        .bind(words(q))
        .bind(v)
        .bind(&within.folder)
        .bind(&within.tag)
        .bind(&within.only)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await
}

/// The sections that best answer a question, at most `per_note` of one note.
pub async fn passages(pool: &DbPool, user: &str, q: &str, within: &Within, limit: i64, per_note: i64) -> Result<Vec<Passage>, sqlx::Error> {
    let q = q.trim();
    let v = vector(pool, q, false).await;
    let sql = format!(
        "WITH {}
         SELECT id, title, heading_path, anchor, text FROM (
            SELECT n.id, n.title, s.heading_path, s.anchor, s.text, sc.score, row_number() OVER (PARTITION BY n.id ORDER BY sc.score DESC, s.ord) AS k
              FROM scored sc JOIN note_sections s ON s.id = sc.id JOIN notes n ON n.id = s.note_id
         ) x WHERE k <= $9 ORDER BY score DESC LIMIT $8",
        ranked()
    );
    sqlx::query_as(&sql)
        .bind(user)
        .bind(q)
        .bind(words(q))
        .bind(v)
        .bind(&within.folder)
        .bind(&within.tag)
        .bind(&within.only)
        .bind(limit)
        .bind(per_note)
        .fetch_all(pool)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_in_words() {
        assert_eq!(words("What's the Wi-Fi wi password?"), ["what", "s", "the", "wi", "fi", "password"]);
        assert!(words("?!").is_empty());
    }

    #[test]
    fn a_notes_own_tags_are_never_the_pages() {
        let raw = format!("<img src=x onerror=1> {HL_START}pasta{HL_STOP} & co");
        assert_eq!(headline(&raw), "&lt;img src=x onerror=1&gt; <b>pasta</b> &amp; co");
        assert_eq!(plain(&raw), "<img src=x onerror=1> pasta & co");
    }
}
