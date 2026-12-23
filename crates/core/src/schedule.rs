//! Decides when to check next. Takes the time as input, so it needs no clock.
use crate::config::Config;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    Rejected,
    Unsupported,
    Unexpected,
}

/// Times are Unix seconds, so they stay right after the computer sleeps.
#[derive(Debug, Default)]
pub struct Schedule {
    next: u64,
    /// The last successful check.
    checked: u64,
    pub expires: Option<u64>,
    failures: usize,
    rejected: u32,
    unexpected: u32,
    pub stopped: Option<Stopped>,
}

impl Schedule {
    pub fn due(&self, now: u64) -> bool {
        // `next` can be far ahead only if the clock was moved back.
        self.stopped.is_none() && (now >= self.next || self.next - now > 86_400)
    }

    /// When to check next. `None` while stopped.
    pub fn next(&self) -> Option<u64> {
        self.stopped.is_none().then_some(self.next)
    }

    pub fn online(&mut self, now: u64, c: &Config) {
        (self.failures, self.unexpected, self.checked) = (0, 0, now);
        let (slow, fast) = (c.timing.check_seconds, c.timing.near_expiry_seconds.min(c.timing.check_seconds));
        self.next = now
            + match self.expires {
                Some(e) if (e.saturating_sub(60)..=e.saturating_add(120)).contains(&now) => fast,
                // Don't sleep past the start of the busy period.
                Some(e) if now < e => slow.min((e - 60).saturating_sub(now)).max(1),
                _ => slow,
            };
    }

    pub fn logged_in(&mut self, now: u64, session_minutes: u64, c: &Config) {
        self.rejected = 0;
        self.expires = Some(now + session_minutes * 60);
        self.online(now, c);
    }

    pub fn network_error(&mut self, now: u64, c: &Config) {
        let waits = &c.timing.retry_seconds;
        self.next = now + waits[self.failures.min(waits.len() - 1)];
        self.failures += 1;
    }

    pub fn rejected(&mut self, now: u64, c: &Config) {
        self.rejected += 1;
        self.network_error(now, c);
        if self.rejected >= c.stop_after_rejected {
            self.stopped = Some(Stopped::Rejected);
        }
    }

    pub fn unexpected(&mut self, now: u64, c: &Config) {
        self.unexpected += 1;
        self.network_error(now, c);
        if self.unexpected >= c.stop_after_unexpected {
            self.stopped = Some(Stopped::Unexpected);
        }
    }

    pub fn unsupported(&mut self) {
        self.stopped = Some(Stopped::Unsupported);
    }

    /// A different network deserves a fresh try, but a rejected password doesn't.
    pub fn network_changed(&mut self) {
        if self.stopped != Some(Stopped::Rejected) {
            self.stopped = None;
        }
        (self.next, self.failures, self.unexpected) = (0, 0, 0);
    }

    /// The user started using the phone, so check early unless that was just done.
    pub fn look_early(&mut self, now: u64) {
        if now.abs_diff(self.checked) >= 30 {
            self.next = self.next.min(now);
        }
    }

    /// The user changed something or pressed "Log in now".
    pub fn retry_now(&mut self) {
        *self = Self { expires: self.expires, ..Self::default() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 1_000_000;

    /// Seconds until the next check.
    fn wait(s: &Schedule, now: u64) -> u64 {
        (0..=86_400).find(|d| s.due(now + d)).unwrap()
    }

    #[test]
    fn checks_faster_only_around_expiry() {
        let (c, mut s) = (Config::default(), Schedule::default());
        assert!(s.due(T));
        s.logged_in(T, 240, &c);
        assert_eq!(wait(&s, T), 60);
        let e = T + 14_400;
        for (now, want) in [(e - 90, 30), (e - 60, 5), (e + 120, 5), (e + 121, 60)] {
            s.online(now, &c);
            assert_eq!(wait(&s, now), want, "{} from expiry", now as i64 - e as i64);
        }
    }

    #[test]
    fn waits_longer_after_each_network_error() {
        let (c, mut s) = (Config::default(), Schedule::default());
        let mut waits = Vec::new();
        for _ in 0..6 {
            s.network_error(T, &c);
            waits.push(wait(&s, T));
        }
        assert_eq!(waits, [2, 4, 8, 16, 30, 30]);
        assert_eq!(s.stopped, None);
        s.online(T, &c);
        s.network_error(T, &c);
        assert_eq!(wait(&s, T), 2);
    }

    #[test]
    fn a_rejected_password_stops_until_the_user_acts() {
        let (c, mut s) = (Config::default(), Schedule::default());
        s.rejected(T, &c);
        assert_eq!(s.stopped, Some(Stopped::Rejected));
        s.network_changed();
        assert!(!s.due(T + 9_999));
        s.retry_now();
        assert!(s.due(T));
    }

    #[test]
    fn strange_pages_stop_until_the_network_changes() {
        let (c, mut s) = (Config::default(), Schedule::default());
        for i in 1..=5 {
            assert_eq!(s.stopped, None, "stopped before attempt {i}");
            s.unexpected(T, &c);
        }
        assert_eq!(s.stopped, Some(Stopped::Unexpected));
        s.network_changed();
        assert!(s.due(T));
    }

    #[test]
    fn looks_early_but_not_too_often() {
        let (c, mut s) = (Config::default(), Schedule::default());
        s.online(T, &c);
        s.look_early(T + 29);
        assert!(!s.due(T + 29));
        s.look_early(T + 30);
        assert!(s.due(T + 30));
        // A rejected password still waits for the user.
        s.rejected(T, &c);
        s.look_early(T + 100);
        assert!(!s.due(T + 100));
    }

    #[test]
    fn survives_the_clock_moving_back() {
        let (c, mut s) = (Config::default(), Schedule::default());
        s.online(T, &c);
        assert!(s.due(T - 200_000));
    }

    #[test]
    fn a_very_short_session_does_not_break_the_timing() {
        let (c, mut s) = (Config::default(), Schedule::default());
        s.logged_in(T, 1, &c);
        assert_eq!(wait(&s, T), 5);
    }

    #[test]
    fn extreme_times_never_overflow() {
        let (c, mut s) = (Config::default(), Schedule::default());
        for expires in [0, 1, T, u64::MAX] {
            for now in [0, 1, T, u64::MAX / 2] {
                s.expires = Some(expires);
                s.online(now, &c);
                s.network_error(now, &c);
                s.look_early(now);
                let _ = s.due(now);
            }
        }
    }
}
