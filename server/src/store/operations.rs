//! Operations: events that are planned for a time, with roles that members sign
//! up as. A role may have so many places. Who has one and who is on reserve is
//! never stored, but follows from the order in which they joined the role, so
//! whoever is next moves up by themself and no place is taken twice.
//!
//! Like hauls, each change is one transaction that starts with who asks and how
//! the operation is at that moment.

mod plan;

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};

pub use self::plan::{Edit, NewOperation};
use self::plan::{Plan, Role};
use super::{
    Account, DAY, Database, Permission,
    activity::{self, Event},
    begin,
    hauls::{Person, person},
    names, reader,
};
use crate::{problem::Problem, secrets};

/// Of those that aren't over.
const COMING: u32 = 100;
const COMING_EACH: u32 = 20;
const PAST_SHOWN: u32 = 50;
/// After its planned end.
const KEPT_DAYS: u64 = 90;
/// Of past ones, for a community that plans a lot of short ones.
const PAST_KEPT: u32 = 1_000;
/// Of those, for each creator. Otherwise a single one could fill the disk and
/// push out what the others have planned.
const PAST_KEPT_EACH: u32 = 50;
/// The same for all whose creator is gone, or deleting an account and making
/// another would get around it.
const PAST_KEPT_ORPHANED: u32 = 100;
/// Roles taken away that are still remembered as ones there were.
const GONE_KEPT: usize = 100;

const MINUTE: u64 = 60 * 1000;
/// How far ahead an operation may start.
const AHEAD: u64 = 366 * DAY;
/// And how far back, for a clock that is a bit off or a form that took a while.
const GRACE: u64 = 5 * MINUTE;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    Going,
    Maybe,
    No,
}

impl Answer {
    fn name(self) -> &'static str {
        match self {
            Self::Going => "going",
            Self::Maybe => "maybe",
            Self::No => "no",
        }
    }

    fn read(row: &Row, column: usize) -> rusqlite::Result<Self> {
        let name: String = row.get(column)?;
        Ok(match &*name {
            "going" => Self::Going,
            "maybe" => Self::Maybe,
            _ => Self::No,
        })
    }
}

/// What a member says about an operation.
#[derive(Debug, Deserialize)]
pub struct Signup {
    pub answer: Answer,
    pub role: Option<String>,
    pub ship: Option<String>,
    /// The start that the member saw.
    pub starts_at: u64,
}

#[derive(Debug, Serialize)]
pub struct ShownRole {
    id: String,
    name: String,
    places: Option<u32>,
    /// All who are going in it, those on reserve too.
    going: u32,
}

/// The reader's own sign-up.
#[derive(Debug, Serialize)]
pub struct Mine {
    answer: Answer,
    role: Option<String>,
    ship: Option<String>,
    /// Their number on the reserve list, counting from 1.
    reserve: Option<u32>,
    signed_for: u64,
}

#[derive(Debug, Serialize)]
pub struct Summary {
    id: String,
    version: u64,
    /// Goes up with everything, so that apps can tell the newer of two answers.
    changes: u64,
    title: String,
    place: Option<String>,
    starts_at: u64,
    minutes: u32,
    creator: Option<Person>,
    cancelled_at: Option<u64>,
    roles: Vec<ShownRole>,
    maybe: u32,
    mine: Option<Mine>,
}

#[derive(Debug, Serialize)]
pub struct ShownSignup {
    id: String,
    name: String,
    answer: Answer,
    role: Option<String>,
    ship: Option<String>,
    reserve: Option<u32>,
}

/// An operation as one reader sees it.
#[derive(Debug, Serialize)]
pub struct Operation {
    /// Another one after each restore of a backup.
    epoch: String,
    /// The server's time, for those whose clock is wrong.
    now: u64,
    #[serde(flatten)]
    summary: Summary,
    description: Option<String>,
    signups: Vec<ShownSignup>,
}

#[derive(Debug, Serialize)]
pub struct OperationList {
    /// The same as in each operation.
    epoch: String,
    revision: u64,
    now: u64,
    upcoming: Vec<Summary>,
    past: Vec<Summary>,
}

