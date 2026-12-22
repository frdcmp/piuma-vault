//! Actions: proposed by the agent (or a rule, or Piuma), decided by the policy, done by a
//! connector, and every one of them kept as the log. A proposal under `ask` waits as pending (a
//! card in the Inbox) until the user approves, edits or drops it, or it expires; under `auto` it
//! runs at once, unless a safeguard holds it back to ask. The user doing an action themselves is
//! `direct`.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value as Json};
use sqlx::FromRow;
use uuid::Uuid;

use crate::apps::pigeon::connectors::{self, Kind};
use crate::apps::pigeon::{access, conversations, pace, policy};
use crate::apps::pigeon::policy::Policy;
use crate::apps::pigeon::state::State;

/// Auto replies a conversation may get in an hour; past it, they wait for the user.
const AUTO_REPLIES_PER_HOUR: i64 = 3;
const REPLY_EXPIRES_DAYS: i64 = 3;
const OTHER_EXPIRES_DAYS: i64 = 7;

#[derive(Debug, Clone, Copy)]
pub enum Source {
    Agent,
    /// the user, in the Inbox
    User,
    /// the user's rules (rules)
    Rule,
    /// Piuma, the vault agent, on the user's word: its messages to people are drafts
    Piuma,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Source::Agent => "agent",
            Source::User => "user",
            Source::Rule => "rule",
            Source::Piuma => "piuma",
        }
    }
}

pub struct Proposal {
    pub user_id: String,
    pub conversation_id: Option<Uuid>,
    pub connector: String,
    pub action: String,
    pub args: Json,
    pub reason: Option<String>,
    pub source: Source,
    pub triage_id: Option<i64>,
    /// Why this may not run on its own even under auto (sensitive, the mood changed, asked for
    /// as a draft): it waits for the user.
    pub hold: Option<String>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ActionRow {
    pub id: Uuid,
    pub user_id: String,
    pub conversation_id: Option<Uuid>,
    pub connector: String,
    pub action: String,
    pub kind: String,
    pub args: Json,
    pub status: String,
    pub source: String,
    pub policy: String,
    pub reason: Option<String>,
    pub decided_by: Option<String>,
    pub decided_at: Option<DateTime<Utc>>,
    pub result: Option<Json>,
    pub error: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

const ACTION_COLS: &str = "id, user_id, conversation_id, connector, action, kind, args, status, source, policy, reason, decided_by, decided_at, \
     result, error, expires_at, created_at";

pub async fn get(st: &State, id: Uuid) -> anyhow::Result<Option<ActionRow>> {
    Ok(sqlx::query_as(&format!("SELECT {ACTION_COLS} FROM db_pigeon_actions WHERE id = $1")).bind(id).fetch_optional(&st.pool).await?)
}

pub async fn list(st: &State, user: &str, status: Option<&str>, conversation: Option<Uuid>, limit: i64) -> anyhow::Result<Vec<ActionRow>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {ACTION_COLS} FROM db_pigeon_actions
          WHERE user_id = $4 AND ($1::text IS NULL OR status = $1) AND ($2::uuid IS NULL OR conversation_id = $2)
          ORDER BY created_at DESC LIMIT $3"
    ))
    .bind(status)
    .bind(conversation)
    .bind(limit.clamp(1, 200))
    .bind(user)
    .fetch_all(&st.pool)
    .await?)
}

/// What became of a proposal.
#[derive(Debug, Serialize)]
pub struct Outcome {
    pub id: Option<Uuid>,
    pub status: String,
    pub detail: Option<String>,
}

/// A place asked for in an action's arguments (`place`, whatever it holds) is where the user's
/// phone is, never a point the caller gives: Pigeon's agent attaches it itself (`agent`).
async fn own_place(st: &State, user: &str, args: &mut Json) -> anyhow::Result<()> {
    if args.get("place").is_none_or(|p| p.is_null() || p == &json!(false)) {
        if let Some(o) = args.as_object_mut() {
            o.remove("place");
        }
        return Ok(());
    }
    let spot = super::facts::spot_now(&st.pool, user).await?;
    let spot = spot.ok_or_else(|| anyhow::anyhow!("Pigeon doesn't know where your phone is: switch your place on in the app (Settings > Access)"))?;
    args["place"] = spot.json();
    Ok(())
}

