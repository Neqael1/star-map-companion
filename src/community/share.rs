//! Sharing something of the game with the party, if the player wants that: the
//! ship and the place, and how the player and the ship are doing. Each has its
//! own switch.
//!
//! Only these ever leave the computer: `Whereabouts` and `Vitals` have room for
//! nothing else from the game. They are sent while the switch is on, the game is
//! connected, and the player is in a party on a server that shows that it knows
//! what to do with them. The app sends them itself, so the page needn't be open.
//!
//! All of this is switched off unless `SHARED_TELEMETRY` is set. What is left then
//! is to have a server show nothing more of what was sent before that.
use std::{
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use axum::{Extension, Json, http::Method};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::{
    sync::{Mutex as AsyncMutex, watch},
    time::{Instant, sleep_until, timeout},
};

use super::{
    ANSWER_LIMIT, Address, ApiError, Community, How, Key, Trouble, base64url, finish,
    finish_or_trouble,
    hauls::refuse,
    live::{LONGEST_WAIT, Live, NewsAnswer, View, wait_after},
    plain, request,
};
use crate::{
    settings,
    telemetry::{SHARED_TELEMETRY, Snapshot},
    telemetry_service::{TelemetryService, TelemetryStatus},
    vitals::Vitals,
};

/// The server takes no more than one in 3 seconds for long.
pub const SEND_EVERY: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 5_000 });
/// The same for the vitals, which it takes once a second.
const VITALS_EVERY: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 1_100 });
/// Vitals that don't change are sent again after this, so that the server can tell
/// them from those of an app that can't send any more. The party isn't told of it.
pub const VITALS_AGAIN: Duration = Duration::from_millis(if cfg!(test) { 1_500 } else { 5_000 });
/// The longest wait until vitals are tried again. The party sees old ones until then.
pub const VITALS_LONGEST: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 3_000 });
/// Vitals that take longer than this to get there are old by then.
pub const VITALS_PATIENCE: Duration = Duration::from_millis(if cfg!(test) { 600 } else { 5_000 });
/// By then the server shows what it has accepted, unless it has lost it. It
/// takes about 2 seconds, to tell the party of several changes together.
pub const SHOWN_BY: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 12_000 });
/// By then the server has forgotten a device that has closed its stream, which
/// takes it 30 seconds.
pub const GONE: Duration = Duration::from_millis(if cfg!(test) { 1_000 } else { 35_000 });
/// The same if nobody could tell the server that the stream is closed: it
/// notices only after 150 seconds without a word.
pub const FORGOTTEN: Duration = Duration::from_millis(if cfg!(test) { 2_000 } else { 185_000 });
/// The longest wait until the server is asked again to show nothing.
const AGAIN: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 30_000 });
/// By then the stream says that the server shows nothing more from here.
pub const SETTLED: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 2_000 });
/// What the server has shown for so long starts the waits from the beginning.
const LASTED: Duration = Duration::from_millis(if cfg!(test) { 1_000 } else { 60_000 });
/// A request without an answer may still reach the server for so long.
const LATE: Duration = Duration::from_secs(120);
/// How long quitting may take because of this.
const LAST_WORD: Duration = Duration::from_secs(2);
/// What the server accepts.
const TEXT_LIMIT: usize = 80;
pub const PLACE_LIMIT: usize = 8;

pub const STILL_SEEN: &str =
    "Your party may still see your ship and location for up to 3 more minutes.";
pub const PAUSED: &str = "Sharing your ship and location is switched off for now, until RSI confirms that players may share game telemetry with each other.";
pub const VITALS_STILL_SEEN: &str =
    "Your party may still see your live status for up to 3 more minutes.";
pub const VITALS_PAUSED: &str = "Sharing your live status is switched off for now, until RSI confirms that players may share game telemetry with each other.";
const NOT_SAVED: &str = "Sharing is off now, but may be on again when the app restarts.";

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct Ship {
    name: String,
    class: String,
}

/// Where a member of a party is and in which ship: what is sent to the server,
/// and what it says about the others.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Whereabouts {
    ship: Option<Ship>,
    /// Outermost first.
    place: Vec<String>,
}

