//! The routes. The app talks JSON to most of them; the player's browser opens
//! the sign-in and invite addresses and gets small pages from those.

use std::{
    sync::{Arc, LazyLock, Once},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension, Json, Router,
    extract::{
        DefaultBodyLimit, FromRequest, Path, Query, Request, State, rejection::QueryRejection,
    },
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{delete, get, post},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::time::timeout;

use crate::{
    config::Config,
    limits::{Crowding, Limiter, Rate, Shared},
    pending::{Attempt, FIRST_USE, Kept, PATIENCE, Pending, Ticket},
    problem::Problem,
    secrets::{self, Hash},
    serve::Peer,
    store::{Account, Database, Invite, Member, Role, Store},
    text,
};

/// The versions of this API that the server understands.
const API_MIN: u32 = 1;
const API_MAX: u32 = 1;

const RELEASES: &str = "https://github.com/Neqael1/star-map-companion/releases/latest";
const COOKIE: &str = "__Host-star-map-sign-in";
const DEVICE_LIMIT: usize = 40;
const BODY_LIMIT: usize = 16 * 1024;
const REQUEST_TIME: Duration = Duration::from_secs(20);
/// For what the app sends, which always fits in a packet or two.
const BODY_TIME: Duration = Duration::from_secs(5);
/// Requests at once from a client, and from an IPv6 /48. Far fewer than there
/// are connections, so that nobody can take them all.
const AT_ONCE_CLIENT: usize = 8;
const AT_ONCE_NETWORK: usize = 32;

/// A sign-in takes three requests, and one more for each wrong invite.
const SIGN_IN_CLIENT: Rate = Rate {
    burst: 20.0,
    per_second: 1.0 / 3.0,
};
const SIGN_IN_NETWORK: Rate = Rate {
    burst: 40.0,
    per_second: 2.0 / 3.0,
};
const OTHER_CLIENT: Rate = Rate {
    burst: 120.0,
    per_second: 2.0,
};
const OTHER_NETWORK: Rate = Rate {
    burst: 480.0,
    per_second: 8.0,
};
/// Discord limits how often this server may ask it who somebody is.
const DISCORD: Rate = Rate {
    burst: 60.0,
    per_second: 2.0,
};

pub struct App {
    config: Config,
    store: Store,
    attempts: Pending<Attempt>,
    tickets: Pending<Ticket>,
    sign_in_limit: Limiter,
    other_limit: Limiter,
    discord_limit: Shared,
    crowding: Crowding,
    told_no_client: Once,
    told_overlooked: Once,
    /// How far a test has moved the clock.
    #[cfg(test)]
    pub skipped: std::sync::atomic::AtomicU64,
}

impl App {
    pub fn new(config: Config, database: Database) -> Self {
        Self {
            config,
            store: Store::new(database),
            attempts: Pending::new(),
            tickets: Pending::new(),
            sign_in_limit: Limiter::new(SIGN_IN_CLIENT, SIGN_IN_NETWORK),
            other_limit: Limiter::new(OTHER_CLIENT, OTHER_NETWORK),
            discord_limit: Shared::new(DISCORD),
            crowding: Crowding::new(AT_ONCE_CLIENT, AT_ONCE_NETWORK),
            told_no_client: Once::new(),
            told_overlooked: Once::new(),
            #[cfg(test)]
            skipped: 0.into(),
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Forget who isn't signing in any more, and from where requests came.
    pub fn tidy(&self) {
        let now = self.now();
        self.attempts.tidy(now);
        self.tickets.tidy(now);
        for limit in [&self.sign_in_limit, &self.other_limit] {
            limit.tidy(Instant::now());
        }
    }

    fn now(&self) -> u64 {
        let now = unix_time();
        #[cfg(test)]
        let now = now + self.skipped.load(std::sync::atomic::Ordering::Relaxed);
        now
    }

    /// Do `work` for the account the request is signed in to.
    async fn signed_in<T: Send + 'static>(
        &self,
        headers: &HeaderMap,
        work: impl FnOnce(&mut Database, Account, Hash) -> Result<T, Problem> + Send + 'static,
    ) -> Result<T, Problem> {
        let token = token(headers).ok_or(Problem::SignedOut)?;
        let now = self.now();
        self.store
            .run(move |database| {
                let account = database.session(&token, now)?;
                work(database, account, token)
            })
            .await
    }

    /// Do `work` if the request comes from an owner.
    async fn as_owner<T: Send + 'static>(
        &self,
        headers: &HeaderMap,
        work: impl FnOnce(&mut Database, Account) -> Result<T, Problem> + Send + 'static,
    ) -> Result<T, Problem> {
        self.signed_in(headers, |database, account, _| {
            if account.role != Role::Owner {
                return Err(Problem::NotAllowed(
                    "Only an owner of this community can do that.",
                ));
            }
            work(database, account)
        })
        .await
    }
}

pub fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn token(headers: &HeaderMap) -> Option<Hash> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    let usable = scheme.eq_ignore_ascii_case("bearer") && secrets::is_well_formed(token);
    usable.then(|| secrets::hash(token))
}

