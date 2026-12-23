//! The loop that keeps the user logged in.
use fortinet_core::config::{Config, Profile, YEAR_MINUTES};
use fortinet_core::http::{Client, Cookies, NetError};
use fortinet_core::login::{Online, Outcome, check_online, log_in};
use fortinet_core::schedule::Schedule;
use fortinet_core::store::{State, Store, VpnAction, VpnRequest, duration, now};
use fortinet_core::vpn::{self, Event, Guard, Permission, Reach};
use fortinet_core::{credentials, net};
use std::time::Duration;
use url::Url;

/// How often to look for local changes. This sends no traffic.
const TICK: Duration = Duration::from_secs(2);

pub fn client(config: &Config) -> Client {
    Client::new(Duration::from_secs(config.timing.timeout_seconds))
}

/// What differs between a computer and a phone.
pub trait Host {
    fn notify(&self, title: &str, text: &str) -> Result<(), String>;
    /// Opens the window, for problems only the user can fix.
    fn open_window(&self);
    /// Called when the status changes.
    fn status(&self, _state: &State) {}
}

pub fn run(store: Store, host: &dyn Host) -> Result<(), String> {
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
    // A login from before this start may still be valid.
    let old = store.state().filter(|s| s.expires_at.is_some_and(|e| (now()..now() + YEAR_MINUTES * 60 + 1).contains(&e))).unwrap_or_default();
    let state = State { profile: old.profile, logged_in_at: old.logged_in_at, expires_at: old.expires_at, ..State::default() };
    let mut schedule = Schedule::default();
    schedule.expires = state.expires_at;
    let mut w = Watcher { host, changed_at: store.config_changed_at(), network: String::new(), store, config, schedule, state, guard: Guard::default(), place: None, failed_checks: 0, keepalive: None, told: None };
    w.store.take_stop_request(); // left over from an earlier run
    w.store.log("started");
    loop {
        if w.store.take_stop_request() {
            w.store.log("stopped");
            return Ok(());
        }
        w.tick();
        fortinet_core::wake::wait(if cfg!(target_os = "android") { w.nap() } else { TICK });
    }
}

/// Changes whenever an adapter connects, disconnects or gets another address.
fn describe(adapters: &[net::Adapter]) -> String {
    let mut all: Vec<_> = adapters.iter().map(|a| format!("{} {:?} {}", a.name, a.ipv4, a.gateway)).collect();
    all.sort();
    all.join("\n")
}

struct Watcher<'a> {
    host: &'a dyn Host,
    store: Store,
    config: Config,
    changed_at: Option<std::time::SystemTime>,
    network: String,
    schedule: Schedule,
    state: State,
    guard: Guard,
    /// Identifies the current Wi-Fi or cable network.
    place: Option<String>,
    failed_checks: u32,
    /// Profile name, link, and when to open it next.
    keepalive: Option<(String, Url, u64)>,
    /// The last notification, so the same one isn't repeated.
    told: Option<String>,
}

