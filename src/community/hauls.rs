//! Hauls of the community: what members have posted, and who flies which part.
//!
//! The page reads what the server said last, which is kept in memory only, and
//! never waits long for the server. The server is asked while the page wants to
//! know, and then only if something may have changed. What the player has done of
//! a claimed part is told by `progress`, whether the page is open or not.
pub mod progress;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path},
    http::{Method, StatusCode},
    routing::{delete, get, post, put},
};
use hyper::body::Bytes;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex as AsyncMutex, watch},
    time::{Instant, sleep_until, timeout},
};

use super::{
    ApiError, Community, Key, RECHECK, Trouble, WHOLE, finish_or_trouble, is_id,
    live::{Heard, wait_after},
    plain, request,
    share::{changed, fingerprint},
    unexpected,
};
use crate::{
    feedback::words::Community as Private,
    settings::HaulProgress,
    shared_plan::{Claim, Current, SharedPlan},
    telemetry::SHARED_TELEMETRY,
};

/// Without a live connection, the server is asked again no sooner than this.
pub const ASK_EVERY: Duration = Duration::from_millis(if cfg!(test) { 1_000 } else { 60_000 });
/// News that others cause is fetched no more often than this.
pub const NEWS_EVERY: Duration = Duration::from_millis(if cfg!(test) { 700 } else { 5_000 });
/// For so long after the page has asked, news is fetched before it asks again.
pub(super) const INTEREST: Duration = Duration::from_secs(10 * 60);
/// How long the page may wait for an answer that is on its way.
pub(super) const MOMENT: Duration = Duration::from_secs(1);
/// What the server takes in one request. A mission holds more than is sent.
const POST_LIMIT: usize = 128 * 1024;
const MISSION_LIMIT: usize = 2 * POST_LIMIT;
/// Several times what the server has room for.
pub const OPEN_LIMIT: usize = 1_000;
pub const CLOSED_LIMIT: usize = 500;
pub const PART_LIMIT: usize = 200;
pub const STOP_LIMIT: usize = 50;
pub const ENTRY_LIMIT: usize = 50;
/// The longest list the server can send has 250 hauls, with twelve places each
/// and names that take four bytes for each letter: about 1.6 MB.
const BOARD_LIMIT: u64 = 4 * 1024 * 1024;
/// How many whole hauls are kept, and how much text they may have in all. A
/// player can hold parts in 200 open hauls with up to 160 KB each.
pub const WHOLE_LIMIT: usize = if cfg!(test) { 30 } else { 300 };
pub const WHOLE_BYTES: usize = if cfg!(test) { 2 } else { 40 } * 1024 * 1024;
/// How many places a summary names.
const PLACES: usize = 6;
/// How many others a part has seats for.
const SEAT_LIMIT: u8 = 7;
/// Several times as many free parts as the server lists. It keeps their text
/// within 2 MiB, which can be several times that as JSON.
pub const FREE_LIMIT: usize = 2_000;
const FREE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub(super) struct Person {
    pub(super) id: String,
    pub(super) name: String,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
struct Place {
    id: String,
    name: String,
}

#[derive(Clone, Deserialize, Serialize)]
struct Cargo {
    commodity: String,
    /// In SCU. `None` if nobody knows.
    amount: Option<u32>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Boxes {
    size: u32,
    count: u32,
}

#[derive(Clone, Deserialize, Serialize)]
struct Stop {
    place: Place,
    cargo: Vec<Cargo>,
    boxes: Vec<Boxes>,
    done: bool,
}

/// Who has taken a seat beside the holder of a part, and what they do there.
#[derive(Clone, Deserialize, Serialize)]
struct Mate {
    id: String,
    name: String,
    role: String,
}

#[derive(Clone, Deserialize, Serialize)]
struct Part {
    id: String,
    holder: Option<Person>,
    /// Only told to the holder and their crew.
    claim: Option<String>,
    /// How many the holder would like along. Servers from before 0.11.0 say
    /// nothing about this, nor about the crew.
    #[serde(skip_serializing_if = "Option::is_none")]
    seats: Option<u8>,
    /// In the order they joined.
    #[serde(skip_serializing_if = "Option::is_none")]
    crew: Option<Vec<Mate>>,
    pickups: Vec<Stop>,
    deliveries: Vec<Stop>,
}

/// The game's own name for a contract.
#[derive(Clone, Deserialize, Serialize)]
struct Contract {
    id: String,
    definition: Option<String>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Delivered,
    Cancelled,
}

#[derive(Clone, Deserialize, Serialize)]
struct Haul {
    /// None of the page's business.
    #[serde(skip_serializing)]
    epoch: String,
    id: String,
    version: u64,
    title: String,
    note: Option<String>,
    contract: Option<Contract>,
    poster: Option<Person>,
    posted_at: u64,
    closed_at: Option<u64>,
    outcome: Option<Outcome>,
    parts: Vec<Part>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Summary {
    id: String,
    version: u64,
    title: String,
    poster: Option<Person>,
    posted_at: u64,
    closed_at: Option<u64>,
    outcome: Option<Outcome>,
    scu: Option<u64>,
    from: Vec<Place>,
    to: Vec<Place>,
    parts: u32,
    free: u32,
    picked_up: u32,
    delivered: u32,
    mine: u32,
    /// Open seats. Like `crewed`, not said by servers that know no crews.
    #[serde(skip_serializing_if = "Option::is_none")]
    seats: Option<u64>,
    /// How many parts the reader is in the crew of.
    #[serde(skip_serializing_if = "Option::is_none")]
    crewed: Option<u32>,
}

/// A part that nobody has claimed, with what it belongs to.
#[derive(Deserialize, Serialize)]
struct FreePart {
    haul: String,
    title: String,
    poster: Option<Person>,
    /// Which of the haul's parts it is, counted from 1.
    number: u32,
    of: u32,
    part: Part,
}

#[derive(Deserialize)]
struct FreeList {
    revision: u64,
    parts: Vec<FreePart>,
}

/// What the server lists, newest first.
#[derive(Deserialize)]
struct Board {
    /// Another one after each time the server was restored from a backup.
    /// Versions can only be compared within one.
    epoch: String,
    revision: u64,
    open: Vec<Summary>,
    closed: Vec<Summary>,
}

/// Text from the server that has to say something.
pub(super) fn text(text: &str, limit: usize, otherwise: &str) -> String {
    let text = plain(text, limit);
    if text.is_empty() {
        otherwise.into()
    } else {
        text
    }
}

pub(super) fn check_epoch(epoch: &mut String) -> bool {
    *epoch = plain(epoch, 100);
    !epoch.is_empty()
}

pub(super) fn all_differ<'a>(ids: impl Iterator<Item = &'a String>) -> bool {
    let mut known = HashSet::new();
    ids.into_iter().all(|id| known.insert(id))
}

/// Each `check` cleans the text, and returns whether the rest can be used.
impl Person {
    pub(super) fn check(&mut self) -> bool {
        self.name = text(&self.name, 64, "Unnamed player");
        is_id(&self.id)
    }
}

impl Mate {
    /// The page knows what the roles are called. What can't be one is just
    /// "crew".
    fn check(&mut self) -> bool {
        self.name = text(&self.name, 64, "Unnamed player");
        let known = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
        if !(1..=32).contains(&self.role.len()) || !self.role.bytes().all(known) {
            self.role = "crew".into();
        }
        is_id(&self.id)
    }
}

impl Place {
    fn check(&mut self) -> bool {
        self.name = text(&self.name, 80, &self.id);
        let known = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
        (1..=80).contains(&self.id.len()) && self.id.bytes().all(known)
    }
}

impl Stop {
    fn check(&mut self) -> bool {
        for cargo in &mut self.cargo {
            cargo.commodity = text(&cargo.commodity, 80, "Cargo");
        }
        let amounts = |it: &Cargo| it.amount.is_none_or(|it| (1..=100_000).contains(&it));
        let boxes = |it: &Boxes| {
            matches!(it.size, 1 | 2 | 4 | 8 | 16 | 24 | 32) && (1..=10_000).contains(&it.count)
        };
        self.place.check()
            && self.cargo.len() <= ENTRY_LIMIT
            && self.boxes.len() <= ENTRY_LIMIT
            && self.cargo.iter().all(amounts)
            && self.boxes.iter().all(boxes)
    }
}

impl Part {
    fn check(&mut self, me: &str) -> bool {
        self.claim = (self.claim.take()).filter(|_| self.is_held_by(me) || self.is_crewed_by(me));
        let holder = self.holder.iter().map(|holder| &holder.id);
        let crew = self.crew.iter().flatten().map(|mate| &mate.id);
        let is_once_each = all_differ(holder.chain(crew));
        let crew_fits = self.crew.as_mut().is_none_or(|crew| {
            crew.len() <= usize::from(SEAT_LIMIT) && crew.iter_mut().all(Mate::check)
        });
        let mut stops = self.pickups.iter_mut().chain(&mut self.deliveries);
        is_id(&self.id)
            && is_once_each
            && crew_fits
            && self.seats.is_none_or(|seats| seats <= SEAT_LIMIT)
            && self.holder.as_mut().is_none_or(Person::check)
            && self.claim.as_deref().is_none_or(is_id)
            && stops.all(Stop::check)
            && self.pickups.len() <= STOP_LIMIT
            && self.deliveries.len() <= STOP_LIMIT
    }

    fn is_held_by(&self, me: &str) -> bool {
        self.holder.as_ref().is_some_and(|holder| holder.id == me)
    }

    fn is_crewed_by(&self, me: &str) -> bool {
        self.crew.iter().flatten().any(|mate| mate.id == me)
    }

    fn is_delivered(&self) -> bool {
        let mut stops = self.pickups.iter().chain(&self.deliveries);
        stops.all(|stop| stop.done)
    }

    /// Seats that somebody could still take.
    fn open_seats(&self) -> u64 {
        if self.holder.is_none() || self.is_delivered() {
            return 0;
        }
        let taken = self.crew.as_ref().map_or(0, Vec::len);
        u64::from(self.seats.unwrap_or(0)).saturating_sub(taken as u64)
    }
}

/// Whether what the server says about the end of a haul makes sense.
fn is_dated(version: u64, posted: u64, closed: Option<u64>, outcome: Option<Outcome>) -> bool {
    version <= WHOLE
        && posted <= WHOLE
        && closed.is_none_or(|at| at <= WHOLE)
        && closed.is_some() == outcome.is_some()
}

const UNTITLED: &str = "Untitled haul";

impl Haul {
    /// `None` for what no server should send to `me`.
    fn checked(mut self, me: &str) -> Option<Self> {
        self.title = text(&self.title, 100, UNTITLED);
        self.note = self.note.map(|note| plain(&note, 200));
        self.note.take_if(|note| note.is_empty());
        if let Some(contract) = &mut self.contract {
            contract.id = plain(&contract.id, 200);
            contract.definition = contract.definition.take().map(|it| plain(&it, 200));
        }
        self.contract.take_if(|contract| contract.id.is_empty());
        let usable = is_id(&self.id)
            && check_epoch(&mut self.epoch)
            && is_dated(self.version, self.posted_at, self.closed_at, self.outcome)
            && self.poster.as_mut().is_none_or(Person::check)
            && self.parts.len() <= PART_LIMIT
            && self.parts.iter_mut().all(|part| part.check(me))
            && all_differ(self.parts.iter().map(|part| &part.id));
        usable.then_some(self)
    }

    fn is_open(&self) -> bool {
        self.closed_at.is_none()
    }

    /// The part that the player flies by this claim, as its holder or in its
    /// crew, if they still do.
    fn part_of(&self, claim: &Claim) -> Option<&Part> {
        let mut parts = self.parts.iter();
        parts.find(|part| part.id == claim.part && part.claim.as_ref() == Some(&claim.claim))
    }

    /// Whether it is from the same time as this list, and not from before the
    /// server was restored.
    fn belongs_to(&self, board: &Board) -> bool {
        self.epoch == board.epoch
    }

    fn concerns(&self, me: &str) -> bool {
        self.poster.as_ref().is_some_and(|poster| poster.id == me)
            || (self.parts.iter()).any(|part| part.is_held_by(me) || part.is_crewed_by(me))
    }

    /// The same as the server would list, for as long as it hasn't yet.
    fn summary(&self, me: &str) -> Summary {
        let places = |stops: fn(&Part) -> &Vec<Stop>| {
            let mut places: Vec<Place> = Vec::new();
            for stop in self.parts.iter().flat_map(stops) {
                if places.len() < PLACES && !places.iter().any(|it| it.id == stop.place.id) {
                    places.push(stop.place.clone());
                }
            }
            places
        };
        let count = |counts: &dyn Fn(&Part) -> bool| {
            self.parts.iter().filter(|part| counts(part)).count() as u32
        };
        let all = |stops: &[Stop]| stops.iter().all(|stop| stop.done);
        let delivered = Part::is_delivered;
        let knows_crews = self.parts.iter().any(|part| part.crew.is_some());
        let open_seats = || {
            let parts = self.parts.iter().filter(|_| self.is_open());
            parts.map(Part::open_seats).sum()
        };
        // A part without pickups is on its way as soon as somebody has it.
        let picked_up = |part: &Part| {
            let begun = part.holder.is_some() || !part.pickups.is_empty();
            begun && all(&part.pickups) && !delivered(part)
        };
        let free = |part: &Part| part.holder.is_none() && !picked_up(part) && !delivered(part);
        let mut stops = self.parts.iter().flat_map(|part| &part.deliveries);
        // What isn't said at all isn't known either.
        let scu = stops.try_fold(0, |sum, stop| {
            let amounts = stop.cargo.iter().map(|cargo| cargo.amount.map(u64::from));
            let here = amounts.sum::<Option<u64>>()?;
            (!stop.cargo.is_empty()).then_some(sum + here)
        });
        Summary {
            id: self.id.clone(),
            version: self.version,
            title: self.title.clone(),
            poster: self.poster.clone(),
            posted_at: self.posted_at,
            closed_at: self.closed_at,
            outcome: self.outcome,
            scu: scu.filter(|scu| *scu > 0),
            from: places(|part| &part.pickups),
            to: places(|part| &part.deliveries),
            parts: self.parts.len() as u32,
            free: count(&free),
            picked_up: count(&picked_up),
            delivered: count(&delivered),
            mine: count(&|part| part.is_held_by(me)),
            seats: knows_crews.then(open_seats),
            crewed: knows_crews.then(|| count(&|part| part.is_crewed_by(me))),
        }
    }
}

impl Summary {
    fn check(&mut self) -> bool {
        self.title = text(&self.title, 100, UNTITLED);
        let mut places = self.from.iter_mut().chain(&mut self.to);
        is_id(&self.id)
            && is_dated(self.version, self.posted_at, self.closed_at, self.outcome)
            && self.poster.as_mut().is_none_or(Person::check)
            && self.scu.is_none_or(|scu| scu <= WHOLE)
            && self.seats.is_none_or(|seats| seats <= WHOLE)
            && places.all(Place::check)
            && self.from.len() <= ENTRY_LIMIT
            && self.to.len() <= ENTRY_LIMIT
    }
}

impl FreePart {
    fn check(&mut self, me: &str) -> bool {
        self.title = text(&self.title, 100, UNTITLED);
        is_id(&self.haul)
            && self.poster.as_mut().is_none_or(Person::check)
            && (1..=self.of).contains(&self.number)
            && self.of as usize <= PART_LIMIT
            && self.part.holder.is_none()
            && self.part.check(me)
    }
}

impl FreeList {
    fn checked(mut self, me: &str) -> Option<Self> {
        let usable = self.revision <= WHOLE
            && self.parts.len() <= FREE_LIMIT
            && self.parts.iter_mut().all(|part| part.check(me))
            && all_differ(self.parts.iter().map(|free| &free.part.id));
        usable.then_some(self)
    }
}

impl Board {
    /// Whether the server knows crews, as far as the list can tell.
    fn knows_crews(&self) -> bool {
        self.all().any(|haul| haul.seats.is_some())
    }

    fn checked(mut self) -> Option<Self> {
        let usable = self.revision <= WHOLE
            && check_epoch(&mut self.epoch)
            && self.open.len() <= OPEN_LIMIT
            && self.closed.len() <= CLOSED_LIMIT
            && self.open.iter_mut().all(Summary::check)
            && self.closed.iter_mut().all(Summary::check)
            && self.open.iter().all(|it| it.closed_at.is_none())
            && self.closed.iter().all(|it| it.closed_at.is_some())
            && all_differ(self.all().map(|it| &it.id));
        usable.then_some(self)
    }

    fn all(&self) -> impl Iterator<Item = &Summary> {
        self.open.iter().chain(&self.closed)
    }

    /// Put in what is known of a haul, unless the list already has it.
    fn place(&mut self, haul: Summary) {
        let listed = self.all().find(|it| it.id == haul.id);
        let known = listed.map(|it| it.version);
        // Closed long ago, or already there.
        if known.map_or(haul.closed_at.is_some(), |known| known >= haul.version) {
            return;
        }
        for list in [&mut self.open, &mut self.closed] {
            list.retain(|it| it.id != haul.id);
        }
        let list = match haul.closed_at {
            None => &mut self.open,
            Some(_) => &mut self.closed,
        };
        let date = |it: &Summary| it.closed_at.unwrap_or(it.posted_at);
        let at = list.iter().position(|it| date(it) <= date(&haul));
        list.insert(at.unwrap_or(list.len()), haul);
    }
}

/// When the server may be asked again after something went wrong.
#[derive(Default)]
pub(super) struct Rest {
    failures: u32,
    pub(super) until: Option<Instant>,
}

impl Rest {
    pub(super) fn failed(&mut self, asked: Option<Duration>) {
        self.failures += 1;
        let wait = wait_after(self.failures).max(asked.unwrap_or_default());
        self.until = Some(Instant::now() + wait);
    }
}

#[derive(Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    Unsupported,
    SignedOut,
    #[default]
    Loading,
    Unreachable,
    Ready,
}

/// All that is known for one sign-in.
#[derive(Default)]
struct Data {
    /// Whom it is for, so that nobody else is ever shown it.
    key: Option<Key>,
    /// What the missions of that account carry in the plan. `None` until the
    /// first whole haul has come.
    account: Option<String>,
    /// The last live connection that was noticed.
    stream: u64,
    phase: Phase,
    board: Option<Board>,
    /// Whole hauls by their ID: those that concern the player, and others that
    /// the page has looked at since the last list.
    whole: HashMap<String, Haul>,
    /// How long each of them is.
    lengths: HashMap<String, usize>,
    /// Those that came after the server was last asked for the list.
    fresh: HashSet<String>,
    /// Hauls that the plan still has, but the server hasn't.
    gone: HashSet<String>,
    /// Those there was no room for.
    left_out: HashSet<String>,
    /// The last revision that the live connection told of.
    heard: Option<u64>,
    /// The server's last known epoch, and whether that is sure to be the one it
    /// has now.
    epoch: Option<String>,
    is_epoch_sure: bool,
    /// When the page last wanted to know, and when the server was last asked.
    asked: Option<Instant>,
    tried: Option<Instant>,
    /// The player has changed something since the list came.
    dirty: bool,
    /// For which revision, told over which connection, the list came.
    answered: Option<(u64, u64)>,
    rest: Rest,
    reports: progress::Reports,
    /// What the plan had when it was last settled with the server, for every
    /// account. It outlasts the sign-in and the app.
    settled: BTreeMap<Claim, HaulProgress>,
    /// What the settings have of that.
    saved: Vec<HaulProgress>,
    offers: progress::Offers,
}

#[derive(PartialEq)]
pub(super) enum Due {
    Now,
    At(Instant),
    Never,
}

impl Data {
    /// Start anew if this is another sign-in.
    fn follow(&mut self, key: Option<&Key>) {
        if self.key.as_ref() != key {
            *self = Self {
                key: key.cloned(),
                settled: std::mem::take(&mut self.settled),
                saved: std::mem::take(&mut self.saved),
                ..Self::default()
            };
        }
    }

    /// Note what the live connection says.
    fn hear(&mut self, heard: Option<Heard>) {
        let Some(heard) = heard else {
            return;
        };
        if heard.stream != self.stream {
            // Whatever went wrong before, it may work now.
            self.stream = heard.stream;
            self.rest = Rest::default();
            self.reports.retry();
            if self.heard != heard.hauls {
                // The server may have been restored from a backup.
                self.is_epoch_sure = false;
            }
        }
        self.heard = heard.hauls;
        if heard.hauls.is_none() {
            self.phase = Phase::Unsupported;
            self.board = None;
            self.keep_whole(|_| false);
        } else if self.phase == Phase::Unsupported && self.rest.until.is_none() {
            self.phase = Phase::Loading;
        }
    }

    /// Note the epoch of an answer. After a restore, everything may be different.
    fn meet(&mut self, epoch: &str) {
        self.is_epoch_sure = true;
        if self.epoch.as_deref() == Some(epoch) {
            return;
        }
        if self.epoch.replace(epoch.into()).is_some() {
            self.gone.clear();
            self.left_out.clear();
            self.offers.clear();
            self.reports.start_over();
        }
    }

    /// Whether the server has to be asked for the list. `planned` are the hauls
    /// in the plan.
    fn due(&self, heard: Option<Heard>, planned: &HashSet<String>) -> Due {
        let now = Instant::now();
        let Some(asked) = self.asked.filter(|at| now.duration_since(*at) < INTEREST) else {
            return Due::Never;
        };
        let mut at = self.rest.until;
        match heard {
            Some(Heard { hauls: None, .. }) => return Due::Never,
            Some(Heard {
                stream,
                hauls: Some(revision),
                ..
            }) => {
                let same_stream = self.answered.is_some_and(|(last, _)| last == stream);
                let behind = self.board.as_ref().is_none_or(|board| {
                    // The list can be ahead of what the stream has told so far.
                    board.revision < revision || (!same_stream && board.revision != revision)
                });
                let behind = behind && self.answered != Some((stream, revision));
                let board = self.board.as_ref().map(|board| &board.epoch);
                let behind = behind || (board.is_some() && board != self.epoch.as_ref());
                let unknown = |id: &String| {
                    let mut open = self.board.iter().flat_map(|board| &board.open);
                    !self.whole.contains_key(id)
                        && !self.gone.contains(id)
                        && !self.left_out.contains(id)
                        && !open.any(|haul| haul.id == *id)
                };
                if !self.dirty && self.phase == Phase::Ready {
                    if !behind && !planned.iter().any(unknown) {
                        return Due::Never;
                    }
                    // Many players can change something at the same time.
                    at = at.max(self.tried.map(|tried| tried + NEWS_EVERY));
                }
            }
            None => {
                if let Some(tried) = self.tried.filter(|_| !self.dirty) {
                    if asked <= tried {
                        return Due::Never;
                    }
                    at = at.max(Some(tried + ASK_EVERY));
                }
            }
        }
        match at {
            Some(at) if at > now => Due::At(at),
            _ => Due::Now,
        }
    }

    /// Take in a whole haul, unless a newer one is known. What the plan has said
    /// until now is compared with what was known until now.
    fn learn(&mut self, haul: &Haul, me: &str, plan: Option<&SharedPlan>) {
        let flown = plan.map(|plan| self.note_plan(plan));
        self.meet(&haul.epoch);
        if let Some(key) = &self.key {
            self.account = Some(fingerprint(&key.address, me));
        }
        let known = self.whole.get(&haul.id);
        if known.is_some_and(|known| known.epoch == haul.epoch && known.version > haul.version) {
            return;
        }
        self.reports.come_back(haul, me);
        if let Some(board) = self.board.as_mut().filter(|it| haul.belongs_to(it)) {
            board.place(haul.summary(me));
        }
        self.lengths.remove(&haul.id);
        self.whole.remove(&haul.id);
        let length = json!(haul).to_string().len();
        if self.has_room(length) {
            self.fresh.insert(haul.id.clone());
            self.lengths.insert(haul.id.clone(), length);
            self.whole.insert(haul.id.clone(), haul.clone());
        }
        if let Some(flown) = flown {
            self.agree_on(&haul.id, &flown);
        }
    }

    /// Only a server that means harm could ever fill it.
    fn has_room(&self, length: usize) -> bool {
        self.whole.len() < WHOLE_LIMIT
            && self.lengths.values().sum::<usize>() + length <= WHOLE_BYTES
    }

    fn keep_whole(&mut self, keep: impl Fn(&Haul) -> bool) {
        self.whole.retain(|_, haul| keep(haul));
        self.lengths.retain(|id, _| self.whole.contains_key(id));
    }
}

pub struct Hauls {
    plan: OnceLock<SharedPlan>,
    /// Told when there may be something to do.
    wake: watch::Sender<()>,
    /// Told when the server has been asked for the list.
    answered: watch::Sender<()>,
    data: Mutex<Data>,
    /// Held while something is saved, so that the last state is what stays.
    saving: Arc<AsyncMutex<()>>,
}

impl Default for Hauls {
    fn default() -> Self {
        Self {
            plan: OnceLock::new(),
            wake: watch::Sender::new(()),
            answered: watch::Sender::new(()),
            data: Mutex::default(),
            saving: Arc::default(),
        }
    }
}

impl Hauls {
    pub fn wake(&self) {
        self.wake.send_replace(());
    }

    fn data(&self) -> MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The hauls in the plan that belong to this account.
    fn planned(&self, account: &str) -> HashSet<String> {
        let flown = self.plan.get().map(SharedPlan::flown);
        let claims = flown.into_iter().flat_map(|flown| flown.parts.into_keys());
        claims
            .filter(|claim| claim.server == account && is_id(&claim.id))
            .map(|claim| claim.id)
            .collect()
    }
}

/// What the page is told.
#[derive(Serialize)]
struct Shown {
    state: Phase,
    /// What the missions of this account carry in the plan.
    server: Option<String>,
    me: Option<String>,
    manage: bool,
    revision: Option<u64>,
    open: Vec<Summary>,
    closed: Vec<Summary>,
    /// Whether the server knows crews.
    crews: bool,
    mine: Vec<Haul>,
    unsent: usize,
    /// Whether what only the game's telemetry says may be posted.
    shared_telemetry: bool,
    /// Left out if there is nothing.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    elsewhere: Vec<progress::Elsewhere>,
}

/// The free parts as the page is told of them.
#[derive(Serialize)]
struct FreeShown {
    state: Phase,
    revision: Option<u64>,
    parts: Vec<FreePart>,
}

#[derive(Clone, Copy)]
enum Job {
    /// Keep the list up to date for the page.
    Board,
    /// Tell the server what the player has done.
    Progress,
    /// Save what has to be told later, even while the server is slow.
    Keep,
}

/// Everything that can give a job something to do.
pub(super) struct Ears {
    pub(super) wake: Option<watch::Receiver<()>>,
    pub(super) news: Option<watch::Receiver<()>>,
    pub(super) plan: Option<watch::Receiver<Current>>,
}

impl Ears {
    /// Wait for news, or until `again`.
    pub(super) async fn wait(&mut self, again: Option<Instant>) {
        let again = async {
            match again {
                Some(at) => sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = again => {}
            () = changed(&mut self.wake) => {}
            () = changed(&mut self.news) => {}
            () = changed(&mut self.plan) => {}
        }
    }
}

/// Do one of the jobs for as long as the companion runs.
async fn follow(community: Community, plan: SharedPlan, job: Job) {
    let mut ears = Ears {
        wake: Some(community.0.hauls.wake.subscribe()),
        news: Some(community.0.live.watch()),
        plan: Some(plan.watch()),
    };
    loop {
        let again = match community.signed_in_as() {
            _ if matches!(job, Job::Keep) => {
                community.keep_settled().await;
                None
            }
            Some((key, me)) => {
                let work = async {
                    match job {
                        Job::Board => community.keep_board(&key, &me).await,
                        Job::Progress => community.report_progress(&key, &me, &plan).await,
                        Job::Keep => None,
                    }
                };
                tokio::select! {
                    again = work => again,
                    // A slow server must not hold up whoever signs in next.
                    () = community.signed_in_otherwise(&key) => Some(Instant::now()),
                }
            }
            None => {
                community.0.hauls.data().follow(None);
                None
            }
        };
        ears.wait(again).await;
    }
}

impl Community {
    /// Look after the hauls that the player posts and flies. Their progress is
    /// read from the plan.
    pub fn haul(&self, plan: &SharedPlan) {
        if self.0.hauls.plan.set(plan.clone()).is_ok() {
            self.remember_settled(plan);
            for job in [Job::Board, Job::Progress, Job::Keep] {
                tokio::spawn(follow(self.clone(), plan.clone(), job));
            }
        }
    }

    /// Whether the server is known to be from before there were hauls.
    pub(super) fn lacks_hauls(&self) -> bool {
        let Some(key) = self.current_key() else {
            return false;
        };
        let known = self.0.live.knows_hauls(&key);
        let data = self.hauls_for(&key);
        known.map_or_else(
            || data.is_some_and(|data| data.phase == Phase::Unsupported),
            |known| !known,
        )
    }

    /// The names of everybody who has posted or flies one of the hauls, and what
    /// the hauls are called.
    pub(super) fn add_words_of_hauls(&self, key: &Key, known: &mut Private) {
        let Some(data) = self.hauls_for(key) else {
            return;
        };
        let listed = || data.board.iter().flat_map(Board::all);
        let posters = listed().filter_map(|haul| haul.poster.as_ref());
        let whole = data.whole.values().flat_map(|haul| {
            let holders = haul.parts.iter().filter_map(|part| part.holder.as_ref());
            haul.poster.iter().chain(holders)
        });
        let crews = data.whole.values().flat_map(|haul| {
            let mates = haul.parts.iter().filter_map(|part| part.crew.as_ref());
            mates.flatten().map(|mate| &mate.name)
        });
        let names = posters.chain(whole).map(|person| &person.name);
        let names: HashSet<_> = names.chain(crews).collect();
        known.members.extend(names.into_iter().cloned());
        let titles = listed().map(|haul| &haul.title);
        let titles: HashSet<_> = titles
            .chain(data.whole.values().map(|haul| &haul.title))
            .collect();
        known.titles.extend(titles.into_iter().cloned());
    }

    pub(super) async fn signed_in_otherwise(&self, key: &Key) {
        let mut wake = self.0.hauls.wake.subscribe();
        while self.current_key().as_ref() == Some(key) && wake.changed().await.is_ok() {}
    }

    /// What is known for this sign-in, unless it is another one by now.
    fn hauls_for(&self, key: &Key) -> Option<MutexGuard<'_, Data>> {
        if self.current_key().as_ref() != Some(key) {
            return None;
        }
        let mut data = self.0.hauls.data();
        data.follow(Some(key));
        Some(data)
    }

    /// Quietly, like everything here that the player hasn't asked for: nothing
    /// that goes wrong with it says anything about the sign-in.
    async fn whole_haul(&self, key: &Key, me: &str, id: &str) -> Result<Haul, Trouble> {
        let path = format!("/v1/hauls/{id}");
        let haul: Haul = self
            .read(&key.address, Method::GET, &path, Some(key), None)
            .await?;
        let haul = haul.checked(me).filter(|haul| haul.id == id);
        haul.ok_or_else(|| unexpected(&key.address))
    }

    /// Ask for the list if there is a reason to. Returns when to look again if
    /// nothing changes until then.
    async fn keep_board(&self, key: &Key, me: &str) -> Option<Instant> {
        let planned = self.0.hauls.planned(&fingerprint(&key.address, me));
        let heard = self.0.live.heard(key);
        {
            let mut data = self.hauls_for(key)?;
            data.hear(heard);
            match data.due(heard, &planned) {
                Due::Now => {}
                Due::At(at) => return Some(at),
                Due::Never => return None,
            }
            data.dirty = false;
            data.fresh.clear();
        }
        let answer = self.ask_for_board(key, me, &planned).await;
        // There may be progress to be sent again.
        self.0.hauls.wake();
        {
            let mut data = self.hauls_for(key)?;
            let data = &mut *data;
            data.tried = Some(Instant::now());
            match answer {
                Ok((mut board, wanted)) => {
                    let missing =
                        |id: &String| !data.whole.contains_key(id) && !data.gone.contains(id);
                    data.left_out = wanted.iter().filter(|id| missing(id)).cloned().collect();
                    // What came meanwhile may be newer than the list. Anything
                    // older would be wrong by now.
                    let fresh = std::mem::take(&mut data.fresh);
                    data.keep_whole(|haul| {
                        let mut listed = board.all().filter(|it| it.id == haul.id);
                        wanted.contains(&haul.id)
                            || (fresh.contains(&haul.id)
                                && haul.belongs_to(&board)
                                && listed.all(|it| it.version <= haul.version))
                    });
                    for haul in data.whole.values() {
                        if fresh.contains(&haul.id) && haul.belongs_to(&board) {
                            board.place(haul.summary(me));
                        }
                    }
                    data.board = Some(board);
                    data.phase = Phase::Ready;
                    data.rest = Rest::default();
                    data.answered = heard.and_then(|it| Some((it.stream, it.hauls?)));
                }
                Err(trouble) if trouble.code() == "not_found" => {
                    data.phase = Phase::Unsupported;
                    data.board = None;
                    data.keep_whole(|_| false);
                    data.rest.failed(Some(RECHECK));
                }
                Err(trouble) => {
                    data.phase = Phase::Unreachable;
                    data.rest.failed(trouble.wait());
                }
            }
        }
        self.0.hauls.answered.send_replace(());
        Some(Instant::now())
    }

    /// The list, once all the hauls that concern the player are known as well.
    /// Returns their IDs too.
    async fn ask_for_board(
        &self,
        key: &Key,
        me: &str,
        planned: &HashSet<String>,
    ) -> Result<(Board, HashSet<String>), Trouble> {
        let request = request(&key.address, Method::GET, "/v1/hauls", Some(key), None);
        let asking = self.send(&key.address, Some(key), request, BOARD_LIMIT);
        let board = serde_json::from_value::<Board>(asking.await?).ok();
        let board = board.and_then(Board::checked);
        let board = board.ok_or_else(|| unexpected(&key.address))?;
        let mut wanted: HashMap<String, Option<u64>> = HashMap::new();
        for haul in &board.open {
            let posted = haul.poster.as_ref().is_some_and(|poster| poster.id == me);
            if posted || haul.mine > 0 || haul.crewed.is_some_and(|it| it > 0) {
                wanted.insert(haul.id.clone(), Some(haul.version));
            }
        }
        for id in planned {
            if !board.open.iter().any(|haul| haul.id == *id) {
                let listed = board.closed.iter().find(|haul| haul.id == *id);
                wanted.insert(id.clone(), listed.map(|haul| haul.version));
            }
        }
        if let Some(mut data) = self.hauls_for(key) {
            let data = &mut *data;
            data.meet(&board.epoch);
            let fresh = std::mem::take(&mut data.fresh);
            data.keep_whole(|haul| wanted.contains_key(&haul.id) || fresh.contains(&haul.id));
            data.fresh = fresh;
        }
        // Should there not be room for all, those in the plan matter most.
        let mut order: Vec<_> = wanted.iter().collect();
        order.sort_by_key(|(id, _)| (!planned.contains(*id), *id));
        for (id, version) in order {
            let known = {
                let Some(data) = self.hauls_for(key) else {
                    break;
                };
                let whole = data.whole.get(id).filter(|haul| haul.belongs_to(&board));
                // A closed haul doesn't change any more.
                whole.is_some_and(|haul| version.map_or(!haul.is_open(), |it| haul.version >= it))
                    || data.gone.contains(id)
                    || (whole.is_none() && !data.has_room(0))
            };
            if known {
                continue;
            }
            let answer = self.whole_haul(key, me, id).await;
            let Some(mut data) = self.hauls_for(key) else {
                break;
            };
            match answer {
                Ok(haul) => {
                    data.learn(&haul, me, self.0.hauls.plan.get());
                    if !data.whole.contains_key(id) {
                        break;
                    }
                }
                Err(trouble) if trouble.code() == "not_found" => {
                    data.keep_whole(|haul| haul.id != *id);
                    data.gone.insert(id.clone());
                }
                Err(trouble) => return Err(trouble),
            }
        }
        Ok((board, wanted.into_keys().collect()))
    }

    /// The page would like to know. Give what is on its way a moment.
    async fn look_at_hauls(&self) {
        let Some((key, me)) = self.signed_in_as() else {
            return;
        };
        if self.0.hauls.plan.get().is_none() {
            return;
        }
        let account = fingerprint(&key.address, &me);
        let due = || {
            let planned = self.0.hauls.planned(&account);
            let heard = self.0.live.heard(&key);
            let data = self.hauls_for(&key);
            data.map_or(Due::Never, |data| data.due(heard, &planned))
        };
        let mut answered = self.0.hauls.answered.subscribe();
        if let Some(mut data) = self.hauls_for(&key) {
            data.asked = Some(Instant::now());
        }
        if due() != Due::Never {
            self.0.hauls.wake();
        }
        let waiting = async { while due() == Due::Now && answered.changed().await.is_ok() {} };
        let _ = timeout(MOMENT, waiting).await;
    }

    /// What there is to show, without causing anything.
    #[cfg(test)]
    pub fn shown(&self) -> Value {
        json!(self.shown_hauls())
    }

    /// How often in a row it has failed to tell the server of one part, and how
    /// often that was reason to leave all of them alone.
    #[cfg(test)]
    pub fn failures(&self) -> (u32, u32) {
        self.0.hauls.data().reports.failures()
    }

    fn shown_hauls(&self) -> Shown {
        let session = {
            let state = self.state();
            let session = state.session.as_ref().filter(|_| state.attempt.is_none());
            session.map(|session| (session.key.clone(), session.account.clone()))
        };
        let mut shown = Shown {
            state: Phase::SignedOut,
            server: None,
            me: None,
            manage: false,
            revision: None,
            open: Vec::new(),
            closed: Vec::new(),
            crews: false,
            mine: Vec::new(),
            unsent: 0,
            shared_telemetry: SHARED_TELEMETRY,
            elsewhere: Vec::new(),
        };
        let Some((key, account)) = session else {
            return shown;
        };
        let me = account.id;
        shown.state = Phase::Loading;
        let may = |it: &Vec<String>| it.iter().any(|it| it == "manage_hauls");
        shown.manage = account.role == "owner" || account.permissions.as_ref().is_some_and(may);
        // With the keyring still locked, this much is known.
        shown.server = self.account();
        let ours = shown.server.clone().unwrap_or_default();
        shown.me = Some(me.clone());
        let Some(mut data) = key.and_then(|key| {
            let heard = self.0.live.heard(&key);
            let mut data = self.hauls_for(&key)?;
            data.hear(heard);
            Some(data)
        }) else {
            return shown;
        };
        let data = &mut *data;
        shown.state = data.phase;
        if let Some(plan) = self.0.hauls.plan.get() {
            let flown = data.note_plan(plan);
            shown.unsent = data.unsent(&flown, &ours).count();
            shown.elsewhere = data.elsewhere(&flown, &ours);
        }
        if let Some(board) = &data.board {
            shown.revision = Some(board.revision);
            shown.crews = board.knows_crews();
            shown.open.clone_from(&board.open);
            shown.closed.clone_from(&board.closed);
            let planned = self.0.hauls.planned(&ours);
            let mine = data.whole.values().filter(|haul| {
                if haul.is_open() {
                    haul.concerns(&me)
                } else {
                    planned.contains(&haul.id)
                }
            });
            shown.mine = mine.cloned().collect();
            (shown.mine).sort_by(|a, b| (b.posted_at, &b.id).cmp(&(a.posted_at, &a.id)));
        }
        shown
    }

    /// The parts that nobody has claimed, for the page to say which of them
    /// would suit the player. That is worked out there: nothing about their
    /// route, ship or place is sent. Every time the page asks, the server is.
    async fn free_parts(&self) -> FreeShown {
        let nothing = |state| FreeShown {
            state,
            revision: None,
            parts: Vec::new(),
        };
        if self.lacks_hauls() {
            return nothing(Phase::Unsupported);
        }
        let Some((key, me)) = self.signed_in_as() else {
            // With the keyring still locked, it isn't known yet.
            return nothing(match self.account() {
                Some(_) => Phase::Loading,
                None => Phase::SignedOut,
            });
        };
        let path = "/v1/hauls/free-parts";
        let asking = request(&key.address, Method::GET, path, Some(&key), None);
        let answer = self.send(&key.address, Some(&key), asking, FREE_BYTES);
        let answer = answer.await.and_then(|answer| {
            let list = serde_json::from_value::<FreeList>(answer).ok();
            let list = list.and_then(|list| list.checked(&me));
            list.ok_or_else(|| unexpected(&key.address))
        });
        // Whoever has signed in meanwhile gets nothing of this.
        if self.current_key().as_ref() != Some(&key) {
            return nothing(Phase::SignedOut);
        }
        match answer {
            Ok(list) => FreeShown {
                state: Phase::Ready,
                revision: Some(list.revision),
                parts: list.parts,
            },
            Err(trouble) if trouble.code() == "not_found" => nothing(Phase::Unsupported),
            Err(_) => nothing(Phase::Unreachable),
        }
    }

    /// Ask something about one haul for the page. The answer is that haul.
    async fn ask_about_haul(
        &self,
        method: Method,
        id: Option<&str>,
        rest: &str,
        body: Option<&Value>,
    ) -> Result<Haul, Trouble> {
        let key = self.key_or_trouble().await?;
        let me = self.signed_in_as().map(|(_, me)| me).unwrap_or_default();
        let is_change = method != Method::GET;
        // A part given back or freed, or a seat left: a claim may be over.
        let may_end = method == Method::DELETE;
        let path = match id {
            Some(id) => format!("/v1/hauls/{id}{rest}"),
            None => "/v1/hauls".into(),
        };
        let answer = self.act_with(&key, method, &path, body).await;
        let answer = answer.and_then(|answer| {
            let haul = serde_json::from_value::<Haul>(answer).ok();
            haul.and_then(|haul| haul.checked(&me))
                .filter(|haul| id.is_none_or(|id| haul.id == id))
                .ok_or_else(|| unexpected(&key.address))
        });
        let mut is_restored = false;
        if let Some(mut data) = self.hauls_for(&key) {
            if let Ok(haul) = &answer {
                is_restored = data.epoch.as_ref() != Some(&haul.epoch);
                data.learn(haul, &me, self.0.hauls.plan.get());
                if may_end && let Some(plan) = self.0.hauls.plan.get() {
                    data.give_back(plan, &key, &me, haul);
                }
            }
            // Also after a failure: something else may be so than the page shows.
            data.dirty |= is_change;
        }
        if is_change || is_restored {
            self.0.hauls.wake();
        }
        answer
    }
}

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route(
            "/api/community/hauls",
            get(read_hauls)
                .post(post_haul)
                .layer(DefaultBodyLimit::max(MISSION_LIMIT)),
        )
        .route("/api/community/hauls/free-parts", get(read_free_parts))
        .route("/api/community/hauls/{id}", get(read_haul))
        .route(
            "/api/community/hauls/{id}/parts/{part}/seats",
            put(offer_seats),
        )
        .route(
            "/api/community/hauls/{id}/parts/{part}/crew",
            put(join_crew),
        )
        .route(
            "/api/community/hauls/{id}/parts/{part}/crew/{account}",
            delete(leave_crew),
        )
        .route(
            "/api/community/hauls/{id}/parts/{part}/claim",
            post(claim_part).delete(free_part),
        )
        .route("/api/community/hauls/{id}/close", put(close_haul))
}

