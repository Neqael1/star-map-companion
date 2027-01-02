//! The routes. The app and the page for browsers talk JSON to most of them. A
//! player's browser opens the sign-in and invite addresses.

mod feedback;
mod hauls;
mod operations;
mod private;

use std::{
    net::IpAddr,
    sync::{Arc, LazyLock, Once},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{
        DefaultBodyLimit, FromRequest, FromRequestParts, Path, Query, Request, State,
        rejection::QueryRejection,
    },
    http::{HeaderMap, HeaderValue, Method, StatusCode, header, request::Parts},
    middleware::{self, Next},
    response::{AppendHeaders, Html, IntoResponse, Redirect, Response},
    routing::{delete, get, post, put},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::time::timeout;

use crate::{
    caller::{ATTEMPT_COOKIE, Caller, KNOWN_COOKIE, Known, Portal, WEB_COOKIE, cookie, set_cookie},
    config::Config,
    feedback::Feedback,
    guesses::{Guesser, Guesses},
    limits::{Crowding, Limiter, Rate, Shared, client_key},
    live,
    passwords::Hashing,
    pending::{Attempt, FIRST_USE, Goal, Kept, PATIENCE, Pending, Ticket},
    portal,
    problem::Problem,
    secrets::{self, Hash},
    serve::Peer,
    store::{
        Account, DAY, Database, Entrant, Invite, KNOWN_DAYS, Member, Page, Permission, Permissions,
        Reset, Role, ShownRank, Store, WEB_SESSION_DAYS,
    },
    text,
};

/// The versions of this API that the server understands.
const API_MIN: u32 = 1;
const API_MAX: u32 = 1;

const RELEASES: &str = "https://github.com/Neqael1/star-map-companion/releases/latest";
const DEVICE_LIMIT: usize = 40;
const INVITE_LIMIT: usize = 200;
const BODY_LIMIT: usize = 16 * 1024;
const REQUEST_TIME: Duration = Duration::from_secs(20);
/// For what the app or the page sends, which mostly fits in a packet or two.
const BODY_TIME: Duration = Duration::from_secs(5);
/// Requests at once from a client, and from an IPv6 /48. Far fewer than there
/// are connections, so that nobody can take them all, and enough for a few
/// members who open the page at the same moment from the same address.
const AT_ONCE_CLIENT: usize = 16;
const AT_ONCE_NETWORK: usize = 48;

/// A sign-in takes four requests at most, and one more for each wrong invite or
/// password. On the web it takes two, and a wrong invite starts it again.
const SIGN_IN_CLIENT: Rate = Rate {
    burst: 20.0,
    per_second: 1.0 / 3.0,
};
const SIGN_IN_NETWORK: Rate = Rate {
    burst: 40.0,
    per_second: 2.0 / 3.0,
};
/// Opening the page for the first time takes up to sixteen.
const OTHER_CLIENT: Rate = Rate {
    burst: 240.0,
    per_second: 4.0,
};
const OTHER_NETWORK: Rate = Rate {
    burst: 960.0,
    per_second: 16.0,
};
/// An app with a live connection asks once a minute, and hundreds of them may
/// share one address. Apart from the others, so that neither uses the other up.
const HERE_CLIENT: Rate = Rate {
    burst: 480.0,
    per_second: 16.0,
};
const HERE_NETWORK: Rate = Rate {
    burst: 960.0,
    per_second: 32.0,
};
/// An app that shares how its player is doing asks once a second. This is enough
/// for four full parties at one address, or behind a proxy that doesn't say who
/// is who. Each request is cheap, and has an allowance for its account as well.
const VITALS_CLIENT: Rate = Rate {
    burst: 1000.0,
    per_second: 200.0,
};
const VITALS_NETWORK: Rate = Rate {
    burst: 2000.0,
    per_second: 400.0,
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
    here_limit: Limiter,
    status_limit: Limiter,
    vitals_limit: Limiter,
    discord_limit: Shared,
    guesses: Guesses,
    hashing: Hashing,
    crowding: Crowding,
    /// If reports from players can be passed on.
    feedback: Option<Feedback>,
    told_no_client: Once,
    told_overlooked: Once,
    /// How far a test has moved the clock.
    #[cfg(test)]
    pub skipped: std::sync::atomic::AtomicU64,
}

impl App {
    pub fn new(mut config: Config, database: Database) -> Self {
        Self {
            feedback: config.feedback.take().map(Feedback::new),
            config,
            store: Store::new(database),
            attempts: Pending::new(),
            tickets: Pending::new(),
            sign_in_limit: Limiter::new(SIGN_IN_CLIENT, SIGN_IN_NETWORK),
            other_limit: Limiter::new(OTHER_CLIENT, OTHER_NETWORK),
            here_limit: Limiter::new(HERE_CLIENT, HERE_NETWORK),
            // The same apps, just as many, and again apart: one may tell of a new
            // place or a new card every few seconds. What an account may do is
            // limited too.
            status_limit: Limiter::new(HERE_CLIENT, HERE_NETWORK),
            vitals_limit: Limiter::new(VITALS_CLIENT, VITALS_NETWORK),
            discord_limit: Shared::new(DISCORD),
            guesses: Guesses::new(),
            hashing: Hashing::new(),
            crowding: Crowding::new(AT_ONCE_CLIENT, AT_ONCE_NETWORK),
            told_no_client: Once::new(),
            told_overlooked: Once::new(),
            #[cfg(test)]
            skipped: 0.into(),
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn feedback(&self) -> Option<&Feedback> {
        self.feedback.as_ref()
    }

    /// Forget who isn't signing in any more, and from where requests came.
    pub fn tidy(&self) {
        let now = self.now();
        self.attempts.tidy(now);
        self.tickets.tidy(now);
        for limit in [
            &self.sign_in_limit,
            &self.other_limit,
            &self.here_limit,
            &self.status_limit,
            &self.vitals_limit,
        ] {
            limit.tidy(Instant::now());
        }
        self.guesses.tidy(Instant::now());
        if let Some(feedback) = &self.feedback {
            feedback.tidy();
        }
    }

    pub fn now(&self) -> u64 {
        let now = unix_time();
        #[cfg(test)]
        let now = now + self.skipped.load(std::sync::atomic::Ordering::Relaxed);
        now
    }

    /// Do `work` for the account the request is signed in to.
    pub async fn signed_in<T: Send + 'static>(
        &self,
        caller: Caller,
        work: impl FnOnce(&mut Database, Account, Hash) -> Result<T, Problem> + Send + 'static,
    ) -> Result<T, Problem> {
        let (secret, web) = match caller {
            Caller::Nobody => return Err(Problem::SignedOut),
            Caller::App(token) => (token, false),
            Caller::Web(secret) => (secret, true),
        };
        let now = self.now();
        self.store
            .run(move |database| {
                let account = if web {
                    database.web_session(&secret, now)?
                } else {
                    database.session(&secret, now)?
                };
                work(database, account, secret)
            })
            .await
    }

    /// Check who asks before waiting for the rest of a request. What they ask
    /// for checks it again, because it may have changed by then.
    pub async fn may_ask(
        &self,
        caller: Caller,
        check: impl FnOnce(&Account) -> Result<(), Problem> + Send + 'static,
    ) -> Result<(), Problem> {
        self.signed_in(caller, |_, account, _| check(&account))
            .await
    }
}

pub fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn router(app: Arc<App>) -> Router {
    let (portal, private) = (app.config.portal, app.config.private);
    let mut api = Router::new()
        .route("/v1/session", post(finish_sign_in).delete(sign_out))
        .route("/v1/sessions", delete(sign_out_everywhere))
        .route("/v1/me", get(me).delete(delete_me))
        .route("/v1/invites", get(invites).post(create_invite))
        .route("/v1/invites/{id}", delete(delete_invite))
        .route("/v1/accounts", get(accounts))
        .route("/v1/accounts/{id}", delete(remove_account))
        .route("/v1/accounts/{id}/rank", put(give_rank))
        .route("/v1/accounts/{id}/role", put(set_role))
        .route("/v1/ranks", get(ranks).post(make_rank).put(order_ranks))
        .route("/v1/ranks/{id}", put(change_rank).delete(delete_rank))
        .route("/v1/log", get(activity))
        .route("/v1/blocked", get(blocked))
        .route("/v1/blocked/{id}", delete(unblock));
    if portal || private {
        api = api.route("/v1/web/sign-in", post(start_web_sign_in));
    }
    if private {
        api = api.merge(private::routes(portal)).route(
            "/v1/accounts/{id}/password-reset",
            post(private::make_reset),
        );
    }
    let api = api
        .merge(live::routes())
        .merge(hauls::routes())
        .merge(operations::routes())
        .merge(feedback::routes())
        .route_layer(middleware::from_fn(check_version));
    let mut pages = portal::routes(&app.config.name, portal, private);
    if !portal {
        pages = pages.route("/invite/{code}", get(invite_page));
    }
    Router::new()
        .route("/healthz", get(health))
        .route("/v1/status", get(status))
        .merge(pages)
        .route("/v1/sign-in", get(start_sign_in))
        .route("/v1/discord/callback", get(back_from_discord))
        .merge(api)
        .fallback(async || Problem::NotFound)
        .method_not_allowed_fallback(async || Problem::NotFound)
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

/// Whom a request is counted under.
#[derive(Clone, Copy)]
struct Client(IpAddr);

/// Around every request: how often, how long, and what browsers may do with
/// the answer.
async fn guard(
    State(app): State<Arc<App>>,
    Extension(Peer(peer)): Extension<Peer>,
    mut request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    let for_browser = matches!(path, "/v1/sign-in" | "/v1/discord/callback")
        || path.starts_with("/invite/")
        || path.starts_with("/reset/")
        || path == "/" && app.config.portal;
    let signing_in = matches!(path, "/v1/sign-in" | "/v1/discord/callback")
        || path.starts_with("/v1/web/")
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
    let still_here = path == live::HERE;
    let time = if path == feedback::PATH {
        feedback::REQUEST_TIME
    } else {
        REQUEST_TIME
    };
    let limiter = if signing_in {
        &app.sign_in_limit
    } else if still_here {
        &app.here_limit
    } else if matches!(path, live::STATUS | live::CARD) {
        &app.status_limit
    } else if path == live::VITALS && live::SHARED_TELEMETRY {
        &app.vitals_limit
    } else {
        &app.other_limit
    };
    let client = client.unwrap_or(peer);
    // Docker's own check must not fail because others ask too much.
    let allowed = if path == "/healthz" && client.is_loopback() {
        Ok(None)
    } else {
        limiter.check(client, Instant::now()).and_then(|()| {
            // Answered at once, so there is never a crowd.
            if still_here {
                return Ok(None);
            }
            // Kept until the answer is there. The live connection has limits
            // of its own, because many players can share one address.
            app.crowding.enter(client).map(Some).ok_or(1)
        })
    };
    request.extensions_mut().insert(Client(client_key(client)));
    let answer = match &allowed {
        Ok(_) => timeout(time, next.run(request))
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
        // The page for members has a few of its own.
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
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
    problem_page_with(problem, "")
}

/// `more` is HTML.
fn problem_page_with(problem: Problem, more: &str) -> Response {
    let (_, _, message) = problem.describe();
    let body = format!("<p>{}</p>{more}", text::escape(message));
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
        "portal": app.config.portal,
        "feedback": app.feedback.as_ref().is_some_and(Feedback::is_ready),
    }))
}

// Signing in

#[derive(Deserialize)]
struct Start {
    port: u16,
    state: String,
    challenge: String,
}

const INCOMPLETE: Problem =
    Problem::BadRequest("This sign-in address is incomplete. Start again in Star Map Companion.");

impl Start {
    fn goal(self) -> Result<Goal, Problem> {
        let complete = self.port >= 1024
            && secrets::is_well_formed(&self.state)
            && secrets::is_well_formed(&self.challenge);
        let Self {
            port,
            state,
            challenge,
        } = self;
        let goal = Goal::App {
            port,
            state,
            challenge,
        };
        complete.then_some(goal).ok_or(INCOMPLETE)
    }
}

/// Where a sign-in that one of our pages asks for ends: in the app if it began
/// there, else in this browser.
fn goal(
    app: &App,
    caller: Caller,
    invite: Option<String>,
    start: Option<Start>,
) -> Result<Goal, Problem> {
    if let Some(start) = start {
        return start.goal();
    }
    if !app.config.portal {
        return Err(Problem::NotFound);
    }
    let invite = invite.filter(|invite| !invite.trim().is_empty());
    let too_long = |invite: &String| invite.chars().count() > INVITE_LIMIT;
    if invite.as_ref().is_some_and(too_long) {
        return Err(Problem::BadRequest("This invite link is too long."));
    }
    // Discord sends the browser back without this cookie, as it comes from
    // another site then. So the session to replace is noted now.
    let replaces = web_session(caller);
    Ok(Goal::Web { invite, replaces })
}

fn web_session(caller: Caller) -> Option<Hash> {
    match caller {
        Caller::Web(session) => Some(session),
        Caller::App(_) | Caller::Nobody => None,
    }
}

async fn start_sign_in(
    State(app): State<Arc<App>>,
    Extension(client): Extension<Client>,
    start: Result<Query<Start>, QueryRejection>,
) -> Response {
    let start = start.map_err(|_| INCOMPLETE);
    let goal = match start.and_then(|Query(start)| start.goal()) {
        Ok(goal) => goal,
        Err(problem) => return problem_page(problem),
    };
    if app.config.private {
        // The page sends the rest of its address back once the player has
        // chosen how to sign in.
        return portal::sign_in_page(&app.config.name);
    }
    match begin(&app, client, goal) {
        Some((cookie, url)) => (cookie, Redirect::to(&url)).into_response(),
        None => problem_page(Problem::Unavailable),
    }
}

type SetCookie = AppendHeaders<[(header::HeaderName, String); 1]>;

/// Remember a sign-in. Returns the cookie for the browser that may finish it
/// and Discord's address, unless too many are under way.
fn begin(app: &App, client: Client, goal: Goal) -> Option<(SetCookie, String)> {
    let (browser, state, verifier) = (secrets::secret(), secrets::secret(), secrets::secret());
    let url = app
        .config
        .discord
        .authorize_url(&state, &secrets::challenge(&verifier));
    let now = app.now();
    let attempt = Kept {
        made: now,
        lasts: PATIENCE,
        item: Attempt {
            client: client.0,
            browser: secrets::hash(&browser),
            verifier,
            goal,
        },
    };
    app.attempts.make_room(client.0);
    let kept = app.attempts.keep(&state, now, attempt);
    kept.then(|| (attempt_cookie(&browser, PATIENCE / 1000), url))
}

/// Lax, because the browser has to send it when it comes back from Discord.
fn attempt_cookie(value: &str, seconds: u64) -> SetCookie {
    let cookie = set_cookie(ATTEMPT_COOKIE, value, seconds, "Lax");
    AppendHeaders([(header::SET_COOKIE, cookie)])
}

fn web_cookie(value: &str, seconds: u64) -> SetCookie {
    let cookie = set_cookie(WEB_COOKIE, value, seconds, "Strict");
    AppendHeaders([(header::SET_COOKIE, cookie)])
}

fn known_cookie(value: &str) -> SetCookie {
    let cookie = set_cookie(KNOWN_COOKIE, value, KNOWN_DAYS * DAY / 1000, "Strict");
    AppendHeaders([(header::SET_COOKIE, cookie)])
}

#[derive(Deserialize)]
struct WebStart {
    invite: Option<String>,
    /// Of no meaning, whatever it is, unless a page for the app can ask.
    app: Option<Value>,
}

/// Only for our own page, so that no other can sign somebody in here.
async fn start_web_sign_in(
    State(app): State<Arc<App>>,
    Extension(client): Extension<Client>,
    Portal(caller): Portal,
    request: Request,
) -> Result<Response, Problem> {
    let WebStart { invite, app: start } = body(request).await?;
    let start = start.filter(|_| app.config.private);
    let start = start.map(|start| Start::deserialize(start).map_err(|_| INCOMPLETE));
    let start = start.transpose()?;
    // Whether the invite works is only told to who has signed in at Discord.
    let goal = goal(&app, caller, invite, start)?;
    let (cookie, url) = begin(&app, client, goal).ok_or(Problem::Unavailable)?;
    Ok((cookie, Json(json!({ "url": url }))).into_response())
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
        let browser = secrets::hash(cookie(&headers, ATTEMPT_COOKIE)?);
        let is_theirs = |attempt: &Attempt| attempt.browser == browser;
        let attempt = app
            .attempts
            .take(back.state.as_deref()?, app.now(), is_theirs)?;
        Some((attempt.item, back.code, back.error))
    });
    let Some((attempt, code, error)) = attempt else {
        // Without the attempt there is no telling where it started.
        let way_back = if app.config.portal {
            "<p><a href=\"/\">Go to the page of this community</a></p>"
        } else {
            ""
        };
        return problem_page_with(Problem::CodeInvalid, way_back);
    };
    let who = match (code, error) {
        // Only counted here, so that nobody can use this up for others without
        // going through a whole sign-in each time.
        (Some(_), None) if app.discord_limit.check(Instant::now()).is_err() => {
            eprintln!("A sign-in failed. Too many players are signing in at once.");
            Err("failed")
        }
        (Some(code), None) => {
            // On a task of its own, so that a player who closes the browser
            // doesn't keep us from giving the access back to Discord.
            let discord = app.config.discord.clone();
            let identified =
                tokio::spawn(async move { discord.identify(&code, &attempt.verifier).await });
            match identified.await {
                Ok(Ok(player)) => Ok(Entrant::Discord(player)),
                Ok(Err(problem)) => {
                    eprintln!("A sign-in failed. {problem}");
                    Err("failed")
                }
                Err(_) => Err("failed"),
            }
        }
        (_, Some(error)) if error == "access_denied" => Err("cancelled"),
        _ => Err("failed"),
    };
    let answer = match attempt.goal {
        Goal::App {
            port,
            state,
            challenge,
        } => Redirect::to(&app_address(&app, port, &state, challenge, who)).into_response(),
        Goal::Web { invite, replaces } => back_to_page(&app, invite, replaces, who).await,
    };
    (attempt_cookie("", 0), answer).into_response()
}

