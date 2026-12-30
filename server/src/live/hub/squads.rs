//! The squads of a party. They live and end with it.

use serde::Serialize;
use tokio::time::Instant;

use super::{Hub, Id, Party};
use crate::{problem::Problem, secrets, text};

const SQUADS: usize = 10;
const NAME_LIMIT: usize = 24;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Squad {
    pub(super) id: Id,
    pub(super) name: String,
    pub(super) lead: Option<Id>,
}

/// The name as it will be shown, if no squad but `own` looks the same.
fn check_name(name: &str, squads: &[Squad], own: Option<&str>) -> Result<String, Problem> {
    let name = text::clean(name, usize::MAX);
    let look = text::look(&name);
    if look.is_empty() || name.chars().count() > NAME_LIMIT {
        return Err(Problem::BadRequest(
            "The name of a squad has 1 to 24 characters.",
        ));
    }
    let taken = |squad: &Squad| Some(&*squad.id) != own && text::look(&squad.name) == look;
    if squads.iter().any(taken) {
        return Err(Problem::BadRequest(
            "There is already a squad with this name.",
        ));
    }
    Ok(name)
}

impl Party {
    /// Whoever isn't in a squad any more doesn't lead it either.
    pub(super) fn check_leads(&mut self) {
        for squad in &mut self.squads {
            let mut members = self.members.iter();
            let is_in = |lead: &Id| {
                members.any(|member| member.id == *lead && member.squad.as_ref() == Some(&squad.id))
            };
            squad.lead = squad.lead.take().filter(is_in);
        }
    }

    fn squad(&self, id: &str) -> Result<usize, Problem> {
        let mut squads = self.squads.iter();
        let found = squads.position(|squad| *squad.id == *id);
        found.ok_or(Problem::NotFound)
    }
}

impl Hub {
    /// Do `work`, one of the changes below, for `by`. What changes nothing is
    /// told to nobody, and so doesn't count.
    pub fn change_squads(
        &mut self,
        by: &str,
        now: Instant,
        work: impl FnOnce(&mut Self, &str) -> Result<(), Problem>,
    ) -> Result<(), Problem> {
        let before = self.party(by)?;
        if let Some(wait) = self.squad_changes.wait(by, now) {
            return Err(Problem::TooOften(
                "You have changed squads very often. Wait a few seconds and try again.",
                wait,
            ));
        }
        work(self, by)?;
        if self.party(by)? != before {
            self.squad_changes.take(by, now);
        }
        Ok(())
    }

    pub fn make_squad(&mut self, by: &str, name: &str) -> Result<(), Problem> {
        let party = self.led_by(by)?;
        if party.squads.len() >= SQUADS {
            return Err(Problem::BadRequest("There can be at most 10 squads."));
        }
        let name = check_name(name, &party.squads, None)?;
        party.squads.push(Squad {
            // Not a number of ours: those tell how much goes on elsewhere.
            id: secrets::public_id().into(),
            name,
            lead: None,
        });
        Ok(())
    }

    /// Change what is given, all of it or nothing.
    pub fn change_squad(
        &mut self,
        by: &str,
        id: &str,
        name: Option<&str>,
        lead: Option<Option<&str>>,
    ) -> Result<(), Problem> {
        let party = self.led_by(by)?;
        let at = party.squad(id)?;
        let name = name.map(|name| check_name(name, &party.squads, Some(id)));
        let name = name.transpose()?;
        let lead = match lead {
            Some(Some(lead)) => {
                let mut members = party.members.iter();
                let is_lead = members.find(|member| {
                    *member.id == *lead && member.squad.as_ref() == Some(&party.squads[at].id)
                });
                // The same for everybody else, whether or not there is such an
                // account.
                let lead = is_lead.ok_or(Problem::BadRequest(
                    "Only somebody who is in the squad can lead it.",
                ))?;
                Some(Some(lead.id.clone()))
            }
            Some(None) => Some(None),
            None => None,
        };
        let squad = &mut party.squads[at];
        if let Some(name) = name {
            squad.name = name;
        }
        if let Some(lead) = lead {
            squad.lead = lead;
        }
        Ok(())
    }

    /// Its members stay in the party.
    pub fn delete_squad(&mut self, by: &str, id: &str) -> Result<(), Problem> {
        let party = self.led_by(by)?;
        let squad = party.squad(id)?;
        let squad = party.squads.remove(squad);
        for member in &mut party.members {
            member.squad = member.squad.take().filter(|it| *it != squad.id);
        }
        Ok(())
    }

    /// Put a member into a squad, or into none. Everybody may do that for
    /// themselves, and the leader for all.
    pub fn put_in_squad(&mut self, by: &str, id: &str, squad: Option<&str>) -> Result<(), Problem> {
        let party = if by == id {
            let number = self.own(by)?;
            self.parties.get_mut(&number).ok_or(Problem::NotFound)?
        } else {
            self.led_by(by)?
        };
        let squad = match squad {
            Some(squad) => Some(party.squads[party.squad(squad)?].id.clone()),
            None => None,
        };
        let mut members = party.members.iter_mut();
        let member = members.find(|member| *member.id == *id);
        member.ok_or(Problem::NotFound)?.squad = squad;
        party.check_leads();
        Ok(())
    }
}