/// Put one proposal through its policy: dropped (off), queued (ask), or done (auto).
pub async fn propose(st: &State, mut p: Proposal) -> anyhow::Result<Outcome> {
    // what a reply used of the user's (`tell`), and that it may go on its own, is Pigeon's own
    // agent's to say: nobody else's arguments carry it
    if !matches!(p.source, Source::Agent) {
        if let Some(o) = p.args.as_object_mut() {
            for k in ["used", "used_auto", "as_written", "edited"] {
                o.remove(k);
            }
        }
        own_place(st, &p.user_id, &mut p.args).await?;
    }
    let Some(connector) = connectors::find(st, &p.connector).filter(|c| c.available(st).is_ok()) else {
        anyhow::bail!("no connector '{}' here", p.connector);
    };
    let Some(def) = connector.actions().into_iter().find(|a| a.name == p.action) else {
        anyhow::bail!("{} has no action '{}'", p.connector, p.action);
    };
    let conv = match p.conversation_id {
        Some(id) => conversations::get(&st.pool, id).await?,
        None => None,
    };
    if def.on_conversation && conv.is_none() {
        anyhow::bail!("{}.{} needs a conversation", p.connector, p.action);
    }
    let pol = policy::resolve(&st.pool, &p.user_id, def.kind, conv.as_ref().and_then(|c| c.contact_id), p.conversation_id).await?;
    // an away reply (`away`): Pigeon's own words while the user is away, theirs to send by setting
    // away; it goes on its own (their Off still stops it, and the reply guard holds)
    let away_reply = def.kind == Kind::Reply && p.args.get("away").and_then(Json::as_bool) == Some(true);
    // a reply with what the user lets Pigeon tell them on its own (`tell`: asked, held as auto,
    // read back): the permission is their yes, the same way
    let told = def.kind == Kind::Reply && p.args.get("used_auto").and_then(Json::as_bool) == Some(true);
    let pol = if (away_reply || told) && pol != Policy::Off && !pol.alone() { Policy::Smart } else { pol };
    // off drops what Pigeon proposes on its own; a draft the user asked for still comes to them
    if pol == Policy::Off && p.hold.as_deref() != Some(super::agent::ASKED_AS_DRAFT) {
        return Ok(Outcome { id: None, status: "off".into(), detail: Some(format!("{} actions are off here", def.kind.as_str())) });
    }

    // the same thing again (an event on the day of one, a task or event with the title of one,
    // the user took or dropped in this conversation this week): not proposed twice
    if let (Source::Agent, Some(c)) = (&p.source, &conv) {
        let decided = decided_lately(st, c.id, 7, 50).await?;
        if let Some(twin) = decided.iter().find(|a| a.action == p.action && same_thing(&p.action, &p.args, &a.args)) {
            log::info!("pigeon: {} proposed again in {}: the user already {} it ({}); not again", p.action, c.id, twin.status, twin.id);
            return Ok(Outcome { id: None, status: "repeat".into(), detail: Some(format!("already {}: {}", twin.status, twin.args["title"].as_str().unwrap_or("it"))) });
        }
    }

    let mut hold = p.hold.clone();
    if pol.alone() && hold.is_none() {
        // an away reply goes with Auto off (setting away is the user's yes): not with something
        // of theirs in it
        if (!away_reply || told) && !policy::auto_enabled(&st.pool, &p.user_id).await? {
            hold = Some("auto is switched off".into());
        } else if told && access::paused(&st.pool, &p.user_id).await?.is_some() {
            hold = Some("telling is paused".into());
        } else if def.kind == Kind::Reply {
            if let Some(c) = &conv {
                hold = reply_guard(st, c).await?;
            }
        }
    }

    let expires_at = match (def.kind, &conv) {
        (Kind::Reply, Some(c)) => {
            let days = Utc::now() + chrono::Duration::days(REPLY_EXPIRES_DAYS);
            Some(c.window_until.map(|w| w.min(days)).unwrap_or(days))
        }
        _ => Some(Utc::now() + chrono::Duration::days(OTHER_EXPIRES_DAYS)),
    };
    let label = if pol.alone() && hold.is_none() { "auto" } else { "ask" };
    let reason = match (&p.reason, &hold, pol.alone()) {
        (r, Some(h), true) => Some(format!("{} (held for approval: {h})", r.clone().unwrap_or_default()).trim().to_string()),
        (r, _, _) => r.clone(),
    };
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO db_pigeon_actions (user_id, conversation_id, connector, action, kind, args, status, source, policy, reason, triage_id, expires_at)
         VALUES ($11, $1, $2, $3, $4, $5, 'pending', $6, $7, $8, $9, $10) RETURNING id",
    )
    .bind(p.conversation_id)
    .bind(&p.connector)
    .bind(&p.action)
    .bind(def.kind.as_str())
    .bind(&p.args)
    .bind(p.source.as_str())
    .bind(label)
    .bind(&reason)
    .bind(p.triage_id)
    .bind(expires_at)
    .bind(&p.user_id)
    .fetch_one(&st.pool)
    .await?;
    if let Some(c) = p.conversation_id {
        crate::apps::pigeon::events::conversation(&st.pool, c).await;
    }

    if label == "auto" {
        // the chat showed it typing: the send (or not) ends that, whoever asked for the reply
        let mut typed = None;
        if let (Kind::Reply, Some(c), true) = (def.kind, &conv, connector.shows_typing()) {
            typed = Some(c.id);
            // what came in after the messages this reply answers is new to it
            let since: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT MAX(i.created_at) FROM db_pigeon_triage t JOIN db_pigeon_items i ON i.id = ANY(t.item_ids) WHERE t.id = $1",
            )
            .bind(p.triage_id)
            .fetch_one(&st.pool)
            .await?;
            let text = p.args["text"].as_str().unwrap_or_default();
            // one written on the user's answer (no triage) is their decision: it goes whatever they write meanwhile
            let theirs = p.triage_id.is_some();
            if let Some(why) = pace::before_send(st, connector.as_ref(), c.id, text, since.unwrap_or_else(Utc::now), theirs).await? {
                let outcome = if why == pace::PAUSED { "paused" } else { "stopped" };
                crate::apps::pigeon::events::working(&st.pool, c.id, "done", None, Some(outcome)).await;
                if why == pace::PAUSED {
                    // the reply, written, waits for the user as a card instead of going out
                    sqlx::query("UPDATE db_pigeon_actions SET policy = 'ask', reason = $2, updated_at = NOW() WHERE id = $1")
                        .bind(id)
                        .bind(format!("{why} while it was typing: yours to send"))
                        .execute(&st.pool)
                        .await?;
                    crate::apps::pigeon::events::conversation(&st.pool, c.id).await;
                    log::info!("pigeon action {id}: auto reply kept for the user, {why}");
                    return Ok(Outcome { id: Some(id), status: "pending".into(), detail: Some(why.into()) });
                }
                sqlx::query("UPDATE db_pigeon_actions SET status = 'dropped', error = $2, decided_by = 'pigeon (auto)', decided_at = NOW(), updated_at = NOW() WHERE id = $1")
                    .bind(id)
                    .bind(format!("not sent: {why}"))
                    .execute(&st.pool)
                    .await?;
                log::info!("pigeon action {id}: auto reply not sent, {why}");
                return Ok(Outcome { id: Some(id), status: "cancelled".into(), detail: Some(why.into()) });
            }
        }
        // telling was paused while it typed: the reply waits for the user
        if told && access::paused(&st.pool, &p.user_id).await?.is_some() {
            sqlx::query("UPDATE db_pigeon_actions SET policy = 'ask', reason = 'telling was paused while it was typing: yours to send', updated_at = NOW() WHERE id = $1")
                .bind(id)
                .execute(&st.pool)
                .await?;
            if let Some(c) = typed {
                crate::apps::pigeon::events::working(&st.pool, c, "done", None, Some("paused")).await;
                crate::apps::pigeon::events::conversation(&st.pool, c).await;
            }
            return Ok(Outcome { id: Some(id), status: "pending".into(), detail: Some("telling is paused".into()) });
        }
        let row = match execute(st, id, "pigeon (auto)").await {
            Ok(row) => row,
            // the user approved it while Pigeon was typing it: it went, theirs
            Err(e) => match get(st, id).await? {
                Some(row) if row.status != "pending" => row,
                _ => {
                    if let Some(c) = typed {
                        crate::apps::pigeon::events::working(&st.pool, c, "done", None, Some("stopped")).await;
                    }
                    return Err(e);
                }
            },
        };
        if let Some(c) = typed {
            // a send that failed shows as its card, not as a reading problem
            let outcome = if row.status == "done" { "replied" } else { "stopped" };
            crate::apps::pigeon::events::working(&st.pool, c, "done", None, Some(outcome)).await;
        }
        return Ok(Outcome { id: Some(id), status: row.status, detail: row.error });
    }
    Ok(Outcome { id: Some(id), status: "pending".into(), detail: hold })
}

