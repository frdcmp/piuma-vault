//! Cards: what waits for the user, shown in the person's chat in the Inbox, read straight from
//! what's open (nothing is kept twice, so a card goes the moment its matter is settled, wherever
//! it was settled):
//!
//!   - ❓ question: what only they can answer (whether to meet, a date, "is it really you?"), its
//!     answers as buttons, or their own words
//!   - ✍ draft: a reply waiting for their Send (replies on ask, or one Piuma drafted); its words
//!     can be changed before sending
//!   - 💡 suggestion: something to capture elsewhere (a task, an event): Add or Drop
//!   - 📋 run: one of their rules waiting for a yes
//!   - ✋ needs: Pigeon kept the reply and asks nothing (`needs_note`): Handled, or say what to do
//!   - 🕊 confirm: a big change asked of Piuma (replies to auto, a merge), waiting for a tap
//!
//! A card is about the message that brought it (`item_id`: the conversation's newest received one
//! when the card was made, a rule's the one it ran on); a confirmation is about none.
//!
//! When a round leaves cards, the phone hears of it (the vault's push): the first card rings or
//! not by the person's alert switch (alerts), the rest are silent. News (`db_pigeon_news`) is
//! what Pigeon did or found, nothing to decide: in the person's chat, or General.

use serde::Serialize;
use serde_json::{json, Value as Json};
use uuid::Uuid;

use crate::apps::notifications::{notify, Channels, NewNotification};
use crate::apps::pigeon::state::{AppState, State};
use crate::apps::pigeon::{actions, agent, alerts, code, conversations, events, rules, slugs, tell};

/// The agent's tool to ask the user.
pub const ASK_TOOL: &str = "pigeon_ask_user";
/// Answer buttons on a question, at most.
const MAX_OPTIONS: usize = 4;
/// A round's note when Jev found it urgent: its first card rings whatever the alert switch.
pub const URGENT: &str = "🚨 urgent";
/// Questions nobody answers expire after this many days.
const QUESTION_DAYS: i32 = 7;

#[derive(Debug, Clone, Serialize)]
pub struct Button {
    pub label: String,
    /// what pressing it sends back (`POST …/cards/{kind}/{id}` with `{button}`)
    pub value: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Card {
    /// question · uncovered · draft · suggestion · run · needs · confirm
    pub kind: &'static str,
    pub id: Uuid,
    pub text: String,
    /// a draft's words, to change before Send
    pub draft: Option<String>,
    /// they may answer in their own words (a question, a needs card)
    pub free_text: bool,
    pub buttons: Vec<Button>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    /// the received message it is about (`brought`): the apps draw it beside that one
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_id: Option<Uuid>,
    /// what the apps draw it from: an uncovered card's tool and holder, the tools a draft uses
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Json>,
}

fn button(label: &str, value: &str) -> Button {
    Button { label: label.into(), value: value.into() }
}

/// A date or time at a glance: "7 Nov 13:00", "7 Nov".
fn short_when(v: &str) -> String {
    let v = v.trim();
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(v) {
        return t.format("%-d %b %H:%M").to_string();
    }
    if let Ok(d) = chrono::NaiveDate::parse_from_str(v.get(..10).unwrap_or(v), "%Y-%m-%d") {
        let rest = v.get(10..).unwrap_or_default().trim_start_matches(['T', ' ']);
        return match rest.get(..5).filter(|t| t.contains(':')) {
            Some(t) => format!("{} {t}", d.format("%-d %b")),
            None => d.format("%-d %b").to_string(),
        };
    }
    v.to_string()
}

/// An action's arguments as the user reads them, in a line.
pub fn describe(row: &actions::ActionRow) -> String {
    let a = &row.args;
    let s = |k: &str| a[k].as_str().unwrap_or_default().to_string();
    match (row.kind.as_str(), row.action.as_str()) {
        // a place rides along as a pin (`args.place`)
        ("reply", _) if a["place"].is_object() => match s("text").as_str() {
            "" => "📍 your place, as a pin".to_string(),
            text => format!("«{text}» 📍"),
        },
        ("reply", _) => format!("«{}»{}", s("text"), attached_line(a)),
        (_, "create_task") => {
            let due = a["due"].as_str().map(|d| format!(" · {}", short_when(d))).unwrap_or_default();
            format!("📌 {}{due}", s("title"))
        }
        (_, "create_event") => format!("📅 {} · {}", s("title"), short_when(&s("start"))),
        // an event already there, changed: its title (the tool asks for the event's own in every
        // edit), then what it becomes (an edit that changes only the place has no new time to show)
        (_, "edit_event") => {
            let mut what = s("title");
            if let Some(start) = a["start"].as_str().filter(|w| !w.trim().is_empty()) {
                // the arrow separates two things: an edit that came without a title reads as the
                // new time alone
                let when = short_when(start);
                if what.is_empty() {
                    what = when;
                } else {
                    what.push_str(&format!(" → {when}"));
                }
            }
            if let Some(place) = a["location"].as_str().filter(|l| !l.trim().is_empty()) {
                what.push_str(&format!(" · {place}"));
            }
            // an edit with nothing of that (it changes the description, or a whole day): it reads
            // as what it does say, and as "the event" when it says nothing of its own — a card
            // never ends at the colon
            if what.trim().is_empty() {
                what = match s("description").trim() {
                    "" => "the event".to_string(),
                    description => conversations::clip(description, 120),
                };
            }
            format!("📅 {}", what.trim())
        }
        (_, act) if tidy_label(act).is_some() => tidy_label(act).unwrap_or_default().to_string(),
        // anything else: its name in words, and what it's given when it's given something
        (_, act) => {
            let what = act.replace('_', " ");
            match a.as_object().filter(|o| !o.is_empty()) {
                Some(_) => format!("{what}: {}", conversations::clip(&a.to_string(), 200)),
                None => what,
            }
        }
    }
}

/// What can be done to an email in place, and its button.
const TIDY: [(&str, &str); 3] = [("archive", "📥 Archive"), ("mark_read", "👁 Mark read"), ("trash", "🗑 Delete")];

fn tidy_label(action: &str) -> Option<&'static str> {
    TIDY.iter().find(|(a, _)| *a == action).map(|(_, l)| *l)
}

