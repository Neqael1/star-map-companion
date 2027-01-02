//! The live connection to the community server: who is online, and the player's
//! party. While somebody is signed in, one task holds a stream open that the
//! server writes every change to. The page only ever reads what came last, so
//! neither it nor signing out has to wait for the stream.
//!
//! That the companion is connected at all is what tells the others that the
//! player is online. Nothing about the game is sent from here. That is up to
//! `share`, and only for a player who wants that.
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use axum::{
    Extension, Json, Router,
    extract::Path,
    http::{Method, StatusCode},
    routing::{delete, get, post, put},
};
use http_body_util::BodyExt;
use hyper::{
    Response,
    body::{Bytes, Incoming},
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex as AsyncMutex, Notify, watch},
    time::{Instant, sleep, sleep_until, timeout},
};

use super::{
    ANSWER_LIMIT, Community, Key, NAME_LIMIT, RECHECK, REFRESH_EVERY, Trouble, WHOLE,
    asked_to_wait,
    card::{self, Card},
    finish, finish_or_trouble, hauls, is_id, known, plain, refusal, refused, request,
    share::{self, Whereabouts},
    unexpected,
};
use crate::{
    ApiError, feedback::words::Community as Private, https, telemetry::SHARED_TELEMETRY,
    vitals::Vitals,
};

/// While there is no connection: at least this long until the next try. The
/// longest wait doubles each time, and how long it really is comes down to
/// chance, or all players would be back in the same moment after a restart.
pub const FIRST_WAIT: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 1_000 });
pub const LONGEST_WAIT: Duration = Duration::from_secs(5 * 60);
/// The server says something every 25 seconds. If not, the connection is dead.
pub const SILENCE: Duration = Duration::from_millis(if cfg!(test) { 3_000 } else { 60_000 });
/// A connection that held for so long starts the waits from the beginning.
pub const HEALTHY: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 60_000 });
/// The server closes a stream after 150 seconds without a word from us, because a
/// reverse proxy can keep it open long after a PC has lost its power.
pub const HERE_EVERY: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 60_000 });
/// In a party, somebody's call for help may depend on the connection. So the server
/// is asked whether it is there once it has said nothing for so long. It pings every
/// 25 seconds, so that is about as often.
pub const QUIET: Duration = Duration::from_millis(if cfg!(test) { 1_000 } else { 15_000 });
/// If nothing has come by then, the connection is taken for lost.
pub const ANSWERED_BY: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 5_000 });
/// A request can get lost, so another one follows it, on a connection of its own.
const ASKED_AGAIN: Duration = Duration::from_millis(if cfg!(test) { 150 } else { 2_000 });
/// How often to look whether the PC has been asleep.
pub const LOOK_EVERY: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 2_000 });
/// This much more than that has passed if it has.
const SLEPT: Duration = Duration::from_secs(10);
/// After waking up, it can take a while until the network is there. Until then,
/// the waits stay short.
const WAKING: Duration = Duration::from_secs(60);
/// How long the last news is worth showing without a connection. The server
/// waits as long before it tells others that we are gone.
pub const KEPT: Duration = Duration::from_secs(30);
/// After each line, so that a server that never stops can't keep us busy.
const PACE: Duration = Duration::from_millis(10);
/// The server tells everybody of a changed card well within this.
pub const SAID_WITHIN: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 2_000 });
pub const LINE_LIMIT: usize = 256 * 1024;
/// Several times as many as can be connected to a server.
pub const ONLINE_LIMIT: usize = 2_000;
/// Far more than the server lets into a party.
pub const PARTY_LIMIT: usize = 200;
/// Several times as many squads as the server lets a party have.
pub const SQUAD_LIMIT: usize = 50;
/// Several times as many hauls as can be open on a server.
pub const HAUL_LIMIT: usize = 1_000;

#[derive(Clone, Deserialize, Serialize)]
struct PartyMember {
    id: String,
    name: String,
    online: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    squad: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    status: Option<Whereabouts>,
    /// What they say about themselves.
    #[serde(
        default,
        deserialize_with = "card::read",
        skip_serializing_if = "Option::is_none"
    )]
    card: Option<Card>,
    /// The server shows something of them, even if it isn't kept here.
    #[serde(skip)]
    is_shown: bool,
}

#[derive(Clone, Deserialize, Serialize)]
struct Squad {
    id: String,
    name: String,
    lead: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Party {
    code: String,
    leader: String,
    members: Vec<PartyMember>,
    /// `None` if the server knows none, and so nothing about ships and places.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    squads: Option<Vec<Squad>>,
    /// The hauls it is for. `None` if the server knows no parties for hauls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hauls: Option<Vec<String>>,
    /// The server takes cards.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    cards: bool,
    /// It takes vitals too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    vitals: bool,
}

/// What the status board shows of a party.
#[derive(Serialize)]
pub struct BoardParty {
    cards: bool,
    members: Vec<BoardMember>,
    squads: Vec<BoardSquad>,
}

/// Whether the companion hears from the community.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Contact {
    /// Nobody is signed in.
    None,
    /// There hasn't been any news since the start or the sign-in.
    Connecting,
    Connected,
    /// There was news, but the connection is gone.
    Lost,
}

#[derive(Serialize)]
struct BoardMember {
    id: String,
    name: String,
    online: bool,
    me: bool,
    leader: bool,
    squad: Option<String>,
    card: Option<Card>,
    /// From the game, as they have agreed to.
    vitals: Option<Vitals>,
}

#[derive(Serialize)]
struct BoardSquad {
    id: String,
    name: String,
}

impl BoardParty {
    /// What the game here says of the player is newer than what the server does.
    pub fn know_better(&mut self, own: &Vitals) {
        let own = SHARED_TELEMETRY.then_some(own);
        if let Some(member) = self.members.iter_mut().find(|member| member.me) {
            member.vitals = own.cloned();
        }
    }