pub fn router(app: Arc<App>) -> Router {
    let api = Router::new()
        .route("/v1/session", post(finish_sign_in).delete(sign_out))
        .route("/v1/sessions", delete(sign_out_everywhere))
        .route("/v1/me", get(me).delete(delete_me))
        .route("/v1/invites", get(invites).post(create_invite))
        .route("/v1/invites/{id}", delete(delete_invite))
        .route("/v1/accounts", get(accounts))
        .route("/v1/accounts/{id}", delete(remove_account))
        .route("/v1/blocked", get(blocked))
        .route("/v1/blocked/{id}", delete(unblock))
        .route_layer(middleware::from_fn(check_version));
    Router::new()
        .route("/healthz", get(health))
        .route("/v1/status", get(status))
        .route("/invite/{code}", get(invite_page))
        .route("/v1/sign-in", get(start_sign_in))
        .route("/v1/discord/callback", get(back_from_discord))
        .merge(api)
        .fallback(async || Problem::NotFound)
        .method_not_allowed_fallback(async || Problem::NotFound)
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

/// Around every request: how often, how long, and what browsers may do with
/// the answer.
async fn guard(
    State(app): State<Arc<App>>,
    Extension(Peer(peer)): Extension<Peer>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    let for_browser =
        matches!(path, "/v1/sign-in" | "/v1/discord/callback") || path.starts_with("/invite/");
    let signing_in = matches!(path, "/v1/sign-in" | "/v1/discord/callback")
        || path == "/v1/session" && request.method() == Method::POST;
    let client = app.config.proxies.client(peer, request.headers());
    if app.config.proxies.is_overlooked(peer, request.headers()) {
        // The one address that is ever logged, and it is never a player's.
        app.told_overlooked.call_once(|| {
            let peer = peer.to_canonical();
            eprintln!(
                "Requests come from {peer} for others, but it isn't in TRUSTED_PROXIES, so they \
                 all count as one player's. If that is your reverse proxy, add {peer}."
            );
        });
    }
    if client.is_none() && path != "/healthz" {
        app.told_no_client.call_once(|| {
            eprintln!(
                "The reverse proxy doesn't say whom it is asking for, so all players share one \
                 limit on requests. Let it pass X-Forwarded-For."
            );
        });
    }
    let limiter = if signing_in {
        &app.sign_in_limit
    } else {
        &app.other_limit
    };
    let client = client.unwrap_or(peer);
    // Docker's own check must not fail because others ask too much.
    let allowed = if path == "/healthz" && client.is_loopback() {
        Ok(None)
    } else {
        limiter.check(client, Instant::now()).and_then(|()| {
            // Kept until the answer is there.
            app.crowding.enter(client).map(Some).ok_or(1)
        })
    };
    let answer = match &allowed {
        Ok(_) => timeout(REQUEST_TIME, next.run(request))
            .await
            .map_err(|_| Problem::Unavailable),
        Err(seconds) => Err(Problem::RateLimited(*seconds)),
    };
    let mut response = match answer {
        Ok(response) => response,
        Err(problem) if for_browser => problem_page(problem),
        Err(problem) => problem.into_response(),
    };
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CONTENT_SECURITY_POLICY, CONTENT_POLICY.as_str()),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

async fn check_version(request: Request, next: Next) -> Result<Response, Problem> {
    let version = request.headers().get("x-star-map-api");
    let version: u32 = version
        .and_then(|version| version.to_str().ok()?.parse().ok())
        .ok_or(Problem::BadRequest(
            "This address is for the Star Map Companion app.",
        ))?;
    match version {
        ..API_MIN => Err(Problem::UpdateRequired),
        API_MIN..=API_MAX => Ok(next.run(request).await),
        _ => Err(Problem::ServerOutdated),
    }
}

// Pages

const STYLE: &str = include_str!("page.css");

/// Nothing but our own style, named by its hash.
static CONTENT_POLICY: LazyLock<String> = LazyLock::new(|| {
    // The same hash as a PKCE challenge, in the other alphabet for base64.
    let style = secrets::challenge(STYLE)
        .replace('-', "+")
        .replace('_', "/");
    format!(
        "default-src 'none'; style-src 'sha256-{style}='; base-uri 'none'; form-action 'none'; \
         frame-ancestors 'none'"
    )
});

/// `body` is HTML; the title is not.
fn page(title: &str, body: &str) -> Html<String> {
    Html(
        include_str!("page.html")
            .replace("{style}", STYLE)
            .replace("{body}", body)
            .replace("{title}", &text::escape(title)),
    )
}

fn problem_page(problem: Problem) -> Response {
    let (_, _, message) = problem.describe();
    let body = format!("<p>{}</p>", text::escape(message));
    problem.answer(page("That didn't work", &body))
}

async fn invite_page(State(app): State<Arc<App>>) -> Html<String> {
    page(
        &format!("You're invited to {}", app.config.name),
        &format!(
            "<ol>\
             <li>Open <strong>Star Map Companion</strong> on your computer.</li>\
             <li>Choose <strong>Community</strong>.</li>\
             <li>Paste the address of this page there.</li>\
             </ol>\
             <p>Don't have the app yet? <a href=\"{RELEASES}\">Download it from GitHub</a>.</p>"
        ),
    )
}

async fn health(State(app): State<Arc<App>>) -> Result<&'static str, Problem> {
    app.store.run(|database| database.check()).await?;
    Ok("ok")
}

