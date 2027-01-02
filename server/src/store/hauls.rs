//! Hauls: cargo that a member posts for others to fly, divided into parts. One
//! member holds a part at a time, and the first to claim it gets it. The holder
//! may offer seats, and whoever takes one is in the part's crew. What concerns a
//! claim, its crew included, ends with it.
//!
//! Each change is one transaction that starts with who asks and how the haul is
//! at that moment, so nothing here can overtake anything else. Unlike a place or
//! a ship on the live connection this is kept, because a haul outlasts a restart.

mod posted;

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};

pub use self::posted::NewHaul;
use self::posted::{Contract, Marked, Place, Stop};
use super::{
    Account, DAY, Database, Permission,
    activity::{self, Event},
    begin, names, reader,
};
use crate::{
    limits::{Buckets, Rate},
    problem::Problem,
    secrets::{self, Hash},
};

const OPEN: u32 = 200;
const OPEN_EACH: u32 = 10;
const CLOSED_SHOWN: u32 = 50;
const KEPT_DAYS: u64 = 30;
/// Of closed ones, for a month in which many members post all day.
const CLOSED_KEPT: u32 = 1_000;
/// Of those, for each poster. Otherwise a single member could fill the disk and
/// push out what the others have closed.
const CLOSED_KEPT_EACH: u32 = 50;
/// The same for all whose poster is gone, or deleting an account and making
/// another would get around it.
const CLOSED_KEPT_ORPHANED: u32 = 100;

/// Seats that a holder may offer.
const MAX_SEATS: u32 = 7;
/// Of the free parts listed at once, and of their text.
const FREE_SHOWN: usize = 500;
/// Of those, of one poster, so that nobody crowds out the others.
const FREE_SHOWN_EACH: usize = 100;
const FREE_BYTES: usize = 2 * 1024 * 1024;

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

/// How often each account may change something. Only what changes something
/// counts, so asking again after a lost answer is free.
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

    fn post(&mut self, by: &Account, now: u64) -> Result<(), Problem> {
        let at = self.at(now);
        let taken = self.posts.take(secrets::hash(&by.id), at);
        taken.map_err(Problem::RateLimited)
    }

    fn change(&mut self, by: &Account, now: u64) -> Result<(), Problem> {
        let at = self.at(now);
        let taken = self.changes.take(secrets::hash(&by.id), at);
        taken.map_err(Problem::RateLimited)
    }

    fn tidy(&mut self, now: u64) {
        let at = self.at(now);
        self.posts.forget_quiet(at);
        self.changes.forget_quiet(at);
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Delivered,
    Cancelled,
}

impl Outcome {
    fn name(self) -> &'static str {
        match self {
            Self::Delivered => "delivered",
            Self::Cancelled => "cancelled",
        }
    }

    fn read(row: &Row, column: usize) -> rusqlite::Result<Option<Self>> {
        let name: Option<String> = row.get(column)?;
        Ok(name.map(|name| {
            if name == Self::Delivered.name() {
                Self::Delivered
            } else {
                Self::Cancelled
            }
        }))
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Person {
    id: String,
    name: String,
}

/// Somebody who took a seat.
#[derive(Debug, Serialize)]
pub struct Mate {
    id: String,
    name: String,
    role: String,
}

#[derive(Debug, Serialize)]
pub struct Part {
    pub id: String,
    pub holder: Option<Person>,
    /// Only told to the holder and the crew, who prove with it that the part is
    /// still the one they know.
    pub claim: Option<String>,
    pickups: Vec<Marked>,
    deliveries: Vec<Marked>,
    /// How many the holder would like along, without themself.
    seats: u32,
    /// In the order they joined.
    crew: Vec<Mate>,
}

/// A part that nobody has, with what says which haul it is from.
#[derive(Debug, Serialize)]
pub struct FreePart {
    haul: String,
    title: String,
    poster: Option<Person>,
    /// Which part of the haul it is, counting from 1, and how many there are.
    number: u32,
    of: u32,
    part: Part,
}

#[derive(Debug, Serialize)]
pub struct FreeParts {
    epoch: String,
    revision: u64,
    parts: Vec<FreePart>,
}

/// A haul as one reader sees it.
#[derive(Debug, Serialize)]
pub struct Haul {
    /// Another one after each restore of a backup.
    epoch: String,
    pub id: String,
    pub version: u64,
    title: String,
    note: Option<String>,
    contract: Option<Contract>,
    pub poster: Option<Person>,
    posted_at: u64,
    pub closed_at: Option<u64>,
    pub outcome: Option<Outcome>,
    pub parts: Vec<Part>,
}

/// How the parts of a haul are doing. Each is in at most one of the first three.
#[derive(Debug, Serialize)]
struct Counts {
    parts: u32,
    free: u32,
    picked_up: u32,
    delivered: u32,
    mine: u32,
    /// Open seats.
    seats: u32,
    /// Parts in whose crew the reader is.
    crewed: u32,
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub id: String,
    version: u64,
    title: String,
    poster: Option<Person>,
    posted_at: u64,
    closed_at: Option<u64>,
    outcome: Option<Outcome>,
    scu: Option<u32>,
    from: Vec<Place>,
    to: Vec<Place>,
    #[serde(flatten)]
    counts: Counts,
}

#[derive(Debug, Serialize)]
pub struct Board {
    /// The same as in each haul.
    epoch: String,
    pub revision: u64,
    pub open: Vec<Summary>,
    pub closed: Vec<Summary>,
}

#[derive(Deserialize, Serialize)]
struct Stops<T> {
    pickups: Vec<T>,
    deliveries: Vec<T>,
}

/// What decides whether a haul may be changed.
struct Found {
    number: i64,
    version: u64,
    title: String,
    poster: Option<String>,
    is_closed: bool,
}

struct FoundPart {
    id: String,
    holder: Option<String>,
    claim: Option<String>,
    pickups: Vec<bool>,
    deliveries: Vec<bool>,
    seats: u32,
    /// The crew, and whoever was removed from it.
    places: Vec<Seat>,
}

/// An account's row in a crew.
struct Seat {
    account: String,
    role: String,
    removed: bool,
}

fn marks(done: &[bool]) -> String {
    done.iter()
        .map(|done| if *done { '1' } else { '0' })
        .collect()
}

fn read_marks(row: &Row, column: usize) -> rusqlite::Result<Vec<bool>> {
    let kept: String = row.get(column)?;
    Ok(kept.bytes().map(|mark| mark == b'1').collect())
}

fn kept<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("a haul is always JSON")
}