/// Archiving, reading or deleting an email: one card for all of them on a conversation.
pub fn is_tidy(row: &actions::ActionRow) -> bool {
    row.kind != "reply" && row.connector == "gmail" && tidy_label(&row.action).is_some()
}

/// The conversation's tidy-ups as one card: what Pigeon suggests, and each choice as a button
/// (`a:archive`, …; "y" takes the first suggestion).
fn tidy_card(rows: &[&actions::ActionRow]) -> Card {
    let suggested: Vec<String> =
        rows.iter().filter_map(|r| tidy_label(&r.action)).map(|l| l.split_once(' ').map_or(l, |(_, w)| w).to_lowercase()).collect();
    let mut buttons: Vec<Button> = TIDY.iter().map(|(a, l)| button(l, &format!("a:{a}"))).collect();
    buttons.push(button("Keep it", "n"));
    Card {
        kind: "suggestion",
        id: rows[0].id,
        text: format!("🧹 Tidy up this email? Pigeon suggests: {}", suggested.join(", ")),
        draft: None,
        free_text: false,
        buttons,
        created_at: rows[0].created_at,
        item_id: None,
        data: None,
    }
}

/// A tidy-up card pressed: the choice runs (the suggestion that was it, else the card's own
/// turned into it), every other tidy-up on the conversation is dropped.
async fn press_tidy(st: &AppState, user: &str, row: actions::ActionRow, button: &str, by: &str) -> anyhow::Result<String> {
    let choice = match button {
        "n" => None,
        "y" => Some(row.action.clone()),
        b => Some(b.strip_prefix("a:").filter(|a| tidy_label(a).is_some()).ok_or_else(|| anyhow::anyhow!("not a choice: {b}"))?.to_string()),
    };
    let siblings: Vec<actions::ActionRow> =
        actions::list(st, user, Some("pending"), row.conversation_id, 50).await?.into_iter().filter(is_tidy).collect();
    let pick = choice.as_ref().map(|c| siblings.iter().find(|s| &s.action == c).map(|s| s.id).unwrap_or(row.id));
    if let (Some(id), Some(c)) = (pick, &choice) {
        if id == row.id && &row.action != c {
            sqlx::query("UPDATE db_pigeon_actions SET action = $2 WHERE id = $1 AND status = 'pending'").bind(id).bind(c).execute(&st.pool).await?;
        }
    }
    for s in siblings.iter().filter(|s| Some(s.id) != pick) {
        actions::drop(st, s.id, by, Some("another choice on the card")).await?;
    }
    let outcome = match pick {
        Some(id) => {
            let done = actions::approve(st, id, None, by).await?;
            if done.status == "done" {
                news(st, user, done.conversation_id, &format!("✅ {}", describe(&done)), None).await;
            }
            outcome_of(&done)
        }
        None => "🗑 Kept as it is".to_string(),
    };
    match row.conversation_id {
        Some(c) => events::conversation(&st.pool, c).await,
        None => events::publish(&st.pool, user, "news", None).await,
    }
    Ok(outcome)
}

/// The files a draft attaches, in words (" 📎 a.pdf, b.png"); none: nothing.
fn attached_line(args: &Json) -> String {
    let names: Vec<String> = attached(args).iter().map(|f| f["name"].as_str().unwrap_or("file").to_string()).collect();
    if names.is_empty() {
        String::new()
    } else {
        format!(" 📎 {}", names.join(", "))
    }
}

/// The files a draft attaches, as its card shows them: name, type, size.
fn attached(args: &Json) -> Vec<Json> {
    args["files"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| json!({ "name": f["name"].as_str().unwrap_or("file"), "mime": f["mime"], "size": f["size"] }))
        .collect()
}