impl Whereabouts {
    fn of(snapshot: &Snapshot) -> Self {
        let ship = snapshot.vehicle.as_ref().map(|vehicle| Ship {
            name: vehicle.name.clone(),
            class: vehicle.class_name.clone(),
        });
        let place = snapshot.location.clone();
        let mut all = Self { ship, place }.cleaned();
        // The system and the closest names say the most.
        if let Some(over) = all.place.len().checked_sub(PLACE_LIMIT) {
            all.place.drain(1..=over);
        }
        all
    }

    fn cleaned(self) -> Self {
        let ship = self.ship.map(|ship| Ship {
            name: plain(&ship.name, TEXT_LIMIT),
            class: plain(&ship.class, TEXT_LIMIT),
        });
        let place = self.place.iter().map(|name| plain(name, TEXT_LIMIT));
        Self {
            ship: ship.filter(|ship| !(ship.name.is_empty() && ship.class.is_empty())),
            place: place.filter(|name| !name.is_empty()).collect(),
        }
    }

    /// `None` for what no server should send.
    pub fn checked(self) -> Option<Self> {
        (self.place.len() <= PLACE_LIMIT).then(|| self.cleaned())
    }
}

/// Something of the game that a player can share with their party.
pub trait Shared: Clone + PartialEq + Serialize + Send + Sync + 'static {
    /// Where the server is told, and under which name.
    const PATH: &str;
    const FIELD: &str;
    /// The server takes no more than that for long.
    const EVERY: Duration;
    /// How often it is sent even if nothing changes.
    const AGAIN: Option<Duration>;
    /// The longest wait after the server didn't take it.
    const LONGEST: Duration;
    /// How long to wait for an answer, if not as long as for anything else.
    const PATIENCE: Option<Duration>;
    /// What to tell a player who can't share it, or couldn't stop that.
    const PAUSED: &str;
    const STILL_SEEN: &str;
    /// What the game's connection tells about.
    type Source: Send + Sync + 'static;

    fn share(community: &Community) -> &Share<Self>;
    fn watch(game: &TelemetryService) -> watch::Receiver<Self::Source>;
    /// What there is to share, and when to look again even if nothing changes.
    fn now(game: &TelemetryService) -> Option<(Self, Instant)>;
    /// Whether a party can be shown this of `me`, and is. `None` as in `Live`.
    fn view(live: &Live, key: &Key, me: &str) -> Option<View>;
    /// The server has accepted this, or nothing. For `asked`, see `Live`.
    fn accepted(live: &Live, key: &Key, asked: u64, me: &str, what: Option<&Self>);
    fn chosen(settings: &Path) -> Option<String>;
    fn choose(settings: &Path, account: Option<String>) -> Result<(), String>;
}

impl Shared for Whereabouts {
    const PATH: &str = "/v1/live/status";
    const FIELD: &str = "status";
    const EVERY: Duration = SEND_EVERY;
    const AGAIN: Option<Duration> = None;
    const LONGEST: Duration = LONGEST_WAIT;
    const PATIENCE: Option<Duration> = None;
    const PAUSED: &str = PAUSED;
    const STILL_SEEN: &str = STILL_SEEN;
    type Source = TelemetryStatus;

    fn share(community: &Community) -> &Share<Self> {
        &community.0.share
    }

    fn watch(game: &TelemetryService) -> watch::Receiver<TelemetryStatus> {
        game.watch()
    }

    fn now(game: &TelemetryService) -> Option<(Self, Instant)> {
        let (snapshot, until) = game.current()?;
        Some((Self::of(&snapshot), until))
    }

    fn view(live: &Live, key: &Key, me: &str) -> Option<View> {
        live.view(key, me)
    }

    fn accepted(live: &Live, key: &Key, asked: u64, me: &str, what: Option<&Self>) {
        match what {
            Some(status) => live.show_status(key, asked, me, status.clone()),
            None => live.hide_status(key, me),
        }
    }

    fn chosen(settings: &Path) -> Option<String> {
        settings::shares_place_as(settings)
    }

