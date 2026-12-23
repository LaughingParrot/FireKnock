//! The list of networks, and the page that edits one.
use super::{open_tab, show_result};
use crate::{AppWindow, Network, Tab, forms, watcher};
use fireknock_core::config::Config;
use fireknock_core::store::Store;
use slint::{ComponentHandle, ModelRc, VecModel};

/// Connects this page's buttons.
pub fn connect(window: &AppWindow, data: &Store) {
    on!(window, data, on_toggle_network, |ui, store, name, on| show_result(&ui, set_enabled(&store, &name, on), |c| {
        show(&ui, &c)
    }));
    on!(window, data, on_edit_network, |ui, store, name| {
        show_result(
            &ui,
            store.config().and_then(|c| c.profile(&name).cloned().ok_or("This network was removed.".into())),
            |p| {
                open_tab(&ui, &store, Tab::Edit);
                ui.set_network(forms::network(&p));
            },
        );
    });
    on!(window, data, on_save_network, |ui, store| {
        let form = ui.get_network();
        let password = ui.get_password();
        let changed = store.change(|c| {
            let (old, new) = forms::apply_network(c, &form)?;
            let moved = old.credential_key().ok() != new.credential_key().ok();
            if moved && password.is_empty() {
                return Err("Enter the password again, because the address or username changed.".into());
            }
            Ok((old, new, moved))
        });
        let result = changed.and_then(|(old, new, moved)| {
            if !password.is_empty() {
                watcher::set_password(&new.name, &password)?;
            }
            if moved { watcher::forget(&old.portal, &old.username) } else { Ok(()) }
        });
        show_result(&ui, result, |()| open_tab(&ui, &store, Tab::Networks));
    });
    on!(window, data, on_remove_network, |ui, store, name| {
        let result = watcher::remove(&name);
        // It can be gone even if deleting its password failed.
        if store.config().is_ok_and(|c| c.profile(&name).is_none()) {
            open_tab(&ui, &store, Tab::Networks);
        }
        show_result(&ui, result, |()| ());
    });
}

pub fn show(ui: &AppWindow, config: &Config) {
    let list: Vec<_> = config
        .profiles
        .iter()
        .map(|p| Network { name: p.name.as_str().into(), portal: p.portal.as_str().into(), enabled: p.enabled })
        .collect();
    ui.set_networks(ModelRc::new(VecModel::from(list)));
}

/// Turns a network on or off, and returns the new settings.
pub fn set_enabled(store: &Store, name: &str, on: bool) -> Result<Config, String> {
    store.change(|c| {
        c.profiles.iter_mut().filter(|p| p.name == name).for_each(|p| p.enabled = on);
        Ok(c.clone())
    })
}