/// What decides whether an operation may be changed.
struct Found {
    number: i64,
    version: u64,
    title: String,
    creator: Option<String>,
    starts_at: u64,
    ends_at: u64,
    is_cancelled: bool,
}

fn find(connection: &Connection, id: &str) -> Result<Found, Problem> {
    let query = "SELECT number, version, title, creator, starts_at, ends_at,
                     cancelled_at IS NOT NULL
                 FROM operations WHERE id = ?1";
    let found = connection.query_row(query, [id], |row| {
        Ok(Found {
            number: row.get(0)?,
            version: row.get(1)?,
            title: row.get(2)?,
            creator: row.get(3)?,
            starts_at: row.get(4)?,
            ends_at: row.get(5)?,
            is_cancelled: row.get(6)?,
        })
    });
    found.optional()?.ok_or(Problem::NotFound)
}

impl Found {
    /// Cancelled, or its planned end has passed.
    fn is_over(&self, now: u64) -> bool {
        self.is_cancelled || self.ends_at <= now
    }

    fn need_open(&self, now: u64) -> Result<(), Problem> {
        if self.is_over(now) {
            return Err(Problem::OperationOver);
        }
        Ok(())
    }

    /// Whoever created it looks after it, and so do those who may do that for
    /// all.
    fn need_manager(&self, by: &Account) -> Result<(), Problem> {
        if self.creator.as_ref() == Some(&by.id) {
            return Ok(());
        }
        by.need(Permission::ManageOperations)
    }

    /// To be done once with each change, whatever it was. Returns its number,
    /// which is higher than those of all changes before.
    fn has_changed(&self, change: &Transaction) -> rusqlite::Result<u64> {
        let query = "UPDATE operations SET changes = changes + 1 WHERE number = ?1
                     RETURNING changes";
        let number = change.query_row(query, [self.number], |row| row.get(0))?;
        raise_revision(change)?;
        Ok(number)
    }
}

/// A sign-up as it is kept.
struct Kept {
    answer: Answer,
    role: Option<String>,
    ship: Option<String>,
    signed_for: u64,
    joined: u64,
}

fn kept_signup(
    connection: &Connection,
    number: i64,
    account: &str,
) -> rusqlite::Result<Option<Kept>> {
    let query = "SELECT answer, role, ship, signed_for, joined
                 FROM operation_signups WHERE operation = ?1 AND account = ?2";
    let mut query = connection.prepare_cached(query)?;
    let found = query.query_row(params![number, account], |row| {
        Ok(Kept {
            answer: Answer::read(row, 0)?,
            role: row.get(1)?,
            ship: row.get(2)?,
            signed_for: row.get(3)?,
            joined: row.get(4)?,
        })
    });
    found.optional()
}

fn raise_revision(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute("UPDATE operation_revision SET revision = revision + 1", [])?;
    Ok(())
}

pub fn revision(connection: &Connection) -> rusqlite::Result<u64> {
    let query = "SELECT revision FROM operation_revision";
    connection.query_row(query, [], |row| row.get(0))
}

fn epoch(connection: &Connection) -> rusqlite::Result<String> {
    let query = "SELECT epoch FROM operation_revision";
    connection.query_row(query, [], |row| row.get(0))
}

/// Like `hauls::go_on_from`.
pub fn go_on_from(connection: &Connection, other: u64) -> rusqlite::Result<()> {
    let query = "UPDATE operation_revision
                 SET revision = max(revision, ?1) + 1, epoch = lower(hex(randomblob(16)))";
    connection.execute(query, [other])?;
    Ok(())
}

/// Give up all that this account has to do with operations. To be done before
/// the account is deleted, which takes its sign-ups and its name with it.
pub fn forget_account(connection: &Connection, id: &str) -> rusqlite::Result<()> {
    let changed = connection.execute(
        "UPDATE operations SET changes = changes + 1
         WHERE creator = ?1
             OR number IN (SELECT operation FROM operation_signups WHERE account = ?1)",
        [id],
    )?;
    connection.execute(
        "UPDATE operations SET creator = NULL, post_key = NULL WHERE creator = ?1",
        [id],
    )?;
    connection.execute("DELETE FROM operation_signups WHERE account = ?1", [id])?;
    if changed > 0 {
        raise_revision(connection)?;
    }
    Ok(())
}

