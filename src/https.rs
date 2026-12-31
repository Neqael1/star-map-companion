//! The small HTTPS client behind updates and the community: one connection per
//! request, or one that is kept for the next, redirects left to the caller, and
//! limits on size and waiting.
use std::{
    error::Error,
    io,
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};

use http_body_util::{BodyExt, Full};
use hyper::{
    Request, Response, Uri,
    body::{Body, Bytes, Incoming},
    client::conn::http1,
    header::{self, HeaderValue},
};
use hyper_util::rt::TokioIo;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    sync::oneshot,
    time::timeout,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{self, ClientConfig, RootCertStore, pki_types::ServerName},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// For a TLS handshake, response headers, or the next piece of a body.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
/// A connection that hasn't been used for so long isn't used again. Hardly any
/// server closes one sooner.
const IDLE: Duration = Duration::from_secs(20);

type Problem = Box<dyn Error + Send + Sync>;

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// Look up `host` on a thread of its own. The runtime waits for its own
/// lookups when it shuts down, so a dead network would hold up quitting.
async fn resolve(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let (reply, answer) = oneshot::channel();
    let host = host.to_owned();
    std::thread::Builder::new()
        .name("address-lookup".into())
        .spawn(move || {
            let found = (host.as_str(), port).to_socket_addrs();
            let _ = reply.send(found.map(Iterator::collect));
        })?;
    answer.await.map_err(io::Error::other)?
}

async fn connect(url: &Uri) -> Result<Box<dyn Stream>, Problem> {
    let host = url.host().unwrap_or_default();
    let secure = url.scheme_str() == Some("https");
    let port = url.port_u16().unwrap_or(if secure { 443 } else { 80 });
    let mut addresses = timeout(STALL_TIMEOUT, resolve(host, port)).await??;
    if !secure {
        // Unencrypted requests never leave this computer, whatever the caller allows.
        addresses.retain(|address| address.ip().is_loopback());
    }
    // Home networks with broken IPv6 are more common than ones without IPv4.
    addresses.sort_by_key(SocketAddr::is_ipv6);
    let mut stream = None;
    for address in addresses {
        if let Ok(Ok(connected)) = timeout(CONNECT_TIMEOUT, TcpStream::connect(address)).await {
            stream = Some(connected);
            break;
        }
    }
    let stream = stream.ok_or("no address answered")?;
    if !secure {
        return Ok(Box::new(stream));
    }
    let roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    // Deprecated only for lacking post-quantum key exchange. That guards
    // against recordings being read many years from now, when nothing sent here
    // is still secret: updates are public and sign-ins can be ended.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_owned())?;
    let connecting = TlsConnector::from(Arc::new(config)).connect(name, stream);
    Ok(Box::new(timeout(STALL_TIMEOUT, connecting).await??))
}

/// Send `request` to `url`, which must be absolute. Redirects are not followed.
pub async fn send<B>(url: &Uri, request: Request<B>) -> Result<Response<Incoming>, Problem>
where
    B: Body + Send + 'static,
    B::Data: Send,
    B::Error: Into<Problem>,
{
    send_within(url, request, STALL_TIMEOUT).await
}

/// The same for a request that is long or takes the server long: `patience` is
/// for sending it and waiting for the first word of the answer.
pub async fn send_within<B>(
    url: &Uri,
    mut request: Request<B>,
    patience: Duration,
) -> Result<Response<Incoming>, Problem>
where
    B: Body + Send + 'static,
    B::Data: Send,
    B::Error: Into<Problem>,
{
    prepare(url, &mut request)?;
    let close = HeaderValue::from_static("close");
    request.headers_mut().insert(header::CONNECTION, close);
    let mut sender = open(url).await?;
    Ok(timeout(patience, sender.send_request(request)).await??)
}

/// What every request to `url` says.
fn prepare<B>(url: &Uri, request: &mut Request<B>) -> Result<(), Problem> {
    let host = url.authority().ok_or("no host")?.as_str();
    *request.uri_mut() = url
        .path_and_query()
        .map_or("/", |path| path.as_str())
        .parse()?;
    let headers = request.headers_mut();
    headers.insert(header::HOST, HeaderValue::from_str(host)?);
    headers.insert(
        header::USER_AGENT,
        HeaderValue::from_static("star-map-companion"),
    );
    Ok(())
}

