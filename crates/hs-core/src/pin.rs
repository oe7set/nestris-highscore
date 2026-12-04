//! Lockout policy of the hidden settings menu.
//!
//! The PIN itself is hashed by the app (argon2); this module only decides
//! whether an attempt is allowed: after `max_failures` wrong PINs in a row
//! the menu is locked for `lockout_ms`. A correct PIN resets the counter.
//! Also holds the "5 quick taps on the logo" gesture that opens the PIN pad.

use crate::{Millis, SECOND};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinGuard {
    pub max_failures: u32,
    pub lockout_ms: Millis,
    failures: u32,
    locked_until: Option<Millis>,
}

impl Default for PinGuard {
    fn default() -> Self {
        Self { max_failures: 3, lockout_ms: 60 * SECOND, failures: 0, locked_until: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinVerdict {
    Ok,
    Wrong {
        attempts_left: u32,
    },
    /// Locked; remaining lock time in ms.
    Locked {
        remaining_ms: Millis,
    },
}

impl PinGuard {
    /// Remaining lock time, if locked.
    pub fn locked(&self, now: Millis) -> Option<Millis> {
        self.locked_until.filter(|&u| now < u).map(|u| u - now)
    }

    /// Record one attempt. `correct` is the result of the hash check; it is
    /// ignored while locked (so a lock cannot be bypassed by guessing).
    pub fn attempt(&mut self, now: Millis, correct: bool) -> PinVerdict {
        if let Some(remaining_ms) = self.locked(now) {
            return PinVerdict::Locked { remaining_ms };
        }
        if correct {
            self.failures = 0;
            self.locked_until = None;
            return PinVerdict::Ok;
        }
        self.failures += 1;
        if self.failures >= self.max_failures {
            self.failures = 0;
            self.locked_until = Some(now + self.lockout_ms);
            return PinVerdict::Locked { remaining_ms: self.lockout_ms };
        }
        PinVerdict::Wrong { attempts_left: self.max_failures - self.failures }
    }
}

/// Detects the secret gesture: `taps` taps on the logo within `window_ms`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TapGesture {
    pub taps: usize,
    pub window_ms: Millis,
    times: Vec<Millis>,
}

impl Default for TapGesture {
    fn default() -> Self {
        Self { taps: 5, window_ms: 2 * SECOND, times: Vec::new() }
    }
}

impl TapGesture {
    /// Register a tap; `true` when the gesture is complete (then it resets).
    pub fn tap(&mut self, now: Millis) -> bool {
        self.times.retain(|&t| now - t < self.window_ms);
        self.times.push(now);
        if self.times.len() >= self.taps {
            self.times.clear();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locks_after_three_failures_and_unlocks_later() {
        let mut g = PinGuard::default();
        assert_eq!(g.attempt(0, false), PinVerdict::Wrong { attempts_left: 2 });
        assert_eq!(g.attempt(1, false), PinVerdict::Wrong { attempts_left: 1 });
        assert_eq!(g.attempt(2, false), PinVerdict::Locked { remaining_ms: 60_000 });
        // Even the right PIN is refused while locked.
        assert_eq!(g.attempt(1_002, true), PinVerdict::Locked { remaining_ms: 59_000 });
        assert_eq!(g.attempt(60_002, true), PinVerdict::Ok);
    }

    #[test]
    fn correct_pin_resets_failures() {
        let mut g = PinGuard::default();
        let _ = g.attempt(0, false);
        let _ = g.attempt(1, false);
        assert_eq!(g.attempt(2, true), PinVerdict::Ok);
        assert_eq!(g.attempt(3, false), PinVerdict::Wrong { attempts_left: 2 });
    }

    #[test]
    fn five_quick_taps_open_slow_taps_do_not() {
        let mut t = TapGesture::default();
        assert!(!(0..4).any(|i| t.tap(i * 100)));
        assert!(t.tap(400));
        let mut slow = TapGesture::default();
        assert!(!(0..10).any(|i| slow.tap(i * 1_000)));
    }
}
