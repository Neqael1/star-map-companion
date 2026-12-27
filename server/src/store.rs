//! Accounts, sessions and invites in one SQLite file, and its backups.
//!
//! `DATA_DIR` holds `community.db`, a folder `backups`, and
//! `removed-accounts.txt`. The last one stays out of the backups on purpose: it
//! lists the public IDs of deleted accounts, so that an older database put back
//! in place loses them again at the next start. It also notes which removed
//! players were let back in, so that such a database doesn't block them again.

use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Row, Transaction, TransactionBehavior, params,
};
use serde::Serialize;

use crate::{
    discord::Player,
    problem::Problem,
    secrets::{self, Hash},
};

/// Never change one that has been released: add another.
const MIGRATIONS: &[&str] = &[include_str!("schema.sql")];

const DATABASE: &str = "community.db";
const REMOVED: &str = "removed-accounts.txt";
const BACKUPS: &str = "backups";
const BACKUPS_KEPT: usize = 14;

pub const DAY: u64 = 24 * 60 * 60 * 1000;
const SESSION_DAYS: u64 = 90;
/// More devices than anyone has. The ones used longest ago are signed out.
const SESSIONS_EACH: u32 = 20;
const OWNER_INVITE_DAYS: u64 = 7;

/// Crockford's base32: no I, L, O or U, which are easily misread.
const INVITE_DIGITS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const INVITE_LENGTH: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Owner,
    Member,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub role: Role,
}

#[derive(Serialize)]
pub struct Member {
    #[serde(flatten)]
    account: Account,
    joined_at: u64,
    last_seen_at: u64,
}

#[derive(Serialize)]
pub struct Blocked {
    id: String,
    name: String,
    blocked_at: u64,
}

pub struct Invite {
    pub id: String,
    pub code: String,
    pub uses_left: u32,
    pub expires_at: u64,
}

/// The one connection, shared by all requests. Its work blocks, so it runs on
/// threads of its own.
#[derive(Clone)]
pub struct Store(Arc<Mutex<Database>>);

impl Store {
    pub fn new(database: Database) -> Self {
        Self(Arc::new(Mutex::new(database)))
    }

    /// Nothing else touches the database while `work` runs. Once started it is
    /// finished, even if the player stops waiting.
    pub async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Database) -> Result<T, Problem> + Send + 'static,
    ) -> Result<T, Problem> {
        let database = self.0.clone();
        tokio::task::spawn_blocking(move || {
            work(&mut database.lock().unwrap_or_else(PoisonError::into_inner))
        })
        .await
        .unwrap_or(Err(Problem::Unavailable))
    }
}

pub struct Database {
    connection: Connection,
    folder: PathBuf,
}

impl Database {
    /// Open the database in `folder`, creating or updating it as needed.
    pub fn open(folder: &Path, now: u64) -> Result<Self, String> {
        Self::open_with(folder, now, MIGRATIONS)
    }

    fn open_with(folder: &Path, now: u64, migrations: &[&str]) -> Result<Self, String> {
        let unusable = |error: &dyn std::fmt::Display| {
            format!(
                "The data folder {} can't be used: {error}. It must exist and the user this \
                 server runs as (568 in the container) must be able to write to it.",
                folder.display()
            )
        };
        let path = folder.join(DATABASE);
        private_file(&path).map_err(|error| unusable(&error))?;
        let mut database = Self {
            connection: connect(&path).map_err(|error| unusable(&error))?,
            folder: folder.to_owned(),
        };
        database.migrate(now, migrations)?;
        database
            .remove_again(now)
            .map_err(|error| format!("{REMOVED} could not be applied: {error}."))?;
        Ok(database)
    }