    pub fn own_card(&self) -> Option<Card> {
        self.members.iter().find(|member| member.me)?.card.clone()
    }
}

/// There is a party for a haul that the player has to do with.
#[derive(Clone, Deserialize, Serialize)]
struct HaulParty {
    haul: String,
    /// How many are in it. The server never says who.
    members: usize,
}

impl Party {
    fn checked(mut self) -> Option<Self> {
        let code = is_id(&self.code) && self.code.len() <= 16;
        let ids = self.members.iter().all(|member| is_id(&member.id));
        for member in &mut self.members {
            member.name = plain(&member.name, 64);
            if member.name.is_empty() {
                member.name = "Unnamed player".into();
            }
        }
        let fits = self.members.len() <= PARTY_LIMIT;
        let squads = self.check_squads();
        let hauls = are_hauls(self.hauls.iter().flatten());
        (code && ids && fits && squads && hauls && is_id(&self.leader)).then_some(self)
    }

    /// Whether the squads can be used, without what points to nowhere.
    fn check_squads(&mut self) -> bool {
        let squads = self.squads.as_deref_mut().unwrap_or_default();
        let ids: HashSet<_> = squads.iter().map(|squad| squad.id.clone()).collect();
        if squads.len() > SQUAD_LIMIT || ids.len() < squads.len() || !ids.iter().all(|id| is_id(id))
        {
            return false;
        }
        let known = self.squads.is_some();
        for member in &mut self.members {
            member.squad = member.squad.take().filter(|id| ids.contains(id));
            let status = member.status.take().filter(|_| known);
            let status = status.and_then(Whereabouts::checked);
            member.is_shown = status.is_some();
            // Older apps may still share it.
            member.status = status.filter(|_| SHARED_TELEMETRY);
        }
        for squad in self.squads.iter_mut().flatten() {
            squad.name = plain(&squad.name, 64);
            if squad.name.is_empty() {
                squad.name = "Unnamed squad".into();
            }
            let mut members = self.members.iter();
            squad.lead = squad.lead.take().filter(|lead| {
                members.any(|it| it.id == *lead && it.squad.as_ref() == Some(&squad.id))
            });
        }
        true
    }
}

/// Whether these can be the IDs of different hauls.
fn are_hauls<'a>(ids: impl Iterator<Item = &'a String>) -> bool {
    let mut known = HashSet::new();
    let mut ids = ids.take(HAUL_LIMIT + 1);
    ids.all(|id| is_id(id) && known.insert(id)) && known.len() <= HAUL_LIMIT
}

/// What the server says.
#[derive(Clone, Deserialize, Serialize)]
pub struct News {
    /// Not something the server says.
    #[serde(skip_deserializing)]
    connected: bool,
    online: Vec<String>,
    /// Only `None` when nothing has come from the server yet.
    visible: Option<bool>,
    party: Option<Party>,
    /// Counts the changes to hauls. `None` if the server knows none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hauls: Option<u64>,
    /// Counts the changes to operations. `None` if the server knows none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operations: Option<u64>,
    /// `None` if the server knows no parties for hauls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    haul_parties: Option<Vec<HaulParty>>,
}

impl News {
    pub fn read(line: Value) -> Option<Self> {
        let mut news: Self = serde_json::from_value(line).ok()?;
        news.connected = true;
        news.party = match news.party {
            Some(party) => Some(party.checked()?),
            None => None,
        };
        let fits = news.online.len() <= ONLINE_LIMIT;
        let fits = fits && news.visible.is_some() && news.hauls.is_none_or(|it| it <= WHOLE);
        let fits = fits && news.operations.is_none_or(|it| it <= WHOLE);
        let parties = || news.haul_parties.iter().flatten();
        let fits = fits && are_hauls(parties().map(|party| &party.haul));
        let fits = fits && parties().all(|party| party.members <= PARTY_LIMIT);
        (fits && news.online.iter().all(|id| is_id(id))).then_some(news)
    }

    fn member(&self, id: &str) -> Option<&PartyMember> {
        let party = self.party.as_ref()?;
        party.members.iter().find(|member| member.id == id)
    }

    fn member_mut(&mut self, id: &str) -> Option<&mut PartyMember> {
        let party = self.party.as_mut()?;
        party.members.iter_mut().find(|member| member.id == id)
    }

    /// What is known without a word from the server.
    fn none() -> Self {
        Self {
            connected: false,
            online: Vec::new(),
            visible: None,
            party: None,
            hauls: None,
            operations: None,
            haul_parties: None,
        }
    }
}

/// What the page is told.
#[derive(Serialize)]
pub struct Told {
    #[serde(flatten)]
    news: News,
    /// The player's own account, which the page needs to tell who else is where.
    me: String,
    share: share::Shown,
}

/// By account.
type AllVitals = HashMap<String, Arc<Vitals>>;

pub struct Last {
    /// Whom the news was for, so that nobody else is ever shown it.
    key: Key,
    /// Over which connection it came. They are counted from 1.
    stream: u64,
    news: News,
    /// What the server itself last said about the player, while `news` already
    /// has what it accepted since.
    said: Option<Option<Whereabouts>>,
    /// All that the server has said over this connection. They come apart from
    /// the news, and only what has changed, also for somebody who leaves the party
    /// and is back before the server has taken theirs back.
    vitals: AllVitals,
    pub lost: Option<Instant>,
}

impl Last {
    fn view(
        &self,
        me: &str,
        takes_it: impl FnOnce(&Party) -> bool,
        is_shown: impl FnOnce(&PartyMember) -> bool,
    ) -> View {
        let party = self.news.party.as_ref().filter(|party| takes_it(party));
        let member = party.and_then(|party| party.members.iter().find(|it| it.id == me));
        View {
            stream: self.stream,
            connected: self.lost.is_none(),
            lost: self.lost.map(|at| at.elapsed()).unwrap_or_default(),
            party: member.is_some(),
            shown: member.is_some_and(is_shown),
        }
    }
}

