//! Signing in to an invite-only community server. That happens in the browser,
//! with Discord or a private account, whichever the server offers. The server
//! then sends it back to `/signed-in` on this computer with a one-time code,
//! which only this process can swap for a key.
//!
//! The key goes to the address that issued it and nowhere else: never to the
//! page, a paired phone, a log or an error. It is kept in the system keyring.
//! Everything else in the companion works without any of this.
mod card;
mod hauls;
mod live;
mod operations;
pub mod reports;
mod share;

pub use self::{
    card::Card,
    live::{BoardParty, Contact},
};

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    extract::{Path, Query, Request},
    http::{HeaderMap, Method, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post, put},
};
use http_body_util::Full;
use hyper::{body::Bytes, header::HeaderValue};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex as AsyncMutex, Notify},
    time::{Instant, sleep, timeout},
};

use crate::{
    ApiError, api_error, https,
    settings::{self, Account},
    vault::{self, Operation, Vault},
    vitals::Vitals,
};

/// The version of the server's API that this companion speaks.
const API: u32 = 1;
const ANSWER_LIMIT: u64 = 1024 * 1024;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a sign-in can take, and then how long the server keeps its code.
const ATTEMPT: Duration = Duration::from_secs(10 * 60);
/// While the server can't be reached: how soon to try again, doubling up to the last.
const FIRST_RETRY: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 5_000 });
const MAX_RETRY: Duration = Duration::from_secs(5 * 60);
/// While all is well: how often to notice that the sign-in was ended elsewhere.
const RECHECK: Duration = Duration::from_secs(15 * 60);
/// How often the page can have the server asked who we are.
const REFRESH_EVERY: Duration = Duration::from_secs(5);
/// What a rank can allow. Anything else a server names means nothing here.
const PERMISSIONS: [&str; 6] = [
    "invite",
    "remove_members",
    "assign_ranks",
    "view_log",
    "manage_hauls",
    "manage_operations",
];
/// Far more than the server accepts, which is what explains its own limits.
const NAME_LIMIT: usize = 200;
const LIST_LIMIT: usize = 32;
/// Beyond this, the page couldn't tell one whole number from the next.
const WHOLE: u64 = 1 << 53;
/// For the player to answer an unlock prompt of the system keyring.
const UNLOCK_AT_START: Duration = Duration::from_secs(120);
const UNLOCK_TO_SAVE: Duration = Duration::from_secs(30);

const STOPPED: &str = "This sign-in was cancelled or replaced by a newer one.";
const TOO_LATE: &str = "The sign-in took too long or was already used. Start again.";
const FAILED: &str = "The sign-in didn't work. Try again.";
const OTHER_SERVER: &str = "The answer came from a different community server than the one you chose, so the sign-in was stopped and nothing was sent. Be careful with that invite and ask the person who gave it to you.";
const UPDATE_REQUIRED: &str =
    "This community needs a newer version of Star Map Companion. Update it and try again.";
const SERVER_OUTDATED: &str =
    "This community's server is older than your companion. Ask its owner to update it.";

/// `https://host[:port]`, or http on this computer for testing. Nothing else
/// is ever connected to.
#[derive(Clone, Debug, PartialEq)]
struct Address(String);

impl Address {
    /// Read a server address or invite link, and return the invite's code with it.
    fn parse(link: &str) -> Result<(Self, Option<String>), String> {
        const NOT_A_LINK: &str = "This isn't an invite link or a server address. Copy the whole link and paste it again.";
        let link = link.trim();
        let link = if link.contains("://") {
            link.to_owned()
        } else {
            format!("https://{link}")
        };
        // User info, a query or a fragment could disguise where a link leads.
        if link.len() > 512 || link.contains(['@', '?', '#', '\\', '%']) {
            return Err(NOT_A_LINK.into());
        }
        let url: Uri = link.parse().map_err(|_| NOT_A_LINK)?;
        let host = url.host().ok_or(NOT_A_LINK)?.to_ascii_lowercase();
        let label = |label: &str| {
            !label.is_empty()
                && !label.starts_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        };
        if !host.split('.').all(label) {
            return Err(NOT_A_LINK.into());
        }
        let (scheme, usual_port) = match url.scheme_str() {
            Some("https") => ("https", "443"),
            Some("http") if matches!(host.as_str(), "127.0.0.1" | "localhost") => ("http", "80"),
            Some("http") => {
                return Err("The server's address must start with https://.".into());
            }
            _ => return Err(NOT_A_LINK.into()),
        };
        // Read here, as `Uri` treats a port it can't use as none at all.
        let authority = url.authority().map_or("", |authority| authority.as_str());
        let port = match authority[host.len()..].strip_prefix(':') {
            None => String::new(),
            Some(port) if port == usual_port => String::new(),
            Some(port) => match port.parse::<u16>() {
                Ok(0) | Err(_) => return Err(NOT_A_LINK.into()),
                Ok(port) => format!(":{port}"),
            },
        };
        let path = url.path();
        let invite = match path.strip_suffix('/').unwrap_or(path) {
            "" => None,
            path => Some(
                path.strip_prefix("/invite/")
                    .filter(|code| is_invite(code))
                    .ok_or(
                        "This isn't a complete invite link. Copy the whole link and paste it again.",
                    )?
                    .to_owned(),
            ),
        };
        Ok((Self(format!("{scheme}://{host}{port}")), invite))
    }

    fn host(&self) -> &str {
        self.0.split_once("://").map_or("", |(_, host)| host)
    }
}

/// The host of what the player gives for a link, with a port that isn't the usual
/// one, also if it can't be used for another reason.
fn host_in(link: &str) -> Option<String> {
    if let Ok((address, _)) = Address::parse(link) {
        return Some(address.host().to_owned());
    }
    let rest = link.split_once("://").map_or(link, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#', '\\']).next()?;
    let host = host.rsplit('@').next()?.trim().to_lowercase();
    let known = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | ':');
    let is_host = host.contains('.') && host.len() <= 260 && host.chars().all(known);
    is_host.then_some(host)
}

fn is_invite(code: &str) -> bool {
    code.len() == 12 && code.bytes().all(|b| b.is_ascii_alphanumeric())
}

#[derive(Clone)]
struct Server {
    address: Address,
    name: String,
    /// From the link the player pasted, until it has been used.
    invite: Option<String>,
}

/// What signs this device in, inseparable from the address that issued it.
#[derive(Clone, PartialEq)]
struct Key {
    address: Address,
    token: Arc<str>,
}

