//! One background reader owns the credential and game connection. Browsers only
//! receive the public status and can disconnect without stopping the reader.
//!
//! The game sends a frame about 20 times a second for as long as the connection
//! lasts. The status is taken from one of them every 3 seconds, and the balances
//! with it. The vitals follow every change, as far as somebody can follow that.
use std::{
    collections::VecDeque,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::{Instant, sleep_until},
};

use crate::{
    game_log::EndedMission,
    telemetry::{self, Frame, Snapshot},
    vault::{self, Operation, Vault},
    vitals::{self, Vitals},
};

const POLL_INTERVAL: Duration = Duration::from_secs(3);
/// For how long the game may say nothing before it counts as gone.
const PATIENCE: Duration = Duration::from_secs(4);
const TIMED_OUT: &str = "Timed out waiting for Star Citizen telemetry.";
/// The vitals are told no more often than this.
const SHOW_EVERY: Duration = Duration::from_millis(250);
/// Older ones would only mislead.
const VITALS_AGE: Duration = Duration::from_secs(5);
/// The game never has to wait for long, and nothing piles up.
const FRAMES: usize = 8;
const MAX_RETRY: Duration = Duration::from_secs(30);
pub const MAX_AGE: Duration = Duration::from_secs(10);
/// It isn't known yet whether there is a saved passphrase.
const RESTORING: &str = "restoring";
const UNAVAILABLE: &str = "The telemetry background service is unavailable.";

#[derive(Clone, Serialize, Default)]
pub struct TelemetryStatus {
    pub configured: bool,
    pub remembered: bool,
    pub enabled: bool,
    pub phase: &'static str,
    pub message: String,
    pub warning: Option<&'static str>,
    pub snapshot: Option<Snapshot>,
    pub updated_at: Option<u64>,
    #[serde(skip)]
    received: Option<Instant>,
}

impl TelemetryStatus {
    fn set_phase(&mut self, phase: &'static str, message: impl Into<String>) {
        self.phase = phase;
        self.message = message.into();
    }

    fn connection(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.snapshot = None;
        self.received = None;
        self.updated_at = None;
        if enabled {
            self.set_phase("polling", "Connecting to game telemetry…");
        } else {
            self.set_phase("idle", "Live telemetry paused.");
        }
    }

    fn fresh(&self) -> Self {
        let mut status = self.clone();
        if status
            .received
            .is_some_and(|when| when.elapsed() >= MAX_AGE)
        {
            status.snapshot = None;
        }
        status
    }
}

/// The game doesn't say what a contract paid, so its pay is read from the balance.
/// The money can arrive a little before or after the log says the contract ended.
const PAID_BEFORE_MS: i64 = 5_000;
const PAID_AFTER_MS: i64 = 15_000;
/// Two contracts closer than this could each have caused the same change.
const CONTRACT_SPACING_MS: i64 = PAID_BEFORE_MS + PAID_AFTER_MS;
/// Answer only once no later contract or log line can change the answer.
const SETTLED_MS: i64 = CONTRACT_SPACING_MS + 5_000;
/// One missed poll leaves a longer gap than this between two readings.
const MAX_READING_GAP_MS: i64 = 5_000;
const MAX_BALANCES: usize = 500;

/// A balance and the times it was first and last seen without a change between.
#[derive(Clone, Copy)]
struct Balance {
    amount: i64,
    from: i64,
    to: i64,
    /// Polling went on without a gap since the balance before this one.
    joined: bool,
}

/// How the player's balance changed since the companion started, kept in memory only.
#[derive(Clone, Default)]
pub struct BalanceHistory {
    balances: VecDeque<Balance>,
    interrupted: bool,
}

impl BalanceHistory {
    /// Note that the balance can have changed unseen since the last reading.
    fn interrupt(&mut self) {
        self.interrupted = true;
    }

    fn record(&mut self, amount: Option<i64>, now: i64) {
        let Some(amount) = amount else {
            return self.interrupt();
        };
        if self.balances.back().is_some_and(|last| last.to > now) {
            // The clock was set back, so the earlier times mean nothing now.
            self.balances.clear();
        }
        let interrupted = std::mem::take(&mut self.interrupted);
        let last = self.balances.back_mut();
        let joined = !interrupted
            && last
                .as_ref()
                .is_some_and(|last| now - last.to <= MAX_READING_GAP_MS);
        match last {
            Some(last) if joined && last.amount == amount => last.to = now,
            _ => {
                self.balances.push_back(Balance {
                    amount,
                    from: now,
                    to: now,
                    joined,
                });
                if self.balances.len() > MAX_BALANCES {
                    self.balances.pop_front();
                }
            }
        }
    }

    /// The increase around `at`, if it is the only change and nothing went unseen.
    fn increase_around(&self, at: i64) -> Option<i64> {
        let (start, end) = (at - PAID_BEFORE_MS, at + PAID_AFTER_MS);
        if self.balances.front()?.from > start || self.balances.back()?.to < at + SETTLED_MS {
            return None;
        }
        let mut increase = None;
        for (before, after) in self.balances.iter().zip(self.balances.iter().skip(1)) {
            // The change happened at some moment between these two readings.
            if after.from < start || before.to > end {
                continue;
            }
            if !after.joined || increase.is_some() {
                return None;
            }
            increase = Some(after.amount - before.amount);
        }
        increase.filter(|amount| *amount > 0)
    }

    /// Fill in what each completed contract paid, where only that contract can explain it.
    pub fn credit(&self, ended: &mut [EndedMission]) {
        let times: Vec<_> = ended
            .iter()
            .map(|mission| (mission.id.clone(), mission.at))
            .collect();
        for mission in ended.iter_mut() {
            let Some(at) = mission.at.filter(|_| mission.outcome == "Complete") else {
                continue;
            };
            let alone = times.iter().all(|(id, other)| {
                *id == mission.id
                    || other.is_none_or(|other| (other - at).abs() > CONTRACT_SPACING_MS)
            });
            if alone {
                mission.earned = self.increase_around(at);
            }
        }
    }
}

