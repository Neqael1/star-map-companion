//! An opt-in LAN listener. Only the mobile router is ever attached to it.
use std::{
    env,
    io::ErrorKind,
    net::{IpAddr, Ipv4Addr, UdpSocket},
    sync::Arc,
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use qrcode::{Color, QrCode};
use serde::{Deserialize, Serialize};
use tokio::{
    net::TcpListener,
    sync::{Mutex, watch},
    task::JoinHandle,
};

#[derive(Clone, Serialize)]
pub struct ShareInvite {
    pub url: String,
    pub qr: Vec<Vec<bool>>,
}

#[derive(Clone, Default)]
pub struct MobileShare(Arc<Mutex<Option<Server>>>);

struct Server {
    invite: ShareInvite,
    lifetime: watch::Sender<()>,
    task: JoinHandle<()>,
}

impl MobileShare {
    pub async fn status(&self) -> Option<ShareInvite> {
        self.0
            .lock()
            .await
            .as_ref()
            .filter(|server| !server.task.is_finished())
            .map(|server| server.invite.clone())
    }

    pub async fn start(&self, app: Router, port: u16) -> Result<ShareInvite, String> {
        self.start_on(app, port, lan_address).await
    }

    async fn start_on(
        &self,
        app: Router,
        port: u16,
        address: impl FnOnce() -> Result<Ipv4Addr, String>,
    ) -> Result<ShareInvite, String> {
        let mut current = self.0.lock().await;
        if let Some(server) = current.as_ref().filter(|server| !server.task.is_finished()) {
            return Ok(server.invite.clone());
        }
        let ip = address()?;
        let listener = match TcpListener::bind((ip, port)).await {
            Err(e) if e.kind() == ErrorKind::AddrInUse => TcpListener::bind((ip, 0)).await,
            result => result,
        }
        .map_err(|e| format!("Could not start mobile sharing on {ip}. {e}"))?;
        let bound = listener.local_addr().map_err(|e| e.to_string())?;
        let host = if bound.port() == 80 {
            ip.to_string()
        } else {
            bound.to_string()
        };

        // Keep the invitation and the HttpOnly session credential independent.
        let token = secret()?;
        let cookie = format!("star_map_{}={}", bound.port(), secret()?);
        let url = format!("http://{host}/pair#{token}");
        let code = QrCode::new(url.as_bytes()).map_err(|e| e.to_string())?;
        let width = code.width();
        let qr = code
            .into_colors()
            .chunks(width)
            .map(|row| row.iter().map(|&module| module == Color::Dark).collect())
            .collect();
        let invite = ShareInvite { url, qr };

        // Closing the sole sender revokes existing connections as well as
        // signalling the accept loop, including when the owner is dropped.
        let (lifetime, mut stopped) = watch::channel(());
        let app = paired_routes(app, host, token, cookie, stopped.clone());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = stopped.changed().await;
                })
                .await;
        });
        *current = Some(Server {
            invite: invite.clone(),
            lifetime,
            task,
        });
        Ok(invite)
    }

    pub async fn stop(&self) {
        let mut current = self.0.lock().await;
        if let Some(mut server) = current.take() {
            drop(server.lifetime);
            // Don't let a stalled connection hold up the desktop indefinitely.
            if tokio::time::timeout(Duration::from_secs(1), &mut server.task)
                .await
                .is_err()
            {
                server.task.abort();
                let _ = server.task.await;
            }
        }
    }
}

fn secret() -> Result<String, String> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).map_err(|_| "Could not generate a pairing credential.")?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn lan_address() -> Result<Ipv4Addr, String> {
    match env::var("STAR_MAP_LAN_IP") {
        Ok(value) => return configured_address(&value),
        Err(env::VarError::NotPresent) => {}
        Err(_) => return Err("STAR_MAP_LAN_IP must be a private IPv4 address.".into()),
    }
    // UDP connect asks the OS which local address it would use for the
    // default route. No datagram is sent, and no public listener is opened.
    let discover = || -> std::io::Result<IpAddr> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9))?;
        Ok(socket.local_addr()?.ip())
    };
    match discover() {
        Ok(IpAddr::V4(ip)) if ip.is_private() => Ok(ip),
        _ => Err("No private network address found. Connect to Wi-Fi or set STAR_MAP_LAN_IP to this computer's private IPv4 address.".into()),
    }
}

