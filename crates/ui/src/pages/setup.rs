//! Setting up a network: find the portal, approve it, sign in and test the login.
use super::{background, networks, open_tab, show_result};
use crate::{AppWindow, Found, Step, Tab, forms, preset, watcher};
use fireknock_core::config::{Config, Profile};
use fireknock_core::http::{Client, Cookies, NetError};
use fireknock_core::login::Online;
use fireknock_core::portal::parse_form;
use fireknock_core::store::Store;
use fireknock_core::vpn;
use slint::ComponentHandle;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use url::Url;

/// Connects this page's buttons.
pub fn connect(window: &AppWindow, data: &Store) {
    // The network made by the setup that is open now, if any.
    let made: Rc<RefCell<Option<String>>> = Rc::default();
    // The network someone shared, if the setup started from one.
    let shared: Rc<RefCell<Option<Profile>>> = Rc::default();
    {
        let made = made.clone();
        on!(window, data, on_add_network, |ui, _store| {
            made.take();
            open(&ui);
        });
    }
    on!(window, data, on_detect, |ui, store| {
        ui.set_error("".into());
        ui.set_busy_text("Looking for a portal".into());
        ui.set_step(Step::Busy);
        let (s, store) = (store.clone(), store.clone());
        background(
            &ui,
            move || {
                let c = s.config().unwrap_or_default();
                vpn::find_portal(&Client::new(Duration::from_secs(c.timing.timeout_seconds)), &c.check)
            },
            move |ui, online| match online {
                Online::Portal(link) => match forms::portal_address(link.as_str()) {
                    Ok(portal) => look_at(&ui, &store, portal),
                    Err(e) => back_to(&ui, Step::Find, &e),
                },
                Online::Yes => back_to(
                    &ui,
                    Step::Find,
                    "You're already online, so there's no login page to find. Use the preset or type the address.",
                ),
                Online::Unclear(_) => {
                    back_to(&ui, Step::Find, "This network answered, but not with a Fortinet login page.")
                }
                Online::No(e) => back_to(&ui, Step::Find, &format!("Couldn't check this network: {e}.")),
            },
        );
    });
    on!(window, data, on_use_preset, |ui, store| match preset().portal_url() {
        Ok(u) => look_at(&ui, &store, u),
        Err(e) => ui.set_error(e.into()),
    });
    {
        let shared = shared.clone();
        on!(window, data, on_use_address, |ui, store, text| {
            shared.take();
            let portal = if text.trim_start().starts_with('{') {
                Profile::from_shared(&text).and_then(|p| {
                    let portal = p.portal_url()?;
                    shared.replace(Some(p));
                    Ok(portal)
                })
            } else {
                forms::portal_address(&text)
            };
            match portal {
                Ok(u) => look_at(&ui, &store, u),
                Err(e) => ui.set_error(e.into()),
            }
        });
    }
    on!(window, data, on_approve, |ui, _store| {
        ui.set_can_skip(false);
        back_to(&ui, Step::SignIn, "");
    });
    {
        let (made, shared) = (made.clone(), shared.clone());
        on!(window, data, on_test_login, |ui, store| {
            let (found, username, password) = (ui.get_found(), ui.get_username(), ui.get_password());
            if username.is_empty() || password.is_empty() || ui.get_step() == Step::Busy {
                return;
            }
            show_result(&ui, save_new(&store, &found, &username, &shared, &made), |name| {
                ui.set_busy_text("Testing your login".into());
                ui.set_step(Step::Busy);
                let store = store.clone();
                background(
                    &ui,
                    move || {
                        watcher::set_password(&name, &password)?;
                        let result = watcher::login(&name)?;
                        if result.0 == 0 || result.0 == 10 {
                            networks::set_enabled(&store, &name, true)?;
                        }
                        Ok((name, result))
                    },
                    |ui, result: Result<(String, (i32, String)), String>| match result {
                        Ok((name, (0, _))) => done(&ui, "Login works", &format!("You are online through {name}.")),
                        Ok((name, (10, _))) => done(
                            &ui,
                            "Saved",
                            &format!(
                                "You're already online, so the login couldn't be tested. {name} will be used when a login is needed."
                            ),
                        ),
                        Ok((_, (11, text))) => {
                            ui.set_can_skip(false);
                            ui.set_password("".into());
                            back_to(&ui, Step::SignIn, &text);
                        }
                        Ok((_, (_, text))) => {
                            ui.set_can_skip(true);
                            back_to(&ui, Step::SignIn, &text);
                        }
                        Err(e) => back_to(&ui, Step::SignIn, &e),
                    },
                );
            });
        });
    }
    {
        let (made, shared) = (made.clone(), shared.clone());
        on!(window, data, on_skip_test, |ui, store| {
            // Save again, in case the details changed after the test.
            let password = ui.get_password();
            let result = save_new(&store, &ui.get_found(), &ui.get_username(), &shared, &made).and_then(|name| {
                watcher::set_password(&name, &password)?;
                networks::set_enabled(&store, &name, true).map(|_| name)
            });
            show_result(&ui, result, |name| {
                done(
                    &ui,
                    "Saved",
                    &format!("{name} hasn't been tested yet. It will be used when its login page appears."),
                )
            });
        });
    }
    {
        let made = made.clone();
        on!(window, data, on_cancel_setup, |ui, store| {
            let result = made.take().map_or(Ok(()), |name| watcher::remove(&name));
            let empty = store.config().is_ok_and(|c| c.profiles.is_empty());
            if empty {
                open(&ui)
            } else {
                open_tab(&ui, &store, Tab::Networks)
            }
            show_result(&ui, result, |()| ());
        });
    }
    on!(window, data, on_finish, |ui, store| {
        made.take();
        let result = watcher::set_autostart(ui.get_autostart())
            .and_then(|()| store.set_paused(false))
            .and_then(|()| if store.watcher_running() { Ok(()) } else { watcher::start() });
        show_result(&ui, result, |()| open_tab(&ui, &store, Tab::Status));
    });
}

