//! Presses the window's buttons, with the real watcher program and a fake portal.
//! It uses the Windows password store and removes what it saved.
#![cfg(windows)]
mod common;

use common::*;
use fireknock::{AppWindow, Step, Tab, connect};
use fireknock_core::config::{Config, Profile};
use fireknock_core::credentials;
use fireknock_core::store::Store;
use slint::ComponentHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[test]
fn from_first_run_to_a_changed_password() {
    let folder = tempfile::tempdir().unwrap();
    let watcher = prepare(folder.path());
    let _cleanup = Cleanup(watcher);
    let online = Arc::new(AtomicBool::new(false));
    let password = Arc::new(Mutex::new("right-one"));
    let url = portal(online.clone(), Arc::default(), password.clone());
    let store = Store::open().unwrap();
    let _window_lock = hold_window_lock(folder.path());
    let mut config = Config { notifications: false, ..Config::default() };
    config.check.url = format!("{url}/check");
    config.timing.check_seconds = 5;
    store.save_config(&config).unwrap();

    i_slint_backend_testing::init_integration_test_with_system_time();
    let ui = AppWindow::new().unwrap();
    let _timer = connect(&ui, store.clone());
    ui.show().unwrap();
    // Buttons outside the window can't be found, so make it tall.
    ui.window().set_size(slint::LogicalSize::new(940.0, 2000.0));
    // Nothing happens before the user has agreed.
    assert_eq!(ui.get_tab(), Tab::Welcome);
    assert!(!store.agreed() && !store.watcher_running());
    press(&ui, "Yes, continue");
    assert_eq!(ui.get_tab(), Tab::Setup, "a first run opens the setup");
    assert!(store.agreed());

    press(&ui, "Detect my portal");
    wait(&ui, "the portal", |ui| ui.get_step() == Step::Confirm);
    assert_eq!(ui.get_found().portal, url);
    assert!(ui.get_found().warning.contains("isn't encrypted"));
    press(&ui, "Use it anyway");

    let mut found = ui.get_found();
    found.name = "Test".into();
    ui.set_found(found);
    ui.set_username("ui-test-user".into());
    ui.set_password("wrong-one".into());
    press(&ui, "Test login");
    wait(&ui, "the rejection", |ui| ui.get_step() == Step::SignIn);
    assert!(ui.get_error().contains("rejected"), "{}", ui.get_error());
    assert!(!store.config().unwrap().profiles[0].enabled, "an untested network is on");

    ui.set_password("right-one".into());
    press(&ui, "Test login");
    wait(&ui, "the login", |ui| ui.get_step() == Step::Done);
    assert_eq!(ui.get_done_title(), "Login works");
    assert_eq!(ui.get_password(), "", "the window kept the password");
    assert!(online.load(Ordering::SeqCst));

    ui.set_autostart(false); // leave this computer's sign-in items alone
    press(&ui, "Finish");
    wait(&ui, "the watcher", |ui| ui.get_status().line == "Online");
    wait(&ui, "the time of the setup's login", |ui| ui.get_status().left > 0.9);

    online.store(false, Ordering::SeqCst);
    let renewed = online.clone();
    wait(&ui, "a new login after expiry", move |_| renewed.load(Ordering::SeqCst));

    press(&ui, "Pause");
    wait(&ui, "the pause", |ui| ui.get_status().paused);
    press(&ui, "Resume");
    wait(&ui, "the end of the pause", |ui| ui.get_status().line == "Online");

    ui.hide().unwrap();
    *password.lock().unwrap() = "changed-one";
    online.store(false, Ordering::SeqCst);
    wait(&ui, "the password question", |ui| ui.get_status().needs_password);
    wait(&ui, "the window to come forward", |ui| ui.window().is_visible());
    ui.invoke_save_password("changed-one".into());
    wait(&ui, "a login with the new password", |ui| ui.get_status().line == "Online");
    assert!(online.load(Ordering::SeqCst));

    // Moving the network must not carry the password along.
    press(&ui, "Networks");
    press(&ui, "Edit Test");
    let mut form = ui.get_network();
    form.username = "someone-else".into();
    ui.set_network(form);
    press(&ui, "Save");
    assert!(ui.get_error().contains("password again"));
    assert_eq!(store.config().unwrap().profiles[0].username, "ui-test-user");
    let mut form = ui.get_network();
    (form.username, form.name) = ("ui-test-user".into(), "Renamed".into());
    ui.set_network(form);
    press(&ui, "Save");
    assert_eq!((ui.get_tab(), ui.get_error().as_str()), (Tab::Networks, ""));
    assert_eq!(store.config().unwrap().profiles[0].name, "Renamed");

    // A second network with the same login, so they share the password.
    let mut config = store.config().unwrap();
    let kept = config.profiles[0].clone();
    config.profiles.push(Profile { name: "Test".into(), ..kept.clone() });
    store.save_config(&config).unwrap();
    press(&ui, "Networks");
    press(&ui, "Edit Test");
    press(&ui, "Remove network");
    assert_eq!(store.config().unwrap().profiles, std::slice::from_ref(&kept));

    press(&ui, "Settings");
    press(&ui, "Delete everything");
    wait(&ui, "the question", |ui| ui.get_tab() == Tab::Erase);
    press(&ui, "Cancel");
    wait(&ui, "the settings", |ui| ui.get_tab() == Tab::Settings);
    assert!(store.watcher_running() && credentials::load(&kept).unwrap().is_some());
    press(&ui, "Delete everything");
    wait(&ui, "the question again", |ui| ui.get_tab() == Tab::Erase);
    press(&ui, "Delete everything");
    wait(&ui, "the end", |ui| ui.get_erased());
    assert_eq!(ui.get_error(), "");
    assert_eq!(credentials::load(&kept).unwrap(), None);
    // The open window mustn't bring anything back.
    let end = Instant::now() + Duration::from_millis(2500);
    wait(&ui, "a few seconds", move |_| Instant::now() > end);
    assert!(!store.dir.exists(), "{:?}", std::fs::read_dir(&store.dir).map(|f| f.flatten().collect::<Vec<_>>()));
}
