//! Accounts, sessions and invites in one SQLite file, and its backups. Ranks,
//! hauls, operations, the activity log and feedback reports, in the same file,
//! have modules of their own.
//!
//! `DATA_DIR` holds `community.db`, a folder `backups`, and
//! `removed-accounts.txt`. The last one stays out of the backups on purpose: it
//! lists the public IDs of deleted accounts, so that an older database put back
//! in place loses them again at the next start. It also notes which removed
//! players were let back in, so that such a database doesn't block them again.

mod activity;
mod allowances;
mod feedback;
mod hauls;
mod operations;
mod presence;
mod private;
mod ranks;

use std::{
    cmp::Reverse,
    collections::HashMap,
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
use serde::{Deserialize, Serialize};

use self::{
    activity::Event,
    allowances::Allowances,
    ranks::{ACCOUNTS, Act, DEFAULT_RANK, RankName, account, check, find, reader},
};
pub use self::{
    activity::Page,
    feedback::Entry,
    hauls::{Board, FreeParts, Haul, NewHaul, Outcome, Progress},
    operations::{Edit, NewOperation, Operation, OperationList, Signup},
    private::{KNOWN_DAYS, Login, Reset},
    ranks::{Permission, Permissions, ShownRank},
};
use crate::{
    discord::{self, Player},
    live::Live,
    problem::Problem,
    secrets::{self, Hash},
    text,
};

/// Never change one that has been released: add another.
const MIGRATIONS: &[&str] = &[
    include_str!("schema.sql"),
    include_str!("schema-2.sql"),
    include_str!("schema-3.sql"),
    include_str!("schema-4.sql"),
    include_str!("schema-5.sql"),
    include_str!("schema-6.sql"),
    include_str!("schema-7.sql"),
    include_str!("schema-8.sql"),
];

/// The version since which members can appear offline.
const CHOICES_SINCE: usize = 4;
/// The same for hauls.
const HAULS_SINCE: usize = 5;
/// And for operations.
const OPERATIONS_SINCE: usize = 8;
/// Added to the number that counts changes of hauls, or of operations, when the
/// one to go on from can't be read. More changes than there are between two
/// backups.
const FAR_AHEAD: u64 = 1_000_000;

const DATABASE: &str = "community.db";
const REMOVED: &str = "removed-accounts.txt";
const BACKUPS: &str = "backups";
const BACKUPS_KEPT: usize = 14;

const HOUR: u64 = 60 * 60 * 1000;
pub const DAY: u64 = 24 * HOUR;
const SESSION_DAYS: u64 = 90;
/// More devices than anyone has. The ones used longest ago are signed out.
const SESSIONS_EACH: u32 = 20;
/// The same for browsers.
const WEB_SESSIONS_EACH: u32 = 5;
/// How long a browser stays signed in, however much it is used.
pub const WEB_SESSION_DAYS: u64 = 7;
/// More than anyone needs at once, or a single member could fill the disk.
const INVITES_EACH: u32 = 100;
const OWNER_INVITE_DAYS: u64 = 7;

/// Crockford's base32: no I, L, O or U, which are easily misread.
const INVITE_DIGITS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const INVITE_LENGTH: usize = 12;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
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
    /// An owner's isn't told, because it has no effect.
    pub rank: Option<RankName>,
    pub permissions: Permissions,
    /// Only those further down can be acted on.
    #[serde(skip)]
    level: u32,
    /// Whether it has a password instead of Discord.
    #[serde(skip)]
    pub private: bool,
}

/// Somebody who proved who they are and wants in.
#[derive(Clone)]
pub enum Entrant {
    Discord(Player),
    /// With the hash that their password was right for. If the account has
    /// another one by now, this is worth nothing any more.
    Private {
        account: String,
        hash: String,
    },
    /// Somebody who wants a private account made.
    New {
        username: String,
        hash: String,
    },
}

impl From<&Player> for Entrant {
    fn from(player: &Player) -> Self {
        Self::Discord(player.clone())
    }
}

/// An account as another one sees it.
#[derive(Serialize)]
pub struct Member {
    id: String,
    name: String,
    role: Role,
    rank: Option<RankName>,
    joined_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_seen_at: Option<u64>,
    can: Vec<Act>,
}

impl Member {
    /// For a server that doesn't let anybody sign in with a password.
    pub fn without_password(mut self) -> Self {
        self.can.retain(|act| *act != Act::ResetPassword);
        self
    }
}

