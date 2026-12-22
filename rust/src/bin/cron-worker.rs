//! Cron Worker — fires due scheduled agent jobs. Polls `db_cron_jobs.next_run_at`
//! with `FOR UPDATE SKIP LOCKED` (same claim pattern as the notification worker),
//! advances the schedule BEFORE running so a crash can't replay a slot, then
//! executes the job as a headless agent turn (`agents::runner::run_turn`) into a
//! per-job conversation and notifies the owner on completion.

use std::time::Duration;

use backend::apps::agents::runner::{run_turn, RunOptions};
use backend::apps::cron::models::{compute_next_run, CronJobRow};
use backend::apps::lifelog;
use backend::apps::notifications::{notify, Channels, NewNotification};
use backend::db::db::DbPool;
use chrono::Utc;
use serde_json::json;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

// A headless run holds the providers' SSE sender (`actix_web::Error`, which is
// not `Send`) across awaits, so its future isn't `Send` and can't go through
// `tokio::spawn`. Run on a current-thread runtime + `spawn_local` instead:
// cooperative concurrency is plenty since every run is I/O-bound (LLM/network).
fn main() {
    env_logger::init();
    log::info!("⏰ Cron Worker starting...");

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build current-thread runtime");
    let local = tokio::task::LocalSet::new();

    local.block_on(&rt, async {
        let tenants = match backend::tenancy::Tenants::connect().await {
            Ok(t) => t,
            Err(e) => {
                log::error!("❌ The tenants' registry: {e}");
                std::process::exit(1);
            }
        };
        backend::tenancy::workers::supervise(tenants, "cron-worker", |t| run(t.pool.clone())).await;
    });
}

/// One vault's loop: the worker runs one per active tenant (`tenancy::workers`).
async fn run(pool: DbPool) {

        let poll_interval = Duration::from_secs(30);
        let prune_interval = Duration::from_secs(3600);
        let mut last_prune: Option<std::time::Instant> = None;
        // The lifelog's transcripts: a sweep at a time, never two at once.
        let transcribing = std::rc::Rc::new(std::cell::Cell::new(false));
        let transcribe_interval = Duration::from_secs(300);
        let mut last_transcribe: Option<std::time::Instant> = None;
        loop {
            // Hourly: prune note version history down to the retention tiers.
            if last_prune.is_none_or(|t| t.elapsed() >= prune_interval) {
                prune_note_versions(&pool).await;
                let pruned = lifelog::retention::prune(&pool).await;
                if pruned.clips > 0 {
                    log::info!("[lifelog] {} old clip audio(s) deleted", pruned.clips);
                }
                if pruned.photos > 0 {
                    log::info!("[lifelog] {} old photo image(s) deleted", pruned.photos);
                }
                let places_pool = pool.clone();
                tokio::task::spawn_local(async move {
                    let n = lifelog::places::fill_missing(&places_pool).await;
                    if n > 0 {
                        log::info!("[lifelog] {n} photo place(s) resolved");
                    }
                });
                last_prune = Some(std::time::Instant::now());
            }

            // Every 5 minutes, in the hours set for it (apps::lifelog::transcribe).
            if !transcribing.get() && last_transcribe.is_none_or(|t| t.elapsed() >= transcribe_interval) {
                last_transcribe = Some(std::time::Instant::now());
                transcribing.set(true);
                let (pool, busy) = (pool.clone(), transcribing.clone());
                tokio::task::spawn_local(async move {
                    let n = lifelog::transcribe::sweep(&pool).await;
                    if n > 0 {
                        log::info!("[lifelog] {n} clip(s) transcribed");
                    }
                    busy.set(false);
                });
            }

            let claimed = claim_due(&pool).await;
            if !claimed.is_empty() {
                log::info!("Firing {} due cron job(s)", claimed.len());
            }
            for job in claimed {
                let pool = pool.clone();
                // Detached: a run can outlive the poll tick (up to max_runtime).
                tokio::task::spawn_local(async move { run_job(pool, job).await });
            }
            sleep(poll_interval).await;
        }
}

