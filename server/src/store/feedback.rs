//! What the server remembers of feedback reports: whose they are and how far
//! each one got, but nothing of what is in them.

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::{DAY, Database, begin, names, reader};
use crate::problem::Problem;

/// In a day of 24 hours, whenever that starts.
const EACH: u32 = 10;
const TOGETHER: u32 = 100;
const KEPT_DAYS: u64 = 30;

/// A report on its way.
pub struct Entry {
    pub id: String,
    /// Nobody's if the account was deleted meanwhile.
    pub account: Option<String>,
    /// The month it first came in, such as `2026-12`.
    pub month: String,
    /// A day before that, as GitHub wants it, in case a clock is wrong.
    pub since: String,
    /// When its issue may have been opened.
    pub issue_at: Option<u64>,
    /// Whether this is the first try.
    pub is_new: bool,
}

const ENTRY: &str = "SELECT id, account, strftime('%Y-%m', sent_at / 1000, 'unixepoch'),
     strftime('%Y-%m-%dT%H:%M:%SZ', sent_at / 1000 - 86400, 'unixepoch'), issue_at
     FROM feedback_reports";

fn entry(row: &Row) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: row.get(0)?,
        account: row.get(1)?,
        month: row.get(2)?,
        since: row.get(3)?,
        issue_at: row.get(4)?,
        is_new: false,
    })
}

/// Whether this account may send this report: `Some(done)` if it has before.
fn known(connection: &Connection, by: &str, id: &str, now: u64) -> Result<Option<bool>, Problem> {
    let query = "SELECT account, state = 'done' FROM feedback_reports WHERE id = ?1";
    let found = connection.query_row(query, [id], |row| {
        Ok((row.get::<_, Option<String>>(0)?, row.get::<_, bool>(1)?))
    });
    if let Some((account, done)) = found.optional()? {
        if account.as_deref() != Some(by) {
            return Err(Problem::BadRequest(
                "This report can't be sent. Write it again as a new one.",
            ));
        }
        return Ok(Some(done));
    }
    let day_ago = now.saturating_sub(DAY);
    let limits = [
        (
            "SELECT sent_at FROM feedback_reports WHERE account = ?1 AND sent_at > ?2
             ORDER BY sent_at DESC LIMIT 1 OFFSET ?3",
            EACH,
            "You have sent 10 reports in one day. Try again later, or save this one as a file.",
        ),
        (
            "SELECT sent_at FROM feedback_times WHERE ?1 IS NOT NULL AND sent_at > ?2
             ORDER BY sent_at DESC LIMIT 1 OFFSET ?3",
            TOGETHER,
            "This community has sent as many reports as it may in one day. Try again later, or \
             save this one as a file.",
        ),
    ];
    for (query, most, message) in limits {
        // There is room again a day after the oldest of those that fill it up.
        let oldest = connection.query_row(query, params![by, day_ago, most - 1], |row| {
            row.get::<_, u64>(0)
        });
        if let Some(oldest) = oldest.optional()? {
            let wait = (oldest + DAY).saturating_sub(now).div_ceil(1000);
            return Err(Problem::TooOften(message, wait.max(1)));
        }
    }
    Ok(None)
}

impl Database {
    /// Whether this report has already been passed on. An error if this account
    /// may not send it.
    pub fn is_report_done(&self, by: &str, id: &str, now: u64) -> Result<bool, Problem> {
        Ok(known(&self.connection, by, id, now)?.unwrap_or(false))
    }

    /// Note that a report is about to be passed on. Only a new one counts.
    /// Returns the name of who sends it too, as others see it.
    pub fn begin_report(
        &mut self,
        by: &str,
        id: &str,
        now: u64,
    ) -> Result<(Entry, String), Problem> {
        let change = begin(&mut self.connection)?;
        let by = reader(&change, by)?;
        let is_new = known(&change, &by.id, id, now)?.is_none();
        if is_new {
            change.execute("INSERT INTO feedback_times (sent_at) VALUES (?1)", [now])?;
        }
        change.execute(
            "INSERT INTO feedback_reports (id, account, sent_at, tried_at) VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT (id) DO UPDATE SET tried_at = ?3, state = 'open'",
            params![id, by.id, now],
        )?;
        let query = format!("{ENTRY} WHERE id = ?1");
        let entry = change.query_row(&query, [id], entry)?;
        let name = names(&change)?.remove(&by.id).unwrap_or(by.name);
        change.commit()?;
        Ok((Entry { is_new, ..entry }, name))
    }

    /// Note that the issue about a report is about to be opened.
    pub fn open_issue_for(&mut self, id: &str, now: u64) -> Result<(), Problem> {
        let query = "UPDATE feedback_reports SET issue_at = ?2 WHERE id = ?1";
        self.connection.execute(query, params![id, now])?;
        Ok(())
    }

    /// Nothing is left to do for a report, either because its issue is there or
    /// because nothing of it arrived.
    pub fn end_report(&mut self, id: &str, arrived: bool) -> Result<(), Problem> {
        let state = if arrived { "done" } else { "empty" };
        let change = begin(&mut self.connection)?;
        let query = "UPDATE feedback_reports SET state = ?2 WHERE id = ?1";
        change.execute(query, [id, state])?;
        // Nobody is left who could send it again.
        let query = "DELETE FROM feedback_reports WHERE id = ?1 AND account IS NULL";
        change.execute(query, [id])?;
        change.commit()?;
        Ok(())
    }

    /// Note that a stuck report is about to be tried again, so that it comes
    /// after all others if that fails.
    pub fn retry_report(&mut self, id: &str, now: u64) -> Result<(), Problem> {
        let query = "UPDATE feedback_reports SET tried_at = ?2 WHERE id = ?1";
        self.connection.execute(query, params![id, now])?;
        Ok(())
    }

    /// Reports that got stuck on their way and weren't tried again after `before`,
    /// the one that has waited longest first.
    pub fn stuck_reports(&self, before: u64) -> Result<Vec<Entry>, Problem> {
        let query = format!("{ENTRY} WHERE state = 'open' AND tried_at <= ?1 ORDER BY tried_at");
        let mut query = self.connection.prepare(&query)?;
        let found = query.query_map([before], entry)?;
        Ok(found.collect::<Result<_, _>>()?)
    }
}

/// Forget the reports of an account that is about to be deleted. Those still on
/// their way lose only their account, or nobody would learn of them.
pub fn forget_account(connection: &Connection, id: &str) -> rusqlite::Result<()> {
    let query = "DELETE FROM feedback_reports WHERE account = ?1 AND state <> 'open'";
    connection.execute(query, [id])?;
    Ok(())
}

pub fn tidy(connection: &Connection, now: u64) -> rusqlite::Result<()> {
    connection.execute(
        "DELETE FROM feedback_reports WHERE sent_at <= ?1",
        [now.saturating_sub(KEPT_DAYS * DAY)],
    )?;
    connection.execute(
        "DELETE FROM feedback_times WHERE sent_at <= ?1",
        [now.saturating_sub(DAY)],
    )?;
    Ok(())
}
