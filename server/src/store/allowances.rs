//! How often each account may make something new or change something.

use std::time::{Duration, Instant};

use super::Account;
use crate::{
    limits::{Buckets, Rate},
    problem::Problem,
    secrets::{self, Hash},
};

const POSTS: Rate = Rate {
    burst: 10.0,
    per_second: 1.0 / 60.0,
};
const CHANGES: Rate = Rate {
    burst: 60.0,
    per_second: 1.0 / 2.0,
};
/// Accounts whose allowance is remembered.
const REMEMBERED: usize = 10_000;

/// For one kind of thing, such as hauls. Only what changes something counts, so
/// asking again after a lost answer is free.
pub struct Allowances {
    /// What the times given here are counted from. It has no other meaning.
    start: Instant,
    posts: Buckets<Hash>,
    changes: Buckets<Hash>,
}

impl Allowances {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            posts: Buckets::new(POSTS, REMEMBERED),
            changes: Buckets::new(CHANGES, REMEMBERED),
        }
    }

    fn at(&self, now: u64) -> Instant {
        self.start + Duration::from_millis(now)
    }

    /// For making a new one.
    pub fn post(&mut self, by: &Account, now: u64) -> Result<(), Problem> {
        let at = self.at(now);
        let taken = self.posts.take(secrets::hash(&by.id), at);
        taken.map_err(Problem::RateLimited)
    }

    pub fn change(&mut self, by: &Account, now: u64) -> Result<(), Problem> {
        let at = self.at(now);
        let taken = self.changes.take(secrets::hash(&by.id), at);
        taken.map_err(Problem::RateLimited)
    }

    pub fn tidy(&mut self, now: u64) {
        let at = self.at(now);
        self.posts.forget_quiet(at);
        self.changes.forget_quiet(at);
    }
}