/// After the user writes in a conversation themselves, how long Pigeon stays out of it (minutes:
/// theirs, `timing`).
async fn stay_out(st: &State, conversation: Uuid) -> anyhow::Result<f64> {
    Ok(super::timing::of_conversation(&st.pool, conversation, st.cfg.triage_debounce).await?.stay_out_minutes)
}

/// The user wrote in this conversation themselves lately (`stay_out`, since they last resumed
/// auto there): Pigeon doesn't answer there, and nothing about it reaches their phone (they're in it).
pub async fn user_writing(st: &State, conversation: Uuid) -> anyhow::Result<bool> {
    let minutes = stay_out(st, conversation).await?;
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM db_pigeon_items WHERE conversation_id = $1 AND author = 'me' AND at > NOW() - make_interval(secs => $2)
             AND at > COALESCE((SELECT at FROM db_pigeon_auto_resumed WHERE conversation_id = $1), '-infinity'))",
    )
    .bind(conversation)
    .bind(minutes * 60.0)
    .fetch_one(&st.pool)
    .await?)
}

/// When Pigeon may answer again in a conversation the user is writing in: `stay_out` after their
/// last message there. None when they aren't.
pub async fn quiet_until(st: &State, conversation: Uuid) -> anyhow::Result<Option<DateTime<Utc>>> {
    let minutes = stay_out(st, conversation).await?;
    Ok(sqlx::query_scalar(
        "SELECT MAX(at) + make_interval(secs => $2) FROM db_pigeon_items WHERE conversation_id = $1 AND author = 'me'
           AND at > COALESCE((SELECT at FROM db_pigeon_auto_resumed WHERE conversation_id = $1), '-infinity')
         HAVING MAX(at) + make_interval(secs => $2) > NOW()",
    )
    .bind(conversation)
    .bind(minutes * 60.0)
    .fetch_optional(&st.pool)
    .await?
    .flatten())
}

