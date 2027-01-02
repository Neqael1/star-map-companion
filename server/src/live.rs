//! The live connection: a stream that tells a member who is online, how their
//! party is doing, that there is something new about hauls or operations and
//! which of their hauls have a party, as soon as that changes.
//!
//! All of it is in memory only and gone when the server stops. Who appears
//! offline must not be given away, not even by a stream that says something at
//! that moment. So a stream only speaks when what its own reader may see has
//! changed, and only then starts to wait for more to tell together.
//!
//! How the members of a party are doing would change every line, so it has lines
//! of its own. They neither hold up the others nor are held up by them.

mod hub;

use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderName, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use hyper::body::{Bytes, Frame};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use tokio::{
    select,
    sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
    time::{Instant, sleep, sleep_until, timeout},
};

use self::hub::{
    Card, Expected, Hub, Known, Opened, ShownParty, State as Told, Status, ToldVitals, Vitals, Who,
};
use crate::{
    caller::Caller,
    problem::Problem,
    serve::Stay,
    store::{Account, Database},
    web::{App, Id, body, body_if_any},
};

/// Whether members of a party may share what the game says about them. While this
/// is off, nothing of that is taken from any app, so there is nothing to show.
pub const SHARED_TELEMETRY: bool = cfg!(feature = "shared-telemetry");

/// Streams at once, of everyone together. With the other connections this stays
/// below the 1024 files that a program may often have open.
const STREAMS: usize = if cfg!(test) { 40 } else { 400 };
/// Often enough for a reverse proxy, which usually gives up after a minute.
const PING: Duration = Duration::from_secs(25);
/// What changes within this time is told together.
const TOGETHER: Duration = Duration::from_millis(300);
/// The same for ships, places, hauls and operations alone. They change often, and each time
/// whoever is concerned is told everything, over a connection that may be
/// somebody's home.
const MOST_TOGETHER: Duration = Duration::from_secs(2);
/// How often a reader is told how their party is doing.
const VITALS_EVERY: Duration = Duration::from_secs(1);
/// What this may send to all members of one party together, in bytes per second.
/// The server may be at somebody's home, where 2 Mbit/s are a good part of what
/// can be sent. A party that needs more is told less often. It counts by party,
/// or one could notice from the delay that another is sharing something.
const VITALS_UPLOAD: usize = 250_000;
/// However much there is to tell.
const VITALS_LATEST: Duration = Duration::from_secs(10);
/// How often to see for certain that the session hasn't ended.
const RECHECK: Duration = Duration::from_secs(5 * 60);
/// For a reader to take the next line. Nothing piles up meanwhile.
const STALLED: Duration = Duration::from_secs(30);

pub struct Live {
    hub: Mutex<Hub>,
    /// Told after every change, whoever it concerns. Only what members share with
    /// their party is told to the streams of that party alone.
    changed: watch::Sender<()>,
    /// Told when time alone may change something sooner than before, although
    /// there is nothing that every stream would have to look at.
    sooner: Notify,
    seats: Arc<Semaphore>,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            hub: Mutex::default(),
            changed: watch::Sender::new(()),
            sooner: Notify::new(),
            seats: Arc::new(Semaphore::new(STREAMS)),
        }
    }
}

impl Live {
    fn hub(&self) -> MutexGuard<'_, Hub> {
        self.hub.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub fn hauls(&self) -> u64 {
        self.hub().hauls()
    }

    #[cfg(test)]
    pub fn operations(&self) -> u64 {
        self.hub().operations()
    }

    #[cfg(test)]
    pub fn changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    fn change<T>(&self, work: impl FnOnce(&mut Hub, Instant) -> T) -> T {
        let result = {
            let (mut hub, now) = (self.hub(), Instant::now());
            hub.settle(now);
            let result = work(&mut hub, now);
            hub.settle(now);
            result
        };
        self.changed.send_replace(());
        result
    }