/// What sharing has to know.
pub struct View {
    pub stream: u64,
    pub connected: bool,
    /// For how long there has been no connection.
    pub lost: Duration,
    /// The player is in a party on a server that takes what there is to share.
    pub party: bool,
    /// The party sees something of the player.
    pub shown: bool,
}

/// What hauls and operations have to know.
#[derive(Clone, Copy)]
pub struct Heard {
    pub stream: u64,
    /// The revision of the hauls. `None` if the server knows no hauls.
    pub hauls: Option<u64>,
    /// The same for operations.
    pub operations: Option<u64>,
}

/// A card of the player that the server has accepted.
struct Accepted {
    key: Key,
    card: Option<Card>,
    /// Until then, news that says something else may be older than this.
    until: Instant,
}

pub struct Live {
    /// Told when the sign-in is another one, or gone.
    wake: Notify,
    /// Told when the player would like to see something now.
    hurry: watch::Sender<()>,
    last: Mutex<Option<Last>>,
    /// Whom there has been news for. Only used while `last` is held.
    heard: Mutex<Option<Key>>,
    /// Held while the player's card is changed.
    pub card_turn: AsyncMutex<()>,
    /// The last one that wasn't in the news yet. Only used while `last` is held.
    accepted: Mutex<Option<Accepted>>,
    /// Told when `last` is another one.
    changed: watch::Sender<()>,
    /// How many states have come. Only changed while `last` is held.
    states: AtomicU64,
    /// How many connections there have been.
    streams: AtomicU64,
    /// How long a test has let the PC sleep.
    #[cfg(test)]
    pub slept: Mutex<Duration>,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            wake: Notify::new(),
            hurry: watch::Sender::new(()),
            last: Mutex::default(),
            heard: Mutex::default(),
            card_turn: AsyncMutex::default(),
            accepted: Mutex::default(),
            changed: watch::Sender::new(()),
            states: AtomicU64::new(0),
            streams: AtomicU64::new(0),
            #[cfg(test)]
            slept: Mutex::default(),
        }
    }
}

impl Live {
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Don't wait long for the next try, because somebody is looking.
    pub fn hurry(&self) {
        self.hurry.send_replace(());
    }

    pub fn last(&self) -> MutexGuard<'_, Option<Last>> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The time of day, which goes on while the PC sleeps. What waits doesn't
    /// notice that on every system.
    pub fn clock(&self) -> SystemTime {
        let now = SystemTime::now();
        #[cfg(test)]
        let now = now + *self.slept.lock().unwrap();
        now
    }

    /// Wait until the PC has been asleep. If only somebody has set its clock, a
    /// new connection does no harm. `looked` is the last time it was awake, and
    /// goes from one call to the next: what breaks when the PC wakes up ends the
    /// call that would have noticed.
    pub async fn woken(&self, looked: &mut SystemTime) {
        loop {
            let now = self.clock();
            let passed = now.duration_since(*looked).unwrap_or_default();
            *looked = now;
            if passed >= LOOK_EVERY + SLEPT {
                return;
            }
            sleep(LOOK_EVERY).await;
        }
    }

    pub fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// `None` without any news for this key. `me` is the account it is for.
    pub fn view(&self, key: &Key, me: &str) -> Option<View> {
        let last = self.last();
        let last = last.as_ref().filter(|last| last.key == *key)?;
        Some(last.view(me, |party| party.squads.is_some(), |it| it.is_shown))
    }

    /// The same for the vitals, which only some servers take.
    pub fn view_vitals(&self, key: &Key, me: &str) -> Option<View> {
        let last = self.last();
        let last = last.as_ref().filter(|last| last.key == *key)?;
        let is_shown = |it: &PartyMember| last.vitals.contains_key(&it.id);
        Some(last.view(me, |party| party.vitals, is_shown))
    }

    /// The server has said more about how the members of the party are doing.
    fn put_vitals(&self, key: &Key, stream: u64, vitals: &AllVitals) {
        let mut last = self.last();
        if let Some(last) = (last.as_mut()).filter(|it| it.key == *key && it.stream == stream) {
            last.vitals.clone_from(vitals);
            self.changed.send_replace(());
        }
    }

    fn has_party(&self, key: &Key) -> bool {
        let last = self.last();
        let last = last.as_ref().filter(|last| last.key == *key);
        last.is_some_and(|last| last.news.party.is_some())
    }

    /// Whether the server takes cards. `None` without a party, as far as is known.
    pub fn takes_cards(&self, key: &Key) -> Option<bool> {
        let last = self.last();
        let last = last.as_ref().filter(|last| last.key == *key)?;
        Some(last.news.party.as_ref()?.cards)
    }

    /// The server has accepted another card of `me`. What has come since it was
    /// asked may be older than that, and if not, says the same.
    pub fn change_card(
        &self,
        key: &Key,
        me: &str,
        after: impl FnOnce(Option<&Card>) -> Option<Card>,
    ) {
        let mut last = self.last();
        if let Some(last) = last.as_mut().filter(|last| last.key == *key)
            && let Some(member) = last.news.member_mut(me)
        {
            member.card = after(member.card.as_ref());
            *self.accepted() = Some(Accepted {
                key: key.clone(),
                card: member.card.clone(),
                until: Instant::now() + SAID_WITHIN,
            });
            self.changed.send_replace(());
        }
    }