/// New messages came in: what Pigeon proposed before them, still waiting (replies, tasks,
/// events), is stale; the round that reads them proposes again what's still needed. What it
/// proposed on the user's answer (an event they said yes to) isn't: it was their decision.
pub async fn supersede_proposals(st: &State, conversation: Uuid) -> anyhow::Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "UPDATE db_pigeon_actions SET status = 'expired', error = 'replaced: new messages came in', updated_at = NOW()
          WHERE conversation_id = $1 AND status = 'pending' AND source = 'agent'
            AND NOT (triage_id IS NULL AND kind <> 'reply') RETURNING id",
    )
    .bind(conversation)
    .fetch_all(&st.pool)
    .await?)
}

/// The user lets auto replies answer again now in these conversations: the wait after they wrote
/// there themselves and the hourly count start over.
pub async fn resume_auto(st: &State, conversations: &[Uuid]) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO db_pigeon_auto_resumed (conversation_id, at) SELECT unnest($1::uuid[]), NOW()
         ON CONFLICT (conversation_id) DO UPDATE SET at = NOW()",
    )
    .bind(conversations)
    .execute(&st.pool)
    .await?;
    // what came in while he was writing there, unanswered: answered now
    sqlx::query(
        "UPDATE db_pigeon_conversations SET triage_due_at = NOW()
          WHERE id = ANY($1) AND last_in_at IS NOT NULL AND (triaged_at IS NULL OR last_in_at > triaged_at)",
    )
    .bind(conversations)
    .execute(&st.pool)
    .await?;
    Ok(())
}

/// Why an auto reply on this conversation must wait for the user, if it must.
async fn reply_guard(st: &State, c: &conversations::Conversation) -> anyhow::Result<Option<String>> {
    let now = Utc::now();
    if c.window_until.is_some_and(|w| w < now) {
        return Ok(Some("the channel's reply window has closed".into()));
    }
    let stay = chrono::Duration::milliseconds((stay_out(st, c.id).await? * 60_000.0) as i64);
    if c.last_out_at.is_some_and(|t| now - t < stay) && user_writing(st, c.id).await? {
        return Ok(Some("you're writing in this conversation yourself".into()));
    }
    let sent: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM db_pigeon_actions WHERE conversation_id = $1 AND kind = 'reply' AND policy = 'auto' AND status = 'done'
           AND decided_at > NOW() - INTERVAL '1 hour'
           AND decided_at > COALESCE((SELECT at FROM db_pigeon_auto_resumed WHERE conversation_id = $1), '-infinity')",
    )
    .bind(c.id)
    .fetch_one(&st.pool)
    .await?;
    if sent >= AUTO_REPLIES_PER_HOUR {
        return Ok(Some(format!("{sent} auto replies here in the last hour")));
    }
    Ok(None)
}