fn read<T: serde::de::DeserializeOwned>(row: &Row, column: usize) -> rusqlite::Result<T> {
    let kept: String = row.get(column)?;
    serde_json::from_str(&kept).map_err(|error| {
        let text = rusqlite::types::Type::Text;
        rusqlite::Error::FromSqlConversionFailure(column, text, Box::new(error))
    })
}

fn person(id: Option<String>, names: &HashMap<String, String>) -> Option<Person> {
    let id = id?;
    let name = names.get(&id)?.clone();
    Some(Person { id, name })
}

fn find(connection: &Connection, id: &str) -> Result<Found, Problem> {
    let query =
        "SELECT number, version, title, poster, closed_at IS NOT NULL FROM hauls WHERE id = ?1";
    let found = connection.query_row(query, [id], |row| {
        Ok(Found {
            number: row.get(0)?,
            version: row.get(1)?,
            title: row.get(2)?,
            poster: row.get(3)?,
            is_closed: row.get(4)?,
        })
    });
    found.optional()?.ok_or(Problem::NotFound)
}

impl Found {
    fn part(&self, connection: &Connection, id: &str) -> Result<FoundPart, Problem> {
        let query = "SELECT id, holder, claim, pickups_done, deliveries_done, seats
                     FROM haul_parts WHERE haul = ?1 AND id = ?2";
        let found = connection.query_row(query, params![self.number, id], |row| {
            Ok(FoundPart {
                id: row.get(0)?,
                holder: row.get(1)?,
                claim: row.get(2)?,
                pickups: read_marks(row, 3)?,
                deliveries: read_marks(row, 4)?,
                seats: row.get(5)?,
                places: Vec::new(),
            })
        });
        let mut found = found.optional()?.ok_or(Problem::NotFound)?;
        let query = "SELECT account, role, removed FROM haul_crew WHERE part = ?1";
        let mut query = connection.prepare(query)?;
        let places = query.query_map([&found.id], |row| {
            Ok(Seat {
                account: row.get(0)?,
                role: row.get(1)?,
                removed: row.get(2)?,
            })
        })?;
        found.places = places.collect::<Result<_, _>>()?;
        Ok(found)
    }

    fn need_open(&self) -> Result<(), Problem> {
        if self.is_closed {
            return Err(Problem::HaulClosed);
        }
        Ok(())
    }

    /// Whoever says which version they looked at must not undo what came after.
    fn need_version(&self, seen: Option<u64>) -> Result<(), Problem> {
        if seen.is_some_and(|seen| seen != self.version) {
            return Err(Problem::HaulChanged);
        }
        Ok(())
    }

    /// Whoever posted it looks after it, and so do those who may do that for all.
    fn need_manager(&self, by: &Account) -> Result<(), Problem> {
        if self.is_posted_by(by) {
            return Ok(());
        }
        by.need(Permission::ManageHauls)
    }

    /// The accounts of whoever posted it and of all who have a part of it or are
    /// in the crew of one.
    fn concerns(&self, connection: &Connection) -> rusqlite::Result<HashSet<String>> {
        let query = "SELECT holder FROM haul_parts WHERE haul = ?1 AND holder IS NOT NULL
                     UNION SELECT account FROM haul_parts JOIN haul_crew ON part = haul_parts.id
                     WHERE haul = ?1 AND NOT removed";
        let mut query = connection.prepare(query)?;
        let holders = query.query_map([self.number], |row| row.get(0))?;
        holders.chain(self.poster.clone().map(Ok)).collect()
    }

    fn is_posted_by(&self, account: &Account) -> bool {
        self.poster.as_ref() == Some(&account.id)
    }

    /// To be done once with each change, whatever it was.
    fn has_changed(&self, change: &Transaction) -> rusqlite::Result<()> {
        change.execute(
            "UPDATE hauls SET version = version + 1 WHERE number = ?1",
            [self.number],
        )?;
        raise_revision(change)
    }

