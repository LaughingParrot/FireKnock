//! Turns settings and state into what the window shows, and back.
use crate::{NetworkForm, SettingsForm, StatusView};
use fortinet_core::config::{Config, Profile};
use fortinet_core::store::{State, duration};
use slint::SharedString;
use std::collections::BTreeMap;

fn number<T: std::str::FromStr>(text: &str, name: &str) -> Result<T, String> {
    text.trim().parse().map_err(|_| format!("{name} must be a whole number."))
}

fn optional(text: &str) -> Option<String> {
    Some(text.trim().to_string()).filter(|t| !t.is_empty())
}

pub fn settings(c: &Config) -> SettingsForm {
    let list: Vec<_> = c.timing.retry_seconds.iter().map(u64::to_string).collect();
    SettingsForm {
        check_url: c.check.url.as_str().into(),
        check_status: c.check.status.to_string().into(),
        check_text: c.check.text.clone().unwrap_or_default().into(),
        check_seconds: c.timing.check_seconds.to_string().into(),
        near_seconds: c.timing.near_expiry_seconds.to_string().into(),
        timeout: c.timing.timeout_seconds.to_string().into(),
        retry: list.join(", ").into(),
        rejected: c.stop_after_rejected.to_string().into(),
        unexpected: c.stop_after_unexpected.to_string().into(),
        notifications: c.notifications,
    }
}

/// Changes `c` only if every value is valid.
pub fn apply_settings(c: &mut Config, f: &SettingsForm) -> Result<(), String> {
    let mut new = c.clone();
    new.check.url = f.check_url.trim().into();
    new.check.status = number(&f.check_status, "Expected status code")?;
    new.check.text = optional(&f.check_text);
    new.timing.check_seconds = number(&f.check_seconds, "Seconds between checks")?;
    new.timing.near_expiry_seconds = number(&f.near_seconds, "Seconds between checks near expiry")?;
    new.timing.timeout_seconds = number(&f.timeout, "Request timeout")?;
    new.timing.retry_seconds = f.retry.split(',').map(|n| number(n, "Each wait")).collect::<Result<_, _>>()?;
    new.stop_after_rejected = number(&f.rejected, "Rejected logins before stopping")?;
    new.stop_after_unexpected = number(&f.unexpected, "Unknown pages before stopping")?;
    new.notifications = f.notifications;
    new.validate()?;
    *c = new;
    Ok(())
}

pub fn network(p: &Profile) -> NetworkForm {
    let text = |o: &Option<String>| SharedString::from(o.as_deref().unwrap_or_default());
    let extra: Vec<_> = p.extra_fields.iter().map(|(k, v)| format!("{k}={v}")).collect();
    NetworkForm {
        original: p.name.as_str().into(),
        name: p.name.as_str().into(),
        portal: p.portal.as_str().into(),
        username: p.username.as_str().into(),
        login_path: p.login_path.as_str().into(),
        session: p.session_minutes.to_string().into(),
        keepalive: p.keepalive_minutes.to_string().into(),
        certificate: text(&p.certificate),
        allow_http: p.allow_http,
        adapter: text(&p.adapter),
        user_field: text(&p.user_field),
        password_field: text(&p.password_field),
        extra: extra.join("; ").into(),
    }
}

/// Changes `c` only if every value is valid. Returns the old and new profile.
pub fn apply_network(c: &mut Config, f: &NetworkForm) -> Result<(Profile, Profile), String> {
    let mut extra_fields = BTreeMap::new();
    for pair in f.extra.split(';').filter(|p| !p.trim().is_empty()) {
        let (k, v) = pair.split_once('=').ok_or("Write extra form fields as name=value, separated by semicolons.")?;
        extra_fields.insert(k.trim().to_string(), v.trim().to_string());
    }
    let mut new = c.clone();
    let p = new.profiles.iter_mut().find(|p| p.name == f.original.as_str()).ok_or("This network was removed.")?;
    let old = p.clone();
    p.name = f.name.trim().into();
    p.portal = f.portal.trim().into();
    p.username = f.username.trim().into();
    p.login_path = f.login_path.trim().into();
    p.session_minutes = number(&f.session, "Session length")?;
    p.keepalive_minutes = number(&f.keepalive, "Minutes between keepalives")?;
    p.certificate = optional(&f.certificate);
    // An approval belongs to one portal, so it doesn't follow a changed address.
    if p.portal != old.portal && p.certificate == old.certificate {
        p.certificate = None;
    }
    p.allow_http = f.allow_http;
    p.adapter = optional(&f.adapter);
    p.user_field = optional(&f.user_field);
    p.password_field = optional(&f.password_field);
    p.extra_fields = extra_fields;
    let changed = p.clone();
    new.validate()?;
    *c = new;
    Ok((old, changed))
}

fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), letters.as_str().trim_end_matches('.')),
        None => String::new(),
    }
}

/// Accepts an address with or without `https://` and drops any path.
pub fn portal_address(text: &str) -> Result<url::Url, String> {
    let text = text.trim();
    let full = if text.contains("://") { text.to_string() } else { format!("https://{text}") };
    let url = url::Url::parse(&full).ok().filter(|u| u.host_str().is_some() && matches!(u.scheme(), "http" | "https"));
    let url = url.ok_or("That isn't a valid address. Try something like https://fw.example.edu:1003.")?;
    url::Url::parse(&url.origin().ascii_serialization()).map_err(|e| e.to_string())
}

