//! Who is online and who is in which party. Nothing here waits or reads the
//! clock: every step is told what time it is.

mod cards;
mod hauls;
mod squads;
mod status;
mod vitals;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    convert::Infallible,
    sync::Arc,
    time::Duration,
};

use serde::Serialize;
use tokio::{
    sync::{Notify, oneshot},
    time::Instant,
};

pub use self::{
    cards::Card,
    hauls::Expected,
    status::Status,
    vitals::{Known, ToldVitals, Vitals},
};
use self::{
    cards::ShownCard,
    hauls::{ForHaul, HaulParty},
    squads::Squad,
    vitals::Latest,
};
use crate::{
    live::SHARED_TELEMETRY,
    problem::Problem,
    secrets::Hash,
    store::{new_code, read_code},
};

/// Of one account. More only cost memory, so the oldest is closed then.
pub const STREAMS_EACH: usize = 4;
/// How long somebody stays online without a stream, so that a new connection
/// after a broken one doesn't show.
pub const GRACE: Duration = Duration::from_secs(30);
/// An app says every minute that it is still there. Without a word for this long
/// its PC is off or asleep, even if the reverse proxy keeps the stream open.
pub const SILENCE: Duration = Duration::from_secs(150);
/// How long somebody stays in a party after going offline.
pub const PARTY_PATIENCE: Duration = Duration::from_secs(15 * 60);
pub const PARTY_SIZE: usize = 50;
const CODE_LENGTH: usize = 6;
/// Wrong codes an account may try at once, and how fast that comes back. There
/// are a billion codes, so this is no way to find a party.
type Guesses = Allowance<10, 60>;
/// How often a member may stop appearing offline. Everybody who is online is
/// told of it, so this must not go on and on.
type Shows = Allowance<5, 60>;
/// How often a member may tell their party of another ship or place.
type Statuses = Allowance<10, 3>;
/// How often somebody may change squads. To make ten, name who leads each and
/// sort fifty members takes 70, so there is room to change one's mind. Whoever
/// goes on and on is slowed down to what the streams of a party hardly notice.
type SquadChanges = Allowance<120, 5>;
/// How often a member may start or enter the party of a haul. Whoever the haul
/// concerns is told each time, also outside of the party.
type HaulParties = Allowance<10, 10>;
/// How often a member may show their party another card.
type Cards = Allowance<20, 2>;
/// How often an app may say how its player is doing. Some more at once, because
/// not every request takes the same time to get here.
type VitalsSent = Allowance<10, 1>;

type Id = Arc<str>;

/// Whose request something is.
#[derive(Clone)]
pub struct Who {
    pub account: Id,
    pub session: Hash,
    /// A browser only watches.
    pub web: bool,
    pub visible: bool,
}

/// A stream that has been opened. It is over when `ended` says so.
pub struct Opened {
    pub number: u64,
    pub ended: oneshot::Receiver<Infallible>,
    /// Told when only the reader's party has something new.
    pub news: Arc<Notify>,
    /// Told when there is something new about how somebody in it is doing.
    pub vitals: Arc<Notify>,
}

struct Stream {
    number: u64,
    /// When its app last said that it is there. Browsers aren't asked to.
    heard: Option<Instant>,
    news: Arc<Notify>,
    vitals: Arc<Notify>,
    /// Dropped to end the stream.
    _open: oneshot::Sender<Infallible>,
}

/// One session: an app that is signed in, or a browser.
struct Device {
    /// Nothing once the session has ended for a new password.
    session: Option<Hash>,
    web: bool,
    streams: Vec<Stream>,
    /// After its last stream closed.
    online_until: Option<Instant>,
    /// What it shares with the party.
    status: Option<Arc<Status>>,
    /// How its player is doing, for the party too.
    vitals: Option<Latest>,
}

impl Device {
    /// When it counts as gone, if it has no stream.
    fn gone_at(&self) -> Option<Instant> {
        self.online_until.filter(|_| self.streams.is_empty())
    }
}

/// What each account may do `MOST` times at once. One time comes back every
/// `SECONDS`.
#[derive(Default)]
struct Allowance<const MOST: u32, const SECONDS: u64> {
    /// What is left, as of when. Only of those who don't have all of it.
    left: HashMap<Id, (f64, Instant)>,
}

