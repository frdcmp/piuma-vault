//! line: the user's own LINE (their personal account, groups too), through pigeon-line
//! (`line-bridge/` at the repo root): a server holding each user's account as a LINE Chrome
//! extension session (a sub device of the phone; beeper/line's client), one session per vault
//! user (`/u/{user}/…`). The same shape as `whatsapp`.
//! Unofficial: LINE's terms don't allow it (its Terms and Conditions of Use, 13.12 and 13.13),
//! and the account can be suspended; Pigeon keeps to replies, never writes first. LINE keeps one
//! Chrome-extension session per account: opening the LINE Chrome extension signs Pigeon out (the
//! bridge says so: logged_out), and connecting Pigeon signs the extension out.
//!
//! In: the server posts every message a session sees to `/pigeon/webhooks/line`, signed with the
//! shared secret and tagged with the user: theirs as items to triage, the user's own from the
//! phone as theirs (the conversation handled), once signed in the latest of each chat as history.
//! Messages sealed with Letter Sealing (LINE's end-to-end encryption) are opened by the bridge;
//! one it can't open says so. Out: a reply (LINE has no reply window for a personal account),
//! which can answer one message (shown quoted over it), with pictures (JPEG, PNG, GIF: each its
//! own message, after the words), and "Read" once the user (or Pigeon,
//! before an auto reply) read it. No "typing…": the bridge doesn't show it. Connected in the
//! Inbox's settings: a QR code scanned with LINE on the phone, then a PIN typed on the phone.
//! A chat is keyed by LINE's id for it (u… a person, c… a group, r… a room); a person's handle is
//! their LINE id (u…).

use std::sync::OnceLock;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use serde::Deserialize;
use serde_json::{json, Value as Json};
use uuid::Uuid;

use crate::apps::pigeon::config::LineConf;
use crate::apps::pigeon::connectors::{need_str, ActionDef, Connector, Kind, Pairing, Quoted};
use crate::apps::pigeon::items::{self, Author, Direction, Incoming};
use crate::apps::pigeon::media;
use crate::apps::pigeon::sign;
use crate::apps::pigeon::state::{AppState, State};

pub struct Line;

pub const ID: &str = "line";
/// LINE takes 5,000 characters a message; a reply this long is a mistake.
const MAX_TEXT: usize = 4000;

fn conf(st: &State) -> anyhow::Result<&LineConf> {
    st.cfg.line.as_ref().ok_or_else(|| anyhow::anyhow!("LINE is not configured"))
}

fn http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(30)).build().expect("http client"))
}

/// pigeon-line's `path` on the user's session.
fn session_url(st: &State, c: &LineConf, user: &str, path: &str) -> String {
    format!("{}/u/{}{path}", c.bridge_url, urlencoding::encode(&super::bridge_session(st, user)))
}

/// One call to pigeon-line's API, on the user's session.
async fn bridge(st: &State, user: &str, method: reqwest::Method, path: &str, body: Option<&Json>) -> anyhow::Result<Json> {
    let c = conf(st)?;
    let mut req = http().request(method, session_url(st, c, user, path)).bearer_auth(&c.secret);
    if let Some(b) = body {
        req = req.json(b);
    }
    let resp = req.send().await.map_err(|e| anyhow::anyhow!("pigeon-line unreachable: {e}"))?;
    let status = resp.status();
    let v: Json = resp.json().await.unwrap_or(Json::Null);
    if !status.is_success() {
        anyhow::bail!("pigeon-line {path}: {status} {}", v["error"].as_str().unwrap_or_default());
    }
    Ok(v)
}

/// A person's LINE profile picture (a link), when they have one.
pub async fn picture_url(st: &State, user: &str, mid: &str) -> Option<String> {
    if !is_person(mid) {
        return None;
    }
    let c = conf(st).ok()?;
    let url = format!("{}/u/{}/avatar", c.bridge_url, urlencoding::encode(&super::bridge_session(st, user)));
    let r = http().get(url).bearer_auth(&c.secret).query(&[("mid", mid)]).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    let v: Json = r.json().await.ok()?;
    v["url"].as_str().filter(|u| !u.is_empty()).map(str::to_string)
}