type HaulAnswer = Result<Json<Haul>, ApiError>;

/// The page has to tell some refusals from others, so they come with their code.
pub fn refuse(trouble: Trouble) -> ApiError {
    let code = match trouble.code() {
        "" => "unreachable".into(),
        code => code.to_owned(),
    };
    let answer = json!({"error": trouble.into_message(), "code": code});
    (StatusCode::UNPROCESSABLE_ENTITY, Json(answer))
}

/// As everywhere, what is begun is finished even if the page is closed.
async fn pass_on(
    community: Community,
    method: Method,
    id: Option<String>,
    rest: String,
    body: Option<Value>,
) -> HaulAnswer {
    let work = async move {
        let asking = community.ask_about_haul(method, id.as_deref(), &rest, body.as_ref());
        asking.await
    };
    finish_or_trouble(work).await.map(Json).map_err(refuse)
}

/// An ID goes into a path, so it must not be able to lead anywhere else.
pub fn known_ids(ids: &[&str]) -> Result<(), ApiError> {
    if ids.iter().all(|id| is_id(id)) {
        return Ok(());
    }
    let message = "This haul doesn't exist any more.";
    Err(refuse(Trouble::refused("not_found", message)))
}

/// What came with a request that can do without. What can't be read must not
/// count as nothing: it may have been said to prevent something.
pub fn read_if_any<T: DeserializeOwned>(request: &[u8]) -> Result<Option<T>, ApiError> {
    if request.is_empty() {
        return Ok(None);
    }
    serde_json::from_slice(request).map_err(|_| {
        let message = "The companion didn't understand this request.";
        refuse(Trouble::refused("bad_request", message))
    })
}

