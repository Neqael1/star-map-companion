//! Sharing the ship and the place with the party, if the player wants that.
//!
//! Only these two ever leave the computer: `Whereabouts` has room for nothing
//! else from the game. They are sent while the switch is on, the game is
//! connected, and the player is in a party on a server that has squads, which
//! is how a server shows that it knows what to do with them. The app sends
//! them itself, so the page needn't be open.
//!
//! All of this is switched off unless `SHARED_TELEMETRY` is set. What is left then
//! is to have a server show nothing more of what was sent before that.
use std::{
    path::Path,
    sync::{
        Mutex, MutexGuard, OnceLock, PoisonError,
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
    Address, ApiError, Community, Key, Trouble, base64url, finish,
    live::{NewsAnswer, View, wait_after},
    plain,
};
use crate::{
    settings,
    telemetry::{SHARED_TELEMETRY, Snapshot},
    telemetry_service::{TelemetryService, TelemetryStatus},
};

/// The server takes no more than one in 3 seconds for long.
pub const SEND_EVERY: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 5_000 });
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

/// What the server has been told.
struct Sent {
    key: Option<Key>,
    /// The last stream there was, or 0.
    stream: u64,
    /// The server may have something from this app to show.
    held: bool,
    /// It may have something else from this device: from before this start, or
    /// because something got there late. If it shows anything, it is told not to.
    left: bool,
    /// What it has accepted, and on which stream.
    accepted: Option<(u64, Whereabouts)>,
    /// When it last accepted something, unless that came to nothing.
    good: Option<Instant>,
    failures: u32,
    /// When the server last gave no answer to something to show.
    unanswered: Option<Instant>,
    /// Nothing new is shown before this.
    next: Option<Instant>,
    /// The server isn't asked again to show nothing before this.
    retry: Option<Instant>,
}

impl Default for Sent {
    fn default() -> Self {
        Self {
            key: None,
            stream: 0,
            held: false,
            left: true,
            accepted: None,
            good: None,
            failures: 0,
            unanswered: None,
            next: None,
            retry: None,
        }
    }
}

impl Sent {
    /// Start anew if this is another sign-in.
    fn follow(&mut self, key: &Key) {
        if self.key.as_ref() != Some(key) {
            *self = Self {
                key: Some(key.clone()),
                ..Self::default()
            };
        }
    }