enum Change {
    Configure(String, bool, bool),
    Pause,
    Resume,
    Forget,
}

type Command = (Change, oneshot::Sender<Result<TelemetryStatus, String>>);

#[derive(Clone)]
pub struct TelemetryService {
    commands: mpsc::Sender<Command>,
    status: watch::Receiver<TelemetryStatus>,
    vitals: watch::Receiver<Shown>,
    balances: Arc<Mutex<BalanceHistory>>,
}

impl TelemetryService {
    pub fn new() -> Self {
        Self::start(
            Vault::new(vault::keyring("game-telemetry")),
            |passphrase, frames| async move { telemetry::stream(&passphrase, frames).await },
        )
    }

    /// Connected to neither the keyring nor the game.
    #[cfg(test)]
    pub fn disconnected() -> Self {
        Self::start(Vault::new(|_| Ok(None)), |_, _| std::future::pending())
    }

    /// Says what a test wants the game to have said, so long ago.
    #[cfg(test)]
    pub fn scripted() -> (Self, impl Fn(Option<Snapshot>, Duration) + use<>) {
        let (publish, status) = watch::channel(TelemetryStatus::default());
        let service = Self {
            commands: mpsc::channel(1).0,
            status,
            vitals: watch::channel(None).1,
            balances: Arc::default(),
        };
        let say = move |snapshot: Option<Snapshot>, ago| {
            let received = snapshot
                .as_ref()
                .and_then(|_| Instant::now().checked_sub(ago));
            publish.send_replace(TelemetryStatus {
                snapshot,
                received,
                ..TelemetryStatus::default()
            });
        };
        (service, say)
    }

    /// Shows what a test wants of the player, and whether it is connected at all.
    #[cfg(test)]
    pub fn showing() -> (Self, impl Fn(bool, Option<Vitals>) + Clone + use<>) {
        let (publish, status) = watch::channel(TelemetryStatus::default());
        let (show, vitals) = watch::channel(None);
        let service = Self {
            commands: mpsc::channel(1).0,
            status,
            vitals,
            balances: Arc::default(),
        };
        let publish = Arc::new((publish, show));
        let say = move |enabled, vitals: Option<Vitals>| {
            publish.1.send_if_modified(|shown| {
                let was_nothing = std::mem::replace(shown, vitals.map(Arc::new)).is_none();
                shown.is_some() || !was_nothing
            });
            publish.0.send_if_modified(|status| {
                std::mem::replace(&mut status.enabled, enabled) != enabled
            });
        };
        (service, say)
    }

    /// `read` passes on every frame and returns why there are no more.
    fn start<F>(
        vault: Vault,
        read: impl Fn(Arc<str>, mpsc::Sender<Frame>) -> F + Send + Sync + 'static,
    ) -> Self
    where
        F: Future<Output = String> + Send + 'static,
    {
        let (commands, mut inbox) = mpsc::channel::<Command>(8);
        let (publish, status) = watch::channel(TelemetryStatus {
            phase: RESTORING,
            message: "Checking for a saved telemetry passphrase…".into(),
            ..Default::default()
        });
        let (show, vitals) = watch::channel(None);
        let balances = Arc::new(Mutex::new(BalanceHistory::default()));
        let history = balances.clone();
        tokio::spawn(async move {
            let mut worker = Worker::restore(vault, history).await;
            publish.send_replace(worker.status.clone());
            let mut display = Display::new(show);
            let mut stream: Option<Stream> = None;
            let mut next_try = Instant::now();
            let mut delay = POLL_INTERVAL;
            loop {
                let is_missing = worker.status.enabled && stream.is_none();
                let overdue = stream.as_ref().map(|stream| stream.overdue);
                // A command drops the connection or sleep. Nothing detached can
                // publish stale game data after pause or replacement.
                let failure = tokio::select! {
                    biased;
                    command = inbox.recv() => {
                        let Some((change, reply)) = command else { break };
                        stream = None;
                        display.clear();
                        let result = worker.apply(change).await;
                        publish.send_replace(worker.status.clone());
                        let _ = reply.send(result.map(|()| worker.status.fresh()));
                        delay = POLL_INTERVAL;
                        next_try = Instant::now();
                        continue;
                    }
                    () = until(display.next()) => {
                        display.catch_up();
                        continue;
                    }
                    heard = hear(&mut stream) => match heard {
                        Heard::Frame(frame) => {
                            display.note(&frame);
                            let snapshot = stream.as_mut().and_then(|it| it.sample(&frame));
                            if let Some(snapshot) = snapshot {
                                worker.record(Ok(snapshot)).await;
                                publish.send_replace(worker.status.clone());
                                delay = POLL_INTERVAL;
                            }
                            continue;
                        }
                        Heard::End(error) => {
                            stream = None;
                            error
                        }
                    },
                    () = until(overdue) => {
                        let is_empty = stream.as_mut().is_some_and(Stream::is_without_player);
                        if !is_empty {
                            stream = None;
                        }
                        TIMED_OUT.to_owned()
                    }
                    () = sleep_until(next_try), if is_missing => {
                        let passphrase = worker.passphrase.clone();
                        let passphrase = passphrase.expect("enabled telemetry requires a credential");
                        stream = Some(Stream::open(|frames| read(passphrase, frames)));
                        display.start_over();
                        continue;
                    }
                };
                worker.record(Err(failure)).await;
                publish.send_replace(worker.status.clone());
                if !worker.status.enabled {
                    display.clear();
                }
                if stream.is_none() {
                    next_try = Instant::now() + delay;
                    delay = (delay * 2).min(MAX_RETRY);
                }
            }
        });
        Self {
            commands,
            status,
            vitals,
            balances,
        }
    }

