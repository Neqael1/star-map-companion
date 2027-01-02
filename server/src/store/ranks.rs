//! Ranks, and who may do what to whom.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};

use super::{
    Account, Database, Role,
    activity::{self, Event},
    begin, owners,
    private::{self, PREFIX},
    role, role_name,
};
use crate::{problem::Problem, secrets, text};

/// The lowest rank, which every community has.
pub const DEFAULT_RANK: &str = "member";
const RANKS: usize = 20;
const NAME_LIMIT: usize = 24;
/// Above every rank, and so also out of reach for other owners.
const OWNER_LEVEL: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Invite,
    RemoveMembers,
    AssignRanks,
    ViewLog,
    ManageHauls,
    ManageOperations,
}

pub type Permissions = BTreeSet<Permission>;

impl Permission {
    const ALL: [Self; 6] = [
        Self::Invite,
        Self::RemoveMembers,
        Self::AssignRanks,
        Self::ViewLog,
        Self::ManageHauls,
        Self::ManageOperations,
    ];

    /// Those that every app and page with ranks knows, also from before they
    /// said which ones they know.
    pub const FIRST: [Self; 4] = [
        Self::Invite,
        Self::RemoveMembers,
        Self::AssignRanks,
        Self::ViewLog,
    ];

    /// The one with this name, unless it is from a newer version.
    pub fn named(name: &str) -> Option<Self> {
        serde_json::from_value(name.into()).ok()
    }

    fn missing(self) -> Problem {
        Problem::NotAllowed(match self {
            Self::Invite => "Your rank doesn't let you invite people.",
            Self::RemoveMembers => "Your rank doesn't let you remove members or let them back in.",
            Self::AssignRanks => "Your rank doesn't let you give ranks to members.",
            Self::ViewLog => "Your rank doesn't let you see the activity log.",
            Self::ManageHauls => "Your rank doesn't let you close or change the hauls of others.",
            Self::ManageOperations => {
                "Your rank doesn't let you plan operations or change those of others."
            }
        })
    }
}

/// Something done to another account, or as an owner to one's own.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    Remove,
    Rank,
    MakeOwner,
    StepDown,
    ResetPassword,
}