    fn accepted(&self) -> MutexGuard<'_, Option<Accepted>> {
        self.accepted.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The newest card of `me`, if there is one. `None` without any news.
    pub fn own_card(&self, key: &Key, me: &str) -> Option<Option<Card>> {
        let last = self.last();
        let last = last.as_ref().filter(|last| last.key == *key)?;
        let said = last.news.member(me).and_then(|member| member.card.clone());
        let accepted = self.accepted();
        let is_newer = |it: &&Accepted| it.key == *key && Instant::now() < it.until;
        let accepted = accepted.as_ref().filter(is_newer);
        Some(accepted.map_or(said, |it| it.card.clone()))
    }

    /// The server has said which card `me` has. Once that is the accepted one,
    /// all that follows is newer. Without a party there is none.
    fn hear_card(&self, news: &News, me: &str) {
        let said = news.member(me).map(|member| member.card.as_ref());
        self.accepted().take_if(|it| match (said, &it.card) {
            (None, _) | (Some(None), None) => true,
            (Some(Some(said)), Some(card)) => said.is_same(card),
            _ => false,
        });
    }

    /// What the last news for this key says about that, if there was any.
    pub fn knows_hauls(&self, key: &Key) -> Option<bool> {
        let last = self.last();
        let last = last.as_ref().filter(|last| last.key == *key)?;
        Some(last.news.hauls.is_some())
    }

    /// The same for operations.
    pub fn knows_operations(&self, key: &Key) -> Option<bool> {
        let last = self.last();
        let last = last.as_ref().filter(|last| last.key == *key)?;
        Some(last.news.operations.is_some())
    }

    /// `None` without a connection for this key.
    pub fn heard(&self, key: &Key) -> Option<Heard> {
        let last = self.last();
        let last = last
            .as_ref()
            .filter(|it| it.key == *key && it.lost.is_none())?;
        Some(Heard {
            stream: last.stream,
            hauls: last.news.hauls,
            operations: last.news.operations,
        })
    }

    /// The server has accepted what to show of `me`. For `asked`, see `correct`.
    pub fn show_status(&self, key: &Key, asked: u64, me: &str, status: Whereabouts) {
        self.correct(key, asked, |last| {
            if let Some(member) = last.news.member_mut(me) {
                member.is_shown = true;
                let before = member.status.replace(status);
                last.said.get_or_insert(before);
            }
        });
    }

    /// The server shows nothing from here any more. If it has said that it does,
    /// it is about to say otherwise, or it is from another device. If it hasn't,
    /// it may never mention it.
    pub fn hide_status(&self, key: &Key, me: &str) {
        let mut last = self.last();
        if let Some(last) = last.as_mut().filter(|last| last.key == *key)
            && let Some(said) = last.said.take()
            && let Some(member) = last.news.member_mut(me)
        {
            member.is_shown = said.is_some();
            member.status = said;
            self.changed.send_replace(());
        }
    }

    /// Everybody whose name has come from the server, and the party's code.
    pub fn add_people(&self, key: &Key, known: &mut Private) {
        let last = self.last();
        let last = last.as_ref().filter(|last| last.key == *key);
        if let Some(party) = last.and_then(|last| last.news.party.as_ref()) {
            known.codes.push(party.code.clone());
            let names = party.members.iter().map(|member| &member.name);
            let squads = party.squads.iter().flatten().map(|squad| &squad.name);
            known.members.extend(names.chain(squads).cloned());
        }
    }

    fn forget(&self) {
        let mut last = self.last();
        *last = None;
        *self.accepted() = None;
        drop(last);
        self.changed.send_replace(());
    }

    fn lose(&self) {
        if let Some(last) = &mut *self.last() {
            last.lost.get_or_insert_with(Instant::now);
        }
        self.changed.send_replace(());
    }

    pub fn states(&self) -> u64 {
        self.states.load(Ordering::Relaxed)
    }

    fn put(&self, me: &str, last: Last) {
        let mut place = self.last();
        self.hear_card(&last.news, me);
        *self.heard.lock().unwrap_or_else(PoisonError::into_inner) = Some(last.key.clone());
        self.states.fetch_add(1, Ordering::Relaxed);
        *place = Some(last);
        self.changed.send_replace(());
    }

    /// Something the player did has worked, so the page needn't wait for the
    /// stream to say so too. `asked` is what `states` was before. If one has
    /// come since, the answer may be older than that. Should it be the other way
    /// round, the stream is about to say so.
    fn correct(&self, key: &Key, asked: u64, change: impl FnOnce(&mut Last)) {
        let mut last = self.last();
        if self.states() != asked {
            return;
        }
        if let Some(last) = last.as_mut().filter(|last| last.key == *key) {
            change(last);
            self.changed.send_replace(());
        }
    }
}

/// How a connection ended.
enum End {
    /// It broke or never came about.
    Broken,
    /// There is no use in trying before this has passed.
    Wait(Duration),
    /// The server has no live connection. It may after an update.
    Missing,
    SignedOut,
    /// It has to stay closed for a while, or others go on seeing where the
    /// player is.
    Cut,
}

/// Lines as they arrive, none of them too long.
struct Lines {
    body: Incoming,
    read: Vec<u8>,
}

impl Lines {
    /// `None` when there will be no more.
    async fn next(&mut self) -> Option<Vec<u8>> {
        let mut searched = 0;
        loop {
            let fresh = &self.read[searched..];
            if let Some(end) = fresh.iter().position(|byte| *byte == b'\n') {
                let rest = self.read.split_off(searched + end + 1);
                return Some(std::mem::replace(&mut self.read, rest));
            }
            searched = self.read.len();
            if searched > LINE_LIMIT {
                return None;
            }
            let frame = self.body.frame().await?.ok()?;
            if let Some(piece) = frame.data_ref() {
                self.read.extend_from_slice(piece);
            }
        }
    }
}

