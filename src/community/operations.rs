//! Operations of the community: events planned for a time, which members sign
//! up for.
//!
//! As with hauls, the page reads what the server said last, which is kept in
//! memory only, and never waits long for the server. The server is asked while
//! the page wants to know, and then only if something may have changed. The time
//! that counts is the server's, whatever the PC's clock says.
use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path},
    http::{Method, StatusCode},
    routing::{delete, get, put},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    sync::watch,
    time::{Instant, timeout},
};

use super::{
    ApiError, Community, Key, RECHECK, Trouble, WHOLE, finish_or_trouble,
    hauls::{
        ASK_EVERY, Due, Ears, INTEREST, MOMENT, NEWS_EVERY, Person, Phase, Rest, all_differ,
        check_epoch, refuse, text,
    },
    is_id,
    live::Heard,
    plain_lines, request, unexpected,
};
use crate::feedback::words::Community as Private;

/// How old a list may get while the page asks, even without news. The server's
/// clock may have been set right since, and that is no news.
const STALE: Duration = Duration::from_secs(10 * 60);
/// What the server takes in one request.
const REQUEST_LIMIT: usize = 64 * 1024;
/// Several times what the server has room for. Cancelled ones are listed until
/// their planned end on top of the 100 that are to come.
const UPCOMING_LIMIT: usize = 1_000;
/// How many past ones the server lists.
const PAST_SHOWN: usize = 50;
const PAST_LIMIT: usize = 4 * PAST_SHOWN;
const ROLE_LIMIT: usize = 12;
const SIGNUP_LIMIT: usize = 5_000;
/// A list, or one operation with everybody who signed up.
const ANSWER_LIMIT: u64 = 4 * 1024 * 1024;
/// How many names of people and operations are kept for problem reports, and
/// how many operations are remembered to tell an old answer from a new one.
const KEPT_LIMIT: usize = 5_000;

#[derive(Clone, Deserialize, Serialize)]
struct Role {
    id: String,
    name: String,
    /// `None` without a limit.
    places: Option<u32>,
    /// Also counts those on the reserve list.
    going: u64,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Answer {
    Going,
    Maybe,
    No,
}

/// How the reader has answered.
#[derive(Clone, Deserialize, Serialize)]
struct Mine {
    answer: Answer,
    role: Option<String>,
    ship: Option<String>,
    reserve: Option<u64>,
    /// The start that the answer was given for.
    signed_for: u64,
}

#[derive(Clone, Deserialize, Serialize)]
struct Summary {
    id: String,
    version: u64,
    /// Goes up with everything, also with sign-ups.
    changes: u64,
    title: String,
    place: Option<String>,
    starts_at: u64,
    minutes: u32,
    creator: Option<Person>,
    cancelled_at: Option<u64>,
    roles: Vec<Role>,
    maybe: u64,
    mine: Option<Mine>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Signup {
    id: String,
    name: String,
    answer: Answer,
    role: Option<String>,
    ship: Option<String>,
    reserve: Option<u64>,
}

/// One operation with all about it.
#[derive(Clone, Deserialize, Serialize)]
struct Operation {
    #[serde(flatten)]
    summary: Summary,
    description: Option<String>,
    signups: Vec<Signup>,
    /// Another one after a restore, so that the page doesn't take what it knew
    /// before for what is so now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    epoch: Option<String>,
    /// The server's time when it answered, and for the page when the companion
    /// does.
    now: Option<u64>,
}

/// What the server lists.
#[derive(Deserialize)]
struct List {
    /// Another one after each time the server was restored from a backup.
    epoch: String,
    revision: u64,
    now: u64,
    /// Soonest first.
    upcoming: Vec<Summary>,
    /// Latest first.
    past: Vec<Summary>,
}

fn optional(given: &mut Option<String>, limit: usize) {
    *given = (given.take())
        .map(|it| text(&it, limit, ""))
        .filter(|it| !it.is_empty());
}

/// Each `check` cleans the text, and returns whether the rest can be used.
impl Summary {
    fn check(&mut self) -> bool {
        self.title = text(&self.title, 100, "Untitled operation");
        optional(&mut self.place, 100);
        for role in &mut self.roles {
            role.name = text(&role.name, 40, "Unnamed role");
        }
        let roles = &self.roles;
        let fits = |role: &Role| {
            is_id(&role.id)
                && role.places.is_none_or(|it| (1..=100).contains(&it))
                && role.going <= WHOLE
        };
        if let Some(mine) = &mut self.mine {
            optional(&mut mine.ship, 80);
            // A role that is gone has to be chosen anew.
            (mine.role).take_if(|id| !roles.iter().any(|role| role.id == *id));
        }
        let mine =
            |mine: &Mine| mine.signed_for <= WHOLE && mine.reserve.is_none_or(|it| it <= WHOLE);
        is_id(&self.id)
            && self.version <= WHOLE
            && self.changes <= WHOLE
            && self.starts_at <= WHOLE
            && (15..=1440).contains(&self.minutes)
            && self.creator.as_mut().is_none_or(Person::check)
            && self.cancelled_at.is_none_or(|at| at <= WHOLE)
            && (1..=ROLE_LIMIT).contains(&roles.len())
            && roles.iter().all(fits)
            && all_differ(roles.iter().map(|role| &role.id))
            && self.maybe <= WHOLE
            && self.mine.as_ref().is_none_or(mine)
    }