    /// Whether the player wants to be connected, as far as is known.
    pub fn is_wanted(&self) -> bool {
        let status = self.status.borrow();
        status.enabled || status.phase == RESTORING
    }

    /// How the player and what they fly are doing. `None` if that isn't known now.
    pub fn vitals(&self) -> watch::Receiver<Shown> {
        self.vitals.clone()
    }

    /// The balances seen so far. They are not part of the status, which devices poll.
    pub fn balances(&self) -> BalanceHistory {
        self.balances
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub async fn status(&self) -> TelemetryStatus {
        self.status.borrow().fresh()
    }

    /// Told every 3 seconds while the game answers, or if the connection is another one.
    pub fn watch(&self) -> watch::Receiver<TelemetryStatus> {
        self.status.clone()
    }

    /// What the game last said, and until when that counts.
    pub fn current(&self) -> Option<(Snapshot, Instant)> {
        let status = self.status.borrow();
        let until = status.received? + MAX_AGE;
        let snapshot = status.snapshot.clone()?;
        (until > Instant::now()).then_some((snapshot, until))
    }

    async fn change(&self, change: Change) -> Result<TelemetryStatus, String> {
        let (reply, receiver) = oneshot::channel();
        self.commands
            .send((change, reply))
            .await
            .map_err(|_| UNAVAILABLE)?;
        receiver.await.map_err(|_| UNAVAILABLE)?
    }

    pub async fn configure(
        &self,
        passphrase: String,
        remember: bool,
        enabled: bool,
    ) -> Result<TelemetryStatus, String> {
        let passphrase = passphrase.trim();
        validate(passphrase)?;
        self.change(Change::Configure(passphrase.into(), remember, enabled))
            .await
    }

    pub async fn resume(&self) -> Result<TelemetryStatus, String> {
        self.change(Change::Resume).await
    }

    pub async fn pause(&self) -> TelemetryStatus {
        self.change(Change::Pause).await.unwrap_or_else(unavailable)
    }

    pub async fn forget(&self) -> TelemetryStatus {
        self.change(Change::Forget)
            .await
            .unwrap_or_else(unavailable)
    }
}

fn unavailable(error: String) -> TelemetryStatus {
    TelemetryStatus {
        phase: "blocked",
        message: error,
        ..Default::default()
    }
}

fn validate(passphrase: &str) -> Result<(), String> {
    if passphrase.is_empty()
        || passphrase.len() > 128
        || !passphrase.bytes().all(|b| (0x20..=0x7e).contains(&b))
    {
        return Err("Enter a telemetry passphrase of 1 to 128 printable ASCII characters.".into());
    }
    Ok(())
}

/// One connection to the game.
struct Stream {
    /// Ends with the reason why there are no more frames.
    reading: Pin<Box<dyn Future<Output = String> + Send>>,
    frames: mpsc::Receiver<Frame>,
    end: Option<String>,
    reader: telemetry::Reader,
    /// When the next snapshot is to be taken, and until when one has to come.
    due: Instant,
    overdue: Instant,
    /// The last frame came while there was no player, and when.
    empty: Option<Instant>,
}

enum Heard {
    Frame(Box<Frame>),
    End(String),
}

impl Stream {
    fn open<F>(read: impl FnOnce(mpsc::Sender<Frame>) -> F) -> Self
    where
        F: Future<Output = String> + Send + 'static,
    {
        let (sender, frames) = mpsc::channel(FRAMES);
        let now = Instant::now();
        Self {
            reading: Box::pin(read(sender)),
            frames,
            end: None,
            reader: telemetry::Reader::default(),
            due: now,
            overdue: now + PATIENCE,
            empty: None,
        }
    }

    async fn hear(&mut self) -> Heard {
        loop {
            // What came before the end counts.
            if let Ok(mut frame) = self.frames.try_recv() {
                self.reader.note(&mut frame);
                return Heard::Frame(Box::new(frame));
            }
            if let Some(end) = self.end.take() {
                return Heard::End(end);
            }
            tokio::select! {
                biased;
                Some(mut frame) = self.frames.recv() => {
                    self.reader.note(&mut frame);
                    return Heard::Frame(Box::new(frame));
                }
                end = &mut self.reading => self.end = Some(end),
            }
        }
    }

    /// The snapshot from this frame, if it is time for one.
    fn sample(&mut self, frame: &Frame) -> Option<Snapshot> {
        let now = Instant::now();
        self.empty = frame.actor.is_none().then_some(now);
        if now < self.due {
            return None;
        }
        let snapshot = self.reader.snapshot(frame)?;
        self.due = now + POLL_INTERVAL;
        self.overdue = self.due + PATIENCE;
        Some(snapshot)
    }

    /// The game is in its menu or loading. A new connection would hear nothing
    /// else, and this one hears at once when the player is there again. But it
    /// has to go on saying so.
    fn is_without_player(&mut self) -> bool {
        self.overdue = Instant::now() + PATIENCE;
        self.empty.is_some_and(|at| at.elapsed() < PATIENCE)
    }
}

async fn hear(stream: &mut Option<Stream>) -> Heard {
    match stream {
        Some(stream) => stream.hear().await,
        None => std::future::pending().await,
    }
}

async fn until(at: Option<Instant>) {
    match at {
        Some(at) => sleep_until(at).await,
        None => std::future::pending().await,
    }
}

type Shown = Option<Arc<Vitals>>;

/// Tells what the frames say of the player and the vehicle, in a speed that
/// somebody can follow.
struct Display {
    show: watch::Sender<Shown>,
    reader: vitals::Observer,
    /// Something newer than what is shown.
    newer: Option<Option<Vitals>>,
    /// Nothing is shown before this.
    pause: Instant,
    expires: Option<Instant>,
}

impl Display {
    fn new(show: watch::Sender<Shown>) -> Self {
        Self {
            show,
            reader: vitals::Observer::default(),
            newer: None,
            pause: Instant::now(),
            expires: None,
        }
    }

