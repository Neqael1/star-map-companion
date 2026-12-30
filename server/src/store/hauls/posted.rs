//! What is in a haul: as an app posts it and, once `checked`, as it is kept.
//! Whatever else an app sends is left out.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::{problem::Problem, secrets, text::clean};

const PARTS: usize = 50;
const STOPS: usize = 12;
const CARGO: usize = 12;
/// There are seven sizes. A few more, in case one is listed twice.
const BOXES: usize = 12;
const BOX_SIZES: [u32; 7] = [1, 2, 4, 8, 16, 24, 32];
const MOST_BOXES: u32 = 10_000;
const MOST_SCU: u32 = 100_000;
const TITLE_LIMIT: usize = 100;
const NOTE_LIMIT: usize = 200;
const NAME_LIMIT: usize = 80;
const KEY_LIMIT: usize = 80;
const CONTRACT_LIMIT: usize = 100;
const DEFINITION_LIMIT: usize = 200;
/// Places named in a summary, for each direction.
const PLACES_SHOWN: usize = 6;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Place {
    id: String,
    name: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct Cargo {
    commodity: String,
    amount: Option<u32>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Boxes {
    size: u32,
    count: u32,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Stop {
    place: Place,
    #[serde(default)]
    cargo: Vec<Cargo>,
    #[serde(default)]
    boxes: Vec<Boxes>,
}

/// A stop, and whether the member who flies it is done there.
#[derive(Debug, Deserialize, Serialize)]
pub struct Marked {
    #[serde(flatten)]
    pub stop: Stop,
    #[serde(default)]
    pub done: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Contract {
    pub id: String,
    pub definition: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct NewPart {
    pub pickups: Vec<Marked>,
    pub deliveries: Vec<Marked>,
    /// Whether the poster flies it.
    #[serde(default)]
    pub mine: bool,
}

#[derive(Debug, Deserialize)]
pub struct NewHaul {
    pub key: String,
    pub title: String,
    pub note: Option<String>,
    pub contract: Option<Contract>,
    pub parts: Vec<NewPart>,
}

/// The text as others will see it, if it has 1 to `limit` characters.
fn fits(text: &str, limit: usize, problem: &'static str) -> Result<String, Problem> {
    let text = clean(text, usize::MAX);
    let has_room = (1..=limit).contains(&text.chars().count());
    has_room.then_some(text).ok_or(Problem::BadRequest(problem))
}

/// The same for text that may be missing.
fn fits_if_any(
    text: Option<String>,
    limit: usize,
    problem: &'static str,
) -> Result<Option<String>, Problem> {
    let text = text.map(|text| clean(&text, usize::MAX));
    let text = text.filter(|text| !text.is_empty());
    text.map(|text| fits(&text, limit, problem)).transpose()
}

fn require(is_so: bool, problem: &'static str) -> Result<(), Problem> {
    is_so.then_some(()).ok_or(Problem::BadRequest(problem))
}

impl Stop {
    fn check(&mut self) -> Result<(), Problem> {
        let id = &self.place.id;
        let is_plain = |byte: u8| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-');
        require(
            (1..=NAME_LIMIT).contains(&id.len()) && id.bytes().all(is_plain),
            "The server doesn't understand one of the places of this haul.",
        )?;
        let place = "The name of a place has 1 to 80 characters.";
        self.place.name = fits(&self.place.name, NAME_LIMIT, place)?;
        require(
            self.cargo.len() <= CARGO,
            "A stop has at most 12 kinds of cargo.",
        )?;
        for cargo in &mut self.cargo {
            let commodity = "The name of a cargo has 1 to 80 characters.";
            cargo.commodity = fits(&cargo.commodity, NAME_LIMIT, commodity)?;
            require(
                cargo
                    .amount
                    .is_none_or(|amount| (1..=MOST_SCU).contains(&amount)),
                "An amount of cargo is 1 to 100,000 SCU, or not known.",
            )?;
        }
        let is_box =
            |it: &Boxes| BOX_SIZES.contains(&it.size) && (1..=MOST_BOXES).contains(&it.count);
        require(
            self.boxes.len() <= BOXES && self.boxes.iter().all(is_box),
            "Boxes hold 1, 2, 4, 8, 16, 24 or 32 SCU, and there are 1 to 10,000 of each.",
        )
    }
}

impl NewHaul {
    pub fn checked(mut self) -> Result<Self, Problem> {
        require(
            (1..=KEY_LIMIT).contains(&self.key.len()) && secrets::is_url_safe(&self.key),
            "The server didn't understand this request.",
        )?;
        let title = "The title of a haul has 1 to 100 characters.";
        self.title = fits(&self.title, TITLE_LIMIT, title)?;
        let note = "A note has at most 200 characters.";
        self.note = fits_if_any(self.note, NOTE_LIMIT, note)?;
        let contract = "The server doesn't understand the contract of this haul.";
        if let Some(kept) = &mut self.contract {
            kept.id = fits(&kept.id, CONTRACT_LIMIT, contract)?;
            kept.definition = fits_if_any(kept.definition.take(), DEFINITION_LIMIT, contract)?;
        }
        require(
            (1..=PARTS).contains(&self.parts.len()),
            "A haul has 1 to 50 parts.",
        )?;
        for part in &mut self.parts {
            let (pickups, deliveries) = (part.pickups.len(), part.deliveries.len());
            require(
                pickups <= STOPS && deliveries <= STOPS,
                "A part has at most 12 pickups and 12 deliveries.",
            )?;
            require(
                pickups + deliveries > 0,
                "Each part needs a pickup or a delivery.",
            )?;
            for marked in part.pickups.iter_mut().chain(&mut part.deliveries) {
                marked.stop.check()?;
                // Nobody has flown what nobody has claimed.
                marked.done &= part.mine;
            }
        }
        Ok(self)
    }

    /// The cargo that is delivered in all, unless some of it isn't known.
    pub fn scu(&self) -> Option<u32> {
        let mut stops = self.parts.iter().flat_map(|part| &part.deliveries);
        let sum = stops.try_fold(0, |sum, Marked { stop, .. }| {
            // A stop without cargo is one the game told nothing about.
            let known = !stop.cargo.is_empty();
            let mut amounts = stop.cargo.iter().map(|cargo| cargo.amount);
            let here = amounts.try_fold(0, |sum, amount| Some(sum + amount?))?;
            known.then_some(sum + here)
        });
        sum.filter(|sum| *sum > 0)
    }

    pub fn origins(&self) -> Vec<&Place> {
        first_places(self.parts.iter().flat_map(|part| &part.pickups))
    }

    pub fn destinations(&self) -> Vec<&Place> {
        first_places(self.parts.iter().flat_map(|part| &part.deliveries))
    }
}

fn first_places<'a>(stops: impl Iterator<Item = &'a Marked>) -> Vec<&'a Place> {
    let mut seen = HashSet::new();
    let places = stops.map(|marked| &marked.stop.place);
    let places = places.filter(|place| seen.insert(&*place.id));
    places.take(PLACES_SHOWN).collect()
}
