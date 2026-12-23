//! What the window does with wrong input, damaged files, a missing watcher and
//! impatient clicking. Nothing here may close the window or lose a network.
#![cfg(windows)]
mod common;

use common::*;
use fireknock::{AppWindow, Step, Tab, connect};
use fireknock_core::config::{Config, Profile};
use fireknock_core::credentials;
use fireknock_core::store::Store;
use slint::{ComponentHandle, Model};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[test]
fn mistakes_and_damage_do_no_harm() {
    let folder = tempfile::tempdir().unwrap();
    let real = prepare(folder.path());
    let watcher = folder.path().join("watcher.exe");
    std::fs::copy(&real, &watcher).unwrap();
    // SAFETY: this is the only test in this program, and no other thread runs yet.
    unsafe { std::env::set_var("FIREKNOCK_WATCHER", &watcher) };
    let _cleanup = Cleanup(real);
    let _window_lock = hold_window_lock(folder.path());
    let (online, hidden) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let url = portal(online.clone(), hidden.clone(), Arc::new(Mutex::new("right-one")));
    let store = Store::open().unwrap();
    store.set_agreed().unwrap();
    let mut config = Config { notifications: false, ..Config::default() };
    config.check.url = format!("{url}/check");
    config.timing.timeout_seconds = 2;
    store.save_config(&config).unwrap();

    i_slint_backend_testing::init_integration_test_with_system_time();
    let ui = AppWindow::new().unwrap();
    let _timer = connect(&ui, store.clone());
    ui.show().unwrap();
    ui.window().set_size(slint::LogicalSize::new(940.0, 2000.0));
    let network = || store.config().unwrap().profiles.first().cloned();
    let saved = |user: &str| credentials::load(&Profile { allow_http: true, ..Profile::new("", &url, user) }).unwrap();

    // The setup with wrong input.
    for bad in ["not an address", "ftp://x", "{", "{\"name\":\"x\"}", "https://"] {
        ui.invoke_use_address(bad.into());
        assert!(!ui.get_error().is_empty() && ui.get_step() == Step::Find, "{bad}");
    }
    ui.invoke_use_address("http://127.0.0.1:9".into());
    wait(&ui, "the look at a portal that isn't there", |ui| ui.get_step() == Step::Confirm);
    assert!(ui.get_found().warning.contains("Couldn't reach"), "{:?}", ui.get_found());
    press(&ui, "Not mine");
    online.store(true, Ordering::SeqCst);
    press(&ui, "Detect my portal");
    wait(&ui, "the answer while online", |ui| ui.get_step() == Step::Find && ui.get_error().contains("already online"));
    online.store(false, Ordering::SeqCst);

    // A shared network, then a mistyped username, then giving up.
    let shared = Profile { allow_http: true, session_minutes: 90, ..Profile::new("Shared", &url, "someone") }.share();
    ui.invoke_use_address(shared.as_str().into());
    wait(&ui, "the shared portal", |ui| ui.get_step() == Step::Confirm);
    press(&ui, "Use it anyway");
    let sign_in = |name: &str, user: &str, password: &str| {
        let mut found = ui.get_found();
        found.name = name.into();
        ui.set_found(found);
        ui.set_username(user.into());
        ui.set_password(password.into());
        ui.invoke_test_login();
        // Clicking again must not start a second test.
        ui.invoke_test_login();
        wait(&ui, "the test", |ui| ui.get_step() != Step::Busy);
    };
    sign_in("  ", "ui-mistyped", "wrong");
    assert!(ui.get_error().contains("needs a name"), "{}", ui.get_error());
    sign_in("Test", "ui-mistyped", "wrong");
    assert!(ui.get_error().contains("rejected"), "{}", ui.get_error());
    assert_eq!(network().unwrap().session_minutes, 90, "the shared settings weren't used");
    sign_in("Test", "ui-mistakes-user", "wrong");
    assert_eq!(saved("ui-mistyped"), None, "the password for the mistyped name was left behind");
    press(&ui, "Cancel");
    assert_eq!((network(), saved("ui-mistakes-user")), (None, None));

    // The watcher program disappears.
    std::fs::remove_file(&watcher).unwrap();
    ui.invoke_use_address(url.as_str().into());
    wait(&ui, "the portal", |ui| ui.get_step() == Step::Confirm);
    press(&ui, "Use it anyway");
    sign_in("Test", "ui-mistakes-user", "right-one");
    assert!(ui.get_error().contains("is missing"), "{}", ui.get_error());
    std::fs::copy(format!("{}/../../target/debug/fireknock-watcher.exe", env!("CARGO_MANIFEST_DIR")), &watcher)
        .unwrap();
    sign_in("Test", "ui-mistakes-user", "right-one");
    assert_eq!(ui.get_step(), Step::Done, "{}", ui.get_error());
    ui.invoke_open_tab(Tab::Networks);

    // Editing with wrong values keeps the network as it was.
    let before = network();
    let edits: [fn(&mut fireknock::NetworkForm); 5] = [
        |f| f.session = "0".into(),
        |f| f.portal = "nope".into(),
        |f| f.extra = "novalue".into(),
        |f| f.name = "".into(),
        |f| f.certificate = "12".into(),
    ];
    for edit in edits {
        ui.invoke_edit_network("Test".into());
        let mut form = ui.get_network();
        edit(&mut form);
        ui.set_network(form);
        ui.invoke_save_network();
        assert!(!ui.get_error().is_empty());
        assert_eq!(network(), before);
    }
    // A new username with its password leaves no old password behind.
    ui.invoke_edit_network("Test".into());
    let mut form = ui.get_network();
    form.username = "ui-mistakes-user2".into();
    ui.set_network(form);
    ui.set_password("right-one".into());
    ui.invoke_save_network();
    assert_eq!(ui.get_error(), "");
    assert_eq!((saved("ui-mistakes-user"), saved("ui-mistakes-user2").as_deref()), (None, Some("right-one")));

    // Damaged settings are reported and never overwritten.
    let good = std::fs::read_to_string(store.config_path()).unwrap();
    ui.invoke_open_tab(Tab::Status);
    std::fs::write(store.config_path(), "oops = [").unwrap();
    wait(&ui, "the open page to explain the damage", |ui| ui.get_error().contains("config.toml"));
    for tab in [Tab::Status, Tab::Networks, Tab::Settings, Tab::Activity, Tab::Help] {
        ui.invoke_open_tab(tab);
        assert!(ui.get_error().contains("config.toml"), "{tab:?}");
    }
    ui.invoke_save_settings();
    ui.invoke_toggle_network("Test".into(), false);
    ui.invoke_remove_network("Test".into());
    ui.invoke_detect();
    wait(&ui, "the search to end", |ui| ui.get_step() != Step::Busy);
    assert_eq!(std::fs::read_to_string(store.config_path()).unwrap(), "oops = [");
    std::fs::write(store.config_path(), &good).unwrap();
    ui.invoke_open_tab(Tab::Status);
    std::fs::write(store.config_path(), "oops = [").unwrap();
    wait(&ui, "the explanation", |ui| !ui.get_error().is_empty());
    std::fs::write(store.config_path(), &good).unwrap();
    wait(&ui, "the explanation to go after the repair", |ui| ui.get_error().is_empty());

    // Impossible states from a damaged file, shown as if a watcher runs.
    let lock = store.lock().unwrap().unwrap();
    let most = u64::MAX;
    for state in [
        "{".to_string(),
        format!("{{\"status\":\"online\",\"expires_at\":{most},\"logged_in_at\":{most}}}"),
        format!("{{\"status\":\"online\",\"expires_at\":{most},\"logged_in_at\":0}}"),
        format!("{{\"status\":\"{}\"}}", "x".repeat(50_000)),
    ] {
        std::fs::write(folder.path().join("state.json"), state).unwrap();
        ui.invoke_open_tab(Tab::Status);
        assert!(ui.get_status().running);
        ui.window().take_snapshot().ok();
    }
    let line = "INFO watcher/login";
    std::fs::write(folder.path().join("app.log"), format!("9999-01-01T00:00:00Z {line} future\n1970-01-01T00:00:00Z {line} past\n\u{0}\n2026-01-01T00:00:00Z {line} {}\n", "é".repeat(20_000))).unwrap();
    std::fs::write(
        folder.path().join("health.json"),
        format!("{{\"internet\":{{\"health\":\"good\",\"detail\":\"{}\",\"since\":{most}}}}}", "é".repeat(20_000)),
    )
    .unwrap();
    std::fs::write(folder.path().join("reports.json"), "{").unwrap();
    ui.invoke_open_tab(Tab::Activity);
    assert_eq!((ui.get_log().row_count(), ui.get_health().row_count()), (3, 10));
    ui.window().take_snapshot().ok();
    drop(lock);

    // Many networks with long names, odd window sizes and very fast clicking.
    let mut many = store.config().unwrap();
    many.profiles
        .extend((0..200).map(|i| Profile::new(&format!("{i} {}", "長い名前😀".repeat(20)), "https://fw.example", "u")));
    store.save_config(&many).unwrap();
    for (w, h) in [(1.0, 1.0), (200.0, 5000.0), (393.0, 800.0), (4000.0, 300.0), (940.0, 2000.0)] {
        ui.window().set_size(slint::LogicalSize::new(w, h));
        for _ in 0..5 {
            for tab in [Tab::Status, Tab::Networks, Tab::Activity, Tab::Settings, Tab::Help, Tab::Report] {
                ui.invoke_open_tab(tab);
            }
            ui.invoke_add_network();
            ui.invoke_cancel_setup();
            ui.invoke_set_paused(true);
            ui.invoke_login_now();
            ui.invoke_set_paused(false);
        }
        let _ = ui.window().take_snapshot();
        wait(&ui, "the next moment", |_| true);
    }
    assert_eq!(store.config().unwrap(), many, "clicking around changed the settings");

    // Starting and stopping repeatedly.
    store.save_config(&Config { profiles: many.profiles[..1].to_vec(), ..many }).unwrap();
    for _ in 0..5 {
        ui.invoke_start_watcher();
    }
    wait(&ui, "the watcher", |ui| {
        ui.get_status().running || {
            ui.invoke_open_tab(Tab::Status);
            false
        }
    });
    ui.invoke_open_tab(Tab::Networks);
    ui.invoke_remove_network("Test".into());
    assert_eq!((ui.get_error().as_str(), network(), saved("ui-mistakes-user2")), ("", None, None));
}
