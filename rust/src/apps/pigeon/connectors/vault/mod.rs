//! vault: the vault itself, out only. Tasks, calendar events and notes, written through the vault
//! agent's own tools (`apps::agents::tools::vault_write`), as the user. Every task and event it makes carries
//! the tag `pigeon`; each result carries the url to open it.

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::{json, Value as Json};
use uuid::Uuid;

use crate::apps::agents::tools;
use crate::apps::pigeon::connectors::{arg_str, need_str, ActionDef, Connector, Kind};
use crate::apps::pigeon::owner;
use crate::apps::pigeon::state::State;

pub struct Vault;

pub const ID: &str = "vault";

#[async_trait]
impl Connector for Vault {
    fn id(&self) -> &'static str {
        ID
    }

    fn title(&self) -> &'static str {
        "Piuma Vault"
    }

    fn available(&self, _st: &State) -> Result<(), String> {
        Ok(())
    }

    fn actions(&self) -> Vec<ActionDef> {
        vec![
            ActionDef {
                name: "create_task",
                kind: Kind::Record,
                description: "Create a task in the user's vault: something they must do or remember.",
                params: json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "description": "Short and concrete: what to do" },
                        "due": { "type": "string", "description": "When it's due, ISO 8601 (a date, or a date and time with offset)" },
                        "priority": { "type": "string", "enum": ["none", "low", "medium", "high"] },
                        "notes": { "type": "string", "description": "Context: who asked, what exactly, links" },
                    },
                    "required": ["title"],
                }),
                on_conversation: false,
                agent: true,
            },
            ActionDef {
                name: "create_event",
                kind: Kind::Record,
                description: "Create a calendar event in the user's vault: an agreed meeting, call or appointment.",
                params: json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string" },
                        "start": { "type": "string", "description": "ISO 8601 date and time with offset, or a date for an all-day event" },
                        "end": { "type": "string", "description": "ISO 8601, optional" },
                        "all_day": { "type": "boolean" },
                        "location": { "type": "string" },
                        "description": { "type": "string" },
                    },
                    "required": ["title", "start"],
                }),
                on_conversation: false,
                agent: true,
            },
            ActionDef {
                name: "edit_event",
                kind: Kind::Record,
                description: "Change a calendar event already in the user's vault: its time, its title, its place or its details. \
                              Give its id, its title as the calendar shows it, and only what changes; when the time moves and the \
                              event has an end, give the new end too. Never make a second event for something already on the \
                              calendar.",
                params: json!({
                    "type": "object",
                    "properties": {
                        "event_id": { "type": "string", "description": "The event's UUID, from the calendar" },
                        "title": { "type": "string" },
                        "start": { "type": "string", "description": "The new ISO 8601 date and time with offset, or a date for an all-day event" },
                        "end": { "type": "string", "description": "The new ISO 8601 end, optional" },
                        "all_day": { "type": "boolean" },
                        "location": { "type": "string" },
                        "description": { "type": "string" },
                    },
                    "required": ["event_id"],
                }),
                on_conversation: false,
                agent: true,
            },
            ActionDef {
                name: "append_note",
                kind: Kind::Record,
                description: "Add text at the end of an existing note in the user's vault (by its id).",
                params: json!({
                    "type": "object",
                    "properties": {
                        "note_id": { "type": "string", "description": "The note's UUID" },
                        "text": { "type": "string", "description": "Markdown to add" },
                    },
                    "required": ["note_id", "text"],
                }),
                on_conversation: false,
                agent: true,
            },
            ActionDef {
                name: "log",
                kind: Kind::Record,
                description: "Add a line (or a few) to a running note found by its folder and title, made when it doesn't exist yet: a monthly ledger, a log. For rules (a bank alert, a receipt); the agent is never offered it.",
                params: json!({
                    "type": "object",
                    "properties": {
                        "folder": { "type": "string", "description": "The note's folder, from the root: /finance/bank" },
                        "title": { "type": "string", "description": "The note's exact title: Bank 2026-11" },
                        "text": { "type": "string", "description": "Markdown to add at the end" },
                    },
                    "required": ["folder", "title", "text"],
                }),
                on_conversation: false,
                agent: false,
            },
        ]
    }

    async fn run(&self, st: &State, user: &str, action: &str, args: &Json, _conversation: Option<Uuid>) -> anyhow::Result<Json> {
        let tz = owner::get(&st.pool, user).await.tz;
        match action {
            "create_task" => {
                let mut a = json!({ "title": need_str(args, "title")?, "tags": ["pigeon"] });
                if let Some(n) = arg_str(args, "notes") {
                    a["notes"] = json!(n);
                }
                if let Some(d) = arg_str(args, "due") {
                    a["due_at"] = json!(when(d, tz, true)?.to_rfc3339());
                }
                if let Some(p) = arg_str(args, "priority") {
                    a["priority"] = json!(match p {
                        "low" => 1,
                        "medium" => 2,
                        "high" => 3,
                        _ => 0,
                    });
                }
                let t = tool(st, user, "create_task", &a).await?;
                Ok(json!({ "task_id": t["id"], "title": t["title"], "due_at": a.get("due_at"), "url": link(st, "tasks?task=", &t["id"]) }))
            }
            "create_event" => {
                let all_day = args.get("all_day").and_then(Json::as_bool).unwrap_or(false);
                let start = need_str(args, "start")?;
                let mut a = json!({
                    "title": need_str(args, "title")?,
                    "starts_at": when(start, tz, false)?.to_rfc3339(),
                    "all_day": all_day || start.len() == 10,
                    "tags": ["pigeon"],
                });
                if let Some(e) = arg_str(args, "end") {
                    a["ends_at"] = json!(when(e, tz, false)?.to_rfc3339());
                }
                for f in ["location", "description"] {
                    if let Some(v) = arg_str(args, f) {
                        a[f] = json!(v);
                    }
                }
                let e = tool(st, user, "create_event", &a).await?;
                Ok(json!({ "event_id": e["id"], "title": a["title"], "starts_at": a["starts_at"], "url": link(st, "calendar?event=", &e["id"]) }))
            }
            "edit_event" => {
                let id = Uuid::parse_str(need_str(args, "event_id")?).map_err(|_| anyhow::anyhow!("event_id is not a UUID"))?;
                // the event as it is now, so a move with no new end keeps its length (nothing of
                // somebody else's is read)
                let was: Option<(DateTime<Utc>, Option<DateTime<Utc>>)> =
                    sqlx::query_as("SELECT starts_at, ends_at FROM db_calendar_events WHERE id = $1 AND user_id = $2")
                        .bind(id)
                        .bind(user)
                        .fetch_optional(&st.pool)
                        .await?;
                let a = edit_args(args, tz, was)?;
                // the vault's own update: owner-checked there (an event of somebody else's is not found)
                let e = tool(st, user, "update_event", &a).await?;
                Ok(json!({ "event_id": e["id"], "title": e["title"], "starts_at": a.get("starts_at"), "url": link(st, "calendar?event=", &e["id"]) }))
            }
            "append_note" => {
                let id = need_str(args, "note_id")?;
                Uuid::parse_str(id).map_err(|_| anyhow::anyhow!("note_id is not a UUID"))?;
                let n = tool(st, user, "append_to_note", &json!({ "id": id, "text": need_str(args, "text")? })).await?;
                Ok(json!({ "note_id": id, "title": n.get("title"), "url": link(st, "notes/", &json!(id)) }))
            }
            "log" => {
                let folder = need_str(args, "folder")?.trim_end_matches('/');
                let folder = if folder.is_empty() { "/" } else { folder };
                if !folder.starts_with('/') {
                    anyhow::bail!("folder must start with /");
                }
                let title = need_str(args, "title")?;
                let text = need_str(args, "text")?;
                let found: Option<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM notes WHERE user_id = $1 AND title = $2 AND rtrim(folder, '/') = rtrim($3, '/') AND deleted_at IS NULL
                      ORDER BY updated_at DESC LIMIT 1",
                )
                .bind(user)
                .bind(title)
                .bind(folder)
                .fetch_optional(&st.pool)
                .await?;
                match found {
                    Some(id) => {
                        tool(st, user, "append_to_note", &json!({ "id": id, "text": text })).await?;
                        Ok(json!({ "note_id": id, "title": title, "made": false, "url": link(st, "notes/", &json!(id)) }))
                    }
                    None => {
                        let n = tool(st, user, "create_note", &json!({ "title": title, "folder": folder, "content": text, "tags": ["pigeon"] })).await?;
                        Ok(json!({ "note_id": n["id"], "title": title, "made": true, "url": link(st, "notes/", &n["id"]) }))
                    }
                }
            }
            other => anyhow::bail!("vault has no action '{other}'"),
        }
    }

    async fn health(&self, _st: &State, _user: &str) -> Json {
        json!({ "available": true, "ok": true })
    }
}

