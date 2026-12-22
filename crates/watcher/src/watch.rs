//! The loop that keeps the user logged in.
use fortinet_core::config::{Config, Profile};
use fortinet_core::http::{Client, Cookies, NetError};
use fortinet_core::login::{Online, Outcome, check_online, log_in};
use fortinet_core::schedule::Schedule;
use fortinet_core::store::{State, Store, duration, now};
use fortinet_core::{credentials, net};
use std::process::{Command, Stdio};
use std::time::Duration;
use url::Url;

/// How often to look for local changes. This sends no traffic.
const TICK: Duration = Duration::from_secs(2);

pub fn client(config: &Config) -> Client {
    Client::new(Duration::from_secs(config.timing.timeout_seconds))
}

pub fn run(store: Store) -> Result<(), String> {
    // The window tests this lock for an instant to see if a watcher runs, so try again.
    let mut tries = 0;
    let _lock = loop {
        match store.lock()? {
            Some(lock) => break lock,
            None if tries < 5 => tries += 1,
            None => return Err("the watcher is already running".into()),
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let config = store.config()?;
    let mut w = Watcher { changed_at: store.config_changed_at(), network: network(), store, config, schedule: Schedule::default(), state: State::default(), failed_checks: 0, keepalive: None, told: None };
    w.store.take_stop_request(); // left over from an earlier run
    w.store.log("started");
    loop {
        if w.store.take_stop_request() {
            w.store.log("stopped");
            return Ok(());
        }
        w.tick();
        std::thread::sleep(TICK);
    }
}

/// Changes whenever an adapter connects, disconnects or gets another address.
fn network() -> String {
    let mut all: Vec<_> = net::adapters().iter().map(|a| format!("{} {:?} {}", a.name, a.ipv4, a.gateway)).collect();
    all.sort();
    all.join("\n")
}

struct Watcher {
    store: Store,
    config: Config,
    changed_at: Option<std::time::SystemTime>,
    network: String,
    schedule: Schedule,
    state: State,
    failed_checks: u32,
    /// Profile name, link, and when to open it next.
    keepalive: Option<(String, Url, u64)>,
    /// The last notification, so the same one isn't repeated.
    told: Option<String>,
}

impl Watcher {
    fn tick(&mut self) {
        let changed_at = self.store.config_changed_at();
        if changed_at != self.changed_at {
            self.changed_at = changed_at;
            match self.store.config() {
                Ok(c) => {
                    self.config = c;
                    self.schedule.retry_now();
                    self.store.log("settings reloaded");
                }
                Err(e) => {
                    self.store.log(&format!("kept the previous settings: {e}"));
                    self.tell("Settings not changed", "The settings file has a mistake. The previous settings are still in use.");
                }
            }
        }
        let network = network();
        if network != self.network {
            self.network = network;
            self.schedule.network_changed();
            self.failed_checks = 0;
        }
        if self.store.take_login_request() {
            self.schedule.retry_now();
            self.told = None;
        }
        if self.store.paused() {
            if self.state.status != "paused" {
                self.show("paused", "");
            }
            return;
        }
        if self.state.status == "paused" {
            self.schedule.network_changed(); // check at once after a pause
        }
        if self.schedule.due(now()) {
            self.step();
        }
    }

    fn step(&mut self) {
        let client = client(&self.config);
        match check_online(&client, &self.config.check) {
            Online::Yes => {
                self.failed_checks = 0;
                self.told = None;
                self.schedule.online(now(), &self.config);
                self.show("online", "");
                self.keep_alive(&client);
            }
            Online::Portal(link) => {
                let owner = self.config.profiles.iter().find(|p| p.enabled && p.owns(&link)).cloned();
                match owner {
                    Some(p) => {
                        self.attempt(&client, &p, Some(&link));
                    }
                    None => {
                        let portal = link.origin().ascii_serialization();
                        self.schedule.online(now(), &self.config);
                        self.show("unknown portal", &portal);
                        self.tell("New login page found", &format!("{portal} isn't in your networks, so nothing was sent."));
                    }
                }
            }
            // One failed check can be a weak signal, so look at the portal only from
            // the second. That avoids sending a login while already logged in.
            Online::No(e) if self.failed_checks == 0 => self.offline(&e.to_string()),
            Online::No(e) => self.try_all(&client, &e.to_string()),
            Online::Unclear(e) => self.try_all(&client, &e),
        }
    }

    fn offline(&mut self, why: &str) {
        self.failed_checks += 1;
        self.schedule.network_error(now(), &self.config);
        self.show("offline", why);
    }

    /// The check gave no portal link, so open each profile's own login path.
    fn try_all(&mut self, client: &Client, why: &str) {
        for p in self.config.profiles.clone().iter().filter(|p| p.enabled) {
            if self.attempt(client, p, None) {
                return;
            }
        }
        self.offline(why);
    }

    /// Returns false if this profile's portal couldn't be reached.
    fn attempt(&mut self, client: &Client, p: &Profile, link: Option<&Url>) -> bool {
        self.state.profile = Some(p.name.clone());
        let password = match credentials::load(p) {
            Ok(Some(password)) => password,
            Ok(None) => return self.stop(p, "no password is saved for this portal"),
            Err(e) => return self.stop(p, &e),
        };
        let outcome = log_in(client, &self.config.check, p, &password, link);
        let time = now();
        match outcome {
            Outcome::LoggedIn(keepalive) => {
                self.failed_checks = 0;
                self.schedule.logged_in(time, p.session_minutes, &self.config);
                self.state.logged_in_at = Some(time);
                self.keepalive = keepalive.filter(|_| p.keepalive_minutes > 0).map(|k| (p.name.clone(), k, time + p.keepalive_minutes * 60));
                self.show("online", "");
                self.store.log(&format!("logged in to {}", p.name));
                self.told = None;
                self.tell("Logged in", &format!("{}. Next login in about {}.", p.name, duration(p.session_minutes * 60)));
            }
            Outcome::Rejected => {
                self.schedule.rejected(time, &self.config);
                self.show("rejected", "The portal rejected your username or password.");
                self.store.log(&format!("{} rejected the login", p.name));
                if self.schedule.stopped.is_some() {
                    self.tell("The portal rejected your login", "Trying has stopped, to lower the risk of locking your account. Save your new password to continue.");
                    open_window();
                }
            }
            Outcome::Unsupported(why) => {
                self.schedule.unsupported();
                self.show("unsupported", &why);
                self.store.log(&format!("{}: {why}", p.name));
                self.tell("Can't log in to this portal", &why);
            }
            Outcome::Unexpected(why) => {
                self.schedule.unexpected(time, &self.config);
                self.show("problem", &why);
                self.store.log(&format!("{}: {why}", p.name));
                if self.schedule.stopped.is_some() {
                    self.tell("Can't log in to this portal", &format!("Stopped after several tries: {why}."));
                }
            }
            Outcome::Network(NetError::Certificate { reason, .. }) => {
                self.schedule.unsupported();
                self.show("certificate", &reason);
                self.store.log(&format!("{}: certificate not trusted: {reason}", p.name));
                self.tell("The portal's certificate isn't trusted", "Nothing was sent. Check the certificate before approving it.");
                open_window();
            }
            Outcome::Network(e) => {
                if link.is_none() {
                    return false;
                }
                self.offline(&e.to_string());
            }
        }
        true
    }

    fn stop(&mut self, p: &Profile, why: &str) -> bool {
        self.schedule.stopped = Some(fortinet_core::schedule::Stopped::Rejected);
        self.show("needs password", why);
        self.store.log(&format!("{}: {why}", p.name));
        self.tell("Password needed", &format!("{}: {why}.", p.name));
        open_window();
        true
    }

    fn keep_alive(&mut self, client: &Client) {
        let Some((name, link, at)) = &mut self.keepalive else { return };
        let Some(p) = self.config.profile(name).filter(|p| p.keepalive_minutes > 0 && p.owns(link)) else { return };
        if now() >= *at {
            *at = now() + p.keepalive_minutes * 60;
            let client = Client { certificate: p.certificate.clone(), ..client.clone() };
            if let Err(e) = client.get(link, &mut Cookies::default()) {
                self.store.log(&format!("keepalive failed: {e}"));
            }
        }
    }

    fn show(&mut self, status: &str, detail: &str) {
        let new = State { status: status.into(), detail: detail.into(), expires_at: self.schedule.expires, ..self.state.clone() };
        if self.store.state().as_ref() != Some(&new)
            && let Err(e) = self.store.save_state(&new)
        {
            self.store.log(&format!("couldn't save the status: {e}"));
        }
        self.state = new;
    }

    fn tell(&mut self, title: &str, text: &str) {
        let message = format!("{title}\n{text}");
        if !self.config.notifications || self.told.as_ref() == Some(&message) {
            return;
        }
        self.told = Some(message);
        if let Err(e) = notify_rust::Notification::new().appname("Fortinet Auto Login").summary(title).body(text).show() {
            self.store.log(&format!("couldn't show a notification: {e}"));
        }
    }
}

/// Opens the window next to this program, for problems only the user can fix.
fn open_window() {
    let Ok(here) = std::env::current_exe() else { return };
    let window = here.with_file_name(format!("fortinet-ui{}", std::env::consts::EXE_SUFFIX));
    if window.exists() {
        // It outlives this program, so it must not hold on to its output.
        let _ = Command::new(window).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    }
}