    fn choose(settings: &Path, account: Option<String>) -> Result<(), String> {
        settings::set_shares_place_as(settings, account)
    }
}

impl Shared for Vitals {
    const PATH: &str = "/v1/live/vitals";
    const FIELD: &str = "vitals";
    const EVERY: Duration = VITALS_EVERY;
    const AGAIN: Option<Duration> = Some(VITALS_AGAIN);
    const LONGEST: Duration = VITALS_LONGEST;
    const PATIENCE: Option<Duration> = Some(VITALS_PATIENCE);
    const PAUSED: &str = VITALS_PAUSED;
    const STILL_SEEN: &str = VITALS_STILL_SEEN;
    type Source = Option<Arc<Vitals>>;

    fn share(community: &Community) -> &Share<Self> {
        &community.0.vitals
    }

    fn watch(game: &TelemetryService) -> watch::Receiver<Self::Source> {
        game.vitals()
    }

    fn now(game: &TelemetryService) -> Option<(Self, Instant)> {
        let vitals = game.vitals().borrow().clone()?;
        // They are gone by themselves once they are too old.
        Some((Self::clone(&vitals), Instant::now() + LATE))
    }

    fn view(live: &Live, key: &Key, me: &str) -> Option<View> {
        live.view_vitals(key, me)
    }

    fn accepted(_: &Live, _: &Key, _: u64, _: &str, _: Option<&Self>) {
        // The page has its own from the game, and the server says what it shows.
    }

    fn chosen(settings: &Path) -> Option<String> {
        settings::shares_vitals_as(settings)
    }

    fn choose(settings: &Path, account: Option<String>) -> Result<(), String> {
        settings::set_shares_vitals_as(settings, account)
    }
}

/// What the server has been told.
struct Sent<T> {
    key: Option<Key>,
    /// The last stream there was, or 0.
    stream: u64,
    /// The server may have something from this app to show.
    held: bool,
    /// It may have something else from this device: from before this start, or
    /// because something got there late. If it shows anything, it is told not to.
    left: bool,
    /// What it has accepted, and on which stream.
    accepted: Option<(u64, T)>,
    /// When it last accepted something, unless that came to nothing.
    good: Option<Instant>,
    /// How often in a row the server didn't take it.
    failures: u32,
    /// The same for what it took but didn't show.
    unseen: u32,
    /// When the server last gave no answer to something to show.
    unanswered: Option<Instant>,
    /// Nothing new is shown before this.
    next: Option<Instant>,
    /// The server isn't asked again to show nothing before this.
    retry: Option<Instant>,
}

impl<T> Default for Sent<T> {
    fn default() -> Self {
        Self {
            key: None,
            stream: 0,
            held: false,
            left: true,
            accepted: None,
            good: None,
            failures: 0,
            unseen: 0,
            unanswered: None,
            next: None,
            retry: None,
        }
    }
}

impl<T> Sent<T> {
    /// Start anew if this is another sign-in.
    fn follow(&mut self, key: &Key) {
        if self.key.as_ref() != Some(key) {
            *self = Self {
                key: Some(key.clone()),
                ..Self::default()
            };
        }
    }

    /// Returns how long to wait after the server didn't take something.
    fn failed(&mut self) -> Duration {
        self.failures += 1;
        self.good = None;
        self.accepted = None;
        wait_after(self.failures)
    }

    /// The same after it took something, but doesn't show it.
    fn lost(&mut self) -> Duration {
        let lasted = self.good.take().is_some_and(|at| at.elapsed() >= LASTED);
        self.unseen = if lasted { 1 } else { self.unseen + 1 };
        self.accepted = None;
        wait_after(self.unseen)
    }

    /// Something that got no answer may still get to the server.
    fn is_late(&self) -> bool {
        self.unanswered.is_some_and(|at| at.elapsed() < LATE)
    }

    /// The server has nothing of it any more.
    fn dropped(&mut self) {
        self.held = false;
        self.left = self.is_late();
        self.accepted = None;
    }
}