impl Act {
    const ALL: [Self; 5] = [
        Self::Remove,
        Self::Rank,
        Self::MakeOwner,
        Self::StepDown,
        Self::ResetPassword,
    ];
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RankName {
    pub id: String,
    pub name: String,
}

pub struct Rank {
    id: String,
    name: String,
    permissions: Permissions,
    position: u32,
}

/// A rank as one reader sees it.
#[derive(Debug, Serialize)]
pub struct ShownRank {
    pub id: String,
    pub name: String,
    permissions: Permissions,
    members: u32,
    default: bool,
    pub assignable: bool,
}

/// What `account` reads, from accounts and their ranks.
pub const ACCOUNTS: &str = "SELECT accounts.id, accounts.name, role, ranks.id, ranks.name,
     permissions, position, joined_at, last_seen_at, discord_id, seen_before
     FROM accounts JOIN ranks ON ranks.id = accounts.rank";

pub fn account(row: &Row) -> rusqlite::Result<Account> {
    let role = role(row, 2)?;
    let owner = role == Role::Owner;
    let rank = RankName {
        id: row.get(3)?,
        name: row.get(4)?,
    };
    let key: String = row.get(9)?;
    Ok(Account {
        private: key.starts_with(PREFIX),
        id: row.get(0)?,
        name: row.get(1)?,
        role,
        rank: (!owner).then_some(rank),
        permissions: if owner {
            Permission::ALL.into()
        } else {
            permissions(row, 5)?
        },
        level: if owner { OWNER_LEVEL } else { row.get(6)? },
    })
}

fn permissions(row: &Row, column: usize) -> rusqlite::Result<Permissions> {
    let kept: String = row.get(column)?;
    serde_json::from_str(&kept).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn kept(permissions: &Permissions) -> String {
    serde_json::to_string(permissions).expect("permissions are always JSON")
}

pub fn find(connection: &Connection, id: &str) -> rusqlite::Result<Option<Account>> {
    let query = format!("{ACCOUNTS} WHERE accounts.id = ?1");
    connection.query_row(&query, [id], account).optional()
}

/// The account a request comes from, as it is in this transaction.
pub fn reader(change: &Transaction, id: &str) -> Result<Account, Problem> {
    find(change, id)?.ok_or(Problem::SignedOut)
}

impl Account {
    pub fn need(&self, permission: Permission) -> Result<(), Problem> {
        if self.permissions.contains(&permission) {
            Ok(())
        } else {
            Err(permission.missing())
        }
    }

    pub fn need_owner(&self) -> Result<(), Problem> {
        if self.role == Role::Owner {
            Ok(())
        } else {
            Err(Problem::NotAllowed(
                "Only an owner of this community can do that.",
            ))
        }
    }

    /// What `act` takes, whoever it is done to.
    fn need_for(&self, act: Act) -> Result<(), Problem> {
        match act {
            Act::Remove => self.need(Permission::RemoveMembers),
            Act::Rank => self.need(Permission::AssignRanks),
            Act::MakeOwner | Act::StepDown | Act::ResetPassword => self.need_owner(),
        }
    }

    /// Whether this account may do `act` to `other`. Requests are decided by
    /// this, and so is what the app offers. `owners` is how many there are.
    fn may(&self, act: Act, other: &Account, owners: u32) -> Result<(), Problem> {
        self.need_for(act)?;
        let own = self.id == other.id;
        let problem = match act {
            Act::Remove if own => "You can't remove yourself. You can delete your account instead.",
            Act::Remove if other.role == Role::Owner => "An owner can't be removed.",
            Act::Remove if other.level >= self.level => {
                "You can only remove members whose rank is below yours."
            }
            Act::Rank if other.role == Role::Owner => "An owner is above all ranks.",
            Act::Rank if own => "You can't change your own rank.",
            Act::Rank if other.level >= self.level => {
                "You can only give a rank to members whose rank is below yours."
            }
            Act::MakeOwner if other.role == Role::Owner => "They are an owner already.",
            Act::StepDown if !own => "Owners can only step down themselves.",
            Act::StepDown if owners < 2 => {
                "You are the only owner. Make somebody else an owner first."
            }
            Act::ResetPassword if other.role == Role::Owner => {
                "Only whoever runs the server can reset the password of an owner."
            }
            Act::ResetPassword if !other.private => {
                "They sign in with Discord, so they have no password here."
            }
            _ => return Ok(()),
        };
        Err(Problem::NotAllowed(problem))
    }

    /// All this account may do to `other`.
    pub fn can(&self, other: &Account, owners: u32) -> Vec<Act> {
        let allowed = |act: &Act| self.may(*act, other, owners).is_ok();
        Act::ALL.into_iter().filter(allowed).collect()
    }

    /// Whether this account may give `rank` to those it may give ranks to. One
    /// that allows more would let two members get around what theirs lacks.
    fn may_give(&self, rank: &Rank) -> bool {
        self.need_for(Act::Rank).is_ok()
            && rank.position < self.level
            && rank.permissions.is_subset(&self.permissions)
    }
}

/// Read both accounts and check that one may do `act` to the other.
pub fn check(
    change: &Transaction,
    by: &str,
    act: Act,
    id: &str,
) -> Result<(Account, Account), Problem> {
    let by = reader(change, by)?;
    // Before telling whether there is such an account.
    by.need_for(act)?;
    let other = find(change, id)?.ok_or(Problem::NotFound)?;
    by.may(act, &other, owners(change)?)?;
    Ok((by, other))
}

/// Delete the invites of those who may not invite any more, or their links
/// would go on letting people in. To be done after every change to what
/// somebody may do.
fn end_invites(change: &Transaction) -> rusqlite::Result<()> {
    change.execute(
        "DELETE FROM invites WHERE created_by IN (
             SELECT accounts.id FROM accounts JOIN ranks ON ranks.id = accounts.rank
             WHERE role = 'member'
             AND 'invite' NOT IN (SELECT value FROM json_each(permissions)))",
        [],
    )?;
    Ok(())
}

/// Highest first.
fn ranks(connection: &Connection) -> rusqlite::Result<Vec<Rank>> {
    let mut query = connection
        .prepare("SELECT id, name, permissions, position FROM ranks ORDER BY position DESC")?;
    let ranks = query.query_map([], |row| {
        Ok(Rank {
            id: row.get(0)?,
            name: row.get(1)?,
            permissions: permissions(row, 2)?,
            position: row.get(3)?,
        })
    })?;
    ranks.collect()
}

fn find_rank(change: &Transaction, id: &str) -> Result<Rank, Problem> {
    let found = ranks(change)?.into_iter().find(|rank| rank.id == id);
    found.ok_or(Problem::NotFound)
}

fn show(connection: &Connection, rank: Rank, to: &Account) -> rusqlite::Result<ShownRank> {
    let members = connection.query_row(
        "SELECT count(*) FROM accounts WHERE rank = ?1 AND role = 'member'",
        [&rank.id],
        |row| row.get(0),
    )?;
    Ok(ShownRank {
        members,
        default: rank.id == DEFAULT_RANK,
        assignable: to.may_give(&rank),
        id: rank.id,
        name: rank.name,
        permissions: rank.permissions,
    })
}

/// The name as it will be shown, if no rank but `own` looks the same.
fn check_name(name: &str, ranks: &[Rank], own: Option<&str>) -> Result<String, Problem> {
    let name = text::clean(name, NAME_LIMIT + 1);
    let look = text::look(&name);
    if look.is_empty() || name.chars().count() > NAME_LIMIT {
        return Err(Problem::BadRequest(
            "The name of a rank has 1 to 24 characters.",
        ));
    }
    if matches!(look.replace(' ', "").as_str(), "owner" | "owners") {
        return Err(Problem::BadRequest(
            "A rank can't be called that, because owners are above all ranks.",
        ));
    }
    let taken = |rank: &Rank| Some(&*rank.id) != own && text::look(&rank.name) == look;
    if ranks.iter().any(taken) {
        return Err(Problem::BadRequest(
            "There is already a rank with this name.",
        ));
    }
    Ok(name)
}

impl Database {
    pub fn ranks(&mut self, by: &str) -> Result<Vec<ShownRank>, Problem> {
        let change = self.connection.transaction()?;
        let by = reader(&change, by)?;
        let ranks = ranks(&change)?.into_iter();
        let shown = ranks.map(|rank| show(&change, rank, &by));
        Ok(shown.collect::<Result<_, _>>()?)
    }