    fn migrate(&mut self, now: u64, migrations: &[&str]) -> Result<(), String> {
        let version = version(&self.connection).map_err(|error| {
            format!("{DATABASE} can't be read: {error}. The README says how to restore a backup.")
        })?;
        if version > migrations.len() {
            return Err(format!(
                "{DATABASE} was made by a newer version of this server. Run that version, or \
                 restore a backup from before the update."
            ));
        }
        if version == migrations.len() {
            return Ok(());
        }
        if version > 0 {
            back_up(&self.folder, now, &format!("-before-v{}", migrations.len())).map_err(
                |error| {
                    format!("The database was not updated, because it could not be backed up first: {error}.")
                },
            )?;
        }
        let failed = |error| format!("The database could not be updated: {error}.");
        // All steps or none, so that a failure leaves the old version usable.
        let change = begin(&mut self.connection).map_err(failed)?;
        for migration in &migrations[version..] {
            change.execute_batch(migration).map_err(failed)?;
        }
        change
            .pragma_update(None, "user_version", migrations.len())
            .map_err(failed)?;
        change.commit().map_err(failed)
    }

    /// Delete accounts that were deleted before, in case this is an old
    /// database that still has them.
    fn remove_again(&mut self, now: u64) -> Result<(), Box<dyn std::error::Error>> {
        let list = match fs::read_to_string(self.folder.join(REMOVED)) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            list => list?,
        };
        let change = begin(&mut self.connection)?;
        let mut removed = 0;
        // In the order it happened, so that the last word on a player counts.
        for line in list.lines() {
            let (id, what) = line.split_once(' ').unwrap_or((line, ""));
            match what {
                "blocked" => {
                    block(&change, id, now)?;
                }
                "unblocked" => {
                    change.execute("DELETE FROM blocked WHERE id = ?1", [id])?;
                }
                _ => {}
            }
            removed += change.execute("DELETE FROM accounts WHERE id = ?1", [id])?;
        }
        change.commit()?;
        if removed > 0 {
            println!("Deleted {removed} account(s) again that an older database still had.");
        }
        Ok(())
    }

    /// Whether the database can be read.
    pub fn check(&self) -> Result<(), Problem> {
        let query = "SELECT count(*) FROM (SELECT 1 FROM accounts LIMIT 1)";
        Ok(self.connection.query_row(query, [], |_| Ok(()))?)
    }

    /// A new invite for an owner, replacing any earlier one. This is only for
    /// whoever runs the server, never for a request.
    pub fn owner_invite(&mut self, now: u64) -> Result<Invite, Problem> {
        let change = begin(&mut self.connection)?;
        change.execute("DELETE FROM invites WHERE role = 'owner'", [])?;
        let expires_at = now + OWNER_INVITE_DAYS * DAY;
        let invite = insert_invite(&change, Role::Owner, 1, expires_at, None)?;
        change.commit()?;
        Ok(invite)
    }

    pub fn is_empty(&self) -> Result<bool, Problem> {
        let query = "SELECT NOT EXISTS (SELECT 1 FROM accounts)";
        Ok(self.connection.query_row(query, [], |row| row.get(0))?)
    }

    pub fn has_owner(&self) -> Result<bool, Problem> {
        Ok(owners(&self.connection)? > 0)
    }

    /// Sign a player in on a new device, creating their account if the invite
    /// allows it. Returns the session's token.
    pub fn sign_in(
        &mut self,
        player: &Player,
        invite: Option<&str>,
        device: &str,
        now: u64,
    ) -> Result<(String, Account), Problem> {
        let change = begin(&mut self.connection)?;
        let usable = invite
            .and_then(read_invite_code)
            .map(|code| {
                let query = "SELECT id, role FROM invites WHERE code = ?1 AND expires_at > ?2";
                change
                    .query_row(query, params![code, now], |row| {
                        Ok((row.get::<_, String>(0)?, role(row, 1)?))
                    })
                    .optional()
            })
            .transpose()?
            .flatten();
        let for_owner = matches!(usable, Some((_, Role::Owner)));

        let blocked: bool = change.query_row(
            "SELECT EXISTS (SELECT 1 FROM blocked WHERE discord_id = ?1)",
            [&player.id],
            |row| row.get(0),
        )?;
        if blocked && !for_owner {
            return Err(Problem::Blocked);
        }
        // An owner's invite comes from whoever runs the server, so it outranks
        // what an owner's account decided.
        let unblocked: Option<String> = change
            .query_row(
                "DELETE FROM blocked WHERE discord_id = ?1 RETURNING id",
                [&player.id],
                |row| row.get(0),
            )
            .optional()?;

        let known = change
            .query_row(
                "SELECT id, name, role FROM accounts WHERE discord_id = ?1",
                [&player.id],
                account,
            )
            .optional()?;
        let account = match known {
            Some(known) => {
                let role = match usable {
                    // Also for somebody who is an owner already: they believe
                    // it is used, so nobody else may find it still working.
                    Some((invite, Role::Owner)) => {
                        use_up(&change, &invite)?;
                        Role::Owner
                    }
                    _ => known.role,
                };
                change.execute(
                    "UPDATE accounts SET name = ?2, role = ?3, last_seen_at = ?4 WHERE id = ?1",
                    params![known.id, player.name, role_name(role), day(now)],
                )?;
                Account {
                    id: known.id,
                    name: player.name.clone(),
                    role,
                }
            }
            None => {
                let (invite, role) = match (invite, usable) {
                    (None, _) => return Err(Problem::InviteRequired),
                    (_, None) => return Err(Problem::InviteInvalid),
                    (_, Some(usable)) => usable,
                };
                use_up(&change, &invite)?;
                let account = Account {
                    id: secrets::public_id(),
                    name: player.name.clone(),
                    role,
                };
                change.execute(
                    "INSERT INTO accounts (id, discord_id, name, role, joined_at, last_seen_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        account.id,
                        player.id,
                        account.name,
                        role_name(role),
                        now,
                        day(now)
                    ],
                )?;
                account
            }
        };

        let token = secrets::secret();
        change.execute(
            "DELETE FROM sessions WHERE token_hash IN (
                 SELECT token_hash FROM sessions WHERE account = ?1
                 ORDER BY last_used_at DESC LIMIT -1 OFFSET ?2)",
            params![account.id, SESSIONS_EACH - 1],
        )?;
        change.execute(
            "INSERT INTO sessions (token_hash, account, device, last_used_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![secrets::hash(&token), account.id, device, day(now)],
        )?;
        if let Some(id) = unblocked {
            remember(&self.folder, &id, "unblocked")?;
        }
        change.commit()?;
        Ok((token, account))
    }

    /// Whose session this is.
    pub fn session(&mut self, token: &Hash, now: u64) -> Result<Account, Problem> {
        let today = day(now);
        let found = self
            .connection
            .query_row(
                "SELECT id, name, role, last_used_at FROM sessions JOIN accounts ON id = account
                 WHERE token_hash = ?1 AND last_used_at >= ?2",
                params![token, oldest_session(now)],
                |row| Ok((account(row)?, row.get::<_, u64>(3)?)),
            )
            .optional()?;
        let (account, last_used) = found.ok_or(Problem::SignedOut)?;
        if last_used < today {
            let change = begin(&mut self.connection)?;
            change.execute(
                "UPDATE sessions SET last_used_at = ?2 WHERE token_hash = ?1",
                params![token, today],
            )?;
            change.execute(
                "UPDATE accounts SET last_seen_at = ?2 WHERE id = ?1",
                params![account.id, today],
            )?;
            change.commit()?;
        }
        Ok(account)
    }

    pub fn sign_out(&mut self, token: &Hash) -> Result<(), Problem> {
        self.connection
            .execute("DELETE FROM sessions WHERE token_hash = ?1", [token])?;
        Ok(())
    }

    pub fn sign_out_everywhere(&mut self, account: &str) -> Result<(), Problem> {
        self.connection
            .execute("DELETE FROM sessions WHERE account = ?1", [account])?;
        Ok(())
    }

    /// Delete a player's own account and all that belongs to it.
    pub fn delete_own_account(&mut self, account: &Account) -> Result<(), Problem> {
        let change = begin(&mut self.connection)?;
        let accounts: u32 =
            change.query_row("SELECT count(*) FROM accounts", [], |row| row.get(0))?;
        if account.role == Role::Owner && owners(&change)? == 1 && accounts > 1 {
            return Err(Problem::NotAllowed(
                "You are the only owner, so you can't delete your account while others still have \
                 one. Remove them first, or have whoever runs the server make another owner.",
            ));
        }
        delete_account(change, &self.folder, &account.id, "")
    }

    /// Delete somebody's account and keep that Discord user from coming back.
    pub fn remove_account(&mut self, id: &str, now: u64) -> Result<(), Problem> {
        let change = begin(&mut self.connection)?;
        if !block(&change, id, now)? {
            return Err(Problem::NotFound);
        }
        delete_account(change, &self.folder, id, "blocked")
    }

    /// The removed players who are still kept out.
    pub fn blocked(&self) -> Result<Vec<Blocked>, Problem> {
        let mut query = self
            .connection
            .prepare("SELECT id, name, blocked_at FROM blocked ORDER BY blocked_at, name, id")?;
        let blocked = query.query_map([], |row| {
            Ok(Blocked {
                id: row.get(0)?,
                name: row.get(1)?,
                blocked_at: row.get(2)?,
            })
        })?;
        Ok(blocked.collect::<Result<_, _>>()?)
    }

    /// Let a removed player join again. They still need an invite.
    pub fn unblock(&mut self, id: &str) -> Result<(), Problem> {
        let change = begin(&mut self.connection)?;
        if change.execute("DELETE FROM blocked WHERE id = ?1", [id])? == 0 {
            return Err(Problem::NotFound);
        }
        // Before the commit, like a removal.
        remember(&self.folder, id, "unblocked")?;
        Ok(change.commit()?)
    }

    pub fn accounts(&self) -> Result<Vec<Member>, Problem> {
        let mut query = self.connection.prepare(
            "SELECT id, name, role, joined_at, last_seen_at FROM accounts ORDER BY joined_at, id",
        )?;
        let accounts = query.query_map([], |row| {
            Ok(Member {
                account: account(row)?,
                joined_at: row.get(3)?,
                last_seen_at: row.get(4)?,
            })
        })?;
        Ok(accounts.collect::<Result<_, _>>()?)
    }

    /// Invites that still work. Those for an owner stay out of the list, so
    /// that nobody hands out the ownership by mistake.
    pub fn invites(&self, now: u64) -> Result<Vec<Invite>, Problem> {
        let mut query = self.connection.prepare(
            "SELECT id, code, uses_left, expires_at FROM invites
             WHERE role = 'member' AND expires_at > ?1 ORDER BY expires_at, id",
        )?;
        let invites = query.query_map([now], |row| {
            Ok(Invite {
                id: row.get(0)?,
                code: row.get(1)?,
                uses_left: row.get(2)?,
                expires_at: row.get(3)?,
            })
        })?;
        Ok(invites.collect::<Result<_, _>>()?)
    }

    pub fn invite(
        &mut self,
        creator: &str,
        uses: u32,
        days: u32,
        now: u64,
    ) -> Result<Invite, Problem> {
        let expires_at = now + u64::from(days) * DAY;
        insert_invite(
            &self.connection,
            Role::Member,
            uses,
            expires_at,
            Some(creator),
        )
    }

    pub fn delete_invite(&mut self, id: &str) -> Result<(), Problem> {
        let deleted = self.connection.execute(
            "DELETE FROM invites WHERE id = ?1 AND role = 'member'",
            [id],
        )?;
        if deleted == 0 {
            return Err(Problem::NotFound);
        }
        Ok(())
    }

    /// Forget sessions and invites that have run out.
    pub fn tidy(&mut self, now: u64) -> Result<(), Problem> {
        self.connection.execute(
            "DELETE FROM sessions WHERE last_used_at < ?1",
            [oldest_session(now)],
        )?;
        self.connection
            .execute("DELETE FROM invites WHERE expires_at <= ?1", [now])?;
        // What was deleted can still be read in SQLite's log until it is emptied.
        let empty_log = "PRAGMA wal_checkpoint(TRUNCATE)";
        self.connection.query_row(empty_log, [], |_| Ok(()))?;
        Ok(())
    }
}