/// Delete what ended long ago, and what is too much of what is over.
pub fn tidy(database: &mut Database, now: u64) -> Result<(), Problem> {
    database.operation_allowances.tidy(now);
    let change = begin(&mut database.connection)?;
    let mut deleted = change.execute(
        "DELETE FROM operations WHERE ends_at <= ?1",
        [now.saturating_sub(KEPT_DAYS * DAY)],
    )?;
    deleted += change.execute(
        "DELETE FROM operations WHERE number IN (
             SELECT number FROM (
                 SELECT number, creator, row_number() OVER (
                     PARTITION BY creator ORDER BY ends_at DESC, number DESC) AS place
                 FROM operations WHERE ends_at <= ?1)
             WHERE place > iif(creator IS NULL, ?3, ?2))",
        params![now, PAST_KEPT_EACH, PAST_KEPT_ORPHANED],
    )?;
    deleted += change.execute(
        "DELETE FROM operations WHERE number IN (
             SELECT number FROM operations WHERE ends_at <= ?1
             ORDER BY ends_at DESC, number DESC LIMIT -1 OFFSET ?2)",
        params![now, PAST_KEPT],
    )?;
    if deleted > 0 {
        raise_revision(&change)?;
    }
    Ok(change.commit()?)
}

fn roles(connection: &Connection, number: i64) -> rusqlite::Result<Vec<ShownRole>> {
    let query = "SELECT id, name, places FROM operation_roles
                 WHERE operation = ?1 ORDER BY position";
    let mut query = connection.prepare_cached(query)?;
    let roles = query.query_map([number], |row| {
        Ok(ShownRole {
            id: row.get(0)?,
            name: row.get(1)?,
            places: row.get(2)?,
            going: 0,
        })
    })?;
    roles.collect()
}

/// The reader's own sign-up, with their place in the line for their role.
fn mine(
    connection: &Connection,
    number: i64,
    roles: &[ShownRole],
    by: &Account,
) -> rusqlite::Result<Option<Mine>> {
    let Some(kept) = kept_signup(connection, number, &by.id)? else {
        return Ok(None);
    };
    let places = roles
        .iter()
        .find(|role| Some(&role.id) == kept.role.as_ref())
        .and_then(|role| role.places);
    let reserve = match (places, &kept.role) {
        (Some(places), Some(role)) => {
            let query = "SELECT count(*) FROM operation_signups
                         WHERE operation = ?1 AND answer = 'going' AND role = ?2 AND joined < ?3";
            let mut query = connection.prepare_cached(query)?;
            let before: u32 =
                query.query_row(params![number, role, kept.joined], |row| row.get(0))?;
            (before >= places).then(|| before - places + 1)
        }
        _ => None,
    };
    Ok(Some(Mine {
        answer: kept.answer,
        role: kept.role,
        ship: kept.ship,
        reserve,
        signed_for: kept.signed_for,
    }))
}

/// What a list says about those that `filter` picks.
fn summaries(
    connection: &Connection,
    by: &Account,
    names: &HashMap<String, String>,
    filter: &str,
    value: &dyn rusqlite::ToSql,
) -> rusqlite::Result<Vec<Summary>> {
    let query = format!(
        "SELECT number, id, version, changes, title, place, starts_at, minutes, creator,
             cancelled_at
         FROM operations {filter}"
    );
    let mut query = connection.prepare(&query)?;
    let mut counts = connection.prepare(
        "SELECT answer, role, count(*) FROM operation_signups
         WHERE operation = ?1 AND answer <> 'no' GROUP BY answer, role",
    )?;
    let mut rows = query.query([value])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        let number: i64 = row.get(0)?;
        let mut roles = roles(connection, number)?;
        let mut maybe = 0;
        let mut counted = counts.query([number])?;
        while let Some(count) = counted.next()? {
            let role: Option<String> = count.get(1)?;
            if Answer::read(count, 0)? == Answer::Maybe {
                maybe += count.get::<_, u32>(2)?;
            } else if let Some(shown) = roles.iter_mut().find(|it| Some(&it.id) == role.as_ref()) {
                shown.going = count.get(2)?;
            }
        }
        found.push(Summary {
            id: row.get(1)?,
            version: row.get(2)?,
            changes: row.get(3)?,
            title: row.get(4)?,
            place: row.get(5)?,
            starts_at: row.get(6)?,
            minutes: row.get(7)?,
            creator: person(row.get(8)?, names),
            cancelled_at: row.get(9)?,
            mine: mine(connection, number, &roles, by)?,
            roles,
            maybe,
        });
    }
    Ok(found)
}