    fn is_over(&self, now: u64) -> bool {
        self.starts_at + u64::from(self.minutes) * 60_000 <= now
    }
}

impl Operation {
    /// `None` for what no server should send.
    fn checked(mut self) -> Option<Self> {
        if let Some(description) = &mut self.description {
            *description = plain_lines(description, 2_000);
        }
        self.description.take_if(|it| it.is_empty());
        let usable = self.summary.check()
            && self.epoch.as_mut().is_none_or(check_epoch)
            && self.now.is_none_or(|now| now <= WHOLE)
            && self.signups.len() <= SIGNUP_LIMIT;
        if !usable {
            return None;
        }
        let roles = &self.summary.roles;
        for signup in &mut self.signups {
            signup.name = text(&signup.name, 64, "Unnamed player");
            optional(&mut signup.ship, 80);
            (signup.role).take_if(|id| !roles.iter().any(|role| role.id == *id));
            if !is_id(&signup.id) || signup.reserve.is_some_and(|it| it > WHOLE) {
                return None;
            }
        }
        all_differ(self.signups.iter().map(|signup| &signup.id)).then_some(self)
    }
}

impl List {
    fn checked(mut self) -> Option<Self> {
        let usable = self.revision <= WHOLE
            && self.now <= WHOLE
            && check_epoch(&mut self.epoch)
            && self.upcoming.len() <= UPCOMING_LIMIT
            && self.past.len() <= PAST_LIMIT
            && self.upcoming.iter_mut().all(Summary::check)
            && self.past.iter_mut().all(Summary::check)
            && all_differ(self.all().map(|it| &it.id));
        usable.then_some(self)
    }

    fn all(&self) -> impl Iterator<Item = &Summary> {
        self.upcoming.iter().chain(&self.past)
    }

    fn remove(&mut self, id: &str) {
        self.upcoming.retain(|it| it.id != id);
        self.past.retain(|it| it.id != id);
    }

    /// Put in what is known of an operation, unless the list has something at
    /// least as new.
    fn place(&mut self, operation: Summary, now: u64) {
        let listed = self.all().find(|it| it.id == operation.id);
        let known = listed.map(|it| it.changes);
        let is_over = operation.is_over(now);
        // Over long ago, or already there.
        if known.map_or(is_over, |known| known >= operation.changes) {
            return;
        }
        self.remove(&operation.id);
        if is_over {
            insert_past(&mut self.past, operation);
        } else {
            let at = (self.upcoming.iter()).position(|it| it.starts_at > operation.starts_at);
            self.upcoming
                .insert(at.unwrap_or(self.upcoming.len()), operation);
        }
    }

    /// Nobody tells when an operation is over, so that is seen here.
    fn close(&mut self, now: u64) {
        if !self.upcoming.iter().any(|it| it.is_over(now)) {
            return;
        }
        let all = std::mem::take(&mut self.upcoming).into_iter();
        let (over, upcoming): (Vec<_>, Vec<_>) = all.partition(|it| it.is_over(now));
        self.upcoming = upcoming;
        for operation in over {
            insert_past(&mut self.past, operation);
        }
        self.past.truncate(PAST_SHOWN);
    }
}

fn insert_past(past: &mut Vec<Summary>, operation: Summary) {
    let at = (past.iter()).position(|it| it.starts_at <= operation.starts_at);
    past.insert(at.unwrap_or(past.len()), operation);
}

/// A moment on the clocks that only go forward, whatever is done to the time of
/// day.
#[derive(Clone, Copy)]
struct Moment {
    instant: Instant,
    /// Since the PC was started, where `instant` doesn't count the time that it
    /// sleeps.
    boot: Option<Duration>,
}

impl Moment {
    fn now() -> Self {
        Self {
            instant: Instant::now(),
            boot: since_boot(),
        }
    }

    /// How long it was from `then` to this moment, sleep included.
    fn since(&self, then: &Self) -> Duration {
        let awake = self.instant.saturating_duration_since(then.instant);
        let booted = self.boot.zip(then.boot);
        let booted = booted.map(|(now, then)| now.saturating_sub(then));
        booted.map_or(awake, |booted| booted.max(awake))
    }
}

/// On Linux, `Instant` stands still while the PC sleeps. On Windows it doesn't.
fn since_boot() -> Option<Duration> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let uptime = std::fs::read_to_string("/proc/uptime").ok()?;
    let seconds = uptime.split_whitespace().next()?.parse().ok()?;
    Duration::try_from_secs_f64(seconds).ok()
}

/// The server's time, as it was when an answer came.
#[derive(Clone, Copy)]
struct Clock {
    server: u64,
    read: Moment,
}

impl Clock {
    fn new(server: u64) -> Self {
        Self {
            server,
            read: Moment::now(),
        }
    }