pub fn status(c: &Config, state: Option<&State>, running: bool, paused: bool, now: u64) -> StatusView {
    let empty = State::default();
    let s = state.filter(|_| running).unwrap_or(&empty);
    let profile = s.profile.as_deref().and_then(|n| c.profile(n)).or_else(|| c.profiles.iter().find(|p| p.enabled));
    let mut v = StatusView {
        network: profile.map_or("No network", |p| &p.name).into(),
        portal: profile.map_or("None", |p| p.portal.split("://").last().unwrap_or(&p.portal)).into(),
        internet: "Unknown".into(),
        left: -1.0,
        running,
        paused,
        ..Default::default()
    };
    let mut say = |line: &str, big: &str, caption: &str| (v.line, v.big, v.caption) = (line.into(), big.into(), caption.into());
    if !running {
        say("Automatic login is off", "Off", "Start automatic login to stay connected.");
        return v;
    }
    if paused {
        say("Paused", "Paused", "You won't be logged in until you resume.");
        return v;
    }
    match s.status.as_str() {
        "online" => {
            match (s.expires_at, s.logged_in_at) {
                (Some(e), Some(start)) if e > now => {
                    say("Online", &duration((e - now).max(60)), "until the next login is expected");
                    v.left = (e - now) as f32 / (e - start).max(1) as f32;
                }
                _ => say("Online", "Online", "The next login time isn't known yet."),
            }
            v.internet = "Working".into();
        }
        "" => say("Starting", "Starting", "Checking your connection."),
        "offline" => {
            say("Offline", "Offline", "Trying again by itself.");
            v.internet = "Not working".into();
        }
        status => {
            say("Needs your attention", "Stopped", "");
            v.internet = "Waiting for login".into();
            let detail = sentence(&s.detail);
            let (title, text) = match status {
                "rejected" => ("The portal rejected your login", "Trying has stopped, to lower the risk of locking your account."),
                "needs password" => ("Enter your password", detail.as_str()),
                "certificate" => ("The portal's certificate isn't trusted", "Nothing was sent. If it changed, add the network again to look at the new certificate and approve it."),
                "unknown portal" => ("New login page found", "This page isn't in your networks, so nothing was sent."),
                _ => ("Can't log in to this portal", detail.as_str()),
            };
            v.problem = title.into();
            v.problem_text = text.into();
            v.needs_password = matches!(status, "rejected" | "needs password");
            if status == "unknown portal" {
                v.network = s.detail.as_str().into();
            }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        let mut p = Profile::new("Hostel", "https://192.168.1.1:1003", "me");
        p.extra_fields.insert("zone".into(), "b=c".into());
        p.certificate = Some("a".repeat(64));
        Config { profiles: vec![p], ..Config::default() }
    }

    #[test]
    fn saving_an_untouched_form_changes_nothing() {
        let mut c = config();
        let (s, n) = (settings(&c), network(&c.profiles[0]));
        apply_settings(&mut c, &s).unwrap();
        apply_network(&mut c, &n).unwrap();
        assert_eq!(c, config());
    }

    #[test]
    fn a_bad_value_changes_nothing() {
        let mut c = config();
        let bad = SettingsForm { check_seconds: "soon".into(), rejected: "3".into(), ..settings(&c) };
        assert!(apply_settings(&mut c, &bad).unwrap_err().contains("Seconds between checks"));
        let bad = NetworkForm { portal: "ftp://x".into(), name: "New".into(), ..network(&c.profiles[0]) };
        assert!(apply_network(&mut c, &bad).is_err());
        assert_eq!(c, config());
    }

    #[test]
    fn a_new_address_drops_the_old_approval() {
        let mut c = config();
        let f = NetworkForm { portal: "https://192.168.1.2:1003".into(), ..network(&c.profiles[0]) };
        assert_eq!(apply_network(&mut c, &f).unwrap().1.certificate, None);
    }

    #[test]
    fn understands_typed_addresses() {
        for (typed, want) in [("fw.example.edu:1003", "https://fw.example.edu:1003/"), (" https://fw.example.edu/login?x ", "https://fw.example.edu/"), ("http://10.0.0.1:1000/fgtauth?1", "http://10.0.0.1:1000/")] {
            assert_eq!(portal_address(typed).unwrap().as_str(), want);
        }
        for typed in ["", "https://", "ftp://x", "a b"] {
            assert!(portal_address(typed).is_err(), "{typed}");
        }
    }

    #[test]
    fn shows_the_time_left() {
        let s = State { status: "online".into(), profile: Some("Hostel".into()), logged_in_at: Some(1000), expires_at: Some(15_400), ..State::default() };
        let v = status(&config(), Some(&s), true, false, 1000 + 4320);
        assert_eq!((v.big.as_str(), v.left), ("2 h 48 min", 0.7));
        // An old login says nothing about the next one.
        assert_eq!(status(&config(), Some(&s), true, false, 20_000).big, "Online");
        // A stopped watcher's last state is out of date.
        assert_eq!(status(&config(), Some(&s), false, false, 5000).big, "Off");
    }

    #[test]
    fn asks_for_a_password_only_when_that_helps() {
        let view = |st: &str| status(&config(), Some(&State { status: st.into(), ..State::default() }), true, false, 0);
        assert!(view("rejected").needs_password && view("needs password").needs_password);
        for st in ["certificate", "unsupported", "problem", "unknown portal"] {
            assert!(!view(st).needs_password && !view(st).problem.is_empty(), "{st}");
        }
        assert!(view("offline").problem.is_empty());
    }
}