/// The operation as `by` sees it.
fn show(connection: &Connection, id: &str, by: &Account, now: u64) -> Result<Operation, Problem> {
    let names = names(connection)?;
    let summary = summaries(connection, by, &names, "WHERE id = ?1", &id)?;
    let summary = summary.into_iter().next().ok_or(Problem::NotFound)?;
    let query = "SELECT number, description FROM operations WHERE id = ?1";
    let (number, description): (i64, Option<String>) =
        connection.query_row(query, [id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let mut query = connection.prepare(
        "SELECT account, answer, role, ship FROM operation_signups
         WHERE operation = ?1 ORDER BY joined, account",
    )?;
    let signups = query.query_map([number], |row| {
        let account: String = row.get(0)?;
        Ok(ShownSignup {
            name: names.get(&account).cloned().unwrap_or_default(),
            id: account,
            answer: Answer::read(row, 1)?,
            role: row.get(2)?,
            ship: row.get(3)?,
            reserve: None,
        })
    })?;
    let mut signups: Vec<ShownSignup> = signups.collect::<Result<_, _>>()?;
    // By role in its order, then those who need one, then maybe, then no. The
    // sort keeps the order of joining within each.
    let positions: HashMap<&str, usize> = summary
        .roles
        .iter()
        .enumerate()
        .map(|(position, role)| (&*role.id, position))
        .collect();
    signups.sort_by_key(|signup| match signup.answer {
        Answer::Going => {
            let role = signup.role.as_deref();
            let position = role.and_then(|role| positions.get(role));
            position.copied().unwrap_or(summary.roles.len())
        }
        Answer::Maybe => summary.roles.len() + 1,
        Answer::No => summary.roles.len() + 2,
    });
    let mut taken: HashMap<String, u32> = HashMap::new();
    for signup in &mut signups {
        let Some(role) = signup.role.as_ref() else {
            continue;
        };
        let before = taken.entry(role.clone()).or_default();
        let places = summary.roles.iter().find(|it| it.id == *role);
        if let Some(places) = places.and_then(|it| it.places)
            && *before >= places
        {
            signup.reserve = Some(*before - places + 1);
        }
        *before += 1;
    }
    Ok(Operation {
        epoch: epoch(connection)?,
        now,
        summary,
        description,
        signups,
    })
}

/// Whether an operation may be moved to this start, or be made with it.
fn check_start(starts_at: u64, now: u64) -> Result<(), Problem> {
    if starts_at.saturating_add(GRACE) < now {
        return Err(Problem::BadRequest("An operation can't start in the past."));
    }
    if starts_at > now + AHEAD {
        return Err(Problem::BadRequest(
            "An operation can start at most 366 days ahead.",
        ));
    }
    Ok(())
}

fn ends_at(plan: &Plan) -> u64 {
    plan.starts_at + u64::from(plan.minutes) * MINUTE
}

fn insert_role(
    change: &Transaction,
    operation: i64,
    position: usize,
    id: &str,
    role: &Role,
) -> rusqlite::Result<()> {
    change.execute(
        "INSERT INTO operation_roles (id, operation, position, name, places)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (id) DO UPDATE SET position = ?3, name = ?4, places = ?5",
        params![id, operation, position as i64, role.name, role.places],
    )?;
    Ok(())
}

fn insert(change: &Transaction, new: &NewOperation, by: &Account) -> rusqlite::Result<String> {
    let id = secrets::public_id();
    let plan = &new.plan;
    change.execute(
        "INSERT INTO operations
             (id, post_key, creator, title, place, starts_at, minutes, ends_at, description)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id,
            new.key,
            by.id,
            plan.title,
            plan.place,
            plan.starts_at,
            plan.minutes,
            ends_at(plan),
            plan.description,
        ],
    )?;
    let number = change.last_insert_rowid();
    for (position, role) in plan.roles.iter().enumerate() {
        insert_role(change, number, position, &secrets::public_id(), role)?;
    }
    Ok(id)
}

/// What an edit compares with, and the roles it may keep.
fn planned(connection: &Connection, number: i64) -> rusqlite::Result<Plan> {
    let query = "SELECT title, description, place, starts_at, minutes
                 FROM operations WHERE number = ?1";
    let mut plan = connection.query_row(query, [number], |row| {
        Ok(Plan {
            title: row.get(0)?,
            description: row.get(1)?,
            place: row.get(2)?,
            starts_at: row.get(3)?,
            minutes: row.get(4)?,
            roles: Vec::new(),
        })
    })?;
    plan.roles = roles(connection, number)?
        .into_iter()
        .map(|role| Role {
            id: Some(role.id),
            name: role.name,
            places: role.places,
        })
        .collect();
    Ok(plan)
}

fn is_same(one: &Plan, other: &Plan) -> bool {
    let role = |role: &Role| (role.id.clone(), role.name.clone(), role.places);
    (&one.title, &one.description, &one.place) == (&other.title, &other.description, &other.place)
        && (one.starts_at, one.minutes) == (other.starts_at, other.minutes)
        && one.roles.iter().map(role).eq(other.roles.iter().map(role))
}

fn gone_roles(connection: &Connection, number: i64) -> rusqlite::Result<Vec<String>> {
    let query = "SELECT gone_roles FROM operations WHERE number = ?1";
    let kept: String = connection.query_row(query, [number], |row| row.get(0))?;
    Ok(serde_json::from_str(&kept).unwrap_or_default())
}

impl Database {
    pub fn operation_revision(&self) -> Result<u64, Problem> {
        Ok(revision(&self.connection)?)
    }

    /// Those that aren't over, soonest first, and the last ones that are.
    pub fn operations(&mut self, by: &str, now: u64) -> Result<OperationList, Problem> {
        let change = self.connection.transaction()?;
        let by = reader(&change, by)?;
        let names = names(&change)?;
        let upcoming = "WHERE ends_at > ?1 ORDER BY starts_at, number";
        let past =
            format!("WHERE ends_at <= ?1 ORDER BY starts_at DESC, number DESC LIMIT {PAST_SHOWN}");
        Ok(OperationList {
            epoch: epoch(&change)?,
            revision: revision(&change)?,
            now,
            upcoming: summaries(&change, &by, &names, upcoming, &now)?,
            past: summaries(&change, &by, &names, &past, &now)?,
        })
    }

    pub fn operation(&mut self, by: &str, id: &str, now: u64) -> Result<Operation, Problem> {
        let change = self.connection.transaction()?;
        let by = reader(&change, by)?;
        show(&change, id, &by, now)
    }

    /// Create an operation, or find the one that was created with the same key.
    /// Returns whether it is new.
    pub fn create_operation(
        &mut self,
        by: &str,
        new: NewOperation,
        now: u64,
    ) -> Result<(Operation, bool), Problem> {
        let new = new.checked()?;
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        // Before all else: the app only asks again because it had no answer.
        let query = "SELECT id FROM operations WHERE creator = ?1 AND post_key = ?2";
        let known: Option<String> = change
            .query_row(query, [&by.id, &new.key], |row| row.get(0))
            .optional()?;
        if let Some(id) = known {
            return Ok((show(&change, &id, &by, now)?, false));
        }
        by.need(Permission::ManageOperations)?;
        check_start(new.plan.starts_at, now)?;
        let query = "SELECT count(*), count(*) FILTER (WHERE creator = ?1)
                     FROM operations WHERE ends_at > ?2";
        let (coming, theirs): (u32, u32) = change.query_row(query, params![by.id, now], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        if theirs >= COMING_EACH {
            return Err(Problem::NotAllowed(
                "You already have 20 operations that aren't over. Wait until one of them is, or \
                 cancel one and remove it from the list.",
            ));
        }
        if coming >= COMING {
            return Err(Problem::NotAllowed(
                "This community already has 100 operations that aren't over. Cancelled ones can \
                 be removed to make room.",
            ));
        }
        let title = &new.plan.title;
        let event = Event::OperationCreated { title };
        activity::record_by(&change, now, event, &by, None)?;
        self.operation_allowances.post(&by, now)?;
        let id = insert(&change, &new, &by)?;
        raise_revision(&change)?;
        let shown = show(&change, &id, &by, now)?;
        change.commit()?;
        Ok((shown, true))
    }

    /// Change what an operation is. Whoever signed up stays, but for a role
    /// that is taken away, which they have to choose again.
    pub fn edit_operation(
        &mut self,
        by: &str,
        id: &str,
        edit: Edit,
        now: u64,
    ) -> Result<Operation, Problem> {
        let plan = edit.plan.checked()?;
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        let found = find(&change, id)?;
        found.need_manager(&by)?;
        found.need_open(now)?;
        if edit.version != found.version {
            return Err(Problem::OperationChanged);
        }
        let old = planned(&change, found.number)?;
        let is_known = |id: &String| old.roles.iter().any(|role| role.id.as_ref() == Some(id));
        let mut kept = Vec::new();
        for id in plan.roles.iter().filter_map(|role| role.id.as_ref()) {
            if !is_known(id) || kept.contains(&id) {
                return Err(Problem::BadRequest(
                    "One of the roles isn't a role of this operation.",
                ));
            }
            kept.push(id);
        }
        if is_same(&old, &plan) {
            return show(&change, id, &by, now);
        }
        if plan.starts_at != found.starts_at {
            check_start(plan.starts_at, now)?;
        }
        let title = &plan.title;
        let event = Event::OperationChanged { title };
        activity::record_by(&change, now, event, &by, None)?;
        self.operation_allowances.change(&by, now)?;
        let mut gone = gone_roles(&change, found.number)?;
        for role in old.roles.iter().filter_map(|role| role.id.as_ref()) {
            if !kept.contains(&role) {
                // Who was going in it stays, without a role.
                change.execute("DELETE FROM operation_roles WHERE id = ?1", [role])?;
                gone.push(role.clone());
            }
        }
        let surplus = gone.len().saturating_sub(GONE_KEPT);
        gone.drain(..surplus);
        for (position, role) in plan.roles.iter().enumerate() {
            let id = role.id.clone().unwrap_or_else(secrets::public_id);
            insert_role(&change, found.number, position, &id, role)?;
        }
        change.execute(
            "UPDATE operations SET version = version + 1, title = ?2, place = ?3,
                 starts_at = ?4, minutes = ?5, ends_at = ?6, gone_roles = ?7, description = ?8
             WHERE number = ?1",
            params![
                found.number,
                plan.title,
                plan.place,
                plan.starts_at,
                plan.minutes,
                ends_at(&plan),
                serde_json::to_string(&gone).expect("IDs are always JSON"),
                plan.description,
            ],
        )?;
        found.has_changed(&change)?;
        let shown = show(&change, id, &by, now)?;
        change.commit()?;
        Ok(shown)
    }

    /// Call an operation off, for good.
    pub fn cancel_operation(&mut self, by: &str, id: &str, now: u64) -> Result<Operation, Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        let found = find(&change, id)?;
        found.need_manager(&by)?;
        if found.is_cancelled {
            return show(&change, id, &by, now);
        }
        found.need_open(now)?;
        let title = &found.title;
        let event = Event::OperationCancelled { title };
        activity::record_by(&change, now, event, &by, None)?;
        self.operation_allowances.change(&by, now)?;
        change.execute(
            "UPDATE operations SET version = version + 1, cancelled_at = ?2 WHERE number = ?1",
            params![found.number, now],
        )?;
        found.has_changed(&change)?;
        let shown = show(&change, id, &by, now)?;
        change.commit()?;
        Ok(shown)
    }

    /// Take a cancelled or past operation from the list, with its sign-ups and
    /// for good. That frees its place in the limits.
    pub fn delete_operation(&mut self, by: &str, id: &str, now: u64) -> Result<(), Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        let found = find(&change, id)?;
        found.need_manager(&by)?;
        if !found.is_over(now) {
            return Err(Problem::OperationOpen);
        }
        let title = &found.title;
        let event = Event::OperationDeleted { title };
        activity::record_by(&change, now, event, &by, None)?;
        self.operation_allowances.change(&by, now)?;
        // Its roles and sign-ups go with it.
        change.execute("DELETE FROM operations WHERE number = ?1", [found.number])?;
        raise_revision(&change)?;
        Ok(change.commit()?)
    }

    /// Give or change one's answer.
    pub fn sign_up(
        &mut self,
        by: &str,
        id: &str,
        signup: Signup,
        now: u64,
    ) -> Result<Operation, Problem> {
        let ship = plan::ship(signup.ship)?;
        let answer = signup.answer;
        // Only who is going has a role, and only who may come a ship.
        let role = signup.role.filter(|_| answer == Answer::Going);
        let ship = ship.filter(|_| answer != Answer::No);
        if answer == Answer::Going && role.is_none() {
            return Err(Problem::BadRequest("Choose a role to sign up as."));
        }
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        let found = find(&change, id)?;
        found.need_open(now)?;
        if signup.starts_at != found.starts_at {
            return Err(Problem::OperationChanged);
        }
        if let Some(role) = &role
            && !roles(&change, found.number)?
                .iter()
                .any(|it| it.id == *role)
        {
            return Err(if gone_roles(&change, found.number)?.contains(role) {
                Problem::OperationChanged
            } else {
                Problem::BadRequest("This operation has no such role.")
            });
        }
        let old = kept_signup(&change, found.number, &by.id)?;
        if old.as_ref().is_some_and(|old| {
            (old.answer, &old.role, &old.ship, old.signed_for)
                == (answer, &role, &ship, found.starts_at)
        }) {
            return show(&change, id, &by, now);
        }
        self.operation_allowances.change(&by, now)?;
        let number = found.has_changed(&change)?;
        // Another ship, or saying that the new time is fine, keeps one's turn.
        let joined = old
            .filter(|old| old.answer == answer && old.role == role)
            .map_or(number, |old| old.joined);
        change.execute(
            "INSERT OR REPLACE INTO operation_signups
                 (operation, account, answer, role, ship, signed_for, joined)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                found.number,
                by.id,
                answer.name(),
                role,
                ship,
                found.starts_at,
                joined
            ],
        )?;
        let shown = show(&change, id, &by, now)?;
        change.commit()?;
        Ok(shown)
    }

    /// Take back one's own answer, or remove that of `account`.
    pub fn remove_signup(
        &mut self,
        by: &str,
        id: &str,
        account: &str,
        now: u64,
    ) -> Result<Operation, Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        let found = find(&change, id)?;
        let is_own = account == by.id;
        if !is_own {
            found.need_manager(&by)?;
        }
        found.need_open(now)?;
        if kept_signup(&change, found.number, account)?.is_none() {
            return show(&change, id, &by, now);
        }
        if !is_own {
            let title = &found.title;
            let event = Event::SignupRemoved { title };
            activity::record_by(&change, now, event, &by, Some(account))?;
        }
        self.operation_allowances.change(&by, now)?;
        change.execute(
            "DELETE FROM operation_signups WHERE operation = ?1 AND account = ?2",
            params![found.number, account],
        )?;
        found.has_changed(&change)?;
        let shown = show(&change, id, &by, now)?;
        change.commit()?;
        Ok(shown)
    }
}