/// Tiered retention for the `note_versions` history (written by the notes
/// versioning trigger; the 1.5s editor autosave makes rows pile up fast).
/// Per note, keep: the 20 newest versions unconditionally, then one per hour
/// for the last 24 hours, then one per day for the last 30 days. Everything
/// else is dropped. Pruning is deliberately asynchronous — writes always
/// capture the pre-image, so the state just before any screwup is never lost
/// to coalescing.
async fn prune_note_versions(pool: &DbPool) {
    match sqlx::query(
        r#"
        WITH ranked AS (
            SELECT id, created_at,
                   ROW_NUMBER() OVER (PARTITION BY note_id
                       ORDER BY created_at DESC, id DESC) AS rn,
                   ROW_NUMBER() OVER (PARTITION BY note_id, date_trunc('hour', created_at)
                       ORDER BY created_at DESC, id DESC) AS rn_hour,
                   ROW_NUMBER() OVER (PARTITION BY note_id, date_trunc('day', created_at)
                       ORDER BY created_at DESC, id DESC) AS rn_day
            FROM note_versions
        )
        DELETE FROM note_versions v
        USING ranked r
        WHERE v.id = r.id
          AND r.rn > 20
          AND NOT (r.created_at > NOW() - INTERVAL '24 hours' AND r.rn_hour = 1)
          AND NOT (r.created_at <= NOW() - INTERVAL '24 hours'
                   AND r.created_at > NOW() - INTERVAL '30 days'
                   AND r.rn_day = 1)
        "#,
    )
    .execute(pool)
    .await
    {
        Ok(res) if res.rows_affected() > 0 => {
            log::info!("🧹 Pruned {} note version(s)", res.rows_affected());
        }
        Ok(_) => {}
        Err(e) => log::error!("note version pruning failed: {e}"),
    }
}

/// Atomically claim due jobs and advance their schedule inside one short
/// transaction (no LLM work here), so the row's `next_run_at` already points at
/// the next slot before we run — a crash mid-run won't re-fire immediately.
async fn claim_due(pool: &DbPool) -> Vec<CronJobRow> {
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(e) => {
            log::error!("cron: begin tx failed: {e}");
            return Vec::new();
        }
    };

    let due: Vec<CronJobRow> = match sqlx::query_as(
        "SELECT * FROM db_cron_jobs \
         WHERE enabled AND next_run_at IS NOT NULL AND next_run_at <= NOW() \
         ORDER BY next_run_at LIMIT 10 FOR UPDATE SKIP LOCKED",
    )
    .fetch_all(&mut *tx)
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            log::error!("cron: claim query failed: {e}");
            return Vec::new();
        }
    };

    let now = Utc::now();
    for job in &due {
        let next = compute_next_run(
            &job.schedule_kind,
            job.rrule.as_deref(),
            job.dtstart,
            job.run_at,
            now,
        );
        // Recurring keeps running while it has a next slot; one-shots (and
        // exhausted rules) disable after firing.
        let still_enabled = job.schedule_kind == "recurring" && next.is_some();
        if let Err(e) = sqlx::query(
            "UPDATE db_cron_jobs SET last_run_at = NOW(), next_run_at = $2, enabled = $3 WHERE id = $1",
        )
        .bind(job.id)
        .bind(next)
        .bind(still_enabled)
        .execute(&mut *tx)
        .await
        {
            log::error!("cron: advance job {} failed: {e}", job.id);
        }
    }

    if let Err(e) = tx.commit().await {
        log::error!("cron: commit failed: {e}");
        return Vec::new();
    }
    due
}

/// Ensure the job has a conversation to post into (created lazily on first run),
/// returning its id.
async fn ensure_conversation(pool: &DbPool, job: &CronJobRow) -> Option<Uuid> {
    if let Some(c) = job.conversation_id {
        return Some(c);
    }
    let title = format!("⏰ {}", job.title);
    let conv_id: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO db_chat_conversations (agent, title) VALUES ($1, $2) RETURNING id",
    )
    .bind(&job.agent)
    .bind(&title)
    .fetch_one(pool)
    .await
    .ok();
    if let Some(c) = conv_id {
        let _ = sqlx::query("UPDATE db_cron_jobs SET conversation_id = $2 WHERE id = $1")
            .bind(job.id)
            .bind(c)
            .execute(pool)
            .await;
    }
    conv_id
}

