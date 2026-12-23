//! One background poller owns the credential and game connection. Browsers only
//! receive the public status and can disconnect without stopping the poller.
use std::{
    sync::{Arc, mpsc as blocking},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::{Instant, sleep_until, timeout},
};

use crate::telemetry::{self, Snapshot};

const POLL_INTERVAL: Duration = Duration::from_secs(3);
const MAX_RETRY: Duration = Duration::from_secs(30);
const MAX_AGE: Duration = Duration::from_secs(10);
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
}

impl TelemetryService {
    pub fn new() -> Self {
        Self::start(Vault::new(keyring_operation), |passphrase| async move {
            telemetry::read_snapshot(&passphrase).await
        })
    }

    fn start<F>(vault: Vault, read: impl Fn(Arc<str>) -> F + Send + Sync + 'static) -> Self
    where
        F: Future<Output = Result<Snapshot, String>> + Send,
    {
        let (commands, mut inbox) = mpsc::channel::<Command>(8);
        let (publish, status) = watch::channel(TelemetryStatus {
            phase: "restoring",
            message: "Checking for a saved telemetry passphrase…".into(),
            ..Default::default()
        });
        tokio::spawn(async move {
            let mut worker = Worker::restore(vault).await;
            publish.send_replace(worker.status.clone());
            let mut next_poll = Instant::now();
            let mut delay = POLL_INTERVAL;
            loop {
                // A command drops the in-flight read or sleep. No detached
                // poll can publish stale game data after pause or replacement.
                tokio::select! {
                    biased;
                    command = inbox.recv() => {
                        let Some((change, reply)) = command else { break };
                        let result = worker.apply(change).await;
                        publish.send_replace(worker.status.clone());
                        let _ = reply.send(result.map(|()| worker.status.fresh()));
                        delay = POLL_INTERVAL;
                        next_poll = Instant::now();
                    }
                    result = async {
                        sleep_until(next_poll).await;
                        read(worker.passphrase.clone().expect("enabled telemetry requires a credential")).await
                    }, if worker.status.enabled => {
                        let retry = worker.record(result).await;
                        publish.send_replace(worker.status.clone());
                        if !retry { delay = POLL_INTERVAL; }
                        next_poll = Instant::now() + delay;
                        if retry { delay = (delay * 2).min(MAX_RETRY); }
                    }
                }
            }
        });
        Self { commands, status }
    }

    pub async fn status(&self) -> TelemetryStatus {
        self.status.borrow().fresh()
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

struct Worker {
    vault: Vault,
    passphrase: Option<Arc<str>>,
    status: TelemetryStatus,
}

impl Worker {
    async fn restore(vault: Vault) -> Self {
        let mut worker = Self {
            vault,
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

    async fn apply(&mut self, change: Change) -> Result<(), String> {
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

    async fn record(&mut self, result: Result<Snapshot, String>) -> bool {
        match result {
            Ok(snapshot) => {
                self.status.snapshot = Some(snapshot);
                self.status.received = Some(Instant::now());
                self.status.updated_at = Some(
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as u64,
                );
                self.status
                    .set_phase("connected", "Live telemetry connected.");
                false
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
                false
            }
            Err(error) => {
                self.status
                    .set_phase("retry", format!("{error} Retrying shortly."));
                true
            }
        }
    }
}

// The OS APIs are blocking and can wait for a keychain unlock. Serialize them
// off the runtime so delayed writes cannot overtake a later pause or forget.
enum Operation {
    Load,
    Save(String),
    Delete,
}
type Stored = Result<Option<String>, ()>;
struct Vault(blocking::SyncSender<(Operation, oneshot::Sender<Stored>)>);

impl Vault {
    fn new(mut operate: impl FnMut(Operation) -> Stored + Send + 'static) -> Self {
        let (tx, rx) = blocking::sync_channel::<(Operation, oneshot::Sender<Stored>)>(8);
        let _ = std::thread::Builder::new()
            .name("telemetry-credentials".into())
            .spawn(move || {
                for (operation, reply) in rx {
                    let writing = matches!(operation, Operation::Save(_));
                    if writing && reply.is_closed() {
                        continue;
                    }
                    // An unlock prompt can outlive our timeout. If a delayed
                    // save succeeded after we reported session-only use, undo
                    // it before processing any subsequent credential changes.
                    if let Err(Ok(_)) = reply.send(operate(operation))
                        && writing
                    {
                        let _ = operate(Operation::Delete);
                    }
                }
            });
        Self(tx)
    }

    async fn run(&self, operation: Operation) -> Stored {
        let (reply, rx) = oneshot::channel();
        self.0.try_send((operation, reply)).map_err(|_| ())?;
        timeout(Duration::from_secs(4), rx)
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?
    }
}

fn keyring_operation(operation: Operation) -> Stored {
    // Other targets would otherwise silently select keyring's mock backend.
    if !cfg!(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    )) {
        return Err(());
    }
    let entry = keyring::Entry::new("Star Map Companion", "game-telemetry").map_err(|_| ())?;
    let result = match operation {
        Operation::Load => entry.get_password().map(Some),
        Operation::Save(value) => return entry.set_password(&value).map(|()| None).map_err(|_| ()),
        Operation::Delete => entry.delete_credential().map(|()| None),
    };
    match result {
        Ok(value) => Ok(value),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(_) => Err(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::time::pause;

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
        timeout(Duration::from_secs(2), view.wait_for(|s| s.phase == phase))
            .await
            .expect("phase did not arrive")
            .unwrap()
            .clone()
    }

    #[tokio::test]
    async fn paused_credentials_restore_without_contacting_the_game() {
        let memory = Memory::default();
        let start = || {
            TelemetryService::start(memory.vault(), |phrase| async move {
                assert_eq!(&*phrase, "example");
                Ok(Snapshot::default())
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
        let (started, mut requests) = mpsc::unbounded_channel();
        let service = TelemetryService::start(Memory::default().vault(), move |phrase| {
            let (answer, result) = oneshot::channel();
            started.send((phrase, answer)).unwrap();
            async move { result.await.unwrap() }
        });
        service
            .configure("first".into(), false, true)
            .await
            .unwrap();
        let (first, old) = requests.recv().await.unwrap();
        assert_eq!(&*first, "first");
        for _ in 0..12 {
            assert!(service.clone().status().await.enabled);
        }
        assert!(requests.try_recv().is_err());
        service
            .configure("second".into(), false, true)
            .await
            .unwrap();
        assert!(old.is_closed());
        let (second, pending) = requests.recv().await.unwrap();
        assert_eq!(&*second, "second");
        service.pause().await;
        assert!(pending.is_closed());
        assert!(service.status().await.snapshot.is_none());
    }

    #[tokio::test]
    async fn locked_store_keeps_session_live_and_rejected_auth_stops_retries() {
        let service = TelemetryService::start(Vault::new(|_| Err(())), |phrase| async move {
            if &*phrase == "wrong" {
                Err("Star Citizen rejected the passphrase.".into())
            } else {
                Ok(Snapshot::default())
            }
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
        let (started, mut requests) = mpsc::unbounded_channel();
        let service = TelemetryService::start(Memory::default().vault(), move |_| {
            let (answer, result) = oneshot::channel();
            started.send(answer).unwrap();
            async move { result.await.unwrap() }
        });
        service
            .configure("session".into(), false, true)
            .await
            .unwrap();
        let first = requests.recv().await.unwrap();
        pause();
        first.send(Ok(Snapshot::default())).unwrap();
        phase(&service, "connected").await;
        for seconds in [3, 3, 6, 12, 24, 30, 30] {
            // Wait for the timer and the poller's next turn. A single yield
            // after advancing the clock need not schedule both of them.
            let start = Instant::now();
            let expected = Duration::from_secs(seconds);
            let answer = timeout(expected + Duration::from_millis(20), requests.recv())
                .await
                .expect("scheduled poll")
                .unwrap();
            assert!(start.elapsed() + Duration::from_millis(20) >= expected);
            answer.send(Err("No game connection.".into())).unwrap();
            tokio::task::yield_now().await;
        }
        let status = service.status().await;
        assert!(status.snapshot.is_none() && status.enabled);
        assert_eq!(status.phase, "retry");
    }
}