/// An action as a card: ✍ a reply to send, 💡 something to add.
fn action_card(row: &actions::ActionRow) -> Card {
    if row.kind == "reply" {
        // a reply written with something of the user's says so: what, how much, by which leave
        let used = tell::used(&row.args);
        let text = if used.is_empty() { format!("✍ {}", describe(row)) } else { format!("✍ {}\n🔑 {}", describe(row), tell::line(&used)) };
        return Card {
            kind: "draft",
            id: row.id,
            text,
            draft: row.args["text"].as_str().map(str::to_string),
            free_text: false,
            buttons: vec![button("✅ Send", "y"), button("🗑 Drop", "n")],
            created_at: row.created_at,
            item_id: None,
            data: match (used.is_empty(), row.args.get("place").filter(|p| p.is_object()), attached(&row.args)) {
                (true, None, files) if files.is_empty() => None,
                (_, place, files) => Some(json!({ "used": used, "place": place, "files": files })),
            },
        };
    }
    let what = describe(row);
    let (label, what) = match row.action.as_str() {
        "create_task" => ("Add task", what.trim_start_matches(['📌', ' ']).to_string()),
        "create_event" => ("Add event", what.trim_start_matches(['📅', ' ']).to_string()),
        "edit_event" => ("Move event", what.trim_start_matches(['📅', ' ']).to_string()),
        _ => ("Do it", what),
    };
    Card {
        kind: "suggestion",
        id: row.id,
        text: format!("💡 {label}: {what}"),
        draft: None,
        free_text: false,
        buttons: vec![button("✅ Add", "y"), button("🗑 Drop", "n")],
        created_at: row.created_at,
        item_id: None,
        data: None,
    }
}

/// The received message a card made at `made` is about: the conversation's newest that was
/// there by then (a round's cards are made after its messages came in).
async fn brought(st: &State, conversation: Uuid, made: chrono::DateTime<chrono::Utc>) -> anyhow::Result<Option<Uuid>> {
    Ok(sqlx::query_scalar("SELECT id FROM db_pigeon_items WHERE conversation_id = $1 AND direction = 'in' AND created_at <= $2 ORDER BY at DESC LIMIT 1")
        .bind(conversation)
        .bind(made)
        .fetch_optional(&st.pool)
        .await?)
}

/// What waits for the user in a conversation (None: General's, the confirmations not about one).
pub async fn list(st: &State, user: &str, conversation: Option<Uuid>) -> anyhow::Result<Vec<Card>> {
    let mut out = Vec::new();
    if let Some(conversation) = conversation {
        let questions: Vec<(Uuid, String, Json, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
            "SELECT id, question, options, created_at FROM db_pigeon_questions WHERE conversation_id = $1 AND status = 'open' ORDER BY created_at",
        )
        .bind(conversation)
        .fetch_all(&st.pool)
        .await?;
        for (id, question, options, created_at) in questions {
            // asked, and they don't hold it (`tell`): the 🔑 card
            if let Some(data) = options.get("uncovered") {
                let buttons = vec![button("Answer this once", "once"), button("Allow…", "allow"), button("No", "x")];
                out.push(Card { kind: "uncovered", id, text: format!("🔑 {question}"), draft: None, free_text: false, buttons, created_at, item_id: None, data: Some(data.clone()) });
                continue;
            }
            let mut buttons: Vec<Button> =
                options.as_array().into_iter().flatten().filter_map(|o| o.as_str()).enumerate().map(|(i, o)| button(o, &i.to_string())).collect();
            buttons.push(button("🗑 Drop", "x"));
            out.push(Card { kind: "question", id, text: format!("❓ {question}"), draft: None, free_text: true, buttons, created_at, item_id: None, data: None });
        }
        let mut rows = actions::list(st, user, Some("pending"), Some(conversation), 20).await?;
        // an auto one is on its way (Pigeon is typing it): nothing to approve
        rows.retain(|r| r.policy != "auto");
        rows.sort_by_key(|a| (a.kind != "reply", a.created_at));
        let (tidy, rest): (Vec<_>, Vec<_>) = rows.iter().partition(|r| is_tidy(r));
        out.extend(rest.into_iter().map(action_card));
        if !tidy.is_empty() {
            out.push(tidy_card(&tidy));
        }
        let runs: Vec<(Uuid, i32, Uuid, Json, Option<String>, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
            "SELECT id, rule_id, item_id, steps, reason, created_at FROM db_pigeon_rule_runs WHERE conversation_id = $1 AND status = 'pending' ORDER BY created_at",
        )
        .bind(conversation)
        .fetch_all(&st.pool)
        .await?;
        for (id, rule_id, item_id, steps, reason, created_at) in runs {
            let rule = rules::get(st, rule_id).await?.map(|r| r.name).unwrap_or_default();
            let mut text = format!("📋 rule «{rule}»");
            for step in steps.as_array().into_iter().flatten() {
                text.push_str(&format!("\n• {}.{}", step["connector"].as_str().unwrap_or("?"), step["action"].as_str().unwrap_or("?")));
            }
            if let Some(r) = reason {
                text.push_str(&format!("\nwaits: {r}"));
            }
            out.push(Card { kind: "run", id, text, draft: None, free_text: false, buttons: vec![button("✅ Run it", "y"), button("🗑 Drop", "n")], created_at, item_id: Some(item_id), data: None });
        }
        let needs: Option<(Option<String>, chrono::DateTime<chrono::Utc>)> =
            sqlx::query_as("SELECT needs_note, COALESCE(triaged_at, updated_at) FROM db_pigeon_conversations WHERE id = $1 AND needs_note IS NOT NULL")
                .bind(conversation)
                .fetch_optional(&st.pool)
                .await?;
        if let Some((Some(note), at)) = needs {
            let text = if note.starts_with(URGENT) { note } else { format!("✋ {note}") };
            out.push(Card { kind: "needs", id: conversation, text, draft: None, free_text: true, buttons: vec![button("✓ Handled", "y")], created_at: at, item_id: None, data: None });
        }
        for card in out.iter_mut().filter(|c| c.item_id.is_none()) {
            card.item_id = brought(st, conversation, card.created_at).await?;
        }
    }
    if conversation.is_none() {
        // drafts not on a conversation (a new email): General's
        let rows: Vec<actions::ActionRow> = actions::list(st, user, Some("pending"), None, 50).await?.into_iter().filter(|a| a.conversation_id.is_none()).collect();
        out.extend(rows.iter().map(action_card));
    }
    let confirms: Vec<(Uuid, String, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "SELECT id, summary, created_at FROM db_pigeon_confirmations
          WHERE user_id = $1 AND status = 'pending' AND conversation_id IS NOT DISTINCT FROM $2 ORDER BY created_at",
    )
    .bind(user)
    .bind(conversation)
    .fetch_all(&st.pool)
    .await?;
    for (id, summary, created_at) in confirms {
        out.push(Card {
            kind: "confirm",
            id,
            text: format!("🕊 {summary}?"),
            draft: None,
            free_text: false,
            buttons: vec![button("✅ Yes, do it", "y"), button("✖ Cancel", "n")],
            created_at,
            item_id: None,
            data: None,
        });
    }
    Ok(out)
}

