//! What is in an operation: as it is sent and, once `checked`, as it is kept.
//! Whatever else is sent is left out.

use std::collections::HashSet;

use serde::Deserialize;

use crate::{
    problem::Problem,
    secrets,
    text::{clean, clean_lines, look},
};

const ROLES: usize = 12;
const MOST_PLACES: u32 = 100;
const TITLE_LIMIT: usize = 100;
const PLACE_LIMIT: usize = 100;
const DESCRIPTION_LIMIT: usize = 2000;
const ROLE_LIMIT: usize = 40;
const SHIP_LIMIT: usize = 80;
const KEY_LIMIT: usize = 80;
/// In minutes.
const SHORTEST: u32 = 15;
const LONGEST: u32 = 24 * 60;

#[derive(Clone, Debug, Deserialize)]
pub struct Role {
    /// Which of the roles it was, when an operation is changed.
    pub id: Option<String>,
    pub name: String,
    /// Without a limit if there are none.
    pub places: Option<u32>,
}

/// All that whoever plans an operation says about it.
#[derive(Debug, Deserialize)]
pub struct Plan {
    pub title: String,
    pub description: Option<String>,
    pub place: Option<String>,
    pub starts_at: u64,
    pub minutes: u32,
    pub roles: Vec<Role>,
}

#[derive(Debug, Deserialize)]
pub struct NewOperation {
    pub key: String,
    #[serde(flatten)]
    pub plan: Plan,
}

#[derive(Debug, Deserialize)]
pub struct Edit {
    /// The one that was looked at.
    pub version: u64,
    #[serde(flatten)]
    pub plan: Plan,
}

fn require(is_so: bool, problem: &'static str) -> Result<(), Problem> {
    is_so.then_some(()).ok_or(Problem::BadRequest(problem))
}

/// The text as others will see it, if it has 1 to `limit` characters.
fn fits(text: &str, limit: usize, problem: &'static str) -> Result<String, Problem> {
    let text = clean(text, usize::MAX);
    let has_room = (1..=limit).contains(&text.chars().count());
    require(has_room && !look(&text).is_empty(), problem)?;
    Ok(text)
}

/// The same for text that may be missing.
fn fits_if_any(
    text: Option<String>,
    limit: usize,
    problem: &'static str,
) -> Result<Option<String>, Problem> {
    let text = text.map(|text| clean(&text, usize::MAX));
    let text = text.filter(|text| !look(text).is_empty());
    text.map(|text| fits(&text, limit, problem)).transpose()
}

/// What a member flies, if they say.
pub fn ship(ship: Option<String>) -> Result<Option<String>, Problem> {
    let problem = "The name of a ship has at most 80 characters.";
    fits_if_any(ship, SHIP_LIMIT, problem)
}

impl Plan {
    /// Whether the time is right depends on what the operation was before, so
    /// that is for whoever saves it.
    pub fn checked(mut self) -> Result<Self, Problem> {
        let title = "The title of an operation has 1 to 100 characters.";
        self.title = fits(&self.title, TITLE_LIMIT, title)?;
        let description = self.description.map(|text| {
            let text = clean_lines(&text).replace('\t', " ");
            text.trim().to_owned()
        });
        self.description = description.filter(|text| !look(text).is_empty());
        require(
            self.description
                .as_ref()
                .is_none_or(|text| text.chars().count() <= DESCRIPTION_LIMIT),
            "A description has at most 2000 characters.",
        )?;
        let place = "The name of a place has at most 100 characters.";
        self.place = fits_if_any(self.place, PLACE_LIMIT, place)?;
        require(
            (SHORTEST..=LONGEST).contains(&self.minutes),
            "An operation lasts from 15 minutes to 24 hours.",
        )?;
        require(
            (1..=ROLES).contains(&self.roles.len()),
            "An operation has 1 to 12 roles.",
        )?;
        let mut names = HashSet::new();
        for role in &mut self.roles {
            let name = "The name of a role has 1 to 40 characters.";
            role.name = fits(&role.name, ROLE_LIMIT, name)?;
            require(
                names.insert(look(&role.name)),
                "Two roles can't have the same name.",
            )?;
            require(
                role.places
                    .is_none_or(|places| (1..=MOST_PLACES).contains(&places)),
                "A role has 1 to 100 places, or no limit.",
            )?;
        }
        Ok(self)
    }
}

impl NewOperation {
    pub fn checked(mut self) -> Result<Self, Problem> {
        require(
            (1..=KEY_LIMIT).contains(&self.key.len()) && secrets::is_url_safe(&self.key),
            "The server didn't understand this request.",
        )?;
        self.plan = self.plan.checked()?;
        Ok(self)
    }
}