fn connect(path: &Path) -> rusqlite::Result<Connection> {
    let connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.pragma_update(None, "journal_mode", "wal")?;
    connection.pragma_update(None, "synchronous", "full")?;
    connection.pragma_update(None, "foreign_keys", true)?;
    // Overwrite what is deleted instead of leaving it readable in the file.
    connection.pragma_update(None, "secure_delete", true)?;
    // The container has no other place to write to.
    connection.pragma_update(None, "temp_store", "memory")?;
    Ok(connection)
}

/// Take the right to write at once, so that nothing read here can change
/// before it is acted on. Unless committed, everything is undone.
fn begin(connection: &mut Connection) -> rusqlite::Result<Transaction<'_>> {
    connection.transaction_with_behavior(TransactionBehavior::Immediate)
}

fn version(connection: &Connection) -> rusqlite::Result<usize> {
    connection.query_row("PRAGMA user_version", [], |row| row.get(0))
}

fn day(now: u64) -> u64 {
    now - now % DAY
}

/// The last day of use that still counts.
fn oldest_session(now: u64) -> u64 {
    day(now).saturating_sub(SESSION_DAYS * DAY)
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Owner => "owner",
        Role::Member => "member",
    }
}

fn role(row: &Row, column: usize) -> rusqlite::Result<Role> {
    let owner = row.get::<_, String>(column)? == role_name(Role::Owner);
    Ok(if owner { Role::Owner } else { Role::Member })
}