/// Run a pending action through its connector; it ends done or failed. An advisory lock on its id
/// is held while it runs: a second run of it (an auto reply the user approved while it was
/// typing) waits, then finds it done and runs nothing. Not its row: what the connector sends comes
/// back in (the sent message, its echo), and that ingest expires the conversation's pending
/// replies, this one too; with the row locked here, the ingest would wait on this run while this
/// run waits on the ingest, every later message of the chat behind them, until the pool ran dry.
pub async fn execute(st: &State, id: Uuid, by: &str) -> anyhow::Result<ActionRow> {
    // a pin goes from where the phone is now: asked before the lock (it can take seconds)
    let now = match get(st, id).await? {
        Some(r) if r.status == "pending" && r.args.get("place").is_some_and(Json::is_object) => super::facts::spot_now(&st.pool, &r.user_id).await?,
        _ => None,
    };
    let mut tx = st.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))").bind(id).execute(&mut *tx).await?;
    let status: Option<String> = sqlx::query_scalar("SELECT status FROM db_pigeon_actions WHERE id = $1").bind(id).fetch_optional(&mut *tx).await?;
    match status.as_deref() {
        None => anyhow::bail!("no action {id}"),
        Some("pending") => {}
        Some(s) => anyhow::bail!("action {id} is {s}, not pending"),
    }
    let mut row = get(st, id).await?.ok_or_else(|| anyhow::anyhow!("no action {id}"))?;
    // a place the phone told since the draft replaces the draft's
    if row.args.get("place").is_some_and(Json::is_object) {
        let drafted = row.args["place"]["at"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.with_timezone(&Utc));
        if let Some(spot) = now.filter(|s| drafted.is_none_or(|d| s.at > d)) {
            row.args["place"] = spot.json();
            sqlx::query("UPDATE db_pigeon_actions SET args = $2 WHERE id = $1").bind(id).bind(&row.args).execute(&mut *tx).await?;
        }
    }
    let result = match connectors::find(st, &row.connector) {
        Some(c) if c.available(st).is_ok() => c.run(st, &row.user_id, &row.action, &row.args, row.conversation_id).await,
        _ => Err(anyhow::anyhow!("connector {} is not available", row.connector)),
    };
    let (status, result, error) = match result {
        Ok(v) => ("done", Some(v), None),
        Err(e) => {
            log::warn!("pigeon action {id} ({}.{}) failed: {e:#}", row.connector, row.action);
            ("failed", None, Some(format!("{e:#}")))
        }
    };
    sqlx::query(
        "UPDATE db_pigeon_actions SET status = $2, result = $3, error = $4, decided_by = COALESCE(decided_by, $5), decided_at = COALESCE(decided_at, NOW()),
                updated_at = NOW() WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(&result)
    .bind(&error)
    .bind(by)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    // an away reply leaves the chat needing the user: Pigeon only told them they're away
    if status == "done" && row.kind == "reply" && row.args.get("away").and_then(Json::as_bool) != Some(true) {
        if let Some(c) = row.conversation_id {
            sqlx::query("UPDATE db_pigeon_conversations SET attention = NULL, needs_note = NULL, handled_at = NOW() WHERE id = $1").bind(c).execute(&st.pool).await?;
        }
    }
    if let Some(c) = row.conversation_id {
        crate::apps::pigeon::events::conversation(&st.pool, c).await;
    }
    let row = get(st, id).await?.expect("the row just updated");
    // a reply that told something of the user's went out: `tell` takes note
    if status == "done" && row.kind == "reply" && row.args.get("used").is_some() {
        super::tell::sent(st, &row).await;
    }
    Ok(row)
}