async fn read_hauls(Extension(community): Extension<Community>) -> Json<Shown> {
    community.look_at_hauls().await;
    Json(community.shown_hauls())
}

async fn read_haul(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
) -> HaulAnswer {
    known_ids(&[&id])?;
    pass_on(community, Method::GET, Some(id), String::new(), None).await
}

#[derive(Deserialize, Serialize)]
struct NewPart {
    pickups: Vec<Stop>,
    deliveries: Vec<Stop>,
    mine: bool,
}

/// There is room for nothing else of the plan, so nothing else can be sent.
#[derive(Deserialize, Serialize)]
struct NewHaul {
    key: String,
    title: String,
    note: Option<String>,
    contract: Option<Contract>,
    parts: Vec<NewPart>,
}

async fn post_haul(
    Extension(community): Extension<Community>,
    Json(haul): Json<NewHaul>,
) -> HaulAnswer {
    let body = json!(haul);
    if body.to_string().len() > POST_LIMIT {
        let message = "This haul is too big for the server. Post it in two halves.";
        return Err(refuse(Trouble::refused("bad_request", message)));
    }
    pass_on(community, Method::POST, None, String::new(), Some(body)).await
}

async fn claim_part(
    Extension(community): Extension<Community>,
    Path((id, part)): Path<(String, String)>,
) -> HaulAnswer {
    known_ids(&[&id, &part])?;
    let rest = format!("/parts/{part}/claim");
    pass_on(community, Method::POST, Some(id), rest, None).await
}

