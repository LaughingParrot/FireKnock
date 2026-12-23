//! Turns settings and state into what the window shows, and back.
use crate::{HealthRow, LogLine, Mark, NetworkForm, ReportRow, SettingsForm, StatusView, Tone, VpnRow};
use fireknock_core::config::{Config, Profile};
use fireknock_core::crash::Crash;
use fireknock_core::health::{Check, Health};
use fireknock_core::log::{Entry, Level, Part};
use fireknock_core::report;
use fireknock_core::store::{State, duration};
use fireknock_core::vpn::{Memory, Permission};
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
        vpn_minutes: c.timing.vpn_check_minutes.to_string().into(),
        direct: c.check.direct,
        notifications: c.notifications,
        reports: c.problem_reports,
        detailed_log: c.detailed_log,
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
    new.timing.vpn_check_minutes = number(&f.vpn_minutes, "Minutes between checks past a VPN")?;
    new.check.direct = f.direct;
    new.notifications = f.notifications;
    new.problem_reports = f.reports;
    new.detailed_log = f.detailed_log;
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
        shared: p.share().into(),
    }
}

/// Changes `c` only if every value is valid. Returns the old and new profile.
pub fn apply_network(c: &mut Config, f: &NetworkForm) -> Result<(Profile, Profile), String> {
    let mut new = c.clone();
    let p = new.profiles.iter_mut().find(|p| p.name == f.original.as_str()).ok_or("This network was removed.")?;
    let old = p.clone();
    // The text can't show every value exactly, so an untouched one changes nothing.
    let untouched = f.extra == network(&old).extra;
    let mut extra_fields = BTreeMap::new();
    for pair in f.extra.split(';').filter(|p| !p.trim().is_empty()) {
        match pair.split_once('=') {
            Some((k, v)) => _ = extra_fields.insert(k.trim().to_string(), v.trim().to_string()),
            None if untouched => {}
            None => return Err("Write extra form fields as name=value, separated by semicolons.".into()),
        }
    }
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
    if !untouched {
        p.extra_fields = extra_fields;
    }
    let changed = p.clone();
    new.validate()?;
    *c = new;
    Ok((old, changed))
}

fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect())
}

fn sentence(text: &str) -> String {
    if text.is_empty() { String::new() } else { capital(text.trim_end_matches('.')) + "." }
}

fn ago(time: u64, now: u64) -> String {
    match now.saturating_sub(time) {
        0..60 => "just now".into(),
        s @ 60..172_800 => format!("{} ago", duration(s)),
        s => format!("{} days ago", s / 86_400),
    }
}

/// Every part of the app and how it's doing. `broken` says why the settings
/// can't be read, if they can't.
pub fn health(checks: &BTreeMap<Part, Check>, running: bool, broken: Option<&str>, now: u64) -> Vec<HealthRow> {
    let names = [
        (Part::App, "Automatic login"),
        (Part::Internet, "Internet"),
        (Part::Portal, "Login page"),
        (Part::Login, "Login"),
        (Part::Adapter, "Network adapter"),
        (Part::Vpn, "VPN"),
        (Part::Passwords, "Password store"),
        (Part::Settings, "Settings"),
        (Part::Storage, "Files"),
        (Part::Notifications, "Notifications"),
    ];
    let row = |(part, name): (Part, &str)| {
        let mut row =
            HealthRow { name: name.into(), detail: "Not used yet".into(), since: "".into(), mark: Mark::Idle };
        if part == Part::Settings
            && let Some(why) = broken
        {
            (row.mark, row.detail) = (Mark::Failed, sentence(why).into());
        } else if !running {
            // What the watcher said before it ended says nothing about now.
            row.detail = if part == Part::App { "Not running" } else { "Checked while automatic login runs" }.into();
        } else if let Some(c) = checks.get(&part) {
            row.mark = match c.health {
                Health::Good => Mark::Good,
                Health::Idle => Mark::Idle,
                Health::Attention => Mark::Attention,
                Health::Failed => Mark::Failed,
            };
            (row.detail, row.since) = (
                capital(&c.detail).into(),
                format!("since {}", ago(c.since, now)).replace("since just now", "just now").into(),
            );
        }
        row
    };
    names.into_iter().map(row).collect()
}