    /// Tell how many changes of hauls there have been, which everybody may know,
    /// and whom those with a party concern now. That moves nothing else, so that
    /// nobody learns more from it.
    ///
    /// The caller holds the database, so no haul can get a party meanwhile. What
    /// can't be read now is told with the next change.
    pub fn follow_hauls(&self, database: &Database) {
        let revision = database.haul_revision().unwrap_or_default();
        let with_party = {
            let hub = self.hub();
            if revision <= hub.hauls() {
                return;
            }
            hub.hauls_with_party()
        };
        let concerns: Result<HashMap<_, HashSet<_>>, _> = with_party
            .into_iter()
            .filter_map(|haul| {
                let concerned = database.concerned_by_open_haul(&haul).transpose()?;
                Some(concerned.map(|concerned| (haul, concerned)))
            })
            .collect();
        if let Ok(concerns) = concerns {
            self.hub().tell_hauls(revision, concerns);
            self.changed.send_replace(());
        }
    }

    /// Tell how many changes of operations there have been, which everybody may
    /// know. What can't be read now is told with the next change.
    pub fn follow_operations(&self, database: &Database) {
        let revision = database.operation_revision().unwrap_or_default();
        {
            let mut hub = self.hub();
            if revision <= hub.operations() {
                return;
            }
            hub.tell_operations(revision);
        }
        self.changed.send_replace(());
    }

    /// Notice for as long as the server runs who has been gone for too long.
    pub async fn keep(self: Arc<Self>) {
        let mut changed = self.changed.subscribe();
        loop {
            changed.borrow_and_update();
            let next = self.hub().next();
            let due = async {
                match next {
                    Some(next) => sleep_until(next).await,
                    None => std::future::pending().await,
                }
            };
            select! {
                _ = changed.changed() => {}
                () = self.sooner.notified() => {}
                () = due => {
                    // An app may have said meanwhile that it is still there.
                    let is_due = self.hub().next().is_some_and(|next| next <= Instant::now());
                    if is_due {
                        self.change(|_, _| ());
                    }
                }
            }
        }
    }

    /// End all streams at once and open no more.
    pub fn close(&self) {
        self.change(|hub, _| hub.close_all());
    }

    /// Something in the database has changed. The caller still holds it, so no
    /// stream can open meanwhile with a session that is just ending.
    pub fn follow_changes(&self, database: &mut Database) {
        self.follow_hauls(database);
        self.follow_operations(database);
        let new_password = database.take_new_password();
        let (accounts, sessions, has_parties) = {
            let hub = self.hub();
            (hub.accounts(), hub.sessions(), hub.has_parties())
        };
        // First, and by the account: after a new password there is no session
        // whose end would tell.
        let gone = database.without_account(accounts).unwrap_or_default();
        if !gone.is_empty() {
            self.change(|hub, now| hub.forget(&gone, now));
        }
        if sessions.is_empty() {
            return;
        }
        // What can't be read now is logged, and every stream looks again later.
        let ended = database.ended(sessions).unwrap_or_default();
        let names = if has_parties {
            database.shown_names().unwrap_or_default()
        } else {
            HashMap::new()
        };
        if ended.is_empty() && names.is_empty() {
            return;
        }
        self.change(|hub, now| {
            hub.end(&ended, new_password.as_deref(), now);
            hub.rename(&names);
        });
    }
}