/// The user's yes, optionally with new arguments (an edited reply): replaces the ones given.
pub async fn approve(st: &State, id: Uuid, edits: Option<&Json>, by: &str) -> anyhow::Result<ActionRow> {
    let row = get(st, id).await?.ok_or_else(|| anyhow::anyhow!("no action {id}"))?;
    if row.status != "pending" {
        anyhow::bail!("action {id} is {}, not pending", row.status);
    }
    if row.expires_at.is_some_and(|e| e < Utc::now()) {
        expire_due(st).await?;
        anyhow::bail!("action {id} has expired");
    }
    let mut args = row.args.clone();
    // sent as Pigeon wrote it, by the user: counts toward letting it go on its own (`tell::sent`)
    let as_written = by.starts_with("user") && super::tell::as_written(&row, edits);
    if let (Some(Json::Object(edits)), Some(obj)) = (edits, args.as_object_mut()) {
        for (k, v) in edits {
            // what the reply used is the record's, not an edit's; its place is the phone's
            if !["used", "used_auto", "as_written", "edited", "place"].contains(&k.as_str()) {
                obj.insert(k.clone(), v.clone());
            }
        }
    }
    if let (true, Some(obj)) = (as_written, args.as_object_mut()) {
        obj.insert("as_written".into(), json!(true));
    }
    sqlx::query("UPDATE db_pigeon_actions SET args = $2, decided_by = $3, decided_at = NOW(), updated_at = NOW() WHERE id = $1")
        .bind(id)
        .bind(&args)
        .bind(by)
        .execute(&st.pool)
        .await?;
    execute(st, id, by).await
}

/// A waiting draft's new words: it stays a draft.
pub async fn redraft(st: &State, id: Uuid, text: &str) -> anyhow::Result<ActionRow> {
    let n = sqlx::query(
        "UPDATE db_pigeon_actions SET args = jsonb_set(args, '{text}', to_jsonb($2::text)) || CASE WHEN args ? 'used' THEN '{\"edited\": true}'::jsonb ELSE '{}'::jsonb END,
                updated_at = NOW()
          WHERE id = $1 AND status = 'pending' AND kind = 'reply'",
    )
    .bind(id)
    .bind(text)
    .execute(&st.pool)
    .await?
    .rows_affected();
    if n == 0 {
        anyhow::bail!("action {id} isn't a waiting draft");
    }
    let row = get(st, id).await?.expect("the row just updated");
    match row.conversation_id {
        Some(c) => crate::apps::pigeon::events::conversation(&st.pool, c).await,
        None => crate::apps::pigeon::events::publish(&st.pool, &row.user_id, "news", None).await,
    }
    Ok(row)
}

/// Whether a proposal is the one decided already: the same edit of the event the user already
/// decided about (the same new start and the same new place: the same call again, not a new
/// decision), the same title (words only, any case), or an event for the same day.
fn same_thing(action: &str, args: &Json, decided: &Json) -> bool {
    let day = |v: &Json| v["start"].as_str().map(|s| s.chars().take(10).collect::<String>()).filter(|d| d.len() == 10);
    let field = |v: &Json, k: &str| v[k].as_str().map(str::to_string);
    // an edit the user already took or dropped: the same thing only when it's the very same call
    // again — the same event, the same new start and the same new place (both sides without one
    // counting as equal). A time they haven't decided on yet (19:00 → 20:00 → 20:30 in one chat) or
    // another place is a decision of its own, put to them again. Before the words below: an edit
    // carries the event's own title, so the words alone would call every later edit of that event a
    // repeat and drop it without a card.
    if action == "edit_event" && args["event_id"].as_str().is_some() && args["event_id"] == decided["event_id"] {
        return field(args, "start") == field(decided, "start") && field(args, "location") == field(decided, "location");
    }
    let words = |v: &Json| -> Vec<String> {
        v["title"].as_str().unwrap_or_default().to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
    };
    let (a, b) = (words(args), words(decided));
    if !a.is_empty() && a == b {
        return true;
    }
    action.ends_with("add_event") && day(args).is_some() && day(args) == day(decided)
}

/// What the user decided on Pigeon's proposals in a conversation lately (`days`): the ones they
/// took (done) and the ones they dropped, newest first. The agent reads them so it doesn't
/// propose the same again.
pub async fn decided_lately(st: &State, conversation: Uuid, days: i32, limit: i64) -> anyhow::Result<Vec<ActionRow>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {ACTION_COLS} FROM db_pigeon_actions
          WHERE conversation_id = $1 AND source = 'agent' AND status IN ('done', 'dropped')
            AND decided_by NOT LIKE 'pigeon%' AND decided_at > NOW() - make_interval(days => $2)
          ORDER BY decided_at DESC LIMIT $3"
    ))
    .bind(conversation)
    .bind(days)
    .bind(limit)
    .fetch_all(&st.pool)
    .await?)
}

