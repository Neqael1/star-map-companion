//! Sign-ins that are under way. They live in memory only: a restart ends them
//! and the player starts again.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
};

use crate::{
    discord::Player,
    secrets::{self, Hash},
};

/// How long a player has from opening the browser to coming back, and again
/// from there to a finished sign-in if they need to find an invite first.
pub const PATIENCE: u64 = 10 * 60 * 1000;
/// How long a one-time code lasts until the app has shown that it is the one
/// the code is for. The app does so at once; only a thief needs longer.
pub const FIRST_USE: u64 = 60 * 1000;
/// The limits on requests let through fewer than this in that time.
const LIMIT: usize = 5000;

/// A browser that was sent to Discord. Found by the state Discord sends back.
pub struct Attempt {
    /// Hash of the cookie, so that no other browser can finish this attempt.
    pub browser: Hash,
    pub port: u16,
    /// What the app wants to see again, and its challenge.
    pub state: String,
    pub challenge: String,
    /// Our own PKCE verifier for Discord.
    pub verifier: String,
}

/// A player Discord has identified. Found by the one-time code for the app.
pub struct Ticket {
    pub player: Player,
    pub challenge: String,
}

/// Something that runs out `lasts` after `made`.
#[derive(Debug, PartialEq)]
pub struct Kept<T> {
    pub made: u64,
    pub lasts: u64,
    pub item: T,
}

impl<T> Kept<T> {
    /// Also false when the clock was set back by more than the time allowed.
    fn is_fresh(&self, now: u64) -> bool {
        now.abs_diff(self.made) < self.lasts
    }
}

/// Things found by a secret that only its owner knows. Only the secret's hash
/// is kept.
pub struct Pending<T>(Mutex<HashMap<Hash, Kept<T>>>);

impl<T> Pending<T> {
    pub fn new() -> Self {
        Self(Mutex::default())
    }

    /// Returns false if there are too many already.
    pub fn keep(&self, secret: &str, now: u64, kept: Kept<T>) -> bool {
        let mut items = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        items.retain(|_, kept| kept.is_fresh(now));
        let room = items.len() < LIMIT;
        if room {
            items.insert(secrets::hash(secret), kept);
        }
        room
    }

    /// Forget what has run out.
    pub fn tidy(&self, now: u64) {
        let mut items = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        items.retain(|_, kept| kept.is_fresh(now));
    }

    /// Take something out, so that it can't be used a second time. What
    /// doesn't belong to the caller stays where it is.
    pub fn take(
        &self,
        secret: &str,
        now: u64,
        is_theirs: impl FnOnce(&T) -> bool,
    ) -> Option<Kept<T>> {
        let mut items = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let secret = secrets::hash(secret);
        let kept = items.get(&secret)?;
        if !kept.is_fresh(now) || !is_theirs(&kept.item) {
            return None;
        }
        items.remove(&secret)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made<T>(made: u64, item: T) -> Kept<T> {
        Kept {
            made,
            lasts: PATIENCE,
            item,
        }
    }

    #[test]
    fn a_secret_works_once_in_time_and_for_its_owner() {
        let pending = Pending::new();
        assert!(pending.keep("a", 1000, made(1000, 1)));
        assert!(pending.take("b", 1000, |_| true).is_none());
        assert!(pending.take("a", 1000, |_| false).is_none());
        assert!(pending.take("a", 1000 + PATIENCE, |_| true).is_none());
        let taken = pending.take("a", 999 + PATIENCE, |item| *item == 1);
        assert_eq!(taken, Some(made(1000, 1)));
        assert!(pending.take("a", 1000, |_| true).is_none());
    }

    #[test]
    fn there_is_a_limit_until_old_ones_run_out() {
        let pending = Pending::new();
        for number in 0..LIMIT {
            assert!(pending.keep(&number.to_string(), 0, made(0, ())));
        }
        assert!(!pending.keep("one more", 1, made(1, ())));
        assert!(pending.take("0", 1, |_| true).is_some());
        assert!(pending.keep("one more", 1, made(1, ())));
        assert!(pending.keep("later", PATIENCE, made(PATIENCE, ())));
        assert_eq!(pending.0.lock().unwrap().len(), 2);
        pending.tidy(3 * PATIENCE);
        assert!(pending.0.lock().unwrap().is_empty());
    }
}