/// Reads the columns `id, name, role`.
fn account(row: &Row) -> rusqlite::Result<Account> {
    Ok(Account {
        id: row.get(0)?,
        name: row.get(1)?,
        role: role(row, 2)?,
    })
}

fn owners(connection: &Connection) -> rusqlite::Result<u32> {
    let query = "SELECT count(*) FROM accounts WHERE role = 'owner'";
    connection.query_row(query, [], |row| row.get(0))
}

/// Returns false if there is no such account.
fn block(change: &Transaction, id: &str, now: u64) -> rusqlite::Result<bool> {
    let blocked = change.execute(
        "INSERT OR REPLACE INTO blocked (discord_id, id, name, blocked_at)
         SELECT discord_id, id, name, ?2 FROM accounts WHERE id = ?1",
        params![id, day(now)],
    )?;
    Ok(blocked > 0)
}

/// Its sessions and invites go with it. `what` is `blocked` for a removed
/// player, else empty.
fn delete_account(change: Transaction, folder: &Path, id: &str, what: &str) -> Result<(), Problem> {
    change.execute("DELETE FROM accounts WHERE id = ?1", [id])?;
    // Before the commit: an account that can't be listed isn't deleted either.
    remember(folder, id, what)?;
    Ok(change.commit()?)
}

