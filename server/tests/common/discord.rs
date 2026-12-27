//! A stand-in for Discord that checks what it is asked as strictly as Discord
//! does, and remembers which access was given back.
#![allow(dead_code)]

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Form, Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use ring::digest::{SHA256, digest};
use serde_json::{Value, json};
use tokio::{net::TcpListener, time::sleep};

pub const CLIENT_ID: &str = "123456789012345678";
pub const CLIENT_SECRET: &str = "the-discord-client-secret";

pub type Fields = HashMap<String, String>;

struct Granted {
    challenge: String,
    redirect: String,
    user: Value,
}

#[derive(Default)]
struct Memory {
    codes: HashMap<String, Granted>,
    tokens: HashMap<String, Value>,
    revoked: usize,
    count: usize,
    broken: Option<&'static str>,
}

type Shared = Arc<Mutex<Memory>>;

#[derive(Clone)]
pub struct FakeDiscord {
    pub url: String,
    memory: Shared,
}

/// A free port that is clear of the companion's own, and of those from 5140 on
/// that the tests of the program use. Other tests take ports
/// from the same few, so there may be none for a moment.
pub async fn listen() -> TcpListener {
    for _ in 0..100 {
        for port in 5100..5140 {
            if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await {
                return listener;
            }
        }
        sleep(Duration::from_millis(100)).await;
    }
    panic!("no free port");
}

pub fn fields(url: &str) -> Fields {
    let (_, query) = url.split_once('?').expect("a query");
    serde_urlencoded::from_str(query).unwrap()
}

impl FakeDiscord {
    pub async fn start() -> Self {
        let listener = listen().await;
        let url = format!("http://{}", listener.local_addr().unwrap());
        let memory = Shared::default();
        let app = Router::new()
            .route("/api/v10/oauth2/token", post(token))
            .route("/api/v10/oauth2/token/revoke", post(revoke))
            .route("/api/v10/users/@me", get(user))
            .with_state(memory.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self { url, memory }
    }

    /// What happens in the browser when the player agrees: returns the address
    /// Discord sends it back to.
    pub fn agree(&self, authorize_url: &str, user: Value) -> String {
        let start = format!("{}/oauth2/authorize?", self.url);
        assert!(authorize_url.starts_with(&start), "{authorize_url}");
        let asked = fields(authorize_url);
        assert_eq!(asked["client_id"], CLIENT_ID);
        assert_eq!(asked["response_type"], "code");
        assert_eq!(asked["scope"], "identify");
        assert_eq!(asked["code_challenge_method"], "S256");
        assert_eq!(asked["state"].len(), 43);
        let mut memory = self.memory.lock().unwrap();
        memory.count += 1;
        let code = format!("discord-code-{}", memory.count);
        let redirect = asked["redirect_uri"].clone();
        let back = format!("{redirect}?code={code}&state={}", asked["state"]);
        memory.codes.insert(
            code,
            Granted {
                challenge: asked["code_challenge"].clone(),
                redirect,
                user,
            },
        );
        back
    }

    /// Answer requests for this path with an error.
    pub fn break_down(&self, path: Option<&'static str>) {
        self.memory.lock().unwrap().broken = path;
    }

    /// Access that is still valid, and access that was given back.
    pub fn access(&self) -> (usize, usize) {
        let memory = self.memory.lock().unwrap();
        (memory.tokens.len(), memory.revoked)
    }
}

fn is_ours(form: &Fields) -> bool {
    let field = |name| form.get(name).map(String::as_str);
    field("client_id") == Some(CLIENT_ID) && field("client_secret") == Some(CLIENT_SECRET)
}

async fn token(
    State(memory): State<Shared>,
    Form(form): Form<Fields>,
) -> Result<Json<Value>, StatusCode> {
    if !is_ours(&form) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let mut memory = memory.lock().unwrap();
    if memory.broken == Some("token") {
        return Err(StatusCode::BAD_GATEWAY);
    }
    let granted = memory.codes.remove(&form["code"]);
    let hash = digest(&SHA256, form["code_verifier"].as_bytes());
    let granted = granted
        .filter(|granted| granted.challenge == base64url(hash.as_ref()))
        .filter(|granted| granted.redirect == form["redirect_uri"])
        .filter(|_| form["grant_type"] == "authorization_code")
        .ok_or(StatusCode::BAD_REQUEST)?;
    memory.count += 1;
    let token = format!("discord-access-{}", memory.count);
    memory.tokens.insert(token.clone(), granted.user);
    Ok(Json(json!({
        "access_token": token,
        "token_type": "Bearer",
        "expires_in": 604800,
        "refresh_token": "discord-refresh",
        "scope": "identify",
    })))
}

async fn user(State(memory): State<Shared>, headers: HeaderMap) -> Result<Json<Value>, StatusCode> {
    let memory = memory.lock().unwrap();
    if memory.broken == Some("user") {
        return Err(StatusCode::BAD_GATEWAY);
    }
    let token = headers["authorization"].to_str().unwrap();
    let user = memory.tokens.get(token.trim_start_matches("Bearer "));
    user.cloned().map(Json).ok_or(StatusCode::UNAUTHORIZED)
}

async fn revoke(State(memory): State<Shared>, Form(form): Form<Fields>) -> StatusCode {
    if !is_ours(&form) {
        return StatusCode::UNAUTHORIZED;
    }
    let mut memory = memory.lock().unwrap();
    if memory.tokens.remove(&form["token"]).is_some() {
        memory.revoked += 1;
    }
    StatusCode::OK
}

/// Written differently from the server's own, so that one mistake can't hide
/// in both.
pub fn base64url(bytes: &[u8]) -> String {
    let digits: Vec<char> = ('A'..='Z')
        .chain('a'..='z')
        .chain('0'..='9')
        .chain(['-', '_'])
        .collect();
    let bits: String = bytes.iter().map(|byte| format!("{byte:08b}")).collect();
    bits.as_bytes()
        .chunks(6)
        .map(|six| {
            let six = format!("{:0<6}", std::str::from_utf8(six).unwrap());
            digits[usize::from_str_radix(&six, 2).unwrap()]
        })
        .collect()
}