/// A file from the user's LINE, by the details its message carried: the bridge's response, the
/// file as its body.
pub(crate) async fn media(st: &State, user: &str, details: &Json) -> Result<reqwest::Response, media::Miss> {
    let c = conf(st).map_err(|e| media::Miss::Failed(e.to_string()))?;
    let url = format!("{}/u/{}/media", c.bridge_url, urlencoding::encode(&super::bridge_session(st, user)));
    static LONG: OnceLock<reqwest::Client> = OnceLock::new();
    let http = LONG.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(30 * 60)).build().expect("http client"));
    let resp = http.post(url).bearer_auth(&c.secret).json(details).send().await.map_err(|e| media::Miss::Failed(format!("pigeon-line unreachable: {e}")))?;
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let v: Json = resp.json().await.unwrap_or(Json::Null);
    Err(media::bridge_miss(status, v["error"].as_str().unwrap_or_default().to_string()))
}

/// LINE's id for a person: "u" and 32 hex digits, or as LINE's Chrome gateway gives them, "U" and
/// 43 base64url characters (case matters).
pub(crate) fn is_person(mid: &str) -> bool {
    let rest = mid.get(1..).unwrap_or_default();
    match mid.as_bytes().first() {
        Some(b'u') => rest.len() == 32 && rest.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
        Some(b'U') => rest.len() == 43 && rest.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'),
        _ => false,
    }
}

/// A message as pigeon-line passes it on.
#[derive(Debug, Clone, Deserialize)]
pub struct Message {
    /// LINE's id for the message (unique across chats)
    pub id: String,
    /// the chat: the person's id (u…), a group's (c…), a room's (r…)
    pub chat: String,
    #[serde(default)]
    pub chat_name: Option<String>,
    #[serde(default)]
    pub group: bool,
    #[serde(default)]
    pub from_me: bool,
    /// who wrote it: their LINE id (u…)
    #[serde(default)]
    pub sender: String,
    #[serde(default)]
    pub sender_name: Option<String>,
    #[serde(default)]
    pub text: String,
    /// milliseconds since the epoch
    pub at: i64,
    /// what isn't text or a file, in words ("sticker", "location: …", "voice call, 2m05s")
    #[serde(default)]
    pub kinds: Vec<String>,
    /// its files, with what the bridge needs to fetch each (`POST /u/{user}/media`)
    #[serde(default)]
    pub files: Vec<Json>,
    /// the id of the message it answers
    #[serde(default)]
    pub reply_to: Option<String>,
}

/// A file's words in a body, as the WhatsApp connector has them.
fn label_of(f: &Json) -> String {
    match f["kind"].as_str().unwrap_or("document") {
        "voice" => "voice message".to_string(),
        "document" => match f["name"].as_str().filter(|n| !n.is_empty()) {
            Some(name) => format!("document: {name}"),
            None => "document".to_string(),
        },
        k => k.to_string(),
    }
}

/// A message's `media`: its files (fetched into storage), then what isn't a file in words.
fn media_of(user: &str, m: &Message, at: chrono::DateTime<Utc>) -> Json {
    let mut out: Vec<Json> = Vec::new();
    for f in &m.files {
        let kind = f["kind"].as_str().unwrap_or("document");
        let mut e = media::entry(user, ID, at, kind, &label_of(f), f["mime"].as_str(), f["name"].as_str(), json!({ "line": f }));
        for k in ["size", "seconds", "width", "height"] {
            if let Some(n) = f[k].as_u64().filter(|n| *n > 0) {
                e[k] = json!(n);
            }
        }
        out.push(e);
    }
    out.extend(m.kinds.iter().map(|k| json!(k)));
    Json::Array(out)
}

/// A message's text as an item's body: the words, then each thing attached in brackets.
fn body_of(m: &Message) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !m.text.trim().is_empty() {
        parts.push(m.text.clone());
    }
    parts.extend(m.files.iter().map(|f| format!("[{}]", label_of(f))));
    parts.extend(m.kinds.iter().map(|k| format!("[{k}]")));
    parts.join("\n")
}

