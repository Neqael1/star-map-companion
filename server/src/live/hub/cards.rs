//! What members of a party say about themselves by choosing it: a ship and how
//! they are doing. Nothing of it comes from the game. It belongs to their place
//! in the party, and goes with it.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::Hub;
use crate::{problem::Problem, text::clean};

const NAME_LIMIT: usize = 80;
const SLUG_LIMIT: usize = 64;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Ship {
    /// As the apps call it.
    id: String,
    name: String,
}

/// As an app sends it, once `checked`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Card {
    ship: Option<Ship>,
    /// Such as "need-help". Which there are is up to the apps.
    state: Option<String>,
}

/// As the party is shown it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ShownCard {
    #[serde(flatten)]
    card: Card,
    /// Since when `state` is like this, in Unix seconds.
    at: u64,
}

fn is_slug(text: &str) -> bool {
    let allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
    (1..=SLUG_LIMIT).contains(&text.len()) && text.bytes().all(allowed)
}

impl Card {
    /// Nothing if it says nothing.
    pub fn checked(self) -> Result<Option<Self>, Problem> {
        let ship = match self.ship {
            Some(Ship { id, name }) => {
                let name = clean(&name, usize::MAX);
                let is_right = is_slug(&id) && (1..=NAME_LIMIT).contains(&name.chars().count());
                let ship = is_right.then_some(Ship { id, name });
                Some(ship.ok_or(Problem::BadRequest(
                    "A ship has an ID, and a name of 1 to 80 characters.",
                ))?)
            }
            None => None,
        };
        if !self.state.as_deref().is_none_or(is_slug) {
            return Err(Problem::BadRequest(
                "How you are doing is one word of small letters, digits and dashes.",
            ));
        }
        let card = Self { ship, ..self };
        Ok((card.ship.is_some() || card.state.is_some()).then_some(card))
    }
}

impl Hub {
    /// Show this to the party of `account` from now on, which is `at` in Unix
    /// seconds. Only what changes something is told and counts. To take a card
    /// away is never refused, and can't be done more often than showing one.
    ///
    /// Like a status it needs no `settle`, and wakes only the party's streams.
    pub fn show_card(
        &mut self,
        account: &str,
        card: Option<Card>,
        at: u64,
        now: Instant,
    ) -> Result<(), Problem> {
        let number = self.own(account).map_err(|_| Problem::NoParty)?;
        let party = self.parties.get_mut(&number).ok_or(Problem::NoParty)?;
        let mut members = party.members.iter_mut();
        let member = members.find(|member| *member.id == *account);
        let shown = &mut member.ok_or(Problem::NoParty)?.card;
        if shown.as_ref().map(|shown| &shown.card) == card.as_ref() {
            return Ok(());
        }
        if card.is_some() {
            if let Some(wait) = self.cards.wait(account, now) {
                return Err(Problem::RateLimited(wait));
            }
            self.cards.take(account, now);
        }
        let before = shown.take();
        *shown = card.map(|card| {
            let same = before.filter(|before| before.card.state == card.state);
            let at = same.map_or(at, |before| before.at);
            Arc::new(ShownCard { card, at })
        });
        self.tell_party(number);
        Ok(())
    }
}