impl Key {
    /// `None` for anything that could not travel in a header.
    fn new(address: Address, token: &str) -> Option<Self> {
        let usable =
            (16..=512).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_graphic());
        usable.then(|| Self {
            address,
            token: token.into(),
        })
    }

    /// One keyring entry holds both, so they can't get mixed up.
    fn to_entry(&self) -> String {
        format!("{}\n{}", self.address.0, self.token)
    }

    fn from_entry(entry: &str, expected: &Address) -> Option<Self> {
        let (address, token) = entry.split_once('\n')?;
        if address != expected.0 {
            return None;
        }
        Self::new(expected.clone(), token)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Standing {
    Good,
    Unreachable,
    UpdateRequired,
    ServerOutdated,
}

struct Session {
    /// `None` until the keyring has handed over the key of an earlier sign-in.
    key: Option<Key>,
    account: Account,
    standing: Standing,
    /// The server asked to be left alone until then.
    quiet_until: Option<Instant>,
}

enum Stage {
    /// The player is signing in in the browser.
    Browser,
    /// The server is asked for a key, or that key is being stored.
    Exchanging,
    /// The server wants an invite and keeps this code for another try.
    Invite(String),
}

struct Attempt {
    server: Server,
    state: String,
    verifier: String,
    stage: Stage,
    expires: Instant,
}

#[derive(Default)]
struct State {
    server: Option<Server>,
    session: Option<Session>,
    /// There is only ever one. While its key is being stored, `session` is set too.
    attempt: Option<Attempt>,
    /// The last failure, in plain words.
    message: Option<String>,
    /// The keyring didn't take the key, so it is gone when the companion closes.
    session_only: bool,
    /// Counts the player's decisions, so work begun before one can't undo it.
    turn: u64,
    /// When a browser last came back from this sign-in.
    returned: Option<Instant>,
}

/// What the keyring holds, as far as this process knows.
#[derive(PartialEq)]
enum Kept {
    Nothing,
    /// Possibly an entry from an earlier run.
    Unknown,
    Key(Key),
}

#[derive(Clone)]
pub struct Community(Arc<Inner>);

struct Inner {
    port: u16,
    settings: Option<PathBuf>,
    vault: Vault,
    patience: Duration,
    state: Mutex<State>,
    /// Held while the settings and keyring are brought in line with `state`.
    kept: AsyncMutex<Kept>,
    /// Held while the server is asked who we are, so that answers arrive in
    /// order. Holds when that was last done.
    asked: AsyncMutex<Option<Instant>>,
    /// Told when the background check has something new to wait for.
    wake: Notify,
    live: live::Live,
    /// For what the server is told every few seconds.
    line: https::Line,
    share: share::Share<share::Whereabouts>,
    vitals: share::Share<Vitals>,
    hauls: hauls::Hauls,
    operations: operations::Operations,
    reports: reports::Reports,
    tried: Mutex<Tried>,
}

/// Every server that the player has tried since the start, as an error can still
/// say something about one when that is long over.
#[derive(Default)]
struct Tried {
    hosts: VecDeque<String>,
    names: VecDeque<String>,
}

impl Tried {
    /// More than anybody tries. Only the latest are remembered.
    const MOST: usize = 100;

    fn add(list: &mut VecDeque<String>, text: String) {
        list.retain(|it| *it != text);
        if list.len() >= Self::MOST {
            list.pop_front();
        }
        list.push_back(text);
    }

    fn add_link(&mut self, link: &str) {
        if let Some(host) = host_in(link) {
            Self::add(&mut self.hosts, host);
        }
    }

    fn add_server(&mut self, server: &Server) {
        Self::add(&mut self.hosts, server.address.host().to_owned());
        Self::add(&mut self.names, server.name.clone());
    }
}

#[derive(Serialize)]
struct ServerStatus {
    name: String,
    host: String,
}

#[derive(Serialize)]
struct Status {
    state: &'static str,
    server: Option<ServerStatus>,
    account: Option<Account>,
    message: Option<String>,
    needs_invite: bool,
    session_only: bool,
}

/// Why a request to the server got no result.
enum Trouble {
    /// There was no answer to rely on, so nothing is known about the sign-in.
    Unreachable(String),
    Refused {
        code: String,
        message: String,
        wait: Option<Duration>,
    },
}

impl Trouble {
    /// Refused without asking the server.
    fn refused(code: &str, message: impl Into<String>) -> Self {
        Self::Refused {
            code: code.into(),
            message: message.into(),
            wait: None,
        }
    }

    fn into_message(self) -> String {
        match self {
            Self::Unreachable(message) | Self::Refused { message, .. } => message,
        }
    }

    /// For how long the server asked to be left alone.
    fn wait(&self) -> Option<Duration> {
        match self {
            Self::Unreachable(_) => None,
            Self::Refused { wait, .. } => *wait,
        }
    }

    fn code(&self) -> &str {
        match self {
            Self::Unreachable(_) => "",
            Self::Refused { code, .. } => code,
        }
    }
}

/// A request to the server at `address`. The key must be one for this address.
fn request(
    address: &Address,
    method: Method,
    path: &str,
    key: Option<&Key>,
    body: Option<&Value>,
) -> Option<(Uri, Request<Full<Bytes>>)> {
    if key.is_some_and(|key| key.address != *address) {
        return None;
    }
    let url: Uri = format!("{}{path}", address.0).parse().ok()?;
    let mut request = Request::builder()
        .method(method)
        .header(header::ACCEPT, "application/json")
        .header("x-star-map-api", API)
        .header("x-star-map-app", env!("CARGO_PKG_VERSION"));
    if let Some(key) = key {
        let mut value = HeaderValue::from_str(&format!("Bearer {}", key.token)).ok()?;
        value.set_sensitive(true);
        request = request.header(header::AUTHORIZATION, value);
    }
    if body.is_some() {
        request = request.header(header::CONTENT_TYPE, "application/json");
    }
    let body = body.map(Value::to_string).unwrap_or_default();
    Some((url, request.body(Full::new(Bytes::from(body))).ok()?))
}

/// How to send a request, and how long to wait for the answer.
#[derive(Clone, Copy)]
enum How {
    /// Over a connection of its own.
    Once(Duration),
    /// Over one that is kept for the next one like this. It may be sent twice.
    Again(Duration),
}

/// For how long the server asked to be left alone.
fn asked_to_wait(headers: &HeaderMap) -> Option<Duration> {
    let seconds = headers
        .get(header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .parse()
        .ok();
    seconds.map(|seconds| Duration::from_secs(seconds).min(RECHECK))
}

fn unexpected(address: &Address) -> Trouble {
    Trouble::Unreachable(format!(
        "{} doesn't answer like a community server. Check the address.",
        address.host()
    ))
}

/// Said by a proxy in front of the server, in its own way.
fn too_large() -> Trouble {
    Trouble::Refused {
        code: "too_large".into(),
        message: "This is too big for the way to the community's server.".into(),
        wait: None,
    }
}

/// Text from the server, without anything that could garble the page.
pub fn plain(text: &str, limit: usize) -> String {
    cleaned(text, limit, false)
}

/// The same for text that may have line breaks, which are all it keeps.
fn plain_lines(text: &str, limit: usize) -> String {
    cleaned(text, limit, true)
}

fn cleaned(text: &str, limit: usize, lines: bool) -> String {
    let garbles = |c: &char| {
        (c.is_control() && !(lines && *c == '\n'))
            || matches!(c, '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    let text: String = text.chars().filter(|c| !garbles(c)).take(limit).collect();
    text.trim().to_owned()
}

fn is_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn checked(account: Account) -> Option<Account> {
    let name = plain(&account.name, 64);
    let rank = account.rank.map(|rank| plain(&rank, 64));
    let permissions = account.permissions.map(|given| {
        PERMISSIONS
            .iter()
            .filter(|&&known| given.iter().any(|it| it == known))
            .map(|&known| known.to_owned())
            .collect()
    });
    (is_id(&account.id) && is_id(&account.role)).then(|| Account {
        name: if name.is_empty() {
            "Unnamed player".into()
        } else {
            name
        },
        rank: rank.filter(|rank| !rank.is_empty()),
        permissions,
        ..account
    })
}

fn server_name(name: &str, address: &Address) -> String {
    let name = plain(name, 60);
    if name.is_empty() {
        address.host().into()
    } else {
        name
    }
}

fn base64url(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut text = String::new();
    for group in bytes.chunks(3) {
        let value = (0..3).fold(0, |value, at| {
            value << 8 | usize::from(group.get(at).copied().unwrap_or(0))
        });
        for digit in 0..=group.len() {
            text.push(char::from(DIGITS[value >> (18 - 6 * digit) & 63]));
        }
    }
    text
}

pub fn secret() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| "Could not start a secure sign-in.")?;
    Ok(base64url(&bytes))
}

/// Takes equally long wherever the difference is.
fn same(a: &str, b: &str) -> bool {
    let difference = a.bytes().zip(b.bytes()).fold(0, |all, (a, b)| all | a ^ b);
    a.len() == b.len() && std::hint::black_box(difference) == 0
}

const DEVICE: &str = if cfg!(windows) {
    "Windows PC"
} else if cfg!(target_os = "macos") {
    "Mac"
} else {
    "Linux PC"
};

#[derive(Deserialize)]
struct About {
    name: String,
    api: Supported,
}

#[derive(Deserialize)]
struct Supported {
    min: u32,
    max: u32,
}

/// An account as the server sends it. Server 0.1.0 has no ranks and leaves
/// out both of the last two.
#[derive(Deserialize)]
struct Reported {
    id: String,
    name: String,
    role: String,
    rank: Option<Rank>,
    permissions: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Rank {
    name: String,
}

impl Reported {
    fn checked(self) -> Option<Account> {
        checked(Account {
            id: self.id,
            name: self.name,
            role: self.role,
            rank: self.rank.map(|rank| rank.name),
            permissions: self.permissions,
        })
    }
}

#[derive(Deserialize)]
struct NewSession {
    token: String,
    account: Reported,
}

impl Community {
    /// `port` is the one the companion listens on.
    pub fn new(port: u16) -> Self {
        Self::with(
            port,
            settings::settings_path(),
            Vault::new(vault::keyring("community")),
            ANSWER_TIMEOUT,
        )
    }

    fn with(port: u16, settings: Option<PathBuf>, vault: Vault, patience: Duration) -> Self {
        let mut state = State::default();
        let mut kept = Kept::Nothing;
        let remembered = settings.as_deref().and_then(settings::community);
        if let Some(remembered) = remembered
            && let Ok((address, None)) = Address::parse(&remembered.address)
        {
            state.server = Some(Server {
                name: server_name(&remembered.name, &address),
                address,
                invite: None,
            });
            state.session = remembered.account.and_then(checked).map(|account| {
                kept = Kept::Unknown;
                Session {
                    key: None,
                    account,
                    standing: Standing::Good,
                    quiet_until: None,
                }
            });
        }
        let share = share::Share::new(settings.as_deref());
        let vitals = share::Share::new(settings.as_deref());
        let mut tried = Tried::default();
        if let Some(server) = &state.server {
            tried.add_server(server);
        }
        Self(Arc::new(Inner {
            port,
            settings,
            vault,
            patience,
            state: Mutex::new(state),
            kept: AsyncMutex::new(kept),
            asked: AsyncMutex::new(None),
            wake: Notify::new(),
            live: live::Live::default(),
            line: https::Line::default(),
            share,
            vitals,
            hauls: hauls::Hauls::default(),
            operations: operations::Operations::default(),
            reports: reports::Reports::default(),
            tried: Mutex::new(tried),
        }))
    }

    /// Pick up an earlier sign-in, and keep an eye on it for as long as the
    /// companion runs. Without one this only waits.
    pub fn start(&self) {
        tokio::spawn(live::follow(self.clone()));
        tokio::spawn(operations::follow(self.clone()));
        let community = self.clone();
        tokio::spawn(async move {
            community.restore().await;
            let mut busy = community.refresh().await;
            let mut retry = FIRST_RETRY;
            loop {
                let standing = community.state().session.as_ref().map(|it| it.standing);
                let wait = match standing {
                    None => Duration::MAX,
                    Some(Standing::Good) => {
                        retry = FIRST_RETRY;
                        RECHECK
                    }
                    Some(_) => retry,
                };
                tokio::select! {
                    () = sleep(wait.max(busy.unwrap_or_default())) => {
                        busy = community.refresh().await;
                        retry = (retry * 2).min(MAX_RETRY);
                    }
                    () = community.0.wake.notified() => {}
                }
            }
        });
    }

    /// Only for the desktop: a paired phone must not act as the player.
    pub fn routes<S: Clone + Send + Sync + 'static>(&self) -> Router<S> {
        Router::new()
            .route("/api/community", get(status).delete(forget))
            .route("/api/community/sign-in", post(sign_in))
            .route("/api/community/invite", post(use_invite))
            .route("/api/community/cancel", post(cancel))
            .route("/api/community/sign-out", post(sign_out))
            .route("/api/community/account", delete(delete_account))
            .route("/api/community/refresh", post(check_now))
            .route(
                "/api/community/invites",
                get(list_invites).post(create_invite),
            )
            .route("/api/community/invites/{id}", delete(delete_invite))
            .route("/api/community/accounts", get(list_accounts))
            .route("/api/community/accounts/{id}", delete(remove_account))
            .route("/api/community/accounts/{id}/rank", put(give_rank))
            .route("/api/community/accounts/{id}/role", put(change_role))
            .route(
                "/api/community/ranks",
                get(list_ranks).post(make_rank).put(order_ranks),
            )
            .route(
                "/api/community/ranks/{id}",
                put(change_rank).delete(delete_rank),
            )
            .route("/api/community/log", get(read_log))
            .route("/api/community/blocked", get(list_blocked))
            .route("/api/community/blocked/{id}", delete(unblock))
            .merge(live::routes())
            .merge(hauls::routes())
            .merge(operations::routes())
            .layer(middleware::from_fn(refuse_other_sites))
            // Another site sends the browser here, so this one checks for itself.
            .route("/signed-in", get(signed_in))
            .layer(Extension(self.clone()))
    }

    /// Nobody is signed in and nothing is kept, for tests.
    #[cfg(test)]
    pub fn none() -> Self {
        Self::with(4173, None, Vault::new(|_| Err(())), Duration::from_secs(1))
    }

    /// Tell the tasks in the background that the sign-in is another one now.
    fn wake(&self) {
        self.0.wake.notify_one();
        self.0.live.wake();
        self.0.hauls.wake();
        self.0.operations.wake();
    }

    fn tried(&self) -> MutexGuard<'_, Tried> {
        self.0.tried.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        let mut state = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.attempt.as_ref().is_some_and(|attempt| {
            !matches!(attempt.stage, Stage::Exchanging) && attempt.expires <= Instant::now()
        }) {
            state.attempt = None;
            state.message = Some(TOO_LATE.into());
        }
        state
    }

    fn status(&self) -> Status {
        let state = self.state();
        let server = match &state.attempt {
            Some(attempt) => Some(&attempt.server),
            None => state.server.as_ref(),
        };
        let session = state.session.as_ref().filter(|_| state.attempt.is_none());
        let stage = state.attempt.as_ref().map(|attempt| &attempt.stage);
        Status {
            state: match (stage, session.map(|session| session.standing)) {
                (Some(Stage::Browser | Stage::Exchanging), _) => "signing_in",
                (_, Some(Standing::Good)) => "signed_in",
                (_, Some(Standing::Unreachable)) => "unreachable",
                (_, Some(Standing::UpdateRequired)) => "update_required",
                (_, Some(Standing::ServerOutdated)) => "server_outdated",
                (_, None) if server.is_some() => "signed_out",
                (_, None) => "off",
            },
            server: server.map(|server| ServerStatus {
                name: server.name.clone(),
                host: server.address.host().into(),
            }),
            account: session.map(|session| session.account.clone()),
            message: state.message.clone(),
            needs_invite: matches!(stage, Some(Stage::Invite(_))),
            session_only: session.is_some() && state.session_only,
        }
    }

    /// Ask the server at `address`. A redirect counts as a wrong answer, so
    /// neither a key nor a code can be sent on to somewhere else.
    async fn ask(
        &self,
        address: &Address,
        method: Method,
        path: &str,
        key: Option<&Key>,
        body: Option<&Value>,
    ) -> Result<Value, Trouble> {
        let request = request(address, method, path, key, body);
        self.send(address, key, request, ANSWER_LIMIT).await
    }

    /// The same for a request that is ready, with another limit for the answer.
    async fn send(
        &self,
        address: &Address,
        key: Option<&Key>,
        request: Option<(Uri, Request<Full<Bytes>>)>,
        limit: u64,
    ) -> Result<Value, Trouble> {
        let how = How::Once(self.0.patience);
        self.send_within(address, key, request, limit, how).await
    }

    /// The same for a request that takes longer than others.
    async fn send_within(
        &self,
        address: &Address,
        key: Option<&Key>,
        request: Option<(Uri, Request<Full<Bytes>>)>,
        limit: u64,
        how: How,
    ) -> Result<Value, Trouble> {
        let (How::Once(patience) | How::Again(patience)) = how;
        let unreachable = || {
            Trouble::Unreachable(format!(
                "Could not reach the community server at {}. Check the internet connection or try again later.",
                address.host()
            ))
        };
        let asking = async {
            let (url, request) = request.ok_or_else(|| unexpected(address))?;
            let response = match how {
                How::Once(patience) => https::send_within(&url, request, patience).await,
                How::Again(patience) => self.0.line.send_within(&url, request, patience).await,
            };
            let response = response.map_err(|_| unreachable())?;
            let status = response.status();
            if status.is_redirection() {
                return Err(Trouble::Unreachable(format!(
                    "{} tried to send the companion to another address, so it was stopped. Ask the community's owner for the right address.",
                    address.host()
                )));
            }
            let broken = || {
                Trouble::Unreachable(format!(
                    "The community server at {} has a problem right now. Try again later.",
                    address.host()
                ))
            };
            if status.is_server_error() && status != StatusCode::SERVICE_UNAVAILABLE {
                return Err(broken());
            }
            let wait = asked_to_wait(response.headers());
            let mut answer = Vec::new();
            https::read_body(response, limit, |piece| {
                answer.extend_from_slice(piece);
                Ok::<_, ()>(())
            })
            .await
            .map_err(|error| match error {
                _ if status.is_server_error() => broken(),
                https::BodyError::TooLarge => unexpected(address),
                _ => unreachable(),
            })?;
            if status.is_server_error() {
                // The server itself is fine if it says that something else isn't.
                let answer: Value = serde_json::from_slice(&answer).unwrap_or_default();
                let is_known = answer["error"] == "feedback_unavailable"
                    && !key.is_some_and(|key| answer.to_string().contains(&*key.token));
                let refusal = is_known.then(|| refusal(status, &answer, wait)).flatten();
                return Err(refusal.unwrap_or_else(broken));
            }
            let answer = if answer.is_empty() && status.is_success() {
                Value::Null
            } else {
                let answer = serde_json::from_slice(&answer);
                if answer.is_err() && status != StatusCode::PAYLOAD_TOO_LARGE {
                    return Err(unexpected(address));
                }
                answer.unwrap_or_default()
            };
            // Whatever it says, the key must not reach the page.
            if key.is_some_and(|key| answer.to_string().contains(&*key.token)) {
                return Err(unexpected(address));
            }
            if status.is_success() {
                Ok(answer)
            } else {
                Err(refusal(status, &answer, wait).unwrap_or_else(|| {
                    if status == StatusCode::PAYLOAD_TOO_LARGE {
                        too_large()
                    } else {
                        unexpected(address)
                    }
                }))
            }
        };
        timeout(patience, asking)
            .await
            .unwrap_or_else(|_| Err(unreachable()))
    }

    async fn read<T: DeserializeOwned>(
        &self,
        address: &Address,
        method: Method,
        path: &str,
        key: Option<&Key>,
        body: Option<&Value>,
    ) -> Result<T, Trouble> {
        let answer = self.ask(address, method, path, key, body).await?;
        serde_json::from_value(answer).map_err(|_| unexpected(address))
    }

    /// Get the key of an earlier sign-in from the keyring. Only asked of a
    /// player who has signed in, as it can bring up an unlock prompt.
    async fn restore(&self) {
        let expected = {
            let state = self.state();
            match (&state.session, &state.server) {
                (Some(Session { key: None, .. }), Some(server)) => server.address.clone(),
                _ => return,
            }
        };
        let loading = self.0.vault.run_within(UNLOCK_AT_START, Operation::Load);
        let loaded = loading.await;
        let found = {
            let mut state = self.state();
            let Some(session) = state.session.as_mut().filter(|it| it.key.is_none()) else {
                return; // The player signed out meanwhile.
            };
            let Ok(entry) = loaded else {
                // Leave the entry and settings: it may well work at the next start.
                state.session = None;
                state.message = Some(
                    "Could not read your sign-in from the system keyring. Unlock it and restart the companion, or sign in again."
                        .into(),
                );
                return;
            };
            session.key = entry.and_then(|entry| Key::from_entry(&entry, &expected));
            let found = session.key.clone();
            if found.is_none() {
                state.session = None;
                state.message = Some("Your saved sign-in is missing. Sign in again.".into());
            }
            found
        };
        match found {
            Some(key) => {
                self.0.live.wake();
                self.0.hauls.wake();
                self.0.operations.wake();
                let mut kept = self.0.kept.lock().await;
                if *kept == Kept::Unknown {
                    *kept = Kept::Key(key);
                }
            }
            None => _ = self.keep().await,
        }
    }

    /// The page asks, so that a new rank shows at once.
    async fn check_now(&self) {
        // A sign-in on its way is left to finish, and brings the account.
        if self.state().attempt.is_none() {
            self.refresh_unless_asked_within(REFRESH_EVERY).await;
            self.0.live.hurry();
        }
    }

    /// Ask the server whether the sign-in still stands, and who we are now.
    /// Returns how long it wants to be left alone, if it said so.
    async fn refresh(&self) -> Option<Duration> {
        self.refresh_unless_asked_within(Duration::ZERO).await
    }

    async fn refresh_unless_asked_within(&self, recent: Duration) -> Option<Duration> {
        let mut asked = self.0.asked.lock().await;
        let key = {
            let state = self.state();
            let session = state.session.as_ref()?;
            let quiet = session
                .quiet_until
                .and_then(|until| until.checked_duration_since(Instant::now()));
            if quiet.is_some() {
                return quiet;
            }
            session.key.clone()?
        };
        if asked.is_some_and(|at| at.elapsed() < recent) {
            return None;
        }
        *asked = Some(Instant::now());
        let answer = self
            .read::<Reported>(&key.address, Method::GET, "/v1/me", Some(&key), None)
            .await
            .and_then(|account| account.checked().ok_or_else(|| unexpected(&key.address)));
        let answer = answer.map_err(|trouble| match trouble.code() {
            "signed_out" | "update_required" | "server_outdated" | "rate_limited" => trouble,
            // The server is there, but there is nothing to do with it like this.
            _ => Trouble::Unreachable(trouble.into_message()),
        });
        if let Err(Trouble::Refused {
            wait: Some(wait), ..
        }) = &answer
            && let Some(session) = self.state().session.as_mut()
            && session.key.as_ref() == Some(&key)
        {
            session.quiet_until = Some(Instant::now() + *wait);
        }
        self.note(&key, answer.as_ref().err()).await;
        match answer {
            Ok(account) => {
                let changed = {
                    let mut state = self.state();
                    let session = state.session.as_mut();
                    session
                        .filter(|it| it.key.as_ref() == Some(&key) && it.account != account)
                        .map(|session| session.account = account)
                };
                if changed.is_some() {
                    let _ = self.keep().await;
                }
                None
            }
            Err(Trouble::Refused { wait, .. }) => wait,
            Err(Trouble::Unreachable(_)) => None,
        }
    }

    /// Record what an answer to `key` says about the sign-in. Only the server
    /// itself can end one; being unreachable or broken never does.
    async fn note(&self, key: &Key, trouble: Option<&Trouble>) {
        let (standing, message) = match trouble {
            None => (Some(Standing::Good), None),
            Some(Trouble::Unreachable(message)) => (Some(Standing::Unreachable), Some(message)),
            Some(Trouble::Refused { code, message, .. }) => match code.as_str() {
                "update_required" => (Some(Standing::UpdateRequired), Some(message)),
                "server_outdated" => (Some(Standing::ServerOutdated), Some(message)),
                "signed_out" => (None, Some(message)),
                // Anything else is about the request, not the sign-in.
                _ => return,
            },
        };
        {
            let mut state = self.state();
            let Some(session) = state
                .session
                .as_mut()
                .filter(|session| session.key.as_ref() == Some(key))
            else {
                return;
            };
            let was_good = session.standing == Standing::Good;
            if let Some(standing) = standing {
                session.standing = standing;
            } else {
                state.session = None;
            }
            state.message = message.cloned();
            if was_good && standing != Some(Standing::Good) {
                self.wake();
            }
        }
        if standing.is_none() {
            let _ = self.keep().await;
        }
    }

    /// Bring the keyring and the settings in line with the current state, and
    /// return what the player should know if that failed.
    async fn keep(&self) -> Result<(), &'static str> {
        let mut kept = self.0.kept.lock().await;
        let (server, session) = {
            let state = self.state();
            let session = match &state.session {
                Some(Session { key: None, .. }) => return Ok(()), // Still being read.
                Some(Session {
                    key: Some(key),
                    account,
                    ..
                }) => Some((key.clone(), account.clone())),
                None => None,
            };
            (state.server.clone(), session)
        };
        let vault = &self.0.vault;
        let mut problem = Ok(());
        let mut stored = match &session {
            Some((key, _)) if *kept == Kept::Key(key.clone()) => true,
            Some((key, _)) => {
                let save = Operation::Save(key.to_entry());
                let saved = vault.run_within(UNLOCK_TO_SAVE, save).await.is_ok();
                if saved {
                    *kept = Kept::Key(key.clone());
                }
                saved
            }
            None => false,
        };
        let remembered = server.map(|server| settings::Community {
            address: server.address.0,
            name: server.name,
            account: session
                .as_ref()
                .filter(|_| stored)
                .map(|(_, account)| account.clone()),
        });
        if !self.save(remembered).await {
            problem = Err("Could not save the community setting on this computer.");
            // Without the setting, nothing would ever look for the key again.
            stored = false;
        }
        if !stored && *kept != Kept::Nothing {
            if vault.run(Operation::Delete).await.is_ok() {
                *kept = Kept::Nothing;
            } else {
                *kept = Kept::Unknown;
                problem = Err("The sign-in could not be removed from the system keyring.");
            }
        }
        self.state().session_only = session.is_some() && !stored;
        problem
    }

    async fn save(&self, remembered: Option<settings::Community>) -> bool {
        let Some(file) = self.0.settings.clone() else {
            return false;
        };
        tokio::task::spawn_blocking(move || settings::set_community(&file, remembered).is_ok())
            .await
            .unwrap_or(false)
    }

    /// Begin a sign-in at the server `link` leads to, or at the last one, and
    /// return the page to open in the browser.
    async fn sign_in(&self, link: Option<&str>) -> Result<String, String> {
        let link = link.map(str::trim).filter(|link| !link.is_empty());
        if let Some(link) = link {
            self.tried().add_link(link);
        }
        let given = link.map(Address::parse).transpose()?;
        let (address, invite, turn) = {
            let mut state = self.state();
            if state.session.is_some() {
                return Err(
                    "You're already signed in. Sign out first to use another account or server."
                        .into(),
                );
            }
            let (address, invite) = match (given, &state.server) {
                (Some(given), _) => given,
                (None, Some(last)) => (last.address.clone(), last.invite.clone()),
                (None, None) => {
                    return Err("Paste an invite link or a server address first.".into());
                }
            };
            state.attempt = None;
            state.message = None;
            state.turn += 1;
            (address, invite, state.turn)
        };
        // Ask first, so that a wrong address is explained here and not in the browser.
        let about: About = self
            .read(&address, Method::GET, "/v1/status", None, None)
            .await
            .map_err(Trouble::into_message)?;
        if API < about.api.min {
            return Err(UPDATE_REQUIRED.into());
        }
        if API > about.api.max {
            return Err(SERVER_OUTDATED.into());
        }
        let server = Server {
            name: server_name(&about.name, &address),
            address,
            invite,
        };
        let (returning, verifier) = (secret()?, secret()?);
        let url = format!(
            "{}/v1/sign-in?port={}&state={returning}&challenge={}",
            server.address.0,
            self.0.port,
            base64url(digest(&SHA256, verifier.as_bytes()).as_ref())
        );
        let mut state = self.state();
        if state.turn != turn {
            return Err(STOPPED.into());
        }
        self.tried().add_server(&server);
        state.server = Some(server.clone());
        state.returned = None;
        state.attempt = Some(Attempt {
            server,
            state: returning,
            verifier,
            stage: Stage::Browser,
            expires: Instant::now() + ATTEMPT,
        });
        Ok(url)
    }

    /// The browser is back. Nothing happens unless it brings the state of the
    /// sign-in that waits for it, and that works only once.
    ///
    /// The answer must also name the server it comes from. A hostile server
    /// could otherwise send the browser on to an honest one, and would then be
    /// handed the honest server's code and the verifier that makes it usable.
    async fn returned(&self, back: Returned) {
        let (code, turn) = {
            let mut state = self.state();
            let Some(attempt) = state.attempt.as_mut().filter(|attempt| {
                matches!(attempt.stage, Stage::Browser) && same(&attempt.state, &back.state)
            }) else {
                return;
            };
            let from = back.iss.as_deref().map(Address::parse);
            let expected = matches!(from, Some(Ok((from, None))) if from == attempt.server.address);
            attempt.stage = Stage::Exchanging;
            attempt.expires = Instant::now() + ATTEMPT;
            state.returned = Some(Instant::now());
            if !expected {
                state.attempt = None;
                state.message = Some(OTHER_SERVER.into());
                return;
            }
            match (back.code, back.error) {
                (Some(code), None) if code.len() == 43 && is_id(&code) => (code, state.turn),
                (_, error) => {
                    state.attempt = None;
                    state.message = Some(match error.as_deref() {
                        Some("cancelled") => "The sign-in was cancelled in the browser.".into(),
                        _ => FAILED.into(),
                    });
                    return;
                }
            }
        };
        self.exchange(turn, code, None).await;
    }

    /// Finish a sign-in that waits for an invite.
    async fn use_invite(&self, link: &str) -> Result<(), String> {
        const NOTHING_WAITS: &str = "No sign-in is waiting for an invite. Start again.";
        let link = link.trim();
        let (address, invite) = if is_invite(link) {
            (None, Some(link.to_owned()))
        } else {
            self.tried().add_link(link);
            let (address, invite) = Address::parse(link)?;
            (Some(address), invite)
        };
        let invite = invite
            .ok_or("This is a server address without an invite. Paste a whole invite link.")?;
        let (code, turn) = {
            let mut state = self.state();
            let turn = state.turn;
            let attempt = state.attempt.as_mut().ok_or(NOTHING_WAITS)?;
            let Stage::Invite(code) = &attempt.stage else {
                return Err(NOTHING_WAITS.into());
            };
            if address.is_some_and(|address| address != attempt.server.address) {
                return Err(format!(
                    "This invite is for another server. Paste one for {}, or cancel and start again.",
                    attempt.server.address.host()
                ));
            }
            let code = code.clone();
            attempt.stage = Stage::Exchanging;
            (code, turn)
        };
        self.exchange(turn, code, Some(invite)).await;
        Ok(())
    }

    /// Swap the one-time code for a key. This finishes even if the browser tab
    /// or the page that caused it is closed meanwhile.
    async fn exchange(&self, turn: u64, code: String, new_invite: Option<String>) {
        let work = self.clone().exchange_now(turn, code, new_invite);
        let _ = tokio::spawn(work).await;
    }

    async fn exchange_now(self, turn: u64, code: String, new_invite: Option<String>) {
        // The server has seen this code before, and keeps it.
        let again = new_invite.is_some();
        let (address, body) = {
            let mut state = self.state();
            if state.turn != turn {
                return;
            }
            state.message = None;
            let Some(attempt) = state.attempt.as_mut() else {
                return;
            };
            if again {
                attempt.server.invite = new_invite;
            }
            let body = json!({
                "code": code,
                "verifier": attempt.verifier,
                "invite": attempt.server.invite,
                "device": DEVICE,
            });
            (attempt.server.address.clone(), body)
        };
        let answer = self
            .read::<NewSession>(&address, Method::POST, "/v1/session", None, Some(&body))
            .await
            .and_then(|new| {
                let key = Key::new(address.clone(), &new.token);
                // As in every other answer, the key may not hide in the rest.
                let account = new
                    .account
                    .checked()
                    .filter(|account| !json!(account).to_string().contains(&new.token));
                key.zip(account).ok_or_else(|| unexpected(&address))
            });
        if self.settle(turn, code, again, answer) {
            let _ = self.keep().await;
            let mut state = self.state();
            if state.turn == turn {
                state.attempt = None;
            }
            self.wake();
        }
    }

    /// Record how the exchange went. Returns whether there is a new session.
    fn settle(
        &self,
        turn: u64,
        code: String,
        again: bool,
        answer: Result<(Key, Account), Trouble>,
    ) -> bool {
        let mut guard = self.state();
        let state = &mut *guard;
        let attempt = state.attempt.as_mut().filter(|_| state.turn == turn);
        match (attempt, answer) {
            (Some(attempt), Ok((key, account))) => {
                attempt.server.invite = None;
                state.server = Some(attempt.server.clone());
                state.session = Some(Session {
                    key: Some(key),
                    account,
                    standing: Standing::Good,
                    quiet_until: None,
                });
                true
            }
            (Some(attempt), Err(trouble)) => {
                let wants_invite = trouble.code().starts_with("invite_");
                let try_again = again
                    && (matches!(trouble, Trouble::Unreachable(_))
                        || trouble.code() == "rate_limited");
                if wants_invite {
                    attempt.server.invite = None;
                }
                state.server = Some(attempt.server.clone());
                if wants_invite || try_again {
                    attempt.stage = Stage::Invite(code);
                } else {
                    state.attempt = None;
                }
                state.message = Some(trouble.into_message());
                false
            }
            (None, Ok((key, _))) => {
                // The player changed their mind while the server was answering.
                let community = self.clone();
                tokio::spawn(async move {
                    let path = "/v1/session";
                    let _ = community
                        .ask(&key.address, Method::DELETE, path, Some(&key), None)
                        .await;
                });
                false
            }
            (None, Err(_)) => false,
        }
    }

    /// Stop a sign-in. One that got as far as a key is signed out again.
    async fn cancel(&self) {
        {
            let mut state = self.state();
            if state.attempt.is_none() {
                return;
            }
            if state.session.is_none() {
                state.turn += 1;
                state.attempt = None;
                state.message = None;
                return;
            }
        }
        self.sign_out(false).await;
    }

    /// Forget the sign-in here first, so that it works without a connection,
    /// then tell the server.
    async fn sign_out(&self, everywhere: bool) {
        // Just after the start, the key to tell it with may be moments away.
        let _ = self.key().await;
        let seen = [
            (self.0.share.may_be_seen(), share::STILL_SEEN),
            (self.0.vitals.may_be_seen(), share::VITALS_STILL_SEEN),
        ];
        let (session, turn) = {
            let mut state = self.state();
            let Some(session) = state.session.take() else {
                return;
            };
            state.turn += 1;
            state.attempt = None;
            state.message = None;
            (session, state.turn)
        };
        self.wake();
        let kept = self.keep().await;
        let told = match &session.key {
            Some(key) => {
                let path = if everywhere {
                    "/v1/sessions"
                } else {
                    "/v1/session"
                };
                self.ask(&key.address, Method::DELETE, path, Some(key), None)
                    .await
                    .map(drop)
            }
            None => Err(Trouble::Unreachable(String::new())),
        };
        let unheard = (told.as_ref()).is_err_and(|trouble| trouble.code() != "signed_out");
        let message = match told {
            Ok(()) => kept.err(),
            Err(trouble) if trouble.code() == "signed_out" => kept.err().or(everywhere.then_some(
                "This sign-in had already ended, so your other devices may still be signed in. Sign in again to sign them out.",
            )),
            Err(_) if everywhere => Some(
                "You're signed out on this computer, but the server couldn't be told, so your other devices are still signed in. Sign in again later to sign them out.",
            ),
            Err(_) => Some(
                "You're signed out on this computer, but the server couldn't be told. To end this sign-in there too, sign in again later and sign out everywhere.",
            ),
        };
        let mut message = message.map(str::to_owned);
        if unheard && let Some(message) = &mut message {
            for (_, still_seen) in seen.iter().filter(|(may_be, _)| *may_be) {
                *message = format!("{message} {still_seen}");
            }
        }
        let mut state = self.state();
        if state.turn == turn {
            state.message = message;
        }
    }

    /// The key to act with. Just after the start it may still be on its way.
    async fn key(&self) -> Result<Key, String> {
        for _ in 0..100 {
            match &self.state().session {
                None => return Err("Sign in to the community first.".into()),
                Some(Session { key: Some(key), .. }) => return Ok(key.clone()),
                Some(_) => {}
            }
            sleep(Duration::from_millis(50)).await;
        }
        Err(
            "The system keyring hasn't handed over your sign-in yet. Unlock it and try again."
                .into(),
        )
    }

    /// The same for a page that has to tell the reasons from each other.
    async fn key_or_trouble(&self) -> Result<Key, Trouble> {
        self.key().await.map_err(|message| {
            let gone = self.state().session.is_none();
            if gone {
                Trouble::refused("signed_out", message)
            } else {
                Trouble::Unreachable(message)
            }
        })
    }

    /// Ask something as the signed-in player.
    async fn act(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let key = self.key().await?;
        let answer = self.act_with(&key, method, path, body).await;
        answer.map_err(Trouble::into_message)
    }

    async fn act_with(
        &self,
        key: &Key,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, Trouble> {
        let answer = self.ask(&key.address, method, path, Some(key), body).await;
        self.note(key, answer.as_ref().err()).await;
        answer
    }

    async fn delete_account(&self) -> Result<(), String> {
        let account = self.account();
        self.act(Method::DELETE, "/v1/me", None).await?;
        if let Some(account) = account {
            self.forget_left(Some(&account)).await;
        }
        {
            let mut state = self.state();
            state.session = None;
            state.attempt = None;
            state.message = None;
            state.turn += 1;
        }
        self.wake();
        // The key is worthless now, so it doesn't matter if it stays behind.
        let _ = self.keep().await;
        Ok(())
    }

    async fn forget(&self) -> Result<(), String> {
        {
            let mut state = self.state();
            if state.session.is_some() {
                return Err("Sign out before you change to another server.".into());
            }
            state.turn += 1;
            state.attempt = None;
            state.server = None;
            state.message = None;
        }
        self.forget_left(None).await;
        self.keep().await.map_err(str::to_owned)
    }
}

/// Up to here, a wait is a few seconds.
const A_MOMENT: Duration = Duration::from_secs(10);
const A_MINUTE: Duration = Duration::from_secs(60);

/// `None` if this isn't an answer from a community server, but for example a
/// login page in front of it.
fn refusal(status: StatusCode, answer: &Value, wait: Option<Duration>) -> Option<Trouble> {
    let code = answer["error"].as_str().filter(|code| is_id(code))?;
    if code == "signed_out" && status != StatusCode::UNAUTHORIZED {
        return None;
    }
    let theirs = plain(answer["message"].as_str().unwrap_or_default(), 300);
    let message = match code {
        "update_required" => UPDATE_REQUIRED,
        "server_outdated" => SERVER_OUTDATED,
        "invite_required" => {
            "This community is invite only. Paste your invite link to finish signing in."
        }
        "invite_invalid" => {
            "That invite doesn't work. It may be mistyped, used up or expired. Ask for a new one."
        }
        "blocked" => "You were removed from this community, so you can't join it again.",
        "code_invalid" => TOO_LATE,
        "signed_out" => "Your sign-in has ended. Sign in again.",
        "rate_limited" if wait.is_some_and(|wait| wait <= A_MOMENT) => {
            "That was too often for the server. Wait a few seconds and try again."
        }
        "rate_limited" if wait.is_some_and(|wait| wait > A_MINUTE) => {
            "That was too often for the server. Try again later."
        }
        "rate_limited" => "That was too often for the server. Wait a minute and try again.",
        _ if theirs.is_empty() => "The community server refused this.",
        _ => &theirs,
    };
    Some(Trouble::Refused {
        code: code.into(),
        message: message.into(),
        wait,
    })
}

/// Browsers leave `Origin` out of some requests that other sites cause, but
/// say where they come from in this header.
pub async fn refuse_other_sites(request: Request, next: Next) -> Response {
    let site = request.headers().get("sec-fetch-site");
    if site.is_some_and(|site| site != "same-origin" && site != "none") {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

#[derive(Deserialize)]
struct Returned {
    state: String,
    /// The server that sent the browser here.
    iss: Option<String>,
    code: Option<String>,
    error: Option<String>,
}

async fn signed_in(
    Extension(community): Extension<Community>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    // Only the tab itself, never a picture or frame in another site's page.
    let target = headers.get("sec-fetch-dest");
    if target.is_some_and(|target| target != "document") {
        return StatusCode::FORBIDDEN.into_response();
    }
    if uri.query().is_none_or(str::is_empty) {
        return outcome(&community);
    }
    if let Ok(Query(back)) = Query::<Returned>::try_from_uri(&uri) {
        community.returned(back).await;
    }
    // Move on whatever that was, so that no code stays in the address bar or
    // the history, and the answer doesn't tell whether a sign-in was waiting.
    let headers = [
        (header::LOCATION, "/signed-in"),
        (header::REFERRER_POLICY, "no-referrer"),
    ];
    (StatusCode::SEE_OTHER, headers).into_response()
}

/// What came of the sign-in that a browser just returned from.
fn outcome(community: &Community) -> Response {
    let returned = community.state().returned;
    let recent = returned.is_some_and(|at| at.elapsed() < ATTEMPT);
    let status = community.status();
    let (title, text) = match status.state {
        _ if !recent => (
            "Nothing to finish here",
            "If you were signing in, go back to Star Map Companion and start again.".into(),
        ),
        _ if status.needs_invite => (
            "One more step",
            "Go back to Star Map Companion and paste your invite link there.".into(),
        ),
        "signing_in" => (
            "Almost there",
            "Star Map Companion is finishing the sign-in. You can go back to it.".into(),
        ),
        "signed_out" | "off" => (
            "You're not signed in",
            format!(
                "{} You can close this tab and go back to Star Map Companion.",
                status.message.unwrap_or_default()
            ),
        ),
        _ => (
            "You're signed in",
            "You can close this tab and go back to Star Map Companion.".into(),
        ),
    };
    tab(title, &text)
}

/// A page of its own for the browser tab in which the player signed in.
fn tab(title: &str, text: &str) -> Response {
    let text = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let page = format!(
        r#"<!doctype html>
<html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<style>body{{background:#07131c;color:#def3fa;margin:12vh 8vw;font:1rem/1.5 system-ui}}h1{{font-size:1.4rem;color:#71efdd}}</style>
<h1>{title}</h1><p>{text}</p></html>"#
    );
    let headers = [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
        (header::REFERRER_POLICY, "no-referrer"),
    ];
    (headers, Html(page)).into_response()
}

type StatusAnswer = Result<Json<Status>, ApiError>;

fn refused(message: String) -> ApiError {
    api_error(StatusCode::UNPROCESSABLE_ENTITY, message)
}

const UNFINISHED: &str = "The companion could not finish this. Try again.";

/// Run `work` to its end even if the page that asked for it is closed.
async fn finish<T: Send + 'static>(
    work: impl Future<Output = Result<T, String>> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::spawn(work)
        .await
        .unwrap_or_else(|_| Err(UNFINISHED.into()))
        .map_err(refused)
}

/// The same for a page that has to tell the reasons from each other.
async fn finish_or_trouble<T: Send + 'static>(
    work: impl Future<Output = Result<T, Trouble>> + Send + 'static,
) -> Result<T, Trouble> {
    let unfinished = |_| Err(Trouble::Unreachable(UNFINISHED.into()));
    tokio::spawn(work).await.unwrap_or_else(unfinished)
}

#[derive(Deserialize)]
struct LinkRequest {
    link: Option<String>,
}

#[derive(Deserialize)]
struct SignOutRequest {
    everywhere: bool,
}

#[derive(Deserialize, Serialize)]
struct InviteRequest {
    uses: u32,
    days: u32,
}

async fn status(Extension(community): Extension<Community>) -> Json<Status> {
    Json(community.status())
}

async fn sign_in(
    Extension(community): Extension<Community>,
    Json(request): Json<LinkRequest>,
) -> Result<Json<Value>, ApiError> {
    let url = community.sign_in(request.link.as_deref()).await;
    url.map(|url| Json(json!({ "url": url }))).map_err(refused)
}

async fn use_invite(
    Extension(community): Extension<Community>,
    Json(request): Json<LinkRequest>,
) -> StatusAnswer {
    let link = request.link.unwrap_or_default();
    community.use_invite(&link).await.map_err(refused)?;
    Ok(Json(community.status()))
}

async fn cancel(Extension(community): Extension<Community>) -> StatusAnswer {
    let work = community.clone();
    finish(async move {
        work.cancel().await;
        Ok(())
    })
    .await?;
    Ok(Json(community.status()))
}

async fn sign_out(
    Extension(community): Extension<Community>,
    Json(request): Json<SignOutRequest>,
) -> StatusAnswer {
    let work = community.clone();
    finish(async move {
        work.sign_out(request.everywhere).await;
        Ok(())
    })
    .await?;
    Ok(Json(community.status()))
}

async fn delete_account(Extension(community): Extension<Community>) -> StatusAnswer {
    let work = community.clone();
    finish(async move { work.delete_account().await }).await?;
    Ok(Json(community.status()))
}

async fn forget(Extension(community): Extension<Community>) -> StatusAnswer {
    let work = community.clone();
    finish(async move { work.forget().await }).await?;
    Ok(Json(community.status()))
}

#[derive(Deserialize, Serialize)]
struct GiveRankRequest {
    rank: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Role {
    Owner,
    Member,
}

#[derive(Deserialize, Serialize)]
struct RoleRequest {
    role: Role,
}

#[derive(Deserialize, Serialize)]
struct RankRequest {
    name: String,
    permissions: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct OrderRequest {
    order: Vec<String>,
}

#[derive(Deserialize)]
struct LogQuery {
    before: Option<String>,
}

async fn check_now(Extension(community): Extension<Community>) -> StatusAnswer {
    let work = community.clone();
    finish(async move {
        work.check_now().await;
        Ok(())
    })
    .await?;
    Ok(Json(community.status()))
}

/// Pass a request on. The server decides whether the player may make it.
async fn pass_on(
    community: Community,
    method: Method,
    path: String,
    body: Option<Value>,
) -> Result<Response, ApiError> {
    let answer = finish(async move { community.act(method, &path, body.as_ref()).await }).await?;
    Ok(passed_back(answer))
}

fn passed_back(answer: Value) -> Response {
    match answer {
        Value::Null => StatusCode::NO_CONTENT.into_response(),
        answer => Json(answer).into_response(),
    }
}

/// An ID goes into a path, so it must not be able to lead anywhere else.
fn known(id: &str) -> Result<(), ApiError> {
    if is_id(id) {
        Ok(())
    } else {
        Err(refused("This entry doesn't exist any more.".into()))
    }
}

/// Pass on a change to somebody's rank or role. If it may be our own, ask who
/// we are before answering, so that the page shows what we can do now.
async fn change_standing(
    community: Community,
    id: String,
    what: &str,
    body: Value,
) -> Result<Response, ApiError> {
    known(&id)?;
    let own = (community.state().session.as_ref()).is_some_and(|it| it.account.id == id);
    let path = format!("/v1/accounts/{id}/{what}");
    let answer = finish(async move {
        let answer = community.act(Method::PUT, &path, Some(&body)).await;
        // Also after a failure: the change may have been made all the same.
        if own {
            community.refresh().await;
        }
        answer
    })
    .await?;
    Ok(passed_back(answer))
}

async fn pass_on_removal(
    community: Community,
    kind: &str,
    id: String,
) -> Result<Response, ApiError> {
    known(&id)?;
    let path = format!("/v1/{kind}/{id}");
    pass_on(community, Method::DELETE, path, None).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn list_invites(Extension(community): Extension<Community>) -> Result<Response, ApiError> {
    pass_on(community, Method::GET, "/v1/invites".into(), None).await
}

async fn create_invite(
    Extension(community): Extension<Community>,
    Json(request): Json<InviteRequest>,
) -> Result<Response, ApiError> {
    let body = json!(request);
    pass_on(community, Method::POST, "/v1/invites".into(), Some(body)).await
}

async fn delete_invite(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    pass_on_removal(community, "invites", id).await
}

async fn list_accounts(Extension(community): Extension<Community>) -> Result<Response, ApiError> {
    pass_on(community, Method::GET, "/v1/accounts".into(), None).await
}

async fn remove_account(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    pass_on_removal(community, "accounts", id).await
}

async fn list_blocked(Extension(community): Extension<Community>) -> Result<Response, ApiError> {
    pass_on(community, Method::GET, "/v1/blocked".into(), None).await
}

async fn unblock(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    pass_on_removal(community, "blocked", id).await
}

async fn give_rank(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
    Json(request): Json<GiveRankRequest>,
) -> Result<Response, ApiError> {
    known(&request.rank)?;
    change_standing(community, id, "rank", json!(request)).await
}

async fn change_role(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
    Json(request): Json<RoleRequest>,
) -> Result<Response, ApiError> {
    change_standing(community, id, "role", json!(request)).await
}

async fn list_ranks(Extension(community): Extension<Community>) -> Result<Response, ApiError> {
    pass_on(community, Method::GET, "/v1/ranks".into(), None).await
}

fn bounded(rank: RankRequest) -> Result<Value, ApiError> {
    let fits = |text: &str| text.len() <= NAME_LIMIT;
    if fits(&rank.name)
        && rank.permissions.len() <= LIST_LIMIT
        && rank.permissions.iter().all(|it| fits(it))
    {
        Ok(json!(rank))
    } else {
        Err(refused("That is too long for a rank.".into()))
    }
}

/// A server from before there were hauls or operations refuses a permission it
/// doesn't know.
fn known_there(community: &Community, permissions: &mut Vec<String>) {
    if community.lacks_hauls() {
        permissions.retain(|permission| permission != "manage_hauls");
    }
    if community.lacks_operations() {
        permissions.retain(|permission| permission != "manage_operations");
    }
}

async fn make_rank(
    Extension(community): Extension<Community>,
    Json(mut request): Json<RankRequest>,
) -> Result<Response, ApiError> {
    known_there(&community, &mut request.permissions);
    let body = bounded(request)?;
    pass_on(community, Method::POST, "/v1/ranks".into(), Some(body)).await
}

async fn change_rank(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
    Json(mut request): Json<RankRequest>,
) -> Result<Response, ApiError> {
    known(&id)?;
    known_there(&community, &mut request.permissions);
    let mut body = bounded(request)?;
    // Whatever else the rank allows is left as it is.
    // The server may have been updated while the companion still takes it for
    // one without operations. It must not take that as the permission's removal.
    let mut knows = PERMISSIONS.to_vec();
    knows.retain(|&it| it != "manage_operations" || !community.lacks_operations());
    body["knows"] = json!(knows);
    let path = format!("/v1/ranks/{id}");
    pass_on(community, Method::PUT, path, Some(body)).await
}

async fn order_ranks(
    Extension(community): Extension<Community>,
    Json(request): Json<OrderRequest>,
) -> Result<Response, ApiError> {
    if request.order.len() > LIST_LIMIT {
        return Err(refused("There are too many ranks in that list.".into()));
    }
    request.order.iter().try_for_each(|id| known(id))?;
    let body = json!(request);
    pass_on(community, Method::PUT, "/v1/ranks".into(), Some(body)).await
}

async fn delete_rank(
    Extension(community): Extension<Community>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    pass_on_removal(community, "ranks", id).await
}

/// The newest entries of the activity log, or those `before` one already read.
async fn read_log(
    Extension(community): Extension<Community>,
    uri: Uri,
) -> Result<Response, ApiError> {
    let wrong = || refused("That part of the log doesn't exist.".into());
    let Query(query) = Query::<LogQuery>::try_from_uri(&uri).map_err(|_| wrong())?;
    let path = match query.before.as_deref() {
        None | Some("") => "/v1/log".into(),
        Some(before) => {
            let before: u64 = before.parse().map_err(|_| wrong())?;
            format!("/v1/log?before={before}")
        }
    };
    pass_on(community, Method::GET, path, None).await
}

#[cfg(test)]
mod tests {
    mod board;
    mod hauls;
    mod live;
    mod operations;
    mod reports;
    #[cfg(feature = "shared-telemetry")]
    mod share;
    mod squads;
    #[cfg(feature = "shared-telemetry")]
    mod vitals;

    use super::*;
    use crate::{
        Catalog, Feedback, MobileShare, PhoneSharing, Services, SharedPlan, TelemetryService,
        board::Board, update::Updater,
    };
    use axum::{body::Body, serve::ListenerExt};
    use http_body_util::BodyExt;
    use std::{
        collections::HashMap,
        fs,
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };
    use tokio::net::TcpListener;
    use tower::ServiceExt;

    const HOST: &str = "127.0.0.1:4173";
    const INVITE: &str = "ABCDEFGHJKMN";

    /// Memory in place of the system keyring.
    #[derive(Clone, Default)]
    struct Keyring {
        entry: Arc<Mutex<Option<String>>>,
        uses: Arc<AtomicUsize>,
        broken: Arc<AtomicBool>,
    }

    impl Keyring {
        fn vault(&self) -> Vault {
            let keyring = self.clone();
            Vault::new(move |operation| {
                keyring.uses.fetch_add(1, Ordering::SeqCst);
                if keyring.broken.load(Ordering::SeqCst) {
                    return Err(());
                }
                let mut entry = keyring.entry.lock().unwrap();
                match operation {
                    Operation::Load => return Ok(entry.clone()),
                    Operation::Save(value) => *entry = Some(value),
                    Operation::Delete => *entry = None,
                }
                Ok(None)
            })
        }

        fn entry(&self) -> Option<String> {
            self.entry.lock().unwrap().clone()
        }
    }

    /// Answers instead of the community server's own.
    #[derive(Clone)]
    enum Fault {
        Status(u16, &'static str),
        Redirect(String),
        Huge,
        Silent,
        /// Too many requests; try again after so many seconds.
        Busy(u64),
        /// Sends its answer a little at a time without ever finishing.
        Endless,
    }

    #[derive(Default)]
    struct Script {
        api: Option<(u32, u32)>,
        fault: Option<Fault>,
        /// How many there have been.
        connections: usize,
        /// Challenges of the codes that can still be used.
        codes: HashMap<String, String>,
        /// Tokens that are signed in.
        tokens: Vec<String>,
        joined: bool,
        issued: usize,
        /// Who `/v1/me` says we are; without it, what server 0.1.0 says.
        account: Option<Value>,
        /// Who the next to sign in is, if not the same as everybody else.
        signs_in_as: Option<Value>,
        /// The accounts of those who aren't, by their tokens.
        accounts: HashMap<String, Value>,
        /// `METHOD /path authorization` of every request.
        seen: Vec<String>,
        /// The bodies of requests made with a key, by `METHOD /path`.
        sent: Vec<(String, Value)>,
        hold: Option<Arc<Notify>>,
        live: live::Script,
        hauls: hauls::Script,
        operations: operations::Script,
        reports: reports::Script,
    }

    #[derive(Clone)]
    struct Fake {
        address: String,
        script: Arc<Mutex<Script>>,
    }

    fn encoded(address: &str) -> String {
        address.replace(':', "%3A").replace('/', "%2F")
    }

    fn json_answer(status: u16, body: Value) -> Response {
        (StatusCode::from_u16(status).unwrap(), Json(body)).into_response()
    }

    impl Fake {
        async fn start() -> Self {
            Self::on("127.0.0.1:0").await
        }

        async fn on(address: &str) -> Self {
            let listener = TcpListener::bind(address).await.unwrap();
            let fake = Self {
                address: format!("http://{}", listener.local_addr().unwrap()),
                script: Arc::default(),
            };
            let answering = fake.clone();
            let app = Router::new().fallback(move |request: Request| {
                let fake = answering.clone();
                async move { fake.answer(request).await }
            });
            let counting = fake.clone();
            let listener = listener.tap_io(move |_| counting.script().connections += 1);
            tokio::spawn(axum::serve(listener, app).into_future());
            fake
        }

        fn script(&self) -> MutexGuard<'_, Script> {
            self.script.lock().unwrap()
        }

        fn fault(&self, fault: Option<Fault>) {
            self.script().fault = fault;
        }

        fn seen(&self, line: &str) -> usize {
            let script = self.script();
            script.seen.iter().filter(|it| it.contains(line)).count()
        }

        /// How this server names itself when it sends the browser back.
        fn iss(&self) -> String {
            format!("&iss={}", encoded(&self.address))
        }

        fn invite(&self) -> String {
            format!("{}/invite/{INVITE}", self.address)
        }

        async fn answer(&self, request: Request) -> Response {
            let (head, body) = request.into_parts();
            assert_eq!(head.headers["x-star-map-api"], "1");
            assert_eq!(head.headers["x-star-map-app"], env!("CARGO_PKG_VERSION"));
            if let Some(query) = head.uri.query() {
                let before = query.strip_prefix("before=").unwrap_or_default();
                assert_eq!(head.uri.path(), "/v1/log", "nothing secret in a URL");
                assert!(before.parse::<u64>().is_ok(), "{query}");
            }
            let given = head.headers.get(header::AUTHORIZATION);
            let token = given
                .and_then(|it| it.to_str().unwrap().strip_prefix("Bearer "))
                .unwrap_or_default()
                .to_owned();
            let line = format!("{} {}", head.method, head.uri);
            // Before the request is counted, so that nothing is waited for from
            // there to the answer, unless that is held: a test that has seen a
            // request may change the script for the next one.
            let body = body.collect().await.unwrap().to_bytes();
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            let (fault, hold) = {
                let mut script = self.script();
                script.seen.push(format!("{line} {token}"));
                (script.fault.clone(), script.hold.clone())
            };
            if let Some(hold) = hold {
                hold.notified().await;
            }
            let race = self.script().hauls.racer(&line);
            if let Some(race) = race {
                race.wait().await;
            }
            if line == "POST /v1/live/here" {
                let takes = self.script().live.here_time();
                match takes {
                    Some(Duration::ZERO) => {}
                    Some(takes) => sleep(takes).await,
                    None => std::future::pending().await,
                }
            }
            match fault {
                None => {}
                Some(Fault::Status(status, body)) => {
                    return (StatusCode::from_u16(status).unwrap(), body).into_response();
                }
                Some(Fault::Redirect(to)) => {
                    let to = format!("{to}{}", head.uri.path());
                    return (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, to)])
                        .into_response();
                }
                Some(Fault::Huge) => return vec![b' '; ANSWER_LIMIT as usize + 1].into_response(),
                Some(Fault::Silent) => std::future::pending().await,
                Some(Fault::Busy(seconds)) => {
                    let wait = [(header::RETRY_AFTER, seconds.to_string())];
                    let body = Json(json!({"error": "rate_limited", "message": "x"}));
                    return (StatusCode::TOO_MANY_REQUESTS, wait, body).into_response();
                }
                Some(Fault::Endless) => return Body::new(Endless(None)).into_response(),
            }
            let mut script = self.script();
            let account = (script.accounts.get(&token).cloned())
                .or_else(|| script.account.clone())
                .unwrap_or_else(|| json!({"id": "a1", "name": "Mira", "role": "owner"}));
            if line == "GET /v1/status" {
                let (min, max) = script.api.unwrap_or((1, 1));
                let mut answer = json!({"name": "Test Org", "version": "0.1.0",
                    "api": {"min": min, "max": max}});
                // Servers from before there were reports say nothing about them.
                if let Some(takes) = script.reports.takes {
                    answer["feedback"] = takes.into();
                }
                return json_answer(200, answer);
            }
            if line == "POST /v1/session" {
                let refuse = |status, code: &str| {
                    json_answer(status, json!({"error": code, "message": "x"}))
                };
                let code = body["code"].as_str().unwrap();
                let verifier = body["verifier"].as_str().unwrap();
                let challenge = base64url(digest(&SHA256, verifier.as_bytes()).as_ref());
                assert_eq!(verifier.len(), 43);
                assert_eq!(body["device"], DEVICE);
                if script.codes.get(code) != Some(&challenge) {
                    script.codes.remove(code);
                    return refuse(400, "code_invalid");
                }
                match body["invite"].as_str() {
                    _ if script.joined => {}
                    None => return refuse(403, "invite_required"),
                    Some(INVITE) => {}
                    Some(_) => return refuse(403, "invite_invalid"),
                }
                script.codes.remove(code);
                script.joined = true;
                script.issued += 1;
                let token = format!("secret-token-{:030}", script.issued);
                script.tokens.push(token.clone());
                let account = match script.signs_in_as.take() {
                    Some(other) => {
                        script.accounts.insert(token.clone(), other.clone());
                        other
                    }
                    None => account,
                };
                return json_answer(200, json!({"token": token, "account": account}));
            }
            if !script.tokens.contains(&token) {
                return json_answer(401, json!({"error": "signed_out", "message": "x"}));
            }
            // The app says that by itself, at any time.
            if line != "POST /v1/live/here" {
                script.sent.push((line.clone(), body.clone()));
            }
            if let Some(answer) = script.live.answer(&line, &token) {
                return answer;
            }
            if let Some(answer) = script.reports.answer(&line, &body) {
                return answer;
            }
            if let Some(answer) = script.hauls.answer(&line, &body, &account) {
                return answer;
            }
            if let Some(answer) = script.operations.answer(&line, &body) {
                return answer;
            }
            match line.as_str() {
                "GET /v1/me" => json_answer(200, account),
                "PUT /v1/accounts/a1/role" => {
                    script.account = Some(member());
                    StatusCode::NO_CONTENT.into_response()
                }
                "PUT /v1/accounts/a2/rank"
                | "PUT /v1/accounts/a2/role"
                | "PUT /v1/ranks"
                | "DELETE /v1/ranks/r1" => StatusCode::NO_CONTENT.into_response(),
                "GET /v1/ranks" => json_answer(200, json!({"ranks": [{"id": "member"}]})),
                "POST /v1/ranks" => json_answer(200, json!({"id": "r1", "asked": body})),
                "PUT /v1/ranks/r1" => json_answer(200, json!({"id": "r1", "asked": body})),
                "GET /v1/log" => json_answer(200, json!({"entries": [], "more": true})),
                "GET /v1/log?before=41" => json_answer(200, json!({"entries": [], "more": false})),
                "DELETE /v1/session" => {
                    script.tokens.retain(|it| *it != token);
                    StatusCode::NO_CONTENT.into_response()
                }
                "DELETE /v1/sessions" | "DELETE /v1/me" => {
                    script.tokens.clear();
                    StatusCode::NO_CONTENT.into_response()
                }
                "GET /v1/invites" => json_answer(
                    200,
                    json!({"invites": [{"id": "i1", "link": self.invite(), "uses_left": 1, "expires_at": 5}]}),
                ),
                "POST /v1/invites" => json_answer(200, json!({"id": "i2", "asked": body})),
                "DELETE /v1/invites/i1" | "DELETE /v1/accounts/a2" | "DELETE /v1/blocked/b1" => {
                    StatusCode::NO_CONTENT.into_response()
                }
                "GET /v1/accounts" => json_answer(200, json!({"accounts": [], "echo": token})),
                "GET /v1/blocked" => json_answer(
                    200,
                    json!({"blocked": [{"id": "b1", "name": "Bo", "blocked_at": 0}]}),
                ),
                _ => json_answer(
                    403,
                    json!({"error": "not_allowed", "message": "You can't\u{202e} do that."}),
                ),
            }
        }
    }

    /// A member with a rank, as a server with ranks describes one.
    fn member() -> Value {
        json!({
            "id": "a1",
            "name": "Mira",
            "role": "member",
            "rank": {"id": "officer", "name": "Off\u{202e}icer"},
            "permissions": ["view_log", "rule_the_world", "invite", "invite"],
        })
    }

    struct Endless(Option<std::pin::Pin<Box<tokio::time::Sleep>>>);

    impl hyper::body::Body for Endless {
        type Data = Bytes;
        type Error = std::io::Error;
        fn poll_frame(
            mut self: std::pin::Pin<&mut Self>,
            context: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, Self::Error>>> {
            let timer = self
                .0
                .get_or_insert_with(|| Box::pin(sleep(Duration::from_millis(20))));
            std::task::ready!(timer.as_mut().poll(context));
            self.0 = None;
            let piece = hyper::body::Frame::data(Bytes::from_static(b" "));
            std::task::Poll::Ready(Some(Ok(piece)))
        }
    }

    /// One companion with its own settings and keyring.
    struct App {
        community: Community,
        router: Router,
        file: PathBuf,
        keyring: Keyring,
    }

    impl Drop for App {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.file.parent().unwrap());
        }
    }

    fn phone_and_desktop(community: &Community) -> (Router, Router) {
        in_front_of(community, TelemetryService::disconnected())
    }

    /// The same with a game.
    fn in_front_of(community: &Community, telemetry: TelemetryService) -> (Router, Router) {
        let catalog = Arc::new(Catalog::load().unwrap());
        let board = Board::new(&telemetry, community);
        let plan = SharedPlan::load(None);
        let feedback = Feedback::with(catalog.clone(), &plan, community, || None);
        let phone = crate::mobile_app(catalog.clone(), telemetry.clone(), &plan, &board, &feedback);
        let sharing = PhoneSharing {
            share: MobileShare::default(),
            mobile_app: phone.clone(),
            port: 4173,
        };
        let desktop = crate::desktop_app(
            HOST.into(),
            catalog,
            telemetry,
            sharing,
            &Services {
                shared_plan: &plan,
                board: &board,
                updater: &Updater::new(),
                community,
                feedback: &feedback,
            },
        );
        (phone, desktop)
    }

    impl App {
        fn new(name: &str) -> Self {
            let id = std::process::id();
            let folder = std::env::temp_dir().join(format!("companion-community-{name}-{id}"));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self::open(folder.join("settings.json"), Keyring::default())
        }

        fn open(file: PathBuf, keyring: Keyring) -> Self {
            let community = Community::with(
                4173,
                Some(file.clone()),
                keyring.vault(),
                Duration::from_secs(2),
            );
            let (_, router) = phone_and_desktop(&community);
            Self {
                community,
                router,
                file,
                keyring,
            }
        }

        /// The same player starts the companion again.
        fn restart(&mut self) {
            let next = Self::open(self.file.clone(), self.keyring.clone());
            self.community = next.community.clone();
            self.router = next.router.clone();
            std::mem::forget(next);
        }

        async fn send(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
            let request = Request::builder()
                .method(method)
                .uri(path)
                .header(header::HOST, HOST)
                .header(header::ORIGIN, format!("http://{HOST}"))
                .header("sec-fetch-site", "same-origin")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            let response = self.router.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let text = String::from_utf8(body.to_vec()).unwrap();
            assert!(!text.contains("secret-token"), "{method} {path}: {text}");
            (status, serde_json::from_str(&text).unwrap_or_default())
        }

        async fn act(&self, method: &str, path: &str, body: Value) -> Value {
            let (status, answer) = self.send(method, path, body).await;
            assert_eq!(status, StatusCode::OK, "{method} {path}: {answer}");
            answer
        }

        async fn refused(&self, method: &str, path: &str, body: Value) -> String {
            let (status, answer) = self.send(method, path, body).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
            answer["error"].as_str().unwrap().to_owned()
        }

        async fn status(&self) -> Value {
            self.act("GET", "/api/community", Value::Null).await
        }

        /// What a browser sends when Discord's page leads to the community
        /// server and that leads here.
        async fn browser(&self, path: &str) -> (StatusCode, HeaderMap, String) {
            let request = Request::get(path)
                .header(header::HOST, HOST)
                .header("sec-fetch-site", "cross-site")
                .header("sec-fetch-mode", "navigate")
                .header("sec-fetch-dest", "document")
                .body(Body::empty())
                .unwrap();
            let response = self.router.clone().oneshot(request).await.unwrap();
            let (status, headers) = (response.status(), response.headers().clone());
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let text = String::from_utf8(body.to_vec()).unwrap();
            assert!(!text.contains("secret-token"));
            (status, headers, text)
        }

        /// Start a sign-in and return its state.
        async fn begin(&self, fake: &Fake, link: Value) -> (String, String) {
            let answer = self
                .act("POST", "/api/community/sign-in", json!({"link": link}))
                .await;
            let url = answer["url"].as_str().unwrap();
            let rest = url
                .strip_prefix(&format!("{}/v1/sign-in?port=4173&state=", fake.address))
                .unwrap();
            let (state, challenge) = rest.split_once("&challenge=").unwrap();
            assert_eq!((state.len(), challenge.len()), (43, 43));
            (state.into(), challenge.into())
        }

        /// Discord said yes: the address the browser is sent to.
        fn approve(fake: &Fake, (state, challenge): (String, String)) -> String {
            let code = secret().unwrap();
            let path = format!("/signed-in?code={code}&state={state}{}", fake.iss());
            fake.script().codes.insert(code, challenge);
            path
        }

        async fn sign_in(&self, fake: &Fake) {
            let path = Self::approve(fake, self.begin(fake, fake.invite().into()).await);
            assert_eq!(self.browser(&path).await.0, StatusCode::SEE_OTHER);
            assert_eq!(self.status().await["state"], "signed_in");
        }

        async fn until(&self, state: &str) -> Value {
            let waiting = async {
                loop {
                    let status = self.status().await;
                    if status["state"] == state {
                        return status;
                    }
                    sleep(Duration::from_millis(5)).await;
                }
            };
            timeout(Duration::from_secs(10), waiting)
                .await
                .unwrap_or_else(|_| panic!("never became {state}"))
        }
    }

    #[test]
    fn only_a_plain_https_address_or_invite_is_accepted() {
        let read = |link: &str| Address::parse(link).map(|(address, invite)| (address.0, invite));
        for (link, address, invite) in [
            ("https://org.example", "https://org.example", None),
            (" Org.Example/ ", "https://org.example", None),
            ("HTTPS://org.example:443", "https://org.example", None),
            (
                "https://org.example:8443/",
                "https://org.example:8443",
                None,
            ),
            ("http://127.0.0.1:5150", "http://127.0.0.1:5150", None),
            ("http://localhost:80/", "http://localhost", None),
            (
                "https://org.example/invite/abcdefgh1234",
                "https://org.example",
                Some("abcdefgh1234"),
            ),
        ] {
            let expected = (address.to_owned(), invite.map(str::to_owned));
            assert_eq!(read(link), Ok(expected), "{link}");
        }
        for link in [
            "",
            "http://org.example",
            "http://127.0.0.2",
            "http://localhost.evil.example",
            "ftp://org.example",
            "javascript://org.example/%0aalert(1)",
            "https://user@org.example",
            "https://org.example@evil.example/",
            "https://org.example/?next=x",
            "https://org.example/#x",
            "https://org.example/v1/me",
            "https://org.example/invite/",
            "https://org.example/invite/short",
            "https://org.example/invite/abcdefgh1234/more",
            "https://org.example/invite/../v1/me00",
            "https://org.example:0",
            "https://org.example:99999",
            "https://org..example",
            "https://[::1]",
            "https://org.example\\@evil.example",
            "https://org.example evil",
        ] {
            assert!(read(link).is_err(), "{link}");
        }
        assert!(read(&"a".repeat(600)).is_err());
    }

    #[test]
    fn challenges_follow_the_standard() {
        // The example in RFC 7636.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = base64url(digest(&SHA256, verifier.as_bytes()).as_ref());
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(base64url(b"ab"), "YWI");
        assert_eq!(base64url(b"a"), "YQ");
        assert!(same("abc", "abc") && !same("abc", "abd") && !same("abc", "abcd"));
        assert_ne!(secret().unwrap(), secret().unwrap());
    }

    #[tokio::test]
    async fn a_player_signs_in_comes_back_later_and_signs_out() {
        let fake = Fake::start().await;
        let mut app = App::new("whole");
        assert_eq!(
            app.status().await,
            json!({"state": "off", "server": null, "account": null, "message": null,
                "needs_invite": false, "session_only": false})
        );
        let begun = app.begin(&fake, fake.invite().into()).await;
        let status = app.status().await;
        let host = fake.address.strip_prefix("http://").unwrap();
        assert_eq!(status["state"], "signing_in");
        assert_eq!(status["server"], json!({"name": "Test Org", "host": host}));
        assert_eq!(app.keyring.uses.load(Ordering::SeqCst), 0);

        let (code, headers, page) = app.browser(&App::approve(&fake, begun)).await;
        assert_eq!((code, page.as_str()), (StatusCode::SEE_OTHER, ""));
        assert_eq!(headers[header::LOCATION], "/signed-in");
        assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
        let (code, headers, page) = app.browser("/signed-in").await;
        assert_eq!(code, StatusCode::OK);
        assert!(page.contains("You're signed in"));
        assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");

        let signed_in = app.status().await;
        assert_eq!(signed_in["state"], "signed_in");
        assert_eq!(
            signed_in["account"],
            json!({"id": "a1", "name": "Mira", "role": "owner",
                "rank": null, "permissions": null})
        );
        assert_eq!(signed_in["session_only"], false);
        let token = fake.script().tokens[0].clone();
        assert_eq!(
            app.keyring.entry().unwrap(),
            format!("{}\n{token}", fake.address)
        );
        let settings = fs::read_to_string(&app.file).unwrap();
        assert!(settings.contains("Mira") && !settings.contains("secret-token"));
        assert!(
            app.refused("POST", "/api/community/sign-in", json!({"link": null}))
                .await
                .contains("already signed in")
        );
        assert!(
            app.refused("DELETE", "/api/community", Value::Null)
                .await
                .contains("Sign out")
        );

        app.restart();
        assert_eq!(app.status().await["account"]["name"], "Mira");
        app.community.start();
        let body = json!({"everywhere": false});
        let out = app.act("POST", "/api/community/sign-out", body).await;
        assert_eq!(out["state"], "signed_out");
        assert_eq!(out["message"], Value::Null);
        assert_eq!(app.keyring.entry(), None);

        // The server is remembered, and knows the player.
        let path = App::approve(&fake, app.begin(&fake, Value::Null).await);
        app.browser(&path).await;
        app.restart();
        app.community.start();
        let restored = timeout(Duration::from_secs(5), async {
            while fake.seen("GET /v1/me secret-token") == 0 {
                sleep(Duration::from_millis(5)).await;
            }
        });
        restored.await.unwrap();
        assert_eq!(app.status().await["state"], "signed_in");
        let out = app
            .act(
                "POST",
                "/api/community/sign-out",
                json!({"everywhere": true}),
            )
            .await;
        assert_eq!(
            (&out["state"], &out["message"]),
            (&json!("signed_out"), &Value::Null)
        );
        assert!(fake.script().tokens.is_empty());

        let off = app.act("DELETE", "/api/community", Value::Null).await;
        assert_eq!(off["state"], "off");
        assert!(!fs::read_to_string(&app.file).unwrap().contains("community"));
    }

    #[tokio::test]
    async fn only_the_waiting_sign_in_accepts_the_browser_and_only_once() {
        let fake = Fake::start().await;
        let app = App::new("state");
        let code = secret().unwrap();
        let wrong = secret().unwrap();
        let iss = fake.iss();
        let unmatched = format!("/signed-in?code={code}&state={wrong}{iss}");
        let (_, headers_before, _) = app.browser(&unmatched).await;
        let untouched = app.status().await;
        assert_eq!(untouched["state"], "off");

        let replaced = app.begin(&fake, fake.invite().into()).await;
        let begun = app.begin(&fake, fake.invite().into()).await;
        for path in [
            unmatched,
            format!("/signed-in?code={code}&state={wrong}&iss=https://other.example"),
            format!("/signed-in?code={code}&state={}{iss}", replaced.0),
            format!("/signed-in?code={code}&state="),
            format!("/signed-in?code={code}"),
            format!("/signed-in?error=cancelled&state={wrong}{iss}"),
            format!(
                "/signed-in?code={code}&state={wrong}&state={}{iss}",
                begun.0
            ),
        ] {
            // The code goes from the address bar, and nothing tells whether
            // a sign-in is waiting.
            let (status, headers, page) = app.browser(&path).await;
            assert_eq!(
                (status, page.as_str()),
                (StatusCode::SEE_OTHER, ""),
                "{path}"
            );
            assert_eq!(headers[header::LOCATION], "/signed-in");
            assert_eq!(headers, headers_before);
        }
        let (_, _, page) = app.browser("/signed-in").await;
        assert!(page.contains("Nothing to finish here"));
        assert_eq!(app.status().await["state"], "signing_in");
        assert_eq!(fake.seen("POST /v1/session"), 0);

        let path = App::approve(&fake, begun);
        tokio::join!(app.browser(&path), app.browser(&path));
        app.browser(&path).await;
        assert_eq!(fake.seen("POST /v1/session"), 1);
        assert_eq!(app.status().await["state"], "signed_in");
    }

    #[tokio::test]
    async fn a_server_can_not_pass_off_another_s_sign_in_as_its_own() {
        let honest = Fake::start().await;
        let hostile = Fake::start().await;
        let app = App::new("mixup");
        // The player accepts the hostile server's invite. It sends the browser
        // on to the honest one, which knows the player and answers truthfully.
        let begun = app.begin(&hostile, hostile.invite().into()).await;
        let (asked, _) = begun.clone();
        let path = App::approve(&honest, begun);
        assert_eq!(app.browser(&path).await.0, StatusCode::SEE_OTHER);
        let page = app.browser("/signed-in").await.2;
        assert!(page.contains("not signed in") && page.contains("Be careful"));
        let status = app.status().await;
        assert_eq!(status["state"], "signed_out");
        let message = status["message"].as_str().unwrap();
        assert!(message.contains("different community server"));
        // The attempt is over, so a corrected answer comes too late.
        let code = secret().unwrap();
        let iss = hostile.iss();
        app.browser(&format!("/signed-in?code={code}&state={asked}{iss}"))
            .await;
        for fake in [&honest, &hostile] {
            assert_eq!(fake.seen("/v1/session"), 0);
        }
        assert_eq!(honest.script().seen.len(), 0);
        assert_eq!(hostile.script().seen.len(), 1, "only /v1/status");
        assert_eq!(app.keyring.uses.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn an_answer_must_name_the_server_that_was_asked() {
        let fake = Fake::start().await;
        let app = App::new("iss");
        let port = fake.address.rsplit_once(':').unwrap().1.to_owned();
        for iss in [
            String::new(),
            "&iss=".into(),
            "&iss=nonsense%20nonsense".into(),
            "&iss=https%3A%2F%2Fother.example".into(),
            format!("&iss=https%3A%2F%2F127.0.0.1%3A{port}"),
            format!("&iss=http%3A%2F%2Flocalhost%3A{port}"),
            format!("{}%2Finvite%2F{INVITE}", fake.iss()),
        ] {
            for answer in [
                format!("code={}", secret().unwrap()),
                "error=cancelled".into(),
            ] {
                let (state, _) = app.begin(&fake, fake.invite().into()).await;
                app.browser(&format!("/signed-in?{answer}&state={state}{iss}"))
                    .await;
                let status = app.status().await;
                assert_eq!(status["state"], "signed_out", "{answer} {iss}");
                assert_eq!(status["message"], OTHER_SERVER, "{answer} {iss}");
            }
        }
        assert_eq!(fake.seen("POST /v1/session"), 0);

        // The same address in another spelling is still the same.
        for iss in ["https://org.example", "HTTPS://Org.Example:443/"] {
            let server = Server {
                address: Address::parse("https://ORG.example:443").unwrap().0,
                name: "Org".into(),
                invite: None,
            };
            app.community.state().attempt = Some(Attempt {
                server,
                state: "waiting".into(),
                verifier: "verifier".into(),
                stage: Stage::Browser,
                expires: Instant::now() + ATTEMPT,
            });
            // Refused by the player's choice, so that nothing is contacted.
            let path = format!(
                "/signed-in?error=cancelled&state=waiting&iss={}",
                encoded(iss)
            );
            app.browser(&path).await;
            let message = app.status().await["message"].clone();
            assert!(message.as_str().unwrap().contains("cancelled"), "{iss}");
        }
    }

    #[tokio::test]
    async fn a_sign_in_that_goes_nowhere_says_so() {
        let fake = Fake::start().await;
        let app = App::new("nowhere");
        for (query, words) in [
            ("error=cancelled", "cancelled"),
            ("error=failed", "didn't work"),
            ("code=<script>", "didn't work"),
            ("code=short", "didn't work"),
        ] {
            let (state, _) = app.begin(&fake, fake.invite().into()).await;
            assert_eq!(app.status().await["message"], Value::Null);
            let path = format!(
                "/signed-in?{}&state={state}{}",
                query.replace('<', "%3C").replace('>', "%3E"),
                fake.iss()
            );
            assert_eq!(app.browser(&path).await.0, StatusCode::SEE_OTHER);
            assert!(app.browser("/signed-in").await.2.contains("not signed in"));
            let status = app.status().await;
            assert_eq!(status["state"], "signed_out");
            assert!(status["message"].as_str().unwrap().contains(words));
        }
        assert_eq!(fake.seen("POST /v1/session"), 0);

        // Too late.
        let path = App::approve(&fake, app.begin(&fake, Value::Null).await);
        app.community.state().attempt.as_mut().unwrap().expires = Instant::now();
        app.browser(&path).await;
        let message = app.status().await["message"].clone();
        assert!(message.as_str().unwrap().contains("too long"));

        // Stopped by the player.
        let path = App::approve(&fake, app.begin(&fake, Value::Null).await);
        let status = app.act("POST", "/api/community/cancel", json!({})).await;
        assert_eq!(
            (&status["state"], &status["message"]),
            (&json!("signed_out"), &Value::Null)
        );
        app.browser(&path).await;
        assert_eq!(app.status().await["state"], "signed_out");
        app.begin(&fake, Value::Null).await;
        let off = app.act("DELETE", "/api/community", Value::Null).await;
        assert_eq!(off["state"], "off");
        assert_eq!(app.keyring.uses.load(Ordering::SeqCst), 0);
    }

    const ROUTES: [(&str, &str); 55] = [
        ("GET", "/api/community"),
        ("DELETE", "/api/community"),
        ("POST", "/api/community/sign-in"),
        ("POST", "/api/community/invite"),
        ("POST", "/api/community/cancel"),
        ("POST", "/api/community/sign-out"),
        ("DELETE", "/api/community/account"),
        ("GET", "/api/community/invites"),
        ("POST", "/api/community/invites"),
        ("DELETE", "/api/community/invites/i1"),
        ("GET", "/api/community/accounts"),
        ("DELETE", "/api/community/accounts/a2"),
        ("GET", "/api/community/blocked"),
        ("DELETE", "/api/community/blocked/b1"),
        ("POST", "/api/community/refresh"),
        ("PUT", "/api/community/accounts/a2/rank"),
        ("PUT", "/api/community/accounts/a1/role"),
        ("GET", "/api/community/ranks"),
        ("POST", "/api/community/ranks"),
        ("PUT", "/api/community/ranks"),
        ("PUT", "/api/community/ranks/r1"),
        ("DELETE", "/api/community/ranks/r1"),
        ("GET", "/api/community/log?before=41"),
        ("GET", "/api/community/live"),
        ("PUT", "/api/community/live/visible"),
        ("PUT", "/api/community/live/share"),
        ("POST", "/api/community/party/squads"),
        ("PUT", "/api/community/party/squads/s1"),
        ("DELETE", "/api/community/party/squads/s1"),
        ("PUT", "/api/community/party/members/a2/squad"),
        ("POST", "/api/community/party"),
        ("DELETE", "/api/community/party"),
        ("POST", "/api/community/party/join"),
        ("DELETE", "/api/community/party/members/a2"),
        ("PUT", "/api/community/party/leader"),
        ("GET", "/api/community/hauls"),
        ("POST", "/api/community/hauls"),
        ("GET", "/api/community/hauls/h1"),
        ("POST", "/api/community/hauls/h1/parts/p1/claim"),
        ("DELETE", "/api/community/hauls/h1/parts/p1/claim"),
        ("PUT", "/api/community/hauls/h1/close"),
        ("GET", "/api/community/hauls/free-parts"),
        ("PUT", "/api/community/hauls/h1/parts/p1/seats"),
        ("PUT", "/api/community/hauls/h1/parts/p1/crew"),
        ("DELETE", "/api/community/hauls/h1/parts/p1/crew/a2"),
        ("GET", "/api/community/operations"),
        ("POST", "/api/community/operations"),
        ("GET", "/api/community/operations/o1"),
        ("PUT", "/api/community/operations/o1"),
        ("DELETE", "/api/community/operations/o1"),
        ("PUT", "/api/community/operations/o1/cancel"),
        ("PUT", "/api/community/operations/o1/signup"),
        ("DELETE", "/api/community/operations/o1/signup"),
        ("DELETE", "/api/community/operations/o1/signups/a2"),
        ("GET", "/signed-in"),
    ];

    #[tokio::test]
    async fn other_sites_and_phones_reach_none_of_it() {
        let fake = Fake::start().await;
        let app = App::new("sites");
        app.sign_in(&fake).await;
        let before = fake.script().seen.len();
        let (phone, _) = phone_and_desktop(&app.community);
        for (method, path) in ROUTES {
            let request = |headers: &[(&str, &str)]| {
                let mut request = Request::builder()
                    .method(method)
                    .uri(path)
                    .header(header::CONTENT_TYPE, "application/json");
                for (name, value) in headers {
                    request = request.header(*name, *value);
                }
                let body = r#"{"link":null,"everywhere":true,"uses":1,"days":1,
                    "rank":"member","role":"member","name":"x","permissions":[],"order":[],
                    "visible":true,"code":"x","id":"a2",
                    "key":"k1","title":"x","parts":[],"outcome":"cancelled"}"#;
                request.body(Body::from(body)).unwrap()
            };
            for headers in [
                &[("host", HOST), ("origin", "https://evil.example")][..],
                &[("host", HOST), ("origin", "null")],
                &[("host", "evil.example:4173")],
                &[
                    ("host", HOST),
                    ("sec-fetch-site", "cross-site"),
                    ("sec-fetch-dest", "image"),
                ],
                &[
                    ("host", HOST),
                    ("sec-fetch-site", "same-site"),
                    ("sec-fetch-dest", "iframe"),
                ],
            ] {
                let answer = app.router.clone().oneshot(request(headers)).await.unwrap();
                assert_eq!(
                    answer.status(),
                    StatusCode::FORBIDDEN,
                    "{method} {path} {headers:?}"
                );
            }
            if path != "/signed-in" {
                // Not even by leading the player's browser there.
                let headers = [
                    ("host", HOST),
                    ("sec-fetch-site", "cross-site"),
                    ("sec-fetch-dest", "document"),
                ];
                let answer = app.router.clone().oneshot(request(&headers)).await.unwrap();
                assert_eq!(answer.status(), StatusCode::FORBIDDEN, "{method} {path}");
            }
            let answer = phone
                .clone()
                .oneshot(request(&[("host", HOST)]))
                .await
                .unwrap();
            assert_eq!(answer.status(), StatusCode::NOT_FOUND, "{method} {path}");
            // A browser asks before another site's PUT or DELETE; nothing says yes.
            for origin in ["https://evil.example", "http://127.0.0.1:4173"] {
                let preflight = Request::options(path)
                    .header(header::HOST, HOST)
                    .header(header::ORIGIN, origin)
                    .header("access-control-request-method", method)
                    .body(Body::empty())
                    .unwrap();
                let answer = app.router.clone().oneshot(preflight).await.unwrap();
                assert!(!answer.status().is_success(), "{method} {path}");
                let allowed = answer.headers().keys();
                assert!(
                    allowed
                        .map(|name| name.as_str())
                        .all(|name| !name.starts_with("access-control-")),
                    "{method} {path}"
                );
            }
        }
        assert_eq!(fake.script().seen.len(), before);
        assert_eq!(app.status().await["state"], "signed_in");
    }

    #[tokio::test]
    async fn a_missing_or_wrong_invite_can_be_corrected() {
        let fake = Fake::start().await;
        let app = App::new("invite");
        let link = |link: String| json!({ "link": link });
        let use_invite = |body| app.act("POST", "/api/community/invite", body);
        let refused = app
            .refused("POST", "/api/community/invite", link(fake.invite()))
            .await;
        assert!(refused.contains("Start again"));

        let path = App::approve(&fake, app.begin(&fake, fake.address.clone().into()).await);
        assert_eq!(app.browser(&path).await.0, StatusCode::SEE_OTHER);
        assert!(app.browser("/signed-in").await.2.contains("One more step"));
        let waiting = app.status().await;
        assert_eq!(waiting["state"], "signed_out");
        assert_eq!(waiting["needs_invite"], true);
        assert!(waiting["message"].as_str().unwrap().contains("invite only"));

        let elsewhere = "https://other.example/invite/ABCDEFGHJKMN".to_owned();
        for (wrong, words) in [
            (elsewhere, "another server"),
            (fake.address.clone(), "without an invite"),
            ("nonsense nonsense".into(), "isn't an invite"),
        ] {
            let error = app
                .refused("POST", "/api/community/invite", link(wrong))
                .await;
            assert!(error.contains(words), "{error}");
        }
        assert_eq!(fake.seen("POST /v1/session"), 1);

        let wrong = format!("{}/invite/000000000000", fake.address);
        let status = use_invite(link(wrong)).await;
        assert_eq!(status["needs_invite"], true);
        assert!(status["message"].as_str().unwrap().contains("doesn't work"));
        // The server keeps the code, so an outage doesn't waste it either.
        fake.fault(Some(Fault::Status(502, "bad gateway")));
        assert_eq!(use_invite(link(fake.invite())).await["needs_invite"], true);
        fake.fault(None);
        let status = use_invite(link(INVITE.into())).await;
        assert_eq!(
            (&status["state"], &status["message"]),
            (&json!("signed_in"), &Value::Null)
        );
        assert_eq!(status["needs_invite"], false);
    }

    #[tokio::test]
    async fn an_address_that_is_not_a_community_is_explained_at_once() {
        let fake = Fake::start().await;
        let trap = Fake::start().await;
        let app = App::new("address");
        let sign_in = || {
            app.refused(
                "POST",
                "/api/community/sign-in",
                json!({"link": fake.address}),
            )
        };
        for (fault, words) in [
            (
                Fault::Status(404, "<h1>Not found</h1>"),
                "doesn't answer like",
            ),
            (Fault::Status(200, "{}"), "doesn't answer like"),
            (Fault::Status(200, "<html>"), "doesn't answer like"),
            (
                Fault::Status(503, "{\"error\":\"unavailable\"}"),
                "has a problem",
            ),
            (Fault::Redirect(trap.address.clone()), "another address"),
            (Fault::Huge, "doesn't answer like"),
            (Fault::Silent, "Could not reach"),
            (Fault::Endless, "Could not reach"),
        ] {
            fake.fault(Some(fault));
            let started = Instant::now();
            let error = sign_in().await;
            assert!(error.contains(words), "{error}");
            assert!(started.elapsed() < Duration::from_secs(4));
        }
        assert!(trap.script().seen.is_empty());
        fake.fault(None);
        fake.script().api = Some((2, 3));
        assert!(sign_in().await.contains("newer version"));
        fake.script().api = Some((0, 0));
        assert!(sign_in().await.contains("older than"));
        assert_eq!(app.status().await["state"], "off");
        assert!(!app.file.exists());
        let error = app.refused("POST", "/api/community/sign-in", json!({"link": null}));
        assert!(error.await.contains("Paste an invite"));
    }

    #[tokio::test]
    async fn only_the_server_itself_ends_a_sign_in() {
        let fake = Fake::start().await;
        let trap = Fake::start().await;
        let app = App::new("ends");
        app.sign_in(&fake).await;
        let refused = |code| match code {
            "update_required" => r#"{"error":"update_required","message":"x"}"#,
            "server_outdated" => r#"{"error":"server_outdated","message":"x"}"#,
            "rate_limited" => r#"{"error":"rate_limited","message":"x"}"#,
            _ => r#"{"error":"signed_out","message":"x"}"#,
        };
        for (fault, state) in [
            (Fault::Status(500, refused("signed_out")), "unreachable"),
            (Fault::Status(503, "busy"), "unreachable"),
            (
                Fault::Status(401, "<html>Log in to the proxy"),
                "unreachable",
            ),
            (Fault::Status(401, r#"{"error":"proxy"}"#), "unreachable"),
            (Fault::Status(403, refused("signed_out")), "unreachable"),
            (Fault::Status(200, "[]"), "unreachable"),
            (Fault::Redirect(trap.address.clone()), "unreachable"),
            (Fault::Huge, "unreachable"),
            (Fault::Silent, "unreachable"),
            (
                Fault::Status(426, refused("update_required")),
                "update_required",
            ),
            (
                Fault::Status(400, refused("server_outdated")),
                "server_outdated",
            ),
        ] {
            fake.fault(Some(fault));
            app.community.refresh().await;
            let status = app.status().await;
            assert_eq!(status["state"], state);
            assert_eq!(status["account"]["name"], "Mira");
            assert!(status["message"].is_string());
            assert!(app.keyring.entry().is_some());
        }
        assert!(trap.script().seen.is_empty(), "the key wasn't sent on");
        fake.fault(None);
        app.community.refresh().await;
        assert_eq!(app.status().await["state"], "signed_in");
        assert_eq!(app.status().await["message"], Value::Null);
        fake.fault(Some(Fault::Status(429, refused("rate_limited"))));
        app.community.refresh().await;
        assert_eq!(app.status().await["state"], "signed_in");

        fake.fault(None);
        fake.script().tokens.clear();
        app.community.refresh().await;
        let status = app.status().await;
        assert_eq!(status["state"], "signed_out");
        assert!(status["message"].as_str().unwrap().contains("has ended"));
        assert_eq!(app.keyring.entry(), None);
        assert!(!fs::read_to_string(&app.file).unwrap().contains("Mira"));
    }

    #[tokio::test]
    async fn a_server_that_comes_back_is_noticed() {
        let fake = Fake::start().await;
        let app = App::new("returns");
        app.community.start();
        app.sign_in(&fake).await;
        fake.fault(Some(Fault::Status(502, "")));
        let error = app
            .refused("GET", "/api/community/invites", Value::Null)
            .await;
        assert!(error.contains("has a problem"));
        assert_eq!(app.status().await["state"], "unreachable");
        sleep(Duration::from_millis(400)).await;
        let checks = fake.seen("GET /v1/me");
        assert!((1..=4).contains(&checks), "backs off: {checks}");
        fake.fault(None);
        app.until("signed_in").await;
    }

    #[tokio::test]
    async fn signing_out_works_without_the_server() {
        let words = [
            (false, "sign out everywhere"),
            (true, "other devices are still"),
        ];
        for (everywhere, words) in words {
            for fault in [
                Fault::Status(502, ""),
                Fault::Silent,
                Fault::Status(426, r#"{"error":"update_required"}"#),
            ] {
                let fake = Fake::start().await;
                let app = App::new("offline");
                app.sign_in(&fake).await;
                fake.fault(Some(fault));
                app.community.refresh().await;
                let body = json!({ "everywhere": everywhere });
                let status = app.act("POST", "/api/community/sign-out", body).await;
                assert_eq!(status["state"], "signed_out");
                let message = status["message"].as_str().unwrap();
                assert!(message.contains("couldn't be told") && message.contains(words));
                assert_eq!(app.keyring.entry(), None);
            }
        }
    }

    #[tokio::test]
    async fn without_a_keyring_the_sign_in_lasts_for_the_session() {
        let fake = Fake::start().await;
        let mut app = App::new("keyring");
        app.keyring.broken.store(true, Ordering::SeqCst);
        app.sign_in(&fake).await;
        assert_eq!(app.status().await["session_only"], true);
        assert!(!fs::read_to_string(&app.file).unwrap().contains("Mira"));
        app.restart();
        assert_eq!(app.status().await["state"], "signed_out");

        // Settings that can't be read are left alone, as is the keyring then.
        app.keyring.broken.store(false, Ordering::SeqCst);
        fs::write(&app.file, "{").unwrap();
        app.restart();
        assert_eq!(app.status().await["state"], "off");
        app.sign_in(&fake).await;
        assert_eq!(app.status().await["session_only"], true);
        assert_eq!(fs::read_to_string(&app.file).unwrap(), "{");
        assert_eq!(app.keyring.entry(), None);
    }

    #[tokio::test]
    async fn a_locked_keyring_at_the_start_costs_nothing_for_good() {
        let fake = Fake::start().await;
        let mut app = App::new("locked");
        app.sign_in(&fake).await;
        app.keyring.broken.store(true, Ordering::SeqCst);
        app.restart();
        app.community.start();
        let status = app.until("signed_out").await;
        assert!(
            status["message"]
                .as_str()
                .unwrap()
                .contains("system keyring")
        );
        app.keyring.broken.store(false, Ordering::SeqCst);
        app.restart();
        app.community.start();
        app.act("GET", "/api/community/invites", Value::Null).await;
        assert_eq!(app.status().await["state"], "signed_in");
    }

    #[tokio::test]
    async fn signing_out_does_not_wait_for_a_locked_keyring() {
        let fake = Fake::start().await;
        let mut app = App::new("prompt");
        app.sign_in(&fake).await;
        app.restart();
        let entry = app.keyring.entry.clone();
        let (answer_prompt, prompt) = std::sync::mpsc::channel::<()>();
        let vault = Vault::new(move |operation| match operation {
            Operation::Load => {
                let _ = prompt.recv();
                Ok(entry.lock().unwrap().clone())
            }
            Operation::Save(_) => Err(()),
            Operation::Delete => {
                *entry.lock().unwrap() = None;
                Ok(None)
            }
        });
        let settings = Some(app.file.clone());
        let community = Community::with(4173, settings, vault, Duration::from_secs(2));
        community.start();
        community.sign_out(false).await;
        let status = community.status();
        assert_eq!(status.state, "signed_out");
        assert!(status.message.unwrap().contains("couldn't be told"));
        assert!(!fs::read_to_string(&app.file).unwrap().contains("Mira"));
        // The late answer neither signs in again nor keeps the entry.
        answer_prompt.send(()).unwrap();
        while app.keyring.entry().is_some() {
            sleep(Duration::from_millis(5)).await;
        }
        sleep(Duration::from_millis(50)).await;
        assert_eq!(community.status().state, "signed_out");
        assert_eq!(fake.seen("GET /v1/me"), 0);
    }

    #[tokio::test]
    async fn a_key_is_never_sent_to_another_address() {
        let fake = Fake::start().await;
        let other = Fake::start().await;
        let mut app = App::new("bound");
        app.sign_in(&fake).await;
        let settings = fs::read_to_string(&app.file).unwrap();
        fs::write(&app.file, settings.replace(&fake.address, &other.address)).unwrap();
        app.restart();
        app.community.start();
        let status = app.until("signed_out").await;
        assert!(status["message"].as_str().unwrap().contains("missing"));
        assert!(other.script().seen.is_empty());

        // And a mix-up inside the companion is caught too.
        let address = Address::parse(&other.address).unwrap().0;
        let key = Key::new(Address::parse(&fake.address).unwrap().0, &"k".repeat(43));
        let asked = app
            .community
            .ask(&address, Method::GET, "/v1/me", key.as_ref(), None);
        assert!(asked.await.is_err());
        assert!(other.script().seen.is_empty());
    }

    #[tokio::test]
    async fn the_keyring_is_left_alone_until_someone_signs_in() {
        let mut app = App::new("unused");
        for settings in [
            r#"{"auto_update": false}"#,
            r#"{"community": {"address": "https://org.example", "name": "Org", "account": null}}"#,
            r#"{"community": {"address": "http://org.example", "name": "Org", "account": {"id": "a", "name": "b", "role": "member"}}}"#,
        ] {
            fs::write(&app.file, settings).unwrap();
            app.restart();
            app.community.start();
            sleep(Duration::from_millis(20)).await;
            app.status().await;
            assert_eq!(app.keyring.uses.load(Ordering::SeqCst), 0);
            assert_eq!(fs::read_to_string(&app.file).unwrap(), settings);
        }
    }

    #[tokio::test]
    async fn a_key_that_arrives_after_cancelling_is_given_back() {
        let fake = Fake::start().await;
        let app = App::new("late");
        let path = App::approve(&fake, app.begin(&fake, fake.invite().into()).await);
        let hold = Arc::new(Notify::new());
        fake.script().hold = Some(hold.clone());
        let cancel = async {
            while fake.seen("POST /v1/session") == 0 {
                sleep(Duration::from_millis(5)).await;
            }
            fake.script().hold = None;
            app.act("POST", "/api/community/cancel", json!({})).await;
            hold.notify_one();
        };
        tokio::join!(app.browser(&path), cancel);
        let given_back = async {
            while fake.seen("DELETE /v1/session secret-token") == 0 {
                sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(Duration::from_secs(5), given_back).await.unwrap();
        assert_eq!(app.status().await["state"], "signed_out");
        assert_eq!(app.keyring.uses.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn the_owner_s_requests_are_passed_on() {
        let fake = Fake::start().await;
        let app = App::new("owner");
        let signed_out = app
            .refused("GET", "/api/community/invites", Value::Null)
            .await;
        assert!(signed_out.contains("Sign in"));
        app.sign_in(&fake).await;
        let list = app.act("GET", "/api/community/invites", Value::Null).await;
        assert_eq!(list["invites"][0]["link"], fake.invite());
        let new = json!({"uses": 5, "days": 7});
        let made = app.act("POST", "/api/community/invites", new.clone()).await;
        assert_eq!(made["asked"], new);
        let removed = app.act("GET", "/api/community/blocked", Value::Null).await;
        assert_eq!(removed["blocked"][0]["name"], "Bo");
        for path in [
            "/api/community/invites/i1",
            "/api/community/accounts/a2",
            "/api/community/blocked/b1",
        ] {
            let (status, _) = app.send("DELETE", path, Value::Null).await;
            assert_eq!(status, StatusCode::NO_CONTENT);
        }
        let before = fake.script().seen.len();
        for id in ["..%2Fme", "a%3Fb", "%2e%2e"] {
            let path = format!("/api/community/invites/{id}");
            app.refused("DELETE", &path, Value::Null).await;
        }
        assert_eq!(fake.script().seen.len(), before);
        let refused = app.refused("DELETE", "/api/community/accounts/a1", Value::Null);
        assert_eq!(refused.await, "You can't do that.");
        assert_eq!(app.status().await["state"], "signed_in");
        // An answer that repeats the key is dropped as a whole; `send` checks.
        app.refused("GET", "/api/community/accounts", Value::Null)
            .await;

        let gone = app
            .act("DELETE", "/api/community/account", Value::Null)
            .await;
        assert_eq!(
            (&gone["state"], &gone["account"]),
            (&json!("signed_out"), &Value::Null)
        );
        assert_eq!(app.keyring.entry(), None);
    }

    /// Let the time pass after which the server may be asked again.
    async fn later(app: &App) {
        *app.community.0.asked.lock().await = Instant::now().checked_sub(REFRESH_EVERY);
    }

    async fn refresh(app: &App) -> Value {
        app.act("POST", "/api/community/refresh", json!({})).await
    }

    #[tokio::test]
    async fn a_server_without_ranks_and_one_with_them() {
        let fake = Fake::start().await;
        let mut app = App::new("ranks");
        app.sign_in(&fake).await;
        let status = refresh(&app).await;
        assert_eq!(status["account"]["rank"], Value::Null);
        assert_eq!(status["account"]["permissions"], Value::Null);

        // The community updates its server.
        fake.script().account = Some(member());
        later(&app).await;
        let expected = json!({"id": "a1", "name": "Mira", "role": "member",
            "rank": "Officer", "permissions": ["invite", "view_log"]});
        assert_eq!(refresh(&app).await["account"], expected);
        app.restart();
        assert_eq!(app.status().await["account"], expected);

        // No permissions is not the same as not knowing about them.
        fake.script().account = Some(json!({"id": "a1", "name": "Mira", "role": "member",
            "rank": {"id": "member", "name": "\u{202e}"}, "permissions": []}));
        app.community.start();
        let asked = async {
            while app.status().await["account"]["permissions"] != json!([]) {
                sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(Duration::from_secs(5), asked).await.unwrap();
        assert_eq!(app.status().await["account"]["rank"], Value::Null);
    }

    #[tokio::test]
    async fn asking_again_has_limits() {
        let fake = Fake::start().await;
        let app = App::new("refresh");
        assert_eq!(refresh(&app).await["state"], "off");

        // A sign-in in progress is left alone.
        let begun = app.begin(&fake, fake.invite().into()).await;
        let seen = fake.script().seen.len();
        assert_eq!(refresh(&app).await["state"], "signing_in");
        assert_eq!(fake.script().seen.len(), seen);
        app.browser(&App::approve(&fake, begun)).await;
        assert_eq!(app.status().await["state"], "signed_in");

        let asked = || fake.seen("GET /v1/me");
        assert_eq!(asked(), 0);
        refresh(&app).await;
        assert_eq!(asked(), 1);
        fake.script().account = Some(member());
        assert_eq!(refresh(&app).await["account"]["role"], "owner");
        assert_eq!(asked(), 1, "not again so soon");
        later(&app).await;
        assert_eq!(refresh(&app).await["account"]["role"], "member");
        assert_eq!(asked(), 2);

        // The server asks for a rest, which even a later request gives it.
        fake.fault(Some(Fault::Busy(60)));
        later(&app).await;
        assert_eq!(refresh(&app).await["state"], "signed_in");
        assert_eq!(asked(), 3);
        fake.fault(None);
        later(&app).await;
        refresh(&app).await;
        let wait = app.community.refresh().await.unwrap();
        assert!(wait > Duration::from_secs(50));
        assert_eq!(asked(), 3);
        app.community.state().session.as_mut().unwrap().quiet_until = Some(Instant::now());
        refresh(&app).await;
        assert_eq!(asked(), 4);

        // What was refused for something else has limits of its own, such as so
        // many removals a day, and says nothing about this.
        fake.fault(Some(Fault::Busy(900)));
        for (method, path) in [
            ("GET", "/api/community/ranks"),
            ("DELETE", "/api/community/accounts/a2"),
        ] {
            app.refused(method, path, Value::Null).await;
        }
        fake.fault(None);
        later(&app).await;
        refresh(&app).await;
        assert_eq!(asked(), 5);

        later(&app).await;
        fake.script().tokens.clear();
        let status = refresh(&app).await;
        assert_eq!(status["state"], "signed_out");
        assert!(status["message"].as_str().unwrap().contains("has ended"));
    }

    #[tokio::test]
    async fn ranks_and_the_log_are_passed_on() {
        let fake = Fake::start().await;
        let app = App::new("orgs");
        for path in ["/api/community/ranks", "/api/community/log"] {
            let error = app.refused("GET", path, Value::Null).await;
            assert!(error.contains("Sign in"));
        }
        app.sign_in(&fake).await;
        let sent = || fake.script().sent.last().cloned().unwrap();
        let as_sent = |line: &str, body: Value| (line.to_owned(), body);

        let ranks = app.act("GET", "/api/community/ranks", Value::Null).await;
        assert_eq!(ranks["ranks"][0]["id"], "member");
        let mut rank = json!({"name": "Scout", "permissions": ["invite"]});
        let made = app.act("POST", "/api/community/ranks", rank.clone()).await;
        assert_eq!(made["asked"], rank);
        // What the rank may do that this app doesn't know stays as it is.
        let path = "/api/community/ranks/r1";
        let saved = app.act("PUT", path, rank.clone()).await;
        rank["knows"] = json!([
            "invite",
            "remove_members",
            "assign_ranks",
            "view_log",
            "manage_hauls",
            "manage_operations"
        ]);
        assert_eq!(saved["asked"], rank);
        for (method, path, body, line) in [
            (
                "PUT",
                "/api/community/ranks",
                json!({"order": ["r1", "officer"]}),
                "PUT /v1/ranks",
            ),
            (
                "DELETE",
                "/api/community/ranks/r1",
                Value::Null,
                "DELETE /v1/ranks/r1",
            ),
            (
                "PUT",
                "/api/community/accounts/a2/rank",
                json!({"rank": "officer"}),
                "PUT /v1/accounts/a2/rank",
            ),
            (
                "PUT",
                "/api/community/accounts/a2/role",
                json!({"role": "owner"}),
                "PUT /v1/accounts/a2/role",
            ),
        ] {
            let (status, _) = app.send(method, path, body.clone()).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{path}");
            assert_eq!(sent(), as_sent(line, body));
        }
        assert_eq!(fake.seen("GET /v1/me"), 0, "nothing of ours changed");

        let newest = app.act("GET", "/api/community/log", Value::Null).await;
        assert_eq!(newest["more"], true);
        let empty = app
            .act("GET", "/api/community/log?before=", Value::Null)
            .await;
        assert_eq!(empty["more"], true);
        let older = app
            .act("GET", "/api/community/log?before=41", Value::Null)
            .await;
        assert_eq!(older["more"], false);

        // Stepping down: the answer comes once we know what we are now.
        let body = json!({"role": "member"});
        let (status, _) = app
            .send("PUT", "/api/community/accounts/a1/role", body)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(fake.seen("GET /v1/me"), 1);
        let account = app.status().await["account"].clone();
        assert_eq!(account["role"], "member");
        assert_eq!(account["rank"], "Officer");

        // The server's refusal reaches the page.
        let body = json!({"rank": "officer"});
        let refused = app.refused("PUT", "/api/community/accounts/a1/rank", body);
        assert_eq!(refused.await, "You can't do that.");
    }

    #[tokio::test]
    async fn wrong_ids_and_oversized_requests_go_nowhere() {
        let fake = Fake::start().await;
        let app = App::new("wrong");
        app.sign_in(&fake).await;
        let before = fake.script().seen.len();
        let rank = json!({"name": "Scout", "permissions": []});
        for id in ["..%2Fme", "a%3Fb", "%2e%2e", &"a".repeat(65)] {
            for (method, path, body) in [
                (
                    "PUT",
                    format!("accounts/{id}/rank"),
                    json!({"rank": "officer"}),
                ),
                (
                    "PUT",
                    format!("accounts/{id}/role"),
                    json!({"role": "owner"}),
                ),
                ("PUT", format!("ranks/{id}"), rank.clone()),
                ("DELETE", format!("ranks/{id}"), Value::Null),
            ] {
                app.refused(method, &format!("/api/community/{path}"), body)
                    .await;
            }
        }
        for id in ["", "../me", "a?b", "a/b"] {
            let body = json!({ "rank": id });
            app.refused("PUT", "/api/community/accounts/a2/rank", body)
                .await;
            let body = json!({"order": ["officer", id]});
            app.refused("PUT", "/api/community/ranks", body).await;
        }
        for (method, path, body) in [
            (
                "POST",
                "ranks",
                json!({"name": "x".repeat(NAME_LIMIT + 1), "permissions": []}),
            ),
            (
                "PUT",
                "ranks/r1",
                json!({"name": "x", "permissions": vec!["invite"; LIST_LIMIT + 1]}),
            ),
            ("PUT", "ranks", json!({"order": vec!["a"; LIST_LIMIT + 1]})),
        ] {
            app.refused(method, &format!("/api/community/{path}"), body)
                .await;
        }
        for before in ["x", "-1", "1.5", "1%26x%3D2", "1&before=2"] {
            let path = format!("/api/community/log?before={before}");
            app.refused("GET", &path, Value::Null).await;
        }
        // Not the shapes these take.
        for (method, path, body) in [
            ("PUT", "accounts/a2/role", json!({"role": "captain"})),
            ("PUT", "accounts/a2/rank", json!({"rank": 1})),
            ("POST", "ranks", json!({"name": "x"})),
            ("PUT", "ranks", json!({"order": "officer"})),
            (
                "POST",
                "ranks",
                json!({"name": "x".repeat(20_000), "permissions": []}),
            ),
        ] {
            let path = format!("/api/community/{path}");
            let (status, _) = app.send(method, &path, body).await;
            assert!(status.is_client_error(), "{path}: {status}");
        }
        assert_eq!(fake.script().seen.len(), before);
    }

    #[tokio::test]
    async fn an_account_is_only_gone_when_the_server_says_so() {
        let fake = Fake::start().await;
        let app = App::new("account");
        app.sign_in(&fake).await;
        fake.fault(Some(Fault::Status(
            403,
            r#"{"error":"not_allowed","message":"Remove the other members first."}"#,
        )));
        let error = app
            .refused("DELETE", "/api/community/account", Value::Null)
            .await;
        assert_eq!(error, "Remove the other members first.");
        fake.fault(Some(Fault::Status(502, "")));
        app.refused("DELETE", "/api/community/account", Value::Null)
            .await;
        assert_eq!(app.status().await["account"]["name"], "Mira");
        assert!(app.keyring.entry().is_some());
    }
}