/// The phone's Android channels (the app makes them; the user tunes each in Android's settings):
/// a person's messages, a group's, and the quiet ones. Only messages reach the phone: Pigeon's
/// cards and news wait in the chat, on the message each is about, with no push.
const CH_MESSAGES: &str = "pigeon-messages";
const CH_GROUPS: &str = "pigeon-groups";
const CH_QUIET: &str = "pigeon-silent";
/// The most messages a chat's notification lists (the newest; the rest as "… N more").
const NOTIFY_LINES: i64 = 6;

/// A push's Android tag. In the background Android shows a push itself, without its data: the
/// tag is all the app has to know whose it is (it takes a chat's pushes away when the chat is
/// read). A message's is its chat's, `m:<chat>`: Android replaces a notification with the same
/// tag, so each chat has one, the latest, which lists what's unread in it (`message_in`).
fn push_tag(conversation: Option<Uuid>, extra: &Json) -> String {
    match (conversation, extra.get("message").and_then(Json::as_str)) {
        (Some(c), Some(_)) => format!("m:{c}"),
        _ => format!("p:{}", Uuid::new_v4()),
    }
}

/// The push itself: titled by who the conversation is with (and `count`, how many unread, when
/// more than one), opening it; `extra` joins the metadata (with `conversation_id`, whose it is
/// as `person`, and `ring`).
#[allow(clippy::too_many_arguments)]
async fn send(st: &State, user: &str, conversation: Option<Uuid>, extra: Json, text: &str, ring: bool, channel: &str, category: Option<String>, count: i64) {
    let title = match conversation {
        Some(c) => heading(st, c).await.unwrap_or_else(|_| "Pigeon".into()),
        None => "Pigeon".into(),
    };
    let title = if count > 1 { format!("{title} ({count})") } else { title };
    let url = match conversation {
        Some(c) => format!("/inbox/{c}"),
        None => "/inbox".into(),
    };
    // the badge: the phone puts the number on the app's icon
    let badge = conversations::unread_count(&st.pool, user).await.unwrap_or(0);
    // whose chat it is: the app opens a person's chat with it, without asking for the conversation first
    let person = match conversation {
        Some(c) => conversations::get(&st.pool, c).await.ok().flatten().and_then(|c| c.contact_id),
        None => None,
    };
    let tag = push_tag(conversation, &extra);
    let mut metadata = json!({ "conversation_id": conversation, "person": person, "ring": ring, "badge": badge });
    if let (Some(m), Json::Object(extra)) = (metadata.as_object_mut(), extra) {
        m.extend(extra);
    }
    let mut n = NewNotification::new(user, "pigeon", title).body(text).action_url(url).metadata(metadata);
    // to the Pigeon app (the Piuma app has no Inbox)
    n = n.phone_app(crate::apps::notifications::expo::PIGEON).push_channel(channel).push_tag(tag).silent(!ring);
    if let Some(c) = category {
        n = n.push_category(c);
    }
    // the Inbox is where cards and news live: no bell row of their own
    notify(&st.pool, None, n, Channels { inbox: false, web_push: true, expo: true }).await;
}

/// "@marco · WhatsApp": who a conversation is with, as a push's title.
pub async fn heading(st: &State, conversation: Uuid) -> anyhow::Result<String> {
    let conv = conversations::get(&st.pool, conversation).await?.ok_or_else(|| anyhow::anyhow!("no conversation"))?;
    let contact = conversations::contact(&st.pool, conv.contact_id).await?;
    let who = conversations::who(contact.as_ref(), &conv);
    let tag = slugs::tag(st, conv.contact_id, &who).await;
    let channel = crate::apps::pigeon::connectors::find(st, &conv.connector).map(|c| c.title()).unwrap_or("?");
    Ok(format!("{tag} · {channel}"))
}

