//! What the game says about a member and what they fly, for their party. Like a
//! status it belongs to the device that sent it, and goes with it. It changes so
//! often that it is told apart from everything else, and is only shown for as long
//! as word of it keeps coming.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::{Hub, Id, Member, State};
use crate::{problem::Problem, secrets::Hash, text::clean};

const TEXT_LIMIT: usize = 80;
/// Without a word for this long it isn't known any more how somebody is doing.
/// An app says so every five seconds even if nothing has changed. If one of its
/// requests is lost, it can take 13 seconds until the next. Shorter than `GRACE`,
/// so nothing is left when a device is gone.
pub const STALE: Duration = Duration::from_secs(20);

/// A whole number up to `MOST`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "u32")]
struct Whole<const MOST: u32>(u32);

impl<const MOST: u32> TryFrom<u32> for Whole<MOST> {
    type Error = &'static str;

    fn try_from(number: u32) -> Result<Self, Self::Error> {
        let fits = (number <= MOST).then_some(Self(number));
        fits.ok_or("a number is too large")
    }
}

type Percent = Whole<100>;
type Count = Whole<9_999>;
/// As long as a day.
type Seconds = Whole<86_400>;

/// A name with at least so many characters once it is clean.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "String")]
struct Text<const LEAST: usize>(String);

impl<const LEAST: usize> TryFrom<String> for Text<LEAST> {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let text = clean(&text, usize::MAX);
        let fits = (LEAST..=TEXT_LIMIT).contains(&text.chars().count());
        fits.then_some(Self(text)).ok_or("a name doesn't fit")
    }
}

/// All around, or front and back, or front, back, left and right.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "Vec<Percent>")]
struct Faces(Vec<Percent>);

impl TryFrom<Vec<Percent>> for Faces {
    type Error = &'static str;