impl<const MOST: u32, const SECONDS: u64> Allowance<MOST, SECONDS> {
    fn left(&self, account: &str, now: Instant) -> f64 {
        let most = f64::from(MOST);
        self.left.get(account).map_or(most, |(left, at)| {
            let passed = now.saturating_duration_since(*at).as_secs_f64();
            (left + passed / SECONDS as f64).min(most)
        })
    }

    /// How many seconds to wait, if there is nothing left.
    fn wait(&self, account: &str, now: Instant) -> Option<u64> {
        let missing = 1.0 - self.left(account, now);
        (missing > 0.0).then(|| (missing * SECONDS as f64).ceil().max(1.0) as u64)
    }

    fn take(&mut self, account: &str, now: Instant) {
        let left = self.left(account, now) - 1.0;
        self.left.insert(account.into(), (left, now));
    }

    fn settle(&mut self, now: Instant) {
        let full = |id: &Id| self.left(id, now) >= f64::from(MOST);
        let full: Vec<_> = self.left.keys().filter(|id| full(id)).cloned().collect();
        for id in full {
            self.left.remove(&id);
        }
    }
}

#[derive(Default)]
struct Member {
    visible: bool,
    party: Option<u64>,
    devices: Vec<Device>,
    /// `None` while online.
    offline_since: Option<Instant>,
}

impl Member {
    /// When this member goes offline, unless a stream is open. In the past for
    /// one who is offline.
    fn online_until(&self) -> Option<Instant> {
        let apps = self.devices.iter().filter(|device| !device.web);
        apps.filter_map(|device| device.online_until).max()
    }

    fn is_connected(&self) -> bool {
        let mut apps = self.devices.iter().filter(|device| !device.web);
        apps.any(|device| !device.streams.is_empty())
    }

    fn is_online(&self, now: Instant) -> bool {
        self.is_connected() || self.online_until().is_some_and(|until| until > now)
    }

    fn device(&mut self, who: &Who) -> &mut Device {
        let known = |device: &Device| device.session == Some(who.session);
        let at = self.devices.iter().position(known).unwrap_or_else(|| {
            self.devices.push(Device {
                session: Some(who.session),
                web: who.web,
                streams: Vec::new(),
                online_until: None,
                status: None,
                vitals: None,
            });
            self.devices.len() - 1
        });
        &mut self.devices[at]
    }

    /// Its streams from which there has been no word for too long.
    fn silent(&self, now: Instant) -> Vec<u64> {
        let streams = self.devices.iter().flat_map(|device| &device.streams);
        let silent = streams.filter(|it| it.heard.is_some_and(|at| at + SILENCE <= now));
        silent.map(|stream| stream.number).collect()
    }

    /// Close one stream, if it is still open.
    fn close(&mut self, number: u64, now: Instant) {
        self.devices.retain_mut(|device| {
            let before = device.streams.len();
            device.streams.retain(|stream| stream.number != number);
            let was_last = device.streams.is_empty() && before > 0;
            if was_last {
                device.online_until = Some(now + GRACE);
            }
            !(was_last && device.web)
        });
    }

    fn forget_status(&mut self) {
        for device in &mut self.devices {
            device.status = None;
        }
    }
}

struct InParty {
    id: Id,
    name: String,
    squad: Option<Id>,
    card: Option<Arc<ShownCard>>,
}

impl InParty {
    fn new(id: Id, name: String) -> Self {
        Self {
            id,
            name,
            squad: None,
            card: None,
        }
    }
}

struct Party {
    number: u64,
    code: String,
    leader: Id,
    /// The one who has been there longest comes first.
    members: Vec<InParty>,
    /// In the order they were made.
    squads: Vec<Squad>,
    /// In the order it became theirs. A haul has one party at most.
    hauls: Vec<ForHaul>,
    /// Whom its leader took out. They need the new code to get back in.
    removed: HashSet<Id>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ShownMember {
    id: Id,
    name: String,
    online: bool,
    squad: Option<Id>,
    status: Option<Arc<Status>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    card: Option<Arc<ShownCard>>,
}

/// A party as its members see it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ShownParty {
    #[serde(skip)]
    number: u64,
    code: String,
    leader: Id,
    /// Those it is for.
    hauls: Vec<Id>,
    squads: Vec<Squad>,
    /// Tells apps that this server takes cards.
    cards: bool,
    /// And that it takes how a player is doing.
    #[serde(skip_serializing_if = "is_false")]
    vitals: bool,
    members: Vec<ShownMember>,
}