/// News, nothing to decide: in the conversation's chat (none: Pigeon's own chat), never on the
/// phone.
pub async fn news(st: &State, user: &str, conversation: Option<Uuid>, text: &str, url: Option<&str>) {
    let r = sqlx::query("INSERT INTO db_pigeon_news (user_id, conversation_id, text, url) VALUES ($1, $2, $3, $4)")
        .bind(user)
        .bind(conversation)
        .bind(text)
        .bind(url)
        .execute(&st.pool)
        .await;
    if let Err(e) = r {
        log::warn!("pigeon news: {e:#}");
        return;
    }
    events::publish(&st.pool, user, "news", conversation).await;
}

/// A message from someone came in: on the phone by their alert switch (all rings; smart and
/// quiet arrive silently; off: nothing), with Reply and Mark as read, and Copy code when it
/// carries one (`code`). In a group, who wrote it heads the text; one that tags the user rings
/// as a person's message does, not as the group's.
pub async fn message_in(st: &State, user: &str, item: Uuid) -> anyhow::Result<()> {
    let row: Option<(Uuid, Option<String>, Option<String>, String, bool)> = sqlx::query_as(
        "SELECT conversation_id, sender_name, sender, body, COALESCE(raw->'mentions', '[]'::jsonb) @> '[{\"me\": true}]' FROM db_pigeon_items WHERE id = $1",
    )
    .bind(item)
    .fetch_optional(&st.pool)
    .await?;
    let Some((conversation, name, sender, body, tagged)) = row else { return Ok(()) };
    let ring = match alerts::for_message(alerts::of_conversation(&st.pool, conversation).await?) {
        alerts::Delivery::Skip => return Ok(()),
        alerts::Delivery::Silent => false,
        alerts::Delivery::Ring => true,
    };
    let conv = conversations::get(&st.pool, conversation).await?.ok_or_else(|| anyhow::anyhow!("no conversation"))?;
    // a group (no contact): each line says who wrote it
    let group = conv.contact_id.is_none();
    // what's unread in the chat: what came in since the user last read it or wrote in it, the
    // newest few, newest first (the notification replaces the chat's last one and lists them all;
    // folded, Android shows only its first line: the newest)
    let since = [conv.read_at, conv.last_out_at].into_iter().flatten().max();
    let (count, mut lines): (i64, Vec<(Option<String>, Option<String>, String)>) = {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM db_pigeon_items WHERE conversation_id = $1 AND direction = 'in' AND ($2::timestamptz IS NULL OR at > $2)",
        )
        .bind(conversation)
        .bind(since)
        .fetch_one(&st.pool)
        .await?;
        let rows = sqlx::query_as(
            "SELECT sender_name, sender, body FROM db_pigeon_items WHERE conversation_id = $1 AND direction = 'in' AND ($2::timestamptz IS NULL OR at > $2)
              ORDER BY at DESC LIMIT $3",
        )
        .bind(conversation)
        .bind(since)
        .bind(NOTIFY_LINES)
        .fetch_all(&st.pool)
        .await?;
        (n, rows)
    };
    // an old message (history) or one already read: the notification is about it alone
    if lines.is_empty() {
        lines.push((name.clone(), sender.clone(), body.clone()));
    }
    let each = if lines.len() > 1 { 120 } else { 300 };
    let mut shown: Vec<String> = lines
        .iter()
        .map(|(n, s, b)| {
            let words = conversations::clip(b, each);
            match (group, n.clone().or_else(|| s.clone())) {
                (true, Some(who)) => format!("{who}: {words}"),
                _ => words,
            }
        })
        .collect();
    let count = count.max(1);
    if count > shown.len() as i64 {
        shown.push(format!("… {} more", count - shown.len() as i64));
    }
    let text = shown.join("\n");
    // a sign-in code in the newest leads the text (the phone cuts a long one short), and its
    // push has "Copy code"
    let code = code::find(&body);
    let text = match &code {
        Some(c) => format!("{c} · {text}"),
        None => text,
    };
    let channel = match (ring, group) {
        (false, _) => CH_QUIET,
        (true, true) if !tagged => CH_GROUPS,
        (true, _) => CH_MESSAGES,
    };
    let mut extra = json!({ "message": item });
    let category = match code {
        Some(c) => {
            extra["code"] = json!(c);
            "pigeon-code"
        }
        None => "pigeon-message",
    };
    send(st, user, Some(conversation), extra, &text, ring, channel, Some(category.into()), count).await;
    Ok(())
}

/// Something about Pigeon itself (its health): news of no conversation.
pub async fn alert(st: &State, user: &str, text: &str) {
    news(st, user, None, text, None).await;
}