#[derive(Deserialize)]
struct FreeRequest {
    claim: Option<String>,
}

/// Without a body, or without a claim in it, whoever holds the part loses it.
async fn free_part(
    Extension(community): Extension<Community>,
    Path((id, part)): Path<(String, String)>,
    request: Bytes,
) -> HaulAnswer {
    known_ids(&[&id, &part])?;
    let claim = read_if_any::<FreeRequest>(&request)?.and_then(|request| request.claim);
    claim.iter().try_for_each(|claim| known_ids(&[claim]))?;
    let body = claim.map(|claim| json!({ "claim": claim }));
    let rest = format!("/parts/{part}/claim");
    pass_on(community, Method::DELETE, Some(id), rest, body).await
}

async fn read_free_parts(Extension(community): Extension<Community>) -> Json<FreeShown> {
    Json(community.free_parts().await)
}

#[derive(Deserialize, Serialize)]
struct SeatsRequest {
    claim: String,
    seats: u8,
}

async fn offer_seats(
    Extension(community): Extension<Community>,
    Path((id, part)): Path<(String, String)>,
    Json(request): Json<SeatsRequest>,
) -> HaulAnswer {
    known_ids(&[&id, &part, &request.claim])?;
    let rest = format!("/parts/{part}/seats");
    let body = Some(json!(request));
    pass_on(community, Method::PUT, Some(id), rest, body).await
}