/// A new connection, which is closed once nobody has its sender any more.
async fn open<B>(url: &Uri) -> Result<http1::SendRequest<B>, Problem>
where
    B: Body + Send + 'static,
    B::Data: Send,
    B::Error: Into<Problem>,
{
    let stream = connect(url).await?;
    let (sender, connection) = http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(connection);
    Ok(sender)
}

/// Keeps a connection open for what is sent every few seconds, so that not each
/// of these requests needs a TLS handshake. Two at once don't wait for each
/// other: then one of them gets a connection of its own.
#[derive(Default)]
pub struct Line(Mutex<Place>);

#[derive(Default)]
struct Place {
    kept: Option<Kept>,
    /// Counts how often the connection was given up, so that a request that was
    /// under way then doesn't bring it back.
    given_up: u64,
}

struct Kept {
    sender: http1::SendRequest<Full<Bytes>>,
    /// Its scheme and authority.
    server: (Option<String>, Option<String>),
    /// By the clock on the wall, since the other one can stand still while the
    /// computer sleeps.
    used: SystemTime,
}

impl Kept {
    fn is_fresh(&self) -> bool {
        // Not if the clock was put back.
        !self.sender.is_closed() && self.used.elapsed().is_ok_and(|idle| idle < IDLE)
    }
}

impl Line {
    fn place(&self) -> MutexGuard<'_, Place> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Close the connection, or whichever is in use once it has done its work.
    pub fn hang_up(&self) {
        let mut place = self.place();
        place.given_up += 1;
        place.kept = None;
    }

    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        let place = self.place();
        place.kept.as_ref().is_some_and(Kept::is_fresh)
    }

    /// Like the other `send_within`, but only for what may get there twice: if a
    /// kept connection turns out to be closed, the request is sent again on a
    /// new one.
    pub async fn send_within(
        &self,
        url: &Uri,
        mut request: Request<Full<Bytes>>,
        patience: Duration,
    ) -> Result<Response<Incoming>, Problem> {
        prepare(url, &mut request)?;
        let server = (
            url.scheme().map(ToString::to_string),
            url.authority().map(ToString::to_string),
        );
        let (kept, given_up) = {
            let mut place = self.place();
            (place.kept.take(), place.given_up)
        };
        let keep = |sender| {
            let mut place = self.place();
            if place.given_up == given_up {
                place.kept = Some(Kept {
                    sender,
                    server: server.clone(),
                    used: SystemTime::now(),
                });
            }
        };
        if let Some(mut kept) = kept.filter(|it| it.server == server && it.is_fresh()) {
            let again = request.clone();
            let sending = async {
                kept.sender.ready().await?;
                kept.sender.send_request(again).await
            };
            // Who doesn't answer at all won't do so on another connection either.
            if let Ok(response) = timeout(patience, sending).await? {
                keep(kept.sender);
                return Ok(response);
            }
        }
        let mut sender = open(url).await?;
        let response = timeout(patience, sender.send_request(request)).await??;
        keep(sender);
        Ok(response)
    }
}

pub enum BodyError<E> {
    Broken,
    TooLarge,
    /// `take` returned this.
    Refused(E),
}

