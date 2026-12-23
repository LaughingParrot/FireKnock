//! The window. It edits settings and shows what the watcher is doing. Checks,
//! logins and passwords belong to the watcher program.
pub mod forms;
#[cfg(not(target_os = "android"))]
mod watcher;
#[cfg(target_os = "android")]
#[path = "watcher_phone.rs"]
pub mod watcher;

slint::include_modules!();

use fortinet_core::config::{Config, Profile};
use fortinet_core::http::{Client, Cookies, NetError};
use fortinet_core::login::Online;
use fortinet_core::portal::parse_form;
use fortinet_core::store::{Store, VpnAction, VpnRequest, duration, now};
use fortinet_core::vpn;
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel, Weak};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use url::Url;

const SHOW: &str = "show-window";

pub fn preset() -> Profile {
    toml::from_str(include_str!("../../../presets/bits-pilani.toml")).expect("the preset is tested")
}

/// Starts the watcher without a window. Used when the user signs in.
pub fn start_in_background() -> Result<(), String> {
    watcher::start()
}

pub fn run() -> Result<(), String> {
    let store = Store::open()?;
    // Android itself keeps to one window.
    #[cfg(not(target_os = "android"))]
    let lock = std::fs::File::create(store.dir.join("window.lock")).map_err(|e| e.to_string())?;
    #[cfg(not(target_os = "android"))]
    if lock.try_lock().is_err() {
        // Bring the open window forward instead.
        return std::fs::write(store.dir.join(SHOW), "").map_err(|e| e.to_string());
    }
    let ui = AppWindow::new().map_err(|e| e.to_string())?;
    // The watcher may have crashed, or an update may have ended it.
    if watcher::autostart() && !store.watcher_running() && store.config().is_ok_and(|c| !c.profiles.is_empty()) {
        let _ = watcher::start(); // if this fails, the window shows that it's off
    }
    let _timer = connect(&ui, store);
    ui.run().map_err(|e| e.to_string())
}

/// Shows an error on the current page, or runs `then`.
fn report<T>(ui: &AppWindow, result: Result<T, String>, then: impl FnOnce(T)) {
    match result {
        Ok(v) => {
            ui.set_error("".into());
            then(v);
        }
        Err(e) => ui.set_error(e.into()),
    }
}

/// Runs slow work away from the window, then `then` back in it.
fn background<T: Send + 'static>(ui: &AppWindow, work: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(AppWindow, T) + Send + 'static) {
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = work();
        let _ = weak.upgrade_in_event_loop(move |ui| then(ui, result));
    });
}

fn refresh(ui: &AppWindow, store: &Store) {
    if std::fs::remove_file(store.dir.join(SHOW)).is_ok() {
        ui.window().set_minimized(false);
        let _ = ui.show();
    }
    // The file can break, and be repaired, while the window is open.
    let ours = ui.get_error().contains(&store.config_path().display().to_string());
    match store.config() {
        Err(e) if ui.get_tab() != Tab::Setup => ui.set_error(e.into()),
        Ok(_) if ours => ui.set_error("".into()),
        _ => {}
    }
    match ui.get_tab() {
        Tab::Status => {
            let config = store.config().unwrap_or_default();
            ui.set_status(forms::status(&config, store.state().as_ref(), &store.memory(), store.watcher_running(), store.paused(), now()));
        }
        Tab::Vpns => {
            let list = forms::vpns(&store.config().unwrap_or_default(), &store.memory());
            // Redrawing an unchanged list would take the focus off its buttons.
            if ui.get_vpns().iter().collect::<Vec<_>>() != list {
                ui.set_vpns(ModelRc::new(VecModel::from(list)));
            }
        }
        Tab::Log => {
            let time = now();
            let ago = |t: u64| if time.saturating_sub(t) < 60 { "Just now".into() } else { format!("{} ago", duration(time - t)) };
            let lines: Vec<_> = store.recent_log(100).into_iter().map(|(t, m)| LogLine { when: ago(t).into(), text: m.into() }).collect();
            ui.set_log(ModelRc::new(VecModel::from(lines)));
        }
        _ => {}
    }
}