/// New messages came in on a conversation: what Pigeon proposed or asked before them, still
/// waiting, is stale.
pub async fn supersede(st: &State, conversation: Uuid) -> anyhow::Result<()> {
    actions::supersede_proposals(st, conversation).await?;
    sqlx::query("UPDATE db_pigeon_questions SET status = 'expired' WHERE conversation_id = $1 AND status = 'open'").bind(conversation).execute(&st.pool).await?;
    sqlx::query("UPDATE db_pigeon_conversations SET needs_note = NULL WHERE id = $1").bind(conversation).execute(&st.pool).await?;
    events::conversation(&st.pool, conversation).await;
    Ok(())
}

/// A question the user won't answer: closed. None when the id isn't an open question.
pub async fn drop_question(st: &State, id: Uuid) -> anyhow::Result<Option<Json>> {
    let q: Option<(Uuid, String)> =
        sqlx::query_as("UPDATE db_pigeon_questions SET status = 'expired' WHERE id = $1 AND status = 'open' RETURNING conversation_id, question")
            .bind(id)
            .fetch_optional(&st.pool)
            .await?;
    let Some((conversation, question)) = q else { return Ok(None) };
    events::conversation(&st.pool, conversation).await;
    Ok(Some(json!({ "question": id, "asked": question, "status": "dropped" })))
}

/// Questions nobody answered in a week expire.
pub async fn sweep(st: &State) -> anyhow::Result<u64> {
    Ok(sqlx::query("UPDATE db_pigeon_questions SET status = 'expired' WHERE status = 'open' AND created_at < NOW() - make_interval(days => $1)")
        .bind(QUESTION_DAYS)
        .execute(&st.pool)
        .await?
        .rows_affected())
}

/// The intaker asks the user: the question kept; its card comes with the round's (`round`).
pub async fn ask(st: &State, conversation: Uuid, question: &str, options: &[String]) -> anyhow::Result<Uuid> {
    let options: Vec<String> = options.iter().map(|o| o.trim().to_string()).filter(|o| !o.is_empty()).take(MAX_OPTIONS).collect();
    Ok(sqlx::query_scalar("INSERT INTO db_pigeon_questions (conversation_id, question, options) VALUES ($1, $2, $3) RETURNING id")
        .bind(conversation)
        .bind(question)
        .bind(json!(options))
        .fetch_one(&st.pool)
        .await?)
}

/// What a round left for the user: its cards are already open (questions, drafts,
/// suggestions), each on the message it's about in the chat; when it left none but needs them,
/// `note` says why (the ✋ card). Nothing reaches the phone: they wait in the chat.
pub async fn round(st: &State, conversation: Uuid, since: chrono::DateTime<chrono::Utc>, note: Option<&str>) -> anyhow::Result<()> {
    let conv = conversations::get(&st.pool, conversation).await?.ok_or_else(|| anyhow::anyhow!("no conversation {conversation}"))?;
    let fresh = list(st, &conv.user_id, Some(conversation)).await?.into_iter().any(|c| c.created_at >= since && c.kind != "needs");
    if let Some(n) = note.filter(|_| !fresh) {
        sqlx::query("UPDATE db_pigeon_conversations SET needs_note = $2 WHERE id = $1").bind(conversation).bind(n).execute(&st.pool).await?;
    }
    events::conversation(&st.pool, conversation).await;
    Ok(())
}

/// A rule run waits for the user (its rule is on ask, or Jev wasn't sure): its card, in the chat.
pub async fn run_waiting(st: &State, conversation: Uuid) {
    events::conversation(&st.pool, conversation).await;
}

/// The user answered a question: Pigeon goes back to the conversation with it.
pub async fn answer(st: &AppState, question: Uuid, answer: &str, by: &str) -> anyhow::Result<String> {
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "UPDATE db_pigeon_questions SET status = 'answered', answer = $2, answered_by = $3, answered_at = NOW()
          WHERE id = $1 AND status = 'open' AND options->'uncovered' IS NULL RETURNING conversation_id, question",
    )
    .bind(question)
    .bind(answer)
    .bind(by)
    .fetch_optional(&st.pool)
    .await?;
    let Some((conversation, asked)) = row else { return Ok("That question is answered already.".into()) };
    events::conversation(&st.pool, conversation).await;
    act_on(st, conversation, Said::Answer { asked, answer: answer.to_string() });
    Ok("Got it: Pigeon is on it.".into())
}

/// Whether an open question is a 🔑 card (`tell::press` answers those: this once, allow, no).
pub async fn is_uncovered(st: &AppState, question: Uuid) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM db_pigeon_questions WHERE id = $1 AND status = 'open' AND options->'uncovered' IS NOT NULL)")
        .bind(question)
        .fetch_one(&st.pool)
        .await?)
}

/// What the user said that sends Pigeon back to a conversation.
pub enum Said {
    /// their answer to a question
    Answer { asked: String, answer: String },
    /// "tell them" on a 🔑 card: write the reply with these
    Tell(Vec<tell::Use>),
}