/// What the server may be showing of the player.
#[derive(Clone, Copy)]
enum Trace {
    /// Perhaps something from before this start.
    Unknown,
    /// Something that this app has sent.
    Ours,
    /// Since then, nothing that this app has sent.
    Clear(Instant),
}

pub struct Share<T> {
    /// For which account of which community it is on.
    on: watch::Sender<Option<String>>,
    /// Counts what the player chose, so that the last choice stands.
    choices: AtomicU64,
    /// Held while a choice is saved.
    saving: AsyncMutex<()>,
    game: OnceLock<TelemetryService>,
    /// Held while the server is told, so that it hears everything in order.
    sent: AsyncMutex<Sent<T>>,
    /// What `sent` means for the player, to be read without waiting.
    trace: Mutex<Trace>,
    /// The stream on which the server last accepted what there is to share, or 0.
    told: AtomicU64,
    /// For how long the stream has to stay closed, so that the server gives up
    /// on this device.
    cut: watch::Sender<Option<Duration>>,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    /// Nobody can share anything in this version.
    Paused,
    Unsupported,
    Off,
    NoParty,
    NoGame,
    Sharing,
    Trying,
}

/// What the page is told.
#[derive(Serialize)]
pub struct Shown {
    on: bool,
    state: Phase,
    /// It is off, but the party may still see what this app has sent.
    lingering: bool,
    /// What the party sees is from another device of the player.
    elsewhere: bool,
}

impl Shown {
    /// Whether the player has to be able to see this, whatever else there is.
    pub fn matters(&self) -> bool {
        self.on || self.lingering
    }
}

/// Tells one account of one community from all others, and nothing else.
pub fn fingerprint(address: &Address, account: &str) -> String {
    let both = format!("{}\n{account}", address.0);
    base64url(digest(&SHA256, both.as_bytes()).as_ref())
}

impl<T: Shared> Share<T> {
    pub fn new(settings: Option<&Path>) -> Self {
        if let Some(file) = settings {
            // If this fails, there is the next start.
            let _ = settings::forget_old_consent(file);
            if !SHARED_TELEMETRY {
                // Whoever wants to share once that is possible again has to say
                // so then.
                let _ = T::choose(file, None);
            }
        }
        Self {
            on: watch::Sender::new(settings.and_then(T::chosen)),
            choices: AtomicU64::new(0),
            saving: AsyncMutex::default(),
            game: OnceLock::new(),
            sent: AsyncMutex::default(),
            trace: Mutex::new(Trace::Unknown),
            told: AtomicU64::new(0),
            cut: watch::Sender::new(None),
        }
    }

    pub fn is_on(&self, account: &str) -> bool {
        SHARED_TELEMETRY && self.on.borrow().as_deref() == Some(account)
    }

    /// What there is to share, and until when that is known.
    fn wanted(&self, account: &str) -> Option<(T, Instant)> {
        if !self.is_on(account) {
            return None;
        }
        T::now(self.game.get()?)
    }

    fn trace(&self) -> MutexGuard<'_, Trace> {
        self.trace.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// To be done after every change to `sent`, before anything is waited for.
    fn note(&self, sent: &Sent<T>) {
        let mut trace = self.trace();
        *trace = match *trace {
            _ if sent.held => Trace::Ours,
            _ if sent.left => Trace::Unknown,
            Trace::Clear(since) => Trace::Clear(since),
            _ => Trace::Clear(Instant::now()),
        };
    }

    /// Whether the party may be seeing something that this app has sent.
    pub fn may_be_seen(&self) -> bool {
        matches!(*self.trace(), Trace::Ours)
    }