    fn at(&self, moment: Moment) -> u64 {
        let passed = moment.since(&self.read).as_millis();
        let passed = u64::try_from(passed).unwrap_or(WHOLE);
        self.server.saturating_add(passed).min(WHOLE)
    }

    fn now(&self) -> u64 {
        self.at(Moment::now())
    }
}

/// All that is known for one sign-in.
#[derive(Default)]
struct Data {
    /// Whom it is for, so that nobody else is ever shown it.
    key: Option<Key>,
    /// The last live connection that was noticed, and whether it still held.
    stream: u64,
    connected: bool,
    /// When it was lost, until the server has been asked since.
    lost: Option<Instant>,
    phase: Phase,
    list: Option<List>,
    clock: Option<Clock>,
    /// The server's last known epoch.
    epoch: Option<String>,
    /// The newest `changes` seen of each operation in this epoch.
    newest: HashMap<String, u64>,
    /// Those that came after the server was last asked for the list.
    fresh: HashMap<String, Summary>,
    /// Who has made or signed up for the operations that were looked at, and
    /// what those are called.
    names: HashSet<String>,
    titles: HashSet<String>,
    /// When the page last wanted to know, and when the server was last asked.
    asked: Option<Instant>,
    tried: Option<Instant>,
    /// The player has changed something since the list came.
    dirty: bool,
    /// For which revision, told over which connection, the list came.
    answered: Option<(u64, u64)>,
    rest: Rest,
}

impl Data {
    /// Start anew if this is another sign-in.
    fn follow(&mut self, key: Option<&Key>) {
        if self.key.as_ref() != key {
            *self = Self {
                key: key.cloned(),
                ..Self::default()
            };
        }
    }

    /// Note what the live connection says.
    fn hear(&mut self, heard: Option<Heard>) {
        let Some(heard) = heard else {
            if std::mem::take(&mut self.connected) {
                self.lost = Some(Instant::now());
            }
            return;
        };
        self.connected = true;
        self.lost = None;
        if heard.stream != self.stream {
            // Whatever went wrong before, it may work now.
            self.stream = heard.stream;
            self.rest = Rest::default();
        }
        if heard.operations.is_none() {
            self.phase = Phase::Unsupported;
            self.list = None;
        } else if self.phase == Phase::Unsupported && self.rest.until.is_none() {
            self.phase = Phase::Loading;
        }
    }

    /// Note the epoch of an answer. After a restore, everything may be different.
    fn meet(&mut self, epoch: &str) {
        if self.epoch.as_deref() != Some(epoch) {
            self.epoch = Some(epoch.into());
            self.newest.clear();
            self.fresh.clear();
        }
    }

    /// The server is about to be asked for the list.
    fn begin(&mut self) {
        self.dirty = false;
        self.lost = None;
        self.fresh.clear();
    }

    /// Whether the server has to be asked for the list.
    fn due(&self, heard: Option<Heard>) -> Due {
        self.due_at(heard, Instant::now())
    }

