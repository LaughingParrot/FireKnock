//! The status page, and the first question about using the internet.
use super::{background, first_page, refresh, show_result};
use crate::{AppWindow, watcher};
use fireknock_core::store::{Store, VpnAction, VpnRequest};
use slint::ComponentHandle;

/// Connects this page's buttons.
pub fn connect(window: &AppWindow, data: &Store) {
    on!(window, data, on_login_now, |ui, store| show_result(&ui, store.request_login(), |()| ()));
    on!(window, data, on_set_paused, |ui, store, on| show_result(&ui, store.set_paused(on), |()| refresh(&ui, &store)));
    on!(window, data, on_vpn_action, |ui, store, action, name, portal| {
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
    on!(window, data, on_start_watcher, |ui, store| {
        let result = store.set_paused(false).and_then(|()| watcher::start());
        show_result(&ui, result, |()| refresh(&ui, &store));
    });
    on!(window, data, on_save_password, |ui, store, password| {
        let name = store.state().and_then(|s| s.profile).unwrap_or_default();
        background(&ui, move || watcher::set_password(&name, &password), |ui, r| show_result(&ui, r, |()| ()));
    });
    on!(window, data, on_agree, |ui, store| show_result(&ui, store.set_agreed(), |()| first_page(&ui, &store)));
    on!(window, data, on_quit, |_ui, store| {
        // Someone who says no wants nothing running behind their back either.
        let _ = watcher::set_autostart(false);
        if store.watcher_running() {
            let _ = store.request_stop();
        }
        let _ = slint::quit_event_loop();
    });
}