fn is_false(is: &bool) -> bool {
    !is
}

/// All that a stream tells, but for how the party is doing. It must stay the
/// same for whoever may not know what has changed, because nothing is sent then.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct State {
    #[serde(rename = "type")]
    kind: &'static str,
    online: Vec<Id>,
    visible: bool,
    party: Option<ShownParty>,
    /// Another number means that some haul has changed.
    hauls: u64,
    /// The same for operations and who signed up for them.
    operations: u64,
    /// Only of hauls that the reader posted or has a part of.
    haul_parties: Vec<HaulParty>,
}

impl State {
    /// Whether all that is new since `told` is about hauls or operations, or
    /// where members of the party are and in which ship. That somebody shares it no longer can't
    /// wait.
    pub fn may_wait(&self, told: &Self) -> bool {
        let mut expected = Self {
            hauls: self.hauls,
            operations: self.operations,
            ..told.clone()
        };
        if let (Some(old), Some(new)) = (&mut expected.party, &self.party) {
            for (old, new) in old.members.iter_mut().zip(&new.members) {
                if new.status.is_some() {
                    old.status = new.status.clone();
                }
            }
        }
        expected == *self
    }
}

#[derive(Default)]
pub struct Hub {
    /// Only those who are online, watch or belong to a party.
    members: BTreeMap<Id, Member>,
    parties: HashMap<u64, Party>,
    guesses: Guesses,
    shows: Shows,
    statuses: Statuses,
    squad_changes: SquadChanges,
    haul_parties: HaulParties,
    cards: Cards,
    vitals: VitalsSent,
    /// Numbers streams and parties.
    count: u64,
    /// The revision of all hauls.
    hauls: u64,
    /// And of all operations.
    operations: u64,
    closed: bool,
}

impl Hub {
    /// Bring everything up to `now`. To be done before and after every change.
    pub fn settle(&mut self, now: Instant) {
        let mut late = Vec::new();
        for (id, member) in &mut self.members {
            for number in member.silent(now) {
                member.close(number, now);
            }
            for device in &mut member.devices {
                // Another device may keep the member online, but not this.
                if device.gone_at().is_some_and(|at| at <= now) {
                    device.status = None;
                }
                if device
                    .vitals
                    .as_ref()
                    .is_some_and(|it| it.stale_at() <= now)
                {
                    device.vitals = None;
                }
            }
            member.offline_since = if member.is_online(now) {
                None
            } else {
                // Without any stream so far, it counts from now.
                let since = || member.online_until().unwrap_or(now);
                Some(member.offline_since.unwrap_or_else(since))
            };
            let gone = member.offline_since;
            if member.party.is_some() && gone.is_some_and(|since| since + PARTY_PATIENCE <= now) {
                late.push(id.clone());
            }
        }
        for id in late {
            self.leave(&id, now);
        }
        self.members.retain(|_, member| {
            let watches = |device: &Device| !device.streams.is_empty();
            member.party.is_some()
                || member.offline_since.is_none()
                || member.devices.iter().any(watches)
        });
        self.guesses.settle(now);
        self.shows.settle(now);
        self.statuses.settle(now);
        self.squad_changes.settle(now);
        self.haul_parties.settle(now);
        self.cards.settle(now);
        self.vitals.settle(now);
    }

    /// When time alone will change something. Only right after `settle`.
    pub fn next(&self) -> Option<Instant> {
        let devices = || self.members.values().flat_map(|member| &member.devices);
        let heard = devices().flat_map(|device| device.streams.iter().filter_map(|it| it.heard));
        let silent = heard.map(|at| at + SILENCE);
        let sharing = devices().filter(|device| device.status.is_some());
        let gone = sharing.filter_map(Device::gone_at);
        let vitals = devices().filter_map(|device| device.vitals.as_ref());
        let stale = vitals.map(Latest::stale_at);
        let soonest = silent.chain(gone).chain(stale).min();
        soonest.into_iter().chain(self.next_to_leave()).min()
    }

    /// When the next one goes offline or leaves their party without a stream.
    fn next_to_leave(&self) -> Option<Instant> {
        let next = |member: &Member| match member.offline_since {
            None if member.is_connected() => None,
            None => member.online_until(),
            Some(since) => member.party.map(|_| since + PARTY_PATIENCE),
        };
        self.members.values().filter_map(next).min()
    }

