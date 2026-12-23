//! A VPN that blocks the portal, from the warning to the exception. The VPN is
//! pretended; the watcher, the window and the logins are real.
#![cfg(windows)]
mod common;

use common::*;
use fireknock::{AppWindow, connect};
use fireknock_core::config::{Config, Profile};
use fireknock_core::credentials;
use fireknock_core::store::Store;
use slint::{ComponentHandle, Model};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
fn a_blocking_vpn_until_the_exception_works() {
    let folder = tempfile::tempdir().unwrap();
    let watcher = prepare(folder.path());
    let vpn = folder.path().join("pretend-vpn");
    // SAFETY: this is the only test in this program, and no other thread runs yet.
    unsafe { std::env::set_var("FIREKNOCK_TEST_VPN", &vpn) };
    let _cleanup = Cleanup(watcher);
    let _window_lock = hold_window_lock(folder.path());
    let (online, hidden) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let url = portal(online.clone(), hidden.clone(), Arc::new(std::sync::Mutex::new("right-one")));
    let store = Store::open().unwrap();
    store.set_agreed().unwrap();
    let mut config = Config { notifications: false, ..Config::default() };
    config.check.url = format!("{url}/check");
    config.timing.check_seconds = 5;
    config.profiles.push(Profile { allow_http: true, ..Profile::new("Test", &url, "ui-test-user") });
    store.save_config(&config).unwrap();
    credentials::save(&config.profiles[0], "right-one").unwrap();

    i_slint_backend_testing::init_integration_test_with_system_time();
    let ui = AppWindow::new().unwrap();
    let _timer = connect(&ui, store.clone());
    ui.show().unwrap();
    ui.window().set_size(slint::LogicalSize::new(940.0, 2000.0));

    press(&ui, "Start automatic login");
    wait(&ui, "a login without a VPN", |ui| ui.get_status().line == "Online");
    assert_eq!(ui.get_status().vpn, "");

    std::fs::write(&vpn, "TestVPN\nblocked").unwrap();
    wait(&ui, "the warning", |ui| ui.get_status().vpn_waiting);
    let s = ui.get_status();
    assert!(s.problem.contains("TestVPN") && s.direct == "Blocked", "{s:?}");
    assert!(url.ends_with(&format!("{}:{}", s.vpn_host, s.vpn_port)));

    // The session ends while the VPN lets nothing out.
    press(&ui, "Don't use with this VPN");
    wait(&ui, "the refusal", |ui| !ui.get_status().vpn_waiting && !ui.get_status().vpn_portal.is_empty());
    hidden.store(true, Ordering::SeqCst);
    online.store(false, Ordering::SeqCst);
    wait(&ui, "logins to stop", |ui| ui.get_status().line == "Blocked by your VPN");
    assert!(!online.load(Ordering::SeqCst), "logged in although the user declined");

    // The user adds the exception after all.
    std::fs::write(&vpn, "TestVPN\nopen").unwrap();
    press(&ui, "Check again");
    let o = online.clone();
    wait(&ui, "a login past the VPN", move |ui| o.load(Ordering::SeqCst) && ui.get_status().line == "Online");
    wait(&ui, "the warning to go", |ui| ui.get_status().problem.is_empty() && ui.get_status().direct == "Available");

    press(&ui, "Networks");
    wait(&ui, "the VPN list", |ui| ui.get_vpns().row_count() == 1);
    assert_eq!(ui.get_vpns().row_data(0).unwrap().note, "Works with Test");

    std::fs::remove_file(&vpn).unwrap();
    press(&ui, "Status");
    wait(&ui, "the VPN to disconnect", |ui| ui.get_status().vpn.is_empty());
    assert_eq!(ui.get_status().line, "Online");

    press(&ui, "Networks");
    press(&ui, "Reset TestVPN");
    wait(&ui, "an empty VPN list", |ui| ui.get_vpns().row_count() == 0);
}