    fn try_from(faces: Vec<Percent>) -> Result<Self, Self::Error> {
        let fits = matches!(faces.len(), 1 | 2 | 4).then_some(Self(faces));
        fits.ok_or("shields have 1, 2 or 4 sides")
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Ship,
    Ground,
    Hover,
    Boat,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
enum Warning {
    Missile,
    Hit,
    Proximity,
    Power,
    Weapons,
    Thrusters,
    Shields,
    Cooling,
    Quantum,
    Radar,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Nav,
    Scm,
    Stealth,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Travel {
    Off,
    Idle,
    Aligning,
    Traveling,
    Cooldown,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Condition {
    Up,
    Downed,
    Dead,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Seat {
    Pilot,
    Gunner,
    Crew,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Shields {
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<Percent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    faces: Option<Faces>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Weapons {
    ready: Count,
    total: Count,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Quantum {
    state: Travel,
    #[serde(skip_serializing_if = "Option::is_none")]
    destination: Option<Text<1>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    eta: Option<Seconds>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Vehicle {
    name: Text<1>,
    class: Text<0>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<Kind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    health: Option<Percent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shields: Option<Shields>,
    #[serde(skip_serializing_if = "Option::is_none")]
    warnings: Option<BTreeSet<Warning>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    decoys: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    noise: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    weapons: Option<Weapons>,
    #[serde(skip_serializing_if = "Option::is_none")]
    landed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<Mode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quantum: Option<Quantum>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Player {
    #[serde(skip_serializing_if = "Option::is_none")]
    health: Option<Percent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    oxygen: Option<Percent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hunger: Option<Percent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thirst: Option<Percent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    condition: Option<Condition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seat: Option<Seat>,
}

/// As an app sends it and the party is shown it. What isn't as agreed can't be
/// read. What the game doesn't say is left out, never zero.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Vitals {
    #[serde(skip_serializing_if = "Option::is_none")]
    vehicle: Option<Vehicle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    player: Option<Player>,
}

/// What a device sent last.
pub(super) struct Latest {
    vitals: Arc<Vitals>,
    /// When it last said so, also if that was nothing new.
    heard: Instant,
}

impl Latest {
    /// When it is too old to go on looking live.
    pub(super) fn stale_at(&self) -> Instant {
        self.heard + STALE
    }
}

/// A line of a stream that tells only this.
#[derive(Serialize)]
pub struct News {
    #[serde(rename = "type")]
    kind: &'static str,
    members: BTreeMap<Id, Option<Arc<Vitals>>>,
}

impl News {
    /// Whether somebody is to be seen no longer.
    pub fn takes_back(&self) -> bool {
        self.members.values().any(Option::is_none)
    }
}

/// Whom a reader knows to be in their party, from the last state they were told.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    party: Option<u64>,
    members: Vec<Id>,
}

impl State {
    pub fn known(&self) -> Known {
        let party = self.party.as_ref();
        let members = party.iter().flat_map(|party| &party.members);
        Known {
            party: party.map(|party| party.number),
            members: members.map(|member| member.id.clone()).collect(),
        }
    }
}

/// What a reader was told last.
#[derive(Default)]
pub struct ToldVitals {
    party: Option<u64>,
    members: HashMap<Id, Arc<Vitals>>,
}

impl ToldVitals {
    pub fn add(&mut self, news: &News, known: &Known) {
        self.party = known.party;
        for (id, vitals) in &news.members {
            match vitals {
                Some(vitals) => self.members.insert(id.clone(), vitals.clone()),
                None => self.members.remove(id),
            };
        }
    }
}

impl Member {
    fn vitals(&self) -> Option<&Arc<Vitals>> {
        let mut latest = self.devices.iter().filter_map(|it| it.vitals.as_ref());
        latest.next().map(|latest| &latest.vitals)
    }

    pub(super) fn forget_vitals(&mut self) {
        for device in &mut self.devices {
            device.vitals = None;
        }
    }
}

impl Hub {
    /// The account of the app with this session, while it has a stream.
    fn connected(&self, session: &Hash) -> Option<Id> {
        let has_it = |member: &Member| {
            let mut devices = member.devices.iter();
            devices.any(|it| !it.web && it.session == Some(*session) && !it.streams.is_empty())
        };
        let mut members = self.members.iter();
        let found = members.find(|(_, member)| has_it(member));
        found.map(|(id, _)| id.clone())
    }

    /// Whether the app with this session has a stream, which only opens for one
    /// that is signed in and ends with that.
    pub fn is_connected(&self, session: &Hash) -> bool {
        self.connected(session).is_some()
    }

    /// Show the party what the app with this session sent, or nothing from it
    /// any more, which is never refused. Nor is the same as before, which only
    /// says that it is still so. Otherwise the same as with a status.
    ///
    /// Returns whether `next` may be sooner now.
    pub fn share_vitals(
        &mut self,
        session: &Hash,
        vitals: Option<Vitals>,
        now: Instant,
    ) -> Result<bool, Problem> {
        let Some(vitals) = vitals else {
            for member in self.members.values_mut() {
                let mut devices = member.devices.iter_mut();
                let sender = devices.find(|device| device.session == Some(*session));
                let Some(sender) = sender else { continue };
                let was_shared = sender.vitals.take().is_some();
                if let Some(number) = member.party.filter(|_| was_shared) {
                    self.tell_vitals(number);
                }
                break;
            }
            return Ok(false);
        };
        let account = self.connected(session).ok_or(Problem::BadRequest(
            "Your app has no live connection, so it can't share anything with your party.",
        ))?;
        let number = self.own(&account).map_err(|_| Problem::NoParty)?;
        let member = self.members.get_mut(&account).ok_or(Problem::NotFound)?;
        let mut latest = member.devices.iter_mut();
        let latest = latest.find(|device| device.session == Some(*session));
        let latest = latest.and_then(|device| device.vitals.as_mut());
        if let Some(latest) = latest.filter(|latest| *latest.vitals == vitals) {
            latest.heard = now;
            return Ok(false);
        }
        if let Some(wait) = self.vitals.wait(&account, now) {
            return Err(Problem::RateLimited(wait));
        }
        self.vitals.take(&account, now);
        let member = self.members.get_mut(&account).ok_or(Problem::NotFound)?;
        member.forget_vitals();
        let mut devices = member.devices.iter_mut();
        if let Some(sender) = devices.find(|device| device.session == Some(*session)) {
            sender.vitals = Some(Latest {
                vitals: Arc::new(vitals),
                heard: now,
            });
        }
        // The streams see for themselves whether it is anything new.
        self.tell_vitals(number);
        Ok(true)
    }

    /// Wake what tells the members of this party of it, and nothing else.
    fn tell_vitals(&self, number: u64) {
        for stream in self.streams_of(number) {
            stream.vitals.notify_one();
        }
    }

    /// What has changed for `account` since they were `told`: everything after a
    /// change of party. Only about whom they already `known` to be in it.
    pub fn vitals_for(&self, account: &str, told: &ToldVitals, known: &Known) -> Option<News> {
        let number = self.own(account).ok()?;
        if known.party != Some(number) {
            return None;
        }
        let party = self.parties.get(&number)?;
        let is_new = told.party != Some(number);
        let ids = party.members.iter().map(|member| &member.id);
        let shown: HashMap<_, _> = ids
            .filter_map(|id| Some((id, self.members.get(id)?.vitals()?)))
            .collect();
        let gone = told.members.keys().filter(|id| !shown.contains_key(id));
        let gone = gone.map(|id| (id.clone(), None));
        let changed = shown.iter().filter(|(id, vitals)| {
            known.members.contains(id) && (is_new || told.members.get(**id) != Some(**vitals))
        });
        let changed = changed.map(|(id, vitals)| ((*id).clone(), Some((*vitals).clone())));
        let members: BTreeMap<_, _> = gone.chain(changed).collect();
        (!members.is_empty()).then_some(News {
            kind: "vitals",
            members,
        })
    }

    /// How many streams the party of `account` has that are told of this.
    pub fn readers(&self, account: &str) -> usize {
        let number = self.own(account).ok();
        let streams = number.into_iter().flat_map(|it| self.streams_of(it));
        // Browsers aren't told.
        streams.filter(|stream| stream.heard.is_some()).count()
    }
}