    fn close(&self, change: &Transaction, outcome: Outcome, now: u64) -> rusqlite::Result<()> {
        change.execute(
            "UPDATE hauls SET closed_at = ?2, outcome = ?3 WHERE number = ?1",
            params![self.number, now, outcome.name()],
        )?;
        let poster = self.poster.as_deref();
        delete_surplus_of(change, poster, Some(self.number))?;
        Ok(())
    }

    /// Whether there is nothing left to do at any stop of any part.
    fn is_done(&self, connection: &Connection) -> rusqlite::Result<bool> {
        let query = "SELECT NOT EXISTS (SELECT 1 FROM haul_parts
             WHERE haul = ?1 AND instr(pickups_done || deliveries_done, '0') > 0)";
        connection.query_row(query, [self.number], |row| row.get(0))
    }
}

impl FoundPart {
    fn is_held_by(&self, account: &Account) -> bool {
        self.holder.as_ref() == Some(&account.id)
    }

    fn crew(&self) -> impl Iterator<Item = &Seat> {
        self.places.iter().filter(|seat| !seat.removed)
    }

    fn in_crew(&self, account: &str) -> Option<&Seat> {
        self.crew().find(|seat| seat.account == account)
    }

    fn was_removed(&self, account: &str) -> bool {
        let mut places = self.places.iter();
        places.any(|seat| seat.removed && seat.account == account)
    }

    fn is_delivered(&self) -> bool {
        let mut stops = self.pickups.iter().chain(&self.deliveries);
        stops.all(|done| *done)
    }
}

/// A role is a short word. Which ones there are is for apps to say.
fn is_role(role: &str) -> bool {
    let is_allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
    (1..=32).contains(&role.len()) && role.bytes().all(is_allowed)
}

/// The stops of a part as they are kept, with which of them are done.
fn marked(row: &Row, stops: usize, pickups: usize) -> rusqlite::Result<Stops<Marked>> {
    let kept: Stops<Stop> = read(row, stops)?;
    let join = |stops: Vec<Stop>, done: Vec<bool>| {
        let stops = stops.into_iter().zip(done);
        stops.map(|(stop, done)| Marked { stop, done }).collect()
    };
    Ok(Stops {
        pickups: join(kept.pickups, read_marks(row, pickups)?),
        deliveries: join(kept.deliveries, read_marks(row, pickups + 1)?),
    })
}

fn raise_revision(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute("UPDATE haul_revision SET revision = revision + 1", [])?;
    Ok(())
}

pub fn revision(connection: &Connection) -> rusqlite::Result<u64> {
    connection.query_row("SELECT revision FROM haul_revision", [], |row| row.get(0))
}

fn epoch(connection: &Connection) -> rusqlite::Result<String> {
    connection.query_row("SELECT epoch FROM haul_revision", [], |row| row.get(0))
}

/// Make this database, which is a restored backup, one that apps can tell from
/// all before it: with a new epoch, and counting on above `other`, which the
/// replaced one had reached.
pub fn go_on_from(connection: &Connection, other: u64) -> rusqlite::Result<()> {
    let query = "UPDATE haul_revision
                 SET revision = max(revision, ?1) + 1, epoch = lower(hex(randomblob(16)))";
    connection.execute(query, [other])?;
    Ok(())
}

/// Give up all that this account has to do with hauls. To be done before the
/// account is deleted.
pub fn forget_account(connection: &Connection, id: &str, now: u64) -> rusqlite::Result<()> {
    let changed = connection.execute(
        "UPDATE hauls SET version = version + 1
         WHERE poster = ?1 OR number IN (SELECT haul FROM haul_parts WHERE holder = ?1)
             OR number IN (SELECT haul FROM haul_parts JOIN haul_crew ON part = haul_parts.id
                 WHERE account = ?1 AND NOT removed)",
        [id],
    )?;
    // The crews of the parts they hold. Their own seats go with the account.
    connection.execute(
        "DELETE FROM haul_crew WHERE part IN (SELECT id FROM haul_parts WHERE holder = ?1)",
        [id],
    )?;
    if changed == 0 {
        return Ok(());
    }
    connection.execute(
        "UPDATE haul_parts SET pickups_done = replace(pickups_done, '1', '0'),
             deliveries_done = replace(deliveries_done, '1', '0')
         WHERE holder = ?1 AND haul IN (SELECT number FROM hauls WHERE closed_at IS NULL)",
        [id],
    )?;
    connection.execute(
        "UPDATE haul_parts SET holder = NULL, claim = NULL, seats = 0 WHERE holder = ?1",
        [id],
    )?;
    connection.execute(
        "UPDATE hauls SET closed_at = ?2, outcome = 'cancelled'
         WHERE poster = ?1 AND closed_at IS NULL",
        params![id, now],
    )?;
    connection.execute(
        "UPDATE hauls SET poster = NULL, post_key = NULL WHERE poster = ?1",
        [id],
    )?;
    delete_surplus_of(connection, None, None)?;
    raise_revision(connection)
}