/// Add a line to the list that a restored database is brought up to date from.
fn remember(folder: &Path, id: &str, what: &str) -> Result<(), Problem> {
    let append = || -> io::Result<()> {
        let mut list = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(folder.join(REMOVED))?;
        let space = if what.is_empty() { "" } else { " " };
        list.write_all(format!("{id}{space}{what}\n").as_bytes())?;
        list.sync_all()
    };
    append().map_err(|error| {
        eprintln!("{REMOVED} could not be written: {error}");
        Problem::Unavailable
    })
}

fn insert_invite(
    connection: &Connection,
    role: Role,
    uses: u32,
    expires_at: u64,
    creator: Option<&str>,
) -> Result<Invite, Problem> {
    let invite = Invite {
        id: secrets::public_id(),
        code: secrets::random::<INVITE_LENGTH>()
            .map(|byte| char::from(INVITE_DIGITS[usize::from(byte % 32)]))
            .iter()
            .collect(),
        uses_left: uses,
        expires_at,
    };
    connection.execute(
        "INSERT INTO invites (id, code, role, uses_left, expires_at, created_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            invite.id,
            invite.code,
            role_name(role),
            invite.uses_left,
            invite.expires_at,
            creator
        ],
    )?;
    Ok(invite)
}

fn use_up(change: &Transaction, invite: &str) -> rusqlite::Result<()> {
    let last = change.execute(
        "DELETE FROM invites WHERE id = ?1 AND uses_left = 1",
        [invite],
    )?;
    if last == 0 {
        change.execute(
            "UPDATE invites SET uses_left = uses_left - 1 WHERE id = ?1",
            [invite],
        )?;
    }
    Ok(())
}

