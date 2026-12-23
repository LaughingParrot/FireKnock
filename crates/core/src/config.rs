//! Settings. Every value has a default, so a config can be as short as one profile.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use url::Url;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub notifications: bool,
    /// Offer to report crashes and problems. Nothing is sent without the user.
    pub problem_reports: bool,
    /// Also log every web request, to find the cause of a problem.
    pub detailed_log: bool,
    pub theme: Theme,
    /// Colour the window like the rest of the system.
    pub system_colors: bool,
    /// Rejected logins before stopping, so a wrong password can't lock an account.
    pub stop_after_rejected: u32,
    /// Pages the app doesn't understand before stopping.
    pub stop_after_unexpected: u32,
    pub check: Check,
    pub timing: Timing,
    pub profiles: Vec<Profile>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Check {
    pub url: String,
    pub status: u16,
    /// Text the page must contain, if set.
    pub text: Option<String>,
    /// Allow asking this website past a VPN, when the VPN hides the login page.
    pub direct: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Timing {
    pub check_seconds: u64,
    /// Used from 1 minute before to 2 minutes after a login should expire.
    pub near_expiry_seconds: u64,
    pub timeout_seconds: u64,
    pub retry_seconds: Vec<u64>,
    /// How often to see if the portal can be reached while a VPN is connected.
    pub vpn_check_minutes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Scheme, host and port, such as `https://fw.example.edu:1003`.
    pub portal: String,
    #[serde(default = "login_path")]
    pub login_path: String,
    pub username: String,
    #[serde(default = "session_minutes")]
    pub session_minutes: u64,
    /// Minutes between keepalives while online. 0 turns them off.
    #[serde(default)]
    pub keepalive_minutes: u64,
    /// Permits an unencrypted portal. Others on the network could read the password.
    #[serde(default)]
    pub allow_http: bool,
    /// SHA-256 fingerprint of the one certificate the user approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate: Option<String>,
    /// Adapter name to use for the portal. Automatic if unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_field: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_fields: BTreeMap<String, String>,
}

/// Longer waits look like a clock that was moved back.
const DAY: u64 = 86_400;
/// Enough for any session, and small enough for safe arithmetic.
pub const YEAR_MINUTES: u64 = 525_600;

/// People don't tell names apart by their capitals.
fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn yes() -> bool {
    true
}
fn login_path() -> String {
    "/login?".into()
}
fn session_minutes() -> u64 {
    240
}

impl Default for Config {
    fn default() -> Self {
        Self {
            notifications: true,
            problem_reports: true,
            detailed_log: false,
            theme: Theme::System,
            system_colors: false,
            stop_after_rejected: 1,
            stop_after_unexpected: 5,
            check: Check::default(),
            timing: Timing::default(),
            profiles: Vec::new(),
        }
    }
}
impl Default for Check {
    fn default() -> Self {
        Self { url: "http://connectivitycheck.gstatic.com/generate_204".into(), status: 204, text: None, direct: true }
    }
}
impl Default for Timing {
    fn default() -> Self {
        // A phone hears about lost logins from Android, and has a battery to save.
        let check_seconds = if cfg!(target_os = "android") { 900 } else { 60 };
        Self {
            check_seconds,
            near_expiry_seconds: 5,
            timeout_seconds: 10,
            retry_seconds: vec![2, 4, 8, 16, 30],
            vpn_check_minutes: 5,
        }
    }
}

impl Profile {
    pub fn new(name: &str, portal: &str, username: &str) -> Self {
        Self {
            name: name.into(),
            enabled: true,
            portal: portal.into(),
            login_path: login_path(),
            username: username.into(),
            session_minutes: session_minutes(),
            keepalive_minutes: 0,
            allow_http: false,
            certificate: None,
            adapter: None,
            user_field: None,
            password_field: None,
            extra_fields: BTreeMap::new(),
        }
    }

    /// One line to give to others. It leaves out who you are, and the certificate,
    /// which each person must approve for themselves.
    pub fn share(&self) -> String {
        let p = Self { username: String::new(), certificate: None, adapter: None, ..self.clone() };
        serde_json::to_string(&p).expect("a network is always valid JSON")
    }

    pub fn from_shared(text: &str) -> Result<Self, String> {
        let p: Self = serde_json::from_str(text.trim()).map_err(|_| "This isn't a complete shared network.")?;
        let p = Self { username: String::new(), certificate: None, adapter: None, ..p };
        p.portal_url()?;
        Ok(p)
    }

    pub fn portal_url(&self) -> Result<Url, String> {
        let url = Url::parse(&self.portal).map_err(|e| format!("portal address: {e}"))?;
        if url.host_str().is_none() || !matches!(url.scheme(), "http" | "https") {
            return Err("portal address must start with https:// or http://".into());
        }
        if url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("portal address must be only the scheme, host and port".into());
        }
        if url.scheme() == "http" && !self.allow_http {
            return Err("portal is not encrypted. Set allow_http = true to accept that risk".into());
        }
        Ok(url)
    }

    /// True only if `url` has exactly the approved scheme, host and port.
    pub fn owns(&self, url: &Url) -> bool {
        self.portal_url().is_ok_and(|p| p.origin() == url.origin())
    }

    /// Where the password is filed. It includes the portal, so changing the
    /// portal means the old password is not found and can't be sent there.
    pub fn credential_key(&self) -> Result<String, String> {
        Ok(format!("{}@{}", self.username, self.portal_url()?.origin().ascii_serialization()))
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        config.validate()?;
        Ok(config)
    }

    pub fn to_text(&self) -> String {
        toml::to_string_pretty(self).expect("settings are always valid TOML")
    }

    pub fn validate(&self) -> Result<(), String> {
        let url = Url::parse(&self.check.url).map_err(|e| format!("check website: {e}"))?;
        if url.scheme() != "http" {
            return Err("check website must start with http://, because a firewall can't redirect https://".into());
        }
        let t = &self.timing;
        if !(5..=DAY).contains(&t.check_seconds) || t.near_expiry_seconds < 1 || !(1..=120).contains(&t.timeout_seconds)
        {
            return Err(
                "timing: check_seconds must be 5 to 86400, near_expiry_seconds 1 or more, timeout_seconds 1 to 120"
                    .into(),
            );
        }
        if t.retry_seconds.is_empty() || !t.retry_seconds.iter().all(|s| (1..=DAY).contains(s)) {
            return Err("timing: retry_seconds needs at least one wait, each 1 to 86400".into());
        }
        if !(1..=DAY / 60).contains(&t.vpn_check_minutes) {
            return Err("timing: vpn_check_minutes must be 1 to 1440".into());
        }
        if self.stop_after_rejected == 0 || self.stop_after_unexpected == 0 {
            return Err("stop_after_rejected and stop_after_unexpected must be 1 or more".into());
        }
        for (i, p) in self.profiles.iter().enumerate() {
            let fail = |m: String| Err(format!("profile \"{}\": {m}", p.name));
            if p.name.trim().is_empty() {
                return fail("needs a name".into());
            }
            if self.profiles[..i].iter().any(|o| same_name(&o.name, &p.name)) {
                return fail("name is used twice".into());
            }
            if let Err(e) = p.portal_url() {
                return fail(e);
            }
            if !p.login_path.starts_with('/') || p.login_path.starts_with("//") {
                return fail("login_path must start with a single /".into());
            }
            if !(1..=YEAR_MINUTES).contains(&p.session_minutes) || p.keepalive_minutes > YEAR_MINUTES {
                return fail("session_minutes must be 1 to 525600, and keepalive_minutes 0 to 525600".into());
            }
            if let Some(c) = &p.certificate
                && !(c.len() == 64 && c.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return fail("certificate must be a SHA-256 fingerprint of 64 hex digits".into());
            }
        }
        Ok(())
    }

    /// Whether logins could go differently with these settings. A new theme is no
    /// reason to try a rejected password again.
    pub fn logs_in_like(&self, other: &Self) -> bool {
        let same = Self {
            notifications: other.notifications,
            problem_reports: other.problem_reports,
            detailed_log: other.detailed_log,
            theme: other.theme,
            system_colors: other.system_colors,
            ..self.clone()
        };
        same == *other
    }

    pub fn profile(&self, name: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| same_name(&p.name, name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(edit: impl FnOnce(&mut Config)) -> Result<(), String> {
        let mut c = Config { profiles: vec![Profile::new("A", "https://fw.example:1003", "u")], ..Config::default() };
        edit(&mut c);
        c.validate()
    }

    #[test]
    fn defaults_match_the_design() {
        let c = Config::parse("").unwrap();
        assert_eq!((c.timing.check_seconds, c.timing.near_expiry_seconds, c.timing.timeout_seconds), (60, 5, 10));
        assert_eq!(c.timing.retry_seconds, [2, 4, 8, 16, 30]);
        assert_eq!((c.stop_after_rejected, c.stop_after_unexpected, c.check.status), (1, 5, 204));
    }

    #[test]
    fn saves_and_loads_unchanged() {
        let mut p = Profile::new("Hostel", "http://192.168.1.1:1000", "me");
        p.allow_http = true;
        p.extra_fields.insert("zone".into(), "b".into());
        let c = Config { profiles: vec![p], ..Config::default() };
        assert_eq!(Config::parse(&c.to_text()).unwrap(), c);
    }

    #[test]
    fn the_bits_preset_is_valid() {
        let p: Profile = toml::from_str(include_str!("../../../presets/bits-pilani.toml")).unwrap();
        assert!(p.portal_url().is_ok());
    }

    #[test]
    fn mistakes_are_explained() {
        assert!(with(|_| {}).is_ok());
        assert!(with(|c| c.check.url = "https://x".into()).unwrap_err().contains("http://"));
        assert!(with(|c| c.profiles[0].portal = "http://fw".into()).unwrap_err().contains("allow_http"));
        assert!(with(|c| c.profiles[0].portal = "https://fw/login".into()).unwrap_err().contains("only the scheme"));
        assert!(with(|c| c.profiles[0].login_path = "//evil/x".into()).is_err());
        assert!(with(|c| c.profiles.push(c.profiles[0].clone())).unwrap_err().contains("twice"));
        assert!(with(|c| c.profiles[0].certificate = Some("abc".into())).is_err());
        assert!(with(|c| c.timing.retry_seconds.clear()).is_err());
        assert!(Config::parse("chek = 1").unwrap_err().contains("chek"));
    }

    #[test]
    fn a_password_belongs_to_one_exact_portal() {
        let p = Profile::new("A", "https://fw.example:1003", "u");
        let owns = |u: &str| p.owns(&Url::parse(u).unwrap());
        assert!(owns("https://FW.example:1003/fgtauth?1"));
        for other in [
            "http://fw.example:1003/",
            "https://fw.example/",
            "https://fw.example.evil:1003/",
            "https://fw.example:1003@evil/",
        ] {
            assert!(!owns(other), "{other}");
        }
        let moved = Profile::new("A", "https://fw.example:1004", "u");
        assert_ne!(p.credential_key(), moved.credential_key());
    }

    #[test]
    fn names_that_differ_only_in_capitals_are_the_same() {
        // Commands and the window look names up without regard to capitals, so
        // two such networks would be mixed up.
        assert!(
            with(|c| c.profiles.push(Profile::new("a", "https://other.example", "u"))).unwrap_err().contains("twice")
        );
    }

    #[test]
    fn times_that_break_the_arithmetic_are_refused() {
        let most = i64::MAX as u64;
        assert!(with(|c| c.profiles[0].session_minutes = most).is_err());
        assert!(with(|c| c.profiles[0].keepalive_minutes = most).is_err());
        assert!(with(|c| c.timing.vpn_check_minutes = most).is_err());
        assert!(with(|c| c.timing.retry_seconds = vec![1, most]).is_err());
        // The schedule treats a wait over a day as a clock that was moved back.
        assert!(with(|c| c.timing.check_seconds = 86_401).is_err());
        assert!(with(|c| c.timing.check_seconds = 86_400).is_ok());
        assert!(with(|c| c.profiles[0].session_minutes = 525_600).is_ok());
    }

    #[test]
    fn values_at_the_limits() {
        for (ok, edit) in [
            (true, (|c| c.timing.check_seconds = 5) as fn(&mut Config)),
            (false, |c| c.timing.check_seconds = 4),
            (false, |c| c.timing.near_expiry_seconds = 0),
            (true, |c| c.timing.timeout_seconds = 120),
            (false, |c| c.timing.timeout_seconds = 121),
            (false, |c| c.timing.timeout_seconds = 0),
            (false, |c| c.timing.retry_seconds = vec![2, 0]),
            (false, |c| c.stop_after_rejected = 0),
            (false, |c| c.timing.vpn_check_minutes = 0),
            (false, |c| c.profiles[0].session_minutes = 0),
            (false, |c| c.profiles[0].name = "  ".into()),
            (false, |c| c.profiles[0].login_path = String::new()),
            (false, |c| c.profiles[0].certificate = Some("g".repeat(64))),
            (true, |c| c.profiles[0].certificate = Some("AB".repeat(32))),
            (true, |c| c.profiles.clear()),
        ] {
            assert_eq!(with(edit).is_ok(), ok);
        }
    }

    #[test]
    fn unusual_portal_addresses() {
        let ok = |p: &str| Profile::new("A", p, "u").portal_url().is_ok();
        for good in [
            "https://[fd00::1]:1003",
            "https://FW.example:1003/",
            "https://fw.example.",
            "https://bücher.example",
            "https://10.0.0.1",
        ] {
            assert!(ok(good), "{good}");
        }
        for bad in [
            "",
            " ",
            "fw.example",
            "ftp://fw",
            "https://",
            "https://fw:99999",
            "https://me@fw",
            "https://me:pw@fw",
            "https://fw/?a",
            "https://fw/#a",
            "javascript:alert(1)",
            "file:///c:/x",
        ] {
            assert!(!ok(bad), "{bad}");
        }
        // The usual port may be written or left out.
        let key = |p: &str| Profile::new("A", p, "u").credential_key().unwrap();
        assert_eq!(key("https://fw.example"), key("https://FW.example:443/"));
    }

    #[test]
    fn reads_files_saved_by_other_editors() {
        let text = "\u{feff}notifications = false\r\n[[profiles]]\r\nname = \"Zürich 😀\"\r\nportal = \"https://fw\"\r\nusername = \"u\"\r\n";
        let c = Config::parse(text).unwrap();
        assert_eq!((c.notifications, c.profiles[0].name.as_str()), (false, "Zürich 😀"));
    }

    #[test]
    fn damaged_files_never_panic() {
        let mut p = Profile::new("Hostel é", "https://192.168.1.1:1000", "me");
        p.extra_fields.insert("zone".into(), "b".into());
        let text = Config { profiles: vec![p.clone()], ..Config::default() }.to_text();
        let shared = p.share();
        for i in 0..text.len().max(shared.len()) {
            for t in [&text, &shared] {
                let cut = String::from_utf8_lossy(&t.as_bytes()[..i.min(t.len())]).into_owned();
                let mut bytes = t.clone().into_bytes();
                let at = i % bytes.len();
                bytes[at] ^= 0x15;
                for damaged in [cut, String::from_utf8_lossy(&bytes).into_owned()] {
                    let _ = (Config::parse(&damaged), Profile::from_shared(&damaged));
                }
            }
        }
        for wrong in [
            "check = 5",
            "profiles = {}",
            "[timing]\ncheck_seconds = -1",
            "[timing]\ncheck_seconds = 1.5",
            "notifications = \"yes\"",
            "a = 1\na = 1",
            "[[profiles]]\nname = \"x\"",
        ] {
            assert!(Config::parse(wrong).is_err(), "{wrong}");
        }
    }
}
