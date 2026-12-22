//! A note's Markdown, read for what the vault keeps beside it: the sections search finds and embeds,
//! and the `[[links]]` it names.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use regex::Regex;
use sha2::{Digest, Sha256};

/// A piece of a note: a section, or part of a long one.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    /// "Garden › Water › Summer": the note's title, then the headings above it.
    pub heading_path: String,
    /// Its heading as the page's link to it (`slug`); none: before the first heading.
    pub anchor: Option<String>,
    pub text: String,
    pub hash: String,
}

/// About 300 to 500 words: long enough to carry its meaning, short enough to point at one place.
const SOFT: usize = 2200;
/// A section with no blank line to cut at (a table, code) is cut at a line past this, in bytes.
const HARD: usize = 6000;

/// A heading's link in its page: `Opening a take!` is `opening-a-take`. The web app makes the same
/// one (`utils/headings.js`).
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().to_lowercase().chars() {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

/// A heading's words as they read: `**Bold** and [a link](url)` is `Bold and a link`.
fn plain(h: &str) -> String {
    static LINK: OnceLock<Regex> = OnceLock::new();
    static WIKI: OnceLock<Regex> = OnceLock::new();
    let h = LINK.get_or_init(|| Regex::new(r"!?\[([^\]]*)\]\([^)]*\)").unwrap()).replace_all(h, "$1");
    let h = WIKI.get_or_init(|| Regex::new(r"\[\[(?:[^\]|]*\|)?([^\]]*)\]\]").unwrap()).replace_all(&h, "$1");
    h.replace(['*', '`', '~'], "").replace("\\", "").trim().to_string()
}

fn heading(line: &str) -> Option<(usize, String)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let t = line.trim_start_matches(' ');
    let level = t.chars().take_while(|c| *c == '#').count();
    (indent < 4 && (1..=6).contains(&level) && t[level..].starts_with([' ', '\t'])).then(|| (level, plain(t[level..].trim().trim_end_matches('#'))))
}

/// The fence a line opens or closes (``` or ~~~, three or more).
fn fence(line: &str) -> Option<(char, usize)> {
    let t = line.trim_start();
    let c = t.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let n = t.chars().take_while(|x| *x == c).count();
    (n >= 3).then_some((c, n))
}

/// Each line with whether it is inside a code block (its fences included).
fn lines(md: &str) -> impl Iterator<Item = (&str, bool)> {
    let mut open: Option<(char, usize)> = None;
    md.lines().map(move |line| match (open, fence(line)) {
        (None, Some(f)) => {
            open = Some(f);
            (line, true)
        }
        (Some((c, n)), Some((c2, n2))) if c == c2 && n2 >= n => {
            open = None;
            (line, true)
        }
        (o, _) => (line, o.is_some()),
    })
}

/// The note's sections: cut at headings (never inside a code block) and, when long, at a blank
/// line. A note always has one, so its title is found whatever it holds.
pub fn sections(title: &str, md: &str) -> Vec<Section> {
    let title = title.trim();
    let mut out: Vec<Section> = Vec::new();
    let mut path: Vec<(usize, String)> = Vec::new();
    let mut buf = String::new();
    // the last heading has had no text of its own yet
    let mut bare = false;

    let push = |text: &str, path: &[(usize, String)], out: &mut Vec<Section>| {
        let heading_path = std::iter::once(title).chain(path.iter().map(|(_, h)| h.as_str())).collect::<Vec<_>>().join(" › ");
        let hash = hex::encode(Sha256::digest(format!("{heading_path}\n{text}")));
        out.push(Section { hash, anchor: path.last().map(|(_, h)| slug(h)).filter(|a| !a.is_empty()), heading_path, text: text.to_string() });
    };

    for (line, code) in lines(md) {
        if let Some((level, h)) = (!code).then(|| heading(line)).flatten() {
            if !buf.trim().is_empty() {
                push(buf.trim(), &path, &mut out);
            } else if bare && path.last().is_some_and(|(l, _)| *l >= level) {
                // a heading with nothing under it, not even another heading
                push(&path.last().unwrap().1.clone(), &path, &mut out);
            }
            buf.clear();
            path.retain(|(l, _)| *l < level);
            path.push((level, h));
            bare = true;
            continue;
        }
        if (buf.len() >= SOFT && !code && line.trim().is_empty()) || buf.len() >= HARD {
            push(buf.trim(), &path, &mut out);
            buf.clear();
            bare = false;
        }
        // one endless line (a minified file, base64) goes in pieces too
        let mut rest = line;
        while rest.len() > HARD {
            let cut = (0..=HARD).rev().find(|i| rest.is_char_boundary(*i)).unwrap_or(0);
            push(&rest[..cut], &path, &mut out);
            bare = false;
            rest = &rest[cut..];
        }
        buf.push_str(rest);
        buf.push('\n');
    }
    if !buf.trim().is_empty() {
        push(buf.trim(), &path, &mut out);
    } else if bare {
        push(&path.last().unwrap().1.clone(), &path, &mut out);
    }
    if out.is_empty() {
        push(title, &[], &mut out);
    }
    out
}