/// Pigeon back on a conversation with what the user said: a reply waiting or something to add
/// comes as its card; what failed, or nothing to do, is told (what went out is in the chat).
pub(crate) fn act_on(st: &AppState, conversation: Uuid, said: Said) {
    let st = st.clone();
    tokio::task::spawn_local(async move {
        let Ok(Some(conv)) = conversations::get(&st.pool, conversation).await else { return };
        let user = conv.user_id;
        // the chat shows Pigeon at it (then typing, when a reply goes out), and where it ended
        events::working(&st.pool, conversation, "deciding", None, None).await;
        let outcomes = match &said {
            Said::Answer { asked, answer } => agent::after_answer(&st, conversation, asked, answer).await,
            Said::Tell(uses) => agent::tell_reply(&st, conversation, uses).await,
        };
        let outcomes = match outcomes {
            Ok(o) => o,
            Err(e) => {
                events::working(&st.pool, conversation, "done", None, Some("stopped")).await;
                log::warn!("pigeon answer on {conversation}: {e:#}");
                news(&st, &user, Some(conversation), &format!("⚠ Pigeon couldn't act on your answer: {e:#}"), None).await;
                return;
            }
        };
        let ended = if outcomes.iter().any(|o| o.status == "done") {
            "replied"
        } else if outcomes.iter().any(|o| o.status == "pending") {
            "asked"
        } else {
            "stopped"
        };
        events::working(&st.pool, conversation, "done", None, Some(ended)).await;
        if outcomes.is_empty() {
            news(&st, &user, Some(conversation), "Pigeon found nothing to do with your answer.", None).await;
        }
        for o in outcomes {
            let Some(id) = o.id else { continue };
            let Ok(Some(row)) = actions::get(&st, id).await else { continue };
            match o.status.as_str() {
                // waits in the chat, as its card
                "pending" => {}
                "done" if row.kind != "reply" => news(&st, &user, Some(conversation), &format!("✅ {}", describe(&row)), url_of(&row).as_deref()).await,
                "failed" => news(&st, &user, Some(conversation), &format!("⚠ {}: {}", row.error.as_deref().unwrap_or("?"), describe(&row)), None).await,
                _ => {}
            }
        }
        events::conversation(&st.pool, conversation).await;
    });
}

/// A card's button pressed, or its words sent (a question answered in their own words, a
/// draft's new text, what to do about a conversation): what came of it, in a few words.
pub async fn press(st: &AppState, user: &str, kind: &str, id: Uuid, button: &str, text: Option<&str>) -> anyhow::Result<String> {
    let by = "user (Inbox)";
    let text = text.map(str::trim).filter(|t| !t.is_empty());
    match kind {
        "draft" | "suggestion" => {
            let row = actions::get(st, id).await?.filter(|r| r.user_id == user).ok_or_else(|| anyhow::anyhow!("that card is gone"))?;
            if is_tidy(&row) && row.status == "pending" {
                return press_tidy(st, user, row, button, by).await;
            }
            let row = if button == "y" {
                let edits = match (text, row.kind.as_str()) {
                    (Some(t), "reply") => Some(json!({ "text": t })),
                    _ => None,
                };
                actions::approve(st, id, edits.as_ref(), by).await?
            } else {
                actions::drop(st, id, by, Some("dropped in the Inbox")).await?
            };
            if row.status == "done" && row.kind != "reply" {
                news(st, user, row.conversation_id, &format!("✅ {}", describe(&row)), url_of(&row).as_deref()).await;
            }
            match row.conversation_id {
                Some(c) => events::conversation(&st.pool, c).await,
                None => events::publish(&st.pool, user, "news", None).await,
            }
            Ok(outcome_of(&row))
        }
        "run" => {
            if rules::run_owner(st, id).await?.as_deref() != Some(user) {
                anyhow::bail!("that card is gone");
            }
            let run = rules::get_run(st, id).await?.ok_or_else(|| anyhow::anyhow!("that card is gone"))?;
            let run = if button == "y" { rules::execute(st, run.id, by).await? } else { rules::drop(st, run.id, by, Some("dropped in the Inbox")).await? };
            events::conversation(&st.pool, run.conversation_id).await;
            Ok(match run.status.as_str() {
                "done" => "✅ Done".to_string(),
                "dropped" => "🗑 Dropped".to_string(),
                s => format!("⚠ {s}: {}", run.error.as_deref().unwrap_or_default()),
            })
        }
        "question" => {
            let theirs: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM db_pigeon_questions q JOIN db_pigeon_conversations c ON c.id = q.conversation_id WHERE q.id = $1 AND c.user_id = $2)",
            )
            .bind(id)
            .bind(user)
            .fetch_one(&st.pool)
            .await?;
            if !theirs {
                anyhow::bail!("that card is gone");
            }
            if button == "x" {
                drop_question(st, id).await?;
                return Ok("🗑 Dropped".into());
            }
            let pick = match text {
                Some(t) => t.to_string(),
                None => {
                    let options: Option<Json> = sqlx::query_scalar("SELECT options FROM db_pigeon_questions WHERE id = $1").bind(id).fetch_optional(&st.pool).await?;
                    button
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| options.as_ref()?.get(i)?.as_str().map(str::to_string))
                        .ok_or_else(|| anyhow::anyhow!("that answer isn't one of the question's"))?
                }
            };
            answer(st, id, &pick, by).await
        }
        "needs" => {
            sqlx::query("UPDATE db_pigeon_conversations SET attention = NULL, needs_note = NULL, handled_at = NOW() WHERE id = $1 AND user_id = $2")
                .bind(id)
                .bind(user)
                .execute(&st.pool)
                .await?;
            events::conversation(&st.pool, id).await;
            match text {
                Some(t) => {
                    act_on(st, id, Said::Answer { asked: "What should Pigeon do about this conversation?".into(), answer: t.to_string() });
                    Ok("Got it: Pigeon is on it.".into())
                }
                None => Ok("✓ Handled".into()),
            }
        }
        "uncovered" => tell::press(st, user, id, button, text).await,
        "confirm" => crate::apps::pigeon::confirm::decide(st, user, id, button == "y").await,
        _ => anyhow::bail!("a card Pigeon doesn't know"),
    }
}

