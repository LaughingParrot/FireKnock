//! The window. It edits settings and shows what the watcher is doing. Checks,
//! logins and passwords belong to the watcher program.
pub mod forms;
pub mod palette;
#[cfg(not(target_os = "android"))]
pub mod tray;
#[cfg(not(target_os = "android"))]
mod watcher;
#[cfg(target_os = "android")]
#[path = "watcher_phone.rs"]
pub mod watcher;

slint::include_modules!();

use fireknock_core::config::{Config, Profile, Theme as Choice};
use fireknock_core::crash::{self, Crash};
use fireknock_core::http::{Client, Cookies, NetError};
use fireknock_core::log::{Level, Part};
use fireknock_core::login::Online;
use fireknock_core::portal::parse_form;
use fireknock_core::report::{self, Decision, Feedback};
use fireknock_core::store::{Store, VpnAction, VpnRequest, now};
use fireknock_core::{health, log, vpn};
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel, Weak};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};
use url::Url;

const SHOW: &str = "show-window";
const PROGRAM: &str = "window";

pub fn preset() -> Profile {
    toml::from_str(include_str!("../../../presets/bits-pilani.toml")).expect("the preset is tested")
}

/// Starts the watcher and shows only the tray icon. Used when the user signs in.
#[cfg(not(target_os = "android"))]
pub fn start_in_background() -> Result<(), String> {
    watcher::start()?;
    let store = Store::open()?;
    crash::catch(&store.dir, PROGRAM);
    open(&store, false)
}

/// Opens the window. If that fails, the user finds out through the watcher.
pub fn run() -> Result<(), String> {
    let store = Store::open()?;
    crash::catch(&store.dir, PROGRAM);
    open(&store, true)
        .inspect_err(|e| crash::problem(&store.dir, PROGRAM, Part::Window, &format!("couldn't open the window: {e}")))
}

#[cfg(target_os = "android")]
fn open(store: &Store, _: bool) -> Result<(), String> {
    let _session = crash::Session::start(&store.dir, PROGRAM);
    let ui = AppWindow::new().map_err(|e| e.to_string())?;
    revive(store);
    let _timer = connect(&ui, store.clone());
    // Android watches for freezes itself, and stops hidden windows.
    ui.run().map_err(|e| e.to_string())?;
    store.info(Part::Window, "closed");
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn open(store: &Store, with_window: bool) -> Result<(), String> {
    let lock = std::fs::File::create(store.dir.join("window.lock")).map_err(|e| e.to_string())?;
    if lock.try_lock().is_err() {
        // Bring the open window forward instead.
        return if with_window { std::fs::write(store.dir.join(SHOW), "").map_err(|e| e.to_string()) } else { Ok(()) };
    }
    let _session = crash::Session::start(&store.dir, PROGRAM);
    if with_window {
        revive(store);
    }
    tray::run(store, with_window)
}

/// The watcher may have crashed, or an update may have ended it.
fn revive(store: &Store) {
    if store.agreed()
        && watcher::autostart()
        && !store.watcher_running()
        && store.config().is_ok_and(|c| !c.profiles.is_empty())
    {
        let _ = watcher::start(); // if this fails, the window shows that it's off
    }
}

#[cfg(not(target_os = "android"))]
thread_local!(static TITLE_BAR: std::cell::Cell<Option<Choice>> = const { std::cell::Cell::new(None) });

pub fn put_colors(theme: &Theme, c: &palette::Colors) {
    theme.set_bg(c.bg);
    theme.set_raised(c.raised);
    theme.set_line(c.line);
    theme.set_edge(c.edge);
    theme.set_text(c.text);
    theme.set_soft(c.soft);
    theme.set_accent(c.accent);
}

/// Colours the window as chosen. The title bar and Android's own bars don't
/// follow by themselves.
fn paint(ui: &AppWindow, choice: Choice) {
    use slint::language::ColorScheme;
    #[allow(unused_mut)]
    let mut scheme = match choice {
        Choice::System => ColorScheme::Unknown,
        Choice::Light => ColorScheme::Light,
        Choice::Dark => ColorScheme::Dark,
    };
    #[cfg(not(target_os = "android"))]
    {
        use slint::winit_030::{WinitWindowAccessor, winit::window::Theme as Bar};
        let bar = match choice {
            Choice::System => None,
            Choice::Light => Some(Bar::Light),
            Choice::Dark => Some(Bar::Dark),
        };
        let now = ui.window().with_winit_window(|w| {
            if TITLE_BAR.replace(Some(choice)) != Some(choice) {
                w.set_theme(bar);
            }
            w.theme()
        });
        // Slint can still remember an earlier choice as the system's.
        if choice == Choice::System {
            scheme = match now.flatten() {
                Some(Bar::Dark) => ColorScheme::Dark,
                Some(Bar::Light) => ColorScheme::Light,
                None => ColorScheme::Unknown,
            };
        }
    }
    let theme = ui.global::<Theme>();
    if theme.get_choice() != scheme {
        theme.set_choice(scheme);
    }
    let seed = if ui.get_system_colors() { theme.get_seed() } else { palette::OWN };
    let c = palette::derive(seed, theme.get_dark());
    if theme.get_bg() != c.bg || theme.get_accent() != c.accent {
        put_colors(&theme, &c);
    }
    #[cfg(target_os = "android")]
    watcher::color_bars(theme.get_dark());
}

/// Shows an error on the current page, or runs `then`.
fn show_result<T>(ui: &AppWindow, result: Result<T, String>, then: impl FnOnce(T)) {
    match result {
        Ok(v) => {
            ui.set_error("".into());
            then(v);
        }
        Err(e) => {
            log::note(Level::Warn, Part::Window, &format!("shown to the user: {e}"));
            ui.set_error(e.into());
        }
    }
}

/// Puts a list in the window only if it changed. Redrawing the same list would
/// take the focus off its buttons.
fn put<T: Clone + PartialEq + 'static>(old: ModelRc<T>, new: Vec<T>, set: impl FnOnce(ModelRc<T>)) {
    if old.iter().collect::<Vec<_>>() != new {
        set(ModelRc::new(VecModel::from(new)));
    }
}