pub async fn drop(st: &State, id: Uuid, by: &str, why: Option<&str>) -> anyhow::Result<ActionRow> {
    let n = sqlx::query(
        "UPDATE db_pigeon_actions SET status = 'dropped', decided_by = $2, decided_at = NOW(), error = $3, updated_at = NOW()
          WHERE id = $1 AND status = 'pending'",
    )
    .bind(id)
    .bind(by)
    .bind(why)
    .execute(&st.pool)
    .await?
    .rows_affected();
    if n == 0 {
        anyhow::bail!("action {id} is not pending");
    }
    Ok(get(st, id).await?.expect("the row just updated"))
}

/// The user asked Piuma for it (a message to someone): theirs, waiting for their tap on the draft
/// (`ask`), never sent from the chat itself.
pub async fn queue(st: &State, user: &str, connector: &str, action: &str, args: Json, conversation: Option<Uuid>, reason: &str) -> anyhow::Result<Uuid> {
    let def = connectors::find(st, connector)
        .filter(|c| c.available(st).is_ok())
        .and_then(|c| c.actions().into_iter().find(|a| a.name == action))
        .ok_or_else(|| anyhow::anyhow!("no action {connector}.{action} here"))?;
    let days = if def.kind == Kind::Reply { REPLY_EXPIRES_DAYS } else { OTHER_EXPIRES_DAYS };
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO db_pigeon_actions (user_id, conversation_id, connector, action, kind, args, status, source, policy, reason, expires_at)
         VALUES ($8, $1, $2, $3, $4, $5, 'pending', 'piuma', 'ask', $6, NOW() + make_interval(days => $7)) RETURNING id",
    )
    .bind(conversation)
    .bind(connector)
    .bind(action)
    .bind(def.kind.as_str())
    .bind(&args)
    .bind(reason)
    .bind(days as i32)
    .bind(user)
    .fetch_one(&st.pool)
    .await?;
    if let Some(c) = conversation {
        crate::apps::pigeon::events::conversation(&st.pool, c).await;
    }
    Ok(id)
}

/// The user does an action themselves: no policy, logged as theirs.
pub async fn direct(st: &State, user: &str, connector: &str, action: &str, args: Json, conversation: Option<Uuid>, by: &str) -> anyhow::Result<ActionRow> {
    run_now(st, user, connector, action, args, conversation, Source::User, "direct", by, None).await
}

/// Log an action as decided and run it at once: the user's own (`direct`), or a rule's step
/// (policy `auto`, or `ask` once they approved the run).
#[allow(clippy::too_many_arguments)]
pub async fn run_now(
    st: &State,
    user: &str,
    connector: &str,
    action: &str,
    mut args: Json,
    conversation: Option<Uuid>,
    source: Source,
    policy: &str,
    by: &str,
    reason: Option<&str>,
) -> anyhow::Result<ActionRow> {
    let def = connectors::find(st, connector)
        .and_then(|c| c.actions().into_iter().find(|a| a.name == action))
        .ok_or_else(|| anyhow::anyhow!("no action {connector}.{action}"))?;
    own_place(st, user, &mut args).await?;
    if def.on_conversation && conversation.is_none() {
        anyhow::bail!("{connector}.{action} needs conversation_id");
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO db_pigeon_actions (user_id, conversation_id, connector, action, kind, args, status, source, policy, reason, decided_by, decided_at)
         VALUES ($10, $1, $2, $3, $4, $5, 'pending', $6, $7, $8, $9, NOW()) RETURNING id",
    )
    .bind(conversation)
    .bind(connector)
    .bind(action)
    .bind(def.kind.as_str())
    .bind(&args)
    .bind(source.as_str())
    .bind(policy)
    .bind(reason)
    .bind(by)
    .bind(user)
    .fetch_one(&st.pool)
    .await?;
    execute(st, id, by).await
}

/// Pending actions past their time become expired.
pub async fn expire_due(st: &State) -> anyhow::Result<u64> {
    Ok(sqlx::query(
        "UPDATE db_pigeon_actions SET status = 'expired', error = COALESCE(error, 'nobody decided in time'), updated_at = NOW()
          WHERE status = 'pending' AND expires_at < NOW()",
    )
    .execute(&st.pool)
    .await?
    .rows_affected())
}

