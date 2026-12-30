//! Signing in with a username and a password. Only our own pages can ask for
//! any of this. What comes of it is the same as after a sign-in with Discord:
//! a one-time code for the app, or a session for the browser.

use super::*;
use crate::{
    passwords::{Password, check_username, username_key},
    store::{Entrant, Login},
};

/// The pages' addresses. Changing a password takes a browser that is signed in,
/// which there is only with the portal.
pub fn routes(portal: bool) -> Router<Arc<App>> {
    let routes = Router::new()
        .route("/v1/web/private/sign-in", post(sign_in))
        .route("/v1/web/private/account", post(join))
        .route("/v1/web/private/reset", post(set_new_password));
    if portal {
        routes.route("/v1/web/private/password", post(change_password))
    } else {
        routes
    }
}

#[derive(Deserialize)]
struct Credentials {
    username: String,
    password: Password,
    invite: Option<String>,
    app: Option<Start>,
}

/// Look at a password, unless there were too many wrong ones by this guesser.
/// Returns the hash to go on with.
async fn check_password(
    app: &App,
    guesser: Guesser,
    password: Password,
    login: Option<Login>,
) -> Result<Option<(String, String)>, Problem> {
    let guess = app.guesses.take(guesser, Instant::now());
    guess.map_err(Problem::RateLimited)?;
    let (account, kept) = login.map(|login| (login.account, login.hash)).unzip();
    let verdict = app.hashing.verify(password, kept.clone()).await;
    if !matches!(&verdict, Ok(verdict) if !verdict.right) {
        app.guesses.give_back(guesser, Instant::now());
    }
    let verdict = verdict?;
    let (Some(account), Some(kept), true) = (account, kept, verdict.right) else {
        return Ok(None);
    };
    let Some(newer) = verdict.newer else {
        return Ok(Some((account, kept)));
    };
    let work = move |database: &mut Database| {
        database.replace_hash(&account, &kept, &newer)?;
        Ok(Some((account, newer)))
    };
    app.store.run(work).await
}

/// Remember this browser, so that others who guess at this account can't keep
/// its player out here. That only helps later, so a sign-in never fails for it.
async fn remember_browser(
    app: &App,
    Known(known): Known,
    key: String,
    hash: String,
) -> Option<SetCookie> {
    let now = app.now();
    let work = move |database: &mut Database| database.remember_browser(&key, &hash, known, now);
    let secret = app.store.run(work).await.ok()??;
    Some(known_cookie(&secret))
}

async fn sign_in(
    State(app): State<Arc<App>>,
    Extension(client): Extension<Client>,
    Portal(caller): Portal,
    Known(known): Known,
    request: Request,
) -> Result<Response, Problem> {
    let asked: Credentials = body(request).await?;
    let goal = goal(&app, caller, asked.invite, asked.app)?;
    let key = username_key(&asked.username);
    let whose = secrets::hash(&format!("username {key}"));
    let (asked_for, now) = (key.clone(), app.now());
    let (login, guesser) = app
        .store
        .run(move |database| {
            // Known to this account, or as good as none.
            let guesser = match known {
                Some(known) if database.knows_browser(&asked_for, &known, now)? => {
                    Guesser::Known(known)
                }
                _ => Guesser::Client(client.0, whose),
            };
            Ok((database.login_of(&asked_for)?, guesser))
        })
        .await?;
    let right = check_password(&app, guesser, asked.password, login).await?;
    let (account, hash) = right.ok_or(Problem::WrongPassword)?;
    let who = Entrant::Private {
        account,
        hash: hash.clone(),
    };
    let answer = arrive(&app, goal, who).await?;
    let cookie = remember_browser(&app, Known(known), key, hash).await;
    Ok((cookie, answer).into_response())
}

/// Make a private account. For the app it isn't made here but when the app
/// brings the invite, together with the code this leads to.
async fn join(
    State(app): State<Arc<App>>,
    Portal(caller): Portal,
    known: Known,
    request: Request,
) -> Result<Response, Problem> {
    let asked: Credentials = body(request).await?;
    let goal = goal(&app, caller, asked.invite, asked.app)?;
    let username = check_username(&asked.username)?.to_owned();
    asked.password.check(&username)?;
    if let Goal::Web { invite, .. } = &goal {
        // Before the work of hashing. It is checked again when it is used.
        let (invite, username, now) = (invite.clone(), username.clone(), app.now());
        app.store
            .run(move |database| database.may_join(invite.as_deref(), &username, now))
            .await?;
    }
    let hash = app.hashing.hash(asked.password).await?;
    let key = username_key(&username);
    let who = Entrant::New {
        username,
        hash: hash.clone(),
    };
    let answer = arrive(&app, goal, who).await?;
    // For the app there is no account yet, and so nothing to remember.
    let cookie = remember_browser(&app, known, key, hash).await;
    Ok((cookie, answer).into_response())
}

