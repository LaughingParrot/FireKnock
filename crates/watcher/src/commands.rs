//! What both the watcher program and the Android app can be asked to do.
use fortinet_core::config::{Config, Profile};
use fortinet_core::log::Part;
use fortinet_core::login::{Online, Outcome, log_in};
use fortinet_core::store::{State, Store, now};
use fortinet_core::{credentials, net, vpn};

pub fn find(store: &Store, name: &str) -> Result<(Config, Profile), String> {
    let config = store.config()?;
    let p = config.profile(name).cloned().ok_or_else(|| format!("no network is named \"{name}\""))?;
    Ok((config, p))
}

pub fn set_password(store: &Store, name: &str, password: &str) -> Result<(), String> {
    let (_, p) = find(store, name)?;
    if password.is_empty() {
        return Err("no password was entered".into());
    }
    credentials::save(&p, password)?;
    store.request_login()
}

/// Deletes a password that no network uses any more, such as after a username
/// changed.
pub fn forget(store: &Store, portal: &str, username: &str) -> Result<(), String> {
    let old = Profile { allow_http: true, ..Profile::new("", portal, username) };
    let key = old.credential_key()?;
    if store.config()?.profiles.iter().any(|p| p.credential_key().as_ref() == Ok(&key)) {
        return Ok(());
    }
    credentials::delete(&old)
}

/// Removes a network and its password.
pub fn remove(store: &Store, name: &str) -> Result<(), String> {
    let (mut config, p) = find(store, name)?;
    config.profiles.retain(|o| o.name != p.name);
    store.save_config(&config)?;
    // Another network can have the same portal and username, and so the same password.
    if config.profiles.iter().any(|o| o.credential_key() == p.credential_key()) {
        return Ok(());
    }
    // Some Linux systems have no password store. That mustn't keep the network.
    credentials::delete(&p).map_err(|e| format!("{} was removed, but its password couldn't be deleted: {e}", p.name))
}

/// Returns 0 if logged in, 10 if already online, 11 if rejected, 12 if unreachable
/// and 13 if the portal can't be used.
pub fn login(store: &Store, name: &str) -> Result<(u8, String), String> {
    let (config, p) = find(store, name)?;
    let password = credentials::load(&p)?.ok_or("no password is saved. Use set-password first")?;
    let client = crate::watch::client(&config);
    let link = match vpn::find_portal(&client, &config.check) {
        Online::Yes => {
            return Ok((10, "Already online.".into()));
        }
        Online::Portal(l) => Some(l),
        _ => None,
    };
    let outcome = if vpn::connected(&net::adapters()).is_some() {
        let saved = store.memory().addresses.get(&p.portal).copied();
        vpn::log_in_past(&client, &config, &p, &password, link.as_ref(), saved)
    } else {
        log_in(&client, &config.check, &p, &password, link.as_ref())
    };
    let answer = match outcome {
        Outcome::LoggedIn(_) => {
            vpn::remember(store, &p);
            // The watcher starts from this. While one runs, the file is its own.
            if !store.watcher_running() {
                let time = now();
                let state = State {
                    status: "online".into(),
                    profile: Some(p.name.clone()),
                    logged_in_at: Some(time),
                    expires_at: Some(time + p.session_minutes * 60),
                    ..State::default()
                };
                store.save_state(&state)?;
            }
            (0, format!("Logged in to {}.", p.name))
        }
        Outcome::Rejected => (11, "The portal rejected your username or password.".into()),
        Outcome::Network(e) => (12, format!("Couldn't reach the portal: {e}.")),
        Outcome::Unsupported(e) | Outcome::Unexpected(e) | Outcome::NoForm(e) => (13, format!("Couldn't log in: {e}.")),
    };
    if answer.0 == 0 {
        store.info(Part::Login, &answer.1)
    } else {
        store.warn(Part::Login, &answer.1)
    }
    Ok(answer)
}
