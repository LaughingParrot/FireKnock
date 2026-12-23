//! Lets the watcher sleep until something happens.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

static WOKEN: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
static CHECK: AtomicBool = AtomicBool::new(false);
static OTHER_PROCESS: OnceLock<fn()> = OnceLock::new();

/// Set in a process whose watcher runs elsewhere, so [`wake`] can reach it.
pub fn forward_to(wake: fn()) {
    let _ = OTHER_PROCESS.set(wake);
}

/// Something changed. On a computer the watcher looks every 2 seconds anyway.
pub fn wake() {
    match OTHER_PROCESS.get() {
        Some(f) => f(),
        None => wake_here(),
    }
}

/// Wakes a watcher in this process only.
pub fn wake_here() {
    *WOKEN.0.lock().unwrap() = true;
    WOKEN.1.notify_all();
}

/// Wakes a watcher in this process to check the internet, because the user
/// started using the phone.
pub fn check_early() {
    CHECK.store(true, Ordering::Relaxed);
    wake_here();
}

pub fn take_check_early() -> bool {
    CHECK.swap(false, Ordering::Relaxed)
}

/// Returns after `longest`, or as soon as something calls [`wake`].
pub fn wait(longest: Duration) {
    let guard = WOKEN.0.lock().unwrap();
    let (mut woken, _) = WOKEN.1.wait_timeout_while(guard, longest, |woken| !*woken).unwrap();
    *woken = false;
}
