//! The hauls that a party is for. That lives and ends with the party, and is
//! over as soon as the haul is closed. Whom a haul concerns is told from the
//! database, whenever that may have changed.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::{Hub, Id, Party, Who};
use crate::problem::Problem;

/// For one party. Nobody can have posted more that are open.
const HAULS: usize = 10;

/// A haul that has a party.
pub(super) struct ForHaul {
    pub(super) id: Id,
    /// Whoever posted it or has a part of it. They are told of the party, also
    /// while they aren't in it.
    concerns: HashSet<String>,
}

/// All that is told of a haul's party to those who aren't in it: that it is
/// there, and how many are. Never who.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HaulParty {
    pub(super) haul: Id,
    pub(super) members: usize,
}

/// What a player agreed to. Their app may have been a moment behind.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Expected {
    /// The haul has no party yet.
    Start,
    /// It has one.
    Join,
}

impl Party {
    fn is_for(&self, haul: &str) -> bool {
        self.hauls.iter().any(|it| *it.id == *haul)
    }
}

impl Hub {
    /// Enter the party of this haul, and leave the one before. If it has none,
    /// it gets the one that `who` leads, or else a new one.
    ///
    /// `concerns` is read in the same step, and `who` is one of them. If it isn't
    /// as `expected`, nothing changes: somebody who meant to bring their party
    /// along must not be taken out of it.
    pub fn enter_for_haul(
        &mut self,
        who: &Who,
        name: String,
        haul: &str,
        concerns: HashSet<String>,
        expected: Option<Expected>,
        now: Instant,
    ) -> Result<(), Problem> {
        let account = &who.account;
        let mut parties = self.parties.iter();
        let found = parties.find(|(_, party)| party.is_for(haul));
        let found = found.map(|(&number, party)| (number, party.removed.contains(account)));
        // Pressed twice, or the answer was lost.
        if found.is_some_and(|(number, _)| self.own(account) == Ok(number)) {
            return Ok(());
        }
        if let Some((_, true)) = found {
            return Err(Problem::NotAllowed(
                "The leader of this haul's party has removed you from it. You need its new code \
                 to get back in.",
            ));
        }
        let is = if found.is_some() {
            Expected::Join
        } else {
            Expected::Start
        };
        if expected.is_some_and(|expected| expected != is) {
            return Err(Problem::PartyChanged);
        }
        if let Some(wait) = self.haul_parties.wait(account, now) {
            return Err(Problem::RateLimited(wait));
        }
        if let Some((number, _)) = found {
            self.enter(who, name, number, now)?;
        } else {
            if self.led_by(account).is_err() {
                self.make(who, name, now)?;
            }
            let party = self.led_by(account)?;
            if party.hauls.len() >= HAULS {
                return Err(Problem::NotAllowed(
                    "Your party is already for 10 hauls. Leave it first to start another one.",
                ));
            }
            party.hauls.push(ForHaul {
                id: haul.into(),
                concerns,
            });
        }
        self.haul_parties.take(account, now);
        Ok(())
    }

    /// The hauls that have a party.
    pub fn hauls_with_party(&self) -> Vec<Id> {
        let hauls = self.parties.values().flat_map(|party| &party.hauls);
        hauls.map(|haul| haul.id.clone()).collect()
    }

    /// Changes of hauls have reached `revision`, and whom those of
    /// `hauls_with_party` concern now is in `concerns`, without those that are
    /// closed or gone. Their parties stay, but not as theirs.
    ///
    /// Both in one step, and like a status without `settle`: whoever isn't
    /// concerned may learn nothing from it but the number.
    pub fn tell_hauls(&mut self, revision: u64, mut concerns: HashMap<Id, HashSet<String>>) {
        // It never goes back.
        self.hauls = self.hauls.max(revision);
        for party in self.parties.values_mut() {
            party.hauls.retain_mut(|haul| {
                let now = concerns.remove(&haul.id);
                now.map(|now| haul.concerns = now).is_some()
            });
        }
    }

    /// The parties of the hauls that concern `account`.
    pub(super) fn haul_parties(&self, account: &str) -> Vec<HaulParty> {
        let parties = self.parties.values();
        let mut shown: Vec<_> = parties
            .flat_map(|party| {
                let hauls = party.hauls.iter();
                let theirs = hauls.filter(|haul| haul.concerns.contains(account));
                theirs.map(|haul| HaulParty {
                    haul: haul.id.clone(),
                    members: party.members.len(),
                })
            })
            .collect();
        // The same each time, and it tells nothing about the parties.
        shown.sort_unstable_by(|one, other| one.haul.cmp(&other.haul));
        shown
    }
}