pub fn log(entries: Vec<Entry>, only_problems: bool, now: u64) -> Vec<LogLine> {
    let line = |e: Entry| {
        let mark = match e.level {
            Level::Debug | Level::Info => Mark::Good,
            Level::Warn => Mark::Attention,
            Level::Error => Mark::Failed,
        };
        LogLine {
            when: format!("{} · {}", capital(&ago(e.time, now)), capital(e.part.name())).into(),
            text: capital(&e.text).into(),
            mark,
        }
    };
    entries.into_iter().filter(|e| !only_problems || e.level >= Level::Warn).take(150).map(line).collect()
}

pub fn reports(waiting: &[Crash], now: u64) -> Vec<ReportRow> {
    waiting
        .iter()
        .map(|c| ReportRow {
            title: report::headline(c).into(),
            when: capital(&ago(c.time, now)).into(),
            message: c.message.as_str().into(),
        })
        .collect()
}

/// Accepts an address with or without `https://` and drops any path.
pub fn portal_address(text: &str) -> Result<url::Url, String> {
    let text = text.trim();
    let full = if text.contains("://") { text.to_string() } else { format!("https://{text}") };
    let url = url::Url::parse(&full).ok().filter(|u| u.host_str().is_some() && matches!(u.scheme(), "http" | "https"));
    let url = url.ok_or("That isn't a valid address. Try something like https://fw.example.edu:1003.")?;
    url::Url::parse(&url.origin().ascii_serialization()).map_err(|e| e.to_string())
}

/// Every VPN the app has met, with what it knows about each network.
pub fn vpns(c: &Config, memory: &Memory) -> Vec<VpnRow> {
    let row = |k: &fireknock_core::vpn::Known| {
        let network = c.profiles.iter().find(|p| p.portal == k.portal)?;
        let text = match k.permission {
            Permission::Allowed => "Works with",
            Permission::Waiting => "Waiting for an exception for",
            Permission::Unsupported => "Automatic login doesn't work with",
        };
        Some(VpnRow {
            vpn: k.vpn.as_str().into(),
            portal: k.portal.as_str().into(),
            note: format!("{text} {}", network.name).into(),
        })
    };
    memory.vpns.iter().filter_map(row).collect()
}

/// Fills in what to ask when the connected VPN blocks a portal.
fn ask(v: &mut StatusView, c: &Config, vpn: &str, advice: Option<&str>, memory: &Memory) {
    let blocked = |p: &&Profile| {
        p.enabled && matches!(memory.permission(vpn, &p.portal), Some(Permission::Waiting | Permission::Unsupported))
    };
    let Some(p) = c.profiles.iter().find(blocked) else { return };
    let Ok(url) = p.portal_url() else { return };
    v.vpn_waiting = memory.permission(vpn, &p.portal) == Some(Permission::Waiting);
    v.vpn_portal = p.portal.as_str().into();
    if cfg!(target_os = "android") {
        // Phones make exceptions for apps, not for addresses.
        v.problem = "Your VPN blocks automatic login".into();
        v.problem_text = "In your VPN's settings, leave FireKnock out of the VPN. This is often called split tunnelling or excluded apps. If \"Block connections without VPN\" is on in Android's settings, login can't work while the VPN is connected.".into();
        return;
    }
    v.vpn_host = url.host_str().unwrap_or_default().into();
    v.vpn_ip =
        memory.addresses.get(&p.portal).map(|a| a.to_string()).filter(|a| v.vpn_host != *a).unwrap_or_default().into();
    v.vpn_port = url.port_or_known_default().unwrap_or(443).to_string().into();
    if v.vpn_waiting {
        v.problem = format!("{vpn} may be blocking your login").into();
        v.problem_text = format!("The VPN or a firewall appears to be blocking {}. {} Login continues as soon as it can be reached.", p.name, advice.unwrap_or("Add this portal to the VPN's exceptions, sometimes called split tunnelling, or allow local network access.")).into();
    } else {
        v.problem = format!("Automatic login won't work with {vpn}").into();
        v.problem_text = format!(
            "{} is blocked while this VPN is connected. Disconnect it, or add this portal to its exceptions.",
            p.name
        )
        .into();
    }
}