    /// Make a rank, just above the default one.
    pub fn make_rank(
        &mut self,
        by: &str,
        name: &str,
        permissions: Permissions,
        now: u64,
    ) -> Result<ShownRank, Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        by.need_owner()?;
        let ranks = ranks(&change)?;
        if ranks.len() >= RANKS {
            return Err(Problem::BadRequest("There can be at most 20 ranks."));
        }
        let rank = Rank {
            id: secrets::public_id(),
            name: check_name(name, &ranks, None)?,
            permissions,
            position: 1,
        };
        change.execute(
            "UPDATE ranks SET position = position + 1 WHERE position > 0",
            [],
        )?;
        change.execute(
            "INSERT INTO ranks (id, name, permissions, position) VALUES (?1, ?2, ?3, ?4)",
            params![rank.id, rank.name, kept(&rank.permissions), rank.position],
        )?;
        let event = Event::RankMade { name: &rank.name };
        activity::record_by(&change, now, event, &by, None)?;
        let shown = show(&change, rank, &by)?;
        change.commit()?;
        Ok(shown)
    }

    /// Permissions that aren't in `knows` stay as they are: whoever asks has
    /// never heard of them, so they can't have meant to change them.
    pub fn change_rank(
        &mut self,
        by: &str,
        id: &str,
        name: &str,
        permissions: &Permissions,
        knows: &Permissions,
        now: u64,
    ) -> Result<ShownRank, Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        by.need_owner()?;
        let old = find_rank(&change, id)?;
        let rank = Rank {
            id: old.id,
            name: check_name(name, &ranks(&change)?, Some(id))?,
            permissions: &(permissions & knows) | &(&old.permissions - knows),
            position: old.position,
        };
        if rank.name != old.name || rank.permissions != old.permissions {
            change.execute(
                "UPDATE ranks SET name = ?2, permissions = ?3 WHERE id = ?1",
                params![rank.id, rank.name, kept(&rank.permissions)],
            )?;
            end_invites(&change)?;
            let event = Event::RankChanged {
                name: &rank.name,
                was: (rank.name != old.name).then_some(&*old.name),
            };
            activity::record_by(&change, now, event, &by, None)?;
        }
        let shown = show(&change, rank, &by)?;
        change.commit()?;
        Ok(shown)
    }

    /// Delete a rank. Its members get the default one.
    pub fn delete_rank(&mut self, by: &str, id: &str, now: u64) -> Result<(), Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        by.need_owner()?;
        let rank = find_rank(&change, id)?;
        if rank.id == DEFAULT_RANK {
            return Err(Problem::NotAllowed(
                "This rank can't be deleted, because new members get it.",
            ));
        }
        // Also of owners, for when they step down.
        change.execute(
            "UPDATE accounts SET rank = ?2 WHERE rank = ?1",
            [&rank.id, DEFAULT_RANK],
        )?;
        change.execute("DELETE FROM ranks WHERE id = ?1", [&rank.id])?;
        end_invites(&change)?;
        let event = Event::RankDeleted { name: &rank.name };
        activity::record_by(&change, now, event, &by, None)?;
        Ok(change.commit()?)
    }

    /// Put the ranks in the order of `ids`: all but the default, highest first.
    pub fn order_ranks(&mut self, by: &str, ids: &[String], now: u64) -> Result<(), Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        by.need_owner()?;
        let ranks = ranks(&change)?;
        let ranks = ranks.iter().map(|rank| &rank.id);
        let ranks: Vec<_> = ranks.filter(|id| *id != DEFAULT_RANK).collect();
        // As many, all of them known and none twice: then none is missing.
        let known: BTreeSet<_> = ids.iter().filter(|id| ranks.contains(id)).collect();
        if ids.len() != ranks.len() || known.len() != ranks.len() {
            return Err(Problem::BadRequest(
                "The ranks have changed meanwhile. Look at them again.",
            ));
        }
        if ids.iter().eq(ranks) {
            return Ok(());
        }
        for (position, id) in (1u32..).zip(ids.iter().rev()) {
            change.execute(
                "UPDATE ranks SET position = ?2 WHERE id = ?1",
                params![id, position],
            )?;
        }
        activity::record_by(&change, now, Event::RanksOrdered, &by, None)?;
        Ok(change.commit()?)
    }

    pub fn give_rank(&mut self, by: &str, id: &str, rank: &str, now: u64) -> Result<(), Problem> {
        let change = begin(&mut self.connection)?;
        let (by, member) = check(&change, by, Act::Rank, id)?;
        let rank = find_rank(&change, rank)?;
        if !by.may_give(&rank) {
            return Err(Problem::NotAllowed(
                "You can only give ranks that are below yours and allow no more than yours.",
            ));
        }
        let Some(old) = member.rank.filter(|old| old.id != rank.id) else {
            return Ok(());
        };
        let event = Event::RankGiven {
            from: &old.name,
            to: &rank.name,
        };
        activity::record_by(&change, now, event, &by, Some(&member.id))?;
        change.execute(
            "UPDATE accounts SET rank = ?2 WHERE id = ?1",
            [&member.id, &rank.id],
        )?;
        end_invites(&change)?;
        Ok(change.commit()?)
    }

    /// Make somebody an owner, or step down as one.
    pub fn set_role(&mut self, by: &str, id: &str, role: Role, now: u64) -> Result<(), Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        by.need_owner()?;
        let other = find(&change, id)?.ok_or(Problem::NotFound)?;
        if role == Role::Owner && other.role == Role::Owner {
            return Ok(());
        }
        let (act, event) = match role {
            Role::Owner => (Act::MakeOwner, Event::OwnerMade),
            Role::Member => (Act::StepDown, Event::OwnerSteppedDown),
        };
        by.may(act, &other, owners(&change)?)?;
        change.execute(
            "UPDATE accounts SET role = ?2 WHERE id = ?1",
            [&*other.id, role_name(role)],
        )?;
        end_invites(&change)?;
        private::end_resets(&change, &other.id)?;
        activity::record_by(&change, now, event, &by, Some(&other.id))?;
        Ok(change.commit()?)
    }

    /// The IDs and names of the owners.
    pub fn owners(&self) -> Result<Vec<(String, String)>, Problem> {
        let mut query = self
            .connection
            .prepare("SELECT id, name FROM accounts WHERE role = 'owner' ORDER BY joined_at, id")?;
        let owners = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(owners.collect::<Result<_, _>>()?)
    }

    /// Make an owner a plain member, so that the others can remove them. This
    /// is only for whoever runs the server, never for a request: owners can't
    /// do that to each other.
    pub fn end_owner(&mut self, id: &str, now: u64) -> Result<(), Problem> {
        let change = begin(&mut self.connection)?;
        let owner = find(&change, id)?.filter(|account| account.role == Role::Owner);
        let owner = owner.ok_or(Problem::NotFound)?;
        if owners(&change)? < 2 {
            return Err(Problem::NotAllowed("This is the only owner."));
        }
        // Not the rank from before: it may be somebody who got into the account.
        change.execute(
            "UPDATE accounts SET role = 'member', rank = ?2 WHERE id = ?1",
            [&owner.id, DEFAULT_RANK],
        )?;
        end_invites(&change)?;
        private::end_resets(&change, &owner.id)?;
        activity::record(&change, now, Event::OwnerSteppedDown, None, Some(&owner.id))?;
        Ok(change.commit()?)
    }
}