pub fn open(ui: &AppWindow) {
    ui.set_error("".into());
    ui.set_can_skip(false);
    for clear in [AppWindow::set_password, AppWindow::set_username, AppWindow::set_address] {
        clear(ui, "".into());
    }
    ui.set_step(Step::Find);
    ui.set_tab(Tab::Setup);
}

/// Looks at a portal without sending any login.
fn inspect(config: &Config, portal: &Url, adapter_client: Client) -> Found {
    let known = preset();
    let is_preset = known.owns(portal);
    let http = portal.scheme() == "http";
    let address = portal.origin().ascii_serialization();
    let mut found = Found {
        address: address.split("://").last().unwrap_or(&address).into(),
        portal: address.as_str().into(),
        name: if is_preset { known.name.as_str().into() } else { portal.host_str().unwrap_or_default().into() },
        certificate: "Trusted by your system".into(),
        ..Default::default()
    };
    // The same portal added before may use another login path.
    let path = config.profiles.iter().find(|p| p.owns(portal)).map_or(known.login_path, |p| p.login_path.clone());
    let page = portal
        .join(&path)
        .map_err(|e| NetError::Protocol(e.to_string()))
        .and_then(|u| adapter_client.get(&u, &mut Cookies::default()));
    let mut warning = String::new();
    match page {
        Ok(p) if parse_form(&p.body).is_none() => {
            warning =
                "This address answered, but not with a Fortinet login page. That can be normal while you're logged in."
                    .into()
        }
        Ok(_) => {}
        Err(NetError::Certificate { fingerprint, .. }) => {
            found.certificate = "Not trusted by your system".into();
            found.fingerprint = fingerprint.into();
            warning = "Many Fortinet portals use their own certificate. Approve it only on the real network: if someone is imitating the portal, they could read your password.".into();
        }
        Err(e) => {
            found.certificate = "Not checked".into();
            warning = format!("Couldn't reach this portal: {e}. You may be on another network.");
        }
    }
    if http {
        found.certificate = "Not encrypted".into();
        warning = format!("This portal isn't encrypted, so others on the network could read your password. {warning}")
            .trim()
            .into();
    }
    found.warning = warning.into();
    found
}

fn look_at(ui: &AppWindow, store: &Store, portal: Url) {
    ui.set_error("".into());
    ui.set_busy_text("Looking at the portal".into());
    ui.set_step(Step::Busy);
    let store = store.clone();
    background(
        ui,
        move || {
            let config = store.config().unwrap_or_default();
            let client = Client::new(Duration::from_secs(config.timing.timeout_seconds));
            let mut p = Profile::new("", &portal.origin().ascii_serialization(), "");
            p.allow_http = true; // this only looks, and the window warns about it
            // Past a VPN if there is one, as the login itself will go.
            let route = vpn::connected(&fireknock_core::net::adapters()).and_then(|_| vpn::probe(&p, None).ok());
            inspect(&config, &portal, route.map_or(client.clone(), |r| r.client(&client)))
        },
        |ui, found| {
            ui.set_found(found);
            ui.set_step(Step::Confirm);
        },
    );
}

fn back_to(ui: &AppWindow, step: Step, error: &str) {
    ui.set_error(error.into());
    ui.set_step(step);
}

/// The network the user described. It's turned off, so the watcher can't use it before
/// it's tested.
fn described(found: &Found, username: &str, shared: Option<Profile>) -> Profile {
    let (name, username) = (found.name.trim(), username.trim());
    let portal = Url::parse(&found.portal);
    // Settings shared by someone else come before the preset.
    let base = shared.into_iter().chain([preset()]).find(|b| portal.as_ref().is_ok_and(|u| b.owns(u)));
    Profile {
        name: name.into(),
        username: username.into(),
        enabled: false,
        allow_http: found.portal.starts_with("http://"),
        certificate: Some(found.fingerprint.to_string()).filter(|f| !f.is_empty()),
        ..base.unwrap_or_else(|| Profile::new(name, &found.portal, username))
    }
}

/// Saves the described network, in place of the one this setup made before.
fn save_new(
    store: &Store,
    found: &Found,
    username: &str,
    shared: &RefCell<Option<Profile>>,
    made: &RefCell<Option<String>>,
) -> Result<String, String> {
    let new = described(found, username, shared.borrow().clone());
    let name = new.name.clone();
    let old = store.change(|c| {
        let old = made.borrow().as_ref().and_then(|name| c.profile(name).cloned());
        if let Some(old) = &old {
            c.profiles.retain(|p| p.name != old.name);
        }
        if c.profile(&name).is_some() {
            return Err(format!("You already have a network named {name}. Choose another name."));
        }
        c.profiles.push(new);
        Ok(old)
    })?;
    *made.borrow_mut() = Some(name.clone());
    if let Some(old) = old.filter(|o| o.username != username.trim() || o.portal != found.portal.as_str()) {
        watcher::forget(&old.portal, &old.username)?;
    }
    Ok(name)
}

fn done(ui: &AppWindow, title: &str, text: &str) {
    ui.set_password("".into());
    ui.set_autostart(true);
    ui.set_done_title(title.into());
    ui.set_done_text(text.into());
    back_to(ui, Step::Done, "");
}