/// Runs slow work away from the window, then `then` back in it.
fn background<T: Send + 'static>(
    ui: &AppWindow,
    work: impl FnOnce() -> T + Send + 'static,
    then: impl FnOnce(AppWindow, T) + Send + 'static,
) {
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = work();
        let _ = weak.upgrade_in_event_loop(move |ui| then(ui, result));
    });
}

fn refresh(ui: &AppWindow, store: &Store) {
    crash::beat("showing the window");
    paint(ui, choice(ui.get_look())); // the system's colours can change
    if std::fs::remove_file(store.dir.join(SHOW)).is_ok() {
        ui.window().set_minimized(false);
        let _ = ui.show();
    }
    // The file can break, and be repaired, while the window is open.
    let ours = ui.get_error().contains(&store.config_path().display().to_string());
    let settings = store.config();
    let broken = settings.as_ref().err().cloned();
    put(ui.get_reports(), forms::reports(&waiting(store, &settings), now()), |m| ui.set_reports(m));
    match settings {
        // This page shows only its own errors.
        _ if ui.get_tab() == Tab::Erase => {}
        Err(e) if !matches!(ui.get_tab(), Tab::Setup | Tab::Welcome) => ui.set_error(e.into()),
        Ok(_) if ours => ui.set_error("".into()),
        _ => {}
    }
    // The side bar shows the status next to every page.
    if !matches!(ui.get_tab(), Tab::Setup | Tab::Welcome) {
        let config = store.config().unwrap_or_default();
        ui.set_status(forms::status(
            &config,
            store.state().as_ref(),
            &store.memory(),
            store.watcher_running(),
            store.paused(),
            now(),
        ));
    }
    match ui.get_tab() {
        Tab::Networks => {
            put(ui.get_vpns(), forms::vpns(&store.config().unwrap_or_default(), &store.memory()), |m| ui.set_vpns(m))
        }
        Tab::Activity => {
            put(
                ui.get_health(),
                forms::health(&health::load(&store.dir), store.watcher_running(), broken.as_deref(), now()),
                |m| ui.set_health(m),
            );
            put(ui.get_log(), forms::log(log::recent(&store.dir, 1000), ui.get_only_problems(), now()), |m| {
                ui.set_log(m)
            });
        }
        _ => {}
    }
}

fn choice(look: Look) -> Choice {
    match look {
        Look::System => Choice::System,
        Look::Light => Choice::Light,
        Look::Dark => Choice::Dark,
    }
}