/// Between one connection and the next.
pub fn wait_after(failures: u32) -> Duration {
    let longest = FIRST_WAIT
        .saturating_mul(2u32.saturating_pow(failures))
        .min(LONGEST_WAIT);
    let mut chance = [0; 4];
    // Without it everybody waits the longest time, which is still sound.
    let share = match getrandom::fill(&mut chance) {
        Ok(()) => f64::from(u32::from_ne_bytes(chance)) / f64::from(u32::MAX),
        Err(_) => 1.0,
    };
    FIRST_WAIT + (longest - FIRST_WAIT).mul_f64(share)
}

/// Hold the live connection for whoever is signed in, for as long as the
/// companion runs. The stream is dropped as soon as they sign out.
pub async fn follow(community: Community) {
    let live = &community.0.live;
    loop {
        community.mend_stream();
        // Whoever signs in next, there or elsewhere, gets a connection of their own.
        community.0.line.hang_up();
        let Some(key) = community.current_key() else {
            live.forget();
            live.wake.notified().await;
            continue;
        };
        let other_sign_in = async {
            while community.current_key().as_ref() == Some(&key) {
                live.wake.notified().await;
            }
        };
        tokio::select! {
            () = stay_connected(&community, &key) => {}
            () = other_sign_in => {}
        }
    }
}

/// Connect again and again, until the server says that this sign-in is over.
async fn stay_connected(community: &Community, key: &Key) {
    let live = &community.0.live;
    let mut failures = 0;
    let mut woken: Option<Instant> = None;
    let mut looked = live.clock();
    // Whether the server was taken for gone, and hasn't answered quickly since.
    let is_slow = AtomicBool::new(false);
    loop {
        let started = Instant::now();
        // After a sleep the server has long given up on the stream, which the
        // stream itself might not show for a minute.
        let end = tokio::select! {
            biased;
            () = community.stream_cut_off() => End::Cut,
            end = connect(community, key, &is_slow) => end,
            () = live.woken(&mut looked) => {
                woken = Some(Instant::now());
                End::Broken
            }
        };
        live.lose();
        // Whatever has happened to the stream may have happened to this too.
        community.0.line.hang_up();
        failures = if started.elapsed() >= HEALTHY {
            1
        } else {
            failures + 1
        };
        if woken.is_some_and(|at| at.elapsed() < WAKING) {
            failures = failures.min(2);
        }
        let mut hurried = live.hurry.subscribe();
        match end {
            End::SignedOut => return,
            End::Cut => {
                community.stream_mended().await;
                looked = live.clock();
            }
            End::Missing => {
                live.forget();
                sleep(RECHECK).await;
                looked = live.clock();
            }
            End::Wait(wait) => {
                sleep(wait.max(wait_after(failures))).await;
                looked = live.clock();
            }
            End::Broken => {
                let wait = wait_after(failures);
                let hurried = async {
                    sleep(REFRESH_EVERY).await;
                    let _ = hurried.changed().await;
                };
                tokio::select! {
                    () = sleep(wait) => {}
                    () = hurried => {}
                    () = live.woken(&mut looked) => {
                        woken = Some(Instant::now());
                        failures = 0;
                    }
                }
            }
        }
    }
}

/// Record that the server refused this sign-in. On a task of its own: the end
/// of the sign-in stops whoever follows it, but the key must still be deleted.
async fn note(community: &Community, key: &Key, trouble: Trouble) {
    let (community, key) = (community.clone(), key.clone());
    let noting = async move { community.note(&key, Some(&trouble)).await };
    let _ = tokio::spawn(noting).await;
}

/// Hold one connection until it ends.
async fn connect(community: &Community, key: &Key, is_slow: &AtomicBool) -> End {
    let patience = community.0.patience;
    let path = "/v1/live";
    let Some((url, request)) = request(&key.address, Method::GET, path, Some(key), None) else {
        return End::Broken;
    };
    let Ok(Ok(response)) = timeout(patience, https::send(&url, request)).await else {
        return End::Broken;
    };
    let status = response.status();
    if status != StatusCode::OK {
        let wait = asked_to_wait(response.headers());
        let Some(answer) = read(response, patience).await else {
            return End::Broken;
        };
        let Some(trouble) = refusal(status, &answer, wait).filter(|_| !status.is_server_error())
        else {
            return End::Broken;
        };
        return match trouble.code() {
            "signed_out" => {
                note(community, key, trouble).await;
                End::SignedOut
            }
            "update_required" | "server_outdated" => {
                note(community, key, trouble).await;
                End::Wait(RECHECK)
            }
            // Said by the server itself, and not by a proxy that misses it.
            "not_found" => End::Missing,
            _ => wait.map_or(End::Broken, End::Wait),
        };
    }
    let stream = community.0.live.streams.fetch_add(1, Ordering::Relaxed) + 1;
    let lines = Lines {
        body: response.into_body(),
        read: Vec::new(),
    };
    let heard = watch::Sender::new(Instant::now());
    tokio::select! {
        () = pass_on(community, key, stream, lines, &heard) => {}
        () = stay_known(community, key, &heard, is_slow) => {}
    }
    End::Broken
}

/// A whole answer, or null if it isn't JSON.
async fn read(response: Response<Incoming>, patience: Duration) -> Option<Value> {
    let mut answer = Vec::new();
    let reading = https::read_body(response, ANSWER_LIMIT, |piece| {
        answer.extend_from_slice(piece);
        Ok::<_, ()>(())
    });
    timeout(patience, reading).await.ok()?.ok()?;
    Some(serde_json::from_slice(&answer).unwrap_or(Value::Null))
}

