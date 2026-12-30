//! How many wrong passwords there may be, on top of the limits on requests.
//!
//! Each account has one allowance per client and one for everybody together.
//! The second is large and comes back by itself, but enough strangers can use it
//! up and keep it so. A browser that somebody used the right password in before
//! therefore has an allowance of its own. It doesn't matter whether there is such
//! an account, or the limit would tell.

use std::{
    net::IpAddr,
    sync::{Mutex, PoisonError},
    time::Instant,
};

use crate::{
    limits::{Buckets, Rate, guesser_key},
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
    browsers: Buckets<Hash>,
}

/// Whose allowance a guess counts against.
#[derive(Clone, Copy)]
pub enum Guesser {
    /// Somebody who guesses at an account. That is a hash, so that names nobody
    /// has aren't kept.
    Client(IpAddr, Hash),
    /// A browser that the account knows, by the hash of its secret.
    Known(Hash),
}

impl Guesses {
    pub fn new() -> Self {
        Self::with(EACH_CLIENT, TOGETHER)
    }

    pub fn with(client: Rate, together: Rate) -> Self {
        Self(Mutex::new(Allowances {
            clients: Buckets::new(client, REMEMBERED),
            accounts: Buckets::new(together, REMEMBERED),
            browsers: Buckets::new(client, REMEMBERED),
        }))
    }

    /// Count a guess before it is looked at, so that many at once don't get
    /// around the limit. Or say how many seconds to wait.
    pub fn take(&self, who: Guesser, now: Instant) -> Result<(), u64> {
        let allowed = &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (client, account) = match who {
            Guesser::Client(client, account) => (guesser_key(client), account),
            Guesser::Known(browser) => return allowed.browsers.take(browser, now),
        };
        // The client first: it can't use up more of what all share than its own.
        allowed.clients.take((client, account), now)?;
        let shared = allowed.accounts.take(account, now);
        if shared.is_err() {
            allowed.clients.give_back((client, account), now);
        }
        shared
    }

    /// It was right, or nobody looked at it.
    pub fn give_back(&self, who: Guesser, now: Instant) {
        let allowed = &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match who {
            Guesser::Client(client, account) => {
                let client = guesser_key(client);
                allowed.clients.give_back((client, account), now);
                allowed.accounts.give_back(account, now);
            }
            Guesser::Known(browser) => allowed.browsers.give_back(browser, now),
        }
    }

    /// Forget those who have their full allowance again.
    pub fn tidy(&self, now: Instant) {
        let allowed = &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        allowed.clients.forget_quiet(now);
        allowed.accounts.forget_quiet(now);
        allowed.browsers.forget_quiet(now);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const ADA: Hash = [1; 32];
    const BOB: Hash = [2; 32];

    fn client(number: u8, account: Hash) -> Guesser {
        Guesser::Client([10, 0, 0, number].into(), account)
    }

    #[test]
    fn a_client_has_few_guesses_for_an_account_and_gets_them_back() {
        let guesses = Guesses::new();
        let now = Instant::now();
        for _ in 0..10 {
            assert_eq!(guesses.take(client(1, ADA), now), Ok(()));
        }
        assert_eq!(guesses.take(client(1, ADA), now), Err(60));
        // Neither other accounts nor other clients have anything to do with it.
        assert_eq!(guesses.take(client(1, BOB), now), Ok(()));
        assert_eq!(guesses.take(client(2, ADA), now), Ok(()));
        let later = now + Duration::from_secs(60);
        assert_eq!(guesses.take(client(1, ADA), later), Ok(()));
        assert_eq!(guesses.take(client(1, ADA), later), Err(60));
    }

    #[test]
    fn right_ones_dont_count() {
        let guesses = Guesses::new();
        let now = Instant::now();
        for _ in 0..500 {
            assert_eq!(guesses.take(client(1, ADA), now), Ok(()));
            guesses.give_back(client(1, ADA), now);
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
            assert_eq!(guesses.take(client(number, ADA), now), Ok(()));
        }
        // Whoever is refused for what others did keeps their own allowance.
        for _ in 0..50 {
            assert_eq!(guesses.take(client(200, ADA), now), Err(30));
        }
        assert_eq!(guesses.take(client(200, BOB), now), Ok(()));
        let later = now + Duration::from_secs(300);
        for _ in 0..10 {
            assert_eq!(guesses.take(client(200, ADA), later), Ok(()));
        }
        assert_eq!(guesses.take(client(201, ADA), later), Err(30));
    }

    #[test]
    fn a_whole_ipv6_network_guesses_as_one() {
        let guesses = Guesses::new();
        let now = Instant::now();
        let from = |network: u16, home: u16| {
            let address = [0x2001, 0xdb8, network, home, 0, 0, 0, 1];
            Guesser::Client(IpAddr::from(address), ADA)
        };
        for home in 0..10 {
            assert_eq!(guesses.take(from(1, home), now), Ok(()));
        }
        for home in 0..500 {
            assert_eq!(guesses.take(from(1, home), now), Err(60));
        }
        // What the others may do together is hardly touched by that.
        for number in 0..90 {
            assert_eq!(guesses.take(client(number, ADA), now), Ok(()));
        }
        assert_eq!(guesses.take(from(2, 0), now), Err(30));
        guesses.give_back(from(1, 7), now);
        assert_eq!(guesses.take(from(1, 8), now), Ok(()));
    }

    #[test]
    fn a_known_browser_has_an_allowance_of_its_own() {
        let guesses = Guesses::new();
        let now = Instant::now();
        for number in 0..100 {
            assert_eq!(guesses.take(client(number, ADA), now), Ok(()));
        }
        assert_eq!(guesses.take(client(200, ADA), now), Err(30));
        let known = Guesser::Known([3; 32]);
        for _ in 0..10 {
            assert_eq!(guesses.take(known, now), Ok(()));
        }
        assert_eq!(guesses.take(known, now), Err(60));
        assert_eq!(guesses.take(Guesser::Known([4; 32]), now), Ok(()));
        guesses.give_back(known, now);
        assert_eq!(guesses.take(known, now), Ok(()));
        let later = now + Duration::from_secs(60 * 60);
        guesses.tidy(later);
        assert!(guesses.0.lock().unwrap().browsers.is_empty());
    }
}