    /// The app with this session is still there. Returns whether it has a
    /// stream. Only the newest one counts: any before it are left over from
    /// connections that the app has given up.
    pub fn here(&mut self, session: &Hash, now: Instant) -> bool {
        let mut devices = self.members.values_mut().flat_map(|it| &mut it.devices);
        let device = devices.find(|device| !device.web && device.session == Some(*session));
        let newest = device.and_then(|device| device.streams.last_mut());
        newest.map(|stream| stream.heard = Some(now)).is_some()
    }

    /// End everything, because the server stops.
    pub fn close_all(&mut self) {
        *self = Self {
            closed: true,
            ..Self::default()
        };
    }

    fn number(&mut self) -> u64 {
        self.count += 1;
        self.count
    }

    fn member(&mut self, who: &Who) -> &mut Member {
        let member = self.members.entry(who.account.clone()).or_default();
        member.visible = who.visible;
        member
    }

    pub fn open(&mut self, who: &Who, now: Instant) -> Result<Opened, Problem> {
        if self.closed {
            return Err(Problem::Unavailable);
        }
        let number = self.number();
        let member = self.member(who);
        // Browsers are counted apart, so that they can't push out the app.
        let same_kind = member.devices.iter().filter(|it| it.web == who.web);
        let streams = same_kind.flat_map(|device| &device.streams);
        let mut numbers: Vec<_> = streams.map(|stream| stream.number).collect();
        numbers.sort_unstable();
        let too_many = (numbers.len() + 1).saturating_sub(STREAMS_EACH);
        for oldest in &numbers[..too_many] {
            member.close(*oldest, now);
        }
        let (open, ended) = oneshot::channel();
        let (news, vitals) = <(Arc<Notify>, Arc<Notify>)>::default();
        let stream = Stream {
            number,
            heard: (!who.web).then_some(now),
            news: news.clone(),
            vitals: vitals.clone(),
            _open: open,
        };
        member.device(who).streams.push(stream);
        Ok(Opened {
            number,
            ended,
            news,
            vitals,
        })
    }

    pub fn close(&mut self, account: &str, number: u64, now: Instant) {
        if let Some(member) = self.members.get_mut(account) {
            member.close(number, now);
        }
    }

    /// The sessions of all devices known here.
    pub fn sessions(&self) -> Vec<Hash> {
        let devices = self.members.values().flat_map(|member| &member.devices);
        devices.filter_map(|device| device.session).collect()
    }

    /// Forget the devices whose session has ended. Who signs out of the last
    /// one they were online with is gone at once, also from their party. With
    /// `new_password` it is only as if the connection had broken: the player has
    /// to sign in again, and finds their place in the party kept for a while.
    pub fn end(&mut self, sessions: &[Hash], new_password: Option<&str>, now: Instant) {
        let has_ended = |device: &Device| device.session.is_some_and(|it| sessions.contains(&it));
        let mut gone = Vec::new();
        for (id, member) in &mut self.members {
            if !member.devices.iter().any(has_ended) {
                continue;
            }
            if new_password == Some(&**id) {
                member
                    .devices
                    .retain(|device| !(device.web && has_ended(device)));
                for device in member.devices.iter_mut().filter(|device| has_ended(device)) {
                    device.session = None;
                    device.status = None;
                    device.vitals = None;
                    if !device.streams.is_empty() {
                        device.streams.clear();
                        device.online_until = Some(now + GRACE);
                    }
                }
                continue;
            }
            let was_online = member.is_online(now);
            member.devices.retain(|device| !has_ended(device));
            let is_app = |device: &Device| !device.web && device.session.is_some();
            let no_app = !member.devices.iter().any(is_app);
            if no_app || was_online && !member.is_online(now) {
                // Also what is left from before a new password.
                member.devices.retain(|device| device.session.is_some());
                gone.push(id.clone());
            }
        }
        for id in gone {
            self.leave(&id, now);
        }
    }

    /// The accounts of all members known here.
    pub fn accounts(&self) -> Vec<String> {
        self.members.keys().map(|id| id.to_string()).collect()
    }

    /// Forget these accounts, which are gone, also where they were only expected
    /// back after a new password.
    pub fn forget(&mut self, accounts: &[String], now: Instant) {
        for account in accounts {
            self.leave(account, now);
            self.members.remove(&**account);
        }
    }