    /// `connection` is the number of the last stream, and for how long there has
    /// been none. `squads` tells whether the server knows them, if there is a
    /// party, and `seen` whether it shows something of the player.
    pub fn shown(
        &self,
        account: &str,
        connection: Option<(u64, Option<Duration>)>,
        squads: Option<bool>,
        seen: bool,
    ) -> Shown {
        let on = self.is_on(account);
        let connected = matches!(connection, Some((_, None)));
        let told = self.told.load(Ordering::Relaxed);
        let state = match squads {
            _ if !SHARED_TELEMETRY => Phase::Paused,
            Some(false) => Phase::Unsupported,
            _ if !on => Phase::Off,
            None if connected => Phase::NoParty,
            _ if self.wanted(account).is_none() => Phase::NoGame,
            _ if connection == Some((told, None)) => Phase::Sharing,
            _ => Phase::Trying,
        };
        let lost = connection.and_then(|(_, lost)| lost).unwrap_or_default();
        let trace = *self.trace();
        Shown {
            on,
            state,
            lingering: !on && lost < FORGOTTEN && matches!(trace, Trace::Ours),
            elsewhere: connected
                && seen
                && matches!(trace, Trace::Clear(since) if since.elapsed() >= SETTLED),
        }
    }

    /// Let the stream be opened again.
    pub fn mend(&self) {
        self.close_for(None);
    }

    fn close_for(&self, wait: Option<Duration>) {
        self.cut
            .send_if_modified(|cut| std::mem::replace(cut, wait) != wait);
    }

    /// Wait until the stream has to be closed.
    pub async fn cut_off(&self) {
        let _ = self.cut.subscribe().wait_for(Option::is_some).await;
    }

    /// Wait until it may be opened again: the server has been told after all, or
    /// has given up on this device by now.
    pub async fn mended(&self) {
        let mut cut = self.cut.subscribe();
        loop {
            let Some(wait) = *cut.borrow_and_update() else {
                return;
            };
            if timeout(wait, cut.changed()).await.is_err() {
                break;
            }
        }
        let mut sent = self.sent.lock().await;
        if self.cut.borrow().is_some() {
            sent.held = false;
            sent.left = true;
            self.note(&sent);
            self.mend();
        }
    }
}

pub async fn changed<T>(source: &mut Option<watch::Receiver<T>>) {
    if let Some(source) = source
        && source.changed().await.is_ok()
    {
        return;
    }
    // There will be nothing new.
    std::future::pending().await
}

