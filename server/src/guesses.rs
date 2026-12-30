//! How many wrong passwords there may be, on top of the limits on requests.
//!
//! Each account has one allowance per client and one for everybody together.
//! The second is large and comes back by itself, so that strangers can hardly
//! keep somebody out. It doesn't matter whether there is such an account, or the
//! limit would tell.

use std::{
    net::IpAddr,
    sync::{Mutex, PoisonError},
    time::Instant,
};

use crate::{
    limits::{Buckets, Rate},
    secrets::Hash,
};

const EACH_CLIENT: Rate = Rate {
    burst: 10.0,
    per_second: 1.0 / 60.0,
};
const TOGETHER: Rate = Rate {
    burst: 100.0,
    per_second: 1.0 / 30.0,
};
/// More than can be guessed at, at two passwords at once, before the first
/// ones are forgotten again. Each takes about 100 bytes.
const REMEMBERED: usize = 20_000;

pub struct Guesses(Mutex<Allowances>);

struct Allowances {
    clients: Buckets<(IpAddr, Hash)>,
    accounts: Buckets<Hash>,
}

impl Guesses {
    pub fn new() -> Self {
        Self::with(EACH_CLIENT, TOGETHER)
    }

    pub fn with(client: Rate, together: Rate) -> Self {
        Self(Mutex::new(Allowances {
            clients: Buckets::new(client, REMEMBERED),
            accounts: Buckets::new(together, REMEMBERED),
        }))
    }

    /// Count a guess before it is looked at, so that many at once don't get
    /// around the limit. Or say how many seconds to wait. `account` is a hash,
    /// so that names nobody has aren't kept.
    pub fn take(&self, client: IpAddr, account: Hash, now: Instant) -> Result<(), u64> {
        let allowed = &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // The client first: it can't use up more of what all share than its own.
        allowed.clients.take((client, account), now)?;
        let shared = allowed.accounts.take(account, now);
        if shared.is_err() {
            allowed.clients.give_back((client, account), now);
        }
        shared
    }

    /// It was right, or nobody looked at it.
    pub fn give_back(&self, client: IpAddr, account: Hash, now: Instant) {
        let allowed = &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        allowed.clients.give_back((client, account), now);
        allowed.accounts.give_back(account, now);
    }

    /// Forget those who have their full allowance again.
    pub fn tidy(&self, now: Instant) {
        let allowed = &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        allowed.clients.forget_quiet(now);
        allowed.accounts.forget_quiet(now);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const ADA: Hash = [1; 32];
    const BOB: Hash = [2; 32];

    fn client(number: u8) -> IpAddr {
        [10, 0, 0, number].into()
    }

    #[test]
    fn a_client_has_few_guesses_for_an_account_and_gets_them_back() {
        let guesses = Guesses::new();
        let now = Instant::now();
        for _ in 0..10 {
            assert_eq!(guesses.take(client(1), ADA, now), Ok(()));
        }
        assert_eq!(guesses.take(client(1), ADA, now), Err(60));
        // Neither other accounts nor other clients have anything to do with it.
        assert_eq!(guesses.take(client(1), BOB, now), Ok(()));
        assert_eq!(guesses.take(client(2), ADA, now), Ok(()));
        let later = now + Duration::from_secs(60);
        assert_eq!(guesses.take(client(1), ADA, later), Ok(()));
        assert_eq!(guesses.take(client(1), ADA, later), Err(60));
    }

    #[test]
    fn right_ones_dont_count() {
        let guesses = Guesses::new();
        let now = Instant::now();
        for _ in 0..500 {
            assert_eq!(guesses.take(client(1), ADA, now), Ok(()));
            guesses.give_back(client(1), ADA, now);
        }
        guesses.tidy(now);
        let allowed = guesses.0.lock().unwrap();
        assert!(allowed.clients.is_empty() && allowed.accounts.is_empty());
    }

    #[test]
    fn many_clients_together_are_limited_for_a_while() {
        let guesses = Guesses::new();
        let now = Instant::now();
        for number in 0..100 {
            assert_eq!(guesses.take(client(number), ADA, now), Ok(()));
        }
        // Whoever is refused for what others did keeps their own allowance.
        for _ in 0..50 {
            assert_eq!(guesses.take(client(200), ADA, now), Err(30));
        }
        assert_eq!(guesses.take(client(200), BOB, now), Ok(()));
        let later = now + Duration::from_secs(300);
        for _ in 0..10 {
            assert_eq!(guesses.take(client(200), ADA, later), Ok(()));
        }
        assert_eq!(guesses.take(client(201), ADA, later), Err(30));
    }
}