/// Where an app says that it is still there.
pub const HERE: &str = "/v1/live/here";
/// Where an app says which ship the player controls and where they are.
pub const STATUS: &str = "/v1/live/status";
/// Where an app says what the player wants their party to know.
pub const CARD: &str = "/v1/live/card";
/// Where an app says how the player and their ship are doing.
pub const VITALS: &str = "/v1/live/vitals";

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        // Or asking for nothing but the headers would open a stream too.
        .route("/v1/live", get(watch_live).head(async || Problem::NotFound))
        .route(HERE, post(still_here))
        .route(STATUS, put(set_status))
        .route(CARD, put(set_card))
        .route(VITALS, put(set_vitals))
        .route("/v1/live/visible", put(set_visible))
        .route("/v1/party", post(make_party).delete(leave_party))
        .route("/v1/party/join", post(join_party))
        .route("/v1/party/members/{id}", delete(remove_from_party))
        .route("/v1/party/members/{id}/squad", put(put_in_squad))
        .route("/v1/party/leader", put(make_leader))
        .route("/v1/hauls/{id}/party", post(enter_party_for_haul))
        .route("/v1/party/squads", post(make_squad))
        .route(
            "/v1/party/squads/{id}",
            put(change_squad).delete(delete_squad),
        )
}

/// Closes its stream when it is dropped, whatever the reason.
struct Watching {
    live: Arc<Live>,
    who: Who,
    stream: Opened,
}

impl Drop for Watching {
    fn drop(&mut self) {
        let (account, number) = (&self.who.account, self.stream.number);
        self.live.change(|hub, now| hub.close(account, number, now));
    }
}

/// The lines of a stream on their way to the reader.
struct Lines {
    lines: mpsc::Receiver<Bytes>,
    /// The connection has it too, which may take longer to end.
    _seat: Arc<OwnedSemaphorePermit>,
}

impl hyper::body::Body for Lines {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let line = self.lines.poll_recv(context);
        line.map(|line| line.map(|line| Ok(Frame::data(line))))
    }
}

fn who(
    database: &Database,
    account: &Account,
    session: [u8; 32],
    web: bool,
) -> Result<Who, Problem> {
    Ok(Who {
        account: (*account.id).into(),
        session,
        web,
        visible: database.is_visible(&account.id)?,
    })
}

async fn watch_live(
    State(app): State<Arc<App>>,
    caller: Caller,
    stay: Option<Extension<Stay>>,
) -> Result<Response, Problem> {
    let live = app.store().live().clone();
    let web = matches!(caller, Caller::Web(_));
    let (watching, seat) = app
        .signed_in(caller, move |database, account, session| {
            let seats = live.seats.clone().try_acquire_owned();
            let seat = seats.map_err(|_| Problem::Unavailable)?;
            let who = who(database, &account, session, web)?;
            let stream = live.change(|hub, now| hub.open(&who, now))?;
            Ok((Watching { live, who, stream }, seat))
        })
        .await?;
    // Room for one line. Whoever doesn't read finds the latest state later, and
    // never a queue of old ones.
    let (sender, lines) = mpsc::channel(1);
    let (running, over) = oneshot::channel();
    let seat = Arc::new(seat);
    if let Some(Extension(stay)) = stay {
        stay.until(over, seat.clone());
    }
    tokio::spawn(async move {
        let _running = running;
        follow(app, caller, watching, sender).await;
    });
    let headers = [
        (header::CONTENT_TYPE, "application/x-ndjson"),
        // Tells nginx and others like it to pass on every line at once.
        (HeaderName::from_static("x-accel-buffering"), "no"),
    ];
    let lines = Lines { lines, _seat: seat };
    Ok((headers, Body::new(lines)).into_response())
}

/// Write to a stream until it ends, from here or from the other side.
async fn follow(app: Arc<App>, caller: Caller, mut watching: Watching, lines: mpsc::Sender<Bytes>) {
    let (live, who) = (watching.live.clone(), watching.who.clone());
    let news = watching.stream.news.clone();
    let vitals = watching.stream.vitals.clone();
    let known = watch::Sender::default();
    select! {
        _ = &mut watching.stream.ended => {}
        () = lines.closed() => {}
        () = write(&app, caller, &live, &who, &news, &known, &lines) => {}
        () = write_vitals(&live, &who, &vitals, known.subscribe(), &lines) => {}
    }
}