#[derive(Serialize)]
pub struct Blocked {
    id: String,
    name: String,
    blocked_at: u64,
    can: &'static [&'static str],
}

pub struct Invite {
    pub id: String,
    pub code: String,
    pub uses_left: u32,
    pub expires_at: u64,
    /// The name of who made it, unless the server itself did.
    pub by: Option<String>,
}

/// The one connection, shared by all requests. Its work blocks, so it runs on
/// threads of its own.
#[derive(Clone)]
pub struct Store {
    database: Arc<Mutex<Database>>,
    live: Arc<Live>,
}

impl Store {
    pub fn new(database: Database) -> Self {
        let live = Live::default();
        live.follow_hauls(&database);
        live.follow_operations(&database);
        Self {
            database: Arc::new(Mutex::new(database)),
            live: Arc::new(live),
        }
    }

    /// Who is online. It hears of every change to the database before anything
    /// else can happen there, so nobody stays online whose session has ended.
    pub fn live(&self) -> &Arc<Live> {
        &self.live
    }

    /// Nothing else touches the database while `work` runs. Once started it is
    /// finished, even if the player stops waiting.
    pub async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Database) -> Result<T, Problem> + Send + 'static,
    ) -> Result<T, Problem> {
        let Self { database, live } = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut database = database.lock().unwrap_or_else(PoisonError::into_inner);
            let before = database.connection.total_changes();
            let result = work(&mut database);
            if database.connection.total_changes() != before {
                live.follow_changes(&mut database);
            }
            result
        })
        .await
        .unwrap_or(Err(Problem::Unavailable))
    }
}