fn some(s: &Option<String>) -> Option<String> {
    s.as_ref().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The user's connected account (one: a session holds one account).
async fn connection(st: &State, user: &str) -> anyhow::Result<Option<i32>> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM db_pigeon_connections WHERE connector = $1 AND user_id = $2 AND status <> 'disconnected' ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(ID)
    .bind(user)
    .fetch_optional(&st.pool)
    .await?)
}

/// The account's row, connected (after signing in, and at every reconnect). An account connected
/// by another user stays theirs.
async fn connected(st: &State, user: &str, account: &str, name: &str) -> anyhow::Result<()> {
    let n = sqlx::query(
        "INSERT INTO db_pigeon_connections (user_id, connector, account, status, settings, last_ok_at, last_error)
         VALUES ($4, $1, $2, 'connected', $3, NOW(), NULL)
         ON CONFLICT (connector, account) DO UPDATE
           SET status = 'connected', settings = EXCLUDED.settings, last_ok_at = NOW(), last_error = NULL, updated_at = NOW()
           WHERE db_pigeon_connections.user_id = EXCLUDED.user_id",
    )
    .bind(ID)
    .bind(account)
    .bind(json!({ "name": name }))
    .bind(user)
    .execute(&st.pool)
    .await?
    .rows_affected();
    if n == 0 {
        log::warn!("line: {account} is connected by another user");
    }
    Ok(())
}

async fn note_error(st: &State, user: &str, error: &str) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE db_pigeon_connections SET status = 'error', last_error = $3, updated_at = NOW() WHERE connector = $1 AND user_id = $2 AND status <> 'disconnected'",
    )
    .bind(ID)
    .bind(user)
    .bind(error)
    .execute(&st.pool)
    .await?;
    Ok(())
}

/// One message as an item: its conversation, None when stored already.
async fn store(st: &State, user: &str, connection: Option<i32>, m: &Message, triage: bool) -> anyhow::Result<Option<Uuid>> {
    let name = some(&m.chat_name);
    let at = Utc.timestamp_millis_opt(m.at).single().unwrap_or_else(Utc::now);
    let mut raw = json!({ "id": m.id });
    if let Some(q) = some(&m.reply_to) {
        raw["answers"] = json!({ "id": q });
    }
    let inc = Incoming {
        user_id: user.to_string(),
        connector: ID,
        connection_id: connection,
        thread: m.chat.clone(),
        thread_title: name.clone(),
        external_id: m.id.clone(),
        direction: if m.from_me { Direction::Out } else { Direction::In },
        author: if m.from_me { Author::Me } else { Author::Them },
        sender: Some(m.sender.clone()),
        sender_name: if m.from_me { None } else { some(&m.sender_name) },
        subject: None,
        body: body_of(m),
        media: media_of(user, m, at),
        raw,
        at,
        // a group isn't a person: its conversation has no contact
        counterpart: (!m.group).then(|| (m.chat.clone(), name)),
        window: None,
        triage,
    };
    Ok(items::ingest(&st.pool, &inc, st.cfg.triage_debounce).await?.map(|i| i.conversation_id))
}

/// What the bridge sent (`sent`: its id and time) stored as Pigeon's, as a reply's is: the
/// message's id. `media`: its picture, as the upload stored it; `quoted`: the message it answers.
async fn store_sent(st: &State, user: &str, chat: &str, sent: &Json, body: String, media: Json, quoted: Option<&Quoted>) -> anyhow::Result<String> {
    let id = sent["id"].as_str().unwrap_or_default().to_string();
    let mut raw = json!({ "id": id });
    if let Some(q) = quoted {
        raw["answers"] = q.kept();
    }
    let at = sent["at"].as_i64().and_then(|ms| Utc.timestamp_millis_opt(ms).single()).unwrap_or_else(Utc::now);
    let me = sqlx::query_scalar::<_, String>("SELECT account FROM db_pigeon_connections WHERE connector = $1 AND user_id = $2 AND status = 'connected' LIMIT 1")
        .bind(ID)
        .bind(user)
        .fetch_optional(&st.pool)
        .await?;
    let inc = Incoming {
        user_id: user.to_string(),
        connector: ID,
        connection_id: connection(st, user).await?,
        thread: chat.to_string(),
        thread_title: None,
        external_id: id.clone(),
        direction: Direction::Out,
        author: Author::Pigeon,
        sender: me,
        sender_name: None,
        subject: None,
        body,
        media,
        raw,
        at,
        counterpart: None,
        window: None,
        triage: false,
    };
    items::ingest(&st.pool, &inc, st.cfg.triage_debounce).await?;
    Ok(id)
}

