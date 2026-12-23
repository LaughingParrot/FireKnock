//! Reports and feedback for the project's issue page on GitHub. This only writes
//! the text and the link: the user reads both and submits them from their own
//! account, so the app needs no access of its own. Issues are public, so names,
//! addresses and accounts are taken out.
use crate::config::{Check, Config};
use crate::crash::{self, Crash, FOLDER};
use crate::log;
use crate::store::{read, replace};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use url::{Url, form_urlencoded};

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const FILE: &str = "reports.json";
/// GitHub refuses links much longer than this.
const LONGEST_LINK: usize = 7000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    /// Opened on GitHub. The app can't know whether the user submitted it.
    Opened,
    Declined,
}

/// What the user decided about each cause. Kept in `reports.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Decisions {
    causes: BTreeMap<String, (Decision, String)>,
    /// The newest crash there was a notification about.
    told: u64,
}

fn load(folder: &Path) -> Decisions {
    read(&folder.join(FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(folder: &Path, d: &Decisions) -> Result<(), String> {
    replace(&folder.join(FILE), &serde_json::to_string_pretty(d).map_err(|e| e.to_string())?)
}

/// The newest crash of each cause the user hasn't decided about. A cause that
/// comes back in a newer version counts again.
pub fn pending(folder: &Path) -> Vec<Crash> {
    let decided = load(folder).causes;
    let mut seen = Vec::new();
    let mut fresh = |c: &Crash| {
        let s = c.signature();
        let new = !seen.contains(&s) && decided.get(&s).is_none_or(|(_, version)| *version != c.version);
        seen.push(s);
        new
    };
    crash::all(folder).into_iter().filter(|c| fresh(c)).collect()
}

pub fn decide(folder: &Path, crash: &Crash, decision: Decision) -> Result<(), String> {
    let mut d = load(folder);
    d.causes.insert(crash.signature(), (decision, crash.version.clone()));
    save(folder, &d)
}

/// The newest pending crash, if there was no notification about it yet.
pub fn untold(folder: &Path) -> Option<Crash> {
    let newest = pending(folder).into_iter().next()?;
    let mut d = load(folder);
    if newest.time <= d.told {
        return None;
    }
    d.told = newest.time;
    let _ = save(folder, &d);
    Some(newest)
}

/// When crash files or decisions last changed, to avoid reading every file again
/// and again.
pub fn changed_at(folder: &Path) -> [Option<std::time::SystemTime>; 2] {
    [FOLDER, FILE].map(|name| std::fs::metadata(folder.join(name)).and_then(|m| m.modified()).ok())
}

/// Such as `The background program closed unexpectedly`.
pub fn headline(c: &Crash) -> String {
    let who = if c.program == "window" { "The window" } else { "Automatic login" };
    match c.kind.as_str() {
        "freeze" => format!("{who} stopped responding"),
        "problem" => "Something didn't work as it should".into(),
        _ => format!("{who} closed unexpectedly"),
    }
}

/// A title and text the user can edit.
pub fn draft(c: &Crash, config: &Config) -> (String, String) {
    let short = |t: &str, n: usize| {
        if t.chars().count() > n { t.chars().take(n).collect::<String>() + "…" } else { t.to_string() }
    };
    let title =
        clean(&format!("{}: {}", if c.kind == "problem" { "Problem" } else { "Crash" }, short(&c.message, 90)), config);
    let mut facts = vec![
        ("App version", c.version.clone()),
        ("System", c.system.clone()),
        ("Program", c.program.clone()),
        ("Kind", c.kind.clone()),
        ("Time", log::stamp(c.time)),
        ("Message", c.message.clone()),
    ];
    facts.extend([("Place", c.place.clone()), ("Doing", c.doing.clone()), ("Thread", c.thread.clone())]);
    let facts: Vec<_> = facts.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("- {k}: {v}")).collect();
    let trace: Vec<_> =
        c.trace.lines().filter(|l| !l.trim().is_empty()).take(30).map(|l| short(l.trim_end(), 160)).collect();
    let log: Vec<_> = c.log.lines().collect();
    // Shorten what matters least until the link is short enough.
    for (frames, lines) in [(30, 25), (20, 15), (12, 10), (6, 5), (0, 0)] {
        let mut text = format!(
            "**What happened**\n{}.\n\n**What I was doing**\n\n\n**Details**\n{}\n",
            headline(c),
            facts.join("\n")
        );
        for (name, part) in [
            ("Trace", &trace[..frames.min(trace.len())]),
            ("Log", &log.iter().map(|l| short(l, 200)).collect::<Vec<_>>()[log.len().saturating_sub(lines)..]),
        ] {
            if !part.is_empty() {
                text += &format!("\n**{name}**\n```\n{}\n```\n", part.join("\n"));
            }
        }
        let text = clean(&text, config);
        if frames == 0 || link(&title, &text).len() <= LONGEST_LINK {
            return (title, text);
        }
    }
    unreachable!("the last round always returns")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feedback {
    Idea,
    Bug,
    Contribute,
}

/// The issue for something the user wrote.
pub fn feedback(kind: Feedback, title: &str, text: &str, details: bool) -> (String, String) {
    let word = match kind {
        Feedback::Idea => "Idea",
        Feedback::Bug => "Bug",
        Feedback::Contribute => "Contribution",
    };
    let mut text = text.trim().to_string();
    if details {
        text +=
            &format!("\n\n**Details**\n- App version: {}\n- System: {}\n", env!("CARGO_PKG_VERSION"), crash::system());
    }
    (format!("{word}: {}", title.trim()), text)
}

fn link(title: &str, text: &str) -> String {
    let query =
        form_urlencoded::Serializer::new(String::new()).append_pair("title", title).append_pair("body", text).finish();
    format!("{REPOSITORY}/issues/new?{query}")
}

/// The page that opens in the browser, and whether the text had to be cut.
pub fn issue_link(title: &str, text: &str) -> (String, bool) {
    let title: String = title.trim().chars().take(200).collect();
    let full = link(&title, text);
    if full.len() <= LONGEST_LINK {
        return (full, false);
    }
    const NOTE: &str = "\n\n(Shortened. The full text is in your clipboard, so you can paste it over this.)";
    // The longest beginning that fits. An open code block would swallow the note.
    let ends: Vec<_> = text.char_indices().map(|(i, _)| i).collect();
    let cut = |i: usize| {
        let start = &text[..ends[i]];
        let close = if start.matches("```").count() % 2 == 1 { "\n```" } else { "" };
        link(&title, &format!("{start}{close}{NOTE}"))
    };
    let (mut low, mut high) = (0, ends.len() - 1);
    while low < high {
        let middle = (low + high).div_ceil(2);
        if cut(middle).len() <= LONGEST_LINK { low = middle } else { high = middle - 1 }
    }
    (cut(low), true)
}

/// Replaces `word` where it isn't part of a longer one.
fn replace_word(text: &str, word: &str, with: &str) -> String {
    if word.is_empty() {
        return text.into();
    }
    let part = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let (mut out, mut rest) = (String::new(), text);
    while let Some(i) = rest.find(word) {
        let (before, after) = (&rest[..i], &rest[i + word.len()..]);
        let last = before.chars().next_back().or_else(|| out.chars().next_back());
        let whole = !part(last) && !part(after.chars().next());
        out += before;
        out += if whole { with } else { word };
        rest = after;
    }
    out + rest
}

/// Takes out who and where the user is.
pub fn clean(text: &str, config: &Config) -> String {
    let mut text = crate::portal::redact(text, &[]);
    let mut words = Vec::new();
    for p in &config.profiles {
        words.push((p.portal.clone(), "[portal]"));
        words.extend(Url::parse(&p.portal).ok().and_then(|u| u.host_str().map(|h| (h.to_string(), "[portal]"))));
        words.extend([(p.name.clone(), "[network]"), (p.username.clone(), "[username]")]);
        words.extend(p.adapter.clone().map(|a| (a, "[adapter]")));
    }
    // Longer ones first, because one can contain another.
    words.sort_by_key(|(w, _)| std::cmp::Reverse(w.len()));
    for (word, with) in &words {
        text = replace_word(&text, word, with);
    }
    // Other pages, except the well-known check website.
    let known = Url::parse(&Check::default().url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    let (mut out, mut rest) = (String::new(), text.as_str());
    while let Some(i) = rest.find("://") {
        let (before, after) = rest.split_at(i + 3);
        let end = after.find(|c: char| !(c.is_alphanumeric() || ".:-_@[]%".contains(c))).unwrap_or(after.len());
        let host = &after[..end];
        out += before;
        out += if host == known || host.starts_with("[portal") { host } else { "[address]" };
        rest = &after[end..];
    }
    out += rest;
    // The user's folder, which often has their name.
    for start in ["/Users/", "\\Users\\", "/home/"] {
        let (mut next, mut rest) = (String::new(), out.as_str());
        while let Some(i) = rest.find(start) {
            let (before, after) = rest.split_at(i + start.len());
            let end = after.find(['/', '\\', '\n', '"']).unwrap_or(after.len());
            next = next + before + "[user]";
            rest = &after[end..];
        }
        out = next + rest;
    }
    // Addresses and hardware addresses. A version has too few parts to match.
    let inside = |c: char| c.is_ascii_hexdigit() || c == '.' || c == ':' || c == '-';
    let (mut done, mut rest) = (String::new(), out.as_str());
    while let Some(i) = rest.find(inside) {
        let end = rest[i..].find(|c| !inside(c)).map_or(rest.len(), |e| i + e);
        let run = &rest[i..end];
        let core = run.trim_matches(['.', ':', '-']);
        done += &rest[..i];
        done += &if is_address(core) { run.replacen(core, "[address]", 1) } else { run.to_string() };
        rest = &rest[end..];
    }
    done + rest
}

fn is_address(text: &str) -> bool {
    let without_port = text.rsplit_once(':').map_or(text, |(a, _)| a);
    let hardware = [':', '-'].iter().any(|by| text.split(*by).count() == 6 && text.split(*by).all(|p| p.len() == 2));
    let v4 = |t: &str| t.parse::<std::net::Ipv4Addr>().is_ok_and(|a| !a.is_unspecified() && !a.is_loopback());
    let v6 = text.contains("::") && text.contains(|c: char| c.is_ascii_digit()) || text.matches(':').count() == 7;
    hardware
        || v4(text)
        || v4(without_port)
        || (v6 && text.parse::<std::net::Ipv6Addr>().is_ok_and(|a| !a.is_loopback()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Profile;

    fn config() -> Config {
        let mut p = Profile::new("BITS Pilani", "https://fw.bits-pilani.ac.in:8090", "f2023");
        p.adapter = Some("Wi-Fi 2".into());
        Config { profiles: vec![p, Profile::new("Home", "https://192.168.1.1:1003", "me")], ..Config::default() }
    }

    fn sample(message: &str, time: u64) -> Crash {
        Crash {
            kind: "panic".into(),
            time,
            program: "watcher".into(),
            version: "0.1.0".into(),
            system: "Windows 11".into(),
            message: message.into(),
            place: format!("a.rs:{message}"),
            ..Crash::default()
        }
    }

    #[test]
    fn a_report_does_not_say_who_or_where_you_are() {
        let text = "BITS Pilani rejected f2023 at https://fw.bits-pilani.ac.in:8090/fgtauth?0e05, fw.bits-pilani.ac.in, 172.24.3.254:8090 and fe80::1cd2, on Wi-Fi 2 (a4:83:e7:01:02:ff). \
            C:\\Users\\Rushil\\.cargo\\x.rs /home/rushil/x /Users/rushil/y https://other.example.edu:1003/x http://connectivitycheck.gstatic.com/generate_204 some message for me, home and Home";
        let out = clean(text, &config());
        for secret in
            ["BITS", "f2023", "pilani", "0e05", "172.24", "fe80", "Wi-Fi 2", "a4:83", "ushil", "other.example"]
        {
            assert!(!out.contains(secret), "{secret} is in {out}");
        }
        for kept in ["connectivitycheck.gstatic.com", "some message for [username], home and [network]", ".cargo\\x.rs"]
        {
            assert!(out.contains(kept), "{kept} isn't in {out}");
        }
    }

    #[test]
    fn useful_numbers_stay() {
        let text = "2026-12-23T10:57:03Z version 0.1.0, build 26300, crates/core/src/http.rs:12:5, std::fs::read 0x7ff6a1b2c3d4 a::b 127.0.0.1:9 é?";
        assert_eq!(clean(text, &config()), text);
    }

    #[test]
    fn one_question_for_each_cause() {
        let folder = tempfile::tempdir().unwrap();
        let f = folder.path();
        assert!(pending(f).is_empty() && untold(f).is_none());
        for (m, t) in [("a", 10), ("b", 20), ("a", 30)] {
            crash::save(f, sample(m, t));
        }
        let list = pending(f);
        assert_eq!(list.iter().map(|c| (c.message.as_str(), c.time)).collect::<Vec<_>>(), [("a", 30), ("b", 20)]);
        assert_eq!(untold(f).unwrap().time, 30);
        assert!(untold(f).is_none(), "told twice");
        decide(f, &list[0], Decision::Declined).unwrap();
        crash::save(f, sample("a", 40));
        assert_eq!(pending(f).len(), 1, "asked again after a refusal");
        // A crash that comes back in another version is worth a new report.
        let mut other = list[0].clone();
        other.version = "9.9.9".into();
        decide(f, &other, Decision::Opened).unwrap();
        assert_eq!(pending(f).len(), 2);
        std::fs::write(f.join(FILE), "{").unwrap();
        assert_eq!(pending(f).len(), 2);
    }

    #[test]
    fn a_draft_always_fits_in_a_link() {
        let long = Crash {
            trace: format!("{}\n", "ü".repeat(500)).repeat(100),
            log: format!("{}\n", "%&=?#".repeat(80)).repeat(100),
            ..sample(&"\u{1F600}".repeat(5000), 5)
        };
        for c in [sample("oops", 5), long, Crash::default()] {
            let (title, text) = draft(&c, &config());
            let (link, _) = issue_link(&title, &text);
            assert!(link.len() <= LONGEST_LINK, "{}", link.len());
            let url = Url::parse(&link).unwrap();
            assert_eq!(
                (url.host_str(), url.path()),
                (Some("github.com"), "/LaughingParrot/fortinet-auto-wifi-login/issues/new")
            );
        }
        let (title, text) = draft(&sample("oops", 5), &config());
        let (link, cut) = issue_link(&title, &text);
        let fields: BTreeMap<_, _> = Url::parse(&link).unwrap().query_pairs().into_owned().collect();
        assert_eq!((fields["title"].as_str(), &fields["body"], cut), ("Crash: oops", &text, false));
        assert!(text.contains("closed unexpectedly") && text.contains("Windows 11"));
    }

    #[test]
    fn a_long_text_is_cut_and_says_so() {
        for text in ["é".repeat(9000), format!("a\n```\n{}\n```", "x\n".repeat(9000))] {
            let (link, cut) = issue_link("T", &text);
            assert!(cut && link.len() <= LONGEST_LINK && link.len() > LONGEST_LINK - 100, "{}", link.len());
            let body = Url::parse(&link).unwrap().query_pairs().find(|(k, _)| k == "body").unwrap().1.into_owned();
            assert!(body.contains("full text is in your clipboard") && body.matches("```").count() % 2 == 0);
        }
    }

    #[test]
    fn feedback_says_what_it_is() {
        let (title, text) = feedback(Feedback::Idea, " Dark icons ", "please ", false);
        assert_eq!((title.as_str(), text.as_str()), ("Idea: Dark icons", "please"));
        assert!(feedback(Feedback::Bug, "x", "y", true).1.contains("App version"));
    }
}