/// Delete the oldest closed hauls of one poster, or of all who are gone, beyond
/// what is kept for them. `spared` was closed just now: it stays even if the
/// clock was set back, or whoever closed it would be told that it isn't there.
fn delete_surplus_of(
    connection: &Connection,
    poster: Option<&str>,
    spared: Option<i64>,
) -> rusqlite::Result<usize> {
    let kept = match poster {
        Some(_) => CLOSED_KEPT_EACH,
        None => CLOSED_KEPT_ORPHANED,
    };
    connection.execute(
        "DELETE FROM hauls WHERE number IS NOT ?3 AND number IN (
             SELECT number FROM hauls WHERE poster IS ?1 AND closed_at IS NOT NULL
             ORDER BY closed_at DESC, number DESC LIMIT -1 OFFSET ?2)",
        params![poster, kept, spared],
    )
}

/// Delete what was closed long ago, and what is too much in all. What is too much
/// of one poster goes whenever one of theirs is closed.
pub fn tidy(database: &mut Database, now: u64) -> Result<(), Problem> {
    database.allowances.tidy(now);
    let change = begin(&mut database.connection)?;
    let deleted = change.execute(
        "DELETE FROM hauls WHERE closed_at <= ?1 OR number IN (
             SELECT number FROM hauls WHERE closed_at IS NOT NULL
             ORDER BY closed_at DESC, number DESC LIMIT -1 OFFSET ?2)",
        params![now.saturating_sub(KEPT_DAYS * DAY), CLOSED_KEPT],
    )?;
    if deleted > 0 {
        raise_revision(&change)?;
    }
    Ok(change.commit()?)
}

/// The haul as `by` sees it.
fn show(connection: &Connection, id: &str, by: &Account) -> Result<Haul, Problem> {
    let names = names(connection)?;
    let epoch = epoch(connection)?;
    let query = "SELECT number, id, version, title, note, contract, contract_definition, poster,
                 posted_at, closed_at, outcome FROM hauls WHERE id = ?1";
    let found = connection.query_row(query, [id], |row| {
        let contract: Option<String> = row.get(5)?;
        let definition = row.get(6)?;
        let haul = Haul {
            epoch: String::new(),
            id: row.get(1)?,
            version: row.get(2)?,
            title: row.get(3)?,
            note: row.get(4)?,
            contract: contract.map(|id| Contract { id, definition }),
            poster: person(row.get(7)?, &names),
            posted_at: row.get(8)?,
            closed_at: row.get(9)?,
            outcome: Outcome::read(row, 10)?,
            parts: Vec::new(),
        };
        Ok((row.get::<_, i64>(0)?, haul))
    });
    let (number, mut haul) = found.optional()?.ok_or(Problem::NotFound)?;
    haul.epoch = epoch;
    let mut crews = crews(connection, number, &names)?;
    let mut query = connection.prepare(
        "SELECT id, holder, claim, pickups_done, deliveries_done, stops, seats
         FROM haul_parts WHERE haul = ?1 ORDER BY position",
    )?;
    let parts = query.query_map([number], |row| {
        let id: String = row.get(0)?;
        let holder: Option<String> = row.get(1)?;
        let crew = crews.remove(&id).unwrap_or_default();
        let is_theirs = holder.as_ref() == Some(&by.id) || crew.iter().any(|mate| mate.id == by.id);
        let stops = marked(row, 5, 3)?;
        Ok(Part {
            id,
            claim: row.get::<_, Option<String>>(2)?.filter(|_| is_theirs),
            holder: person(holder, &names),
            pickups: stops.pickups,
            deliveries: stops.deliveries,
            seats: row.get(6)?,
            crew,
        })
    })?;
    haul.parts = parts.collect::<Result<_, _>>()?;
    Ok(haul)
}

/// The crews of the parts of a haul, by the ID of the part.
fn crews(
    connection: &Connection,
    haul: i64,
    names: &HashMap<String, String>,
) -> rusqlite::Result<HashMap<String, Vec<Mate>>> {
    let mut query = connection.prepare(
        "SELECT part, account, role FROM haul_parts JOIN haul_crew ON part = haul_parts.id
         WHERE haul = ?1 AND NOT removed ORDER BY joined_at, haul_crew.rowid",
    )?;
    let mut crews: HashMap<String, Vec<Mate>> = HashMap::new();
    let mut rows = query.query([haul])?;
    while let Some(row) = rows.next()? {
        if let Some(Person { id, name }) = person(Some(row.get(1)?), names) {
            let role = row.get(2)?;
            let crew = crews.entry(row.get(0)?).or_default();
            crew.push(Mate { id, name, role });
        }
    }
    Ok(crews)
}