/// One event from pigeon-line, for the user it names.
async fn take_in(st: &State, event: Json) -> anyhow::Result<()> {
    let session = event["user"].as_str().filter(|u| !u.is_empty()).ok_or_else(|| anyhow::anyhow!("an event for nobody"))?;
    let (tenant, user) = super::bridge_user(session).ok_or_else(|| anyhow::anyhow!("an event for {session}, no vault's session"))?;
    if tenant != st.tenant() {
        anyhow::bail!("an event for {tenant}'s session, given to {}", st.tenant());
    }
    let known: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM db_users WHERE id = $1)").bind(user).fetch_one(&st.pool).await?;
    if !known {
        anyhow::bail!("an event for {user}, who isn't a user here");
    }
    match event["type"].as_str().unwrap_or_default() {
        "message" => {
            let m: Message = serde_json::from_value(event["message"].clone())?;
            store(st, user, connection(st, user).await?, &m, true).await?;
        }
        "history" => {
            let msgs: Vec<Message> = serde_json::from_value(event["messages"].clone())?;
            let connection = connection(st, user).await?;
            let mut n = 0;
            for m in &msgs {
                if store(st, user, connection, m, false).await?.is_some() {
                    n += 1;
                }
            }
            log::info!("line: history, {n} new of {}", msgs.len());
        }
        "connected" => {
            let account = event["account"].as_str().unwrap_or_default();
            connected(st, user, account, event["name"].as_str().unwrap_or_default()).await?;
            log::info!("line: {account} connected");
        }
        "logged_out" => {
            let why = event["reason"].as_str().unwrap_or("signed out");
            log::warn!("line: logged out ({why})");
            note_error(st, user, &format!("LINE signed Pigeon out ({why}): connect it again in the Inbox's settings")).await?;
        }
        other => log::debug!("line: event {other:?} left"),
    }
    Ok(())
}

/// A conversation's chat, and whose it is.
async fn chat_of(st: &State, conversation: Uuid) -> anyhow::Result<(String, String)> {
    sqlx::query_as("SELECT external_id, user_id FROM db_pigeon_conversations WHERE id = $1 AND connector = $2")
        .bind(conversation)
        .bind(ID)
        .fetch_optional(&st.pool)
        .await?
        .ok_or_else(|| anyhow::anyhow!("{conversation} is not a LINE conversation"))
}

/// Words in `chat`, answering `quoted`, sent and stored: the message's id.
async fn send_text(st: &State, user: &str, chat: &str, text: &str, quoted: Option<&Quoted>) -> anyhow::Result<String> {
    if text.len() > MAX_TEXT {
        anyhow::bail!("the reply is {} bytes; {MAX_TEXT} at most", text.len());
    }
    let mut message = json!({ "chat": chat, "text": text });
    if let Some(q) = quoted {
        message["reply"] = json!(q.external_id);
    }
    let sent = bridge(st, user, reqwest::Method::POST, "/send", Some(&message)).await?;
    store_sent(st, user, chat, &sent, text.to_string(), json!([]), quoted).await
}

/// The pictures LINE shows as pictures (the bridge sends these).
const PICTURES: [&str; 3] = ["image/jpeg", "image/png", "image/gif"];

