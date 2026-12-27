//! What to do when another listener already has the companion's port, which
//! usually means the player launched the app a second time, and how to give the
//! port up again promptly.

use std::{error::Error, io, net::Ipv4Addr, time::Duration};

use axum::Router;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
    time::Instant,
};

use crate::tray;

/// Present in every released version's page, so older copies are recognised.
const MARKER: &[u8] = b"<title>Star Map Companion</title>";
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const PROBE_LIMIT: usize = 64 * 1024;
/// How long a restarted companion waits for the copy it replaces to let go.
const HANDOVER: Duration = Duration::from_secs(15);
/// How long requests under way may delay quitting or restarting.
const DRAIN: Duration = Duration::from_secs(1);

/// Open the port. After an update restart the previous process may still be
/// closing it, so `restarted` waits instead of reporting a second launch.
pub async fn listen(port: u16, restarted: bool) -> io::Result<TcpListener> {
    let deadline = Instant::now() + HANDOVER;
    loop {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
            Err(error)
                if restarted
                    && error.kind() == io::ErrorKind::AddrInUse
                    && Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            result => return result,
        }
    }
}

/// Serve until `end` resolves, then close the port and return its value.
/// Idle, waiting or stalled connections get [`DRAIN`] and no longer.
pub async fn serve<T>(
    listener: TcpListener,
    app: Router,
    end: impl Future<Output = T>,
) -> io::Result<T> {
    let (stop, stopped) = oneshot::channel::<()>();
    let server = axum::serve(listener, app).with_graceful_shutdown(async {
        let _ = stopped.await;
    });
    let mut server = tokio::spawn(server.into_future());
    let ended = tokio::select! {
        ended = end => ended,
        result = &mut server => {
            result.map_err(io::Error::other)??;
            return Err(io::Error::other("The companion's web server stopped."));
        }
    };
    drop(stop);
    if tokio::time::timeout(DRAIN, &mut server).await.is_err() {
        server.abort();
    }
    Ok(ended)
}

/// Hand a second launch over to the running companion, or explain why this
/// one cannot start. A restarted companion's page is already open, so it
/// leaves the browser alone.
pub async fn port_taken(port: u16, no_tray: bool, restarted: bool) -> Result<(), Box<dyn Error>> {
    if is_companion(port).await {
        let url = format!("http://127.0.0.1:{port}");
        if no_tray || restarted {
            return Err(format!("Star Map Companion is already running at {url}").into());
        }
        println!("Star Map Companion is already running at {url}");
        tray::open_browser(&url);
        // Windows may still be handing the URL to the browser when the call returns.
        #[cfg(windows)]
        tokio::time::sleep(Duration::from_secs(1)).await;
        return Ok(());
    }
    let message = format!(
        "Port {port} is already in use by another program. Close that program, \
         or set STAR_MAP_PORT to a different port number."
    );
    if !no_tray {
        tray::show_error(&message);
    }
    Err(message.into())
}

async fn is_companion(port: u16) -> bool {
    tokio::time::timeout(PROBE_TIMEOUT, probe(port))
        .await
        .is_ok_and(|found| found.unwrap_or(false))
}

async fn probe(port: u16) -> io::Result<bool> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
    let request = format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;

    let mut response = Vec::new();
    let mut chunk = [0; 4096];
    while response.len() < PROBE_LIMIT {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        response.extend_from_slice(&chunk[..read]);
        // Stop at the title; there is no need to download the whole page.
        if response.starts_with(b"HTTP/1.1 200 ")
            && response.windows(MARKER.len()).any(|bytes| bytes == MARKER)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{response::Html, routing::get};

    async fn listener() -> (TcpListener, u16) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        (listener, port)
    }

    /// Probe with a deadline of its own, so a hang fails instead of stalling.
    async fn detect(port: u16) -> bool {
        tokio::time::timeout(PROBE_TIMEOUT * 3, is_companion(port))
            .await
            .expect("detection must not hang")
    }

    async fn serve(page: &'static str) -> u16 {
        let (listener, port) = listener().await;
        let app = Router::new().route("/", get(move || async move { Html(page) }));
        tokio::spawn(async move { axum::serve(listener, app).await });
        port
    }

    #[tokio::test]
    async fn recognises_the_companion_page() {
        assert!(detect(serve(crate::PAGE).await).await);
    }

    #[tokio::test]
    async fn ignores_another_web_server() {
        assert!(!detect(serve("<title>Something else</title>").await).await);
    }

    #[tokio::test]
    async fn gives_up_on_a_server_that_never_answers() {
        // The kernel completes the connection, but nothing ever replies.
        let (_listener, port) = listener().await;
        assert!(!detect(port).await);
    }

    #[tokio::test]
    async fn ignores_a_server_that_closes_immediately() {
        let (listener, port) = listener().await;
        tokio::spawn(async move {
            loop {
                drop(listener.accept().await);
            }
        });
        assert!(!detect(port).await);
    }

    #[tokio::test]
    async fn stops_reading_an_endless_response() {
        let (listener, port) = listener().await;
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
            while stream.write_all(&[b'x'; 4096]).await.is_ok() {}
        });
        assert!(!detect(port).await);
    }

    #[tokio::test]
    async fn waiting_and_idle_connections_do_not_hold_up_a_restart() {
        let (listener, port) = listener().await;
        let app = Router::new()
            .route("/", get(|| async { "ok" }))
            .route("/wait", get(std::future::pending::<()>));
        let (restart, requested) = oneshot::channel();
        let server = tokio::spawn(super::serve(listener, app, requested));
        let mut open = Vec::new();
        for path in ["/", "/wait"] {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                .await
                .unwrap();
            let request = format!("GET {path} HTTP/1.1\r\nHost: test\r\n\r\n");
            stream.write_all(request.as_bytes()).await.unwrap();
            open.push(stream);
        }
        open[0].read_u8().await.unwrap();

        let started = Instant::now();
        let successor = tokio::spawn(listen(port, true));
        restart.send("restart").unwrap();
        assert_eq!(server.await.unwrap().unwrap().unwrap(), "restart");
        assert!(started.elapsed() < DRAIN * 2);
        successor.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn an_ordinary_launch_does_not_wait_for_the_port() {
        let (_listener, port) = listener().await;
        let started = Instant::now();
        let error = listen(port, false).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