/// The hauls that `which` picks, in its order. Two steps, because the parts of
/// one haul at a time are found at once and the stops are never read.
fn summaries(
    connection: &Connection,
    by: &Account,
    names: &HashMap<String, String>,
    which: &str,
) -> rusqlite::Result<Vec<Summary>> {
    // Without a holder a part is only delivered or picked up if they are gone
    // since. A part without pickups is on its way as soon as somebody has it.
    let mut counting = connection.prepare(
        "SELECT count(*),
             sum(NOT delivered AND NOT picked_up AND holder IS NULL),
             sum(NOT delivered AND picked_up), sum(delivered), sum(holder IS ?2),
             sum(CASE WHEN delivered OR holder IS NULL OR seats = 0 THEN 0 ELSE
                 seats - (SELECT count(*) FROM haul_crew INDEXED BY haul_crew_present
                     WHERE part = counted.id AND NOT removed) END)
         FROM (SELECT id, holder, seats,
                 instr(pickups_done || deliveries_done, '0') = 0 AS delivered,
                 instr(pickups_done, '0') = 0
                     AND (pickups_done <> '' OR holder IS NOT NULL) AS picked_up
             FROM haul_parts WHERE haul = ?1) AS counted",
    )?;
    // Once for all of them, from the few seats that the reader has.
    let mut theirs = connection.prepare(
        "SELECT haul, count(*) FROM haul_crew JOIN haul_parts ON haul_parts.id = part
         WHERE account = ?1 AND NOT removed GROUP BY haul",
    )?;
    let crewed: HashMap<i64, u32> = theirs
        .query_map([&by.id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut query = connection.prepare(&format!(
        "SELECT number, id, version, title, poster, posted_at, closed_at, outcome, scu, origins,
             destinations
         FROM hauls {which}"
    ))?;
    let hauls = query.query_map([], |row| {
        let number: i64 = row.get(0)?;
        let closed_at: Option<u64> = row.get(6)?;
        let counts = counting.query_row(params![number, by.id], |row| {
            Ok(Counts {
                parts: row.get(0)?,
                free: row.get(1)?,
                picked_up: row.get(2)?,
                delivered: row.get(3)?,
                mine: row.get(4)?,
                // Nobody can take a seat any more.
                seats: if closed_at.is_some() { 0 } else { row.get(5)? },
                crewed: crewed.get(&number).copied().unwrap_or_default(),
            })
        })?;
        Ok(Summary {
            id: row.get(1)?,
            version: row.get(2)?,
            title: row.get(3)?,
            poster: person(row.get(4)?, names),
            posted_at: row.get(5)?,
            closed_at,
            outcome: Outcome::read(row, 7)?,
            scu: row.get(8)?,
            from: read(row, 9)?,
            to: read(row, 10)?,
            counts,
        })
    })?;
    hauls.collect()
}

/// The free parts of open hauls, newest haul first.
///
/// What keeps this cheap: there are at most 200 open hauls, found by
/// `hauls_by_end`, and the parts of each come from `haul_parts_free`, which has
/// only those that nobody has. The others are never read, however many they are,
/// nor is a haul of a poster who has their share of the list already.
/// `steps` gets what SQLite had to do.
fn free_parts(
    connection: &Connection,
    names: &HashMap<String, String>,
    #[cfg(test)] steps: &mut Steps,
) -> rusqlite::Result<Vec<FreePart>> {
    let mut hauls = connection.prepare(
        "SELECT number, id, title, poster FROM hauls WHERE closed_at IS NULL
         ORDER BY posted_at DESC, number DESC",
    )?;
    let mut parts = connection.prepare(
        "SELECT id, position, stops, pickups_done, deliveries_done
         FROM haul_parts INDEXED BY haul_parts_free
         WHERE haul = ?1 AND holder IS NULL AND instr(pickups_done || deliveries_done, '0') > 0
         ORDER BY position",
    )?;
    // Positions count from 0 without gaps, and this is one look at the index.
    let mut counting =
        connection.prepare("SELECT max(position) + 1 FROM haul_parts WHERE haul = ?1")?;
    let (mut free, mut bytes) = (Vec::new(), 0);
    let mut shown: HashMap<Option<String>, usize> = HashMap::new();
    let mut rows = hauls.query([])?;
    'hauls: while let Some(haul) = rows.next()? {
        let number: i64 = haul.get(0)?;
        let theirs = shown.entry(haul.get(3)?).or_default();
        if *theirs == FREE_SHOWN_EACH {
            continue;
        }
        let mut found = parts.query([number])?;
        let mut of = None;
        while let Some(row) = found.next()? {
            let of = match of {
                Some(of) => of,
                None => *of.insert(counting.query_row([number], |row| row.get(0))?),
            };
            let stops = marked(row, 2, 3)?;
            let part = FreePart {
                haul: haul.get(1)?,
                title: haul.get(2)?,
                poster: person(haul.get(3)?, names),
                number: row.get::<_, u32>(1)? + 1,
                of,
                // Without a holder there are neither seats nor a crew.
                part: Part {
                    id: row.get(0)?,
                    holder: None,
                    claim: None,
                    pickups: stops.pickups,
                    deliveries: stops.deliveries,
                    seats: 0,
                    crew: Vec::new(),
                },
            };
            bytes += kept(&part).len() + 1;
            if bytes > FREE_BYTES {
                break 'hauls;
            }
            free.push(part);
            *theirs += 1;
            if free.len() == FREE_SHOWN {
                break 'hauls;
            }
            if *theirs == FREE_SHOWN_EACH {
                break;
            }
        }
    }
    drop(rows);
    #[cfg(test)]
    for statement in [hauls, parts, counting] {
        use rusqlite::StatementStatus::{FullscanStep, Sort, VmStep};
        steps.work += statement.get_status(VmStep);
        steps.scanned += statement.get_status(FullscanStep);
        steps.sorts += statement.get_status(Sort);
    }
    Ok(free)
}

/// How much work a query was for SQLite, which tests can tell without a clock.
#[cfg(test)]
#[derive(Default)]
pub struct Steps {
    pub work: i32,
    pub scanned: i32,
    pub sorts: i32,
}

fn insert(change: &Transaction, new: &NewHaul, by: &Account, now: u64) -> rusqlite::Result<String> {
    let id = secrets::public_id();
    let contract = new.contract.as_ref();
    change.execute(
        "INSERT INTO hauls (id, post_key, poster, posted_at, title, note, contract,
             contract_definition, scu, origins, destinations)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            id,
            new.key,
            by.id,
            now,
            new.title,
            new.note,
            contract.map(|contract| &contract.id),
            contract.and_then(|contract| contract.definition.as_ref()),
            new.scu(),
            kept(&new.origins()),
            kept(&new.destinations()),
        ],
    )?;
    let number = change.last_insert_rowid();
    let mut query = change.prepare(
        "INSERT INTO haul_parts (id, haul, position, holder, claim, pickups_done,
             deliveries_done, stops)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for (position, part) in new.parts.iter().enumerate() {
        let done = |stops: &[Marked]| {
            let done: Vec<_> = stops.iter().map(|marked| marked.done).collect();
            marks(&done)
        };
        let stops = Stops {
            pickups: part.pickups.iter().map(|marked| &marked.stop).collect(),
            deliveries: part.deliveries.iter().map(|marked| &marked.stop).collect(),
        };
        query.execute(params![
            secrets::public_id(),
            number,
            position as i64,
            part.mine.then_some(&by.id),
            part.mine.then(secrets::public_id),
            done(&part.pickups),
            done(&part.deliveries),
            kept(&stops),
        ])?;
    }
    Ok(id)
}