/// A row as Piuma and the Inbox see it.
pub fn view(row: &ActionRow) -> Json {
    json!({
        "id": row.id,
        "conversation_id": row.conversation_id,
        "action": connectors::tool_name(&row.connector, &row.action),
        "kind": row.kind,
        "args": row.args,
        "status": row.status,
        "source": row.source,
        "policy": row.policy,
        "reason": row.reason,
        "decided_by": row.decided_by,
        "decided_at": row.decided_at,
        "result": row.result,
        "error": row.error,
        "expires_at": row.expires_at,
        "created_at": row.created_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_thing_again() {
        let ev = |t: &str, d: &str| json!({ "title": t, "start": d });
        assert!(same_thing("add_event", &ev("Cena con Luca a casa", "2026-11-05"), &ev("Cena da noi con Luca", "2026-11-05T20:00:00+07:00")), "same day");
        assert!(!same_thing("add_event", &ev("Caffè", "2026-11-06"), &ev("Cena da noi con Luca", "2026-11-05")));
        // two events on the same day are two events: the vault's own name for adding one is not
        // deduped by the day (only an edit of the event the user decided on is)
        assert!(!same_thing("create_event", &ev("Dentist", "2026-11-05"), &ev("Dinner with Alex", "2026-11-05T20:00:00+07:00")));
        assert!(same_thing("add_task", &json!({ "title": "Reply to Ben yourself today!" }), &json!({ "title": "reply to ben yourself today" })), "same words");
        assert!(!same_thing("add_task", &json!({ "title": "Reply to Ben" }), &json!({ "title": "Call Ben" })));
        assert!(!same_thing("add_task", &json!({}), &json!({})), "no title is no match");
    }

    #[test]
    fn an_edit_of_the_event_decided_on() {
        let id = "6b1f0a4c-3f2e-4a1b-9c8d-7e6f5a4b3c2d";
        let other = "0f8e7d6c-5b4a-4938-8271-605f4e3d2c1b";
        let decided = json!({ "event_id": id, "title": "Dinner with Alex", "start": "2026-11-05T20:00:00+07:00", "location": "Riverside" });
        // the same move proposed again is the same thing, with the event's title or without it
        assert!(same_thing("edit_event", &json!({ "event_id": id, "start": "2026-11-05T20:00:00+07:00", "location": "Riverside" }), &decided));
        assert!(same_thing(
            "edit_event",
            &json!({ "event_id": id, "title": "Dinner with Alex", "start": "2026-11-05T20:00:00+07:00", "location": "Riverside" }),
            &decided
        ));
        // another time, on that day or another: a decision of its own, put to them again, even with
        // the event's own title in it (which every edit carries: the words alone would drop it)
        assert!(!same_thing("edit_event", &json!({ "event_id": id, "start": "2026-11-05T21:00:00+07:00", "location": "Riverside" }), &decided));
        assert!(!same_thing(
            "edit_event",
            &json!({ "event_id": id, "title": "Dinner with Alex", "start": "2026-11-06T20:00:00+07:00", "location": "Riverside" }),
            &decided
        ));
        // and so is another place, or a place where what they decided on had none
        assert!(!same_thing("edit_event", &json!({ "event_id": id, "start": "2026-11-05T20:00:00+07:00", "location": "Harbour" }), &decided));
        assert!(!same_thing("edit_event", &json!({ "event_id": id, "start": "2026-11-05T20:00:00+07:00" }), &decided));
        // an edit with neither a new time nor a new place, against one the same way: the same thing
        let words_only = json!({ "event_id": id, "title": "Dinner with Alex" });
        assert!(same_thing("edit_event", &json!({ "event_id": id, "description": "table for four" }), &words_only));
        assert!(same_thing("edit_event", &json!({ "event_id": id }), &words_only));
        // but not against one that carried a time or a place of its own
        assert!(!same_thing("edit_event", &json!({ "event_id": id, "description": "table for four" }), &decided));
        // another event of theirs, or no event named at all: not the same thing
        assert!(!same_thing("edit_event", &json!({ "event_id": other, "start": "2026-11-05T20:00:00+07:00" }), &decided));
        assert!(!same_thing("edit_event", &json!({ "start": "2026-11-05T20:00:00+07:00" }), &decided));
    }
}
