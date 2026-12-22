//! Passwords, kept in the system's own store: Windows Credential Manager, macOS
//! Keychain or Linux Secret Service.
use crate::config::Profile;
use keyring::{Entry, Error};

const SERVICE: &str = "fortinet-auto-login";

fn entry(profile: &Profile) -> Result<Entry, String> {
    Entry::new(SERVICE, &profile.credential_key()?).map_err(|e| format!("password store: {e}"))
}

/// `None` means no password is saved for this username and portal.
pub fn load(profile: &Profile) -> Result<Option<String>, String> {
    match entry(profile)?.get_password() {
        Ok(p) => Ok(Some(p)),
        Err(Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("password store: {e}")),
    }
}

pub fn save(profile: &Profile, password: &str) -> Result<(), String> {
    entry(profile)?.set_password(password).map_err(|e| format!("password store: {e}"))
}

pub fn delete(profile: &Profile) -> Result<(), String> {
    match entry(profile)?.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("password store: {e}")),
    }
}