#[derive(Deserialize, Serialize)]
struct CrewRequest {
    role: String,
    /// Whom the player saw holding the part, so that nobody joins somebody else.
    holder: String,
}

/// Take a seat, or change what one does in it.
async fn join_crew(
    Extension(community): Extension<Community>,
    Path((id, part)): Path<(String, String)>,
    Json(request): Json<CrewRequest>,
) -> HaulAnswer {
    known_ids(&[&id, &part, &request.holder])?;
    let rest = format!("/parts/{part}/crew");
    let body = Some(json!(request));
    pass_on(community, Method::PUT, Some(id), rest, body).await
}

/// By a member who leaves, or by the holder who removes one.
async fn leave_crew(
    Extension(community): Extension<Community>,
    Path((id, part, account)): Path<(String, String, String)>,
    request: Bytes,
) -> HaulAnswer {
    known_ids(&[&id, &part, &account])?;
    let claim = read_if_any::<FreeRequest>(&request)?.and_then(|request| request.claim);
    claim.iter().try_for_each(|claim| known_ids(&[claim]))?;
    let body = claim.map(|claim| json!({ "claim": claim }));
    let rest = format!("/parts/{part}/crew/{account}");
    pass_on(community, Method::DELETE, Some(id), rest, body).await
}

#[derive(Deserialize, Serialize)]
struct CloseRequest {
    outcome: Outcome,
}