pub struct Database {
    connection: Connection,
    folder: PathBuf,
    /// Who has just got a new password, until the live connection has heard.
    /// Their sessions have ended, but they are expected back.
    new_password: Option<String>,
    /// For hauls, and apart from them for operations.
    allowances: Allowances,
    operation_allowances: Allowances,
    /// What listing free parts has cost SQLite.
    #[cfg(test)]
    free_steps: hauls::Steps,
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
            new_password: None,
            allowances: Allowances::new(),
            operation_allowances: Allowances::new(),
            #[cfg(test)]
            free_steps: hauls::Steps::default(),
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
        update(&mut self.connection, migrations).map_err(failed)
    }

    /// Delete accounts that were deleted before, in case this is an old
    /// database that still has them.
    fn remove_again(&mut self, now: u64) -> Result<(), Box<dyn std::error::Error>> {
        let list = match fs::read_to_string(self.folder.join(REMOVED)) {
            Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
            list => list?,
        };
        let change = begin(&mut self.connection)?;
        let mut removed = 0;
        // In the order it happened, so that the last word on a player counts.
        for line in list.lines() {
            let (id, what) = line.split_once(' ').unwrap_or((line, ""));
            match what {
                "blocked" => {
                    // The list doesn't say whose decision it was.
                    block(&change, id, true, now)?;
                }
                "unblocked" => {
                    change.execute("DELETE FROM blocked WHERE id = ?1", [id])?;
                }
                _ => {}
            }
            removed += delete_account(&change, id, now)?;
        }
        activity::forget_strangers(&change)?;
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
        who: impl Into<Entrant>,
        invite: Option<&str>,
        device: &str,
        now: u64,
    ) -> Result<(String, Account), Problem> {
        let (token, account, _) = self.enter(who.into(), invite, device, None, now)?;
        Ok((token, account))
    }

    /// The same in a browser, instead of the session it had. Returns the secret
    /// for its cookie, and whether this made a new account.
    pub fn sign_in_on_web(
        &mut self,
        who: impl Into<Entrant>,
        invite: Option<&str>,
        replaces: Option<Hash>,
        now: u64,
    ) -> Result<(String, bool), Problem> {
        let web = Some(replaces);
        let (secret, _, joined) = self.enter(who.into(), invite, "Web browser", web, now)?;
        Ok((secret, joined))
    }

    /// `web` is there for a browser, with the session this one replaces.
    fn enter(
        &mut self,
        who: Entrant,
        invite: Option<&str>,
        device: &str,
        web: Option<Option<Hash>>,
        now: u64,
    ) -> Result<(String, Account, bool), Problem> {
        let change = begin(&mut self.connection)?;
        let usable = find_invite(&change, invite, now)?;
        // The ID is only used if this makes a new account.
        let new_id = secrets::public_id();
        // What a player is recognised by.
        let key = match &who {
            // What Discord sends was checked. This makes sure once more that
            // nobody gets into a private account from there.
            Entrant::Discord(player) if !discord::is_id(&player.id) => {
                return Err(Problem::Unavailable);
            }
            Entrant::Discord(player) => player.id.clone(),
            Entrant::Private { account, .. } => private::key(account),
            Entrant::New { .. } => private::key(&new_id),
        };
        let for_owner = matches!(usable, Some((_, Role::Owner, _)));

        let blocked: bool = change.query_row(
            "SELECT EXISTS (SELECT 1 FROM blocked WHERE discord_id = ?1)",
            [&key],
            |row| row.get(0),
        )?;
        // The password of a removed player is gone, so there is no way back
        // into that account.
        if blocked && (!for_owner || matches!(who, Entrant::Private { .. })) {
            return Err(Problem::Blocked);
        }
        if let Entrant::Private { account, hash } = &who
            && !private::is_current(&change, account, hash)?
        {
            return Err(Problem::CodeInvalid);
        }
        // An owner's invite comes from whoever runs the server, so it outranks
        // what an owner's account decided.
        let unblocked: Option<String> = change
            .query_row(
                "DELETE FROM blocked WHERE discord_id = ?1 RETURNING id",
                [&key],
                |row| row.get(0),
            )
            .optional()?;
        if unblocked.is_some() {
            // Not written down: it would tell that the account made next is of
            // the player whose ID is wiped here.
            activity::forget_strangers(&change)?;
        }

        let known = change
            .query_row(
                "SELECT id, role FROM accounts WHERE discord_id = ?1",
                [&key],
                |row| Ok((row.get::<_, String>(0)?, role(row, 1)?)),
            )
            .optional()?;
        let joined = known.is_none();
        // At Discord it can change. A username stays.
        let name = match &who {
            Entrant::Discord(player) => Some(&player.name),
            Entrant::New { username, .. } => Some(username),
            Entrant::Private { .. } => None,
        };
        let id = match known {
            Some((id, old_role)) => {
                let role = match usable {
                    // Also for somebody who is an owner already: they believe
                    // it is used, so nobody else may find it still working.
                    Some((invite, Role::Owner, _)) => {
                        use_up(&change, &invite)?;
                        Role::Owner
                    }
                    _ => old_role,
                };
                if role != old_role {
                    private::end_resets(&change, &id)?;
                    activity::record(&change, now, Event::OwnerMade, None, Some(&id))?;
                }
                change.execute(
                    "UPDATE accounts SET name = coalesce(?2, name), role = ?3 WHERE id = ?1",
                    params![id, name, role_name(role)],
                )?;
                seen(&change, &id, day(now))?;
                id
            }
            None => {
                let (invite, role, maker) = match (invite, usable) {
                    (None, _) => return Err(Problem::InviteRequired),
                    (_, None) => return Err(Problem::InviteInvalid),
                    (_, Some(usable)) => usable,
                };
                use_up(&change, &invite)?;
                let id = new_id;
                change.execute(
                    "INSERT INTO accounts
                         (id, discord_id, name, role, joined_at, last_seen_at, seen_before,
                          rank)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7)",
                    params![id, key, name, role_name(role), now, day(now), DEFAULT_RANK],
                )?;
                if let Entrant::New { username, hash } = &who {
                    private::add(&change, &id, username, hash)?;
                }
                activity::record(&change, now, Event::Joined, maker.as_deref(), Some(&id))?;
                if role == Role::Owner {
                    activity::record(&change, now, Event::OwnerMade, None, Some(&id))?;
                }
                id
            }
        };

        let token = secrets::secret();
        if let Some(replaced) = web.flatten() {
            change.execute(
                "DELETE FROM sessions WHERE token_hash = ?1 AND web_until IS NOT NULL",
                [replaced],
            )?;
        }
        let (web_until, most) = match web {
            Some(_) => (Some(now + WEB_SESSION_DAYS * DAY), WEB_SESSIONS_EACH),
            None => (None, SESSIONS_EACH),
        };
        change.execute(
            "DELETE FROM sessions WHERE token_hash IN (
                 SELECT token_hash FROM sessions
                 WHERE account = ?1 AND (web_until IS NOT NULL) = ?2
                 ORDER BY last_used_at DESC, web_until DESC LIMIT -1 OFFSET ?3)",
            params![id, web.is_some(), most - 1],
        )?;
        change.execute(
            "INSERT INTO sessions (token_hash, account, device, last_used_at, web_until)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![secrets::hash(&token), id, device, day(now), web_until],
        )?;
        let account = reader(&change, &id)?;
        if let Some(id) = unblocked {
            remember(&self.folder, &id, "unblocked")?;
        }
        change.commit()?;
        Ok((token, account, joined))
    }

    /// Whose session this is, if it is one of an app.
    pub fn session(&mut self, token: &Hash, now: u64) -> Result<Account, Problem> {
        self.find_session(token, false, now)
    }

    /// Whose session this is, if it is one of a browser.
    pub fn web_session(&mut self, secret: &Hash, now: u64) -> Result<Account, Problem> {
        self.find_session(secret, true, now)
    }

    fn find_session(&mut self, token: &Hash, web: bool, now: u64) -> Result<Account, Problem> {
        let today = day(now);
        let found = self
            .connection
            .query_row(
                "SELECT account, last_used_at FROM sessions
                 WHERE token_hash = ?1 AND last_used_at >= ?2
                 AND (web_until IS NOT NULL) = ?3 AND coalesce(web_until > ?4, TRUE)",
                params![token, oldest_session(now), web, now],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, u64>(1)?)),
            )
            .optional()?;
        let (id, last_used) = found.ok_or(Problem::SignedOut)?;
        let account = find(&self.connection, &id)?.ok_or(Problem::SignedOut)?;
        if last_used < today {
            let change = begin(&mut self.connection)?;
            change.execute(
                "UPDATE sessions SET last_used_at = ?2 WHERE token_hash = ?1",
                params![token, today],
            )?;
            seen(&change, &account.id, today)?;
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

    /// Sign every browser out, because the page for them was turned off.
    pub fn end_web_sessions(&mut self) -> Result<(), Problem> {
        self.connection
            .execute("DELETE FROM sessions WHERE web_until IS NOT NULL", [])?;
        Ok(())
    }

    /// Delete a player's own account and all that belongs to it.
    pub fn delete_own_account(&mut self, id: &str, now: u64) -> Result<(), Problem> {
        let change = begin(&mut self.connection)?;
        let account = reader(&change, id)?;
        let accounts: u32 =
            change.query_row("SELECT count(*) FROM accounts", [], |row| row.get(0))?;
        if account.role == Role::Owner && owners(&change)? == 1 && accounts > 1 {
            return Err(Problem::NotAllowed(
                "You are the only owner, so you can't delete your account while others still have \
                 one. Make somebody else an owner first.",
            ));
        }
        delete_account(&change, id, now)?;
        activity::forget_strangers(&change)?;
        let rank = account.rank.as_ref();
        let rank = match rank.filter(|rank| rank.id != DEFAULT_RANK) {
            _ if account.role == Role::Owner => Some("Owner"),
            rank => rank.map(|rank| &*rank.name),
        };
        activity::record(&change, now, Event::Left { rank }, None, None)?;
        // Before the commit: an account that can't be listed isn't deleted either.
        remember(&self.folder, id, "")?;
        Ok(change.commit()?)
    }

    /// Delete somebody's account and keep that Discord user from coming back, or
    /// anybody from taking that username.
    pub fn remove_account(&mut self, by: &str, id: &str, now: u64) -> Result<(), Problem> {
        let change = begin(&mut self.connection)?;
        let (by, removed) = check(&change, by, Act::Remove, id)?;
        activity::record_by(&change, now, Event::Removed, &by, Some(&removed.id))?;
        block(&change, &removed.id, by.role == Role::Owner, now)?;
        delete_account(&change, &removed.id, now)?;
        // Before the commit, like a deletion.
        remember(&self.folder, &removed.id, "blocked")?;
        Ok(change.commit()?)
    }

    /// The removed players who are still kept out.
    pub fn blocked(&mut self, by: &str) -> Result<Vec<Blocked>, Problem> {
        let change = self.connection.transaction()?;
        let by = reader(&change, by)?;
        by.need(Permission::RemoveMembers)?;
        let names = names(&change)?;
        let mut query = change.prepare(
            "SELECT id, name, blocked_at, by_owner FROM blocked ORDER BY blocked_at, name, id",
        )?;
        let blocked = query.query_map([], |row| {
            let (id, name): (String, String) = (row.get(0)?, row.get(1)?);
            let may = may_let_back_in(&by, row.get(3)?).is_ok();
            Ok(Blocked {
                name: names.get(&id).cloned().unwrap_or(name),
                id,
                blocked_at: row.get(2)?,
                can: if may { &["let_back_in"] } else { &[] },
            })
        })?;
        Ok(blocked.collect::<Result<_, _>>()?)
    }

    /// Let a removed player join again. They still need an invite.
    pub fn unblock(&mut self, by: &str, id: &str, now: u64) -> Result<(), Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        by.need(Permission::RemoveMembers)?;
        let query = "SELECT by_owner FROM blocked WHERE id = ?1";
        let by_owner = change.query_row(query, [id], |row| row.get(0)).optional()?;
        may_let_back_in(&by, by_owner.ok_or(Problem::NotFound)?)?;
        activity::record_by(&change, now, Event::LetBackIn, &by, None)?;
        change.execute("DELETE FROM blocked WHERE id = ?1", [id])?;
        // Who it was is forgotten with the block.
        activity::forget_strangers(&change)?;
        // Before the commit, like a removal.
        remember(&self.folder, id, "unblocked")?;
        Ok(change.commit()?)
    }

    /// Everybody, as the account `by` sees them: owners first, then by rank.
    pub fn accounts(&mut self, by: &str, now: u64) -> Result<Vec<Member>, Problem> {
        let change = self.connection.transaction()?;
        let by = reader(&change, by)?;
        let owners = owners(&change)?;
        let sees_last_day = by.need(Permission::RemoveMembers).is_ok();
        let names = names(&change)?;
        let mut query = change.prepare(ACCOUNTS)?;
        let accounts = query.query_map([], |row| {
            let (last_seen_at, before): (u64, u64) = (row.get(8)?, row.get(10)?);
            // A day only counts once it is over. Otherwise this would tell that
            // somebody has just connected, also of those who appear offline.
            let is_over = last_seen_at < day(now);
            let shown = if is_over { last_seen_at } else { before };
            Ok((account(row)?, row.get(7)?, shown))
        })?;
        let mut accounts: Vec<(Account, u64, u64)> = accounts.collect::<Result<_, _>>()?;
        accounts.sort_by_cached_key(|(account, ..)| {
            let name = account.name.to_lowercase();
            (Reverse(account.level), name, account.id.clone())
        });
        let shown = accounts
            .into_iter()
            .map(|(account, joined_at, last_seen_at)| Member {
                can: by.can(&account, owners),
                name: names.get(&account.id).cloned().unwrap_or(account.name),
                id: account.id,
                role: account.role,
                rank: account.rank,
                joined_at,
                last_seen_at: sees_last_day.then_some(last_seen_at),
            });
        Ok(shown.collect())
    }

    /// Invites that still work: all of them for an owner, else one's own. Those
    /// for an owner stay out of the list, so that nobody hands out the
    /// ownership by mistake.
    pub fn invites(&mut self, by: &str, now: u64) -> Result<Vec<Invite>, Problem> {
        let change = self.connection.transaction()?;
        let by = reader(&change, by)?;
        by.need(Permission::Invite)?;
        let mut query = change.prepare(
            "SELECT id, code, uses_left, expires_at, created_by FROM invites
             WHERE role = 'member' AND expires_at > ?1 AND (?2 OR created_by = ?3)
             ORDER BY expires_at, id",
        )?;
        let names = names(&change)?;
        let all = by.role == Role::Owner;
        let invites = query.query_map(params![now, all, by.id], |row| {
            Ok(Invite {
                id: row.get(0)?,
                code: row.get(1)?,
                uses_left: row.get(2)?,
                expires_at: row.get(3)?,
                by: row
                    .get::<_, Option<String>>(4)?
                    .and_then(|id| names.get(&id).cloned()),
            })
        })?;
        Ok(invites.collect::<Result<_, _>>()?)
    }

    pub fn invite(&mut self, by: &str, uses: u32, days: u32, now: u64) -> Result<Invite, Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        by.need(Permission::Invite)?;
        let made: u32 = change.query_row(
            "SELECT count(*) FROM invites WHERE created_by = ?1 AND expires_at > ?2",
            params![by.id, now],
            |row| row.get(0),
        )?;
        if made >= INVITES_EACH {
            return Err(Problem::NotAllowed(
                "You already have 100 invites. Delete some of them first.",
            ));
        }
        let expires_at = now + u64::from(days) * DAY;
        let event = Event::InviteMade { uses, days };
        activity::record_by(&change, now, event, &by, None)?;
        let invite = insert_invite(&change, Role::Member, uses, expires_at, Some(&by))?;
        change.commit()?;
        Ok(invite)
    }

    pub fn delete_invite(&mut self, by: &str, id: &str, now: u64) -> Result<(), Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        by.need(Permission::Invite)?;
        let theirs: bool = change.query_row(
            "SELECT EXISTS (SELECT 1 FROM invites
             WHERE id = ?1 AND role = 'member' AND (?2 OR created_by = ?3))",
            params![id, by.role == Role::Owner, by.id],
            |row| row.get(0),
        )?;
        if !theirs {
            return Err(Problem::NotFound);
        }
        activity::record_by(&change, now, Event::InviteDeleted, &by, None)?;
        change.execute("DELETE FROM invites WHERE id = ?1", [id])?;
        Ok(change.commit()?)
    }

    /// Forget sessions, invites, closed hauls, past operations, what was done and
    /// which reports were sent, once they have run out.
    pub fn tidy(&mut self, now: u64) -> Result<(), Problem> {
        self.connection.execute(
            "DELETE FROM sessions WHERE last_used_at < ?1 OR web_until <= ?2",
            [oldest_session(now), now],
        )?;
        self.connection
            .execute("DELETE FROM invites WHERE expires_at <= ?1", [now])?;
        private::tidy(&self.connection, now)?;
        activity::tidy(&self.connection, now)?;
        hauls::tidy(self, now)?;
        operations::tidy(self, now)?;
        feedback::tidy(&self.connection, now)?;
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

/// Bring a database up to date. All steps or none, so that a failure leaves the
/// old version usable.
fn update(connection: &mut Connection, migrations: &[&str]) -> rusqlite::Result<()> {
    let change = begin(connection)?;
    for migration in &migrations[version(&change)?..] {
        change.execute_batch(migration)?;
    }
    change.pragma_update(None, "user_version", migrations.len())?;
    change.commit()
}

fn version(connection: &Connection) -> rusqlite::Result<usize> {
    connection.query_row("PRAGMA user_version", [], |row| row.get(0))
}

/// Remember on which day an account was last there, and on which one before.
fn seen(connection: &Connection, id: &str, today: u64) -> rusqlite::Result<()> {
    connection.execute(
        "UPDATE accounts SET last_seen_at = ?2,
             seen_before = iif(last_seen_at < ?2, last_seen_at, seen_before)
         WHERE id = ?1",
        params![id, today],
    )?;
    Ok(())
}

fn day(now: u64) -> u64 {
    now - now % DAY
}

/// A name without the parts in brackets at its end.
fn without_tags(mut name: &str) -> &str {
    while let Some((start, _)) = name
        .strip_suffix([')', '）'])
        .and_then(|name| name.rsplit_once(['(', '（']))
    {
        name = start.trim_end();
    }
    name
}

/// Officers can take back what officers did, but not what an owner decided.
fn may_let_back_in(by: &Account, by_owner: bool) -> Result<(), Problem> {
    if by_owner && by.role != Role::Owner {
        return Err(Problem::NotAllowed(
            "An owner removed this player, so only an owner can let them back in.",
        ));
    }
    Ok(())
}

/// The names of members and removed players by ID, as others see them. Players
/// choose their own, so those that look the same get a part of the ID as well.
/// Otherwise somebody could do things in another's name. A name that already
/// ends like that always gets the real one too.
fn names(connection: &Connection) -> rusqlite::Result<HashMap<String, String>> {
    let mut query = connection
        .prepare("SELECT id, name FROM accounts UNION ALL SELECT id, name FROM blocked")?;
    let rows = query.query_map([], |row| row.try_into())?;
    let rows: Vec<(String, String)> = rows.collect::<Result<_, _>>()?;
    let mut alike: HashMap<String, u32> = HashMap::new();
    for (_, name) in &rows {
        *alike
            .entry(without_tags(&text::look(name)).into())
            .or_default() += 1;
    }
    let shown = rows.into_iter().map(|(id, name)| {
        let look = text::look(&name);
        let plain = without_tags(&look);
        let name = if plain != look || alike[plain] > 1 {
            let part: String = id.chars().take(5).collect();
            format!("{name} ({part})")
        } else {
            name
        };
        (id, name)
    });
    Ok(shown.collect())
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

fn owners(connection: &Connection) -> rusqlite::Result<u32> {
    let query = "SELECT count(*) FROM accounts WHERE role = 'owner'";
    connection.query_row(query, [], |row| row.get(0))
}

/// Keep the player with this account out, if there is one.
fn block(change: &Transaction, id: &str, by_owner: bool, now: u64) -> rusqlite::Result<()> {
    change.execute(
        "INSERT OR REPLACE INTO blocked (discord_id, id, name, blocked_at, by_owner)
         SELECT discord_id, id, name, ?2, ?3 FROM accounts WHERE id = ?1",
        params![id, day(now), by_owner],
    )?;
    Ok(())
}

/// Delete an account and all that belongs to it. Hauls and operations outlast
/// it, without its name, and so do feedback reports until they have arrived.
/// Returns how many there were.
fn delete_account(connection: &Connection, id: &str, now: u64) -> rusqlite::Result<usize> {
    hauls::forget_account(connection, id, now)?;
    operations::forget_account(connection, id)?;
    feedback::forget_account(connection, id)?;
    connection.execute("DELETE FROM accounts WHERE id = ?1", [id])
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
    creator: Option<&Account>,
) -> Result<Invite, Problem> {
    let invite = Invite {
        id: secrets::public_id(),
        code: new_code::<INVITE_LENGTH>(),
        uses_left: uses,
        expires_at,
        by: creator.map(|creator| creator.name.clone()),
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
            creator.map(|creator| &creator.id)
        ],
    )?;
    Ok(invite)
}

/// The ID and role of an invite that works, and who made it.
type Usable = (String, Role, Option<String>);

fn find_invite(
    change: &Transaction,
    invite: Option<&str>,
    now: u64,
) -> rusqlite::Result<Option<Usable>> {
    let Some(code) = invite.and_then(read_invite_code) else {
        return Ok(None);
    };
    let query = "SELECT id, role, created_by FROM invites WHERE code = ?1 AND expires_at > ?2";
    change
        .query_row(query, params![code, now], |row| {
            Ok((row.get(0)?, role(row, 1)?, row.get(2)?))
        })
        .optional()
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
    read_code(text.trim().rsplit('/').next()?, INVITE_LENGTH)
}

pub fn read_code(text: &str, length: usize) -> Option<String> {
    let code: String = text
        .chars()
        .filter(|character| *character != '-')
        .take(length + 1)
        .map(|character| match character.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect();
    let valid = code.len() == length && code.bytes().all(|byte| INVITE_DIGITS.contains(&byte));
    valid.then_some(code)
}

pub fn new_code<const LENGTH: usize>() -> String {
    secrets::random::<LENGTH>()
        .map(|byte| char::from(INVITE_DIGITS[usize::from(byte % 32)]))
        .iter()
        .collect()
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

/// Take out of a copy what would let somebody in who gets hold of it. Restoring
/// it leaves these out anyway. Hashes of passwords stay, or nobody with a
/// private account could sign in after a restore.
fn forget_secrets(copy: &Path) -> Result<(), Failure> {
    let connection = Connection::open(copy)?;
    connection.pragma_update(None, "secure_delete", true)?;
    connection.pragma_update(None, "journal_mode", "memory")?;
    connection.execute_batch("DELETE FROM sessions; DELETE FROM invites;")?;
    private::forget_secrets(&connection)?;
    connection.close().map_err(|(_, error)| error.into())
}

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
        .and_then(|_| forget_secrets(&unfinished))
        .and_then(|()| Ok(File::open(&unfinished)?.sync_all()?))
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
/// server that is off at night has backups too. One from before an update or a
/// restore doesn't count: it has nothing of what came after.
pub fn back_up_daily(folder: &Path, now: u64) -> Result<(), Failure> {
    let today: String = Connection::open_in_memory()?.query_row(
        "SELECT strftime('community-%Y-%m-%d-', ?1 / 1000, 'unixepoch')",
        [now],
        |row| row.get(0),
    )?;
    let made = backup_names(folder)?;
    let is_daily = |name: &String| {
        let time = name.strip_prefix(&today);
        let time = time.and_then(|time| time.strip_suffix(".db"));
        time.is_some_and(|time| time.bytes().all(|byte| byte.is_ascii_digit()))
    };
    if !made.iter().any(is_daily) {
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
    let choices = read_choices(&current);
    let revision = read_haul_revision(&current);
    let operations = read_operation_revision(&current);
    prepare_restored(
        &folder.join(BACKUPS).join(name),
        &restored,
        blocks.as_deref().unwrap_or_default(),
        choices.as_deref().unwrap_or_default(),
        [revision.ok(), operations.ok()],
        now,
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
    if choices.is_err() {
        replaced.push_str(
            " Who appears offline could not be read from it either, so members who chose that \
             after this backup was made are shown as online again.",
        );
    }
    Ok(replaced)
}

/// A row of the table `blocked`.
type Block = (String, String, String, u64);

/// Who is kept out in the database about to be replaced. The backup may never
/// have heard of them.
fn read_blocks(database: &Path) -> rusqlite::Result<Vec<Block>> {
    let connection = open_replaced(database)?;
    let mut query = connection.prepare("SELECT discord_id, id, name, blocked_at FROM blocked")?;
    let blocks = query.query_map([], |row| row.try_into())?;
    blocks.collect()
}

/// Open the database about to be replaced. This doesn't create it, and writes
/// only so far as SQLite's log needs it.
fn open_replaced(database: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
}

/// Which accounts others may see online. Nothing if it is from before there was
/// that choice.
fn read_choices(database: &Path) -> rusqlite::Result<Vec<(String, bool)>> {
    let connection = open_replaced(database)?;
    if version(&connection)? < CHOICES_SINCE {
        return Ok(Vec::new());
    }
    let mut query = connection.prepare("SELECT id, visible FROM accounts")?;
    let choices = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    choices.collect()
}

/// How many changes of hauls apps may have heard of: none if it is from before
/// there were any.
fn read_haul_revision(database: &Path) -> rusqlite::Result<u64> {
    let connection = open_replaced(database)?;
    if version(&connection)? < HAULS_SINCE {
        return Ok(0);
    }
    hauls::revision(&connection)
}

/// The same for operations.
fn read_operation_revision(database: &Path) -> rusqlite::Result<u64> {
    let connection = open_replaced(database)?;
    if version(&connection)? < OPERATIONS_SINCE {
        return Ok(0);
    }
    operations::revision(&connection)
}

/// Copy a backup, check it and add `blocks` and `choices`. Sessions and invites
/// are left out: some of them may have been ended since because they fell into
/// the wrong hands. Changes of hauls and of operations are counted on from
/// `revisions`, as far as those are known.
fn prepare_restored(
    backup: &Path,
    restored: &Path,
    blocks: &[Block],
    choices: &[(String, bool)],
    revisions: [Option<u64>; 2],
    now: u64,
) -> Result<(), Failure> {
    remove_if_there(restored)?;
    private_file(restored)?;
    fs::write(restored, fs::read(backup)?)?;
    let mut connection = Connection::open(restored)?;
    let health: String = connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if health != "ok" {
        return Err("this backup is damaged".into());
    }
    if !(1..=MIGRATIONS.len()).contains(&version(&connection)?) {
        return Err("this backup was made by a newer version of this server".into());
    }
    connection.pragma_update(None, "secure_delete", true)?;
    connection.pragma_update(None, "journal_mode", "memory")?;
    // The password of whoever is deleted here has to go too.
    connection.pragma_update(None, "foreign_keys", true)?;
    connection.execute_batch("DELETE FROM sessions; DELETE FROM invites;")?;
    private::forget_secrets(&connection)?;
    // An older backup first needs the places for what follows.
    update(&mut connection, MIGRATIONS)?;
    for block in blocks {
        connection.execute(
            "INSERT OR REPLACE INTO blocked (discord_id, id, name, blocked_at)
             VALUES (?1, ?2, ?3, ?4)",
            block.clone(),
        )?;
        // Under an ID the list of removed accounts may say something else about.
        let query = "SELECT id FROM accounts WHERE discord_id = ?1";
        let account = connection.query_row(query, [&block.0], |row| row.get(0));
        if let Some(account) = account.optional()? {
            let account: String = account;
            delete_account(&connection, &account, now)?;
        }
    }
    // An app that saw the replaced hauls or operations must notice that these
    // are others.
    let [hauls, operations] = revisions;
    let reached = match hauls {
        Some(revision) => revision,
        None => hauls::revision(&connection)? + FAR_AHEAD,
    };
    hauls::go_on_from(&connection, reached)?;
    let reached = match operations {
        Some(revision) => revision,
        None => operations::revision(&connection)? + FAR_AHEAD,
    };
    operations::go_on_from(&connection, reached)?;
    // Nobody who chose to appear offline since the backup may be shown again
    // without knowing.
    for (id, visible) in choices {
        connection.execute(
            "UPDATE accounts SET visible = ?2 WHERE id = ?1",
            params![id, visible],
        )?;
    }
    connection.close().map_err(|(_, error)| error)?;
    File::open(restored)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
