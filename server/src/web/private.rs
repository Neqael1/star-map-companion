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

/// Look at a password, unless there were too many wrong ones. `whose` names the
/// allowance this counts against. Returns the hash to go on with.
async fn check_password(
    app: &App,
    client: Client,
    whose: &str,
    password: Password,
    login: Option<Login>,
) -> Result<Option<(String, String)>, Problem> {
    let whose = secrets::hash(whose);
    let guess = app.guesses.take(client.0, whose, Instant::now());
    guess.map_err(Problem::RateLimited)?;
    let (account, kept) = login.map(|login| (login.account, login.hash)).unzip();
    let verdict = app.hashing.verify(password, kept.clone()).await;
    if !matches!(&verdict, Ok(verdict) if !verdict.right) {
        app.guesses.give_back(client.0, whose, Instant::now());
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

async fn sign_in(
    State(app): State<Arc<App>>,
    Extension(client): Extension<Client>,
    Portal(caller): Portal,
    request: Request,
) -> Result<Response, Problem> {
    let asked: Credentials = body(request).await?;
    let goal = goal(&app, caller, asked.invite, asked.app)?;
    let key = username_key(&asked.username);
    let whose = format!("username {key}");
    let login = app
        .store
        .run(move |database| database.login_of(&key))
        .await?;
    let right = check_password(&app, client, &whose, asked.password, login).await?;
    let (account, hash) = right.ok_or(Problem::WrongPassword)?;
    arrive(&app, goal, Entrant::Private { account, hash }).await
}

/// Make a private account. For the app it isn't made here but when the app
/// brings the invite, together with the code this leads to.
async fn join(
    State(app): State<Arc<App>>,
    Portal(caller): Portal,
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
    arrive(&app, goal, Entrant::New { username, hash }).await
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
    request: Request,
) -> Result<StatusCode, Problem> {
    let login = app
        .signed_in(caller, |database, account, _| {
            database.own_login(&account.id)
        })
        .await?;
    let Change { current, new } = body(request).await?;
    new.check(&login.username)?;
    // An allowance of its own, so that strangers who guess at the password
    // can't keep the player from changing it.
    let whose = format!("account {}", login.account);
    let right = check_password(&app, client, &whose, current, Some(login)).await?;
    let wrong = Problem::NotAllowed("This isn't your current password.");
    let (_, old) = right.ok_or(wrong)?;
    let new = app.hashing.hash(new).await?;
    app.signed_in(caller, move |database, account, session| {
        database.change_password(&account.id, &session, &old, &new)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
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
    let (portal, replaces) = (app.config.portal, web_session(caller));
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
    let Some(secret) = secret else {
        return Ok(Json(json!({ "url": null, "username": login.username })).into_response());
    };
    let (cookie, url) = arrived(&secret, false);
    let answer = json!({ "url": url, "username": login.username });
    Ok((cookie, Json(answer)).into_response())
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