async fn tool(st: &State, user: &str, name: &str, args: &Json) -> anyhow::Result<Json> {
    tools::vault_write(&st.pool, user, name, args).await.map_err(|e| anyhow::anyhow!("{e}"))
}

/// Where the user opens it in the vault's web app: a task (`tasks?task=`), an event
/// (`calendar?event=`), a note (`notes/`).
fn link(st: &State, page: &str, id: &Json) -> Option<String> {
    Some(format!("{}/{page}{}", st.cfg.public_url, id.as_str()?))
}

/// An `edit_event`'s arguments as the vault's `update_event` takes them: the event's id and only
/// what changes, the times in the user's own zone. A bare date makes it an all-day event, as
/// creating one does; `was` is the event as the vault has it now (its start and end), so a new
/// start with no new end moves the end with it instead of leaving it where the old time was.
fn edit_args(args: &Json, tz: Tz, was: Option<(DateTime<Utc>, Option<DateTime<Utc>>)>) -> anyhow::Result<Json> {
    let id = need_str(args, "event_id")?;
    Uuid::parse_str(id).map_err(|_| anyhow::anyhow!("event_id is not a UUID"))?;
    let mut a = json!({ "id": id });
    if let Some(t) = arg_str(args, "title") {
        a["title"] = json!(t);
    }
    if let Some(s) = arg_str(args, "start") {
        let start = when(s, tz, false)?;
        a["starts_at"] = json!(start.to_rfc3339());
        // a bare date is an all-day event and a date and time is not one: the flag follows the
        // start, unless the caller says otherwise below
        a["all_day"] = json!(s.len() == 10);
        if arg_str(args, "end").is_none() {
            if let Some((was_start, Some(was_end))) = was {
                a["ends_at"] = json!((was_end + (start - was_start)).to_rfc3339());
            }
        }
    }
    if let Some(e) = arg_str(args, "end") {
        a["ends_at"] = json!(when(e, tz, false)?.to_rfc3339());
    }
    if let Some(b) = args.get("all_day").and_then(Json::as_bool) {
        a["all_day"] = json!(b);
    }
    for f in ["location", "description"] {
        if let Some(v) = arg_str(args, f) {
            a[f] = json!(v);
        }
    }
    Ok(a)
}

