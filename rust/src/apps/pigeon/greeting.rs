//! A greeting opens a chat, it doesn't start every reply. A chat is going when someone on the
//! user's side wrote there lately (`going`): Pigeon's reply then starts with the answer, as the
//! user's own replies do, and a greeting the model put in front anyway is taken off (`strip`).
//! Email keeps its "Hi Oliver," whatever: it's how an email starts.

use chrono::{Duration, Utc};

use crate::apps::pigeon::conversations::{self, Conversation};
use crate::apps::pigeon::state::State;

/// How long after the user's side last wrote a chat is still going.
pub const GOING_HOURS: i64 = 3;

/// Since when the user's side (the user, an assistant, Pigeon) last wrote in this chat, when that
/// was under [`GOING_HOURS`] ago; None: the chat isn't going (or it's email).
pub async fn going(st: &State, conv: &Conversation) -> Option<Duration> {
    if conv.connector == "gmail" {
        return None;
    }
    let items = conversations::recent_items(&st.pool, conv.id, 20).await.ok()?;
    let last = items.iter().filter(|i| i.direction == "out").map(|i| i.at).max()?;
    let since = Utc::now() - last;
    (since < Duration::hours(GOING_HOURS)).then_some(since.max(Duration::zero()))
}

/// "5 minutes", "2 hours": how long ago, for the model.
pub fn ago(d: Duration) -> String {
    match d.num_minutes() {
        m if m < 2 => "a minute".into(),
        m if m < 90 => format!("{m} minutes"),
        m => format!("{} hours", (m + 30) / 60),
    }
}

/// A greeting word, its letters run together ("Hellooo" is "helo", "Hiii" "hi").
const WORDS: &[&str] = &["helo", "hi", "hey", "heya", "hiya", "yo", "ciao", "hola", "halo", "salut", "bonjour", "ehi", "buongiorno", "buonasera"];
/// Greetings that are more than a word, or have no spaces to end a word, as written.
const LEADS: &[&str] = &["good morning", "good afternoon", "good evening", "สวัสดีครับ", "สวัสดีค่ะ", "สวัสดีคะ", "สวัสดี"];

/// The reply without the greeting it starts with ("Hellooo thanks Oliver!!" is "Thanks Oliver!!"),
/// and the name right after it ("Hi Oliver! See you" is "See you"). A reply that is only a
/// greeting stays as it is.
pub fn strip(text: &str, name: Option<&str>) -> String {
    let t = text.trim_start();
    let Some(rest) = after_greeting(t) else { return text.to_string() };
    let mut rest = skip_marks(rest);
    if let Some(n) = name.and_then(|n| n.split_whitespace().next()).filter(|n| !n.is_empty()) {
        if let Some(r) = cut_word(rest, n) {
            rest = skip_marks(r);
        }
    }
    if !rest.chars().any(char::is_alphanumeric) {
        return text.to_string();
    }
    let mut c = rest.chars();
    match c.next() {
        Some(f) if f.is_lowercase() => f.to_uppercase().chain(c).collect(),
        _ => rest.to_string(),
    }
}

/// What follows the greeting `t` starts with, if it starts with one.
fn after_greeting(t: &str) -> Option<&str> {
    let lower = t.to_lowercase();
    for lead in LEADS {
        if lower.starts_with(lead) && lower.len() == t.len() {
            let rest = &t[lead.len()..];
            if !rest.starts_with(char::is_alphabetic) || !lead.is_ascii() {
                return Some(rest);
            }
        }
    }
    let end = t.find(|c: char| !c.is_alphabetic()).unwrap_or(t.len());
    let word = &t[..end];
    let mut squeezed: Vec<char> = word.to_lowercase().chars().collect();
    squeezed.dedup();
    let squeezed: String = squeezed.into_iter().collect();
    (!word.is_empty() && WORDS.contains(&squeezed.as_str())).then(|| &t[end..])
}

/// `t` past `word` (any case), when it starts with it as a whole word.
fn cut_word<'a>(t: &'a str, word: &str) -> Option<&'a str> {
    let n = word.len();
    let head = t.get(..n)?;
    let rest = &t[n..];
    (head.eq_ignore_ascii_case(word) && !rest.starts_with(char::is_alphanumeric)).then_some(rest)
}

/// Past the spaces, punctuation and waves after a greeting ("!!! ", ", ", " 👋 ").
fn skip_marks(t: &str) -> &str {
    t.trim_start_matches(|c: char| c.is_whitespace() || "!,.~:;-–—".contains(c) || c == '👋')
}

#[cfg(test)]
mod tests {
    use super::strip;

    #[test]
    fn takes_the_greeting_off() {
        for (text, out) in [
            ("Hellooo thanks Oliver!! See you next week 💪", "Thanks Oliver!! See you next week 💪"),
            ("Hellooo yes!! almost there 💪", "Yes!! almost there 💪"),
            ("Hi Oliver! See you there at nine!", "See you there at nine!"),
            ("Heyyy, can do 2pm", "Can do 2pm"),
            ("Ciao Oliver, arrivo alle 8", "Arrivo alle 8"),
            ("Good morning! On my way", "On my way"),
            ("hiii 👋 just landed", "Just landed"),
            ("สวัสดีครับ พรุ่งนี้ได้ครับ", "พรุ่งนี้ได้ครับ"),
        ] {
            assert_eq!(strip(text, Some("Oliver Grant")), out, "{text}");
        }
    }

    #[test]
    fn leaves_the_rest() {
        for text in [
            "Hellooo!!",
            "Hiii Oliver!",
            "History is fun",
            "Yes see you next week",
            "Holding on, 2 min",
            "Hey",
            "Oliver, can you send it?",
        ] {
            assert_eq!(strip(text, Some("Oliver")), text, "{text}");
        }
    }
}
