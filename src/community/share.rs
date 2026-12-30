//! Sharing the ship and the place with the party, if the player wants that.
//!
//! Only these two ever leave the computer: `Whereabouts` has room for nothing
//! else from the game. They are sent while the switch is on, the game is
//! connected, and the player is in a party on a server that has squads, which
//! is how a server shows that it knows what to do with them. The app sends
//! them itself, so the page needn't be open.
use std::{
    path::Path,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use axum::{Extension, Json, http::Method};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::{
    sync::{Mutex as AsyncMutex, watch},
    time::{Instant, sleep_until, timeout},
};

use super::{
    ApiError, Community, Key, Trouble, finish,
    live::{NewsAnswer, View, wait_after},
    plain,
};
use crate::{
    settings,
    telemetry::Snapshot,
    telemetry_service::{TelemetryService, TelemetryStatus},
};

/// The server takes no more than one in 3 seconds for long.
pub const SEND_EVERY: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 5_000 });
/// By then the server shows what it has accepted, unless it has lost it. It
/// takes about 2 seconds, to tell the party of several changes together.
pub const SHOWN_BY: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 12_000 });
/// By then the server has given up on a device without a stream, which takes it
/// 30 seconds.
pub const GONE: Duration = Duration::from_millis(if cfg!(test) { 1_000 } else { 35_000 });
/// What the server has shown for so long starts the waits from the beginning.
const LASTED: Duration = Duration::from_millis(if cfg!(test) { 1_000 } else { 60_000 });
/// A request without an answer may still reach the server for so long.
const LATE: Duration = Duration::from_secs(120);
/// How long quitting may take because of this.
const LAST_WORD: Duration = Duration::from_secs(2);
/// What the server accepts.
const TEXT_LIMIT: usize = 80;
pub const PLACE_LIMIT: usize = 8;

const STILL_SEEN: &str = "Sharing is off now, but your party may still see your ship and location for up to 30 more seconds.";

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
#[derive(Default)]
struct Sent {
    key: Option<Key>,
    /// The server may have something from this app to show.
    held: bool,
    /// It may have something from before this start, say after a crash.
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

impl Sent {
    /// Returns how long to wait after this failure.
    fn failed(&mut self, asked: Option<Duration>) -> Duration {
        let lasted = self.good.take().is_some_and(|at| at.elapsed() >= LASTED);
        self.failures = if lasted { 1 } else { self.failures + 1 };
        self.accepted = None;
        wait_after(self.failures).max(asked.unwrap_or_default())
    }

    /// The server has dropped it by itself, as it does with the party.
    fn dropped(&mut self) {
        self.held = false;
        self.left = false;
        self.accepted = None;
    }
}

pub struct Share {
    on: watch::Sender<bool>,
    game: OnceLock<TelemetryService>,
    /// Held while the server is told, so that it hears everything in order.
    sent: AsyncMutex<Sent>,
    /// The stream on which the server last accepted what there is to share, or 0.
    told: AtomicU64,
    /// The stream has to stay closed, so that the server gives up on this device.
    cut: watch::Sender<bool>,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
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
}

impl Share {
    pub fn new(settings: Option<&Path>) -> Self {
        let on = settings.is_some_and(settings::share_with_party);
        Self {
            on: watch::Sender::new(on),
            game: OnceLock::new(),
            sent: AsyncMutex::new(Sent {
                left: on,
                ..Sent::default()
            }),
            told: AtomicU64::new(0),
            cut: watch::Sender::new(false),
        }
    }

    pub fn is_on(&self) -> bool {
        *self.on.borrow()
    }

    /// What there is to share, and until when that is known.
    fn wanted(&self) -> Option<(Whereabouts, Instant)> {
        if !self.is_on() {
            return None;
        }
        let (snapshot, until) = self.game.get()?.current()?;
        Some((Whereabouts::of(&snapshot), until))
    }

    /// `squads` tells whether the server knows them, if there is a party.
    pub fn shown(&self, stream: u64, connected: bool, squads: Option<bool>) -> Shown {
        let on = self.is_on();
        let state = match squads {
            Some(false) => Phase::Unsupported,
            _ if !on => Phase::Off,
            None if connected => Phase::NoParty,
            _ if self.wanted().is_none() => Phase::NoGame,
            _ if connected && self.told.load(Ordering::Relaxed) == stream => Phase::Sharing,
            _ => Phase::Trying,
        };
        Shown { on, state }
    }

    /// Let the stream be opened again.
    pub fn mend(&self) {
        self.cut.send_if_modified(std::mem::take);
    }

    /// Wait until the stream has to be closed.
    pub async fn cut_off(&self) {
        let _ = self.cut.subscribe().wait_for(|cut| *cut).await;
    }