pub fn status(c: &Config, state: Option<&State>, memory: &Memory, running: bool, paused: bool, now: u64) -> StatusView {
    let mut v = view(c, state, memory, running, paused, now);
    v.tone = if !v.problem.is_empty() {
        Tone::Clay
    } else if !running || paused || matches!(v.line.as_str(), "Offline" | "No Wi-Fi") {
        Tone::Off
    } else {
        Tone::Court
    };
    v
}

fn view(c: &Config, state: Option<&State>, memory: &Memory, running: bool, paused: bool, now: u64) -> StatusView {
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
    let mut say =
        |line: &str, big: &str, caption: &str| (v.line, v.big, v.caption) = (line.into(), big.into(), caption.into());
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
                    v.left = ((e - now) as f32 / e.saturating_sub(start).max(1) as f32).min(1.0);
                }
                _ => say("Online", "Online", "The next login time isn't known yet."),
            }
            v.internet = "Working".into();
        }
        "" => say("Starting", "Starting", "Checking your connection."),
        "no wifi" => say("No Wi-Fi", "No Wi-Fi", "You'll be logged in after you join your network."),
        "offline" => {
            say("Offline", "Offline", "Trying again by itself.");
            v.internet = "Not working".into();
        }
        "vpn" => {
            say("Blocked by your VPN", "Blocked", "");
            v.internet = "Waiting for login".into();
        }
        status => {
            say("Needs your attention", "Stopped", "");
            v.internet = "Waiting for login".into();
            let detail = sentence(&s.detail);
            let (title, text) = match status {
                "rejected" => {
                    ("The portal rejected your login", "Trying has stopped, to lower the risk of locking your account.")
                }
                "needs password" => ("Enter your password", detail.as_str()),
                "certificate" => (
                    "The portal's certificate isn't trusted",
                    "Nothing was sent. If it changed, add the network again to look at the new certificate and approve it.",
                ),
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
    if let Some(vpn) = &s.vpn {
        v.vpn = vpn.as_str().into();
        v.direct = s.direct.map_or("Not checked here", |d| if d { "Available" } else { "Blocked" }).into();
        // A rejected password comes first, because an exception wouldn't fix it.
        if v.problem.is_empty() {
            ask(&mut v, c, vpn, s.vpn_advice.as_deref(), memory);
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
    fn health_is_only_shown_while_it_is_true() {
        let mut checks = BTreeMap::new();
        checks.insert(Part::App, Check { health: Health::Good, detail: "Running".into(), since: 0 });
        checks.insert(Part::Internet, Check { health: Health::Failed, detail: "no answer in time".into(), since: 100 });
        let rows = health(&checks, true, None, 4000);
        assert_eq!(rows.iter().map(|r| r.mark).collect::<Vec<_>>()[..3], [Mark::Good, Mark::Failed, Mark::Idle]);
        assert_eq!((rows[1].detail.as_str(), rows[1].since.as_str()), ("No answer in time", "since 1 h 5 min ago"));
        let rows = health(&checks, false, Some("line 2 is wrong"), 4000);
        assert!(rows.iter().all(|r| (r.mark == Mark::Failed) == (r.name == "Settings")), "{rows:?}");
        let _ = health(&checks, true, None, u64::MAX);
    }

    #[test]
    fn the_log_can_show_only_problems() {
        let entry = |level, text: &str| Entry {
            time: 5,
            level,
            program: "watcher".into(),
            part: Part::Login,
            text: text.into(),
        };
        let all = || vec![entry(Level::Error, "é broke"), entry(Level::Info, "fine"), entry(Level::Warn, "")];
        assert_eq!(
            log(all(), false, 5)[0],
            LogLine { when: "Just now · Login".into(), text: "É broke".into(), mark: Mark::Failed }
        );
        assert_eq!((log(all(), false, 9).len(), log(all(), true, 9).len()), (3, 2));
    }

    #[test]
    fn the_colour_says_who_must_act() {
        let tone = |st: &str, running, paused| {
            status(
                &config(),
                Some(&State { status: st.into(), ..State::default() }),
                &Memory::default(),
                running,
                paused,
                0,
            )
            .tone
        };
        for (st, want) in [
            ("online", Tone::Court),
            ("", Tone::Court),
            ("offline", Tone::Off),
            ("no wifi", Tone::Off),
            ("rejected", Tone::Clay),
            ("certificate", Tone::Clay),
        ] {
            assert_eq!(tone(st, true, false), want, "{st}");
        }
        assert_eq!((tone("rejected", false, false), tone("online", true, true)), (Tone::Off, Tone::Off));
    }

    #[test]
    fn sharing_leaves_out_who_you_are() {
        let p = &config().profiles[0];
        let text = p.share();
        assert!(!text.contains("\"me\"") && !text.contains(&"a".repeat(64)) && !text.contains('\n'), "{text}");
        let q = Profile::from_shared(&text).unwrap();
        assert_eq!((&q.portal, &q.extra_fields), (&p.portal, &p.extra_fields));
        // An approval in someone else's text must not count.
        let forged = text.replacen('{', &format!("{{\"certificate\":\"{}\",", "b".repeat(64)), 1);
        assert_eq!(Profile::from_shared(&forged).unwrap().certificate, None);
        assert!(Profile::from_shared("{}").is_err());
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
        for (typed, want) in [
            ("fw.example.edu:1003", "https://fw.example.edu:1003/"),
            (" https://fw.example.edu/login?x ", "https://fw.example.edu/"),
            ("http://10.0.0.1:1000/fgtauth?1", "http://10.0.0.1:1000/"),
        ] {
            assert_eq!(portal_address(typed).unwrap().as_str(), want);
        }
        for typed in ["", "https://", "ftp://x", "a b"] {
            assert!(portal_address(typed).is_err(), "{typed}");
        }
    }

    #[test]
    fn shows_the_time_left() {
        let s = State {
            status: "online".into(),
            profile: Some("Hostel".into()),
            logged_in_at: Some(1000),
            expires_at: Some(15_400),
            ..State::default()
        };
        let m = Memory::default();
        let v = status(&config(), Some(&s), &m, true, false, 1000 + 4320);
        assert_eq!((v.big.as_str(), v.left), ("2 h 48 min", 0.7));
        // An old login says nothing about the next one.
        assert_eq!(status(&config(), Some(&s), &m, true, false, 20_000).big, "Online");
        // A stopped watcher's last state is out of date.
        assert_eq!(status(&config(), Some(&s), &m, false, false, 5000).big, "Off");
    }

    #[test]
    fn asks_for_a_password_only_when_that_helps() {
        let view = |st: &str| {
            status(
                &config(),
                Some(&State { status: st.into(), ..State::default() }),
                &Memory::default(),
                true,
                false,
                0,
            )
        };
        assert!(view("rejected").needs_password && view("needs password").needs_password);
        for st in ["certificate", "unsupported", "problem", "unknown portal"] {
            assert!(!view(st).needs_password && !view(st).problem.is_empty(), "{st}");
        }
        assert!(view("offline").problem.is_empty());
    }

    #[test]
    fn asks_for_an_exception_only_for_the_connected_vpn() {
        let c = config();
        let mut m = Memory::default();
        m.set("WARP", &c.profiles[0].portal, Permission::Waiting, 0);
        m.set("Old", "https://gone.example:1", Permission::Allowed, 0);
        let view = |vpn: &str, st: &str| {
            status(
                &c,
                Some(&State { status: st.into(), vpn: Some(vpn.into()), ..State::default() }),
                &m,
                true,
                false,
                0,
            )
        };
        let v = view("WARP", "online");
        assert!(v.vpn_waiting && v.problem.contains("WARP"));
        assert_eq!((v.vpn_host.as_str(), v.vpn_ip.as_str(), v.vpn_port.as_str()), ("192.168.1.1", "", "1003"));
        assert!(view("Mullvad", "online").problem.is_empty());
        assert!(view("WARP", "rejected").problem.contains("rejected"));
        assert_eq!(vpns(&c, &m).len(), 1, "shows a VPN for a removed network");
    }

    #[test]
    fn extra_fields_with_unusual_text_survive_an_untouched_form() {
        let mut c = config();
        c.profiles[0].extra_fields = [("a".into(), "1;b=2".into()), (" c".into(), " d ".into())].into();
        let before = c.clone();
        let form = network(&c.profiles[0]);
        apply_network(&mut c, &form).unwrap();
        assert_eq!(c, before);
    }

    #[test]
    fn each_wrong_number_is_named_and_changes_nothing() {
        type Edit = fn(&mut SettingsForm, SharedString);
        let edits: [(&str, Edit); 7] = [
            ("status", |f, v| f.check_status = v),
            ("Seconds between checks", |f, v| f.check_seconds = v),
            ("expiry", |f, v| f.near_seconds = v),
            ("timeout", |f, v| f.timeout = v),
            ("wait", |f, v| f.retry = v),
            ("Rejected", |f, v| f.rejected = v),
            ("VPN", |f, v| f.vpn_minutes = v),
        ];
        for (name, edit) in edits {
            for bad in ["", "abc", "-1", "1.5", "99999999999999999999999", "１２"] {
                let mut c = config();
                let mut form = settings(&c);
                edit(&mut form, bad.into());
                let e = apply_settings(&mut c, &form).unwrap_err();
                assert!(e.contains(name), "{bad} in {name}: {e}");
                assert_eq!(c, config());
            }
        }
        let mut c = config();
        let mut form = settings(&c);
        (form.retry, form.check_text) = (" 1 ,2,  3".into(), "  ".into());
        apply_settings(&mut c, &form).unwrap();
        assert_eq!((c.timing.retry_seconds, c.check.text), (vec![1, 2, 3], None));
    }

    #[test]
    fn a_form_for_a_network_that_is_gone() {
        let form = network(&config().profiles[0]);
        assert!(apply_network(&mut Config::default(), &form).unwrap_err().contains("removed"));
    }

    #[test]
    fn a_name_can_change_its_capitals_but_not_match_another() {
        let mut c = config();
        c.profiles.push(Profile::new("Library", "https://lib.example", "me"));
        let mut form = network(&c.profiles[0]);
        form.name = "HOSTEL".into();
        apply_network(&mut c, &form).unwrap();
        let mut form = network(&c.profiles[0]);
        form.name = "library".into();
        assert!(apply_network(&mut c, &form).is_err());
    }

    #[test]
    fn every_status_can_be_shown() {
        let c = config();
        let words = [
            "",
            "online",
            "offline",
            "vpn",
            "no wifi",
            "paused",
            "rejected",
            "needs password",
            "certificate",
            "unknown portal",
            "unsupported",
            "problem",
            "something new",
        ];
        for status_word in words {
            for (from, to) in [
                (None, None),
                (Some(0), Some(0)),
                (Some(500), Some(400)),
                (Some(u64::MAX), Some(u64::MAX)),
                (Some(u64::MAX), Some(101)),
                (None, Some(900)),
            ] {
                for (config, vpn) in [(&c, None), (&Config::default(), Some("WARP".to_string()))] {
                    let s = State {
                        status: status_word.into(),
                        logged_in_at: from,
                        expires_at: to,
                        vpn,
                        profile: Some("gone".into()),
                        ..State::default()
                    };
                    let v = status(config, Some(&s), &Memory::default(), true, false, 100);
                    assert!(!v.line.is_empty() && !v.big.is_empty());
                    assert!(
                        v.left == -1.0 || (0.0..=1.0).contains(&v.left),
                        "{status_word} {from:?} {to:?}: {}",
                        v.left
                    );
                }
            }
        }
        assert_eq!(status(&c, None, &Memory::default(), true, false, 0).line, "Starting");
    }

    #[test]
    fn odd_addresses_are_refused_or_cleaned() {
        for (text, want) in [
            ("[fd00::1]:1003", "https://[fd00::1]:1003/"),
            ("https://me:pw@fw:1003/x?y#z", "https://fw:1003/"),
            ("FW.Example", "https://fw.example/"),
        ] {
            assert_eq!(portal_address(text).unwrap().as_str(), want);
        }
        for bad in ["", "   ", "https://", "file:///c:/x", "javascript://x", "a b", "https://fw:99999", "😀 😀"] {
            assert!(portal_address(bad).is_err(), "{bad}");
        }
    }
}
