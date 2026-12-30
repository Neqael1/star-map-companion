//! Accounts with a username and a password instead of Discord, and links to set
//! a new password. Passwords are hashed before they get here.

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::{
    Database, Entrant, HOUR,
    activity::{self, Event},
    begin, find_invite,
    ranks::{Act, check, find},
};
use crate::{
    passwords::username_key,
    problem::Problem,
    secrets::{self, Hash},
};

/// What private accounts have in front of their ID in the place of a Discord ID.
pub const PREFIX: &str = "private:";
const RESET_HOURS: u64 = 24;

/// A link's secret, which only its maker ever sees.
pub struct Reset {
    pub code: String,
    pub expires_at: u64,
}

/// A username and the hash of its password.
pub struct Login {
    pub account: String,
    pub username: String,
    pub hash: String,
}

/// What an account is recognised by when it signs in.
pub fn key(account: &str) -> String {
    format!("{PREFIX}{account}")
}

/// Whether the account still has the password that was found right.
pub fn is_current(change: &Transaction, account: &str, hash: &str) -> rusqlite::Result<bool> {
    change.query_row(
        "SELECT EXISTS (SELECT 1 FROM passwords WHERE account = ?1 AND hash = ?2)",
        [account, hash],
        |row| row.get(0),
    )
}

/// That of a removed player stays theirs until they are let back in.
fn is_free(change: &Transaction, username: &str) -> rusqlite::Result<bool> {
    change.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM passwords WHERE username_key = ?1)
         AND NOT EXISTS (SELECT 1 FROM blocked
                         WHERE lower(name) = ?1 AND substr(discord_id, 1, ?2) = ?3)",
        params![username_key(username), PREFIX.len(), PREFIX],
        |row| row.get(0),
    )
}

/// Give a new account its username and password.
pub fn add(change: &Transaction, account: &str, username: &str, hash: &str) -> Result<(), Problem> {
    if !is_free(change, username)? {
        return Err(Problem::UsernameTaken);
    }
    change.execute(
        "INSERT INTO passwords (account, username_key, hash) VALUES (?1, ?2, ?3)",
        params![account, username_key(username), hash],
    )?;
    Ok(())
}

/// Take the links out of a copy. One of an older version may have none.
pub fn forget_resets(copy: &Connection) -> rusqlite::Result<()> {
    let known: bool = copy.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'password_resets')",
        [],
        |row| row.get(0),
    )?;
    if known {
        copy.execute("DELETE FROM password_resets", [])?;
    }
    Ok(())
}

pub fn tidy(connection: &Connection, now: u64) -> rusqlite::Result<()> {
    connection.execute("DELETE FROM password_resets WHERE expires_at <= ?1", [now])?;
    Ok(())
}

/// Make a link for this account, in the place of an earlier one.
fn insert_reset(change: &Transaction, account: &str, now: u64) -> rusqlite::Result<Reset> {
    let reset = Reset {
        code: secrets::secret(),
        expires_at: now + RESET_HOURS * HOUR,
    };
    change.execute("DELETE FROM password_resets WHERE account = ?1", [account])?;
    change.execute(
        "INSERT INTO password_resets (code_hash, account, expires_at) VALUES (?1, ?2, ?3)",
        params![secrets::hash(&reset.code), account, reset.expires_at],
    )?;
    Ok(reset)
}

const LOGIN: &str = "SELECT accounts.id, accounts.name, hash
     FROM passwords JOIN accounts ON accounts.id = passwords.account";

impl Database {
    fn login(&self, which: &str, value: &str) -> Result<Option<Login>, Problem> {
        let query = format!("{LOGIN} WHERE {which} = ?1");
        let found = self.connection.query_row(&query, [value], |row| {
            Ok(Login {
                account: row.get(0)?,
                username: row.get(1)?,
                hash: row.get(2)?,
            })
        });
        Ok(found.optional()?)
    }

    /// Whom a username belongs to, as `username_key` writes it.
    pub fn login_of(&self, username_key: &str) -> Result<Option<Login>, Problem> {
        self.login("username_key", username_key)
    }

    pub fn own_login(&self, account: &str) -> Result<Login, Problem> {
        let login = self.login("account", account)?;
        login.ok_or(Problem::NotAllowed(
            "You sign in with Discord, so you have no password here.",
        ))
    }