async fn close_haul(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
    Json(request): Json<CloseRequest>,
) -> HaulAnswer {
    known_ids(&[&id])?;
    let body = Some(json!(request));
    pass_on(community, Method::PUT, Some(id), "/close".into(), body).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_news_from_others_has_to_wait() {
        let now = Instant::now();
        let heard = |revision| {
            Some(Heard {
                stream: 1,
                hauls: Some(revision),
                operations: None,
            })
        };
        let none = HashSet::new();
        let mut data = Data {
            asked: Some(now),
            ..Data::default()
        };
        assert!(data.due(heard(5), &none) == Due::Now, "the first time");
        data.phase = Phase::Ready;
        data.tried = Some(now);
        data.answered = Some((1, 5));
        data.meet("e1");
        data.board = Some(Board {
            epoch: "e1".into(),
            revision: 5,
            open: Vec::new(),
            closed: Vec::new(),
        });
        assert!(data.due(heard(5), &none) == Due::Never);
        assert!(data.due(heard(6), &none) == Due::At(now + NEWS_EVERY));
        data.meet("e2");
        assert!(data.due(heard(5), &none) == Due::At(now + NEWS_EVERY));
        data.dirty = true;
        assert!(data.due(heard(6), &none) == Due::Now, "the player did it");
    }
}