/// Where the browser goes on to the app, with a one-time code or what went wrong.
fn app_address(
    app: &App,
    port: u16,
    state: &str,
    challenge: String,
    who: Result<Entrant, &str>,
) -> String {
    let code = who.and_then(|who| {
        let (code, now) = (secrets::secret(), app.now());
        let ticket = Kept {
            made: now,
            lasts: FIRST_USE,
            item: Ticket { who, challenge },
        };
        let kept = app.tickets.keep(&code, now, ticket);
        kept.then_some(code).ok_or("failed")
    });
    let outcome = match code {
        Ok(code) => format!("code={code}"),
        Err(problem) => format!("error={problem}"),
    };
    // The app compares `iss` with the server it wanted to sign in to. Otherwise
    // a hostile server could send the browser here instead and have the app
    // hand it this code and the verifier that goes with it.
    let issuer = [("iss", &app.config.public_url)];
    let issuer = serde_urlencoded::to_string(issuer).expect("text always fits in a form");
    // Always this computer, whatever the request said. The state was checked to
    // need no escaping.
    format!("http://127.0.0.1:{port}/signed-in?{outcome}&state={state}&{issuer}")
}

/// Sign the browser in here, and send it to our page. What went wrong is told
/// in one of a few fixed words.
async fn back_to_page(
    app: &App,
    invite: Option<String>,
    replaces: Option<Hash>,
    who: Result<Entrant, &str>,
) -> Response {
    let now = app.now();
    let signed_in = match who {
        Err(problem) => Err(problem),
        Ok(who) => app
            .store
            .run(move |database| database.sign_in_on_web(who, invite.as_deref(), replaces, now))
            .await
            .map_err(|problem| match problem {
                Problem::InviteRequired => "invite_required",
                Problem::InviteInvalid => "invite_invalid",
                Problem::Blocked => "blocked",
                _ => "failed",
            }),
    };
    match signed_in {
        Ok((secret, joined)) => {
            let (cookie, to) = arrived(&secret, joined);
            (cookie, Redirect::to(to)).into_response()
        }
        Err(problem) => Redirect::to(&format!("/?problem={problem}")).into_response(),
    }
}

