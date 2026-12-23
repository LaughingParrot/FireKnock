//! VPNs: which one is connected, whether it lets the app reach the portal, and
//! what to do when it doesn't.
use crate::config::{Check, Config, Profile};
use crate::http::{Client, NetError};
use crate::login::{Online, Outcome, check_online, log_in};
use crate::net::{self, Adapter};
use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::time::Duration;
use url::Url;

/// Shown for a VPN whose adapter name says nothing about it.
pub const UNKNOWN: &str = "Unknown VPN";

const CONFIRM_SECONDS: u64 = 3;
/// A blocked check, plus two repeats, before warning.
const CONFIRMATIONS: u32 = 3;
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// The connected VPN's name, if there is one.
pub fn connected(adapters: &[Adapter]) -> Option<String> {
    let vpn = adapters.iter().find(|a| a.vpn)?;
    let label = vpn.label.trim();
    // `tun0`, `utun4`, `ppp0` and `Local Area Connection` are used by many VPNs.
    let shared = label.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ' || c == '*').to_ascii_lowercase();
    let generic =
        matches!(shared.as_str(), "" | "tun" | "tap" | "utun" | "ppp" | "ipsec" | "ethernet" | "local area connection");
    Some(if generic { UNKNOWN.into() } else { label.to_string() })
}

/// The setting that lets a portal through a known VPN, for everything on the
/// local network or for this app alone. Most portals have a private address, so
/// a local network setting covers them. Taken from each VPN's source code; for
/// the design, see "Known VPNs" in the spec.
pub fn advice(adapters: &[Adapter]) -> Option<String> {
    let about = &adapters.iter().find(|a| a.vpn)?.about;
    let has = |word: &str| about.contains(word);
    let text = if has("mullvad") {
        "In Mullvad's VPN settings, turn on Local network sharing. Or add fireknock-watcher to Split tunneling, which lets out this app alone."
    } else if has("proton") {
        "In Proton VPN's advanced connection settings, turn on Allow LAN connections. Or exclude fireknock-watcher with Split tunneling, which lets out this app alone."
    } else if has("tailscale") {
        "In Tailscale's exit node menu, allow local network access."
    } else if has("warp") {
        "In the Cloudflare app, add this portal to the addresses excluded from WARP."
    } else if has("wireguard") {
        "In WireGuard, edit the tunnel and clear \"Block untunneled traffic (kill-switch)\". This turns the kill switch off for every app, so do it only if you accept that."
    } else {
        return None;
    };
    Some(text.into())
}

/// Remembers a login that worked, for later checks past a VPN.
pub fn remember(store: &Store, p: &Profile) {
    let adapter = net::physical_adapter(p.adapter.as_deref());
    let Ok(url) = p.portal_url() else { return };
    let host = url.host_str().unwrap_or_default();
    let address =
        [adapter.as_ref(), None].into_iter().find_map(|a| net::resolve(host, a, PROBE_TIMEOUT).ok()?.first().copied());
    let mut memory = store.memory();
    let before = memory.clone();
    memory.worked(&p.portal, address, place(adapter.as_ref()));
    if memory != before
        && let Err(e) = store.save_memory(&memory)
    {
        store.error(crate::log::Part::Storage, &format!("couldn't remember this network: {e}"));
    }
}