/// Pass each piece of a response to `take`, refusing to read beyond `limit`.
pub async fn read_body<E>(
    response: Response<Incoming>,
    limit: u64,
    mut take: impl FnMut(&[u8]) -> Result<(), E>,
) -> Result<u64, BodyError<E>> {
    let mut body = response.into_body();
    let mut received = 0;
    while let Some(frame) = timeout(STALL_TIMEOUT, body.frame())
        .await
        .map_err(|_| BodyError::Broken)?
    {
        let frame = frame.map_err(|_| BodyError::Broken)?;
        let Some(piece) = frame.data_ref() else {
            continue;
        };
        received += piece.len() as u64;
        if received > limit {
            return Err(BodyError::TooLarge);
        }
        take(piece).map_err(BodyError::Refused)?;
    }
    Ok(received)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        sync::mpsc,
    };

    const ANSWER: &str = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
    const PATIENCE: Duration = Duration::from_secs(5);

    /// A server that answers so many requests on each connection, and hangs up
    /// at the next one. Tells what it was asked, and on which connection.
    async fn server(answers: usize) -> (Uri, mpsc::UnboundedReceiver<(usize, String)>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/here?a=b", listener.local_addr().unwrap());
        let (tell, told) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut connection = 0;
            loop {
                connection += 1;
                let (mut stream, _) = listener.accept().await.unwrap();
                let tell = tell.clone();
                tokio::spawn(async move {
                    for number in 0..=answers {
                        let mut request = vec![0; 4096];
                        let size = stream.read(&mut request).await.unwrap_or(0);
                        if size == 0 {
                            return;
                        }
                        let request = String::from_utf8_lossy(&request[..size]).into_owned();
                        let _ = tell.send((connection, request));
                        if number < answers {
                            stream.write_all(ANSWER.as_bytes()).await.unwrap();
                        }
                    }
                });
            }
        });
        (url.parse().unwrap(), told)
    }

    fn request() -> Request<Full<Bytes>> {
        let body = Full::new(Bytes::from("body"));
        Request::put("/").body(body).unwrap()
    }

    async fn ask(line: &Line, url: &Uri) {
        let response = line.send_within(url, request(), PATIENCE).await.unwrap();
        let mut text = Vec::new();
        let reading = read_body(response, 10, |piece| {
            text.extend_from_slice(piece);
            Ok::<_, ()>(())
        });
        assert!(reading.await.is_ok());
        assert_eq!(text, b"ok");
    }

    fn all(told: &mut mpsc::UnboundedReceiver<(usize, String)>) -> Vec<usize> {
        std::iter::from_fn(|| told.try_recv().ok())
            .map(|(connection, request)| {
                assert!(
                    request.starts_with("PUT /here?a=b HTTP/1.1\r\n"),
                    "{request}"
                );
                assert!(request.contains("host: 127.0.0.1:"), "{request}");
                assert!(!request.contains("connection: close"), "{request}");
                connection
            })
            .collect()
    }

    #[tokio::test]
    async fn a_line_is_used_again_until_it_is_given_up() {
        let line = Line::default();
        let (url, mut told) = server(100).await;
        for _ in 0..3 {
            ask(&line, &url).await;
        }
        assert_eq!(all(&mut told), [1, 1, 1]);
        line.hang_up();
        assert!(!line.is_open());
        ask(&line, &url).await;
        assert_eq!(all(&mut told), [2]);
        // It isn't fresh any more, or the clock was put back.
        for used in [SystemTime::now() - IDLE, SystemTime::now() + IDLE] {
            line.place().kept.as_mut().unwrap().used = used;
            ask(&line, &url).await;
        }
        assert_eq!(all(&mut told), [3, 4]);

        // Another server never gets what is said on it.
        let (other, mut other_told) = server(100).await;
        ask(&line, &other).await;
        ask(&line, &url).await;
        assert_eq!((all(&mut other_told), all(&mut told)), (vec![1], vec![5]));
    }

    #[tokio::test]
    async fn a_line_that_breaks_is_replaced_at_once() {
        let line = Line::default();
        let (url, mut told) = server(2).await;
        for _ in 0..4 {
            ask(&line, &url).await;
        }
        // The third got no answer on the first one, so it came again.
        assert_eq!(all(&mut told), [1, 1, 1, 2, 2]);
        // On a new one, no answer is a failure.
        let (url, mut told) = server(0).await;
        let answer = line.send_within(&url, request(), PATIENCE).await;
        assert!(answer.is_err());
        assert_eq!(all(&mut told), [1]);
        assert!(!line.is_open());
    }

    #[tokio::test]
    async fn a_line_given_up_during_a_request_does_not_come_back() {
        let line = Line::default();
        let (url, _told) = server(100).await;
        let (response, ()) = tokio::join!(line.send_within(&url, request(), PATIENCE), async {
            line.hang_up();
        });
        assert!(response.is_ok());
        assert!(!line.is_open());
    }
}