impl Database {
    pub fn haul_revision(&self) -> Result<u64, Problem> {
        Ok(revision(&self.connection)?)
    }

    /// All open hauls and the last closed ones, newest first.
    pub fn hauls(&mut self, by: &str) -> Result<Board, Problem> {
        let change = self.connection.transaction()?;
        let by = reader(&change, by)?;
        let names = names(&change)?;
        let open = "WHERE closed_at IS NULL ORDER BY posted_at DESC, number DESC";
        let closed = format!(
            "WHERE closed_at IS NOT NULL ORDER BY closed_at DESC, number DESC LIMIT {CLOSED_SHOWN}"
        );
        Ok(Board {
            epoch: epoch(&change)?,
            revision: revision(&change)?,
            open: summaries(&change, &by, &names, open)?,
            closed: summaries(&change, &by, &names, &closed)?,
        })
    }

    pub fn haul(&mut self, by: &str, id: &str) -> Result<Haul, Problem> {
        let change = self.connection.transaction()?;
        let by = reader(&change, by)?;
        show(&change, id, &by)
    }

    pub fn free_parts(&mut self, by: &str) -> Result<FreeParts, Problem> {
        let change = self.connection.transaction()?;
        reader(&change, by)?;
        let names = names(&change)?;
        Ok(FreeParts {
            epoch: epoch(&change)?,
            revision: revision(&change)?,
            parts: free_parts(
                &change,
                &names,
                #[cfg(test)]
                &mut self.free_steps,
            )?,
        })
    }

    /// Whom an open haul concerns, if `by` is one of them.
    pub fn concerned_by_haul(&self, id: &str, by: &str) -> Result<HashSet<String>, Problem> {
        let haul = find(&self.connection, id)?;
        let concerns = haul.concerns(&self.connection)?;
        if !concerns.contains(by) {
            return Err(Problem::NotAllowed(
                "Only whoever posted a haul and those who have a part of it can do that.",
            ));
        }
        haul.need_open()?;
        Ok(concerns)
    }

    /// Whom a haul concerns, or nothing if it is closed or gone.
    pub fn concerned_by_open_haul(&self, id: &str) -> Result<Option<HashSet<String>>, Problem> {
        let haul = match find(&self.connection, id) {
            Ok(haul) if !haul.is_closed => haul,
            Ok(_) | Err(Problem::NotFound) => return Ok(None),
            Err(problem) => return Err(problem),
        };
        Ok(Some(haul.concerns(&self.connection)?))
    }