/// Let somebody in where they came from. The page goes to the address in the
/// answer.
async fn arrive(app: &App, goal: Goal, who: Entrant) -> Result<Response, Problem> {
    match goal {
        Goal::App {
            port,
            state,
            challenge,
        } => {
            let url = app_address(app, port, &state, challenge, Ok(who));
            Ok(Json(json!({ "url": url })).into_response())
        }
        Goal::Web { invite, replaces } => {
            let now = app.now();
            let (secret, joined) = app
                .store
                .run(move |database| database.sign_in_on_web(who, invite.as_deref(), replaces, now))
                .await?;
            let (cookie, url) = arrived(&secret, joined);
            Ok((cookie, Json(json!({ "url": url }))).into_response())
        }
    }
}

#[derive(Deserialize)]
struct Change {
    current: Password,
    new: Password,
}

async fn change_password(
    State(app): State<Arc<App>>,
    Extension(client): Extension<Client>,
    Portal(caller): Portal,
    known: Known,
    request: Request,
) -> Result<Response, Problem> {
    let login = app
        .signed_in(caller, |database, account, _| {
            database.own_login(&account.id)
        })
        .await?;
    let Change { current, new } = body(request).await?;
    new.check(&login.username)?;
    // An allowance of its own, so that strangers who guess at the password
    // can't keep the player from changing it.
    let whose = secrets::hash(&format!("account {}", login.account));
    let guesser = Guesser::Client(client.0, whose);
    let key = username_key(&login.username);
    let right = check_password(&app, guesser, current, Some(login)).await?;
    let wrong = Problem::NotAllowed("This isn't your current password.");
    let (_, old) = right.ok_or(wrong)?;
    let new = app.hashing.hash(new).await?;
    let hash = new.clone();
    app.signed_in(caller, move |database, account, session| {
        database.change_password(&account.id, &session, &old, &new)
    })
    .await?;
    let cookie = remember_browser(&app, known, key, hash).await;
    Ok((cookie, StatusCode::NO_CONTENT).into_response())
}

#[derive(Deserialize)]
struct NewPassword {
    code: String,
    password: Password,
}

/// Use a link for a forgotten password, and sign the browser in if there is a
/// page to be signed in to.
async fn set_new_password(
    State(app): State<Arc<App>>,
    Portal(caller): Portal,
    remembered: Known,
    request: Request,
) -> Result<Response, Problem> {
    let NewPassword { code, password } = body(request).await?;
    let now = app.now();
    let known = code.clone();
    let login = app
        .store
        .run(move |database| database.reset_for(&known, now))
        .await?;
    password.check(&login.username)?;
    let hash = app.hashing.hash(password).await?;
    let (portal, replaces, kept) = (app.config.portal, web_session(caller), hash.clone());
    let secret = app
        .store
        .run(move |database| {
            let who = database.reset_password(&code, hash, now)?;
            if !portal {
                return Ok(None);
            }
            let (secret, _) = database.sign_in_on_web(who, None, replaces, now)?;
            Ok(Some(secret))
        })
        .await?;
    let (cookie, url) = secret.map(|secret| arrived(&secret, false)).unzip();
    let answer = Json(json!({ "url": url, "username": login.username }));
    let key = username_key(&login.username);
    let known = remember_browser(&app, remembered, key, kept).await;
    Ok((cookie, known, answer).into_response())
}

/// An owner makes a link for a member who forgot their password.
pub async fn make_reset(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
) -> Result<Json<Value>, Problem> {
    let now = app.now();
    let reset = app
        .signed_in(caller, move |database, account, _| {
            database.make_reset(&account.id, &id, now)
        })
        .await?;
    let link = reset_link(&app.config.public_url, &reset);
    Ok(Json(
        json!({ "link": link, "expires_at": reset.expires_at }),
    ))
}