    /// Returns how long to wait after this failure.
    fn failed(&mut self) -> Duration {
        let lasted = self.good.take().is_some_and(|at| at.elapsed() >= LASTED);
        self.failures = if lasted { 1 } else { self.failures + 1 };
        self.accepted = None;
        wait_after(self.failures)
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

pub struct Share {
    /// For which account of which community it is on.
    on: watch::Sender<Option<String>>,
    /// Counts what the player chose, so that the last choice stands.
    choices: AtomicU64,
    /// Held while a choice is saved.
    saving: AsyncMutex<()>,
    game: OnceLock<TelemetryService>,
    /// Held while the server is told, so that it hears everything in order.
    sent: AsyncMutex<Sent>,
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

impl Share {
    pub fn new(settings: Option<&Path>) -> Self {
        if !SHARED_TELEMETRY && let Some(file) = settings {
            // Whoever wants to share once that is possible again has to say so
            // then. If this fails, there is the next start.
            let _ = settings::set_shares_as(file, None);
        }
        Self {
            on: watch::Sender::new(settings.and_then(settings::shares_as)),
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
    fn wanted(&self, account: &str) -> Option<(Whereabouts, Instant)> {
        if !self.is_on(account) {
            return None;
        }
        let (snapshot, until) = self.game.get()?.current()?;
        Some((Whereabouts::of(&snapshot), until))
    }

    fn trace(&self) -> MutexGuard<'_, Trace> {
        self.trace.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// To be done after every change to `sent`, before anything is waited for.
    fn note(&self, sent: &Sent) {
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
async fn follow(community: Community, game: watch::Receiver<TelemetryStatus>) {
    let mut on = Some(community.0.share.on.subscribe());
    let mut news = Some(community.0.live.watch());
    let mut game = Some(game);
    loop {
        let again = community.tell_party().await;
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
        if self.0.share.game.set(game.clone()).is_ok() {
            tokio::spawn(follow(self.clone(), game.watch()));
        }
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
    async fn put_status(&self, key: &Key, status: Option<&Whereabouts>) -> Result<(), Trouble> {
        let body = json!({ "status": status });
        let path = "/v1/live/status";
        let asking = self.ask(&key.address, Method::PUT, path, Some(key), Some(&body));
        asking.await.map(drop)
    }

    /// Bring what the server shows in line with what there is to share, and
    /// return when to look again if nothing changes until then.
    async fn tell_party(&self) -> Option<Instant> {
        let share = &self.0.share;
        let mut sent = share.sent.lock().await;
        let Some((key, me)) = self.signed_in_as() else {
            *sent = Sent::default();
            share.note(&sent);
            return None;
        };
        sent.follow(&key);
        let view = self.0.live.view(&key, &me);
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
        let Some((status, until)) = share.wanted(&account) else {
            share.told.store(0, Ordering::Relaxed);
            return self.show_nothing(&mut sent, &key, &me, view).await;
        };
        let Some(view) = view.filter(|it| it.connected && it.party) else {
            share.told.store(0, Ordering::Relaxed);
            return None;
        };

        let accepted = (sent.accepted.as_ref())
            .is_some_and(|(stream, last)| *stream == view.stream && *last == status);
        if accepted && view.shown {
            return Some(until);
        }
        let now = Instant::now();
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
            let next = now + sent.failed();
            sent.next = Some(next);
            return Some(next.min(until));
        }
        sent.held = true;
        share.note(&sent);
        let asked = self.0.live.states();
        let answer = self.put_status(&key, Some(&status)).await;
        let now = Instant::now();
        let wait = match answer {
            Ok(()) => {
                sent.good = Some(now);
                share.told.store(view.stream, Ordering::Relaxed);
                (self.0.live).show_status(&key, asked, &me, status.clone());
                sent.accepted = Some((view.stream, status));
                SEND_EVERY
            }
            Err(trouble) => {
                share.told.store(0, Ordering::Relaxed);
                if matches!(trouble, Trouble::Unreachable(_)) {
                    sent.unanswered = Some(now);
                }
                let asked = trouble.wait().unwrap_or_default();
                sent.failed().max(asked).max(SEND_EVERY)
            }
        };
        let next = now + wait;
        sent.next = Some(next);
        Some(next.min(until))
    }

    /// Have the server show nothing, if it may be showing something and can be
    /// asked. Returns when to try again.
    async fn show_nothing(
        &self,
        sent: &mut Sent,
        key: &Key,
        me: &str,
        view: Option<View>,
    ) -> Option<Instant> {
        let there = view.filter(|it| it.connected && it.party);
        if there.is_none() && self.0.share.cut.borrow().is_none() {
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

    async fn take_back(&self, sent: &mut Sent, key: &Key, me: &str) -> Result<(), Trouble> {
        let share = &self.0.share;
        let trouble = match self.put_status(key, None).await {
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
            self.0.live.hide_status(key, me);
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
    async fn stop_sharing(&self) -> Result<(), Trouble> {
        let mut sent = self.0.share.sent.lock().await;
        let Some((key, me)) = self.signed_in_as() else {
            return Ok(());
        };
        sent.follow(&key);
        let view = self.0.live.view(&key, &me);
        let connected = view.as_ref().is_some_and(|it| it.connected);
        let shown = view.as_ref().is_some_and(|it| it.shown);
        if view.is_some_and(|it| it.connected && !it.party || it.lost >= FORGOTTEN) {
            sent.dropped();
            self.0.share.note(&sent);
            return Ok(());
        }
        if !sent.held && !(sent.left && (shown || !connected)) {
            return Ok(());
        }
        self.take_back(&mut sent, &key, &me).await
    }

    /// Wait until the stream says too that nothing is shown any more. It may go
    /// on saying so if another device of the player shares something.
    async fn settled(&self) {
        let mut news = self.0.live.watch();
        let hidden = async {
            while let Some((key, me)) = self.signed_in_as() {
                let view = self.0.live.view(&key, &me);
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
        let stopping = timeout(LAST_WORD, self.stop_sharing());
        let _ = tokio::join!(stopping, self.keep_settled());
    }

    async fn save_sharing(&self, account: Option<String>) -> Result<(), String> {
        let file = self.0.settings.clone();
        let file = file.ok_or("Could not find the user settings folder.")?;
        tokio::task::spawn_blocking(move || settings::set_shares_as(&file, account))
            .await
            .unwrap_or_else(|_| Err("Could not save the setting.".into()))
    }

    /// Switching it off is done at once, whatever else is going on. Switching it
    /// on takes effect once it is saved, unless the player has chosen again.
    async fn set_sharing(&self, on: bool) -> Result<(), String> {
        if on && !SHARED_TELEMETRY {
            return Err(PAUSED.into());
        }
        let share = &self.0.share;
        let account = self.account();
        if on && account.is_none() {
            return Err("Sign in to the community first.".into());
        }
        let choice = share.choices.fetch_add(1, Ordering::SeqCst) + 1;
        let is_last = || share.choices.load(Ordering::SeqCst) == choice;
        if on {
            let _saving = share.saving.lock().await;
            if is_last() {
                self.save_sharing(account.clone()).await?;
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
            self.save_sharing(left).await
        };
        let stop = async {
            self.stop_sharing().await?;
            self.settled().await;
            Ok::<_, Trouble>(())
        };
        let (saved, told) = tokio::join!(save, stop);
        let mut problems = Vec::new();
        if let Err(trouble) = told {
            problems.push(format!("{} {STILL_SEEN}", trouble.into_message()));
        }
        if let Err(problem) = saved {
            problems.push(format!("{problem} {NOT_SAVED}"));
        } else if !problems.is_empty() {
            problems.insert(0, "Sharing is off now.".into());
        }
        if problems.is_empty() {
            return Ok(());
        }
        Err(problems.join(" "))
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
    finish(async move { work.set_sharing(request.on).await }).await?;
    Ok::<_, ApiError>(Json(community.news()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_switch_stands_above_whatever_was_chosen() {
        let share = Share::new(None);
        share.on.send_replace(Some("mira".into()));
        assert_eq!(share.is_on("mira"), SHARED_TELEMETRY);
        assert!(!share.is_on("bo"));
    }
}