    /// The connection is another one. What is shown stands until that says more.
    fn start_over(&mut self) {
        self.reader = vitals::Observer::default();
    }

    fn note(&mut self, frame: &Frame) {
        let Some(vitals) = self.reader.read(frame) else {
            return;
        };
        let now = Instant::now();
        self.expires = Some(now + VITALS_AGE);
        let is_shown = self.show.borrow().as_deref() == vitals.as_ref();
        self.newer = (!is_shown).then_some(vitals);
        if now >= self.pause {
            self.catch_up();
        }
    }

    /// When there is something to do, whatever the game says until then.
    fn next(&self) -> Option<Instant> {
        let pause = self.newer.as_ref().map(|_| self.pause);
        pause.into_iter().chain(self.expires).min()
    }

    fn catch_up(&mut self) {
        let now = Instant::now();
        if self.expires.is_some_and(|expires| expires <= now) {
            return self.clear();
        }
        if let Some(vitals) = self.newer.take_if(|_| self.pause <= now) {
            self.show.send_replace(vitals.map(Arc::new));
            self.pause = now + SHOW_EVERY;
        }
    }

    fn clear(&mut self) {
        self.newer = None;
        self.expires = None;
        self.show.send_if_modified(|shown| shown.take().is_some());
    }
}

struct Worker {
    vault: Vault,
    passphrase: Option<Arc<str>>,
    status: TelemetryStatus,
    balances: Arc<Mutex<BalanceHistory>>,
}

impl Worker {
    async fn restore(vault: Vault, balances: Arc<Mutex<BalanceHistory>>) -> Self {
        let mut worker = Self {
            vault,
            balances,
            passphrase: None,
            status: TelemetryStatus {
                phase: "idle",
                ..Default::default()
            },
        };
        match worker.vault.run(Operation::Load).await {
            Ok(Some(value)) => {
                if let Some((mode @ ("enabled" | "paused"), passphrase)) = value.split_once('\n')
                    && validate(passphrase).is_ok()
                {
                    worker.passphrase = Some(passphrase.into());
                    worker.status.configured = true;
                    worker.status.remembered = true;
                    worker.status.connection(mode == "enabled");
                } else {
                    worker.status.warning = Some(
                        "The saved telemetry credential is invalid. Enter the passphrase again.",
                    );
                }
            }
            Ok(None) => {}
            Err(()) => {
                worker.status.warning = Some(
                    "Could not read the system credential store. You can connect for this session.",
                )
            }
        }
        worker
    }

    fn update_balances(&self, update: impl FnOnce(&mut BalanceHistory)) {
        update(&mut self.balances.lock().unwrap_or_else(PoisonError::into_inner));
    }

    async fn apply(&mut self, change: Change) -> Result<(), String> {
        self.update_balances(BalanceHistory::interrupt);
        match change {
            Change::Configure(phrase, remember, enabled) => {
                self.passphrase = Some(phrase.into());
                self.status.configured = true;
                self.status.connection(enabled);
                if remember {
                    self.save().await;
                } else if self.status.remembered || self.status.warning.is_some() {
                    self.remove_saved().await;
                }
            }
            Change::Pause | Change::Resume => {
                let enabled = matches!(change, Change::Resume);
                if enabled && self.passphrase.is_none() {
                    return Err("Enter the Game Telemetry passphrase to connect.".into());
                }
                self.status.connection(enabled);
                if self.status.remembered && self.passphrase.is_some() {
                    self.save().await;
                }
            }
            Change::Forget => {
                self.passphrase = None;
                self.update_balances(|balances| *balances = BalanceHistory::default());
                self.status.configured = false;
                self.status.connection(false);
                self.remove_saved().await;
                self.status.set_phase(
                    "idle",
                    if self.status.warning.is_some() {
                        "Telemetry passphrase cleared from memory."
                    } else {
                        "Saved telemetry passphrase cleared."
                    },
                );
            }
        }
        Ok(())
    }

    async fn save(&mut self) {
        let mode = if self.status.enabled {
            "enabled"
        } else {
            "paused"
        };
        let phrase = self
            .passphrase
            .as_deref()
            .expect("saving a configured credential");
        // One OS entry makes the opt-in flag and credential an atomic record.
        let result = self
            .vault
            .run(Operation::Save(format!("{mode}\n{phrase}")))
            .await;
        if result.is_ok() {
            self.status.remembered = true;
            self.status.warning = None;
        } else {
            // If a previous enabled entry remains, try to prevent it from
            // reviving an old connection after a pause or credential change.
            let previous = self.status.remembered;
            self.status.remembered = false;
            self.status.warning = Some(
                "The system credential store could not save this passphrase. It is available for this session only.",
            );
            if previous && self.vault.run(Operation::Delete).await.is_err() {
                self.status.warning = Some(
                    "Could not update the system credential store. A previous connection may resume on restart.",
                );
            }
        }
    }

    async fn remove_saved(&mut self) {
        self.status.remembered = false;
        self.status.warning = self.vault.run(Operation::Delete).await.err().map(|()|
            "Could not clear the system credential store. A previously saved connection may resume on restart."
        );
    }