/// The section under a heading, the ones below it included, as it is in the note. The heading by its
/// words or its anchor, case aside.
pub fn under_heading(md: &str, which: &str) -> Option<String> {
    let want = slug(which);
    let mut level = 0;
    let mut out = String::new();
    for (line, code) in lines(md) {
        if let Some((l, h)) = (!code).then(|| heading(line)).flatten() {
            if level > 0 && l <= level {
                break;
            }
            if level == 0 && slug(&h) == want {
                level = l;
            }
        }
        if level > 0 {
            out.push_str(line);
            out.push('\n');
        }
    }
    (level > 0).then(|| out.trim_end().to_string())
}

/// The titles a note links to with `[[Title]]` or `[[Title|shown text]]`, each once (case aside), in
/// any order; not the ones shown in code.
pub fn links(md: &str) -> Vec<String> {
    static LINK: OnceLock<Regex> = OnceLock::new();
    static CODE: OnceLock<Regex> = OnceLock::new();
    let link = LINK.get_or_init(|| Regex::new(r"\[\[([^\[\]|\n]{1,500}?)\\?(?:\|[^\]\n]*)?\]\]").unwrap());
    let code_span = CODE.get_or_init(|| Regex::new(r"`+[^`\n]*`+").unwrap());
    let mut seen = BTreeMap::new();
    for (line, code) in lines(md) {
        if code || !line.contains("[[") {
            continue;
        }
        for c in link.captures_iter(&code_span.replace_all(line, " ")) {
            let t = c[1].trim();
            if !t.is_empty() {
                seen.entry(t.to_lowercase()).or_insert_with(|| t.to_string());
            }
        }
    }
    seen.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_follow_headings_not_code() {
        let md = "Intro line.\n\n## Shortcuts\nTab plays.\n\n```\n## not a heading\n```\n### **Splitting** [it](x)\nCtrl+S splits.\n## Files\nThe PDF.";
        let s = sections("The editor", md);
        let paths: Vec<&str> = s.iter().map(|s| s.heading_path.as_str()).collect();
        assert_eq!(paths, ["The editor", "The editor › Shortcuts", "The editor › Shortcuts › Splitting it", "The editor › Files"]);
        assert!(s[1].text.contains("## not a heading"));
        assert_eq!((s[0].anchor.as_deref(), s[2].anchor.as_deref()), (None, Some("splitting-it")));
    }

    #[test]
    fn nothing_is_left_out() {
        // an empty note is its title; a heading with nothing under it is itself; one that only holds
        // another heading is in that one's path
        assert_eq!(sections("Empty", " \n")[0].text, "Empty");
        let s = sections("N", "# A\n## B\ntext\n## C\n# D");
        assert_eq!(s.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["text", "C", "D"]);
        assert_eq!(s[1].heading_path, "N › A › C");
    }

    #[test]
    fn long_ones_are_cut() {
        let md = format!("# T\n{}", "Some words here.\n\n".repeat(400));
        let s = sections("N", &md);
        assert!(s.len() > 2 && s.iter().all(|s| s.text.len() < HARD && s.anchor.as_deref() == Some("t")));
        let line = "à".repeat(10_000);
        let s = sections("N", &line);
        assert_eq!(s.iter().map(|s| s.text.chars().count()).sum::<usize>(), 10_000);
    }

    #[test]
    fn one_section_by_its_heading() {
        let md = "x\n# A\na\n## Water now\nw\n### Deep\nd\n## Sun\ns";
        assert_eq!(under_heading(md, "water NOW").as_deref(), Some("## Water now\nw\n### Deep\nd"));
        assert_eq!(under_heading(md, "nope"), None);
    }

    #[test]
    fn links_are_found_once() {
        assert_eq!(links("See [[The editor]] and [[Keys|the keys]], [[the EDITOR]] again."), ["Keys", "The editor"]);
        // in a table the pipe is escaped: the backslash isn't the title's
        assert_eq!(links("| a | [[Runbook 7\\|the runbook]] |"), ["Runbook 7"]);
        assert!(links("`[[not]]`\n```\n[[nor this]]\n```").is_empty());
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("  Opening a take! "), "opening-a-take");
        assert_eq!(slug("Città (TH)"), "città-th");
    }
}
