//! Asks Discord who a player is. The access this needs is given back at once
//! and never stored.

use std::{fmt::Display, net::SocketAddr, sync::Arc, time::Duration};

use http_body_util::{BodyExt, Full, Limited};
use hyper::{Method, Request, StatusCode, Uri, body::Bytes, client::conn::http1, header};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{self, ClientConfig, RootCertStore, pki_types::ServerName},
};

use crate::text;

const AUTHORIZE: &str = "https://discord.com/oauth2/authorize";
const API: &str = "https://discord.com/api/v10";
const CALLBACK: &str = "/v1/discord/callback";
/// Discord asks every program to introduce itself this way.
const USER_AGENT: &str = concat!(
    "DiscordBot (https://github.com/Neqael1/star-map-companion, ",
    env!("CARGO_PKG_VERSION"),
    ")"
);
/// Shipped builds only speak HTTPS to Discord. Tests use a stand-in on this
/// computer, and so does a build with this feature.
const LOCAL_SERVER: bool = cfg!(any(test, feature = "test-discord"));

const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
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
        let here = url.parse::<Uri>().is_ok_and(|url| is_local(&url));
        if !here || url.ends_with('/') {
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
        let url: Uri = format!("{}{path}", self.api).parse().map_err(unreachable)?;
        let (mut sender, connection) = http1::handshake(TokioIo::new(connect(&url).await?))
            .await
            .map_err(unreachable)?;
        tokio::spawn(connection);
        let mut request = Request::builder()
            .method(method)
            .uri(url.path())
            .header(
                header::HOST,
                url.authority().map_or("", |authority| authority.as_str()),
            )
            .header(header::USER_AGENT, USER_AGENT)
            .header(header::ACCEPT, "application/json")
            .header(header::CONNECTION, "close");
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if !body.is_empty() {
            request = request.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        }
        let request = request
            .body(Full::new(Bytes::from(body)))
            .map_err(unreachable)?;
        let response = sender.send_request(request).await.map_err(unreachable)?;
        match response.status() {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED => {
                return Err(
                    "Discord refused the client ID or secret (401). Check DISCORD_CLIENT_ID and \
                     the client secret."
                        .into(),
                );
            }
            status => return Err(format!("Discord refused a request ({status}).")),
        }
        let answer = Limited::new(response.into_body(), ANSWER_LIMIT);
        Ok(answer.collect().await.map_err(unreachable)?.to_bytes())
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

fn is_local(url: &Uri) -> bool {
    LOCAL_SERVER && url.scheme_str() == Some("http") && url.host() == Some("127.0.0.1")
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

async fn connect(url: &Uri) -> Result<Box<dyn Stream>, String> {
    let secure = !is_local(url);
    let host = url.host().unwrap_or_default();
    let port = url.port_u16().unwrap_or(443);
    let mut addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(unreachable)?
        .collect();
    // Containers often have no IPv6 even where the lookup finds an address.
    addresses.sort_by_key(SocketAddr::is_ipv6);
    let mut stream = None;
    for address in addresses {
        if let Ok(Ok(connected)) = timeout(CONNECT_TIMEOUT, TcpStream::connect(address)).await {
            stream = Some(connected);
            break;
        }
    }
    let stream = stream.ok_or_else(|| unreachable("no address answered"))?;
    if !secure {
        return Ok(Box::new(stream));
    }
    let roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    // Deprecated only for lacking post-quantum key exchange. What is sent here
    // is worthless long before anyone could break this one.
    #[expect(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(unreachable)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_owned()).map_err(unreachable)?;
    let stream = TlsConnector::from(Arc::new(config))
        .connect(name, stream)
        .await
        .map_err(unreachable)?;
    Ok(Box::new(stream))
}