    fn due_at(&self, heard: Option<Heard>, now: Instant) -> Due {
        let Some(asked) = self.asked.filter(|at| now.duration_since(*at) < INTEREST) else {
            return Due::Never;
        };
        let mut at = self.rest.until;
        match heard {
            Some(Heard {
                operations: None, ..
            }) => return Due::Never,
            Some(Heard {
                stream,
                operations: Some(revision),
                ..
            }) => {
                // The list can be ahead of what the stream has told so far.
                let behind = self.list.as_ref().is_none_or(|list| {
                    // Also after a connection is back, whatever it says.
                    self.answered.is_none_or(|(last, _)| last != stream)
                        || list.revision < revision && self.answered != Some((stream, revision))
                        || Some(&list.epoch) != self.epoch.as_ref()
                });
                if !self.dirty && self.phase == Phase::Ready {
                    let is_stale = self.tried.is_some_and(|tried| now >= tried + STALE);
                    if !behind && !is_stale {
                        return Due::Never;
                    }
                    // Many players can change something at the same time.
                    at = at.max(self.tried.map(|tried| tried + NEWS_EVERY));
                }
            }
            // Once soon after the connection is lost, so that the page doesn't
            // take the list for current for long.
            None if self.lost.is_some() && !self.dirty => {
                at = at.max(self.lost.map(|lost| lost + NEWS_EVERY));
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

    /// Whether something newer of this operation has been seen.
    fn is_old(&self, operation: &Operation) -> bool {
        let newest = self.newest.get(&operation.summary.id);
        let same_time = (operation.epoch.as_ref()).is_none_or(|it| Some(it) == self.epoch.as_ref());
        same_time && newest.is_some_and(|&newest| newest > operation.summary.changes)
    }

    fn note(&mut self, id: &str, changes: u64) {
        if self.newest.len() >= KEPT_LIMIT {
            self.newest.clear();
        }
        let newest = self.newest.entry(id.into()).or_default();
        *newest = changes.max(*newest);
    }

    /// Take in one operation, unless something newer is known.
    fn learn(&mut self, operation: &Operation) {
        if let Some(epoch) = &operation.epoch {
            self.meet(epoch);
        }
        if let Some(now) = operation.now {
            self.clock = Some(Clock::new(now));
        }
        let summary = &operation.summary;
        let creator = summary.creator.iter().map(|person| &person.name);
        let signups = operation.signups.iter().map(|signup| &signup.name);
        remember(&mut self.names, creator.chain(signups));
        remember(&mut self.titles, std::iter::once(&summary.title));
        if self.is_old(operation) {
            return;
        }
        self.note(&summary.id, summary.changes);
        self.fresh.insert(summary.id.clone(), summary.clone());
        let now = self.clock.map_or(0, |clock| clock.now());
        let epoch = &self.epoch;
        let list = self.list.as_mut();
        // A list from before a restore is not mixed with what came after.
        if let Some(list) = list.filter(|list| Some(&list.epoch) == epoch.as_ref()) {
            list.place(summary.clone(), now);
        }
    }

    fn forget(&mut self, id: &str) {
        self.fresh.remove(id);
        if let Some(list) = &mut self.list {
            list.remove(id);
        }
    }

    /// Take in the list.
    fn take(&mut self, mut list: List) {
        // What came before a restore says nothing about this list.
        self.meet(&list.epoch);
        self.clock = Some(Clock::new(list.now));
        for operation in list.upcoming.iter().chain(&list.past) {
            self.note(&operation.id, operation.changes);
        }
        // What came meanwhile may be newer than the list.
        for (_, operation) in std::mem::take(&mut self.fresh) {
            list.place(operation, list.now);
        }
        self.list = Some(list);
    }
}

fn remember<'a>(set: &mut HashSet<String>, texts: impl Iterator<Item = &'a String>) {
    for text in texts {
        if set.len() < KEPT_LIMIT && !set.contains(text) {
            set.insert(text.clone());
        }
    }
}

pub struct Operations {
    /// Told when there may be something to do.
    wake: watch::Sender<()>,
    /// Told when the server has been asked for the list.
    answered: watch::Sender<()>,
    data: Mutex<Data>,
}

impl Default for Operations {
    fn default() -> Self {
        Self {
            wake: watch::Sender::new(()),
            answered: watch::Sender::new(()),
            data: Mutex::default(),
        }
    }
}

impl Operations {
    pub fn wake(&self) {
        self.wake.send_replace(());
    }

    fn data(&self) -> MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the page is told.
#[derive(Serialize)]
struct Shown {
    state: Phase,
    /// The same as for hauls: which account on which server this is.
    server: Option<String>,
    me: Option<String>,
    manage: bool,
    /// The server's time now. `None` until it has said it.
    now: Option<u64>,
    revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    epoch: Option<String>,
    upcoming: Vec<Summary>,
    past: Vec<Summary>,
}

/// Keep the list up to date for as long as the companion runs.
pub async fn follow(community: Community) {
    let mut ears = Ears {
        wake: Some(community.0.operations.wake.subscribe()),
        news: Some(community.0.live.watch()),
        plan: None,
    };
    loop {
        let again = match community.signed_in_as() {
            Some((key, _)) => tokio::select! {
                again = community.keep_operations(&key) => again,
                // A slow server must not hold up whoever signs in next.
                () = community.signed_in_otherwise(&key) => Some(Instant::now()),
            },
            None => {
                community.0.operations.data().follow(None);
                None
            }
        };
        ears.wait(again).await;
    }
}

impl Community {
    /// Whether the server is known to be from before there were operations.
    pub(super) fn lacks_operations(&self) -> bool {
        let Some(key) = self.current_key() else {
            return false;
        };
        let known = self.0.live.knows_operations(&key);
        let data = self.operations_for(&key);
        known.map_or_else(
            || data.is_some_and(|data| data.phase == Phase::Unsupported),
            |known| !known,
        )
    }

    /// The names of everybody who has made or signed up for an operation, and
    /// what the operations are called.
    pub(super) fn add_words_of_operations(&self, key: &Key, known: &mut Private) {
        let Some(data) = self.operations_for(key) else {
            return;
        };
        let listed = || data.list.iter().flat_map(List::all);
        let creators = listed().filter_map(|it| it.creator.as_ref());
        let mut names = data.names.clone();
        remember(&mut names, creators.map(|person| &person.name));
        let mut titles = data.titles.clone();
        remember(&mut titles, listed().map(|it| &it.title));
        known.members.extend(names);
        known.titles.extend(titles);
    }

    /// What is known for this sign-in, unless it is another one by now.
    fn operations_for(&self, key: &Key) -> Option<MutexGuard<'_, Data>> {
        if self.current_key().as_ref() != Some(key) {
            return None;
        }
        let mut data = self.0.operations.data();
        data.follow(Some(key));
        Some(data)
    }

    /// Ask for the list if there is a reason to. Returns when to look again if
    /// nothing changes until then.
    async fn keep_operations(&self, key: &Key) -> Option<Instant> {
        let heard = self.0.live.heard(key);
        {
            let mut data = self.operations_for(key)?;
            data.hear(heard);
            match data.due(heard) {
                Due::Now => {}
                Due::At(at) => return Some(at),
                Due::Never => return None,
            }
            data.begin();
        }
        let path = "/v1/operations";
        let asking = request(&key.address, Method::GET, path, Some(key), None);
        // Quietly, as nothing that goes wrong here says anything about the sign-in.
        let asking = self.send(&key.address, Some(key), asking, ANSWER_LIMIT);
        let answer = asking.await.and_then(|answer| {
            let list = serde_json::from_value::<List>(answer).ok();
            let list = list.and_then(List::checked);
            list.ok_or_else(|| unexpected(&key.address))
        });
        {
            let mut data = self.operations_for(key)?;
            data.tried = Some(Instant::now());
            match answer {
                Ok(list) => {
                    data.take(list);
                    data.phase = Phase::Ready;
                    data.rest = Rest::default();
                    data.answered = heard.and_then(|it| Some((it.stream, it.operations?)));
                }
                Err(trouble) if trouble.code() == "not_found" => {
                    data.phase = Phase::Unsupported;
                    data.list = None;
                    data.rest.failed(Some(RECHECK));
                }
                Err(trouble) => {
                    data.phase = Phase::Unreachable;
                    data.rest.failed(trouble.wait());
                }
            }
        }
        self.0.operations.answered.send_replace(());
        Some(Instant::now())
    }

    /// The page would like to know. Give what is on its way a moment.
    async fn look_at_operations(&self) {
        let Some((key, _)) = self.signed_in_as() else {
            return;
        };
        let due = || {
            let heard = self.0.live.heard(&key);
            let data = self.operations_for(&key);
            data.map_or(Due::Never, |data| data.due(heard))
        };
        let mut answered = self.0.operations.answered.subscribe();
        if let Some(mut data) = self.operations_for(&key) {
            data.asked = Some(Instant::now());
        }
        if due() != Due::Never {
            self.0.operations.wake();
        }
        let waiting = async { while due() == Due::Now && answered.changed().await.is_ok() {} };
        let _ = timeout(MOMENT, waiting).await;
    }

    fn shown_operations(&self) -> Shown {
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
            now: None,
            revision: None,
            epoch: None,
            upcoming: Vec::new(),
            past: Vec::new(),
        };
        let Some((key, account)) = session else {
            return shown;
        };
        shown.state = Phase::Loading;
        let may = |it: &Vec<String>| it.iter().any(|it| it == "manage_operations");
        shown.manage = account.role == "owner" || account.permissions.as_ref().is_some_and(may);
        // With the keyring still locked, this much is known.
        shown.server = self.account();
        shown.me = Some(account.id);
        let Some(mut data) = key.and_then(|key| {
            let heard = self.0.live.heard(&key);
            let mut data = self.operations_for(&key)?;
            data.hear(heard);
            Some(data)
        }) else {
            return shown;
        };
        let data = &mut *data;
        shown.state = data.phase;
        shown.now = data.clock.map(|clock| clock.now());
        if let Some(list) = &mut data.list {
            list.close(shown.now.unwrap_or(list.now));
            shown.revision = Some(list.revision);
            shown.epoch = Some(list.epoch.clone());
            shown.upcoming.clone_from(&list.upcoming);
            shown.past.clone_from(&list.past);
        }
        shown
    }

    /// One answer about an operation, as the server sends it. `None` if it says
    /// no more than that all is done.
    async fn operation_from(
        &self,
        key: &Key,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Option<Operation>, Trouble> {
        let asking = request(&key.address, method, path, Some(key), body);
        let answer = self.send(&key.address, Some(key), asking, ANSWER_LIMIT);
        let answer = answer.await;
        self.note(key, answer.as_ref().err()).await;
        let answer = answer?;
        if answer.is_null() {
            return Ok(None);
        }
        let operation = serde_json::from_value::<Operation>(answer).ok();
        let operation = operation.and_then(Operation::checked);
        operation.map(Some).ok_or_else(|| unexpected(&key.address))
    }

    /// Ask something about one operation for the page. The answer is that
    /// operation, or for a new one the one that was made.
    async fn ask_about_operation(
        &self,
        method: Method,
        id: Option<&str>,
        rest: &str,
        body: Option<&Value>,
    ) -> Result<Operation, Trouble> {
        let key = self.key_or_trouble().await?;
        let is_change = method != Method::GET;
        let path = match id {
            Some(id) => format!("/v1/operations/{id}{rest}"),
            None => "/v1/operations".into(),
        };
        let mut answer = self.operation_from(&key, method, &path, body).await;
        // Without an operation to show, or with one that was overtaken on its
        // way, it is read again.
        let again = match &answer {
            Ok(None) => true,
            Ok(Some(operation)) => self
                .operations_for(&key)
                .is_some_and(|data| data.is_old(operation)),
            Err(_) => false,
        };
        if let Some(id) = id.filter(|_| again) {
            let path = format!("/v1/operations/{id}");
            let newer = self.operation_from(&key, Method::GET, &path, None).await;
            if matches!(answer, Ok(None)) || matches!(newer, Ok(Some(_))) {
                answer = newer;
            }
        }
        let mut answer = answer.and_then(|operation| {
            operation
                .filter(|it| id.is_none_or(|id| it.summary.id == id))
                .ok_or_else(|| unexpected(&key.address))
        });
        let mut is_news = is_change;
        if let Some(mut data) = self.operations_for(&key) {
            match &mut answer {
                Ok(operation) => {
                    let epoch = operation.epoch.as_ref();
                    is_news |= epoch.is_some_and(|it| data.epoch.as_ref() != Some(it));
                    data.learn(operation);
                    operation.now = data.clock.map(|clock| clock.now());
                }
                Err(trouble) if !is_change && trouble.code() == "not_found" => {
                    if let Some(id) = id {
                        data.forget(id);
                    }
                }
                Err(_) => {}
            }
            // Also after a failure: something else may be so than the page shows.
            data.dirty |= is_change;
        }
        if is_news {
            self.0.operations.wake();
        }
        answer
    }

    /// Delete an operation that is cancelled or over.
    async fn delete_operation(&self, id: &str) -> Result<(), Trouble> {
        let key = self.key_or_trouble().await?;
        let path = format!("/v1/operations/{id}");
        let answer = self.act_with(&key, Method::DELETE, &path, None).await;
        if let Some(mut data) = self.operations_for(&key) {
            if answer
                .as_ref()
                .err()
                .is_none_or(|it| it.code() == "not_found")
            {
                data.forget(id);
            }
            data.dirty = true;
        }
        self.0.operations.wake();
        answer.map(|_| ())
    }
}

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    let limit = || DefaultBodyLimit::max(2 * REQUEST_LIMIT);
    Router::new()
        .route(
            "/api/community/operations",
            get(read_operations).post(make_operation).layer(limit()),
        )
        .route(
            "/api/community/operations/{id}",
            get(read_operation)
                .put(change_operation)
                .delete(delete_operation)
                .layer(limit()),
        )
        .route(
            "/api/community/operations/{id}/cancel",
            put(cancel_operation),
        )
        .route(
            "/api/community/operations/{id}/signup",
            put(sign_up).delete(take_back),
        )
        .route(
            "/api/community/operations/{id}/signups/{account}",
            delete(remove_signup),
        )
}

type OperationAnswer = Result<Json<Operation>, ApiError>;

/// As everywhere, what is begun is finished even if the page is closed.
async fn pass_on(
    community: Community,
    method: Method,
    id: Option<String>,
    rest: String,
    body: Option<Value>,
) -> OperationAnswer {
    let work = async move {
        let asking = community.ask_about_operation(method, id.as_deref(), &rest, body.as_ref());
        asking.await
    };
    finish_or_trouble(work).await.map(Json).map_err(refuse)
}

/// An ID goes into a path, so it must not be able to lead anywhere else.
fn known_ids(ids: &[&str]) -> Result<(), ApiError> {
    if ids.iter().all(|id| is_id(id)) {
        return Ok(());
    }
    let message = "This operation doesn't exist any more.";
    Err(refuse(Trouble::refused("not_found", message)))
}

fn fits(body: Value) -> Result<Value, ApiError> {
    if body.to_string().len() <= REQUEST_LIMIT {
        return Ok(body);
    }
    let message = "This is too long for the server. Shorten the description.";
    Err(refuse(Trouble::refused("bad_request", message)))
}

async fn read_operations(Extension(community): Extension<Community>) -> Json<Shown> {
    community.look_at_operations().await;
    Json(community.shown_operations())
}

async fn read_operation(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
) -> OperationAnswer {
    known_ids(&[&id])?;
    pass_on(community, Method::GET, Some(id), String::new(), None).await
}

// What can be sent holds nothing but these, so nothing of the game, the plan,
// the ship in use or the player's place can be.

#[derive(Deserialize, Serialize)]
struct NewRole {
    /// Of a role that there already is.
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    name: String,
    places: Option<u32>,
}

#[derive(Deserialize, Serialize)]
struct Draft {
    title: String,
    description: Option<String>,
    place: Option<String>,
    starts_at: u64,
    minutes: u32,
    roles: Vec<NewRole>,
}

#[derive(Deserialize, Serialize)]
struct NewOperation {
    key: String,
    #[serde(flatten)]
    draft: Draft,
}

async fn make_operation(
    Extension(community): Extension<Community>,
    Json(operation): Json<NewOperation>,
) -> OperationAnswer {
    let body = fits(json!(operation))?;
    pass_on(community, Method::POST, None, String::new(), Some(body)).await
}

#[derive(Deserialize, Serialize)]
struct Edit {
    /// The one that was edited.
    version: u64,
    #[serde(flatten)]
    draft: Draft,
}

async fn change_operation(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
    Json(edit): Json<Edit>,
) -> OperationAnswer {
    known_ids(&[&id])?;
    let body = fits(json!(edit))?;
    pass_on(community, Method::PUT, Some(id), String::new(), Some(body)).await
}

async fn delete_operation(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    known_ids(&[&id])?;
    let work = async move { community.delete_operation(&id).await };
    finish_or_trouble(work).await.map_err(refuse)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn cancel_operation(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
) -> OperationAnswer {
    known_ids(&[&id])?;
    pass_on(community, Method::PUT, Some(id), "/cancel".into(), None).await
}

#[derive(Deserialize, Serialize)]
struct SignupRequest {
    answer: Answer,
    role: Option<String>,
    ship: Option<String>,
    /// The start that the player saw.
    starts_at: u64,
}

async fn sign_up(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
    Json(request): Json<SignupRequest>,
) -> OperationAnswer {
    known_ids(&[&id])?;
    let body = fits(json!(request))?;
    pass_on(
        community,
        Method::PUT,
        Some(id),
        "/signup".into(),
        Some(body),
    )
    .await
}

async fn take_back(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
) -> OperationAnswer {
    known_ids(&[&id])?;
    pass_on(community, Method::DELETE, Some(id), "/signup".into(), None).await
}

async fn remove_signup(
    Extension(community): Extension<Community>,
    Path((id, account)): Path<(String, String)>,
) -> OperationAnswer {
    known_ids(&[&id, &account])?;
    let rest = format!("/signups/{account}");
    pass_on(community, Method::DELETE, Some(id), rest, None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(id: &str, starts_at: u64, changes: u64) -> Summary {
        serde_json::from_value(json!({"id": id, "version": 1, "changes": changes,
            "title": "Run", "place": null, "starts_at": starts_at, "minutes": 60,
            "creator": null, "cancelled_at": null,
            "roles": [{"id": "r1", "name": "Crew", "places": null, "going": 0}],
            "maybe": 0, "mine": null}))
        .unwrap()
    }

    fn ids(list: &[Summary]) -> Vec<&str> {
        list.iter().map(|it| it.id.as_str()).collect()
    }

    fn listing(upcoming: Vec<Summary>) -> List {
        List {
            epoch: "e1".into(),
            revision: 5,
            now: 0,
            upcoming,
            past: Vec::new(),
        }
    }

    #[test]
    fn the_time_goes_on_while_the_pc_sleeps() {
        let instant = Instant::now();
        let seconds = Duration::from_secs;
        let read = |awake: u64, boot: Option<u64>| Moment {
            instant: instant + seconds(awake),
            boot: boot.map(seconds),
        };
        let clock = Clock {
            server: 1_000_000,
            read: read(0, Some(50)),
        };
        // Awake for two seconds, and asleep for an hour before that.
        assert_eq!(clock.at(read(2, Some(3_652))), 1_000_000 + 3_602_000);
        // Where nothing tells of the sleep, the instant does.
        assert_eq!(clock.at(read(7, None)), 1_007_000);
        assert_eq!(since_boot().is_some(), cfg!(target_os = "linux"));
    }

    #[test]
    fn an_older_answer_does_not_replace_a_newer_one() {
        let hour = 3_600_000;
        let mut list = listing(vec![summary("a", 2 * hour, 5)]);
        list.place(summary("a", 3 * hour, 4), 0);
        assert_eq!(list.upcoming[0].starts_at, 2 * hour);
        list.place(summary("a", 4 * hour, 6), 0);
        assert_eq!(list.upcoming[0].starts_at, 4 * hour);
        // New ones go where their start belongs, unless they are over.
        list.place(summary("b", hour, 1), 0);
        list.place(summary("c", 5 * hour, 1), 0);
        list.place(summary("d", 0, 1), hour);
        assert_eq!(ids(&list.upcoming), ["b", "a", "c"]);
        assert!(list.past.is_empty());
        // Over at the start plus the length, without a word from the server.
        list.close(2 * hour - 1);
        assert_eq!(ids(&list.upcoming), ["b", "a", "c"]);
        list.close(5 * hour);
        assert_eq!(ids(&list.upcoming), ["c"]);
        assert_eq!(ids(&list.past), ["a", "b"]);
    }

    #[test]
    fn what_came_while_the_list_was_asked_for_is_not_lost() {
        let mut data = Data::default();
        data.take(listing(vec![summary("a", 1_000_000, 3)]));
        // These arrive while the next list is on its way.
        data.fresh.insert("a".into(), summary("a", 2_000_000, 4));
        data.fresh.insert("b".into(), summary("b", 3_000_000, 1));
        data.take(listing(vec![summary("a", 1_000_000, 3)]));
        let list = data.list.as_ref().unwrap();
        assert_eq!(ids(&list.upcoming), ["a", "b"]);
        assert_eq!(list.upcoming[0].changes, 4);
        // Not what came before a restore.
        data.fresh.insert("c".into(), summary("c", 3_000_000, 9));
        let mut restored = listing(Vec::new());
        restored.epoch = "e2".into();
        data.take(restored);
        assert!(data.list.as_ref().unwrap().upcoming.is_empty());
    }

    #[test]
    fn only_news_from_others_has_to_wait() {
        let now = Instant::now();
        let heard = |stream, operations| {
            Some(Heard {
                stream,
                hauls: None,
                operations,
            })
        };
        let mut data = Data {
            asked: Some(now),
            ..Data::default()
        };
        assert!(data.due(heard(1, Some(5))) == Due::Now, "the first time");
        data.phase = Phase::Ready;
        data.tried = Some(now);
        data.answered = Some((1, 5));
        data.take(listing(Vec::new()));
        assert!(data.due(heard(1, Some(5))) == Due::Never);
        assert!(data.due(heard(1, Some(6))) == Due::At(now + NEWS_EVERY));
        assert!(
            data.due(heard(2, Some(5))) == Due::At(now + NEWS_EVERY),
            "back"
        );
        assert!(data.due(heard(1, None)) == Due::Never, "an older server");
        data.hear(heard(2, None));
        assert!(data.phase == Phase::Unsupported && data.list.is_none());
        data.hear(heard(3, Some(5)));
        assert!(data.phase == Phase::Loading, "updated");
        data.phase = Phase::Ready;
        data.take(listing(Vec::new()));
        data.answered = Some((1, 5));
        assert!(data.due(heard(1, Some(5))) == Due::Never);
        data.meet("e2");
        assert!(data.due(heard(1, Some(5))) == Due::At(now + NEWS_EVERY));
        data.dirty = true;
        assert!(data.due(heard(1, Some(6))) == Due::Now, "the player did it");
    }

    /// A list that has just come over the first live connection.
    fn ready(now: Instant) -> Data {
        let mut data = Data {
            asked: Some(now),
            tried: Some(now),
            phase: Phase::Ready,
            ..Data::default()
        };
        data.hear(Some(connection()));
        data.take(listing(Vec::new()));
        data.answered = Some((1, 5));
        data
    }

    fn connection() -> Heard {
        Heard {
            stream: 1,
            hauls: None,
            operations: Some(5),
        }
    }

    #[test]
    fn a_list_without_news_is_asked_for_again_when_it_is_old() {
        let now = Instant::now();
        let mut data = ready(now);
        let later = now + STALE;
        data.asked = Some(later);
        let heard = Some(connection());
        let just_before = later - Duration::from_millis(1);
        assert!(data.due_at(heard, just_before) == Due::Never);
        assert!(data.due_at(heard, later) == Due::Now);
        // Only while the page asks.
        assert!(data.due_at(heard, later + INTEREST) == Due::Never);
        // The new answer brings the server's clock with it.
        let mut list = listing(Vec::new());
        list.now = 3 * 3_600_000;
        data.take(list);
        assert!(data.clock.unwrap().now() >= 3 * 3_600_000);
    }

    #[test]
    fn a_lost_connection_is_followed_by_one_early_question() {
        let now = Instant::now();
        let mut data = ready(now);
        assert!(data.due_at(None, now) == Due::Never, "nothing was lost yet");
        data.hear(None);
        let lost = data.lost.unwrap();
        // Looking again doesn't put it off.
        data.hear(None);
        assert!(data.due_at(None, lost) == Due::At(lost + NEWS_EVERY));
        assert!(data.due_at(None, lost + NEWS_EVERY) == Due::Now);
        // Then as usual without a connection.
        data.begin();
        data.tried = Some(lost + NEWS_EVERY);
        data.asked = Some(lost + NEWS_EVERY * 2);
        let next = Due::At(lost + NEWS_EVERY + ASK_EVERY);
        assert!(data.due_at(None, lost + NEWS_EVERY * 2) == next);
        // A connection that is back ends it too.
        data.hear(Some(connection()));
        data.hear(None);
        data.hear(Some(connection()));
        assert!(data.lost.is_none());
    }
}