/// The code from an invite as typed or pasted: in lower case, with dashes, with
/// letters that look like digits, or as the whole link.
fn read_invite_code(text: &str) -> Option<String> {
    let code: String = text
        .trim()
        .rsplit('/')
        .next()?
        .chars()
        .filter(|character| *character != '-')
        .take(INVITE_LENGTH + 1)
        .map(|character| match character.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect();
    let valid =
        code.len() == INVITE_LENGTH && code.bytes().all(|byte| INVITE_DIGITS.contains(&byte));
    valid.then_some(code)
}

/// Make sure a file exists that only this user can read.
fn private_file(path: &Path) -> io::Result<()> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .map(drop)
}

/// Held by a running server, so that nothing is restored under its feet and no
/// second server uses the same data. The system lets go of it if we crash.
pub struct Lock(#[expect(dead_code, reason = "closing the file ends the lock")] File);

impl Lock {
    pub fn take(folder: &Path) -> Result<Self, String> {
        let path = folder.join("lock");
        let file = private_file(&path)
            .and_then(|()| File::open(&path))
            .map_err(|error| {
                format!(
                    "The data folder {} can't be used: {error}. It must exist and the user this \
                     server runs as (568 in the container) must be able to write to it.",
                    folder.display()
                )
            })?;
        match file.try_lock() {
            Ok(()) => Ok(Self(file)),
            Err(fs::TryLockError::WouldBlock) => Err(format!(
                "Another server is using the data folder {}. Stop it first.",
                folder.display()
            )),
            Err(fs::TryLockError::Error(error)) => Err(format!(
                "The data folder {} can't be locked: {error}.",
                folder.display()
            )),
        }
    }
}

type Failure = Box<dyn std::error::Error>;

/// Copy the database in `folder` into its backups, whether or not it is in use.
/// Returns the new file's name.
fn back_up(folder: &Path, now: u64, reason: &str) -> Result<String, Failure> {
    let backups = folder.join(BACKUPS);
    if !backups.is_dir() {
        DirBuilder::new().mode(0o700).create(&backups)?;
    }
    let connection = Connection::open_with_flags(
        folder.join(DATABASE),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(Duration::from_secs(5))?;
    let time: String = connection.query_row(
        "SELECT strftime('%Y-%m-%d-%H%M%S', ?1 / 1000, 'unixepoch')",
        [now],
        |row| row.get(0),
    )?;
    let name = format!("community-{time}{reason}.db");
    // A name of its own until it is complete, so that a crash or a full disk
    // never leaves half a backup that looks like a whole one.
    let unfinished = backups.join("unfinished.tmp");
    remove_if_there(&unfinished)?;
    // SQLite writes into an empty file, which keeps our permissions.
    private_file(&unfinished)?;
    let copied = unfinished
        .to_str()
        .ok_or("the path of the data folder isn't plain text")
        .map_err(Failure::from)
        .and_then(|path| Ok(connection.execute("VACUUM INTO ?1", [path])?))
        .and_then(|_| Ok(File::open(&unfinished)?.sync_all()?))
        .and_then(|()| Ok(fs::rename(&unfinished, backups.join(&name))?));
    if let Err(error) = copied {
        let _ = fs::remove_file(&unfinished);
        return Err(error);
    }
    File::open(&backups)?.sync_all()?;
    for old in backup_names(folder)?.iter().rev().skip(BACKUPS_KEPT) {
        fs::remove_file(backups.join(old))?;
    }
    Ok(name)
}

fn remove_if_there(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Oldest first, because the names start with the time.
pub fn backup_names(folder: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(folder.join(BACKUPS)) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut names: Vec<_> = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with("community-") && name.ends_with(".db"))
        .collect();
    names.sort();
    Ok(names)
}

/// Make this day's backup unless there is one. Called every hour, so that a
/// server that is off at night has backups too.
pub fn back_up_daily(folder: &Path, now: u64) -> Result<(), Failure> {
    let today: String = Connection::open_in_memory()?.query_row(
        "SELECT strftime('community-%Y-%m-%d', ?1 / 1000, 'unixepoch')",
        [now],
        |row| row.get(0),
    )?;
    let made = backup_names(folder)?;
    if !made.iter().any(|name| name.starts_with(&today)) {
        back_up(folder, now, "")?;
    }
    Ok(())
}

/// Put a backup in the place of the database. The caller holds the lock.
/// Returns what became of the database that was there.
pub fn restore(folder: &Path, name: &str, now: u64) -> Result<String, String> {
    let known =
        backup_names(folder).map_err(|error| format!("{BACKUPS} can't be read: {error}."))?;
    if !known.iter().any(|backup| backup == name) {
        return Err(format!("There is no backup called \"{name}\"."));
    }
    let failed = |error: Failure| format!("Nothing was restored: {error}.");
    let restored = folder.join("restoring.db");
    let current = folder.join(DATABASE);
    let blocks = read_blocks(&current);
    prepare_restored(
        &folder.join(BACKUPS).join(name),
        &restored,
        blocks.as_deref().unwrap_or_default(),
    )
    .map_err(failed)?;

    let mut replaced = if !current.exists() {
        "There was no database to replace.".to_owned()
    } else if let Ok(backup) = back_up(folder, now, "-before-restore") {
        format!("The database it replaced is now the backup {backup}.")
    } else {
        // Damaged, or the disk is full. Either way it isn't ours to throw away.
        for end in ["", "-wal"] {
            let from = folder.join(format!("{DATABASE}{end}"));
            let to = folder.join(format!("replaced-{now}.db{end}"));
            if from.exists() {
                fs::rename(from, to).map_err(|error| failed(error.into()))?;
            }
        }
        format!("The database it replaced could not be backed up and is now replaced-{now}.db.")
    };
    // SQLite would apply a log left by the old database to the restored one.
    for end in ["-wal", "-shm"] {
        remove_if_there(&folder.join(format!("{DATABASE}{end}")))
            .map_err(|error| failed(error.into()))?;
    }
    fs::rename(&restored, &current)
        .and_then(|()| File::open(folder)?.sync_all())
        .map_err(|error| failed(error.into()))?;
    if blocks.is_err() {
        replaced.push_str(
            " Whom you removed could not be read from it, so removed players who joined after \
             this backup was made are no longer blocked.",
        );
    }
    Ok(replaced)
}

/// A row of the table `blocked`.
type Block = (String, String, String, u64);

/// Who is kept out in the database about to be replaced. The backup may never
/// have heard of them.
fn read_blocks(database: &Path) -> rusqlite::Result<Vec<Block>> {
    // Not creating it, and writing only so far as SQLite's log needs it.
    let connection = Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let mut query = connection.prepare("SELECT discord_id, id, name, blocked_at FROM blocked")?;
    let blocks = query.query_map([], |row| row.try_into())?;
    blocks.collect()
}

/// Copy a backup, check it and add `blocks`. Sessions and invites are left out:
/// some of them may have been ended since because they fell into the wrong hands.
fn prepare_restored(backup: &Path, restored: &Path, blocks: &[Block]) -> Result<(), Failure> {
    remove_if_there(restored)?;
    private_file(restored)?;
    fs::write(restored, fs::read(backup)?)?;
    let connection = Connection::open(restored)?;
    let health: String = connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if health != "ok" {
        return Err("this backup is damaged".into());
    }
    if !(1..=MIGRATIONS.len()).contains(&version(&connection)?) {
        return Err("this backup was made by a newer version of this server".into());
    }
    connection.pragma_update(None, "secure_delete", true)?;
    connection.pragma_update(None, "journal_mode", "memory")?;
    connection.execute_batch("DELETE FROM sessions; DELETE FROM invites;")?;
    for block in blocks {
        connection.execute(
            "INSERT OR REPLACE INTO blocked (discord_id, id, name, blocked_at)
             VALUES (?1, ?2, ?3, ?4)",
            block.clone(),
        )?;
        // Under an ID the list of removed accounts may say something else about.
        connection.execute("DELETE FROM accounts WHERE discord_id = ?1", [&block.0])?;
    }
    connection.close().map_err(|(_, error)| error)?;
    File::open(restored)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