    /// Whether this account may stop appearing offline once more. Appearing
    /// offline needs no leave: it is never refused, and comes no more often.
    pub fn show_again(&mut self, account: &str, now: Instant) -> Result<(), Problem> {
        if self.shows.wait(account, now).is_some() {
            // The app would only say of a limit that it was reached.
            return Err(Problem::NotAllowed(
                "You switched this too often, so you still appear offline. Wait a minute and try \
                 again.",
            ));
        }
        self.shows.take(account, now);
        Ok(())
    }

    pub fn set_visible(&mut self, account: &str, visible: bool) {
        if let Some(member) = self.members.get_mut(account) {
            member.visible = visible;
        }
    }

    /// What `account` may see now, if it is still here.
    pub fn view(&self, account: &str) -> Option<State> {
        let member = self.members.get(account)?;
        let online = self.members.iter().filter(|(id, other)| {
            other.offline_since.is_none() && (other.visible || ***id == *account)
        });
        let party = member.party.and_then(|number| self.parties.get(&number));
        Some(State {
            kind: "state",
            online: online.map(|(id, _)| id.clone()).collect(),
            visible: member.visible,
            party: party.map(|party| self.show(party)),
            hauls: self.hauls,
            operations: self.operations,
            haul_parties: self.haul_parties(account),
        })
    }

    /// Up to which change of them all is told here.
    pub fn hauls(&self) -> u64 {
        self.hauls
    }

    /// The same for operations.
    pub fn operations(&self) -> u64 {
        self.operations
    }

    pub fn tell_operations(&mut self, revision: u64) {
        self.operations = revision;
    }

    // Parties. Who isn't in one is told nothing about it, not even whether
    // somebody is online. Only whom one of its hauls concerns is told that it is
    // there and how many are in it.

    fn show(&self, party: &Party) -> ShownParty {
        let online = |id: &Id| {
            let member = self.members.get(id);
            member.is_some_and(|member| member.offline_since.is_none())
        };
        let status = |id: &Id| self.members.get(id)?.status().cloned();
        let members = party.members.iter().map(|member| ShownMember {
            id: member.id.clone(),
            name: member.name.clone(),
            online: online(&member.id),
            squad: member.squad.clone(),
            status: status(&member.id),
            card: member.card.clone(),
        });
        ShownParty {
            number: party.number,
            code: party.code.clone(),
            leader: party.leader.clone(),
            hauls: party.hauls.iter().map(|haul| haul.id.clone()).collect(),
            squads: party.squads.clone(),
            cards: true,
            vitals: SHARED_TELEMETRY,
            members: members.collect(),
        }
    }

    fn unused_code(&self) -> String {
        loop {
            let code = new_code::<CODE_LENGTH>();
            if self.parties.values().all(|party| party.code != code) {
                return code;
            }
        }
    }

    /// The number of the party this account is in.
    fn own(&self, account: &str) -> Result<u64, Problem> {
        let member = self.members.get(account);
        member
            .and_then(|member| member.party)
            .ok_or(Problem::BadRequest("You aren't in a party."))
    }

    /// The party this account leads.
    fn led_by(&mut self, account: &str) -> Result<&mut Party, Problem> {
        let number = self.own(account)?;
        let party = self.parties.get_mut(&number);
        party
            .filter(|party| *party.leader == *account)
            .ok_or(Problem::NotAllowed(
                "Only the leader of a party can do that.",
            ))
    }

    /// All open streams of the members of this party.
    fn streams_of(&self, number: u64) -> impl Iterator<Item = &Stream> {
        let members = self.parties.get(&number).into_iter();
        let members = members.flat_map(|party| &party.members);
        let members = members.filter_map(|member| self.members.get(&member.id));
        let devices = members.flat_map(|member| &member.devices);
        devices.flat_map(|device| &device.streams)
    }

    pub fn party(&self, account: &str) -> Result<ShownParty, Problem> {
        let number = self.own(account)?;
        let party = self.parties.get(&number).ok_or(Problem::NotFound)?;
        Ok(self.show(party))
    }

    fn put_in(&mut self, who: &Who, number: u64) {
        let member = self.member(who);
        // Known from now on, so that the end of the session ends this too.
        member.device(who);
        member.party = Some(number);
    }