/// An ISO 8601 date or date-time; without an offset it's the user's time. A bare date is the end
/// of that day for a due date, its start for an event.
pub fn when(s: &str, tz: Tz, end_of_day: bool) -> anyhow::Result<DateTime<Utc>> {
    let s = s.trim();
    if let Ok(d) = DateTime::parse_from_rfc3339(s) {
        return Ok(d.with_timezone(&Utc));
    }
    for f in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"] {
        if let Ok(n) = NaiveDateTime::parse_from_str(s, f) {
            return local(n, tz);
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let t = if end_of_day { d.and_hms_opt(23, 59, 0) } else { d.and_hms_opt(0, 0, 0) };
        return local(t.expect("a valid time"), tz);
    }
    anyhow::bail!("'{s}' is not an ISO 8601 date or date and time")
}

fn local(n: NaiveDateTime, tz: Tz) -> anyhow::Result<DateTime<Utc>> {
    tz.from_local_datetime(&n).single().map(|d| d.with_timezone(&Utc)).ok_or_else(|| anyhow::anyhow!("an impossible local time"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_in_the_users_time() {
        let tz: Tz = "Asia/Bangkok".parse().unwrap();
        assert_eq!(when("2026-11-07T18:00:00+07:00", tz, false).unwrap().to_rfc3339(), "2026-11-07T11:00:00+00:00");
        assert_eq!(when("2026-11-07T18:00", tz, false).unwrap().to_rfc3339(), "2026-11-07T11:00:00+00:00");
        assert_eq!(when("2026-11-07", tz, true).unwrap().to_rfc3339(), "2026-11-07T16:59:00+00:00");
        assert_eq!(when("2026-11-07", tz, false).unwrap().to_rfc3339(), "2026-11-06T17:00:00+00:00");
        assert!(when("next friday", tz, false).is_err());
    }

    #[test]
    fn an_edit_carries_only_what_changes() {
        let tz: Tz = "Asia/Bangkok".parse().unwrap();
        let id = "6b1f0a4c-3f2e-4a1b-9c8d-7e6f5a4b3c2d";
        // a move: the time, and nothing else of the event's own
        let a = edit_args(&json!({ "event_id": id, "start": "2026-12-20T20:00:00+07:00" }), tz, None).unwrap();
        assert_eq!(a["id"], json!(id));
        assert_eq!(a["starts_at"], json!("2026-12-20T13:00:00+00:00"));
        assert!(a.get("title").is_none() && a.get("ends_at").is_none() && a.get("location").is_none());
        // a date and time is not an all-day event, whatever the one it was
        assert_eq!(a["all_day"], json!(false));
        // a bare date is an all-day event, as creating one is
        let a = edit_args(&json!({ "event_id": id, "start": "2026-12-21" }), tz, None).unwrap();
        assert_eq!(a["all_day"], json!(true));
        assert_eq!(a["starts_at"], json!("2026-12-20T17:00:00+00:00"));
        // a new title and place, and no new time
        let a = edit_args(&json!({ "event_id": id, "title": "Dinner with Alex", "location": "Riverside" }), tz, None).unwrap();
        assert_eq!(a["title"], json!("Dinner with Alex"));
        assert_eq!(a["location"], json!("Riverside"));
        assert!(a.get("starts_at").is_none());
        // nothing to change at all is still an edit of that event (the vault leaves it as it is)
        assert_eq!(edit_args(&json!({ "event_id": id }), tz, None).unwrap(), json!({ "id": id }));
        // and the id is the one thing it must have, as a UUID
        assert!(edit_args(&json!({ "title": "Dinner" }), tz, None).is_err());
        assert!(edit_args(&json!({ "event_id": "not-a-uuid" }), tz, None).is_err());
        assert!(edit_args(&json!({ "event_id": id, "start": "next friday" }), tz, None).is_err());
    }

    #[test]
    fn the_edit_tool_asks_for_the_id_and_the_events_own_title() {
        let def = Vault.actions().into_iter().find(|a| a.name == "edit_event").expect("the edit action");
        assert!(def.description.contains("title"), "{}", def.description);
        assert_eq!(def.params["required"], json!(["event_id"]));
    }

    #[test]
    fn an_all_day_edit_can_be_cleared_and_a_move_keeps_the_length() {
        let tz: Tz = "Asia/Bangkok".parse().unwrap();
        let id = "6b1f0a4c-3f2e-4a1b-9c8d-7e6f5a4b3c2d";
        let utc = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        // an event of 09:00 to 10:00 moved to 15:00: the end moves with it, not left at 10:00
        let was = Some((utc("2026-12-20T02:00:00+00:00"), Some(utc("2026-12-20T03:00:00+00:00"))));
        let a = edit_args(&json!({ "event_id": id, "start": "2026-12-20T15:00:00+07:00" }), tz, was).unwrap();
        assert_eq!(a["starts_at"], json!("2026-12-20T08:00:00+00:00"));
        assert_eq!(a["ends_at"], json!("2026-12-20T09:00:00+00:00"));
        // an end it was given is the one it uses, whatever the event was
        let a = edit_args(&json!({ "event_id": id, "start": "2026-12-20T15:00:00+07:00", "end": "2026-12-20T17:00:00+07:00" }), tz, was).unwrap();
        assert_eq!(a["ends_at"], json!("2026-12-20T10:00:00+00:00"));
        // an all-day event with no end stays one
        let a = edit_args(&json!({ "event_id": id, "start": "2026-12-21" }), tz, Some((utc("2026-12-20T17:00:00+00:00"), None))).unwrap();
        assert_eq!(a["all_day"], json!(true));
        assert!(a.get("ends_at").is_none());
        // an all-day event taken back to a real time: the flag follows the start, and one that
        // says all_day false is heard (it used to be read only when true)
        let a = edit_args(&json!({ "event_id": id, "start": "2026-12-21T19:00:00+07:00", "all_day": false }), tz, None).unwrap();
        assert_eq!(a["all_day"], json!(false));
        let a = edit_args(&json!({ "event_id": id, "all_day": false }), tz, None).unwrap();
        assert_eq!(a["all_day"], json!(false));
        let a = edit_args(&json!({ "event_id": id, "all_day": true }), tz, None).unwrap();
        assert_eq!(a["all_day"], json!(true));
    }
}