    /// Whether somebody could join with this invite under this name. Without an
    /// invite that works, nothing is told about the name.
    pub fn may_join(
        &mut self,
        invite: Option<&str>,
        username: &str,
        now: u64,
    ) -> Result<(), Problem> {
        let change = self.connection.transaction()?;
        let found = find_invite(&change, invite, now)?;
        match (invite, found) {
            (None, _) => Err(Problem::InviteRequired),
            (_, None) => Err(Problem::InviteInvalid),
            _ if !is_free(&change, username)? => Err(Problem::UsernameTaken),
            _ => Ok(()),
        }
    }

    /// Keep the same password in another way. Nothing happens if it was changed
    /// meanwhile.
    pub fn replace_hash(&mut self, account: &str, old: &str, new: &str) -> Result<(), Problem> {
        self.connection.execute(
            "UPDATE passwords SET hash = ?3 WHERE account = ?1 AND hash = ?2",
            [account, old, new],
        )?;
        Ok(())
    }

    /// Change one's own password from the browser with this session, which is
    /// the only one that goes on.
    pub fn change_password(
        &mut self,
        account: &str,
        session: &Hash,
        old: &str,
        new: &str,
    ) -> Result<(), Problem> {
        let change = begin(&mut self.connection)?;
        let changed = change.execute(
            "UPDATE passwords SET hash = ?3 WHERE account = ?1 AND hash = ?2",
            [account, old, new],
        )?;
        if changed == 0 {
            // Somebody was faster, so what was checked isn't the password now.
            return Err(Problem::WrongPassword);
        }
        change.execute(
            "DELETE FROM sessions WHERE account = ?1 AND token_hash <> ?2",
            params![account, session],
        )?;
        change.execute("DELETE FROM password_resets WHERE account = ?1", [account])?;
        Ok(change.commit()?)
    }

    /// A link with which this member can set a new password.
    pub fn make_reset(&mut self, by: &str, id: &str, now: u64) -> Result<Reset, Problem> {
        let change = begin(&mut self.connection)?;
        let (by, member) = check(&change, by, Act::ResetPassword, id)?;
        activity::record_by(
            &change,
            now,
            Event::PasswordResetMade,
            &by,
            Some(&member.id),
        )?;
        let reset = insert_reset(&change, &member.id, now)?;
        change.commit()?;
        Ok(reset)
    }

    /// The same for any private account, found by its ID or else its username.
    /// This is only for whoever runs the server, never for a request.
    pub fn make_any_reset(&mut self, account: &str, now: u64) -> Result<Reset, Problem> {
        let change = begin(&mut self.connection)?;
        let id: Option<String> = change
            .query_row(
                "SELECT account FROM passwords WHERE account = ?1 OR username_key = ?2
                 ORDER BY account = ?1 DESC LIMIT 1",
                [account, &username_key(account)],
                |row| row.get(0),
            )
            .optional()?;
        let Some(id) = id else {
            return Err(match find(&change, account)? {
                Some(_) => Problem::NotAllowed("This account signs in with Discord."),
                None => Problem::NotFound,
            });
        };
        activity::record(&change, now, Event::PasswordResetMade, None, Some(&id))?;
        let reset = insert_reset(&change, &id, now)?;
        change.commit()?;
        Ok(reset)
    }

    /// Whose password a link is for. This doesn't use it up.
    pub fn reset_for(&self, code: &str, now: u64) -> Result<Login, Problem> {
        let query = "SELECT account FROM password_resets
                     WHERE code_hash = ?1 AND expires_at > ?2";
        let account: Option<String> = self
            .connection
            .query_row(query, params![secrets::hash(code), now], |row| row.get(0))
            .optional()?;
        let login = match account {
            Some(account) => self.login("account", &account)?,
            None => None,
        };
        login.ok_or(Problem::ResetInvalid)
    }

    /// Set the password a link is for, which uses the link up and ends all
    /// sessions of the account. Returns who can sign in with it.
    pub fn reset_password(
        &mut self,
        code: &str,
        hash: String,
        now: u64,
    ) -> Result<Entrant, Problem> {
        let change = begin(&mut self.connection)?;
        let query = "DELETE FROM password_resets
                     WHERE code_hash = ?1 AND expires_at > ?2 RETURNING account";
        let account: Option<String> = change
            .query_row(query, params![secrets::hash(code), now], |row| row.get(0))
            .optional()?;
        let account = account.ok_or(Problem::ResetInvalid)?;
        change.execute(
            "UPDATE passwords SET hash = ?2 WHERE account = ?1",
            [&account, &hash],
        )?;
        change.execute("DELETE FROM sessions WHERE account = ?1", [&account])?;
        change.commit()?;
        Ok(Entrant::Private { account, hash })
    }
}
