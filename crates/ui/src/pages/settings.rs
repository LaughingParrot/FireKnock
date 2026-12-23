//! The settings, and deleting everything.
use super::{background, show_result};
use crate::{AppWindow, forms, look, watcher};
use fireknock_core::config::Config;
use fireknock_core::store::Store;
use slint::ComponentHandle;

/// Connects this page's buttons.
pub fn connect(window: &AppWindow, data: &Store) {
    on!(window, data, on_save_settings, |ui, store| {
        ui.set_saved("".into());
        let result = store.change(|c| forms::apply_settings(c, &ui.get_settings()));
        show_result(&ui, result, |()| ui.set_saved("Saved".into()));
    });
    on!(window, data, on_default_settings, |ui, _store| {
        ui.set_settings(forms::settings(&Config::default()));
        ui.set_saved("Press Save to keep these".into());
    });
    on!(window, data, on_set_autostart, |ui, _store, on| show_result(&ui, watcher::set_autostart(on), |()| ui
        .set_autostart(on)));
    on!(window, data, on_set_look, |ui, store, look| {
        ui.set_look(look);
        look::paint(&ui);
        let result = store.change(|c| {
            c.theme = look::choice(look);
            Ok(())
        });
        show_result(&ui, result, |()| ());
    });
    on!(window, data, on_set_system_colors, |ui, store, on| {
        ui.set_system_colors(on);
        look::paint(&ui);
        let result = store.change(|c| {
            c.system_colors = on;
            Ok(())
        });
        show_result(&ui, result, |()| ());
    });
    #[cfg(not(target_os = "android"))] // Android does this when the app is uninstalled
    on!(window, data, on_erase, |ui, store| {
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
}