/// Recognises the network by its router, so "the portal should be reachable
/// here" is only assumed where a login has worked before.
pub fn place(adapter: Option<&Adapter>) -> Option<String> {
    #[cfg(all(debug_assertions, not(target_os = "android")))]
    if std::env::var_os("FIREKNOCK_TEST_VPN").is_some() {
        return Some("test".into());
    }
    adapter?.router.clone()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Permission {
    Allowed,
    /// The user has been asked to add an exception.
    Waiting,
    /// Declined, or no exception came in time. Still checked, silently.
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Known {
    pub vpn: String,
    /// The portal's address, so renaming a network changes nothing.
    pub portal: String,
    pub permission: Permission,
    pub asked_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    Available,
    Blocked,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Warn and ask for an exception.
    Ask,
    /// The portal can be reached again.
    Works,
    /// Logins stop while this VPN is connected.
    Stopped,
}

/// What the app remembers about VPNs and portals. Kept in `vpn.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    pub vpns: Vec<Known>,
    /// Portal to its last working IP address.
    pub addresses: BTreeMap<String, IpAddr>,
    /// Portal to the networks where a login worked.
    pub places: BTreeMap<String, Vec<String>>,
}

impl Memory {
    pub fn known(&self, vpn: &str, portal: &str) -> Option<&Known> {
        self.vpns.iter().find(|k| k.vpn == vpn && k.portal == portal)
    }

    pub fn permission(&self, vpn: &str, portal: &str) -> Option<Permission> {
        self.known(vpn, portal).map(|k| k.permission)
    }

    pub fn set(&mut self, vpn: &str, portal: &str, permission: Permission, asked_at: u64) {
        self.forget(vpn, portal);
        self.vpns.push(Known { vpn: vpn.into(), portal: portal.into(), permission, asked_at });
    }

    pub fn forget(&mut self, vpn: &str, portal: &str) {
        self.vpns.retain(|k| k.vpn != vpn || k.portal != portal);
    }

    /// A login worked here.
    pub fn worked(&mut self, portal: &str, address: Option<IpAddr>, place: Option<String>) {
        if let Some(a) = address {
            self.addresses.insert(portal.into(), a);
        }
        if let Some(p) = place {
            let places = self.places.entry(portal.into()).or_default();
            places.retain(|o| *o != p);
            places.push(p);
            // Enough for a large campus, and it can't grow forever.
            if places.len() > 50 {
                places.remove(0);
            }
        }
    }

    pub fn been_here(&self, portal: &str, place: Option<&String>) -> bool {
        place.is_some_and(|p| self.places.get(portal).is_some_and(|all| all.contains(p)))
    }
}

/// Decides when to look again and when to warn. Takes the time as input.
#[derive(Debug, Default)]
pub struct Guard {
    strikes: BTreeMap<String, u32>,
    next: BTreeMap<String, u64>,
}

impl Guard {
    pub fn due(&self, portal: &str, now: u64) -> bool {
        // Far ahead only if the clock was moved back.
        self.next.get(portal).is_none_or(|n| now >= *n || n - now > 86_400)
    }

    /// When to look next.
    pub fn next(&self) -> Option<u64> {
        self.next.values().min().copied()
    }

    /// Look again at once, for example after the VPN changed.
    pub fn restart(&mut self) {
        *self = Self::default();
    }

    /// Records one check of the portal.
    pub fn observe(
        &mut self,
        memory: &mut Memory,
        vpn: &str,
        portal: &str,
        reach: Reach,
        every: u64,
        now: u64,
    ) -> Option<Event> {
        let before = memory.permission(vpn, portal);
        let asked = matches!(before, Some(Permission::Waiting | Permission::Unsupported));
        let strikes = self.strikes.entry(portal.into()).or_default();
        let mut event = None;
        match reach {
            Reach::Available => {
                *strikes = 0;
                if before != Some(Permission::Allowed) {
                    memory.set(vpn, portal, Permission::Allowed, 0);
                }
                event = asked.then_some(Event::Works);
            }
            Reach::Unknown => *strikes = 0,
            Reach::Blocked if asked => {}
            Reach::Blocked => {
                *strikes += 1;
                if *strikes >= CONFIRMATIONS {
                    *strikes = 0;
                    memory.set(vpn, portal, Permission::Waiting, now);
                    event = Some(Event::Ask);
                }
            }
        }
        let wait = match memory.known(vpn, portal) {
            _ if *strikes > 0 => CONFIRM_SECONDS,
            Some(k) if k.permission == Permission::Waiting && now.saturating_sub(k.asked_at) < 600 => 60,
            _ => every,
        };
        self.next.insert(portal.into(), now + wait);
        event
    }
}

/// The user declined, or the session ended while still blocked.
pub fn stop(memory: &mut Memory, vpn: &str, portal: &str) -> Option<Event> {
    let k =
        memory.vpns.iter_mut().find(|k| k.vpn == vpn && k.portal == portal && k.permission == Permission::Waiting)?;
    k.permission = Permission::Unsupported;
    Some(Event::Stopped)
}

/// Judges a failed connection. The cause can't be proven, so without evidence
/// the answer is Unknown and nobody is warned.
pub fn judge(error: &NetError, online: bool, been_here: bool) -> Reach {
    match error {
        // The system itself refused.
        NetError::Blocked if been_here || !online => Reach::Blocked,
        // A VPN that is still connecting also looks like this, so it only counts
        // while the internet works, and where the portal is known to be.
        _ if online && been_here => Reach::Blocked,
        _ => Reach::Unknown,
    }
}

/// How to reach a portal: past the VPN, or the normal way.
#[derive(Debug, Clone)]
pub struct Route {
    pub adapter: Option<Adapter>,
    pub address: Option<IpAddr>,
}

impl Route {
    pub fn client(&self, base: &Client) -> Client {
        Client { adapter: self.adapter.clone(), address: self.address, ..base.clone() }
    }
}

/// Opens and closes a connection to the portal, sending no request.
/// `saved` is its last working address, for when the lookup fails.
pub fn probe(p: &Profile, saved: Option<IpAddr>) -> Result<Route, NetError> {
    let url = p.portal_url().map_err(NetError::Protocol)?;
    let (host, port) = (url.host_str().unwrap_or_default(), url.port_or_known_default().unwrap_or(443));
    #[cfg(all(debug_assertions, not(target_os = "android")))]
    if let Some(false) = net::pretend_vpn().map(|(_, open)| open) {
        return Err(NetError::Blocked);
    }
    let client = Client { adapter: net::physical_adapter(p.adapter.as_deref()), ..Client::new(PROBE_TIMEOUT) };
    let mut error = NetError::Connect("no Wi-Fi or cable is connected".into());
    if client.adapter.is_some() {
        match client.reach(host, port) {
            Ok(ip) => return Ok(Route { adapter: client.adapter, address: Some(ip) }),
            Err(e) => error = e,
        }
        if matches!(error, NetError::Dns(_)) && saved.is_some() {
            let client = Client { address: saved, ..client.clone() };
            match client.reach(host, port) {
                Ok(ip) => return Ok(Route { adapter: client.adapter, address: Some(ip) }),
                Err(e) => error = e,
            }
        }
    }
    // Some VPNs make an exception by routing it themselves. A chosen adapter is
    // the user's decision, so it isn't replaced.
    if p.adapter.is_none() && Client::new(PROBE_TIMEOUT).reach(host, port).is_ok() {
        return Ok(Route { adapter: None, address: None });
    }
    Err(error)
}

/// Checks the website past the VPN. `None` if that isn't allowed or possible.
pub fn check_direct(client: &Client, check: &Check) -> Option<Online> {
    if !check.direct {
        return None;
    }
    let adapter = net::physical_adapter(None)?;
    Some(check_online(&Client { adapter: Some(adapter), address: None, ..client.clone() }, check))
}

/// Finds the login page, also when a VPN hides it.
pub fn find_portal(client: &Client, check: &Check) -> Online {
    let normal = check_online(client, check);
    if matches!(normal, Online::Portal(_)) || connected(&net::adapters()).is_none() {
        return normal;
    }
    match check_direct(client, check) {
        Some(Online::Portal(link)) => Online::Portal(link),
        _ => normal,
    }
}

/// Logs in while a VPN is connected, going past it.
pub fn log_in_past(
    client: &Client,
    config: &Config,
    p: &Profile,
    password: &str,
    link: Option<&Url>,
    saved: Option<IpAddr>,
) -> Outcome {
    let route = match probe(p, saved) {
        Ok(r) => r,
        // The firewall's link came through the normal route, so that works.
        Err(_) if link.is_some() => Route { adapter: None, address: None },
        Err(e) => return Outcome::Network(e),
    };
    let through = route.client(client);
    let first = log_in(&through, &config.check, p, password, link);
    // Without the firewall's own link, some portals show no usable form.
    if link.is_none()
        && matches!(first, Outcome::NoForm(_))
        && let Some(Online::Portal(link)) = check_direct(client, &config.check)
        && p.owns(&link)
    {
        return log_in(&through, &config.check, p, password, Some(&link));
    }
    first
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: &str = "https://fw.example.edu:1003";
    const EVERY: u64 = 300;

    fn adapter(label: &str, vpn: bool) -> Adapter {
        Adapter {
            index: 1,
            name: "x".into(),
            label: label.into(),
            about: label.to_lowercase(),
            physical: !vpn,
            vpn,
            gateway: false,
            router: None,
            ipv4: vec![],
            dns: vec![],
        }
    }

    /// Runs checks as they fall due until `until`, and returns what happened when.
    fn run(g: &mut Guard, m: &mut Memory, vpn: &str, reach: Reach, from: u64, until: u64) -> Vec<(u64, Event)> {
        let mut events = Vec::new();
        for t in from..until {
            if g.due(P, t)
                && let Some(e) = g.observe(m, vpn, P, reach, EVERY, t)
            {
                events.push((t - from, e));
            }
        }
        events
    }

    fn blocked() -> (Guard, Memory) {
        let (mut g, mut m) = Default::default();
        assert_eq!(run(&mut g, &mut m, "WARP", Reach::Blocked, 0, 60), [(6, Event::Ask)]);
        (g, m)
    }

    #[test]
    fn one_lost_connection_does_not_warn() {
        let (mut g, mut m) = (Guard::default(), Memory::default());
        assert_eq!(g.observe(&mut m, "WARP", P, Reach::Blocked, EVERY, 0), None);
        assert!(run(&mut g, &mut m, "WARP", Reach::Available, 1, 2000).is_empty());
        assert_eq!(m.permission("WARP", P), Some(Permission::Allowed));
    }

    #[test]
    fn warns_once_then_notices_the_exception() {
        let (mut g, mut m) = blocked();
        assert_eq!(m.permission("WARP", P), Some(Permission::Waiting));
        assert!(run(&mut g, &mut m, "WARP", Reach::Blocked, 60, 5000).is_empty(), "asked twice");
        assert_eq!(run(&mut g, &mut m, "WARP", Reach::Available, 5000, 9000).len(), 1);
        assert_eq!(m.permission("WARP", P), Some(Permission::Allowed));
    }

    #[test]
    fn looks_often_at_first_then_rarely() {
        let (mut g, mut m) = blocked();
        let mut checks = Vec::new();
        for t in 7..2000 {
            if g.due(P, t) {
                g.observe(&mut m, "WARP", P, Reach::Blocked, EVERY, t);
                checks.push(t);
            }
        }
        let gaps: Vec<_> = checks.windows(2).map(|w| w[1] - w[0]).collect();
        assert_eq!((gaps[0], *gaps.last().unwrap()), (60, EVERY));
    }

    #[test]
    fn declined_can_still_recover() {
        let (mut g, mut m) = blocked();
        assert_eq!(stop(&mut m, "WARP", P), Some(Event::Stopped));
        assert_eq!(stop(&mut m, "WARP", P), None, "told twice");
        assert!(run(&mut g, &mut m, "WARP", Reach::Blocked, 60, 3000).is_empty());
        let events = run(&mut g, &mut m, "WARP", Reach::Available, 3000, 4000);
        assert_eq!(events.iter().map(|e| e.1).collect::<Vec<_>>(), [Event::Works]);
    }

    #[test]
    fn an_exception_that_stops_working_asks_again() {
        let (mut g, mut m) = blocked();
        run(&mut g, &mut m, "WARP", Reach::Available, 60, 700);
        let events = run(&mut g, &mut m, "WARP", Reach::Blocked, 1000, 1100);
        assert_eq!(events.iter().map(|e| e.1).collect::<Vec<_>>(), [Event::Ask]);
    }

    #[test]
    fn each_vpn_is_separate() {
        let (mut g, mut m) = blocked();
        stop(&mut m, "WARP", P);
        g.restart();
        assert!(run(&mut g, &mut m, "Mullvad", Reach::Available, 100, 200).is_empty());
        assert_eq!(m.permission("WARP", P), Some(Permission::Unsupported));
        assert_eq!(m.permission("Mullvad", P), Some(Permission::Allowed));
    }

    #[test]
    fn no_warning_where_the_portal_was_never_used() {
        for e in [NetError::Timeout, NetError::Dns("host name not found".into()), NetError::Blocked] {
            assert_eq!(judge(&e, true, false), Reach::Unknown, "{e:?} at home with a VPN on");
            assert_eq!(judge(&e, true, true), Reach::Blocked, "{e:?} on the portal's network");
        }
        assert_eq!(judge(&NetError::Timeout, false, true), Reach::Unknown, "a weak signal");
        assert_eq!(judge(&NetError::Blocked, false, false), Reach::Blocked, "refused by this device");
    }

    #[test]
    fn remembers_where_logins_worked() {
        let mut m = Memory::default();
        for i in 0..60 {
            m.worked(P, None, Some(i.to_string()));
        }
        m.worked(P, None, Some("59".into()));
        assert_eq!(m.places[P].len(), 50);
        assert!(m.been_here(P, Some(&"59".into())) && !m.been_here(P, Some(&"0".into())) && !m.been_here(P, None));
    }

    #[test]
    fn advises_on_known_vpns() {
        // WireGuard names the adapter after the user's tunnel, so only the driver tells.
        let named = Adapter { about: "office wireguard tunnel".into(), ..adapter("office", true) };
        assert!(advice(&[named]).unwrap().contains("Block untunneled traffic"));
        assert!(
            advice(&[adapter("Wi-Fi", false), adapter("ProtonVPN", true)]).unwrap().contains("Allow LAN connections")
        );
        assert_eq!(advice(&[adapter("Some VPN", true)]), None);
        assert_eq!(advice(&[adapter("mullvad", false)]), None, "not a VPN adapter");
    }

    #[test]
    fn names_vpns() {
        for (label, want) in [
            ("CloudflareWARP", "CloudflareWARP"),
            ("tun0", UNKNOWN),
            ("utun4", UNKNOWN),
            ("Ethernet 3", UNKNOWN),
            ("wg0-mullvad", "wg0-mullvad"),
        ] {
            assert_eq!(connected(&[adapter("Wi-Fi", false), adapter(label, true)]).as_deref(), Some(want));
        }
        assert_eq!(connected(&[adapter("Wi-Fi", false)]), None);
    }
}
