//! Usernames and passwords: which ones are allowed, and hashing them.
//!
//! Hashing takes a lot of memory on purpose. It never runs while something
//! holds the database, and only a little of it at once, because the container
//! has only 256 MB.

use std::sync::Arc;

use argon2::{Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version};
use serde::Deserialize;
use tokio::sync::Semaphore;

use crate::{problem::Problem, secrets};

/// 19 MiB, two passes and one lane, as OWASP recommends for Argon2id.
const MEMORY: u32 = 19_456;
const PASSES: u32 = 2;
const LANES: u32 = 1;
/// How every hash made with these begins.
const START: &str = "$argon2id$v=19$m=19456,t=2,p=1$";
/// Checked for a username nobody has, so that it takes as long as for others.
/// No password is known to give this.
const NOBODYS: &str = "$argon2id$v=19$m=19456,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA\
     $AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

const AT_ONCE: usize = 2;
/// Those who wait for their turn. More than one client may have requests at
/// once, so that no single one can fill it.
const WAITING: usize = 24;

const USERNAME: std::ops::RangeInclusive<usize> = 3..=24;
const PASSWORD: std::ops::RangeInclusive<usize> = 10..=128;
/// No character takes more than four.
const PASSWORD_BYTES: usize = 4 * 128;

/// Among the most used ones, those that are long enough. In lower case.
const COMMON: [&str; 36] = [
    "0123456789",
    "0987654321",
    "1234567890",
    "1234567891",
    "12345678910",
    "123456789a",
    "1q2w3e4r5t",
    "1q2w3e4r5t6y",
    "1qaz2wsx3edc",
    "9876543210",
    "abc123456789",
    "abcd123456",
    "abcd1234567",
    "abcdefghij",
    "administrator",
    "asdfghjkl1",
    "changeme123",
    "football123",
    "iloveyou12",
    "iloveyou123",
    "letmein123",
    "password01",
    "password10",
    "password12",
    "password123",
    "password1234",
    "passwordpassword",
    "princess123",
    "q1w2e3r4t5",
    "qwerty12345",
    "qwerty123456",
    "qwertyuiop",
    "qwertyuiop123",
    "starcitizen",
    "starcitizen1",
    "welcome123",
];

/// Has no way to be printed, so that it can't end up in a log.
#[derive(Deserialize)]
#[serde(transparent)]
pub struct Password(String);

impl Password {
    /// Whether it may be the password of the account `username`.
    pub fn check(&self, username: &str) -> Result<(), Problem> {
        let problem = |message| Err(Problem::BadRequest(message));
        let Self(password) = self;
        if password.len() > PASSWORD_BYTES || !PASSWORD.contains(&password.chars().count()) {
            return problem("A password has 10 to 128 characters.");
        }
        let lower = password.to_lowercase();
        if lower.contains(&username_key(username)) {
            return problem("Choose a password that doesn't contain your username.");
        }
        let first = password.chars().next();
        if password.chars().all(|character| Some(character) == first) {
            return problem("Choose a password that isn't one character over and over.");
        }
        if COMMON.contains(&&*lower) {
            return problem(
                "Many people use this password, so it is easy to guess. Choose another.",
            );
        }
        Ok(())
    }
}

/// The username as it will be shown, if it may be one.
pub fn check_username(name: &str) -> Result<&str, Problem> {
    // Phones like to add a space.
    let name = name.trim();
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.');
    let fits = USERNAME.contains(&name.len())
        && name.bytes().all(allowed)
        && name.as_bytes()[0].is_ascii_alphanumeric();
    fits.then_some(name).ok_or(Problem::BadRequest(
        "A username has 3 to 24 letters from A to Z, digits, or the characters _ - and . and \
         starts with a letter or a digit.",
    ))
}