    /// Post a haul, or find the one that was posted with the same key. Returns
    /// whether it is new.
    pub fn post_haul(&mut self, by: &str, new: NewHaul, now: u64) -> Result<(Haul, bool), Problem> {
        let new = new.checked()?;
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        // Before all limits: the app only asks again because it had no answer.
        let query = "SELECT id FROM hauls WHERE poster = ?1 AND post_key = ?2";
        let known: Option<String> = change
            .query_row(query, [&by.id, &new.key], |row| row.get(0))
            .optional()?;
        if let Some(id) = known {
            return Ok((show(&change, &id, &by)?, false));
        }
        let query = "SELECT count(*), count(*) FILTER (WHERE poster = ?1)
                     FROM hauls WHERE closed_at IS NULL";
        let (open, theirs): (u32, u32) =
            change.query_row(query, [&by.id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        if theirs >= OPEN_EACH {
            return Err(Problem::NotAllowed(
                "You already have 10 open hauls. Close one of them first.",
            ));
        }
        if open >= OPEN {
            return Err(Problem::NotAllowed(
                "This community already has 200 open hauls. Some have to be closed first.",
            ));
        }
        let event = Event::HaulPosted { title: &new.title };
        activity::record_by(&change, now, event, &by, None)?;
        self.allowances.post(&by, now)?;
        let id = insert(&change, &new, &by, now)?;
        raise_revision(&change)?;
        let haul = find(&change, &id)?;
        // Only if the poster flew all of it already.
        if haul.is_done(&change)? {
            haul.close(&change, Outcome::Delivered, now)?;
        }
        let shown = show(&change, &id, &by)?;
        change.commit()?;
        Ok((shown, true))
    }

    /// Take a part that nobody has.
    pub fn claim_part(
        &mut self,
        by: &str,
        id: &str,
        part: &str,
        now: u64,
    ) -> Result<Haul, Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        let haul = find(&change, id)?;
        let part = haul.part(&change, part)?;
        haul.need_open()?;
        if part.is_held_by(&by) {
            return show(&change, id, &by);
        }
        if part.holder.is_some() {
            return Err(Problem::PartTaken);
        }
        self.allowances.change(&by, now)?;
        change.execute(
            "UPDATE haul_parts SET holder = ?2, claim = ?3 WHERE id = ?1",
            params![part.id, by.id, secrets::public_id()],
        )?;
        haul.has_changed(&change)?;
        let shown = show(&change, id, &by)?;
        change.commit()?;
        Ok(shown)
    }

    /// Give one's own part back, or take it from somebody else. With `claim`,
    /// only as long as that is the one it is held by, and with `seen` only if the
    /// haul still has that version.
    pub fn free_part(
        &mut self,
        by: &str,
        id: &str,
        part: &str,
        claim: Option<&str>,
        seen: Option<u64>,
        now: u64,
    ) -> Result<Haul, Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        let haul = find(&change, id)?;
        let part = haul.part(&change, part)?;
        haul.need_open()?;
        if claim.is_some() && part.claim.as_deref() != claim {
            return Err(Problem::PartTaken);
        }
        let Some(holder) = &part.holder else {
            return show(&change, id, &by);
        };
        haul.need_version(seen)?;
        if !part.is_held_by(&by) {
            haul.need_manager(&by)?;
            let title = &haul.title;
            activity::record_by(&change, now, Event::PartFreed { title }, &by, Some(holder))?;
        }
        self.allowances.change(&by, now)?;
        change.execute(
            "UPDATE haul_parts SET holder = NULL, claim = NULL, seats = 0,
                 pickups_done = replace(pickups_done, '1', '0'),
                 deliveries_done = replace(deliveries_done, '1', '0')
             WHERE id = ?1",
            [&part.id],
        )?;
        change.execute("DELETE FROM haul_crew WHERE part = ?1", [&part.id])?;
        haul.has_changed(&change)?;
        let shown = show(&change, id, &by)?;
        change.commit()?;
        Ok(shown)
    }

    /// Say how many the holder of a part would like along.
    pub fn set_seats(
        &mut self,
        by: &str,
        id: &str,
        part: &str,
        claim: &str,
        seats: u32,
        now: u64,
    ) -> Result<Haul, Problem> {
        if seats > MAX_SEATS {
            return Err(Problem::BadRequest("A crew has at most 7 seats."));
        }
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        let haul = find(&change, id)?;
        let part = haul.part(&change, part)?;
        haul.need_open()?;
        if part.claim.as_deref() != Some(claim) {
            return Err(Problem::PartTaken);
        }
        // The crew knows the claim as well.
        if !part.is_held_by(&by) {
            return Err(Problem::NotAllowed(
                "Only whoever has this part can say how many seats it has.",
            ));
        }
        if seats == part.seats {
            return show(&change, id, &by);
        }
        if (seats as usize) < part.crew().count() {
            return Err(Problem::SeatsTaken);
        }
        self.allowances.change(&by, now)?;
        change.execute(
            "UPDATE haul_parts SET seats = ?2 WHERE id = ?1",
            params![part.id, seats],
        )?;
        haul.has_changed(&change)?;
        let shown = show(&change, id, &by)?;
        change.commit()?;
        Ok(shown)
    }

    /// Take a seat in the crew of a part that `holder` has, or change the role
    /// of one who already has a seat.
    pub fn join_crew(
        &mut self,
        by: &str,
        id: &str,
        part: &str,
        role: &str,
        holder: &str,
        now: u64,
    ) -> Result<Haul, Problem> {
        if !is_role(role) {
            return Err(Problem::BadRequest("That isn't a role."));
        }
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        let haul = find(&change, id)?;
        let part = haul.part(&change, part)?;
        haul.need_open()?;
        // Not whom the player meant to fly with.
        if part.holder.as_deref() != Some(holder) {
            return Err(Problem::PartTaken);
        }
        if part.is_held_by(&by) {
            return Err(Problem::OwnPart);
        }
        if part.was_removed(&by.id) {
            return Err(Problem::NotAllowed(
                "Whoever has this part removed you from its crew, so you can't join it again \
                 until they give the part back.",
            ));
        }
        let had = part.in_crew(&by.id);
        match had {
            Some(seat) if seat.role == role => return show(&change, id, &by),
            Some(_) => {}
            None if part.is_delivered() || part.crew().count() >= part.seats as usize => {
                return Err(Problem::NoSeat);
            }
            None => {}
        }
        self.allowances.change(&by, now)?;
        // Who changes the role keeps their place in the order.
        change.execute(
            "INSERT INTO haul_crew (part, account, role, joined_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (part, account) DO UPDATE SET role = excluded.role",
            params![part.id, by.id, role, now],
        )?;
        haul.has_changed(&change)?;
        let shown = show(&change, id, &by)?;
        change.commit()?;
        Ok(shown)
    }