async fn status(State(app): State<Arc<App>>) -> Json<Value> {
    Json(json!({
        "name": app.config.name,
        "version": env!("CARGO_PKG_VERSION"),
        "api": { "min": API_MIN, "max": API_MAX },
    }))
}

// Signing in

#[derive(Deserialize)]
struct Start {
    port: u16,
    state: String,
    challenge: String,
}

async fn start_sign_in(
    State(app): State<Arc<App>>,
    start: Result<Query<Start>, QueryRejection>,
) -> Response {
    let start = start.ok().map(|Query(start)| start).filter(|start| {
        start.port >= 1024
            && secrets::is_well_formed(&start.state)
            && secrets::is_well_formed(&start.challenge)
    });
    let Some(start) = start else {
        return problem_page(Problem::BadRequest(
            "This sign-in address is incomplete. Start again in Star Map Companion.",
        ));
    };
    let (browser, state, verifier) = (secrets::secret(), secrets::secret(), secrets::secret());
    let url = app
        .config
        .discord
        .authorize_url(&state, &secrets::challenge(&verifier));
    let now = app.now();
    let attempt = Attempt {
        browser: secrets::hash(&browser),
        port: start.port,
        state: start.state,
        challenge: start.challenge,
        verifier,
    };
    let attempt = Kept {
        made: now,
        lasts: PATIENCE,
        item: attempt,
    };
    if !app.attempts.keep(&state, now, attempt) {
        return problem_page(Problem::Unavailable);
    }
    (set_cookie(&browser, 600), Redirect::to(&url)).into_response()
}