/// What a username is found by. Two that differ only in case are the same.
pub fn username_key(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

/// What came of looking at a password.
pub struct Verdict {
    pub right: bool,
    /// The hash to keep instead, if the old one was made with other settings.
    pub newer: Option<String>,
}

pub struct Hashing {
    waiting: Arc<Semaphore>,
    running: Arc<Semaphore>,
}

impl Hashing {
    pub fn new() -> Self {
        Self {
            waiting: Arc::new(Semaphore::new(AT_ONCE + WAITING)),
            running: Arc::new(Semaphore::new(AT_ONCE)),
        }
    }

    /// Hash a new password, to be kept.
    pub async fn hash(&self, password: Password) -> Result<String, Problem> {
        self.run(move || hash(&password)).await
    }

    /// Whether this password belongs to the hash. Without a hash it doesn't, and
    /// finding out takes as long.
    pub async fn verify(
        &self,
        password: Password,
        kept: Option<String>,
    ) -> Result<Verdict, Problem> {
        self.run(move || {
            let known = kept.is_some();
            let kept = kept.as_deref().unwrap_or(NOBODYS);
            let right = matches(&password, kept)? && known;
            let outdated = right && !kept.starts_with(START);
            Ok(Verdict {
                right,
                newer: outdated.then(|| hash(&password)).transpose()?,
            })
        })
        .await
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T, Problem> + Send + 'static,
    ) -> Result<T, Problem> {
        let busy = |_| Problem::Unavailable;
        let place = self.waiting.clone().try_acquire_owned().map_err(busy)?;
        let turn = self.running.clone().acquire_owned().await;
        let turn = turn.map_err(|_| Problem::Unavailable)?;
        tokio::task::spawn_blocking(move || {
            // Held to the end, also when nobody waits for the answer any more.
            let _held = (place, turn);
            work()
        })
        .await
        .unwrap_or(Err(Problem::Unavailable))
    }
}

/// The error says nothing about the password, only that there was no memory or
/// that the database has something else in the place of a hash.
fn failed(error: impl std::fmt::Display) -> Problem {
    eprintln!("A password could not be hashed: {error}");
    Problem::Unavailable
}

fn hash(Password(password): &Password) -> Result<String, Problem> {
    let settings = Params::new(MEMORY, PASSES, LANES, None).map_err(failed)?;
    let salt = secrets::random::<16>();
    Argon2::new(Algorithm::Argon2id, Version::V0x13, settings)
        .hash_password_with_salt(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(failed)
}

fn matches(Password(password): &Password, kept: &str) -> Result<bool, Problem> {
    let kept = PasswordHash::new(kept).map_err(failed)?;
    // With the settings written in the hash.
    match Argon2::default().verify_password(password.as_bytes(), &kept) {
        Ok(()) => Ok(true),
        Err(argon2::password_hash::Error::PasswordInvalid) => Ok(false),
        Err(error) => Err(failed(error)),
    }
}

#[cfg(test)]
impl From<&str> for Password {
    fn from(password: &str) -> Self {
        Self(password.into())
    }
}

#[cfg(test)]
impl Hashing {
    /// Take all the room there is, until this is dropped.
    pub fn fill(&self) -> impl Drop + use<> {
        let all = self.waiting.available_permits() as u32;
        self.waiting.clone().try_acquire_many_owned(all).unwrap()
    }

    /// As an older version could have made it.
    pub fn weak(Password(password): &Password) -> String {
        let settings = Params::new(64, 1, 1, None).unwrap();
        Argon2::new(Algorithm::Argon2id, Version::V0x13, settings)
            .hash_password_with_salt(password.as_bytes(), b"just a test salt")
            .unwrap()
            .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_are_salted_and_say_how_they_were_made() {
        let password = "a long enough one".into();
        let [one, two] = [(); 2].map(|()| hash(&password).unwrap());
        assert_ne!(one, two);
        for made in [&one, &two] {
            assert!(made.starts_with(START), "{made}");
            assert_eq!(matches(&password, made), Ok(true));
            assert_eq!(matches(&"a long enough on".into(), made), Ok(false));
        }
        // As much work as any other, and nobody's.
        assert!(NOBODYS.starts_with(START) && NOBODYS.len() == one.len());
        assert_eq!(matches(&password, NOBODYS), Ok(false));
        assert!(matches(&password, "something else").is_err());
    }

    #[tokio::test]
    async fn without_a_hash_no_password_is_right() {
        let hashing = Hashing::new();
        let verdict = hashing.verify("anything".into(), None).await.unwrap();
        assert!(!verdict.right && verdict.newer.is_none());
    }

    #[test]
    fn the_list_of_common_passwords_can_match() {
        for common in COMMON {
            assert!(PASSWORD.contains(&common.len()), "{common}");
            assert_eq!(common, common.to_lowercase());
            assert!(Password::from(common).check("ada").is_err());
        }
    }
}
