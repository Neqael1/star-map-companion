//! What the live connection needs to know from the database.

use std::collections::HashMap;

use super::{Database, names};
use crate::{problem::Problem, secrets::Hash};

impl Database {
    /// Whether others may see that this account is online.
    pub fn is_visible(&self, id: &str) -> Result<bool, Problem> {
        let query = "SELECT visible FROM accounts WHERE id = ?1";
        Ok(self.connection.query_row(query, [id], |row| row.get(0))?)
    }

    pub fn set_visible(&mut self, id: &str, visible: bool) -> Result<(), Problem> {
        let query = "UPDATE accounts SET visible = ?2 WHERE id = ?1";
        self.connection
            .execute(query, rusqlite::params![id, visible])?;
        Ok(())
    }

    /// The names of members by ID, as the list of members has them.
    pub fn shown_names(&self) -> Result<HashMap<String, String>, Problem> {
        Ok(names(&self.connection)?)
    }

    /// Whose sessions have just ended for a new password. Told only once.
    pub fn take_new_password(&mut self) -> Option<String> {
        self.new_password.take()
    }

    /// Those of `accounts` that have been deleted.
    pub fn without_account(&self, mut accounts: Vec<String>) -> Result<Vec<String>, Problem> {
        let mut query = self
            .connection
            .prepare("SELECT 1 FROM accounts WHERE id = ?1")?;
        let mut gone = Vec::new();
        for account in accounts.drain(..) {
            if !query.exists([&account])? {
                gone.push(account);
            }
        }
        Ok(gone)
    }

    /// Those of `sessions` that have been ended.
    pub fn ended(&self, sessions: Vec<Hash>) -> Result<Vec<Hash>, Problem> {
        let mut query = self
            .connection
            .prepare("SELECT 1 FROM sessions WHERE token_hash = ?1")?;
        let mut ended = Vec::new();
        for session in sessions {
            if !query.exists([session])? {
                ended.push(session);
            }
        }
        Ok(ended)
    }
}