    /// Wait until it may be opened again: the server has been told after all, or
    /// has given up on this device by now.
    pub async fn mended(&self) {
        let mut cut = self.cut.subscribe();
        let _ = timeout(GONE, cut.wait_for(|cut| !*cut)).await;
        self.mend();
    }
}

async fn changed<T>(source: &mut Option<watch::Receiver<T>>) {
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
    fn signed_in_as(&self) -> Option<(Key, String)> {
        let state = self.state();
        let session = state.session.as_ref()?;
        Some((session.key.clone()?, session.account.id.clone()))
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
            if sent.key.is_some() {
                *sent = Sent::default();
            }
            return None;
        };
        if sent.key.as_ref() != Some(&key) {
            *sent = Sent {
                left: sent.left && sent.key.is_none(),
                key: Some(key.clone()),
                ..Sent::default()
            };
        }
        let view = self.0.live.view(&key, &me);
        if view.as_ref().is_some_and(|it| it.connected && !it.party) {
            sent.dropped();
        }
        let Some((status, until)) = share.wanted() else {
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
            let next = now + sent.failed(None);
            sent.next = Some(next);
            return Some(next.min(until));
        }
        sent.held = true;
        let asked = self.0.live.states();
        let answer = self.put_status(&key, Some(&status)).await;
        let now = Instant::now();
        let wait = match answer {
            Ok(()) => {
                sent.left = false;
                sent.good = Some(now);
                share.told.store(view.stream, Ordering::Relaxed);
                (self.0.live).show_status(&key, asked, &me, Some(status.clone()));
                sent.accepted = Some((view.stream, status));
                SEND_EVERY
            }
            Err(trouble) => {
                share.told.store(0, Ordering::Relaxed);
                if matches!(trouble, Trouble::Unreachable(_)) {
                    sent.unanswered = Some(now);
                }
                sent.failed(trouble.wait()).max(SEND_EVERY)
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
        if there.is_none() && !*self.0.share.cut.borrow() {
            return None;
        }
        let shown = there.is_some_and(|it| it.shown);
        if !sent.held && !(sent.left && shown) {
            sent.left = false;
            return None;
        }
        if let Some(retry) = sent.retry.filter(|retry| *retry > Instant::now()) {
            return Some(retry);
        }
        let _ = self.take_back(sent, key, me).await;
        sent.retry
    }

    async fn take_back(&self, sent: &mut Sent, key: &Key, me: &str) -> Result<(), Trouble> {
        let asked = self.0.live.states();
        let answer = self.put_status(key, None).await;
        match &answer {
            Ok(()) => {
                sent.dropped();
                sent.retry = None;
                self.0.live.show_status(key, asked, me, None);
                // What got no answer could still arrive after this, but the
                // server takes nothing without a stream.
                let late = sent.unanswered.take();
                let late = late.is_some_and(|at| at.elapsed() < LATE);
                self.0.share.cut.send_replace(late);
            }
            Err(trouble) => sent.retry = Some(Instant::now() + sent.failed(trouble.wait())),
        }
        answer
    }

    /// The player doesn't want to share any more. What was on its way to the
    /// server gets there first, or it could undo this.
    async fn stop_sharing(&self) -> Result<(), Trouble> {
        let mut sent = self.0.share.sent.lock().await;
        let Some((key, me)) = self.signed_in_as() else {
            return Ok(());
        };
        if !sent.held || sent.key.as_ref() != Some(&key) {
            return Ok(());
        }
        let view = self.0.live.view(&key, &me);
        if view.is_some_and(|it| it.connected && !it.party) {
            return Ok(());
        }
        self.take_back(&mut sent, &key, &me).await
    }

    /// The companion is closing.
    pub async fn close(&self) {
        self.0.share.on.send_replace(false);
        let _ = timeout(LAST_WORD, self.stop_sharing()).await;
    }

    async fn save_sharing(&self, on: bool) -> Result<(), String> {
        let file = self.0.settings.clone();
        let file = file.ok_or("Could not find the user settings folder.")?;
        tokio::task::spawn_blocking(move || settings::set_share_with_party(&file, on))
            .await
            .unwrap_or_else(|_| Err("Could not save the setting.".into()))
    }

    async fn set_sharing(&self, on: bool) -> Result<(), String> {
        let share = &self.0.share;
        if on {
            self.save_sharing(true).await?;
            share.on.send_replace(true);
            share.mend();
            return Ok(());
        }
        share.on.send_replace(false);
        let (saved, told) = tokio::join!(self.save_sharing(false), self.stop_sharing());
        if let Err(trouble) = told {
            // Unless it has been switched on again meanwhile.
            if !share.is_on() {
                share.cut.send_replace(true);
            }
            return Err(format!("{} {STILL_SEEN}", trouble.into_message()));
        }
        saved.map_err(|problem| {
            format!("{problem} Sharing is off now, but may be on again when the app restarts.")
        })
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