/// The user's pictures in `chat`, each its own message: the words first, as their own message,
/// when there are any (a LINE picture carries none); the first message answers `quoted`. Every
/// message's id. One failing after the first is reported, not an error: those sent would go again
/// on a second try.
async fn send_pictures(st: &State, user: &str, chat: &str, words: &str, files: &[&Json], quoted: Option<&Quoted>) -> anyhow::Result<Json> {
    if let Some(f) = files.iter().find(|f| !PICTURES.contains(&f["mime"].as_str().unwrap_or_default())) {
        anyhow::bail!("LINE takes pictures here (JPEG, PNG or GIF), not {}", f["label"].as_str().unwrap_or("this file"));
    }
    let words = words.trim();
    let mut ids: Vec<String> = Vec::new();
    if !words.is_empty() {
        ids.push(send_text(st, user, chat, words, quoted).await?);
    }
    for (i, f) in files.iter().enumerate() {
        let answers = if ids.is_empty() { quoted } else { None };
        match send_picture(st, user, chat, f, answers).await {
            Ok(id) => ids.push(id),
            Err(e) if !ids.is_empty() => {
                log::warn!("line: picture {} of {} to {chat}: {e:#}", i + 1, files.len());
                return Ok(json!({ "sent": true, "to": chat, "message_id": ids[0], "message_ids": ids, "files": format!("{} of {} sent: {e:#}", i, files.len()) }));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(json!({ "sent": true, "to": chat, "message_id": ids[0], "message_ids": ids }))
}

/// One of the user's pictures in `chat`, answering `quoted`, sent through the bridge and stored
/// with it: the message's id.
async fn send_picture(st: &State, user: &str, chat: &str, f: &Json, quoted: Option<&Quoted>) -> anyhow::Result<String> {
    let data = media::bytes(&st.pool, f["key"].as_str().unwrap_or_default()).await?;
    let mime = f["mime"].as_str().unwrap_or("image/jpeg").to_string();
    let name = f["name"].as_str().unwrap_or("image").to_string();
    let mut form = reqwest::multipart::Form::new().text("chat", chat.to_string()).text("name", name.clone());
    if let Some(q) = quoted {
        form = form.text("reply", q.external_id.clone());
    }
    form = form.part("file", reqwest::multipart::Part::bytes(data).file_name(name).mime_str(&mime)?);
    let c = conf(st)?;
    // a picture goes up to LINE's storage first, then the message
    let resp = http()
        .post(session_url(st, c, user, "/send-image"))
        .bearer_auth(&c.secret)
        .multipart(form)
        .timeout(Duration::from_secs(3 * 60))
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("pigeon-line unreachable: {e}"))?;
    let status = resp.status();
    let sent: Json = resp.json().await.unwrap_or(Json::Null);
    if !status.is_success() {
        anyhow::bail!("pigeon-line /send-image: {status} {}", sent["error"].as_str().unwrap_or_default());
    }
    store_sent(st, user, chat, &sent, media::body_with("", f), json!([f]), quoted).await
}

#[async_trait]
impl Connector for Line {
    fn id(&self) -> &'static str {
        ID
    }

    fn title(&self) -> &'static str {
        "LINE"
    }

    fn available(&self, st: &State) -> Result<(), String> {
        st.cfg.line.as_ref().map(|_| ()).ok_or_else(|| "PIGEON_LINE_BRIDGE_URL and PIGEON_LINE_BRIDGE_SECRET are not set".into())
    }

    fn actions(&self) -> Vec<ActionDef> {
        vec![ActionDef {
            name: "send_reply",
            kind: Kind::Reply,
            description: "Reply in this LINE chat, from the user's account (in a group: to the whole group). Plain text; with `files` (the user's uploads: pictures, JPEG, PNG or GIF) each picture is its own message, after the text's (a LINE picture carries no words).",
            params: json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "The reply's text, as the user (plain text); may be empty with files" },
                    "files": { "type": "array", "items": { "type": "object" }, "description": "Pictures the user uploaded, as the upload returned them" },
                },
                "required": ["text"],
            }),
            on_conversation: true,
            agent: true,
        }, ActionDef {
            name: "send_file",
            kind: Kind::Reply,
            description: "Send a picture the user uploaded in the Inbox (JPEG, PNG or GIF), its caption first as a message of its own (a LINE picture carries no words). The user's only.",
            params: json!({
                "type": "object",
                "properties": {
                    "file": { "type": "object", "description": "The uploaded file's entry" },
                    "caption": { "type": "string" },
                },
                "required": ["file"],
            }),
            on_conversation: true,
            agent: false,
        }]
    }

    async fn run(&self, st: &State, user: &str, action: &str, args: &Json, conversation: Option<Uuid>) -> anyhow::Result<Json> {
        if action != "send_reply" && action != "send_file" {
            anyhow::bail!("line has no action '{action}'");
        }
        let conv = conversation.ok_or_else(|| anyhow::anyhow!("needs a conversation"))?;
        let (chat, owner) = chat_of(st, conv).await?;
        if owner != user {
            anyhow::bail!("{conv} is not a LINE conversation");
        }
        let quoted = super::quoted(st, args, conv).await?;
        if action == "send_file" {
            let f = media::own_file(user, args)?;
            return send_pictures(st, user, &chat, args["caption"].as_str().unwrap_or_default(), &[f], quoted.as_ref()).await;
        }
        let files = media::own_files(user, args)?;
        if !files.is_empty() {
            let words = args["text"].as_str().unwrap_or_default();
            return send_pictures(st, user, &chat, words, &files, quoted.as_ref()).await;
        }
        let id = send_text(st, user, &chat, need_str(args, "text")?, quoted.as_ref()).await?;
        Ok(json!({ "sent": true, "to": chat, "message_id": id }))
    }

    fn quotes(&self) -> bool {
        true
    }

    async fn seen(&self, st: &State, conversation: Uuid) -> anyhow::Result<()> {
        let (chat, user) = chat_of(st, conversation).await?;
        // LINE takes the latest message read: theirs, since someone on the user's side last wrote
        let latest: Option<String> = sqlx::query_scalar(
            "SELECT external_id FROM db_pigeon_items
              WHERE conversation_id = $1 AND author = 'them'
                AND at > COALESCE((SELECT MAX(at) FROM db_pigeon_items WHERE conversation_id = $1 AND author <> 'them'), '-infinity')
              ORDER BY at DESC LIMIT 1",
        )
        .bind(conversation)
        .fetch_optional(&st.pool)
        .await?;
        let Some(message) = latest else { return Ok(()) };
        bridge(st, &user, reqwest::Method::POST, "/read", Some(&json!({ "chat": chat, "message": message }))).await?;
        Ok(())
    }

    async fn health(&self, st: &State, user: &str) -> Json {
        if let Err(e) = self.available(st) {
            return json!({ "available": false, "why": e });
        }
        let server = match bridge(st, user, reqwest::Method::GET, "/status", None).await {
            Ok(s) => s,
            Err(e) => json!({ "error": format!("{e:#}") }),
        };
        let rows: Vec<(String, String, Option<chrono::DateTime<Utc>>, Option<String>)> =
            sqlx::query_as("SELECT account, status, last_ok_at, last_error FROM db_pigeon_connections WHERE connector = $1 AND user_id = $2 ORDER BY account")
                .bind(ID)
                .bind(user)
                .fetch_all(&st.pool)
                .await
                .unwrap_or_default();
        let accounts: Vec<Json> =
            rows.into_iter().map(|(account, status, last_ok_at, last_error)| json!({ "account": account, "status": status, "last_ok_at": last_ok_at, "last_error": last_error })).collect();
        json!({ "available": true, "server": server, "accounts": accounts })
    }

    fn connects_by_pairing(&self) -> bool {
        true
    }

    async fn connect_pairing(&self, st: &State, user: &str) -> anyhow::Result<Pairing> {
        let s = bridge(st, user, reqwest::Method::GET, "/pair", None).await?;
        Ok(match s["state"].as_str().unwrap_or_default() {
            "connected" => {
                let account = s["account"].as_str().unwrap_or_default();
                let name = s["name"].as_str().unwrap_or_default();
                connected(st, user, account, name).await?;
                Pairing::Connected(if name.is_empty() { account.to_string() } else { name.to_string() })
            }
            "pairing" => match s["qr_png"].as_str() {
                Some(png) if !png.is_empty() => Pairing::Code {
                    png_base64: png.to_string(),
                    how: "On your phone: open LINE and scan this code (the QR reader on the Home tab's search bar). LINE then shows a PIN here to type on the phone.".into(),
                },
                _ => Pairing::Waiting,
            },
            "pin" => Pairing::Pin {
                code: s["pin"].as_str().unwrap_or_default().to_string(),
                how: "Type this PIN in LINE on your phone.".into(),
            },
            "error" => anyhow::bail!("{}", s["error"].as_str().unwrap_or("signing in to LINE failed")),
            _ => Pairing::Waiting,
        })
    }

    async fn disconnect(&self, st: &State, user: &str, _account: &str) -> anyhow::Result<()> {
        if let Err(e) = bridge(st, user, reqwest::Method::POST, "/logout", None).await {
            log::info!("line: signing {user} out: {e:#}");
        }
        Ok(())
    }

    async fn webhook(&self, st: &AppState, signature: Option<&str>, body: &[u8]) -> anyhow::Result<bool> {
        let c = conf(st)?;
        if !sign::signature_ok(&c.secret, body, signature) {
            return Ok(false);
        }
        let event: Json = serde_json::from_slice(body)?;
        // in order: the server waits for each answer, so this is taken in before answering
        if let Err(e) = take_in(st, event).await {
            log::warn!("line: {e:#}");
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANNA: &str = "u0123456789abcdef0123456789abcdef";

    #[test]
    fn a_person_is_a_line_id() {
        assert!(is_person(ANNA));
        assert!(is_person("UAbcdefghijklmnopqrstuvwxyz_0123456789-ABCDE"), "the gateway's form");
        assert!(!is_person("CAbcdefghijklmnopqrstuvwxyz_0123456789-ABCDE"), "a group, the gateway's form");
        assert!(!is_person("UAbcdefghijklmnopqrstuvwxyz/0123456789-ABCDE"), "not base64url");
        assert!(!is_person("éabc"));
        assert!(!is_person("c0123456789abcdef0123456789abcdef"), "a group");
        assert!(!is_person("u0123"), "too short");
        assert!(!is_person("+393331234567"));
    }

    #[test]
    fn a_message_as_a_body() {
        let m: Message = serde_json::from_value(json!({
            "id": "600001", "chat": ANNA, "text": "look", "at": 0,
            "files": [{ "kind": "image", "mime": "image/jpeg", "oid": "x", "sid": "emi" }, { "kind": "document", "name": "Plan.pdf" }],
            "kinds": ["sticker"]
        }))
        .unwrap();
        assert_eq!(body_of(&m), "look\n[image]\n[document: Plan.pdf]\n[sticker]");
        assert!(!m.from_me && !m.group && m.reply_to.is_none());
        let m: Message = serde_json::from_value(json!({ "id": "1", "chat": ANNA, "at": 0, "files": [{ "kind": "voice" }] })).unwrap();
        assert_eq!(body_of(&m), "[voice message]");
    }

    #[test]
    fn a_file_keeps_how_to_fetch_it() {
        let m: Message = serde_json::from_value(json!({
            "id": "1", "chat": ANNA, "at": 1_796_000_000_000_i64,
            "files": [{ "kind": "video", "mime": "video/mp4", "seconds": 12, "oid": "o1", "sid": "emv", "keys": ["k"] }],
            "kinds": ["location: 13.75000,100.50000"]
        }))
        .unwrap();
        let at = Utc.timestamp_millis_opt(m.at).single().unwrap();
        let media = media_of("u1", &m, at);
        assert_eq!(media[0]["kind"], "video");
        assert_eq!(media[0]["seconds"], 12);
        assert_eq!(media[0]["source"]["line"]["oid"], "o1");
        assert!(media[0]["key"].as_str().unwrap().starts_with("pigeon/u1/media/line/"));
        assert_eq!(media[1], "location: 13.75000,100.50000");
    }
}