fn configured_address(value: &str) -> Result<Ipv4Addr, String> {
    // Explicit loopback alias for local testing, separate from the desktop.
    value
        .parse::<Ipv4Addr>()
        .ok()
        .filter(|ip| ip.is_private() || *ip == Ipv4Addr::new(127, 0, 0, 2))
        .ok_or_else(|| "STAR_MAP_LAN_IP must be a private IPv4 address.".into())
}

#[derive(Deserialize)]
struct PairRequest {
    token: String,
}

async fn pair(
    State((token, cookie)): State<(String, String)>,
    Json(request): Json<PairRequest>,
) -> Response {
    if request.token != token {
        return StatusCode::FORBIDDEN.into_response();
    }
    let cookie = format!("{cookie}; Path=/; HttpOnly; SameSite=Strict");
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response()
}

fn paired_routes(
    app: Router,
    host: String,
    token: String,
    cookie: String,
    stopped: watch::Receiver<()>,
) -> Router {
    app.layer(middleware::from_fn_with_state(
        cookie.clone(),
        require_cookie,
    ))
    .route("/pair", get(|| async { Html(PAIR_PAGE) }))
    .route(
        "/api/pair",
        post(pair)
            .with_state((token, cookie))
            .layer(DefaultBodyLimit::max(512)),
    )
    .layer(middleware::from_fn_with_state(
        (host, stopped),
        check_request,
    ))
}

async fn require_cookie(State(cookie): State<String>, request: Request, next: Next) -> Response {
    if !request
        .headers()
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|line| line.to_str().ok())
        .flat_map(|line| line.split(';'))
        .any(|item| item.trim() == cookie)
    {
        return (
            StatusCode::UNAUTHORIZED,
            "Scan the pairing code on your desktop to connect.",
        )
            .into_response();
    }
    next.run(request).await
}