async fn run_job(pool: DbPool, job: CronJobRow) {
    let Some(conv_id) = ensure_conversation(&pool, &job).await else {
        log::error!("cron: couldn't create conversation for job {}", job.id);
        return;
    };

    let run_id: Option<Uuid> =
        sqlx::query_scalar("INSERT INTO db_cron_runs (job_id, status) VALUES ($1, 'running') RETURNING id")
            .bind(job.id)
            .fetch_one(&pool)
            .await
            .ok();
    let Some(run_id) = run_id else {
        log::error!("cron: couldn't insert run row for job {}", job.id);
        return;
    };

    let opts = RunOptions {
        timezone: job.timezone.clone(),
        allow_destructive: job.allow_destructive,
        source: "cron".to_string(),
        // Each scheduled run is independent — run with a clean context instead of
        // replaying (and paying for) the whole reused per-job conversation.
        fresh_context: true,
    };
    let fut = run_turn(&pool, conv_id, &job.user_id, &job.prompt, opts);

    match timeout(Duration::from_secs(job.max_runtime_secs.max(1) as u64), fut).await {
        Ok(Ok(res)) => {
            let summary: String = res.assistant_text.chars().take(280).collect();
            let tools = serde_json::to_value(&res.tools_used).unwrap_or_else(|_| json!([]));
            let _ = sqlx::query(
                "UPDATE db_cron_runs SET status='success', finished_at=NOW(), summary=$2, \
                    message_id=$3, tools_used=$4, tokens_in=$5, tokens_out=$6 WHERE id=$1",
            )
            .bind(run_id)
            .bind(&summary)
            .bind(res.message_id)
            .bind(&tools)
            .bind(res.tokens_in)
            .bind(res.tokens_out)
            .execute(&pool)
            .await;
            if job.notify {
                // The full report is the notification body — you read it by
                // opening the notification, not by jumping into a chat thread.
                notify_owner(&pool, &job, &res.assistant_text, conv_id, "info").await;
            }
            log::info!("cron job {} succeeded", job.id);
        }
        Ok(Err(e)) => {
            let _ = sqlx::query(
                "UPDATE db_cron_runs SET status='error', finished_at=NOW(), error=$2 WHERE id=$1",
            )
            .bind(run_id)
            .bind(&e)
            .execute(&pool)
            .await;
            if job.notify {
                notify_owner(&pool, &job, &format!("Failed: {e}"), conv_id, "error").await;
            }
            log::error!("cron job {} errored: {e}", job.id);
        }
        Err(_) => {
            let _ = sqlx::query(
                "UPDATE db_cron_runs SET status='timeout', finished_at=NOW(), \
                    error='exceeded max_runtime_secs' WHERE id=$1",
            )
            .bind(run_id)
            .execute(&pool)
            .await;
            if job.notify {
                notify_owner(&pool, &job, "Timed out before finishing", conv_id, "error").await;
            }
            log::error!("cron job {} timed out", job.id);
        }
    }
}

/// Deliver the job's report to the owner via the shared `notify()` helper: a
/// persisted inbox row (header bell) whose BODY is the full report — opening
/// the notification shows it, no chat deep-link. Push fan-out per the job's
/// `notify_channels` (honoring the user's channel prefs inside `notify`; the
/// push body is truncated there). `conversation_id` is kept in metadata for
/// reference only. Bus is None — the worker is a separate process, so the
/// client surfaces it on its next unread-count refetch rather than via SSE.
async fn notify_owner(pool: &DbPool, job: &CronJobRow, body: &str, conv_id: Uuid, level: &str) {
    let n = NewNotification::new(&job.user_id, "cron", &job.title)
        .level(level)
        .body(body)
        .metadata(json!({ "job_id": job.id, "conversation_id": conv_id }));
    notify(pool, None, n, Channels::from_list(&job.notify_channels)).await;
}
