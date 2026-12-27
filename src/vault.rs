//! One secret in the system's own credential store.
use std::{sync::mpsc as blocking, time::Duration};

use tokio::{sync::oneshot, time::timeout};

/// Long enough for a store that is unlocked.
const PATIENCE: Duration = Duration::from_secs(4);

// The OS APIs are blocking and can wait for a keychain unlock. Serialize them
// off the runtime so delayed writes cannot overtake a later pause or forget.
pub enum Operation {
    Load,
    Save(String),
    Delete,
}
pub type Stored = Result<Option<String>, ()>;
pub struct Vault(blocking::SyncSender<(Operation, oneshot::Sender<Stored>)>);

impl Vault {
    pub fn new(mut operate: impl FnMut(Operation) -> Stored + Send + 'static) -> Self {
        let (tx, rx) = blocking::sync_channel::<(Operation, oneshot::Sender<Stored>)>(8);
        let _ = std::thread::Builder::new()
            .name("credentials".into())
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

    pub async fn run(&self, operation: Operation) -> Stored {
        self.run_within(PATIENCE, operation).await
    }

    /// Give the player `patience` to answer an unlock prompt.
    pub async fn run_within(&self, patience: Duration, operation: Operation) -> Stored {
        let (reply, rx) = oneshot::channel();
        self.0.try_send((operation, reply)).map_err(|_| ())?;
        timeout(patience, rx)
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?
    }
}

/// The companion's entry called `name` in the system credential store, which is
/// only touched once an operation runs.
pub fn keyring(name: &'static str) -> impl FnMut(Operation) -> Stored + Send + 'static {
    move |operation| {
        // Other targets would otherwise silently select keyring's mock backend.
        if !cfg!(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux"
        )) {
            return Err(());
        }
        let entry = keyring::Entry::new("Star Map Companion", name).map_err(|_| ())?;
        let result = match operation {
            Operation::Load => entry.get_password().map(Some),
            Operation::Save(value) => {
                return entry.set_password(&value).map(|()| None).map_err(|_| ());
            }
            Operation::Delete => entry.delete_credential().map(|()| None),
        };
        match result {
            Ok(value) => Ok(value),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(()),
        }
    }
}