async fn check_request(
    State((host, mut stopped)): State<(String, watch::Receiver<()>)>,
    request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    let valid = headers
        .get(header::HOST)
        .is_some_and(|h| h == host.as_str())
        && headers
            .get(header::ORIGIN)
            .is_none_or(|origin| origin == format!("http://{host}").as_str())
        // Browsers can omit Origin on cross-site GETs. Allow the initial
        // navigation to the public bootstrap page from a QR reader.
        && headers.get("sec-fetch-site").is_none_or(|site| {
            site == "same-origin" || site == "none" || request.uri().path() == "/pair"
        });
    let mut response = if valid {
        tokio::select! {
            biased;
            _ = stopped.changed() => StatusCode::FORBIDDEN.into_response(),
            result = next.run(request) => result,
        }
    } else {
        StatusCode::FORBIDDEN.into_response()
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // Keep same-origin POSTs identifiable to the Origin check. The pairing
    // fragment never travels in a Referer header.
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    response
}

const PAIR_PAGE: &str = r#"<!doctype html>
<html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Pair with Star Map Companion</title>
<style>body{background:#07131c;color:#def3fa;margin:12vh 8vw;font:1rem/1.5 system-ui}h1{font-size:1.4rem;color:#71efdd}</style>
<h1>Star Map Companion</h1><p id="status">Connecting to your desktop…</p>
<script>
(async () => {
  const token = location.hash.slice(1);
  history.replaceState(null, "", "/pair");
  try {
    if (token && (await fetch("/api/pair", {
      method: "POST", mode: "same-origin", headers: {"Content-Type": "application/json"},
      body: JSON.stringify({token})
    })).ok) {
      location.replace("/");
      return;
    }
  } catch {}
  document.getElementById("status").textContent = "Could not connect. Scan the current pairing code on your desktop.";
})();
</script></html>"#;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use tower::ServiceExt;

    fn app() -> Router {
        Router::new().route("/", get(|| async { "protected" }))
    }

    #[test]
    fn rejects_public_wildcard_and_desktop_addresses() {
        for address in ["0.0.0.0", "127.0.0.1", "8.8.8.8", "::", "localhost"] {
            assert!(configured_address(address).is_err());
        }
        for address in ["10.0.0.2", "172.16.1.19", "192.168.0.10"] {
            assert!(configured_address(address).is_ok());
        }
    }

    #[tokio::test]
    async fn pairing_checks_host_origin_cookie_and_revocation() {
        const HOST: &str = "10.1.2.3:4173";
        let (lifetime, stopped) = watch::channel(());
        let router = paired_routes(
            app(),
            HOST.into(),
            "invite".into(),
            "pair=session".into(),
            stopped,
        );
        let request = |path: &str, host: &str, origin: &str, cookie: &str, body: &str| {
            let request = Request::builder()
                .uri(path)
                .method(if body.is_empty() { "GET" } else { "POST" })
                .header(header::HOST, host)
                .header(header::ORIGIN, origin)
                .header(header::COOKIE, cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_owned()))
                .unwrap();
            router.clone().oneshot(request)
        };
        let origin = format!("http://{HOST}");
        let page = request("/pair", HOST, &origin, "", "").await.unwrap();
        assert_eq!(page.status(), StatusCode::OK);
        assert_eq!(page.headers()[header::CACHE_CONTROL], "no-store");
        for cookie in ["", "pair=invite", "otherpair=session", "pair=session2"] {
            let response = request("/", HOST, &origin, cookie, "").await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }
        let invalid = request("/api/pair", HOST, &origin, "", r#"{"token":"expired"}"#)
            .await
            .unwrap();
        assert_eq!(invalid.status(), StatusCode::FORBIDDEN);
        assert!(!invalid.headers().contains_key(header::SET_COOKIE));
        let paired = request("/api/pair", HOST, &origin, "", r#"{"token":"invite"}"#)
            .await
            .unwrap();
        assert_eq!(paired.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            paired.headers()[header::SET_COOKIE],
            "pair=session; Path=/; HttpOnly; SameSite=Strict"
        );
        let cookie = "other=abc; pair=session";
        for (host, source) in [(HOST, "https://other.invalid"), ("other.invalid", &origin)] {
            let response = request("/", host, source, cookie, "").await.unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }
        let response = request("/", HOST, &origin, cookie, "").await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cross_site = Request::builder()
            .uri("/")
            .header(header::HOST, HOST)
            .header(header::COOKIE, cookie)
            .header("sec-fetch-site", "cross-site")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(cross_site).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        drop(lifetime);
        let revoked = request("/", HOST, &origin, cookie, "").await.unwrap();
        assert_eq!(revoked.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn concurrent_starts_share_one_invite_and_stop_releases_the_port() {
        let share = MobileShare::default();
        let address = || configured_address("127.0.0.2");
        assert!(share.status().await.is_none());
        let (a, b) = tokio::join!(
            share.start_on(app(), 0, address),
            share.start_on(app(), 0, address)
        );
        let invite = a.unwrap();
        assert_eq!(invite.url, b.unwrap().url);
        assert_eq!(invite.url, share.status().await.unwrap().url);
        assert!(invite.url.starts_with("http://127.0.0.2:"));
        let (origin, token) = invite.url.split_once("/pair#").unwrap();
        assert_eq!(token.len(), 48);
        assert!(invite.qr.len() > 20 && invite.qr.iter().all(|row| row.len() == invite.qr.len()));
        let port: u16 = origin.rsplit_once(':').unwrap().1.parse().unwrap();
        share.stop().await;
        assert!(share.status().await.is_none());
        let restarted = share.start_on(app(), port, address).await.unwrap();
        assert_eq!(restarted.url.split_once("/pair#").unwrap().0, origin);
        assert_ne!(restarted.url, invite.url);
        share.stop().await;
    }
}
