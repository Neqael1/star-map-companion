//! Asks Discord who a player is. The access this needs is given back at once
//! and never stored.

use std::{fmt::Display, time::Duration};

use hyper::{Method, Request, StatusCode, body::Bytes, header};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::time::timeout;

use crate::{https, text};

const AUTHORIZE: &str = "https://discord.com/oauth2/authorize";
const API: &str = "https://discord.com/api/v10";
const CALLBACK: &str = "/v1/discord/callback";
/// Discord asks every program to introduce itself this way.
const USER_AGENT: &str = concat!(
    "DiscordBot (https://github.com/Neqael1/star-map-companion, ",
    env!("CARGO_PKG_VERSION"),
    ")"
);

/// Together these stay below the time a request to this server may take.
const IDENTIFY_TIMEOUT: Duration = Duration::from_secs(10);
const REVOKE_TIMEOUT: Duration = Duration::from_secs(5);
const ANSWER_LIMIT: usize = 64 * 1024;
pub const NAME_LIMIT: usize = 32;

#[derive(Clone)]
pub struct Discord {
    authorize: String,
    api: String,
    client_id: String,
    client_secret: String,
    redirect: String,
}

/// Whoever signed in at Discord.
#[derive(Clone)]
pub struct Player {
    pub id: String,
    pub name: String,
}

#[derive(Deserialize)]
struct Access {
    access_token: String,
}

#[derive(Deserialize)]
struct User {
    id: String,
    username: String,
    global_name: Option<String>,
}

impl Discord {
    pub fn new(client_id: String, client_secret: String, public_url: &str) -> Self {
        Self {
            authorize: AUTHORIZE.into(),
            api: API.into(),
            client_id,
            client_secret,
            redirect: format!("{public_url}{CALLBACK}"),
        }
    }

    /// Use a stand-in on this computer.
    #[cfg(any(test, feature = "test-discord"))]
    #[cfg_attr(not(feature = "test-discord"), allow(dead_code))]
    pub fn replaced_by(self, url: &str) -> Result<Self, String> {
        if !https::is_stand_in(url) {
            return Err("TEST_DISCORD_URL must look like http://127.0.0.1:5100.".into());
        }
        Ok(Self {
            authorize: format!("{url}/oauth2/authorize"),
            api: format!("{url}/api/v10"),
            ..self
        })
    }

    /// The page where the player agrees to show us their name.
    pub fn authorize_url(&self, state: &str, challenge: &str) -> String {
        let query = form(&[
            ("response_type", "code"),
            ("client_id", &self.client_id),
            ("scope", "identify"),
            ("state", state),
            ("redirect_uri", &self.redirect),
            ("code_challenge", challenge),
            ("code_challenge_method", "S256"),
            ("prompt", "consent"),
        ]);
        format!("{}?{query}", self.authorize)
    }

    /// Swap the code Discord sent along for the player's ID and name. An error
    /// says what to look into, without anything secret or personal.
    pub async fn identify(&self, code: &str, verifier: &str) -> Result<Player, String> {
        let mut access = None;
        let identifying = async {
            let swap = form(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", &self.redirect),
                ("code_verifier", verifier),
                ("client_id", &self.client_id),
                ("client_secret", &self.client_secret),
            ]);
            let answer: Access = self.ask(Method::POST, "/oauth2/token", None, swap).await?;
            let token = access.insert(answer.access_token);
            self.ask(Method::GET, "/users/@me", Some(token), String::new())
                .await
        };
        let user = timeout(IDENTIFY_TIMEOUT, identifying)
            .await
            .unwrap_or_else(|_| Err("Discord took too long to answer.".into()));
        if let Some(token) = access {
            self.revoke(&token).await;
        }
        let user: User = user?;
        if !is_id(&user.id) {
            return Err("Discord's answer made no sense.".into());
        }
        let name = [user.global_name.as_deref(), Some(&user.username)]
            .into_iter()
            .flatten()
            .map(|name| text::clean(name, NAME_LIMIT))
            .find(|name| !name.is_empty());
        Ok(Player {
            id: user.id,
            name: name.unwrap_or_else(|| "Player".into()),
        })
    }

    async fn revoke(&self, token: &str) {
        let body = form(&[
            ("token", token),
            ("token_type_hint", "access_token"),
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
        ]);
        let revoking = self.send(Method::POST, "/oauth2/token/revoke", None, body);
        // The access runs out by itself within a week, and nobody has it.
        if !matches!(timeout(REVOKE_TIMEOUT, revoking).await, Ok(Ok(_))) {
            eprintln!("Discord did not confirm that a player's access was given back.");
        }
    }

    async fn ask<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: String,
    ) -> Result<T, String> {
        let answer = self.send(method, path, token, body).await?;
        // The parser's own message could quote the answer, so it isn't used.
        serde_json::from_slice(&answer).map_err(|_| "Discord's answer made no sense.".into())
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: String,
    ) -> Result<Bytes, String> {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.api))
            .header(header::USER_AGENT, USER_AGENT)
            .header(header::ACCEPT, "application/json");
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if !body.is_empty() {
            request = request.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        }
        let request = request.body(body.into()).map_err(unreachable)?;
        let answer = https::send(request, ANSWER_LIMIT)
            .await
            .map_err(unreachable)?;
        match answer.status {
            StatusCode::OK => Ok(answer.body),
            StatusCode::UNAUTHORIZED => Err(
                "Discord refused the client ID or secret (401). Check DISCORD_CLIENT_ID and the \
                 client secret."
                    .into(),
            ),
            status => Err(format!("Discord refused a request ({status}).")),
        }
    }
}

/// Private accounts have something in the place of a Discord ID that isn't one.
pub fn is_id(id: &str) -> bool {
    (1..=20).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_digit())
}

fn form(fields: &[(&str, &str)]) -> String {
    serde_urlencoded::to_string(fields).expect("text always fits in a form")
}

fn unreachable(_: impl Display) -> String {
    "Discord could not be reached. Check that this server can use the internet and look up names."
        .into()
}