    /// Leave a crew, or as the holder of the part remove `account` from it. With
    /// `claim`, only as long as that is the one the part is held by.
    pub fn leave_crew(
        &mut self,
        by: &str,
        id: &str,
        part: &str,
        account: &str,
        claim: Option<&str>,
        now: u64,
    ) -> Result<Haul, Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        let haul = find(&change, id)?;
        let part = haul.part(&change, part)?;
        haul.need_open()?;
        if claim.is_some() && part.claim.as_deref() != claim {
            return Err(Problem::PartTaken);
        }
        let leaves = by.id == account;
        if !leaves && !part.is_held_by(&by) {
            return Err(Problem::NotAllowed(
                "Only whoever has this part can remove somebody from its crew.",
            ));
        }
        if part.in_crew(account).is_none() {
            // Whoever left a moment ago must not come back against what the holder
            // was asked. Nobody can see this, so no version goes up.
            if !leaves && claim.is_some() && !part.was_removed(account) {
                let barred = change.execute(
                    "INSERT INTO haul_crew (part, account, role, joined_at, removed)
                     SELECT ?1, id, '', ?3, 1 FROM accounts WHERE id = ?2",
                    params![part.id, account, now],
                )?;
                if barred > 0 {
                    self.allowances.change(&by, now)?;
                }
            }
            let shown = show(&change, id, &by)?;
            change.commit()?;
            return Ok(shown);
        }
        self.allowances.change(&by, now)?;
        // Who was removed is remembered for as long as the claim lasts.
        let query = if leaves {
            "DELETE FROM haul_crew WHERE part = ?1 AND account = ?2"
        } else {
            "UPDATE haul_crew SET removed = 1 WHERE part = ?1 AND account = ?2"
        };
        change.execute(query, [&part.id, account])?;
        haul.has_changed(&change)?;
        let shown = show(&change, id, &by)?;
        change.commit()?;
        Ok(shown)
    }

    /// Note at which stops the holder of a part is done, or its crew. The haul
    /// closes with the last one.
    pub fn set_progress(
        &mut self,
        by: &str,
        id: &str,
        part: &str,
        progress: &Progress,
        now: u64,
    ) -> Result<Haul, Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        let haul = find(&change, id)?;
        let part = haul.part(&change, part)?;
        let is_theirs = (part.is_held_by(&by) || part.in_crew(&by.id).is_some())
            && part.claim.as_ref() == Some(&progress.claim);
        let same = part.pickups == progress.pickups && part.deliveries == progress.deliveries;
        // Also once the haul is closed: that may be what this very progress did,
        // and the app had no answer.
        if is_theirs && same {
            return show(&change, id, &by);
        }
        haul.need_open()?;
        if !is_theirs {
            return Err(Problem::PartTaken);
        }
        let is_whole = part.pickups.len() == progress.pickups.len()
            && part.deliveries.len() == progress.deliveries.len();
        if !is_whole {
            return Err(Problem::BadRequest(
                "This part of the haul has another number of stops.",
            ));
        }
        haul.need_version(progress.version)?;
        self.allowances.change(&by, now)?;
        let (pickups, deliveries) = (marks(&progress.pickups), marks(&progress.deliveries));
        change.execute(
            "UPDATE haul_parts SET pickups_done = ?2, deliveries_done = ?3 WHERE id = ?1",
            [&part.id, &pickups, &deliveries],
        )?;
        if haul.is_done(&change)? {
            haul.close(&change, Outcome::Delivered, now)?;
        }
        haul.has_changed(&change)?;
        let shown = show(&change, id, &by)?;
        change.commit()?;
        Ok(shown)
    }

    pub fn close_haul(
        &mut self,
        by: &str,
        id: &str,
        outcome: Outcome,
        now: u64,
    ) -> Result<Haul, Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        let haul = find(&change, id)?;
        haul.need_manager(&by)?;
        if haul.is_closed {
            return show(&change, id, &by);
        }
        if !haul.is_posted_by(&by) {
            let title = &haul.title;
            let event = Event::HaulClosed { title, outcome };
            activity::record_by(&change, now, event, &by, haul.poster.as_deref())?;
        }
        self.allowances.change(&by, now)?;
        haul.close(&change, outcome, now)?;
        haul.has_changed(&change)?;
        let shown = show(&change, id, &by)?;
        change.commit()?;
        Ok(shown)
    }
}

/// Which stops of a part are done: all of them each time, so that it doesn't
/// matter if this comes twice.
#[derive(Deserialize)]
pub struct Progress {
    pub claim: String,
    pub pickups: Vec<bool>,
    pub deliveries: Vec<bool>,
    /// Of the haul that this goes by. Apps before 0.13.0 leave it out: they ask
    /// how the stops are right before.
    pub version: Option<u64>,
}