/// Say now and then that we are still here, for as long as the stream is open, and
/// ask in a party whether the server is, once that is in doubt. Otherwise it is no
/// trouble if something goes wrong with that. Returns when the server has no stream
/// of ours any more, or seems to be gone.
async fn stay_known(
    community: &Community,
    key: &Key,
    heard: &watch::Sender<Instant>,
    is_slow: &AtomicBool,
) {
    loop {
        let saying = async {
            sleep(HERE_EVERY).await;
            say_here(community, key, true, is_slow).await
        };
        let response = tokio::select! {
            response = saying => response,
            () = quiet_in_party(community, key, heard) => {
                match is_there(community, key, heard, is_slow).await {
                    Sign::Answer(response) => Some(response),
                    Sign::Line => continue,
                    Sign::None => return,
                }
            }
        };
        let Some(response) = response else {
            continue;
        };
        // Whatever it says, somebody is there.
        heard.send_replace(Instant::now());
        let status = response.status();
        let Some(answer) = read(response, community.0.patience).await else {
            continue;
        };
        if status == StatusCode::OK && answer["open"] == false {
            return;
        }
        // A server that doesn't know this doesn't expect it either.
        if status == StatusCode::NOT_FOUND && answer["error"] == "not_found" {
            std::future::pending::<()>().await;
        }
    }
}

/// Wait until the server has said nothing for too long to somebody in a party.
async fn quiet_in_party(community: &Community, key: &Key, heard: &watch::Sender<Instant>) {
    let mut lines = heard.subscribe();
    loop {
        let last = *lines.borrow_and_update();
        // Whether there is a party only changes with a line.
        let quiet = async {
            if !community.0.live.has_party(key) {
                std::future::pending::<()>().await;
            }
            sleep_until(last + QUIET).await;
        };
        tokio::select! {
            () = quiet => return,
            _ = lines.changed() => {}
        }
    }
}

/// What shows that the server is there.
enum Sign {
    Answer(Response<Incoming>),
    /// The stream has said something after all.
    Line,
    None,
}

async fn is_there(
    community: &Community,
    key: &Key,
    heard: &watch::Sender<Instant>,
    is_slow: &AtomicBool,
) -> Sign {
    let mut lines = heard.subscribe();
    // What fails at once may work a moment later.
    let ask = async |is_kept: bool| loop {
        if let Some(response) = say_here(community, key, is_kept, is_slow).await {
            return response;
        }
        sleep(ASKED_AGAIN).await;
    };
    let again = async {
        sleep(ASKED_AGAIN).await;
        ask(false).await
    };
    // If the server was there after all when it was taken for gone, it is only
    // slow. Then it gets as long as for anything else, or this would go on and on.
    let patience = if is_slow.load(Ordering::Relaxed) {
        community.0.patience.max(ANSWERED_BY)
    } else {
        ANSWERED_BY
    };
    let sign = async {
        tokio::select! {
            response = ask(true) => Sign::Answer(response),
            response = again => Sign::Answer(response),
            _ = lines.changed() => Sign::Line,
        }
    };
    timeout(patience, sign).await.unwrap_or_else(|_| {
        is_slow.store(true, Ordering::Relaxed);
        Sign::None
    })
}

/// Returns as soon as there is an answer, whatever it is. `is_kept` tells whether
/// that may come over the connection that is kept for such requests.
async fn say_here(
    community: &Community,
    key: &Key,
    is_kept: bool,
    is_slow: &AtomicBool,
) -> Option<Response<Incoming>> {
    let patience = community.0.patience;
    let path = "/v1/live/here";
    let (url, request) = request(&key.address, Method::POST, path, Some(key), None)?;
    let sending = async {
        if is_kept {
            community.0.line.send_within(&url, request, patience).await
        } else {
            https::send_within(&url, request, patience).await
        }
    };
    let asked = Instant::now();
    let response = timeout(patience, sending).await.ok()?.ok()?;
    if asked.elapsed() < ANSWERED_BY {
        is_slow.store(false, Ordering::Relaxed);
    }
    Some(response)
}

/// Pass on what the stream says until it ends.
async fn pass_on(
    community: &Community,
    key: &Key,
    stream: u64,
    mut lines: Lines,
    heard: &watch::Sender<Instant>,
) {
    let mut vitals = AllVitals::new();
    while let Ok(Some(line)) = timeout(SILENCE, lines.next()).await {
        let Ok(line) = serde_json::from_slice::<Value>(&line) else {
            break;
        };
        match line["type"].as_str() {
            Some("state") => {
                let Some(news) = News::read(line) else { break };
                // As in every other answer, the key must not reach the page.
                if json!(news).to_string().contains(&*key.token) {
                    break;
                }
                let me = community.signed_in_as().map(|(_, me)| me);
                community.0.live.put(
                    &me.unwrap_or_default(),
                    Last {
                        key: key.clone(),
                        stream,
                        news,
                        said: None,
                        vitals: vitals.clone(),
                        lost: None,
                    },
                );
            }
            Some("vitals") if SHARED_TELEMETRY => {
                if line.to_string().contains(&*key.token) {
                    break;
                }
                note_vitals(&mut vitals, line);
                community.0.live.put_vitals(key, stream, &vitals);
            }
            // A sign of life, or something that later versions understand.
            Some(_) => {}
            None => break,
        }
        // Only now is it known whether there is a party.
        heard.send_replace(Instant::now());
        sleep(PACE).await;
    }
}

/// Take over what has changed. What can't be used isn't known.
fn note_vitals(vitals: &mut AllVitals, mut line: Value) {
    let members = line["members"].as_object_mut().map(std::mem::take);
    for (id, member) in members.into_iter().flatten() {
        let member = serde_json::from_value::<Option<Vitals>>(member);
        match member.ok().flatten().and_then(Vitals::checked) {
            Some(member) if vitals.len() < PARTY_LIMIT || vitals.contains_key(&id) => {
                vitals.insert(id, Arc::new(member));
            }
            _ => {
                vitals.remove(&id);
            }
        }
    }
}

impl Community {
    pub(super) fn current_key(&self) -> Option<Key> {
        self.state().session.as_ref()?.key.clone()
    }

    /// The last news for whoever is signed in now. `None` if there is nothing
    /// to show, as with a server that has no live connection. But whoever shares
    /// their ship can always see that, and stop it.
    pub fn news(&self) -> Option<Told> {
        self.news_with(None)
    }