/// Something is new since the reader was told: wait for what else is. Not for
/// long, unless it is only about where others are or about hauls and operations.
async fn gather(
    live: &Live,
    account: &str,
    told: &Told,
    changed: &mut watch::Receiver<()>,
    news: &Notify,
) {
    let latest = Instant::now() + MOST_TOGETHER;
    let may_wait = || {
        let state = live.hub().view(account);
        state.is_some_and(|state| state.may_wait(told))
    };
    while may_wait() {
        select! {
            _ = changed.changed() => {}
            () = news.notified() => {}
            () = sleep_until(latest) => return,
        }
    }
    sleep(TOGETHER).await;
}

/// Write how the members of the party are doing, as far as the reader already
/// knows who is in it. Ends when nobody reads any more.
async fn write_vitals(
    live: &Live,
    who: &Who,
    news: &Notify,
    mut known: watch::Receiver<Known>,
    lines: &mpsc::Sender<Bytes>,
) {
    if !SHARED_TELEMETRY || who.web {
        return std::future::pending().await;
    }
    let account = &*who.account;
    let mut changed = live.changed.subscribe();
    let mut told = ToldVitals::default();
    let (mut last, mut pause) = (None, VITALS_EVERY);
    loop {
        if let Some(last) = last {
            sleep_until(last + VITALS_EVERY).await;
        }
        changed.borrow_and_update();
        let now = {
            let known = known.borrow_and_update();
            live.hub().vitals_for(account, &told, &known)
        };
        // Whoever wants to be seen no longer doesn't wait for the others.
        let due = now.map(|now| match last {
            Some(last) if !now.takes_back() => last + pause,
            _ => Instant::now(),
        });
        let is_due = due.is_some_and(|due| due <= Instant::now());
        if !is_due {
            let due = async {
                match due {
                    Some(due) => sleep_until(due).await,
                    None => std::future::pending().await,
                }
            };
            select! {
                _ = changed.changed() => {}
                _ = known.changed() => {}
                () = news.notified() => {}
                () = due => {}
            }
            continue;
        }
        let Ok(Ok(place)) = timeout(STALLED, lines.reserve()).await else {
            return;
        };
        // There may be something newer by now.
        let (now, readers) = {
            let known = known.borrow();
            let hub = live.hub();
            let now = hub.vitals_for(account, &told, &known);
            if let Some(now) = &now {
                told.add(now, &known);
            }
            (now, hub.readers(account))
        };
        let Some(now) = now else {
            continue;
        };
        let mut line = serde_json::to_vec(&now).expect("vitals are always JSON");
        line.push(b'\n');
        let cost = Duration::from_secs(1) * (line.len() * readers) as u32 / VITALS_UPLOAD as u32;
        pause = cost.clamp(VITALS_EVERY, VITALS_LATEST);
        last = Some(Instant::now());
        place.send(line.into());
    }
}

async fn write(
    app: &App,
    caller: Caller,
    live: &Live,
    who: &Who,
    news: &Notify,
    known: &watch::Sender<Known>,
    lines: &mpsc::Sender<Bytes>,
) {
    let (account, session) = (&*who.account, who.session);
    let send = async |line: Vec<u8>| {
        let sent = timeout(STALLED, lines.send(line.into())).await;
        matches!(sent, Ok(Ok(())))
    };
    let mut changed = live.changed.subscribe();
    let mut told: Option<Told> = None;
    let mut ping = Instant::now() + PING;
    let mut check = Instant::now() + RECHECK;
    loop {
        changed.borrow_and_update();
        let mut state = live.hub().view(account);
        if let Some(told) = told.as_ref().filter(|told| state.as_ref() != Some(told)) {
            gather(live, account, told, &mut changed, news).await;
            changed.borrow_and_update();
            state = live.hub().view(account);
        }
        if state.is_none() {
            return;
        }
        if state != told {
            let mut line = serde_json::to_vec(&state).expect("a state is always JSON");
            line.push(b'\n');
            if !send(line).await {
                return;
            }
            told = state;
            known.send_replace(told.as_ref().map(hub::State::known).unwrap_or_default());
            ping = Instant::now() + PING;
        }
        select! {
            _ = changed.changed() => {}
            () = news.notified() => {}
            () = sleep_until(ping) => {
                if !send(b"{\"type\":\"ping\"}\n".to_vec()).await {
                    return;
                }
                ping = Instant::now() + PING;
            }
            () = sleep_until(check) => {
                if app.may_ask(caller, |_| Ok(())).await == Err(Problem::SignedOut) {
                    live.change(|hub, now| hub.end(&[session], None, now));
                    return;
                }
                check = Instant::now() + RECHECK;
            }
        }
    }
}