impl Watcher<'_> {
    /// A phone reports changes itself, so sleep until there is something to do.
    fn nap(&self) -> Duration {
        let now = now();
        let vpn = self.state.vpn.as_ref().and_then(|_| self.guard.next());
        let next = [self.schedule.next(), vpn].into_iter().flatten().min().unwrap_or(u64::MAX);
        Duration::from_secs(next.saturating_sub(now).clamp(1, 60))
    }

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
        let adapters = net::adapters();
        let network = describe(&adapters);
        if network != self.network {
            self.network = network;
            self.schedule.network_changed();
            self.failed_checks = 0;
            self.place = vpn::place(net::physical_adapter(None).as_ref());
            self.vpn_changed(vpn::connected(&adapters));
            self.state.vpn_advice = vpn::advice(&adapters);
        }
        if let Some(r) = self.store.take_vpn_request() {
            self.vpn_request(&r);
        }
        if self.store.take_login_request() {
            self.schedule.retry_now();
            self.told = None;
        }
        if fortinet_core::wake::take_check_early() {
            self.schedule.look_early(now());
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
        if let Some(name) = self.state.vpn.clone() {
            self.look_past(&name);
        }
    }

    fn vpn_changed(&mut self, name: Option<String>) {
        if name == self.state.vpn {
            return;
        }
        self.guard.restart();
        // Nothing ties this state to the next VPN without a name.
        let mut memory = self.store.memory();
        memory.vpns.retain(|k| k.vpn != vpn::UNKNOWN);
        self.remember(&memory);
        self.store.log(&match &name {
            Some(n) => format!("VPN connected: {n}"),
            None => "VPN disconnected".into(),
        });
        (self.state.vpn, self.state.direct) = (name, None);
        self.save();
    }

    /// Checks each portal past the VPN when it's time to.
    fn look_past(&mut self, name: &str) {
        for p in self.config.profiles.clone().iter().filter(|p| p.enabled) {
            if !self.guard.due(&p.portal, now()) {
                continue;
            }
            let mut memory = self.store.memory();
            let before = memory.clone();
            let been_here = memory.been_here(&p.portal, self.place.as_ref());
            let asked = matches!(memory.permission(name, &p.portal), Some(Permission::Waiting | Permission::Unsupported));
            // At home, a portal that isn't there needs no checks.
            let reach = if !been_here && !asked && self.state.status == "online" {
                Reach::Unknown
            } else {
                match vpn::probe(p, memory.addresses.get(&p.portal).copied()) {
                    Ok(_) => Reach::Available,
                    Err(e) => {
                        let online = check_online(&client(&self.config), &self.config.check) == Online::Yes;
                        vpn::judge(&e, online, been_here)
                    }
                }
            };
            let event = self.guard.observe(&mut memory, name, &p.portal, reach, self.config.timing.vpn_check_minutes * 60, now());
            if memory != before {
                self.remember(&memory);
            }
            // Only the portal used on this network says something about it.
            if been_here || self.state.profile.as_ref() == Some(&p.name) {
                self.state.direct = match reach {
                    Reach::Available => Some(true),
                    Reach::Blocked => Some(false),
                    Reach::Unknown => None,
                };
                self.save();
            }
            if let Some(e) = event {
                self.vpn_event(e, name, p);
            }
        }
    }

    fn vpn_event(&mut self, event: Event, name: &str, p: &Profile) {
        match event {
            Event::Ask => {
                self.store.log(&format!("{name} appears to be blocking {}", p.name));
                self.tell("Your VPN may block automatic login", &format!("{name} or a firewall appears to be blocking {}. Add the portal to the VPN's exceptions to keep automatic login working.", p.name));
                self.host.open_window();
            }
            Event::Works => {
                self.store.log(&format!("{} can be reached with {name} connected", p.name));
                self.tell("Automatic login works with this VPN", &format!("{} can be reached while {name} is connected.", p.name));
                self.schedule.network_changed();
            }
            Event::Stopped => {
                self.store.log(&format!("logins to {} stop while {name} is connected", p.name));
                self.tell("Automatic login won't work with this VPN", &format!("Automatic login to {} won't work while {name} is connected.", p.name));
            }
        }
    }

    /// The user pressed a button about a VPN.
    fn vpn_request(&mut self, r: &VpnRequest) {
        let mut memory = self.store.memory();
        let event = match r.action {
            VpnAction::CheckAgain => None,
            VpnAction::DontUse => vpn::stop(&mut memory, &r.vpn, &r.portal),
            VpnAction::Forget => {
                memory.forget(&r.vpn, &r.portal);
                None
            }
        };
        self.remember(&memory);
        self.guard.restart();
        let p = self.config.profiles.iter().find(|p| p.portal == r.portal).cloned();
        if let (Some(e), Some(p)) = (event, p) {
            self.vpn_event(e, &r.vpn, &p);
        }
    }

    fn remember(&self, memory: &vpn::Memory) {
        if let Err(e) = self.store.save_memory(memory) {
            self.store.log(&format!("couldn't save VPN details: {e}"));
        }
    }

    fn step(&mut self) {
        // Mobile data says nothing about the Wi-Fi's login page.
        if cfg!(target_os = "android") && net::physical_adapter(None).is_none() {
            self.schedule.online(now(), &self.config);
            return self.show("no wifi", "");
        }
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
        let vpn = self.state.vpn.clone();
        // While a login should still be valid, a VPN that is reconnecting is the
        // likelier problem. Logging in again wouldn't help.
        let session = self.state.logged_in_at.filter(|_| self.schedule.expires.is_some_and(|e| now() < e));
        if let (Some(name), Some(since)) = (&vpn, session) {
            let wait = match vpn::check_direct(client, &self.config.check) {
                Some(online) => online == Online::Yes,
                None => now() < since + 300,
            };
            if wait {
                return self.offline(&format!("the Wi-Fi works, but nothing gets through {name}"));
            }
        }
        let mut blocked = false;
        for p in self.config.profiles.clone().iter().filter(|p| p.enabled) {
            if let Some(name) = &vpn {
                let mut memory = self.store.memory();
                if let Some(known) = memory.known(name, &p.portal).cloned().filter(|k| k.permission != Permission::Allowed) {
                    blocked = true;
                    self.state.profile = Some(p.name.clone());
                    // The session is over, so waiting any longer means no internet.
                    if now() >= known.asked_at.saturating_add(120)
                        && let Some(e) = vpn::stop(&mut memory, name, &p.portal)
                    {
                        self.remember(&memory);
                        self.vpn_event(e, name, p);
                    }
                    continue;
                }
            }
            if self.attempt(client, p, None) {
                return;
            }
        }
        if blocked {
            self.failed_checks += 1;
            self.schedule.network_error(now(), &self.config);
            return self.show("vpn", "");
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
        let outcome = if self.state.vpn.is_some() {
            let saved = self.store.memory().addresses.get(&p.portal).copied();
            vpn::log_in_past(client, &self.config, p, &password, link, saved)
        } else {
            log_in(client, &self.config.check, p, &password, link)
        };
        let time = now();
        match outcome {
            Outcome::LoggedIn(keepalive) => {
                self.failed_checks = 0;
                vpn::remember(&self.store, p);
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
                    self.host.open_window();
                }
            }
            Outcome::Unsupported(why) => {
                self.schedule.unsupported();
                self.show("unsupported", &why);
                self.store.log(&format!("{}: {why}", p.name));
                self.tell("Can't log in to this portal", &why);
            }
            Outcome::Unexpected(why) | Outcome::NoForm(why) => {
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
                self.host.open_window();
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
        self.host.open_window();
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
        (self.state.status, self.state.detail) = (status.into(), detail.into());
        self.state.expires_at = self.schedule.expires;
        self.save();
    }

    fn save(&self) {
        if self.store.state().as_ref() == Some(&self.state) {
            return;
        }
        if let Err(e) = self.store.save_state(&self.state) {
            self.store.log(&format!("couldn't save the status: {e}"));
        }
        self.host.status(&self.state);
    }

    fn tell(&mut self, title: &str, text: &str) {
        let message = format!("{title}\n{text}");
        if !self.config.notifications || self.told.as_ref() == Some(&message) {
            return;
        }
        self.told = Some(message);
        if let Err(e) = self.host.notify(title, text) {
            self.store.log(&format!("couldn't show a notification: {e}"));
        }
    }
}