    /// Start a party, which its maker leads.
    pub fn make(&mut self, who: &Who, name: String, now: Instant) -> Result<(), Problem> {
        if self.closed {
            return Err(Problem::Unavailable);
        }
        self.leave(&who.account, now);
        let number = self.number();
        let party = Party {
            number,
            code: self.unused_code(),
            leader: who.account.clone(),
            members: vec![InParty::new(who.account.clone(), name)],
            squads: Vec::new(),
            hauls: Vec::new(),
            removed: HashSet::new(),
        };
        self.parties.insert(number, party);
        self.put_in(who, number);
        Ok(())
    }

    /// Enter the party with this code, and leave the one before.
    pub fn join(
        &mut self,
        who: &Who,
        name: String,
        code: &str,
        now: Instant,
    ) -> Result<(), Problem> {
        // Before looking, or right codes would still be told from wrong ones.
        if let Some(wait) = self.guesses.wait(&who.account, now) {
            return Err(Problem::RateLimited(wait));
        }
        let code = read_code(code.trim(), CODE_LENGTH);
        let mut parties = self.parties.iter();
        let Some((&number, _)) =
            code.and_then(|code| parties.find(|(_, party)| party.code == code))
        else {
            self.guesses.take(&who.account, now);
            return Err(Problem::BadRequest(
                "No party has this code. Check it, or ask for a new one.",
            ));
        };
        if self.own(&who.account) == Ok(number) {
            return Ok(());
        }
        self.enter(who, name, number, now)
    }

    /// Enter this party, and leave the one before, which is another.
    fn enter(&mut self, who: &Who, name: String, number: u64, now: Instant) -> Result<(), Problem> {
        let party = self.parties.get(&number).ok_or(Problem::NotFound)?;
        if party.members.len() >= PARTY_SIZE {
            return Err(Problem::NotAllowed(
                "This party is full. It has 50 members.",
            ));
        }
        self.leave(&who.account, now);
        if let Some(party) = self.parties.get_mut(&number) {
            party.members.push(InParty::new(who.account.clone(), name));
            party.removed.remove(&who.account);
            self.put_in(who, number);
        }
        Ok(())
    }

    /// Leave the party, if there is one. It ends with its last member.
    pub fn leave(&mut self, account: &str, now: Instant) {
        let member = self.members.get_mut(account);
        let left = member.and_then(|member| {
            // It was only meant for this party.
            member.forget_status();
            member.forget_vitals();
            member.party.take()
        });
        let Some(number) = left else {
            return;
        };
        let Some(party) = self.parties.get_mut(&number) else {
            return;
        };
        party.members.retain(|member| *member.id != *account);
        party.check_leads();
        let Some(longest) = party.members.first() else {
            self.parties.remove(&number);
            return;
        };
        if *party.leader == *account {
            let online = |id: &Id| self.members.get(id).is_some_and(|it| it.is_online(now));
            let mut ids = party.members.iter().map(|member| &member.id);
            party.leader = ids.find(|id| online(id)).unwrap_or(&longest.id).clone();
        }
    }

    /// Take somebody out of the party that `by` leads. It gets a new code, or
    /// they would be back with the old one.
    pub fn remove(&mut self, by: &str, id: &str, now: Instant) -> Result<(), Problem> {
        let party = self.led_by(by)?;
        if by == id {
            return Err(Problem::NotAllowed(
                "You can't remove yourself. Leave the party instead.",
            ));
        }
        // The same for everybody else, whether or not there is such an account.
        if !party.members.iter().any(|member| *member.id == *id) {
            return Err(Problem::NotFound);
        }
        self.leave(id, now);
        let code = self.unused_code();
        let party = self.led_by(by)?;
        party.code = code;
        party.removed.insert(id.into());
        Ok(())
    }

    pub fn lead(&mut self, by: &str, id: &str) -> Result<(), Problem> {
        let party = self.led_by(by)?;
        let mut ids = party.members.iter().map(|member| &member.id);
        let next = ids.find(|member| ***member == *id);
        party.leader = next.ok_or(Problem::NotFound)?.clone();
        Ok(())
    }

    pub fn has_parties(&self) -> bool {
        !self.parties.is_empty()
    }

    /// Somebody may have a new name, or one that looks like another's.
    pub fn rename(&mut self, names: &HashMap<String, String>) {
        let members = self.parties.values_mut().flat_map(|it| &mut it.members);
        for member in members {
            if let Some(new) = names.get(&*member.id) {
                member.name = new.clone();
            }
        }
    }
}

#[cfg(test)]
#[path = "hub_tests.rs"]
mod tests;