/// Crashes and problems to ask about. None if the user turned that off.
fn waiting(store: &Store, settings: &Result<Config, String>) -> Vec<Crash> {
    type Read = (std::path::PathBuf, [Option<SystemTime>; 2], Instant, Vec<Crash>);
    thread_local!(static LAST: RefCell<Option<Read>> = const { RefCell::new(None) });
    if settings.as_ref().is_ok_and(|c| !c.problem_reports) {
        return vec![];
    }
    let changed = report::changed_at(&store.dir);
    LAST.with_borrow_mut(|last| {
        // Now and then anyway, in case a file was still being written.
        if let Some((dir, at, read, list)) = last
            && *dir == store.dir
            && *at == changed
            && read.elapsed() < Duration::from_secs(15)
        {
            return list.clone();
        }
        let list = report::pending(&store.dir);
        *last = Some((store.dir.clone(), changed, Instant::now(), list.clone()));
        list
    })
}

/// Opens GitHub with an issue filled in.
fn open_issue(ui: &AppWindow, title: &str, text: &str) -> Result<(), String> {
    let (link, cut) = report::issue_link(title, text);
    if cut {
        ui.invoke_copy_text(text.into());
    }
    watcher::open_link(&link)
        .map_err(|e| format!("Couldn't open your browser: {e}. You can copy the text and send it another way."))?;
    log::note(Level::Info, Part::Window, "opened GitHub with a filled-in issue");
    ui.set_saved(
        if cut {
            "GitHub opened. The text was too long for the link, so paste it there from your clipboard."
        } else {
            "GitHub opened in your browser. Submit it there to send it."
        }
        .into(),
    );
    Ok(())
}

fn show_networks(ui: &AppWindow, config: &Config) {
    let list: Vec<_> = config
        .profiles
        .iter()
        .map(|p| Network { name: p.name.as_str().into(), portal: p.portal.as_str().into(), enabled: p.enabled })
        .collect();
    ui.set_networks(ModelRc::new(VecModel::from(list)));
}

