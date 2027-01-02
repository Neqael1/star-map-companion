//! The activity log: who did what in the community, for those who look after it.
//!
//! It holds account IDs, never names. Those are looked up when it is read, so
//! that a player who is gone from the other tables is gone from here too.

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use serde_json::{Value, json};

use super::{Account, DAY, Database, Permission, Role, hauls::Outcome, names, reader};
use crate::problem::Problem;

const KEPT_DAYS: u64 = 90;
const KEPT: u32 = 20_000;
/// Of these, joining and leaving. Nobody's limit counts them, so somebody could
/// repeat them until everything else is gone.
const KEPT_VISITS: u32 = 5_000;
/// And hauls that were posted. Everybody may do that, whatever their rank.
const KEPT_POSTS: u32 = 5_000;
/// Entries a member may cause within a day. Without a limit, they could push out
/// what they don't want anyone to read. Owners have none.
const EACH_DAY: u32 = 300;
/// And how many members they may remove. That can't be undone with a backup.
const REMOVALS_EACH_DAY: u32 = 20;
/// The longest anyone is told to wait before trying again, in seconds.
const LONGEST_WAIT: u64 = 60 * 60;
const PAGE: usize = 50;

/// Rank names and titles are written down as they were at the time.
#[derive(Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "detail")]
pub enum Event<'a> {
    Joined,
    /// With the rank, unless it was the lowest: whoever could change things
    /// and is gone should be missed.
    Left {
        #[serde(skip_serializing_if = "Option::is_none")]
        rank: Option<&'a str>,
    },
    Removed,
    LetBackIn,
    InviteMade {
        uses: u32,
        days: u32,
    },
    InviteDeleted,
    RankGiven {
        from: &'a str,
        to: &'a str,
    },
    RankMade {
        name: &'a str,
    },
    RankChanged {
        name: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        was: Option<&'a str>,
    },
    RankDeleted {
        name: &'a str,
    },
    RanksOrdered,
    OwnerMade,
    OwnerSteppedDown,
    PasswordResetMade,
    HaulPosted {
        title: &'a str,
    },
    /// Somebody else's haul.
    HaulClosed {
        title: &'a str,
        outcome: Outcome,
    },
    /// Somebody else's part of a haul.
    PartFreed {
        title: &'a str,
    },
    OperationCreated {
        title: &'a str,
    },
    /// What an operation is, not who signed up.
    OperationChanged {
        title: &'a str,
    },
    OperationCancelled {
        title: &'a str,
    },
    /// Taken from the list, once it was cancelled or over.
    OperationDeleted {
        title: &'a str,
    },
    /// Somebody else's.
    SignupRemoved {
        title: &'a str,
    },
}

#[derive(Serialize)]
pub struct Entry {
    pub id: i64,
    at: u64,
    pub kind: String,
    pub actor: Option<String>,
    pub subject: Option<String>,
    pub detail: Value,
}

#[derive(Serialize)]
pub struct Page {
    pub entries: Vec<Entry>,
    pub more: bool,
}

/// Write down what `by` asked for, unless they did too much already. Whatever
/// members may do calls this before it changes anything.
pub fn record_by(
    change: &Transaction,
    now: u64,
    event: Event,
    by: &Account,
    subject: Option<&str>,
) -> Result<(), Problem> {
    if by.role != Role::Owner {
        // The entry that has to be a day old before there is room for another.
        let oldest_of = |most: u32, kinds: &str| {
            let query = format!(
                "SELECT at FROM activity WHERE actor = ?1 AND at > ?2 AND {kinds}
                 ORDER BY at DESC LIMIT 1 OFFSET ?3"
            );
            let since = now.saturating_sub(DAY);
            change
                .query_row(&query, params![by.id, since, most - 1], |row| row.get(0))
                .optional()
        };
        let mut in_the_way: Option<u64> = oldest_of(EACH_DAY, "kind <> 'joined'")?;
        if matches!(event, Event::Removed) {
            in_the_way = in_the_way.max(oldest_of(REMOVALS_EACH_DAY, "kind = 'removed'")?);
        }
        if let Some(at) = in_the_way {
            let wait = (at + DAY - now).div_ceil(1000);
            return Err(Problem::RateLimited(wait.min(LONGEST_WAIT)));
        }
    }
    record(change, now, event, Some(&by.id), subject)
}

/// Write down what nobody with an account asked for, or what somebody only had
/// a part in, such as the maker of an invite when it is used.
pub fn record(
    change: &Transaction,
    now: u64,
    event: Event,
    actor: Option<&str>,
    subject: Option<&str>,
) -> Result<(), Problem> {
    let event = serde_json::to_value(event).expect("an event is always JSON");
    let detail = event.get("detail").cloned().unwrap_or_else(|| json!({}));
    change.execute(
        "INSERT INTO activity (at, kind, actor, subject, detail) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            now,
            event["kind"].as_str(),
            actor,
            subject,
            detail.to_string()
        ],
    )?;
    Ok(())
}

/// Wipe the IDs of those who are neither members nor kept out any more. To be
/// done whenever somebody was deleted for good or let back in.
pub fn forget_strangers(change: &Transaction) -> rusqlite::Result<()> {
    for column in ["actor", "subject"] {
        let wipe = format!(
            "UPDATE activity SET {column} = NULL
             WHERE {column} NOT IN (SELECT id FROM accounts UNION ALL SELECT id FROM blocked)"
        );
        change.execute(&wipe, [])?;
    }
    Ok(())
}

pub fn tidy(connection: &Connection, now: u64) -> rusqlite::Result<()> {
    connection.execute(
        "DELETE FROM activity WHERE at <= ?1
         OR id <= (SELECT id FROM activity ORDER BY id DESC LIMIT 1 OFFSET ?2)",
        params![now.saturating_sub(KEPT_DAYS * DAY), KEPT],
    )?;
    for (kinds, most) in [
        ("kind IN ('joined', 'left')", KEPT_VISITS),
        ("kind = 'haul_posted'", KEPT_POSTS),
    ] {
        let delete = format!(
            "DELETE FROM activity WHERE {kinds}
             AND id <= (SELECT id FROM activity WHERE {kinds}
                        ORDER BY id DESC LIMIT 1 OFFSET ?1)"
        );
        connection.execute(&delete, [most])?;
    }
    Ok(())
}

impl Database {
    /// The newest entries, or those before the entry `before`.
    pub fn activity(&mut self, by: &str, before: Option<i64>) -> Result<Page, Problem> {
        let change = self.connection.transaction()?;
        reader(&change, by)?.need(Permission::ViewLog)?;
        let mut query = change.prepare(
            "SELECT id, at, kind, actor, subject, detail
             FROM activity WHERE id < ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let names = names(&change)?;
        let named = |id: Option<String>| names.get(&id?).cloned();
        let entries = query.query_map(
            params![before.unwrap_or(i64::MAX), PAGE as u32 + 1],
            |row| {
                Ok(Entry {
                    id: row.get(0)?,
                    at: row.get(1)?,
                    kind: row.get(2)?,
                    actor: named(row.get(3)?),
                    subject: named(row.get(4)?),
                    detail: serde_json::from_str(&row.get::<_, String>(5)?).unwrap_or_default(),
                })
            },
        )?;
        let mut entries: Vec<_> = entries.collect::<Result<_, _>>()?;
        let more = entries.len() > PAGE;
        entries.truncate(PAGE);
        Ok(Page { entries, more })
    }
}