fn show_networks(ui: &AppWindow, config: &Config) {
    let list: Vec<_> = config.profiles.iter().map(|p| Network { name: p.name.as_str().into(), portal: p.portal.as_str().into(), enabled: p.enabled }).collect();
    ui.set_networks(ModelRc::new(VecModel::from(list)));
}

fn open_tab(ui: &AppWindow, store: &Store, tab: Tab) {
    ui.set_saved("".into());
    ui.set_password("".into());
    ui.set_advanced(false);
    ui.set_tab(tab);
    report(ui, store.config(), |c| {
        show_networks(ui, &c);
        if tab == Tab::Settings {
            ui.set_settings(forms::settings(&c));
            ui.set_autostart(watcher::autostart());
        }
    });
    refresh(ui, store);
}

fn open_setup(ui: &AppWindow) {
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
    let page = portal.join(&path).map_err(|e| NetError::Protocol(e.to_string())).and_then(|u| adapter_client.get(&u, &mut Cookies::default()));
    let mut warning = String::new();
    match page {
        Ok(p) if parse_form(&p.body).is_none() => warning = "This address answered, but not with a FortiGate login page. That can be normal while you're logged in.".into(),
        Ok(_) => {}
        Err(NetError::Certificate { fingerprint, .. }) => {
            found.certificate = "Not trusted by your system".into();
            found.fingerprint = fingerprint.into();
            warning = "Many FortiGates use their own certificate. Approve it only on the real network: if someone is imitating the portal, they could read your password.".into();
        }
        Err(e) => {
            found.certificate = "Not checked".into();
            warning = format!("Couldn't reach this portal: {e}. You may be on another network.");
        }
    }
    if http {
        found.certificate = "Not encrypted".into();
        warning = format!("This portal isn't encrypted, so others on the network could read your password. {warning}").trim().into();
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
            let route = vpn::connected(&fortinet_core::net::adapters()).and_then(|_| vpn::probe(&p, None).ok());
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

/// Saves the network turned off, so the watcher can't use it before it's tested.
fn save_new(store: &Store, found: &Found, username: &str, shared: &RefCell<Option<Profile>>, made: &RefCell<Option<String>>) -> Result<String, String> {
    let mut config = store.config()?;
    let name = found.name.trim().to_string();
    let old = made.borrow().as_ref().and_then(|name| config.profile(name).cloned());
    if let Some(old) = &old {
        config.profiles.retain(|p| p.name != old.name);
    }
    if config.profile(&name).is_some() {
        return Err(format!("You already have a network named {name}. Choose another name."));
    }
    let mut p = Profile::new(&name, &found.portal, username.trim());
    // Settings shared by someone else come before the preset.
    let base = shared.borrow().clone().into_iter().chain([preset()]).find(|b| Url::parse(&found.portal).is_ok_and(|u| b.owns(&u)));
    if let Some(base) = base {
        p = Profile { name: name.clone(), username: p.username, ..base };
    }
    p.enabled = false;
    p.allow_http = found.portal.starts_with("http://");
    p.certificate = Some(found.fingerprint.to_string()).filter(|f| !f.is_empty());
    config.profiles.push(p);
    store.save_config(&config)?;
    *made.borrow_mut() = Some(name.clone());
    if let Some(old) = old.filter(|o| o.username != username.trim() || o.portal != found.portal.as_str()) {
        watcher::forget(&old.portal, &old.username)?;
    }
    Ok(name)
}

fn set_enabled(store: &Store, name: &str, on: bool) -> Result<Config, String> {
    let mut config = store.config()?;
    config.profiles.iter_mut().filter(|p| p.name == name).for_each(|p| p.enabled = on);
    store.save_config(&config)?;
    Ok(config)
}

/// Connects every button. Keep the returned timer for as long as the window is open.
pub fn connect(ui: &AppWindow, store: Store) -> Timer {
    let weak: Weak<AppWindow> = ui.as_weak();
    ui.set_phone(cfg!(target_os = "android"));
    ui.set_version(env!("CARGO_PKG_VERSION").into());
    // The network made by the setup that is open now, if any.
    let made: Rc<RefCell<Option<String>>> = Rc::default();
    // The network someone shared, if the setup started from one.
    let shared: Rc<RefCell<Option<Profile>>> = Rc::default();

    // Gives each callback its own handles to the window and the store.
    macro_rules! on {
        ($event:ident, |$ui:ident, $store:ident $(, $arg:ident)*| $body:expr) => {{
            let (weak, $store) = (weak.clone(), store.clone());
            ui.$event(move |$($arg),*| {
                let Some($ui) = weak.upgrade() else { return };
                $body
            });
        }};
    }

    on!(on_open_tab, |ui, store, tab| open_tab(&ui, &store, tab));
    on!(on_login_now, |ui, store| report(&ui, store.request_login(), |()| ()));
    on!(on_set_paused, |ui, store, on| report(&ui, store.set_paused(on), |()| refresh(&ui, &store)));
    on!(on_vpn_action, |ui, store, action, name, portal| {
        let r = VpnRequest { action: [VpnAction::CheckAgain, VpnAction::DontUse, VpnAction::Forget][action as usize], vpn: name.into(), portal: portal.into() };
        let result = if store.watcher_running() {
            store.request_vpn(&r)
        } else {
            // Only "Reset" can be pressed while nothing is running.
            let mut memory = store.memory();
            memory.forget(&r.vpn, &r.portal);
            store.save_memory(&memory)
        };
        report(&ui, result, |()| {
            if r.action == VpnAction::CheckAgain {
                ui.set_saved("Checking. This message goes away once the portal can be reached.".into());
            }
        });
    });
    on!(on_start_watcher, |ui, store| {
        let result = store.set_paused(false).and_then(|()| watcher::start());
        report(&ui, result, |()| refresh(&ui, &store));
    });
    on!(on_save_password, |ui, store, password| {
        let name = store.state().and_then(|s| s.profile).unwrap_or_default();
        background(&ui, move || watcher::set_password(&name, &password), |ui, r| report(&ui, r, |()| ()));
    });
    on!(on_toggle_network, |ui, store, name, on| report(&ui, set_enabled(&store, &name, on), |c| show_networks(&ui, &c)));
    on!(on_edit_network, |ui, store, name| {
        report(&ui, store.config().and_then(|c| c.profile(&name).cloned().ok_or("This network was removed.".into())), |p| {
            open_tab(&ui, &store, Tab::Edit);
            ui.set_network(forms::network(&p));
        });
    });
    on!(on_save_network, |ui, store| {
        let form = ui.get_network();
        let password = ui.get_password();
        let result = store.config().and_then(|mut c| {
            let (old, new) = forms::apply_network(&mut c, &form)?;
            if password.is_empty() && old.credential_key().ok() != new.credential_key().ok() {
                return Err("Enter the password again, because the address or username changed.".into());
            }
            store.save_config(&c)?;
            if !password.is_empty() {
                watcher::set_password(&new.name, &password)?;
            }
            if old.credential_key().ok() == new.credential_key().ok() { Ok(()) } else { watcher::forget(&old.portal, &old.username) }
        });
        report(&ui, result, |()| open_tab(&ui, &store, Tab::Networks));
    });
    on!(on_remove_network, |ui, store, name| {
        let result = watcher::remove(&name);
        // It can be gone even if deleting its password failed.
        if store.config().is_ok_and(|c| c.profile(&name).is_none()) {
            open_tab(&ui, &store, Tab::Networks);
        }
        report(&ui, result, |()| ());
    });
    on!(on_save_settings, |ui, store| {
        ui.set_saved("".into());
        let result = store.config().and_then(|mut c| {
            forms::apply_settings(&mut c, &ui.get_settings())?;
            store.save_config(&c)
        });
        report(&ui, result, |()| ui.set_saved("Saved".into()));
    });
    on!(on_default_settings, |ui, _store| {
        ui.set_settings(forms::settings(&Config::default()));
        ui.set_saved("Press Save to keep these".into());
    });
    on!(on_set_autostart, |ui, _store, on| report(&ui, watcher::set_autostart(on), |()| ui.set_autostart(on)));

    {
        let (weak, made) = (weak.clone(), made.clone());
        ui.on_add_network(move || {
            made.take();
            open_setup(&weak.unwrap());
        });
    }
    on!(on_detect, |ui, store| {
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
                Online::Yes => back_to(&ui, Step::Find, "You're already online, so there's no login page to find. Use the preset or type the address."),
                Online::Unclear(_) => back_to(&ui, Step::Find, "This network answered, but not with a FortiGate login page."),
                Online::No(e) => back_to(&ui, Step::Find, &format!("Couldn't check this network: {e}.")),
            },
        );
    });
    on!(on_use_preset, |ui, store| match preset().portal_url() {
        Ok(u) => look_at(&ui, &store, u),
        Err(e) => ui.set_error(e.into()),
    });
    {
        let shared = shared.clone();
        on!(on_use_address, |ui, store, text| {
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
    on!(on_approve, |ui, _store| {
        ui.set_can_skip(false);
        back_to(&ui, Step::SignIn, "");
    });
    {
        let (made, shared) = (made.clone(), shared.clone());
        on!(on_test_login, |ui, store| {
            let (found, username, password) = (ui.get_found(), ui.get_username(), ui.get_password());
            if username.is_empty() || password.is_empty() || ui.get_step() == Step::Busy {
                return;
            }
            report(&ui, save_new(&store, &found, &username, &shared, &made), |name| {
                ui.set_busy_text("Testing your login".into());
                ui.set_step(Step::Busy);
                let store = store.clone();
                background(
                    &ui,
                    move || {
                        watcher::set_password(&name, &password)?;
                        let result = watcher::login(&name)?;
                        if result.0 == 0 || result.0 == 10 {
                            set_enabled(&store, &name, true)?;
                        }
                        Ok((name, result))
                    },
                    |ui, result: Result<(String, (i32, String)), String>| match result {
                        Ok((name, (0, _))) => done(&ui, "Login works", &format!("You are online through {name}.")),
                        Ok((name, (10, _))) => done(&ui, "Saved", &format!("You're already online, so the login couldn't be tested. {name} will be used when a login is needed.")),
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
        on!(on_skip_test, |ui, store| {
            // Save again, in case the details changed after the test.
            let password = ui.get_password();
            let result = save_new(&store, &ui.get_found(), &ui.get_username(), &shared, &made).and_then(|name| {
                watcher::set_password(&name, &password)?;
                set_enabled(&store, &name, true).map(|_| name)
            });
            report(&ui, result, |name| done(&ui, "Saved", &format!("{name} hasn't been tested yet. It will be used when its login page appears.")));
        });
    }
    {
        let made = made.clone();
        on!(on_cancel_setup, |ui, store| {
            let result = made.take().map_or(Ok(()), |name| watcher::remove(&name));
            let empty = store.config().is_ok_and(|c| c.profiles.is_empty());
            if empty { open_setup(&ui) } else { open_tab(&ui, &store, Tab::Networks) }
            report(&ui, result, |()| ());
        });
    }
    on!(on_finish, |ui, store| {
        made.take();
        let result = watcher::set_autostart(ui.get_autostart()).and_then(|()| store.set_paused(false)).and_then(|()| if store.watcher_running() { Ok(()) } else { watcher::start() });
        report(&ui, result, |()| open_tab(&ui, &store, Tab::Status));
    });

    background(ui, watcher::old_version_starts, |ui, starts| ui.set_old_version(starts));
    match store.config() {
        Ok(c) if c.profiles.is_empty() => open_setup(ui),
        _ => open_tab(ui, &store, Tab::Status),
    }
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        if let Some(ui) = weak.upgrade() {
            refresh(&ui, &store);
        }
    });
    timer
}

fn done(ui: &AppWindow, title: &str, text: &str) {
    ui.set_password("".into());
    ui.set_autostart(true);
    ui.set_done_title(title.into());
    ui.set_done_text(text.into());
    back_to(ui, Step::Done, "");
}