/// The cookie for a browser that is signed in now, and where it goes on.
fn arrived(secret: &str, joined: bool) -> (SetCookie, &'static str) {
    let to = if joined { "/?joined=1" } else { "/" };
    (web_cookie(secret, WEB_SESSION_DAYS * DAY / 1000), to)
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
pub async fn body<T: DeserializeOwned>(request: Request) -> Result<T, Problem> {
    body_within(request, BODY_TIME).await
}

const NOT_UNDERSTOOD: Problem = Problem::BadRequest("The server didn't understand this request.");

async fn body_within<T: DeserializeOwned>(request: Request, time: Duration) -> Result<T, Problem> {
    let Json(body) = timeout(time, Json::from_request(request, &()))
        .await
        .map_err(|_| Problem::TooSlow)?
        .map_err(|refused| match refused.status() {
            StatusCode::PAYLOAD_TOO_LARGE => {
                Problem::BadRequest("This is too much for the server at once.")
            }
            _ => NOT_UNDERSTOOD,
        })?;
    Ok(body)
}

/// What came with a request that may also come with nothing.
pub async fn body_if_any<T: DeserializeOwned + Default>(request: Request) -> Result<T, Problem> {
    let bytes = timeout(BODY_TIME, Bytes::from_request(request, &()))
        .await
        .map_err(|_| Problem::TooSlow)?
        .map_err(|_| NOT_UNDERSTOOD)?;
    if bytes.is_empty() {
        return Ok(T::default());
    }
    serde_json::from_slice(&bytes).map_err(|_| NOT_UNDERSTOOD)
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
    let who = ticket.item.who.clone();
    let device = text::clean(&finish.device, DEVICE_LIMIT);
    let invite = finish.invite.filter(|invite| !invite.trim().is_empty());
    let signed_in = app
        .store
        .run(move |database| database.sign_in(who, invite.as_deref(), &device, now))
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

#[derive(Serialize)]
struct Me {
    #[serde(flatten)]
    account: Account,
    sign_in: &'static str,
}

async fn me(State(app): State<Arc<App>>, caller: Caller) -> Result<Json<Me>, Problem> {
    let account = app.signed_in(caller, |_, account, _| Ok(account)).await?;
    let sign_in = if account.private {
        "private"
    } else {
        "discord"
    };
    Ok(Json(Me { account, sign_in }))
}

/// The answer when a session is over. A browser forgets its cookie, which our
/// page can't do itself.
fn signed_out(caller: Caller) -> Response {
    match caller {
        Caller::Web(_) => (StatusCode::NO_CONTENT, web_cookie("", 0)).into_response(),
        Caller::App(_) | Caller::Nobody => StatusCode::NO_CONTENT.into_response(),
    }
}

async fn sign_out(State(app): State<Arc<App>>, caller: Caller) -> Result<Response, Problem> {
    app.signed_in(caller, |database, _, token| database.sign_out(&token))
        .await?;
    Ok(signed_out(caller))
}

async fn sign_out_everywhere(
    State(app): State<Arc<App>>,
    caller: Caller,
) -> Result<Response, Problem> {
    app.signed_in(caller, |database, account, _| {
        database.sign_out_everywhere(&account.id)
    })
    .await?;
    Ok(signed_out(caller))
}

async fn delete_me(State(app): State<Arc<App>>, caller: Caller) -> Result<Response, Problem> {
    let now = app.now();
    app.signed_in(caller, move |database, account, _| {
        database.delete_own_account(&account.id, now)
    })
    .await?;
    Ok(signed_out(caller))
}

// For members, as far as their rank allows. The database decides that in the
// same turn as it does what they ask.

/// The ID in an address. One that can't be read belongs to nothing.
pub struct Id(pub String);

impl<S: Send + Sync> FromRequestParts<S> for Id {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Problem> {
        let id = Path::from_request_parts(parts, state).await;
        id.map(|Path(id)| Self(id)).map_err(|_| Problem::NotFound)
    }
}

fn describe(app: &App, invite: &Invite) -> Value {
    json!({
        "id": invite.id,
        "link": invite_link(&app.config.public_url, invite),
        "uses_left": invite.uses_left,
        "expires_at": invite.expires_at,
        "by": invite.by,
    })
}

pub fn invite_link(public_url: &str, invite: &Invite) -> String {
    format!("{public_url}/invite/{}", invite.code)
}

pub fn reset_link(public_url: &str, reset: &Reset) -> String {
    format!("{public_url}/reset/{}", reset.code)
}

async fn invites(State(app): State<Arc<App>>, caller: Caller) -> Result<Json<Value>, Problem> {
    let now = app.now();
    let invites = app
        .signed_in(caller, move |database, account, _| {
            database.invites(&account.id, now)
        })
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
    caller: Caller,
    request: Request,
) -> Result<Json<Value>, Problem> {
    app.may_ask(caller, |account| account.need(Permission::Invite))
        .await?;
    let NewInvite { uses, days } = body(request).await?;
    if !(1..=50).contains(&uses) || !(1..=30).contains(&days) {
        return Err(Problem::BadRequest(
            "An invite works for 1 to 50 people and for 1 to 30 days.",
        ));
    }
    let now = app.now();
    let invite = app
        .signed_in(caller, move |database, account, _| {
            database.invite(&account.id, uses, days, now)
        })
        .await?;
    Ok(Json(describe(&app, &invite)))
}

async fn delete_invite(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
) -> Result<StatusCode, Problem> {
    let now = app.now();
    app.signed_in(caller, move |database, account, _| {
        database.delete_invite(&account.id, &id, now)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn accounts(State(app): State<Arc<App>>, caller: Caller) -> Result<Json<Value>, Problem> {
    let now = app.now();
    let mut accounts = app
        .signed_in(caller, move |database, account, _| {
            database.accounts(&account.id, now)
        })
        .await?;
    if !app.config.private {
        accounts = accounts.into_iter().map(Member::without_password).collect();
    }
    Ok(Json(json!({ "accounts": accounts })))
}

async fn remove_account(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
) -> Result<StatusCode, Problem> {
    let now = app.now();
    app.signed_in(caller, move |database, account, _| {
        database.remove_account(&account.id, &id, now)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct NewRank {
    rank: String,
}

async fn give_rank(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
    request: Request,
) -> Result<StatusCode, Problem> {
    app.may_ask(caller, |account| account.need(Permission::AssignRanks))
        .await?;
    let NewRank { rank } = body(request).await?;
    let now = app.now();
    app.signed_in(caller, move |database, account, _| {
        database.give_rank(&account.id, &id, &rank, now)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct NewRole {
    role: Role,
}

async fn set_role(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
    request: Request,
) -> Result<StatusCode, Problem> {
    app.may_ask(caller, Account::need_owner).await?;
    let NewRole { role } = body(request).await?;
    let now = app.now();
    app.signed_in(caller, move |database, account, _| {
        database.set_role(&account.id, &id, role, now)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn blocked(State(app): State<Arc<App>>, caller: Caller) -> Result<Json<Value>, Problem> {
    let blocked = app
        .signed_in(caller, |database, account, _| database.blocked(&account.id))
        .await?;
    Ok(Json(json!({ "blocked": blocked })))
}

async fn unblock(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
) -> Result<StatusCode, Problem> {
    let now = app.now();
    app.signed_in(caller, move |database, account, _| {
        database.unblock(&account.id, &id, now)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn ranks(State(app): State<Arc<App>>, caller: Caller) -> Result<Json<Value>, Problem> {
    let ranks = app
        .signed_in(caller, |database, account, _| database.ranks(&account.id))
        .await?;
    Ok(Json(json!({ "ranks": ranks })))
}

#[derive(Deserialize)]
struct RankDetails {
    name: String,
    permissions: Permissions,
}

async fn make_rank(
    State(app): State<Arc<App>>,
    caller: Caller,
    request: Request,
) -> Result<Json<ShownRank>, Problem> {
    app.may_ask(caller, Account::need_owner).await?;
    let RankDetails { name, permissions } = body(request).await?;
    let now = app.now();
    app.signed_in(caller, move |database, account, _| {
        database.make_rank(&account.id, &name, permissions, now)
    })
    .await
    .map(Json)
}

#[derive(Deserialize)]
struct RankChange {
    #[serde(flatten)]
    rank: RankDetails,
    /// The permissions that whoever asks has heard of. This server may not know
    /// all of them.
    knows: Option<Vec<String>>,
}

async fn change_rank(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
    request: Request,
) -> Result<Json<ShownRank>, Problem> {
    app.may_ask(caller, Account::need_owner).await?;
    let RankChange { rank, knows } = body(request).await?;
    let RankDetails { name, permissions } = rank;
    let knows: Permissions = match knows {
        Some(names) => names
            .iter()
            .filter_map(|name| Permission::named(name))
            .collect(),
        None => Permission::FIRST.into(),
    };
    let now = app.now();
    app.signed_in(caller, move |database, account, _| {
        database.change_rank(&account.id, &id, &name, &permissions, &knows, now)
    })
    .await
    .map(Json)
}

async fn delete_rank(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
) -> Result<StatusCode, Problem> {
    let now = app.now();
    app.signed_in(caller, move |database, account, _| {
        database.delete_rank(&account.id, &id, now)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Order {
    order: Vec<String>,
}

async fn order_ranks(
    State(app): State<Arc<App>>,
    caller: Caller,
    request: Request,
) -> Result<StatusCode, Problem> {
    app.may_ask(caller, Account::need_owner).await?;
    let Order { order } = body(request).await?;
    let now = app.now();
    app.signed_in(caller, move |database, account, _| {
        database.order_ranks(&account.id, &order, now)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Before {
    before: Option<i64>,
}

async fn activity(
    State(app): State<Arc<App>>,
    caller: Caller,
    before: Result<Query<Before>, QueryRejection>,
) -> Result<Json<Page>, Problem> {
    app.signed_in(caller, move |database, account, _| {
        account.need(Permission::ViewLog)?;
        let Query(Before { before }) = before.map_err(|_| {
            Problem::BadRequest("The server doesn't know where to go on reading the log.")
        })?;
        database.activity(&account.id, before)
    })
    .await
    .map(Json)
}

#[cfg(test)]
#[path = "web_tests.rs"]
mod tests;