    /// Told whenever `board_party` may be another one.
    pub fn watch_party(&self) -> watch::Receiver<()> {
        self.0.live.watch()
    }

    /// The party of whoever is signed in now, for the status board. Only while
    /// that is `Connected` does no party mean that they are in none.
    pub fn board_party(&self) -> (Contact, Option<BoardParty>) {
        // Both are from the same news, or a party could be missing without a reason.
        match self.news() {
            Some(told) if told.news.connected => (Contact::Connected, self.shown_party(told)),
            Some(told) if told.news.visible.is_some() => (Contact::Lost, self.shown_party(told)),
            _ => (self.without_news(), None),
        }
    }

    /// Why there is no news to show.
    fn without_news(&self) -> Contact {
        let key = {
            let state = self.state();
            let session = state.session.as_ref().filter(|_| state.attempt.is_none());
            match session {
                Some(session) => session.key.clone(),
                None => return Contact::None,
            }
        };
        let live = &self.0.live;
        // If some has come just now, the next look shows it.
        let last = live.last();
        let heard = live.heard.lock().unwrap_or_else(PoisonError::into_inner);
        if last.is_none() && heard.is_some() && *heard == key {
            Contact::Lost
        } else {
            Contact::Connecting
        }
    }

    fn shown_party(&self, told: Told) -> Option<BoardParty> {
        let Told { news, me, .. } = told;
        let party = news.party?;
        let mut vitals = self.party_vitals();
        let members = party.members.into_iter().map(|member| BoardMember {
            me: member.id == me,
            leader: member.id == party.leader,
            vitals: vitals.remove(&member.id).map(Arc::unwrap_or_clone),
            id: member.id,
            name: member.name,
            online: member.online,
            squad: member.squad,
            card: member.card,
        });
        let squads = party.squads.unwrap_or_default().into_iter();
        Some(BoardParty {
            cards: party.cards,
            members: members.collect(),
            squads: squads
                .map(|Squad { id, name, .. }| BoardSquad { id, name })
                .collect(),
        })
    }

    /// What the party is shown now. Without a connection that is over.
    fn party_vitals(&self) -> AllVitals {
        let key = self.current_key();
        let last = self.0.live.last();
        let last = last.as_ref().filter(|last| Some(&last.key) == key.as_ref());
        let last = last.filter(|last| last.lost.is_none());
        last.map(|last| last.vitals.clone()).unwrap_or_default()
    }

    /// The same with the party that the server has just answered this key with,
    /// whatever else is known. Nobody else is shown that party.
    fn news_with(&self, answer: Option<(Key, Option<Party>)>) -> Option<Told> {
        let (key, me) = {
            let state = self.state();
            let session = state.session.as_ref().filter(|_| state.attempt.is_none())?;
            (session.key.clone(), session.account.id.clone())
        };
        let account = self.account()?;
        let answer = answer.filter(|(asked, _)| Some(asked) == key.as_ref());
        let answer = answer.map(|(_, party)| party);
        let last = self.0.live.last();
        let last = last.as_ref().filter(|last| Some(&last.key) == key.as_ref());
        let Some(last) = last else {
            let share = self.0.share.shown(&account, None, None, false);
            let mut news = News::none();
            news.party = answer.flatten();
            let matters = share.matters() || news.party.is_some();
            return matters.then_some(Told { news, me, share });
        };
        let mut news = last.news.clone();
        news.connected = last.lost.is_none();
        if last.lost.is_some_and(|lost| lost.elapsed() >= KEPT) {
            news.online.clear();
            news.party = None;
            news.haul_parties.iter_mut().for_each(Vec::clear);
        }
        if let Some(party) = answer {
            news.party = party;
        }
        let squads = news.party.as_ref().map(|party| party.squads.is_some());
        let seen = news.member(&me).is_some_and(|it| it.is_shown);
        let connection = Some((last.stream, last.lost.map(|at| at.elapsed())));
        let share = self.0.share.shown(&account, connection, squads, seen);
        Some(Told { news, me, share })
    }
}

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/api/community/live", get(read_news))
        .route("/api/community/live/visible", put(set_visible))
        .route("/api/community/live/share", put(share::set_share))
        .route("/api/community/party", post(make_party).delete(leave_party))
        .route("/api/community/party/join", post(join_party))
        .route(
            "/api/community/party/members/{id}",
            delete(remove_from_party),
        )
        .route("/api/community/party/leader", put(make_leader))
        .route("/api/community/party/squads", post(make_squad))
        .route(
            "/api/community/party/squads/{id}",
            put(change_squad).delete(delete_squad),
        )
        .route(
            "/api/community/party/members/{id}/squad",
            put(move_to_squad),
        )
        .route("/api/community/hauls/{id}/party", post(join_party_of_haul))
}

pub type NewsAnswer = Result<Json<Option<Told>>, ApiError>;

async fn read_news(Extension(community): Extension<Community>) -> Json<Option<Told>> {
    Json(community.news())
}

#[derive(Deserialize, Serialize)]
struct VisibleRequest {
    visible: bool,
}

async fn set_visible(
    Extension(community): Extension<Community>,
    Json(request): Json<VisibleRequest>,
) -> NewsAnswer {
    let work = community.clone();
    finish(async move {
        let key = work.key().await?;
        let live = &work.0.live;
        let asked = live.states();
        let path = "/v1/live/visible";
        let answer = work.act(Method::PUT, path, Some(&json!(request))).await;
        answer.map_err(|message| {
            if request.visible {
                message
            } else {
                // Whatever went wrong: nobody may believe that they are hidden.
                format!("{message} Others may still see that you're online.")
            }
        })?;
        live.correct(&key, asked, |last| {
            last.news.visible = Some(request.visible);
        });
        Ok(())
    })
    .await?;
    Ok(Json(community.news()))
}