    async fn record(&mut self, result: Result<Snapshot, String>) {
        if result.is_err() {
            self.update_balances(BalanceHistory::interrupt);
        }
        match result {
            Ok(snapshot) => {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                self.update_balances(|balances| balances.record(snapshot.balance, now as i64));
                self.status.snapshot = Some(snapshot);
                self.status.received = Some(Instant::now());
                self.status.updated_at = Some(now);
                self.status
                    .set_phase("connected", "Live telemetry connected.");
            }
            Err(error)
                if error.contains("rejected the passphrase")
                    || error.contains("HTTP status 401")
                    || error.contains("HTTP status 403") =>
            {
                self.status.connection(false);
                if self.status.remembered {
                    self.save().await;
                }
                self.status.set_phase(
                    "blocked",
                    "Game telemetry rejected the passphrase. Update it to reconnect.",
                );
            }
            Err(error) => {
                self.status
                    .set_phase("retry", format!("{error} Retrying shortly."));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{pause, sleep, timeout};

    const DONE: i64 = 1_000_000;

    /// A reading every 3 seconds around DONE, with the balance at each time in seconds.
    fn polled(balance: impl Fn(i64) -> Option<i64>) -> BalanceHistory {
        let mut history = BalanceHistory::default();
        for second in (-30..=60).step_by(3) {
            history.record(balance(second), DONE + second * 1000);
        }
        history
    }

    fn ended(id: &str, outcome: &str, second: i64) -> EndedMission {
        EndedMission {
            id: id.into(),
            outcome: outcome.into(),
            at: Some(DONE + second * 1000),
            earned: None,
        }
    }

    fn earned<const N: usize>(
        history: &BalanceHistory,
        mut missions: [EndedMission; N],
    ) -> [Option<i64>; N] {
        history.credit(&mut missions);
        missions.map(|mission| mission.earned)
    }

    /// 500 at first, and `amounts` more from each given second on.
    fn paid(amounts: &[(i64, i64)]) -> BalanceHistory {
        polled(|second| {
            let received = amounts.iter().filter(|(from, _)| second >= *from);
            Some(500 + received.map(|(_, amount)| amount).sum::<i64>())
        })
    }

    #[test]
    fn a_single_increase_beside_a_single_completion_is_its_pay() {
        for second in [-3, 0, 3, 12] {
            let history = paid(&[(second, 48_000)]);
            assert_eq!(
                earned(&history, [ended("a", "Complete", 0)]),
                [Some(48_000)]
            );
        }
        // Changes well before or after it belong to something else.
        let history = paid(&[(-15, -900), (3, 48_000), (24, 70)]);
        assert_eq!(
            earned(
                &history,
                [ended("old", "Complete", -500), ended("a", "Complete", 0)]
            ),
            [None, Some(48_000)]
        );
    }

    #[test]
    fn a_completion_that_something_else_could_explain_is_not_credited() {
        let complete = || ended("a", "Complete", 0);
        for amounts in [
            &[][..],
            &[(3, -200)],
            &[(3, 48_000), (9, 100)],
            &[(3, 48_000), (9, -48_000)],
            &[(-3, -100), (3, 48_000)],
            &[(30, 48_000)],
        ] {
            assert_eq!(earned(&paid(amounts), [complete()]), [None], "{amounts:?}");
        }
        let history = paid(&[(3, 48_000)]);
        for second in [-20, -8, 0, 5, 20] {
            for outcome in ["Complete", "Abandon", "Fail"] {
                let [earned, _] = earned(&history, [complete(), ended("b", outcome, second)]);
                assert_eq!(earned, None, "{outcome} at {second}");
            }
        }
        for outcome in ["Fail", "Abandon", ""] {
            assert_eq!(earned(&history, [ended("a", outcome, 0)]), [None]);
        }
        let mut undated = complete();
        undated.at = None;
        assert_eq!(earned(&history, [undated]), [None]);
        // The same contract logged twice is still one contract.
        assert_eq!(
            earned(&history, [complete(), complete()]),
            [Some(48_000), Some(48_000)]
        );
    }

    #[test]
    fn a_gap_in_polling_leaves_the_pay_unknown() {
        let after = |second| if second >= 3 { 48_500 } else { 500 };
        let read = |lost: &dyn Fn(i64) -> bool| {
            earned(
                &polled(|second| (!lost(second)).then(|| after(second))),
                [ended("a", "Complete", 0)],
            )
        };
        assert_eq!(read(&|_| false), [Some(48_000)]);
        for missed in [-3, 0, 3, 6, 15] {
            assert_eq!(read(&|second| second == missed), [None], "{missed}");
        }
        // Started or stopped polling too close to the completion.
        assert_eq!(read(&|second| second < 0), [None]);
        assert_eq!(read(&|second| second > 21), [None]);
        // A gap elsewhere doesn't matter.
        assert_eq!(read(&|second| second < -9 || second == 30), [Some(48_000)]);

        let mut slow = BalanceHistory::default();
        for second in (-30..=60).step_by(6) {
            slow.record(Some(after(second)), DONE + second * 1000);
        }
        assert_eq!(earned(&slow, [ended("a", "Complete", 0)]), [None]);
    }

    #[test]
    fn pay_is_reported_once_it_can_no_longer_become_ambiguous() {
        let mut history = BalanceHistory::default();
        for second in (-30..=60).step_by(3) {
            let amount = if second >= 3 { 48_500 } else { 500 };
            history.record(Some(amount), DONE + second * 1000);
            let expected = (second * 1000 >= SETTLED_MS).then_some(48_000);
            assert_eq!(
                earned(&history, [ended("a", "Complete", 0)]),
                [expected],
                "{second}"
            );
        }
    }

    #[test]
    fn balance_history_is_bounded_and_survives_a_clock_change() {
        let mut history = BalanceHistory::default();
        for reading in 0..2_000 {
            history.record(Some(reading), reading * 3_000);
        }
        assert_eq!(history.balances.len(), MAX_BALANCES);
        for _ in 0..2_000 {
            history.record(Some(2_000), 6_000_000);
        }
        assert_eq!(history.balances.len(), MAX_BALANCES);
        history.record(Some(1), 0);
        assert_eq!(history.balances.len(), 1);
    }

    #[derive(Clone, Default)]
    struct Memory(Arc<Mutex<Option<String>>>);

    impl Memory {
        fn vault(&self) -> Vault {
            let memory = self.clone();
            Vault::new(move |op| {
                let mut value = memory.0.lock().unwrap();
                match op {
                    Operation::Load => return Ok(value.clone()),
                    Operation::Save(record) => *value = Some(record),
                    Operation::Delete => *value = None,
                }
                Ok(None)
            })
        }
    }

    async fn phase(service: &TelemetryService, phase: &str) -> TelemetryStatus {
        let mut view = service.status.clone();
        timeout(Duration::from_secs(20), view.wait_for(|s| s.phase == phase))
            .await
            .expect("phase did not arrive")
            .unwrap()
            .clone()
    }

    /// A frame with this much money in it.
    fn frame(balance: i64) -> Frame {
        let state = telemetry::ActorState {
            uec_balance: balance,
            ..Default::default()
        };
        Frame {
            actor: Some(telemetry::ActorFrame {
                state: Some(state),
                vitals: None,
            }),
            ..Frame::default()
        }
    }

    /// The same with this much health left, of 100.
    fn hurt(health: f32) -> Frame {
        let mut frame = frame(500);
        let gauge = telemetry::Gauge {
            current: health,
            max: 100.0,
        };
        frame.actor.as_mut().unwrap().vitals = Some(telemetry::ActorVitals {
            health: Some(gauge),
            ..Default::default()
        });
        frame
    }

    /// The other end of a connection to the game.
    struct Game {
        phrase: Arc<str>,
        frames: mpsc::Sender<Frame>,
        end: oneshot::Sender<String>,
    }

    impl Game {
        async fn say(&self, frame: Frame) {
            assert!(self.frames.send(frame).await.is_ok(), "still listening");
        }

        /// The same frame 20 times a second for so long.
        async fn go_on(&self, frame: &Frame, time: Duration) {
            let until = Instant::now() + time;
            while Instant::now() < until {
                self.say(frame.clone()).await;
                sleep(Duration::from_millis(50)).await;
            }
        }

        fn end(self, error: &str) {
            self.end.send(error.into()).unwrap();
        }
    }

    /// A service that is connected to a game with each new connection.
    async fn playing(vault: Vault) -> (TelemetryService, mpsc::UnboundedReceiver<Game>) {
        let (started, games) = mpsc::unbounded_channel();
        let service = TelemetryService::start(vault, move |phrase, frames| {
            let (end, ended) = oneshot::channel();
            let game = Game {
                phrase,
                frames,
                end,
            };
            assert!(started.send(game).is_ok());
            async move { ended.await.unwrap() }
        });
        let configured = service.configure("first".into(), false, true).await;
        assert!(configured.unwrap().enabled);
        (service, games)
    }

    /// Says something once, and then nothing until the connection is dropped.
    async fn says(frame: Frame, frames: mpsc::Sender<Frame>) -> String {
        let _ = frames.send(frame).await;
        std::future::pending().await
    }

    #[tokio::test]
    async fn readings_feed_the_history_until_the_connection_is_forgotten() {
        let service =
            TelemetryService::start(Memory::default().vault(), |_, to| says(frame(500), to));
        service.configure("a".into(), false, true).await.unwrap();
        phase(&service, "connected").await;
        assert_eq!(service.balances().balances[0].amount, 500);
        service.forget().await;
        assert!(service.balances().balances.is_empty());
    }

    #[tokio::test]
    async fn paused_credentials_restore_without_contacting_the_game() {
        let memory = Memory::default();
        let start = || {
            TelemetryService::start(memory.vault(), |phrase, frames| {
                assert_eq!(&*phrase, "example");
                says(frame(0), frames)
            })
        };
        let service = start();
        let saved = service
            .configure(" example ".into(), true, false)
            .await
            .unwrap();
        assert!(saved.configured && saved.remembered && !saved.enabled);
        drop(service);
        let restored = start();
        let idle = phase(&restored, "idle").await;
        assert!(idle.configured && idle.remembered && !idle.enabled);
        restored.resume().await.unwrap();
        phase(&restored, "connected").await;
        drop(restored);
        let resumed = start();
        let connected = phase(&resumed, "connected").await;
        assert!(connected.snapshot.is_some() && connected.updated_at.is_some());
        assert!(
            !serde_json::to_string(&connected)
                .unwrap()
                .contains("example")
        );
        let paused = resumed.pause().await;
        assert!(paused.snapshot.is_none() && !paused.enabled);
        drop(resumed);
        let paused = start();
        assert!(phase(&paused, "idle").await.remembered);
        let forgotten = paused.forget().await;
        assert!(!forgotten.configured && !forgotten.remembered);
        assert!(memory.0.lock().unwrap().is_none());
        assert!(paused.resume().await.is_err());
    }

    #[tokio::test]
    async fn replacing_or_pausing_a_credential_cancels_the_only_reader() {
        let (service, mut games) = playing(Memory::default().vault()).await;
        let old = games.recv().await.unwrap();
        assert_eq!(&*old.phrase, "first");
        for _ in 0..12 {
            assert!(service.clone().status().await.enabled);
        }
        assert!(games.try_recv().is_err());
        service
            .configure("second".into(), false, true)
            .await
            .unwrap();
        assert!(old.end.is_closed() && old.frames.is_closed());
        let pending = games.recv().await.unwrap();
        assert_eq!(&*pending.phrase, "second");
        pending.say(hurt(50.0)).await;
        phase(&service, "connected").await;
        assert!(service.vitals().borrow().is_some());
        service.pause().await;
        assert!(pending.end.is_closed() && pending.frames.is_closed());
        assert!(service.status().await.snapshot.is_none());
        assert_eq!(*service.vitals().borrow(), None);
        assert!(games.try_recv().is_err());
    }

    #[tokio::test]
    async fn locked_store_keeps_session_live_and_rejected_auth_stops_retries() {
        let service =
            TelemetryService::start(Vault::new(|_| Err(())), |phrase, frames| async move {
                if &*phrase == "wrong" {
                    return "Star Citizen rejected the passphrase.".into();
                }
                says(frame(0), frames).await
            });
        for invalid in ["".to_owned(), "a\nb".to_owned(), "a".repeat(129)] {
            assert!(service.configure(invalid, true, true).await.is_err());
        }
        service
            .configure("session".into(), true, true)
            .await
            .unwrap();
        let live = phase(&service, "connected").await;
        assert!(live.configured && !live.remembered && live.warning.is_some());
        service.configure("wrong".into(), true, true).await.unwrap();
        let rejected = phase(&service, "blocked").await;
        assert!(!rejected.enabled && rejected.snapshot.is_none());
        assert!(!serde_json::to_string(&rejected).unwrap().contains("wrong"));
    }

    #[tokio::test]
    async fn retries_back_off_and_old_snapshots_expire_without_a_browser() {
        let (service, mut games) = playing(Memory::default().vault()).await;
        let mut game = games.recv().await.unwrap();
        pause();
        game.say(frame(0)).await;
        phase(&service, "connected").await;
        for seconds in [3, 6, 12, 24, 30, 30] {
            game.end("No game connection.");
            // Wait for the timer and the reader's next turn. A single yield
            // after advancing the clock need not schedule both of them.
            let start = Instant::now();
            let expected = Duration::from_secs(seconds);
            game = timeout(expected + Duration::from_millis(20), games.recv())
                .await
                .expect("scheduled try")
                .unwrap();
            assert!(start.elapsed() + Duration::from_millis(20) >= expected);
        }
        let status = service.status().await;
        assert!(status.snapshot.is_none() && status.enabled);
        assert_eq!(status.phase, "retry");
        // What works starts the waits from the beginning.
        game.say(frame(0)).await;
        phase(&service, "connected").await;
        let mut dead = hurt(50.0);
        let events = vec![telemetry::GameEvent { kind: 2 }];
        dead.events = Some(telemetry::EventsFrame { events });
        game.say(dead).await;
        game.end("No game connection.");
        let start = Instant::now();
        let game = games.recv().await.unwrap();
        assert!(start.elapsed() < Duration::from_secs(4));
        // Nobody knows what has happened in between.
        let condition = async || {
            sleep(SHOW_EVERY).await;
            let shown = service.vitals().borrow().clone();
            serde_json::json!(shown.unwrap().player)["condition"].clone()
        };
        assert_eq!(condition().await, "dead");
        game.say(hurt(50.0)).await;
        assert_eq!(condition().await, "up");
    }

    #[tokio::test]
    async fn one_connection_is_read_as_often_as_many_were() {
        let (service, mut games) = playing(Memory::default().vault()).await;
        let game = games.recv().await.unwrap();
        pause();
        let mut status = service.watch();
        let started = Instant::now();
        let counting = async {
            let mut readings = 0;
            loop {
                status.changed().await.unwrap();
                readings += usize::from(status.borrow().phase == "connected");
                if readings == 21 {
                    return started.elapsed();
                }
            }
        };
        let paid = frame(500);
        let playing = game.go_on(&paid, Duration::from_secs(62));
        let (time, ()) = tokio::join!(counting, playing);
        // One at once, and 20 more every 3 seconds.
        assert!((60_000..=61_100).contains(&time.as_millis()), "{time:?}");
        assert!(games.try_recv().is_err());
        // A payment that the game counts up on the screen is still one change.
        for amount in (1_000..=48_000).step_by(1_000) {
            game.say(frame(amount)).await;
            sleep(Duration::from_millis(5)).await;
        }
        game.go_on(&frame(48_000), Duration::from_secs(4)).await;
        let balances = service.balances().balances;
        assert!(balances.len() <= 3, "{}", balances.len());
        assert_eq!(balances.back().unwrap().amount, 48_000);
        assert!(balances.iter().skip(1).all(|it| it.joined));
    }

    #[tokio::test]
    async fn a_game_that_falls_silent_is_gone_even_if_the_connection_stays() {
        let (service, mut games) = playing(Memory::default().vault()).await;
        let game = games.recv().await.unwrap();
        pause();
        game.say(hurt(50.0)).await;
        phase(&service, "connected").await;
        let silent = Instant::now();
        assert!(service.current().is_some());
        let mut vitals = service.vitals();
        let gone = timeout(MAX_AGE, vitals.wait_for(Option::is_none)).await;
        assert!(gone.expect("too old").is_ok());
        assert_eq!(silent.elapsed().as_secs(), 5);
        assert!(service.status().await.snapshot.is_some());
        let retry = phase(&service, "retry").await;
        assert_eq!(silent.elapsed().as_secs(), 7);
        assert!(retry.message.starts_with(TIMED_OUT));
        assert!(game.frames.is_closed(), "a new connection may help");
        let again = games.recv().await.unwrap();
        assert_eq!(silent.elapsed().as_secs(), 10);
        assert!(service.status().await.snapshot.is_none());
        // This one says nothing from the start.
        let next = games.recv().await.unwrap();
        assert!(again.frames.is_closed());
        assert_eq!(silent.elapsed().as_secs(), 10 + 4 + 6);
        next.say(frame(900)).await;
        phase(&service, "connected").await;
        // Nobody knows what has happened in between.
        let balances = service.balances().balances;
        assert_eq!(balances.len(), 2);
        assert!(!balances[1].joined);
    }

    #[tokio::test]
    async fn a_game_without_a_player_is_waited_for_on_the_same_connection() {
        let (service, mut games) = playing(Memory::default().vault()).await;
        let game = games.recv().await.unwrap();
        pause();
        game.say(frame(500)).await;
        phase(&service, "connected").await;
        // In the menu, or while something loads.
        game.go_on(&Frame::default(), Duration::from_secs(120))
            .await;
        let status = service.status().await;
        assert!(status.snapshot.is_none() && status.phase == "retry");
        assert!(status.message.starts_with(TIMED_OUT));
        assert!(games.try_recv().is_err());
        assert_eq!(*service.vitals().borrow(), None);
        game.say(frame(700)).await;
        let waited = Instant::now();
        phase(&service, "connected").await;
        assert!(waited.elapsed() < Duration::from_millis(50));
        assert!(!service.balances().balances[1].joined);
        // Then it falls silent there.
        game.say(Frame::default()).await;
        phase(&service, "retry").await;
        let again = timeout(MAX_RETRY * 2, games.recv()).await;
        assert!(again.expect("another connection").is_some());
    }

    #[tokio::test]
    async fn a_contract_that_never_comes_is_asked_for_again() {
        let (service, mut games) = playing(Memory::default().vault()).await;
        let game = games.recv().await.unwrap();
        pause();
        let tracking = |title: Option<&str>| {
            let mut frame = frame(500);
            let details = title.map(|title| telemetry::ContractDetails {
                title: title.into(),
                ..Default::default()
            });
            let state = frame.actor.as_mut().unwrap().state.as_mut().unwrap();
            state.tracked_contract = Some(telemetry::ActorContract {
                revision: 7,
                details,
            });
            frame
        };
        let saying = async {
            while !game.frames.is_closed() {
                let _ = game.frames.send(tracking(None)).await;
                sleep(Duration::from_millis(50)).await;
            }
        };
        saying.await;
        assert_eq!(service.status().await.phase, "retry");
        assert!(service.status().await.snapshot.is_none());
        let game = games.recv().await.unwrap();
        // Said once, it is known for as long as the connection lasts.
        game.say(tracking(Some("Haul"))).await;
        game.go_on(&tracking(None), Duration::from_secs(20)).await;
        let status = service.status().await;
        assert_eq!(status.phase, "connected");
        assert_eq!(status.snapshot.unwrap().title.as_deref(), Some("Haul"));
        assert!(games.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_burst_is_told_a_few_times_a_second_and_its_end_always() {
        let (service, mut games) = playing(Memory::default().vault()).await;
        let game = games.recv().await.unwrap();
        pause();
        let shown = service.vitals();
        let health = || {
            let shown = shown.borrow().clone();
            shown.and_then(|it| it.player.as_ref().unwrap().health)
        };
        let mut vitals = service.vitals();
        let told = Arc::new(Mutex::new(Vec::new()));
        let telling = tokio::spawn({
            let told = told.clone();
            async move {
                while vitals.changed().await.is_ok() {
                    vitals.borrow_and_update();
                    told.lock().unwrap().push(Instant::now());
                }
            }
        });
        for health in (1..=100).rev() {
            game.say(hurt(health as f32)).await;
            sleep(Duration::from_millis(20)).await;
        }
        // Nothing comes after the last one, and it still arrives.
        sleep(SHOW_EVERY).await;
        assert_eq!(health(), Some(1));
        let times = std::mem::take(&mut *told.lock().unwrap());
        assert!((7..=10).contains(&times.len()), "{}", times.len());
        assert!(times.windows(2).all(|it| it[1] - it[0] >= SHOW_EVERY));
        // Nothing new is nothing to tell.
        game.go_on(&hurt(1.2), Duration::from_secs(20)).await;
        assert!(told.lock().unwrap().is_empty());
        // After a while of nothing, the first is told at once.
        game.say(hurt(80.0)).await;
        sleep(Duration::from_millis(1)).await;
        assert_eq!(health(), Some(80));
        // There and back within a moment leaves nothing to tell.
        game.say(hurt(70.0)).await;
        game.say(hurt(80.0)).await;
        sleep(SHOW_EVERY * 2).await;
        assert_eq!(told.lock().unwrap().len(), 1);
        telling.abort();
    }

    #[tokio::test]
    async fn a_passphrase_that_is_replaced_in_the_game_ends_it_at_once() {
        let (service, mut games) = playing(Memory::default().vault()).await;
        let game = games.recv().await.unwrap();
        // What came before the end still counts.
        game.say(hurt(50.0)).await;
        game.say(frame(700)).await;
        game.end("Star Citizen rejected the passphrase.");
        let status = phase(&service, "blocked").await;
        assert!(!status.enabled && status.snapshot.is_none());
        assert_eq!(service.balances().balances.len(), 1);
        assert_eq!(*service.vitals().borrow(), None);
        pause();
        sleep(MAX_RETRY * 2).await;
        assert!(games.try_recv().is_err());
    }

    #[tokio::test]
    async fn what_comes_together_with_the_end_counts() {
        let service = TelemetryService::start(Memory::default().vault(), |_, frames| async move {
            frames.send(frame(700)).await.unwrap();
            "Star Citizen rejected the passphrase.".into()
        });
        service.configure("a".into(), false, true).await.unwrap();
        phase(&service, "blocked").await;
        assert_eq!(service.balances().balances.len(), 1);
    }
}