/// Keep the party told for as long as the companion runs.
async fn follow<T: Shared>(community: Community, game: watch::Receiver<T::Source>) {
    let mut on = Some(T::share(&community).on.subscribe());
    let mut news = Some(community.0.live.watch());
    let mut game = Some(game);
    loop {
        let again = community.tell_party::<T>().await;
        let again = async {
            match again {
                Some(at) => sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = again => {}
            () = changed(&mut on) => {}
            () = changed(&mut news) => {}
            () = changed(&mut game) => {}
        }
    }
}

impl Community {
    /// Share what the game says from now on, whenever the player wants that.
    pub fn share(&self, game: &TelemetryService) {
        self.share_one::<Whereabouts>(game);
        self.share_one::<Vitals>(game);
    }

    fn share_one<T: Shared>(&self, game: &TelemetryService) {
        if T::share(self).game.set(game.clone()).is_ok() {
            tokio::spawn(follow::<T>(self.clone(), T::watch(game)));
        }
    }

    /// Let the stream be opened again.
    pub(super) fn mend_stream(&self) {
        self.0.share.mend();
        self.0.vitals.mend();
    }

    /// Wait until the stream has to be closed.
    pub(super) async fn stream_cut_off(&self) {
        tokio::select! {
            () = self.0.share.cut_off() => {}
            () = self.0.vitals.cut_off() => {}
        }
    }

    /// Wait until it may be opened again.
    pub(super) async fn stream_mended(&self) {
        tokio::join!(self.0.share.mended(), self.0.vitals.mended());
    }

    /// Who is signed in, with their account's ID.
    pub(super) fn signed_in_as(&self) -> Option<(Key, String)> {
        let state = self.state();
        let session = state.session.as_ref()?;
        Some((session.key.clone()?, session.account.id.clone()))
    }

    /// The account the player is signed in with. It is known even while the
    /// keyring is still locked.
    pub fn account(&self) -> Option<String> {
        let state = self.state();
        let session = state.session.as_ref()?;
        let address = match &session.key {
            Some(key) => &key.address,
            None => &state.server.as_ref()?.address,
        };
        Some(fingerprint(address, &session.account.id))
    }

    /// Asked for quietly: nothing that goes wrong with it says anything about
    /// the sign-in, and nothing else is put off by it.
    async fn put<T: Shared>(&self, key: &Key, what: Option<&T>) -> Result<(), Trouble> {
        let body = json!({ T::FIELD: what });
        let request = request(&key.address, Method::PUT, T::PATH, Some(key), Some(&body));
        let mut patience = self.0.patience;
        // To have nothing shown any more is worth waiting for.
        if let Some(shorter) = T::PATIENCE.filter(|_| what.is_some()) {
            patience = patience.min(shorter);
        }
        let how = How::Again(patience);
        let asking = self.send_within(&key.address, Some(key), request, ANSWER_LIMIT, how);
        asking.await.map(drop)
    }

    /// Bring what the server shows in line with what there is to share, and
    /// return when to look again if nothing changes until then.
    async fn tell_party<T: Shared>(&self) -> Option<Instant> {
        let share = T::share(self);
        let mut sent = share.sent.lock().await;
        let Some((key, me)) = self.signed_in_as() else {
            *sent = Sent::default();
            share.note(&sent);
            return None;
        };
        sent.follow(&key);
        let view = T::view(&self.0.live, &key, &me);
        if let Some(view) = view.as_ref().filter(|it| it.connected) {
            if view.stream != sent.stream {
                // Whatever went wrong before, this one may work.
                sent.stream = view.stream;
                sent.retry = None;
            }
            if !view.party {
                sent.dropped();
            }
        }
        share.note(&sent);
        let account = fingerprint(&key.address, &me);
        let Some((what, until)) = share.wanted(&account) else {
            share.told.store(0, Ordering::Relaxed);
            return self.show_nothing(&mut sent, &key, &me, view).await;
        };
        let Some(view) = view.filter(|it| it.connected && it.party) else {
            share.told.store(0, Ordering::Relaxed);
            return None;
        };

        let accepted = (sent.accepted.as_ref())
            .is_some_and(|(stream, last)| *stream == view.stream && *last == what);
        let now = Instant::now();
        let again = sent.good.zip(T::AGAIN).map(|(at, every)| at + every);
        let again = again.filter(|_| accepted);
        if let Some(again) = again.filter(|at| *at > now) {
            // Until then, it doesn't matter either if it isn't shown.
            return Some(again.min(until));
        }
        let accepted = accepted && again.is_none();
        if accepted && view.shown {
            return Some(until);
        }
        let shown_by = sent.good.map(|at| at + SHOWN_BY);
        if let Some(shown_by) = shown_by.filter(|at| accepted && *at > now) {
            return Some(shown_by.min(until));
        }
        if let Some(next) = sent.next.filter(|next| *next > now) {
            return Some(next.min(until));
        }
        if accepted {
            // It was lost, as when the player has moved to another party. A
            // server that never shows it isn't asked over and over.
            share.told.store(0, Ordering::Relaxed);
            let next = now + sent.lost();
            sent.next = Some(next);
            return Some(next.min(until));
        }
        sent.held = true;
        share.note(&sent);
        let asked = self.0.live.states();
        let answer = self.put(&key, Some(&what)).await;
        let now = Instant::now();
        let wait = match answer {
            Ok(()) => {
                sent.good = Some(now);
                sent.failures = 0;
                share.told.store(view.stream, Ordering::Relaxed);
                T::accepted(&self.0.live, &key, asked, &me, Some(&what));
                sent.accepted = Some((view.stream, what));
                T::EVERY
            }
            Err(trouble) => {
                share.told.store(0, Ordering::Relaxed);
                if matches!(trouble, Trouble::Unreachable(_)) {
                    sent.unanswered = Some(now);
                }
                let asked = trouble.wait().unwrap_or_default();
                sent.failed().min(T::LONGEST).max(asked).max(T::EVERY)
            }
        };
        let next = now + wait;
        sent.next = Some(next);
        Some(next.min(until))
    }

    /// Have the server show nothing, if it may be showing something and can be
    /// asked. Returns when to try again.
    async fn show_nothing<T: Shared>(
        &self,
        sent: &mut Sent<T>,
        key: &Key,
        me: &str,
        view: Option<View>,
    ) -> Option<Instant> {
        let there = view.filter(|it| it.connected && it.party);
        if there.is_none() && T::share(self).cut.borrow().is_none() {
            return None;
        }
        let shown = there.is_some_and(|it| it.shown);
        if !sent.held && !(sent.left && shown) {
            return None;
        }
        if let Some(retry) = sent.retry.filter(|retry| *retry > Instant::now()) {
            return Some(retry);
        }
        let _ = self.take_back(sent, key, me).await;
        sent.retry
    }

    async fn take_back<T: Shared>(
        &self,
        sent: &mut Sent<T>,
        key: &Key,
        me: &str,
    ) -> Result<(), Trouble> {
        let share = T::share(self);
        let trouble = match self.put::<T>(key, None).await {
            Ok(()) => None,
            // What the sign-in has shared has ended with it, and a server that
            // doesn't know this shows nothing.
            Err(trouble) if matches!(trouble.code(), "signed_out" | "not_found") => None,
            Err(trouble) => Some(trouble),
        };
        let now = Instant::now();
        let Some(trouble) = trouble else {
            // What got no answer could still arrive after this, but the server
            // takes nothing without a stream.
            let close = sent.held && sent.is_late();
            sent.dropped();
            sent.retry = sent.left.then_some(now + SEND_EVERY);
            share.note(sent);
            T::accepted(&self.0.live, key, 0, me, None);
            share.close_for(close.then_some(GONE));
            return Ok(());
        };
        // An open stream would keep alive what the server shows.
        sent.held = true;
        share.note(sent);
        let asked = trouble.wait().unwrap_or_default();
        sent.retry = Some(now + sent.failed().min(AGAIN).max(asked));
        // Unless it has been switched on again meanwhile.
        let account = fingerprint(&key.address, me);
        if share.wanted(&account).is_none() {
            share.close_for(Some(FORGOTTEN));
        }
        Err(trouble)
    }

    /// The player doesn't want to share any more. What was on its way to the
    /// server gets there first, or it could undo this.
    async fn stop_sharing<T: Shared>(&self) -> Result<(), Trouble> {
        let share = T::share(self);
        let mut sent = share.sent.lock().await;
        let Some((key, me)) = self.signed_in_as() else {
            return Ok(());
        };
        sent.follow(&key);
        let view = T::view(&self.0.live, &key, &me);
        let connected = view.as_ref().is_some_and(|it| it.connected);
        let shown = view.as_ref().is_some_and(|it| it.shown);
        if view.is_some_and(|it| it.connected && !it.party || it.lost >= FORGOTTEN) {
            sent.dropped();
            share.note(&sent);
            return Ok(());
        }
        if !sent.held && !(sent.left && (shown || !connected)) {
            return Ok(());
        }
        self.take_back(&mut sent, &key, &me).await
    }

    /// Wait until the stream says too that nothing is shown any more. It may go
    /// on saying so if another device of the player shares something.
    async fn settled<T: Shared>(&self) {
        let mut news = self.0.live.watch();
        let hidden = async {
            while let Some((key, me)) = self.signed_in_as() {
                let view = T::view(&self.0.live, &key, &me);
                if !view.is_some_and(|it| it.connected && it.shown) || news.changed().await.is_err()
                {
                    return;
                }
            }
        };
        let _ = timeout(SETTLED, hidden).await;
    }

    /// The companion is closing.
    pub async fn close(&self) {
        self.0.share.on.send_replace(None);
        self.0.vitals.on.send_replace(None);
        let stopping = async {
            tokio::join!(
                self.stop_sharing::<Whereabouts>(),
                self.stop_sharing::<Vitals>()
            )
        };
        let stopping = timeout(LAST_WORD, stopping);
        let _ = tokio::join!(stopping, self.keep_settled());
    }

    async fn save_sharing<T: Shared>(&self, account: Option<String>) -> Result<(), String> {
        let file = self.0.settings.clone();
        let file = file.ok_or("Could not find the user settings folder.")?;
        tokio::task::spawn_blocking(move || T::choose(&file, account))
            .await
            .unwrap_or_else(|_| Err("Could not save the setting.".into()))
    }

    /// Switching it off is done at once, whatever else is going on. Switching it
    /// on takes effect once it is saved, unless the player has chosen again.
    async fn set_sharing<T: Shared>(&self, on: bool) -> Result<(), Trouble> {
        if on && !SHARED_TELEMETRY {
            return Err(Trouble::refused("paused", T::PAUSED));
        }
        let share = T::share(self);
        let account = self.account();
        if on && account.is_none() {
            let message = "Sign in to the community first.";
            return Err(Trouble::refused("signed_out", message));
        }
        let choice = share.choices.fetch_add(1, Ordering::SeqCst) + 1;
        let is_last = || share.choices.load(Ordering::SeqCst) == choice;
        if on {
            let _saving = share.saving.lock().await;
            if is_last() {
                let saved = self.save_sharing::<T>(account.clone()).await;
                saved.map_err(|problem| Trouble::refused("not_saved", problem))?;
            }
            if is_last() {
                share.on.send_replace(account);
                share.mend();
            }
            return Ok(());
        }
        // Also what was chosen for another account, if nobody is signed in.
        share.on.send_if_modified(|on| {
            let is_this = on.is_some() && (account.is_none() || *on == account);
            on.take_if(|_| is_this).is_some()
        });
        let save = async {
            let _saving = share.saving.lock().await;
            if !is_last() {
                return Ok(());
            }
            let left = share.on.borrow().clone();
            self.save_sharing::<T>(left).await
        };
        let stop = async {
            self.stop_sharing::<T>().await?;
            self.settled::<T>().await;
            Ok::<_, Trouble>(())
        };
        let (saved, told) = tokio::join!(save, stop);
        let mut problems = Vec::new();
        if let Err(trouble) = told {
            problems.push(format!("{} {}", trouble.into_message(), T::STILL_SEEN));
        }
        if let Err(problem) = saved {
            problems.push(format!("{problem} {NOT_SAVED}"));
        } else if !problems.is_empty() {
            problems.insert(0, "Sharing is off now.".into());
        }
        if problems.is_empty() {
            return Ok(());
        }
        Err(Trouble::refused("unfinished", problems.join(" ")))
    }

    /// The player wants their party to see how they are doing, or not any more.
    pub async fn share_vitals(&self, on: bool) -> Result<(), ApiError> {
        let work = self.clone();
        let work = async move { work.set_sharing::<Vitals>(on).await };
        finish_or_trouble(work).await.map_err(refuse)
    }

    pub fn shares_vitals(&self) -> bool {
        let account = self.account();
        account.is_some_and(|account| self.0.vitals.is_on(&account))
    }
}

#[derive(Deserialize)]
pub struct ShareRequest {
    on: bool,
}

pub async fn set_share(
    Extension(community): Extension<Community>,
    Json(request): Json<ShareRequest>,
) -> NewsAnswer {
    let work = community.clone();
    let work = async move {
        let done = work.set_sharing::<Whereabouts>(request.on).await;
        done.map_err(Trouble::into_message)
    };
    finish(work).await?;
    Ok::<_, ApiError>(Json(community.news()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_switch_stands_above_whatever_was_chosen() {
        let share = Share::<Whereabouts>::new(None);
        share.on.send_replace(Some("mira".into()));
        assert_eq!(share.is_on("mira"), SHARED_TELEMETRY);
        assert!(!share.is_on("bo"));
    }

    #[test]
    fn what_is_never_shown_is_sent_less_and_less_until_it_was_for_a_while() {
        let mut sent = Sent::<Whereabouts>::default();
        for count in 1..5 {
            // It is accepted each time.
            sent.good = Some(Instant::now());
            sent.lost();
            assert_eq!(sent.unseen, count);
        }
        sent.good = Instant::now().checked_sub(LASTED);
        sent.lost();
        assert_eq!(sent.unseen, 1);
    }
}