/// What an action made, to open (a vault task, event or note).
pub fn url_of(row: &actions::ActionRow) -> Option<String> {
    row.result.as_ref().and_then(|r| r["url"].as_str()).map(str::to_string)
}

pub fn outcome_of(row: &actions::ActionRow) -> String {
    match row.status.as_str() {
        "done" if row.kind == "reply" => "✅ Sent".into(),
        "done" => "✅ Done".into(),
        "dropped" => "🗑 Dropped".into(),
        s => format!("⚠ {s}: {}", row.error.as_deref().unwrap_or_default()),
    }
}

/// Questions the user hasn't answered, for Piuma.
pub async fn open_questions(st: &State, user: &str) -> anyhow::Result<Vec<Json>> {
    let rows: Vec<(Uuid, Uuid, String, Json, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "SELECT q.id, q.conversation_id, q.question, q.options, q.created_at FROM db_pigeon_questions q
           JOIN db_pigeon_conversations c ON c.id = q.conversation_id
          WHERE c.user_id = $1 AND q.status = 'open' ORDER BY q.created_at DESC LIMIT 50",
    )
    .bind(user)
    .fetch_all(&st.pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, conversation_id, question, options, created_at)| {
            // a 🔑 card: someone asked for what they hold no permission for
            match options.get("uncovered") {
                Some(u) => json!({ "kind": "uncovered", "id": id, "conversation_id": conversation_id, "question": question, "asks_for": u["tool"], "answers": ["once", "granted", "no"], "created_at": created_at }),
                None => json!({ "kind": "question", "id": id, "conversation_id": conversation_id, "question": question, "options": options, "created_at": created_at }),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A proposal's row, as the cards read it.
    fn row(action: &str, args: Json) -> actions::ActionRow {
        actions::ActionRow {
            id: Uuid::new_v4(),
            user_id: "someone".into(),
            conversation_id: None,
            connector: "vault".into(),
            action: action.into(),
            kind: "record".into(),
            args,
            status: "pending".into(),
            source: "agent".into(),
            policy: "ask".into(),
            reason: None,
            decided_by: None,
            decided_at: None,
            result: None,
            error: None,
            expires_at: None,
            created_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn an_edit_reads_as_a_move() {
        let id = "6b1f0a4c-3f2e-4a1b-9c8d-7e6f5a4b3c2d";
        // the time changes: the title, then where it moves to
        let card = action_card(&row("edit_event", json!({ "event_id": id, "title": "Dinner with Alex", "start": "2026-12-20T20:00:00+07:00" })));
        assert_eq!(card.text, "💡 Move event: Dinner with Alex → 20 Dec 20:00");
        assert_eq!(card.kind, "suggestion");
        assert_eq!(card.buttons[0].value, "y");
        // only the place changes: no new time to show
        let card = action_card(&row("edit_event", json!({ "event_id": id, "title": "Dinner with Alex", "location": "Riverside" })));
        assert_eq!(card.text, "💡 Move event: Dinner with Alex · Riverside");
        // no title at all: the new time alone, with no arrow to nothing (the tool asks for the
        // event's own title, so this is only what a malformed call reads as)
        let card = action_card(&row("edit_event", json!({ "event_id": id, "start": "2026-12-21T19:00:00+07:00" })));
        assert_eq!(card.text, "💡 Move event: 21 Dec 19:00");
        // an all-day one, as the model writes a bare date
        let card = action_card(&row("edit_event", json!({ "event_id": id, "title": "Trip", "start": "2026-12-21" })));
        assert_eq!(card.text, "💡 Move event: Trip → 21 Dec");
        // nothing of a title, a time or a place to show (the edit changes only the description, or
        // a whole day): the card reads as what it does say, and never ends at the colon
        let card = action_card(&row("edit_event", json!({ "event_id": id, "description": "table for four" })));
        assert_eq!(card.text, "💡 Move event: table for four");
        let card = action_card(&row("edit_event", json!({ "event_id": id, "all_day": true })));
        assert_eq!(card.text, "💡 Move event: the event");
    }

    #[test]
    fn a_push_is_known_by_its_tag() {
        let chat = Uuid::new_v4();
        let item = Uuid::new_v4();
        assert_eq!(push_tag(Some(chat), &json!({ "message": item })), format!("m:{chat}"));
        // a card or news about a chat is Pigeon's, like one about nothing
        assert!(push_tag(Some(chat), &json!({ "card": null })).starts_with("p:"));
        assert!(push_tag(None, &json!({ "card": null })).starts_with("p:"));
    }
}