/// Pass on something about the party. The server answers with the party as it
/// is then, or with nothing after leaving it, and so does this. What is kept may
/// be newer or older than that by now, and is left to the stream.
async fn ask_about_party(
    community: Community,
    method: Method,
    path: String,
    body: Option<Value>,
) -> Result<Json<Option<Told>>, Trouble> {
    finish_or_trouble(async move {
        let key = community.key_or_trouble().await?;
        let live = &community.0.live;
        let asked = live.states();
        let answer = community.act_with(&key, method, &path, body.as_ref());
        let party = match answer.await? {
            Value::Null => None,
            answer => {
                let party = serde_json::from_value::<Party>(answer).ok();
                let party = party.and_then(Party::checked);
                Some(party.ok_or_else(|| unexpected(&key.address))?)
            }
        };
        live.correct(&key, asked, |last| {
            let code = |party: &Option<Party>| party.as_ref().map(|party| party.code.clone());
            if code(&party) != code(&last.news.party) {
                // A card is only for the party that the player is in.
                *live.accepted() = None;
            }
            last.news.party.clone_from(&party);
            last.said = None;
        });
        Ok(Json(community.news_with(Some((key, party)))))
    })
    .await
}

async fn change_party(
    community: Community,
    method: Method,
    path: String,
    body: Option<Value>,
) -> NewsAnswer {
    let answer = ask_about_party(community, method, path, body).await;
    answer.map_err(|trouble| refused(trouble.into_message()))
}

async fn make_party(Extension(community): Extension<Community>) -> NewsAnswer {
    change_party(community, Method::POST, "/v1/party".into(), None).await
}

async fn leave_party(Extension(community): Extension<Community>) -> NewsAnswer {
    change_party(community, Method::DELETE, "/v1/party".into(), None).await
}

#[derive(Deserialize, Serialize)]
struct JoinRequest {
    code: String,
}

async fn join_party(
    Extension(community): Extension<Community>,
    Json(request): Json<JoinRequest>,
) -> NewsAnswer {
    if request.code.len() > NAME_LIMIT {
        return Err(refused("That is too long for a party's code.".into()));
    }
    let body = Some(json!(request));
    change_party(community, Method::POST, "/v1/party/join".into(), body).await
}

/// What the player has agreed to.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Expected {
    Start,
    Join,
}

#[derive(Deserialize, Serialize)]
struct EnterRequest {
    expect: Option<Expected>,
}

/// Join the party of a haul, or start it: what the page expects, or whatever fits
/// if it doesn't say. It has to tell some refusals from others, as with hauls.
async fn join_party_of_haul(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
    request: Bytes,
) -> NewsAnswer {
    hauls::known_ids(&[&id])?;
    let request = hauls::read_if_any::<EnterRequest>(&request)?;
    // The server refuses null.
    let body = request.filter(|request| request.expect.is_some());
    let body = body.map(|request| json!(request));
    let path = format!("/v1/hauls/{id}/party");
    let answer = ask_about_party(community, Method::POST, path, body).await;
    answer.map_err(hauls::refuse)
}

async fn remove_from_party(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
) -> NewsAnswer {
    known(&id)?;
    let path = format!("/v1/party/members/{id}");
    change_party(community, Method::DELETE, path, None).await
}

#[derive(Deserialize, Serialize)]
struct LeaderRequest {
    id: String,
}

async fn make_leader(
    Extension(community): Extension<Community>,
    Json(request): Json<LeaderRequest>,
) -> NewsAnswer {
    known(&request.id)?;
    let body = Some(json!(request));
    change_party(community, Method::PUT, "/v1/party/leader".into(), body).await
}

#[derive(Deserialize, Serialize)]
struct NewSquadRequest {
    name: String,
}

#[derive(Deserialize, Serialize)]
struct SquadRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// `Some(None)` for a squad that nobody leads any more.
    #[serde(
        default,
        deserialize_with = "given",
        skip_serializing_if = "Option::is_none"
    )]
    lead: Option<Option<String>>,
}

/// Tells null from what was left out.
fn given<'de, D: Deserializer<'de>>(value: D) -> Result<Option<Option<String>>, D::Error> {
    Deserialize::deserialize(value).map(Some)
}

#[derive(Deserialize, Serialize)]
struct MoveRequest {
    /// Null for no squad. It can't be left out.
    #[serde(deserialize_with = "Option::deserialize")]
    squad: Option<String>,
}

fn squad_name(name: &str) -> Result<(), ApiError> {
    if name.len() > NAME_LIMIT {
        return Err(refused("That is too long for a squad's name.".into()));
    }
    Ok(())
}

async fn make_squad(
    Extension(community): Extension<Community>,
    Json(request): Json<NewSquadRequest>,
) -> NewsAnswer {
    squad_name(&request.name)?;
    let body = Some(json!(request));
    change_party(community, Method::POST, "/v1/party/squads".into(), body).await
}

async fn change_squad(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
    Json(request): Json<SquadRequest>,
) -> NewsAnswer {
    known(&id)?;
    request.name.as_deref().map_or(Ok(()), squad_name)?;
    request.lead.iter().flatten().try_for_each(|id| known(id))?;
    let path = format!("/v1/party/squads/{id}");
    change_party(community, Method::PUT, path, Some(json!(request))).await
}

async fn delete_squad(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
) -> NewsAnswer {
    known(&id)?;
    let path = format!("/v1/party/squads/{id}");
    change_party(community, Method::DELETE, path, None).await
}

async fn move_to_squad(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
    Json(request): Json<MoveRequest>,
) -> NewsAnswer {
    known(&id)?;
    request.squad.iter().try_for_each(|id| known(id))?;
    let path = format!("/v1/party/members/{id}/squad");
    change_party(community, Method::PUT, path, Some(json!(request))).await
}
