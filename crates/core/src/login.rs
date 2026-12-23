//! The login itself: check, read the portal's form, submit it, confirm.
use crate::config::{Check, Profile};
use crate::http::{Client, Cookies, NetError, Response};
use crate::net::physical_adapter;
use crate::portal::{find_link, needs_other_sign_in, parse_form, says_rejected};
use std::time::Duration;
use url::{Url, form_urlencoded};

#[derive(Debug, Clone, PartialEq)]
pub enum Online {
    Yes,
    /// The firewall answered and pointed at this login page.
    Portal(Url),
    /// Something answered, but not the check website or a Fortinet portal.
    Unclear(String),
    No(NetError),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Holds the keepalive link, if the portal gave one.
    LoggedIn(Option<Url>),
    Rejected,
    /// The portal wants something the app must not or can't do.
    Unsupported(String),
    Unexpected(String),
    /// The page has no Fortinet login form. Holds what was seen.
    NoForm(String),
    Network(NetError),
}

/// Asks the check website whether the internet works.
pub fn check_online(client: &Client, check: &Check) -> Online {
    let url = match Url::parse(&check.url) {
        Ok(u) => u,
        Err(e) => return Online::Unclear(e.to_string()),
    };
    let r = match client.get(&url, &mut Cookies::default()) {
        Ok(r) => r,
        Err(e) => return Online::No(e),
    };
    if r.status == check.status && check.text.as_ref().is_none_or(|t| r.body.contains(t.as_str())) {
        return Online::Yes;
    }
    match link(&r, &url, "fgtauth") {
        Some(portal) => Online::Portal(portal),
        None => Online::Unclear(format!("the check website answered with status {}", r.status)),
    }
}

/// Logs in. `link` is the portal link from [`check_online`]; without it, the
/// profile's own login path is used. The password goes only to the profile's portal.
pub fn log_in(client: &Client, check: &Check, profile: &Profile, password: &str, link_found: Option<&Url>) -> Outcome {
    let portal = match profile.portal_url() {
        Ok(u) => u,
        Err(e) => return Outcome::Unsupported(e),
    };
    let start = match link_found {
        Some(l) => l.clone(),
        None => match portal.join(&profile.login_path) {
            Ok(u) => u,
            Err(e) => return Outcome::Unsupported(format!("login path: {e}")),
        },
    };
    // The confirmation is a normal check, plus one past the VPN if that's allowed.
    let past_vpn = client.adapter.is_some();
    let plain = Client { adapter: None, address: None, ..client.clone() };
    let direct = Client { address: None, ..client.clone() };
    let mut client = Client { certificate: profile.certificate.clone(), ..client.clone() };
    if let Some(name) = &profile.adapter {
        client.adapter = physical_adapter(Some(name));
        if client.adapter.is_none() {
            return Outcome::Network(NetError::Connect(format!("the adapter \"{name}\" isn't connected")));
        }
    }
    let mut cookies = Cookies::default();

    let (page, at) = match open_page(&client, profile, start, &mut cookies) {
        Ok(p) => p,
        Err(o) => return o,
    };
    let Some(form) = parse_form(&page.body) else {
        return if needs_other_sign_in(&page.body) {
            Outcome::Unsupported("this portal uses another sign-in system".into())
        } else {
            Outcome::NoForm(format!("no Fortinet login form (status {})", page.status))
        };
    };
    let Ok(target) = at.join(&form.action) else {
        return Outcome::Unexpected("the login form has an invalid address".into());
    };
    if !profile.owns(&target) {
        return Outcome::Unsupported(
            "the login form sends passwords to a different address, so nothing was sent".into(),
        );
    }

    let user_field = profile.user_field.as_ref().unwrap_or(&form.user_field);
    let password_field = profile.password_field.as_ref().unwrap_or(&form.password_field);
    let mut fields = form.hidden.clone();
    fields.extend(profile.extra_fields.iter().map(|(k, v)| (k.clone(), v.clone())));
    let mut body = form_urlencoded::Serializer::new(String::new());
    for (k, v) in fields.iter().filter(|(k, _)| k != user_field && k != password_field) {
        body.append_pair(k, v);
    }
    let body = body.append_pair(user_field, &profile.username).append_pair(password_field, password).finish();

    let reply = match client.post(&target, &body, &mut cookies) {
        Ok(r) => r,
        Err(e) => return Outcome::Network(e),
    };
    // Opening the keepalive link may be what starts the session.
    let keepalive = link(&reply, &target, "keepalive").filter(|k| profile.owns(k));
    if let Some(k) = &keepalive {
        if let Err(e) = client.get(k, &mut cookies) {
            return Outcome::Network(e);
        }
    } else if parse_form(&reply.body).is_some()
        || says_rejected(&reply.body)
        || link(&reply, &target, "fgtauth").is_some()
    {
        return Outcome::Rejected;
    } else if needs_other_sign_in(&reply.body) {
        return Outcome::Unsupported("this portal asks for a code or another sign-in system".into());
    }

    // The firewall can take a moment to open up.
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(500));
        }
        if (past_vpn && check.direct && check_online(&direct, check) == Online::Yes)
            || check_online(&plain, check) == Online::Yes
        {
            return Outcome::LoggedIn(keepalive);
        }
    }
    if past_vpn && !check.direct && keepalive.is_some() {
        // The VPN needs time to reconnect, and asking past it isn't allowed, so
        // the portal's word has to do.
        return Outcome::LoggedIn(keepalive);
    }
    Outcome::Unexpected(if keepalive.is_some() {
        "the portal accepted the login, but the internet isn't working yet".into()
    } else {
        format!("the portal's answer wasn't recognised (status {})", reply.status)
    })
}

/// Opens the login page, following redirects only within the approved portal.
fn open_page(
    client: &Client,
    profile: &Profile,
    mut url: Url,
    cookies: &mut Cookies,
) -> Result<(Response, Url), Outcome> {
    for _ in 0..4 {
        if !profile.owns(&url) {
            return Err(Outcome::Unsupported("the portal sends logins to a different address".into()));
        }
        let page = client.get(&url, cookies).map_err(Outcome::Network)?;
        let next = match page.header("location") {
            Some(l) if (300..400).contains(&page.status) => url.join(l).ok(),
            _ if parse_form(&page.body).is_none() => link(&page, &url, "fgtauth").filter(|l| *l != url),
            _ => None,
        };
        match next {
            Some(n) => url = n,
            None => return Ok((page, url)),
        }
    }
    Err(Outcome::Unexpected("the portal keeps redirecting".into()))
}

/// A Fortinet link in the redirect header or the page.
fn link(r: &Response, base: &Url, page: &str) -> Option<Url> {
    let found = r.header("location").and_then(|l| find_link(l, page)).or_else(|| find_link(&r.body, page))?;
    base.join(&found).ok()
}