fn open_tab(ui: &AppWindow, store: &Store, tab: Tab) {
    ui.set_saved("".into());
    ui.set_password("".into());
    ui.set_advanced(false);
    ui.set_tab(tab);
    show_result(ui, store.config(), |c| {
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

/// Saves the network turned off, so the watcher can't use it before it's tested.
fn save_new(
    store: &Store,
    found: &Found,
    username: &str,
    shared: &RefCell<Option<Profile>>,
    made: &RefCell<Option<String>>,
) -> Result<String, String> {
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
    let base = shared
        .borrow()
        .clone()
        .into_iter()
        .chain([preset()])
        .find(|b| Url::parse(&found.portal).is_ok_and(|u| b.owns(&u)));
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
    #[cfg(not(target_os = "android"))]
    TITLE_BAR.set(None); // a new window starts with the system's
    ui.set_version(env!("CARGO_PKG_VERSION").into());
    // The network made by the setup that is open now, if any.
    let made: Rc<RefCell<Option<String>>> = Rc::default();
    // The network someone shared, if the setup started from one.
    let shared: Rc<RefCell<Option<Profile>>> = Rc::default();
    // The crash or problem whose report is open.
    let reading: Rc<RefCell<Option<Crash>>> = Rc::default();
    let config = store.config().unwrap_or_default();
    ui.set_system_colors(config.system_colors);
    ui.set_check_website(
        Url::parse(&config.check.url).ok().and_then(|u| u.host_str().map(Into::into)).unwrap_or_default(),
    );
    let look = match config.theme {
        Choice::System => Look::System,
        Choice::Light => Look::Light,
        Choice::Dark => Look::Dark,
    };
    ui.set_look(look);
    paint(ui, choice(look));
    if !cfg!(target_os = "android") {
        // Only this computer's own apps can open them on a phone.
        ui.set_log_folder(store.dir.display().to_string().into());
    }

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
    on!(on_login_now, |ui, store| show_result(&ui, store.request_login(), |()| ()));
    on!(on_set_paused, |ui, store, on| show_result(&ui, store.set_paused(on), |()| refresh(&ui, &store)));
    on!(on_vpn_action, |ui, store, action, name, portal| {
        let r = VpnRequest {
            action: [VpnAction::CheckAgain, VpnAction::DontUse, VpnAction::Forget][action as usize],
            vpn: name.into(),
            portal: portal.into(),
        };
        let result = if store.watcher_running() {
            store.request_vpn(&r)
        } else {
            // Only "Reset" can be pressed while nothing is running.
            let mut memory = store.memory();
            memory.forget(&r.vpn, &r.portal);
            store.save_memory(&memory)
        };
        show_result(&ui, result, |()| {
            if r.action == VpnAction::CheckAgain {
                ui.set_saved("Checking. This message goes away once the portal can be reached.".into());
            }
        });
    });
    on!(on_start_watcher, |ui, store| {
        let result = store.set_paused(false).and_then(|()| watcher::start());
        show_result(&ui, result, |()| refresh(&ui, &store));
    });
    on!(on_save_password, |ui, store, password| {
        let name = store.state().and_then(|s| s.profile).unwrap_or_default();
        background(&ui, move || watcher::set_password(&name, &password), |ui, r| show_result(&ui, r, |()| ()));
    });
    on!(on_toggle_network, |ui, store, name, on| show_result(&ui, set_enabled(&store, &name, on), |c| show_networks(
        &ui, &c
    )));
    on!(on_edit_network, |ui, store, name| {
        show_result(
            &ui,
            store.config().and_then(|c| c.profile(&name).cloned().ok_or("This network was removed.".into())),
            |p| {
                open_tab(&ui, &store, Tab::Edit);
                ui.set_network(forms::network(&p));
            },
        );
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
            if old.credential_key().ok() == new.credential_key().ok() {
                Ok(())
            } else {
                watcher::forget(&old.portal, &old.username)
            }
        });
        show_result(&ui, result, |()| open_tab(&ui, &store, Tab::Networks));
    });
    on!(on_remove_network, |ui, store, name| {
        let result = watcher::remove(&name);
        // It can be gone even if deleting its password failed.
        if store.config().is_ok_and(|c| c.profile(&name).is_none()) {
            open_tab(&ui, &store, Tab::Networks);
        }
        show_result(&ui, result, |()| ());
    });
    on!(on_save_settings, |ui, store| {
        ui.set_saved("".into());
        let result = store.config().and_then(|mut c| {
            forms::apply_settings(&mut c, &ui.get_settings())?;
            store.save_config(&c)
        });
        show_result(&ui, result, |()| ui.set_saved("Saved".into()));
    });
    on!(on_default_settings, |ui, _store| {
        ui.set_settings(forms::settings(&Config::default()));
        ui.set_saved("Press Save to keep these".into());
    });
    on!(on_set_autostart, |ui, _store, on| show_result(&ui, watcher::set_autostart(on), |()| ui.set_autostart(on)));

    on!(on_set_look, |ui, store, look| {
        ui.set_look(look);
        paint(&ui, choice(look));
        let result = store.config().and_then(|mut c| {
            c.theme = choice(look);
            store.save_config(&c)
        });
        show_result(&ui, result, |()| ());
    });
    on!(on_set_system_colors, |ui, store, on| {
        ui.set_system_colors(on);
        paint(&ui, choice(ui.get_look()));
        let result = store.config().and_then(|mut c| {
            c.system_colors = on;
            store.save_config(&c)
        });
        show_result(&ui, result, |()| ());
    });
    on!(on_agree, |ui, store| show_result(&ui, store.set_agreed(), |()| first_page(&ui, &store)));
    on!(on_quit, |_ui, store| {
        // Someone who says no wants nothing running behind their back either.
        let _ = watcher::set_autostart(false);
        if store.watcher_running() {
            let _ = store.request_stop();
        }
        let _ = slint::quit_event_loop();
    });
    #[cfg(not(target_os = "android"))] // Android does this when the app is uninstalled
    on!(on_erase, |ui, store| {
        ui.set_error("".into());
        ui.set_erasing(true);
        let store = store.clone();
        background(&ui, watcher::erase, move |ui, result| {
            let gone = !store.agreed();
            ui.set_erasing(false);
            // Going back makes no sense once the settings are gone.
            ui.set_erased(gone);
            show_result(&ui, result, |()| ());
        });
    });
    on!(on_only_problems_changed, |ui, store| refresh(&ui, &store));
    on!(on_copy_log, |ui, store| {
        let lines: Vec<_> = log::recent(&store.dir, 1000)
            .iter()
            .rev()
            .map(|e| format!("{} {} {}/{} {}", log::stamp(e.time), e.level.name(), e.program, e.part.name(), e.text))
            .collect();
        // The log is copied to give it to someone else.
        let text = format!("FireKnock {} on {}\n{}", env!("CARGO_PKG_VERSION"), crash::system(), lines.join("\n"));
        ui.invoke_copy_text(report::clean(&text, &store.config().unwrap_or_default()).into());
        ui.set_saved("Copied, without names and addresses".into());
    });
    {
        let reading = reading.clone();
        on!(on_open_report, |ui, store, index| {
            let settings = store.config();
            let Some(c) = waiting(&store, &settings).into_iter().nth(index as usize) else { return };
            let (title, text) = report::draft(&c, &settings.unwrap_or_default());
            open_tab(&ui, &store, Tab::Report);
            ui.set_report_headline(report::headline(&c).into());
            ui.set_report_title(title.into());
            ui.set_report_text(text.into());
            reading.replace(Some(c));
        });
    }
    {
        let reading = reading.clone();
        on!(on_send_report, |ui, store| {
            let result = open_issue(&ui, &ui.get_report_title(), &ui.get_report_text());
            // It stays open, so the text can still be copied.
            let result = result.and_then(|()| {
                reading.borrow().as_ref().map_or(Ok(()), |c| report::decide(&store.dir, c, Decision::Opened))
            });
            show_result(&ui, result, |()| refresh(&ui, &store));
        });
    }
    on!(on_decline_report, |ui, store| {
        let result = reading.take().map_or(Ok(()), |c| report::decide(&store.dir, &c, Decision::Declined));
        open_tab(&ui, &store, Tab::Status);
        show_result(&ui, result, |()| ());
    });
    on!(on_send_feedback, |ui, _store| {
        let kind = match ui.get_feedback_kind() {
            Kind::Idea => Feedback::Idea,
            Kind::Bug => Feedback::Bug,
            Kind::Contribute => Feedback::Contribute,
        };
        let (title, text) =
            report::feedback(kind, &ui.get_feedback_title(), &ui.get_feedback_text(), ui.get_feedback_details());
        show_result(&ui, open_issue(&ui, &title, &text), |()| ());
    });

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
                            set_enabled(&store, &name, true)?;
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
        on!(on_skip_test, |ui, store| {
            // Save again, in case the details changed after the test.
            let password = ui.get_password();
            let result = save_new(&store, &ui.get_found(), &ui.get_username(), &shared, &made).and_then(|name| {
                watcher::set_password(&name, &password)?;
                set_enabled(&store, &name, true).map(|_| name)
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
        on!(on_cancel_setup, |ui, store| {
            let result = made.take().map_or(Ok(()), |name| watcher::remove(&name));
            let empty = store.config().is_ok_and(|c| c.profiles.is_empty());
            if empty {
                open_setup(&ui)
            } else {
                open_tab(&ui, &store, Tab::Networks)
            }
            show_result(&ui, result, |()| ());
        });
    }
    on!(on_finish, |ui, store| {
        made.take();
        let result = watcher::set_autostart(ui.get_autostart())
            .and_then(|()| store.set_paused(false))
            .and_then(|()| if store.watcher_running() { Ok(()) } else { watcher::start() });
        show_result(&ui, result, |()| open_tab(&ui, &store, Tab::Status));
    });

    background(ui, watcher::old_version_starts, |ui, starts| ui.set_old_version(starts));
    if store.agreed() {
        first_page(ui, &store)
    } else {
        ui.set_tab(Tab::Welcome)
    }
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        if let Some(ui) = weak.upgrade() {
            refresh(&ui, &store);
        }
    });
    timer
}

fn first_page(ui: &AppWindow, store: &Store) {
    match store.config() {
        Ok(c) if c.profiles.is_empty() => open_setup(ui),
        _ => open_tab(ui, store, Tab::Status),
    }
}

fn done(ui: &AppWindow, title: &str, text: &str) {
    ui.set_password("".into());
    ui.set_autostart(true);
    ui.set_done_title(title.into());
    ui.set_done_text(text.into());
    back_to(ui, Step::Done, "");
}
