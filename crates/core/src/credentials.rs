//! Passwords, kept in the system's own store: Windows Credential Manager, macOS
//! Keychain, Linux Secret Service, or encrypted with a key from Android Keystore.
use crate::config::Profile;

/// `None` means no password is saved for this username and portal.
pub fn load(profile: &Profile) -> Result<Option<String>, String> {
    system::load(&profile.credential_key()?).map_err(|e| format!("password store: {e}"))
}

pub fn save(profile: &Profile, password: &str) -> Result<(), String> {
    system::save(&profile.credential_key()?, password).map_err(|e| format!("password store: {e}"))
}

pub fn delete(profile: &Profile) -> Result<(), String> {
    system::delete(&profile.credential_key()?).map_err(|e| format!("password store: {e}"))
}

#[cfg(not(target_os = "android"))]
mod system {
    use keyring::{Entry, Error};

    fn entry(key: &str) -> Result<Entry, Error> {
        Entry::new("fortinet-auto-login", key)
    }
    pub fn load(key: &str) -> Result<Option<String>, Error> {
        match entry(key)?.get_password() {
            Ok(p) => Ok(Some(p)),
            Err(Error::NoEntry) => Ok(None),
            Err(e) => Err(e),
        }
    }
    pub fn save(key: &str, password: &str) -> Result<(), Error> {
        entry(key)?.set_password(password)
    }
    pub fn delete(key: &str) -> Result<(), Error> {
        match entry(key)?.delete_credential() {
            Err(Error::NoEntry) => Ok(()),
            other => other,
        }
    }
}

#[cfg(target_os = "android")]
pub use system::{Secrets, use_store};

#[cfg(target_os = "android")]
mod system {
    use std::sync::OnceLock;

    /// Android's key store can only be used from Java, so the app provides this.
    pub trait Secrets: Send + Sync {
        fn load(&self, key: &str) -> Result<Option<String>, String>;
        fn save(&self, key: &str, password: &str) -> Result<(), String>;
        fn delete(&self, key: &str) -> Result<(), String>;
    }
    static STORE: OnceLock<Box<dyn Secrets>> = OnceLock::new();

    pub fn use_store(store: Box<dyn Secrets>) {
        let _ = STORE.set(store);
    }
    fn store() -> Result<&'static dyn Secrets, String> {
        STORE.get().map(|s| &**s).ok_or("not ready".into())
    }
    pub fn load(key: &str) -> Result<Option<String>, String> {
        store()?.load(key)
    }
    pub fn save(key: &str, password: &str) -> Result<(), String> {
        store()?.save(key, password)
    }
    pub fn delete(key: &str) -> Result<(), String> {
        store()?.delete(key)
    }
}
