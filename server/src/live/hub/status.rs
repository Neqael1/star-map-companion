//! What a member shares with their party: the ship they control and the place
//! they are at. It belongs to the device that sent it, and goes with it.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::{Hub, Member};
use crate::{problem::Problem, secrets::Hash, text::clean};

const TEXT_LIMIT: usize = 80;
/// Names of places, from a whole system down to a landing zone.
const PLACES: usize = 8;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Ship {
    name: String,
    class: String,
}

/// As an app sends it and, once `checked`, as the party is shown it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Status {
    ship: Option<Ship>,
    /// The outermost comes first.
    place: Vec<String>,
}

impl Status {
    pub fn checked(self) -> Result<Self, Problem> {
        let fits = |text: String| {
            let text = clean(&text, usize::MAX);
            let is_short = text.chars().count() <= TEXT_LIMIT;
            is_short.then_some(text).ok_or(Problem::BadRequest(
                "The names of a ship and of places have at most 80 characters.",
            ))
        };
        let ship = match self.ship {
            Some(Ship { name, class }) => Some(Ship {
                name: fits(name)?,
                class: fits(class)?,
            }),
            None => None,
        };
        let place: Result<Vec<_>, _> = self.place.into_iter().map(fits).collect();
        let mut place = place?;
        place.retain(|name| !name.is_empty());
        if place.len() > PLACES {
            return Err(Problem::BadRequest("A place has at most 8 names."));
        }
        Ok(Self {
            ship: ship.filter(|ship| !(ship.name.is_empty() && ship.class.is_empty())),
            place,
        })
    }
}

impl Member {
    /// At most one of the devices has one.
    pub(super) fn status(&self) -> Option<&Arc<Status>> {
        self.devices
            .iter()
            .find_map(|device| device.status.as_ref())
    }
}

impl Hub {
    /// Show the party of `account` what the app with this session sent. It
    /// replaces what another device of theirs has shared.
    ///
    /// Unlike every other change this needs no `settle` and tells only the
    /// streams of the party: it comes so often that waking all the others for
    /// nothing would add up.
    pub fn share(
        &mut self,
        account: &str,
        session: &Hash,
        status: Status,
        now: Instant,
    ) -> Result<(), Problem> {
        let number = self.own(account)?;
        let member = self.members.get_mut(account).ok_or(Problem::NotFound)?;
        // Without a stream there would be nothing whose end could end it.
        let sender = member.devices.iter().position(|device| {
            !device.web && device.session == Some(*session) && !device.streams.is_empty()
        });
        let sender = sender.ok_or(Problem::BadRequest(
            "Your app has no live connection, so it can't share anything with your party.",
        ))?;
        if let Some(wait) = self.statuses.wait(account, now) {
            return Err(Problem::RateLimited(wait));
        }
        self.statuses.take(account, now);
        let has_changed = member.status().is_none_or(|before| **before != status);
        member.forget_status();
        member.devices[sender].status = Some(Arc::new(status));
        if has_changed {
            self.tell_party(number);
        }
        Ok(())
    }

    /// Nothing is shared from this device any more. Never refused, and without
    /// effect on what another device of the same account shares.
    pub fn stop_sharing(&mut self, account: &str, session: &Hash) {
        let Some(member) = self.members.get_mut(account) else {
            return;
        };
        let mut devices = member.devices.iter_mut();
        let sender = devices.find(|device| device.session == Some(*session));
        let was_shared = sender.and_then(|device| device.status.take()).is_some();
        if let Some(number) = member.party.filter(|_| was_shared) {
            self.tell_party(number);
        }
    }

    /// Wake the streams of this party's members, and no others.
    pub(super) fn tell_party(&self, number: u64) {
        let members = self.parties.get(&number).into_iter();
        let members = members.flat_map(|party| &party.members);
        let members = members.filter_map(|member| self.members.get(&member.id));
        for device in members.flat_map(|member| &member.devices) {
            for stream in &device.streams {
                stream.news.notify_one();
            }
        }
    }
}