/// Nothing is looked up or written for this, because every app asks once a
/// minute. A key that doesn't belong to an open stream changes nothing.
async fn still_here(State(app): State<Arc<App>>, caller: Caller) -> Result<Json<Value>, Problem> {
    let Caller::App(session) = caller else {
        return Err(Problem::SignedOut);
    };
    // Nobody is told: this changes nothing that can be seen.
    let open = app.store().live().hub().here(&session, Instant::now());
    Ok(Json(json!({ "open": open })))
}

#[derive(Deserialize)]
struct Visible {
    visible: bool,
}

async fn set_visible(
    State(app): State<Arc<App>>,
    caller: Caller,
    request: Request,
) -> Result<StatusCode, Problem> {
    app.may_ask(caller, |_| Ok(())).await?;
    let Visible { visible } = body(request).await?;
    let live = app.store().live().clone();
    app.signed_in(caller, move |database, account, _| {
        // Then there is nobody to tell, however often this is asked.
        if database.is_visible(&account.id)? == visible {
            return Ok(());
        }
        if visible {
            live.hub().show_again(&account.id, Instant::now())?;
        }
        database.set_visible(&account.id, visible)?;
        live.change(|hub, _| hub.set_visible(&account.id, visible));
        Ok(())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

const NOT_FOR_BROWSERS: Problem =
    Problem::NotAllowed("Parties are only for Star Map Companion, not for the browser.");

/// For what may be null but not left out.
fn given<'de, T: Deserialize<'de>, D: Deserializer<'de>>(from: D) -> Result<T, D::Error> {
    T::deserialize(from)
}

#[derive(Deserialize)]
struct NewStatus {
    #[serde(deserialize_with = "given")]
    status: Option<Status>,
}

/// Never written down anywhere, neither in the database nor in the log.
async fn set_status(
    State(app): State<Arc<App>>,
    caller: Caller,
    request: Request,
) -> Result<StatusCode, Problem> {
    let account = app
        .signed_in(caller, |_, account, _| Ok(account.id))
        .await?;
    let Caller::App(session) = caller else {
        return Err(NOT_FOR_BROWSERS);
    };
    let NewStatus { status } = body(request).await?;
    if status.is_some() && !SHARED_TELEMETRY {
        return Err(Problem::SharingOff);
    }
    let status = status.map(Status::checked).transpose()?;
    // If the session has ended meanwhile, the hub doesn't know it any more.
    let mut hub = app.store().live().hub();
    match status {
        Some(status) => hub.share(&account, &session, status, Instant::now())?,
        None => hub.stop_sharing(&account, &session),
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct NewVitals {
    #[serde(deserialize_with = "given")]
    vitals: Option<Vitals>,
}

/// Never written down anywhere either.
async fn set_vitals(
    State(app): State<Arc<App>>,
    caller: Caller,
    request: Request,
) -> Result<StatusCode, Problem> {
    let live = app.store().live();
    // This comes once a second from everyone, so the database is only asked about
    // those without a stream.
    let is_connected = match &caller {
        Caller::App(session) => live.hub().is_connected(session),
        _ => false,
    };
    if !is_connected {
        app.may_ask(caller, |_| Ok(())).await?;
    }
    let Caller::App(session) = caller else {
        return Err(NOT_FOR_BROWSERS);
    };
    let NewVitals { vitals } = body(request).await?;
    if vitals.is_some() && !SHARED_TELEMETRY {
        return Err(Problem::SharingOff);
    }
    let is_sooner = live.hub().share_vitals(&session, vitals, Instant::now())?;
    if is_sooner {
        live.sooner.notify_one();
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct NewCard {
    #[serde(deserialize_with = "given")]
    card: Option<Card>,
}

/// Never written down either.
async fn set_card(
    State(app): State<Arc<App>>,
    caller: Caller,
    request: Request,
) -> Result<StatusCode, Problem> {
    app.may_ask(caller, |_| Ok(())).await?;
    if matches!(caller, Caller::Web(_)) {
        return Err(NOT_FOR_BROWSERS);
    }
    let NewCard { card } = body(request).await?;
    let card = card.map(Card::checked).transpose()?.flatten();
    let (live, at) = (app.store().live().clone(), app.now() / 1000);
    // The database is held meanwhile, so the session can't end before this.
    app.signed_in(caller, move |_, account, _| {
        let mut hub = live.hub();
        hub.show_card(&account.id, card, at, Instant::now())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Do `work` for a caller who may be in a party. It is told their name as others
/// see it, and holds the database, so that nothing can change there before the
/// party does.
async fn with_app<T: Send + 'static>(
    app: &App,
    caller: Caller,
    work: impl FnOnce(&Database, &Live, &Who, String) -> Result<T, Problem> + Send + 'static,
) -> Result<T, Problem> {
    let live = app.store().live().clone();
    let web = matches!(caller, Caller::Web(_));
    app.signed_in(caller, move |database, account, session| {
        if web {
            return Err(NOT_FOR_BROWSERS);
        }
        let who = who(database, &account, session, web)?;
        let names = database.shown_names()?;
        let name = names.get(&account.id).cloned().unwrap_or(account.name);
        work(database, &live, &who, name)
    })
    .await
}

/// Do `work` with the caller's party. It is told their name as others see it.
async fn in_party<T: Send + 'static>(
    app: &App,
    caller: Caller,
    work: impl FnOnce(&mut Hub, &Who, String, Instant) -> Result<T, Problem> + Send + 'static,
) -> Result<T, Problem> {
    with_app(app, caller, move |_, live, who, name| {
        live.change(|hub, now| work(hub, who, name, now))
    })
    .await
}

/// The party that somebody is in after a change.
fn party_after(hub: &mut Hub, who: &Who, now: Instant) -> Result<ShownParty, Problem> {
    // Somebody who just came may count as offline only from now on.
    hub.settle(now);
    hub.party(&who.account)
}

/// Do `work`, and answer with the party the caller is in then.
async fn change_party(
    app: &App,
    caller: Caller,
    work: impl FnOnce(&mut Hub, &Who, String, Instant) -> Result<(), Problem> + Send + 'static,
) -> Result<Json<ShownParty>, Problem> {
    in_party(app, caller, move |hub, who, name, now| {
        work(hub, who, name, now)?;
        party_after(hub, who, now)
    })
    .await
    .map(Json)
}

async fn make_party(
    State(app): State<Arc<App>>,
    caller: Caller,
) -> Result<Json<ShownParty>, Problem> {
    change_party(&app, caller, Hub::make).await
}

#[derive(Deserialize)]
struct Code {
    code: String,
}

async fn join_party(
    State(app): State<Arc<App>>,
    caller: Caller,
    request: Request,
) -> Result<Json<ShownParty>, Problem> {
    app.may_ask(caller, |_| Ok(())).await?;
    let Code { code } = body(request).await?;
    change_party(&app, caller, move |hub, who, name, now| {
        hub.join(who, name, &code, now)
    })
    .await
}

#[derive(Default, Deserialize)]
struct Entering {
    #[serde(default, deserialize_with = "some")]
    expect: Option<Expected>,
}

/// No code is needed for this: whom the haul concerns is asked in the database.
async fn enter_party_for_haul(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
    request: Request,
) -> Result<Json<ShownParty>, Problem> {
    app.may_ask(caller, |_| Ok(())).await?;
    if matches!(caller, Caller::Web(_)) {
        return Err(NOT_FOR_BROWSERS);
    }
    let Entering { expect } = body_if_any(request).await?;
    with_app(&app, caller, move |database, live, who, name| {
        let concerns = database.concerned_by_haul(&id, &who.account)?;
        live.change(|hub, now| {
            hub.enter_for_haul(who, name, &id, concerns, expect, now)?;
            party_after(hub, who, now)
        })
    })
    .await
    .map(Json)
}

async fn leave_party(State(app): State<Arc<App>>, caller: Caller) -> Result<StatusCode, Problem> {
    in_party(&app, caller, |hub, who, _, now| {
        hub.leave(&who.account, now);
        Ok(())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_from_party(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
) -> Result<Json<ShownParty>, Problem> {
    change_party(&app, caller, move |hub, who, _, now| {
        hub.remove(&who.account, &id, now)
    })
    .await
}

#[derive(Deserialize)]
struct NewLeader {
    id: String,
}

async fn make_leader(
    State(app): State<Arc<App>>,
    caller: Caller,
    request: Request,
) -> Result<Json<ShownParty>, Problem> {
    app.may_ask(caller, |_| Ok(())).await?;
    let NewLeader { id } = body(request).await?;
    change_party(&app, caller, move |hub, who, _, _| {
        hub.lead(&who.account, &id)
    })
    .await
}

async fn change_squads(
    app: &App,
    caller: Caller,
    work: impl FnOnce(&mut Hub, &str) -> Result<(), Problem> + Send + 'static,
) -> Result<Json<ShownParty>, Problem> {
    change_party(app, caller, |hub, who, _, now| {
        hub.change_squads(&who.account, now, work)
    })
    .await
}

#[derive(Deserialize)]
struct NewSquad {
    name: String,
}

async fn make_squad(
    State(app): State<Arc<App>>,
    caller: Caller,
    request: Request,
) -> Result<Json<ShownParty>, Problem> {
    app.may_ask(caller, |_| Ok(())).await?;
    let NewSquad { name } = body(request).await?;
    change_squads(&app, caller, move |hub, by| hub.make_squad(by, &name)).await
}

#[derive(Deserialize)]
struct SquadChange {
    name: Option<String>,
    /// Nobody leads it with null, and nothing changes if it is left out.
    #[serde(default, deserialize_with = "some")]
    lead: Option<Option<String>>,
}

fn some<'de, T: Deserialize<'de>, D: Deserializer<'de>>(from: D) -> Result<Option<T>, D::Error> {
    T::deserialize(from).map(Some)
}

async fn change_squad(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
    request: Request,
) -> Result<Json<ShownParty>, Problem> {
    app.may_ask(caller, |_| Ok(())).await?;
    let SquadChange { name, lead } = body(request).await?;
    change_squads(&app, caller, move |hub, by| {
        let lead = lead.as_ref().map(Option::as_deref);
        hub.change_squad(by, &id, name.as_deref(), lead)
    })
    .await
}

async fn delete_squad(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
) -> Result<Json<ShownParty>, Problem> {
    change_squads(&app, caller, move |hub, by| hub.delete_squad(by, &id)).await
}

#[derive(Deserialize)]
struct ToSquad {
    #[serde(deserialize_with = "given")]
    squad: Option<String>,
}

async fn put_in_squad(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
    request: Request,
) -> Result<Json<ShownParty>, Problem> {
    app.may_ask(caller, |_| Ok(())).await?;
    let ToSquad { squad } = body(request).await?;
    change_squads(&app, caller, move |hub, by| {
        hub.put_in_squad(by, &id, squad.as_deref())
    })
    .await
}