fn set_cookie(value: &str, seconds: u32) -> [(header::HeaderName, String); 1] {
    let cookie =
        format!("{COOKIE}={value}; Path=/; Max-Age={seconds}; HttpOnly; Secure; SameSite=Lax");
    [(header::SET_COOKIE, cookie)]
}

fn cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|cookies| cookies.to_str().ok())
        .flat_map(|cookies| cookies.split(';'))
        .find_map(|cookie| cookie.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

#[derive(Deserialize)]
struct Back {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

async fn back_from_discord(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    back: Result<Query<Back>, QueryRejection>,
) -> Response {
    let attempt = back.ok().and_then(|Query(back)| {
        let browser = secrets::hash(cookie(&headers)?);
        let is_theirs = |attempt: &Attempt| attempt.browser == browser;
        let attempt = app
            .attempts
            .take(back.state.as_deref()?, app.now(), is_theirs)?;
        Some((attempt.item, back.code, back.error))
    });
    let Some((attempt, code, error)) = attempt else {
        // Without the attempt there is no telling where the app listens.
        return problem_page(Problem::CodeInvalid);
    };
    let outcome = match (code, error) {
        // Only counted here, so that nobody can use this up for others without
        // going through a whole sign-in each time.
        (Some(_), None) if app.discord_limit.check(Instant::now()).is_err() => {
            eprintln!("A sign-in failed. Too many players are signing in at once.");
            "error=failed".into()
        }
        (Some(code), None) => {
            // On a task of its own, so that a player who closes the browser
            // doesn't keep us from giving the access back to Discord.
            let discord = app.config.discord.clone();
            let identified =
                tokio::spawn(async move { discord.identify(&code, &attempt.verifier).await });
            match identified.await {
                Ok(Ok(player)) => {
                    let (code, now) = (secrets::secret(), app.now());
                    let ticket = Kept {
                        made: now,
                        lasts: FIRST_USE,
                        item: Ticket {
                            player,
                            challenge: attempt.challenge,
                        },
                    };
                    let kept = app.tickets.keep(&code, now, ticket);
                    if kept {
                        format!("code={code}")
                    } else {
                        "error=failed".into()
                    }
                }
                Ok(Err(problem)) => {
                    eprintln!("A sign-in failed. {problem}");
                    "error=failed".into()
                }
                Err(_) => "error=failed".into(),
            }
        }
        (_, Some(error)) if error == "access_denied" => "error=cancelled".into(),
        _ => "error=failed".to_owned(),
    };
    // The app compares `iss` with the server it wanted to sign in to. Otherwise
    // a hostile server could send the browser here instead and have the app
    // hand it this code and the verifier that goes with it.
    let issuer = [("iss", &app.config.public_url)];
    let issuer = serde_urlencoded::to_string(issuer).expect("text always fits in a form");
    // Always this computer, whatever the request said. The state was checked to
    // need no escaping.
    let url = format!(
        "http://127.0.0.1:{}/signed-in?{outcome}&state={}&{issuer}",
        attempt.port, attempt.state
    );
    (set_cookie("", 0), Redirect::to(&url)).into_response()
}

#[derive(Deserialize)]
struct Finish {
    code: String,
    verifier: String,
    invite: Option<String>,
    #[serde(default)]
    device: String,
}

#[derive(Serialize)]
struct Session {
    token: String,
    account: Account,
}

/// Read what the app sent. Check first whatever can be checked without it:
/// until it is all there, the request takes up a connection.
async fn body<T: DeserializeOwned>(request: Request) -> Result<T, Problem> {
    let Json(body) = timeout(BODY_TIME, Json::from_request(request, &()))
        .await
        .map_err(|_| Problem::BadRequest("The rest of this request didn't arrive in time."))?
        .map_err(|_| Problem::BadRequest("The server didn't understand this request."))?;
    Ok(body)
}

async fn finish_sign_in(
    State(app): State<Arc<App>>,
    request: Request,
) -> Result<Json<Session>, Problem> {
    let finish: Finish = body(request).await?;
    let now = app.now();
    // Taking the ticket out keeps a second request from using it meanwhile.
    let mut ticket = app
        .tickets
        .take(&finish.code, now, |_| true)
        .ok_or(Problem::CodeInvalid)?;
    if secrets::challenge(&finish.verifier) != ticket.item.challenge {
        return Err(Problem::CodeInvalid);
    }
    let player = ticket.item.player.clone();
    let device = text::clean(&finish.device, DEVICE_LIMIT);
    let invite = finish.invite.filter(|invite| !invite.trim().is_empty());
    let signed_in = app
        .store
        .run(move |database| database.sign_in(&player, invite.as_deref(), &device, now))
        .await;
    let needs_invite = matches!(
        signed_in,
        Err(Problem::InviteRequired | Problem::InviteInvalid)
    );
    if needs_invite {
        // Whoever has the verifier is no thief, but may have to ask for an invite.
        ticket.lasts = PATIENCE;
    }
    if needs_invite || matches!(signed_in, Err(Problem::Unavailable)) {
        // Nothing happened yet, so the app may try again with the same code.
        app.tickets.keep(&finish.code, now, ticket);
    }
    let (token, account) = signed_in?;
    Ok(Json(Session { token, account }))
}

// For signed-in players

async fn me(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Account>, Problem> {
    app.signed_in(&headers, |_, account, _| Ok(Json(account)))
        .await
}

async fn sign_out(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<StatusCode, Problem> {
    app.signed_in(&headers, |database, _, token| database.sign_out(&token))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn sign_out_everywhere(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<StatusCode, Problem> {
    app.signed_in(&headers, |database, account, _| {
        database.sign_out_everywhere(&account.id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_me(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<StatusCode, Problem> {
    app.signed_in(&headers, |database, account, _| {
        database.delete_own_account(&account)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// For owners

fn describe(app: &App, invite: &Invite) -> Value {
    json!({
        "id": invite.id,
        "link": invite_link(&app.config.public_url, invite),
        "uses_left": invite.uses_left,
        "expires_at": invite.expires_at,
    })
}

pub fn invite_link(public_url: &str, invite: &Invite) -> String {
    format!("{public_url}/invite/{}", invite.code)
}

async fn invites(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>, Problem> {
    let now = app.now();
    let invites = app
        .as_owner(&headers, move |database, _| database.invites(now))
        .await?;
    let invites: Vec<_> = invites
        .iter()
        .map(|invite| describe(&app, invite))
        .collect();
    Ok(Json(json!({ "invites": invites })))
}

#[derive(Deserialize)]
struct NewInvite {
    uses: u32,
    days: u32,
}

async fn create_invite(
    State(app): State<Arc<App>>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    app.as_owner(&headers, |_, _| Ok(())).await?;
    let NewInvite { uses, days } = body(request).await?;
    if !(1..=50).contains(&uses) || !(1..=30).contains(&days) {
        return Err(Problem::BadRequest(
            "An invite works for 1 to 50 people and for 1 to 30 days.",
        ));
    }
    let now = app.now();
    // Checks the session again, which may have ended meanwhile.
    let invite = app
        .as_owner(&headers, move |database, owner| {
            database.invite(&owner.id, uses, days, now)
        })
        .await?;
    Ok(Json(describe(&app, &invite)))
}

async fn delete_invite(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, Problem> {
    app.as_owner(&headers, move |database, _| database.delete_invite(&id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn accounts(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>, Problem> {
    let accounts: Vec<Member> = app
        .as_owner(&headers, |database, _| database.accounts())
        .await?;
    Ok(Json(json!({ "accounts": accounts })))
}

async fn remove_account(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, Problem> {
    let now = app.now();
    app.as_owner(&headers, move |database, owner| {
        if owner.id == id {
            return Err(Problem::NotAllowed(
                "You can't remove yourself. You can delete your account instead.",
            ));
        }
        database.remove_account(&id, now)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn blocked(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>, Problem> {
    let blocked = app
        .as_owner(&headers, |database, _| database.blocked())
        .await?;
    Ok(Json(json!({ "blocked": blocked })))
}

async fn unblock(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, Problem> {
    app.as_owner(&headers, move |database, _| database.unblock(&id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
#[path = "web_tests.rs"]
mod tests;
